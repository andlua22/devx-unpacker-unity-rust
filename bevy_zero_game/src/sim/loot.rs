//! Ground loot: rolls of the drop tables, generated sacks, discarded stacks, pickup and
//! expiry.

use bevy::prelude::*;

use crate::config::AirDropBoxCfgEntry;
use crate::crafting::CraftCatalog;
use crate::net::protocol::{
    MAX_SYNC_EFFECTS, MAX_SYNC_SOUNDS, NetEffectBroadcast, NetSoundBroadcast,
};
use crate::net::transport::ServerWorld;
use crate::sim::tables::GameTables;
use crate::sim::{
    BANDAGE_ITEM_ID, COPPER_PICK_ID, MAX_BOX_PILES, MAX_DISCARDED_STACKS, MAX_GENERATED_DROPS,
    RIFLE_AMMO_ITEM_ID, STONE_ITEM_ID, WOOD_ITEM_ID,
};
use crate::world_physics::{
    BASE_MAP_ID, EnemyKind, LootBoxSpec, LootDropKind, ReplicatedLootDrop, airdrop_spots, hand_origin,
    reach_is_clear, sample_surface_height,
};

/// cfg.DropType 3, an item: every row of the box tables has it [observed].
const DROP_TYPE_ITEM: i32 = 3;
/// [designed] What no roll gives here: the event medals 9995..9998, and the motorcycle
/// item 86300, as the port turns no bag item into a vehicle.
pub(crate) const NEVER_DROPPED_IDS: [i32; 5] = [9995, 9996, 9997, 9998, 86300];
/// [designed] The 5.56 rounds a broken box gives beside its table, until each gun
/// takes only its own ammunition.
const BOX_RIFLE_ROUNDS: i32 = 12;
/// The toolbox of `cfg.BoxCfg`.
const TOOLBOX_ID: i32 = 20003;
/// [designed] No drop table of this port, recipe or get-way row gives the copper pick, so
/// a toolbox rolls it.
const COPPER_PICK_PERCENT: u64 = 2;
/// [designed] Neither rescue item has a recipe we know of, so a senior ammo crate and an
/// airdrop may hold each.
const RESCUE_ITEM_PERCENT: u64 = 10;
/// The tables of the airdrop crates, `cfg.AirDropBoxCfg` 2 and 20.
pub(crate) const AIRDROP_TABLES: [i32; 2] = [2510, 120002];

pub(crate) fn add_rescue_items(stacks: &mut Vec<(i32, i32)>, rng: &mut LootRng) {
    for item_id in [crate::sim::downed::PACEMAKER_ID, crate::sim::downed::DEFIBRILLATOR_ID] {
        if rng.below(100) < RESCUE_ITEM_PERCENT {
            stacks.push((item_id, 1));
        }
    }
}

/// The senior ammo crate of `cfg.BoxCfg`.
const SENIOR_AMMO_BOX_ID: i32 = 20007;
/// The drawings of the auto turret, the generator, the battery and the electric turret.
const HARD_DRAWINGS: [i32; 4] = [57188, 57258, 57392, 57331];
/// [designed] The tables of this port nearly never give those drawings, so a senior ammo
/// crate gives one of them this often beside its table.
const HARD_DRAWING_PERCENT: u64 = 10;
/// [designed] No drop table of this port gives the super ore detector (its only drop row is
/// `cfg.DropItemCfg` 3981, whose user is unknown), so a senior ammo crate rolls it.
const SUPER_DETECTOR_PERCENT: u64 = 5;
/// [designed] A broken box, mined ore, felled tree or picked plant stands again after 15 to
/// 30 minutes; tip 104 of the original says so of its base mode [observed text].
pub(crate) const NODE_RESPAWN_SECS: [f32; 2] = [15.0 * 60.0, 30.0 * 60.0];

/// The respawn time of a node: the server setting `BEVY_BOX_RESPAWN_SECS`, one number of
/// seconds for boxes and resource nodes alike, else [`NODE_RESPAWN_SECS`].
pub(crate) fn node_respawn_setting() -> [f32; 2] {
    std::env::var("BEVY_BOX_RESPAWN_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .map_or(NODE_RESPAWN_SECS, |secs| [secs, secs])
}

/// cfg.AirDropBoxCfg 2, 超级空投: the plane's crate and the senior landmark crates
/// [designed choice].
pub(crate) const SUPER_AIRDROP_BOX: i32 = 2;
/// cfg.AirDropBoxCfg 20, 信号枪_低级物资空投: the ordinary landmark crate, a lower
/// tier [designed choice]. Box 1, the ordinary airdrop, has an empty table.
#[cfg(test)]
pub(crate) const FLARE_LOW_SUPPLY_BOX: i32 = 20;
/// [designed] The table of a world boss's crate: the monster rows have no drop field.
const BOSS_CRATE_TABLE: i32 = 2507;
/// [designed] How often a plane drops a super airdrop crate.
pub(crate) const AIRDROP_INTERVAL_SECS: f32 = 20.0 * 60.0;
/// [designed] How long an airdrop crate stays after its lock opens.
const CRATE_STAYS_SECS: f32 = 10.0 * 60.0;
/// [designed] How long a sack, a discarded stack or a boss crate lies.
const DROP_TTL_SECS: f32 = 240.0;
/// [designed] How long a death box lies, and how many at once: the oldest goes first.
pub(crate) const DEATH_BOX_SECS: f32 = 900.0;
pub(crate) const MAX_DEATH_BOXES: usize = 16;

/// A drop with nothing in it yet; the server numbers it.
fn empty_drop(kind: LootDropKind, pos: Vec3) -> ReplicatedLootDrop {
    ReplicatedLootDrop {
        id: 0,
        kind,
        pos,
        stacks: Vec::new(),
        table_id: 0,
        unlock_secs: 0.0,
        discarded: false,
        box_pile: false,
        ttl_secs: DROP_TTL_SECS,
        owner: None,
    }
}

/// [designed] What a kill leaves, and the sack of field supplies: no smelted goods.
pub(crate) fn field_sack(pos: Vec3) -> ReplicatedLootDrop {
    ReplicatedLootDrop {
        stacks: vec![
            (RIFLE_AMMO_ITEM_ID, 15),
            (WOOD_ITEM_ID, 25),
            (STONE_ITEM_ID, 12),
            (BANDAGE_ITEM_ID, 1),
        ],
        ..empty_drop(LootDropKind::DropSack, pos)
    }
}

/// The crate of a `cfg.AirDropBoxCfg` row: it rolls the row's table and opens
/// `unlockTime` seconds after it appears [observed field; meaning inferred].
pub(crate) fn airdrop_crate(row: &AirDropBoxCfgEntry, pos: Vec3) -> ReplicatedLootDrop {
    let kind = if row.id == SUPER_AIRDROP_BOX {
        LootDropKind::SeniorCrate
    } else {
        LootDropKind::NormalCrate
    };
    let unlock_secs = row.unlock_time.max(0) as f32;
    ReplicatedLootDrop {
        table_id: row.drop_id,
        unlock_secs,
        ttl_secs: unlock_secs + CRATE_STAYS_SECS,
        ..empty_drop(kind, pos)
    }
}

/// SplitMix64, for rolls that a seed repeats. [designed]
#[derive(Debug, Clone)]
pub(crate) struct LootRng(u64);

impl LootRng {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// A seed of this run of the program.
    pub(crate) fn from_clock() -> Self {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self(since.map_or(0, |time| time.as_nanos() as u64))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// 0 up to but not `bound`; 0 when `bound` is 0.
    pub(crate) fn below(&mut self, bound: u64) -> u64 {
        self.next_u64().checked_rem(bound).unwrap_or(0)
    }

    /// 0.0 up to but not 1.0.
    pub(crate) fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1_u32 << 24) as f32
    }
}

/// One entry of `entries`, each as likely as its weight. None when no weight is positive.
fn pick_weighted<'a, T>(
    entries: &'a [T],
    weight: impl Fn(&T) -> i32,
    rng: &mut LootRng,
) -> Option<&'a T> {
    let weight = |entry: &T| u64::try_from(weight(entry)).unwrap_or(0);
    let total: u64 = entries.iter().map(&weight).sum();
    let mut left = rng.below(total);
    entries.iter().find(|entry| {
        let hit = left < weight(entry);
        left = left.saturating_sub(weight(entry));
        hit
    })
}

/// The stacks one roll of a `cfg.DropItemCfg` table gives, as (item id, count).
///
/// The roll is [inferred] from the shape of the rows: every fixed drop; then, without
/// `relation`, each detail at `probability` in 10000 gives one of its items by weight;
/// with `relation`, `dropNum` details are picked by weight. An id of
/// [`NEVER_DROPPED_IDS`], an unknown item and an account item are left out without a
/// new roll [designed].
pub(crate) fn roll_drop_table(
    tables: &GameTables,
    catalog: &CraftCatalog,
    table_id: i32,
    rng: &mut LootRng,
) -> Vec<(i32, i32)> {
    let Some(table) = tables.drop_items.iter().find(|row| row.id == table_id) else {
        return Vec::new();
    };
    let mut rolled: Vec<(i32, i32)> = table
        .fix_drops
        .iter()
        .filter(|fix| fix.drop_type == DROP_TYPE_ITEM)
        .map(|fix| (fix.id, fix.value))
        .collect();
    let details: Vec<i32> = if table.relation {
        (0..table.drop_num)
            .filter_map(|_| pick_weighted(&table.detail_ids, |entry| entry.probability, rng))
            .map(|entry| entry.drop_detail_id)
            .collect()
    } else {
        table
            .detail_ids
            .iter()
            .filter(|entry| rng.below(10_000) < u64::try_from(entry.probability).unwrap_or(0))
            .map(|entry| entry.drop_detail_id)
            .collect()
    };
    for detail_id in details {
        let item = tables
            .drop_details
            .iter()
            .find(|detail| detail.id == detail_id)
            .and_then(|detail| pick_weighted(&detail.sub_items, |sub| sub.probability, rng));
        if let Some(item) = item.filter(|item| item.drop_type == DROP_TYPE_ITEM) {
            rolled.push((item.value, item.num));
        }
    }
    let mut stacks: Vec<(i32, i32)> = Vec::new();
    for (id, num) in rolled {
        if num <= 0
            || NEVER_DROPPED_IDS.contains(&id)
            || catalog.item(id).is_none()
            || catalog.is_account_item(id)
        {
            continue;
        }
        match stacks.iter_mut().find(|stack| stack.0 == id) {
            Some(stack) => stack.1 = stack.1.saturating_add(num),
            None => stacks.push((id, num)),
        }
    }
    stacks
}

/// The stacks as piles of at most `ItemCfg.maxPileNum` each.
pub(crate) fn piles(catalog: &CraftCatalog, stacks: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let mut piles = Vec::new();
    for &(item_id, mut num) in stacks {
        let limit = catalog.stack_limit(item_id).map_or(i32::MAX, |limit| limit.max(1));
        while num > 0 {
            piles.push((item_id, num.min(limit)));
            num -= limit.min(num);
        }
    }
    piles
}

impl ServerWorld {
    pub(crate) fn step_loot_drops(&mut self, dt: f32) {
        let prev_drops = self.loot_drops.len();
        self.loot_drops.retain_mut(|d| {
            d.ttl_secs -= dt;
            d.unlock_secs = (d.unlock_secs - dt).max(0.0);
            d.ttl_secs > 0.0
        });
        if self.loot_drops.len() != prev_drops {
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        self.step_airdrop(dt);
    }

    /// Seconds until the next airdrop crate, `u16::MAX` on a map without a plane.
    pub(crate) fn next_airdrop_secs(&self) -> u16 {
        if self.terrain.map_id == BASE_MAP_ID {
            return u16::MAX;
        }
        self.airdrop_in.ceil() as u16
    }

    /// Seconds until the helicopter is back, 0 while it flies, `u16::MAX` on a map
    /// without one.
    pub(crate) fn next_heli_secs(&self) -> u16 {
        self.enemies
            .iter()
            .find(|enemy| enemy.kind == EnemyKind::BossHelicopter)
            .map_or(u16::MAX, |heli| if heli.hp == 0 { heli.respawn_secs.ceil() as u16 } else { 0 })
    }

    /// [designed] Every [`AIRDROP_INTERVAL_SECS`] a super airdrop crate lands at a
    /// random landmark spot; the base has no plane.
    fn step_airdrop(&mut self, dt: f32) {
        if self.terrain.map_id == BASE_MAP_ID {
            return;
        }
        self.airdrop_in -= dt;
        if self.airdrop_in > 0.0 {
            return;
        }
        self.airdrop_in += AIRDROP_INTERVAL_SECS;
        let spots = airdrop_spots(&self.terrain);
        let spot = spots.get(self.loot_rng.below(spots.len() as u64) as usize).copied();
        if let Some(spot) = spot {
            self.spawn_airdrop(SUPER_AIRDROP_BOX, spot);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Leaves the pile of what a broken box's table rolls, and gives the breaker the
    /// battle exp of it.
    pub(crate) fn break_loot_box(&mut self, pid: u16, spec: &LootBoxSpec, pos: Vec3) {
        let mut stacks =
            roll_drop_table(&self.tables, &self.craft_catalog, spec.drop_id, &mut self.loot_rng);
        let gather = i32::from(self.battle_rules.gather_multiplier.max(1));
        stacks.push((RIFLE_AMMO_ITEM_ID, BOX_RIFLE_ROUNDS * gather));
        if spec.box_id == TOOLBOX_ID && self.loot_rng.below(100) < COPPER_PICK_PERCENT {
            stacks.push((COPPER_PICK_ID, 1));
        }
        if spec.box_id == SENIOR_AMMO_BOX_ID && self.loot_rng.below(100) < HARD_DRAWING_PERCENT {
            let drawing = self.loot_rng.below(HARD_DRAWINGS.len() as u64) as usize;
            stacks.push((HARD_DRAWINGS[drawing], 1));
        }
        if spec.box_id == SENIOR_AMMO_BOX_ID && self.loot_rng.below(100) < SUPER_DETECTOR_PERCENT {
            stacks.push((crate::sim::SUPER_DETECTOR_ID, 1));
        }
        if spec.box_id == SENIOR_AMMO_BOX_ID {
            add_rescue_items(&mut stacks, &mut self.loot_rng);
        }
        self.push_loot_drop(ReplicatedLootDrop {
            stacks: piles(&self.craft_catalog, &stacks),
            box_pile: true,
            ..empty_drop(LootDropKind::DropSack, pos)
        });
        self.world_rev = self.world_rev.wrapping_add(1);
        self.grant_battle_exp(pid, spec.exp);
        let Some(row) = self.tables.boxes.iter().find(|row| row.id == spec.box_id) else {
            return;
        };
        let at = (pos + Vec3::Y * spec.height * 0.5).to_array();
        if self.pending_effects.len() < MAX_SYNC_EFFECTS {
            self.pending_effects.push(NetEffectBroadcast {
                effect_id: row.break_effect_id,
                pos: at,
                yaw: 0.0,
                target_player_id: 0,
            });
        }
        if self.pending_sounds.len() < MAX_SYNC_SOUNDS {
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: row.broke_sound_id,
                pos: at,
                target_player_id: 0,
                stop: false,
            });
        }
    }

    pub(crate) fn bag_discard(&mut self, pid: u16, item_id: i32, qty: i32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        // Aside, but not past a wall, where the thrower could not take it back.
        let aside = p.pos + Vec3::new(0.8, 0.0, 0.8);
        let clear = reach_is_clear(&self.terrain, &self.structures, hand_origin(p.pos, false, false), aside);
        let drop_pos = if clear { aside } else { p.pos };
        let stacks = self.loot_drops.iter().filter(|d| d.discarded).count();
        if stacks < MAX_DISCARDED_STACKS
            && p.inventory.amount(item_id) >= qty
            && p.spend(&[(item_id, qty)])
        {
            self.spawn_discarded_stack(drop_pos, item_id, qty);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// What a kill leaves: a world boss a crate, anything else a sack.
    pub(crate) fn spawn_loot_drop(&mut self, kind: LootDropKind, pos: Vec3) {
        let drop = match kind {
            LootDropKind::SeniorCrate => {
                ReplicatedLootDrop { table_id: BOSS_CRATE_TABLE, ..empty_drop(kind, pos) }
            }
            // A death box holds what its owner carried, nothing more.
            LootDropKind::DeathBox => empty_drop(kind, pos),
            LootDropKind::DropSack | LootDropKind::NormalCrate => {
                ReplicatedLootDrop { kind, ..field_sack(pos) }
            }
        };
        self.push_loot_drop(drop);
    }

    /// A locked crate of a `cfg.AirDropBoxCfg` row.
    pub(crate) fn spawn_airdrop(&mut self, box_id: i32, pos: Vec3) {
        if let Some(row) = self.tables.air_drop_boxes.iter().find(|row| row.id == box_id) {
            let drop = airdrop_crate(row, pos);
            self.push_loot_drop(drop);
        }
    }

    /// A sack holding exactly the stack a player threw away.
    fn spawn_discarded_stack(&mut self, pos: Vec3, item_id: i32, num: i32) {
        self.push_loot_drop(ReplicatedLootDrop {
            stacks: piles(&self.craft_catalog, &[(item_id, num)]),
            discarded: true,
            ..empty_drop(LootDropKind::DropSack, pos)
        });
    }

    /// A death box at `pos`, which is where it rests.
    pub(crate) fn push_death_box(&mut self, pos: Vec3, stacks: Vec<(i32, i32)>, owner: String) {
        let death = |d: &ReplicatedLootDrop| d.kind == LootDropKind::DeathBox;
        if self.loot_drops.iter().filter(|d| death(d)).count() >= MAX_DEATH_BOXES
            && let Some(oldest) = self.loot_drops.iter().position(death)
        {
            self.loot_drops.remove(oldest);
        }
        let mut drop = empty_drop(LootDropKind::DeathBox, pos);
        (drop.stacks, drop.owner, drop.ttl_secs) = (stacks, Some(owner), DEATH_BOX_SECS);
        drop.id = self.take_drop_id();
        self.loot_drops.push(drop);
    }

    fn take_drop_id(&mut self) -> u16 {
        let id = self.next_drop_id.max(100);
        self.next_drop_id = self.next_drop_id.wrapping_add(1).max(100);
        id
    }

    fn push_loot_drop(&mut self, mut drop: ReplicatedLootDrop) {
        drop.id = self.take_drop_id();
        let ground = self.terrain.ground_y(drop.pos.x, drop.pos.z);
        // A thrown stack rests on the floor its thrower stands on.
        drop.pos.y = if drop.discarded {
            sample_surface_height(&self.terrain, &self.structures, drop.pos.x, drop.pos.z, drop.pos.y + 0.5).max(ground)
        } else {
            ground
        };
        // Sacks and box piles each push out only their own oldest. A crate is never pushed
        // out, and `bag_discard` keeps the room of discarded stacks.
        let room = |d: &ReplicatedLootDrop| {
            (!d.discarded && d.kind == LootDropKind::DropSack).then_some(d.box_pile)
        };
        if let Some(pile) = room(&drop) {
            let cap = if pile { MAX_BOX_PILES } else { MAX_GENERATED_DROPS };
            if self.loot_drops.iter().filter(|d| room(d) == Some(pile)).count() >= cap
                && let Some(oldest) = self.loot_drops.iter().position(|d| room(d) == Some(pile))
            {
                self.loot_drops.remove(oldest);
            }
        }
        self.loot_drops.push(drop);
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;
    use crate::crafting::ItemAmount;
    use crate::net::protocol::{ContainerKind, NOTICE_CRATE_LOCKED, PacketKind};
    use crate::sim::IRON_ITEM_ID;
    use crate::net::gs::BattleModeRules;
    use crate::world_physics::LOOT_BOXES;

    fn catalog() -> CraftCatalog {
        CraftCatalog::load_default().unwrap()
    }

    /// The model the client loads for a crate is the one its row names.
    #[test]
    fn the_airdrop_crates_show_the_model_of_their_rows() {
        let tables = GameTables::shared();
        for box_id in [SUPER_AIRDROP_BOX, FLARE_LOW_SUPPLY_BOX] {
            let row = tables.air_drop_boxes.iter().find(|row| row.id == box_id).unwrap();
            let kind = airdrop_crate(row, Vec3::ZERO).kind;
            assert_eq!(row.model, format!("model/{}.ab", kind.glb_stem()));
        }
    }

    /// The tables of the boxes and of the airdrop crates.
    fn crate_tables() -> Vec<i32> {
        let tables = GameTables::shared();
        let table_of = |box_id| {
            tables.air_drop_boxes.iter().find(|row| row.id == box_id).unwrap().drop_id
        };
        let airdrops = [table_of(SUPER_AIRDROP_BOX), table_of(FLARE_LOW_SUPPLY_BOX)];
        assert_eq!(airdrops, super::AIRDROP_TABLES);
        LOOT_BOXES.iter().map(|spec| spec.drop_id).chain(airdrops).collect()
    }

    /// A world with one player at the spawn and nothing on the ground.
    fn world_with_player() -> (ServerWorld, SocketAddr, u16) {
        let mut world = ServerWorld::new("Loot test");
        let address = "127.0.0.1:31043".parse().unwrap();
        let pid = world.accept_or_reject_client(address, "Looter".to_owned()).unwrap();
        world.loot_drops.clear();
        (world, address, pid)
    }

    fn held(world: &ServerWorld, pid: u16, item_id: i32) -> i32 {
        world.players[&pid].inventory.counts().get(&item_id).copied().unwrap_or(0)
    }

    fn take(world: &mut ServerWorld, address: &SocketAddr) {
        let id = u32::from(world.loot_drops[0].id);
        world.take_from_container(address, ContainerKind::Drop, id, 0, 0);
    }

    #[test]
    fn a_locked_airdrop_opens_after_its_unlock_time() {
        let (mut world, address, pid) = world_with_player();
        world.spawn_airdrop(SUPER_AIRDROP_BOX, world.players[&pid].pos);
        let parts = held(&world, pid, 50030);
        take(&mut world, &address);
        assert_eq!((world.loot_drops.len(), held(&world, pid, 50030)), (1, parts));
        let sent = world.step_and_build_snapshots(0.0);
        assert!(sent.iter().any(|(to, kind)| *to == address
            && matches!(kind, PacketKind::Notice { code: NOTICE_CRATE_LOCKED, arg: 600 })));
        world.step_loot_drops(599.0);
        take(&mut world, &address);
        assert_eq!(world.loot_drops.len(), 1);
        world.step_loot_drops(2.0);
        take(&mut world, &address);
        assert!(world.loot_drops.is_empty());
        assert!(held(&world, pid, 50030) >= parts + 100);
    }

    #[test]
    fn a_boss_crate_rolls_a_table() {
        let (mut world, address, pid) = world_with_player();
        world.loot_rng = LootRng::new(11);
        let expected =
            roll_drop_table(&world.tables, &world.craft_catalog, 2507, &mut LootRng::new(11));
        assert!(!expected.is_empty());
        let before: Vec<i32> = expected.iter().map(|&(id, _)| held(&world, pid, id)).collect();
        world.spawn_loot_drop(LootDropKind::SeniorCrate, world.players[&pid].pos);
        take(&mut world, &address);
        for (&(item_id, num), had) in expected.iter().zip(before) {
            assert_eq!(held(&world, pid, item_id), had + num, "item {item_id}");
        }
    }

    #[test]
    fn later_sacks_push_out_neither_crates_nor_box_piles() {
        let (mut world, address, pid) = world_with_player();
        let pos = world.players[&pid].pos;
        world.spawn_airdrop(SUPER_AIRDROP_BOX, pos);
        world.step_loot_drops(601.0);
        let id = u32::from(world.loot_drops[0].id);
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_some());
        world.spawn_loot_drop(LootDropKind::SeniorCrate, pos);
        let boss = u32::from(world.loot_drops[1].id);
        assert!(world.open_container(&address, Some(ContainerKind::Drop), boss).is_some());
        world.break_loot_box(pid, &LOOT_BOXES[0], pos);
        let kept: Vec<u16> = world.loot_drops.iter().map(|drop| drop.id).collect();
        assert_eq!(kept.len(), 3);

        for _ in 0..MAX_GENERATED_DROPS * 2 {
            world.spawn_loot_drop(LootDropKind::DropSack, pos + Vec3::X * 30.0);
        }
        let left: Vec<u16> =
            world.loot_drops.iter().map(|drop| drop.id).filter(|id| kept.contains(id)).collect();
        assert_eq!(left, kept);
        assert_eq!(world.loot_drops.len(), kept.len() + MAX_GENERATED_DROPS);

        // Box piles have room for every box of a map, and no more.
        for _ in 0..70 {
            world.break_loot_box(pid, &LOOT_BOXES[0], pos);
        }
        assert_eq!(world.loot_drops.len(), 2 + 64 + MAX_GENERATED_DROPS);
    }

    #[test]
    fn a_kill_sack_holds_no_ingots() {
        let (mut world, address, pid) = world_with_player();
        let ingots = held(&world, pid, IRON_ITEM_ID);
        world.spawn_loot_drop(LootDropKind::DropSack, world.players[&pid].pos);
        take(&mut world, &address);
        assert!(world.loot_drops.is_empty());
        assert_eq!(held(&world, pid, IRON_ITEM_ID), ingots);
    }

    #[test]
    fn the_airdrop_timer_counts_down_and_drops_a_crate() {
        let (mut world, address, _) = world_with_player();
        let sent = world.step_and_build_snapshots(0.0);
        assert!(sent.iter().any(|(to, kind)| *to == address
            && matches!(kind, PacketKind::ProgressSync(progress)
                if progress.next_airdrop_secs == 1200 && progress.next_heli_secs == 0)));
        world.step_loot_drops(1199.0);
        assert_eq!(world.next_airdrop_secs(), 1);
        assert!(world.loot_drops.is_empty());
        world.step_loot_drops(2.0);
        assert_eq!(world.loot_drops.len(), 1);
        let crate_ = &world.loot_drops[0];
        assert_eq!((crate_.table_id, crate_.unlock_secs), (2510, 600.0));
        assert_eq!(world.next_airdrop_secs(), 1199);
        let heli = world.enemies.iter_mut().find(|e| e.kind == EnemyKind::BossHelicopter).unwrap();
        (heli.hp, heli.respawn_secs) = (0, 42.5);
        assert_eq!(world.next_heli_secs(), 43);
        world.configure_battle_session(BASE_MAP_ID, BattleModeRules::default());
        assert_eq!((world.next_airdrop_secs(), world.next_heli_secs()), (u16::MAX, u16::MAX));
        world.step_loot_drops(5000.0);
        assert!(world.loot_drops.is_empty());
    }

    #[test]
    fn every_box_table_rolls_only_known_items() {
        let (tables, catalog) = (GameTables::shared(), catalog());
        let mut rng = LootRng::new(1);
        for table_id in crate_tables() {
            let table = tables.drop_items.iter().find(|table| table.id == table_id).unwrap();
            let mut listed: Vec<(i32, i32)> =
                table.fix_drops.iter().map(|fix| (fix.drop_type, fix.id)).collect();
            for entry in &table.detail_ids {
                let detail = tables.drop_details.iter().find(|detail| detail.id == entry.drop_detail_id);
                listed.extend(detail.unwrap().sub_items.iter().map(|sub| (sub.drop_type, sub.value)));
            }
            for (drop_type, id) in listed {
                assert_eq!(drop_type, DROP_TYPE_ITEM, "table {table_id} item {id}");
                assert!(catalog.item(id).is_some(), "table {table_id} item {id}");
                assert!(!catalog.is_account_item(id), "table {table_id} item {id}");
            }
            for _ in 0..200 {
                let stacks = roll_drop_table(&tables, &catalog, table_id, &mut rng);
                let amounts: Vec<_> =
                    stacks.iter().map(|&(item_id, num)| ItemAmount { item_id, num }).collect();
                let mut bag = crate::crafting::ItemInventory::default();
                assert_eq!(bag.add_atomic(&catalog, &amounts), Ok(()), "{stacks:?}");
            }
        }
    }

    #[test]
    fn toolbox_gives_five_parts() {
        let (tables, catalog) = (GameTables::shared(), catalog());
        let mut rng = LootRng::new(2);
        let mut others = 0;
        for _ in 0..100 {
            let stacks = roll_drop_table(&tables, &catalog, 2503, &mut rng);
            assert!(stacks.contains(&(50030, 5)), "{stacks:?}");
            others += stacks.len() - 1;
        }
        assert!(others > 0, "the details roll too");
    }

    #[test]
    fn medals_and_the_motorcycle_never_drop() {
        let (tables, catalog) = (GameTables::shared(), catalog());
        // The senior ammo crate lists a medal as a fixed drop.
        let senior = tables.drop_items.iter().find(|table| table.id == 2507).unwrap();
        assert!(senior.fix_drops.iter().any(|fix| fix.id == 9995));
        let mut rng = LootRng::new(3);
        for table_id in crate_tables() {
            for _ in 0..2000 {
                let stacks = roll_drop_table(&tables, &catalog, table_id, &mut rng);
                assert!(
                    stacks.iter().all(|(id, _)| !NEVER_DROPPED_IDS.contains(id)),
                    "table {table_id}: {stacks:?}"
                );
            }
        }
    }

    #[test]
    fn senior_crates_can_give_the_four_drawings() {
        let (mut world, _, pid) = world_with_player();
        world.loot_rng = LootRng::new(5);
        let senior = LOOT_BOXES.iter().find(|spec| spec.box_id == SENIOR_AMMO_BOX_ID).unwrap();
        let pos = world.players[&pid].pos;
        let mut found = [0_u32; 4];
        let mut detectors = 0_u32;
        for _ in 0..2000 {
            world.loot_drops.clear();
            world.break_loot_box(pid, senior, pos);
            for &(item_id, _) in world.loot_drops.iter().flat_map(|drop| &drop.stacks) {
                detectors += u32::from(item_id == crate::sim::SUPER_DETECTOR_ID);
                if let Some(at) = HARD_DRAWINGS.iter().position(|&id| id == item_id) {
                    found[at] += 1;
                }
            }
        }
        // One crate in ten, shared by four, beside the little the table itself gives.
        assert!(found.iter().all(|&num| num >= 25), "{found:?}");
        let total: u32 = found.iter().sum();
        assert!((150..300).contains(&total), "{found:?}");
        // The rescue items, each in one crate in ten.
        let mut rescue = [0_u32; 2];
        for _ in 0..2000 {
            world.loot_drops.clear();
            world.break_loot_box(pid, senior, pos);
            for &(item_id, _) in world.loot_drops.iter().flat_map(|drop| &drop.stacks) {
                rescue[0] += u32::from(item_id == crate::sim::downed::PACEMAKER_ID);
                rescue[1] += u32::from(item_id == crate::sim::downed::DEFIBRILLATOR_ID);
            }
        }
        assert!(rescue.iter().all(|num| (150..260).contains(num)), "{rescue:?}");
        // The super ore detector, one crate in twenty.
        assert!((60..150).contains(&detectors), "{detectors}");
        let mut bag = crate::crafting::ItemInventory::default();
        for id in HARD_DRAWINGS.into_iter().chain([crate::sim::SUPER_DETECTOR_ID]) {
            assert_eq!(bag.add(&world.craft_catalog, id, 1), Ok(()), "item {id}");
        }
    }

    #[test]
    fn a_roll_follows_its_seed() {
        let (tables, catalog) = (GameTables::shared(), catalog());
        let rolls = |seed| {
            let mut rng = LootRng::new(seed);
            (0..50).map(|_| roll_drop_table(&tables, &catalog, 2504, &mut rng)).collect::<Vec<_>>()
        };
        assert_eq!(rolls(7), rolls(7));
        assert_ne!(rolls(7), rolls(8));
    }
}
