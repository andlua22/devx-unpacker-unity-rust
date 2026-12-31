//! Config-driven `VehicleMonitor`, `CarWheelCollider` (`WheelAlign` + terrain suspension),
//! articulated tank turrets/rollers, player vs world-boss distinction, and smooth
//! 60fps `LocalVehiclePrediction` eliminating 20Hz helicopter/vehicle snapshot jitter.

use bevy::prelude::*;

use crate::audio_mgr::AudioManager;
use crate::config::{CarCfgEntry, GameConfigs, PlaneCfgEntry, TankCfgEntry};
use crate::effect_mgr::EffectMgr;
use crate::ingame::{InGameSimSet, SpawnedVehicleVisual};
use crate::states::AppState;
use crate::survival::SurvivalSessionState;
use crate::world_physics::{
    ReplicatedStructure, ReplicatedVehicle, TerrainColliderGrid, VehicleDriveInput,
    VehicleImpactEvent, VehicleImpactKind, VehicleKind, ground_vehicle_rotation,
    sample_surface_height, step_vehicle_kinematics, step_vehicle_kinematics_with_impact,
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
    pub rig_spawned: bool,
    pub livery_tinted: bool,
    pub driver_seat_node: Option<Entity>,
    pub was_driven: bool,
    pub prev_vel: Vec3,
    pub collision_sfx_cd: f32,
    pub maneuver_sfx_cd: f32,
    pub horn_cd: f32,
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
            .map_or(28.0, |kmh| kmh / 3.6);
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
            suspension_travel: kind.suspension_travel(),
            smash_speed: tank.map_or(0, |t| t.smash_speed),
            max_fly_height: plane.map_or(90.0, |p| p.max_fly_height.max(60.0)),
            heli_tilt_max_rad,
            rig_spawned: false,
            livery_tinted: false,
            driver_seat_node: None,
            was_driven: false,
            prev_vel: Vec3::ZERO,
            collision_sfx_cd: 0.0,
            maneuver_sfx_cd: 0.0,
            horn_cd: 0.0,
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

/// Returns true for the primary driver seat attach node (`seat_0`, `seats_0`, `seat1`) inside a vehicle GLB.
pub fn is_driver_seat_node(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "seat_0" | "seats_0" | "seat0" | "seat1"
    )
}

/// Containers inside a vehicle prefab that never hold chassis wheel pivots (e.g. turret or colliders).
fn is_non_wheel_subtree(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    matches!(
        low.as_str(),
        "tankturret"
            | "pao_y_rot"
            | "wheel colliders"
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

/// Computes bounded per-wheel micro-suspension travel relative to the tilted chassis contact plane.
pub fn compute_wheel_suspension_delta_rotated<'a>(
    chassis_pos: Vec3,
    chassis_rot: Quat,
    wheel_local_offset: Vec3,
    max_travel: f32,
    terrain: &TerrainColliderGrid,
    structures: impl IntoIterator<Item = &'a ReplicatedStructure>,
) -> f32 {
    let world_wheel = chassis_pos + chassis_rot * wheel_local_offset;
    let world_contact =
        chassis_pos + chassis_rot * Vec3::new(wheel_local_offset.x, 0.0, wheel_local_offset.z);
    let wheel_ground = sample_surface_height(
        terrain, structures, world_wheel.x, world_wheel.z, world_contact.y + max_travel,
    );
    (wheel_ground - world_contact.y).clamp(-max_travel, max_travel)
}

/// Computes bounded wheel suspension compression relative to chassis center ground clearance.
#[cfg(test)]
pub fn compute_wheel_suspension_delta(
    chassis_pos: Vec3,
    chassis_yaw: f32,
    wheel_local_offset: Vec3,
    max_travel: f32,
    terrain: &TerrainColliderGrid,
) -> f32 {
    compute_wheel_suspension_delta_rotated(
        chassis_pos,
        Quat::from_rotation_y(chassis_yaw),
        wheel_local_offset,
        max_travel,
        terrain,
        &[],
    )
}

/// Client-side frame-rate prediction for the locally driven vehicle (`survival.driving_vehicle_id`),
/// smoothing server 20Hz snapshot latency so helicopter flight and driving never jitter.
#[derive(Resource, Default, Debug)]
pub struct LocalVehiclePrediction {
    pub input: VehicleDriveInput,
    pub vehicle: Option<ReplicatedVehicle>,
    pub pending_impact: Option<VehicleImpactEvent>,
    pub horn_requested: bool,
    pub hud_boost_held: bool,
    pub smoothed_steer: f32,
    render_offset: Vec3,
    rotation_offset: Quat,
    prediction_age: f32,
    latency: f32,
    last_snapshot: Option<u32>,
}

impl LocalVehiclePrediction {
    /// Integrates one real-frame `dt` step and softly reconciles drift against the latest server snapshot.
    pub fn step_prediction(
        &mut self,
        driving_vehicle_id: u16,
        server_rep: Option<&ReplicatedVehicle>,
        snapshot_seq: u32,
        terrain: &TerrainColliderGrid,
        structures: &[ReplicatedStructure],
        dt: f32,
    ) {
        if driving_vehicle_id == 0 {
            *self = Self::default();
            return;
        }
        let Some(rep) = server_rep else {
            self.vehicle = None;
            return;
        };

        let clamped_dt = dt.clamp(0.0, 0.1);
        let init_needed = self
            .vehicle
            .as_ref()
            .is_none_or(|v| v.id != driving_vehicle_id || v.cfg_id != rep.cfg_id);
        if init_needed { self.last_snapshot = None; }
        let fresh = crate::net::transport::accept_sequence(&mut self.last_snapshot, snapshot_seq);
        if init_needed || fresh {
            let previous = self.vehicle.as_ref().map(|vehicle| (vehicle.model_origin() + self.render_offset, self.rotation_offset * vehicle.rotation()));
            self.vehicle = Some(rep.clone());
            self.prediction_age = 0.0;
            let predicted = self.vehicle.as_mut().unwrap();
            let lead = self.latency.clamp(0.0, 0.12);
            for step in 0..(lead * 30.0).ceil() as usize {
                step_vehicle_kinematics(terrain, structures, predicted, self.input, (lead - step as f32 / 30.0).min(1.0 / 30.0));
            }
            (self.render_offset, self.rotation_offset) = previous.filter(|(position, _)| !init_needed && position.distance_squared(predicted.model_origin()) < 16.0)
                .map_or((Vec3::ZERO, Quat::IDENTITY), |(position, rotation)| (position - predicted.model_origin(), rotation * predicted.rotation().inverse()));
        }

        if let Some(ref mut pred) = self.vehicle {
            let advance = clamped_dt.min((0.35 - self.prediction_age).max(0.0));
            self.prediction_age += advance;
            let substeps = (advance * 30.0).ceil().max(1.0) as u32;
            for _ in 0..substeps {
                if let Some(ev) = step_vehicle_kinematics_with_impact(
                    terrain,
                    structures,
                    pred,
                    self.input,
                    advance / substeps as f32,
                ) && self
                    .pending_impact
                    .is_none_or(|prev| ev.impact_speed > prev.impact_speed)
                {
                    self.pending_impact = Some(ev);
                }
            }
            let retain = (-12.0 * clamped_dt).exp();
            self.render_offset *= retain;
            self.rotation_offset = self.rotation_offset.slerp(Quat::IDENTITY, 1.0 - retain);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn active_pose(&self, driving_vehicle_id: u16) -> Option<(Vec3, f32)> {
        if driving_vehicle_id == 0 {
            return None;
        }
        self.vehicle
            .as_ref()
            .filter(|v| v.id == driving_vehicle_id)
            .map(|vehicle| {
                let forward = self.rotation_offset * vehicle.forward_xz();
                (vehicle.model_origin() + self.render_offset, forward.x.atan2(forward.z))
            })
    }

    /// Full 60fps predicted chassis origin, 3D attitude quaternion, and archetype for seat attachment.
    pub fn active_full_pose<'a>(
        &self,
        driving_vehicle_id: u16,
        terrain: Option<&TerrainColliderGrid>,
        structures: impl Iterator<Item = &'a ReplicatedStructure> + Clone,
    ) -> Option<(Vec3, Quat, VehicleKind)> {
        if driving_vehicle_id == 0 {
            return None;
        }
        self.vehicle
            .as_ref()
            .filter(|v| v.id == driving_vehicle_id)
            .map(|pv| {
                let rot = if !pv.kind.is_aircraft()
                    && !pv.kind.is_watercraft()
                    && let Some(t) = terrain
                {
                    self.rotation_offset * ground_vehicle_rotation(t, structures, pv)
                } else {
                    self.rotation_offset * pv.rotation()
                };
                (pv.model_origin() + self.render_offset, rot, pv.kind)
            })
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

#[cfg(test)]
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
    let dt = time.delta_secs().clamp(0.0, 0.1);
    let terrain = terrain_opt.as_deref();

    // 1. Step client-side prediction for the locally driven vehicle so motion stays locked to display Hz.
    if survival.driving_vehicle_id != 0 {
        pred.latency = client.rtt_ms * 0.0005;
        let rep = client.vehicles.get(&survival.driving_vehicle_id);
        let default_grid = TerrainColliderGrid::default();
        let grid_ref = terrain.unwrap_or(&default_grid);
        let structures: Vec<ReplicatedStructure> = client.structures.values().cloned().collect();
        pred.step_prediction(
            survival.driving_vehicle_id,
            rep,
            client.world_sync_seq.unwrap_or_default(),
            grid_ref,
            &structures,
            dt,
        );
    } else if pred.vehicle.is_some() {
        *pred = LocalVehiclePrediction::default();
    }

    // 2. Ensure VehicleMonitor + speed-attenuated steering + rolling wheel spin angles are updated.
    for (root, vis, mut tf, mon_opt) in &mut vehicle_q {
        if let Some(ref pv) = pred.vehicle
            && pv.id == vis.id
        {
            if !vis.kind.is_aircraft()
                && !vis.kind.is_watercraft()
                && let Some(t) = terrain
            {
                tf.rotation = pred.rotation_offset * ground_vehicle_rotation(t, client.structures.values(), pv);
            } else {
                tf.rotation = pred.rotation_offset * pv.rotation();
            }
            tf.translation = pv.model_origin() + pred.render_offset;
        }

        let Some(mut mon) = mon_opt else {
            let mut m = VehicleMonitor::from_configs(vis.kind, &configs);
            m.vehicle_cfg_id = vis.cfg_id;
            m.rig_spawned = true;
            commands.entity(root).insert(m);
            continue;
        };

        let (spd, steer_in, is_driven) = if let Some(ref pv) = pred.vehicle
            && pv.id == vis.id
        {
            (pv.forward_speed(), pred.input.steer, true)
        } else if let Some(rep) = client.vehicles.get(&vis.id) {
            (rep.forward_speed(), 0.0, rep.driver_id != 0)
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

/// Scans freshly spawned vehicle scenes for real wheel nodes, driver seat attach points (`seat_0`),
/// and low-LOD / particle-mesh helper proxies that must stay hidden.
#[allow(clippy::type_complexity)]
fn bind_gltf_wheels_system(
    mut commands: Commands,
    mut roots_q: Query<
        (Entity, &SpawnedVehicleVisual, Option<&mut VehicleMonitor>),
        Without<GltfWheelsBound>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    tf_q: Query<&Transform>,
) {
    for (root, vis, mut mon_opt) in &mut roots_q {
        let mut stack = vec![(root, false)];
        let mut visited = 0usize;
        let mut wheels = Vec::new();
        let mut hidden = Vec::new();
        let mut seat_node: Option<Entity> = None;
        while let Some((e, in_seats_subtree)) = stack.pop() {
            visited += 1;
            let mut next_in_seats = in_seats_subtree;
            if e != root
                && let Ok(name) = names_q.get(e)
            {
                let s = name.as_str();
                if is_hidden_proxy_node(s) {
                    hidden.push(e);
                    continue;
                }
                if seat_node.is_none() && is_driver_seat_node(s) {
                    seat_node = Some(e);
                }
                if s.eq_ignore_ascii_case("seats") {
                    next_in_seats = true;
                } else if is_non_wheel_subtree(s) {
                    continue;
                }
                if !next_in_seats
                    && vis.kind.has_real_wheels()
                    && let Ok(tf) = tf_q.get(e)
                    && let Some(role) = classify_wheel_node(s, tf.translation, vis.kind)
                {
                    wheels.push((e, role, tf.translation, tf.rotation));
                    // Do not recurse into child sub-meshes of an already bound wheel pivot.
                    continue;
                }
            }
            if let Ok(ch) = children_q.get(e) {
                stack.extend(ch.iter().map(|c| (c, next_in_seats)));
            }
        }
        // The glTF scene instance spawns asynchronously: wait until the node tree has materialized.
        if visited < 8 || (vis.kind.has_real_wheels() && wheels.is_empty() && visited < 12) {
            continue;
        }
        if let Some(ref mut mon) = mon_opt
            && seat_node.is_some()
        {
            mon.driver_seat_node = seat_node;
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
    client: Res<crate::net::transport::NetClientState>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    roots_q: Query<(&VehicleMonitor, &Transform), With<SpawnedVehicleVisual>>,
    mut wheels_q: Query<(&GltfWheel, &mut Transform), Without<SpawnedVehicleVisual>>,
) {
    for (wheel, mut tf) in &mut wheels_q {
        let Ok((mon, root_tf)) = roots_q.get(wheel.root) else {
            continue;
        };
        let scale_y = root_tf.scale.y.max(0.05);
        let susp = if wheel.suspension_scale > 0.0 {
            terrain_opt.as_deref().map_or(0.0, |t| {
                compute_wheel_suspension_delta_rotated(
                    root_tf.translation,
                    root_tf.rotation,
                    wheel.base_translation * root_tf.scale,
                    mon.suspension_travel,
                    t,
                    client.structures.values(),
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

const VEH_LOOP_IDLE_ID: i32 = 9101;
const VEH_LOOP_DRIVE_ID: i32 = 9102;
const VEH_LOOP_SURFACE_ID: i32 = 9103;

pub fn vehicle_idle_clip(kind: VehicleKind) -> &'static str {
    match kind {
        VehicleKind::GunshipHeli => "vehicle_zhishengji_feixingman",
        VehicleKind::HuracanSportsCar => "vehicle_lanbojini_daisu",
        k if k.is_watercraft() => "Vehicle_boat_daisu",
        k if k.is_tank() => "vehicle_kuanglongtk_daisu",
        _ => "vehicle_hanma_daisu",
    }
}

pub fn vehicle_drive_clip(kind: VehicleKind, boosting: bool) -> &'static str {
    match kind {
        VehicleKind::GunshipHeli => "vehicle_wzzhishengji_feixing",
        VehicleKind::HuracanSportsCar => {
            if boosting {
                "vehicle_paoche_jiashi"
            } else {
                "vehicle_lanbojini_fadong"
            }
        }
        VehicleKind::Speedboat => "vehicle_motorboat_jiashi",
        VehicleKind::WoodenBoat => "Vehicle_boat_xingshi",
        VehicleKind::CargoTruck => "vehicle_jipu_fadong",
        k if k.is_tank() => "vehicle_tank_xingshi",
        _ => "vehicle_hanma_fadong",
    }
}

pub fn vehicle_shutoff_clip(kind: VehicleKind) -> &'static str {
    match kind {
        VehicleKind::GunshipHeli => "vehicle_zhishengji_xihuo",
        VehicleKind::HuracanSportsCar => "vehicle_lanbojini_xihuo",
        k if k.is_watercraft() => "Vehicle_boat_xihuo",
        k if k.is_tank() => "vehicle_kuanglongtk_xihuo",
        _ => "vehicle_hanma_xihuo",
    }
}

pub fn vehicle_horn_clip(kind: VehicleKind) -> &'static str {
    match kind {
        VehicleKind::HuracanSportsCar => "vehicle_lanbojini_laba",
        k if k.is_watercraft() => "vehicle_huolun_mingdi",
        _ => "vehicle_hanma_laba",
    }
}

pub fn vehicle_impact_clip(kind: VehicleKind, impact: VehicleImpactKind) -> &'static str {
    match impact {
        VehicleImpactKind::Shoreline => "Vehicle_boat_ludi",
        VehicleImpactKind::HardLandingWater => "vehicle_common_zhuishui",
        VehicleImpactKind::HardLandingGround => {
            if kind.is_aircraft() {
                "Vehicle_zhishengji_zhuangying"
            } else {
                "vehicle_common_zhuidi"
            }
        }
        VehicleImpactKind::WallOrObstacle => match kind {
            k if k.is_watercraft() => "Vehicle_boat_zhuangqiang",
            k if k.is_tank() => "vehicle_kuanglongtk_zhuangji",
            k if k.is_aircraft() => "Vehicle_zhishengji_zhuangying",
            _ => "vehicle_common_zhuangqiang",
        },
    }
}

/// Drives continuous spatial engine idle + speed/throttle-pitched propulsion + water-wave / tire-surface
/// loops, horn (`[H]` / HUD button), sharp-turn / brake squeals, and collision impact audio & VFX.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn drive_vehicle_audio_and_impacts_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    configs: Res<GameConfigs>,
    survival: Res<SurvivalSessionState>,
    client: Res<crate::net::transport::NetClientState>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    mut pred: ResMut<LocalVehiclePrediction>,
    mut audio: ResMut<AudioManager>,
    mut fx: ResMut<EffectMgr>,
    mut vehicles_q: Query<(Entity, &SpawnedVehicleVisual, &Transform, &mut VehicleMonitor)>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.1);
    let modal_open = survival.screen_blocks_input();
    let want_local_horn =
        (!modal_open && keys.just_pressed(KeyCode::KeyH)) || std::mem::take(&mut pred.horn_requested);

    for (root, vis, tf, mut mon) in &mut vehicles_q {
        mon.collision_sfx_cd = (mon.collision_sfx_cd - dt).max(0.0);
        mon.maneuver_sfx_cd = (mon.maneuver_sfx_cd - dt).max(0.0);
        mon.horn_cd = (mon.horn_cd - dt).max(0.0);

        let is_local_driven = survival.driving_vehicle_id == vis.id;
        let (is_driven, hp_alive, cur_vel, fwd_speed, throttle_in, steer_in, boost_in, ascend_in) =
            if is_local_driven && let Some(ref pv) = pred.vehicle && pv.id == vis.id {
                (
                    true,
                    pv.hp > 0,
                    pv.velocity,
                    pv.forward_speed(),
                    pred.input.throttle,
                    pred.input.steer,
                    pred.input.boost,
                    pred.input.ascend,
                )
            } else if let Some(rep) = client.vehicles.get(&vis.id) {
                (
                    rep.driver_id != 0,
                    rep.hp > 0,
                    rep.velocity,
                    rep.forward_speed(),
                    0.0,
                    0.0,
                    false,
                    false,
                )
            } else {
                (false, false, Vec3::ZERO, 0.0, 0.0, 0.0, false, false)
            };

        if !is_driven || !hp_alive {
            if mon.was_driven {
                audio.play_named_at_pos(
                    vehicle_shutoff_clip(vis.kind),
                    tf.translation,
                    55.0,
                    0.62,
                );
            }
            audio.set_loop_on_target(VEH_LOOP_IDLE_ID, "", root, 0.0, 0.0, 1.0);
            audio.set_loop_on_target(VEH_LOOP_DRIVE_ID, "", root, 0.0, 0.0, 1.0);
            audio.set_loop_on_target(VEH_LOOP_SURFACE_ID, "", root, 0.0, 0.0, 1.0);
            mon.was_driven = false;
            mon.prev_vel = cur_vel;
            continue;
        }

        let abs_speed = fwd_speed.abs();
        let ref_top_speed = match vis.kind {
            VehicleKind::HuracanSportsCar => 26.0,
            VehicleKind::GunshipHeli => 24.0,
            VehicleKind::Speedboat => 20.0,
            VehicleKind::WoodenBoat => 14.0,
            k if k.is_tank() => 12.0,
            _ => 18.0,
        };
        let speed_norm = (abs_speed / ref_top_speed).clamp(0.0, 1.15);
        let drive_effort = speed_norm
            .max(throttle_in.abs() * 0.55)
            .max(if vis.kind.is_aircraft() && ascend_in { 0.65 } else { 0.0 });

        // 1. Continuous idle engine rumble (crossfades smoothly into propulsion loop with RPM).
        let idle_vol = (0.48 * (1.0 - (speed_norm * 0.60).min(0.60))).clamp(0.14, 0.52);
        let idle_pitch = 0.94 + speed_norm * 0.22;
        audio.set_loop_on_target(
            VEH_LOOP_IDLE_ID,
            vehicle_idle_clip(vis.kind),
            root,
            72.0,
            idle_vol,
            idle_pitch,
        );

        // 2. Continuous propulsion / rotor / engine-under-load loop with realistic RPM pitch.
        if drive_effort > 0.05 || vis.kind.is_aircraft() {
            let prop_vol = (0.20 + 0.62 * drive_effort).clamp(0.18, 0.86);
            let prop_pitch =
                0.78 + 0.62 * speed_norm + if boost_in && throttle_in > 0.1 { 0.14 } else { 0.0 };
            audio.set_loop_on_target(
                VEH_LOOP_DRIVE_ID,
                vehicle_drive_clip(vis.kind, boost_in && throttle_in > 0.1),
                root,
                95.0,
                prop_vol,
                prop_pitch,
            );
        } else {
            audio.set_loop_on_target(VEH_LOOP_DRIVE_ID, "", root, 0.0, 0.0, 1.0);
        }

        // 3. Continuous hull water waves (`Vehicle_boat_shuipachuan`) or tire terrain rolling loop.
        let pos = tf.translation;
        if vis.kind.is_watercraft() {
            if abs_speed > 0.45 {
                let shallow_scrape = terrain_opt.as_deref().is_some_and(|t| {
                    t.seafloor_y(pos.x, pos.z) > t.water_surface_y(pos.xz()) - 0.55
                });
                let surf_clip = if shallow_scrape {
                    "Vehicle_boat_ludi"
                } else {
                    "Vehicle_boat_shuipachuan"
                };
                let surf_vol = (0.22 + 0.62 * speed_norm).clamp(0.20, 0.84);
                let surf_pitch = 0.86 + 0.44 * speed_norm;
                audio.set_loop_on_target(
                    VEH_LOOP_SURFACE_ID,
                    surf_clip,
                    root,
                    75.0,
                    surf_vol,
                    surf_pitch,
                );
            } else {
                audio.set_loop_on_target(VEH_LOOP_SURFACE_ID, "", root, 0.0, 0.0, 1.0);
            }
        } else if !vis.kind.is_aircraft() && abs_speed > 0.85 {
            let surf_clip = if let Some(t) = terrain_opt.as_deref() {
                let sea_y = t.water_surface_y(pos.xz());
                if pos.y < sea_y + 0.12 {
                    "vehicle_drive_shui"
                } else if pos.y < sea_y + 1.8 {
                    "vehicle_drive_shamo"
                } else if pos.y > sea_y + 16.0 {
                    "vehicle_drive_yinglu"
                } else {
                    "vehicle_drive_caodi"
                }
            } else {
                "vehicle_drive_caodi"
            };
            let surf_vol = (0.14 + 0.50 * speed_norm).clamp(0.12, 0.66);
            let surf_pitch = 0.85 + 0.42 * speed_norm;
            audio.set_loop_on_target(
                VEH_LOOP_SURFACE_ID,
                surf_clip,
                root,
                60.0,
                surf_vol,
                surf_pitch,
            );
        } else {
            audio.set_loop_on_target(VEH_LOOP_SURFACE_ID, "", root, 0.0, 0.0, 1.0);
        }

        // 4. Horn (`[H]` or HUD horn button) + hard-brake / sharp-turn maneuver SFX.
        if is_local_driven && want_local_horn && mon.horn_cd <= 0.0 {
            mon.horn_cd = 0.65;
            audio.play_named_at_pos(vehicle_horn_clip(vis.kind), pos, 95.0, 0.85);
        }
        if is_local_driven && mon.maneuver_sfx_cd <= 0.0 && !vis.kind.is_aircraft() {
            let opposing_pedal =
                (throttle_in < -0.25 && fwd_speed > 6.5) || (throttle_in > 0.25 && fwd_speed < -4.5);
            if opposing_pedal {
                mon.maneuver_sfx_cd = 1.1;
                let brake_clip = match vis.kind {
                    VehicleKind::HuracanSportsCar => "vehicle_lanbojini_jisha",
                    k if k.is_watercraft() => "Vehicle_boat_jiting",
                    _ => "vehicle_hanma_jisha",
                };
                audio.play_named_at_pos(brake_clip, pos, 65.0, 0.68);
            } else if steer_in.abs() > 0.78 && abs_speed > 9.0 && !vis.kind.is_tank() {
                mon.maneuver_sfx_cd = 1.25;
                let turn_clip = match vis.kind {
                    VehicleKind::HuracanSportsCar => "vehicle_lanbojini_jizhuanwan",
                    k if k.is_watercraft() => "Vehicle_boat_jizhuanwan",
                    _ => "vehicle_hanma_jizhuanwan",
                };
                audio.play_named_at_pos(turn_clip, pos, 65.0, 0.58);
            }
        }

        // 5. Collision / shoreline / hard-landing impact audio & VFX.
        let impact_ev = if is_local_driven {
            pred.pending_impact.take()
        } else if mon.was_driven && dt > 0.001 {
            let dv = (mon.prev_vel - cur_vel).length();
            (dv >= 3.8).then_some(VehicleImpactEvent {
                kind: VehicleImpactKind::WallOrObstacle,
                impact_speed: dv,
            })
        } else {
            None
        };
        if let Some(ev) = impact_ev
            && mon.collision_sfx_cd <= 0.0
        {
            mon.collision_sfx_cd = 0.38;
            let vol = (ev.impact_speed / 10.5).clamp(0.42, 0.98);
            let clip = vehicle_impact_clip(vis.kind, ev.kind);
            audio.play_named_at_pos(clip, pos, 88.0, vol);
            if ev.kind == VehicleImpactKind::Shoreline && ev.impact_speed >= 5.2 {
                audio.play_named_at_pos("Vehicle_boat_zhuangqiang", pos, 85.0, vol * 0.85);
            } else if ev.kind == VehicleImpactKind::WallOrObstacle
                && ev.impact_speed >= 8.5
                && !vis.kind.is_watercraft()
                && !vis.kind.is_tank()
            {
                audio.play_named_at_pos("Vehicle_Common_bolisui", pos, 75.0, vol * 0.80);
            }
            let vfx_id = if vis.kind.is_watercraft()
                || ev.kind == VehicleImpactKind::HardLandingWater
            {
                20
            } else {
                4
            };
            fx.play_effect_at_world_pos(vfx_id, pos + Vec3::Y * 0.55, 0.0, Some(&configs));
        }

        mon.was_driven = true;
        mon.prev_vel = cur_vel;
    }
}

/// Registers client vehicle monitor, wheel alignment, continuous vehicle audio, and local prediction.
pub struct VehicleMonitorPlugin;

impl Plugin for VehicleMonitorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LocalVehiclePrediction>().add_systems(
            Update,
            (
                attach_and_update_vehicle_monitors_system,
                bind_gltf_wheels_system,
                drive_gltf_wheels_system,
                drive_vehicle_audio_and_impacts_system,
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
    fn correction_preserves_render_pose_freezes_on_loss_and_resets_on_exit() {
        let terrain = TerrainColliderGrid::default();
        let tables = crate::sim::tables::GameTables::shared();
        let gunship = VehicleKind::GunshipHeli.vehicle_cfg_id();
        let mut server = ReplicatedVehicle::spawn(&tables, 1, gunship, Vec3::ZERO, 0.0).unwrap();
        server.driver_id = 1;
        server.velocity = Vec3::Z * 8.0;
        server.pos.y += 12.0;
        let id = server.id;
        let mut prediction = LocalVehiclePrediction::default();
        prediction.step_prediction(id, Some(&server), u32::MAX, &terrain, &[], 0.0);
        let original = prediction.active_pose(id).unwrap();
        server.pos.x += 0.6;
        server.yaw += 0.22;
        prediction.step_prediction(id, Some(&server), 0, &terrain, &[], 0.0);
        let corrected = prediction.active_pose(id).unwrap();
        assert!(corrected.0.distance(original.0) < 0.001 && (corrected.1 - original.1).sin().abs() < 0.001);
        assert!(prediction.vehicle.as_ref().unwrap().pos.distance(server.pos) < 0.001);
        for _ in 0..60 { prediction.step_prediction(id, Some(&server), 0, &terrain, &[], 1.0 / 60.0); }
        let stopped = prediction.vehicle.clone().unwrap();
        server.pos.x += 22.0;
        prediction.step_prediction(id, Some(&server), u32::MAX, &terrain, &[], 0.1);
        assert_eq!(prediction.vehicle.as_ref(), Some(&stopped));
        prediction.step_prediction(0, None, 0, &terrain, &[], 0.1);
        assert!(prediction.active_pose(id).is_none());
    }

    #[test]
    fn player_vehicles_are_strictly_separated_from_static_prop_and_boss_models() {
        let tables = crate::sim::tables::GameTables::shared();
        let stem = |kind: VehicleKind| {
            ReplicatedVehicle::spawn(&tables, 1, kind.vehicle_cfg_id(), Vec3::ZERO, 0.0).unwrap().glb_stem
        };
        assert_eq!(&*stem(VehicleKind::OffroadJeep), "hanma");
        assert_eq!(&*stem(VehicleKind::CargoTruck), "car_lianfahuojianche_01");
        assert_eq!(
            &*stem(VehicleKind::HuracanSportsCar),
            "car_huracanpaoche_01_haiwai"
        );
        assert_eq!(&*stem(VehicleKind::ArmoredTank), "car_kuanglongtk_01");
        assert_eq!(&*stem(VehicleKind::CustomShopTank), "car_legaotk_01");
        assert_eq!(&*stem(VehicleKind::GunshipHeli), "plane_wuzhuangzsj_01");

        let assets_root = crate::config::resolve_assets_root();
        for raw in 0..=7u8 {
            let vk = VehicleKind::from_u8(raw);
            let stem = stem(vk);
            assert!(
                !matches!(
                    &*stem,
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
        let mut airborne_srv = ReplicatedVehicle {
            id: 3,
            cfg_id: VehicleKind::GunshipHeli.vehicle_cfg_id(),
            kind: VehicleKind::GunshipHeli,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, ground + 12.0, 0.0),
            yaw: 0.0,
            velocity: Vec3::ZERO,
            hp: 650,
            max_hp: 650,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 1,
            attitude: default(),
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
            pred.step_prediction(3, Some(&airborne_srv), 1, &terrain, &[], 1.0 / 60.0);
        }
        airborne_srv = pred.vehicle.clone().unwrap();
        assert!(airborne_srv.attitude.pitch > 0.05);
        assert!(airborne_srv.attitude.roll > 0.05);
        let nose = airborne_srv.rotation() * Vec3::Z;
        assert!(nose.y < -0.02, "Forward nose vector must tilt downward on W: {nose:?}");
        let right_wing = airborne_srv.rotation() * Vec3::NEG_X;
        assert!(right_wing.y < -0.02, "Right wing must dip on D: {right_wing:?}");

        // S in air -> negative pitch (nose up)
        pred.input.throttle = -1.0;
        pred.input.steer = 0.0;
        for frame in 0..45 {
            step_vehicle_kinematics(&terrain, &[], &mut airborne_srv, pred.input, 1.0 / 60.0);
            pred.step_prediction(3, Some(&airborne_srv), frame / 3 + 2, &terrain, &[], 1.0 / 60.0);
        }
        assert!(pred.vehicle.as_ref().unwrap().attitude.pitch < -0.05);

        // Grounded -> levels smoothly back to zero
        let mut grounded_srv = airborne_srv;
        grounded_srv.pos.y = ground + 0.05;
        pred.vehicle.as_mut().unwrap().pos.y = ground + 0.05;
        for frame in 0..60 {
            step_vehicle_kinematics(&terrain, &[], &mut grounded_srv, pred.input, 1.0 / 60.0);
            pred.step_prediction(3, Some(&grounded_srv), frame / 3 + 20, &terrain, &[], 1.0 / 60.0);
        }
        assert!(pred.vehicle.as_ref().unwrap().attitude.pitch.abs() < 0.02);
        assert!(pred.vehicle.as_ref().unwrap().attitude.roll.abs() < 0.02);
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
            cfg_id: VehicleKind::GunshipHeli.vehicle_cfg_id(),
            kind: VehicleKind::GunshipHeli,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, terrain.ground_y(0.0, 0.0) + 1.0, 0.0),
            yaw: 0.0,
            velocity: Vec3::ZERO,
            hp: 650,
            max_hp: 650,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 1,
            attitude: default(),
            weapon_cooldown: 0.0,
        };

        let mut prev_y = srv.pos.y;
        let mut prev_z = srv.pos.z;
        for frame in 0..120 {
            if frame % 3 == 0 {
                // Server advances on its coarser 20Hz cadence (dt = 0.05s every 3 render frames).
                step_vehicle_kinematics(&terrain, &[], &mut srv, pred.input, 0.05);
            }
            pred.step_prediction(3, Some(&srv), frame / 3, &terrain, &[], 1.0 / 60.0);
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

    #[test]
    fn all_vehicle_idle_drive_surface_horn_and_collision_audio_clips_exist_on_disk() {
        let audio = AudioManager::scan_assets_audio();
        for raw in 0..=7u8 {
            let kind = VehicleKind::from_u8(raw);
            for clip in [
                vehicle_idle_clip(kind),
                vehicle_drive_clip(kind, false),
                vehicle_drive_clip(kind, true),
                vehicle_shutoff_clip(kind),
                vehicle_horn_clip(kind),
                vehicle_impact_clip(kind, VehicleImpactKind::WallOrObstacle),
                vehicle_impact_clip(kind, VehicleImpactKind::Shoreline),
                vehicle_impact_clip(kind, VehicleImpactKind::HardLandingGround),
                vehicle_impact_clip(kind, VehicleImpactKind::HardLandingWater),
            ] {
                assert!(
                    audio.resolve_clip_asset_path(clip).is_some(),
                    "missing vehicle audio clip `{clip}` for {kind:?}"
                );
            }
        }
        for surface_clip in [
            "Vehicle_boat_shuipachuan",
            "Vehicle_boat_ludi",
            "vehicle_drive_shui",
            "vehicle_drive_shamo",
            "vehicle_drive_caodi",
            "vehicle_drive_yinglu",
            "Vehicle_Common_bolisui",
        ] {
            assert!(
                audio.resolve_clip_asset_path(surface_clip).is_some(),
                "missing surface/crash clip `{surface_clip}`"
            );
        }
    }
}
