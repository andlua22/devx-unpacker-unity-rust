//! [designed] What a player looks into and takes from. So far the drops on the ground;
//! structures and bodies do not open yet.

use std::net::SocketAddr;

use bevy::math::Vec3;

use super::loot::{AIRDROP_TABLES, add_rescue_items, piles, roll_drop_table};
use crate::crafting::ItemAmount;
use crate::net::protocol::{
    ContainerKind, MAX_CONTAINER_ROWS, NOTICE_BAG_FULL, NOTICE_CRATE_LOCKED, NetItemRow, PacketKind,
};
use crate::net::transport::ServerWorld;
use crate::world_physics::{ReplicatedLootDrop, hand_origin, reach_is_clear};

/// [designed] How close a player stands to take from a drop.
pub(crate) const DROP_REACH: f32 = 5.5;

impl ServerWorld {
    /// The drop the player may take from, as (player, index). A crate rolls its table
    /// when first opened; a locked one only says how long it stays locked.
    fn drop_in_reach(
        &mut self,
        addr: &SocketAddr,
        kind: ContainerKind,
        id: u32,
    ) -> Option<(u16, usize)> {
        if kind != ContainerKind::Drop {
            return None;
        }
        let pid = *self.addr_to_id.get(addr)?;
        let at = self.players.get(&pid).filter(|p| p.hp > 0 && p.downed.is_none())?.pos;
        let idx = self
            .loot_drops
            .iter()
            .position(|d| u32::from(d.id) == id && self.loot_reaches(at, d.pos))?;
        let drop = &mut self.loot_drops[idx];
        if drop.unlock_secs > 0.0 {
            self.pending_notices.push((pid, NOTICE_CRATE_LOCKED, drop.unlock_secs.ceil() as i32));
            return None;
        }
        if drop.table_id != 0 {
            let mut rolled =
                roll_drop_table(&self.tables, &self.craft_catalog, drop.table_id, &mut self.loot_rng);
            if AIRDROP_TABLES.contains(&drop.table_id) {
                add_rescue_items(&mut rolled, &mut self.loot_rng);
            }
            drop.stacks = piles(&self.craft_catalog, &rolled);
            drop.table_id = 0;
        }
        Some((pid, idx))
    }

    /// Whether one who stands at `from` can take what lies at `to`: near enough, and with
    /// nothing between.
    pub(crate) fn loot_reaches(&self, from: Vec3, to: Vec3) -> bool {
        from.distance(to) <= DROP_REACH
            && reach_is_clear(&self.terrain, &self.structures, hand_origin(from, false, false), to)
    }

    /// The rows of a container, or `None` when the player cannot look into it.
    pub(crate) fn open_container(
        &mut self,
        addr: &SocketAddr,
        kind: Option<ContainerKind>,
        id: u32,
    ) -> Option<PacketKind> {
        if kind == Some(ContainerKind::Body) {
            return self.open_body(addr, id);
        }
        let (_, idx) = self.drop_in_reach(addr, kind?, id)?;
        Some(drop_rows(&self.loot_drops[idx]))
    }

    /// Takes up to `amount` of `item_id` out of a container, or all that fits when
    /// `item_id` is 0. Returns what is left to show.
    pub(crate) fn take_from_container(
        &mut self,
        addr: &SocketAddr,
        kind: ContainerKind,
        id: u32,
        item_id: i32,
        amount: i32,
    ) -> Option<PacketKind> {
        if kind == ContainerKind::Body {
            return self.take_from_body(addr, id, item_id, amount);
        }
        let (pid, idx) = self.drop_in_reach(addr, kind, id)?;
        let player = self.players.get_mut(&pid)?;
        let drop = &mut self.loot_drops[idx];
        let mut wanted = if item_id == 0 { i32::MAX } else { amount };
        let mut taken = false;
        for (row_item, num) in &mut drop.stacks {
            if wanted <= 0 || (item_id != 0 && *row_item != item_id) {
                continue;
            }
            let take = (*num).min(wanted);
            let stack = ItemAmount { item_id: *row_item, num: take };
            if player.inventory.add_atomic(&self.craft_catalog, &[stack]).is_ok() {
                *num -= take;
                taken = true;
                if item_id != 0 {
                    wanted -= take;
                }
            }
        }
        if !taken {
            if drop.stacks.iter().any(|&(row_item, _)| item_id == 0 || row_item == item_id) {
                self.pending_notices.push((pid, NOTICE_BAG_FULL, 0));
            }
            return Some(drop_rows(drop));
        }
        drop.stacks.retain(|&(_, num)| num > 0);
        let left = if drop.stacks.is_empty() {
            self.loot_drops.remove(idx);
            closed(id)
        } else {
            drop_rows(drop)
        };
        // The bag and the drops reach the client with the next revision.
        self.world_rev = self.world_rev.wrapping_add(1);
        Some(left)
    }
}

/// The first page of a drop's rows; [designed] what is past it shows as rows are taken.
fn drop_rows(drop: &ReplicatedLootDrop) -> PacketKind {
    let rows: Vec<_> = drop
        .stacks
        .iter()
        .take(MAX_CONTAINER_ROWS)
        .map(|&(item_id, amount)| NetItemRow { item_id, amount, wear: 0 })
        .collect();
    PacketKind::ContainerSync {
        kind: Some(ContainerKind::Drop),
        id: u32::from(drop.id),
        name: String::new(),
        slots: rows.len() as u16,
        page: 0,
        pages: 1,
        rows,
        upkeep: None,
    }
}

fn closed(id: u32) -> PacketKind {
    PacketKind::ContainerSync {
        kind: None,
        id,
        name: String::new(),
        slots: 0,
        page: 0,
        pages: 1,
        rows: Vec::new(),
        upkeep: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::BagAction;
    use crate::world_physics::{BuildPieceKind, ReplicatedStructure};

    const WOOD: i32 = crate::sim::WOOD_ITEM_ID;
    const STONE: i32 = crate::sim::STONE_ITEM_ID;

    /// A world with one player and, at their feet, a sack of wood, stone and wood.
    fn world_with_sack() -> (ServerWorld, SocketAddr, u16, u32) {
        let mut world = ServerWorld::new("Container test");
        let address = "127.0.0.1:31044".parse().unwrap();
        let pid = world.accept_or_reject_client(address, "Looter".to_owned()).unwrap();
        world.loot_drops.clear();
        world.spawn_loot_drop(crate::world_physics::LootDropKind::DropSack, world.players[&pid].pos);
        world.loot_drops[0].stacks = vec![(WOOD, 30), (STONE, 7), (WOOD, 5)];
        let id = u32::from(world.loot_drops[0].id);
        (world, address, pid, id)
    }

    fn held(world: &ServerWorld, pid: u16, item_id: i32) -> i32 {
        world.players[&pid].inventory.amount(item_id)
    }

    fn rows(packet: Option<PacketKind>) -> Vec<(i32, i32)> {
        match packet {
            Some(PacketKind::ContainerSync { rows, .. }) => {
                rows.iter().map(|row| (row.item_id, row.amount)).collect()
            }
            other => panic!("not a container: {other:?}"),
        }
    }

    #[test]
    fn taking_one_row_leaves_the_rest() {
        let (mut world, address, pid, id) = world_with_sack();
        let open = world.open_container(&address, Some(ContainerKind::Drop), id);
        assert_eq!(rows(open), [(WOOD, 30), (STONE, 7), (WOOD, 5)]);
        let (wood, stone) = (held(&world, pid, WOOD), held(&world, pid, STONE));
        let left = world.take_from_container(&address, ContainerKind::Drop, id, STONE, 3);
        assert_eq!(rows(left), [(WOOD, 30), (STONE, 4), (WOOD, 5)]);
        // Up to the amount named, over both piles of the item.
        let left = world.take_from_container(&address, ContainerKind::Drop, id, WOOD, 32);
        assert_eq!(rows(left), [(STONE, 4), (WOOD, 3)]);
        assert_eq!((held(&world, pid, WOOD), held(&world, pid, STONE)), (wood + 32, stone + 3));
        let left = world.take_from_container(&address, ContainerKind::Drop, id, 0, 0);
        assert!(matches!(left, Some(PacketKind::ContainerSync { kind: None, .. })));
        assert!(world.loot_drops.is_empty());
        assert_eq!((held(&world, pid, WOOD), held(&world, pid, STONE)), (wood + 35, stone + 7));
    }

    #[test]
    fn the_same_row_cannot_be_taken_twice() {
        let (mut world, first, pid, id) = world_with_sack();
        let second = "127.0.0.1:31045".parse().unwrap();
        let other = world.accept_or_reject_client(second, "Second".to_owned()).unwrap();
        world.players.get_mut(&other).unwrap().pos = world.players[&pid].pos;
        let had = held(&world, other, STONE);
        world.take_from_container(&first, ContainerKind::Drop, id, STONE, 7);
        let left = world.take_from_container(&second, ContainerKind::Drop, id, STONE, 7);
        assert_eq!(rows(left), [(WOOD, 30), (WOOD, 5)]);
        assert_eq!(held(&world, other, STONE), had);
    }

    #[test]
    fn a_far_player_gets_no_list() {
        let (mut world, address, pid, id) = world_with_sack();
        world.players.get_mut(&pid).unwrap().pos += Vec3::X * (DROP_REACH + 1.0);
        let wood = held(&world, pid, WOOD);
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_none());
        assert!(world.take_from_container(&address, ContainerKind::Drop, id, 0, 0).is_none());
        assert_eq!((held(&world, pid, WOOD), world.loot_drops.len()), (wood, 1));
    }

    fn part(id: u32, kind: BuildPieceKind, pos: Vec3) -> ReplicatedStructure {
        ReplicatedStructure { id, ..ReplicatedStructure::shape(kind, pos, 90) }
    }

    #[test]
    fn nothing_is_taken_through_a_wall() {
        let (mut world, address, pid, id) = world_with_sack();
        let at = world.players[&pid].pos;
        world.players.get_mut(&pid).unwrap().pos = at - Vec3::X * 1.5;
        for kind in [BuildPieceKind::Wall, BuildPieceKind::HalfWall, BuildPieceKind::Fence, BuildPieceKind::Door] {
            world.structures = vec![part(901, kind, at - Vec3::X * 0.7)];
            assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_none(), "{kind:?}");
            assert!(world.take_from_container(&address, ContainerKind::Drop, id, 0, 0).is_none(), "{kind:?}");
        }
        // Through an open door and an empty doorway it is.
        let mut open = part(901, BuildPieceKind::Door, at - Vec3::X * 0.7);
        open.is_open = true;
        for structures in [vec![open], vec![part(902, BuildPieceKind::DoorFrame, at - Vec3::X * 0.7)]] {
            world.structures = structures;
            assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_some());
        }
        // Not past the side of the doorway.
        world.structures = vec![part(902, BuildPieceKind::DoorFrame, at + Vec3::new(-0.7, 0.0, 1.5))];
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_none());
    }

    #[test]
    fn what_lies_on_or_under_a_floor_is_taken_from_on_it() {
        let (mut world, address, pid, id) = world_with_sack();
        let at = world.players[&pid].pos;
        // A foundation whose top the player stands on, and the sack on the ground under it.
        world.structures = vec![part(901, BuildPieceKind::Foundation, at - Vec3::Y * 1.25)];
        world.players.get_mut(&pid).unwrap().pos = at + Vec3::Y * 0.75;
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_some());
        // A stack thrown there rests on it.
        world.op_bag_action(pid, WOOD as u32, BagAction::Discard as u8, 1, 0);
        let thrown = world.loot_drops.last().unwrap();
        assert!(thrown.discarded && (thrown.pos.y - at.y - 0.75).abs() < 0.01, "{}", thrown.pos.y - at.y);
        // From under a floor two metres up nothing on it is taken.
        world.players.get_mut(&pid).unwrap().pos = at;
        world.structures = vec![part(903, BuildPieceKind::Roof, at + Vec3::Y * 2.5)];
        world.loot_drops[0].pos = at + Vec3::Y * 2.8;
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_none());
    }

    #[test]
    fn a_stack_thrown_by_a_wall_stays_on_the_throwers_side() {
        let (mut world, _, pid, _) = world_with_sack();
        let at = world.players[&pid].pos;
        world.structures = vec![part(901, BuildPieceKind::Wall, at + Vec3::X * 0.7)];
        world.op_bag_action(pid, WOOD as u32, BagAction::Discard as u8, 1, 0);
        let thrown = world.loot_drops.last().unwrap();
        assert!(thrown.discarded && thrown.pos.x <= at.x + 0.01);
    }

    #[test]
    fn a_discarded_pile_is_split_at_the_stack_limit() {
        let world = ServerWorld::new("Pile test");
        let limit = world.craft_catalog.stack_limit(WOOD).unwrap();
        assert_eq!(
            piles(&world.craft_catalog, &[(WOOD, 2 * limit + 1)]),
            [(WOOD, limit), (WOOD, limit), (WOOD, 1)]
        );
    }
}
