//! Loaders for the asset root, the APK boot files and the decoded config tables.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::*;

#[derive(Debug, Clone, Deserialize, Default)]
struct SceneCellFile {
    #[serde(default)]
    cells: Vec<SceneCellEntry>,
}

pub(crate) struct SmallConfigBundle {
    pub(super) native_consts: HashMap<String, serde_json::Value>,
    pub(super) native_consts_bs: HashMap<String, serde_json::Value>,
    pub(super) version: VersionInfo,
    pub(super) res_config: ResConfigData,
    pub(super) server_path: ServerPath,
    pub(super) server_list: ServerListData,
    pub(super) zhanju_cfgs: Vec<ZhanJuCfgEntry>,
    pub(super) zhanju_regions: Vec<ZhanjuRegionCfgEntry>,
    pub(super) battle_maps: Vec<BattleMapCfgEntry>,
    pub(super) map_icons: Vec<MapIconCfgEntry>,
    pub(super) lang_indices: Vec<MultiLanguageIndexEntry>,
    pub(super) main_bgs: Vec<MainBgEntry>,
    pub(super) load_descs: Vec<LoadDescEntry>,
    pub(super) load_panels: Vec<LoadPanelCfgEntry>,
    pub(super) strings: HashMap<i32, String>,
    pub(super) battle_loading_tips: Vec<BattleLoadingTipEntry>,
    pub(super) close_weapons: Vec<CloseWeaponEntry>,
    pub(super) establish_roles: Vec<EstablishRoleEntry>,
    pub(super) guns: Vec<GunCfgEntry>,
    pub(super) bullet_cfgs: Vec<BulletCfgEntry>,
    pub(super) bullet_trail_cfgs: Vec<BulletTrailCfgEntry>,
    pub(super) throw_cfgs: Vec<ThrowCfgEntry>,
    pub(super) action_cfgs: Vec<ActionCfgEntry>,
    pub(super) role_fashions: Vec<RoleFashionEntry>,
    pub(super) equip_skin_cfgs: Vec<EquipSkinCfgEntry>,
    pub(super) role_heads: Vec<RoleHeadEntry>,
    pub(super) skin_colors: Vec<SkinColorEntry>,
    pub(super) equip_cfgs: Vec<EquipCfgEntry>,
    pub(super) cn_name_pools: [Vec<String>; 5],
    pub(super) build_parts: Vec<BuildPartEntry>,
    pub(super) tree_cfgs: Vec<TreeCfgEntry>,
    pub(super) scene_cells: Vec<SceneCellEntry>,
    pub(super) effect_cfgs: Vec<EffectCfgEntry>,
    pub(super) sound_cfgs: Vec<SoundCfgEntry>,
    pub(super) scene_sound_cfgs: Vec<SceneSoundCfgEntry>,
    pub(super) foot_sound_ground_cfgs: Vec<FootSoundGroundTextureCfgEntry>,
    pub(super) build_part_detect_cfgs: Vec<BuildPartDetectCfgEntry>,
    pub(super) build_skin_cfgs: Vec<BuildSkinCfgEntry>,
    pub(super) battle_level_cfgs: Vec<BattleLevelCfgEntry>,
    pub(super) turret_cfgs: Vec<TurretCfgEntry>,
    pub(super) monster_cfgs: Vec<MonsterCfgEntry>,
    pub(super) port_boss_cfgs: Vec<PortBossMonsterEntry>,
    pub(super) heli_monster_cfgs: Vec<HelicopterMonsterCfgEntry>,
    pub(super) tank_monster_cfgs: Vec<TankMonsterCfgEntry>,
    pub(super) boss_refresh_cfgs: Vec<BaseBossRefreshTimeCfgEntry>,
    pub(super) vehicle_cfgs: Vec<VehicleCfgEntry>,
    pub(super) car_cfgs: Vec<CarCfgEntry>,
    pub(super) plane_cfgs: Vec<PlaneCfgEntry>,
    pub(super) tank_cfgs: Vec<TankCfgEntry>,
    pub(super) ship_cfgs: Vec<ShipCfgEntry>,
    pub(super) freighter_cfgs: Vec<FreighterCfgEntry>,
    pub(super) vehicle_weapon_cfgs: Vec<VehicleWeaponCfgEntry>,
    pub(super) electric_turret_cfgs: Vec<ElectricTurretCfgEntry>,
    pub(super) battery_cfgs: Vec<BatteryCapacityCfgEntry>,
    pub(super) shortcut_keys: Vec<ShortCutKeysEntry>,
    pub(super) pc_key_codes: Vec<PcKeyCodeEntry>,
    pub(super) system_item_count: usize,
    pub(super) drawing_cfgs: Vec<DrawingCfgEntry>,
    pub(super) shop_cfgs: Vec<ShopCfgEntry>,
    pub(super) newbee_shop_cfgs: Vec<NewbeeShopCfgEntry>,
    pub(super) special_shop_cfgs: Vec<SpecialShopCfgEntry>,
    pub(super) talent_cfgs: Vec<TalentCfgEntry>,
    pub(super) talent_physique_cfgs: Vec<TalentTierCfgEntry>,
    pub(super) talent_mental_cfgs: Vec<TalentTierCfgEntry>,
    pub(super) achievement_tasks: Vec<AchievementTaskCfgEntry>,
    pub(super) achievement_effects: Vec<AchievementLevelEffectCfgEntry>,
    pub(super) blueprint_build_items: Vec<BluePrintBuildItemEntry>,
    pub(super) army_group_levels: Vec<ArmyGroupLevelEntry>,
    pub(super) army_group_powers: Vec<ArmyGroupPowerEntry>,
    pub(super) seven_day_signins: Vec<SevenDaysSignInEntry>,
    pub(super) activity_tasks: Vec<ActivityPanelTaskEntry>,
    pub(super) daily_gift_cfgs: Vec<DaylyGiftCfgEntry>,
    pub(super) base_everyday_gift_cfgs: Vec<BaseEverydayGiftCfgEntry>,
    pub(super) blue_diamond_gift_cfgs: Vec<BlueDiamondGiftCfgEntry>,
    pub(super) vip_levels: Vec<VipLevelEntry>,
    pub(super) season_cfgs: Vec<SeasonCfgEntry>,
    pub(super) ladder_cfgs: Vec<LadderCfgEntry>,
    pub(super) role_head_frame_cfgs: Vec<RoleHeadFrameCfgEntry>,
    pub(super) role_suit_skin_cfgs: Vec<RoleSuitSkinCfgEntry>,
    pub(super) equip_suit_skin_cfgs: Vec<EquipSuitSkinCfgEntry>,
    pub(super) equip_part_cfgs: Vec<EquipPartCfgEntry>,
    pub(super) equip_slot_cfgs: Vec<EquipSlotCfgEntry>,
    pub(super) equip_slot_type_cfgs: Vec<EquipSlotTypeCfgEntry>,
    pub(super) gun_skin_cfgs: Vec<GunSkinCfgEntry>,
    pub(super) gun_effect_skin_cfgs: Vec<GunEffectSkinCfgEntry>,
    pub(super) accessory_skin_cfgs: Vec<AccessorySkinCfgEntry>,
    pub(super) bomb_effect_skin_cfgs: Vec<BombEffectSkinCfgEntry>,
    pub(super) penqi_skin_cfgs: Vec<PenQiSkinCfgEntry>,
    pub(super) change_icon_cfgs: Vec<ChangeIconCfgEntry>,
    pub(super) drop_item_cfgs: Vec<DropItemCfgEntry>,
    pub(super) drop_item_detail_cfgs: Vec<DropItemDetailCfgEntry>,
    pub(super) chat_bubble_cfgs: Vec<ChatBubbleCfgEntry>,
    pub(super) base_sign_skin_cfgs: Vec<BaseSignSkinCfgEntry>,
    pub(super) swim_skin_cfgs: Vec<SwimSkinCfgEntry>,
    pub(super) skin_label_cfgs: Vec<SkinLabelCfgEntry>,
    pub(super) skin_upgrade_cfgs: Vec<SkinUpgradeCfgEntry>,
    pub(super) role_skin_upgrade_cfgs: Vec<RoleSkinUpgradeCfgEntry>,
    pub(super) look_model_hide_cfgs: Vec<LookModelHideCfgEntry>,
    pub(super) infor_panel_model_pos_cfgs: Vec<InforPanelModelPosCfgEntry>,
    pub(super) quality_cfgs: Vec<QualityCfgEntry>,
    pub(super) task_cfgs: Vec<TaskCfgEntry>,
    pub(super) talent_cfgs2: Vec<TalentCfg2Entry>,
    pub(super) talent_combined_cfgs: Vec<TalentCombinedCfgEntry>,
    pub(super) talent_equip_refresh_cfgs: Vec<TalentEquipRefreshCfgEntry>,
    pub(super) talent_lottery_cfgs: Vec<TalentLotteryCfgEntry>,
    pub(super) talent_reset_cfgs: Vec<TalentResetCfgEntry>,
    pub(super) talent_scheme_unlock_cfgs: Vec<TalentSchemeUnlockCfgEntry>,
    pub(super) talent_title_prefix_cfgs: Vec<TalentTitlePrefixCfgEntry>,
    pub(super) talent_title_suffix_cfgs: Vec<TalentTitleSuffixCfgEntry>,
    pub(super) active_skill_cfgs: Vec<ActiveSkillCfgEntry>,
    pub(super) skill_cfgs: Vec<SkillCfgEntry>,
    pub(super) skill_infos: Vec<SkillInfoEntry>,
    pub(super) community_cfgs: Vec<CommunityCfgEntry>,
    pub(super) zhanju_mark_cfgs: Vec<ZhanJuMarkCfgEntry>,
    pub(super) help_info_cfgs: Vec<HelpInfoCfgEntry>,
    pub(super) newbie_tips_mode_type_cfgs: Vec<NewbieTipsModeTypeCfgEntry>,
    pub(super) newbie_tips_model_introduce_cfgs: Vec<NewbieTipsModelIntroduceCfgEntry>,
    pub(super) competion_info_cfgs: Vec<CompetionInfoCfgEntry>,
    pub(super) competition_rewards: Vec<CompetitionRewardEntry>,
    pub(super) image_and_text_reminder_cfgs: Vec<ImageAndTextReminderCfgEntry>,
    pub(super) community_server_cfgs: Vec<CommunityServerCfgEntry>,
    pub(super) matchmaking_cfgs: Vec<MatchmakingCfgEntry>,
    pub(super) air_drop_box_cfgs: Vec<AirDropBoxCfgEntry>,
    pub(super) craft_recipe_cfgs: Vec<CraftRecipeCfgEntry>,
    pub(super) friend_relationship_cfgs: Vec<FriendRelationshipCfgEntry>,
    pub(super) forbid_tips_cfgs: Vec<ForbidTipsCfgEntry>,
    pub(super) kill_effect_cfgs: Vec<KillEffectCfgEntry>,
    pub(super) heat_effect_cfgs: Vec<HeatEffectCfgEntry>,
    pub(super) interfere_effect_cfgs: Vec<InterfereEffectCfgEntry>,
    pub(super) map_image_cfgs: Vec<MapImageCfgEntry>,
    pub(super) map_tips_area_cfgs: Vec<MapTipsAreaCfgEntry>,
    pub(super) vehicle_fuel_cfgs: Vec<VehicleFuelCfgEntry>,
    pub(super) warnings: Vec<String>,
}

/// Resolves the canonical `assets/` root cleanly regardless of whether the process launches from
/// the workspace parent directory (`DevX/`), crate root (`bevy_zero_game/`), or `target/*`.
pub fn resolve_assets_root() -> PathBuf {
    let candidates = [
        PathBuf::from("assets"),
        PathBuf::from("bevy_zero_game/assets"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets"),
    ];
    for cand in candidates {
        if cand.join("manifest.json").is_file() {
            return std::fs::canonicalize(&cand).unwrap_or(cand);
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets")
}

pub(super) struct UiIconCatalog {
    pub(super) by_key: HashMap<String, String>,
    pub(super) by_dir: HashMap<String, Vec<(String, String)>>,
}

fn build_ui_icon_catalog() -> UiIconCatalog {
    let assets_root = resolve_assets_root();
    let mut by_key = HashMap::new();
    let mut by_dir: HashMap<String, Vec<(String, String)>> = HashMap::new();
    let icons_root = assets_root.join("ui/icons");
    if let Ok(entries) = std::fs::read_dir(&icons_root) {
        let mut subdirs: Vec<_> = entries.flatten().collect();
        subdirs.sort_by_key(|e| e.file_name());
        for sub in subdirs {
            let sub_path = sub.path();
            if sub_path.is_dir() {
                let dir_name = sub.file_name().to_string_lossy().to_ascii_lowercase();
                if let Ok(files) = std::fs::read_dir(&sub_path) {
                    let mut list: Vec<_> = files.flatten().collect();
                    list.sort_by_key(|f| f.file_name());
                    for f in list {
                        let fp = f.path();
                        let ext_ok = fp
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
                        if !ext_ok {
                            continue;
                        }
                        let Some(stem) = fp.file_stem().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        let file_name = f.file_name().to_string_lossy().into_owned();
                        let rel = format!("ui/icons/{dir_name}/{file_name}");
                        let full_key = format!("{dir_name}/{}", stem.to_ascii_lowercase());
                        let stem_key = stem.to_ascii_lowercase();
                        by_key.insert(full_key, rel.clone());
                        by_key.entry(stem_key.clone()).or_insert_with(|| rel.clone());
                        by_dir.entry(dir_name.clone()).or_default().push((stem_key, rel));
                    }
                }
            } else if sub_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && let Some(stem) = sub_path.file_stem().and_then(|s| s.to_str())
            {
                let rel = format!("ui/icons/{}", sub.file_name().to_string_lossy());
                by_key
                    .entry(stem.to_ascii_lowercase())
                    .or_insert(rel);
            }
        }
    }
    if let Ok(files) = std::fs::read_dir(assets_root.join("ui/items")) {
        for f in files.flatten() {
            let fp = f.path();
            if fp.is_file()
                && fp.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && let Some(stem) = fp.file_stem().and_then(|s| s.to_str())
            {
                let rel = format!("ui/items/{}", f.file_name().to_string_lossy());
                let stem_key = stem.to_ascii_lowercase();
                by_key.entry(format!("texture/{stem_key}")).or_insert_with(|| rel.clone());
                by_key.entry(stem_key).or_insert(rel);
            }
        }
    }
    if let Ok(files) = std::fs::read_dir(assets_root.join("ui")) {
        for f in files.flatten() {
            let fp = f.path();
            if fp.is_file()
                && fp.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
                && let Some(stem) = fp.file_stem().and_then(|s| s.to_str())
            {
                let rel = format!("ui/{}", f.file_name().to_string_lossy());
                let stem_key = stem.to_ascii_lowercase();
                by_key.entry(format!("texture/{stem_key}")).or_insert_with(|| rel.clone());
                by_key.entry(stem_key).or_insert(rel);
            }
        }
    }
    UiIconCatalog { by_key, by_dir }
}

pub(super) fn ui_icon_catalog() -> &'static UiIconCatalog {
    static CATALOG: std::sync::OnceLock<UiIconCatalog> = std::sync::OnceLock::new();
    CATALOG.get_or_init(build_ui_icon_catalog)
}

/// Resolves a Unity icon config path such as `"shop/chat_lb_xlb_1"`, `"head/head_1"`,
/// or `"wq_m4_1"` into a concrete asset-relative PNG path under `assets/ui/`.
pub fn resolve_ui_icon_path(icon_key: &str) -> Option<String> {
    let trimmed = icon_key.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed
        .trim_start_matches("assets/")
        .trim_start_matches("ui/icons/")
        .trim_start_matches("ui/")
        .trim_end_matches(".png")
        .trim_end_matches(".ab")
        .to_ascii_lowercase();
    let cat = ui_icon_catalog();
    if let Some(found) = cat.by_key.get(&clean) {
        return Some(found.clone());
    }
    if let Some(stem) = clean.rsplit('/').next()
        && let Some(found) = cat.by_key.get(stem)
    {
        return Some(found.clone());
    }
    None
}

/// Returns sorted `(lowercase_stem, "ui/icons/<subdir>/<file>.png")` pairs for one exported icon bundle directory.
pub fn list_ui_icon_assets(subdir: &str) -> Vec<(String, String)> {
    let key = subdir.trim().to_ascii_lowercase();
    ui_icon_catalog()
        .by_dir
        .get(&key)
        .cloned()
        .unwrap_or_default()
}

/// Loads `assets/manifest.json` cleanly with graceful fallback.
pub fn load_manifest_from_disk(base_dir: &Path) -> Result<AssetManifest, String> {
    let path = base_dir.join("manifest.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid manifest JSON: {e}"))
}

/// Parses `assets/config/ResConfig.txt` (`key = value` lines).
pub fn parse_res_config(raw: &str) -> ResConfigData {
    let mut entries = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            entries.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    let res_root_path = entries
        .get("ResRootPath")
        .cloned()
        .unwrap_or_else(|| "res/".to_owned());
    let is_open_res_divide = entries
        .get("IsOpenResDivide")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    ResConfigData {
        res_root_path,
        is_open_res_divide,
        entries,
    }
}

/// Parses `assets/config/addressconfig.txt` `Key = Value` endpoints into [`ServerPath`].
pub fn parse_address_config(raw: &str) -> ServerPath {
    let mut path = ServerPath::default();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_owned();
            let val = v.trim().to_owned();
            match key.to_ascii_lowercase().as_str() {
                "iphoneversionaddr" => path.iphone_version_addr = val.clone(),
                "pcversionaddr" => path.pc_version_addr = val.clone(),
                "androidversionaddr" => path.android_version_addr = val.clone(),
                "iphoneresaddr" => path.iphone_res_addr = val.clone(),
                "pcresaddr" => path.pc_res_addr = val.clone(),
                "androidresaddr" => path.android_res_addr = val.clone(),
                "iphonefilelistaddr" => path.iphone_file_list_addr = val.clone(),
                "pcfilelistaddr" => path.pc_file_list_addr = val.clone(),
                "androidfilelistaddr" => path.android_file_list_addr = val.clone(),
                "gsserverlistaddr" => path.gs_server_list_addr = val.clone(),
                "imageuploadpath" => path.image_upload_path = val.clone(),
                "imagedownloadpath" => path.image_download_path = val.clone(),
                "feedbackpath" => path.feedback_path = val.clone(),
                "authserveraddress" => path.auth_server_address = val.clone(),
                "specialservergetipaddress" => path.special_server_get_ip_address = val.clone(),
                "updserveraddress" | "udpserveraddress" => path.udp_server_address = val.clone(),
                "noticeurl" => path.notice_url = val.clone(),
                _ => {}
            }
            path.raw_entries.insert(key, val);
        }
    }
    path
}

/// Parses `assets/config/serverList.xml` self-closing `<server .../>` and `<region .../>` tags.
pub fn parse_server_list_xml(raw: &str) -> ServerListData {
    let mut out = ServerListData::default();
    for chunk in raw.split('<') {
        let tag = chunk.trim();
        if let Some(rest) = tag.strip_prefix("server")
            && rest.starts_with(char::is_whitespace)
        {
            let attrs = parse_xml_attributes(rest);
            let id = attrs.get("id").and_then(|s| s.parse().ok()).unwrap_or(0);
            let type_code = attrs.get("type").and_then(|s| s.parse().ok()).unwrap_or(0);
            let name = attrs
                .get("name")
                .cloned()
                .unwrap_or_else(|| format!("Server-{id}"));
            let gate_url = attrs.get("gateurl").cloned().unwrap_or_default();
            let port = attrs
                .get("port")
                .and_then(|s| s.parse().ok())
                .unwrap_or(9211);
            let status_code = attrs
                .get("status")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let shenhe = attrs.get("shenhe").and_then(|s| s.parse().ok()).unwrap_or(0);
            out.servers.push(ServerEntry {
                id,
                mode: ServerModeType::from_code(type_code),
                name,
                gate_url,
                port,
                status: ServerStatus::from_code(status_code),
                shenhe,
            });
        } else if let Some(rest) = tag.strip_prefix("region")
            && rest.starts_with(char::is_whitespace)
        {
            let attrs = parse_xml_attributes(rest);
            let id = attrs.get("id").and_then(|s| s.parse().ok()).unwrap_or(0);
            let name = attrs
                .get("name")
                .cloned()
                .unwrap_or_else(|| format!("Region-{id}"));
            let server_list_raw = attrs.get("serverList").cloned().unwrap_or_default();
            out.regions.push(RegionEntry {
                id,
                name,
                server_list_raw,
            });
        }
    }
    out
}

fn parse_xml_attributes(tag_body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let end = tag_body.find('>').unwrap_or(tag_body.len());
    let mut cursor = &tag_body[..end];
    while let Some(eq_idx) = cursor.find('=') {
        let key = cursor[..eq_idx].trim().trim_end_matches('/');
        let key_clean = key.split_whitespace().last().unwrap_or("");
        let after_eq = cursor[eq_idx + 1..].trim_start();
        let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') else {
            break;
        };
        let rest = &after_eq[quote.len_utf8()..];
        let Some(close_idx) = rest.find(quote) else {
            break;
        };
        if !key_clean.is_empty() {
            map.insert(key_clean.to_owned(), rest[..close_idx].to_owned());
        }
        cursor = &rest[close_idx + quote.len_utf8()..];
    }
    map
}

pub(crate) fn load_small_configs_from_dir(cfg_dir: &Path) -> SmallConfigBundle {
    let mut warnings = Vec::new();

    let zhanju_cfgs: DecodedOcFile<ZhanJuCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ZhanJuCfg.json", &mut warnings);
    let zhanju_regions: DecodedOcFile<ZhanjuRegionCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ZhanjuRegionCfg.json", &mut warnings);
    let battle_maps: DecodedOcFile<BattleMapCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MapCfg.json", &mut warnings);
    let map_icons: DecodedOcFile<MapIconCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MapIconCfg.json", &mut warnings);

    let native_consts: DecodedOcFile<HashMap<String, serde_json::Value>> =
        read_json_or_warn(cfg_dir, "cfg.Consts.json", &mut warnings);
    let native_consts_bs: DecodedOcFile<HashMap<String, serde_json::Value>> =
        read_json_or_warn(cfg_dir, "cfg.ConstsBs.json", &mut warnings);

    let version: VersionInfo = read_json_or_warn(cfg_dir, "version.txt", &mut warnings);
    let res_config = match std::fs::read_to_string(cfg_dir.join("ResConfig.txt")) {
        Ok(raw) => parse_res_config(&raw),
        Err(e) => {
            warnings.push(format!("ResConfig.txt missing: {e}"));
            ResConfigData::default()
        }
    };

    let server_path = match std::fs::read_to_string(cfg_dir.join("addressconfig.txt")) {
        Ok(raw) => parse_address_config(&raw),
        Err(e) => {
            warnings.push(format!("addressconfig.txt missing: {e}"));
            ServerPath::default()
        }
    };

    let server_list = match std::fs::read_to_string(cfg_dir.join("serverList.xml")) {
        Ok(raw) => parse_server_list_xml(&raw),
        Err(e) => {
            warnings.push(format!("serverList.xml missing: {e}"));
            ServerListData::default()
        }
    };

    let lang_indices: DecodedOcFile<MultiLanguageIndexEntry> =
        read_json_or_warn(cfg_dir, "cfg.MultiLanguageIndexCfg.json", &mut warnings);
    let main_bgs: DecodedOcFile<MainBgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MainBgCfg.json", &mut warnings);
    let load_descs: DecodedOcFile<LoadDescEntry> =
        read_json_or_warn(cfg_dir, "cfg.LoadDescCfg.json", &mut warnings);
    let load_panels: DecodedOcFile<LoadPanelCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.LoadPanelCfg.json", &mut warnings);
    let strings_file: DecodedOcFile<StringCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.Strings.json", &mut warnings);
    let strings: HashMap<i32, String> = strings_file
        .records
        .into_iter()
        .map(|s| (s.id, s.content))
        .collect();
    let battle_loading_tips: DecodedOcFile<BattleLoadingTipEntry> =
        read_json_or_warn(cfg_dir, "cfg.BattleLoadingTipsCfg.json", &mut warnings);
    let close_weapons: DecodedOcFile<CloseWeaponEntry> =
        read_json_or_warn(cfg_dir, "cfg.CloseWeaponCfg.json", &mut warnings);
    let establish_roles: DecodedOcFile<EstablishRoleEntry> =
        read_json_or_warn(cfg_dir, "cfg.EstablishRole.json", &mut warnings);
    let guns: DecodedOcFile<GunCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.GunCfg.json", &mut warnings);
    let bullet_cfgs: DecodedOcFile<BulletCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BulletCfg.json", &mut warnings);
    let bullet_trail_cfgs: DecodedOcFile<BulletTrailCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BulletTrailCfg.json", &mut warnings);
    let throw_cfgs: DecodedOcFile<ThrowCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ThrowCfg.json", &mut warnings);
    let action_cfgs: DecodedOcFile<ActionCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ActionCfg.json", &mut warnings);
    let role_fashions: DecodedOcFile<RoleFashionEntry> =
        read_json_or_warn(cfg_dir, "cfg.RoleFashionCfg.json", &mut warnings);
    let equip_skin_cfgs: DecodedOcFile<EquipSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipSkinCfg.json", &mut warnings);
    let role_heads: DecodedOcFile<RoleHeadEntry> =
        read_json_or_warn(cfg_dir, "cfg.RoleHeadCfg.json", &mut warnings);
    let skin_colors: DecodedOcFile<SkinColorEntry> =
        read_json_or_warn(cfg_dir, "cfg.SkinColorCfg.json", &mut warnings);
    let equip_cfgs: DecodedOcFile<EquipCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipCfg.json", &mut warnings);
    let cn_name_pools = [
        read_json_or_warn::<DecodedOcFile<SimpleNameEntry>>(
            cfg_dir,
            "cfg.Name1Cfg.json",
            &mut warnings,
        )
        .records
        .into_iter()
        .map(|r| r.name)
        .filter(|s| !s.is_empty())
        .collect(),
        read_json_or_warn::<DecodedOcFile<SimpleNameEntry>>(
            cfg_dir,
            "cfg.Name2Cfg.json",
            &mut warnings,
        )
        .records
        .into_iter()
        .map(|r| r.name)
        .filter(|s| !s.is_empty())
        .collect(),
        read_json_or_warn::<DecodedOcFile<SimpleNameEntry>>(
            cfg_dir,
            "cfg.Name3Cfg.json",
            &mut warnings,
        )
        .records
        .into_iter()
        .map(|r| r.name)
        .filter(|s| !s.is_empty())
        .collect(),
        read_json_or_warn::<DecodedOcFile<SimpleNameEntry>>(
            cfg_dir,
            "cfg.Name4Cfg.json",
            &mut warnings,
        )
        .records
        .into_iter()
        .map(|r| r.name)
        .filter(|s| !s.is_empty())
        .collect(),
        read_json_or_warn::<DecodedOcFile<SimpleNameEntry>>(
            cfg_dir,
            "cfg.Name5Cfg.json",
            &mut warnings,
        )
        .records
        .into_iter()
        .map(|r| r.name)
        .filter(|s| !s.is_empty())
        .collect(),
    ];
    let build_parts: DecodedOcFile<BuildPartEntry> =
        read_json_or_warn(cfg_dir, "cfg.BuildPart.json", &mut warnings);
    let tree_cfgs: DecodedOcFile<TreeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TreeCfg.json", &mut warnings);
    let scene_cell_file: SceneCellFile =
        read_json_or_warn(cfg_dir, "scenecell.json", &mut warnings);
    let effect_cfgs: DecodedOcFile<EffectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EffectCfg.json", &mut warnings);
    let sound_cfgs: DecodedOcFile<SoundCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SoundCfg.json", &mut warnings);
    let scene_sound_cfgs: DecodedOcFile<SceneSoundCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SceneSoundCfg.json", &mut warnings);
    let foot_sound_ground_cfgs: DecodedOcFile<FootSoundGroundTextureCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.FootSoundGroundTextureCfg.json", &mut warnings);
    let build_part_detect_cfgs: DecodedOcFile<BuildPartDetectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BuildPartDetectCfg.json", &mut warnings);
    let build_skin_cfgs: DecodedOcFile<BuildSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BuildSkinCfg.json", &mut warnings);
    let battle_level_cfgs: DecodedOcFile<BattleLevelCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BattleLevelCfg.json", &mut warnings);
    let turret_cfgs: DecodedOcFile<TurretCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TurretCfg.json", &mut warnings);
    let monster_cfgs: DecodedOcFile<MonsterCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MonsterCfg.json", &mut warnings);
    let port_boss_cfgs: DecodedOcFile<PortBossMonsterEntry> =
        read_json_or_warn(cfg_dir, "cfg.PortBossMonsterCfg.json", &mut warnings);
    let heli_monster_cfgs: DecodedOcFile<HelicopterMonsterCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.HelicopterMonsterCfg.json", &mut warnings);
    let tank_monster_cfgs: DecodedOcFile<TankMonsterCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TankMonsterCfg.json", &mut warnings);
    let boss_refresh_cfgs: DecodedOcFile<BaseBossRefreshTimeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BaseBossRefreshTimeCfg.json", &mut warnings);
    let vehicle_cfgs: DecodedOcFile<VehicleCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.VehicleCfg.json", &mut warnings);
    let car_cfgs: DecodedOcFile<CarCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.CarCfg.json", &mut warnings);
    let plane_cfgs: DecodedOcFile<PlaneCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.PlaneCfg.json", &mut warnings);
    let tank_cfgs: DecodedOcFile<TankCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TankCfg.json", &mut warnings);
    let ship_cfgs: DecodedOcFile<ShipCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ShipCfg.json", &mut warnings);
    let freighter_cfgs: DecodedOcFile<FreighterCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.FreighterCfg.json", &mut warnings);
    let vehicle_weapon_cfgs: DecodedOcFile<VehicleWeaponCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.VehicleWeaponCfg.json", &mut warnings);
    let electric_turret_cfgs: DecodedOcFile<ElectricTurretCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ElectricTurretCfg.json", &mut warnings);
    let battery_cfgs: DecodedOcFile<BatteryCapacityCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BatteryCapacityCfg.json", &mut warnings);
    let shortcut_keys: DecodedOcFile<ShortCutKeysEntry> =
        read_json_or_warn(cfg_dir, "cfg.ShortCutKeysCfg.json", &mut warnings);
    let pc_key_codes: DecodedOcFile<PcKeyCodeEntry> =
        read_json_or_warn(cfg_dir, "cfg.PCKeyCodeCfg.json", &mut warnings);
    let system_items: DecodedOcFile<serde_json::Value> =
        read_json_or_warn(cfg_dir, "cfg.SystemItemCfg.json", &mut warnings);
    let drawing_cfgs: DecodedOcFile<DrawingCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.DrawingCfg.json", &mut warnings);
    let shop_cfgs: DecodedOcFile<ShopCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ShopCfg.json", &mut warnings);
    let newbee_shop_cfgs: DecodedOcFile<NewbeeShopCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.NewbeeShopCfg.json", &mut warnings);
    let special_shop_cfgs: DecodedOcFile<SpecialShopCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SpecialShopCfg.json", &mut warnings);
    let talent_cfgs: DecodedOcFile<TalentCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentCfg.json", &mut warnings);
    let talent_physique_cfgs: DecodedOcFile<TalentTierCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentPhysiqueCfg.json", &mut warnings);
    let talent_mental_cfgs: DecodedOcFile<TalentTierCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentMentalCfg.json", &mut warnings);
    let achievement_tasks: DecodedOcFile<AchievementTaskCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.AchievementTaskCfg.json", &mut warnings);
    let achievement_effects: DecodedOcFile<AchievementLevelEffectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.AchievementLevelEffectCfg.json", &mut warnings);
    let blueprint_build_items: DecodedOcFile<BluePrintBuildItemEntry> =
        read_json_or_warn(cfg_dir, "cfg.BluePrintBuildItems.json", &mut warnings);
    let army_group_levels: DecodedOcFile<ArmyGroupLevelEntry> =
        read_json_or_warn(cfg_dir, "cfg.ArmyGroupLevel.json", &mut warnings);
    let army_group_powers: DecodedOcFile<ArmyGroupPowerEntry> =
        read_json_or_warn(cfg_dir, "cfg.ArmyGroupPower.json", &mut warnings);
    let seven_day_signins: DecodedOcFile<SevenDaysSignInEntry> =
        read_json_or_warn(cfg_dir, "cfg.SevenDaysSignInCfg.json", &mut warnings);
    let activity_tasks: DecodedOcFile<ActivityPanelTaskEntry> =
        read_json_or_warn(cfg_dir, "cfg.ActivityPanelTaskCfg.json", &mut warnings);
    let daily_gift_cfgs: DecodedOcFile<DaylyGiftCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.DaylyGiftCfg.json", &mut warnings);
    let base_everyday_gift_cfgs: DecodedOcFile<BaseEverydayGiftCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BaseEverydayGiftCfg.json", &mut warnings);
    let blue_diamond_gift_cfgs: DecodedOcFile<BlueDiamondGiftCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BlueDiamondGiftCfg.json", &mut warnings);
    let vip_levels: DecodedOcFile<VipLevelEntry> =
        read_json_or_warn(cfg_dir, "cfg.VipLevelCfg.json", &mut warnings);
    let season_cfgs: DecodedOcFile<SeasonCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SeasonCfg.json", &mut warnings);
    let ladder_cfgs: DecodedOcFile<LadderCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.LadderCfg.json", &mut warnings);
    let role_head_frame_cfgs: DecodedOcFile<RoleHeadFrameCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.RoleHeadFrameCfg.json", &mut warnings);
    let role_suit_skin_cfgs: DecodedOcFile<RoleSuitSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.RoleSuitSkinCfg.json", &mut warnings);
    let equip_suit_skin_cfgs: DecodedOcFile<EquipSuitSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipSuitSkinCfg.json", &mut warnings);
    let equip_part_cfgs: DecodedOcFile<EquipPartCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipPartCfg.json", &mut warnings);
    let equip_slot_cfgs: DecodedOcFile<EquipSlotCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipSlotCfg.json", &mut warnings);
    let equip_slot_type_cfgs: DecodedOcFile<EquipSlotTypeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.EquipSlotTypeCfg.json", &mut warnings);
    let gun_skin_cfgs: DecodedOcFile<GunSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.GunSkinCfg.json", &mut warnings);
    let gun_effect_skin_cfgs: DecodedOcFile<GunEffectSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.GunEffectSkinCfg.json", &mut warnings);
    let accessory_skin_cfgs: DecodedOcFile<AccessorySkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.AccessorySkinCfg.json", &mut warnings);
    let bomb_effect_skin_cfgs: DecodedOcFile<BombEffectSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BombEffectSkinCfg.json", &mut warnings);
    let change_icon_cfgs: DecodedOcFile<ChangeIconCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ChangeIconCfg.json", &mut warnings);
    let drop_item_cfgs: DecodedOcFile<DropItemCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.DropItemCfg.json", &mut warnings);
    let drop_item_detail_cfgs: DecodedOcFile<DropItemDetailCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.DropItemDetailCfg.json", &mut warnings);
    let chat_bubble_cfgs: DecodedOcFile<ChatBubbleCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ChatBubbleCfg.json", &mut warnings);
    let penqi_skin_cfgs: DecodedOcFile<PenQiSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.PenQiSkinCfg.json", &mut warnings);
    let base_sign_skin_cfgs: DecodedOcFile<BaseSignSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.BaseSignSkinCfg.json", &mut warnings);
    let swim_skin_cfgs: DecodedOcFile<SwimSkinCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SwimSkinCfg.json", &mut warnings);
    let skin_label_cfgs: DecodedOcFile<SkinLabelCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SkinLabelCfg.json", &mut warnings);
    let skin_upgrade_cfgs: DecodedOcFile<SkinUpgradeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.SkinUpgradeCfg.json", &mut warnings);
    let role_skin_upgrade_cfgs: DecodedOcFile<RoleSkinUpgradeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.RoleSkinUpgradeCfg.json", &mut warnings);
    let look_model_hide_cfgs: DecodedOcFile<LookModelHideCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.lookmodelhidecfg.json", &mut warnings);
    let infor_panel_model_pos_cfgs: DecodedOcFile<InforPanelModelPosCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.InforPanelModelPosCfg.json", &mut warnings);
    let quality_cfgs: DecodedOcFile<QualityCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.QualityCfg.json", &mut warnings);
    let task_cfgs: DecodedOcFile<TaskCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TaskCfg.json", &mut warnings);
    let talent_cfgs2: DecodedOcFile<TalentCfg2Entry> =
        read_json_or_warn(cfg_dir, "cfg.TalentCfg2.json", &mut warnings);
    let talent_combined_cfgs: DecodedOcFile<TalentCombinedCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentCombinedCfg.json", &mut warnings);
    let talent_equip_refresh_cfgs: DecodedOcFile<TalentEquipRefreshCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentEquipRefreshCfg.json", &mut warnings);
    let talent_lottery_cfgs: DecodedOcFile<TalentLotteryCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentLotteryCfg.json", &mut warnings);
    let talent_reset_cfgs: DecodedOcFile<TalentResetCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentResetCfg.json", &mut warnings);
    let talent_scheme_unlock_cfgs: DecodedOcFile<TalentSchemeUnlockCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentSchemeUnlockCfg.json", &mut warnings);
    let talent_title_prefix_cfgs: DecodedOcFile<TalentTitlePrefixCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentTitlePrefixCfg.json", &mut warnings);
    let talent_title_suffix_cfgs: DecodedOcFile<TalentTitleSuffixCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.TalentTitleSuffixCfg.json", &mut warnings);
    let active_skill_cfgs: DecodedOcFile<ActiveSkillCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ActiveSkillCfg.json", &mut warnings);
    let skill_cfgs: DecodedOcFile<SkillCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.Skill.json", &mut warnings);
    let skill_infos: DecodedOcFile<SkillInfoEntry> =
        read_json_or_warn(cfg_dir, "cfg.SkillInfo.json", &mut warnings);
    let community_cfgs: DecodedOcFile<CommunityCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.CommunityCfg.json", &mut warnings);
    let zhanju_mark_cfgs: DecodedOcFile<ZhanJuMarkCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ZhanJuMarkCfg.json", &mut warnings);
    let help_info_cfgs: DecodedOcFile<HelpInfoCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.HelpInfoCfg.json", &mut warnings);
    let newbie_tips_mode_type_cfgs: DecodedOcFile<NewbieTipsModeTypeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.NewbieTipsModeTypeCfg.json", &mut warnings);
    let newbie_tips_model_introduce_cfgs: DecodedOcFile<NewbieTipsModelIntroduceCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.NewbieTipsModelIntroduceCfg.json", &mut warnings);
    let competion_info_cfgs: DecodedOcFile<CompetionInfoCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.CompetionInfoCfg.json", &mut warnings);
    let competition_rewards: DecodedOcFile<CompetitionRewardEntry> =
        read_json_or_warn(cfg_dir, "cfg.CompetitionReward.json", &mut warnings);
    let image_and_text_reminder_cfgs: DecodedOcFile<ImageAndTextReminderCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ImageAndTextReminderCfg.json", &mut warnings);
    let community_server_cfgs: DecodedOcFile<CommunityServerCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.CommunityServerCfg.json", &mut warnings);
    let matchmaking_cfgs: DecodedOcFile<MatchmakingCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MatchmakingCfg.json", &mut warnings);
    let air_drop_box_cfgs: DecodedOcFile<AirDropBoxCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.AirDropBoxCfg.json", &mut warnings);
    let craft_recipe_cfgs: DecodedOcFile<CraftRecipeCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.CraftRecipeCfg.json", &mut warnings);
    let friend_relationship_cfgs: DecodedOcFile<FriendRelationshipCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.FriendRelationshipCfg.json", &mut warnings);
    let forbid_tips_cfgs: DecodedOcFile<ForbidTipsCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.ForbidTipsCfg.json", &mut warnings);
    let kill_effect_cfgs: DecodedOcFile<KillEffectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.KillEffectCfg.json", &mut warnings);
    let heat_effect_cfgs: DecodedOcFile<HeatEffectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.HeatEffectCfg.json", &mut warnings);
    let interfere_effect_cfgs: DecodedOcFile<InterfereEffectCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.InterfereEffectCfg.json", &mut warnings);
    let map_image_cfgs: DecodedOcFile<MapImageCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MapImageCfg.json", &mut warnings);
    let map_tips_area_cfgs: DecodedOcFile<MapTipsAreaCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.MapTipsAreaCfg.json", &mut warnings);
    let vehicle_fuel_cfgs: DecodedOcFile<VehicleFuelCfgEntry> =
        read_json_or_warn(cfg_dir, "cfg.VehicleFuelCfg.json", &mut warnings);

    SmallConfigBundle {
        zhanju_cfgs: zhanju_cfgs.records,
        zhanju_regions: zhanju_regions.records,
        battle_maps: battle_maps.records,
        map_icons: map_icons.records,
        native_consts: native_consts.records.into_iter().next().unwrap_or_default(),
        native_consts_bs: native_consts_bs.records.into_iter().next().unwrap_or_default(),
        version,
        res_config,
        server_path,
        server_list,
        lang_indices: lang_indices.records,
        main_bgs: main_bgs.records,
        load_descs: load_descs.records,
        load_panels: load_panels.records,
        strings,
        battle_loading_tips: battle_loading_tips.records,
        close_weapons: close_weapons.records,
        establish_roles: establish_roles.records,
        guns: guns.records,
        bullet_cfgs: bullet_cfgs.records,
        bullet_trail_cfgs: bullet_trail_cfgs.records,
        throw_cfgs: throw_cfgs.records,
        action_cfgs: action_cfgs.records,
        role_fashions: role_fashions.records,
        equip_skin_cfgs: equip_skin_cfgs.records,
        role_heads: role_heads.records,
        skin_colors: skin_colors.records,
        equip_cfgs: equip_cfgs.records,
        cn_name_pools,
        build_parts: build_parts.records,
        tree_cfgs: tree_cfgs.records,
        scene_cells: scene_cell_file.cells,
        effect_cfgs: effect_cfgs.records,
        sound_cfgs: sound_cfgs.records,
        scene_sound_cfgs: scene_sound_cfgs.records,
        foot_sound_ground_cfgs: foot_sound_ground_cfgs.records,
        build_part_detect_cfgs: build_part_detect_cfgs.records,
        build_skin_cfgs: build_skin_cfgs.records,
        battle_level_cfgs: battle_level_cfgs.records,
        turret_cfgs: turret_cfgs.records,
        monster_cfgs: monster_cfgs.records,
        port_boss_cfgs: port_boss_cfgs.records,
        heli_monster_cfgs: heli_monster_cfgs.records,
        tank_monster_cfgs: tank_monster_cfgs.records,
        boss_refresh_cfgs: boss_refresh_cfgs.records,
        vehicle_cfgs: vehicle_cfgs.records,
        car_cfgs: car_cfgs.records,
        plane_cfgs: plane_cfgs.records,
        tank_cfgs: tank_cfgs.records,
        ship_cfgs: ship_cfgs.records,
        freighter_cfgs: freighter_cfgs.records,
        vehicle_weapon_cfgs: vehicle_weapon_cfgs.records,
        electric_turret_cfgs: electric_turret_cfgs.records,
        battery_cfgs: battery_cfgs.records,
        shortcut_keys: shortcut_keys.records,
        pc_key_codes: pc_key_codes.records,
        system_item_count: system_items.records.len(),
        drawing_cfgs: drawing_cfgs.records,
        shop_cfgs: shop_cfgs.records,
        newbee_shop_cfgs: newbee_shop_cfgs.records,
        special_shop_cfgs: special_shop_cfgs.records,
        talent_cfgs: talent_cfgs.records,
        talent_physique_cfgs: talent_physique_cfgs.records,
        talent_mental_cfgs: talent_mental_cfgs.records,
        achievement_tasks: achievement_tasks.records,
        achievement_effects: achievement_effects.records,
        blueprint_build_items: blueprint_build_items.records,
        army_group_levels: army_group_levels.records,
        army_group_powers: army_group_powers.records,
        seven_day_signins: seven_day_signins.records,
        activity_tasks: activity_tasks.records,
        daily_gift_cfgs: daily_gift_cfgs.records,
        base_everyday_gift_cfgs: base_everyday_gift_cfgs.records,
        blue_diamond_gift_cfgs: blue_diamond_gift_cfgs.records,
        vip_levels: vip_levels.records,
        season_cfgs: season_cfgs.records,
        ladder_cfgs: ladder_cfgs.records,
        role_head_frame_cfgs: role_head_frame_cfgs.records,
        role_suit_skin_cfgs: role_suit_skin_cfgs.records,
        equip_suit_skin_cfgs: equip_suit_skin_cfgs.records,
        equip_part_cfgs: equip_part_cfgs.records,
        equip_slot_cfgs: equip_slot_cfgs.records,
        equip_slot_type_cfgs: equip_slot_type_cfgs.records,
        gun_skin_cfgs: gun_skin_cfgs.records,
        gun_effect_skin_cfgs: gun_effect_skin_cfgs.records,
        accessory_skin_cfgs: accessory_skin_cfgs.records,
        bomb_effect_skin_cfgs: bomb_effect_skin_cfgs.records,
        penqi_skin_cfgs: penqi_skin_cfgs.records,
        change_icon_cfgs: change_icon_cfgs.records,
        drop_item_cfgs: drop_item_cfgs.records,
        drop_item_detail_cfgs: drop_item_detail_cfgs.records,
        chat_bubble_cfgs: chat_bubble_cfgs.records,
        base_sign_skin_cfgs: base_sign_skin_cfgs.records,
        swim_skin_cfgs: swim_skin_cfgs.records,
        skin_label_cfgs: skin_label_cfgs.records,
        skin_upgrade_cfgs: skin_upgrade_cfgs.records,
        role_skin_upgrade_cfgs: role_skin_upgrade_cfgs.records,
        look_model_hide_cfgs: look_model_hide_cfgs.records,
        infor_panel_model_pos_cfgs: infor_panel_model_pos_cfgs.records,
        quality_cfgs: quality_cfgs.records,
        task_cfgs: task_cfgs.records,
        talent_cfgs2: talent_cfgs2.records,
        talent_combined_cfgs: talent_combined_cfgs.records,
        talent_equip_refresh_cfgs: talent_equip_refresh_cfgs.records,
        talent_lottery_cfgs: talent_lottery_cfgs.records,
        talent_reset_cfgs: talent_reset_cfgs.records,
        talent_scheme_unlock_cfgs: talent_scheme_unlock_cfgs.records,
        talent_title_prefix_cfgs: talent_title_prefix_cfgs.records,
        talent_title_suffix_cfgs: talent_title_suffix_cfgs.records,
        active_skill_cfgs: active_skill_cfgs.records,
        skill_cfgs: skill_cfgs.records,
        skill_infos: skill_infos.records,
        community_cfgs: community_cfgs.records,
        zhanju_mark_cfgs: zhanju_mark_cfgs.records,
        help_info_cfgs: help_info_cfgs.records,
        newbie_tips_mode_type_cfgs: newbie_tips_mode_type_cfgs.records,
        newbie_tips_model_introduce_cfgs: newbie_tips_model_introduce_cfgs.records,
        competion_info_cfgs: competion_info_cfgs.records,
        competition_rewards: competition_rewards.records,
        image_and_text_reminder_cfgs: image_and_text_reminder_cfgs.records,
        community_server_cfgs: community_server_cfgs.records,
        matchmaking_cfgs: matchmaking_cfgs.records,
        air_drop_box_cfgs: air_drop_box_cfgs.records,
        craft_recipe_cfgs: craft_recipe_cfgs.records,
        friend_relationship_cfgs: friend_relationship_cfgs.records,
        forbid_tips_cfgs: forbid_tips_cfgs.records,
        kill_effect_cfgs: kill_effect_cfgs.records,
        heat_effect_cfgs: heat_effect_cfgs.records,
        interfere_effect_cfgs: interfere_effect_cfgs.records,
        map_image_cfgs: map_image_cfgs.records,
        map_tips_area_cfgs: map_tips_area_cfgs.records,
        vehicle_fuel_cfgs: vehicle_fuel_cfgs.records,
        warnings,
    }
}

pub(super) fn load_multilang_map_from_dir(cfg_dir: &Path) -> Result<HashMap<String, Vec<String>>, String> {
    let path = cfg_dir.join("cfg.MultiLanguageCfg.json");
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;
    let parsed: DecodedOcFile<MultiLanguageRow> =
        serde_json::from_str(&raw).map_err(|e| format!("invalid MultiLanguageCfg JSON: {e}"))?;
    let mut map = HashMap::with_capacity(parsed.records.len());
    for row in parsed.records {
        map.insert(row.id, row.languages);
    }
    Ok(map)
}

pub(super) fn load_multilang_names_from_dir(cfg_dir: &Path) -> Vec<Vec<String>> {
    let path = cfg_dir.join("cfg.MultiLanguageNameCfg.json");
    let parsed: DecodedOcFile<MultiLanguageNameEntry> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    parsed
        .records
        .into_iter()
        .map(|r| r.language_names)
        .filter(|v| !v.is_empty())
        .collect()
}

/// Joins the 10 exported prop GLB names with `cfg.ItemCfg.json`, `cfg.GunCfg.json`, and
/// `cfg.CloseWeaponCfg.json` in a single pass on the background worker.
pub(super) fn build_weapon_catalog_from_dir(
    cfg_dir: &Path,
    guns: &[GunCfgEntry],
    close_weapons: &[CloseWeaponEntry],
    prop_names: &[String],
) -> (
    Vec<ItemCfgEntry>,
    Vec<WeaponCatalogEntry>,
    HashMap<i32, String>,
) {
    let item_path = cfg_dir.join("cfg.ItemCfg.json");
    let parsed: DecodedOcFile<ItemCfgEntry> = std::fs::read_to_string(&item_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();

    let mut starter_icons = HashMap::new();
    let mut by_model_stem: HashMap<String, &ItemCfgEntry> = HashMap::new();
    for item in &parsed.records {
        if (20500..=24000).contains(&item.id) && !item.icon.is_empty() {
            starter_icons.insert(item.id, item.icon.clone());
        }
        let low = item.model_path.to_ascii_lowercase();
        if low.is_empty() {
            continue;
        }
        for name in prop_names {
            if low.contains(&name.to_ascii_lowercase()) && !by_model_stem.contains_key(name) {
                by_model_stem.insert(name.clone(), item);
            }
        }
    }

    let mut catalog = Vec::with_capacity(prop_names.len());
    for (idx, name) in prop_names.iter().enumerate() {
        let matched = by_model_stem.get(name).copied();
        let item_id = matched.map(|m| m.id).unwrap_or(50_000 + idx as i32);
        let gun_match = guns.iter().find(|g| g.id == item_id);
        let melee_match = close_weapons.iter().find(|c| c.id == item_id);
        let base_damage = gun_match
            .map(crate::gun_stats::damage_from_cfg)
            .map(i32::from)
            .or_else(|| melee_match.map(|m| m.base_damage))
            .unwrap_or(25);
        let category_cn = gun_match
            .map(|g| g.gun_type_name.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if melee_match.is_some() {
                    "Melee".to_owned()
                } else {
                    "Tactical".to_owned()
                }
            });
        let sound_hint = gun_match
            .map(|g| g.sound_setting_path.clone())
            .unwrap_or_default();
        catalog.push(WeaponCatalogEntry {
            item_id,
            name_cn: matched
                .map(|m| m.name.clone())
                .unwrap_or_else(|| name.clone()),
            category_cn,
            base_damage,
            quality: matched.map(|m| m.quality).unwrap_or(1),
            sound_hint,
        });
    }
    (parsed.records, catalog, starter_icons)
}

fn read_json_or_warn<T: for<'de> Deserialize<'de> + Default>(
    dir: &Path,
    filename: &str,
    warnings: &mut Vec<String>,
) -> T {
    let path = dir.join(filename);
    match std::fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
            warnings.push(format!("{filename} parse error: {e}"));
            T::default()
        }),
        Err(e) => {
            warnings.push(format!("{filename} read error: {e}"));
            T::default()
        }
    }
}
