use super::*;
use devx_unity_schema::particle::ParticleSystemData;
use serde::Deserialize;
pub use crate::navigation::NavMeshAgent;
pub use crate::particles::{Particle, ParticleSystem, ParticleSystemError};
pub fn distance_attenuation(dist: f32, radius: f32) -> f32 {
    let r = radius.max(8.0);
    if dist >= r {
        0.0
    } else {
        let norm = (dist / r).clamp(0.0, 1.0);
        (1.0 - norm) * (1.0 - 0.35 * norm)
    }
}

#[derive(Component, Debug)]
pub struct Material {
    pub color: Color,
    pub metallic: f32,
    pub roughness: f32,
}
#[derive(Component, Debug)]
pub struct Light {
    pub color: Color,
    pub intensity: f32,
    pub range: f32,
}
#[derive(Component, Debug)]
pub struct Terrain {
    pub heights: Vec<Vec<f32>>,
    pub size: Vec3,
}
impl Terrain {
    pub fn height(&self, x: f32, z: f32) -> Option<f32> {
        let h = self.heights.len();
        let w = self.heights.first()?.len();
        if h < 2 || w < 2 || self.size.x <= 0. || self.size.z <= 0. {
            return None;
        }
        let x = (x / self.size.x).clamp(0., 1.) * (w - 1) as f32;
        let z = (z / self.size.z).clamp(0., 1.) * (h - 1) as f32;
        let i = (x as usize).min(w - 2);
        let j = (z as usize).min(h - 2);
        let row = |j: usize| -> Option<f32> {
            let r = self.heights.get(j)?;
            Some(r.get(i)?.lerp(*r.get(i + 1)?, x - i as f32))
        };
        Some(row(j)?.lerp(row(j + 1)?, z - j as f32) * self.size.y)
    }
}
#[derive(Resource, Default)]
pub struct Viewer {
    pub position: Vec3,
    pub vertical_fov: f32,
}
#[derive(Component, Debug)]
pub struct LodMembers(pub Vec<Vec<Entity>>);
#[derive(Component, Debug)]
pub struct LodGroup {
    pub size: f32,
    pub thresholds: Vec<f32>,
    pub selected: Option<usize>,
}
#[derive(Component, Debug)]
pub struct AudioSource {
    pub volume: f32,
    pub radius: f32,
    pub playing: bool,
    pub gain: f32,
}
pub struct EnvironmentPlugin;
impl Plugin for EnvironmentPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Viewer>().add_systems(
            Update,
            (
                (bind, navigation::navigate)
                    .chain()
                    .in_set(Simulation::Navigate),
                simulate.in_set(Simulation::Effects),
            ),
        );
    }
}
fn bind(mut commands: Commands, added: Query<(Entity, &UnityComponent), Added<UnityComponent>>) {
    for (id, c) in &added {
        let f = &c.data.fields;
        let n = |k: &str, d: f32| f[k].as_f64().map_or(d, |n| n as f32);
        let mut e = commands.entity(id);
        let [r, g, b, a] =
            ["r", "g", "b", "a"].map(|k| f["m_Color"][k].as_f64().unwrap_or(1.) as f32);
        let color = Color::srgb(r, g, b).with_alpha(a);
        match c.data.kind.as_str() {
            "Material" => {
                e.insert(Material {
                    color,
                    metallic: n("_Metallic", 0.),
                    roughness: 1. - n("_Glossiness", 0.5),
                });
            }
            "Terrain" => {
                if let Ok(heights) = serde_json::from_value(f["heights"].clone()) {
                    e.insert(Terrain {
                        heights,
                        size: Vec3::from_array(
                            serde_json::from_value(f["size"].clone()).unwrap_or([1.; 3]),
                        ),
                    });
                }
            }
            "Light" => {
                e.insert(Light {
                    color,
                    intensity: n("m_Intensity", 1.),
                    range: n("m_Range", 10.),
                });
            }
            "LODGroup" => {
                e.insert(LodGroup {
                    thresholds: f["m_LODs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|l| l["screenRelativeHeight"].as_f64().map(|n| n as f32))
                        .collect(),
                    size: n("m_Size", 1.),
                    selected: None,
                });
            }
            "AudioSource" => {
                e.insert(AudioSource {
                    volume: n("m_Volume", 1.),
                    radius: n("MaxDistance", 500.),
                    playing: f["m_PlayOnAwake"] != false && f["m_PlayOnAwake"] != 0,
                    gain: 0.,
                });
            }
            "ParticleSystem" => {
                // The typed form of an export; older ones only have the serialized fields.
                let data = match c.data.extensions.get("particle_system") {
                    Some(typed) => {
                        ParticleSystemData::deserialize(typed).map_err(|e| e.to_string())
                    }
                    None => ParticleSystemData::read(f, &mut |_, _| None).map(|read| read.0),
                };
                match data {
                    Ok(data) => {
                        e.insert(ParticleSystem::new(data, c.data.id.path_id as u64));
                    }
                    Err(why) => {
                        e.insert(ParticleSystemError(why));
                    }
                }
            }
            "NavMeshAgent" => {
                e.insert(NavMeshAgent {
                    speed: n("m_Speed", 3.5),
                    waypoints: default(),
                });
            }
            _ => {}
        }
    }
}
type EffectComponents<'a> = (
    &'a UnityComponent,
    Option<&'a mut LodGroup>,
    Option<&'a mut AudioSource>,
    Option<&'a mut ParticleSystem>,
);

fn simulate(
    clock: Res<UnityTime>,
    viewer: Res<Viewer>,
    objects: Query<&GameObject>,
    locals: Query<&Transform>,
    transforms: bevy::transform::helper::TransformHelper,
    mut effects: Query<EffectComponents>,
) {
    for (c, lod, sound, particles) in &mut effects {
        if lod.is_none() && sound.is_none() && particles.is_none() {
            continue;
        }
        let Ok(tr) = transforms.compute_global_transform(c.owner) else {
            continue;
        };
        let distance = tr.translation().distance(viewer.position);
        let active = c.data.enabled && objects.get(c.owner).is_ok_and(|go| go.active_in_hierarchy);
        if let Some(mut l) = lod {
            let fov = if viewer.vertical_fov > 0. {
                viewer.vertical_fov
            } else {
                std::f32::consts::FRAC_PI_3
            };
            let fraction = l.size / (2. * distance.max(0.001) * (fov * 0.5).tan());
            l.selected = if active {
                l.thresholds
                    .iter()
                    .position(|&threshold| fraction >= threshold)
            } else {
                None
            };
        }
        if let Some(mut s) = sound {
            s.gain = if active && s.playing {
                s.volume * distance_attenuation(distance, s.radius)
            } else {
                0.
            };
        }
        if let Some(mut p) = particles
            && active
        {
            p.local_scale = locals.get(c.owner).map_or(Vec3::ONE, |local| local.scale);
            p.step(clock.delta, &tr);
        }
    }
}
