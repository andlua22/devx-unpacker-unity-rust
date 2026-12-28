//! Firearm stats derived from the native `cfg.GunCfg`, `cfg.BulletCfg`, and
//! `cfg.BulletTrailCfg` tables.
//!
//! This module is intentionally free of Bevy resources/systems so the client, the UI,
//! and the headless server can all use exactly the same numbers.

use std::collections::HashMap;
use std::path::Path;

use crate::config::{
    BulletCfgEntry, BulletTrailCfgEntry, DecodedOcFile, GunCfgEntry, ThrowCfgEntry,
};
use crate::sim::RIFLE_AMMO_ITEM_ID;
use crate::weapons::HARPOON_ID;

/// Native `GunCfg.factors` indices used by the original runtime.
pub mod factor {
    pub const STABILITY: usize = 7;
    pub const DAMAGE: usize = 33;
    pub const MAGAZINE: usize = 34;
    pub const BULLET_SPEED: usize = 37;
    pub const RECOIL: usize = 40;
    pub const SPREAD: usize = 41;
    pub const RECOIL_HORIZONTAL: usize = 42;
    pub const RELOAD: usize = 51;
    pub const RANGE: usize = 52;
    pub const FIRE_INTERVAL: usize = 53;
    pub const AUTO_INTERVAL: usize = 54;
    pub const SHOOT_DIR_OFFSET: usize = 76;
    pub const SHOOT_POS_OFFSET: usize = 77;
}

/// Config-derived gameplay values shared by the client, UI and server.
#[derive(Debug, Clone, PartialEq)]
pub struct GunStats {
    pub id: i32,
    pub mag_capacity: u16,
    pub base_damage: u16,
    pub role_damage_factor: f32,
    /// Real projectile speed from `GunCfg.factors[37]`.
    pub bullet_speed: f32,
    /// Visual trail speed from `BulletTrailCfg.speed`.
    pub tracer_speed: f32,
    pub range_m: f32,
    pub fire_interval: f32,
    pub auto_fire_interval: f32,
    pub burst_interval: f32,
    pub can_auto: bool,
    pub can_burst: bool,
    pub burst_count: u8,
    pub pellets: u8,
    pub spread_deg: f32,
    pub recoil_up_deg: f32,
    pub recoil_horiz_deg: f32,
    pub reload_secs: f32,
    /// `GunCfg.moveSpeedFactors`: standing, crouched, prone.
    pub move_speed_factors: [f32; 3],
    pub stability_pct: f32,
    pub gravity: f32,
    pub bullet_down: bool,
    pub use_in_water: bool,
    pub is_explosive: bool,
    pub primary_bullet_id: i32,
    /// `GunCfg.bulletIds`, in the row's order.
    pub bullet_ids: Vec<i32>,
    pub splash_damage: u16,
    pub splash_radius: f32,
    pub muzzle_effect_id: i32,
    pub zero_point_distance: f32,
    pub shoot_dir_offset: f32,
    pub shoot_pos_offset: f32,
}

impl Default for GunStats {
    fn default() -> Self {
        Self {
            id: 0,
            mag_capacity: 1,
            base_damage: 10,
            role_damage_factor: 1.0,
            bullet_speed: 220.0,
            tracer_speed: 220.0,
            range_m: 100.0,
            fire_interval: 0.12,
            auto_fire_interval: 0.12,
            burst_interval: 0.075,
            can_auto: false,
            can_burst: false,
            burst_count: 1,
            pellets: 1,
            spread_deg: 1.0,
            recoil_up_deg: 0.9,
            recoil_horiz_deg: 0.2,
            reload_secs: 1.45,
            move_speed_factors: [1.0; 3],
            stability_pct: 50.0,
            gravity: 0.0,
            bullet_down: false,
            use_in_water: false,
            is_explosive: false,
            primary_bullet_id: 0,
            bullet_ids: Vec::new(),
            splash_damage: 0,
            splash_radius: 0.0,
            muzzle_effect_id: 1,
            zero_point_distance: 0.0,
            shoot_dir_offset: 0.0,
            shoot_pos_offset: 0.0,
        }
    }
}

impl GunStats {
    pub fn from_cfg(
        gun: &GunCfgEntry,
        bullet: Option<&BulletCfgEntry>,
        trail: Option<&BulletTrailCfgEntry>,
    ) -> Self {
        let is_explosive = matches!(gun.gun_type, 8 | 12)
            || gun.gun_type_name.contains("火箭")
            || gun.gun_type_name.contains("榴弹");

        // `GunCfg` stores both shooting intervals in milliseconds.
        let fire_interval =
            (factor(gun, factor::FIRE_INTERVAL).unwrap_or(120.0) * 0.001).clamp(0.02, 10.0);
        let auto_fire_interval = factor(gun, factor::AUTO_INTERVAL)
            .filter(|value| *value > 0.0)
            .map(|value| (value * 0.001).clamp(0.02, 10.0))
            .unwrap_or(fire_interval);
        let burst_count = if gun.can_lianfa && gun.lianfa_bullet_num > 1 {
            gun.lianfa_bullet_num.min(i32::from(u8::MAX)) as u8
        } else {
            1
        };
        let bullet_speed = factor(gun, factor::BULLET_SPEED)
            .filter(|value| *value > 1.0)
            .unwrap_or(220.0);
        let tracer_speed = trail
            .map(|cfg| cfg.speed)
            .filter(|value| value.is_finite() && *value > 10.0)
            .unwrap_or(bullet_speed);
        let primary_bullet_id = gun
            .bullet_ids
            .iter()
            .copied()
            .find(|id| *id > 0)
            .or_else(|| (gun.build_bullet_id > 0).then_some(gun.build_bullet_id))
            .unwrap_or(0);

        Self {
            id: gun.id,
            mag_capacity: factor_round(gun, factor::MAGAZINE, 1.0).max(1.0) as u16,
            base_damage: damage_from_cfg(gun),
            role_damage_factor: bullet
                .map(|cfg| cfg.role_damage_factor)
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0),
            bullet_speed,
            tracer_speed,
            range_m: factor(gun, factor::RANGE).unwrap_or(100.0).max(1.0),
            fire_interval,
            auto_fire_interval,
            burst_interval: if gun.lianfa_bullet_interval > 0.0 {
                (gun.lianfa_bullet_interval * 0.001).clamp(0.02, 2.0)
            } else {
                auto_fire_interval
            },
            can_auto: gun.can_auto,
            can_burst: burst_count > 1,
            burst_count,
            pellets: gun.sandan_bullet_num.max(1).min(i32::from(u8::MAX)) as u8,
            spread_deg: (factor(gun, factor::SPREAD).unwrap_or(4.0) * 0.25).clamp(0.05, 8.0),
            recoil_up_deg: (factor(gun, factor::RECOIL).unwrap_or(0.09).abs() * 10.0)
                .clamp(0.05, 8.0),
            recoil_horiz_deg: (0.15 + factor(gun, factor::RECOIL_HORIZONTAL).unwrap_or(1.0) * 0.03)
                .clamp(0.05, 0.8),
            // Native reload-speed values are centiseconds (AKM 290 -> 2.9 s).
            reload_secs: factor(gun, factor::RELOAD)
                .filter(|value| *value > 1.0)
                .map(|value| (value * 0.01).clamp(0.35, 8.0))
                .unwrap_or(1.45),
            move_speed_factors: std::array::from_fn(|posture| {
                gun.move_speed_factors.get(posture).copied().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0)
            }),
            stability_pct: factor(gun, factor::STABILITY)
                .filter(|value| *value > 0.0)
                .map(|value| (1000.0 / value).clamp(1.0, 100.0))
                .unwrap_or(50.0),
            gravity: if is_explosive {
                gun.gravity.max(4.5)
            } else {
                gun.gravity
            },
            bullet_down: gun.bullet_down || is_explosive,
            use_in_water: gun.use_in_water,
            is_explosive,
            primary_bullet_id,
            bullet_ids: gun.bullet_ids.iter().copied().filter(|id| *id > 0).collect(),
            splash_damage: 0,
            splash_radius: 0.0,
            muzzle_effect_id: gun
                .effects
                .iter()
                .copied()
                .find(|effect| *effect > 0)
                .unwrap_or(1),
            zero_point_distance: gun.zero_point_distance,
            shoot_dir_offset: factor(gun, factor::SHOOT_DIR_OFFSET).unwrap_or(0.0),
            shoot_pos_offset: factor(gun, factor::SHOOT_POS_OFFSET).unwrap_or(0.0),
        }
    }

    /// Applies the authoritative explosion row selected by the loaded bullet item.
    pub fn with_throw_cfg(mut self, throw: Option<&ThrowCfgEntry>) -> Self {
        if let Some(throw) = throw {
            self.splash_damage = throw.damage.clamp(0, i32::from(u16::MAX)) as u16;
            self.splash_radius = if throw.radius.is_finite() {
                throw.radius.max(0.0)
            } else {
                0.0
            };
        }
        self
    }

    /// Damage used by mounted vehicle guns. Direct-hit weapons use `factors[33]`;
    /// cannon/rocket rounds with a zero direct column use `cfg.ThrowCfg.damage`.
    pub fn vehicle_hit_damage(&self) -> u16 {
        if self.base_damage > 1 {
            self.base_damage
        } else if self.splash_damage > 0 {
            self.splash_damage
        } else {
            self.base_damage
        }
    }

    pub fn fire_interval_for(&self, auto: bool) -> f32 {
        if auto {
            self.auto_fire_interval
        } else {
            self.fire_interval
        }
    }

    /// The item one shot of this gun spends, given how many of each item is
    /// `held`: the first of `GunCfg.bulletIds` that there is any of.
    pub fn shot_ammo(&self, held: impl Fn(i32) -> i32) -> ShotAmmo {
        if let Some(id) = self.bullet_ids.iter().copied().find(|&id| held(id) > 0) {
            return ShotAmmo { item_id: id, held: held(id), ammo_id: id };
        }
        let first = self.bullet_ids.first().copied().unwrap_or(self.primary_bullet_id);
        if self.is_explosive || self.id == HARPOON_ID {
            return ShotAmmo { item_id: first, held: 0, ammo_id: first };
        }
        // [designed] Until the other calibres can be had, a gun without its own
        // rounds spends 5.56 and hits as its first bullet id.
        ShotAmmo { item_id: RIFLE_AMMO_ITEM_ID, held: held(RIFLE_AMMO_ITEM_ID), ammo_id: first }
    }

    /// The downward acceleration (m/s2) of this gun's projectile.
    pub fn drop_acceleration(&self) -> f32 {
        if self.is_explosive {
            self.gravity.max(4.5)
        } else if !self.bullet_down {
            0.0
        } else if self.gravity > 0.01 {
            self.gravity
        } else {
            9.81
        }
    }
}

/// What a shot takes from the bag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotAmmo {
    pub item_id: i32,
    /// How many of `item_id` are held.
    pub held: i32,
    /// The bullet or throw row that decides the hit.
    pub ammo_id: i32,
}

/// The native damage column used by `BagProducePage`, `BagGWeapon`, and `MockServer`.
pub fn damage_from_cfg(gun: &GunCfgEntry) -> u16 {
    factor_round(gun, factor::DAMAGE, 10.0).max(1.0) as u16
}

/// Direct `factors[33]` damage, or the selected `cfg.ThrowCfg.damage` for
/// cannon/rocket rounds whose direct column is zero.
pub fn projectile_damage_from_cfg(gun: &GunCfgEntry, throws: &[ThrowCfgEntry]) -> u16 {
    let direct = factor(gun, factor::DAMAGE).unwrap_or(0.0).round();
    if direct > 1.0 {
        return direct.clamp(1.0, f32::from(u16::MAX)) as u16;
    }
    let bullet_id = stats_primary_bullet_id(gun);
    throws
        .iter()
        .find(|throw| throw.id == bullet_id)
        .map(|throw| throw.damage.clamp(1, i32::from(u16::MAX)) as u16)
        .unwrap_or_else(|| damage_from_cfg(gun))
}

/// Applies the native bullet role factor and a body-zone multiplier to one hit.
pub fn scaled_damage(base_damage: u16, role_damage_factor: f32, zone_factor: f32) -> u16 {
    let role = role_damage_factor.max(0.0);
    let zone = zone_factor.max(0.0);
    (f32::from(base_damage) * role * zone)
        .round()
        .clamp(1.0, f32::from(u16::MAX)) as u16
}

fn factor(gun: &GunCfgEntry, index: usize) -> Option<f32> {
    gun.factors
        .get(index)
        .copied()
        .filter(|value| value.is_finite())
}

fn factor_round(gun: &GunCfgEntry, index: usize, fallback: f32) -> f32 {
    factor(gun, index).unwrap_or(fallback).round()
}

fn stats_primary_bullet_id(gun: &GunCfgEntry) -> i32 {
    gun.bullet_ids
        .iter()
        .copied()
        .find(|id| *id > 0)
        .or_else(|| (gun.build_bullet_id > 0).then_some(gun.build_bullet_id))
        .unwrap_or(0)
}

/// All firearm stats loaded from the native config tables, indexed by item ID.
#[derive(Debug, Clone, Default)]
pub struct GunStatsTable {
    by_id: HashMap<i32, GunStats>,
    /// `BulletCfg.roleDamageFactor` by bullet id.
    role_factors: HashMap<i32, f32>,
    /// `ThrowCfg` damage and radius by throw id.
    blasts: HashMap<i32, (u16, f32)>,
}

impl GunStatsTable {
    pub fn from_rows(
        guns: &[GunCfgEntry],
        bullets: &[BulletCfgEntry],
        trails: &[BulletTrailCfgEntry],
    ) -> Self {
        Self::from_rows_with_throw(guns, bullets, trails, &[])
    }

    pub fn from_rows_with_throw(
        guns: &[GunCfgEntry],
        bullets: &[BulletCfgEntry],
        trails: &[BulletTrailCfgEntry],
        throws: &[ThrowCfgEntry],
    ) -> Self {
        let bullets_by_id: HashMap<i32, &BulletCfgEntry> =
            bullets.iter().map(|cfg| (cfg.id, cfg)).collect();
        let trails_by_id: HashMap<i32, &BulletTrailCfgEntry> =
            trails.iter().map(|cfg| (cfg.id, cfg)).collect();
        let throws_by_id: HashMap<i32, &ThrowCfgEntry> =
            throws.iter().map(|cfg| (cfg.id, cfg)).collect();
        let mut by_id = HashMap::with_capacity(guns.len());
        for gun in guns {
            let bullet = gun
                .bullet_ids
                .iter()
                .find_map(|id| bullets_by_id.get(id).copied())
                .or_else(|| bullets_by_id.get(&gun.build_bullet_id).copied());
            let stats = GunStats::from_cfg(gun, bullet, trails_by_id.get(&gun.id).copied())
                .with_throw_cfg(throws_by_id.get(&stats_primary_bullet_id(gun)).copied());
            by_id.insert(gun.id, stats);
        }
        let role_factors = bullets_by_id
            .values()
            .map(|cfg| (cfg.id, cfg.role_damage_factor))
            .filter(|(_, factor)| factor.is_finite() && *factor > 0.0)
            .collect();
        let blasts = throws
            .iter()
            .filter(|cfg| cfg.damage > 0 && cfg.radius > 0.0)
            .map(|cfg| (cfg.id, (cfg.damage.min(i32::from(u16::MAX)) as u16, cfg.radius)))
            .collect();
        Self { by_id, role_factors, blasts }
    }

    pub fn role_factor(&self, bullet_id: i32) -> Option<f32> {
        self.role_factors.get(&bullet_id).copied()
    }

    /// The damage at the centre and the radius (m) of the blast of `throw_id`.
    pub fn blast(&self, throw_id: i32) -> Option<(u16, f32)> {
        self.blasts.get(&throw_id).copied()
    }

    pub fn load_from_config_dir(dir: &Path) -> Result<Self, String> {
        fn load<T: for<'de> serde::Deserialize<'de> + Default>(
            dir: &Path,
            name: &str,
        ) -> Result<Vec<T>, String> {
            let path = dir.join(name);
            let raw = std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            let decoded: DecodedOcFile<T> =
                serde_json::from_str(&raw).map_err(|err| format!("{}: {err}", path.display()))?;
            Ok(decoded.records)
        }

        let guns = load::<GunCfgEntry>(dir, "cfg.GunCfg.json")?;
        let bullets = load::<BulletCfgEntry>(dir, "cfg.BulletCfg.json")?;
        let trails = load::<BulletTrailCfgEntry>(dir, "cfg.BulletTrailCfg.json")?;
        let throws = load::<ThrowCfgEntry>(dir, "cfg.ThrowCfg.json")?;
        Ok(Self::from_rows_with_throw(&guns, &bullets, &trails, &throws))
    }

    pub fn get(&self, id: i32) -> Option<&GunStats> {
        self.by_id.get(&id)
    }

    pub fn contains(&self, id: i32) -> bool {
        self.by_id.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.by_id.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_akm_factors_drive_shared_stats() {
        let cfg_dir = crate::config::resolve_assets_root().join("config");
        let load = |name: &str| std::fs::read_to_string(cfg_dir.join(name)).unwrap();
        let guns: DecodedOcFile<GunCfgEntry> =
            serde_json::from_str(&load("cfg.GunCfg.json")).unwrap();
        let bullets: DecodedOcFile<BulletCfgEntry> =
            serde_json::from_str(&load("cfg.BulletCfg.json")).unwrap();
        let trails: DecodedOcFile<BulletTrailCfgEntry> =
            serde_json::from_str(&load("cfg.BulletTrailCfg.json")).unwrap();
        let table = GunStatsTable::from_rows(&guns.records, &bullets.records, &trails.records);

        let akm = table.get(52211).unwrap();
        assert_eq!(akm.base_damage, 110);
        assert_eq!(akm.mag_capacity, 30);
        assert!((akm.bullet_speed - 735.0).abs() < 0.01);
        assert!((akm.fire_interval - 0.101).abs() < 1e-4);
        assert!((akm.auto_fire_interval - 0.095).abs() < 1e-4);
        assert!((akm.range_m - 200.0).abs() < 0.01);
        assert!((akm.reload_secs - 2.9).abs() < 1e-4);

        let mg4 = table.get(52801).unwrap();
        assert_eq!(mg4.mag_capacity, 100);
        assert_eq!(table.len(), 94);
    }
}
