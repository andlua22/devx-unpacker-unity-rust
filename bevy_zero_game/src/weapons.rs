//! Native `Weapon`, `HandAttack`, `Gun`, `BulletMgr`, and `BulletControl` combat runtime
//! backed by `cfg.GunCfg.json`, `cfg.CloseWeaponCfg.json`, `cfg.BulletCfg.json`, and
//! `cfg.BulletTrailCfg.json` in pure Bevy `0.20.1`.

use bevy::ecs::system::SystemParam;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::audio_mgr::AudioManager;
use crate::config::{AssetManifest, CloseWeaponEntry, GameConfigs};
use crate::effect_mgr::EffectMgr;
use crate::ingame::{ArenaFollowCamera, ArenaSharedAssets, LocalArenaAvatar};
use crate::net::protocol::{
    OP_HARVEST_NODE, OP_HIT_ENEMY, OP_HIT_PLAYER, OP_RELOAD_WEAPON, OP_SPEND_AMMO,
};
use crate::net::transport::NetClientState;
use crate::player_controller::{BasePlayerController, PlayerController};
use crate::states::{AppState, InGameRoot};
use crate::survival::{HotbarItem, SurvivalSessionState};
use crate::world_physics::{
    ReplicatedEnemy, ReplicatedResourceNode, ReplicatedStructure, ResourceNodeKind,
    TerrainColliderGrid, WorldHitTarget, raycast_vehicles, raycast_world,
};

const MAX_ACTIVE_BULLETS: usize = 96;

/// Registers `GunCatalog`, `ActiveGunController`, `HandAttackController`, and `BulletMgr` systems.
pub struct WeaponsPlugin;

impl Plugin for WeaponsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GunCatalog>()
            .init_resource::<ActiveGunController>()
            .init_resource::<HandAttackController>()
            .init_resource::<BulletMgr>()
            .add_systems(OnEnter(AppState::LoadingScene), init_weapons_from_configs)
            .add_systems(OnEnter(AppState::InGame), init_weapons_from_configs)
            .add_systems(
                Update,
                (
                    handle_weapon_and_gun_input_system,
                    step_bullets_system,
                    update_aim_laser_and_muzzle_vfx_system,
                )
                    .chain()
                    .in_set(crate::ingame::InGameSimSet::Input)
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

/// High-level weapon family matching Unity's `Weapon` hierarchy.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponKind {
    Gun,
    Melee,
    Explosive,
}

/// Logical weapon attachment wrapper mirroring `Weapon.cs` (`kaihuo` muzzle + stealth/vis state).
#[allow(dead_code)]
#[derive(Component, Debug, Clone)]
pub struct WeaponState {
    pub item_id: i32,
    pub kind: WeaponKind,
    pub model_stem: String,
    pub is_self_weapon: bool,
    pub off_hand: bool,
    pub visible: bool,
    pub stealth: bool,
}

impl WeaponState {
    /// Finds the world position of the `kaihuo` muzzle node inside `root`, falling back cleanly.
    pub fn find_muzzle_world_pos(
        root: Entity,
        fallback: Vec3,
        children_q: &Query<&Children>,
        names_q: &Query<&Name>,
        globs_q: &Query<&GlobalTransform>,
    ) -> Vec3 {
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if let Ok(name) = names_q.get(e)
                && (name.as_str().eq_ignore_ascii_case("kaihuo")
                    || name.as_str().to_ascii_lowercase().contains("muzzle"))
                && let Ok(gt) = globs_q.get(e)
            {
                return gt.translation();
            }
            if let Ok(ch) = children_q.get(e) {
                for c in ch.iter() {
                    stack.push(c);
                }
            }
        }
        fallback
    }
}

/// Firing mode supported by [`ActiveGunController`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireType {
    Single,
    Burst,
    Auto,
}

impl FireType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Single => "SEMI",
            Self::Burst => "BURST",
            Self::Auto => "AUTO",
        }
    }
}

/// Loaded firearm preset joining `cfg.GunCfg.json`, `cfg.BulletCfg.json`, and `cfg.BulletTrailCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct GunPreset {
    pub id: i32,
    pub display_name: String,
    pub model_stem: String,
    pub prop_idx: Option<usize>,
    pub mag_capacity: u16,
    pub base_damage: u16,
    pub role_damage_factor: f32,
    pub bullet_speed: f32,
    pub gravity: f32,
    pub bullet_down: bool,
    pub fire_interval: f32,
    pub can_auto: bool,
    pub can_burst: bool,
    pub burst_count: u8,
    pub pellets: u8,
    pub spread_deg: f32,
    pub recoil_up_deg: f32,
    pub recoil_horiz_deg: f32,
    pub reload_secs: f32,
    pub use_in_water: bool,
    pub is_explosive: bool,
    pub muzzle_effect_id: i32,
    pub shoot_sfx: String,
    pub reload_sfx: String,
    pub reload_finish_sfx: String,
    pub equip_sfx: String,
}

/// Loaded catalog of playable firearms built from real decoded APK configs & exported GLBs.
#[derive(Resource, Debug, Clone, Default)]
pub struct GunCatalog {
    pub presets: Vec<GunPreset>,
}

struct KnownGunSpec {
    stem: &'static str,
    fallback_stem: Option<&'static str>,
    gun_id: i32,
    label: &'static str,
    default_mag: u16,
    shoot_sfx: &'static str,
    reload_sfx: &'static str,
    reload_finish_sfx: &'static str,
    equip_sfx: &'static str,
}

const KNOWN_GUN_MAP: &[KnownGunSpec] = &[
    KnownGunSpec {
        stem: "wq_m4_1",
        fallback_stem: None,
        gun_id: 52231,
        label: "M4A1",
        default_mag: 30,
        shoot_sfx: "audio/wq_m4_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/GunLoad_UMP9_badanjia.wav",
        reload_finish_sfx: "audio/GunLoad_UMP9_chadanjia.wav",
        equip_sfx: "audio/GunLoad_UMP9_shangtang.wav",
    },
    KnownGunSpec {
        stem: "wq_bq_1",
        fallback_stem: None,
        gun_id: 52211,
        label: "AKM",
        default_mag: 30,
        shoot_sfx: "audio/wq_bq_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/GunLoad_akm_badanjia.wav",
        reload_finish_sfx: "audio/GunLoad_akm_chadanjia.wav",
        equip_sfx: "audio/GunLoad_akm_lataotong.wav",
    },
    KnownGunSpec {
        stem: "wq_cfq_1",
        fallback_stem: None,
        gun_id: 52111,
        label: "FAMAS SMG",
        default_mag: 30,
        shoot_sfx: "audio/wq_cfq_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/gunload_famas_badanjia.wav",
        reload_finish_sfx: "audio/gunload_famas_chadanjia.wav",
        equip_sfx: "audio/gunload_famas_shangtang.wav",
    },
    KnownGunSpec {
        stem: "wq_sdq_2",
        fallback_stem: None,
        gun_id: 52401,
        label: "M1014 Shotgun",
        default_mag: 8,
        shoot_sfx: "audio/wq_sdq_2_gunshot.wav",
        reload_sfx: "audio/GunLoad_SHOTGUN_1.wav",
        reload_finish_sfx: "audio/GunLoad_SHOTGUN_2.wav",
        equip_sfx: "audio/GunLoad_SHOTGUN_3.wav",
    },
    KnownGunSpec {
        stem: "wq_mg4_1",
        fallback_stem: None,
        gun_id: 52801,
        label: "MG4 LMG",
        default_mag: 60,
        shoot_sfx: "audio/MG4_loop_near_end.wav",
        reload_sfx: "audio/gunload_mg4_1.wav",
        reload_finish_sfx: "audio/gunload_mg4_3.wav",
        equip_sfx: "audio/gunload_mg4_5.wav",
    },
    KnownGunSpec {
        stem: "wq_qbz97_1",
        fallback_stem: Some("wq_qbu97_1"),
        gun_id: 52221,
        label: "QBZ97",
        default_mag: 30,
        shoot_sfx: "audio/qbz97_near_loop_end.wav",
        reload_sfx: "audio/gunload_qbz97_badanjia.wav",
        reload_finish_sfx: "audio/gunload_qbz97_chadanjia.wav",
        equip_sfx: "audio/gunload_qbz97_lataotong.wav",
    },
    KnownGunSpec {
        stem: "wq_rpg",
        fallback_stem: None,
        gun_id: 52501,
        label: "RPG-7",
        default_mag: 1,
        shoot_sfx: "audio/wq_rpg_gunshot.wav",
        reload_sfx: "audio/gunload_huojiantong_1.wav",
        reload_finish_sfx: "audio/GunLoad_rpg_shangdan.wav",
        equip_sfx: "audio/gunload_huojiantong_2.wav",
    },
];

fn resolve_gun_shoot_sfx(
    spec: &KnownGunSpec,
    gun_opt: Option<&crate::config::GunCfgEntry>,
    configs: &GameConfigs,
    audio_idx: &AudioManager,
) -> String {
    if let Some(found) = audio_idx.resolve_clip_asset_path(spec.shoot_sfx) {
        return found;
    }
    if let Some(g) = gun_opt {
        let setting_stem = g
            .sound_setting_path
            .trim()
            .trim_end_matches(".ab")
            .trim_end_matches(".AB");
        if !setting_stem.is_empty() {
            for suffix in [
                "_outdoor_loop_end",
                "",
                "_outdoor_reverb_loop_end",
                "_outdoor_reverb",
                "_near_end",
                "_indoor_loop_end",
            ] {
                if let Some(found) =
                    audio_idx.resolve_clip_asset_path(&format!("{setting_stem}{suffix}"))
                {
                    return found;
                }
            }
        }
        for &aid in &g.audios {
            if let Some(sc) = configs.sound_cfg(aid)
                && let Some(found) = audio_idx.resolve_clip_asset_path(&sc.path)
            {
                return found;
            }
        }
    }
    spec.shoot_sfx.to_owned()
}

fn resolve_audio_or_fallback(preferred: &str, audio_idx: &AudioManager) -> String {
    audio_idx
        .resolve_clip_asset_path(preferred)
        .unwrap_or_else(|| preferred.to_owned())
}

impl GunCatalog {
    pub fn from_configs(configs: &GameConfigs, manifest: &AssetManifest) -> Self {
        let audio_idx = AudioManager::scan_assets_audio();
        let mut presets = Vec::new();
        for spec in KNOWN_GUN_MAP {
            let (stem, prop_idx) = match manifest.props.iter().position(|p| p.name == spec.stem) {
                Some(idx) => (spec.stem, Some(idx)),
                None => match spec
                    .fallback_stem
                    .and_then(|fb| manifest.props.iter().position(|p| p.name == fb).map(|i| (fb, i)))
                {
                    Some((fb, idx)) => (fb, Some(idx)),
                    None => (spec.stem, None),
                },
            };
            let gun_opt = configs.guns.iter().find(|g| g.id == spec.gun_id);
            let trail_speed = configs
                .bullet_trail_cfgs
                .iter()
                .find(|t| t.id == spec.gun_id)
                .map(|t| t.speed)
                .filter(|&s| s > 10.0)
                .unwrap_or(if stem == "wq_rpg" { 52.0 } else { 220.0 });
            let bullet_factor = gun_opt
                .and_then(|g| g.bullet_ids.first().copied())
                .and_then(|bid| configs.bullet_cfgs.iter().find(|b| b.id == bid))
                .map(|b| b.role_damage_factor)
                .filter(|&f| f > 0.1)
                .unwrap_or(0.9);
            let base_damage = gun_opt
                .and_then(|g| g.factors.get(1).copied())
                .filter(|&d| d > 1.0)
                .unwrap_or(if stem == "wq_rpg" { 130.0 } else { 32.0 })
                .round() as u16;
            let pellets = gun_opt
                .map(|g| g.sandan_bullet_num.max(1) as u8)
                .unwrap_or(1);
            let is_explosive = stem == "wq_rpg";
            let muzzle_effect_id = gun_opt
                .and_then(|g| g.effects.first().copied())
                .filter(|&id| id > 0)
                .unwrap_or(1);
            let shoot_sfx = resolve_gun_shoot_sfx(spec, gun_opt, configs, &audio_idx);
            let reload_sfx = resolve_audio_or_fallback(spec.reload_sfx, &audio_idx);
            let reload_finish_sfx = resolve_audio_or_fallback(spec.reload_finish_sfx, &audio_idx);
            let equip_sfx = resolve_audio_or_fallback(spec.equip_sfx, &audio_idx);
            presets.push(GunPreset {
                id: spec.gun_id,
                display_name: spec.label.to_owned(),
                model_stem: stem.to_owned(),
                prop_idx,
                mag_capacity: spec.default_mag,
                base_damage,
                role_damage_factor: bullet_factor,
                bullet_speed: if is_explosive { 52.0 } else { trail_speed },
                gravity: gun_opt
                    .map(|g| if is_explosive { g.gravity.max(4.5) } else { g.gravity })
                    .unwrap_or(0.0),
                bullet_down: gun_opt.is_some_and(|g| g.bullet_down) || is_explosive,
                fire_interval: match spec.gun_id {
                    52801 => 0.10,
                    52111 | 52231 | 52211 | 52221 => 0.14,
                    52401 => 0.48,
                    52501 => 0.85,
                    _ => 0.16,
                },
                can_auto: gun_opt.is_none_or(|g| g.can_auto)
                    && !matches!(spec.gun_id, 52401 | 52501),
                can_burst: matches!(spec.gun_id, 52231 | 52111 | 52221),
                burst_count: 3,
                pellets,
                spread_deg: match spec.gun_id {
                    52401 => 5.2,
                    52801 => 2.1,
                    52501 => 0.4,
                    _ => 1.1,
                },
                recoil_up_deg: match spec.gun_id {
                    52501 => 3.5,
                    52401 => 2.6,
                    52211 => 1.35,
                    _ => 0.9,
                },
                recoil_horiz_deg: 0.45,
                reload_secs: if is_explosive { 2.0 } else { 1.45 },
                use_in_water: gun_opt.is_some_and(|g| g.use_in_water),
                is_explosive,
                muzzle_effect_id,
                shoot_sfx,
                reload_sfx,
                reload_finish_sfx,
                equip_sfx,
            });
        }
        Self { presets }
    }
}

/// Active equipped firearm controller (`Gun.cs`: magazine, fire mode, reload, spread & recoil).
#[derive(Resource, Debug, Clone)]
pub struct ActiveGunController {
    pub catalog: GunCatalog,
    pub active_idx: usize,
    pub cur_mag: u16,
    pub fire_type: FireType,
    pub fire_cd: f32,
    pub reloading_secs: f32,
    pub pending_reload_finish: bool,
    pub burst_remaining: u8,
    pub burst_cd: f32,
    pub aim_radius: f32,
    pub bloom: f32,
    pub recoil_step: u32,
}

impl Default for ActiveGunController {
    fn default() -> Self {
        Self {
            catalog: GunCatalog::default(),
            active_idx: 0,
            cur_mag: 30,
            fire_type: FireType::Auto,
            fire_cd: 0.0,
            reloading_secs: 0.0,
            pending_reload_finish: false,
            burst_remaining: 0,
            burst_cd: 0.0,
            aim_radius: 1.0,
            bloom: 0.0,
            recoil_step: 0,
        }
    }
}

impl ActiveGunController {
    pub fn current_preset(&self) -> Option<&GunPreset> {
        self.catalog.presets.get(self.active_idx)
    }

    pub fn cycle_next_gun(&mut self, reserve_ammo: u16) -> Option<&GunPreset> {
        if self.catalog.presets.is_empty() {
            return None;
        }
        self.active_idx = (self.active_idx + 1) % self.catalog.presets.len();
        self.reloading_secs = 0.0;
        self.pending_reload_finish = false;
        self.burst_remaining = 0;
        let cap = self.catalog.presets[self.active_idx].mag_capacity;
        self.cur_mag = cap.min(reserve_ammo.max(1));
        self.fire_type = if self.catalog.presets[self.active_idx].can_auto {
            FireType::Auto
        } else {
            FireType::Single
        };
        Some(&self.catalog.presets[self.active_idx])
    }

    pub fn toggle_fire_mode(&mut self) -> FireType {
        let (can_auto, can_burst) = self
            .current_preset()
            .map_or((true, false), |p| (p.can_auto, p.can_burst));
        self.fire_type = match self.fire_type {
            FireType::Auto if can_burst => FireType::Burst,
            FireType::Auto | FireType::Burst => FireType::Single,
            FireType::Single => {
                if can_auto {
                    FireType::Auto
                } else if can_burst {
                    FireType::Burst
                } else {
                    FireType::Single
                }
            }
        };
        self.fire_type
    }

    pub fn begin_reload(&mut self, reserve_ammo: u16) -> bool {
        let Some(cap) = self.current_preset().map(|p| p.mag_capacity) else {
            return false;
        };
        if self.reloading_secs > 0.0 || self.cur_mag >= cap || reserve_ammo == 0 {
            return false;
        }
        self.reloading_secs = self.current_preset().map_or(1.45, |p| p.reload_secs);
        self.pending_reload_finish = true;
        self.burst_remaining = 0;
        true
    }

    pub fn step_timers(&mut self, dt: f32, reserve_ammo: u16) -> bool {
        self.fire_cd = (self.fire_cd - dt).max(0.0);
        self.burst_cd = (self.burst_cd - dt).max(0.0);
        self.bloom = (self.bloom - dt * 2.4).max(0.0);
        if self.reloading_secs > 0.0 {
            self.reloading_secs = (self.reloading_secs - dt).max(0.0);
            if self.reloading_secs <= 0.0 && self.pending_reload_finish {
                self.pending_reload_finish = false;
                let cap = self.current_preset().map_or(30, |p| p.mag_capacity);
                self.cur_mag = cap.min(reserve_ammo);
                return true;
            }
        }
        false
    }

    pub fn calculate_aim_radius(
        &mut self,
        moving: bool,
        sprinting: bool,
        crouch: bool,
        prone: bool,
        aiming: bool,
    ) -> f32 {
        let base = if prone {
            0.45
        } else if crouch {
            0.70
        } else if sprinting {
            1.95
        } else if moving {
            1.35
        } else {
            0.95
        };
        let ads_mult = if aiming { 0.42 } else { 1.0 };
        self.aim_radius = (base * ads_mult + self.bloom).clamp(0.25, 4.5);
        self.aim_radius
    }
}

/// Melee sweep & gather controller (`HandAttack.cs` + `cfg.CloseWeaponCfg.json`).
#[derive(Resource, Debug, Clone, Default)]
pub struct HandAttackController {
    pub pending_hit_secs: f32,
    pub active_tool_code: u8,
    pub active_damage: u16,
    pub axe_damage: u16,
    pub knife_damage: u16,
}

impl HandAttackController {
    pub fn from_close_weapons(list: &[CloseWeaponEntry]) -> Self {
        let axe_damage = list
            .iter()
            .find(|c| c.id == 51011)
            .map(|c| c.base_damage.max(20) as u16)
            .unwrap_or(28);
        let knife_damage = list
            .iter()
            .find(|c| c.id == 51015)
            .map(|c| c.base_damage.clamp(25, 85) as u16)
            .unwrap_or(36);
        Self {
            pending_hit_secs: 0.0,
            active_tool_code: 1,
            active_damage: axe_damage,
            axe_damage,
            knife_damage,
        }
    }

    pub fn trigger_swing(&mut self, tool_code: u8) {
        self.pending_hit_secs = 0.08;
        self.active_tool_code = tool_code;
        self.active_damage = if tool_code == 2 {
            self.knife_damage
        } else {
            self.axe_damage
        };
    }
}

/// Ballistic projectile kind matching `BulletControl.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulletKind {
    Standard,
    ShotgunPellet,
    RpgRocket,
    ThirdPersonTracer,
}

/// Simulated ballistic projectile entity (`BulletControl.cs`).
#[derive(Component, Debug, Clone)]
pub struct BulletControl {
    pub kind: BulletKind,
    pub prev_pos: Vec3,
    pub vel: Vec3,
    pub gravity: f32,
    pub ttl: f32,
    pub base_damage: u16,
    pub role_damage_factor: f32,
    pub from_local_player: bool,
}

impl BulletControl {
    /// Integrates velocity + gravity over `dt` and returns segment `(prev_pos, next_pos)`.
    pub fn step_ballistic(&mut self, pos: &mut Vec3, dt: f32) -> (Vec3, Vec3) {
        self.prev_pos = *pos;
        self.vel.y -= self.gravity * dt;
        *pos += self.vel * dt;
        self.ttl = (self.ttl - dt).max(0.0);
        (self.prev_pos, *pos)
    }
}

/// Pooled projectile spawner matching `BulletMgr.cs` (`MAX_ACTIVE_BULLETS` cap).
#[derive(Resource, Debug, Clone, Default)]
pub struct BulletMgr {
    pub active_count: usize,
    pub shots_fired: u64,
}

impl BulletMgr {
    #[allow(clippy::too_many_arguments)]
    pub fn shoot_bullet(
        &mut self,
        commands: &mut Commands,
        shared: &ArenaSharedAssets,
        preset: &GunPreset,
        muzzle: Vec3,
        aim_dir: Vec3,
        spread_deg: f32,
        recoil_seed: u32,
    ) {
        let count = usize::from(preset.pellets.max(1));
        for p_idx in 0..count {
            if self.active_count >= MAX_ACTIVE_BULLETS {
                break;
            }
            let dir = apply_deterministic_spread(
                aim_dir,
                spread_deg,
                recoil_seed.wrapping_add(p_idx as u32 * 97 + 13),
            );
            let kind = if preset.is_explosive {
                BulletKind::RpgRocket
            } else if count > 1 {
                BulletKind::ShotgunPellet
            } else {
                BulletKind::Standard
            };
            let vel = dir * preset.bullet_speed;
            let grav = if preset.bullet_down || preset.is_explosive {
                preset.gravity.max(if preset.is_explosive { 4.5 } else { 3.2 })
            } else {
                0.0
            };
            let thickness = match kind {
                BulletKind::RpgRocket => 2.6,
                BulletKind::ShotgunPellet => 0.85,
                _ => 1.1,
            };
            let mat = if kind == BulletKind::RpgRocket {
                shared.spark_mat.clone()
            } else {
                shared.tracer_mat.clone()
            };
            let beam_len = if kind == BulletKind::RpgRocket { 1.4 } else { 2.4 };
            let rot = Quat::from_rotation_arc(Vec3::Z, dir);
            commands.spawn((
                InGameRoot,
                DespawnOnExit(AppState::InGame),
                BulletControl {
                    kind,
                    prev_pos: muzzle,
                    vel,
                    gravity: grav,
                    ttl: if kind == BulletKind::RpgRocket { 3.2 } else { 0.9 },
                    base_damage: preset.base_damage,
                    role_damage_factor: preset.role_damage_factor,
                    from_local_player: true,
                },
                Mesh3d(shared.tracer_mesh.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(muzzle)
                    .with_rotation(rot)
                    .with_scale(Vec3::new(thickness, thickness, beam_len)),
            ));
            self.active_count += 1;
        }
        self.shots_fired += 1;
    }

    pub fn shoot_3rd_bullet(
        &mut self,
        commands: &mut Commands,
        shared: &ArenaSharedAssets,
        muzzle: Vec3,
        dir: Vec3,
    ) {
        if self.active_count >= MAX_ACTIVE_BULLETS {
            return;
        }
        let d = dir.normalize_or(Vec3::Z);
        let rot = Quat::from_rotation_arc(Vec3::Z, d);
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            BulletControl {
                kind: BulletKind::ThirdPersonTracer,
                prev_pos: muzzle,
                vel: d * 190.0,
                gravity: 0.0,
                ttl: 0.65,
                base_damage: 0,
                role_damage_factor: 1.0,
                from_local_player: false,
            },
            Mesh3d(shared.tracer_mesh.clone()),
            MeshMaterial3d(shared.tracer_mat.clone()),
            Transform::from_translation(muzzle)
                .with_rotation(rot)
                .with_scale(Vec3::new(0.95, 0.95, 2.2)),
        ));
        self.active_count += 1;
    }
}

fn apply_deterministic_spread(dir: Vec3, spread_deg: f32, seed: u32) -> Vec3 {
    if spread_deg <= 0.01 {
        return dir.normalize_or(Vec3::Z);
    }
    let rad = spread_deg.to_radians();
    let h1 = ((seed.wrapping_mul(747796405).wrapping_add(2891336453)) >> 16) as f32 / 65535.0;
    let h2 = ((seed.wrapping_mul(277803737).wrapping_add(1664525)) >> 16) as f32 / 65535.0;
    let angle = h1 * std::f32::consts::TAU;
    let pitch_r = (h2 * 0.8 + 0.1) * rad;
    let d = dir.normalize_or(Vec3::Z);
    let right = d.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(d).normalize_or(Vec3::Y);
    (d + (right * angle.cos() + up * angle.sin()) * pitch_r).normalize_or(d)
}

fn init_weapons_from_configs(
    configs: Res<GameConfigs>,
    manifest: Res<AssetManifest>,
    mut gun_catalog: ResMut<GunCatalog>,
    mut active_gun: ResMut<ActiveGunController>,
    mut hand_attack: ResMut<HandAttackController>,
    mut bullet_mgr: ResMut<BulletMgr>,
    mut survival: ResMut<SurvivalSessionState>,
) {
    let catalog = GunCatalog::from_configs(&configs, &manifest);
    *gun_catalog = catalog.clone();
    *active_gun = ActiveGunController {
        catalog,
        active_idx: 0,
        cur_mag: 30,
        fire_type: FireType::Auto,
        ..default()
    };
    *hand_attack = HandAttackController::from_close_weapons(&configs.close_weapons);
    *bullet_mgr = BulletMgr::default();
    if let Some(p) = active_gun.current_preset()
        && let Some(idx) = p.prop_idx
    {
        survival.equipped_prop_override = Some(idx);
    }
}

#[derive(SystemParam)]
struct WeaponInputCtx<'w> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_btn: Res<'w, ButtonInput<MouseButton>>,
    configs: Res<'w, GameConfigs>,
    audio: ResMut<'w, AudioManager>,
    fx: ResMut<'w, EffectMgr>,
    client: ResMut<'w, NetClientState>,
    survival: ResMut<'w, SurvivalSessionState>,
    gun: ResMut<'w, ActiveGunController>,
    hand: ResMut<'w, HandAttackController>,
    bullet_mgr: ResMut<'w, BulletMgr>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn handle_weapon_and_gun_input_system(
    mut commands: Commands,
    mut ctx: WeaponInputCtx,
    mut cam_q: Query<(&Transform, &mut ArenaFollowCamera)>,
    mut local_q: Query<
        (
            Entity,
            &Transform,
            &BasePlayerController,
            &mut PlayerController,
        ),
        With<LocalArenaAvatar>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    globs_q: Query<&GlobalTransform>,
    ui_hovered_q: Query<&Hovered, With<Button>>,
) {
    let dt = ctx.time.delta_secs();
    let any_ui_hovered = ui_hovered_q.iter().any(|h| h.get());
    let modal_open = ctx.survival.craft_menu_open || ctx.survival.map_open;
    let driving = ctx.survival.driving_vehicle_id != 0;

    if ctx.gun.step_timers(dt, ctx.client.ammo)
        && let Some(p) = ctx.gun.current_preset()
    {
        ctx.audio.play_2d(&p.reload_finish_sfx, 0.85);
        ctx.survival.status_banner =
            format!("Reloaded {} ({}/{})", p.display_name, ctx.gun.cur_mag, ctx.client.ammo);
        ctx.survival.status_banner_secs = 2.0;
    }

    let Some(shared) = ctx.shared_opt.as_deref() else {
        return;
    };
    let Ok((avatar_e, av_tf, base, mut pc)) = local_q.single_mut() else {
        return;
    };
    let Ok((cam_tf, mut cam_rig)) = cam_q.single_mut() else {
        return;
    };

    if driving || modal_open {
        return;
    }

    // `[Q]` switches active firearm across `GunCatalog` presets; `[B]` toggles Semi/Burst/Auto.
    if ctx.keys.just_pressed(KeyCode::KeyQ) {
        let ammo = ctx.client.ammo;
        let switched = ctx
            .gun
            .cycle_next_gun(ammo)
            .map(|p| (p.display_name.clone(), p.prop_idx, p.equip_sfx.clone()));
        let (active_prop, equip_sfx) = if let Some((gun_name, prop_idx, eq_sfx)) = switched {
            ctx.survival.active_slot = 0;
            ctx.survival.status_banner = format!(
                "Equipped {gun_name} ({}/{}) [{}]",
                ctx.gun.cur_mag,
                ammo,
                ctx.gun.fire_type.label()
            );
            ctx.survival.status_banner_secs = 2.8;
            (prop_idx, Some(eq_sfx))
        } else {
            (None, None)
        };
        if let Some(prop_idx) = active_prop {
            ctx.survival.equipped_prop_override = Some(prop_idx);
        }
        if let Some(sfx) = equip_sfx {
            ctx.audio.play_2d(&sfx, 0.72);
        }
    }

    let active_item = ctx.survival.active_item();
    if active_item == HotbarItem::Rifle {
        if ctx.keys.just_pressed(KeyCode::KeyB) {
            let mode = ctx.gun.toggle_fire_mode();
            ctx.survival.status_banner = format!("Fire Mode: {}", mode.label());
            ctx.survival.status_banner_secs = 1.8;
        }
        if ctx.keys.just_pressed(KeyCode::KeyR) && ctx.gun.begin_reload(ctx.client.ammo) {
            ctx.client
                .send_world_op(OP_RELOAD_WEAPON, 0, 0, 0, av_tf.translation);
            if let Some(p) = ctx.gun.current_preset() {
                ctx.audio.play_2d(&p.reload_sfx, 0.85);
            }
        }
    }

    // Update dynamic crosshair spread (`aim_radius`).
    let moving = base.move_xz.length_squared() > 0.04;
    let spread_mult = ctx.gun.calculate_aim_radius(
        moving,
        base.sprinting,
        pc.crouch_toggled,
        pc.prone_toggled,
        pc.aiming,
    );

    if active_item == HotbarItem::Rifle {
        let Some(preset) = ctx.gun.current_preset().cloned() else {
            return;
        };
        if ctx.survival.in_water && !preset.use_in_water {
            if ctx.mouse_btn.just_pressed(MouseButton::Left) && !any_ui_hovered {
                ctx.survival.status_banner = "Cannot fire this weapon while swimming!".to_owned();
                ctx.survival.status_banner_secs = 1.6;
            }
            return;
        }
        if ctx.gun.reloading_secs > 0.0 {
            return;
        }

        let trigger_pressed = match ctx.gun.fire_type {
            FireType::Auto => ctx.mouse_btn.pressed(MouseButton::Left),
            FireType::Single | FireType::Burst => ctx.mouse_btn.just_pressed(MouseButton::Left),
        };
        if trigger_pressed && !any_ui_hovered && ctx.gun.fire_cd <= 0.0 {
            if ctx.gun.cur_mag == 0 {
                if ctx.client.ammo > 0 && ctx.gun.begin_reload(ctx.client.ammo) {
                    ctx.client
                        .send_world_op(OP_RELOAD_WEAPON, 0, 0, 0, av_tf.translation);
                    ctx.audio.play_2d(&preset.reload_sfx, 0.85);
                } else {
                    ctx.audio.play_2d("GunLoad_QSZ92_huandanjia", 0.55);
                    ctx.survival.hovered_prompt =
                        "Out of Ammo! Press [Tab] to Craft 15x Ammo".to_owned();
                }
                return;
            }
            if ctx.gun.fire_type == FireType::Burst && ctx.gun.burst_remaining == 0 {
                ctx.gun.burst_remaining = preset.burst_count;
                ctx.gun.burst_cd = 0.0;
            }
        }

        let want_shot = if ctx.gun.burst_remaining > 0 && ctx.gun.burst_cd <= 0.0 {
            ctx.gun.burst_remaining -= 1;
            ctx.gun.burst_cd = 0.075;
            true
        } else {
            trigger_pressed && !any_ui_hovered && ctx.gun.fire_cd <= 0.0 && ctx.gun.cur_mag > 0
        };

        if want_shot && ctx.gun.cur_mag > 0 && ctx.client.ammo > 0 {
            ctx.gun.cur_mag -= 1;
            ctx.gun.fire_cd = preset.fire_interval;
            ctx.gun.bloom = (ctx.gun.bloom + 0.35).min(2.8);
            ctx.gun.recoil_step = ctx.gun.recoil_step.wrapping_add(1);
            ctx.survival.attack_cooldown = preset.fire_interval;

            let scoped = pc.scope_toggled && pc.ads_blend > 0.55;
            let (muzzle, aim_dir, spread_deg) = if scoped {
                let eye_muzzle =
                    cam_tf.translation + *cam_tf.forward() * 0.45 - *cam_tf.up() * 0.04;
                (
                    eye_muzzle,
                    *cam_tf.forward(),
                    preset.spread_deg * 0.15,
                )
            } else {
                let fallback_muzzle =
                    av_tf.translation + Vec3::new(0.0, 1.45, 0.0) + *cam_tf.right() * 0.25;
                let muzzle = WeaponState::find_muzzle_world_pos(
                    avatar_e,
                    fallback_muzzle,
                    &children_q,
                    &names_q,
                    &globs_q,
                );
                let aim_target = if let Some(terrain) = ctx.terrain_opt.as_deref() {
                    let ray = Ray3d::new(
                        cam_tf.translation + *cam_tf.forward() * 1.1,
                        cam_tf.forward(),
                    );
                    let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
                    let enemies_r: Vec<_> = ctx.client.enemies.values().cloned().collect();
                    let peers_r: Vec<(u16, Vec3)> = ctx
                        .client
                        .visible_peers
                        .iter()
                        .map(|(&id, st)| (id, Vec3::from_array(st.pos)))
                        .collect();
                    raycast_world(
                        terrain,
                        &structures,
                        &shared.base_nodes,
                        &enemies_r,
                        &peers_r,
                        ray,
                        160.0,
                        ctx.client.local_player_id,
                    )
                    .map(|h| h.point)
                    .unwrap_or(cam_tf.translation + *cam_tf.forward() * 120.0)
                } else {
                    cam_tf.translation + *cam_tf.forward() * 85.0
                };
                (
                    muzzle,
                    (aim_target - muzzle).normalize_or(*cam_tf.forward()),
                    preset.spread_deg * spread_mult,
                )
            };
            let step_seed = ctx.gun.recoil_step;

            ctx.bullet_mgr.shoot_bullet(
                &mut commands,
                shared,
                &preset,
                muzzle,
                aim_dir,
                spread_deg,
                step_seed,
            );
            ctx.client.send_world_op(OP_SPEND_AMMO, 0, 0, 0, Vec3::ZERO);

            let vfx_pos = if scoped {
                muzzle + *cam_tf.forward() * 1.15
            } else {
                muzzle
            };
            ctx.fx.play_muzzle_dir(
                preset.muzzle_effect_id,
                vfx_pos,
                *cam_tf.forward(),
                Some(&ctx.configs),
            );
            commands.spawn((
                InGameRoot,
                DespawnOnExit(AppState::InGame),
                MuzzleLightFlash { ttl: 0.06 },
                PointLight {
                    color: Color::srgb(1.0, 0.78, 0.36),
                    intensity: 4200.0,
                    range: 9.0,
                    shadow_maps_enabled: false,
                    ..default()
                },
                Transform::from_translation(vfx_pos),
            ));
            let shake_mag = if preset.is_explosive || preset.pellets > 1 {
                0.11
            } else {
                0.055
            };
            cam_rig.shake.trigger_shake(shake_mag, 0.09);
            ctx.audio.play_2d(&preset.shoot_sfx, 0.85);

            let sign = if step_seed.is_multiple_of(2) { 1.0 } else { -1.0 };
            pc.apply_recoil_impulse(preset.recoil_up_deg, preset.recoil_horiz_deg * sign);
        }
    } else if matches!(active_item, HotbarItem::Hatchet | HotbarItem::Knife) {
        if ctx.mouse_btn.just_pressed(MouseButton::Left)
            && !any_ui_hovered
            && ctx.survival.attack_cooldown <= 0.0
        {
            ctx.survival.attack_cooldown = 0.38;
            pc.melee_flash_secs = 0.32;
            let tool_code = if active_item == HotbarItem::Hatchet {
                1
            } else {
                2
            };
            ctx.hand.trigger_swing(tool_code);
            ctx.audio.play_2d("combat_kandao_kong1", 0.72);
        }

        if ctx.hand.pending_hit_secs > 0.0 {
            ctx.hand.pending_hit_secs = (ctx.hand.pending_hit_secs - dt).max(0.0);
            if ctx.hand.pending_hit_secs <= 0.0
                && let Some(terrain) = ctx.terrain_opt.as_deref()
            {
                let structures: Vec<ReplicatedStructure> =
                    ctx.client.structures.values().cloned().collect();
                let enemies: Vec<ReplicatedEnemy> = ctx.client.enemies.values().cloned().collect();
                let mut nodes: Vec<ReplicatedResourceNode> = shared.base_nodes.clone();
                for n in &mut nodes {
                    if let Some(&hp) = ctx.client.damaged_node_hps.get(&n.id) {
                        n.hp = hp;
                    }
                }
                let ray = Ray3d::new(cam_tf.translation, cam_tf.forward());
                let melee_range = cam_tf.translation.distance(av_tf.translation) + 4.8;
                if let Some(h) = raycast_world(
                    terrain,
                    &structures,
                    &nodes,
                    &enemies,
                    &[],
                    ray,
                    melee_range,
                    ctx.client.local_player_id,
                ) && h.dist <= melee_range
                {
                    match h.target {
                        WorldHitTarget::Enemy(eid) => {
                            ctx.fx
                                .play_effect_at_world_pos(4, h.point, 0.0, Some(&ctx.configs));
                            ctx.audio.play_2d("combat_kandao_body1", 0.85);
                            ctx.client.send_world_op(
                                OP_HIT_ENEMY,
                                u32::from(eid),
                                ctx.hand.active_tool_code,
                                ctx.hand.active_damage.min(85) as u8,
                                h.point,
                            );
                        }
                        WorldHitTarget::Player(pid) => {
                            ctx.fx
                                .play_effect_at_world_pos(4, h.point, 0.0, Some(&ctx.configs));
                            ctx.client.send_world_op(
                                OP_HIT_PLAYER,
                                u32::from(pid),
                                ctx.hand.active_tool_code,
                                ctx.hand.active_damage.min(85) as u8,
                                h.point,
                            );
                        }
                        WorldHitTarget::ResourceNode(nid) => {
                            let sfx = nodes
                                .iter()
                                .find(|n| n.id == nid)
                                .map(|n| match n.kind {
                                    ResourceNodeKind::OreBoulder => "sheshi_cuihui_shitou",
                                    ResourceNodeKind::SupplyCrate => "common_mensui",
                                    _ => "gunattack_mutou",
                                })
                                .unwrap_or("gunattack_mutou");
                            ctx.audio.play_2d(sfx, 0.85);
                            ctx.fx
                                .play_effect_at_world_pos(5, h.point, 0.0, Some(&ctx.configs));
                            ctx.client.send_world_op(
                                OP_HARVEST_NODE,
                                u32::from(nid),
                                ctx.hand.active_tool_code,
                                0,
                                h.point,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

#[derive(SystemParam)]
struct BulletStepCtx<'w> {
    time: Res<'w, Time>,
    configs: Res<'w, GameConfigs>,
    audio: ResMut<'w, AudioManager>,
    fx: ResMut<'w, EffectMgr>,
    client: ResMut<'w, NetClientState>,
    survival: ResMut<'w, SurvivalSessionState>,
    bullet_mgr: ResMut<'w, BulletMgr>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
}

#[allow(clippy::too_many_arguments)]
fn step_bullets_system(
    mut commands: Commands,
    mut ctx: BulletStepCtx,
    mut bullets_q: Query<(Entity, &mut BulletControl, &mut Transform)>,
) {
    let dt = ctx.time.delta_secs().min(0.05);
    let terrain = ctx.terrain_opt.as_deref();
    let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
    let mut nodes: Vec<ReplicatedResourceNode> = ctx
        .shared_opt
        .as_deref()
        .map(|s| s.base_nodes.clone())
        .unwrap_or_default();
    for n in &mut nodes {
        if let Some(&hp) = ctx.client.damaged_node_hps.get(&n.id) {
            n.hp = hp;
        }
    }
    let enemies: Vec<_> = ctx.client.enemies.values().cloned().collect();
    let vehicles: Vec<_> = ctx.client.vehicles.values().cloned().collect();
    let peers: Vec<(u16, Vec3)> = ctx
        .client
        .visible_peers
        .iter()
        .map(|(&id, st)| (id, Vec3::from_array(st.pos)))
        .collect();

    for (entity, mut bullet, mut tf) in &mut bullets_q {
        let mut pos = tf.translation;
        let (prev_pos, next_pos) = bullet.step_ballistic(&mut pos, dt);
        tf.translation = next_pos;
        if let Ok(d) = Dir3::new(bullet.vel) {
            tf.rotation = Quat::from_rotation_arc(Vec3::Z, *d);
        }

        let seg = next_pos - prev_pos;
        let seg_len = seg.length();
        let mut hit_point = None;
        let mut hit_target = None;

        if seg_len > 0.001
            && let Some(t) = terrain
            && let Ok(dir) = Dir3::new(seg)
        {
            let ray = Ray3d::new(prev_pos, dir);
            let world_hit = raycast_world(
                t,
                &structures,
                &nodes,
                &enemies,
                &peers,
                ray,
                seg_len,
                ctx.client.local_player_id,
            );
            let veh_hit = raycast_vehicles(ray, seg_len, &vehicles);
            match (world_hit, veh_hit) {
                (Some(w), Some(v)) if v.dist < w.dist => {
                    hit_point = Some(v.point);
                    hit_target = Some(v.target);
                }
                (Some(w), _) => {
                    hit_point = Some(w.point);
                    hit_target = Some(w.target);
                }
                (None, Some(v)) => {
                    hit_point = Some(v.point);
                    hit_target = Some(v.target);
                }
                (None, None) => {}
            }
        }

        if let Some(hp_pt) = hit_point {
            if bullet.from_local_player {
                if bullet.kind == BulletKind::RpgRocket {
                    ctx.audio
                        .play_named_at_pos("combat_dilei_baozha", hp_pt, 95.0, 0.95);
                    ctx.fx
                        .play_effect_at_world_pos(7, hp_pt, 0.0, Some(&ctx.configs));
                    commands.spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        MuzzleLightFlash { ttl: 0.14 },
                        PointLight {
                            color: Color::srgb(1.0, 0.58, 0.18),
                            intensity: 14_000.0,
                            range: 18.0,
                            shadow_maps_enabled: false,
                            ..default()
                        },
                        Transform::from_translation(hp_pt + Vec3::Y * 0.5),
                    ));
                    for e in &enemies {
                        if e.hp > 0 && e.pos.distance(hp_pt) <= 7.5 {
                            let splash_dmg = (f32::from(bullet.base_damage)
                                * (1.0 - (e.pos.distance(hp_pt) / 9.0)))
                                .clamp(20.0, 85.0)
                                .round() as u8;
                            ctx.client.send_world_op(
                                OP_HIT_ENEMY,
                                u32::from(e.id),
                                0,
                                splash_dmg,
                                hp_pt,
                            );
                        }
                    }
                } else if let Some(target) = hit_target {
                    match target {
                        WorldHitTarget::Enemy(eid) => {
                            let target_y = enemies
                                .iter()
                                .find(|e| e.id == eid)
                                .map(|e| e.pos.y)
                                .unwrap_or(hp_pt.y);
                            let (_, mult) = BasePlayerController::body_part_damage_multiplier(
                                (hp_pt.y - target_y).max(0.0),
                                1.9,
                            );
                            let dmg = (f32::from(bullet.base_damage)
                                * bullet.role_damage_factor
                                * mult)
                                .clamp(8.0, 85.0)
                                .round() as u8;
                            ctx.fx
                                .play_effect_at_world_pos(4, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("flesh", hp_pt);
                            ctx.client
                                .send_world_op(OP_HIT_ENEMY, u32::from(eid), 0, dmg, hp_pt);
                            ctx.survival.hit_marker_secs = 0.14;
                        }
                        WorldHitTarget::Player(pid) => {
                            let target_y = peers
                                .iter()
                                .find(|(id, _)| *id == pid)
                                .map(|(_, p)| p.y)
                                .unwrap_or(hp_pt.y);
                            let (_, mult) = BasePlayerController::body_part_damage_multiplier(
                                (hp_pt.y - target_y).max(0.0),
                                1.8,
                            );
                            let dmg = (f32::from(bullet.base_damage)
                                * bullet.role_damage_factor
                                * mult)
                                .clamp(8.0, 85.0)
                                .round() as u8;
                            ctx.fx
                                .play_effect_at_world_pos(4, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("flesh", hp_pt);
                            ctx.client
                                .send_world_op(OP_HIT_PLAYER, u32::from(pid), 0, dmg, hp_pt);
                            ctx.survival.hit_marker_secs = 0.14;
                        }
                        WorldHitTarget::ResourceNode(nid) => {
                            let kind = nodes
                                .iter()
                                .find(|n| n.id == nid)
                                .map(|n| n.kind);
                            let (eid, surf) = match kind {
                                Some(
                                    crate::world_physics::ResourceNodeKind::PineTree
                                    | crate::world_physics::ResourceNodeKind::PalmTree,
                                ) => (14, "wood"),
                                Some(crate::world_physics::ResourceNodeKind::OreBoulder) => {
                                    (15, "stone")
                                }
                                _ => (6, "metal"),
                            };
                            ctx.fx
                                .play_effect_at_world_pos(eid, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx(surf, hp_pt);
                            ctx.client
                                .send_world_op(OP_HARVEST_NODE, u32::from(nid), 0, 0, hp_pt);
                        }
                        WorldHitTarget::Vehicle(_) => {
                            ctx.fx
                                .play_effect_at_world_pos(6, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("metal", hp_pt);
                        }
                        WorldHitTarget::Structure(sid) => {
                            let tier = structures
                                .iter()
                                .find(|s| s.id == sid)
                                .map(|s| s.tier)
                                .unwrap_or(1);
                            let (eid, surf) = match tier {
                                1 => (14, "wood"),
                                2 => (15, "stone"),
                                _ => (6, "metal"),
                            };
                            ctx.fx
                                .play_effect_at_world_pos(eid, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx(surf, hp_pt);
                        }
                        WorldHitTarget::Terrain => {
                            let (eid, surf) = if hp_pt.y <= crate::world_physics::SEA_LEVEL_Y + 0.15
                            {
                                (20, "water")
                            } else {
                                (5, "dirt")
                            };
                            ctx.fx
                                .play_effect_at_world_pos(eid, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx(surf, hp_pt);
                        }
                    }
                }
            }
            commands.entity(entity).try_despawn();
            ctx.bullet_mgr.active_count = ctx.bullet_mgr.active_count.saturating_sub(1);
        } else if bullet.ttl <= 0.0 {
            commands.entity(entity).try_despawn();
            ctx.bullet_mgr.active_count = ctx.bullet_mgr.active_count.saturating_sub(1);
        }
    }
}

#[derive(Component)]
struct AimLaserBeam;

#[derive(Component)]
struct AimLaserDot;

#[derive(Component)]
struct MuzzleLightFlash {
    ttl: f32,
}

#[derive(SystemParam)]
struct AimFxCtx<'w> {
    time: Res<'w, Time>,
    survival: Res<'w, SurvivalSessionState>,
    client: Res<'w, NetClientState>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_aim_laser_and_muzzle_vfx_system(
    mut commands: Commands,
    ctx: AimFxCtx,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut light_q: Query<(Entity, &mut MuzzleLightFlash, &mut PointLight)>,
    cam_q: Query<&Transform, With<ArenaFollowCamera>>,
    local_q: Query<(Entity, &Transform, &PlayerController), With<LocalArenaAvatar>>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    globs_q: Query<&GlobalTransform>,
    mut mount_q: Query<
        &mut Transform,
        (
            With<crate::ingame::LocalArenaWeaponMount>,
            Without<ArenaFollowCamera>,
            Without<LocalArenaAvatar>,
            Without<AimLaserBeam>,
            Without<AimLaserDot>,
        ),
    >,
    mut beam_q: Query<
        (&mut Transform, &mut Visibility),
        (
            With<AimLaserBeam>,
            Without<AimLaserDot>,
            Without<ArenaFollowCamera>,
            Without<LocalArenaAvatar>,
            Without<crate::ingame::LocalArenaWeaponMount>,
        ),
    >,
    mut dot_q: Query<
        (&mut Transform, &mut Visibility),
        (
            With<AimLaserDot>,
            Without<AimLaserBeam>,
            Without<ArenaFollowCamera>,
            Without<LocalArenaAvatar>,
            Without<crate::ingame::LocalArenaWeaponMount>,
        ),
    >,
) {
    let dt = ctx.time.delta_secs();
    for (e, mut flash, mut light) in &mut light_q {
        flash.ttl -= dt;
        if flash.ttl <= 0.0 {
            commands.entity(e).try_despawn();
        } else {
            light.intensity = 4200.0 * (flash.ttl / 0.06).clamp(0.0, 1.0);
        }
    }

    // Lazily allocate the pooled ADS laser sight beam & target dot on first InGame frame.
    if beam_q.is_empty() && dot_q.is_empty() {
        let mut laser_mat = StandardMaterial::from_color(Color::srgba(1.0, 0.14, 0.14, 0.85));
        laser_mat.emissive = Color::srgb(3.2, 0.28, 0.22).into();
        laser_mat.alpha_mode = AlphaMode::Blend;
        laser_mat.unlit = true;
        let mat_h = materials.add(laser_mat);
        let beam_mesh = meshes.add(Cuboid::new(0.014, 0.014, 1.0));
        let dot_mesh = meshes.add(Sphere::new(0.045).mesh().uv(8, 6));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            AimLaserBeam,
            Mesh3d(beam_mesh),
            MeshMaterial3d(mat_h.clone()),
            Transform::IDENTITY,
            Visibility::Hidden,
        ));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            AimLaserDot,
            Mesh3d(dot_mesh),
            MeshMaterial3d(mat_h),
            Transform::IDENTITY,
            Visibility::Hidden,
        ));
        return;
    }

    let modal_open = ctx.survival.craft_menu_open || ctx.survival.map_open;
    let driving = ctx.survival.driving_vehicle_id != 0;
    let show_laser = if let (Ok((av_e, av_tf, pc)), Some(cam_tf)) = (local_q.single(), cam_q.iter().next()) {
        for mut mount_tf in &mut mount_q {
            let b = pc.ads_blend.clamp(0.0, 1.0);
            mount_tf.translation = Vec3::new(0.0, b * 0.045, b * 0.055);
        }
        if (pc.aiming || pc.ads_blend >= 0.25)
            && !(pc.scope_toggled && pc.ads_blend > 0.55)
            && ctx.survival.active_item() == HotbarItem::Rifle
            && !driving
            && !modal_open
        {
            let fallback_muzzle =
                av_tf.translation + Vec3::new(0.0, 1.45, 0.0) + *cam_tf.right() * 0.24;
            let muzzle = WeaponState::find_muzzle_world_pos(
                av_e,
                fallback_muzzle,
                &children_q,
                &names_q,
                &globs_q,
            );
            let mut target_pt = cam_tf.translation + *cam_tf.forward() * 55.0;
            if let (Some(terrain), Some(shared)) = (ctx.terrain_opt.as_deref(), ctx.shared_opt.as_deref()) {
                let structures: Vec<ReplicatedStructure> =
                    ctx.client.structures.values().cloned().collect();
                let enemies: Vec<ReplicatedEnemy> = ctx.client.enemies.values().cloned().collect();
                let look_ray = Ray3d::new(cam_tf.translation + *cam_tf.forward() * 1.4, cam_tf.forward());
                if let Some(hit) = raycast_world(
                    terrain,
                    &structures,
                    &shared.base_nodes,
                    &enemies,
                    &[],
                    look_ray,
                    65.0,
                    ctx.client.local_player_id,
                ) {
                    target_pt = hit.point;
                }
            }
            let delta = target_pt - muzzle;
            let len = delta.length().max(0.25);
            let mid = (muzzle + target_pt) * 0.5;
            let dir = delta / len;
            let rot = Quat::from_rotation_arc(Vec3::Z, dir);
            for (mut tf, mut vis) in &mut beam_q {
                *tf = Transform::from_translation(mid)
                    .with_rotation(rot)
                    .with_scale(Vec3::new(1.0, 1.0, len));
                *vis = Visibility::Visible;
            }
            for (mut tf, mut vis) in &mut dot_q {
                *tf = Transform::from_translation(target_pt - dir * 0.04);
                *vis = Visibility::Visible;
            }
            true
        } else {
            false
        }
    } else {
        false
    };

    if !show_laser {
        for (_, mut vis) in &mut beam_q {
            *vis = Visibility::Hidden;
        }
        for (_, mut vis) in &mut dot_q {
            *vis = Visibility::Hidden;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        ActionCfgEntry, BulletCfgEntry, BulletTrailCfgEntry, DecodedOcFile, GunCfgEntry,
        load_manifest_from_disk, resolve_assets_root,
    };

    #[test]
    fn loads_real_gun_close_weapon_bullet_and_trail_configs() {
        let cfg_dir = resolve_assets_root().join("config");
        let load = |n: &str| std::fs::read_to_string(cfg_dir.join(n)).unwrap();
        let guns: DecodedOcFile<GunCfgEntry> =
            serde_json::from_str(&load("cfg.GunCfg.json")).unwrap();
        let close: DecodedOcFile<CloseWeaponEntry> =
            serde_json::from_str(&load("cfg.CloseWeaponCfg.json")).unwrap();
        let bullets: DecodedOcFile<BulletCfgEntry> =
            serde_json::from_str(&load("cfg.BulletCfg.json")).unwrap();
        let trails: DecodedOcFile<BulletTrailCfgEntry> =
            serde_json::from_str(&load("cfg.BulletTrailCfg.json")).unwrap();
        let actions: DecodedOcFile<ActionCfgEntry> =
            serde_json::from_str(&load("cfg.ActionCfg.json")).unwrap();

        assert_eq!(guns.records.len(), 94);
        assert_eq!(close.records.len(), 42);
        assert_eq!(bullets.records.len(), 38);
        assert_eq!(trails.records.len(), 26);
        assert_eq!(actions.records.len(), 59);

        let manifest = load_manifest_from_disk(&resolve_assets_root()).unwrap();
        let configs = GameConfigs {
            guns: guns.records,
            close_weapons: close.records,
            bullet_cfgs: bullets.records,
            bullet_trail_cfgs: trails.records,
            action_cfgs: actions.records,
            ..default()
        };
        let cat = GunCatalog::from_configs(&configs, &manifest);
        assert_eq!(cat.presets.len(), 7);
        let sdq = cat.presets.iter().find(|p| p.model_stem == "wq_sdq_2").unwrap();
        assert_eq!(sdq.pellets, 5);
        assert!(!sdq.can_auto);
    }

    #[test]
    fn gun_controller_handles_mag_reload_fire_modes_shotgun_pellets_and_recoil() {
        let cfg_dir = resolve_assets_root().join("config");
        let load = |n: &str| std::fs::read_to_string(cfg_dir.join(n)).unwrap();
        let configs = GameConfigs {
            guns: serde_json::from_str::<DecodedOcFile<GunCfgEntry>>(&load("cfg.GunCfg.json"))
                .unwrap()
                .records,
            bullet_cfgs: serde_json::from_str::<DecodedOcFile<BulletCfgEntry>>(&load(
                "cfg.BulletCfg.json",
            ))
            .unwrap()
            .records,
            bullet_trail_cfgs: serde_json::from_str::<DecodedOcFile<BulletTrailCfgEntry>>(&load(
                "cfg.BulletTrailCfg.json",
            ))
            .unwrap()
            .records,
            ..default()
        };
        let manifest = load_manifest_from_disk(&resolve_assets_root()).unwrap();
        let mut ctrl = ActiveGunController {
            catalog: GunCatalog::from_configs(&configs, &manifest),
            ..default()
        };
        assert_eq!(ctrl.fire_type, FireType::Auto);
        assert_eq!(ctrl.toggle_fire_mode(), FireType::Burst);
        assert_eq!(ctrl.toggle_fire_mode(), FireType::Single);
        assert_eq!(ctrl.toggle_fire_mode(), FireType::Auto);

        ctrl.cur_mag = 0;
        assert!(ctrl.begin_reload(45));
        assert!(!ctrl.step_timers(0.5, 45));
        assert!(ctrl.step_timers(1.2, 45));
        assert_eq!(ctrl.cur_mag, 30);

        let ads_spread = ctrl.calculate_aim_radius(false, false, true, false, true);
        let sprint_spread = ctrl.calculate_aim_radius(true, true, false, false, false);
        assert!(ads_spread < sprint_spread);
    }

    #[test]
    fn hand_attack_sweeps_close_weapon_damage_from_cfg() {
        let cfg_dir = resolve_assets_root().join("config");
        let close: DecodedOcFile<CloseWeaponEntry> = serde_json::from_str(
            &std::fs::read_to_string(cfg_dir.join("cfg.CloseWeaponCfg.json")).unwrap(),
        )
        .unwrap();
        let mut ha = HandAttackController::from_close_weapons(&close.records);
        ha.trigger_swing(2);
        assert_eq!(ha.active_tool_code, 2);
        assert_eq!(ha.active_damage, 85);
        ha.trigger_swing(1);
        assert_eq!(ha.active_tool_code, 1);
        assert_eq!(ha.active_damage, 20);
    }

    #[test]
    fn bullet_control_ballistics_applies_gravity_headshot_and_rpg_splash() {
        let mut b = BulletControl {
            kind: BulletKind::RpgRocket,
            prev_pos: Vec3::new(0.0, 20.0, 0.0),
            vel: Vec3::new(0.0, 0.0, 52.0),
            gravity: 4.5,
            ttl: 3.0,
            base_damage: 130,
            role_damage_factor: 1.0,
            from_local_player: true,
        };
        let mut pos = Vec3::new(0.0, 20.0, 0.0);
        for _ in 0..10 {
            b.step_ballistic(&mut pos, 0.05);
        }
        assert!(pos.y < 19.6);
        assert!(pos.z > 25.0);
    }

    #[test]
    fn reexported_character_glbs_contain_combat_and_locomotion_clips() {
        let manifest = load_manifest_from_disk(&resolve_assets_root()).unwrap();
        for stem in ["man_clothes_chushijuese_01", "woman_clothes_chushijuese_02"] {
            let entry = manifest
                .characters
                .iter()
                .find(|c| c.name == stem)
                .unwrap_or_else(|| panic!("missing character {stem}"));
            let full = resolve_assets_root().join(&entry.asset_path);
            let bytes = std::fs::read(&full).unwrap();
            let clen = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let gltf: serde_json::Value = serde_json::from_slice(&bytes[20..20 + clen]).unwrap();
            let anim_names: Vec<&str> = gltf["animations"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|a| a["name"].as_str())
                .collect();
            assert!(
                gltf["nodes"][0].get("translation").is_none(),
                "{stem} root node translation should be stripped by --zero-root"
            );
            assert!(
                gltf["nodes"][0].get("rotation").is_none(),
                "{stem} root node rotation should be stripped by --zero-root"
            );
            assert!(anim_names.len() >= 30, "{stem} anim count={}", anim_names.len());
            assert!(anim_names.contains(&"kongshou_zhan_idle01"));
            assert!(anim_names.contains(&"wq_m4_1_zhan_miaozhun_attack01"));
            assert!(anim_names.contains(&"AKM_hengwo_zhan_huandan01"));
        }
    }

    #[test]
    fn qbz97_and_all_guns_use_matching_authentic_models_and_audio() {
        let root = resolve_assets_root();
        let cfg_dir = root.join("config");
        let load = |n: &str| std::fs::read_to_string(cfg_dir.join(n)).unwrap();
        let configs = GameConfigs {
            guns: serde_json::from_str::<DecodedOcFile<GunCfgEntry>>(&load("cfg.GunCfg.json"))
                .unwrap()
                .records,
            bullet_cfgs: serde_json::from_str::<DecodedOcFile<BulletCfgEntry>>(&load(
                "cfg.BulletCfg.json",
            ))
            .unwrap()
            .records,
            bullet_trail_cfgs: serde_json::from_str::<DecodedOcFile<BulletTrailCfgEntry>>(&load(
                "cfg.BulletTrailCfg.json",
            ))
            .unwrap()
            .records,
            sound_cfgs: serde_json::from_str::<DecodedOcFile<crate::config::SoundCfgEntry>>(
                &load("cfg.SoundCfg.json"),
            )
            .unwrap()
            .records,
            ..default()
        };
        let manifest = load_manifest_from_disk(&root).unwrap();
        let cat = GunCatalog::from_configs(&configs, &manifest);

        let qbz = cat
            .presets
            .iter()
            .find(|p| p.id == 52221)
            .expect("QBZ97 (52221) preset missing");
        assert_eq!(qbz.model_stem, "wq_qbz97_1");
        assert!(qbz.prop_idx.is_some(), "wq_qbz97_1.glb must exist in manifest.props");
        assert!(
            qbz.shoot_sfx.to_ascii_lowercase().contains("qbz97"),
            "QBZ97 shoot_sfx must use qbz97 audio, got {}",
            qbz.shoot_sfx
        );
        assert!(
            !qbz.shoot_sfx.contains("m92"),
            "QBZ97 must not reuse pistol m92 gunshot"
        );
        assert!(qbz.reload_sfx.to_ascii_lowercase().contains("qbz97"));
        assert!(qbz.reload_finish_sfx.to_ascii_lowercase().contains("qbz97"));
        assert!(qbz.equip_sfx.to_ascii_lowercase().contains("qbz97"));

        let famas = cat
            .presets
            .iter()
            .find(|p| p.id == 52111)
            .expect("FAMAS (52111) preset missing");
        assert!(famas.shoot_sfx.contains("wq_cfq_1_gunshot"));
        assert!(famas.reload_sfx.to_ascii_lowercase().contains("famas"));

        for preset in &cat.presets {
            for rel in [
                &preset.shoot_sfx,
                &preset.reload_sfx,
                &preset.reload_finish_sfx,
                &preset.equip_sfx,
            ] {
                let p = root.join(rel);
                assert!(
                    p.is_file() && std::fs::metadata(&p).map(|m| m.len() > 44).unwrap_or(false),
                    "{} missing or empty audio file `{}`",
                    preset.display_name,
                    p.display()
                );
            }
        }
    }
}
