//! Pure `std::net::UdpSocket` authoritative server (up to 100 players) and client transport
//! running on Bevy `FixedUpdate`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;

use crate::combat_consts::CombatConsts;
use crate::config::{GameConfigs, SavedPlayerState, ServerEntry};
use crate::crafting::{
    CraftCatalog, CraftContext, CraftMode, CraftQueue, CraftRequest, ItemInventory,
};
#[cfg(test)]
use crate::crafting::ItemAmount;
use crate::gun_stats::GunStatsTable;
use crate::sim::ids::{MonsterRef, hp_from_u32, part_id};
use crate::sim::loot::{AIRDROP_INTERVAL_SECS, LootRng, node_respawn_setting};
use crate::sim::building::job_runs;
use crate::sim::step::WorldOpRequest;
use crate::sim::roll::Roll;
use crate::sim::bodies::{Body, body_settings};
use crate::sim::downed::{DEFIBRILLATOR_ID, Downed, RESCUE_SECS, SELF_REVIVE_SECS};
use crate::sim::survival::{ItemUse, Vitals};
use crate::sim::tables::GameTables;
use crate::world_physics::{
    BASE_MAP_ID, LootDropKind, NodeField, ReplicatedEnemy,
    ReplicatedLootDrop, ReplicatedResourceNode, ReplicatedStructure,
    TerrainColliderGrid, WATER_SWIM_DEPTH, generate_default_enemies,    generate_default_resource_nodes, is_installed_playable_map, map_world_spec, remove_barred_nodes,
};
#[cfg(test)]
use crate::world_physics::{BuildPieceKind, EnemyKind, ResourceNodeKind};

use crate::sim::{
    BANDAGE_ITEM_ID, CLOTH_ITEM_ID, IRON_ITEM_ID, RIFLE_AMMO_ITEM_ID, STONE_ITEM_ID,
    WOOD_ITEM_ID, initial_inventory, load_battle_level_thresholds, spawn_ring_pos,
};
#[cfg(test)]
use crate::sim::{MAX_DISCARDED_STACKS, MAX_GENERATED_DROPS, STARTER_HIDE_HELMET_ID};

use super::gs::BattleModeRules;
use super::interest::{InterestGrid, SpatialPeer};
use super::protocol::{NetItemRow, NetDeathInfo, NetKill, MAX_DEATH_ROWS, MAX_SYNC_KILLS, 
    BTN_AIM, BTN_ATTACK, BTN_CROUCH, BTN_HAS_GUN, BTN_JUMP, BTN_MELEE, BTN_PRONE, BTN_RELOAD,
    BTN_SPRINT, GsToBsHandoffDto, MAX_PLAYERS, MAX_SNAPSHOT_PEERS,
    MAX_SYNC_EFFECTS, MAX_SYNC_PEER_SEX, MAX_SYNC_SKINS, MAX_SYNC_SOUNDS, NetBattleStatusSync,
    MAX_PEER_INFO, NetEffectBroadcast, NetEnemyDto, NetLootDropDto, NetPeerInfo, NetPeerSexDto, NetPlayerState,
    NetProgress, peer_name,
    NetSoundBroadcast, BagAction, OP_BAG_ACTION,
    OP_CHANGE_CAMERA_STATE, OP_LEARN_DRAWING, OP_MOVE_BUILDING, OP_PLACE_BUILD, OP_SYNC_EFFECT,
    OP_SYNC_PLAYER_SEX, OP_SYNC_SOUND, PLAYER_ANIM_AIM_IDLE,
    PLAYER_ANIM_CROUCH_IDLE, PLAYER_ANIM_CROUCH_MOVE, PLAYER_ANIM_DEAD, PLAYER_ANIM_DOWNED, PLAYER_ANIM_IDLE, PLAYER_ANIM_SLEEPING, USE_RESCUE,
    ContainerKind,
    PLAYER_ANIM_JUMP, PLAYER_ANIM_MELEE_ATTACK, PLAYER_ANIM_PRONE_IDLE, PLAYER_ANIM_PRONE_MOVE,
    PLAYER_ANIM_RELOAD, PLAYER_ANIM_RUN, PLAYER_ANIM_SHOOT, PLAYER_ANIM_SWIM_IDLE,
    PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM, PLAYER_ANIM_WALK, PacketEnvelope,
    PacketKind, ServerRealm, TICK_HZ, decode_packet, encode_packet, node_ids, node_pages,
    version_reject,
};

/// Server-owned authoritative state for one connected player or virtual stress-test peer.
#[derive(Debug, Clone)]
pub struct ServerPlayer {
    pub player_id: u16,
    pub account_name: String,
    pub pos: Vec3,
    pub wish_xz: Vec2,
    pub yaw: f32,
    pub velocity: Vec3,
    pub grounded: bool,
    pub jump_pressed: bool,
    /// While airborne: where the last step left the player, and the greatest
    /// height since the ground.
    pub(crate) fall: Option<(Vec3, f32)>,
    pub attacking: bool,
    pub ascend_held: bool,
    pub descend: bool,
    pub sprint: bool,
    pub crouch: bool,
    pub prone: bool,
    pub aiming: bool,
    pub reloading: bool,
    pub reload_timer: f32,
    pub has_gun: bool,
    pub held_item_id: u16,
    pub melee: bool,
    pub anim_state: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub role_name: String,
    pub sex_male: bool,
    pub role_preset_id: i32,
    pub talent_physique_lv: u8,
    pub talent_mental_lv: u8,
    pub unlocked_talent_count: u8,
    pub blueprint_count: u8,
    pub ticket_id: u64,
    pub inventory: ItemInventory,
    pub craft_queue: CraftQueue,
    pub craft_context: CraftContext,
    /// What the later steps keep for a player between sessions.
    pub kept: SavedPlayerState,
    pub craft_requests: HashMap<u32, (CraftRequest, i64, bool, String)>,
    newest_craft_request: Option<u32>,
    pub radiation: u16,
    pub hunger: f32,
    pub thirst: f32,
    /// Air, warmth and the clocks of the needs.
    pub(crate) vitals: Vitals,
    /// The item in use, from the request to its end.
    pub(crate) using: Option<ItemUse>,
    pub(crate) roll: Roll,
    /// Set while the player lies waiting for help.
    pub(crate) downed: Option<Downed>,
    pub battle_level: u8,
    pub battle_exp: u32,
    pub camera_state: u8,
    pub is_bot: bool,
    pub last_heard_tick: u32,
    last_input_seq: Option<u32>,
    /// Each close weapon swung, with the tick of its latest blow; the latest of all is last.
    pub(crate) swings: Vec<(i32, u32)>,
    pub gun_magazines: HashMap<i32, u16>,
    /// Gun and tick of the latest shot, for the fire interval.
    pub(crate) last_fire: Option<(i32, u32)>,
    /// The shots still awaiting their hits, oldest first.
    pub shots: VecDeque<ServerShot>,
}

/// What stays of a player who is not connected.
#[derive(Debug, Clone)]
pub(crate) struct SavedPlayer {
    pub inventory: ItemInventory,
    pub craft_queue: CraftQueue,
    pub learned_drawings: BTreeSet<i32>,
    pub kept: SavedPlayerState,
}

/// One server-registered firearm discharge used to validate delayed hit packets.
#[derive(Debug, Clone, Copy)]
pub struct ServerShot {
    pub gun_id: i32,
    /// The bullet or throw row that decides the hit.
    pub ammo_id: i32,
    pub tick: u32,
    /// Where the shooter's hand was.
    pub origin: Vec3,
    /// The hits it may still report.
    pub hits: u16,
    /// Explosive: it ends in one detonation, not in direct hits.
    pub blast: bool,
    /// It has already gathered from a node.
    pub gathered: bool,
}

impl ServerPlayer {
    /// What is to be kept of this player, with the needs of now.
    pub(crate) fn kept_now(&self) -> SavedPlayerState {
        let mut kept = self.kept.clone();
        kept.needs = Some([self.hunger, self.thirst].map(|need| need.round() as u16));
        kept
    }

    /// Takes up what was kept of the player.
    pub(crate) fn restore_kept(&mut self, mut kept: SavedPlayerState) {
        // The live values are on the player; `kept` holds them only while stored.
        if let Some([hunger, thirst]) = kept.needs.take() {
            (self.hunger, self.thirst) = (f32::from(hunger), f32::from(thirst));
        }
        self.kept = kept;
    }

    pub(crate) fn movement_animation(&self, depth: f32, running: bool) -> u8 {
        let moving = self.velocity.xz().length_squared() > 0.04;
        if self.hp == 0 {
            PLAYER_ANIM_DEAD
        } else if self.downed.is_some() {
            PLAYER_ANIM_DOWNED
        } else if depth > WATER_SWIM_DEPTH + 0.55 {
            PLAYER_ANIM_UNDERWATER_SWIM
        } else if depth > WATER_SWIM_DEPTH {
            if moving { PLAYER_ANIM_SWIM_MOVE } else { PLAYER_ANIM_SWIM_IDLE }
        } else if self.attacking {
            if self.melee { PLAYER_ANIM_MELEE_ATTACK } else { PLAYER_ANIM_SHOOT }
        } else if self.reloading {
            PLAYER_ANIM_RELOAD
        } else if !self.grounded {
            PLAYER_ANIM_JUMP
        } else if self.prone {
            if moving { PLAYER_ANIM_PRONE_MOVE } else { PLAYER_ANIM_PRONE_IDLE }
        } else if self.crouch {
            if moving { PLAYER_ANIM_CROUCH_MOVE } else { PLAYER_ANIM_CROUCH_IDLE }
        } else if self.aiming && !moving {
            PLAYER_ANIM_AIM_IDLE
        } else if moving && running {
            PLAYER_ANIM_RUN
        } else if moving {
            PLAYER_ANIM_WALK
        } else {
            PLAYER_ANIM_IDLE
        }
    }

    pub fn packed_flags(&self, base_flags: u8, in_vehicle: bool) -> u8 {
        let mut flags = base_flags;
        if self.crouch {
            flags |= NetPlayerState::FLAG_CROUCH;
        }
        if self.prone {
            flags |= NetPlayerState::FLAG_PRONE;
        }
        if self.aiming {
            flags |= NetPlayerState::FLAG_AIMING;
        }
        if self.reloading {
            flags |= NetPlayerState::FLAG_RELOADING;
        }
        if self.has_gun {
            flags |= NetPlayerState::FLAG_HAS_GUN;
        }
        if in_vehicle {
            flags |= NetPlayerState::FLAG_IN_VEHICLE;
        }
        flags
    }
}

/// Authoritative server simulation enforcing [`MAX_PLAYERS`] and per-observer [`InterestGrid`]
/// replication over real terrain geometry and dynamic structures.
pub struct ServerWorld {
    pub server_name: String,
    pub tick: u32,
    next_player_id: u16,
    pub(crate) players: HashMap<u16, ServerPlayer>,
    pub craft_catalog: CraftCatalog,
    pub storage_server_id: u32,
    /// Where the base saves are.
    pub(crate) data_dir: std::path::PathBuf,
    /// The base file of this session could not be restored, so it is not written over.
    pub(crate) base_restore_failed: bool,
    battle_craft_mode: CraftMode,
    battle_mode: i32,
    pub battle_rules: BattleModeRules,
    pub active_handoffs: HashMap<u16, GsToBsHandoffDto>,
    pub rejected_realm_packets: u32,
    pub(crate) saved_players: HashMap<String, SavedPlayer>,
    /// What each player was last told of their lasting state.
    sent_progress: HashMap<u16, NetProgress>,
    /// The pages of destroyed nodes as last sent.
    sent_destroyed_nodes: BTreeMap<u8, Vec<u8>>,
    /// The `FieldSync` rows each player was last sent, and the number of that batch.
    sent_field: HashMap<u16, Vec<super::protocol::NetStructureDto>>,
    sent_peer_info: HashMap<u16, Vec<NetPeerInfo>>,
    field_batch: u32,
    sent_structures: super::structure_pages::StructureSender,
    pub(crate) detached_building_owners: HashMap<u32, String>,
    /// The seconds until a bag or bed that was used takes its owner back again.
    pub(crate) rebirth_cooldowns: HashMap<u32, f32>,
    /// How many saved plants of each account stand on other maps; they count toward its limit.
    pub(crate) plants_elsewhere: HashMap<String, usize>,
    /// The account whose personal base this session is, once it has entered it.
    pub(crate) base_owner: Option<String>,
    /// What players planted on the loaded map.
    pub(crate) plants: Vec<crate::sim::planting::ServerPlant>,
    pub(crate) addr_to_id: HashMap<SocketAddr, u16>,
    grid: InterestGrid,
    pub terrain: TerrainColliderGrid,
    pub structures: Vec<ReplicatedStructure>,
    pub nodes: NodeField,
    pub enemies: Vec<ReplicatedEnemy>,
    pub loot_drops: Vec<ReplicatedLootDrop>,
    /// The rolls of the drop tables.
    pub(crate) loot_rng: LootRng,
    /// Seconds until a plane drops the next airdrop crate.
    pub(crate) airdrop_in: f32,
    /// Notices to send with the next snapshots, as (player, code, argument).
    pub(crate) pending_notices: Vec<(u16, u8, i32)>,
    /// What victims are told, and the lines of the kill feed, for the next snapshots.
    pub(crate) pending_deaths: Vec<(u16, NetDeathInfo)>,
    pub(crate) pending_kills: Vec<NetKill>,
    /// The sleeping bodies of those who left, by the id each had; the setting that leaves
    /// them and how long one lies before it can be looted.
    pub(crate) bodies: BTreeMap<u16, Body>,
    pub(crate) offline_bodies: bool,
    pub(crate) body_loot_secs: f32,
    /// Players who woke in their bodies and keep the health they had.
    woken: HashSet<u16>,
    /// The shortest and longest time before a broken box stands again.
    pub(crate) node_respawn_secs: [f32; 2],
    pub vehicles: Vec<crate::world_physics::ReplicatedVehicle>,
    /// The vehicles that a player set out, by id, with the account they are saved for.
    pub(crate) set_out_vehicles: HashMap<u16, String>,
    pub(crate) turret_cooldowns: HashMap<u32, f32>,
    pub(crate) vehicle_fire_ticks: HashMap<(u16, u8), u32>,
    pub generator_fuels: HashMap<u32, f32>,
    pub generator_active: HashMap<u32, bool>,
    pub base_power_pct: u8,
    pub structure_skins: HashMap<u32, i32>,
    pub pending_effects: Vec<NetEffectBroadcast>,
    pub pending_sounds: Vec<NetSoundBroadcast>,
    pub battle_level_thresholds: Vec<(u8, u32)>,
    pub(crate) next_build_id: u32,
    pub next_drop_id: u16,
    pub world_rev: u32,
    last_broadcast_rev: u32,
    pub chat_log: Vec<(u8, u16, String, String)>,
    pub monster_specs: crate::monster_controller::MonsterSpecTable,
    pub(crate) tables: Arc<GameTables>,
    pub(crate) hand_tools: crate::weapons::HandAttackController,
    pub(crate) gun_stats: GunStatsTable,
    pub(crate) vehicle_combat: crate::vehicle_combat::VehicleCombatTable,
    pub(crate) combat_consts: CombatConsts,
}

impl ServerWorld {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(server_name: impl Into<String>) -> Self {
        Self::new_for_map(server_name, 1)
    }

    pub fn new_for_map(server_name: impl Into<String>, map_id: i32) -> Self {
        let craft_catalog = CraftCatalog::load_default().expect(
            "native ItemCfg and DrawingCfg must be installed before starting the game server",
        );
        let terrain = TerrainColliderGrid::load_for_map(map_id);
        let nodes = NodeField::from(generate_default_resource_nodes(&terrain));
        let enemies = generate_default_enemies(&terrain);
        let loot_drops = Vec::new();
        let vehicles = crate::world_physics::generate_default_vehicles(&terrain);
        let battle_level_thresholds = load_battle_level_thresholds();
        let tables = GameTables::shared();
        let cfg_dir = crate::config::resolve_assets_root().join("config");
        let gun_stats = match GunStatsTable::load_from_config_dir(&cfg_dir) {
            Ok(table) => {
                eprintln!("[BS] loaded {} cfg gun stats", table.len());
                table
            }
            Err(err) => {
                eprintln!("[BS] failed to load cfg gun stats: {err}");
                GunStatsTable::default()
            }
        };
        let combat_consts = match CombatConsts::load_from_config_dir(&cfg_dir) {
            Ok(consts) => {
                eprintln!("[BS] loaded cfg.ConstsBs HpPlayer={}", consts.hp_player);
                consts
            }
            Err(err) => {
                eprintln!("[BS] failed to load cfg.ConstsBs: {err}");
                CombatConsts::default()
            }
        };
        let vehicle_combat = match crate::vehicle_combat::VehicleCombatTable::from_config_dir(&cfg_dir) {
            Ok(table) => table,
            Err(err) => {
                eprintln!("[BS] failed to load vehicle/boss combat cfg: {err}");
                crate::vehicle_combat::VehicleCombatTable::default()
            }
        };
        Self {
            server_name: server_name.into(),
            tick: 0,
            next_player_id: 1,
            players: HashMap::with_capacity(MAX_PLAYERS),
            craft_catalog,
            hand_tools: crate::weapons::HandAttackController::from_close_weapons(&tables.close_weapons),
            monster_specs: crate::monster_controller::MonsterSpecTable::from_tables(&tables),
            tables,
            gun_stats,
            vehicle_combat,
            combat_consts,
            storage_server_id: 0,
            data_dir: crate::config::PlayerProfileSave::resolve_data_dir(),
            base_restore_failed: false,
            battle_craft_mode: CraftMode::Island,
            battle_mode: 0,
            battle_rules: BattleModeRules::default(),
            active_handoffs: HashMap::new(),
            rejected_realm_packets: 0,
            saved_players: HashMap::new(),
            sent_progress: HashMap::new(),
            sent_destroyed_nodes: BTreeMap::new(),
            sent_field: HashMap::new(),
            sent_peer_info: HashMap::new(),
            field_batch: 0,
            sent_structures: Default::default(),
            detached_building_owners: HashMap::new(),
            rebirth_cooldowns: HashMap::new(),
            plants_elsewhere: HashMap::new(),
            base_owner: None,
            plants: Vec::new(),
            addr_to_id: HashMap::with_capacity(MAX_PLAYERS),
            grid: InterestGrid::default(),
            terrain,
            structures: Vec::new(),
            nodes,
            enemies,
            loot_drops,
            loot_rng: LootRng::from_clock(),
            airdrop_in: AIRDROP_INTERVAL_SECS,
            pending_notices: Vec::new(),
            pending_deaths: Vec::new(),
            pending_kills: Vec::new(),
            bodies: BTreeMap::new(),
            offline_bodies: body_settings().0,
            body_loot_secs: body_settings().1,
            woken: HashSet::new(),
            node_respawn_secs: node_respawn_setting(),
            vehicles,
            turret_cooldowns: HashMap::new(),
            vehicle_fire_ticks: HashMap::new(),
            set_out_vehicles: HashMap::new(),
            generator_fuels: HashMap::new(),
            generator_active: HashMap::new(),
            base_power_pct: 0,
            structure_skins: HashMap::new(),
            pending_effects: Vec::new(),
            pending_sounds: Vec::new(),
            battle_level_thresholds,
            next_build_id: 1,
            next_drop_id: 100,
            world_rev: 1,
            last_broadcast_rev: 0,
            chat_log: Vec::new(),
        }
    }

    pub fn record_chat_message(
        &mut self,
        src: &SocketAddr,
        channel: u8,
        raw_text: &str,
    ) -> Vec<(SocketAddr, PacketKind)> {
        let (sender_id, sender_name) = self
            .addr_to_id
            .get(src)
            .and_then(|id| self.players.get(id))
            .map(|p| (p.player_id, p.account_name.clone()))
            .unwrap_or((0, "Survivor".to_owned()));
        let text = clamp_utf8(raw_text.trim(), 192);
        if text.is_empty() {
            return Vec::new();
        }
        self.chat_log
            .push((channel, sender_id, sender_name.clone(), text.clone()));
        if self.chat_log.len() > 64 {
            let drain = self.chat_log.len() - 64;
            self.chat_log.drain(..drain);
        }
        self.addr_to_id
            .keys()
            .copied()
            .map(|addr| {
                (
                    addr,
                    PacketKind::ChatMessage {
                        channel,
                        sender_id,
                        sender_name: sender_name.clone(),
                        text: text.clone(),
                    },
                )
            })
            .collect()
    }

    pub fn gm_grant_local_item(&mut self, item_id: i32, num: i32) {
        for p in self.players.values_mut() {
            if !p.is_bot {
                // An account item is refused here as in every other grant.
                let _ = p.inventory.add(&self.craft_catalog, item_id, num);
            }
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn place_swim_capture_player(&mut self, pid: u16) -> Option<Vec3> {
        // Next to the moored boat, so that it is in the picture. A map with no boat (map 1) has
        // nothing to stay near: rings from the spawn hub then reach out to the map's edge.
        let boat = self.vehicles.iter().find(|vehicle| vehicle.kind.is_watercraft()).map(|vehicle| vehicle.pos.xz());
        let (anchor, radii): (Vec2, Vec<f32>) = match boat {
            Some(boat) => (boat, vec![6.0, 12.0, 24.0, 48.0]),
            None => {
                info!(map = self.terrain.map_id, "No boat on this map; the swim capture looks for deep water from the spawn hub");
                let rings = (map_world_spec(self.terrain.map_id).map_half_extent / 25.0) as u16;
                (self.terrain.spawn_xz, (1..=rings).map(|ring| f32::from(ring) * 25.0).collect())
            }
        };
        let point = radii.into_iter().flat_map(|radius| {
            (0..16).map(move |step| anchor + Vec2::from_angle(step as f32 * std::f32::consts::TAU / 16.0) * radius)
        }).find(|point| self.terrain.water_surface_y(*point) - self.terrain.seafloor_y(point.x, point.y) > 2.5)?;
        let position = Vec3::new(point.x, self.terrain.water_surface_y(point) - crate::world_physics::SWIM_FLOAT_DEPTH, point.y);
        let player = self.players.get_mut(&pid)?;
        player.pos = position;
        player.hp = player.max_hp;
        player.velocity = Vec3::ZERO;
        player.grounded = false;
        for seat in self.vehicles.iter_mut().filter(|vehicle| vehicle.driver_id == pid) { seat.driver_id = 0; }
        Some(position)
    }

    pub fn gm_heal_local_players(&mut self) {
        for p in self.players.values_mut() {
            if !p.is_bot && !p.is_dead() {
                p.hp = p.max_hp;
            }
        }
        for v in &mut self.vehicles {
            v.hp = v.max_hp;
            v.fuel = v.max_fuel;
        }
    }

    pub fn gm_self_ko_local_players(&mut self) {
        for p in self.players.values_mut() {
            if !p.is_bot && !p.is_dead() {
                p.hp = 1;
            }
        }
    }

    pub fn gm_spawn_vehicle(&mut self, cfg_id: i32) {
        let fallback = Vec3::new(
            self.terrain.spawn_xz.x,
            self.terrain.ground_y(self.terrain.spawn_xz.x, self.terrain.spawn_xz.y),
            self.terrain.spawn_xz.y,
        );
        let base = self
            .players
            .values()
            .find(|p| !p.is_bot)
            .map(|p| (p.pos, p.yaw))
            .unwrap_or((fallback, 0.0));
        let fwd = Vec3::new(base.1.sin(), 0.0, base.1.cos());
        let pos_xz = base.0 + fwd * 8.0;
        let sea_y = self.terrain.sea_level_y;
        let next_id = self
            .vehicles
            .iter()
            .map(|v| v.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let pos = Vec3::new(pos_xz.x, sea_y - 0.12, pos_xz.z);
        let Some(mut vehicle) = crate::world_physics::ReplicatedVehicle::spawn(&self.tables, next_id, cfg_id, pos, base.1)
        else {
            return;
        };
        if !vehicle.kind.is_watercraft() {
            vehicle.pos.y = self.terrain.ground_y(pos.x, pos.z).max(sea_y + 0.35);
        }
        self.vehicles.push(vehicle);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// Puts one monster of any row of the monster tables ahead of the player.
    pub(crate) fn gm_spawn_monster(&mut self, monster: MonsterRef) {
        let fallback = Vec3::new(
            self.terrain.spawn_xz.x,
            self.terrain.ground_y(self.terrain.spawn_xz.x, self.terrain.spawn_xz.y),
            self.terrain.spawn_xz.y,
        );
        let base = self
            .players
            .values()
            .find(|p| !p.is_bot)
            .map(|p| (p.pos, p.yaw))
            .unwrap_or((fallback, 0.0));
        let fwd = Vec3::new(base.1.sin(), 0.0, base.1.cos());
        let pos_xz = base.0 + fwd * 14.0;
        let ground_y = self
            .terrain
            .ground_y(pos_xz.x, pos_xz.z)
            .max(self.terrain.sea_level_y + 0.35);
        let next_id = self
            .enemies
            .iter()
            .map(|e| e.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let spawn_pos = Vec3::new(pos_xz.x, ground_y, pos_xz.z);
        let yaw = base.1 + std::f32::consts::PI;
        let Some(mut enemy) = ReplicatedEnemy::spawn(&self.tables, next_id, monster, spawn_pos, yaw) else {
            return;
        };
        if enemy.kind.is_airborne() {
            enemy.pos.y += 18.0;
            enemy.home_pos = enemy.pos;
        }
        enemy.attack_cooldown = 0.5;
        self.enemies.push(enemy);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub fn active_count(&self) -> usize {
        self.players.len()
    }

    #[allow(dead_code)]
    pub fn bot_count(&self) -> usize {
        self.players.values().filter(|p| p.is_bot).count()
    }

    /// Registers a network client (or refreshes an already-connected address), enforcing
    /// [`MAX_PLAYERS`] capacity (evicting virtual bots only if real humans join, or rejecting when
    /// 100 real humans fill all slots).
    pub fn accept_or_reject_client(
        &mut self,
        addr: SocketAddr,
        account_name: String,
    ) -> Result<u16, &'static str> {
        if let Some(&existing_id) = self.addr_to_id.get(&addr) {
            if let Some(p) = self.players.get_mut(&existing_id) {
                if p.account_name != account_name {
                    return Err("account_changed_reconnect");
                }
                p.last_heard_tick = self.tick;
            }
            return Ok(existing_id);
        }

        // A client that crashed, or whose Disconnect was lost, leaves its player behind. It is
        // put away as a leaving player is, so that this join gets its state. A player that still
        // speaks is left alone.
        let silent = self
            .addr_to_id
            .iter()
            .filter_map(|(&old, id)| Some((old, self.players.get(id)?)))
            .filter(|(_, p)| p.account_name == account_name && self.tick.wrapping_sub(p.last_heard_tick) >= SILENT_PLAYER_TICKS)
            .max_by_key(|(_, p)| p.last_heard_tick)
            .map(|(old, _)| old);
        if let Some(old) = silent {
            self.remove_addr(&old);
        }

        if self.players.len() >= MAX_PLAYERS {
            // Free a virtual stress-test slot if one exists before rejecting a human connection.
            if let Some(&bot_id) = self
                .players
                .iter()
                .find(|(_, p)| p.is_bot)
                .map(|(id, _)| id)
            {
                self.players.remove(&bot_id);
            } else {
                return Err("server_full_100");
            }
        }

        // One whose body still lies wakes in it, under the id it has: the others see him get up.
        let (player_id, body) = match self.wake_body(&account_name) {
            Some((id, body)) => (id, Some(body)),
            None => (self.allocate_player_id().ok_or("server_full_100")?, None),
        };
        let spawn = body.as_ref().map_or_else(|| spawn_ring_pos(&self.terrain, player_id), |body| body.pos);
        let saved = self.saved_players.remove(&account_name).unwrap_or_else(|| SavedPlayer {
            inventory: initial_inventory(&self.craft_catalog),
            craft_queue: CraftQueue::default(),
            learned_drawings: BTreeSet::new(),
            kept: SavedPlayerState::default(),
        });
        for structure in &mut self.structures {
            if self.detached_building_owners.get(&structure.id) == Some(&account_name) {
                structure.owner_id = player_id;
                self.detached_building_owners.remove(&structure.id);
            }
        }
        let needs = self.combat_consts.needs;
        self.players.insert(
            player_id,
            ServerPlayer {
                player_id,
                account_name: account_name.clone(),
                pos: spawn,
                wish_xz: Vec2::ZERO,
                yaw: 0.0,
                velocity: Vec3::ZERO,
                grounded: true,
                jump_pressed: false,
                fall: None,
                attacking: false,
                ascend_held: false,
                descend: false,
                sprint: false,
                crouch: false,
                prone: false,
                aiming: false,
                reloading: false,
                reload_timer: 0.0,
                has_gun: false,
                held_item_id: 0,
                melee: false,
                anim_state: PLAYER_ANIM_IDLE,
                hp: 100,
                max_hp: 100,
                role_name: account_name.clone(),
                sex_male: true,
                role_preset_id: 1,
                talent_physique_lv: 1,
                talent_mental_lv: 1,
                unlocked_talent_count: 0,
                blueprint_count: 0,
                ticket_id: 0,
                inventory: saved.inventory,
                craft_queue: saved.craft_queue,
                craft_context: CraftContext {
                    mode: self.battle_craft_mode,
                    battle_mode: self.battle_mode,
                    queue_limit: 5,
                    learned_drawings: saved.learned_drawings,
                    ..Default::default()
                },
                kept: SavedPlayerState::default(),
                craft_requests: HashMap::new(),
                newest_craft_request: None,
                radiation: 0,
                hunger: needs.hunger_start,
                thirst: needs.thirst_start,
                vitals: Vitals::default(),
                using: None,
                roll: Roll::default(),
                downed: None,
                battle_level: 1,
                battle_exp: 0,
                camera_state: 0,
                is_bot: false,
                last_heard_tick: self.tick,
                last_input_seq: None,
                swings: Vec::new(),
                gun_magazines: HashMap::new(),
                last_fire: None,
                shots: VecDeque::new(),
            },
        );
        if let Some(body) = body
            && let Some(player) = self.players.get_mut(&player_id)
        {
            (player.hp, player.max_hp, player.yaw) = (body.hp, body.max_hp, body.yaw);
            (player.role_name, player.sex_male) = (body.role_name, body.sex_male);
            self.woken.insert(player_id);
        }
        if let Some(player) = self.players.get_mut(&player_id) {
            player.restore_kept(saved.kept);
        }
        self.addr_to_id.insert(addr, player_id);
        self.settle_death(player_id);
        Ok(player_id)
    }

    pub fn configure_battle(&mut self, mode: CraftMode, battle_mode: i32) {
        self.battle_craft_mode = mode;
        self.battle_mode = battle_mode;
        for player in self.players.values_mut() {
            player.craft_context.mode = mode;
            player.craft_context.battle_mode = battle_mode;
        }
    }

    /// Applies full BattleModeRules synced from GS / WarChoice onto the authoritative BattleServer.
    pub fn configure_battle_rules(&mut self, rules: BattleModeRules) {
        self.battle_rules = rules;
        self.configure_battle(
            rules.craft_mode,
            if rules.is_base_mode { 9 } else { rules.mode_id },
        );
    }

    /// Switches `ServerWorld` to `map_id` (if different from the loaded map) and applies `rules`.
    pub fn configure_battle_session(&mut self, map_id: i32, rules: BattleModeRules) {
        let target_map = map_world_spec(map_id).map_id;
        let mut effective_rules = rules;
        // [designed] The base: no PvP (the original is unknown) and no raiding (the original keeps
        // strangers out; we have no permits). Both are about players. Gathering stays as the mode
        // has it.
        if target_map == BASE_MAP_ID {
            effective_rules.pvp_enabled = false;
            effective_rules.raid_enabled = false;
            effective_rules.is_base_mode = true;
            effective_rules.craft_mode = CraftMode::Island;
        }
        self.configure_battle_rules(effective_rules);
        if self.terrain.map_id != target_map {
            self.terrain = TerrainColliderGrid::load_for_map(target_map);
            self.nodes = generate_default_resource_nodes(&self.terrain).into();
            self.enemies = generate_default_enemies(&self.terrain);
            self.loot_drops = Vec::new();
            self.airdrop_in = AIRDROP_INTERVAL_SECS;
            self.vehicles = crate::world_physics::generate_default_vehicles(&self.terrain);
            self.set_out_vehicles.clear();
            self.structures.clear();
            self.detached_building_owners.clear();
            self.base_owner = None;
            self.plants_elsewhere.clear();
            self.plants.clear();
            // Bodies belong to the map they lie on.
            self.bodies.clear();
            self.turret_cooldowns.clear();
            self.generator_fuels.clear();
            self.generator_active.clear();
            self.structure_skins.clear();
            self.base_power_pct = 0;
            for p in self.players.values_mut() {
                p.pos = spawn_ring_pos(&self.terrain, p.player_id);
                p.velocity = Vec3::ZERO;
                p.grounded = true;
            }
            for pid in self.players.keys().copied().collect::<Vec<_>>() {
                self.settle_death(pid);
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        let mut nodes = std::mem::take(&mut self.nodes).into_vec();
        remove_barred_nodes(&mut nodes, rules.mode_id);
        self.nodes = nodes.into();
    }

    /// Applies Lobby -> Battle handoff character, talent, and equipment state for `addr`.
    pub fn apply_bs_handoff(&mut self, addr: SocketAddr, dto: GsToBsHandoffDto) {
        let dto_map = i32::from(dto.map_id);
        if is_installed_playable_map(dto_map)
            && self.terrain.map_id != dto_map
            && self.players.values().filter(|p| !p.is_bot).count() <= 1
        {
            let rules = BattleModeRules::from_mode(i32::from(dto.game_mode), None);
            self.configure_battle_session(dto_map, rules);
        }
        let player_id = if let Some(&id) = self.addr_to_id.get(&addr) {
            id
        } else {
            let Ok(id) = self.accept_or_reject_client(addr, dto.account_name.clone()) else {
                return;
            };
            id
        };
        if let Some(p) = self.players.get_mut(&player_id) {
            p.role_name = dto.role_name.clone();
            p.sex_male = dto.sex_male;
            p.role_preset_id = dto.role_preset_id;
            p.talent_physique_lv = dto.talent_physique_lv;
            p.talent_mental_lv = dto.talent_mental_lv;
            p.unlocked_talent_count = dto.unlocked_talent_count;
            p.blueprint_count = dto.blueprint_count;
            p.ticket_id = dto.ticket_id;
            let scaled_max_hp = max_hp_for_physique(dto.talent_physique_lv);
            p.max_hp = scaled_max_hp;
            p.hp = match () {
                () if p.is_dead() => 0,
                () if self.woken.contains(&player_id) => p.hp.min(scaled_max_hp),
                () => scaled_max_hp,
            };
        }
        self.active_handoffs.insert(player_id, dto);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    fn allocate_player_id(&mut self) -> Option<u16> {
        for _ in 0..=u16::MAX {
            let cand = self.next_player_id.max(1);
            self.next_player_id = self.next_player_id.wrapping_add(1).max(1);
            if !self.players.contains_key(&cand) && !self.bodies.contains_key(&cand) {
                return Some(cand);
            }
        }
        None
    }

    /// The clients that have said nothing for [`CLIENT_TIMEOUT_TICKS`].
    fn silent_clients(&self) -> Vec<SocketAddr> {
        self.addr_to_id
            .iter()
            .filter(|(_, id)| {
                self.players.get(id).is_some_and(|player| {
                    !player.is_bot && self.tick.wrapping_sub(player.last_heard_tick) >= CLIENT_TIMEOUT_TICKS
                })
            })
            .map(|(&addr, _)| addr)
            .collect()
    }

    pub fn remove_addr(&mut self, addr: &SocketAddr) {
        // One who was down has died of it and leaves no body.
        let died = self.addr_to_id.get(addr).copied().is_some_and(|id| self.abandon(id));
        if let Some(id) = self.addr_to_id.remove(addr)
            && let Some(player) = self.players.remove(&id)
        {
            self.woken.remove(&id);
            for vehicle in &mut self.vehicles {
                if vehicle.driver_id == id {
                    vehicle.driver_id = 0;
                }
            }
            if self.offline_bodies && !player.is_bot && !died && player.hp > 0 {
                self.leave_body(&player);
            }
            for structure in self
                .structures
                .iter_mut()
                .filter(|structure| structure.owner_id == id)
            {
                self.detached_building_owners
                    .insert(structure.id, player.account_name.clone());
                structure.owner_id = 0;
            }
            let kept = player.kept_now();
            self.saved_players.insert(
                player.account_name,
                SavedPlayer {
                    inventory: player.inventory,
                    craft_queue: player.craft_queue,
                    learned_drawings: player.craft_context.learned_drawings,
                    kept,
                },
            );
            self.sent_progress.remove(&id);
            self.sent_field.remove(&id);
            self.sent_peer_info.remove(&id);
            self.sent_structures.forget(id);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Name and HP of the players a viewer could aim at, the nearest first.
    fn peer_info(&self, viewer_id: u16) -> Vec<NetPeerInfo> {
        let Some(viewer) = self.players.get(&viewer_id) else {
            return Vec::new();
        };
        let mut near: Vec<(f32, &ServerPlayer)> = self
            .players
            .values()
            // Nobody reads the name and health of the dead.
            .filter(|peer| peer.player_id != viewer_id && !peer.is_dead())
            .map(|peer| (peer.pos.distance_squared(viewer.pos), peer))
            .filter(|&(distance, _)| distance <= PEER_INFO_RADIUS * PEER_INFO_RADIUS)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.player_id.cmp(&b.1.player_id)));
        let asleep = self
            .bodies
            .iter()
            .filter(|(_, body)| body.pos.distance_squared(viewer.pos) <= PEER_INFO_RADIUS * PEER_INFO_RADIUS)
            .map(|(&player_id, body)| NetPeerInfo {
                player_id,
                hp: body.hp,
                max_hp: body.max_hp,
                name: peer_name(&body.role_name),
            });
        near.into_iter()
            .map(|(_, peer)| {
                let name = if peer.role_name.is_empty() { &peer.account_name } else { &peer.role_name };
                NetPeerInfo {
                    player_id: peer.player_id,
                    hp: peer.hp,
                    max_hp: peer.max_hp,
                    name: peer_name(name),
                }
            })
            .chain(asleep)
            .take(MAX_PEER_INFO)
            .collect()
    }

    /// Applies an idempotent production request. Retries return the original result.
    pub fn apply_craft_request(
        &mut self,
        addr: &SocketAddr,
        request_id: u32,
        drawing_id: i32,
        create_num: i32,
        near_building_instance_id: i64,
    ) -> PacketKind {
        let result = |accepted, reason| PacketKind::CraftResult {
            request_id,
            accepted,
            reason,
        };
        let Some(player) = self
            .addr_to_id
            .get(addr)
            .and_then(|id| self.players.get_mut(id))
        else {
            return result(false, "Connect before requesting production".to_owned());
        };
        if player.downed.is_some() {
            return result(false, "You are down".to_owned());
        }
        if player.is_dead() {
            return result(false, "You are dead".to_owned());
        }
        let request = CraftRequest {
            drawing_id,
            create_num,
        };
        if let Some((original, facility, accepted, reason)) = player.craft_requests.get(&request_id)
        {
            if original != &request || *facility != near_building_instance_id {
                return result(
                    false,
                    "Request identifier already belongs to another recipe".to_owned(),
                );
            }
            return result(*accepted, reason.clone());
        }
        if let Some(newest) = player.newest_craft_request
            && !super::inventory::revision_is_newer(request_id, newest)
            && newest.wrapping_sub(request_id) >= 128
        {
            return result(false, "Expired production request".to_owned());
        }
        if player
            .newest_craft_request
            .is_none_or(|newest| super::inventory::revision_is_newer(request_id, newest))
        {
            player.newest_craft_request = Some(request_id);
        }
        let newest = player.newest_craft_request.unwrap();
        player
            .craft_requests
            .retain(|id, _| newest.wrapping_sub(*id) < 128);
        let mut context = player.craft_context.clone();
        context.workbenches = self
            .structures
            .iter()
            .filter_map(|structure| structure.craft_access(player.pos))
            .collect();
        // Only facilities established by the authoritative world can satisfy a requirement.
        if near_building_instance_id != -1 {
            context
                .workbenches
                .retain(|facility| facility.facility_id == near_building_instance_id);
        }
        let outcome = player.craft_queue.enqueue(
            &self.craft_catalog,
            &mut player.inventory,
            request,
            &context,
        );
        let accepted = outcome.is_ok();
        let reason = match outcome {
            Ok(()) => {
                self.world_rev = self.world_rev.wrapping_add(1);
                "Production queued".to_owned()
            }
            Err(error) => error.to_string(),
        };
        player.craft_requests.insert(
            request_id,
            (request, near_building_instance_id, accepted, reason.clone()),
        );
        result(accepted, reason)
    }

    /// Fills remaining server slots up to [`MAX_PLAYERS`] with deterministic moving bots to stress-test
    /// 100-player spatial interest replication.
    pub fn set_stress_bots_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.players.retain(|_, p| !p.is_bot);
            return;
        }
        let mut idx = 0usize;
        while self.players.len() < MAX_PLAYERS {
            let Some(player_id) = self.allocate_player_id() else {
                break;
            };
            let hub = self.terrain.spawn_xz;
            let angle = (idx as f32 / MAX_PLAYERS as f32) * std::f32::consts::TAU;
            let radius = 12.0 + (idx % 6) as f32 * 9.0;
            let bx = hub.x + angle.cos() * radius;
            let bz = hub.y + angle.sin() * radius;
            let by = self.terrain.ground_y(bx, bz);
            self.players.insert(
                player_id,
                ServerPlayer {
                    player_id,
                    account_name: format!("SimBot_{idx:02}"),
                    pos: Vec3::new(bx, by, bz),
                    wish_xz: Vec2::ZERO,
                    yaw: angle,
                    velocity: Vec3::ZERO,
                    grounded: true,
                    jump_pressed: false,
                    fall: None,
                    attacking: false,
                    ascend_held: false,
                    descend: false,
                    sprint: false,
                    crouch: false,
                    prone: false,
                    aiming: false,
                    reloading: false,
                    reload_timer: 0.0,
                    has_gun: true,
                    held_item_id: [52231, 52211, 52111, 52401, 52801][idx % 5],
                    melee: false,
                    anim_state: PLAYER_ANIM_WALK,
                    hp: 100,
                    max_hp: 100,
                    role_name: format!("SimBot_{idx:02}"),
                    sex_male: idx.is_multiple_of(2),
                    role_preset_id: 1,
                    talent_physique_lv: 1,
                    talent_mental_lv: 1,
                    unlocked_talent_count: 0,
                    blueprint_count: 0,
                    ticket_id: 0,
                    inventory: ItemInventory::default(),
                    craft_queue: CraftQueue::default(),
                    craft_context: CraftContext {
                        queue_limit: 5,
                        ..Default::default()
                    },
                    kept: SavedPlayerState::default(),
                    craft_requests: HashMap::new(),
                    newest_craft_request: None,
                    radiation: 0,
                    hunger: self.combat_consts.needs.hunger_start,
                    thirst: self.combat_consts.needs.thirst_start,
                    vitals: Vitals::default(),
                    using: None,
                    roll: Roll::default(),
                    downed: None,
                    battle_level: 1,
                    battle_exp: 0,
                    camera_state: 0,
                    is_bot: true,
                    last_heard_tick: self.tick,
                    last_input_seq: None,
                    swings: Vec::new(),
                    gun_magazines: HashMap::new(),
                    last_fire: None,
                    shots: VecDeque::new(),
                },
            );
            idx += 1;
        }
    }

    pub fn apply_input(&mut self, addr: &SocketAddr, move_xz: [f32; 2], yaw: f32, buttons: u16, held_item_id: u16) {
        let Some(&id) = self.addr_to_id.get(addr) else {
            return;
        };
        let reload_secs = self
            .gun_stats
            .get(i32::from(held_item_id))
            .map(|stats| stats.reload_secs);
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if p.is_dead() {
            p.last_heard_tick = self.tick;
            return;
        }
        // One who is down only crawls.
        let (buttons, held_item_id) = if p.downed.is_some() { (BTN_PRONE, 0) } else { (buttons, held_item_id) };
        // Jumping and lying down or getting up end a use [observed ARM64 `UseItemState`].
        let moved_on = (buttons & BTN_JUMP) != 0 && self.terrain.water_depth(p.pos) <= WATER_SWIM_DEPTH
            || p.prone != ((buttons & BTN_PRONE) != 0);
        p.wish_xz = Vec2::from_array(move_xz).clamp(-Vec2::ONE, Vec2::ONE);
        p.yaw = yaw;
        p.sprint = (buttons & BTN_SPRINT) != 0;
        p.ascend_held = (buttons & BTN_JUMP) != 0;
        p.crouch = (buttons & BTN_CROUCH) != 0;
        p.prone = (buttons & BTN_PRONE) != 0;
        p.descend = p.crouch;
        // A roll is made in a crouch and cannot be lain down out of.
        if p.roll.rolling() {
            (p.crouch, p.prone) = (true, false);
        }
        p.aiming = (buttons & BTN_AIM) != 0;
        let item_id = i32::from(held_item_id);
        let swimming = self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH;
        let holding = (!swimming || item_id == crate::weapons::HARPOON_ID)
            && !self.vehicles.iter().any(|vehicle| vehicle.driver_id == id)
            && (held_item_id == crate::survival::HotbarItem::BUILD_TOOL || p.inventory.amount(item_id) > 0);
        let held = if holding { held_item_id } else { 0 };
        // Putting a thing away leaves its reload undone (`HuanzidanState.DoBeforeLeaving`
        // sends `CCancelLoadBullet`), so it never fills what is taken up next.
        if p.reloading && held != p.held_item_id {
            p.reloading = false;
            p.reload_timer = 0.0;
        }
        // So does taking up anything but the thing in use.
        if p.using.is_some_and(|using| moved_on || held != p.held_item_id && i32::from(held) != using.item_id) {
            p.using = None;
        }
        p.held_item_id = held;
        if (buttons & BTN_RELOAD) != 0
            && holding
            && p.using.is_none()
            && !p.reloading
            && let Some(reload_secs) = reload_secs
        {
            p.reloading = true;
            p.reload_timer = reload_secs;
        }
        p.has_gun = holding
            && buttons & BTN_HAS_GUN != 0
            && self
                .craft_catalog
                .item(item_id)
                .is_some_and(|item| item.item_type == 13 && item.child_type == 13)
            && self.gun_stats.contains(item_id);
        p.melee = (buttons & BTN_MELEE) != 0;
        if (buttons & BTN_JUMP) != 0 {
            p.jump_pressed = true;
        }
        p.attacking = (buttons & BTN_ATTACK) != 0;
        p.last_heard_tick = self.tick;
    }

    pub(crate) fn op_sync_effect(&mut self, pid: u16, target_id: u32, param_a: u8, pos: [f32; 3]) {
        if self.pending_effects.len() < MAX_SYNC_EFFECTS {
            self.pending_effects.push(NetEffectBroadcast {
                effect_id: target_id as i32,
                pos,
                yaw: f32::from(param_a) * (std::f32::consts::TAU / 255.0),
                target_player_id: pid,
            });
        }
    }

    pub(crate) fn op_sync_sound(&mut self, pid: u16, target_id: u32, param_b: u8, pos: [f32; 3]) {
        if self.pending_sounds.len() < MAX_SYNC_SOUNDS {
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: target_id as i32,
                pos,
                target_player_id: pid,
                stop: param_b != 0,
            });
        }
    }

    pub(crate) fn op_camera_state(&mut self, pid: u16, param_a: u8) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        p.camera_state = param_a;
    }

    pub(crate) fn op_player_sex(&mut self, pid: u16, param_a: u8) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        p.sex_male = param_a != 0;
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// Advances simulation by `dt` and computes interest-filtered snapshots per connected human client.
    pub fn step_and_build_snapshots(&mut self, dt: f32) -> Vec<(SocketAddr, PacketKind)> {
        let driving_ids = self.step_sim(dt);
        self.build_snapshots(&driving_ids)
    }

    /// Builds the interest-filtered packets of this tick for every connected human client.
    fn build_snapshots(&mut self, driving_ids: &[u16]) -> Vec<(SocketAddr, PacketKind)> {
        let mut spatial_peers: Vec<SpatialPeer> = Vec::with_capacity(self.players.len() + self.bodies.len());
        let mut sorted_ids: Vec<u16> = self.players.keys().copied().collect();
        sorted_ids.sort_unstable();
        for &id in &sorted_ids {
            if let Some(p) = self.players.get(&id) {
                spatial_peers.push(SpatialPeer {
                    player_id: p.player_id,
                    pos: p.pos,
                });
            }
        }
        spatial_peers.extend(self.bodies.iter().map(|(&player_id, body)| SpatialPeer { player_id, pos: body.pos }));
        self.grid.rebuild(&spatial_peers);

        let total_online = self.players.len().min(u8::MAX as usize) as u8;
        let send_events = !self.pending_effects.is_empty()
            || !self.pending_sounds.is_empty()
            || self.tick.is_multiple_of(15)
            || self.world_rev != self.last_broadcast_rev;
        let send_sync = self.tick.is_multiple_of(3) || self.world_rev != self.last_broadcast_rev;
        if send_sync {
            self.last_broadcast_rev = self.world_rev;
        }
        // The whole set, as a client takes a node it is not told of for a full one. A page
        // that has emptied since is sent as an empty one.
        let mut destroyed_nodes = Vec::new();
        if send_sync {
            // A super ore travels in the structure list, so its plain node is gone for the client.
            let gone = |n: &&ReplicatedResourceNode| n.hp == 0 || n.kind.base_ore() != n.kind;
            let mut pages = node_pages(self.nodes.iter().filter(gone).map(|n| n.id));
            for &page in self.sent_destroyed_nodes.keys() {
                pages.entry(page).or_default();
            }
            let resend = self.tick.is_multiple_of(60);
            destroyed_nodes.extend(
                pages
                    .iter()
                    .filter(|&(page, bits)| resend || self.sent_destroyed_nodes.get(page) != Some(bits))
                    .map(|(&page, bits)| (page, bits.clone())),
            );
            self.sent_destroyed_nodes = pages;
        }
        // Found once for all players: a map holds tens of thousands of nodes.
        let damaged_nodes: Vec<&ReplicatedResourceNode> = self
            .nodes
            .iter()
            .filter(|n| send_sync && n.hp > 0 && n.hp < n.max_hp && n.kind.base_ore() == n.kind)
            .collect();
        let super_ores: Vec<_> = self
            .nodes
            .iter()
            .filter(|n| send_sync && n.hp > 0 && n.kind.base_ore() != n.kind)
            .collect();
        let structure_pages = if send_sync { self.sent_structures.pages(&self.structures) } else { Default::default() };
        let raid = self.raid_allowed();
        let mut out = Vec::with_capacity(self.addr_to_id.len() * if send_sync { 4 } else { 1 });
        for (pid, code, arg) in std::mem::take(&mut self.pending_notices) {
            if let Some((&addr, _)) = self.addr_to_id.iter().find(|(_, id)| **id == pid) {
                out.push((addr, PacketKind::Notice { code, arg }));
            }
        }
        for (pid, info) in std::mem::take(&mut self.pending_deaths) {
            if let Some((&addr, _)) = self.addr_to_id.iter().find(|(_, id)| **id == pid) {
                let pages: Vec<&[NetItemRow]> = info.lost.chunks(MAX_DEATH_ROWS).collect();
                let count = pages.len().clamp(1, usize::from(u8::MAX));
                for page in 0..count {
                    let lost = pages.get(page).map_or_else(Vec::new, |rows| rows.to_vec());
                    let page = NetDeathInfo { page: page as u8, pages: count as u8, lost, ..info.clone() };
                    out.push((addr, PacketKind::DeathInfo(page)));
                }
            }
        }
        for kills in std::mem::take(&mut self.pending_kills).chunks(MAX_SYNC_KILLS) {
            for &addr in self.addr_to_id.keys() {
                let events = PacketKind::CombatEvents {
                    server_tick: self.tick,
                    damage: Vec::new(),
                    explosions: Vec::new(),
                    kills: kills.to_vec(),
                };
                out.push((addr, events));
            }
        }

        let shared_effects: Vec<NetEffectBroadcast> = if send_events {
            self.pending_effects
                .iter()
                .take(MAX_SYNC_EFFECTS)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        let shared_sounds: Vec<NetSoundBroadcast> = if send_events {
            self.pending_sounds
                .iter()
                .take(MAX_SYNC_SOUNDS)
                .copied()
                .collect()
        } else {
            Vec::new()
        };
        let shared_skins: Vec<(u32, i32)> = if send_events {
            self.structure_skins
                .iter()
                .take(MAX_SYNC_SKINS)
                .map(|(&id, &skin)| (id, skin))
                .collect()
        } else {
            Vec::new()
        };
        let shared_sexes: Vec<NetPeerSexDto> = if send_events {
            sorted_ids
                .iter()
                .filter_map(|id| {
                    self.players.get(id).map(|p| NetPeerSexDto {
                        player_id: p.player_id,
                        sex_male: p.sex_male,
                    })
                })
                .chain(self.bodies.iter().map(|(&player_id, body)| NetPeerSexDto { player_id, sex_male: body.sex_male }))
                .take(MAX_SYNC_PEER_SEX)
                .collect()
        } else {
            Vec::new()
        };

        for (&addr, &viewer_id) in &self.addr_to_id {
            let revival = self.revival_of(viewer_id);
            let Some(viewer) = self.players.get(&viewer_id) else {
                continue;
            };
            let mut peers = Vec::with_capacity(MAX_SNAPSHOT_PEERS);
            peers.push(NetPlayerState {
                player_id: viewer.player_id,
                pos: [viewer.pos.x, viewer.pos.y, viewer.pos.z],
                yaw: viewer.yaw,
                anim_state: viewer.anim_state,
                held_item_id: viewer.held_item_id,
                flags: viewer.packed_flags(
                    NetPlayerState::FLAG_LOCAL_PLAYER,
                    driving_ids.contains(&viewer.player_id),
                ),
            });
            let visible_indices = self.grid.query_nearby(
                &spatial_peers,
                viewer.pos,
                Some(viewer.player_id),
                MAX_SNAPSHOT_PEERS.saturating_sub(1),
            );
            for idx in visible_indices {
                let peer_id = spatial_peers[idx].player_id;
                if let Some(peer) = self.players.get(&peer_id) {
                    peers.push(NetPlayerState {
                        player_id: peer.player_id,
                        pos: [peer.pos.x, peer.pos.y, peer.pos.z],
                        yaw: peer.yaw,
                        anim_state: peer.anim_state,
                        held_item_id: peer.held_item_id,
                        flags: peer.packed_flags(
                            if peer.is_bot {
                                NetPlayerState::FLAG_BOT
                            } else {
                                0
                            },
                            driving_ids.contains(&peer.player_id),
                        ),
                    });
                } else if let Some(body) = self.bodies.get(&peer_id) {
                    peers.push(NetPlayerState {
                        player_id: peer_id,
                        pos: body.pos.to_array(),
                        yaw: body.yaw,
                        anim_state: PLAYER_ANIM_SLEEPING,
                        held_item_id: 0,
                        flags: NetPlayerState::FLAG_PRONE,
                    });
                }
            }

            out.push((
                addr,
                PacketKind::WorldSnapshot {
                    server_tick: self.tick,
                    total_online,
                    peers,
                },
            ));

            if send_sync {
                let mut near_nodes: Vec<(f32, &ReplicatedResourceNode)> = damaged_nodes
                    .iter()
                    .map(|&n| (n.pos.distance_squared(viewer.pos), n))
                    .collect();
                near_nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
                let nodes = near_nodes
                    .into_iter()
                    .take(super::protocol::MAX_SYNC_NODES)
                    .map(|(_, n)| super::protocol::NetNodeHpDto { id: n.id, hp: n.hp })
                    .collect();

                let mut near_enemies: Vec<(f32, &ReplicatedEnemy)> = self
                    .enemies
                    .iter()
                    .map(|e| (e.pos.distance_squared(viewer.pos), e))
                    .collect();
                near_enemies.sort_by(|a, b| {
                    (!a.1.kind.is_world_boss())
                        .cmp(&(!b.1.kind.is_world_boss()))
                        .then_with(|| a.0.total_cmp(&b.0))
                });
                let enemies = near_enemies
                    .into_iter()
                    .take(super::protocol::MAX_SYNC_ENEMIES)
                    .map(|(_, e)| {
                        let mut flags = 0_u8;
                        if e.is_moving {
                            flags |= NetEnemyDto::FLAG_MOVING;
                        }
                        if e.is_attacking {
                            flags |= NetEnemyDto::FLAG_ATTACKING;
                        }
                        if e.smoke {
                            flags |= NetEnemyDto::FLAG_SMOKE;
                        }
                        if e.burning {
                            flags |= NetEnemyDto::FLAG_BURNING;
                        }
                        if e.crashed {
                            flags |= NetEnemyDto::FLAG_CRASHED;
                        }
                        if e.rocket_salvo {
                            flags |= NetEnemyDto::FLAG_ROCKET_SALVO;
                        }
                        if e.machine_gun_salvo {
                            flags |= NetEnemyDto::FLAG_MACHINE_GUN;
                        }
                        let MonsterRef { table, id: cfg_id } = e.cfg;
                        NetEnemyDto {
                            id: e.id,
                            table,
                            cfg_id,
                            flags,
                            pos: [e.pos.x, e.pos.y, e.pos.z],
                            yaw: e.yaw,
                            hp: e.hp,
                            max_hp: e.max_hp,
                            shield: 0,
                        }
                    })
                    .collect();

                let mut near_drops: Vec<(f32, &ReplicatedLootDrop)> = self
                    .loot_drops
                    .iter()
                    .map(|d| (d.pos.distance_squared(viewer.pos), d))
                    .collect();
                near_drops.sort_by(|a, b| a.0.total_cmp(&b.0));
                let drops = near_drops
                    .into_iter()
                    .take(super::protocol::MAX_SYNC_DROPS)
                    .map(|(_, d)| NetLootDropDto {
                        id: d.id,
                        kind: d.kind as u8,
                        pos: [d.pos.x, d.pos.y, d.pos.z],
                        unlock_secs: d.unlock_secs.ceil() as u16,
                    })
                    .collect();

                let mut near_vehicles: Vec<(f32, &crate::world_physics::ReplicatedVehicle)> = self
                    .vehicles
                    .iter()
                    .map(|v| (v.pos.distance_squared(viewer.pos), v))
                    .collect();
                near_vehicles.sort_by(|a, b| a.0.total_cmp(&b.0));
                let vehicles = near_vehicles
                    .into_iter()
                    .take(super::protocol::MAX_SYNC_VEHICLES)
                    .map(|(_, v)| super::protocol::NetVehicleDto {
                        id: v.id,
                        cfg_id: v.cfg_id,
                        fuel_pct: v.fuel_pct(),
                        driver_id: v.driver_id,
                        pos: [v.pos.x, v.pos.y, v.pos.z],
                        heading: super::protocol::NetVehicleDto::encode_heading(v.yaw),
                        attitude: v.attitude.pack(),
                        velocity_half_mps: v.velocity.to_array().map(|component| (component * 2.0).round() as i8),
                        hp: v.hp,
                        max_hp: v.max_hp,
                        ammo: 0,
                        reload_ms: 0,
                    })
                    .collect();

                // Before the world sync, so the client has the newer set when it reads that.
                for (page, bits) in &destroyed_nodes {
                    out.push((addr, PacketKind::NodesDestroyed { page: *page, bits: bits.clone() }));
                }
                out.push((
                    addr,
                    PacketKind::WorldStateSync {
                        world_rev: self.world_rev,
                        hp: viewer.hp,
                        wood: viewer.wood(),
                        stone: viewer.stone(),
                        iron: viewer.iron(),
                        fiber: viewer.fiber(),
                        ammo: viewer.ammo(),
                        bandages: viewer.bandages(),
                        base_power_pct: self.base_power_pct,
                        nodes,
                        drops,
                        vehicles,
                    },
                ));
                out.push((
                    addr,
                    PacketKind::EnemySync { world_rev: self.world_rev, enemies },
                ));
                let rows = self.peer_info(viewer_id);
                if self.tick.is_multiple_of(60) || self.sent_peer_info.get(&viewer_id) != Some(&rows) {
                    self.sent_peer_info.insert(viewer_id, rows.clone());
                    out.push((addr, PacketKind::PeerInfo { rows }));
                }
                // On change, and every 2 s in case one was lost.
                let progress = NetProgress {
                    learned_drawings: viewer
                        .craft_context
                        .learned_drawings
                        .iter()
                        .filter_map(|&id| u32::try_from(id).ok())
                        .collect(),
                    max_hp: viewer.max_hp,
                    lung: viewer.vitals.lung.ceil() as u8,
                    // A rescue shows on the same bar as a use.
                    use_item: match revival {
                        Some(revival) if revival.by.is_none() => DEFIBRILLATOR_ID,
                        Some(_) => USE_RESCUE,
                        None => viewer.using.map_or(0, |using| using.item_id),
                    },
                    use_left_ms: revival
                        .map(|revival| revival.left)
                        .or_else(|| viewer.using.map(|using| using.left))
                        .map_or(0, |left| (left.max(0.0) * 1000.0) as u16),
                    use_total_ms: match revival {
                        Some(revival) if revival.by.is_none() => (SELF_REVIVE_SECS * 1000.0) as u16,
                        Some(_) => (RESCUE_SECS * 1000.0) as u16,
                        None => viewer.using.map_or(0, |using| (using.total * 1000.0) as u16),
                    },
                    // In tenths, as below.
                    downed_left_ms: viewer.downed.map_or(0, |downed| (downed.left.max(0.0) * 10.0).ceil() as u16 * 100),
                    // In tenths, so that it is not sent anew each tick.
                    roll_cooldown_ms: (viewer.roll.cooldown * 10.0).ceil() as u16 * 100,
                    // In whole seconds, as above.
                    dead_left_ms: viewer.kept.death.as_ref().map_or(0, |death| death.secs_left.clamp(1.0, 65.0).ceil() as u16 * 1000),
                    heat: viewer.vitals.heat,
                    next_airdrop_secs: self.next_airdrop_secs(),
                    next_heli_secs: self.next_heli_secs(),
                    equipped: viewer.kept.equipment,
                    safe_box: std::array::from_fn(|cell| {
                        let stack = viewer.kept.safe_box[cell];
                        NetItemRow { item_id: stack.item_id, amount: stack.amount, wear: stack.durability }
                    }),
                    // The newest of his boxes that still lies [designed].
                    death_box: self
                        .loot_drops
                        .iter()
                        .rev()
                        .find(|drop| drop.kind == LootDropKind::DeathBox && drop.owner.as_ref() == Some(&viewer.account_name))
                        .map(|drop| [drop.pos.x, drop.pos.z]),
                    ..NetProgress::default()
                };
                if self.tick.is_multiple_of(60) || self.sent_progress.get(&viewer_id) != Some(&progress) {
                    self.sent_progress.insert(viewer_id, progress.clone());
                    out.push((addr, PacketKind::ProgressSync(Box::new(progress))));
                }
                out.extend(
                    self.sent_structures
                        .packets(viewer_id, viewer.pos, &structure_pages, self.tick, raid)
                        .into_iter()
                        .map(|packet| (addr, packet)),
                );
                // All super ores of the map, as each stands for a node the client was told is gone.
                let mut rows: Vec<super::protocol::NetStructureDto> = super_ores
                    .iter()
                    .map(|node| super::protocol::NetStructureDto {
                        id: u32::from(node.id),
                        owner_id: 0,
                        part_id: node.kind.mine_id().unwrap_or(0),
                        yaw_deg: node.yaw.to_degrees().rem_euclid(360.0) as u16,
                        flags: super::protocol::NetStructureDto::FLAG_MAY_USE,
                        pos: node.pos.to_array(),
                        hp: u32::from(node.hp),
                        max_hp: u32::from(node.max_hp),
                        store: 0,
                    })
                    .collect();
                rows.extend(self.plant_rows(viewer.pos));
                rows.truncate(super::protocol::MAX_FIELD_ROWS * usize::from(u8::MAX));
                // A plant's countdown alone is no change: the client draws it sown until it is grown.
                let known = |row: &super::protocol::NetStructureDto| super::protocol::NetStructureDto { store: row.store.min(1), ..*row };
                if self.tick.is_multiple_of(60)
                    || !self.sent_field.get(&viewer_id).is_some_and(|sent| sent.iter().map(known).eq(rows.iter().map(known)))
                {
                    self.field_batch = self.field_batch.wrapping_add(1);
                    let size = super::protocol::MAX_FIELD_ROWS;
                    let pages = rows.len().div_ceil(size).max(1) as u8;
                    for page in 0..pages {
                        let rows = rows.iter().skip(usize::from(page) * size).take(size).copied().collect();
                        out.push((addr, PacketKind::FieldSync { batch: self.field_batch, page, pages, rows }));
                    }
                    self.sent_field.insert(viewer_id, rows);
                }
                let items: Vec<_> = viewer
                    .inventory
                    .counts()
                    .iter()
                    .map(|(&item_id, &num)| super::protocol::NetInventoryItemDto { item_id, num })
                    .collect();
                let page_size = super::protocol::MAX_INVENTORY_ITEMS_PER_PAGE;
                let page_count = items.len().div_ceil(page_size).max(1);
                for page_index in 0..page_count {
                    let start = page_index * page_size;
                    let end = (start + page_size).min(items.len());
                    out.push((
                        addr,
                        PacketKind::InventorySnapshot {
                            revision: self.world_rev,
                            page_index: page_index as u16,
                            page_count: page_count as u16,
                            items: items[start..end].to_vec(),
                        },
                    ));
                }
                out.push((
                    addr,
                    PacketKind::CraftStateSync {
                        server_tick: self.tick,
                        queue: viewer
                            .craft_queue
                            .entries
                            .iter()
                            .map(|entry| super::protocol::NetCraftQueueDto {
                                drawing_id: entry.drawing_id,
                                remaining_count: entry.remaining_count,
                                remaining_ms: (entry.remaining_seconds * 1000.0).ceil() as u32,
                                batch_ms: (entry.batch_seconds * 1000.0).ceil() as u32,
                                facility_id: if job_runs(&self.craft_catalog, &self.structures, entry) {
                                    entry.facility_id
                                } else {
                                    super::protocol::CRAFT_WAITING_FACILITY
                                },
                            })
                            .collect(),
                    },
                ));
            }
            if send_events {
                out.push((
                    addr,
                    PacketKind::BattleEvents {
                        server_tick: self.tick,
                        status: NetBattleStatusSync {
                            radiation: viewer.radiation,
                            hunger: viewer.hunger.round() as u16,
                            thirst: viewer.thirst.round() as u16,
                            battle_level: viewer.battle_level,
                            battle_exp: viewer.battle_exp,
                        },
                        effects: shared_effects.clone(),
                        sounds: shared_sounds.clone(),
                        peer_sexes: shared_sexes.clone(),
                        structure_skins: shared_skins.clone(),
                        seats: Vec::new(),
                    },
                ));
            }
        }

        if send_events {
            self.pending_effects.clear();
            self.pending_sounds.clear();
        }

        out
    }
}

/// Active non-blocking UDP game server resource (either local loopback host or standalone headless).
#[derive(Resource)]
pub struct NetServerHandle {
    socket: UdpSocket,
    local_addr: SocketAddr,
    pub world: ServerWorld,
    seq: u32,
}

impl NetServerHandle {
    pub fn bind(bind_addr: &str, server_name: impl Into<String>) -> Result<Self, String> {
        Self::bind_for_map(bind_addr, server_name, 1)
    }

    pub fn bind_for_map(
        bind_addr: &str,
        server_name: impl Into<String>,
        map_id: i32,
    ) -> Result<Self, String> {
        let socket = UdpSocket::bind(bind_addr)
            .map_err(|e| format!("failed to bind UDP server on `{bind_addr}`: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("failed to set UDP server nonblocking: {e}"))?;
        let local_addr = socket
            .local_addr()
            .map_err(|e| format!("failed to inspect bound UDP address: {e}"))?;
        Ok(Self {
            socket,
            local_addr,
            world: ServerWorld::new_for_map(server_name, map_id),
            seq: 0,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Reads all queued UDP datagrams cleanly without blocking, steps server simulation by `dt`,
    /// and transmits interest-culled `WorldSnapshot` packets back to connected clients.
    pub fn poll_and_step(&mut self, dt: f32) {
        let mut buf = [0_u8; 2048];
        while let Ok((len, src)) = self.socket.recv_from(&mut buf) {
            if let Some(reply) = version_reject(&buf[..len]) {
                let _ = self.socket.send_to(&reply, src);
                continue;
            }
            let Ok(env) = decode_packet(&buf[..len]) else {
                continue;
            };
            if !ServerRealm::Bs.accepts(env.kind.realm()) {
                self.world.rejected_realm_packets += 1;
                self.send_to(
                    src,
                    PacketKind::Reject {
                        reason: "realm_filter_bs_only".to_owned(),
                    },
                );
                continue;
            }
            match env.kind {
                PacketKind::BsSessionLogin(dto) => {
                    self.world.apply_bs_handoff(src, dto);
                }
                PacketKind::Hello { account_name, .. } => {
                    let reply = match self.world.accept_or_reject_client(src, account_name) {
                        Ok(player_id) => PacketKind::Welcome {
                            player_id,
                            tick: self.world.tick,
                            max_players: MAX_PLAYERS as u8,
                            active_players: self.world.active_count().min(255) as u8,
                            server_name: self.world.server_name.clone(),
                        },
                        Err(reason) => PacketKind::Reject {
                            reason: reason.to_owned(),
                        },
                    };
                    self.send_to(src, reply);
                }
                PacketKind::Ping { client_time_ms } => {
                    // Only one who was welcomed pings. He was put away since, and is told.
                    let Some(&id) = self.world.addr_to_id.get(&src) else {
                        self.send_to(src, PacketKind::Reject { reason: "timed_out".to_owned() });
                        continue;
                    };
                    if let Some(player) = self.world.players.get_mut(&id) {
                        player.last_heard_tick = self.world.tick;
                    }
                    let pong = PacketKind::Pong {
                        client_time_ms,
                        server_tick: self.world.tick,
                        online_count: self.world.active_count().min(255) as u8,
                    };
                    self.send_to(src, pong);
                }
                PacketKind::InputCmd {
                    move_xz,
                    yaw,
                    buttons,
                    held_item_id,
                    ..
                } => {
                    if let Some(player) = self.world.addr_to_id.get(&src).and_then(|id| self.world.players.get_mut(id))
                        && accept_sequence(&mut player.last_input_seq, env.seq)
                    {
                        self.world.apply_input(&src, move_xz, yaw, buttons, held_item_id);
                    }
                }
                PacketKind::WorldOp {
                    op,
                    target_id,
                    param_a,
                    param_b,
                    arg,
                    pos,
                } => {
                    let request = WorldOpRequest { op, target_id, param_a, param_b, arg, pos };
                    self.world.apply_world_request(&src, request);
                }
                PacketKind::CraftRequest {
                    request_id,
                    drawing_id,
                    create_num,
                    near_building_instance_id,
                } => {
                    let reply = self.world.apply_craft_request(
                        &src,
                        request_id,
                        drawing_id,
                        create_num,
                        near_building_instance_id,
                    );
                    self.send_to(src, reply);
                }
                PacketKind::ContainerOpen { kind, id } => {
                    if let Some(reply) = self.world.open_container(&src, kind, id) {
                        self.send_to(src, reply);
                    }
                }
                // [designed] Only taking is open: nothing is put into a drop.
                PacketKind::ContainerMove { kind, id, put: false, item_id, amount, .. } => {
                    if let Some(reply) =
                        self.world.take_from_container(&src, kind, id, item_id, amount)
                    {
                        self.send_to(src, reply);
                    }
                }
                PacketKind::ChatMessage { channel, text, .. } => {
                    let outbound = self.world.record_chat_message(&src, channel, &text);
                    for (dst, pkt) in outbound {
                        self.send_to(dst, pkt);
                    }
                }
                PacketKind::Disconnect => {
                    self.world.remove_addr(&src);
                }
                _ => {}
            }
        }

        for addr in self.world.silent_clients() {
            self.world.remove_addr(&addr);
        }

        let outgoing = self.world.step_and_build_snapshots(dt);
        for (addr, kind) in outgoing {
            self.send_to(addr, kind);
        }
    }

    fn send_to(&mut self, addr: SocketAddr, kind: PacketKind) {
        self.seq = self.seq.wrapping_add(1);
        let bytes = encode_packet(&PacketEnvelope {
            seq: self.seq,
            kind,
        });
        let _ = self.socket.send_to(&bytes, addr);
    }
}

/// Current connection phase tracked on [`NetClientState`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ClientLinkPhase {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Failed(String),
}

/// How long a client waits for the first reply of a server.
const CONNECT_TIMEOUT_MS: u64 = 10_000;
/// A player this near a viewer goes into its `PeerInfo`: further than the head panel reaches.
/// [designed]
const PEER_INFO_RADIUS: f32 = 20.0;
/// A connected client pings twice a second. After this long without a word from it, a Hello for
/// its account takes its player over. [designed]
const SILENT_PLAYER_TICKS: u32 = 3 * TICK_HZ as u32;

/// [designed] A client that says nothing for this long has crashed or lost its connection, and
/// its player is put away as one who leaves. A client pings twice a second, in every screen.
const CLIENT_TIMEOUT_TICKS: u32 = 30 * TICK_HZ as u32;

pub(crate) fn accept_sequence(previous: &mut Option<u32>, next: u32) -> bool {
    if previous.is_some_and(|last| !super::inventory::revision_is_newer(next, last)) { return false; }
    *previous = Some(next);
    true
}

/// Client-side non-blocking UDP networking & snapshot interpolation state.
#[derive(Resource)]
pub struct NetClientState {
    socket: Option<UdpSocket>,
    target_addr: Option<SocketAddr>,
    pub phase: ClientLinkPhase,
    pub server_name: String,
    pub local_player_id: Option<u16>,
    pub server_tick: u32,
    pub pose_tick: Option<u32>,
    pub total_online: u8,
    pub visible_peers: HashMap<u16, NetPlayerState>,
    pub rtt_ms: f32,
    pub last_status: String,
    pub world_rev: u32,
    pub hp: u16,
    pub active_rules: BattleModeRules,
    pub active_handoff: Option<GsToBsHandoffDto>,
    pending_handoff_login: Option<GsToBsHandoffDto>,
    pub wood: u32,
    pub stone: u32,
    pub iron: u32,
    pub fiber: u32,
    pub ammo: u16,
    pub bandages: u16,
    pub inventory: BTreeMap<i32, i32>,
    pub craft_queue: Vec<super::protocol::NetCraftQueueDto>,
    pub craft_status: String,
    inventory_assembler: super::inventory::InventoryAssembler,
    field_assembler: super::inventory::PageAssembler<super::protocol::NetStructureDto>,
    last_craft_tick: Option<u32>,
    craft_request_seq: u32,
    pending_crafts: HashMap<u32, (PacketKind, u64)>,
    pub structures: HashMap<u32, ReplicatedStructure>,
    pub plants: HashMap<u32, crate::sim::planting::ReplicatedPlant>,
    /// The super ores of the map by node id; each stands where its plain node was.
    pub super_ores: HashMap<u16, ReplicatedResourceNode>,
    pub damaged_node_hps: HashMap<u16, u16>,
    /// The destroyed nodes of each page's last `NodesDestroyed`, with its sequence number;
    /// `damaged_node_hps` holds them as 0.
    destroyed_nodes: BTreeMap<u8, (u32, Vec<u16>)>,
    pub enemies: HashMap<u16, ReplicatedEnemy>,
    pub loot_drops: HashMap<u16, ReplicatedLootDrop>,
    pub vehicles: HashMap<u16, crate::world_physics::ReplicatedVehicle>,
    pub world_sync_seq: Option<u32>,
    structure_pages: super::structure_pages::StructurePages,
    /// Grows when a building comes, goes, moves or changes its shape.
    pub structures_rev: u32,
    /// The sequence of the last applied `EnemySync`.
    enemy_sync_seq: Option<u32>,
    /// The server's word on the local player's lasting state, and whether it is yet to be read.
    pub progress: Option<Box<NetProgress>>,
    pub progress_unread: bool,
    /// The death the HUD has not told yet, and the kill feed lines it has not shown.
    pub death: Option<NetDeathInfo>,
    pub kills: Vec<NetKill>,
    /// The rows of the drop last looked into.
    pub container: Option<((ContainerKind, u32), Vec<NetItemRow>)>,
    /// The latest notice the server sent, as (code, argument), until it is shown.
    pub notice: Option<(u8, i32)>,
    progress_seq: Option<u32>,
    pub base_power_pct: u8,
    pub chat_messages: Vec<(u8, u16, String, String)>,
    pub last_lobby_response: Option<(u8, i32, bool, String)>,
    pub peer_sex_male: HashMap<u16, bool>,
    /// Name and HP of the players near this one, and the sequence number of that list.
    pub peer_info: HashMap<u16, NetPeerInfo>,
    peer_info_seq: Option<u32>,
    pub structure_skins: HashMap<u32, i32>,
    pub battle_status: NetBattleStatusSync,
    pub incoming_effects: Vec<NetEffectBroadcast>,
    pub incoming_sounds: Vec<NetSoundBroadcast>,
    last_camera_state_sent: u8,
    seq: u32,
    start_instant: Instant,
    last_hello_ms: u64,
    /// When the server was last heard, or when the connection was started.
    last_reply_ms: u64,
    last_ping_ms: u64,
}

impl Default for NetClientState {
    fn default() -> Self {
        Self {
            socket: None,
            target_addr: None,
            phase: ClientLinkPhase::Disconnected,
            server_name: String::new(),
            local_player_id: None,
            server_tick: 0,
            pose_tick: None,
            total_online: 0,
            visible_peers: HashMap::new(),
            rtt_ms: 0.0,
            last_status: "Offline".to_owned(),
            world_rev: 0,
            hp: 100,
            active_rules: BattleModeRules::default(),
            active_handoff: None,
            pending_handoff_login: None,
            wood: 120,
            stone: 60,
            iron: 25,
            fiber: 30,
            ammo: 60,
            bandages: 2,
            inventory: BTreeMap::new(),
            craft_queue: Vec::new(),
            craft_status: String::new(),
            inventory_assembler: super::inventory::InventoryAssembler::default(),
            field_assembler: Default::default(),
            last_craft_tick: None,
            craft_request_seq: 0,
            pending_crafts: HashMap::new(),
            structures: HashMap::new(),
            plants: HashMap::new(),
            super_ores: HashMap::new(),
            damaged_node_hps: HashMap::new(),
            destroyed_nodes: BTreeMap::new(),
            enemies: HashMap::new(),
            loot_drops: HashMap::new(),
            vehicles: HashMap::new(),
            world_sync_seq: None,
            structure_pages: Default::default(),
            structures_rev: 0,
            enemy_sync_seq: None,
            progress: None,
            progress_unread: false,
            container: None,
            death: None,
            kills: Vec::new(),
            notice: None,
            progress_seq: None,
            base_power_pct: 0,
            chat_messages: Vec::new(),
            last_lobby_response: None,
            peer_sex_male: HashMap::new(),
            peer_info: HashMap::new(),
            peer_info_seq: None,
            structure_skins: HashMap::new(),
            battle_status: NetBattleStatusSync::default(),
            incoming_effects: Vec::new(),
            incoming_sounds: Vec::new(),
            last_camera_state_sent: 0,
            seq: 0,
            start_instant: Instant::now(),
            last_hello_ms: 0,
            last_reply_ms: 0,
            last_ping_ms: 0,
        }
    }
}

impl NetClientState {
    /// Opens an ephemeral non-blocking client UDP socket and initiates `Hello` handshake.
    pub fn connect(
        &mut self,
        addr: SocketAddr,
        client_version: &str,
        account_name: &str,
        desired_lang: i32,
    ) -> Result<(), String> {
        let sock = UdpSocket::bind("127.0.0.1:0")
            .or_else(|_| UdpSocket::bind("0.0.0.0:0"))
            .map_err(|e| format!("failed to open UDP client socket: {e}"))?;
        sock.set_nonblocking(true)
            .map_err(|e| format!("failed to set UDP client nonblocking: {e}"))?;

        self.socket = Some(sock);
        self.target_addr = Some(addr);
        self.phase = ClientLinkPhase::Connecting;
        self.local_player_id = None;
        self.server_tick = 0;
        self.pose_tick = None;
        self.total_online = 0;
        self.visible_peers.clear();
        self.structures.clear();
        self.plants.clear();
        self.field_assembler = Default::default();
        self.super_ores.clear();
        self.damaged_node_hps.clear();
        self.destroyed_nodes.clear();
        self.enemies.clear();
        self.loot_drops.clear();
        self.vehicles.clear();
        self.world_sync_seq = None;
        self.structure_pages = Default::default();
        self.structures_rev = self.structures_rev.wrapping_add(1);
        self.enemy_sync_seq = None;
        self.progress = None;
        self.progress_unread = false;
        self.container = None;
        self.death = None;
        self.kills.clear();
        self.notice = None;
        self.progress_seq = None;
        self.base_power_pct = 0;
        self.peer_sex_male.clear();
        self.peer_info.clear();
        self.peer_info_seq = None;
        self.structure_skins.clear();
        self.battle_status = NetBattleStatusSync::default();
        self.incoming_effects.clear();
        self.incoming_sounds.clear();
        self.last_camera_state_sent = 0;
        self.world_rev = 0;
        self.hp = 100;
        self.wood = 120;
        self.stone = 60;
        self.iron = 25;
        self.fiber = 30;
        self.ammo = 60;
        self.bandages = 2;
        self.inventory.clear();
        self.craft_queue.clear();
        self.craft_status.clear();
        self.inventory_assembler = super::inventory::InventoryAssembler::default();
        self.last_craft_tick = None;
        self.pending_crafts.clear();
        self.craft_request_seq = 0;
        self.last_status = format!("Connecting UDP -> {addr}");
        self.last_hello_ms = self.elapsed_ms();
        self.last_reply_ms = self.last_hello_ms;
        self.send_kind(PacketKind::Hello {
            client_version: client_version.to_owned(),
            account_name: account_name.to_owned(),
            desired_lang,
        });
        Ok(())
    }

    /// The HP this player is healed up to on the server.
    pub fn max_hp(&self) -> u16 {
        self.active_handoff.as_ref().map_or(100, |handoff| max_hp_for_physique(handoff.talent_physique_lv))
    }

    pub fn disconnect(&mut self) {
        if self.phase != ClientLinkPhase::Disconnected {
            self.send_kind(PacketKind::Disconnect);
        }
        self.socket = None;
        self.target_addr = None;
        self.phase = ClientLinkPhase::Disconnected;
        self.pose_tick = None;
        self.local_player_id = None;
        self.visible_peers.clear();
        self.structures.clear();
        self.plants.clear();
        self.field_assembler = Default::default();
        self.super_ores.clear();
        self.damaged_node_hps.clear();
        self.destroyed_nodes.clear();
        self.enemies.clear();
        self.loot_drops.clear();
        self.vehicles.clear();
        self.world_sync_seq = None;
        self.structure_pages = Default::default();
        self.structures_rev = self.structures_rev.wrapping_add(1);
        self.enemy_sync_seq = None;
        self.progress = None;
        self.progress_unread = false;
        self.container = None;
        self.death = None;
        self.kills.clear();
        self.notice = None;
        self.progress_seq = None;
        self.peer_sex_male.clear();
        self.peer_info.clear();
        self.peer_info_seq = None;
        self.structure_skins.clear();
        self.incoming_effects.clear();
        self.incoming_sounds.clear();
        self.last_status = "Disconnected".to_owned();
    }

    pub fn send_world_op(&mut self, op: u8, target_id: u32, param_a: u8, param_b: u8, pos: Vec3) {
        self.send_world_op_arg(op, target_id, param_a, param_b, 0, pos);
    }

    pub fn send_world_op_arg(&mut self, op: u8, target_id: u32, param_a: u8, param_b: u8, arg: i32, pos: Vec3) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        self.send_kind(PacketKind::WorldOp {
            op,
            target_id,
            param_a,
            param_b,
            arg,
            pos: [pos.x, pos.y, pos.z],
        });
    }

    /// Asks for a lv1 piece of the shape, heading `yaw_deg` degrees.
    pub fn send_place_build(&mut self, kind: crate::world_physics::BuildPieceKind, yaw_deg: u16, pos: Vec3) {
        self.send_place_part(part_id(kind, 1), yaw_deg, pos);
    }

    /// Places the part `part`: a lv1 shape, or a device of a higher level.
    pub fn send_place_part(&mut self, part: i32, yaw_deg: u16, pos: Vec3) {
        self.send_world_op_arg(OP_PLACE_BUILD, u32::from(yaw_deg), 0, 0, part, pos);
    }

    #[allow(dead_code)]
    pub fn send_play_effect(&mut self, effect_id: i32, pos: Vec3, yaw: f32) {
        let q_yaw = ((yaw.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU) * 255.0)
            .round() as u8;
        self.send_world_op(OP_SYNC_EFFECT, effect_id as u32, q_yaw, 0, pos);
    }

    #[allow(dead_code)]
    pub fn send_sync_sound(&mut self, sound_id: i32, pos: Vec3, stop: bool) {
        self.send_world_op(OP_SYNC_SOUND, sound_id as u32, 0, u8::from(stop), pos);
    }

    pub fn send_camera_state(&mut self, state_code: u8) {
        if self.last_camera_state_sent == state_code {
            return;
        }
        self.last_camera_state_sent = state_code;
        self.send_world_op(OP_CHANGE_CAMERA_STATE, 0, state_code, 0, Vec3::ZERO);
    }

    /// Whether the server lets this player demolish the piece.
    pub fn may_demolish(&self, id: u32) -> bool {
        self.structure_pages.may_demolish(id)
    }

    /// Asks to put the placed part `target_id` at `pos`, heading `yaw_deg` degrees.
    pub fn send_move_building(&mut self, target_id: u32, yaw_deg: u16, pos: Vec3) {
        self.send_world_op_arg(OP_MOVE_BUILDING, target_id, 0, 0, i32::from(yaw_deg), pos);
    }

    /// Asks what lies in a drop on the ground, or in a sleeper's bag.
    pub fn send_open(&mut self, (kind, id): (ContainerKind, u16)) {
        if self.phase == ClientLinkPhase::Connected {
            self.send_kind(PacketKind::ContainerOpen { kind: Some(kind), id: u32::from(id) });
        }
    }

    /// Takes all that fits out of a drop or a sleeper's bag.
    pub fn send_take_all(&mut self, from: (ContainerKind, u16)) {
        self.send_take_row(from, 0, 0);
    }

    /// Takes `amount` of `item_id` out of one; item 0 = all that fits.
    pub fn send_take_row(&mut self, (kind, id): (ContainerKind, u16), item_id: i32, amount: i32) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        self.send_kind(PacketKind::ContainerMove {
            kind,
            id: u32::from(id),
            put: false,
            item_id,
            amount,
            wear: 0,
        });
    }

    pub fn send_player_sex(&mut self, sex_male: bool) {
        self.send_world_op(OP_SYNC_PLAYER_SEX, 0, u8::from(sex_male), 0, Vec3::ZERO);
    }

    pub fn send_learn_drawing(&mut self, drawing_id: i32) {
        if drawing_id > 0 {
            self.send_world_op(OP_LEARN_DRAWING, drawing_id as u32, 0, 0, Vec3::ZERO);
        }
    }

    pub fn send_bag_action(&mut self, item_id: i32, action: BagAction, qty: u8) {
        if item_id > 0 {
            self.send_world_op(OP_BAG_ACTION, item_id as u32, action as u8, qty, Vec3::ZERO);
        }
    }

    /// `nodes` as the server has them: with their HPs, and with the super ores.
    pub fn nodes_as_served<'a>(
        &self,
        nodes: impl Iterator<Item = &'a ReplicatedResourceNode>,
    ) -> Vec<ReplicatedResourceNode> {
        let mut served = crate::world_physics::with_hps(nodes, &self.damaged_node_hps);
        // The plain node of a super ore is down under the same id, and a lookup by id must
        // not meet it first.
        served.retain(|node| !self.super_ores.contains_key(&node.id));
        served.extend(self.super_ores.values().cloned());
        served
    }

    pub fn drain_net_effects(&mut self) -> Vec<NetEffectBroadcast> {
        std::mem::take(&mut self.incoming_effects)
    }

    pub fn drain_net_sounds(&mut self) -> Vec<NetSoundBroadcast> {
        std::mem::take(&mut self.incoming_sounds)
    }

    pub fn send_chat(&mut self, channel: u8, text: &str) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        let clean = clamp_utf8(text.trim(), 192);
        if clean.is_empty() {
            return;
        }
        self.send_kind(PacketKind::ChatMessage {
            channel,
            sender_id: self.local_player_id.unwrap_or(0),
            sender_name: String::new(),
            text: clean,
        });
    }

    pub fn send_lobby_op(&mut self, op: u8, target_id: i32, param: i32, text: &str) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        self.send_kind(PacketKind::LobbySyncRequest {
            op,
            target_id,
            param,
            text: clamp_utf8(text.trim(), 240),
        });
    }

    /// Starts an authoritative local BattleServer (when `srv.is_loopback_host()` and
    /// `BEVY_EXTERNAL_BS` is unset and no external server holds `srv.port`) or resolves
    /// `srv.gate_url:srv.port`, then connects this client UDP socket and sends `Hello`.
    pub fn connect_to_server_entry(
        &mut self,
        commands: &mut Commands,
        srv: &ServerEntry,
        client_version: &str,
        account_name: &str,
        desired_lang: i32,
    ) -> Result<(), String> {
        let target_addr = if srv.is_loopback_host()
            && std::env::var_os("BEVY_EXTERNAL_BS").is_none()
            && !loopback_udp_port_in_use(srv.port)
        {
            let mut server = NetServerHandle::bind("127.0.0.1:0", &srv.name)?;
            server.world.storage_server_id = srv.id;
            let addr = server.local_addr();
            commands.insert_resource(server);
            addr
        } else {
            commands.remove_resource::<NetServerHandle>();
            let mut addrs = (srv.gate_url.as_str(), srv.port)
                .to_socket_addrs()
                .map_err(|e| format!("Cannot reach `{}:{}` ({e}).", srv.gate_url, srv.port))?;
            addrs
                .next()
                .ok_or_else(|| format!("Resolved 0 addresses for {}:{}", srv.gate_url, srv.port))?
        };
        self.server_name = srv.name.clone();
        // A server entry carries no handoff, so none of an earlier join applies.
        self.active_handoff = None;
        self.pending_handoff_login = None;
        if let Err(err) = self.connect(target_addr, client_version, account_name, desired_lang) {
            self.phase = ClientLinkPhase::Failed(err.clone());
            return Err(err);
        }
        Ok(())
    }

    /// Connects directly into an authoritative BattleServer using a GS-issued [`GsToBsHandoffDto`].
    /// `role_server_id` is the server of the player's role: a local session on the base map keeps
    /// its save under it, so that there is one base per role [inferred].
    pub fn connect_to_bs_handoff(
        &mut self,
        commands: &mut Commands,
        handoff: &GsToBsHandoffDto,
        configs: &GameConfigs,
        client_version: &str,
        desired_lang: i32,
        role_server_id: Option<u32>,
    ) -> Result<(), String> {
        let rules = BattleModeRules::from_mode(i32::from(handoff.game_mode), Some(configs));
        let bs_name = format!(
            "BS-{} {}",
            handoff.bs_id,
            super::gs::short_mode_label(handoff.game_mode)
        );
        let is_loopback = matches!(handoff.bs_ip.as_str(), "127.0.0.1" | "localhost" | "::1");
        let target_addr = if is_loopback
            && std::env::var_os("BEVY_EXTERNAL_BS").is_none()
            && !loopback_udp_port_in_use(handoff.bs_port)
        {
            let mut server = NetServerHandle::bind_for_map(
                "127.0.0.1:0",
                &bs_name,
                i32::from(handoff.map_id),
            )?;
            server.world.storage_server_id = role_server_id
                .filter(|_| i32::from(handoff.map_id) == BASE_MAP_ID)
                .unwrap_or(handoff.bs_id);
            server
                .world
                .configure_battle_session(i32::from(handoff.map_id), rules);
            let addr = server.local_addr();
            commands.insert_resource(server);
            addr
        } else {
            commands.remove_resource::<NetServerHandle>();
            let mut addrs = (handoff.bs_ip.as_str(), handoff.bs_port)
                .to_socket_addrs()
                .map_err(|e| {
                    format!(
                        "Cannot reach BattleServer `{}:{}` ({e}).",
                        handoff.bs_ip, handoff.bs_port
                    )
                })?;
            addrs.next().ok_or_else(|| {
                format!(
                    "Resolved 0 addresses for BS {}:{}",
                    handoff.bs_ip, handoff.bs_port
                )
            })?
        };
        self.active_rules = rules;
        self.active_handoff = Some(handoff.clone());
        self.pending_handoff_login = Some(handoff.clone());
        self.server_name = bs_name;
        if let Err(err) =
            self.connect(target_addr, client_version, &handoff.account_name, desired_lang)
        {
            self.phase = ClientLinkPhase::Failed(err.clone());
            return Err(err);
        }
        self.send_kind(PacketKind::BsSessionLogin(handoff.clone()));
        Ok(())
    }

    pub fn send_input(&mut self, move_xz: [f32; 2], yaw: f32, buttons: u16, held_item_id: u16) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        let tick = self.server_tick;
        self.send_kind(PacketKind::InputCmd {
            tick,
            move_xz,
            yaw,
            buttons,
            held_item_id,
        });
    }

    pub fn send_craft_request(
        &mut self,
        drawing_id: i32,
        create_num: i32,
        facility_id: i64,
    ) -> Result<u32, String> {
        if self.phase != ClientLinkPhase::Connected {
            return Err("Connect before requesting production".to_owned());
        }
        if drawing_id <= 0 || create_num <= 0 {
            return Err("Choose a recipe and a positive quantity".to_owned());
        }
        if self.pending_crafts.len() >= 128 {
            return Err("Waiting for production acknowledgments".to_owned());
        }
        self.craft_request_seq = self.craft_request_seq.wrapping_add(1);
        let request_id = self.craft_request_seq;
        let packet = PacketKind::CraftRequest {
            request_id,
            drawing_id,
            create_num,
            near_building_instance_id: facility_id,
        };
        self.pending_crafts
            .insert(request_id, (packet.clone(), self.elapsed_ms()));
        self.send_kind(packet);
        self.craft_status = "Sending production request".to_owned();
        Ok(request_id)
    }

    /// Whether this connection has had its first whole inventory, so that a
    /// later count above an earlier one is something gained.
    pub fn inventory_synced(&self) -> bool {
        self.inventory_assembler.committed_revision().is_some()
    }

    /// Stands a bag in for the server's, for scenarios and tests that have no
    /// server.
    pub fn put_inventory(&mut self, counts: BTreeMap<i32, i32>) {
        if !self.inventory_synced() {
            let _ = self.inventory_assembler.receive(0, 0, 1, Vec::new());
        }
        self.inventory = counts;
        self.apply_inventory_projection();
    }

    fn apply_inventory_projection(&mut self) {
        let amount = |id| self.inventory.get(&id).copied().unwrap_or(0);
        self.wood = amount(WOOD_ITEM_ID) as u32;
        self.stone = amount(STONE_ITEM_ID) as u32;
        self.iron = amount(IRON_ITEM_ID) as u32;
        self.fiber = amount(CLOTH_ITEM_ID) as u32;
        self.ammo = amount(RIFLE_AMMO_ITEM_ID).min(i32::from(u16::MAX)) as u16;
        self.bandages = amount(BANDAGE_ITEM_ID).min(i32::from(u16::MAX)) as u16;
    }

    pub fn local_player_state(&self) -> Option<&NetPlayerState> {
        self.local_player_id
            .and_then(|id| self.visible_peers.get(&id))
    }

    /// Drains pending UDP packets cleanly without blocking and refreshes RTT pings periodically.
    pub fn poll_receive(&mut self, account_name: &str, client_version: &str, desired_lang: i32) {
        let Some(ref sock) = self.socket else {
            return;
        };
        let now_ms = self.elapsed_ms();
        let mut buf = [0_u8; 2048];
        let mut received = Vec::new();
        while let Ok((len, src)) = sock.recv_from(&mut buf) {
            if Some(src) != self.target_addr {
                continue;
            }
            if let Ok(env) = decode_packet(&buf[..len]) {
                received.push(env);
            }
        }

        if !received.is_empty() {
            self.last_reply_ms = now_ms;
        }
        for env in received {
            match env.kind {
                PacketKind::Welcome {
                    player_id,
                    tick,
                    max_players,
                    active_players,
                    server_name,
                } => {
                    self.phase = ClientLinkPhase::Connected;
                    self.local_player_id = Some(player_id);
                    self.server_tick = tick;
                    self.total_online = active_players;
                    self.server_name = server_name.clone();
                    self.last_status = format!(
                        "Connected to `{server_name}` as slot #{player_id} ({active_players}/{max_players})"
                    );
                    if let Some(handoff) = self.pending_handoff_login.take() {
                        self.send_kind(PacketKind::BsSessionLogin(handoff));
                    }
                }
                PacketKind::Reject { reason } => {
                    self.phase = ClientLinkPhase::Failed(reason.clone());
                    self.last_status = format!("Rejected: {reason}");
                }
                PacketKind::Pong {
                    client_time_ms,
                    server_tick,
                    online_count,
                } => {
                    self.rtt_ms = now_ms.saturating_sub(client_time_ms) as f32;
                    if super::inventory::revision_is_newer(server_tick, self.server_tick) {
                        self.server_tick = server_tick;
                    }
                    self.total_online = online_count;
                }
                PacketKind::WorldSnapshot {
                    server_tick,
                    total_online,
                    peers,
                } => {
                    if !accept_sequence(&mut self.pose_tick, server_tick) { continue; }
                    if super::inventory::revision_is_newer(server_tick, self.server_tick) {
                        self.server_tick = server_tick;
                    }
                    self.total_online = total_online;
                    self.visible_peers.clear();
                    for peer in peers {
                        self.visible_peers.insert(peer.player_id, peer);
                    }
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
                    if self.world_sync_seq.is_some_and(|last| !super::inventory::revision_is_newer(env.seq, last)) {
                        continue;
                    }
                    if world_rev != self.world_rev
                        && !super::inventory::revision_is_newer(world_rev, self.world_rev)
                    {
                        continue;
                    }
                    self.world_rev = world_rev;
                    self.hp = hp;
                    self.wood = wood;
                    self.stone = stone;
                    self.iron = iron;
                    self.fiber = fiber;
                    self.ammo = ammo;
                    self.bandages = bandages;
                    if self
                        .inventory_assembler
                        .committed_revision()
                        .is_some_and(|revision| {
                            !super::inventory::revision_is_newer(world_rev, revision)
                        })
                    {
                        self.apply_inventory_projection();
                    }
                    self.base_power_pct = base_power_pct;
                    self.damaged_node_hps.clear();
                    self.damaged_node_hps
                        .extend(self.destroyed_nodes.values().flat_map(|(_, ids)| ids).map(|&id| (id, 0)));
                    for n in nodes {
                        self.damaged_node_hps.insert(n.id, n.hp);
                    }
                    let tables = GameTables::shared();
                    self.loot_drops.clear();
                    for dto in drops {
                        self.loot_drops.insert(
                            dto.id,
                            ReplicatedLootDrop {
                                id: dto.id,
                                kind: LootDropKind::from_u8(dto.kind),
                                pos: Vec3::from_array(dto.pos),
                                stacks: Vec::new(),
                                table_id: 0,
                                unlock_secs: f32::from(dto.unlock_secs),
                                discarded: false,
                                box_pile: false,
                                ttl_secs: 0.0,
                                owner: None,
                            },
                        );
                    }
                    self.vehicles.clear();
                    self.world_sync_seq = Some(env.seq);
                    for dto in vehicles {
                        let pos = Vec3::from_array(dto.pos);
                        let Some(spawned) = crate::world_physics::ReplicatedVehicle::spawn(
                            &tables, dto.id, dto.cfg_id, pos, dto.yaw(),
                        ) else {
                            continue;
                        };
                        self.vehicles.insert(
                            dto.id,
                            crate::world_physics::ReplicatedVehicle {
                                attitude: crate::world_physics::VehicleAttitude::unpack(dto.attitude),
                                velocity: Vec3::from_array(dto.velocity_half_mps.map(|component| f32::from(component) * 0.5)),
                                hp: dto.hp,
                                max_hp: dto.max_hp,
                                fuel: f32::from(dto.fuel_pct) * spawned.max_fuel / 100.0,
                                driver_id: dto.driver_id,
                                ..spawned
                            },
                        );
                    }
                }
                PacketKind::StructureSync { page, structures } => {
                    if self.structure_pages.receive(env.seq, page, structures, &mut self.structures) {
                        self.structures_rev = self.structures_rev.wrapping_add(1);
                    }
                }
                PacketKind::PeerInfo { rows } => {
                    if self.peer_info_seq.is_none_or(|last| super::inventory::revision_is_newer(env.seq, last)) {
                        self.peer_info_seq = Some(env.seq);
                        self.peer_info = rows.into_iter().map(|row| (row.player_id, row)).collect();
                    }
                }
                PacketKind::NodesDestroyed { page, bits } => {
                    let known = self.destroyed_nodes.get(&page);
                    if known.is_some_and(|&(last, _)| !super::inventory::revision_is_newer(env.seq, last)) {
                        continue;
                    }
                    for id in known.iter().flat_map(|(_, ids)| ids) {
                        if self.damaged_node_hps.get(id) == Some(&0) {
                            self.damaged_node_hps.remove(id);
                        }
                    }
                    let ids: Vec<u16> = node_ids(page, &bits).collect();
                    self.damaged_node_hps.extend(ids.iter().map(|&id| (id, 0)));
                    self.destroyed_nodes.insert(page, (env.seq, ids));
                }
                PacketKind::FieldSync { batch, page, pages, rows } => {
                    if let Some(rows) = self.field_assembler.receive(batch, page, pages, rows) {
                        self.super_ores = rows.iter().filter_map(super_ore_node).map(|node| (node.id, node)).collect();
                        self.plants = rows
                            .iter()
                            .filter(|row| crate::sim::planting::is_crop_row(row.part_id))
                            .map(|row| {
                                let plant = crate::sim::planting::ReplicatedPlant {
                                    id: row.id,
                                    owner_id: row.owner_id,
                                    row: row.part_id,
                                    pos: Vec3::from_array(row.pos),
                                    grow_secs: row.store,
                                };
                                (row.id, plant)
                            })
                            .collect();
                    }
                }
                PacketKind::Notice { code, arg } => self.notice = Some((code, arg)),
                PacketKind::DeathInfo(info) => match &mut self.death {
                    Some(death) if info.page > 0 => death.lost.extend(info.lost),
                    _ => self.death = Some(info),
                },
                PacketKind::CombatEvents { kills, .. } => {
                    self.kills.extend(kills);
                    let over = self.kills.len().saturating_sub(16);
                    self.kills.drain(..over);
                }
                PacketKind::ContainerSync { kind: Some(kind @ (ContainerKind::Drop | ContainerKind::Body)), id, rows, .. } => {
                    self.container = Some(((kind, id), rows));
                }
                PacketKind::ContainerSync { kind: None, id, .. } => {
                    if self.container.as_ref().is_some_and(|((_, open), _)| *open == id) {
                        self.container = None;
                    }
                }
                PacketKind::ProgressSync(progress) => {
                    if self.progress_seq.is_some_and(|last| !super::inventory::revision_is_newer(env.seq, last)) {
                        continue;
                    }
                    self.progress_seq = Some(env.seq);
                    self.progress = Some(progress);
                    self.progress_unread = true;
                }
                PacketKind::EnemySync { world_rev, enemies } => {
                    if self.enemy_sync_seq.is_some_and(|last| !super::inventory::revision_is_newer(env.seq, last)) {
                        continue;
                    }
                    if world_rev != self.world_rev
                        && !super::inventory::revision_is_newer(world_rev, self.world_rev)
                    {
                        continue;
                    }
                    self.enemy_sync_seq = Some(env.seq);
                    let tables = GameTables::shared();
                    self.enemies.clear();
                    for dto in enemies {
                        let monster = MonsterRef { table: dto.table, id: dto.cfg_id };
                        let pos = Vec3::from_array(dto.pos);
                        let Some(mut enemy) = ReplicatedEnemy::spawn(&tables, dto.id, monster, pos, dto.yaw)
                        else {
                            continue;
                        };
                        enemy.is_moving = (dto.flags & NetEnemyDto::FLAG_MOVING) != 0;
                        enemy.is_attacking = (dto.flags & NetEnemyDto::FLAG_ATTACKING) != 0;
                        enemy.smoke = (dto.flags & NetEnemyDto::FLAG_SMOKE) != 0;
                        enemy.burning = (dto.flags & NetEnemyDto::FLAG_BURNING) != 0;
                        enemy.crashed = (dto.flags & NetEnemyDto::FLAG_CRASHED) != 0;
                        enemy.rocket_salvo = (dto.flags & NetEnemyDto::FLAG_ROCKET_SALVO) != 0;
                        enemy.machine_gun_salvo = (dto.flags & NetEnemyDto::FLAG_MACHINE_GUN) != 0;
                        enemy.hp = dto.hp;
                        enemy.max_hp = dto.max_hp;
                        self.enemies.insert(dto.id, enemy);
                    }
                }
                PacketKind::InventorySnapshot {
                    revision,
                    page_index,
                    page_count,
                    items,
                } => {
                    if let Some(counts) = self
                        .inventory_assembler
                        .receive(revision, page_index, page_count, items)
                    {
                        self.inventory = counts;
                        self.apply_inventory_projection();
                    }
                }
                PacketKind::CraftStateSync { server_tick, queue } => {
                    if self
                        .last_craft_tick
                        .is_none_or(|tick| super::inventory::revision_is_newer(server_tick, tick))
                    {
                        self.last_craft_tick = Some(server_tick);
                        self.craft_queue = queue;
                    }
                }
                PacketKind::CraftResult {
                    request_id,
                    accepted: _,
                    reason,
                } if self.pending_crafts.remove(&request_id).is_some() => {
                    self.craft_status = reason;
                }
                PacketKind::ChatMessage {
                    channel,
                    sender_id,
                    sender_name,
                    text,
                } => {
                    self.chat_messages
                        .push((channel, sender_id, sender_name, text));
                    if self.chat_messages.len() > 64 {
                        let drain = self.chat_messages.len() - 64;
                        self.chat_messages.drain(..drain);
                    }
                }
                PacketKind::LobbySyncResponse {
                    op,
                    target_id,
                    accepted,
                    message,
                    ..
                } => {
                    self.last_lobby_response = Some((op, target_id, accepted, message));
                }
                PacketKind::BattleEvents {
                    status,
                    effects,
                    sounds,
                    peer_sexes,
                    structure_skins,
                    ..
                } => {
                    self.battle_status = status;
                    self.incoming_effects.extend(effects);
                    self.incoming_sounds.extend(sounds);
                    for ps in peer_sexes {
                        self.peer_sex_male.insert(ps.player_id, ps.sex_male);
                    }
                    for (sid, skin_id) in structure_skins {
                        self.structure_skins.insert(sid, skin_id);
                    }
                }
                _ => {}
            }
        }

        let retries: Vec<_> = self
            .pending_crafts
            .values_mut()
            .filter_map(|(packet, sent_ms)| {
                if now_ms.saturating_sub(*sent_ms) >= 250 {
                    *sent_ms = now_ms;
                    Some(packet.clone())
                } else {
                    None
                }
            })
            .collect();
        for packet in retries {
            self.send_kind(packet);
        }

        // A server of another protocol version may stay silent. [designed]
        if self.phase == ClientLinkPhase::Connecting
            && now_ms.saturating_sub(self.last_reply_ms) >= CONNECT_TIMEOUT_MS
        {
            let reason = "no reply from the server".to_owned();
            self.last_status = format!("Connection failed: {reason}");
            self.phase = ClientLinkPhase::Failed(reason);
        }

        if self.phase == ClientLinkPhase::Connecting
            && now_ms.saturating_sub(self.last_hello_ms) >= 250
        {
            self.last_hello_ms = now_ms;
            self.send_kind(PacketKind::Hello {
                client_version: client_version.to_owned(),
                account_name: account_name.to_owned(),
                desired_lang,
            });
        } else if self.phase == ClientLinkPhase::Connected
            && now_ms.saturating_sub(self.last_ping_ms) >= 500
        {
            self.last_ping_ms = now_ms;
            self.send_kind(PacketKind::Ping {
                client_time_ms: now_ms,
            });
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    pub(crate) fn send_kind(&mut self, kind: PacketKind) {
        let (Some(sock), Some(addr)) = (&self.socket, self.target_addr) else {
            return;
        };
        self.seq = self.seq.wrapping_add(1);
        let bytes = encode_packet(&PacketEnvelope {
            seq: self.seq,
            kind,
        });
        let _ = sock.send_to(&bytes, addr);
    }
}

fn loopback_udp_port_in_use(port: u16) -> bool {
    #[cfg(test)]
    {
        let _ = port;
        false
    }
    #[cfg(not(test))]
    {
        port > 0 && UdpSocket::bind(("127.0.0.1", port)).is_err()
    }
}

/// Standalone headless BattleServer runner configured for a specific `cfg.ZhanJuCfg.json` mode.
pub fn run_headless_bs(bind_addr: &str, mode_id: i32, configs: &GameConfigs) {
    let default_map = if mode_id == 9 {
        BASE_MAP_ID
    } else {
        1
    };
    run_headless_bs_for_map(bind_addr, mode_id, default_map, configs);
}

/// Standalone headless BattleServer runner configured for an explicit `(mode_id, map_id)` pair.
pub fn run_headless_bs_for_map(
    bind_addr: &str,
    mode_id: i32,
    map_id: i32,
    configs: &GameConfigs,
) {
    let spec = map_world_spec(map_id);
    let rules = BattleModeRules::from_mode(mode_id, Some(configs));
    let mut server = match NetServerHandle::bind_for_map(
        bind_addr,
        format!(
            "BattleServer {} ({} - {})",
            mode_id,
            super::gs::short_mode_label(mode_id as u8),
            spec.name_en
        ),
        spec.map_id,
    ) {
        Ok(s) => {
            eprintln!(
                "[BS] BattleServer listening on {} [map={} ({}) | {}]",
                s.local_addr(),
                spec.map_id,
                spec.name_en,
                rules.hud_summary()
            );
            info!(
                "Headless BattleServer listening on {} [map={} ({}) | {}]",
                s.local_addr(),
                spec.map_id,
                spec.name_en,
                rules.hud_summary()
            );
            s
        }
        Err(err) => {
            eprintln!("[BS] Failed to start BattleServer on {bind_addr}: {err}");
            error!("{err}");
            return;
        }
    };
    server.world.configure_battle_session(spec.map_id, rules);

    App::new()
        .add_plugins(
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
                1.0 / TICK_HZ,
            ))),
        )
        .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
        .insert_resource(server)
        .add_systems(FixedUpdate, step_embedded_server_system)
        .run();
}

/// Standalone headless server runner using Pure Bevy `MinimalPlugins` + `FixedUpdate`.
pub fn run_headless_server(bind_addr: &str) {
    let server = match NetServerHandle::bind(bind_addr, "BevyZero Dedicated 100P") {
        Ok(s) => {
            eprintln!(
                "[SERVER] Dedicated 100-player UDP server listening on {}",
                s.local_addr()
            );
            info!(
                "Headless 100-player UDP server listening on {}",
                s.local_addr()
            );
            s
        }
        Err(err) => {
            eprintln!("[SERVER] Failed to start dedicated server on {bind_addr}: {err}");
            error!("{err}");
            return;
        }
    };

    App::new()
        .add_plugins(
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
                1.0 / TICK_HZ,
            ))),
        )
        .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
        .insert_resource(server)
        .add_systems(FixedUpdate, step_embedded_server_system)
        .run();
}

/// Authoritative server `FixedUpdate` system shared by loopback listen-host and dedicated server.
pub fn step_embedded_server_system(
    time: Res<Time<Fixed>>,
    server_opt: Option<ResMut<NetServerHandle>>,
) {
    if let Some(mut server) = server_opt {
        server.poll_and_step(time.delta_secs());
    }
}

/// The maximum HP of a player with this physique talent; 100 without a handoff.
fn max_hp_for_physique(level: u8) -> u16 {
    100_u16.saturating_add(u16::from(level.saturating_sub(1)) * 10)
}

fn clamp_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// The super ore that a row of `FieldSync` stands for, if it is one: its id is
/// the node's and its part id the `cfg.MineCfg` row.
fn super_ore_node(dto: &super::protocol::NetStructureDto) -> Option<ReplicatedResourceNode> {
    let kind = crate::world_physics::ResourceNodeKind::SuperOre(u16::try_from(dto.part_id).ok()?);
    if kind.base_ore().super_ore() != Some(kind) {
        return None;
    }
    Some(ReplicatedResourceNode {
        id: u16::try_from(dto.id).ok()?,
        kind,
        pos: Vec3::from_array(dto.pos),
        yaw: f32::from(dto.yaw_deg).to_radians(),
        hp: hp_from_u32(dto.hp),
        max_hp: hp_from_u32(dto.max_hp),
        respawn_secs: 0.0,
    })
}

#[cfg(test)]
impl ServerWorld {
    /// Brings out a jeep, a tank and a gunship ten metres apart, for the tests of vehicles: a
    /// new world has none on land.
    pub(crate) fn park_test_vehicles(&mut self) {
        use crate::world_physics::VehicleKind;
        for (i, kind) in [VehicleKind::OffroadJeep, VehicleKind::ArmoredTank, VehicleKind::GunshipHeli].into_iter().enumerate() {
            self.gm_spawn_vehicle(kind.vehicle_cfg_id());
            let vehicle = self.vehicles.last_mut().expect("the row has a model");
            vehicle.pos.x += 10.0 * i as f32;
            vehicle.pos.y = self.terrain.ground_y(vehicle.pos.x, vehicle.pos.z).max(self.terrain.sea_level_y + 0.35);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::{BASE_SPOT, BEGINNER_ISLAND_MAP_ID, STEPS_FROM_CENTRE};
    use crate::monster_controller::monster_hp;
    use crate::sim::building::part_hp;
    use crate::sim::{DamageKind, DamageSource};
    use crate::sim::ids::{
        HELICOPTER_MONSTER_TABLE, MONSTER_TABLE, PORT_BOSS_MONSTER_TABLE, TANK_MONSTER_TABLE,
        monster_ref,
    };

    fn accepted(kind: PacketKind) -> bool {
        let PacketKind::CraftResult { accepted, .. } = kind else {
            panic!("production result");
        };
        accepted
    }

    fn world_with_player() -> (ServerWorld, SocketAddr, u16) {
        let mut world = ServerWorld::new("Native production test");
        let address = "127.0.0.1:31042".parse().unwrap();
        let player_id = world
            .accept_or_reject_client(address, "Account_A".to_owned())
            .unwrap();
        (world, address, player_id)
    }

    #[test]
    fn patrolling_bosses_leave_a_player_at_the_spawn_or_respawn_ring_alone_on_every_installed_map() {
        use crate::world_physics::{INSTALLED_PLAYABLE_MAP_IDS, is_installed_playable_map};
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            // As a server that switches maps does.
            let (mut world, _, pid) = world_with_player();
            world.configure_battle_session(map_id, BattleModeRules::default());
            world.enemies.retain(|enemy| enemy.kind.is_world_boss());
            let hub = world.terrain.spawn_xz;
            let player = world.players[&pid].clone();
            for step in 1..16_u16 {
                let angle = f32::from(step) * std::f32::consts::TAU / 16.0;
                let (mut other, id) = (player.clone(), pid + step);
                let radius = if step % 2 == 0 { 14.0 } else { crate::sim::MAX_RESPAWN_RADIUS };
                let at = hub + Vec2::from_angle(angle) * radius;
                other.pos = Vec3::new(at.x, world.terrain.ground_y(at.x, at.y), at.y);
                other.player_id = id;
                world.players.insert(id, other);
            }
            // Longer than the slowest patrol circle takes.
            for tick in 0..30 * TICK_HZ as u32 {
                world.step_enemies(1.0 / TICK_HZ as f32, tick as f32 / TICK_HZ as f32);
                assert!(
                    world.players.values().all(|p| p.hp == 100),
                    "map {map_id}: hit after {tick} ticks"
                );
            }
        }
    }

    #[test]
    fn swim_capture_finds_deep_water_on_the_boatless_default_map() {
        let (mut world, _, pid) = world_with_player();
        assert!(!world.vehicles.iter().any(|vehicle| vehicle.kind.is_watercraft()));
        let position = world.place_swim_capture_player(pid).expect("map 1 has deep water");
        let surface = world.terrain.water_surface_y(position.xz());
        assert!(surface - world.terrain.seafloor_y(position.x, position.z) > 2.5);
        assert_eq!(world.players[&pid].pos, position);
    }

    #[test]
    fn every_server_grant_path_refuses_an_account_item() {
        use crate::world_physics::{LootDropKind, ReplicatedLootDrop};
        let (mut world, address, pid) = world_with_player();
        let before = world.players[&pid].inventory.clone();
        let account: Vec<i32> = world
            .craft_catalog
            .items
            .keys()
            .copied()
            .filter(|&id| world.craft_catalog.is_account_item(id))
            .collect();
        assert!(account.len() > 13_000);
        // The GM's grant.
        for &id in &account {
            world.gm_grant_local_item(id, 1);
        }
        // The grant that gathering, kills, wrecks, electricity and refunds use.
        let player = world.players.get_mut(&pid).unwrap();
        for &id in &account {
            player.grant(&world.craft_catalog, &[(id, 1)]);
        }
        assert_eq!(player.inventory, before);
        // Picking a stack up: it stays on the ground.
        let pos = player.pos;
        world.loot_drops = vec![ReplicatedLootDrop {
            id: 100,
            kind: LootDropKind::DropSack,
            pos,
            stacks: vec![(31101, 1)],
            table_id: 0,
            unlock_secs: 0.0,
            discarded: true,
            box_pile: false,
            ttl_secs: 240.0,
            owner: None,
        }];
        world.take_from_container(&address, ContainerKind::Drop, 100, 0, 0);
        assert_eq!(world.loot_drops.len(), 1);
        assert_eq!(world.players[&pid].inventory, before);
        // Finished production, were a recipe ever to make one.
        let drawing = world.craft_catalog.drawings.get_mut(&57100).unwrap();
        drawing.target_item_id = 31101;
        let player = world.players.get_mut(&pid).unwrap();
        player.craft_queue.entries.push_back(crate::crafting::CraftQueueEntry {
            drawing_id: 57100,
            remaining_count: 1,
            remaining_seconds: 1.0,
            batch_seconds: 1.0,
            facility_id: -1,
        });
        world.step_sim(2.0);
        assert_eq!(world.players[&pid].inventory, before);
        assert_eq!(world.players[&pid].craft_queue.entries.len(), 1);
    }

    #[test]
    fn every_server_producer_is_admitted_to_the_battle_bag() {
        let (world, ..) = world_with_player();
        let catalog = &world.craft_catalog;
        // The starter bag, which panics on a refused row.
        let starter = initial_inventory(catalog);
        let mut produced: Vec<i32> = starter.counts().keys().copied().collect();
        // Every item a box table may give.
        let tables = GameTables::shared();
        for table_id in crate::world_physics::LOOT_BOXES.map(|spec| spec.drop_id) {
            let table = tables.drop_items.iter().find(|table| table.id == table_id).unwrap();
            produced.extend(table.fix_drops.iter().map(|fix| fix.id));
            for entry in &table.detail_ids {
                let detail = tables.drop_details.iter().find(|detail| detail.id == entry.drop_detail_id);
                produced.extend(detail.unwrap().sub_items.iter().map(|sub| sub.value));
            }
        }
        produced.retain(|id| !crate::sim::loot::NEVER_DROPPED_IDS.contains(id));
        // Gathering, generated sacks, kills, wrecks and electricity.
        produced.extend([
            WOOD_ITEM_ID,
            CLOTH_ITEM_ID,
            STONE_ITEM_ID,
            IRON_ITEM_ID,
            crate::sim::IRON_ORE_ITEM_ID,
            RIFLE_AMMO_ITEM_ID,
            BANDAGE_ITEM_ID,
        ]);
        // What demolishing and picking up a building give back.
        for kind in BuildPieceKind::ALL {
            produced.extend(crate::sim::building::place_cost(&world.tables, kind, 1).map(|cost| cost.0));
        }
        // Production. A drawing whose product is an account item is refused at the queue.
        let drawings = catalog.drawings.values().filter(|drawing| !catalog.makes_account_item(drawing));
        produced.extend(drawings.map(|drawing| drawing.target_item_id));
        for id in produced {
            let mut bag = ItemInventory::default();
            assert_eq!(bag.add(catalog, id, 1), Ok(()), "item {id}");
        }
    }

    #[test]
    fn discarded_stacks_come_back_exactly_on_pickup() {
        let (mut world, address, pid) = world_with_player();
        let gun = crate::bag_mgr::STARTER_HAND_ITEMS[0];
        for (item_id, num) in [(gun, 1_u8), (WOOD_ITEM_ID, 10), (STARTER_HIDE_HELMET_ID, 1)] {
            let player = world.players.get_mut(&pid).unwrap();
            player.grant(&world.craft_catalog, &[(item_id, i32::from(num))]);
            let before = player.inventory.clone();
            world.apply_world_op(&address, OP_BAG_ACTION, item_id as u32, BagAction::Discard as u8, num, [0.0; 3]);
            assert_eq!(world.players[&pid].inventory.amount(item_id), before.amount(item_id) - i32::from(num));
            let drop = world.loot_drops.last().unwrap().clone();
            assert!(drop.discarded);
            assert!(drop.stacks.iter().all(|&(id, _)| id == item_id));
            assert_eq!(drop.stacks.iter().map(|&(_, n)| n).sum::<i32>(), i32::from(num));
            world.take_from_container(&address, ContainerKind::Drop, u32::from(drop.id), 0, 0);
            assert_eq!(world.players[&pid].inventory, before, "item {item_id}");
            assert!(world.loot_drops.iter().all(|d| d.id != drop.id));
        }
    }

    #[test]
    fn using_a_medkit_heals_and_drops_nothing() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55102, 1)]);
        player.hp = player.max_hp - 80;
        let (hp, kits) = (player.hp, player.inventory.amount(55102));
        let drops = world.loot_drops.len();
        world.apply_world_op(&address, OP_BAG_ACTION, 55102, BagAction::Use as u8, 1, [0.0; 3]);
        world.step_uses(6.0);
        assert_eq!(world.players[&pid].hp, hp + 65);
        assert_eq!(world.players[&pid].inventory.amount(55102), kits - 1);
        assert_eq!(world.loot_drops.len(), drops);
        // The old quick-slot code must no longer cost the player an item.
        let before = world.players[&pid].inventory.clone();
        world.apply_world_op(&address, OP_BAG_ACTION, 55102, 2, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].inventory, before);
        assert_eq!(world.loot_drops.len(), drops);
    }

    /// Ticks the uses alone for `secs` seconds.
    fn using(world: &mut ServerWorld, secs: f32) {
        for _ in 0..(secs * TICK_HZ as f32).round() as u32 {
            world.step_uses(1.0 / TICK_HZ as f32);
        }
    }

    /// Gives a bandage and a half-dead player who asks to use it.
    fn bandaging(world: &mut ServerWorld, address: &SocketAddr, pid: u16) -> (u16, i32) {
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55101, 1)]);
        player.hp = 40;
        let had = player.inventory.amount(55101);
        world.apply_world_op(address, OP_BAG_ACTION, 55101, BagAction::Use as u8, 1, [0.0; 3]);
        (40, had)
    }

    #[test]
    fn a_bandage_lands_after_4_s_and_is_consumed_then() {
        let (mut world, address, pid) = world_on_flat_ground();
        let free = speed(&mut world, &address, pid, 0, 0);
        let (hp, had) = bandaging(&mut world, &address, pid);
        using(&mut world, 3.9);
        let player = &world.players[&pid];
        assert_eq!((player.hp, player.inventory.amount(55101)), (hp, had));
        assert!(player.using.is_some());
        // Asking again changes nothing.
        world.apply_world_op(&address, OP_BAG_ACTION, 55101, BagAction::Use as u8, 1, [0.0; 3]);
        using(&mut world, 0.1);
        let player = &world.players[&pid];
        assert_eq!((player.hp, player.inventory.amount(55101)), (hp + 20, had - 1));
        assert!(player.using.is_none());
        // The walk is at half meanwhile.
        bandaging(&mut world, &address, pid);
        let slowed = speed(&mut world, &address, pid, BTN_SPRINT, 0);
        assert!((slowed - free * 0.5).abs() < 0.1, "{slowed} {free}");
    }

    #[test]
    fn cancel_keeps_the_item_and_the_hp() {
        use crate::net::protocol::{BTN_JUMP, BTN_PRONE, OP_CANCEL_USE};
        let (mut world, address, pid) = world_on_flat_ground();
        let kept = |world: &ServerWorld, had: i32| {
            let player = &world.players[&pid];
            assert_eq!((player.hp, player.inventory.amount(55101)), (40, had));
            assert!(player.using.is_none());
        };
        // The Cancel button.
        let (_, had) = bandaging(&mut world, &address, pid);
        world.apply_world_op(&address, OP_CANCEL_USE, 0, 0, 0, [0.0; 3]);
        using(&mut world, 5.0);
        kept(&world, had);
        // Jumping, lying down and taking up another thing.
        for (buttons, held) in [(BTN_JUMP, 0), (BTN_PRONE, 0), (0, 52231)] {
            world.apply_input(&address, [0.0; 2], 0.0, 0, 0);
            let (_, had) = bandaging(&mut world, &address, pid);
            world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(52231, 1)]);
            world.apply_input(&address, [0.0; 2], 0.0, buttons, held);
            using(&mut world, 5.0);
            kept(&world, had);
        }
        // Taking the thing itself in hand does not.
        world.apply_input(&address, [0.0; 2], 0.0, 0, 0);
        bandaging(&mut world, &address, pid);
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55101);
        assert!(world.players[&pid].using.is_some());
        // The hands are full: no swing.
        world.resolve_melee(pid, 0, Vec3::Z);
        assert!(world.players[&pid].swings.is_empty());
        // Dying ends it.
        world.respawn(pid, 14.0, 100, true, false);
        assert!(world.players[&pid].using.is_none());
    }

    #[test]
    fn a_roll_moves_12_m_costs_3_hunger_and_waits_15_s() {
        use crate::net::protocol::{BTN_PRONE, NOTICE_ROLL_NO_HUNGER, NOTICE_SKILL_COOLING, OP_ROLL};
        let (mut world, address, pid) = world_on_flat_ground();
        let hz = TICK_HZ as u32;
        let tick = |world: &mut ServerWorld, ticks: u32| {
            for _ in 0..ticks {
                world.apply_input(&address, [0.0; 2], 0.0, BTN_PRONE, 0);
                world.step_sim(1.0 / TICK_HZ as f32);
            }
        };
        // A lying player rolls the way the keys point, and comes up into the roll's crouch.
        world.apply_input(&address, [1.0, 0.0], 0.0, BTN_PRONE, 0);
        let from = world.players[&pid].pos;
        world.apply_world_op(&address, OP_ROLL, 0, 0, 0, [0.0; 3]);
        let player = &world.players[&pid];
        assert_eq!((player.hunger, player.prone, player.crouch), (97.0, false, true));
        tick(&mut world, 1);
        assert!(!world.players[&pid].prone);
        // Halfway it is at 12 m/s, and nothing is swung meanwhile.
        tick(&mut world, hz / 2 - 1);
        assert!((world.players[&pid].pos.x - from.x - 6.0).abs() < 0.05, "{}", world.players[&pid].pos);
        world.resolve_melee(pid, 0, Vec3::Z);
        assert!(world.players[&pid].swings.is_empty());
        tick(&mut world, hz / 2 + 3);
        let player = &world.players[&pid];
        assert!((player.pos.x - from.x - 12.0).abs() < 0.05 && (player.pos.z - from.z).abs() < 0.01, "{}", player.pos);
        assert!(!player.roll.rolling() && player.prone);
        // 15 s from the start to the next one; standing still it goes the way faced.
        world.apply_world_op(&address, OP_ROLL, 0, 0, 0, [0.0; 3]);
        assert_eq!(world.pending_notices.pop(), Some((pid, NOTICE_SKILL_COOLING, 0)));
        tick(&mut world, hz * 14);
        world.pending_notices.clear();
        world.players.get_mut(&pid).unwrap().hunger = 2.0;
        world.apply_world_op(&address, OP_ROLL, 0, 0, 0, [0.0; 3]);
        assert_eq!(world.pending_notices.pop(), Some((pid, NOTICE_ROLL_NO_HUNGER, 3)));
        world.players.get_mut(&pid).unwrap().hunger = 3.0;
        let from = world.players[&pid].pos;
        world.apply_world_op(&address, OP_ROLL, 0, 0, 0, [0.0; 3]);
        tick(&mut world, hz + 1);
        assert!((world.players[&pid].pos.z - from.z - 12.0).abs() < 0.05, "{}", world.players[&pid].pos);
    }

    #[test]
    fn the_first_swing_within_3_s_of_a_roll_hits_15_percent_harder() {
        let mut roll = crate::sim::roll::Roll { boost: crate::sim::roll::BOOST_SECS, ..Default::default() };
        assert_eq!((roll.swing(100), roll.swing(100)), (115, 100));
        let (mut world, _, pid) = world_on_flat_ground();
        world.players.get_mut(&pid).unwrap().roll.boost = crate::sim::roll::BOOST_SECS;
        world.step_rolls(3.0);
        assert_eq!(world.players.get_mut(&pid).unwrap().roll.swing(100), 100);
    }

    /// A player at rest on an endless flat floor, well above the sea.
    fn world_on_flat_ground() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        world.terrain = TerrainColliderGrid::flat_for_tests(FLOOR_Y);
        (world.structures, world.nodes, world.enemies, world.vehicles) = Default::default();
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.velocity, player.grounded) = (Vec3::Y * FLOOR_Y, Vec3::ZERO, true);
        (world, address, pid)
    }
    const FLOOR_Y: f32 = 20.0;

    /// Metres covered in one second at full speed, running forward with `buttons`.
    fn speed(world: &mut ServerWorld, address: &SocketAddr, pid: u16, buttons: u16, held: u16) -> f32 {
        let step = |world: &mut ServerWorld, ticks: u16| {
            for _ in 0..ticks {
                world.apply_input(address, [0.0, 1.0], 0.0, buttons, held);
                world.step_sim(1.0 / TICK_HZ as f32);
            }
        };
        world.players.get_mut(&pid).unwrap().pos = Vec3::Y * FLOOR_Y;
        step(world, 15);
        let from = world.players[&pid].pos;
        step(world, TICK_HZ as u16);
        world.players[&pid].pos.distance(from)
    }

    #[test]
    fn run_and_sprint_cover_5_and_6_3_metres_a_second() {
        use crate::net::protocol::{BTN_AIM, BTN_CROUCH, BTN_PRONE, BTN_SPRINT};
        let (mut world, address, pid) = world_on_flat_ground();
        for (buttons, expected) in [
            (0, 5.0), (BTN_SPRINT, 6.3), (BTN_AIM, 3.5), (BTN_AIM | BTN_SPRINT, 3.5),
            (BTN_CROUCH, 3.4), (BTN_CROUCH | BTN_SPRINT, 5.0), (BTN_PRONE, 1.26), (BTN_PRONE | BTN_SPRINT, 1.26),
        ] {
            let got = speed(&mut world, &address, pid, buttons, 0);
            assert!((got - expected).abs() < 0.02, "buttons {buttons:#x}: {got} m/s, expected {expected}");
        }
    }

    #[test]
    fn sprint_is_6_3_with_any_gun() {
        use crate::net::protocol::{BTN_ATTACK, BTN_CROUCH, BTN_HAS_GUN, BTN_PRONE, BTN_SPRINT};
        let (mut world, address, pid) = world_on_flat_ground();
        const RPG: u16 = 52501; // cfg.GunCfg moveSpeedFactors 0.96
        world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(i32::from(RPG), 1)]);
        for (buttons, expected) in [
            (BTN_SPRINT, 6.3), (0, 4.8), (BTN_CROUCH, 3.4 * 0.96), (BTN_CROUCH | BTN_SPRINT, 4.8),
            (BTN_PRONE, 1.26 * 0.96),
            // Shooting stops a sprint.
            (BTN_SPRINT | BTN_ATTACK, 4.8),
        ] {
            let got = speed(&mut world, &address, pid, buttons | BTN_HAS_GUN, RPG);
            assert!((got - expected).abs() < 0.02, "buttons {buttons:#x}: {got} m/s, expected {expected}");
        }
        // No sprint for one second after a shot.
        world.players.get_mut(&pid).unwrap().last_fire = Some((i32::from(RPG), world.tick));
        for tick in 1..=TICK_HZ as u32 + 1 {
            world.apply_input(&address, [0.0, 1.0], 0.0, BTN_SPRINT | BTN_HAS_GUN, RPG);
            world.step_sim(1.0 / TICK_HZ as f32);
            let running = world.players[&pid].anim_state == PLAYER_ANIM_RUN;
            assert_eq!(running, tick >= TICK_HZ as u32, "tick {tick}");
        }
    }

    #[test]
    fn a_jump_rises_about_1_27_m() {
        use crate::net::protocol::BTN_JUMP;
        let (mut world, address, pid) = world_on_flat_ground();
        world.apply_input(&address, [0.0; 2], 0.0, BTN_JUMP, 0);
        let mut apex = 0.0_f32;
        for _ in 0..TICK_HZ as u32 {
            world.step_sim(1.0 / TICK_HZ as f32);
            apex = apex.max(world.players[&pid].pos.y - FLOOR_Y);
            world.apply_input(&address, [0.0; 2], 0.0, 0, 0);
        }
        assert!((apex - 1.27).abs() < 0.03, "apex {apex}");
        assert!(world.players[&pid].grounded && world.players[&pid].hp == 100);
    }

    #[test]
    fn a_ten_metre_fall_costs_20_hp_with_or_without_armour() {
        let (mut world, _, pid) = world_on_flat_ground();
        let drop_from = |world: &mut ServerWorld, height: f32, max_hp: u16| {
            let player = world.players.get_mut(&pid).unwrap();
            (player.pos, player.velocity, player.grounded) = (Vec3::Y * (FLOOR_Y + height), Vec3::ZERO, false);
            (player.hp, player.max_hp) = (max_hp, max_hp);
            for _ in 0..4 * TICK_HZ as u32 {
                world.step_sim(1.0 / TICK_HZ as f32);
            }
            max_hp - world.players[&pid].hp
        };
        for (height, lost) in [(7.5, 0), (10.0, 20), (16.0, 50), (31.0, 90)] {
            assert_eq!(drop_from(&mut world, height, 100), lost, "{height} m");
        }
        assert_eq!(drop_from(&mut world, 10.0, 200), 20, "it does not grow with the maximum");
        // Water at least 1.3 m deep takes the fall, shallower water does not.
        world.terrain.sea_level_y = FLOOR_Y + 0.5;
        assert_eq!(drop_from(&mut world, 10.0, 100), 20);
        world.terrain.sea_level_y = FLOOR_Y + 1.5;
        for height in [10.0, 31.0] {
            assert_eq!(drop_from(&mut world, height, 100), 0, "{height} m into water");
        }
    }

    #[test]
    fn a_teleport_is_not_a_fall() {
        let (mut world, _, pid) = world_on_flat_ground();
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.grounded) = (Vec3::Y * (FLOOR_Y + 40.0), false);
        world.step_sim(1.0 / TICK_HZ as f32);
        // Something else puts him on the floor, as a respawn or a map switch does.
        world.players.get_mut(&pid).unwrap().pos = Vec3::Y * FLOOR_Y;
        for _ in 0..3 {
            world.step_sim(1.0 / TICK_HZ as f32);
        }
        assert_eq!(world.players[&pid].hp, 100);
    }

    /// A player on dry ground far from anything, on flat terrain whose sea is at `SEA_LEVEL_Y`.
    fn idle_player() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.players.get_mut(&pid).unwrap().pos = Vec3::Y * (world.terrain.sea_level_y + 20.0);
        (world, address, pid)
    }

    /// The needs alone, for `secs` seconds of ticks.
    fn idle(world: &mut ServerWorld, secs: f32) {
        for _ in 0..(secs * TICK_HZ as f32).round() as u32 {
            world.step_needs(1.0 / TICK_HZ as f32);
        }
    }

    #[test]
    fn thirst_drops_one_point_in_20_s() {
        let (mut world, _, pid) = idle_player();
        assert_eq!((world.players[&pid].hunger, world.players[&pid].thirst), (100.0, 100.0));
        idle(&mut world, 20.0);
        let player = &world.players[&pid];
        assert!((player.thirst - 99.0).abs() < 0.01, "{}", player.thirst);
        assert!((player.hunger - (100.0 - 20.0 / 30.0)).abs() < 0.01, "{}", player.hunger);
    }

    #[test]
    fn an_empty_bar_takes_one_hp_in_15_s() {
        let (mut world, _, pid) = idle_player();
        world.players.get_mut(&pid).unwrap().thirst = 0.0;
        idle(&mut world, 14.9);
        assert_eq!(world.players[&pid].hp, 100);
        idle(&mut world, 0.2);
        assert_eq!(world.players[&pid].hp, 99);
        // Both empty take one each.
        world.players.get_mut(&pid).unwrap().hunger = 0.0;
        idle(&mut world, 30.0);
        assert_eq!(world.players[&pid].hp, 95);
    }

    #[test]
    fn drowning_costs_hp() {
        let (mut world, _, pid) = idle_player();
        let deep = Vec3::Y * (world.terrain.sea_level_y - 5.0);
        world.players.get_mut(&pid).unwrap().pos = deep;
        // 100 air at 2.8 a second lasts 35.7 s.
        idle(&mut world, 35.0);
        assert_eq!(world.players[&pid].hp, 100);
        assert!((world.players[&pid].vitals.lung - 2.0).abs() < 0.1, "{}", world.players[&pid].vitals.lung);
        world.players.get_mut(&pid).unwrap().vitals.lung = 0.0;
        idle(&mut world, 1.0);
        assert_eq!(world.players[&pid].hp, 90);
        // At the surface the air comes back and nothing more is lost.
        world.players.get_mut(&pid).unwrap().pos = Vec3::Y * (world.terrain.sea_level_y - 0.5);
        idle(&mut world, 5.1);
        assert_eq!((world.players[&pid].hp, world.players[&pid].vitals.lung), (90, 100.0));
        // One who drowns comes back fed, watered and full of air.
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.vitals.lung, player.hunger, player.thirst) = (deep, 0.0, 12.0, 13.0);
        idle(&mut world, 9.0);
        assert!(world.players[&pid].is_dead());
        world.op_rebirth(pid, 0);
        let player = &world.players[&pid];
        assert_eq!((player.hp, player.vitals.lung, player.hunger, player.thirst), (100, 100.0, 100.0, 100.0));
    }

    #[test]
    fn fresh_water_fills_the_bar_and_sea_water_costs_10() {
        let (mut world, address, pid) = idle_player();
        let surface = world.terrain.sea_level_y;
        let mut drink = |x: f32, y: f32, thirst: f32| {
            let player = world.players.get_mut(&pid).unwrap();
            (player.pos, player.thirst) = (Vec3::new(x, surface + y, 100.0), thirst);
            world.apply_world_op(&address, crate::net::protocol::OP_DRINK, 0, 0, 0, [0.0; 3]);
            world.players[&pid].thirst
        };
        // Map 1: the fresh rectangle reaches 2500 m from the middle.
        assert_eq!(drink(100.0, -1.0, 10.0), 500.0);
        assert_eq!(drink(2600.0, -1.0, 50.0), 40.0);
        assert_eq!(drink(2600.0, -1.0, 4.0), 0.0);
        // Out of the water, and too deep under it, nothing is drunk.
        assert_eq!(drink(100.0, 0.5, 10.0), 10.0);
        assert_eq!(drink(100.0, -3.0, 10.0), 10.0);
        // The base's lake, whose x the original counts the other way.
        let tables = GameTables::shared();
        let base = |x: f32, z: f32| crate::sim::survival::fresh_water(&tables, BASE_MAP_ID, Vec3::new(x, 0.0, z));
        assert!(base(-2000.0, 2000.0));
        assert!(!base(2000.0, 2000.0));
        assert!(!base(BASE_SPOT.x, BASE_SPOT.y));
    }

    #[test]
    fn a_running_furnace_heals_one_hp_a_minute() {
        let (mut world, address, pid) = smelter(1.0);
        let player = world.players.get_mut(&pid).unwrap();
        (player.hp, player.hunger) = (50, 50.0);
        // A cold furnace gives nothing.
        idle(&mut world, 61.0);
        assert_eq!((world.players[&pid].hp, world.players[&pid].vitals.heat), (50, 0));
        assert!(accepted(world.apply_craft_request(&address, 1, 65001, 2, -1)));
        world.players.get_mut(&pid).unwrap().hunger = 50.0;
        idle(&mut world, 59.9);
        assert_eq!((world.players[&pid].hp, world.players[&pid].vitals.heat), (50, 10));
        idle(&mut world, 0.2);
        let player = &world.players[&pid];
        assert_eq!(player.hp, 51);
        assert!((player.hunger - (50.0 - 60.1 / 30.0 + 1.0)).abs() < 0.01, "{}", player.hunger);
        // Nor does it reach past its 8 m.
        world.structures[0].pos += Vec3::X * 8.0;
        idle(&mut world, 61.0);
        assert_eq!((world.players[&pid].hp, world.players[&pid].vitals.heat), (51, 0));
    }

    #[test]
    fn a_running_generator_warms_too() {
        let (mut world, _, pid) = idle_player();
        let at = world.players[&pid].pos + Vec3::X * 2.0;
        world.structures = vec![structure(41, pid, BuildPieceKind::Generator, 1, at)];
        idle(&mut world, 0.1);
        assert_eq!(world.players[&pid].vitals.heat, 0);
        world.structures[0].is_open = true;
        idle(&mut world, 0.1);
        assert_eq!(world.players[&pid].vitals.heat, 10);
    }

    #[test]
    fn hunger_and_thirst_outlast_a_reconnect_and_a_reload() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        (player.hunger, player.thirst) = (320.0, 45.0);
        let saved = world.export_saved_base(pid);
        world.remove_addr(&address);
        let pid = world.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        let needs = |world: &ServerWorld, pid: u16| (world.players[&pid].hunger, world.players[&pid].thirst);
        assert_eq!(needs(&world, pid), (320.0, 45.0));

        let decoded: crate::config::BaseSaveData = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        let mut restored = ServerWorld::new("Needs reload");
        restored.import_saved_base(&decoded).unwrap();
        let pid = restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        assert_eq!(needs(&restored, pid), (320.0, 45.0));
        // A save made before they were kept starts them anew.
        let mut old = serde_json::to_value(&saved).unwrap();
        old["player"].as_object_mut().unwrap().remove("needs");
        let decoded: crate::config::BaseSaveData = serde_json::from_value(old).unwrap();
        let mut restored = ServerWorld::new("Old needs reload");
        restored.import_saved_base(&decoded).unwrap();
        let pid = restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        assert_eq!(needs(&restored, pid), (100.0, 100.0));
    }

    #[test]
    fn gathering_and_shooting_cost_hunger_and_thirst() {
        use crate::sim::gathering::NodeHit;
        let (mut world, _, pid) = world_with_player();
        let needs = |world: &ServerWorld, pid: u16| {
            let player = &world.players[&pid];
            [player.hunger, player.thirst].map(|need| (need * 10.0).round() / 10.0)
        };
        let tree = world.nodes.iter().find(|node| matches!(node.kind, ResourceNodeKind::MapTree(..) | ResourceNodeKind::PineTree));
        let tree = tree.expect("a tree").id;
        world.hit_node(pid, tree, NodeHit::Hand);
        assert_eq!(needs(&world, pid), [99.8, 99.8]);
        // A bullet pays as a shot and not as a swing.
        world.hit_node(pid, tree, NodeHit::Gun);
        assert_eq!(needs(&world, pid), [99.8, 99.8]);

        let (mut world, address, pid) = gunner_world(AKM);
        fire(&mut world, &address, AKM);
        assert_eq!(world.players[&pid].shots.len(), 1);
        assert_eq!(needs(&world, pid), [99.9, 99.9]);
    }

    #[test]
    fn a_supply_without_an_effect_is_not_spent() {
        let (mut world, address, pid) = world_with_player();
        assert!(world.craft_catalog.item(55105).is_some_and(|item| item.can_use));
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55105, 1)]);
        player.hp = 1;
        let before = player.inventory.clone();
        world.apply_world_op(&address, OP_BAG_ACTION, 55105, BagAction::Use as u8, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].inventory, before);
    }

    #[test]
    fn medicine_heals_by_cfg_from_both_paths() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55101, 2), (55102, 1), (55103, 2), (55104, 1)]);
        let bandages = player.inventory.amount(55101);
        let bag = |world: &mut ServerWorld, item: u32| {
            world.apply_world_op(&address, OP_BAG_ACTION, item, BagAction::Use as u8, 1, [0.0; 3]);
            using(world, 8.0);
            world.players[&pid].hp
        };
        let set_hp = |world: &mut ServerWorld, hp: u16, max_hp: u16| {
            let player = world.players.get_mut(&pid).unwrap();
            (player.hp, player.max_hp) = (hp, max_hp);
        };
        // The bandage gives 20 from the quick key and from the bag.
        set_hp(&mut world, 1, 100);
        world.apply_world_op(&address, crate::net::protocol::OP_CONSUME_BANDAGE, 0, 0, 0, [0.0; 3]);
        using(&mut world, 4.0);
        assert_eq!(world.players[&pid].hp, 21);
        assert_eq!(bag(&mut world, 55101), 41);
        assert_eq!(world.players[&pid].inventory.amount(55101), bandages - 2);
        for (item, healed) in [(55102, 66), (55103, 100), (55104, 66)] {
            set_hp(&mut world, 1, 100);
            assert_eq!(bag(&mut world, item), healed, "item {item}");
        }
        // The percentage is of the player's own maximum.
        set_hp(&mut world, 1, 200);
        assert_eq!(bag(&mut world, 55103), 171);
    }

    #[test]
    fn food_changes_hp_hunger_and_water_by_cfg() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55207, 2), (55209, 1), (55212, 1)]);
        let mut eat = |item: u32, hp: u16, hunger: f32, thirst: f32| {
            let player = world.players.get_mut(&pid).unwrap();
            (player.hp, player.hunger, player.thirst) = (hp, hunger, thirst);
            world.apply_world_op(&address, OP_BAG_ACTION, item, BagAction::Use as u8, 1, [0.0; 3]);
            using(&mut world, 3.0);
            let player = &world.players[&pid];
            (player.hp, player.hunger, player.thirst)
        };
        // Meat can: 5 HP, 200 hunger, 10 water; hunger stops at 500.
        assert_eq!(eat(55207, 50, 400.0, 10.0), (55, 500.0, 20.0));
        assert_eq!(eat(55207, 50, 10.0, 10.0), (55, 210.0, 20.0));
        // Jerky takes water away.
        assert_eq!(eat(55209, 50, 10.0, 10.0), (51, 40.0, 5.0));
        // A bad dish only takes away, and never the last HP.
        assert_eq!(eat(55212, 5, 50.0, 50.0), (1, 40.0, 20.0));
        assert!([55207, 55209, 55212].iter().all(|&item| world.players[&pid].inventory.amount(item) == 0));
    }

    #[test]
    fn discards_and_generated_loot_never_evict_a_players_stack() {
        let (mut world, address, pid) = world_with_player();
        world.loot_drops.clear();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(WOOD_ITEM_ID, MAX_DISCARDED_STACKS as i32 + 1)]);
        for _ in 0..MAX_DISCARDED_STACKS {
            world.apply_world_op(&address, OP_BAG_ACTION, WOOD_ITEM_ID as u32, BagAction::Discard as u8, 1, [0.0; 3]);
        }
        let stacks = |world: &ServerWorld| world.loot_drops.iter().filter(|d| d.discarded).map(|d| d.id).collect::<Vec<_>>();
        let (kept, wood) = (stacks(&world), world.players[&pid].inventory.amount(WOOD_ITEM_ID));
        assert_eq!(kept.len(), MAX_DISCARDED_STACKS);
        // No room: the discard is refused and the item stays in the bag.
        world.apply_world_op(&address, OP_BAG_ACTION, WOOD_ITEM_ID as u32, BagAction::Discard as u8, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].inventory.amount(WOOD_ITEM_ID), wood);
        for _ in 0..MAX_GENERATED_DROPS + 1 {
            world.spawn_loot_drop(LootDropKind::DropSack, Vec3::ZERO);
        }
        assert_eq!(stacks(&world), kept);
        assert_eq!(world.loot_drops.len(), MAX_DISCARDED_STACKS + MAX_GENERATED_DROPS);
    }

    #[test]
    fn reordered_input_and_pose_revisions_reject_duplicates_across_wrap() {
        let mut input = None;
        let mut pose = None;
        for sequence in [&mut input, &mut pose] {
            for tick in [u32::MAX-1, u32::MAX, 1] { assert!(accept_sequence(sequence, tick)); }
            for stale in [0, 1, u32::MAX] { assert!(!accept_sequence(sequence, stale)); }
            assert_eq!(*sequence, Some(1));
        }
        assert!(accept_sequence(&mut input, 72));
        assert!(accept_sequence(&mut pose, 2));
    }

    #[test]
    fn unarmed_swing_checks_reach_obstructions_cooldown_and_seat() {
        let (mut world, address, pid) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.vehicles.clear();
        world.enemies.clear();
        let feet = Vec3::Y * 20.0;
        world.players.get_mut(&pid).unwrap().pos = feet;
        let max_hp = ResourceNodeKind::PineTree.max_hp();
        world.nodes = vec![ReplicatedResourceNode { id: 9, kind: ResourceNodeKind::PineTree, pos: feet + Vec3::Z * 6.0,
            yaw: 0.0, hp: max_hp, max_hp, respawn_secs: 0.0 }].into();
        let swing = |world: &mut ServerWorld| world.apply_world_op(&address, super::super::protocol::OP_MELEE_SWING, 999, 0, 255, Vec3::Z.to_array());
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, max_hp);
        world.tick += 16;
        world.nodes[0].pos.z = 1.6;
        world.nodes.reindex();
        world.structures.push(ReplicatedStructure { id: 4, owner_id: pid, kind: BuildPieceKind::Wall, tier: 1,
            pos: feet + Vec3::Z * 0.5, yaw_deg: 0, hp: 100, max_hp: 100, is_open: false });
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, max_hp);
        world.tick += 16;
        world.structures.clear();
        swing(&mut world);
        let after = world.nodes[0].hp;
        assert!(after < max_hp && after > 0);
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, after);
        world.tick += 16;
        world.park_test_vehicles();
        world.vehicles[0].driver_id = pid;
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, after);
    }

    #[test]
    fn another_weapon_in_between_does_not_hurry_the_hammer() {
        use crate::net::protocol::OP_MELEE_SWING;
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, 51011, 1);
        // The blows of a minute of requests on every tick, as (hammer, fist).
        let blows = |world: &mut ServerWorld, held: u16, tools: &[u8]| {
            world.players.get_mut(&pid).unwrap().swings.clear();
            world.apply_input(&address, [0.0; 2], 0.0, 0, held);
            let mut count = (0, 0);
            for _ in 0..60 * TICK_HZ as u32 {
                world.tick += 1;
                for &tool in tools {
                    world.apply_world_op(&address, OP_MELEE_SWING, 0, tool, 0, Vec3::Z.to_array());
                    let struck = world.players[&pid].swings.last().is_some_and(|&(_, tick)| tick == world.tick);
                    if struck {
                        if tool == 1 { count.0 += 1 } else { count.1 += 1 }
                        break;
                    }
                }
            }
            count
        };
        let (alone, _) = blows(&mut world, 51011, &[1]);
        assert!(alone > 30, "{alone}");
        // No punch while the hammer is held.
        assert_eq!(blows(&mut world, 51011, &[0]), (0, 0));
        assert_eq!(blows(&mut world, 51011, &[0, 1]), (alone, 0));
        // With empty hands both are sent in turn: the hammer keeps its own rest.
        let (hammer, fist) = blows(&mut world, 0, &[0, 1]);
        assert!(hammer <= alone && fist > 0, "{hammer} hammer blows and {fist} punches, {alone} alone");
    }

    #[test]
    fn melee_hurts_a_player_without_a_gun_shot() {
        use crate::net::protocol::OP_MELEE_SWING;
        let (mut world, address, pid) = world_with_player();
        let victim_address = "127.0.0.1:31043".parse().unwrap();
        let victim_id = world
            .accept_or_reject_client(victim_address, "Account_B".to_owned())
            .unwrap();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.vehicles.clear();
        world.nodes = Default::default();
        world.battle_rules.pvp_enabled = true;
        let feet = Vec3::Y * 20.0;
        lone_enemy(&mut world, EnemyKind::Infected, feet + Vec3::X * 200.0, 200);
        world.players.get_mut(&pid).unwrap().pos = feet;
        world.players.get_mut(&victim_id).unwrap().pos = feet + Vec3::Z * 1.5;
        // Longer than the slowest weapon's swing.
        let swing = |world: &mut ServerWorld, tool: u8, direction: Vec3| {
            world.tick += 45;
            world.apply_world_op(&address, OP_MELEE_SWING, 0, tool, 0, direction.to_array());
        };
        let victim_hp = |world: &mut ServerWorld, tool: u8, direction: Vec3| {
            world.players.get_mut(&victim_id).unwrap().hp = 100;
            swing(world, tool, direction);
            world.players[&victim_id].hp
        };

        let ammo = world.players[&pid].ammo();
        // Fist and hammer at chest height, then the fist at the head and a leg.
        assert_eq!(victim_hp(&mut world, 0, Vec3::Z), 88);
        assert_eq!(victim_hp(&mut world, 1, Vec3::Z), 80);
        assert_eq!(victim_hp(&mut world, 0, Vec3::new(0.0, 0.35, 1.2)), 82);
        assert_eq!(victim_hp(&mut world, 0, Vec3::new(0.0, -0.95, 1.2)), 92);
        assert_eq!(world.players[&pid].ammo(), ammo);
        // The knife's 120 brings him down; the next cut finishes him.
        assert_eq!(victim_hp(&mut world, 2, Vec3::Z), crate::sim::downed::DOWNED_HP);
        swing(&mut world, 2, Vec3::new(0.0, -0.95, 1.2));
        assert!(world.players[&victim_id].downed.is_none());
        assert!(world.players[&victim_id].is_dead());
        world.op_rebirth(victim_id, 0);
        assert_eq!(world.players[&victim_id].hp, world.players[&victim_id].max_hp);

        world.battle_rules.pvp_enabled = false;
        world.players.get_mut(&victim_id).unwrap().pos = feet + Vec3::Z * 1.5;
        assert_eq!(victim_hp(&mut world, 2, Vec3::Z), 100);

        world.players.get_mut(&victim_id).unwrap().pos = feet + Vec3::X * 50.0;
        world.enemies[0].pos = feet + Vec3::Z * 1.5;
        let (wood, iron) = (held(&world, pid, WOOD_ITEM_ID), held(&world, pid, IRON_ITEM_ID));
        swing(&mut world, 2, Vec3::Z);
        assert_eq!(world.enemies[0].hp, 80);
        swing(&mut world, 2, Vec3::Z);
        assert_eq!(world.enemies[0].hp, 0);
        assert_eq!(held(&world, pid, WOOD_ITEM_ID), wood + 15);
        assert_eq!(held(&world, pid, IRON_ITEM_ID), iron);
    }

    #[test]
    fn firearm_hits_use_cfg_damage_ammo_and_fire_interval() {
        let (mut world, address, pid) = world_with_player();
        let victim_address = "127.0.0.1:31043".parse().unwrap();
        let victim_id = world
            .accept_or_reject_client(victim_address, "Account_B".to_owned())
            .unwrap();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.vehicles.clear();
        world.enemies.clear();

        let attacker_pos = Vec3::new(0.0, 20.0, 0.0);
        let victim_pos = Vec3::new(0.0, 20.0, 5.0);
        {
            let attacker = world.players.get_mut(&pid).unwrap();
            attacker.pos = attacker_pos;
            attacker.has_gun = true;
            attacker.held_item_id = 52211;
        }
        {
            let victim = world.players.get_mut(&victim_id).unwrap();
            victim.pos = victim_pos;
            victim.hp = 1000;
            victim.max_hp = 1000;
        }

        let consts = world.combat_consts.clone();
        let stats = world.gun_stats.get(52211).unwrap().clone();
        let expected = crate::gun_stats::scaled_damage(
            stats.base_damage,
            stats.role_damage_factor,
            consts.bullet_body_damage_factor,
        );
        let hit = (victim_pos + Vec3::Y).to_array();
        let apply_hit = |world: &mut ServerWorld| {
            world.apply_world_op(
                &address,
                super::super::protocol::OP_HIT_PLAYER,
                u32::from(victim_id),
                0,
                5,
                hit,
            );
        };

        apply_hit(&mut world);
        assert_eq!(
            world.players[&victim_id].hp,
            1000_u16.saturating_sub(expected),
            "server must ignore the client damage byte and use GunCfg/ConstsBs"
        );
        assert_eq!(world.players[&pid].gun_magazines[&52211], 29);
        assert_eq!(world.players[&pid].ammo(), 59);

        // Same-tick spam cannot fire a second round or deal another hit.
        let hp_after_first = world.players[&victim_id].hp;
        apply_hit(&mut world);
        assert_eq!(world.players[&victim_id].hp, hp_after_first);
        assert_eq!(world.players[&pid].ammo(), 59);

        world.tick = world.tick.wrapping_add(4);
        apply_hit(&mut world);
        assert_eq!(
            world.players[&victim_id].hp,
            hp_after_first.saturating_sub(expected)
        );
        assert_eq!(world.players[&pid].gun_magazines[&52211], 28);
        assert_eq!(world.players[&pid].ammo(), 58);

        world.apply_world_op(
            &address,
            super::super::protocol::OP_RELOAD_WEAPON,
            0,
            0,
            0,
            attacker_pos.to_array(),
        );
        assert!((world.players[&pid].reload_timer - stats.reload_secs).abs() < 1e-4);
        world.step_and_build_snapshots(stats.reload_secs + 0.1);
        assert!(!world.players[&pid].reloading);
        assert_eq!(world.players[&pid].gun_magazines[&52211], 30);
    }

    #[test]
    fn taking_another_thing_in_hand_cancels_a_reload_and_fills_neither_gun() {
        let (mut world, address, pid) = world_with_player();
        {
            use crate::sim::RIFLE_AMMO_ITEM_ID;
            for item in [52211, 52001] {
                set_items(&mut world, pid, item, 1);
                world.players.get_mut(&pid).unwrap().gun_magazines.insert(item, 3);
            }
            set_items(&mut world, pid, RIFLE_AMMO_ITEM_ID, 90);
        }
        let hold = |world: &mut ServerWorld, item: u16, buttons: u16| {
            world.apply_input(&address, [0.0; 2], 0.0, buttons | BTN_HAS_GUN, item);
        };
        hold(&mut world, 52211, 0);
        for reload_by in [BTN_RELOAD, 0] {
            hold(&mut world, 52211, reload_by);
            if reload_by == 0 {
                world.apply_world_op(&address, super::super::protocol::OP_RELOAD_WEAPON, 0, 0, 0, [0.0; 3]);
            }
            assert!(world.players[&pid].reloading);
            // The same gun held on keeps the reload going.
            hold(&mut world, 52211, 0);
            world.step_and_build_snapshots(0.1);
            assert!(world.players[&pid].reloading);

            hold(&mut world, 52001, 0);
            world.step_and_build_snapshots(10.0);
            let player = &world.players[&pid];
            assert!(!player.reloading);
            assert_eq!((player.gun_magazines[&52211], player.gun_magazines[&52001]), (3, 3));
            hold(&mut world, 52211, 0);
        }
    }

    #[test]
    fn steering_and_throttle_remain_independent_on_server_and_prediction() {
        use crate::vehicle_monitor::LocalVehiclePrediction;
        use crate::world_physics::{VehicleDriveInput, VehicleKind};
        let (mut world, address, player_id) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.enemies.clear();
        world.park_test_vehicles();
        let car = world.vehicles.iter_mut().find(|car| car.kind == VehicleKind::OffroadJeep).unwrap();
        car.pos = Vec3::Y * world.terrain.seafloor_y(0.0, 0.0);
        car.driver_id = player_id;
        car.yaw = 0.0;
        let mut snapshot = car.clone();
        let mut prediction = LocalVehiclePrediction::default();
        prediction.input = VehicleDriveInput { throttle: 1.0, steer: 1.0, ..default() };
        world.apply_input(&address, [1.0, 1.0], 0.0, 0, 0);
        assert_eq!(world.players[&player_id].wish_xz, Vec2::ONE);
        for frame in 0..360 {
            if frame % 2 == 0 {
                world.step_vehicles(1.0 / 30.0);
            }
            let server = world.vehicles.iter().find(|vehicle| vehicle.id == snapshot.id).unwrap();
            if frame % 6 == 0 {
                snapshot = server.clone();
                snapshot.yaw = snapshot.yaw.rem_euclid(std::f32::consts::TAU);
            }
            prediction.step_prediction(snapshot.id, Some(&snapshot), frame / 6, &world.terrain, &[], 1.0 / 60.0);
            let predicted = prediction.vehicle.as_ref().unwrap();
            assert!(predicted.forward_xz().dot(server.forward_xz()) > 0.99);
            assert!(predicted.pos.distance(server.pos) < 1.0);
        }
    }

    #[test]
    fn leaving_an_airborne_vehicle_preserves_height_and_velocity() {
        let (mut world, address, player_id) = world_with_player();
        world.park_test_vehicles();
        let car = &mut world.vehicles[0];
        car.driver_id = player_id;
        car.pos.y += 30.0;
        car.velocity = Vec3::new(1.5, -4.0, 7.0);
        let height = car.pos.y;
        let velocity = car.velocity;
        world.apply_world_op(&address, super::super::protocol::OP_ENTER_EXIT_VEHICLE, 0, 0, 0, [0.0; 3]);
        let player = &world.players[&player_id];
        assert_eq!(player.pos.y, height);
        assert_eq!(player.velocity, velocity);
        assert!(!player.grounded);
        world.step_and_build_snapshots(1.0 / 30.0);
        let falling = &world.players[&player_id];
        assert!(falling.pos.y < height && falling.anim_state == PLAYER_ANIM_JUMP);
    }

    #[test]
    fn native_craft_datagram_preserves_id_count_and_retry_never_charges_twice() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut client = NetClientState {
            socket: Some(UdpSocket::bind("127.0.0.1:0").unwrap()),
            target_addr: Some(receiver.local_addr().unwrap()),
            phase: ClientLinkPhase::Connected,
            ..default()
        };
        let request_id = client.send_craft_request(57100, 3, -1).unwrap();
        let mut packet = [0u8; 1500];
        let (length, source) = receiver.recv_from(&mut packet).unwrap();
        let PacketKind::CraftRequest {
            request_id: received_id,
            drawing_id,
            create_num,
            near_building_instance_id,
        } = decode_packet(&packet[..length]).unwrap().kind
        else {
            panic!("native production request");
        };
        assert_eq!(
            (
                received_id,
                drawing_id,
                create_num,
                near_building_instance_id
            ),
            (request_id, 57100, 3, -1)
        );
        let mut world = ServerWorld::new("Datagram production");
        let player_id = world
            .accept_or_reject_client(source, "Producer".to_owned())
            .unwrap();
        assert!(accepted(world.apply_craft_request(
            &source, request_id, drawing_id, create_num, -1
        )));
        assert_eq!(
            world.players[&player_id].inventory.amount(CLOTH_ITEM_ID),
            15
        );
        assert_eq!(
            world.players[&player_id].inventory.amount(BANDAGE_ITEM_ID),
            2
        );
        assert!(accepted(world.apply_craft_request(
            &source, request_id, drawing_id, create_num, -1
        )));
        assert_eq!(
            world.players[&player_id].inventory.amount(CLOTH_ITEM_ID),
            15
        );
        assert_eq!(world.players[&player_id].craft_queue.entries.len(), 1);
        assert!(!accepted(
            world.apply_craft_request(&source, request_id, 57089, 1, -1)
        ));
        world.step_and_build_snapshots(0.999);
        assert_eq!(
            world.players[&player_id].inventory.amount(BANDAGE_ITEM_ID),
            2
        );
        world.step_and_build_snapshots(0.002);
        assert_eq!(
            world.players[&player_id].inventory.amount(BANDAGE_ITEM_ID),
            3
        );
        world.step_and_build_snapshots(2.0);
        assert_eq!(
            world.players[&player_id].inventory.amount(BANDAGE_ITEM_ID),
            5
        );
        assert!(world.players[&player_id].craft_queue.entries.is_empty());
        let before = world.players[&player_id].inventory.clone();
        for (id, drawing, num) in [
            (2, 777777, 1),
            (3, 57100, 0),
            (4, 57100, -1),
            (5, 57100, 1000),
        ] {
            assert!(!accepted(
                world.apply_craft_request(&source, id, drawing, num, -1)
            ));
            assert_eq!(world.players[&player_id].inventory, before);
        }
        world.apply_world_op(
            &source,
            super::super::protocol::OP_CRAFT_RECIPE,
            1,
            0,
            0,
            [0.0; 3],
        );
        assert_eq!(world.players[&player_id].inventory, before);
    }

    #[test]
    fn queue_limit_allows_five_entries_then_rejects_without_cost() {
        let (mut world, address, player_id) = world_with_player();
        for id in 1..=5 {
            assert!(accepted(
                world.apply_craft_request(&address, id, 57100, 1, -1)
            ));
        }
        let before = world.players[&player_id].inventory.clone();
        assert!(!accepted(
            world.apply_craft_request(&address, 6, 57100, 1, -1)
        ));
        assert_eq!(world.players[&player_id].inventory, before);
        assert_eq!(world.players[&player_id].craft_queue.entries.len(), 5);
        world.step_and_build_snapshots(5.0);
        assert_eq!(
            world.players[&player_id].inventory.amount(BANDAGE_ITEM_ID),
            7
        );
    }

    /// A player with 3 iron ore and 30 wood, and a furnace `metres` away.
    fn smelter(metres: f32) -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, crate::sim::IRON_ORE_ITEM_ID, 3);
        set_items(&mut world, pid, WOOD_ITEM_ID, 30);
        let at = world.players[&pid].pos + Vec3::X * metres;
        world.structures = vec![structure(41, pid, BuildPieceKind::Furnace, 1, at)];
        (world, address, pid)
    }

    #[test]
    fn a_furnace_smelts_iron_ore() {
        let (mut world, address, pid) = smelter(4.4);
        let items = [crate::sim::IRON_ORE_ITEM_ID, WOOD_ITEM_ID, IRON_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));
        assert!(accepted(world.apply_craft_request(&address, 1, 65001, 2, -1)));
        // The ore and two wood a piece are charged at once.
        assert_eq!(gained(&world, pid, items, before), [-2, -4, 0]);
        assert_eq!(world.players[&pid].craft_queue.entries[0].facility_id, 41);
        world.step_and_build_snapshots(10.1);
        assert_eq!(gained(&world, pid, items, before), [-2, -4, 1]);
        world.step_and_build_snapshots(10.0);
        assert_eq!(gained(&world, pid, items, before), [-2, -4, 2]);
    }

    #[test]
    fn no_furnace_no_smelting() {
        for (metres, kind) in [(4.6, BuildPieceKind::Furnace), (1.0, BuildPieceKind::Workbench)] {
            let (mut world, address, pid) = smelter(metres);
            world.structures[0].kind = kind;
            let before = world.players[&pid].inventory.clone();
            assert!(!accepted(world.apply_craft_request(&address, 1, 65001, 1, -1)), "{kind:?}");
            assert_eq!(world.players[&pid].inventory, before);
            assert!(world.players[&pid].craft_queue.entries.is_empty());
        }
        // A furnace is no workbench: gunpowder still needs one.
        let (mut world, address, pid) = smelter(1.0);
        set_items(&mut world, pid, 50016, 30);
        set_items(&mut world, pid, 50028, 20);
        assert!(!accepted(world.apply_craft_request(&address, 1, 57117, 1, -1)));
    }

    #[test]
    fn a_furnace_runs_only_while_it_smelts() {
        let (mut world, address, pid) = smelter(1.0);
        assert!(!world.is_smelting(41));
        // A bandage in front of the ore: the furnace waits.
        set_items(&mut world, pid, CLOTH_ITEM_ID, 5);
        assert!(accepted(world.apply_craft_request(&address, 1, 57100, 1, -1)));
        assert!(accepted(world.apply_craft_request(&address, 2, 65001, 1, -1)));
        assert!(!world.is_smelting(41));
        world.step_and_build_snapshots(1.1);
        assert!(world.is_smelting(41));
        assert!(!world.is_smelting(42));
        world.step_and_build_snapshots(10.0);
        assert!(!world.is_smelting(41));
    }

    #[test]
    fn a_smelting_job_follows_its_device_through_a_save_and_a_reload() {
        let (mut world, address, pid) = smelter(1.0);
        assert!(accepted(world.apply_craft_request(&address, 1, 65001, 2, -1)));
        let saved = world.export_saved_base(pid);

        let mut restored = ServerWorld::new("Smelting reload");
        restored.import_saved_base(&saved).unwrap();
        restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        let id = restored.structures[0].id;
        assert_ne!(id, 41, "the case needs a new id");
        restored.step_and_build_snapshots(0.1);
        assert!(restored.is_smelting(id));
        assert!(!restored.is_smelting(41));
        // Another kind of structure under the job's id is no furnace.
        restored.structures[0].kind = BuildPieceKind::Wall;
        assert!(!restored.is_smelting(id));
    }

    #[test]
    fn a_smelting_job_waits_while_no_device_stands() {
        use crate::net::protocol::OP_DEMOLISH_BUILD;
        let (mut world, address, pid) = smelter(1.0);
        set_items(&mut world, pid, CLOTH_ITEM_ID, 5);
        assert!(accepted(world.apply_craft_request(&address, 1, 65001, 1, -1)));
        assert!(accepted(world.apply_craft_request(&address, 2, 57100, 1, -1)));
        let sent_facility = |sent: Vec<(SocketAddr, PacketKind)>| {
            sent.into_iter().find_map(|(_, kind)| match kind {
                PacketKind::CraftStateSync { queue, .. } => Some(queue.first()?.facility_id),
                _ => None,
            })
        };
        assert_eq!(sent_facility(world.step_and_build_snapshots(0.0)), Some(41));
        world.apply_world_op(&address, OP_DEMOLISH_BUILD, 41, 0, 0, [0.0; 3]);
        assert!(world.structures.is_empty());

        let items = [IRON_ITEM_ID, BANDAGE_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));
        // The queue is sent saying that the job at its head waits.
        let waiting = crate::net::protocol::CRAFT_WAITING_FACILITY;
        assert_eq!(sent_facility(world.step_and_build_snapshots(0.0)), Some(waiting));
        world.step_and_build_snapshots(60.0);
        // The bandage behind the job is made; the job keeps its place and its time.
        assert_eq!(gained(&world, pid, items, before), [0, 1]);
        let queue = &world.players[&pid].craft_queue.entries;
        assert_eq!((queue.len(), queue[0].drawing_id, queue[0].remaining_seconds), (1, 65001, 10.0));
        assert!(!world.is_smelting(41));

        // Somebody else's furnace does not take the job over, the player's own does.
        let far = world.players[&pid].pos + Vec3::X * 500.0;
        world.structures = vec![structure(76, 999, BuildPieceKind::Furnace, 1, far)];
        world.step_and_build_snapshots(60.0);
        assert_eq!(gained(&world, pid, items, before), [0, 1]);
        world.structures.push(structure(77, pid, BuildPieceKind::Furnace, 1, far));
        world.step_and_build_snapshots(0.1);
        assert!(world.is_smelting(77));
        world.step_and_build_snapshots(10.0);
        assert_eq!(gained(&world, pid, items, before), [1, 1]);
        assert!(world.players[&pid].craft_queue.entries.is_empty());
    }

    const TITANIUM_ALLOY_ITEM_ID: i32 = 51009;
    const FUEL_ITEM_ID: i32 = crate::sim::FUEL_ITEM_ID;

    /// A player with 2 titanium ore, 10 fuel and 30 wood beside a structure of `kind`.
    fn refiner(kind: BuildPieceKind) -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, crate::sim::TITANIUM_ORE_ITEM_ID, 2);
        set_items(&mut world, pid, FUEL_ITEM_ID, 10);
        set_items(&mut world, pid, WOOD_ITEM_ID, 30);
        let at = world.players[&pid].pos + Vec3::X * 2.0;
        world.structures = vec![structure(41, pid, kind, 1, at)];
        (world, address, pid)
    }

    #[test]
    fn a_refining_device_makes_titanium_alloy() {
        let (mut world, address, pid) = refiner(BuildPieceKind::RefiningDevice);
        let items = [crate::sim::TITANIUM_ORE_ITEM_ID, TITANIUM_ALLOY_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));
        assert!(accepted(world.apply_craft_request(&address, 1, 65005, 2, -1)));
        assert_eq!(world.players[&pid].craft_queue.entries[0].facility_id, 41);
        world.step_and_build_snapshots(0.1);
        assert!(world.is_smelting(41));
        world.step_and_build_snapshots(10.0);
        assert_eq!(gained(&world, pid, items, before), [-2, 1]);
        world.step_and_build_snapshots(10.0);
        assert_eq!(gained(&world, pid, items, before), [-2, 2]);
    }

    #[test]
    fn a_furnace_does_not_take_titanium_ore() {
        let (mut world, address, pid) = refiner(BuildPieceKind::Furnace);
        let before = world.players[&pid].inventory.clone();
        assert!(!accepted(world.apply_craft_request(&address, 1, 65005, 1, -1)));
        assert_eq!(world.players[&pid].inventory, before);
        // Nor does the refining device smelt what the furnace does.
        let (mut world, address, pid) = refiner(BuildPieceKind::RefiningDevice);
        set_items(&mut world, pid, crate::sim::IRON_ORE_ITEM_ID, 2);
        assert!(!accepted(world.apply_craft_request(&address, 1, 65001, 1, -1)));
    }

    #[test]
    fn the_alloy_recipe_burns_fuel_not_wood() {
        let (mut world, address, pid) = refiner(BuildPieceKind::RefiningDevice);
        let items = [FUEL_ITEM_ID, WOOD_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));
        assert!(accepted(world.apply_craft_request(&address, 1, 65005, 2, -1)));
        assert_eq!(gained(&world, pid, items, before), [-4, 0]);
    }

    #[test]
    fn workbench_must_be_live_and_within_native_four_point_five_radius() {
        let (mut world, address, player_id) = world_with_player();
        world
            .players
            .get_mut(&player_id)
            .unwrap()
            .grant(&world.craft_catalog, &[(50017, 5)]);
        let player_pos = world.players[&player_id].pos;
        world.structures.push(ReplicatedStructure {
            id: 41,
            owner_id: player_id,
            kind: BuildPieceKind::Workbench,
            tier: 2,
            pos: player_pos + Vec3::X * 4.6,
            yaw_deg: 0,
            hp: 100,
            max_hp: 100,
            is_open: false,
        });
        let before = world.players[&player_id].inventory.clone();
        assert!(!accepted(
            world.apply_craft_request(&address, 1, 57021, 1, 41)
        ));
        assert_eq!(world.players[&player_id].inventory, before);
        world.structures[0].pos = player_pos + Vec3::X * 4.4;
        assert!(!accepted(
            world.apply_craft_request(&address, 2, 57021, 1, 9999)
        ));
        assert_eq!(world.players[&player_id].inventory, before);
        assert!(accepted(
            world.apply_craft_request(&address, 3, 57021, 1, 41)
        ));
        assert_eq!(
            world.players[&player_id].craft_queue.entries[0].facility_id,
            41
        );
        assert_eq!(world.players[&player_id].inventory.amount(50017), 0);
        assert_eq!(world.players[&player_id].inventory.amount(IRON_ITEM_ID), 15);
    }

    #[test]
    fn complete_native_inventory_replicates_over_real_udp_without_byte_id_aliases() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Inventory UDP").unwrap();
        let mut client = NetClientState::default();
        client
            .connect(server.local_addr(), "3.14.0.0", "Producer", 8)
            .unwrap();
        for _ in 0..8 {
            server.poll_and_step(0.0);
            client.poll_receive("Producer", "3.14.0.0", 8);
        }
        let player_id = client.local_player_id.unwrap();
        let ids: Vec<_> = server
            .world
            .craft_catalog
            .items
            .keys()
            .copied()
            .filter(|&id| !server.world.craft_catalog.is_account_item(id))
            .take(300)
            .collect();
        let amounts: Vec<_> = ids
            .iter()
            .map(|id| ItemAmount {
                item_id: *id,
                num: 2,
            })
            .collect();
        server
            .world
            .players
            .get_mut(&player_id)
            .unwrap()
            .inventory
            .add_atomic(&server.world.craft_catalog, &amounts)
            .unwrap();
        server.world.world_rev += 1;
        for _ in 0..4 {
            server.poll_and_step(0.0);
            client.poll_receive("Producer", "3.14.0.0", 8);
        }
        for id in ids {
            assert_eq!(
                client.inventory[&id],
                server.world.players[&player_id].inventory.amount(id)
            );
        }
        client.send_craft_request(57100, 1, -1).unwrap();
        for _ in 0..4 {
            server.poll_and_step(0.0);
            client.poll_receive("Producer", "3.14.0.0", 8);
        }
        assert_eq!(client.inventory[&CLOTH_ITEM_ID], 25);
        assert_eq!(client.craft_queue[0].drawing_id, 57100);
        server.poll_and_step(1.0);
        client.poll_receive("Producer", "3.14.0.0", 8);
        assert_eq!(client.inventory[&BANDAGE_ITEM_ID], 3);
        assert!(client.craft_queue.is_empty());
        assert!(client.pending_crafts.is_empty());
    }

    #[test]
    fn a_saved_base_with_an_account_item_restores_without_it() {
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, WOOD_ITEM_ID, 500);
        let pos = (world.players[&pid].pos + Vec3::Z * 3.0).to_array();
        let arg = part_id(BuildPieceKind::Foundation, 1);
        let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg, pos };
        world.apply_world_request(&address, request);
        assert_eq!(world.structures.len(), 1);
        let kept = world.players[&pid].inventory.clone();
        // Gold and a pass box, as a save from before the rule could hold them:
        // reading a save checks nothing until it is imported.
        let mut raw = serde_json::to_value(world.export_saved_base(pid)).unwrap();
        for id in ["1", "31101"] {
            raw["inventory"][id] = serde_json::json!(3);
        }
        let saved: crate::config::BaseSaveData = serde_json::from_value(raw).unwrap();
        assert_eq!(saved.inventory.as_ref().unwrap().amount(31101), 3);

        // Restored before its owner joins, and with the owner in the world.
        for join_first in [false, true] {
            let mut restored = ServerWorld::new("Polluted save");
            if join_first {
                restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
            }
            restored.import_saved_base(&saved).unwrap();
            let pid = restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
            assert_eq!(restored.structures.len(), 1, "joined first: {join_first}");
            assert_eq!(restored.players[&pid].inventory, kept, "joined first: {join_first}");
        }
    }

    #[test]
    fn production_save_retains_progress_and_isolates_accounts_and_servers() {
        let (mut world, address, player_id) = world_with_player();
        world.storage_server_id = 12;
        assert!(accepted(
            world.apply_craft_request(&address, 1, 57089, 1, -1)
        ));
        world.step_and_build_snapshots(3.0);
        let saved = world.export_saved_base(player_id);
        assert_eq!(saved.craft_queue.entries[0].remaining_seconds, 5.0);
        let raw = serde_json::to_string(&saved).unwrap();
        let decoded = serde_json::from_str(&raw).unwrap();
        let mut restored = ServerWorld::new("Restore test");
        assert!(restored.import_saved_base(&decoded).is_err());
        restored.storage_server_id = 12;
        restored.import_saved_base(&decoded).unwrap();
        let other_address = "127.0.0.1:31043".parse().unwrap();
        let other_id = restored
            .accept_or_reject_client(other_address, "Account_B".to_owned())
            .unwrap();
        assert!(restored.players[&other_id].craft_queue.entries.is_empty());
        let original_id = restored
            .accept_or_reject_client(address, "Account_A".to_owned())
            .unwrap();
        assert_eq!(
            restored.players[&original_id]
                .inventory
                .amount(WOOD_ITEM_ID),
            70
        );
        restored.step_and_build_snapshots(5.0);
        // The starter's stone axe and the crafted one.
        assert_eq!(restored.players[&original_id].inventory.amount(55001), 2);
        assert_eq!(restored.players[&other_id].inventory.amount(55001), 1);
        assert_ne!(
            restored.saved_base_path(original_id),
            restored.saved_base_path(other_id)
        );
    }

    #[test]
    fn account_changes_cannot_transfer_inventory_and_reconnect_keeps_paid_queue() {
        let (mut world, address, player_id) = world_with_player();
        assert!(accepted(
            world.apply_craft_request(&address, 1, 57089, 1, -1)
        ));
        world.step_and_build_snapshots(3.0);
        let inventory = world.players[&player_id].inventory.clone();
        assert_eq!(
            world.accept_or_reject_client(address, "Account_B".to_owned()),
            Err("account_changed_reconnect")
        );
        assert_eq!(world.players[&player_id].inventory, inventory);
        world.remove_addr(&address);
        let other_id = world
            .accept_or_reject_client(address, "Account_B".to_owned())
            .unwrap();
        assert!(world.players[&other_id].craft_queue.entries.is_empty());
        assert_eq!(world.players[&other_id].inventory.amount(WOOD_ITEM_ID), 120);
        let new_address = "127.0.0.1:31111".parse().unwrap();
        let restored_id = world
            .accept_or_reject_client(new_address, "Account_A".to_owned())
            .unwrap();
        assert_eq!(world.players[&restored_id].inventory, inventory);
        assert_eq!(
            world.players[&restored_id].craft_queue.entries[0].remaining_seconds,
            5.0
        );
        world.step_and_build_snapshots(5.0);
        assert_eq!(world.players[&restored_id].inventory.amount(55001), 2);
    }

    #[test]
    fn scoped_base_exports_only_owned_structures_and_restores_the_correct_peer() {
        let (mut world, address, player_id) = world_with_player();
        let other_address = "127.0.0.1:31112".parse().unwrap();
        let other_id = world
            .accept_or_reject_client(other_address, "Account_B".to_owned())
            .unwrap();
        for (id, owner_id) in [(10, player_id), (20, other_id)] {
            world.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind: BuildPieceKind::Foundation,
                tier: 1,
                pos: Vec3::new(f32::from(owner_id), 0.0, 0.0),
                yaw_deg: 0,
                hp: 100,
                max_hp: 100,
                is_open: false,
            });
        }
        let saved = world.export_saved_base(player_id);
        assert_eq!(saved.structures.len(), 1);
        assert_eq!(saved.structures[0].x, f32::from(player_id));
        let mut restored = ServerWorld::new("Owner restore");
        restored.import_saved_base(&saved).unwrap();
        let other_id = restored
            .accept_or_reject_client(other_address, "Account_B".to_owned())
            .unwrap();
        let owner_id = restored
            .accept_or_reject_client(address, "Account_A".to_owned())
            .unwrap();
        assert_ne!(owner_id, other_id);
        assert_eq!(restored.structures[0].owner_id, owner_id);
        assert!(restored.export_saved_base(other_id).structures.is_empty());
    }

    #[test]
    fn learn_drawing_and_bag_actions_sync_over_world_ops() {
        let (mut world, address, player_id) = world_with_player();
        assert_eq!(world.players[&player_id].inventory.amount(57008), 1);
        assert!(!world.players[&player_id]
            .craft_context
            .learned_drawings
            .contains(&57008));

        // Learn drawing 57008 from bag consumes blueprint and unlocks recipe.
        world.apply_world_op(&address, OP_LEARN_DRAWING, 57008, 0, 0, [0.0; 3]);
        assert_eq!(world.players[&player_id].inventory.amount(57008), 0);
        assert!(world.players[&player_id]
            .craft_context
            .learned_drawings
            .contains(&57008));

        // Using a blueprint via OP_BAG_ACTION action 1 also learns drawing 57048.
        world.apply_world_op(&address, OP_BAG_ACTION, 57048, 1, 1, [0.0; 3]);
        assert_eq!(world.players[&player_id].inventory.amount(57048), 0);
        assert!(world.players[&player_id]
            .craft_context
            .learned_drawings
            .contains(&57048));

        // Discard 10 wood spawns a drop sack and deducts from inventory.
        let drops_before = world.loot_drops.len();
        world.apply_world_op(&address, OP_BAG_ACTION, WOOD_ITEM_ID as u32, BagAction::Discard as u8, 10, [0.0; 3]);
        assert_eq!(world.players[&player_id].inventory.amount(WOOD_ITEM_ID), 110);
        assert_eq!(world.loot_drops.len(), drops_before + 1);
    }

    #[test]
    fn configure_battle_session_switches_maps_and_seeds_the_base() {
        let (mut world, address, player_id) = world_with_player();
        for map_id in [5, BEGINNER_ISLAND_MAP_ID, BASE_MAP_ID] {
            let rules = BattleModeRules::from_mode(if map_id == BASE_MAP_ID { 9 } else { 1 }, None);
            world.configure_battle_session(map_id, rules);
            assert_eq!(world.terrain.map_id, map_id);
            let p_pos = world.players[&player_id].pos;
            assert!(
                Vec2::new(p_pos.x, p_pos.z).distance(world.terrain.spawn_xz) < 12.0,
                "player must relocate to map {map_id} spawn_xz {:?}, got {p_pos:?}",
                world.terrain.spawn_xz
            );
            assert!(p_pos.y > world.terrain.sea_level_y + 1.0);
            // The beginner island has no base rules and gets no homestead.
            if map_id == BEGINNER_ISLAND_MAP_ID {
                assert!(world.battle_rules.pvp_enabled && !world.battle_rules.is_base_mode);
                world.seed_base_homestead(player_id);
                assert!(world.structures.is_empty());
            }
        }

        // The base enforces its peaceful rules and seeds a powered starter homestead on the ground.
        assert!(!world.battle_rules.pvp_enabled);
        assert!(!world.battle_rules.raid_enabled);
        assert!(world.battle_rules.is_base_mode);
        assert_eq!(world.battle_rules.gather_multiplier, 2);
        world.seed_base_homestead(player_id);
        assert!(world.structures.len() >= 8);
        assert_eq!(world.base_power_pct, 100);
        for piece in &world.structures {
            let ground = world.terrain.ground_y(piece.pos.x, piece.pos.z);
            assert!(piece.pos.xz().distance(BASE_SPOT) < 30.0, "{:?}", piece.kind);
            assert!((piece.pos.y - ground).abs() < 2.5, "{:?} at {} over ground {ground}", piece.kind, piece.pos.y);
        }

        // Placing a structure here must not clamp it to the small bounds of an island.
        let before_count = world.structures.len();
        let hub = world.terrain.spawn_xz;
        let gy = world.terrain.ground_y(hub.x - 8.0, hub.y - 8.0);
        world.apply_world_request(
            &address,
            WorldOpRequest {
                op: OP_PLACE_BUILD,
                target_id: 0,
                param_a: 0,
                param_b: 0,
                arg: part_id(BuildPieceKind::Foundation, 1),
                pos: [hub.x - 8.0, gy - 1.25, hub.y - 8.0],
            },
        );
        assert_eq!(world.structures.len(), before_count + 1);
        let placed = world.structures.last().unwrap();
        assert!((placed.pos.x - (hub.x - 8.0)).abs() < 0.5);
        assert!((placed.pos.z - (hub.y - 8.0)).abs() < 0.5);
    }

    /// A local session for "Account_A" on `map_id` that saves under server 12.
    fn session_on(map_id: i32) -> (ServerWorld, u16) {
        let (mut world, _, player_id) = world_with_player();
        world.storage_server_id = 12;
        world.configure_battle_session(map_id, BattleModeRules::from_mode(9, None));
        (world, player_id)
    }

    fn save_file(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bevy_zero_game_{name}_{}.json", std::process::id()))
    }

    #[test]
    fn a_save_on_a_battle_map_keeps_the_base() {
        let path = save_file("keeps_the_base");
        let _ = std::fs::remove_file(&path);
        let (mut base, pid) = session_on(BASE_MAP_ID);
        base.seed_base_homestead(pid);
        let built = base.save_base_to(pid, &path).unwrap();
        assert!(built >= 8);
        let on_base = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        assert_eq!(on_base.map_id, BASE_MAP_ID);

        // A session on a battle map reads the same file: the bag loads, the buildings do not.
        let (mut battle, pid) = session_on(1);
        set_items(&mut battle, pid, WOOD_ITEM_ID, 7);
        battle.import_saved_base(&on_base).unwrap();
        assert!(battle.structures.is_empty() && battle.generator_fuels.is_empty());
        assert_eq!(
            battle.players[&pid].inventory.amount(WOOD_ITEM_ID),
            on_base.inventory.as_ref().unwrap().amount(WOOD_ITEM_ID)
        );
        // It writes the player's part and leaves the base's buildings in the file.
        set_items(&mut battle, pid, WOOD_ITEM_ID, 7);
        battle.structures.push(structure(1, pid, BuildPieceKind::Foundation, 1, Vec3::ZERO));
        assert_eq!(battle.save_base_to(pid, &path).unwrap(), built);
        let after = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            (after.map_id, after.generator_fuel, &after.structures),
            (BASE_MAP_ID, on_base.generator_fuel, &on_base.structures)
        );
        assert_eq!(after.inventory.unwrap().amount(WOOD_ITEM_ID), 7);
    }

    #[test]
    fn a_battle_server_reloads_its_own_buildings() {
        let path = save_file("own_buildings");
        let _ = std::fs::remove_file(&path);
        let (mut world, pid) = session_on(1);
        let pos = world.terrain.spawn_xz;
        let pos = Vec3::new(pos.x, world.terrain.ground_y(pos.x, pos.y), pos.y);
        world.structures.push(structure(1, pid, BuildPieceKind::Foundation, 1, pos));
        assert_eq!(world.save_base_to(pid, &path).unwrap(), 1);

        let (mut restored, pid) = session_on(1);
        let saved = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(saved.map_id, 1);
        restored.import_saved_base(&saved).unwrap();
        assert_eq!(restored.structures.len(), 1);
        assert_eq!((restored.structures[0].pos, restored.structures[0].owner_id), (pos, pid));
    }

    /// What the client does when it enters its base: the saved base is loaded first,
    /// and only then does the local server hear the Hello.
    fn enter_base(dir: &std::path::Path) -> (ServerWorld, u16, String) {
        let mut world = ServerWorld::new("Entering the base");
        world.data_dir = dir.to_owned();
        world.storage_server_id = 12;
        world.configure_battle_session(BASE_MAP_ID, BattleModeRules::from_mode(9, None));
        let banner = world.restore_saved_base("Account_A", 1).map_or_else(String::new, |(line, _)| line);
        let address = "127.0.0.1:31043".parse().unwrap();
        let player_id = world.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        (world, player_id, banner)
    }

    /// A base with 999 wood and one piece more than the homestead, saved under `dir`.
    fn left_base(dir: &std::path::Path) -> (std::path::PathBuf, usize) {
        let _ = std::fs::remove_dir_all(dir);
        let (mut world, pid) = session_on(BASE_MAP_ID);
        world.data_dir = dir.to_owned();
        world.seed_base_homestead(pid);
        world.structures.push(structure(90, pid, BuildPieceKind::Foundation, 1, world.structures[0].pos + Vec3::X * 8.0));
        set_items(&mut world, pid, WOOD_ITEM_ID, 999);
        let built = world.save_base(pid).unwrap();
        (world.saved_base_path(pid), built)
    }

    #[test]
    fn a_base_entered_before_hello_is_restored_and_kept() {
        let dir = save_file("before_hello").with_extension("d");
        let (path, built) = left_base(&dir);

        let (world, pid, banner) = enter_base(&dir);
        assert_eq!(banner, format!("Restored saved base ({built} buildings)"));
        assert_eq!(world.structures.len(), built);
        assert!(world.structures.iter().all(|piece| piece.owner_id == pid));
        assert_eq!(world.players[&pid].inventory.amount(WOOD_ITEM_ID), 999);
        assert_eq!(world.save_base(pid), Ok(built));
        let kept = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((kept.structures.len(), kept.wood), (built, 999));
    }

    #[test]
    fn a_base_that_was_not_restored_is_not_written_over() {
        let dir = save_file("not_restored").with_extension("d");
        let (path, _) = left_base(&dir);
        // A queue longer than the server takes, so that the restore fails.
        let mut saved = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let entry = crate::crafting::CraftQueueEntry {
            drawing_id: 0,
            remaining_count: 1,
            remaining_seconds: 1.0,
            batch_seconds: 1.0,
            facility_id: 0,
        };
        saved.craft_queue.entries = std::iter::repeat_n(entry, 6).collect();
        saved.save_atomic(&path).unwrap();
        let before = std::fs::read(&path).unwrap();

        let (world, pid, banner) = enter_base(&dir);
        assert!(banner.starts_with("Base restore failed"), "{banner}");
        assert!(world.save_base(pid).is_err());
        let after = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after, before);
    }

    #[test]
    fn a_refused_base_file_is_reported_and_kept() {
        let dir = save_file("refused_base").with_extension("d");
        let (path, _) = left_base(&dir);
        // A torn write and a file of a later build.
        for body in [r#"{"version":4,"wood":"#, r#"{"version":9}"#] {
            std::fs::write(&path, body).unwrap();
            let (world, pid, banner) = enter_base(&dir);
            assert!(banner.starts_with("Base restore failed"), "{banner}");
            assert!(world.save_base(pid).is_err());
            world.autosave(pid);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        }
        // No file at all is a new player, who is saved.
        std::fs::remove_file(&path).unwrap();
        let (world, pid, banner) = enter_base(&dir);
        assert_eq!(banner, "Welcome to your base!");
        assert!(world.save_base(pid).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn learned_drawings_survive_a_reconnect() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Drawings UDP").unwrap();
        let join = |server: &mut NetServerHandle, done: &dyn Fn(&NetClientState) -> bool| {
            let mut client = NetClientState::default();
            client.connect(server.local_addr(), "3.14.0.0", "Account_A", 8).unwrap();
            let joined = (0..200).any(|_| {
                server.poll_and_step(0.0);
                std::thread::sleep(Duration::from_millis(1));
                client.poll_receive("Account_A", "3.14.0.0", 8);
                done(&client)
            });
            assert!(joined, "the server did not answer");
            client
        };
        let told = |client: &NetClientState| {
            client.progress.as_ref().map_or_else(Vec::new, |progress| progress.learned_drawings.clone())
        };
        let mut client = join(&mut server, &|c| c.local_player_id.is_some() && c.progress.is_some());
        assert_eq!(told(&client), Vec::<u32>::new());
        client.send_learn_drawing(57008);
        for _ in 0..200 {
            server.poll_and_step(0.0);
            std::thread::sleep(Duration::from_millis(1));
            client.poll_receive("Account_A", "3.14.0.0", 8);
            if told(&client) == [57008] {
                break;
            }
        }
        assert_eq!(told(&client), [57008], "a change is sent at once");
        let pid = client.local_player_id.unwrap();
        let player = server.world.players.get_mut(&pid).unwrap();
        player.grant(&server.world.craft_catalog, &[(54001, 1)]);
        player.kept.equipment[0] = 54001;
        let kept = player.kept.clone();
        client.disconnect();
        for _ in 0..200 {
            server.poll_and_step(0.0);
            if server.world.players.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(server.world.players.is_empty());

        let client = join(&mut server, &|c| c.local_player_id.is_some() && c.progress.is_some());
        assert_eq!(told(&client), [57008]);
        let player = &server.world.players[&client.local_player_id.unwrap()];
        assert!(player.craft_context.learned_drawings.contains(&57008));
        assert_eq!(player.kept, kept);
    }

    #[test]
    fn a_client_that_falls_silent_is_put_away_after_30_s() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Silent").unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr(), "3.14.0.0", "Account_A", 8).unwrap();
        let step = |server: &mut NetServerHandle| server.poll_and_step(0.0);
        assert!((0..200).any(|_| {
            step(&mut server);
            std::thread::sleep(Duration::from_millis(1));
            client.poll_receive("Account_A", "3.14.0.0", 8);
            client.local_player_id.is_some()
        }));
        for _ in 0..CLIENT_TIMEOUT_TICKS - 210 {
            step(&mut server);
        }
        assert_eq!((server.world.players.len(), server.world.bodies.len()), (1, 0));
        for _ in 0..420 {
            step(&mut server);
        }        assert_eq!((server.world.players.len(), server.world.bodies.len()), (0, 1));
        // One who was only stalled is told when he pings again.
        assert!((0..2000).any(|_| {
            std::thread::sleep(Duration::from_millis(1));
            step(&mut server);
            client.poll_receive("Account_A", "3.14.0.0", 8);
            client.phase == ClientLinkPhase::Failed("timed_out".to_owned())
        }));
    }

    #[test]
    fn a_rejoin_without_a_disconnect_takes_the_silent_player_over() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Lost Disconnect").unwrap();
        let step = |server: &mut NetServerHandle| {
            std::thread::sleep(Duration::from_millis(1));
            server.poll_and_step(0.0);
        };
        let join = |server: &mut NetServerHandle| {
            let mut client = NetClientState::default();
            client.connect(server.local_addr(), "3.14.0.0", "Account_A", 8).unwrap();
            let joined = (0..200).any(|_| {
                step(server);
                client.poll_receive("Account_A", "3.14.0.0", 8);
                client.local_player_id.is_some() && client.progress.is_some()
            });
            assert!(joined, "the server did not answer");
            client
        };
        let mut first = join(&mut server);
        let pid = first.local_player_id.unwrap();
        let player = server.world.players.get_mut(&pid).unwrap();
        player.craft_context.learned_drawings.insert(57008);
        // A piece is worn only while the bag holds it.
        player.grant(&server.world.craft_catalog, &[(54001, 1)]);
        player.kept.equipment[0] = 54001;
        let kept = player.kept.clone();

        // A ping is enough to keep the player: the second client of the account is another one.
        for _ in 0..SILENT_PLAYER_TICKS {
            step(&mut server);
        }
        first.send_kind(PacketKind::Ping { client_time_ms: 0 });
        step(&mut server);
        let mut second = join(&mut server);
        assert_eq!(server.world.players.len(), 2);
        second.disconnect();
        step(&mut server);
        assert_eq!(server.world.players.len(), 1);

        // The first client is gone without a word.
        for _ in 0..SILENT_PLAYER_TICKS {
            step(&mut server);
        }
        let third = join(&mut server);
        assert_eq!(server.world.players.len(), 1);
        let player = &server.world.players[&third.local_player_id.unwrap()];
        // The one put away left a body, and the join woke him in it.
        assert_eq!(player.player_id, pid);
        assert!(server.world.bodies.is_empty());
        assert!(player.craft_context.learned_drawings.contains(&57008));
        assert_eq!(player.kept, kept);
    }

    #[test]
    fn learned_drawings_survive_save_and_reload() {
        use crate::config::{SavedStack, SavedWornItem};
        let dir = save_file("learned").with_extension("d");
        let (path, _) = left_base(&dir);
        let (mut world, pid, _) = enter_base(&dir);
        let address = "127.0.0.1:31043".parse().unwrap();
        world.apply_world_op(&address, OP_LEARN_DRAWING, 57008, 0, 0, [0.0; 3]);
        let player = world.players.get_mut(&pid).unwrap();
        player.kept.equipment = [54001, 31101, 0, 0, 0, 0, 0, 0, 0];
        player.kept.safe_box[0] = SavedStack { item_id: 55101, amount: 3, durability: 0 };
        player.kept.safe_box[1] = SavedStack { item_id: 1, amount: 500, durability: 0 };
        player.kept.worn = vec![
            SavedWornItem { item_id: 54001, left: 450 },
            SavedWornItem { item_id: 31101, left: 1 },
        ];
        player.kept.quest.group = 50901;
        world.save_base(pid).unwrap();

        // A drawing that no table has is not taken over.
        let mut saved = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        saved.learned_drawings.insert(999_999);
        saved.save_atomic(&path).unwrap();

        let (world, pid, _) = enter_base(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let player = &world.players[&pid];
        assert_eq!(player.craft_context.learned_drawings, BTreeSet::from([57008]));
        assert_eq!(player.kept.quest.group, 50901);
        // Gold (1) and the pass box 31101 belong to the account and stay out of the battle.
        assert_eq!(player.kept.equipment, [54001, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(player.kept.safe_box[0], SavedStack { item_id: 55101, amount: 3, durability: 0 });
        assert_eq!(player.kept.safe_box[1], SavedStack::default());
        assert_eq!(player.kept.worn, [SavedWornItem { item_id: 54001, left: 450 }]);
    }

    #[test]
    fn autosave_off_the_base_keeps_the_base() {
        use crate::config::{BaseSaveData, SavedVehicle};
        let dir = save_file("autosave").with_extension("d");
        let (path, built) = left_base(&dir);
        let mut on_base = BaseSaveData::load_from_disk(&path).unwrap();
        on_base.deployed_vehicles = vec![SavedVehicle { cfg_id: 86300, map_id: BASE_MAP_ID, ..Default::default() }];
        on_base.save_atomic(&path).unwrap();

        let (mut battle, pid) = session_on(1);
        battle.data_dir = dir.clone();
        battle.import_saved_base(&on_base).unwrap();
        // No player, no file: it would have no owner.
        let before = std::fs::read(&path).unwrap();
        battle.autosave(pid + 1);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let address = "127.0.0.1:31042".parse().unwrap();
        battle.apply_world_op(&address, OP_LEARN_DRAWING, 57008, 0, 0, [0.0; 3]);
        battle.autosave(pid);
        let after = BaseSaveData::load_from_disk(&path).unwrap();
        assert_eq!((after.map_id, after.structures.len()), (BASE_MAP_ID, built));
        assert_eq!(after.structures, on_base.structures);
        assert_eq!(after.learned_drawings, BTreeSet::from([57008]));
        // The vehicle left at the base is another map's, so it stays.
        assert_eq!(after.deployed_vehicles, on_base.deployed_vehicles);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn structure(id: u32, owner_id: u16, kind: BuildPieceKind, tier: u8, pos: Vec3) -> ReplicatedStructure {
        let max_hp = part_hp(&GameTables::shared(), kind, tier).unwrap();
        ReplicatedStructure { id, owner_id, kind, tier, pos, yaw_deg: 0, hp: max_hp, max_hp, is_open: false }
    }

    /// Keeps one of the default enemies of \`kind\`, moved to \`pos\`, and removes the others.
    fn lone_enemy(world: &mut ServerWorld, kind: EnemyKind, pos: Vec3, hp: u32) -> u16 {
        let mut enemy = world.enemies.iter().find(|enemy| enemy.kind == kind).unwrap().clone();
        enemy.pos = pos;
        enemy.home_pos = pos;
        enemy.hp = hp;
        let id = enemy.id;
        world.enemies = vec![enemy];
        id
    }

    #[test]
    fn monster_spawn_matches_cfg() {
        let tables = GameTables::shared();
        assert_eq!(tables.monsters.len(), 422);
        let (mut world, _, _) = world_with_player();
        let or = |value: f32, fallback: f32| if value > 0.0 { value } else { fallback };
        for row in &tables.monsters {
            let id = row.id;
            let monster = MonsterRef { table: MONSTER_TABLE, id };
            world.enemies.clear();
            world.gm_spawn_monster(monster);
            let enemy = &world.enemies[0];
            let body = if id == 1004 { EnemyKind::ArmoredInfected } else { EnemyKind::Infected };
            assert_eq!((enemy.cfg, enemy.kind), (monster, body), "{id}");
            assert_eq!((enemy.hp, enemy.max_hp), (row.hp as u32, row.hp as u32), "{id}");

            let spec = world.monster_specs.spec(monster).unwrap();
            let walk = or(row.walk_speed, 0.8);
            assert_eq!((spec.walk_speed, spec.run_speed, spec.patrol_speed), (walk, or(row.run_speed, 2.0), walk), "{id}");
            assert_eq!(
                (spec.defence_range, spec.follow_range, spec.free_move_range, spec.attack_range),
                (or(row.defence_range, 24.0), or(row.follow_range, 55.0), or(row.free_move_range, 10.0), or(row.attack_range, 2.5)),
                "{id}"
            );
            assert_eq!(spec.attack_cooldown_secs, or(row.attack_space_time / 1000.0, 1.45), "{id}");
            let damage = if let Some(weapon) = tables.close_weapons.iter().find(|w| w.id == row.near_weapon_id) {
                weapon.base_damage as u16
            } else if let Some(gun) = tables.guns.iter().find(|gun| gun.id == row.weapon_id) {
                let direct = gun.factors[33];
                let base = if direct > 1.0 {
                    direct
                } else {
                    tables.throws.iter().find(|t| t.id == row.bullet_id).unwrap().damage as f32
                };
                let bullet = tables.bullets.iter().find(|b| b.id == row.bullet_id).unwrap();
                (base * bullet.role_damage_factor).round() as u16
            } else if id == 1004 {
                12
            } else {
                10
            };
            assert_eq!(spec.damage, damage, "{id}");
        }

        // Literal pins: HP, run, walk, attack range, cooldown, damage.
        for (id, pin) in [
            (1000, (240, 5.9, 1.1, 2.0, 1.8, 10)),
            (1004, (240, 5.9, 1.1, 2.0, 1.5, 12)),
        ] {
            let monster = MonsterRef { table: MONSTER_TABLE, id };
            let spec = world.monster_specs.spec(monster).unwrap();
            let hp = monster_hp(monster, &tables).unwrap();
            assert_eq!((hp, spec.run_speed, spec.walk_speed, spec.attack_range, spec.attack_cooldown_secs, spec.damage), pin, "{id}");
        }
        // One row for each weapon link: two close weapons, a gun, and a rocket whose damage is in ThrowCfg.
        for (id, damage) in [(142, 100), (10002, 10), (143, 53), (147, 1500)] {
            let monster = MonsterRef { table: MONSTER_TABLE, id };
            assert_eq!(world.monster_specs.spec(monster).unwrap().damage, damage, "{id}");
        }
        // The boss tables share ids.
        for (table, id, hp) in [
            (HELICOPTER_MONSTER_TABLE, 1, 71_500),
            (TANK_MONSTER_TABLE, 1, 110_000),
            (TANK_MONSTER_TABLE, 1001, 71_500),
            (PORT_BOSS_MONSTER_TABLE, 2, 100_000),
            (PORT_BOSS_MONSTER_TABLE, 3, 33_000),
        ] {
            world.enemies.clear();
            world.gm_spawn_monster(MonsterRef { table, id });
            assert_eq!((world.enemies[0].hp, world.enemies[0].max_hp), (hp, hp), "table {table} id {id}");
        }
        world.enemies.clear();
        world.gm_spawn_monster(MonsterRef { table: MONSTER_TABLE, id: 999_999 });
        assert!(world.enemies.is_empty(), "no row, no monster");
    }

    #[test]
    fn a_monster_runs_and_hits_by_its_cfg_row() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        // 1000 runs 5.9 m/s; it stands 10 m from the player.
        // On its ground, which rises that way.
        let there = Vec3::new(at.x + 10.0, world.terrain.ground_y(at.x + 10.0, at.z), at.z);
        lone_enemy(&mut world, EnemyKind::Infected, there, 240);
        world.step_enemies(0.1, 0.0);
        let moved = world.enemies[0].home_pos.xz().distance(world.enemies[0].pos.xz());
        assert!((moved - 0.59).abs() < 1e-3, "moved {moved}");

        // 1004 takes 12 HP every 1.5 s; 2.05 m is beyond its reach of 2.
        for (metres, hp, cooldown) in [(2.05, 100, 0.0), (1.0, 88, 1.5)] {
            world.enemies = generate_default_enemies(&world.terrain);
            lone_enemy(&mut world, EnemyKind::ArmoredInfected, at + Vec3::X * metres, 240);
            world.players.get_mut(&pid).unwrap().hp = 100;
            world.step_enemies(0.0, 0.0);
            assert_eq!(world.players[&pid].hp, hp, "{metres} m");
            assert_eq!(world.enemies[0].attack_cooldown, cooldown, "{metres} m");
        }
    }

    /// The flat world of `gatherer` with one monster of `kind` at `pos`, and the player's feet.
    fn faced(kind: EnemyKind, offset: Vec3) -> (ServerWorld, u16, Vec3) {
        let (mut world, _, pid) = gatherer();
        let enemy = ReplicatedEnemy::spawn(&world.tables, 1, monster_ref(kind), GROUND + offset, 0.0).unwrap();
        world.enemies = vec![enemy];
        (world, pid, GROUND)
    }

    fn run_monsters(world: &mut ServerWorld, seconds: u32) {
        for _ in 0..seconds * 30 {
            world.step_enemies(1.0 / 30.0, 0.0);
        }
    }

    #[test]
    fn a_monster_behind_a_wall_does_not_attack() {
        let cases = [
            (BuildPieceKind::Wall, false, false),
            (BuildPieceKind::WindowWall, false, false),
            (BuildPieceKind::Door, false, false),
            (BuildPieceKind::Door, true, true),
            (BuildPieceKind::DoorFrame, false, true),
        ];
        for (kind, is_open, hit) in cases {
            // 1000 reaches 2 m.
            let (mut world, pid, at) = faced(EnemyKind::Infected, Vec3::Z * 1.8);
            world.structures = vec![ReplicatedStructure { is_open, ..structure(1, pid, kind, 1, at + Vec3::Z * 0.9) }];
            run_monsters(&mut world, 5);
            assert_eq!(world.players[&pid].hp < 100, hit, "{kind:?} open {is_open}");
            let enemy = &world.enemies[0];
            if !hit {
                assert!(!enemy.is_attacking && enemy.pos.z - at.z > 1.6, "{kind:?}: {}", enemy.pos - at);
            }
        }
    }

    #[test]
    fn a_monster_does_not_walk_through_what_is_built() {
        use BuildPieceKind::{Door, DoorFrame, Fence, TerritoryCabinet, Wall};
        // A monster far from its home walks back to it, past the player's notice.
        let walked = |kind: EnemyKind, part: BuildPieceKind, is_open: bool, offset: Vec3| {
            let (mut world, pid, at) = faced(kind, Vec3::Z * 6.0);
            world.players.get_mut(&pid).unwrap().pos = at + Vec3::X * 200.0;
            world.enemies[0].home_pos = at - Vec3::Z * 90.0;
            world.structures = vec![ReplicatedStructure { is_open, ..structure(1, pid, part, 1, at + offset) }];
            run_monsters(&mut world, 3);
            world.enemies[0].pos.z - at.z
        };
        for (part, is_open, passes) in [(Wall, false, false), (Fence, false, false), (Door, false, false), (TerritoryCabinet, false, false), (Door, true, true), (DoorFrame, false, true)] {
            let z = walked(EnemyKind::Infected, part, is_open, Vec3::ZERO);
            assert_eq!(z < -1.0, passes, "{part:?} open {is_open}: {z}");
            assert!(passes || z > 0.5, "{part:?}: {z}");
        }
        // The tank is wider than a doorway.
        assert!(walked(EnemyKind::BossTank, DoorFrame, false, Vec3::ZERO) > 2.0);
        // One that a wall was built into goes out on its own side and stays there.
        let (mut world, pid, at) = faced(EnemyKind::Infected, Vec3::Z * 0.3);
        world.players.get_mut(&pid).unwrap().pos = at - Vec3::Z * 1.0;
        world.structures = vec![structure(1, pid, Wall, 1, at)];
        run_monsters(&mut world, 3);
        assert!(world.enemies[0].pos.z - at.z >= 0.3, "{}", world.enemies[0].pos - at);
        assert_eq!(world.players[&pid].hp, 100);
    }

    #[test]
    fn a_monster_gets_onto_a_foundation_by_its_steps_only() {
        for with_steps in [false, true] {
            let (mut world, pid, at) = faced(EnemyKind::Infected, Vec3::NEG_X * 9.0);
            world.players.get_mut(&pid).unwrap().pos = at + Vec3::X * 200.0;
            // The deck is 0.75 m over the ground, as one that a player put down.
            let foundation = structure(1, pid, BuildPieceKind::Foundation, 1, at - Vec3::Y * 1.25);
            let mut steps = structure(2, pid, BuildPieceKind::Ramp, 1, foundation.pos - Vec3::X * STEPS_FROM_CENTRE);
            steps.yaw_deg = 270;
            world.structures = if with_steps { vec![foundation, steps] } else { vec![foundation] };
            world.enemies[0].home_pos = at + Vec3::X * 90.0;
            let mut highest = 0.0_f32;
            let mut farthest = f32::MIN;
            for _ in 0..90 {
                world.step_enemies(1.0 / 30.0, 0.0);
                let pos = world.enemies[0].pos;
                highest = highest.max(pos.y - at.y);
                farthest = farthest.max(pos.x - at.x);
            }
            if with_steps {
                assert!((highest - 0.75).abs() < 0.01 && farthest > 1.0, "{highest} {farthest}");
            } else {
                assert!(farthest < -2.4, "{farthest}");
            }
        }
    }

    #[test]
    fn a_monster_does_not_come_back_inside_a_base() {
        let (mut world, pid, at) = faced(EnemyKind::Infected, Vec3::ZERO);
        world.players.get_mut(&pid).unwrap().pos = at + Vec3::X * 200.0;
        (world.enemies[0].hp, world.enemies[0].respawn_secs) = (0, 0.1);
        world.structures = vec![structure(1, pid, BuildPieceKind::Foundation, 1, at - Vec3::Y * 1.25)];
        run_monsters(&mut world, 3);
        assert_eq!(world.enemies[0].hp, 0);
        world.structures.clear();
        run_monsters(&mut world, 3);
        assert_eq!(world.enemies[0].hp, world.enemies[0].max_hp);
    }

    #[test]
    fn the_server_says_that_a_device_cannot_run_into_a_wall() {
        use crate::net::protocol::{NOTICE_CANNOT_PLACE, OP_PLACE_BUILD};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let centre = at + Vec3::new(0.0, -2.0, 5.0);
        let deck = centre + Vec3::Y * 2.0;
        world.structures = vec![
            structure(901, pid, BuildPieceKind::Foundation, 1, centre),
            structure(902, pid, BuildPieceKind::Wall, 1, deck + Vec3::Z * 2.0),
        ];
        let (item, num) = crate::sim::building::place_cost(&world.tables, BuildPieceKind::Furnace, 1).unwrap();
        set_items(&mut world, pid, item, num);
        let place = |world: &mut ServerWorld, pos: Vec3| {
            world.pending_notices.clear();
            let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg: part_id(BuildPieceKind::Furnace, 1), pos: pos.to_array() };
            world.apply_world_request(&address, request);
            world.structures.len()
        };
        // The furnace is 0.85 m deep each way, the wall 0.24 m.
        assert_eq!(place(&mut world, deck + Vec3::Z * 1.2), 2);
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)]);
        assert_eq!(held(&world, pid, item), num);
        assert_eq!(place(&mut world, deck + Vec3::Z * 0.9), 3);
    }

    #[test]
    fn a_monster_stands_and_shows_its_attack_for_the_whole_clip() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::Infected, at + Vec3::X, 240);
        world.step_enemies(0.0, 0.0);
        // The player steps out of reach: the swing goes on for the 1.333 s of its clip.
        world.players.get_mut(&pid).unwrap().pos = at - Vec3::X * 8.0;
        let stood = world.enemies[0].pos;
        for _ in 0..39 {
            world.step_enemies(1.0 / 30.0, 0.0);
            let enemy = &world.enemies[0];
            assert!(enemy.is_attacking && !enemy.is_moving && enemy.pos == stood);
        }
        world.step_enemies(1.0 / 30.0, 0.0);
        world.step_enemies(1.0 / 30.0, 0.0);
        assert!(!world.enemies[0].is_attacking && world.enemies[0].is_moving);
    }

    #[test]
    fn a_map_switch_keeps_the_boss_hp() {
        let mut world = ServerWorld::new("Boss HP");
        let bosses = |world: &ServerWorld| {
            let mut hp: Vec<_> = world.enemies.iter().filter(|e| e.kind.is_world_boss()).map(|e| (e.hp, e.max_hp)).collect();
            hp.sort_unstable();
            hp
        };
        let expected = [(71_500, 71_500), (100_000, 100_000), (110_000, 110_000)];
        assert_eq!(bosses(&world), expected);
        world.configure_battle_session(5, BattleModeRules::default());
        assert_eq!(world.terrain.map_id, 5);
        assert_eq!(bosses(&world), expected);
    }

    fn held(world: &ServerWorld, pid: u16, item_id: i32) -> i32 {
        world.players[&pid].inventory.amount(item_id)
    }

    fn set_items(world: &mut ServerWorld, pid: u16, item_id: i32, num: i32) {
        let player = world.players.get_mut(&pid).unwrap();
        let have = player.inventory.amount(item_id);
        if have > num {
            assert!(player.spend(&[(item_id, have - num)]));
        } else if num > have {
            player.grant(&world.craft_catalog, &[(item_id, num - have)]);
        }
        assert_eq!(player.inventory.amount(item_id), num);
    }

    /// Dry ground above the sea level of an empty grid.
    const GROUND: Vec3 = Vec3::new(0.0, 20.0, 0.0);

    /// A player on flat ground with nothing else on the map.
    fn gatherer() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        (world.nodes, world.enemies, world.vehicles, world.loot_drops) = Default::default();
        world.structures.clear();
        world.terrain = TerrainColliderGrid::flat_for_tests(GROUND.y);
        world.players.get_mut(&pid).unwrap().pos = GROUND;
        world.battle_rules.gather_multiplier = 1;
        (world, address, pid)
    }

    /// A whole node of `kind`, `metres` ahead of the player of `gatherer`.
    fn node_ahead(id: u16, kind: ResourceNodeKind, metres: f32) -> ReplicatedResourceNode {
        let pos = GROUND + Vec3::Z * metres;
        ReplicatedResourceNode { id, kind, pos, yaw: 0.0, hp: kind.max_hp(), max_hp: kind.max_hp(), respawn_secs: 0.0 }
    }

    /// One swing with `tool` at the middle of the first node.
    fn swing(world: &mut ServerWorld, address: &SocketAddr, pid: u16, tool: u8) {
        let player = world.players.get_mut(&pid).unwrap();
        player.swings.clear();
        let hand = crate::world_physics::hand_origin(player.pos, false, false);
        let node = &world.nodes[0];
        let middle = node.pos + Vec3::Y * node.kind.collider_height() * 0.5;
        let direction = (middle - hand).normalize();
        world.apply_world_op(address, crate::net::protocol::OP_MELEE_SWING, 0, tool, 0, direction.to_array());
    }

    /// What the player gained of `items` since `before`.
    fn gained<const N: usize>(world: &ServerWorld, pid: u16, items: [i32; N], before: [i32; N]) -> [i32; N] {
        std::array::from_fn(|i| held(world, pid, items[i]) - before[i])
    }

    #[test]
    fn a_swing_on_a_node_shows_its_material_and_not_blood() {
        let (mut world, address, pid) = gatherer();
        for (kind, effect) in [
            (ResourceNodeKind::StoneOre, 15),
            (ResourceNodeKind::MapTree(4, 40), 14),
            (ResourceNodeKind::Nettle, 14),
            (ResourceNodeKind::LootBox(0), 6),
        ] {
            world.nodes = vec![node_ahead(1, kind, 1.5)].into();
            world.pending_effects.clear();
            swing(&mut world, &address, pid, 0);
            let shown: Vec<_> = world.pending_effects.iter().map(|shown| shown.effect_id).collect();
            assert_eq!(shown, [effect], "{kind:?}");
        }
    }

    #[test]
    fn ten_hand_hits_empty_a_node_for_400() {
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::StoneOre, 1.8)].into();
        assert_eq!(world.nodes[0].hp, 300);
        let before = held(&world, pid, STONE_ITEM_ID);
        for hit in 1..=10 {
            swing(&mut world, &address, pid, 0);
            assert_eq!((world.nodes[0].hp, held(&world, pid, STONE_ITEM_ID) - before), (300 - 30 * hit, 40 * i32::from(hit)));
        }
        let respawn = world.nodes[0].respawn_secs;
        assert!((900.0..=1800.0).contains(&respawn), "{respawn}");
        swing(&mut world, &address, pid, 0);
        assert_eq!(held(&world, pid, STONE_ITEM_ID) - before, 400);

        world.step_and_build_snapshots(respawn - 1.0);
        assert_eq!(world.nodes[0].hp, 0);
        world.step_and_build_snapshots(1.0);
        assert_eq!(world.nodes[0].hp, 300);
    }

    #[test]
    fn a_node_gives_400_in_all_whatever_hits_it_and_times_the_gather_multiplier() {
        let (mut world, address, pid) = gatherer();
        world.battle_rules.gather_multiplier = 3;
        world.nodes = vec![node_ahead(1, ResourceNodeKind::StoneOre, 1.8)].into();
        let before = held(&world, pid, STONE_ITEM_ID);
        // The bare hand takes 30 of 300.
        for _ in 0..10 {
            swing(&mut world, &address, pid, 0);
        }
        assert_eq!((world.nodes[0].hp, held(&world, pid, STONE_ITEM_ID) - before), (0, 1200));
    }

    #[test]
    fn a_swing_before_the_last_one_has_run_its_clip_is_refused() {
        use crate::net::protocol::MELEE_HELD_TOOL;
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::StoneOre, 2.0)].into();
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55001);
        let again = |world: &mut ServerWorld, ticks: u32| {
            world.tick += ticks;
            world.apply_world_op(&address, crate::net::protocol::OP_MELEE_SWING, 0, MELEE_HELD_TOOL, 0, [0.0, -0.6, 0.8]);
            world.nodes[0].hp
        };
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!(world.nodes[0].hp, 225);
        // The axe's blows are no closer than 0.81 s, 24 ticks.
        assert_eq!(again(&mut world, 23), 225);
        assert_eq!(again(&mut world, 1), 150);
    }

    #[test]
    fn a_knife_and_a_hammer_take_nothing_from_ore_trees_and_cacti() {
        let kinds = [
            ResourceNodeKind::StoneOre,
            ResourceNodeKind::IronOre,
            ResourceNodeKind::SulfurOre,
            ResourceNodeKind::TitaniumOre,
            ResourceNodeKind::EnergyOre,
            ResourceNodeKind::CopperOre,
            ResourceNodeKind::PineTree,
            ResourceNodeKind::PalmTree,
            ResourceNodeKind::MapTree(4, 40),
            ResourceNodeKind::MapCactus(4, 20),
        ];
        for (kind, tool) in kinds.into_iter().flat_map(|kind| [(kind, 1), (kind, 2)]) {
            let (mut world, address, pid) = gatherer();
            world.nodes = vec![node_ahead(1, kind, 1.4)].into();
            let bag = world.players[&pid].inventory.clone();
            let needs = world.players[&pid].hunger;
            swing(&mut world, &address, pid, tool);
            assert_eq!(world.nodes[0].hp, world.nodes[0].max_hp, "{kind:?} by {tool}");
            assert_eq!(world.players[&pid].inventory, bag, "{kind:?} by {tool}");
            assert_eq!(world.players[&pid].hunger, needs, "{kind:?} by {tool}");
        }
    }

    #[test]
    fn a_tool_gathers_where_the_cfg_row_of_the_node_names_it() {
        use crate::sim::{NodeHit, gathers};
        let tables = crate::sim::tables::GameTables::shared();
        assert!(!tables.mines.is_empty() && !tables.trees.is_empty());
        let ores = tables.mines.iter().filter_map(|row| u16::try_from(row.id).ok()).map(ResourceNodeKind::SuperOre);
        for kind in ores {
            let row = tables.mines.iter().find(|row| Some(row.id) == kind.mine_id()).unwrap();
            for id in [51001, 51011, 51015, 55001, 55002, 55003, 55004, 55005, 55006, 55007, 55008, 55009, 55107] {
                let listed = row.mine_tool_infos.iter().any(|tool| tool.tool_item_id == id);
                assert_eq!(gathers(kind, NodeHit::Tool(id)), listed, "{} by {id}", row.id);
            }
        }
        // Trees: the axes and the chainsaw, and no pick or collector.
        for (id, felled) in [(55001, true), (55004, true), (55007, true), (55005, false), (55006, false), (55107, false)] {
            assert_eq!(gathers(ResourceNodeKind::PineTree, NodeHit::Tool(id)), felled, "{id}");
        }
        for kind in [ResourceNodeKind::TitaniumOre, ResourceNodeKind::EnergyOre, ResourceNodeKind::CopperOre] {
            assert!(!gathers(kind, NodeHit::Hand) && !gathers(kind, NodeHit::Gun), "{kind:?}");
        }
    }

    #[test]
    fn sulfur_node_gives_sulfur_ore() {
        use crate::sim::{IRON_ORE_ITEM_ID, SULFUR_ORE_ITEM_ID};
        // [stone, iron ore, sulfur ore, wood, cloth, berry, mushroom]
        let items = [STONE_ITEM_ID, IRON_ORE_ITEM_ID, SULFUR_ORE_ITEM_ID, WOOD_ITEM_ID, CLOTH_ITEM_ID, 50024, 50025];
        for (kind, expected) in [
            (ResourceNodeKind::StoneOre, [40, 0, 0, 0, 0, 0, 0]),
            (ResourceNodeKind::IronOre, [0, 36, 0, 0, 0, 0, 0]),
            (ResourceNodeKind::SulfurOre, [0, 0, 40, 0, 0, 0, 0]),
            (ResourceNodeKind::PineTree, [0, 0, 0, 40, 0, 0, 0]),
            (ResourceNodeKind::PalmTree, [0, 0, 0, 40, 0, 0, 0]),
            // One hit picks a plant: cfg.DropItemCfg 3003, 3005 and 3001.
            (ResourceNodeKind::Nettle, [0, 0, 0, 0, 10, 0, 0]),
            (ResourceNodeKind::Berry, [0, 0, 0, 0, 0, 3, 0]),
            (ResourceNodeKind::Mushroom, [0, 0, 0, 0, 0, 0, 3]),
        ] {
            let (mut world, address, pid) = gatherer();
            world.nodes = vec![node_ahead(1, kind, 1.4)].into();
            let before = items.map(|id| held(&world, pid, id));
            swing(&mut world, &address, pid, 0);
            assert_eq!(gained(&world, pid, items, before), expected, "{kind:?}");
            assert_eq!(world.nodes[0].hp == 0, kind.plant_id().is_some(), "{kind:?}");
        }
    }

    #[test]
    fn a_held_stone_axe_takes_a_quarter_of_a_node() {
        use crate::net::protocol::MELEE_HELD_TOOL;
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::StoneOre, 2.6)].into();
        // Without the axe there is no swing, whatever the client claims.
        set_items(&mut world, pid, 55001, 0);
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55001);
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!(world.nodes[0].hp, 300);

        // cfg.DrawingCfg 57089 needs no bench and no learning.
        world.gm_grant_local_item(WOOD_ITEM_ID, 50);
        world.gm_grant_local_item(STONE_ITEM_ID, 25);
        assert!(accepted(world.apply_craft_request(&address, 1, 57089, 1, -1)));
        world.step_and_build_snapshots(8.1);
        assert_eq!(held(&world, pid, 55001), 1);
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55001);
        world.players.get_mut(&pid).unwrap().pos = GROUND;
        let stone_left = held(&world, pid, STONE_ITEM_ID);
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!((world.nodes[0].hp, held(&world, pid, STONE_ITEM_ID) - stone_left), (225, 100));
    }

    #[test]
    fn a_workbench_item_places_a_bench_of_its_level() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        world.players.get_mut(&pid).unwrap().grounded = true;
        let pos = (at + Vec3::X * 3.0).to_array();
        let benches = |world: &ServerWorld| {
            world.structures.iter().filter(|s| s.kind == BuildPieceKind::Workbench).map(|s| (s.tier, s.max_hp)).collect::<Vec<_>>()
        };
        let before = benches(&world);
        // Without the item nothing is placed.
        world.op_place_build(pid, 26025, 0, pos);
        assert_eq!(benches(&world), before);
        world.gm_grant_local_item(26025, 1);
        // A wall of level 2 is no item of its own: it is upgraded to.
        world.gm_grant_local_item(STONE_ITEM_ID, 1000);
        let walls = world.structures.len();
        world.op_place_build(pid, 24013, 0, pos);
        assert_eq!(world.structures.len(), walls);
        world.op_place_build(pid, 26025, 0, pos);
        let placed = benches(&world);
        assert_eq!(placed.len(), before.len() + 1);
        let hp = crate::sim::building::part_hp(&world.tables, BuildPieceKind::Workbench, 2).unwrap();
        assert_eq!(placed.last(), Some(&(2, hp)));
        assert_eq!(held(&world, pid, 26025), 0);
    }

    #[test]
    fn a_moved_device_keeps_what_it_is_and_nothing_else_moves() {
        use crate::net::protocol::OP_MOVE_BUILDING;
        let (mut world, address, pid) = world_with_player();
        world.players.get_mut(&pid).unwrap().grounded = true;
        let at = world.players[&pid].pos;
        let (from, to) = (at + Vec3::X * 3.0, at + Vec3::Z * 5.0);
        let held_before = world.players[&pid].inventory.counts().clone();
        // A bench of the player, a wall of the player and a bench of another.
        let (walled, others) = (at - Vec3::X * 3.0, at - Vec3::Z * 5.0);
        world.structures = vec![
            structure(901, pid, BuildPieceKind::Workbench, 2, from),
            structure(902, pid, BuildPieceKind::Wall, 1, walled),
            structure(903, 999, BuildPieceKind::Workbench, 1, others),
        ];
        world.structures[0].hp = 7;
        for id in [901, 902, 903] {
            let request = WorldOpRequest { op: OP_MOVE_BUILDING, target_id: id, param_a: 0, param_b: 0, arg: 270, pos: to.to_array() };
            world.apply_world_request(&address, request);
        }
        let moved = &world.structures[0];
        assert_eq!((moved.id, moved.pos, moved.yaw_deg, moved.hp, moved.tier), (901, to, 270, 7, 2));
        let rest: Vec<_> = world.structures[1..].iter().map(|s| (s.pos, s.yaw_deg)).collect();
        assert_eq!(rest, [(walled, 0), (others, 0)]);
        assert_eq!(*world.players[&pid].inventory.counts(), held_before);
        // Not past the reach of a preview, and not from a part that is out of reach.
        for (stands, goes) in [(to, at + Vec3::X * 30.0), (at + Vec3::X * 20.0, at + Vec3::X * 4.0)] {
            world.structures[0].pos = stands;
            world.apply_world_op(&address, OP_MOVE_BUILDING, 901, 0, 0, goes.to_array());
            assert_eq!(world.structures[0].pos, stands);
        }
        // Nor to a place that is not a number, should one get past the decoder.
        world.structures[0].pos = to;
        world.apply_world_op(&address, OP_MOVE_BUILDING, 901, 0, 0, [f32::NAN; 3]);
        assert_eq!(world.structures[0].pos, to);
    }

    #[test]
    fn no_part_is_put_or_turned_into_a_player_who_could_be_pushed_through_a_wall() {
        use crate::net::protocol::{OP_MOVE_BUILDING, OP_PLACE_BUILD};
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        // Another's wall across x = 0, and the player against it.
        let mut wall = structure(901, 999, BuildPieceKind::Wall, 1, at);
        wall.yaw_deg = 90;
        let near = at + Vec3::X * 0.66;
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.grounded) = (near, true);
        player.grant(&world.craft_catalog, &[(crate::sim::WOOD_ITEM_ID, 5000), (crate::sim::STONE_ITEM_ID, 5000), (crate::sim::IRON_ITEM_ID, 5000)]);
        for kind in [BuildPieceKind::Turret, BuildPieceKind::ElectricTurret, BuildPieceKind::Furnace] {
            world.structures = vec![wall.clone(), structure(902, pid, kind, 1, at + Vec3::Z * 6.0)];
            let held = world.players[&pid].inventory.counts().clone();
            let (item, num) = crate::sim::building::place_cost(&world.tables, kind, 1).unwrap();
            world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(item, num)]);
            let holding = world.players[&pid].inventory.counts().clone();
            world.apply_world_request(&address, crate::sim::step::WorldOpRequest {
                op: OP_PLACE_BUILD,
                target_id: 0,
                param_a: 0,
                param_b: 0,
                arg: crate::sim::ids::part_id(kind, 1),
                pos: near.to_array(),
            });
            world.apply_world_op(&address, OP_MOVE_BUILDING, 902, 0, 0, near.to_array());
            assert_eq!(world.structures.len(), 2, "{kind:?}");
            assert_eq!(world.structures[1].pos, at + Vec3::Z * 6.0, "{kind:?}");
            assert_eq!(*world.players[&pid].inventory.counts(), holding, "{kind:?} was paid for");
            assert_ne!(held, holding);
        }
        // Nor into a sleeper.
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        world.players.get_mut(&pid).unwrap().grounded = true;
        let sleeper = world.accept_or_reject_client("127.0.0.1:31043".parse().unwrap(), "Sleeper".to_owned()).unwrap();
        let bed = at + Vec3::X * 4.0;
        world.players.get_mut(&sleeper).unwrap().pos = bed;
        world.remove_addr(&"127.0.0.1:31043".parse().unwrap());
        world.structures = vec![structure(902, pid, BuildPieceKind::Workbench, 1, at + Vec3::Z * 6.0)];
        world.apply_world_op(&address, OP_MOVE_BUILDING, 902, 0, 0, bed.to_array());
        assert_eq!(world.structures[0].pos, at + Vec3::Z * 6.0);
        // A bench whose turn would reach the player stays as it is.
        let mut beside = structure(903, pid, BuildPieceKind::Workbench, 1, near + Vec3::X * 1.3);
        beside.yaw_deg = 90;
        world.structures = vec![beside];
        world.players.get_mut(&pid).unwrap().pos = near;
        world.op_rotate_build(pid, 903);
        assert_eq!(world.structures[0].yaw_deg, 90);
        world.players.get_mut(&pid).unwrap().pos = at - Vec3::X * 5.0;
        world.op_rotate_build(pid, 903);
        assert_eq!(world.structures[0].yaw_deg, 180);
    }

    #[test]
    fn a_part_without_the_rotate_button_is_not_turned() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos + Vec3::X * 3.0;
        for (id, kind) in [(901, BuildPieceKind::Wall), (902, BuildPieceKind::Ramp), (903, BuildPieceKind::SlopedRoof)] {
            world.structures.push(structure(id, pid, kind, 1, at));
        }
        for id in [901, 902, 903] {
            world.op_rotate_build(pid, id);
        }
        let turned: Vec<_> = world.structures.iter().filter(|s| s.id > 900).map(|s| s.yaw_deg).collect();
        // A wall turns by its cfg `OnceAngle`.
        assert_eq!(turned, [180, 0, 0]);
    }

    #[test]
    fn iron_node_gives_ore_not_ingots() {
        use crate::sim::{IRON_ORE_ITEM_ID, REFINED_ORE_ITEM_ID};
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::IronOre, 1.8)].into();
        let items = [IRON_ORE_ITEM_ID, REFINED_ORE_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));
        let ingots = held(&world, pid, IRON_ITEM_ID);
        swing(&mut world, &address, pid, 0);
        assert_eq!(gained(&world, pid, items, before), [36, 4]);
        for _ in 0..9 {
            swing(&mut world, &address, pid, 0);
        }
        assert_eq!((world.nodes[0].hp, gained(&world, pid, items, before)), (0, [360, 40]));
        assert_eq!(held(&world, pid, IRON_ITEM_ID), ingots);
    }

    #[test]
    fn only_a_refined_axe_takes_titanium() {
        use crate::net::protocol::{MELEE_HELD_TOOL, OP_HARVEST_NODE};
        use crate::sim::TITANIUM_ORE_ITEM_ID;
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::TitaniumOre, 1.8)].into();
        assert_eq!(world.nodes[0].hp, 300);
        for id in [55001, 55002, 55003] {
            set_items(&mut world, pid, id, 1);
        }
        let bag = world.players[&pid].inventory.clone();
        swing(&mut world, &address, pid, 0);
        swing(&mut world, &address, pid, 1);
        for axe in [55001, 55002] {
            world.apply_input(&address, [0.0; 2], 0.0, 0, axe);
            swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        }
        // A bullet does not take it either.
        world.nodes[0].pos = GROUND + Vec3::Z * 10.0;
        world.nodes.reindex();
        let player = world.players.get_mut(&pid).unwrap();
        (player.has_gun, player.held_item_id) = (true, AKM as u16);
        set_items(&mut world, pid, crate::sim::RIFLE_AMMO_ITEM_ID, 60);
        fire(&mut world, &address, AKM);
        assert_eq!(world.players[&pid].shots.len(), 1);
        world.apply_world_op(&address, OP_HARVEST_NODE, 1, 0, 0, (world.nodes[0].pos + Vec3::Y).to_array());
        assert_eq!(world.nodes[0].hp, 300);
        set_items(&mut world, pid, crate::sim::RIFLE_AMMO_ITEM_ID, bag.amount(crate::sim::RIFLE_AMMO_ITEM_ID));
        assert_eq!(world.players[&pid].inventory, bag);

        world.nodes[0].pos = GROUND + Vec3::Z * 1.8;
        world.nodes.reindex();
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55003);
        world.players.get_mut(&pid).unwrap().pos = GROUND;
        let ore = held(&world, pid, TITANIUM_ORE_ITEM_ID);
        for hit in 1..=4 {
            swing(&mut world, &address, pid, MELEE_HELD_TOOL);
            assert_eq!(held(&world, pid, TITANIUM_ORE_ITEM_ID) - ore, 10 * hit);
        }
        assert_eq!(world.nodes[0].hp, 0);
    }

    #[test]
    fn client_and_server_place_the_same_ore_kinds() {
        for map_id in [1, 2, 3, 5] {
            let (mut world, _, _) = world_with_player();
            world.configure_battle_session(map_id, BattleModeRules::default());
            let client = crate::world_physics::generate_default_resource_nodes(&TerrainColliderGrid::load_for_map(map_id));
            assert_eq!(world.nodes[..], client[..], "map {map_id}");
        }
    }

    #[test]
    fn energy_ore_needs_the_collector_and_fuel() {
        use crate::net::protocol::{MELEE_HELD_TOOL, NOTICE_NO_COLLECTOR, NOTICE_NO_FUEL};
        use crate::sim::{ENERGY_ORE_ITEM_ID, FUEL_ITEM_ID};
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::EnergyOre, 1.8)].into();
        assert_eq!(world.nodes[0].hp, 300);
        set_items(&mut world, pid, FUEL_ITEM_ID, 0);
        set_items(&mut world, pid, 55003, 1);
        set_items(&mut world, pid, 55107, 1);
        let ore = held(&world, pid, ENERGY_ORE_ITEM_ID);

        swing(&mut world, &address, pid, 0);
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55003);
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!(world.pending_notices, vec![(pid, NOTICE_NO_COLLECTOR, 0); 2]);
        world.pending_notices.clear();
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55107);
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!(world.pending_notices, [(pid, NOTICE_NO_FUEL, 0)]);
        assert_eq!((world.nodes[0].hp, held(&world, pid, ENERGY_ORE_ITEM_ID)), (300, ore));

        set_items(&mut world, pid, FUEL_ITEM_ID, 1);
        for hit in 1..=4 {
            swing(&mut world, &address, pid, MELEE_HELD_TOOL);
            assert_eq!(held(&world, pid, ENERGY_ORE_ITEM_ID) - ore, 10 * hit);
            // The fuel goes with the first hit and pays for the whole node.
            assert_eq!(held(&world, pid, FUEL_ITEM_ID), 0);
        }
        assert_eq!(world.nodes[0].hp, 0);

        // The next whole node asks for its own.
        world.nodes = vec![node_ahead(2, ResourceNodeKind::EnergyOre, 1.8)].into();
        world.pending_notices.clear();
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!(world.pending_notices, [(pid, NOTICE_NO_FUEL, 0)]);
        assert_eq!((world.nodes[0].hp, held(&world, pid, ENERGY_ORE_ITEM_ID) - ore), (300, 40));
    }

    #[test]
    fn copper_needs_the_copper_pick() {
        use crate::net::protocol::MELEE_HELD_TOOL;
        use crate::sim::{COPPER_ORE_ITEM_ID, COPPER_PICK_ID, ENERGY_ORE_ITEM_ID};
        let (mut world, address, pid) = gatherer();
        for id in [COPPER_PICK_ID, 55107, COPPER_ORE_ITEM_ID, ENERGY_ORE_ITEM_ID, 51008, 50015] {
            assert!(!world.craft_catalog.is_account_item(id), "battle item {id}");
        }
        world.nodes = vec![node_ahead(1, ResourceNodeKind::CopperOre, 1.8)].into();
        assert_eq!(world.nodes[0].hp, 300);
        set_items(&mut world, pid, 55003, 1);
        set_items(&mut world, pid, COPPER_PICK_ID, 1);
        let ore = held(&world, pid, COPPER_ORE_ITEM_ID);
        swing(&mut world, &address, pid, 0);
        world.apply_input(&address, [0.0; 2], 0.0, 0, 55003);
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!((world.nodes[0].hp, held(&world, pid, COPPER_ORE_ITEM_ID)), (300, ore));
        world.apply_input(&address, [0.0; 2], 0.0, 0, COPPER_PICK_ID as u16);
        for hit in 1..=4 {
            swing(&mut world, &address, pid, MELEE_HELD_TOOL);
            assert_eq!(held(&world, pid, COPPER_ORE_ITEM_ID) - ore, 25 * hit);
        }
        assert_eq!(world.nodes[0].hp, 0);

        // Only a toolbox rolls the pick, about once in fifty.
        let mut found = [0, 0];
        for (tally, spec) in found.iter_mut().zip([2, 1]) {
            for _ in 0..2000 {
                world.loot_drops.clear();
                world.break_loot_box(pid, &crate::world_physics::LOOT_BOXES[spec], GROUND);
                *tally += world.loot_drops.iter().flat_map(|drop| &drop.stacks).filter(|stack| stack.0 == COPPER_PICK_ID).count();
            }
        }
        assert!((15..80).contains(&found[0]) && found[1] == 0, "{found:?}");
    }

    #[test]
    fn coral_gives_parts() {
        use crate::net::protocol::MELEE_HELD_TOOL;
        use crate::net::protocol::{OP_DETONATE, OP_HARVEST_NODE};
        const PARTS: i32 = 50030;
        let (mut world, address, pid) = gatherer();
        // The sea bed, some metres down.
        let bed = Vec3::new(0.0, 4.0, 0.0);
        world.terrain = TerrainColliderGrid::flat_for_tests(bed.y);
        world.players.get_mut(&pid).unwrap().pos = bed;
        assert!(world.terrain.water_depth(bed) > 2.0);
        let under = |kind| ReplicatedResourceNode { pos: bed + Vec3::Z * 1.8, ..node_ahead(1, kind, 0.0) };
        let parts = held(&world, pid, PARTS);

        // Nothing but coral yields down there, and only to the bare hand.
        world.nodes = vec![under(ResourceNodeKind::StoneOre)].into();
        swing(&mut world, &address, pid, 0);
        assert_eq!(world.nodes[0].hp, 300);
        world.nodes = vec![under(ResourceNodeKind::Coral)].into();
        set_items(&mut world, pid, 55003, 1);
        world.players.get_mut(&pid).unwrap().held_item_id = 55003;
        swing(&mut world, &address, pid, MELEE_HELD_TOOL);
        assert_eq!((world.nodes[0].hp, held(&world, pid, PARTS)), (1, parts));
        // Nor to a bullet or a rocket from above the water.
        world.players.get_mut(&pid).unwrap().pos.y = world.terrain.sea_level_y + 0.5;
        let on_coral = (world.nodes[0].pos + Vec3::Y * 0.5).to_array();
        for gun in [AKM, RPG] {
            let player = world.players.get_mut(&pid).unwrap();
            (player.has_gun, player.held_item_id, player.anim_state) = (true, gun as u16, 0);
            set_items(&mut world, pid, crate::sim::RIFLE_AMMO_ITEM_ID, 60);
            set_items(&mut world, pid, 53501, 1);
            fire(&mut world, &address, gun);
            assert_eq!(world.players[&pid].shots.len(), 1, "{gun}");
            let op = if gun == RPG { OP_DETONATE } else { OP_HARVEST_NODE };
            world.apply_world_op(&address, op, 1, 0, 0, on_coral);
            assert!(world.players[&pid].shots.is_empty(), "{gun}");
            assert_eq!((world.nodes[0].hp, held(&world, pid, PARTS)), (1, parts), "{gun}");
        }
        world.players.get_mut(&pid).unwrap().pos = bed;

        swing(&mut world, &address, pid, 0);
        assert_eq!(world.nodes[0].hp, 0);
        assert!(held(&world, pid, PARTS) - parts >= 2);
    }

    #[test]
    fn mode_18_has_no_energy_ore() {
        for map_id in [1, 2, 5] {
            let nodes_in = |mode_id| {
                let (mut world, _, _) = world_with_player();
                world.configure_battle_session(map_id, BattleModeRules::from_mode(mode_id, None));
                world.nodes
            };
            let (standard, nostalgia) = (nodes_in(1), nodes_in(18));
            let energy = |node: &&ReplicatedResourceNode| node.kind == ResourceNodeKind::EnergyOre;
            assert!(standard.iter().filter(energy).count() > 0, "map {map_id}");
            assert_eq!(nostalgia.iter().filter(energy).count(), 0, "map {map_id}");
            assert_eq!(nostalgia.len(), standard.len() - standard.iter().filter(energy).count(), "map {map_id}");
            // The client leaves out the same ones.
            let mut client = crate::world_physics::generate_default_resource_nodes(&TerrainColliderGrid::load_for_map(map_id));
            crate::world_physics::remove_barred_nodes(&mut client, 18);
            assert_eq!(client[..], nostalgia[..], "map {map_id}");
        }
    }

    #[test]
    fn a_cactus_gives_wood() {
        let nodes = crate::world_physics::generate_default_resource_nodes(&TerrainColliderGrid::load_for_map(1));
        let cacti: Vec<_> = nodes.iter().filter(|node| matches!(node.kind, ResourceNodeKind::MapCactus(..))).collect();
        // As many as map 1 has of plant_xianrenzhang_01-05.
        assert_eq!(cacti.len(), 3631);
        let (mut world, address, pid) = gatherer();
        let mut cactus = cacti[0].clone();
        cactus.pos = GROUND + Vec3::Z * (cactus.kind.collider_radius() + 1.0);
        world.nodes = vec![cactus].into();
        let wood = held(&world, pid, WOOD_ITEM_ID);
        swing(&mut world, &address, pid, 0);
        assert_eq!((world.nodes[0].hp, held(&world, pid, WOOD_ITEM_ID) - wood), (270, 40));
    }

    #[test]
    fn a_far_harvest_is_ignored() {
        use crate::net::protocol::OP_HARVEST_NODE;
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, ResourceNodeKind::StoneOre, 10.0)].into();
        let bag = world.players[&pid].inventory.clone();
        // Out of a hand's reach, and a report without a shot does nothing.
        swing(&mut world, &address, pid, 0);
        let on_node = world.nodes[0].pos + Vec3::Y;
        world.apply_world_op(&address, OP_HARVEST_NODE, 1, 1, 0, on_node.to_array());
        assert_eq!((world.nodes[0].hp, &world.players[&pid].inventory), (300, &bag));
    }

    #[test]
    fn a_gun_harvest_takes_a_queued_shot() {
        use crate::net::protocol::OP_HARVEST_NODE;
        let (mut world, address, pid) = gunner_world(AKM);
        world.battle_rules.gather_multiplier = 1;
        let at = world.players[&pid].pos + Vec3::Z * 10.0;
        let mut node = node_ahead(1, ResourceNodeKind::StoneOre, 0.0);
        node.pos = at;
        world.nodes = vec![node].into();
        world.structures.clear();
        let stone = held(&world, pid, STONE_ITEM_ID);
        let report = |world: &mut ServerWorld, point: Vec3| {
            world.apply_world_op(&address, OP_HARVEST_NODE, 1, 0, 0, point.to_array());
        };
        fire(&mut world, &address, AKM);
        // A point nowhere near the node leaves it and the shot.
        report(&mut world, at + Vec3::X * 5.0);
        assert_eq!((world.nodes[0].hp, world.players[&pid].shots.len()), (300, 1));
        report(&mut world, at + Vec3::Y);
        report(&mut world, at + Vec3::Y);
        assert_eq!((world.nodes[0].hp, world.players[&pid].shots.len()), (240, 0));
        assert_eq!(held(&world, pid, STONE_ITEM_ID) - stone, 80);
        // The pellets of one shot gather once.
        fire(&mut world, &address, AKM);
        world.players.get_mut(&pid).unwrap().shots[0].hits = 8;
        report(&mut world, at + Vec3::Y);
        report(&mut world, at + Vec3::Y);
        assert_eq!(world.nodes[0].hp, 180);
    }

    #[test]
    fn a_box_pays_its_table_and_exp_only_when_it_breaks_and_stands_again() {
        use crate::sim::RIFLE_AMMO_ITEM_ID;
        let (mut world, address, pid) = gatherer();
        world.node_respawn_secs = [5.0, 5.0];
        // A toolbox has 1 HP, a red barrel 96 [observed cfg.BoxCfg], and a hand takes 22.
        world.nodes = vec![node_ahead(1, ResourceNodeKind::LootBox(2), 1.2), node_ahead(2, ResourceNodeKind::LootBox(5), 1.2)].into();
        assert_eq!([world.nodes[0].hp, world.nodes[1].hp], [1, 96]);
        // A swing reaches the first box that stands.
        let hit = |world: &mut ServerWorld, id: u16| {
            let index = world.nodes.iter().position(|node| node.id == id).unwrap();
            world.nodes.swap(0, index);
            swing(world, &address, pid, 0);
            world.nodes.swap(0, index);
        };
        let exp = world.players[&pid].battle_exp;
        let parts = held(&world, pid, 50030);
        let rounds = held(&world, pid, RIFLE_AMMO_ITEM_ID);
        let take = |world: &mut ServerWorld| {
            let id = u32::from(world.loot_drops[0].id);
            world.take_from_container(&address, ContainerKind::Drop, id, 0, 0);
        };
        hit(&mut world, 1);
        // The box leaves a pile and pays only the exp.
        assert_eq!((held(&world, pid, 50030), world.loot_drops.len()), (parts, 1));
        take(&mut world);
        assert!(held(&world, pid, 50030) >= parts + 5);
        assert!(held(&world, pid, RIFLE_AMMO_ITEM_ID) >= rounds + 12);
        assert_eq!(world.players[&pid].battle_exp, exp + 50);
        assert_eq!(world.nodes[0].respawn_secs, 5.0);
        assert!(world.pending_effects.iter().any(|effect| effect.effect_id == 289));
        assert!(world.pending_sounds.iter().any(|sound| sound.sound_id == 612));
        assert!(world.loot_drops.is_empty());
        // A broken box gives nothing.
        let bag = world.players[&pid].inventory.clone();
        hit(&mut world, 1);
        assert_eq!(world.players[&pid].inventory, bag);
        for _ in 0..4 {
            hit(&mut world, 2);
        }
        assert_eq!(world.players[&pid].inventory, bag);
        let fuel = held(&world, pid, 50038);
        hit(&mut world, 2);
        take(&mut world);
        assert!(held(&world, pid, 50038) > fuel, "a red barrel gives fuel");
        for _ in 0..5 {
            world.step_and_build_snapshots(1.0);
        }
        assert_eq!([world.nodes[0].hp, world.nodes[1].hp], [1, 96]);
    }

    #[test]
    fn a_death_is_told_to_the_victim_and_fed_to_everyone() {
        let (mut world, address, pid) = world_with_player();
        let victim_address: SocketAddr = "127.0.0.1:31043".parse().unwrap();
        let victim = world.accept_or_reject_client(victim_address, "Account_B".to_owned()).unwrap();
        let source = DamageSource { weapon: 52001, ..DamageSource::new(DamageKind::Gun, pid) };
        // Down, then dead.
        world.damage_player(source, victim, 10_000);
        world.damage_player(source, victim, 10_000);
        let packets = world.step_and_build_snapshots(1.0 / 30.0);
        let told: Vec<SocketAddr> = packets
            .iter()
            .filter(|(_, packet)| matches!(packet, PacketKind::DeathInfo(_)))
            .map(|(to, _)| *to)
            .collect();
        assert_eq!(told, [victim_address]);
        let mut fed: Vec<SocketAddr> = packets
            .iter()
            .filter(|(_, packet)| matches!(packet, PacketKind::CombatEvents { kills, .. } if !kills.is_empty()))
            .map(|(to, _)| *to)
            .collect();
        fed.sort();
        let mut both = [address, victim_address];
        both.sort();
        assert_eq!(fed, both);
        // Not anew on the next tick; only once a second after.
        let again = world.step_and_build_snapshots(1.0 / 30.0);
        assert!(!again.iter().any(|(_, packet)| matches!(packet, PacketKind::DeathInfo(_))));
    }

    #[test]
    fn a_player_kill_leaves_the_victim_dead_where_he_fell() {
        let (mut world, address, pid) = world_with_player();
        let victim_address = "127.0.0.1:31043".parse().unwrap();
        let victim_id = world
            .accept_or_reject_client(victim_address, "Account_B".to_owned())
            .unwrap();
        let attacker_pos = Vec3::new(world.terrain.spawn_xz.x, 60.0, world.terrain.spawn_xz.y);
        let victim_pos = attacker_pos + Vec3::Z * 5.0;
        {
            let attacker = world.players.get_mut(&pid).unwrap();
            attacker.pos = attacker_pos;
            attacker.has_gun = true;
            attacker.held_item_id = 52211;
            let victim = world.players.get_mut(&victim_id).unwrap();
            victim.pos = victim_pos;
            victim.velocity = Vec3::new(1.0, 2.0, 3.0);
            victim.max_hp = 130;
        }
        // He lies downed with the last of his health; the shot finishes him.
        world.go_down(DamageSource::new(DamageKind::Gun, pid), victim_id);
        let victim = world.players.get_mut(&victim_id).unwrap();
        victim.velocity = Vec3::new(1.0, 2.0, 3.0);
        victim.hp = 1;
        world.park_test_vehicles();
        let car = world.vehicles.iter_mut().find(|v| v.kind.exposes_driver_visual()).unwrap();
        car.driver_id = victim_id;
        let car_id = car.id;
        let items = [WOOD_ITEM_ID, STONE_ITEM_ID, RIFLE_AMMO_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));

        world.apply_world_op(
            &address,
            crate::net::protocol::OP_HIT_PLAYER,
            u32::from(victim_id),
            0,
            0,
            (victim_pos + Vec3::Y).to_array(),
        );

        let victim = &world.players[&victim_id];
        assert!(victim.is_dead());
        assert_eq!((victim.hp, victim.velocity, victim.pos), (0, Vec3::ZERO, victim_pos));
        assert_eq!(world.vehicles.iter().find(|v| v.id == car_id).unwrap().driver_id, 0);
        // The round that killed him is paid for, and the kill itself pays nothing.
        assert_eq!(held(&world, pid, WOOD_ITEM_ID), before[0]);
        assert_eq!(held(&world, pid, STONE_ITEM_ID), before[1]);
        assert_eq!(held(&world, pid, RIFLE_AMMO_ITEM_ID), before[2] - 1);
    }

    #[test]
    fn a_monster_kill_is_a_death_as_any_other() {
        let (mut world, _, first) = world_with_player();
        world.players.remove(&first);
        let pid = world
            .accept_or_reject_client("127.0.0.1:31043".parse().unwrap(), "Account_B".to_owned())
            .unwrap();
        let player_pos = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::Infected, player_pos + Vec3::X, 120);
        world.park_test_vehicles();
        world.vehicles[0].driver_id = pid;
        let player = world.players.get_mut(&pid).unwrap();
        player.max_hp = 130;
        player.hp = 10;
        player.velocity = Vec3::new(1.0, 2.0, 3.0);

        world.step_enemies(1.0 / 30.0, 0.0);

        let player = &world.players[&pid];
        assert!(player.is_dead());
        assert_eq!((player.hp, player.velocity, player.pos), (0, Vec3::ZERO, player_pos));
        assert_eq!(world.vehicles[0].driver_id, 0);
    }

    #[test]
    fn a_destroyed_vehicle_takes_65_hp_from_its_driver() {
        let (mut world, _, pid) = world_with_player();
        let driver_address = "127.0.0.1:31043".parse().unwrap();
        let driver_id = world
            .accept_or_reject_client(driver_address, "Account_B".to_owned())
            .unwrap();
        world.park_test_vehicles();
        let (car_id, car_pos) = (world.vehicles[0].id, world.vehicles[0].pos);
        let hit = |world: &mut ServerWorld, damage: u16| {
            world.damage_vehicle(DamageSource::new(DamageKind::Gun, pid), car_id, damage);
        };
        world.vehicles[0].driver_id = driver_id;
        world.vehicles[0].hp = 200;
        world.vehicles[0].velocity = Vec3::X;
        hit(&mut world, 184);
        assert_eq!(world.vehicles[0].hp, 16);
        assert_eq!(world.players[&driver_id].hp, 100);
        hit(&mut world, 16);
        assert_eq!((world.vehicles[0].hp, world.vehicles[0].driver_id), (0, 0));
        assert_eq!(world.vehicles[0].velocity, Vec3::ZERO);
        assert_eq!(world.players[&driver_id].hp, 35);
        let aside = (world.players[&driver_id].pos - car_pos).xz().length();
        assert!((aside - 2.8).abs() < 1e-3, "beside the wreck, not {aside} m off");
        assert_eq!(world.players[&pid].hp, 100);
        let effect = world.pending_effects.last().unwrap();
        assert_eq!((effect.effect_id, effect.target_player_id), (39, pid));
        assert_eq!(world.pending_sounds.last().unwrap().sound_id, 274);

        // A driver with 65 HP or less dies of it, velocity untouched.
        world.vehicles[0].driver_id = driver_id;
        world.vehicles[0].hp = 4;
        let driver = world.players.get_mut(&driver_id).unwrap();
        driver.max_hp = 130;
        driver.hp = 65;
        driver.velocity = Vec3::new(1.0, 2.0, 3.0);
        hit(&mut world, 4);
        let driver = &world.players[&driver_id];
        assert!(driver.is_dead());
        assert_eq!((driver.hp, driver.velocity), (0, Vec3::new(1.0, 2.0, 3.0)));
    }

    #[test]
    fn every_server_spawn_takes_hp_and_fuel_from_cfg() {
        use crate::world_physics::VehicleKind;
        fn check(world: &ServerWorld, from: &str) {
            assert!(!world.vehicles.is_empty(), "{from}");
            assert!(from == "a GM spawn" || world.vehicles.iter().all(|v| v.kind.is_watercraft()), "{from}");
            for v in &world.vehicles {
                let row = world.tables.vehicles.iter().find(|row| row.id == v.cfg_id).unwrap();
                assert_eq!(
                    (v.hp as f32, v.max_hp as f32, v.fuel, v.max_fuel, v.fuel_consume),
                    (row.max_hp, row.max_hp, row.max_fuel, row.max_fuel, row.fuel_consume),
                    "{from}: {:?}",
                    v.kind
                );
            }
        }
        let (mut world, _, _) = world_with_player();
        assert!(world.vehicles.is_empty() && world.loot_drops.is_empty(), "nothing lies or stands at the spawn");
        world.configure_battle_session(6, BattleModeRules::default());
        check(&world, "a map switch");
        assert!(world.loot_drops.is_empty());
        world.vehicles.clear();
        world.gm_spawn_vehicle(VehicleKind::ArmoredTank.vehicle_cfg_id());
        check(&world, "a GM spawn");
    }

    #[test]
    fn every_vehicle_with_a_model_spawns() {
        const WITH_MODEL: [i32; 28] = [
            86001, 86002, 86008, 86009, 86011, 86013, 86014, 86017, 86021, 86024, 86025, 86026, 86027,
            86031, 86042, 86043, 86047, 86049, 86100, 86101, 86202, 86210, 86211, 86214, 86300, 86310,
            86313, 86400,
        ];
        // The GLB of these rows' `abPath` is not installed. 87777 has no `abPath`.
        const WITHOUT_MODEL: [i32; 112] = [
            86000, 86003, 86004, 86005, 86006, 86007, 86010, 86012, 86015, 86016, 86018, 86019, 86020,
            86022, 86023, 86028, 86029, 86030, 86032, 86033, 86034, 86035, 86036, 86038, 86039, 86041,
            86044, 86050, 86060, 86061, 86063, 86064, 86065, 86102, 86103, 86104, 86105, 86106, 86200,
            86201, 86203, 86204, 86205, 86206, 86207, 86212, 86213, 86215, 86216, 86217, 86218, 86219,
            86220, 86224, 86226, 86230, 86231, 86233, 86234, 86301, 86302, 86303, 86304, 86305, 86306,
            86307, 86308, 86309, 86311, 86312, 86314, 86315, 86316, 86317, 86318, 86319, 86320, 86321,
            86322, 86323, 86324, 86325, 86326, 86327, 86328, 86329, 86330, 86331, 86332, 86333, 86342,
            86351, 86352, 86353, 86354, 86357, 86358, 86359, 86360, 86361, 86362, 86363, 86364, 86366,
            86367, 86368, 86369, 86370, 86401, 86403, 87777, 87778,
        ];
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr().unwrap(), "3.14.0.0", "Account_A", 0).unwrap();
        let (_, from) = server.recv_from(&mut [0_u8; 2048]).unwrap();
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        let tables = world.tables.clone();
        let models = crate::config::resolve_assets_root().join("models");

        let (mut with_model, mut without_model) = (Vec::new(), Vec::new());
        for (seq, row) in (10_u32..).zip(&tables.vehicles) {
            world.vehicles.clear();
            world.gm_spawn_vehicle(row.id);
            let spawned = world.vehicles.first().unwrap_or_else(|| panic!("{}: not spawned", row.id)).clone();
            assert_eq!(
                (spawned.cfg_id, spawned.hp as f32, spawned.max_hp as f32, spawned.fuel, spawned.max_fuel),
                (row.id, row.max_hp, row.max_hp, row.max_fuel, row.max_fuel),
            );
            assert_eq!(world.vehicle_combat.vehicle(row.id).map(|spec| spec.max_hp), Some(spawned.max_hp));
            assert!((spawned.pos.xz().distance(at.xz()) - 8.0).abs() < 1e-2, "{}: {}", row.id, spawned.pos);

            let snapshot = world
                .build_snapshots(&[])
                .into_iter()
                .map(|(_, kind)| kind)
                .find(|kind| matches!(kind, PacketKind::WorldStateSync { .. }))
                .unwrap();
            server.send_to(&encode_packet(&PacketEnvelope { seq, kind: snapshot }), from).unwrap();
            client.poll_receive("Account_A", "3.14.0.0", 0);
            let seen = &client.vehicles[&spawned.id];
            assert_eq!(
                (seen.cfg_id, seen.kind, &seen.glb_stem, seen.hp, seen.max_hp, seen.max_fuel, seen.fuel_consume),
                (row.id, spawned.kind, &spawned.glb_stem, spawned.hp, spawned.max_hp, row.max_fuel, row.fuel_consume),
            );

            if models.join(format!("{}.glb", seen.glb_stem)).is_file() {
                with_model.push(row.id);
            } else {
                without_model.push(row.id);
            }
            // Past `u16`, and no `[K]` skin of its chassis replaces the model.
            if row.id == 86400 {
                assert_eq!((seen.hp, seen.kind), (200_000, crate::world_physics::VehicleKind::GunshipHeli));
                assert_eq!(&*seen.glb_stem, "npc_wuzhuangzhishengji_1");
            }
            if row.id == 86300 {
                use crate::boss_vehicles::{HuracanSkinRegistry, resolve_active_vehicle_model};
                let skins = HuracanSkinRegistry::default();
                assert_eq!(seen.kind, crate::world_physics::VehicleKind::HuracanSportsCar);
                assert_eq!(resolve_active_vehicle_model(seen, None, Some(&skins), None).0, "moto_saiche");
            }
        }
        with_model.sort_unstable();
        without_model.sort_unstable();
        assert_eq!(with_model, WITH_MODEL);
        assert_eq!(without_model, WITHOUT_MODEL);
    }

    #[test]
    fn a_vehicle_is_no_way_through_a_wall() {
        use crate::net::protocol::{NOTICE_NO_WAY_OUT, OP_ENTER_EXIT_VEHICLE};
        use crate::world_physics::VehicleKind;
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        // A wall that runs along z at `x`, or along x at `z`.
        let wall = |id, x: f32, z: f32| {
            let mut part = structure(id, 999, BuildPieceKind::Wall, 1, at + Vec3::new(x, 0.0, z));
            part.yaw_deg = u16::from(x != 0.0) * 90;
            part
        };
        world.gm_spawn_vehicle(VehicleKind::OffroadJeep.vehicle_cfg_id());
        (world.vehicles[0].pos, world.vehicles[0].yaw) = (at, 0.0);
        let id = u32::from(world.vehicles[0].id);
        let interact = |world: &mut ServerWorld, from: Option<Vec3>| {
            if let Some(from) = from {
                world.players.get_mut(&pid).unwrap().pos = from;
            }
            world.pending_notices.clear();
            world.apply_world_op(&address, OP_ENTER_EXIT_VEHICLE, id, 0, 0, [0.0; 3]);
            (world.vehicles[0].driver_id == pid, world.players[&pid].pos - at)
        };
        // Not entered through a wall.
        world.structures = vec![wall(1, 1.6, 0.0)];
        assert!(!interact(&mut world, Some(at + Vec3::X * 3.5)).0);
        // Nor left through one: out on the other side, then behind.
        assert!(interact(&mut world, Some(at - Vec3::X * 2.0)).0);
        let (inside, out) = interact(&mut world, None);
        assert!(!inside && out.x < -2.0, "{out}");
        assert!(interact(&mut world, None).0);
        world.structures.push(wall(2, -1.6, 0.0));
        let (inside, out) = interact(&mut world, None);
        assert!(!inside && out.z < -2.0, "{out}");
        // Walled in on all three sides, the driver stays, and is told.
        assert!(interact(&mut world, Some(at - Vec3::Z * 2.5)).0);
        world.structures.push(wall(3, 0.0, -2.6));
        assert!(interact(&mut world, None).0);
        assert_eq!(world.pending_notices, [(pid, NOTICE_NO_WAY_OUT, 0)]);
        // A wreck throws its driver out no further than he could get out by himself.
        world.structures = vec![wall(1, 1.6, 0.0)];
        let (car, hp) = (world.vehicles[0].id, world.vehicles[0].hp);
        world.damage_vehicle(DamageSource::new(DamageKind::Wreck, pid), car, hp as u16);
        assert!(world.players[&pid].pos.x - at.x < -2.0, "{}", world.players[&pid].pos - at);
    }

    #[test]
    fn a_crafted_vehicle_item_is_set_out_and_kept_in_the_save() {
        use crate::net::protocol::{NOTICE_CANNOT_PLACE, OP_BAG_ACTION};
        const MOTORCYCLE: i32 = 86300;
        let (mut world, address, pid) = world_with_player();
        // Its drawing needs no learning, and a workbench of level 3 makes it.
        let drawing = world.craft_catalog.drawing(57290).unwrap().clone();
        assert_eq!(drawing.target_item_id, MOTORCYCLE);
        assert!(!world.players[&pid].craft_context.is_locked(&drawing));
        assert!(!world.craft_catalog.makes_account_item(&drawing));
        world.vehicles.clear();
        let player = world.players.get_mut(&pid).unwrap();
        (player.grounded, player.yaw) = (true, 0.0);
        let at = player.pos;
        world.structures = vec![structure(7, pid, BuildPieceKind::Workbench, 3, at + Vec3::X * 2.0)];
        for material in &drawing.material {
            set_items(&mut world, pid, material.item_id, material.num);
        }
        assert!(accepted(world.apply_craft_request(&address, 1, drawing.id, 1, 7)));
        world.step_and_build_snapshots(f32::from(u8::try_from(drawing.need_time).unwrap()) + 0.1);
        assert_eq!(held(&world, pid, MOTORCYCLE), 1);
        world.structures.clear();
        set_items(&mut world, pid, MOTORCYCLE, 2);
        let set_out = |world: &mut ServerWorld| {
            world.pending_notices.clear();
            world.apply_world_op(&address, OP_BAG_ACTION, MOTORCYCLE as u32, BagAction::Use as u8, 1, [0.0; 3]);
            (world.vehicles.len(), held(world, pid, MOTORCYCLE))
        };
        // Not into a wall ahead, which is said.
        world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 2.0)];
        assert_eq!(set_out(&mut world), (0, 2));
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)]);
        world.structures.clear();
        // Nor onto somebody who stands there.
        let guest = world.accept_or_reject_client("127.0.0.1:31044".parse().unwrap(), "Guest".to_owned()).unwrap();
        world.players.get_mut(&guest).unwrap().pos = at + Vec3::Z * 3.0;
        assert_eq!(set_out(&mut world), (0, 2));
        world.players.get_mut(&guest).unwrap().pos = at + Vec3::X * 40.0;
        assert_eq!(set_out(&mut world), (1, 1));
        let bike = world.vehicles[0].clone();
        assert_eq!((bike.cfg_id, bike.hp), (MOTORCYCLE, bike.max_hp));
        assert!(bike.pos.z > at.z + 1.5 && (bike.pos.x - at.x).abs() < 1e-3, "{}", bike.pos - at);
        // Not onto the first one.
        assert_eq!(set_out(&mut world), (1, 1));
        // The save has it, and restoring puts it back once.
        world.vehicles[0].hp = 40;
        let save = world.export_saved_base(pid);
        assert_eq!(save.deployed_vehicles.len(), 1);
        world.vehicles.clear();
        world.import_saved_base(&save).unwrap();
        world.import_saved_base(&save).unwrap();
        assert_eq!(world.vehicles.iter().map(|v| (v.cfg_id, v.hp, v.pos)).collect::<Vec<_>>(), [(MOTORCYCLE, 40, bike.pos)]);
        // A wreck is not kept.
        world.vehicles[0].hp = 0;
        assert!(world.export_saved_base(pid).deployed_vehicles.is_empty());

        // No more than four stand at once; a wreck makes room.
        use crate::net::protocol::NOTICE_VEHICLE_LIMIT;
        world.vehicles.clear();
        set_items(&mut world, pid, MOTORCYCLE, 6);
        let turn = |world: &mut ServerWorld, quarter: u8| {
            world.players.get_mut(&pid).unwrap().yaw = f32::from(quarter) * std::f32::consts::FRAC_PI_2;
            set_out(world)
        };
        for quarter in 0..4 {
            assert_eq!(turn(&mut world, quarter).0, usize::from(quarter) + 1);
        }
        let bag = held(&world, pid, MOTORCYCLE);
        assert_eq!(turn(&mut world, 0), (4, bag));
        assert_eq!(world.pending_notices, [(pid, NOTICE_VEHICLE_LIMIT, 4)]);
        world.vehicles[0].hp = 0;
        world.vehicles[0].pos += Vec3::Y * 100.0;
        assert_eq!(turn(&mut world, 0), (5, bag - 1));
    }

    #[test]
    fn repairing_a_vehicle_spends_its_cfg_fix_list_and_restores_full_hp() {
        use crate::net::protocol::OP_REPAIR_VEHICLE;
        use crate::world_physics::VehicleKind;
        let (mut world, address, pid) = world_with_player();
        world.park_test_vehicles();
        let car = world.vehicles.iter().position(|v| v.kind == VehicleKind::OffroadJeep).unwrap();
        let other = world.vehicles.iter().position(|v| v.kind == VehicleKind::ArmoredTank).unwrap();
        let car_id = u32::from(world.vehicles[car].id);
        let other_id = u32::from(world.vehicles[other].id);
        world.players.get_mut(&pid).unwrap().pos = world.vehicles[car].pos;
        let (max_hp, max_fuel) = (world.vehicles[car].max_hp, world.vehicles[car].max_fuel);
        let repair = |world: &mut ServerWorld, id: u32| {
            world.apply_world_op(&address, OP_REPAIR_VEHICLE, id, 0, 0, [0.0; 3]);
        };
        // cfg.VehicleCfg 86001 fixMaterials.
        let fix = [(50030, 150), (50010, 120), (56008, 18), (50047, 18)];
        let stock = |world: &ServerWorld| fix.map(|(item, _)| held(world, pid, item));
        for (item, num) in fix {
            set_items(&mut world, pid, item, num * 3);
        }
        assert_eq!((max_hp, max_fuel), (10_000, 1000.0));

        world.vehicles[car].hp = 100;
        world.vehicles[car].fuel = 200.0;
        repair(&mut world, car_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[car].fuel), (max_hp, 350.0));
        assert_eq!(stock(&world), [300, 240, 36, 36]);

        // Full HP with a tank that is not full is still charged the whole list.
        world.vehicles[car].fuel = max_fuel - 10.0;
        repair(&mut world, car_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[car].fuel), (max_hp, max_fuel));
        assert_eq!(stock(&world), [150, 120, 18, 18]);

        // A whole vehicle with a full tank is refused.
        repair(&mut world, car_id);
        assert_eq!(stock(&world), [150, 120, 18, 18]);

        // Nothing is repaired from afar, named or not.
        let near = world.players[&pid].pos;
        world.players.get_mut(&pid).unwrap().pos = near + Vec3::X * 900.0;
        world.vehicles[car].hp = 100;
        repair(&mut world, car_id);
        assert_eq!((world.vehicles[car].hp, stock(&world)), (100, [150, 120, 18, 18]));
        world.players.get_mut(&pid).unwrap().pos = near;

        // The named vehicle is only a candidate: the nearest one is repaired. A wreck comes back.
        world.vehicles[car].hp = 0;
        world.vehicles[other].hp = 100;
        repair(&mut world, other_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[other].hp), (max_hp, 100));
        assert_eq!(stock(&world), [0; 4]);

        // One short of any material: nothing is spent and nothing is restored.
        world.vehicles[car].hp = 180;
        for (item, num) in fix {
            set_items(&mut world, pid, item, num);
        }
        set_items(&mut world, pid, 50047, 17);
        repair(&mut world, car_id);
        assert_eq!(world.vehicles[car].hp, 180);
        assert_eq!(stock(&world), [150, 120, 18, 17]);
    }

    /// A player who stands on nothing in an empty world, with no map walls in the way.
    fn bare_world() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.grounded) = (Vec3::Y * 20.0, true);
        (world, address, pid)
    }

    #[test]
    fn only_its_living_builder_who_gets_at_it_works_a_door() {
        use crate::net::protocol::{NOTICE_NO_PRIVILEGES, OP_TOGGLE_DOOR};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let door = |owner, metres| structure(1, owner, BuildPieceKind::Door, 1, at + Vec3::Z * metres);
        let toggle = |world: &mut ServerWorld| {
            world.apply_world_op(&address, OP_TOGGLE_DOOR, 1, 0, 0, [0.0; 3]);
            world.structures.iter().find(|s| s.id == 1).unwrap().is_open
        };
        // Its builder opens and shuts it, also in its frame, and a double door.
        for kind in [BuildPieceKind::Door, BuildPieceKind::DoubleDoor] {
            let mut part = door(pid, 3.0);
            part.kind = kind;
            world.structures = vec![part, structure(2, pid, BuildPieceKind::DoorFrame, 1, at + Vec3::Z * 3.0)];
            assert!(toggle(&mut world), "{kind:?}");
            assert!(!toggle(&mut world), "{kind:?}");
        }
        // Nobody else's, which is said.
        world.structures = vec![door(999, 3.0)];
        world.pending_notices.clear();
        assert!(!toggle(&mut world));
        assert_eq!(world.pending_notices, [(pid, NOTICE_NO_PRIVILEGES, 0)]);
        // Not from afar, not through a wall, and not by the dead.
        world.structures = vec![door(pid, 8.0)];
        assert!(!toggle(&mut world));
        world.structures = vec![door(pid, 4.0), structure(2, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 2.0)];
        assert!(!toggle(&mut world));
        world.structures = vec![door(pid, 3.0)];
        world.players.get_mut(&pid).unwrap().hp = 0;
        assert!(!toggle(&mut world));
        // Nothing but a door opens.
        world.players.get_mut(&pid).unwrap().hp = 100;
        world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 3.0)];
        assert!(!toggle(&mut world));
    }

    #[test]
    fn only_its_builder_who_gets_at_it_fuels_and_switches_a_generator() {
        use crate::net::protocol::{NOTICE_NO_PRIVILEGES, OP_REFUEL_OR_TOGGLE_POWER};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let generator = |id, owner, metres| structure(id, owner, BuildPieceKind::Generator, 1, at + Vec3::Z * metres);
        let wall = structure(9, 999, BuildPieceKind::Wall, 1, at + Vec3::Z * 2.0);
        // Whether the switch of generator 1, which is on, was turned off.
        let switched = |world: &mut ServerWorld, parts: Vec<ReplicatedStructure>, target: u32| {
            world.structures = parts;
            (world.generator_fuels, world.generator_active) = ([(1, 900.0)].into(), [(1, true)].into());
            world.pending_notices.clear();
            world.apply_world_op(&address, OP_REFUEL_OR_TOGGLE_POWER, target, 0, 0, [0.0; 3]);
            !world.generator_active[&1]
        };
        for target in [1, 0, 77] {
            assert!(switched(&mut world, vec![generator(1, pid, 4.0)], target), "target {target}");
            assert!(!switched(&mut world, vec![generator(1, pid, 900.0)], target), "far, target {target}");
            assert!(!switched(&mut world, vec![generator(1, pid, 4.0), wall.clone()], target), "walled, target {target}");
            assert!(!switched(&mut world, vec![generator(1, 999, 4.0)], target), "another's, target {target}");
            assert_eq!(world.pending_notices, [(pid, NOTICE_NO_PRIVILEGES, 0)], "target {target}");
        }
        world.players.get_mut(&pid).unwrap().hp = 0;
        assert!(!switched(&mut world, vec![generator(1, pid, 4.0)], 1), "the dead");
    }

    #[test]
    fn a_device_that_runs_into_a_wall_is_not_worked_from_outside_its_room() {
        let (mut world, _, pid) = bare_world();
        for item in [WOOD_ITEM_ID, STONE_ITEM_ID, IRON_ITEM_ID] {
            set_items(&mut world, pid, item, 2000);
        }
        // A closed room on a foundation, and in it a workbench whose box runs into two walls.
        let centre = world.players[&pid].pos;
        let deck = centre + Vec3::Y * 2.0;
        let mut bench = structure(1, pid, BuildPieceKind::Workbench, 1, deck + Vec3::new(1.0, 0.0, 1.0));
        bench.hp = 10;
        world.structures = closed_room(deck);
        world.structures.push(structure(800, 999, BuildPieceKind::Foundation, 1, centre));
        world.structures.push(bench);
        let repaired_from = |world: &mut ServerWorld, feet: Vec3| {
            world.players.get_mut(&pid).unwrap().pos = feet;
            world.op_repair_build(pid, 1);
            let bench = world.structures.iter_mut().find(|s| s.id == 1).unwrap();
            std::mem::replace(&mut bench.hp, 10) > 10
        };
        // From the ground all round the foundation, clear of the walls.
        for x in -28..=28_i8 {
            for z in -28..=28_i8 {
                let off = Vec3::new(f32::from(x) * 0.25, -2.0, f32::from(z) * 0.25);
                if off.x.abs() < 2.7 && off.z.abs() < 2.7 {
                    continue;
                }
                assert!(!repaired_from(&mut world, centre + off), "from {off}");
            }
        }
        // In the room it is.
        assert!(repaired_from(&mut world, deck - Vec3::new(1.0, 0.0, 1.0)));
    }

    #[test]
    fn the_server_puts_a_wall_door_or_ceiling_into_a_socket_only() {
        use crate::net::protocol::{NOTICE_CANNOT_PLACE, OP_PLACE_BUILD};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        for item in [WOOD_ITEM_ID, STONE_ITEM_ID, IRON_ITEM_ID] {
            set_items(&mut world, pid, item, 5000);
        }
        // A foundation whose deck is the ground here, and the player south of it.
        let centre = at + Vec3::new(0.0, -2.0, 5.0);
        let deck = centre + Vec3::Y * 2.0;
        world.structures = vec![structure(901, pid, BuildPieceKind::Foundation, 1, centre)];
        let place = |world: &mut ServerWorld, kind, pos: Vec3, yaw: u32| {
            world.pending_notices.clear();
            let before = world.structures.len();
            let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: yaw, param_a: 0, param_b: 0, arg: part_id(kind, 1), pos: pos.to_array() };
            world.apply_world_request(&address, request);
            world.structures.len() > before
        };
        let refused = |world: &mut ServerWorld, kind, pos: Vec3, yaw: u32| {
            let held = world.players[&pid].inventory.counts().clone();
            assert!(!place(world, kind, pos, yaw), "{kind:?} at {pos}");
            assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)], "{kind:?} at {pos}");
            assert_eq!(*world.players[&pid].inventory.counts(), held);
        };
        let edge = deck + Vec3::Z * 2.0;
        refused(&mut world, BuildPieceKind::Wall, edge + Vec3::Y * 9.0, 0);
        refused(&mut world, BuildPieceKind::Door, edge, 0);
        // Across its socket, or beside it.
        refused(&mut world, BuildPieceKind::Wall, edge, 90);
        refused(&mut world, BuildPieceKind::Wall, edge - Vec3::Z * 0.61, 0);
        assert!(place(&mut world, BuildPieceKind::DoorFrame, edge, 0));
        refused(&mut world, BuildPieceKind::Door, edge - Vec3::Z * 0.61, 0);
        refused(&mut world, BuildPieceKind::Door, edge, 90);
        assert!(place(&mut world, BuildPieceKind::Door, edge, 0));
        refused(&mut world, BuildPieceKind::Roof, deck + Vec3::new(4.0, 4.0, 0.0), 0);
        assert!(place(&mut world, BuildPieceKind::Roof, deck + Vec3::Y * 4.0, 0));
    }

    /// Puts a part down by the client's request and says whether it stands, with what was told.
    fn put(world: &mut ServerWorld, address: &SocketAddr, kind: BuildPieceKind, pos: Vec3) -> (bool, Vec<u8>) {
        use crate::net::protocol::OP_PLACE_BUILD;
        world.pending_notices.clear();
        let before = world.structures.len();
        let arg = part_id(kind, 1);
        let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg, pos: pos.to_array() };
        world.apply_world_request(address, request);
        (world.structures.len() > before, world.pending_notices.iter().map(|notice| notice.1).collect())
    }

    /// Two foundations north of the player, whose decks are the ground he stands on.
    fn two_decks(world: &mut ServerWorld, pid: u16) -> Vec3 {
        let deck = world.players[&pid].pos + Vec3::Z * 5.0;
        for (id, x) in [(901, 0.0), (902, 4.0)] {
            let centre = deck + Vec3::new(x, -2.0, 0.0);
            world.structures.push(structure(id, pid, BuildPieceKind::Foundation, 1, centre));
        }
        deck
    }

    #[test]
    fn a_sleeping_bag_is_crafted_from_thirty_cloth() {
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, CLOTH_ITEM_ID, 30);
        assert!(accepted(world.apply_craft_request(&address, 1, 57169, 1, -1)));
        world.step_and_build_snapshots(8.1);
        assert_eq!((held(&world, pid, 26022), held(&world, pid, CLOTH_ITEM_ID)), (1, 0));
    }

    #[test]
    fn bag_and_bed_place_and_survive_a_save() {
        use crate::net::protocol::{NOTICE_CANNOT_PLACE, OP_ROTATE_BUILD};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let deck = two_decks(&mut world, pid);
        set_items(&mut world, pid, 26022, 1);
        set_items(&mut world, pid, 26030, 1);
        // The bed only on a foundation or floor, the bag anywhere.
        let off = at - Vec3::X * 6.0;
        assert_eq!(put(&mut world, &address, BuildPieceKind::Bed, off), (false, vec![NOTICE_CANNOT_PLACE]));
        assert_eq!(put(&mut world, &address, BuildPieceKind::Bed, deck + Vec3::Y), (false, vec![NOTICE_CANNOT_PLACE]));
        assert!(put(&mut world, &address, BuildPieceKind::Bed, deck).0);
        assert!(put(&mut world, &address, BuildPieceKind::SleepingBag, off).0);
        assert_eq!((held(&world, pid, 26022), held(&world, pid, 26030)), (0, 0));
        // The bed turns where it stands, the bag does not.
        let ids: Vec<u32> = world.structures[2..].iter().map(|part| part.id).collect();
        for &id in &ids {
            world.apply_world_op(&address, OP_ROTATE_BUILD, id, 0, 0, [0.0; 3]);
        }
        let stood = |world: &ServerWorld| {
            let mut parts: Vec<_> = world.structures.iter().filter(|part| part.kind != BuildPieceKind::Foundation)
                .map(|part| (part.kind, part.pos, part.yaw_deg, part.hp, part.max_hp))
                .collect();
            parts.sort_by_key(|part| part.0 as u8);
            parts
        };
        let kept = stood(&world);
        assert_eq!(
            kept,
            [(BuildPieceKind::SleepingBag, off, 0, 600, 600), (BuildPieceKind::Bed, deck, 90, 2800, 2800)]
        );
        let path = save_file("bag_and_bed");
        let _ = std::fs::remove_file(&path);
        world.save_base_to(pid, &path).unwrap();
        let saved = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let (mut again, _, _) = bare_world();
        again.import_saved_base(&saved).unwrap();
        assert_eq!(stood(&again), kept);
    }

    #[test]
    fn a_sixth_bag_and_a_third_bed_are_refused() {
        use crate::net::protocol::NOTICE_BUILD_LIMIT;
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let deck = two_decks(&mut world, pid);
        set_items(&mut world, pid, 26022, 7);
        set_items(&mut world, pid, 26030, 3);
        // Another player's do not count.
        world.structures.push(structure(903, 999, BuildPieceKind::SleepingBag, 1, at - Vec3::Z * 9.0));
        let spot = |n: u8| at + Vec3::new(f32::from(n) * 3.0 - 8.0, 0.0, -5.0);
        for n in 0..5 {
            assert!(put(&mut world, &address, BuildPieceKind::SleepingBag, spot(n)).0, "bag {n}");
        }
        assert_eq!(put(&mut world, &address, BuildPieceKind::SleepingBag, spot(5)), (false, vec![NOTICE_BUILD_LIMIT]));
        assert_eq!(held(&world, pid, 26022), 2);
        for offset in [Vec3::Z * -0.9, Vec3::Z * 0.9] {
            assert!(put(&mut world, &address, BuildPieceKind::Bed, deck + offset).0, "{offset}");
        }
        let third = deck + Vec3::X * 4.0;
        assert_eq!(put(&mut world, &address, BuildPieceKind::Bed, third), (false, vec![NOTICE_BUILD_LIMIT]));
        assert_eq!(held(&world, pid, 26030), 1);
        // With one bag gone there is room for another.
        let gone = world.structures.iter().position(|part| part.owner_id == pid && part.kind == BuildPieceKind::SleepingBag);
        world.structures.remove(gone.unwrap());
        assert!(put(&mut world, &address, BuildPieceKind::SleepingBag, spot(5)).0);
    }

    /// A room of another player: four walls round `centre` and a ceiling on them.
    fn closed_room(centre: Vec3) -> Vec<ReplicatedStructure> {
        let part = |id, kind, offset: Vec3, rot| {
            let mut part = structure(id, 999, kind, 1, centre + offset);
            part.yaw_deg = rot;
            part
        };
        vec![
            part(801, BuildPieceKind::Wall, Vec3::Z * 2.0, 0),
            part(802, BuildPieceKind::Wall, Vec3::NEG_Z * 2.0, 0),
            part(803, BuildPieceKind::Wall, Vec3::X * 2.0, 90),
            part(804, BuildPieceKind::Wall, Vec3::NEG_X * 2.0, 90),
            part(805, BuildPieceKind::Roof, Vec3::Y * 4.0, 0),
        ]
    }

    #[test]
    fn nothing_is_put_moved_turned_or_painted_in_a_room_one_cannot_see_into() {
        use crate::net::protocol::{
            NOTICE_CANNOT_PLACE, OP_CHANGE_BUILDING_SKIN, OP_MOVE_BUILDING, OP_PLACE_BUILD, OP_ROTATE_BUILD,
        };
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        set_items(&mut world, pid, WOOD_ITEM_ID, 500);
        set_items(&mut world, pid, STONE_ITEM_ID, 500);
        set_items(&mut world, pid, IRON_ITEM_ID, 500);
        let inside = at + Vec3::X * 8.0;
        let outside = at + Vec3::X * 2.0;
        // The player's own workbench beside him, and a wall of his that a turn takes.
        let mut room = closed_room(inside);
        room.push(structure(901, pid, BuildPieceKind::Workbench, 1, at + Vec3::Z * 3.0));
        world.structures = room.clone();
        let furnace = part_id(BuildPieceKind::Furnace, 1);
        let (item, num) = crate::sim::building::place_cost(&world.tables, BuildPieceKind::Furnace, 1).unwrap();
        set_items(&mut world, pid, item, num);
        let place = |world: &mut ServerWorld, pos: Vec3| {
            world.pending_notices.clear();
            let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg: furnace, pos: pos.to_array() };
            world.apply_world_request(&address, request);
            world.structures.len()
        };
        assert_eq!(place(&mut world, inside), room.len());
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)]);
        assert_eq!(held(&world, pid, item), num);
        world.pending_notices.clear();
        world.apply_world_op(&address, OP_MOVE_BUILDING, 901, 0, 0, inside.to_array());
        assert_eq!(world.structures[5].pos, at + Vec3::Z * 3.0);
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)]);
        // In the open both are done.
        world.apply_world_op(&address, OP_MOVE_BUILDING, 901, 0, 0, outside.to_array());
        assert_eq!(world.structures[5].pos, outside);
        assert_eq!(place(&mut world, at + Vec3::Z * 6.0), room.len() + 1);
        // An own part inside is not turned, painted or carried out through a wall.
        let mut own = structure(902, pid, BuildPieceKind::Wall, 1, inside);
        own.yaw_deg = 90;
        world.structures = closed_room(inside);
        world.structures.push(own);
        let worked = |world: &mut ServerWorld| {
            world.apply_world_op(&address, OP_ROTATE_BUILD, 902, 0, 0, [0.0; 3]);
            world.apply_world_op(&address, OP_CHANGE_BUILDING_SKIN, 902, 0, 7, [0.0; 3]);
            (world.structures.iter().find(|s| s.id == 902).unwrap().yaw_deg, world.structure_skins.get(&902).copied())
        };
        assert_eq!(worked(&mut world), (90, None));
        world.apply_world_op(&address, OP_MOVE_BUILDING, 902, 0, 0, outside.to_array());
        assert_eq!(world.structures.iter().find(|s| s.id == 902).unwrap().pos, inside);
        // From inside they are.
        world.players.get_mut(&pid).unwrap().pos = inside - Vec3::X * 1.2;
        assert_ne!(worked(&mut world), (1, None));
    }

    #[test]
    fn a_door_does_not_shut_on_anybody() {
        use crate::net::protocol::{NOTICE_DOORWAY_TAKEN, OP_TOGGLE_DOOR};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        let guest = world.accept_or_reject_client("127.0.0.1:31043".parse().unwrap(), "Guest".to_owned()).unwrap();
        let doorway = at + Vec3::Z * 2.0;
        let mut door = structure(1, pid, BuildPieceKind::Door, 1, doorway);
        door.is_open = true;
        world.structures = vec![door, structure(2, pid, BuildPieceKind::DoorFrame, 1, doorway)];
        let shut = |world: &mut ServerWorld| {
            world.pending_notices.clear();
            world.apply_world_op(&address, OP_TOGGLE_DOOR, 1, 0, 0, [0.0; 3]);
            !world.structures[0].is_open
        };
        for off in [-0.3, -0.05, 0.05, 0.3] {
            let feet = doorway + Vec3::Z * off;
            world.players.get_mut(&guest).unwrap().pos = feet;
            assert!(!shut(&mut world), "guest at {off}");
            assert_eq!(world.pending_notices, [(pid, NOTICE_DOORWAY_TAKEN, 0)]);
            assert_eq!(world.players[&guest].pos, feet);
        }
        world.players.get_mut(&guest).unwrap().pos = doorway + Vec3::Z * 1.0;
        assert!(shut(&mut world));
    }

    #[test]
    fn a_part_is_not_put_out_of_reach() {
        use crate::net::protocol::{NOTICE_CANNOT_PLACE, OP_PLACE_BUILD};
        let (mut world, address, pid) = bare_world();
        set_items(&mut world, pid, WOOD_ITEM_ID, 500);
        let at = world.players[&pid].pos;
        let place = |world: &mut ServerWorld, pos: Vec3| {
            let arg = part_id(BuildPieceKind::Foundation, 1);
            let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg, pos: pos.to_array() };
            world.apply_world_request(&address, request);
            world.structures.len()
        };
        for pos in [at + Vec3::Z * 24.1, at + Vec3::Z * 900.0, at + Vec3::Y * 40.0, Vec3::splat(f32::NAN)] {
            world.pending_notices.clear();
            assert_eq!(place(&mut world, pos), 0, "{pos}");
            assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLACE, 0)], "{pos}");
            assert_eq!(held(&world, pid, WOOD_ITEM_ID), 500);
        }
        assert_eq!(place(&mut world, at + Vec3::Z * 22.0), 1);
    }

    #[test]
    fn nothing_is_upgraded_repaired_or_demolished_through_a_wall() {
        use crate::net::protocol::{OP_DEMOLISH_BUILD, OP_REPAIR_BUILD, OP_UPGRADE_BUILD};
        let (mut world, address, pid) = bare_world();
        let at = world.players[&pid].pos;
        for item in [WOOD_ITEM_ID, STONE_ITEM_ID, IRON_ITEM_ID] {
            set_items(&mut world, pid, item, 2000);
        }
        // What of the part behind the screen was changed: its tier, HP and whether it stands.
        let worked = |world: &mut ServerWorld, screen: Option<ReplicatedStructure>, op: u8| {
            let mut part = structure(1, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 4.0);
            part.hp = 10;
            world.structures = [Some(part), screen].into_iter().flatten().collect();
            world.apply_world_op(&address, op, 1, 0, 0, [0.0; 3]);
            world.structures.iter().find(|s| s.id == 1).map(|s| (s.tier, s.hp))
        };
        let screen = |kind, offset: Vec3| Some(structure(2, 999, kind, 1, at + Vec3::Z * 2.0 + offset));
        for op in [OP_UPGRADE_BUILD, OP_REPAIR_BUILD, OP_DEMOLISH_BUILD] {
            let before = world.players[&pid].inventory.counts().clone();
            assert_eq!(worked(&mut world, screen(BuildPieceKind::Wall, Vec3::ZERO), op), Some((1, 10)), "op {op}");
            assert_eq!(*world.players[&pid].inventory.counts(), before, "op {op}");
            // In the open, over a fence and through a doorway it is.
            for way in [None, screen(BuildPieceKind::Fence, Vec3::ZERO), screen(BuildPieceKind::DoorFrame, Vec3::ZERO)] {
                assert_ne!(worked(&mut world, way.clone(), op), Some((1, 10)), "op {op} past {way:?}");
            }
        }
        // A foundation from on top of it, and from the ground beside.
        for feet in [at, at + Vec3::new(3.5, -1.5, 0.0)] {
            world.players.get_mut(&pid).unwrap().pos = feet;
            let mut found = structure(1, pid, BuildPieceKind::Foundation, 1, at - Vec3::Y * 2.0);
            found.hp = 10;
            world.structures = vec![found];
            world.apply_world_op(&address, OP_REPAIR_BUILD, 1, 0, 0, [0.0; 3]);
            assert_eq!(world.structures[0].hp, world.structures[0].max_hp, "from {feet}");
        }
        // The dead work nothing.
        world.players.get_mut(&pid).unwrap().pos = at;
        world.players.get_mut(&pid).unwrap().hp = 0;
        for op in [OP_UPGRADE_BUILD, OP_REPAIR_BUILD, OP_DEMOLISH_BUILD] {
            assert_eq!(worked(&mut world, None, op), Some((1, 10)), "op {op}");
        }
    }

    #[test]
    fn a_shot_goes_through_an_open_door_and_a_doorway_and_not_through_their_wood() {
        let (mut world, address, pid) = gunner_world(AKM);
        let feet = world.players[&pid].pos;
        // Whether a shot at an infected 10 m off along `way` counts, past the parts.
        let mut hits = |way: Vec3, parts: Vec<ReplicatedStructure>| {
            let at = feet + way * 10.0;
            let (mut fresh, _, _) = gunner_world(AKM);
            world.enemies = std::mem::take(&mut fresh.enemies);
            let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
            world.structures = parts;
            fire(&mut world, &address, AKM);
            hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
            world.enemies[0].hp < 1000
        };
        for (way, yaw) in [(Vec3::Z, 0), (Vec3::X, 90), (Vec3::NEG_Z, 180), (Vec3::NEG_X, 270)] {
            let part = |id, kind, aside: f32| {
                let across = Vec3::new(way.z, 0.0, -way.x);
                let mut part = structure(id, pid, kind, 1, feet + way * 5.0 + across * aside);
                part.yaw_deg = yaw;
                part
            };
            let frame = part(2, BuildPieceKind::DoorFrame, 0.0);
            assert!(hits(way, vec![frame.clone()]), "doorway {yaw}");
            assert!(!hits(way, vec![part(2, BuildPieceKind::DoorFrame, 1.4)]), "side of the frame {yaw}");
            assert!(!hits(way, vec![part(2, BuildPieceKind::DoorFrame, -1.4)]), "other side {yaw}");
            for kind in [BuildPieceKind::Door, BuildPieceKind::DoubleDoor] {
                let mut door = part(1, kind, 0.0);
                assert!(!hits(way, vec![frame.clone(), door.clone()]), "shut {kind:?} {yaw}");
                door.is_open = true;
                assert!(hits(way, vec![frame.clone(), door]), "open {kind:?} {yaw}");
            }
        }
    }

    #[test]
    fn a_wall_takes_its_next_cfg_row() {
        use crate::net::protocol::OP_UPGRADE_BUILD;
        let (mut world, address, pid) = world_with_player();
        let materials = |world: &ServerWorld| (held(world, pid, STONE_ITEM_ID), held(world, pid, IRON_ITEM_ID));
        let upgrade = |world: &mut ServerWorld| {
            world.apply_world_op(&address, OP_UPGRADE_BUILD, 1, 0, 0, [0.0; 3]);
        };
        // Somebody else's piece: the owner is not checked.
        let near = world.players[&pid].pos + Vec3::X * 3.0;
        // A wall climbs all five cfg levels; lv5 has less HP than lv4.
        world.structures = vec![structure(1, 999, BuildPieceKind::Wall, 1, near)];
        world.structures[0].hp = 1;
        for (tier, hp, item_id, num, sound) in [
            (2, 4000, STONE_ITEM_ID, 300, 487),
            (3, 6000, IRON_ITEM_ID, 200, 488),
            (4, 8000, 50010, 30, 489),
            (5, 6000, 51009, 30, 489),
        ] {
            set_items(&mut world, pid, item_id, num - 1);
            upgrade(&mut world);
            assert_eq!(world.structures[0].tier, tier - 1);
            assert_eq!(held(&world, pid, item_id), num - 1);
            let told = (pid, crate::net::protocol::NOTICE_NOT_ENOUGH_MATERIALS, 0);
            assert_eq!(world.pending_notices.pop(), Some(told));

            set_items(&mut world, pid, item_id, num + 7);
            upgrade(&mut world);
            let piece = &world.structures[0];
            assert_eq!((piece.tier, piece.hp, piece.max_hp), (tier, hp, hp));
            assert_eq!(held(&world, pid, item_id), 7);
            assert_eq!(world.pending_sounds.last().unwrap().sound_id, sound);
        }
        set_items(&mut world, pid, 51009, 100);
        upgrade(&mut world);
        assert_eq!((world.structures[0].tier, held(&world, pid, 51009)), (5, 100));

        // The parts with one cfg level cannot be upgraded at all.
        set_items(&mut world, pid, STONE_ITEM_ID, 200);
        set_items(&mut world, pid, IRON_ITEM_ID, 100);
        for kind in [
            BuildPieceKind::Turret,
            BuildPieceKind::Generator,
            BuildPieceKind::Battery,
            BuildPieceKind::ElectricTurret,
            BuildPieceKind::TerritoryCabinet,
            BuildPieceKind::Furnace,
        ] {
            world.structures = vec![structure(1, pid, kind, 1, near)];
            upgrade(&mut world);
            assert_eq!((world.structures[0].tier, materials(&world)), (1, (200, 100)), "{kind:?}");
        }
    }

    #[test]
    fn a_far_or_dead_player_cannot_upgrade() {
        use crate::net::protocol::OP_UPGRADE_BUILD;
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, 50030, 300);
        world.terrain = TerrainColliderGrid::default();
        let at = world.players[&pid].pos;
        for (metres, hp, tier) in [(14.1, 100, 1), (3000.0, 100, 1), (2.0, 0, 1), (13.9, 1, 2)] {
            world.players.get_mut(&pid).unwrap().hp = hp;
            world.structures = vec![structure(1, 999, BuildPieceKind::Workbench, 1, at + Vec3::X * metres)];
            world.structures[0].hp = 1;
            world.apply_world_op(&address, OP_UPGRADE_BUILD, 1, 0, 0, [0.0; 3]);
            let piece = &world.structures[0];
            assert_eq!(piece.tier, tier, "{metres} m, {hp} HP");
            assert_eq!(held(&world, pid, 50030), if tier == 1 { 300 } else { 0 });
            assert_eq!(piece.hp == 1, tier == 1);
        }
    }

    #[test]
    fn demolish_refunds_half_the_placement_cost_at_any_tier() {
        let (mut world, address, pid) = world_with_player();
        let near = world.players[&pid].pos + Vec3::X * 3.0;
        // A workbench costs its one item: half of it is nothing, so demolishing gives nothing
        // and leaves no piece.
        for (kind, item_id, half) in [(BuildPieceKind::Workbench, 26024, 0), (BuildPieceKind::Wall, WOOD_ITEM_ID, 25)] {
            // Demolish also takes another player's piece while raiding is on.
            for owner_id in [pid, 999] {
                world.structures = vec![structure(1, owner_id, kind, 3, near)];
                let before = held(&world, pid, item_id);
                world.apply_world_op(&address, crate::net::protocol::OP_DEMOLISH_BUILD, 1, 0, 0, [0.0; 3]);
                assert_eq!(held(&world, pid, item_id), before + half, "{kind:?} owner {owner_id}");
                assert!(world.structures.is_empty());
            }
        }
    }

    /// The cfg.BuildPart rows of a shape from lv1 along `nextId`.
    fn cfg_chain(kind: BuildPieceKind) -> Vec<crate::config::BuildPartEntry> {
        let tables = GameTables::shared();
        let mut chain = Vec::new();
        let mut next = part_id(kind, 1);
        while next > 0 {
            let row = tables.build_parts.iter().find(|row| row.id == next).unwrap();
            next = row.next_id;
            chain.push(row.clone());
        }
        chain
    }

    /// A player holding plenty of every item a building can cost, the crafted ones included.
    fn world_with_materials() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        for kind in BuildPieceKind::ALL {
            for row in cfg_chain(kind) {
                set_items(&mut world, pid, row.material_info.unwrap().item_id, 10_000);
            }
        }
        // 50030 parts: what the workbench levels take.
        for item_id in [WOOD_ITEM_ID, STONE_ITEM_ID, IRON_ITEM_ID, 50030] {
            set_items(&mut world, pid, item_id, 10_000);
        }
        (world, address, pid)
    }

    /// Runs `act` and returns what it did to every item count the player holds.
    fn inventory_change(
        world: &mut ServerWorld,
        pid: u16,
        act: impl FnOnce(&mut ServerWorld),
    ) -> std::collections::BTreeMap<i32, i32> {
        let mut change: std::collections::BTreeMap<i32, i32> =
            world.players[&pid].inventory.counts().iter().map(|(&id, &num)| (id, -num)).collect();
        act(world);
        for (&id, &num) in world.players[&pid].inventory.counts() {
            *change.entry(id).or_default() += num;
        }
        change.retain(|_, num| *num != 0);
        change
    }

    fn place_beside_the_player(world: &mut ServerWorld, address: &SocketAddr, pid: u16, kind: BuildPieceKind) {
        let at = world.players[&pid].pos + Vec3::Z * 3.0;
        // What holds it up, where it needs that.
        let support = match kind {
            BuildPieceKind::Wall | BuildPieceKind::HalfWall | BuildPieceKind::WindowWall | BuildPieceKind::Fence
            | BuildPieceKind::DoorFrame => Some((BuildPieceKind::Foundation, Vec3::new(0.0, -2.0, 2.0))),
            BuildPieceKind::Door | BuildPieceKind::DoubleDoor => Some((BuildPieceKind::DoorFrame, Vec3::ZERO)),
            BuildPieceKind::Roof | BuildPieceKind::TriangleRoof | BuildPieceKind::SlopedRoof => {
                Some((BuildPieceKind::Wall, Vec3::new(0.0, -4.0, -2.0)))
            }
            BuildPieceKind::Ramp | BuildPieceKind::LStairs => Some((BuildPieceKind::Foundation, Vec3::Z * -4.55)),
            BuildPieceKind::Bed => Some((BuildPieceKind::Foundation, Vec3::new(0.0, -2.0, 0.0))),
            _ => None,
        };
        let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: 0, param_a: 0, param_b: 0, arg: part_id(kind, 1), pos: at.to_array() };
        world.structures.clear();
        world.structures.extend(support.map(|(under, offset)| structure(9000, pid, under, 1, at + offset)));
        world.apply_world_request(address, request);
        world.structures.retain(|s| s.id != 9000);
        assert!(!world.structures.is_empty(), "{kind:?} was not placed: {:?}", world.pending_notices);
    }

    #[test]
    fn every_supported_part_places_and_upgrades_from_cfg() {
        use crate::net::protocol::OP_UPGRADE_BUILD;
        let (mut world, address, pid) = world_with_materials();
        for kind in BuildPieceKind::ALL {
            let chain = cfg_chain(kind);
            for (tier, row) in (1_u8..).zip(&chain) {
                let info = row.material_info.as_ref().unwrap();
                let change = inventory_change(&mut world, pid, |world| {
                    if tier == 1 {
                        place_beside_the_player(world, &address, pid, kind);
                    } else {
                        let id = world.structures[0].id;
                        world.apply_world_op(&address, OP_UPGRADE_BUILD, id, 0, 0, [0.0; 3]);
                    }
                });
                let piece = &world.structures[0];
                assert_eq!((piece.tier, i32::from(piece.hp), i32::from(piece.max_hp)), (tier, info.hp, info.hp), "{kind:?}");
                // The workbench levels are paid by `workbench_upgrade_takes_parts`.
                if tier == 1 || kind != BuildPieceKind::Workbench {
                    assert_eq!(change, [(info.item_id, -info.need_num)].into(), "{kind:?} lv{tier}");
                }
            }
            let id = world.structures[0].id;
            let change = inventory_change(&mut world, pid, |world| {
                world.apply_world_op(&address, OP_UPGRADE_BUILD, id, 0, 0, [0.0; 3]);
            });
            assert!(change.is_empty(), "{kind:?} past its chain: {change:?}");
            assert_eq!(usize::from(world.structures[0].tier), chain.len(), "{kind:?}");
        }
    }

    #[test]
    fn workbench_upgrade_takes_parts() {
        use crate::net::protocol::OP_UPGRADE_BUILD;
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos + Vec3::X * 2.0;
        world.structures = vec![structure(1, pid, BuildPieceKind::Workbench, 1, at)];
        let upgrade = |world: &mut ServerWorld| world.apply_world_op(&address, OP_UPGRADE_BUILD, 1, 0, 0, [0.0; 3]);
        set_items(&mut world, pid, 50030, 299);
        upgrade(&mut world);
        assert_eq!((world.structures[0].tier, held(&world, pid, 50030)), (1, 299));
        set_items(&mut world, pid, 50030, 1400);
        world.structures[0].hp = 1;
        upgrade(&mut world);
        let piece = &world.structures[0];
        assert_eq!((piece.tier, piece.hp, piece.max_hp), (2, 4000, 4000));
        assert_eq!(held(&world, pid, 50030), 1100);
        assert_eq!(world.pending_sounds.last().unwrap().sound_id, 487);
        upgrade(&mut world);
        let piece = &world.structures[0];
        assert_eq!((piece.tier, piece.hp, piece.max_hp), (3, 5000, 5000));
        assert_eq!(held(&world, pid, 50030), 100);
        assert_eq!(world.pending_sounds.last().unwrap().sound_id, 488);
        upgrade(&mut world);
        assert_eq!((world.structures[0].tier, held(&world, pid, 50030)), (3, 100));
    }

    #[test]
    fn all_22_shapes_take_the_cfg_cost() {
        use crate::net::protocol::{OP_DEMOLISH_BUILD, OP_UPGRADE_BUILD};
        // Literals on purpose, for the shapes that once cost wood. [observed cfg.BuildPart]
        let once_wood = [
            (BuildPieceKind::Workbench, 26024),
            (BuildPieceKind::Turret, 26038),
            (BuildPieceKind::Generator, 26040),
            (BuildPieceKind::Battery, 26052),
            (BuildPieceKind::ElectricTurret, 27650),
            (BuildPieceKind::Furnace, 26508),
        ];
        let (mut world, address, pid) = world_with_materials();
        for kind in BuildPieceKind::ALL {
            let chain = cfg_chain(kind);
            let cost = |tier: usize| {
                let info = chain[tier].material_info.as_ref().unwrap();
                (info.item_id, info.need_num)
            };
            let (item_id, num) = cost(0);
            if let Some(&(_, item)) = once_wood.iter().find(|&&(shape, _)| shape == kind) {
                assert_eq!((item_id, num), (item, 1), "{kind:?}");
            }

            let change = inventory_change(&mut world, pid, |world| place_beside_the_player(world, &address, pid, kind));
            assert_eq!(change, [(item_id, -num)].into(), "place {kind:?}");

            let id = world.structures[0].id;
            for tier in 1..chain.len() {
                let change = inventory_change(&mut world, pid, |world| {
                    world.apply_world_op(&address, OP_UPGRADE_BUILD, id, 0, 0, [0.0; 3]);
                });
                let expected = match (kind, tier) {
                    (BuildPieceKind::Workbench, 1) => [(50030, -300)].into(),
                    (BuildPieceKind::Workbench, _) => [(50030, -1000)].into(),
                    _ => std::collections::BTreeMap::from([(cost(tier).0, -cost(tier).1)]),
                };
                assert_eq!(change, expected, "upgrade {kind:?} from lv{tier}");
            }

            // Demolish goes by the placement cost at any level.
            world.structures = vec![structure(id, pid, kind, chain.len() as u8, world.players[&pid].pos)];
            let change = inventory_change(&mut world, pid, |world| {
                world.apply_world_op(&address, OP_DEMOLISH_BUILD, id, 0, 0, [0.0; 3]);
            });
            let expected: std::collections::BTreeMap<i32, i32> =
                (num / 2 > 0).then_some((item_id, num / 2)).into_iter().collect();
            assert_eq!(change, expected, "demolish {kind:?}");
            assert!(world.structures.is_empty());
        }
    }

    #[test]
    fn a_repair_takes_the_missing_share_of_the_fix_list_and_restores_full_hp() {
        use crate::net::protocol::OP_REPAIR_BUILD;
        let (mut world, address, pid) = world_with_player();
        let near = world.players[&pid].pos + Vec3::X * 3.0;
        let repair = |world: &mut ServerWorld| {
            world.apply_world_op(&address, OP_REPAIR_BUILD, 1, 0, 0, [0.0; 3]);
        };
        // cfg fixMaterialInfos: a lv1 wall 50 wood, a lv2 wall 300 stone, a lv1 workbench
        // 250 wood and 50 iron ingots, with entries of 0 beside them.
        for (kind, tier, hp, costs) in [
            (BuildPieceKind::Wall, 1, 750, vec![(WOOD_ITEM_ID, 25)]),
            (BuildPieceKind::Wall, 1, 1499, vec![(WOOD_ITEM_ID, 1)]),
            (BuildPieceKind::Wall, 2, 1000, vec![(STONE_ITEM_ID, 225)]),
            (BuildPieceKind::Workbench, 1, 1000, vec![(WOOD_ITEM_ID, 167), (IRON_ITEM_ID, 34)]),
        ] {
            world.structures = vec![structure(1, 999, kind, tier, near)];
            world.structures[0].hp = hp;
            for &(item_id, num) in &costs {
                set_items(&mut world, pid, item_id, num);
            }
            // One item short of the last entry: nothing is taken and nothing is repaired.
            let (short, num) = costs[costs.len() - 1];
            set_items(&mut world, pid, short, num - 1);
            let change = inventory_change(&mut world, pid, repair);
            assert!(change.is_empty(), "{kind:?}: {change:?}");
            assert_eq!(world.structures[0].hp, hp);

            set_items(&mut world, pid, short, num);
            let change = inventory_change(&mut world, pid, repair);
            let expected = costs.iter().map(|&(item_id, num)| (item_id, -num)).collect();
            assert_eq!(change, expected, "{kind:?} at {hp}");
            assert_eq!(world.structures[0].hp, world.structures[0].max_hp);

            // A whole piece is not charged for.
            set_items(&mut world, pid, short, num);
            assert!(inventory_change(&mut world, pid, repair).is_empty());
        }
    }

    #[test]
    fn demolishing_another_players_piece_needs_both_raiding_and_pvp() {
        use crate::net::protocol::OP_DEMOLISH_BUILD;
        let (mut world, address, pid) = world_with_player();
        let near = world.players[&pid].pos + Vec3::X * 3.0;
        for (raid, pvp) in [(false, true), (true, false), (false, false)] {
            (world.battle_rules.raid_enabled, world.battle_rules.pvp_enabled) = (raid, pvp);
            for (owner_id, left) in [(999, 1), (pid, 0)] {
                world.structures = vec![structure(1, owner_id, BuildPieceKind::Wall, 1, near)];
                world.apply_world_op(&address, OP_DEMOLISH_BUILD, 1, 0, 0, [0.0; 3]);
                assert_eq!(world.structures.len(), left, "raid {raid} pvp {pvp} owner {owner_id}");
            }
        }
    }

    #[test]
    fn an_electric_turret_needs_a_running_generator_within_28_metres() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::Infected, at + Vec3::X * 10.0, 1000);
        for (metres, enemy_hp) in [(28.5, 1000), (27.5, 1000 - 34)] {
            world.structures = vec![
                structure(1, pid, BuildPieceKind::ElectricTurret, 1, at),
                structure(2, pid, BuildPieceKind::Generator, 1, at + Vec3::Z * metres),
            ];
            world.structures[1].is_open = true; // running
            world.step_turrets(0.1);
            assert_eq!(world.enemies[0].hp, enemy_hp, "generator {metres} m away");
        }
    }

    #[test]
    fn a_generator_drains_its_fuel_and_a_powered_turret_damages_an_enemy() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::Infected, at + Vec3::X * 10.0, 1000);
        world.structures = vec![structure(1, pid, BuildPieceKind::ElectricTurret, 1, at)];
        world.step_turrets(0.1);
        assert_eq!(world.enemies[0].hp, 1000, "no power, no shot");

        world.structures.push(structure(2, pid, BuildPieceKind::Generator, 1, at + Vec3::Z * 20.0));
        world.generator_fuels.insert(2, 600.0);
        world.step_power_grid(10.0);
        assert!((world.generator_fuels[&2] - 593.5).abs() < 1e-3, "0.65 fuel per second");
        assert!(world.structures[1].is_open);
        assert_eq!(world.base_power_pct, 59);

        world.step_turrets(0.1);
        assert_eq!(world.enemies[0].hp, 1000 - 34);
        world.step_turrets(0.1);
        assert_eq!(world.enemies[0].hp, 1000 - 34, "the turret cools down between shots");

        // The plain turret needs no power and hits for less.
        world.structures = vec![structure(3, pid, BuildPieceKind::Turret, 1, at)];
        world.step_turrets(0.1);
        assert_eq!(world.enemies[0].hp, 1000 - 34 - 22);

        // Its kill pays the owner 10 wood and leaves a sack.
        world.enemies[0].hp = 1;
        world.loot_drops.clear();
        let wood = held(&world, pid, WOOD_ITEM_ID);
        world.step_turrets(1.0);
        assert_eq!(world.enemies[0].hp, 0);
        assert_eq!(held(&world, pid, WOOD_ITEM_ID), wood + 10);
        assert_eq!(world.loot_drops.iter().map(|d| d.kind).collect::<Vec<_>>(), [LootDropKind::DropSack]);

        // An empty generator stops.
        world.generator_fuels.insert(2, 0.0);
        world.structures = vec![structure(2, pid, BuildPieceKind::Generator, 1, at)];
        world.structures[0].is_open = true;
        world.step_power_grid(1.0);
        assert!(!world.structures[0].is_open);
        assert_eq!(world.base_power_pct, 0);
    }

    #[test]
    fn no_ingots_from_kills_or_sacks() {
        let sack = crate::sim::loot::field_sack(Vec3::ZERO);
        assert!(sack.stacks.iter().all(|&(id, _)| id != IRON_ITEM_ID));
        for (kind, mult, exp, drop, effect, respawn) in [
            (EnemyKind::Infected, 1, 150, LootDropKind::DropSack, 4, 35.0),
            (EnemyKind::PortBossMech, 4, 500, LootDropKind::SeniorCrate, 39, 90.0),
        ] {
            let (mut world, address, pid) = gunner_world(AKM);
            let at = world.players[&pid].pos + Vec3::Z * 10.0;
            let id = lone_enemy(&mut world, kind, at, 100);
            let torso = world.enemies[0].center();
            world.loot_drops.clear();
            let items = [WOOD_ITEM_ID, IRON_ITEM_ID];
            let before = items.map(|item| held(&world, pid, item));
            // An AKM round that counts as 53207: 110 x 0.82.
            fire(&mut world, &address, AKM);
            hit_enemy(&mut world, &address, id, torso);
            assert_eq!(world.enemies[0].hp, 10);
            assert_eq!(items.map(|item| held(&world, pid, item)), before);
            let battle_exp = world.players[&pid].battle_exp;

            fire(&mut world, &address, AKM);
            hit_enemy(&mut world, &address, id, torso);
            assert_eq!((world.enemies[0].hp, world.enemies[0].respawn_secs), (0, respawn));
            assert_eq!(held(&world, pid, WOOD_ITEM_ID), before[0] + 15 * mult);
            assert_eq!(held(&world, pid, IRON_ITEM_ID), before[1]);
            assert!(world.loot_drops.iter().flat_map(|drop| &drop.stacks).all(|&(id, _)| id != IRON_ITEM_ID));
            assert_eq!(world.players[&pid].battle_exp, battle_exp + exp);
            assert_eq!(world.loot_drops.iter().map(|d| d.kind).collect::<Vec<_>>(), [drop]);
            assert_eq!(world.pending_effects.last().unwrap().effect_id, effect);
            assert_eq!(world.pending_sounds.iter().any(|s| s.sound_id == 274), kind.is_world_boss());
        }
    }

    const AKM: i32 = 52211;
    const REVOLVER: i32 = 52001;
    const RPG: i32 = 52501;

    /// A world with one player holding `gun` on empty ground.
    fn gunner_world(gun: i32) -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.vehicles.clear();
        world.nodes = Default::default();
        let player = world.players.get_mut(&pid).unwrap();
        player.pos = Vec3::Y * 20.0;
        player.has_gun = true;
        player.held_item_id = gun as u16;
        (world, address, pid)
    }

    /// Fires one round, two seconds after whatever came before.
    fn fire(world: &mut ServerWorld, address: &SocketAddr, gun: i32) {
        world.tick += 60;
        world.apply_world_op(address, crate::net::protocol::OP_SPEND_AMMO, gun as u32, 0, 0, [0.0; 3]);
    }

    /// A hit on a monster at `at`, with the largest damage byte a client can claim.
    fn hit_enemy(world: &mut ServerWorld, address: &SocketAddr, id: u16, at: Vec3) {
        world.apply_world_op(address, crate::net::protocol::OP_HIT_ENEMY, u32::from(id), 0, 255, at.to_array());
    }

    fn hit_vehicle(world: &mut ServerWorld, address: &SocketAddr, id: u16, at: Vec3) {
        world.apply_world_op(address, crate::net::protocol::OP_HIT_VEHICLE, u32::from(id), 0, 255, at.to_array());
    }

    fn detonate(world: &mut ServerWorld, address: &SocketAddr, at: Vec3) {
        world.apply_world_op(address, crate::net::protocol::OP_DETONATE, 0, 0, 0, at.to_array());
    }

    /// A jeep standing at `at`.
    fn lone_vehicle(world: &mut ServerWorld, at: Vec3) -> u16 {
        let row = crate::world_physics::VehicleKind::OffroadJeep.vehicle_cfg_id();
        let mut car = crate::world_physics::ReplicatedVehicle::spawn(&world.tables, 1, row, at, 0.0).unwrap();
        car.driver_id = 0;
        let id = car.id;
        world.vehicles = vec![car];
        id
    }

    #[test]
    fn the_body_zone_comes_from_the_hit_point() {
        use crate::net::protocol::{OP_HIT_ENEMY, OP_HIT_PLAYER};
        let (mut world, address, pid) = gunner_world(AKM);
        world.battle_rules.pvp_enabled = true;
        let at = world.players[&pid].pos + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        let victim = world.accept_or_reject_client("127.0.0.1:31044".parse().unwrap(), "Account_B".to_owned()).unwrap();
        let victim_at = at + Vec3::X * 8.0;
        world.players.get_mut(&victim).unwrap().pos = victim_at;
        // Every message claims a head hit.
        let claim = 1;
        let mut hit = |op: u8, id: u16, point: Vec3| {
            fire(&mut world, &address, AKM);
            world.players.get_mut(&victim).unwrap().hp = 1000;
            world.enemies[0].hp = 1000;
            world.apply_world_op(&address, op, u32::from(id), claim, 0, point.to_array());
            let lost = if op == OP_HIT_ENEMY { 1000 - world.enemies[0].hp } else { u32::from(1000 - world.players[&victim].hp) };
            lost as f32
        };
        for (op, id, feet) in [(OP_HIT_ENEMY, enemy, at), (OP_HIT_PLAYER, victim, victim_at)] {
            let leg = hit(op, id, feet + Vec3::Y * 0.2);
            let torso = hit(op, id, feet + Vec3::Y);
            let head = hit(op, id, feet + Vec3::Y * 1.6);
            assert!(leg > 0.0 && (leg / torso - 0.7).abs() < 0.02, "{op}: {leg} {torso}");
            assert!((head / torso - 1.5).abs() < 0.02, "{op}: {head} {torso}");
        }
    }

    #[test]
    fn a_driver_hits_only_what_is_at_the_claimed_point() {
        use crate::net::protocol::{OP_HIT_ENEMY, OP_HIT_VEHICLE};
        let (mut world, address, pid) = gunner_world(AKM);
        let feet = world.players[&pid].pos;
        let far = feet + Vec3::Z * 2000.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, far, 1000);
        let car = lone_vehicle(&mut world, far + Vec3::X * 20.0);
        let mut gun = crate::world_physics::ReplicatedVehicle::spawn(&world.tables, car + 1, 86009, feet, 0.0).unwrap();
        gun.driver_id = pid;
        world.vehicles.push(gun);
        let health = |world: &ServerWorld| (world.enemies[0].hp, world.vehicles[0].hp);
        let shoot = |world: &mut ServerWorld, op: u8, id: u16, at: Vec3| {
            world.apply_world_op(&address, op, u32::from(id), 0, 0, at.to_array());
        };

        let whole = health(&world);
        shoot(&mut world, OP_HIT_ENEMY, enemy, feet);
        shoot(&mut world, OP_HIT_VEHICLE, car, feet);
        assert_eq!(health(&world), whole);

        // A refused message does not use up the cooldown of the gun.
        world.enemies[0].pos = feet + Vec3::Z * 10.0;
        shoot(&mut world, OP_HIT_ENEMY, enemy, feet + Vec3::Z * 10.0);
        assert!(world.enemies[0].hp < whole.0);
        world.tick += 90;
        world.vehicles[0].pos = feet + Vec3::X * 20.0;
        let hull = world.vehicles[0].center();
        shoot(&mut world, OP_HIT_VEHICLE, car, hull);
        assert!(world.vehicles[0].hp < whole.1);
    }

    #[test]
    fn a_hit_without_a_shot_is_ignored() {
        let (mut world, address, pid) = gunner_world(AKM);
        let at = world.players[&pid].pos + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 1000);
        let car = lone_vehicle(&mut world, at + Vec3::X * 20.0);
        let (hp, hull) = (world.vehicles[0].hp, world.vehicles[0].center());
        hit_vehicle(&mut world, &address, car, hull);
        assert_eq!(world.vehicles[0].hp, hp);

        // With a shot the server's numbers count, not the byte.
        fire(&mut world, &address, AKM);
        hit_vehicle(&mut world, &address, car, hull);
        assert_eq!(world.vehicles[0].hp, hp - 72, "110 x 0.65");
        // A point nowhere near the monster named does not hit it.
        fire(&mut world, &address, AKM);
        hit_enemy(&mut world, &address, enemy, at + Vec3::X * 5.0);
        assert_eq!(world.enemies[0].hp, 1000);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 1000 - 90);
    }

    #[test]
    fn three_shots_then_three_late_hits_all_count() {
        let (mut world, address, pid) = gunner_world(AKM);
        let at = world.players[&pid].pos + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        for _ in 0..3 {
            world.tick += 4;
            world.apply_world_op(&address, crate::net::protocol::OP_SPEND_AMMO, AKM as u32, 0, 0, [0.0; 3]);
        }
        assert_eq!(world.players[&pid].shots.len(), 3);
        world.tick += 60;
        for _ in 0..4 {
            hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        }
        assert_eq!(world.enemies[0].hp, 1000 - 3 * 90);
        // A shot lapses after 3.5 s.
        fire(&mut world, &address, AKM);
        world.tick += 106;
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 1000 - 3 * 90);
    }

    #[test]
    fn a_wall_blocks_a_shot() {
        let (mut world, address, pid) = gunner_world(AKM);
        let feet = world.players[&pid].pos;
        let at = feet + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, feet + Vec3::Z * 5.0)];
        fire(&mut world, &address, AKM);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 1000);
        world.structures.clear();
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 1000 - 90);
    }

    #[test]
    fn a_shot_from_the_muzzle_over_an_edge_is_not_refused() {
        let (mut world, address, pid) = gunner_world(AKM);
        let feet = world.players[&pid].pos;
        let at = feet + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        // The top of this fence is above the hand (1.25 m) and below the muzzle.
        world.structures = vec![structure(1, pid, BuildPieceKind::Fence, 1, feet + Vec3::new(0.0, -0.1, 2.0))];
        fire(&mut world, &address, AKM);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y * 1.25);
        assert!(world.enemies[0].hp < 1000);
    }

    #[test]
    fn a_9mm_gun_takes_9mm_when_it_has_any() {
        let (mut world, address, pid) = gunner_world(REVOLVER);
        let at = world.players[&pid].pos + Vec3::Z * 10.0;
        let enemy = lone_enemy(&mut world, EnemyKind::Infected, at, 1000);
        // None of its own: 5.56 is spent, and the hit counts as 53001 (x0.75).
        fire(&mut world, &address, REVOLVER);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.players[&pid].ammo(), 59);
        assert_eq!(world.enemies[0].hp, 1000 - 45);
        // Armour-piercing 9 mm, the third of its ids (x0.984).
        set_items(&mut world, pid, 53003, 5);
        fire(&mut world, &address, REVOLVER);
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!((world.players[&pid].ammo(), held(&world, pid, 53003)), (59, 4));
        assert_eq!(world.enemies[0].hp, 1000 - 45 - 59);
    }

    #[test]
    fn an_rpg_without_a_rocket_does_not_fire() {
        let (mut world, address, pid) = gunner_world(RPG);
        fire(&mut world, &address, RPG);
        assert!(world.players[&pid].shots.is_empty());
        assert_eq!(world.players[&pid].ammo(), 60);
        set_items(&mut world, pid, 53503, 1);
        fire(&mut world, &address, RPG);
        assert_eq!(world.players[&pid].shots.len(), 1);
        assert_eq!((world.players[&pid].ammo(), held(&world, pid, 53503)), (60, 0));
    }

    #[test]
    fn a_rocket_detonation_kills_at_the_blast_point() {
        let (mut world, address, pid) = gunner_world(RPG);
        set_items(&mut world, pid, 53501, 2);
        let at = world.players[&pid].pos + Vec3::Z * 30.0;
        lone_enemy(&mut world, EnemyKind::Infected, at, 240);
        // No shot, no blast.
        detonate(&mut world, &address, at);
        assert_eq!(world.enemies[0].hp, 240);
        fire(&mut world, &address, RPG);
        // The rocket has no direct hit of its own.
        let enemy = world.enemies[0].id;
        hit_enemy(&mut world, &address, enemy, at + Vec3::Y);
        assert_eq!(world.enemies[0].hp, 240);
        let wood = held(&world, pid, WOOD_ITEM_ID);
        detonate(&mut world, &address, at);
        assert_eq!(world.enemies[0].hp, 0);
        assert_eq!(held(&world, pid, WOOD_ITEM_ID), wood + 15);
        // One rocket, one blast.
        world.enemies[0].hp = 240;
        detonate(&mut world, &address, at);
        assert_eq!(world.enemies[0].hp, 240);
    }

    #[test]
    fn a_wall_shields_from_a_blast() {
        let (mut world, address, pid) = gunner_world(RPG);
        set_items(&mut world, pid, 53501, 2);
        let feet = world.players[&pid].pos;
        let at = feet + Vec3::Z * 30.0;
        lone_enemy(&mut world, EnemyKind::Infected, at + Vec3::Z * 3.0, 240);
        world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 1.5)];
        fire(&mut world, &address, RPG);
        detonate(&mut world, &address, at);
        assert_eq!(world.enemies[0].hp, 240);
        world.structures.clear();
        // The tube holds one rocket: a fresh magazine for the second.
        world.players.get_mut(&pid).unwrap().gun_magazines.clear();
        fire(&mut world, &address, RPG);
        detonate(&mut world, &address, at);
        assert_eq!(world.enemies[0].hp, 0);
    }

    #[test]
    fn a_blast_does_the_damage_of_the_rocket_spent() {
        for (rocket, damage) in [(53503, 400), (53501, 2000)] {
            let (mut world, address, pid) = gunner_world(RPG);
            let other = world
                .accept_or_reject_client("127.0.0.1:31043".parse().unwrap(), "Account_B".to_owned())
                .unwrap();
            world.battle_rules.pvp_enabled = false;
            let at = world.players[&pid].pos + Vec3::Z * 3.0;
            world.players.get_mut(&other).unwrap().pos = at;
            lone_enemy(&mut world, EnemyKind::Infected, at, 10_000);
            for id in [pid, other] {
                let player = world.players.get_mut(&id).unwrap();
                (player.hp, player.max_hp) = (5000, 5000);
            }
            set_items(&mut world, pid, rocket, 1);
            fire(&mut world, &address, RPG);
            detonate(&mut world, &address, at);
            assert_eq!(world.enemies[0].hp, 10_000 - damage, "{rocket}");
            // The shooter is 3 m less the 0.42 of his hitbox away, inside the 5 m, and is
            // hurt with PvP off; the other player is not.
            let share = 1.0 - 0.75 * (3.0 - 0.42) / 5.0;
            let own = (damage as f32 * 0.75 * share).round() as u16;
            assert_eq!(world.players[&pid].hp, 5000 - own, "{rocket}");
            assert_eq!(world.players[&other].hp, 5000);
        }
    }

    #[test]
    fn an_exported_base_imports_with_kind_tier_hp_yaw_open_and_fuel() {
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        let mut generator = structure(1, pid, BuildPieceKind::Generator, 1, at);
        (generator.yaw_deg, generator.hp) = (270, 123);
        let mut wall = structure(2, pid, BuildPieceKind::Wall, 3, at + Vec3::X * 4.0);
        (wall.yaw_deg, wall.hp) = (180, 55);
        let mut door = structure(3, pid, BuildPieceKind::Door, 2, at + Vec3::Z * 4.0);
        (door.yaw_deg, door.is_open, door.hp, door.max_hp) = (37, true, 3, 7);
        let mut wreck = structure(4, pid, BuildPieceKind::Roof, 1, at);
        wreck.hp = 0;
        world.structures = vec![generator, wall, door, wreck];
        world.generator_fuels.insert(1, 321.7);
        world.generator_active.insert(1, false);

        let restore = |world: &ServerWorld| {
            let mut restored = ServerWorld::new("Base round trip");
            let owner = restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
            restored.import_saved_base(&world.export_saved_base(pid)).unwrap();
            (restored, owner)
        };
        let (restored, owner) = restore(&world);
        let pieces: Vec<_> = restored
            .structures
            .iter()
            .map(|s| (s.owner_id, s.kind, s.tier, s.pos, s.yaw_deg, s.hp, s.max_hp, s.is_open))
            .collect();
        // A piece at 0 HP is not saved. max_hp is cfg's, and a piece keeps the share of HP it had.
        assert_eq!(
            pieces,
            [
                (owner, BuildPieceKind::Generator, 1, at, 270, 123, 2000, false),
                (owner, BuildPieceKind::Wall, 3, at + Vec3::X * 4.0, 180, 55, 6000, false),
                (owner, BuildPieceKind::Door, 2, at + Vec3::Z * 4.0, 37, 514, 1200, true),
            ]
        );
        let gen_id = restored.structures[0].id;
        // Fuel is saved in whole units, and a switched-off generator comes back switched on.
        assert_eq!(restored.generator_fuels[&gen_id], 321.0);
        assert!(restored.generator_active[&gen_id]);
        assert_eq!(restored.generator_fuels.len(), 1);

        // An empty generator comes back with 200 fuel.
        world.generator_fuels.insert(1, 0.0);
        let (restored, _) = restore(&world);
        assert_eq!(restored.generator_fuels[&restored.structures[0].id], 200.0);
    }

    #[test]
    fn a_save_names_parts_by_cfg_id_and_takes_max_hp_from_cfg() {
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        let mut door = structure(3, pid, BuildPieceKind::Door, 2, at);
        (door.yaw_deg, door.is_open) = (37, true);
        world.structures = vec![
            structure(1, pid, BuildPieceKind::Generator, 1, at),
            structure(2, pid, BuildPieceKind::Wall, 3, at),
            door,
        ];
        (world.structures[0].yaw_deg, world.structures[1].yaw_deg) = (270, 180);
        let mut saved = world.export_saved_base(pid);
        assert_eq!(saved.version, 4);
        assert_eq!(
            saved.structures.iter().map(|s| (s.part_id, s.yaw_deg)).collect::<Vec<_>>(),
            [(26040, 270), (24014, 180), (24057, 37)]
        );

        // A lv5 wall, a BuildPart without a shape in the port and HP past `u16`.
        saved.structures.truncate(2);
        saved.structures[0].part_id = 24107;
        (saved.structures[0].hp, saved.structures[0].max_hp) = (100_000, 200_000);
        saved.structures[1].part_id = 28000;
        // The port's old numbers for a lv2 wall, half gone, and a sliver that must not round to 0.
        let old = |hp, max_hp| {
            let mut entry = saved.structures[0].clone();
            (entry.part_id, entry.hp, entry.max_hp) = (24013, hp, max_hp);
            entry
        };
        let extra = [old(200, 400), old(1, 1_000_000)];
        saved.structures.extend(extra);
        let mut restored = ServerWorld::new("Base ids");
        restored.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        restored.import_saved_base(&saved).unwrap();
        assert_eq!(
            restored.structures.iter().map(|s| (s.kind, s.tier, s.hp, s.max_hp)).collect::<Vec<_>>(),
            [
                (BuildPieceKind::Wall, 5, 3000, 6000),
                (BuildPieceKind::Wall, 2, 2000, 4000),
                (BuildPieceKind::Wall, 2, 1, 4000),
            ]
        );

        saved.version = 2;
        assert!(restored.import_saved_base(&saved).is_err());
    }

    /// A heading of any whole degree stays as it was through placing, moving, the save and the
    /// client's copy.
    #[test]
    fn a_heading_of_37_degrees_is_kept() {
        use crate::net::protocol::OP_PLACE_BUILD;
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        world.players.get_mut(&pid).unwrap().grounded = true;
        let (item, num) = crate::sim::building::place_cost(&world.tables, BuildPieceKind::Furnace, 1).unwrap();
        set_items(&mut world, pid, item, num);
        world.structures.clear();
        let request = WorldOpRequest {
            op: OP_PLACE_BUILD,
            target_id: 37,
            param_a: 0,
            param_b: 0,
            arg: part_id(BuildPieceKind::Furnace, 1),
            pos: (at + Vec3::Z * 3.0).to_array(),
        };
        world.apply_world_request(&address, request);
        assert_eq!(world.structures.iter().map(|part| part.yaw_deg).collect::<Vec<_>>(), [37], "{:?}", world.pending_notices);
        let id = world.structures[0].id;
        world.op_move_building(pid, id, 301, (at + Vec3::Z * 3.0).to_array());
        assert_eq!(world.structures[0].yaw_deg, 301);
        let saved = world.export_saved_base(pid);
        assert_eq!(saved.structures[0].yaw_deg, 301);
        world.import_saved_base(&saved).unwrap();
        assert_eq!(world.structures.iter().map(|part| part.yaw_deg).collect::<Vec<_>>(), [301]);
    }

    #[test]
    fn a_piece_is_placed_by_its_lv1_part_id_and_the_yaw_of_its_socket() {
        let (mut world, address, pid) = world_with_player();
        set_items(&mut world, pid, WOOD_ITEM_ID, 500);
        let at = world.players[&pid].pos + Vec3::Z * 3.0;
        let pos = at.to_array();
        // Its -x edge takes a wall of yaw 270 at `pos`.
        world.structures = vec![structure(9000, pid, BuildPieceKind::Foundation, 1, at + Vec3::new(2.0, -2.0, 0.0))];
        let place = |world: &mut ServerWorld, part: i32, yaw: u32| {
            let request = WorldOpRequest { op: OP_PLACE_BUILD, target_id: yaw, param_a: 0, param_b: 0, arg: part, pos };
            world.apply_world_request(&address, request);
        };
        // A lv2 id, a part without a shape, no id at all and yaws that no socket has.
        for (part, yaw) in [(24013, 0), (28000, 0), (0, 0), (24012, 45), (24012, u32::MAX)] {
            place(&mut world, part, yaw);
            assert_eq!(world.structures.len(), 1, "part {part} yaw {yaw}");
            assert_eq!(held(&world, pid, WOOD_ITEM_ID), 500);
        }
        place(&mut world, 24012, 270);
        let piece = &world.structures[1];
        assert_eq!((piece.kind, piece.tier, piece.yaw_deg), (BuildPieceKind::Wall, 1, 270));
        assert!(held(&world, pid, WOOD_ITEM_ID) < 500);
    }

    #[test]
    fn a_skin_id_is_kept_whole_and_only_the_driver_seat_can_be_taken() {
        use crate::net::protocol::{OP_CHANGE_BUILDING_SKIN, OP_ENTER_EXIT_VEHICLE};
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        // Beside the player and the vehicle, not between them.
        world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, at + Vec3::Z * 3.0)];
        let request = WorldOpRequest {
            op: OP_CHANGE_BUILDING_SKIN, target_id: 1, param_a: 0, param_b: 0, arg: 798_540_060, pos: [0.0; 3],
        };
        world.apply_world_request(&address, request);
        assert_eq!(world.structure_skins[&1], 798_540_060);

        world.park_test_vehicles();
        world.vehicles.truncate(1);
        world.vehicles[0].pos = at;
        let id = u32::from(world.vehicles[0].id);
        for (seat, driver) in [(1, 0), (0, pid), (1, pid), (0, 0)] {
            world.apply_world_op(&address, OP_ENTER_EXIT_VEHICLE, id, seat, 0, [0.0; 3]);
            assert_eq!(world.vehicles[0].driver_id, driver, "seat {seat}");
        }
    }

    #[test]
    fn a_sync_lists_destroyed_nodes_first_and_thirty_monsters_in_their_own_packet() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        // Damaged nodes near the player and one destroyed node far away, more than fit together.
        let node = world.nodes[0].clone();
        world.nodes = (1..=60_u16)
            .map(|id| ReplicatedResourceNode { id, pos: at + Vec3::X * f32::from(id), hp: 1, max_hp: 90, ..node.clone() })
            .collect::<Vec<_>>()
            .into();
        (world.nodes[59].hp, world.nodes[59].respawn_secs) = (0, 60.0);
        // Forty monsters nearer than the boss.
        let infected = world.enemies.iter().find(|enemy| !enemy.kind.is_world_boss()).unwrap().clone();
        let mut boss = world.enemies.iter().find(|enemy| enemy.kind.is_world_boss()).unwrap().clone();
        (boss.id, boss.pos) = (500, at + Vec3::X * 900.0);
        world.enemies = (1..=40_u16)
            .map(|id| {
                let mut enemy = infected.clone();
                (enemy.id, enemy.pos) = (id, at + Vec3::Z * (100.0 + f32::from(id)));
                enemy
            })
            .chain([boss])
            .collect();
        world.world_rev += 1;
        let sent = world.step_and_build_snapshots(0.0);
        let nodes = sent.iter().find_map(|(_, kind)| match kind {
            PacketKind::WorldStateSync { nodes, .. } => Some(nodes),
            _ => None,
        });
        let nodes = nodes.expect("a world sync");
        assert_eq!(nodes.len(), 48);
        assert!(nodes.iter().all(|node| node.hp > 0), "destroyed nodes travel in their own message");
        let enemies = sent.iter().find_map(|(_, kind)| match kind {
            PacketKind::EnemySync { enemies, .. } => Some(enemies),
            _ => None,
        });
        let ids: Vec<u16> = enemies.expect("an enemy sync").iter().map(|enemy| enemy.id).collect();
        assert_eq!(ids, [500].into_iter().chain(1..=29).collect::<Vec<_>>());
    }

    #[test]
    fn a_viewer_gets_the_names_and_hp_of_the_players_near_it() {
        let (mut world, address, pid) = world_with_player();
        world.set_stress_bots_enabled(true);
        let at = world.players[&pid].pos;
        let mut others: Vec<u16> = world.players.keys().copied().filter(|&id| id != pid).collect();
        others.sort_unstable();
        let (near, far) = (others[0], others[1]);
        world.players.retain(|&id, _| id == pid || id == near || id == far);
        // Bots walk a circle of their own; these stand where they are put.
        let peer = world.players.get_mut(&near).unwrap();
        (peer.pos, peer.hp, peer.role_name, peer.is_bot) = (at + Vec3::X * 2.0, 60, "Bob".to_owned(), false);
        let peer = world.players.get_mut(&far).unwrap();
        (peer.pos, peer.is_bot) = (at + Vec3::X * (PEER_INFO_RADIUS + 5.0), false);
        let info = |sent: Vec<(SocketAddr, PacketKind)>| {
            sent.into_iter().find_map(|(to, kind)| match kind {
                PacketKind::PeerInfo { rows } if to == address => Some(rows),
                _ => None,
            })
        };
        world.world_rev += 1;
        let rows = info(world.step_and_build_snapshots(0.0)).expect("sent with the first sync");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].player_id, rows[0].hp, rows[0].max_hp, rows[0].name.as_str()), (near, 60, 100, "Bob"));
        world.players.get_mut(&near).unwrap().hp = 30;
        world.world_rev += 1;
        let rows = info(world.step_and_build_snapshots(0.0)).expect("sent again on a change");
        assert_eq!(rows[0].hp, 30);
    }

    #[test]
    fn a_client_sees_every_destroyed_node_however_far() {
        let (mut world, address, _) = world_with_player();
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr().unwrap(), "3.14.0.0", "Account_A", 0).unwrap();
        let (_, from) = server.recv_from(&mut [0_u8; 2048]).unwrap();
        let mut seq = 0;
        let mut sync = |world: &mut ServerWorld, client: &mut NetClientState| {
            world.world_rev += 1;
            for (_, kind) in world.step_and_build_snapshots(0.0).into_iter().filter(|(to, _)| *to == address) {
                seq += 1;
                server.send_to(&encode_packet(&PacketEnvelope { seq, kind }), from).unwrap();
                client.poll_receive("Account_A", "3.14.0.0", 0);
            }
        };
        let ids: Vec<u16> = world.nodes.iter().take(80).map(|node| node.id).collect();
        assert_eq!(ids.len(), 80);
        for node in &mut world.nodes[..80] {
            node.hp = 0;
        }
        let damaged = &mut world.nodes[80];
        damaged.hp -= 1;
        let damaged = (damaged.id, damaged.hp);

        sync(&mut world, &mut client);
        let standing: Vec<u16> =
            ids.iter().copied().filter(|id| client.damaged_node_hps.get(id) != Some(&0)).collect();
        assert!(standing.is_empty(), "drawn as standing: {standing:?}");
        assert_eq!(client.damaged_node_hps.get(&damaged.0), Some(&damaged.1));

        // One stands again.
        world.nodes[79].hp = world.nodes[79].max_hp;
        sync(&mut world, &mut client);
        assert_eq!(client.damaged_node_hps.get(&ids[79]), None);
        assert_eq!(client.damaged_node_hps.get(&ids[78]), Some(&0));
    }

    #[test]
    fn a_client_skips_unknown_ids_and_keeps_the_newest_structures() {
        use super::super::protocol::{NetStructureDto, NetVehicleDto};
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr().unwrap(), "3.14.0.0", "Account_A", 0).unwrap();
        let (_, from) = server.recv_from(&mut [0_u8; 2048]).unwrap();
        let send = |client: &mut NetClientState, seq: u32, kind: PacketKind| {
            server.send_to(&encode_packet(&PacketEnvelope { seq, kind }), from).unwrap();
            client.poll_receive("Account_A", "3.14.0.0", 0);
        };
        let structures = |page: u16, first: u32, parts: &[i32]| PacketKind::StructureSync {
            page,
            structures: (first..).zip(parts).map(|(id, &part_id)| NetStructureDto {
                id, owner_id: 1, part_id, yaw_deg: 270, flags: 0, pos: [0.0; 3], hp: 200_000, max_hp: 200_000, store: 0,
            }).collect(),
        };
        let pieces = |client: &NetClientState| client.structures.values()
            .map(|s| (s.id, s.kind, s.tier, s.yaw_deg, s.hp)).collect::<Vec<_>>();
        let wall = [(1, BuildPieceKind::Wall, 3, 270, u16::MAX)];

        send(&mut client, 10, structures(0, 1, &[24014, 28000]));
        assert_eq!(pieces(&client), wall);
        assert_eq!(client.world_rev, 0, "only WorldStateSync sets the revision");

        let enemy = |id: u16, table: u8, cfg_id: i32| NetEnemyDto {
            id, table, cfg_id, flags: 0, pos: [0.0; 3], yaw: 0.0, hp: 70_000, max_hp: 100_000, shield: 0,
        };
        let vehicle = |id: u16, cfg_id: i32| NetVehicleDto {
            id, cfg_id, fuel_pct: 50, driver_id: 0, pos: [0.0; 3], heading: 0,
            velocity_half_mps: [0; 3], attitude: [0; 3], hp: 700, max_hp: 900, ammo: 0, reload_ms: 0,
        };
        send(&mut client, 11, PacketKind::WorldStateSync {
            world_rev: 7, hp: 100, wood: 0, stone: 0, iron: 0, fiber: 0, ammo: 0, bandages: 0,
            base_power_pct: 0, nodes: Vec::new(), drops: Vec::new(),
            vehicles: vec![vehicle(1, 86049), vehicle(2, 86099)],
        });
        send(&mut client, 11, PacketKind::EnemySync {
            world_rev: 7,
            enemies: vec![enemy(1, 0, 1004), enemy(2, 4, 1004), enemy(3, 0, 999_999)],
        });
        // An older world revision, then an older sequence number: both are ignored.
        send(&mut client, 12, PacketKind::EnemySync { world_rev: 6, enemies: Vec::new() });
        send(&mut client, 9, PacketKind::EnemySync { world_rev: 7, enemies: Vec::new() });
        let enemies: Vec<_> = client.enemies.values().map(|e| (e.id, e.kind, e.hp, e.max_hp)).collect();
        assert_eq!(enemies, [(1, EnemyKind::ArmoredInfected, 70_000, 100_000)]);
        let vehicles: Vec<_> = client.vehicles.values().map(|v| (v.id, v.kind, v.hp, v.max_hp)).collect();
        assert_eq!(vehicles, [(1, crate::world_physics::VehicleKind::HuracanSportsCar, 700, 900)]);
        assert_eq!(pieces(&client), wall, "WorldStateSync leaves the structures alone");

        // An older packet of the page changes nothing; one of another page leaves it alone.
        send(&mut client, 9, structures(0, 1, &[]));
        assert_eq!(pieces(&client), wall);
        send(&mut client, 12, structures(1, 7, &[24014]));
        assert_eq!(client.structures.len(), 2);
        // The pieces of a page are replaced, also by nothing.
        send(&mut client, 13, structures(0, 1, &[]));
        assert_eq!(client.structures.keys().collect::<Vec<_>>(), [&7]);
        send(&mut client, 14, structures(1, 7, &[]));
        assert!(client.structures.is_empty());
    }

    #[test]
    fn removing_the_last_structure_empties_the_client_over_real_udp() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Structure UDP").unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr(), "3.14.0.0", "Producer", 8).unwrap();
        let sync_until = |server: &mut NetServerHandle, client: &mut NetClientState, done: &dyn Fn(&NetClientState) -> bool| {
            (0..200).any(|_| {
                server.poll_and_step(0.0);
                std::thread::sleep(Duration::from_millis(1));
                client.poll_receive("Producer", "3.14.0.0", 8);
                done(client)
            })
        };
        assert!(sync_until(&mut server, &mut client, &|c| c.local_player_id.is_some()));
        let pid = client.local_player_id.unwrap();
        let pos = server.world.players[&pid].pos;
        server.world.structures = vec![structure(1, pid, BuildPieceKind::Wall, 1, pos)];
        assert!(sync_until(&mut server, &mut client, &|c| c.structures.contains_key(&1)));
        // The server must send StructureSync with a count of 0 too.
        server.world.structures.clear();
        assert!(sync_until(&mut server, &mut client, &|c| c.structures.is_empty()));
    }

    #[test]
    fn a_connecting_client_gives_up_after_ten_seconds_without_a_reply() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr().unwrap(), "3.14.0.0", "Account_A", 0).unwrap();
        let (_, from) = server.recv_from(&mut [0_u8; 2048]).unwrap();
        let later = |client: &mut NetClientState, seconds| {
            client.start_instant -= Duration::from_secs(seconds);
            client.poll_receive("Account_A", "3.14.0.0", 0);
        };
        later(&mut client, 9);
        assert_eq!(client.phase, ClientLinkPhase::Connecting);
        // Anything the server says starts the wait again.
        let pong = PacketKind::Pong { client_time_ms: 0, server_tick: 1, online_count: 0 };
        server.send_to(&encode_packet(&PacketEnvelope { seq: 1, kind: pong }), from).unwrap();
        later(&mut client, 9);
        later(&mut client, 9);
        assert_eq!(client.phase, ClientLinkPhase::Connecting);
        later(&mut client, 2);
        assert!(matches!(client.phase, ClientLinkPhase::Failed(_)), "{:?}", client.phase);
    }

    /// The nettle seed, the cultivated nettle and the cloth it gives.
    const NETTLE_SEED: i32 = 50035;
    const NETTLE_CROP: i32 = 102;
    const CLOTH: i32 = 50003;

    /// The player of `gatherer`, standing, with one nettle seed.
    fn sower() -> (ServerWorld, SocketAddr, u16) {
        let (mut world, address, pid) = gatherer();
        let player = world.players.get_mut(&pid).unwrap();
        (player.grounded, player.yaw) = (true, 0.0);
        set_items(&mut world, pid, NETTLE_SEED, 1);
        (world, address, pid)
    }

    fn sow(world: &mut ServerWorld, address: &SocketAddr) {
        use crate::net::protocol::{BagAction, OP_BAG_ACTION};
        world.apply_world_op(address, OP_BAG_ACTION, NETTLE_SEED as u32, BagAction::Use as u8, 1, [0.0; 3]);
    }

    /// One bare hand swing at the plant.
    fn swing_at_plant(world: &mut ServerWorld, address: &SocketAddr, pid: u16) {
        let player = world.players.get_mut(&pid).unwrap();
        player.swings.clear();
        let hand = crate::world_physics::hand_origin(player.pos, false, false);
        let direction = (world.plants[0].pos + Vec3::Y * 0.4 - hand).normalize();
        world.apply_world_op(address, crate::net::protocol::OP_MELEE_SWING, 0, 0, 0, direction.to_array());
    }

    #[test]
    fn a_planted_nettle_gives_cloth_after_30_minutes() {
        use crate::net::protocol::NOTICE_PLANT_PLANTED;
        let (mut world, address, pid) = sower();
        sow(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_PLANT_PLANTED, 0)]);
        assert_eq!(held(&world, pid, NETTLE_SEED), 0);
        let plant = world.plants[0].clone();
        assert_eq!((plant.row, plant.grow_secs, plant.account.as_str()), (NETTLE_CROP, 1800.0, "Account_A"));
        assert!(plant.pos.distance(GROUND + Vec3::Z * 1.2) < 0.01, "{}", plant.pos);
        // The server's step grows it.
        world.step_sim(0.5);
        assert_eq!(world.plants[0].grow_secs, 1799.5);
        world.step_plants(1799.5);
        assert_eq!(world.plants[0].grow_secs, 0.0);
        let cloth = held(&world, pid, CLOTH);
        swing_at_plant(&mut world, &address, pid);
        assert!(world.plants.is_empty());
        assert_eq!(held(&world, pid, CLOTH) - cloth, 10);
    }

    #[test]
    fn an_ungrown_plant_gives_nothing() {
        use crate::net::protocol::{NOTICE_PLANT_GROWING, NOTICE_PLANT_PLANTED};
        let (mut world, address, pid) = sower();
        sow(&mut world, &address);
        world.pending_notices.clear();
        let cloth = held(&world, pid, CLOTH);
        swing_at_plant(&mut world, &address, pid);
        assert_eq!(world.pending_notices, [(pid, NOTICE_PLANT_GROWING, 1800)]);
        assert_eq!((world.plants.len(), held(&world, pid, CLOTH)), (1, cloth));
        assert_ne!(NOTICE_PLANT_GROWING, NOTICE_PLANT_PLANTED);
        // Damage removes it, grown or not.
        let id = world.plants[0].id;
        world.burn_plants(pid, &[id]);
        assert!(world.plants.is_empty());
    }

    #[test]
    fn a_bullet_removes_a_plant_only_with_a_shot() {
        use crate::net::protocol::{OP_HIT_PLANT, OP_SPEND_AMMO};
        let (mut world, address, pid) = sower();
        sow(&mut world, &address);
        let (id, on_plant) = (world.plants[0].id, (world.plants[0].pos + Vec3::Y * 0.3).to_array());
        let player = world.players.get_mut(&pid).unwrap();
        (player.has_gun, player.held_item_id) = (true, AKM as u16);
        set_items(&mut world, pid, crate::sim::RIFLE_AMMO_ITEM_ID, 60);
        // No shot, no harm; and a shot does not reach a point far from the plant.
        world.apply_world_op(&address, OP_HIT_PLANT, id, 0, 0, on_plant);
        assert_eq!(world.plants.len(), 1);
        world.apply_world_op(&address, OP_SPEND_AMMO, AKM as u32, 0, 0, [0.0; 3]);
        world.apply_world_op(&address, OP_HIT_PLANT, id, 0, 0, (Vec3::from_array(on_plant) + Vec3::X * 3.0).to_array());
        assert_eq!((world.plants.len(), world.players[&pid].shots.len()), (1, 1));
        world.apply_world_op(&address, OP_HIT_PLANT, id, 0, 0, on_plant);
        assert!(world.plants.is_empty() && world.players[&pid].shots.is_empty());
    }

    #[test]
    fn only_the_base_owner_clears_a_visitors_plant() {
        let dir = save_file("visitors_plant").with_extension("d");
        let (mut world, pid, _) = enter_base(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        let visitor_address: SocketAddr = "127.0.0.1:31044".parse().unwrap();
        let visitor = world.accept_or_reject_client(visitor_address, "Account_B".to_owned()).unwrap();
        let pos = world.players[&pid].pos + Vec3::X;
        let plant = |account: &str| crate::sim::planting::ServerPlant { id: 1, account: account.to_owned(), row: NETTLE_CROP, pos, grow_secs: 9.0 };
        // The visitor cannot touch the owner's plant; the owner clears the visitor's.
        world.plants = vec![plant("Account_A")];
        world.burn_plants(visitor, &[1]);
        assert_eq!(world.plants.len(), 1);
        world.plants = vec![plant("Account_B")];
        world.burn_plants(pid, &[1]);
        assert!(world.plants.is_empty());
        // Nobody owns a session that is not a base.
        world.configure_battle_session(1, BattleModeRules::from_mode(2, None));
        world.plants = vec![plant("Account_B")];
        world.burn_plants(pid, &[1]);
        assert_eq!(world.plants.len(), 1);
    }

    #[test]
    fn a_seed_goes_only_into_open_ground() {
        use crate::net::protocol::{NOTICE_CANNOT_PLANT_HERE, NOTICE_CANNOT_PLANT_NOW, NOTICE_PLANT_LIMIT};
        let (mut world, address, pid) = sower();
        set_items(&mut world, pid, NETTLE_SEED, 3);
        sow(&mut world, &address);
        world.pending_notices.clear();
        // Where a plant stands already, and then in the air.
        sow(&mut world, &address);
        world.players.get_mut(&pid).unwrap().grounded = false;
        sow(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLANT_HERE, 0), (pid, NOTICE_CANNOT_PLANT_NOW, 0)]);
        assert_eq!((world.plants.len(), held(&world, pid, NETTLE_SEED)), (1, 2));
        world.players.get_mut(&pid).unwrap().grounded = true;
        let first = world.plants[0].clone();
        world.plants = (0..crate::sim::planting::MAX_PLANTS_PER_ACCOUNT as u32)
            .map(|i| crate::sim::planting::ServerPlant { id: i, pos: first.pos + Vec3::X * (10.0 + i as f32), ..first.clone() })
            .collect();
        world.pending_notices.clear();
        sow(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_PLANT_LIMIT, 0)]);
        assert_eq!(held(&world, pid, NETTLE_SEED), 2);
        // Those on other maps are of the same fifty.
        world.plants.truncate(crate::sim::planting::MAX_PLANTS_PER_ACCOUNT - 10);
        world.plants_elsewhere.insert("Account_A".to_owned(), 10);
        world.pending_notices.clear();
        sow(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_PLANT_LIMIT, 0)]);
    }

    #[test]
    fn no_seed_goes_where_a_felled_tree_comes_back() {
        use crate::net::protocol::NOTICE_CANNOT_PLANT_HERE;
        let (mut world, address, pid) = sower();
        let mut stump = node_ahead(1, ResourceNodeKind::PineTree, 1.2);
        stump.hp = 0;
        world.nodes = vec![stump].into();
        sow(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_CANNOT_PLANT_HERE, 0)]);
        assert_eq!((world.plants.len(), held(&world, pid, NETTLE_SEED)), (0, 1));
    }

    #[test]
    fn a_wild_plant_sometimes_gives_a_seed_of_its_own() {
        let (mut world, _, _) = gatherer();
        // The drop tables of the wild nettle and mushroom; coral's has no seed.
        let seeds: Vec<_> = (0..200).filter_map(|_| world.roll_wild_seed(3003)).collect();
        assert!((20..=60).contains(&seeds.len()), "{}", seeds.len());
        assert!(seeds.iter().all(|&seed| seed == NETTLE_SEED));
        assert!((0..200).filter_map(|_| world.roll_wild_seed(3001)).all(|seed| seed == 50036));
        let coral = world.tables.cut_plants.iter().find(|plant| plant.id == ResourceNodeKind::Coral.plant_id().unwrap());
        let coral = coral.unwrap().drop_id;
        assert!((0..200).all(|_| world.roll_wild_seed(coral).is_none()));
    }

    #[test]
    fn a_plant_survives_save_and_reload() {
        use crate::config::{BaseSaveData, SavedPlant};
        let dir = save_file("plants").with_extension("d");
        let (path, _) = left_base(&dir);
        let (mut world, pid, _) = enter_base(&dir);
        let pos = world.structures[0].pos + Vec3::X * 20.0;
        let account = world.players[&pid].account_name.clone();
        world.plants.push(crate::sim::planting::ServerPlant { id: 1, account, row: NETTLE_CROP, pos, grow_secs: 99.5 });
        world.save_base(pid).unwrap();
        let saved = SavedPlant { map_id: BASE_MAP_ID, row: NETTLE_CROP, x: pos.x, y: pos.y, z: pos.z, grow_secs: 100 };
        assert_eq!(BaseSaveData::load_from_disk(&path).unwrap().plants, std::slice::from_ref(&saved));

        // A session of another map keeps it and adds its own.
        let (mut battle, rival) = session_on(1);
        battle.data_dir = dir.clone();
        battle.import_saved_base(&BaseSaveData::load_from_disk(&path).unwrap()).unwrap();
        assert!(battle.plants.is_empty());
        let account = battle.players[&rival].account_name.clone();
        // The one on the base counts toward the account's limit here too.
        assert_eq!(battle.plants_elsewhere.get(&account), Some(&1));
        battle.plants.push(crate::sim::planting::ServerPlant { id: 2, account, row: 11, pos, grow_secs: 0.0 });
        battle.autosave(rival);
        let kept = BaseSaveData::load_from_disk(&path).unwrap().plants;
        assert_eq!(kept.iter().map(|plant| (plant.map_id, plant.row)).collect::<Vec<_>>(), [(1, 11), (BASE_MAP_ID, NETTLE_CROP)]);

        let (world, pid, _) = enter_base(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(world.plants.len(), 1);
        assert_eq!(
            (world.plants[0].row, world.plants[0].pos, world.plants[0].grow_secs, &world.plants[0].account),
            (NETTLE_CROP, pos, 100.0, &world.players[&pid].account_name),
        );
    }

    #[test]
    fn a_super_ore_survives_save_and_reload() {
        use crate::config::BaseSaveData;
        let dir = save_file("super_ores").with_extension("d");
        let (path, _) = left_base(&dir);
        let (mut world, pid, _) = enter_base(&dir);
        let (id, kind) = world.nodes.iter().find_map(|node| Some((node.id, node.kind.super_ore()?))).expect("the base has ore");
        let node = |world: &ServerWorld| {
            world.nodes.iter().find(|node| node.id == id).map(|node| (node.kind, node.hp, node.max_hp)).unwrap()
        };
        let set = |world: &mut ServerWorld, hp: u16| {
            let node = world.nodes.iter_mut().find(|node| node.id == id).unwrap();
            (node.kind, node.max_hp, node.hp) = (kind, kind.max_hp(), hp);
        };
        set(&mut world, 1234);
        world.save_base(pid).unwrap();

        // A session of another map keeps it.
        let (mut battle, rival) = session_on(1);
        battle.data_dir = dir.clone();
        battle.import_saved_base(&BaseSaveData::load_from_disk(&path).unwrap()).unwrap();
        battle.autosave(rival);
        assert_eq!(BaseSaveData::load_from_disk(&path).unwrap().super_ores.len(), 1);

        let (mut world, pid, _) = enter_base(&dir);
        assert_eq!(node(&world), (kind, 1234, kind.max_hp()));
        // Mined out, it is gone from the file, and the node comes back plain.
        set(&mut world, 0);
        world.save_base(pid).unwrap();
        let (world, _, _) = enter_base(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(node(&world), (kind.base_ore(), kind.base_ore().max_hp(), kind.base_ore().max_hp()));
    }

    /// A player of `gatherer` with a detector, and a whole node of `kind` two metres ahead.
    fn prospector(kind: ResourceNodeKind) -> (ServerWorld, SocketAddr, u16) {
        use crate::sim::SUPER_DETECTOR_ID;
        let (mut world, address, pid) = gatherer();
        world.nodes = vec![node_ahead(1, kind, 2.0)].into();
        set_items(&mut world, pid, SUPER_DETECTOR_ID, 1);
        (world, address, pid)
    }

    fn detect(world: &mut ServerWorld, address: &SocketAddr) {
        use crate::net::protocol::{BagAction, OP_BAG_ACTION};
        world.apply_world_op(address, OP_BAG_ACTION, crate::sim::SUPER_DETECTOR_ID as u32, BagAction::Use as u8, 1, [0.0; 3]);
    }

    #[test]
    fn the_detector_turns_an_iron_node_into_a_super_iron_node() {
        use crate::net::protocol::{NOTICE_NO_ORE_FOR_DETECTOR, NOTICE_SUPER_ORE_MADE};
        use crate::sim::SUPER_DETECTOR_ID;
        // A copper node has no super ore, so the detector is kept.
        let (mut world, address, pid) = prospector(ResourceNodeKind::CopperOre);
        detect(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_NO_ORE_FOR_DETECTOR, 0)]);
        assert_eq!(held(&world, pid, SUPER_DETECTOR_ID), 1);

        let (mut world, address, pid) = prospector(ResourceNodeKind::IronOre);
        detect(&mut world, &address);
        assert_eq!(world.pending_notices, [(pid, NOTICE_SUPER_ORE_MADE, 0)]);
        let node = world.nodes[0].clone();
        assert_eq!((node.kind, node.hp, node.max_hp), (ResourceNodeKind::SuperOre(10014), 6000, 6000));
        assert_eq!((node.kind.base_ore(), held(&world, pid, SUPER_DETECTOR_ID)), (ResourceNodeKind::IronOre, 0));
        // It travels as a super ore.
        let dto = crate::net::protocol::NetStructureDto {
            id: 1, owner_id: 0, part_id: 10014, yaw_deg: 90, flags: 0, pos: node.pos.to_array(), hp: 6000, max_hp: 6000, store: 0,
        };
        assert_eq!(super::super_ore_node(&dto).map(|node| (node.id, node.kind, node.hp)), Some((1, node.kind, 6000)));
        // Mined out, it comes back as the plain ore.
        (world.nodes[0].hp, world.nodes[0].respawn_secs) = (0, 1.0);
        world.step_nodes(2.0);
        let node = &world.nodes[0];
        assert_eq!((node.kind, node.hp, node.max_hp), (ResourceNodeKind::IronOre, 300, 300));
    }

    #[test]
    fn a_super_node_gives_twenty_times_the_ore() {
        use crate::sim::{IRON_ORE_ITEM_ID, REFINED_ORE_ITEM_ID};
        let (mut world, address, pid) = prospector(ResourceNodeKind::IronOre);
        detect(&mut world, &address);
        let items = [IRON_ORE_ITEM_ID, REFINED_ORE_ITEM_ID];
        let before = items.map(|item| held(&world, pid, item));
        let mut hits = 0;
        while world.nodes[0].hp > 0 {
            swing(&mut world, &address, pid, 0);
            hits += 1;
            assert!(hits <= 200, "{}", world.nodes[0].hp);
        }
        // Each hit takes what it takes from a plain node, so there are twenty times as many.
        assert_eq!(hits, 200);
        assert_eq!(gained(&world, pid, items, before), [7200, 800]);
    }
}
