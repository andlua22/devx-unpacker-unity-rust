//! Resource nodes: harvesting and respawn.

use crate::net::transport::ServerWorld;
use crate::sim::{CLOTH_ITEM_ID, IRON_ITEM_ID, STONE_ITEM_ID, WOOD_ITEM_ID};
use crate::world_physics::ResourceNodeKind;

impl ServerWorld {
    pub(crate) fn step_nodes(&mut self, dt: f32) {
        for node in &mut self.nodes {
            if node.hp == 0 && node.respawn_secs > 0.0 {
                node.respawn_secs = (node.respawn_secs - dt).max(0.0);
                if node.respawn_secs <= 0.0 {
                    node.hp = node.max_hp;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }
    }

    pub(crate) fn op_harvest_node(&mut self, pid: u16, target_id: u32, param_a: u8) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let node_id = target_id as u16;
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == node_id && n.hp > 0) {
            let tool = param_a;
            let dmg: u16 = match tool {
                1 => 42, // stone hatchet bonus
                2 => 30, // knife
                _ => 22, // firearm/unarmed
            };
            node.hp = node.hp.saturating_sub(dmg);
            if node.hp == 0 {
                node.respawn_secs = if node.kind.loot_box().is_some() {
                    let [low, high] = self.box_respawn_secs;
                    low + self.loot_rng.unit() * (high - low)
                } else {
                    30.0
                };
            }
            let broken = node.hp == 0;
            let node_kind = node.kind;
            let node_pos = node.pos;
            let gather_mult = i32::from(self.battle_rules.gather_multiplier.max(1));
            match node_kind {
                ResourceNodeKind::PineTree | ResourceNodeKind::PalmTree => {
                    p.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 16 * gather_mult)]);
                    p.grant(&self.craft_catalog, &[(CLOTH_ITEM_ID, 6 * gather_mult)]);
                }
                ResourceNodeKind::OreBoulder => {
                    p.grant(&self.craft_catalog, &[(STONE_ITEM_ID, 14 * gather_mult)]);
                    p.grant(&self.craft_catalog, &[(IRON_ITEM_ID, 6 * gather_mult)]);
                }
                // A box gives only when it breaks.
                ResourceNodeKind::LootBox(_) => {
                    if broken && let Some(spec) = node_kind.loot_box() {
                        self.break_loot_box(pid, spec, node_pos);
                    }
                }
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }
}
