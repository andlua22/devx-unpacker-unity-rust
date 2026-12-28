//! Complete `ChatMgr` realm: all 8 Unity `ChatPanel` channels, ring buffers,
//! per-channel cooldowns & length checks, `ForbidTipsCfg` profanity/ban-word filtering,
//! `ChatBubbleCfg` styling, quick-chat & emoji helpers, `/gm` slash command parsing,
//! and GS/BS network chat synchronization.

use std::collections::{BTreeSet, VecDeque};

use bevy::prelude::*;

use crate::config::{GameConfigs, resolve_ui_icon_path};
use crate::net::gs::Client2Gs;
use crate::net::transport::NetClientState;

/// Maximum retained messages per channel matching original `ChatScMgr` limits.
pub const WORLD_CHANNEL_CAP: usize = 200;
pub const OTHER_CHANNEL_CAP: usize = 100;

/// Official quick-chat phrases and emojis supported by `ChatPanel`.
pub const QUICK_CHAT_PHRASES: &[&str] = &[
    "Squad check: ready to deploy!",
    "Need fuel or bandages at my position!",
    "Vehicle ready — hop in!",
    "Watch out, hostile boss nearby!",
    "GG! Returning to base.",
];

/// Emoji tokens corresponding to `emoji/emoji_0` .. `emoji/emoji_7`.
pub const CHAT_EMOJI_TOKENS: &[(&str, &str)] = &[
    ("[Smile]", "emoji/emoji_0"),
    ("[Salute]", "emoji/emoji_1"),
    ("[ThumbsUp]", "emoji/emoji_2"),
    ("[GG]", "emoji/emoji_3"),
    ("[Fire]", "emoji/emoji_4"),
    ("[Alert]", "emoji/emoji_5"),
    ("[Star]", "emoji/emoji_6"),
    ("[Crown]", "emoji/emoji_7"),
];

/// All 8 `ChatPanel` tabs mapped 1:1 to IL2CPP `ChatScMgr.Type2Tab`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChatChannel {
    #[default]
    World = 0,
    Private = 1,
    Team = 2,
    Legion = 3,
    TeamInvite = 4,
    BattleSession = 5,
    Firepower = 6,
    System = 7,
}

impl ChatChannel {
    pub const ALL: [Self; 8] = [
        Self::World,
        Self::Private,
        Self::Team,
        Self::Legion,
        Self::TeamInvite,
        Self::BattleSession,
        Self::Firepower,
        Self::System,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::World,
            1 => Self::Private,
            2 => Self::Team,
            3 => Self::Legion,
            4 => Self::TeamInvite,
            5 => Self::BattleSession,
            6 => Self::Firepower,
            7 => Self::System,
            _ => Self::World,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn toggle_node_name(self) -> &'static str {
        match self {
            Self::World => "ckb_world",
            Self::Private => "ckb_chat",
            Self::Team => "ckb_team",
            Self::Legion => "ckb_juntuan",
            Self::TeamInvite => "ckb_team_invite",
            Self::BattleSession => "ckb_zhanju",
            Self::Firepower => "ckb_firepower",
            Self::System => "ckb_system",
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Private => "Whisper",
            Self::Team => "Squad",
            Self::Legion => "Legion",
            Self::TeamInvite => "Invite",
            Self::BattleSession => "Match",
            Self::Firepower => "Firepower",
            Self::System => "System",
        }
    }

    pub fn cap(self) -> usize {
        if self == Self::World {
            WORLD_CHANNEL_CAP
        } else {
            OTHER_CHANNEL_CAP
        }
    }

    pub fn cooldown_secs(self) -> f32 {
        match self {
            Self::World => 5.0,
            Self::TeamInvite => 8.0,
            Self::BattleSession | Self::Firepower => 3.0,
            Self::Private | Self::Team | Self::Legion => 1.5,
            Self::System => 0.0,
        }
    }

    pub fn max_chars(horn_mode: u8) -> usize {
        if horn_mode > 0 { 100 } else { 60 }
    }

    /// Checks whether the player can post into this channel.
    pub fn can_player_send(
        self,
        has_legion: bool,
        has_private_target: bool,
    ) -> Result<(), &'static str> {
        match self {
            Self::System => Err("System channel is read-only."),
            Self::Legion if !has_legion => {
                Err("Join or create a Legion first to speak in Legion chat.")
            }
            Self::Private if !has_private_target => {
                Err("Select a player to whisper or switch to another channel.")
            }
            _ => Ok(()),
        }
    }
}

/// Structured chat item buffered per channel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub id: u64,
    pub channel: ChatChannel,
    pub sender_id: u16,
    pub sender_name: String,
    pub sender_head_icon: String,
    pub text: String,
    pub is_self: bool,
    pub bubble_id: i32,
    pub horn_kind: u8,
    pub timestamp_secs: f64,
}

/// Slash command parsed cleanly from chat input (`inp_chat`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatSlashCommand {
    ToggleGmPanel,
    ExecGm(String),
}

/// Reason a chat message was blocked before sending.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatSendError {
    Empty,
    ReadOnlyChannel(&'static str),
    TooLong { max: usize },
    Cooldown { remaining_secs: f32 },
    ForbiddenWord { str_id: i32, word: String },
}

impl ChatSendError {
    pub fn display_tip(&self) -> String {
        match self {
            Self::Empty => "Message cannot be empty.".to_owned(),
            Self::ReadOnlyChannel(msg) => (*msg).to_owned(),
            Self::TooLong { max } => format!("Message exceeds maximum length ({max} characters)."),
            Self::Cooldown { remaining_secs } => {
                format!("Speak too fast — wait {:.1}s.", remaining_secs.max(0.1))
            }
            Self::ForbiddenWord { word, .. } => {
                format!("Message contains prohibited content (`{word}`).")
            }
        }
    }
}

/// Validated outcome of submitting chat text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatSendAction {
    Slash(ChatSlashCommand),
    Broadcast {
        channel: ChatChannel,
        text: String,
        horn_kind: u8,
        bubble_id: i32,
    },
}

/// Resolved visual styling for a message bubble from `cfg.ChatBubbleCfg.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatBubbleStyle {
    pub bubble_id: i32,
    pub name: String,
    pub own_icon_asset: Option<String>,
    pub others_icon_asset: Option<String>,
    pub self_text_rgba: [f32; 4],
    pub other_text_rgba: [f32; 4],
}

/// Central chat manager driving `ChatPanel` and live GS/BS sync.
#[derive(Resource)]
pub struct ChatMgr {
    pub channels: [VecDeque<ChatMessage>; 8],
    pub unread_counts: [u32; 8],
    pub last_sent_at: [Option<f64>; 8],
    pub active_channel: ChatChannel,
    pub equipped_bubble_id: i32,
    pub owned_bubbles: BTreeSet<i32>,
    pub horn_mode: u8,
    pub emoji_drawer_open: bool,
    pub selected_player: Option<(u16, String)>,
    pub private_target: Option<(u16, String)>,
    pub blocked_ids: BTreeSet<u16>,
    pub synced_gs_count: usize,
    pub synced_bs_count: usize,
    pub next_msg_id: u64,
    pub last_now_secs: f64,
}

impl Default for ChatMgr {
    fn default() -> Self {
        let mut mgr = Self {
            channels: std::array::from_fn(|_| VecDeque::new()),
            unread_counts: [0; 8],
            last_sent_at: [None; 8],
            active_channel: ChatChannel::World,
            equipped_bubble_id: 100000,
            owned_bubbles: BTreeSet::from([100000, 100001, 100002]),
            horn_mode: 0,
            emoji_drawer_open: false,
            selected_player: None,
            private_target: None,
            blocked_ids: BTreeSet::new(),
            synced_gs_count: 0,
            synced_bs_count: 0,
            next_msg_id: 1,
            last_now_secs: 0.0,
        };
        mgr.seed_defaults();
        mgr
    }
}

impl ChatMgr {
    fn seed_defaults(&mut self) {
        self.push_internal(
            ChatChannel::System,
            0,
            "System",
            "Welcome to Last Day Rules: Pure Bevy Edition (100P UDP + GS).",
            false,
            100000,
            0,
            0.0,
            false,
        );
        self.push_internal(
            ChatChannel::World,
            101,
            "Scout_Bravo",
            "Helicopter pad south of Harbor is guarded — bring rockets!",
            false,
            100002,
            0,
            1.0,
            false,
        );
        self.push_internal(
            ChatChannel::TeamInvite,
            102,
            "Ranger_Kira",
            "[Squad Invite] Looking for 2 builders for Desert Oilrig run.",
            false,
            100000,
            0,
            2.0,
            false,
        );
        self.unread_counts = [0; 8];
    }

    /// Switches active tab and clears unread count for that tab.
    pub fn set_active_channel(&mut self, ch: ChatChannel) {
        self.active_channel = ch;
        self.unread_counts[ch.as_u8() as usize] = 0;
        self.selected_player = None;
    }

    pub fn messages_for(&self, ch: ChatChannel) -> &VecDeque<ChatMessage> {
        &self.channels[ch.as_u8() as usize]
    }

    #[allow(dead_code)]
    pub fn total_unread(&self) -> u32 {
        self.unread_counts.iter().copied().sum()
    }

    pub fn remaining_cooldown(&self, ch: ChatChannel, now_secs: f64) -> f32 {
        let cd = ch.cooldown_secs();
        if cd <= 0.0 {
            return 0.0;
        }
        let Some(last) = self.last_sent_at[ch.as_u8() as usize] else {
            return 0.0;
        };
        let elapsed = (now_secs - last).max(0.0) as f32;
        (cd - elapsed).max(0.0)
    }

    pub fn cycle_horn_mode(&mut self) -> u8 {
        self.horn_mode = (self.horn_mode + 1) % 3;
        self.horn_mode
    }

    pub fn cycle_bubble_skin(&mut self) -> i32 {
        let ids: Vec<i32> = self.owned_bubbles.iter().copied().collect();
        if ids.is_empty() {
            self.equipped_bubble_id = 100000;
            return 100000;
        }
        let pos = ids
            .iter()
            .position(|&id| id == self.equipped_bubble_id)
            .map(|i| (i + 1) % ids.len())
            .unwrap_or(0);
        self.equipped_bubble_id = ids[pos];
        self.equipped_bubble_id
    }

    /// Parses slash commands (`/gm`, `/additem ...`, `/gold ...`, `/spawnvehicle ...`, etc.).
    pub fn parse_slash_command(raw: &str) -> Option<ChatSlashCommand> {
        let trimmed = raw.trim();
        let rest = trimmed.strip_prefix('/')?.trim();
        if rest.is_empty() {
            return None;
        }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let head = parts.next().unwrap_or("").to_ascii_lowercase();
        let tail = parts.next().unwrap_or("").trim();
        if head == "gm" {
            if tail.is_empty() {
                return Some(ChatSlashCommand::ToggleGmPanel);
            }
            return Some(ChatSlashCommand::ExecGm(tail.to_owned()));
        }
        const KNOWN_CMDS: &[&str] = &[
            "additem",
            "additemregion",
            "gold",
            "diamond",
            "coupon",
            "talent",
            "drawall",
            "material",
            "allweapon",
            "allequip",
            "all_bullet",
            "all_part",
            "addonehour",
            "time",
            "god",
            "heal",
            "kill_self",
            "spawnvehicle",
            "spawnmonster",
            "reward",
            "alert",
            "buff",
            "fly",
        ];
        if KNOWN_CMDS.contains(&head.as_str()) {
            return Some(ChatSlashCommand::ExecGm(rest.to_owned()));
        }
        None
    }

    /// Validates input text against channel rules, cooldowns, length caps, and `ForbidTipsCfg`.
    pub fn validate_and_prepare_send(
        &mut self,
        raw: &str,
        now_secs: f64,
        has_legion: bool,
        configs: &GameConfigs,
    ) -> Result<ChatSendAction, ChatSendError> {
        if let Some(slash) = Self::parse_slash_command(raw) {
            return Ok(ChatSendAction::Slash(slash));
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ChatSendError::Empty);
        }
        self.active_channel
            .can_player_send(has_legion, self.private_target.is_some())
            .map_err(ChatSendError::ReadOnlyChannel)?;

        let remaining = self.remaining_cooldown(self.active_channel, now_secs);
        if remaining > 0.05 {
            return Err(ChatSendError::Cooldown {
                remaining_secs: remaining,
            });
        }

        let max_len = ChatChannel::max_chars(self.horn_mode);
        if trimmed.chars().count() > max_len {
            return Err(ChatSendError::TooLong { max: max_len });
        }

        if let Some((str_id, word)) = check_forbidden_words(trimmed, configs) {
            return Err(ChatSendError::ForbiddenWord { str_id, word });
        }

        Ok(ChatSendAction::Broadcast {
            channel: self.active_channel,
            text: trimmed.to_owned(),
            horn_kind: self.horn_mode,
            bubble_id: self.equipped_bubble_id,
        })
    }

    /// The line typed in battle, as it goes to the battle server. A command is the
    /// server's to read, so it passes as typed; other lines keep the battle
    /// channel's cooldown, length cap and word list.
    pub fn prepare_battle_line(
        &mut self,
        raw: &str,
        now_secs: f64,
        configs: &GameConfigs,
    ) -> Result<String, ChatSendError> {
        let line = raw.trim();
        if line.starts_with('/') {
            return Ok(line.to_owned());
        }
        let selected = std::mem::replace(&mut self.active_channel, ChatChannel::BattleSession);
        let checked = self.validate_and_prepare_send(line, now_secs, false, configs);
        self.active_channel = selected;
        checked?;
        self.last_sent_at[ChatChannel::BattleSession.as_u8() as usize] = Some(now_secs);
        Ok(line.to_owned())
    }

    /// Records a sent local message and updates cooldown timestamp.
    #[allow(clippy::too_many_arguments)]
    pub fn record_local_sent(
        &mut self,
        channel: ChatChannel,
        sender_id: u16,
        sender_name: &str,
        text: &str,
        horn_kind: u8,
        bubble_id: i32,
        now_secs: f64,
    ) {
        self.last_sent_at[channel.as_u8() as usize] = Some(now_secs);
        self.push_internal(
            channel,
            sender_id,
            sender_name,
            text,
            true,
            bubble_id,
            horn_kind,
            now_secs,
            false,
        );
    }

    /// Appends an incoming message, ignoring blocked senders.
    #[allow(clippy::too_many_arguments)]
    pub fn push_incoming(
        &mut self,
        channel: ChatChannel,
        sender_id: u16,
        sender_name: &str,
        text: &str,
        is_self: bool,
        now_secs: f64,
    ) {
        if !is_self && sender_id != 0 && self.blocked_ids.contains(&sender_id) {
            return;
        }
        let bubble = if is_self {
            self.equipped_bubble_id
        } else {
            100000
        };
        let increment_unread = !is_self && channel != self.active_channel;
        self.push_internal(
            channel,
            sender_id,
            sender_name,
            text,
            is_self,
            bubble,
            0,
            now_secs,
            increment_unread,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_internal(
        &mut self,
        channel: ChatChannel,
        sender_id: u16,
        sender_name: &str,
        text: &str,
        is_self: bool,
        bubble_id: i32,
        horn_kind: u8,
        timestamp_secs: f64,
        increment_unread: bool,
    ) {
        let idx = channel.as_u8() as usize;
        let cap = channel.cap();
        let buf = &mut self.channels[idx];
        while buf.len() >= cap {
            buf.pop_front();
        }
        let id = self.next_msg_id;
        self.next_msg_id = self.next_msg_id.saturating_add(1);
        let head = if sender_id == 0 {
            "head/head_1".to_owned()
        } else {
            format!("head/head_{}", (sender_id % 12) + 1)
        };
        buf.push_back(ChatMessage {
            id,
            channel,
            sender_id,
            sender_name: sender_name.to_owned(),
            sender_head_icon: head,
            text: text.to_owned(),
            is_self,
            bubble_id,
            horn_kind,
            timestamp_secs,
        });
        if increment_unread {
            self.unread_counts[idx] = self.unread_counts[idx].saturating_add(1);
        }
    }

    /// Resolves `cfg.ChatBubbleCfg` styling with fallback to default `100000`.
    pub fn resolve_bubble_style(bubble_id: i32, configs: &GameConfigs) -> ChatBubbleStyle {
        let entry = configs
            .chat_bubble_cfgs
            .iter()
            .find(|b| b.id == bubble_id)
            .or_else(|| configs.chat_bubble_cfgs.iter().find(|b| b.id == 100000));
        if let Some(b) = entry {
            ChatBubbleStyle {
                bubble_id: b.id,
                name: b.name.clone(),
                own_icon_asset: resolve_ui_icon_path(&b.own_icon),
                others_icon_asset: resolve_ui_icon_path(&b.others_icon),
                self_text_rgba: parse_hex_rgba(&b.self_text_color, [1.0, 1.0, 1.0, 1.0]),
                other_text_rgba: parse_hex_rgba(&b.other_text_color, [0.08, 0.08, 0.08, 1.0]),
            }
        } else {
            ChatBubbleStyle {
                bubble_id: 100000,
                name: "Default".to_owned(),
                own_icon_asset: resolve_ui_icon_path("chatbubble/chatbubble_moren"),
                others_icon_asset: resolve_ui_icon_path("chatbubble/chatbubble_moren_other"),
                self_text_rgba: [1.0, 1.0, 1.0, 1.0],
                other_text_rgba: [0.08, 0.08, 0.08, 1.0],
            }
        }
    }
}

fn check_forbidden_words(text: &str, configs: &GameConfigs) -> Option<(i32, String)> {
    let lower = text.to_lowercase();
    for rule in &configs.forbid_tips_cfgs {
        for word in &rule.list_reason {
            let trimmed = word.trim();
            if trimmed.is_empty() {
                continue;
            }
            let matched = if trimmed.chars().all(|c| c.is_ascii_digit()) {
                lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|tok| tok == trimmed)
            } else {
                lower.contains(&trimmed.to_lowercase())
            };
            if matched {
                return Some((rule.str_id, trimmed.to_owned()));
            }
        }
    }
    None
}

fn parse_hex_rgba(raw: &str, fallback: [f32; 4]) -> [f32; 4] {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() != 6 && hex.len() != 8 {
        return fallback;
    }
    let Ok(r) = u8::from_str_radix(&hex[0..2], 16) else {
        return fallback;
    };
    let Ok(g) = u8::from_str_radix(&hex[2..4], 16) else {
        return fallback;
    };
    let Ok(b) = u8::from_str_radix(&hex[4..6], 16) else {
        return fallback;
    };
    let a = if hex.len() == 8 {
        u8::from_str_radix(&hex[6..8], 16).unwrap_or(255)
    } else {
        255
    };
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    ]
}

fn sync_network_chat_system(
    time: Res<Time>,
    mut chat: ResMut<ChatMgr>,
    client_gs: Option<Res<Client2Gs>>,
    net_client: Option<Res<NetClientState>>,
) {
    let now = time.elapsed_secs_f64();
    chat.last_now_secs = now;
    let local_pid = net_client
        .as_deref()
        .and_then(|c| c.local_player_id)
        .unwrap_or(0);

    if let Some(gs) = client_gs {
        if gs.recent_chat.len() < chat.synced_gs_count {
            chat.synced_gs_count = 0;
        }
        for (ch_raw, sid, sender, text) in gs.recent_chat.iter().skip(chat.synced_gs_count) {
            let ch = ChatChannel::from_u8(*ch_raw);
            let is_self = local_pid != 0 && *sid == local_pid;
            chat.push_incoming(ch, *sid, sender, text, is_self, now);
        }
        chat.synced_gs_count = gs.recent_chat.len();
    }

    if let Some(nc) = net_client {
        if nc.chat_messages.len() < chat.synced_bs_count {
            chat.synced_bs_count = 0;
        }
        for (ch_raw, sid, sender, text) in nc.chat_messages.iter().skip(chat.synced_bs_count) {
            let ch = ChatChannel::from_u8(*ch_raw);
            let is_self = local_pid != 0 && *sid == local_pid;
            chat.push_incoming(ch, *sid, sender, text, is_self, now);
        }
        chat.synced_bs_count = nc.chat_messages.len();
    }
}

/// Plugin providing persistent `ChatMgr` state and GS/BS incoming chat sync.
pub struct ChatMgrPlugin;

impl Plugin for ChatMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ChatMgr>()
            .add_systems(Update, sync_network_chat_system);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_mgr_enforces_channels_caps_cooldowns_and_forbid_tips() {
        let configs = crate::config::load_small_configs_for_tests();
        assert!(!configs.forbid_tips_cfgs.is_empty());
        assert!(!configs.chat_bubble_cfgs.is_empty());

        let mut mgr = ChatMgr::default();
        assert_eq!(ChatChannel::ALL.len(), 8);
        assert_eq!(ChatChannel::System.label(), "System");
        assert!(!QUICK_CHAT_PHRASES.is_empty());

        // System channel is strictly read-only.
        mgr.set_active_channel(ChatChannel::System);
        let sys_res = mgr.validate_and_prepare_send("hello", 10.0, false, &configs);
        assert!(matches!(sys_res, Err(ChatSendError::ReadOnlyChannel(_))));

        // World channel validates forbidden words and cooldown.
        mgr.set_active_channel(ChatChannel::World);
        let forbid = mgr.validate_and_prepare_send("try bug here", 10.0, false, &configs);
        assert!(matches!(
            forbid,
            Err(ChatSendError::ForbiddenWord { str_id: 2590, .. })
        ));

        // Longer than 60 chars rejected in normal mode, allowed with horn mode.
        let long_msg = "a".repeat(65);
        assert!(matches!(
            mgr.validate_and_prepare_send(&long_msg, 10.0, false, &configs),
            Err(ChatSendError::TooLong { max: 60 })
        ));
        assert_eq!(mgr.cycle_horn_mode(), 1);
        assert!(matches!(
            mgr.validate_and_prepare_send(&long_msg, 10.0, false, &configs),
            Ok(ChatSendAction::Broadcast { horn_kind: 1, .. })
        ));
        mgr.horn_mode = 0;

        // Cooldown applies right after sending.
        let ok = mgr
            .validate_and_prepare_send("Ready at harbor", 20.0, false, &configs)
            .expect("valid world message");
        assert!(matches!(ok, ChatSendAction::Broadcast { .. }));
        mgr.record_local_sent(
            ChatChannel::World,
            1,
            "Hero",
            "Ready at harbor",
            0,
            100000,
            20.0,
        );
        let too_soon = mgr.validate_and_prepare_send("Second msg", 21.0, false, &configs);
        assert!(matches!(too_soon, Err(ChatSendError::Cooldown { .. })));

        // Slash commands bypass cooldown and channel restrictions.
        mgr.set_active_channel(ChatChannel::System);
        assert_eq!(
            mgr.validate_and_prepare_send("/gm", 21.0, false, &configs)
                .unwrap(),
            ChatSendAction::Slash(ChatSlashCommand::ToggleGmPanel)
        );
        assert_eq!(
            mgr.validate_and_prepare_send("/additem 52001 1", 21.0, false, &configs)
                .unwrap(),
            ChatSendAction::Slash(ChatSlashCommand::ExecGm("additem 52001 1".to_owned()))
        );

        // World ring buffer caps at 200.
        for i in 0..220 {
            mgr.push_incoming(
                ChatChannel::World,
                50,
                "Peer",
                &format!("msg {i}"),
                false,
                30.0 + f64::from(i),
            );
        }
        assert_eq!(mgr.messages_for(ChatChannel::World).len(), WORLD_CHANNEL_CAP);
        mgr.set_active_channel(ChatChannel::Team);
        mgr.push_incoming(ChatChannel::World, 51, "Ally", "Unread check", false, 300.0);
        assert!(mgr.total_unread() >= 1);

        // ChatBubbleCfg resolves asset & color cleanly.
        let style = ChatMgr::resolve_bubble_style(100000, &configs);
        assert!(style.own_icon_asset.is_some());
        assert!(style.others_icon_asset.is_some());
    }
}
