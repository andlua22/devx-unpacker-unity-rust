//! Native slot-based `BagMgr` runtime matching APK `BagMgr` & `BagPage` semantics in pure Bevy `0.20.1`.
//!
//! Manages 36 main backpack cells, 6 safe-box (`coffer`) cells, 7 quick-use bar slots, and
//! 9 equipment/fashion/optic slots (`tou`, `shangyi`, `xiazhuang`, `xiezi`, `chenyi`, `kuzi`,
//! `slot2`, `slot3`, `optic/slot4`), reconciled continuously against `NetClientState::inventory`.

use std::collections::BTreeMap;

use bevy::prelude::*;

use crate::config::{GameConfigs, ItemCfgEntry};
use crate::crafting::CraftCatalog;
use crate::net::protocol::{BagAction, NetItemRow, SAFE_BOX_CELLS};
use crate::net::transport::NetClientState;
use crate::sim::gear::ARMOUR_SLOTS;
use crate::states::AppState;

pub const DEFAULT_BAG_CAPACITY: usize = 36;
pub const DEFAULT_COFFER_CAPACITY: usize = 6;
pub const QUICK_USE_COUNT: usize = 7;
pub const STARTER_HAND_ITEMS: [i32; 4] = [52001, 51011, 51015, STONE_AXE_ID];
/// Every new player has a stone axe, and so does one who comes back from death, in every mode.
pub const STONE_AXE_ID: i32 = 55001;
pub const EQUIP_SLOT_COUNT: usize = 9;
/// `cfg.Strings`: "the safe box is full" and "{0} cannot be put into the safe box".
pub const SAFE_FULL_STRING: i32 = 1969;
pub const SAFE_REFUSES_STRING: i32 = 1985;

/// Storage zone targeted by a [`BagSelection`] or click action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BagZone {
    Bag,
    Coffer,
    QuickUse,
    Equip,
}

/// Active selected cell inside `m_bag_page`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BagSelection {
    pub zone: BagZone,
    pub index: usize,
}

/// Single runtime inventory slot record mirroring APK `BagItem`.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub struct BagItem {
    pub ins_id: u64,
    pub item_id: i32,
    pub num: i32,
    pub durability: f32,
    pub max_durability: f32,
    pub ammo_in_mag: u16,
    pub is_binding: bool,
}

/// Outcome reported when activating/using an item in [`BagMgr::use_selected`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BagUseOutcome {
    Healed { item_id: i32 },
    LearnedDrawing { drawing_id: i32 },
    Consumed { item_id: i32 },
    /// A seed or the super ore detector, which the server uses on the spot and answers
    /// with a notice.
    UsedInWorld { item_id: i32 },
    EquippedOptic { item_id: i32 },
    EquippedGun { item_id: i32, slot: usize },
}

/// Authoritative client-side slot manager mirroring APK `BagMgr`.
#[derive(Resource, Debug, Clone)]
pub struct BagMgr {
    pub bag_capacity: usize,
    pub coffer_capacity: usize,
    pub next_ins_id: u64,
    pub bag_slots: Vec<Option<BagItem>>,
    pub coffer_slots: Vec<Option<BagItem>>,
    pub quick_use_slots: [Option<BagItem>; QUICK_USE_COUNT],
    pub equip_slots: [Option<BagItem>; EQUIP_SLOT_COUNT],
    pub selected: Option<BagSelection>,
    pub show_fashion: bool,
    pub coffer_expanded: bool,
    pub armor_defense: f32,
    pub radiation_resist: f32,
    pub max_hp_bonus: i32,
    pub equipped_optic_id: Option<i32>,
    last_inventory_snapshot: BTreeMap<i32, i32>,
    /// Slot, item and count of the last discard, until that item next goes down.
    discarded_from: Option<(BagSelection, i32, i32)>,
    /// Set when the server has taken a discarded stack, until the HUD says so.
    pub discard_confirmed: bool,
    /// The worn armour and safe box last taken from the server.
    server_gear: Option<([i32; EQUIP_SLOT_COUNT], [NetItemRow; SAFE_BOX_CELLS])>,
}

impl Default for BagMgr {
    fn default() -> Self {
        Self {
            bag_capacity: DEFAULT_BAG_CAPACITY,
            coffer_capacity: DEFAULT_COFFER_CAPACITY,
            next_ins_id: 1,
            bag_slots: vec![None; DEFAULT_BAG_CAPACITY],
            coffer_slots: vec![None; DEFAULT_COFFER_CAPACITY],
            quick_use_slots: std::array::from_fn(|_| None),
            equip_slots: std::array::from_fn(|_| None),
            selected: None,
            show_fashion: false,
            coffer_expanded: true,
            armor_defense: 0.0,
            radiation_resist: 0.0,
            max_hp_bonus: 0,
            equipped_optic_id: None,
            last_inventory_snapshot: BTreeMap::new(),
            discarded_from: None,
            discard_confirmed: false,
            server_gear: None,
        }
    }
}

/// Registers [`BagMgr`] and synchronizes bag slots with replicated UDP `InventorySnapshot`s.
pub struct BagMgrPlugin;

impl Plugin for BagMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BagMgr>()
            .add_systems(OnEnter(AppState::LoadingScene), reset_bag_mgr_system)
            .add_systems(
                Update,
                sync_bag_mgr_with_net_inventory.before(crate::ingame::InGameSimSet::Input).run_if(in_state(AppState::InGame)),
            );
    }
}

fn reset_bag_mgr_system(mut bag: ResMut<BagMgr>) {
    *bag = BagMgr::default();
}

fn sync_bag_mgr_with_net_inventory(
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    mut bag: ResMut<BagMgr>,
    mut survival_opt: Option<ResMut<crate::survival::SurvivalSessionState>>,
) {
    let gear = client.progress.as_ref().map(|progress| (progress.equipped, progress.safe_box));
    let moved = client.inventory != bag.last_inventory_snapshot;
    if moved {
        bag.sync_from_inventory(&client.inventory, &configs);
    }
    // Once per change, so that a piece just put on is not taken off before the answer.
    if let Some((equipped, safe_box)) = gear
        && (moved || bag.server_gear != gear)
    {
        bag.server_gear = gear;
        bag.apply_server_gear(&equipped, &safe_box, &configs);
    }
    if let Some(ref mut surv) = survival_opt {
        for i in 0..7 {
            let slotted = bag.quick_use_slots[i].as_ref().map(|it| it.item_id);
            surv.quick_slot_items[i] = slotted;
        }
    }
}

impl BagMgr {
    /// Returns optic zoom magnification (`1.0` when none/unmagnified).
    pub fn optic_magnification(item_id: i32) -> f32 {
        match item_id {
            53601 => 1.5, // Red Dot Sight
            53604 => 2.0, // 2x Scope
            53602 | 53605 => 4.0, // 4x Scope
            53606 => 6.0, // Precision / Thermal Scope
            53603 => 8.0, // 8x Scope
            _ => 1.0,
        }
    }

    pub fn active_scope_label(&self) -> &'static str {
        self.equipped_optic_id.and_then(crate::optics::Optic::attachment).map_or("OPTIC", crate::optics::Optic::label)
    }

    pub fn stack_limit_for(item_id: i32, configs: &GameConfigs) -> i32 {
        configs
            .item_cfgs
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| {
                if i.is_pile_able || i.max_pile_num > 1 {
                    i.max_pile_num.clamp(1, 999)
                } else {
                    1
                }
            })
            .unwrap_or(1)
    }

    pub fn max_durability_for(item_id: i32, configs: &GameConfigs) -> f32 {
        configs
            .item_cfgs
            .iter()
            .find(|i| i.id == item_id)
            .map(|i| i.durability.max(0) as f32)
            .unwrap_or(0.0)
    }

    /// Maps an equippable item to one of the 9 native `m_equipments` slots: armour by
    /// `cfg.EquipCfg.cellIndex`, as the server has it, and a sight to slot 8.
    pub fn equip_slot_for_item(item_id: i32, configs: &GameConfigs) -> Option<usize> {
        let item_cfg = configs.item_cfgs.iter().find(|i| i.id == item_id);
        if (53601..=53699).contains(&item_id)
            || item_cfg.is_some_and(|i| i.child_type == 14 && (53600..53700).contains(&i.id))
        {
            return Some(8); // Optic / precision attachment slot (`4`)
        }
        let eq = configs.equip_cfgs.iter().find(|e| e.id == item_id)?;
        usize::try_from(eq.cell_index).ok().filter(|&slot| slot < ARMOUR_SLOTS)
    }

    /// What is worn in the armour slots, 0 = empty.
    pub fn worn_armour(&self) -> [i32; ARMOUR_SLOTS] {
        std::array::from_fn(|slot| self.equip_slots[slot].as_ref().map_or(0, |item| item.item_id))
    }

    /// The safe box and the worn armour are the server's: shows what it has.
    pub fn apply_server_gear(
        &mut self,
        equipped: &[i32; EQUIP_SLOT_COUNT],
        safe_box: &[NetItemRow; SAFE_BOX_CELLS],
        configs: &GameConfigs,
    ) {
        for (cell, row) in safe_box.iter().enumerate() {
            let want = (row.item_id != 0).then_some((row.item_id, row.amount));
            if self.coffer_slots[cell].as_ref().map(|item| (item.item_id, item.num)) != want {
                self.coffer_slots[cell] = want.map(|(id, num)| self.make_item(id, num, configs));
            }
        }
        for (slot, &worn) in equipped.iter().enumerate().take(ARMOUR_SLOTS) {
            if self.equip_slots[slot].as_ref().map_or(0, |item| item.item_id) == worn {
                continue;
            }
            if let Some(old) = self.equip_slots[slot].take()
                && !self.insert_into_bag(old.clone(), configs)
            {
                self.equip_slots[slot] = Some(old);
                continue;
            }
            if worn != 0
                && let Some(from) = self
                    .bag_slots
                    .iter_mut()
                    .chain(self.quick_use_slots.iter_mut())
                    .find(|held| held.as_ref().is_some_and(|item| item.item_id == worn))
            {
                self.equip_slots[slot] = from.take();
            }
        }
        if self.selected.is_some_and(|sel| self.slot(sel).is_none()) {
            self.selected = None;
        }
        self.recompute_stats(configs);
    }

    /// The request that moves the selected stack into the safe box or out of it
    /// (`OnClickToCofferBar`), as (item, action, `param_b`, `arg`); the server does the move.
    /// `Err` is the `cfg.Strings` line that says why not.
    pub fn safe_box_request(&self, configs: &GameConfigs) -> Result<(i32, BagAction, u8, i32), i32> {
        let Some((sel, item)) = self.selected.and_then(|sel| Some((sel, self.slot(sel)?))) else {
            return Err(0);
        };
        match sel.zone {
            BagZone::Coffer => Ok((item.item_id, BagAction::TakeSafe, sel.index as u8 + 1, 0)),
            BagZone::Bag | BagZone::QuickUse => {
                let can_safe = configs.item_cfgs.iter().any(|row| row.id == item.item_id && row.can_safe);
                if !can_safe {
                    return Err(SAFE_REFUSES_STRING);
                }
                let limit = Self::stack_limit_for(item.item_id, configs);
                let room = self.coffer_slots.iter().take(SAFE_BOX_CELLS).any(|cell| {
                    cell.as_ref().is_none_or(|held| held.item_id == item.item_id && held.num < limit)
                });
                if !room {
                    return Err(SAFE_FULL_STRING);
                }
                Ok((item.item_id, BagAction::StoreSafe, 0, item.num))
            }
            BagZone::Equip => Err(SAFE_REFUSES_STRING),
        }
    }

    /// Total count owned across Bag + Coffer + QuickUse + Equip.
    pub fn get_item_num(&self, item_id: i32) -> i32 {
        self.all_slots_iter()
            .flatten()
            .filter(|s| s.item_id == item_id)
            .map(|s| s.num)
            .sum()
    }

    pub fn used_slot_count(&self) -> usize {
        self.bag_slots.iter().filter(|s| s.is_some()).count()
    }

    pub fn fill_ratio_pct(&self) -> u8 {
        if self.bag_capacity == 0 {
            return 0;
        }
        ((self.used_slot_count() as f32 / self.bag_capacity as f32) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8
    }

    fn carried_slots(&self) -> impl Iterator<Item = &Option<BagItem>> {
        self.bag_slots.iter().chain(self.quick_use_slots.iter()).chain(self.equip_slots.iter())
    }

    fn all_slots_iter(&self) -> impl Iterator<Item = &Option<BagItem>> {
        self.bag_slots
            .iter()
            .chain(self.coffer_slots.iter())
            .chain(self.quick_use_slots.iter())
            .chain(self.equip_slots.iter())
    }

    pub fn slot(&self, sel: BagSelection) -> Option<&BagItem> {
        match sel.zone {
            BagZone::Bag => self.bag_slots.get(sel.index).and_then(Option::as_ref),
            BagZone::Coffer => self.coffer_slots.get(sel.index).and_then(Option::as_ref),
            BagZone::QuickUse => self.quick_use_slots.get(sel.index).and_then(Option::as_ref),
            BagZone::Equip => self.equip_slots.get(sel.index).and_then(Option::as_ref),
        }
    }

    fn slot_mut(&mut self, sel: BagSelection) -> Option<&mut Option<BagItem>> {
        match sel.zone {
            BagZone::Bag => self.bag_slots.get_mut(sel.index),
            BagZone::Coffer => self.coffer_slots.get_mut(sel.index),
            BagZone::QuickUse => self.quick_use_slots.get_mut(sel.index),
            BagZone::Equip => self.equip_slots.get_mut(sel.index),
        }
    }

    /// Takes up to `to_remove` items out of one slot.
    fn take_from(slot: &mut Option<BagItem>, to_remove: &mut i32) {
        let Some(item) = slot else { return };
        let taken = item.num.min(*to_remove);
        item.num -= taken;
        *to_remove -= taken;
        if item.num <= 0 {
            *slot = None;
        }
    }

    fn make_item(&mut self, item_id: i32, num: i32, configs: &GameConfigs) -> BagItem {
        let ins_id = self.next_ins_id;
        self.next_ins_id = self.next_ins_id.wrapping_add(1).max(1);
        let max_dur = Self::max_durability_for(item_id, configs);
        BagItem {
            ins_id,
            item_id,
            num,
            durability: max_dur,
            max_durability: max_dur,
            ammo_in_mag: 0,
            is_binding: false,
        }
    }

    /// Reconciles slot totals against authoritative `NetClientState::inventory` while keeping
    /// existing slot layout, splits, quickbar pins, coffer items, and equipped items intact.
    pub fn sync_from_inventory(&mut self, inventory: &BTreeMap<i32, i32>, configs: &GameConfigs) {
        let first_snapshot = self.last_inventory_snapshot.is_empty();
        self.last_inventory_snapshot = inventory.clone();

        // The safe box is not in the inventory: `apply_server_gear` fills it.
        let mut present_totals: BTreeMap<i32, i32> = BTreeMap::new();
        for slot in self.carried_slots().flatten() {
            *present_totals.entry(slot.item_id).or_default() += slot.num;
        }

        // Remove shortages from Bag -> QuickUse -> Equip so user pins persist as long as owned.
        for (&item_id, &have) in &present_totals {
            let want = inventory.get(&item_id).copied().unwrap_or(0).max(0);
            if have > want {
                let mut to_remove = have - want;
                if let Some((sel, marked, qty)) = self.discarded_from
                    && marked == item_id
                {
                    self.discarded_from = None;
                    // Any other amount is a different spend: the server refused the discard.
                    if qty == to_remove
                        && let Some(slot_opt) = self.slot_mut(sel)
                        && slot_opt.as_ref().is_some_and(|it| it.item_id == item_id)
                    {
                        Self::take_from(slot_opt, &mut to_remove);
                        self.discard_confirmed = true;
                    }
                }
                for slot_opt in self
                    .bag_slots
                    .iter_mut()
                    .rev()
                    .chain(self.quick_use_slots.iter_mut().rev())
                    .chain(self.equip_slots.iter_mut().rev())
                {
                    if to_remove <= 0 {
                        break;
                    }
                    if slot_opt.as_ref().is_some_and(|it| it.item_id == item_id) {
                        Self::take_from(slot_opt, &mut to_remove);
                    }
                }
            }
        }

        // Add net surpluses into matching partial stacks first, then empty Bag slots.
        for (&item_id, &want) in inventory {
            if want <= 0 {
                continue;
            }
            let have: i32 = self
                .carried_slots()
                .flatten()
                .filter(|s| s.item_id == item_id)
                .map(|s| s.num)
                .sum();
            if want > have {
                let mut to_add = want - have;
                let max_stack = Self::stack_limit_for(item_id, configs);
                for slot_opt in self
                    .bag_slots
                    .iter_mut()
                    .chain(self.quick_use_slots.iter_mut())
                {
                    if to_add <= 0 {
                        break;
                    }
                    if let Some(item) = slot_opt
                        && item.item_id == item_id
                        && item.num < max_stack
                    {
                        let add_here = to_add.min(max_stack - item.num);
                        item.num += add_here;
                        to_add -= add_here;
                    }
                }
                while to_add > 0 {
                    let add_here = to_add.min(max_stack);
                    if let Some(empty_idx) = self.bag_slots.iter().position(Option::is_none) {
                        self.bag_slots[empty_idx] = Some(self.make_item(item_id, add_here, configs));
                        to_add -= add_here;
                    } else {
                        // Overflow merges onto any existing matching bag stack rather than dropping items.
                        if let Some(slot) = self
                            .bag_slots
                            .iter_mut()
                            .flatten()
                            .find(|it| it.item_id == item_id)
                        {
                            slot.num += to_add;
                        }
                        break;
                    }
                }
            }
        }

        if first_snapshot {
            for (index, id) in STARTER_HAND_ITEMS.into_iter().enumerate() {
                if self.quick_use_slots[index].is_none()
                    && let Some(slot) = self.bag_slots.iter_mut().find(|slot| slot.as_ref().is_some_and(|it| it.item_id == id)) {
                    self.quick_use_slots[index] = slot.take();
                }
            }
        }
        if let Some(sel) = self.selected
            && self.slot(sel).is_none()
        {
            self.selected = None;
        }
        self.recompute_stats(configs);
    }

    pub fn recompute_stats(&mut self, configs: &GameConfigs) {
        let mut defense = 0.0_f32;
        let mut rad = 0.0_f32;
        for item in self.equip_slots.iter().flatten() {
            if let Some(eq) = configs.equip_cfgs.iter().find(|e| e.id == item.item_id) {
                if let Some(&arm) = eq.props.first() {
                    defense += arm;
                }
                rad += eq.radiation_armor.max(0) as f32;
            }
        }
        self.armor_defense = defense;
        self.radiation_resist = rad;
        self.max_hp_bonus = (defense * 0.5).round() as i32;
        self.equipped_optic_id = self.equip_slots[8].as_ref().map(|it| it.item_id);
    }

    /// Inserts a stack into the first empty bag slot (merging into partial stacks when allowed).
    fn insert_into_bag(&mut self, item: BagItem, configs: &GameConfigs) -> bool {
        let mut remaining = item.num;
        let max_stack = Self::stack_limit_for(item.item_id, configs);
        for slot in self.bag_slots.iter_mut().flatten() {
            if slot.item_id == item.item_id && slot.num < max_stack {
                let take = remaining.min(max_stack - slot.num);
                slot.num += take;
                remaining -= take;
                if remaining <= 0 {
                    return true;
                }
            }
        }
        if let Some(empty) = self.bag_slots.iter_mut().find(|s| s.is_none()) {
            let mut placed = item;
            placed.num = remaining;
            *empty = Some(placed);
            return true;
        }
        false
    }

    /// Splits the selected stack in half into a free bag slot (`OnClickSplit`).
    /// The record with this instance id, wherever it lies.
    pub fn item_by_ins(&self, ins_id: u64) -> Option<&BagItem> {
        self.all_slots_iter()
            .flatten()
            .find(|item| item.ins_id == ins_id)
    }

    /// `BagMgr.BreakItem`: moves `count` of a Bag stack into a free Bag slot.
    /// The server holds counts by item id, so the split is the client's layout.
    pub fn split(&mut self, ins_id: u64, count: i32, configs: &GameConfigs) -> bool {
        let Some(index) = self
            .bag_slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|item| item.ins_id == ins_id))
        else {
            return false;
        };
        let Some(empty) = self.bag_slots.iter().position(Option::is_none) else {
            return false;
        };
        let Some(item) = self.bag_slots[index]
            .as_mut()
            .filter(|item| count >= 1 && count < item.num)
        else {
            return false;
        };
        item.num -= count;
        let item_id = item.item_id;
        self.bag_slots[empty] = Some(self.make_item(item_id, count, configs));
        true
    }

    /// Merges partial stacks of identical items across Bag slots (`OnClickCombination`).
    pub fn combine_stacks(&mut self, configs: &GameConfigs) -> usize {
        let mut merged = 0_usize;
        for i in 0..self.bag_slots.len() {
            let Some(ref mut a) = self.bag_slots[i] else {
                continue;
            };
            let max_stack = Self::stack_limit_for(a.item_id, configs);
            let item_id = a.item_id;
            if a.num >= max_stack {
                continue;
            }
            for j in (i + 1)..self.bag_slots.len() {
                let Some(b_num) = self.bag_slots[j]
                    .as_ref()
                    .filter(|b| b.item_id == item_id && b.num > 0)
                    .map(|b| b.num)
                else {
                    continue;
                };
                let need = max_stack - self.bag_slots[i].as_ref().map_or(max_stack, |x| x.num);
                if need <= 0 {
                    break;
                }
                let take = b_num.min(need);
                if let Some(ref mut a_mut) = self.bag_slots[i] {
                    a_mut.num += take;
                }
                if take >= b_num {
                    self.bag_slots[j] = None;
                } else if let Some(ref mut b_mut) = self.bag_slots[j] {
                    b_mut.num -= take;
                }
                merged += 1;
            }
        }
        merged
    }

    /// Moves selected item into the next open quick-use hotbar slot (`OnClickToShortBar`).
    pub fn move_to_quickbar(&mut self, preferred_idx: Option<usize>) -> bool {
        let Some(sel) = self.selected else {
            return false;
        };
        if sel.zone == BagZone::QuickUse {
            return false;
        }
        let target_idx = preferred_idx
            .filter(|&i| i < QUICK_USE_COUNT && self.quick_use_slots[i].is_none())
            .or_else(|| self.quick_use_slots.iter().position(Option::is_none));
        let Some(q_idx) = target_idx else {
            return false;
        };
        let Some(taken) = self.slot_mut(sel).and_then(Option::take) else {
            return false;
        };
        self.quick_use_slots[q_idx] = Some(taken);
        self.selected = Some(BagSelection {
            zone: BagZone::QuickUse,
            index: q_idx,
        });
        true
    }

    /// Removes selected quick-use item back into the main bag (`OnClickOutShortBar`).
    pub fn remove_from_quickbar(&mut self, configs: &GameConfigs) -> bool {
        let Some(sel) = self.selected else {
            return false;
        };
        if sel.zone != BagZone::QuickUse {
            return false;
        }
        let Some(taken) = self
            .quick_use_slots
            .get_mut(sel.index)
            .and_then(Option::take)
        else {
            return false;
        };
        if self.insert_into_bag(taken.clone(), configs) {
            self.selected = None;
            true
        } else {
            self.quick_use_slots[sel.index] = Some(taken);
            false
        }
    }

    /// Equips selected item (or unequips if already in [`BagZone::Equip`]).
    pub fn equip_or_unequip_selected(
        &mut self,
        configs: &GameConfigs,
    ) -> Result<Option<i32>, String> {
        let Some(sel) = self.selected else {
            return Err("Select an item first".to_owned());
        };
        if sel.zone == BagZone::Equip {
            let Some(item) = self.equip_slots[sel.index].take() else {
                return Err("Empty equipment slot".to_owned());
            };
            let id = item.item_id;
            if self.insert_into_bag(item.clone(), configs) {
                self.selected = None;
                self.recompute_stats(configs);
                return Ok(Some(id));
            }
            self.equip_slots[sel.index] = Some(item);
            return Err("Backpack is full".to_owned());
        }
        let Some(cur) = self.slot(sel).cloned() else {
            return Err("Empty slot".to_owned());
        };
        let Some(target_eq) = Self::equip_slot_for_item(cur.item_id, configs) else {
            return Err("This item cannot be equipped in an armor/optic slot".to_owned());
        };
        let prev = self.equip_slots[target_eq].take();
        let taken = self
            .slot_mut(sel)
            .and_then(Option::take)
            .ok_or_else(|| "Empty slot".to_owned())?;
        let equipped_id = taken.item_id;
        self.equip_slots[target_eq] = Some(taken);
        if let Some(old_eq) = prev {
            if sel.zone == BagZone::Bag && self.bag_slots[sel.index].is_none() {
                self.bag_slots[sel.index] = Some(old_eq);
            } else {
                let _ = self.insert_into_bag(old_eq, configs);
            }
        }
        self.selected = Some(BagSelection {
            zone: BagZone::Equip,
            index: target_eq,
        });
        self.recompute_stats(configs);
        Ok(Some(equipped_id))
    }

    /// Equips highest-priority armor & optics available in the bag (`btn_onekey_equip`).
    pub fn onekey_equip(&mut self, configs: &GameConfigs) -> usize {
        let mut equipped = 0_usize;
        for idx in 0..self.bag_slots.len() {
            let Some(item) = self.bag_slots[idx].clone() else {
                continue;
            };
            let Some(eq_idx) = Self::equip_slot_for_item(item.item_id, configs) else {
                continue;
            };
            if self.equip_slots[eq_idx].is_none() {
                self.equip_slots[eq_idx] = self.bag_slots[idx].take();
                equipped += 1;
            }
        }
        self.recompute_stats(configs);
        equipped
    }

    /// Consumes / uses / equips the selected item locally and returns its semantic outcome
    /// so UI/input handlers can dispatch matching `OP_LEARN_DRAWING` or `OP_BAG_ACTION` packets.
    pub fn use_selected(
        &mut self,
        configs: &GameConfigs,
        craft_catalog: &CraftCatalog,
    ) -> Option<BagUseOutcome> {
        let sel = self.selected?;
        self.use_slot_item(sel, configs, craft_catalog)
    }

    /// Consumes / uses / equips an item pinned to player quickbar slot `0..7`.
    pub fn use_quick_slot(
        &mut self,
        idx: usize,
        configs: &GameConfigs,
        craft_catalog: &CraftCatalog,
    ) -> Option<BagUseOutcome> {
        if idx >= QUICK_USE_COUNT {
            return None;
        }
        self.use_slot_item(
            BagSelection {
                zone: BagZone::QuickUse,
                index: idx,
            },
            configs,
            craft_catalog,
        )
    }

    fn use_slot_item(
        &mut self,
        sel: BagSelection,
        configs: &GameConfigs,
        craft_catalog: &CraftCatalog,
    ) -> Option<BagUseOutcome> {
        let cur = self.slot(sel)?.clone();
        if craft_catalog.drawing(cur.item_id).is_some_and(|d| !craft_catalog.makes_account_item(d)) {
            return Some(BagUseOutcome::LearnedDrawing {
                drawing_id: cur.item_id,
            });
        }
        if Self::equip_slot_for_item(cur.item_id, configs) == Some(8) {
            let prev_sel = self.selected;
            self.selected = Some(sel);
            let res = self.equip_or_unequip_selected(configs);
            self.selected = prev_sel;
            if let Ok(Some(item_id)) = res {
                return Some(BagUseOutcome::EquippedOptic { item_id });
            }
            return None;
        }
        let is_firearm = configs
            .item_cfgs
            .iter()
            .find(|item| item.id == cur.item_id)
            .is_some_and(|item| item.item_type == 13 && item.child_type == 13)
            || crate::weapons::supported_gun(cur.item_id);
        if is_firearm {
            let slot = if sel.zone == BagZone::QuickUse { sel.index } else {
                let target = self.quick_use_slots.iter().position(Option::is_none).unwrap_or(0);
                let previous = self.quick_use_slots[target].replace(cur.clone());
                *self.slot_mut(sel)? = previous;
                target
            };
            self.selected = Some(BagSelection { zone: BagZone::QuickUse, index: slot });
            return Some(BagUseOutcome::EquippedGun {
                item_id: cur.item_id,
                slot,
            });
        }
        let item_cfg = configs.item_cfgs.iter().find(|i| i.id == cur.item_id);
        if item_cfg.and_then(crate::sim::planting::seed_row).is_some() || cur.item_id == crate::sim::SUPER_DETECTOR_ID {
            return Some(BagUseOutcome::UsedInWorld {
                item_id: cur.item_id,
            });
        }
        // The server works out the amount from the player's own maximum HP.
        if item_cfg.and_then(|item| crate::settings::medicine_heal(item, 100)).is_some() {
            return Some(BagUseOutcome::Healed {
                item_id: cur.item_id,
            });
        }
        if item_cfg.and_then(crate::settings::nutrition).is_some() {
            return Some(BagUseOutcome::Consumed {
                item_id: cur.item_id,
            });
        }
        None
    }

    /// Removes and returns `(item_id, qty)` of the currently selected slot (`btn_discard`).
    pub fn discard_selected(&mut self) -> Option<(i32, i32)> {
        let sel = self.selected?;
        let item = self.slot(sel)?.clone();
        // Deselect so that a second press cannot discard another stack.
        let qty = item.num.max(1);
        self.discarded_from = Some((sel, item.item_id, qty));
        self.selected = None;
        Some((item.item_id, qty))
    }

    pub fn can_use_item(item_id: i32, cfg: Option<&ItemCfgEntry>, craft: &CraftCatalog) -> bool {
        craft.drawing(item_id).is_some()
            || crate::weapons::supported_gun(item_id)
            || cfg.is_some_and(|c| c.item_type == 13 && c.child_type == 13)
            || cfg.is_some_and(|c| c.can_use)
            || cfg.and_then(crate::sim::planting::seed_row).is_some()
            || matches!(item_id, 55101 | 55102 | crate::sim::SUPER_DETECTOR_ID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{apply_small_config_bundle, load_small_configs_from_dir, resolve_assets_root};

    fn test_configs_and_catalog() -> (GameConfigs, CraftCatalog) {
        let mut configs = GameConfigs::default();
        let bundle = load_small_configs_from_dir(&resolve_assets_root().join("config"));
        apply_small_config_bundle(&mut configs, None, bundle);
        let catalog = CraftCatalog::load_default().unwrap();
        configs.item_cfgs = catalog.items.values().cloned().collect();
        configs.drawing_cfgs = catalog.drawings.values().cloned().collect();
        (configs, catalog)
    }

    #[test]
    fn starter_and_equipped_guns_keep_their_native_item_identity() {
        let (configs, catalog) = test_configs_and_catalog();
        let root = resolve_assets_root();
        let manifest = crate::config::load_manifest_from_disk(&root).unwrap();
        let mut bag = BagMgr::default();
        let mut counts = BTreeMap::from([(52001, 1), (51011, 1), (51015, 1), (52231, 1)]);
        bag.sync_from_inventory(&counts, &configs);
        let index = bag.bag_slots.iter().position(|slot| slot.as_ref().is_some_and(|item| item.item_id == 52231)).unwrap();
        bag.selected = Some(BagSelection { zone: BagZone::Bag, index });
        assert_eq!(bag.use_selected(&configs, &catalog), Some(BagUseOutcome::EquippedGun { item_id: 52231, slot: 3 }));
        for (slot, id, icon, model) in [(0, 52001, "sq_1", "wq_tuzhishouqiang_1"), (1, 51011, "tiechui", "wq_tiechui_10001"),
            (2, 51015, "tb_junyongbishou_1", "wq_bishou_1_10001"), (3, 52231, "m4", "wq_m4_1")] {
            assert_eq!(bag.quick_use_slots[slot].as_ref().unwrap().item_id, id);
            assert_eq!(bag.get_item_num(id), 1);
            let item = catalog.item(id).unwrap();
            assert_eq!(configs.resolve_inventory_icon(item, &root, &default()), Some(format!("ui/icons/gun/{icon}.png")));
            assert_eq!(item.model_path, format!("model/{model}.ab"));
            assert!(manifest.props.iter().any(|prop| prop.name == model && root.join(&prop.asset_path).is_file()));
        }
        counts.remove(&52001);
        bag.sync_from_inventory(&counts, &configs);
        assert!(bag.quick_use_slots[0].is_none());
    }

    #[test]
    fn bag_mgr_syncs_splits_combines_moves_and_equips_armor_and_optic() {
        let (configs, catalog) = test_configs_and_catalog();
        let mut bag = BagMgr::default();
        let inv = BTreeMap::from([
            (50001, 120),
            (55101, 12),
            (57008, 1),
            (53601, 1),
            (54003, 1),
        ]);
        bag.sync_from_inventory(&inv, &configs);

        assert_eq!(bag.get_item_num(50001), 120);
        // Bandage stack limit = 10 -> 12 split across 2 slots.
        assert_eq!(bag.get_item_num(55101), 12);
        assert!(bag.used_slot_count() >= 5);

        // Select 120 Wood and split in half.
        let wood_idx = bag
            .bag_slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|it| it.item_id == 50001))
            .unwrap();
        bag.selected = Some(BagSelection {
            zone: BagZone::Bag,
            index: wood_idx,
        });
        let wood = bag.bag_slots[wood_idx].as_ref().unwrap().ins_id;
        assert!(!bag.split(wood, 120, &configs), "a whole stack does not split");
        assert!(bag.split(wood, 30, &configs));
        assert_eq!(bag.bag_slots[wood_idx].as_ref().unwrap().num, 90);
        assert_eq!(bag.get_item_num(50001), 120);
        assert!(bag.combine_stacks(&configs) >= 1);
        assert_eq!(bag.get_item_num(50001), 120);

        // Move Wood to quickbar and back.
        bag.selected = Some(BagSelection {
            zone: BagZone::Bag,
            index: wood_idx,
        });
        assert!(bag.move_to_quickbar(Some(4)));
        assert_eq!(bag.quick_use_slots[4].as_ref().unwrap().item_id, 50001);
        assert!(bag.remove_from_quickbar(&configs));
        assert!(bag.quick_use_slots[4].is_none());

        // Equip Hide Helmet (54003) and Red Dot Sight (53601) -> verify defense & optic magnification.
        assert!(bag.onekey_equip(&configs) >= 2);
        assert_eq!(bag.equipped_optic_id, Some(53601));
        assert!(bag.armor_defense > 0.0);

        // Select Blueprint 57008 -> use_selected returns LearnedDrawing.
        let bp_idx = bag
            .bag_slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|it| it.item_id == 57008))
            .unwrap();
        bag.selected = Some(BagSelection {
            zone: BagZone::Bag,
            index: bp_idx,
        });
        assert_eq!(
            bag.use_selected(&configs, &catalog),
            Some(BagUseOutcome::LearnedDrawing { drawing_id: 57008 })
        );

        // Pin Bandage (55101) to quickbar slot 2 and trigger via use_quick_slot.
        let med_idx = bag
            .bag_slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|it| it.item_id == 55101))
            .unwrap();
        bag.selected = Some(BagSelection {
            zone: BagZone::Bag,
            index: med_idx,
        });
        assert!(bag.move_to_quickbar(Some(2)));
        assert!(matches!(
            bag.use_quick_slot(2, &configs, &catalog),
            Some(BagUseOutcome::Healed { item_id: 55101, .. })
        ));
    }

    #[test]
    fn a_discard_empties_the_selected_stack() {
        let (configs, _) = test_configs_and_catalog();
        let mut bag = BagMgr::default();
        bag.quick_use_slots[0] = Some(bag.make_item(55101, 10, &configs));
        bag.bag_slots[0] = Some(bag.make_item(55101, 10, &configs));
        bag.selected = Some(BagSelection { zone: BagZone::QuickUse, index: 0 });
        assert_eq!(bag.discard_selected(), Some((55101, 10)));
        assert_eq!(bag.discard_selected(), None);
        bag.sync_from_inventory(&BTreeMap::from([(55101, 10)]), &configs);
        assert!(bag.quick_use_slots[0].is_none());
        assert_eq!(bag.bag_slots[0].as_ref().map(|it| it.num), Some(10));

        // A refused discard leaves the inventory alone; a later spend keeps the usual order.
        bag.quick_use_slots[1] = Some(bag.make_item(50001, 600, &configs));
        bag.bag_slots[1] = Some(bag.make_item(50001, 600, &configs));
        bag.selected = Some(BagSelection { zone: BagZone::QuickUse, index: 1 });
        assert_eq!(bag.discard_selected(), Some((50001, 600)));
        bag.sync_from_inventory(&BTreeMap::from([(55101, 10), (50001, 1100)]), &configs);
        assert_eq!(bag.quick_use_slots[1].as_ref().map(|it| it.num), Some(600));
        assert_eq!(bag.bag_slots[1].as_ref().map(|it| it.num), Some(500));
    }

    #[test]
    fn a_seed_can_be_used_from_the_bag() {
        let (configs, catalog) = test_configs_and_catalog();
        let mut bag = BagMgr::default();
        bag.bag_slots[0] = Some(BagItem {
            ins_id: 1, item_id: 50035, num: 2, durability: 0.0, max_durability: 0.0, ammo_in_mag: 0, is_binding: false,
        });
        bag.selected = Some(BagSelection { zone: BagZone::Bag, index: 0 });
        assert!(BagMgr::can_use_item(50035, catalog.item(50035), &catalog));
        assert_eq!(bag.use_selected(&configs, &catalog), Some(BagUseOutcome::UsedInWorld { item_id: 50035 }));
    }
}
