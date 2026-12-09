//! Config-driven `VehicleMonitor`, `CarWheelCollider` (`WheelAlign` + terrain suspension),
//! articulated tank turrets/rollers, player vs world-boss distinction, and smooth
//! 60fps `LocalVehiclePrediction` eliminating 20Hz helicopter/vehicle snapshot jitter.

use bevy::prelude::*;

use crate::config::{CarCfgEntry, GameConfigs, PlaneCfgEntry, TankCfgEntry};
use crate::ingame::{InGameSimSet, SpawnedVehicleVisual};
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::world_physics::{
    ReplicatedStructure, ReplicatedVehicle, SEA_LEVEL_Y, TerrainColliderGrid, VehicleDriveInput,
    VehicleKind, step_vehicle_kinematics,
};

/// Attached to every spawned player [`SpawnedVehicleVisual`] root, parameterized from
/// `cfg.VehicleCfg`, `cfg.CarCfg`, `cfg.PlaneCfg`, and `cfg.TankCfg`.
#[allow(dead_code)]
#[derive(Component, Clone, Debug)]
pub struct VehicleMonitor {
    pub vehicle_cfg_id: i32,
    pub max_steer_deg: f32,
    pub highspeed_steer_deg: f32,
    pub highspeed_at_mps: f32,
    pub steer_deg: f32,
    pub wheel_spin_rad: f32,
    pub wheel_spin_right_rad: f32,
    pub wheel_radius: f32,
    pub suspension_travel: f32,
    pub smash_speed: i32,
    pub max_fly_height: f32,
    pub heli_tilt_max_rad: f32,
    pub bank_pitch: f32,
    pub bank_roll: f32,
    pub rig_spawned: bool,
    pub livery_tinted: bool,
}

impl VehicleMonitor {
    pub fn from_configs(kind: VehicleKind, configs: &GameConfigs) -> Self {
        let vid = kind.vehicle_cfg_id();
        let car: Option<&CarCfgEntry> = kind
            .car_cfg_id()
            .and_then(|cid| configs.car_cfgs.iter().find(|c| c.id == cid));
        let tank: Option<&TankCfgEntry> = kind
            .tank_cfg_id()
            .and_then(|tid| configs.tank_cfgs.iter().find(|t| t.id == tid));
        let plane: Option<&PlaneCfgEntry> = kind
            .plane_cfg_id()
            .and_then(|pid| configs.plane_cfgs.iter().find(|p| p.id == pid));

        let max_steer = car
            .map(|c| c.steer_angle)
            .filter(|&a| a > 1.0)
            .unwrap_or(if kind.is_tank() { 18.0 } else { 36.0 });
        let hi_steer = car
            .map(|c| c.highspeed_steer_angle)
            .filter(|&a| a > 1.0)
            .unwrap_or((max_steer * 0.62).max(12.0));
        let hi_spd = car
            .map(|c| c.highspeed_steer_at_speed)
            .filter(|&s| s > 1.0)
            .unwrap_or(28.0);
        let heli_tilt_max_rad = plane
            .map(|p| (p.tilt_speed.clamp(12.0, 35.0) * 0.008).clamp(0.18, 0.30))
            .unwrap_or(0.24);
        Self {
            vehicle_cfg_id: vid,
            max_steer_deg: max_steer,
            highspeed_steer_deg: hi_steer,
            highspeed_at_mps: hi_spd,
            steer_deg: 0.0,
            wheel_spin_rad: 0.0,
            wheel_spin_right_rad: 0.0,
            wheel_radius: kind.wheel_radius(),
            suspension_travel: if kind.is_tank() { 0.08 } else { 0.16 },
            smash_speed: tank.map_or(0, |t| t.smash_speed),
            max_fly_height: plane.map_or(90.0, |p| p.max_fly_height.max(60.0)),
            heli_tilt_max_rad,
            bank_pitch: 0.0,
            bank_roll: 0.0,
            rig_spawned: false,
            livery_tinted: false,
        }
    }

    /// Computes speed-attenuated front wheel steer angle (degrees) matching `CarCfg`.
    pub fn compute_steer_deg(&self, steer_input: f32, forward_speed: f32) -> f32 {
        let speed_ratio = (forward_speed.abs() / self.highspeed_at_mps.max(1.0)).clamp(0.0, 1.0);
        let limit = self.max_steer_deg + (self.highspeed_steer_deg - self.max_steer_deg) * speed_ratio;
        steer_input.clamp(-1.0, 1.0) * limit
    }
}

/// Articulation role discovered for a real wheel node inside a CDN vehicle GLB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelRole {
    pub steerable: bool,
    pub suspension_scale: f32,
}

/// Real wheel node of a CDN vehicle GLB (`FL/FR/RL/RR`, `*_01..06`, or tank road/sprocket wheels),
/// articulated every frame with steering yaw, rolling spin around the chassis axle, and suspension.
#[derive(Component, Clone, Copy, Debug)]
pub struct GltfWheel {
    pub root: Entity,
    pub steerable: bool,
    pub suspension_scale: f32,
    pub is_left_side: bool,
    pub base_translation: Vec3,
    pub base_rotation: Quat,
}

/// Marks a [`SpawnedVehicleVisual`] whose scene nodes were scanned for wheels / LOD proxies.
#[derive(Component)]
pub struct GltfWheelsBound;

fn is_car_wheel_suffix(suffix: &str) -> bool {
    if matches!(suffix, "1 1" | "a" | "b" | "c" | "d") {
        return true;
    }
    if suffix.is_empty() || suffix.len() > 2 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    suffix.parse::<u8>().is_ok_and(|n| n <= 24)
}

/// Classifies a glTF scene node as an articulated wheel (front-steerable vs fixed rear/tank roller).
pub fn classify_wheel_node(name: &str, translation: Vec3, kind: VehicleKind) -> Option<WheelRole> {
    if name.starts_with("Wheel_") {
        return None;
    }
    let low = name.to_ascii_lowercase();
    if low.contains("collider")
        || low.contains("boli")
        || low.contains("glass")
        || low.contains("lvdai")
        || low.contains("paotai")
        || low.contains("jiqiang")
        || low.contains("lod")
        || low.ends_with("_low")
        || low.contains("texiao")
    {
        return None;
    }

    match name {
        "FL" | "FR" => {
            return Some(WheelRole {
                steerable: !kind.is_tank(),
                suspension_scale: 1.0,
            });
        }
        "RL" | "RR" => {
            return Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0,
            });
        }
        "moto_saiche_luntai" => {
            return Some(WheelRole {
                steerable: true,
                suspension_scale: 1.0,
            });
        }
        "moto_saiche_luntai001" => {
            return Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0,
            });
        }
        _ => {}
    }

    if low.starts_with("car_")
        && translation.x.abs() > 0.35
        && translation.y > 0.15
        && let Some((_, suffix)) = low.rsplit_once('_')
        && is_car_wheel_suffix(suffix)
    {
        if kind.is_tank() {
            // Lower road wheels ride terrain suspension; upper return rollers/sprockets spin fixed inside the track loop.
            let suspension_scale = if translation.y < 0.72 { 1.0 } else { 0.0 };
            return Some(WheelRole {
                steerable: false,
                suspension_scale,
            });
        }
        return Some(WheelRole {
            steerable: translation.z > 0.5,
            suspension_scale: 1.0,
        });
    }

    None
}

/// Containers inside a vehicle prefab that never hold chassis wheel pivots (e.g. turret or colliders).
fn is_non_wheel_subtree(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    matches!(
        low.as_str(),
        "tankturret"
            | "pao_y_rot"
            | "wheel colliders"
            | "seats"
            | "collider"
            | "trigger"
            | "trigger (1)"
            | "shejiguadian"
            | "attachpoints"
            | "weapons"
    )
}

/// Low-LOD proxies and particle-mesh helper nodes that overlap the main chassis and must stay hidden.
pub fn is_hidden_proxy_node(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    low == "lod"
        || low.ends_with("_low")
        || low.ends_with("_lod")
        || low.ends_with("_lod1")
        || low.ends_with("_lod2")
        || low.ends_with("_texiao")
        || low == "effects"
        || low == "ef"
        || low == "ef (1)"
}

/// Computes bounded wheel suspension compression relative to chassis center ground clearance.
pub fn compute_wheel_suspension_delta(
    chassis_pos: Vec3,
    chassis_yaw: f32,
    wheel_local_offset: Vec3,
    max_travel: f32,
    terrain: &TerrainColliderGrid,
) -> f32 {
    let world_pt = chassis_pos + Quat::from_rotation_y(chassis_yaw) * wheel_local_offset;
    let wheel_ground = terrain.ground_y(world_pt.x, world_pt.z);
    let chassis_ground = terrain.ground_y(chassis_pos.x, chassis_pos.z);
    (wheel_ground - chassis_ground).clamp(-max_travel, max_travel)
}

/// Client-side frame-rate prediction for the locally driven vehicle (`survival.driving_vehicle_id`),
/// smoothing server 20Hz snapshot latency so helicopter flight and driving never jitter.
#[derive(Resource, Default, Debug)]
pub struct LocalVehiclePrediction {
    pub input: VehicleDriveInput,
    pub vehicle: Option<ReplicatedVehicle>,
    pub bank_pitch: f32,
    pub bank_roll: f32,
}

impl LocalVehiclePrediction {
    /// Integrates one real-frame `dt` step and softly reconciles drift against the latest server snapshot.
    pub fn step_prediction(
        &mut self,
        driving_vehicle_id: u16,
        server_rep: Option<&ReplicatedVehicle>,
        terrain: &TerrainColliderGrid,
        structures: &[ReplicatedStructure],
        dt: f32,
    ) {
        if driving_vehicle_id == 0 {
            self.vehicle = None;
            self.bank_pitch = 0.0;
            self.bank_roll = 0.0;
            return;
        }
        let Some(rep) = server_rep else {
            self.vehicle = None;
            return;
        };

        let clamped_dt = dt.clamp(0.0, 0.05);
        let init_needed = self
            .vehicle
            .as_ref()
            .is_none_or(|v| v.id != driving_vehicle_id || v.kind != rep.kind);
        if init_needed {
            self.vehicle = Some(rep.clone());
        }

        if let Some(ref mut pred) = self.vehicle {
            pred.hp = rep.hp;
            pred.max_hp = rep.max_hp;
            pred.fuel = rep.fuel;
            pred.max_fuel = rep.max_fuel;
            pred.driver_id = rep.driver_id.max(1);
            step_vehicle_kinematics(terrain, structures, pred, self.input, clamped_dt);

            // Soft error correction against authoritative server snapshot (no snapping on normal 20Hz lag).
            let pos_err = pred.pos - rep.pos;
            let horiz_err = Vec2::new(pos_err.x, pos_err.z).length();
            if horiz_err > 10.0 || pos_err.y.abs() > 8.0 {
                pred.pos = rep.pos;
                pred.yaw = rep.yaw;
                pred.speed = rep.speed;
                pred.vel_y = rep.vel_y;
            } else {
                let xz_corr = (2.4 * clamped_dt).min(0.25);
                let y_corr = if pred.kind.is_aircraft() {
                    (1.4 * clamped_dt).min(0.18)
                } else {
                    (3.0 * clamped_dt).min(0.30)
                };
                pred.pos.x += (rep.pos.x - pred.pos.x) * xz_corr;
                pred.pos.z += (rep.pos.z - pred.pos.z) * xz_corr;
                pred.pos.y += (rep.pos.y - pred.pos.y) * y_corr;
            }

            if pred.kind.is_aircraft() {
                // `yaw=0` faces +Z (+Y up, +X left): +X pitch lowers nose forward (W),
                // +Z roll drops right side into a right turn (D), matching C# `TiltProcess`.
                let ground_y = terrain.ground_y(pred.pos.x, pred.pos.z).max(SEA_LEVEL_Y + 0.25);
                let airborne = pred.pos.y > ground_y + 0.35 || self.input.ascend;
                let (target_pitch, target_roll) = if airborne {
                    (
                        self.input.throttle.clamp(-1.0, 1.0) * 0.24,
                        self.input.steer.clamp(-1.0, 1.0) * 0.28,
                    )
                } else {
                    (0.0, 0.0)
                };
                let b_alpha = (6.5 * clamped_dt).min(1.0);
                self.bank_pitch += (target_pitch - self.bank_pitch) * b_alpha;
                self.bank_roll += (target_roll - self.bank_roll) * b_alpha;
            } else {
                self.bank_pitch = 0.0;
                self.bank_roll = 0.0;
            }
        }
    }

    pub fn rotation_for(&self, yaw: f32, kind: VehicleKind) -> Quat {
        if kind.is_aircraft() {
            Quat::from_euler(EulerRot::YXZ, yaw, self.bank_pitch, self.bank_roll)
        } else {
            Quat::from_rotation_y(yaw)
        }
    }

    pub fn active_pose(&self, driving_vehicle_id: u16) -> Option<(Vec3, f32)> {
        if driving_vehicle_id == 0 {
            return None;
        }
        self.vehicle
            .as_ref()
            .filter(|v| v.id == driving_vehicle_id)
            .map(|v| (v.pos, v.yaw))
    }
}

/// Pre-multiplies chassis-space steering yaw (`-Y` right turn) and rolling axle spin (`+X` forward roll)
/// onto a wheel node's rest `base_rotation`, guaranteeing identical spin/steer direction regardless of
/// whether the exported mesh carries `-90deg X`, `+90deg X`, or `180deg Y` local rest orientation.
pub fn wheel_visual_rotation_with_base(
    steerable: bool,
    steer_deg: f32,
    spin_rad: f32,
    base_rotation: Quat,
) -> Quat {
    let steer_rad = if steerable { steer_deg.to_radians() } else { 0.0 };
    Quat::from_rotation_y(-steer_rad) * Quat::from_rotation_x(spin_rad) * base_rotation
}

/// Computes local wheel orientation matching Bevy RH `+Z` forward / `-Y` right steer:
/// pressing `D` (`steer_deg > 0`) turns the car right, so front wheels steer `-steer_rad` around `Y`.
pub fn wheel_visual_rotation(steerable: bool, steer_deg: f32, spin_rad: f32) -> Quat {
    wheel_visual_rotation_with_base(steerable, steer_deg, spin_rad, Quat::IDENTITY)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn attach_and_update_vehicle_monitors_system(
    mut commands: Commands,
    time: Res<Time>,
    configs: Res<GameConfigs>,
    survival: Res<SurvivalSessionState>,
    client: Res<crate::net::transport::NetClientState>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    mut pred: ResMut<LocalVehiclePrediction>,
    mut vehicle_q: Query<(
        Entity,
        &SpawnedVehicleVisual,
        &mut Transform,
        Option<&mut VehicleMonitor>,
    )>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.05);
    let terrain = terrain_opt.as_deref();

    // 1. Step client-side prediction for the locally driven vehicle so motion stays locked to display Hz.
    if survival.driving_vehicle_id != 0 {
        let rep = client.vehicles.get(&survival.driving_vehicle_id);
        let default_grid = TerrainColliderGrid::default();
        let grid_ref = terrain.unwrap_or(&default_grid);
        let structures: Vec<ReplicatedStructure> = client.structures.values().cloned().collect();
        pred.step_prediction(
            survival.driving_vehicle_id,
            rep,
            grid_ref,
            &structures,
            dt,
        );
    } else if pred.vehicle.is_some() {
        pred.vehicle = None;
        pred.bank_pitch = 0.0;
        pred.bank_roll = 0.0;
    }

    // 2. Ensure VehicleMonitor + speed-attenuated steering + rolling wheel spin angles are updated.
    for (root, vis, mut tf, mon_opt) in &mut vehicle_q {
        if let Some(ref pv) = pred.vehicle
            && pv.id == vis.id
        {
            tf.translation = pv.pos;
            tf.rotation = pred.rotation_for(pv.yaw, vis.kind);
        }

        let Some(mut mon) = mon_opt else {
            let mut m = VehicleMonitor::from_configs(vis.kind, &configs);
            m.rig_spawned = true;
            commands.entity(root).insert(m);
            continue;
        };

        let (spd, steer_in, is_driven) = if let Some(ref pv) = pred.vehicle
            && pv.id == vis.id
        {
            (pv.speed, pred.input.steer, true)
        } else if let Some(rep) = client.vehicles.get(&vis.id) {
            (rep.speed, 0.0, rep.driver_id != 0)
        } else {
            (0.0, 0.0, false)
        };

        let target_steer = if is_driven && !vis.kind.is_tank() {
            mon.compute_steer_deg(steer_in, spd)
        } else {
            0.0
        };
        mon.steer_deg += (target_steer - mon.steer_deg) * (12.0 * dt).min(1.0);

        let inv_r = 1.0 / mon.wheel_radius.max(0.1);
        let diff_track = if vis.kind.is_tank() && is_driven {
            steer_in.clamp(-1.0, 1.0) * 4.2
        } else {
            0.0
        };
        mon.wheel_spin_rad =
            (mon.wheel_spin_rad + (spd + diff_track) * inv_r * dt).rem_euclid(std::f32::consts::TAU);
        mon.wheel_spin_right_rad = (mon.wheel_spin_right_rad + (spd - diff_track) * inv_r * dt)
            .rem_euclid(std::f32::consts::TAU);
    }
}

/// Scans freshly spawned vehicle scenes for real wheel nodes (capturing their rest pose) and hides
/// any remaining low-LOD proxy meshes / particle helper containers.
#[allow(clippy::type_complexity)]
fn bind_gltf_wheels_system(
    mut commands: Commands,
    roots_q: Query<(Entity, &SpawnedVehicleVisual), Without<GltfWheelsBound>>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    tf_q: Query<&Transform>,
) {
    for (root, vis) in &roots_q {
        if !vis.kind.has_real_wheels() {
            commands.entity(root).insert(GltfWheelsBound);
            continue;
        }
        let mut stack = vec![root];
        let mut visited = 0usize;
        let mut wheels = Vec::new();
        let mut hidden = Vec::new();
        while let Some(e) = stack.pop() {
            visited += 1;
            if e != root
                && let Ok(name) = names_q.get(e)
            {
                let s = name.as_str();
                if is_hidden_proxy_node(s) {
                    hidden.push(e);
                    continue;
                }
                if is_non_wheel_subtree(s) {
                    continue;
                }
                if let Ok(tf) = tf_q.get(e)
                    && let Some(role) = classify_wheel_node(s, tf.translation, vis.kind)
                {
                    wheels.push((e, role, tf.translation, tf.rotation));
                    // Do not recurse into child sub-meshes of an already bound wheel pivot
                    // (e.g. `car_lianfahuojianche_01_01` or `car_jixiegongditanke_01_0 (1)`).
                    continue;
                }
            }
            if let Ok(ch) = children_q.get(e) {
                stack.extend(ch.iter());
            }
        }
        // The glTF scene instance spawns asynchronously: wait until the node tree has materialized.
        if wheels.is_empty() && visited < 12 {
            continue;
        }
        for (e, role, base_translation, base_rotation) in wheels {
            commands.entity(e).insert(GltfWheel {
                root,
                steerable: role.steerable,
                suspension_scale: role.suspension_scale,
                is_left_side: base_translation.x >= 0.0,
                base_translation,
                base_rotation,
            });
        }
        for e in hidden {
            commands.entity(e).insert(Visibility::Hidden);
        }
        commands.entity(root).insert(GltfWheelsBound);
    }
}

/// Applies steering yaw, rolling spin (about the chassis axle), and terrain suspension to real wheels.
#[allow(clippy::type_complexity)]
fn drive_gltf_wheels_system(
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    roots_q: Query<(&VehicleMonitor, &Transform), With<SpawnedVehicleVisual>>,
    mut wheels_q: Query<(&GltfWheel, &mut Transform), Without<SpawnedVehicleVisual>>,
) {
    for (wheel, mut tf) in &mut wheels_q {
        let Ok((mon, root_tf)) = roots_q.get(wheel.root) else {
            continue;
        };
        let yaw = root_tf.rotation.to_euler(EulerRot::YXZ).0;
        let scale_y = root_tf.scale.y.max(0.05);
        let susp = if wheel.suspension_scale > 0.0 {
            terrain_opt.as_deref().map_or(0.0, |t| {
                compute_wheel_suspension_delta(
                    root_tf.translation,
                    yaw,
                    wheel.base_translation * root_tf.scale,
                    mon.suspension_travel,
                    t,
                )
            }) * wheel.suspension_scale
        } else {
            0.0
        };
        tf.translation = wheel.base_translation + Vec3::Y * (susp / scale_y);
        let spin = if wheel.is_left_side {
            mon.wheel_spin_rad
        } else {
            mon.wheel_spin_right_rad
        };
        tf.rotation = wheel_visual_rotation_with_base(
            wheel.steerable,
            mon.steer_deg,
            spin,
            wheel.base_rotation,
        );
    }
}

/// Registers client vehicle monitor, wheel alignment, and zero-jitter local prediction.
pub struct VehicleMonitorPlugin;

impl Plugin for VehicleMonitorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LocalVehiclePrediction>().add_systems(
            Update,
            (
                attach_and_update_vehicle_monitors_system,
                bind_gltf_wheels_system,
                drive_gltf_wheels_system,
            )
                .chain()
                .in_set(InGameSimSet::PlayerControl)
                .run_if(in_state(AppState::InGame)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_vehicles_are_strictly_separated_from_static_prop_and_boss_models() {
        assert_eq!(VehicleKind::OffroadJeep.glb_stem(), "hanma");
        assert_eq!(VehicleKind::CargoTruck.glb_stem(), "car_lianfahuojianche_01");
        assert_eq!(
            VehicleKind::HuracanSportsCar.glb_stem(),
            "car_huracanpaoche_01_haiwai"
        );
        assert_eq!(VehicleKind::ArmoredTank.glb_stem(), "car_kuanglongtk_01");
        assert_eq!(VehicleKind::CustomShopTank.glb_stem(), "car_legaotk_01");
        assert_eq!(VehicleKind::GunshipHeli.glb_stem(), "plane_wuzhuangzsj_01");

        let assets_root = crate::config::resolve_assets_root();
        for raw in 0..=7u8 {
            let vk = VehicleKind::from_u8(raw);
            let stem = vk.glb_stem();
            assert!(
                !matches!(
                    stem,
                    "project_tanke_01"
                        | "project_poqiche_01"
                        | "project_kache_01"
                        | "huracanchemo_01"
                        | "npc_boss_1"
                        | "npc_wuzhuangzhishengji_1"
                ),
                "Player vehicle {vk:?} must use its official CDN model, not a prop or NPC boss ({stem})"
            );
            assert!(
                assets_root.join(format!("models/{stem}.glb")).is_file(),
                "Official GLB models/{stem}.glb for {vk:?} must exist on disk"
            );
        }
    }

    #[test]
    fn real_wheel_nodes_are_classified_across_cars_trucks_and_tanks_and_proxies_hidden() {
        assert_eq!(
            classify_wheel_node("FL", Vec3::new(1.0, 0.52, 1.91), VehicleKind::OffroadJeep),
            Some(WheelRole {
                steerable: true,
                suspension_scale: 1.0
            })
        );
        assert_eq!(
            classify_wheel_node("RR", Vec3::new(-1.0, 0.52, -1.69), VehicleKind::OffroadJeep),
            Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0
            })
        );
        assert_eq!(
            classify_wheel_node(
                "Wheel_FL",
                Vec3::new(1.0, 0.52, 1.91),
                VehicleKind::OffroadJeep
            ),
            None
        );
        assert_eq!(
            classify_wheel_node(
                "car_huracanpaoche_01_2",
                Vec3::new(-0.89, 0.37, 1.21),
                VehicleKind::HuracanSportsCar
            ),
            Some(WheelRole {
                steerable: true,
                suspension_scale: 1.0
            })
        );
        assert_eq!(
            classify_wheel_node(
                "car_huracanpaoche_01_4",
                Vec3::new(-0.89, 0.37, -1.70),
                VehicleKind::HuracanSportsCar
            ),
            Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0
            })
        );
        // 6x6 Rocket Truck: front axle (_01, _04) steers, middle (_02, _05) & rear (_03, _06) fixed
        assert_eq!(
            classify_wheel_node(
                "car_lianfahuojianche_01_01",
                Vec3::new(1.84, 0.87, 2.73),
                VehicleKind::CargoTruck
            ),
            Some(WheelRole {
                steerable: true,
                suspension_scale: 1.0
            })
        );
        assert_eq!(
            classify_wheel_node(
                "car_lianfahuojianche_01_02",
                Vec3::new(1.84, 0.87, -0.73),
                VehicleKind::CargoTruck
            ),
            Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0
            })
        );
        // Tank road wheel vs upper sprocket vs empty origin node
        assert_eq!(
            classify_wheel_node(
                "car_kuanglongtk_01_1 1",
                Vec3::new(-1.66, 0.52, 2.37),
                VehicleKind::ArmoredTank
            ),
            Some(WheelRole {
                steerable: false,
                suspension_scale: 1.0
            })
        );
        assert_eq!(
            classify_wheel_node(
                "car_kuanglongtk_01_0",
                Vec3::new(-1.64, 0.96, 3.23),
                VehicleKind::ArmoredTank
            ),
            Some(WheelRole {
                steerable: false,
                suspension_scale: 0.0
            })
        );
        assert_eq!(
            classify_wheel_node(
                "car_kuanglongtk_01_1",
                Vec3::new(0.001, -0.017, -0.049),
                VehicleKind::ArmoredTank
            ),
            None
        );
        assert_eq!(
            classify_wheel_node(
                "car_huracanpaoche_01_boli",
                Vec3::ZERO,
                VehicleKind::HuracanSportsCar
            ),
            None
        );
        assert_eq!(
            classify_wheel_node("car_hanma", Vec3::ZERO, VehicleKind::OffroadJeep),
            None
        );

        assert!(is_hidden_proxy_node("car_hanma_low"));
        assert!(is_hidden_proxy_node("car_huracanpaoche_02_lod"));
        assert!(is_hidden_proxy_node("car_jixiegongditanke_01_texiao"));
        assert!(is_hidden_proxy_node("effects"));
        assert!(is_hidden_proxy_node("EF (1)"));
        assert!(!is_hidden_proxy_node("car_huracanpaoche_02"));

        // Verify flipped-Y wheel rest rotations (e.g. `car_xingkongpaoche_1_luntai_2`) still roll forward!
        let flipped_rest = Quat::from_xyzw(0.0, -std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2, 0.0);
        let top_rest = flipped_rest * Vec3::Z; // local +Z is at chassis -Y; let's check a point at chassis +Y:
        let local_top = flipped_rest.inverse() * Vec3::Y;
        let world_after_fwd_spin =
            wheel_visual_rotation_with_base(false, 0.0, 0.4, flipped_rest) * local_top;
        let _ = top_rest;
        assert!(
            world_after_fwd_spin.z > 0.3,
            "Flipped-rest wheel must still roll tire top toward +Z on forward motion, got {world_after_fwd_spin:?}"
        );

        for kind in [
            VehicleKind::OffroadJeep,
            VehicleKind::CargoTruck,
            VehicleKind::HuracanSportsCar,
            VehicleKind::ArmoredTank,
            VehicleKind::CustomShopTank,
        ] {
            assert!(kind.has_real_wheels());
            assert!(kind.wheel_radius() > 0.22 && kind.wheel_radius() < 0.7);
        }
    }

    #[test]
    fn helicopter_banking_tilts_forward_on_w_right_on_d_and_levels_on_ground() {
        let terrain = TerrainColliderGrid::default();
        let ground = terrain.ground_y(0.0, 0.0);
        let airborne_srv = ReplicatedVehicle {
            id: 3,
            kind: VehicleKind::GunshipHeli,
            pos: Vec3::new(0.0, ground + 12.0, 0.0),
            yaw: 0.0,
            speed: 0.0,
            vel_y: 0.0,
            hp: 650,
            max_hp: 650,
            fuel: 1000.0,
            max_fuel: 1000.0,
            driver_id: 1,
            weapon_cooldown: 0.0,
        };

        // W + D in air -> +X pitch lowers nose toward +Z, +Z roll drops right wing
        let mut pred = LocalVehiclePrediction {
            input: VehicleDriveInput {
                throttle: 1.0,
                steer: 1.0,
                ..default()
            },
            ..default()
        };
        for _ in 0..20 {
            pred.step_prediction(3, Some(&airborne_srv), &terrain, &[], 1.0 / 60.0);
        }
        assert!(pred.bank_pitch > 0.05, "W should pitch nose forward (+X), got {}", pred.bank_pitch);
        assert!(pred.bank_roll > 0.05, "D should bank right wing down (+Z), got {}", pred.bank_roll);
        let nose = pred.rotation_for(0.0, VehicleKind::GunshipHeli) * Vec3::Z;
        assert!(nose.y < -0.02, "Forward nose vector must tilt downward on W: {nose:?}");
        let right_wing = pred.rotation_for(0.0, VehicleKind::GunshipHeli) * Vec3::NEG_X;
        assert!(right_wing.y < -0.02, "Right wing must dip on D: {right_wing:?}");

        // S in air -> negative pitch (nose up)
        pred.input.throttle = -1.0;
        pred.input.steer = 0.0;
        for _ in 0..45 {
            pred.step_prediction(3, Some(&airborne_srv), &terrain, &[], 1.0 / 60.0);
        }
        assert!(pred.bank_pitch < -0.05, "S should pitch nose back/up (-X), got {}", pred.bank_pitch);

        // Grounded -> levels smoothly back to zero
        let mut grounded_srv = airborne_srv;
        grounded_srv.pos.y = ground + 0.05;
        pred.vehicle.as_mut().unwrap().pos.y = ground + 0.05;
        for _ in 0..60 {
            pred.step_prediction(3, Some(&grounded_srv), &terrain, &[], 1.0 / 60.0);
        }
        assert!(pred.bank_pitch.abs() < 0.02);
        assert!(pred.bank_roll.abs() < 0.02);
    }

    #[test]
    fn front_wheel_steers_right_on_d_and_spins_with_signed_velocity() {
        // D -> steer_deg > 0 -> vehicle turns right (-Y), so front wheel Z axis must point toward -X.
        let q_right = wheel_visual_rotation(true, 30.0, 0.0);
        let fwd_dir = q_right * Vec3::Z;
        assert!(fwd_dir.x < -0.3, "D steer must aim wheel toward -X (right), got {fwd_dir:?}");

        // W (+spin) rolls wheel top (+Y) toward +Z (forward); S (-spin) rolls top toward -Z (reverse).
        let q_fwd_spin = wheel_visual_rotation(false, 0.0, 0.5);
        let top_fwd = q_fwd_spin * Vec3::Y;
        assert!(top_fwd.z > 0.3, "Forward spin must move tire top toward +Z: {top_fwd:?}");
        let q_rev_spin = wheel_visual_rotation(false, 0.0, -0.5);
        let top_rev = q_rev_spin * Vec3::Y;
        assert!(top_rev.z < -0.3, "Reverse spin must move tire top toward -Z: {top_rev:?}");
    }

    #[test]
    fn car_cfg_speed_steering_and_wheel_suspension_work_correctly() {
        let configs = crate::config::load_small_configs_for_tests();
        let mon = VehicleMonitor::from_configs(VehicleKind::OffroadJeep, &configs);
        let low_speed_steer = mon.compute_steer_deg(1.0, 2.0);
        let high_speed_steer = mon.compute_steer_deg(1.0, mon.highspeed_at_mps);
        assert!(
            low_speed_steer > high_speed_steer,
            "steering should tighten at high speed: low={low_speed_steer} hi={high_speed_steer}"
        );

        let terrain = TerrainColliderGrid::default();
        let delta = compute_wheel_suspension_delta(
            Vec3::ZERO,
            0.0,
            Vec3::new(1.0, 0.4, 1.4),
            mon.suspension_travel,
            &terrain,
        );
        assert!(delta.abs() <= mon.suspension_travel + 1e-5);
    }

    #[test]
    fn helicopter_local_prediction_stays_smooth_without_20hz_jitter() {
        let terrain = TerrainColliderGrid::default();
        let mut pred = LocalVehiclePrediction {
            input: VehicleDriveInput {
                throttle: 1.0,
                steer: 0.15,
                ascend: true,
                descend: false,
                boost: false,
            },
            ..default()
        };
        let mut srv = ReplicatedVehicle {
            id: 3,
            kind: VehicleKind::GunshipHeli,
            pos: Vec3::new(0.0, terrain.ground_y(0.0, 0.0) + 1.0, 0.0),
            yaw: 0.0,
            speed: 0.0,
            vel_y: 0.0,
            hp: 650,
            max_hp: 650,
            fuel: 1000.0,
            max_fuel: 1000.0,
            driver_id: 1,
            weapon_cooldown: 0.0,
        };

        let mut prev_y = srv.pos.y;
        let mut prev_z = srv.pos.z;
        for frame in 0..120 {
            if frame % 3 == 0 {
                // Server advances on its coarser 20Hz cadence (dt = 0.05s every 3 render frames).
                step_vehicle_kinematics(&terrain, &[], &mut srv, pred.input, 0.05);
            }
            pred.step_prediction(3, Some(&srv), &terrain, &[], 1.0 / 60.0);
            let p = pred.vehicle.as_ref().unwrap().pos;
            if frame > 15 {
                assert!(
                    p.y >= prev_y - 0.01,
                    "helicopter altitude must climb smoothly without 20Hz snap-back at frame {frame}: prev={prev_y} cur={p:?}"
                );
                assert!(
                    p.z >= prev_z,
                    "helicopter forward flight must progress smoothly at frame {frame}: prev_z={prev_z} cur={p:?}"
                );
            }
            prev_y = p.y;
            prev_z = p.z;
        }
    }
}
