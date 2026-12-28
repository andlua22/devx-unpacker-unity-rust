//! Typed combat constants from the native `cfg.ConstsBs` table.
//!
//! The original BattleServer and the client share these values, so this module is free of
//! Bevy resources and can be used by both the renderer and the headless server.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use crate::config::DecodedOcFile;

/// Bit set in `WorldOp::param_a` when the hit came from an explosive splash.
pub const HIT_FLAG_SPLASH: u8 = 0x80;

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

/// Body zones used by `Bullet*DamageFactor` constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HitZone {
    Torso = 0,
    Head = 1,
    Arm = 2,
    Leg = 3,
    LowArm = 4,
    LowLeg = 5,
    Shield = 6,
}

impl HitZone {
    pub fn wire(self) -> u8 {
        self as u8
    }

    pub fn from_wire(raw: u8) -> Self {
        match raw & !HIT_FLAG_SPLASH {
            1 => Self::Head,
            2 => Self::Arm,
            3 => Self::Leg,
            4 => Self::LowArm,
            5 => Self::LowLeg,
            6 => Self::Shield,
            _ => Self::Torso,
        }
    }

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

    pub fn body_part_damage_multiplier(&self, fraction: f32) -> (HitZone, f32) {
        let zone = HitZone::from_body_fraction(fraction);
        (zone, self.zone_damage_factor(zone))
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
        assert!((consts.bullet_head_damage_factor - 1.5).abs() < 1e-6);
        assert!((consts.bullet_body_damage_factor - 1.0).abs() < 1e-6);
        assert!((consts.bullet_leg_damage_factor - 0.7).abs() < 1e-6);
        assert_eq!(HitZone::from_body_fraction(0.9), HitZone::Head);
        assert_eq!(HitZone::from_body_fraction(0.5), HitZone::Torso);
        assert_eq!(HitZone::from_body_fraction(0.1), HitZone::Leg);
        assert_eq!(
            HitZone::from_wire(HIT_FLAG_SPLASH | HitZone::Torso.wire()),
            HitZone::Torso
        );
    }
}
