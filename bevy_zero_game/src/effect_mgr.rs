//! Native `EffectMgr` and `EffectInfo` VFX lifecycle & pooling manager backed by
//! `cfg.EffectCfg.json`, real extracted APK VFX textures (`assets/effects/*.png`),
//! `VfxAdditiveMaterial` / `VfxAlphaBlendMaterial` WESL shaders, and BattleServer events.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::config::GameConfigs;
use crate::game_shaders::{VfxAdditiveMaterial, VfxAlphaBlendMaterial, VfxParticleUniforms};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};

/// Visual archetype inferred from `cfg.EffectCfg.json` asset paths (`effect/*.ab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectVisualKind {
    MuzzleFlash,
    BloodHit,
    SparkImpact,
    DirtImpact,
    WaterSplash,
    BuildDust,
    WoodBreak,
    StoneBreak,
    MetalBreak,
    Explosion,
    HarvestPuff,
    HealGlow,
    LevelUp,
    Generic,
}

impl EffectVisualKind {
    /// Classifies an authentic `cfg.EffectCfg.json` path (e.g. `"effect/qiangkou_1.ab"`).
    pub fn from_cfg_path(path: &str) -> Self {
        let low = path.to_ascii_lowercase();
        if low.contains("qiangkou") || low.contains("qk_") || low.contains("muzzle") {
            Self::MuzzleFlash
        } else if low.contains("jianxue") || low.contains("xie") || low.contains("blood") {
            Self::BloodHit
        } else if low.contains("huoxing") || low.contains("spark") {
            Self::SparkImpact
        } else if low.contains("nichen") || low.contains("dust") {
            Self::DirtImpact
        } else if low.contains("shui") || low.contains("water") || low.contains("splash") {
            Self::WaterSplash
        } else if low.contains("baozha")
            || low.contains("boom")
            || low.contains("shouliudan")
            || low.contains("rpg")
            || low.contains("explode")
        {
            Self::Explosion
        } else if low.contains("mutou") || low.contains("suimu") || low.contains("mucai") || low.contains("wood") {
            Self::WoodBreak
        } else if low.contains("shitou") || low.contains("suishi") || low.contains("stone") || low.contains("rock") {
            Self::StoneBreak
        } else if low.contains("tie") || low.contains("gang") || low.contains("metal") {
            Self::MetalBreak
        } else if low.contains("jianzao") || low.contains("build") || low.contains("fangzhi") {
            Self::BuildDust
        } else if low.contains("caiji") || low.contains("shu") || low.contains("tree") {
            Self::HarvestPuff
        } else if low.contains("huixue") || low.contains("heal") {
            Self::HealGlow
        } else if low.contains("shengji") || low.contains("levelup") || low.contains("uplevel") {
            Self::LevelUp
        } else {
            Self::Generic
        }
    }

    pub fn default_lifetime(self) -> f32 {
        match self {
            Self::MuzzleFlash => 0.16,
            Self::BloodHit | Self::SparkImpact | Self::DirtImpact => 0.42,
            Self::WaterSplash | Self::HarvestPuff => 0.55,
            Self::BuildDust | Self::WoodBreak | Self::StoneBreak | Self::MetalBreak => 0.72,
            Self::Explosion => 1.15,
            Self::HealGlow | Self::LevelUp => 1.10,
            Self::Generic => 0.55,
        }
    }

    pub fn base_scale(self) -> f32 {
        match self {
            Self::MuzzleFlash => 0.42,
            Self::BloodHit => 0.36,
            Self::SparkImpact | Self::DirtImpact => 0.30,
            Self::WaterSplash => 0.55,
            Self::BuildDust => 1.15,
            Self::WoodBreak | Self::StoneBreak | Self::MetalBreak => 0.78,
            Self::Explosion => 2.8,
            Self::HarvestPuff => 0.65,
            Self::HealGlow | Self::LevelUp => 1.05,
            Self::Generic => 0.48,
        }
    }

    /// Texture asset path in `assets/effects/` for this visual kind.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn primary_texture_path(self) -> &'static str {
        match self {
            Self::MuzzleFlash => "effects/muzzleflashes-2.png",
            Self::BloodHit => "effects/T_Blood_03.png",
            Self::SparkImpact => "effects/txSparkBunch.png",
            Self::DirtImpact => "effects/yanchen_003.png",
            Self::WaterSplash => "effects/txImpactWaterSplash.png",
            Self::BuildDust => "effects/could.png",
            Self::WoodBreak => "effects/posunmucai_01_d.png",
            Self::StoneBreak => "effects/posun_shitou_01.png",
            Self::MetalBreak => "effects/posun_tie_01.png",
            Self::Explosion => "effects/big_fire6x6_alternate.png",
            Self::HarvestPuff => "effects/wuti_00017.png",
            Self::HealGlow => "effects/1BattlePanel_buff_xue_jia.png",
            Self::LevelUp => "effects/cubeglow_t.png",
            Self::Generic => "effects/Default-Particle.png",
        }
    }
}

/// Attached runtime descriptor matching APK `EffectInfo`.
#[derive(Component, Debug, Clone)]
pub struct EffectInfo {
    pub effect_id: i32,
    pub path: String,
    pub lifetime: f32,
    pub play_time: f32,
    pub is_rotate: bool,
    pub follow_target: Option<Entity>,
    pub local_offset: Vec3,
    pub base_scale: f32,
    pub active: bool,
    pub visual_kind: EffectVisualKind,
}

#[derive(Debug, Clone)]
pub struct PendingEffectSpawn {
    pub effect_id: i32,
    pub path: String,
    pub pos: Vec3,
    pub yaw: f32,
    pub forward: Option<Vec3>,
    pub is_rotate: bool,
    pub follow_target: Option<Entity>,
    pub local_offset: Vec3,
    pub lifetime: f32,
    pub visual_kind: EffectVisualKind,
}

/// Animated textured camera-facing quad particle driven by `vfx_particle_add/blend.wesl`.
#[derive(Component)]
pub struct VfxBillboardParticle {
    pub vel: Vec3,
    pub gravity: f32,
    pub drag: f32,
    pub spin_rad: f32,
    pub roll: f32,
    pub age: f32,
    pub lifetime: f32,
    pub start_scale: Vec2,
    pub end_scale: Vec2,
    pub cols: u8,
    pub rows: u8,
    pub total_frames: u8,
    pub base_color: Vec4,
    pub emissive_boost: f32,
    pub radial_mask: bool,
    pub add_mat: Option<Handle<VfxAdditiveMaterial>>,
    pub blend_mat: Option<Handle<VfxAlphaBlendMaterial>>,
    pub orient_forward: Option<Vec3>,
}

#[derive(Clone)]
struct EffectAssetBank {
    quad_mesh: Handle<Mesh>,
    tex_muzzle: Handle<Image>,
    tex_flame: Handle<Image>,
    tex_smoke_light: Handle<Image>,
    tex_smoke_flip: Handle<Image>,
    tex_blood: Handle<Image>,
    tex_spark_bunch: Handle<Image>,
    tex_spark_line: Handle<Image>,
    tex_gun_sparks: Handle<Image>,
    tex_dust: Handle<Image>,
    tex_pebbles: Handle<Image>,
    tex_water: Handle<Image>,
    tex_cloud: Handle<Image>,
    tex_fire_flip: Handle<Image>,
    tex_explosion_flash: Handle<Image>,
    tex_fireline: Handle<Image>,
    tex_harvest: Handle<Image>,
    tex_heal_cross: Handle<Image>,
    tex_glow: Handle<Image>,
    tex_default: Handle<Image>,
}

/// Authoritative VFX pool manager matching APK `EffectMgr` (`CACHE_SIZE = 20` per prefab path).
#[derive(Resource, Default)]
pub struct EffectMgr {
    pub pending: Vec<PendingEffectSpawn>,
    pub pool: HashMap<String, Vec<Entity>>,
    pub active_count: usize,
    pub total_spawned: u64,
    pub total_reused: u64,
    bank: Option<EffectAssetBank>,
}

impl EffectMgr {
    pub const CACHE_SIZE: usize = 20;

    /// Plays a config-resolved VFX (`cfg.EffectCfg.json`) at a world position.
    pub fn play_effect_at_world_pos(
        &mut self,
        effect_id: i32,
        world_pos: Vec3,
        yaw: f32,
        configs: Option<&GameConfigs>,
    ) {
        let (path, is_rotate) = Self::resolve_cfg(effect_id, configs);
        let visual_kind = EffectVisualKind::from_cfg_path(&path);
        self.pending.push(PendingEffectSpawn {
            effect_id,
            path,
            pos: world_pos,
            yaw,
            forward: None,
            is_rotate,
            follow_target: None,
            local_offset: Vec3::ZERO,
            lifetime: visual_kind.default_lifetime(),
            visual_kind,
        });
    }

    /// Plays a directional config-resolved VFX (e.g. oriented muzzle flash + smoke plume).
    pub fn play_muzzle_dir(
        &mut self,
        effect_id: i32,
        world_pos: Vec3,
        forward: Vec3,
        configs: Option<&GameConfigs>,
    ) {
        let (path, is_rotate) = Self::resolve_cfg(effect_id, configs);
        self.pending.push(PendingEffectSpawn {
            effect_id,
            path,
            pos: world_pos,
            yaw: forward.x.atan2(forward.z),
            forward: Some(forward.normalize_or(Vec3::Z)),
            is_rotate,
            follow_target: None,
            local_offset: Vec3::ZERO,
            lifetime: EffectVisualKind::MuzzleFlash.default_lifetime(),
            visual_kind: EffectVisualKind::MuzzleFlash,
        });
    }

    /// Plays a named fallback VFX path directly when no `cfg.EffectCfg.json` ID applies.
    pub fn play_named_at_world_pos(
        &mut self,
        path: impl Into<String>,
        world_pos: Vec3,
        yaw: f32,
        is_rotate: bool,
    ) {
        let path = path.into();
        let visual_kind = EffectVisualKind::from_cfg_path(&path);
        self.pending.push(PendingEffectSpawn {
            effect_id: -1,
            path,
            pos: world_pos,
            yaw,
            forward: None,
            is_rotate,
            follow_target: None,
            local_offset: Vec3::ZERO,
            lifetime: visual_kind.default_lifetime(),
            visual_kind,
        });
    }

    /// Plays an effect at `local_offset` relative to `target`.
    #[allow(dead_code)]
    pub fn play_effect_at_pos(
        &mut self,
        effect_id: i32,
        target: Entity,
        local_offset: Vec3,
        configs: Option<&GameConfigs>,
    ) {
        let (path, is_rotate) = Self::resolve_cfg(effect_id, configs);
        let visual_kind = EffectVisualKind::from_cfg_path(&path);
        self.pending.push(PendingEffectSpawn {
            effect_id,
            path,
            pos: local_offset,
            yaw: 0.0,
            forward: None,
            is_rotate,
            follow_target: Some(target),
            local_offset,
            lifetime: visual_kind.default_lifetime(),
            visual_kind,
        });
    }

    /// Attaches and plays an effect centered on `target`.
    #[allow(dead_code)]
    pub fn play_effect(&mut self, effect_id: i32, target: Entity, configs: Option<&GameConfigs>) {
        self.play_effect_at_pos(effect_id, target, Vec3::ZERO, configs);
    }

    fn resolve_cfg(effect_id: i32, configs: Option<&GameConfigs>) -> (String, bool) {
        if let Some(entry) = configs.and_then(|c| c.effect_cfg(effect_id)) {
            return (entry.path.clone(), entry.is_rotate);
        }
        let fallback_path = match effect_id {
            1..=3 => "effect/qiangkou_3.ab",
            4 => "effect/dk_jianxue_xiao.ab",
            5 => "effect/dk_nichen_xiao.ab",
            6 => "effect/dk_huoxing_xiao.ab",
            7 => "effect/shouliudan_01.ab",
            14 => "effect/dq_suimu.ab",
            15 | 18 => "effect/dk_suishi_xiao.ab",
            20 => "effect/dk_shuihua_xiao.ab",
            23..=25 => "effect/chaichu_mucai_zhong.ab",
            26..=28 => "effect/chaichu_shitou_xiao.ab",
            29..=31 => "effect/chaichu_tie_xiao.ab",
            35 => "effect/ef_jianzao_01.ab",
            39 | 274 => "effect/qiche_baozha.ab",
            40 => "effect/ef_rpg_01.ab",
            88 => "effect/ef_sheshi_huixue.ab",
            _ => "effect/generic_fx.ab",
        };
        (fallback_path.to_owned(), true)
    }

    /// Returns `true` if returned to cache (below `CACHE_SIZE`), `false` if caller should despawn.
    pub fn recycle_effect(&mut self, entity: Entity, path: &str) -> bool {
        self.active_count = self.active_count.saturating_sub(1);
        let bucket = self.pool.entry(path.to_owned()).or_default();
        if bucket.contains(&entity) {
            return true;
        }
        if bucket.len() < Self::CACHE_SIZE {
            bucket.push(entity);
            true
        } else {
            false
        }
    }

    /// Unconditionally clears and returns `true` if cached under `CACHE_SIZE`.
    #[allow(dead_code)]
    pub fn force_recycle_effect(&mut self, entity: Entity, info: &mut EffectInfo) -> bool {
        info.active = false;
        info.play_time = 0.0;
        info.follow_target = None;
        self.recycle_effect(entity, &info.path)
    }

    /// Clears pool records and pending queues cleanly.
    pub fn clear(&mut self) {
        self.pending.clear();
        self.pool.clear();
        self.active_count = 0;
    }

    /// Returns `(active_count, total_cached_entities)` for diagnostics.
    #[allow(dead_code)]
    pub fn dump(&self) -> (usize, usize) {
        let cached: usize = self.pool.values().map(Vec::len).sum();
        (self.active_count, cached)
    }
}

/// Registers `EffectMgr` resource & real billboarded shader VFX systems.
pub struct EffectMgrPlugin;

impl Plugin for EffectMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EffectMgr>()
            .add_systems(OnEnter(AppState::LoadingScene), init_effect_assets_system)
            .add_systems(OnEnter(AppState::InGame), init_effect_assets_system)
            .add_systems(OnExit(AppState::InGame), cleanup_effect_mgr_system)
            .add_systems(
                Update,
                (
                    drain_net_effects_system,
                    flush_effect_spawns_system,
                    tick_effect_info_system,
                    tick_vfx_billboard_particles_system,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

fn init_effect_assets_system(
    mut mgr: ResMut<EffectMgr>,
    mut meshes: ResMut<Assets<Mesh>>,
    asset_server: Option<Res<AssetServer>>,
) {
    if mgr.bank.is_some() {
        return;
    }
    let quad_mesh = meshes.add(Rectangle::new(1.0, 1.0));
    let load = |rel: &str| {
        asset_server
            .as_deref()
            .map(|s| s.load(rel.to_owned()))
            .unwrap_or_default()
    };
    mgr.bank = Some(EffectAssetBank {
        quad_mesh,
        tex_muzzle: load("effects/muzzleflashes-2.png"),
        tex_flame: load("effects/Flame32.png"),
        tex_smoke_light: load("effects/yanwu_01.png"),
        tex_smoke_flip: load("effects/smoke28x8.png"),
        tex_blood: load("effects/T_Blood_03.png"),
        tex_spark_bunch: load("effects/txSparkBunch.png"),
        tex_spark_line: load("effects/txImpactMetalSpark.png"),
        tex_gun_sparks: load("effects/solo_gun_sparks.png"),
        tex_dust: load("effects/yanchen_003.png"),
        tex_pebbles: load("effects/suishi_001.png"),
        tex_water: load("effects/txImpactWaterSplash.png"),
        tex_cloud: load("effects/yanchen_003.png"),
        tex_fire_flip: load("effects/big_fire6x6_alternate.png"),
        tex_explosion_flash: load("effects/Explosion8.png"),
        tex_fireline: load("effects/fireline.png"),
        tex_harvest: load("effects/wuti_00017.png"),
        tex_heal_cross: load("effects/1BattlePanel_buff_xue_jia.png"),
        tex_glow: load("effects/Default-Particle.png"),
        tex_default: load("effects/Default-Particle.png"),
    });
}

fn cleanup_effect_mgr_system(mut mgr: ResMut<EffectMgr>) {
    mgr.clear();
}

fn drain_net_effects_system(
    mut client: ResMut<NetClientState>,
    configs: Res<GameConfigs>,
    mut mgr: ResMut<EffectMgr>,
) {
    for fx in client.drain_net_effects() {
        let pos = Vec3::from_array(fx.pos);
        mgr.play_effect_at_world_pos(fx.effect_id, pos, fx.yaw, Some(&configs));
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_add_quad(
    commands: &mut Commands,
    add_mats: &mut Assets<VfxAdditiveMaterial>,
    quad_mesh: &Handle<Mesh>,
    texture: &Handle<Image>,
    pos: Vec3,
    vel: Vec3,
    gravity: f32,
    drag: f32,
    lifetime: f32,
    start_scale: Vec2,
    end_scale: Vec2,
    color: Vec4,
    emissive_boost: f32,
    cols: u8,
    rows: u8,
    spin_rad: f32,
    roll: f32,
    orient_forward: Option<Vec3>,
) {
    let mat = add_mats.add(VfxAdditiveMaterial {
        uniforms: VfxParticleUniforms {
            color,
            flipbook: Vec4::new(f32::from(cols), f32::from(rows), 0.0, 0.0),
            params: Vec4::new(emissive_boost, 0.14, 1.0, 0.0),
        },
        texture: texture.clone(),
    });
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        bevy::light::NotShadowCaster,
        bevy::light::NotShadowReceiver,
        VfxBillboardParticle {
            vel,
            gravity,
            drag,
            spin_rad,
            roll,
            age: 0.0,
            lifetime: lifetime.max(0.04),
            start_scale,
            end_scale,
            cols: cols.max(1),
            rows: rows.max(1),
            total_frames: cols.saturating_mul(rows).max(1),
            base_color: color,
            emissive_boost,
            radial_mask: true,
            add_mat: Some(mat.clone()),
            blend_mat: None,
            orient_forward,
        },
        Mesh3d(quad_mesh.clone()),
        MeshMaterial3d(mat),
        Transform::from_translation(pos).with_scale(Vec3::new(start_scale.x, start_scale.y, 1.0)),
    ));
}

#[allow(clippy::too_many_arguments)]
fn spawn_blend_quad(
    commands: &mut Commands,
    blend_mats: &mut Assets<VfxAlphaBlendMaterial>,
    quad_mesh: &Handle<Mesh>,
    texture: &Handle<Image>,
    pos: Vec3,
    vel: Vec3,
    gravity: f32,
    drag: f32,
    lifetime: f32,
    start_scale: Vec2,
    end_scale: Vec2,
    color: Vec4,
    cols: u8,
    rows: u8,
    spin_rad: f32,
    roll: f32,
) {
    let mat = blend_mats.add(VfxAlphaBlendMaterial {
        uniforms: VfxParticleUniforms {
            color,
            flipbook: Vec4::new(f32::from(cols), f32::from(rows), 0.0, 0.0),
            params: Vec4::new(1.0, 0.12, 1.0, 0.0),
        },
        texture: texture.clone(),
    });
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        bevy::light::NotShadowCaster,
        bevy::light::NotShadowReceiver,
        VfxBillboardParticle {
            vel,
            gravity,
            drag,
            spin_rad,
            roll,
            age: 0.0,
            lifetime: lifetime.max(0.04),
            start_scale,
            end_scale,
            cols: cols.max(1),
            rows: rows.max(1),
            total_frames: cols.saturating_mul(rows).max(1),
            base_color: color,
            emissive_boost: 1.0,
            radial_mask: true,
            add_mat: None,
            blend_mat: Some(mat.clone()),
            orient_forward: None,
        },
        Mesh3d(quad_mesh.clone()),
        MeshMaterial3d(mat),
        Transform::from_translation(pos).with_scale(Vec3::new(start_scale.x, start_scale.y, 1.0)),
    ));
}

fn pseudo_dir(seed: u32) -> Vec3 {
    let h1 = ((seed.wrapping_mul(747796405).wrapping_add(2891336453)) >> 16) as f32 / 65535.0;
    let h2 = ((seed.wrapping_mul(277803737).wrapping_add(1664525)) >> 16) as f32 / 65535.0;
    let ang = h1 * std::f32::consts::TAU;
    let y = 0.25 + h2 * 0.95;
    Vec3::new(ang.cos(), y, ang.sin()).normalize_or(Vec3::Y)
}

#[allow(clippy::too_many_arguments)]
fn spawn_effect_particles(
    commands: &mut Commands,
    bank: &EffectAssetBank,
    add_mats: &mut Assets<VfxAdditiveMaterial>,
    blend_mats: &mut Assets<VfxAlphaBlendMaterial>,
    req: &PendingEffectSpawn,
    seed: u32,
) {
    let pos = req.pos;
    let fwd = req
        .forward
        .unwrap_or_else(|| Vec3::new(req.yaw.sin(), 0.0, req.yaw.cos()))
        .normalize_or(Vec3::Z);
    match req.visual_kind {
        EffectVisualKind::MuzzleFlash => {
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_muzzle,
                pos + fwd * 0.06,
                fwd * 1.4,
                0.0,
                8.0,
                0.07,
                Vec2::splat(0.32),
                Vec2::splat(0.50),
                Vec4::new(1.0, 0.86, 0.48, 0.96),
                2.6,
                2,
                2,
                6.0,
                (seed as f32) * 0.7,
                None,
            );
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_flame,
                pos + fwd * 0.16,
                fwd * 2.2,
                0.0,
                6.0,
                0.09,
                Vec2::new(0.38, 0.20),
                Vec2::new(0.62, 0.28),
                Vec4::new(1.0, 0.72, 0.26, 0.92),
                2.4,
                8,
                4,
                0.0,
                0.0,
                Some(fwd),
            );
            for i in 0..3 {
                let d = (fwd * 1.6 + pseudo_dir(seed + i * 19) * 0.8).normalize_or(Vec3::Y);
                spawn_add_quad(
                    commands,
                    add_mats,
                    &bank.quad_mesh,
                    &bank.tex_gun_sparks,
                    pos + fwd * 0.08,
                    d * (4.5 + i as f32),
                    6.0,
                    3.0,
                    0.18,
                    Vec2::splat(0.18),
                    Vec2::splat(0.05),
                    Vec4::new(1.0, 0.80, 0.35, 0.95),
                    2.5,
                    1,
                    1,
                    4.0,
                    i as f32,
                    None,
                );
            }
            spawn_blend_quad(
                commands,
                blend_mats,
                &bank.quad_mesh,
                &bank.tex_smoke_light,
                pos + fwd * 0.22,
                fwd * 0.8 + Vec3::Y * 0.9,
                -0.4,
                2.5,
                0.36,
                Vec2::splat(0.28),
                Vec2::splat(0.78),
                Vec4::new(0.84, 0.86, 0.90, 0.42),
                1,
                1,
                1.2,
                0.4,
            );
        }
        EffectVisualKind::BloodHit => {
            for i in 0..4 {
                let vel = pseudo_dir(seed + i * 29) * (2.6 + i as f32 * 0.55);
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_blood,
                    pos,
                    vel,
                    7.5,
                    2.2,
                    0.34 + i as f32 * 0.04,
                    Vec2::splat(0.24),
                    Vec2::splat(0.58),
                    Vec4::new(0.88, 0.14, 0.14, 0.92),
                    2,
                    2,
                    2.4,
                    i as f32 * 1.1,
                );
            }
        }
        EffectVisualKind::SparkImpact => {
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_spark_bunch,
                pos,
                Vec3::Y * 0.6,
                0.0,
                6.0,
                0.16,
                Vec2::splat(0.32),
                Vec2::splat(0.62),
                Vec4::new(1.0, 0.78, 0.34, 0.95),
                2.6,
                1,
                1,
                5.5,
                0.3,
                None,
            );
            for i in 0..3 {
                spawn_add_quad(
                    commands,
                    add_mats,
                    &bank.quad_mesh,
                    &bank.tex_spark_line,
                    pos,
                    pseudo_dir(seed + i * 31) * 4.8,
                    10.0,
                    2.0,
                    0.26,
                    Vec2::splat(0.20),
                    Vec2::splat(0.06),
                    Vec4::new(1.0, 0.68, 0.24, 0.92),
                    2.2,
                    1,
                    1,
                    7.0,
                    i as f32,
                    None,
                );
            }
        }
        EffectVisualKind::DirtImpact => {
            for i in 0..3 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_dust,
                    pos + Vec3::Y * 0.08,
                    pseudo_dir(seed + i * 17) * 2.1 + Vec3::Y * 0.8,
                    2.5,
                    3.2,
                    0.45,
                    Vec2::splat(0.26),
                    Vec2::splat(0.75),
                    Vec4::new(0.86, 0.80, 0.68, 0.75),
                    1,
                    1,
                    1.8,
                    i as f32,
                );
            }
            for i in 0..2 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_pebbles,
                    pos,
                    pseudo_dir(seed + i * 41) * 3.8,
                    12.0,
                    1.0,
                    0.42,
                    Vec2::splat(0.18),
                    Vec2::splat(0.14),
                    Vec4::new(0.75, 0.70, 0.62, 0.9),
                    1,
                    1,
                    4.5,
                    i as f32,
                );
            }
        }
        EffectVisualKind::WaterSplash => {
            for i in 0..4 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_water,
                    pos,
                    Vec3::new((i as f32 - 1.5) * 0.9, 3.2 + (i % 2) as f32 * 1.1, ((seed + i) % 3) as f32 * 0.5 - 0.5),
                    8.5,
                    1.8,
                    0.48,
                    Vec2::splat(0.38),
                    Vec2::splat(1.15),
                    Vec4::new(0.86, 0.95, 1.0, 0.86),
                    1,
                    1,
                    1.5,
                    i as f32 * 0.6,
                );
            }
        }
        EffectVisualKind::Explosion => {
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_explosion_flash,
                pos + Vec3::Y * 0.5,
                Vec3::Y * 1.0,
                0.0,
                2.0,
                0.35,
                Vec2::splat(1.6),
                Vec2::splat(4.6),
                Vec4::new(1.0, 0.84, 0.45, 0.98),
                3.2,
                4,
                2,
                2.0,
                0.2,
                None,
            );
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_fire_flip,
                pos + Vec3::Y * 0.8,
                Vec3::Y * 2.1,
                -0.6,
                1.2,
                0.85,
                Vec2::splat(1.8),
                Vec2::splat(5.2),
                Vec4::new(1.0, 0.64, 0.24, 0.95),
                2.6,
                6,
                6,
                0.8,
                0.0,
                None,
            );
            for i in 0..4 {
                spawn_add_quad(
                    commands,
                    add_mats,
                    &bank.quad_mesh,
                    &bank.tex_fireline,
                    pos + Vec3::Y * 0.4,
                    pseudo_dir(seed + i * 23) * 8.5,
                    9.0,
                    2.0,
                    0.45,
                    Vec2::splat(0.65),
                    Vec2::splat(0.20),
                    Vec4::new(1.0, 0.62, 0.20, 0.92),
                    2.4,
                    1,
                    1,
                    4.0,
                    i as f32,
                    None,
                );
            }
            for i in 0..3 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_smoke_flip,
                    pos + Vec3::Y * (0.9 + i as f32 * 0.45),
                    Vec3::new((i as f32 - 1.0) * 1.1, 2.4 + i as f32 * 0.4, 0.0),
                    -0.3,
                    1.2,
                    1.15,
                    Vec2::splat(1.6),
                    Vec2::splat(4.8),
                    Vec4::new(0.28, 0.28, 0.30, 0.82),
                    8,
                    8,
                    0.9,
                    i as f32,
                );
            }
        }
        EffectVisualKind::BuildDust => {
            for i in 0..5 {
                let ang = (i as f32 / 5.0) * std::f32::consts::TAU;
                let vel = Vec3::new(ang.cos() * 2.4, 1.35, ang.sin() * 2.4);
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_cloud,
                    pos + Vec3::new(ang.cos() * 0.65, 0.35, ang.sin() * 0.65),
                    vel,
                    0.6,
                    2.6,
                    0.65,
                    Vec2::splat(0.55),
                    Vec2::splat(1.55),
                    Vec4::new(0.92, 0.90, 0.82, 0.72),
                    1,
                    1,
                    1.6,
                    i as f32,
                );
            }
            spawn_add_quad(
                commands,
                add_mats,
                &bank.quad_mesh,
                &bank.tex_glow,
                pos + Vec3::Y * 0.9,
                Vec3::Y * 1.8,
                0.0,
                1.5,
                0.50,
                Vec2::splat(0.8),
                Vec2::splat(1.9),
                Vec4::new(0.32, 0.96, 0.65, 0.85),
                1.9,
                1,
                1,
                1.2,
                0.0,
                None,
            );
        }
        EffectVisualKind::WoodBreak | EffectVisualKind::StoneBreak | EffectVisualKind::MetalBreak => {
            let chip_color = match req.visual_kind {
                EffectVisualKind::WoodBreak => Vec4::new(0.74, 0.52, 0.30, 0.92),
                EffectVisualKind::StoneBreak => Vec4::new(0.68, 0.66, 0.63, 0.92),
                _ => Vec4::new(0.60, 0.65, 0.72, 0.92),
            };
            for i in 0..5 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_pebbles,
                    pos + Vec3::Y * 0.25,
                    pseudo_dir(seed + i * 37) * 4.2,
                    12.0,
                    1.2,
                    0.52,
                    Vec2::splat(0.24),
                    Vec2::splat(0.16),
                    chip_color,
                    1,
                    1,
                    5.0,
                    i as f32,
                );
            }
            if req.visual_kind == EffectVisualKind::MetalBreak {
                for i in 0..3 {
                    spawn_add_quad(
                        commands,
                        add_mats,
                        &bank.quad_mesh,
                        &bank.tex_spark_line,
                        pos + Vec3::Y * 0.2,
                        pseudo_dir(seed + i * 53) * 5.2,
                        10.0,
                        2.0,
                        0.24,
                        Vec2::splat(0.22),
                        Vec2::splat(0.06),
                        Vec4::new(1.0, 0.74, 0.28, 0.95),
                        2.4,
                        1,
                        1,
                        6.0,
                        i as f32,
                        None,
                    );
                }
            }
            spawn_blend_quad(
                commands,
                blend_mats,
                &bank.quad_mesh,
                &bank.tex_cloud,
                pos + Vec3::Y * 0.25,
                Vec3::Y * 1.2,
                0.2,
                2.0,
                0.52,
                Vec2::splat(0.42),
                Vec2::splat(1.15),
                Vec4::new(0.84, 0.82, 0.78, 0.62),
                1,
                1,
                1.0,
                0.0,
            );
        }
        EffectVisualKind::HarvestPuff => {
            for i in 0..4 {
                spawn_blend_quad(
                    commands,
                    blend_mats,
                    &bank.quad_mesh,
                    &bank.tex_harvest,
                    pos,
                    pseudo_dir(seed + i * 23) * 3.1,
                    7.5,
                    1.8,
                    0.50,
                    Vec2::splat(0.28),
                    Vec2::splat(0.45),
                    Vec4::new(0.82, 0.92, 0.72, 0.88),
                    1,
                    1,
                    3.2,
                    i as f32,
                );
            }
        }
        EffectVisualKind::HealGlow => {
            for i in 0..4 {
                let ang = (i as f32 / 4.0) * std::f32::consts::TAU;
                spawn_add_quad(
                    commands,
                    add_mats,
                    &bank.quad_mesh,
                    &bank.tex_heal_cross,
                    pos + Vec3::new(ang.cos() * 0.42, 0.5, ang.sin() * 0.42),
                    Vec3::Y * (1.8 + (i % 2) as f32 * 0.4),
                    -0.2,
                    1.0,
                    0.85,
                    Vec2::splat(0.32),
                    Vec2::splat(0.44),
                    Vec4::new(0.35, 1.0, 0.55, 0.92),
                    1.8,
                    1,
                    1,
                    0.0,
                    0.0,
                    None,
                );
            }
        }
        EffectVisualKind::LevelUp => {
            for i in 0..4 {
                let ang = (i as f32 / 4.0) * std::f32::consts::TAU;
                spawn_add_quad(
                    commands,
                    add_mats,
                    &bank.quad_mesh,
                    &bank.tex_glow,
                    pos + Vec3::new(ang.cos() * 0.55, 0.4, ang.sin() * 0.55),
                    Vec3::Y * 2.4,
                    0.0,
                    1.0,
                    0.95,
                    Vec2::splat(0.5),
                    Vec2::splat(1.2),
                    Vec4::new(0.35, 0.88, 1.0, 0.9),
                    2.2,
                    1,
                    1,
                    1.4,
                    i as f32,
                    None,
                );
            }
        }
        EffectVisualKind::Generic => {
            spawn_blend_quad(
                commands,
                blend_mats,
                &bank.quad_mesh,
                &bank.tex_default,
                pos,
                Vec3::Y * 1.1,
                1.0,
                2.0,
                0.45,
                Vec2::splat(0.35),
                Vec2::splat(0.75),
                Vec4::new(0.95, 0.95, 0.98, 0.82),
                1,
                1,
                1.0,
                0.0,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_effect_spawns_system(
    mut commands: Commands,
    mut mgr: ResMut<EffectMgr>,
    target_tfs: Query<&GlobalTransform>,
    mut pool_q: Query<(&mut EffectInfo, &mut Transform, &mut Visibility)>,
    mut add_mats: Option<ResMut<Assets<VfxAdditiveMaterial>>>,
    mut blend_mats: Option<ResMut<Assets<VfxAlphaBlendMaterial>>>,
) {
    if mgr.pending.is_empty() {
        return;
    }
    let Some(bank) = mgr.bank.clone() else {
        mgr.pending.clear();
        return;
    };
    let batch = std::mem::take(&mut mgr.pending);
    for (idx, mut req) in batch.into_iter().enumerate() {
        let spawn_pos = if let Some(target) = req.follow_target
            && let Ok(gt) = target_tfs.get(target)
        {
            gt.translation() + req.local_offset
        } else {
            req.pos
        };
        req.pos = spawn_pos;
        let rot = if req.is_rotate {
            Quat::from_rotation_y(req.yaw)
        } else {
            Quat::IDENTITY
        };
        let base_s = req.visual_kind.base_scale();

        if let (Some(am), Some(bm)) = (add_mats.as_deref_mut(), blend_mats.as_deref_mut()) {
            let seed = (mgr.total_spawned.wrapping_add(mgr.total_reused) as u32)
                .wrapping_add(idx as u32 * 97);
            spawn_effect_particles(&mut commands, &bank, am, bm, &req, seed);
        }

        let reused_entity = mgr
            .pool
            .get_mut(&req.path)
            .and_then(|list| list.pop());
        if let Some(ent) = reused_entity
            && let Ok((mut info, mut tf, mut vis)) = pool_q.get_mut(ent)
        {
            info.effect_id = req.effect_id;
            info.path = req.path;
            info.lifetime = req.lifetime;
            info.play_time = 0.0;
            info.is_rotate = req.is_rotate;
            info.follow_target = req.follow_target;
            info.local_offset = req.local_offset;
            info.base_scale = base_s;
            info.active = true;
            info.visual_kind = req.visual_kind;
            *tf = Transform::from_translation(spawn_pos)
                .with_rotation(rot)
                .with_scale(Vec3::splat(base_s));
            *vis = Visibility::Inherited;
            mgr.active_count += 1;
            mgr.total_reused += 1;
            continue;
        }

        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            EffectInfo {
                effect_id: req.effect_id,
                path: req.path,
                lifetime: req.lifetime,
                play_time: 0.0,
                is_rotate: req.is_rotate,
                follow_target: req.follow_target,
                local_offset: req.local_offset,
                base_scale: base_s,
                active: true,
                visual_kind: req.visual_kind,
            },
            Transform::from_translation(spawn_pos)
                .with_rotation(rot)
                .with_scale(Vec3::splat(base_s)),
            Visibility::Inherited,
        ));
        mgr.active_count += 1;
        mgr.total_spawned += 1;
    }
}

fn tick_effect_info_system(
    mut commands: Commands,
    time: Res<Time>,
    mut mgr: ResMut<EffectMgr>,
    target_tfs: Query<&GlobalTransform, Without<EffectInfo>>,
    mut fx_q: Query<(Entity, &mut EffectInfo, &mut Transform, &mut Visibility)>,
) {
    let dt = time.delta_secs();
    for (entity, mut info, mut tf, mut vis) in &mut fx_q {
        if !info.active {
            continue;
        }
        info.play_time += dt;
        if let Some(target) = info.follow_target
            && let Ok(gt) = target_tfs.get(target)
        {
            tf.translation = gt.translation() + info.local_offset;
        }
        if info.play_time >= info.lifetime {
            let key = info.path.clone();
            info.active = false;
            info.play_time = 0.0;
            info.follow_target = None;
            if mgr.recycle_effect(entity, &key) {
                *vis = Visibility::Hidden;
            } else {
                commands.entity(entity).try_despawn();
            }
        }
    }
}

fn tick_vfx_billboard_particles_system(
    mut commands: Commands,
    time: Res<Time>,
    cam_q: Query<&GlobalTransform, With<Camera3d>>,
    mut add_mats: ResMut<Assets<VfxAdditiveMaterial>>,
    mut blend_mats: ResMut<Assets<VfxAlphaBlendMaterial>>,
    mut particles: Query<(Entity, &mut VfxBillboardParticle, &mut Transform)>,
) {
    let dt = time.delta_secs().min(0.05);
    let cam_rot = cam_q
        .iter()
        .next()
        .map(|gt| gt.rotation())
        .unwrap_or(Quat::IDENTITY);

    for (e, mut p, mut tf) in &mut particles {
        p.age += dt;
        if p.age >= p.lifetime {
            commands.entity(e).try_despawn();
            continue;
        }
        let age_norm = (p.age / p.lifetime).clamp(0.0, 1.0);
        p.vel.y -= p.gravity * dt;
        let drag_scale = (1.0 - p.drag * dt).max(0.0);
        p.vel *= drag_scale;
        tf.translation += p.vel * dt;
        p.roll += p.spin_rad * dt;

        let s = p.start_scale.lerp(p.end_scale, age_norm);
        tf.scale = Vec3::new(s.x.max(0.01), s.y.max(0.01), 1.0);
        tf.rotation = if let Some(fwd) = p.orient_forward {
            let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
            let up = right.cross(fwd).normalize_or(Vec3::Y);
            Quat::from_mat3(&Mat3::from_cols(fwd, up, right))
        } else {
            cam_rot * Quat::from_rotation_z(p.roll)
        };

        let frame = ((age_norm * f32::from(p.total_frames)).floor() as u8)
            .min(p.total_frames.saturating_sub(1));
        if let Some(ref mh) = p.add_mat
            && let Some(mut mat) = add_mats.get_mut(mh)
        {
            mat.uniforms.flipbook = Vec4::new(
                f32::from(p.cols),
                f32::from(p.rows),
                f32::from(frame),
                age_norm,
            );
            mat.uniforms.color = p.base_color;
            mat.uniforms.params.x = p.emissive_boost;
            mat.uniforms.params.z = if p.radial_mask { 1.0 } else { 0.0 };
        }
        if let Some(ref mh) = p.blend_mat
            && let Some(mut mat) = blend_mats.get_mut(mh)
        {
            mat.uniforms.flipbook = Vec4::new(
                f32::from(p.cols),
                f32::from(p.rows),
                f32::from(frame),
                age_norm,
            );
            mat.uniforms.color = p.base_color;
            mat.uniforms.params.z = if p.radial_mask { 1.0 } else { 0.0 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_visual_kind_classification_and_pooling_respects_cache_size() {
        assert_eq!(
            EffectVisualKind::from_cfg_path("effect/qiangkou_1.ab"),
            EffectVisualKind::MuzzleFlash
        );
        assert_eq!(
            EffectVisualKind::from_cfg_path("effect/dk_jianxue_xiao.ab"),
            EffectVisualKind::BloodHit
        );
        assert_eq!(
            EffectVisualKind::from_cfg_path("effect/baozha_da_01.ab"),
            EffectVisualKind::Explosion
        );
        assert_eq!(
            EffectVisualKind::from_cfg_path("effect/jianzao_01.ab"),
            EffectVisualKind::BuildDust
        );

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<VfxAdditiveMaterial>>()
            .init_resource::<Assets<VfxAlphaBlendMaterial>>()
            .init_resource::<EffectMgr>()
            .add_systems(
                Update,
                (init_effect_assets_system, flush_effect_spawns_system).chain(),
            );
        app.update();

        app.world_mut()
            .resource_mut::<EffectMgr>()
            .play_effect_at_world_pos(35, Vec3::ZERO, 0.0, None);
        app.update();
        {
            let mgr = app.world().resource::<EffectMgr>();
            assert_eq!(mgr.total_spawned, 1);
            assert_eq!(mgr.active_count, 1);
        }

        let (ent, mut info_copy) = {
            let mut q = app.world_mut().query::<(Entity, &EffectInfo)>();
            let (e, i) = q.single(app.world()).unwrap();
            (e, i.clone())
        };
        {
            let mut mgr = app.world_mut().resource_mut::<EffectMgr>();
            assert!(mgr.force_recycle_effect(ent, &mut info_copy));
            assert_eq!(mgr.dump(), (0, 1));
        }

        app.world_mut()
            .resource_mut::<EffectMgr>()
            .play_effect_at_world_pos(35, Vec3::X, 0.0, None);
        app.update();
        {
            let mgr = app.world().resource::<EffectMgr>();
            assert_eq!(mgr.total_spawned, 1);
            assert_eq!(mgr.total_reused, 1);
            assert_eq!(mgr.dump(), (1, 0));
        }

        let dummy_entities: Vec<Entity> = (0..25)
            .map(|_| app.world_mut().spawn_empty().id())
            .collect();
        let mut mgr = app.world_mut().resource_mut::<EffectMgr>();
        let mut cached = 0;
        let mut rejected = 0;
        for e in dummy_entities {
            if mgr.recycle_effect(e, "effect/cap_test.ab") {
                cached += 1;
            } else {
                rejected += 1;
            }
        }
        assert_eq!(cached, EffectMgr::CACHE_SIZE);
        assert_eq!(rejected, 5);
        assert_eq!(mgr.pool["effect/cap_test.ab"].len(), EffectMgr::CACHE_SIZE);
    }

    #[test]
    fn all_primary_vfx_textures_exist_on_disk() {
        let assets = crate::config::resolve_assets_root();
        let kinds = [
            EffectVisualKind::MuzzleFlash,
            EffectVisualKind::BloodHit,
            EffectVisualKind::SparkImpact,
            EffectVisualKind::DirtImpact,
            EffectVisualKind::WaterSplash,
            EffectVisualKind::BuildDust,
            EffectVisualKind::WoodBreak,
            EffectVisualKind::StoneBreak,
            EffectVisualKind::MetalBreak,
            EffectVisualKind::Explosion,
            EffectVisualKind::HarvestPuff,
            EffectVisualKind::HealGlow,
            EffectVisualKind::LevelUp,
            EffectVisualKind::Generic,
        ];
        for kind in kinds {
            let p = assets.join(kind.primary_texture_path());
            assert!(p.is_file(), "missing extracted VFX texture {}", p.display());
        }
    }
}
