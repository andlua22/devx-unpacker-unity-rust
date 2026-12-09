//! Native `BattleScMgr` controller managing battle room state, radiation zones + Geiger loop,
//! battle XP / level-up progression (`cfg.BattleLevelCfg.json`), and parent/child build tracking.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::audio_mgr::{AudioManager, SoundEffectMgr};
use crate::builder_manager::BuildManager;
use crate::config::GameConfigs;
use crate::effect_mgr::EffectMgr;
use crate::net::transport::NetClientState;
use crate::states::AppState;

/// Authoritative APK `BattleScMgr` resource inside `InGame` / `LoadingScene`.
#[allow(dead_code)]
#[derive(Resource)]
pub struct BattleScMgr {
    pub room_id: u32,
    pub radiation: f32,
    pub radiation_max: f32,
    pub is_enter_radiation: bool,
    pub audio_id_radiation: i32,
    pub level: u8,
    pub exp: u32,
    pub next_level_exp: u32,
    pub hide_zhun_xing: bool,
    pub self_control_object: Option<Entity>,
    pub ins_id_to_parent_id: HashMap<u32, u32>,
    pub need_destroy_building: Vec<u32>,
    pub unbuilt_num: usize,
    pub is_all_building_created: bool,
    pub radiation_zones: Vec<(Vec2, f32, f32)>,
}

impl Default for BattleScMgr {
    fn default() -> Self {
        Self {
            room_id: 1,
            radiation: 0.0,
            radiation_max: 100.0,
            is_enter_radiation: false,
            audio_id_radiation: 560,
            level: 1,
            exp: 0,
            next_level_exp: 8400,
            hide_zhun_xing: false,
            self_control_object: None,
            ins_id_to_parent_id: HashMap::new(),
            need_destroy_building: Vec::new(),
            unbuilt_num: 0,
            is_all_building_created: true,
            // Military base / harbor radiation POIs (center XZ, radius m, rad/sec).
            radiation_zones: vec![
                (Vec2::new(-185.0, -145.0), 42.0, 9.0),
                (Vec2::new(210.0, -170.0), 38.0, 8.5),
            ],
        }
    }
}

impl BattleScMgr {
    /// Evaluates radiation dose per second at `pos_xz` (`0.0` outside zones).
    pub fn sample_radiation_rate(&self, pos_xz: Vec2) -> f32 {
        let mut best = 0.0_f32;
        for &(center, radius, rate) in &self.radiation_zones {
            let d = pos_xz.distance(center);
            if d <= radius {
                let falloff = (1.0 - (d / radius.max(1.0)) * 0.65).clamp(0.35, 1.0);
                best = best.max(rate * falloff);
            }
        }
        best
    }

    /// Advances radiation accumulation and returns `true` if `is_enter_radiation` state toggled.
    pub fn step_radiation(&mut self, pos_xz: Vec2, dt: f32) -> (bool, bool) {
        let rate = self.sample_radiation_rate(pos_xz);
        let entered_now = rate > 0.0;
        if entered_now {
            self.radiation = (self.radiation + rate * dt).min(self.radiation_max);
        } else {
            self.radiation = (self.radiation - 4.5 * dt).max(0.0);
        }
        let toggled = entered_now != self.is_enter_radiation;
        self.is_enter_radiation = entered_now;
        (entered_now, toggled)
    }

    /// Resolves next-level EXP threshold from `cfg.BattleLevelCfg.json`.
    pub fn next_exp_for_level(level: u8, configs: &GameConfigs) -> u32 {
        configs
            .battle_level_cfg(i32::from(level))
            .map(|c| c.exp.max(100) as u32)
            .unwrap_or_else(|| 8400 + u32::from(level.saturating_sub(1)) * 2100)
    }
}

/// Registers `BattleScMgr` and its `InGame` synchronization systems.
pub struct BattleScMgrPlugin;

impl Plugin for BattleScMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BattleScMgr>()
            .add_systems(OnEnter(AppState::LoadingScene), reset_battle_sc_mgr_system)
            .add_systems(
                Update,
                sync_battle_sc_mgr_system.run_if(in_state(AppState::InGame)),
            );
    }
}

fn reset_battle_sc_mgr_system(
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    mut mgr: ResMut<BattleScMgr>,
) {
    *mgr = BattleScMgr::default();
    mgr.room_id = client
        .active_handoff
        .as_ref()
        .map_or(1, |h| h.bs_id.max(1));
    mgr.next_level_exp = BattleScMgr::next_exp_for_level(1, &configs);
}

#[allow(clippy::too_many_arguments)]
fn sync_battle_sc_mgr_system(
    time: Res<Time>,
    configs: Res<GameConfigs>,
    client: Res<NetClientState>,
    build_mgr_opt: Option<Res<BuildManager>>,
    mut mgr: ResMut<BattleScMgr>,
    mut audio: ResMut<AudioManager>,
    mut fx: ResMut<EffectMgr>,
    mut rad_sfx_timer: Local<f32>,
) {
    let dt = time.delta_secs();

    // 1. Sync BS level/EXP and emit level-up audio/VFX when promoted.
    let net_lvl = client.battle_status.battle_level.max(1);
    if net_lvl > mgr.level {
        SoundEffectMgr::play_get_award(&mut audio);
        if let Some(lp) = client.local_player_state() {
            fx.play_named_at_world_pos(
                "effect/shengji_01.ab",
                Vec3::from_array(lp.pos) + Vec3::Y * 0.5,
                0.0,
                true,
            );
        }
    }
    mgr.level = net_lvl;
    mgr.exp = client.battle_status.battle_exp;
    mgr.next_level_exp = BattleScMgr::next_exp_for_level(mgr.level, &configs);

    // 2. Evaluate radiation zones & Geiger audio loop (`environment_fushe`).
    let player_xz = client
        .local_player_state()
        .map_or(Vec2::ZERO, |p| Vec2::new(p.pos[0], p.pos[2]));
    let (in_rad, toggled) = mgr.step_radiation(player_xz, dt);
    if in_rad {
        *rad_sfx_timer -= dt;
        if toggled || *rad_sfx_timer <= 0.0 {
            *rad_sfx_timer = 2.4;
            audio.play_2d("environment_fushe", 0.55);
        }
    } else if toggled {
        *rad_sfx_timer = 0.0;
    }

    // 3. Mirror placed build hierarchy into `ins_id_to_parent_id`.
    if let Some(bm) = build_mgr_opt {
        mgr.ins_id_to_parent_id.clear();
        for (&id, part) in &bm.part_dic {
            if let Some(pid) = part.parent_id {
                mgr.ins_id_to_parent_id.insert(id, pid);
            }
        }
        mgr.is_all_building_created = mgr.unbuilt_num == 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BattleLevelCfgEntry, DecodedOcFile, resolve_assets_root};

    #[test]
    fn radiation_zone_enter_exit_and_battle_level_exp_lookup() {
        let mut sc = BattleScMgr::default();
        let (entered, toggled) = sc.step_radiation(Vec2::new(-185.0, -145.0), 1.0);
        assert!(entered);
        assert!(toggled);
        let rad_inside = sc.radiation;
        assert!(rad_inside > 0.0);

        let (entered2, toggled2) = sc.step_radiation(Vec2::new(0.0, 0.0), 1.0);
        assert!(!entered2);
        assert!(toggled2);
        assert!(sc.radiation < rad_inside);

        let raw = std::fs::read_to_string(
            resolve_assets_root().join("config/cfg.BattleLevelCfg.json"),
        )
        .unwrap();
        let levels: DecodedOcFile<BattleLevelCfgEntry> = serde_json::from_str(&raw).unwrap();
        let configs = GameConfigs {
            battle_level_cfgs: levels.records,
            ..default()
        };
        assert_eq!(BattleScMgr::next_exp_for_level(1, &configs), 8400);
    }
}
