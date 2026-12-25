//! Player needs and consumables: hunger and thirst, healing, food and drawings.

use crate::net::transport::ServerWorld;
use crate::sim::BANDAGE_ITEM_ID;

impl ServerWorld {
    pub(crate) fn step_needs(&mut self, dt: f32) {
        for player in self.players.values_mut().filter(|player| !player.is_bot) {
            if player.hp > 0 {
                player.hunger = (player.hunger - dt * 0.04).max(0.);
                player.thirst = (player.thirst - dt * 0.06).max(0.);
            }
        }
    }

    pub(crate) fn op_consume_bandage(&mut self, pid: u16) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let healing = self
            .craft_catalog
            .item(BANDAGE_ITEM_ID)
            .and_then(|item| item.extras.first())
            .copied()
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(0.0) as u16;
        if p.bandages() > 0 && p.hp < p.max_hp {
            if !p.spend(&[(BANDAGE_ITEM_ID, 1)]) {
                return;
            }
            p.hp = p.hp.saturating_add(healing).min(p.max_hp);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_learn_drawing(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let drawing_id = target_id as i32;
        if self.craft_catalog.drawing(drawing_id).is_some()
            && !p.craft_context.learned_drawings.contains(&drawing_id)
            && p.inventory.amount(drawing_id) >= 1
            && p.spend(&[(drawing_id, 1)])
        {
            p.craft_context.learned_drawings.insert(drawing_id);
            self.grant_battle_exp(pid, 50);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn bag_use(&mut self, pid: u16, item_id: i32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        if item_id == BANDAGE_ITEM_ID || item_id == 55102 {
            let heal = if item_id == 55102 { 45 } else { 25 };
            if p.inventory.amount(item_id) >= 1
                && p.hp < p.max_hp
                && p.spend(&[(item_id, 1)])
            {
                p.hp = p.hp.saturating_add(heal).min(p.max_hp);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        } else if let Some((food, water)) = self.craft_catalog.item(item_id).and_then(crate::settings::nutrition) {
            if (food > 0. && p.hunger < 100. || water > 0. && p.thirst < 100.) && p.spend(&[(item_id, 1)]) {
                p.hunger = (p.hunger + food).min(100.);
                p.thirst = (p.thirst + water).min(100.);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        } else if self.craft_catalog.drawing(item_id).is_some()
            && !p.craft_context.learned_drawings.contains(&item_id)
            && p.inventory.amount(item_id) >= 1
            && p.spend(&[(item_id, 1)])
        {
            p.craft_context.learned_drawings.insert(item_id);
            self.grant_battle_exp(pid, 50);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        // Anything else has no effect here yet, so the player keeps it.
    }
}
