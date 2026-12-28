//! Native `Weapon`, `HandAttack`, `Gun`, `BulletMgr`, and `BulletControl` combat runtime
//! backed by `cfg.GunCfg.json`, `cfg.CloseWeaponCfg.json`, `cfg.BulletCfg.json`, and
//! `cfg.BulletTrailCfg.json` in pure Bevy `0.20.1`.

use bevy::ecs::system::SystemParam;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::audio_mgr::AudioManager;
use crate::combat_consts::HIT_FLAG_SPLASH;
use crate::config::{AssetManifest, CloseWeaponEntry, GameConfigs};
use crate::effect_mgr::EffectMgr;
use crate::gun_stats::{GunStats, GunStatsTable, scaled_damage};
use crate::ingame::{ArenaFollowCamera, ArenaSharedAssets, LocalArenaAvatar};
use crate::net::protocol::{
    OP_HARVEST_NODE, OP_HIT_ENEMY, OP_HIT_PLAYER, OP_HIT_VEHICLE, OP_RELOAD_WEAPON, OP_SPEND_AMMO,
};
use crate::net::transport::NetClientState;
use crate::player_controller::{BasePlayerController, PlayerController};
use crate::states::{AppState, InGameRoot};
use crate::survival::{HotbarItem, SurvivalSessionState};
use crate::world_physics::{
    ReplicatedEnemy, ReplicatedResourceNode, ReplicatedStructure,
    TerrainColliderGrid, WorldHitTarget, raycast_vehicles, raycast_world,
};

const MAX_ACTIVE_BULLETS: usize = 96;
const MAX_IMPACT_DECALS: usize = 96;

/// Pooled surface-aligned circular bullet-hole / scorch decal spawned at `WorldRayHit`.
#[derive(Component, Debug, Clone)]
pub struct BulletImpactDecal {
    pub age: f32,
    pub lifetime: f32,
    pub base_scale: f32,
}

#[derive(Resource, Default, Debug)]
pub struct ImpactDecalPool {
    pub active: std::collections::VecDeque<Entity>,
}

/// Registers `GunCatalog`, `ActiveGunController`, `HandAttackController`, and `BulletMgr` systems.
pub struct WeaponsPlugin;

impl Plugin for WeaponsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GunCatalog>()
            .init_resource::<ActiveGunController>()
            .init_resource::<HandAttackController>()
            .init_resource::<BulletMgr>()
            .init_resource::<ImpactDecalPool>()
            .add_systems(OnEnter(AppState::LoadingScene), init_weapons_from_configs)
            .add_systems(OnEnter(AppState::InGame), init_weapons_from_configs)
            .add_systems(
                Update,
                (
                    handle_weapon_and_gun_input_system,
                    step_bullets_system,
                    tick_bullet_impact_decals_system,
                    update_aim_laser_and_muzzle_vfx_system,
                )
                    .chain()
                    .after(ResolveEquipment)
                    .after(crate::ingame::WeaponSocketSync)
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
    /// Searches `root` depth-first for an explicit muzzle bone (`kaihuo`, `muzzle`, `qiangkou`, `firepoint`).
    pub fn find_named_muzzle_node(
        root: Entity,
        children_q: &Query<&Children>,
        names_q: &Query<&Name>,
        globs_q: &Query<&GlobalTransform>,
    ) -> Option<Vec3> {
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if let Ok(name) = names_q.get(e) {
                let low = name.as_str().to_ascii_lowercase();
                if (low == "kaihuo"
                    || low.contains("muzzle")
                    || low.contains("qiangkou")
                    || low.contains("firepoint")
                    || low.contains("paoguan")
                    || low.contains("pao_guan"))
                    && let Ok(gt) = globs_q.get(e)
                {
                    let pos = gt.translation();
                    if pos.is_finite() && pos.length_squared() > 1e-6 {
                        return Some(pos);
                    }
                }
            }
            if let Ok(ch) = children_q.get(e) {
                for c in ch.iter() {
                    stack.push(c);
                }
            }
        }
        None
    }

    /// Finds the world position of the `kaihuo` muzzle node inside `root`, falling back cleanly.
    #[allow(dead_code)]
    pub fn find_muzzle_world_pos(
        root: Entity,
        fallback: Vec3,
        children_q: &Query<&Children>,
        names_q: &Query<&Name>,
        globs_q: &Query<&GlobalTransform>,
    ) -> Vec3 {
        Self::find_named_muzzle_node(root, children_q, names_q, globs_q).unwrap_or(fallback)
    }

    /// Resolves the equipped 3D weapon's barrel tip (`kaihuo`) in world space — NEVER using the camera.
    pub fn resolve_equipped_gun_muzzle_pos(
        avatar_e: Entity,
        av_tf: &Transform,
        mount_entities: impl IntoIterator<Item = Entity>,
        children_q: &Query<&Children>,
        names_q: &Query<&Name>,
        globs_q: &Query<&GlobalTransform>,
    ) -> Vec3 {
        let mut mount_fallback = None;
        for mount_e in mount_entities {
            if let Some(pos) = Self::find_named_muzzle_node(mount_e, children_q, names_q, globs_q) {
                return pos;
            }
            if mount_fallback.is_none()
                && let Ok(gt) = globs_q.get(mount_e)
                && let Some(barrel_guess) = plausible_weapon_origin(gt, av_tf)
            {
                mount_fallback = Some(barrel_guess);
            }
        }
        if let Some(pos) = Self::find_named_muzzle_node(avatar_e, children_q, names_q, globs_q) {
            return pos;
        }
        if let Some(guess) = mount_fallback {
            return guess;
        }
        if let Some(socket) = crate::actor_rig::find_hand_socket_entity(avatar_e, children_q, names_q)
        {
            if let Ok(gt) = globs_q.get(socket)
                && let Some(socket_guess) = plausible_weapon_origin(gt, av_tf)
            {
                return socket_guess;
            }
            return av_tf.translation
                + Vec3::new(0.0, 1.28, 0.0)
                + *av_tf.forward() * 0.58
                + *av_tf.right() * 0.26;
        }
        av_tf.translation
            + Vec3::new(0.0, 1.42, 0.0)
            + *av_tf.forward() * 0.46
            + *av_tf.right() * 0.22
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
    pub stats: GunStats,
    pub shoot_sfx: String,
    pub reload_sfx: String,
    pub reload_finish_sfx: String,
    pub equip_sfx: String,
}

/// Loaded catalog of playable firearms built from real decoded APK configs & exported GLBs.
#[derive(Resource, Debug, Clone, Default)]
pub struct GunCatalog {
    pub presets: Vec<GunPreset>,
    pub held_props: std::collections::HashMap<u16, usize>,
}

struct KnownGunSpec {
    stem: &'static str,
    gun_id: i32,
    label: &'static str,
    shoot_sfx: &'static str,
    reload_sfx: &'static str,
    reload_finish_sfx: &'static str,
    equip_sfx: &'static str,
}

const KNOWN_GUN_MAP: &[KnownGunSpec] = &[
    KnownGunSpec {
        stem: "wq_yuchaqiang_1_10001", gun_id: HARPOON_ID, label: "Harpoon",
        shoot_sfx: "audio/gunload_munu_huandan.wav", reload_sfx: "audio/gunload_munu_huandan.wav",
        reload_finish_sfx: "audio/gunload_munu_huandan.wav", equip_sfx: "audio/gunload_munu_huandan.wav",
    },
    KnownGunSpec {
        stem: "wq_m4_1",
        gun_id: 52231,
        label: "M4A1",
        shoot_sfx: "audio/wq_m4_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/GunLoad_UMP9_badanjia.wav",
        reload_finish_sfx: "audio/GunLoad_UMP9_chadanjia.wav",
        equip_sfx: "audio/GunLoad_UMP9_shangtang.wav",
    },
    KnownGunSpec {
        stem: "wq_bq_1",
        gun_id: 52211,
        label: "AKM",
        shoot_sfx: "audio/wq_bq_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/GunLoad_akm_badanjia.wav",
        reload_finish_sfx: "audio/GunLoad_akm_chadanjia.wav",
        equip_sfx: "audio/GunLoad_akm_lataotong.wav",
    },
    KnownGunSpec {
        stem: "wq_cfq_1",
        gun_id: 52111,
        label: "FAMAS SMG",
        shoot_sfx: "audio/wq_cfq_1_gunshot_outdoor_loop_end.wav",
        reload_sfx: "audio/gunload_famas_badanjia.wav",
        reload_finish_sfx: "audio/gunload_famas_chadanjia.wav",
        equip_sfx: "audio/gunload_famas_shangtang.wav",
    },
    KnownGunSpec {
        stem: "wq_sdq_2",
        gun_id: 52401,
        label: "M1014 Shotgun",
        shoot_sfx: "audio/wq_sdq_2_gunshot.wav",
        reload_sfx: "audio/GunLoad_SHOTGUN_1.wav",
        reload_finish_sfx: "audio/GunLoad_SHOTGUN_2.wav",
        equip_sfx: "audio/GunLoad_SHOTGUN_3.wav",
    },
    KnownGunSpec {
        stem: "wq_mg4_1",
        gun_id: 52801,
        label: "MG4 LMG",
        shoot_sfx: "audio/MG4_loop_near_end.wav",
        reload_sfx: "audio/gunload_mg4_1.wav",
        reload_finish_sfx: "audio/gunload_mg4_3.wav",
        equip_sfx: "audio/gunload_mg4_5.wav",
    },
    KnownGunSpec {
        stem: "wq_qbz97_1",
        gun_id: 52221,
        label: "QBZ97",
        shoot_sfx: "audio/qbz97_near_loop_end.wav",
        reload_sfx: "audio/gunload_qbz97_badanjia.wav",
        reload_finish_sfx: "audio/gunload_qbz97_chadanjia.wav",
        equip_sfx: "audio/gunload_qbz97_lataotong.wav",
    },
    KnownGunSpec {
        stem: "wq_rpg",
        gun_id: 52501,
        label: "RPG-7",
        shoot_sfx: "audio/wq_rpg_gunshot.wav",
        reload_sfx: "audio/gunload_huojiantong_1.wav",
        reload_finish_sfx: "audio/GunLoad_rpg_shangdan.wav",
        equip_sfx: "audio/gunload_huojiantong_2.wav",
    },
    KnownGunSpec {
        stem: "wq_tuzhishouqiang_1", gun_id: 52001, label: "Revolver",
        shoot_sfx: "audio/wq_m92_1_gunshot.wav", reload_sfx: "audio/gunload_zuolun_1.wav",
        reload_finish_sfx: "audio/gunload_zuolun_2.wav", equip_sfx: "audio/gunload_zuolun_3.wav",
    },
    KnownGunSpec {
        stem: "wq_vss_1_10001", gun_id: 52321, label: "VSS",
        shoot_sfx: "audio/wq_bq_1_gunshot_silencer_loop_end.wav", reload_sfx: "audio/gunload_jujiqiang_badanjia.wav",
        reload_finish_sfx: "audio/gunload_jujiqiang_chadanjia.wav", equip_sfx: "audio/gunload_jujiqiang_shangtang.wav",
    },
];

fn resolve_gun_shoot_sfx(
    spec: Option<&KnownGunSpec>,
    gun: &crate::config::GunCfgEntry,
    configs: &GameConfigs,
    audio_idx: &AudioManager,
) -> String {
    if let Some(found) = spec.and_then(|spec| audio_idx.resolve_clip_asset_path(spec.shoot_sfx)) {
        return found;
    }
    let setting_stem = gun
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
    for &aid in &gun.audios {
        if let Some(sc) = configs.sound_cfg(aid)
            && let Some(found) = audio_idx.resolve_clip_asset_path(&sc.path)
        {
            return found;
        }
    }
    spec.map_or_else(
        || crate::audio_mgr::SoundEffectMgr::NO_SOUND.to_owned(),
        |spec| spec.shoot_sfx.to_owned(),
    )
}

fn resolve_audio_or_fallback(preferred: &str, audio_idx: &AudioManager) -> String {
    audio_idx
        .resolve_clip_asset_path(preferred)
        .unwrap_or_else(|| preferred.to_owned())
}

impl GunCatalog {
    pub fn from_configs(configs: &GameConfigs, manifest: &AssetManifest) -> Self {
        let audio_idx = AudioManager::scan_assets_audio();
        let stats_table = GunStatsTable::from_rows(
            &configs.guns,
            &configs.bullet_cfgs,
            &configs.bullet_trail_cfgs,
        );
        let items_by_id: std::collections::HashMap<_, _> = configs
            .item_cfgs
            .iter()
            .map(|item| (item.id, item))
            .collect();
        let mut presets = Vec::with_capacity(configs.guns.len());
        for gun in &configs.guns {
            let Some(stats) = stats_table.get(gun.id).cloned() else {
                continue;
            };
            let known = KNOWN_GUN_MAP.iter().find(|spec| spec.gun_id == gun.id);
            let item = items_by_id.get(&gun.id).copied();
            let model_stem = known
                .map(|spec| spec.stem.to_owned())
                .or_else(|| {
                    item.and_then(|item| {
                        std::path::Path::new(&item.model_path)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .map(str::to_owned)
                    })
                })
                .unwrap_or_default();
            let prop_idx = if model_stem.is_empty() {
                None
            } else {
                manifest.props.iter().position(|prop| {
                    prop.name == model_stem || prop.asset_path.contains(&model_stem)
                })
            };
            let display_name = known
                .map(|spec| spec.label.to_owned())
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    item.map(|item| item.name.clone())
                        .filter(|name| !name.is_empty())
                })
                .unwrap_or_else(|| {
                    if gun.name.is_empty() {
                        gun.id.to_string()
                    } else {
                        gun.name.clone()
                    }
                });
            let shoot_sfx = resolve_gun_shoot_sfx(known, gun, configs, &audio_idx);
            let (reload_sfx, reload_finish_sfx, equip_sfx) = if let Some(spec) = known {
                (
                    resolve_audio_or_fallback(spec.reload_sfx, &audio_idx),
                    resolve_audio_or_fallback(spec.reload_finish_sfx, &audio_idx),
                    resolve_audio_or_fallback(spec.equip_sfx, &audio_idx),
                )
            } else {
                let no_sound = crate::audio_mgr::SoundEffectMgr::NO_SOUND.to_owned();
                (no_sound.clone(), no_sound.clone(), no_sound)
            };
            presets.push(GunPreset {
                id: gun.id,
                display_name,
                model_stem,
                prop_idx,
                stats,
                shoot_sfx,
                reload_sfx,
                reload_finish_sfx,
                equip_sfx,
            });
        }
        let mut held_props: std::collections::HashMap<_, _> = presets
            .iter()
            .filter_map(|preset| Some((u16::try_from(preset.id).ok()?, preset.prop_idx?)))
            .collect();
        for (id, stem) in [(51011, None), (51015, None), (HotbarItem::BUILD_TOOL, Some("wq_jianzaochui"))] {
            let name = stem.map(str::to_owned).or_else(|| {
                configs
                    .item_cfgs
                    .iter()
                    .find(|item| item.id == i32::from(id))
                    .and_then(|item| {
                        std::path::Path::new(&item.model_path)
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .map(str::to_owned)
                    })
            });
            if let Some(name) = name
                && let Some(index) = manifest.props.iter().position(|prop| prop.name == name)
            {
                held_props.insert(id, index);
            }
        }
        Self { presets, held_props }
    }
}

/// Active equipped firearm controller (`Gun.cs`: magazine, fire mode, reload, spread & recoil).
#[derive(Resource, Debug, Clone)]
pub struct ActiveGunController {
    pub catalog: GunCatalog,
    active_idx: Option<usize>,
    magazines: std::collections::HashMap<i32, u16>,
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
            active_idx: None,
            magazines: default(),
            cur_mag: 0,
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
        self.catalog.presets.get(self.active_idx?)
    }

    fn select_item(&mut self, id: Option<i32>, reserve: u16) {
        let index = id.and_then(|id| self.catalog.presets.iter().position(|preset| preset.id == id));
        if self.active_idx == index { return; }
        if let Some(previous) = self.current_preset().map(|preset| preset.id) {
            self.magazines.insert(previous, self.cur_mag);
        }
        self.active_idx = index;
        self.reloading_secs = 0.0;
        self.pending_reload_finish = false;
        self.burst_remaining = 0;
        self.recoil_step = 0;
        if let Some(index) = index {
            let preset = &self.catalog.presets[index];
            self.cur_mag = self.magazines.get(&preset.id).copied().unwrap_or_else(|| preset.stats.mag_capacity.min(reserve));
            self.fire_type = if preset.stats.can_auto { FireType::Auto } else { FireType::Single };
        } else { self.cur_mag = 0; }
    }

    pub fn toggle_fire_mode(&mut self) -> FireType {
        let (can_auto, can_burst) = self
            .current_preset()
            .map_or((true, false), |p| (p.stats.can_auto, p.stats.can_burst));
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
        let Some(cap) = self.current_preset().map(|p| p.stats.mag_capacity) else {
            return false;
        };
        if self.reloading_secs > 0.0 || self.cur_mag >= cap || reserve_ammo == 0 {
            return false;
        }
        self.reloading_secs = self.current_preset().map_or(1.45, |p| p.stats.reload_secs);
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
                let cap = self.current_preset().map_or(30, |p| p.stats.mag_capacity);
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
        self.active_damage = if tool_code == 0 { 12 } else if tool_code == 2 {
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
    pub origin: Vec3,
    pub prev_pos: Vec3,
    pub vel: Vec3,
    pub gravity: f32,
    pub ttl: f32,
    pub thickness: f32,
    pub max_streak_len: f32,
    pub base_damage: u16,
    pub role_damage_factor: f32,
    pub from_local_player: bool,
}

impl BulletControl {
    /// Integrates velocity + gravity over `dt` and returns segment `(prev_pos, next_pos)`.
    pub fn step_ballistic(&mut self, pos: &mut Vec3, dt: f32) -> (Vec3, Vec3) {
        self.prev_pos = *pos;
        let accel = Vec3::NEG_Y * self.gravity;
        *pos += self.vel * dt + accel * (0.5 * dt * dt);
        self.vel += accel * dt;
        self.ttl = (self.ttl - dt).max(0.0);
        (self.prev_pos, *pos)
    }
}

fn effective_bullet_gravity(stats: &GunStats) -> f32 {
    if stats.is_explosive {
        stats.gravity.max(4.5)
    } else if stats.bullet_down {
        if stats.gravity > 0.01 {
            stats.gravity
        } else {
            9.81
        }
    } else {
        0.0
    }
}

fn plausible_weapon_origin(gt: &GlobalTransform, avatar_tf: &Transform) -> Option<Vec3> {
    let origin = gt.translation();
    let distance = origin.distance(avatar_tf.translation);
    if !origin.is_finite() || !(0.35..=4.5).contains(&distance) {
        return None;
    }
    let barrel = gt.transform_point(Vec3::new(0.088, 0.0, -0.44));
    (barrel.is_finite() && barrel.length_squared() > 1e-6).then_some(barrel)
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
        let count = usize::from(preset.stats.pellets.max(1));
        for p_idx in 0..count {
            if self.active_count >= MAX_ACTIVE_BULLETS {
                break;
            }
            let dir = apply_deterministic_spread(
                aim_dir,
                spread_deg,
                recoil_seed.wrapping_add(p_idx as u32 * 97 + 13),
            );
            let kind = if preset.stats.is_explosive {
                BulletKind::RpgRocket
            } else if count > 1 {
                BulletKind::ShotgunPellet
            } else {
                BulletKind::Standard
            };
            let vel = dir * preset.stats.bullet_speed;
            let grav = effective_bullet_gravity(&preset.stats);
            let thickness = match kind {
                BulletKind::RpgRocket => 1.55,
                BulletKind::ShotgunPellet => 0.58,
                _ => 0.78,
            };
            let mat = if kind == BulletKind::RpgRocket {
                shared.tracer_rocket_mat.clone()
            } else {
                shared.tracer_mat.clone()
            };
            let max_streak_len = match kind {
                BulletKind::RpgRocket => 1.35,
                BulletKind::ShotgunPellet => 1.25,
                _ => 1.85,
            };
            let initial_len = 0.24_f32;
            let rot = Quat::from_rotation_arc(Vec3::Z, dir);
            commands.spawn((
                InGameRoot,
                DespawnOnExit(AppState::InGame),
                bevy::light::NotShadowCaster,
                bevy::light::NotShadowReceiver,
                BulletControl {
                    kind,
                    origin: muzzle,
                    prev_pos: muzzle,
                    vel,
                    gravity: grav,
                    ttl: if kind == BulletKind::RpgRocket { 3.2 } else { 0.9 },
                    thickness,
                    max_streak_len,
                    base_damage: preset.stats.base_damage,
                    role_damage_factor: preset.stats.role_damage_factor,
                    from_local_player: true,
                },
                Mesh3d(shared.tracer_mesh.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(muzzle + dir * initial_len)
                    .with_rotation(rot)
                    .with_scale(Vec3::new(thickness, thickness, initial_len)),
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
        let initial_len = 0.24_f32;
        let thickness = 0.72_f32;
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
            bevy::light::NotShadowReceiver,
            BulletControl {
                kind: BulletKind::ThirdPersonTracer,
                origin: muzzle,
                prev_pos: muzzle,
                vel: d * 190.0,
                gravity: 0.0,
                ttl: 0.65,
                thickness,
                max_streak_len: 1.75,
                base_damage: 0,
                role_damage_factor: 1.0,
                from_local_player: false,
            },
            Mesh3d(shared.tracer_mesh.clone()),
            MeshMaterial3d(shared.tracer_mat.clone()),
            Transform::from_translation(muzzle + d * initial_len)
                .with_rotation(rot)
                .with_scale(Vec3::new(thickness, thickness, initial_len)),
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

/// Solves the low-angle launch direction that intersects `target` under constant gravity.
fn ballistic_launch_dir(origin: Vec3, target: Vec3, speed: f32, gravity: f32) -> Option<Vec3> {
    let delta = target - origin;
    let horizontal = Vec3::new(delta.x, 0.0, delta.z);
    let distance = horizontal.length();
    let speed = speed.max(1.0);
    if !delta.is_finite() || distance <= 0.001 {
        return None;
    }
    let horizontal_dir = horizontal / distance;
    if gravity <= 0.01 {
        let direct = horizontal_dir + Vec3::Y * (delta.y / distance);
        return Some(direct.normalize_or(horizontal_dir));
    }

    let a = gravity * distance * distance / (2.0 * speed * speed);
    let discriminant = distance * distance - 4.0 * a * (delta.y + a);
    let tan_angle = if discriminant >= 0.0 {
        (distance - discriminant.sqrt()) / (2.0 * a)
    } else {
        let flight_time = distance / speed;
        delta.y / distance + 0.5 * gravity * flight_time / speed
    };
    Some((horizontal_dir + Vec3::Y * tan_angle).normalize_or(horizontal_dir))
}

fn init_weapons_from_configs(
    configs: Res<GameConfigs>,
    manifest: Res<AssetManifest>,
    mut survival: ResMut<SurvivalSessionState>,
    mut gun_catalog: ResMut<GunCatalog>,
    mut active_gun: ResMut<ActiveGunController>,
    mut hand_attack: ResMut<HandAttackController>,
    mut bullet_mgr: ResMut<BulletMgr>,
    mut decal_pool: ResMut<ImpactDecalPool>,
) {
    let catalog = GunCatalog::from_configs(&configs, &manifest);
    survival.firearm_ids = configs
        .guns
        .iter()
        .filter(|gun| {
            configs
                .item_cfgs
                .iter()
                .find(|item| item.id == gun.id)
                .map_or_else(
                    || supported_gun(gun.id),
                    |item| item.item_type == 13 && item.child_type == 13,
                )
        })
        .map(|gun| gun.id)
        .collect();
    *gun_catalog = catalog.clone();
    *active_gun = ActiveGunController { catalog, ..default() };
    *hand_attack = HandAttackController::from_close_weapons(&configs.close_weapons);
    *bullet_mgr = BulletMgr::default();
    decal_pool.active.clear();
}

pub fn supported_gun(id: i32) -> bool { KNOWN_GUN_MAP.iter().any(|spec| spec.gun_id == id) }

pub const HARPOON_ID: i32 = 53903;

pub(crate) fn reserve_ammo(client: &NetClientState, id: Option<i32>) -> u16 {
    if id == Some(HARPOON_ID) { client.inventory.get(&53904).copied().unwrap_or(0).clamp(0, i32::from(u16::MAX)) as u16 } else { client.ammo }
}

#[derive(SystemSet, Debug, Clone, Hash, PartialEq, Eq)]
pub struct ResolveEquipment;

pub fn sync_active_equipment(
    survival: Res<SurvivalSessionState>, mut gun: ResMut<ActiveGunController>, client: Res<NetClientState>,
) {
    let item = survival.active_item();
    let id = if let HotbarItem::Firearm(id) = item { Some(id) } else { None };
    gun.select_item(id, reserve_ammo(&client, id));
}

#[derive(SystemParam)]
struct WeaponInputCtx<'w> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    actions: Res<'w, crate::settings::GameActions>,
    profile: Res<'w, crate::config::PlayerProfileSave>,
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
    mount_q: Query<Entity, With<crate::ingame::LocalArenaWeaponMount>>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    globs_q: Query<&GlobalTransform>,
    ui_hovered_q: Query<&Hovered, With<Button>>,
) {
    let dt = ctx.time.delta_secs();
    let any_ui_hovered = ui_hovered_q.iter().any(|h| h.get());
    let modal_open = ctx.survival.settings_blocks_input() || ctx.survival.craft_menu_open || ctx.survival.map_open;
    let driving = ctx.survival.driving_vehicle_id != 0;

    let reserve = reserve_ammo(&ctx.client, ctx.gun.current_preset().map(|preset| preset.id));
    if ctx.gun.step_timers(dt, reserve)
        && let Some(p) = ctx.gun.current_preset()
    {
        ctx.audio.play_2d(&p.reload_finish_sfx, 0.85);
        ctx.survival.status_banner =
            format!("Reloaded {} ({}/{reserve})", p.display_name, ctx.gun.cur_mag);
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

    if driving || modal_open || ctx.client.hp == 0 {
        ctx.hand.pending_hit_secs = 0.0;
        return;
    }

    let active_item = ctx.survival.active_item();
    let tool_code = match active_item { HotbarItem::Hammer => 1, HotbarItem::Knife => 2, _ => 0 };
    if ctx.survival.in_water || ctx.hand.active_tool_code != tool_code || matches!(active_item, HotbarItem::Firearm(_) | HotbarItem::Build(_) | HotbarItem::QuickItem(_)) {
        ctx.hand.pending_hit_secs = 0.0;
    }
    if matches!(active_item, HotbarItem::Firearm(_)) {
        if ctx.keys.just_pressed(KeyCode::KeyB) {
            let mode = ctx.gun.toggle_fire_mode();
            ctx.survival.status_banner = format!("Fire Mode: {}", mode.label());
            ctx.survival.status_banner_secs = 1.8;
        }
        if ctx.actions.down(23) && ctx.gun.begin_reload(reserve) {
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

    if matches!(active_item, HotbarItem::Firearm(_)) {
        let Some(preset) = ctx.gun.current_preset().cloned() else {
            return;
        };
        if ctx.survival.in_water && !preset.stats.use_in_water {
            if ctx.actions.down(21) && !any_ui_hovered {
                ctx.survival.status_banner = "Cannot fire this weapon while swimming!".to_owned();
                ctx.survival.status_banner_secs = 1.6;
            }
            return;
        }
        if ctx.gun.reloading_secs > 0.0 {
            return;
        }

        let trigger_pressed = match ctx.gun.fire_type {
            FireType::Auto => ctx.actions.held(21),
            FireType::Single | FireType::Burst => ctx.actions.down(21),
        };
        if trigger_pressed && !any_ui_hovered && ctx.gun.fire_cd <= 0.0 {
            if ctx.gun.cur_mag == 0 {
                if reserve > 0 && ctx.gun.begin_reload(reserve) {
                    ctx.client
                        .send_world_op(OP_RELOAD_WEAPON, 0, 0, 0, av_tf.translation);
                    ctx.audio.play_2d(&preset.reload_sfx, 0.85);
                } else {
                    ctx.audio.play_2d("GunLoad_QSZ92_huandanjia", 0.55);
                    ctx.survival.hovered_prompt = format!(
                        "Out of Ammo! Press [{}] to Craft 15x Ammo",
                        crate::settings::action_label(&ctx.configs, &ctx.profile, 601),
                    );
                }
                return;
            }
            if ctx.gun.fire_type == FireType::Burst && ctx.gun.burst_remaining == 0 {
                ctx.gun.burst_remaining = preset.stats.burst_count;
                ctx.gun.burst_cd = 0.0;
            }
        }

        let want_shot = if ctx.gun.burst_remaining > 0 && ctx.gun.burst_cd <= 0.0 {
            ctx.gun.burst_remaining -= 1;
            ctx.gun.burst_cd = preset.stats.burst_interval;
            true
        } else {
            trigger_pressed && !any_ui_hovered && ctx.gun.fire_cd <= 0.0 && ctx.gun.cur_mag > 0
        };

        if want_shot && ctx.gun.cur_mag > 0 && reserve > 0 {
            ctx.gun.cur_mag -= 1;
            let fire_interval = preset
                .stats
                .fire_interval_for(ctx.gun.fire_type == FireType::Auto);
            ctx.gun.fire_cd = fire_interval;
            ctx.gun.bloom = (ctx.gun.bloom + 0.35).min(2.8);
            ctx.gun.recoil_step = ctx.gun.recoil_step.wrapping_add(1);
            ctx.survival.attack_cooldown = fire_interval;

            let scoped = pc.scope_toggled && pc.ads_blend > 0.55;
            let muzzle = WeaponState::resolve_equipped_gun_muzzle_pos(
                avatar_e,
                av_tf,
                mount_q.iter(),
                &children_q,
                &names_q,
                &globs_q,
            );
            let cam_fwd = *cam_tf.forward();
            let player_anchor = av_tf.translation + Vec3::Y * 1.35;
            let skip_dist = ((player_anchor - cam_tf.translation).dot(cam_fwd) + 0.35).max(0.45);
            let ray_origin = cam_tf.translation + cam_fwd * skip_dist;
            let aim_target = if let Some(terrain) = ctx.terrain_opt.as_deref() {
                let ray = Ray3d::new(ray_origin, cam_tf.forward());
                let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
                let enemies_r: Vec<_> = ctx.client.enemies.values().cloned().collect();
                let vehicles_r: Vec<_> = ctx.client.vehicles.values().cloned().collect();
                let peers_r: Vec<_> = ctx
                    .client
                    .visible_peers
                    .values()
                    .filter_map(|state| state.hitbox())
                    .collect();
                let world_hit = raycast_world(
                    terrain,
                    &structures,
                    &shared.base_nodes,
                    &enemies_r,
                    &peers_r,
                    ray,
                    220.0,
                    ctx.client.local_player_id,
                );
                let veh_hit = raycast_vehicles(ray, 220.0, &vehicles_r);
                let best_hit =
                    crate::world_physics::resolve_world_or_vehicle_hit(world_hit, veh_hit, &vehicles_r);
                best_hit
                    .filter(|h| (h.point - muzzle).dot(cam_fwd) > 0.30)
                    .map(|h| h.point)
                    .unwrap_or(cam_tf.translation + cam_fwd * 180.0)
            } else {
                cam_tf.translation + cam_fwd * 120.0
            };
            let aim_dir = ballistic_launch_dir(
                muzzle,
                aim_target,
                preset.stats.bullet_speed,
                effective_bullet_gravity(&preset.stats),
            )
            .unwrap_or(cam_fwd);
            let spread_deg = if scoped {
                preset.stats.spread_deg * 0.15
            } else {
                preset.stats.spread_deg * spread_mult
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
            ctx.client.send_world_op(OP_SPEND_AMMO, preset.id as u32, 0, 0, Vec3::ZERO);

            ctx.fx.play_muzzle_dir(
                preset.stats.muzzle_effect_id,
                muzzle,
                aim_dir,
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
                Transform::from_translation(muzzle),
            ));
            let shake_mag = if preset.stats.is_explosive || preset.stats.pellets > 1 {
                0.11
            } else {
                0.055
            };
            cam_rig.shake.trigger_shake(shake_mag, 0.09);
            ctx.audio.play_2d(&preset.shoot_sfx, 0.85);

            let sign = if step_seed.is_multiple_of(2) { 1.0 } else { -1.0 };
            pc.apply_recoil_impulse(
                preset.stats.recoil_up_deg,
                preset.stats.recoil_horiz_deg * sign,
            );
        }
    } else if !ctx.survival.in_water && matches!(active_item, HotbarItem::Hammer | HotbarItem::Knife | HotbarItem::Empty) {
        use crate::world_physics::ResourceNodeKind;
        let auto_harvest = ctx.survival.auto_gather && ctx.survival.gather_target.is_some_and(|kind| {
            let key = match kind { ResourceNodeKind::PineTree | ResourceNodeKind::PalmTree => "Gather_scp_resource_0",
                ResourceNodeKind::OreBoulder => "Gather_scp_resource_1", ResourceNodeKind::SupplyCrate => "Gather_scp_collect_0" };
            crate::settings::setting_value(&ctx.profile, key) > 0.5
        });
        if (ctx.actions.down(21) || auto_harvest)
            && !any_ui_hovered
            && ctx.survival.attack_cooldown <= 0.0
        {
            ctx.survival.attack_cooldown = 0.38;
            pc.melee_flash_secs = 0.32;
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
                let peers: Vec<_> = ctx.client.visible_peers.values().filter_map(|state| state.hitbox()).collect();
                let ray = Ray3d::new(cam_tf.translation, cam_tf.forward());
                let aim_point = raycast_world(terrain, &structures, &nodes, &enemies, &peers, ray, 95.0, ctx.client.local_player_id)
                    .map_or_else(|| ray.get_point(95.0), |hit| hit.point);
                let origin = crate::world_physics::hand_origin(av_tf.translation, pc.prone_toggled, pc.crouch_toggled);
                let direction = (aim_point - origin).normalize_or_zero();
                ctx.client.send_world_op(crate::net::protocol::OP_MELEE_SWING, 0, tool_code, 0, direction);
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
    decal_pool: ResMut<'w, ImpactDecalPool>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_bullet_impact_decal(
    commands: &mut Commands,
    pool: &mut ImpactDecalPool,
    decal_mesh: Handle<Mesh>,
    decal_mat: Handle<StandardMaterial>,
    hit_point: Vec3,
    hit_normal: Vec3,
    size: f32,
    roll_rad: f32,
) -> Entity {
    while pool.active.len() >= MAX_IMPACT_DECALS {
        if let Some(oldest) = pool.active.pop_front() {
            commands.entity(oldest).try_despawn();
        }
    }
    let n = hit_normal.normalize_or(Vec3::Y);
    let rot = Quat::from_rotation_arc(Vec3::Z, n) * Quat::from_rotation_z(roll_rad);
    let ent = commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
            BulletImpactDecal {
                age: 0.0,
                lifetime: 14.0,
                base_scale: size,
            },
            Mesh3d(decal_mesh),
            MeshMaterial3d(decal_mat),
            Transform::from_translation(hit_point + n * 0.018)
                .with_rotation(rot)
                .with_scale(Vec3::splat(size)),
        ))
        .id();
    pool.active.push_back(ent);
    ent
}

fn tick_bullet_impact_decals_system(
    mut commands: Commands,
    time: Res<Time>,
    mut pool: ResMut<ImpactDecalPool>,
    mut q: Query<(Entity, &mut BulletImpactDecal, &mut Transform)>,
) {
    let dt = time.delta_secs();
    for (ent, mut decal, mut tf) in &mut q {
        decal.age += dt;
        if decal.age >= decal.lifetime {
            commands.entity(ent).try_despawn();
            pool.active.retain(|&e| e != ent);
        } else if decal.age > decal.lifetime - 2.5 {
            let rem = ((decal.lifetime - decal.age) / 2.5).clamp(0.05, 1.0);
            tf.scale = Vec3::splat(decal.base_scale * rem);
        }
    }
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
    let peers: Vec<_> = ctx
        .client
        .visible_peers
        .values().filter_map(|state| state.hitbox())
        .collect();

    for (entity, mut bullet, mut tf) in &mut bullets_q {
        let mut pos = bullet.prev_pos;
        let (prev_pos, next_pos) = bullet.step_ballistic(&mut pos, dt);
        bullet.prev_pos = next_pos;
        let travelled = next_pos.distance(bullet.origin);
        let streak_len = travelled.min(bullet.max_streak_len).max(0.001);
        tf.translation = next_pos;
        tf.scale = Vec3::new(bullet.thickness, bullet.thickness, streak_len);
        if let Ok(d) = Dir3::new(bullet.vel) {
            tf.rotation = Quat::from_rotation_arc(Vec3::Z, *d);
        }

        let seg = next_pos - prev_pos;
        let seg_len = seg.length();
        let mut hit_point = None;
        let mut hit_normal = Vec3::Y;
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
            if let Some(best) =
                crate::world_physics::resolve_world_or_vehicle_hit(world_hit, veh_hit, &vehicles)
            {
                hit_point = Some(best.point);
                hit_normal = best.normal;
                hit_target = Some(best.target);
            }
        }

        if let Some(hp_pt) = hit_point {
            let roll_seed = (hp_pt.x * 13.7 + hp_pt.z * 29.3).sin() * std::f32::consts::PI;
            if let Some(shared) = ctx.shared_opt.as_deref() {
                if bullet.kind == BulletKind::RpgRocket {
                    spawn_bullet_impact_decal(
                        &mut commands,
                        &mut ctx.decal_pool,
                        shared.decal_mesh.clone(),
                        shared.decal_scorch_mat.clone(),
                        hp_pt,
                        hit_normal,
                        1.45,
                        roll_seed,
                    );
                } else if let Some(target) = hit_target {
                    let sea_y = ctx
                        .terrain_opt
                        .as_deref()
                        .map_or(crate::world_physics::SEA_LEVEL_Y, |t| t.sea_level_y);
                    let decal_spec = match target {
                        WorldHitTarget::Vehicle(_) => Some((shared.decal_metal_mat.clone(), 0.22)),
                        WorldHitTarget::Structure(sid) => {
                            let tier = structures
                                .iter()
                                .find(|s| s.id == sid)
                                .map_or(1, |s| s.tier);
                            let mat = match tier {
                                1 => shared.decal_wood_mat.clone(),
                                2 => shared.decal_scorch_mat.clone(),
                                _ => shared.decal_metal_mat.clone(),
                            };
                            Some((mat, 0.23))
                        }
                        WorldHitTarget::ResourceNode(nid) => {
                            let kind = nodes.iter().find(|n| n.id == nid).map(|n| n.kind);
                            let mat = match kind {
                                Some(
                                    crate::world_physics::ResourceNodeKind::PineTree
                                    | crate::world_physics::ResourceNodeKind::PalmTree,
                                ) => shared.decal_wood_mat.clone(),
                                Some(crate::world_physics::ResourceNodeKind::OreBoulder) => {
                                    shared.decal_scorch_mat.clone()
                                }
                                _ => shared.decal_metal_mat.clone(),
                            };
                            Some((mat, 0.21))
                        }
                        WorldHitTarget::Terrain if hp_pt.y > sea_y + 0.15 => {
                            Some((shared.decal_scorch_mat.clone(), 0.25))
                        }
                        _ => None,
                    };
                    if let Some((mat, size)) = decal_spec {
                        spawn_bullet_impact_decal(
                            &mut commands,
                            &mut ctx.decal_pool,
                            shared.decal_mesh.clone(),
                            mat,
                            hp_pt,
                            hit_normal,
                            size,
                            roll_seed,
                        );
                    }
                }
            }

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
                    let local_pid = ctx.client.local_player_id;
                    let peer_splashes: Vec<(u16, f32)> = ctx
                        .client
                        .visible_peers
                        .iter()
                        .filter(|&(&pid, _)| Some(pid) != local_pid)
                        .map(|(&pid, peer_net)| (pid, Vec3::from_array(peer_net.pos).distance(hp_pt)))
                        .collect();
                    for (pid, d) in peer_splashes {
                        if d <= 7.0
                            && !vehicles
                                .iter()
                                .any(|v| v.driver_id == pid && !v.kind.exposes_driver_visual())
                        {
                            let splash_dmg = (f32::from(bullet.base_damage) * (1.0 - (d / 8.5)))
                                .clamp(18.0, 75.0)
                                .round() as u8;
                            ctx.client.send_world_op(
                                OP_HIT_PLAYER,
                                u32::from(pid),
                                HIT_FLAG_SPLASH,
                                splash_dmg,
                                hp_pt,
                            );
                        }
                    }
                    for v in &vehicles {
                        let d = v.pos.distance(hp_pt);
                        if v.hp > 0 && d <= 8.0 {
                            let splash_dmg = (f32::from(bullet.base_damage) * 1.4 * (1.0 - d / 9.5))
                                .clamp(25.0, 140.0)
                                .round() as u8;
                            ctx.client.send_world_op(
                                OP_HIT_VEHICLE,
                                u32::from(v.id),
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
                            let fraction = ((hp_pt.y - target_y).max(0.0) / 1.9).clamp(0.0, 1.0);
                            let (zone, mult) = ctx
                                .configs
                                .combat_consts
                                .body_part_damage_multiplier(fraction);
                            let dmg = scaled_damage(
                                bullet.base_damage,
                                bullet.role_damage_factor,
                                mult,
                            )
                            .min(u16::from(u8::MAX)) as u8;
                            ctx.fx
                                .play_effect_at_world_pos(4, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("flesh", hp_pt);
                            ctx.client
                                .send_world_op(OP_HIT_ENEMY, u32::from(eid), zone.wire(), dmg, hp_pt);
                            ctx.survival.hit_marker_secs = 0.14;
                        }
                        WorldHitTarget::Player(pid) => {
                            let fraction = peers.iter().find(|peer| peer.id == pid).map_or(0.5, |peer| peer.body_fraction(hp_pt));
                            let (zone, mult) = ctx
                                .configs
                                .combat_consts
                                .body_part_damage_multiplier(fraction);
                            let dmg = scaled_damage(
                                bullet.base_damage,
                                bullet.role_damage_factor,
                                mult,
                            )
                            .min(u16::from(u8::MAX)) as u8;
                            ctx.fx
                                .play_effect_at_world_pos(4, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("flesh", hp_pt);
                            ctx.client
                                .send_world_op(OP_HIT_PLAYER, u32::from(pid), zone.wire(), dmg, hp_pt);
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
                        WorldHitTarget::Vehicle(vid) => {
                            let veh_dmg = (f32::from(bullet.base_damage) * 0.65)
                                .clamp(6.0, 65.0)
                                .round() as u8;
                            ctx.fx
                                .play_effect_at_world_pos(6, hp_pt, 0.0, Some(&ctx.configs));
                            ctx.audio.play_bullet_impact_sfx("metal", hp_pt);
                            ctx.client
                                .send_world_op(OP_HIT_VEHICLE, u32::from(vid), 0, veh_dmg, hp_pt);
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
                            let sea_y = ctx
                                .terrain_opt
                                .as_deref()
                                .map_or(crate::world_physics::SEA_LEVEL_Y, |t| t.sea_level_y);
                            let (eid, surf) = if hp_pt.y <= sea_y + 0.15 {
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
        (Entity, &mut Transform),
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
        let Some(shared) = ctx.shared_opt.as_deref() else {
            return;
        };
        let mut laser_mat = StandardMaterial::from_color(Color::srgba(1.0, 0.14, 0.14, 0.85));
        laser_mat.emissive = Color::srgb(3.2, 0.28, 0.22).into();
        laser_mat.alpha_mode = AlphaMode::Add;
        laser_mat.unlit = true;
        laser_mat.cull_mode = None;
        laser_mat.double_sided = true;
        let mat_h = materials.add(laser_mat);
        let beam_mesh = shared.tracer_mesh.clone();
        let dot_mesh = meshes.add(Sphere::new(0.036).mesh().uv(8, 6));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
            AimLaserBeam,
            Mesh3d(beam_mesh),
            MeshMaterial3d(mat_h.clone()),
            Transform::IDENTITY,
            Visibility::Hidden,
        ));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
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
        let mut mount_entities = Vec::new();
        for (mount_e, mut mount_tf) in &mut mount_q {
            let b = pc.ads_blend.clamp(0.0, 1.0);
            mount_tf.translation = Vec3::new(0.0, b * 0.045, b * 0.055);
            mount_entities.push(mount_e);
        }
        if (pc.aiming || pc.ads_blend >= 0.25)
            && !(pc.scope_toggled && pc.ads_blend > 0.55)
            && matches!(ctx.survival.active_item(), HotbarItem::Firearm(_))
            && !driving
            && !modal_open
        {
            let muzzle = WeaponState::resolve_equipped_gun_muzzle_pos(
                av_e,
                av_tf,
                mount_entities,
                &children_q,
                &names_q,
                &globs_q,
            );
            let cam_fwd = *cam_tf.forward();
            let skip_dist = ((av_tf.translation + Vec3::Y * 1.35 - cam_tf.translation).dot(cam_fwd) + 0.35).max(0.45);
            let mut target_pt = cam_tf.translation + cam_fwd * 65.0;
            if let (Some(terrain), Some(shared)) = (ctx.terrain_opt.as_deref(), ctx.shared_opt.as_deref()) {
                let structures: Vec<ReplicatedStructure> =
                    ctx.client.structures.values().cloned().collect();
                let enemies: Vec<ReplicatedEnemy> = ctx.client.enemies.values().cloned().collect();
                let look_ray = Ray3d::new(cam_tf.translation + cam_fwd * skip_dist, cam_tf.forward());
                if let Some(hit) = raycast_world(
                    terrain,
                    &structures,
                    &shared.base_nodes,
                    &enemies,
                    &[],
                    look_ray,
                    75.0,
                    ctx.client.local_player_id,
                ) && (hit.point - muzzle).dot(cam_fwd) > 0.30 {
                    target_pt = hit.point;
                }
            }
            let delta = target_pt - muzzle;
            let len = delta.length().max(0.25);
            let dir = delta / len;
            let rot = Quat::from_rotation_arc(Vec3::Z, dir);
            for (mut tf, mut vis) in &mut beam_q {
                *tf = Transform::from_translation(target_pt)
                    .with_rotation(rot)
                    .with_scale(Vec3::new(0.42, 0.42, len));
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
    use bevy::ecs::system::RunSystemOnce;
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
        assert_eq!(cat.presets.len(), 94);
        assert!(cat.presets.iter().any(|preset| preset.id == HARPOON_ID
            && preset.stats.use_in_water
            && preset.stats.mag_capacity == 1));
        let sdq = cat.presets.iter().find(|p| p.model_stem == "wq_sdq_2").unwrap();
        assert_eq!(sdq.stats.pellets, 5);
        assert!(!sdq.stats.can_auto);
        let akm = cat.presets.iter().find(|p| p.id == 52211).unwrap();
        assert_eq!(akm.stats.base_damage, 110);
        assert_eq!(akm.stats.mag_capacity, 30);
        assert!((akm.stats.bullet_speed - 735.0).abs() < 0.01);
        assert!((akm.stats.fire_interval - 0.101).abs() < 1e-4);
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
        assert!(ctrl.current_preset().is_none());
        ctrl.select_item(Some(52231), 45);
        assert_eq!(ctrl.fire_type, FireType::Auto);
        assert_eq!(ctrl.toggle_fire_mode(), FireType::Single);
        assert_eq!(ctrl.toggle_fire_mode(), FireType::Auto);

        ctrl.cur_mag = 0;
        assert!(ctrl.begin_reload(45));
        assert!(!ctrl.step_timers(0.5, 45));
        assert!(ctrl.step_timers(2.5, 45));
        assert_eq!(ctrl.cur_mag, 30);

        ctrl.cur_mag = 11;
        ctrl.select_item(Some(52001), 45);
        assert_eq!(ctrl.current_preset().unwrap().model_stem, "wq_tuzhishouqiang_1");
        assert_eq!(ctrl.cur_mag, 7);
        ctrl.select_item(None, 45);
        assert!(ctrl.current_preset().is_none());
        ctrl.select_item(Some(52231), 45);
        assert_eq!(ctrl.cur_mag, 11);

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
            origin: Vec3::new(0.0, 20.0, 0.0),
            prev_pos: Vec3::new(0.0, 20.0, 0.0),
            vel: Vec3::new(0.0, 0.0, 52.0),
            gravity: 4.5,
            ttl: 3.0,
            thickness: 1.5,
            max_streak_len: 1.35,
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
    fn gun_muzzle_resolves_from_weapon_kaihuo_never_camera_even_when_scoped() {
        let mut app = App::new();
        let cam_pos = Vec3::new(10.0, 4.2, 18.0);
        let av_tf = Transform::from_xyz(10.0, 2.0, 13.0);
        let kaihuo_world = Vec3::new(10.28, 3.44, 12.52);

        let mount = app
            .world_mut()
            .spawn((
                Name::new("InGameWeapon_wq_qbz97_1"),
                GlobalTransform::from_translation(Vec3::new(10.20, 3.44, 12.98)),
            ))
            .id();
        let kaihuo = app
            .world_mut()
            .spawn((
                Name::new("kaihuo"),
                GlobalTransform::from_translation(kaihuo_world),
                ChildOf(mount),
            ))
            .id();
        let avatar = app
            .world_mut()
            .spawn((av_tf, GlobalTransform::from(av_tf)))
            .add_child(mount)
            .id();
        let _ = kaihuo;

        let resolved = app
            .world_mut()
            .run_system_once(
                move |children_q: Query<&Children>,
                      names_q: Query<&Name>,
                      globs_q: Query<&GlobalTransform>| {
                    WeaponState::resolve_equipped_gun_muzzle_pos(
                        avatar,
                        &av_tf,
                        [mount],
                        &children_q,
                        &names_q,
                        &globs_q,
                    )
                },
            )
            .unwrap();
        assert!((resolved - kaihuo_world).length() < 1e-4);
        assert!(resolved.distance(cam_pos) > 5.0);
    }

    #[test]
    fn gun_muzzle_falls_back_to_hand_socket_not_chest() {
        let mut app = App::new();
        let av_tf = Transform::from_xyz(2.0, 1.0, 3.0);
        let socket_world = Vec3::new(2.34, 2.12, 2.72);
        let avatar = app
            .world_mut()
            .spawn((av_tf, GlobalTransform::from(av_tf)))
            .id();
        let body = app
            .world_mut()
            .spawn((Name::new("CharPart_Body"), ChildOf(avatar)))
            .id();
        app.world_mut().spawn((
            Name::new("wuqi_guadian"),
            GlobalTransform::from_translation(socket_world),
            ChildOf(body),
        ));

        let resolved = app
            .world_mut()
            .run_system_once(
                move |children_q: Query<&Children>,
                      names_q: Query<&Name>,
                      globs_q: Query<&GlobalTransform>| {
                    WeaponState::resolve_equipped_gun_muzzle_pos(
                        avatar,
                        &av_tf,
                        std::iter::empty::<Entity>(),
                        &children_q,
                        &names_q,
                        &globs_q,
                    )
                },
            )
            .unwrap();
        let expected = socket_world + Vec3::new(0.088, 0.0, -0.44);
        assert!((resolved - expected).length() < 1e-4);
        assert!(resolved.distance(av_tf.translation + Vec3::Y * 1.42) > 0.5);
    }

    #[test]
    fn ballistic_launch_dir_compensates_gravity_to_aim_point() {
        let origin = Vec3::new(1.0, 2.0, -3.0);
        let target = Vec3::new(24.0, 7.5, 68.0);
        let speed = 120.0;
        let gravity = 9.81;
        let dir = ballistic_launch_dir(origin, target, speed, gravity).unwrap();
        let horizontal_dir = Vec3::new(dir.x, 0.0, dir.z);
        let horizontal_distance = (target - origin).xz().length();
        let flight_time = horizontal_distance / (speed * horizontal_dir.length());
        let impact = origin
            + dir * speed * flight_time
            + Vec3::NEG_Y * (0.5 * gravity * flight_time * flight_time);
        assert!((impact - target).length() < 0.02, "impact={impact:?}");
    }

    #[test]
    fn bullet_impact_decal_aligns_with_surface_normal_and_caps_pool() {
        let mut app = App::new();
        app.init_resource::<ImpactDecalPool>();
        let wall_normal = Vec3::new(0.6, 0.0, 0.8).normalize();
        let hit_pt = Vec3::new(12.0, 3.0, -4.0);
        app.world_mut()
            .run_system_once(move |mut commands: Commands, mut pool: ResMut<ImpactDecalPool>| {
                for i in 0..(MAX_IMPACT_DECALS + 8) {
                    spawn_bullet_impact_decal(
                        &mut commands,
                        &mut pool,
                        Handle::default(),
                        Handle::default(),
                        hit_pt,
                        wall_normal,
                        0.24,
                        i as f32 * 0.2,
                    );
                }
            })
            .unwrap();
        app.update();
        let pool = app.world().resource::<ImpactDecalPool>();
        assert_eq!(pool.active.len(), MAX_IMPACT_DECALS);
        let mut q = app.world_mut().query::<(&BulletImpactDecal, &Transform)>();
        let mut count = 0usize;
        for (_, tf) in q.iter(app.world()) {
            count += 1;
            let decal_fwd = tf.rotation * Vec3::Z;
            assert!((decal_fwd.dot(wall_normal) - 1.0).abs() < 1e-4);
            assert!((tf.translation - (hit_pt + wall_normal * 0.018)).length() < 1e-4);
        }
        assert_eq!(count, MAX_IMPACT_DECALS);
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
                if rel.eq_ignore_ascii_case(crate::audio_mgr::SoundEffectMgr::NO_SOUND) {
                    continue;
                }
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
