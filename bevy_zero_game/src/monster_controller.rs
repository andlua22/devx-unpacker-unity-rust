//! `MonsterController` + `cfg.MonsterCfg` (421 records) & `cfg.ChangeIconCfg` integration:
//! config-driven patrol/warn/chase/attack/escape/return-home AI states and boss HUD icon lookup.

use std::collections::HashMap;

use crate::config::{GameConfigs, resolve_ui_icon_path};
use crate::world_physics::EnemyKind;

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

/// Config parameters normalized from `cfg.MonsterCfg.json` + `cfg.ChangeIconCfg.json`.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct MonsterSpec {
    pub cfg_id: i32,
    pub name: String,
    pub walk_speed: f32,
    pub run_speed: f32,
    pub rotate_speed: f32,
    pub defence_range: f32,
    pub follow_range: f32,
    pub free_move_range: f32,
    pub attack_range: f32,
    pub attack_cooldown_secs: f32,
    pub escape_below_hp_frac: f32,
    pub can_move: bool,
    pub can_attack_player_building: bool,
    pub head_icon_asset: Option<String>,
}

impl MonsterSpec {
    /// Normalizes `attackSpaceTime` (stored in milliseconds in `cfg.MonsterCfg` e.g. `1800.0`) to seconds.
    pub fn normalize_cooldown_secs(raw: f32) -> f32 {
        if raw > 20.0 {
            (raw / 1000.0).clamp(0.45, 8.0)
        } else if raw > 0.0 {
            raw.clamp(0.45, 8.0)
        } else {
            1.45
        }
    }

    pub fn from_cfg_id(cfg_id: i32, configs: &GameConfigs) -> Option<Self> {
        let entry = configs.monster_cfgs.iter().find(|m| m.id == cfg_id)?;
        let raw_icon = configs
            .changed_monster_head_icon(cfg_id)
            .unwrap_or(entry.head_icon.as_str());
        Some(Self {
            cfg_id,
            name: entry.name.clone(),
            walk_speed: entry.walk_speed.max(0.8),
            run_speed: entry.run_speed.max(entry.walk_speed).max(2.0),
            rotate_speed: entry.rotate_speed.max(15.0),
            defence_range: if entry.defence_range > 0.0 {
                entry.defence_range
            } else {
                24.0
            },
            follow_range: if entry.follow_range > 0.0 {
                entry.follow_range
            } else {
                55.0
            },
            free_move_range: entry.free_move_range.max(10.0),
            attack_range: if entry.attack_range > 0.0 {
                entry.attack_range
            } else {
                2.5
            },
            attack_cooldown_secs: Self::normalize_cooldown_secs(entry.attack_space_time),
            escape_below_hp_frac: (entry.escape_below_hp_percent / 100.0).clamp(0.0, 0.8),
            can_move: entry.can_move,
            can_attack_player_building: entry.can_attack_player_building,
            head_icon_asset: resolve_ui_icon_path(raw_icon),
        })
    }

    /// Maps a networked `EnemyKind` archetype to its authoritative `MonsterCfg` spec.
    pub fn for_enemy_kind(kind: EnemyKind, configs: &GameConfigs) -> Self {
        let cfg_id = match kind {
            EnemyKind::ZombieRunner => 2,
            EnemyKind::PortBrute => 3,
            EnemyKind::PortBossMech => 41008,
            EnemyKind::BossHelicopter => 10,
            EnemyKind::BossTank => 41008,
        };
        let base = Self::from_cfg_id(cfg_id, configs);
        match kind {
            EnemyKind::ZombieRunner => {
                let mut s = base.unwrap_or_else(|| Self::fallback_for(kind));
                s.run_speed = s.run_speed.clamp(4.4, 5.2);
                s.defence_range = s.defence_range.max(kind.aggro_radius());
                s.attack_range = kind.attack_range();
                s
            }
            EnemyKind::PortBrute => {
                let mut s = base.unwrap_or_else(|| Self::fallback_for(kind));
                s.run_speed = s.run_speed.clamp(4.2, 5.0);
                s.defence_range = s.defence_range.max(kind.aggro_radius());
                s.attack_range = kind.attack_range();
                s
            }
            EnemyKind::PortBossMech => {
                let mut s = base.unwrap_or_else(|| Self::fallback_for(kind));
                if let Some(cfg) = configs
                    .port_boss_cfgs
                    .iter()
                    .find(|cfg| cfg.id == 2)
                    .or_else(|| configs.port_boss_cfgs.first())
                {
                    s.name = cfg.name.clone();
                    s.attack_range = cfg.attack_range.max(kind.attack_range());
                    s.defence_range = s.defence_range.max(cfg.attack_range);
                    s.rotate_speed = (cfg.rotation_speed.max(1) as f32).max(15.0);
                }
                s.run_speed = s.run_speed.clamp(4.0, 6.8);
                s.defence_range = s.defence_range.max(kind.aggro_radius());
                s
            }
            EnemyKind::BossHelicopter | EnemyKind::BossTank => Self::fallback_for(kind),
        }
    }

    fn fallback_for(kind: EnemyKind) -> Self {
        Self {
            cfg_id: match kind {
                EnemyKind::ZombieRunner => 2,
                EnemyKind::PortBrute => 3,
                EnemyKind::PortBossMech => 41008,
                EnemyKind::BossHelicopter => 10,
                EnemyKind::BossTank => 41008,
            },
            name: kind.label().to_owned(),
            walk_speed: kind.move_speed() * 0.45,
            run_speed: kind.move_speed(),
            rotate_speed: 30.0,
            defence_range: kind.aggro_radius(),
            follow_range: (kind.aggro_radius() * 1.65).max(80.0),
            free_move_range: 30.0,
            attack_range: kind.attack_range(),
            attack_cooldown_secs: if kind.is_world_boss() { 1.35 } else { 1.45 },
            escape_below_hp_frac: 0.0,
            can_move: true,
            can_attack_player_building: kind.is_world_boss(),
            head_icon_asset: match kind {
                EnemyKind::BossHelicopter | EnemyKind::BossTank => {
                    Some("ui/BattleMapPanel_icon_monster.png".to_owned())
                }
                _ => Some("ui/head_k_sangshi.png".to_owned()),
            },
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

    /// Resolves boss/monster HUD head icon path (`ChangeIconCfg` -> `MonsterCfg` -> fallback).
    pub fn head_icon_asset(kind: EnemyKind, configs: &GameConfigs) -> String {
        let spec = Self::for_enemy_kind(kind, configs);
        if let Some(path) = spec.head_icon_asset {
            return path;
        }
        match kind {
            EnemyKind::BossHelicopter | EnemyKind::BossTank => {
                "ui/BattleMapPanel_icon_monster.png".to_owned()
            }
            _ => "ui/head_k_sangshi.png".to_owned(),
        }
    }
}

/// Precomputed specs keyed by `EnemyKind as u8` for `ServerWorld::step_enemies`.
#[derive(Clone, Debug)]
pub struct MonsterSpecTable {
    by_kind: HashMap<u8, MonsterSpec>,
}

impl Default for MonsterSpecTable {
    fn default() -> Self {
        Self::from_configs(&GameConfigs::default())
    }
}

impl MonsterSpecTable {
    pub fn from_configs(configs: &GameConfigs) -> Self {
        let mut by_kind = HashMap::new();
        for kind in [
            EnemyKind::ZombieRunner,
            EnemyKind::PortBrute,
            EnemyKind::PortBossMech,
            EnemyKind::BossHelicopter,
            EnemyKind::BossTank,
        ] {
            by_kind.insert(kind as u8, MonsterSpec::for_enemy_kind(kind, configs));
        }
        Self { by_kind }
    }

    pub fn spec(&self, kind: EnemyKind) -> MonsterSpec {
        self.by_kind
            .get(&(kind as u8))
            .cloned()
            .unwrap_or_else(|| MonsterSpec::fallback_for(kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monster_cfg_and_change_icon_cfg_resolve_accurately() {
        let configs = crate::config::load_small_configs_for_tests();
        assert!(configs.monster_cfgs.len() >= 400);
        assert_eq!(configs.changed_monster_head_icon(1), Some("head/head_guai_8"));

        let mut wolf = MonsterSpec::from_cfg_id(2, &configs).expect("Monster #2 must decode");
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

        let boss_icon = MonsterSpec::head_icon_asset(EnemyKind::PortBossMech, &configs);
        assert!(!boss_icon.is_empty());
    }
}
