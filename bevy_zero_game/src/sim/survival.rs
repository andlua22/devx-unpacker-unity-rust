//! Player needs and consumables: hunger and thirst, air, warmth, healing, food and drawings.

use bevy::prelude::*;

use crate::net::transport::ServerWorld;
use crate::settings::{medicine_heal, nutrition};
use crate::sim::tables::UseItemRow;
use crate::sim::ids::part_id;
use crate::sim::tables::GameTables;
use crate::sim::{DamageKind, DamageSource};
use crate::world_physics::{BuildPieceKind, ReplicatedStructure, TerrainColliderGrid, WATER_SWIM_DEPTH};

/// Deeper than this the head is under: the air goes.
pub(crate) const UNDER_WATER_DEPTH: f32 = WATER_SWIM_DEPTH + 0.55;
/// The original draws its drink line from 2 m over the feet down to them, 1 m ahead.
/// [observed ARM64 `Battle.NearWater`]
const DRINK_REACH_M: f32 = 2.0;
/// [designed] A running furnace or generator warms as the weakest row of `cfg.HeatEffectCfg`;
/// how much the original's sources give is unknown.
const HEAT_OF_A_SOURCE: u8 = 10;

/// The clocks of a player's needs. Hunger and thirst themselves are on `ServerPlayer`.
/// An item being used.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ItemUse {
    pub item_id: i32,
    /// Seconds to the end, and of the whole use.
    pub left: f32,
    pub total: f32,
    /// What the walk is multiplied by meanwhile.
    pub speed: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct Vitals {
    /// Air left, out of `MAX_LUNG_VOLUME`.
    pub lung: f32,
    /// The warmth the player stands in; 0 = none.
    pub heat: u8,
    starving: f32,
    parched: f32,
    drowning: f32,
    warming: f32,
}

impl Default for Vitals {
    fn default() -> Self {
        Self { lung: 100.0, heat: 0, starving: 0.0, parched: 0.0, drowning: 0.0, warming: 0.0 }
    }
}

/// How many whole periods of `every` seconds a clock that runs has reached; one that does not
/// run starts again.
fn periods(clock: &mut f32, runs: bool, dt: f32, every: f32) -> u16 {
    if !runs {
        *clock = 0.0;
        return 0;
    }
    *clock += dt;
    // The slack takes up the rounding of a sum of ticks.
    let passed = ((*clock + 1e-3) / every) as u16;
    *clock -= f32::from(passed) * every;
    passed
}

/// Whether one can drink at `pos`: water stands over the feet here or a little ahead towards
/// +Z, and no deeper than the drink line reaches. [observed ARM64 `Battle.NearWater`]
pub(crate) fn near_water(terrain: &TerrainColliderGrid, pos: Vec3) -> bool {
    [0.0, 0.5, 1.0].into_iter().any(|ahead| {
        let depth = terrain.water_depth(pos + Vec3::Z * ahead);
        depth > 0.0 && depth < DRINK_REACH_M
    })
}

/// Whether the water at `pos` is fresh: strictly inside the map's rectangle of
/// `cfg.MapCfg` [observed ARM64 `Battle.NearFreshWater`], whose x runs against ours
/// [inferred]. Anywhere else it counts as sea [inferred].
pub(crate) fn fresh_water(tables: &GameTables, map_id: i32, pos: Vec3) -> bool {
    tables.maps.iter().find(|row| row.id == map_id).is_some_and(|row| {
        let x = -pos.x;
        x > row.fresh_water_rect_x
            && x < row.fresh_water_rect_x + row.fresh_water_rect_width
            && pos.z > row.fresh_water_rect_z
            && pos.z < row.fresh_water_rect_z + row.fresh_water_rect_height
    })
}

impl ServerWorld {
    pub(crate) fn step_needs(&mut self, dt: f32) {
        let needs = self.combat_consts.needs;
        let warmed: Vec<(u16, u8)> = self
            .players
            .values()
            .filter(|player| !player.is_bot && player.hp > 0)
            .map(|player| (player.player_id, self.heat_at(player.pos)))
            .collect();
        let mut hurt = Vec::new();
        for (pid, heat) in warmed {
            let row = self.tables.heat_effects.iter().filter(|row| row.id <= i32::from(heat)).max_by_key(|row| row.id);
            let Some(player) = self.players.get_mut(&pid) else {
                continue;
            };
            player.hunger = (player.hunger - dt / needs.hunger_secs).max(0.);
            player.thirst = (player.thirst - dt / needs.thirst_secs).max(0.);
            let vitals = &mut player.vitals;
            let under = self.terrain.water_depth(player.pos) > UNDER_WATER_DEPTH;
            let air = if under { -needs.lung_use } else { needs.lung_gain };
            vitals.lung = (vitals.lung + air * dt).clamp(0.0, needs.lung_max);
            let drowned = periods(&mut vitals.drowning, vitals.lung <= 0.0, dt, 1.0 / needs.drown_hp);
            let damage = periods(&mut vitals.starving, player.hunger <= 0.0, dt, needs.starve_secs)
                + periods(&mut vitals.parched, player.thirst <= 0.0, dt, needs.parch_secs)
                + drowned;
            vitals.heat = if row.is_some() { heat } else { 0 };
            if periods(&mut vitals.warming, row.is_some(), dt, needs.heat_secs) > 0
                && let Some(row) = row
            {
                let hp = u16::try_from(row.restore_hp).unwrap_or(0);
                // Warmth does not mend one who is down.
                if player.downed.is_none() {
                    player.hp = player.hp.saturating_add(hp).min(player.max_hp.max(player.hp));
                }
                player.hunger = (player.hunger + row.restore_hunger as f32).min(needs.hunger_max);
            }
            if damage > 0 {
                let kind = if drowned > 0 { DamageKind::Drown } else { DamageKind::Needs };
                hurt.push((pid, damage, kind));
            }
        }
        for (pid, damage, kind) in hurt {
            self.damage_player(DamageSource::new(kind, pid), pid, damage);
        }
    }

    /// The warmth at `pos`: a lit source within its `cfg.BuildingHeatCfg` radius.
    fn heat_at(&self, pos: Vec3) -> u8 {
        let warms = |part: &ReplicatedStructure| {
            let id = part_id(part.kind, part.tier);
            part.hp > 0
                && self.tables.building_heat.iter().any(|row| {
                    row.id == id && row.is_enable && part.pos.distance(pos) <= row.radius
                })
                && match part.kind {
                    BuildPieceKind::Furnace => self.is_smelting(part.id),
                    // A generator shows as open while it runs.
                    BuildPieceKind::Generator => part.is_open,
                    _ => false,
                }
        };
        if self.structures.iter().any(warms) { HEAT_OF_A_SOURCE } else { 0 }
    }

    /// One drink from the water at the player: fresh water fills, sea water takes away.
    pub(crate) fn op_drink(&mut self, pid: u16) {
        let needs = self.combat_consts.needs;
        let driving = self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid);
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        // The original drinks standing, crouching or swimming [observed ARM64
        // `PlayerController.DrinkWater`].
        if player.hp == 0 || player.prone || driving || player.using.is_some() || player.roll.rolling() || !near_water(&self.terrain, player.pos) {
            return;
        }
        player.thirst = if fresh_water(&self.tables, self.terrain.map_id, player.pos) {
            (player.thirst + needs.drink_fresh).min(needs.thirst_max)
        } else {
            (player.thirst - needs.drink_sea).max(0.0)
        };
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// Takes what an act costs from the player's hunger and thirst.
    pub(crate) fn spend_needs(&mut self, pid: u16, [hunger, thirst]: [f32; 2]) {
        if let Some(player) = self.players.get_mut(&pid).filter(|player| !player.is_bot) {
            player.hunger = (player.hunger - hunger).max(0.0);
            player.thirst = (player.thirst - thirst).max(0.0);
        }
    }

    pub(crate) fn op_learn_drawing(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let drawing_id = target_id as i32;
        if self.craft_catalog.drawing(drawing_id).is_some_and(|d| !self.craft_catalog.makes_account_item(d))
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
        if self.tables.vehicles.iter().any(|row| row.id == item_id) {
            return self.place_vehicle(pid, item_id);
        }
        if let Some(wanted) = self.supply_wanted(pid, item_id) {
            let row = self.tables.use_items.iter().find(|row| row.id == item_id).copied();
            match row {
                Some(row) if wanted => self.start_use(pid, row),
                // A thing with no row in `cfg.UseItemCfg` takes no time.
                None if wanted => self.apply_supply(pid, item_id),
                _ => {}
            }
            return;
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        if self.craft_catalog.drawing(item_id).is_some_and(|d| !self.craft_catalog.makes_account_item(d))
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

    /// Whether `pid` would gain or lose by the medicine or food `item_id`, or `None` for any
    /// other thing.
    fn supply_wanted(&self, pid: u16, item_id: i32) -> Option<bool> {
        let p = self.players.get(&pid)?;
        let item = self.craft_catalog.item(item_id)?;
        if medicine_heal(item, p.max_hp).is_some() {
            return Some(p.hp < p.max_hp);
        }
        let supply = nutrition(item)?;
        let needs = self.combat_consts.needs;
        // A dish that only takes away can be eaten at any time.
        let harmful = supply.hp <= 0. && supply.food <= 0. && supply.water <= 0.;
        Some(
            harmful
                || supply.hp > 0. && p.hp < p.max_hp
                || supply.food > 0. && p.hunger < needs.hunger_max
                || supply.water > 0. && p.thirst < needs.thirst_max,
        )
    }

    /// Takes one `item_id` from the bag and gives what it gives.
    fn apply_supply(&mut self, pid: u16, item_id: i32) {
        let needs = self.combat_consts.needs;
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let Some(item) = self.craft_catalog.item(item_id) else {
            return;
        };
        if let Some(heal) = medicine_heal(item, p.max_hp) {
            if p.spend(&[(item_id, 1)]) {
                p.hp = p.hp.saturating_add(heal).min(p.max_hp);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        } else if let Some(supply) = nutrition(item)
            && p.spend(&[(item_id, 1)])
        {
            p.hunger = (p.hunger + supply.food).clamp(0., needs.hunger_max);
            p.thirst = (p.thirst + supply.water).clamp(0., needs.thirst_max);
            // [DESIGNED] a bad dish never kills: at least 1 HP stays.
            let hp = i32::from(p.hp) + supply.hp as i32;
            p.hp = hp.clamp(1, i32::from(p.max_hp).max(1)) as u16;
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Whether the hands of `pid` are free for a use: alive, not at a wheel and, since nothing
    /// we have can be used under water, not dived [observed ARM64 `UseItemState`].
    fn may_use(&self, pid: u16) -> bool {
        self.players
            .get(&pid)
            .is_some_and(|p| p.hp > 0 && !p.roll.rolling() && self.terrain.water_depth(p.pos) <= UNDER_WATER_DEPTH)
            && !self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid)
    }

    /// Starts the use of an item. Asking again for the one in use changes nothing [observed
    /// ARM64 `UseItemState`]; another one takes its place [designed].
    fn start_use(&mut self, pid: u16, row: UseItemRow) {
        if !self.may_use(pid) {
            return;
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        if p.inventory.amount(row.id) < 1 || p.using.is_some_and(|using| using.item_id == row.id) {
            return;
        }
        let secs = if p.prone { row.lie_use_time } else { row.stand_use_time };
        p.using = Some(ItemUse { item_id: row.id, left: secs, total: secs, speed: row.walk_speed_rate });
        // The hands leave the gun, and its reload with it.
        (p.reloading, p.reload_timer) = (false, 0.0);
    }

    pub(crate) fn op_cancel_use(&mut self, pid: u16) {
        if let Some(p) = self.players.get_mut(&pid) {
            p.using = None;
        }
        // A rescue, and one's own defibrillator, end the same way.
        self.cancel_revival_by(pid);
    }

    /// Runs the uses down; the item is taken and gives its good only at the end.
    pub(crate) fn step_uses(&mut self, dt: f32) {
        let busy: Vec<u16> = self.players.values().filter(|p| p.using.is_some()).map(|p| p.player_id).collect();
        for pid in busy {
            let free = self.may_use(pid);
            let Some(p) = self.players.get_mut(&pid) else {
                continue;
            };
            let Some(mut using) = p.using.take() else {
                continue;
            };
            using.left -= dt;
            if !free || p.inventory.amount(using.item_id) < 1 {
                continue;
            }
            // Half a tick of slack, so that sums of `dt` end on their tick.
            if using.left > dt * 0.5 {
                p.using = Some(using);
            } else {
                self.apply_supply(pid, using.item_id);
            }
        }
    }
}
