//! `MonsterController` + the four monster cfg tables and `cfg.ChangeIconCfg`: the values of each
//! monster row, patrol/warn/chase/attack/escape/return-home AI states and boss HUD icon lookup.

use std::collections::HashMap;

use crate::config::{GameConfigs, MonsterCfgEntry, resolve_ui_icon_path};
use crate::gun_stats::{projectile_damage_from_cfg, scaled_damage};
use crate::sim::ids::{
    HELICOPTER_MONSTER_TABLE, MONSTER_TABLE, MonsterRef, PORT_BOSS_MONSTER_TABLE,
    TANK_MONSTER_TABLE,
};
use crate::sim::tables::GameTables;

/// Full `MonsterController` AI finite state machine aligned with Unity C# controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonsterAiState {
    #[default]
    Idle,
    Patrol,
    Warn,
    Chase,
    Attack,
    Escape,
    ReturnHome,
    Dead,
}

/// [designed] Values for a MonsterCfg row that has 0 or less in the field.
const FALLBACK_WALK_SPEED: f32 = 0.8;
const FALLBACK_RUN_SPEED: f32 = 2.0;
const FALLBACK_ROTATE_SPEED: f32 = 15.0;
const FALLBACK_DEFENCE_RANGE: f32 = 24.0;
const FALLBACK_FOLLOW_RANGE: f32 = 55.0;
const FALLBACK_FREE_MOVE_RANGE: f32 = 10.0;
const FALLBACK_ATTACK_RANGE: f32 = 2.5;
const FALLBACK_COOLDOWN_SECS: f32 = 1.45;

/// [designed] Damage of a MonsterCfg row without weapon ids, among them 1000 and 1004.
const INFECTED_DAMAGE: u16 = 10;
const ARMORED_INFECTED_DAMAGE: u16 = 12;

/// [designed] What the three boss tables lack.
///
/// Their `alertRadius` (10) is not the distance at which a boss notices a player: in the original it
/// is the square of the HUD warning (`HelicopterMine.NeedShowAlert`, `TankMine.NeedShowAlert`, dump
/// un01c). No reader of `fireRadius` (6.5) was found there. So neither is used here.
struct BossDesign {
    walk_speed: f32,
    run_speed: f32,
    patrol_speed: f32,
    defence_range: f32,
    follow_range: f32,
    free_move_range: f32,
    attack_range: f32,
    attack_cooldown_secs: f32,
    /// Damage of one hit if the boss has no weapon.
    damage: u16,
}

const HELICOPTER_DESIGN: BossDesign = BossDesign {
    walk_speed: 6.525,
    run_speed: 14.5,
    patrol_speed: 13.775,
    defence_range: 68.0,
    follow_range: 112.2,
    free_move_range: 30.0,
    attack_range: 48.0,
    attack_cooldown_secs: 1.35,
    damage: 16,
};

const TANK_DESIGN: BossDesign = BossDesign {
    walk_speed: 2.79,
    run_speed: 6.2,
    patrol_speed: 4.03,
    defence_range: 54.0,
    follow_range: 89.1,
    free_move_range: 30.0,
    attack_range: 42.0,
    attack_cooldown_secs: 1.35,
    damage: 22,
};

/// The two ranges are replaced by `PortBossMonsterCfg.attackRange` when the row has one.
const PORT_BOSS_DESIGN: BossDesign = BossDesign {
    walk_speed: 1.8,
    run_speed: 6.3,
    patrol_speed: 1.8,
    defence_range: 36.0,
    follow_range: 50.0,
    free_move_range: 10.0,
    attack_range: 22.0,
    attack_cooldown_secs: 2.1,
    damage: 18,
};

/// The server values of one row of one of the four monster tables.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct MonsterSpec {
    pub name: String,
    pub walk_speed: f32,
    pub run_speed: f32,
    /// Speed on the idle circle round home.
    pub patrol_speed: f32,
    pub rotate_speed: f32,
    pub defence_range: f32,
    pub follow_range: f32,
    pub free_move_range: f32,
    pub attack_range: f32,
    pub attack_cooldown_secs: f32,
    /// Damage of one hit when no boss weapon fires.
    pub damage: u16,
    pub escape_below_hp_frac: f32,
    pub can_move: bool,
    pub can_attack_player_building: bool,
}

/// HP of the row; `None` without a row.
pub(crate) fn monster_hp(monster: MonsterRef, tables: &GameTables) -> Option<u32> {
    let id = monster.id;
    let hp = match monster.table {
        MONSTER_TABLE => tables.monsters.iter().find(|row| row.id == id)?.hp,
        HELICOPTER_MONSTER_TABLE => tables.helicopter_monsters.iter().find(|row| row.id == id)?.hp,
        TANK_MONSTER_TABLE => tables.tank_monsters.iter().find(|row| row.id == id)?.hp,
        PORT_BOSS_MONSTER_TABLE => tables.port_boss_monsters.iter().find(|row| row.id == id)?.hp,
        _ => return None,
    };
    Some(hp.max(1) as u32)
}

/// The cfg value, or the fallback where cfg has 0 or less.
fn or_fallback(value: f32, fallback: f32) -> f32 {
    if value > 0.0 { value } else { fallback }
}

/// Damage of one hit of a MonsterCfg row. The server formula is unknown; both links are inferred:
/// `nearWeaponId` to `CloseWeaponCfg.baseDamage`, else `weaponId` to the gun's damage times the
/// `roleDamageFactor` of `bulletId`. A gun without a damage of its own hits with the
/// `ThrowCfg` damage of the row's round, which may not be the gun's first.
fn cfg_damage(row: &MonsterCfgEntry, tables: &GameTables) -> u16 {
    if let Some(weapon) = tables.close_weapons.iter().find(|weapon| weapon.id == row.near_weapon_id)
        && weapon.base_damage > 0
    {
        return weapon.base_damage.min(i32::from(u16::MAX)) as u16;
    }
    if let Some(gun) = tables.guns.iter().find(|gun| gun.id == row.weapon_id) {
        let role = tables
            .bullets
            .iter()
            .find(|bullet| bullet.id == row.bullet_id)
            .map_or(1.0, |bullet| bullet.role_damage_factor);
        let round = tables.throws.iter().find(|throw| throw.id == row.bullet_id);
        let base = match round {
            Some(round) if gun.factors.get(33).is_none_or(|&direct| direct.round() <= 1.0) => {
                round.damage.clamp(1, i32::from(u16::MAX)) as u16
            }
            _ => projectile_damage_from_cfg(gun, &tables.throws),
        };
        return scaled_damage(base, role, 1.0);
    }
    if row.id == 1004 {
        ARMORED_INFECTED_DAMAGE
    } else {
        INFECTED_DAMAGE
    }
}

impl MonsterSpec {
    /// The spec of a row; `None` without a row.
    pub(crate) fn from_tables(monster: MonsterRef, tables: &GameTables) -> Option<Self> {
        let id = monster.id;
        match monster.table {
            MONSTER_TABLE => tables
                .monsters
                .iter()
                .find(|row| row.id == id)
                .map(|row| Self::from_monster_row(row, tables)),
            HELICOPTER_MONSTER_TABLE => tables
                .helicopter_monsters
                .iter()
                .find(|row| row.id == id)
                .map(|row| Self::from_boss_design(&row.name, &HELICOPTER_DESIGN)),
            TANK_MONSTER_TABLE => tables
                .tank_monsters
                .iter()
                .find(|row| row.id == id)
                .map(|row| Self::from_boss_design(&row.name, &TANK_DESIGN)),
            PORT_BOSS_MONSTER_TABLE => tables.port_boss_monsters.iter().find(|row| row.id == id).map(|row| {
                let mut spec = Self::from_boss_design(&row.name, &PORT_BOSS_DESIGN);
                if row.attack_range > 0.0 {
                    spec.attack_range = row.attack_range;
                    spec.defence_range = row.attack_range;
                }
                spec.rotate_speed = or_fallback(row.rotation_speed as f32, spec.rotate_speed);
                spec
            }),
            _ => None,
        }
    }

    fn from_monster_row(row: &MonsterCfgEntry, tables: &GameTables) -> Self {
        let walk_speed = or_fallback(row.walk_speed, FALLBACK_WALK_SPEED);
        Self {
            name: row.name.clone(),
            walk_speed,
            run_speed: or_fallback(row.run_speed, FALLBACK_RUN_SPEED),
            patrol_speed: walk_speed,
            rotate_speed: or_fallback(row.rotate_speed, FALLBACK_ROTATE_SPEED),
            defence_range: or_fallback(row.defence_range, FALLBACK_DEFENCE_RANGE),
            follow_range: or_fallback(row.follow_range, FALLBACK_FOLLOW_RANGE),
            free_move_range: or_fallback(row.free_move_range, FALLBACK_FREE_MOVE_RANGE),
            attack_range: or_fallback(row.attack_range, FALLBACK_ATTACK_RANGE),
            // `attackSpaceTime` is in milliseconds.
            attack_cooldown_secs: or_fallback(row.attack_space_time / 1000.0, FALLBACK_COOLDOWN_SECS),
            damage: cfg_damage(row, tables),
            escape_below_hp_frac: (row.escape_below_hp_percent / 100.0).clamp(0.0, 0.8),
            can_move: row.can_move,
            can_attack_player_building: row.can_attack_player_building,
        }
    }

    fn from_boss_design(name: &str, design: &BossDesign) -> Self {
        Self {
            name: name.to_owned(),
            walk_speed: design.walk_speed,
            run_speed: design.run_speed,
            patrol_speed: design.patrol_speed,
            rotate_speed: 30.0,
            defence_range: design.defence_range,
            follow_range: design.follow_range,
            free_move_range: design.free_move_range,
            attack_range: design.attack_range,
            attack_cooldown_secs: design.attack_cooldown_secs,
            damage: design.damage,
            escape_below_hp_frac: 0.0,
            can_move: true,
            can_attack_player_building: true,
        }
    }

    /// Evaluates the AI state machine for an enemy given target/home distances and current HP.
    pub fn evaluate_state(
        &self,
        hp: u32,
        max_hp: u32,
        nearest_target_dist: Option<f32>,
        dist_from_home: f32,
        should_patrol: bool,
    ) -> MonsterAiState {
        if hp == 0 {
            return MonsterAiState::Dead;
        }
        let hp_frac = hp as f32 / max_hp.max(1) as f32;
        if self.escape_below_hp_frac > 0.0
            && hp_frac <= self.escape_below_hp_frac
            && nearest_target_dist.is_some()
        {
            return MonsterAiState::Escape;
        }
        if dist_from_home > self.follow_range {
            return MonsterAiState::ReturnHome;
        }
        if let Some(d) = nearest_target_dist {
            if d <= self.attack_range {
                return MonsterAiState::Attack;
            }
            if d <= self.defence_range {
                return MonsterAiState::Chase;
            }
            if d <= self.defence_range * 1.25 {
                return MonsterAiState::Warn;
            }
        }
        if should_patrol && self.can_move {
            MonsterAiState::Patrol
        } else {
            MonsterAiState::Idle
        }
    }
}

/// HUD head icon of a monster (`ChangeIconCfg` -> `MonsterCfg.headIcon`).
pub(crate) fn head_icon_asset(monster: MonsterRef, configs: &GameConfigs) -> String {
    let row_id = match monster.table {
        MONSTER_TABLE => monster.id,
        // [designed] The boss tables have no icon; the port boss borrows the zombie chief's.
        PORT_BOSS_MONSTER_TABLE => 41008,
        _ => return "ui/BattleMapPanel_icon_monster.png".to_owned(),
    };
    configs
        .changed_monster_head_icon(row_id)
        .or_else(|| {
            configs.monster_cfgs.iter().find(|row| row.id == row_id).map(|row| row.head_icon.as_str())
        })
        .and_then(resolve_ui_icon_path)
        .unwrap_or_else(|| "ui/head_k_sangshi.png".to_owned())
}

/// The specs of every row, for `ServerWorld::step_enemies`.
#[derive(Clone, Debug)]
pub struct MonsterSpecTable {
    by_ref: HashMap<MonsterRef, MonsterSpec>,
}

impl MonsterSpecTable {
    pub(crate) fn from_tables(tables: &GameTables) -> Self {
        let rows = |table: u8, ids: Vec<i32>| ids.into_iter().map(move |id| MonsterRef { table, id });
        let by_ref = rows(MONSTER_TABLE, tables.monsters.iter().map(|row| row.id).collect())
            .chain(rows(HELICOPTER_MONSTER_TABLE, tables.helicopter_monsters.iter().map(|row| row.id).collect()))
            .chain(rows(TANK_MONSTER_TABLE, tables.tank_monsters.iter().map(|row| row.id).collect()))
            .chain(rows(PORT_BOSS_MONSTER_TABLE, tables.port_boss_monsters.iter().map(|row| row.id).collect()))
            .filter_map(|monster| Some((monster, MonsterSpec::from_tables(monster, tables)?)))
            .collect();
        Self { by_ref }
    }

    pub(crate) fn spec(&self, monster: MonsterRef) -> Option<&MonsterSpec> {
        self.by_ref.get(&monster)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::ids::monster_ref;
    use crate::world_physics::EnemyKind;

    #[test]
    fn monster_cfg_and_change_icon_cfg_resolve_accurately() {
        let configs = crate::config::load_small_configs_for_tests();
        assert!(configs.monster_cfgs.len() >= 400);
        assert_eq!(configs.changed_monster_head_icon(1), Some("head/head_guai_8"));

        let wolf = MonsterRef { table: MONSTER_TABLE, id: 2 };
        let mut wolf = MonsterSpec::from_tables(wolf, &GameTables::shared()).expect("Monster #2 must decode");
        assert!((wolf.attack_cooldown_secs - 1.8).abs() < 0.05);
        wolf.escape_below_hp_frac = 0.2;

        assert_eq!(wolf.evaluate_state(0, 100, Some(1.0), 0.0, true), MonsterAiState::Dead);
        assert_eq!(
            wolf.evaluate_state(15, 100, Some(6.0), 5.0, true),
            MonsterAiState::Escape
        );
        assert_eq!(
            wolf.evaluate_state(100, 100, Some(1.5), 5.0, true),
            MonsterAiState::Attack
        );
        assert_eq!(
            wolf.evaluate_state(100, 100, Some(10.0), 5.0, true),
            MonsterAiState::Chase
        );
        assert_eq!(
            wolf.evaluate_state(100, 100, Some(10.0), 120.0, true),
            MonsterAiState::ReturnHome
        );

        let boss_icon = head_icon_asset(monster_ref(EnemyKind::PortBossMech), &configs);
        assert!(!boss_icon.is_empty());
    }
}
