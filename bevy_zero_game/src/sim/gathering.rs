//! Resource nodes: harvesting and respawn.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::config::SavedSuperOre;
use crate::net::protocol::{
    NOTICE_NO_COLLECTOR, NOTICE_NO_FUEL, NOTICE_NO_ORE_FOR_DETECTOR, NOTICE_SUPER_ORE_MADE,
};
use crate::net::transport::ServerWorld;
use crate::sim::loot::roll_drop_table;
use crate::sim::tables::GameTables;
use crate::sim::{
    COPPER_ORE_ITEM_ID, ENERGY_ORE_ITEM_ID, FUEL_ITEM_ID, IRON_ORE_ITEM_ID, REFINED_ORE_ITEM_ID,
    STONE_ITEM_ID, SULFUR_ORE_ITEM_ID, TITANIUM_ORE_ITEM_ID, WOOD_ITEM_ID,
};
use crate::survival::HotbarItem;
use crate::world_physics::ResourceNodeKind;

/// [observed Consts.GUIDE_ISLAND_*_ATTACK; only the tutorial's MockServer reads them] The
/// percent of a node's HP that one hit takes, which pays the same share of the node's total.
const HAND_PERCENT: u32 = 10;
const CLOSE_WEAPON_PERCENT: u32 = 15;
const LIGHT_GUN_PERCENT: u32 = 20;
const ROCKET_PERCENT: u32 = 100;
/// [designed] The same for an axe.
const AXE_PERCENT: u32 = 25;
/// [observed Consts.GUIDE_ISLAND_TREE_TOTAL_OUTPUT and GUIDE_ISLAND_ROCK_TOTAL_OUTPUT] What
/// a whole tree or ore node gives.
const NODE_TOTAL_OUTPUT: i32 = 400;
/// [designed] What a whole titanium node gives: the only scale seen is a paid pack of 40 or
/// 130 titanium ore against 16000 to 36000 sulfur ore.
const TITANIUM_NODE_YIELD: i32 = 40;
/// [designed] The percent of an iron node's total that comes as refined ore.
const REFINED_ORE_PERCENT: i32 = 10;
/// The bare hand in the tool lists of `cfg.MineCfg` and `cfg.TreeCfg` [observed `HandAttack`:
/// its item id is -1].
const HAND_TOOL_ID: i32 = -1;
const HAMMER_ID: i32 = 51011;
const KNIFE_ID: i32 = 51015;
/// [designed] What a whole energy node and a whole copper node give; unknown in the original.
const ENERGY_NODE_YIELD: i32 = 40;
const COPPER_NODE_YIELD: i32 = 100;
/// [designed] The fuel that an energy node takes, at its first hit.
const ENERGY_NODE_FUEL: i32 = 1;
/// [designed] How far from a node's box the point of a bullet or blast on it may lie.
pub(crate) const NODE_HIT_SLACK_M: f32 = 0.75;

/// [designed] How far from a node's box the player may stand to use the detector on it.
const DETECTOR_REACH_M: f32 = 3.0;

/// The tools `cfg` lists for an ore, a tree or a cactus; `None` for a plant or a box, which
/// no list names. The client takes every tree row together [observed `Battle.Awake`].
fn listed_tools(kind: ResourceNodeKind) -> Option<Vec<i32>> {
    let tables = GameTables::shared();
    let tools: Vec<i32> = if let Some(row) = kind.mine_id() {
        let mine = tables.mines.iter().find(|mine| mine.id == row)?;
        mine.mine_tool_infos.iter().map(|tool| tool.tool_item_id).collect()
    } else if kind.is_tree() {
        tables.trees.iter().flat_map(|tree| &tree.cut_tree_tool_infos).map(|tool| tool.cut_tree_tool_item_id).collect()
    } else {
        return None;
    };
    Some(tools)
}

/// Whether `hit` takes anything from a node of `kind`. A close weapon that the node's list does
/// not name takes nothing [observed `HandAttack`: it sends no `CMine` or `CCutTree`].
pub(crate) fn gathers(kind: ResourceNodeKind, hit: NodeHit) -> bool {
    // [designed] Coral is picked by the bare hand alone, so it takes a dive: no bullet,
    // blast or weapon gets it from above the water.
    if kind == ResourceNodeKind::Coral {
        return hit == NodeHit::Hand;
    }
    let Some(tools) = listed_tools(kind) else {
        return true;
    };
    // [designed] Titanium, energy and copper ore take their tool: the lists hold the bare hand
    // too, but the game's own words ask for the tool.
    let locked = matches!(
        kind.base_ore(),
        ResourceNodeKind::TitaniumOre | ResourceNodeKind::EnergyOre | ResourceNodeKind::CopperOre
    );
    match hit {
        NodeHit::Hand => !locked && tools.contains(&HAND_TOOL_ID),
        // [designed] Bullets and blasts gather; the original server's rule is unknown.
        NodeHit::Gun | NodeHit::Rocket => !locked,
        NodeHit::Hammer => tools.contains(&HAMMER_ID),
        NodeHit::Knife => tools.contains(&KNIFE_ID),
        NodeHit::Tool(id) => tools.contains(&id),
    }
}

/// The tool to name to one whose `hit` takes nothing from the node: the first its list names.
pub(crate) fn needed_tool(kind: ResourceNodeKind, hit: NodeHit) -> Option<i32> {
    if gathers(kind, hit) {
        return None;
    }
    listed_tools(kind)?.into_iter().find(|&id| id > 0)
}

/// What hits a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeHit {
    Hand,
    Hammer,
    Knife,
    /// A gathering tool in hand, by its item id.
    Tool(i32),
    /// Any gun that does not explode.
    Gun,
    Rocket,
}

impl NodeHit {
    /// The hit that the held item makes.
    pub(crate) fn of(held: HotbarItem) -> Self {
        match held {
            HotbarItem::Hammer => Self::Hammer,
            HotbarItem::Knife => Self::Knife,
            HotbarItem::Tool(id) => Self::Tool(id),
            HotbarItem::Firearm(_) => Self::Gun,
            _ => Self::Hand,
        }
    }

    fn percent(self) -> u32 {
        match self {
            Self::Hand => HAND_PERCENT,
            Self::Hammer | Self::Knife => CLOSE_WEAPON_PERCENT,
            Self::Tool(_) => AXE_PERCENT,
            Self::Gun => LIGHT_GUN_PERCENT,
            Self::Rocket => ROCKET_PERCENT,
        }
    }

    /// [designed] The HP of `cfg.BoxCfg` that a box or barrel loses to it.
    fn box_damage(self) -> u16 {
        match self {
            Self::Hand | Self::Gun => 22,
            Self::Hammer | Self::Tool(_) => 42,
            Self::Knife => 30,
            Self::Rocket => u16::MAX,
        }
    }
}

/// What a node with `hp` of `max_hp` left has already given of `total`.
fn given(hp: u16, max_hp: u16, total: i32) -> i32 {
    let taken = i64::from(max_hp.saturating_sub(hp));
    (i64::from(total) * taken / i64::from(max_hp.max(1))) as i32
}

impl ServerWorld {
    pub(crate) fn step_nodes(&mut self, dt: f32) {
        for node in self.nodes.iter_mut() {
            if node.hp == 0 && node.respawn_secs > 0.0 {
                node.respawn_secs = (node.respawn_secs - dt).max(0.0);
                if node.respawn_secs <= 0.0 {
                    // A mined super ore comes back as the plain one.
                    if node.kind.base_ore() != node.kind {
                        node.kind = node.kind.base_ore();
                        node.max_hp = node.kind.max_hp();
                    }
                    node.hp = node.max_hp;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }
    }

    /// The detector on the nearest ore in reach that has a super ore: it is spent, and the
    /// node becomes the super ore at full HP. The cfg's `cd` of 60 is not applied, as what
    /// it counts is unknown.
    pub(crate) fn use_detector(&mut self, pid: u16, detector_id: i32) {
        let Some(player) = self.players.get(&pid) else {
            return;
        };
        if player.hp == 0 || player.inventory.amount(detector_id) < 1 {
            return;
        }
        let (at, feet) = (player.pos + Vec3::Y, player.pos.xz());
        let found = self
            .nodes
            .near(feet, DETECTOR_REACH_M)
            .filter(|node| node.hp > 0)
            .filter_map(|node| Some((node.closest_point(at).distance(at), node.id, node.kind.super_ore()?)))
            .filter(|(distance, ..)| *distance <= DETECTOR_REACH_M)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, id, super_ore)) = found else {
            self.pending_notices.push((pid, NOTICE_NO_ORE_FOR_DETECTOR, 0));
            return;
        };
        if !self.players.get_mut(&pid).is_some_and(|player| player.spend(&[(detector_id, 1)])) {
            return;
        }
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) {
            (node.kind, node.max_hp, node.respawn_secs) = (super_ore, super_ore.max_hp(), 0.0);
            node.hp = node.max_hp;
        }
        self.pending_notices.push((pid, NOTICE_SUPER_ORE_MADE, 0));
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// Makes the saved super ores of the loaded map out of their nodes again.
    pub(crate) fn restore_super_ores(&mut self, saved: &[SavedSuperOre]) {
        let map_id = self.terrain.map_id;
        let saved: HashMap<u16, &SavedSuperOre> =
            saved.iter().filter(|ore| ore.map_id == map_id).map(|ore| (ore.node_id, ore)).collect();
        if saved.is_empty() {
            return;
        }
        for node in self.nodes.iter_mut() {
            let Some(ore) = saved.get(&node.id) else {
                continue;
            };
            let Some(kind) = node.kind.base_ore().super_ore().filter(|kind| kind.mine_id() == Some(ore.row)) else {
                continue;
            };
            (node.kind, node.max_hp, node.respawn_secs) = (kind, kind.max_hp(), 0.0);
            node.hp = ore.hp.clamp(1, node.max_hp);
        }
    }

    /// A bullet on a node, as the client reports it: it gathers only as a queued shot of
    /// the player that reaches `pos`. A swing gathers in `resolve_melee`.
    pub(crate) fn op_harvest_node(&mut self, pid: u16, target_id: u32, pos: [f32; 3]) {
        let point = Vec3::from_array(pos);
        let Ok(node_id) = u16::try_from(target_id) else {
            return;
        };
        let on_node = self.nodes.iter().any(|node| {
            node.id == node_id
                && node.hp > 0
                && node.closest_point(point).distance(point) <= NODE_HIT_SLACK_M
        });
        if on_node && self.take_gathering_shot(pid, point) {
            self.hit_node(pid, node_id, NodeHit::Gun);
        }
    }

    /// One hit of `hit` on a standing node: the player is paid for the share it takes.
    pub(crate) fn hit_node(&mut self, pid: u16, node_id: u16, hit: NodeHit) {
        let Some(fuel) = self.players.get(&pid).map(|player| player.inventory.amount(FUEL_ITEM_ID)) else {
            return;
        };
        let Some(node) = self.nodes.iter_mut().find(|n| n.id == node_id && n.hp > 0) else {
            return;
        };
        let (kind, pos, before, max_hp) = (node.kind, node.pos, node.hp, node.max_hp);
        // A super ore takes the tool, the hits and the fuel of the ore it was made from.
        let base = kind.base_ore();
        if !gathers(kind, hit) {
            // A swing says why; a bullet or a blast does nothing.
            if base == ResourceNodeKind::EnergyOre && !matches!(hit, NodeHit::Gun | NodeHit::Rocket) {
                self.pending_notices.push((pid, NOTICE_NO_COLLECTOR, 0));
            }
            return;
        }
        // The hit that starts a whole node pays for all of it, as a damaged node never heals.
        let starts_energy_node = base == ResourceNodeKind::EnergyOre && before == max_hp;
        // [designed] A hit takes from a super ore what it takes from its plain ore, so the
        // super HP is that many times the hits and the total; the original's is unknown.
        let plain_hp = if base == kind { max_hp } else { base.max_hp() };
        if starts_energy_node && fuel < ENERGY_NODE_FUEL {
            self.pending_notices.push((pid, NOTICE_NO_FUEL, 0));
            return;
        }
        let damage = if kind.loot_box().is_some() {
            hit.box_damage()
        } else if kind.plant_id().is_some() {
            max_hp
        } else {
            (u32::from(plain_hp) * hit.percent()).div_ceil(100).min(u32::from(u16::MAX)) as u16
        };
        // A swing at a node costs hunger and thirst [observed ARM64 `HandAttack`]; a box is
        // not gathering [designed].
        let needs = self.combat_consts.needs;
        let cost = match base {
            _ if matches!(hit, NodeHit::Gun | NodeHit::Rocket) || kind.loot_box().is_some() => None,
            _ if kind.plant_id().is_some() => Some(needs.cut_plant),
            ResourceNodeKind::PineTree | ResourceNodeKind::PalmTree | ResourceNodeKind::MapTree(..) | ResourceNodeKind::MapCactus(..) => {
                Some(needs.cut_tree)
            }
            _ => Some(needs.mine),
        };
        node.hp = node.hp.saturating_sub(damage);
        let after = node.hp;
        if after == 0 {
            let [low, high] = self.node_respawn_secs;
            node.respawn_secs = low + self.loot_rng.unit() * (high - low);
        }
        let gather = i32::from(self.battle_rules.gather_multiplier.max(1));
        let paid = |total| (given(after, max_hp, total) - given(before, max_hp, total)) * gather;
        let plain_total = match base {
            ResourceNodeKind::TitaniumOre => TITANIUM_NODE_YIELD,
            ResourceNodeKind::EnergyOre => ENERGY_NODE_YIELD,
            ResourceNodeKind::CopperOre => COPPER_NODE_YIELD,
            _ => NODE_TOTAL_OUTPUT,
        };
        let supers = i32::from(max_hp / plain_hp.max(1)).max(1);
        let total = plain_total * supers;
        let share = paid(total);
        let gained = match base {
            ResourceNodeKind::PineTree
            | ResourceNodeKind::PalmTree
            | ResourceNodeKind::MapTree(..)
            | ResourceNodeKind::MapCactus(..) => vec![(WOOD_ITEM_ID, share)],
            ResourceNodeKind::StoneOre => vec![(STONE_ITEM_ID, share)],
            ResourceNodeKind::IronOre => {
                let refined = paid(total * REFINED_ORE_PERCENT / 100);
                vec![(IRON_ORE_ITEM_ID, share - refined), (REFINED_ORE_ITEM_ID, refined)]
            }
            ResourceNodeKind::TitaniumOre => vec![(TITANIUM_ORE_ITEM_ID, share)],
            ResourceNodeKind::SulfurOre => vec![(SULFUR_ORE_ITEM_ID, share)],
            ResourceNodeKind::EnergyOre => {
                if starts_energy_node && let Some(player) = self.players.get_mut(&pid) {
                    player.spend(&[(FUEL_ITEM_ID, ENERGY_NODE_FUEL)]);
                }
                vec![(ENERGY_ORE_ITEM_ID, share)]
            }
            ResourceNodeKind::CopperOre => vec![(COPPER_ORE_ITEM_ID, share)],
            ResourceNodeKind::Nettle
            | ResourceNodeKind::Berry
            | ResourceNodeKind::Mushroom
            | ResourceNodeKind::Coral => self.plant_yield(kind),
            // `base` is never a super ore.
            ResourceNodeKind::SuperOre(_) => Vec::new(),
            // A box gives only when it breaks.
            ResourceNodeKind::LootBox(_) => {
                if after == 0 && let Some(spec) = kind.loot_box() {
                    self.break_loot_box(pid, spec, pos);
                }
                Vec::new()
            }
        };
        if let Some(player) = self.players.get_mut(&pid) {
            for stack in gained.into_iter().filter(|(_, num)| *num > 0) {
                player.grant(&self.craft_catalog, &[stack]);
            }
        }
        if let Some(cost) = cost {
            self.spend_needs(pid, cost);
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// What a picked plant gives: a roll of the table of its `cfg.CutPlantCfg` row.
    fn plant_yield(&mut self, kind: ResourceNodeKind) -> Vec<(i32, i32)> {
        let Some(row) = self.tables.cut_plants.iter().find(|row| Some(row.id) == kind.plant_id()) else {
            return Vec::new();
        };
        let gather = i32::from(self.battle_rules.gather_multiplier.max(1));
        let drop_id = row.drop_id;
        let mut stacks = roll_drop_table(&self.tables, &self.craft_catalog, drop_id, &mut self.loot_rng);
        for stack in &mut stacks {
            stack.1 = stack.1.saturating_mul(gather);
        }
        // One seed, however much the plant gave.
        stacks.extend(self.roll_wild_seed(drop_id).map(|seed| (seed, 1)));
        stacks
    }
}
