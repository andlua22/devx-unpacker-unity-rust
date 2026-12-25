//! Pure `std::net::UdpSocket` authoritative server (up to 100 players) and client transport
//! running on Bevy `FixedUpdate`.

use std::collections::{BTreeMap, HashMap};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;

use crate::combat_consts::{CombatConsts, HIT_FLAG_SPLASH, HitZone};
use crate::config::{GameConfigs, ServerEntry};
use crate::crafting::{
    CraftCatalog, CraftContext, CraftMode, CraftQueue, CraftRequest, ItemAmount, ItemInventory,
};
use crate::gun_stats::GunStatsTable;
use crate::world_physics::{
    BuildPieceKind, EnemyKind, LootDropKind, PERSONAL_ISLAND_MAP_ID, ReplicatedEnemy,
    ReplicatedLootDrop, ReplicatedResourceNode, ReplicatedStructure, ResourceNodeKind,
    TerrainColliderGrid, WATER_SWIM_DEPTH, generate_default_enemies, generate_default_loot_drops,
    generate_default_resource_nodes, is_installed_playable_map, map_world_spec,
    step_player_kinematics,
};

use super::gs::BattleModeRules;
use super::interest::{InterestGrid, SpatialPeer};
use super::protocol::{
    BTN_AIM, BTN_ATTACK, BTN_CROUCH, BTN_HAS_GUN, BTN_JUMP, BTN_MELEE, BTN_PRONE, BTN_RELOAD,
    BTN_SPRINT, GsToBsHandoffDto, LOBBY_OP_CLAIM_ACHIEVEMENT, LOBBY_OP_CLAIM_MAIL,
    LOBBY_OP_CREATE_OR_JOIN_LEGION, LOBBY_OP_FRIEND_ACTION, LOBBY_OP_QUERY_LEADERBOARD,
    LOBBY_OP_SHOP_BUY, LOBBY_OP_UPGRADE_TALENT, MAX_PLAYERS, MAX_SNAPSHOT_PEERS,
    MAX_SYNC_EFFECTS, MAX_SYNC_PEER_SEX, MAX_SYNC_SKINS, MAX_SYNC_SOUNDS, NetBattleStatusSync,
    NetEffectBroadcast, NetEnemyDto, NetLootDropDto, NetPeerSexDto, NetPlayerState,
    NetSoundBroadcast, BagAction, OP_BAG_ACTION, OP_BUILD_CHILD_PART, OP_CHANGE_BUILDING_SKIN,
    OP_CHANGE_CAMERA_STATE, OP_LEARN_DRAWING, OP_PICKUP_BUILDING, OP_SYNC_EFFECT,
    OP_SYNC_PLAYER_SEX, OP_SYNC_SOUND, PLAYER_ANIM_AIM_IDLE,
    PLAYER_ANIM_CROUCH_IDLE, PLAYER_ANIM_CROUCH_MOVE, PLAYER_ANIM_DEAD, PLAYER_ANIM_IDLE,
    PLAYER_ANIM_JUMP, PLAYER_ANIM_MELEE_ATTACK, PLAYER_ANIM_PRONE_IDLE, PLAYER_ANIM_PRONE_MOVE,
    PLAYER_ANIM_RELOAD, PLAYER_ANIM_RUN, PLAYER_ANIM_SHOOT, PLAYER_ANIM_SWIM_IDLE,
    PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM, PLAYER_ANIM_WALK, PacketEnvelope,
    PacketKind, ServerRealm, TICK_HZ, decode_packet, encode_packet,
};

const PLAYER_MOVE_SPEED: f32 = 5.5;
const PLAYER_SPRINT_SPEED: f32 = 8.4;

const WOOD_ITEM_ID: i32 = 50001;
const CLOTH_ITEM_ID: i32 = 50003;
const STONE_ITEM_ID: i32 = 50006;
const IRON_ITEM_ID: i32 = 50008;
const RIFLE_AMMO_ITEM_ID: i32 = 53202;
const BANDAGE_ITEM_ID: i32 = 55101;
const MAX_GENERATED_DROPS: usize = 32;
const MAX_DISCARDED_STACKS: usize = 32;
const STARTER_RED_DOT_BLUEPRINT_ID: i32 = 57008;
const STARTER_HELMET_BLUEPRINT_ID: i32 = 57048;
const STARTER_RED_DOT_OPTIC_ID: i32 = 53601;
const STARTER_HIDE_HELMET_ID: i32 = 54003;

/// Maximum delay between `OP_SPEND_AMMO` and its delayed projectile hit packet.
const SHOT_HIT_WINDOW_TICKS: u32 = (3.5 * TICK_HZ) as u32;
const PLAYER_HIT_RADIUS_M: f32 = 3.0;
const EXPLOSIVE_PLAYER_RADIUS_M: f32 = 8.5;

fn initial_inventory(catalog: &CraftCatalog) -> ItemInventory {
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

fn load_battle_level_thresholds() -> Vec<(u8, u32)> {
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
    pub equipped_weapon_id: i32,
    pub talent_physique_lv: u8,
    pub talent_mental_lv: u8,
    pub unlocked_talent_count: u8,
    pub blueprint_count: u8,
    pub ticket_id: u64,
    pub inventory: ItemInventory,
    pub craft_queue: CraftQueue,
    pub craft_context: CraftContext,
    pub craft_requests: HashMap<u32, (CraftRequest, i64, bool, String)>,
    newest_craft_request: Option<u32>,
    pub radiation: u16,
    pub hunger: f32,
    pub thirst: f32,
    pub battle_level: u8,
    pub battle_exp: u32,
    pub camera_state: u8,
    pub is_bot: bool,
    pub last_heard_tick: u32,
    last_input_seq: Option<u32>,
    last_swing_tick: Option<u32>,
    pub gun_magazines: HashMap<i32, u16>,
    pub last_shot: Option<ServerShot>,
    pub pending_shot_hits: u16,
}

/// One server-registered firearm discharge used to validate delayed hit packets.
#[derive(Debug, Clone, Copy)]
pub struct ServerShot {
    pub gun_id: i32,
    pub tick: u32,
    pub origin: Vec3,
}

impl ServerPlayer {
    pub(crate) fn wood(&self) -> u32 {
        self.inventory.amount(WOOD_ITEM_ID) as u32
    }
    fn stone(&self) -> u32 {
        self.inventory.amount(STONE_ITEM_ID) as u32
    }
    fn iron(&self) -> u32 {
        self.inventory.amount(IRON_ITEM_ID) as u32
    }
    fn fiber(&self) -> u32 {
        self.inventory.amount(CLOTH_ITEM_ID) as u32
    }
    fn ammo(&self) -> u16 {
        self.inventory
            .amount(RIFLE_AMMO_ITEM_ID)
            .min(i32::from(u16::MAX)) as u16
    }
    fn bandages(&self) -> u16 {
        self.inventory
            .amount(BANDAGE_ITEM_ID)
            .min(i32::from(u16::MAX)) as u16
    }

    fn grant(&mut self, catalog: &CraftCatalog, items: &[(i32, i32)]) {
        let amounts: Vec<_> = items
            .iter()
            .map(|&(item_id, num)| ItemAmount { item_id, num })
            .collect();
        let _ = self.inventory.add_atomic(catalog, &amounts);
    }

    fn spend(&mut self, items: &[(i32, i32)]) -> bool {
        let amounts: Vec<_> = items
            .iter()
            .filter(|(_, num)| *num > 0)
            .map(|&(item_id, num)| ItemAmount { item_id, num })
            .collect();
        self.inventory.consume_atomic(&amounts).is_ok()
    }

    fn movement_animation(&self, depth: f32) -> u8 {
        let moving = self.velocity.xz().length_squared() > 0.04;
        if self.hp == 0 {
            PLAYER_ANIM_DEAD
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
        } else if moving && self.sprint {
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
    pub(super) players: HashMap<u16, ServerPlayer>,
    pub craft_catalog: CraftCatalog,
    pub storage_server_id: u32,
    battle_craft_mode: CraftMode,
    battle_mode: i32,
    pub battle_rules: BattleModeRules,
    pub active_handoffs: HashMap<u16, GsToBsHandoffDto>,
    pub rejected_realm_packets: u32,
    saved_production: HashMap<String, (ItemInventory, CraftQueue)>,
    detached_building_owners: HashMap<u32, String>,
    addr_to_id: HashMap<SocketAddr, u16>,
    grid: InterestGrid,
    pub terrain: TerrainColliderGrid,
    pub structures: Vec<ReplicatedStructure>,
    pub nodes: Vec<ReplicatedResourceNode>,
    pub enemies: Vec<ReplicatedEnemy>,
    pub loot_drops: Vec<ReplicatedLootDrop>,
    pub vehicles: Vec<crate::world_physics::ReplicatedVehicle>,
    turret_cooldowns: HashMap<u32, f32>,
    vehicle_fire_ticks: HashMap<(u16, u8), u32>,
    pub generator_fuels: HashMap<u32, f32>,
    pub generator_active: HashMap<u32, bool>,
    pub base_power_pct: u8,
    pub structure_skins: HashMap<u32, i32>,
    pub pending_effects: Vec<NetEffectBroadcast>,
    pub pending_sounds: Vec<NetSoundBroadcast>,
    pub battle_level_thresholds: Vec<(u8, u32)>,
    next_build_id: u32,
    pub next_drop_id: u16,
    pub world_rev: u32,
    last_broadcast_rev: u32,
    pub chat_log: Vec<(u8, u16, String, String)>,
    pub server_legions: Vec<(u32, String, u32)>,
    pub player_wallets: HashMap<String, (u32, u32, u32)>,
    pub monster_specs: crate::monster_controller::MonsterSpecTable,
    hand_tools: crate::weapons::HandAttackController,
    gun_stats: GunStatsTable,
    vehicle_combat: crate::vehicle_combat::VehicleCombatTable,
    combat_consts: CombatConsts,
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
        let nodes = generate_default_resource_nodes(&terrain);
        let mut enemies = generate_default_enemies(&terrain);
        let loot_drops = generate_default_loot_drops(&terrain);
        let vehicles = crate::world_physics::generate_default_vehicles(&terrain);
        let battle_level_thresholds = load_battle_level_thresholds();
        let close_weapons = std::fs::read(crate::config::resolve_assets_root().join("config/cfg.CloseWeaponCfg.json")).ok()
            .and_then(|bytes| serde_json::from_slice::<crate::config::DecodedOcFile<crate::config::CloseWeaponEntry>>(&bytes).ok());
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
        for enemy in &mut enemies {
            if let Some(boss) = vehicle_combat.boss(enemy.kind) {
                enemy.hp = boss.max_hp;
                enemy.max_hp = boss.max_hp;
            }
        }
        Self {
            server_name: server_name.into(),
            tick: 0,
            next_player_id: 1,
            players: HashMap::with_capacity(MAX_PLAYERS),
            craft_catalog,
            hand_tools: crate::weapons::HandAttackController::from_close_weapons(close_weapons.as_ref().map_or(&[], |file| file.records.as_slice())),
            gun_stats,
            vehicle_combat,
            combat_consts,
            storage_server_id: 0,
            battle_craft_mode: CraftMode::Island,
            battle_mode: 0,
            battle_rules: BattleModeRules::default(),
            active_handoffs: HashMap::new(),
            rejected_realm_packets: 0,
            saved_production: HashMap::new(),
            detached_building_owners: HashMap::new(),
            addr_to_id: HashMap::with_capacity(MAX_PLAYERS),
            grid: InterestGrid::default(),
            terrain,
            structures: Vec::new(),
            nodes,
            enemies,
            loot_drops,
            vehicles,
            turret_cooldowns: HashMap::new(),
            vehicle_fire_ticks: HashMap::new(),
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
            server_legions: vec![
                (1, "Rust Vanguard".to_owned(), 48),
                (2, "Harbor Raiders".to_owned(), 32),
            ],
            player_wallets: HashMap::new(),
            monster_specs: crate::monster_controller::MonsterSpecTable::default(),
        }
    }

    pub fn set_monster_specs(&mut self, configs: &GameConfigs) {
        self.monster_specs = crate::monster_controller::MonsterSpecTable::from_configs(configs);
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
        let catalog = self.craft_catalog.clone();
        for p in self.players.values_mut() {
            if !p.is_bot {
                let _ = p.inventory.add(&catalog, item_id, num);
            }
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn place_swim_capture_player(&mut self, pid: u16) -> Option<Vec3> {
        let boat = self.vehicles.iter().find(|vehicle| vehicle.kind.is_watercraft())?;
        let point = [6.0, 12.0, 24.0, 48.0].into_iter().flat_map(|radius| {
            (0..16).map(move |step| boat.pos.xz() + Vec2::from_angle(step as f32 * std::f32::consts::TAU / 16.0) * radius)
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
            if !p.is_bot {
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
            if !p.is_bot {
                p.hp = 1;
            }
        }
    }

    pub fn gm_spawn_vehicle(&mut self, kind: crate::world_physics::VehicleKind) {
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
        let y = if kind.is_watercraft() {
            sea_y - 0.12
        } else {
            self.terrain
                .ground_y(pos_xz.x, pos_xz.z)
                .max(sea_y + 0.35)
        };
        let next_id = self
            .vehicles
            .iter()
            .map(|v| v.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.vehicles.push(crate::world_physics::ReplicatedVehicle {
            id: next_id,
            kind,
            pos: Vec3::new(pos_xz.x, y, pos_xz.z),
            yaw: base.1,
            velocity: Vec3::ZERO,
            hp: kind.max_hp(),
            max_hp: kind.max_hp(),
            fuel: kind.max_fuel(),
            max_fuel: kind.max_fuel(),
            driver_id: 0,
            weapon_cooldown: 0.0,
            attitude: default(),
        });
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub fn gm_spawn_monster(&mut self, kind: crate::world_physics::EnemyKind) {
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
        let y = if kind == EnemyKind::BossHelicopter {
            ground_y + 18.0
        } else {
            ground_y
        };
        let next_id = self
            .enemies
            .iter()
            .map(|e| e.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let max_hp = self.vehicle_combat.boss(kind).map_or_else(
            || match kind {
                EnemyKind::BossTank => 1600_u32,
                EnemyKind::BossHelicopter => 1400_u32,
                EnemyKind::PortBossMech => 1100_u32,
                EnemyKind::PortBrute => 260_u32,
                EnemyKind::ZombieRunner => 120_u32,
            },
            |boss| boss.max_hp,
        );
        let spawn_pos = Vec3::new(pos_xz.x, y, pos_xz.z);
        self.enemies.push(ReplicatedEnemy {
            id: next_id,
            kind,
            pos: spawn_pos,
            home_pos: spawn_pos,
            yaw: base.1 + std::f32::consts::PI,
            is_moving: false,
            is_attacking: false,
            smoke: false,
            burning: false,
            crashed: false,
            rocket_salvo: false,
            machine_gun_salvo: false,
            hp: max_hp,
            max_hp,
            attack_cooldown: 0.5,
            bazooka_cooldown: 0.0,
            attack_flash: 0.0,
            bazooka_flash: 0.0,
            respawn_secs: 0.0,
        });
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub fn apply_lobby_sync(
        &mut self,
        src: &SocketAddr,
        op: u8,
        target_id: i32,
        param: i32,
        text: &str,
    ) -> PacketKind {
        let account = self
            .addr_to_id
            .get(src)
            .and_then(|id| self.players.get(id))
            .map(|p| p.account_name.clone())
            .unwrap_or_else(|| "Survivor".to_owned());
        let wallet = self
            .player_wallets
            .entry(account.clone())
            .or_insert((2_500, 50, 180));
        let mut accepted = true;
        let msg = match op {
            LOBBY_OP_SHOP_BUY => {
                let cost = u32::try_from(param.max(0)).unwrap_or(0);
                if wallet.0 >= cost {
                    wallet.0 -= cost;
                    format!("Purchased shop #{target_id}")
                } else {
                    accepted = false;
                    "Insufficient gold".to_owned()
                }
            }
            LOBBY_OP_CLAIM_MAIL => {
                wallet.0 = wallet.0.saturating_add(500);
                wallet.2 = wallet.2.saturating_add(20);
                format!("Claimed mail #{target_id}")
            }
            LOBBY_OP_CLAIM_ACHIEVEMENT => {
                wallet.0 = wallet.0.saturating_add(250);
                wallet.1 = wallet.1.saturating_add(15);
                format!("Claimed achievement #{target_id}")
            }
            LOBBY_OP_UPGRADE_TALENT => format!("Talent #{target_id} Lv.{}", param.max(1)),
            LOBBY_OP_CREATE_OR_JOIN_LEGION => {
                let clean = clamp_utf8(text.trim(), 48);
                if !clean.is_empty() && !self.server_legions.iter().any(|(_, n, _)| n == &clean) {
                    let next_id = self.server_legions.len() as u32 + 1;
                    self.server_legions.push((next_id, clean.clone(), 1));
                    format!("Created legion {clean}")
                } else {
                    format!("Joined legion #{target_id}")
                }
            }
            LOBBY_OP_FRIEND_ACTION => format!("Friend roster updated ({account})"),
            LOBBY_OP_QUERY_LEADERBOARD => {
                let online = self.players.len();
                format!("Leaderboard: #1 {account} ({online}/{MAX_PLAYERS} online)")
            }
            _ => {
                accepted = false;
                format!("Unsupported lobby op {op}")
            }
        };
        let (gold, coupons, diamond) = *wallet;
        PacketKind::LobbySyncResponse {
            op,
            target_id,
            accepted,
            gold,
            coupons,
            diamond,
            message: clamp_utf8(&msg, 240),
        }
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

        let player_id = self.allocate_player_id().ok_or("server_full_100")?;
        let hub = self.terrain.spawn_xz;
        let ring_angle = (f32::from(player_id) * 0.618_034) * std::f32::consts::TAU;
        let spawn_r = 3.0 + (f32::from(player_id % 8)) * 0.45;
        let sx = hub.x + ring_angle.cos() * spawn_r;
        let sz = hub.y + ring_angle.sin() * spawn_r;
        let sy = self.terrain.ground_y(sx, sz);

        let (inventory, craft_queue) =
            self.saved_production
                .remove(&account_name)
                .unwrap_or_else(|| {
                    (
                        initial_inventory(&self.craft_catalog),
                        CraftQueue::default(),
                    )
                });
        for structure in &mut self.structures {
            if self.detached_building_owners.get(&structure.id) == Some(&account_name) {
                structure.owner_id = player_id;
                self.detached_building_owners.remove(&structure.id);
            }
        }
        self.players.insert(
            player_id,
            ServerPlayer {
                player_id,
                account_name: account_name.clone(),
                pos: Vec3::new(sx, sy, sz),
                wish_xz: Vec2::ZERO,
                yaw: 0.0,
                velocity: Vec3::ZERO,
                grounded: true,
                jump_pressed: false,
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
                equipped_weapon_id: 0,
                talent_physique_lv: 1,
                talent_mental_lv: 1,
                unlocked_talent_count: 0,
                blueprint_count: 0,
                ticket_id: 0,
                inventory,
                craft_queue,
                craft_context: CraftContext {
                    mode: self.battle_craft_mode,
                    battle_mode: self.battle_mode,
                    queue_limit: 5,
                    ..Default::default()
                },
                craft_requests: HashMap::new(),
                newest_craft_request: None,
                radiation: 0,
                hunger: 94., thirst: 92.,
                battle_level: 1,
                battle_exp: 0,
                camera_state: 0,
                is_bot: false,
                last_heard_tick: self.tick,
                last_input_seq: None,
                last_swing_tick: None,
                gun_magazines: HashMap::new(),
                last_shot: None,
                pending_shot_hits: 0,
            },
        );
        self.addr_to_id.insert(addr, player_id);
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
        if target_map == PERSONAL_ISLAND_MAP_ID {
            effective_rules.pvp_enabled = false;
            effective_rules.raid_enabled = false;
            effective_rules.is_base_mode = true;
            effective_rules.craft_mode = CraftMode::Island;
            effective_rules.gather_multiplier = effective_rules.gather_multiplier.max(3);
        }
        self.configure_battle_rules(effective_rules);
        if self.terrain.map_id != target_map {
            self.terrain = TerrainColliderGrid::load_for_map(target_map);
            self.nodes = generate_default_resource_nodes(&self.terrain);
            self.enemies = generate_default_enemies(&self.terrain);
            self.loot_drops = generate_default_loot_drops(&self.terrain);
            self.vehicles = crate::world_physics::generate_default_vehicles(&self.terrain);
            self.structures.clear();
            self.detached_building_owners.clear();
            self.turret_cooldowns.clear();
            self.generator_fuels.clear();
            self.generator_active.clear();
            self.structure_skins.clear();
            self.base_power_pct = 0;
            let hub = self.terrain.spawn_xz;
            for p in self.players.values_mut() {
                let ring_angle = (f32::from(p.player_id) * 0.618_034) * std::f32::consts::TAU;
                let spawn_r = 3.0 + (f32::from(p.player_id % 8)) * 0.45;
                let sx = hub.x + ring_angle.cos() * spawn_r;
                let sz = hub.y + ring_angle.sin() * spawn_r;
                p.pos = Vec3::new(sx, self.terrain.ground_y(sx, sz), sz);
                p.velocity = Vec3::ZERO;
                p.grounded = true;
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Seeds a starter Personal Island homestead veranda (2x2 foundation + ramp + workbench + furnace
    /// + tool cupboard + fueled generator) when entering a fresh Personal Island with no saved base yet.
    pub fn seed_personal_island_homestead(&mut self, owner_id: u16) {
        if self.terrain.map_id != PERSONAL_ISLAND_MAP_ID || !self.structures.is_empty() {
            return;
        }
        let step = crate::world_physics::BUILD_GRID_SIZE;
        let base_x = ((self.terrain.spawn_xz.x + 14.0) / step).round() * step;
        let base_z = ((self.terrain.spawn_xz.y + 6.0) / step).round() * step;
        let ground_y = self
            .terrain
            .ground_y(base_x, base_z)
            .max(self.terrain.sea_level_y + 0.5);
        let found_y = ground_y - 1.25;
        let deck_y = found_y + 2.0;

        let mut push_piece = |kind: BuildPieceKind, pos: Vec3, rot_steps: u8| -> u32 {
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            let max_hp = kind.max_hp_for_tier(1);
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier: 1,
                is_open: false,
                pos,
                rot_steps,
                hp: max_hp,
                max_hp,
            });
            id
        };

        for ix in 0..2 {
            for iz in 0..2 {
                push_piece(
                    BuildPieceKind::Foundation,
                    Vec3::new(base_x + ix as f32 * step, found_y, base_z + iz as f32 * step),
                    0,
                );
            }
        }
        push_piece(
            BuildPieceKind::Ramp,
            Vec3::new(base_x - step, ground_y, base_z),
            1,
        );
        push_piece(
            BuildPieceKind::Workbench,
            Vec3::new(base_x + 0.4, deck_y, base_z + step - 0.6),
            0,
        );
        push_piece(
            BuildPieceKind::Furnace,
            Vec3::new(base_x + step - 0.4, deck_y, base_z + step - 0.6),
            0,
        );
        push_piece(
            BuildPieceKind::TerritoryCabinet,
            Vec3::new(base_x + step + 0.6, deck_y, base_z + 0.4),
            3,
        );
        let gen_id = push_piece(
            BuildPieceKind::Generator,
            Vec3::new(base_x + 0.4, deck_y, base_z - 0.6),
            0,
        );
        self.generator_fuels.insert(gen_id, 100.0);
        self.generator_active.insert(gen_id, true);
        self.base_power_pct = 100;
        self.world_rev = self.world_rev.wrapping_add(1);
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
            p.equipped_weapon_id = dto.equipped_weapon_id;
            p.talent_physique_lv = dto.talent_physique_lv;
            p.talent_mental_lv = dto.talent_mental_lv;
            p.unlocked_talent_count = dto.unlocked_talent_count;
            p.blueprint_count = dto.blueprint_count;
            p.ticket_id = dto.ticket_id;
            let scaled_max_hp =
                100_u16.saturating_add(u16::from(dto.talent_physique_lv.saturating_sub(1)) * 10);
            p.max_hp = scaled_max_hp;
            p.hp = scaled_max_hp;
        }
        self.active_handoffs.insert(player_id, dto);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    fn allocate_player_id(&mut self) -> Option<u16> {
        for _ in 0..=u16::MAX {
            let cand = self.next_player_id.max(1);
            self.next_player_id = self.next_player_id.wrapping_add(1).max(1);
            if !self.players.contains_key(&cand) {
                return Some(cand);
            }
        }
        None
    }

    pub fn remove_addr(&mut self, addr: &SocketAddr) {
        if let Some(id) = self.addr_to_id.remove(addr)
            && let Some(player) = self.players.remove(&id)
        {
            for structure in self
                .structures
                .iter_mut()
                .filter(|structure| structure.owner_id == id)
            {
                self.detached_building_owners
                    .insert(structure.id, player.account_name.clone());
                structure.owner_id = 0;
            }
            self.saved_production
                .insert(player.account_name, (player.inventory, player.craft_queue));
            self.world_rev = self.world_rev.wrapping_add(1);
        }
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
        // BuildManager.AimDis is initialized to 4.5 in the native controller.
        context.workbenches = self
            .structures
            .iter()
            .filter(|structure| {
                structure.kind == BuildPieceKind::Workbench
                    && structure.hp > 0
                    && structure.pos.distance_squared(player.pos) <= 4.5 * 4.5
            })
            .map(|structure| crate::crafting::WorkbenchAccess {
                facility_id: i64::from(structure.id),
                kind: 1,
                level: i32::from(structure.tier),
            })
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
                    equipped_weapon_id: 0,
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
                    craft_requests: HashMap::new(),
                    newest_craft_request: None,
                    radiation: 0,
                    hunger: 94., thirst: 92.,
                    battle_level: 1,
                    battle_exp: 0,
                    camera_state: 0,
                    is_bot: true,
                    last_heard_tick: self.tick,
                    last_input_seq: None,
                    last_swing_tick: None,
                    gun_magazines: HashMap::new(),
                    last_shot: None,
                    pending_shot_hits: 0,
                },
            );
            idx += 1;
        }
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

    fn ammo_item_for_gun(gun_id: i32) -> i32 {
        if gun_id == crate::weapons::HARPOON_ID {
            53904
        } else {
            RIFLE_AMMO_ITEM_ID
        }
    }

    /// Validates one firearm discharge against `cfg.GunCfg` and consumes its authoritative ammo.
    fn begin_authoritative_shot(&mut self, pid: u16, gun_id: i32) -> bool {
        let Some(stats) = self.gun_stats.get(gun_id).cloned() else {
            return false;
        };
        let Some(shooter_pos) = self.players.get(&pid).map(|player| player.pos) else {
            return false;
        };
        if self.terrain.water_depth(shooter_pos) > WATER_SWIM_DEPTH && !stats.use_in_water {
            return false;
        }
        let tick = self.tick;
        let Some(player) = self.players.get_mut(&pid) else {
            return false;
        };
        if player.hp == 0
            || !player.has_gun
            || i32::from(player.held_item_id) != gun_id
            || player.reloading
        {
            return false;
        }
        if let Some(shot) = player.last_shot
            && shot.gun_id == gun_id
            && shot.tick == tick
            && player.pending_shot_hits > 0
        {
            return true;
        }
        if let Some(shot) = player.last_shot
            && shot.gun_id == gun_id
        {
            let elapsed = tick.wrapping_sub(shot.tick) as f32 / TICK_HZ as f32;
            let required = stats.fire_interval.min(stats.auto_fire_interval).max(0.0);
            if elapsed + (1.0 / TICK_HZ as f32) < required {
                return false;
            }
        }

        let ammo_item = Self::ammo_item_for_gun(gun_id);
        let reserve = player
            .inventory
            .amount(ammo_item)
            .clamp(0, i32::from(u16::MAX)) as u16;
        if reserve == 0 {
            return false;
        }
        let current_magazine = *player
            .gun_magazines
            .entry(gun_id)
            .or_insert(stats.mag_capacity.min(reserve));
        if current_magazine == 0 {
            return false;
        }
        if !player.spend(&[(ammo_item, 1)]) {
            return false;
        }
        player
            .gun_magazines
            .insert(gun_id, current_magazine.saturating_sub(1));
        player.last_shot = Some(ServerShot {
            gun_id,
            tick,
            origin: player.pos,
        });
        player.pending_shot_hits = if stats.is_explosive {
            16
        } else {
            u16::from(stats.pellets.max(1))
        };
        true
    }

    /// Resolves the cfg-mounted weapon for a player's current vehicle seat.
    ///
    /// `slot` mirrors the client selector: `0` = primary cannon/rocket launcher,
    /// `1` = secondary machine gun. Returns `None` outside a vehicle or for an
    /// unknown mount so callers fall back to the legacy infantry path.
    fn authorize_vehicle_shot(&mut self, pid: u16, slot: u8, target: Vec3) -> Option<u16> {
        let vehicle = self
            .vehicles
            .iter()
            .find(|v| v.driver_id == pid && v.hp > 0)?;
        let spec = self.vehicle_combat.vehicle(vehicle.kind)?;
        let weapon = if slot == 1 {
            spec.secondary()
        } else {
            spec.primary()
        }?;
        if vehicle.pos.distance(target) > weapon.range_m() + 6.0 {
            return None;
        }
        let key = (pid, slot);
        let tick = self.tick;
        if let Some(&last) = self.vehicle_fire_ticks.get(&key) {
            let elapsed = tick.wrapping_sub(last) as f32 / TICK_HZ as f32;
            if elapsed + (1.0 / TICK_HZ as f32) < weapon.cooldown_secs() {
                return None;
            }
        }
        self.vehicle_fire_ticks.insert(key, tick);
        Some(weapon.damage())
    }

    fn has_pending_shot(&self, pid: u16) -> bool {
        self.players.get(&pid).is_some_and(|player| {
            player.pending_shot_hits > 0
                && player.last_shot.is_some_and(|shot| {
                    self.tick.wrapping_sub(shot.tick) <= SHOT_HIT_WINDOW_TICKS
                })
        })
    }

    fn authoritative_player_hit_damage(
        &self,
        attacker_id: u16,
        victim_id: u16,
        param_a: u8,
        hit_point: [f32; 3],
    ) -> Option<u16> {
        if attacker_id == victim_id {
            return None;
        }
        let attacker = self.players.get(&attacker_id)?;
        if attacker.pending_shot_hits == 0 {
            return None;
        }
        let shot = attacker.last_shot?;
        if self.tick.wrapping_sub(shot.tick) > SHOT_HIT_WINDOW_TICKS {
            return None;
        }
        let stats = self.gun_stats.get(shot.gun_id)?;
        let victim = self.players.get(&victim_id)?;
        if victim.hp == 0 {
            return None;
        }
        let point = Vec3::from_array(hit_point);
        if !point.is_finite() {
            return None;
        }
        if shot.origin.distance(point) > stats.range_m.max(1.0) * 1.15 + 4.0 {
            return None;
        }
        if param_a & HIT_FLAG_SPLASH != 0 {
            let distance = victim.pos.distance(point);
            if distance > EXPLOSIVE_PLAYER_RADIUS_M {
                return None;
            }
            Some(stats.player_splash_damage(distance))
        } else {
            if victim.pos.distance(point) > PLAYER_HIT_RADIUS_M {
                return None;
            }
            Some(stats.damage_at_zone(&self.combat_consts, HitZone::from_wire(param_a)))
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
        p.wish_xz = Vec2::from_array(move_xz).clamp(-Vec2::ONE, Vec2::ONE);
        p.yaw = yaw;
        p.sprint = (buttons & BTN_SPRINT) != 0;
        p.ascend_held = (buttons & BTN_JUMP) != 0;
        p.crouch = (buttons & BTN_CROUCH) != 0;
        p.prone = (buttons & BTN_PRONE) != 0;
        p.descend = p.crouch;
        p.aiming = (buttons & BTN_AIM) != 0;
        if (buttons & BTN_RELOAD) != 0
            && !p.reloading
            && let Some(reload_secs) = reload_secs
        {
            p.reloading = true;
            p.reload_timer = reload_secs;
        }
        let item_id = i32::from(held_item_id);
        let swimming = self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH;
        let holding = (!swimming || item_id == crate::weapons::HARPOON_ID)
            && !self.vehicles.iter().any(|vehicle| vehicle.driver_id == id)
            && (held_item_id == crate::survival::HotbarItem::BUILD_TOOL || p.inventory.amount(item_id) > 0);
        p.held_item_id = if holding { held_item_id } else { 0 };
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

    fn resolve_melee(&mut self, addr: &SocketAddr, pid: u16, tool: u8, direction: Vec3) {
        let Some(player) = self.players.get_mut(&pid) else { return; };
        let Some(aim) = Dir3::new(direction).ok() else { return; };
        if player.hp == 0 || self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH
            || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid)
            || player.last_swing_tick.is_some_and(|tick| self.tick.wrapping_sub(tick) < 11) { return; }
        let (reach, damage) = match tool {
            0 => (1.65, 12),
            1 if player.inventory.amount(51011) > 0 => (2.35, self.hand_tools.axe_damage.min(85) as u8),
            2 if player.inventory.amount(51015) > 0 => (1.95, self.hand_tools.knife_damage.min(85) as u8),
            _ => return,
        };
        player.last_swing_tick = Some(self.tick);
        let origin = crate::world_physics::hand_origin(player.pos, player.prone, player.crouch);
        let peers: Vec<_> = self
            .players
            .values()
            .filter(|peer| {
                peer.hp > 0
                    && !self.vehicles.iter().any(|vehicle| {
                        vehicle.driver_id == peer.player_id && !vehicle.kind.exposes_driver_visual()
                    })
            })
            .map(|peer| {
                if self
                    .vehicles
                    .iter()
                    .any(|vehicle| vehicle.driver_id == peer.player_id)
                {
                    crate::world_physics::PlayerHitbox::new_seated(peer.player_id, peer.pos, peer.yaw)
                } else {
                    crate::world_physics::PlayerHitbox::new(
                        peer.player_id,
                        peer.pos,
                        peer.yaw,
                        peer.prone,
                        peer.crouch,
                        matches!(
                            peer.anim_state,
                            PLAYER_ANIM_SWIM_IDLE
                                | PLAYER_ANIM_SWIM_MOVE
                                | PLAYER_ANIM_UNDERWATER_SWIM
                        ),
                    )
                }
            })
            .collect();
        let ray = Ray3d::new(origin, aim);
        let world_hit = crate::world_physics::raycast_world(
            &self.terrain,
            &self.structures,
            &self.nodes,
            &self.enemies,
            &peers,
            ray,
            reach,
            Some(pid),
        );
        let veh_hit = crate::world_physics::raycast_vehicles(ray, reach, &self.vehicles);
        let Some(hit) =
            crate::world_physics::resolve_world_or_vehicle_hit(world_hit, veh_hit, &self.vehicles)
        else {
            return;
        };
        use crate::world_physics::WorldHitTarget;
        let (op, id) = match hit.target {
            WorldHitTarget::ResourceNode(id) => (super::protocol::OP_HARVEST_NODE, id),
            WorldHitTarget::Enemy(id) => (super::protocol::OP_HIT_ENEMY, id),
            WorldHitTarget::Vehicle(id) => (super::protocol::OP_HIT_VEHICLE, id),
            WorldHitTarget::Player(id) if self.battle_rules.pvp_enabled => (super::protocol::OP_HIT_PLAYER, id),
            _ => return,
        };
        self.apply_world_op(addr, op, u32::from(id), tool, damage, hit.point.to_array());
        self.pending_effects.push(NetEffectBroadcast { effect_id: 4, pos: hit.point.to_array(), yaw: 0.0, target_player_id: 0 });
    }

    /// Processes an authoritative building, harvest, combat, or crafting request from a client.
    pub fn apply_world_op(
        &mut self,
        addr: &SocketAddr,
        op: u8,
        target_id: u32,
        param_a: u8,
        param_b: u8,
        pos: [f32; 3],
    ) {
        let Some(&pid) = self.addr_to_id.get(addr) else {
            return;
        };
        let is_vehicle_shot = matches!(
            op,
            super::protocol::OP_HIT_ENEMY | super::protocol::OP_HIT_VEHICLE
        ) && self.vehicles.iter().any(|v| v.driver_id == pid && v.hp > 0);
        let vehicle_damage = if is_vehicle_shot {
            self.authorize_vehicle_shot(pid, param_a, Vec3::from_array(pos))
        } else {
            None
        };
        if is_vehicle_shot && vehicle_damage.is_none() {
            return;
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        match op {
            super::protocol::OP_MELEE_SWING => self.resolve_melee(addr, pid, param_a, Vec3::from_array(pos)),
            super::protocol::OP_HARVEST_NODE => {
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
                        node.respawn_secs = 30.0;
                    }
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
                        ResourceNodeKind::SupplyCrate => {
                            p.grant(&self.craft_catalog, &[(RIFLE_AMMO_ITEM_ID, 12 * gather_mult)]);
                            p.grant(&self.craft_catalog, &[(BANDAGE_ITEM_ID, 1)]);
                            p.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 8 * gather_mult)]);
                        }
                    }
                    if node.hp == 0 && node_kind == ResourceNodeKind::SupplyCrate {
                        self.spawn_loot_drop(LootDropKind::DropSack, node_pos);
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_HIT_PLAYER => {
                if !self.battle_rules.pvp_enabled {
                    return;
                }
                let victim_id = target_id as u16;
                if self
                    .vehicles
                    .iter()
                    .any(|v| v.driver_id == victim_id && !v.kind.exposes_driver_visual())
                {
                    return;
                }
                if !self.has_pending_shot(pid) {
                    let gun_id = self
                        .players
                        .get(&pid)
                        .map_or(0, |player| i32::from(player.held_item_id));
                    if !self.begin_authoritative_shot(pid, gun_id) {
                        return;
                    }
                }
                let Some(dmg) =
                    self.authoritative_player_hit_damage(pid, victim_id, param_a, pos)
                else {
                    return;
                };
                if let Some(attacker) = self.players.get_mut(&pid) {
                    attacker.pending_shot_hits = attacker.pending_shot_hits.saturating_sub(1);
                }
                if let Some(victim) = self.players.get_mut(&victim_id) {
                    victim.hp = victim.hp.saturating_sub(dmg);
                    if victim.hp == 0 {
                        for v in &mut self.vehicles {
                            if v.driver_id == victim_id {
                                v.driver_id = 0;
                            }
                        }
                        victim.hp = victim.max_hp;
                        victim.velocity = Vec3::ZERO;
                        let hub = self.terrain.spawn_xz;
                        let angle = (f32::from(victim_id) * 1.1) % std::f32::consts::TAU;
                        let rx = hub.x + angle.cos() * 28.0;
                        let rz = hub.y + angle.sin() * 28.0;
                        victim.pos = Vec3::new(rx, self.terrain.ground_y(rx, rz), rz);
                        if let Some(attacker) = self.players.get_mut(&pid) {
                            attacker.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 25)]);
                            attacker.grant(&self.craft_catalog, &[(STONE_ITEM_ID, 15)]);
                            attacker.grant(&self.craft_catalog, &[(RIFLE_AMMO_ITEM_ID, 10)]);
                        }
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_HIT_VEHICLE => {
                let veh_id = target_id as u16;
                let dmg = vehicle_damage.unwrap_or_else(|| u16::from(param_b.clamp(4, 180)));
                let mut blast_victim: Option<(u16, Vec3)> = None;
                if let Some(v) = self
                    .vehicles
                    .iter_mut()
                    .find(|v| v.id == veh_id && v.hp > 0)
                {
                    v.hp = v.hp.saturating_sub(dmg);
                    if v.hp == 0 {
                        let prev_driver = std::mem::replace(&mut v.driver_id, 0);
                        v.velocity = Vec3::ZERO;
                        let v_pos = v.pos;
                        self.pending_effects.push(NetEffectBroadcast {
                            effect_id: 39,
                            pos: [v_pos.x, v_pos.y + 0.8, v_pos.z],
                            yaw: 0.0,
                            target_player_id: pid,
                        });
                        self.pending_sounds.push(NetSoundBroadcast {
                            sound_id: 274,
                            pos: [v_pos.x, v_pos.y, v_pos.z],
                            target_player_id: pid,
                            stop: false,
                        });
                        if prev_driver != 0 {
                            blast_victim = Some((prev_driver, v_pos));
                        }
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
                if let Some((driver_id, v_pos)) = blast_victim
                    && let Some(driver) = self.players.get_mut(&driver_id)
                {
                    driver.hp = driver.hp.saturating_sub(65);
                    if driver.hp == 0 {
                        driver.hp = driver.max_hp;
                        let hub = self.terrain.spawn_xz;
                        let angle = (f32::from(driver_id) * 1.1) % std::f32::consts::TAU;
                        let rx = hub.x + angle.cos() * 28.0;
                        let rz = hub.y + angle.sin() * 28.0;
                        driver.pos = Vec3::new(rx, self.terrain.ground_y(rx, rz), rz);
                    } else {
                        driver.pos = v_pos + Vec3::new(2.4, 0.6, 0.0);
                    }
                }
            }
            super::protocol::OP_RESET_VEHICLE => {
                let p_pos = p.pos;
                let req_id = target_id as u16;
                if let Some(v) = self.vehicles.iter_mut().find(|v| {
                    (v.id == req_id || (req_id == 0 && v.driver_id == 0))
                        && v.pos.distance_squared(p_pos) <= 12.0 * 12.0
                }) {
                    v.attitude = default();
                    v.velocity = Vec3::ZERO;
                    if v.kind.is_watercraft() {
                        v.pos.y = self.terrain.water_surface_y(v.pos.xz()) - 0.12;
                    } else {
                        v.pos.y = crate::world_physics::sample_surface_height(
                            &self.terrain,
                            &self.structures,
                            v.pos.x,
                            v.pos.z,
                            v.pos.y + 3.0,
                        );
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_PLACE_BUILD => {
                if p.hp == 0 || p.prone || !p.grounded || self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid) { return; }
                let kind = BuildPieceKind::from_u8(param_a);
                let cost = kind.wood_cost();
                if p.wood() < cost {
                    return;
                }
                let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
                let p_pos = Vec3::new(
                    pos[0].clamp(min_b.x, max_b.x),
                    pos[1],
                    pos[2].clamp(min_b.y, max_b.y),
                );
                // Prevent duplicate overlapping placements at the exact same grid socket.
                let duplicate = self
                    .structures
                    .iter()
                    .any(|s| s.kind == kind && s.pos.distance_squared(p_pos) < 0.25);
                if duplicate {
                    return;
                }
                if !p.spend(&[(WOOD_ITEM_ID, cost as i32)]) {
                    return;
                }
                let max_hp = kind.max_hp_for_tier(1);
                let id = self.next_build_id;
                self.next_build_id = self.next_build_id.wrapping_add(1);
                let is_open = kind == BuildPieceKind::Generator;
                self.structures.push(ReplicatedStructure {
                    id,
                    owner_id: pid,
                    kind,
                    tier: 1,
                    pos: p_pos,
                    rot_steps: param_b & 3,
                    hp: max_hp,
                    max_hp,
                    is_open,
                });
                if kind == BuildPieceKind::Generator {
                    self.generator_fuels.insert(id, 600.0);
                    self.generator_active.insert(id, true);
                }
                self.pending_effects.push(NetEffectBroadcast {
                    effect_id: 35,
                    pos: [p_pos.x, p_pos.y, p_pos.z],
                    yaw: 0.0,
                    target_player_id: pid,
                });
                self.pending_sounds.push(NetSoundBroadcast {
                    sound_id: 486,
                    pos: [p_pos.x, p_pos.y, p_pos.z],
                    target_player_id: pid,
                    stop: false,
                });
                self.grant_battle_exp(pid, 120);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            super::protocol::OP_UPGRADE_BUILD => {
                let Some(st) = self.structures.iter_mut().find(|s| s.id == target_id) else {
                    return;
                };
                if st.tier >= 4 {
                    return;
                }
                let stone_cost = u32::from(st.tier) * 20;
                let iron_cost = if st.tier >= 2 {
                    u32::from(st.tier - 1) * 15
                } else {
                    0
                };
                if p.stone() < stone_cost || p.iron() < iron_cost {
                    return;
                }
                if !p.spend(&[
                    (STONE_ITEM_ID, stone_cost as i32),
                    (IRON_ITEM_ID, iron_cost as i32),
                ]) {
                    return;
                }
                st.tier += 1;
                st.max_hp = st.kind.max_hp_for_tier(st.tier);
                st.hp = st.max_hp;
                let st_pos = st.pos;
                let up_sound_id = match st.tier {
                    2 => 487,
                    3 => 488,
                    _ => 489,
                };
                self.pending_effects.push(NetEffectBroadcast {
                    effect_id: 35,
                    pos: [st_pos.x, st_pos.y, st_pos.z],
                    yaw: 0.0,
                    target_player_id: pid,
                });
                self.pending_sounds.push(NetSoundBroadcast {
                    sound_id: up_sound_id,
                    pos: [st_pos.x, st_pos.y, st_pos.z],
                    target_player_id: pid,
                    stop: false,
                });
                self.grant_battle_exp(pid, 250);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            super::protocol::OP_TOGGLE_DOOR => {
                if let Some(st) = self
                    .structures
                    .iter_mut()
                    .find(|s| {
                        s.id == target_id
                            && matches!(s.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
                    })
                {
                    st.is_open = !st.is_open;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            // Native production uses the signed 32-bit CraftRequest message.
            super::protocol::OP_CRAFT_RECIPE => (),
            super::protocol::OP_CONSUME_BANDAGE => {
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
            super::protocol::OP_SPEND_AMMO => {
                if !self.begin_authoritative_shot(pid, target_id as i32) {
                    return;
                }
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            super::protocol::OP_HIT_ENEMY => {
                let enemy_id = target_id as u16;
                let dmg = vehicle_damage.unwrap_or_else(|| u16::from(param_b.clamp(5, 85)));
                if let Some((killed_kind, drop_pos)) = self.damage_enemy(enemy_id, dmg) {
                    if let Some(attacker) = self.players.get_mut(&pid) {
                        let mult = if killed_kind.is_world_boss() { 4 } else { 1 };
                        attacker.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 15 * mult)]);
                        attacker.grant(&self.craft_catalog, &[(IRON_ITEM_ID, 8 * mult)]);
                    }
                    let exp_gain = if killed_kind.is_world_boss() { 500 } else { 150 };
                    self.grant_battle_exp(pid, exp_gain);
                    self.pending_effects.push(NetEffectBroadcast {
                        effect_id: if killed_kind.is_world_boss() { 39 } else { 4 },
                        pos: [drop_pos.x, drop_pos.y + 0.5, drop_pos.z],
                        yaw: 0.0,
                        target_player_id: pid,
                    });
                    if killed_kind.is_world_boss() {
                        self.pending_sounds.push(NetSoundBroadcast {
                            sound_id: 274,
                            pos: [drop_pos.x, drop_pos.y, drop_pos.z],
                            target_player_id: pid,
                            stop: false,
                        });
                    }
                    let drop_kind = if killed_kind.is_world_boss() {
                        LootDropKind::SeniorCrate
                    } else {
                        LootDropKind::DropSack
                    };
                    self.spawn_loot_drop(drop_kind, drop_pos);
                }
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            super::protocol::OP_LOOT_DROP => {
                let drop_id = target_id as u16;
                let p_pos = p.pos;
                if let Some(idx) = self.loot_drops.iter().position(|d| d.id == drop_id)
                    && self.loot_drops[idx].pos.distance(p_pos) <= 5.5
                    && let Some(picker) = self.players.get_mut(&pid)
                    // A discarded stack stays on the ground unless the picker receives it.
                    && self.loot_drops[idx].item.is_none_or(|(item_id, num)| {
                        picker
                            .inventory
                            .add_atomic(&self.craft_catalog, &[ItemAmount { item_id, num }])
                            .is_ok()
                    })
                {
                    let drop = self.loot_drops.remove(idx);
                    picker.grant(
                        &self.craft_catalog,
                        &[(RIFLE_AMMO_ITEM_ID, (drop.ammo_bonus) as i32)],
                    );
                    picker.grant(
                        &self.craft_catalog,
                        &[(WOOD_ITEM_ID, (u32::from(drop.wood_bonus)) as i32)],
                    );
                    picker.grant(
                        &self.craft_catalog,
                        &[(STONE_ITEM_ID, (u32::from(drop.stone_bonus)) as i32)],
                    );
                    picker.grant(
                        &self.craft_catalog,
                        &[(IRON_ITEM_ID, (u32::from(drop.iron_bonus)) as i32)],
                    );
                    picker.grant(
                        &self.craft_catalog,
                        &[(BANDAGE_ITEM_ID, i32::from(drop.bandage_bonus))],
                    );
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_ENTER_EXIT_VEHICLE => {
                let p_pos = p.pos;
                if let Some(v) = self.vehicles.iter_mut().find(|v| v.driver_id == pid) {
                    v.driver_id = 0;
                    let side = Quat::from_rotation_y(v.yaw) * Vec3::X;
                    let raw_exit = v.pos + side * 2.8;
                    let floor = crate::world_physics::sample_surface_height(
                        &self.terrain, &self.structures, raw_exit.x, raw_exit.z, raw_exit.y + 0.4,
                    ).max(self.terrain.sea_level_y - 2.6);
                    if let Some(driver) = self.players.get_mut(&pid) {
                        driver.pos = raw_exit.with_y(raw_exit.y.max(floor));
                        driver.velocity = v.velocity;
                        driver.grounded = driver.pos.y <= floor + 0.015 && driver.velocity.y <= 0.0;
                        driver.jump_pressed = false;
                        driver.wish_xz = Vec2::ZERO;
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                } else {
                    let target_vid = target_id as u16;
                    let pick_idx = self
                        .vehicles
                        .iter()
                        .position(|v| {
                            v.id == target_vid
                                && v.driver_id == 0
                                && v.hp > 0
                                && v.pos.distance_squared(p_pos) <= 9.0 * 9.0
                        })
                        .or_else(|| {
                            self.vehicles
                                .iter()
                                .enumerate()
                                .filter(|(_, v)| {
                                    v.driver_id == 0
                                        && v.hp > 0
                                        && v.pos.distance_squared(p_pos) <= 9.0 * 9.0
                                })
                                .min_by(|(_, a), (_, b)| {
                                    a.pos
                                        .distance_squared(p_pos)
                                        .total_cmp(&b.pos.distance_squared(p_pos))
                                })
                                .map(|(i, _)| i)
                        });
                    if let Some(vi) = pick_idx {
                        self.vehicles[vi].driver_id = pid;
                        let (seat_pos, _) = self.vehicles[vi].driver_seat_world_pose();
                        let seat_yaw = self.vehicles[vi].yaw;
                        if let Some(driver) = self.players.get_mut(&pid) {
                            driver.pos = seat_pos;
                            driver.yaw = seat_yaw;
                            driver.velocity = Vec3::ZERO;
                            driver.wish_xz = Vec2::ZERO;
                            driver.jump_pressed = false;
                            driver.grounded = true;
                        }
                        self.world_rev = self.world_rev.wrapping_add(1);
                    }
                }
            }
            super::protocol::OP_REFUEL_OR_TOGGLE_POWER => {
                let p_pos = p.pos;
                let gen_id = self
                    .structures
                    .iter()
                    .find(|s| s.id == target_id && s.kind == BuildPieceKind::Generator && s.hp > 0)
                    .or_else(|| {
                        self.structures
                            .iter()
                            .filter(|s| {
                                s.kind == BuildPieceKind::Generator
                                    && s.hp > 0
                                    && s.pos.distance_squared(p_pos) <= 9.0 * 9.0
                            })
                            .min_by(|a, b| {
                                a.pos
                                    .distance_squared(p_pos)
                                    .total_cmp(&b.pos.distance_squared(p_pos))
                            })
                    })
                    .map(|s| s.id);
                if let Some(gid) = gen_id {
                    let cur_fuel = *self.generator_fuels.get(&gid).unwrap_or(&0.0);
                    let cur_active = *self.generator_active.get(&gid).unwrap_or(&true);
                    if cur_fuel < 400.0 && p.wood() >= 15 && p.iron() >= 10 {
                        if !p.spend(&[(WOOD_ITEM_ID, 15), (IRON_ITEM_ID, 10)]) {
                            return;
                        }
                        let f = self.generator_fuels.entry(gid).or_insert(0.0);
                        *f = (*f + 350.0).min(1000.0);
                        self.generator_active.insert(gid, true);
                    } else {
                        self.generator_active.insert(gid, !cur_active);
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_REPAIR_VEHICLE => {
                let p_pos = p.pos;
                if p.wood() >= 15
                    && p.iron() >= 10
                    && let Some(v) = self
                        .vehicles
                        .iter_mut()
                        .filter(|v| {
                            v.driver_id == pid
                                || v.id == target_id as u16
                                || v.pos.distance_squared(p_pos) <= 10.0 * 10.0
                        })
                        .min_by(|a, b| {
                            a.pos
                                .distance_squared(p_pos)
                                .total_cmp(&b.pos.distance_squared(p_pos))
                        })
                {
                    v.hp = v.hp.saturating_add(180).min(v.max_hp);
                    v.fuel = (v.fuel + 150.0).min(v.max_fuel);
                    if let Some(p_mut) = self.players.get_mut(&pid)
                        && !p_mut.spend(&[(WOOD_ITEM_ID, 15), (IRON_ITEM_ID, 10)])
                    {
                        return;
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_DEMOLISH_BUILD => {
                let p_pos = p.pos;
                let allow_raid = self.battle_rules.raid_enabled && self.battle_rules.pvp_enabled;
                if let Some(idx) = self.structures.iter().position(|s| {
                    s.id == target_id
                        && (s.owner_id == pid || allow_raid)
                        && s.pos.distance(p_pos) <= 14.0
                }) {
                    let removed = self.structures.swap_remove(idx);
                    self.generator_fuels.remove(&removed.id);
                    self.generator_active.remove(&removed.id);
                    self.structure_skins.remove(&removed.id);
                    let refund = (removed.kind.wood_cost() / 2).max(1) as i32;
                    if let Some(p_mut) = self.players.get_mut(&pid) {
                        p_mut.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, refund)]);
                    }
                    self.pending_effects.push(NetEffectBroadcast {
                        effect_id: 25,
                        pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                        yaw: 0.0,
                        target_player_id: pid,
                    });
                    self.pending_sounds.push(NetSoundBroadcast {
                        sound_id: 482,
                        pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                        target_player_id: pid,
                        stop: false,
                    });
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_ROTATE_BUILD => {
                let p_pos = p.pos;
                if let Some(st) = self.structures.iter_mut().find(|s| {
                    s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
                }) {
                    st.rot_steps = (st.rot_steps + 1) & 3;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_REPAIR_BUILD => {
                let p_pos = p.pos;
                if p.wood() >= 5
                    && let Some(st) = self.structures.iter_mut().find(|s| {
                        s.id == target_id && s.hp < s.max_hp && s.pos.distance(p_pos) <= 14.0
                    })
                {
                    st.hp = st.hp.saturating_add(120).min(st.max_hp);
                    let st_pos = st.pos;
                    if let Some(p_mut) = self.players.get_mut(&pid)
                        && !p_mut.spend(&[(WOOD_ITEM_ID, 5)])
                    {
                        return;
                    }
                    self.pending_sounds.push(NetSoundBroadcast {
                        sound_id: 486,
                        pos: [st_pos.x, st_pos.y, st_pos.z],
                        target_player_id: pid,
                        stop: false,
                    });
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            super::protocol::OP_RELOAD_WEAPON => {
                let reload_secs = self
                    .gun_stats
                    .get(i32::from(p.held_item_id))
                    .map_or(1.6, |stats| stats.reload_secs);
                p.reloading = true;
                p.reload_timer = reload_secs;
                p.anim_state = PLAYER_ANIM_RELOAD;
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            OP_BUILD_CHILD_PART => {
                let kind = BuildPieceKind::from_u8(param_a);
                let cost = kind.wood_cost();
                if p.wood() >= cost {
                    let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
                    let p_pos = Vec3::new(
                        pos[0].clamp(min_b.x, max_b.x),
                        pos[1],
                        pos[2].clamp(min_b.y, max_b.y),
                    );
                    if !self
                        .structures
                        .iter()
                        .any(|s| s.kind == kind && s.pos.distance_squared(p_pos) < 0.25)
                        && p.spend(&[(WOOD_ITEM_ID, cost as i32)])
                    {
                        let id = self.next_build_id;
                        self.next_build_id = self.next_build_id.wrapping_add(1);
                        let max_hp = kind.max_hp_for_tier(1);
                        self.structures.push(ReplicatedStructure {
                            id,
                            owner_id: pid,
                            kind,
                            tier: 1,
                            pos: p_pos,
                            rot_steps: param_b & 3,
                            hp: max_hp,
                            max_hp,
                            is_open: false,
                        });
                        self.pending_effects.push(NetEffectBroadcast {
                            effect_id: 35,
                            pos: [p_pos.x, p_pos.y, p_pos.z],
                            yaw: 0.0,
                            target_player_id: pid,
                        });
                        self.pending_sounds.push(NetSoundBroadcast {
                            sound_id: 486,
                            pos: [p_pos.x, p_pos.y, p_pos.z],
                            target_player_id: pid,
                            stop: false,
                        });
                        self.grant_battle_exp(pid, 120);
                        self.world_rev = self.world_rev.wrapping_add(1);
                    }
                }
            }
            OP_CHANGE_BUILDING_SKIN => {
                let p_pos = p.pos;
                if let Some(st) = self.structures.iter().find(|s| {
                    s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
                }) {
                    let skin_id = (i32::from(param_a) << 8) | i32::from(param_b);
                    let st_pos = st.pos;
                    self.structure_skins.insert(target_id, skin_id);
                    self.pending_sounds.push(NetSoundBroadcast {
                        sound_id: 486,
                        pos: [st_pos.x, st_pos.y, st_pos.z],
                        target_player_id: pid,
                        stop: false,
                    });
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            OP_PICKUP_BUILDING => {
                let p_pos = p.pos;
                if let Some(idx) = self.structures.iter().position(|s| {
                    s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
                }) {
                    let removed = self.structures.swap_remove(idx);
                    self.generator_fuels.remove(&removed.id);
                    self.generator_active.remove(&removed.id);
                    self.structure_skins.remove(&removed.id);
                    let wood_refund = removed.kind.wood_cost() as i32;
                    if let Some(p_mut) = self.players.get_mut(&pid) {
                        p_mut.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, wood_refund)]);
                    }
                    self.pending_effects.push(NetEffectBroadcast {
                        effect_id: 25,
                        pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                        yaw: 0.0,
                        target_player_id: pid,
                    });
                    self.pending_sounds.push(NetSoundBroadcast {
                        sound_id: 482,
                        pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                        target_player_id: pid,
                        stop: false,
                    });
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            OP_SYNC_EFFECT => {
                if self.pending_effects.len() < MAX_SYNC_EFFECTS {
                    self.pending_effects.push(NetEffectBroadcast {
                        effect_id: target_id as i32,
                        pos,
                        yaw: f32::from(param_a) * (std::f32::consts::TAU / 255.0),
                        target_player_id: pid,
                    });
                }
            }
            OP_SYNC_SOUND => {
                if self.pending_sounds.len() < MAX_SYNC_SOUNDS {
                    self.pending_sounds.push(NetSoundBroadcast {
                        sound_id: target_id as i32,
                        pos,
                        target_player_id: pid,
                        stop: param_b != 0,
                    });
                }
            }
            OP_CHANGE_CAMERA_STATE => {
                p.camera_state = param_a;
            }
            OP_SYNC_PLAYER_SEX => {
                p.sex_male = param_a != 0;
                self.world_rev = self.world_rev.wrapping_add(1);
            }
            OP_LEARN_DRAWING => {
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
            OP_BAG_ACTION => {
                let item_id = target_id as i32;
                let qty = i32::from(param_b.max(1));
                match BagAction::from_wire(param_a) {
                    Some(BagAction::Use) => {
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
                    Some(BagAction::Discard) => {
                        let drop_pos = p.pos + Vec3::new(0.8, 0.0, 0.8);
                        let stacks = self.loot_drops.iter().filter(|d| d.item.is_some()).count();
                        if stacks < MAX_DISCARDED_STACKS
                            && p.inventory.amount(item_id) >= qty
                            && p.spend(&[(item_id, qty)])
                        {
                            self.spawn_discarded_stack(drop_pos, item_id, qty);
                            self.world_rev = self.world_rev.wrapping_add(1);
                        }
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn spawn_loot_drop(&mut self, kind: LootDropKind, pos: Vec3) {
        let (ammo, wood, stone, iron, bandages) = match kind {
            LootDropKind::DropSack => (15, 25, 12, 8, 1),
            LootDropKind::NormalCrate => (30, 40, 20, 14, 2),
            LootDropKind::SeniorCrate => (60, 80, 50, 40, 3),
        };
        self.push_loot_drop(ReplicatedLootDrop {
            id: 0,
            kind,
            pos,
            ammo_bonus: ammo,
            wood_bonus: wood,
            stone_bonus: stone,
            iron_bonus: iron,
            bandage_bonus: bandages,
            item: None,
            ttl_secs: 240.0,
        });
    }

    /// A sack holding exactly the stack a player threw away.
    fn spawn_discarded_stack(&mut self, pos: Vec3, item_id: i32, num: i32) {
        self.push_loot_drop(ReplicatedLootDrop {
            id: 0,
            kind: LootDropKind::DropSack,
            pos,
            ammo_bonus: 0,
            wood_bonus: 0,
            stone_bonus: 0,
            iron_bonus: 0,
            bandage_bonus: 0,
            item: Some((item_id, num)),
            ttl_secs: 240.0,
        });
    }

    fn push_loot_drop(&mut self, mut drop: ReplicatedLootDrop) {
        drop.id = self.next_drop_id.max(100);
        self.next_drop_id = self.next_drop_id.wrapping_add(1).max(100);
        drop.pos.y = self.terrain.ground_y(drop.pos.x, drop.pos.z);
        // Generated loot and discarded stacks have separate room, so neither pushes the other out.
        let generated = |d: &ReplicatedLootDrop| d.item.is_none();
        if generated(&drop)
            && self.loot_drops.iter().filter(|d| generated(d)).count() >= MAX_GENERATED_DROPS
            && let Some(oldest) = self.loot_drops.iter().position(generated)
        {
            self.loot_drops.remove(oldest);
        }
        self.loot_drops.push(drop);
    }

    fn damage_enemy(&mut self, enemy_id: u16, dmg: u16) -> Option<(EnemyKind, Vec3)> {
        let enemy = self
            .enemies
            .iter_mut()
            .find(|e| e.id == enemy_id && e.hp > 0)?;
        enemy.hp = enemy.hp.saturating_sub(u32::from(dmg));
        if enemy.kind.is_world_boss() {
            let max_hp = enemy.max_hp.max(1);
            enemy.smoke = enemy.hp <= (max_hp * 2) / 5;
            enemy.burning = enemy.hp <= max_hp / 10;
        }
        if enemy.hp == 0 {
            enemy.is_moving = false;
            enemy.is_attacking = false;
            enemy.rocket_salvo = false;
            enemy.machine_gun_salvo = false;
            enemy.attack_flash = 0.0;
            enemy.bazooka_flash = 0.0;
            enemy.crashed = enemy.kind.damaged_glb_stem().is_some();
            enemy.respawn_secs = if enemy.kind.is_world_boss() {
                90.0
            } else {
                35.0
            };
            Some((enemy.kind, enemy.pos))
        } else {
            None
        }
    }

    fn step_enemies(&mut self, dt: f32, t: f32) {
        let human_targets: Vec<(u16, Vec3)> = self
            .players
            .values()
            .filter(|p| !p.is_bot && p.hp > 0)
            .map(|p| (p.player_id, p.pos))
            .collect();
        let mut player_damage: Vec<(u16, u16)> = Vec::new();

        let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
        let sea_y = self.terrain.sea_level_y;
        let combat_catalog = self.vehicle_combat.clone();
        for enemy in &mut self.enemies {
            if enemy.hp == 0 {
                if enemy.crashed && enemy.kind.is_airborne() {
                    let floor_y = self
                        .terrain
                        .ground_y(enemy.pos.x, enemy.pos.z)
                        .max(sea_y);
                    enemy.pos.y = (enemy.pos.y - 12.0 * dt).max(floor_y);
                }
                if enemy.respawn_secs > 0.0 {
                    enemy.respawn_secs = (enemy.respawn_secs - dt).max(0.0);
                    if enemy.respawn_secs <= 0.0 {
                        enemy.hp = enemy.max_hp;
                        enemy.pos = enemy.home_pos;
                        enemy.smoke = false;
                        enemy.burning = false;
                        enemy.crashed = false;
                        enemy.rocket_salvo = false;
                        enemy.machine_gun_salvo = false;
                        enemy.attack_cooldown = 0.0;
                        enemy.bazooka_cooldown = 0.0;
                        enemy.attack_flash = 0.0;
                        enemy.bazooka_flash = 0.0;
                        self.world_rev = self.world_rev.wrapping_add(1);
                    }
                }
                continue;
            }
            enemy.attack_cooldown = (enemy.attack_cooldown - dt).max(0.0);
            enemy.bazooka_cooldown = (enemy.bazooka_cooldown - dt).max(0.0);
            enemy.attack_flash = (enemy.attack_flash - dt).max(0.0);
            enemy.bazooka_flash = (enemy.bazooka_flash - dt).max(0.0);
            enemy.machine_gun_salvo =
                enemy.attack_flash > 0.0 && enemy.kind.is_world_boss();
            enemy.rocket_salvo = enemy.bazooka_flash > 0.0;
            enemy.is_attacking = enemy.machine_gun_salvo || enemy.rocket_salvo;

            let max_hp = enemy.max_hp.max(1);
            if enemy.kind.is_world_boss() {
                enemy.smoke = enemy.hp <= (max_hp * 2) / 5;
                enemy.burning = enemy.hp <= max_hp / 10;
            }

            // Unity `SystemTankController::Update` step-on-tank hazard check (width=4m, length=7m).
            if enemy.kind == EnemyKind::BossTank {
                for &(pid, ppos) in &human_targets {
                    let dx = (ppos.x - enemy.pos.x).abs();
                    let dz = (ppos.z - enemy.pos.z).abs();
                    let dy = ppos.y - enemy.pos.y;
                    if dx < 2.2 && dz < 3.6 && (-0.5..=3.2).contains(&dy) && self.tick.is_multiple_of(12) {
                        player_damage.push((pid, 8));
                    }
                }
            }

            let spec = self.monster_specs.spec(enemy.kind);
            let boss_spec = combat_catalog.boss(enemy.kind);
            let aggro_r = spec.defence_range;
            let nearest = human_targets
                .iter()
                .filter_map(|&(pid, ppos)| {
                    let d = ppos.distance(enemy.pos);
                    (d <= aggro_r).then_some((pid, ppos, d))
                })
                .min_by(|a, b| a.2.total_cmp(&b.2));

            let home_dist = enemy.pos.distance(enemy.home_pos);
            let ai_state = spec.evaluate_state(
                enemy.hp,
                enemy.max_hp,
                nearest.map(|n| n.2),
                home_dist,
                true,
            );
            use crate::monster_controller::MonsterAiState;

            if matches!(ai_state, MonsterAiState::Chase | MonsterAiState::Attack)
                && let Some((pid, ppos, dist)) = nearest
            {
                let to_p = Vec2::new(ppos.x - enemy.pos.x, ppos.z - enemy.pos.z);
                if to_p.length_squared() > 1e-4 {
                    enemy.yaw = to_p.x.atan2(to_p.y);
                }
                let atk_r = boss_spec.map_or(spec.attack_range, |boss| {
                    boss.attack_range().max(spec.attack_range)
                });
                if enemy.kind == EnemyKind::BossHelicopter {
                    let stand_r = 26.0;
                    let orbit_ang = t * 0.55;
                    let target_x = ppos.x + orbit_ang.cos() * stand_r;
                    let target_z = ppos.z + orbit_ang.sin() * stand_r;
                    let to_t = Vec2::new(target_x - enemy.pos.x, target_z - enemy.pos.z);
                    let dir = to_t.normalize_or_zero();
                    let spd = spec.run_speed;
                    enemy.pos.x = (enemy.pos.x + dir.x * spd * dt)
                        .clamp(min_b.x, max_b.x);
                    enemy.pos.z = (enemy.pos.z + dir.y * spd * dt)
                        .clamp(min_b.y, max_b.y);
                    enemy.pos.y = self
                        .terrain
                        .ground_y(enemy.pos.x, enemy.pos.z)
                        .max(sea_y)
                        + 24.0;
                    enemy.is_moving = true;
                } else if dist > atk_r * 0.82 && spec.can_move {
                    let dir = to_p.normalize_or_zero();
                    let spd = spec.run_speed;
                    enemy.pos.x = (enemy.pos.x + dir.x * spd * dt)
                        .clamp(min_b.x, max_b.x);
                    enemy.pos.z = (enemy.pos.z + dir.y * spd * dt)
                        .clamp(min_b.y, max_b.y);
                    enemy.pos.y = self.terrain.ground_y(enemy.pos.x, enemy.pos.z);
                    enemy.is_moving = true;
                } else {
                    enemy.is_moving = false;
                }
                if dist <= atk_r {
                    if let Some(boss) = boss_spec {
                        // `SystemTankController`/`SystemHelicopterMgr` keep the MG
                        // and bazooka mounts on separate native cooldowns. Firing
                        // them from one timer made the MG stop for the whole rocket
                        // reload (and vice versa); drive both independently.
                        if enemy.attack_cooldown <= 0.0 && boss.machine_gun.is_some() {
                            enemy.attack_cooldown = boss.machine_gun_cooldown().max(0.03);
                            enemy.attack_flash = 0.30;
                            enemy.machine_gun_salvo = true;
                            enemy.is_attacking = true;
                            player_damage.push((pid, boss.machine_gun_damage().max(1)));
                        }
                        if enemy.bazooka_cooldown <= 0.0 && boss.bazooka.is_some() {
                            enemy.bazooka_cooldown = boss.bazooka_cooldown().max(0.05);
                            enemy.bazooka_flash = 0.30;
                            enemy.rocket_salvo = true;
                            enemy.is_attacking = true;
                            player_damage.push((pid, boss.bazooka_damage().max(1)));
                        }
                    } else if enemy.attack_cooldown <= 0.0 {
                        enemy.is_attacking = true;
                        enemy.attack_flash = 0.30;
                        enemy.attack_cooldown = spec.attack_cooldown_secs;
                        player_damage.push((pid, enemy.kind.attack_damage()));
                    }
                }
            } else if matches!(ai_state, MonsterAiState::Escape | MonsterAiState::ReturnHome)
                && spec.can_move
            {
                let target_pt = if ai_state == MonsterAiState::Escape
                    && let Some((_, ppos, _)) = nearest
                {
                    let away = (enemy.pos - ppos).normalize_or_zero();
                    enemy.pos + away * 12.0
                } else {
                    enemy.home_pos
                };
                let to_h = Vec2::new(target_pt.x - enemy.pos.x, target_pt.z - enemy.pos.z);
                let dist_h = to_h.length();
                if dist_h > 0.4 {
                    let dir = to_h / dist_h;
                    let spd = if ai_state == MonsterAiState::Escape {
                        spec.run_speed
                    } else {
                        spec.walk_speed.max(spec.run_speed * 0.65)
                    };
                    enemy.pos.x = (enemy.pos.x + dir.x * spd * dt)
                        .clamp(min_b.x, max_b.x);
                    enemy.pos.z = (enemy.pos.z + dir.y * spd * dt)
                        .clamp(min_b.y, max_b.y);
                    enemy.pos.y = if enemy.kind.is_airborne() {
                        self.terrain
                            .ground_y(enemy.pos.x, enemy.pos.z)
                            .max(sea_y)
                            + 24.0
                    } else {
                        self.terrain.ground_y(enemy.pos.x, enemy.pos.z)
                    };
                    enemy.yaw = dir.x.atan2(dir.y);
                    enemy.is_moving = true;
                }
            } else {
                let (orbit_r, rate, spd_mult) = match enemy.kind {
                    EnemyKind::BossHelicopter => (76.0, 0.24, 0.95),
                    EnemyKind::BossTank => (18.0, 0.22, 0.65),
                    _ => (spec.free_move_range.min(6.0), 0.45, 0.42),
                };
                let phase = t * rate + f32::from(enemy.id) * 1.3;
                let target_x = enemy.home_pos.x + phase.cos() * orbit_r;
                let target_z = enemy.home_pos.z + phase.sin() * orbit_r;
                let to_t = Vec2::new(target_x - enemy.pos.x, target_z - enemy.pos.z);
                let dist_t = to_t.length();
                if dist_t > 0.25 && spec.can_move {
                    let dir = to_t / dist_t;
                    let spd = spec.walk_speed.max(enemy.kind.move_speed() * spd_mult);
                    enemy.pos.x = (enemy.pos.x + dir.x * spd * dt)
                        .clamp(min_b.x, max_b.x);
                    enemy.pos.z = (enemy.pos.z + dir.y * spd * dt)
                        .clamp(min_b.y, max_b.y);
                    enemy.pos.y = if enemy.kind.is_airborne() {
                        self.terrain
                            .ground_y(enemy.pos.x, enemy.pos.z)
                            .max(sea_y)
                            + 24.0
                    } else {
                        self.terrain.ground_y(enemy.pos.x, enemy.pos.z)
                    };
                    enemy.yaw = dir.x.atan2(dir.y);
                    enemy.is_moving = true;
                } else {
                    enemy.is_moving = false;
                }
            }
        }

        let hub = self.terrain.spawn_xz;
        for (pid, dmg) in player_damage {
            if let Some(p) = self.players.get_mut(&pid) {
                p.hp = p.hp.saturating_sub(dmg);
                if p.hp == 0 {
                    for v in &mut self.vehicles {
                        if v.driver_id == pid {
                            v.driver_id = 0;
                        }
                    }
                    p.hp = 100;
                    let ang = f32::from(pid) * 1.1;
                    let rx = hub.x + ang.cos() * 14.0;
                    let rz = hub.y + ang.sin() * 14.0;
                    p.pos = Vec3::new(rx, self.terrain.ground_y(rx, rz), rz);
                }
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }
    }

    fn step_power_grid(&mut self, dt: f32) {
        let mut active_gen_positions: Vec<Vec3> = Vec::new();
        let mut fuel_sum = 0.0_f32;
        let mut active_gens = 0usize;

        for st in &mut self.structures {
            if st.kind != BuildPieceKind::Generator {
                continue;
            }
            if st.hp == 0 {
                st.is_open = false;
                continue;
            }
            let fuel = self.generator_fuels.entry(st.id).or_insert(500.0);
            let want_on = *self.generator_active.entry(st.id).or_insert(true);
            let running = want_on && *fuel > 0.1;
            if running {
                *fuel = (*fuel - 0.65 * dt).max(0.0);
                fuel_sum += (*fuel / 1000.0).clamp(0.0, 1.0);
                active_gens += 1;
                active_gen_positions.push(st.pos);
            }
            if st.is_open != running {
                st.is_open = running;
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }

        // Batteries charge and relay grid power within 28m of any active Generator.
        for st in &mut self.structures {
            if st.kind == BuildPieceKind::Battery {
                let powered = st.hp > 0
                    && active_gen_positions
                        .iter()
                        .any(|gp| gp.distance_squared(st.pos) <= 28.0 * 28.0);
                if st.is_open != powered {
                    st.is_open = powered;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }

        let new_pct = if active_gens > 0 {
            ((fuel_sum / active_gens as f32) * 100.0)
                .round()
                .clamp(1.0, 100.0) as u8
        } else {
            0
        };
        if new_pct != self.base_power_pct {
            self.base_power_pct = new_pct;
        }
    }

    fn is_pos_powered(&self, pos: Vec3) -> bool {
        self.structures.iter().any(|s| {
            matches!(s.kind, BuildPieceKind::Generator | BuildPieceKind::Battery)
                && s.hp > 0
                && s.is_open
                && s.pos.distance_squared(pos) <= 28.0 * 28.0
        })
    }

    fn step_turrets(&mut self, dt: f32) {
        let mut drops_to_spawn: Vec<(LootDropKind, Vec3, u16, u16)> = Vec::new();
        for idx in 0..self.structures.len() {
            let kind = self.structures[idx].kind;
            if !matches!(
                kind,
                BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
            ) {
                continue;
            }
            let sid = self.structures[idx].id;
            let owner_id = self.structures[idx].owner_id;
            let t_pos = self.structures[idx].pos;
            let prev_open = self.structures[idx].is_open;
            if kind == BuildPieceKind::ElectricTurret && !self.is_pos_powered(t_pos) {
                if prev_open {
                    self.structures[idx].is_open = false;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
                continue;
            }
            let (range, fire_cd, dmg) = if kind == BuildPieceKind::ElectricTurret {
                (26.0_f32, 0.45_f32, 34_u16)
            } else {
                (24.0_f32, 0.55_f32, 22_u16)
            };

            let cd = self.turret_cooldowns.entry(sid).or_insert(0.0);
            *cd = (*cd - dt).max(0.0);

            // Find closest living monster/boss within range.
            let target_idx = self
                .enemies
                .iter()
                .enumerate()
                .filter(|(_, e)| e.hp > 0)
                .map(|(i, e)| (i, e.pos.distance_squared(t_pos)))
                .filter(|&(_, d2)| d2 <= range * range)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);

            if let Some(ei) = target_idx {
                let e_pos = self.enemies[ei].pos;
                let dx = e_pos.x - t_pos.x;
                let dz = e_pos.z - t_pos.z;
                if *cd <= 0.0 {
                    *cd = fire_cd;
                    let _ = (dx, dz);
                    let e_id = self.enemies[ei].id;
                    if let Some((killed_kind, drop_pos)) = self.damage_enemy(e_id, dmg) {
                        let dk = if killed_kind.is_world_boss() {
                            LootDropKind::SeniorCrate
                        } else {
                            LootDropKind::DropSack
                        };
                        drops_to_spawn.push((dk, drop_pos, owner_id, 10));
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            let now_open = *self.turret_cooldowns.get(&sid).unwrap_or(&0.0) > 0.25;
            self.structures[idx].is_open = now_open;
            if now_open != prev_open {
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }
        for (dk, dpos, owner_id, bonus) in drops_to_spawn {
            self.spawn_loot_drop(dk, dpos);
            if let Some(owner) = self.players.get_mut(&owner_id) {
                owner.grant(
                    &self.craft_catalog,
                    &[(WOOD_ITEM_ID, (u32::from(bonus)) as i32)],
                );
            }
        }
    }

    fn step_vehicles(&mut self, dt: f32) {
        let mut killed_drops: Vec<(LootDropKind, Vec3, u16)> = Vec::new();
        for vi in 0..self.vehicles.len() {
            let driver_id = self.vehicles[vi].driver_id;
            let (throttle, steer, ascend, descend, boost) = if driver_id != 0 {
                if let Some(p) = self.players.get(&driver_id) {
                    (p.wish_xz.y, p.wish_xz.x, p.ascend_held, p.descend, p.sprint)
                } else {
                    self.vehicles[vi].driver_id = 0;
                    (0.0, 0.0, false, false, false)
                }
            } else {
                (0.0, 0.0, false, false, false)
            };

            let mut v = self.vehicles[vi].clone();
            crate::world_physics::step_vehicle_kinematics(
                &self.terrain,
                &self.structures,
                &mut v,
                crate::world_physics::VehicleDriveInput {
                    throttle,
                    steer,
                    ascend,
                    descend,
                    boost,
                },
                dt,
            );
            let v_pos = v.pos;
            let v_speed = v.forward_speed().abs();
            let (seat_pos, _) = v.driver_seat_world_pose();
            let seat_yaw = v.yaw;
            let v_driver = v.driver_id;
            self.vehicles[vi] = v;

            if v_driver != 0
                && let Some(p) = self.players.get_mut(&v_driver)
            {
                p.pos = seat_pos;
                p.yaw = seat_yaw;
                p.velocity = Vec3::ZERO;
                p.grounded = true;
                p.anim_state = 0;
            }

            // Roadkill damage when ramming enemies at speed (> 8.5 m/s).
            if v_driver != 0 && v_speed > 8.5 && self.vehicles[vi].weapon_cooldown <= 0.0 {
                let hit_id = self
                    .enemies
                    .iter()
                    .find(|e| e.hp > 0 && e.pos.distance_squared(v_pos) <= 2.8 * 2.8)
                    .map(|e| e.id);
                if let Some(eid) = hit_id {
                    self.vehicles[vi].weapon_cooldown = 0.45;
                    self.vehicles[vi].velocity.x *= 0.65;
                    self.vehicles[vi].velocity.z *= 0.65;
                    if let Some((killed_kind, drop_pos)) = self.damage_enemy(eid, 42) {
                        let dk = if killed_kind.is_world_boss() {
                            LootDropKind::SeniorCrate
                        } else {
                            LootDropKind::DropSack
                        };
                        killed_drops.push((dk, drop_pos, v_driver));
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }
        // Vehicle-vs-vehicle horizontal circle pushout & momentum exchange.
        for i in 0..self.vehicles.len() {
            for j in (i + 1)..self.vehicles.len() {
                if self.vehicles[i].hp == 0 || self.vehicles[j].hp == 0 {
                    continue;
                }
                let dy = (self.vehicles[i].pos.y - self.vehicles[j].pos.y).abs();
                if dy > 2.6 {
                    continue;
                }
                let ri = self.vehicles[i].kind.half_extents().x.max(1.1);
                let rj = self.vehicles[j].kind.half_extents().x.max(1.1);
                let r_sum = ri + rj;
                let diff = self.vehicles[i].pos.xz() - self.vehicles[j].pos.xz();
                let d2 = diff.length_squared();
                if d2 > 1e-5 && d2 < r_sum * r_sum {
                    let d = d2.sqrt();
                    let n = diff / d;
                    let pen = (r_sum - d) * 0.5;
                    self.vehicles[i].pos.x += n.x * pen;
                    self.vehicles[i].pos.z += n.y * pen;
                    self.vehicles[j].pos.x -= n.x * pen;
                    self.vehicles[j].pos.z -= n.y * pen;
                    let rel_v =
                        (self.vehicles[i].velocity.xz() - self.vehicles[j].velocity.xz()).dot(n);
                    if rel_v < 0.0 {
                        let impulse = n * (rel_v * 0.72);
                        self.vehicles[i].velocity.x -= impulse.x;
                        self.vehicles[i].velocity.z -= impulse.y;
                        self.vehicles[j].velocity.x += impulse.x;
                        self.vehicles[j].velocity.z += impulse.y;
                    }
                }
            }
        }

        for (dk, dpos, driver_id) in killed_drops {
            self.spawn_loot_drop(dk, dpos);
            if let Some(p) = self.players.get_mut(&driver_id) {
                p.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 15)]);
            }
        }
    }

    /// Exports placed structures and owner inventory into a [`crate::config::BaseSaveData`] snapshot.
    pub fn export_saved_base(&self, owner_id: u16) -> crate::config::BaseSaveData {
        let p = self.players.get(&owner_id);
        let gen_fuel = self
            .generator_fuels
            .values()
            .next()
            .copied()
            .unwrap_or(400.0)
            .clamp(0.0, 1000.0) as u16;
        let structures = self
            .structures
            .iter()
            .filter(|s| s.hp > 0 && s.owner_id == owner_id)
            .map(|s| crate::config::SavedStructureEntry {
                kind: s.kind as u8,
                tier: s.tier,
                x: s.pos.x,
                y: s.pos.y,
                z: s.pos.z,
                yaw_steps: s.rot_steps,
                hp: s.hp,
                max_hp: s.max_hp,
                is_open: s.is_open,
                fuel: self
                    .generator_fuels
                    .get(&s.id)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1000.0) as u16,
            })
            .collect();
        crate::config::BaseSaveData {
            version: 2,
            wood: p.map_or(180, |x| x.wood()),
            stone: p.map_or(90, |x| x.stone()),
            iron: p.map_or(45, |x| x.iron()),
            fiber: p.map_or(40, |x| x.fiber()),
            ammo: p.map_or(60, |x| u32::from(x.ammo())),
            bandages: p.map_or(2, |x| x.bandages().min(255) as u8),
            generator_fuel: gen_fuel,
            structures,
            owner_key: p.map(|player| crate::config::LocalRoleKey {
                account_name: player.account_name.clone(),
                server_id: self.storage_server_id,
            }),
            inventory: p.map(|player| player.inventory.clone()),
            craft_queue: p.map_or_else(CraftQueue::default, |player| player.craft_queue.clone()),
        }
    }

    pub fn saved_base_path(&self, owner_id: u16) -> std::path::PathBuf {
        crate::config::BaseSaveData::resolve_role_save_path(
            self.players
                .get(&owner_id)
                .map_or("", |player| player.account_name.as_str()),
            self.storage_server_id,
        )
    }

    /// Restores persisted base structures and generator fuels into authoritative `ServerWorld`.
    pub fn import_saved_base(&mut self, save: &crate::config::BaseSaveData) -> Result<(), String> {
        if !(1..=2).contains(&save.version) {
            return Err("Unsupported base save version".to_owned());
        }
        if let Some(inventory) = &save.inventory {
            let owner = save
                .owner_key
                .as_ref()
                .ok_or("Inventory snapshot has no owner")?;
            if owner.server_id != self.storage_server_id {
                return Err("Inventory belongs to another server".to_owned());
            }
            let inventory = ItemInventory::from_counts(
                &self.craft_catalog,
                inventory.counts().iter().map(|(&id, &num)| (id, num)),
            )
            .map_err(|error| error.to_string())?;
            save.craft_queue
                .validate(&self.craft_catalog)
                .map_err(|error| error.to_string())?;
            if save.craft_queue.entries.len() > 5 {
                return Err("Saved production queue exceeds BattleServer capacity".to_owned());
            }
            if let Some(player) = self
                .players
                .values_mut()
                .find(|player| player.account_name == owner.account_name && !player.is_bot)
            {
                player.inventory = inventory;
                player.craft_queue = save.craft_queue.clone();
            } else {
                self.saved_production.insert(
                    owner.account_name.clone(),
                    (inventory, save.craft_queue.clone()),
                );
            }
        }
        let owner_id = save
            .owner_key
            .as_ref()
            .and_then(|owner| {
                self.players
                    .values()
                    .find(|player| player.account_name == owner.account_name && !player.is_bot)
                    .map(|player| player.player_id)
            })
            .unwrap_or(0);
        let replaced_ids: Vec<_> = self
            .structures
            .iter()
            .filter(|structure| {
                (owner_id != 0 && structure.owner_id == owner_id)
                    || save.owner_key.as_ref().is_some_and(|owner| {
                        self.detached_building_owners.get(&structure.id)
                            == Some(&owner.account_name)
                    })
            })
            .map(|structure| structure.id)
            .collect();
        self.structures
            .retain(|structure| !replaced_ids.contains(&structure.id));
        for id in replaced_ids {
            self.generator_fuels.remove(&id);
            self.generator_active.remove(&id);
            self.detached_building_owners.remove(&id);
        }
        for entry in &save.structures {
            let kind = BuildPieceKind::from_u8(entry.kind);
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier: entry.tier.clamp(1, 4),
                pos: Vec3::new(entry.x, entry.y, entry.z),
                rot_steps: entry.yaw_steps & 3,
                hp: entry.hp.max(1),
                max_hp: entry
                    .max_hp
                    .max(kind.max_hp_for_tier(entry.tier.clamp(1, 4))),
                is_open: entry.is_open,
            });
            if owner_id == 0
                && let Some(owner) = &save.owner_key
            {
                self.detached_building_owners
                    .insert(id, owner.account_name.clone());
            }
            if kind == BuildPieceKind::Generator {
                let fuel = if entry.fuel > 0 {
                    f32::from(entry.fuel)
                } else {
                    f32::from(save.generator_fuel.max(200))
                };
                self.generator_fuels.insert(id, fuel);
                self.generator_active
                    .insert(id, entry.is_open || fuel > 0.0);
            }
        }
        self.world_rev = self.world_rev.wrapping_add(1);
        Ok(())
    }

    /// Advances simulation by `dt` and computes interest-filtered snapshots per connected human client.
    pub fn step_and_build_snapshots(&mut self, dt: f32) -> Vec<(SocketAddr, PacketKind)> {
        self.tick = self.tick.wrapping_add(1);
        for player in self.players.values_mut().filter(|player| !player.is_bot) {
            if player.hp > 0 {
                player.hunger = (player.hunger - dt * 0.04).max(0.);
                player.thirst = (player.thirst - dt * 0.06).max(0.);
            }
            match player.craft_queue.advance(
                &self.craft_catalog,
                &mut player.inventory,
                f64::from(dt),
            ) {
                Ok(grants) if !grants.is_empty() => self.world_rev = self.world_rev.wrapping_add(1),
                Ok(_) => {}
                Err(error) => warn!(
                    "Production queue for player {} could not advance: {error}",
                    player.player_id
                ),
            }
        }
        let t = self.tick as f32 * dt;

        for node in &mut self.nodes {
            if node.hp == 0 && node.respawn_secs > 0.0 {
                node.respawn_secs = (node.respawn_secs - dt).max(0.0);
                if node.respawn_secs <= 0.0 {
                    node.hp = node.max_hp;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }

        let prev_drops = self.loot_drops.len();
        self.loot_drops.retain_mut(|d| {
            d.ttl_secs -= dt;
            d.ttl_secs > 0.0
        });
        if self.loot_drops.len() != prev_drops {
            self.world_rev = self.world_rev.wrapping_add(1);
        }

        self.step_power_grid(dt);
        self.step_enemies(dt, t);
        self.step_turrets(dt);
        self.step_vehicles(dt);

        let driving_ids: Vec<u16> = self
            .vehicles
            .iter()
            .filter_map(|v| (v.driver_id != 0).then_some(v.driver_id))
            .collect();
        for player in self.players.values_mut() {
            if player.reload_timer > 0.0 {
                player.reload_timer = (player.reload_timer - dt).max(0.0);
                if player.reload_timer <= 0.0 {
                    player.reloading = false;
                    let gun_id = i32::from(player.held_item_id);
                    if let Some(stats) = self.gun_stats.get(gun_id) {
                        let reserve = player
                            .inventory
                            .amount(Self::ammo_item_for_gun(gun_id))
                            .clamp(0, i32::from(u16::MAX)) as u16;
                        player
                            .gun_magazines
                            .insert(gun_id, stats.mag_capacity.min(reserve));
                    }
                }
            }
            if player.is_bot {
                let orbit_speed = 0.25 + ((player.player_id % 5) as f32) * 0.05;
                let phase = f32::from(player.player_id) * 0.37 + t * orbit_speed;
                let radius = 12.0 + (player.player_id % 6) as f32 * 9.0;
                let nx = self.terrain.spawn_xz.x + phase.cos() * radius;
                let nz = self.terrain.spawn_xz.y + phase.sin() * radius;
                let ny = self.terrain.ground_y(nx, nz);
                let next_pos = Vec3::new(nx, ny, nz);
                let delta = Vec2::new(next_pos.x - player.pos.x, next_pos.z - player.pos.z);
                player.pos = next_pos;
                if delta.length_squared() > 1e-6 {
                    player.yaw = delta.x.atan2(delta.y);
                }
                player.has_gun = true;
                let cycle = ((t + f32::from(player.player_id) * 0.43) % 6.0).abs();
                if cycle < 0.45 {
                    player.aiming = true;
                    player.anim_state = PLAYER_ANIM_SHOOT;
                } else if cycle < 1.3 {
                    player.aiming = true;
                    player.anim_state = PLAYER_ANIM_AIM_IDLE;
                } else if (player.player_id % 3) == 0 {
                    player.aiming = false;
                    player.anim_state = PLAYER_ANIM_RUN;
                } else {
                    player.aiming = false;
                    player.anim_state = PLAYER_ANIM_WALK;
                }
            } else if !driving_ids.contains(&player.player_id) {
                let posture_mult = if player.prone {
                    0.32
                } else if player.crouch {
                    0.55
                } else if player.aiming {
                    0.70
                } else {
                    1.0
                };
                let base_speed = if player.sprint && !player.crouch && !player.prone && !player.aiming
                {
                    PLAYER_SPRINT_SPEED
                } else {
                    PLAYER_MOVE_SPEED
                };
                let swimming = self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH - 0.15;
                let speed = if swimming { if player.sprint { 3.5 } else { 2.4 } } else { base_speed * posture_mult };
                let jump = std::mem::take(&mut player.jump_pressed);
                step_player_kinematics(
                    &self.terrain,
                    &self.structures,
                    &self.nodes,
                    &mut player.pos,
                    player.wish_xz,
                    &mut player.velocity,
                    &mut player.grounded,
                    jump || (swimming && player.ascend_held),
                    player.descend,
                    speed,
                    dt,
                );
                player.anim_state = player.movement_animation(self.terrain.water_depth(player.pos));
            }
        }

        let mut spatial_peers: Vec<SpatialPeer> = Vec::with_capacity(self.players.len());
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
        let mut out = Vec::with_capacity(self.addr_to_id.len() * if send_sync { 2 } else { 1 });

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
                .take(MAX_SYNC_PEER_SEX)
                .collect()
        } else {
            Vec::new()
        };

        for (&addr, &viewer_id) in &self.addr_to_id {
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
                let mut near_structs: Vec<(f32, &ReplicatedStructure)> = self
                    .structures
                    .iter()
                    .map(|s| (s.pos.distance_squared(viewer.pos), s))
                    .collect();
                near_structs.sort_by(|a, b| a.0.total_cmp(&b.0));
                let structures = near_structs
                    .into_iter()
                    .take(super::protocol::MAX_SYNC_STRUCTURES)
                    .map(|(_, s)| super::protocol::NetStructureDto {
                        id: s.id,
                        owner_id: s.owner_id,
                        kind: s.kind as u8,
                        tier: s.tier,
                        pos: [s.pos.x, s.pos.y, s.pos.z],
                        rot_steps: s.rot_steps,
                        hp: s.hp,
                        max_hp: s.max_hp,
                        is_open: s.is_open,
                    })
                    .collect();

                let mut near_nodes: Vec<(f32, &ReplicatedResourceNode)> = self
                    .nodes
                    .iter()
                    .filter(|n| n.hp < n.max_hp)
                    .map(|n| (n.pos.distance_squared(viewer.pos), n))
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
                        NetEnemyDto {
                            id: e.id,
                            kind: e.kind as u8,
                            flags,
                            pos: [e.pos.x, e.pos.y, e.pos.z],
                            yaw: e.yaw,
                            hp: NetEnemyDto::encode_hp(e.hp),
                            max_hp: NetEnemyDto::encode_hp(e.max_hp),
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
                        kind: v.kind as u8,
                        fuel_pct: v.fuel_pct(),
                        driver_id: v.driver_id,
                        pos: [v.pos.x, v.pos.y, v.pos.z],
                        heading: super::protocol::NetVehicleDto::encode_heading(v.yaw),
                        attitude: v.attitude.pack(),
                        velocity_half_mps: v.velocity.to_array().map(|component| (component * 2.0).round() as i8),
                        hp: v.hp,
                    })
                    .collect();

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
                        structures,
                        nodes,
                        enemies,
                        drops,
                        vehicles,
                    },
                ));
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
                                facility_id: entry.facility_id,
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
                            hunger: viewer.hunger.round() as u8,
                            thirst: viewer.thirst.round() as u8,
                            battle_level: viewer.battle_level,
                            battle_exp: viewer.battle_exp,
                        },
                        effects: shared_effects.clone(),
                        sounds: shared_sounds.clone(),
                        peer_sexes: shared_sexes.clone(),
                        structure_skins: shared_skins.clone(),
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
                    pos,
                } => {
                    self.world
                        .apply_world_op(&src, op, target_id, param_a, param_b, pos);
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
                PacketKind::ChatMessage { channel, text, .. } => {
                    let outbound = self.world.record_chat_message(&src, channel, &text);
                    for (dst, pkt) in outbound {
                        self.send_to(dst, pkt);
                    }
                }
                PacketKind::LobbySyncRequest {
                    op,
                    target_id,
                    param,
                    text,
                } => {
                    let reply = self
                        .world
                        .apply_lobby_sync(&src, op, target_id, param, &text);
                    self.send_to(src, reply);
                }
                PacketKind::Disconnect => {
                    self.world.remove_addr(&src);
                }
                _ => {}
            }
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
    last_craft_tick: Option<u32>,
    craft_request_seq: u32,
    pending_crafts: HashMap<u32, (PacketKind, u64)>,
    pub structures: HashMap<u32, ReplicatedStructure>,
    pub damaged_node_hps: HashMap<u16, u16>,
    pub enemies: HashMap<u16, ReplicatedEnemy>,
    pub loot_drops: HashMap<u16, ReplicatedLootDrop>,
    pub vehicles: HashMap<u16, crate::world_physics::ReplicatedVehicle>,
    pub world_sync_seq: Option<u32>,
    pub base_power_pct: u8,
    pub chat_messages: Vec<(u8, u16, String, String)>,
    pub last_lobby_response: Option<(u8, i32, bool, String)>,
    pub peer_sex_male: HashMap<u16, bool>,
    pub structure_skins: HashMap<u32, i32>,
    pub battle_status: NetBattleStatusSync,
    pub incoming_effects: Vec<NetEffectBroadcast>,
    pub incoming_sounds: Vec<NetSoundBroadcast>,
    last_camera_state_sent: u8,
    seq: u32,
    start_instant: Instant,
    last_hello_ms: u64,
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
            last_craft_tick: None,
            craft_request_seq: 0,
            pending_crafts: HashMap::new(),
            structures: HashMap::new(),
            damaged_node_hps: HashMap::new(),
            enemies: HashMap::new(),
            loot_drops: HashMap::new(),
            vehicles: HashMap::new(),
            world_sync_seq: None,
            base_power_pct: 0,
            chat_messages: Vec::new(),
            last_lobby_response: None,
            peer_sex_male: HashMap::new(),
            structure_skins: HashMap::new(),
            battle_status: NetBattleStatusSync::default(),
            incoming_effects: Vec::new(),
            incoming_sounds: Vec::new(),
            last_camera_state_sent: 0,
            seq: 0,
            start_instant: Instant::now(),
            last_hello_ms: 0,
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
        self.damaged_node_hps.clear();
        self.enemies.clear();
        self.loot_drops.clear();
        self.vehicles.clear();
        self.world_sync_seq = None;
        self.base_power_pct = 0;
        self.peer_sex_male.clear();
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
        self.send_kind(PacketKind::Hello {
            client_version: client_version.to_owned(),
            account_name: account_name.to_owned(),
            desired_lang,
        });
        Ok(())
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
        self.damaged_node_hps.clear();
        self.enemies.clear();
        self.loot_drops.clear();
        self.vehicles.clear();
        self.world_sync_seq = None;
        self.peer_sex_male.clear();
        self.structure_skins.clear();
        self.incoming_effects.clear();
        self.incoming_sounds.clear();
        self.last_status = "Disconnected".to_owned();
    }

    pub fn send_world_op(&mut self, op: u8, target_id: u32, param_a: u8, param_b: u8, pos: Vec3) {
        if self.phase != ClientLinkPhase::Connected {
            return;
        }
        self.send_kind(PacketKind::WorldOp {
            op,
            target_id,
            param_a,
            param_b,
            pos: [pos.x, pos.y, pos.z],
        });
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

    #[allow(dead_code)]
    pub fn send_build_child_part(&mut self, parent_id: u32, kind: u8, rot_steps: u8, pos: Vec3) {
        self.send_world_op(OP_BUILD_CHILD_PART, parent_id, kind, rot_steps, pos);
    }

    pub fn send_change_building_skin(&mut self, target_id: u32, hi: u8, lo: u8) {
        self.send_world_op(OP_CHANGE_BUILDING_SKIN, target_id, hi, lo, Vec3::ZERO);
    }

    pub fn send_pickup_building(&mut self, target_id: u32, pos: Vec3) {
        self.send_world_op(OP_PICKUP_BUILDING, target_id, 0, 0, pos);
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
        if let Err(err) = self.connect(target_addr, client_version, account_name, desired_lang) {
            self.phase = ClientLinkPhase::Failed(err.clone());
            return Err(err);
        }
        Ok(())
    }

    /// Connects directly into an authoritative BattleServer using a GS-issued [`GsToBsHandoffDto`].
    pub fn connect_to_bs_handoff(
        &mut self,
        commands: &mut Commands,
        handoff: &GsToBsHandoffDto,
        configs: &GameConfigs,
        client_version: &str,
        desired_lang: i32,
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
            server.world.storage_server_id = handoff.bs_id;
            server
                .world
                .configure_battle_session(i32::from(handoff.map_id), rules);
            server.world.set_monster_specs(configs);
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
                    structures,
                    nodes,
                    enemies,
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
                    self.structures.clear();
                    for dto in structures {
                        self.structures.insert(
                            dto.id,
                            ReplicatedStructure {
                                id: dto.id,
                                owner_id: dto.owner_id,
                                kind: BuildPieceKind::from_u8(dto.kind),
                                tier: dto.tier,
                                pos: Vec3::from_array(dto.pos),
                                rot_steps: dto.rot_steps,
                                hp: dto.hp,
                                max_hp: dto.max_hp,
                                is_open: dto.is_open,
                            },
                        );
                    }
                    self.damaged_node_hps.clear();
                    for n in nodes {
                        self.damaged_node_hps.insert(n.id, n.hp);
                    }
                    self.enemies.clear();
                    for dto in enemies {
                        let kind = EnemyKind::from_u8(dto.kind);
                        let pos = Vec3::from_array(dto.pos);
                        self.enemies.insert(
                            dto.id,
                            ReplicatedEnemy {
                                id: dto.id,
                                kind,
                                pos,
                                home_pos: pos,
                                yaw: dto.yaw,
                                is_moving: (dto.flags & NetEnemyDto::FLAG_MOVING) != 0,
                                is_attacking: (dto.flags & NetEnemyDto::FLAG_ATTACKING) != 0,
                                smoke: (dto.flags & NetEnemyDto::FLAG_SMOKE) != 0,
                                burning: (dto.flags & NetEnemyDto::FLAG_BURNING) != 0,
                                crashed: (dto.flags & NetEnemyDto::FLAG_CRASHED) != 0,
                                rocket_salvo: (dto.flags & NetEnemyDto::FLAG_ROCKET_SALVO) != 0,
                                machine_gun_salvo: (dto.flags & NetEnemyDto::FLAG_MACHINE_GUN) != 0,
                                hp: NetEnemyDto::decode_hp(dto.hp),
                                max_hp: NetEnemyDto::decode_hp(dto.max_hp),
                                attack_cooldown: 0.0,
                                bazooka_cooldown: 0.0,
                                attack_flash: 0.0,
                                bazooka_flash: 0.0,
                                respawn_secs: 0.0,
                            },
                        );
                    }
                    self.loot_drops.clear();
                    for dto in drops {
                        self.loot_drops.insert(
                            dto.id,
                            ReplicatedLootDrop {
                                id: dto.id,
                                kind: LootDropKind::from_u8(dto.kind),
                                pos: Vec3::from_array(dto.pos),
                                ammo_bonus: 0,
                                wood_bonus: 0,
                                stone_bonus: 0,
                                iron_bonus: 0,
                                bandage_bonus: 0,
                                item: None,
                                ttl_secs: 0.0,
                            },
                        );
                    }
                    self.vehicles.clear();
                    self.world_sync_seq = Some(env.seq);
                    for dto in vehicles {
                        let kind = crate::world_physics::VehicleKind::from_u8(dto.kind);
                        let max_fuel = kind.max_fuel();
                        self.vehicles.insert(
                            dto.id,
                            crate::world_physics::ReplicatedVehicle {
                                id: dto.id,
                                kind,
                                pos: Vec3::from_array(dto.pos),
                                yaw: dto.yaw(),
                                attitude: crate::world_physics::VehicleAttitude::unpack(dto.attitude),
                                velocity: Vec3::from_array(dto.velocity_half_mps.map(|component| f32::from(component) * 0.5)),
                                hp: dto.hp,
                                max_hp: kind.max_hp(),
                                fuel: f32::from(dto.fuel_pct) * max_fuel / 100.0,
                                max_fuel,
                                driver_id: dto.driver_id,
                                weapon_cooldown: 0.0,
                            },
                        );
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
        PERSONAL_ISLAND_MAP_ID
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
    server.world.set_monster_specs(configs);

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

#[cfg(test)]
mod tests {
    use super::*;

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
            assert_eq!(drop.item, Some((item_id, i32::from(num))));
            world.apply_world_op(&address, super::super::protocol::OP_LOOT_DROP, u32::from(drop.id), 0, 0, [0.0; 3]);
            assert_eq!(world.players[&pid].inventory, before, "item {item_id}");
            assert!(world.loot_drops.iter().all(|d| d.id != drop.id));
        }
    }

    #[test]
    fn using_a_medkit_heals_and_drops_nothing() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55102, 1)]);
        player.hp = player.max_hp - 60;
        let (hp, kits) = (player.hp, player.inventory.amount(55102));
        let drops = world.loot_drops.len();
        world.apply_world_op(&address, OP_BAG_ACTION, 55102, BagAction::Use as u8, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].hp, hp + 45);
        assert_eq!(world.players[&pid].inventory.amount(55102), kits - 1);
        assert_eq!(world.loot_drops.len(), drops);
        // The old quick-slot code must no longer cost the player an item.
        let before = world.players[&pid].inventory.clone();
        world.apply_world_op(&address, OP_BAG_ACTION, 55102, 2, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].inventory, before);
        assert_eq!(world.loot_drops.len(), drops);
    }

    #[test]
    fn a_supply_without_an_effect_is_not_spent() {
        let (mut world, address, pid) = world_with_player();
        assert!(world.craft_catalog.item(55103).is_some_and(|item| item.can_use));
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(55103, 1)]);
        player.hp = 1;
        let before = player.inventory.clone();
        world.apply_world_op(&address, OP_BAG_ACTION, 55103, BagAction::Use as u8, 1, [0.0; 3]);
        assert_eq!(world.players[&pid].inventory, before);
    }

    #[test]
    fn discards_and_generated_loot_never_evict_a_players_stack() {
        let (mut world, address, pid) = world_with_player();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(WOOD_ITEM_ID, MAX_DISCARDED_STACKS as i32 + 1)]);
        for _ in 0..MAX_DISCARDED_STACKS {
            world.apply_world_op(&address, OP_BAG_ACTION, WOOD_ITEM_ID as u32, BagAction::Discard as u8, 1, [0.0; 3]);
        }
        let stacks = |world: &ServerWorld| world.loot_drops.iter().filter(|d| d.item.is_some()).map(|d| d.id).collect::<Vec<_>>();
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
            yaw: 0.0, hp: max_hp, max_hp, respawn_secs: 0.0 }];
        let swing = |world: &mut ServerWorld| world.apply_world_op(&address, super::super::protocol::OP_MELEE_SWING, 999, 0, 255, Vec3::Z.to_array());
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, max_hp);
        world.tick += 16;
        world.nodes[0].pos.z = 1.6;
        world.structures.push(ReplicatedStructure { id: 4, owner_id: pid, kind: BuildPieceKind::Wall, tier: 1,
            pos: feet + Vec3::Z * 0.5, rot_steps: 0, hp: 100, max_hp: 100, is_open: false });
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
        world.vehicles = crate::world_physics::generate_default_vehicles(&world.terrain);
        world.vehicles[0].driver_id = pid;
        swing(&mut world);
        assert_eq!(world.nodes[0].hp, after);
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
        let expected = stats.damage_at_zone(&consts, crate::combat_consts::HitZone::Torso);
        let hit = (victim_pos + Vec3::Y).to_array();
        let apply_hit = |world: &mut ServerWorld| {
            world.apply_world_op(
                &address,
                super::super::protocol::OP_HIT_PLAYER,
                u32::from(victim_id),
                crate::combat_consts::HitZone::Torso.wire(),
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
    fn steering_and_throttle_remain_independent_on_server_and_prediction() {
        use crate::vehicle_monitor::LocalVehiclePrediction;
        use crate::world_physics::{VehicleDriveInput, VehicleKind};
        let (mut world, address, player_id) = world_with_player();
        world.terrain = TerrainColliderGrid::default();
        world.structures.clear();
        world.enemies.clear();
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
            rot_steps: 0,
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
            .take(300)
            .copied()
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
        assert_eq!(restored.players[&original_id].inventory.amount(55001), 1);
        assert_eq!(restored.players[&other_id].inventory.amount(55001), 0);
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
        assert_eq!(world.players[&restored_id].inventory.amount(55001), 1);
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
                rot_steps: 0,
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
    fn configure_battle_session_switches_maps_and_seeds_personal_island_homestead() {
        let (mut world, address, player_id) = world_with_player();
        for map_id in [5, 3, PERSONAL_ISLAND_MAP_ID] {
            let rules = BattleModeRules::from_mode(if map_id == 6 { 9 } else { 1 }, None);
            world.configure_battle_session(map_id, rules);
            assert_eq!(world.terrain.map_id, map_id);
            let p_pos = world.players[&player_id].pos;
            assert!(
                Vec2::new(p_pos.x, p_pos.z).distance(world.terrain.spawn_xz) < 12.0,
                "player must relocate to map {map_id} spawn_xz {:?}, got {p_pos:?}",
                world.terrain.spawn_xz
            );
            assert!(p_pos.y > world.terrain.sea_level_y + 1.0);
        }

        // Personal Island enforces peaceful SafeBase rules and seeds a powered starter homestead.
        assert!(!world.battle_rules.pvp_enabled);
        assert!(!world.battle_rules.raid_enabled);
        assert!(world.battle_rules.is_base_mode);
        world.seed_personal_island_homestead(player_id);
        assert!(world.structures.len() >= 8);
        assert_eq!(world.base_power_pct, 100);

        // Placing a new structure at Personal Island coordinates (> 3300m) must NOT clamp to 560m!
        let before_count = world.structures.len();
        let hub = world.terrain.spawn_xz;
        let gy = world.terrain.ground_y(hub.x - 8.4, hub.y - 8.4);
        world.apply_world_op(
            &address,
            crate::net::protocol::OP_PLACE_BUILD,
            0,
            BuildPieceKind::Foundation as u8,
            0,
            [hub.x - 8.4, gy - 1.25, hub.y - 8.4],
        );
        assert_eq!(world.structures.len(), before_count + 1);
        let placed = world.structures.last().unwrap();
        assert!((placed.pos.x - (hub.x - 8.4)).abs() < 0.5);
        assert!((placed.pos.z - (hub.y - 8.4)).abs() < 0.5);
    }

    fn structure(id: u32, owner_id: u16, kind: BuildPieceKind, tier: u8, pos: Vec3) -> ReplicatedStructure {
        let max_hp = kind.max_hp_for_tier(tier);
        ReplicatedStructure { id, owner_id, kind, tier, pos, rot_steps: 0, hp: max_hp, max_hp, is_open: false }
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

    fn assert_on_respawn_ring(world: &ServerWorld, pid: u16, radius: f32) {
        let angle = (f32::from(pid) * 1.1) % std::f32::consts::TAU;
        let x = world.terrain.spawn_xz.x + angle.cos() * radius;
        let z = world.terrain.spawn_xz.y + angle.sin() * radius;
        let expected = Vec3::new(x, world.terrain.ground_y(x, z), z);
        let pos = world.players[&pid].pos;
        assert!(pos.distance(expected) < 0.01, "respawn at {pos:?}, expected {expected:?}");
    }

    #[test]
    fn harvest_pays_on_every_hit_times_the_gather_multiplier_and_nodes_respawn_after_30_seconds() {
        use crate::net::protocol::OP_HARVEST_NODE;
        let (mut world, address, pid) = world_with_player();
        world.enemies.clear();
        world.vehicles.clear();
        world.loot_drops.clear();
        let node = |id, kind: ResourceNodeKind| ReplicatedResourceNode {
            id, kind, pos: Vec3::ZERO, yaw: 0.0, hp: kind.max_hp(), max_hp: kind.max_hp(), respawn_secs: 0.0,
        };
        world.nodes = vec![
            node(1, ResourceNodeKind::OreBoulder),
            node(2, ResourceNodeKind::SupplyCrate),
            node(3, ResourceNodeKind::PineTree),
        ];
        let items = [STONE_ITEM_ID, IRON_ITEM_ID, RIFLE_AMMO_ITEM_ID, BANDAGE_ITEM_ID, WOOD_ITEM_ID, CLOTH_ITEM_ID];
        let gained = |world: &mut ServerWorld, node_id: u32, tool: u8| {
            let before = items.map(|id| held(world, pid, id));
            world.apply_world_op(&address, OP_HARVEST_NODE, node_id, tool, 0, [0.0; 3]);
            std::array::from_fn::<i32, 6, _>(|i| held(world, pid, items[i]) - before[i])
        };
        for multiplier in [1, 3] {
            world.battle_rules.gather_multiplier = multiplier;
            let m = i32::from(multiplier);
            // [stone, iron, ammo, bandage, wood, cloth]: every hit pays, not only the last one.
            assert_eq!(gained(&mut world, 1, 0), [14 * m, 6 * m, 0, 0, 0, 0]);
            // The bandage of a crate is not multiplied.
            assert_eq!(gained(&mut world, 2, 0), [0, 0, 12 * m, 1, 8 * m, 0]);
            assert_eq!(gained(&mut world, 3, 0), [0, 0, 0, 0, 16 * m, 6 * m]);
        }
        // Two hits of 22 each so far; the hatchet (1) takes 42 and the knife (2) takes 30.
        assert_eq!(world.nodes[0].hp, 150 - 2 * 22);
        gained(&mut world, 1, 1);
        assert_eq!(world.nodes[0].hp, 150 - 2 * 22 - 42);
        gained(&mut world, 1, 2);
        assert_eq!(world.nodes[0].hp, 150 - 2 * 22 - 42 - 30);
        assert!(world.loot_drops.is_empty());
        gained(&mut world, 1, 1);
        gained(&mut world, 2, 1);
        assert_eq!((world.nodes[0].hp, world.nodes[0].respawn_secs), (0, 30.0));
        assert_eq!((world.nodes[1].hp, world.nodes[1].respawn_secs), (0, 30.0));
        // Only the crate leaves a sack behind.
        assert_eq!(world.loot_drops.len(), 1);
        assert_eq!((world.loot_drops[0].kind, world.loot_drops[0].item), (LootDropKind::DropSack, None));
        assert_eq!(gained(&mut world, 1, 0), [0; 6]);

        for _ in 0..29 {
            world.step_and_build_snapshots(1.0);
        }
        assert_eq!((world.nodes[0].hp, world.nodes[1].hp), (0, 0));
        world.step_and_build_snapshots(1.0);
        assert_eq!((world.nodes[0].hp, world.nodes[1].hp), (150, 80));
    }

    #[test]
    fn a_player_kill_respawns_the_victim_28_metres_out_and_pays_the_attacker() {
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
            victim.hp = 1;
        }
        let car = world.vehicles.iter_mut().find(|v| v.kind.exposes_driver_visual()).unwrap();
        car.driver_id = victim_id;
        let car_id = car.id;
        let items = [WOOD_ITEM_ID, STONE_ITEM_ID, RIFLE_AMMO_ITEM_ID];
        let before = items.map(|id| held(&world, pid, id));

        world.apply_world_op(
            &address,
            crate::net::protocol::OP_HIT_PLAYER,
            u32::from(victim_id),
            crate::combat_consts::HitZone::Torso.wire(),
            0,
            (victim_pos + Vec3::Y).to_array(),
        );

        let victim = &world.players[&victim_id];
        assert_eq!((victim.hp, victim.velocity), (130, Vec3::ZERO));
        assert_on_respawn_ring(&world, victim_id, 28.0);
        assert_eq!(world.vehicles.iter().find(|v| v.id == car_id).unwrap().driver_id, 0);
        // The round that killed him is already paid for.
        assert_eq!(held(&world, pid, WOOD_ITEM_ID), before[0] + 25);
        assert_eq!(held(&world, pid, STONE_ITEM_ID), before[1] + 15);
        assert_eq!(held(&world, pid, RIFLE_AMMO_ITEM_ID), before[2] - 1 + 10);
    }

    #[test]
    fn a_monster_kill_respawns_the_player_14_metres_out_with_100_hp() {
        let (mut world, _, pid) = world_with_player();
        let player_pos = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::ZombieRunner, player_pos + Vec3::X, 120);
        world.vehicles[0].driver_id = pid;
        let player = world.players.get_mut(&pid).unwrap();
        player.max_hp = 130;
        player.hp = 10;
        player.velocity = Vec3::new(1.0, 2.0, 3.0);

        world.step_enemies(1.0 / 30.0, 0.0);

        let player = &world.players[&pid];
        // Unlike the other deaths: a fixed 100 HP whatever max_hp is, and the velocity stays.
        assert_eq!((player.hp, player.velocity), (100, Vec3::new(1.0, 2.0, 3.0)));
        assert_on_respawn_ring(&world, pid, 14.0);
        assert_eq!(world.vehicles[0].driver_id, 0);
    }

    #[test]
    fn a_destroyed_vehicle_takes_65_hp_from_its_driver() {
        use crate::net::protocol::OP_HIT_VEHICLE;
        let (mut world, address, pid) = world_with_player();
        let driver_address = "127.0.0.1:31043".parse().unwrap();
        let driver_id = world
            .accept_or_reject_client(driver_address, "Account_B".to_owned())
            .unwrap();
        let (car_id, car_pos) = (world.vehicles[0].id, world.vehicles[0].pos);
        let hit = |world: &mut ServerWorld, damage: u8| {
            world.apply_world_op(&address, OP_HIT_VEHICLE, u32::from(car_id), 0, damage, [0.0; 3]);
        };
        world.vehicles[0].driver_id = driver_id;
        world.vehicles[0].hp = 200;
        world.vehicles[0].velocity = Vec3::X;
        // The client's damage byte counts, held to 4..=180.
        hit(&mut world, 0);
        assert_eq!(world.vehicles[0].hp, 196);
        hit(&mut world, 255);
        assert_eq!(world.vehicles[0].hp, 16);
        assert_eq!(world.players[&driver_id].hp, 100);
        hit(&mut world, 16);
        assert_eq!((world.vehicles[0].hp, world.vehicles[0].driver_id), (0, 0));
        assert_eq!(world.vehicles[0].velocity, Vec3::ZERO);
        assert_eq!(world.players[&driver_id].hp, 35);
        assert_eq!(world.players[&driver_id].pos, car_pos + Vec3::new(2.4, 0.6, 0.0));
        assert_eq!(world.players[&pid].hp, 100);
        let effect = world.pending_effects.last().unwrap();
        assert_eq!((effect.effect_id, effect.target_player_id), (39, pid));
        assert_eq!(world.pending_sounds.last().unwrap().sound_id, 274);

        // A driver with 65 HP or less dies of it: full HP, 28 m out, velocity untouched.
        world.vehicles[0].driver_id = driver_id;
        world.vehicles[0].hp = 4;
        let driver = world.players.get_mut(&driver_id).unwrap();
        driver.max_hp = 130;
        driver.hp = 65;
        driver.velocity = Vec3::new(1.0, 2.0, 3.0);
        hit(&mut world, 4);
        let driver = &world.players[&driver_id];
        assert_eq!((driver.hp, driver.velocity), (130, Vec3::new(1.0, 2.0, 3.0)));
        assert_on_respawn_ring(&world, driver_id, 28.0);
    }

    #[test]
    fn repairing_a_vehicle_costs_15_wood_and_10_iron() {
        use crate::net::protocol::OP_REPAIR_VEHICLE;
        use crate::world_physics::VehicleKind;
        let (mut world, address, pid) = world_with_player();
        let car = world.vehicles.iter().position(|v| v.kind == VehicleKind::OffroadJeep).unwrap();
        let other = world.vehicles.iter().position(|v| v.kind == VehicleKind::ArmoredTank).unwrap();
        let car_id = u32::from(world.vehicles[car].id);
        let other_id = u32::from(world.vehicles[other].id);
        world.players.get_mut(&pid).unwrap().pos = world.vehicles[car].pos;
        let (max_hp, max_fuel) = (world.vehicles[car].max_hp, world.vehicles[car].max_fuel);
        let repair = |world: &mut ServerWorld, id: u32| {
            world.apply_world_op(&address, OP_REPAIR_VEHICLE, id, 0, 0, [0.0; 3]);
        };
        let materials = |world: &ServerWorld| (held(world, pid, WOOD_ITEM_ID), held(world, pid, IRON_ITEM_ID));
        set_items(&mut world, pid, WOOD_ITEM_ID, 100);
        set_items(&mut world, pid, IRON_ITEM_ID, 45);

        world.vehicles[car].hp = 100;
        world.vehicles[car].fuel = 200.0;
        repair(&mut world, car_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[car].fuel), (280, 350.0));
        assert_eq!(materials(&world), (85, 35));

        world.vehicles[car].hp = max_hp - 10;
        world.vehicles[car].fuel = max_fuel - 10.0;
        repair(&mut world, car_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[car].fuel), (max_hp, max_fuel));
        assert_eq!(materials(&world), (70, 25));

        // A whole vehicle is still charged for.
        repair(&mut world, car_id);
        assert_eq!(materials(&world), (55, 15));

        // The named vehicle is only a candidate: the nearest one is repaired. A wreck comes back.
        world.vehicles[car].hp = 0;
        world.vehicles[other].hp = 100;
        repair(&mut world, other_id);
        assert_eq!((world.vehicles[car].hp, world.vehicles[other].hp), (180, 100));
        assert_eq!(materials(&world), (40, 5));

        repair(&mut world, car_id);
        assert_eq!(world.vehicles[car].hp, 180);
        assert_eq!(materials(&world), (40, 5));
    }

    #[test]
    fn a_door_toggles_for_anybody_from_anywhere_and_other_pieces_do_not() {
        use crate::net::protocol::OP_TOGGLE_DOOR;
        let (mut world, address, _) = world_with_player();
        let far = Vec3::splat(900.0);
        world.structures = vec![
            structure(1, 999, BuildPieceKind::Door, 1, far),
            structure(2, 999, BuildPieceKind::DoubleDoor, 1, far),
            structure(3, 999, BuildPieceKind::Wall, 1, far),
        ];
        let open = |world: &ServerWorld| world.structures.iter().map(|s| s.is_open).collect::<Vec<_>>();
        for id in [1, 2, 3] {
            world.apply_world_op(&address, OP_TOGGLE_DOOR, id, 0, 0, [0.0; 3]);
        }
        assert_eq!(open(&world), [true, true, false]);
        for id in [1, 2, 3] {
            world.apply_world_op(&address, OP_TOGGLE_DOOR, id, 0, 0, [0.0; 3]);
        }
        assert_eq!(open(&world), [false, false, false]);
    }

    #[test]
    fn upgrades_cost_stone_and_iron_by_tier_and_stop_at_tier_4() {
        use crate::net::protocol::OP_UPGRADE_BUILD;
        let (mut world, address, pid) = world_with_player();
        for (kind, hp) in [(BuildPieceKind::Workbench, [320, 480, 640]), (BuildPieceKind::Wall, [400, 600, 800])] {
            // Somebody else's piece, far away: neither is checked.
            world.structures = vec![structure(1, 999, kind, 1, Vec3::splat(900.0))];
            let upgrade = |world: &mut ServerWorld| {
                world.apply_world_op(&address, OP_UPGRADE_BUILD, 1, 0, 0, [0.0; 3]);
            };
            let materials = |world: &ServerWorld| (held(world, pid, STONE_ITEM_ID), held(world, pid, IRON_ITEM_ID));
            set_items(&mut world, pid, STONE_ITEM_ID, 19);
            set_items(&mut world, pid, IRON_ITEM_ID, 100);
            upgrade(&mut world);
            assert_eq!((world.structures[0].tier, materials(&world)), (1, (19, 100)));

            set_items(&mut world, pid, STONE_ITEM_ID, 200);
            world.structures[0].hp = 1;
            upgrade(&mut world);
            let piece = &world.structures[0];
            assert_eq!((piece.tier, piece.hp, piece.max_hp), (2, hp[0], hp[0]), "{kind:?}");
            assert_eq!(materials(&world), (180, 100));

            set_items(&mut world, pid, IRON_ITEM_ID, 14);
            upgrade(&mut world);
            assert_eq!((world.structures[0].tier, materials(&world)), (2, (180, 14)));

            set_items(&mut world, pid, IRON_ITEM_ID, 100);
            upgrade(&mut world);
            let piece = &world.structures[0];
            assert_eq!((piece.tier, piece.hp, piece.max_hp), (3, hp[1], hp[1]), "{kind:?}");
            assert_eq!(materials(&world), (140, 85));

            upgrade(&mut world);
            let piece = &world.structures[0];
            assert_eq!((piece.tier, piece.hp, piece.max_hp), (4, hp[2], hp[2]), "{kind:?}");
            assert_eq!(materials(&world), (80, 55));

            upgrade(&mut world);
            assert_eq!((world.structures[0].tier, materials(&world)), (4, (80, 55)));
        }
    }

    #[test]
    fn demolish_refunds_half_the_wood_and_pickup_all_of_it_at_any_tier() {
        let (mut world, address, pid) = world_with_player();
        let near = world.players[&pid].pos + Vec3::X * 3.0;
        for (kind, half, full) in [(BuildPieceKind::Workbench, 15, 30), (BuildPieceKind::Wall, 7, 15)] {
            // Demolish also takes another player's piece while raiding is on; pickup never does.
            for (op, owner_id, refund) in [
                (crate::net::protocol::OP_DEMOLISH_BUILD, pid, half),
                (crate::net::protocol::OP_DEMOLISH_BUILD, 999, half),
                (OP_PICKUP_BUILDING, pid, full),
                (OP_PICKUP_BUILDING, 999, 0),
            ] {
                world.structures = vec![structure(1, owner_id, kind, 3, near)];
                let wood = held(&world, pid, WOOD_ITEM_ID);
                world.apply_world_op(&address, op, 1, 0, 0, [0.0; 3]);
                assert_eq!(held(&world, pid, WOOD_ITEM_ID), wood + refund, "{kind:?} op {op} owner {owner_id}");
                assert_eq!(world.structures.len(), usize::from(refund == 0));
            }
        }
    }

    #[test]
    fn a_generator_drains_its_fuel_and_a_powered_turret_damages_an_enemy() {
        let (mut world, _, pid) = world_with_player();
        let at = world.players[&pid].pos;
        lone_enemy(&mut world, EnemyKind::ZombieRunner, at + Vec3::X * 10.0, 1000);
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
    fn a_hit_enemy_kill_pays_wood_and_iron_four_times_as_much_for_a_boss() {
        use crate::net::protocol::OP_HIT_ENEMY;
        for (kind, mult, exp, drop, effect, respawn) in [
            (EnemyKind::ZombieRunner, 1, 150, LootDropKind::DropSack, 4, 35.0),
            (EnemyKind::PortBossMech, 4, 500, LootDropKind::SeniorCrate, 39, 90.0),
        ] {
            let (mut world, address, pid) = world_with_player();
            // No weapon, ammo or range is checked outside a vehicle.
            let id = u32::from(lone_enemy(&mut world, kind, Vec3::splat(900.0), 100));
            world.loot_drops.clear();
            let hit = |world: &mut ServerWorld, damage: u8| {
                world.apply_world_op(&address, OP_HIT_ENEMY, id, 0, damage, [0.0; 3]);
            };
            let items = [WOOD_ITEM_ID, IRON_ITEM_ID];
            let before = items.map(|item| held(&world, pid, item));
            // The client's damage byte counts, held to 5..=85.
            hit(&mut world, 0);
            assert_eq!(world.enemies[0].hp, 95);
            hit(&mut world, 255);
            assert_eq!(world.enemies[0].hp, 10);
            assert_eq!(items.map(|item| held(&world, pid, item)), before);
            let battle_exp = world.players[&pid].battle_exp;

            hit(&mut world, 10);
            assert_eq!((world.enemies[0].hp, world.enemies[0].respawn_secs), (0, respawn));
            assert_eq!(held(&world, pid, WOOD_ITEM_ID), before[0] + 15 * mult);
            assert_eq!(held(&world, pid, IRON_ITEM_ID), before[1] + 8 * mult);
            assert_eq!(world.players[&pid].battle_exp, battle_exp + exp);
            assert_eq!(world.loot_drops.iter().map(|d| d.kind).collect::<Vec<_>>(), [drop]);
            assert_eq!(world.pending_effects.last().unwrap().effect_id, effect);
            assert_eq!(world.pending_sounds.iter().any(|s| s.sound_id == 274), kind.is_world_boss());
        }
    }

    #[test]
    fn an_exported_base_imports_with_kind_tier_hp_yaw_open_and_fuel() {
        let (mut world, address, pid) = world_with_player();
        let at = world.players[&pid].pos;
        let mut generator = structure(1, pid, BuildPieceKind::Generator, 1, at);
        (generator.rot_steps, generator.hp) = (3, 123);
        let mut wall = structure(2, pid, BuildPieceKind::Wall, 3, at + Vec3::X * 4.2);
        (wall.rot_steps, wall.hp) = (2, 55);
        let mut door = structure(3, pid, BuildPieceKind::Door, 2, at + Vec3::Z * 4.2);
        (door.rot_steps, door.is_open, door.max_hp) = (1, true, 7);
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
            .map(|s| (s.owner_id, s.kind, s.tier, s.pos, s.rot_steps, s.hp, s.max_hp, s.is_open))
            .collect();
        // A piece at 0 HP is not saved; a max_hp below the tier's is raised to it.
        assert_eq!(
            pieces,
            [
                (owner, BuildPieceKind::Generator, 1, at, 3, 123, 240, false),
                (owner, BuildPieceKind::Wall, 3, at + Vec3::X * 4.2, 2, 55, 600, false),
                (owner, BuildPieceKind::Door, 2, at + Vec3::Z * 4.2, 1, 360, 360, true),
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
}
