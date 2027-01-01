//! Server game rules: `impl ServerWorld` blocks split by domain. The struct itself stays in
//! [`crate::net::transport`].

pub(crate) mod bodies;
pub(crate) mod building;
mod combat;
mod containers;
pub(crate) mod death;
pub(crate) mod downed;
mod electricity;
pub(crate) mod gathering;
pub(crate) mod gear;
pub(crate) mod ids;
pub(crate) mod loot;
pub(crate) mod monsters;
pub(crate) mod planting;
pub(crate) mod rebirth;
pub(crate) mod roll;
pub(crate) mod step;
pub(crate) mod survival;
pub(crate) mod swing;
pub(crate) mod tables;
mod vehicles;

pub(crate) use combat::swing_reach;
pub(crate) use gathering::{NodeHit, gathers, needed_tool};

use bevy::prelude::*;

use crate::bag_mgr::STONE_AXE_ID;
use crate::combat_consts::HitZone;
use crate::crafting::{CraftCatalog, ItemAmount, ItemInventory};
use crate::net::protocol::TICK_HZ;
use crate::net::transport::{ServerPlayer, ServerWorld};
use crate::world_physics::TerrainColliderGrid;

// Speeds on foot (m/s) of the original's client: StandState, StatusMgr and
// CrouchState; the prone one is read off its clip.
pub(crate) const PLAYER_MOVE_SPEED: f32 = 5.0;
pub(crate) const PLAYER_SPRINT_SPEED: f32 = 6.3;
pub(crate) const PLAYER_CROUCH_SPEED: f32 = 3.4;
pub(crate) const PLAYER_CROUCH_SPRINT_SPEED: f32 = 5.0;
pub(crate) const PLAYER_PRONE_SPEED: f32 = 1.26;
/// [DESIGNED] How much of the standing run is left while aiming.
pub(crate) const PLAYER_AIM_SPEED_FACTOR: f32 = 0.70;
/// No sprint for one second after a shot.
pub(crate) const SPRINT_SHOT_PAUSE_TICKS: u32 = TICK_HZ as u32;

/// The HP a fall of more than so many metres costs: 0.2, 0.5 and 0.9 of
/// cfg.ConstsBs HpPlayer (FallState.DoHit). It does not grow with the maximum HP.
pub(crate) const FALL_DAMAGE: [(f32, u16); 3] = [(30.0, 90), (15.0, 50), (8.0, 20)];
/// Water at least this deep takes a fall without harm.
pub(crate) const FALL_SAFE_WATER_DEPTH: f32 = 1.3;

pub(crate) fn fall_damage(drop_m: f32) -> u16 {
    FALL_DAMAGE.iter().find(|(height, _)| drop_m > *height).map_or(0, |&(_, damage)| damage)
}

pub(crate) const WOOD_ITEM_ID: i32 = 50001;
pub(crate) const CLOTH_ITEM_ID: i32 = 50003;
pub(crate) const STONE_ITEM_ID: i32 = 50006;
pub(crate) const IRON_ITEM_ID: i32 = 50008;
pub(crate) const IRON_ORE_ITEM_ID: i32 = 50012;
pub(crate) const SULFUR_ORE_ITEM_ID: i32 = 50014;
pub(crate) const REFINED_ORE_ITEM_ID: i32 = 50015;
pub(crate) const TITANIUM_ORE_ITEM_ID: i32 = 51008;
pub(crate) const ENERGY_ORE_ITEM_ID: i32 = 51007;
pub(crate) const COPPER_ORE_ITEM_ID: i32 = 70074;
/// The super ore detector: the `exploreId` of every `cfg.SuperMineCfg` row [observed].
pub(crate) const SUPER_DETECTOR_ID: i32 = 55014;
pub(crate) const FUEL_ITEM_ID: i32 = 50038;
/// The tool `cfg.MineCfg` names for copper [observed].
pub(crate) const COPPER_PICK_ID: i32 = 55006;
pub(crate) const RIFLE_AMMO_ITEM_ID: i32 = 53202;
pub(crate) const BANDAGE_ITEM_ID: i32 = 55101;
/// How many sacks of kills and of field supplies lie at once.
pub(crate) const MAX_GENERATED_DROPS: usize = 32;
/// [designed] How many piles of broken boxes lie at once: more than the 60 boxes of a map.
pub(crate) const MAX_BOX_PILES: usize = 64;
pub(crate) const MAX_DISCARDED_STACKS: usize = 32;
pub(crate) const STARTER_RED_DOT_BLUEPRINT_ID: i32 = 57008;
pub(crate) const STARTER_HELMET_BLUEPRINT_ID: i32 = 57048;
pub(crate) const STARTER_RED_DOT_OPTIC_ID: i32 = 53601;
pub(crate) const STARTER_HIDE_HELMET_ID: i32 = 54003;

/// Maximum delay between `OP_SPEND_AMMO` and its delayed projectile hit packet.
pub(crate) const SHOT_HIT_WINDOW_TICKS: u32 = (3.5 * TICK_HZ) as u32;
/// [designed] The most shots of one player that may await their hits.
pub(crate) const MAX_PENDING_SHOTS: usize = 64;
/// How far a hit point may be from its victim.
pub(crate) const HIT_RADIUS_M: f32 = 3.0;
/// [designed] A direct hit does this share of its damage to a vehicle.
pub(crate) const VEHICLE_HIT_FACTOR: f32 = 0.65;
/// [designed] A blast loses this share of its damage at the rim of its radius.
pub(crate) const BLAST_EDGE_LOSS: f32 = 0.75;

pub(crate) fn initial_inventory(catalog: &CraftCatalog) -> ItemInventory {
    // Retain existing local-host starter quantities + starter blueprint & gear items for Bag/Learn flows.
    ItemInventory::from_counts(
        catalog,
        [
            (WOOD_ITEM_ID, 120),
            (STONE_ITEM_ID, 60),
            (IRON_ITEM_ID, 25),
            (CLOTH_ITEM_ID, 30),
            (RIFLE_AMMO_ITEM_ID, 60),
            (BANDAGE_ITEM_ID, 2),
            (STARTER_RED_DOT_BLUEPRINT_ID, 1),
            (STARTER_HELMET_BLUEPRINT_ID, 1),
            (STARTER_RED_DOT_OPTIC_ID, 1),
            (STARTER_HIDE_HELMET_ID, 1),
        ].into_iter().chain(crate::bag_mgr::STARTER_HAND_ITEMS.map(|id| (id, 1))),
    )
    .expect("starter inventory uses installed native ItemCfg IDs")
}

pub(crate) fn load_battle_level_thresholds() -> Vec<(u8, u32)> {
    let path = crate::config::resolve_assets_root().join("config/cfg.BattleLevelCfg.json");
    if let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(parsed) = serde_json::from_str::<
            crate::config::DecodedOcFile<crate::config::BattleLevelCfgEntry>,
        >(&raw)
    {
        let mut out: Vec<(u8, u32)> = parsed
            .records
            .into_iter()
            .filter_map(|r| (r.id > 0 && r.exp >= 0).then_some((r.id as u8, r.exp as u32)))
            .collect();
        if !out.is_empty() {
            out.sort_by_key(|(lv, _)| *lv);
            return out;
        }
    }
    vec![(1, 8400), (2, 10500), (3, 12600), (4, 14700), (5, 16800)]
}

/// [designed] Where damage comes from; death messages and building damage read it.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // the ammunition has no reader yet
pub(crate) struct DamageSource {
    pub kind: DamageKind,
    /// Player id, 0 for none.
    pub attacker: u16,
    /// Item ids, 0 for none.
    pub weapon: i32,
    pub ammo: i32,
    pub body_part: Option<HitZone>,
    /// The monster that strikes, for its name.
    pub monster: Option<crate::sim::ids::MonsterRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DamageKind {
    Melee,
    Gun,
    Blast,
    VehicleWeapon,
    Ram,
    Turret,
    Monster,
    Wreck,
    Fall,
    /// Hunger or thirst.
    Needs,
    /// No air.
    Drown,
}

impl DamageSource {
    pub(crate) fn new(kind: DamageKind, attacker: u16) -> Self {
        Self { kind, attacker, weapon: 0, ammo: 0, body_part: None, monster: None }
    }
}

/// The widest ring round the map hub on which a killed player comes back.
pub(crate) const MAX_RESPAWN_RADIUS: f32 = 28.0;

/// The join and map-switch spawn point of `player_id`, on a ring around the map hub.
pub(crate) fn spawn_ring_pos(terrain: &TerrainColliderGrid, player_id: u16) -> Vec3 {
    let hub = terrain.spawn_xz;
    let ring_angle = (f32::from(player_id) * 0.618_034) * std::f32::consts::TAU;
    let spawn_r = 3.0 + (f32::from(player_id % 8)) * 0.45;
    let sx = hub.x + ring_angle.cos() * spawn_r;
    let sz = hub.y + ring_angle.sin() * spawn_r;
    let sy = terrain.ground_y(sx, sz);
    Vec3::new(sx, sy, sz)
}

impl ServerPlayer {
    pub(crate) fn wood(&self) -> u32 {
        self.inventory.amount(WOOD_ITEM_ID) as u32
    }
    pub(crate) fn stone(&self) -> u32 {
        self.inventory.amount(STONE_ITEM_ID) as u32
    }
    pub(crate) fn iron(&self) -> u32 {
        self.inventory.amount(IRON_ITEM_ID) as u32
    }
    pub(crate) fn fiber(&self) -> u32 {
        self.inventory.amount(CLOTH_ITEM_ID) as u32
    }
    pub(crate) fn ammo(&self) -> u16 {
        self.inventory
            .amount(RIFLE_AMMO_ITEM_ID)
            .min(i32::from(u16::MAX)) as u16
    }
    pub(crate) fn bandages(&self) -> u16 {
        self.inventory
            .amount(BANDAGE_ITEM_ID)
            .min(i32::from(u16::MAX)) as u16
    }

    pub(crate) fn grant(&mut self, catalog: &CraftCatalog, items: &[(i32, i32)]) {
        let amounts: Vec<_> = items
            .iter()
            .map(|&(item_id, num)| ItemAmount { item_id, num })
            .collect();
        let _ = self.inventory.add_atomic(catalog, &amounts);
    }

    pub(crate) fn spend(&mut self, items: &[(i32, i32)]) -> bool {
        let amounts: Vec<_> = items
            .iter()
            .filter(|(_, num)| *num > 0)
            .map(|&(item_id, num)| ItemAmount { item_id, num })
            .collect();
        self.inventory.consume_atomic(&amounts).is_ok()
    }
}

impl ServerWorld {
    /// Puts a bot that was killed back `radius` metres from the map hub with `hp` health.
    /// `wrap_angle` reduces the ring angle by TAU first.
    pub(crate) fn respawn(
        &mut self,
        pid: u16,
        radius: f32,
        hp: u16,
        reset_velocity: bool,
        wrap_angle: bool,
    ) {
        let hub = self.terrain.spawn_xz;
        let mut angle = f32::from(pid) * 1.1;
        if wrap_angle {
            angle %= std::f32::consts::TAU;
        }
        let rx = hub.x + angle.cos() * radius;
        let rz = hub.y + angle.sin() * radius;
        let pos = Vec3::new(rx, self.terrain.ground_y(rx, rz), rz);
        self.revive_at(pid, pos, hp, reset_velocity);
    }

    /// Stands a killed player up at `pos` with `hp` health.
    pub(crate) fn revive_at(&mut self, pid: u16, pos: Vec3, hp: u16, reset_velocity: bool) {
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        player.hp = hp;
        // Whatever became of the last one, he has a stone axe again.
        if player.inventory.amount(STONE_AXE_ID) == 0 {
            player.grant(&self.craft_catalog, &[(STONE_AXE_ID, 1)]);
            // A death that leaves no box changes nothing else, and a client takes a bag
            // only under a newer revision.
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        // [designed] One who comes back does so fed, watered and full of air.
        player.hunger = self.combat_consts.needs.hunger_start;
        player.thirst = self.combat_consts.needs.thirst_start;
        player.vitals = survival::Vitals::default();
        player.using = None;
        player.roll = roll::Roll::default();
        if reset_velocity {
            player.velocity = Vec3::ZERO;
        }
        player.fall = None;
        player.pos = pos;
    }

    /// Grants authoritative Battle XP and advances `battle_level` using `cfg.BattleLevelCfg.json`.
    pub fn grant_battle_exp(&mut self, pid: u16, amount: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        p.battle_exp = p.battle_exp.saturating_add(amount);
        for &(lv, req) in &self.battle_level_thresholds {
            if p.battle_exp >= req && p.battle_level < lv {
                p.battle_level = lv;
            }
        }
    }
}
