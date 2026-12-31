//! Seeds a player plants, their growth and their harvest.

use std::collections::HashMap;

use bevy::prelude::*;

use crate::config::{ItemCfgEntry, SavedPlant};
use crate::net::protocol::{
    MAX_VIEWER_PLANTS, NOTICE_CANNOT_PLANT_HERE, NOTICE_CANNOT_PLANT_NOW, NOTICE_PLANT_GROWING,
    NOTICE_PLANT_LIMIT, NOTICE_PLANT_PLANTED, NOTICE_SEED_UNSUPPORTED, NetStructureDto,
};
use crate::net::transport::ServerWorld;
use crate::sim::loot::roll_drop_table;
use crate::sim::tables::GameTables;
use crate::third_person_camera::ray_aabb_intersect;
use crate::world_physics::{WATER_SWIM_DEPTH, hand_origin};

/// [designed] The most plants one account has standing, over all maps.
pub(crate) const MAX_PLANTS_PER_ACCOUNT: usize = 50;
/// [designed] How far apart two plants stand at least, and how far ahead a seed goes.
const PLANT_SPACING_M: f32 = 1.0;
const PLANT_AHEAD_M: f32 = 1.2;
/// [designed] The box of a plant that a swing or a blast meets.
const PLANT_HALF_M: f32 = 0.45;
const PLANT_HEIGHT_M: f32 = 1.0;
/// [designed] How far from a plant's box the point of a bullet on it may lie.
const PLANT_HIT_SLACK_M: f32 = 0.5;
/// [designed] The chance that a wild mushroom, nettle or berry also gives a seed of its own.
const WILD_SEED_PERCENT: u64 = 20;

/// The `cfg.CutPlantCfg` rows of the crops a seed grows into. The event and paid plants
/// (6-9, 20, 22-24) are left out [designed].
pub(crate) fn is_crop_row(row: i32) -> bool {
    matches!(row, 10..=19 | 101..=103)
}

/// The `cfg.CutPlantCfg` row a seed names: `extras[0]` of an item of type 112 [observed].
pub(crate) fn seed_row(item: &ItemCfgEntry) -> Option<i32> {
    (item.item_type == 112).then(|| item.extras.first().map(|&row| row as i32)).flatten()
}

fn plant_box(pos: Vec3) -> (Vec3, Vec3) {
    let min = pos - Vec3::new(PLANT_HALF_M, 0.0, PLANT_HALF_M);
    (min, pos + Vec3::new(PLANT_HALF_M, PLANT_HEIGHT_M, PLANT_HALF_M))
}

/// How far along `ray`, within `reach`, it meets the box of a plant standing at `pos`.
pub(crate) fn plant_distance(pos: Vec3, ray: Ray3d, reach: f32) -> Option<f32> {
    let (min, max) = plant_box(pos);
    ray_aabb_intersect(ray.origin, *ray.direction, min, max, reach)
}

/// The nearest of the client's plants that `ray` meets within `reach`: its id and how far.
pub(crate) fn nearest_plant(plants: &HashMap<u32, ReplicatedPlant>, ray: Ray3d, reach: f32) -> Option<(u32, f32)> {
    plants
        .values()
        .filter_map(|plant| Some((plant.id, plant_distance(plant.pos, ray, reach)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// The model of a plant of `cfg.CutPlantCfg` row `row`, sown or grown: the bundle the row
/// names, as exported to `world_prefabs`.
pub(crate) fn plant_model(tables: &GameTables, row: i32, grown: bool) -> Option<String> {
    let plant = tables.cut_plants.iter().find(|plant| plant.id == row)?;
    let bundle = if grown { &plant.grown_up_model } else { &plant.seed_model };
    let stem = bundle.strip_suffix(".ab")?.rsplit('/').next()?;
    Some(format!("world_prefabs/{stem}.glb"))
}

/// A plant of the hosted world. It belongs to an account, so it keeps its owner while the
/// player is away.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerPlant {
    pub id: u32,
    pub account: String,
    /// The `cfg.CutPlantCfg` row.
    pub row: i32,
    pub pos: Vec3,
    /// Seconds until it is grown.
    pub grow_secs: f32,
}

/// What a client knows of a plant. It travels in `FieldSync` with the crop row as its part id
/// and the seconds until grown as its store.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReplicatedPlant {
    pub id: u32,
    pub owner_id: u16,
    pub row: i32,
    pub pos: Vec3,
    pub grow_secs: u32,
}

impl ServerWorld {
    /// Plants the seed `item_id` of the bag in front of the player, or says why not.
    pub(crate) fn plant_seed(&mut self, pid: u16, item_id: i32) {
        let Some(row) = self.craft_catalog.item(item_id).and_then(seed_row) else {
            return;
        };
        let refuse = |world: &mut Self, code| world.pending_notices.push((pid, code, 0));
        let Some(p) = self.players.get(&pid) else {
            return;
        };
        if p.hp == 0 || p.inventory.amount(item_id) < 1 {
            return;
        }
        if !is_crop_row(row) || !self.tables.cut_plants.iter().any(|plant| plant.id == row) {
            return refuse(self, NOTICE_SEED_UNSUPPORTED);
        }
        if p.prone
            || !p.grounded
            || self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH
            || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid)
        {
            return refuse(self, NOTICE_CANNOT_PLANT_NOW);
        }
        let account = p.account_name.clone();
        let standing = self.plants.iter().filter(|plant| plant.account == account).count();
        if standing + self.plants_elsewhere.get(&account).copied().unwrap_or(0) >= MAX_PLANTS_PER_ACCOUNT {
            return refuse(self, NOTICE_PLANT_LIMIT);
        }
        let (feet, hand) = (p.pos, hand_origin(p.pos, false, p.crouch));
        let ahead = feet.xz() + Vec2::new(p.yaw.sin(), p.yaw.cos()) * PLANT_AHEAD_M;
        let spot = Vec3::new(ahead.x, self.terrain.ground_y(ahead.x, ahead.y), ahead.y);
        if !self.has_room_for_plant(feet, hand, spot) {
            return refuse(self, NOTICE_CANNOT_PLANT_HERE);
        }
        let grow_secs = self.tables.cut_plants.iter().find(|plant| plant.id == row).map_or(0, |plant| plant.grown_up_time);
        if !self.players.get_mut(&pid).is_some_and(|p| p.spend(&[(item_id, 1)])) {
            return;
        }
        let id = self.next_build_id;
        self.next_build_id = self.next_build_id.wrapping_add(1);
        self.plants.push(ServerPlant { id, account, row, pos: spot, grow_secs: grow_secs.max(0) as f32 });
        self.pending_notices.push((pid, NOTICE_PLANT_PLANTED, 0));
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// [designed] A plant goes into the ground the player stands on: dry, clear of other
    /// plants, nodes and buildings, and not behind a wall.
    fn has_room_for_plant(&self, feet: Vec3, hand: Vec3, spot: Vec3) -> bool {
        let (min, max) = self.terrain.playable_bounds_xz(240.0);
        let low = spot + Vec3::Y * 0.3;
        (feet.y - self.terrain.ground_y(feet.x, feet.z)).abs() <= 0.6
            && (spot.y - feet.y).abs() <= 1.0
            && self.terrain.water_depth(spot) <= 0.0
            && spot.xz().cmpge(min).all()
            && spot.xz().cmple(max).all()
            && !self.plants.iter().any(|plant| plant.pos.xz().distance(spot.xz()) < PLANT_SPACING_M)
            && !self.structures.iter().any(|structure| {
                let (low_corner, high_corner) = structure.world_aabb();
                spot.x >= low_corner.x
                    && spot.x <= high_corner.x
                    && spot.z >= low_corner.z
                    && spot.z <= high_corner.z
                    && low_corner.y < spot.y + PLANT_HEIGHT_M
                    && high_corner.y > spot.y - 0.5
            })
            // A felled tree or a mined ore comes back where it stood.
            && !self.nodes.near(spot.xz(), 0.5).any(|node| node.closest_point(low).distance(low) < 0.5)
            && !self.is_blocked(hand, low, 0.0)
    }

    /// Puts back the saved plants of `account` that stand on the loaded map, in place of
    /// those of the account that are here.
    pub(crate) fn restore_plants(&mut self, account: &str, saved: &[SavedPlant]) {
        self.plants.retain(|plant| plant.account != account);
        let map_id = self.terrain.map_id;
        let (here, elsewhere): (Vec<_>, Vec<_>) =
            saved.iter().filter(|entry| is_crop_row(entry.row)).partition(|entry| entry.map_id == map_id);
        self.plants_elsewhere.insert(account.to_owned(), elsewhere.len());
        for entry in here.into_iter().take(MAX_PLANTS_PER_ACCOUNT) {
            let pos = Vec3::new(entry.x, entry.y, entry.z);
            if !pos.is_finite() {
                continue;
            }
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            self.plants.push(ServerPlant { id, account: account.to_owned(), row: entry.row, pos, grow_secs: entry.grow_secs as f32 });
        }
    }

    pub(crate) fn step_plants(&mut self, dt: f32) {
        for plant in &mut self.plants {
            if plant.grow_secs > 0.0 {
                plant.grow_secs = (plant.grow_secs - dt).max(0.0);
                if plant.grow_secs <= 0.0 {
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }
    }

    /// The plants a viewer at `from` is told of, the nearest up to the cap, in the order of
    /// their ids so that a page keeps its plants as the viewer walks.
    pub(crate) fn plant_rows(&self, from: Vec3) -> Vec<NetStructureDto> {
        let mut near: Vec<_> = self.plants.iter().map(|plant| (plant.pos.distance_squared(from), plant)).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MAX_VIEWER_PLANTS);
        near.sort_by_key(|(_, plant)| plant.id);
        near.into_iter()
            .map(|(_, plant)| NetStructureDto {
                id: plant.id,
                owner_id: self
                    .players
                    .values()
                    .find(|player| !player.is_bot && player.account_name == plant.account)
                    .map_or(0, |player| player.player_id),
                part_id: plant.row,
                yaw_deg: 0,
                flags: NetStructureDto::FLAG_MAY_USE,
                pos: plant.pos.to_array(),
                hp: 1,
                max_hp: 1,
                store: plant.grow_secs.ceil() as u32,
            })
            .collect()
    }

    /// The nearest plant that a swing along `ray` meets within `reach`: its id, how far it
    /// is and the point.
    pub(crate) fn plant_on_ray(&self, ray: Ray3d, reach: f32) -> Option<(u32, f32, Vec3)> {
        self.plants
            .iter()
            .filter_map(|plant| {
                let distance = plant_distance(plant.pos, ray, reach)?;
                Some((plant.id, distance, ray.get_point(distance)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// [designed] Where there is no raiding, a plant is harmed only by who planted it, and on
    /// a personal base also by the owner of the base, so that a visitor's seeds can be cleared.
    fn may_harm_plant(&self, pid: u16, plant: &ServerPlant) -> bool {
        self.battle_rules.raid_enabled
            || self.players.get(&pid).is_some_and(|player| {
                player.account_name == plant.account || self.base_owner.as_ref() == Some(&player.account_name)
            })
    }

    /// A swing on a plant: a grown one is cut and gives the drop table of its
    /// `cfg.CutPlantCfg` row; an ungrown one stays [designed].
    pub(crate) fn cut_plant(&mut self, pid: u16, id: u32) {
        let Some(index) = self.plants.iter().position(|plant| plant.id == id) else {
            return;
        };
        let plant = &self.plants[index];
        if !self.may_harm_plant(pid, plant) {
            return;
        }
        if plant.grow_secs > 0.0 {
            self.pending_notices.push((pid, NOTICE_PLANT_GROWING, plant.grow_secs.ceil() as i32));
            return;
        }
        let row = plant.row;
        self.plants.remove(index);
        self.spend_needs(pid, self.combat_consts.needs.cut_plant);
        self.world_rev = self.world_rev.wrapping_add(1);
        let Some(drop_id) = self.tables.cut_plants.iter().find(|plant| plant.id == row).map(|plant| plant.drop_id) else {
            return;
        };
        let gather = i32::from(self.battle_rules.gather_multiplier.max(1));
        let stacks = roll_drop_table(&self.tables, &self.craft_catalog, drop_id, &mut self.loot_rng);
        if let Some(player) = self.players.get_mut(&pid) {
            for (item_id, num) in stacks {
                player.grant(&self.craft_catalog, &[(item_id, num.saturating_mul(gather))]);
            }
        }
    }

    /// A bullet on a plant, as the client reports it: with a queued shot of the player that
    /// reaches `pos`, the plant is gone, grown or not.
    pub(crate) fn op_hit_plant(&mut self, pid: u16, id: u32, pos: [f32; 3]) {
        let point = Vec3::from_array(pos);
        let Some(index) = self.plants.iter().position(|plant| plant.id == id) else {
            return;
        };
        let (min, max) = plant_box(self.plants[index].pos);
        if point.clamp(min, max).distance(point) > PLANT_HIT_SLACK_M
            || !self.may_harm_plant(pid, &self.plants[index])
            || !self.take_direct_hit(pid, point)
        {
            return;
        }
        self.plants.remove(index);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// [designed] Damage removes a plant: a bullet, or here a blast that reaches it. Monsters
    /// and vehicles leave plants alone.
    pub(crate) fn burn_plants(&mut self, pid: u16, reached: &[u32]) {
        let burnt: Vec<u32> = self
            .plants
            .iter()
            .filter(|plant| reached.contains(&plant.id) && self.may_harm_plant(pid, plant))
            .map(|plant| plant.id)
            .collect();
        if !burnt.is_empty() {
            self.plants.retain(|plant| !burnt.contains(&plant.id));
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// The seed that a wild plant with the drop table `drop_id` may also give: the one whose
    /// crop has the same table [designed rule over observed rows].
    fn wild_seed_item(&self, drop_id: i32) -> Option<i32> {
        self.craft_catalog
            .items
            .values()
            .filter(|item| {
                seed_row(item).is_some_and(|row| {
                    is_crop_row(row)
                        && self.tables.cut_plants.iter().any(|plant| plant.id == row && plant.drop_id == drop_id)
                })
            })
            .map(|item| item.id)
            .min()
    }

    /// The seed a picked wild plant gives besides its yield, if the roll allows.
    pub(crate) fn roll_wild_seed(&mut self, drop_id: i32) -> Option<i32> {
        let seed = self.wild_seed_item(drop_id)?;
        (self.loot_rng.below(100) < WILD_SEED_PERCENT).then_some(seed)
    }
}
