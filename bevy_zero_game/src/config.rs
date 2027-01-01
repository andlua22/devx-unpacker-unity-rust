//! APK configuration & localization loader (`version.txt`, `ResConfig.txt`, `serverList.xml`,
//! and decoded `.oc` JSON tables).
//!
//! Large JSON localization tables (such as `cfg.MultiLanguageCfg.json` at ~40k rows) load
//! asynchronously on Bevy's [`IoTaskPool`] and advance [`ConfigLoadProgress`] smoothly.

use std::collections::HashMap;
use std::path::Path;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, block_on, poll_once};
use serde::Deserialize;

use crate::combat_consts::CombatConsts;
use crate::states::AppState;

pub use devx_unity_schema::BevyGlbEntry as GlbAssetEntry;

#[derive(Debug, Clone, Deserialize, Default, Resource, Deref, DerefMut)]
#[serde(transparent)]
pub struct AssetManifest(pub devx_unity_schema::BevyExportManifest);

mod loaders;
mod rows;
mod save;

pub use loaders::*;
pub use rows::*;
pub use save::*;

/// Runtime localization table loaded from `cfg.MultiLanguageIndexCfg.json` + `cfg.MultiLanguageCfg.json`.
#[derive(Debug, Clone, Default, Resource)]
pub struct LocalizationDb {
    pub index_entries: Vec<MultiLanguageIndexEntry>,
    pub by_key: HashMap<String, Vec<String>>,
    /// Matches `MultiLanguageIndexEntry::index` (`-1` = key itself, `0` = English, `8` = Ukrainian).
    pub selected_lang_index: i32,
}

impl LocalizationDb {
    /// Looks up the localized string for `cn_key`, falling back to `en-US` (`0`) or `cn_key`.
    pub fn tr<'a>(&'a self, cn_key: &'a str) -> &'a str {
        self.by_key.get(cn_key).and_then(|langs| self.localized_value(langs)).unwrap_or(cn_key)
    }

    pub fn localized_value<'a>(&self, langs: &'a [String]) -> Option<&'a str> {
        let index = usize::try_from(self.selected_lang_index).ok()?;
        langs.get(index).filter(|value| !value.is_empty())
            .or_else(|| langs.first().filter(|value| !value.is_empty())).map(String::as_str)
    }

    /// Returns the currently active language entry from `MultiLanguageIndexCfg`.
    pub fn active_language(&self) -> Option<&MultiLanguageIndexEntry> {
        self.index_entries
            .iter()
            .find(|e| e.index == self.selected_lang_index)
            .or_else(|| self.index_entries.first())
    }

    /// Formats a crisp ASCII-safe display label for language picker buttons.
    #[allow(dead_code)]
    pub fn display_label_for(entry: &MultiLanguageIndexEntry) -> String {
        if entry.gme_language_type.is_empty() {
            format!("Lang #{}", entry.id)
        } else {
            format!(
                "{} ({})",
                entry.gme_language_type,
                entry
                    .notice_url_suffix
                    .trim_start_matches('_')
                    .to_uppercase()
            )
        }
    }

    /// Returns the human-readable language name shown inside `LanguagePanel` cells.
    pub fn native_label_for(entry: &MultiLanguageIndexEntry) -> String {
        match entry.index {
            -1 => "简体中文".to_owned(),
            0 => "English".to_owned(),
            1 => "Bahasa Indonesia".to_owned(),
            2 => "Español".to_owned(),
            3 => "Русский".to_owned(),
            4 => "ภาษาไทย".to_owned(),
            5 => "Português".to_owned(),
            6 => "Deutsch".to_owned(),
            7 => "Français".to_owned(),
            8 => "Українська".to_owned(),
            9 => "Tiếng Việt".to_owned(),
            _ => Self::display_label_for(entry),
        }
    }
}

/// Player login & lobby selection state persisted locally across Phase 1 sessions.
#[derive(Debug, Clone, Resource)]
pub struct PlayerSessionPrefs {
    pub account_name: String,
    pub session_key: String,
    pub selected_server_idx: usize,
    pub selected_region_idx: usize,
    pub notice_acknowledged: bool,
    pub language_modal_open: bool,
    pub server_modal_open: bool,
    pub account_modal_open: bool,
}

impl Default for PlayerSessionPrefs {
    fn default() -> Self {
        Self {
            account_name: "Survivor_01".to_owned(),
            session_key: String::new(),
            selected_server_idx: 0,
            selected_region_idx: 0,
            notice_acknowledged: true,
            language_modal_open: false,
            server_modal_open: false,
            account_modal_open: false,
        }
    }
}

/// Consolidated runtime game configuration loaded from `assets/config/`.
#[derive(Debug, Clone, Default, Resource)]
pub struct GameConfigs {
    pub native_consts: HashMap<String, serde_json::Value>,
    pub native_consts_bs: HashMap<String, serde_json::Value>,
    pub combat_consts: CombatConsts,
    pub version: VersionInfo,
    pub res_config: ResConfigData,
    pub server_path: ServerPath,
    pub server_list: ServerListData,
    pub zhanju_cfgs: Vec<ZhanJuCfgEntry>,
    pub zhanju_regions: Vec<ZhanjuRegionCfgEntry>,
    pub battle_maps: Vec<BattleMapCfgEntry>,
    pub map_icons: Vec<MapIconCfgEntry>,
    pub main_bgs: Vec<MainBgEntry>,
    pub load_descs: Vec<LoadDescEntry>,
    pub load_panels: Vec<LoadPanelCfgEntry>,
    pub strings: HashMap<i32, String>,
    pub battle_loading_tips: Vec<BattleLoadingTipEntry>,
    pub close_weapons: Vec<CloseWeaponEntry>,
    pub establish_roles: Vec<EstablishRoleEntry>,
    pub guns: Vec<GunCfgEntry>,
    pub bullet_cfgs: Vec<BulletCfgEntry>,
    pub bullet_trail_cfgs: Vec<BulletTrailCfgEntry>,
    pub throw_cfgs: Vec<ThrowCfgEntry>,
    pub action_cfgs: Vec<ActionCfgEntry>,
    pub role_fashions: Vec<RoleFashionEntry>,
    pub equip_skin_cfgs: Vec<EquipSkinCfgEntry>,
    pub role_heads: Vec<RoleHeadEntry>,
    pub skin_colors: Vec<SkinColorEntry>,
    pub equip_cfgs: Vec<EquipCfgEntry>,
    pub cn_name_pools: [Vec<String>; 5],
    pub multilang_names: Vec<Vec<String>>,
    pub starter_item_icons: HashMap<i32, String>,
    pub build_parts: Vec<BuildPartEntry>,
    pub tree_cfgs: Vec<TreeCfgEntry>,
    pub scene_cells: Vec<SceneCellEntry>,
    pub effect_cfgs: Vec<EffectCfgEntry>,
    pub effect_by_id: HashMap<i32, usize>,
    pub sound_cfgs: Vec<SoundCfgEntry>,
    pub sound_by_id: HashMap<i32, usize>,
    pub sound_by_name: HashMap<String, usize>,
    pub scene_sound_cfgs: Vec<SceneSoundCfgEntry>,
    pub foot_sound_ground_cfgs: Vec<FootSoundGroundTextureCfgEntry>,
    pub build_part_detect_cfgs: Vec<BuildPartDetectCfgEntry>,
    pub build_skin_cfgs: Vec<BuildSkinCfgEntry>,
    pub battle_level_cfgs: Vec<BattleLevelCfgEntry>,
    pub turret_cfgs: Vec<TurretCfgEntry>,
    pub monster_cfgs: Vec<MonsterCfgEntry>,
    pub port_boss_cfgs: Vec<PortBossMonsterEntry>,
    pub heli_monster_cfgs: Vec<HelicopterMonsterCfgEntry>,
    pub tank_monster_cfgs: Vec<TankMonsterCfgEntry>,
    pub boss_refresh_cfgs: Vec<BaseBossRefreshTimeCfgEntry>,
    pub vehicle_cfgs: Vec<VehicleCfgEntry>,
    pub car_cfgs: Vec<CarCfgEntry>,
    pub plane_cfgs: Vec<PlaneCfgEntry>,
    pub tank_cfgs: Vec<TankCfgEntry>,
    pub ship_cfgs: Vec<ShipCfgEntry>,
    pub freighter_cfgs: Vec<FreighterCfgEntry>,
    pub vehicle_weapon_cfgs: Vec<VehicleWeaponCfgEntry>,
    pub electric_turret_cfgs: Vec<ElectricTurretCfgEntry>,
    pub battery_cfgs: Vec<BatteryCapacityCfgEntry>,
    pub shortcut_keys: Vec<ShortCutKeysEntry>,
    pub pc_key_codes: Vec<PcKeyCodeEntry>,
    pub item_catalog_count: usize,
    pub item_cfgs: Vec<ItemCfgEntry>,
    pub drawing_cfgs: Vec<DrawingCfgEntry>,
    pub weapon_catalog: Vec<WeaponCatalogEntry>,
    pub system_item_count: usize,
    pub shop_cfgs: Vec<ShopCfgEntry>,
    pub newbee_shop_cfgs: Vec<NewbeeShopCfgEntry>,
    pub special_shop_cfgs: Vec<SpecialShopCfgEntry>,
    pub talent_cfgs: Vec<TalentCfgEntry>,
    pub talent_physique_cfgs: Vec<TalentTierCfgEntry>,
    pub talent_mental_cfgs: Vec<TalentTierCfgEntry>,
    pub achievement_tasks: Vec<AchievementTaskCfgEntry>,
    pub achievement_effects: Vec<AchievementLevelEffectCfgEntry>,
    pub blueprint_build_items: Vec<BluePrintBuildItemEntry>,
    pub army_group_levels: Vec<ArmyGroupLevelEntry>,
    pub army_group_powers: Vec<ArmyGroupPowerEntry>,
    pub seven_day_signins: Vec<SevenDaysSignInEntry>,
    pub activity_tasks: Vec<ActivityPanelTaskEntry>,
    pub daily_gift_cfgs: Vec<DaylyGiftCfgEntry>,
    pub base_everyday_gift_cfgs: Vec<BaseEverydayGiftCfgEntry>,
    pub blue_diamond_gift_cfgs: Vec<BlueDiamondGiftCfgEntry>,
    pub vip_levels: Vec<VipLevelEntry>,
    pub season_cfgs: Vec<SeasonCfgEntry>,
    pub ladder_cfgs: Vec<LadderCfgEntry>,
    pub role_head_frame_cfgs: Vec<RoleHeadFrameCfgEntry>,
    pub role_suit_skin_cfgs: Vec<RoleSuitSkinCfgEntry>,
    pub equip_suit_skin_cfgs: Vec<EquipSuitSkinCfgEntry>,
    pub equip_part_cfgs: Vec<EquipPartCfgEntry>,
    pub equip_slot_cfgs: Vec<EquipSlotCfgEntry>,
    pub equip_slot_type_cfgs: Vec<EquipSlotTypeCfgEntry>,
    pub gun_skin_cfgs: Vec<GunSkinCfgEntry>,
    pub gun_effect_skin_cfgs: Vec<GunEffectSkinCfgEntry>,
    pub accessory_skin_cfgs: Vec<AccessorySkinCfgEntry>,
    pub bomb_effect_skin_cfgs: Vec<BombEffectSkinCfgEntry>,
    pub penqi_skin_cfgs: Vec<PenQiSkinCfgEntry>,
    pub change_icon_cfgs: Vec<ChangeIconCfgEntry>,
    pub drop_item_cfgs: Vec<DropItemCfgEntry>,
    pub drop_item_detail_cfgs: Vec<DropItemDetailCfgEntry>,
    pub chat_bubble_cfgs: Vec<ChatBubbleCfgEntry>,
    pub base_sign_skin_cfgs: Vec<BaseSignSkinCfgEntry>,
    pub swim_skin_cfgs: Vec<SwimSkinCfgEntry>,
    pub skin_label_cfgs: Vec<SkinLabelCfgEntry>,
    pub skin_upgrade_cfgs: Vec<SkinUpgradeCfgEntry>,
    pub role_skin_upgrade_cfgs: Vec<RoleSkinUpgradeCfgEntry>,
    pub look_model_hide_cfgs: Vec<LookModelHideCfgEntry>,
    pub infor_panel_model_pos_cfgs: Vec<InforPanelModelPosCfgEntry>,
    pub quality_cfgs: Vec<QualityCfgEntry>,
    pub task_cfgs: Vec<TaskCfgEntry>,
    pub talent_cfgs2: Vec<TalentCfg2Entry>,
    pub talent_combined_cfgs: Vec<TalentCombinedCfgEntry>,
    pub talent_equip_refresh_cfgs: Vec<TalentEquipRefreshCfgEntry>,
    pub talent_lottery_cfgs: Vec<TalentLotteryCfgEntry>,
    pub talent_reset_cfgs: Vec<TalentResetCfgEntry>,
    pub talent_scheme_unlock_cfgs: Vec<TalentSchemeUnlockCfgEntry>,
    pub talent_title_prefix_cfgs: Vec<TalentTitlePrefixCfgEntry>,
    pub talent_title_suffix_cfgs: Vec<TalentTitleSuffixCfgEntry>,
    pub active_skill_cfgs: Vec<ActiveSkillCfgEntry>,
    pub skill_cfgs: Vec<SkillCfgEntry>,
    pub skill_infos: Vec<SkillInfoEntry>,
    pub community_cfgs: Vec<CommunityCfgEntry>,
    pub zhanju_mark_cfgs: Vec<ZhanJuMarkCfgEntry>,
    pub help_info_cfgs: Vec<HelpInfoCfgEntry>,
    pub newbie_tips_mode_type_cfgs: Vec<NewbieTipsModeTypeCfgEntry>,
    pub newbie_tips_model_introduce_cfgs: Vec<NewbieTipsModelIntroduceCfgEntry>,
    pub competion_info_cfgs: Vec<CompetionInfoCfgEntry>,
    pub competition_rewards: Vec<CompetitionRewardEntry>,
    pub image_and_text_reminder_cfgs: Vec<ImageAndTextReminderCfgEntry>,
    pub community_server_cfgs: Vec<CommunityServerCfgEntry>,
    pub matchmaking_cfgs: Vec<MatchmakingCfgEntry>,
    pub air_drop_box_cfgs: Vec<AirDropBoxCfgEntry>,
    pub craft_recipe_cfgs: Vec<CraftRecipeCfgEntry>,
    pub friend_relationship_cfgs: Vec<FriendRelationshipCfgEntry>,
    pub forbid_tips_cfgs: Vec<ForbidTipsCfgEntry>,
    pub kill_effect_cfgs: Vec<KillEffectCfgEntry>,
    pub heat_effect_cfgs: Vec<HeatEffectCfgEntry>,
    pub interfere_effect_cfgs: Vec<InterfereEffectCfgEntry>,
    pub map_image_cfgs: Vec<MapImageCfgEntry>,
    pub map_tips_area_cfgs: Vec<MapTipsAreaCfgEntry>,
    pub vehicle_fuel_cfgs: Vec<VehicleFuelCfgEntry>,
    pub loaded_small: bool,
    pub loaded_multilang: bool,
    pub warnings: Vec<String>,
}

impl GameConfigs {
    pub fn native_const_u64(&self, key: &str) -> Option<u64> {
        self.native_consts
            .get(key)
            .and_then(serde_json::Value::as_u64)
    }

    pub fn recreate_role_money(&self) -> u64 {
        self.native_const_u64("RECREATE_ROLE_MONEY")
            .unwrap_or(3_000)
    }

    pub fn role_name_limit(&self) -> usize {
        self.native_const_u64("MAX_ROLE_NAME_LENGTH")
            .and_then(|limit| usize::try_from(limit).ok())
            .unwrap_or(7)
    }

    pub fn active_server(&self, idx: usize) -> Option<&ServerEntry> {
        self.server_list
            .servers
            .get(idx)
            .or_else(|| self.server_list.servers.first())
    }

    /// Returns an `ImageAndTextReminderCfg` row by `id` for `AlertBoxTwo`.
    pub fn image_and_text_reminder(&self, id: i32) -> Option<&ImageAndTextReminderCfgEntry> {
        self.image_and_text_reminder_cfgs
            .iter()
            .find(|r| r.id == id)
    }

    /// Faithfully mirrors APK `Utils.GetString(int id, params object[] args)` using
    /// `cfg.Strings.json` + `LocalizationDb` + `{0}`, `{1}`, ... placeholder formatting.
    pub fn get_string(&self, l10n: &LocalizationDb, id: i32, args: &[&str]) -> String {
        let Some(raw) = self.strings.get(&id) else {
            return format!("String#{id}");
        };
        let mut text = l10n.tr(raw).to_owned();
        for (idx, arg) in args.iter().enumerate() {
            let pat = format!("{{{idx}}}");
            text = text.replace(&pat, arg);
        }
        text
    }

    /// Resolves an APK `EstablishRole.icon` or `ItemCfg.icon` path (e.g. `"head1/man_tou_1_1"`)
    /// into its exported `assets/ui/<stem>.png` path.
    pub fn starter_icon_asset_path(&self, raw_icon: &str) -> String {
        let stem = raw_icon
            .trim()
            .rsplit('/')
            .next()
            .unwrap_or("man_tou_1_1")
            .trim_end_matches(".png");
        format!("ui/{stem}.png")
    }

    /// Indexes exported UI PNGs (`ui/`, `ui/items/`, `ui/affine_2026_11_17/`) by lowercase stem.
    /// Curated `ui/*.png` takes precedence over `ui/items/*.png`.
    pub fn build_ui_icon_stem_index(assets_root: &std::path::Path) -> HashMap<String, String> {
        let mut index = HashMap::new();
        for (subdir, rel_prefix) in [
            ("ui/affine_2026_11_17", "ui/affine_2026_11_17"),
            ("ui/items", "ui/items"),
            ("ui", "ui"),
        ] {
            let dir = assets_root.join(subdir);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                    && let Some(fname) = path.file_name().and_then(|n| n.to_str())
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    index.insert(stem.to_ascii_lowercase(), format!("{rel_prefix}/{fname}"));
                }
            }
        }
        index
    }

    /// Returns the `cfg.ChangeIconCfg` replacement icon for `cfg.ItemCfg.icon`.
    pub fn changed_item_icon(&self, item_id: i32) -> Option<&str> {
        self.change_icon_cfgs
            .iter()
            .find(|c| c.id == item_id && c.class_name == "cfg.ItemCfg" && c.field_name == "icon")
            .map(|c| c.icon.as_str())
            .filter(|s| !s.is_empty())
    }

    /// Returns the `cfg.ChangeIconCfg` replacement for `cfg.MonsterCfg.headIcon`.
    pub fn changed_monster_head_icon(&self, monster_id: i32) -> Option<&str> {
        self.change_icon_cfgs
            .iter()
            .find(|c| c.id == monster_id && c.class_name == "cfg.MonsterCfg" && c.field_name == "headIcon")
            .map(|c| c.icon.as_str())
            .filter(|s| !s.is_empty())
    }

    /// Resolves an `ItemCfg.icon` value against curated `ui/` or extracted `ui/items/` PNGs.
    #[allow(dead_code)]
    pub fn resolve_item_icon_asset_path(
        &self,
        raw_icon: &str,
        assets_root: &std::path::Path,
        stem_index: Option<&HashMap<String, String>>,
    ) -> Option<String> {
        let stem = raw_icon
            .trim()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".png");
        if stem.is_empty() {
            return None;
        }
        if let Some(hit) = stem_index.and_then(|idx| idx.get(&stem.to_ascii_lowercase())) {
            return Some(hit.clone());
        }
        [
            format!("ui/{stem}.png"),
            format!("ui/items/{stem}.png"),
            format!("ui/affine_2026_11_17/{stem}.png"),
            format!("ui/items/{}.png", stem.to_ascii_lowercase()),
        ]
        .into_iter()
        .find(|candidate| assets_root.join(candidate).is_file())
    }

    pub fn resolve_inventory_icon(&self, item: &ItemCfgEntry, root: &Path, stems: &HashMap<String, String>) -> Option<String> {
        let override_key = self.changed_item_icon(item.id);
        let keys = [override_key, Some(item.icon.as_str())];
        keys.into_iter().flatten().find_map(|key| ui_icon_catalog().by_key.get(&key.to_ascii_lowercase()).cloned())
            .or_else(|| keys.into_iter().flatten().find_map(|key| self.resolve_item_icon_asset_path(key, root, Some(stems))))
    }

    /// Resolves the square `RoleHeadCfg` avatar texture path (`head_1` male, `head_2` female).
    pub fn default_role_head_asset_path(&self, sex_male: bool) -> String {
        let target_id = if sex_male { 1 } else { 2 };
        self.role_heads
            .iter()
            .find(|h| h.id == target_id)
            .map(|h| self.starter_icon_asset_path(&h.icon))
            .unwrap_or_else(|| {
                if sex_male {
                    "ui/head_1.png".to_owned()
                } else {
                    "ui/head_2.png".to_owned()
                }
            })
    }

    /// Resolves an `ItemCfg` starter hair/face item ID (`20500..=23557`) into its exported UI icon path.
    pub fn item_icon_asset_path(&self, item_id: i32) -> Option<String> {
        if let Some(raw) = self.starter_item_icons.get(&item_id) {
            return Some(self.starter_icon_asset_path(raw));
        }
        if (20500..=20504).contains(&item_id) {
            return Some(format!("ui/man_fa_{}_1.png", 2 + (item_id - 20500)));
        }
        if (23500..=23506).contains(&item_id) {
            return Some(format!("ui/woman_fa_{}_1.png", 1 + (item_id - 23500)));
        }
        if (20550..=20557).contains(&item_id) {
            return Some(format!("ui/man_tou_{}_1.png", 1 + (item_id - 20550)));
        }
        if (23550..=23557).contains(&item_id) {
            return Some(format!("ui/woman_tou_{}_1.png", 1 + (item_id - 23550)));
        }
        None
    }

    /// Finds a `SkinColorCfg` entry by `id`.
    pub fn skin_color_by_id(&self, id: i32) -> Option<&SkinColorEntry> {
        self.skin_colors.iter().find(|s| s.id == id)
    }

    /// Deterministic local recommendation using native name tables. The original client
    /// requests recommendations from the server; server selection parity remains unknown.
    pub fn generate_random_role_name(&self, lang_index: i32, seed: usize) -> String {
        let sanitize = |s: &str| -> String {
            s.chars()
                .filter(|c| !crate::auth::SPECIAL_NAME_CHARACTERS.contains(*c))
                .collect()
        };
        let limit_name = |s: &str| -> String {
            let mut units = 0;
            s.chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= self.role_name_limit()
                })
                .collect()
        };
        if lang_index > 0 && !self.multilang_names.is_empty() {
            let n = self.multilang_names.len();
            let row_a = &self.multilang_names[(seed.wrapping_mul(31).wrapping_add(7)) % n];
            let row_b = &self.multilang_names[(seed.wrapping_mul(97).wrapping_add(23)) % n];
            let col_a = (lang_index as usize).min(row_a.len().saturating_sub(1));
            let col_b = (lang_index as usize).min(row_b.len().saturating_sub(1));
            let a = row_a.get(col_a).map(|s| sanitize(s)).unwrap_or_default();
            let b = row_b.get(col_b).map(|s| sanitize(s)).unwrap_or_default();
            let combined = format!("{a}{b}");
            let limited = limit_name(&combined);
            if crate::auth::check_name(&limited).is_none() {
                return limited;
            }
        }
        let p1 = &self.cn_name_pools[1];
        let p2 = &self.cn_name_pools[2];
        let p3 = &self.cn_name_pools[3];
        let p4 = &self.cn_name_pools[4];
        if !p1.is_empty() && !p2.is_empty() {
            let a = sanitize(&p1[(seed.wrapping_mul(17).wrapping_add(3)) % p1.len()]);
            let b_pool = if seed.is_multiple_of(2) && !p3.is_empty() {
                p3
            } else if !p4.is_empty() {
                p4
            } else {
                p2
            };
            let b = sanitize(&b_pool[(seed.wrapping_mul(53).wrapping_add(11)) % b_pool.len()]);
            let combined = format!("{a}{b}");
            let limited = limit_name(&combined);
            if crate::auth::check_name(&limited).is_none() {
                return limited;
            }
        }
        String::new()
    }

    /// Resolves an APK `LoadPanelCfg.texture` path (e.g. `"texture/loading_6"`) into an exported
    /// Pure-Bevy PNG asset path (`"ui/Loading_6.png"`).
    pub fn resolve_load_panel_texture_asset(tex_field: &str) -> Option<String> {
        let stem = tex_field
            .trim()
            .rsplit('/')
            .next()?
            .trim_end_matches(".png");
        let low = stem.to_ascii_lowercase();
        let file = match low.as_str() {
            "loading_5" => "ui/Loading_5.png",
            "loading_6" => "ui/Loading_6.png",
            "loading_7" => "ui/Loading_7.png",
            "loading_8" => "ui/Loading_8.png",
            "loading_bg_2" => "ui/Loading_bg_2.png",
            _ => return None,
        };
        Some(file.to_owned())
    }

    pub fn effect_cfg(&self, id: i32) -> Option<&EffectCfgEntry> {
        self.effect_by_id
            .get(&id)
            .and_then(|&idx| self.effect_cfgs.get(idx))
    }

    pub fn sound_cfg(&self, id: i32) -> Option<&SoundCfgEntry> {
        self.sound_by_id
            .get(&id)
            .and_then(|&idx| self.sound_cfgs.get(idx))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sound_cfg_by_name(&self, name: &str) -> Option<&SoundCfgEntry> {
        let low = name
            .trim()
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".wav")
            .to_ascii_lowercase();
        self.sound_by_name
            .get(&low)
            .and_then(|&idx| self.sound_cfgs.get(idx))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn build_part_cfg(&self, id: i32) -> Option<&BuildPartEntry> {
        self.build_parts.iter().find(|b| b.id == id)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn build_skins_for(&self, build_id: i32) -> Vec<&BuildSkinCfgEntry> {
        self.build_skin_cfgs
            .iter()
            .filter(|s| s.build_id == build_id)
            .collect()
    }

    pub fn battle_level_cfg(&self, level: i32) -> Option<&BattleLevelCfgEntry> {
        self.battle_level_cfgs.iter().find(|l| l.id == level)
    }
}

/// Asynchronous loading progress displayed in `LauncherSplash`.
#[derive(Debug, Clone, Default, Resource)]
pub struct ConfigLoadProgress {
    pub fraction: f32,
    pub stage_label: String,
    pub finished: bool,
    pub splash_elapsed_secs: f32,
}

type MultilangMapResult = Result<
    (
        HashMap<String, Vec<String>>,
        Vec<ItemCfgEntry>,
        Vec<WeaponCatalogEntry>,
        HashMap<i32, String>,
        Vec<Vec<String>>,
    ),
    String,
>;

#[derive(Resource)]
struct PendingMultilangTask(Option<Task<MultilangMapResult>>);

#[derive(SystemParam)]
struct PreloadStateCtx<'w> {
    state: Res<'w, State<AppState>>,
    next_state: ResMut<'w, NextState<AppState>>,
    configs: ResMut<'w, GameConfigs>,
    l10n: ResMut<'w, LocalizationDb>,
    progress: ResMut<'w, ConfigLoadProgress>,
}

/// Bevy plugin managing boot config loading and `MultiLanguageCfg` background parsing.
pub struct GameConfigPlugin;

impl Plugin for GameConfigPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<PlayerProfileStorage>()
            .init_resource::<ConfigLoadProgress>()
            .add_systems(OnEnter(AppState::Boot), start_boot_preload)
            .add_systems(
                Update,
                poll_config_preload.run_if(
                    in_state(AppState::PreloadConfigs).or_else(in_state(AppState::LauncherSplash)),
                ),
            );
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "Bevy injects the boot system's resources, including the testable profile destination."
)]
fn start_boot_preload(
    mut commands: Commands,
    mut configs: ResMut<GameConfigs>,
    mut l10n: ResMut<LocalizationDb>,
    mut prefs: ResMut<PlayerSessionPrefs>,
    mut profile: ResMut<PlayerProfileSave>,
    profile_storage: Res<PlayerProfileStorage>,
    mut progress: ResMut<ConfigLoadProgress>,
    mut next_state: ResMut<NextState<AppState>>,
) {
    *profile = PlayerProfileSave::load_from_disk_or_default(&profile_storage.0);
    prefs.account_name = profile.account_name.clone();
    prefs.session_key = profile.session_key.clone();
    l10n.selected_lang_index = profile.lang_index;

    let assets_root = resolve_assets_root();
    let cfg_dir = assets_root.join("config");
    let manifest_props: Vec<String> = load_manifest_from_disk(&assets_root)
        .map(|m| m.0.props.into_iter().map(|p| p.name).collect())
        .unwrap_or_default();

    let bundle = load_small_configs_from_dir(&cfg_dir);
    apply_small_config_bundle(&mut configs, Some(&mut l10n), bundle);

    let guns_bg = configs.guns.clone();
    let melee_bg = configs.close_weapons.clone();
    let pool = IoTaskPool::get();
    let lang_task = pool.spawn(async move {
        let map = load_multilang_map_from_dir(&cfg_dir)?;
        let (items, catalog, starter_icons) =
            build_weapon_catalog_from_dir(&cfg_dir, &guns_bg, &melee_bg, &manifest_props);
        let ml_names = load_multilang_names_from_dir(&cfg_dir);
        Ok((map, items, catalog, starter_icons, ml_names))
    });

    commands.insert_resource(PendingMultilangTask(Some(lang_task)));
    progress.fraction = 0.45;
    progress.stage_label = "Streaming localization & catalog...".to_owned();
    progress.finished = false;
    progress.splash_elapsed_secs = 0.0;
    next_state.set_if_different(AppState::PreloadConfigs);
}

fn poll_config_preload(
    time: Res<Time>,
    mut ctx: PreloadStateCtx,
    mut lang_task_opt: Option<ResMut<PendingMultilangTask>>,
) {
    if *ctx.state.get() == AppState::PreloadConfigs && ctx.configs.loaded_small {
        ctx.next_state.set_if_different(AppState::LauncherSplash);
    }

    if let Some(ref mut holder) = lang_task_opt
        && let Some(ref mut task) = holder.0
        && let Some(res) = block_on(poll_once(task))
    {
        match res {
            Ok((map, items, catalog, starter_icons, ml_names)) => {
                ctx.l10n.by_key = map;
                ctx.configs.item_catalog_count = items.len();
                ctx.configs.item_cfgs = items;
                ctx.configs.weapon_catalog = catalog;
                ctx.configs.starter_item_icons = starter_icons;
                ctx.configs.multilang_names = ml_names;
            }
            Err(err) => ctx.configs.warnings.push(err),
        }
        ctx.configs.loaded_multilang = true;
        holder.0 = None;
        ctx.progress.fraction = 1.0;
        ctx.progress.stage_label = ctx.l10n.tr("加载中 . . .").to_owned();
        ctx.progress.finished = true;
    }

    if *ctx.state.get() == AppState::LauncherSplash && ctx.progress.finished {
        ctx.progress.splash_elapsed_secs += time.delta_secs().min(0.05);
    }
}

pub(crate) fn apply_small_config_bundle(
    configs: &mut GameConfigs,
    l10n: Option<&mut LocalizationDb>,
    bundle: SmallConfigBundle,
) {
    configs.native_consts = bundle.native_consts;
    configs.combat_consts = CombatConsts::from_values(&bundle.native_consts_bs);
    configs.native_consts_bs = bundle.native_consts_bs;
    configs.version = bundle.version;
    configs.res_config = bundle.res_config;
    configs.server_path = bundle.server_path;
    configs.server_list = bundle.server_list;
    configs.zhanju_cfgs = bundle.zhanju_cfgs;
    configs.zhanju_regions = bundle.zhanju_regions;
    configs.battle_maps = bundle.battle_maps;
    configs.map_icons = bundle.map_icons;
    if let Some(l10n) = l10n {
        l10n.index_entries = bundle.lang_indices;
    }
    configs.main_bgs = bundle.main_bgs;
    configs.load_descs = bundle.load_descs;
    configs.load_panels = bundle.load_panels;
    configs.strings = bundle.strings;
    configs.battle_loading_tips = bundle.battle_loading_tips;
    configs.close_weapons = bundle.close_weapons;
    configs.establish_roles = bundle.establish_roles;
    configs.guns = bundle.guns;
    configs.bullet_cfgs = bundle.bullet_cfgs;
    configs.bullet_trail_cfgs = bundle.bullet_trail_cfgs;
    configs.throw_cfgs = bundle.throw_cfgs;
    configs.action_cfgs = bundle.action_cfgs;
    configs.role_fashions = bundle.role_fashions;
    configs.equip_skin_cfgs = bundle.equip_skin_cfgs;
    configs.role_heads = bundle.role_heads;
    configs.skin_colors = bundle.skin_colors;
    configs.equip_cfgs = bundle.equip_cfgs;
    configs.cn_name_pools = bundle.cn_name_pools;
    configs.build_parts = bundle.build_parts;
    configs.tree_cfgs = bundle.tree_cfgs;
    configs.scene_cells = bundle.scene_cells;
    configs.effect_by_id = bundle
        .effect_cfgs
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();
    configs.effect_cfgs = bundle.effect_cfgs;
    configs.sound_by_id = bundle
        .sound_cfgs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id, i))
        .collect();
    configs.sound_by_name = bundle
        .sound_cfgs
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let stem = s
                .path
                .trim()
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_end_matches(".wav")
                .to_ascii_lowercase();
            (!stem.is_empty()).then_some((stem, i))
        })
        .collect();
    configs.sound_cfgs = bundle.sound_cfgs;
    configs.scene_sound_cfgs = bundle.scene_sound_cfgs;
    configs.foot_sound_ground_cfgs = bundle.foot_sound_ground_cfgs;
    configs.build_part_detect_cfgs = bundle.build_part_detect_cfgs;
    configs.build_skin_cfgs = bundle.build_skin_cfgs;
    configs.battle_level_cfgs = bundle.battle_level_cfgs;
    configs.turret_cfgs = bundle.turret_cfgs;
    configs.monster_cfgs = bundle.monster_cfgs;
    configs.port_boss_cfgs = bundle.port_boss_cfgs;
    configs.heli_monster_cfgs = bundle.heli_monster_cfgs;
    configs.tank_monster_cfgs = bundle.tank_monster_cfgs;
    configs.boss_refresh_cfgs = bundle.boss_refresh_cfgs;
    configs.vehicle_cfgs = bundle.vehicle_cfgs;
    configs.car_cfgs = bundle.car_cfgs;
    configs.plane_cfgs = bundle.plane_cfgs;
    configs.tank_cfgs = bundle.tank_cfgs;
    configs.ship_cfgs = bundle.ship_cfgs;
    configs.freighter_cfgs = bundle.freighter_cfgs;
    configs.vehicle_weapon_cfgs = bundle.vehicle_weapon_cfgs;
    configs.electric_turret_cfgs = bundle.electric_turret_cfgs;
    configs.battery_cfgs = bundle.battery_cfgs;
    configs.shortcut_keys = bundle.shortcut_keys;
    configs.pc_key_codes = bundle.pc_key_codes;
    configs.system_item_count = bundle.system_item_count;
    configs.drawing_cfgs = bundle.drawing_cfgs;
    configs.drawing_cfgs.extend(crate::crafting::smelting_drawings());
    configs.shop_cfgs = bundle.shop_cfgs;
    configs.newbee_shop_cfgs = bundle.newbee_shop_cfgs;
    configs.special_shop_cfgs = bundle.special_shop_cfgs;
    configs.talent_cfgs = bundle.talent_cfgs;
    configs.talent_physique_cfgs = bundle.talent_physique_cfgs;
    configs.talent_mental_cfgs = bundle.talent_mental_cfgs;
    configs.achievement_tasks = bundle.achievement_tasks;
    configs.achievement_effects = bundle.achievement_effects;
    configs.blueprint_build_items = bundle.blueprint_build_items;
    configs.army_group_levels = bundle.army_group_levels;
    configs.army_group_powers = bundle.army_group_powers;
    configs.seven_day_signins = bundle.seven_day_signins;
    configs.activity_tasks = bundle.activity_tasks;
    configs.daily_gift_cfgs = bundle.daily_gift_cfgs;
    configs.base_everyday_gift_cfgs = bundle.base_everyday_gift_cfgs;
    configs.blue_diamond_gift_cfgs = bundle.blue_diamond_gift_cfgs;
    configs.vip_levels = bundle.vip_levels;
    configs.season_cfgs = bundle.season_cfgs;
    configs.ladder_cfgs = bundle.ladder_cfgs;
    configs.role_head_frame_cfgs = bundle.role_head_frame_cfgs;
    configs.role_suit_skin_cfgs = bundle.role_suit_skin_cfgs;
    configs.equip_suit_skin_cfgs = bundle.equip_suit_skin_cfgs;
    configs.equip_part_cfgs = bundle.equip_part_cfgs;
    configs.equip_slot_cfgs = bundle.equip_slot_cfgs;
    configs.equip_slot_type_cfgs = bundle.equip_slot_type_cfgs;
    configs.gun_skin_cfgs = bundle.gun_skin_cfgs;
    configs.gun_effect_skin_cfgs = bundle.gun_effect_skin_cfgs;
    configs.accessory_skin_cfgs = bundle.accessory_skin_cfgs;
    configs.bomb_effect_skin_cfgs = bundle.bomb_effect_skin_cfgs;
    configs.penqi_skin_cfgs = bundle.penqi_skin_cfgs;
    configs.change_icon_cfgs = bundle.change_icon_cfgs;
    configs.drop_item_cfgs = bundle.drop_item_cfgs;
    configs.drop_item_detail_cfgs = bundle.drop_item_detail_cfgs;
    configs.chat_bubble_cfgs = bundle.chat_bubble_cfgs;
    configs.base_sign_skin_cfgs = bundle.base_sign_skin_cfgs;
    configs.swim_skin_cfgs = bundle.swim_skin_cfgs;
    configs.skin_label_cfgs = bundle.skin_label_cfgs;
    configs.skin_upgrade_cfgs = bundle.skin_upgrade_cfgs;
    configs.role_skin_upgrade_cfgs = bundle.role_skin_upgrade_cfgs;
    configs.look_model_hide_cfgs = bundle.look_model_hide_cfgs;
    configs.infor_panel_model_pos_cfgs = bundle.infor_panel_model_pos_cfgs;
    configs.quality_cfgs = bundle.quality_cfgs;
    configs.task_cfgs = bundle.task_cfgs;
    configs.talent_cfgs2 = bundle.talent_cfgs2;
    configs.talent_combined_cfgs = bundle.talent_combined_cfgs;
    configs.talent_equip_refresh_cfgs = bundle.talent_equip_refresh_cfgs;
    configs.talent_lottery_cfgs = bundle.talent_lottery_cfgs;
    configs.talent_reset_cfgs = bundle.talent_reset_cfgs;
    configs.talent_scheme_unlock_cfgs = bundle.talent_scheme_unlock_cfgs;
    configs.talent_title_prefix_cfgs = bundle.talent_title_prefix_cfgs;
    configs.talent_title_suffix_cfgs = bundle.talent_title_suffix_cfgs;
    configs.active_skill_cfgs = bundle.active_skill_cfgs;
    configs.skill_cfgs = bundle.skill_cfgs;
    configs.skill_infos = bundle.skill_infos;
    configs.community_cfgs = bundle.community_cfgs;
    configs.zhanju_mark_cfgs = bundle.zhanju_mark_cfgs;
    configs.help_info_cfgs = bundle.help_info_cfgs;
    configs.newbie_tips_mode_type_cfgs = bundle.newbie_tips_mode_type_cfgs;
    configs.newbie_tips_model_introduce_cfgs = bundle.newbie_tips_model_introduce_cfgs;
    configs.competion_info_cfgs = bundle.competion_info_cfgs;
    configs.competition_rewards = bundle.competition_rewards;
    configs.image_and_text_reminder_cfgs = bundle.image_and_text_reminder_cfgs;
    configs.community_server_cfgs = bundle.community_server_cfgs;
    configs.matchmaking_cfgs = bundle.matchmaking_cfgs;
    configs.air_drop_box_cfgs = bundle.air_drop_box_cfgs;
    configs.craft_recipe_cfgs = bundle.craft_recipe_cfgs;
    configs.friend_relationship_cfgs = bundle.friend_relationship_cfgs;
    configs.forbid_tips_cfgs = bundle.forbid_tips_cfgs;
    configs.kill_effect_cfgs = bundle.kill_effect_cfgs;
    configs.heat_effect_cfgs = bundle.heat_effect_cfgs;
    configs.interfere_effect_cfgs = bundle.interfere_effect_cfgs;
    configs.map_image_cfgs = bundle.map_image_cfgs;
    configs.map_tips_area_cfgs = bundle.map_tips_area_cfgs;
    configs.vehicle_fuel_cfgs = bundle.vehicle_fuel_cfgs;
    configs.warnings.extend(bundle.warnings);
    configs.loaded_small = true;
}

/// Loads all decoded APK config tables into [`GameConfigs`] synchronously for unit tests.
#[cfg(test)]
pub fn load_small_configs_for_tests() -> GameConfigs {
    let mut configs = GameConfigs::default();
    let bundle = load_small_configs_from_dir(Path::new("assets/config"));
    apply_small_config_bundle(&mut configs, None, bundle);
    configs
}

/// `cfg.ItemCfg`, which boot otherwise streams in: a headless GlobalServer
/// needs it to know which offers the lobby sells.
pub fn load_item_cfgs(configs: &mut GameConfigs) {
    let cfg_dir = resolve_assets_root().join("config");
    configs.item_cfgs =
        build_weapon_catalog_from_dir(&cfg_dir, &configs.guns, &configs.close_weapons, &[]).0;
}

#[cfg(test)]
pub fn load_item_configs_for_tests() -> GameConfigs {
    let mut configs = load_small_configs_for_tests();
    load_item_cfgs(&mut configs);
    assert!(!configs.item_cfgs.is_empty());
    configs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_written_gun_rows_agree_with_the_generated_ones() {
        use crate::ported::cfg::gun_cfg;
        let assets = resolve_assets_root();
        let generated = gun_cfg::load(&assets).unwrap();
        let text = std::fs::read_to_string(assets.join(gun_cfg::FILE)).unwrap();
        let hand: DecodedOcFile<GunCfgEntry> = serde_json::from_str(&text).unwrap();
        assert_eq!(hand.records.len(), generated.len());
        for (g, h) in generated.iter().zip(&hand.records) {
            macro_rules! same {
                ($($field:ident),+) => {
                    $(assert_eq!(h.$field, g.$field, "gun {}: {}", g.id, stringify!($field));)+
                };
            }
            same!(id, name, gun_type, gun_type_name, can_auto, can_lianfa, lianfa_bullet_num);
            same!(sandan_bullet_num, gravity, bullet_down, bullet_ids, build_bullet_id);
            same!(factors, move_speed_factors, aim_zhan, aim_dun, aim_pa, aim_zhan_rush);
            same!(aim_dun_rush, shoot_zhan, shoot_dun, shoot_pa, change_bullet_zhan);
            same!(change_bullet_pa, zhuangtian_zhan01, zhuangtian_pa01, anim_swim_aim);
            same!(anim_swim_shoot, anim_swim_reload, use_in_water, sound_setting_path);
            same!(show_in_store, main_panel_aim, effects, audios);
            // Integers in the class; the hand-written rows read them as floats.
            assert_eq!(h.lianfa_bullet_interval, g.lianfa_bullet_interval as f32);
            assert_eq!(h.zero_point_distance, g.zero_point_distance as f32);
        }
    }

    #[test]
    fn parses_res_config_and_server_list_xml() {
        let res = parse_res_config("ResRootPath = res/\nIsOpenResDivide = false\n");
        assert_eq!(res.res_root_path, "res/");
        assert!(!res.is_open_res_divide);

        let xml = r#"<root>
            <server id="167" type="0" name="Lite_review" gateurl="gate-review.wmcqlite.com" port="9211" status="0" shenhe="1"/>
            <region id ="1" name="Recommended" serverList="51"/>
        </root>"#;
        let list = parse_server_list_xml(xml);
        assert_eq!(list.servers.len(), 1);
        assert_eq!(list.servers[0].id, 167);
        assert_eq!(list.servers[0].mode, ServerModeType::Building);
        assert_eq!(list.servers[0].port, 9211);
        assert_eq!(list.servers[0].status, ServerStatus::Recommended);
        assert_eq!(list.servers[0].shenhe, 1);
        assert_eq!(list.regions.len(), 1);
    }

    #[test]
    fn loads_real_exported_config_files_from_assets() {
        let cfg_dir = Path::new("assets/config");
        let small = load_small_configs_from_dir(cfg_dir);
        assert_eq!(small.version.str_v, "3.14.0.0");
        assert!(
            small.server_list.servers.iter().any(|s| s.id == 167 && s.name == "Lite_review"),
            "serverList.xml must include server 167 Lite_review"
        );
        assert!(
            !small
                .server_list
                .servers
                .iter()
                .any(|s| s.name.contains("Localhost 100P")),
            "server_list must not contain synthetic Localhost 100P mock entries"
        );
        assert!(
            small.server_path.gs_server_list_addr.contains("serverList.xml"),
            "addressconfig GsServerListAddr must parse"
        );
        assert!(
            small.server_path.auth_server_address.contains("sclogin"),
            "addressconfig AuthServerAddress must parse"
        );
        assert!(!small.server_path.pc_res_addr.is_empty());
        assert!(!small.server_path.android_res_addr.is_empty());
        assert!(
            !small.lang_indices.is_empty(),
            "MultiLanguageIndexCfg must load"
        );
        assert!(!small.close_weapons.is_empty(), "CloseWeaponCfg must load");
        assert!(small.warnings.is_empty(), "warnings: {:?}", small.warnings);

        let map = load_multilang_map_from_dir(cfg_dir).expect("MultiLanguageCfg.json must load");
        let l10n = LocalizationDb {
            index_entries: small.lang_indices,
            by_key: map,
            selected_lang_index: 8,
        };
        assert_eq!(l10n.tr("开始游戏"), "Почати гру");
        assert_eq!(small.establish_roles.len(), 16);
        assert!(!small.guns.is_empty());
        assert!(!small.bullet_cfgs.is_empty(), "BulletCfg must load");
        assert!(
            !small.bullet_trail_cfgs.is_empty(),
            "BulletTrailCfg must load"
        );
        assert!(!small.action_cfgs.is_empty(), "ActionCfg must load");
        assert!(!small.skin_colors.is_empty());
        assert!(!small.role_heads.is_empty());
        assert!(!small.role_fashions.is_empty());
        assert!(!small.turret_cfgs.is_empty(), "TurretCfg must load");
        assert!(!small.monster_cfgs.is_empty(), "MonsterCfg must load");
        assert!(
            !small.port_boss_cfgs.is_empty(),
            "PortBossMonsterCfg must load"
        );
        assert!(!small.vehicle_cfgs.is_empty(), "VehicleCfg must load");
        assert!(!small.car_cfgs.is_empty(), "CarCfg must load");
        assert!(!small.plane_cfgs.is_empty(), "PlaneCfg must load");
        assert!(
            !small.electric_turret_cfgs.is_empty(),
            "ElectricTurretCfg must load"
        );
        assert!(
            !small.battery_cfgs.is_empty(),
            "BatteryCapacityCfg must load"
        );
        assert!(!small.shortcut_keys.is_empty(), "ShortCutKeysCfg must load");
        assert!(!small.pc_key_codes.is_empty(), "PCKeyCodeCfg must load");
        assert!(!small.shop_cfgs.is_empty(), "ShopCfg must load");
        assert!(!small.talent_cfgs.is_empty(), "TalentCfg must load");
        assert!(!small.talent_physique_cfgs.is_empty(), "TalentPhysiqueCfg must load");
        assert!(!small.talent_mental_cfgs.is_empty(), "TalentMentalCfg must load");
        assert!(!small.achievement_tasks.is_empty(), "AchievementTaskCfg must load");
        assert!(!small.achievement_effects.is_empty(), "AchievementLevelEffectCfg must load");
        assert!(!small.blueprint_build_items.is_empty(), "BluePrintBuildItems must load");
        assert!(!small.army_group_levels.is_empty(), "ArmyGroupLevel must load");
        assert!(!small.army_group_powers.is_empty(), "ArmyGroupPower must load");
        assert!(!small.seven_day_signins.is_empty(), "SevenDaysSignInCfg must load");
        assert!(!small.activity_tasks.is_empty(), "ActivityPanelTaskCfg must load");
        assert!(!small.season_cfgs.is_empty(), "SeasonCfg must load");
        assert!(!small.ladder_cfgs.is_empty(), "LadderCfg must load");
        assert_eq!(small.load_panels.len(), 2, "LoadPanelCfg must load its 2 backdrops");
        assert!(
            small.strings.contains_key(&435),
            "Strings must contain ID 435"
        );
        assert!(
            small.strings.contains_key(&436),
            "Strings must contain ID 436"
        );
        assert!(
            small.strings.contains_key(&445),
            "Strings must contain ID 445"
        );
        assert!(
            small.strings.contains_key(&446),
            "Strings must contain ID 446"
        );
        assert!(
            !small.battle_loading_tips.is_empty(),
            "BattleLoadingTipsCfg must load"
        );
        assert_eq!(
            GameConfigs::resolve_load_panel_texture_asset("texture/loading_8").as_deref(),
            Some("ui/Loading_8.png")
        );

        let gc = GameConfigs {
            strings: small.strings,
            ..default()
        };
        let raw_l10n = LocalizationDb {
            selected_lang_index: -1,
            ..default()
        };
        assert_eq!(
            gc.get_string(&raw_l10n, 436, &["1.00M", "2.00M"]),
            "1.00M/2.00M"
        );

        let (items, catalog, starter_icons) = build_weapon_catalog_from_dir(
            cfg_dir,
            &small.guns,
            &small.close_weapons,
            &["wq_m4_1".to_owned(), "wq_bq_1".to_owned()],
        );
        assert!(items.len() > 10_000, "ItemCfg.json must load 16k+ items");
        assert_eq!(small.drawing_cfgs.len(), 537);
        let bandage = items.iter().find(|item| item.id == 55101).unwrap();
        assert_eq!(bandage.child_type, 32);
        assert_eq!(bandage.max_pile_num, 10);
        assert_eq!(bandage.extras[0], 20.0);
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].item_id, 52231);
        assert_eq!(
            starter_icons.get(&20500).map(String::as_str),
            Some("head1/man_fa_2_1")
        );
        assert!(!small.equip_cfgs.is_empty(), "EquipCfg.json must load");
        assert!(
            !small.cn_name_pools[1].is_empty(),
            "Name2Cfg.json must load"
        );
    }

    #[test]
    fn roundtrips_player_profile_save_json() {
        let tmp = std::env::temp_dir().join("bevy_zero_game_profile_test.json");
        let _ = std::fs::remove_file(&tmp);

        let profile = PlayerProfileSave {
            account_name: "Andlua_Test".to_owned(),
            sex_male: false,
            equipped_prop_idx: 6,
            gold: 9999,
            fps_tier: 3,
            music_volume: 0.25,
            ..Default::default()
        };
        profile
            .save_to_disk(&tmp)
            .expect("save_to_disk must succeed");
        let loaded = PlayerProfileSave::load_from_disk_or_default(&tmp);
        assert_eq!(profile, loaded);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn role_snapshots_isolate_accounts_and_servers_and_keep_preferences() {
        let mut profile = PlayerProfileSave {
            music_volume: 0.23,
            ..Default::default()
        };
        assert!(!profile.activate_role("Account_A", 10));
        assert!(profile.role_name.is_empty());
        profile.role_name = "角色A".to_owned();
        profile.sex_male = false;
        profile.gold = 725;
        profile.complete_role_creation("Account_A", 10);
        profile.role_name = "Renamed".to_owned();
        assert!(!profile.activate_role("Account_B", 10));
        assert!(!profile.has_saved_role("Account_B", 10));
        assert!(profile.role_name.is_empty());
        assert!(profile.sex_male);
        profile.role_name = "Role_B".to_owned();
        profile.complete_role_creation("Account_B", 10);
        assert!(!profile.activate_role("Account_A", 11));
        assert!(profile.activate_role("Account_A", 10));
        assert_eq!(profile.account_name, "Account_A");
        assert_eq!(profile.role_name, "Renamed");
        assert!(!profile.sex_male);
        assert_eq!(profile.gold, 725);
        assert_eq!(profile.music_volume, 0.23);
        assert!(profile.activate_role("Account_B", 10));
        assert_eq!(profile.role_name, "Role_B");
    }

    /// A schema 2 profile as the game wrote it at commit 5c181f3, with no value left at its
    /// default. It still has the `unassigned_legacy_role` key that was written then.
    const PROFILE_SCHEMA_2: &str = include_str!("config/fixtures/profile_schema2.json");

    #[test]
    fn a_schema_2_profile_loads_every_value_it_was_written_with() {
        let profile = PlayerProfileSave::decode_json(PROFILE_SCHEMA_2).expect("schema 2");
        let mut written: serde_json::Value = serde_json::from_str(PROFILE_SCHEMA_2).expect("json");
        let removed = written.as_object_mut().expect("object").remove("unassigned_legacy_role");
        assert_eq!(removed, Some(serde_json::Value::Null));
        // Every other key is read into a field and written back with the same value.
        assert_eq!(serde_json::to_value(&profile).expect("serialize"), written);
        assert!(profile.has_saved_role("Account_A", 10));
        assert!(profile.has_saved_role("Account_B", 42));
        assert!(!profile.has_saved_role("Account_B", 10));
    }

    #[test]
    fn a_profile_of_an_older_or_no_schema_is_refused_and_preserved() {
        let tmp = std::env::temp_dir().join(format!(
            "bevy_zero_game_old_profile_{}.json",
            std::process::id()
        ));
        for old in [
            r#"{"account_name":"OldNickname","gold":4321}"#,
            r#"{"schema_version":1,"account_name":"OldNickname","gold":4321}"#,
        ] {
            std::fs::write(&tmp, old).expect("old fixture");
            let loaded = PlayerProfileSave::load_from_disk_or_default(&tmp);
            assert_eq!(loaded.gold, PlayerProfileSave::default().gold);
            assert!(loaded.save_to_disk(&tmp).is_err());
            assert_eq!(std::fs::read_to_string(&tmp).expect("preserved"), old);
        }
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn saving_snapshots_active_role_and_future_schema_is_preserved() {
        let tmp = std::env::temp_dir().join("bevy_zero_game_role_snapshot_test.json");
        let mut profile = PlayerProfileSave::default();
        profile.activate_role("Account_A", 10);
        profile.role_name = "Created".to_owned();
        profile.complete_role_creation("Account_A", 10);
        profile.role_name = "Renamed".to_owned();
        profile.save_to_disk(&tmp).expect("save active role");
        let mut restored = PlayerProfileSave::load_from_disk_or_default(&tmp);
        assert!(restored.activate_role("Account_A", 10));
        assert_eq!(restored.role_name, "Renamed");
        let future = r#"{"schema_version":3,"account_name":"FutureAccount"}"#;
        std::fs::write(&tmp, future).expect("future fixture");
        let rejected = PlayerProfileSave::load_from_disk_or_default(&tmp);
        assert!(rejected.save_to_disk(&tmp).is_err());
        assert_eq!(
            std::fs::read_to_string(&tmp).expect("preserved future save"),
            future
        );
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn roundtrips_base_save_and_keybinds() {
        let tmp = std::env::temp_dir().join("bevy_zero_game_base_save_test.json");
        let _ = std::fs::remove_file(&tmp);

        let base = BaseSaveData {
            wood: 420,
            stone: 210,
            iron: 88,
            fiber: 55,
            ammo: 120,
            bandages: 4,
            generator_fuel: 750,
            structures: vec![SavedStructureEntry {
                part_id: 505_117,
                ready_in: 42,
                x: 4.2,
                y: 12.0,
                z: -8.4,
                yaw_deg: 270,
                hp: 200_000,
                max_hp: 200_000,
                is_open: true,
                fuel: 750,
                fuel_secs: Some(3600),
                charge_wh: 2000,
                ammo: 30,
                contents: vec![SavedStack { item_id: 50001, amount: 100, durability: 0 }],
                name: "Stash".to_owned(),
                lock_code: "0123".to_owned(),
                turned_off: true,
                upkeep_secs: 1800,
            }],
            learned_drawings: [57008].into(),
            player: SavedPlayerState {
                equipment: [54001, 0, 0, 0, 0, 0, 0, 0, 0],
                safe_box: [SavedStack { item_id: 55101, amount: 3, durability: 0 }; 4],
                corruption: 40,
                worn: vec![SavedWornItem { item_id: 54001, left: 450 }],
                quest: SavedQuest { group: 50901, counts: [1, 2, 0, 0] },
                needs: Some([320, 45]),
                death: Some(SavedDeath {
                    map_id: 3,
                    x: 1.5,
                    y: 2.0,
                    z: -3.25,
                    killer_kind: 1,
                    killer_name: "Hunter".to_owned(),
                    weapon_item: 52001,
                    body_part: 2,
                    lost: vec![(50001, 120)],
                    secs_left: 42.5,
                }),
            },
            deployed_vehicles: vec![SavedVehicle { cfg_id: 86300, hp: 500, fuel: 12.5, map_id: 3, ..Default::default() }],
            ..Default::default()
        };
        base.save_atomic(&tmp).expect("save_atomic must succeed");
        let loaded = BaseSaveData::load_from_disk(&tmp).expect("load_from_disk must decode");
        assert_eq!(base, loaded);

        let mut kb = KeybindProfile::preset(1);
        assert_eq!(kb.interact_key, "KeyE");
        assert_eq!(
            KeybindProfile::keycode(&kb.interact_key),
            bevy::prelude::KeyCode::KeyE
        );
        kb.cycle_interact_key();
        assert_eq!(kb.interact_key, "KeyO");

        let _ = std::fs::remove_file(&tmp);
    }

    /// A version 3 base save as the game wrote it at commit 5c181f3.
    const BASE_SAVE_V3: &str = include_str!("config/fixtures/base_v3.json");

    #[test]
    fn a_v3_base_save_is_not_loaded_and_is_replaced() {
        let tmp = temp_base("base_v3", BASE_SAVE_V3);
        assert_eq!(BaseSaveData::load_from_disk(&tmp), None);
        assert!(matches!(decode_base_save(BASE_SAVE_V3), Ok(DecodedBaseSave::OldFormat(3))));
        let base = BaseSaveData { map_id: 3, ..Default::default() };
        base.save_atomic(&tmp).expect("replace the old file");
        let loaded = BaseSaveData::load_from_disk(&tmp);
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(loaded, Some(base));
        // The same account on the same server finds the file where it was left.
        let data_dir = PlayerProfileSave::resolve_save_path();
        assert_eq!(
            BaseSaveData::resolve_role_save_path("Account_A", 7),
            data_dir.parent().expect("parent").join("bases/7/fc1e171cba95c148.json")
        );
    }

    /// A version 4 save as the game wrote it before step 9 added its fields.
    #[test]
    fn a_v4_save_from_before_the_new_fields_loads() {
        let path = temp_base(
            "base_v4_old",
            r#"{
                "version": 4,
                "wood": 90, "stone": 12, "iron": 7, "fiber": 30, "ammo": 60, "bandages": 2,
                "map_id": 3,
                "generator_fuel": 512,
                "structures": [
                    {"part_id": 24000, "x": 4.2, "y": 12.0, "z": -8.4, "yaw_deg": 180,
                     "hp": 180, "max_hp": 240, "is_open": true, "fuel": 512}
                ],
                "owner_key": {"account_name": "Account_A", "server_id": 0},
                "inventory": {"50001": 90},
                "craft_queue": {"entries": []}
            }"#,
        );
        let loaded = BaseSaveData::load_from_disk(&path).expect("an older v4 save loads");
        let _ = std::fs::remove_file(&path);
        assert_eq!((loaded.map_id, loaded.structures.len(), loaded.wood), (3, 1, 90));
        assert_eq!(loaded.structures[0].fuel, 512);
        assert_eq!(loaded.structures[0].fuel_secs, None);
        assert!(loaded.structures[0].contents.is_empty() && loaded.structures[0].lock_code.is_empty());
        assert!(loaded.learned_drawings.is_empty() && loaded.deployed_vehicles.is_empty() && loaded.super_ores.is_empty());
        assert_eq!(loaded.player, SavedPlayerState::default());
    }

    /// A version 2 base save as the game wrote it before version 3: a generator and a tier 3 wall.
    const BASE_SAVE_V2: &str = r#"{
        "version": 2,
        "wood": 90, "stone": 12, "iron": 7, "fiber": 30, "ammo": 60, "bandages": 2,
        "generator_fuel": 512,
        "structures": [
            {"kind": 8, "tier": 1, "x": 4.2, "y": 12.0, "z": -8.4, "yaw_steps": 2,
             "hp": 180, "max_hp": 240, "is_open": true, "fuel": 512},
            {"kind": 1, "tier": 3, "x": 8.4, "y": 12.5, "z": -8.4, "yaw_steps": 1,
             "hp": 450, "max_hp": 600, "is_open": false, "fuel": 0}
        ],
        "owner_key": {"account_name": "Account_A", "server_id": 0},
        "inventory": {"50001": 90, "50006": 12, "50008": 7},
        "craft_queue": {"entries": []}
    }"#;

    fn temp_base(name: &str, body: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!("bevy_zero_game_{name}_{}.json", std::process::id()));
        std::fs::write(&tmp, body).expect("write base fixture");
        tmp
    }

    #[test]
    fn a_version_2_base_save_gives_no_base_and_the_next_save_replaces_it() {
        let tmp = temp_base("base_v2", BASE_SAVE_V2);
        assert_eq!(BaseSaveData::load_from_disk(&tmp), None);
        assert!(matches!(decode_base_save(BASE_SAVE_V2), Ok(DecodedBaseSave::OldFormat(2))));
        // A file without a version is version 1.
        assert!(matches!(decode_base_save("{\"wood\": 5}"), Ok(DecodedBaseSave::OldFormat(1))));

        // It belongs to Account_A, but an old file is replaced whoever writes.
        BaseSaveData::default().save_atomic(&tmp).expect("replace the old file");
        let loaded = BaseSaveData::load_from_disk(&tmp).expect("version 4 loads");
        let _ = std::fs::remove_file(&tmp);
        assert_eq!((loaded.version, loaded.structures.len()), (4, 0));
    }

    #[test]
    fn a_base_save_is_not_replaced_when_newer_damaged_or_of_another_owner() {
        let owner = |name: &str| Some(LocalRoleKey { account_name: name.to_owned(), server_id: 0 });
        let mine = BaseSaveData { owner_key: owner("Account_A"), ..Default::default() };
        for (body, refused) in [
            ("{\"version\": 5}", "unsupported base save version 5"),
            ("{\"version\": 0}", "unsupported base save version 0"),
            ("{\"version\": \"4\"}", "not a number"),
            ("[]", "not a JSON object"),
            ("{\"version\": 4, \"structures\": [{\"part_id\": 24000}]}", "missing field"),
            ("{\"version\": 4, ", "EOF"),
            (
                "{\"version\": 4, \"owner_key\": {\"account_name\": \"Account_B\", \"server_id\": 0}}",
                "another owner",
            ),
        ] {
            let tmp = temp_base("base_refused", body);
            let error = mine.save_atomic(&tmp).expect_err(body);
            assert!(error.contains(refused), "{body}: {error}");
            assert_eq!(std::fs::read_to_string(&tmp).expect("kept"), body);
            let _ = std::fs::remove_file(&tmp);
        }
        let tmp = temp_base("base_own", "{\"version\": 4}");
        let theirs = BaseSaveData { owner_key: owner("Account_B"), ..Default::default() };
        std::fs::write(&tmp, serde_json::to_string(&theirs).expect("serialize")).expect("write");
        assert!(mine.save_atomic(&tmp).is_err());
        theirs.save_atomic(&tmp).expect("the owner replaces the file");
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn loads_real_effect_audio_build_detect_skin_and_battle_level_configs() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        apply_small_config_bundle(&mut configs, None, bundle);

        assert_eq!(configs.effect_cfgs.len(), 974);
        assert_eq!(configs.sound_cfgs.len(), 1058);
        assert_eq!(configs.scene_sound_cfgs.len(), 1136);
        assert_eq!(configs.foot_sound_ground_cfgs.len(), 44);
        assert_eq!(configs.build_part_detect_cfgs.len(), 3);
        assert_eq!(configs.build_skin_cfgs.len(), 1371);
        assert_eq!(configs.battle_level_cfgs.len(), 15);
        assert_eq!(configs.build_parts.len(), 667);

        let door_detect = configs
            .build_part_detect_cfgs
            .iter()
            .find(|d| d.id_or_type == 24056)
            .expect("24056 detect entry");
        assert_eq!(door_detect.include_part_type, vec![6, 3]);

        assert!(configs.effect_cfg(1).is_some());
        assert!(configs.sound_cfg(1).is_some());
        assert!(configs.sound_cfg_by_name("ui_dianji").is_some());
        assert!(configs.build_part_cfg(24000).is_some());
        assert!(!configs.build_skins_for(26006).is_empty());
        assert_eq!(configs.battle_level_cfg(1).map(|l| l.exp), Some(8400));
    }

    #[test]
    fn loads_hero_skin_talent2_and_war_subpanel_configs() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        apply_small_config_bundle(&mut configs, None, bundle);

        assert!(!configs.role_head_frame_cfgs.is_empty());
        assert!(!configs.role_suit_skin_cfgs.is_empty());
        assert!(!configs.equip_suit_skin_cfgs.is_empty());
        assert!(!configs.gun_skin_cfgs.is_empty());
        assert!(!configs.look_model_hide_cfgs.is_empty());
        assert!(!configs.talent_cfgs2.is_empty());
        assert!(!configs.talent_combined_cfgs.is_empty());
        assert!(!configs.talent_scheme_unlock_cfgs.is_empty());
        assert!(!configs.talent_title_prefix_cfgs.is_empty());
        assert!(!configs.talent_title_suffix_cfgs.is_empty());
        assert!(!configs.active_skill_cfgs.is_empty());
        assert!(!configs.community_cfgs.is_empty());
        assert!(!configs.help_info_cfgs.is_empty());
        assert!(!configs.newbie_tips_model_introduce_cfgs.is_empty());
        assert!(!configs.competion_info_cfgs.is_empty());
        assert!(!configs.friend_relationship_cfgs.is_empty());
        assert!(!configs.image_and_text_reminder_cfgs.is_empty());
        assert!(configs.role_fashions.iter().any(|r| r.need_id != 0 || !r.root.is_empty()));
    }
}
