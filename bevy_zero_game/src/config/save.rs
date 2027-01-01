//! Persisted base saves, key bindings and the player profile.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::*;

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

/// A stack kept in a save outside the bag: a safe box cell or a chest row.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavedStack {
    pub item_id: i32,
    pub amount: i32,
    /// What is left of it.
    pub durability: u16,
}

/// A worn item and the durability it has left.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavedWornItem {
    pub item_id: i32,
    pub left: u16,
}

/// The current quest line group and the counts of its lines.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SavedQuest {
    pub group: u32,
    pub counts: [u16; 4],
}

/// What a player keeps beside the bag, the craft queue and the learned drawings. The steps that
/// bring these features fill them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedPlayerState {
    /// One item id per equipment slot, 0 = empty.
    pub equipment: [i32; 9],
    /// The safe box cells; item id 0 = empty.
    pub safe_box: [SavedStack; 4],
    /// The corruption dose.
    pub corruption: u16,
    pub worn: Vec<SavedWornItem>,
    pub quest: SavedQuest,
    /// Hunger and thirst; `None` in a save made before they were kept.
    pub needs: Option<[u16; 2]>,
    /// Set while the player is dead and has not yet chosen where to come back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub death: Option<SavedDeath>,
}

/// A death the player has not come back from: where the body lies and what he is told.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedDeath {
    pub map_id: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// The cause, as `NetDeathInfo` words it.
    pub killer_kind: u8,
    pub killer_name: String,
    pub weapon_item: i32,
    pub body_part: u8,
    /// (item id, count) that left the bag.
    pub lost: Vec<(i32, i32)>,
    /// Seconds of play until the server brings him back at a random place.
    pub secs_left: f32,
}

/// A vehicle the player set out.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedVehicle {
    /// The `cfg.VehicleCfg` row.
    pub cfg_id: i32,
    pub hp: u32,
    pub fuel: f32,
    pub map_id: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
}

/// A death box of the player. Its time does not run while the game is closed [designed].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedDeathBox {
    pub map_id: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// How long it still lies.
    pub secs: u32,
    /// (item id, count) stacks.
    pub stacks: Vec<(i32, i32)>,
}

/// A plant the player sowed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedPlant {
    pub map_id: i32,
    /// The `cfg.CutPlantCfg` row.
    pub row: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Seconds left until it is grown. A plant does not grow while its session is closed
    /// [designed].
    pub grow_secs: u32,
}

/// A super ore standing on a map. It belongs to no one; a save keeps it, as the detector that
/// made it is spent.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedSuperOre {
    pub map_id: i32,
    /// The id of the node among its map's.
    pub node_id: u16,
    /// Its `cfg.MineCfg` row, so that a node that is now another ore is left alone.
    pub row: i32,
    pub hp: u16,
}

/// Serializable placed structure entry for offline/local-host base persistence. `part_id` is the
/// `cfg.BuildPart` row, which names both the shape and the level.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedStructureEntry {
    pub part_id: i32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw_deg: u16,
    pub hp: u32,
    pub max_hp: u32,
    #[serde(default)]
    pub is_open: bool,
    #[serde(default)]
    pub fuel: u16,
    // The steps that bring these features fill them.
    /// Seconds of fuel left, where the shape burns any.
    #[serde(default)]
    pub fuel_secs: Option<u32>,
    #[serde(default)]
    pub charge_wh: u32,
    /// Rounds loaded.
    #[serde(default)]
    pub ammo: u32,
    #[serde(default)]
    pub contents: Vec<SavedStack>,
    #[serde(default)]
    pub name: String,
    /// The digits of its code lock; empty = no code.
    #[serde(default)]
    pub lock_code: String,
    #[serde(default)]
    pub turned_off: bool,
    /// Seconds of upkeep paid for.
    #[serde(default)]
    pub upkeep_secs: u32,
    /// Seconds until a bag or bed takes its owner again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ready_in: u16,
}

fn is_zero(secs: &u16) -> bool {
    *secs == 0
}

/// The only base save version that is read and written.
pub const BASE_SAVE_VERSION: u32 = 4;

/// What [`decode_base_save`] found in a readable base save file.
#[derive(Debug)]
pub enum DecodedBaseSave {
    Current(Box<BaseSaveData>),
    /// Versions 1 to 3. They are not converted: the user said the old base is not needed (2026-12-25).
    OldFormat(u64),
}

/// Reads the version first, so that a file of another version is never taken for a current one.
/// A file without a version is version 1. Damaged files and unknown versions are errors.
pub fn decode_base_save(raw: &str) -> Result<DecodedBaseSave, String> {
    let value: serde_json::Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
    let version = match value.as_object().ok_or("base save is not a JSON object")?.get("version") {
        None => 1,
        Some(version) => version.as_u64().ok_or("base save version is not a number")?,
    };
    match version {
        1..=3 => Ok(DecodedBaseSave::OldFormat(version)),
        v if v == u64::from(BASE_SAVE_VERSION) => serde_json::from_value(value)
            .map(|data| DecodedBaseSave::Current(Box::new(data)))
            .map_err(|error| error.to_string()),
        other => Err(format!("unsupported base save version {other}")),
    }
}

/// Persistent player base snapshot (`bases/<server>/<account hash>.json`) inspired by APK `DataSaveMgr` / `HomeData`.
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
    /// The map of `structures`. They and their fuel load only into a world of that map.
    pub map_id: i32,
    pub generator_fuel: u16,
    pub structures: Vec<SavedStructureEntry>,
    pub owner_key: Option<LocalRoleKey>,
    pub inventory: Option<crate::crafting::ItemInventory>,
    pub craft_queue: crate::crafting::CraftQueue,
    pub learned_drawings: BTreeSet<i32>,
    pub player: SavedPlayerState,
    /// On all maps; a session speaks only for those of its own.
    pub deployed_vehicles: Vec<SavedVehicle>,
    /// On all maps, like the vehicles.
    pub plants: Vec<SavedPlant>,
    /// On all maps, like the vehicles.
    pub super_ores: Vec<SavedSuperOre>,
    /// On all maps, like the vehicles: what the player's deaths left and nobody has taken.
    pub death_boxes: Vec<SavedDeathBox>,
}

impl Default for BaseSaveData {
    fn default() -> Self {
        Self {
            version: BASE_SAVE_VERSION,
            wood: 180,
            stone: 90,
            iron: 45,
            fiber: 40,
            ammo: 60,
            bandages: 2,
            map_id: 0,
            generator_fuel: 400,
            structures: Vec::new(),
            owner_key: None,
            inventory: None,
            craft_queue: crate::crafting::CraftQueue::default(),
            learned_drawings: BTreeSet::new(),
            player: SavedPlayerState::default(),
            deployed_vehicles: Vec::new(),
            plants: Vec::new(),
            super_ores: Vec::new(),
            death_boxes: Vec::new(),
        }
    }
}

impl BaseSaveData {
    /// Local replacement storage uses the same account/server identity as role snapshots.
    #[cfg(test)]
    pub fn resolve_role_save_path(account: &str, server_id: u32) -> PathBuf {
        Self::role_save_path_in(&PlayerProfileSave::resolve_data_dir(), account, server_id)
    }
    /// The path of [`Self::resolve_role_save_path`] under another data directory.
    pub fn role_save_path_in(data_dir: &Path, account: &str, server_id: u32) -> PathBuf {
        // Fixed FNV-1a filename; the embedded full owner key is also checked before overwriting.
        let mut hash = 0xcbf29ce484222325_u64;
        for byte in account.as_bytes() {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        data_dir
            .join("bases")
            .join(server_id.to_string())
            .join(format!("{hash:016x}.json"))
    }
    /// Loads saved base snapshot from disk if present and valid. A file in the old format or a
    /// refused one gives no base, as a missing file does.
    pub fn load_from_disk(path: &Path) -> Option<Self> {
        Self::read_from_disk(path).unwrap_or_else(|error| {
            warn!("base save `{}` refused: {error}", path.display());
            None
        })
    }

    /// As [`Self::load_from_disk`], but a file that is there and refused (unreadable, damaged or
    /// of a newer version) is an error.
    pub fn read_from_disk(path: &Path) -> Result<Option<Self>, String> {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        match decode_base_save(&raw)? {
            DecodedBaseSave::Current(data) => Ok(Some(*data)),
            DecodedBaseSave::OldFormat(version) => {
                warn!("`{}` is a base save of the old format (version {version}): not loaded", path.display());
                Ok(None)
            }
        }
    }

    /// Atomically writes the base file via temporary sibling + rename. Replaces a file of the
    /// old format, but not a damaged one, one of a newer version or one of another owner.
    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if path.exists() {
            let raw = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
            if let DecodedBaseSave::Current(previous) = decode_base_save(&raw)?
                && previous.owner_key != self.owner_key
            {
                return Err("Existing base belongs to another owner".to_owned());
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

/// Stable local replacement keys. Original server-side role ownership remains external.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalRoleKey {
    pub account_name: String,
    pub server_id: u32,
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
    /// The points the learned talents were bought with, which a reset returns.
    /// `None` in a profile saved before this was recorded. [designed]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub talent_points_spent: Option<u32>,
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
            talent_points_spent: None,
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

/// The only profile schema that is read and written.
const PROFILE_SCHEMA_VERSION: u32 = 2;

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
    /// The switches of the maps that were set by hand; the original keeps them in
    /// `PlayerPrefs`. A resource is `<group>:<id>`, the death places are `DiePos` and
    /// `DiePosLittleMap`. One that is not here is as it starts.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub map_resources: std::collections::BTreeMap<String, bool>,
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
    /// Added to at role creation and read by nothing else: `local_roles` owns roles. It stays
    /// because schema 2 has it.
    pub created_roles: Vec<String>,
    pub local_roles: Vec<LocalAccountRoleSave>,
    pub active_role_key: Option<LocalRoleKey>,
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
            map_resources: Default::default(),
            schema_version: PROFILE_SCHEMA_VERSION,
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

    /// The directory of the profile and of the base saves.
    pub fn resolve_data_dir() -> PathBuf {
        Self::resolve_save_path().parent().unwrap_or_else(|| Path::new(".")).to_path_buf()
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

    /// Reads a profile of the current schema. A file of another schema, or without one, is an
    /// error, so it is kept as it is and not written over. [designed]
    pub fn decode_json(raw: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        let version = value.get("schema_version").and_then(serde_json::Value::as_u64);
        if version != Some(u64::from(PROFILE_SCHEMA_VERSION)) {
            return Err(match version {
                Some(version) => format!("unsupported profile schema {version}"),
                None => "profile has no schema number".to_owned(),
            });
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    pub fn has_saved_role(&self, account: &str, server_id: u32) -> bool {
        self.local_roles.iter().any(|entry| {
            entry.account_name == account && entry.server_id == Some(server_id)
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
            .iter()
            .find(|entry| entry.account_name == account && entry.server_id == Some(server_id))
            .map(|entry| entry.role.clone());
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
