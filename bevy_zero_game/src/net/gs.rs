//! GlobalServer (`GS`) layer aligned with APK `ServerMgr`, `GlobalServerHandle`, and `Client2Gs`:
//! - Maintains the `serverList.xml` GS registry (`ServerMgr`) and `addressconfig.txt` endpoints.
//! - Runs the authoritative `GlobalServerHandle` UDP service with strict `ServerRealm::Gs` filtering.
//! - Serves the paginated, multi-region/multi-mode BattleServer (`BS`) directory built from
//!   `cfg.ZhanJuCfg.json`, `cfg.ZhanjuRegionCfg.json`, and `cfg.MapCfg.json`.
//! - Issues `GsToBsHandoffDto` tickets carrying Lobby role/weapon/talent/blueprint state into `BS`.

use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;

use crate::config::{
    BattleMapCfgEntry, GameConfigs, LocalizationDb, PlayerProfileSave, RegionEntry, ServerEntry,
    ZhanJuCfgEntry, ZhanjuRegionCfgEntry,
};
use crate::crafting::CraftMode;
use crate::states::AppState;
use crate::world_physics::BASE_MAP_ID;

use super::wallet::{
    Balance, WalletBook, WalletReply, WalletRequest, WalletRules, is_wallet_op, numbered_reply,
    request_text, split_reply,
};
use super::protocol::{
    BsServerInfoDto, GsToBsHandoffDto, LOBBY_OP_CREATE_OR_JOIN_LEGION,
    LOBBY_OP_FRIEND_ACTION, LOBBY_OP_GM_SET_WALLET, LOBBY_OP_QUERY_LEADERBOARD, LOBBY_OP_SYNC_WALLET,
    LOBBY_OP_UPGRADE_TALENT, MAX_BS_PAGE_ITEMS, PacketEnvelope, PacketKind,
    ServerRealm, decode_packet, encode_packet, version_reject,
};

pub const DEFAULT_BS_PORT: u16 = 7777;

/// Authoritative BattleServer rules derived from APK `cfg.ZhanJuCfg.json` modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleModeRules {
    pub mode_id: i32,
    pub pvp_enabled: bool,
    pub raid_enabled: bool,
    pub gather_multiplier: u8,
    pub craft_mode: CraftMode,
    pub is_base_mode: bool,
    pub battle_hours: u16,
    pub max_players: u8,
}

impl Default for BattleModeRules {
    fn default() -> Self {
        Self {
            mode_id: 1,
            pvp_enabled: true,
            raid_enabled: true,
            gather_multiplier: 1,
            craft_mode: CraftMode::Island,
            is_base_mode: false,
            battle_hours: 336,
            max_players: 100,
        }
    }
}

impl BattleModeRules {
    /// Resolves authoritative BattleServer combat, raid, gather, and crafting rules for `mode_id`.
    pub fn from_mode(mode_id: i32, configs: Option<&GameConfigs>) -> Self {
        let cfg_hours = configs
            .and_then(|c| {
                c.zhanju_cfgs
                    .iter()
                    .find(|m| i32::from(m.id) == mode_id)
                    .map(|m| m.battle_time)
            })
            .filter(|&hours| hours > 0);

        let mut rules = match mode_id {
            // 2: PVE — no player-vs-player damage, no structure raiding, 2x gather.
            2 => Self {
                mode_id,
                pvp_enabled: false,
                raid_enabled: false,
                gather_multiplier: 2,
                craft_mode: CraftMode::Island,
                is_base_mode: false,
                battle_hours: 336,
                max_players: 100,
            },
            // 4 / 12: Guard / Tournament Guard — PvP allowed, base raiding protected, 2x gather.
            4 | 12 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: false,
                gather_multiplier: 2,
                craft_mode: CraftMode::Island,
                is_base_mode: false,
                battle_hours: 168,
                max_players: 100,
            },
            // 5: Fierce / 激战 — PvP + raid + 2x gather.
            5 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: 2,
                craft_mode: CraftMode::Island,
                is_base_mode: false,
                battle_hours: 168,
                max_players: 100,
            },
            // 6 / 11: Frenzy / Tournament Frenzy — PvP + raid + 3x/5x gather.
            6 | 11 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: if mode_id == 11 { 5 } else { 3 },
                craft_mode: CraftMode::Island,
                is_base_mode: false,
                battle_hours: 96,
                max_players: 100,
            },
            // 9: Base / 基地 — build persistence focus, raid disabled.
            9 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: false,
                gather_multiplier: 2,
                craft_mode: CraftMode::Island,
                is_base_mode: true,
                battle_hours: 0,
                max_players: 60,
            },
            // 13 / 14: Civilization Frenzy / Fierce — Civilization craft mode.
            13 | 14 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: if mode_id == 13 { 3 } else { 2 },
                craft_mode: CraftMode::Civilization,
                is_base_mode: false,
                battle_hours: 168,
                max_players: 100,
            },
            // 15 / 16: Firepower Showdown (Official / Community) — 5x gather & Firepower recipes.
            15 | 16 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: 5,
                craft_mode: CraftMode::Firepower,
                is_base_mode: false,
                battle_hours: 168,
                max_players: 100,
            },
            // 18: Nostalgia — classic Island progression with Nostalgia drawing locks.
            18 => Self {
                mode_id,
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: 1,
                craft_mode: CraftMode::Nostalgia,
                is_base_mode: false,
                battle_hours: 336,
                max_players: 100,
            },
            // 1: Standard, 7: Ranked, 8: Community, 17: Novice Ranked, etc.
            _ => Self {
                mode_id: if mode_id > 0 { mode_id } else { 1 },
                pvp_enabled: true,
                raid_enabled: true,
                gather_multiplier: if mode_id == 8 { 2 } else { 1 },
                craft_mode: CraftMode::Island,
                is_base_mode: false,
                battle_hours: 336,
                max_players: 100,
            },
        };
        if let Some(hours) = cfg_hours {
            rules.battle_hours = hours.min(u32::from(u16::MAX)) as u16;
        }
        rules
    }

    /// Concise English HUD summary string (e.g. `"PVE 2x"`, `"Frenzy PvP 3x"`).
    pub fn hud_summary(&self) -> String {
        let combat = if self.pvp_enabled { "PvP" } else { "PVE" };
        let raid = if self.raid_enabled { "Raid" } else { "SafeBase" };
        format!(
            "{} | {} | {}x | {}",
            short_mode_label(self.mode_id as u8),
            combat,
            self.gather_multiplier,
            raid
        )
    }
}

/// Concise UI-safe English label for every `cfg.ZhanJuCfg.json` mode ID.
pub fn short_mode_label(mode_id: u8) -> &'static str {
    match mode_id {
        1 => "Standard",
        2 => "PVE",
        4 => "Guard",
        5 => "Fierce 2x",
        6 => "Frenzy 3x",
        7 => "Ranked",
        8 => "Community",
        9 => "Home Base",
        11 => "Comp Frenzy",
        12 => "Comp Guard",
        13 => "Civ Frenzy",
        14 => "Civ Fierce",
        15 => "Firepower",
        16 => "Comm Fire",
        17 => "Novice Rank",
        18 => "Nostalgia",
        _ => "Standard",
    }
}

/// Resolves an installed playable `cfg.MapCfg.json` ID for a BattleServer room. Mode 9 rooms are
/// the base map; no open mode uses it [inferred], and no room is on the beginner island.
fn resolve_map_id_for_mode(mode_id: u8, region_idx: usize, maps: &[BattleMapCfgEntry]) -> u8 {
    let _ = maps;
    if mode_id == 9 {
        return BASE_MAP_ID as u8;
    }
    if matches!(mode_id, 15 | 16) { return 4; }
    const OPEN_WORLD_ROTATION: [u8; 3] = [1, 5, 2];
    OPEN_WORLD_ROTATION[(usize::from(mode_id) + region_idx) % OPEN_WORLD_ROTATION.len()]
}

/// Classifies a `cfg.ZhanJuCfg.json` entry into WarChoice top-level tab (`0=Official`, `1=Comp`, `2=Community`).
pub fn classify_war_type(mode: &ZhanJuCfgEntry) -> u8 {
    if mode.show_in_competition_selection_panel || matches!(mode.id, 11 | 12) {
        1
    } else if matches!(mode.id, 8 | 16) {
        2
    } else {
        0
    }
}

/// Builds the full multi-region, multi-mode BS directory from APK JSON/XML configs (no mock entries).
pub fn build_bs_catalog(configs: &GameConfigs, default_bs_port: u16) -> Vec<BsServerInfoDto> {
    let fallback_regions = [ZhanjuRegionCfgEntry {
        id: 1,
        name_cn: "亚洲|新服".to_owned(),
        name_en: "ASIA|New".to_owned(),
        oversea: true,
        is_hero_server: false,
        region_type: 5,
    }];
    let regions: &[ZhanjuRegionCfgEntry] = if configs.zhanju_regions.is_empty() {
        &fallback_regions
    } else {
        &configs.zhanju_regions
    };

    let fallback_modes = [ZhanJuCfgEntry {
        id: 1,
        name: "Standard".to_owned(),
        desc: String::new(),
        battle_time: 336,
        need_show: true,
        show_in_competition_selection_panel: false,
        sort_id: 1,
    }];
    let mut modes: Vec<ZhanJuCfgEntry> = if configs.zhanju_cfgs.is_empty() {
        fallback_modes.to_vec()
    } else {
        configs.zhanju_cfgs.clone()
    };
    let mode_showcase_rank = |mode: &ZhanJuCfgEntry| -> (i32, i32, u8) {
        let rank = match mode.id {
            1 => 0,
            2 => 1,
            5 => 2,
            9 => 3,
            6 => 4,
            15 => 5,
            4 => 6,
            7 => 7,
            13 => 8,
            14 => 9,
            18 => 10,
            17 => 11,
            11 => 12,
            12 => 13,
            8 => 14,
            16 => 15,
            _ => 100,
        };
        (rank, mode.sort_id, mode.id)
    };
    modes.sort_by_key(mode_showcase_rank);

    let gate_host = configs
        .server_list
        .servers
        .first()
        .map(|s| s.gate_url.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_owned());

    let push_room = |out: &mut Vec<BsServerInfoDto>,
                     mode: &ZhanJuCfgEntry,
                     r_idx: usize,
                     reg: &ZhanjuRegionCfgEntry,
                     featured_slot: Option<usize>| {
        let reg_tag = reg
            .name_en
            .split('|')
            .next()
            .unwrap_or("ASIA")
            .trim();
        let region_id = reg.id.clamp(1, u8::MAX as i32) as u8;
        let base_ping: u16 = match region_id {
            1 | 3 => 24,
            2 | 4 => 46,
            _ => 92,
        };
        let bs_id = (u32::from(region_id) * 100) + u32::from(mode.id);
        let war_type = classify_war_type(mode);
        let rules = BattleModeRules::from_mode(i32::from(mode.id), Some(configs));
        let close_time_hours = if mode.id == 9 {
            0
        } else if mode.battle_time > 0 {
            mode.battle_time.min(u32::from(u16::MAX)) as u16
        } else {
            rules.battle_hours
        };
        let map_id = if let Some(slot) = featured_slot {
            if matches!(mode.id, 15 | 16) {
                4
            } else if mode.id == 9 {
                BASE_MAP_ID as u8
            } else {
                const FEATURED_MAPS: [u8; 4] = [1, 5, 2, 1];
                FEATURED_MAPS[slot % FEATURED_MAPS.len()]
            }
        } else {
            resolve_map_id_for_mode(mode.id, r_idx, &configs.battle_maps)
        };
        if !crate::world_physics::is_installed_playable_map(i32::from(map_id)) { return; }
        let map_tag = crate::world_physics::map_world_spec(i32::from(map_id)).short_tag;
        let on_base = i32::from(map_id) == BASE_MAP_ID;
        let online_num = if on_base {
            1
        } else {
            ((bs_id % 64) + 18) as u16
        };
        out.push(BsServerInfoDto {
            bs_id,
            region_id,
            mode: mode.id,
            submode: rules.gather_multiplier,
            war_type,
            map_id,
            online_num,
            online_max: if on_base {
                8
            } else {
                u16::from(rules.max_players)
            },
            close_time_hours,
            ping_ms: base_ping + ((mode.id % 9) as u16 * 2),
            has_password: false,
            name: format!("{reg_tag}-{bs_id} {} [{map_tag}]", short_mode_label(mode.id)),
            ip: gate_host.clone(),
            port: default_bs_port,
        });
    };

    let mut out = Vec::with_capacity(regions.len() * modes.len());
    // Pass 1: one featured region per mode, with every world that has rooms on the first directory page.
    for (m_idx, mode) in modes.iter().enumerate() {
        let featured_r = m_idx % regions.len();
        push_room(&mut out, mode, featured_r, &regions[featured_r], Some(m_idx));
    }
    // Pass 2: all remaining regions for every mode so region filters see complete regional + multi-map coverage.
    for (m_idx, mode) in modes.iter().enumerate() {
        let featured_r = m_idx % regions.len();
        for (r_idx, reg) in regions.iter().enumerate() {
            if r_idx != featured_r {
                push_room(&mut out, mode, r_idx, reg, None);
            }
        }
    }
    out
}

/// APK `ServerMgr` mirror holding GS entries parsed from `assets/config/serverList.xml`.
#[derive(Resource, Default, Debug, Clone)]
pub struct ServerMgr {
    pub selected_server_id: Option<u32>,
    pub servers: Vec<ServerEntry>,
    pub regions: Vec<RegionEntry>,
    pub res_url: String,
    pub auth_url: String,
}

#[allow(dead_code)]
impl ServerMgr {
    pub fn sync_from_configs(&mut self, configs: &GameConfigs, selected_idx: usize) {
        self.servers = configs.server_list.servers.clone();
        self.regions = configs.server_list.regions.clone();
        self.res_url = configs.server_path.active_res_url().to_owned();
        self.auth_url = configs.server_path.auth_url().to_owned();
        self.selected_server_id = configs
            .active_server(selected_idx)
            .or_else(|| self.servers.first())
            .map(|s| s.id);
    }

    pub fn get_server_list(&self) -> &[ServerEntry] {
        &self.servers
    }

    pub fn get_region_list(&self) -> &[RegionEntry] {
        &self.regions
    }

    pub fn get_current_server_id(&self) -> Option<u32> {
        self.selected_server_id
    }

    pub fn get_current_server_cfg(&self) -> Option<&ServerEntry> {
        let id = self.selected_server_id?;
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn select_server_id(&mut self, server_id: u32) -> bool {
        if self.servers.iter().any(|s| s.id == server_id) {
            self.selected_server_id = Some(server_id);
            true
        } else {
            false
        }
    }
}

/// Authoritative GlobalServer (`GS`) UDP service enforcing `ServerRealm::Gs` packet filtering.
#[derive(Resource)]
pub struct GlobalServerHandle {
    socket: UdpSocket,
    pub local_addr: SocketAddr,
    #[allow(dead_code)]
    pub server_id: u32,
    pub server_name: String,
    pub tick: u32,
    next_player_id: u16,
    next_ticket_id: u64,
    next_seq: u32,
    sessions: HashMap<SocketAddr, (u16, String)>,
    pub book: WalletBook,
    pub legions: Vec<(u32, String, u16)>,
    pub chat_log: Vec<(u8, u16, String, String)>,
    pub bs_catalog: Vec<BsServerInfoDto>,
    #[allow(dead_code)]
    pub default_bs_port: u16,
    pub issued_handoffs: Vec<GsToBsHandoffDto>,
    pub rejected_realm_packets: u32,
}

impl GlobalServerHandle {
    pub fn bind(
        bind_addr: &str,
        server_id: u32,
        server_name: String,
        configs: &GameConfigs,
        default_bs_port: u16,
    ) -> Result<Self, String> {
        let socket =
            UdpSocket::bind(bind_addr).map_err(|e| format!("GS bind {bind_addr} failed: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("GS set_nonblocking failed: {e}"))?;
        let local_addr = socket
            .local_addr()
            .map_err(|e| format!("GS local_addr failed: {e}"))?;
        Ok(Self {
            socket,
            local_addr,
            server_id,
            server_name,
            tick: 0,
            next_player_id: 1,
            next_ticket_id: 10_000,
            next_seq: 1,
            sessions: HashMap::new(),
            book: WalletBook::new(
                WalletRules::from_configs(configs),
                WalletBook::default_path(server_id),
            ),
            legions: Vec::new(),
            chat_log: Vec::new(),
            bs_catalog: build_bs_catalog(configs, default_bs_port),
            default_bs_port,
            issued_handoffs: Vec::new(),
            rejected_realm_packets: 0,
        })
    }

    /// Binds to the `ServerEntry`'s configured host:port, falling back to `127.0.0.1:0` if that
    /// loopback port is already claimed by another test/process on the machine.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn bind_for_server(
        srv: &ServerEntry,
        configs: &GameConfigs,
        default_bs_port: u16,
    ) -> Result<Self, String> {
        let target = format!("{}:{}", srv.gate_url, srv.port);
        match Self::bind(&target, srv.id, srv.name.clone(), configs, default_bs_port) {
            Ok(gs) => Ok(gs),
            Err(err) => {
                if srv.is_loopback_host() {
                    Self::bind(
                        "127.0.0.1:0",
                        srv.id,
                        srv.name.clone(),
                        configs,
                        default_bs_port,
                    )
                } else {
                    Err(err)
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn set_default_bs_port(&mut self, port: u16) {
        self.default_bs_port = port;
        for bs in &mut self.bs_catalog {
            bs.port = port;
        }
    }

    pub fn filter_bs_catalog(
        &self,
        region_id: u8,
        mode: u8,
        war_type: u8,
        competition: bool,
        search: &str,
    ) -> Vec<&BsServerInfoDto> {
        let needle = search.trim().to_ascii_lowercase();
        let mut out: Vec<&BsServerInfoDto> = self
            .bs_catalog
            .iter()
            .filter(|bs| {
                if region_id > 0 && bs.region_id != region_id {
                    return false;
                }
                if war_type == 3 {
                    // Friend rooms: hosted/co-op rooms matching filters.
                    if bs.war_type == 2 {
                        return false;
                    }
                } else if war_type == 4 {
                    // Squad/Team rooms: squad-compatible modes.
                    if !matches!(bs.mode, 1 | 5 | 7 | 11 | 12 | 17) {
                        return false;
                    }
                } else if competition {
                    if bs.war_type != 1 {
                        return false;
                    }
                    if mode > 0 && matches!(mode, 11 | 12) && bs.mode != mode {
                        return false;
                    }
                } else if mode > 0 {
                    if bs.mode != mode {
                        return false;
                    }
                } else if bs.war_type == 2 {
                    return false;
                }
                if !needle.is_empty()
                    && !bs.name.to_ascii_lowercase().contains(&needle)
                    && !bs.bs_id.to_string().contains(&needle)
                {
                    return false;
                }
                true
            })
            .collect();
        if (war_type == 3 || war_type == 4) && out.len() > 6 {
            out.truncate(6);
        }
        out
    }

    fn send_to(&mut self, addr: SocketAddr, kind: PacketKind) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let bytes = encode_packet(&PacketEnvelope { seq, kind });
        let _ = self.socket.send_to(&bytes, addr);
    }

    pub fn poll_and_step(&mut self) {
        let mut buf = [0u8; 2048];
        while let Ok((len, src)) = self.socket.recv_from(&mut buf) {
            if let Some(reply) = version_reject(&buf[..len]) {
                let _ = self.socket.send_to(&reply, src);
                continue;
            }
            let Ok(env) = decode_packet(&buf[..len]) else {
                continue;
            };
            if !ServerRealm::Gs.accepts(env.kind.realm()) {
                self.rejected_realm_packets += 1;
                self.send_to(
                    src,
                    PacketKind::Reject {
                        reason: "realm_filter_gs_only".to_owned(),
                    },
                );
                continue;
            }
            match env.kind {
                PacketKind::Hello {
                    client_version: _,
                    account_name,
                    desired_lang: _,
                } => {
                    // A second Hello from one address changes its account.
                    let player_id = if let Some((id, account)) = self.sessions.get_mut(&src) {
                        *account = account_name;
                        *id
                    } else {
                        let id = self.next_player_id.max(1);
                        self.next_player_id = self.next_player_id.wrapping_add(1).max(1);
                        self.sessions.insert(src, (id, account_name));
                        id
                    };
                    let active = self.sessions.len().min(u8::MAX as usize) as u8;
                    self.send_to(
                        src,
                        PacketKind::Welcome {
                            player_id,
                            tick: self.tick,
                            max_players: 100,
                            active_players: active,
                            server_name: self.server_name.clone(),
                        },
                    );
                }
                PacketKind::Ping { client_time_ms } => {
                    let online_count = self.sessions.len().min(u8::MAX as usize) as u8;
                    self.send_to(
                        src,
                        PacketKind::Pong {
                            client_time_ms,
                            server_tick: self.tick,
                            online_count,
                        },
                    );
                }
                PacketKind::Disconnect => {
                    self.sessions.remove(&src);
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
                    let matched =
                        self.filter_bs_catalog(region_id, mode, war_type, competition, &search);
                    let ps = usize::from(page_size).clamp(1, MAX_BS_PAGE_ITEMS);
                    let page_max = matched.len().div_ceil(ps).max(1) as u16;
                    let page_clamped = page.clamp(1, page_max);
                    let start = usize::from(page_clamped - 1) * ps;
                    let servers: Vec<BsServerInfoDto> = matched
                        .into_iter()
                        .skip(start)
                        .take(ps)
                        .cloned()
                        .collect();
                    self.send_to(
                        src,
                        PacketKind::BsDirectoryPage {
                            region_id,
                            mode,
                            war_type,
                            page: page_clamped,
                            page_max,
                            servers,
                        },
                    );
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
                    let Some(bs) = self
                        .bs_catalog
                        .iter()
                        .find(|b| b.bs_id == bs_id)
                        .or_else(|| self.bs_catalog.first())
                        .cloned()
                    else {
                        self.send_to(
                            src,
                            PacketKind::Reject {
                                reason: "bs_catalog_empty".to_owned(),
                            },
                        );
                        continue;
                    };
                    // A ticket names the account: ask an unknown sender to sign in,
                    // as after a restart of this server.
                    let Some((_, account_name)) = self.sessions.get(&src).cloned() else {
                        let reason = UNKNOWN_SESSION.to_owned();
                        self.send_to(src, PacketKind::Reject { reason });
                        continue;
                    };
                    let ticket_id = self.next_ticket_id;
                    self.next_ticket_id = self.next_ticket_id.wrapping_add(1);
                    let dto = GsToBsHandoffDto {
                        ticket_id,
                        bs_id: bs.bs_id,
                        game_mode: bs.mode,
                        map_id: bs.map_id,
                        region_id: bs.region_id,
                        account_name,
                        role_name,
                        sex_male,
                        role_preset_id,
                        talent_physique_lv,
                        talent_mental_lv,
                        unlocked_talent_count,
                        blueprint_count,
                        bs_ip: bs.ip,
                        bs_port: bs.port,
                    };
                    if self.issued_handoffs.len() >= 128 {
                        self.issued_handoffs.remove(0);
                    }
                    self.issued_handoffs.push(dto.clone());
                    self.send_to(src, PacketKind::BsHandoffTicket(dto));
                }
                PacketKind::LobbySyncRequest {
                    op,
                    target_id,
                    param,
                    text,
                } => {
                    let session = self.sessions.get(&src).map(|(_, a)| a.clone());
                    // Money belongs to a signed-in account.
                    // Say so, or a client of before a restart would wait for good.
                    if session.is_none() && is_wallet_op(op) {
                        let reason = UNKNOWN_SESSION.to_owned();
                        self.send_to(src, PacketKind::Reject { reason });
                        continue;
                    }
                    let account = session.unwrap_or_else(|| "Survivor".to_owned());
                    let mut accepted = true;
                    let mut wallet = Balance::default();
                    let msg = match op {
                        LOBBY_OP_UPGRADE_TALENT => {
                            format!("GS talent #{target_id} Lv.{}", param.max(1))
                        }
                        LOBBY_OP_CREATE_OR_JOIN_LEGION => {
                            let clean: String = text.trim().chars().take(48).collect();
                            if !clean.is_empty() && !self.legions.iter().any(|(_, n, _)| n == &clean)
                            {
                                let next_id = self.legions.len() as u32 + 1;
                                self.legions.push((next_id, clean.clone(), 1));
                                format!("GS created legion {clean}")
                            } else {
                                format!("GS joined legion #{target_id}")
                            }
                        }
                        LOBBY_OP_FRIEND_ACTION => {
                            format!("GS friend roster updated ({account})")
                        }
                        LOBBY_OP_QUERY_LEADERBOARD => {
                            let online = self.sessions.len();
                            format!("GS Leaderboard: #1 {account} ({online}/100 online)")
                        }
                        _ if is_wallet_op(op) => {
                            let message;
                            (accepted, wallet, message) =
                                self.book.apply(&account, op, target_id, param, &text);
                            numbered_reply(&text, message)
                        }
                        _ => {
                            if text.is_empty() {
                                format!("GS synced op#{op} target={target_id}")
                            } else {
                                format!("GS synced {text}")
                            }
                        }
                    };
                    let Balance { gold, coupons, diamond } = wallet;
                    self.send_to(
                        src,
                        PacketKind::LobbySyncResponse {
                            op,
                            target_id,
                            accepted,
                            gold,
                            coupons,
                            diamond,
                            message: msg,
                        },
                    );
                }
                PacketKind::ChatMessage {
                    channel,
                    sender_id,
                    sender_name,
                    text,
                } => {
                    let effective_id = self
                        .sessions
                        .get(&src)
                        .map(|(id, _)| *id)
                        .unwrap_or(sender_id);
                    if self.chat_log.len() >= 64 {
                        self.chat_log.remove(0);
                    }
                    self.chat_log.push((
                        channel,
                        effective_id,
                        sender_name.clone(),
                        text.clone(),
                    ));
                    let recipients: Vec<SocketAddr> = self.sessions.keys().copied().collect();
                    for peer in recipients {
                        self.send_to(
                            peer,
                            PacketKind::ChatMessage {
                                channel,
                                sender_id: effective_id,
                                sender_name: sender_name.clone(),
                                text: text.clone(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        self.tick = self.tick.wrapping_add(1);
    }
}

/// How long an unanswered wallet request waits before it is sent again. [designed]
const WALLET_RETRY: Duration = Duration::from_secs(1);
/// How long it waits before the server counts as gone. [designed]
const WALLET_PATIENCE: Duration = Duration::from_secs(5);
/// How often a client that is not signed in says Hello. [designed]
const HELLO_EVERY: Duration = Duration::from_secs(5);
/// How long an unanswered ask to join waits before it is sent again. [designed]
const HANDOFF_RETRY: Duration = Duration::from_secs(1);
/// How long it is asked for before the player is told. [designed]
const HANDOFF_PATIENCE: Duration = Duration::from_secs(10);
/// The server does not know the sender, so it cannot tell whose money or join is meant.
const UNKNOWN_SESSION: &str = "unknown_session";

/// A join the player asked for and has no ticket for yet.
struct PendingHandoff {
    bs_id: u32,
    request: PacketKind,
    /// `None` while there is no sign-in to send it under.
    sent: Option<Instant>,
    asked: Instant,
}

/// A wallet request the server has not answered. It keeps its number, so that
/// sending it again cannot do it twice.
struct PendingWallet {
    seq: u64,
    account: String,
    server_id: u32,
    /// The `text` it is sent with every time.
    text: String,
    sent: Instant,
    /// When it was first sent in this sign-in.
    asked: Instant,
    request: WalletRequest,
}

/// Client-side `Client2Gs` UDP connection for GlobalServer Lobby, Directory, and Handoff RPCs.
#[derive(Resource)]
pub struct Client2Gs {
    socket: Option<UdpSocket>,
    pub gs_addr: Option<SocketAddr>,
    pub gs_server_id: u32,
    pub gs_server_name: String,
    pub connected: bool,
    pub player_id: u16,
    next_seq: u32,
    pub last_ping_ms: u32,
    pub status_text: String,
    pub bs_directory_page: Vec<BsServerInfoDto>,
    pub bs_directory_rev: u32,
    pub bs_page: u16,
    pub bs_page_max: u16,
    pub bs_filter_region: u8,
    pub bs_filter_mode: u8,
    pub bs_filter_war_type: u8,
    pub bs_filter_competition: bool,
    pub bs_filter_search: String,
    pub pending_handoff: Option<GsToBsHandoffDto>,
    pub last_handoff: Option<GsToBsHandoffDto>,
    asked_handoff: Option<PendingHandoff>,
    /// A join went unanswered; the war panel tells the player and clears it.
    pub handoff_unanswered: bool,
    pub recent_chat: Vec<(u8, u16, String, String)>,
    pub last_lobby_sync_msg: String,
    pub last_lobby_response: Option<(u8, i32, bool, String)>,
    /// The account the last Hello signed in.
    pub account: String,
    /// Asked and not yet answered. It outlives the connection.
    pending_wallet: Vec<PendingWallet>,
    last_wallet_seq: u64,
    /// Answers waiting for `ui::wallet` to take them over.
    pub wallet_replies: Vec<WalletReply>,
    /// Whether this connection has brought the server's balance once.
    pub wallet_synced: bool,
    /// A request went unanswered; `ui::wallet` tells the player and clears it.
    pub wallet_unanswered: bool,
    pub rejected_reason: Option<String>,
    pending_dir_on_welcome: bool,
    /// The client version and language of the last Hello.
    hello: Option<(String, i32)>,
    hello_sent: Option<Instant>,
}

impl Default for Client2Gs {
    fn default() -> Self {
        Self {
            socket: None,
            gs_addr: None,
            gs_server_id: 0,
            gs_server_name: String::new(),
            connected: false,
            player_id: 0,
            next_seq: 1,
            last_ping_ms: 0,
            status_text: "GS Disconnected".to_owned(),
            bs_directory_page: Vec::new(),
            bs_directory_rev: 0,
            bs_page: 1,
            bs_page_max: 1,
            bs_filter_region: 0,
            bs_filter_mode: 0,
            bs_filter_war_type: 0,
            bs_filter_competition: false,
            bs_filter_search: String::new(),
            pending_handoff: None,
            last_handoff: None,
            asked_handoff: None,
            handoff_unanswered: false,
            recent_chat: Vec::new(),
            last_lobby_sync_msg: String::new(),
            last_lobby_response: None,
            account: String::new(),
            pending_wallet: Vec::new(),
            last_wallet_seq: 0,
            wallet_replies: Vec::new(),
            wallet_synced: false,
            wallet_unanswered: false,
            rejected_reason: None,
            pending_dir_on_welcome: false,
            hello: None,
            hello_sent: None,
        }
    }
}

impl Client2Gs {
    /// Connects client UDP socket to `gs_entry`. When `gs_entry` targets loopback and
    /// `BEVY_EXTERNAL_GS` is unset, starts a real [`GlobalServerHandle`] UDP resource locally.
    pub fn connect_to_gs(
        &mut self,
        commands: &mut Commands,
        gs_entry: &ServerEntry,
        configs: &GameConfigs,
        client_version: &str,
        account_name: &str,
        desired_lang: i32,
    ) -> Result<(), String> {
        let account_name = account_name.trim();
        if (self.connected || self.socket.is_some()) && self.gs_server_id == gs_entry.id {
            // The same server under another account: sign in again on this socket.
            if self.account != account_name {
                self.account = account_name.to_owned();
                self.connected = false;
                self.forget_wallet();
                self.hello = Some((client_version.to_owned(), desired_lang));
                self.send_hello();
            }
            return Ok(());
        }
        self.disconnect();
        let target_addr = if gs_entry.is_loopback_host()
            && std::env::var_os("BEVY_EXTERNAL_GS").is_none()
        {
            #[cfg(not(test))]
            {
                let preferred = format!("{}:{}", gs_entry.gate_url, gs_entry.port);
                if let Ok(mut gs) = GlobalServerHandle::bind(
                    &preferred,
                    gs_entry.id,
                    gs_entry.name.clone(),
                    configs,
                    DEFAULT_BS_PORT,
                ) {
                    // This process is the player's own server.
                    gs.book.allow_gm = true;
                    let addr = gs.local_addr;
                    commands.insert_resource(gs);
                    addr
                } else {
                    commands.remove_resource::<GlobalServerHandle>();
                    preferred
                        .to_socket_addrs()
                        .map_err(|e| format!("Failed resolving GS {preferred}: {e}"))?
                        .next()
                        .ok_or_else(|| format!("No socket address resolved for GS {preferred}"))?
                }
            }
            #[cfg(test)]
            {
                let gs = GlobalServerHandle::bind_for_server(gs_entry, configs, DEFAULT_BS_PORT)?;
                let addr = gs.local_addr;
                commands.insert_resource(gs);
                addr
            }
        } else {
            let host_port = format!("{}:{}", gs_entry.gate_url, gs_entry.port);
            host_port
                .to_socket_addrs()
                .map_err(|e| format!("Failed resolving GS {host_port}: {e}"))?
                .next()
                .ok_or_else(|| format!("No socket address resolved for GS {host_port}"))?
        };
        let bind_addr = if target_addr.ip().is_loopback() {
            "127.0.0.1:0"
        } else {
            "0.0.0.0:0"
        };
        let socket =
            UdpSocket::bind(bind_addr).map_err(|e| format!("GS client UDP bind failed: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("GS client set_nonblocking failed: {e}"))?;
        self.socket = Some(socket);
        self.gs_addr = Some(target_addr);
        self.gs_server_id = gs_entry.id;
        self.gs_server_name = gs_entry.name.clone();
        self.status_text = format!("Connecting GS {} ({target_addr})...", gs_entry.name);
        self.rejected_reason = None;
        self.pending_dir_on_welcome = true;
        self.account = account_name.to_owned();

        self.hello = Some((client_version.to_owned(), desired_lang));
        self.send_hello();
        self.request_bs_directory(
            self.bs_filter_region,
            self.bs_filter_mode,
            self.bs_filter_war_type,
            self.bs_filter_competition,
            self.bs_page.max(1),
            &self.bs_filter_search.clone(),
        );
        Ok(())
    }

    /// Connects directly to a standalone/external [`GlobalServerHandle`] UDP socket address (for tests/CLI).
    #[allow(dead_code)]
    pub fn connect_direct_addr(
        &mut self,
        addr: SocketAddr,
        server_id: u32,
        server_name: String,
        client_version: &str,
        account_name: &str,
        desired_lang: i32,
    ) -> Result<(), String> {
        self.disconnect();
        let bind_addr = if addr.ip().is_loopback() {
            "127.0.0.1:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = UdpSocket::bind(bind_addr).map_err(|e| format!("Client2Gs bind: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("Client2Gs nonblocking: {e}"))?;
        self.socket = Some(socket);
        self.gs_addr = Some(addr);
        self.gs_server_id = server_id;
        self.gs_server_name = server_name;
        self.status_text = format!("Connecting GS {addr}...");
        self.pending_dir_on_welcome = true;
        self.account = account_name.to_owned();
        self.hello = Some((client_version.to_owned(), desired_lang));
        self.send_hello();
        Ok(())
    }

    pub fn disconnect(&mut self) {
        if self.connected {
            self.send_kind(PacketKind::Disconnect);
        }
        self.socket = None;
        self.gs_addr = None;
        self.connected = false;
        self.player_id = 0;
        // `handoff_unanswered` stays: a new connection is made before the panel reads it.
        self.asked_handoff = None;
        self.pending_handoff = None;
        self.forget_wallet();
        self.wallet_unanswered = false;
        self.hello = None;
        self.hello_sent = None;
        self.status_text = "GS Disconnected".to_owned();
    }

    /// Signs the account in, again if the server forgot it.
    fn send_hello(&mut self) {
        let Some((client_version, desired_lang)) = self.hello.clone() else {
            return;
        };
        self.hello_sent = Some(Instant::now());
        self.send_kind(PacketKind::Hello {
            client_version,
            account_name: self.account.clone(),
            desired_lang,
        });
    }

    /// The server is gone or has forgotten this client: ask to be let in again.
    fn lose_session(&mut self) {
        self.connected = false;
        self.wallet_synced = false;
        self.status_text = "GS signing in again...".to_owned();
        self.send_hello();
    }

    pub fn send_kind(&mut self, kind: PacketKind) {
        let Some(sock) = &self.socket else {
            return;
        };
        let Some(addr) = self.gs_addr else {
            return;
        };
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let bytes = encode_packet(&PacketEnvelope { seq, kind });
        let _ = sock.send_to(&bytes, addr);
    }

    pub fn request_bs_directory(
        &mut self,
        region_id: u8,
        mode: u8,
        war_type: u8,
        competition: bool,
        page: u16,
        search: &str,
    ) {
        self.bs_filter_region = region_id;
        self.bs_filter_mode = mode;
        self.bs_filter_war_type = war_type;
        self.bs_filter_competition = competition;
        self.bs_page = page.max(1);
        self.bs_filter_search = search.to_owned();
        self.send_kind(PacketKind::RequestBsDirectory {
            region_id,
            mode,
            war_type,
            competition,
            page: self.bs_page,
            page_size: MAX_BS_PAGE_ITEMS as u8,
            search: search.to_owned(),
        });
    }

    pub fn request_bs_handoff(&mut self, bs_id: u32, profile: &PlayerProfileSave) {
        let role_name = if profile.role_name.trim().is_empty() {
            profile.account_name.clone()
        } else {
            profile.role_name.clone()
        };
        self.cancel_bs_handoff();
        let request = PacketKind::RequestBsHandoff {
            bs_id,
            role_name,
            sex_male: profile.sex_male,
            role_preset_id: profile.role_preset_id,
            talent_physique_lv: profile.lobby_meta.talent_physique_lv.min(255) as u8,
            talent_mental_lv: profile.lobby_meta.talent_mental_lv.min(255) as u8,
            unlocked_talent_count: profile.lobby_meta.unlocked_talent_ids.len().min(255) as u8,
            blueprint_count: profile.lobby_meta.saved_blueprints.len().min(255) as u8,
        };
        // Sent again until the ticket comes, and first once signed in: one datagram
        // may be lost, and a join asked before the Welcome would name no account.
        let sent = self.connected.then(|| {
            self.send_kind(request.clone());
            Instant::now()
        });
        self.asked_handoff = Some(PendingHandoff { bs_id, request, sent, asked: Instant::now() });
    }

    /// Gives up a join that was asked for; a ticket that still comes is not taken.
    pub fn cancel_bs_handoff(&mut self) {
        self.asked_handoff = None;
        self.pending_handoff = None;
        self.handoff_unanswered = false;
    }

    fn keep_asking_to_join(&mut self, signed_in: bool) {
        let Some(ask) = &self.asked_handoff else {
            return;
        };
        if ask.asked.elapsed() >= HANDOFF_PATIENCE {
            warn!("GlobalServer gave no ticket for BattleServer #{}", ask.bs_id);
            // The server may be gone, as when another game of this machine that held
            // its port was closed: the lobby connects again and may start its own.
            self.disconnect();
            self.handoff_unanswered = true;
        } else if self.connected
            && (signed_in || ask.sent.is_none_or(|sent| sent.elapsed() >= HANDOFF_RETRY))
        {
            let request = ask.request.clone();
            self.send_kind(request);
            if let Some(ask) = &mut self.asked_handoff {
                ask.sent = Some(Instant::now());
            }
        }
    }

    pub fn take_pending_bs_handoff(&mut self) -> Option<GsToBsHandoffDto> {
        let ticket = self.pending_handoff.take()?;
        self.last_handoff = Some(ticket.clone());
        Some(ticket)
    }

    pub fn default_bs_for_deploy(&self) -> Option<&BsServerInfoDto> {
        self.bs_directory_page
            .iter()
            .find(|b| b.mode == 1)
            .or_else(|| self.bs_directory_page.first())
    }

    /// Drops what was answered for the last sign-in. What was not answered stays.
    fn forget_wallet(&mut self) {
        self.wallet_replies.clear();
        self.wallet_synced = false;
    }

    /// Whether the server can be asked about `profile`'s money: connected,
    /// signed in as its account, and the server of its role.
    pub fn serves(&self, profile: &PlayerProfileSave) -> bool {
        self.connected
            && self.account == profile.account_name
            && profile
                .active_role_key
                .as_ref()
                .is_none_or(|key| key.server_id == self.gs_server_id)
    }

    /// Whether `pending` was asked by the account and server signed in now.
    fn is_own(&self, pending: &PendingWallet) -> bool {
        pending.account == self.account && pending.server_id == self.gs_server_id
    }

    /// Sends again what of this sign-in has waited for `age` or longer.
    fn send_pending(&mut self, age: Duration) {
        let mut due = Vec::new();
        for i in 0..self.pending_wallet.len() {
            let pending = &self.pending_wallet[i];
            if !self.is_own(pending) || pending.sent.elapsed() < age {
                continue;
            }
            let request = &pending.request;
            due.push((request.op, request.target_id, request.param, pending.text.clone()));
            self.pending_wallet[i].sent = Instant::now();
        }
        for (op, target_id, param, text) in due {
            self.send_lobby_op(op, target_id, param, &text);
        }
    }

    /// Asks the server to move money. Nothing of `profile` changes until the
    /// answer; `false` means there is no server to ask.
    pub fn request_wallet(&mut self, profile: &PlayerProfileSave, request: WalletRequest) -> bool {
        if !self.serves(profile) {
            return false;
        }
        // Of several GM balances only the last one may still arrive.
        if request.op == LOBBY_OP_GM_SET_WALLET {
            let (account, server_id) = (self.account.clone(), self.gs_server_id);
            self.pending_wallet.retain(|p| {
                p.request.op != request.op || p.account != account || p.server_id != server_id
            });
        }
        // It is already on its way, and is sent again until it is answered.
        if self
            .pending_wallet
            .iter()
            .any(|p| self.is_own(p) && p.request.repeats(&request))
        {
            return true;
        }
        // From the clock, so that a restart does not use a number again.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_micros() as u64);
        let seq = now.max(self.last_wallet_seq + 1);
        self.last_wallet_seq = seq;
        let text = request_text(Balance::of(profile), seq);
        self.send_lobby_op(request.op, request.target_id, request.param, &text);
        self.pending_wallet.push(PendingWallet {
            seq,
            account: self.account.clone(),
            server_id: self.gs_server_id,
            text,
            sent: Instant::now(),
            asked: Instant::now(),
            request,
        });
        true
    }

    /// A connection without a socket, for tests that play the server.
    #[cfg(test)]
    pub(crate) fn connected_as(account: &str) -> Self {
        Self {
            connected: true,
            account: account.to_owned(),
            ..Self::default()
        }
    }

    /// What waits for an answer, for tests that play the server.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> Vec<WalletRequest> {
        self.pending_wallet.iter().map(|p| p.request.clone()).collect()
    }

    /// Throws away what has arrived, as a lossy network would.
    #[cfg(test)]
    pub(crate) fn drop_incoming(&mut self) {
        let mut buf = [0u8; 2048];
        if let Some(socket) = &self.socket {
            while socket.recv_from(&mut buf).is_ok() {}
        }
    }

    /// Lets `by` pass for what waits for an answer.
    #[cfg(test)]
    pub(crate) fn age_pending(&mut self, by: Duration) {
        let back = |at: Instant| at.checked_sub(by).unwrap_or(at);
        for pending in &mut self.pending_wallet {
            pending.sent = back(pending.sent);
            pending.asked = back(pending.asked);
        }
        self.hello_sent = self.hello_sent.map(back);
        if let Some(ask) = &mut self.asked_handoff {
            ask.sent = ask.sent.map(back);
            ask.asked = back(ask.asked);
        }
    }

    /// Takes the server's answer to a wallet request, if one asked for it.
    pub(crate) fn answer_wallet(
        &mut self,
        op: u8,
        target_id: i32,
        accepted: bool,
        balance: Balance,
        message: String,
    ) {
        let (seq, message) = split_reply(&message);
        // A second answer to a number already answered finds nothing here.
        let Some(at) = self.pending_wallet.iter().position(|p| {
            self.is_own(p)
                && p.request.op == op
                && p.request.target_id == target_id
                && seq.is_none_or(|seq| seq == p.seq)
        }) else {
            return;
        };
        let request = self.pending_wallet.remove(at).request;
        self.wallet_synced |= op == LOBBY_OP_SYNC_WALLET;
        self.wallet_replies.push(WalletReply {
            request,
            accepted,
            balance,
            message: message.to_owned(),
        });
    }

    pub fn send_lobby_op(&mut self, op: u8, target_id: i32, param: i32, text: &str) {
        self.send_kind(PacketKind::LobbySyncRequest {
            op,
            target_id,
            param,
            text: text.chars().take(96).collect(),
        });
    }

    pub fn send_chat(&mut self, channel: u8, sender_name: &str, text: &str) {
        let truncated: String = text.chars().take(120).collect();
        self.send_kind(PacketKind::ChatMessage {
            channel,
            sender_id: self.player_id,
            sender_name: sender_name.to_owned(),
            text: truncated,
        });
    }

    pub fn poll_receive(&mut self) {
        let Some(sock) = &self.socket else {
            return;
        };
        let mut received = Vec::new();
        let mut buf = [0u8; 2048];
        while let Ok((len, _)) = sock.recv_from(&mut buf) {
            if let Ok(env) = decode_packet(&buf[..len]) {
                received.push(env);
            }
        }
        let mut send_initial_dir = false;
        let mut signed_in = false;
        for env in received {
            match env.kind {
                PacketKind::Welcome {
                    player_id,
                    server_name,
                    ..
                } => {
                    self.connected = true;
                    signed_in = true;
                    self.player_id = player_id;
                    self.gs_server_name = server_name.clone();
                    self.status_text = format!("GS Connected: {server_name}");
                    if self.pending_dir_on_welcome {
                        self.pending_dir_on_welcome = false;
                        send_initial_dir = true;
                    }
                }
                PacketKind::Reject { reason } if reason == UNKNOWN_SESSION => {
                    // One Hello for however many requests were turned away.
                    if self.connected {
                        self.lose_session();
                    }
                }
                PacketKind::Reject { reason } => {
                    self.status_text = format!("GS Rejected: {reason}");
                    self.rejected_reason = Some(reason);
                }
                PacketKind::Pong { .. } => {
                    self.last_ping_ms = 12;
                }
                PacketKind::BsDirectoryPage {
                    page,
                    page_max,
                    servers,
                    ..
                } => {
                    self.bs_page = page.max(1);
                    self.bs_page_max = page_max.max(1);
                    self.bs_directory_page = servers;
                    self.bs_directory_rev = self.bs_directory_rev.wrapping_add(1).max(1);
                }
                // One ticket for one ask: a second answer to a repeated ask, or one
                // given up, would start a battle the player did not ask for.
                PacketKind::BsHandoffTicket(dto)
                    if self.asked_handoff.as_ref().is_some_and(|ask| ask.bs_id == dto.bs_id) =>
                {
                    self.asked_handoff = None;
                    self.status_text = format!("BS Handoff #{} -> BS {}", dto.ticket_id, dto.bs_id);
                    self.pending_handoff = Some(dto);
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
                    let balance = Balance { gold, coupons, diamond };
                    self.answer_wallet(op, target_id, accepted, balance, message.clone());
                    let message = if is_wallet_op(op) {
                        split_reply(&message).1.to_owned()
                    } else {
                        message
                    };
                    self.last_lobby_sync_msg = message.clone();
                    self.last_lobby_response = Some((op, target_id, accepted, message));
                }
                PacketKind::ChatMessage {
                    channel,
                    sender_id,
                    sender_name,
                    text,
                } => {
                    self.recent_chat
                        .push((channel, sender_id, sender_name, text));
                    if self.recent_chat.len() > 24 {
                        self.recent_chat.remove(0);
                    }
                }
                _ => {}
            }
        }
        if send_initial_dir && self.bs_directory_rev == 0 {
            self.request_bs_directory(
                self.bs_filter_region,
                self.bs_filter_mode,
                self.bs_filter_war_type,
                self.bs_filter_competition,
                self.bs_page.max(1),
                &self.bs_filter_search.clone(),
            );
        }
        self.keep_session(signed_in);
    }

    /// Sends again what waits, and notices a server that stopped answering.
    fn keep_session(&mut self, signed_in: bool) {
        self.keep_asking_to_join(signed_in);
        if !self.connected {
            if self.hello_sent.is_some_and(|sent| sent.elapsed() >= HELLO_EVERY) {
                self.send_hello();
            }
            return;
        }
        if signed_in {
            // Everything that waits goes out again, and waits from now.
            for pending in &mut self.pending_wallet {
                pending.asked = Instant::now();
            }
            self.send_pending(Duration::ZERO);
        } else if self
            .pending_wallet
            .iter()
            .any(|p| self.is_own(p) && p.asked.elapsed() >= WALLET_PATIENCE)
        {
            self.wallet_unanswered = true;
            self.lose_session();
        } else {
            self.send_pending(WALLET_RETRY);
        }
    }
}

/// Synchronizes APK `ServerMgr` with loaded `GameConfigs` and keeps `Client2Gs` connected on GS states.
pub fn sync_server_mgr_system(
    configs: Res<GameConfigs>,
    prefs: Res<crate::config::PlayerSessionPrefs>,
    l10n: Res<LocalizationDb>,
    state: Res<State<AppState>>,
    mut mgr: ResMut<ServerMgr>,
    mut commands: Commands,
    mut client_gs: ResMut<Client2Gs>,
) {
    mgr.sync_from_configs(&configs, prefs.selected_server_idx);
    let in_lobby = matches!(*state.get(), AppState::MainLobby | AppState::WarChoice);
    if (in_lobby || *state.get() == AppState::LoginLobby)
        && let Some(gs) = mgr
            .get_current_server_cfg()
            .cloned()
            .or_else(|| mgr.servers.first().cloned())
        // On the login screen the account is still being typed.
        && (client_gs.socket.is_none()
            || client_gs.gs_server_id != gs.id
            || (in_lobby && client_gs.account != prefs.account_name.trim()))
    {
        let ver = if configs.version.str_v.is_empty() {
            "3.14.0.0"
        } else {
            configs.version.str_v.as_str()
        };
        let _ = client_gs.connect_to_gs(
            &mut commands,
            &gs,
            &configs,
            ver,
            &prefs.account_name,
            l10n.selected_lang_index,
        );
    }
}

/// Steps the in-process authoritative [`GlobalServerHandle`] UDP socket each `FixedUpdate`.
pub fn step_global_server_system(gs: Option<ResMut<GlobalServerHandle>>) {
    if let Some(mut handle) = gs {
        handle.poll_and_step();
    }
}

/// Polls incoming packets on [`Client2Gs`] each `FixedUpdate`.
pub fn poll_client_gs_system(mut client_gs: ResMut<Client2Gs>) {
    client_gs.poll_receive();
}

pub(crate) fn build_headless_gs_app(gs: GlobalServerHandle) -> App {
    let mut app = App::new();
    app.add_plugins(
        MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_millis(20))),
    )
    .insert_resource(gs)
    .add_systems(Update, step_global_server_system);
    app
}

/// Standalone headless GlobalServer loop (`--run-gs 0.0.0.0:9211`).
pub fn run_headless_gs(bind_addr: &str, configs: &GameConfigs) -> Result<(), String> {
    let gs_entry = configs.server_list.servers.first();
    let server_id = gs_entry.map_or(167, |s| s.id);
    let server_name = gs_entry
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "Lite_review".to_owned());
    let gs = GlobalServerHandle::bind(bind_addr, server_id, server_name, configs, DEFAULT_BS_PORT)?;
    eprintln!(
        "[GS] GlobalServer listening on {} (BS catalog entries: {})",
        gs.local_addr,
        gs.bs_catalog.len()
    );
    info!(
        "GlobalServer listening on {} (BS catalog entries: {})",
        gs.local_addr,
        gs.bs_catalog.len()
    );
    let mut app = build_headless_gs_app(gs);
    app.run();
    let _ = Instant::now();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ServerModeType, ServerStatus, load_small_configs_from_dir, resolve_assets_root};
    use crate::net::protocol::LOBBY_OP_SHOP_BUY;
    use crate::store_mgr::StoreMgr;
    use crate::world_physics::BEGINNER_ISLAND_MAP_ID;

    #[test]
    fn bs_catalog_covers_all_official_and_community_modes() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let catalog = build_bs_catalog(&configs, DEFAULT_BS_PORT);
        assert!(
            catalog.len() >= 16,
            "expected multi-region/multi-mode BS catalog, got {}",
            catalog.len()
        );
        for mode_id in [1u8, 2, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 18] {
            assert!(
                catalog.iter().any(|b| b.mode == mode_id),
                "missing mode {mode_id} in BS catalog"
            );
        }
        assert!(catalog.iter().all(|b| b.map_id > 0 && !b.name.is_empty()));
    }

    #[test]
    fn battle_mode_rules_apply_pve_frenzy_firepower_and_base() {
        let pve = BattleModeRules::from_mode(2, None);
        assert!(!pve.pvp_enabled);
        assert!(!pve.raid_enabled);
        assert_eq!(pve.gather_multiplier, 2);

        let frenzy = BattleModeRules::from_mode(6, None);
        assert!(frenzy.pvp_enabled);
        assert!(frenzy.raid_enabled);
        assert_eq!(frenzy.gather_multiplier, 3);

        let firepower = BattleModeRules::from_mode(15, None);
        assert_eq!(firepower.craft_mode, CraftMode::Firepower);
        assert_eq!(firepower.gather_multiplier, 5);

        let base = BattleModeRules::from_mode(9, None);
        assert!(base.is_base_mode);
        assert!(!base.raid_enabled);

        let nostalgia = BattleModeRules::from_mode(18, None);
        assert_eq!(nostalgia.craft_mode, CraftMode::Nostalgia);
    }

    #[test]
    fn gs_realm_filter_rejects_bs_packets_and_serves_directory_and_handoff() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let srv = configs
            .server_list
            .servers
            .first()
            .cloned()
            .unwrap_or(ServerEntry {
                id: 167,
                mode: ServerModeType::Building,
                name: "Lite_review".to_owned(),
                gate_url: "127.0.0.1".to_owned(),
                port: 0,
                status: ServerStatus::Recommended,
                shenhe: 1,
            });
        let mut gs = GlobalServerHandle::bind_for_server(&srv, &configs, 7777).expect("bind gs");
        let gs_addr = gs.local_addr;

        // Raw BS-only packets sent to GS must trigger ServerRealm::Gs rejection!
        let attacker = UdpSocket::bind("127.0.0.1:0").unwrap();
        attacker.set_nonblocking(true).unwrap();
        let bad_packets = [
            PacketKind::InputCmd {
                tick: 1,
                move_xz: [1.0, 0.0],
                yaw: 0.0,
                buttons: 0,
                held_item_id: 0,
            },
            PacketKind::WorldOp {
                op: 1,
                target_id: 2,
                param_a: 0,
                param_b: 0,
                arg: 0,
                pos: [0.0; 3],
            },
            PacketKind::BsSessionLogin(GsToBsHandoffDto {
                ticket_id: 1,
                bs_id: 101,
                game_mode: 1,
                map_id: 1,
                region_id: 1,
                account_name: "Test".into(),
                role_name: "Test".into(),
                sex_male: true,
                role_preset_id: 1,
                talent_physique_lv: 1,
                talent_mental_lv: 1,
                unlocked_talent_count: 0,
                blueprint_count: 0,
                bs_ip: "127.0.0.1".into(),
                bs_port: 7777,
            }),
        ];
        for (i, kind) in bad_packets.into_iter().enumerate() {
            let bytes = encode_packet(&PacketEnvelope {
                seq: i as u32 + 1,
                kind,
            });
            attacker.send_to(&bytes, gs_addr).unwrap();
        }
        gs.poll_and_step();
        assert_eq!(gs.rejected_realm_packets, 3);
        let mut rbuf = [0u8; 512];
        let (n, _) = attacker.recv_from(&mut rbuf).unwrap();
        assert_eq!(
            decode_packet(&rbuf[..n]).unwrap().kind,
            PacketKind::Reject {
                reason: "realm_filter_gs_only".to_owned()
            }
        );

        // Legitimate Client2Gs handshake + mode 6 directory query + handoff ticket.
        let mut client = Client2Gs::default();
        client
            .connect_direct_addr(
                gs_addr,
                srv.id,
                srv.name.clone(),
                "1.1.0",
                "Andlua",
                1,
            )
            .unwrap();
        for _ in 0..4 {
            gs.poll_and_step();
            client.poll_receive();
        }
        assert!(client.connected);
        assert_eq!(client.gs_server_name, srv.name);

        client.request_bs_directory(0, 6, 0, false, 1, "");
        for _ in 0..4 {
            gs.poll_and_step();
            client.poll_receive();
        }
        assert!(!client.bs_directory_page.is_empty());
        assert!(client.bs_directory_page.iter().all(|b| b.mode == 6));

        let target_bs = client.bs_directory_page[0].bs_id;
        let mut profile = PlayerProfileSave {
            role_name: "Sniper_UA".to_owned(),
            ..Default::default()
        };
        profile.lobby_meta.talent_physique_lv = 4;
        profile.lobby_meta.unlocked_talent_ids = vec![10, 20, 30];
        client.request_bs_handoff(target_bs, &profile);
        for _ in 0..4 {
            gs.poll_and_step();
            client.poll_receive();
        }
        let ticket = client.take_pending_bs_handoff().expect("BS handoff ticket");
        assert_eq!(ticket.bs_id, target_bs);
        assert_eq!(ticket.game_mode, 6);
        assert_eq!(ticket.role_name, "Sniper_UA");
        assert_eq!(ticket.talent_physique_lv, 4);
        assert_eq!(ticket.unlocked_talent_count, 3);
    }

    /// The equipped depot item is the account's: no ticket names it, and the
    /// battle server builds the bag it would build without one.
    #[test]
    fn the_handoff_carries_no_depot_item_id() {
        const PASS_BOX: i32 = 31101;
        let (mut server, mut client, mut profile, _) = wallet_pair();
        profile.lobby_store_items.push(crate::config::LobbyStoreItemSave {
            instance_id: 77,
            item_id: PASS_BOX,
            count: 1,
        });
        profile.lobby_equipped_instance_id = Some(77);
        client.request_bs_handoff(101, &profile);
        exchange(&mut server, &mut client);
        let ticket = client.take_pending_bs_handoff().expect("BS handoff ticket");

        for kind in [
            PacketKind::BsHandoffTicket(ticket.clone()),
            PacketKind::BsSessionLogin(ticket.clone()),
        ] {
            let bytes = encode_packet(&PacketEnvelope { seq: 1, kind });
            assert!(!bytes.windows(4).any(|word| word == PASS_BOX.to_le_bytes()));
        }

        let mut battle = crate::net::transport::ServerWorld::new("Handoff test");
        let address = "127.0.0.1:31043".parse().unwrap();
        battle.apply_bs_handoff(address, ticket);
        let player = &battle.players[&battle.addr_to_id[&address]];
        assert_eq!(player.inventory, crate::sim::initial_inventory(&battle.craft_catalog));
    }

    /// A server and a client signed in, and a lobby offer paid in gold.
    fn wallet_pair() -> (GlobalServerHandle, Client2Gs, PlayerProfileSave, (i32, u32)) {
        let configs = crate::config::load_small_configs_for_tests();
        let offer = configs
            .shop_cfgs
            .iter()
            .filter_map(|s| Some((s.shop_id, StoreMgr::offer_price(s.shop_id, &configs)?)))
            .filter(|(_, offer)| offer.money_type == 1 && offer.limit >= 2)
            .min_by_key(|(id, _)| *id)
            .map(|(id, offer)| (id, u32::try_from(offer.unit_price).unwrap()))
            .expect("a gold offer");
        let mut server =
            GlobalServerHandle::bind("127.0.0.1:0", 1, "GS".to_owned(), &configs, 7777)
                .expect("bind");
        let profile = PlayerProfileSave { gold: 1_000_000, ..default() };
        let mut client = Client2Gs::default();
        sign_in(&mut client, server.local_addr, &profile.account_name);
        exchange(&mut server, &mut client);
        assert!(client.connected);
        (server, client, profile, offer)
    }

    fn sign_in(client: &mut Client2Gs, addr: SocketAddr, account: &str) {
        client
            .connect_direct_addr(addr, 1, "GS".to_owned(), "3.14.0.0", account, 0)
            .expect("connect");
    }

    /// Loopback packets arrive at once, so a few rounds settle everything.
    fn exchange(server: &mut GlobalServerHandle, client: &mut Client2Gs) {
        for _ in 0..4 {
            server.poll_and_step();
            client.poll_receive();
        }
    }

    #[test]
    fn a_lost_reply_is_asked_again_and_charged_once() {
        let (mut server, mut client, profile, (shop_id, price)) = wallet_pair();
        let buy = WalletRequest::new(LOBBY_OP_SHOP_BUY, shop_id, 1);
        assert!(client.request_wallet(&profile, buy.clone()));
        server.poll_and_step();
        client.drop_incoming();
        // A second click long after asks for nothing new.
        client.age_pending(Duration::from_secs(60));
        assert!(client.request_wallet(&profile, buy.clone()));
        assert_eq!(client.asked().len(), 1);
        exchange(&mut server, &mut client);
        assert_eq!(client.wallet_replies.len(), 1);
        let reply = client.wallet_replies.remove(0);
        assert!(reply.accepted, "{}", reply.message);
        assert!(!reply.message.starts_with('#'), "{}", reply.message);
        assert_eq!(reply.balance.gold, 1_000_000 - price);
        assert!(client.asked().is_empty());
        // Answered, so the next click is a purchase of its own.
        assert!(client.request_wallet(&profile, buy));
        exchange(&mut server, &mut client);
        assert_eq!(client.wallet_replies.len(), 1);
        assert_eq!(client.wallet_replies[0].balance.gold, 1_000_000 - 2 * price);
    }

    #[test]
    fn an_unanswered_request_is_kept_across_reconnects() {
        let (mut server, mut client, profile, (shop_id, price)) = wallet_pair();
        let addr = server.local_addr;
        assert!(client.request_wallet(&profile, WalletRequest::new(LOBBY_OP_SHOP_BUY, shop_id, 1)));
        // Another account signs in before the answer: it gets nothing of this.
        sign_in(&mut client, addr, "Other");
        exchange(&mut server, &mut client);
        assert!(client.connected && client.wallet_replies.is_empty());
        assert_eq!(client.asked().len(), 1);
        sign_in(&mut client, addr, &profile.account_name);
        exchange(&mut server, &mut client);
        assert_eq!(client.wallet_replies.len(), 1);
        assert!(client.asked().is_empty());
        assert_eq!(client.wallet_replies[0].balance.gold, 1_000_000 - price);
    }

    /// A server started again at the address of one that stopped.
    fn restart(addr: SocketAddr) -> GlobalServerHandle {
        let configs = crate::config::load_small_configs_for_tests();
        GlobalServerHandle::bind(&addr.to_string(), 1, "GS".to_owned(), &configs, 7777)
            .expect("bind again")
    }

    #[test]
    fn a_restarted_server_is_signed_in_to_again() {
        let (server, mut client, profile, (shop_id, price)) = wallet_pair();
        let addr = server.local_addr;
        drop(server);
        let mut server = restart(addr);
        assert!(client.request_wallet(&profile, WalletRequest::new(LOBBY_OP_SHOP_BUY, shop_id, 1)));
        exchange(&mut server, &mut client);
        assert!(client.connected && !client.wallet_unanswered);
        assert_eq!(client.wallet_replies.len(), 1);
        assert_eq!(client.wallet_replies[0].balance.gold, 1_000_000 - price);
    }

    #[test]
    fn a_join_is_asked_again_until_one_ticket_comes() {
        let (mut server, mut client, profile, _) = wallet_pair();
        client.request_bs_handoff(101, &profile);
        server.poll_and_step();
        client.drop_incoming();
        exchange(&mut server, &mut client);
        assert!(client.take_pending_bs_handoff().is_none());

        client.age_pending(HANDOFF_RETRY);
        client.poll_receive();
        // The server answers both this ask and one more.
        client.age_pending(HANDOFF_RETRY);
        client.poll_receive();
        exchange(&mut server, &mut client);
        assert_eq!(client.take_pending_bs_handoff().expect("ticket").bs_id, 101);
        exchange(&mut server, &mut client);
        assert!(client.take_pending_bs_handoff().is_none());
    }

    #[test]
    fn a_join_asked_of_a_restarted_server_still_names_the_account() {
        let (server, mut client, profile, _) = wallet_pair();
        let addr = server.local_addr;
        drop(server);
        let mut server = restart(addr);
        client.request_bs_handoff(101, &profile);
        exchange(&mut server, &mut client);
        let ticket = client.take_pending_bs_handoff().expect("ticket");
        assert_eq!(ticket.account_name, profile.account_name);
    }

    #[test]
    fn a_join_no_one_answers_is_given_up() {
        let (server, mut client, profile, _) = wallet_pair();
        let addr = server.local_addr;
        drop(server);
        client.request_bs_handoff(101, &profile);
        client.age_pending(HANDOFF_PATIENCE);
        client.poll_receive();
        // It signs in anew, which may start a server of its own.
        assert!(client.handoff_unanswered && !client.connected && client.socket.is_none());

        // A server that is back gets no ask of the one given up.
        let mut server = restart(addr);
        client
            .connect_direct_addr(addr, 1, "GS".to_owned(), "3.14.0.0", &profile.account_name, 0)
            .unwrap();
        exchange(&mut server, &mut client);
        // The panel has still to read that the join went unanswered.
        assert!(client.connected && client.handoff_unanswered);
        assert!(client.take_pending_bs_handoff().is_none());
    }

    #[test]
    fn a_silent_server_is_said_to_be_gone_until_it_is_back() {
        let (server, mut client, profile, (shop_id, price)) = wallet_pair();
        let addr = server.local_addr;
        drop(server);
        let buy = WalletRequest::new(LOBBY_OP_SHOP_BUY, shop_id, 1);
        assert!(client.request_wallet(&profile, buy.clone()));
        client.age_pending(WALLET_PATIENCE);
        client.poll_receive();
        assert!(!client.connected && client.wallet_unanswered);
        // Offline: nothing new is asked, and what was asked is kept.
        assert!(!client.request_wallet(&profile, buy));
        assert_eq!(client.asked().len(), 1);
        let mut server = restart(addr);
        client.age_pending(HELLO_EVERY);
        client.poll_receive();
        exchange(&mut server, &mut client);
        assert!(client.connected);
        assert_eq!(client.wallet_replies.len(), 1);
        assert_eq!(client.wallet_replies[0].balance.gold, 1_000_000 - price);
    }

    #[test]
    fn headless_gs_app_builds_and_steps_without_duplicate_plugin_panic() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let gs = GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Lite_review".to_owned(),
            &configs,
            DEFAULT_BS_PORT,
        )
        .expect("bind gs");
        let mut app = build_headless_gs_app(gs);
        app.update();
        let stepped = app.world().resource::<GlobalServerHandle>();
        assert!(stepped.tick >= 1);
    }

    #[test]
    fn mode_9_rooms_are_map_3_and_open_rooms_never() {
        let configs = crate::config::load_small_configs_for_tests();
        let catalog = build_bs_catalog(&configs, DEFAULT_BS_PORT);
        let (base, open): (Vec<_>, Vec<_>) = catalog.iter().partition(|room| room.mode == 9);
        assert!(base.len() > 1, "a base room in more than one region");
        assert!(base.iter().all(|room| (room.map_id, room.online_num, room.online_max) == (3, 1, 8)));
        assert!(open.iter().all(|room| room.map_id != 3 && room.map_id != 6), "{open:?}");
    }

    #[test]
    fn bs_catalog_showcases_all_configured_maps_and_routes_firepower_rooms() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let catalog = build_bs_catalog(&configs, DEFAULT_BS_PORT);
        assert!(!catalog.is_empty());
        assert!(
            catalog
                .iter()
                .all(|b| crate::world_physics::is_installed_playable_map(i32::from(b.map_id))),
            "every BS catalog room must reference an installed playable map"
        );
        let page1_maps: std::collections::HashSet<u8> =
            catalog.iter().take(MAX_BS_PAGE_ITEMS).map(|b| b.map_id).collect();
        assert!(catalog.iter().filter(|room| matches!(room.mode, 15 | 16)).all(|room| room.map_id == 4));
        for required_map in configs.battle_maps.iter().map(|map| map.id as u8).filter(|&id| i32::from(id) != BEGINNER_ISLAND_MAP_ID) {
            assert!(
                page1_maps.contains(&required_map),
                "WarChoice Page 1 must showcase map {required_map}, got {page1_maps:?}"
            );
        }
    }
}
