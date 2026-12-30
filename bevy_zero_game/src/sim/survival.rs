//! Player needs and consumables: hunger and thirst, healing, food and drawings.

use crate::net::transport::ServerWorld;
use crate::settings::{medicine_heal, nutrition};

impl ServerWorld {
    pub(crate) fn step_needs(&mut self, dt: f32) {
        for player in self.players.values_mut().filter(|player| !player.is_bot) {
            if player.hp > 0 {
                player.hunger = (player.hunger - dt * 0.04).max(0.);
                player.thirst = (player.thirst - dt * 0.06).max(0.);
            }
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
        if self.craft_catalog.item(item_id).and_then(crate::sim::planting::seed_row).is_some() {
            return self.plant_seed(pid, item_id);
        }
        if self.tables.super_mines.iter().any(|row| row.explore_id == item_id) {
            return self.use_detector(pid, item_id);
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let item = self.craft_catalog.item(item_id);
        if let Some(heal) = item.and_then(|item| medicine_heal(item, p.max_hp)) {
            if p.hp < p.max_hp && p.spend(&[(item_id, 1)]) {
                p.hp = p.hp.saturating_add(heal).min(p.max_hp);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        } else if let Some(supply) = item.and_then(nutrition) {
            let wanted = supply.hp > 0. && p.hp < p.max_hp
                || supply.food > 0. && p.hunger < 100.
                || supply.water > 0. && p.thirst < 100.;
            // A dish that only takes away can be eaten at any time.
            let harmful = supply.hp <= 0. && supply.food <= 0. && supply.water <= 0.;
            if (wanted || harmful) && p.spend(&[(item_id, 1)]) {
                p.hunger = (p.hunger + supply.food).clamp(0., 100.);
                p.thirst = (p.thirst + supply.water).clamp(0., 100.);
                // [DESIGNED] a bad dish never kills: at least 1 HP stays.
                let hp = i32::from(p.hp) + supply.hp as i32;
                p.hp = hp.clamp(1, i32::from(p.max_hp).max(1)) as u16;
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
