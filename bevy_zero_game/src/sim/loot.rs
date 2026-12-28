//! Ground loot: generated sacks, discarded stacks, pickup and expiry.

use bevy::prelude::*;

use crate::crafting::ItemAmount;
use crate::net::transport::ServerWorld;
use crate::sim::{
    BANDAGE_ITEM_ID, IRON_ITEM_ID, MAX_DISCARDED_STACKS, MAX_GENERATED_DROPS, RIFLE_AMMO_ITEM_ID,
    STONE_ITEM_ID, WOOD_ITEM_ID,
};
use crate::world_physics::{LootDropKind, ReplicatedLootDrop};

impl ServerWorld {
    pub(crate) fn step_loot_drops(&mut self, dt: f32) {
        let prev_drops = self.loot_drops.len();
        self.loot_drops.retain_mut(|d| {
            d.ttl_secs -= dt;
            d.ttl_secs > 0.0
        });
        if self.loot_drops.len() != prev_drops {
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_loot_drop(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let drop_id = target_id as u16;
        let p_pos = p.pos;
        if let Some(idx) = self.loot_drops.iter().position(|d| d.id == drop_id)
            && self.loot_drops[idx].pos.distance(p_pos) <= 5.5
            && let Some(picker) = self.players.get_mut(&pid)
            // A discarded stack stays on the ground unless the picker receives it.
            && self.loot_drops[idx].item.is_none_or(|(item_id, num)| {
                picker
                    .inventory
                    .add_atomic(&self.craft_catalog, &[ItemAmount { item_id, num }])
                    .is_ok()
            })
        {
            let drop = self.loot_drops.remove(idx);
            picker.grant(
                &self.craft_catalog,
                &[(RIFLE_AMMO_ITEM_ID, (drop.ammo_bonus) as i32)],
            );
            picker.grant(
                &self.craft_catalog,
                &[(WOOD_ITEM_ID, (u32::from(drop.wood_bonus)) as i32)],
            );
            picker.grant(
                &self.craft_catalog,
                &[(STONE_ITEM_ID, (u32::from(drop.stone_bonus)) as i32)],
            );
            picker.grant(
                &self.craft_catalog,
                &[(IRON_ITEM_ID, (u32::from(drop.iron_bonus)) as i32)],
            );
            picker.grant(
                &self.craft_catalog,
                &[(BANDAGE_ITEM_ID, i32::from(drop.bandage_bonus))],
            );
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn bag_discard(&mut self, pid: u16, item_id: i32, qty: i32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let drop_pos = p.pos + Vec3::new(0.8, 0.0, 0.8);
        let stacks = self.loot_drops.iter().filter(|d| d.item.is_some()).count();
        if stacks < MAX_DISCARDED_STACKS
            && p.inventory.amount(item_id) >= qty
            && p.spend(&[(item_id, qty)])
        {
            self.spawn_discarded_stack(drop_pos, item_id, qty);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn spawn_loot_drop(&mut self, kind: LootDropKind, pos: Vec3) {
        let (ammo, wood, stone, iron, bandages) = match kind {
            // A death box holds what its owner carried, nothing more.
            LootDropKind::DeathBox => (0, 0, 0, 0, 0),
            LootDropKind::DropSack => (15, 25, 12, 8, 1),
            LootDropKind::NormalCrate => (30, 40, 20, 14, 2),
            LootDropKind::SeniorCrate => (60, 80, 50, 40, 3),
        };
        self.push_loot_drop(ReplicatedLootDrop {
            id: 0,
            kind,
            pos,
            ammo_bonus: ammo,
            wood_bonus: wood,
            stone_bonus: stone,
            iron_bonus: iron,
            bandage_bonus: bandages,
            item: None,
            ttl_secs: 240.0,
        });
    }

    /// A sack holding exactly the stack a player threw away.
    fn spawn_discarded_stack(&mut self, pos: Vec3, item_id: i32, num: i32) {
        self.push_loot_drop(ReplicatedLootDrop {
            id: 0,
            kind: LootDropKind::DropSack,
            pos,
            ammo_bonus: 0,
            wood_bonus: 0,
            stone_bonus: 0,
            iron_bonus: 0,
            bandage_bonus: 0,
            item: Some((item_id, num)),
            ttl_secs: 240.0,
        });
    }

    fn push_loot_drop(&mut self, mut drop: ReplicatedLootDrop) {
        drop.id = self.next_drop_id.max(100);
        self.next_drop_id = self.next_drop_id.wrapping_add(1).max(100);
        drop.pos.y = self.terrain.ground_y(drop.pos.x, drop.pos.z);
        // Generated loot and discarded stacks have separate room, so neither pushes the other out.
        let generated = |d: &ReplicatedLootDrop| d.item.is_none();
        if generated(&drop)
            && self.loot_drops.iter().filter(|d| generated(d)).count() >= MAX_GENERATED_DROPS
            && let Some(oldest) = self.loot_drops.iter().position(generated)
        {
            self.loot_drops.remove(oldest);
        }
        self.loot_drops.push(drop);
    }
}
