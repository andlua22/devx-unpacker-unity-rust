//! Row structs of the APK configuration files and decoded `.oc` JSON tables.

use std::collections::HashMap;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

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
    /// The equipment slot the piece is worn in; -1 = none.
    #[serde(default)]
    pub cell_index: i32,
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
    /// May lie in the safe box [observed field; meaning inferred].
    #[serde(default)]
    pub can_safe: bool,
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
    /// The camera state of camera.ab its driver gets; empty in two rows.
    #[serde(default)]
    pub main_camera_state_name: String,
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
    #[serde(default)]
    pub fix_materials: Vec<BuildFixMaterialInfo>,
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

/// Repair material cost entry nested in `cfg.BuildPart.json` and `cfg.VehicleCfg.json`.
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
    /// The tools that fell it: -1 the bare hand, 0 an empty slot.
    #[serde(default)]
    pub cut_tree_tool_infos: Vec<CutTreeToolRow>,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct CutTreeToolRow {
    pub cut_tree_tool_item_id: i32,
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
    #[serde(default)]
    pub habitat: i32,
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
    /// How many seconds the body lies after death.
    #[serde(default)]
    pub disappear_time: f32,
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

/// An ore node of `cfg.MineCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct MineCfgEntry {
    #[serde(default)]
    pub id: i32,
    /// The original's name, a key of `cfg.MultiLanguageCfg`.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    /// The tools that mine it: -1 the bare hand, 0 an empty slot.
    #[serde(default, rename = "mineToolInfos")]
    pub mine_tool_infos: Vec<MineToolRow>,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct MineToolRow {
    pub tool_item_id: i32,
}

/// What a detector makes of an ore, a row of `cfg.SuperMineCfg.json`; `id` is the
/// `cfg.MineCfg` row of the ore.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SuperMineCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub after_id: i32,
    /// The item that does it.
    #[serde(default)]
    pub explore_id: i32,
}

/// What the workbench takes to reach a level, a row of `cfg.WorkbenchLevelUpCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchLevelUpCfgEntry {
    #[serde(default)]
    pub workbench_level: i32,
    #[serde(default)]
    pub material: Vec<DrawingMaterialEntry>,
}

/// The modes that bar an item or a node, a row of `cfg.ModeBlockDropCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModeBlockDropCfgEntry {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub mode_list: Vec<i32>,
}

/// A wild plant of `cfg.CutPlantCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CutPlantCfgEntry {
    #[serde(default)]
    pub id: i32,
    /// The original's name, a key of `cfg.MultiLanguageCfg`.
    #[serde(default)]
    pub name: String,
    /// The `cfg.DropItemCfg` table it gives.
    #[serde(default)]
    pub drop_id: i32,
    /// Seconds from seed to harvest; -1 for a wild plant.
    #[serde(default)]
    pub grown_up_time: i32,
    /// The models of the grown plant and of the sown one, as bundle paths.
    #[serde(default)]
    pub grown_up_model: String,
    #[serde(default)]
    pub seed_model: String,
    /// Its picture on the minimap, as `maptb/...`.
    #[serde(default)]
    pub little_battle_map_icon: String,
}

/// A breakable box or barrel of `cfg.BoxCfg.json`.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BoxCfgEntry {
    #[serde(default)]
    pub id: i32,
    /// The original's name, a key of `cfg.MultiLanguageCfg`.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hp: i32,
    /// The game names the model of each box itself; a test checks it against this.
    #[allow(dead_code)]
    #[serde(default)]
    pub prefab_name: String,
    #[serde(default)]
    pub break_effect_id: i32,
    #[serde(default)]
    pub broke_sound_id: i32,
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
