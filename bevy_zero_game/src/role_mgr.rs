//! `RoleMgr` & `RoleInfo` parity resource managing survivor identity, portrait avatars,
//! avatar frames, career combat stats, showcase achievements, and lobby emote state.

use bevy::prelude::*;

use crate::config::{
    GameConfigs, PlayerProfileSave, list_ui_icon_assets, resolve_ui_icon_path,
};
use crate::states::AppState;

/// Registers [`RoleMgr`] and keeps it synchronized with [`PlayerProfileSave`].
pub struct RoleMgrPlugin;

impl Plugin for RoleMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoleMgr>().add_systems(
            Update,
            sync_role_mgr_system,
        );
    }
}

/// Career & tactical profile stats displayed inside `InforPanel`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoleCareerStats {
    pub matches_played: u32,
    pub wins: u32,
    pub kills: u32,
    pub top10: u32,
    pub blueprints_built: u32,
    pub online_hours: f32,
}

/// Replicated/persisted role snapshot matching APK `RoleInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleInfo {
    pub role_id: u64,
    pub role_name: String,
    pub account_name: String,
    pub level: u32,
    pub exp: u32,
    pub sex_male: bool,
    pub avatar_id: i32,
    pub avatar_frame_id: i32,
    pub epithet: String,
    pub signature: String,
    pub guild_name: String,
    pub guild_job: String,
    pub combat_power: u32,
    pub hide_backpack: bool,
    pub total_online_secs: u64,
    pub showcase_achievement_ids: Vec<i32>,
    pub career: RoleCareerStats,
}

impl Default for RoleInfo {
    fn default() -> Self {
        Self {
            role_id: 100_042_001,
            role_name: "Survivor_01".to_owned(),
            account_name: "Survivor_01".to_owned(),
            level: 1,
            exp: 120,
            sex_male: true,
            avatar_id: 1,
            avatar_frame_id: 0,
            epithet: "Island Survivor".to_owned(),
            signature: "Ready to survive on the island.".to_owned(),
            guild_name: "Unaligned".to_owned(),
            guild_job: "Free Agent".to_owned(),
            combat_power: 1250,
            hide_backpack: false,
            total_online_secs: 5_400,
            showcase_achievement_ids: vec![1],
            career: RoleCareerStats::default(),
        }
    }
}

/// One selectable portrait option from `cfg.RoleHeadCfg.json` / `assets/ui/icons/head/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleAvatarOption {
    pub id: i32,
    pub name: String,
    pub icon_path: String,
}

/// One selectable portrait frame from `assets/ui/icons/headk/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleFrameOption {
    pub id: i32,
    pub name: String,
    pub icon_path: Option<String>,
}

/// Active role manager resource (`RoleMgr.cs` parity).
#[derive(Resource, Debug, Clone)]
pub struct RoleMgr {
    pub info: RoleInfo,
    pub active_emote_id: Option<i32>,
    pub active_emote_timer: f32,
    pub pending_change_tab: u8,
    pub pending_avatar_id: Option<i32>,
    pub pending_frame_id: Option<i32>,
    pub role_info_tab: u8,
    pub initialized: bool,
}

impl Default for RoleMgr {
    fn default() -> Self {
        Self {
            info: RoleInfo::default(),
            active_emote_id: None,
            active_emote_timer: 0.0,
            pending_change_tab: 0,
            pending_avatar_id: None,
            pending_frame_id: None,
            role_info_tab: 0,
            initialized: false,
        }
    }
}

impl RoleMgr {
    pub fn compute_role_id(account_name: &str, role_name: &str) -> u64 {
        let base_id: u64 = 100_000_000;
        let mut acc: u64 = 0x517c_c1b7_2722_0a95;
        for b in account_name.bytes().chain(*b":").chain(role_name.bytes()) {
            acc = acc.rotate_left(7) ^ u64::from(b);
            acc = acc.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        base_id + (acc % 899_999_999).max(42_001)
    }

    pub fn compute_combat_power(profile: &PlayerProfileSave) -> u32 {
        let talent_bonus = (profile.lobby_meta.talent_physique_lv * 140)
            + (profile.lobby_meta.talent_mental_lv * 135)
            + (profile.lobby_meta.unlocked_talent_ids.len() as u32 * 95);
        let arsenal_bonus = (profile.lobby_store_items.len() as u32 * 60)
            + (profile.lobby_meta.saved_blueprints.len() as u32 * 85)
            + (profile.lobby_meta.claimed_achievement_ids.len() as u32 * 110);
        980 + profile.level * 120 + talent_bonus + arsenal_bonus
    }

    pub fn sync_from_profile(&mut self, profile: &PlayerProfileSave, configs: &GameConfigs) {
        let guild_name = if profile.lobby_meta.legion_name.trim().is_empty() {
            "Unaligned".to_owned()
        } else {
            profile.lobby_meta.legion_name.clone()
        };
        let guild_job = if profile.lobby_meta.joined_legion_id.is_some() {
            "Officer".to_owned()
        } else {
            "Free Agent".to_owned()
        };
        let history_matches = (profile.lobby_meta.war_history_bs_ids.len() as u32).max(1);
        let ach_done = profile.lobby_meta.claimed_achievement_ids.len() as u32;
        self.info = RoleInfo {
            role_id: Self::compute_role_id(&profile.account_name, &profile.role_name),
            role_name: profile.role_name.clone(),
            account_name: profile.account_name.clone(),
            level: profile.level.max(1),
            exp: profile.exp,
            sex_male: profile.sex_male,
            avatar_id: if profile.lobby_meta.avatar_id > 0 {
                profile.lobby_meta.avatar_id
            } else if profile.sex_male {
                1
            } else {
                2
            },
            avatar_frame_id: profile.lobby_meta.avatar_frame_id,
            epithet: profile.lobby_meta.active_title.clone(),
            signature: profile.lobby_meta.role_signature.clone(),
            guild_name,
            guild_job,
            combat_power: Self::compute_combat_power(profile),
            hide_backpack: profile.lobby_meta.hide_backpack,
            total_online_secs: profile.lobby_meta.total_online_secs.max(5_400),
            showcase_achievement_ids: profile.lobby_meta.showcase_achievement_ids.clone(),
            career: RoleCareerStats {
                matches_played: history_matches + profile.level * 2,
                wins: (profile.level / 2).max(1),
                kills: history_matches * 4 + ach_done * 3,
                top10: history_matches + profile.level,
                blueprints_built: profile.lobby_meta.saved_blueprints.len() as u32,
                online_hours: (profile.lobby_meta.total_online_secs.max(5_400) as f32) / 3600.0,
            },
        };
        let _ = configs;
        self.initialized = true;
    }

    pub fn avatar_catalog(configs: &GameConfigs) -> Vec<RoleAvatarOption> {
        let mut out = Vec::new();
        for head in &configs.role_heads {
            if let Some(icon_path) = resolve_ui_icon_path(&head.icon) {
                let label = if head.name.trim().is_empty() {
                    format!("Avatar #{}", head.id)
                } else {
                    head.name.clone()
                };
                out.push(RoleAvatarOption {
                    id: head.id,
                    name: label,
                    icon_path,
                });
            }
            if out.len() >= 24 {
                break;
            }
        }
        if out.is_empty() {
            for (idx, (stem, icon_path)) in list_ui_icon_assets("head").into_iter().take(20).enumerate() {
                out.push(RoleAvatarOption {
                    id: (idx as i32) + 1,
                    name: stem,
                    icon_path,
                });
            }
        }
        out
    }

    pub fn frame_catalog(configs: &GameConfigs) -> Vec<RoleFrameOption> {
        let mut out = vec![RoleFrameOption {
            id: 0,
            name: "Classic Border".to_owned(),
            icon_path: None,
        }];
        for cfg in &configs.role_head_frame_cfgs {
            let icon_path = (!cfg.frame.trim().is_empty())
                .then(|| resolve_ui_icon_path(&cfg.frame))
                .flatten();
            if icon_path.is_none() && cfg.id <= 0 {
                continue;
            }
            let label = if cfg.name.trim().is_empty() {
                format!("Frame #{}", cfg.id)
            } else {
                cfg.name.clone()
            };
            out.push(RoleFrameOption {
                id: cfg.id,
                name: label,
                icon_path,
            });
            if out.len() >= 32 {
                break;
            }
        }
        if out.len() <= 1 {
            for (idx, (stem, icon_path)) in
                list_ui_icon_assets("headk").into_iter().take(20).enumerate()
            {
                out.push(RoleFrameOption {
                    id: (idx as i32) + 1,
                    name: stem.replace('_', " "),
                    icon_path: Some(icon_path),
                });
            }
        }
        out
    }

    pub fn resolve_avatar_icon(&self, configs: &GameConfigs) -> String {
        let avatars = Self::avatar_catalog(configs);
        if let Some(found) = avatars.iter().find(|a| a.id == self.info.avatar_id) {
            return found.icon_path.clone();
        }
        let default_key = if self.info.sex_male { "head/head_1" } else { "head/head_2" };
        resolve_ui_icon_path(default_key)
            .or_else(|| avatars.first().map(|a| a.icon_path.clone()))
            .unwrap_or_else(|| "ui/icons/head/head_1.png".to_owned())
    }

    pub fn resolve_frame_icon(&self, configs: &GameConfigs) -> Option<String> {
        if self.info.avatar_frame_id <= 0 {
            return None;
        }
        let frames = Self::frame_catalog(configs);
        frames
            .iter()
            .find(|f| f.id == self.info.avatar_frame_id)
            .and_then(|f| f.icon_path.clone())
    }

    pub fn apply_rename(
        &mut self,
        raw: &str,
        max_len: usize,
        profile: &mut PlayerProfileSave,
    ) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Role name cannot be empty.".to_owned());
        }
        let limit = max_len.max(16);
        if trimmed.chars().count() > limit {
            return Err(format!("Role name must be at most {limit} characters."));
        }
        profile.role_name = trimmed.to_owned();
        if !profile.created_roles.iter().any(|r| r == trimmed) {
            profile.created_roles.push(trimmed.to_owned());
        }
        self.info.role_name = trimmed.to_owned();
        self.info.role_id = Self::compute_role_id(&profile.account_name, &profile.role_name);
        Ok(self.info.role_name.clone())
    }

    pub fn select_avatar(&mut self, id: i32, profile: &mut PlayerProfileSave) {
        let clamped = id.max(1);
        profile.lobby_meta.avatar_id = clamped;
        self.info.avatar_id = clamped;
    }

    pub fn select_frame(&mut self, id: i32, profile: &mut PlayerProfileSave) {
        let clamped = id.max(0);
        profile.lobby_meta.avatar_frame_id = clamped;
        self.info.avatar_frame_id = clamped;
    }

    pub fn toggle_hide_backpack(&mut self, profile: &mut PlayerProfileSave) -> bool {
        profile.lobby_meta.hide_backpack = !profile.lobby_meta.hide_backpack;
        self.info.hide_backpack = profile.lobby_meta.hide_backpack;
        self.info.hide_backpack
    }

    pub fn toggle_showcase_achievement(
        &mut self,
        ach_id: i32,
        profile: &mut PlayerProfileSave,
    ) {
        let list = &mut profile.lobby_meta.showcase_achievement_ids;
        if let Some(pos) = list.iter().position(|&id| id == ach_id) {
            list.remove(pos);
        } else {
            if list.len() >= 4 {
                list.remove(0);
            }
            list.push(ach_id);
        }
        self.info.showcase_achievement_ids = list.clone();
    }

    pub fn trigger_emote(&mut self, action_id: i32, duration_secs: f32) {
        self.active_emote_id = Some(action_id);
        self.active_emote_timer = duration_secs.clamp(2.5, 8.0);
    }

    pub fn formatted_online_time(&self) -> String {
        let mins = (self.info.total_online_secs / 60).max(1);
        let hrs = mins / 60;
        let rem = mins % 60;
        if hrs > 0 {
            format!("{hrs}h {rem:02}m")
        } else {
            format!("{rem}m")
        }
    }
}

fn sync_role_mgr_system(
    time: Res<Time>,
    state: Res<State<AppState>>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    mut role_mgr: ResMut<RoleMgr>,
) {
    if !role_mgr.initialized || profile.is_changed() || configs.is_changed() {
        role_mgr.sync_from_profile(&profile, &configs);
    }
    if role_mgr.active_emote_timer > 0.0 {
        role_mgr.active_emote_timer = (role_mgr.active_emote_timer - time.delta_secs()).max(0.0);
        if role_mgr.active_emote_timer <= 0.0 {
            role_mgr.active_emote_id = None;
        }
    }
    if *state.get() == AppState::InGame && time.elapsed_secs() > 1.0 {
        let whole = time.delta_secs() as u64;
        if whole > 0 {
            role_mgr.info.total_online_secs += whole;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_rename_trims_and_validates_bounds() {
        let mut mgr = RoleMgr::default();
        let mut profile = PlayerProfileSave::default();
        assert!(mgr.apply_rename("   ", 7, &mut profile).is_err());
        let ok = mgr.apply_rename("  AlphaWolf  ", 7, &mut profile).unwrap();
        assert_eq!(ok, "AlphaWolf");
        assert_eq!(profile.role_name, "AlphaWolf");
        assert_eq!(mgr.info.role_name, "AlphaWolf");
    }

    #[test]
    fn avatar_and_frame_selection_sync_to_profile() {
        let configs = crate::config::load_small_configs_for_tests();
        let mut mgr = RoleMgr::default();
        let mut profile = PlayerProfileSave::default();
        mgr.select_avatar(2, &mut profile);
        mgr.select_frame(1, &mut profile);
        mgr.sync_from_profile(&profile, &configs);

        assert_eq!(profile.lobby_meta.avatar_id, 2);
        assert_eq!(mgr.info.avatar_id, 2);
        assert_eq!(mgr.info.avatar_frame_id, 1);
        let icon = mgr.resolve_avatar_icon(&configs);
        assert!(icon.starts_with("ui/icons/head/"));
        assert!(!RoleMgr::frame_catalog(&configs).is_empty());
    }

    #[test]
    fn toggle_hide_backpack_and_showcase_achievements() {
        let mut mgr = RoleMgr::default();
        let mut profile = PlayerProfileSave::default();
        assert!(mgr.toggle_hide_backpack(&mut profile));
        assert!(profile.lobby_meta.hide_backpack);
        assert!(mgr.info.hide_backpack);
        assert!(!mgr.toggle_hide_backpack(&mut profile));
        assert!(!profile.lobby_meta.hide_backpack);

        for id in [10, 20, 30, 40, 50] {
            mgr.toggle_showcase_achievement(id, &mut profile);
        }
        assert_eq!(profile.lobby_meta.showcase_achievement_ids.len(), 4);
    }
}
