//! `StoreMgr` parity resource backing both `ShopOutBattlePanel` (Shop) and `StorePanel` (Wardrobe/Depot).

use std::collections::HashMap;

use bevy::prelude::*;

use crate::config::{
    GameConfigs, LobbyStoreItemSave, PlayerProfileSave, ShopCfgEntry, list_ui_icon_assets,
    resolve_ui_icon_path,
};

/// Registers [`StoreMgr`] resource for shop purchases and wardrobe/depot inventory.
pub struct StoreMgrPlugin;

impl Plugin for StoreMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StoreMgr>();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShopTopTab {
    Newbie = 0,
    Recommended = 1,
    #[default]
    Normal = 2,
    Limited = 3,
    Exchange = 4,
    Gacha = 5,
    Privilege = 6,
    Treasure = 7,
}

impl ShopTopTab {
    pub fn from_index(idx: u8) -> Self {
        match idx {
            0 => Self::Newbie,
            1 => Self::Recommended,
            3 => Self::Limited,
            4 => Self::Exchange,
            5 => Self::Gacha,
            6 => Self::Privilege,
            7 => Self::Treasure,
            _ => Self::Normal,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Newbie => "Newbie",
            Self::Recommended => "Featured",
            Self::Normal => "Shop",
            Self::Limited => "Limited",
            Self::Exchange => "Exchange",
            Self::Gacha => "Supply Draw",
            Self::Privilege => "Privilege",
            Self::Treasure => "Treasure",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShopSubTab {
    #[default]
    All = 0,
    Fashion = 1,
    Guns = 2,
    Armor = 3,
    Items = 4,
    BuildSkins = 5,
    Vehicles = 6,
}

impl ShopSubTab {
    pub fn from_index(idx: u8) -> Self {
        match idx {
            1 => Self::Fashion,
            2 => Self::Guns,
            3 => Self::Armor,
            4 => Self::Items,
            5 => Self::BuildSkins,
            6 => Self::Vehicles,
            _ => Self::All,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Fashion => "Fashion",
            Self::Guns => "Weapons",
            Self::Armor => "Armor",
            Self::Items => "Supplies",
            Self::BuildSkins => "Build Skins",
            Self::Vehicles => "Vehicles",
        }
    }
}

/// All 11 `StorePanel` wardrobe/depot categories (`StorePanel.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreCategory {
    Goods = 0,
    Fashion = 1,
    Guns = 2,
    Armor = 3,
    Melee = 4,
    #[default]
    Actions = 5,
    Custom = 6,
    Facilities = 7,
    BuildSkins = 8,
    Swim = 9,
    Vehicles = 10,
}

impl StoreCategory {
    #[allow(dead_code)]
    pub const ALL: [Self; 11] = [
        Self::Goods,
        Self::Fashion,
        Self::Guns,
        Self::Armor,
        Self::Melee,
        Self::Actions,
        Self::Custom,
        Self::Facilities,
        Self::BuildSkins,
        Self::Swim,
        Self::Vehicles,
    ];

    pub fn from_page(page: i32) -> Self {
        match page {
            5 | 0 => Self::Goods,
            6 | 1 => Self::Guns,
            7 | 2 if page == 7 => Self::Fashion,
            10 | 3 => Self::Armor,
            4 => Self::Melee,
            9 => Self::Actions,
            11 => Self::Custom,
            2 => Self::Facilities,
            8 => Self::BuildSkins,
            12 => Self::Swim,
            13 => Self::Melee,
            14 => Self::Vehicles,
            _ => Self::Goods,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Goods => "Items",
            Self::Fashion => "Fashion",
            Self::Guns => "Weapons",
            Self::Armor => "Armor",
            Self::Melee => "Melee",
            Self::Actions => "Emotes",
            Self::Custom => "Custom",
            Self::Facilities => "Bench/Crate",
            Self::BuildSkins => "Build Skins",
            Self::Swim => "Swim & Gear",
            Self::Vehicles => "Vehicles",
        }
    }
}

/// Character modular appearance override when previewing or equipping a `Fashion`, `Armor`, or `Swim` item.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CharacterEquipPreview {
    pub body_is_suit: Option<bool>,
    pub head_hat_variant: Option<usize>,
    pub trousers_variant: Option<usize>,
    pub shoes_variant: Option<usize>,
    pub gloves_variant: Option<usize>,
    pub cloth_tint: Option<[f32; 3]>,
    pub fashion_item_id: Option<i32>,
    pub role_suit_id: Option<i32>,
    pub equip_suit_id: Option<i32>,
    pub swim_skin_id: Option<i32>,
}

impl CharacterEquipPreview {
    pub fn merge_from(&mut self, other: &Self) {
        if other.body_is_suit.is_some() {
            self.body_is_suit = other.body_is_suit;
        }
        if other.head_hat_variant.is_some() {
            self.head_hat_variant = other.head_hat_variant;
        }
        if other.trousers_variant.is_some() {
            self.trousers_variant = other.trousers_variant;
        }
        if other.shoes_variant.is_some() {
            self.shoes_variant = other.shoes_variant;
        }
        if other.gloves_variant.is_some() {
            self.gloves_variant = other.gloves_variant;
        }
        if other.cloth_tint.is_some() {
            self.cloth_tint = other.cloth_tint;
        }
        if other.fashion_item_id.is_some() {
            self.fashion_item_id = other.fashion_item_id;
        }
        if other.role_suit_id.is_some() {
            self.role_suit_id = other.role_suit_id;
        }
        if other.equip_suit_id.is_some() {
            self.equip_suit_id = other.equip_suit_id;
        }
        if other.swim_skin_id.is_some() {
            self.swim_skin_id = other.swim_skin_id;
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ResolvedShopOffer {
    pub shop_id: i32,
    pub item_id: i32,
    pub name: String,
    pub desc: String,
    pub icon_path: Option<String>,
    pub full_price: i32,
    pub final_price: i32,
    pub discount: i32,
    pub money_type: i32,
    pub buy_limit: i32,
    pub bought_count: i32,
    pub owned: bool,
    pub sub_tab: ShopSubTab,
    pub model_glb: Option<String>,
    pub char_preview: Option<CharacterEquipPreview>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ResolvedStoreItem {
    pub instance_id: i32,
    pub item_id: i32,
    pub name: String,
    pub desc: String,
    pub icon_path: Option<String>,
    pub count: u32,
    pub quality: i32,
    pub category: StoreCategory,
    pub sub_tab: i32,
    pub equipped: bool,
    pub sell_gold: u64,
    pub dismantle_coupons: u64,
    pub prop_idx: Option<usize>,
    pub action_id: Option<i32>,
    pub model_glb: Option<String>,
    pub char_preview: Option<CharacterEquipPreview>,
    pub is_spray_board: bool,
}

/// Active shop & wardrobe state (`StoreMgr.cs`).
#[allow(dead_code)]
#[derive(Resource, Debug, Clone)]
pub struct StoreMgr {
    pub shop_top_tab: ShopTopTab,
    pub shop_sub_tab: ShopSubTab,
    pub selected_shop_id: Option<i32>,
    pub shop_qty: u32,
    pub store_category: StoreCategory,
    pub store_sub_tab: i32,
    pub store_top_scroll_right: bool,
    pub show_fashion_in_lobby: bool,
    pub show_armor_in_lobby: bool,
    pub show_gun_in_hand: bool,
    pub selected_instance_id: Option<i32>,
    pub bought_counts: HashMap<i32, i32>,
    pub equipped_by_cat: HashMap<u8, i32>,
    pub claimed_recharge_packs: Vec<u32>,
}

impl Default for StoreMgr {
    fn default() -> Self {
        Self {
            shop_top_tab: ShopTopTab::Normal,
            shop_sub_tab: ShopSubTab::All,
            selected_shop_id: None,
            shop_qty: 1,
            store_category: StoreCategory::Goods,
            store_sub_tab: 0,
            store_top_scroll_right: false,
            show_fashion_in_lobby: true,
            show_armor_in_lobby: true,
            show_gun_in_hand: false,
            selected_instance_id: None,
            bought_counts: HashMap::new(),
            equipped_by_cat: HashMap::from([(StoreCategory::Fashion as u8, -100)]),
            claimed_recharge_packs: Vec::new(),
        }
    }
}

impl StoreMgr {
    pub fn discounted_unit_price(entry: &ShopCfgEntry) -> i32 {
        let base = entry.price.max(1);
        let pct = entry.discount.clamp(10, 100);
        ((base * pct) + 99) / 100
    }

    pub fn money_label(money_type: i32) -> &'static str {
        match money_type {
            3 => "Coupons",
            2 => "Diamonds",
            _ => "Gold",
        }
    }

    fn classify_shop_sub_tab(entry: &ShopCfgEntry, configs: &GameConfigs) -> ShopSubTab {
        let low_icon = entry.icon.to_ascii_lowercase();
        if low_icon.contains("gunpf") || low_icon.starts_with("gun/") || entry.item_small_type == 11
        {
            return ShopSubTab::Guns;
        }
        if low_icon.contains("clothingpf") || entry.item_small_type == 10 {
            return ShopSubTab::Fashion;
        }
        if low_icon.contains("equippf") || entry.item_small_type == 12 {
            return ShopSubTab::Armor;
        }
        if low_icon.contains("buildpartpf") || entry.item_small_type == 14 {
            return ShopSubTab::BuildSkins;
        }
        if low_icon.contains("zaiju") || entry.item_small_type == 15 {
            return ShopSubTab::Vehicles;
        }
        if let Some(item) = configs.item_cfgs.iter().find(|i| i.id == entry.shop_to_item_id) {
            return match item.item_type {
                4 => ShopSubTab::Fashion,
                1 | 2 => ShopSubTab::Guns,
                3 => ShopSubTab::Armor,
                6 => ShopSubTab::BuildSkins,
                9 => ShopSubTab::Vehicles,
                _ => ShopSubTab::Items,
            };
        }
        ShopSubTab::Items
    }

    /// `true` for player-drivable `cfg.VehicleCfg` rows (not boss NPC vehicles / deprecated / trial duplicates).
    pub fn is_player_vehicle(v: &crate::config::VehicleCfgEntry, configs: &GameConfigs) -> bool {
        let stem = v.ab_path.rsplit('/').next().unwrap_or("");
        if v.ab_path.trim().is_empty()
            || stem.starts_with("npc_")
            || !matches!(v.vehicle_type, 0..=4 | 7)
        {
            return false;
        }
        let item_name = configs
            .item_cfgs
            .iter()
            .find(|it| it.id == v.id)
            .map(|it| it.name.as_str())
            .unwrap_or("");
        const EXCLUDE: &[&str] = &["废弃", "体验版", "怪物", "新车"];
        !EXCLUDE
            .iter()
            .any(|tag| v.name.contains(tag) || item_name.contains(tag))
    }

    fn vehicle_sort_group(vehicle_type: i32) -> i32 {
        match vehicle_type {
            4 | 7 => 0, // tanks & rocket carriers
            2 => 1,
            0 => 2,
            3 => 3,
            _ => 4,
        }
    }

    pub fn vehicle_type_label(vehicle_type: i32) -> &'static str {
        match vehicle_type {
            0 => "Car",
            1 => "Boat",
            2 => "Helicopter",
            3 => "Motorcycle",
            4 => "Tank",
            7 => "Rocket Carrier",
            _ => "Vehicle",
        }
    }

    /// Resolves a `GunSkinCfg` skin ID to an installed `models/<stem>.glb`, falling back to
    /// its base `weapon_id` item model or stripped `<prefix>.glb` if the variant bundle is absent.
    pub fn resolve_existing_gun_skin_glb(
        skin_id: i32,
        tier: u8,
        configs: &GameConfigs,
    ) -> Option<String> {
        let assets_root = crate::config::resolve_assets_root();
        let stem = crate::hero_skin::HeroSkin::resolve_gun_skin_model_stem(skin_id, tier, configs)?;
        let exact = format!("models/{stem}.glb");
        if assets_root.join(&exact).exists() {
            return Some(exact);
        }
        if let Some(skin) = configs.gun_skin_cfgs.iter().find(|g| g.skin_id == skin_id)
            && skin.weapon_id > 0
            && let Some(gun_item) = configs.item_cfgs.iter().find(|it| it.id == skin.weapon_id)
            && let Some(gun_stem) = crate::hero_skin::normalize_model_stem(&gun_item.model_path)
        {
            let by_gun = format!("models/{gun_stem}.glb");
            if assets_root.join(&by_gun).exists() {
                return Some(by_gun);
            }
        }
        if let Some((prefix, tail)) = stem.rsplit_once('_')
            && !tail.is_empty()
            && tail.chars().all(|c| c.is_ascii_digit())
        {
            let base = format!("models/{prefix}.glb");
            if assets_root.join(&base).exists() {
                return Some(base);
            }
        }
        None
    }

    /// Exact `models/<stem>.glb` when exported, otherwise the closest official CDN chassis of the same class.
    /// Player vehicles never preview static map props (`project_tanke_01`) or world NPC bosses (`npc_boss_1`, `npc_wuzhuangzhishengji_1`).
    pub fn vehicle_preview_glb(v: &crate::config::VehicleCfgEntry) -> String {
        let stem = v
            .ab_path
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".ab")
            .to_ascii_lowercase();
        let assets_root = crate::config::resolve_assets_root();
        let exact = format!("models/{stem}.glb");
        if !stem.is_empty() && assets_root.join(&exact).is_file() {
            return exact;
        }
        let haiwai = format!("models/{stem}_haiwai.glb");
        if !stem.is_empty() && assets_root.join(&haiwai).is_file() {
            return haiwai;
        }
        match v.vehicle_type {
            4 => match v.id {
                86009 | 86014 => "models/car_kuanglongtk_01.glb",
                86017 => "models/car_baihutank_01.glb",
                86022 => "models/car_longaojiuzhoutanke_01.glb",
                86025 => "models/car_jixieguofengtk.glb",
                86029 => "models/car_shuangshengsonggetanke_01.glb",
                86031 => "models/car_jixiegongditanke_01.glb",
                _ => "models/car_legaotk_01.glb",
            },
            7 => "models/car_lianfahuojianche_01.glb",
            1 => {
                if v.id == 86100
                    || v.name.contains("船")
                        && !v.name.contains("快艇")
                        && !v.name.contains("摩托艇")
                {
                    "models/ship.glb"
                } else {
                    "models/ship_kuaiting_01.glb"
                }
            }
            2 => {
                if v.name.contains("武装") {
                    "models/plane_wuzhuangzsj_01.glb"
                } else {
                    "models/plane_xiaoniaozsj_01.glb"
                }
            }
            3 | 6 => "models/moto_saiche.glb",
            _ => {
                if v.id == 86047 {
                    "models/car_huracanpaoche_02.glb"
                } else if v.id == 86045 || v.id == 86049 || stem.contains("huracan") {
                    "models/car_huracanpaoche_01_haiwai.glb"
                } else if v.name.contains("SUV") {
                    "models/car_dianjingkuanghuansuv_01.glb"
                } else if v.id == 86001
                    || v.id == 86015
                    || v.name.contains("卡车")
                    || v.name.contains("装甲")
                {
                    "models/hanma.glb"
                } else if v.name.contains("跑车") || v.name.contains("超跑") {
                    "models/car_xingkongpaoche_1.glb"
                } else {
                    "models/car_jiaoche_1.glb"
                }
            }
        }
        .to_owned()
    }

    /// Resolves any item or shop entry icon into a concrete `assets/ui/...` PNG path.
    pub fn resolve_item_icon(
        item_id: i32,
        explicit_icon: &str,
        sub_hint: Option<ShopSubTab>,
        configs: &GameConfigs,
    ) -> Option<String> {
        if let Some(p) = resolve_ui_icon_path(explicit_icon) {
            return Some(p);
        }
        if let Some(p) = configs
            .changed_item_icon(item_id)
            .and_then(resolve_ui_icon_path)
        {
            return Some(p);
        }
        if let Some(item) = configs.item_cfgs.iter().find(|i| i.id == item_id)
            && let Some(p) = resolve_ui_icon_path(&item.icon)
        {
            return Some(p);
        }
        if let Some(skin) = configs
            .build_skin_cfgs
            .iter()
            .find(|b| b.skin_id == item_id || b.build_id == item_id)
            && let Some(p) = resolve_ui_icon_path(&skin.icon)
        {
            return Some(p);
        }
        if let Some(act) = configs.action_cfgs.iter().find(|a| a.id == item_id)
            && let Some(p) = resolve_ui_icon_path(&act.icon)
        {
            return Some(p);
        }
        if let Some(fashion) = configs.role_fashions.iter().find(|f| f.fashion_id == item_id)
            && let Some(p) = resolve_ui_icon_path(&fashion.prop_icon)
        {
            return Some(p);
        }
        let dir = match sub_hint {
            Some(ShopSubTab::Fashion) => "clothingpf",
            Some(ShopSubTab::Guns) => "gunpf",
            Some(ShopSubTab::Armor) => "equippf1",
            Some(ShopSubTab::BuildSkins) => "buildpartpf",
            Some(ShopSubTab::Vehicles) => "zaiju",
            _ => "shop",
        };
        let list = list_ui_icon_assets(dir);
        if list.is_empty() {
            list_ui_icon_assets("shop")
                .into_iter()
                .next()
                .map(|(_, p)| p)
        } else {
            let idx = (item_id.unsigned_abs() as usize) % list.len();
            Some(list[idx].1.clone())
        }
    }

    fn resolve_vehicle_fallback_icon(vehicle_type: i32, seed: i32) -> Option<String> {
        let list = list_ui_icon_assets("zaiju");
        let filtered: Vec<_> = list
            .iter()
            .filter(|(k, _)| match vehicle_type {
                2 => k.contains("feiji") || k.contains("zhishengji") || k.contains("zsj") || k.contains("plane"),
                4 | 7 => k.contains("tanke") || k.contains("tank"),
                1 => k.contains("chuan") || k.contains("boat") || k.contains("ting"),
                3 => k.contains("motuo") || k.contains("bike"),
                _ => k.contains("car") || k.contains("qiche") || k.contains("paoche"),
            })
            .collect();
        let pool = if filtered.is_empty() {
            list.iter().collect::<Vec<_>>()
        } else {
            filtered
        };
        if pool.is_empty() {
            Self::resolve_category_icon(StoreCategory::Vehicles, seed, "")
        } else {
            let idx = (seed.unsigned_abs() as usize) % pool.len();
            Some(pool[idx].1.clone())
        }
    }

    pub fn resolve_category_icon(cat: StoreCategory, seed: i32, explicit: &str) -> Option<String> {
        if let Some(p) = resolve_ui_icon_path(explicit) {
            return Some(p);
        }
        let dir = match cat {
            StoreCategory::Fashion => "clothingpf",
            StoreCategory::Guns => "gunpf",
            StoreCategory::Armor => "equippf1",
            StoreCategory::Melee => "gun",
            StoreCategory::Actions => "dongzuo",
            StoreCategory::Custom => "head",
            StoreCategory::Facilities | StoreCategory::BuildSkins => "buildpartpf",
            StoreCategory::Swim => "suipian",
            StoreCategory::Vehicles => "zaiju",
            StoreCategory::Goods => "shop",
        };
        let list = list_ui_icon_assets(dir);
        if !list.is_empty() {
            let idx = (seed.unsigned_abs() as usize) % list.len();
            return Some(list[idx].1.clone());
        }
        list_ui_icon_assets("shop")
            .into_iter()
            .next()
            .map(|(_, p)| p)
    }

    pub fn resolve_item_name_desc(
        item_id: i32,
        shop_id: i32,
        configs: &GameConfigs,
    ) -> (String, String) {
        if let Some(item) = configs.item_cfgs.iter().find(|i| i.id == item_id)
            && !item.name.trim().is_empty()
        {
            let desc = if item.desc.trim().is_empty() {
                format!("Official Survival Item #{item_id}")
            } else {
                item.desc.clone()
            };
            return (item.name.clone(), desc);
        }
        if let Some(act) = configs.action_cfgs.iter().find(|a| a.id == item_id) {
            return (
                format!("Emote #{}", act.id),
                format!("Lobby & Arena character gesture ({:.1}s).", act.time.max(2.0)),
            );
        }
        (
            format!("Supply Pack #{shop_id}"),
            format!("Official store catalog item #{item_id}."),
        )
    }

    pub fn shop_offers(
        &self,
        configs: &GameConfigs,
        profile: &PlayerProfileSave,
    ) -> Vec<ResolvedShopOffer> {
        let curated_newbie: Vec<i32> = configs
            .newbee_shop_cfgs
            .iter()
            .flat_map(|n| n.goods_ids.iter().copied())
            .collect();
        let curated_special: Vec<i32> = configs
            .special_shop_cfgs
            .iter()
            .flat_map(|n| n.goods_ids.iter().copied())
            .collect();

        let owned_ids: Vec<i32> = profile
            .lobby_store_items
            .iter()
            .filter(|i| i.count > 0)
            .map(|i| i.item_id)
            .collect();

        let mut candidates: Vec<&ShopCfgEntry> = Vec::new();
        for s in &configs.shop_cfgs {
            if s.price <= 0 || !Self::is_lobby_offer(s, configs) {
                continue;
            }
            let top_ok = match self.shop_top_tab {
                ShopTopTab::Newbie => {
                    curated_newbie.contains(&s.shop_id) || curated_newbie.contains(&s.shop_to_item_id)
                }
                ShopTopTab::Recommended => s.recommend_gift_bag > 0 || s.discount < 100,
                ShopTopTab::Normal => s.is_show_in_normal || s.is_gs_shop,
                ShopTopTab::Limited => s.is_xian_shi_chu_shou || s.is_discount_xian_shi || s.discount < 100,
                ShopTopTab::Exchange => s.cost_item_id > 0 || s.money_type == 3,
                ShopTopTab::Gacha => s.money_type == 2 || s.discount < 90,
                ShopTopTab::Privilege => s.money_type == 3 && s.price >= 300,
                ShopTopTab::Treasure => s.is_show_model || s.recommend_gift_bag > 0,
            };
            if top_ok {
                candidates.push(s);
            }
        }
        if candidates.is_empty() {
            candidates = configs.shop_cfgs.iter().filter(|s| s.price > 0 && Self::is_lobby_offer(s, configs)).take(36).collect();
        }
        candidates.sort_by_key(|s| (s.sort_arg, s.shop_id));

        let mut offers = Vec::new();
        for s in candidates {
            let sub_tab = Self::classify_shop_sub_tab(s, configs);
            if self.shop_sub_tab != ShopSubTab::All && sub_tab != self.shop_sub_tab {
                continue;
            }
            let icon_path = Self::resolve_item_icon(s.shop_to_item_id, &s.icon, Some(sub_tab), configs);
            let (name, desc) = Self::resolve_item_name_desc(s.shop_to_item_id, s.shop_id, configs);
            let final_price = Self::discounted_unit_price(s);
            let bought_count = self.bought_counts.get(&s.shop_id).copied().unwrap_or(0);
            let (model_glb, char_preview) =
                Self::shop_offer_3d_preview(sub_tab, offers.len(), s.shop_to_item_id, configs);
            offers.push(ResolvedShopOffer {
                shop_id: s.shop_id,
                item_id: s.shop_to_item_id,
                name,
                desc,
                icon_path,
                full_price: s.price.max(1),
                final_price,
                discount: s.discount.clamp(10, 100),
                money_type: if s.money_type == 0 { 1 } else { s.money_type },
                buy_limit: if s.buy_num_limit <= 0 { 99 } else { s.buy_num_limit },
                bought_count,
                owned: owned_ids.contains(&s.shop_to_item_id),
                sub_tab,
                model_glb,
                char_preview,
            });
            if offers.len() >= 36 {
                break;
            }
        }
        if offers.is_empty() && !configs.shop_cfgs.is_empty() {
            // Fallback so switching top+sub tabs never shows an unexplained blank grid
            for (idx, s) in configs.shop_cfgs.iter().filter(|s| s.price > 0 && Self::is_lobby_offer(s, configs)).take(12).enumerate() {
                let sub_tab = Self::classify_shop_sub_tab(s, configs);
                let (name, desc) =
                    Self::resolve_item_name_desc(s.shop_to_item_id, s.shop_id, configs);
                let (model_glb, char_preview) =
                    Self::shop_offer_3d_preview(sub_tab, idx, s.shop_to_item_id, configs);
                offers.push(ResolvedShopOffer {
                    shop_id: s.shop_id,
                    item_id: s.shop_to_item_id,
                    name,
                    desc,
                    icon_path: Self::resolve_item_icon(
                        s.shop_to_item_id,
                        &s.icon,
                        Some(sub_tab),
                        configs,
                    ),
                    full_price: s.price.max(1),
                    final_price: Self::discounted_unit_price(s),
                    discount: s.discount.clamp(10, 100),
                    money_type: if s.money_type == 0 { 1 } else { s.money_type },
                    buy_limit: 99,
                    bought_count: self.bought_counts.get(&s.shop_id).copied().unwrap_or(0),
                    owned: owned_ids.contains(&s.shop_to_item_id),
                    sub_tab,
                    model_glb,
                    char_preview,
                });
            }
        }
        let _ = curated_special;
        offers
    }

    fn shop_offer_3d_preview(
        sub_tab: ShopSubTab,
        idx: usize,
        seed: i32,
        configs: &GameConfigs,
    ) -> (Option<String>, Option<CharacterEquipPreview>) {
        if let Some(veh) = configs.vehicle_cfgs.iter().find(|v| v.id == seed)
            && Self::is_player_vehicle(veh, configs)
        {
            return (Some(Self::vehicle_preview_glb(veh)), None);
        }
        const VEHICLE_GLBS: &[&str] = &[
            "models/car_huracanpaoche_01_haiwai.glb",
            "models/car_huracanpaoche_02.glb",
            "models/hanma.glb",
            "models/car_jiaoche_1.glb",
            "models/car_lianfahuojianche_01.glb",
            "models/car_kuanglongtk_01.glb",
            "models/car_legaotk_01.glb",
            "models/plane_wuzhuangzsj_01.glb",
            "models/ship_kuaiting_01.glb",
            "models/ship.glb",
        ];
        const GUN_GLBS: &[&str] = &[
            "models/wq_m4_1.glb",
            "models/wq_bq_1.glb",
            "models/wq_qbu97_1.glb",
            "models/wq_mg4_1.glb",
            "models/wq_cfq_1.glb",
            "models/wq_sdq_2.glb",
            "models/wq_rpg.glb",
        ];
        const BUILD_GLBS: &[&str] = &[
            "models/diji_lv1.glb",
            "models/qiangbi_lv1.glb",
            "models/danshanmen_lv1.glb",
            "models/jiqiangpaotai_10001.glb",
            "models/gongjugui01.glb",
            "models/gongzuotai_lv1.glb",
            "models/xiaoronglu_1.glb",
        ];
        const TINTS: &[[f32; 3]] = &[
            [0.82, 0.28, 0.24],
            [0.32, 0.56, 0.78],
            [0.36, 0.62, 0.38],
            [0.84, 0.68, 0.24],
            [0.58, 0.36, 0.74],
            [0.30, 0.34, 0.40],
        ];
        let k = idx + (seed.unsigned_abs() as usize);
        match sub_tab {
            ShopSubTab::Vehicles => (
                Some(VEHICLE_GLBS[idx % VEHICLE_GLBS.len()].to_owned()),
                None,
            ),
            ShopSubTab::Guns => (Some(GUN_GLBS[idx % GUN_GLBS.len()].to_owned()), None),
            ShopSubTab::BuildSkins => (Some(BUILD_GLBS[idx % BUILD_GLBS.len()].to_owned()), None),
            ShopSubTab::Fashion | ShopSubTab::Armor => (
                None,
                Some(CharacterEquipPreview {
                    body_is_suit: Some(idx.is_multiple_of(2)),
                    head_hat_variant: Some(idx % 4),
                    trousers_variant: Some(idx % 2),
                    shoes_variant: Some(idx % 2),
                    gloves_variant: Some(idx % 2),
                    cloth_tint: Some(TINTS[k % TINTS.len()]),
                    ..default()
                }),
            ),
            _ => (None, None),
        }
    }

    pub fn store_items_for_category_filtered(
        &self,
        cat: StoreCategory,
        sub_tab: i32,
        configs: &GameConfigs,
        profile: &PlayerProfileSave,
    ) -> Vec<ResolvedStoreItem> {
        let all = self.store_items_for_category(cat, configs, profile);
        if sub_tab <= 0 {
            return all;
        }
        let filtered: Vec<_> = all
            .iter()
            .filter(|it| it.sub_tab == sub_tab || it.sub_tab == 0)
            .cloned()
            .collect();
        if filtered.is_empty() {
            all
        } else {
            filtered
        }
    }

    pub fn store_items_for_category(
        &self,
        cat: StoreCategory,
        configs: &GameConfigs,
        profile: &PlayerProfileSave,
    ) -> Vec<ResolvedStoreItem> {
        let mut out = Vec::new();
        let equipped_in_cat = self.equipped_by_cat.get(&(cat as u8)).copied();

        // 1. Owned purchased/rewarded inventory items mapped to their matching category
        for owned in &profile.lobby_store_items {
            if owned.count <= 0 || !Self::is_depot_item(owned.item_id, configs) {
                continue;
            }
            let item_cat = self.classify_owned_item_category(owned.item_id, configs);
            if item_cat != cat && cat != StoreCategory::Goods {
                continue;
            }
            let (name, desc) = Self::resolve_item_name_desc(owned.item_id, owned.instance_id, configs);
            let icon_path = Self::resolve_item_icon(owned.item_id, "", None, configs)
                .or_else(|| crate::hero_skin::HeroSkin::resolve_penqi_icon(owned.item_id, configs))
                .or_else(|| Self::resolve_category_icon(cat, owned.item_id, ""));
            let owned_char_preview = if configs
                .role_suit_skin_cfgs
                .iter()
                .any(|s| s.suit_id == owned.item_id)
            {
                Some(CharacterEquipPreview {
                    role_suit_id: Some(owned.item_id),
                    ..default()
                })
            } else if configs
                .equip_suit_skin_cfgs
                .iter()
                .any(|s| s.suit_id == owned.item_id)
            {
                Some(CharacterEquipPreview {
                    equip_suit_id: Some(owned.item_id),
                    ..default()
                })
            } else if configs
                .role_fashions
                .iter()
                .any(|f| f.fashion_id == owned.item_id)
            {
                Some(CharacterEquipPreview {
                    fashion_item_id: Some(owned.item_id),
                    ..default()
                })
            } else if configs
                .swim_skin_cfgs
                .iter()
                .any(|s| s.skin_id == owned.item_id)
            {
                Some(CharacterEquipPreview {
                    swim_skin_id: Some(owned.item_id),
                    ..default()
                })
            } else {
                None
            };
            let owned_gun_glb = Self::resolve_existing_gun_skin_glb(owned.item_id, 1, configs);
            out.push(ResolvedStoreItem {
                instance_id: owned.instance_id,
                item_id: owned.item_id,
                name,
                desc,
                icon_path,
                count: owned.count.max(0) as u32,
                quality: 3,
                category: cat,
                sub_tab: 0,
                equipped: profile.lobby_equipped_instance_id == Some(owned.instance_id)
                    || equipped_in_cat == Some(owned.instance_id),
                sell_gold: 120,
                dismantle_coupons: 8,
                prop_idx: None,
                action_id: None,
                model_glb: owned_gun_glb,
                char_preview: owned_char_preview,
                is_spray_board: configs
                    .penqi_skin_cfgs
                    .iter()
                    .any(|p| p.skin_id == owned.item_id),
            });
        }

        const OUTFIT_TINTS: &[[f32; 3]] = &[
            [0.88, 0.86, 0.92],
            [0.26, 0.34, 0.48],
            [0.78, 0.26, 0.24],
            [0.34, 0.48, 0.34],
            [0.82, 0.66, 0.28],
            [0.48, 0.30, 0.62],
            [0.24, 0.56, 0.64],
            [0.72, 0.44, 0.26],
        ];

        // 2. Config-driven & 3D-backed category catalog entries so all 11 StorePanel tabs are 1:1
        match cat {
            StoreCategory::Actions => {
                for (i, act) in configs.action_cfgs.iter().take(12).enumerate() {
                    let inst = -500 - i as i32;
                    let icon = Self::resolve_category_icon(cat, act.id, &act.icon);
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: act.id,
                        name: format!("Emote #{}", (i + 1)),
                        desc: format!("Character pose / dance animation ({:.1}s).", act.time.max(2.0)),
                        icon_path: icon,
                        count: 1,
                        quality: 4,
                        category: cat,
                        sub_tab: 0,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 0,
                        dismantle_coupons: 0,
                        prop_idx: None,
                        action_id: Some(act.id),
                        model_glb: None,
                        char_preview: None,
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Fashion => {
                let fashion_specs: &[(&str, &str, i32, CharacterEquipPreview)] = &[
                    (
                        "Wasteland Jumpsuit",
                        "Full-body survival jumpsuit with reinforced knee pads.",
                        0,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            head_hat_variant: None,
                            trousers_variant: Some(0),
                            shoes_variant: Some(0),
                            gloves_variant: Some(0),
                            cloth_tint: Some([0.88, 0.86, 0.90]),
                            ..default()
                        },
                    ),
                    (
                        "Crimson Raider Suit",
                        "Blood-red assault jumpsuit worn by harbor vanguard raiders.",
                        7,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            head_hat_variant: Some(0),
                            trousers_variant: Some(1),
                            shoes_variant: Some(1),
                            gloves_variant: Some(1),
                            cloth_tint: Some([0.82, 0.24, 0.22]),
                            ..default()
                        },
                    ),
                    (
                        "Cobalt Recon Set",
                        "Deep-blue tactical coverall with night-ops webbing.",
                        0,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            head_hat_variant: Some(1),
                            trousers_variant: Some(1),
                            shoes_variant: Some(1),
                            gloves_variant: Some(1),
                            cloth_tint: Some([0.26, 0.46, 0.78]),
                            ..default()
                        },
                    ),
                    (
                        "Ranger Tactical Cap",
                        "Field recon cap with integrated comms headset.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(0),
                            cloth_tint: Some([0.42, 0.52, 0.38]),
                            ..default()
                        },
                    ),
                    (
                        "Outrider Hood & Mask",
                        "Sandstorm headgear with ballistic visor.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(1),
                            cloth_tint: Some([0.76, 0.62, 0.36]),
                            ..default()
                        },
                    ),
                    (
                        "Expedition Safari Hat",
                        "Wide-brim sun hat for desert island patrols.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(2),
                            cloth_tint: Some([0.68, 0.56, 0.40]),
                            ..default()
                        },
                    ),
                    (
                        "Survivor Sleeveless Top",
                        "Lightweight breathable vest for warm coastal climates.",
                        2,
                        CharacterEquipPreview {
                            body_is_suit: Some(false),
                            cloth_tint: Some([0.85, 0.78, 0.88]),
                            ..default()
                        },
                    ),
                    (
                        "Emerald Scavenger Jacket",
                        "Forest-green utility vest with ammo pouches.",
                        2,
                        CharacterEquipPreview {
                            body_is_suit: Some(false),
                            cloth_tint: Some([0.30, 0.60, 0.40]),
                            ..default()
                        },
                    ),
                    (
                        "Reinforced Cargo Trousers",
                        "Heavy canvas combat trousers with knee guards.",
                        3,
                        CharacterEquipPreview {
                            body_is_suit: Some(false),
                            trousers_variant: Some(1),
                            cloth_tint: Some([0.38, 0.44, 0.36]),
                            ..default()
                        },
                    ),
                    (
                        "Urban Camo Pants",
                        "Ripstop urban camouflage trousers.",
                        3,
                        CharacterEquipPreview {
                            body_is_suit: Some(false),
                            trousers_variant: Some(0),
                            cloth_tint: Some([0.46, 0.50, 0.58]),
                            ..default()
                        },
                    ),
                    (
                        "Assault Grip Gloves",
                        "Padded knuckle gloves for recoil control.",
                        4,
                        CharacterEquipPreview {
                            gloves_variant: Some(1),
                            cloth_tint: Some([0.28, 0.30, 0.34]),
                            ..default()
                        },
                    ),
                    (
                        "High-Top Runner Shoes",
                        "Agile rubber-soled sneakers for quiet sprinting.",
                        5,
                        CharacterEquipPreview {
                            shoes_variant: Some(0),
                            cloth_tint: Some([0.84, 0.32, 0.28]),
                            ..default()
                        },
                    ),
                ];
                for (i, (title, desc, sub, preview)) in fashion_specs.iter().enumerate() {
                    let inst = -100 - i as i32;
                    let fashion_cfg = configs
                        .role_fashions
                        .iter()
                        .filter(|f| !f.hide_in_panel && !f.prop_icon.is_empty())
                        .nth(i)
                        .or_else(|| configs.role_fashions.get(i));
                    let fid = fashion_cfg
                        .map(|f| f.fashion_id)
                        .unwrap_or(140_000 + i as i32);
                    let explicit_icon = fashion_cfg.map(|f| f.prop_icon.as_str()).unwrap_or("");
                    let mut resolved_preview = *preview;
                    if fashion_cfg.is_some() {
                        resolved_preview.fashion_item_id = Some(fid);
                    }
                    if let Some(suit) = configs
                        .role_suit_skin_cfgs
                        .iter()
                        .filter(|s| !s.hide_in_panel)
                        .nth(i)
                    {
                        resolved_preview.role_suit_id = Some(suit.suit_id);
                    }
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: fid,
                        name: (*title).to_owned(),
                        desc: (*desc).to_owned(),
                        icon_path: Self::resolve_category_icon(cat, fid + i as i32, explicit_icon),
                        count: 1,
                        quality: 4,
                        category: cat,
                        sub_tab: *sub,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 180,
                        dismantle_coupons: 15,
                        prop_idx: None,
                        action_id: None,
                        model_glb: None,
                        char_preview: Some(resolved_preview),
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Guns | StoreCategory::Melee => {
                let is_melee = cat == StoreCategory::Melee;
                let gun_specs: &[(&str, &str, &str, &str, usize)] = &[
                    (
                        "M4A1 Tactical Rifle",
                        "5.56mm modular carbine with high stability and full-auto fire.",
                        "models/wq_m4_1.glb",
                        "ui/wq_m4_1.png",
                        0,
                    ),
                    (
                        "AKM Assault Rifle",
                        "Hard-hitting 7.62mm automatic rifle built for island warfare.",
                        "models/wq_bq_1.glb",
                        "ui/wq_munu.png",
                        1,
                    ),
                    (
                        "QBU-97 Sniper Rifle",
                        "Long-range marksman rifle with precision optics mount.",
                        "models/wq_qbu97_1.glb",
                        "ui/affine_2026_11_17/wq_zjq_2_40001.png",
                        2,
                    ),
                    (
                        "MG4 Heavy Machine Gun",
                        "Belt-fed squad support weapon for base suppression.",
                        "models/wq_mg4_1.glb",
                        "ui/wq_lewis_10001.png",
                        3,
                    ),
                    (
                        "UZI Submachine Gun",
                        "Compact close-quarters SMG with blistering fire rate.",
                        "models/wq_cfq_1.glb",
                        "ui/wq_uts_10001.png",
                        4,
                    ),
                    (
                        "M870 Combat Shotgun",
                        "12-gauge pump-action shotgun devastating in corridor breaches.",
                        "models/wq_sdq_2.glb",
                        "ui/wq_sdq_1_30003.png",
                        5,
                    ),
                    (
                        "RPG-7 Rocket Launcher",
                        "Anti-armor launcher capable of breaching fortress walls & tanks.",
                        "models/wq_rpg.glb",
                        "ui/wq_xhq_1.png",
                        6,
                    ),
                    (
                        "Timed C4 Demolition",
                        "High-yield plastic explosive for raiding steel doors.",
                        "models/wq_c4.glb",
                        "ui/icons/gun/wq_dszhayao.png",
                        7,
                    ),
                ];
                let melee_specs: &[(&str, &str, &str, &str, usize)] = &[
                    (
                        "Crimson Combat Dagger",
                        "Tempered steel survival blade for fast silent strikes.",
                        "models/wq_bishou_1_10001.glb",
                        "ui/icons/gun/wq_bishou.png",
                        8,
                    ),
                    (
                        "Survivor Stone Hatchet",
                        "Hand-lashed stone axe for timber and ore harvesting.",
                        "models/wq_shifu.glb",
                        "ui/icons/gun/wq_shifu.png",
                        9,
                    ),
                    (
                        "Builder Upgrade Hammer",
                        "Construction mallet used to upgrade and repair base structures.",
                        "models/wq_jianzaochui.glb",
                        "ui/icons/gun/wq_mucai.png",
                        10,
                    ),
                ];
                let list = if is_melee { melee_specs } else { gun_specs };
                for (i, (title, desc, glb, icon_hint, p_idx)) in list.iter().enumerate() {
                    let inst = if is_melee { -400 } else { -200 } - i as i32;
                    let item_id = 110_000 + (*p_idx as i32);
                    let icon = resolve_ui_icon_path(icon_hint)
                        .or_else(|| Self::resolve_category_icon(cat, item_id, icon_hint));
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id,
                        name: (*title).to_owned(),
                        desc: (*desc).to_owned(),
                        icon_path: icon,
                        count: 1,
                        quality: 4,
                        category: cat,
                        sub_tab: (i % 4) as i32,
                        equipped: profile.equipped_prop_idx == *p_idx || equipped_in_cat == Some(inst),
                        sell_gold: 250,
                        dismantle_coupons: 20,
                        prop_idx: Some(*p_idx),
                        action_id: None,
                        model_glb: Some((*glb).to_owned()),
                        char_preview: None,
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Armor => {
                let armor_specs: &[(&str, &str, i32, CharacterEquipPreview)] = &[
                    (
                        "Centurion Tactical Armor Set",
                        "Full heavy ballistic suit with crested combat helmet.",
                        0,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            head_hat_variant: Some(0),
                            trousers_variant: Some(1),
                            shoes_variant: Some(1),
                            gloves_variant: Some(1),
                            cloth_tint: Some([0.40, 0.50, 0.66]),
                            ..default()
                        },
                    ),
                    (
                        "Spartan Crest Helmet",
                        "Reinforced alloy combat helmet with high ballistic rating.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(0),
                            cloth_tint: Some([0.52, 0.62, 0.78]),
                            ..default()
                        },
                    ),
                    (
                        "Jungle Camo Combat Boots",
                        "Steel-shanked tactical boots with mud-grip treads.",
                        4,
                        CharacterEquipPreview {
                            shoes_variant: Some(1),
                            cloth_tint: Some([0.42, 0.58, 0.38]),
                            ..default()
                        },
                    ),
                    (
                        "Hazard Steel-Toe Boots",
                        "Radiation-shielded yellow assault boots.",
                        4,
                        CharacterEquipPreview {
                            shoes_variant: Some(0),
                            cloth_tint: Some([0.88, 0.72, 0.22]),
                            ..default()
                        },
                    ),
                    (
                        "Crimson Vanguard Boots",
                        "Reinforced red tactical greaves & combat boots.",
                        4,
                        CharacterEquipPreview {
                            shoes_variant: Some(1),
                            trousers_variant: Some(1),
                            cloth_tint: Some([0.84, 0.25, 0.22]),
                            ..default()
                        },
                    ),
                    (
                        "Dragonbone Assault Helm",
                        "Ceremonial armored visage forged for island warlords.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(1),
                            cloth_tint: Some([0.84, 0.36, 0.26]),
                            ..default()
                        },
                    ),
                    (
                        "Kevlar Plate Carrier",
                        "Level-3 ballistic chest rig with ceramic trauma plates.",
                        2,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            cloth_tint: Some([0.34, 0.44, 0.36]),
                            ..default()
                        },
                    ),
                    (
                        "Titanium Flak Vest",
                        "Heavy torso armor plating against shrapnel and rifle rounds.",
                        2,
                        CharacterEquipPreview {
                            body_is_suit: Some(true),
                            cloth_tint: Some([0.58, 0.64, 0.74]),
                            ..default()
                        },
                    ),
                    (
                        "Ballistic Leg Greaves",
                        "Armored tactical trousers with thigh and shin plates.",
                        3,
                        CharacterEquipPreview {
                            body_is_suit: Some(false),
                            trousers_variant: Some(1),
                            cloth_tint: Some([0.36, 0.46, 0.40]),
                            ..default()
                        },
                    ),
                    (
                        "Iron Hazmat Helmet",
                        "Sealed blast helmet for radiation zone expeditions.",
                        1,
                        CharacterEquipPreview {
                            head_hat_variant: Some(2),
                            cloth_tint: Some([0.86, 0.64, 0.24]),
                            ..default()
                        },
                    ),
                ];
                for (i, (title, desc, sub, preview)) in armor_specs.iter().enumerate() {
                    let inst = -300 - i as i32;
                    let skin_id = configs
                        .equip_skin_cfgs
                        .get(i)
                        .map(|e| e.skin_id)
                        .unwrap_or(150_000 + i as i32);
                    let mut resolved_preview = *preview;
                    if let Some(esuit) = configs.equip_suit_skin_cfgs.get(i) {
                        resolved_preview.equip_suit_id = Some(esuit.suit_id);
                    }
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: skin_id,
                        name: (*title).to_owned(),
                        desc: (*desc).to_owned(),
                        icon_path: Self::resolve_category_icon(cat, skin_id + i as i32, ""),
                        count: 1,
                        quality: 4,
                        category: cat,
                        sub_tab: *sub,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 200,
                        dismantle_coupons: 15,
                        prop_idx: None,
                        action_id: None,
                        model_glb: None,
                        char_preview: Some(resolved_preview),
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::BuildSkins | StoreCategory::Facilities => {
                let build_specs: &[(&str, &str, &str, i32)] = &[
                    (
                        "Reinforced Foundation",
                        "Heavy square base foundation supporting multi-story fortresses.",
                        "models/diji_lv1.glb",
                        0,
                    ),
                    (
                        "Armored Fortress Wall",
                        "Full-height structural wall panel with blast bracing.",
                        "models/qiangbi_lv1.glb",
                        0,
                    ),
                    (
                        "Tactical Window Wall",
                        "Firing-port wall structure for defending base perimeters.",
                        "models/chuanghuqiang_lv1.glb",
                        0,
                    ),
                    (
                        "Triangle Foundation",
                        "Honeycomb wedge foundation for anti-raid airlocks.",
                        "models/sanjiaodiji_lv1.glb",
                        0,
                    ),
                    (
                        "Vault Single Door",
                        "Lockable armored entryway door.",
                        "models/danshanmen_lv1.glb",
                        1,
                    ),
                    (
                        "Heavy Double Door",
                        "Wide garage gate for vehicle bays.",
                        "models/shuangshanmen_lv1.glb",
                        1,
                    ),
                    (
                        "Fortress Floor Ceiling",
                        "Upper floor slab and roof deck.",
                        "models/tianhuaban_lv1.glb",
                        1,
                    ),
                    (
                        "L-Shaped Staircase",
                        "Interior stairwell connecting fortress floors.",
                        "models/lxinglouti_lv1.glb",
                        1,
                    ),
                    (
                        "Auto Machine-Gun Turret",
                        "Automated 360-degree sentry turret guarding base approaches.",
                        "models/jiqiangpaotai_10001.glb",
                        2,
                    ),
                    (
                        "Tesla Arc Cannon",
                        "High-voltage defensive tower discharging chain lightning.",
                        "models/diancipao_01.glb",
                        2,
                    ),
                    (
                        "Diesel Power Generator",
                        "Base electrical generator powering turrets and lighting.",
                        "models/fadianji.glb",
                        2,
                    ),
                    (
                        "Military Supply Locker",
                        "High-capacity reinforced storage chest.",
                        "models/seniorbox.glb",
                        3,
                    ),
                    (
                        "Wooden Storage Crate",
                        "Standard depot crate for raw materials and ammo.",
                        "models/normalbox.glb",
                        3,
                    ),
                    (
                        "Base Tool Cupboard",
                        "Core claim cabinet maintaining building upkeep and privilege.",
                        "models/gongjugui01.glb",
                        4,
                    ),
                    (
                        "Engineering Workbench",
                        "Crafting station unlocking advanced weapons and explosives.",
                        "models/gongzuotai_lv1.glb",
                        4,
                    ),
                    (
                        "Smelting Furnace",
                        "High-temperature kiln refining iron, sulfur, and titanium ore.",
                        "models/xiaoronglu_1.glb",
                        4,
                    ),
                ];
                for (i, (title, desc, glb, sub)) in build_specs.iter().enumerate() {
                    let inst = -800 - i as i32;
                    let b_icon = configs
                        .build_skin_cfgs
                        .get(i % configs.build_skin_cfgs.len().max(1))
                        .map(|b| b.icon.as_str())
                        .unwrap_or("");
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: 180_000 + i as i32,
                        name: (*title).to_owned(),
                        desc: (*desc).to_owned(),
                        icon_path: Self::resolve_category_icon(cat, 180_000 + i as i32, b_icon),
                        count: 1,
                        quality: 4,
                        category: cat,
                        sub_tab: *sub,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 160,
                        dismantle_coupons: 12,
                        prop_idx: None,
                        action_id: None,
                        model_glb: Some((*glb).to_owned()),
                        char_preview: None,
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Vehicles => {
                // Driven 1:1 by `cfg.VehicleCfg` (player cars/boats/helicopters/motorcycles/tanks);
                // world-boss NPC vehicles (`npc_*`) and trial duplicates are not shop goods.
                let mut rows: Vec<&crate::config::VehicleCfgEntry> = configs
                    .vehicle_cfgs
                    .iter()
                    .filter(|v| Self::is_player_vehicle(v, configs))
                    .collect();
                rows.sort_by_key(|v| (Self::vehicle_sort_group(v.vehicle_type), v.id));
                for (i, v) in rows.into_iter().enumerate() {
                    let inst = -1000 - i as i32;
                    let item = configs.item_cfgs.iter().find(|it| it.id == v.id);
                    let desc = item
                        .filter(|it| !it.desc.trim().is_empty())
                        .map(|it| it.desc.clone())
                        .unwrap_or_else(|| {
                            format!(
                                "{} (HP {:.0}, Max Speed {:.0})",
                                Self::vehicle_type_label(v.vehicle_type),
                                v.max_hp,
                                v.max_speed
                            )
                        });
                    let icon_path = configs
                        .changed_item_icon(v.id)
                        .and_then(resolve_ui_icon_path)
                        .or_else(|| {
                            item.and_then(|it| resolve_ui_icon_path(&it.icon))
                                .filter(|p| !(v.vehicle_type == 2 && p.contains("qiche")))
                        })
                        .or_else(|| {
                            resolve_ui_icon_path(&v.icon)
                                .filter(|p| !(v.vehicle_type == 2 && p.contains("qiche")))
                        })
                        .or_else(|| Self::resolve_vehicle_fallback_icon(v.vehicle_type, v.id));
                    let sub_tab = match v.vehicle_type {
                        0 => 1,
                        4 | 7 => 2,
                        1 => 3,
                        2 => 4,
                        3 => 5,
                        _ => 0,
                    };
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: v.id,
                        name: v.name.clone(),
                        desc,
                        icon_path,
                        count: 1,
                        quality: if matches!(v.vehicle_type, 4 | 7) { 5 } else { 4 },
                        category: cat,
                        sub_tab,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 400,
                        dismantle_coupons: 30,
                        prop_idx: None,
                        action_id: None,
                        model_glb: Some(Self::vehicle_preview_glb(v)),
                        char_preview: None,
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Swim => {
                // Diving gear from `cfg.SwimSkinCfg` with `ItemCfg` name/desc/icon (+ `ChangeIconCfg`).
                for (i, sc) in configs.swim_skin_cfgs.iter().enumerate() {
                    let inst = -1200 - i as i32;
                    let item = configs.item_cfgs.iter().find(|it| it.id == sc.skin_id);
                    let (name, desc) = item.map_or_else(
                        || {
                            (
                                sc.swim_type_name.clone(),
                                format!("Swim gear #{}", sc.skin_id),
                            )
                        },
                        |it| (it.name.clone(), it.desc.clone()),
                    );
                    let sub_tab = match sc.skin_type {
                        126 => 0,
                        127 => 2,
                        128 => 3,
                        124 => 4,
                        92 => 5,
                        _ => 1,
                    };
                    out.push(ResolvedStoreItem {
                        instance_id: inst,
                        item_id: sc.skin_id,
                        name,
                        desc,
                        icon_path: Self::resolve_item_icon(sc.skin_id, "", None, configs),
                        count: 1,
                        quality: item.map_or(4, |it| it.quality.max(1)),
                        category: cat,
                        sub_tab,
                        equipped: equipped_in_cat == Some(inst),
                        sell_gold: 220,
                        dismantle_coupons: 18,
                        prop_idx: None,
                        action_id: None,
                        model_glb: None,
                        char_preview: Some(CharacterEquipPreview {
                            swim_skin_id: Some(sc.skin_id),
                            ..default()
                        }),
                        is_spray_board: false,
                    });
                }
            }
            StoreCategory::Custom | StoreCategory::Goods => {
                if out.is_empty() {
                    let list = match cat {
                        StoreCategory::Custom => list_ui_icon_assets("head"),
                        _ => list_ui_icon_assets("shop"),
                    };
                    for (i, (stem, path)) in list.into_iter().take(10).enumerate() {
                        let inst = -1100 - ((cat as i32) * 32) - i as i32;
                        let is_custom = cat == StoreCategory::Custom;
                        let sub = if is_custom { (i % 6) as i32 } else { 0 };
                        let penqi_opt = (is_custom && sub == 2)
                            .then(|| configs.penqi_skin_cfgs.get(i))
                            .flatten();
                        let resolved_id = penqi_opt
                            .map(|p| p.skin_id)
                            .unwrap_or(90_000 + i as i32);
                        let resolved_icon = penqi_opt
                            .and_then(|p| resolve_ui_icon_path(&p.icon))
                            .unwrap_or(path);
                        out.push(ResolvedStoreItem {
                            instance_id: inst,
                            item_id: resolved_id,
                            name: stem.replace('_', " "),
                            desc: format!("Starter {} depot item.", cat.label()),
                            icon_path: Some(resolved_icon),
                            count: 1,
                            quality: 3,
                            category: cat,
                            sub_tab: sub,
                            equipped: equipped_in_cat == Some(inst),
                            sell_gold: 100,
                            dismantle_coupons: 8,
                            prop_idx: None,
                            action_id: None,
                            model_glb: None,
                            char_preview: (!is_custom).then(|| CharacterEquipPreview {
                                cloth_tint: Some(OUTFIT_TINTS[i % OUTFIT_TINTS.len()]),
                                ..default()
                            }),
                            is_spray_board: is_custom && sub == 2,
                        });
                    }
                }
            }
        }
        if out.is_empty() {
            out.push(ResolvedStoreItem {
                instance_id: -(cat as i32 + 1) * 100,
                item_id: 70_000 + cat as i32,
                name: format!("Starter {}", cat.label()),
                desc: format!("Standard survivor {} kit.", cat.label()),
                icon_path: Self::resolve_category_icon(cat, cat as i32, ""),
                count: 1,
                quality: 2,
                category: cat,
                sub_tab: 0,
                equipped: false,
                sell_gold: 50,
                dismantle_coupons: 5,
                prop_idx: None,
                action_id: None,
                model_glb: None,
                char_preview: None,
                is_spray_board: false,
            });
        }
        out
    }

    pub fn resolved_character_equip_preview(
        &self,
        configs: &GameConfigs,
        profile: &PlayerProfileSave,
        selected_override: Option<&ResolvedStoreItem>,
    ) -> CharacterEquipPreview {
        let mut preview = CharacterEquipPreview::default();
        if self.show_fashion_in_lobby {
            for cat in [StoreCategory::Fashion, StoreCategory::Swim] {
                if let Some(&inst) = self.equipped_by_cat.get(&(cat as u8))
                    && let Some(it) = self
                        .store_items_for_category(cat, configs, profile)
                        .into_iter()
                        .find(|it| it.instance_id == inst)
                    && let Some(ref cp) = it.char_preview
                {
                    preview.merge_from(cp);
                }
            }
        }
        if self.show_armor_in_lobby
            && let Some(&inst) = self.equipped_by_cat.get(&(StoreCategory::Armor as u8))
            && let Some(it) = self
                .store_items_for_category(StoreCategory::Armor, configs, profile)
                .into_iter()
                .find(|it| it.instance_id == inst)
            && let Some(ref cp) = it.char_preview
        {
            preview.merge_from(cp);
        }
        if let Some(sel) = selected_override
            && let Some(ref cp) = sel.char_preview
        {
            preview.merge_from(cp);
        }
        preview
    }

    fn is_lobby_offer(shop: &ShopCfgEntry, configs: &GameConfigs) -> bool {
        shop.is_gs_shop || (shop.is_show_in_normal && configs.item_cfgs.iter().any(|item| item.id == shop.shop_to_item_id && item.sell_scene == 1))
    }

    pub fn is_depot_item(id: i32, configs: &GameConfigs) -> bool {
        configs.item_cfgs.iter().any(|item| item.id == id && item.sell_scene == 1)
            || configs.shop_cfgs.iter().any(|shop| shop.shop_to_item_id == id && shop.is_gs_shop)
            || configs.gun_skin_cfgs.iter().any(|skin| skin.skin_id == id)
            || configs.build_skin_cfgs.iter().any(|skin| skin.skin_id == id)
            || configs.equip_skin_cfgs.iter().any(|skin| skin.skin_id == id)
            || configs.swim_skin_cfgs.iter().any(|skin| skin.skin_id == id)
            || configs.penqi_skin_cfgs.iter().any(|skin| skin.skin_id == id)
            || configs.role_suit_skin_cfgs.iter().any(|skin| skin.suit_id == id)
            || configs.equip_suit_skin_cfgs.iter().any(|skin| skin.suit_id == id)
            || configs.role_fashions.iter().any(|fashion| fashion.fashion_id == id)
            || configs.action_cfgs.iter().any(|action| action.id == id)
    }

    fn classify_owned_item_category(&self, item_id: i32, configs: &GameConfigs) -> StoreCategory {
        if configs.action_cfgs.iter().any(|a| a.id == item_id) {
            return StoreCategory::Actions;
        }
        if configs.build_skin_cfgs.iter().any(|b| b.skin_id == item_id || b.build_id == item_id) {
            return StoreCategory::BuildSkins;
        }
        if configs
            .role_suit_skin_cfgs
            .iter()
            .any(|s| s.suit_id == item_id)
            || configs.role_fashions.iter().any(|f| f.fashion_id == item_id)
        {
            return StoreCategory::Fashion;
        }
        if configs
            .equip_suit_skin_cfgs
            .iter()
            .any(|s| s.suit_id == item_id)
            || configs.equip_skin_cfgs.iter().any(|e| e.skin_id == item_id)
        {
            return StoreCategory::Armor;
        }
        if configs.gun_skin_cfgs.iter().any(|g| g.skin_id == item_id) {
            return StoreCategory::Guns;
        }
        if configs.swim_skin_cfgs.iter().any(|s| s.skin_id == item_id) {
            return StoreCategory::Swim;
        }
        if configs.penqi_skin_cfgs.iter().any(|p| p.skin_id == item_id) {
            return StoreCategory::Custom;
        }
        if let Some(item) = configs.item_cfgs.iter().find(|i| i.id == item_id) {
            return match item.item_type {
                4 => StoreCategory::Fashion,
                1 => StoreCategory::Guns,
                2 => StoreCategory::Melee,
                3 => StoreCategory::Armor,
                6 => StoreCategory::BuildSkins,
                9 => StoreCategory::Vehicles,
                _ => StoreCategory::Goods,
            };
        }
        StoreCategory::Goods
    }

    pub fn purchase_shop_offer(
        &mut self,
        shop_id: i32,
        qty: u32,
        configs: &GameConfigs,
        profile: &mut PlayerProfileSave,
    ) -> Result<(i32, u64, String), String> {
        let qty = qty.clamp(1, 99);
        let entry = configs.shop_cfgs.iter().find(|s| s.shop_id == shop_id);
        let (item_id, unit_price, money_type, limit) = match entry {
            Some(s) if Self::is_lobby_offer(s, configs) => (
                s.shop_to_item_id,
                Self::discounted_unit_price(s).max(1) as u64,
                if s.money_type == 0 { 1 } else { s.money_type },
                if s.buy_num_limit <= 0 { 99 } else { s.buy_num_limit },
            ),
            _ => return Err("Not a lobby shop offer.".to_owned()),
        };
        let bought = self.bought_counts.get(&shop_id).copied().unwrap_or(0);
        if bought + (qty as i32) > limit {
            return Err(format!("Purchase limit reached ({limit} max)."));
        }
        let total_cost = unit_price.saturating_mul(u64::from(qty));
        let paid = match money_type {
            1 if profile.gold >= total_cost => {
                profile.gold -= total_cost;
                true
            }
            3 if profile.coupons >= total_cost => {
                profile.coupons -= total_cost;
                true
            }
            2 if profile.diamond >= total_cost => {
                profile.diamond -= total_cost;
                true
            }
            _ => false,
        };
        if !paid {
            return Err(format!(
                "Insufficient {} (need {}).",
                Self::money_label(money_type),
                total_cost
            ));
        }

        let next_inst = profile
            .lobby_store_items
            .iter()
            .map(|i| i.instance_id)
            .max()
            .unwrap_or(1000)
            + 1;
        if let Some(item) = profile
            .lobby_store_items
            .iter_mut()
            .find(|i| i.item_id == item_id)
        {
            item.count += qty as i32;
        } else {
            profile.lobby_store_items.push(LobbyStoreItemSave {
                instance_id: next_inst,
                item_id,
                count: qty as i32,
            });
        }
        *self.bought_counts.entry(shop_id).or_insert(0) += qty as i32;
        Ok((
            item_id,
            total_cost,
            format!("Purchased x{qty} item #{item_id}!"),
        ))
    }

    pub fn equip_or_use_item(
        &mut self,
        instance_id: i32,
        configs: &GameConfigs,
        profile: &mut PlayerProfileSave,
    ) -> Result<(Option<i32>, String), String> {
        let items = self.store_items_for_category(self.store_category, configs, profile);
        let item = items
            .iter()
            .find(|it| it.instance_id == instance_id)
            .ok_or_else(|| "Select an item first.".to_owned())?;

        self.equipped_by_cat
            .insert(self.store_category as u8, item.instance_id);
        if item.instance_id > 0 {
            profile.lobby_equipped_instance_id = Some(item.instance_id);
        }
        if let Some(prop_idx) = item.prop_idx {
            profile.equipped_prop_idx = prop_idx;
        }
        Ok((item.action_id, format!("Equipped {}!", item.name)))
    }

    pub fn sell_selected_item(
        &mut self,
        configs: &GameConfigs,
        profile: &mut PlayerProfileSave,
    ) -> Result<String, String> {
        let inst = self
            .selected_instance_id
            .ok_or_else(|| "Select an item to sell.".to_owned())?;
        if inst <= 0 {
            return Err("Starter preset items cannot be sold.".to_owned());
        }
        let Some(pos) = profile
            .lobby_store_items
            .iter()
            .position(|i| i.instance_id == inst && i.count > 0)
        else {
            return Err("Item is no longer in your depot.".to_owned());
        };
        if !Self::is_depot_item(profile.lobby_store_items[pos].item_id, configs) { return Err("Not a depot item.".to_owned()); }
        let gold_gain = 120_u64;
        profile.lobby_store_items[pos].count -= 1;
        if profile.lobby_store_items[pos].count == 0 {
            profile.lobby_store_items.remove(pos);
            if profile.lobby_equipped_instance_id == Some(inst) {
                profile.lobby_equipped_instance_id = None;
            }
            self.selected_instance_id = None;
        }
        profile.gold += gold_gain;
        Ok(format!("Sold item for +{gold_gain} Gold!"))
    }

    pub fn dismantle_selected_item(
        &mut self,
        configs: &GameConfigs,
        profile: &mut PlayerProfileSave,
    ) -> Result<String, String> {
        let inst = self
            .selected_instance_id
            .ok_or_else(|| "Select an item to dismantle.".to_owned())?;
        if inst <= 0 {
            return Err("Starter preset items cannot be dismantled.".to_owned());
        }
        let Some(pos) = profile
            .lobby_store_items
            .iter()
            .position(|i| i.instance_id == inst && i.count > 0)
        else {
            return Err("Item is no longer in your depot.".to_owned());
        };
        if !Self::is_depot_item(profile.lobby_store_items[pos].item_id, configs) { return Err("Not a depot item.".to_owned()); }
        let coupon_gain = 10_u64;
        profile.lobby_store_items[pos].count -= 1;
        if profile.lobby_store_items[pos].count == 0 {
            profile.lobby_store_items.remove(pos);
            if profile.lobby_equipped_instance_id == Some(inst) {
                profile.lobby_equipped_instance_id = None;
            }
            self.selected_instance_id = None;
        }
        profile.coupons += coupon_gain;
        Ok(format!("Dismantled item for +{coupon_gain} Coupons!"))
    }

    pub fn purchase_recharge_pack(&mut self, pack_id: u32, profile: &mut PlayerProfileSave) -> u64 {
        const PACKS: &[(u32, u64, u64)] = &[
            (1, 60, 60),
            (2, 300, 150),
            (3, 680, 220),
            (4, 1280, 320),
            (5, 3280, 640),
            (6, 6480, 1280),
        ];
        let (base, first_bonus) = PACKS
            .iter()
            .find(|&&(id, _, _)| id == pack_id)
            .map(|&(_, b, fb)| (b, fb))
            .unwrap_or((60, 0));
        let bonus = if self.claimed_recharge_packs.contains(&pack_id) {
            0
        } else {
            self.claimed_recharge_packs.push(pack_id);
            first_bonus
        };
        let total = base + bonus;
        profile.coupons += total;
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_real_shop_and_category_icons() {
        let configs = crate::config::load_small_configs_for_tests();
        let mgr = StoreMgr::default();
        let profile = PlayerProfileSave::default();
        let offers = mgr.shop_offers(&configs, &profile);
        assert!(!offers.is_empty());
        assert!(offers.iter().any(|o| o.icon_path.as_ref().is_some_and(|p| p.starts_with("ui/icons/"))));
    }

    #[test]
    fn discounted_qty_purchase_updates_balance_and_inventory() {
        let mut configs = crate::config::load_small_configs_for_tests();
        let shop_entry = ShopCfgEntry {
            shop_id: 990_001,
            shop_to_item_id: 990_101,
            is_gs_shop: true,
            money_type: 1,
            price: 200,
            discount: 50,
            buy_num_limit: 5,
            is_show_in_normal: true,
            ..default()
        };
        configs.shop_cfgs.push(shop_entry.clone());
        let mut mgr = StoreMgr::default();
        let mut profile = PlayerProfileSave::default();
        let start_gold = profile.gold;

        let (_, cost, _) = mgr
            .purchase_shop_offer(990_001, 2, &configs, &mut profile)
            .unwrap();
        assert_eq!(cost, 200);
        assert_eq!(profile.gold, start_gold - 200);
        assert_eq!(profile.lobby_store_items.len(), 1);
        assert_eq!(profile.lobby_store_items[0].count, 2);

        // Selecting and selling 1 decrements cleanly without removing last copy
        mgr.selected_instance_id = Some(profile.lobby_store_items[0].instance_id);
        let sold = mgr.sell_selected_item(&configs, &mut profile).unwrap();
        assert!(sold.contains("+120 Gold"));
        assert_eq!(profile.lobby_store_items[0].count, 1);
    }

    #[test]
    fn native_battle_goods_cannot_be_purchased_as_depot_items_but_gs_recipe_can() {
        let configs = crate::config::load_item_configs_for_tests();
        let mut store = StoreMgr::default();
        let mut profile = PlayerProfileSave { gold: 1_000_000, diamond: 1_000_000, coupons: 1_000_000, ..default() };
        for id in [50001, 55101, 52221] { assert!(!StoreMgr::is_depot_item(id, &configs)); }
        let rifle = configs.shop_cfgs.iter().find(|shop| shop.shop_to_item_id == 52221).unwrap();
        assert!(store.purchase_shop_offer(rifle.shop_id, 1, &configs, &mut profile).is_err());
        assert!(profile.lobby_store_items.is_empty());
        let recipe = configs.shop_cfgs.iter().find(|shop| shop.shop_to_item_id == 57557 && shop.is_gs_shop).unwrap();
        let (id, cost, _) = store.purchase_shop_offer(recipe.shop_id, 1, &configs, &mut profile).unwrap();
        assert!(cost > 0 && id == 57557 && profile.lobby_store_items[0].item_id == id);
    }

    #[test]
    fn store_items_populate_all_eleven_tabs_and_support_equip_and_dismantle() {
        let configs = crate::config::load_small_configs_for_tests();
        let mut mgr = StoreMgr::default();
        let mut profile = PlayerProfileSave::default();
        for cat in StoreCategory::ALL {
            let items = mgr.store_items_for_category(cat, &configs, &profile);
            assert!(!items.is_empty(), "Category {cat:?} should have items");
        }
        profile.lobby_store_items.push(LobbyStoreItemSave {
            instance_id: 7777,
            item_id: 57557,
            count: 1,
        });
        mgr.store_category = StoreCategory::Goods;
        mgr.selected_instance_id = Some(7777);
        mgr.equip_or_use_item(7777, &configs, &mut profile).unwrap();
        assert_eq!(profile.lobby_equipped_instance_id, Some(7777));

        let msg = mgr.dismantle_selected_item(&configs, &mut profile).unwrap();
        assert!(msg.contains("+10 Coupons"));
        assert!(profile.lobby_store_items.is_empty());
    }

    #[test]
    fn store_vehicles_and_swim_match_real_configs_without_boss_models() {
        let configs = crate::config::load_small_configs_for_tests();
        let mgr = StoreMgr::default();
        let profile = PlayerProfileSave::default();

        let vehicles = mgr.store_items_for_category(StoreCategory::Vehicles, &configs, &profile);
        assert!(!vehicles.is_empty());
        let assets_root = crate::config::resolve_assets_root();
        for v in &vehicles {
            let glb = v.model_glb.as_deref().unwrap_or("");
            assert!(
                !glb.contains("project_tanke_01")
                    && !glb.contains("project_poqiche_01")
                    && !glb.contains("project_kache_01")
                    && !glb.contains("huracanchemo_01")
                    && !glb.contains("npc_boss_1")
                    && !glb.contains("npc_wuzhuangzhishengji_1"),
                "Player shop vehicle {} ({}) must use official CDN player model, got {glb}",
                v.item_id,
                v.name
            );
            assert!(
                assets_root.join(glb).is_file(),
                "Store preview GLB {glb} for vehicle {} ({}) must exist on disk",
                v.item_id,
                v.name
            );
            if v.item_id == 86047 {
                assert_eq!(v.model_glb.as_deref(), Some("models/car_huracanpaoche_02.glb"));
            } else if matches!(v.item_id, 86045 | 86049) {
                assert_eq!(
                    v.model_glb.as_deref(),
                    Some("models/car_huracanpaoche_01_haiwai.glb"),
                );
            }
            if v.item_id >= 86200 && v.item_id < 86300 {
                assert!(
                    v.icon_path
                        .as_deref()
                        .is_some_and(|p| p.contains("feiji")
                            || p.contains("zhishengji")
                            || p.contains("zsj")
                            || p.contains("plane")
                            || p.contains("xiaoniao")
                            || p.contains("yuzhou")
                            || p.contains("zsfj")),
                    "Helicopter {} ({}) icon {:?} must be a helicopter icon, not a generic mismatch",
                    v.item_id,
                    v.name,
                    v.icon_path
                );
                assert!(
                    v.model_glb.as_deref().is_some_and(|p| {
                        p.contains("plane_") && (p.contains("zsj") || p.contains("zhishengji"))
                    }),
                    "Helicopter {} must preview a player helicopter 3D model, got {:?}",
                    v.item_id,
                    v.model_glb
                );
            }
        }

        let swim = mgr.store_items_for_category(StoreCategory::Swim, &configs, &profile);
        assert_eq!(swim.len(), configs.swim_skin_cfgs.len());
        assert!(swim.iter().all(|it| it.char_preview.is_some() && it.model_glb.is_none()));
    }

    #[test]
    fn owned_gun_skin_falls_back_to_installed_base_weapon_glb_and_all_store_glbs_exist() {
        let configs = crate::config::load_small_configs_for_tests();
        let assets_root = crate::config::resolve_assets_root();
        let resolved = StoreMgr::resolve_existing_gun_skin_glb(221140050, 1, &configs);
        assert_eq!(resolved.as_deref(), Some("models/wq_bq_1.glb"));
        assert!(assets_root.join(resolved.unwrap()).exists());

        let profile = PlayerProfileSave {
            lobby_store_items: vec![
                LobbyStoreItemSave {
                    instance_id: 1001,
                    item_id: 57557,
                    count: 1,
                },
                LobbyStoreItemSave {
                    instance_id: 1002,
                    item_id: 221140050,
                    count: 1,
                },
            ],
            lobby_equipped_instance_id: Some(1002),
            ..Default::default()
        };
        let mgr = StoreMgr::default();
        for cat in StoreCategory::ALL {
            for item in mgr.store_items_for_category(cat, &configs, &profile) {
                if let Some(ref glb) = item.model_glb {
                    assert!(
                        assets_root.join(glb).exists(),
                        "Category {cat:?} item {} references missing `{glb}`",
                        item.item_id
                    );
                }
            }
        }
        for offer in mgr.shop_offers(&configs, &profile) {
            if let Some(ref glb) = offer.model_glb {
                assert!(
                    assets_root.join(glb).exists(),
                    "Shop offer {} references missing `{glb}`",
                    offer.shop_id
                );
            }
        }
    }
}
