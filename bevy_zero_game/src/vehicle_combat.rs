//! Shared mounted-weapon and world-boss combat catalog.
//!
//! The client, HUD and headless BattleServer all consume the same native rows:
//! `cfg.TankCfg`, `cfg.VehicleWeaponCfg`, `cfg.HelicopterMonsterCfg`,
//! `cfg.TankMonsterCfg`, `cfg.GunCfg`, `cfg.BulletCfg` and `cfg.ThrowCfg`.

use std::collections::HashMap;
use std::path::Path;

use bevy::math::Vec3;
use bevy::prelude::Resource;
use serde::de::DeserializeOwned;

use crate::config::{
    DecodedOcFile, GunCfgEntry, TankCfgEntry, ThrowCfgEntry, VehicleCfgEntry, VehicleWeaponCfgEntry,
};
use crate::gun_stats::{GunStats, GunStatsTable, projectile_damage_from_cfg};
use crate::sim::tables::GameTables;
use crate::sim::ids::{
    HELICOPTER_MONSTER_TABLE, MonsterRef, PORT_BOSS_MONSTER_TABLE, TANK_MONSTER_TABLE,
};

/// One mounted gun resolved from the native config tables.
#[derive(Debug, Clone, Default)]
pub struct MountedWeapon {
    pub gun_id: i32,
    pub stats: GunStats,
}

impl MountedWeapon {
    pub fn damage(&self) -> u16 {
        self.stats.vehicle_hit_damage()
    }

    pub fn cooldown_secs(&self) -> f32 {
        self.stats.auto_fire_interval.max(0.02)
    }

    pub fn range_m(&self) -> f32 {
        self.stats.range_m.max(1.0)
    }
}

/// Vehicle chassis from `VehicleCfg` plus cannon/MG rows from `TankCfg`/`VehicleWeaponCfg`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct VehicleCombatSpec {
    pub cfg_id: i32,
    pub max_hp: u32,
    pub max_fuel: f32,
    /// Fuel burnt per metre.
    pub fuel_consume: f32,
    /// (item id, count) of the row's `fixMaterials`.
    pub fix_materials: Vec<(i32, i32)>,
    pub cannon: Option<MountedWeapon>,
    pub machine_gun: Option<MountedWeapon>,
    pub weapons: Vec<MountedWeapon>,
}

impl VehicleCombatSpec {
    /// The chassis values of a `cfg.VehicleCfg` row, without weapons.
    pub(crate) fn chassis(row: &VehicleCfgEntry) -> Self {
        Self {
            cfg_id: row.id,
            max_hp: row.max_hp.round().max(1.0) as u32,
            max_fuel: row.max_fuel,
            fuel_consume: row.fuel_consume,
            fix_materials: row
                .fix_materials
                .iter()
                .filter(|material| material.need_num > 0)
                .map(|material| (material.item_id, material.need_num))
                .collect(),
            ..Self::default()
        }
    }

    /// What a repair spends. A row without materials would repair for free, so it has none. [designed]
    pub fn repair_cost(&self) -> Option<&[(i32, i32)]> {
        (!self.fix_materials.is_empty()).then_some(self.fix_materials.as_slice())
    }

    pub fn primary(&self) -> Option<&MountedWeapon> {
        self.cannon.as_ref().or_else(|| self.weapons.first())
    }

    pub fn secondary(&self) -> Option<&MountedWeapon> {
        self.machine_gun
            .as_ref()
            .or_else(|| self.weapons.get(1))
    }
}

/// World-boss combat values from `HelicopterMonsterCfg`/`TankMonsterCfg`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct BossCombatSpec {
    pub cfg_id: i32,
    pub max_hp: u32,
    pub alert_radius: f32,
    pub fire_radius: f32,
    pub fire_offset: Vec3,
    pub machine_gun: Option<MountedWeapon>,
    pub bazooka: Option<MountedWeapon>,
    pub machine_gun_rotate_speed: f32,
}

impl BossCombatSpec {
    pub fn machine_gun_damage(&self) -> u16 {
        self.machine_gun
            .as_ref()
            .map_or(0, MountedWeapon::damage)
    }

    pub fn bazooka_damage(&self) -> u16 {
        self.bazooka.as_ref().map_or(0, MountedWeapon::damage)
    }

    pub fn machine_gun_cooldown(&self) -> f32 {
        self.machine_gun
            .as_ref()
            .map_or(0.08, MountedWeapon::cooldown_secs)
    }

    pub fn bazooka_cooldown(&self) -> f32 {
        self.bazooka
            .as_ref()
            .map_or(1.5, MountedWeapon::cooldown_secs)
    }

    #[allow(dead_code)]
    pub fn attack_cooldown(&self) -> f32 {
        self.machine_gun
            .as_ref()
            .map_or(1.5, MountedWeapon::cooldown_secs)
    }

    /// Longest native gun range of either boss mount. `fireRadius` in the
    /// monster tables is a spawn/leash value, not the weapon reach.
    pub fn attack_range(&self) -> f32 {
        [self.machine_gun.as_ref(), self.bazooka.as_ref()]
            .into_iter()
            .flatten()
            .map(MountedWeapon::range_m)
            .fold(0.0, f32::max)
    }
}

/// Shared cfg catalog for player vehicles and world bosses.
#[derive(Debug, Clone, Default, Resource)]
pub struct VehicleCombatTable {
    /// Keyed by `cfg.VehicleCfg` id.
    vehicles: HashMap<i32, VehicleCombatSpec>,
    /// Keyed by the monster row: the ids of the three boss tables overlap.
    bosses: HashMap<MonsterRef, BossCombatSpec>,
}

impl VehicleCombatTable {
    pub fn from_config_dir(dir: &Path) -> Result<Self, String> {
        let gun_stats = GunStatsTable::load_from_config_dir(dir)?;
        let guns = load_rows::<GunCfgEntry>(dir, "cfg.GunCfg.json")?;
        let throws = load_rows::<ThrowCfgEntry>(dir, "cfg.ThrowCfg.json")?;
        let tanks = load_rows::<TankCfgEntry>(dir, "cfg.TankCfg.json")?;
        let vehicle_weapons =
            load_rows::<VehicleWeaponCfgEntry>(dir, "cfg.VehicleWeaponCfg.json")?;
        let tables = GameTables::for_dir(dir);
        // A catalog without these tables is refused, as for the files read above.
        for file in [
            "cfg.VehicleCfg.json",
            "cfg.HelicopterMonsterCfg.json",
            "cfg.TankMonsterCfg.json",
            "cfg.PortBossMonsterCfg.json",
        ] {
            if let Some(warning) = tables.warnings.iter().find(|w| w.starts_with(file)) {
                return Err(warning.clone());
            }
        }
        let helicopters = &tables.helicopter_monsters;
        let tanks_boss = &tables.tank_monsters;
        let port_bosses = &tables.port_boss_monsters;

        let vehicle_weapons_by_vehicle = group_vehicle_weapons(&vehicle_weapons);
        let mut vehicle_specs = HashMap::new();
        for row in &tables.vehicles {
            let mut spec = VehicleCombatSpec::chassis(row);
            let cfg_id = row.id;

            if let Some(tank) = tanks.iter().find(|cfg| cfg.id == cfg_id) {
                spec.cannon = mounted(&gun_stats, tank.turret_id);
                spec.machine_gun = mounted(&gun_stats, tank.gun_id);
            }
            if let Some(entries) = vehicle_weapons_by_vehicle.get(&cfg_id) {
                for entry in entries {
                    if let Some(weapon) = mounted(&gun_stats, entry.weapon_id) {
                        spec.weapons.push(weapon);
                    }
                }
            }
            vehicle_specs.insert(cfg_id, spec);
        }

        let mut bosses = HashMap::new();
        for cfg in helicopters {
            bosses.insert(
                MonsterRef { table: HELICOPTER_MONSTER_TABLE, id: cfg.id },
                boss_spec(
                    cfg.id,
                    cfg.hp,
                    cfg.alert_radius,
                    cfg.fire_radius,
                    Vec3::new(cfg.fire_pos_x, cfg.fire_pos_y, cfg.fire_pos_z),
                    cfg.gun_id,
                    cfg.bazooka_gun_id,
                    0.0,
                    &gun_stats,
                    &guns,
                    &throws,
                ),
            );
        }
        for cfg in tanks_boss {
            bosses.insert(
                MonsterRef { table: TANK_MONSTER_TABLE, id: cfg.id },
                boss_spec(
                    cfg.id,
                    cfg.hp,
                    cfg.alert_radius,
                    cfg.fire_radius,
                    Vec3::new(cfg.fire_pos_x, cfg.fire_pos_y, cfg.fire_pos_z),
                    cfg.gun_id,
                    cfg.bazooka_gun_id,
                    cfg.machine_gun_rotate_speed,
                    &gun_stats,
                    &guns,
                    &throws,
                ),
            );
        }
        // The harbor mech has no `GunCfg` row for its laser (only `BulletCfg`/
        // `ThrowCfg`), so resolve that mount straight from the throw row.
        for cfg in port_bosses {
            let mut spec = BossCombatSpec {
                cfg_id: cfg.id,
                max_hp: cfg.hp.max(1) as u32,
                alert_radius: cfg.attack_range.max(1.0),
                fire_radius: cfg.attack_range.max(1.0),
                fire_offset: Vec3::ZERO,
                machine_gun: mounted(&gun_stats, cfg.gun_id_jiqiang),
                bazooka: throw_mounted(
                    &throws,
                    cfg.gun_id_laser,
                    cfg.attack_range.max(1.0),
                    (cfg.laser_storage_time.max(50) as f32 * 0.001).clamp(0.05, 8.0),
                ),
                machine_gun_rotate_speed: cfg.rotation_speed.max(1) as f32,
            }
            .with_native_damage(&guns, &throws);
            if let Some(weapon) = spec.machine_gun.as_mut() {
                weapon.stats.range_m = weapon.stats.range_m.max(cfg.attack_range);
            }
            bosses.insert(MonsterRef { table: PORT_BOSS_MONSTER_TABLE, id: cfg.id }, spec);
        }

        Ok(Self {
            vehicles: vehicle_specs,
            bosses,
        })
    }

    pub fn vehicle(&self, cfg_id: i32) -> Option<&VehicleCombatSpec> {
        self.vehicles.get(&cfg_id)
    }

    pub(crate) fn boss(&self, monster: MonsterRef) -> Option<&BossCombatSpec> {
        self.bosses.get(&monster)
    }
}

fn group_vehicle_weapons(
    rows: &[VehicleWeaponCfgEntry],
) -> HashMap<i32, Vec<&VehicleWeaponCfgEntry>> {
    let mut grouped: HashMap<i32, Vec<&VehicleWeaponCfgEntry>> = HashMap::new();
    for row in rows {
        grouped.entry(row.vehicle_id).or_default().push(row);
    }
    for entries in grouped.values_mut() {
        entries.sort_by_key(|entry| entry.id);
    }
    grouped
}

fn mounted(table: &GunStatsTable, gun_id: i32) -> Option<MountedWeapon> {
    table.get(gun_id).cloned().map(|stats| MountedWeapon { gun_id, stats })
}

fn throw_mounted(
    throws: &[ThrowCfgEntry],
    throw_id: i32,
    range_m: f32,
    cooldown_secs: f32,
) -> Option<MountedWeapon> {
    let throw = throws.iter().find(|throw| throw.id == throw_id)?;
    let damage = throw.damage.clamp(1, i32::from(u16::MAX)) as u16;
    let mut stats = GunStats {
        id: throw_id,
        base_damage: damage,
        splash_damage: damage,
        splash_radius: throw.radius.max(0.0),
        range_m: range_m.max(1.0),
        fire_interval: cooldown_secs.max(0.02),
        auto_fire_interval: cooldown_secs.max(0.02),
        is_explosive: true,
        // [designed] A `ThrowCfg` row names no drop.
        bullet_down: true,
        gravity: 4.5,
        primary_bullet_id: throw_id,
        ..GunStats::default()
    };
    stats.bullet_speed = (throw.speed as f32).max(1.0);
    stats.tracer_speed = stats.bullet_speed;
    Some(MountedWeapon {
        gun_id: throw_id,
        stats,
    })
}

fn boss_spec(
    cfg_id: i32,
    hp: i32,
    alert_radius: f32,
    fire_radius: f32,
    fire_offset: Vec3,
    gun_id: i32,
    bazooka_gun_id: i32,
    machine_gun_rotate_speed: f32,
    table: &GunStatsTable,
    guns: &[GunCfgEntry],
    throws: &[ThrowCfgEntry],
) -> BossCombatSpec {
    let machine_gun = mounted(table, gun_id);
    let bazooka = mounted(table, bazooka_gun_id);
    BossCombatSpec {
        cfg_id,
        max_hp: hp.max(1) as u32,
        alert_radius,
        fire_radius,
        fire_offset,
        machine_gun,
        bazooka,
        machine_gun_rotate_speed,
    }
    .with_native_damage(guns, throws)
}

impl BossCombatSpec {
    fn with_native_damage(mut self, guns: &[GunCfgEntry], throws: &[ThrowCfgEntry]) -> Self {
        if let Some(weapon) = self.machine_gun.as_mut()
            && let Some(cfg) = guns.iter().find(|cfg| cfg.id == weapon.gun_id)
        {
            weapon.stats.base_damage = projectile_damage_from_cfg(cfg, throws);
        }
        if let Some(weapon) = self.bazooka.as_mut()
            && let Some(cfg) = guns.iter().find(|cfg| cfg.id == weapon.gun_id)
        {
            weapon.stats.base_damage = projectile_damage_from_cfg(cfg, throws);
        }
        self
    }
}

fn load_rows<T: DeserializeOwned + Default>(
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

/// Yaw and elevation toward a world-space target.
pub fn aim_yaw_pitch(origin: Vec3, target: Vec3, parent_yaw: f32) -> (f32, f32) {
    let delta = target - origin;
    let horizontal = delta.x.hypot(delta.z);
    let world_yaw = delta.x.atan2(delta.z);
    let relative_yaw = wrap_angle(world_yaw - parent_yaw);
    let pitch = delta.y.atan2(horizontal.max(1e-5));
    (relative_yaw, pitch)
}

pub fn wrap_angle(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

pub fn approach_angle(current: f32, target: f32, max_step: f32) -> f32 {
    current + wrap_angle(target - current).clamp(-max_step, max_step)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::ids::monster_ref;
    use crate::world_physics::{EnemyKind, ReplicatedVehicle, VehicleKind};

    fn cfg_dir() -> std::path::PathBuf {
        crate::config::resolve_assets_root().join("config")
    }

    #[test]
    fn native_vehicle_and_boss_rows_resolve() {
        let table = VehicleCombatTable::from_config_dir(&cfg_dir()).unwrap();

        let tank = table.vehicle(VehicleKind::ArmoredTank.vehicle_cfg_id()).unwrap();
        assert_eq!(tank.cannon.as_ref().unwrap().gun_id, 52905);
        assert_eq!(tank.machine_gun.as_ref().unwrap().gun_id, 52906);
        assert_eq!(tank.cannon.as_ref().unwrap().damage(), 2000);
        assert_eq!(tank.machine_gun.as_ref().unwrap().damage(), 95);
        assert!((tank.cannon.as_ref().unwrap().cooldown_secs() - 2.0).abs() < 1e-4);
        assert!((tank.machine_gun.as_ref().unwrap().cooldown_secs() - 0.14).abs() < 1e-4);

        let heli = table.vehicle(VehicleKind::GunshipHeli.vehicle_cfg_id()).unwrap();
        assert_eq!(heli.primary().unwrap().gun_id, 52922);
        assert_eq!(heli.secondary().unwrap().gun_id, 52923);
        assert_eq!(heli.primary().unwrap().damage(), 400);
        assert_eq!(heli.secondary().unwrap().damage(), 110);
        assert!((heli.primary().unwrap().cooldown_secs() - 3.5).abs() < 1e-4);
        assert!((heli.secondary().unwrap().cooldown_secs() - 0.08).abs() < 1e-4);

        let boss_heli = table.boss(monster_ref(EnemyKind::BossHelicopter)).unwrap();
        assert_eq!(boss_heli.machine_gun_damage(), 50);
        assert_eq!(boss_heli.bazooka_damage(), 400);
        assert_eq!(boss_heli.max_hp, 71500);

        let boss_tank = table.boss(monster_ref(EnemyKind::BossTank)).unwrap();
        assert_eq!(boss_tank.machine_gun_damage(), 40);
        assert_eq!(boss_tank.bazooka_damage(), 400);
        assert_eq!(boss_tank.max_hp, 110000);

        // Rows that share an id keep their own values.
        for (table_no, id, hp) in [
            (HELICOPTER_MONSTER_TABLE, 1001, 71_500),
            (TANK_MONSTER_TABLE, 1001, 71_500),
            (PORT_BOSS_MONSTER_TABLE, 3, 33_000),
        ] {
            assert_eq!(table.boss(MonsterRef { table: table_no, id }).unwrap().max_hp, hp);
        }
        let port_boss = table.boss(monster_ref(EnemyKind::PortBossMech)).unwrap();
        assert_eq!(port_boss.max_hp, 100000);
        assert_eq!(port_boss.machine_gun.as_ref().unwrap().gun_id, 52505);
        assert_eq!(port_boss.bazooka.as_ref().unwrap().gun_id, 52504);
        assert_eq!(port_boss.machine_gun_damage(), 110);
        assert_eq!(port_boss.bazooka_damage(), 70);
        assert!((port_boss.bazooka.as_ref().unwrap().cooldown_secs() - 0.65).abs() < 1e-4);
        assert!(port_boss.attack_range() >= 60.0);
    }

    #[test]
    fn vehicle_spec_matches_cfg() {
        use VehicleKind::*;
        let table = VehicleCombatTable::from_config_dir(&cfg_dir()).unwrap();
        let tables = GameTables::shared();
        let car: &[(i32, i32)] = &[(50030, 150), (50010, 120), (56008, 18), (50047, 18)];
        let heli: &[(i32, i32)] = &[(50030, 250), (50010, 145), (56008, 25), (50047, 25)];
        let tank: &[(i32, i32)] = &[(50008, 850), (50010, 125)];
        for (kind, cfg_id, max_hp, consume, fix) in [
            (OffroadJeep, 86001, 10_000, 0.017, car),
            (ArmoredTank, 86009, 40_000, 0.015, tank),
            (GunshipHeli, 86214, 12_000, 0.025, heli),
            (CustomShopTank, 86013, 40_000, 0.015, tank),
            (Speedboat, 86101, 9000, 0.017, car),
            (WoodenBoat, 86100, 9000, 0.017, car),
            (CargoTruck, 86027, 10_000, 0.017, car),
            (HuracanSportsCar, 86049, 9000, 0.015, car),
        ] {
            let spec = table.vehicle(kind.vehicle_cfg_id()).unwrap();
            assert_eq!(
                (spec.cfg_id, spec.max_hp, spec.max_fuel, spec.repair_cost()),
                (cfg_id, max_hp, 1000.0, Some(fix)),
                "{kind:?}"
            );
            assert!((spec.fuel_consume - consume).abs() < 1e-6, "{kind:?}");
            let vehicle = ReplicatedVehicle::spawn(&tables, 1, cfg_id, Vec3::ZERO, 0.0).unwrap();
            assert_eq!(
                (vehicle.hp, vehicle.max_hp, vehicle.fuel, vehicle.max_fuel, vehicle.fuel_consume),
                (max_hp, max_hp, 1000.0, 1000.0, spec.fuel_consume),
                "{kind:?}"
            );
        }
        assert_eq!(VehicleCombatSpec::default().repair_cost(), None);
    }

    #[test]
    fn aim_pitch_tracks_targets_above_and_below() {
        let origin = Vec3::ZERO;
        let (_, up) = aim_yaw_pitch(origin, Vec3::new(0.0, 10.0, 10.0), 0.0);
        let (_, flat) = aim_yaw_pitch(origin, Vec3::new(0.0, 0.0, 10.0), 0.0);
        let (_, down) = aim_yaw_pitch(origin, Vec3::new(0.0, -10.0, 10.0), 0.0);
        assert!(up > 0.7);
        assert!(flat.abs() < 1e-5);
        assert!(down < -0.7);
    }
}
