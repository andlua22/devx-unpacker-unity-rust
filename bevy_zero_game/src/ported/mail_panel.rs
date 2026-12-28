//! MailPanel, ported from `SC.UI.MailPanel`, with the client half of `MailMgr`
//! it reads and a local stand-in for the server behind it.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui::ScrollPosition;

use super::cfg::consts::Consts;
use super::mail_panel_gen as generated;
use super::mail_panel_gen::slot;
use super::runtime::{self, ClosePorted, PortedEntry, PortedOpened, PortedPanel};
use crate::audio_mgr::{AudioManager, SoundEffectMgr};
use crate::config::{
    GameConfigs, LobbyMetaSave, LocalizationDb, PlayerProfileSave, PlayerProfileStorage,
    resolve_assets_root, resolve_ui_icon_path,
};
use crate::net::gs::Client2Gs;
use crate::net::protocol::LOBBY_OP_CLAIM_MAIL;
use crate::net::wallet::{WalletReply, WalletRequest};
use crate::states::AppState;
use crate::store_mgr::StoreMgr;
use crate::ui::alert_box::AlertMgr;
use crate::ui::main_lobby::MainLobbyUiState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, load_ui_panel_doc, shift_node_subtree, spawn_retained_panel_into,
};
use crate::ui::reward_panel::{RewardItemGrant, RewardShowMgr, apply_grants_to_profile};
use crate::ui::wallet::OFFLINE_NOTICE;

const ALERT_BAG_FULL: i32 = 26; // [ARM64 0x17DA0E0, 0x17DA2FC] [cfg.Strings]
const ALERT_CANNOT_DELETE: i32 = 300; // [ARM64 0x17D9E2C] [cfg.Strings]
const ALERT_NOTHING_TO_CLAIM: i32 = 385; // [ARM64 0x17DA2FC] [cfg.Strings]
/// How long a panel opened with no mail list stays. [ARM64 0x17DBD50]
const WAIT_HIDE_SECS: f32 = 0.1;
/// `UIScrollPanel.CellSize.y` of `scp_mailList`. [MailPanel prefab]
const CELL_STRIDE: f32 = 130.0;
/// The spacing `ItemHead.FillList` is called with. [ARM64 0x17D9498]
const REWARD_STRIDE: f32 = 200.0;

const LIST_PATH: &str = "GameObject/m_hasMailInfo/scp_mailList";
const CONTENT_PATH: &str = "GameObject/m_hasMailInfo/scp_mailList/content";
const CELL_PATH: &str = "GameObject/m_hasMailInfo/scp_mailList/content/m_cell";
const SCROLL_PATH: &str = "GameObject/m_hasMailInfo/m_mailOneInfo/m_mailAward/m_scroll_reward";
const REWARDS_PATH: &str =
    "GameObject/m_hasMailInfo/m_mailOneInfo/m_mailAward/m_scroll_reward/list_reward";
const REWARD_PATH: &str =
    "GameObject/m_hasMailInfo/m_mailOneInfo/m_mailAward/m_scroll_reward/list_reward/Image (4)";

/// `MailListCell`'s own `GameObjects` slots. [ARM64 0x1BFC034]
mod cell_slot {
    pub const IS_SELECT: usize = 1;
    pub const RED: usize = 3;
    pub const WEIDU: usize = 4;
    pub const YIDU: usize = 5;
    pub const FROM: usize = 6;
    pub const NAME: usize = 7;
    pub const TIME: usize = 8;
    pub const FROM1: usize = 9;
    pub const NAME1: usize = 10;
    pub const TIME1: usize = 11;
}

/// `MailCustomText`.
#[derive(Clone, Debug, Default)]
pub struct MailText {
    pub title: String,
    pub content: String,
}

/// `MailInfo`, the fields the client reads.
#[derive(Clone, Debug, Default)]
pub struct MailInfo {
    pub id: i32,
    pub sender_name: String,
    pub is_read: bool,
    pub can_get_reward: bool,
    /// The original's `DropDetail`, as the grants this game can hand out.
    /// [DESIGNED]
    pub drop_detail: Vec<RewardItemGrant>,
    /// Seconds. [ARM64 0x2154514]
    pub time_create: i64,
    pub title_str_id: i32,
    pub title_str_args: Vec<String>,
    pub content_str_id: i32,
    pub content_str_args: Vec<String>,
    /// Keyed by language index.
    pub lang2_mail_custom_text: HashMap<i32, MailText>,
}

impl MailInfo {
    /// `MailMgr.haveRedDot`. [ARM64 0x1DB9964]
    pub fn have_red_dot(&self) -> bool {
        !self.is_read || self.can_get_reward
    }
}

/// `MailMgr.sMailInfo`: `None` until the server has sent the list.
#[derive(Resource, Default)]
pub struct MailMgr {
    pub s_mail_info: Option<Vec<MailInfo>>,
}

impl MailMgr {
    fn infos(&self) -> &[MailInfo] {
        self.s_mail_info.as_deref().unwrap_or_default()
    }

    fn find(&self, id: Option<i32>) -> Option<&MailInfo> {
        self.infos().iter().find(|m| Some(m.id) == id)
    }

    fn find_mut(&mut self, id: i32) -> Option<&mut MailInfo> {
        self.s_mail_info.as_mut()?.iter_mut().find(|m| m.id == id)
    }

    /// `MailMgr.Sort`: red dots first, then the higher id.
    /// [ARM64 0x1DB987C, 0x1DBDB58]
    fn sort(&mut self) {
        if let Some(infos) = &mut self.s_mail_info {
            infos.sort_by_key(|m| (!m.have_red_dot(), std::cmp::Reverse(m.id)));
        }
    }
}

/// What the client sends, `gs.mail.scmsg.C*`.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailRequest {
    ReadMail(i32),
    GetMailReward(i32),
    GetAllMailReward,
    DeletaAllReaded,
}

/// What the client gets back, `gs.mail.scmsg.S*`.
#[derive(Message, Clone, Debug)]
pub enum MailReply {
    GetMailReward(i32),
    GetAllMailReward { is_reads: Vec<i32> },
    DeletaAllReaded(Vec<i32>),
}

/// The mail box of the stand-in server. [DESIGNED]
#[derive(Resource, Default)]
pub struct MailServer(pub Vec<MailInfo>);

/// How many item stacks the depot holds. The rebuild's depot has no limit, so
/// this is `None` and `StoreMgr.IsFull` never says yes. [DESIGNED]
#[derive(Resource, Default)]
pub struct DepotCapacity(pub Option<usize>);

/// `cfg.Consts.MAX_MAIL_KEEP_NUM`. [cfg.Consts]
#[derive(Resource)]
struct MaxMailKeep(i32);

impl Default for MaxMailKeep {
    fn default() -> Self {
        let path = resolve_assets_root().join("config/cfg.Consts.json");
        match super::cfg::load::<Consts>(&path) {
            Ok(rows) => Self(rows.first().map_or(0, |c| c.max_mail_keep_num)),
            Err(error) => {
                warn!("MailPanel: {error}");
                Self(0)
            }
        }
    }
}

/// The three mails every account has here: id, title, sender, body, gold.
/// [DESIGNED]
const STAND_IN_MAILS: [(i32, &str, &str, &str, u64); 3] = [
    (
        1,
        "Welcome Survivor",
        "Survival HQ",
        "Welcome to Last Island of Survival. Claim your starter supplies below.",
        500,
    ),
    (
        2,
        "Supply Drop Bonus",
        "Quartermaster",
        "Island Logistics sent a parcel of gold to your lobby storehouse.",
        250,
    ),
    (
        3,
        "Build Blueprint Kit",
        "Engineering Corps",
        "Gold towards the materials of your first base.",
        250,
    ),
];

/// When the stand-in's mails were sent, 2026-12-01 09:00 UTC: fixed, so that
/// the list reads the same every time. [DESIGNED]
const STAND_IN_SENT: i64 = 1_796_115_600;

fn stand_in_mails(meta: &LobbyMetaSave) -> Vec<MailInfo> {
    STAND_IN_MAILS
        .iter()
        .filter(|(id, ..)| !meta.deleted_mail_ids.contains(&(*id as u32)))
        .map(|&(id, title, sender, content, gold)| {
            let claimed = meta.claimed_mail_ids.contains(&(id as u32));
            MailInfo {
                id,
                sender_name: sender.to_owned(),
                // Claiming reads a mail; older saves only kept the claim.
                is_read: claimed || meta.read_mail_ids.contains(&(id as u32)),
                can_get_reward: !claimed,
                drop_detail: vec![RewardItemGrant {
                    drop_type: 0,
                    item_id: 1,
                    count: gold,
                    is_binding: false,
                    name: "Gold".to_owned(),
                    icon_path: resolve_ui_icon_path("tubiao/tb_jb"),
                    quality: 3,
                }],
                time_create: STAND_IN_SENT,
                lang2_mail_custom_text: HashMap::from([(
                    -1,
                    MailText {
                        title: title.to_owned(),
                        content: content.to_owned(),
                    },
                )]),
                ..default()
            }
        })
        .collect()
}

/// `MailMgr.updateRedDotCount` over the stand-in's mail, for the lobby's red
/// dot. [ARM64 0x1DB99DC]
pub(crate) fn red_dot_count(meta: &LobbyMetaSave) -> usize {
    stand_in_mails(meta)
        .iter()
        .filter(|m| m.have_red_dot())
        .count()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The server sends the list when the lobby opens, so the lobby button never
/// has to ask for it first, as `OnEmailBtn` does [ARM64 0x17E5304]. [DESIGNED]
fn send_mail_list(
    profile: Option<Res<PlayerProfileSave>>,
    mut server: ResMut<MailServer>,
    mut mgr: ResMut<MailMgr>,
) {
    if let Some(profile) = profile {
        server.0 = stand_in_mails(&profile.lobby_meta);
        mgr.s_mail_info = Some(server.0.clone());
    }
}

/// What the stand-in's mail `id` holds, for the server that pays it out.
pub(crate) fn stand_in_mail_gold(id: i32) -> Option<u32> {
    STAND_IN_MAILS
        .iter()
        .find(|(mail, ..)| *mail == id)
        .and_then(|&(.., gold)| u32::try_from(gold).ok())
}

/// The mails of one "get all" that the server has not answered for yet, and
/// those it has paid.
#[derive(Resource, Default)]
struct ClaimAll {
    waiting: Vec<i32>,
    paid: Vec<i32>,
}

fn remember(ids: &mut Vec<u32>, id: i32) {
    if !ids.contains(&(id as u32)) {
        ids.push(id as u32);
    }
}

/// What a real server would have to do for each request: remember what was
/// read, drop the mails asked for, and answer. A reward is asked of the
/// GlobalServer first, which owns the wallet. Which mails it may delete and
/// which it reports as read are unknown; both follow the client's own rules
/// here. [DESIGNED]
#[allow(clippy::too_many_arguments)]
fn stand_in_server(
    mut requests: MessageReader<MailRequest>,
    mut replies: MessageWriter<MailReply>,
    mut server: ResMut<MailServer>,
    mut all: ResMut<ClaimAll>,
    profile: Option<ResMut<PlayerProfileSave>>,
    storage: Option<Res<PlayerProfileStorage>>,
    mut client_gs: Option<ResMut<Client2Gs>>,
    mut lobby: Option<ResMut<MainLobbyUiState>>,
) {
    if requests.is_empty() {
        return;
    }
    let Some(mut profile) = profile else {
        requests.clear();
        return;
    };
    let mut ask = |profile: &PlayerProfileSave, id: i32| {
        let asked = client_gs.as_mut().is_some_and(|gs| {
            gs.request_wallet(profile, WalletRequest::new(LOBBY_OP_CLAIM_MAIL, id, 0))
        });
        if !asked && let Some(lobby) = &mut lobby {
            lobby.status_toast = OFFLINE_NOTICE.to_owned();
        }
        asked
    };
    let mut changed = false;
    for &request in requests.read() {
        match request {
            MailRequest::ReadMail(id) => {
                if let Some(mail) = server.0.iter_mut().find(|m| m.id == id) {
                    mail.is_read = true;
                    remember(&mut profile.lobby_meta.read_mail_ids, id);
                    changed = true;
                }
            }
            MailRequest::GetMailReward(id) => {
                if server.0.iter().any(|m| m.id == id && m.can_get_reward) {
                    ask(&profile, id);
                }
            }
            MailRequest::GetAllMailReward => {
                for mail in server.0.iter().filter(|m| m.can_get_reward) {
                    if ask(&profile, mail.id) && !all.waiting.contains(&mail.id) {
                        all.waiting.push(mail.id);
                    }
                }
            }
            MailRequest::DeletaAllReaded => {
                let ids: Vec<i32> = server
                    .0
                    .iter()
                    .filter(|m| m.is_read && !m.can_get_reward)
                    .map(|m| m.id)
                    .collect();
                server.0.retain(|m| !ids.contains(&m.id));
                for &id in &ids {
                    remember(&mut profile.lobby_meta.deleted_mail_ids, id);
                }
                changed = true;
                replies.write(MailReply::DeletaAllReaded(ids));
            }
        }
    }
    if changed
        && let Some(storage) = storage
        && let Err(error) = profile.save_to_disk(&storage.0)
    {
        warn!("MailPanel: {error}");
    }
}

/// Hands out a reward once the GlobalServer has paid its money, or when it
/// says it paid before and the mail here still waits.
fn take_claim_replies(
    mut wallet: MessageReader<WalletReply>,
    mut replies: MessageWriter<MailReply>,
    mut server: ResMut<MailServer>,
    mut all: ResMut<ClaimAll>,
    profile: Option<ResMut<PlayerProfileSave>>,
    storage: Option<Res<PlayerProfileStorage>>,
    configs: Option<Res<GameConfigs>>,
) {
    if wallet.is_empty() {
        return;
    }
    let (Some(mut profile), Some(configs)) = (profile, configs) else {
        wallet.clear();
        return;
    };
    for reply in wallet.read() {
        if reply.request.op != LOBBY_OP_CLAIM_MAIL {
            continue;
        }
        let id = reply.request.target_id;
        let of_all = all.waiting.contains(&id);
        all.waiting.retain(|&w| w != id);
        if reply.hands_over()
            && let Some(mail) = server.0.iter_mut().find(|m| m.id == id)
            && mail.can_get_reward
        {
            mail.is_read = true;
            mail.can_get_reward = false;
            remember(&mut profile.lobby_meta.read_mail_ids, id);
            remember(&mut profile.lobby_meta.claimed_mail_ids, id);
            apply_grants_to_profile(&mut profile, &mail.drop_detail, &configs);
            if of_all {
                all.paid.push(id);
            } else {
                replies.write(MailReply::GetMailReward(id));
            }
            if let Some(storage) = &storage
                && let Err(error) = profile.save_to_disk(&storage.0)
            {
                warn!("MailPanel: {error}");
            }
        }
        if all.waiting.is_empty() && !all.paid.is_empty() {
            let is_reads = std::mem::take(&mut all.paid);
            replies.write(MailReply::GetAllMailReward { is_reads });
        }
    }
}

/// The panel's own fields. The flags stand for the calls that are still due.
#[derive(Resource, Default)]
pub struct State {
    /// `curMailInfo`, by id.
    cur_mail_info: Option<i32>,
    /// `FillMailList`.
    fill_list: bool,
    /// `mailListPanel.UpdateAllCell(FillMailListOne)`.
    update_cells: bool,
    /// `FillMailInfo`.
    fill_info: bool,
    /// `txt_mailNum_max`.
    fill_count: bool,
    wait_hide: Option<Timer>,
    /// The prefab, to copy list and reward cells from.
    doc: Option<UiPanelDoc>,
}

impl State {
    /// `OnMailContentChange`. [ARM64 0x17DABD0]
    fn on_mail_content_change(&mut self) {
        self.update_cells = true;
        self.fill_info = true;
    }

    /// `OnMailNumChange`. [ARM64 0x17DA958]
    fn on_mail_num_change(&mut self, mgr: &MailMgr) {
        if mgr.find(self.cur_mail_info).is_none() {
            self.cur_mail_info = mgr.infos().first().map(|m| m.id);
        }
        self.fill_list = true;
        self.fill_info = true;
        self.fill_count = true;
    }
}

/// One copy of `m_cell`: the mail `UIContext.Attach` hangs on it.
#[derive(Component)]
struct MailCell {
    id: i32,
    nodes: BoundUiPanel,
}

/// One copy of the reward's `ItemHead`.
#[derive(Component)]
struct RewardCell {
    grant: RewardItemGrant,
    nodes: BoundUiPanel,
}

pub struct MailPanelPlugin;

impl Plugin for MailPanelPlugin {
    fn build(&self, app: &mut App) {
        runtime::register_panel(
            app,
            PortedEntry {
                name: generated::PANEL,
                asset: generated::ASSET,
                slots: generated::SLOTS,
                clicks: generated::CLICKS.iter().map(|(slot, _)| *slot).collect(),
            },
        );
        app.init_resource::<State>()
            .init_resource::<MailMgr>()
            .init_resource::<MailServer>()
            .init_resource::<ClaimAll>()
            .add_message::<WalletReply>()
            .init_resource::<DepotCapacity>()
            .init_resource::<MaxMailKeep>()
            .add_message::<MailRequest>()
            .add_message::<MailReply>()
            .add_systems(OnEnter(AppState::MainLobby), send_mail_list)
            // Before the popup and the lobby see the same key press.
            .add_systems(PreUpdate, on_escape.after(bevy::input::InputSystems))
            .add_systems(
                Update,
                (
                    on_open,
                    on_click,
                    stand_in_server,
                    take_claim_replies,
                    on_reply,
                    fill_mail_list,
                    fill_mail_info,
                    fill_reward_cells,
                    fill_mail_list_cells,
                    fill_mail_count,
                    wait_hide,
                )
                    .chain(),
            )
            // After the loader's resize, which restores the prefab's rectangles.
            .add_systems(PostUpdate, size_content.before(bevy::ui::UiSystems::Layout));
    }
}

/// The nodes the panel writes to.
#[derive(SystemParam)]
struct Nodes<'w, 's> {
    texts: Query<'w, 's, &'static mut Text>,
    visibility: Query<'w, 's, &'static mut Visibility>,
    layout: Query<'w, 's, &'static mut Node>,
    images: Query<'w, 's, &'static mut ImageNode>,
    scrolls: Query<'w, 's, &'static mut ScrollPosition>,
}

impl Nodes<'_, '_> {
    fn set_label(&mut self, panel: &BoundUiPanel, node: Option<Entity>, value: &str) {
        if let Some(node) = node {
            panel.set_entity_text(node, value, &mut self.texts);
        }
    }

    fn set_active(&mut self, node: Option<Entity>, active: bool) {
        if let Some(node) = node {
            BoundUiPanel::set_entity_active(node, active, &mut self.visibility, &mut self.layout);
        }
    }
}

fn open_panel<'a>(panels: &'a Query<(&PortedPanel, &BoundUiPanel)>) -> Option<&'a BoundUiPanel> {
    panels
        .iter()
        .find(|(p, _)| p.0 == generated::PANEL)
        .map(|(_, bound)| bound)
}

/// `onShow`. [ARM64 0x17D8F54]
fn on_open(
    mut opened: MessageReader<PortedOpened>,
    mut state: ResMut<State>,
    mut mgr: ResMut<MailMgr>,
) {
    if !opened.read().any(|o| o.panel == generated::PANEL) {
        return;
    }
    *state = State::default();
    if mgr.s_mail_info.is_none() {
        state.wait_hide = Some(Timer::from_seconds(WAIT_HIDE_SECS, TimerMode::Once));
        return;
    }
    match load_ui_panel_doc(generated::ASSET) {
        Ok(doc) => state.doc = Some(doc),
        Err(error) => warn!("{error}"),
    }
    mgr.sort();
    state.cur_mail_info = mgr.infos().first().map(|m| m.id);
    state.fill_list = true;
    state.fill_info = true;
    state.fill_count = true;
}

/// `Hide`, then `onHide` [ARM64 0x17DB6D4]: the red dot is counted again.
fn hide(
    state: &mut State,
    close: &mut MessageWriter<ClosePorted>,
    lobby: &mut Option<ResMut<MainLobbyUiState>>,
) {
    state.wait_hide = None;
    close.write(ClosePorted(generated::PANEL));
    if let Some(lobby) = lobby {
        lobby.dirty = true;
    }
}

/// `WaitHide`. [ARM64 0x17D8E90, 0x17DBD50]
fn wait_hide(
    time: Res<Time>,
    mut state: ResMut<State>,
    mut close: MessageWriter<ClosePorted>,
    mut lobby: Option<ResMut<MainLobbyUiState>>,
) {
    if let Some(timer) = &mut state.wait_hide
        && timer.tick(time.delta()).is_finished()
    {
        hide(&mut state, &mut close, &mut lobby);
    }
}

/// `StoreMgr.IsFull(DropDetail)`: only items take room [ARM64 0x1DC890C].
/// The room itself is [DESIGNED], see [`DepotCapacity`].
fn is_full(
    drop: &[RewardItemGrant],
    capacity: &DepotCapacity,
    profile: Option<&PlayerProfileSave>,
    configs: &GameConfigs,
) -> bool {
    let (Some(capacity), Some(profile)) = (capacity.0, profile) else {
        return false;
    };
    let held = &profile.lobby_store_items;
    drop.iter().any(|g| {
        StoreMgr::is_depot_item(g.item_id, configs)
            && g.drop_type != 0
            && !held.iter().any(|i| i.item_id == g.item_id)
            && held.len() >= capacity
    })
}

/// What a button needs besides the mail itself.
#[derive(SystemParam)]
struct Actions<'w> {
    requests: MessageWriter<'w, MailRequest>,
    alerts: Option<ResMut<'w, AlertMgr>>,
    configs: Option<Res<'w, GameConfigs>>,
    l10n: Option<Res<'w, LocalizationDb>>,
    capacity: Res<'w, DepotCapacity>,
    profile: Option<Res<'w, PlayerProfileSave>>,
    audio: Option<ResMut<'w, AudioManager>>,
}

/// The sound `onInit` registers `btn_back` with, "ui_close" [ARM64 0x17D8B24,
/// 0x17D8B40]. The other three buttons register the empty string
/// [ARM64 0x17D8B7C, 0x17D8B8C] and play nothing here.
fn play_close(audio: &mut Option<ResMut<AudioManager>>) {
    if let Some(audio) = audio {
        SoundEffectMgr::play_close_btn(audio);
    }
}

impl Actions<'_> {
    /// `AlertBox.Show`.
    fn alert(&mut self, id: i32) {
        if let (Some(alerts), Some(configs), Some(l10n)) =
            (&mut self.alerts, &self.configs, &self.l10n)
        {
            alerts.show_str_id(configs, l10n, id, &[]);
        }
    }

    fn is_full(&self, mail: &MailInfo) -> bool {
        self.configs.as_ref().is_some_and(|configs| {
            is_full(
                &mail.drop_detail,
                &self.capacity,
                self.profile.as_deref(),
                configs,
            )
        })
    }

    /// `OnGetReward`. [ARM64 0x17DA0E0]
    fn on_get_reward(&mut self, cur: Option<&MailInfo>) {
        let Some(mail) = cur.filter(|m| m.can_get_reward) else {
            return;
        };
        if self.is_full(mail) {
            self.alert(ALERT_BAG_FULL);
        } else {
            self.requests.write(MailRequest::GetMailReward(mail.id));
        }
    }

    /// `OnGetAllAward`: one mail that does not fit stops the whole claim.
    /// [ARM64 0x17DA2FC]
    fn on_get_all_award(&mut self, infos: &[MailInfo]) {
        if !infos.iter().any(|m| m.can_get_reward) {
            self.alert(ALERT_NOTHING_TO_CLAIM);
        } else if infos.iter().any(|m| m.can_get_reward && self.is_full(m)) {
            self.alert(ALERT_BAG_FULL);
        } else {
            self.requests.write(MailRequest::GetAllMailReward);
        }
    }

    /// `OnDeleteAllRead`, which asks for no confirmation. [ARM64 0x17D9E2C]
    fn on_delete_all_read(&mut self, infos: &[MailInfo]) {
        if infos.iter().any(|m| m.is_read && !m.can_get_reward) {
            self.requests.write(MailRequest::DeletaAllReaded);
        } else if !infos.is_empty() {
            self.alert(ALERT_CANNOT_DELETE);
        }
    }
}

/// The listeners `onInit` sets [ARM64 0x17D89D8], and the list cells'.
#[allow(clippy::too_many_arguments)]
fn on_click(
    mut clicks: MessageReader<BoundUiClick>,
    mut state: ResMut<State>,
    mgr: Res<MailMgr>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    cells: Query<&MailCell>,
    parents: Query<&ChildOf>,
    mut actions: Actions,
    mut close: MessageWriter<ClosePorted>,
    mut lobby: Option<ResMut<MainLobbyUiState>>,
) {
    for click in clicks.read() {
        if click.panel_name != generated::PANEL {
            continue;
        }
        let Some(panel) = open_panel(&panels) else {
            continue;
        };
        let cell = std::iter::once(click.entity)
            .chain(parents.iter_ancestors(click.entity))
            .find_map(|e| cells.get(e).ok());
        // `OnClickMailListOne` [ARM64 0x17DB5C8]
        if let Some(cell) = cell {
            if state.cur_mail_info != Some(cell.id) {
                state.cur_mail_info = Some(cell.id);
                state.on_mail_content_change();
            }
            continue;
        }
        match runtime::clicked(panel, click, generated::CLICKS) {
            // `<onInit>b__5_0` [ARM64 0x17DBD20], `CloseImpl` [ARM64 0x17DB8AC]
            Some(generated::Action::BtnBackClick) => {
                play_close(&mut actions.audio);
                hide(&mut state, &mut close, &mut lobby);
            }
            Some(generated::Action::OnGetAllAward) => actions.on_get_all_award(mgr.infos()),
            Some(generated::Action::OnDeleteAllRead) => actions.on_delete_all_read(mgr.infos()),
            Some(generated::Action::OnGetReward) => {
                actions.on_get_reward(mgr.find(state.cur_mail_info));
            }
            None => {}
        }
    }
}

/// Escape closes the reward popup, or else the panel as its back button does.
/// The key is used up: the lobby behind would log out on it. [DESIGNED]
fn on_escape(
    keys: Option<ResMut<ButtonInput<KeyCode>>>,
    panels: Query<&PortedPanel>,
    mut rewards: Option<ResMut<RewardShowMgr>>,
    mut state: ResMut<State>,
    mut close: MessageWriter<ClosePorted>,
    mut lobby: Option<ResMut<MainLobbyUiState>>,
    mut audio: Option<ResMut<AudioManager>>,
) {
    let Some(mut keys) = keys else {
        return;
    };
    if !keys.just_pressed(KeyCode::Escape) || !panels.iter().any(|p| p.0 == generated::PANEL) {
        return;
    }
    keys.clear_just_pressed(KeyCode::Escape);
    match &mut rewards {
        Some(rewards) if rewards.is_open() => rewards.dismiss_current(),
        _ => {
            play_close(&mut audio);
            hide(&mut state, &mut close, &mut lobby);
        }
    }
}

/// The client's answer handlers in `MailMgr`. The rewards they pass to
/// `GainMgr.Add` show in the reward popup [pseudo-C 0x1D8ADDC].
fn on_reply(
    mut replies: MessageReader<MailReply>,
    mut mgr: ResMut<MailMgr>,
    mut state: ResMut<State>,
    mut rewards: Option<ResMut<RewardShowMgr>>,
) {
    let mut gain = |drop: &[RewardItemGrant]| {
        if let Some(rewards) = &mut rewards {
            // No title: the popup's ribbon already says what it is. [DESIGNED]
            rewards.show_rewards("", drop.to_vec());
        }
    };
    for reply in replies.read() {
        match reply {
            // `OnSGetMailReward` [ARM64 0x1DBA16C]
            MailReply::GetMailReward(id) => {
                if let Some(mail) = mgr.find_mut(*id) {
                    mail.is_read = true;
                    if mail.can_get_reward {
                        gain(&mail.drop_detail);
                    }
                    mail.can_get_reward = false;
                    state.on_mail_content_change();
                }
            }
            // `OnSGetAllMailReward` [ARM64 0x1DB9E70]
            MailReply::GetAllMailReward { is_reads } => {
                for mail in mgr.s_mail_info.iter_mut().flatten() {
                    if mail.can_get_reward {
                        gain(&mail.drop_detail);
                    }
                    mail.can_get_reward = false;
                    if is_reads.contains(&mail.id) {
                        mail.is_read = true;
                    }
                }
                state.on_mail_content_change();
            }
            // `OnSDeletaAllReaded` [ARM64 0x1DB9BC8]
            MailReply::DeletaAllReaded(ids) => {
                let Some(infos) = &mut mgr.s_mail_info else {
                    continue;
                };
                let before = infos.len();
                infos.retain(|m| !ids.contains(&m.id));
                if infos.len() < before {
                    state.on_mail_num_change(&mgr);
                }
            }
        }
    }
}

fn node_at<'a>(root: &'a UiPanelNodeDto, path: &str) -> Option<&'a UiPanelNodeDto> {
    path.split('/').try_fold(root, |node, name| {
        node.children.iter().find(|child| child.name == name)
    })
}

/// What copying a prefab node needs.
#[derive(SystemParam)]
struct Copier<'w, 's> {
    commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
    l10n: Option<Res<'w, LocalizationDb>>,
    windows: Query<'w, 's, &'static Window>,
}

impl Copier<'_, '_> {
    /// Spawns a copy of the prefab node `source` under `parent`, whose
    /// rectangle on the prefab's canvas is `area`, with its corner at `offset`
    /// on that canvas.
    fn copy(
        &mut self,
        doc: &UiPanelDoc,
        source: &UiPanelNodeDto,
        parent: Entity,
        area: [f32; 4],
        offset: Vec2,
        clickable: bool,
    ) -> (Entity, BoundUiPanel) {
        let size = self
            .windows
            .iter()
            .next()
            .map_or(Vec2::new(1280.0, 720.0), |w| {
                Vec2::new(w.width(), w.height())
            });
        let options = UiRetainedOptions {
            fit_scale: compute_panel_canvas_metrics(doc, size, true).scale,
            localize_text: true,
            animate: false,
            ..default()
        };
        let mut copy = doc.clone();
        copy.root = source.clone();
        copy.root.is_interactive |= clickable;
        // To `offset`, measured from the parent's corner.
        shift_node_subtree(
            &mut copy.root,
            offset.x - area[0] - source.canvas_rect[0],
            offset.y - area[1] - source.canvas_rect[1],
        );
        copy.reference_width = area[2];
        copy.reference_height = area[3];
        let mut bound = BoundUiPanel::default();
        self.commands.entity(parent).with_children(|children| {
            bound = spawn_retained_panel_into(
                children,
                &copy,
                &self.assets,
                self.l10n.as_deref(),
                &FontSource::sans_serif(),
                &options,
            );
        });
        (bound.by_path[""], bound)
    }
}

/// The height of the list's content: the prefab's, or all the cells'.
fn content_height(prefab: f32, cells: usize) -> f32 {
    prefab.max(cells as f32 * CELL_STRIDE)
}

/// `FillMailList`: `scp_mailList` shows only with mail in it, and
/// `UIScrollPanel.Reset` makes the cells anew, from the top. [ARM64 0x17D9310]
fn fill_mail_list(
    mut state: ResMut<State>,
    mgr: Res<MailMgr>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    cells: Query<Entity, With<MailCell>>,
    mut nodes: Nodes,
    mut copier: Copier,
) {
    let (true, Some(panel)) = (state.fill_list, open_panel(&panels)) else {
        return;
    };
    state.fill_list = false;
    state.update_cells = true;
    for cell in &cells {
        copier.commands.entity(cell).despawn();
    }
    let list = panel.game_object_slot(slot::SCP_MAIL_LIST);
    nodes.set_active(list, !mgr.infos().is_empty());
    if let Some(mut scroll) = list.and_then(|e| nodes.scrolls.get_mut(e).ok()) {
        scroll.0 = Vec2::ZERO;
    }
    // The template itself is not one of the cells.
    nodes.set_active(panel.by_canvas_path(CELL_PATH), false);
    let Some(doc) = &state.doc else {
        return;
    };
    let (Some(content), Some(area), Some(template)) = (
        panel.by_canvas_path(CONTENT_PATH),
        node_at(&doc.root, CONTENT_PATH).map(|n| n.canvas_rect),
        node_at(&doc.root, CELL_PATH),
    ) else {
        return;
    };
    let height = content_height(area[3], mgr.infos().len());
    let area = [area[0], area[1], area[2], height];
    let origin = Vec2::new(template.canvas_rect[0], template.canvas_rect[1]);
    for (index, mail) in mgr.infos().iter().enumerate() {
        let offset = origin + Vec2::new(0.0, index as f32 * CELL_STRIDE);
        let (entity, bound) = copier.copy(doc, template, content, area, offset, true);
        copier.commands.entity(entity).insert(MailCell {
            id: mail.id,
            nodes: bound,
        });
    }
}

/// A field of the mail in the current language. Outside China, which this build
/// always is [ARM64 0x1F0AB0C], a language without one falls back to 0 and then
/// to -1. [ARM64 0x17DAC98]
fn custom_text(mail: &MailInfo, language: i32) -> MailText {
    let texts = &mail.lang2_mail_custom_text;
    [language, 0, -1]
        .iter()
        .find_map(|key| texts.get(key))
        .cloned()
        .unwrap_or_default()
}

/// `GetSuitableStrById`: a string id replaces the mail's own text, and spaces
/// in its arguments stop lines from breaking. [ARM64 0x17DB388]
fn suitable(
    configs: Option<&GameConfigs>,
    l10n: Option<&LocalizationDb>,
    origin: String,
    id: i32,
    args: &[String],
) -> String {
    let (true, Some(configs), Some(l10n)) = (id >= 1, configs, l10n) else {
        return origin;
    };
    let args: Vec<String> = args.iter().map(|a| a.replace(' ', "\u{a0}")).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    configs.get_string(l10n, id, &args)
}

/// Year, month, day, hour and minute of a time in seconds. UTC: the original
/// shows local time, which std cannot tell. [DESIGNED]
fn civil(seconds: i64) -> (i64, i64, i64, i64, i64) {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day, rest / 3600, rest % 3600 / 60)
}

/// The time of a mail of today, the date of an older one
/// [ARM64 0x17DAC98, 0x2154514]. That the original counts from 1970 is
/// unverified.
fn time_text(created: i64, now: i64) -> String {
    let (year, month, day, hour, minute) = civil(created);
    let today = civil(now);
    if (year, month, day) == (today.0, today.1, today.2) {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// `FillMailListOne`, for every cell. [ARM64 0x17DAC98]
fn fill_mail_list_cells(
    mut state: ResMut<State>,
    mgr: Res<MailMgr>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    cells: Query<&MailCell>,
    mut nodes: Nodes,
) {
    if !state.update_cells {
        return;
    }
    state.update_cells = false;
    let language = l10n.as_ref().map_or(0, |l| l.selected_lang_index);
    let now = now_secs();
    for cell in &cells {
        let Some(mail) = mgr.find(Some(cell.id)) else {
            continue;
        };
        let at = |slot| cell.nodes.game_object_slot(slot);
        nodes.set_active(at(cell_slot::YIDU), mail.is_read);
        nodes.set_active(at(cell_slot::WEIDU), !mail.is_read);
        nodes.set_active(
            at(cell_slot::IS_SELECT),
            state.cur_mail_info == Some(mail.id),
        );
        nodes.set_active(at(cell_slot::RED), !mail.is_read || mail.can_get_reward);
        let title = suitable(
            configs.as_deref(),
            l10n.as_deref(),
            custom_text(mail, language).title,
            mail.title_str_id,
            &mail.title_str_args,
        );
        let time = time_text(mail.time_create, now);
        for (name, from, when) in [
            (cell_slot::NAME, cell_slot::FROM, cell_slot::TIME),
            (cell_slot::NAME1, cell_slot::FROM1, cell_slot::TIME1),
        ] {
            nodes.set_label(&cell.nodes, at(name), &title);
            nodes.set_label(&cell.nodes, at(from), &mail.sender_name);
            nodes.set_label(&cell.nodes, at(when), &time);
        }
    }
}

/// How far `list_reward` moves right so that a row wider than its scroll view
/// starts inside it. [ARM64 0x17D9498]
fn reward_shift(count: usize, cell_width: f32, view_width: f32) -> f32 {
    let extent = count.saturating_sub(1) as f32 * REWARD_STRIDE + cell_width;
    if extent > view_width {
        (extent + 100.0 - view_width) * 0.5
    } else {
        0.0
    }
}

/// Where `ItemHead.FillList` puts each item of a centred row: the first is the
/// rightmost. [ARM64 0x2108928]
fn reward_x(index: usize, count: usize) -> f32 {
    (count.saturating_sub(1) as f32 * 0.5 - index as f32) * REWARD_STRIDE
}

/// `FillMailInfo`: the mail on the right. Showing an unread one reads it.
/// [ARM64 0x17D9498]
#[allow(clippy::too_many_arguments)]
fn fill_mail_info(
    mut state: ResMut<State>,
    mut mgr: ResMut<MailMgr>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    rewards: Query<Entity, With<RewardCell>>,
    mut requests: MessageWriter<MailRequest>,
    mut nodes: Nodes,
    mut copier: Copier,
) {
    let (true, Some(panel)) = (state.fill_info, open_panel(&panels)) else {
        return;
    };
    state.fill_info = false;
    let at = |slot| panel.game_object_slot(slot);
    let cur = state.cur_mail_info;
    let shown = mgr.find(cur).is_some();
    nodes.set_active(at(slot::M_NOT_MAIL_INFO), !shown);
    nodes.set_active(at(slot::M_HAS_MAIL_INFO), shown);
    let Some(mail) = cur.and_then(|id| mgr.find_mut(id)) else {
        return;
    };
    if !mail.is_read {
        mail.is_read = true;
        requests.write(MailRequest::ReadMail(mail.id));
        state.update_cells = true;
    }
    let language = l10n.as_ref().map_or(0, |l| l.selected_lang_index);
    let text = custom_text(mail, language);
    let title = suitable(
        configs.as_deref(),
        l10n.as_deref(),
        text.title,
        mail.title_str_id,
        &mail.title_str_args,
    );
    let content = suitable(
        configs.as_deref(),
        l10n.as_deref(),
        text.content,
        mail.content_str_id,
        &mail.content_str_args,
    );
    nodes.set_label(panel, at(slot::TXT_MAIL_NAME), &title);
    nodes.set_label(panel, at(slot::TXT_CONTENT), &content);

    for cell in &rewards {
        copier.commands.entity(cell).despawn();
    }
    // `DropMgr.isEmpty`: with no reward the two buttons are left as they are.
    if mail.drop_detail.is_empty() {
        nodes.set_active(at(slot::M_MAIL_AWARD), false);
        return;
    }
    nodes.set_active(at(slot::M_MAIL_AWARD), true);
    nodes.set_active(at(slot::LIST_REWARD), mail.can_get_reward);
    nodes.set_active(at(slot::BTN_CAN_GET_AWARD), mail.can_get_reward);
    nodes.set_active(at(slot::BTN_YET_GET_AWARD), !mail.can_get_reward);

    nodes.set_active(panel.by_canvas_path(REWARD_PATH), false);
    let Some(doc) = &state.doc else {
        return;
    };
    let (Some(list), Some(area), Some(view), Some(template)) = (
        at(slot::LIST_REWARD),
        node_at(&doc.root, REWARDS_PATH).map(|n| n.canvas_rect),
        node_at(&doc.root, SCROLL_PATH).map(|n| n.canvas_rect),
        node_at(&doc.root, REWARD_PATH),
    ) else {
        return;
    };
    let count = mail.drop_detail.len();
    let shift = reward_shift(count, template.canvas_rect[2], view[2]);
    if let Ok(mut node) = nodes.layout.get_mut(list) {
        node.left = Val::Percent((area[0] - view[0] + shift) / view[2] * 100.0);
    }
    let origin = Vec2::new(template.canvas_rect[0], template.canvas_rect[1]);
    for (index, grant) in mail.drop_detail.iter().enumerate() {
        let offset = origin + Vec2::new(reward_x(index, count), 0.0);
        let (entity, bound) = copier.copy(doc, template, list, area, offset, false);
        copier.commands.entity(entity).insert(RewardCell {
            grant: grant.clone(),
            nodes: bound,
        });
    }
}

/// `ItemHead.Fill`: icon, name and number. Its quality frame is not ported.
fn fill_reward_cells(
    cells: Query<&RewardCell, Added<RewardCell>>,
    assets: Res<AssetServer>,
    mut nodes: Nodes,
) {
    for cell in &cells {
        let at = |field| cell.nodes.slot(field, 0);
        if let (Some(icon), Some(path)) = (at("icon"), &cell.grant.icon_path)
            && let Ok(mut image) = nodes.images.get_mut(icon)
        {
            image.image = assets.load(path.clone());
        }
        nodes.set_label(&cell.nodes, at("itemName"), &cell.grant.name);
        nodes.set_label(&cell.nodes, at("num"), &cell.grant.count.to_string());
    }
}

/// The mail count over the most that are kept. [ARM64 0x17D8F54]
fn fill_mail_count(
    mut state: ResMut<State>,
    mgr: Res<MailMgr>,
    max: Res<MaxMailKeep>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut nodes: Nodes,
) {
    let (true, Some(panel)) = (state.fill_count, open_panel(&panels)) else {
        return;
    };
    state.fill_count = false;
    let text = format!("{}/{}", mgr.infos().len(), max.0);
    let node = panel.game_object_slot(slot::TXT_MAIL_NUM_MAX);
    nodes.set_label(panel, node, &text);
}

/// The body text is as tall as its lines [ARM64 0x17D9498], and the list's
/// content as tall as its cells.
fn size_content(
    state: Res<State>,
    mgr: Res<MailMgr>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut nodes: Query<&mut Node>,
) {
    let Some(panel) = open_panel(&panels) else {
        return;
    };
    if let Some(body) = panel.game_object_slot(slot::TXT_CONTENT)
        && let Ok(mut node) = nodes.get_mut(body)
        && (node.height != Val::Auto || node.top != Val::Px(0.0))
    {
        node.height = Val::Auto;
        node.top = Val::Px(0.0);
    }
    let Some(doc) = &state.doc else {
        return;
    };
    let (Some(content), Some(area), Some(view)) = (
        panel.by_canvas_path(CONTENT_PATH),
        node_at(&doc.root, CONTENT_PATH).map(|n| n.canvas_rect),
        node_at(&doc.root, LIST_PATH).map(|n| n.canvas_rect),
    ) else {
        return;
    };
    let height = Val::Percent(content_height(area[3], mgr.infos().len()) / view[3] * 100.0);
    if let Ok(mut node) = nodes.get_mut(content)
        && node.height != height
    {
        node.height = height;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::time::TimeUpdateStrategy;

    use super::*;
    use crate::audio_mgr::AudioCommand;
    use crate::net::wallet::Balance;
    use crate::ui::reward_panel::currency_of;
    use crate::ui::wallet::apply_wallet_replies;
    use crate::ported::runtime::{OpenPorted, PortedRuntimePlugin};
    use crate::ui::widgets::UiScrollArea;

    /// 2026-12-24 09:05:00 UTC.
    const THEN: i64 = 1_798_103_100;

    /// A GlobalServer that pays each claim with the gold of the delivered
    /// mail. The real prices are tested in `net::wallet`.
    fn pay_claims(
        mut gs: ResMut<Client2Gs>,
        server: Res<MailServer>,
        profile: Res<PlayerProfileSave>,
    ) {
        let mut balance = Balance::of(&profile);
        for asked in gs.asked() {
            let gold = server
                .0
                .iter()
                .find(|m| m.id == asked.target_id)
                .map_or(0, |m| currency_of(&m.drop_detail).gold);
            balance.gold += gold;
            gs.answer_wallet(asked.op, asked.target_id, true, balance, String::new());
        }
    }

    fn app() -> App {
        let mut configs = GameConfigs::default();
        for (id, text) in [
            (26, "Bag is full"),
            (300, "Cannot delete"),
            (385, "Nothing to claim"),
            (7, "Hello {0}"),
            (8, "For {0}"),
        ] {
            configs.strings.insert(id, text.to_owned());
        }
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .insert_resource(configs)
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<AlertMgr>()
            .init_resource::<RewardShowMgr>()
            .init_resource::<MainLobbyUiState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
                30,
            )))
            .add_plugins((PortedRuntimePlugin, MailPanelPlugin));
        // Claims go to the GlobalServer and come back.
        let profile = app.world().resource::<PlayerProfileSave>().account_name.clone();
        let file = format!("devx-mail-{}.json", std::process::id());
        app.insert_resource(Client2Gs::connected_as(&profile))
            .insert_resource(PlayerProfileStorage(std::env::temp_dir().join(file)))
            .add_systems(Update, (pay_claims, apply_wallet_replies).chain());
        app
    }

    fn mail(id: i32, is_read: bool, can_get_reward: bool) -> MailInfo {
        MailInfo {
            id,
            sender_name: format!("sender {id}"),
            is_read,
            can_get_reward,
            drop_detail: vec![grant(100 + id as u64)],
            time_create: THEN,
            lang2_mail_custom_text: HashMap::from([(
                0,
                MailText {
                    title: format!("title {id}"),
                    content: format!("content {id}"),
                },
            )]),
            ..default()
        }
    }

    fn grant(count: u64) -> RewardItemGrant {
        RewardItemGrant {
            drop_type: 0,
            item_id: 1,
            count,
            is_binding: false,
            name: "Gold".to_owned(),
            icon_path: Some("ui/gold.png".to_owned()),
            quality: 3,
        }
    }

    fn deliver(app: &mut App, mails: Vec<MailInfo>) {
        app.world_mut().resource_mut::<MailServer>().0 = mails.clone();
        app.world_mut().resource_mut::<MailMgr>().s_mail_info = Some(mails);
    }

    /// Frames enough for a request, its answer and the refill.
    fn settle(app: &mut App) {
        for _ in 0..5 {
            app.update();
        }
    }

    fn open(app: &mut App) {
        app.world_mut().write_message(OpenPorted(generated::PANEL));
        settle(app);
    }

    fn opened(mails: Vec<MailInfo>) -> App {
        let mut app = app();
        deliver(&mut app, mails);
        open(&mut app);
        app
    }

    fn panel(app: &mut App) -> Option<BoundUiPanel> {
        let mut panels = app.world_mut().query::<(&PortedPanel, &BoundUiPanel)>();
        panels
            .iter(app.world())
            .find(|(p, _)| p.0 == generated::PANEL)
            .map(|(_, bound)| bound.clone())
    }

    fn node(app: &mut App, slot: usize) -> Entity {
        panel(app).unwrap().game_object_slot(slot).unwrap()
    }

    fn text_of(app: &App, nodes: &BoundUiPanel, node: Entity) -> String {
        app.world()
            .get::<Text>(nodes.node_text_child[&node])
            .unwrap()
            .0
            .clone()
    }

    fn label(app: &mut App, slot: usize) -> String {
        let bound = panel(app).unwrap();
        let node = node(app, slot);
        text_of(app, &bound, node)
    }

    fn shown(app: &App, node: Entity) -> bool {
        app.world().get::<Node>(node).unwrap().display != Display::None
    }

    fn active(app: &mut App, slot: usize) -> bool {
        let node = node(app, slot);
        shown(app, node)
    }

    /// The list's cells from the top: entity, mail and nodes.
    fn cells(app: &mut App) -> Vec<(Entity, i32, BoundUiPanel)> {
        let mut query = app.world_mut().query::<(Entity, &MailCell, &Node)>();
        let mut cells: Vec<_> = query
            .iter(app.world())
            .map(|(e, cell, node)| {
                let Val::Percent(top) = node.top else {
                    panic!("cell without a position");
                };
                (top, e, cell.id, cell.nodes.clone())
            })
            .collect();
        cells.sort_by(|a, b| a.0.total_cmp(&b.0));
        cells.into_iter().map(|(_, e, id, n)| (e, id, n)).collect()
    }

    fn ids(app: &mut App) -> Vec<i32> {
        cells(app).iter().map(|c| c.1).collect()
    }

    fn cell(app: &mut App, id: i32) -> (Entity, BoundUiPanel) {
        let cell = cells(app).into_iter().find(|c| c.1 == id).unwrap();
        (cell.0, cell.2)
    }

    fn cell_shows(app: &mut App, id: i32, slot: usize) -> bool {
        let node = cell(app, id).1.game_object_slot(slot).unwrap();
        shown(app, node)
    }

    fn cell_label(app: &mut App, id: i32, slot: usize) -> String {
        let nodes = cell(app, id).1;
        let node = nodes.game_object_slot(slot).unwrap();
        text_of(app, &nodes, node)
    }

    fn click_entity(app: &mut App, entity: Entity) {
        app.world_mut().write_message(BoundUiClick {
            panel_name: generated::PANEL.to_owned(),
            node_name: String::new(),
            entity,
        });
        settle(app);
    }

    fn click(app: &mut App, slot: usize) {
        let entity = node(app, slot);
        click_entity(app, entity);
    }

    fn click_cell(app: &mut App, id: i32) {
        let entity = cell(app, id).0;
        click_entity(app, entity);
    }

    /// The reward cells from left to right: position, name, number.
    fn reward_cells(app: &mut App) -> Vec<(f32, String, String)> {
        let mut query = app.world_mut().query::<(&RewardCell, &Node)>();
        let found: Vec<_> = query
            .iter(app.world())
            .map(|(cell, node)| (node.left, cell.nodes.clone()))
            .collect();
        let mut out: Vec<_> = found
            .into_iter()
            .map(|(left, nodes)| {
                let Val::Percent(left) = left else {
                    panic!("reward without a position");
                };
                let at = |field| nodes.slot(field, 0).unwrap();
                (
                    left,
                    text_of(app, &nodes, at("itemName")),
                    text_of(app, &nodes, at("num")),
                )
            })
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    fn alert(app: &App) -> Option<String> {
        app.world()
            .resource::<AlertMgr>()
            .active_text()
            .map(str::to_owned)
    }

    fn gold(app: &App) -> u64 {
        app.world().resource::<PlayerProfileSave>().gold
    }

    fn popup(app: &App) -> Option<Vec<u64>> {
        let rewards = app.world().resource::<RewardShowMgr>();
        let shown = rewards.active.as_ref()?;
        Some(shown.items.iter().map(|g| g.count).collect())
    }

    fn meta(app: &App) -> &LobbyMetaSave {
        &app.world().resource::<PlayerProfileSave>().lobby_meta
    }

    #[test]
    fn opens_with_every_slot_and_closes() {
        crate::ported::runtime::assert_opens_and_closes(MailPanelPlugin, generated::PANEL);
    }

    #[test]
    fn without_a_list_it_hides_itself_after_a_tenth_of_a_second() {
        let mut app = app();
        app.world_mut().write_message(OpenPorted(generated::PANEL));
        for _ in 0..3 {
            app.update();
        }
        assert!(panel(&mut app).is_some(), "hidden before 0.1 s");
        for _ in 0..3 {
            app.update();
        }
        assert!(panel(&mut app).is_none());
    }

    #[test]
    fn red_dot_mails_come_first_then_the_newest_id() {
        let mut app = opened(vec![
            mail(1, false, false),
            mail(2, true, false),
            mail(3, true, true),
            mail(4, true, false),
        ]);
        assert_eq!(ids(&mut app), [3, 1, 4, 2]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 3");
        assert_eq!(label(&mut app, slot::TXT_CONTENT), "content 3");
        assert_eq!(label(&mut app, slot::TXT_MAIL_NUM_MAX), "4/30");
        assert!(active(&mut app, slot::M_HAS_MAIL_INFO));
        assert!(!active(&mut app, slot::M_NOT_MAIL_INFO));
        assert!(active(&mut app, slot::SCP_MAIL_LIST));
    }

    #[test]
    fn an_empty_box_says_so() {
        let mut app = opened(Vec::new());
        assert!(active(&mut app, slot::M_NOT_MAIL_INFO));
        assert!(!active(&mut app, slot::M_HAS_MAIL_INFO));
        assert!(!active(&mut app, slot::SCP_MAIL_LIST));
        assert_eq!(label(&mut app, slot::TXT_MAIL_NUM_MAX), "0/30");
        assert!(cells(&mut app).is_empty());
    }

    #[test]
    fn showing_a_mail_reads_it() {
        let mut app = opened(vec![mail(1, false, false), mail(2, false, false)]);
        // Mail 2 is shown, mail 1 still waits.
        assert!(cell_shows(&mut app, 2, cell_slot::YIDU));
        assert!(!cell_shows(&mut app, 2, cell_slot::WEIDU));
        assert!(!cell_shows(&mut app, 2, cell_slot::RED));
        assert!(cell_shows(&mut app, 2, cell_slot::IS_SELECT));
        assert!(!cell_shows(&mut app, 1, cell_slot::YIDU));
        assert!(cell_shows(&mut app, 1, cell_slot::WEIDU));
        assert!(cell_shows(&mut app, 1, cell_slot::RED));
        assert!(!cell_shows(&mut app, 1, cell_slot::IS_SELECT));
        assert_eq!(meta(&app).read_mail_ids, [2]);
        assert!(app.world().resource::<MailServer>().0[1].is_read);
    }

    #[test]
    fn a_read_mail_keeps_its_red_dot_until_claimed() {
        let mut app = opened(vec![mail(1, true, true)]);
        assert!(cell_shows(&mut app, 1, cell_slot::RED));
    }

    #[test]
    fn a_cell_shows_its_mail_and_the_shown_one_does_nothing() {
        let mut app = opened(vec![mail(1, false, false), mail(2, false, false)]);
        click_cell(&mut app, 1);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 1");
        assert_eq!(label(&mut app, slot::TXT_CONTENT), "content 1");
        assert!(cell_shows(&mut app, 1, cell_slot::IS_SELECT));
        assert!(!cell_shows(&mut app, 2, cell_slot::IS_SELECT));
        assert!(!cell_shows(&mut app, 1, cell_slot::RED));
        assert_eq!(meta(&app).read_mail_ids, [2, 1]);

        app.world_mut()
            .resource_mut::<MailMgr>()
            .find_mut(1)
            .unwrap()
            .lang2_mail_custom_text
            .get_mut(&0)
            .unwrap()
            .title = "changed".to_owned();
        click_cell(&mut app, 1);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 1");
    }

    #[test]
    fn cells_carry_title_sender_and_time_twice() {
        let mut today = mail(2, false, false);
        today.time_create = now_secs();
        let mut old = mail(1, false, false);
        old.time_create = 0;
        let mut app = opened(vec![old, today]);
        for (name, from, when) in [
            (cell_slot::NAME, cell_slot::FROM, cell_slot::TIME),
            (cell_slot::NAME1, cell_slot::FROM1, cell_slot::TIME1),
        ] {
            assert_eq!(cell_label(&mut app, 1, name), "title 1");
            assert_eq!(cell_label(&mut app, 1, from), "sender 1");
            assert_eq!(cell_label(&mut app, 1, when), "1970-01-01");
            assert_eq!(cell_label(&mut app, 2, when).len(), 5, "HH:mm");
        }
    }

    #[test]
    fn a_time_of_today_shows_the_clock_and_an_older_one_the_date() {
        assert_eq!(time_text(THEN, THEN + 3600), "09:05");
        assert_eq!(time_text(THEN, THEN + 86_400), "2026-12-24");
        assert_eq!(time_text(0, THEN), "1970-01-01");
        // A leap day.
        assert_eq!(time_text(1_709_164_800, THEN), "2024-02-29");
    }

    #[test]
    fn a_string_id_replaces_the_text_of_the_mail() {
        let mut with_ids = mail(1, false, false);
        with_ids.title_str_id = 7;
        with_ids.title_str_args = vec!["Big Ann".to_owned()];
        with_ids.content_str_id = 8;
        with_ids.content_str_args = vec!["you".to_owned()];
        let mut app = opened(vec![with_ids]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "Hello Big\u{a0}Ann");
        assert_eq!(
            cell_label(&mut app, 1, cell_slot::NAME),
            "Hello Big\u{a0}Ann"
        );
        assert_eq!(label(&mut app, slot::TXT_CONTENT), "For you");
    }

    #[test]
    fn a_language_without_a_text_falls_back_to_0_then_minus_1() {
        let text = |title: &str| MailText {
            title: title.to_owned(),
            content: String::new(),
        };
        let mut info = MailInfo {
            lang2_mail_custom_text: HashMap::from([(5, text("five")), (-1, text("any"))]),
            ..default()
        };
        assert_eq!(custom_text(&info, 5).title, "five");
        assert_eq!(custom_text(&info, 2).title, "any");
        info.lang2_mail_custom_text.insert(0, text("zero"));
        assert_eq!(custom_text(&info, 2).title, "zero");
        info.lang2_mail_custom_text.clear();
        assert_eq!(custom_text(&info, 2).title, "");

        let mut app = app();
        app.world_mut()
            .resource_mut::<LocalizationDb>()
            .selected_lang_index = 5;
        let mut five = mail(1, false, false);
        five.lang2_mail_custom_text.insert(5, text("five"));
        deliver(&mut app, vec![five]);
        open(&mut app);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "five");
    }

    #[test]
    fn the_reward_and_its_two_buttons_follow_the_mail() {
        let mut empty = mail(1, true, false);
        empty.drop_detail.clear();
        let mut app = opened(vec![mail(2, false, true), mail(3, true, false), empty]);
        assert!(active(&mut app, slot::M_MAIL_AWARD));
        assert!(active(&mut app, slot::LIST_REWARD));
        assert!(active(&mut app, slot::BTN_CAN_GET_AWARD));
        assert!(!active(&mut app, slot::BTN_YET_GET_AWARD));
        let rewards = reward_cells(&mut app);
        assert_eq!(rewards.len(), 1);
        assert_eq!((&*rewards[0].1, &*rewards[0].2), ("Gold", "102"));

        click_cell(&mut app, 3);
        assert!(active(&mut app, slot::M_MAIL_AWARD));
        assert!(!active(&mut app, slot::LIST_REWARD));
        assert!(!active(&mut app, slot::BTN_CAN_GET_AWARD));
        assert!(active(&mut app, slot::BTN_YET_GET_AWARD));
        assert_eq!(reward_cells(&mut app)[0].2, "103");

        click_cell(&mut app, 1);
        assert!(!active(&mut app, slot::M_MAIL_AWARD));
        assert!(reward_cells(&mut app).is_empty());
    }

    #[test]
    fn the_reward_icon_is_the_items() {
        let mut app = opened(vec![mail(1, false, true)]);
        let mut query = app.world_mut().query::<&RewardCell>();
        let icon = query.single(app.world()).unwrap().nodes.slot("icon", 0);
        let image = app.world().get::<ImageNode>(icon.unwrap()).unwrap();
        let path = app.world().resource::<AssetServer>().get_path(&image.image);
        assert_eq!(path.unwrap().to_string(), "ui/gold.png");
    }

    #[test]
    fn rewards_are_a_centred_row_first_item_rightmost() {
        assert_eq!(reward_x(0, 1), 0.0);
        assert_eq!([reward_x(0, 3), reward_x(2, 3)], [200.0, -200.0]);
        assert_eq!(reward_shift(5, 130.0, 1155.6), 0.0);
        assert_eq!(
            reward_shift(7, 130.0, 1155.6),
            (1330.0 + 100.0 - 1155.6) * 0.5
        );

        let mut three = mail(1, false, true);
        three.drop_detail = vec![grant(1), grant(2), grant(3)];
        let mut app = opened(vec![three]);
        let numbers: Vec<_> = reward_cells(&mut app).into_iter().map(|r| r.2).collect();
        assert_eq!(numbers, ["3", "2", "1"]);
    }

    #[test]
    fn a_long_row_of_rewards_starts_inside_its_view() {
        let left = |count: u64| {
            let mut info = mail(1, false, true);
            info.drop_detail = (1..=count).map(grant).collect();
            let mut app = opened(vec![info]);
            let list = node(&mut app, slot::LIST_REWARD);
            let Val::Percent(left) = app.world().get::<Node>(list).unwrap().left else {
                panic!("list without a position");
            };
            left
        };
        assert!(left(7) > left(5) + 10.0);
        assert_eq!(left(5), left(1));
    }

    #[test]
    fn claiming_one_mail_grants_it_once_and_turns_the_button() {
        let mut app = opened(vec![mail(2, false, true), mail(1, false, true)]);
        let before = gold(&app);
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert_eq!(gold(&app), before + 102);
        assert_eq!(popup(&app), Some(vec![102]));
        assert_eq!(meta(&app).claimed_mail_ids, [2]);
        assert!(active(&mut app, slot::BTN_YET_GET_AWARD));
        assert!(!active(&mut app, slot::BTN_CAN_GET_AWARD));
        assert!(!cell_shows(&mut app, 2, cell_slot::RED));
        assert!(cell_shows(&mut app, 1, cell_slot::RED));
        // Claiming does not reorder or move on.
        assert_eq!(ids(&mut app), [2, 1]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 2");

        // A claimed mail has nothing more to give.
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert_eq!(gold(&app), before + 102);
        assert_eq!(alert(&app), None);
    }

    #[test]
    fn a_full_depot_stops_both_claims() {
        let item_cfgs = crate::config::load_item_configs_for_tests().item_cfgs;
        let configs = GameConfigs {
            item_cfgs: item_cfgs.clone(),
            ..default()
        };
        let item_id = item_cfgs
            .iter()
            .map(|i| i.id)
            .find(|&id| StoreMgr::is_depot_item(id, &configs))
            .expect("a depot item");
        let mut item = mail(2, false, true);
        item.drop_detail = vec![RewardItemGrant {
            drop_type: 1,
            item_id,
            ..grant(1)
        }];
        let mut profile = PlayerProfileSave::default();
        profile.lobby_store_items.clear();
        let full = DepotCapacity(Some(0));
        let drop = &item.drop_detail;
        assert!(is_full(drop, &full, Some(&profile), &configs));
        assert!(!is_full(
            drop,
            &DepotCapacity(None),
            Some(&profile),
            &configs
        ));
        assert!(!is_full(&[grant(1)], &full, Some(&profile), &configs));

        let mut app = app();
        app.world_mut().resource_mut::<GameConfigs>().item_cfgs = item_cfgs;
        app.world_mut().resource_mut::<DepotCapacity>().0 = Some(0);
        *app.world_mut().resource_mut::<PlayerProfileSave>() = profile;
        deliver(&mut app, vec![item, mail(1, false, true)]);
        open(&mut app);
        let before = gold(&app);
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert_eq!(alert(&app).as_deref(), Some("Bag is full"));
        app.world_mut().resource_mut::<AlertMgr>().clear();
        click(&mut app, slot::BTN_ALL_GET_AWARD);
        assert_eq!(alert(&app).as_deref(), Some("Bag is full"));
        assert_eq!(gold(&app), before, "nothing at all is claimed");
        assert!(meta(&app).claimed_mail_ids.is_empty());
    }

    #[test]
    fn claiming_all_takes_every_reward_and_then_says_there_is_none() {
        let mut app = opened(vec![
            mail(1, false, false),
            mail(2, false, true),
            mail(3, false, true),
        ]);
        let before = gold(&app);
        click(&mut app, slot::BTN_ALL_GET_AWARD);
        assert_eq!(gold(&app), before + 102 + 103);
        assert_eq!(meta(&app).claimed_mail_ids, [2, 3]);
        assert!(active(&mut app, slot::BTN_YET_GET_AWARD));
        assert!(!cell_shows(&mut app, 2, cell_slot::RED));
        assert!(
            !cell_shows(&mut app, 2, cell_slot::WEIDU),
            "claimed is read"
        );
        // Mail 1 had nothing to claim, so it stays unread.
        assert!(cell_shows(&mut app, 1, cell_slot::WEIDU));
        let first = popup(&app).unwrap();
        app.world_mut()
            .resource_mut::<RewardShowMgr>()
            .dismiss_current();
        let second = popup(&app).unwrap();
        assert_eq!([first, second].concat().iter().sum::<u64>(), 205);
        assert_eq!(alert(&app), None);

        click(&mut app, slot::BTN_ALL_GET_AWARD);
        assert_eq!(alert(&app).as_deref(), Some("Nothing to claim"));
        assert_eq!(gold(&app), before + 205);
    }

    #[test]
    fn deleting_takes_only_read_mails_with_nothing_left() {
        let mut app = opened(vec![
            mail(1, false, false),
            mail(2, true, true),
            mail(3, true, false),
            mail(4, true, false),
        ]);
        // Mail 2 is shown, so it stays on screen.
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(ids(&mut app), [2, 1]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 2");
        assert_eq!(label(&mut app, slot::TXT_MAIL_NUM_MAX), "2/30");
        assert_eq!(meta(&app).deleted_mail_ids, [3, 4]);
        assert_eq!(alert(&app), None);

        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(alert(&app).as_deref(), Some("Cannot delete"));
        assert_eq!(ids(&mut app), [2, 1]);
    }

    #[test]
    fn deleting_the_shown_mail_moves_to_the_first_left() {
        let mut app = opened(vec![mail(1, false, false), mail(2, false, false)]);
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(ids(&mut app), [1]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 1");

        click(&mut app, slot::BTN_ALL_DELETE);
        assert!(cells(&mut app).is_empty());
        assert!(active(&mut app, slot::M_NOT_MAIL_INFO));
        assert!(!active(&mut app, slot::SCP_MAIL_LIST));
        assert_eq!(label(&mut app, slot::TXT_MAIL_NUM_MAX), "0/30");

        // With no mail at all there is nothing to say.
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(alert(&app), None);
    }

    #[test]
    fn a_long_list_scrolls_and_the_body_is_as_tall_as_its_text() {
        let mut app = opened((1..=12).map(|id| mail(id, false, false)).collect());
        let bound = panel(&mut app).unwrap();
        let content = bound.by_canvas_path(CONTENT_PATH).unwrap();
        let Val::Percent(height) = app.world().get::<Node>(content).unwrap().height else {
            panic!("content without a height");
        };
        assert!(
            (height - 12.0 * 130.0 / 780.83 * 100.0).abs() < 0.1,
            "{height}"
        );
        let tops: Vec<f32> = cells(&mut app)
            .iter()
            .map(|c| match app.world().get::<Node>(c.0).unwrap().top {
                Val::Percent(top) => top * height / 100.0 * 780.83 / 100.0,
                _ => panic!(),
            })
            .collect();
        assert!((tops[1] - tops[0] - 130.0).abs() < 0.1, "{tops:?}");
        let template = bound.by_canvas_path(CELL_PATH).unwrap();
        assert!(!shown(&app, template));

        let body = node(&mut app, slot::TXT_CONTENT);
        let layout = app.world().get::<Node>(body).unwrap();
        assert_eq!((layout.top, layout.height), (Val::Px(0.0), Val::Auto));
    }

    #[test]
    fn the_back_button_and_escape_close_it_and_redraw_the_lobby() {
        let mut app = opened(vec![mail(1, false, false)]);
        app.world_mut().resource_mut::<MainLobbyUiState>().dirty = false;
        click(&mut app, slot::BTN_BACK);
        assert!(panel(&mut app).is_none());
        assert!(app.world().resource::<MainLobbyUiState>().dirty);
        assert!(cells(&mut app).is_empty());

        open(&mut app);
        assert_eq!(ids(&mut app), [1]);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        settle(&mut app);
        assert!(panel(&mut app).is_none());
    }

    #[test]
    fn escape_closes_the_reward_popup_first_and_is_used_up() {
        let mut app = opened(vec![mail(1, false, true)]);
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert!(popup(&app).is_some());
        let used_up = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(KeyCode::Escape);
            keys.clear();
            keys.press(KeyCode::Escape);
            app.update();
            !app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::Escape)
        };
        assert!(used_up(&mut app));
        settle(&mut app);
        assert!(popup(&app).is_none());
        assert!(panel(&mut app).is_some());
        assert!(used_up(&mut app));
        settle(&mut app);
        assert!(panel(&mut app).is_none());
    }

    #[test]
    fn what_the_server_did_is_still_there_after_a_reload() {
        let path = std::env::temp_dir().join(format!(
            "bevy_zero_game_mail_save_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut app = app();
        app.insert_resource(PlayerProfileStorage(path.clone()));
        let saved = || PlayerProfileSave::load_from_disk_or_default(&path);

        deliver(
            &mut app,
            vec![
                mail(3, false, true),
                mail(2, false, false),
                mail(1, false, true),
            ],
        );
        open(&mut app);
        assert_eq!(saved().lobby_meta.read_mail_ids, [3]);
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert_eq!(saved().lobby_meta.claimed_mail_ids, [3]);
        assert_eq!(saved().gold, gold(&app));
        click_cell(&mut app, 2);
        assert_eq!(saved().lobby_meta.read_mail_ids, [3, 2]);
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(saved().lobby_meta.deleted_mail_ids, [3, 2]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn refilling_the_list_scrolls_it_back_to_the_top() {
        let mut app = opened((1..=12).map(|id| mail(id, id > 1, false)).collect());
        let list = node(&mut app, slot::SCP_MAIL_LIST);
        let rewards = panel(&mut app)
            .unwrap()
            .by_canvas_path(SCROLL_PATH)
            .unwrap();
        for area in [list, rewards] {
            assert!(app.world().get::<UiScrollArea>(area).is_some());
        }
        app.world_mut().get_mut::<ScrollPosition>(list).unwrap().0 = Vec2::new(0.0, 300.0);
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(
            app.world().get::<ScrollPosition>(list).unwrap().0,
            Vec2::ZERO
        );
    }

    #[test]
    fn deleting_keeps_the_shown_mail_that_is_left() {
        let mut app = opened(vec![
            mail(3, true, true),
            mail(2, true, true),
            mail(1, true, false),
        ]);
        click_cell(&mut app, 2);
        click(&mut app, slot::BTN_ALL_DELETE);
        assert_eq!(ids(&mut app), [3, 2]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "title 2");
        assert!(cell_shows(&mut app, 2, cell_slot::IS_SELECT));
    }

    /// A GlobalServer that paid these claims before.
    fn holds_claims(mut gs: ResMut<Client2Gs>, profile: Res<PlayerProfileSave>) {
        for asked in gs.asked() {
            let paid = crate::net::wallet::ALREADY_CLAIMED.to_owned();
            gs.answer_wallet(asked.op, asked.target_id, false, Balance::of(&profile), paid);
        }
    }

    #[test]
    fn a_mail_only_the_server_holds_as_claimed_is_handed_over() {
        let mut app = opened(vec![mail(1, false, true)]);
        app.add_systems(Update, holds_claims.before(pay_claims));
        let before = gold(&app);
        click(&mut app, slot::BTN_CAN_GET_AWARD);
        assert_eq!(meta(&app).claimed_mail_ids, [1]);
        assert_eq!(popup(&app), Some(vec![101]));
        assert!(active(&mut app, slot::BTN_YET_GET_AWARD));
        assert_eq!(gold(&app), before, "the money is not paid again");
    }

    #[test]
    fn two_claims_in_one_frame_pay_once() {
        let mut app = opened(vec![mail(1, false, true)]);
        let before = gold(&app);
        for _ in 0..2 {
            app.world_mut().write_message(MailRequest::GetMailReward(1));
        }
        settle(&mut app);
        assert_eq!(gold(&app), before + 101);
    }

    #[test]
    fn the_claim_reply_marks_the_mail_read() {
        // Mail 2 is shown, so nothing else has read mail 1.
        let mut app = opened(vec![mail(2, false, false), mail(1, false, true)]);
        assert!(cell_shows(&mut app, 1, cell_slot::WEIDU));
        app.world_mut().write_message(MailReply::GetMailReward(1));
        settle(&mut app);
        assert!(
            app.world()
                .resource::<MailMgr>()
                .find(Some(1))
                .unwrap()
                .is_read
        );
        assert!(cell_shows(&mut app, 1, cell_slot::YIDU));
        assert!(!cell_shows(&mut app, 1, cell_slot::WEIDU));
    }

    #[test]
    fn only_closing_makes_the_close_sound() {
        let mut app = app();
        app.insert_resource(AudioManager::from_file_index(HashMap::new()));
        deliver(&mut app, vec![mail(1, false, true), mail(2, true, false)]);
        open(&mut app);
        let played = |app: &mut App| -> Vec<String> {
            let mut audio = app.world_mut().resource_mut::<AudioManager>();
            audio
                .pending
                .drain(..)
                .map(|command| match command {
                    AudioCommand::Play2d { clip_name, .. } => clip_name,
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        let escape = |app: &mut App| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(KeyCode::Escape);
            keys.clear();
            keys.press(KeyCode::Escape);
            settle(app);
        };

        click(&mut app, slot::BTN_CAN_GET_AWARD);
        click(&mut app, slot::BTN_ALL_GET_AWARD);
        click(&mut app, slot::BTN_ALL_DELETE);
        // This one only closes the reward popup.
        escape(&mut app);
        assert!(popup(&app).is_none());
        assert!(played(&mut app).is_empty());

        click(&mut app, slot::BTN_BACK);
        assert_eq!(played(&mut app), ["ui_close"]);
        open(&mut app);
        escape(&mut app);
        assert!(panel(&mut app).is_none());
        assert_eq!(played(&mut app), ["ui_close"]);
    }

    #[test]
    fn entering_the_lobby_brings_the_stand_in_mail() {
        let mut app = app();
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.lobby_meta.deleted_mail_ids = vec![1];
            profile.lobby_meta.claimed_mail_ids = vec![2];
        }
        app.world_mut().run_schedule(OnEnter(AppState::MainLobby));
        open(&mut app);
        assert_eq!(ids(&mut app), [3, 2]);
        assert_eq!(label(&mut app, slot::TXT_MAIL_NAME), "Build Blueprint Kit");
        assert!(cell_shows(&mut app, 2, cell_slot::YIDU));
        assert_eq!(cell_label(&mut app, 3, cell_slot::TIME), "2026-12-01");
    }

    #[test]
    fn the_lobby_counts_unread_and_unclaimed_mail() {
        let mut meta = LobbyMetaSave::default();
        assert_eq!(red_dot_count(&meta), 3);
        meta.read_mail_ids = vec![1];
        assert_eq!(red_dot_count(&meta), 3, "read but not claimed");
        meta.claimed_mail_ids = vec![1];
        assert_eq!(red_dot_count(&meta), 2);
        meta.deleted_mail_ids = vec![2];
        assert_eq!(red_dot_count(&meta), 1);
    }
}
