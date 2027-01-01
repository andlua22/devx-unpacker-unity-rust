//! Binary UDP wire protocol for Pure-Bevy 100-player client/server replication.
//!
//! Designed strictly over `std::io` with deterministic little-endian framing bounded below
//! typical Ethernet MTU (`MAX_SNAPSHOT_PEERS = 48`).
//! This is the replacement game's local framing, not the APK's original wire format.

use std::collections::BTreeMap;
use std::io::Cursor;

/// Maximum concurrent player slots enforced by authoritative server state.
pub const MAX_PLAYERS: usize = 100;

/// Maximum replicated peers serialized inside a single `WorldSnapshot` datagram (~980 bytes).
pub const MAX_SNAPSHOT_PEERS: usize = 48;

/// Buildings of one page of `StructureSync`.
pub const MAX_SYNC_STRUCTURES: usize = MAX_FIELD_ROWS;
/// [designed] The most buildings one viewer is told of, nearest first: two full cabinets of
/// `cfg.ConstsBs` (200 foundations and 800 other parts each).
pub const MAX_VIEWER_STRUCTURES: usize = 2000;

/// Rows of one page of `FieldSync`, which carries its rows as `StructureSync` does.
pub const MAX_FIELD_ROWS: usize = 29;
/// [designed] The most plants one viewer is told of, nearest first: four full gardens.
pub const MAX_VIEWER_PLANTS: usize = 200;

/// Maximum damaged, still standing, resource node HPs inside one `WorldStateSync` packet, nearest
/// first. Destroyed nodes travel all at once in `NodesDestroyed`.
pub const MAX_SYNC_NODES: usize = 48;

/// The largest bitmap of one page of destroyed nodes: bit `id % 8` of byte `id % 2040 / 8`.
pub const MAX_NODE_BITMAP_BYTES: usize = 255;

/// Maximum replicated AI creatures/bosses inside one MTU-bounded `EnemySync` packet.
pub const MAX_SYNC_ENEMIES: usize = 30;

/// Maximum replicated loot sacks / air-drop crates inside one `WorldStateSync` packet.
pub const MAX_SYNC_DROPS: usize = 8;

/// Maximum replicated vehicles inside one `WorldStateSync` packet (under 1100 bytes).
pub const MAX_SYNC_VEHICLES: usize = 8;

/// Maximum passenger seat entries inside one `BattleEvents` packet. Reserved: no seats exist yet.
pub const MAX_SYNC_SEATS: usize = 32;

/// Local datagram bound for exact inventory pages (1045 bytes at capacity).
pub const MAX_INVENTORY_ITEMS_PER_PAGE: usize = 128;

/// Local datagram bound for crafting queue replication, not an original gameplay limit.
pub const MAX_CRAFT_QUEUE_ENTRIES: usize = 32;

// Bounds of the step 9 messages, chosen so that each stays under 1100 bytes. [designed]

/// Longest player or container name on the wire, in bytes.
pub const MAX_NAME_BYTES: usize = 48;
/// Longest name a player may give a structure, in characters.
pub const MAX_STRUCTURE_NAME_CHARS: usize = 12;
/// Rows of one `ContainerSync` page.
pub const MAX_CONTAINER_ROWS: usize = 64;
/// Materials listed by the upkeep block.
pub const MAX_UPKEEP_ITEMS: usize = 5;
/// Learned drawings in `ProgressSync`; `cfg.DrawingCfg` has 537 rows. They go in ascending
/// order, each as its step from the one before in 7-bit groups, and may take no more than
/// [`MAX_SYNC_DRAWING_BYTES`].
pub const MAX_SYNC_DRAWINGS: usize = 640;
pub const MAX_SYNC_DRAWING_BYTES: usize = 640;
/// Equipment slots: cells 0-6 of `cfg.EquipCfg.cellIndex`, one unused, and the optic in 8.
pub const EQUIP_SLOTS: usize = 9;
pub const SAFE_BOX_CELLS: usize = 4;
pub const MAX_SYNC_WORN: usize = 40;
pub const MAX_SYNC_CABINETS: usize = 4;
/// Lost rows of one `DeathInfo` page.
pub const MAX_DEATH_ROWS: usize = 40;
pub const MAX_RESPAWN_POINTS: usize = 7;
pub const MAX_SYNC_DAMAGE_NUMBERS: usize = 32;
pub const MAX_SYNC_EXPLOSIONS: usize = 8;
pub const MAX_SYNC_KILLS: usize = 4;
/// The largest hunger or thirst the decoder accepts.
pub const MAX_VITAL: u16 = 500;

/// Protocol magic header `"BZNP"` (`Bevy Zero Network Protocol`).
pub const PROTOCOL_MAGIC: [u8; 4] = *b"BZNP";

/// Local framing version. 9 names buildings, vehicles and monsters by their cfg ids, carries
/// entity HP in 32 bits and sends structures in their own `StructureSync` message.
/// 10 drops the equipped depot item from the battle handoff. 11 adds the containers, progress, death,
/// notice and combat messages, sends monsters in their own `EnemySync`, and widens hunger, thirst,
/// structures and vehicles. 12 sends the destroyed nodes in pages, for the trees of the maps. 13
/// sends the plants and the super ores in pages of their own. 14 sends every building, in pages.
/// 15 says how long each crate on the ground stays locked. 16 names the players near the viewer.
/// 17 moves a placed part where the pickup was. 22 carries learned drawings past 65535. 24 keeps
/// a dead player dead until he chooses where to come back. 25 says where he died.
pub const PROTOCOL_VERSION: u16 = 26;

/// The wire tag of `Reject`.
const REJECT_TAG: u8 = 3;

/// Fixed authoritative server simulation rate in Hz.
pub const TICK_HZ: f64 = 30.0;

const MAX_STR_LEN: usize = 256;

/// Packed spatial state of one player replicated across clients (`22` bytes wire size).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetPlayerState {
    pub player_id: u16,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub anim_state: u8,
    pub flags: u8,
    pub held_item_id: u16,
}

impl NetPlayerState {
    pub fn hitbox(&self) -> Option<crate::world_physics::PlayerHitbox> {
        if self.anim_state == PLAYER_ANIM_DEAD {
            return None;
        }
        if self.flags & Self::FLAG_IN_VEHICLE != 0 {
            return Some(crate::world_physics::PlayerHitbox::new_seated(
                self.player_id,
                self.pos.into(),
                self.yaw,
            ));
        }
        Some(crate::world_physics::PlayerHitbox::new(
            self.player_id,
            self.pos.into(),
            self.yaw,
            self.flags & Self::FLAG_PRONE != 0,
            self.flags & Self::FLAG_CROUCH != 0,
            matches!(
                self.anim_state,
                PLAYER_ANIM_SWIM_IDLE | PLAYER_ANIM_SWIM_MOVE | PLAYER_ANIM_UNDERWATER_SWIM
            ),
        ))
    }

    pub const FLAG_LOCAL_PLAYER: u8 = 1 << 0;
    pub const FLAG_BOT: u8 = 1 << 1;
    pub const FLAG_CROUCH: u8 = 1 << 2;
    pub const FLAG_PRONE: u8 = 1 << 3;
    pub const FLAG_AIMING: u8 = 1 << 4;
    pub const FLAG_RELOADING: u8 = 1 << 5;
    pub const FLAG_HAS_GUN: u8 = 1 << 6;
    pub const FLAG_IN_VEHICLE: u8 = 1 << 7;
}

/// Bitmasks carried by [`PacketKind::InputCmd::buttons`].
#[allow(dead_code)]
pub const BTN_ATTACK: u16 = 1 << 0;
#[allow(dead_code)]
pub const BTN_SPRINT: u16 = 1 << 1;
#[allow(dead_code)]
pub const BTN_JUMP: u16 = 1 << 2;
#[allow(dead_code)]
pub const BTN_CROUCH: u16 = 1 << 3;
#[allow(dead_code)]
pub const BTN_PRONE: u16 = 1 << 4;
#[allow(dead_code)]
pub const BTN_AIM: u16 = 1 << 5;
#[allow(dead_code)]
pub const BTN_RELOAD: u16 = 1 << 6;
#[allow(dead_code)]
pub const BTN_HAS_GUN: u16 = 1 << 7;
#[allow(dead_code)]
pub const BTN_MELEE: u16 = 1 << 8;
/// Dodge roll. The server does nothing with it yet.
#[allow(dead_code)]
pub const BTN_ROLL: u16 = 1 << 9;

/// Canonical [`NetPlayerState::anim_state`] codes shared between server & `BasePlayerController`.
pub const PLAYER_ANIM_IDLE: u8 = 0;
pub const PLAYER_ANIM_WALK: u8 = 1;
pub const PLAYER_ANIM_RUN: u8 = 2;
pub const PLAYER_ANIM_SHOOT: u8 = 3;
pub const PLAYER_ANIM_JUMP: u8 = 4;
pub const PLAYER_ANIM_SWIM_IDLE: u8 = 5;
pub const PLAYER_ANIM_SWIM_MOVE: u8 = 6;
pub const PLAYER_ANIM_UNDERWATER_SWIM: u8 = 7;
pub const PLAYER_ANIM_CROUCH_IDLE: u8 = 8;
pub const PLAYER_ANIM_CROUCH_MOVE: u8 = 9;
pub const PLAYER_ANIM_PRONE_IDLE: u8 = 10;
pub const PLAYER_ANIM_PRONE_MOVE: u8 = 11;
pub const PLAYER_ANIM_AIM_IDLE: u8 = 12;
pub const PLAYER_ANIM_RELOAD: u8 = 13;
pub const PLAYER_ANIM_MELEE_ATTACK: u8 = 14;
pub const PLAYER_ANIM_DEAD: u8 = 15;
/// Downed and waiting for help.
pub const PLAYER_ANIM_DOWNED: u8 = 16;
/// The body of a player who quit.
pub const PLAYER_ANIM_SLEEPING: u8 = 17;

/// Wire DTO describing one placed building piece replicated over UDP. `part_id` is the
/// `cfg.BuildPart` row, which names both the shape and the level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetStructureDto {
    pub id: u32,
    pub owner_id: u16,
    pub part_id: i32,
    pub yaw_deg: u16,
    /// `FLAG_*` bits.
    pub flags: u8,
    pub pos: [f32; 3],
    pub hp: u32,
    pub max_hp: u32,
    /// By shape: fuel seconds, charge in Wh, rounds, fuse milliseconds or upkeep minutes. 0 until
    /// those exist.
    pub store: u32,
}

impl NetStructureDto {
    pub const FLAG_OPEN: u8 = 1 << 0;
    #[allow(dead_code)]
    pub const FLAG_HAS_LOCK: u8 = 1 << 1;
    /// The viewer may use it.
    pub const FLAG_MAY_USE: u8 = 1 << 2;
    #[allow(dead_code)]
    pub const FLAG_TURNED_OFF: u8 = 1 << 3;
    /// The viewer may not demolish it: it is another player's and there is no raiding.
    pub const FLAG_NO_DEMOLISH: u8 = 1 << 4;

    pub fn is_open(&self) -> bool {
        self.flags & Self::FLAG_OPEN != 0
    }
}

/// Wire DTO synchronizing remaining HP of a harvestable island node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetNodeHpDto {
    pub id: u16,
    pub hp: u16,
}

/// Wire DTO synchronizing one Phase 4 AI monster or Port Boss. `cfg_id` is a row of the monster
/// table `table`; the table values are those of `sim::ids::MonsterRef`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetEnemyDto {
    pub id: u16,
    pub table: u8,
    pub cfg_id: i32,
    pub flags: u8,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub hp: u32,
    pub max_hp: u32,
    /// A boss shield; 0 until bosses have one.
    pub shield: u32,
}

impl NetEnemyDto {
    pub const FLAG_MOVING: u8 = 1 << 0;
    pub const FLAG_ATTACKING: u8 = 1 << 1;
    pub const FLAG_SMOKE: u8 = 1 << 2;
    pub const FLAG_BURNING: u8 = 1 << 3;
    pub const FLAG_CRASHED: u8 = 1 << 4;
    pub const FLAG_ROCKET_SALVO: u8 = 1 << 5;
    /// The boss machine gun fired this cycle. `FLAG_ROCKET_SALVO` is the
    /// independent bazooka/laser mount, so both can be set in one snapshot.
    pub const FLAG_MACHINE_GUN: u8 = 1 << 6;
    /// A boss in its second stage. Not sent yet.
    #[allow(dead_code)]
    pub const FLAG_SECOND_STAGE: u8 = 1 << 7;
}

/// Wire DTO synchronizing one Phase 4 loot drop bag / supply crate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetLootDropDto {
    pub id: u16,
    pub kind: u8,
    pub pos: [f32; 3],
    /// Seconds a crate stays locked, rounded up; 0 for whatever can be opened.
    pub unlock_secs: u16,
}

/// Wire DTO synchronizing one Phase 5 vehicle (`project_poqiche_01`, `npc_boss_1`, `huracanchemo_01`, `npc_wuzhuangzhishengji_1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetVehicleDto {
    pub id: u16,
    /// The `cfg.VehicleCfg` row.
    pub cfg_id: i32,
    pub fuel_pct: u8,
    pub driver_id: u16,
    pub pos: [f32; 3],
    pub heading: u16,
    pub velocity_half_mps: [i8; 3],
    pub attitude: [i8; 3],
    pub hp: u32,
    pub max_hp: u32,
    /// Rounds left in the vehicle's weapon and the time left of its reload; 0 until those exist.
    pub ammo: u16,
    pub reload_ms: u16,
}

impl NetVehicleDto {
    pub fn encode_heading(yaw: f32) -> u16 {
        let turns = yaw.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        (turns * 65536.0).round() as u32 as u16
    }

    pub fn yaw(&self) -> f32 {
        f32::from(self.heading) * (std::f32::consts::TAU / 65536.0)
    }
}

/// One inventory entry preserving the native signed 32-bit item ID and quantity fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetInventoryItemDto {
    pub item_id: i32,
    pub num: i32,
}

/// [designed] The facility id the queue is sent with while a smelting job waits, its device gone.
pub const CRAFT_WAITING_FACILITY: i64 = -2;

/// One local crafting queue entry; facility IDs retain native signed 64-bit values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetCraftQueueDto {
    pub drawing_id: i32,
    pub remaining_count: i32,
    pub remaining_ms: u32,
    pub batch_ms: u32,
    pub facility_id: i64,
}

/// Action sub-codes carried by [`PacketKind::WorldOp`].
pub const OP_HARVEST_NODE: u8 = 0;
pub const OP_HIT_PLAYER: u8 = 1;
pub const OP_PLACE_BUILD: u8 = 2;
pub const OP_UPGRADE_BUILD: u8 = 3;
pub const OP_TOGGLE_DOOR: u8 = 4;
pub const OP_CRAFT_RECIPE: u8 = 5;
pub const OP_CONSUME_BANDAGE: u8 = 6;
pub const OP_SPEND_AMMO: u8 = 7;
pub const OP_HIT_ENEMY: u8 = 8;
pub const OP_ENTER_EXIT_VEHICLE: u8 = 10;
pub const OP_REFUEL_OR_TOGGLE_POWER: u8 = 11;
pub const OP_REPAIR_VEHICLE: u8 = 12;
pub const OP_DEMOLISH_BUILD: u8 = 13;
pub const OP_ROTATE_BUILD: u8 = 14;
pub const OP_REPAIR_BUILD: u8 = 15;
pub const OP_RELOAD_WEAPON: u8 = 16;
/// Reserved: no client sends it and the server ignores it.
#[cfg_attr(not(test), allow(dead_code))]
pub const OP_BUILD_CHILD_PART: u8 = 17;
pub const OP_CHANGE_BUILDING_SKIN: u8 = 18;
/// Puts the placed part `target_id` at `pos`, turned by `param_a` quarter turns.
pub const OP_MOVE_BUILDING: u8 = 19;
pub const OP_SYNC_EFFECT: u8 = 20;
pub const OP_SYNC_SOUND: u8 = 21;
pub const OP_CHANGE_CAMERA_STATE: u8 = 22;
pub const OP_SYNC_PLAYER_SEX: u8 = 23;
pub const OP_LEARN_DRAWING: u8 = 24;
pub const OP_BAG_ACTION: u8 = 25;

/// `param_a` of [`OP_BAG_ACTION`]. Codes 2 and 4 are retired and ignored by the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BagAction {
    Use = 1,
    Discard = 3,
    /// Puts the named item into the safe box: `arg` of it, 0 = up to a stack.
    StoreSafe = 5,
    /// Takes a safe box cell back into the bag: `param_b` is the cell plus one, 0 = the first
    /// that holds the named item.
    TakeSafe = 6,
    /// Wears, or takes off, the named piece of armour.
    Equip = 7,
    Unequip = 8,
}

impl BagAction {
    pub fn from_wire(code: u8) -> Option<Self> {
        [Self::Use, Self::Discard, Self::StoreSafe, Self::TakeSafe, Self::Equip, Self::Unequip]
            .into_iter()
            .find(|action| *action as u8 == code)
    }
}
pub const OP_MELEE_SWING: u8 = 26;
/// The `param_a` of `OP_MELEE_SWING` for the gathering tool in the player's hand; 0 is the
/// empty hand, 1 the hammer, 2 the knife.
pub const MELEE_HELD_TOOL: u8 = 3;
pub const OP_HIT_VEHICLE: u8 = 27;
pub const OP_RESET_VEHICLE: u8 = 28;
/// An explosive shot went off at `pos`.
pub const OP_DETONATE: u8 = 29;
/// A bullet met the plant `target_id` at `pos`.
pub const OP_HIT_PLANT: u8 = 30;
/// One drink from the water the player stands by.
pub const OP_DRINK: u8 = 31;
/// Stops the item in use.
pub const OP_CANCEL_USE: u8 = 32;
/// The dodge roll.
pub const OP_ROLL: u8 = 33;
/// Downed: `param_a` 0 gives up, 1 uses a pacemaker, 2 the self-rescue defibrillator.
pub const OP_SELF_RESCUE: u8 = 34;
/// Stand up the downed player `target_id`.
pub const OP_RESCUE: u8 = 35;
/// A dead player comes back: `target_id` is the bag or bed, or 0 for a random place.
pub const OP_REBIRTH: u8 = 36;
/// `NetProgress::use_item` while a rescue runs, for the rescuer and the rescued.
pub const USE_RESCUE: i32 = -1;

/// Maximum per-datagram BattleEvents bounds (keeps datagram strictly under Ethernet MTU).
pub const MAX_SYNC_EFFECTS: usize = 8;
pub const MAX_SYNC_SOUNDS: usize = 8;
pub const MAX_SYNC_PEER_SEX: usize = 32;
/// Rows of one `PeerInfo`, and the bytes of a name in it [designed]: what keeps it under
/// 1100 bytes.
pub const MAX_PEER_INFO: usize = 32;
pub const MAX_PEER_NAME: usize = 24;
pub const MAX_SYNC_SKINS: usize = 16;

/// Network broadcast requesting playback of one `cfg.EffectCfg.json` VFX.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetEffectBroadcast {
    pub effect_id: i32,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub target_player_id: u16,
}

/// Network broadcast requesting playback (or stop) of one `cfg.SoundCfg.json` sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetSoundBroadcast {
    pub sound_id: i32,
    pub pos: [f32; 3],
    pub target_player_id: u16,
    pub stop: bool,
}

/// Replicated player radiation / battle XP progression synchronized by `BattleScMgr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetBattleStatusSync {
    pub radiation: u16,
    pub battle_level: u8,
    pub battle_exp: u32,
    pub hunger: u16,
    pub thirst: u16,
}

impl Default for NetBattleStatusSync {
    fn default() -> Self { Self { radiation: 0, battle_level: 0, battle_exp: 0, hunger: 100, thirst: 100 } }
}

/// One occupied passenger seat. Reserved for passengers: the server sends none yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetSeatDto {
    pub vehicle_id: u16,
    pub seat: u8,
    pub player_id: u16,
}

/// Replicated character sex flag (`true` = Male, `false` = Female) for remote animation/rig parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetPeerSexDto {
    pub player_id: u16,
    pub sex_male: bool,
}

/// The name and HP of a player near one viewer, for the panel over the crosshair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetPeerInfo {
    pub player_id: u16,
    pub hp: u16,
    pub max_hp: u16,
    /// At most [`MAX_PEER_NAME`] bytes, see [`peer_name`].
    pub name: String,
}

/// `name` cut to what `PeerInfo` carries, at a character boundary.
pub fn peer_name(name: &str) -> String {
    name[..name.floor_char_boundary(MAX_PEER_NAME)].to_owned()
}

/// What a `ContainerOpen` or `ContainerMove` is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ContainerKind {
    Drop = 1,
    Structure = 2,
    Body = 3,
}

impl ContainerKind {
    pub fn from_wire(code: u8) -> Option<Self> {
        [Self::Drop, Self::Structure, Self::Body].into_iter().find(|kind| *kind as u8 == code)
    }
}

/// One stack in a container, a safe box or a death list. `wear` is the durability left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NetItemRow {
    pub item_id: i32,
    pub amount: i32,
    pub wear: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetUpkeepItem {
    pub item_id: i32,
    pub stored: u32,
    /// Taken every 30 minutes.
    pub cost: u32,
}

/// The upkeep block of a cabinet's `ContainerSync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetUpkeep {
    pub minutes_left: u32,
    pub foundations: u16,
    pub other_parts: u16,
    pub items: Vec<NetUpkeepItem>,
}

/// A worn item and the durability it has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetWornItem {
    pub item_id: i32,
    pub left: u16,
}

/// [designed] `Notice` code: the crate is still locked; `arg` is the seconds left.
pub const NOTICE_CRATE_LOCKED: u8 = 1;
/// [designed] `Notice` code: energy ore was hit without its collector.
pub const NOTICE_NO_COLLECTOR: u8 = 2;
/// [designed] `Notice` code: the collector has no fuel.
pub const NOTICE_NO_FUEL: u8 = 3;
/// [designed] `Notice` codes of planting: the seed is in the ground; no plant can go where the
/// player aims; the player cannot plant while driving, swimming, lying or in the air.
pub const NOTICE_PLANT_PLANTED: u8 = 4;
pub const NOTICE_CANNOT_PLANT_HERE: u8 = 5;
pub const NOTICE_CANNOT_PLANT_NOW: u8 = 6;
/// [designed] `Notice` code: the account has as many plants as it may; `arg` is not used.
pub const NOTICE_PLANT_LIMIT: u8 = 7;
/// [designed] `Notice` code: the seed is of a plant that this port does not grow yet.
pub const NOTICE_SEED_UNSUPPORTED: u8 = 8;
/// [designed] `Notice` code: the plant is not grown; `arg` is the seconds left.
pub const NOTICE_PLANT_GROWING: u8 = 9;
/// [designed] `Notice` codes of the super ore detector: it made a super ore; no ore in reach
/// has one.
pub const NOTICE_SUPER_ORE_MADE: u8 = 10;
pub const NOTICE_NO_ORE_FOR_DETECTOR: u8 = 11;
/// `Notice` code: an upgrade or a repair found too few materials in the bag.
pub const NOTICE_NOT_ENOUGH_MATERIALS: u8 = 12;
/// `Notice` codes of a refused roll: in the water; the skill is cooling down; too hungry, `arg`
/// is the hunger one costs.
pub const NOTICE_ROLL_UNDER_WATER: u8 = 13;
pub const NOTICE_SKILL_COOLING: u8 = 14;
pub const NOTICE_ROLL_NO_HUNGER: u8 = 15;
/// Nothing of what was to be taken fits the bag.
pub const NOTICE_BAG_FULL: u8 = 16;
/// `Notice` codes of the downed: at work on one's own defibrillator; no pacemaker; no
/// defibrillator.
pub const NOTICE_SELF_RESCUING: u8 = 17;
pub const NOTICE_NO_PACEMAKER: u8 = 18;
pub const NOTICE_NO_DEFIBRILLATOR: u8 = 19;
/// Somebody stands where a part would be put, or would turn.
pub const NOTICE_CANNOT_PLACE: u8 = 20;
pub const NOTICE_CANNOT_ROTATE: u8 = 21;
/// [designed] `Notice` code: a door or a generator that another player built was tried.
pub const NOTICE_NO_PRIVILEGES: u8 = 22;
/// [designed] `Notice` code: there is no room beside or behind the vehicle to get out into.
pub const NOTICE_NO_WAY_OUT: u8 = 23;
/// [designed] `Notice` code: somebody stands where a door would shut.
pub const NOTICE_DOORWAY_TAKEN: u8 = 24;
/// `Notice` code: as many of one's vehicles stand as the number sent allows.
pub const NOTICE_VEHICLE_LIMIT: u8 = 25;
/// `Notice` code: as many of the part stand as one may build.
pub const NOTICE_BUILD_LIMIT: u8 = 26;

/// The receiving player's own lasting state.
#[derive(Debug, Clone, PartialEq)]
pub struct NetProgress {
    /// Ascending.
    pub learned_drawings: Vec<u32>,
    /// One item id per equipment slot, 0 = empty.
    pub equipped: [i32; EQUIP_SLOTS],
    /// Item id 0 = empty cell.
    pub safe_box: [NetItemRow; SAFE_BOX_CELLS],
    pub max_hp: u16,
    pub lung: u8,
    /// The warmth the player stands in, 0 = none.
    pub heat: u8,
    /// The item being used, 0 = none.
    pub use_item: i32,
    pub use_left_ms: u16,
    pub use_total_ms: u16,
    pub downed_left_ms: u16,
    pub roll_cooldown_ms: u16,
    /// While dead, the time until the server brings him back at random; 0 when alive.
    pub dead_left_ms: u16,
    /// `u16::MAX` = none on this map.
    pub next_airdrop_secs: u16,
    pub next_heli_secs: u16,
    pub worn: Vec<NetWornItem>,
    /// The current quest line group and the counts of its lines.
    pub quest_group: u32,
    pub quest_counts: [u16; 4],
    /// Where the player's own cabinets stand, as (x, z).
    pub cabinets: Vec<[f32; 2]>,
    /// Where the box of the player's last death lies, as (x, z); the original keeps one such
    /// place.
    pub death_box: Option<[f32; 2]>,
}

impl Default for NetProgress {
    fn default() -> Self {
        Self {
            learned_drawings: Vec::new(),
            equipped: [0; EQUIP_SLOTS],
            safe_box: [NetItemRow::default(); SAFE_BOX_CELLS],
            max_hp: 100,
            lung: 100,
            heat: 0,
            use_item: 0,
            use_left_ms: 0,
            use_total_ms: 0,
            downed_left_ms: 0,
            roll_cooldown_ms: 0,
            dead_left_ms: 0,
            next_airdrop_secs: u16::MAX,
            next_heli_secs: u16::MAX,
            worn: Vec::new(),
            quest_group: 0,
            quest_counts: [0; 4],
            cabinets: Vec::new(),
            death_box: None,
        }
    }
}

/// A bag or bed the player may come back at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetRespawnPoint {
    pub structure_id: u32,
    pub part_id: i32,
    pub pos: [f32; 3],
    pub ready_secs: u16,
}

/// [designed] `NetDeathInfo::killer_kind`: who or what killed. In a `NetKill` of no killer,
/// `weapon_item` is the negated kind.
pub const KILLER_PLAYER: u8 = 1;
pub const KILLER_MONSTER: u8 = 2;
pub const KILLER_SELF: u8 = 3;
pub const KILLER_FALL: u8 = 4;
pub const KILLER_DROWNED: u8 = 5;
pub const KILLER_STARVED: u8 = 6;
pub const KILLER_PARCHED: u8 = 7;
pub const KILLER_WRECK: u8 = 8;
/// Blown up by another's explosive.
pub const KILLER_BLAST: u8 = 9;

/// What the victim is told; the lost rows come in pages of [`MAX_DEATH_ROWS`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetDeathInfo {
    pub killer_kind: u8,
    pub killer_name: String,
    pub level: u8,
    pub weapon_item: i32,
    pub body_part: u8,
    pub page: u8,
    pub pages: u8,
    pub lost: Vec<NetItemRow>,
    pub respawns: Vec<NetRespawnPoint>,
    /// Where the body lies.
    pub pos: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetDamageNumber {
    pub pos: [f32; 3],
    pub amount: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetExplosion {
    pub pos: [f32; 3],
    pub radius: f32,
    pub item_id: i32,
}

/// One line of the kill feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetKill {
    pub killer: String,
    pub victim: String,
    pub weapon_item: i32,
}

/// Maximum entries serialized per [`PacketKind::BsDirectoryPage`] (keeps UDP payload < MTU).
pub const MAX_BS_PAGE_ITEMS: usize = 6;

/// Authoritative server realm used to filter GlobalServer (`GS`) vs BattleServer (`BS`) packets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerRealm {
    Gs,
    Bs,
    Both,
}

impl ServerRealm {
    pub fn accepts(self, packet_realm: ServerRealm) -> bool {
        match (self, packet_realm) {
            (_, ServerRealm::Both) | (ServerRealm::Both, _) => true,
            (a, b) => a == b,
        }
    }
}

/// BattleServer (`BS`) catalog entry returned by GS (`SGetBsInfo` / `BsServerInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BsServerInfoDto {
    pub bs_id: u32,
    pub region_id: u8,
    pub mode: u8,
    pub submode: u8,
    pub war_type: u8,
    pub map_id: u8,
    pub online_num: u16,
    pub online_max: u16,
    pub close_time_hours: u16,
    pub ping_ms: u16,
    pub has_password: bool,
    pub name: String,
    pub ip: String,
    pub port: u16,
}

/// Signed-style Lobby (`GS`) -> Battle (`BS`) handoff payload carrying character & progression state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GsToBsHandoffDto {
    pub ticket_id: u64,
    pub bs_id: u32,
    pub game_mode: u8,
    pub map_id: u8,
    pub region_id: u8,
    pub account_name: String,
    pub role_name: String,
    pub sex_male: bool,
    pub role_preset_id: i32,
    pub talent_physique_lv: u8,
    pub talent_mental_lv: u8,
    pub unlocked_talent_count: u8,
    pub blueprint_count: u8,
    pub bs_ip: String,
    pub bs_port: u16,
}

/// Sub-codes for [`PacketKind::LobbySyncRequest`] and [`PacketKind::LobbySyncResponse`].
pub const LOBBY_OP_SHOP_BUY: u8 = 1;
// Lobby op code 2 is reserved.
pub const LOBBY_OP_CLAIM_ACHIEVEMENT: u8 = 3;
pub const LOBBY_OP_UPGRADE_TALENT: u8 = 4;
pub const LOBBY_OP_CREATE_OR_JOIN_LEGION: u8 = 5;
pub const LOBBY_OP_FRIEND_ACTION: u8 = 6;
pub const LOBBY_OP_QUERY_LEADERBOARD: u8 = 7;
// The wallet, which the GlobalServer owns (`net::wallet`). [designed]
pub const LOBBY_OP_SYNC_WALLET: u8 = 8;
pub const LOBBY_OP_SELL: u8 = 9;
pub const LOBBY_OP_DISMANTLE: u8 = 10;
pub const LOBBY_OP_CLAIM_SIGNIN: u8 = 11;
pub const LOBBY_OP_CLAIM_ACTIVITY: u8 = 12;
pub const LOBBY_OP_CLAIM_MAIL: u8 = 13;
pub const LOBBY_OP_RESET_TALENT: u8 = 14;
pub const LOBBY_OP_REMODEL_ROLE: u8 = 15;
pub const LOBBY_OP_EXPAND_BLUEPRINT: u8 = 16;
pub const LOBBY_OP_GM_SET_WALLET: u8 = 17;

/// Framed UDP packet header + variant payload.
#[derive(Debug, Clone, PartialEq)]
pub struct PacketEnvelope {
    pub seq: u32,
    pub kind: PacketKind,
}

/// Logical message kinds exchanged over UDP.
#[derive(Debug, Clone, PartialEq)]
pub enum PacketKind {
    Hello {
        client_version: String,
        account_name: String,
        desired_lang: i32,
    },
    Welcome {
        player_id: u16,
        tick: u32,
        max_players: u8,
        active_players: u8,
        server_name: String,
    },
    Reject {
        reason: String,
    },
    Ping {
        client_time_ms: u64,
    },
    Pong {
        client_time_ms: u64,
        server_tick: u32,
        online_count: u8,
    },
    InputCmd {
        tick: u32,
        move_xz: [f32; 2],
        yaw: f32,
        buttons: u16,
        held_item_id: u16,
    },
    WorldSnapshot {
        server_tick: u32,
        total_online: u8,
        peers: Vec<NetPlayerState>,
    },
    Disconnect,
    /// The meaning of the parameters depends on `op`:
    /// - `OP_PLACE_BUILD`: `arg` is the lv1 part id, `target_id` the yaw in degrees.
    /// - `OP_CHANGE_BUILDING_SKIN`: `arg` is the skin id.
    /// - `OP_ENTER_EXIT_VEHICLE`: `param_a` is the seat index, reserved (0 = driver).
    WorldOp {
        op: u8,
        target_id: u32,
        param_a: u8,
        param_b: u8,
        arg: i32,
        pos: [f32; 3],
    },
    WorldStateSync {
        world_rev: u32,
        hp: u16,
        wood: u32,
        stone: u32,
        iron: u32,
        fiber: u32,
        ammo: u16,
        bandages: u16,
        base_power_pct: u8,
        nodes: Vec<NetNodeHpDto>,
        drops: Vec<NetLootDropDto>,
        vehicles: Vec<NetVehicleDto>,
    },
    CraftRequest {
        request_id: u32,
        drawing_id: i32,
        create_num: i32,
        near_building_instance_id: i64,
    },
    /// All pages of one revision form an exact inventory, including an empty single page.
    InventorySnapshot {
        revision: u32,
        page_index: u16,
        page_count: u16,
        items: Vec<NetInventoryItemDto>,
    },
    CraftStateSync {
        server_tick: u32,
        queue: Vec<NetCraftQueueDto>,
    },
    CraftResult {
        request_id: u32,
        accepted: bool,
        reason: String,
    },
    ChatMessage {
        channel: u8,
        sender_id: u16,
        sender_name: String,
        text: String,
    },
    LobbySyncRequest {
        op: u8,
        target_id: i32,
        param: i32,
        text: String,
    },
    LobbySyncResponse {
        op: u8,
        target_id: i32,
        accepted: bool,
        gold: u32,
        coupons: u32,
        diamond: u32,
        message: String,
    },
    RequestBsDirectory {
        region_id: u8,
        mode: u8,
        war_type: u8,
        competition: bool,
        page: u16,
        page_size: u8,
        search: String,
    },
    BsDirectoryPage {
        region_id: u8,
        mode: u8,
        war_type: u8,
        page: u16,
        page_max: u16,
        servers: Vec<BsServerInfoDto>,
    },
    RequestBsHandoff {
        bs_id: u32,
        role_name: String,
        sex_male: bool,
        role_preset_id: i32,
        talent_physique_lv: u8,
        talent_mental_lv: u8,
        unlocked_talent_count: u8,
        blueprint_count: u8,
    },
    BsHandoffTicket(GsToBsHandoffDto),
    BsSessionLogin(GsToBsHandoffDto),
    BattleEvents {
        server_tick: u32,
        status: NetBattleStatusSync,
        effects: Vec<NetEffectBroadcast>,
        sounds: Vec<NetSoundBroadcast>,
        peer_sexes: Vec<NetPeerSexDto>,
        structure_skins: Vec<(u32, i32)>,
        seats: Vec<NetSeatDto>,
    },
    /// One page of buildings. A piece stays on its page while it stands, so the packet takes the
    /// place of what that page held before; an empty one says it holds nothing now. A page is
    /// sent on change and again within 2 s [designed].
    StructureSync {
        page: u16,
        structures: Vec<NetStructureDto>,
    },
    /// Asks for the list of a container; `None` closes it. The server does nothing with it yet.
    ContainerOpen {
        kind: Option<ContainerKind>,
        id: u32,
    },
    /// Takes from or puts into a container. `item_id` 0 takes all that fits. The server does nothing
    /// with it yet.
    ContainerMove {
        kind: ContainerKind,
        id: u32,
        put: bool,
        item_id: i32,
        amount: i32,
        wear: u16,
    },
    /// The server does nothing with it yet.
    RenameStructure {
        id: u32,
        name: String,
    },
    /// One page of a container; `None` says it closed [designed].
    ContainerSync {
        kind: Option<ContainerKind>,
        id: u32,
        name: String,
        slots: u16,
        page: u8,
        pages: u8,
        rows: Vec<NetItemRow>,
        upkeep: Option<NetUpkeep>,
    },
    /// Sent on change and every 2 s.
    ProgressSync(Box<NetProgress>),
    DeathInfo(NetDeathInfo),
    /// A refusal or a warning, by its code (`NOTICE_*`).
    Notice {
        code: u8,
        arg: i32,
    },
    CombatEvents {
        server_tick: u32,
        damage: Vec<NetDamageNumber>,
        explosions: Vec<NetExplosion>,
        kills: Vec<NetKill>,
    },
    /// The monsters nearest to one viewer, bosses first, sent with every `WorldStateSync`.
    EnemySync {
        world_rev: u32,
        enemies: Vec<NetEnemyDto>,
    },
    /// The destroyed resource nodes of one page of ids, as [`node_pages`] packs them; the
    /// pages together are every destroyed node of the map. Sent on change and every 2 s
    /// [designed].
    NodesDestroyed {
        page: u8,
        bits: Vec<u8>,
    },
    /// Every player who stands near enough to one viewer to be aimed at. Sent on change and
    /// every 2 s [designed].
    PeerInfo {
        rows: Vec<NetPeerInfo>,
    },
    /// One page of what stands on the ground beside the buildings: every super ore of the map
    /// and the plants near one viewer. The pages of a `batch` are the whole list, also when it
    /// is empty. Sent on change and every 2 s [designed].
    FieldSync {
        batch: u32,
        page: u8,
        pages: u8,
        rows: Vec<NetStructureDto>,
    },
}

/// The ids of one page of destroyed nodes.
const NODE_PAGE_IDS: u16 = MAX_NODE_BITMAP_BYTES as u16 * 8;

/// The bitmaps of `ids` by page, each without trailing empty bytes; a page with none of
/// them is left out.
pub fn node_pages(ids: impl Iterator<Item = u16>) -> BTreeMap<u8, Vec<u8>> {
    let mut pages: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    for id in ids {
        // Every u16 falls into one of 33 pages.
        let bits = pages.entry((id / NODE_PAGE_IDS) as u8).or_default();
        let byte = usize::from(id % NODE_PAGE_IDS / 8);
        if byte >= bits.len() {
            bits.resize(byte + 1, 0);
        }
        bits[byte] |= 1 << (id % 8);
    }
    pages
}

/// The ids that the bitmap of a page of [`node_pages`] holds, in order.
pub fn node_ids(page: u8, bits: &[u8]) -> impl Iterator<Item = u16> + '_ {
    let first = u32::from(page) * u32::from(NODE_PAGE_IDS);
    bits.iter().zip(0_u32..).flat_map(move |(&byte, index)| {
        (0..8)
            .filter(move |bit| byte & (1 << bit) != 0)
            .filter_map(move |bit| u16::try_from(first + index * 8 + bit).ok())
    })
}

impl PacketKind {
    /// Classifies every UDP message into `GS` (GlobalServer), `BS` (BattleServer), or `Both`.
    pub fn realm(&self) -> ServerRealm {
        match self {
            Self::Hello { .. }
            | Self::Welcome { .. }
            | Self::Reject { .. }
            | Self::Ping { .. }
            | Self::Pong { .. }
            | Self::Disconnect
            | Self::ChatMessage { .. } => ServerRealm::Both,
            Self::LobbySyncRequest { .. }
            | Self::LobbySyncResponse { .. }
            | Self::RequestBsDirectory { .. }
            | Self::BsDirectoryPage { .. }
            | Self::RequestBsHandoff { .. }
            | Self::BsHandoffTicket(_) => ServerRealm::Gs,
            Self::InputCmd { .. }
            | Self::WorldSnapshot { .. }
            | Self::WorldOp { .. }
            | Self::WorldStateSync { .. }
            | Self::NodesDestroyed { .. }
            | Self::FieldSync { .. }
            | Self::PeerInfo { .. }
            | Self::InventorySnapshot { .. }
            | Self::CraftRequest { .. }
            | Self::CraftStateSync { .. }
            | Self::CraftResult { .. }
            | Self::BsSessionLogin(_)
            | Self::BattleEvents { .. }
            | Self::StructureSync { .. }
            | Self::ContainerOpen { .. }
            | Self::ContainerMove { .. }
            | Self::RenameStructure { .. }
            | Self::ContainerSync { .. }
            | Self::ProgressSync(_)
            | Self::DeathInfo(_)
            | Self::Notice { .. }
            | Self::CombatEvents { .. }
            | Self::EnemySync { .. } => ServerRealm::Bs,
        }
    }
}

/// Serializes `env` into a compact binary UDP datagram.
///
/// New crafting/inventory messages assert their local bounds instead of dropping data.
/// Invalid internal messages are programmer errors; untrusted input uses [`decode_packet`].
pub fn encode_packet(env: &PacketEnvelope) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&PROTOCOL_MAGIC);
    out.extend_from_slice(&PROTOCOL_VERSION.to_le_bytes());
    out.extend_from_slice(&env.seq.to_le_bytes());

    match &env.kind {
        PacketKind::Hello {
            client_version,
            account_name,
            desired_lang,
        } => {
            out.push(1);
            write_str(&mut out, client_version);
            write_str(&mut out, account_name);
            out.extend_from_slice(&desired_lang.to_le_bytes());
        }
        PacketKind::Welcome {
            player_id,
            tick,
            max_players,
            active_players,
            server_name,
        } => {
            out.push(2);
            out.extend_from_slice(&player_id.to_le_bytes());
            out.extend_from_slice(&tick.to_le_bytes());
            out.push(*max_players);
            out.push(*active_players);
            write_str(&mut out, server_name);
        }
        PacketKind::Reject { reason } => {
            out.push(REJECT_TAG);
            write_str(&mut out, reason);
        }
        PacketKind::Ping { client_time_ms } => {
            out.push(4);
            out.extend_from_slice(&client_time_ms.to_le_bytes());
        }
        PacketKind::Pong {
            client_time_ms,
            server_tick,
            online_count,
        } => {
            out.push(5);
            out.extend_from_slice(&client_time_ms.to_le_bytes());
            out.extend_from_slice(&server_tick.to_le_bytes());
            out.push(*online_count);
        }
        PacketKind::InputCmd {
            tick,
            move_xz,
            yaw,
            buttons,
            held_item_id,
        } => {
            out.push(6);
            out.extend_from_slice(&tick.to_le_bytes());
            out.extend_from_slice(&move_xz[0].to_le_bytes());
            out.extend_from_slice(&move_xz[1].to_le_bytes());
            out.extend_from_slice(&yaw.to_le_bytes());
            out.extend_from_slice(&buttons.to_le_bytes());
            out.extend_from_slice(&held_item_id.to_le_bytes());
        }
        PacketKind::WorldSnapshot {
            server_tick,
            total_online,
            peers,
        } => {
            out.push(7);
            out.extend_from_slice(&server_tick.to_le_bytes());
            out.push(*total_online);
            let count = peers.len().min(MAX_SNAPSHOT_PEERS);
            out.push(count as u8);
            for p in &peers[..count] {
                out.extend_from_slice(&p.player_id.to_le_bytes());
                out.extend_from_slice(&p.pos[0].to_le_bytes());
                out.extend_from_slice(&p.pos[1].to_le_bytes());
                out.extend_from_slice(&p.pos[2].to_le_bytes());
                out.extend_from_slice(&p.yaw.to_le_bytes());
                out.push(p.anim_state);
                out.push(p.flags);
                out.extend_from_slice(&p.held_item_id.to_le_bytes());
            }
        }
        PacketKind::Disconnect => {
            out.push(8);
        }
        PacketKind::WorldOp {
            op,
            target_id,
            param_a,
            param_b,
            arg,
            pos,
        } => {
            out.push(9);
            out.push(*op);
            out.extend_from_slice(&target_id.to_le_bytes());
            out.push(*param_a);
            out.push(*param_b);
            out.extend_from_slice(&arg.to_le_bytes());
            out.extend_from_slice(&pos[0].to_le_bytes());
            out.extend_from_slice(&pos[1].to_le_bytes());
            out.extend_from_slice(&pos[2].to_le_bytes());
        }
        PacketKind::WorldStateSync {
            world_rev,
            hp,
            wood,
            stone,
            iron,
            fiber,
            ammo,
            bandages,
            base_power_pct,
            nodes,
            drops,
            vehicles,
        } => {
            out.push(10);
            out.extend_from_slice(&world_rev.to_le_bytes());
            out.extend_from_slice(&hp.to_le_bytes());
            out.extend_from_slice(&wood.to_le_bytes());
            out.extend_from_slice(&stone.to_le_bytes());
            out.extend_from_slice(&iron.to_le_bytes());
            out.extend_from_slice(&fiber.to_le_bytes());
            out.extend_from_slice(&ammo.to_le_bytes());
            out.extend_from_slice(&bandages.to_le_bytes());
            out.push(*base_power_pct);
            let nc = nodes.len().min(MAX_SYNC_NODES);
            out.push(nc as u8);
            for n in &nodes[..nc] {
                out.extend_from_slice(&n.id.to_le_bytes());
                out.extend_from_slice(&n.hp.to_le_bytes());
            }
            let dc = drops.len().min(MAX_SYNC_DROPS);
            out.push(dc as u8);
            for d in &drops[..dc] {
                out.extend_from_slice(&d.id.to_le_bytes());
                out.push(d.kind);
                out.extend_from_slice(&d.pos[0].to_le_bytes());
                out.extend_from_slice(&d.pos[1].to_le_bytes());
                out.extend_from_slice(&d.pos[2].to_le_bytes());
                out.extend_from_slice(&d.unlock_secs.to_le_bytes());
            }
            let vc = vehicles.len().min(MAX_SYNC_VEHICLES);
            out.push(vc as u8);
            for v in &vehicles[..vc] {
                out.extend_from_slice(&v.id.to_le_bytes());
                out.extend_from_slice(&v.cfg_id.to_le_bytes());
                out.push(v.fuel_pct);
                out.extend_from_slice(&v.driver_id.to_le_bytes());
                out.extend_from_slice(&v.pos[0].to_le_bytes());
                out.extend_from_slice(&v.pos[1].to_le_bytes());
                out.extend_from_slice(&v.pos[2].to_le_bytes());
                out.extend_from_slice(&v.heading.to_le_bytes());
                out.extend(v.velocity_half_mps.map(|component| component as u8));
                out.extend(v.attitude.map(|component| component as u8));
                out.extend_from_slice(&v.hp.to_le_bytes());
                out.extend_from_slice(&v.max_hp.to_le_bytes());
                out.extend_from_slice(&v.ammo.to_le_bytes());
                out.extend_from_slice(&v.reload_ms.to_le_bytes());
            }
        }
        PacketKind::CraftRequest {
            request_id,
            drawing_id,
            create_num,
            near_building_instance_id,
        } => {
            assert!(*drawing_id > 0, "craft drawing ID must be positive");
            assert!(*create_num > 0, "craft count must be positive");
            out.push(11);
            out.extend_from_slice(&request_id.to_le_bytes());
            out.extend_from_slice(&drawing_id.to_le_bytes());
            out.extend_from_slice(&create_num.to_le_bytes());
            out.extend_from_slice(&near_building_instance_id.to_le_bytes());
        }
        PacketKind::InventorySnapshot {
            revision,
            page_index,
            page_count,
            items,
        } => {
            assert!(
                validate_inventory_page(*page_index, *page_count, items.len()).is_ok(),
                "invalid inventory page index or count"
            );
            assert!(
                items.iter().all(|item| item.item_id > 0 && item.num >= 0),
                "inventory IDs must be positive and amounts nonnegative"
            );
            out.push(12);
            out.extend_from_slice(&revision.to_le_bytes());
            out.extend_from_slice(&page_index.to_le_bytes());
            out.extend_from_slice(&page_count.to_le_bytes());
            out.extend_from_slice(&(items.len() as u16).to_le_bytes());
            for item in items {
                out.extend_from_slice(&item.item_id.to_le_bytes());
                out.extend_from_slice(&item.num.to_le_bytes());
            }
        }
        PacketKind::CraftStateSync { server_tick, queue } => {
            assert!(
                queue.len() <= MAX_CRAFT_QUEUE_ENTRIES,
                "craft queue exceeds local datagram bound"
            );
            assert!(
                queue
                    .iter()
                    .all(|entry| entry.drawing_id > 0 && entry.remaining_count > 0),
                "craft queue drawing IDs and remaining counts must be positive"
            );
            out.push(13);
            out.extend_from_slice(&server_tick.to_le_bytes());
            out.push(queue.len() as u8);
            for entry in queue {
                out.extend_from_slice(&entry.drawing_id.to_le_bytes());
                out.extend_from_slice(&entry.remaining_count.to_le_bytes());
                out.extend_from_slice(&entry.remaining_ms.to_le_bytes());
                out.extend_from_slice(&entry.batch_ms.to_le_bytes());
                out.extend_from_slice(&entry.facility_id.to_le_bytes());
            }
        }
        PacketKind::CraftResult {
            request_id,
            accepted,
            reason,
        } => {
            out.push(14);
            out.extend_from_slice(&request_id.to_le_bytes());
            out.push(u8::from(*accepted));
            write_str_exact(&mut out, reason);
        }
        PacketKind::ChatMessage {
            channel,
            sender_id,
            sender_name,
            text,
        } => {
            assert!(text.len() <= 192, "chat text exceeds local datagram bound");
            out.push(15);
            out.push(*channel);
            out.extend_from_slice(&sender_id.to_le_bytes());
            write_str_exact(&mut out, sender_name);
            write_str_exact(&mut out, text);
        }
        PacketKind::LobbySyncRequest {
            op,
            target_id,
            param,
            text,
        } => {
            out.push(16);
            out.push(*op);
            out.extend_from_slice(&target_id.to_le_bytes());
            out.extend_from_slice(&param.to_le_bytes());
            write_str_exact(&mut out, text);
        }
        PacketKind::LobbySyncResponse {
            op,
            target_id,
            accepted,
            gold,
            coupons,
            diamond,
            message,
        } => {
            out.push(17);
            out.push(*op);
            out.extend_from_slice(&target_id.to_le_bytes());
            out.push(u8::from(*accepted));
            out.extend_from_slice(&gold.to_le_bytes());
            out.extend_from_slice(&coupons.to_le_bytes());
            out.extend_from_slice(&diamond.to_le_bytes());
            write_str_exact(&mut out, message);
        }
        PacketKind::RequestBsDirectory {
            region_id,
            mode,
            war_type,
            competition,
            page,
            page_size,
            search,
        } => {
            out.push(18);
            out.push(*region_id);
            out.push(*mode);
            out.push(*war_type);
            out.push(u8::from(*competition));
            out.extend_from_slice(&page.to_le_bytes());
            out.push(*page_size);
            write_str(&mut out, search);
        }
        PacketKind::BsDirectoryPage {
            region_id,
            mode,
            war_type,
            page,
            page_max,
            servers,
        } => {
            assert!(
                servers.len() <= MAX_BS_PAGE_ITEMS,
                "BS directory page exceeds {MAX_BS_PAGE_ITEMS} items"
            );
            out.push(19);
            out.push(*region_id);
            out.push(*mode);
            out.push(*war_type);
            out.extend_from_slice(&page.to_le_bytes());
            out.extend_from_slice(&page_max.to_le_bytes());
            out.push(servers.len() as u8);
            for s in servers {
                out.extend_from_slice(&s.bs_id.to_le_bytes());
                out.push(s.region_id);
                out.push(s.mode);
                out.push(s.submode);
                out.push(s.war_type);
                out.push(s.map_id);
                out.extend_from_slice(&s.online_num.to_le_bytes());
                out.extend_from_slice(&s.online_max.to_le_bytes());
                out.extend_from_slice(&s.close_time_hours.to_le_bytes());
                out.extend_from_slice(&s.ping_ms.to_le_bytes());
                out.push(u8::from(s.has_password));
                write_str(&mut out, &s.name);
                write_str(&mut out, &s.ip);
                out.extend_from_slice(&s.port.to_le_bytes());
            }
        }
        PacketKind::RequestBsHandoff {
            bs_id,
            role_name,
            sex_male,
            role_preset_id,
            talent_physique_lv,
            talent_mental_lv,
            unlocked_talent_count,
            blueprint_count,
        } => {
            out.push(20);
            out.extend_from_slice(&bs_id.to_le_bytes());
            write_str(&mut out, role_name);
            out.push(u8::from(*sex_male));
            out.extend_from_slice(&role_preset_id.to_le_bytes());
            out.push(*talent_physique_lv);
            out.push(*talent_mental_lv);
            out.push(*unlocked_talent_count);
            out.push(*blueprint_count);
        }
        PacketKind::BsHandoffTicket(dto) => {
            out.push(21);
            write_handoff(&mut out, dto);
        }
        PacketKind::BsSessionLogin(dto) => {
            out.push(22);
            write_handoff(&mut out, dto);
        }
        PacketKind::BattleEvents {
            server_tick,
            status,
            effects,
            sounds,
            peer_sexes,
            structure_skins,
            seats,
        } => {
            out.push(23);
            out.extend_from_slice(&server_tick.to_le_bytes());
            out.extend_from_slice(&status.radiation.to_le_bytes());
            out.push(status.battle_level);
            out.extend_from_slice(&status.battle_exp.to_le_bytes());
            out.extend_from_slice(&status.hunger.to_le_bytes());
            out.extend_from_slice(&status.thirst.to_le_bytes());
            let ec = effects.len().min(MAX_SYNC_EFFECTS);
            out.push(ec as u8);
            for e in &effects[..ec] {
                out.extend_from_slice(&e.effect_id.to_le_bytes());
                out.extend_from_slice(&e.pos[0].to_le_bytes());
                out.extend_from_slice(&e.pos[1].to_le_bytes());
                out.extend_from_slice(&e.pos[2].to_le_bytes());
                out.extend_from_slice(&e.yaw.to_le_bytes());
                out.extend_from_slice(&e.target_player_id.to_le_bytes());
            }
            let sc = sounds.len().min(MAX_SYNC_SOUNDS);
            out.push(sc as u8);
            for s in &sounds[..sc] {
                out.extend_from_slice(&s.sound_id.to_le_bytes());
                out.extend_from_slice(&s.pos[0].to_le_bytes());
                out.extend_from_slice(&s.pos[1].to_le_bytes());
                out.extend_from_slice(&s.pos[2].to_le_bytes());
                out.extend_from_slice(&s.target_player_id.to_le_bytes());
                out.push(u8::from(s.stop));
            }
            let pc = peer_sexes.len().min(MAX_SYNC_PEER_SEX);
            out.push(pc as u8);
            for ps in &peer_sexes[..pc] {
                out.extend_from_slice(&ps.player_id.to_le_bytes());
                out.push(u8::from(ps.sex_male));
            }
            let skc = structure_skins.len().min(MAX_SYNC_SKINS);
            out.push(skc as u8);
            for (sid, skin_id) in &structure_skins[..skc] {
                out.extend_from_slice(&sid.to_le_bytes());
                out.extend_from_slice(&skin_id.to_le_bytes());
            }
            let seat_count = seats.len().min(MAX_SYNC_SEATS);
            out.push(seat_count as u8);
            for s in &seats[..seat_count] {
                out.extend_from_slice(&s.vehicle_id.to_le_bytes());
                out.push(s.seat);
                out.extend_from_slice(&s.player_id.to_le_bytes());
            }
        }
        PacketKind::StructureSync {
            page,
            structures,
        } => {
            out.push(24);
            out.extend_from_slice(&page.to_le_bytes());
            write_list(&mut out, structures, MAX_SYNC_STRUCTURES, write_structure);
        }
        PacketKind::ContainerOpen { kind, id } => {
            out.push(25);
            out.push(kind.map_or(0, |kind| kind as u8));
            out.extend_from_slice(&id.to_le_bytes());
        }
        PacketKind::ContainerMove { kind, id, put, item_id, amount, wear } => {
            out.push(26);
            out.push(*kind as u8);
            out.extend_from_slice(&id.to_le_bytes());
            out.push(u8::from(*put));
            out.extend_from_slice(&item_id.to_le_bytes());
            out.extend_from_slice(&amount.to_le_bytes());
            out.extend_from_slice(&wear.to_le_bytes());
        }
        PacketKind::RenameStructure { id, name } => {
            assert!(
                name.chars().count() <= MAX_STRUCTURE_NAME_CHARS,
                "structure name exceeds {MAX_STRUCTURE_NAME_CHARS} characters"
            );
            out.push(27);
            out.extend_from_slice(&id.to_le_bytes());
            write_str_exact(&mut out, name);
        }
        PacketKind::ContainerSync { kind, id, name, slots, page, pages, rows, upkeep } => {
            out.push(28);
            out.push(kind.map_or(0, |kind| kind as u8));
            out.extend_from_slice(&id.to_le_bytes());
            write_name(&mut out, name);
            out.extend_from_slice(&slots.to_le_bytes());
            out.extend_from_slice(&[*page, *pages]);
            write_list(&mut out, rows, MAX_CONTAINER_ROWS, write_row);
            out.push(u8::from(upkeep.is_some()));
            if let Some(upkeep) = upkeep {
                out.extend_from_slice(&upkeep.minutes_left.to_le_bytes());
                out.extend_from_slice(&upkeep.foundations.to_le_bytes());
                out.extend_from_slice(&upkeep.other_parts.to_le_bytes());
                write_list(&mut out, &upkeep.items, MAX_UPKEEP_ITEMS, |out, item| {
                    out.extend_from_slice(&item.item_id.to_le_bytes());
                    out.extend_from_slice(&item.stored.to_le_bytes());
                    out.extend_from_slice(&item.cost.to_le_bytes());
                });
            }
        }
        PacketKind::ProgressSync(progress) => {
            out.push(29);
            write_drawings(&mut out, &progress.learned_drawings);
            for item_id in progress.equipped {
                out.extend_from_slice(&item_id.to_le_bytes());
            }
            for cell in &progress.safe_box {
                write_row(&mut out, cell);
            }
            out.extend_from_slice(&progress.max_hp.to_le_bytes());
            out.push(progress.lung);
            out.push(progress.heat);
            out.extend_from_slice(&progress.use_item.to_le_bytes());
            for value in [
                progress.use_left_ms,
                progress.use_total_ms,
                progress.downed_left_ms,
                progress.roll_cooldown_ms,
                progress.dead_left_ms,
                progress.next_airdrop_secs,
                progress.next_heli_secs,
            ] {
                out.extend_from_slice(&value.to_le_bytes());
            }
            write_list(&mut out, &progress.worn, MAX_SYNC_WORN, |out, worn| {
                out.extend_from_slice(&worn.item_id.to_le_bytes());
                out.extend_from_slice(&worn.left.to_le_bytes());
            });
            out.extend_from_slice(&progress.quest_group.to_le_bytes());
            for count in progress.quest_counts {
                out.extend_from_slice(&count.to_le_bytes());
            }
            write_list(&mut out, &progress.cabinets, MAX_SYNC_CABINETS, |out, at| {
                out.extend_from_slice(&at[0].to_le_bytes());
                out.extend_from_slice(&at[1].to_le_bytes());
            });
            write_list(&mut out, progress.death_box.as_slice(), 1, |out, at| {
                out.extend_from_slice(&at[0].to_le_bytes());
                out.extend_from_slice(&at[1].to_le_bytes());
            });
        }
        PacketKind::DeathInfo(info) => {
            out.push(30);
            out.push(info.killer_kind);
            write_name(&mut out, &info.killer_name);
            out.push(info.level);
            out.extend_from_slice(&info.weapon_item.to_le_bytes());
            out.extend_from_slice(&[info.body_part, info.page, info.pages]);
            write_list(&mut out, &info.lost, MAX_DEATH_ROWS, write_row);
            write_list(&mut out, &info.respawns, MAX_RESPAWN_POINTS, |out, point| {
                out.extend_from_slice(&point.structure_id.to_le_bytes());
                out.extend_from_slice(&point.part_id.to_le_bytes());
                write_pos(out, point.pos);
                out.extend_from_slice(&point.ready_secs.to_le_bytes());
            });
            write_pos(&mut out, info.pos);
        }
        PacketKind::Notice { code, arg } => {
            out.push(31);
            out.push(*code);
            out.extend_from_slice(&arg.to_le_bytes());
        }
        PacketKind::CombatEvents { server_tick, damage, explosions, kills } => {
            out.push(32);
            out.extend_from_slice(&server_tick.to_le_bytes());
            write_list(&mut out, damage, MAX_SYNC_DAMAGE_NUMBERS, |out, number| {
                write_pos(out, number.pos);
                out.extend_from_slice(&number.amount.to_le_bytes());
            });
            write_list(&mut out, explosions, MAX_SYNC_EXPLOSIONS, |out, explosion| {
                write_pos(out, explosion.pos);
                out.extend_from_slice(&explosion.radius.to_le_bytes());
                out.extend_from_slice(&explosion.item_id.to_le_bytes());
            });
            write_list(&mut out, kills, MAX_SYNC_KILLS, |out, kill| {
                write_name(out, &kill.killer);
                write_name(out, &kill.victim);
                out.extend_from_slice(&kill.weapon_item.to_le_bytes());
            });
        }
        PacketKind::EnemySync { world_rev, enemies } => {
            out.push(33);
            out.extend_from_slice(&world_rev.to_le_bytes());
            write_list(&mut out, enemies, MAX_SYNC_ENEMIES, |out, e| {
                out.extend_from_slice(&e.id.to_le_bytes());
                out.push(e.table);
                out.extend_from_slice(&e.cfg_id.to_le_bytes());
                out.push(e.flags);
                write_pos(out, e.pos);
                out.extend_from_slice(&e.yaw.to_le_bytes());
                out.extend_from_slice(&e.hp.to_le_bytes());
                out.extend_from_slice(&e.max_hp.to_le_bytes());
                out.extend_from_slice(&e.shield.to_le_bytes());
            });
        }
        PacketKind::NodesDestroyed { page, bits } => {
            out.push(34);
            out.push(*page);
            write_list(&mut out, bits, MAX_NODE_BITMAP_BYTES, |out, &byte| out.push(byte));
        }
        PacketKind::FieldSync { batch, page, pages, rows } => {
            out.push(35);
            out.extend_from_slice(&batch.to_le_bytes());
            out.extend_from_slice(&[*page, *pages]);
            write_list(&mut out, rows, MAX_FIELD_ROWS, write_structure);
        }
        PacketKind::PeerInfo { rows } => {
            out.push(36);
            write_list(&mut out, rows, MAX_PEER_INFO, |out, row| {
                out.extend_from_slice(&row.player_id.to_le_bytes());
                out.extend_from_slice(&row.hp.to_le_bytes());
                out.extend_from_slice(&row.max_hp.to_le_bytes());
                write_str(out, &peer_name(&row.name));
            });
        }
    }
    out
}

fn write_structure(out: &mut Vec<u8>, s: &NetStructureDto) {
    out.extend_from_slice(&s.id.to_le_bytes());
    out.extend_from_slice(&s.owner_id.to_le_bytes());
    out.extend_from_slice(&s.part_id.to_le_bytes());
    out.extend_from_slice(&s.yaw_deg.to_le_bytes());
    out.push(s.flags);
    write_pos(out, s.pos);
    out.extend_from_slice(&s.hp.to_le_bytes());
    out.extend_from_slice(&s.max_hp.to_le_bytes());
    out.extend_from_slice(&s.store.to_le_bytes());
}

fn read_structure(cur: &mut Cursor<&[u8]>) -> Result<NetStructureDto, String> {
    Ok(NetStructureDto {
        id: read_u32(cur)?,
        owner_id: read_u16(cur)?,
        part_id: read_i32(cur)?,
        yaw_deg: read_u16(cur)?,
        flags: read_u8(cur)?,
        pos: [read_f32(cur)?, read_f32(cur)?, read_f32(cur)?],
        hp: read_u32(cur)?,
        max_hp: read_u32(cur)?,
        store: read_u32(cur)?,
    })
}

/// A list of at most `cap` entries behind a count byte; more are left out.
/// Writes the count and the steps of an ascending id list. An id out of order and what no
/// longer fits are left out.
fn write_drawings(out: &mut Vec<u8>, ids: &[u32]) {
    let (mut steps, mut last, mut count) = (Vec::new(), 0_u32, 0_usize);
    for &id in ids {
        if id <= last || count == MAX_SYNC_DRAWINGS {
            continue;
        }
        let mut step = id - last;
        let mut bytes = Vec::with_capacity(5);
        while step >= 0x80 {
            bytes.push(step as u8 | 0x80);
            step >>= 7;
        }
        bytes.push(step as u8);
        if steps.len() + bytes.len() > MAX_SYNC_DRAWING_BYTES {
            break;
        }
        steps.append(&mut bytes);
        (last, count) = (id, count + 1);
    }
    out.extend_from_slice(&(count as u16).to_le_bytes());
    out.append(&mut steps);
}

fn read_drawings(cur: &mut Cursor<&[u8]>) -> Result<Vec<u32>, String> {
    let count = usize::from(read_u16(cur)?);
    if count > MAX_SYNC_DRAWINGS {
        return Err(format!("drawing count {count} exceeds {MAX_SYNC_DRAWINGS}"));
    }
    let mut last = 0_u32;
    (0..count)
        .map(|_| {
            let mut step = 0_u64;
            for shift in (0..35).step_by(7) {
                let byte = read_u8(cur)?;
                step |= u64::from(byte & 0x7F) << shift;
                if byte < 0x80 {
                    let id = u32::try_from(u64::from(last) + step).map_err(|_| "drawing id overflows")?;
                    if step == 0 {
                        return Err("drawing ids must ascend".to_owned());
                    }
                    last = id;
                    return Ok(id);
                }
            }
            Err("drawing step too long".to_owned())
        })
        .collect()
}

fn write_list<T>(out: &mut Vec<u8>, list: &[T], cap: usize, write: impl Fn(&mut Vec<u8>, &T)) {
    let count = list.len().min(cap);
    out.push(count as u8);
    for entry in &list[..count] {
        write(out, entry);
    }
}

fn read_list<T>(
    cur: &mut Cursor<&[u8]>,
    cap: usize,
    what: &str,
    read: impl Fn(&mut Cursor<&[u8]>) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let count = usize::from(read_u8(cur)?);
    if count > cap {
        return Err(format!("{what} count {count} exceeds {cap}"));
    }
    (0..count).map(|_| read(cur)).collect()
}

fn write_pos(out: &mut Vec<u8>, pos: [f32; 3]) {
    for part in pos {
        out.extend_from_slice(&part.to_le_bytes());
    }
}

/// A number that the other side acts on, which must be finite.
fn read_finite(cur: &mut Cursor<&[u8]>) -> Result<f32, String> {
    let value = read_f32(cur)?;
    if value.is_finite() { Ok(value) } else { Err("number is not finite".to_owned()) }
}

fn read_pos(cur: &mut Cursor<&[u8]>) -> Result<[f32; 3], String> {
    Ok([read_finite(cur)?, read_finite(cur)?, read_finite(cur)?])
}

fn write_row(out: &mut Vec<u8>, row: &NetItemRow) {
    out.extend_from_slice(&row.item_id.to_le_bytes());
    out.extend_from_slice(&row.amount.to_le_bytes());
    out.extend_from_slice(&row.wear.to_le_bytes());
}

/// A row that holds something, or an empty safe box cell when `may_be_empty`.
fn read_row(cur: &mut Cursor<&[u8]>, may_be_empty: bool) -> Result<NetItemRow, String> {
    let row = NetItemRow { item_id: read_i32(cur)?, amount: read_i32(cur)?, wear: read_u16(cur)? };
    let empty = may_be_empty && row == NetItemRow::default();
    if !empty && (row.item_id <= 0 || row.amount <= 0) {
        return Err("item IDs and amounts must be positive".to_owned());
    }
    Ok(row)
}

/// A name cut to [`MAX_NAME_BYTES`] at a character boundary.
fn write_name(out: &mut Vec<u8>, name: &str) {
    write_str(out, &name[..name.floor_char_boundary(MAX_NAME_BYTES)]);
}

fn read_name(cur: &mut Cursor<&[u8]>) -> Result<String, String> {
    let name = read_str(cur)?;
    if name.len() > MAX_NAME_BYTES {
        return Err(format!("name of {} bytes exceeds {MAX_NAME_BYTES}", name.len()));
    }
    Ok(name)
}

fn read_container(cur: &mut Cursor<&[u8]>) -> Result<Option<ContainerKind>, String> {
    let code = read_u8(cur)?;
    if code == 0 {
        return Ok(None);
    }
    ContainerKind::from_wire(code).map(Some).ok_or_else(|| format!("unknown container kind {code}"))
}

/// The page number and page count of a paged message.
fn read_page(cur: &mut Cursor<&[u8]>) -> Result<(u8, u8), String> {
    let (page, pages) = (read_u8(cur)?, read_u8(cur)?);
    if page >= pages {
        return Err(format!("invalid page {page} of {pages}"));
    }
    Ok((page, pages))
}

/// The answer to a datagram of another protocol version: a `Reject` whose header carries the
/// sender's version, so that the sender can read it. `None` for a datagram of this version, for
/// one without the magic and for a `Reject`, which is never answered. [designed]
pub fn version_reject(datagram: &[u8]) -> Option<Vec<u8>> {
    if datagram.len() < 11 || datagram[..4] != PROTOCOL_MAGIC || datagram[10] == REJECT_TAG {
        return None;
    }
    let version = u16::from_le_bytes([datagram[4], datagram[5]]);
    if version == PROTOCOL_VERSION {
        return None;
    }
    let mut reply = encode_packet(&PacketEnvelope {
        seq: 0,
        kind: PacketKind::Reject {
            reason: format!("protocol_version_mismatch: server v{PROTOCOL_VERSION}, client v{version}"),
        },
    });
    reply[4..6].copy_from_slice(&datagram[4..6]);
    Some(reply)
}

fn write_handoff(out: &mut Vec<u8>, dto: &GsToBsHandoffDto) {
    out.extend_from_slice(&dto.ticket_id.to_le_bytes());
    out.extend_from_slice(&dto.bs_id.to_le_bytes());
    out.push(dto.game_mode);
    out.push(dto.map_id);
    out.push(dto.region_id);
    write_str(out, &dto.account_name);
    write_str(out, &dto.role_name);
    out.push(u8::from(dto.sex_male));
    out.extend_from_slice(&dto.role_preset_id.to_le_bytes());
    out.push(dto.talent_physique_lv);
    out.push(dto.talent_mental_lv);
    out.push(dto.unlocked_talent_count);
    out.push(dto.blueprint_count);
    write_str(out, &dto.bs_ip);
    out.extend_from_slice(&dto.bs_port.to_le_bytes());
}

/// Validates framing magic/version and decodes a UDP datagram.
pub fn decode_packet(bytes: &[u8]) -> Result<PacketEnvelope, String> {
    if bytes.len() < 11 {
        return Err(format!("truncated packet header ({} bytes)", bytes.len()));
    }
    if bytes[..4] != PROTOCOL_MAGIC {
        return Err("invalid packet magic".to_owned());
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != PROTOCOL_VERSION {
        return Err(format!("unsupported protocol version {version}"));
    }
    let seq = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
    let tag = bytes[10];

    let mut cur = Cursor::new(&bytes[11..]);
    let kind = match tag {
        1 => PacketKind::Hello {
            client_version: read_str(&mut cur)?,
            account_name: read_str(&mut cur)?,
            desired_lang: read_i32(&mut cur)?,
        },
        2 => PacketKind::Welcome {
            player_id: read_u16(&mut cur)?,
            tick: read_u32(&mut cur)?,
            max_players: read_u8(&mut cur)?,
            active_players: read_u8(&mut cur)?,
            server_name: read_str(&mut cur)?,
        },
        REJECT_TAG => PacketKind::Reject {
            reason: read_str(&mut cur)?,
        },
        4 => PacketKind::Ping {
            client_time_ms: read_u64(&mut cur)?,
        },
        5 => PacketKind::Pong {
            client_time_ms: read_u64(&mut cur)?,
            server_tick: read_u32(&mut cur)?,
            online_count: read_u8(&mut cur)?,
        },
        6 => PacketKind::InputCmd {
            tick: read_u32(&mut cur)?,
            // A NaN here would end in the player's own position, for good.
            move_xz: [read_finite(&mut cur)?, read_finite(&mut cur)?],
            yaw: read_finite(&mut cur)?,
            buttons: read_u16(&mut cur)?,
            held_item_id: read_u16(&mut cur)?,
        },
        7 => {
            let server_tick = read_u32(&mut cur)?;
            let total_online = read_u8(&mut cur)?;
            let count = usize::from(read_u8(&mut cur)?);
            if count > MAX_SNAPSHOT_PEERS {
                return Err(format!(
                    "snapshot peer count {count} exceeds {MAX_SNAPSHOT_PEERS}"
                ));
            }
            let mut peers = Vec::with_capacity(count);
            for _ in 0..count {
                peers.push(NetPlayerState {
                    player_id: read_u16(&mut cur)?,
                    pos: [
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                    ],
                    yaw: read_f32(&mut cur)?,
                    anim_state: read_u8(&mut cur)?,
                    flags: read_u8(&mut cur)?,
                    held_item_id: read_u16(&mut cur)?,
                });
            }
            PacketKind::WorldSnapshot {
                server_tick,
                total_online,
                peers,
            }
        }
        8 => PacketKind::Disconnect,
        9 => PacketKind::WorldOp {
            op: read_u8(&mut cur)?,
            target_id: read_u32(&mut cur)?,
            param_a: read_u8(&mut cur)?,
            param_b: read_u8(&mut cur)?,
            arg: read_i32(&mut cur)?,
            // A NaN here passes distance tests and ends in a panic of the server's step.
            pos: read_pos(&mut cur)?,
        },
        10 => {
            let world_rev = read_u32(&mut cur)?;
            let hp = read_u16(&mut cur)?;
            let wood = read_u32(&mut cur)?;
            let stone = read_u32(&mut cur)?;
            let iron = read_u32(&mut cur)?;
            let fiber = read_u32(&mut cur)?;
            let ammo = read_u16(&mut cur)?;
            let bandages = read_u16(&mut cur)?;
            let base_power_pct = read_u8(&mut cur)?;
            let nc = usize::from(read_u8(&mut cur)?);
            if nc > MAX_SYNC_NODES {
                return Err(format!("sync node count {nc} exceeds {MAX_SYNC_NODES}"));
            }
            let mut nodes = Vec::with_capacity(nc);
            for _ in 0..nc {
                nodes.push(NetNodeHpDto {
                    id: read_u16(&mut cur)?,
                    hp: read_u16(&mut cur)?,
                });
            }
            let dc = usize::from(read_u8(&mut cur)?);
            if dc > MAX_SYNC_DROPS {
                return Err(format!("sync drop count {dc} exceeds {MAX_SYNC_DROPS}"));
            }
            let mut drops = Vec::with_capacity(dc);
            for _ in 0..dc {
                drops.push(NetLootDropDto {
                    id: read_u16(&mut cur)?,
                    kind: read_u8(&mut cur)?,
                    pos: [
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                    ],
                    unlock_secs: read_u16(&mut cur)?,
                });
            }
            let vc = usize::from(read_u8(&mut cur)?);
            if vc > MAX_SYNC_VEHICLES {
                return Err(format!(
                    "sync vehicle count {vc} exceeds {MAX_SYNC_VEHICLES}"
                ));
            }
            let mut vehicles = Vec::with_capacity(vc);
            for _ in 0..vc {
                vehicles.push(NetVehicleDto {
                    id: read_u16(&mut cur)?,
                    cfg_id: read_i32(&mut cur)?,
                    fuel_pct: read_u8(&mut cur)?,
                    driver_id: read_u16(&mut cur)?,
                    pos: [
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                    ],
                    heading: read_u16(&mut cur)?,
                    velocity_half_mps: [
                        read_u8(&mut cur)? as i8,
                        read_u8(&mut cur)? as i8,
                        read_u8(&mut cur)? as i8,
                    ],
                    attitude: [read_u8(&mut cur)? as i8, read_u8(&mut cur)? as i8, read_u8(&mut cur)? as i8],
                    hp: read_u32(&mut cur)?,
                    max_hp: read_u32(&mut cur)?,
                    ammo: read_u16(&mut cur)?,
                    reload_ms: read_u16(&mut cur)?,
                });
            }
            PacketKind::WorldStateSync {
                world_rev,
                hp,
                wood,
                stone,
                iron,
                fiber,
                ammo,
                bandages,
                base_power_pct,
                nodes,
                drops,
                vehicles,
            }
        }
        11 => {
            let request_id = read_u32(&mut cur)?;
            let drawing_id = read_i32(&mut cur)?;
            let create_num = read_i32(&mut cur)?;
            let near_building_instance_id = read_i64(&mut cur)?;
            if drawing_id <= 0 || create_num <= 0 {
                return Err("craft drawing ID and count must be positive".to_owned());
            }
            PacketKind::CraftRequest {
                request_id,
                drawing_id,
                create_num,
                near_building_instance_id,
            }
        }
        12 => {
            let revision = read_u32(&mut cur)?;
            let page_index = read_u16(&mut cur)?;
            let page_count = read_u16(&mut cur)?;
            let count = usize::from(read_u16(&mut cur)?);
            validate_inventory_page(page_index, page_count, count)?;
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                let item_id = read_i32(&mut cur)?;
                let num = read_i32(&mut cur)?;
                if item_id <= 0 || num < 0 {
                    return Err("inventory IDs must be positive and amounts nonnegative".to_owned());
                }
                items.push(NetInventoryItemDto { item_id, num });
            }
            PacketKind::InventorySnapshot {
                revision,
                page_index,
                page_count,
                items,
            }
        }
        13 => {
            let server_tick = read_u32(&mut cur)?;
            let count = usize::from(read_u8(&mut cur)?);
            if count > MAX_CRAFT_QUEUE_ENTRIES {
                return Err(format!(
                    "craft queue count {count} exceeds {MAX_CRAFT_QUEUE_ENTRIES}"
                ));
            }
            let mut queue = Vec::with_capacity(count);
            for _ in 0..count {
                let entry = NetCraftQueueDto {
                    drawing_id: read_i32(&mut cur)?,
                    remaining_count: read_i32(&mut cur)?,
                    remaining_ms: read_u32(&mut cur)?,
                    batch_ms: read_u32(&mut cur)?,
                    facility_id: read_i64(&mut cur)?,
                };
                if entry.drawing_id <= 0 || entry.remaining_count <= 0 {
                    return Err(
                        "craft queue drawing IDs and remaining counts must be positive".to_owned(),
                    );
                }
                queue.push(entry);
            }
            PacketKind::CraftStateSync { server_tick, queue }
        }
        14 => PacketKind::CraftResult {
            request_id: read_u32(&mut cur)?,
            accepted: read_bool(&mut cur)?,
            reason: read_str(&mut cur)?,
        },
        15 => {
            let channel = read_u8(&mut cur)?;
            let sender_id = read_u16(&mut cur)?;
            let sender_name = read_str(&mut cur)?;
            let text = read_str(&mut cur)?;
            if text.len() > 192 {
                return Err("chat message exceeds 192 bytes".to_owned());
            }
            PacketKind::ChatMessage {
                channel,
                sender_id,
                sender_name,
                text,
            }
        }
        16 => PacketKind::LobbySyncRequest {
            op: read_u8(&mut cur)?,
            target_id: read_i32(&mut cur)?,
            param: read_i32(&mut cur)?,
            text: read_str(&mut cur)?,
        },
        17 => PacketKind::LobbySyncResponse {
            op: read_u8(&mut cur)?,
            target_id: read_i32(&mut cur)?,
            accepted: read_bool(&mut cur)?,
            gold: read_u32(&mut cur)?,
            coupons: read_u32(&mut cur)?,
            diamond: read_u32(&mut cur)?,
            message: read_str(&mut cur)?,
        },
        18 => PacketKind::RequestBsDirectory {
            region_id: read_u8(&mut cur)?,
            mode: read_u8(&mut cur)?,
            war_type: read_u8(&mut cur)?,
            competition: read_bool(&mut cur)?,
            page: read_u16(&mut cur)?,
            page_size: read_u8(&mut cur)?,
            search: read_str(&mut cur)?,
        },
        19 => {
            let region_id = read_u8(&mut cur)?;
            let mode = read_u8(&mut cur)?;
            let war_type = read_u8(&mut cur)?;
            let page = read_u16(&mut cur)?;
            let page_max = read_u16(&mut cur)?;
            let count = usize::from(read_u8(&mut cur)?);
            if count > MAX_BS_PAGE_ITEMS {
                return Err(format!(
                    "bs directory count {count} exceeds {MAX_BS_PAGE_ITEMS}"
                ));
            }
            let mut servers = Vec::with_capacity(count);
            for _ in 0..count {
                servers.push(BsServerInfoDto {
                    bs_id: read_u32(&mut cur)?,
                    region_id: read_u8(&mut cur)?,
                    mode: read_u8(&mut cur)?,
                    submode: read_u8(&mut cur)?,
                    war_type: read_u8(&mut cur)?,
                    map_id: read_u8(&mut cur)?,
                    online_num: read_u16(&mut cur)?,
                    online_max: read_u16(&mut cur)?,
                    close_time_hours: read_u16(&mut cur)?,
                    ping_ms: read_u16(&mut cur)?,
                    has_password: read_bool(&mut cur)?,
                    name: read_str(&mut cur)?,
                    ip: read_str(&mut cur)?,
                    port: read_u16(&mut cur)?,
                });
            }
            PacketKind::BsDirectoryPage {
                region_id,
                mode,
                war_type,
                page,
                page_max,
                servers,
            }
        }
        20 => PacketKind::RequestBsHandoff {
            bs_id: read_u32(&mut cur)?,
            role_name: read_str(&mut cur)?,
            sex_male: read_bool(&mut cur)?,
            role_preset_id: read_i32(&mut cur)?,
            talent_physique_lv: read_u8(&mut cur)?,
            talent_mental_lv: read_u8(&mut cur)?,
            unlocked_talent_count: read_u8(&mut cur)?,
            blueprint_count: read_u8(&mut cur)?,
        },
        21 => PacketKind::BsHandoffTicket(read_handoff(&mut cur)?),
        22 => PacketKind::BsSessionLogin(read_handoff(&mut cur)?),
        23 => {
            let server_tick = read_u32(&mut cur)?;
            let radiation = read_u16(&mut cur)?;
            let battle_level = read_u8(&mut cur)?;
            let battle_exp = read_u32(&mut cur)?;
            let hunger = read_u16(&mut cur)?;
            let thirst = read_u16(&mut cur)?;
            if hunger > MAX_VITAL || thirst > MAX_VITAL { return Err("Invalid battle vitals".into()); }
            let ec = usize::from(read_u8(&mut cur)?);
            if ec > MAX_SYNC_EFFECTS {
                return Err(format!("battle effects {ec} exceeds {MAX_SYNC_EFFECTS}"));
            }
            let mut effects = Vec::with_capacity(ec);
            for _ in 0..ec {
                effects.push(NetEffectBroadcast {
                    effect_id: read_i32(&mut cur)?,
                    pos: [
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                    ],
                    yaw: read_f32(&mut cur)?,
                    target_player_id: read_u16(&mut cur)?,
                });
            }
            let sc = usize::from(read_u8(&mut cur)?);
            if sc > MAX_SYNC_SOUNDS {
                return Err(format!("battle sounds {sc} exceeds {MAX_SYNC_SOUNDS}"));
            }
            let mut sounds = Vec::with_capacity(sc);
            for _ in 0..sc {
                sounds.push(NetSoundBroadcast {
                    sound_id: read_i32(&mut cur)?,
                    pos: [
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                        read_f32(&mut cur)?,
                    ],
                    target_player_id: read_u16(&mut cur)?,
                    stop: read_bool(&mut cur)?,
                });
            }
            let pc = usize::from(read_u8(&mut cur)?);
            if pc > MAX_SYNC_PEER_SEX {
                return Err(format!("peer sex count {pc} exceeds {MAX_SYNC_PEER_SEX}"));
            }
            let mut peer_sexes = Vec::with_capacity(pc);
            for _ in 0..pc {
                peer_sexes.push(NetPeerSexDto {
                    player_id: read_u16(&mut cur)?,
                    sex_male: read_bool(&mut cur)?,
                });
            }
            let skc = usize::from(read_u8(&mut cur)?);
            if skc > MAX_SYNC_SKINS {
                return Err(format!("structure skins {skc} exceeds {MAX_SYNC_SKINS}"));
            }
            let mut structure_skins = Vec::with_capacity(skc);
            for _ in 0..skc {
                structure_skins.push((read_u32(&mut cur)?, read_i32(&mut cur)?));
            }
            let seat_count = usize::from(read_u8(&mut cur)?);
            if seat_count > MAX_SYNC_SEATS {
                return Err(format!("seat count {seat_count} exceeds {MAX_SYNC_SEATS}"));
            }
            let mut seats = Vec::with_capacity(seat_count);
            for _ in 0..seat_count {
                seats.push(NetSeatDto {
                    vehicle_id: read_u16(&mut cur)?,
                    seat: read_u8(&mut cur)?,
                    player_id: read_u16(&mut cur)?,
                });
            }
            PacketKind::BattleEvents {
                server_tick,
                status: NetBattleStatusSync {
                    radiation,
                    battle_level,
                    battle_exp,
                    hunger,
                    thirst,
                },
                effects,
                sounds,
                peer_sexes,
                structure_skins,
                seats,
            }
        }
        24 => PacketKind::StructureSync {
            page: read_u16(&mut cur)?,
            structures: read_list(&mut cur, MAX_SYNC_STRUCTURES, "sync structure", read_structure)?,
        },
        25 => PacketKind::ContainerOpen { kind: read_container(&mut cur)?, id: read_u32(&mut cur)? },
        26 => {
            let kind = read_container(&mut cur)?.ok_or("a move needs a container")?;
            let id = read_u32(&mut cur)?;
            let put = read_bool(&mut cur)?;
            let item_id = read_i32(&mut cur)?;
            let amount = read_i32(&mut cur)?;
            let wear = read_u16(&mut cur)?;
            // Item 0 is "all that fits", which only a take can mean.
            if item_id < 0 || amount < 0 || (item_id == 0 && put) || (item_id > 0 && amount == 0) {
                return Err(format!("invalid container move of {amount} of item {item_id}"));
            }
            PacketKind::ContainerMove { kind, id, put, item_id, amount, wear }
        }
        27 => {
            let id = read_u32(&mut cur)?;
            let name = read_str(&mut cur)?;
            if name.chars().count() > MAX_STRUCTURE_NAME_CHARS || name.chars().any(char::is_control) {
                return Err("invalid structure name".to_owned());
            }
            PacketKind::RenameStructure { id, name }
        }
        28 => {
            let kind = read_container(&mut cur)?;
            let id = read_u32(&mut cur)?;
            let name = read_name(&mut cur)?;
            let slots = read_u16(&mut cur)?;
            let (page, pages) = read_page(&mut cur)?;
            let rows = read_list(&mut cur, MAX_CONTAINER_ROWS, "container row", |cur| read_row(cur, false))?;
            let upkeep = if read_bool(&mut cur)? {
                Some(NetUpkeep {
                    minutes_left: read_u32(&mut cur)?,
                    foundations: read_u16(&mut cur)?,
                    other_parts: read_u16(&mut cur)?,
                    items: read_list(&mut cur, MAX_UPKEEP_ITEMS, "upkeep item", |cur| {
                        Ok(NetUpkeepItem { item_id: read_i32(cur)?, stored: read_u32(cur)?, cost: read_u32(cur)? })
                    })?,
                })
            } else {
                None
            };
            PacketKind::ContainerSync { kind, id, name, slots, page, pages, rows, upkeep }
        }
        29 => {
            let mut progress = NetProgress {
                learned_drawings: read_drawings(&mut cur)?,
                ..NetProgress::default()
            };
            for item_id in &mut progress.equipped {
                *item_id = read_i32(&mut cur)?;
            }
            for cell in &mut progress.safe_box {
                *cell = read_row(&mut cur, true)?;
            }
            progress.max_hp = read_u16(&mut cur)?;
            progress.lung = read_u8(&mut cur)?;
            progress.heat = read_u8(&mut cur)?;
            progress.use_item = read_i32(&mut cur)?;
            progress.use_left_ms = read_u16(&mut cur)?;
            progress.use_total_ms = read_u16(&mut cur)?;
            progress.downed_left_ms = read_u16(&mut cur)?;
            progress.roll_cooldown_ms = read_u16(&mut cur)?;
            progress.dead_left_ms = read_u16(&mut cur)?;
            progress.next_airdrop_secs = read_u16(&mut cur)?;
            progress.next_heli_secs = read_u16(&mut cur)?;
            progress.worn = read_list(&mut cur, MAX_SYNC_WORN, "worn item", |cur| {
                Ok(NetWornItem { item_id: read_i32(cur)?, left: read_u16(cur)? })
            })?;
            progress.quest_group = read_u32(&mut cur)?;
            for count in &mut progress.quest_counts {
                *count = read_u16(&mut cur)?;
            }
            progress.cabinets = read_list(&mut cur, MAX_SYNC_CABINETS, "cabinet", |cur| {
                Ok([read_finite(cur)?, read_finite(cur)?])
            })?;
            progress.death_box = read_list(&mut cur, 1, "death box", |cur| {
                Ok([read_finite(cur)?, read_finite(cur)?])
            })?
            .pop();
            PacketKind::ProgressSync(Box::new(progress))
        }
        30 => {
            let killer_kind = read_u8(&mut cur)?;
            let killer_name = read_name(&mut cur)?;
            let level = read_u8(&mut cur)?;
            let weapon_item = read_i32(&mut cur)?;
            let body_part = read_u8(&mut cur)?;
            let (page, pages) = read_page(&mut cur)?;
            PacketKind::DeathInfo(NetDeathInfo {
                killer_kind,
                killer_name,
                level,
                weapon_item,
                body_part,
                page,
                pages,
                lost: read_list(&mut cur, MAX_DEATH_ROWS, "lost row", |cur| read_row(cur, false))?,
                respawns: read_list(&mut cur, MAX_RESPAWN_POINTS, "respawn point", |cur| {
                    Ok(NetRespawnPoint {
                        structure_id: read_u32(cur)?,
                        part_id: read_i32(cur)?,
                        pos: read_pos(cur)?,
                        ready_secs: read_u16(cur)?,
                    })
                })?,
                pos: read_pos(&mut cur)?,
            })
        }
        31 => PacketKind::Notice { code: read_u8(&mut cur)?, arg: read_i32(&mut cur)? },
        32 => PacketKind::CombatEvents {
            server_tick: read_u32(&mut cur)?,
            damage: read_list(&mut cur, MAX_SYNC_DAMAGE_NUMBERS, "damage number", |cur| {
                Ok(NetDamageNumber { pos: read_pos(cur)?, amount: read_u16(cur)? })
            })?,
            explosions: read_list(&mut cur, MAX_SYNC_EXPLOSIONS, "explosion", |cur| {
                Ok(NetExplosion { pos: read_pos(cur)?, radius: read_finite(cur)?, item_id: read_i32(cur)? })
            })?,
            kills: read_list(&mut cur, MAX_SYNC_KILLS, "kill", |cur| {
                Ok(NetKill { killer: read_name(cur)?, victim: read_name(cur)?, weapon_item: read_i32(cur)? })
            })?,
        },
        33 => PacketKind::EnemySync {
            world_rev: read_u32(&mut cur)?,
            enemies: read_list(&mut cur, MAX_SYNC_ENEMIES, "sync enemy", |cur| {
                Ok(NetEnemyDto {
                    id: read_u16(cur)?,
                    table: read_u8(cur)?,
                    cfg_id: read_i32(cur)?,
                    flags: read_u8(cur)?,
                    pos: [read_f32(cur)?, read_f32(cur)?, read_f32(cur)?],
                    yaw: read_f32(cur)?,
                    hp: read_u32(cur)?,
                    max_hp: read_u32(cur)?,
                    shield: read_u32(cur)?,
                })
            })?,
        },
        34 => PacketKind::NodesDestroyed {
            page: read_u8(&mut cur)?,
            bits: read_list(&mut cur, MAX_NODE_BITMAP_BYTES, "node bitmap byte", read_u8)?,
        },
        35 => {
            let batch = read_u32(&mut cur)?;
            let (page, pages) = read_page(&mut cur)?;
            let rows = read_list(&mut cur, MAX_FIELD_ROWS, "field row", read_structure)?;
            PacketKind::FieldSync { batch, page, pages, rows }
        }
        36 => PacketKind::PeerInfo {
            rows: read_list(&mut cur, MAX_PEER_INFO, "peer info", |cur| {
                let row = NetPeerInfo {
                    player_id: read_u16(cur)?,
                    hp: read_u16(cur)?,
                    max_hp: read_u16(cur)?,
                    name: read_str(cur)?,
                };
                if row.name.len() > MAX_PEER_NAME {
                    return Err(format!("peer name of {} bytes", row.name.len()));
                }
                Ok(row)
            })?,
        },
        other => return Err(format!("unknown packet tag {other}")),
    };

    if cur.position() != cur.get_ref().len() as u64 {
        return Err("trailing bytes after packet body".to_owned());
    }
    Ok(PacketEnvelope { seq, kind })
}

fn read_handoff(cur: &mut Cursor<&[u8]>) -> Result<GsToBsHandoffDto, String> {
    Ok(GsToBsHandoffDto {
        ticket_id: read_u64(cur)?,
        bs_id: read_u32(cur)?,
        game_mode: read_u8(cur)?,
        map_id: read_u8(cur)?,
        region_id: read_u8(cur)?,
        account_name: read_str(cur)?,
        role_name: read_str(cur)?,
        sex_male: read_bool(cur)?,
        role_preset_id: read_i32(cur)?,
        talent_physique_lv: read_u8(cur)?,
        talent_mental_lv: read_u8(cur)?,
        unlocked_talent_count: read_u8(cur)?,
        blueprint_count: read_u8(cur)?,
        bs_ip: read_str(cur)?,
        bs_port: read_u16(cur)?,
    })
}

fn validate_inventory_page(page_index: u16, page_count: u16, count: usize) -> Result<(), String> {
    if page_count == 0 || page_index >= page_count {
        return Err(format!(
            "invalid inventory page {page_index} of {page_count}"
        ));
    }
    if count > MAX_INVENTORY_ITEMS_PER_PAGE {
        return Err(format!(
            "inventory item count {count} exceeds {MAX_INVENTORY_ITEMS_PER_PAGE}"
        ));
    }
    if page_index < page_count - 1 && count != MAX_INVENTORY_ITEMS_PER_PAGE {
        return Err("nonfinal inventory page must be full".to_owned());
    }
    if count == 0 && page_count != 1 {
        return Err("only a single-page inventory can be empty".to_owned());
    }
    Ok(())
}

fn write_str_exact(out: &mut Vec<u8>, s: &str) {
    assert!(
        s.len() <= MAX_STR_LEN,
        "string exceeds local datagram bound"
    );
    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(MAX_STR_LEN);
    out.extend_from_slice(&(len as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
}

fn read_bytes<'a>(cur: &mut Cursor<&'a [u8]>, n: usize) -> Result<&'a [u8], String> {
    let pos = cur.position() as usize;
    let slice = *cur.get_ref();
    let end = pos.checked_add(n).ok_or("offset overflow")?;
    if end > slice.len() {
        return Err(format!("truncated packet body (need {n} bytes at {pos})"));
    }
    cur.set_position(end as u64);
    Ok(&slice[pos..end])
}

fn read_u8(cur: &mut Cursor<&[u8]>) -> Result<u8, String> {
    Ok(read_bytes(cur, 1)?[0])
}

fn read_bool(cur: &mut Cursor<&[u8]>) -> Result<bool, String> {
    match read_u8(cur)? {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(format!("invalid boolean value {other}")),
    }
}

fn read_u16(cur: &mut Cursor<&[u8]>) -> Result<u16, String> {
    let b: [u8; 2] = read_bytes(cur, 2)?.try_into().map_err(|_| "u16 slice")?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32(cur: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let b: [u8; 4] = read_bytes(cur, 4)?.try_into().map_err(|_| "u32 slice")?;
    Ok(u32::from_le_bytes(b))
}

fn read_i32(cur: &mut Cursor<&[u8]>) -> Result<i32, String> {
    let b: [u8; 4] = read_bytes(cur, 4)?.try_into().map_err(|_| "i32 slice")?;
    Ok(i32::from_le_bytes(b))
}

fn read_u64(cur: &mut Cursor<&[u8]>) -> Result<u64, String> {
    let b: [u8; 8] = read_bytes(cur, 8)?.try_into().map_err(|_| "u64 slice")?;
    Ok(u64::from_le_bytes(b))
}

fn read_i64(cur: &mut Cursor<&[u8]>) -> Result<i64, String> {
    let b: [u8; 8] = read_bytes(cur, 8)?.try_into().map_err(|_| "i64 slice")?;
    Ok(i64::from_le_bytes(b))
}

fn read_f32(cur: &mut Cursor<&[u8]>) -> Result<f32, String> {
    let b: [u8; 4] = read_bytes(cur, 4)?.try_into().map_err(|_| "f32 slice")?;
    Ok(f32::from_le_bytes(b))
}

fn read_str(cur: &mut Cursor<&[u8]>) -> Result<String, String> {
    let len = usize::from(read_u16(cur)?);
    if len > MAX_STR_LEN {
        return Err(format!("string length {len} exceeds {MAX_STR_LEN}"));
    }
    let raw = read_bytes(cur, len)?;
    std::str::from_utf8(raw)
        .map(ToOwned::to_owned)
        .map_err(|e| format!("invalid UTF-8 string: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_hello_welcome_and_mtu_bounded_snapshot() {
        let hello = PacketEnvelope {
            seq: 7,
            kind: PacketKind::Hello {
                client_version: "3.14.0.0".to_owned(),
                account_name: "Andlua".to_owned(),
                desired_lang: 8,
            },
        };
        let encoded = encode_packet(&hello);
        assert_eq!(decode_packet(&encoded).unwrap(), hello);

        let peers: Vec<NetPlayerState> = (0..MAX_PLAYERS as u16)
            .map(|id| NetPlayerState {
                player_id: id + 1,
                pos: [id as f32 * 2.0, 0.0, -(id as f32)],
                yaw: 0.25,
                anim_state: 1,
                flags: 0,
                held_item_id: 52221,
            })
            .collect();
        let snap = PacketEnvelope {
            seq: 99,
            kind: PacketKind::WorldSnapshot {
                server_tick: 1234,
                total_online: MAX_PLAYERS as u8,
                peers,
            },
        };
        let bytes = encode_packet(&snap);
        // Capped at MAX_SNAPSHOT_PEERS so every datagram fits safely under 1200B MTU.
        assert!(
            bytes.len() < 1100,
            "packet exceeded safe MTU: {}B",
            bytes.len()
        );
        let decoded = decode_packet(&bytes).unwrap();
        match decoded.kind {
            PacketKind::WorldSnapshot {
                server_tick,
                total_online,
                peers,
            } => {
                assert_eq!(server_tick, 1234);
                assert_eq!(total_online, 100);
                assert_eq!(peers.len(), MAX_SNAPSHOT_PEERS);
                assert!(peers.iter().all(|peer| peer.held_item_id == 52221));
            }
            other => panic!("unexpected packet: {other:?}"),
        }
    }

    #[test]
    fn rejects_corrupt_headers() {
        assert!(decode_packet(b"SHORT").is_err());
        let mut bad = encode_packet(&PacketEnvelope {
            seq: 1,
            kind: PacketKind::Disconnect,
        });
        bad[0] = b'X';
        assert!(decode_packet(&bad).is_err());
    }

    #[test]
    fn craft_request_preserves_native_widths_and_no_workbench_sentinel() {
        for facility in [-1, i64::MIN, 0x1234_5678_9abc_def0, i64::MAX] {
            let request = PacketEnvelope {
                seq: 300,
                kind: PacketKind::CraftRequest {
                    request_id: u32::MAX,
                    drawing_id: 57100,
                    create_num: 999,
                    near_building_instance_id: facility,
                },
            };
            let encoded = encode_packet(&request);
            assert_eq!(encoded.len(), 31);
            assert_eq!(decode_packet(&encoded).unwrap(), request);
        }
        // The native field width is independent of any UI slider limit.
        let request = PacketEnvelope {
            seq: 301,
            kind: PacketKind::CraftRequest {
                request_id: 1,
                drawing_id: i32::MAX,
                create_num: i32::MAX,
                near_building_instance_id: -1,
            },
        };
        assert_eq!(decode_packet(&encode_packet(&request)).unwrap(), request);
    }

    #[test]
    fn inventory_pages_roundtrip_every_native_item_within_mtu() {
        let items: Vec<_> = (1..=257)
            .map(|item_id| NetInventoryItemDto {
                item_id,
                num: if item_id == 257 {
                    i32::MAX
                } else {
                    item_id - 1
                },
            })
            .collect();
        let pages: Vec<_> = items.chunks(MAX_INVENTORY_ITEMS_PER_PAGE).collect();
        let mut recovered = Vec::new();
        for (index, page) in pages.iter().enumerate() {
            let snapshot = PacketEnvelope {
                seq: index as u32,
                kind: PacketKind::InventorySnapshot {
                    revision: u32::MAX,
                    page_index: index as u16,
                    page_count: pages.len() as u16,
                    items: page.to_vec(),
                },
            };
            let encoded = encode_packet(&snapshot);
            assert!(encoded.len() < 1100);
            if index == 0 {
                assert_eq!(encoded.len(), 1045);
            }
            let decoded = decode_packet(&encoded).unwrap();
            assert_eq!(decoded, snapshot);
            if let PacketKind::InventorySnapshot { items, .. } = decoded.kind {
                recovered.extend(items);
            }
        }
        assert_eq!(recovered, items);

        let empty = PacketEnvelope {
            seq: 4,
            kind: PacketKind::InventorySnapshot {
                revision: 0,
                page_index: 0,
                page_count: 1,
                items: Vec::new(),
            },
        };
        assert_eq!(decode_packet(&encode_packet(&empty)).unwrap(), empty);
    }

    #[test]
    fn craft_queue_and_result_roundtrip_at_local_bounds() {
        let queue = PacketEnvelope {
            seq: 17,
            kind: PacketKind::CraftStateSync {
                server_tick: u32::MAX,
                queue: (0..MAX_CRAFT_QUEUE_ENTRIES)
                    .map(|index| NetCraftQueueDto {
                        drawing_id: 57100,
                        remaining_count: 999,
                        remaining_ms: u32::MAX,
                        batch_ms: index as u32,
                        facility_id: if index == 0 { -1 } else { i64::MAX },
                    })
                    .collect(),
            },
        };
        let encoded = encode_packet(&queue);
        assert_eq!(encoded.len(), 784);
        assert!(encoded.len() < 1100);
        assert_eq!(decode_packet(&encoded).unwrap(), queue);

        for accepted in [false, true] {
            let result = PacketEnvelope {
                seq: 18,
                kind: PacketKind::CraftResult {
                    request_id: u32::MAX,
                    accepted,
                    reason: "é".repeat(MAX_STR_LEN / 2),
                },
            };
            assert_eq!(decode_packet(&encode_packet(&result)).unwrap(), result);
        }

        let empty = PacketEnvelope {
            seq: 19,
            kind: PacketKind::CraftStateSync {
                server_tick: 0,
                queue: Vec::new(),
            },
        };
        assert_eq!(decode_packet(&encode_packet(&empty)).unwrap(), empty);
    }

    #[test]
    fn inventory_decoder_rejects_bad_pages_counts_and_item_fields() {
        let valid = encode_packet(&PacketEnvelope {
            seq: 3,
            kind: PacketKind::InventorySnapshot {
                revision: 1,
                page_index: 0,
                page_count: 1,
                items: vec![NetInventoryItemDto {
                    item_id: 57100,
                    num: 999,
                }],
            },
        });
        for (offset, field) in [
            (15, 1_u16), // index equals page count
            (17, 0),     // zero pages
            (17, 2),     // nonfinal page is not full
            (19, MAX_INVENTORY_ITEMS_PER_PAGE as u16 + 1),
        ] {
            let mut malformed = valid.clone();
            malformed[offset..offset + 2].copy_from_slice(&field.to_le_bytes());
            assert!(decode_packet(&malformed).is_err());
        }
        for (offset, field) in [(21, 0_i32), (21, -1), (25, -1)] {
            let mut malformed = valid.clone();
            malformed[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
            assert!(decode_packet(&malformed).is_err());
        }

        let mut empty_final_page = valid[..21].to_vec();
        empty_final_page[15..17].copy_from_slice(&1_u16.to_le_bytes());
        empty_final_page[17..19].copy_from_slice(&2_u16.to_le_bytes());
        empty_final_page[19..21].copy_from_slice(&0_u16.to_le_bytes());
        assert!(decode_packet(&empty_final_page).is_err());
    }

    #[test]
    fn craft_decoder_rejects_bad_counts_boolean_and_utf8() {
        let request = encode_packet(&PacketEnvelope {
            seq: 1,
            kind: PacketKind::CraftRequest {
                request_id: 1,
                drawing_id: 57100,
                create_num: 999,
                near_building_instance_id: -1,
            },
        });
        for (offset, field) in [(15, 0_i32), (15, -1), (19, 0), (19, -1)] {
            let mut malformed = request.clone();
            malformed[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
            assert!(decode_packet(&malformed).is_err());
        }

        let queue = encode_packet(&PacketEnvelope {
            seq: 2,
            kind: PacketKind::CraftStateSync {
                server_tick: 1,
                queue: vec![NetCraftQueueDto {
                    drawing_id: 57100,
                    remaining_count: 999,
                    remaining_ms: 1000,
                    batch_ms: 2000,
                    facility_id: -1,
                }],
            },
        });
        let mut oversized = queue.clone();
        oversized[15] = MAX_CRAFT_QUEUE_ENTRIES as u8 + 1;
        assert!(decode_packet(&oversized).is_err());
        for (offset, field) in [(16, 0_i32), (16, -1), (20, 0), (20, -1)] {
            let mut malformed = queue.clone();
            malformed[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
            assert!(decode_packet(&malformed).is_err());
        }

        let result = encode_packet(&PacketEnvelope {
            seq: 3,
            kind: PacketKind::CraftResult {
                request_id: 1,
                accepted: true,
                reason: "ok".to_owned(),
            },
        });
        let mut invalid_bool = result.clone();
        invalid_bool[15] = 2;
        assert!(decode_packet(&invalid_bool).is_err());
        let mut invalid_utf8 = result.clone();
        invalid_utf8[18] = 0xff;
        assert!(decode_packet(&invalid_utf8).is_err());
        let mut oversized_reason = result;
        oversized_reason[16..18].copy_from_slice(&(MAX_STR_LEN as u16 + 1).to_le_bytes());
        assert!(decode_packet(&oversized_reason).is_err());
    }

    #[test]
    fn new_messages_reject_every_truncation_trailing_bytes_and_stale_version() {
        let messages = [
            PacketKind::CraftRequest {
                request_id: 1,
                drawing_id: 57100,
                create_num: 999,
                near_building_instance_id: i64::MAX,
            },
            PacketKind::InventorySnapshot {
                revision: 1,
                page_index: 0,
                page_count: 1,
                items: vec![NetInventoryItemDto {
                    item_id: 57100,
                    num: 999,
                }],
            },
            PacketKind::CraftStateSync {
                server_tick: 1,
                queue: vec![NetCraftQueueDto {
                    drawing_id: 57100,
                    remaining_count: 999,
                    remaining_ms: 1000,
                    batch_ms: 2000,
                    facility_id: i64::MAX,
                }],
            },
            PacketKind::CraftResult {
                request_id: 1,
                accepted: false,
                reason: "materials missing".to_owned(),
            },
            PacketKind::ChatMessage {
                channel: 1,
                sender_id: 7,
                sender_name: "Andlua".to_owned(),
                text: "Squad rally at Harbor".to_owned(),
            },
            PacketKind::LobbySyncRequest {
                op: LOBBY_OP_SHOP_BUY,
                target_id: 5,
                param: 1,
                text: "BuyItem".to_owned(),
            },
            PacketKind::LobbySyncResponse {
                op: LOBBY_OP_SHOP_BUY,
                target_id: 5,
                accepted: true,
                gold: 2500,
                coupons: 40,
                diamond: 180,
                message: "Purchased".to_owned(),
            },
            PacketKind::WorldOp {
                op: OP_PLACE_BUILD,
                target_id: 90,
                param_a: 0,
                param_b: 0,
                arg: 505_117,
                pos: [1.0, 2.0, 3.0],
            },
            world_state_sync_at_capacity(),
            structure_sync_at_capacity(),
            battle_events(),
        ];
        for kind in messages.into_iter().chain(v11_messages()) {
            let valid = encode_packet(&PacketEnvelope { seq: 1, kind });
            for length in 0..valid.len() {
                assert!(
                    decode_packet(&valid[..length]).is_err(),
                    "accepted {length}-byte prefix"
                );
            }
            let mut trailing = valid.clone();
            trailing.push(0);
            assert!(decode_packet(&trailing).is_err());
            let mut stale = valid;
            stale[4..6].copy_from_slice(&(PROTOCOL_VERSION - 1).to_le_bytes());
            assert!(
                decode_packet(&stale)
                    .unwrap_err()
                    .contains("unsupported protocol version")
            );
        }
    }

    #[test]
    fn new_message_encoders_assert_bounds_instead_of_truncating() {
        let invalid = [
            PacketKind::InventorySnapshot {
                revision: 1,
                page_index: 0,
                page_count: 1,
                items: vec![
                    NetInventoryItemDto {
                        item_id: 57100,
                        num: 999
                    };
                    MAX_INVENTORY_ITEMS_PER_PAGE + 1
                ],
            },
            PacketKind::CraftStateSync {
                server_tick: 1,
                queue: vec![
                    NetCraftQueueDto {
                        drawing_id: 57100,
                        remaining_count: 999,
                        remaining_ms: 1000,
                        batch_ms: 2000,
                        facility_id: -1,
                    };
                    MAX_CRAFT_QUEUE_ENTRIES + 1
                ],
            },
            PacketKind::CraftResult {
                request_id: 1,
                accepted: false,
                reason: "x".repeat(MAX_STR_LEN + 1),
            },
        ];
        for kind in invalid {
            assert!(
                std::panic::catch_unwind(|| encode_packet(&PacketEnvelope { seq: 1, kind }))
                    .is_err()
            );
        }
    }

    #[test]
    fn roundtrips_world_ops_with_the_largest_cfg_ids() {
        // A part id, a skin id (BuildSkinCfg goes to 798540060) and a reserved seat index.
        for (op, target_id, param_a, arg) in [
            (OP_PLACE_BUILD, 270, 0, 505_117),
            (OP_CHANGE_BUILDING_SKIN, u32::MAX, 0, 798_540_060),
            (OP_ENTER_EXIT_VEHICLE, 8, u8::MAX, 0),
        ] {
            let packet = PacketEnvelope {
                seq: 11,
                kind: PacketKind::WorldOp {
                    op,
                    target_id,
                    param_a,
                    param_b: 2,
                    arg,
                    pos: [12.6, 18.2, -8.4],
                },
            };
            assert_eq!(decode_packet(&encode_packet(&packet)).unwrap(), packet);
        }
    }

    /// Every message of v11 at its largest.
    fn v11_messages() -> Vec<PacketKind> {
        let name = "Ї".repeat(MAX_NAME_BYTES / 2);
        let row = NetItemRow { item_id: i32::MAX, amount: i32::MAX, wear: u16::MAX };
        let pos = [1.5, -2.0, 3000.0];
        vec![
            PacketKind::ContainerOpen { kind: None, id: 0 },
            PacketKind::ContainerOpen { kind: Some(ContainerKind::Body), id: u32::MAX },
            PacketKind::ContainerMove {
                kind: ContainerKind::Drop,
                id: 7,
                put: false,
                item_id: 0,
                amount: 0,
                wear: 0,
            },
            PacketKind::ContainerMove {
                kind: ContainerKind::Structure,
                id: 8,
                put: true,
                item_id: 53202,
                amount: i32::MAX,
                wear: u16::MAX,
            },
            PacketKind::RenameStructure { id: 9, name: "Ї".repeat(MAX_STRUCTURE_NAME_CHARS) },
            PacketKind::ContainerSync {
                kind: Some(ContainerKind::Structure),
                id: u32::MAX,
                name: name.clone(),
                slots: u16::MAX,
                page: 254,
                pages: 255,
                rows: vec![row; MAX_CONTAINER_ROWS],
                upkeep: Some(NetUpkeep {
                    minutes_left: u32::MAX,
                    foundations: u16::MAX,
                    other_parts: u16::MAX,
                    items: vec![NetUpkeepItem { item_id: 50001, stored: u32::MAX, cost: u32::MAX }; MAX_UPKEEP_ITEMS],
                }),
            },
            PacketKind::ProgressSync(Box::new(NetProgress {
                learned_drawings: (1..=MAX_SYNC_DRAWINGS as u32).collect(),
                equipped: [i32::MAX; EQUIP_SLOTS],
                safe_box: [row, NetItemRow::default(), row, row],
                max_hp: u16::MAX,
                lung: u8::MAX,
                heat: u8::MAX,
                use_item: 55103,
                use_left_ms: 1,
                use_total_ms: 8000,
                downed_left_ms: 2,
                roll_cooldown_ms: 3,
                dead_left_ms: 60_000,
                next_airdrop_secs: 4,
                next_heli_secs: 5,
                worn: vec![NetWornItem { item_id: i32::MAX, left: u16::MAX }; MAX_SYNC_WORN],
                quest_group: u32::MAX,
                quest_counts: [1, 2, 3, u16::MAX],
                cabinets: vec![[-1200.0, 1300.0]; MAX_SYNC_CABINETS],
                death_box: Some([-1200.0, 1300.0]),
            })),
            PacketKind::DeathInfo(NetDeathInfo {
                killer_kind: u8::MAX,
                killer_name: name.clone(),
                level: u8::MAX,
                weapon_item: 52001,
                body_part: 9,
                page: 0,
                pages: 1,
                lost: vec![row; MAX_DEATH_ROWS],
                respawns: vec![
                    NetRespawnPoint { structure_id: u32::MAX, part_id: 505_117, pos, ready_secs: u16::MAX };
                    MAX_RESPAWN_POINTS
                ],
                pos,
            }),
            PacketKind::Notice { code: u8::MAX, arg: i32::MIN },
            PacketKind::CombatEvents {
                server_tick: u32::MAX,
                damage: vec![NetDamageNumber { pos, amount: u16::MAX }; MAX_SYNC_DAMAGE_NUMBERS],
                explosions: vec![NetExplosion { pos, radius: 5.0, item_id: 53501 }; MAX_SYNC_EXPLOSIONS],
                kills: vec![
                    NetKill { killer: name.clone(), victim: name, weapon_item: i32::MAX };
                    MAX_SYNC_KILLS
                ],
            },
            PacketKind::NodesDestroyed { page: u8::MAX, bits: vec![u8::MAX; MAX_NODE_BITMAP_BYTES] },
            field_sync_at_capacity(),
            PacketKind::PeerInfo {
                rows: vec![
                    NetPeerInfo { player_id: u16::MAX, hp: u16::MAX, max_hp: u16::MAX, name: "x".repeat(MAX_PEER_NAME) };
                    MAX_PEER_INFO
                ],
            },
            PacketKind::EnemySync {
                world_rev: u32::MAX,
                enemies: (0..MAX_SYNC_ENEMIES as u16)
                    .map(|id| NetEnemyDto {
                        id: id + 1,
                        table: 3,
                        cfg_id: 60_033,
                        flags: NetEnemyDto::FLAG_MOVING | NetEnemyDto::FLAG_SECOND_STAGE,
                        pos,
                        yaw: 0.7,
                        hp: 110_000,
                        max_hp: u32::MAX,
                        shield: 100_000,
                    })
                    .collect(),
            },
        ]
    }

    #[test]
    fn a_world_op_at_a_place_that_is_not_a_number_is_dropped() {
        for bad in [f32::NAN, f32::INFINITY] {
            let op = PacketKind::WorldOp { op: OP_MOVE_BUILDING, target_id: 1, param_a: 0, param_b: 0, arg: 0, pos: [0.0, bad, 0.0] };
            assert!(decode_packet(&encode_packet(&PacketEnvelope { seq: 1, kind: op })).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_input_that_is_not_a_number_is_dropped() {
        for (move_xz, yaw) in [([f32::NAN, 0.0], 0.0), ([0.0, f32::INFINITY], 0.0), ([0.0, 1.0], f32::NAN)] {
            let input = PacketKind::InputCmd { tick: 1, move_xz, yaw, buttons: 0, held_item_id: 0 };
            assert!(decode_packet(&encode_packet(&PacketEnvelope { seq: 1, kind: input })).is_err(), "{move_xz:?} {yaw}");
        }
    }

    #[test]
    fn a_peer_name_is_cut_at_a_character() {
        // 13 letters of 2 bytes: 24 bytes hold 12 of them.
        assert_eq!(peer_name(&"я".repeat(13)), "я".repeat(12));
        assert_eq!(peer_name(&format!("a{}", "я".repeat(13))), format!("a{}", "я".repeat(11)));
        assert_eq!(peer_name("Bob"), "Bob");
    }

    #[test]
    fn every_v11_message_round_trips_and_fits_1100_bytes() {
        for kind in v11_messages() {
            assert_eq!(kind.realm(), ServerRealm::Bs);
            let packet = PacketEnvelope { seq: 5, kind };
            let encoded = encode_packet(&packet);
            assert!(encoded.len() < 1100, "{} bytes: {:?}", encoded.len(), packet.kind);
            assert_eq!(decode_packet(&encoded).unwrap(), packet);
        }
        // The widened vitals, at the largest the decoder takes and one over it.
        let PacketKind::BattleEvents { mut status, .. } = battle_events() else { unreachable!() };
        for (vital, accepted) in [(MAX_VITAL, true), (MAX_VITAL + 1, false)] {
            (status.hunger, status.thirst) = (vital, vital);
            let mut kind = battle_events();
            if let PacketKind::BattleEvents { status: sent, .. } = &mut kind {
                *sent = status;
            }
            let decoded = decode_packet(&encode_packet(&PacketEnvelope { seq: 6, kind }));
            assert_eq!(decoded.is_ok(), accepted, "vital {vital}");
        }
        // Every drawing of the table, learned at once, comes through, and the message still fits.
        let drawings = crate::crafting::CraftCatalog::load_default().expect("installed cfg").drawings;
        let learned: Vec<u32> = drawings.keys().map(|&id| u32::try_from(id).unwrap()).collect();
        assert!(learned.iter().any(|&id| id > u32::from(u16::MAX)));
        let progress = NetProgress {
            learned_drawings: learned,
            worn: vec![NetWornItem { item_id: i32::MAX, left: u16::MAX }; MAX_SYNC_WORN],
            cabinets: vec![[-1200.0, 1300.0]; MAX_SYNC_CABINETS],
            death_box: Some([-1200.0, 1300.0]),
            ..NetProgress::default()
        };
        let packet = PacketEnvelope { seq: 7, kind: PacketKind::ProgressSync(Box::new(progress)) };
        let encoded = encode_packet(&packet);
        assert!(encoded.len() < 1100, "{} bytes", encoded.len());
        assert_eq!(decode_packet(&encoded).unwrap(), packet);
    }

    #[test]
    fn a_malformed_container_move_is_dropped() {
        let valid = encode_packet(&PacketEnvelope {
            seq: 1,
            kind: PacketKind::ContainerMove {
                kind: ContainerKind::Drop,
                id: 4,
                put: false,
                item_id: 50001,
                amount: 30,
                wear: 0,
            },
        });
        assert!(decode_packet(&valid).is_ok());
        // The body is the kind, the id, put, the item, the amount and the wear.
        let refused = |offset: usize, field: &[u8]| {
            let mut bad = valid.clone();
            bad[offset..offset + field.len()].copy_from_slice(field);
            decode_packet(&bad).is_err()
        };
        assert!(refused(11, &[0]), "a move closes nothing");
        assert!(refused(11, &[4]), "unknown kind");
        assert!(refused(16, &[2]), "not a boolean");
        assert!(refused(17, &(-1_i32).to_le_bytes()), "negative item");
        assert!(refused(21, &(-1_i32).to_le_bytes()), "negative amount");
        assert!(refused(21, &0_i32.to_le_bytes()), "nothing of an item");
        let mut put_everything = valid.clone();
        put_everything[16] = 1;
        put_everything[17..21].copy_from_slice(&0_i32.to_le_bytes());
        assert!(decode_packet(&put_everything).is_err(), "only a take can mean all");

        let rename = |name: &str| {
            let mut raw = encode_packet(&PacketEnvelope {
                seq: 2,
                kind: PacketKind::RenameStructure { id: 4, name: String::new() },
            });
            raw.truncate(raw.len() - 2);
            write_str(&mut raw, name);
            decode_packet(&raw)
        };
        assert!(rename("Twelve chars").is_ok());
        assert!(rename("Thirteen char").is_err());
        assert!(rename("a\nb").is_err());
    }

    fn structure_sync_at_capacity() -> PacketKind {
        PacketKind::StructureSync { page: u16::MAX, structures: structure_rows(MAX_SYNC_STRUCTURES) }
    }

    fn structure_rows(count: usize) -> Vec<NetStructureDto> {
        (0..count as u32)
            .map(|id| NetStructureDto {
                id: u32::MAX - id,
                owner_id: u16::MAX,
                part_id: 505_117,
                yaw_deg: 270,
                flags: if id % 2 == 0 { NetStructureDto::FLAG_OPEN } else { NetStructureDto::FLAG_MAY_USE },
                pos: [id as f32 * 4.2, 16.0, -4.2],
                hp: 200_000,
                max_hp: u32::MAX,
                store: u32::MAX,
            })
            .collect()
    }

    fn field_sync_at_capacity() -> PacketKind {
        let rows = structure_rows(MAX_FIELD_ROWS);
        PacketKind::FieldSync { batch: u32::MAX, page: u8::MAX - 1, pages: u8::MAX, rows }
    }

    fn world_state_sync_at_capacity() -> PacketKind {
        let nodes: Vec<NetNodeHpDto> = (0..MAX_SYNC_NODES as u16)
            .map(|id| NetNodeHpDto { id: id + 1, hp: 75 })
            .collect();
        let drops: Vec<NetLootDropDto> = (0..MAX_SYNC_DROPS as u16)
            .map(|id| NetLootDropDto {
                id: id + 1,
                kind: (id % 3) as u8,
                pos: [id as f32 * 3.0, 18.0, -9.0],
                unlock_secs: id * 37,
            })
            .collect();
        let vehicles: Vec<NetVehicleDto> = (0..MAX_SYNC_VEHICLES as u16)
            .map(|id| NetVehicleDto {
                id: id + 1,
                cfg_id: 87_778,
                fuel_pct: 87,
                driver_id: 0,
                pos: [id as f32 * 12.0, 18.0, 4.0],
                heading: NetVehicleDto::encode_heading(-0.45),
                velocity_half_mps: [-38, -27, 13],
                attitude: [11, -112, 5],
                hp: 200_000,
                max_hp: u32::MAX,
                ammo: 12,
                reload_ms: u16::MAX,
            })
            .collect();
        PacketKind::WorldStateSync {
            world_rev: 5,
            hp: 95,
            wood: 240,
            stone: 110,
            iron: 45,
            fiber: 30,
            ammo: 90,
            bandages: 3,
            base_power_pct: 92,
            nodes,
            drops,
            vehicles,
        }
    }

    #[test]
    fn both_sync_packets_at_capacity_stay_under_the_mtu() {
        for (kind, bytes) in [(world_state_sync_at_capacity(), 697), (structure_sync_at_capacity(), 1087), (field_sync_at_capacity(), 1091)] {
            let packet = PacketEnvelope { seq: 12, kind };
            let encoded = encode_packet(&packet);
            assert_eq!(encoded.len(), bytes);
            assert!(encoded.len() < 1100);
            assert_eq!(decode_packet(&encoded).unwrap(), packet);
        }
        // The last structure of a base is gone: the message still says so.
        let empty = PacketEnvelope {
            seq: 13,
            kind: PacketKind::StructureSync { page: 6, structures: Vec::new() },
        };
        assert_eq!(decode_packet(&encode_packet(&empty)).unwrap(), empty);
        let mut oversized = encode_packet(&empty);
        oversized[13] = MAX_SYNC_STRUCTURES as u8 + 1;
        assert!(decode_packet(&oversized).unwrap_err().contains("sync structure count"));
        // So does the last plant's.
        let none = PacketKind::FieldSync { batch: 7, page: 0, pages: 1, rows: Vec::new() };
        let none = PacketEnvelope { seq: 14, kind: none };
        assert_eq!(decode_packet(&encode_packet(&none)).unwrap(), none);
    }

    #[test]
    fn a_v10_peer_is_refused() {
        // It is answered in its own version, so that it can read the answer.
        let mut old = encode_packet(&PacketEnvelope { seq: 1, kind: PacketKind::Disconnect });
        assert!(version_reject(&old).is_none(), "this version is not rejected");
        old[4..6].copy_from_slice(&10_u16.to_le_bytes());
        assert_eq!(decode_packet(&old).unwrap_err(), "unsupported protocol version 10");

        let mut reply = version_reject(&old).expect("an old peer gets an answer");
        assert_eq!(reply[..4], PROTOCOL_MAGIC);
        assert_eq!(reply[4..6], 10_u16.to_le_bytes());
        // Tag and string are those of v10, so only the header has to change to read them here.
        reply[4..6].copy_from_slice(&PROTOCOL_VERSION.to_le_bytes());
        let PacketKind::Reject { reason } = decode_packet(&reply).unwrap().kind else {
            panic!("a Reject");
        };
        assert_eq!(reason, "protocol_version_mismatch: server v26, client v10");

        // Neither a foreign Reject (two servers would answer each other for ever) nor noise.
        let mut reject = encode_packet(&PacketEnvelope { seq: 1, kind: PacketKind::Reject { reason: String::new() } });
        reject[4..6].copy_from_slice(&10_u16.to_le_bytes());
        assert!(version_reject(&reject).is_none());
        assert!(version_reject(&old[..10]).is_none());
        old[0] = b'X';
        assert!(version_reject(&old).is_none());
    }

    #[test]
    fn roundtrips_chat_and_lobby_messages() {
        let chat = PacketEnvelope {
            seq: 13,
            kind: PacketKind::ChatMessage {
                channel: 0,
                sender_id: 3,
                sender_name: "Scout".to_owned(),
                text: "100P island live!".to_owned(),
            },
        };
        let chat_bytes = encode_packet(&chat);
        assert!(chat_bytes.len() < 256);
        assert_eq!(decode_packet(&chat_bytes).unwrap(), chat);

        let req = PacketEnvelope {
            seq: 14,
            kind: PacketKind::LobbySyncRequest {
                op: LOBBY_OP_CREATE_OR_JOIN_LEGION,
                target_id: 1,
                param: 0,
                text: "Vanguard".to_owned(),
            },
        };
        assert_eq!(decode_packet(&encode_packet(&req)).unwrap(), req);

        let resp = PacketEnvelope {
            seq: 15,
            kind: PacketKind::LobbySyncResponse {
                op: LOBBY_OP_CREATE_OR_JOIN_LEGION,
                target_id: 1,
                accepted: true,
                gold: 3000,
                coupons: 50,
                diamond: 200,
                message: "Legion synced".to_owned(),
            },
        };
        assert_eq!(decode_packet(&encode_packet(&resp)).unwrap(), resp);
    }

    #[test]
    fn roundtrips_gs_bs_directory_handoff_and_realm_filter() {
        let page_items: Vec<BsServerInfoDto> = (0..MAX_BS_PAGE_ITEMS)
            .map(|i| BsServerInfoDto {
                bs_id: 1000 + i as u32,
                region_id: 3,
                mode: 7,
                submode: 0,
                war_type: 1,
                map_id: 1,
                online_num: 42 + i as u16,
                online_max: 100,
                close_time_hours: 346,
                ping_ms: 28 + i as u16,
                has_password: false,
                name: format!("ASIA-Mixed-Ranked-{}", i + 1),
                ip: "127.0.0.1".to_owned(),
                port: 9300 + i as u16,
            })
            .collect();
        let dir_req = PacketEnvelope {
            seq: 20,
            kind: PacketKind::RequestBsDirectory {
                region_id: 3,
                mode: 7,
                war_type: 1,
                competition: false,
                page: 1,
                page_size: MAX_BS_PAGE_ITEMS as u8,
                search: "ASIA".to_owned(),
            },
        };
        let dir_resp = PacketEnvelope {
            seq: 21,
            kind: PacketKind::BsDirectoryPage {
                region_id: 3,
                mode: 7,
                war_type: 1,
                page: 1,
                page_max: 2,
                servers: page_items,
            },
        };
        let encoded_dir = encode_packet(&dir_resp);
        assert!(
            encoded_dir.len() < 1100,
            "BsDirectoryPage at capacity exceeded MTU: {}B",
            encoded_dir.len()
        );
        assert_eq!(decode_packet(&encode_packet(&dir_req)).unwrap(), dir_req);
        assert_eq!(decode_packet(&encoded_dir).unwrap(), dir_resp);
        assert!(decode_packet(&encoded_dir[..encoded_dir.len() - 1]).is_err());

        let handoff = GsToBsHandoffDto {
            ticket_id: 777,
            bs_id: 1001,
            game_mode: 6,
            map_id: 1,
            region_id: 3,
            account_name: "Andlua".to_owned(),
            role_name: "Commander_UA".to_owned(),
            sex_male: true,
            role_preset_id: 2,
            talent_physique_lv: 3,
            talent_mental_lv: 2,
            unlocked_talent_count: 4,
            blueprint_count: 2,
            bs_ip: "127.0.0.1".to_owned(),
            bs_port: 9301,
        };
        let ticket_pkt = PacketEnvelope {
            seq: 22,
            kind: PacketKind::BsHandoffTicket(handoff.clone()),
        };
        let bs_login_pkt = PacketEnvelope {
            seq: 23,
            kind: PacketKind::BsSessionLogin(handoff),
        };
        let h_req = PacketEnvelope {
            seq: 24,
            kind: PacketKind::RequestBsHandoff {
                bs_id: 1001,
                role_name: "Commander_UA".to_owned(),
                sex_male: true,
                role_preset_id: 2,
                talent_physique_lv: 3,
                talent_mental_lv: 2,
                unlocked_talent_count: 4,
                blueprint_count: 2,
            },
        };
        assert_eq!(decode_packet(&encode_packet(&ticket_pkt)).unwrap(), ticket_pkt);
        assert_eq!(
            decode_packet(&encode_packet(&bs_login_pkt)).unwrap(),
            bs_login_pkt
        );
        assert_eq!(decode_packet(&encode_packet(&h_req)).unwrap(), h_req);

        assert!(ServerRealm::Gs.accepts(dir_req.kind.realm()));
        assert!(ServerRealm::Gs.accepts(ticket_pkt.kind.realm()));
        assert!(!ServerRealm::Gs.accepts(bs_login_pkt.kind.realm()));
        assert!(ServerRealm::Bs.accepts(bs_login_pkt.kind.realm()));
        assert!(!ServerRealm::Bs.accepts(dir_req.kind.realm()));
        assert!(ServerRealm::Bs.accepts(ServerRealm::Both));
        assert!(ServerRealm::Gs.accepts(ServerRealm::Both));
    }

    #[test]
    fn roundtrips_battle_events_and_bs_opcodes_within_mtu() {
        assert_eq!(OP_BUILD_CHILD_PART, 17);
        assert_eq!(OP_CHANGE_BUILDING_SKIN, 18);
        assert_eq!(OP_MOVE_BUILDING, 19);
        assert_eq!(OP_SYNC_EFFECT, 20);
        assert_eq!(OP_SYNC_SOUND, 21);
        assert_eq!(OP_CHANGE_CAMERA_STATE, 22);
        assert_eq!(OP_SYNC_PLAYER_SEX, 23);

        let evt = PacketEnvelope { seq: 42, kind: battle_events() };
        let bytes = encode_packet(&evt);
        assert!(bytes.len() < 600, "BattleEvents packet too large: {}B", bytes.len());
        assert_eq!(decode_packet(&bytes).unwrap(), evt);
        assert!(ServerRealm::Bs.accepts(evt.kind.realm()));
        assert!(!ServerRealm::Gs.accepts(evt.kind.realm()));
        assert_eq!(structure_sync_at_capacity().realm(), ServerRealm::Bs);
    }

    fn battle_events() -> PacketKind {
        PacketKind::BattleEvents {
                server_tick: 880,
                status: NetBattleStatusSync {
                    radiation: 35,
                    battle_level: 4,
                    battle_exp: 4200,
                    hunger: 58,
                    thirst: 79,
                },
                effects: vec![NetEffectBroadcast {
                    effect_id: 35,
                    pos: [12.5, 4.0, -9.25],
                    yaw: 1.2,
                    target_player_id: 7,
                }],
                sounds: vec![NetSoundBroadcast {
                    sound_id: 486,
                    pos: [12.5, 4.0, -9.25],
                    target_player_id: 7,
                    stop: false,
                }],
                peer_sexes: (1..=8_u16)
                    .map(|id| NetPeerSexDto {
                        player_id: id,
                        sex_male: id % 2 == 1,
                    })
                    .collect(),
                structure_skins: vec![(11, 600620010), (12, 798_540_060)],
                seats: vec![NetSeatDto { vehicle_id: u16::MAX, seat: 3, player_id: 7 }],
        }
    }
}
