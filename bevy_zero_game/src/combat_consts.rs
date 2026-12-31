//! Typed combat constants from the native `cfg.ConstsBs` table.
//!
//! The original BattleServer and the client share these values, so this module is free of
//! Bevy resources and can be used by both the renderer and the headless server.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use crate::config::DecodedOcFile;

/// [designed] Body-zone factors of a melee hit on a player. `ConstsBs` has no
/// melee zone key, so these copy the `Bullet*DamageFactor` values; tune them here.
pub const MELEE_HEAD_FACTOR: f32 = 1.5;
pub const MELEE_BODY_FACTOR: f32 = 1.0;
pub const MELEE_LEG_FACTOR: f32 = 0.7;

/// The melee factor of a zone; an arm counts as the body, a lower leg as a leg.
pub fn melee_zone_factor(zone: HitZone) -> f32 {
    match zone {
        HitZone::Head => MELEE_HEAD_FACTOR,
        HitZone::Leg | HitZone::LowLeg => MELEE_LEG_FACTOR,
        HitZone::Torso | HitZone::Arm | HitZone::LowArm | HitZone::Shield => MELEE_BODY_FACTOR,
    }
}

/// Body zones used by `Bullet*DamageFactor` constants. The server picks one from the
/// height of the hit, which yields only the head, the torso and a leg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "cfg has a factor for the arms and the shield too")]
pub enum HitZone {
    Torso,
    Head,
    Arm,
    Leg,
    LowArm,
    LowLeg,
    Shield,
}

impl HitZone {
    /// The local hitbox currently distinguishes head, torso and limbs; limbs use the native leg
    /// factor because it is shared by the original `BulletArmDamageFactor`/`BulletLegDamageFactor`.
    pub fn from_body_fraction(fraction: f32) -> Self {
        if !fraction.is_finite() {
            return Self::Torso;
        }
        if fraction >= 0.74 {
            Self::Head
        } else if fraction >= 0.36 {
            Self::Torso
        } else {
            Self::Leg
        }
    }
}

/// Shared subset of `cfg.ConstsBs.oc` used by combat on the client and the BattleServer.
#[derive(Debug, Clone, PartialEq)]
pub struct CombatConsts {
    pub hp_player: u16,
    pub ep_player: i32,
    pub bullet_head_damage_factor: f32,
    pub bullet_body_damage_factor: f32,
    pub bullet_arm_damage_factor: f32,
    pub bullet_leg_damage_factor: f32,
    pub bullet_low_arm_damage_factor: f32,
    pub bullet_low_leg_damage_factor: f32,
    pub bullet_shield_damage_factor: f32,
    pub vehicle_damage: f32,
    pub vehicle_damage1: f32,
    pub vehicle_damage2: f32,
    pub body_id_head: i32,
    pub shoot_consume_hunger: f32,
    pub shoot_consume_thirsty: f32,
    pub needs: NeedsConsts,
}

/// What `cfg.ConstsBs` says of hunger, thirst, air and warmth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NeedsConsts {
    pub hunger_start: f32,
    pub thirst_start: f32,
    pub hunger_max: f32,
    pub thirst_max: f32,
    /// Seconds for one point to go (`CONSUME_HUNGER_SPEED`); the unit is [inferred].
    pub hunger_secs: f32,
    pub thirst_secs: f32,
    /// [designed] Seconds for one HP to go with none left, from `CONSUME_HP_SPEED_WHEN_NO_*`.
    pub starve_secs: f32,
    pub parch_secs: f32,
    /// Hunger and thirst that one hit of gathering costs.
    pub cut_tree: [f32; 2],
    pub mine: [f32; 2],
    pub cut_plant: [f32; 2],
    pub drink_fresh: f32,
    pub drink_sea: f32,
    /// Air under water and how fast it goes and comes back, per second [inferred units].
    pub lung_max: f32,
    pub lung_use: f32,
    pub lung_gain: f32,
    /// HP a second without air [inferred unit].
    pub drown_hp: f32,
    /// Seconds between two gifts of warmth.
    pub heat_secs: f32,
}

impl Default for NeedsConsts {
    fn default() -> Self {
        Self {
            hunger_start: 100.0,
            thirst_start: 100.0,
            hunger_max: 500.0,
            thirst_max: 500.0,
            hunger_secs: 30.0,
            thirst_secs: 20.0,
            starve_secs: 15.0,
            parch_secs: 15.0,
            cut_tree: [0.2, 0.2],
            mine: [0.2, 0.2],
            cut_plant: [0.2, 0.2],
            drink_fresh: 500.0,
            drink_sea: 10.0,
            lung_max: 100.0,
            lung_use: 2.8,
            lung_gain: 20.0,
            drown_hp: 10.0,
            heat_secs: 60.0,
        }
    }
}

impl NeedsConsts {
    fn from_values(values: &HashMap<String, Value>) -> Self {
        let default = Self::default();
        let value = |key: &str, fallback: f32| float_value(values, key, fallback);
        // A speed or a maximum of zero would divide by zero.
        let above = |key, fallback| Some(value(key, fallback)).filter(|read| *read > 0.0).unwrap_or(fallback);
        let pair = |act: &str, [hunger, thirst]: [f32; 2]| [
            value(&format!("{act}_CONSUME_HUNGER"), hunger),
            value(&format!("{act}_CONSUME_THIRSTY"), thirst),
        ];
        Self {
            hunger_start: value("DEFAULT_HUNGER", default.hunger_start),
            thirst_start: value("DEFAULT_Thirsty", default.thirst_start),
            hunger_max: above("MAX_HUNGER", default.hunger_max),
            thirst_max: above("MAX_Thirsty", default.thirst_max),
            hunger_secs: above("CONSUME_HUNGER_SPEED", default.hunger_secs),
            thirst_secs: above("CONSUME_THIRSTY_SPEED", default.thirst_secs),
            starve_secs: above("CONSUME_HP_SPEED_WHEN_NO_HUNGER", default.starve_secs),
            parch_secs: above("CONSUME_HP_SPEED_WHEN_NO_THIRSTY", default.parch_secs),
            cut_tree: pair("CUT_TREE", default.cut_tree),
            mine: pair("MINE", default.mine),
            cut_plant: pair("CUT_PLANT", default.cut_plant),
            drink_fresh: value("RESTORE_THIRSTY_DRINK_FRESH_WATER", default.drink_fresh),
            drink_sea: value("REDUCE_THIRSTY_DRINK_SEA_WATER", default.drink_sea),
            lung_max: above("MAX_LUNG_VOLUME", default.lung_max),
            lung_use: value("UNDER_WATER_REDUCE_LUNG_VOLUME", default.lung_use),
            lung_gain: value("ABOVE_WATER_ADD_LUNG_VOLUME", default.lung_gain),
            drown_hp: above("REDUCE_HP_WHEN_LUNG_VOLUME_IS_ZERO", default.drown_hp),
            heat_secs: above("HEAT_RECOVERY_TIME", default.heat_secs * 1000.0) / 1000.0,
        }
    }
}

impl Default for CombatConsts {
    fn default() -> Self {
        Self {
            hp_player: 100,
            ep_player: 10_000,
            bullet_head_damage_factor: 1.5,
            bullet_body_damage_factor: 1.0,
            bullet_arm_damage_factor: 0.7,
            bullet_leg_damage_factor: 0.7,
            bullet_low_arm_damage_factor: 0.5,
            bullet_low_leg_damage_factor: 0.5,
            bullet_shield_damage_factor: 0.75,
            vehicle_damage: 2.5,
            vehicle_damage1: 0.35,
            vehicle_damage2: 1.0,
            body_id_head: 9,
            shoot_consume_hunger: 0.1,
            shoot_consume_thirsty: 0.1,
            needs: NeedsConsts::default(),
        }
    }
}

impl CombatConsts {
    pub fn from_values(values: &HashMap<String, Value>) -> Self {
        let default = Self::default();
        Self {
            hp_player: int_value(values, "HpPlayer", i32::from(default.hp_player))
                .clamp(1, i32::from(u16::MAX)) as u16,
            ep_player: int_value(values, "EpPlayer", default.ep_player).max(0),
            bullet_head_damage_factor: float_value(
                values,
                "BulletHeadDamageFactor",
                default.bullet_head_damage_factor,
            ),
            bullet_body_damage_factor: float_value(
                values,
                "BulletBodyDamageFactor",
                default.bullet_body_damage_factor,
            ),
            bullet_arm_damage_factor: float_value(
                values,
                "BulletArmDamageFactor",
                default.bullet_arm_damage_factor,
            ),
            bullet_leg_damage_factor: float_value(
                values,
                "BulletLegDamageFactor",
                default.bullet_leg_damage_factor,
            ),
            bullet_low_arm_damage_factor: float_value(
                values,
                "BulletLowArmDamageFactor",
                default.bullet_low_arm_damage_factor,
            ),
            bullet_low_leg_damage_factor: float_value(
                values,
                "BulletLowLegDamageFactor",
                default.bullet_low_leg_damage_factor,
            ),
            bullet_shield_damage_factor: float_value(
                values,
                "BulletShieldDamageFactor",
                default.bullet_shield_damage_factor,
            ),
            vehicle_damage: float_value(values, "VehicleDamage", default.vehicle_damage),
            vehicle_damage1: float_value(values, "VehicleDamage1", default.vehicle_damage1),
            vehicle_damage2: float_value(values, "VehicleDamage2", default.vehicle_damage2),
            body_id_head: int_value(values, "BODY_ID_HEAD", default.body_id_head),
            shoot_consume_hunger: float_value(
                values,
                "SHOOT_CONSUME_HUNGER",
                default.shoot_consume_hunger,
            ),
            shoot_consume_thirsty: float_value(
                values,
                "SHOOT_CONSUME_THIRSTY",
                default.shoot_consume_thirsty,
            ),
            needs: NeedsConsts::from_values(values),
        }
    }

    pub fn load_from_config_dir(dir: &Path) -> Result<Self, String> {
        let path = dir.join("cfg.ConstsBs.json");
        let raw =
            std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let decoded: DecodedOcFile<HashMap<String, Value>> =
            serde_json::from_str(&raw).map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(Self::from_values(
            decoded.records.first().unwrap_or(&HashMap::new()),
        ))
    }

    pub fn zone_damage_factor(&self, zone: HitZone) -> f32 {
        match zone {
            HitZone::Head => self.bullet_head_damage_factor,
            HitZone::Torso => self.bullet_body_damage_factor,
            HitZone::Arm => self.bullet_arm_damage_factor,
            HitZone::Leg => self.bullet_leg_damage_factor,
            HitZone::LowArm => self.bullet_low_arm_damage_factor,
            HitZone::LowLeg => self.bullet_low_leg_damage_factor,
            HitZone::Shield => self.bullet_shield_damage_factor,
        }
        .max(0.0)
    }
}

fn float_value(values: &HashMap<String, Value>, key: &str, fallback: f32) -> f32 {
    values
        .get(key)
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(fallback)
}

fn int_value(values: &HashMap<String, Value>, key: &str, fallback: i32) -> i32 {
    values
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_consts_bs_drive_shared_body_part_damage() {
        let cfg_dir = crate::config::resolve_assets_root().join("config");
        let consts = CombatConsts::load_from_config_dir(&cfg_dir).unwrap();

        assert_eq!(consts.hp_player, 100);
        // The table agrees with what is assumed when it cannot be read.
        assert_eq!(consts.needs, NeedsConsts::default());
        assert!((consts.bullet_head_damage_factor - 1.5).abs() < 1e-6);
        assert!((consts.bullet_body_damage_factor - 1.0).abs() < 1e-6);
        assert!((consts.bullet_leg_damage_factor - 0.7).abs() < 1e-6);
        assert_eq!(HitZone::from_body_fraction(0.9), HitZone::Head);
        assert_eq!(HitZone::from_body_fraction(0.5), HitZone::Torso);
        assert_eq!(HitZone::from_body_fraction(0.1), HitZone::Leg);
    }
}
