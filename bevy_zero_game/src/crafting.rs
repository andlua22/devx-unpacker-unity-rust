//! Native DrawingCfg quantities and the BattleServer's FIFO production timing.
//!
//! Source: `memory/evidence/crafting-source-2026-11-17/`. This aggregate inventory
//! preserves item IDs/counts, while original bag slots, durability and server storage
//! remain separate work. Charging all requested materials on enqueue is a local
//! transaction policy matching authoritative BattleServer validation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::config::{
    DecodedOcFile, DrawingCfgEntry, DrawingMaterialEntry, GameConfigs, ItemCfgEntry,
    resolve_assets_root,
};

/// The facility kind of the workbench in `cfg.DrawingCfg.needWorkbench` [observed value].
pub const WORKBENCH_FACILITY_KIND: i32 = 1;
/// The facility kind of the furnace, its item and `cfg.BuildPart` id. [designed]: the
/// original smelts in the furnace's own panel, which is not ported.
pub const FURNACE_FACILITY_KIND: i32 = 26508;

/// The facility kind of the refining device, its item and `cfg.BuildPart` id. [designed]
pub const REFINER_FACILITY_KIND: i32 = 26570;

/// [observed cfg.GNSSFuelCfg 26508] The furnace burns wood, 5 s a piece, so an item of
/// 10 s takes 2 [inferred].
const FURNACE_FUEL: ItemAmount = ItemAmount { item_id: 50001, num: 2 };
/// [observed cfg.GNSSFuelCfg 26570] The refining device burns low-grade fuel, 5 s a unit,
/// so 2 an item [inferred].
const REFINER_FUEL: ItemAmount = ItemAmount { item_id: 50038, num: 2 };

/// What the furnace makes, one item from one: the rows of `cfg.GNSSMaterialCfg` 26508
/// and their `cfg.DropItemCfg` tables 4000..4003 [observed]. The recipe ids from
/// 65001 and the recipes' names are ours [designed].
const SMELTING: [(i32, i32, i32, &str); 4] = [
    (65001, 50012, 50008, "配方：铁锭"),
    (65002, 50014, 50028, "配方：硫磺粉末"),
    (65003, 50015, 50010, "配方：精铁锭"),
    (65004, 50001, 50016, "配方：木炭"),
];

/// Titanium alloy, the row of `cfg.GNSSMaterialCfg` 26570 with table 4006, which only the
/// refining device has [observed]. Its other rows are those of the furnace and stay with
/// the furnace [designed].
const REFINING: (i32, i32, i32, &str) = (65005, 51008, 51009, "配方：钛合金");

/// Smelting and refining as recipes of the production queue, added to those of `cfg.DrawingCfg`. All
/// are known from the start and listed beside the gunpowder. [designed]
pub fn smelting_drawings() -> Vec<DrawingCfgEntry> {
    let furnace = SMELTING.iter().map(|&row| facility_drawing(row, FURNACE_FACILITY_KIND, FURNACE_FUEL));
    let refiner = facility_drawing(REFINING, REFINER_FACILITY_KIND, REFINER_FUEL);
    furnace.chain([refiner]).collect()
}

fn facility_drawing(
    (id, input, output, name): (i32, i32, i32, &str),
    facility: i32,
    fuel: ItemAmount,
) -> DrawingCfgEntry {
    // One row for each item: the client's maximum and the server's charge read the same.
    let mut material = vec![DrawingMaterialEntry { item_id: input, num: 1 }];
    if input == fuel.item_id {
        material[0].num += fuel.num;
    } else {
        material.push(DrawingMaterialEntry { item_id: fuel.item_id, num: fuel.num });
    }
    DrawingCfgEntry {
        id,
        name: name.to_owned(),
        // The tab of the gunpowder, cfg.DrawingCfg 57117.
        big_type: 12,
        small_type: 3,
        is_normal: true,
        is_show_locked: true,
        is_default: true,
        is_civi_normal: true,
        is_civi_show_locked: true,
        is_civi_default: true,
        is_nostalgia: true,
        is_nostalgia_show_locked: true,
        is_nostalgia_default: true,
        is_fire_power_normal: true,
        is_fire_power_show_locked: true,
        is_fire_power_default: true,
        level_limit: 1,
        need_workbench: facility,
        need_workbench_level: 1,
        need_civilized_workbench: facility,
        need_civilized_workbench_level: 1,
        // [observed cfg.GNSSMaterialCfg needTime]
        need_time: 10,
        material,
        target_item_id: output,
        once_max_create: 999,
        order: 10 + (id - 65000),
        base_number: 1,
        product_num: 1,
        battle_type_limit: 8,
        costom_need_show: true,
        ..Default::default()
    }
}

/// ItemCfg types of lobby goods, such as avatars, head frames, skins, coupons, gift
/// boxes, mecha parts and trial cards. [designed]
const ACCOUNT_ITEM_TYPES: [i32; 28] = [
    37, 63, 123, 132, 133, 134, 135, 136, 137, 138, 142, 145, 146, 148, 149, 150, 152, 153, 154,
    155, 156, 160, 161, 169, 176, 196, 197, 212,
];

/// The ids under 100 are currencies, points, cards and horns, except the two
/// defibrillators a downed player uses in a match. [designed]
const DEFIBRILLATOR_IDS: [i32; 2] = [8, 99];

/// Item 4 (重启徽章) is the medal given at the end of a wipe for living through it.
/// The account holds it, as the lobby mall takes it, and so does the battle bag, as
/// vending shops 20043 and 20062 take it, so it is not refused (user, 28.12).
/// Nothing moves it from the account into a bag, and the reward is not built yet.
const WIPE_MEDAL_ID: i32 = 4;

/// [designed] A motorcycle, a car, a tank and a helicopter nobody has to learn: 86300, 86001,
/// 86013 and 86202, at a level 3 workbench. cfg has every vehicle drawing rare, and of what can
/// be found in a match here only the airdrop crate's motorcycle is a vehicle.
const OWN_DEFAULT_DRAWINGS: [i32; 4] = [57290, 57279, 57557, 57288];

/// The ItemCfg rows named 兑换券 that no type, depot or shop row marks: the vouchers
/// of the lobby mall (82000, 83000) and of exchanges that give only account goods.
/// Other ExchangeItemCfg prices stay, as matches harvest and spend some of them.
/// 230-233 are the 代金券 redeemed by mail, which the newer tables no longer type as
/// lobby goods. [designed]
const LOBBY_VOUCHER_IDS: [i32; 15] =
    [230, 231, 232, 233, 70066, 70067, 70068, 70069, 70077, 70256, 70271, 70353, 70379, 82000, 83000];

/// Event tokens: ExchangeItemCfg prices that buy only account goods and that no
/// match harvests or takes. Tokens that plants give or a battle shop takes stay.
/// [designed]
const EVENT_TOKEN_IDS: [i32; 38] = [
    70029, 70045, 70076, 70098, 70099, 70121, 70200, 70203, 70206, 70242, 70320, 70323, 70332,
    70333, 70344, 70351, 70367, 70371, 70373, 70391, 70419, 70420, 70426, 70427, 70432, 70510,
    70511, 71060, 71061, 71062, 71063, 71067, 71068,
    // Of the newer tables: 70080 is no longer a depot item, and the rest are new.
    70080, 300282, 300283, 300284, 594008,
];

/// The items that belong to the account (the lobby's StoreMgr) and never enter a
/// battle bag (BagMgr). The original keeps the two containers apart; which ItemCfg
/// rows fall on each side is not in its client, so this rule is [designed]: what
/// the depot holds, what the lobby shop takes as a price, the lobby goods by type,
/// the lobby vouchers, the event tokens, and the ids under 100 but the
/// defibrillators. The wipe medal is left out.
pub fn account_item_ids(configs: &GameConfigs) -> BTreeSet<i32> {
    // The depot's sources, as in StoreMgr::is_depot_item.
    let depot = configs.item_cfgs.iter().filter(|item| item.sell_scene == 1).map(|item| item.id)
        .chain(configs.gun_skin_cfgs.iter().map(|skin| skin.skin_id))
        .chain(configs.build_skin_cfgs.iter().map(|skin| skin.skin_id))
        .chain(configs.equip_skin_cfgs.iter().map(|skin| skin.skin_id))
        .chain(configs.swim_skin_cfgs.iter().map(|skin| skin.skin_id))
        .chain(configs.penqi_skin_cfgs.iter().map(|skin| skin.skin_id))
        .chain(configs.role_suit_skin_cfgs.iter().map(|skin| skin.suit_id))
        .chain(configs.equip_suit_skin_cfgs.iter().map(|skin| skin.suit_id))
        .chain(configs.role_fashions.iter().map(|fashion| fashion.fashion_id))
        .chain(configs.action_cfgs.iter().map(|action| action.id));
    let lobby_shop = configs
        .shop_cfgs
        .iter()
        .filter(|shop| shop.is_gs_shop)
        .flat_map(|shop| [shop.shop_to_item_id, shop.cost_item_id]);
    let by_type = configs
        .item_cfgs
        .iter()
        .filter(|item| ACCOUNT_ITEM_TYPES.contains(&item.item_type))
        .map(|item| item.id);
    let under_100 = (1..100).filter(|id| !DEFIBRILLATOR_IDS.contains(id));
    depot
        .chain(lobby_shop)
        .chain(by_type)
        .chain(LOBBY_VOUCHER_IDS)
        .chain(EVENT_TOKEN_IDS)
        .chain(under_100)
        .filter(|&id| id > 0 && id != WIPE_MEDAL_ID)
        .collect()
}

fn read_rows<T: serde::de::DeserializeOwned + Default>(
    directory: &std::path::Path,
    file: &str,
) -> Result<Vec<T>, CraftError> {
    let error = |message: String| CraftError::Config(format!("{file}: {message}"));
    let raw = std::fs::read_to_string(directory.join(file)).map_err(|e| error(e.to_string()))?;
    let decoded: DecodedOcFile<T> =
        serde_json::from_str(&raw).map_err(|e| error(e.to_string()))?;
    Ok(decoded.records)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemAmount {
    pub item_id: i32,
    pub num: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ItemInventory {
    counts: BTreeMap<i32, i32>,
}

impl ItemInventory {
    pub fn amount(&self, item_id: i32) -> i32 {
        self.counts.get(&item_id).copied().unwrap_or(0)
    }

    pub fn counts(&self) -> &BTreeMap<i32, i32> {
        &self.counts
    }

    /// Validates a snapshot without accepting duplicate or nonpositive rows.
    pub fn from_counts(
        catalog: &CraftCatalog,
        counts: impl IntoIterator<Item = (i32, i32)>,
    ) -> Result<Self, CraftError> {
        let mut inventory = Self::default();
        for (item_id, num) in counts {
            if inventory.counts.contains_key(&item_id) {
                return Err(CraftError::DuplicateItem(item_id));
            }
            inventory.add(catalog, item_id, num)?;
        }
        Ok(inventory)
    }

    pub fn add(
        &mut self,
        catalog: &CraftCatalog,
        item_id: i32,
        num: i32,
    ) -> Result<(), CraftError> {
        self.add_atomic(catalog, &[ItemAmount { item_id, num }])
    }

    pub fn add_atomic(
        &mut self,
        catalog: &CraftCatalog,
        amounts: &[ItemAmount],
    ) -> Result<(), CraftError> {
        let totals = aggregate_amounts(amounts)?;
        for (&item_id, &num) in &totals {
            if catalog.item(item_id).is_none() {
                return Err(CraftError::UnknownItem(item_id));
            }
            // Every way into a battle inventory comes through here.
            if catalog.is_account_item(item_id) {
                return Err(CraftError::AccountItem(item_id));
            }
            self.amount(item_id)
                .checked_add(num)
                .ok_or(CraftError::QuantityOverflow)?;
        }
        for (item_id, num) in totals {
            self.counts.insert(item_id, self.amount(item_id) + num);
        }
        Ok(())
    }

    /// Checks every merged ingredient before removing any amount.
    pub fn consume_atomic(&mut self, amounts: &[ItemAmount]) -> Result<(), CraftError> {
        let totals = aggregate_amounts(amounts)?;
        for (&item_id, &num) in &totals {
            let available = self.amount(item_id);
            if available < num {
                return Err(CraftError::InsufficientMaterials {
                    item_id,
                    required: num,
                    available,
                });
            }
        }
        for (item_id, num) in totals {
            let remaining = self.amount(item_id) - num;
            if remaining == 0 {
                self.counts.remove(&item_id);
            } else {
                self.counts.insert(item_id, remaining);
            }
        }
        Ok(())
    }
}

fn aggregate_amounts(amounts: &[ItemAmount]) -> Result<BTreeMap<i32, i32>, CraftError> {
    let mut totals = BTreeMap::<i32, i32>::new();
    for amount in amounts {
        if amount.item_id <= 0 || amount.num <= 0 {
            return Err(CraftError::InvalidQuantity);
        }
        let total = totals.entry(amount.item_id).or_default();
        *total = total
            .checked_add(amount.num)
            .ok_or(CraftError::QuantityOverflow)?;
    }
    Ok(totals)
}

#[derive(Debug, Clone, Default)]
pub struct CraftCatalog {
    pub items: BTreeMap<i32, ItemCfgEntry>,
    pub drawings: BTreeMap<i32, DrawingCfgEntry>,
    account_items: BTreeSet<i32>,
}

impl CraftCatalog {
    pub fn from_configs(configs: &GameConfigs) -> Self {
        Self {
            items: configs
                .item_cfgs
                .iter()
                .cloned()
                .map(|r| (r.id, r))
                .collect(),
            drawings: configs
                .drawing_cfgs
                .iter()
                .cloned()
                .map(|r| (r.id, r))
                .collect(),
            account_items: account_item_ids(configs),
        }
    }

    /// Whether the account owns this item, so that it cannot enter a battle inventory.
    pub fn is_account_item(&self, item_id: i32) -> bool {
        self.account_items.contains(&item_id)
    }

    /// Whether the drawing's product belongs to the account, as some decorations of the
    /// newer tables do (they are sold from the depot). Such a drawing is listed, but it
    /// cannot be learned or produced in a battle. [designed]
    pub fn makes_account_item(&self, drawing: &DrawingCfgEntry) -> bool {
        self.is_account_item(drawing.target_item_id)
    }

    pub fn load_default() -> Result<Self, CraftError> {
        let directory = resolve_assets_root().join("config");
        let directory = directory.as_path();
        // Only the tables that the catalog and the account rule read.
        let configs = GameConfigs {
            item_cfgs: read_rows(directory, "cfg.ItemCfg.json")?,
            drawing_cfgs: read_rows(directory, "cfg.DrawingCfg.json")?,
            shop_cfgs: read_rows(directory, "cfg.ShopCfg.json")?,
            gun_skin_cfgs: read_rows(directory, "cfg.GunSkinCfg.json")?,
            build_skin_cfgs: read_rows(directory, "cfg.BuildSkinCfg.json")?,
            equip_skin_cfgs: read_rows(directory, "cfg.EquipSkinCfg.json")?,
            swim_skin_cfgs: read_rows(directory, "cfg.SwimSkinCfg.json")?,
            penqi_skin_cfgs: read_rows(directory, "cfg.PenQiSkinCfg.json")?,
            role_suit_skin_cfgs: read_rows(directory, "cfg.RoleSuitSkinCfg.json")?,
            equip_suit_skin_cfgs: read_rows(directory, "cfg.EquipSuitSkinCfg.json")?,
            role_fashions: read_rows(directory, "cfg.RoleFashionCfg.json")?,
            action_cfgs: read_rows(directory, "cfg.ActionCfg.json")?,
            ..Default::default()
        };
        let account_items = account_item_ids(&configs);
        let mut items = BTreeMap::new();
        for item in configs.item_cfgs {
            if item.id <= 0 || items.contains_key(&item.id) {
                return Err(CraftError::Config("Invalid or duplicate ItemCfg ID".into()));
            }
            items.insert(item.id, item);
        }
        let mut drawings = BTreeMap::new();
        for drawing in configs.drawing_cfgs.into_iter().chain(smelting_drawings()) {
            if drawing.id <= 0 || drawings.contains_key(&drawing.id) {
                return Err(CraftError::Config(
                    "Invalid or duplicate DrawingCfg ID".into(),
                ));
            }
            drawings.insert(drawing.id, drawing);
        }
        let catalog = Self {
            items,
            drawings,
            account_items,
        };
        for drawing in catalog.drawings.values() {
            catalog.materials_for(drawing, 1)?;
            catalog.output_for(drawing)?;
            if drawing.need_time <= 0 || drawing.once_max_create <= 0 {
                return Err(CraftError::Config(format!(
                    "Invalid production limits for drawing {}",
                    drawing.id
                )));
            }
        }
        Ok(catalog)
    }

    pub fn item(&self, item_id: i32) -> Option<&ItemCfgEntry> {
        self.items.get(&item_id)
    }

    pub fn drawing(&self, drawing_id: i32) -> Option<&DrawingCfgEntry> {
        self.drawings.get(&drawing_id)
    }

    /// Per-stack metadata only: aggregate inventory does not infer native bag slots.
    pub fn stack_limit(&self, item_id: i32) -> Result<i32, CraftError> {
        let item = self.item(item_id).ok_or(CraftError::UnknownItem(item_id))?;
        Ok(if item.is_pile_able {
            item.max_pile_num.max(1)
        } else {
            1
        })
    }

    pub fn materials_for(
        &self,
        drawing: &DrawingCfgEntry,
        create_num: i32,
    ) -> Result<Vec<ItemAmount>, CraftError> {
        if create_num <= 0 || create_num > drawing.once_max_create {
            return Err(CraftError::InvalidQuantity);
        }
        let mut amounts = Vec::with_capacity(drawing.material.len());
        for material in &drawing.material {
            if self.item(material.item_id).is_none() {
                return Err(CraftError::UnknownItem(material.item_id));
            }
            if material.num <= 0 {
                return Err(CraftError::InvalidQuantity);
            }
            amounts.push(ItemAmount {
                item_id: material.item_id,
                num: material
                    .num
                    .checked_mul(create_num)
                    .ok_or(CraftError::QuantityOverflow)?,
            });
        }
        Ok(aggregate_amounts(&amounts)?
            .into_iter()
            .map(|(item_id, num)| ItemAmount { item_id, num })
            .collect())
    }

    fn output_for(&self, drawing: &DrawingCfgEntry) -> Result<ItemAmount, CraftError> {
        if self.item(drawing.target_item_id).is_none() {
            return Err(CraftError::UnknownItem(drawing.target_item_id));
        }
        if drawing.product_num <= 0 {
            return Err(CraftError::InvalidQuantity);
        }
        Ok(ItemAmount {
            item_id: drawing.target_item_id,
            num: drawing.product_num,
        })
    }

    /// Native TypeCheck precedes category filtering, then unlocked drawings sort first.
    pub fn visible_drawings(&self, context: &CraftContext) -> Vec<&DrawingCfgEntry> {
        let mut drawings: Vec<_> = self
            .drawings
            .values()
            .filter(|drawing| self.type_check(drawing, context) && context.is_visible(drawing))
            .collect();
        drawings.sort_by_key(|drawing| (context.is_locked(drawing), drawing.order, drawing.id));
        drawings
    }

    pub fn type_check(&self, drawing: &DrawingCfgEntry, context: &CraftContext) -> bool {
        if context.mode == CraftMode::Nostalgia && !drawing.is_nostalgia_show_locked { return false; }
        let child_type = self.item(drawing.target_item_id).map(|item| item.child_type);
        if child_type == Some(181) { return context.mode == CraftMode::Civilization; }
        if child_type == Some(97) && context.mode == CraftMode::Civilization { return false; }
        drawing.battle_type_limit == 8 || ((drawing.battle_type_limit == 1) == (context.battle_mode == 9))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CraftMode {
    #[default]
    Island,
    Civilization,
    Firepower,
    Nostalgia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkbenchAccess {
    pub facility_id: i64,
    pub kind: i32,
    pub level: i32,
}

#[derive(Debug, Clone)]
pub struct CraftContext {
    pub mode: CraftMode,
    /// CurBsInfo.mode is independent of the civilization config (native IDs 13/14).
    /// Zero describes the replacement island until original battle startup is restored.
    pub battle_mode: i32,
    pub learned_drawings: BTreeSet<i32>,
    /// Caller supplies facilities already found by the authoritative proximity query.
    pub workbenches: Vec<WorkbenchAccess>,
    pub toolbox_level: i32,
    /// Actual permitted count; native unpatched `Count > 4` permits five entries.
    pub queue_limit: usize,
}

impl Default for CraftContext {
    fn default() -> Self {
        Self {
            mode: CraftMode::Island,
            battle_mode: 0,
            learned_drawings: BTreeSet::new(),
            workbenches: Vec::new(),
            toolbox_level: 0,
            queue_limit: usize::MAX,
        }
    }
}

impl CraftContext {
    pub fn is_default(&self, drawing: &DrawingCfgEntry) -> bool {
        if OWN_DEFAULT_DRAWINGS.contains(&drawing.id) {
            return true;
        }
        match self.mode {
            CraftMode::Island => drawing.is_default,
            CraftMode::Civilization => drawing.is_civi_default,
            CraftMode::Firepower => drawing.is_fire_power_default,
            CraftMode::Nostalgia => drawing.is_nostalgia_default,
        }
    }

    /// ScProduceMgr.IsLocked ignores roleLevel in its unpatched native branch.
    pub fn is_locked(&self, drawing: &DrawingCfgEntry) -> bool {
        !self.is_default(drawing) && !self.learned_drawings.contains(&drawing.id)
    }

    pub fn is_visible(&self, drawing: &DrawingCfgEntry) -> bool {
        let show_locked = match self.mode {
            CraftMode::Island => drawing.is_show_locked,
            CraftMode::Civilization => drawing.is_civi_show_locked,
            CraftMode::Firepower => drawing.is_fire_power_show_locked,
            CraftMode::Nostalgia => drawing.is_nostalgia_show_locked,
        };
        show_locked || !self.is_locked(drawing)
    }

    pub fn workbench_requirement(&self, drawing: &DrawingCfgEntry) -> (i32, i32) {
        if self.mode == CraftMode::Civilization {
            (
                drawing.need_civilized_workbench,
                drawing.need_civilized_workbench_level,
            )
        } else {
            (drawing.need_workbench, drawing.need_workbench_level)
        }
    }

    pub fn facility_for(&self, drawing: &DrawingCfgEntry) -> Result<i64, CraftError> {
        // Native MeetWorkbenchCondition checks this field before its mode branches.
        if drawing.need_workbench == 0 {
            return Ok(-1);
        }
        let (kind, level) = self.workbench_requirement(drawing);
        self.workbenches
            .iter()
            .find(|facility| facility.kind == kind && facility.level >= level)
            .map(|facility| facility.facility_id)
            .ok_or(CraftError::MissingWorkbench { kind, level })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftRequest {
    pub drawing_id: i32,
    pub create_num: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftQueueEntry {
    pub drawing_id: i32,
    pub remaining_count: i32,
    pub remaining_seconds: f64,
    pub batch_seconds: f64,
    pub facility_id: i64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CraftQueue {
    pub entries: VecDeque<CraftQueueEntry>,
}

impl CraftQueue {
    pub fn enqueue(
        &mut self,
        catalog: &CraftCatalog,
        inventory: &mut ItemInventory,
        request: CraftRequest,
        context: &CraftContext,
    ) -> Result<(), CraftError> {
        let drawing = catalog
            .drawing(request.drawing_id)
            .ok_or(CraftError::UnknownDrawing(request.drawing_id))?;
        if !catalog.type_check(drawing, context) { return Err(CraftError::UnavailableInMode(drawing.id)); }
        if context.is_locked(drawing) {
            return Err(CraftError::LockedDrawing(drawing.id));
        }
        if self.entries.len() >= context.queue_limit {
            return Err(CraftError::QueueFull);
        }
        if drawing.need_tool_box_level > context.toolbox_level {
            return Err(CraftError::MissingToolbox(drawing.need_tool_box_level));
        }
        let facility_id = context.facility_for(drawing)?;
        let materials = catalog.materials_for(drawing, request.create_num)?;
        let output = catalog.output_for(drawing)?;
        if catalog.makes_account_item(drawing) {
            return Err(CraftError::AccountItem(output.item_id));
        }
        if drawing.need_time <= 0 {
            return Err(CraftError::InvalidQuantity);
        }
        output
            .num
            .checked_mul(request.create_num)
            .ok_or(CraftError::QuantityOverflow)?;
        inventory.consume_atomic(&materials)?;
        let batch_seconds = f64::from(drawing.need_time);
        self.entries.push_back(CraftQueueEntry {
            drawing_id: drawing.id,
            remaining_count: request.create_num,
            remaining_seconds: batch_seconds,
            batch_seconds,
            facility_id,
        });
        Ok(())
    }

    pub fn validate(&self, catalog: &CraftCatalog) -> Result<(), CraftError> {
        for entry in &self.entries {
            let drawing = catalog
                .drawing(entry.drawing_id)
                .ok_or(CraftError::UnknownDrawing(entry.drawing_id))?;
            if entry.remaining_count <= 0
                || entry.remaining_count > drawing.once_max_create
                || drawing.need_time <= 0
                || entry.batch_seconds != f64::from(drawing.need_time)
                || !entry.remaining_seconds.is_finite()
                || entry.remaining_seconds < 0.0
                || entry.remaining_seconds > entry.batch_seconds
            {
                return Err(CraftError::InvalidQueue);
            }
            catalog.output_for(drawing)?;
        }
        Ok(())
    }

    /// [`Self::advance_where`] with nothing held back.
    #[cfg(test)]
    pub fn advance(
        &mut self,
        catalog: &CraftCatalog,
        inventory: &mut ItemInventory,
        elapsed_seconds: f64,
    ) -> Result<Vec<ItemAmount>, CraftError> {
        self.advance_where(catalog, inventory, elapsed_seconds, |_| true)
    }

    /// Consumes a supplied simulation interval, preserving leftover time across FIFO items.
    /// An entry that `runs` refuses keeps its place and its time, and the next one is worked on.
    /// Grants and queue progress commit together; a failed interval changes neither.
    pub fn advance_where(
        &mut self,
        catalog: &CraftCatalog,
        inventory: &mut ItemInventory,
        elapsed_seconds: f64,
        runs: impl Fn(&CraftQueueEntry) -> bool,
    ) -> Result<Vec<ItemAmount>, CraftError> {
        if !elapsed_seconds.is_finite() || elapsed_seconds < 0.0 {
            return Err(CraftError::InvalidElapsed);
        }
        self.validate(catalog)?;
        if self.entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut next_queue = self.clone();
        let mut next_inventory = inventory.clone();
        let mut remaining_time = elapsed_seconds;
        let mut granted = Vec::new();
        while let Some(at) = next_queue.entries.iter().position(&runs) {
            let front = &mut next_queue.entries[at];
            if remaining_time < front.remaining_seconds {
                front.remaining_seconds -= remaining_time;
                break;
            }
            let drawing = catalog
                .drawing(front.drawing_id)
                .ok_or(CraftError::UnknownDrawing(front.drawing_id))?;
            let output = catalog.output_for(drawing)?;
            next_inventory.add(catalog, output.item_id, output.num)?;
            remaining_time -= front.remaining_seconds;
            front.remaining_count -= 1;
            granted.push(output);
            if front.remaining_count == 0 {
                next_queue.entries.remove(at);
            } else {
                front.remaining_seconds = front.batch_seconds;
            }
        }
        *self = next_queue;
        *inventory = next_inventory;
        Ok(granted)
    }
}

/// ScProduceMgr.GetCreateNeedTime attributes 80000/80001, and 80002 for childType 143.
/// This client estimate is separate from the BattleServer's raw DrawingCfg.needTime.
#[allow(dead_code)] // Native status modifiers are retained until their live attribute source is restored.
pub fn modified_create_seconds(
    old_time: f32,
    child_type: i32,
    proportional_reduction: f32,
    flat_reduction: f32,
    vehicle_reduction: f32,
) -> f32 {
    let reduction = proportional_reduction
        + if child_type == 143 {
            vehicle_reduction
        } else {
            0.0
        };
    ((1.0 - reduction).max(0.0) * old_time - flat_reduction).max(1.0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CraftError {
    UnknownItem(i32),
    /// The account owns the item, so no battle inventory takes it.
    AccountItem(i32),
    UnknownDrawing(i32),
    DuplicateItem(i32),
    InvalidQuantity,
    QuantityOverflow,
    InsufficientMaterials {
        item_id: i32,
        required: i32,
        available: i32,
    },
    LockedDrawing(i32),
    UnavailableInMode(i32),
    MissingWorkbench {
        kind: i32,
        level: i32,
    },
    MissingToolbox(i32),
    QueueFull,
    InvalidElapsed,
    InvalidQueue,
    Config(String),
}

impl fmt::Display for CraftError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownItem(id) => write!(formatter, "Unknown item {id}"),
            Self::AccountItem(id) => {
                write!(formatter, "Item {id} belongs to the account, not the battle bag")
            }
            Self::UnknownDrawing(id) => write!(formatter, "Unknown recipe {id}"),
            Self::DuplicateItem(id) => write!(formatter, "Duplicate inventory item {id}"),
            Self::InvalidQuantity => formatter.write_str("Invalid production quantity"),
            Self::QuantityOverflow => formatter.write_str("Item quantity exceeds its limit"),
            Self::InsufficientMaterials {
                item_id,
                required,
                available,
            } => {
                write!(
                    formatter,
                    "Item {item_id}: requires {required}, available {available}"
                )
            }
            Self::LockedDrawing(_) => formatter.write_str("Recipe has not been learned"),
            Self::UnavailableInMode(_) => formatter.write_str("Recipe is unavailable in this battle mode"),
            Self::MissingWorkbench { kind, level } => {
                write!(formatter, "Requires workbench type {kind}, level {level}")
            }
            Self::MissingToolbox(level) => write!(formatter, "Requires toolbox level {level}"),
            Self::QueueFull => formatter.write_str("Production queue is full"),
            Self::InvalidElapsed => formatter.write_str("Invalid production time step"),
            Self::InvalidQueue => formatter.write_str("Invalid production queue"),
            Self::Config(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for CraftError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    fn catalog() -> &'static CraftCatalog {
        static CATALOG: OnceLock<CraftCatalog> = OnceLock::new();
        CATALOG.get_or_init(|| CraftCatalog::load_default().unwrap())
    }

    fn inventory(amounts: &[(i32, i32)]) -> ItemInventory {
        ItemInventory::from_counts(catalog(), amounts.iter().copied()).unwrap()
    }

    fn request(drawing_id: i32, create_num: i32) -> CraftRequest {
        CraftRequest {
            drawing_id,
            create_num,
        }
    }

    #[test]
    fn complete_native_drawing_rows_roundtrip_and_join_item_catalog() {
        let catalog = catalog();
        // The 537 rows of cfg, the smelting recipes and the alloy.
        assert_eq!(catalog.drawings.len(), 542);
        assert!(catalog.items.len() > 16_000);
        let raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(resolve_assets_root().join("config/cfg.DrawingCfg.json"))
                .unwrap(),
        )
        .unwrap();
        for row in raw["records"].as_array().unwrap() {
            let drawing = catalog.drawing(row["id"].as_i64().unwrap() as i32).unwrap();
            assert_eq!(serde_json::to_value(drawing).unwrap(), *row);
            assert!(catalog.item(drawing.target_item_id).is_some());
            assert!(
                drawing
                    .material
                    .iter()
                    .all(|m| catalog.item(m.item_id).is_some())
            );
        }
        assert_eq!(
            catalog
                .drawings
                .values()
                .filter(|row| row.is_default)
                .count(),
            48
        );
    }

    #[test]
    fn smelting_recipes_follow_the_machine_rows() {
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Input {
            drop_id: i32,
            item_id: i32,
            need_time: i32,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Machine {
            id: i32,
            material_infos: Vec<Input>,
        }
        let directory = resolve_assets_root().join("config");
        let machines: Vec<Machine> = read_rows(&directory, "cfg.GNSSMaterialCfg.json").unwrap();
        let tables = crate::sim::tables::GameTables::shared();
        let rows = |machine: i32| -> Vec<(i32, i32, i32)> {
            let machine = machines.iter().find(|row| row.id == machine).unwrap();
            machine
                .material_infos
                .iter()
                .map(|input| {
                    let table = tables.drop_items.iter().find(|row| row.id == input.drop_id).unwrap();
                    assert_eq!((table.fix_drops.len(), table.fix_drops[0].value), (1, 1));
                    (input.item_id, table.fix_drops[0].id, input.need_time)
                })
                .collect()
        };
        let mut cfg = rows(FURNACE_FACILITY_KIND);
        // Of the refining device only what the furnace does not make.
        let refined: Vec<_> = rows(REFINER_FACILITY_KIND).into_iter().filter(|row| !cfg.contains(row)).collect();
        cfg.extend(refined);
        let ported: Vec<(i32, i32, i32)> = smelting_drawings()
            .iter()
            .map(|drawing| {
                (drawing.material[0].item_id, drawing.target_item_id, drawing.need_time)
            })
            .collect();
        assert_eq!(ported, cfg);
        // The client takes them with its config.
        assert_eq!(crate::config::load_small_configs_for_tests().drawing_cfgs.len(), 542);
    }

    #[test]
    fn native_stack_metadata_preserves_per_stack_sizes_without_total_caps() {
        let catalog = catalog();
        assert_eq!(catalog.stack_limit(50003).unwrap(), 1000);
        assert_eq!(catalog.stack_limit(55101).unwrap(), 10);
        assert_eq!(catalog.stack_limit(55001).unwrap(), 1);
        let mut bag = ItemInventory::default();
        bag.add(catalog, 55101, 21).unwrap();
        assert_eq!(bag.amount(55101), 21);
        assert_eq!(bag.amount(50003), 0);
    }

    #[test]
    fn native_axe_and_bandage_costs_complete_once_per_batch_in_fifo_order() {
        let catalog = catalog();
        let context = CraftContext::default();
        let mut bag = inventory(&[(50001, 150), (50006, 75), (50003, 5)]);
        let mut queue = CraftQueue::default();
        queue
            .enqueue(catalog, &mut bag, request(57089, 2), &context)
            .unwrap();
        queue
            .enqueue(catalog, &mut bag, request(57100, 1), &context)
            .unwrap();
        assert_eq!(bag.amount(50001), 50);
        assert_eq!(bag.amount(50006), 25);
        assert_eq!(bag.amount(50003), 0);
        assert_eq!(queue.entries[0].batch_seconds, 8.0);
        assert_eq!(queue.entries[1].batch_seconds, 1.0);
        assert!(queue.advance(catalog, &mut bag, 7.0).unwrap().is_empty());
        assert_eq!(bag.amount(55001), 0);
        assert_eq!(
            queue.advance(catalog, &mut bag, 1.0).unwrap(),
            vec![ItemAmount {
                item_id: 55001,
                num: 1
            }]
        );
        assert_eq!(queue.entries[0].remaining_count, 1);
        assert_eq!(
            queue.advance(catalog, &mut bag, 9.0).unwrap(),
            vec![
                ItemAmount {
                    item_id: 55001,
                    num: 1
                },
                ItemAmount {
                    item_id: 55101,
                    num: 1
                },
            ]
        );
        assert_eq!(bag.amount(55001), 2);
        assert_eq!(bag.amount(55101), 1);
        assert!(queue.entries.is_empty());
        assert!(queue.advance(catalog, &mut bag, 100.0).unwrap().is_empty());
        assert_eq!(bag.amount(55001), 2);
    }

    #[test]
    fn ammo_uses_native_workbench_and_five_item_product_batch() {
        let catalog = catalog();
        let mut bag = inventory(&[(50008, 20), (50017, 10)]);
        let initial = bag.clone();
        let mut queue = CraftQueue::default();
        let mut context = CraftContext::default();
        assert_eq!(
            queue.enqueue(catalog, &mut bag, request(57021, 2), &context),
            Err(CraftError::MissingWorkbench { kind: 1, level: 2 })
        );
        assert_eq!(bag, initial);
        context.workbenches.push(WorkbenchAccess {
            facility_id: 42,
            kind: 1,
            level: 1,
        });
        assert!(
            queue
                .enqueue(catalog, &mut bag, request(57021, 2), &context)
                .is_err()
        );
        context.workbenches[0].level = 2;
        queue
            .enqueue(catalog, &mut bag, request(57021, 2), &context)
            .unwrap();
        assert_eq!(queue.entries[0].facility_id, 42);
        assert_eq!(bag.amount(50008), 0);
        assert_eq!(bag.amount(50017), 0);
        queue.advance(catalog, &mut bag, 1.0).unwrap();
        assert_eq!(bag.amount(53202), 5);
        queue.advance(catalog, &mut bag, 1.0).unwrap();
        assert_eq!(bag.amount(53202), 10);
    }

    #[test]
    fn invalid_requests_locked_drawings_and_shortages_do_not_mutate() {
        let catalog = catalog();
        let context = CraftContext::default();
        let mut bag = inventory(&[(50001, 49), (50006, 25), (50003, 10)]);
        let initial = bag.clone();
        let mut queue = CraftQueue::default();
        for requested in [
            request(1, 1),
            request(57100, 0),
            request(57100, -1),
            request(57100, 1000),
            request(57006, 1),
            request(57089, 1),
        ] {
            assert!(
                queue
                    .enqueue(catalog, &mut bag, requested, &context)
                    .is_err()
            );
            assert_eq!(bag, initial);
            assert!(queue.entries.is_empty());
        }
        assert_eq!(
            queue.enqueue(catalog, &mut bag, request(57089, 1), &context),
            Err(CraftError::InsufficientMaterials {
                item_id: 50001,
                required: 50,
                available: 49
            })
        );
    }

    #[test]
    fn atomic_inventory_combines_duplicate_requirements_and_rejects_overflow() {
        let catalog = catalog();
        let mut bag = inventory(&[(50001, 60)]);
        let initial = bag.clone();
        assert!(
            bag.consume_atomic(&[
                ItemAmount {
                    item_id: 50001,
                    num: 40
                },
                ItemAmount {
                    item_id: 50001,
                    num: 30
                },
            ])
            .is_err()
        );
        assert_eq!(bag, initial);
        bag.add(catalog, 50003, i32::MAX).unwrap();
        let initial = bag.clone();
        assert_eq!(
            bag.add_atomic(
                catalog,
                &[
                    ItemAmount {
                        item_id: 50001,
                        num: 1
                    },
                    ItemAmount {
                        item_id: 50003,
                        num: 1
                    },
                ]
            ),
            Err(CraftError::QuantityOverflow)
        );
        assert_eq!(bag, initial);
        assert!(bag.consume_atomic(&[]).is_ok());
        assert!(bag.add_atomic(catalog, &[]).is_ok());
        for num in [0, -1] {
            assert!(bag.add(catalog, 50001, num).is_err());
            assert!(
                bag.consume_atomic(&[ItemAmount {
                    item_id: 50001,
                    num
                }])
                .is_err()
            );
        }
        assert!(ItemInventory::from_counts(catalog, [(50001, 1), (50001, 2)]).is_err());
    }

    #[test]
    fn no_account_item_enters_an_inventory_by_any_of_its_writers() {
        let catalog = catalog();
        let account: Vec<i32> = catalog
            .items
            .keys()
            .copied()
            .filter(|&id| catalog.is_account_item(id))
            .collect();
        assert!(account.len() > 13_000);
        let mut bag = inventory(&[(50001, 5)]);
        let before = bag.clone();
        for id in account {
            let refused = Err(CraftError::AccountItem(id));
            assert_eq!(bag.add(catalog, id, 1), refused);
            // Nothing of a mixed grant goes in.
            let mixed = [ItemAmount { item_id: 50001, num: 1 }, ItemAmount { item_id: id, num: 1 }];
            assert_eq!(bag.add_atomic(catalog, &mixed), refused);
            assert_eq!(
                ItemInventory::from_counts(catalog, [(id, 1)]).map(|_| ()),
                refused
            );
        }
        assert_eq!(bag, before);
    }

    /// The server reads the tables itself and the client hands over its own; both
    /// must split the items the same way, and leave out nothing the depot takes.
    #[test]
    fn the_account_rule_is_one_on_both_sides_and_covers_the_depot() {
        let catalog = catalog();
        let configs = crate::config::load_item_configs_for_tests();
        assert_eq!(catalog.account_items, account_item_ids(&configs));
        for item in &configs.item_cfgs {
            if crate::store_mgr::StoreMgr::is_depot_item(item.id, &configs) {
                assert!(catalog.is_account_item(item.id), "depot item {}", item.id);
            }
        }
        // Gold, a horn, a price of the lobby shop, an avatar, a pass box.
        for id in [1, 6, 70035, 900_000_000, 31101] {
            assert!(catalog.is_account_item(id), "account item {id}");
        }
        let vouchers = configs.item_cfgs.iter().filter(|item| item.name.contains("兑换券"));
        assert!(vouchers.clone().count() >= LOBBY_VOUCHER_IDS.len());
        for item in vouchers {
            assert!(catalog.is_account_item(item.id), "voucher {}", item.id);
        }
        // The defibrillators, wood, ammunition, a bandage, a craftable vehicle, and
        // exchange prices that a match gives or takes: an egg coin, a Christmas
        // gift, a badge, a windmill and a birthday cake.
        for id in [8, 99, 50001, 53202, 55101, 86001, 70059, 70380, 50097, 56010, 58025] {
            assert!(catalog.item(id).is_some(), "ItemCfg row {id}");
            assert!(!catalog.is_account_item(id), "battle item {id}");
        }
        for drawing in catalog.drawings.values() {
            for material in &drawing.material {
                assert!(!catalog.is_account_item(material.item_id), "drawing {}", drawing.id);
            }
        }
        // Eight decorations of the newer tables are depot goods: no battle makes them.
        let account_drawings: Vec<i32> =
            catalog.drawings.values().filter(|d| catalog.makes_account_item(d)).map(|d| d.id).collect();
        assert_eq!(account_drawings, [56515, 56516, 56523, 56529, 56547, 56548, 57797, 57862]);
    }

    #[test]
    fn a_drawing_of_an_account_item_takes_no_material() {
        let catalog = catalog();
        let drawing = catalog.drawing(56515).unwrap();
        let held: Vec<_> = drawing.material.iter().map(|material| (material.item_id, material.num)).collect();
        let mut bag = inventory(&held);
        let before = bag.clone();
        let mut context = CraftContext { toolbox_level: 3, ..Default::default() };
        context.learned_drawings.insert(drawing.id);
        context.workbenches.push(WorkbenchAccess { facility_id: 1, kind: drawing.need_workbench, level: 3 });
        let mut queue = CraftQueue::default();
        let refused = queue.enqueue(catalog, &mut bag, request(drawing.id, 1), &context);
        assert_eq!(refused, Err(CraftError::AccountItem(drawing.target_item_id)));
        assert!(queue.entries.is_empty());
        assert_eq!(bag, before);
    }

    #[test]
    fn the_wipe_medal_enters_a_battle_bag() {
        let catalog = catalog();
        let mut bag = ItemInventory::default();
        bag.add(catalog, WIPE_MEDAL_ID, 2).unwrap();
        assert_eq!(bag.amount(WIPE_MEDAL_ID), 2);
    }

    #[test]
    fn event_tokens_buy_only_account_goods_and_are_refused() {
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Reward {
            reward_id: i32,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Offer {
            need_item_and_num: BTreeMap<String, i32>,
            reward_info: Vec<Reward>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Exchange {
            exchange_info: BTreeMap<String, Offer>,
        }
        let directory = resolve_assets_root().join("config");
        let rows: Vec<Exchange> = read_rows(&directory, "cfg.ExchangeItemCfg.json").unwrap();
        let catalog = catalog();
        for token in EVENT_TOKEN_IDS {
            assert!(catalog.item(token).is_some(), "ItemCfg row {token}");
            assert!(catalog.is_account_item(token), "token {token}");
            let rewards: Vec<i32> = rows
                .iter()
                .flat_map(|row| row.exchange_info.values())
                .filter(|offer| offer.need_item_and_num.contains_key(&token.to_string()))
                .flat_map(|offer| offer.reward_info.iter().map(|reward| reward.reward_id))
                .collect();
            assert!(!rewards.is_empty(), "no price {token}");
            for reward in rewards {
                assert!(catalog.is_account_item(reward), "token {token} buys {reward}");
            }
        }
        // Prices that stay: copper ore, egg coins that plants give, and the tokens
        // that a battle or base shop takes.
        for id in [70074, 70059, 70380, 50097, 56010, 56020, 56032, 70357, 58025] {
            assert!(!catalog.is_account_item(id), "battle item {id}");
        }
    }

    #[test]
    fn lock_predicate_uses_mode_defaults_and_learning_without_role_level_gate() {
        let catalog = catalog();
        let drawing = catalog.drawing(57008).unwrap();
        let mut context = CraftContext::default();
        assert!(context.is_locked(drawing));
        context.mode = CraftMode::Firepower;
        assert!(!context.is_locked(drawing));
        context.mode = CraftMode::Island;
        context.learned_drawings.insert(drawing.id);
        assert!(!context.is_locked(drawing));
        let mut drawing = catalog.drawing(57100).unwrap().clone();
        drawing.level_limit = i32::MAX;
        assert!(!context.is_locked(&drawing));
        for mode in [CraftMode::Civilization, CraftMode::Nostalgia] {
            context.mode = mode;
            assert!(!context.is_locked(&drawing));
        }
    }

    #[test]
    fn queue_guard_permits_fifth_entry_and_rejects_sixth_without_charging() {
        let catalog = catalog();
        let context = CraftContext {
            queue_limit: 5,
            ..CraftContext::default()
        };
        let mut bag = inventory(&[(50003, 30)]);
        let mut queue = CraftQueue::default();
        for _ in 0..5 {
            queue
                .enqueue(catalog, &mut bag, request(57100, 1), &context)
                .unwrap();
        }
        let before = bag.clone();
        assert_eq!(
            queue.enqueue(catalog, &mut bag, request(57100, 1), &context),
            Err(CraftError::QueueFull)
        );
        assert_eq!(bag, before);
        assert_eq!(queue.entries.len(), 5);
        queue.advance(catalog, &mut bag, 5.0).unwrap();
        assert_eq!(bag.amount(55101), 5);
    }

    #[test]
    fn invalid_or_overflowing_queue_interval_is_atomic() {
        let catalog = catalog();
        let mut bag = inventory(&[(50003, 5), (55101, i32::MAX)]);
        let mut queue = CraftQueue::default();
        queue
            .enqueue(
                catalog,
                &mut bag,
                request(57100, 1),
                &CraftContext::default(),
            )
            .unwrap();
        let before_bag = bag.clone();
        let before_queue = queue.clone();
        for elapsed in [1.0, -1.0, f64::INFINITY, f64::NAN] {
            assert!(queue.advance(catalog, &mut bag, elapsed).is_err());
            assert_eq!(bag, before_bag);
            assert_eq!(queue, before_queue);
        }
        queue.entries[0].batch_seconds = 0.5;
        let malformed = queue.clone();
        assert!(queue.advance(catalog, &mut bag, 1.0).is_err());
        assert_eq!(queue, malformed);
        assert_eq!(bag, before_bag);
    }

    #[test]
    fn client_time_estimate_applies_native_attributes_and_one_second_floor() {
        assert_eq!(modified_create_seconds(8.0, 82, 0.25, 1.0, 0.5), 5.0);
        assert_eq!(modified_create_seconds(8.0, 143, 0.25, 1.0, 0.5), 1.0);
        assert_eq!(modified_create_seconds(8.0, 143, 2.0, 0.0, 0.0), 1.0);
    }
}
