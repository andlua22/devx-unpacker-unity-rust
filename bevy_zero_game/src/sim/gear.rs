//! What a player wears and the safe box. Both are the server's, and a death leaves them.

use crate::net::transport::{ServerPlayer, ServerWorld};
use crate::sim::tables::GameTables;

/// The equipment slots of armour: `cfg.EquipCfg.cellIndex` 0 helmet, 1 vest, 2 leggings,
/// 3 boots, 4 cotton top, 5 cotton trousers, 6 mask [observed]. Slot 8 is the optic, which the
/// client alone holds.
pub(crate) const ARMOUR_SLOTS: usize = 7;

/// The slot `item_id` is worn in as armour.
pub(crate) fn armour_slot(tables: &GameTables, item_id: i32) -> Option<usize> {
    let row = tables.equips.iter().find(|row| row.id == item_id)?;
    usize::try_from(row.cell_index).ok().filter(|&slot| slot < ARMOUR_SLOTS)
}

impl ServerPlayer {
    /// Takes off what the bag no longer holds.
    pub(crate) fn prune_equipment(&mut self) {
        for item_id in &mut self.kept.equipment {
            if *item_id != 0 && self.inventory.amount(*item_id) < 1 {
                *item_id = 0;
            }
        }
    }
}

impl ServerWorld {
    /// Wears a piece of armour of the bag. It stays counted in the bag, as the client draws
    /// it from there [designed].
    pub(crate) fn equip(&mut self, pid: u16, item_id: i32) {
        let Some(slot) = armour_slot(&self.tables, item_id) else {
            return;
        };
        if let Some(player) = self.players.get_mut(&pid)
            && player.inventory.amount(item_id) >= 1
        {
            player.kept.equipment[slot] = item_id;
        }
    }

    pub(crate) fn unequip(&mut self, pid: u16, item_id: i32) {
        if let Some(player) = self.players.get_mut(&pid) {
            for worn in &mut player.kept.equipment {
                if *worn == item_id {
                    *worn = 0;
                }
            }
        }
    }

    /// Puts `amount` of `item_id`, or up to a stack when it is 0, from the bag into one cell of
    /// the safe box. Only what `cfg.ItemCfg.canSafe` allows goes in.
    pub(crate) fn store_safe(&mut self, pid: u16, item_id: i32, amount: i32) {
        if !self.craft_catalog.item(item_id).is_some_and(|item| item.can_safe)
            || self.craft_catalog.is_account_item(item_id)
        {
            return;
        }
        let Ok(limit) = self.craft_catalog.stack_limit(item_id) else {
            return;
        };
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        let held = player.inventory.amount(item_id);
        let wanted = if amount > 0 { amount.min(held) } else { held }.min(limit);
        let cells = &player.kept.safe_box;
        // A cell of the same item with room first, then an empty one.
        let cell = cells
            .iter()
            .position(|cell| cell.item_id == item_id && cell.amount < limit)
            .or_else(|| cells.iter().position(|cell| cell.item_id == 0));
        let Some(cell) = cell else {
            return;
        };
        let room = if cells[cell].item_id == 0 { limit } else { limit - cells[cell].amount };
        let moved = wanted.min(room);
        if moved > 0 && player.spend(&[(item_id, moved)]) {
            let cell = &mut player.kept.safe_box[cell];
            cell.amount = if cell.item_id == 0 { moved } else { cell.amount + moved };
            cell.item_id = item_id;
            player.prune_equipment();
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Takes a cell of the safe box back into the bag: cell `param - 1` when it holds `item_id`,
    /// else, for 0, the first that does.
    pub(crate) fn take_safe(&mut self, pid: u16, item_id: i32, param: u8) {
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        let cells = &player.kept.safe_box;
        let holds = |index: usize| cells.get(index).is_some_and(|cell| cell.item_id == item_id && cell.amount > 0);
        let index = match usize::from(param).checked_sub(1) {
            Some(index) => Some(index).filter(|&index| holds(index)),
            None => (0..cells.len()).find(|&index| holds(index)),
        };
        let Some(index) = index else {
            return;
        };
        let stack = crate::crafting::ItemAmount { item_id, num: cells[index].amount };
        if player.inventory.add_atomic(&self.craft_catalog, &[stack]).is_ok() {
            player.kept.safe_box[index] = Default::default();
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SavedStack;
    use crate::net::protocol::{BagAction, OP_BAG_ACTION};
    use crate::sim::WOOD_ITEM_ID;
    use crate::sim::step::WorldOpRequest;

    const BANDAGE: i32 = crate::sim::BANDAGE_ITEM_ID;
    const HELMET: i32 = crate::sim::STARTER_HIDE_HELMET_ID;

    fn world() -> (ServerWorld, std::net::SocketAddr, u16) {
        let mut world = ServerWorld::new("Gear test");
        let address = "127.0.0.1:31060".parse().unwrap();
        let pid = world.accept_or_reject_client(address, "Keeper".to_owned()).unwrap();
        (world, address, pid)
    }

    fn bag(world: &mut ServerWorld, address: std::net::SocketAddr, action: BagAction, item: i32, arg: i32) {
        let request = WorldOpRequest {
            op: OP_BAG_ACTION,
            target_id: item as u32,
            param_a: action as u8,
            param_b: 0,
            arg,
            pos: [0.0; 3],
        };
        world.apply_world_request(&address, request);
    }

    #[test]
    fn a_stored_stack_cannot_be_spent_until_taken_out() {
        let (mut world, address, pid) = world();
        bag(&mut world, address, BagAction::StoreSafe, BANDAGE, 0);
        assert_eq!(world.players[&pid].inventory.amount(BANDAGE), 0);
        assert_eq!((world.players[&pid].kept.safe_box[0].item_id, world.players[&pid].kept.safe_box[0].amount), (BANDAGE, 2));
        assert!(!world.players.get_mut(&pid).unwrap().spend(&[(BANDAGE, 1)]));
        bag(&mut world, address, BagAction::TakeSafe, BANDAGE, 0);
        assert_eq!(world.players[&pid].inventory.amount(BANDAGE), 2);
        assert_eq!(world.players[&pid].kept.safe_box, [SavedStack::default(); 4]);
    }

    #[test]
    fn wood_is_refused_by_the_safe_box() {
        let (mut world, address, pid) = world();
        bag(&mut world, address, BagAction::StoreSafe, WOOD_ITEM_ID, 0);
        assert_eq!(world.players[&pid].inventory.amount(WOOD_ITEM_ID), 120);
        assert_eq!(world.players[&pid].kept.safe_box, [SavedStack::default(); 4]);
    }

    #[test]
    fn only_armour_of_the_bag_is_worn_and_only_while_it_is_held() {
        let (mut world, address, pid) = world();
        bag(&mut world, address, BagAction::Equip, HELMET, 0);
        bag(&mut world, address, BagAction::Equip, BANDAGE, 0);
        // A helmet the bag does not hold.
        bag(&mut world, address, BagAction::Equip, 54004, 0);
        assert_eq!(world.players[&pid].kept.equipment, [HELMET, 0, 0, 0, 0, 0, 0, 0, 0]);
        bag(&mut world, address, BagAction::Unequip, HELMET, 0);
        assert_eq!(world.players[&pid].kept.equipment, [0; 9]);
        bag(&mut world, address, BagAction::Equip, HELMET, 0);
        let player = world.players.get_mut(&pid).unwrap();
        assert!(player.spend(&[(HELMET, 1)]));
        player.prune_equipment();
        assert_eq!(player.kept.equipment, [0; 9]);
    }
}
