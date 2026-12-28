//! Boss Helicopter (`SystemHelicopterMgr` / `SystemHelicopterBehaviourController`),
//! Boss Tank & Donate/Custom Shop Tanks (`SystemTankMgr` / `TankCfg` / `VehicleCfg`),
//! Coastal Boats (`ShipCfg` / `FreighterCfg` / `BoatController`), and GLTF `devx_auto_rotation`
//! rotor/turret/wheel animation drivers for Bevy `0.20.1`.

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::gltf::GltfExtras;
use bevy::image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor};
use bevy::math::Affine2;
use bevy::prelude::*;
use serde_json::Value;

use crate::audio_mgr::AudioManager;
use crate::config::{GameConfigs, TankCfgEntry, VehicleCfgEntry};
use crate::effect_mgr::EffectMgr;
use crate::ingame::{
    ArenaFollowCamera, ArenaSharedAssets, SpawnedEnemyVisual, SpawnedVehicleVisual,
    spawn_colored_beam,
};
use crate::net::protocol::{OP_HIT_ENEMY, OP_HIT_VEHICLE};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::vehicle_monitor::LocalVehiclePrediction;
use crate::vehicle_combat::VehicleCombatTable;
use crate::world_physics::{
    EnemyKind, ReplicatedVehicle, SEA_LEVEL_Y, TerrainColliderGrid, VehicleKind, WorldHitTarget,
    map_world_spec, raycast_vehicles, raycast_world, resolve_world_or_vehicle_hit,
};

/// Registers `devx_auto_rotation` drivers, world boss VFX/SFX/wreck swaps, custom shop tank
/// preset cycling & 4-part armor state, Huracán paint skins, and the coastal patrol freighter.
pub struct BossVehiclesPlugin;

impl Plugin for BossVehiclesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CustomTankRegistry>()
            .init_resource::<HuracanSkinRegistry>()
            .init_resource::<OffroadCarSkinRegistry>()
            .init_resource::<CoastalFreighterState>()
            .init_resource::<VehicleCombatTable>()
            .add_systems(
                OnEnter(AppState::LoadingScene),
                (init_boss_and_vehicle_registries, load_vehicle_combat_catalog),
            )
            .add_systems(
                OnEnter(AppState::InGame),
                (
                    init_boss_and_vehicle_registries,
                    load_vehicle_combat_catalog,
                    spawn_coastal_freighter_visual,
                )
                    .chain(),
            )
            .add_systems(
                Update,
                (
                    bind_and_drive_gltf_auto_rotations_system,
                    handle_custom_tank_and_boat_controls_system,
                    apply_custom_shop_tank_livery_system,
                    drive_boss_and_tank_controllers_system,
                    animate_watercraft_lods_and_freighter_system,
                )
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

fn load_vehicle_combat_catalog(mut commands: Commands) {
    let cfg_dir = crate::config::resolve_assets_root().join("config");
    match VehicleCombatTable::from_config_dir(&cfg_dir) {
        Ok(table) => {
            commands.insert_resource(table);
        }
        Err(err) => {
            bevy::log::error!("failed to load vehicle combat catalog: {err}");
        }
    }
}

/// Extracted from `node.extras.devx_auto_rotation` (`AutoRotation` MonoBehaviour in RH space).
#[derive(Component, Debug, Clone)]
pub struct GltfAutoRotation {
    pub axis: Vec3,
    pub speed_deg_per_sec: f32,
    pub unity_enabled: bool,
}

#[derive(Component)]
struct GltfAutoRotationChecked;

#[derive(Component)]
struct ArticulatedRestRotation(Quat);

/// Parses `{"devx_auto_rotation":{"axis":[x,y,z],"speed_deg_per_frame":f,"unity_enabled":b}}`.
pub fn parse_devx_auto_rotation(raw_extras: &str) -> Option<GltfAutoRotation> {
    let parsed: Value = serde_json::from_str(raw_extras).ok()?;
    let cfg = parsed.get("devx_auto_rotation")?;
    let axis_arr = cfg.get("axis")?.as_array()?;
    if axis_arr.len() != 3 {
        return None;
    }
    let axis = Vec3::new(
        axis_arr[0].as_f64()? as f32,
        axis_arr[1].as_f64()? as f32,
        axis_arr[2].as_f64()? as f32,
    );
    let len_sq = axis.length_squared();
    if len_sq < 1e-6 || !axis.is_finite() {
        return None;
    }
    let speed_deg_per_sec = cfg
        .get("speed_deg_per_frame")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as f32;
    let unity_enabled = cfg
        .get("unity_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    Some(GltfAutoRotation {
        axis: axis / len_sq.sqrt(),
        speed_deg_per_sec,
        unity_enabled,
    })
}

/// Applies one frame step of local right-handed axis rotation from [`GltfAutoRotation`].
pub fn apply_gltf_auto_rotation_step(auto_rot: &GltfAutoRotation, tf: &mut Transform, dt: f32) {
    if let Ok(dir) = Dir3::new(auto_rot.axis) {
        tf.rotate_local_axis(dir, auto_rot.speed_deg_per_sec.to_radians() * dt);
    }
}

/// Joined preset record combining `cfg.VehicleCfg.json` (`vehicleType == 4`) and `cfg.TankCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct CustomTankPreset {
    pub id: i32,
    pub name: String,
    pub icon: String,
    pub price: i32,
    pub max_hp: f32,
    pub max_speed: f32,
    pub slow_speed: f32,
    pub smash_speed: i32,
    pub gun_id: i32,
    pub turret_id: i32,
    pub box_id: i32,
    pub shoot_vfx: String,
    pub part_hps: [i32; 4],
    pub part_max_hps: [i32; 4],
    pub model_stem: &'static str,
    pub visual_scale: f32,
    pub apply_tint: bool,
    pub livery_tint: Color,
}

/// Registry of all 9 custom donate/shop tank configurations + active selection & 4-part armor.
#[derive(Resource, Debug, Clone, Default)]
pub struct CustomTankRegistry {
    pub presets: Vec<CustomTankPreset>,
    pub active_idx: usize,
}

fn tank_model_and_scale(id: i32) -> (&'static str, f32, bool) {
    match id {
        86009 => ("car_kuanglongtk_01", 0.65, false),
        86014 => ("car_kuanglongtk_01", 0.65, true),
        86013 => ("car_legaotk_01", 0.72, false),
        86024 => ("car_legaotk_01", 0.72, true),
        86017 => ("car_baihutank_01", 0.72, false),
        86022 => ("car_longaojiuzhoutanke_01", 0.66, false),
        86025 => ("car_jixieguofengtk", 0.65, false),
        86029 => ("car_shuangshengsonggetanke_01", 0.72, false),
        86031 => ("car_jixiegongditanke_01", 0.68, false),
        _ => ("car_legaotk_01", 0.72, false),
    }
}

fn tank_livery_tint(id: i32) -> Color {
    match id {
        86009 | 86014 => Color::srgb(0.96, 0.34, 0.24), // Crimson Dragon / Trial
        86013 | 86024 => Color::srgb(0.46, 0.74, 0.42), // Digital Camo / Trial
        86017 => Color::srgb(0.92, 0.94, 0.98),         // White Tiger
        86022 => Color::srgb(0.30, 0.64, 0.98),         // Thunder Blue
        86025 => Color::srgb(0.28, 0.86, 0.62),         // Jade Mecha
        86029 => Color::srgb(0.98, 0.80, 0.28),         // Lunar Gold
        86031 => Color::srgb(0.34, 0.38, 0.46),         // Cyber Charcoal
        _ => Color::srgb(0.75, 0.78, 0.82),
    }
}

impl CustomTankRegistry {
    /// Builds presets from decoded `VehicleCfg` (`vehicleType == 4`) and `TankCfg` tables.
    pub fn from_configs(vehicles: &[VehicleCfgEntry], tanks: &[TankCfgEntry]) -> Self {
        let mut presets = Vec::new();
        for v in vehicles.iter().filter(|v| v.vehicle_type == 4) {
            let tank_opt = tanks.iter().find(|t| t.id == v.id);
            let mut part_max_hps = [0_i32; 4];
            for (slot, part) in v.vehicle_parts.iter().take(4).enumerate() {
                part_max_hps[slot] = part.hp;
            }
            let (model_stem, visual_scale, apply_tint) = tank_model_and_scale(v.id);
            presets.push(CustomTankPreset {
                id: v.id,
                name: v.name.clone(),
                icon: v.icon.clone(),
                price: v.garage_shop_price,
                max_hp: v.max_hp,
                max_speed: v.max_speed,
                slow_speed: tank_opt.map_or(0.0, |t| t.slow_speed),
                smash_speed: tank_opt.map_or(0, |t| t.smash_speed),
                gun_id: tank_opt.map_or(0, |t| t.gun_id),
                turret_id: tank_opt.map_or(0, |t| t.turret_id),
                box_id: tank_opt.map_or(0, |t| t.box_id),
                shoot_vfx: tank_opt.map_or_else(String::new, |t| t.tank_gun_shoot_name.clone()),
                part_hps: part_max_hps,
                part_max_hps,
                model_stem,
                visual_scale,
                apply_tint,
                livery_tint: tank_livery_tint(v.id),
            });
        }
        // Default to 86013 (`car_legaotk_01`) so `CustomShopTank` spawns visually distinct from `ArmoredTank` (`86009`).
        let active_idx = presets.iter().position(|p| p.id == 86013).unwrap_or(0);
        Self {
            presets,
            active_idx,
        }
    }

    pub fn current(&self) -> Option<&CustomTankPreset> {
        self.presets.get(self.active_idx)
    }

    pub fn cycle_next(&mut self) {
        if !self.presets.is_empty() {
            self.active_idx = (self.active_idx + 1) % self.presets.len();
        }
    }

    #[allow(dead_code)]
    pub fn damage_part(&mut self, part_idx: usize, dmg: i32) -> i32 {
        let Some(cur) = self.presets.get_mut(self.active_idx) else {
            return 0;
        };
        if part_idx >= cur.part_hps.len() {
            return 0;
        }
        cur.part_hps[part_idx] = (cur.part_hps[part_idx] - dmg.max(0)).max(0);
        cur.part_hps[part_idx]
    }
}

#[derive(Component)]
struct CustomTankLiveryApplied {
    preset_id: i32,
    model_stem: &'static str,
    cloned: bool,
}

#[derive(Component)]
struct TankTrackMaterialCloned;

/// Official Lamborghini Huracán (`car_huracanpaoche_*`) & supercar CDN models + custom paint finishes.
#[derive(Debug, Clone)]
pub struct HuracanSkinPreset {
    pub id: i32,
    pub name: String,
    pub model_stem: &'static str,
    pub visual_scale: f32,
    pub apply_tint: bool,
    pub base_color: Color,
    pub metallic: f32,
    pub roughness: f32,
}

/// Active Huracán model/paint skin selection cycled via `[K]` while driving [`VehicleKind::HuracanSportsCar`].
#[derive(Resource, Debug, Clone)]
pub struct HuracanSkinRegistry {
    pub presets: Vec<HuracanSkinPreset>,
    pub active_idx: usize,
}

impl Default for HuracanSkinRegistry {
    fn default() -> Self {
        Self {
            presets: vec![
                HuracanSkinPreset {
                    id: 86045,
                    name: "Huracan Pearl (86045)".to_owned(),
                    model_stem: "car_huracanpaoche_01_haiwai",
                    visual_scale: 0.92,
                    apply_tint: false,
                    base_color: Color::WHITE,
                    metallic: 0.85,
                    roughness: 0.18,
                },
                HuracanSkinPreset {
                    id: 86047,
                    name: "Huracan Supreme Gold (86047)".to_owned(),
                    model_stem: "car_huracanpaoche_02",
                    visual_scale: 0.92,
                    apply_tint: false,
                    base_color: Color::WHITE,
                    metallic: 0.90,
                    roughness: 0.14,
                },
                HuracanSkinPreset {
                    id: 86049,
                    name: "Huracan Blaze Edition (86049)".to_owned(),
                    model_stem: "car_huracanpaoche_03_haiwai",
                    visual_scale: 0.92,
                    apply_tint: false,
                    base_color: Color::WHITE,
                    metallic: 0.82,
                    roughness: 0.18,
                },
                HuracanSkinPreset {
                    id: 86008,
                    name: "Starry Supercar (86008)".to_owned(),
                    model_stem: "car_xingkongpaoche_1",
                    visual_scale: 0.92,
                    apply_tint: false,
                    base_color: Color::WHITE,
                    metallic: 0.86,
                    roughness: 0.16,
                },
                HuracanSkinPreset {
                    id: 86050,
                    name: "Huracan Verde Mantis".to_owned(),
                    model_stem: "car_huracanpaoche_01_haiwai",
                    visual_scale: 0.92,
                    apply_tint: true,
                    base_color: Color::srgb(0.42, 0.98, 0.34),
                    metallic: 0.84,
                    roughness: 0.17,
                },
            ],
            active_idx: 0,
        }
    }
}

impl HuracanSkinRegistry {
    pub fn current(&self) -> Option<&HuracanSkinPreset> {
        self.presets.get(self.active_idx)
    }

    pub fn cycle_next(&mut self) {
        if !self.presets.is_empty() {
            self.active_idx = (self.active_idx + 1) % self.presets.len();
        }
    }
}

/// Official CDN offroad / sedan / SUV chassis variants cycled via `[K]` while driving [`VehicleKind::OffroadJeep`].
#[derive(Debug, Clone)]
pub struct OffroadCarSkinPreset {
    pub id: i32,
    pub name: String,
    pub model_stem: &'static str,
    pub visual_scale: f32,
}

#[derive(Resource, Debug, Clone)]
pub struct OffroadCarSkinRegistry {
    pub presets: Vec<OffroadCarSkinPreset>,
    pub active_idx: usize,
}

impl Default for OffroadCarSkinRegistry {
    fn default() -> Self {
        Self {
            presets: vec![
                OffroadCarSkinPreset {
                    id: 86001,
                    name: "Armored Humvee (86001)".to_owned(),
                    model_stem: "hanma",
                    visual_scale: 0.88,
                },
                OffroadCarSkinPreset {
                    id: 86002,
                    name: "Bull War Car (86002)".to_owned(),
                    model_stem: "car_jiaoche_1",
                    visual_scale: 0.95,
                },
                OffroadCarSkinPreset {
                    id: 86026,
                    name: "Esports Carnival SUV (86026)".to_owned(),
                    model_stem: "car_dianjingkuanghuansuv_01",
                    visual_scale: 0.95,
                },
            ],
            active_idx: 0,
        }
    }
}

impl OffroadCarSkinRegistry {
    pub fn current(&self) -> Option<&OffroadCarSkinPreset> {
        self.presets.get(self.active_idx)
    }

    pub fn cycle_next(&mut self) {
        if !self.presets.is_empty() {
            self.active_idx = (self.active_idx + 1) % self.presets.len();
        }
    }
}

/// Resolves the active official CDN GLB stem and uniform visual scale for a spawned player vehicle:
/// the model of its row, or the selected `[K]` skin on a row its chassis was built from.
pub fn resolve_active_vehicle_model<'a>(
    vehicle: &'a ReplicatedVehicle,
    tanks: Option<&CustomTankRegistry>,
    huracans: Option<&HuracanSkinRegistry>,
    offroads: Option<&OffroadCarSkinRegistry>,
) -> (&'a str, f32) {
    let kind = vehicle.kind;
    let skin: Option<(&'a str, f32)> = match kind {
        _ if !vehicle.is_chassis_row() => None,
        VehicleKind::CustomShopTank => tanks
            .and_then(CustomTankRegistry::current)
            .map(|p| (p.model_stem, p.visual_scale)),
        VehicleKind::HuracanSportsCar => huracans
            .and_then(HuracanSkinRegistry::current)
            .map(|s| (s.model_stem, s.visual_scale)),
        VehicleKind::OffroadJeep => offroads
            .and_then(OffroadCarSkinRegistry::current)
            .map(|o| (o.model_stem, o.visual_scale)),
        _ => None,
    };
    skin.unwrap_or((&vehicle.glb_stem, kind.visual_scale()))
}

/// Scrolls `npc_boss_1_lvdai` caterpillar track UV offset monotonically with signed travel distance,
/// matching C# `TankVehicle.Update` (`_cacheOffset.y`).
pub fn advance_track_uv_offset(cur: f32, signed_forward_dist: f32) -> f32 {
    (cur + signed_forward_dist * 0.45).rem_euclid(1.0)
}

/// Coastal patrolling freighter state (`BoatController` driven by `cfg.FreighterCfg.json`).
#[derive(Resource, Debug, Clone)]
pub struct CoastalFreighterState {
    pub active: bool,
    pub pos: Vec3,
    pub yaw: f32,
    pub orbit_center_xz: Vec2,
    pub sea_level_y: f32,
    pub orbit_angle: f32,
    pub orbit_radius: f32,
    pub move_speed: f32,
    pub rotate_speed: f32,
    pub whistle_cd: f32,
    pub synced_map_id: i32,
}

impl Default for CoastalFreighterState {
    fn default() -> Self {
        let angle = -0.35_f32;
        let radius = 195.0_f32;
        Self {
            active: false,
            pos: Vec3::new(angle.cos() * radius, SEA_LEVEL_Y - 0.15, angle.sin() * radius),
            yaw: angle + std::f32::consts::FRAC_PI_2,
            orbit_center_xz: Vec2::ZERO,
            sea_level_y: SEA_LEVEL_Y,
            orbit_angle: angle,
            orbit_radius: radius,
            move_speed: 4.5,
            rotate_speed: 1.0,
            whistle_cd: 6.0,
            synced_map_id: 1,
        }
    }
}

impl CoastalFreighterState {
    /// Initializes patrol parameters from `cfg.FreighterCfg.json`.
    pub fn from_configs(configs: &GameConfigs) -> Self {
        let mut st = Self::default();
        if let Some(cfg) = configs.freighter_cfgs.first() {
            st.move_speed = (cfg.move_speed.max(0.5) * 4.5).clamp(2.0, 12.0);
            st.rotate_speed = cfg.rotate_speed.max(0.2);
        }
        st
    }

    /// Configures orbit center, radius, and sea level for the active `map_id`.
    pub fn sync_for_map(&mut self, map_id: i32) {
        let spec = map_world_spec(map_id);
        if self.synced_map_id == spec.map_id {
            return;
        }
        self.synced_map_id = spec.map_id;
        self.orbit_center_xz = spec.freighter_center_xz;
        self.orbit_radius = spec.freighter_orbit_radius;
        self.sea_level_y = spec.sea_level_y;
        let (sin_a, cos_a) = self.orbit_angle.sin_cos();
        self.pos = Vec3::new(
            self.orbit_center_xz.x + cos_a * self.orbit_radius,
            self.sea_level_y - 0.15,
            self.orbit_center_xz.y + sin_a * self.orbit_radius,
        );
    }

    /// Advances the freighter smoothly around the coastal island perimeter.
    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.25);
        let angular_rate = (self.move_speed / self.orbit_radius.max(20.0)) * self.rotate_speed;
        self.orbit_angle = (self.orbit_angle + angular_rate * dt).rem_euclid(std::f32::consts::TAU);
        let (sin_a, cos_a) = self.orbit_angle.sin_cos();
        let wave = (self.orbit_angle * 6.0).sin() * 0.12;
        self.pos = Vec3::new(
            self.orbit_center_xz.x + cos_a * self.orbit_radius,
            self.sea_level_y - 0.15 + wave,
            self.orbit_center_xz.y + sin_a * self.orbit_radius,
        );
        // Tangent heading vector: (-sin_a, 0, cos_a)
        self.yaw = (-sin_a).atan2(cos_a);
        self.whistle_cd = (self.whistle_cd - dt).max(0.0);
    }
}

#[derive(Component)]
struct CoastalFreighterVisual {
    lods_hidden: bool,
}

#[derive(Component)]
struct BoatLodHidden;

#[derive(Component, Default)]
struct BossVisualState {
    vfx_cd: f32,
    sfx_cd: f32,
    salvo_cd: f32,
    turret_yaw: f32,
    turret_pitch: f32,
    wreck_spawned: bool,
    intact_child: Option<Entity>,
    wreck_child: Option<Entity>,
    last_pos: Vec3,
    track_uv_offset: f32,
}

#[derive(Component, Default)]
struct VehicleWheelTrackState {
    last_pos: Vec3,
    wheel_spin_rad: f32,
    turret_yaw: f32,
    turret_pitch: f32,
    track_uv_offset: f32,
}

fn init_boss_and_vehicle_registries(
    configs: Res<GameConfigs>,
    mut custom_tanks: ResMut<CustomTankRegistry>,
    mut freighter: ResMut<CoastalFreighterState>,
) {
    *custom_tanks = CustomTankRegistry::from_configs(&configs.vehicle_cfgs, &configs.tank_cfgs);
    *freighter = CoastalFreighterState::from_configs(&configs);
}

fn spawn_coastal_freighter_visual(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    freighter: Res<CoastalFreighterState>,
    existing_q: Query<Entity, With<CoastalFreighterVisual>>,
) {
    if !freighter.active || !existing_q.is_empty() {
        return;
    }
    let scene_h: Handle<WorldAsset> = asset_server.load("models/ship.glb#Scene0");
    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            CoastalFreighterVisual { lods_hidden: false },
            Name::new("CoastalFreighter_huolun"),
            Visibility::default(),
            Transform::from_translation(freighter.pos)
                .with_rotation(Quat::from_rotation_y(freighter.yaw))
                .with_scale(Vec3::splat(1.35)),
        ))
        .with_children(|p| {
            p.spawn(WorldAssetRoot(scene_h));
        });
}

#[allow(clippy::too_many_arguments)]
fn bind_and_drive_gltf_auto_rotations_system(
    mut commands: Commands,
    time: Res<Time>,
    client_opt: Option<Res<NetClientState>>,
    unchecked_q: Query<(Entity, &GltfExtras), Without<GltfAutoRotationChecked>>,
    mut auto_rot_q: Query<(Entity, &GltfAutoRotation, &mut Transform)>,
    parents_q: Query<&ChildOf>,
    vehicles_q: Query<&SpawnedVehicleVisual>,
    enemies_q: Query<&SpawnedEnemyVisual>,
) {
    for (entity, extras) in &unchecked_q {
        commands.entity(entity).insert(GltfAutoRotationChecked);
        if let Some(auto_rot) = parse_devx_auto_rotation(&extras.value) {
            commands.entity(entity).insert(auto_rot);
        }
    }

    let dt = time.delta_secs();
    if dt <= 0.0 {
        return;
    }
    for (entity, auto_rot, mut tf) in &mut auto_rot_q {
        let mut active = auto_rot.unity_enabled;
        let mut cur = entity;
        while let Ok(child_of) = parents_q.get(cur) {
            let parent = child_of.parent();
            if let Ok(veh) = vehicles_q.get(parent) {
                if veh.kind == VehicleKind::GunshipHeli {
                    active = client_opt
                        .as_deref()
                        .and_then(|c| c.vehicles.get(&veh.id))
                        .is_some_and(|rv| rv.driver_id != 0);
                }
                break;
            }
            if let Ok(enemy) = enemies_q.get(parent) {
                if enemy.kind == EnemyKind::BossHelicopter {
                    active = client_opt
                        .as_deref()
                        .and_then(|c| c.enemies.get(&enemy.id))
                        .is_some_and(|re| re.hp > 0 && !re.crashed);
                }
                break;
            }
            cur = parent;
        }
        if active {
            apply_gltf_auto_rotation_step(auto_rot, &mut tf, dt);
        }
    }
}

#[derive(SystemParam)]
struct CustomVehicleInputCtx<'w> {
    time: Res<'w, Time>,
    actions: Res<'w, crate::settings::GameActions>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, crate::config::PlayerProfileSave>,
    audio: ResMut<'w, AudioManager>,
    fx: ResMut<'w, crate::effect_mgr::EffectMgr>,
    client: ResMut<'w, NetClientState>,
    survival: ResMut<'w, SurvivalSessionState>,
    tanks: ResMut<'w, CustomTankRegistry>,
    huracans: ResMut<'w, HuracanSkinRegistry>,
    offroads: ResMut<'w, OffroadCarSkinRegistry>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
    combat_opt: Option<Res<'w, VehicleCombatTable>>,
}

fn handle_custom_tank_and_boat_controls_system(
    mut commands: Commands,
    mut ctx: CustomVehicleInputCtx,
    mut mg_cd: Local<f32>,
    mut horn_cd: Local<f32>,
    cam_q: Query<&Transform, With<ArenaFollowCamera>>,
    vehicle_visual_q: Query<(Entity, &SpawnedVehicleVisual)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    global_q: Query<&GlobalTransform>,
) {
    let dt = ctx.time.delta_secs();
    *mg_cd = (*mg_cd - dt).max(0.0);
    *horn_cd = (*horn_cd - dt).max(0.0);

    let local_id = ctx.client.local_player_id.unwrap_or(0);
    let Some(driving) = ctx
        .client
        .vehicles
        .values()
        .find(|v| v.driver_id == local_id && local_id != 0)
        .cloned()
    else {
        return;
    };

    if ctx.survival.settings_blocks_input() || ctx.survival.craft_menu_open || ctx.survival.map_open {
        return;
    }

    let skinned = driving.is_chassis_row();
    if driving.kind == VehicleKind::HuracanSportsCar {
        if skinned && ctx.keys.just_pressed(KeyCode::KeyK) {
            ctx.huracans.cycle_next();
            if let Some(skin) = ctx.huracans.current() {
                ctx.survival.status_banner = format!("Huracan Skin: {}", skin.name);
                ctx.survival.status_banner_secs = 3.5;
            }
            ctx.audio.play_2d("vehicle_lanbojini_laba", 0.72);
        }
        if let Some(skin) = ctx.huracans.current().filter(|_| skinned) {
            ctx.survival.hovered_prompt = crate::ingame::driving_prompt(
                driving.kind,
                true,
                &format!("{} [{}]", driving.kind.label(), skin.name),
                &ctx.configs,
                &ctx.profile,
            );
        }
        if ctx.actions.down(501) && *horn_cd <= 0.0 {
            *horn_cd = 0.65;
            ctx.audio.play_2d("vehicle_lanbojini_laba", 0.88);
        }
    } else if driving.kind == VehicleKind::CustomShopTank && skinned {
        if ctx.keys.just_pressed(KeyCode::KeyK) {
            ctx.tanks.cycle_next();
            if let Some(preset) = ctx.tanks.current() {
                ctx.survival.status_banner = format!(
                    "Tank Skin: {} ({} G | Armor {}/{}/{}/{})",
                    preset.name,
                    preset.price,
                    preset.part_hps[0],
                    preset.part_hps[1],
                    preset.part_hps[2],
                    preset.part_hps[3]
                );
                ctx.survival.status_banner_secs = 3.5;
            }
            ctx.audio.play_2d("vehicle_kuanglongtk_qidong", 0.60);
        }
        if let Some(preset) = ctx.tanks.current() {
            ctx.survival.hovered_prompt = crate::ingame::driving_prompt(
                driving.kind,
                true,
                &format!("{} [{}]", driving.kind.label(), preset.name),
                &ctx.configs,
                &ctx.profile,
            );
        }
    } else if driving.kind == VehicleKind::OffroadJeep && skinned {
        if ctx.keys.just_pressed(KeyCode::KeyK) {
            ctx.offroads.cycle_next();
            if let Some(skin) = ctx.offroads.current() {
                ctx.survival.status_banner = format!("Vehicle Model: {}", skin.name);
                ctx.survival.status_banner_secs = 3.5;
            }
            ctx.audio.play_2d("vehicle_hanma_laba", 0.72);
        }
        if let Some(skin) = ctx.offroads.current() {
            ctx.survival.hovered_prompt = crate::ingame::driving_prompt(
                driving.kind,
                true,
                &format!("{} [{}]", driving.kind.label(), skin.name),
                &ctx.configs,
                &ctx.profile,
            );
        }
    }

    if driving.kind.is_tank() && ctx.actions.held(500) && *mg_cd <= 0.0 {
        let mg = ctx
            .combat_opt
            .as_deref()
            .and_then(|table| table.vehicle(driving.cfg_id))
            .and_then(|spec| spec.secondary())
            .cloned();
        *mg_cd = mg.as_ref().map_or(0.18, |weapon| weapon.cooldown_secs());
        let mg_range = mg.as_ref().map_or(78.0, |weapon| weapon.range_m());
        let forward = cam_q
            .iter()
            .next()
            .map(|c| *c.forward())
            .unwrap_or_else(|| driving.forward_xz());
        let muzzle = find_vehicle_muzzle_global(
            driving.id,
            driving.kind,
            1,
            &vehicle_visual_q,
            &children_q,
            &names_q,
            &global_q,
        )
        .map_or_else(
            || {
                driving.pos
                    + driving.rotation() * Vec3::new(0.28, 2.02, 2.0)
                    + forward * 0.8
            },
            |gt| gt.translation(),
        );
        let enemies: Vec<_> = ctx.client.enemies.values().cloned().collect();
        let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
        let vehicles: Vec<_> = ctx.client.vehicles.values().cloned().collect();
        let ray = Ray3d::new(muzzle, Dir3::new(forward).unwrap_or(Dir3::Z));
        let world_hit = ctx.terrain_opt.as_deref().and_then(|terrain| {
            raycast_world(terrain, &structures, &[], &enemies, &[], ray, mg_range, None)
        });
        let vehicle_hit = raycast_vehicles(ray, mg_range, &vehicles);
        let hit = resolve_world_or_vehicle_hit(world_hit, vehicle_hit, &vehicles);
        let end = hit.map_or(muzzle + forward * mg_range, |h| h.point);
        if let Some(shared) = ctx.shared_opt.as_deref() {
            spawn_colored_beam(
                &mut commands,
                shared,
                muzzle,
                end,
                shared.spark_mat.clone(),
                0.90,
                0.09,
            );
        }
        ctx.fx
            .play_muzzle_dir(1, muzzle, forward, Some(&ctx.configs));
        ctx.fx
            .play_effect_at_world_pos(6, end, 0.0, Some(&ctx.configs));
        ctx.audio.play_2d("gunshot_jiqiangpaotai_end", 0.72);
        if let Some(h) = hit {
            match h.target {
                WorldHitTarget::Enemy(eid) => {
                    ctx.client
                        .send_world_op(OP_HIT_ENEMY, u32::from(eid), 1, 0, h.point);
                }
                WorldHitTarget::Vehicle(vid) if vid != driving.id => {
                    ctx.client
                        .send_world_op(OP_HIT_VEHICLE, u32::from(vid), 1, 0, h.point);
                }
                _ => {}
            }
        }
    }

    if driving.kind.is_watercraft() && ctx.actions.down(501) && *horn_cd <= 0.0 {
        *horn_cd = 1.2;
        ctx.audio.play_2d("Vehicle_boat_qidong", 0.85);
        ctx.fx.play_effect_at_world_pos(
            20,
            driving.pos + Vec3::Y * 0.35,
            0.0,
            Some(&ctx.configs),
        );
    }
}

fn is_non_paintable_vehicle_part(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.contains("lvdai")
        || low.contains("boli")
        || low.contains("glass")
        || low.contains("luntai")
        || matches!(name, "FL" | "FR" | "RL" | "RR")
        || name.starts_with("car_huracanpaoche_01_1")
        || name.starts_with("car_huracanpaoche_01_2")
        || name.starts_with("car_huracanpaoche_01_3")
        || name.starts_with("car_huracanpaoche_01_4")
}

#[allow(clippy::too_many_arguments)]
fn apply_custom_shop_tank_livery_system(
    mut commands: Commands,
    tanks: Res<CustomTankRegistry>,
    huracans: Res<HuracanSkinRegistry>,
    offroads: Res<OffroadCarSkinRegistry>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut roots_q: Query<(
        Entity,
        &SpawnedVehicleVisual,
        Option<&mut CustomTankLiveryApplied>,
    )>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut mat_q: Query<&mut MeshMaterial3d<StandardMaterial>>,
) {
    for (root, veh, applied_opt) in &mut roots_q {
        let (target_id, target_stem, apply_tint, blended_tint, metallic_ovr, roughness_ovr) =
            match veh.kind {
                _ if veh.cfg_id != veh.kind.vehicle_cfg_id() => continue,
                VehicleKind::CustomShopTank => {
                    let Some(preset) = tanks.current() else {
                        continue;
                    };
                    (
                        preset.id,
                        preset.model_stem,
                        preset.apply_tint,
                        Color::WHITE.mix(&preset.livery_tint, 0.25),
                        None,
                        None,
                    )
                }
                VehicleKind::HuracanSportsCar => {
                    let Some(skin) = huracans.current() else {
                        continue;
                    };
                    (
                        skin.id,
                        skin.model_stem,
                        skin.apply_tint,
                        skin.base_color,
                        Some(skin.metallic),
                        Some(skin.roughness),
                    )
                }
                VehicleKind::OffroadJeep => {
                    let Some(skin) = offroads.current() else {
                        continue;
                    };
                    (skin.id, skin.model_stem, false, Color::WHITE, None, None)
                }
                _ => continue,
            };

        // If the active `[K]` skin points to a different official CDN GLB stem, despawn `root`
        // so `sync_replicated_vehicles_system` cleanly spawns the new 3D model + wheel rig.
        if let Some(ref a) = applied_opt
            && a.model_stem != target_stem
        {
            commands.entity(root).try_despawn();
            continue;
        }

        if !apply_tint {
            match applied_opt {
                Some(mut a) if a.preset_id != target_id => {
                    // Switching back from a tinted variant on the same stem -> respawn fresh untinted scene.
                    if a.cloned {
                        commands.entity(root).try_despawn();
                    } else {
                        a.preset_id = target_id;
                    }
                }
                None => {
                    commands.entity(root).insert(CustomTankLiveryApplied {
                        preset_id: target_id,
                        model_stem: target_stem,
                        cloned: false,
                    });
                }
                _ => {}
            }
            continue;
        }

        let needs_apply = match &applied_opt {
            Some(a) => a.preset_id != target_id || !a.cloned,
            None => true,
        };
        if !needs_apply {
            continue;
        }
        let cloned_before = applied_opt.as_ref().is_some_and(|a| a.cloned);
        let mut stack = vec![(root, false)];
        let mut touched = 0_usize;
        while let Some((e, mut blocked)) = stack.pop() {
            if e != root
                && let Ok(name) = names_q.get(e)
                && is_non_paintable_vehicle_part(name.as_str())
            {
                blocked = true;
            }
            if !blocked && let Ok(mut mesh_mat) = mat_q.get_mut(e) {
                if !cloned_before {
                    if let Some(src) = materials.get(&mesh_mat.0).cloned() {
                        let mut mat = src;
                        mat.base_color = blended_tint;
                        if let Some(m) = metallic_ovr {
                            mat.metallic = m;
                        }
                        if let Some(r) = roughness_ovr {
                            mat.perceptual_roughness = r;
                        }
                        mesh_mat.0 = materials.add(mat);
                        touched += 1;
                    }
                } else if let Some(mut mat) = materials.get_mut(&mesh_mat.0) {
                    mat.base_color = blended_tint;
                    if let Some(m) = metallic_ovr {
                        mat.metallic = m;
                    }
                    if let Some(r) = roughness_ovr {
                        mat.perceptual_roughness = r;
                    }
                    touched += 1;
                }
            }
            if let Ok(ch) = children_q.get(e) {
                for child in ch.iter() {
                    stack.push((child, blocked));
                }
            }
        }
        if touched > 0 {
            if let Some(mut a) = applied_opt {
                a.preset_id = target_id;
                a.model_stem = target_stem;
                a.cloned = true;
            } else {
                commands.entity(root).insert(CustomTankLiveryApplied {
                    preset_id: target_id,
                    model_stem: target_stem,
                    cloned: true,
                });
            }
        }
    }
}

#[derive(SystemParam)]
struct BossCtrlCtx<'w> {
    time: Res<'w, Time>,
    asset_server: Res<'w, AssetServer>,
    configs: Res<'w, GameConfigs>,
    audio: ResMut<'w, AudioManager>,
    fx: ResMut<'w, EffectMgr>,
    client: Res<'w, NetClientState>,
    pred_opt: Option<Res<'w, LocalVehiclePrediction>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    images: ResMut<'w, Assets<Image>>,
    combat_opt: Option<Res<'w, VehicleCombatTable>>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn drive_boss_and_tank_controllers_system(
    mut commands: Commands,
    mut ctx: BossCtrlCtx,
    mut boss_roots_q: Query<(
        Entity,
        &SpawnedEnemyVisual,
        Option<&mut BossVisualState>,
        Option<&Children>,
    )>,
    mut vehicle_roots_q: Query<(
        Entity,
        &SpawnedVehicleVisual,
        Option<&mut VehicleWheelTrackState>,
    )>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut child_vis_q: Query<&mut Visibility>,
    mut part_tf_q: Query<(
        &mut Transform,
        Option<&ArticulatedRestRotation>,
    )>,
    mut mat_q: Query<(&mut MeshMaterial3d<StandardMaterial>, Option<&TankTrackMaterialCloned>)>,
    global_q: Query<&GlobalTransform>,
    world_asset_q: Query<(), With<WorldAssetRoot>>,
    cam_q: Query<&ArenaFollowCamera>,
) {
    let dt = ctx.time.delta_secs();
    let elapsed = ctx.time.elapsed_secs();
    let local_pos = ctx
        .client
        .local_player_state()
        .map(|p| Vec3::from_array(p.pos))
        .unwrap_or(Vec3::ZERO);

    for (root, enemy, state_opt, children_opt) in &mut boss_roots_q {
        if !matches!(
            enemy.kind,
            EnemyKind::BossHelicopter | EnemyKind::BossTank
        ) {
            continue;
        }
        let Some(rep) = ctx.client.enemies.get(&enemy.id) else {
            continue;
        };
        let boss_cfg = ctx
            .combat_opt
            .as_deref()
            .and_then(|table| table.boss(rep.cfg));
        let Some(mut state) = state_opt else {
            let intact_child = children_opt.and_then(|ch| {
                ch.iter()
                    .find(|&c| world_asset_q.contains(c))
            });
            commands.entity(root).insert(BossVisualState {
                vfx_cd: 0.0,
                sfx_cd: 0.4,
                salvo_cd: 0.0,
                turret_yaw: 0.0,
                turret_pitch: 0.0,
                wreck_spawned: false,
                intact_child,
                wreck_child: None,
                last_pos: rep.pos,
                track_uv_offset: 0.0,
            });
            continue;
        };
        if state.intact_child.is_none()
            && let Some(ch) = children_opt
        {
            state.intact_child = ch.iter().find(|&c| world_asset_q.contains(c));
        }

        // 1. Intact <-> Damaged Wreck (`*_posun.glb`) swap
        if rep.crashed && !state.wreck_spawned {
            if let Some(intact_e) = state.intact_child
                && let Ok(mut vis) = child_vis_q.get_mut(intact_e)
            {
                *vis = Visibility::Hidden;
            }
            if let Some(wreck_stem) = enemy.kind.damaged_glb_stem() {
                let wreck_h: Handle<WorldAsset> =
                    ctx.asset_server.load(format!("models/{wreck_stem}.glb#Scene0"));
                let wreck_e = commands
                    .spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        WorldAssetRoot(wreck_h),
                        Transform::IDENTITY,
                        Visibility::Inherited,
                    ))
                    .id();
                commands.entity(root).add_child(wreck_e);
                state.wreck_child = Some(wreck_e);
            }
            state.wreck_spawned = true;
            let crash_id = if enemy.kind == EnemyKind::BossHelicopter {
                661
            } else {
                668
            };
            ctx.audio.play_at_pos(crash_id, rep.pos, Some(&ctx.configs));
            ctx.fx.play_effect_at_world_pos(
                39,
                rep.pos + Vec3::Y * 1.6,
                0.0,
                Some(&ctx.configs),
            );
        } else if !rep.crashed && rep.hp > 0 && state.wreck_spawned {
            if let Some(wreck_e) = state.wreck_child.take() {
                commands.entity(wreck_e).try_despawn();
            }
            if let Some(intact_e) = state.intact_child
                && let Ok(mut vis) = child_vis_q.get_mut(intact_e)
            {
                *vis = Visibility::Inherited;
            }
            state.wreck_spawned = false;
        }

        // 2. Smoke / Burning / Engine & Flight Audio / Combat Tracers
        state.vfx_cd = (state.vfx_cd - dt).max(0.0);
        state.sfx_cd = (state.sfx_cd - dt).max(0.0);
        state.salvo_cd = (state.salvo_cd - dt).max(0.0);

        if state.vfx_cd <= 0.0 && (rep.smoke || rep.burning) {
            if rep.burning {
                state.vfx_cd = 0.22;
                ctx.fx.play_effect_at_world_pos(
                    6,
                    rep.pos + Vec3::Y * 1.45,
                    0.0,
                    Some(&ctx.configs),
                );
                ctx.fx.play_effect_at_world_pos(
                    5,
                    rep.pos + Vec3::Y * 2.05,
                    0.0,
                    Some(&ctx.configs),
                );
            } else {
                state.vfx_cd = 0.30;
                ctx.fx.play_effect_at_world_pos(
                    5,
                    rep.pos + Vec3::Y * 1.85,
                    0.0,
                    Some(&ctx.configs),
                );
            }
        }

        if state.sfx_cd <= 0.0 && rep.hp > 0 && !rep.crashed && rep.pos.distance(local_pos) < 160.0
        {
            if rep.burning {
                state.sfx_cd = 2.2;
                let id = if enemy.kind == EnemyKind::BossHelicopter {
                    662
                } else {
                    669
                };
                ctx.audio.play_at_pos(id, rep.pos, Some(&ctx.configs));
            } else if rep.is_moving {
                state.sfx_cd = 2.4;
                let id = if enemy.kind == EnemyKind::BossHelicopter {
                    660
                } else {
                    667
                };
                ctx.audio.play_at_pos(id, rep.pos, Some(&ctx.configs));
            }
        }

        if rep.hp > 0
            && !rep.crashed
            && (rep.is_attacking || rep.rocket_salvo)
            && state.salvo_cd <= 0.0
            && let Some(shared) = ctx.shared_opt.as_deref()
        {
            state.salvo_cd = boss_cfg.map_or(
                if rep.rocket_salvo { 0.28 } else { 0.42 },
                |boss| {
                    let native = if rep.rocket_salvo {
                        boss.bazooka_cooldown()
                    } else {
                        boss.machine_gun_cooldown()
                    };
                    // Draw one tracer per native gun cycle. Clamping the bazooka to a
                    // 0.28 s visual cadence made rockets fire visually 12x faster than
                    // the cfg cooldown on the helicopter boss.
                    native.clamp(0.03, 8.0)
                },
            );
            let target = local_pos + Vec3::Y * 1.2;
            let aim_fwd = (target - rep.pos).normalize_or(Vec3::Z);
            let muzzle_hint: &[&str] = match (enemy.kind, rep.rocket_salvo) {
                (EnemyKind::BossHelicopter, true) => &["fire1"],
                (EnemyKind::BossHelicopter, false) => &["fire"],
                (EnemyKind::PortBossMech, true) => &["laserPoint", "muzzle"],
                (EnemyKind::PortBossMech, false) => &["muzzle (5)", "muzzle (4)", "muzzle"],
                // `TankMonsterCfg.bazookaGunId` fires from `RocketTrans`, while
                // `gunId` (the MG) fires from `MuzzleTrans`:
                //   RocketParentTrans -> npc_boss_1_boss_pao1 -> Rocket
                //   MuzzleGrandParentTrans -> npc_boss_1_boss_pao3
                //     -> npc_boss_1_boss_pao2 -> Muzzle
                (_, true) => &["Rocket"],
                (_, false) => &["Muzzle"],
            };
            let muzzle = find_named_global(root, muzzle_hint, &children_q, &names_q, &global_q)
                .map_or_else(
                    || {
                        rep.pos
                            + Vec3::Y * if enemy.kind.is_airborne() { 0.65 } else { 2.15 }
                            + Vec3::new(aim_fwd.x, 0.0, aim_fwd.z).normalize_or(Vec3::Z) * 2.75
                    },
                    |gt| gt.translation(),
                );
            spawn_colored_beam(
                &mut commands,
                shared,
                muzzle,
                target,
                if rep.rocket_salvo {
                    shared.spark_mat.clone()
                } else {
                    shared.tracer_mat.clone()
                },
                if rep.rocket_salvo { 1.35 } else { 0.88 },
                0.11,
            );
            ctx.fx
                .play_muzzle_dir(1, muzzle, aim_fwd, Some(&ctx.configs));
            if rep.rocket_salvo {
                ctx.fx
                    .play_effect_at_world_pos(7, target, 0.0, Some(&ctx.configs));
            }
        }

        // 3. Banking tilt for BossHelicopter OR articulated turret/wheels for BossTank
        let move_delta = rep.pos - state.last_pos;
        state.last_pos = rep.pos;
        if enemy.kind == EnemyKind::BossHelicopter {
            let pivot = rep.pos + Vec3::Y * 0.6;
            let (_, aim_pitch) = crate::vehicle_combat::aim_yaw_pitch(
                pivot,
                local_pos + Vec3::Y * 1.2,
                rep.yaw,
            );
            if let Some(intact_e) = state.intact_child
                && let Ok((mut ctf, _)) = part_tf_q.get_mut(intact_e)
            {
                // `SystemHelicopterBehaviourController.DoRotate` orientates the whole
                // airframe (`SelfTrans`) and the guns are fixed-mount
                // (`AttackHelicopterWeapon.Missile/Gun`). Pitch the hull, not the pylons,
                // so the exported `fire` / `fire1` muzzles and the shot direction agree.
                let attack_pitch = (-aim_pitch).clamp(-0.30, 0.45);
                let bank_pitch = if rep.crashed || rep.hp == 0 {
                    0.35
                } else if rep.is_moving {
                    (attack_pitch + 0.08).clamp(-0.30, 0.45)
                } else {
                    attack_pitch
                };
                let bank_roll = if rep.crashed || rep.hp == 0 {
                    0.28
                } else {
                    (elapsed * 1.3).sin() * 0.05
                };
                ctf.rotation = ctf
                    .rotation
                    .slerp(Quat::from_euler(EulerRot::YXZ, 0.0, bank_pitch, bank_roll), 0.12);
            }
        } else if enemy.kind == EnemyKind::BossTank && !rep.crashed {
            let turret_origin = rep.pos + Vec3::Y * 2.1;
            let aim_world = (local_pos + Vec3::Y * 1.2 - turret_origin).xz();
            let aim_yaw = aim_world.x.atan2(aim_world.y);
            let target_rel_yaw = crate::vehicle_combat::wrap_angle(aim_yaw - rep.yaw);
            let max_step = boss_cfg.map_or(dt * 6.5, |boss| {
                boss.machine_gun_rotate_speed.to_radians() * dt
            });
            state.turret_yaw = crate::vehicle_combat::approach_angle(
                state.turret_yaw,
                target_rel_yaw,
                max_step.max(dt * 1.5),
            );
            let rel_turret_yaw = state.turret_yaw.rem_euclid(std::f32::consts::TAU);
            let (_, rel_turret_pitch) = crate::vehicle_combat::aim_yaw_pitch(
                turret_origin,
                local_pos + Vec3::Y * 1.2,
                rep.yaw,
            );
            let target_pitch = rel_turret_pitch.clamp(-0.35, 0.55);
            state.turret_pitch = crate::vehicle_combat::approach_angle(
                state.turret_pitch,
                target_pitch,
                max_step.max(dt * 1.5),
            );
            let fwd = Vec3::new(rep.yaw.sin(), 0.0, rep.yaw.cos());
            let signed_dist = move_delta.dot(fwd);
            let wheel_step = signed_dist * 1.6;
            state.track_uv_offset = advance_track_uv_offset(state.track_uv_offset, signed_dist);
            let firing_recoil = if rep.is_attacking {
                (elapsed * 18.0).sin().abs() * 0.09
            } else {
                0.0
            };
            animate_npc_boss_tank_hierarchy(
                &mut commands,
                root,
                rel_turret_yaw,
                state.turret_pitch,
                wheel_step,
                state.track_uv_offset,
                firing_recoil,
                &children_q,
                &names_q,
                &mut part_tf_q,
                &mut mat_q,
                &mut ctx.materials,
                &mut ctx.images,
            );
        }
    }

    // Articulated turrets (`TankTurret`, `pao_y_Rot`, `plane_wuzhuangzsfj_01_paotai`) + scrolling `*lvdai*` tracks
    // on official CDN player tanks, 6x6 rocket truck, and armed helicopter.
    let (cam_yaw, cam_pitch) = cam_q
        .iter()
        .next()
        .map_or((0.0, 0.0), |c| (c.yaw, c.pitch));
    let local_id = ctx.client.local_player_id.unwrap_or(0);
    for (root, veh, wheel_opt) in &mut vehicle_roots_q {
        if !veh.kind.is_tank()
            && !matches!(
                veh.kind,
                VehicleKind::CargoTruck | VehicleKind::GunshipHeli
            )
        {
            continue;
        }
        let Some(rep) = ctx.client.vehicles.get(&veh.id) else {
            continue;
        };
        let Some(mut wt) = wheel_opt else {
            commands.entity(root).insert(VehicleWheelTrackState {
                last_pos: rep.pos,
                wheel_spin_rad: 0.0,
                turret_yaw: 0.0,
                turret_pitch: 0.0,
                track_uv_offset: 0.0,
            });
            continue;
        };
        let (signed_dist, effective_yaw, is_local_driver) = if let Some(pred_v) = ctx
            .pred_opt
            .as_deref()
            .and_then(|p| p.vehicle.as_ref())
            .filter(|pv| pv.id == veh.id)
        {
            (pred_v.forward_speed() * dt, pred_v.yaw, true)
        } else {
            let delta = rep.pos - wt.last_pos;
            (
                delta.dot(rep.forward_xz()),
                rep.yaw,
                rep.driver_id == local_id && local_id != 0,
            )
        };
        wt.last_pos = rep.pos;
        let wheel_delta = signed_dist / veh.kind.wheel_radius().max(0.15);
        wt.wheel_spin_rad += wheel_delta;
        wt.track_uv_offset = advance_track_uv_offset(wt.track_uv_offset, signed_dist);

        let target_rel_yaw = if is_local_driver {
            cam_yaw - effective_yaw + std::f32::consts::PI
        } else {
            0.0
        };
        let shortest_diff = (target_rel_yaw - wt.turret_yaw + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        wt.turret_yaw = (wt.turret_yaw + shortest_diff * (dt * 6.5).clamp(0.0, 1.0))
            .rem_euclid(std::f32::consts::TAU);
        let target_pitch = if is_local_driver {
            (-cam_pitch).clamp(-0.35, 0.55)
        } else {
            0.0
        };
        wt.turret_pitch = crate::vehicle_combat::approach_angle(
            wt.turret_pitch,
            target_pitch,
            dt * 4.0,
        );
        animate_player_cdn_turret_and_tracks(
            &mut commands,
            root,
            veh.kind,
            wt.turret_yaw,
            wt.turret_pitch,
            signed_dist,
            wt.track_uv_offset,
            &children_q,
            &names_q,
            &mut part_tf_q,
            &mut mat_q,
            &mut ctx.materials,
            &mut ctx.images,
        );
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn animate_player_cdn_turret_and_tracks(
    commands: &mut Commands,
    root: Entity,
    kind: VehicleKind,
    rel_turret_yaw: f32,
    rel_turret_pitch: f32,
    signed_dist: f32,
    track_uv_offset: f32,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    tf_q: &mut Query<(&mut Transform, Option<&ArticulatedRestRotation>)>,
    mat_q: &mut Query<(&mut MeshMaterial3d<StandardMaterial>, Option<&TankTrackMaterialCloned>)>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) {
    let wrapped_yaw = (rel_turret_yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let mut stack = vec![(root, false)];
    while let Some((e, mut in_lvdai)) = stack.pop() {
        if e != root
            && let Ok(name) = names_q.get(e)
        {
            let s = name.as_str();
            let low = s.to_ascii_lowercase();
            if low.contains("lvdai") {
                in_lvdai = true;
            } else if (s == "TankTurret" || s == "pao_y_Rot")
                && let Ok((mut tf, rest_opt)) = tf_q.get_mut(e)
            {
                let rest = match rest_opt {
                    Some(r) => r.0,
                    None => {
                        let r = tf.rotation;
                        commands.entity(e).insert(ArticulatedRestRotation(r));
                        r
                    }
                };
                tf.rotation = Quat::from_rotation_y(wrapped_yaw) * rest;
            } else if kind.is_tank() && is_tank_main_gun_pitch_node(s)
                && let Ok((mut tf, rest_opt)) = tf_q.get_mut(e)
            {
                let rest = match rest_opt {
                    Some(r) => r.0,
                    None => {
                        let r = tf.rotation;
                        commands.entity(e).insert(ArticulatedRestRotation(r));
                        r
                    }
                };
                tf.rotation = pitched_rest(rest, rel_turret_pitch);
            } else if kind.is_tank() && s == "shangxiazhuandong"
                && let Ok((mut tf, rest_opt)) = tf_q.get_mut(e)
            {
                let rest = match rest_opt {
                    Some(r) => r.0,
                    None => {
                        let r = tf.rotation;
                        commands.entity(e).insert(ArticulatedRestRotation(r));
                        r
                    }
                };
                tf.rotation = pitched_rest(rest, rel_turret_pitch);
            }
        }
        if in_lvdai && let Ok((mut mesh_mat, cloned_opt)) = mat_q.get_mut(e) {
            if cloned_opt.is_none() {
                if let Some(src) = materials.get(&mesh_mat.0).cloned() {
                    if let Some(tex_h) = src.base_color_texture.as_ref()
                        && let Some(mut img) = images.get_mut(tex_h)
                    {
                        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                            address_mode_u: ImageAddressMode::Repeat,
                            address_mode_v: ImageAddressMode::Repeat,
                            ..ImageSamplerDescriptor::linear()
                        });
                    }
                    let mut cloned = src;
                    cloned.uv_transform = Affine2::from_translation(Vec2::new(0.0, track_uv_offset));
                    mesh_mat.0 = materials.add(cloned);
                    commands.entity(e).insert(TankTrackMaterialCloned);
                }
            } else if signed_dist.abs() > 1e-5
                && let Some(mut mat) = materials.get_mut(&mesh_mat.0)
            {
                mat.uv_transform = Affine2::from_translation(Vec2::new(0.0, track_uv_offset));
            }
        }
        if let Ok(ch) = children_q.get(e) {
            for child in ch.iter() {
                stack.push((child, in_lvdai));
            }
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn animate_npc_boss_tank_hierarchy(
    commands: &mut Commands,
    root: Entity,
    rel_turret_yaw: f32,
    rel_turret_pitch: f32,
    wheel_step_rad: f32,
    track_uv_offset: f32,
    recoil_pitch: f32,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    tf_q: &mut Query<(&mut Transform, Option<&ArticulatedRestRotation>)>,
    mat_q: &mut Query<(&mut MeshMaterial3d<StandardMaterial>, Option<&TankTrackMaterialCloned>)>,
    materials: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
) {
    let mut stack = vec![(root, false)];
    while let Some((e, mut in_lvdai)) = stack.pop() {
        if let Ok(name) = names_q.get(e) {
            let s = name.as_str();
            if s == "npc_boss_1_lvdai" {
                in_lvdai = true;
            } else if is_boss_tank_yaw_pivot(s) {
                if let Ok((mut tf, rest_opt)) = tf_q.get_mut(e) {
                    let rest = match rest_opt {
                        Some(r) => r.0,
                        None => {
                            let r = tf.rotation;
                            commands.entity(e).insert(ArticulatedRestRotation(r));
                            r
                        }
                    };
                    // Both yaw pivots (`boss_tank` cannon mount + `boss_pao3` MG mount)
                    // have a -90deg X rest pose, so local +Z is the vertical yaw axis.
                    // C# `DoHeadRotate` / `DoMuzzleYRotate` drive these two pivots.
                    tf.rotation = rest * Quat::from_rotation_z(rel_turret_yaw);
                }
            } else if is_boss_tank_pitch_pivot(s) {
                if let Ok((mut tf, rest_opt)) = tf_q.get_mut(e) {
                    let rest = match rest_opt {
                        Some(r) => r.0,
                        None => {
                            let r = tf.rotation;
                            commands.entity(e).insert(ArticulatedRestRotation(r));
                            r
                        }
                    };
                    // `pao1` is the long cannon barrel on the main mount and `pao2`
                    // is the MG barrel; their rest pose is identity and the pitch
                    // axis is local X. `pao4`/`pao5` inherit this so they must not
                    // be pitched a second time. C# `DoMuzzleXRotate` pitches `pao2`.
                    tf.rotation = rest
                        * Quat::from_rotation_x(-rel_turret_pitch - recoil_pitch);
                }
            } else if let Some(suffix) = s.strip_prefix("npc_boss_1_")
                && suffix.len() == 1
                && suffix.bytes().all(|b| b.is_ascii_digit())
                && wheel_step_rad.abs() > 1e-5
                && let Ok((mut tf, _)) = tf_q.get_mut(e)
            {
                tf.rotate_local_x(wheel_step_rad);
            }
        }
        if in_lvdai && let Ok((mut mesh_mat, cloned_opt)) = mat_q.get_mut(e) {
            if cloned_opt.is_none() {
                if let Some(src) = materials.get(&mesh_mat.0).cloned() {
                    if let Some(tex_h) = src.base_color_texture.as_ref()
                        && let Some(mut img) = images.get_mut(tex_h)
                    {
                        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
                            address_mode_u: ImageAddressMode::Repeat,
                            address_mode_v: ImageAddressMode::Repeat,
                            ..ImageSamplerDescriptor::linear()
                        });
                    }
                    let mut cloned = src;
                    cloned.uv_transform = Affine2::from_translation(Vec2::new(0.0, track_uv_offset));
                    mesh_mat.0 = materials.add(cloned);
                    commands.entity(e).insert(TankTrackMaterialCloned);
                }
            } else if wheel_step_rad.abs() > 1e-5
                && let Some(mut mat) = materials.get_mut(&mesh_mat.0)
            {
                mat.uv_transform = Affine2::from_translation(Vec2::new(0.0, track_uv_offset));
            }
        }
        if let Ok(ch) = children_q.get(e) {
            for child in ch.iter() {
                stack.push((child, in_lvdai));
            }
        }
    }
}

fn find_named_global(
    root: Entity,
    names: &[&str],
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    global_q: &Query<&GlobalTransform>,
) -> Option<GlobalTransform> {
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if let Ok(name) = names_q.get(e)
            && names.iter().any(|wanted| *wanted == name.as_str())
            && let Ok(gt) = global_q.get(e)
        {
            return Some(*gt);
        }
        if let Ok(ch) = children_q.get(e) {
            stack.extend(ch.iter());
        }
    }
    None
}

fn pitched_rest(rest: Quat, pitch: f32) -> Quat {
    rest * Quat::from_rotation_x(-pitch)
}

/// `TankMonsterCfg` maps the boss cannon and MG to two independent yaw pivots:
/// `DoHeadRotate(RocketParentTrans)` and `DoMuzzleYRotate(MuzzleGrandParentTrans)`.
fn is_boss_tank_yaw_pivot(name: &str) -> bool {
    matches!(name, "npc_boss_1_boss_tank" | "npc_boss_1_boss_pao3")
}

/// `pao1` is the long cannon barrel and `pao2` is the MG barrel. The C# controller
/// pitches only the MG barrel (`DoMuzzleXRotate(MuzzleParentTrans)`); we also pitch
/// the cannon barrel so the model visually follows the cfg-fired cannon shot.
/// `pao4`/`pao5` are children of `pao2` and must not receive a second pitch.
fn is_boss_tank_pitch_pivot(name: &str) -> bool {
    matches!(name, "npc_boss_1_boss_pao1" | "npc_boss_1_boss_pao2")
}

/// Every player tank GLB names its elevating cannon pivot `<model>_paotai`
/// (`car_kuanglongtk_01_paotai`, `car_baihutanke_01_paotai`, ...). `car_legaotk_01`
/// reuses the Dragon Tank marker, so name equality is not enough.
fn is_tank_main_gun_pitch_node(name: &str) -> bool {
    name.ends_with("_paotai")
}

/// Returns the native muzzle-marker priority for a vehicle gun. The player
/// tanks expose the cannon/MG marker as `muzzle`; the armed helicopter uses
/// `missile1` for the rocket pod and `gun` for its chin gun.
pub(crate) fn vehicle_muzzle_names(kind: VehicleKind, slot: u8) -> &'static [&'static str] {
    match (kind, slot) {
        // `Dummy003` is the cannon-tip bone exported with every player tank GLB;
        // `muzzle` / `muzzle (1)` belong to the coaxial machine gun.
        (VehicleKind::ArmoredTank | VehicleKind::CustomShopTank, 0) => {
            &["Dummy003", "muzzle (1)", "muzzle"]
        }
        (VehicleKind::ArmoredTank | VehicleKind::CustomShopTank, _) => {
            &["muzzle", "muzzle (1)", "Dummy003"]
        }
        (VehicleKind::GunshipHeli, 0) => &["missile1", "gun"],
        (VehicleKind::GunshipHeli, _) => &["gun", "muzzle"],
        _ => &["muzzle", "gun"],
    }
}

/// Resolves the real muzzle marker under the currently spawned vehicle visual.
/// Falls back to `None` when the GLB is still streaming so callers can keep
/// their analytic muzzle position for that frame.
pub(crate) fn find_vehicle_muzzle_global(
    vehicle_id: u16,
    kind: VehicleKind,
    slot: u8,
    visuals_q: &Query<(Entity, &SpawnedVehicleVisual)>,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    global_q: &Query<&GlobalTransform>,
) -> Option<GlobalTransform> {
    let root = visuals_q
        .iter()
        .find(|(_, visual)| visual.id == vehicle_id && visual.kind == kind)
        .map(|(entity, _)| entity)?;
    find_named_global(
        root,
        vehicle_muzzle_names(kind, slot),
        children_q,
        names_q,
        global_q,
    )
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn animate_watercraft_lods_and_freighter_system(
    mut commands: Commands,
    time: Res<Time>,
    configs: Res<GameConfigs>,
    mut audio: ResMut<AudioManager>,
    mut fx: ResMut<crate::effect_mgr::EffectMgr>,
    client: Res<NetClientState>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    mut freighter_state: ResMut<CoastalFreighterState>,
    mut freighter_q: Query<(
        Entity,
        &mut CoastalFreighterVisual,
        &mut Transform,
    )>,
    mut watercraft_q: Query<
        (Entity, &SpawnedVehicleVisual, &mut Transform),
        Without<CoastalFreighterVisual>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut vis_q: Query<&mut Visibility, Without<BoatLodHidden>>,
    mut wake_cd: Local<HashMap<u16, f32>>,
) {
    let dt = time.delta_secs();
    let elapsed = time.elapsed_secs();

    if let Some(t) = terrain_opt.as_deref() {
        freighter_state.sync_for_map(t.map_id);
    }
    if freighter_state.active {
        freighter_state.step(dt);

        let local_pos = client
            .local_player_state()
            .map(|p| Vec3::from_array(p.pos))
            .unwrap_or(Vec3::ZERO);

        if freighter_state.whistle_cd <= 0.0 {
            freighter_state.whistle_cd = 28.0;
            if freighter_state.pos.distance(local_pos) < 260.0 {
                audio.play_named_at_pos("Vehicle_boat_qidong", freighter_state.pos, 260.0, 0.45);
            }
        }

        for (root, mut meta, mut tf) in &mut freighter_q {
            tf.translation = freighter_state.pos;
            let roll = (elapsed * 1.15).sin() * 0.025;
            let pitch = (elapsed * 0.85).cos() * 0.015;
            tf.rotation = Quat::from_rotation_y(freighter_state.yaw)
                * Quat::from_euler(EulerRot::YXZ, 0.0, pitch, roll);
            if !meta.lods_hidden
                && hide_boat_secondary_lods_recursive(
                    &mut commands,
                    root,
                    &children_q,
                    &names_q,
                    &mut vis_q,
                )
            {
                meta.lods_hidden = true;
            }
        }
    }

    for (root, veh, mut tf) in &mut watercraft_q {
        if !veh.kind.is_watercraft() {
            continue;
        }
        hide_boat_secondary_lods_recursive(&mut commands, root, &children_q, &names_q, &mut vis_q);
        let phase = elapsed * 1.8 + f32::from(veh.id) * 1.3;
        let speed = client.vehicles.get(&veh.id).map_or(0.0, |v| v.forward_speed().abs());
        let roll = phase.sin() * 0.035;
        let pitch = (phase * 0.8).cos() * 0.022 - (speed * 0.004).clamp(0.0, 0.08);
        let yaw_q = Quat::from_rotation_y(
            client.vehicles.get(&veh.id).map_or(0.0, |v| v.yaw),
        );
        tf.rotation = yaw_q * Quat::from_euler(EulerRot::YXZ, 0.0, pitch, roll);

        let entry = wake_cd.entry(veh.id).or_insert(0.0);
        *entry = (*entry - dt).max(0.0);
        if speed > 2.2 && *entry <= 0.0 {
            *entry = 0.24;
            let aft = yaw_q * Vec3::new(0.0, 0.15, -3.2);
            fx.play_effect_at_world_pos(20, tf.translation + aft, 0.0, Some(&configs));
        }
    }
}

fn hide_boat_secondary_lods_recursive(
    commands: &mut Commands,
    root: Entity,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    vis_q: &mut Query<&mut Visibility, Without<BoatLodHidden>>,
) -> bool {
    let mut stack = vec![root];
    let mut found_any = false;
    while let Some(e) = stack.pop() {
        if let Ok(name) = names_q.get(e) {
            let lower = name.as_str().to_ascii_lowercase();
            if lower == "lod" || lower == "ship_low" {
                found_any = true;
                if let Ok(mut vis) = vis_q.get_mut(e) {
                    *vis = Visibility::Hidden;
                    commands.entity(e).insert(BoatLodHidden);
                }
            }
        }
        if let Ok(ch) = children_q.get(e) {
            for child in ch.iter() {
                stack.push(child);
            }
        }
    }
    found_any
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        BaseBossRefreshTimeCfgEntry, DecodedOcFile, FreighterCfgEntry, HelicopterMonsterCfgEntry,
        ShipCfgEntry, TankCfgEntry, TankMonsterCfgEntry, VehicleCfgEntry, resolve_assets_root,
    };
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn loads_real_boss_heli_tank_custom_tank_ship_and_freighter_configs() {
        let cfg_dir = resolve_assets_root().join("config");
        let load = |name: &str| {
            std::fs::read_to_string(cfg_dir.join(name))
                .unwrap_or_else(|e| panic!("failed to read {name}: {e}"))
        };
        let heli: DecodedOcFile<HelicopterMonsterCfgEntry> =
            serde_json::from_str(&load("cfg.HelicopterMonsterCfg.json")).unwrap();
        let tank_boss: DecodedOcFile<TankMonsterCfgEntry> =
            serde_json::from_str(&load("cfg.TankMonsterCfg.json")).unwrap();
        let tanks: DecodedOcFile<TankCfgEntry> =
            serde_json::from_str(&load("cfg.TankCfg.json")).unwrap();
        let ships: DecodedOcFile<ShipCfgEntry> =
            serde_json::from_str(&load("cfg.ShipCfg.json")).unwrap();
        let freighters: DecodedOcFile<FreighterCfgEntry> =
            serde_json::from_str(&load("cfg.FreighterCfg.json")).unwrap();
        let vehicles: DecodedOcFile<VehicleCfgEntry> =
            serde_json::from_str(&load("cfg.VehicleCfg.json")).unwrap();
        let refresh: DecodedOcFile<BaseBossRefreshTimeCfgEntry> =
            serde_json::from_str(&load("cfg.BaseBossRefreshTimeCfg.json")).unwrap();

        assert_eq!(heli.records.len(), 4);
        assert_eq!(tank_boss.records.len(), 4);
        assert_eq!(tanks.records.len(), 9);
        assert_eq!(ships.records.len(), 7);
        assert_eq!(freighters.records.len(), 1);
        assert_eq!(freighters.records[0].model_path, "huolun");
        assert_eq!(refresh.records.len(), 3);

        let donate_tanks: Vec<_> = vehicles
            .records
            .iter()
            .filter(|v| v.vehicle_type == 4)
            .collect();
        assert_eq!(donate_tanks.len(), 9);
        for v in donate_tanks {
            assert_eq!(v.vehicle_parts.len(), 4, "vehicle {} missing 4 armor parts", v.id);
        }
    }

    #[test]
    fn parses_devx_auto_rotation_extras_and_applies_rh_axis_rotation() {
        let raw = r#"{"devx_auto_rotation":{"axis":[0.0,0.0,1.0],"speed_deg_per_frame":-1000.0,"unity_enabled":true}}"#;
        let parsed = parse_devx_auto_rotation(raw).expect("devx_auto_rotation must parse");
        assert!((parsed.axis - Vec3::Z).length() < 1e-5);
        assert!((parsed.speed_deg_per_sec + 1000.0).abs() < 1e-3);
        assert!(parsed.unity_enabled);

        let mut world = World::new();
        let rest_rot = Quat::from_xyzw(
            -std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        );
        let rotor = world
            .spawn((
                Transform::from_rotation(rest_rot),
                GltfExtras {
                    value: raw.to_owned(),
                },
            ))
            .id();

        world
            .run_system_once(
                move |mut q: Query<(&GltfExtras, &mut Transform)>| {
                    for (extras, mut tf) in &mut q {
                        let auto_rot = parse_devx_auto_rotation(&extras.value).unwrap();
                        apply_gltf_auto_rotation_step(&auto_rot, &mut tf, 0.05);
                    }
                },
            )
            .unwrap();

        let rot = world.get::<Transform>(rotor).unwrap().rotation;
        // With -90deg X rest rotation, local +Z points strictly upward (+Y) and must remain upright.
        assert!((rot * Vec3::Z - Vec3::Y).length() < 1e-4);
        // Swept blade axis (+X) stays strictly in the horizontal XZ plane while rotating.
        let blade = rot * Vec3::X;
        assert!(blade.y.abs() < 1e-4);
        assert!(blade.z.abs() > 0.1);
    }

    #[test]
    fn custom_tank_registry_cycles_all_donate_skins_and_tracks_four_armor_parts() {
        let cfg_dir = resolve_assets_root().join("config");
        let vehicles: DecodedOcFile<VehicleCfgEntry> = serde_json::from_str(
            &std::fs::read_to_string(cfg_dir.join("cfg.VehicleCfg.json")).unwrap(),
        )
        .unwrap();
        let tanks: DecodedOcFile<TankCfgEntry> = serde_json::from_str(
            &std::fs::read_to_string(cfg_dir.join("cfg.TankCfg.json")).unwrap(),
        )
        .unwrap();

        let mut reg = CustomTankRegistry::from_configs(&vehicles.records, &tanks.records);
        assert_eq!(reg.presets.len(), 9);
        let initial_idx = reg.active_idx;
        let first_id = reg.current().unwrap().id;
        let first_part0 = reg.current().unwrap().part_hps[0];
        assert!(first_part0 > 0);
        let after = reg.damage_part(0, 250);
        assert_eq!(after, (first_part0 - 250).max(0));

        let assets_root = resolve_assets_root();
        for p in &reg.presets {
            assert!(
                assets_root.join(format!("models/{}.glb", p.model_stem)).is_file(),
                "Tank preset {} ({}) missing GLB models/{}.glb",
                p.id,
                p.name,
                p.model_stem
            );
        }

        for _ in 0..9 {
            reg.cycle_next();
        }
        assert_eq!(reg.active_idx, initial_idx);
        assert_eq!(reg.current().unwrap().id, first_id);
    }

    #[test]
    fn boat_controller_advances_freighter_around_coastal_perimeter() {
        let mut st = CoastalFreighterState::default();
        let start_pos = st.pos;
        let start_yaw = st.yaw;
        for _ in 0..20 {
            st.step(0.25);
        }
        assert!((st.pos.y - SEA_LEVEL_Y).abs() < 0.5);
        let radial = Vec2::new(st.pos.x, st.pos.z).length();
        assert!((radial - st.orbit_radius).abs() < 0.5);
        assert!(st.pos.distance(start_pos) > 5.0);
        assert!((st.yaw - start_yaw).abs() > 0.01);
    }

    #[test]
    fn huracan_skin_registry_and_signed_tank_track_uv_work_correctly() {
        let assets_root = resolve_assets_root();
        let mut skins = HuracanSkinRegistry::default();
        let ids: Vec<i32> = skins.presets.iter().map(|s| s.id).collect();
        assert!(ids.contains(&86045) && ids.contains(&86047) && ids.contains(&86049));
        for s in &skins.presets {
            assert!(
                assets_root.join(format!("models/{}.glb", s.model_stem)).is_file(),
                "Huracan skin {} missing GLB models/{}.glb",
                s.name,
                s.model_stem
            );
        }
        let offroads = OffroadCarSkinRegistry::default();
        for o in &offroads.presets {
            assert!(
                assets_root.join(format!("models/{}.glb", o.model_stem)).is_file(),
                "Offroad skin {} missing GLB models/{}.glb",
                o.name,
                o.model_stem
            );
        }
        let first_id = skins.current().unwrap().id;
        skins.cycle_next();
        assert_ne!(skins.current().unwrap().id, first_id);

        // Track UV offset advances monotonically forward on +dist and reverses cleanly on -dist.
        let mut uv = advance_track_uv_offset(0.0, 0.5);
        assert!(uv > 0.1 && uv < 1.0);
        uv = advance_track_uv_offset(uv, -0.5);
        assert!(uv.abs() < 1e-5);
        let wrapped_rev = advance_track_uv_offset(0.05, -0.5);
        assert!(wrapped_rev > 0.5 && wrapped_rev < 1.0);
    }

    #[test]
    fn tank_pitch_preserves_the_gltf_rest_axis_and_tilts_the_barrel() {
        // `car_kuanglongtk_01_paotai` / `car_legaotk_01` both ship with -90°X.
        let rest = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        let level = pitched_rest(rest, 0.0) * Vec3::NEG_Y;
        let down = pitched_rest(rest, -0.3) * Vec3::NEG_Y;
        let up = pitched_rest(rest, 0.3) * Vec3::NEG_Y;
        assert!(level.z > 0.99, "rest barrel must stay level, got {level:?}");
        assert!(
            down.y < -0.25 && down.z > 0.9,
            "camera-down pitch must tilt the barrel down, got {down:?}"
        );
        assert!(up.y > 0.25, "camera-up pitch must tilt the barrel up, got {up:?}");
    }

    #[test]
    fn every_player_tank_cannon_pivot_is_recognised() {
        for pivot in [
            "car_kuanglongtk_01_paotai",
            "car_baihutanke_01_paotai",
            "car_longaojiuzhoutanke_01_paotai",
            "car_jixieguofengtanke_01_paotai",
            "car_jixiegongditanke_01_paotai",
            "car_shuangshengsonggetanke_01_paotai",
        ] {
            assert!(is_tank_main_gun_pitch_node(pivot), "{pivot} must pitch");
        }
        assert!(!is_tank_main_gun_pitch_node("TankTurret"));
        assert!(!is_tank_main_gun_pitch_node("shangxiazhuandong"));
        assert!(!is_tank_main_gun_pitch_node("npc_boss_1_boss_pao1"));
    }

    #[test]
    fn boss_tank_uses_the_cs_script_yaw_and_pitch_pivots() {
        assert!(is_boss_tank_yaw_pivot("npc_boss_1_boss_tank"));
        assert!(is_boss_tank_yaw_pivot("npc_boss_1_boss_pao3"));
        assert!(is_boss_tank_pitch_pivot("npc_boss_1_boss_pao1"));
        assert!(is_boss_tank_pitch_pivot("npc_boss_1_boss_pao2"));

        // Barrel children inherit `pao2`; re-pitching them caused the old double tilt.
        for child in [
            "npc_boss_1_boss_pao4",
            "npc_boss_1_boss_pao5",
            "Rocket",
            "Muzzle",
        ] {
            assert!(!is_boss_tank_yaw_pivot(child), "{child} must not yaw twice");
            assert!(!is_boss_tank_pitch_pivot(child), "{child} must not pitch twice");
        }
        // The MG yaw mount must not also pitch, and the main yaw mount must not either.
        assert!(!is_boss_tank_pitch_pivot("npc_boss_1_boss_tank"));
        assert!(!is_boss_tank_pitch_pivot("npc_boss_1_boss_pao3"));
    }

    #[test]
    fn vehicle_muzzle_nodes_match_the_exported_glb_markers() {
        assert_eq!(
            vehicle_muzzle_names(VehicleKind::ArmoredTank, 0),
            &["Dummy003", "muzzle (1)", "muzzle"]
        );
        assert_eq!(
            vehicle_muzzle_names(VehicleKind::CustomShopTank, 0),
            &["Dummy003", "muzzle (1)", "muzzle"]
        );
        assert_eq!(
            vehicle_muzzle_names(VehicleKind::CustomShopTank, 1),
            &["muzzle", "muzzle (1)", "Dummy003"]
        );
        assert_eq!(vehicle_muzzle_names(VehicleKind::GunshipHeli, 0), &["missile1", "gun"]);
        assert_eq!(vehicle_muzzle_names(VehicleKind::GunshipHeli, 1), &["gun", "muzzle"]);
    }
}
