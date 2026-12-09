//! 1:1 port of APK `HeroSkin` & `CharacterSetSkin` (TypeDefIndex 1098 & 1088).
//!
//! Manages modular part slot resolution (`116` Head, `114` Body, `93` Hair, `96` Gloves, `92` Shoes,
//! `115` Trousers, `90`/`91` Armor Upper/Trousers, `119` Hat, `120` Bag -> auto-strap `122`,
//! `125` Full Dress, `126`/`127` Swim),
//! `ItemCfg.type` routing (`119` EquipCfg, `142` EquipSkinCfg skipping `129`, `148` RoleFashionCfg,
//! `196` SwimSkinCfg), `RoleSuitSkinCfg` / `EquipSuitSkinCfg` bundles, `SkinColorCfg` channels,
//! `lookmodelhidecfg` submesh hiding rules, and gun/swim/penqi skin lookups.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use crate::actor_rig::parse_skin_hex_color;
use crate::config::{AssetManifest, GameConfigs, GlbAssetEntry, PlayerProfileSave};
use crate::store_mgr::CharacterEquipPreview;

pub const PART_ARMOR_BODY: i32 = 90;
pub const PART_ARMOR_TROUSERS: i32 = 91;
pub const PART_SHOES: i32 = 92;
pub const PART_HAIR: i32 = 93;
pub const PART_GLOVE: i32 = 96;
pub const PART_BODY: i32 = 114;
pub const PART_TROUSERS: i32 = 115;
pub const PART_HEAD: i32 = 116;
pub const PART_HAT: i32 = 119;
pub const PART_BAG: i32 = 120;
pub const PART_BAG_STRAP: i32 = 122;
pub const PART_FULL_DRESS: i32 = 125;
pub const PART_SWIM_SUIT: i32 = 126;
pub const PART_SWIM: i32 = 127;

pub const ITEM_TYPE_EQUIP: i32 = 119;
pub const ITEM_TYPE_EQUIP_SKIN: i32 = 142;
pub const ITEM_TYPE_ROLE_FASHION: i32 = 148;
pub const ITEM_TYPE_SWIM_SKIN: i32 = 196;
pub const SKIN_TYPE_IGNORE_EQUIP_SKIN: i32 = 129;

/// Normalizes a Unity AssetBundle / model path (`"characters/man_clothes_1_1.ab"`) into its
/// lowercase exported GLB stem (`"man_clothes_1_1"`).
pub fn normalize_model_stem(raw_path: &str) -> Option<String> {
    let file = raw_path.trim().replace('\\', "/");
    let last = file.rsplit('/').next()?.trim();
    let stem = last
        .trim_end_matches(".ab")
        .trim_end_matches(".glb")
        .trim_end_matches(".prefab")
        .to_ascii_lowercase();
    (!stem.is_empty()).then_some(stem)
}

/// Finds an exported character GLB matching `raw_path` in `manifest.characters`.
#[allow(dead_code)]
pub fn find_character_glb_by_model_path<'a>(
    manifest: &'a AssetManifest,
    raw_path: &str,
) -> Option<&'a GlbAssetEntry> {
    let stem = normalize_model_stem(raw_path)?;
    manifest
        .characters
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&stem))
}

/// Finds a weapon/prop/vehicle GLB in `manifest` by raw config path.
#[allow(dead_code)]
pub fn find_prop_or_vehicle_glb_asset(manifest: &AssetManifest, raw_path: &str) -> Option<String> {
    let stem = normalize_model_stem(raw_path)?;
    manifest
        .props
        .iter()
        .chain(manifest.world_props.iter())
        .chain(manifest.build_parts.iter())
        .find(|entry| entry.name.eq_ignore_ascii_case(&stem))
        .map(|entry| entry.asset_path.clone())
}

/// Mirror of APK `CharacterSetSkin` (Shader `_ChangeColor`, submesh hiding via
/// `cfg.lookmodelhidecfg.json`, and resolved modular bone/part map).
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct CharacterSetSkin {
    pub is_male: bool,
    pub hair_color_id: i32,
    pub skin_color_id: i32,
    pub part_stems: HashMap<i32, String>,
    pub hidden_submeshes: HashSet<String>,
    pub active_hide_rules: Vec<i32>,
}

impl CharacterSetSkin {
    /// Assigns a model stem to `part` and evaluates `cfg.lookmodelhidecfg.json` submesh hiding rules.
    pub fn set_skin_stem(&mut self, part: i32, raw_model_path: &str, configs: &GameConfigs) {
        let Some(stem) = normalize_model_stem(raw_model_path) else {
            return;
        };
        self.part_stems.insert(part, stem.clone());
        self.refresh_hidden_submeshes(configs);
    }

    pub fn clear_part(&mut self, part: i32, configs: &GameConfigs) {
        self.part_stems.remove(&part);
        self.refresh_hidden_submeshes(configs);
    }

    /// Evaluates `cfg.lookmodelhidecfg.json`: any rule matching a worn part stem marks target
    /// submesh/material channel patterns (`index_color` & `name`) hidden cleanly.
    pub fn refresh_hidden_submeshes(&mut self, configs: &GameConfigs) {
        self.hidden_submeshes.clear();
        self.active_hide_rules.clear();
        for rule in &configs.look_model_hide_cfgs {
            let rule_name = rule.name.trim().to_ascii_lowercase();
            if rule_name.is_empty() {
                continue;
            }
            let matched = self.part_stems.values().any(|stem| {
                stem.contains(&rule_name) || rule_name.contains(stem.as_str())
            });
            if matched {
                self.active_hide_rules.push(rule.id);
                for token in rule
                    .index_color
                    .split([',', ';', '|', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.hidden_submeshes.insert(token.to_ascii_lowercase());
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn is_submesh_hidden(&self, submesh_or_index: &str) -> bool {
        let key = submesh_or_index.trim().to_ascii_lowercase();
        self.hidden_submeshes.contains(&key)
    }

    /// Mirrors `HeroSkin.SetAllColor` / `CharacterSetSkin.SetColor` using `cfg.SkinColorCfg.json`.
    pub fn resolve_skin_color(&self, configs: &GameConfigs) -> Color {
        Self::lookup_skin_swatch(configs, self.skin_color_id)
            .unwrap_or_else(|| Color::srgb(0.95, 0.72, 0.58))
    }

    /// Mirrors `HeroSkin.SetSkin` hair tint branch (`part == 93 ? hairColor : skinColor`).
    pub fn resolve_hair_color(&self, configs: &GameConfigs) -> Color {
        Self::lookup_skin_swatch(configs, self.hair_color_id)
            .unwrap_or_else(|| Color::srgb(0.32, 0.24, 0.18))
    }

    /// Resolves `(color1, color2, color3)` for `_ChangeColor` material tinting.
    pub fn resolve_change_color_channels(
        configs: &GameConfigs,
        color_id: i32,
    ) -> Option<(Color, Color, Color)> {
        let cfg = configs.skin_colors.iter().find(|s| s.id == color_id)?;
        let c1 = parse_skin_hex_color(&cfg.color1);
        let c2 = if cfg.color2.trim().is_empty() {
            c1
        } else {
            parse_skin_hex_color(&cfg.color2)
        };
        let c3 = if cfg.color3.trim().is_empty() {
            c2
        } else {
            parse_skin_hex_color(&cfg.color3)
        };
        Some((c1, c2, c3))
    }

    fn lookup_skin_swatch(configs: &GameConfigs, color_id: i32) -> Option<Color> {
        let cfg = configs.skin_colors.iter().find(|s| s.id == color_id)?;
        let hex = if !cfg.show_color.trim().is_empty() {
            cfg.show_color.as_str()
        } else {
            cfg.color1.as_str()
        };
        Some(parse_skin_hex_color(hex))
    }
}

/// Mirror of APK `HeroSkin` managing worn slot items, fallback origin/self clothes, special faces,
/// suits (`RoleSuitSkinCfg` / `EquipSuitSkinCfg`), backpack strap (`120` -> `122`), and skins.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct HeroSkin {
    pub is_male: bool,
    pub role_suit_id: i32,
    pub hair_color: i32,
    pub skin_color: i32,
    pub now_cloths: HashMap<i32, i32>,
    pub origin_cloths: HashMap<i32, i32>,
    pub self_cloths: HashMap<i32, i32>,
    pub record_special_face: i32,
    pub hide_backpack: bool,
    pub character_set_skin: CharacterSetSkin,
}

impl HeroSkin {
    pub fn init_from_profile(profile: &PlayerProfileSave, configs: &GameConfigs) -> Self {
        let mut skin = Self {
            is_male: profile.sex_male,
            role_suit_id: -1,
            hair_color: profile.hair_color_id,
            skin_color: profile.skin_color_id,
            now_cloths: HashMap::new(),
            origin_cloths: HashMap::new(),
            self_cloths: HashMap::new(),
            record_special_face: -1,
            hide_backpack: profile.lobby_meta.hide_backpack,
            character_set_skin: CharacterSetSkin {
                is_male: profile.sex_male,
                hair_color_id: profile.hair_color_id,
                skin_color_id: profile.skin_color_id,
                ..Default::default()
            },
        };

        if let Some(role) = configs
            .establish_roles
            .iter()
            .find(|r| r.id == profile.role_preset_id && r.sex == profile.sex_male)
            .or_else(|| configs.establish_roles.iter().find(|r| r.sex == profile.sex_male))
        {
            for &id in role
                .clothes
                .iter()
                .chain(role.pants.iter())
                .chain(role.glove.iter())
                .chain(role.shoes.iter())
                .chain(role.head.iter())
            {
                if id > 0 {
                    skin.fill_to_cloth_dic(id, configs, true);
                    skin.put_on_cloth(id, configs);
                }
            }
        }
        if profile.face_item_id > 0 {
            skin.fill_to_cloth_dic(profile.face_item_id, configs, true);
            skin.put_on_cloth(profile.face_item_id, configs);
        }
        if profile.head_item_id > 0 {
            skin.fill_to_cloth_dic(profile.head_item_id, configs, true);
            skin.put_on_cloth(profile.head_item_id, configs);
        }
        skin
    }

    fn fill_to_cloth_dic(&mut self, id: i32, configs: &GameConfigs, to_origin: bool) {
        let part = Self::get_skin_type(id, configs);
        if part == 0 {
            return;
        }
        let target = if to_origin {
            &mut self.origin_cloths
        } else {
            &mut self.self_cloths
        };
        target.insert(part, id);
        if part == PART_BAG
            && configs
                .role_fashions
                .iter()
                .any(|f| f.fashion_id == id + 1 && f.put_on_part == PART_BAG_STRAP)
        {
            target.insert(PART_BAG_STRAP, id + 1);
        }
    }

    /// Mirrors `HeroSkin.GetSkinType(int id)` checking `ItemCfg.type` (or fallback config tables).
    pub fn get_skin_type(item_id: i32, configs: &GameConfigs) -> i32 {
        let item_type = configs
            .item_cfgs
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| i.item_type)
            .unwrap_or(0);
        match item_type {
            ITEM_TYPE_EQUIP => configs
                .equip_cfgs
                .iter()
                .find(|e| e.id == item_id)
                .map(|e| e.equip_type)
                .unwrap_or(0),
            ITEM_TYPE_EQUIP_SKIN => configs
                .equip_skin_cfgs
                .iter()
                .find(|e| e.skin_id == item_id)
                .map(|e| e.skin_type)
                .unwrap_or(0),
            ITEM_TYPE_ROLE_FASHION => configs
                .role_fashions
                .iter()
                .find(|f| f.fashion_id == item_id)
                .map(|f| f.put_on_part)
                .unwrap_or(0),
            ITEM_TYPE_SWIM_SKIN => configs
                .swim_skin_cfgs
                .iter()
                .find(|s| s.skin_id == item_id)
                .map(|s| s.skin_type)
                .unwrap_or(PART_SWIM),
            _ => {
                if let Some(f) = configs.role_fashions.iter().find(|f| f.fashion_id == item_id) {
                    f.put_on_part
                } else if let Some(s) = configs
                    .equip_skin_cfgs
                    .iter()
                    .find(|e| e.skin_id == item_id)
                {
                    s.skin_type
                } else if let Some(e) = configs.equip_cfgs.iter().find(|e| e.id == item_id) {
                    e.equip_type
                } else if let Some(w) = configs.swim_skin_cfgs.iter().find(|s| s.skin_id == item_id)
                {
                    if w.skin_type != 0 {
                        w.skin_type
                    } else {
                        PART_SWIM
                    }
                } else {
                    0
                }
            }
        }
    }

    /// Mirrors `HeroSkin.PutOnCloth(int itemId)`:
    /// - `1` is ignored
    /// - `119` -> `EquipCfg`
    /// - `142` -> `EquipSkinCfg` (skipping `skinType == 129`)
    /// - `148` -> `RoleFashionCfg` (and if `putOnPart == 120`, auto-equips bag strap `itemId + 1` in `122`)
    /// - `196` -> `SwimSkinCfg`
    pub fn put_on_cloth(&mut self, item_id: i32, configs: &GameConfigs) {
        if item_id <= 1 {
            return;
        }
        let item_type = configs
            .item_cfgs
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| i.item_type)
            .unwrap_or_else(|| {
                if configs.role_fashions.iter().any(|f| f.fashion_id == item_id) {
                    ITEM_TYPE_ROLE_FASHION
                } else if configs.equip_skin_cfgs.iter().any(|e| e.skin_id == item_id) {
                    ITEM_TYPE_EQUIP_SKIN
                } else if configs.swim_skin_cfgs.iter().any(|s| s.skin_id == item_id) {
                    ITEM_TYPE_SWIM_SKIN
                } else {
                    ITEM_TYPE_EQUIP
                }
            });

        match item_type {
            ITEM_TYPE_EQUIP => {
                if let Some(cfg) = configs.equip_cfgs.iter().find(|e| e.id == item_id) {
                    let part = cfg.equip_type;
                    self.now_cloths.insert(part, item_id);
                    if let Some(path) = self.pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                    {
                        self.character_set_skin.set_skin_stem(part, path, configs);
                    }
                }
            }
            ITEM_TYPE_EQUIP_SKIN => {
                if let Some(cfg) = configs
                    .equip_skin_cfgs
                    .iter()
                    .find(|e| e.skin_id == item_id)
                {
                    if cfg.skin_type == SKIN_TYPE_IGNORE_EQUIP_SKIN {
                        return;
                    }
                    let part = cfg.skin_type;
                    self.now_cloths.insert(part, item_id);
                    if let Some(path) = self.pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                    {
                        self.character_set_skin.set_skin_stem(part, path, configs);
                    }
                }
            }
            ITEM_TYPE_ROLE_FASHION => {
                if let Some(cfg) = configs
                    .role_fashions
                    .iter()
                    .find(|f| f.fashion_id == item_id)
                {
                    let part = cfg.put_on_part;
                    self.now_cloths.insert(part, item_id);
                    if cfg.need_id != 0 {
                        self.record_special_face = cfg.need_id;
                    }
                    if let Some(path) = self.pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                    {
                        self.character_set_skin.set_skin_stem(part, path, configs);
                    }
                    if part == PART_BAG {
                        self.put_on_bag(cfg.fashion_id, configs);
                    }
                }
            }
            ITEM_TYPE_SWIM_SKIN => {
                if let Some(cfg) = configs.swim_skin_cfgs.iter().find(|s| s.skin_id == item_id) {
                    let part = if cfg.skin_type != 0 {
                        cfg.skin_type
                    } else {
                        PART_SWIM
                    };
                    self.now_cloths.insert(part, item_id);
                    if let Some(path) = self.pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                    {
                        self.character_set_skin.set_skin_stem(part, path, configs);
                    }
                }
            }
            _ => {}
        }
    }

    fn put_on_bag(&mut self, bag_fashion_id: i32, configs: &GameConfigs) {
        if let Some(strap) = configs
            .role_fashions
            .iter()
            .find(|f| f.fashion_id == bag_fashion_id + 1 && f.put_on_part == PART_BAG_STRAP)
        {
            self.now_cloths.insert(PART_BAG_STRAP, strap.fashion_id);
            if let Some(path) = self.pick_sex_path(&strap.model_path, &strap.woman_model_path) {
                self.character_set_skin
                    .set_skin_stem(PART_BAG_STRAP, path, configs);
            }
        }
    }

    #[allow(dead_code)]
    pub fn put_off_cloth(
        &mut self,
        item_id: i32,
        need_auto_put_on_skin: bool,
        configs: &GameConfigs,
    ) {
        let part = Self::get_skin_type(item_id, configs);
        if part == 0 {
            return;
        }
        self.now_cloths.remove(&part);
        self.character_set_skin.clear_part(part, configs);
        if part == PART_BAG {
            self.now_cloths.remove(&PART_BAG_STRAP);
            self.character_set_skin.clear_part(PART_BAG_STRAP, configs);
        }
        if need_auto_put_on_skin
            && let Some(&fallback) = self
                .self_cloths
                .get(&part)
                .or_else(|| self.origin_cloths.get(&part))
        {
            self.put_on_cloth(fallback, configs);
        }
    }

    /// Equips all pieces of a `RoleSuitSkinCfg` bundle and updates sex/skin tone overrides.
    pub fn apply_role_suit(&mut self, suit_id: i32, configs: &GameConfigs) -> bool {
        let Some(suit) = configs
            .role_suit_skin_cfgs
            .iter()
            .find(|s| s.suit_id == suit_id)
        else {
            return false;
        };
        self.role_suit_id = suit.suit_id;
        if suit.skin_color > 0 {
            self.skin_color = suit.skin_color;
            self.character_set_skin.skin_color_id = suit.skin_color;
        }
        for &id in &suit.role_skin_ids {
            self.put_on_cloth(id, configs);
        }
        true
    }

    /// Equips all pieces of an `EquipSuitSkinCfg` bundle and optional linked `try_on_role`.
    pub fn apply_equip_suit(&mut self, suit_id: i32, configs: &GameConfigs) -> bool {
        let Some(suit) = configs
            .equip_suit_skin_cfgs
            .iter()
            .find(|s| s.suit_id == suit_id)
        else {
            return false;
        };
        if suit.try_on_role > 0 {
            self.role_suit_id = suit.try_on_role;
        }
        for &id in &suit.role_skin_ids {
            self.put_on_cloth(id, configs);
        }
        true
    }

    /// Applies any cosmetic overrides encoded in [`CharacterEquipPreview`].
    pub fn apply_preview(&mut self, preview: &CharacterEquipPreview, configs: &GameConfigs) {
        if let Some(role_suit) = preview.role_suit_id {
            let _ = self.apply_role_suit(role_suit, configs);
        }
        if let Some(equip_suit) = preview.equip_suit_id {
            let _ = self.apply_equip_suit(equip_suit, configs);
        }
        if let Some(fashion_id) = preview.fashion_item_id {
            self.put_on_cloth(fashion_id, configs);
        }
        if let Some(swim_id) = preview.swim_skin_id {
            self.put_on_cloth(swim_id, configs);
        }
    }

    /// Resolves the active GLB model stem for `part`, respecting `hide_backpack` and `need_id` rules.
    pub fn resolve_part_model_stem(&self, part: i32, configs: &GameConfigs) -> Option<String> {
        if self.hide_backpack && (part == PART_BAG || part == PART_BAG_STRAP) {
            return None;
        }
        if let Some(stem) = self.character_set_skin.part_stems.get(&part) {
            return Some(stem.clone());
        }
        let &id = self
            .now_cloths
            .get(&part)
            .or_else(|| self.origin_cloths.get(&part))?;
        if let Some(cfg) = configs.role_fashions.iter().find(|f| f.fashion_id == id) {
            return self
                .pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                .and_then(normalize_model_stem);
        }
        if let Some(cfg) = configs.equip_skin_cfgs.iter().find(|e| e.skin_id == id) {
            return self
                .pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                .and_then(normalize_model_stem);
        }
        if let Some(cfg) = configs.equip_cfgs.iter().find(|e| e.id == id) {
            return self
                .pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                .and_then(normalize_model_stem);
        }
        if let Some(cfg) = configs.swim_skin_cfgs.iter().find(|s| s.skin_id == id) {
            return self
                .pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
                .and_then(normalize_model_stem);
        }
        None
    }

    pub fn resolve_skin_color(&self, configs: &GameConfigs) -> Color {
        self.character_set_skin.resolve_skin_color(configs)
    }

    pub fn resolve_hair_color(&self, configs: &GameConfigs) -> Color {
        self.character_set_skin.resolve_hair_color(configs)
    }

    pub fn resolve_gun_skin_model_stem(
        skin_id: i32,
        tier: u8,
        configs: &GameConfigs,
    ) -> Option<String> {
        let cfg = configs.gun_skin_cfgs.iter().find(|g| g.skin_id == skin_id)?;
        let raw = match tier {
            3 if !cfg.third_model_path.trim().is_empty() => cfg.third_model_path.as_str(),
            2..=3 if !cfg.senior_model_path.trim().is_empty() => cfg.senior_model_path.as_str(),
            _ => cfg.model_path.as_str(),
        };
        normalize_model_stem(raw)
    }

    #[allow(dead_code)]
    pub fn resolve_swim_model_stem(&self, skin_id: i32, configs: &GameConfigs) -> Option<String> {
        let cfg = configs.swim_skin_cfgs.iter().find(|s| s.skin_id == skin_id)?;
        self.pick_sex_path(&cfg.model_path, &cfg.woman_model_path)
            .and_then(normalize_model_stem)
    }

    #[allow(dead_code)]
    pub fn resolve_penqi_icon(skin_id: i32, configs: &GameConfigs) -> Option<String> {
        let cfg = configs.penqi_skin_cfgs.iter().find(|p| p.skin_id == skin_id)?;
        crate::config::resolve_ui_icon_path(&cfg.icon)
    }

    fn pick_sex_path<'a>(&self, male: &'a str, female: &'a str) -> Option<&'a str> {
        if !self.is_male && !female.trim().is_empty() {
            Some(female)
        } else if !male.trim().is_empty() {
            Some(male)
        } else if !female.trim().is_empty() {
            Some(female)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_skin_initializes_from_profile_and_resolves_colors() {
        let configs = crate::config::load_small_configs_for_tests();
        let profile = PlayerProfileSave::default();
        let skin = HeroSkin::init_from_profile(&profile, &configs);

        assert!(!skin.now_cloths.is_empty());
        assert!(!skin.origin_cloths.is_empty());
        assert!(
            skin.resolve_part_model_stem(PART_BODY, &configs)
                .is_some_and(|s| s.contains("clothes"))
        );
        assert!(
            skin.resolve_part_model_stem(PART_TROUSERS, &configs)
                .is_some_and(|s| s.contains("trousers"))
        );
        assert!(
            skin.resolve_part_model_stem(PART_SHOES, &configs)
                .is_some_and(|s| s.contains("shoes"))
        );
        assert!(
            skin.resolve_part_model_stem(PART_GLOVE, &configs)
                .is_some_and(|s| s.contains("glove"))
        );
        assert!(
            skin.resolve_part_model_stem(PART_HAIR, &configs)
                .is_some_and(|s| s.contains("hair"))
        );
        assert!(
            skin.resolve_part_model_stem(PART_HEAD, &configs)
                .is_some_and(|s| s.contains("head"))
        );
        let _skin_c = skin.resolve_skin_color(&configs);
        let _hair_c = skin.resolve_hair_color(&configs);

        let female_profile = PlayerProfileSave {
            sex_male: false,
            role_preset_id: 105,
            head_item_id: 23506,
            face_item_id: 23555,
            ..Default::default()
        };
        let fskin = HeroSkin::init_from_profile(&female_profile, &configs);
        assert!(
            fskin
                .resolve_part_model_stem(PART_BODY, &configs)
                .is_some_and(|s| s.contains("clothes"))
        );
        assert!(
            fskin
                .resolve_part_model_stem(PART_TROUSERS, &configs)
                .is_some_and(|s| s.contains("trousers"))
        );
        assert!(
            fskin
                .resolve_part_model_stem(PART_SHOES, &configs)
                .is_some_and(|s| s.contains("shoes"))
        );
        assert!(
            fskin
                .resolve_part_model_stem(PART_GLOVE, &configs)
                .is_some_and(|s| s.contains("glove"))
        );
        assert!(
            fskin
                .resolve_part_model_stem(PART_HAIR, &configs)
                .is_some_and(|s| s.contains("hair"))
        );
        assert!(
            fskin
                .resolve_part_model_stem(PART_HEAD, &configs)
                .is_some_and(|s| s.contains("head"))
        );
    }

    #[test]
    fn hero_skin_applies_role_suit_equip_suit_and_bag_companion() {
        let configs = crate::config::load_small_configs_for_tests();
        let profile = PlayerProfileSave::default();
        let mut skin = HeroSkin::init_from_profile(&profile, &configs);

        if let Some(suit) = configs.role_suit_skin_cfgs.first() {
            assert!(skin.apply_role_suit(suit.suit_id, &configs));
            assert_eq!(skin.role_suit_id, suit.suit_id);
        }
        if let Some(equip_suit) = configs.equip_suit_skin_cfgs.first() {
            assert!(skin.apply_equip_suit(equip_suit.suit_id, &configs));
        }
        if let Some(bag) = configs
            .role_fashions
            .iter()
            .find(|f| f.put_on_part == PART_BAG)
        {
            skin.put_on_cloth(bag.fashion_id, &configs);
            assert_eq!(skin.now_cloths.get(&PART_BAG).copied(), Some(bag.fashion_id));
            if configs
                .role_fashions
                .iter()
                .any(|f| f.fashion_id == bag.fashion_id + 1 && f.put_on_part == PART_BAG_STRAP)
            {
                assert_eq!(
                    skin.now_cloths.get(&PART_BAG_STRAP).copied(),
                    Some(bag.fashion_id + 1)
                );
            }
        }
        if let Some(gun) = configs
            .gun_skin_cfgs
            .iter()
            .find(|g| !g.model_path.trim().is_empty())
        {
            assert!(HeroSkin::resolve_gun_skin_model_stem(gun.skin_id, 1, &configs).is_some());
        }
    }

    #[test]
    fn look_model_hide_rule_tracks_hidden_submeshes() {
        let configs = crate::config::load_small_configs_for_tests();
        if let Some(rule) = configs
            .look_model_hide_cfgs
            .iter()
            .find(|r| !r.name.trim().is_empty() && !r.index_color.trim().is_empty())
        {
            let mut cs = CharacterSetSkin::default();
            cs.set_skin_stem(PART_BODY, &rule.name, &configs);
            assert!(cs.active_hide_rules.contains(&rule.id));
            assert!(!cs.hidden_submeshes.is_empty());
        }
    }
}
