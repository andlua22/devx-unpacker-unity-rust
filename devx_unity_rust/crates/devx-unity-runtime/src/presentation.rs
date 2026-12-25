//! Optional native Bevy output for the compatibility components.
use crate::{GameObject, UnityComponent, UnitySet, environment as env};
use bevy::{
    asset::RenderAssetUsages,
    audio::Volume,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

pub struct PresentationPlugin;
impl Plugin for PresentationPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<crate::ui::CanvasPresentationPlugin>() {
            app.add_plugins(crate::ui::CanvasPresentationPlugin);
        }
        app.add_systems(Update, viewer.before(UnitySet::Simulate))
            .add_systems(
                Update,
                (spawn, visibility, sound, particles)
                    .chain()
                    .after(UnitySet::Simulate)
                    .before(UnitySet::Late),
            );
    }
}
fn viewer(
    mut viewer: ResMut<env::Viewer>,
    cameras: Query<(&GlobalTransform, &Camera, &Projection), With<Camera3d>>,
) {
    if let Some((transform, _, Projection::Perspective(p))) =
        cameras.iter().find(|(_, camera, _)| camera.is_active)
    {
        viewer.position = transform.translation();
        viewer.vertical_fov = p.fov;
    }
}
fn terrain_mesh(t: &env::Terrain) -> Option<Mesh> {
    let h = t.heights.len();
    let w = t.heights.first()?.len();
    if w < 2 || h < 2 || t.heights.iter().any(|row| row.len() != w) {
        return None;
    }
    let mut positions = Vec::with_capacity(h * w);
    let mut indices = Vec::new();
    for (z, row) in t.heights.iter().enumerate() {
        for (x, &height) in row.iter().enumerate() {
            positions.push([
                -t.size.x * x as f32 / (w - 1) as f32,
                t.size.y * height,
                t.size.z * z as f32 / (h - 1) as f32,
            ]);
            if x + 1 < w && z + 1 < h {
                let a = (z * w + x) as u32;
                let b = a + w as u32;
                indices.extend([a, a + 1, b, b, a + 1, b + 1]);
            }
        }
    }
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.try_insert_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .ok()?;
    mesh.insert_indices(Indices::U32(indices));
    mesh.compute_normals();
    Some(mesh)
}
type RenderComponents<'a> = (
    Entity,
    &'a UnityComponent,
    Option<&'a env::Light>,
    Option<&'a env::Terrain>,
    Option<&'a env::Material>,
);

fn spawn(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    added: Query<RenderComponents, Added<UnityComponent>>,
) {
    for (entity, c, light, terrain, mat) in &added {
        if !c.data.enabled {
            continue;
        }
        if let Some(parts) = c
            .data
            .extensions
            .get("primitives")
            .and_then(|v| v.as_array())
        {
            for part in parts {
                if let Some(path) = part["mesh"].as_str() {
                    let material = part["material"]
                        .as_str()
                        .map(|p| assets.load(p.to_owned()))
                        .unwrap_or_else(|| materials.add(StandardMaterial::default()));
                    commands.spawn((
                        ChildOf(c.owner),
                        Mesh3d(assets.load(path.to_owned())),
                        MeshMaterial3d(material),
                    ));
                }
            }
        }
        if let Some(l) = light {
            if c.data.fields["m_Type"] == 1 {
                commands.entity(entity).insert(DirectionalLight {
                    color: l.color,
                    illuminance: l.intensity * 10000.,
                    ..default()
                });
            } else {
                commands.entity(entity).insert(PointLight {
                    color: l.color,
                    intensity: l.intensity * 1000.,
                    range: l.range,
                    ..default()
                });
            }
        }
        if let Some(terrain) = terrain
            && let Some(mesh) = terrain_mesh(terrain)
        {
            commands.entity(c.owner).insert((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(materials.add(StandardMaterial::default())),
            ));
        }
        if let Some(m) = mat {
            commands
                .entity(c.owner)
                .insert(MeshMaterial3d(materials.add(StandardMaterial {
                    base_color: m.color,
                    metallic: m.metallic,
                    perceptual_roughness: m.roughness,
                    ..default()
                })));
        }
    }
}
fn visibility(
    mut commands: Commands,
    objects: Query<(Entity, &GameObject, Option<&Visibility>)>,
    levels: Query<(&env::LodMembers, &env::LodGroup)>,
) {
    let mut visible = std::collections::HashMap::new();
    for (members, level) in &levels {
        for (i, row) in members.0.iter().enumerate() {
            for &id in row {
                *visible.entry(id).or_insert(false) |= Some(i) == level.selected;
            }
        }
    }
    for (id, go, current) in &objects {
        let value = if go.active_in_hierarchy && visible.get(&id) != Some(&false) {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if current != Some(&value) {
            commands.entity(id).insert(value);
        }
    }
}
type AudioComponents<'a> = (
    Entity,
    &'a UnityComponent,
    &'a mut env::AudioSource,
    Has<AudioPlayer>,
    Option<&'a mut AudioSink>,
);

fn sound(mut commands: Commands, assets: Res<AssetServer>, mut sources: Query<AudioComponents>) {
    for (id, c, mut source, started, sink) in &mut sources {
        let Some(path) = c.data.fields["asset_path"].as_str() else {
            continue;
        };
        if !source.playing {
            if started {
                commands.entity(id).remove::<(AudioPlayer, AudioSink)>();
            }
            continue;
        }
        let volume = Volume::Linear(source.gain.max(0.));
        if let Some(mut sink) = sink {
            sink.set_volume(volume);
            if sink.empty() {
                source.playing = false;
            }
        } else if !started {
            let play = if c.data.fields["Loop"] == 1 || c.data.fields["Loop"] == true {
                PlaybackSettings::LOOP
            } else {
                PlaybackSettings::ONCE
            };
            commands.entity(id).insert((
                AudioPlayer::new(assets.load(path.to_owned())),
                play.with_volume(volume),
            ));
        }
    }
}
#[derive(Component, Default)]
struct Pool(Vec<Entity>);
fn particles(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut assets: Local<Option<(Handle<Mesh>, Handle<StandardMaterial>)>>,
    mut sources: Query<(Entity, &env::ParticleSystem, Option<&mut Pool>)>,
    transforms: bevy::transform::helper::TransformHelper,
) {
    for (id, p, pool) in &mut sources {
        let Some(mut pool) = pool else {
            commands.entity(id).insert((
                Pool::default(),
                Transform::default(),
                Visibility::Inherited,
            ));
            continue;
        };
        let Ok(global) = transforms.compute_global_transform(id) else {
            continue;
        };
        let inverse = global.affine().inverse();
        let scale = p.child_scale(&global);
        let (mesh, material) = assets.get_or_insert_with(|| {
            (
                meshes.add(Sphere::new(0.5)),
                materials.add(StandardMaterial {
                    unlit: true,
                    ..default()
                }),
            )
        });
        while pool.0.len() < p.particles.len() {
            pool.0.push(
                commands
                    .spawn((
                        ChildOf(id),
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                    ))
                    .id(),
            )
        }
        for (i, &e) in pool.0.iter().enumerate() {
            if let Some(particle) = p.particles.get(i) {
                commands.entity(e).insert((
                    Transform::from_translation(inverse.transform_point3(particle.position))
                        .with_scale(scale * particle.size.max(0.0)),
                    Visibility::Inherited,
                ));
            } else {
                commands.entity(e).insert(Visibility::Hidden);
            }
        }
    }
}
