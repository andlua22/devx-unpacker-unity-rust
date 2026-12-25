//! APK configuration & localization loader (`version.txt`, `ResConfig.txt`, `serverList.xml`,
//! and decoded `.oc` JSON tables).
//!
//! Large JSON localization tables (such as `cfg.MultiLanguageCfg.json` at ~40k rows) load
//! asynchronously on Bevy's [`IoTaskPool`] and advance [`ConfigLoadProgress`] smoothly.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, block_on, poll_once};
use serde::{Deserialize, Serialize};

use crate::combat_consts::CombatConsts;
use crate::states::AppState;

pub use devx_unity_schema::BevyGlbEntry as GlbAssetEntry;

#[derive(Debug, Clone, Deserialize, Default, Resource, Deref, DerefMut)]
#[serde(transparent)]
pub struct AssetManifest(pub devx_unity_schema::BevyExportManifest);

/// Generic wrapper matching `devx_cli decode-oc` JSON output schema.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DecodedOcFile<T> {
    #[serde(rename = "type", default)]
    pub type_name: String,
    #[serde(default)]
    pub singleton: bool,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub records: Vec<T>,
}

/// Parsed `assets/config/version.txt`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    #[serde(default)]
    pub str_v: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub code_version: String,
}

/// Parsed key-value configuration from `assets/config/ResConfig.txt`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ResConfigData {
    pub res_root_path: String,
    pub is_open_res_divide: bool,
    #[allow(dead_code)]
    pub entries: HashMap<String, String>,
}

/// Gameplay mode bit parsed from `serverList.xml` (`type: 0-Building, 1-100-Player`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerModeType {
    #[default]
    Building,
    BattleRoyale100,
    Unknown(u32),
}

impl ServerModeType {
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Building,
            1 => Self::BattleRoyale100,
            other => Self::Unknown(other),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Building => "Building [0]",
            Self::BattleRoyale100 => "100-Player [1]",
            Self::Unknown(_) => "Custom",
        }
    }
}

/// Server health tag parsed from `serverList.xml` (`status: 0-Rec, 1-Good, 2-Full, 3-Maint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerStatus {
    #[default]
    Recommended,
    Smooth,
    Full,
    Maintenance,
}

impl ServerStatus {
    pub fn from_code(code: u32) -> Self {
        match code {
            0 => Self::Recommended,
            1 => Self::Smooth,
            2 => Self::Full,
            _ => Self::Maintenance,
        }
    }

    pub fn cn_key(self) -> &'static str {
        match self {
            Self::Recommended => "推荐",
            Self::Smooth => "流畅",
            Self::Full => "爆满",
            Self::Maintenance => "维护",
        }
    }
}

/// One GlobalServer (`GS`) endpoint parsed from `assets/config/serverList.xml`.
#[derive(Debug, Clone)]
pub struct ServerEntry {
    pub id: u32,
    pub mode: ServerModeType,
    pub name: String,
    pub gate_url: String,
    pub port: u16,
    pub status: ServerStatus,
    #[allow(dead_code)]
    pub shenhe: i32,
}

impl ServerEntry {
    /// Pure socket inspection checking whether `gate_url` points to a loopback interface.
    pub fn is_loopback_host(&self) -> bool {
        matches!(self.gate_url.trim(), "127.0.0.1" | "localhost" | "::1")
    }
}

/// Server region tab listed in `serverList.xml`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct RegionEntry {
    pub id: u32,
    pub name: String,
    pub server_list_raw: String,
}

/// Parsed server list from `assets/config/serverList.xml`.
#[derive(Debug, Clone, Default)]
pub struct ServerListData {
    pub servers: Vec<ServerEntry>,
    pub regions: Vec<RegionEntry>,
}

/// Parsed Resource Server & GlobalServer endpoint directory from `assets/config/addressconfig.txt`
/// (mirrors APK `ServerPath` class).
#[allow(dead_code)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerPath {
    pub iphone_version_addr: String,
    pub pc_version_addr: String,
    pub android_version_addr: String,
    pub iphone_res_addr: String,
    pub pc_res_addr: String,
    pub android_res_addr: String,
    pub iphone_file_list_addr: String,
    pub pc_file_list_addr: String,
    pub android_file_list_addr: String,
    pub gs_server_list_addr: String,
    pub image_upload_path: String,
    pub image_download_path: String,
    pub feedback_path: String,
    pub auth_server_address: String,
    pub special_server_get_ip_address: String,
    pub udp_server_address: String,
    pub notice_url: String,
    pub raw_entries: HashMap<String, String>,
}

#[allow(dead_code)]
impl ServerPath {
    pub fn active_version_url(&self) -> &str {
        if !self.pc_version_addr.is_empty() {
            &self.pc_version_addr
        } else if !self.android_version_addr.is_empty() {
            &self.android_version_addr
        } else {
            &self.iphone_version_addr
        }
    }

    pub fn active_res_url(&self) -> &str {
        if !self.pc_res_addr.is_empty() {
            &self.pc_res_addr
        } else if !self.android_res_addr.is_empty() {
            &self.android_res_addr
        } else {
            &self.iphone_res_addr
        }
    }

    pub fn active_file_list_url(&self) -> &str {
        if !self.pc_file_list_addr.is_empty() {
            &self.pc_file_list_addr
        } else if !self.android_file_list_addr.is_empty() {
            &self.android_file_list_addr
        } else {
            &self.iphone_file_list_addr
        }
    }

    pub fn gs_server_list_url(&self) -> &str {
        &self.gs_server_list_addr
    }

    pub fn auth_url(&self) -> &str {
        &self.auth_server_address
    }
}

/// Native WarChoice mode metadata; the client selects visibility and order from this table.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ZhanJuCfgEntry {
    pub id: u8,
    pub name: String,
    #[allow(dead_code)]
    pub desc: String,
    #[serde(default)]
    pub battle_time: u32,
    #[allow(dead_code)]
    pub need_show: bool,
    pub show_in_competition_selection_panel: bool,
    #[serde(rename = "sortID")]
    pub sort_id: i32,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ZhanjuRegionCfgEntry {
    pub id: i32,
    #[serde(rename = "nameCN")]
    pub name_cn: String,
    #[serde(rename = "nameEN")]
    pub name_en: String,
    pub oversea: bool,
    #[serde(rename = "isHeroServer")]
    pub is_hero_server: bool,
    #[serde(rename = "type")]
    pub region_type: i32,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BattleMapCfgEntry {
    pub id: i32,
    #[serde(default, rename = "smallMapPID")]
    pub small_map_pid: i32,
    pub name: String,
    pub battle_ab_name: String,
    pub mditu_scene_name: String,
    #[serde(default)]
    pub scene_cell_list_file: String,
    #[serde(default)]
    pub scene_height_map: String,
    #[serde(default)]
    pub texture: String,
    #[serde(default)]
    pub map_size: f32,
    #[serde(default)]
    pub length: f32,
    #[serde(default)]
    pub offset: f32,
}

/// Static island POI/zone label row from `cfg.MapIconCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MapIconCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub map_id: i32,
    #[serde(rename = "type", default)]
    pub icon_type: i32,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub pos1: Vec<f32>,
    #[serde(default)]
    pub pos2: Vec<f32>,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub font_size: f32,
    #[serde(default)]
    pub font_style: i32,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub visible_scale: Vec<f32>,
}

/// Row from `cfg.MultiLanguageIndexCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MultiLanguageIndexEntry {
    pub id: i32,
    pub index: i32,
    pub language: String,
    #[serde(default)]
    pub gme_language_type: String,
    #[serde(default)]
    pub notice_url_suffix: String,
}

/// Row from `cfg.MultiLanguageCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct MultiLanguageRow {
    pub id: String,
    #[serde(default)]
    pub languages: Vec<String>,
}

/// Row from `cfg.MainBgCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MainBgEntry {
    pub id: i32,
    pub name: String,
    #[serde(default)]
    pub scene_path: String,
    #[serde(default)]
    pub audio_path: String,
    #[serde(default)]
    pub is_default: bool,
}

/// Row from `cfg.LoadDescCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LoadDescEntry {
    pub mode: i32,
    pub texture_id: i32,
    pub bg_path: String,
    pub is_left: bool,
}

/// Row from `cfg.LoadPanelCfg.json` (`LoadingPanel` / `CarDiyLoadingPanel` backdrop rotation).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct LoadPanelCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub texture: String,
}

/// Row from `cfg.Strings.json` backing APK `Utils.GetString(id, args)`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct StringCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub content: String,
}

/// Row from `cfg.BattleLoadingTipsCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BattleLoadingTipEntry {
    pub id: i32,
    #[serde(default)]
    pub map_id: i32,
    #[serde(default)]
    pub mode_id: i32,
    #[serde(default)]
    pub show_time: f32,
    #[serde(default)]
    pub weight: f32,
    #[serde(default)]
    pub content: String,
}

/// Melee/close weapon stat and animation row from `cfg.CloseWeaponCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CloseWeaponEntry {
    pub id: i32,
    #[serde(default)]
    pub base_damage: i32,
    #[serde(default)]
    pub btn_icon: String,
    #[serde(default)]
    pub stand_aim: String,
    #[serde(default)]
    pub crouch_aim: String,
    #[serde(default)]
    pub pa_aim: String,
    #[serde(default)]
    pub stand_attack_aim: String,
    #[serde(default)]
    pub crouch_attack_aim: String,
    #[serde(default)]
    pub woman_stand_aim: String,
    #[serde(default)]
    pub zhan_nawuqi_aim: String,
    #[serde(default)]
    pub pa_nawuqi_aim: String,
    #[serde(default)]
    pub need_click_attack: bool,
}

/// Per-hair-style color swatch ID list in `cfg.EstablishRole.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct HairColorGroup {
    #[serde(default)]
    pub colorlist: Vec<i32>,
}

/// Starter character preset row from `cfg.EstablishRole.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EstablishRoleEntry {
    pub id: i32,
    #[serde(default)]
    pub sex: bool,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub head: Vec<i32>,
    #[serde(default)]
    pub face: Vec<i32>,
    #[serde(default)]
    pub skin_color: Vec<i32>,
    #[serde(default)]
    pub hair_color: Vec<HairColorGroup>,
    #[serde(rename = "Clothes", default)]
    pub clothes: Vec<i32>,
    #[serde(rename = "Pants", default)]
    pub pants: Vec<i32>,
    #[serde(rename = "Shoes", default)]
    pub shoes: Vec<i32>,
    #[serde(rename = "Glove", default)]
    pub glove: Vec<i32>,
}

/// Firearm combat, recoil, animation & ballistic stat row from `cfg.GunCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GunCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub gun_type: i32,
    #[serde(default)]
    pub gun_type_name: String,
    #[serde(default)]
    pub can_auto: bool,
    #[serde(default)]
    pub can_lianfa: bool,
    #[serde(default)]
    pub lianfa_bullet_num: i32,
    #[serde(default)]
    pub lianfa_bullet_interval: f32,
    #[serde(default)]
    pub sandan_bullet_num: i32,
    #[serde(default)]
    pub gravity: f32,
    #[serde(default)]
    pub bullet_down: bool,
    #[serde(default)]
    pub bullet_ids: Vec<i32>,
    #[serde(default)]
    pub build_bullet_id: i32,
    #[serde(default)]
    pub factors: Vec<f32>,
    #[serde(default)]
    pub move_speed_factors: Vec<f32>,
    #[serde(default)]
    pub aim_zhan: String,
    #[serde(default)]
    pub aim_dun: String,
    #[serde(default)]
    pub aim_pa: String,
    #[serde(default)]
    pub aim_zhan_rush: String,
    #[serde(default)]
    pub aim_dun_rush: String,
    #[serde(default)]
    pub shoot_zhan: String,
    #[serde(default)]
    pub shoot_dun: String,
    #[serde(default)]
    pub shoot_pa: String,
    #[serde(default)]
    pub change_bullet_zhan: String,
    #[serde(default)]
    pub change_bullet_pa: String,
    #[serde(default)]
    pub zhuangtian_zhan01: String,
    #[serde(default)]
    pub zhuangtian_pa01: String,
    #[serde(rename = "anim_swimAim", default)]
    pub anim_swim_aim: String,
    #[serde(rename = "anim_swimShoot", default)]
    pub anim_swim_shoot: String,
    #[serde(rename = "anim_swimReload", default)]
    pub anim_swim_reload: String,
    #[serde(default)]
    pub use_in_water: bool,
    #[serde(rename = "ZeroPointDistance", default)]
    pub zero_point_distance: f32,
    #[serde(default)]
    pub sound_setting_path: String,
    #[serde(default)]
    pub show_in_store: bool,
    #[serde(default)]
    pub main_panel_aim: String,
    #[serde(default)]
    pub effects: Vec<i32>,
    #[serde(default)]
    pub audios: Vec<i32>,
}

/// Bullet projectile rule row from `cfg.BulletCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BulletCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub bomb_effect_id: i32,
    #[serde(default)]
    pub bullet_model: String,
    #[serde(default)]
    pub role_damage_factor: f32,
    #[serde(default)]
    pub through_shield: bool,
}

/// Explosive projectile rule row from `cfg.ThrowCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ThrowCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub damage: i32,
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub speed: i32,
    #[serde(rename = "type", default)]
    pub throw_type: i32,
    #[serde(default)]
    pub boom_effect: i32,
    #[serde(default)]
    pub boom_sound: i32,
    #[serde(default)]
    pub delay_time: f32,
}

/// Bullet flight speed & trail effect row from `cfg.BulletTrailCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BulletTrailCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub speed: f32,
    #[serde(rename = "trail_land", default)]
    pub trail_land: i32,
}

/// Character emote / action animation row from `cfg.ActionCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActionCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub time: f32,
    #[serde(default)]
    pub is_team_dance: bool,
}

/// Cosmetic fashion entry from `cfg.RoleFashionCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleFashionEntry {
    pub fashion_id: i32,
    #[serde(default)]
    pub need_sex: i32,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub woman_model_path: String,
    #[serde(default)]
    pub put_on_part: i32,
    #[serde(default)]
    pub lable_type: i32,
    #[serde(default)]
    pub prop_desc: String,
    #[serde(default)]
    pub prop_icon: String,
    #[serde(default)]
    pub display_with_bag: bool,
    #[serde(default)]
    pub hide_in_panel: bool,
    #[serde(default)]
    pub not_own_if_show: bool,
    #[serde(default)]
    pub need_id: i32,
    #[serde(default)]
    pub root: String,
}

/// Armor/equipment skin entry from `cfg.EquipSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipSkinCfgEntry {
    #[serde(default)]
    pub skin_id: i32,
    #[serde(default)]
    pub skin_type: i32,
    #[serde(default)]
    pub armor_type: i32,
    #[serde(default)]
    pub armor_type_name: String,
    #[serde(default)]
    pub equip_ids: Vec<i32>,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub woman_model_path: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub no_have_if_show: bool,
}

/// Portrait head descriptor from `cfg.RoleHeadCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleHeadEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub describe: String,
    #[serde(default)]
    pub is_show: bool,
    #[serde(default)]
    pub item_id: i32,
    #[serde(default)]
    pub effect_id: i32,
}

/// Skin tone swatch descriptor from `cfg.SkinColorCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkinColorEntry {
    pub id: i32,
    #[serde(default)]
    pub color1: String,
    #[serde(default)]
    pub color2: String,
    #[serde(default)]
    pub color3: String,
    #[serde(default)]
    pub show_color: String,
}

/// Starter & armor equipment model descriptor from `cfg.EquipCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub equip_type: i32,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub woman_model_path: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub props: Vec<f32>,
    #[serde(default)]
    pub radiation_armor: i32,
}

/// Single name word entry from `cfg.Name1Cfg.json` .. `cfg.Name5Cfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SimpleNameEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
}

/// Localized name row from `cfg.MultiLanguageNameCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MultiLanguageNameEntry {
    pub id: i32,
    #[serde(default)]
    pub language_names: Vec<String>,
}

/// Sparse projection of `cfg.ItemCfg.json` used to enrich weapons and inventory items.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ItemCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub sell_scene: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub quality: i32,
    #[serde(rename = "type", default)]
    pub item_type: i32,
    #[serde(default)]
    pub child_type: i32,
    #[serde(default)]
    pub is_pile_able: bool,
    #[serde(default)]
    pub max_pile_num: i32,
    #[serde(default)]
    pub can_use: bool,
    #[serde(default)]
    pub use_time: f32,
    #[serde(default)]
    pub extras: Vec<f32>,
    #[serde(default)]
    pub extrasstring: Vec<String>,
    #[serde(default)]
    pub durability: i32,
}

/// Native ingredient IDs and per-batch quantities in `cfg.DrawingCfg`.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DrawingMaterialEntry {
    pub item_id: i32,
    pub num: i32,
}

/// Complete decoded general-production row; the APK uses signed 32-bit IDs/counts.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DrawingCfgEntry {
    pub id: i32,
    pub name: String,
    pub big_type: i32,
    pub small_type: i32,
    pub is_normal: bool,
    pub is_show_locked: bool,
    pub is_default: bool,
    pub is_civi_normal: bool,
    pub is_civi_show_locked: bool,
    pub is_civi_default: bool,
    pub is_nostalgia: bool,
    pub is_nostalgia_show_locked: bool,
    pub is_nostalgia_default: bool,
    pub is_rare: bool,
    pub level_limit: i32,
    pub need_workbench: i32,
    pub need_workbench_level: i32,
    pub need_civilized_workbench: i32,
    pub need_civilized_workbench_level: i32,
    pub need_time: i32,
    pub material: Vec<DrawingMaterialEntry>,
    pub target_item_id: i32,
    pub once_max_create: i32,
    pub order: i32,
    pub base_number: i32,
    pub product_num: i32,
    pub is_talent: bool,
    pub infor_panel_type: i32,
    pub battle_type_limit: i32,
    pub need_tool_box_level: i32,
    pub costom_need_show: bool,
    pub is_fire_power_normal: bool,
    pub is_fire_power_show_locked: bool,
    pub is_fire_power_default: bool,
}

/// Per-armor-zone durability specification in `cfg.VehicleCfg.json` (used by Custom Shop Tanks).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VehiclePartCfgEntry {
    #[serde(default)]
    pub effect: i32,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub part_trigger_hp: i32,
    #[serde(default)]
    pub part_type: i32,
}

/// Base vehicle row from `cfg.VehicleCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VehicleCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ab_path: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub vehicle_type: i32,
    #[serde(default)]
    pub garage_shop_price: i32,
    #[serde(default)]
    pub max_fuel: f32,
    #[serde(default)]
    pub fuel_consume: f32,
    #[serde(default)]
    pub max_hp: f32,
    #[serde(default)]
    pub max_speed: f32,
    #[serde(default)]
    pub vehicle_parts: Vec<VehiclePartCfgEntry>,
}

/// Custom shop tank configuration from `cfg.TankCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TankCfgEntry {
    pub id: i32,
    #[serde(rename = "BoxId", default)]
    pub box_id: i32,
    #[serde(rename = "GunId", default)]
    pub gun_id: i32,
    #[serde(rename = "TurretId", default)]
    pub turret_id: i32,
    #[serde(default)]
    pub slow_speed: f32,
    #[serde(default)]
    pub smash_speed: i32,
    #[serde(default)]
    pub tank_gun_shoot_name: String,
    #[serde(default)]
    pub sound_ids: Vec<i32>,
}

/// Helicopter world boss metadata decoded from `cfg.HelicopterMonsterCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HelicopterMonsterCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub alert_radius: f32,
    #[serde(default)]
    pub fire_radius: f32,
    #[serde(default)]
    pub model_ab_path: String,
    #[serde(default)]
    pub damaged_model_ab_path: String,
    #[serde(default)]
    pub gun_id: i32,
    #[serde(default)]
    pub bazooka_gun_id: i32,
    #[serde(default)]
    pub bullet_id: i32,
    #[serde(default)]
    pub bazooka_bullet_id: i32,
    #[serde(default)]
    pub boom_effect_id: i32,
    #[serde(default)]
    pub fire_pos_x: f32,
    #[serde(default)]
    pub fire_pos_y: f32,
    #[serde(default)]
    pub fire_pos_z: f32,
    #[serde(default)]
    pub fly_sound_cfg_id: i32,
    #[serde(default)]
    pub burn_sound_cfg_id: i32,
    #[serde(default)]
    pub crash_sound_cfg_id: i32,
}

/// Armored tank world boss metadata decoded from `cfg.TankMonsterCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TankMonsterCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub alert_radius: f32,
    #[serde(default)]
    pub fire_radius: f32,
    #[serde(default)]
    pub machine_gun_rotate_speed: f32,
    #[serde(default)]
    pub model_ab_path: String,
    #[serde(default)]
    pub damaged_model_ab_path: String,
    #[serde(default)]
    pub gun_id: i32,
    #[serde(default)]
    pub bazooka_gun_id: i32,
    #[serde(default)]
    pub bullet_id: i32,
    #[serde(default)]
    pub bazooka_bullet_id: i32,
    #[serde(default)]
    pub boom_effect_id: i32,
    #[serde(default)]
    pub boom_sound_cfg_id: i32,
    #[serde(default)]
    pub fire_pos_x: f32,
    #[serde(default)]
    pub fire_pos_y: f32,
    #[serde(default)]
    pub fire_pos_z: f32,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub length: i32,
    #[serde(default)]
    pub height: i32,
}

/// Boat & speedboat handling parameters decoded from `cfg.ShipCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShipCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub max_speed: f32,
    #[serde(default)]
    pub max_back_speed: f32,
    #[serde(default)]
    pub turn_speed: f32,
    #[serde(default)]
    pub engine_torque: f32,
    #[serde(default)]
    pub mass: f32,
}

/// Patrol freighter parameters decoded from `cfg.FreighterCfg.json` (`BoatController`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FreighterCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub move_speed: f32,
    #[serde(default)]
    pub rotate_speed: f32,
}

/// Mounted vehicle weapon seat mapping decoded from `cfg.VehicleWeaponCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VehicleWeaponCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub seat_index: i32,
    #[serde(default)]
    pub vehicle_id: i32,
    #[serde(default)]
    pub weapon_id: i32,
}

/// World boss HUD portrait & timer metadata decoded from `cfg.BaseBossRefreshTimeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BaseBossRefreshTimeCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub boss_head_icon: String,
    #[serde(default)]
    pub boss_name: String,
}

/// Car handling parameters from `cfg.CarCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CarCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub drive_type: i32,
    #[serde(default)]
    pub max_speed: f32,
    #[serde(default)]
    pub max_speed_with_nitrogen: f32,
    #[serde(default)]
    pub steer_angle: f32,
    #[serde(rename = "highspeedsteerAngle", default)]
    pub highspeed_steer_angle: f32,
    #[serde(rename = "highspeedsteerAngleAtspeed", default)]
    pub highspeed_steer_at_speed: f32,
    #[serde(default)]
    pub engine_torque: f32,
    #[serde(default)]
    pub brake_torque: f32,
    #[serde(default)]
    pub mass: f32,
    #[serde(default)]
    pub com_y: f32,
    #[serde(default)]
    pub com_z: f32,
    #[serde(default)]
    pub sound_ids: Vec<i32>,
}

/// Helicopter handling parameters from `cfg.PlaneCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PlaneCfgEntry {
    pub id: i32,
    #[serde(rename = "BoxId", default)]
    pub box_id: i32,
    #[serde(default)]
    pub forward_force: f32,
    #[serde(default)]
    pub forward_speed: f32,
    #[serde(default)]
    pub tilt_force: f32,
    #[serde(default)]
    pub tilt_speed: f32,
    #[serde(default)]
    pub turn_speed: f32,
    #[serde(default)]
    pub mass: f32,
    #[serde(default)]
    pub max_fly_height: f32,
    #[serde(default)]
    pub up_change_speed_rate: f32,
    #[serde(default)]
    pub max_up_change_speed_rate: f32,
    #[serde(default)]
    pub sound_ids: Vec<i32>,
}

/// Electric/Tesla turret tuning from `cfg.ElectricTurretCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ElectricTurretCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub check_range: f32,
    #[serde(default)]
    pub fire_range: f32,
    #[serde(default)]
    pub attack_interval_time: i32,
}

/// Battery capacity parameter from `cfg.BatteryCapacityCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BatteryCapacityCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub bat_capacity: f32,
}

/// Quick chat / comms shortcut row from `cfg.ShortCutKeysCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShortCutKeysEntry {
    pub id: i32,
    #[serde(default)]
    pub desc: String,
}

/// PC input key mapping row from `cfg.PCKeyCodeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PcKeyCodeEntry {
    pub id: i32,
    #[serde(default)]
    pub func_name: String,
    #[serde(default)]
    pub function: String,
    #[serde(default)]
    pub keycode: Vec<i32>,
    #[serde(rename = "type", default)]
    pub key_type: i32,
}

fn default_true() -> bool {
    true
}

/// Lookup table mapping persisted key names to Bevy [`KeyCode`] values and short UI badges.
const KEY_LUT: &[(&str, bevy::prelude::KeyCode, &str)] = &[
    ("KeyF", bevy::prelude::KeyCode::KeyF, "F"),
    ("KeyE", bevy::prelude::KeyCode::KeyE, "E"),
    ("KeyR", bevy::prelude::KeyCode::KeyR, "R"),
    ("KeyQ", bevy::prelude::KeyCode::KeyQ, "Q"),
    ("KeyU", bevy::prelude::KeyCode::KeyU, "U"),
    ("KeyV", bevy::prelude::KeyCode::KeyV, "V"),
    ("KeyC", bevy::prelude::KeyCode::KeyC, "C"),
    ("KeyX", bevy::prelude::KeyCode::KeyX, "X"),
    ("KeyH", bevy::prelude::KeyCode::KeyH, "H"),
    ("KeyT", bevy::prelude::KeyCode::KeyT, "T"),
    ("KeyG", bevy::prelude::KeyCode::KeyG, "G"),
    ("KeyO", bevy::prelude::KeyCode::KeyO, "O"),
    ("KeyP", bevy::prelude::KeyCode::KeyP, "P"),
    ("KeyK", bevy::prelude::KeyCode::KeyK, "K"),
    ("KeyI", bevy::prelude::KeyCode::KeyI, "I"),
    ("KeyJ", bevy::prelude::KeyCode::KeyJ, "J"),
    ("KeyY", bevy::prelude::KeyCode::KeyY, "Y"),
    ("Tab", bevy::prelude::KeyCode::Tab, "Tab"),
    ("F5", bevy::prelude::KeyCode::F5, "F5"),
    ("F6", bevy::prelude::KeyCode::F6, "F6"),
];

/// Remappable action keybindings persisted in [`PlayerProfileSave`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct KeybindProfile {
    pub preset_idx: u8,
    pub interact_key: String,
    pub rotate_key: String,
    pub upgrade_key: String,
    pub craft_key: String,
    pub heal_key: String,
    pub turret_key: String,
    pub generator_key: String,
    pub save_base_key: String,
}

impl Default for KeybindProfile {
    fn default() -> Self {
        Self::preset(0)
    }
}

impl KeybindProfile {
    /// Returns a named keybind layout (`0 = Standard WASD`, `1 = Compact Action`, `2 = Left-Handed`).
    pub fn preset(preset_idx: u8) -> Self {
        match preset_idx % 3 {
            1 => Self {
                preset_idx: 1,
                interact_key: "KeyE".to_owned(),
                rotate_key: "KeyQ".to_owned(),
                upgrade_key: "KeyV".to_owned(),
                craft_key: "KeyC".to_owned(),
                heal_key: "KeyX".to_owned(),
                turret_key: "KeyT".to_owned(),
                generator_key: "KeyG".to_owned(),
                save_base_key: "F5".to_owned(),
            },
            2 => Self {
                preset_idx: 2,
                interact_key: "KeyO".to_owned(),
                rotate_key: "KeyP".to_owned(),
                upgrade_key: "KeyK".to_owned(),
                craft_key: "KeyI".to_owned(),
                heal_key: "KeyJ".to_owned(),
                turret_key: "KeyY".to_owned(),
                generator_key: "KeyU".to_owned(),
                save_base_key: "F6".to_owned(),
            },
            _ => Self {
                preset_idx: 0,
                interact_key: "KeyF".to_owned(),
                rotate_key: "KeyR".to_owned(),
                upgrade_key: "KeyU".to_owned(),
                craft_key: "Tab".to_owned(),
                heal_key: "KeyH".to_owned(),
                turret_key: "KeyT".to_owned(),
                generator_key: "KeyG".to_owned(),
                save_base_key: "F5".to_owned(),
            },
        }
    }

    pub fn keycode(name: &str) -> bevy::prelude::KeyCode {
        KEY_LUT
            .iter()
            .find(|(k, _, _)| *k == name)
            .map(|(_, code, _)| *code)
            .unwrap_or(bevy::prelude::KeyCode::KeyF)
    }

    pub fn short_label(name: &str) -> &str {
        KEY_LUT
            .iter()
            .find(|(k, _, _)| *k == name)
            .map(|(_, _, short)| *short)
            .unwrap_or("?")
    }

    /// Cycles the primary interact/vehicle/refuel key between F -> E -> O.
    pub fn cycle_interact_key(&mut self) {
        const CHOICES: &[&str] = &["KeyF", "KeyE", "KeyO"];
        let cur = CHOICES
            .iter()
            .position(|k| *k == self.interact_key)
            .unwrap_or(0);
        self.interact_key = CHOICES[(cur + 1) % CHOICES.len()].to_owned();
    }
}

/// Serializable placed structure entry for offline/local-host base persistence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedStructureEntry {
    pub kind: u8,
    pub tier: u8,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw_steps: u8,
    pub hp: u16,
    pub max_hp: u16,
    #[serde(default)]
    pub is_open: bool,
    #[serde(default)]
    pub fuel: u16,
}

/// Persistent player base snapshot (`base_save.json`) inspired by APK `DataSaveMgr` / `HomeData`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BaseSaveData {
    pub version: u32,
    pub wood: u32,
    pub stone: u32,
    pub iron: u32,
    pub fiber: u32,
    pub ammo: u32,
    pub bandages: u8,
    pub generator_fuel: u16,
    pub structures: Vec<SavedStructureEntry>,
    pub owner_key: Option<LocalRoleKey>,
    pub inventory: Option<crate::crafting::ItemInventory>,
    pub craft_queue: crate::crafting::CraftQueue,
}

impl Default for BaseSaveData {
    fn default() -> Self {
        Self {
            version: 1,
            wood: 180,
            stone: 90,
            iron: 45,
            fiber: 40,
            ammo: 60,
            bandages: 2,
            generator_fuel: 400,
            structures: Vec::new(),
            owner_key: None,
            inventory: None,
            craft_queue: crate::crafting::CraftQueue::default(),
        }
    }
}

impl BaseSaveData {
    /// Local replacement storage uses the same account/server identity as role snapshots.
    pub fn resolve_role_save_path(account: &str, server_id: u32) -> PathBuf {
        // Fixed FNV-1a filename; the embedded full owner key is also checked before overwriting.
        let mut hash = 0xcbf29ce484222325_u64;
        for byte in account.as_bytes() {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        Self::resolve_save_path()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("bases")
            .join(server_id.to_string())
            .join(format!("{hash:016x}.json"))
    }
    /// Returns `~/.local/share/bevy_zero_game/base_save.json` (or `XDG_DATA_HOME` equivalent).
    pub fn resolve_save_path() -> PathBuf {
        PlayerProfileSave::resolve_save_path()
            .parent()
            .map(|dir| dir.join("base_save.json"))
            .unwrap_or_else(|| std::env::temp_dir().join("bevy_zero_game_base_save.json"))
    }

    /// Loads saved base snapshot from disk if present and valid.
    pub fn load_from_disk(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        let data = serde_json::from_str::<Self>(&raw).ok()?;
        (data.version == 1 || data.version == 2).then_some(data)
    }

    /// Atomically writes `base_save.json` via temporary sibling + rename.
    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if path.exists() {
            let raw = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
            let previous: Self = serde_json::from_str(&raw).map_err(|error| error.to_string())?;
            if !(1..=2).contains(&previous.version) || previous.owner_key != self.owner_key {
                return Err(
                    "Existing base belongs to another owner or unsupported save version".to_owned(),
                );
            }
        }
        atomic_write_json(path, self)
    }
}

fn atomic_write_json<T: Serialize>(path: &Path, val: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create `{}`: {e}", parent.display()))?;
    }
    let body =
        serde_json::to_string_pretty(val).map_err(|e| format!("failed to serialize JSON: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).map_err(|e| format!("failed to write `{}`: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("failed to commit `{}`: {e}", path.display()))
}

/// Resolved armor/weapon catalog entry joining `manifest.props` with APK `.oc` metadata.
#[derive(Debug, Clone, Default)]
pub struct WeaponCatalogEntry {
    pub item_id: i32,
    pub name_cn: String,
    pub category_cn: String,
    pub base_damage: i32,
    pub quality: i32,
    pub sound_hint: String,
}

/// Material & HP record nested in `cfg.BuildPart.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildMaterialInfo {
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub item_id: i32,
    #[serde(default)]
    pub need_num: i32,
    #[serde(default)]
    pub return_num: i32,
}

/// Repair material cost entry nested in `cfg.BuildPart.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildFixMaterialInfo {
    #[serde(default)]
    pub item_id: i32,
    #[serde(default)]
    pub need_num: i32,
}

/// Phase 3 building structure metadata from `cfg.BuildPart.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildPartEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub part_type: i32,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub lv: i32,
    #[serde(default)]
    pub go_lv: i32,
    #[serde(default)]
    pub lv1_id: i32,
    #[serde(default)]
    pub next_id: i32,
    #[serde(default)]
    pub hp: i32,
    #[serde(rename = "OnceAngle", default)]
    pub once_angle: i32,
    #[serde(default)]
    pub basic: bool,
    #[serde(default)]
    pub can_upgrade: bool,
    #[serde(default)]
    pub can_fix: bool,
    #[serde(default)]
    pub can_rotate_after_build: bool,
    #[serde(default)]
    pub can_auto_upgrade: bool,
    #[serde(default)]
    pub can_build_on_other: bool,
    #[serde(default)]
    pub can_save_in_blue_print: bool,
    #[serde(default)]
    pub build_effect_id: i32,
    #[serde(default)]
    pub up_lv_effect_id: i32,
    #[serde(default)]
    pub build_sound_id: i32,
    #[serde(default)]
    pub up_sound_id: i32,
    #[serde(default)]
    pub destory_effect_id: i32,
    #[serde(default)]
    pub destory_sound_id: i32,
    #[serde(default)]
    pub need_support_value: i32,
    #[serde(default)]
    pub support_value: i32,
    #[serde(default)]
    pub function_type: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub btns: Vec<i32>,
    #[serde(default)]
    pub material_info: Option<BuildMaterialInfo>,
    #[serde(default)]
    pub fix_material_infos: Vec<BuildFixMaterialInfo>,
}

fn deserialize_i32_vec_lenient<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let items: Vec<serde_json::Value> = Vec::deserialize(deserializer)?;
    let mut out = Vec::new();
    for item in items {
        match item {
            serde_json::Value::Number(n) => {
                if let Some(v) = n.as_i64() {
                    out.push(v as i32);
                }
            }
            serde_json::Value::String(s) => {
                for tok in s.split(['|', '\u{4e28}', ',', ';']) {
                    let trimmed = tok.trim();
                    if let Ok(v) = trimmed.parse::<i32>() {
                        out.push(v);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

/// Decoded VFX entry from `cfg.EffectCfg.json` (`EffectMgr` / `EffectInfo`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EffectCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub is_rotate: bool,
    #[serde(default)]
    pub path: String,
}

/// Decoded audio entry from `cfg.SoundCfg.json` (`AudioManager` / `SoundEffectMgr`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SoundCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub radius: f32,
    #[serde(default)]
    pub volume: f32,
}

/// Biome ambient sound trigger from `cfg.SceneSoundCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SceneSoundCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub day_type: i32,
    #[serde(default)]
    pub delta_time: f32,
    #[serde(default)]
    pub scene_name: String,
    #[serde(default)]
    pub sound_id: i32,
    #[serde(default)]
    pub space_time: f32,
}

/// Ground-texture footstep mapping from `cfg.FootSoundGroundTextureCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FootSoundGroundTextureCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub tex: String,
    #[serde(default, deserialize_with = "deserialize_i32_vec_lenient")]
    pub sound_ids: Vec<i32>,
}

/// Building collider overlap / detection rule from `cfg.BuildPartDetectCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildPartDetectCfgEntry {
    pub id_or_type: i32,
    #[serde(default)]
    pub detect_length_list: Vec<f32>,
    #[serde(default, deserialize_with = "deserialize_i32_vec_lenient")]
    pub ignore_part_id: Vec<i32>,
    #[serde(default, deserialize_with = "deserialize_i32_vec_lenient")]
    pub include_part_type: Vec<i32>,
}

/// Building skin metadata from `cfg.BuildSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BuildSkinCfgEntry {
    pub skin_id: i32,
    #[serde(default)]
    pub build_id: i32,
    #[serde(default)]
    pub modelpath: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub default_lv: i32,
    #[serde(default)]
    pub is_difference: bool,
    #[serde(default)]
    pub no_have_if_show: bool,
}

/// Battle XP/level progression row from `cfg.BattleLevelCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BattleLevelCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub exp: i32,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub head_armor: i32,
    #[serde(default)]
    pub body_armor: i32,
    #[serde(default)]
    pub drop_id: i32,
}

/// Phase 3 tree/harvest node metadata from `cfg.TreeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TreeCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub item_id: i32,
}

/// Phase 3 100m cell index row decoded from `assets/config/scenecell.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SceneCellEntry {
    pub x_pos: f32,
    pub z_pos: f32,
    #[serde(default)]
    pub small_scene_list: Vec<String>,
}

/// Phase 4 automated defense turret metadata decoded from `cfg.TurretCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TurretCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub gun_id: i32,
    #[serde(default)]
    pub check_range: f32,
    #[serde(default)]
    pub fire_range: f32,
    #[serde(default)]
    pub drop_model: String,
}

/// Phase 4 AI monster metadata decoded from `cfg.MonsterCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MonsterCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub monster_type: i32,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub head_icon: String,
    #[serde(default)]
    pub run_speed: f32,
    #[serde(default)]
    pub walk_speed: f32,
    #[serde(default)]
    pub rotate_speed: f32,
    #[serde(default)]
    pub attack_range: f32,
    #[serde(default)]
    pub attack_space_time: f32,
    #[serde(default)]
    pub defence_range: f32,
    #[serde(default)]
    pub follow_range: f32,
    #[serde(default)]
    pub free_move_range: f32,
    #[serde(default)]
    pub far_sight_distance: f32,
    #[serde(default)]
    pub escape_below_hp_percent: f32,
    #[serde(default)]
    pub can_move: bool,
    #[serde(default)]
    pub can_attack_player_building: bool,
    #[serde(default)]
    pub can_boom: bool,
    #[serde(default)]
    pub weapon_id: i32,
    #[serde(default)]
    pub near_weapon_id: i32,
    #[serde(default)]
    pub bullet_id: i32,
    #[serde(default)]
    pub fly_height: f32,
    #[serde(default)]
    pub explode_id: i32,
    #[serde(default)]
    pub attack_sound: Vec<i32>,
    #[serde(default)]
    pub die_sound: i32,
    #[serde(default)]
    pub warn_sound: Vec<i32>,
    #[serde(default)]
    pub free_sound: Vec<i32>,
}

/// Daily gift pack row decoded from `cfg.DaylyGiftCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DaylyGiftCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub drop_id: i32,
    #[serde(default)]
    pub price: i32,
}

/// Base everyday gift metadata decoded from `cfg.BaseEverydayGiftCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BaseEverydayGiftCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub drop_id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
}

/// Blue-diamond / VIP daily crate row decoded from `cfg.BlueDiamondGiftCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BlueDiamondGiftCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub drop_id: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub luxury_icon: String,
}

/// Phase 4 Port Boss metadata decoded from `cfg.PortBossMonsterCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PortBossMonsterEntry {
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub shield: i32,
    #[serde(default)]
    pub attack_range: f32,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub next_stage_hp: i32,
    #[serde(rename = "gunIdLaser", default)]
    pub gun_id_laser: i32,
    #[serde(rename = "gunIdjiqiang", default)]
    pub gun_id_jiqiang: i32,
    #[serde(rename = "SectorAngle", default)]
    pub sector_angle: i32,
    #[serde(default)]
    pub laser_storage_time: i32,
    #[serde(default)]
    pub storage_time: i32,
    #[serde(default)]
    pub rotation_speed: i32,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SceneCellFile {
    #[serde(default)]
    cells: Vec<SceneCellEntry>,
}

/// Stable local replacement keys. Original server-side role ownership remains external.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalRoleKey {
    pub account_name: String,
    pub server_id: u32,
}

/// Shop catalog entry decoded from `cfg.ShopCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShopCfgEntry {
    pub shop_id: i32,
    #[serde(default)]
    pub shop_to_item_id: i32,
    #[serde(default)]
    pub item_small_type: i32,
    #[serde(default)]
    pub money_type: i32,
    #[serde(default)]
    pub price: i32,
    #[serde(default = "default_hundred")]
    pub discount: i32,
    #[serde(default)]
    pub buy_num_limit: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub is_show_in_normal: bool,
    #[serde(default)]
    pub is_gs_shop: bool,
    #[serde(default)]
    pub sort_arg: i32,
    #[serde(default)]
    pub is_show_model: bool,
    #[serde(default)]
    pub is_xian_shi_chu_shou: bool,
    #[serde(default)]
    pub is_discount_xian_shi: bool,
    #[serde(default)]
    pub recommend_gift_bag: i32,
    #[serde(default)]
    pub cost_item_id: i32,
    #[serde(default)]
    pub hide_input_num: bool,
}

/// Newbie shop curated catalog from `cfg.NewbeeShopCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NewbeeShopCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub goods_ids: Vec<i32>,
    #[serde(default)]
    pub mode_id: Vec<i32>,
}

/// Special/limited shop curated catalog from `cfg.SpecialShopCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SpecialShopCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub goods_ids: Vec<i32>,
    #[serde(default)]
    pub mode_id: Vec<i32>,
}

fn default_hundred() -> i32 {
    100
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentEffectInfo {
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub effect_value: f32,
}

/// Talent node entry decoded from `cfg.TalentCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub category: i32,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub desc_in_lock: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub type_name: String,
    #[serde(rename = "type", default)]
    pub talent_type: i32,
    #[serde(default)]
    pub last_talent_id: i32,
    #[serde(default)]
    pub next_talent_id: i32,
    #[serde(default)]
    pub upgrade_depend_talent_id: i32,
    #[serde(default)]
    pub upgrade_need_all_talent_level: i32,
    #[serde(default)]
    pub upgrade_tian_fu_quan: i32,
    #[serde(default)]
    pub effect_infos: Vec<TalentEffectInfo>,
}

/// Physique / mental talent tier decoded from `cfg.TalentPhysiqueCfg.json` & `cfg.TalentMentalCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentTierCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub next_level: i32,
    #[serde(default)]
    pub physique_value: i32,
    #[serde(default)]
    pub mental_value: i32,
    #[serde(default)]
    pub shop_id: i32,
    #[serde(default)]
    pub up_cost_item_id: i32,
    #[serde(default)]
    pub up_cost_num: i32,
}

/// Achievement row decoded from `cfg.AchievementTaskCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AchievementTaskCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub achieve_type: i32,
    #[serde(default)]
    pub achieve_type_str: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "taskIdS", default)]
    pub task_ids: Vec<i32>,
}

/// Achievement reward tier effect decoded from `cfg.AchievementLevelEffectCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AchievementLevelEffectCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub effect_id: i32,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BluePrintCostItem {
    #[serde(default)]
    pub item_id: i32,
    #[serde(default)]
    pub need_num: i32,
}

/// Blueprint piece row decoded from `cfg.BluePrintBuildItems.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BluePrintBuildItemEntry {
    pub id: i32,
    #[serde(default)]
    pub lv: i32,
    #[serde(rename = "type", default)]
    pub item_type: i32,
    #[serde(default)]
    pub cost_items: Vec<BluePrintCostItem>,
}

/// Legion tier row decoded from `cfg.ArmyGroupLevel.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ArmyGroupLevelEntry {
    pub id: i32,
    #[serde(default)]
    pub color_value: String,
    #[serde(rename = "fTZNum", default)]
    pub ftz_num: i32,
    #[serde(default)]
    pub jy_num: i32,
    #[serde(default)]
    pub member_count: i32,
    #[serde(default)]
    pub need_prosperous: i32,
}

/// Legion role permissions decoded from `cfg.ArmyGroupPower.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ArmyGroupPowerEntry {
    pub id: i32,
    #[serde(default)]
    pub change_name: bool,
    #[serde(default)]
    pub clear_army_group_member: bool,
    #[serde(default)]
    pub dissolve_army_group: bool,
    #[serde(default)]
    pub editor_auto_pass_apply: bool,
    #[serde(default)]
    pub editor_job: bool,
    #[serde(default)]
    pub editor_notice: bool,
    #[serde(default)]
    pub kicking_role: bool,
    #[serde(default)]
    pub pass: bool,
    #[serde(default)]
    pub recruit_limit: bool,
}

/// 7-day sign-in reward day decoded from `cfg.SevenDaysSignInCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SevenDaysSignInEntry {
    pub id: i32,
    #[serde(default)]
    pub drop_id: i32,
    #[serde(default)]
    pub name: String,
}

/// Activity panel task group decoded from `cfg.ActivityPanelTaskCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPanelTaskEntry {
    pub id: i32,
    #[serde(default)]
    pub task_ids: Vec<i32>,
}

/// VIP tier row decoded from `cfg.VipLevelCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VipLevelEntry {
    pub id: i32,
}

/// Season & battle pass metadata decoded from `cfg.SeasonCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SeasonCfgEntry {
    #[serde(rename = "seasonId", default)]
    pub season_id: i32,
    #[serde(rename = "seasonDuration", default)]
    pub season_duration: String,
    #[serde(rename = "SpecialPrice", default)]
    pub special_price: i32,
    #[serde(rename = "SuperPrice", default)]
    pub super_price: i32,
    #[serde(rename = "FirstChargeDropId", default)]
    pub first_charge_drop_id: i32,
    #[serde(rename = "TotalChargeDropId", default)]
    pub total_charge_drop_id: i32,
}

/// Battle pass tier reward row decoded from `cfg.LadderCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LadderCfgEntry {
    pub id: i32,
    #[serde(default)]
    pub season: i32,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub exp: i32,
    #[serde(default)]
    pub buy_level_price: i32,
    #[serde(default)]
    pub free_drop_id: i32,
    #[serde(default)]
    pub pay_drop_id: i32,
}

/// Avatar frame entry from `cfg.RoleHeadFrameCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleHeadFrameCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub frame: String,
    #[serde(default)]
    pub frame_type: i32,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub no_have_if_show: bool,
    #[serde(default)]
    pub un_lock_desc: String,
}

/// Role cosmetic suit bundle from `cfg.RoleSuitSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleSuitSkinCfgEntry {
    #[serde(default)]
    pub suit_id: i32,
    #[serde(default)]
    pub role_skin_ids: Vec<i32>,
    #[serde(default)]
    pub skin_sex: bool,
    #[serde(default)]
    pub skin_color: i32,
    #[serde(default)]
    pub ref_equip_suit_id: i32,
    #[serde(default)]
    pub lable_type: i32,
    #[serde(default)]
    pub add_hp: f32,
    #[serde(default)]
    pub add_defence: f32,
    #[serde(default)]
    pub anim: String,
    #[serde(default)]
    pub cam_anim: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub desc_icon: String,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub hide_in_panel: bool,
    #[serde(default)]
    pub no_have_if_show: bool,
    #[serde(default)]
    pub private_bg: String,
}

/// Armor suit skin bundle from `cfg.EquipSuitSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipSuitSkinCfgEntry {
    #[serde(default)]
    pub suit_id: i32,
    #[serde(default)]
    pub suit_type: i32,
    #[serde(default)]
    pub armor_type: i32,
    #[serde(default)]
    pub armor_type_name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub desc_icon: String,
    #[serde(default)]
    pub no_have_if_show: bool,
    #[serde(default)]
    pub relation_fly_id: i32,
    #[serde(default)]
    pub rendering: i32,
    #[serde(default)]
    pub role_skin_ids: Vec<i32>,
    #[serde(default)]
    pub try_on_role: i32,
}

/// Equipment part metadata from `cfg.EquipPartCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipPartCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub props: Vec<serde_json::Value>,
    #[serde(default)]
    pub slot_type: i32,
}

/// Equipment slot layout from `cfg.EquipSlotCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipSlotCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub slots: Vec<i32>,
}

/// Equipment slot type descriptor from `cfg.EquipSlotTypeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EquipSlotTypeCfgEntry {
    #[serde(default)]
    pub part_type: i32,
    #[serde(default)]
    pub slot_name: String,
    #[serde(default)]
    pub icon_path: String,
}

/// Weapon skin entry from `cfg.GunSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GunSkinCfgEntry {
    #[serde(default)]
    pub skin_id: i32,
    #[serde(default)]
    pub weapon_id: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(rename = "modelpath", default)]
    pub model_path: String,
    #[serde(default)]
    pub lable_type: i32,
    #[serde(default)]
    pub is_count: bool,
    #[serde(default)]
    pub no_have_if_show: bool,
    #[serde(default)]
    pub senior_icon: String,
    #[serde(default)]
    pub senior_model_desc: String,
    #[serde(rename = "seniorModelpath", default)]
    pub senior_model_path: String,
    #[serde(default)]
    pub third_icon: String,
    #[serde(default)]
    pub third_model_desc: String,
    #[serde(rename = "thirdModelpath", default)]
    pub third_model_path: String,
    #[serde(default)]
    pub check_weapon_ani: String,
    #[serde(default)]
    pub sounds: Vec<i32>,
}

/// Weapon VFX skin entry from `cfg.GunEffectSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GunEffectSkinCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub gun_skin_id: i32,
    #[serde(default)]
    pub show_id: i32,
    #[serde(default)]
    pub loop_time: f32,
    #[serde(default)]
    pub show_if_not_have: bool,
    #[serde(default)]
    pub infos: HashMap<String, i32>,
}

/// Weapon accessory skin entry from `cfg.AccessorySkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AccessorySkinCfgEntry {
    #[serde(default)]
    pub skin_id: i32,
    #[serde(default)]
    pub accessory_ids: Vec<i32>,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub type_caption: String,
    #[serde(default)]
    pub type_icon: String,
    #[serde(default)]
    pub show_if_not_have: bool,
}

/// Explosive VFX skin entry from `cfg.BombEffectSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BombEffectSkinCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub show_id: i32,
    #[serde(default)]
    pub loop_time: f32,
    #[serde(default)]
    pub show_if_not_have: bool,
    #[serde(default)]
    pub infos: HashMap<String, i32>,
}

/// Spray paint / decal skin entry from `cfg.PenQiSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PenQiSkinCfgEntry {
    #[serde(default)]
    pub skin_id: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub scale: f32,
    #[serde(default)]
    pub no_have_if_show: bool,
}

/// Territory base sign skin entry from `cfg.BaseSignSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BaseSignSkinCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub multi_texture_id: i32,
    #[serde(default)]
    pub no_have_if_show: bool,
    #[serde(default)]
    pub offset_x: f32,
    #[serde(default)]
    pub offset_y: f32,
}

/// Dive / swim gear skin entry from `cfg.SwimSkinCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SwimSkinCfgEntry {
    #[serde(default)]
    pub skin_id: i32,
    #[serde(default)]
    pub skin_type: i32,
    #[serde(default)]
    pub swim_equip_type: i32,
    #[serde(default)]
    pub swim_type_name: String,
    #[serde(default)]
    pub equip_ids: Vec<i32>,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub woman_model_path: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub no_have_if_show: bool,
}

/// Cosmetic rarity/tag label entry from `cfg.SkinLabelCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkinLabelCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub lable_type: i32,
    #[serde(default)]
    pub label_path: String,
    #[serde(default)]
    pub oversea_label_path: String,
}

/// Upgradable weapon skin tier table from `cfg.SkinUpgradeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkinUpgradeCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub upgrade_infos: Vec<serde_json::Value>,
}

/// Upgradable role skin tier table from `cfg.RoleSkinUpgradeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RoleSkinUpgradeCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub upgrade_infos: Vec<serde_json::Value>,
}

/// Character sub-mesh hide/tint rule from `cfg.lookmodelhidecfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LookModelHideCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub index_color: String,
}

/// Info panel model transform preset from `cfg.InforPanelModelPosCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InforPanelModelPosCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub model_show_tran_pos: String,
    #[serde(default)]
    pub model_show_tran_angle: String,
    #[serde(default)]
    pub model_show_tran_scale: String,
}

/// Item/skin quality badge metadata from `cfg.QualityCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QualityCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(rename = "colorRGB", default)]
    pub color_rgb: String,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub gashapon_icon: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub main_time_mall_item_bg: String,
    #[serde(default)]
    pub salvage_shipeffect_id: i32,
}

/// Task / achievement objective descriptor from `cfg.TaskCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub execute_desc: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub frameicon: String,
    #[serde(default)]
    pub achievementlevel: i32,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub dest: i32,
    #[serde(default)]
    pub progress_max: i32,
    #[serde(rename = "type", default)]
    pub task_type: i32,
    #[serde(default)]
    pub sub_type: i32,
    #[serde(default)]
    pub is_auto_get_award: bool,
    #[serde(default)]
    pub first_drop_id: i32,
    #[serde(default)]
    pub normal_drop_id: i32,
}

/// Icon override row from `cfg.ChangeIconCfg.json` (`cfg.ItemCfg.icon` / `cfg.MonsterCfg.headIcon`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChangeIconCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub field_name: String,
    #[serde(default)]
    pub icon: String,
}

/// Fixed drop line in `cfg.DropItemCfg.json` (`dropType` = `cfg.DropType`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DropFixEntry {
    #[serde(default)]
    pub drop_type: i32,
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub value: i32,
}

/// Probabilistic detail reference in `cfg.DropItemCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DropDetailRef {
    #[serde(default)]
    pub drop_detail_id: i32,
    #[serde(default)]
    pub probability: i32,
}

/// Drop table row decoded from `cfg.DropItemCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DropItemCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub drop_num: i32,
    #[serde(default)]
    pub relation: bool,
    #[serde(default)]
    pub fix_drops: Vec<DropFixEntry>,
    #[serde(default)]
    pub detail_ids: Vec<DropDetailRef>,
}

/// One weighted sub item in `cfg.DropItemDetailCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DropSubItem {
    #[serde(default)]
    pub drop_type: i32,
    #[serde(default)]
    pub value: i32,
    #[serde(default)]
    pub num: i32,
    #[serde(default)]
    pub probability: i32,
}

/// Weighted detail pool decoded from `cfg.DropItemDetailCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DropItemDetailCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub sub_items: Vec<DropSubItem>,
}

/// Chat bubble skin decoded from `cfg.ChatBubbleCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatBubbleCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub own_icon: String,
    #[serde(default)]
    pub others_icon: String,
    #[serde(default)]
    pub self_text_color: String,
    #[serde(default)]
    pub other_text_color: String,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub no_have_if_show: bool,
}

/// Effect parameter entry inside `cfg.TalentCfg2.json` and `cfg.TalentCombinedCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Talent2Effect {
    #[serde(default)]
    pub effect_params: i32,
    #[serde(default)]
    pub effect_type: i32,
}

/// V2 talent node decoded from `cfg.TalentCfg2.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentCfg2Entry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub art_resources: String,
    #[serde(default)]
    pub art_resources_mask: String,
    #[serde(default)]
    pub awaken_task_id: i32,
    #[serde(default)]
    pub cost: i32,
    #[serde(default)]
    pub effects: Vec<Talent2Effect>,
    #[serde(default)]
    pub first_talent_id: i32,
    #[serde(default)]
    pub group_id: i32,
    #[serde(default)]
    pub index: i32,
    #[serde(default)]
    pub is_forbidden: bool,
    #[serde(default)]
    pub last_talent_id: i32,
    #[serde(default)]
    pub next_talent_id: i32,
    #[serde(default)]
    pub percondition_talent_id: i32,
    #[serde(default)]
    pub rare_value: i32,
    #[serde(default)]
    pub star: i32,
    #[serde(default)]
    pub talent_style: i32,
    #[serde(default)]
    pub talent_subclass: i32,
    #[serde(default)]
    pub task_can_see: bool,
    #[serde(default)]
    pub unlock_mental_level: i32,
    #[serde(default)]
    pub up_talent_cost: i32,
}

/// Talent resonance combo rule from `cfg.TalentCombinedCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentCombinedCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub cost: i32,
    #[serde(default)]
    pub talent_style: i32,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub icon_grey: String,
    #[serde(default)]
    pub effects: Vec<Talent2Effect>,
}

/// Talent refresh cost progression from `cfg.TalentEquipRefreshCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentEquipRefreshCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub base_cost: i32,
    #[serde(default)]
    pub cost_add: i32,
    #[serde(default)]
    pub max_cost: i32,
    #[serde(default)]
    pub refresh_type: i32,
}

/// Reward pool weight entry for `cfg.TalentLotteryCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentLotteryReward {
    #[serde(default)]
    pub prob: i32,
    #[serde(default)]
    pub reward_num: i32,
}

/// Talent gacha / draw cost entry from `cfg.TalentLotteryCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentLotteryCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub coust_type: i32,
    #[serde(default)]
    pub discount: i32,
    #[serde(default)]
    pub effect: i32,
    #[serde(default)]
    pub more_counst: i32,
    #[serde(default)]
    pub once_coust: i32,
    #[serde(default)]
    pub original_price: i32,
    #[serde(default)]
    pub rewards: Vec<TalentLotteryReward>,
}

/// Talent reset cost entry from `cfg.TalentResetCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentResetCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub cost_item_id: i32,
    #[serde(default)]
    pub cost_item_num: i32,
    #[serde(default)]
    pub cost_monty_num: i32,
    #[serde(default)]
    pub cost_monty_type: i32,
}

/// Talent scheme slot unlock cost from `cfg.TalentSchemeUnlockCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentSchemeUnlockCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub cost_item_id: i32,
    #[serde(default)]
    pub cost_num: i32,
}

/// Talent title prefix entry from `cfg.TalentTitlePrefixCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentTitlePrefixCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub min_mental_level: i32,
    #[serde(default)]
    pub max_mental_level: i32,
    #[serde(default)]
    pub min_physique_level: i32,
    #[serde(default)]
    pub max_physique_level: i32,
}

/// Talent title suffix entry from `cfg.TalentTitleSuffixCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TalentTitleSuffixCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub min_star: f32,
    #[serde(default)]
    pub max_star: f32,
    #[serde(default)]
    pub talent_subclass: i32,
}

/// Active talent combat skill from `cfg.ActiveSkillCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveSkillCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub audio_id: i32,
    #[serde(default)]
    pub come_from: i32,
    #[serde(default)]
    pub come_from_param: i32,
    #[serde(default)]
    pub is_forbidden: bool,
}

/// Core gameplay skill cooldown descriptor from `cfg.Skill.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkillCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub group_id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cd: i32,
    #[serde(default)]
    pub cd_type: i32,
    #[serde(rename = "type", default)]
    pub skill_type: i32,
}

/// Skill UI info descriptor from `cfg.SkillInfo.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfoEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub icon_bg: String,
}

/// Community custom server rule row from `cfg.CommunityCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CommunityCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub sort_id: i32,
    #[serde(default)]
    pub ui_desc: String,
    #[serde(default)]
    pub ui_type: i32,
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub drop_down_list: Vec<i32>,
    #[serde(default)]
    pub drop_down_strings: Vec<String>,
    #[serde(default)]
    pub page_type: i32,
    #[serde(default)]
    pub server_type: String,
}

/// Map/tactical marker rule from `cfg.ZhanJuMarkCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ZhanJuMarkCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mark_icon: String,
    #[serde(default)]
    pub mark_type: i32,
    #[serde(default)]
    pub show_distance: f32,
    #[serde(default)]
    pub show_time: i32,
}

/// Help/rule dialog entry from `cfg.HelpInfoCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HelpInfoCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: String,
}

/// Top-banner reminder entry with icon & countdown flag from `cfg.ImageAndTextReminderCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ImageAndTextReminderCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub time: i32,
    #[serde(rename = "type", default)]
    pub kind: i32,
}

/// Newbie tips mode taxonomy entry from `cfg.NewbieTipsModeTypeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NewbieTipsModeTypeCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub second_type: String,
    #[serde(rename = "type", default)]
    pub mode_type: i32,
}

/// Attribute bullet inside `cfg.NewbieTipsModelIntroduceCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModeIntroduceAttr {
    #[serde(default)]
    pub attribute: String,
    #[serde(default)]
    pub content: String,
}

/// War-situation introduction & rule bullets from `cfg.NewbieTipsModelIntroduceCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NewbieTipsModelIntroduceCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub war_situation_name: String,
    #[serde(default)]
    pub model_info: Vec<ModeIntroduceAttr>,
}

/// Competition schedule metadata from `cfg.CompetionInfoCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CompetionInfoCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub battle_type: i32,
    #[serde(default)]
    pub map_id: i32,
    #[serde(rename = "apply_start_time", default)]
    pub apply_start_time: String,
    #[serde(rename = "apply_end_time", default)]
    pub apply_end_time: String,
    #[serde(rename = "middleRewardTime", default)]
    pub middle_reward_time: String,
    #[serde(rename = "start_battle_time", default)]
    pub start_battle_time: String,
}

/// Competition prize share row from `cfg.CompetitionReward.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CompetitionRewardEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub percent1: f32,
    #[serde(default)]
    pub percent2: f32,
}

/// Community server duration option from `cfg.CommunityServerCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CommunityServerCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub day: i32,
}

/// Matchmaking confirmation rule from `cfg.MatchmakingCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MatchmakingCfgEntry {
    #[serde(rename = "type", default)]
    pub match_type: i32,
    #[serde(default)]
    pub max_confirm_time: i32,
}

/// Air drop supply crate entry from `cfg.AirDropBoxCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AirDropBoxCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub drop_id: i32,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub hp: i32,
    #[serde(default)]
    pub map_icon: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub need_unlock: bool,
    #[serde(default)]
    pub unlock_time: i32,
}

/// Crafting recipe metadata from `cfg.CraftRecipeCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CraftRecipeCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub material: HashMap<String, i32>,
    #[serde(default)]
    pub out_num: i32,
    #[serde(default)]
    pub time: i32,
}

/// Friend relationship tier metadata from `cfg.FriendRelationshipCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FriendRelationshipCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub relation_ship_name: String,
    #[serde(default)]
    pub max_relation_count: i32,
    #[serde(default)]
    pub need_favorable_value: i32,
}

/// Forbidden/ban reason string mapping from `cfg.ForbidTipsCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ForbidTipsCfgEntry {
    #[serde(default)]
    pub str_id: i32,
    #[serde(default)]
    pub list_reason: Vec<String>,
}

/// Kill VFX config entry from `cfg.KillEffectCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KillEffectCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub effect_id: i32,
    #[serde(default)]
    pub loop_time: f32,
    #[serde(default)]
    pub position: String,
    #[serde(default)]
    pub rotation: String,
    #[serde(default)]
    pub scale: String,
}

/// Campfire/heater aura effect entry from `cfg.HeatEffectCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HeatEffectCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub restore_hp: i32,
    #[serde(default)]
    pub restore_hunger: i32,
}

/// Electronic interference zone rule from `cfg.InterfereEffectCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InterfereEffectCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(rename = "effect_type", default)]
    pub effect_type: i32,
    #[serde(default)]
    pub duration: i32,
    #[serde(default)]
    pub is_continue: bool,
    #[serde(default)]
    pub is_percentage: bool,
    #[serde(default)]
    pub level: i32,
    #[serde(default)]
    pub value: i32,
}

/// World/minimap background texture entry from `cfg.MapImageCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MapImageCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub icon: String,
}

/// Map interactive region tooltip hotspot from `cfg.MapTipsAreaCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MapTipsAreaCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub map_id: i32,
    #[serde(default)]
    pub tips: i32,
    #[serde(default)]
    pub tips_pos: Vec<i32>,
    #[serde(default)]
    pub touch_rect: Vec<i32>,
    #[serde(default)]
    pub touch_rect_en: Vec<i32>,
}

/// Vehicle fuel capacity entry from `cfg.VehicleFuelCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VehicleFuelCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub milliliter: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct SavedFriendEntry {
    pub name: String,
    pub note: String,
    pub online: bool,
    pub relation_lv: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct SavedBlueprintSlot {
    pub id: u32,
    pub name: String,
    pub part_count: u32,
    pub floor_count: u32,
    pub wood_cost: u32,
    pub stone_cost: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct SavedChatEntry {
    pub channel: u8,
    pub sender: String,
    pub text: String,
}

/// Persistent lobby progression state backing Mail, Achievements, Talents, Blueprints,
/// Friends, Legions, Activity Sign-In, Daily Gifts, VIP, and Chat panels.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LobbyMetaSave {
    pub active_title: String,
    pub read_mail_ids: Vec<u32>,
    pub claimed_mail_ids: Vec<u32>,
    pub deleted_mail_ids: Vec<u32>,
    pub claimed_achievement_ids: Vec<i32>,
    pub talent_points: u32,
    pub talent_physique_lv: u32,
    pub talent_mental_lv: u32,
    pub unlocked_talent_ids: Vec<i32>,
    pub legion_name: String,
    pub legion_notice: String,
    pub joined_legion_id: Option<u32>,
    pub friends: Vec<SavedFriendEntry>,
    pub blacklisted_names: Vec<String>,
    pub signed_in_days: Vec<u32>,
    pub claimed_activity_ids: Vec<i32>,
    pub claimed_daily_gifts: Vec<u32>,
    pub first_punch_claimed: bool,
    pub vip_daily_claimed: bool,
    pub saved_blueprints: Vec<SavedBlueprintSlot>,
    pub chat_history: Vec<SavedChatEntry>,
    pub avatar_id: i32,
    pub avatar_frame_id: i32,
    pub hide_backpack: bool,
    pub role_signature: String,
    pub showcase_achievement_ids: Vec<i32>,
    pub total_online_secs: u64,
    pub war_history_bs_ids: Vec<u32>,
    pub equipped_talent_ids: Vec<i32>,
    pub talent_levels: HashMap<i32, u8>,
    pub talent_active_scheme: u8,
    pub talent_schemes: Vec<Vec<i32>>,
    pub talent_selected_skill_id: i32,
    pub talent_title_prefix_id: i32,
    pub talent_title_suffix_id: i32,
    pub subscribed_war_modes: Vec<u8>,
}

impl Default for LobbyMetaSave {
    fn default() -> Self {
        Self {
            active_title: "Island Survivor".to_owned(),
            read_mail_ids: Vec::new(),
            claimed_mail_ids: Vec::new(),
            deleted_mail_ids: Vec::new(),
            claimed_achievement_ids: Vec::new(),
            talent_points: 50,
            talent_physique_lv: 1,
            talent_mental_lv: 1,
            unlocked_talent_ids: Vec::new(),
            legion_name: String::new(),
            legion_notice: "Fight together on Survival Island.".to_owned(),
            joined_legion_id: None,
            friends: vec![
                SavedFriendEntry {
                    name: "Lena_Recon".to_owned(),
                    note: "Scout".to_owned(),
                    online: true,
                    relation_lv: 2,
                },
                SavedFriendEntry {
                    name: "Marcus_Eng".to_owned(),
                    note: "Builder".to_owned(),
                    online: true,
                    relation_lv: 3,
                },
                SavedFriendEntry {
                    name: "Kira_Sniper".to_owned(),
                    note: "Overwatch".to_owned(),
                    online: false,
                    relation_lv: 1,
                },
            ],
            blacklisted_names: Vec::new(),
            signed_in_days: vec![1],
            claimed_activity_ids: Vec::new(),
            claimed_daily_gifts: Vec::new(),
            first_punch_claimed: false,
            vip_daily_claimed: false,
            saved_blueprints: vec![SavedBlueprintSlot {
                id: 1,
                name: "Starter Cabin".to_owned(),
                part_count: 18,
                floor_count: 4,
                wood_cost: 180,
                stone_cost: 90,
            }],
            chat_history: vec![
                SavedChatEntry {
                    channel: 0,
                    sender: "Survival HQ".to_owned(),
                    text: "100P UDP island matchmaking is ready.".to_owned(),
                },
                SavedChatEntry {
                    channel: 1,
                    sender: "Lena_Recon".to_owned(),
                    text: "Supply drop landed near North Harbor!".to_owned(),
                },
            ],
            avatar_id: 1,
            avatar_frame_id: 0,
            hide_backpack: false,
            role_signature: "Ready to survive on the island.".to_owned(),
            showcase_achievement_ids: vec![1],
            total_online_secs: 5_400,
            war_history_bs_ids: Vec::new(),
            equipped_talent_ids: Vec::new(),
            talent_levels: HashMap::new(),
            talent_active_scheme: 0,
            talent_schemes: vec![Vec::new(); 3],
            talent_selected_skill_id: 0,
            talent_title_prefix_id: 0,
            talent_title_suffix_id: 0,
            subscribed_war_modes: Vec::new(),
        }
    }
}

impl LobbyMetaSave {
    pub fn completed_achievement_count(&self, profile: &PlayerProfileSave, total: usize) -> usize {
        let base_done = 1usize + usize::from(profile.level > 1) + usize::from(self.joined_legion_id.is_some());
        (base_done + self.claimed_achievement_ids.len()).min(total.max(1))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalAccountRoleSave {
    pub account_name: String,
    pub server_id: Option<u32>,
    pub role: LocalRoleProfile,
}

/// Local replacement for a StoreMgr GsBagItem; instance identity is separate from item ID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LobbyStoreItemSave {
    pub instance_id: i32,
    pub item_id: i32,
    pub count: i32,
}

/// Explicit role snapshot excludes login credentials and global client preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalRoleProfile {
    pub role_name: String,
    pub level: u32,
    pub exp: u32,
    pub gold: u64,
    pub diamond: u64,
    pub coupons: u64,
    pub role_preset_id: i32,
    pub sex_male: bool,
    pub body_variant_idx: usize,
    pub head_variant_idx: usize,
    pub hair_variant_idx: usize,
    pub skin_color_idx: usize,
    pub skin_color_id: i32,
    pub hair_color_id: i32,
    pub head_item_id: i32,
    pub face_item_id: i32,
    pub equipped_prop_idx: usize,
    pub bag_prop_indices: Vec<usize>,
    #[serde(default)]
    pub lobby_store_items: Vec<LobbyStoreItemSave>,
    #[serde(default)]
    pub lobby_equipped_instance_id: Option<i32>,
    pub selected_bg_idx: usize,
    #[serde(default)]
    pub lobby_meta: LobbyMetaSave,
}

impl LocalRoleProfile {
    fn capture(profile: &PlayerProfileSave) -> Self {
        Self {
            role_name: profile.role_name.clone(),
            level: profile.level,
            exp: profile.exp,
            gold: profile.gold,
            diamond: profile.diamond,
            coupons: profile.coupons,
            role_preset_id: profile.role_preset_id,
            sex_male: profile.sex_male,
            body_variant_idx: profile.body_variant_idx,
            head_variant_idx: profile.head_variant_idx,
            hair_variant_idx: profile.hair_variant_idx,
            skin_color_idx: profile.skin_color_idx,
            skin_color_id: profile.skin_color_id,
            hair_color_id: profile.hair_color_id,
            head_item_id: profile.head_item_id,
            face_item_id: profile.face_item_id,
            equipped_prop_idx: profile.equipped_prop_idx,
            bag_prop_indices: profile.bag_prop_indices.clone(),
            lobby_store_items: profile.lobby_store_items.clone(),
            lobby_equipped_instance_id: profile.lobby_equipped_instance_id,
            selected_bg_idx: profile.selected_bg_idx,
            lobby_meta: profile.lobby_meta.clone(),
        }
    }

    fn apply(self, profile: &mut PlayerProfileSave) {
        profile.role_name = self.role_name;
        profile.level = self.level;
        profile.exp = self.exp;
        profile.gold = self.gold;
        profile.diamond = self.diamond;
        profile.coupons = self.coupons;
        profile.role_preset_id = self.role_preset_id;
        profile.sex_male = self.sex_male;
        profile.body_variant_idx = self.body_variant_idx;
        profile.head_variant_idx = self.head_variant_idx;
        profile.hair_variant_idx = self.hair_variant_idx;
        profile.skin_color_idx = self.skin_color_idx;
        profile.skin_color_id = self.skin_color_id;
        profile.hair_color_id = self.hair_color_id;
        profile.head_item_id = self.head_item_id;
        profile.face_item_id = self.face_item_id;
        profile.equipped_prop_idx = self.equipped_prop_idx;
        profile.bag_prop_indices = self.bag_prop_indices;
        profile.lobby_store_items = self.lobby_store_items;
        profile.lobby_equipped_instance_id = self.lobby_equipped_instance_id;
        profile.selected_bg_idx = self.selected_bg_idx;
        profile.lobby_meta = self.lobby_meta;
    }
}

/// Local offline profile, loadout, customization, and `SettingMgr`-aligned preferences
/// persisted cleanly as JSON on disk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Resource)]
#[serde(default)]
pub struct PlayerProfileSave {
    pub native_settings: std::collections::BTreeMap<String, f32>,
    /// Native PCKeyCodeCfg row ID to primary/secondary key chords; global client preference.
    pub native_keybinds: std::collections::BTreeMap<i32, Vec<Vec<i32>>>,
    pub schema_version: u32,
    /// Persisted login identity (`PlayerPrefsData.Account`), independent of the role name.
    pub account_name: String,
    /// Editable character nickname (`RoleMgr.CreateRoleName`).
    pub role_name: String,
    pub level: u32,
    pub exp: u32,
    pub gold: u64,
    pub diamond: u64,
    pub coupons: u64,
    pub role_preset_id: i32,
    pub sex_male: bool,
    pub body_variant_idx: usize,
    pub head_variant_idx: usize,
    pub hair_variant_idx: usize,
    pub skin_color_idx: usize,
    pub skin_color_id: i32,
    pub hair_color_id: i32,
    pub head_item_id: i32,
    pub face_item_id: i32,
    pub equipped_prop_idx: usize,
    pub bag_prop_indices: Vec<usize>,
    /// Role-owned lobby storage. StoreMgr stock is replaced by SGsItems; Init grants nothing.
    pub lobby_store_items: Vec<LobbyStoreItemSave>,
    pub lobby_equipped_instance_id: Option<i32>,
    pub selected_bg_idx: usize,
    pub music_volume: f32,
    pub sfx_volume: f32,
    pub fps_tier: u8,
    pub quality_tier: u8,
    pub lang_index: i32,
    pub keybinds: KeybindProfile,
    pub high_contrast_hud: bool,
    #[serde(default = "default_true")]
    pub show_control_hints: bool,
    /// Legacy account-only ownership list, retained for migration. `local_roles` owns roles.
    pub created_roles: Vec<String>,
    pub local_roles: Vec<LocalAccountRoleSave>,
    pub active_role_key: Option<LocalRoleKey>,
    /// Old saves with ambiguous ownership retain their role data without assigning it.
    pub unassigned_legacy_role: Option<LocalRoleProfile>,
    #[serde(skip, default = "default_true")]
    pub save_allowed: bool,
    /// Last `AuthMgr.sessionKey` entered in `LoginAccoutPanel`.
    pub session_key: String,
    /// Cached account list mirroring `PlayerPrefs.GetString("dev_Accounts")`.
    pub dev_accounts: Vec<String>,
    /// Persistent lobby progression (mail, talents, blueprints, friends, legions, events, chat).
    #[serde(default)]
    pub lobby_meta: LobbyMetaSave,
}

impl Default for PlayerProfileSave {
    fn default() -> Self {
        Self {
            native_settings: Default::default(),
            native_keybinds: Default::default(),
            schema_version: 2,
            account_name: "Survivor_01".to_owned(),
            role_name: "Survivor_01".to_owned(),
            level: 1,
            exp: 120,
            gold: 2_500,
            diamond: 180,
            coupons: 50,
            role_preset_id: 1,
            sex_male: true,
            body_variant_idx: 0,
            head_variant_idx: 0,
            hair_variant_idx: 0,
            skin_color_idx: 0,
            skin_color_id: 1,
            hair_color_id: 150,
            head_item_id: 20500,
            face_item_id: 20550,
            equipped_prop_idx: 4, // wq_m4_1 in manifest.props
            bag_prop_indices: (0..10).collect(),
            lobby_store_items: Vec::new(),
            lobby_equipped_instance_id: None,
            selected_bg_idx: 0,
            music_volume: 0.45,
            sfx_volume: 0.85,
            fps_tier: 2,
            quality_tier: 2,
            lang_index: 0,
            keybinds: KeybindProfile::default(),
            high_contrast_hud: false,
            show_control_hints: true,
            created_roles: Vec::new(),
            local_roles: Vec::new(),
            active_role_key: None,
            unassigned_legacy_role: None,
            save_allowed: true,
            session_key: String::new(),
            dev_accounts: vec![
                "Survivor_01".to_owned(),
                "Andlua".to_owned(),
                "AlphaScout".to_owned(),
                "Builder_UA".to_owned(),
            ],
            lobby_meta: LobbyMetaSave::default(),
        }
    }
}

impl PlayerProfileSave {
    /// Returns the OS-appropriate persistent profile save path (`~/.local/share/bevy_zero_game/profile.json`).
    pub fn resolve_save_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg).join("bevy_zero_game/profile.json");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home).join(".local/share/bevy_zero_game/profile.json");
        }
        std::env::temp_dir().join("bevy_zero_game_profile.json")
    }

    /// Reads `profile.json` from `path`, gracefully falling back to [`Default::default()`].
    pub fn load_from_disk_or_default(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::decode_json(&raw).unwrap_or_else(|err| {
            warn!("Profile load rejected: {err}. Existing save will be preserved.");
            Self {
                save_allowed: false,
                ..Self::default()
            }
        })
    }

    /// Writes `self` atomically to `path`, creating parent directories as needed.
    pub fn save_to_disk(&self, path: &Path) -> Result<(), String> {
        if !self.save_allowed {
            return Err("Existing profile could not be loaded; preserving that save.".to_owned());
        }
        let mut saved = self.clone();
        saved.stash_active_role();
        atomic_write_json(path, &saved)
    }

    /// Explicitly migrate the former single-profile format, where the role editor also
    /// overwrote `account_name`. Only a sole recorded owner can recover that snapshot.
    pub fn decode_json(raw: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let version = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(1);
        if version > 2 {
            return Err(format!("unsupported profile schema {version}"));
        }
        let mut profile: Self = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if version == 1 {
            profile.role_name = profile.account_name.clone();
            profile.created_roles.sort();
            profile.created_roles.dedup();
            if let [owner] = profile.created_roles.as_slice() {
                let owner = owner.clone();
                profile.local_roles.push(LocalAccountRoleSave {
                    account_name: owner.clone(),
                    // The old save did not record a server. Bind it once at next login.
                    server_id: None,
                    role: LocalRoleProfile::capture(&profile),
                });
                profile.account_name = owner;
            } else {
                profile.unassigned_legacy_role = Some(LocalRoleProfile::capture(&profile));
            }
            profile.schema_version = 2;
        }
        Ok(profile)
    }

    pub fn has_saved_role(&self, account: &str, server_id: u32) -> bool {
        self.local_roles.iter().any(|entry| {
            entry.account_name == account
                && (entry.server_id == Some(server_id) || entry.server_id.is_none())
        })
    }

    /// Activate only this account's role on the selected endpoint. A new account gets a
    /// fresh character draft; account switching cannot inherit another player's role.
    pub fn activate_role(&mut self, account: &str, server_id: u32) -> bool {
        self.stash_active_role();
        self.account_name = account.to_owned();
        let key = LocalRoleKey {
            account_name: account.to_owned(),
            server_id,
        };
        let saved = self
            .local_roles
            .iter_mut()
            .find(|entry| {
                entry.account_name == account
                    && (entry.server_id == Some(server_id) || entry.server_id.is_none())
            })
            .map(|entry| {
                entry.server_id = Some(server_id);
                entry.role.clone()
            });
        if let Some(role) = saved {
            role.apply(self);
            self.active_role_key = Some(key);
            true
        } else {
            LocalRoleProfile::capture(&Self::default()).apply(self);
            self.role_name.clear();
            self.active_role_key = None;
            false
        }
    }

    pub fn complete_role_creation(&mut self, account: &str, server_id: u32) {
        self.account_name = account.to_owned();
        self.active_role_key = Some(LocalRoleKey {
            account_name: account.to_owned(),
            server_id,
        });
        self.stash_active_role();
        if !self.created_roles.iter().any(|owner| owner == account) {
            self.created_roles.push(account.to_owned());
        }
    }

    fn stash_active_role(&mut self) {
        let Some(key) = self.active_role_key.clone() else {
            return;
        };
        let role = LocalRoleProfile::capture(self);
        if let Some(entry) = self.local_roles.iter_mut().find(|entry| {
            entry.account_name == key.account_name && entry.server_id == Some(key.server_id)
        }) {
            entry.role = role;
        } else {
            self.local_roles.push(LocalAccountRoleSave {
                account_name: key.account_name,
                server_id: Some(key.server_id),
                role,
            });
        }
    }

}

/// Injectable profile destination; native runtime uses the normal per-user save location.
#[derive(Debug, Clone, Resource)]
pub struct PlayerProfileStorage(pub PathBuf);

impl Default for PlayerProfileStorage {
    fn default() -> Self {
        Self(PlayerProfileSave::resolve_save_path())
    }
}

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

pub(crate) struct SmallConfigBundle {
    native_consts: HashMap<String, serde_json::Value>,
    native_consts_bs: HashMap<String, serde_json::Value>,
    version: VersionInfo,
    res_config: ResConfigData,
    server_path: ServerPath,
    server_list: ServerListData,
    zhanju_cfgs: Vec<ZhanJuCfgEntry>,
    zhanju_regions: Vec<ZhanjuRegionCfgEntry>,
    battle_maps: Vec<BattleMapCfgEntry>,
    map_icons: Vec<MapIconCfgEntry>,
    lang_indices: Vec<MultiLanguageIndexEntry>,
    main_bgs: Vec<MainBgEntry>,
    load_descs: Vec<LoadDescEntry>,
    load_panels: Vec<LoadPanelCfgEntry>,
    strings: HashMap<i32, String>,
    battle_loading_tips: Vec<BattleLoadingTipEntry>,
    close_weapons: Vec<CloseWeaponEntry>,
    establish_roles: Vec<EstablishRoleEntry>,
    guns: Vec<GunCfgEntry>,
    bullet_cfgs: Vec<BulletCfgEntry>,
    bullet_trail_cfgs: Vec<BulletTrailCfgEntry>,
    throw_cfgs: Vec<ThrowCfgEntry>,
    action_cfgs: Vec<ActionCfgEntry>,
    role_fashions: Vec<RoleFashionEntry>,
    equip_skin_cfgs: Vec<EquipSkinCfgEntry>,
    role_heads: Vec<RoleHeadEntry>,
    skin_colors: Vec<SkinColorEntry>,
    equip_cfgs: Vec<EquipCfgEntry>,
    cn_name_pools: [Vec<String>; 5],
    build_parts: Vec<BuildPartEntry>,
    tree_cfgs: Vec<TreeCfgEntry>,
    scene_cells: Vec<SceneCellEntry>,
    effect_cfgs: Vec<EffectCfgEntry>,
    sound_cfgs: Vec<SoundCfgEntry>,
    scene_sound_cfgs: Vec<SceneSoundCfgEntry>,
    foot_sound_ground_cfgs: Vec<FootSoundGroundTextureCfgEntry>,
    build_part_detect_cfgs: Vec<BuildPartDetectCfgEntry>,
    build_skin_cfgs: Vec<BuildSkinCfgEntry>,
    battle_level_cfgs: Vec<BattleLevelCfgEntry>,
    turret_cfgs: Vec<TurretCfgEntry>,
    monster_cfgs: Vec<MonsterCfgEntry>,
    port_boss_cfgs: Vec<PortBossMonsterEntry>,
    heli_monster_cfgs: Vec<HelicopterMonsterCfgEntry>,
    tank_monster_cfgs: Vec<TankMonsterCfgEntry>,
    boss_refresh_cfgs: Vec<BaseBossRefreshTimeCfgEntry>,
    vehicle_cfgs: Vec<VehicleCfgEntry>,
    car_cfgs: Vec<CarCfgEntry>,
    plane_cfgs: Vec<PlaneCfgEntry>,
    tank_cfgs: Vec<TankCfgEntry>,
    ship_cfgs: Vec<ShipCfgEntry>,
    freighter_cfgs: Vec<FreighterCfgEntry>,
    vehicle_weapon_cfgs: Vec<VehicleWeaponCfgEntry>,
    electric_turret_cfgs: Vec<ElectricTurretCfgEntry>,
    battery_cfgs: Vec<BatteryCapacityCfgEntry>,
    shortcut_keys: Vec<ShortCutKeysEntry>,
    pc_key_codes: Vec<PcKeyCodeEntry>,
    system_item_count: usize,
    drawing_cfgs: Vec<DrawingCfgEntry>,
    shop_cfgs: Vec<ShopCfgEntry>,
    newbee_shop_cfgs: Vec<NewbeeShopCfgEntry>,
    special_shop_cfgs: Vec<SpecialShopCfgEntry>,
    talent_cfgs: Vec<TalentCfgEntry>,
    talent_physique_cfgs: Vec<TalentTierCfgEntry>,
    talent_mental_cfgs: Vec<TalentTierCfgEntry>,
    achievement_tasks: Vec<AchievementTaskCfgEntry>,
    achievement_effects: Vec<AchievementLevelEffectCfgEntry>,
    blueprint_build_items: Vec<BluePrintBuildItemEntry>,
    army_group_levels: Vec<ArmyGroupLevelEntry>,
    army_group_powers: Vec<ArmyGroupPowerEntry>,
    seven_day_signins: Vec<SevenDaysSignInEntry>,
    activity_tasks: Vec<ActivityPanelTaskEntry>,
    daily_gift_cfgs: Vec<DaylyGiftCfgEntry>,
    base_everyday_gift_cfgs: Vec<BaseEverydayGiftCfgEntry>,
    blue_diamond_gift_cfgs: Vec<BlueDiamondGiftCfgEntry>,
    vip_levels: Vec<VipLevelEntry>,
    season_cfgs: Vec<SeasonCfgEntry>,
    ladder_cfgs: Vec<LadderCfgEntry>,
    role_head_frame_cfgs: Vec<RoleHeadFrameCfgEntry>,
    role_suit_skin_cfgs: Vec<RoleSuitSkinCfgEntry>,
    equip_suit_skin_cfgs: Vec<EquipSuitSkinCfgEntry>,
    equip_part_cfgs: Vec<EquipPartCfgEntry>,
    equip_slot_cfgs: Vec<EquipSlotCfgEntry>,
    equip_slot_type_cfgs: Vec<EquipSlotTypeCfgEntry>,
    gun_skin_cfgs: Vec<GunSkinCfgEntry>,
    gun_effect_skin_cfgs: Vec<GunEffectSkinCfgEntry>,
    accessory_skin_cfgs: Vec<AccessorySkinCfgEntry>,
    bomb_effect_skin_cfgs: Vec<BombEffectSkinCfgEntry>,
    penqi_skin_cfgs: Vec<PenQiSkinCfgEntry>,
    change_icon_cfgs: Vec<ChangeIconCfgEntry>,
    drop_item_cfgs: Vec<DropItemCfgEntry>,
    drop_item_detail_cfgs: Vec<DropItemDetailCfgEntry>,
    chat_bubble_cfgs: Vec<ChatBubbleCfgEntry>,
    base_sign_skin_cfgs: Vec<BaseSignSkinCfgEntry>,
    swim_skin_cfgs: Vec<SwimSkinCfgEntry>,
    skin_label_cfgs: Vec<SkinLabelCfgEntry>,
    skin_upgrade_cfgs: Vec<SkinUpgradeCfgEntry>,
    role_skin_upgrade_cfgs: Vec<RoleSkinUpgradeCfgEntry>,
    look_model_hide_cfgs: Vec<LookModelHideCfgEntry>,
    infor_panel_model_pos_cfgs: Vec<InforPanelModelPosCfgEntry>,
    quality_cfgs: Vec<QualityCfgEntry>,
    task_cfgs: Vec<TaskCfgEntry>,
    talent_cfgs2: Vec<TalentCfg2Entry>,
    talent_combined_cfgs: Vec<TalentCombinedCfgEntry>,
    talent_equip_refresh_cfgs: Vec<TalentEquipRefreshCfgEntry>,
    talent_lottery_cfgs: Vec<TalentLotteryCfgEntry>,
    talent_reset_cfgs: Vec<TalentResetCfgEntry>,
    talent_scheme_unlock_cfgs: Vec<TalentSchemeUnlockCfgEntry>,
    talent_title_prefix_cfgs: Vec<TalentTitlePrefixCfgEntry>,
    talent_title_suffix_cfgs: Vec<TalentTitleSuffixCfgEntry>,
    active_skill_cfgs: Vec<ActiveSkillCfgEntry>,
    skill_cfgs: Vec<SkillCfgEntry>,
    skill_infos: Vec<SkillInfoEntry>,
    community_cfgs: Vec<CommunityCfgEntry>,
    zhanju_mark_cfgs: Vec<ZhanJuMarkCfgEntry>,
    help_info_cfgs: Vec<HelpInfoCfgEntry>,
    newbie_tips_mode_type_cfgs: Vec<NewbieTipsModeTypeCfgEntry>,
    newbie_tips_model_introduce_cfgs: Vec<NewbieTipsModelIntroduceCfgEntry>,
    competion_info_cfgs: Vec<CompetionInfoCfgEntry>,
    competition_rewards: Vec<CompetitionRewardEntry>,
    image_and_text_reminder_cfgs: Vec<ImageAndTextReminderCfgEntry>,
    community_server_cfgs: Vec<CommunityServerCfgEntry>,
    matchmaking_cfgs: Vec<MatchmakingCfgEntry>,
    air_drop_box_cfgs: Vec<AirDropBoxCfgEntry>,
    craft_recipe_cfgs: Vec<CraftRecipeCfgEntry>,
    friend_relationship_cfgs: Vec<FriendRelationshipCfgEntry>,
    forbid_tips_cfgs: Vec<ForbidTipsCfgEntry>,
    kill_effect_cfgs: Vec<KillEffectCfgEntry>,
    heat_effect_cfgs: Vec<HeatEffectCfgEntry>,
    interfere_effect_cfgs: Vec<InterfereEffectCfgEntry>,
    map_image_cfgs: Vec<MapImageCfgEntry>,
    map_tips_area_cfgs: Vec<MapTipsAreaCfgEntry>,
    vehicle_fuel_cfgs: Vec<VehicleFuelCfgEntry>,
    warnings: Vec<String>,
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

struct UiIconCatalog {
    by_key: HashMap<String, String>,
    by_dir: HashMap<String, Vec<(String, String)>>,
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

fn ui_icon_catalog() -> &'static UiIconCatalog {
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

fn load_multilang_map_from_dir(cfg_dir: &Path) -> Result<HashMap<String, Vec<String>>, String> {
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

fn load_multilang_names_from_dir(cfg_dir: &Path) -> Vec<Vec<String>> {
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
fn build_weapon_catalog_from_dir(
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

#[cfg(test)]
pub fn load_item_configs_for_tests() -> GameConfigs {
    let mut configs = load_small_configs_for_tests();
    configs.item_cfgs = build_weapon_catalog_from_dir(&resolve_assets_root().join("config"), &configs.guns, &configs.close_weapons, &[]).0;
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
        assert!(
            small.load_panels.len() >= 3,
            "LoadPanelCfg must load 3 backdrops"
        );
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
        assert_eq!(small.drawing_cfgs.len(), 315);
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

    #[test]
    fn legacy_role_migrates_only_to_its_single_recorded_owner_once() {
        let raw = r#"{"account_name":"OldNickname","created_roles":["Account_A"],"gold":4321}"#;
        let mut profile = PlayerProfileSave::decode_json(raw).expect("legacy save");
        assert_eq!(profile.account_name, "Account_A");
        assert!(!profile.has_saved_role("Account_B", 10));
        assert!(profile.activate_role("Account_A", 10));
        assert_eq!(profile.role_name, "OldNickname");
        assert_eq!(profile.gold, 4321);
        assert!(!profile.has_saved_role("Account_A", 11));
        let raw = serde_json::to_string(&profile).expect("serialized migrated save");
        let restored = PlayerProfileSave::decode_json(&raw).expect("schema 2");
        assert_eq!(restored, profile);
    }

    #[test]
    fn ambiguous_legacy_ownership_preserves_data_without_granting_a_role() {
        let raw = r#"{"account_name":"OldNickname","created_roles":["A","B"],"gold":4321}"#;
        let mut profile = PlayerProfileSave::decode_json(raw).expect("legacy save");
        assert!(!profile.has_saved_role("A", 10));
        assert!(!profile.has_saved_role("B", 10));
        assert!(!profile.activate_role("A", 10));
        let legacy = profile
            .unassigned_legacy_role
            .as_ref()
            .expect("retained role data");
        assert_eq!(legacy.role_name, "OldNickname");
        assert_eq!(legacy.gold, 4321);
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
            version: 1,
            wood: 420,
            stone: 210,
            iron: 88,
            fiber: 55,
            ammo: 120,
            bandages: 4,
            generator_fuel: 750,
            structures: vec![SavedStructureEntry {
                kind: 8,
                tier: 1,
                x: 4.2,
                y: 12.0,
                z: -8.4,
                yaw_steps: 2,
                hp: 300,
                max_hp: 300,
                is_open: true,
                fuel: 750,
            }],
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

    /// A version 2 base save as the game writes it today: a generator and a tier 3 wall.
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

    #[test]
    fn a_version_2_base_save_loads_from_disk() {
        let tmp = std::env::temp_dir().join(format!("bevy_zero_game_base_v2_{}.json", std::process::id()));
        std::fs::write(&tmp, BASE_SAVE_V2).expect("write v2 fixture");
        let loaded = BaseSaveData::load_from_disk(&tmp);
        let _ = std::fs::remove_file(&tmp);
        let loaded = loaded.expect("version 2 must load");

        assert_eq!(loaded.version, 2);
        assert_eq!(
            (loaded.wood, loaded.stone, loaded.iron, loaded.fiber, loaded.ammo, loaded.bandages),
            (90, 12, 7, 30, 60, 2)
        );
        assert_eq!(loaded.generator_fuel, 512);
        assert_eq!(
            loaded.structures,
            [
                SavedStructureEntry {
                    kind: 8, tier: 1, x: 4.2, y: 12.0, z: -8.4, yaw_steps: 2,
                    hp: 180, max_hp: 240, is_open: true, fuel: 512,
                },
                SavedStructureEntry {
                    kind: 1, tier: 3, x: 8.4, y: 12.5, z: -8.4, yaw_steps: 1,
                    hp: 450, max_hp: 600, is_open: false, fuel: 0,
                },
            ]
        );
        assert_eq!(
            loaded.owner_key,
            Some(LocalRoleKey { account_name: "Account_A".to_owned(), server_id: 0 })
        );
        let inventory = loaded.inventory.expect("inventory snapshot");
        assert_eq!([50001, 50006, 50008].map(|id| inventory.amount(id)), [90, 12, 7]);
        assert!(loaded.craft_queue.entries.is_empty());
    }

    #[test]
    fn loads_real_effect_audio_build_detect_skin_and_battle_level_configs() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        apply_small_config_bundle(&mut configs, None, bundle);

        assert_eq!(configs.effect_cfgs.len(), 728);
        assert_eq!(configs.sound_cfgs.len(), 1039);
        assert_eq!(configs.scene_sound_cfgs.len(), 1136);
        assert_eq!(configs.foot_sound_ground_cfgs.len(), 44);
        assert_eq!(configs.build_part_detect_cfgs.len(), 3);
        assert_eq!(configs.build_skin_cfgs.len(), 1100);
        assert_eq!(configs.battle_level_cfgs.len(), 15);
        assert_eq!(configs.build_parts.len(), 622);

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
