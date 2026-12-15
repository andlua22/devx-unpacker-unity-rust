//! Pure-Bevy `AppState::MainLobby` UI retaining APK `MainPanel.json`, `EstablishPanel.json`,
//! `BagAndBuildPanel.json`, and `SettingPanel.json` 1:1 with off-screen 3D `RenderTarget`
//! inside `m_hero_tex`, native `UiTextInput`/`UiSlider`/`UiToggle` widgets, local JSON profile
//! saving, and 100-player UDP match deployment.

use std::collections::{HashMap, HashSet};

use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui_widgets::{Activate, Button, observe};

use crate::auth::{AuthMgr, NAME_ERR_EMPTY, NAME_ERR_SPECIAL, PlatformMgr, check_name};
use crate::config::{
    BaseSaveData, GameConfigs, KeybindProfile, LocalizationDb,
    PlayerProfileSave, PlayerProfileStorage, PlayerSessionPrefs, SavedBlueprintSlot,
    SavedChatEntry, SavedFriendEntry,
};
use crate::lobby::{LobbyHeroPortraitRt, MainLobbyStageState};
use crate::net::protocol::{
    LOBBY_OP_CLAIM_ACHIEVEMENT, LOBBY_OP_CLAIM_MAIL, LOBBY_OP_CREATE_OR_JOIN_LEGION,
    LOBBY_OP_FRIEND_ACTION, LOBBY_OP_QUERY_LEADERBOARD, LOBBY_OP_SHOP_BUY, LOBBY_OP_UPGRADE_TALENT,
};
use crate::net::transport::NetClientState;
use crate::states::AppState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelAnimator, UiPanelDoc, UiPanelFrame, UiPanelGraphicDto,
    UiPanelNodeDto, UiRetainedOptions, UiTextureDto, compute_panel_canvas_metrics,
    compute_panel_fit_scale, find_panel_node_dto, find_panel_node_mut, load_ui_panel_doc,
    spawn_retained_panel_into,
};
use crate::ui::widgets::{
    UiSliderChanged, UiTextInput, UiTextInputChanged, UiTextInputPlaceholder, UiToggleChanged,
    attach_text_input_observers,
};

#[path = "lobby_panels.rs"]
mod lobby_panels;
use lobby_panels::{NativeLobbyBindings, NativeLobbyPanel};

#[derive(Component)]
struct LobbyUiRoot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LobbyTab {
    #[default]
    Overview,
    Establish,
    Armory,
    Settings,
    Native(NativeLobbyPanel),
}

#[derive(Resource, Default)]
pub(crate) struct MainLobbyUiState {
    pub(crate) active_tab: LobbyTab,
    /// `EstablishPanel` opened with `type = 1` (mandatory post-login character creation).
    pub(crate) force_create: bool,
    pub(crate) dirty: bool,
    status_toast: String,
    pub(crate) settings_subtab: u8,
    pub(crate) language_modal_open: bool,
    pub(crate) native_panel_page: i32,
    pub(crate) native_secondary_idx: i32,
    pub(crate) store_selected_instance: Option<i32>,
    pub(crate) role_input_text: String,
    pub(crate) chat_input_text: String,
    pub(crate) cdk_input_text: String,
    pub(crate) selected_mail_id: u32,
    pub(crate) emote_drawer_open: bool,
    editing_native_key: Option<(i32, usize)>,
    native_key_capture_frame: bool,
    footer_pose: MainPanelFooterPose,
    /// Native EstablishPanel caches skin/hair color choices by creation preset.
    role_color_cache: HashMap<i32, [i32; 2]>,
    name_recommendation_index: usize,
    /// Native `_currentSkinSet` is a preview until create/remodel confirmation.
    establish_preview: Option<EstablishProfilePreview>,
    pub(crate) selected_talent_group_id: i32,
    pub(crate) selected_combine_id: i32,
    pub(crate) selected_skill_id: i32,
    pub(crate) talent_title_tab: u8,
    pub(crate) talent_scheme_dropdown_open: bool,
    pub(crate) help_topic_id: i32,
    pub(crate) help_return_panel: Option<NativeLobbyPanel>,
}

#[derive(Debug, Clone)]
struct EstablishProfilePreview {
    committed: PlayerProfileSave,
}

impl EstablishProfilePreview {
    fn owns(&self, profile: &PlayerProfileSave) -> bool {
        self.committed.account_name == profile.account_name
            && self.committed.active_role_key == profile.active_role_key
    }

    fn restore(&self, profile: &mut PlayerProfileSave) -> bool {
        if !self.owns(profile) {
            return false;
        }
        let saved = &self.committed;
        profile.role_name.clone_from(&saved.role_name);
        profile.role_preset_id = saved.role_preset_id;
        profile.sex_male = saved.sex_male;
        profile.body_variant_idx = saved.body_variant_idx;
        profile.head_variant_idx = saved.head_variant_idx;
        profile.hair_variant_idx = saved.hair_variant_idx;
        profile.skin_color_idx = saved.skin_color_idx;
        profile.skin_color_id = saved.skin_color_id;
        profile.hair_color_id = saved.hair_color_id;
        profile.head_item_id = saved.head_item_id;
        profile.face_item_id = saved.face_item_id;
        profile.gold = saved.gold;
        profile.diamond = saved.diamond;
        profile.coupons = saved.coupons;
        true
    }
}

impl MainLobbyUiState {
    fn smoke_panel_by_name(name: &str) -> Option<NativeLobbyPanel> {
        match name {
            "Mail" => Some(NativeLobbyPanel::Mail),
            "Achievement" => Some(NativeLobbyPanel::Achievement),
            "Shop" => Some(NativeLobbyPanel::Shop),
            "ShopRecharge" => Some(NativeLobbyPanel::ShopRecharge),
            "Store" | "StoreArmor" | "StoreVehicles" | "StoreVehiclesHeli" => {
                Some(NativeLobbyPanel::Store)
            }
            "RoleInfo" => Some(NativeLobbyPanel::RoleInfo),
            "RoleInfoChange" => Some(NativeLobbyPanel::RoleInfoChange),
            "Talent" => Some(NativeLobbyPanel::Talent),
            "TalentOperate" => Some(NativeLobbyPanel::TalentOperate),
            "TalentSkill" => Some(NativeLobbyPanel::TalentSkill),
            "TalentCombine" => Some(NativeLobbyPanel::TalentCombine),
            "TalentTitle" => Some(NativeLobbyPanel::TalentTitle),
            "TalentResetConfirm" => Some(NativeLobbyPanel::TalentResetConfirm),
            "TalentGet" => Some(NativeLobbyPanel::TalentGet),
            "Help" => Some(NativeLobbyPanel::Help),
            "Blueprints" => Some(NativeLobbyPanel::Blueprints),
            "Friends" => Some(NativeLobbyPanel::Friends),
            "UnionJoin" => Some(NativeLobbyPanel::UnionJoin),
            "Leaderboard" => Some(NativeLobbyPanel::Leaderboard),
            "Chat" => Some(NativeLobbyPanel::Chat),
            "Activity" => Some(NativeLobbyPanel::Activity),
            _ => None,
        }
    }

    pub(crate) fn open_smoke_native_panel(&mut self, name: &str) {
        if let Some(panel) = Self::smoke_panel_by_name(name) {
            let already_on_store =
                self.active_tab == LobbyTab::Native(NativeLobbyPanel::Store)
                    && panel == NativeLobbyPanel::Store;
            self.active_tab = LobbyTab::Native(panel);
            self.native_panel_page = match name {
                "StoreArmor" => 10,
                "StoreVehicles" | "StoreVehiclesHeli" => 14,
                _ => panel.default_page(),
            };
            self.native_secondary_idx = 0;
            self.store_selected_instance = None;
            self.language_modal_open = false;
            if !already_on_store {
                self.dirty = true;
            }
        }
    }

    pub(crate) fn is_native_panel_active(&self, name: &str) -> bool {
        Self::smoke_panel_by_name(name)
            .is_some_and(|panel| self.active_tab == LobbyTab::Native(panel))
    }

    fn begin_establish_preview(&mut self, profile: &PlayerProfileSave) {
        if self.active_tab != LobbyTab::Establish {
            return;
        }
        if self
            .establish_preview
            .as_ref()
            .is_some_and(|preview| !preview.owns(profile))
        {
            self.establish_preview = None;
        }
        if self.establish_preview.is_none() {
            self.establish_preview = Some(EstablishProfilePreview {
                committed: profile.clone(),
            });
        }
    }

    fn cancel_establish_preview(&mut self, profile: &mut PlayerProfileSave) -> bool {
        self.role_color_cache.clear();
        self.establish_preview
            .take()
            .is_some_and(|preview| preview.restore(profile))
    }
}

/// `SettingMgr.MainBottomShowMode` defaults to zero in the shipped ARM64 binary.
/// `InitMainBottom` (0x17EF4D4) therefore hides the second row on first display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum MainPanelFooterPose {
    #[default]
    PrefabCollapsed,
    Expanded,
    Collapsed,
}

const MAIN_PANEL_FOOTER_WAIT_SECS: f32 = 0.08;
const MAIN_PANEL_FOOTER_OPEN_CLIPS: [&str; 2] = ["DowntoUp", "Mainpanel_chat_downtoup"];
const MAIN_PANEL_FOOTER_CLOSE_CLIPS: [&str; 2] = ["UptoDown", "Mainpanel_chat_uptodown"];

fn main_panel_footer_clips(animator: &UiPanelAnimator, expanded: bool) -> &'static [&'static str] {
    let names = if expanded {
        &MAIN_PANEL_FOOTER_OPEN_CLIPS
    } else {
        &MAIN_PANEL_FOOTER_CLOSE_CLIPS
    };
    // The shipped m_middle_btns Animator has a null controller. Native Animator.Play
    // therefore leaves this row at its prefab pose while the real chat clip still runs.
    // An InjectFix/runtime controller assignment elsewhere remains unverified.
    if animator.clips.iter().any(|clip| clip.name == names[0]) {
        names
    } else {
        &names[1..]
    }
}

#[derive(Debug, Clone, Copy)]
struct MainPanelFooterTransition {
    expanded: bool,
    elapsed_secs: f32,
}

/// Binds `Awake` GameObjectData slots 92/94/116 to the original footer controller.
#[derive(Component)]
struct MainPanelFooter {
    show_button: Entity,
    hide_button: Entity,
    show_hitboxes: Vec<Entity>,
    hide_hitboxes: Vec<Entity>,
    holder: Entity,
    animator: Option<Entity>,
    pose: MainPanelFooterPose,
    initialized: bool,
    transitions: Vec<MainPanelFooterTransition>,
}

impl MainPanelFooter {
    fn from_panel(bound: &BoundUiPanel, pose: MainPanelFooterPose) -> Option<Self> {
        let show_button = bound.game_object_slot(92)?;
        let hide_button = bound.game_object_slot(94)?;
        // Retained child artwork forwards its parent's button name. Resolve those hitboxes
        // under the exact GameObjectData entity rather than accepting same-named siblings.
        let hitboxes = |button| {
            let path = bound
                .by_path
                .iter()
                .find_map(|(path, &entity)| (entity == button).then_some(path.as_str()));
            let Some(path) = path else {
                return vec![button];
            };
            let prefix = format!("{path}/");
            bound
                .by_path
                .iter()
                .filter_map(|(candidate, &entity)| {
                    (candidate == path || candidate.starts_with(&prefix)).then_some(entity)
                })
                .collect()
        };
        Some(Self {
            show_button,
            hide_button,
            show_hitboxes: hitboxes(show_button),
            hide_hitboxes: hitboxes(hide_button),
            holder: bound.game_object_slot(116)?,
            animator: bound.animator_entity,
            pose,
            initialized: false,
            transitions: Vec::new(),
        })
    }

    fn clicked_expanded_state(&self, click: &BoundUiClick) -> Option<bool> {
        if click.panel_name != "MainPanel" {
            return None;
        }
        match (click.node_name.as_str(), click.entity) {
            ("btn_show", entity) if self.show_hitboxes.contains(&entity) => Some(true),
            ("btn_hide", entity) if self.hide_hitboxes.contains(&entity) => Some(false),
            _ => None,
        }
    }
}

#[allow(dead_code)]
#[derive(Component, Clone, Copy)]
pub(crate) enum LobbyAction {
    SwitchTab(LobbyTab),
    OpenNativePanel(NativeLobbyPanel),
    OpenStoreVehicles,
    ShowLobbyHelp,
    ToggleEmoteDrawer,
    PlayLobbyEmote(i32),
    SelectRoleInfoTab(u8),
    OpenRoleInfoChange(u8),
    SelectRoleChangeTab(u8),
    PickPendingRoleAsset(i32),
    SubmitRoleInfoChange,
    CancelRoleInfoChange,
    ConfirmRoleRename,
    ToggleHideBackpack,
    CopyRoleId,
    OpenWarChoice(u8),
    EnterPersonalIsland,
    NativeServiceUnavailable(&'static str),
    SetNativeSetting(&'static str, f32),
    AdjustNativeSlider(&'static str, i8),
    SetNativePanelPage(i32),
    SetStoreSubTab(i32),
    ToggleStoreTopTabScroll,
    ToggleStoreOption(u8),
    SelectStoreCellIndex(usize),
    SelectStoreInstance(i32),
    UseStoreItem,
    StoreSellSelected,
    StoreDismantleSelected,
    CloseStoreDescription,
    ShopSelectTopTab(u8),
    ShopSelectSubTab(u8),
    ShopAdjustQty(i8),
    ShopSetMaxQty,
    SelectShopIdx(i32),
    ShopBuyItem(i32),
    PurchaseRechargePack(u32),
    UpgradeTalentTier(u8),
    UnlockNextTalent(i32),
    ResetTalents,
    OpenTalentOperate(i32),
    LearnOrUpgradeTalent(i32),
    ToggleEquipTalent(i32),
    OpenTalentCombine(i32),
    OpenTalentSkill,
    SelectTalentSkill(i32),
    ToggleEquipTalentSkill(i32),
    OpenTalentTitle,
    SelectTalentTitleTab(u8),
    PickTalentTitlePrefix(i32),
    PickTalentTitleSuffix(i32),
    OpenTalentResetConfirm,
    ConfirmResetTalents(bool),
    OpenTalentGet,
    DrawTalentPoints(u8),
    ToggleTalentSchemeDropdown,
    SelectTalentScheme(u8),
    OpenHelpPanel(i32),
    CloseHelpPanel,
    SaveBlueprintSlot,
    DeleteBlueprintSlot,
    UpgradeBlueprintSlot,
    ClaimAchievementReward,
    ClaimAchievementById(i32),
    SelectMailId(u32),
    ClaimMailReward,
    DeleteReadMail,
    AddSampleFriend,
    RemoveFirstFriend,
    AddLeaderboardFriend,
    ApplyOrCreateLegion(bool),
    RefreshLeaderboardOrLegions,
    SendChatQuickMessage,
    SubmitChatMessage,
    ToggleChatEmojiDrawer,
    InsertChatEmojiIndex(usize),
    CycleChatHornMode,
    CycleChatBubbleSkin,
    SelectChatVisibleRowPlayer(usize),
    CloseChatPlayerMenu,
    ChatPlayerAction(u8),
    ClaimDailySignIn,
    ClaimDailySignInDay(u32),
    ClaimActivityById(i32),
    SpinActivityWheel,
    RedeemCdkCode,
    ClaimDailyGift,
    ClaimFirstPunch,
    ClaimVipDaily,
    CycleLobbyTitleOrBg,
    BeginNativeKeyEdit(i32, usize),
    ResetNativeKeys,
    SetSettingsSubtab(u8),
    RandomCallsign,
    SetGenderMale(bool),
    SelectEstablishRole(i32),
    SelectEstablishHair(usize, i32),
    SelectSkinColorId(i32),
    SelectHairColorId(i32),
    ResetEstablishRole,
    CloseEstablishPanel,
    CycleBodyVariant,
    CycleHeadVariant,
    CycleHairVariant,
    CycleEstablishPreset,
    CycleSkinColor,
    SelectBg(usize),
    ClaimSupplyReward,
    EquipWeapon(usize),
    CycleFpsTier,
    CycleQualityTier,
    OpenLanguageModal,
    CloseLanguageModal,
    SelectLanguage(i32),
    CycleLanguage,
    CycleKeybindPreset,
    CycleInteractKey,
    CycleServer,
    ToggleAutoRotate,
    SaveProfileNow,
    ConfirmCreateRole,
    ResetDefaults,
    DeployMatch,
    BackToLogin,
}

/// Registers the retained Main Lobby, Character Studio, Armory, and Settings UI systems.
pub struct MainLobbyUiPlugin;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BattleSettingsSet;

fn battle_settings_open(session: Res<crate::survival::SurvivalSessionState>) -> bool {
    session.settings_open
}

impl Plugin for MainLobbyUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MainLobbyUiState>()
            .configure_sets(Update, BattleSettingsSet.before(crate::ingame::InGameSimSet::Input))
            .add_systems(Update, (
                lobby_panels::capture_native_keys.run_if(battle_settings_open),
                route_battle_settings,
                handle_lobby_widget_events.run_if(battle_settings_open),
                handle_lobby_bound_clicks.run_if(battle_settings_open),
                rebuild_main_lobby_ui_if_dirty,
                lobby_panels::sync_native_settings.run_if(battle_settings_open),
                bridge_lobby_toast_to_alert_box,
            ).chain().in_set(BattleSettingsSet).run_if(in_state(AppState::InGame)))
            .add_systems(OnEnter(AppState::MainLobby), mark_main_lobby_dirty)
            .add_systems(OnExit(AppState::MainLobby), cancel_establish_on_exit)
            .add_systems(
                Update,
                (
                    sync_establish_preview,
                    handle_lobby_widget_events,
                    lobby_panels::capture_native_keys,
                    handle_main_lobby_shortcuts,
                    handle_lobby_bound_clicks,
                    lobby_panels::sync_native_settings,
                    lobby_panels::sync_native_store,
                    bridge_lobby_toast_to_alert_box,
                    update_main_panel_footer,
                    handle_main_panel_footer_clicks,
                    rebuild_main_lobby_ui_if_dirty,
                )
                    .chain()
                    .run_if(in_state(AppState::MainLobby)),
            );
    }
}

fn mark_main_lobby_dirty(
    mut ui_state: ResMut<MainLobbyUiState>,
    mut client: ResMut<NetClientState>,
    mut profile: ResMut<PlayerProfileSave>,
    mut stage: ResMut<MainLobbyStageState>,
) {
    client.disconnect();
    ui_state.editing_native_key = None;
    ui_state.native_key_capture_frame = false;
    ui_state.language_modal_open = false;
    ui_state.footer_pose = if crate::settings::setting_value(&profile, "MainBottomShowMode") > 0.5 { MainPanelFooterPose::Expanded } else { MainPanelFooterPose::Collapsed };
    stage.hero_dirty |= ui_state.cancel_establish_preview(&mut profile);
    ui_state.active_tab = if ui_state.force_create {
        LobbyTab::Establish
    } else {
        LobbyTab::Overview
    };
    ui_state.begin_establish_preview(&profile);
    ui_state.dirty = true;
}

fn sync_establish_preview(
    mut ui_state: ResMut<MainLobbyUiState>,
    mut profile: ResMut<PlayerProfileSave>,
    mut stage: ResMut<MainLobbyStageState>,
) {
    if ui_state.active_tab == LobbyTab::Establish {
        ui_state.begin_establish_preview(&profile);
    } else if ui_state.establish_preview.is_some() {
        stage.hero_dirty |= ui_state.cancel_establish_preview(&mut profile);
        ui_state.dirty = true;
    }
}

fn cancel_establish_on_exit(
    mut ui_state: ResMut<MainLobbyUiState>,
    mut profile: ResMut<PlayerProfileSave>,
    mut stage: ResMut<MainLobbyStageState>,
) {
    stage.hero_dirty |= ui_state.cancel_establish_preview(&mut profile);
}

fn handle_main_lobby_shortcuts(
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    mut ctx: LobbyActionCtx,
) {
    if ctx.ui_state.editing_native_key.is_some() || ctx.ui_state.native_key_capture_frame {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) {
        if ctx.gm_panel.as_deref().is_some_and(|g| g.open) {
            return;
        }
        let action = if ctx.ui_state.language_modal_open { LobbyAction::CloseLanguageModal }
            else if ctx.ui_state.active_tab == LobbyTab::Settings { LobbyAction::SwitchTab(LobbyTab::Overview) }
            else { LobbyAction::BackToLogin };
        execute_lobby_action(action, &mut commands, &mut ctx);
    }
}

#[allow(clippy::too_many_arguments)]
fn route_battle_settings(
    keys: Res<ButtonInput<KeyCode>>, mouse: Res<ButtonInput<MouseButton>>,
    mut clicks: MessageReader<BoundUiClick>, mut session: ResMut<crate::survival::SurvivalSessionState>,
    mut ui: ResMut<MainLobbyUiState>, gm: Option<Res<crate::ui::gm_panel::GmPanelState>>,
    message_box: Option<Res<crate::ui::alert_box::MessageBoxState>>,
) {
    let gear = clicks.read().any(|click| click.panel_name == "BattlePanel" && click.node_name == "btn_setting");
    if !session.settings_open && session.settings_input_guard {
        if keys.get_pressed().next().is_none() && mouse.get_pressed().next().is_none() {
            session.settings_input_guard = false;
        }
        return;
    }
    if gm.is_some_and(|panel| panel.open) || message_box.is_some_and(|panel| panel.open) { return; }
    let escape = keys.just_pressed(KeyCode::Escape);
    if session.settings_open {
        if escape && !ui.native_key_capture_frame && ui.editing_native_key.is_none() {
            if ui.language_modal_open { ui.language_modal_open = false; ui.dirty = true; }
            else { set_battle_settings(&mut session, &mut ui, false); }
        }
    } else if gear || (escape && !session.map_open && !session.craft_menu_open && !session.build_mode) {
        set_battle_settings(&mut session, &mut ui, true);
    }
}

fn set_battle_settings(session: &mut crate::survival::SurvivalSessionState, ui: &mut MainLobbyUiState, open: bool) {
    session.settings_open = open;
    session.settings_input_guard = true;
    ui.active_tab = if open { LobbyTab::Settings } else { LobbyTab::Overview };
    ui.settings_subtab = 1;
    ui.language_modal_open = false;
    ui.editing_native_key = None;
    ui.native_key_capture_frame = false;
    ui.dirty = true;
}

#[derive(bevy::ecs::system::SystemParam)]
struct LobbyActionCtx<'w> {
    configs: Res<'w, GameConfigs>,
    l10n: ResMut<'w, LocalizationDb>,
    prefs: ResMut<'w, PlayerSessionPrefs>,
    profile: ResMut<'w, PlayerProfileSave>,
    profile_storage: Res<'w, PlayerProfileStorage>,
    ui_state: ResMut<'w, MainLobbyUiState>,
    stage_state: ResMut<'w, MainLobbyStageState>,
    client: ResMut<'w, NetClientState>,
    client_gs: Option<ResMut<'w, crate::net::gs::Client2Gs>>,
    next_state: ResMut<'w, NextState<AppState>>,
    auth: ResMut<'w, AuthMgr>,
    platform: ResMut<'w, PlatformMgr>,
    war_choice: ResMut<'w, crate::war_choice::WarChoiceState>,
    audio: Option<ResMut<'w, crate::audio_mgr::AudioManager>>,
    role_mgr: Option<ResMut<'w, crate::role_mgr::RoleMgr>>,
    store_mgr: Option<ResMut<'w, crate::store_mgr::StoreMgr>>,
    reward_mgr: Option<ResMut<'w, crate::ui::reward_panel::RewardShowMgr>>,
    alert_mgr: Option<ResMut<'w, crate::ui::alert_box::AlertMgr>>,
    chat_mgr: Option<ResMut<'w, crate::chat_mgr::ChatMgr>>,
    gm_panel: Option<ResMut<'w, crate::ui::gm_panel::GmPanelState>>,
    time: Option<Res<'w, Time>>,
}

fn handle_lobby_bound_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    native_bindings: Query<&NativeLobbyBindings>,
    mut commands: Commands,
    mut ctx: LobbyActionCtx,
    mut session: Option<ResMut<crate::survival::SurvivalSessionState>>,
    mut message_box: Option<ResMut<crate::ui::alert_box::MessageBoxState>>,
) {
    for ev in clicks.read() {
        if ctx.ui_state.native_key_capture_frame || (ctx.ui_state.language_modal_open && ev.panel_name != "LanguagePanel") { continue; }
        let battle = session.as_deref_mut().filter(|session| session.settings_open);
        if battle.is_some() && (!matches!(ev.panel_name.as_str(), "SettingPanel" | "LanguagePanel") || message_box.as_deref().is_some_and(|panel| panel.open)) { continue; }
        if let Some(action) = native_bindings
            .iter()
            .find_map(|bindings| bindings.action(ev))
        {
            if let Some(session) = battle {
                if matches!(action, LobbyAction::SwitchTab(LobbyTab::Overview)) {
                    set_battle_settings(session, &mut ctx.ui_state, false);
                    continue;
                }
                if matches!(action, LobbyAction::BackToLogin) {
                    if let Some(panel) = message_box.as_deref_mut() { panel.show_yes_no("Battle", "Return to Main Lobby?", "leave_battle"); }
                    continue;
                }
            }
            if let Some(ref mut a) = ctx.audio {
                match action {
                    LobbyAction::DeployMatch
                    | LobbyAction::EnterPersonalIsland
                    | LobbyAction::OpenWarChoice(_) => {
                        crate::audio_mgr::SoundEffectMgr::play_start_fight_btn(a);
                    }
                    LobbyAction::CloseEstablishPanel
                    | LobbyAction::CloseLanguageModal
                    | LobbyAction::BackToLogin => {
                        crate::audio_mgr::SoundEffectMgr::play_close_btn(a);
                    }
                    _ => crate::audio_mgr::SoundEffectMgr::play_common_btn(a),
                }
            }
            execute_lobby_action(action, &mut commands, &mut ctx);
            continue;
        }
        let act = match (ev.panel_name.as_str(), ev.node_name.as_str()) {
            ("EstablishPanel", "btn_close") => Some(LobbyAction::CloseEstablishPanel),
            ("EstablishPanel", "btn_creat") => Some(LobbyAction::ConfirmCreateRole),
            ("EstablishPanel", "btn_name") => Some(LobbyAction::RandomCallsign),
            ("EstablishPanel", "btn_male") => Some(LobbyAction::SetGenderMale(true)),
            ("EstablishPanel", "btn_female") => Some(LobbyAction::SetGenderMale(false)),
            ("EstablishPanel", "btn_reset_role") => Some(LobbyAction::ResetEstablishRole),
            ("BagAndBuildPanel", "btn_back") => Some(LobbyAction::SwitchTab(LobbyTab::Overview)),
            ("LanguagePanel", "btn_close_rec") => Some(LobbyAction::CloseLanguageModal),
            ("LanguagePanel", name) => {
                crate::ui::language_panel::parse_language_cell_click(name)
                    .map(LobbyAction::SelectLanguage)
            }
            _ => None,
        };
        if let Some(a) = act {
            if let Some(ref mut au) = ctx.audio {
                match a {
                    LobbyAction::CloseEstablishPanel | LobbyAction::CloseLanguageModal => {
                        crate::audio_mgr::SoundEffectMgr::play_close_btn(au);
                    }
                    _ => crate::audio_mgr::SoundEffectMgr::play_common_btn(au),
                }
            }
            execute_lobby_action(a, &mut commands, &mut ctx);
        }
    }
}

fn handle_main_panel_footer_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    mut footers: Query<&mut MainPanelFooter>,
    mut animators: Query<&mut UiPanelAnimator>,
    mut visibility: Query<&mut Visibility>,
    mut nodes: Query<&mut Node>,
) {
    for click in clicks.read() {
        for mut footer in &mut footers {
            let Some(expanded) = footer.clicked_expanded_state(click) else {
                continue;
            };
            let Some(animator_entity) = footer.animator else {
                warn!(
                    "MainPanel footer has no bound Animator; required APK clips were not exported"
                );
                continue;
            };
            let Ok(mut animator) = animators.get_mut(animator_entity) else {
                continue;
            };
            let clips = main_panel_footer_clips(&animator, expanded);
            if !animator.play_clips(clips, false) {
                warn!("MainPanel footer is missing required APK chat transition {clips:?}");
                continue;
            }
            if expanded {
                // `<ShowBottomBtns>d__19.MoveNext` (0x1812640), before yielding.
                BoundUiPanel::set_entity_active(footer.holder, true, &mut visibility, &mut nodes);
                BoundUiPanel::set_entity_active(
                    footer.hide_button,
                    true,
                    &mut visibility,
                    &mut nodes,
                );
            }
            footer.transitions.push(MainPanelFooterTransition {
                expanded,
                elapsed_secs: 0.0,
            });
        }
    }
}

fn update_main_panel_footer(
    time: Res<Time>,
    mut ui_state: ResMut<MainLobbyUiState>,
    mut footers: Query<&mut MainPanelFooter>,
    mut animators: Query<&mut UiPanelAnimator>,
    mut visibility: Query<&mut Visibility>,
    mut nodes: Query<&mut Node>,
) {
    for mut footer in &mut footers {
        if !footer.initialized {
            footer.initialized = true;
            let expanded = footer.pose == MainPanelFooterPose::Expanded;
            BoundUiPanel::set_entity_active(footer.holder, expanded, &mut visibility, &mut nodes);
            BoundUiPanel::set_entity_active(
                footer.hide_button,
                expanded,
                &mut visibility,
                &mut nodes,
            );
            BoundUiPanel::set_entity_active(
                footer.show_button,
                !expanded,
                &mut visibility,
                &mut nodes,
            );
            // Initial collapsed mode uses the prefab chat pose, exactly as InitMainBottom.
            // A rebuilt panel restores the final sampled pose of the actual prior transition.
            let clips = match footer.pose {
                MainPanelFooterPose::PrefabCollapsed => None,
                MainPanelFooterPose::Expanded => Some(true),
                MainPanelFooterPose::Collapsed => Some(false),
            };
            if let (Some(expanded), Some(entity)) = (clips, footer.animator)
                && let Ok(mut animator) = animators.get_mut(entity)
            {
                let clips = main_panel_footer_clips(&animator, expanded);
                if !animator.seek_clips(clips, f32::MAX, false) {
                    warn!("MainPanel footer cannot restore missing APK chat transition {clips:?}");
                }
            }
        }

        let holder = footer.holder;
        let hide_button = footer.hide_button;
        let show_button = footer.show_button;
        let mut completed_state = None;
        // Native callbacks start a coroutine on every click, including a reverse click
        // before the prior wait completes. Each wait retains its own visibility change.
        footer.transitions.retain_mut(|transition| {
            transition.elapsed_secs += time.delta_secs().max(0.0);
            if transition.elapsed_secs + 1e-6 < MAIN_PANEL_FOOTER_WAIT_SECS {
                return true;
            }
            if !transition.expanded {
                BoundUiPanel::set_entity_active(holder, false, &mut visibility, &mut nodes);
                BoundUiPanel::set_entity_active(hide_button, false, &mut visibility, &mut nodes);
            }
            BoundUiPanel::set_entity_active(
                show_button,
                !transition.expanded,
                &mut visibility,
                &mut nodes,
            );
            completed_state = Some(transition.expanded);
            false
        });
        if let Some(expanded) = completed_state {
            footer.pose = if expanded {
                MainPanelFooterPose::Expanded
            } else {
                MainPanelFooterPose::Collapsed
            };
            ui_state.footer_pose = footer.pose;
        }
    }
}

fn handle_lobby_widget_events(
    mut text_edits: MessageReader<UiTextInputChanged>,
    mut sliders: MessageReader<UiSliderChanged>,
    mut toggles: MessageReader<UiToggleChanged>,
    mut profile: ResMut<PlayerProfileSave>,
    profile_storage: Res<PlayerProfileStorage>,
    mut ui_state: ResMut<MainLobbyUiState>,
) {
    for ev in text_edits.read() {
        match ev.tag.as_str() {
            "establish_callsign"
                if ui_state.active_tab == LobbyTab::Establish && ui_state.force_create =>
            {
                ui_state.begin_establish_preview(&profile);
                // Only creation exposes a nickname field; remodel leaves the owned name intact.
                profile.role_name = ev.value.clone();
            }
            "role_rename_inp" => {
                ui_state.role_input_text = ev.value.clone();
            }
            "chat_msg_inp" => {
                ui_state.chat_input_text = ev.value.clone();
            }
            "cdk_redeem_inp" => {
                ui_state.cdk_input_text = ev.value.clone();
            }
            _ => {}
        }
    }
    let mut settings_changed = false;
    for ev in sliders.read() {
        match ev.tag.as_str() {
            "music_vol" => {
                profile.music_volume = ev.value.clamp(0.0, 1.0);
                settings_changed = true;
            }
            "sfx_vol" => {
                profile.sfx_volume = ev.value.clamp(0.0, 1.0);
                settings_changed = true;
            }
            key if key.starts_with("native_setting:") => {
                crate::settings::set_slider(&mut profile, key.trim_start_matches("native_setting:"), ev.value);
                settings_changed = true;
            }
            _ => {}
        }
    }
    if settings_changed && let Err(error) = profile.save_to_disk(&profile_storage.0) {
        ui_state.status_toast = format!("Settings could not be saved: {error}");
        ui_state.dirty = true;
    }
    for ev in toggles.read() {
        match ev.tag.as_str() {
            "a11y_high_contrast" => profile.high_contrast_hud = ev.active,
            "a11y_control_hints" => profile.show_control_hints = ev.active,
            _ => {}
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct LobbyUiReadCtx<'w> {
    pub(crate) asset_server: Res<'w, AssetServer>,
    pub(crate) configs: Res<'w, GameConfigs>,
    pub(crate) l10n: Res<'w, LocalizationDb>,
    pub(crate) prefs: Res<'w, PlayerSessionPrefs>,
    pub(crate) profile: Res<'w, PlayerProfileSave>,
    pub(crate) manifest: Res<'w, crate::config::AssetManifest>,
    pub(crate) hero_rt: Option<Res<'w, LobbyHeroPortraitRt>>,
    pub(crate) net_client: Option<Res<'w, NetClientState>>,
    pub(crate) client_gs: Option<Res<'w, crate::net::gs::Client2Gs>>,
    pub(crate) role_mgr: Option<Res<'w, crate::role_mgr::RoleMgr>>,
    pub(crate) store_mgr: Option<Res<'w, crate::store_mgr::StoreMgr>>,
    pub(crate) chat_mgr: Option<Res<'w, crate::chat_mgr::ChatMgr>>,
}

fn rebuild_main_lobby_ui_if_dirty(
    mut commands: Commands,
    mut ui_state: ResMut<MainLobbyUiState>,
    existing_q: Query<Entity, (With<LobbyUiRoot>, Without<ChildOf>)>,
    windows: Query<&Window>,
    ctx: LobbyUiReadCtx,
    state: Res<State<AppState>>,
) {
    if !ui_state.dirty {
        return;
    }
    ui_state.dirty = false;

    for e in &existing_q {
        commands.entity(e).try_despawn();
    }
    let battle = *state.get() == AppState::InGame;
    if battle && ui_state.active_tab != LobbyTab::Settings { return; }

    let font = FontSource::sans_serif();
    let win_size = windows
        .iter()
        .next()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));

    let fit_scale = compute_panel_fit_scale(1920.0, 1080.0, win_size, true);
    let root_bg = if matches!(
        ui_state.active_tab,
        LobbyTab::Overview | LobbyTab::Native(NativeLobbyPanel::Chat)
    ) {
        Color::NONE
    } else {
        Color::srgb(0.03, 0.04, 0.06)
    };
    let root_e = commands
        .spawn((
            LobbyUiRoot,
            DespawnOnExit(*state.get()),
            GlobalZIndex(if battle { 100 } else { 0 }),
            if battle { Pickable::default() } else { Pickable::IGNORE },
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(root_bg),
        ))
        .with_children(|root| {
            root.spawn((
                UiPanelFrame {
                    ref_w: 1920.0,
                    ref_h: 1080.0,
                    fullscreen: true,
                },
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(1920.0 * fit_scale),
                    height: Val::Px(1080.0 * fit_scale),
                    overflow: Overflow::visible(),
                    ..default()
                },
            ))
            .with_children(|stage| {
                match ui_state.active_tab {
                    LobbyTab::Overview => {
                        spawn_overview_main_panel(stage, &ui_state, &ctx, win_size, &font)
                    }
                    LobbyTab::Establish => {
                        spawn_establish_tab_panel(stage, &ui_state, &ctx, win_size, &font)
                    }
                    LobbyTab::Armory => spawn_armory_tab_panel(stage, &ctx, win_size, &font),
                    LobbyTab::Settings => {
                        spawn_settings_tab_panel(stage, &ui_state, &ctx, win_size, &font);
                        if ui_state.language_modal_open {
                            crate::ui::language_panel::spawn_native_language_modal(
                                stage,
                                &ctx.asset_server,
                                &ctx.l10n,
                                win_size,
                                &font,
                            );
                        }
                    }
                    LobbyTab::Native(panel) => lobby_panels::spawn_native_lobby_panel(
                        stage, panel, &ui_state, &ctx, win_size, &font,
                    ),
                }
            });
        })
        .id();
    let _ = root_e;
}

fn bridge_lobby_toast_to_alert_box(
    mut ui_state: ResMut<MainLobbyUiState>,
    mut alert_mgr: ResMut<crate::ui::alert_box::AlertMgr>,
) {
    if !ui_state.status_toast.is_empty() {
        let msg = std::mem::take(&mut ui_state.status_toast);
        alert_mgr.show(msg);
    }
}

fn spawn_overview_main_panel(
    root: &mut ChildSpawnerCommands,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    let mut doc_opt = load_ui_panel_doc("ui_panels/MainPanel.json").ok();
    if let Some(ref mut doc) = doc_opt {
        if ctx.l10n.selected_lang_index >= 0
            && let Some(laxin) = find_panel_node_mut(&mut doc.root, "btn_laxin")
            && let Some(txt) = find_panel_node_mut(laxin, "text")
            && let Some(crate::ui::panel_loader::UiPanelGraphicDto::Text { ref mut text, .. }) =
                txt.graphic
        {
            *text = "Invite Event".to_owned();
        }
        if ui_state.emote_drawer_open {
            let mut extra_icons = Vec::new();
            let actions: Vec<_> = ctx.configs.action_cfgs.iter().take(6).collect();
            if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_action")
                && let Some(content) = find_panel_node_mut(scp, "content")
                && let Some(template) = find_panel_node_dto(content, "m_cell").cloned()
            {
                let mut rebuilt = Vec::new();
                for (idx, act) in actions.iter().enumerate() {
                    let mut cell = template.clone();
                    lobby_panels::clear_cloned_go_refs_recursive(&mut cell);
                    cell.name = format!("emote_cell_{idx}");
                    cell.active_self = true;
                    cell.is_interactive = true;
                    cell.widget_kind = Some("Button".to_owned());
                    let col = (idx % 2) as f32;
                    let row = (idx / 2) as f32;
                    crate::ui::panel_loader::shift_node_subtree(&mut cell, col * 96.0, row * 102.0);
                    lobby_panels::set_node_text(&mut cell, "m_name", &format!("Pose {}", idx + 1));
                    let icon = crate::store_mgr::StoreMgr::resolve_category_icon(
                        crate::store_mgr::StoreCategory::Actions,
                        act.id,
                        &act.icon,
                    )
                    .unwrap_or_else(|| "ui/icons/dongzuo/dz_haikenv.png".to_owned());
                    extra_icons.push((cell.name.clone(), icon));
                    rebuilt.push(cell);
                }
                content.children = rebuilt;
            }
            for (cell_name, icon) in extra_icons {
                if let Some(cell) = find_panel_node_mut(&mut doc.root, &cell_name) {
                    lobby_panels::set_doc_node_icon_in_node(&mut doc.textures, cell, "m_icon", &icon);
                }
            }
        }
        lobby_panels::mark_nodes_interactive_recursive(
            &mut doc.root,
            &["m_head_icon", "m_touxiangk", "txt_player_name", "txt_id"],
        );
        if let Some(ding) = find_panel_node_mut(&mut doc.root, "m_ding")
            && let Some(zuo) = find_panel_node_mut(ding, "zuo")
            && let Some(outer_head) = find_panel_node_mut(zuo, "head")
            && let Some(inner_head) = find_panel_node_mut(outer_head, "head")
        {
            inner_head.is_interactive = true;
            inner_head.widget_kind = Some("Button".to_owned());
        }
    }
    let ref_w = doc_opt
        .as_ref()
        .map(|d| d.reference_width.max(64.0))
        .unwrap_or(1920.0);
    let ref_h = doc_opt
        .as_ref()
        .map(|d| d.reference_height.max(64.0))
        .unwrap_or(1080.0);
    let fit_scale = doc_opt
        .as_ref()
        .map(|doc| compute_panel_canvas_metrics(doc, win_size, true).scale)
        .unwrap_or_else(|| compute_panel_fit_scale(ref_w, ref_h, win_size, true));

    let srv_name = ctx
        .configs
        .active_server(ctx.prefs.selected_server_idx)
        .map(|s| {
            s.name
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_else(|| "Lite_review".to_owned());

    let mut text_overrides = HashMap::new();
    text_overrides.insert("txt_player_name".to_owned(), ctx.profile.role_name.clone());
    text_overrides.insert("ID".to_owned(), "ID".to_owned());
    text_overrides.insert("txt_id".to_owned(), ctx.profile.role_preset_id.to_string());
    text_overrides.insert("txt_gold".to_owned(), ctx.profile.gold.to_string());
    text_overrides.insert("txt_coupons".to_owned(), ctx.profile.coupons.to_string());
    text_overrides.insert("txt_myq".to_owned(), ctx.profile.diamond.to_string());
    text_overrides.insert(
        "txt_mail_count".to_owned(),
        ctx.profile.lobby_meta.unclaimed_mail_count().to_string(),
    );
    text_overrides.insert(
        "txt_epithet".to_owned(),
        ctx.profile.lobby_meta.active_title.clone(),
    );
    text_overrides.insert("txt_current_server".to_owned(), srv_name);
    let personal_island_label = {
        let spec = crate::world_physics::map_world_spec(crate::world_physics::PERSONAL_ISLAND_MAP_ID);
        let lang_code = ctx
            .l10n
            .active_language()
            .map(|e| e.gme_language_type.to_ascii_lowercase())
            .unwrap_or_default();
        if lang_code.starts_with("uk") || lang_code.starts_with("ua") {
            spec.name_ua
        } else if lang_code.starts_with("ru") {
            spec.name_ru
        } else if lang_code.starts_with("zh") || lang_code.starts_with("cn") {
            spec.name_cn
        } else {
            spec.name_en
        }
    };
    text_overrides.insert("txt_cheku".to_owned(), personal_island_label.to_owned());
    let chat_banner = ctx
        .profile
        .lobby_meta
        .chat_history
        .last()
        .map(|entry| format!("[{}] {}", entry.sender, entry.text))
        .unwrap_or_else(|| "Welcome to Survival Island.".to_owned());
    text_overrides.insert("txt_chat".to_owned(), chat_banner);

    // Keep authentic 1:1 MainPanel chrome (`m_ding`, `m_zuobian`, `m_zuoxia`, `m_youshangjiao`,
    // `m_youxiajiao`, `down`); hide only inactive popups, red-dot badges, and GM test widgets.
    // Note: `btn_hide`/`btn_show`/`m_btns_holder` are toggled runtime-side via `MainPanelFooter`
    // rather than `hidden_nodes` so layout-group reflow never shifts `btn_rank..btn_skinupgrade`
    // into `btn_hide`'s slot.
    let unclaimed_mail = ctx.profile.lobby_meta.unclaimed_mail_count();
    let unclaimed_ach = ctx
        .configs
        .achievement_tasks
        .iter()
        .take(12)
        .any(|t| !ctx.profile.lobby_meta.claimed_achievement_ids.contains(&t.id));
    let unclaimed_gift = ctx.profile.lobby_meta.claimed_daily_gifts.len() < 5;
    let unclaimed_act = ctx.profile.lobby_meta.signed_in_days.len() < 7;

    let hidden_nodes = HashSet::from([
        "m_posture_tip".to_owned(),
        "btn_Gm".to_owned(),
        "btn_Back_to_game".to_owned(),
        if ui_state.emote_drawer_open {
            "__keep_m_action__"
        } else {
            "m_action"
        }
        .to_owned(),
        if ui_state.emote_drawer_open {
            "__keep_scp_action__"
        } else {
            "scp_action"
        }
        .to_owned(),
        "btn_pay_activity".to_owned(),
        "m_pay_activity".to_owned(),
        "m_lucky_activities".to_owned(),
        "m_Nostalgia".to_owned(),
        "btn_openserver".to_owned(),
        "btn_worldcup2022".to_owned(),
        "btn_vivoright".to_owned(),
        "btn_Shoujihyz".to_owned(),
        "btn_verifyCode".to_owned(),
        "btn_QQGame".to_owned(),
        "btn_huya".to_owned(),
        "btn_oldUser".to_owned(),
        "btn_panelJump".to_owned(),
        "btn_qitianle".to_owned(),
        "btn_cj".to_owned(),
        "m_skin_red".to_owned(),
        if unclaimed_mail == 0 {
            "m_email_red"
        } else {
            "__keep_email_red__"
        }
        .to_owned(),
        "m_community_red".to_owned(),
        "m_teQuanDingYue_red".to_owned(),
        "m_yueka_red".to_owned(),
        "m_vip_red".to_owned(),
        "m_pass_red".to_owned(),
        "m_mainstore_red".to_owned(),
        "m_shop_red".to_owned(),
        "m_rank_red".to_owned(),
        "m_talent_red".to_owned(),
        "m_lantu_red".to_owned(),
        "m_cheku_red".to_owned(),
        "m_friend_red".to_owned(),
        "m_union_red".to_owned(),
        if unclaimed_mail == 0 {
            "m_mail_num"
        } else {
            "__keep_mail_num__"
        }
        .to_owned(),
        "btn_bluediamond".to_owned(),
        "m_bdtips".to_owned(),
        "m_qqgametips".to_owned(),
        "btn_download".to_owned(),
        "m_headk_red".to_owned(),
        "m_face_red".to_owned(),
        "m_download_red".to_owned(),
        if unclaimed_gift {
            "__keep_daily_gift_red__"
        } else {
            "m_DailyGiftReddot"
        }
        .to_owned(),
        if unclaimed_gift {
            "__keep_daily_gift_red2__"
        } else {
            "DailyGiftReddot"
        }
        .to_owned(),
        "m_laxinReddot".to_owned(),
        "m_shequ_redimage".to_owned(),
        "m_Vip_red_yuekan".to_owned(),
        "m_Vip_red".to_owned(),
        "m_red".to_owned(),
        "m_Ladder_red".to_owned(),
        if unclaimed_act {
            "__keep_activity_red__"
        } else {
            "m_activityreddot"
        }
        .to_owned(),
        "m_store_red".to_owned(),
        "m_red_union".to_owned(),
        "m_red_dot_chat".to_owned(),
        if unclaimed_ach {
            "__keep_ach_red__"
        } else {
            "m_Achievement_Red"
        }
        .to_owned(),
        "m_competition_red".to_owned(),
        "m_firepowerRedDot".to_owned(),
        "m_communityServerRedDot".to_owned(),
        "m_NostalgiaServerRedDot".to_owned(),
        "m_lobbymarket_red".to_owned(),
        "m_oldUser_red".to_owned(),
        "m_qitianle_red".to_owned(),
        "m_bluevipIcon".to_owned(),
    ]);

    let interactive_whitelist = Some(HashSet::from([
        "btn_start_game".to_owned(),
        "btn_setting".to_owned(),
        "btn_shop".to_owned(),
        "btn_mainstore".to_owned(),
        "btn_lantu".to_owned(),
        "btn_cheku".to_owned(),
        "btn_skinupgrade".to_owned(),
        "btn_show".to_owned(),
        "btn_hide".to_owned(),
        "btn_face".to_owned(),
        "btn_Achievement".to_owned(),
        "btn_chat".to_owned(),
        "head".to_owned(),
        "m_head_icon".to_owned(),
        "m_touxiangk".to_owned(),
        "txt_player_name".to_owned(),
        "txt_id".to_owned(),
        "btn_talent".to_owned(),
        "btn_server".to_owned(),
        "btn_rank".to_owned(),
        "btn_competition".to_owned(),
        "btn_firepower".to_owned(),
        "btn_communityServer".to_owned(),
        "btn_huaijiufu".to_owned(),
        "btn_email".to_owned(),
        "btn_gold".to_owned(),
        "btn_coupons".to_owned(),
        "btn_myq".to_owned(),
        "btn_pass_check".to_owned(),
        "btn_firstpunch".to_owned(),
        "btn_Vip".to_owned(),
        "btn_yuekan".to_owned(),
        "btn_teQuanDingYue".to_owned(),
        "btn_help".to_owned(),
        "btn_community".to_owned(),
        "btn_friend".to_owned(),
        "btn_union".to_owned(),
        "btn_dailygift".to_owned(),
        "btn_laxin".to_owned(),
        "btn_active".to_owned(),
        "btn_actMgrStore".to_owned(),
        "btn_action".to_owned(),
        "emote_cell_0".to_owned(),
        "emote_cell_1".to_owned(),
        "emote_cell_2".to_owned(),
        "emote_cell_3".to_owned(),
        "emote_cell_4".to_owned(),
        "emote_cell_5".to_owned(),
    ]));

    if let Some(ref doc) = doc_opt {
        let mut opts = UiRetainedOptions {
            fullscreen: true,
            viewport_size: Some(win_size),
            fit_scale,
            localize_text: true,
            preview_mode: false,
            text_overrides,
            hidden_nodes,
            passthrough_nodes: HashSet::from(["m_bg".to_owned(), "m_hero_space".to_owned()]),
            interactive_whitelist,
            ..default()
        };
        opts.hide_offscreen_nodes = true;
        let bound =
            spawn_retained_panel_into(root, doc, &ctx.asset_server, Some(&ctx.l10n), font, &opts);
        lobby_panels::bind_main_panel(&bound, root.commands());
        if let Some(entity) = bound.by_canvas_path("")
            && let Some(footer) = MainPanelFooter::from_panel(&bound, ui_state.footer_pose)
        {
            let expanded = ui_state.footer_pose == MainPanelFooterPose::Expanded;
            lobby_panels::set_active(&mut root.commands(), footer.holder, expanded);
            lobby_panels::set_active(&mut root.commands(), footer.hide_button, expanded);
            lobby_panels::set_active(&mut root.commands(), footer.show_button, !expanded);
            root.commands().entity(entity).insert(footer);
        } else {
            warn!("MainPanel footer GameObjectData slots 92, 94 or 116 are missing");
        }

        // Sync top-left avatar (`m_head_icon`) and avatar frame (`m_touxiangk`) from RoleMgr.
        if let Some(head_e) = bound.first("m_head_icon") {
            let icon_path = ctx
                .role_mgr
                .as_deref()
                .map(|rm| rm.resolve_avatar_icon(&ctx.configs))
                .unwrap_or_else(|| ctx.configs.default_role_head_asset_path(ctx.profile.sex_male));
            let mut img = ImageNode::new(ctx.asset_server.load(icon_path));
            img.image_mode = NodeImageMode::Stretch;
            root.commands().entity(head_e).insert(img);
        }
        if let Some(frame_e) = bound.first("m_touxiangk")
            && let Some(frame_path) = ctx
                .role_mgr
                .as_deref()
                .and_then(|rm| rm.resolve_frame_icon(&ctx.configs))
        {
            let mut img = ImageNode::new(ctx.asset_server.load(frame_path));
            img.image_mode = NodeImageMode::Stretch;
            root.commands().entity(frame_e).insert(img);
        }
    }
}

fn spawn_establish_tab_panel(
    root: &mut ChildSpawnerCommands,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    let is_create_mode = ui_state.force_create;
    let mut doc_opt = load_ui_panel_doc("ui_panels/EstablishPanel.json").ok();
    if let Some(ref mut doc) = doc_opt {
        lobby_panels::frame_hero_portrait_nodes(&mut doc.root, [760.0, 60.0, 768.0, 960.0]);
    }
    let choices = doc_opt
        .as_mut()
        .map(|doc| instantiate_establish_choices(doc, &ctx.configs, &ctx.profile))
        .unwrap_or_default();
    let ref_w = doc_opt
        .as_ref()
        .map(|d| d.reference_width.max(64.0))
        .unwrap_or(1920.0);
    let ref_h = doc_opt
        .as_ref()
        .map(|d| d.reference_height.max(64.0))
        .unwrap_or(1080.0);
    let fit_scale = doc_opt
        .as_ref()
        .map(|doc| compute_panel_canvas_metrics(doc, win_size, true).scale)
        .unwrap_or_else(|| compute_panel_fit_scale(ref_w, ref_h, win_size, true));

    let mut render_targets = HashMap::new();
    if let Some(ref rt) = ctx.hero_rt {
        render_targets.insert("m_hero_tex".to_owned(), rt.0.clone());
    }

    let mut text_overrides = HashMap::new();
    text_overrides.insert(
        "txt_consum".to_owned(),
        ctx.configs.recreate_role_money().to_string(),
    );

    let mut whitelist = HashSet::from([
        "btn_close".to_owned(),
        "btn_creat".to_owned(),
        "btn_name".to_owned(),
        "btn_male".to_owned(),
        "btn_female".to_owned(),
        "btn_reset_role".to_owned(),
    ]);
    for (choice_name, _) in &choices {
        whitelist.insert(choice_name.clone());
    }
    let interactive_whitelist = Some(whitelist);

    let mut hidden_nodes = HashSet::from(["m_cell".to_owned(), "m_cell_1".to_owned()]);
    // Mirror `EstablishPanel.onShow(type)`: type 1 = mandatory creation (`btn_creat`),
    // type 2 = lobby remodel (`btn_reset_role` + `btn_close` + 3000 gold cost).
    if is_create_mode {
        hidden_nodes.insert("btn_reset_role".to_owned());
        hidden_nodes.insert("btn_close".to_owned());
    } else {
        hidden_nodes.insert("btn_creat".to_owned());
        hidden_nodes.insert("inp_inputName".to_owned());
        hidden_nodes.insert("btn_name".to_owned());
    }

    if let Some(ref doc) = doc_opt {
        let mut opts = UiRetainedOptions {
            fullscreen: true,
            viewport_size: Some(win_size),
            fit_scale,
            localize_text: true,
            preview_mode: false,
            text_overrides,
            hidden_nodes,
            passthrough_nodes: HashSet::from(["m_hero_tex".to_owned()]),
            interactive_whitelist,
            render_targets,
            ..default()
        };
        opts.hide_offscreen_nodes = true;
        let bound =
            spawn_retained_panel_into(root, doc, &ctx.asset_server, Some(&ctx.l10n), font, &opts);

        prepare_establish_panel_widgets(&bound, ctx.profile.sex_male, &mut root.commands());
        bind_establish_name_input(
            &bound,
            doc,
            &ctx.profile.role_name,
            &ctx.l10n,
            &ctx.configs,
            &mut root.commands(),
        );
        for (name, action) in choices {
            for &entity in bound.all(&name) {
                for target in bound.subtree_entities(entity) {
                    root.commands().entity(target).insert((
                        Pickable::default(),
                        Button,
                        Hovered::default(),
                        action,
                        observe(on_lobby_action),
                    ));
                }
            }
        }
    }
}

// Clone the APK cell hierarchy rather than rebuilding its art, padding and selection overlays.
fn instantiate_establish_choices(
    doc: &mut UiPanelDoc,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
) -> Vec<(String, LobbyAction)> {
    let roles: Vec<_> = configs
        .establish_roles
        .iter()
        .filter(|r| r.sex == profile.sex_male)
        .collect();
    let active = roles
        .iter()
        .copied()
        .find(|r| r.id == profile.role_preset_id)
        .or_else(|| roles.first().copied());
    let role_choices: Vec<_> = roles
        .iter()
        .map(|role| {
            (
                format!("role_choice_{}", role.id),
                configs.starter_icon_asset_path(&role.icon),
                active.is_some_and(|a| a.id == role.id),
                LobbyAction::SelectEstablishRole(role.id),
            )
        })
        .collect();
    let mut actions =
        instantiate_establish_strip(doc, "scp_role", "m_cell", "m_role_face_icon", role_choices);
    if let Some(role) = active {
        let hair_idx = role
            .head
            .iter()
            .position(|&id| id == profile.head_item_id)
            .unwrap_or_else(|| profile.hair_variant_idx % role.head.len().max(1));
        let choices = role
            .head
            .iter()
            .enumerate()
            .map(|(idx, &head)| {
                (
                    format!("hair_choice_{idx}"),
                    configs.item_icon_asset_path(head).unwrap_or_default(),
                    idx == hair_idx,
                    LobbyAction::SelectEstablishHair(idx, head),
                )
            })
            .collect();
        actions.extend(instantiate_establish_strip(
            doc,
            "scp_hair",
            "m_cell_1",
            "m_hair_icon",
            choices,
        ));
        actions.extend(instantiate_establish_colors(
            doc,
            configs,
            "m_skin_colors",
            &role.skin_color,
            profile.skin_color_id,
            LobbyAction::SelectSkinColorId,
        ));
        if let Some(group) = role
            .hair_color
            .get(hair_idx)
            .or_else(|| role.hair_color.first())
        {
            actions.extend(instantiate_establish_colors(
                doc,
                configs,
                "m_hair_colors",
                &group.colorlist,
                profile.hair_color_id,
                LobbyAction::SelectHairColorId,
            ));
        }
    }
    actions
}

fn instantiate_establish_colors(
    doc: &mut UiPanelDoc,
    configs: &GameConfigs,
    name: &str,
    ids: &[i32],
    selected: i32,
    action: fn(i32) -> LobbyAction,
) -> Vec<(String, LobbyAction)> {
    let Some(row) = find_panel_node_mut(&mut doc.root, name) else {
        return Vec::new();
    };
    let mut actions = Vec::new();
    for (idx, toggle) in row.children.iter_mut().enumerate() {
        let Some(&id) = ids.get(idx) else {
            toggle.active_self = false;
            continue;
        };
        toggle.active_self = true;
        if let Some(check) = find_panel_node_mut(toggle, "Checkmark") {
            check.active_self = id == selected;
        }
        if let Some(color) = find_panel_node_mut(toggle, "m_color") {
            let key = format!("{name}_choice_{id}");
            color.name = key.clone();
            color.is_interactive = true;
            color.widget_kind = Some("Button".to_owned());
            if let Some(UiPanelGraphicDto::Image { color, .. }) = &mut color.graphic
                && let Some(config) = configs.skin_color_by_id(id)
            {
                *color = Srgba::from(parse_hex_rgb(if config.show_color.is_empty() {
                    &config.color1
                } else {
                    &config.show_color
                }))
                .to_f32_array();
            }
            actions.push((key, action(id)));
        }
    }
    actions
}

fn instantiate_establish_strip(
    doc: &mut UiPanelDoc,
    scroll_name: &str,
    template_name: &str,
    icon_name: &str,
    choices: Vec<(String, String, bool, LobbyAction)>,
) -> Vec<(String, LobbyAction)> {
    let Some(scroll) = find_panel_node_mut(&mut doc.root, scroll_name) else {
        return Vec::new();
    };
    let cell_size = scroll
        .widget_props
        .as_ref()
        .and_then(|props| props.scroll_cell_size);
    let Some(content) = find_panel_node_mut(scroll, "content") else {
        return Vec::new();
    };
    let Some(template) = find_panel_node_dto(content, template_name).cloned() else {
        return Vec::new();
    };
    let width = cell_size.map_or(template.canvas_rect[2], |size| size[0]);
    content.children.clear();
    content.canvas_rect[2] = width * choices.len() as f32;
    if let Some(rect) = &mut content.canvas_render_rect {
        rect[2] = content.canvas_rect[2];
    }
    let mut actions = Vec::new();
    for (idx, (name, path, selected, action)) in choices.into_iter().enumerate() {
        let mut cell = template.clone();
        // UIScrollPanel uses its serialized CellSize; artwork bounds can be wider.
        let delta = [
            content.canvas_rect[0] - template.canvas_rect[0] + idx as f32 * width,
            content.canvas_rect[1] - template.canvas_rect[1],
        ];
        fn move_clone(node: &mut UiPanelNodeDto, delta: [f32; 2]) {
            // A clone has a distinct runtime identity; never overwrite source PPtr bindings.
            node.go_ref = None;
            for axis in 0..2 {
                node.canvas_rect[axis] += delta[axis];
                if let Some(rect) = &mut node.canvas_render_rect {
                    rect[axis] += delta[axis];
                }
            }
            for child in &mut node.children {
                move_clone(child, delta);
            }
        }
        move_clone(&mut cell, delta);
        cell.name = name.clone();
        cell.active_self = true;
        cell.is_interactive = true;
        cell.widget_kind = Some("Button".to_owned());
        if let Some(select) = find_panel_node_mut(&mut cell, "m_select") {
            select.active_self = selected;
        }
        if let Some(icon) = find_panel_node_mut(&mut cell, icon_name)
            && let Some(UiPanelGraphicDto::Image { texture_key, .. }) = &mut icon.graphic
        {
            *texture_key = Some(name.clone());
            doc.textures.push(UiTextureDto {
                key: name.clone(),
                asset_path: (!path.is_empty()).then_some(path),
                ..default()
            });
        }
        content.children.push(cell);
        actions.push((name, action));
    }
    actions
}

fn bind_establish_name_input(
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    current: &str,
    _l10n: &LocalizationDb,
    configs: &GameConfigs,
    commands: &mut Commands,
) {
    let Some(input) = bound.game_object_slot(1) else {
        return;
    };
    let Some(dto) = find_panel_node_dto(&doc.root, "inp_inputName") else {
        return;
    };
    let text_entity = establish_slot_child(bound, 1, "Text")
        .and_then(|entity| bound.node_text_child.get(&entity).copied());
    let props = dto.widget_props.clone().unwrap_or_default();
    if let Some(text) = text_entity {
        let initial = current.to_owned();
        commands
            .entity(text)
            .entry::<Text>()
            .and_modify(move |mut text| text.0 = initial);
    }
    let mut entity = commands.entity(input);
    entity.insert((
        Pickable::default(),
        UiTextInput {
            tag: "establish_callsign".into(),
            value: current.to_owned(),
            placeholder: String::new(),
            // onInit overrides the serialized InputField limit with cfg.Consts.
            max_len: configs.role_name_limit(),
            count_utf16_units: true,
            is_password: props.is_password,
            text_entity,
            ..default()
        },
    ));
    if let Some(placeholder) = establish_slot_child(bound, 1, "Placeholder") {
        entity.insert(UiTextInputPlaceholder(placeholder));
    }
    attach_text_input_observers(&mut entity);
}

fn establish_slot_child(bound: &BoundUiPanel, slot: usize, child: &str) -> Option<Entity> {
    let parent = bound.game_object_slot(slot)?;
    let path = bound
        .by_path
        .iter()
        .find_map(|(path, &entity)| (entity == parent).then_some(path))?;
    bound.by_canvas_path(&format!("{path}/{child}"))
}

fn prepare_establish_panel_widgets(bound: &BoundUiPanel, male: bool, commands: &mut Commands) {
    // EstablishPanel.Awake binds input, female and male to root slots 1, 6 and 9.
    // Resolve descendants from those identities so re-exported wrapper names can change.
    for (slot, selected) in [(9, male), (6, !male)] {
        for (child, show) in [("On", selected), ("Off", !selected)] {
            if let Some(entity) = establish_slot_child(bound, slot, child) {
                commands.entity(entity).insert(if show {
                    Visibility::Inherited
                } else {
                    Visibility::Hidden
                });
                commands
                    .entity(entity)
                    .entry::<Node>()
                    .and_modify(move |mut node| {
                        node.display = if show { Display::Flex } else { Display::None };
                    });
            }
        }
    }
}

fn spawn_armory_tab_panel(
    root: &mut ChildSpawnerCommands,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    lobby_panels::spawn_native_weapons_institute(root, ctx, win_size, font);
}

fn spawn_settings_tab_panel(
    root: &mut ChildSpawnerCommands,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    lobby_panels::spawn_native_settings(root, ui_state, ctx, win_size, font);
}

fn parse_hex_rgb(hex: &str) -> Color {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() >= 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return Color::srgb_u8(r, g, b);
    }
    Color::srgb(0.95, 0.72, 0.58)
}

/// Local replacement ownership follows the actual selected endpoint. Native server responses
/// determine this relationship in the original game; provisional MainPanel routing remains open.
fn activate_selected_server_role(server_id: u32, ctx: &mut LobbyActionCtx) -> bool {
    ctx.stage_state.hero_dirty |= ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
    let account = ctx.auth.account.clone();
    let has_role = ctx.profile.activate_role(&account, server_id);
    ctx.auth.server_id = server_id;
    ctx.prefs.account_name = account;
    ctx.ui_state.force_create = !has_role;
    ctx.ui_state.active_tab = if has_role {
        LobbyTab::Overview
    } else {
        LobbyTab::Establish
    };
    ctx.ui_state.begin_establish_preview(&ctx.profile);
    ctx.stage_state.hero_dirty = true;
    ctx.stage_state.socket_synced = false;
    persist_profile_with_toast(
        &ctx.profile,
        &ctx.profile_storage.0,
        &mut ctx.ui_state,
        if has_role {
            "Server character selected."
        } else {
            "Create your character for this server."
        },
    );
    has_role
}

fn dispatch_lobby_op(ctx: &mut LobbyActionCtx, op: u8, target_id: i32, param: i32, text: &str) {
    if let Some(ref mut gs) = ctx.client_gs {
        gs.send_lobby_op(op, target_id, param, text);
    } else {
        ctx.client.send_lobby_op(op, target_id, param, text);
    }
}

fn execute_lobby_action(act: LobbyAction, commands: &mut Commands, ctx: &mut LobbyActionCtx) {
    if ctx.ui_state.active_tab == LobbyTab::Establish {
        ctx.ui_state.begin_establish_preview(&ctx.profile);
    } else {
        ctx.stage_state.hero_dirty |= ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
    }
    if matches!(
        act,
        LobbyAction::RandomCallsign
            | LobbyAction::SetGenderMale(_)
            | LobbyAction::SelectEstablishRole(_)
            | LobbyAction::SelectEstablishHair(_, _)
            | LobbyAction::SelectSkinColorId(_)
            | LobbyAction::SelectHairColorId(_)
            | LobbyAction::ResetEstablishRole
            | LobbyAction::CloseEstablishPanel
            | LobbyAction::CycleBodyVariant
            | LobbyAction::CycleHeadVariant
            | LobbyAction::CycleHairVariant
            | LobbyAction::CycleEstablishPreset
            | LobbyAction::CycleSkinColor
            | LobbyAction::ConfirmCreateRole
    ) && ctx.ui_state.active_tab != LobbyTab::Establish
    {
        // A retained click can arrive after confirmation has already hidden its panel.
        return;
    }
    match act {
        LobbyAction::BeginNativeKeyEdit(id, slot) => {
            ctx.ui_state.editing_native_key = Some((id, slot));
            return;
        }
        LobbyAction::ResetNativeKeys => {
            ctx.profile.native_keybinds.clear();
            ctx.profile.keybinds = KeybindProfile::default();
            ctx.ui_state.editing_native_key = None;
            if let Err(error) = ctx.profile.save_to_disk(&ctx.profile_storage.0) {
                ctx.ui_state.status_toast = format!("Settings could not be saved: {error}");
                ctx.ui_state.dirty = true;
            }
            return;
        }
        LobbyAction::OpenWarChoice(mode) => {
            ctx.stage_state.hero_dirty |= ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
            ctx.war_choice.requested_mode = mode;
            ctx.next_state.set_if_different(AppState::WarChoice);
        }
        LobbyAction::SetNativeSetting(key, value) => {
            lobby_panels::set_native_setting(&mut ctx.profile, key, value);
            if key == "MainBottomShowMode" {
                ctx.ui_state.footer_pose = if value == 0.0 {
                    MainPanelFooterPose::Collapsed
                } else {
                    MainPanelFooterPose::Expanded
                };
            }
            if let Err(error) = ctx.profile.save_to_disk(&ctx.profile_storage.0) {
                ctx.ui_state.status_toast = format!("Settings could not be saved: {error}");
                ctx.ui_state.dirty = true;
            }
            return;
        }
        LobbyAction::AdjustNativeSlider(tag, step) => {
            let value = crate::settings::setting_value(&ctx.profile, tag) + f32::from(step) * 0.01;
            crate::settings::set_slider(&mut ctx.profile, tag, value);
            if let Err(error) = ctx.profile.save_to_disk(&ctx.profile_storage.0) {
                ctx.ui_state.status_toast = format!("Settings could not be saved: {error}");
                ctx.ui_state.dirty = true;
            }
            return;
        }
        LobbyAction::OpenNativePanel(panel) => {
            if load_ui_panel_doc(&format!("ui_panels/{}.json", panel.name())).is_err() {
                ctx.ui_state.status_toast = format!("{} is unavailable.", panel.label());
            } else {
                ctx.stage_state.hero_dirty |=
                    ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
                ctx.ui_state.active_tab = LobbyTab::Native(panel);
                ctx.ui_state.native_panel_page = panel.default_page();
                ctx.ui_state.native_secondary_idx = 0;
                ctx.ui_state.store_selected_instance = None;
                if panel == NativeLobbyPanel::Store
                    && let Some(ref mut sm) = ctx.store_mgr
                {
                    sm.store_category =
                        crate::store_mgr::StoreCategory::from_page(panel.default_page());
                    sm.selected_instance_id = None;
                } else if panel == NativeLobbyPanel::RoleRename {
                    ctx.ui_state.role_input_text = ctx.profile.role_name.clone();
                } else if panel == NativeLobbyPanel::Mail && ctx.ui_state.selected_mail_id == 0 {
                    ctx.ui_state.selected_mail_id = 1;
                }
                ctx.ui_state.status_toast.clear();
            }
        }
        LobbyAction::OpenStoreVehicles => {
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::Store);
            ctx.ui_state.native_panel_page = 12;
            ctx.ui_state.native_secondary_idx = 0;
            ctx.ui_state.store_selected_instance = None;
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.store_category = crate::store_mgr::StoreCategory::Swim;
                sm.store_sub_tab = 3;
                sm.selected_instance_id = None;
            }
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::ShowLobbyHelp => {
            ctx.ui_state.help_topic_id = 0;
            ctx.ui_state.help_return_panel = match ctx.ui_state.active_tab {
                LobbyTab::Native(p) if p != NativeLobbyPanel::Help => Some(p),
                _ => None,
            };
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::Help);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::ToggleEmoteDrawer => {
            ctx.ui_state.emote_drawer_open = !ctx.ui_state.emote_drawer_open;
        }
        LobbyAction::PlayLobbyEmote(action_id) => {
            if let Some(ref mut rm) = ctx.role_mgr {
                let dur = ctx
                    .configs
                    .action_cfgs
                    .iter()
                    .find(|a| a.id == action_id)
                    .map(|a| a.time)
                    .unwrap_or(5.0);
                rm.trigger_emote(action_id, dur);
            }
            ctx.ui_state.emote_drawer_open = false;
            ctx.ui_state.status_toast = format!("Playing pose #{action_id}");
        }
        LobbyAction::SelectRoleInfoTab(tab) => {
            if let Some(ref mut rm) = ctx.role_mgr {
                rm.role_info_tab = tab;
            }
        }
        LobbyAction::OpenRoleInfoChange(tab) => {
            if let Some(ref mut rm) = ctx.role_mgr {
                rm.pending_change_tab = tab;
                rm.pending_avatar_id = Some(rm.info.avatar_id);
                rm.pending_frame_id = Some(rm.info.avatar_frame_id);
            }
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::RoleInfoChange);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::SelectRoleChangeTab(tab) => {
            if let Some(ref mut rm) = ctx.role_mgr {
                rm.pending_change_tab = tab;
            }
        }
        LobbyAction::PickPendingRoleAsset(asset_id) => {
            if let Some(ref mut rm) = ctx.role_mgr {
                match rm.pending_change_tab {
                    1 => rm.pending_frame_id = Some(asset_id),
                    2 => {
                        rm.toggle_showcase_achievement(asset_id, &mut ctx.profile);
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            &format!("Updated showcase achievement #{asset_id}."),
                        );
                    }
                    _ => rm.pending_avatar_id = Some(asset_id),
                }
            }
        }
        LobbyAction::SubmitRoleInfoChange => {
            if let Some(ref mut rm) = ctx.role_mgr {
                if let Some(av) = rm.pending_avatar_id {
                    rm.select_avatar(av, &mut ctx.profile);
                }
                if let Some(fr) = rm.pending_frame_id {
                    rm.select_frame(fr, &mut ctx.profile);
                }
            }
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::RoleInfo);
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Saved survivor portrait & frame!",
            );
        }
        LobbyAction::CancelRoleInfoChange => {
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::RoleInfo);
        }
        LobbyAction::ConfirmRoleRename => {
            let max_len = ctx.configs.role_name_limit();
            let raw = ctx.ui_state.role_input_text.clone();
            let res = if let Some(ref mut rm) = ctx.role_mgr {
                rm.apply_rename(&raw, max_len, &mut ctx.profile)
            } else {
                let t = raw.trim().to_owned();
                if t.is_empty() {
                    Err("Role name cannot be empty.".to_owned())
                } else {
                    ctx.profile.role_name = t.clone();
                    Ok(t)
                }
            };
            match res {
                Ok(new_name) => {
                    ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::RoleInfo);
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        &format!("Renamed survivor to {new_name}!"),
                    );
                }
                Err(err) => {
                    ctx.ui_state.status_toast = err;
                }
            }
        }
        LobbyAction::ToggleHideBackpack => {
            let hidden = if let Some(ref mut rm) = ctx.role_mgr {
                rm.toggle_hide_backpack(&mut ctx.profile)
            } else {
                ctx.profile.lobby_meta.hide_backpack = !ctx.profile.lobby_meta.hide_backpack;
                ctx.profile.lobby_meta.hide_backpack
            };
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                if hidden {
                    "Backpack hidden on profile."
                } else {
                    "Backpack visible on profile."
                },
            );
            if ctx.ui_state.active_tab == LobbyTab::Native(NativeLobbyPanel::Store) {
                return;
            }
        }
        LobbyAction::CopyRoleId => {
            let rid = ctx
                .role_mgr
                .as_deref()
                .map(|r| r.info.role_id)
                .unwrap_or(100_042_001);
            ctx.ui_state.status_toast = format!("Copied Survivor ID #{rid}");
        }
        LobbyAction::SetNativePanelPage(page) => {
            ctx.ui_state.native_panel_page = page;
            ctx.ui_state.native_secondary_idx = 0;
            ctx.ui_state.store_selected_instance = None;
            if ctx.ui_state.active_tab == LobbyTab::Native(NativeLobbyPanel::Chat)
                && let Some(ref mut cm) = ctx.chat_mgr
            {
                let ch = crate::chat_mgr::ChatChannel::from_u8(page.clamp(0, 7) as u8);
                cm.set_active_channel(ch);
            }
            if ctx.ui_state.active_tab == LobbyTab::Native(NativeLobbyPanel::Store) {
                if let Some(ref mut sm) = ctx.store_mgr {
                    sm.store_category = crate::store_mgr::StoreCategory::from_page(page);
                    sm.store_sub_tab = 0;
                    sm.selected_instance_id = None;
                }
                return;
            }
        }
        LobbyAction::SetStoreSubTab(sub) => {
            ctx.ui_state.store_selected_instance = None;
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.store_sub_tab = sub;
                sm.selected_instance_id = None;
            }
            return;
        }
        LobbyAction::ToggleStoreTopTabScroll => {
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.store_top_scroll_right = !sm.store_top_scroll_right;
            }
            return;
        }
        LobbyAction::ToggleStoreOption(opt_idx) => {
            match opt_idx {
                0 => {
                    if let Some(ref mut sm) = ctx.store_mgr {
                        sm.show_fashion_in_lobby = !sm.show_fashion_in_lobby;
                    }
                }
                1 => {
                    if let Some(ref mut sm) = ctx.store_mgr {
                        sm.show_armor_in_lobby = !sm.show_armor_in_lobby;
                    }
                }
                2 => {
                    let hidden = if let Some(ref mut rm) = ctx.role_mgr {
                        rm.toggle_hide_backpack(&mut ctx.profile)
                    } else {
                        ctx.profile.lobby_meta.hide_backpack = !ctx.profile.lobby_meta.hide_backpack;
                        ctx.profile.lobby_meta.hide_backpack
                    };
                    let _ = hidden;
                }
                _ => {
                    if let Some(ref mut sm) = ctx.store_mgr {
                        sm.show_gun_in_hand = !sm.show_gun_in_hand;
                    }
                }
            }
            return;
        }
        LobbyAction::SelectStoreCellIndex(cell_idx) => {
            let cat = crate::store_mgr::StoreCategory::from_page(ctx.ui_state.native_panel_page);
            let sub = ctx
                .store_mgr
                .as_deref()
                .map(|sm| sm.store_sub_tab)
                .unwrap_or(0);
            let picked = ctx.store_mgr.as_deref().and_then(|sm| {
                sm.store_items_for_category_filtered(cat, sub, &ctx.configs, &ctx.profile)
                    .get(cell_idx)
                    .cloned()
            });
            if let Some(item) = picked {
                if let Some(ref mut sm) = ctx.store_mgr {
                    sm.selected_instance_id = Some(item.instance_id);
                }
                ctx.ui_state.store_selected_instance = Some(item.instance_id);
                if let Some(act_id) = item.action_id
                    && let Some(ref mut rm) = ctx.role_mgr
                {
                    rm.trigger_emote(act_id, 5.0);
                }
            }
            return;
        }
        LobbyAction::SelectStoreInstance(instance) => {
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.selected_instance_id = Some(instance);
            }
            ctx.ui_state.store_selected_instance = Some(instance);
            return;
        }
        LobbyAction::CloseStoreDescription => {
            ctx.ui_state.store_selected_instance = None;
            return;
        }
        LobbyAction::UseStoreItem => {
            let cat = crate::store_mgr::StoreCategory::from_page(ctx.ui_state.native_panel_page);
            let sub = ctx
                .store_mgr
                .as_deref()
                .map(|sm| sm.store_sub_tab)
                .unwrap_or(0);
            let fallback_inst = ctx
                .store_mgr
                .as_deref()
                .and_then(|sm| {
                    sm.store_items_for_category_filtered(cat, sub, &ctx.configs, &ctx.profile)
                        .first()
                        .map(|it| it.instance_id)
                })
                .or_else(|| {
                    ctx.profile
                        .lobby_store_items
                        .first()
                        .map(|it| it.instance_id)
                });
            if let Some(instance) = ctx.ui_state.store_selected_instance.or(fallback_inst) {
                ctx.ui_state.store_selected_instance = Some(instance);
                if let Some(ref mut sm) = ctx.store_mgr {
                    sm.store_category = cat;
                    sm.selected_instance_id = Some(instance);
                    match sm.equip_or_use_item(instance, &ctx.configs, &mut ctx.profile) {
                        Ok((act_opt, msg)) => {
                            if let Some(act_id) = act_opt
                                && let Some(ref mut rm) = ctx.role_mgr
                            {
                                rm.trigger_emote(act_id, 5.0);
                            }
                            ctx.stage_state.socket_synced = false;
                            ctx.stage_state.hero_dirty = true;
                            persist_profile_with_toast(
                                &ctx.profile,
                                &ctx.profile_storage.0,
                                &mut ctx.ui_state,
                                &msg,
                            );
                        }
                        Err(err) => ctx.ui_state.status_toast = err,
                    }
                } else if ctx
                    .profile
                    .lobby_store_items
                    .iter()
                    .any(|item| item.instance_id == instance && item.count > 0)
                {
                    ctx.profile.lobby_equipped_instance_id = Some(instance);
                    ctx.stage_state.socket_synced = false;
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        "Equipped.",
                    );
                }
            }
            return;
        }
        LobbyAction::StoreSellSelected => {
            let cat = crate::store_mgr::StoreCategory::from_page(ctx.ui_state.native_panel_page);
            let sub = ctx
                .store_mgr
                .as_deref()
                .map(|sm| sm.store_sub_tab)
                .unwrap_or(0);
            if let Some(ref mut sm) = ctx.store_mgr {
                if sm.selected_instance_id.is_none() {
                    sm.selected_instance_id = ctx.ui_state.store_selected_instance.or_else(|| {
                        sm.store_items_for_category_filtered(cat, sub, &ctx.configs, &ctx.profile)
                            .first()
                            .map(|it| it.instance_id)
                    });
                }
                match sm.sell_selected_item(&ctx.configs, &mut ctx.profile) {
                    Ok(msg) => {
                        ctx.ui_state.store_selected_instance = sm.selected_instance_id;
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            &msg,
                        );
                    }
                    Err(err) => ctx.ui_state.status_toast = err,
                }
            }
            return;
        }
        LobbyAction::StoreDismantleSelected => {
            let cat = crate::store_mgr::StoreCategory::from_page(ctx.ui_state.native_panel_page);
            let sub = ctx
                .store_mgr
                .as_deref()
                .map(|sm| sm.store_sub_tab)
                .unwrap_or(0);
            if let Some(ref mut sm) = ctx.store_mgr {
                if sm.selected_instance_id.is_none() {
                    sm.selected_instance_id = ctx.ui_state.store_selected_instance.or_else(|| {
                        sm.store_items_for_category_filtered(cat, sub, &ctx.configs, &ctx.profile)
                            .first()
                            .map(|it| it.instance_id)
                    });
                }
                match sm.dismantle_selected_item(&ctx.configs, &mut ctx.profile) {
                    Ok(msg) => {
                        ctx.ui_state.store_selected_instance = sm.selected_instance_id;
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            &msg,
                        );
                    }
                    Err(err) => ctx.ui_state.status_toast = err,
                }
            }
            return;
        }
        LobbyAction::NativeServiceUnavailable(service) => {
            ctx.ui_state.status_toast = format!("{service} is unavailable on this server.");
        }
        LobbyAction::SwitchTab(tab) => {
            if ctx.ui_state.force_create {
                ctx.ui_state.status_toast =
                    "Create your character first (EstablishPanel type 1).".to_owned();
            } else {
                if tab == LobbyTab::Establish && ctx.ui_state.active_tab != tab {
                    ctx.ui_state.role_color_cache.clear();
                } else if tab != LobbyTab::Establish {
                    ctx.stage_state.hero_dirty |=
                        ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
                }
                ctx.ui_state.active_tab = tab;
                ctx.ui_state.language_modal_open = false;
                if tab == LobbyTab::Settings {
                    ctx.ui_state.settings_subtab = 1;
                }
                ctx.ui_state.begin_establish_preview(&ctx.profile);
            }
        }
        LobbyAction::ConfirmCreateRole => {
            if !ctx.ui_state.force_create {
                return;
            } else if let Some(code) = check_name(&ctx.profile.role_name) {
                let msg = match code {
                    NAME_ERR_EMPTY => "Name is empty.",
                    NAME_ERR_SPECIAL => "Name contains special characters.",
                    _ => "Name is too short.",
                }
                .to_owned();
                ctx.ui_state.status_toast = msg;
            } else {
                if !ctx.platform.on_create_role(&ctx.auth) {
                    ctx.ui_state.status_toast = "Log in before creating a character.".into();
                    ctx.ui_state.dirty = true;
                    return;
                }
                ctx.ui_state.establish_preview = None;
                ctx.profile
                    .complete_role_creation(&ctx.auth.account, ctx.auth.server_id);
                ctx.ui_state.force_create = false;
                ctx.ui_state.active_tab = LobbyTab::Overview;
                ctx.stage_state.hero_dirty = true;
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Character created.",
                );
            }
        }
        LobbyAction::SetSettingsSubtab(sub) => {
            if [1, 2, 5, 6, 7, 8, 9].contains(&sub) {
                ctx.ui_state.settings_subtab = sub;
            }
            return;
        }
        LobbyAction::RandomCallsign => {
            if !ctx.ui_state.force_create {
                return;
            }
            let seed = ctx.ui_state.name_recommendation_index;
            ctx.ui_state.name_recommendation_index = seed.wrapping_add(1);
            let generated = ctx
                .configs
                .generate_random_role_name(ctx.l10n.selected_lang_index, seed);
            if !generated.is_empty() {
                ctx.profile.role_name = generated;
            }
        }
        LobbyAction::SetGenderMale(male) => {
            ctx.profile.sex_male = male;
            if let Some(first_role) = ctx.configs.establish_roles.iter().find(|r| r.sex == male) {
                ctx.profile.role_preset_id = first_role.id;
                ctx.profile.face_item_id =
                    first_role
                        .face
                        .first()
                        .copied()
                        .unwrap_or(if male { 20550 } else { 23550 });
                ctx.profile.head_item_id =
                    first_role
                        .head
                        .first()
                        .copied()
                        .unwrap_or(if male { 20500 } else { 23500 });
                ctx.profile.skin_color_id = first_role
                    .skin_color
                    .first()
                    .copied()
                    .unwrap_or(if male { 1 } else { 10 });
                ctx.profile.hair_color_id = first_role
                    .hair_color
                    .first()
                    .and_then(|g| g.colorlist.first().copied())
                    .unwrap_or(if male { 150 } else { 101 });
            }
            ctx.profile.head_variant_idx = 0;
            ctx.profile.hair_variant_idx = 0;
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::SelectEstablishRole(role_id) => {
            if role_id == ctx.profile.role_preset_id {
                return;
            }
            if let Some((idx, role)) = ctx
                .configs
                .establish_roles
                .iter()
                .filter(|r| r.sex == ctx.profile.sex_male)
                .enumerate()
                .find(|(_, r)| r.id == role_id)
            {
                ctx.profile.role_preset_id = role.id;
                ctx.profile.head_variant_idx = idx;
                if let Some(&face_id) = role.face.first() {
                    ctx.profile.face_item_id = face_id;
                }
                // Native role click rebuilds hair, skin and color choices from their first entry.
                ctx.profile.hair_variant_idx = 0;
                if let Some(&head) = role.head.first() {
                    ctx.profile.head_item_id = head;
                }
                let cached = ctx.ui_state.role_color_cache.entry(role.id).or_default();
                let skin = role
                    .skin_color
                    .iter()
                    .copied()
                    .find(|&id| id == cached[0])
                    .or_else(|| role.skin_color.first().copied())
                    .unwrap_or_default();
                let hair_colors = role
                    .hair_color
                    .first()
                    .map(|group| group.colorlist.as_slice())
                    .unwrap_or_default();
                let hair = hair_colors
                    .iter()
                    .copied()
                    .find(|&id| id == cached[1])
                    .or_else(|| hair_colors.first().copied())
                    .unwrap_or_default();
                *cached = [skin, hair];
                ctx.profile.skin_color_id = skin;
                ctx.profile.hair_color_id = hair;
                ctx.stage_state.hero_dirty = true;
            }
        }
        LobbyAction::SelectEstablishHair(idx, head_id) => {
            if head_id == ctx.profile.head_item_id {
                return;
            }
            ctx.profile.hair_variant_idx = idx;
            ctx.profile.head_item_id = head_id;
            if let Some(role) = ctx
                .configs
                .establish_roles
                .iter()
                .find(|r| r.id == ctx.profile.role_preset_id)
                && let Some(hc_group) = role.hair_color.get(idx)
            {
                let cached = ctx
                    .ui_state
                    .role_color_cache
                    .get(&role.id)
                    .map_or(0, |pair| pair[1]);
                ctx.profile.hair_color_id = hc_group
                    .colorlist
                    .iter()
                    .copied()
                    .find(|&id| id == cached)
                    .or_else(|| hc_group.colorlist.first().copied())
                    .unwrap_or_default();
                if let Some(pair) = ctx.ui_state.role_color_cache.get_mut(&role.id) {
                    pair[1] = ctx.profile.hair_color_id;
                }
            }
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::SelectSkinColorId(sc_id) => {
            ctx.profile.skin_color_id = sc_id;
            if let Some(pair) = ctx
                .ui_state
                .role_color_cache
                .get_mut(&ctx.profile.role_preset_id)
            {
                pair[0] = sc_id;
            }
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::SelectHairColorId(hc_id) => {
            ctx.profile.hair_color_id = hc_id;
            if let Some(pair) = ctx
                .ui_state
                .role_color_cache
                .get_mut(&ctx.profile.role_preset_id)
            {
                pair[1] = hc_id;
            }
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::ResetEstablishRole => {
            if ctx.ui_state.force_create {
                return;
            }
            let cost = ctx.configs.recreate_role_money();
            if ctx.profile.gold < cost {
                ctx.ui_state.status_toast = ctx.configs.get_string(&ctx.l10n, 155, &[]);
            } else {
                if let Some(preview) = ctx.ui_state.establish_preview.take()
                    && preview.owns(&ctx.profile)
                {
                    // Native CReCreateRole carries appearance only, never a nickname.
                    ctx.profile.role_name = preview.committed.role_name;
                }
                ctx.profile.gold -= cost;
                if let Some(key) = ctx.profile.active_role_key.clone() {
                    ctx.profile
                        .complete_role_creation(&key.account_name, key.server_id);
                }
                ctx.stage_state.hero_dirty = true;
                ctx.ui_state.active_tab = LobbyTab::Overview;
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Appearance remodeled & saved.",
                );
            }
        }
        LobbyAction::CloseEstablishPanel => {
            if !ctx.ui_state.force_create {
                ctx.stage_state.hero_dirty |=
                    ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
                ctx.ui_state.active_tab = LobbyTab::Overview;
            }
        }
        LobbyAction::CycleBodyVariant => {
            ctx.profile.body_variant_idx = ctx.profile.body_variant_idx.wrapping_add(1);
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::CycleHeadVariant => {
            ctx.profile.head_variant_idx = ctx.profile.head_variant_idx.wrapping_add(1);
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::CycleHairVariant => {
            ctx.profile.hair_variant_idx = ctx.profile.hair_variant_idx.wrapping_add(1);
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::CycleEstablishPreset => {
            if !ctx.configs.establish_roles.is_empty() {
                let cur = ctx
                    .configs
                    .establish_roles
                    .iter()
                    .position(|r| r.id == ctx.profile.role_preset_id)
                    .unwrap_or(0);
                let next =
                    &ctx.configs.establish_roles[(cur + 1) % ctx.configs.establish_roles.len()];
                ctx.profile.role_preset_id = next.id;
                ctx.profile.sex_male = next.sex;
                ctx.profile.head_variant_idx = cur + 1;
                ctx.stage_state.hero_dirty = true;
            }
        }
        LobbyAction::CycleSkinColor => {
            let n = ctx.configs.skin_colors.len().max(1);
            ctx.profile.skin_color_idx = (ctx.profile.skin_color_idx + 1) % n;
        }
        LobbyAction::SelectBg(idx) => {
            ctx.profile.selected_bg_idx = idx;
            ctx.stage_state.hero_dirty = true;
        }
        LobbyAction::ClaimSupplyReward => {
            if ctx.ui_state.active_tab == LobbyTab::Establish {
                if ctx.ui_state.force_create {
                    return;
                }
                ctx.stage_state.hero_dirty |=
                    ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
                ctx.ui_state.active_tab = LobbyTab::Overview;
            }
            let grants = vec![
                crate::ui::reward_panel::RewardItemGrant {
                    drop_type: 0,
                    item_id: 1,
                    count: 500,
                    is_binding: false,
                    name: "Gold".to_owned(),
                    icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_jb"),
                    quality: 3,
                },
                crate::ui::reward_panel::RewardItemGrant {
                    drop_type: 2,
                    item_id: 2,
                    count: 20,
                    is_binding: false,
                    name: "Diamonds".to_owned(),
                    icon_path: crate::config::resolve_ui_icon_path("shop/shop_xz_dzs_1"),
                    quality: 4,
                },
                crate::ui::reward_panel::RewardItemGrant {
                    drop_type: 16,
                    item_id: 10,
                    count: 50,
                    is_binding: false,
                    name: "Battle EXP".to_owned(),
                    icon_path: crate::config::resolve_ui_icon_path("common/common_huoyue"),
                    quality: 3,
                },
            ];
            crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
            let summary = crate::ui::reward_panel::format_reward_summary(&grants);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("Daily Supply Drop", grants);
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Claimed daily supplies ({summary})!"),
            );
        }
        LobbyAction::EquipWeapon(idx) => {
            ctx.profile.equipped_prop_idx = idx;
            ctx.stage_state.socket_synced = false;
        }
        LobbyAction::CycleFpsTier => ctx.profile.fps_tier = (ctx.profile.fps_tier + 1) % 4,
        LobbyAction::CycleQualityTier => {
            ctx.profile.quality_tier = (ctx.profile.quality_tier + 1) % 3
        }
        LobbyAction::OpenLanguageModal => {
            ctx.ui_state.language_modal_open = true;
        }
        LobbyAction::CloseLanguageModal => {
            ctx.ui_state.language_modal_open = false;
        }
        LobbyAction::SelectLanguage(lang_idx) => {
            ctx.l10n.selected_lang_index = lang_idx;
            ctx.profile.lang_index = lang_idx;
            ctx.ui_state.language_modal_open = false;
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Language updated.",
            );
        }
        LobbyAction::CycleLanguage => {
            if !ctx.l10n.index_entries.is_empty() {
                let cur = ctx
                    .l10n
                    .index_entries
                    .iter()
                    .position(|e| e.index == ctx.l10n.selected_lang_index)
                    .unwrap_or(0);
                let next_idx =
                    ctx.l10n.index_entries[(cur + 1) % ctx.l10n.index_entries.len()].index;
                ctx.l10n.selected_lang_index = next_idx;
                ctx.profile.lang_index = next_idx;
            }
        }
        LobbyAction::CycleKeybindPreset => {
            let next_p = (ctx.profile.keybinds.preset_idx + 1) % 3;
            ctx.profile.keybinds = KeybindProfile::preset(next_p);
        }
        LobbyAction::CycleInteractKey => ctx.profile.keybinds.cycle_interact_key(),
        LobbyAction::CycleServer => {
            let n = ctx.configs.server_list.servers.len();
            if n > 0 {
                if ctx.auth.account.is_empty() {
                    ctx.ui_state.status_toast = "Log in before selecting a server.".to_owned();
                    ctx.ui_state.dirty = true;
                    ctx.next_state.set_if_different(AppState::LoginLobby);
                    return;
                }
                ctx.prefs.selected_server_idx = (ctx.prefs.selected_server_idx + 1) % n;
                let server_id = ctx.configs.server_list.servers[ctx.prefs.selected_server_idx].id;
                activate_selected_server_role(server_id, ctx);
            }
        }
        LobbyAction::ToggleAutoRotate => ctx.stage_state.auto_rotate = !ctx.stage_state.auto_rotate,
        LobbyAction::SaveProfileNow => {
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Profile saved cleanly.",
            );
        }
        LobbyAction::ResetDefaults => {
            // Reset settings without erasing the authenticated account or its owned roles.
            let defaults = PlayerProfileSave::default();
            ctx.profile.music_volume = defaults.music_volume;
            ctx.profile.sfx_volume = defaults.sfx_volume;
            ctx.profile.fps_tier = defaults.fps_tier;
            ctx.profile.quality_tier = defaults.quality_tier;
            ctx.profile.high_contrast_hud = defaults.high_contrast_hud;
            ctx.profile.show_control_hints = defaults.show_control_hints;
            ctx.profile.keybinds = defaults.keybinds;
            ctx.profile.lang_index = defaults.lang_index;
            ctx.l10n.selected_lang_index = ctx.profile.lang_index;
            ctx.stage_state.hero_dirty = true;
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Settings reset.",
            );
        }
        LobbyAction::DeployMatch | LobbyAction::EnterPersonalIsland => {
            let enter_personal_island = matches!(act, LobbyAction::EnterPersonalIsland);
            let Some(srv) = ctx
                .configs
                .active_server(ctx.prefs.selected_server_idx)
                .cloned()
            else {
                ctx.ui_state.status_toast = "No server configured.".to_owned();
                ctx.ui_state.dirty = true;
                return;
            };
            if ctx.auth.account.is_empty() {
                ctx.ui_state.status_toast = "Log in before deploying.".to_owned();
                ctx.ui_state.dirty = true;
                ctx.next_state.set_if_different(AppState::LoginLobby);
                return;
            }
            let owns_selected_role =
                ctx.profile.active_role_key.as_ref().is_some_and(|key| {
                    key.account_name == ctx.auth.account && key.server_id == srv.id
                }) && ctx.profile.account_name == ctx.auth.account
                    && ctx.profile.has_saved_role(&ctx.auth.account, srv.id);
            let creating_selected_role = ctx.ui_state.force_create
                && ctx.profile.active_role_key.is_none()
                && ctx.profile.account_name == ctx.auth.account
                && ctx.auth.server_id == srv.id;
            if !owns_selected_role && !creating_selected_role {
                activate_selected_server_role(srv.id, ctx);
            } else {
                ctx.auth.server_id = srv.id;
            }
            if ctx.ui_state.force_create {
                ctx.ui_state.active_tab = LobbyTab::Establish;
                ctx.ui_state.begin_establish_preview(&ctx.profile);
                ctx.ui_state.status_toast = "Create your character for this server.".to_owned();
                ctx.ui_state.dirty = true;
                return;
            }
            ctx.stage_state.hero_dirty |= ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
            ctx.ui_state.active_tab = LobbyTab::Overview;
            let ver = if ctx.configs.version.str_v.is_empty() {
                "3.14.0.0"
            } else {
                ctx.configs.version.str_v.as_str()
            };
            ctx.prefs.account_name = ctx.profile.account_name.clone();
            let handoff_dto = if enter_personal_island {
                let weapon_id = ctx
                    .profile
                    .lobby_equipped_instance_id
                    .and_then(|inst_id| {
                        ctx.profile
                            .lobby_store_items
                            .iter()
                            .find(|it| it.instance_id == inst_id)
                            .map(|it| it.item_id)
                    })
                    .unwrap_or(0);
                let role_name = if ctx.profile.role_name.trim().is_empty() {
                    ctx.profile.account_name.clone()
                } else {
                    ctx.profile.role_name.clone()
                };
                Some(crate::net::protocol::GsToBsHandoffDto {
                    ticket_id: 906,
                    bs_id: 906,
                    game_mode: 9,
                    map_id: crate::world_physics::PERSONAL_ISLAND_MAP_ID as u8,
                    region_id: 1,
                    account_name: ctx.profile.account_name.clone(),
                    role_name,
                    sex_male: ctx.profile.sex_male,
                    role_preset_id: ctx.profile.role_preset_id,
                    equipped_weapon_id: weapon_id,
                    talent_physique_lv: ctx.profile.lobby_meta.talent_physique_lv.min(255) as u8,
                    talent_mental_lv: ctx.profile.lobby_meta.talent_mental_lv.min(255) as u8,
                    unlocked_talent_count: ctx
                        .profile
                        .lobby_meta
                        .unlocked_talent_ids
                        .len()
                        .min(255) as u8,
                    blueprint_count: ctx
                        .profile
                        .lobby_meta
                        .saved_blueprints
                        .len()
                        .min(255) as u8,
                    bs_ip: "127.0.0.1".to_owned(),
                    bs_port: crate::net::gs::DEFAULT_BS_PORT,
                })
            } else {
                ctx.client_gs
                    .as_deref()
                    .and_then(|gs| gs.default_bs_for_deploy())
                    .map(|bs| {
                        let weapon_id = ctx
                            .profile
                            .lobby_equipped_instance_id
                            .and_then(|inst_id| {
                                ctx.profile
                                    .lobby_store_items
                                    .iter()
                                    .find(|it| it.instance_id == inst_id)
                                    .map(|it| it.item_id)
                            })
                            .unwrap_or(0);
                        let role_name = if ctx.profile.role_name.trim().is_empty() {
                            ctx.profile.account_name.clone()
                        } else {
                            ctx.profile.role_name.clone()
                        };
                        crate::net::protocol::GsToBsHandoffDto {
                            ticket_id: 1,
                            bs_id: bs.bs_id,
                            game_mode: bs.mode,
                            map_id: bs.map_id,
                            region_id: bs.region_id,
                            account_name: ctx.profile.account_name.clone(),
                            role_name,
                            sex_male: ctx.profile.sex_male,
                            role_preset_id: ctx.profile.role_preset_id,
                            equipped_weapon_id: weapon_id,
                            talent_physique_lv: ctx.profile.lobby_meta.talent_physique_lv.min(255)
                                as u8,
                            talent_mental_lv: ctx.profile.lobby_meta.talent_mental_lv.min(255) as u8,
                            unlocked_talent_count: ctx
                                .profile
                                .lobby_meta
                                .unlocked_talent_ids
                                .len()
                                .min(255) as u8,
                            blueprint_count: ctx
                                .profile
                                .lobby_meta
                                .saved_blueprints
                                .len()
                                .min(255) as u8,
                            bs_ip: bs.ip.clone(),
                            bs_port: bs.port,
                        }
                    })
            };
            let connect_res = if let Some(dto) = handoff_dto {
                ctx.war_choice.selected_battle = Some(crate::war_choice::BattleSelection {
                    server_id: dto.bs_id,
                    region_id: i32::from(dto.region_id),
                    game_mode: dto.game_mode,
                    map_id: i32::from(dto.map_id),
                });
                ctx.client.connect_to_bs_handoff(
                    commands,
                    &dto,
                    &ctx.configs,
                    ver,
                    ctx.l10n.selected_lang_index,
                )
            } else {
                ctx.client.connect_to_server_entry(
                    commands,
                    &srv,
                    ver,
                    &ctx.profile.account_name,
                    ctx.l10n.selected_lang_index,
                )
            };
            if let Err(err) = connect_res {
                ctx.ui_state.status_toast = err;
                ctx.ui_state.dirty = true;
                return;
            }
            let _ = ctx.profile.save_to_disk(&ctx.profile_storage.0);
            ctx.next_state.set_if_different(AppState::LoadingScene);
        }
        LobbyAction::BackToLogin => {
            ctx.stage_state.hero_dirty |= ctx.ui_state.cancel_establish_preview(&mut ctx.profile);
            ctx.ui_state.active_tab = LobbyTab::Overview;
            ctx.next_state.set_if_different(AppState::LoginLobby);
        }
        LobbyAction::ShopSelectTopTab(tab) => {
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.shop_top_tab = crate::store_mgr::ShopTopTab::from_index(tab);
                sm.selected_shop_id = None;
                sm.shop_qty = 1;
            }
            ctx.ui_state.native_secondary_idx = 0;
        }
        LobbyAction::ShopSelectSubTab(sub) => {
            if let Some(ref mut sm) = ctx.store_mgr {
                sm.shop_sub_tab = crate::store_mgr::ShopSubTab::from_index(sub);
                sm.selected_shop_id = None;
                sm.shop_qty = 1;
            }
            ctx.ui_state.native_panel_page = i32::from(sub);
            ctx.ui_state.native_secondary_idx = 0;
        }
        LobbyAction::ShopAdjustQty(delta) => {
            if let Some(ref mut sm) = ctx.store_mgr {
                let next = (sm.shop_qty as i32 + i32::from(delta)).clamp(1, 99) as u32;
                sm.shop_qty = next;
            }
        }
        LobbyAction::ShopSetMaxQty => {
            if let Some(ref mut sm) = ctx.store_mgr {
                let offers = sm.shop_offers(&ctx.configs, &ctx.profile);
                let sel_idx = (ctx.ui_state.native_secondary_idx.max(0) as usize)
                    .min(offers.len().saturating_sub(1));
                if let Some(o) = offers.get(sel_idx) {
                    let rem = (o.buy_limit - o.bought_count).max(1) as u32;
                    let bal = match o.money_type {
                        1 => ctx.profile.gold,
                        3 => ctx.profile.coupons,
                        _ => ctx.profile.diamond,
                    };
                    let afford = (bal / o.final_price.max(1) as u64).clamp(1, u64::from(rem)) as u32;
                    sm.shop_qty = afford.min(99);
                }
            }
        }
        LobbyAction::SelectShopIdx(idx) => {
            ctx.ui_state.native_secondary_idx = idx.max(0);
            if let Some(ref mut sm) = ctx.store_mgr {
                let offers = sm.shop_offers(&ctx.configs, &ctx.profile);
                sm.selected_shop_id = offers.get(idx.max(0) as usize).map(|o| o.shop_id);
                sm.shop_qty = 1;
            }
        }
        LobbyAction::ShopBuyItem(shop_id) => {
            let qty = ctx
                .store_mgr
                .as_deref()
                .map(|sm| sm.shop_qty)
                .unwrap_or(1);
            let res = if let Some(ref mut sm) = ctx.store_mgr {
                sm.purchase_shop_offer(shop_id, qty, &ctx.configs, &mut ctx.profile)
            } else {
                crate::store_mgr::StoreMgr::default().purchase_shop_offer(shop_id, qty, &ctx.configs, &mut ctx.profile)
            };
            match res {
                Ok((_item_id, total_cost, msg)) => {
                    dispatch_lobby_op(ctx, LOBBY_OP_SHOP_BUY, shop_id, total_cost as i32, "");
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        &msg,
                    );
                }
                Err(err) => ctx.ui_state.status_toast = err,
            }
        }
        LobbyAction::PurchaseRechargePack(pack_id) => {
            let gained = if let Some(ref mut sm) = ctx.store_mgr {
                sm.purchase_recharge_pack(pack_id, &mut ctx.profile)
            } else {
                ctx.profile.coupons += 60;
                60
            };
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Credited +{gained} Coupons!"),
            );
        }
        LobbyAction::UpgradeTalentTier(tier) => {
            if ctx.profile.lobby_meta.talent_points == 0 {
                ctx.ui_state.status_toast = "No talent points available.".to_owned();
            } else {
                ctx.profile.lobby_meta.talent_points -= 1;
                let lv = if tier == 0 {
                    ctx.profile.lobby_meta.talent_physique_lv += 1;
                    ctx.profile.lobby_meta.talent_physique_lv
                } else {
                    ctx.profile.lobby_meta.talent_mental_lv += 1;
                    ctx.profile.lobby_meta.talent_mental_lv
                };
                dispatch_lobby_op(ctx, LOBBY_OP_UPGRADE_TALENT, tier as i32, lv as i32, "");
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Upgraded tier to Lv.{lv}!"),
                );
            }
        }
        LobbyAction::UnlockNextTalent(cat) => {
            let target_style = cat.clamp(0, 2) + 1;
            let next_v2 = ctx
                .configs
                .talent_cfgs2
                .iter()
                .filter(|t| {
                    !t.is_forbidden
                        && t.star == 1
                        && (cat >= 3 || t.talent_style == target_style)
                        && !ctx.profile.lobby_meta.unlocked_talent_ids.contains(&t.id)
                        && !ctx
                            .profile
                            .lobby_meta
                            .talent_levels
                            .contains_key(&t.group_id)
                })
                .map(|t| (t.id, t.group_id, t.cost.max(1) as u32))
                .next();
            if let Some((tid, gid, cost)) = next_v2 {
                if ctx.profile.lobby_meta.talent_points < cost {
                    ctx.ui_state.status_toast = "Not enough talent points.".to_owned();
                } else {
                    ctx.profile.lobby_meta.talent_points -= cost;
                    ctx.profile.lobby_meta.unlocked_talent_ids.push(tid);
                    ctx.profile.lobby_meta.talent_levels.insert(gid, 1);
                    if !ctx.profile.lobby_meta.equipped_talent_ids.contains(&tid) {
                        ctx.profile.lobby_meta.equipped_talent_ids.push(tid);
                    }
                    dispatch_lobby_op(ctx, LOBBY_OP_UPGRADE_TALENT, tid, 1, "");
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        &format!("Unlocked & equipped talent #{tid}!"),
                    );
                }
            } else {
                let target_cat = cat.clamp(0, 3) + 1;
                let next_talent = ctx
                    .configs
                    .talent_cfgs
                    .iter()
                    .filter(|t| {
                        (t.category == target_cat || t.category == cat.clamp(0, 3))
                            && !ctx.profile.lobby_meta.unlocked_talent_ids.contains(&t.id)
                    })
                    .map(|t| (t.id, t.upgrade_tian_fu_quan.max(1) as u32))
                    .next()
                    .or_else(|| {
                        ctx.configs
                            .talent_cfgs
                            .iter()
                            .find(|t| !ctx.profile.lobby_meta.unlocked_talent_ids.contains(&t.id))
                            .map(|t| (t.id, t.upgrade_tian_fu_quan.max(1) as u32))
                    });
                if let Some((tid, cost)) = next_talent {
                    if ctx.profile.lobby_meta.talent_points < cost {
                        ctx.ui_state.status_toast = "Not enough talent points.".to_owned();
                    } else {
                        ctx.profile.lobby_meta.talent_points -= cost;
                        ctx.profile.lobby_meta.unlocked_talent_ids.push(tid);
                        dispatch_lobby_op(ctx, LOBBY_OP_UPGRADE_TALENT, tid, 1, "");
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            &format!("Unlocked talent #{tid}!"),
                        );
                    }
                } else {
                    ctx.ui_state.status_toast = "All talents unlocked.".to_owned();
                }
            }
        }
        LobbyAction::ResetTalents => {
            let refunded = ctx.profile.lobby_meta.talent_physique_lv
                + ctx.profile.lobby_meta.talent_mental_lv
                + ctx.profile.lobby_meta.unlocked_talent_ids.len() as u32
                + ctx
                    .profile
                    .lobby_meta
                    .talent_levels
                    .values()
                    .map(|&v| u32::from(v))
                    .sum::<u32>();
            ctx.profile.lobby_meta.talent_physique_lv = 1;
            ctx.profile.lobby_meta.talent_mental_lv = 1;
            ctx.profile.lobby_meta.unlocked_talent_ids.clear();
            ctx.profile.lobby_meta.equipped_talent_ids.clear();
            ctx.profile.lobby_meta.talent_levels.clear();
            for s in &mut ctx.profile.lobby_meta.talent_schemes {
                s.clear();
            }
            ctx.profile.lobby_meta.talent_points =
                (ctx.profile.lobby_meta.talent_points + refunded).max(50);
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Reset talent allocation.",
            );
        }
        LobbyAction::OpenTalentOperate(gid) => {
            ctx.ui_state.selected_talent_group_id = gid;
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentOperate);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::LearnOrUpgradeTalent(gid) => {
            let cur_star = ctx
                .profile
                .lobby_meta
                .talent_levels
                .get(&gid)
                .copied()
                .unwrap_or(0);
            let next_star = i32::from(cur_star) + 1;
            if let Some(entry) = ctx
                .configs
                .talent_cfgs2
                .iter()
                .filter(|t| !t.is_forbidden && (t.group_id == gid || t.id == gid))
                .find(|t| t.star == next_star)
                .cloned()
            {
                let pt_cost = entry.up_talent_cost.max(entry.cost).max(1) as u32;
                if ctx.profile.lobby_meta.talent_points < pt_cost {
                    ctx.ui_state.status_toast = "Insufficient talent points.".to_owned();
                } else {
                    ctx.profile.lobby_meta.talent_points -= pt_cost;
                    ctx.profile
                        .lobby_meta
                        .talent_levels
                        .insert(entry.group_id, next_star.min(255) as u8);
                    if !ctx
                        .profile
                        .lobby_meta
                        .unlocked_talent_ids
                        .contains(&entry.id)
                    {
                        ctx.profile.lobby_meta.unlocked_talent_ids.push(entry.id);
                    }
                    if !ctx
                        .profile
                        .lobby_meta
                        .equipped_talent_ids
                        .contains(&entry.id)
                    {
                        ctx.profile.lobby_meta.equipped_talent_ids.push(entry.id);
                    }
                    dispatch_lobby_op(ctx, LOBBY_OP_UPGRADE_TALENT, entry.id, next_star, "");
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        &format!("Upgraded talent to Star {next_star}!"),
                    );
                }
            } else {
                ctx.ui_state.status_toast = "Talent already at max star level.".to_owned();
            }
        }
        LobbyAction::ToggleEquipTalent(gid) => {
            let star = ctx
                .profile
                .lobby_meta
                .talent_levels
                .get(&gid)
                .copied()
                .unwrap_or(0)
                .max(1);
            let entry_opt = ctx
                .configs
                .talent_cfgs2
                .iter()
                .filter(|t| !t.is_forbidden && (t.group_id == gid || t.id == gid))
                .max_by_key(|t| i32::from(t.star <= i32::from(star)) * 100 + t.star)
                .cloned();
            if let Some(entry) = entry_opt {
                let unlocked = ctx.profile.lobby_meta.talent_levels.contains_key(&entry.group_id)
                    || ctx.profile.lobby_meta.unlocked_talent_ids.contains(&entry.id);
                if !unlocked {
                    ctx.ui_state.status_toast = "Learn this talent first.".to_owned();
                } else if let Some(pos) = ctx
                    .profile
                    .lobby_meta
                    .equipped_talent_ids
                    .iter()
                    .position(|&id| id == entry.id)
                {
                    ctx.profile.lobby_meta.equipped_talent_ids.remove(pos);
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        "Unequipped talent.",
                    );
                } else {
                    ctx.profile.lobby_meta.equipped_talent_ids.push(entry.id);
                    persist_profile_with_toast(
                        &ctx.profile,
                        &ctx.profile_storage.0,
                        &mut ctx.ui_state,
                        "Equipped talent into active loadout!",
                    );
                }
            }
        }
        LobbyAction::OpenTalentCombine(cid) => {
            ctx.ui_state.selected_combine_id = cid;
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentCombine);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::OpenTalentSkill => {
            if ctx.ui_state.selected_skill_id == 0 {
                ctx.ui_state.selected_skill_id = ctx
                    .configs
                    .active_skill_cfgs
                    .iter()
                    .find(|s| !s.is_forbidden)
                    .map(|s| s.id)
                    .unwrap_or(1);
            }
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentSkill);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::SelectTalentSkill(sid) => {
            ctx.ui_state.selected_skill_id = sid;
        }
        LobbyAction::ToggleEquipTalentSkill(sid) => {
            if ctx.profile.lobby_meta.talent_selected_skill_id == sid {
                ctx.profile.lobby_meta.talent_selected_skill_id = 0;
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Unequipped active skill.",
                );
            } else {
                ctx.profile.lobby_meta.talent_selected_skill_id = sid;
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Equipped active talent skill!",
                );
            }
        }
        LobbyAction::OpenTalentTitle => {
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentTitle);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::SelectTalentTitleTab(tab) => {
            ctx.ui_state.talent_title_tab = tab.min(1);
        }
        LobbyAction::PickTalentTitlePrefix(pid) => {
            ctx.profile.lobby_meta.talent_title_prefix_id = pid;
            let pre = ctx
                .configs
                .talent_title_prefix_cfgs
                .iter()
                .find(|p| p.id == pid)
                .map(|p| ctx.l10n.tr(&p.name).to_owned())
                .unwrap_or_default();
            let suf = ctx
                .configs
                .talent_title_suffix_cfgs
                .iter()
                .find(|s| s.id == ctx.profile.lobby_meta.talent_title_suffix_id)
                .map(|s| ctx.l10n.tr(&s.name).to_owned())
                .unwrap_or_default();
            if !pre.is_empty() || !suf.is_empty() {
                ctx.profile.lobby_meta.active_title = format!("{pre} {suf}").trim().to_owned();
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Updated talent title prefix!",
            );
        }
        LobbyAction::PickTalentTitleSuffix(sid) => {
            ctx.profile.lobby_meta.talent_title_suffix_id = sid;
            let pre = ctx
                .configs
                .talent_title_prefix_cfgs
                .iter()
                .find(|p| p.id == ctx.profile.lobby_meta.talent_title_prefix_id)
                .map(|p| ctx.l10n.tr(&p.name).to_owned())
                .unwrap_or_default();
            let suf = ctx
                .configs
                .talent_title_suffix_cfgs
                .iter()
                .find(|s| s.id == sid)
                .map(|s| ctx.l10n.tr(&s.name).to_owned())
                .unwrap_or_default();
            if !pre.is_empty() || !suf.is_empty() {
                ctx.profile.lobby_meta.active_title = format!("{pre} {suf}").trim().to_owned();
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Updated talent title suffix!",
            );
        }
        LobbyAction::OpenTalentResetConfirm => {
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentResetConfirm);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::ConfirmResetTalents(use_coupons) => {
            let cost = ctx
                .configs
                .talent_reset_cfgs
                .first()
                .map(|c| c.cost_monty_num.max(0) as u64)
                .unwrap_or(500);
            if use_coupons && ctx.profile.coupons < cost && ctx.profile.gold < cost {
                ctx.ui_state.status_toast = "Insufficient currency to reset talents.".to_owned();
                return;
            }
            if use_coupons {
                if ctx.profile.coupons >= cost {
                    ctx.profile.coupons -= cost;
                } else {
                    ctx.profile.gold = ctx.profile.gold.saturating_sub(cost);
                }
            }
            let refunded = ctx.profile.lobby_meta.talent_physique_lv
                + ctx.profile.lobby_meta.talent_mental_lv
                + ctx.profile.lobby_meta.unlocked_talent_ids.len() as u32
                + ctx
                    .profile
                    .lobby_meta
                    .talent_levels
                    .values()
                    .map(|&v| u32::from(v))
                    .sum::<u32>();
            ctx.profile.lobby_meta.talent_physique_lv = 1;
            ctx.profile.lobby_meta.talent_mental_lv = 1;
            ctx.profile.lobby_meta.unlocked_talent_ids.clear();
            ctx.profile.lobby_meta.equipped_talent_ids.clear();
            ctx.profile.lobby_meta.talent_levels.clear();
            for s in &mut ctx.profile.lobby_meta.talent_schemes {
                s.clear();
            }
            ctx.profile.lobby_meta.talent_points =
                (ctx.profile.lobby_meta.talent_points + refunded).max(50);
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::Talent);
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Reset all talents and refunded points!",
            );
        }
        LobbyAction::OpenTalentGet => {
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::TalentGet);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::DrawTalentPoints(mode) => {
            let lot = ctx.configs.talent_lottery_cfgs.get(usize::from(mode >= 2));
            let (cost, pulls) = match mode {
                1 => (lot.map(|l| l.more_counst.max(100) as u64).unwrap_or(4500), 10_u32),
                2 => (lot.map(|l| l.once_coust.max(100) as u64).unwrap_or(500), 1),
                3 => (lot.map(|l| l.more_counst.max(200) as u64).unwrap_or(2250), 5),
                _ => (lot.map(|l| l.once_coust.max(50) as u64).unwrap_or(500), 1),
            };
            let is_gold = mode >= 2;
            if is_gold && ctx.profile.gold < cost {
                ctx.ui_state.status_toast = "Insufficient Gold for talent draw.".to_owned();
            } else if !is_gold && ctx.profile.coupons < cost {
                ctx.ui_state.status_toast = "Insufficient Coupons for talent draw.".to_owned();
            } else {
                if is_gold {
                    ctx.profile.gold -= cost;
                } else {
                    ctx.profile.coupons -= cost;
                }
                let gained = pulls * 5;
                ctx.profile.lobby_meta.talent_points += gained;
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Acquired +{gained} Talent Points!"),
                );
            }
        }
        LobbyAction::ToggleTalentSchemeDropdown => {
            ctx.ui_state.talent_scheme_dropdown_open = !ctx.ui_state.talent_scheme_dropdown_open;
        }
        LobbyAction::SelectTalentScheme(idx) => {
            let idx = idx.min(2);
            if ctx.profile.lobby_meta.talent_schemes.len() < 3 {
                ctx.profile.lobby_meta.talent_schemes.resize(3, Vec::new());
            }
            let cur = usize::from(ctx.profile.lobby_meta.talent_active_scheme.min(2));
            ctx.profile.lobby_meta.talent_schemes[cur] =
                ctx.profile.lobby_meta.equipped_talent_ids.clone();
            ctx.profile.lobby_meta.talent_active_scheme = idx;
            ctx.profile.lobby_meta.equipped_talent_ids =
                ctx.profile.lobby_meta.talent_schemes[usize::from(idx)].clone();
            ctx.ui_state.talent_scheme_dropdown_open = false;
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Switched to Talent Scheme {}", idx + 1),
            );
        }
        LobbyAction::OpenHelpPanel(topic_id) => {
            ctx.ui_state.help_topic_id = topic_id;
            ctx.ui_state.help_return_panel = match ctx.ui_state.active_tab {
                LobbyTab::Native(p) if p != NativeLobbyPanel::Help => Some(p),
                _ => None,
            };
            ctx.ui_state.active_tab = LobbyTab::Native(NativeLobbyPanel::Help);
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::CloseHelpPanel => {
            if let Some(ret) = ctx.ui_state.help_return_panel.take() {
                ctx.ui_state.active_tab = LobbyTab::Native(ret);
            } else {
                ctx.ui_state.active_tab = LobbyTab::Overview;
            }
            ctx.ui_state.status_toast.clear();
        }
        LobbyAction::SaveBlueprintSlot => {
            let disk_base = BaseSaveData::load_from_disk(&BaseSaveData::resolve_save_path());
            let next_id = ctx
                .profile
                .lobby_meta
                .saved_blueprints
                .iter()
                .map(|b| b.id)
                .max()
                .unwrap_or(0)
                + 1;
            let part_count = disk_base.as_ref().map_or(24, |b| (b.structures.len() as u32).max(12));
            let slot = SavedBlueprintSlot {
                id: next_id,
                name: format!("Fortress Blueprint #{next_id}"),
                part_count,
                floor_count: (part_count / 4).max(2),
                wood_cost: disk_base.as_ref().map_or(240, |b| b.wood.max(120)),
                stone_cost: disk_base.as_ref().map_or(140, |b| b.stone.max(80)),
            };
            if ctx.profile.lobby_meta.saved_blueprints.len() < 12 {
                ctx.profile.lobby_meta.saved_blueprints.push(slot);
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Saved blueprint #{next_id}."),
            );
        }
        LobbyAction::DeleteBlueprintSlot => {
            if ctx.profile.lobby_meta.saved_blueprints.len() > 1 {
                ctx.profile.lobby_meta.saved_blueprints.pop();
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Removed last blueprint slot.",
                );
            } else {
                ctx.ui_state.status_toast = "Keep at least one starter blueprint.".to_owned();
            }
        }
        LobbyAction::UpgradeBlueprintSlot => {
            if ctx.profile.gold >= 200 && !ctx.profile.lobby_meta.saved_blueprints.is_empty() {
                ctx.profile.gold -= 200;
                if let Some(first) = ctx.profile.lobby_meta.saved_blueprints.first_mut() {
                    first.part_count += 4;
                    first.floor_count += 1;
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Expanded blueprint capacity!",
                );
            } else {
                ctx.ui_state.status_toast = "Need 200 Gold to upgrade blueprint.".to_owned();
            }
        }
        LobbyAction::ClaimAchievementReward => {
            let next_id = ctx
                .configs
                .achievement_tasks
                .iter()
                .map(|a| a.id)
                .find(|id| !ctx.profile.lobby_meta.claimed_achievement_ids.contains(id))
                .unwrap_or(1);
            if !ctx
                .profile
                .lobby_meta
                .claimed_achievement_ids
                .contains(&next_id)
            {
                ctx.profile
                    .lobby_meta
                    .claimed_achievement_ids
                    .push(next_id);
                let (title, grants) = resolve_achievement_reward(&ctx.configs, &ctx.l10n, next_id);
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards(&title, grants);
                }
                dispatch_lobby_op(ctx, LOBBY_OP_CLAIM_ACHIEVEMENT, next_id, 0, "");
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed {title} ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = "Achievement rewards already claimed.".to_owned();
            }
        }
        LobbyAction::ClaimAchievementById(ach_id) => {
            if !ctx
                .profile
                .lobby_meta
                .claimed_achievement_ids
                .contains(&ach_id)
            {
                ctx.profile.lobby_meta.claimed_achievement_ids.push(ach_id);
                let (title, grants) = resolve_achievement_reward(&ctx.configs, &ctx.l10n, ach_id);
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards(&title, grants);
                }
                dispatch_lobby_op(ctx, LOBBY_OP_CLAIM_ACHIEVEMENT, ach_id, 0, "");
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed {title} ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = format!("Achievement #{ach_id} already claimed.");
            }
        }
        LobbyAction::SelectMailId(mail_id) => {
            ctx.ui_state.selected_mail_id = mail_id;
        }
        LobbyAction::ClaimMailReward => {
            let target_id = if ctx.ui_state.selected_mail_id > 0 {
                ctx.ui_state.selected_mail_id
            } else {
                1
            };
            let mut grants: Vec<crate::ui::reward_panel::RewardItemGrant> = Vec::new();
            for mid in [target_id, 1, 2, 3] {
                if !ctx.profile.lobby_meta.deleted_mail_ids.contains(&mid)
                    && !ctx.profile.lobby_meta.claimed_mail_ids.contains(&mid)
                {
                    ctx.profile.lobby_meta.claimed_mail_ids.push(mid);
                    let mail_drop_idx = (mid as usize).saturating_sub(1);
                    let resolved = ctx
                        .configs
                        .drop_item_cfgs
                        .get(mail_drop_idx)
                        .map(|d| {
                            crate::ui::reward_panel::resolve_drop_id_rewards(
                                &ctx.configs,
                                &ctx.l10n,
                                d.id,
                            )
                        })
                        .filter(|g| !g.is_empty())
                        .unwrap_or_else(|| {
                            vec![crate::ui::reward_panel::RewardItemGrant {
                                drop_type: 0,
                                item_id: 1,
                                count: if mid == 1 { 500 } else { 250 },
                                is_binding: false,
                                name: "Gold".to_owned(),
                                icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_jb"),
                                quality: 3,
                            }]
                        });
                    grants.extend(resolved);
                    dispatch_lobby_op(ctx, LOBBY_OP_CLAIM_MAIL, mid as i32, 0, "");
                    if mid == target_id && ctx.ui_state.selected_mail_id > 0 {
                        break;
                    }
                }
            }
            if !grants.is_empty() {
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards("HQ Mail Attachments", grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed {summary} from HQ Mail!"),
                );
            } else {
                ctx.ui_state.status_toast = "Mail attachment already claimed.".to_owned();
            }
        }
        LobbyAction::DeleteReadMail => {
            let mut deleted = 0;
            for mid in [1_u32, 2, 3] {
                if !ctx.profile.lobby_meta.deleted_mail_ids.contains(&mid) {
                    ctx.profile.lobby_meta.deleted_mail_ids.push(mid);
                    if !ctx.profile.lobby_meta.claimed_mail_ids.contains(&mid) {
                        ctx.profile.lobby_meta.claimed_mail_ids.push(mid);
                    }
                    deleted += 1;
                    break;
                }
            }
            if deleted > 0 {
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Deleted read mail.",
                );
            }
        }
        LobbyAction::AddSampleFriend => {
            let idx = ctx.profile.lobby_meta.friends.len() + 1;
            let name = format!("Survivor_{idx:02}");
            if !ctx
                .profile
                .lobby_meta
                .friends
                .iter()
                .any(|f| f.name == name)
            {
                ctx.profile.lobby_meta.friends.push(SavedFriendEntry {
                    name: name.clone(),
                    note: "Island Squad".to_owned(),
                    online: true,
                    relation_lv: 1,
                });
                dispatch_lobby_op(ctx, LOBBY_OP_FRIEND_ACTION, idx as i32, 1, &name);
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Added friend {name}."),
                );
            }
        }
        LobbyAction::RemoveFirstFriend => {
            if !ctx.profile.lobby_meta.friends.is_empty() {
                let removed = ctx.profile.lobby_meta.friends.remove(0);
                dispatch_lobby_op(ctx, LOBBY_OP_FRIEND_ACTION, 0, 0, &removed.name);
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Removed friend {}.", removed.name),
                );
            } else {
                ctx.ui_state.status_toast = "Friend list is empty.".to_owned();
            }
        }
        LobbyAction::AddLeaderboardFriend => {
            let name = "Commander_UA".to_owned();
            if !ctx
                .profile
                .lobby_meta
                .friends
                .iter()
                .any(|f| f.name == name)
            {
                ctx.profile.lobby_meta.friends.push(SavedFriendEntry {
                    name: name.clone(),
                    note: "Leaderboard Top".to_owned(),
                    online: true,
                    relation_lv: 2,
                });
                dispatch_lobby_op(ctx, LOBBY_OP_FRIEND_ACTION, 1, 1, &name);
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Added Commander_UA to friends!",
                );
            } else {
                ctx.ui_state.status_toast = "Commander_UA is already your friend.".to_owned();
            }
        }
        LobbyAction::ApplyOrCreateLegion(create) => {
            if create {
                let legion = "Nova Survivors".to_owned();
                ctx.profile.lobby_meta.joined_legion_id = Some(901);
                ctx.profile.lobby_meta.legion_name = legion.clone();
                ctx.profile.lobby_meta.legion_notice = "Recruiting active survivors!".to_owned();
                dispatch_lobby_op(ctx, LOBBY_OP_CREATE_OR_JOIN_LEGION, 0, 1, &legion);
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Created legion Nova Survivors!",
                );
            } else {
                let legion = "Rust Vanguard".to_owned();
                ctx.profile.lobby_meta.joined_legion_id = Some(101);
                ctx.profile.lobby_meta.legion_name = legion.clone();
                ctx.profile.lobby_meta.legion_notice = "Joined Rust Vanguard.".to_owned();
                dispatch_lobby_op(ctx, LOBBY_OP_CREATE_OR_JOIN_LEGION, 101, 0, &legion);
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Joined legion Rust Vanguard!",
                );
            }
        }
        LobbyAction::RefreshLeaderboardOrLegions => {
            dispatch_lobby_op(ctx, LOBBY_OP_QUERY_LEADERBOARD, 0, 0, "");
            ctx.ui_state.status_toast = "Synced rankings & legions with GS.".to_owned();
        }
        LobbyAction::SendChatQuickMessage => {
            let channel = ctx.ui_state.native_panel_page.clamp(0, 6) as u8;
            let n = ctx.profile.lobby_meta.chat_history.len() + 1;
            let phrase = crate::chat_mgr::QUICK_CHAT_PHRASES
                [(n - 1) % crate::chat_mgr::QUICK_CHAT_PHRASES.len()];
            let text = if n <= 2 {
                format!("Squad check #{n}: ready to deploy!")
            } else {
                format!("Squad check #{n}: {phrase}")
            };
            let sender = ctx.profile.role_name.clone();
            let now = ctx.time.as_deref().map_or(0.0, |t| t.elapsed_secs_f64());
            let ch_enum = crate::chat_mgr::ChatChannel::from_u8(channel);
            if let Some(ref mut cm) = ctx.chat_mgr {
                let b_id = cm.equipped_bubble_id;
                let h_kind = cm.horn_mode;
                cm.record_local_sent(ch_enum, 1, &sender, &text, h_kind, b_id, now);
            }
            ctx.profile.lobby_meta.chat_history.push(SavedChatEntry {
                channel,
                sender: sender.clone(),
                text: text.clone(),
            });
            if ctx.profile.lobby_meta.chat_history.len() > 24 {
                ctx.profile.lobby_meta.chat_history.remove(0);
            }
            if let Some(ref mut gs) = ctx.client_gs {
                gs.send_chat(channel, &sender, &text);
            } else {
                ctx.client.send_chat(channel, &text);
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                "Sent lobby chat message.",
            );
        }
        LobbyAction::SubmitChatMessage => {
            let typed = ctx.ui_state.chat_input_text.trim().to_owned();
            let raw = if typed.is_empty() {
                let n = ctx.profile.lobby_meta.chat_history.len() + 1;
                format!("Squad check #{n}: ready to deploy!")
            } else {
                typed
            };
            let now = ctx.time.as_deref().map_or(100.0, |t| t.elapsed_secs_f64());
            let has_legion = !ctx.profile.lobby_meta.legion_name.trim().is_empty()
                || ctx.profile.lobby_meta.joined_legion_id.is_some();
            if let Some(ref mut cm) = ctx.chat_mgr {
                match cm.validate_and_prepare_send(&raw, now, has_legion, &ctx.configs) {
                    Ok(crate::chat_mgr::ChatSendAction::Slash(cmd)) => {
                        ctx.ui_state.chat_input_text.clear();
                        match cmd {
                            crate::chat_mgr::ChatSlashCommand::ToggleGmPanel => {
                                if let Some(ref mut gm) = ctx.gm_panel {
                                    gm.toggle_open();
                                    ctx.ui_state.status_toast =
                                        format!("GM Console: {}", if gm.open { "Open" } else { "Closed" });
                                }
                            }
                            crate::chat_mgr::ChatSlashCommand::ExecGm(cmd_str) => {
                                if let Some(ref mut gm) = ctx.gm_panel {
                                    let mut gm_ctx = crate::ui::gm_panel::GmCmdCtx {
                                        configs: &ctx.configs,
                                        l10n: &ctx.l10n,
                                        profile: &mut ctx.profile,
                                        reward_mgr: ctx.reward_mgr.as_deref_mut(),
                                        alert_mgr: ctx.alert_mgr.as_deref_mut(),
                                        gm: gm.as_mut(),
                                    };
                                    let res = crate::ui::gm_panel::execute_gm_command(
                                        &cmd_str,
                                        &mut gm_ctx,
                                    );
                                    persist_profile_with_toast(
                                        &ctx.profile,
                                        &ctx.profile_storage.0,
                                        &mut ctx.ui_state,
                                        &res,
                                    );
                                }
                            }
                        }
                    }
                    Ok(crate::chat_mgr::ChatSendAction::Broadcast {
                        channel,
                        text,
                        horn_kind,
                        bubble_id,
                    }) => {
                        ctx.ui_state.chat_input_text.clear();
                        let sender = ctx.profile.role_name.clone();
                        cm.record_local_sent(channel, 1, &sender, &text, horn_kind, bubble_id, now);
                        ctx.profile.lobby_meta.chat_history.push(SavedChatEntry {
                            channel: channel.as_u8(),
                            sender: sender.clone(),
                            text: text.clone(),
                        });
                        if ctx.profile.lobby_meta.chat_history.len() > 24 {
                            ctx.profile.lobby_meta.chat_history.remove(0);
                        }
                        if let Some(ref mut gs) = ctx.client_gs {
                            gs.send_chat(channel.as_u8(), &sender, &text);
                        } else {
                            ctx.client.send_chat(channel.as_u8(), &text);
                        }
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            "Sent lobby chat message.",
                        );
                    }
                    Err(err) => {
                        let tip = err.display_tip();
                        if let Some(ref mut al) = ctx.alert_mgr {
                            match err {
                                crate::chat_mgr::ChatSendError::ForbiddenWord { str_id, .. } => {
                                    let loc = ctx.configs.get_string(&ctx.l10n, str_id, &[]);
                                    if loc.trim().is_empty() {
                                        al.show(tip.clone());
                                    } else {
                                        al.force_show_str_id(&ctx.configs, &ctx.l10n, str_id, &[]);
                                    }
                                }
                                _ => al.show(tip.clone()),
                            }
                        }
                        ctx.ui_state.status_toast = tip;
                    }
                }
            } else {
                let channel = ctx.ui_state.native_panel_page.clamp(0, 6) as u8;
                ctx.ui_state.chat_input_text.clear();
                let sender = ctx.profile.role_name.clone();
                ctx.profile.lobby_meta.chat_history.push(SavedChatEntry {
                    channel,
                    sender: sender.clone(),
                    text: raw.clone(),
                });
                if ctx.profile.lobby_meta.chat_history.len() > 24 {
                    ctx.profile.lobby_meta.chat_history.remove(0);
                }
                if let Some(ref mut gs) = ctx.client_gs {
                    gs.send_chat(channel, &sender, &raw);
                } else {
                    ctx.client.send_chat(channel, &raw);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    "Sent lobby chat message.",
                );
            }
        }
        LobbyAction::ToggleChatEmojiDrawer => {
            if let Some(ref mut cm) = ctx.chat_mgr {
                cm.emoji_drawer_open = !cm.emoji_drawer_open;
            }
        }
        LobbyAction::InsertChatEmojiIndex(idx) => {
            if let Some(&(token, _)) = crate::chat_mgr::CHAT_EMOJI_TOKENS.get(idx) {
                if !ctx.ui_state.chat_input_text.is_empty()
                    && !ctx.ui_state.chat_input_text.ends_with(' ')
                {
                    ctx.ui_state.chat_input_text.push(' ');
                }
                ctx.ui_state.chat_input_text.push_str(token);
                if let Some(ref mut cm) = ctx.chat_mgr {
                    cm.emoji_drawer_open = false;
                }
                ctx.ui_state.status_toast = format!("Added emoji {token}");
            }
        }
        LobbyAction::CycleChatHornMode => {
            if let Some(ref mut cm) = ctx.chat_mgr {
                let mode = cm.cycle_horn_mode();
                let label = match mode {
                    1 => "Small Horn (100 chars)",
                    2 => "Big Horn (100 chars)",
                    _ => "Normal Chat (60 chars)",
                };
                ctx.ui_state.status_toast = format!("Chat Mode: {label}");
            }
        }
        LobbyAction::CycleChatBubbleSkin => {
            if let Some(ref mut cm) = ctx.chat_mgr {
                let bid = cm.cycle_bubble_skin();
                let style = crate::chat_mgr::ChatMgr::resolve_bubble_style(bid, &ctx.configs);
                ctx.ui_state.status_toast = format!("Chat Bubble: {}", style.name);
            }
        }
        LobbyAction::SelectChatVisibleRowPlayer(row_idx) => {
            if let Some(ref mut cm) = ctx.chat_mgr {
                let ch = cm.active_channel;
                let msgs = cm.messages_for(ch);
                let skip = msgs.len().saturating_sub(16);
                if let Some(m) = msgs.iter().skip(skip).nth(row_idx) {
                    cm.selected_player = Some((m.sender_id, m.sender_name.clone()));
                }
            }
        }
        LobbyAction::CloseChatPlayerMenu => {
            if let Some(ref mut cm) = ctx.chat_mgr {
                cm.selected_player = None;
            }
        }
        LobbyAction::ChatPlayerAction(act_idx) => {
            let target = ctx.chat_mgr.as_deref().and_then(|cm| cm.selected_player.clone());
            if let Some((pid, pname)) = target {
                match act_idx {
                    0 => {
                        ctx.ui_state.status_toast =
                            format!("Inspector: {pname} (ID #{pid})");
                    }
                    1 => {
                        if !ctx
                            .profile
                            .lobby_meta
                            .friends
                            .iter()
                            .any(|f| f.name == pname)
                        {
                            ctx.profile.lobby_meta.friends.push(SavedFriendEntry {
                                name: pname.clone(),
                                note: "From World Chat".to_owned(),
                                online: true,
                                relation_lv: 1,
                            });
                            persist_profile_with_toast(
                                &ctx.profile,
                                &ctx.profile_storage.0,
                                &mut ctx.ui_state,
                                &format!("Added {pname} to friends."),
                            );
                        }
                    }
                    2 => {
                        if let Some(ref mut cm) = ctx.chat_mgr {
                            cm.private_target = Some((pid, pname.clone()));
                            cm.set_active_channel(crate::chat_mgr::ChatChannel::Private);
                        }
                        ctx.ui_state.native_panel_page = 1;
                        ctx.ui_state.status_toast = format!("Whispering @{pname}");
                    }
                    3 => {
                        ctx.ui_state.status_toast = format!("Sent squad invite to {pname}!");
                        if let Some(ref mut al) = ctx.alert_mgr {
                            al.show(format!("Invited {pname} to your squad."));
                        }
                    }
                    4 => {
                        if let Some(ref mut cm) = ctx.chat_mgr {
                            cm.blocked_ids.insert(pid);
                        }
                        if !ctx.profile.lobby_meta.blacklisted_names.contains(&pname) {
                            ctx.profile.lobby_meta.blacklisted_names.push(pname.clone());
                        }
                        persist_profile_with_toast(
                            &ctx.profile,
                            &ctx.profile_storage.0,
                            &mut ctx.ui_state,
                            &format!("Muted & blocked {pname}."),
                        );
                    }
                    _ => {
                        if let Some(ref mut al) = ctx.alert_mgr {
                            al.show(format!("Submitted report against {pname}."));
                        }
                        ctx.ui_state.status_toast = format!("Reported {pname} for review.");
                    }
                }
            }
            if let Some(ref mut cm) = ctx.chat_mgr {
                cm.selected_player = None;
            }
        }
        LobbyAction::SpinActivityWheel => {
            let grants = crate::ui::reward_panel::resolve_drop_id_rewards(&ctx.configs, &ctx.l10n, 3413);
            let grants = if grants.is_empty() {
                vec![
                    crate::ui::reward_panel::RewardItemGrant {
                        drop_type: 0,
                        item_id: 1,
                        count: 300,
                        is_binding: false,
                        name: "Gold".to_owned(),
                        icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_jb"),
                        quality: 3,
                    },
                    crate::ui::reward_panel::RewardItemGrant {
                        drop_type: 2,
                        item_id: 2,
                        count: 15,
                        is_binding: false,
                        name: "Diamonds".to_owned(),
                        icon_path: crate::config::resolve_ui_icon_path("shop/shop_xz_dzs_1"),
                        quality: 4,
                    },
                ]
            } else {
                grants
            };
            crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
            let summary = crate::ui::reward_panel::format_reward_summary(&grants);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("Lucky Supply Wheel", grants);
            }
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Lucky Wheel Spin: {summary}!"),
            );
        }
        LobbyAction::RedeemCdkCode => {
            let code = ctx.ui_state.cdk_input_text.trim().to_owned();
            if code.is_empty() {
                ctx.ui_state.status_toast = "Enter a CDK gift code first.".to_owned();
            } else {
                ctx.ui_state.cdk_input_text.clear();
                let grants = vec![
                    crate::ui::reward_panel::RewardItemGrant {
                        drop_type: 0,
                        item_id: 1,
                        count: 500,
                        is_binding: false,
                        name: "Gold".to_owned(),
                        icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_jb"),
                        quality: 3,
                    },
                    crate::ui::reward_panel::RewardItemGrant {
                        drop_type: 19,
                        item_id: 4,
                        count: 25,
                        is_binding: false,
                        name: "Coupons".to_owned(),
                        icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_hz_cq"),
                        quality: 4,
                    },
                ];
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards(format!("CDK: {code}"), grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Redeemed CDK `{code}` ({summary})!"),
                );
            }
        }
        LobbyAction::ClaimDailySignIn => {
            let next_day = (1u32..=7)
                .find(|d| !ctx.profile.lobby_meta.signed_in_days.contains(d));
            if let Some(day) = next_day {
                claim_signin_day(day, ctx);
            } else {
                ctx.ui_state.status_toast = "All 7 sign-in days claimed.".to_owned();
            }
        }
        LobbyAction::ClaimDailySignInDay(day) => {
            if !ctx.profile.lobby_meta.signed_in_days.contains(&day) {
                claim_signin_day(day, ctx);
            } else {
                ctx.ui_state.status_toast = format!("Day {day} reward already claimed.");
            }
        }
        LobbyAction::ClaimActivityById(act_id) => {
            if !ctx.profile.lobby_meta.claimed_activity_ids.contains(&act_id) {
                ctx.profile.lobby_meta.claimed_activity_ids.push(act_id);
                let grants = ctx
                    .configs
                    .activity_tasks
                    .iter()
                    .find(|a| a.id == act_id)
                    .and_then(|a| a.task_ids.first().copied())
                    .map(|tid| {
                        crate::ui::reward_panel::resolve_task_rewards(&ctx.configs, &ctx.l10n, tid)
                    })
                    .filter(|g| !g.is_empty())
                    .unwrap_or_else(|| fallback_gold_grant(200));
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards(format!("Event Task #{act_id}"), grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed Event #{act_id} ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = format!("Event #{act_id} already claimed.");
            }
        }
        LobbyAction::ClaimDailyGift => {
            let next_gift = (1u32..=5)
                .find(|id| !ctx.profile.lobby_meta.claimed_daily_gifts.contains(id));
            if let Some(gift_id) = next_gift {
                ctx.profile.lobby_meta.claimed_daily_gifts.push(gift_id);
                let drop_id = ctx
                    .configs
                    .daily_gift_cfgs
                    .iter()
                    .find(|d| d.id as u32 == gift_id)
                    .map(|d| d.drop_id)
                    .or_else(|| {
                        ctx.configs
                            .base_everyday_gift_cfgs
                            .get((gift_id as usize).saturating_sub(1))
                            .map(|b| b.drop_id)
                    })
                    .unwrap_or(3413);
                let mut grants =
                    crate::ui::reward_panel::resolve_drop_id_rewards(&ctx.configs, &ctx.l10n, drop_id);
                if grants.is_empty() {
                    grants = fallback_gold_grant(250);
                }
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards(format!("Daily Gift #{gift_id}"), grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed Daily Gift #{gift_id} ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = "Daily gifts claimed for today.".to_owned();
            }
        }
        LobbyAction::ClaimFirstPunch => {
            if !ctx.profile.lobby_meta.first_punch_claimed {
                ctx.profile.lobby_meta.first_punch_claimed = true;
                let mut grants =
                    crate::ui::reward_panel::resolve_drop_id_rewards(&ctx.configs, &ctx.l10n, 40006);
                if grants.is_empty() {
                    grants = fallback_gold_grant(500);
                }
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards("First Recharge Starter Pack", grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed First Recharge Starter Pack ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = "Starter pack already claimed.".to_owned();
            }
        }
        LobbyAction::ClaimVipDaily => {
            if !ctx.profile.lobby_meta.vip_daily_claimed {
                ctx.profile.lobby_meta.vip_daily_claimed = true;
                let drop_id = ctx
                    .configs
                    .blue_diamond_gift_cfgs
                    .first()
                    .map(|b| b.drop_id)
                    .unwrap_or(7049);
                let mut grants =
                    crate::ui::reward_panel::resolve_drop_id_rewards(&ctx.configs, &ctx.l10n, drop_id);
                if grants.is_empty() {
                    grants = fallback_gold_grant(300);
                }
                crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
                let summary = crate::ui::reward_panel::format_reward_summary(&grants);
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.show_rewards("Daily VIP Crate", grants);
                }
                persist_profile_with_toast(
                    &ctx.profile,
                    &ctx.profile_storage.0,
                    &mut ctx.ui_state,
                    &format!("Claimed Daily VIP Crate ({summary})!"),
                );
            } else {
                ctx.ui_state.status_toast = "Daily VIP Crate already claimed.".to_owned();
            }
        }
        LobbyAction::CycleLobbyTitleOrBg => {
            const TITLES: &[&str] = &[
                "Island Survivor",
                "Port Commander",
                "Helicopter Hunter",
                "Master Builder",
            ];
            let idx = TITLES
                .iter()
                .position(|t| *t == ctx.profile.lobby_meta.active_title)
                .map(|i| (i + 1) % TITLES.len())
                .unwrap_or(0);
            ctx.profile.lobby_meta.active_title = TITLES[idx].to_owned();
            let bg_count = ctx.configs.main_bgs.len().max(1);
            ctx.profile.selected_bg_idx = (ctx.profile.selected_bg_idx + 1) % bg_count;
            persist_profile_with_toast(
                &ctx.profile,
                &ctx.profile_storage.0,
                &mut ctx.ui_state,
                &format!("Equipped title: {}", TITLES[idx]),
            );
        }
    }
    ctx.ui_state.dirty = true;
}

fn on_lobby_action(
    activate: On<Activate>,
    actions: Query<&LobbyAction>,
    mut commands: Commands,
    mut ctx: LobbyActionCtx,
) {
    let Ok(&act) = actions.get(activate.entity) else {
        return;
    };
    execute_lobby_action(act, &mut commands, &mut ctx);
}

fn fallback_gold_grant(count: u64) -> Vec<crate::ui::reward_panel::RewardItemGrant> {
    vec![crate::ui::reward_panel::RewardItemGrant {
        drop_type: 0,
        item_id: 1,
        count,
        is_binding: false,
        name: "Gold".to_owned(),
        icon_path: crate::config::resolve_ui_icon_path("tubiao/tb_jb"),
        quality: 3,
    }]
}

fn resolve_achievement_reward(
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    ach_id: i32,
) -> (String, Vec<crate::ui::reward_panel::RewardItemGrant>) {
    if let Some(ach) = configs.achievement_tasks.iter().find(|a| a.id == ach_id) {
        let title_raw = crate::ui::panel_loader::strip_rich_text_tags(l10n.tr(&ach.name));
        let title = if title_raw.trim().is_empty() {
            format!("Achievement #{ach_id}")
        } else {
            format!("Achievement: {}", title_raw.trim())
        };
        if let Some(tid) = ach.task_ids.first().copied() {
            let grants = crate::ui::reward_panel::resolve_task_rewards(configs, l10n, tid);
            if !grants.is_empty() {
                return (title, grants);
            }
        }
        return (title, fallback_gold_grant(250));
    }
    (format!("Achievement #{ach_id}"), fallback_gold_grant(250))
}

fn claim_signin_day(day: u32, ctx: &mut LobbyActionCtx) {
    ctx.profile.lobby_meta.signed_in_days.push(day);
    let mut grants = ctx
        .configs
        .seven_day_signins
        .iter()
        .find(|d| d.id as u32 == day)
        .map(|d| crate::ui::reward_panel::resolve_drop_id_rewards(&ctx.configs, &ctx.l10n, d.drop_id))
        .unwrap_or_default();
    if grants.is_empty() {
        grants = fallback_gold_grant(150);
    }
    crate::ui::reward_panel::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
    let summary = crate::ui::reward_panel::format_reward_summary(&grants);
    if let Some(ref mut rm) = ctx.reward_mgr {
        rm.show_rewards(format!("7-Day Sign-In: Day {day}"), grants);
    }
    persist_profile_with_toast(
        &ctx.profile,
        &ctx.profile_storage.0,
        &mut ctx.ui_state,
        &format!("Checked in Day {day} ({summary})!"),
    );
}

fn persist_profile_with_toast(
    profile: &PlayerProfileSave,
    path: &std::path::Path,
    ui_state: &mut MainLobbyUiState,
    ok_msg: &str,
) {
    let result = if let Some(preview) = &ui_state.establish_preview {
        let mut committed = profile.clone();
        preview.restore(&mut committed);
        committed.save_to_disk(path)
    } else {
        profile.save_to_disk(path)
    };
    ui_state.status_toast = match result {
        Ok(()) => ok_msg.to_owned(),
        Err(e) => format!("Save warning: {e}"),
    };
}

#[cfg(test)]
mod battle_settings_tests {
    use super::*;
    use super::establish_tests::{act, character_action_app};

    #[test]
    fn capture_cancel_stays_in_settings_and_closing_waits_for_input_release() {
        let path = std::env::temp_dir().join(format!("devx-battle-keys-{}.json", std::process::id()));
        let mut app = character_action_app(path.clone());
        app.insert_resource(crate::config::load_small_configs_for_tests())
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<crate::survival::SurvivalSessionState>()
            .add_systems(Update, (lobby_panels::capture_native_keys, route_battle_settings).chain());
        app.world_mut().resource_mut::<crate::survival::SurvivalSessionState>().settings_open = true;
        {
            let mut ui = app.world_mut().resource_mut::<MainLobbyUiState>();
            ui.active_tab = LobbyTab::Settings;
            ui.settings_subtab = 7;
            ui.editing_native_key = Some((24, 1));
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Back);
        app.update();
        assert_eq!(PlayerProfileSave::load_from_disk_or_default(&path).native_keybinds[&24][1], vec![306, 326]);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset_all();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut().resource_mut::<MainLobbyUiState>().editing_native_key = Some((24, 0));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        assert!(app.world().resource::<crate::survival::SurvivalSessionState>().settings_open);
        assert!(app.world().resource::<MainLobbyUiState>().editing_native_key.is_none());
        act(&mut app, LobbyAction::ResetNativeKeys);
        assert!(PlayerProfileSave::load_from_disk_or_default(&path).native_keybinds.is_empty());
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        let session = app.world().resource::<crate::survival::SurvivalSessionState>();
        assert!(!session.settings_open && session.settings_blocks_input());
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.update();
        assert!(!app.world().resource::<crate::survival::SurvivalSessionState>().settings_blocks_input());
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(test)]
mod establish_tests {
    use crate::config::{ServerEntry, ServerModeType, ServerStatus};
    use crate::ui::panel_loader::UiPanelNodeDto;
    use bevy::ecs::system::RunSystemOnce;

    use super::*;

    #[derive(Resource)]
    struct EstablishFixture(BoundUiPanel);

    pub(super) fn character_action_app(path: std::path::PathBuf) -> App {
        let mut app = App::new();
        app.init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<PlayerProfileSave>()
            .insert_resource(PlayerProfileStorage(path))
            .init_resource::<MainLobbyUiState>()
            .init_resource::<MainLobbyStageState>()
            .init_resource::<NetClientState>()
            .init_resource::<crate::war_choice::WarChoiceState>()
            .init_resource::<NextState<AppState>>()
            .init_resource::<AuthMgr>()
            .init_resource::<PlatformMgr>()
            .init_resource::<crate::role_mgr::RoleMgr>()
            .init_resource::<crate::store_mgr::StoreMgr>()
            .add_message::<UiTextInputChanged>()
            .add_message::<UiSliderChanged>()
            .add_message::<UiToggleChanged>()
            .add_message::<BoundUiClick>()
            .add_systems(
                Update,
                (
                    sync_establish_preview,
                    handle_lobby_widget_events,
                    handle_lobby_bound_clicks,
                )
                    .chain(),
            );
        app
    }

    pub(super) fn act(app: &mut App, action: LobbyAction) {
        app.world_mut()
            .run_system_once(move |mut commands: Commands, mut ctx: LobbyActionCtx| {
                execute_lobby_action(action, &mut commands, &mut ctx);
            })
            .expect("lobby action");
    }

    fn owned_remodel_app(path: std::path::PathBuf) -> (App, PlayerProfileSave) {
        let mut app = character_action_app(path.clone());
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.activate_role("OwnedAccount", 42);
            profile.role_name = "Hero".into();
            profile.gold = 6_000;
            profile.complete_role_creation("OwnedAccount", 42);
            profile.save_to_disk(&path).unwrap();
        }
        let committed = app.world().resource::<PlayerProfileSave>().clone();
        act(&mut app, LobbyAction::SwitchTab(LobbyTab::Establish));
        act(&mut app, LobbyAction::SetGenderMale(false));
        act(&mut app, LobbyAction::SelectEstablishHair(1, 23501));
        act(&mut app, LobbyAction::SelectSkinColorId(10));
        act(&mut app, LobbyAction::SelectHairColorId(101));
        (app, committed)
    }

    fn server_role_action_app(path: std::path::PathBuf) -> App {
        let mut app = character_action_app(path.clone());
        app.world_mut()
            .resource_mut::<GameConfigs>()
            .server_list
            .servers = [17, 42, 77]
            .into_iter()
            .map(|id| ServerEntry {
                id,
                mode: ServerModeType::BattleRoyale100,
                name: format!("Test server {id}"),
                gate_url: "127.0.0.1".into(),
                port: 0,
                status: ServerStatus::Smooth,
                shenhe: 0,
            })
            .collect();
        {
            let mut auth = app.world_mut().resource_mut::<AuthMgr>();
            auth.set_auth("LoginAccount", "Session");
            auth.server_id = 17;
        }
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.activate_role("LoginAccount", 17);
            profile.role_name = "Alice".into();
            profile.level = 10;
            profile.exp = 123;
            profile.gold = 9_000;
            profile.complete_role_creation("LoginAccount", 17);
            profile.activate_role("LoginAccount", 42);
            profile.role_name = "Bella".into();
            profile.level = 7;
            profile.exp = 456;
            profile.gold = 6_000;
            profile.sex_male = false;
            profile.head_item_id = 23501;
            profile.skin_color_id = 10;
            profile.hair_color_id = 101;
            profile.complete_role_creation("LoginAccount", 42);
            assert!(profile.activate_role("LoginAccount", 17));
            profile.save_to_disk(&path).unwrap();
        }
        app
    }

    #[test]
    fn cycling_servers_restores_separate_owned_roles_and_can_return_from_missing_role() {
        let path = std::env::temp_dir().join(format!(
            "devx-server-role-cycle-{}.json",
            std::process::id()
        ));
        let mut app = server_role_action_app(path.clone());
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.level = 11;
            profile.gold = 8_123;
            profile.head_item_id = 20501;
        }
        act(&mut app, LobbyAction::CycleServer);
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.account_name, "LoginAccount");
        assert_eq!(profile.role_name, "Bella");
        assert_eq!((profile.level, profile.exp, profile.gold), (7, 456, 6_000));
        assert!(!profile.sex_male);
        assert_eq!(
            (
                profile.head_item_id,
                profile.skin_color_id,
                profile.hair_color_id
            ),
            (23501, 10, 101)
        );
        assert_eq!(app.world().resource::<AuthMgr>().server_id, 42);
        assert!(!app.world().resource::<MainLobbyUiState>().force_create);
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("LoginAccount", 17));
        assert_eq!(
            (
                saved.role_name.as_str(),
                saved.level,
                saved.gold,
                saved.head_item_id
            ),
            ("Alice", 11, 8_123, 20501)
        );

        act(&mut app, LobbyAction::CycleServer);
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.account_name, "LoginAccount");
        assert!(profile.role_name.is_empty());
        assert!(profile.active_role_key.is_none());
        assert!(!profile.has_saved_role("LoginAccount", 77));
        assert_eq!(app.world().resource::<AuthMgr>().server_id, 77);
        assert!(app.world().resource::<MainLobbyUiState>().force_create);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Establish
        );
        act(&mut app, LobbyAction::SetGenderMale(false));
        act(&mut app, LobbyAction::SelectEstablishHair(1, 23599));
        app.world_mut().write_message(UiTextInputChanged {
            entity: Entity::PLACEHOLDER,
            tag: "establish_callsign".into(),
            value: "Draft".into(),
            submitted: false,
        });
        app.update();
        act(&mut app, LobbyAction::CycleServer);
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(
            (
                profile.role_name.as_str(),
                profile.level,
                profile.gold,
                profile.head_item_id
            ),
            ("Alice", 11, 8_123, 20501)
        );
        assert!(profile.sex_male);
        assert!(!profile.has_saved_role("LoginAccount", 77));
        assert_eq!(app.world().resource::<AuthMgr>().server_id, 17);
        assert_eq!(app.world().resource::<AuthMgr>().session_key, "Session");
        assert!(!app.world().resource::<MainLobbyUiState>().force_create);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Overview
        );
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("LoginAccount", 42));
        assert_eq!(
            (
                saved.role_name.as_str(),
                saved.level,
                saved.gold,
                saved.head_item_id
            ),
            ("Bella", 7, 6_000, 23501)
        );
        assert!(!saved.has_saved_role("LoginAccount", 77));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn deploying_to_missing_server_role_preserves_creation_draft_and_creates_for_that_endpoint() {
        let path = std::env::temp_dir().join(format!(
            "devx-server-role-deploy-{}.json",
            std::process::id()
        ));
        let mut app = server_role_action_app(path.clone());
        // A selection changed outside CycleServer still cannot deploy the former endpoint's role.
        app.world_mut()
            .resource_mut::<PlayerSessionPrefs>()
            .selected_server_idx = 2;
        act(&mut app, LobbyAction::DeployMatch);
        assert!(app.world().resource::<MainLobbyUiState>().force_create);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Establish
        );
        assert_eq!(app.world().resource::<AuthMgr>().server_id, 77);
        assert!(
            app.world()
                .resource::<PlayerProfileSave>()
                .active_role_key
                .is_none()
        );
        assert_eq!(
            app.world().resource::<NetClientState>().phase,
            crate::net::transport::ClientLinkPhase::Disconnected
        );
        assert!(matches!(
            app.world().resource::<NextState<AppState>>(),
            NextState::Unchanged
        ));
        act(&mut app, LobbyAction::SetGenderMale(false));
        act(&mut app, LobbyAction::SelectEstablishHair(1, 23599));
        app.world_mut().write_message(UiTextInputChanged {
            entity: Entity::PLACEHOLDER,
            tag: "establish_callsign".into(),
            value: "NewHero".into(),
            submitted: false,
        });
        app.update();
        act(&mut app, LobbyAction::DeployMatch);
        assert_eq!(
            app.world().resource::<PlayerProfileSave>().role_name,
            "NewHero"
        );
        assert_eq!(
            app.world().resource::<PlayerProfileSave>().head_item_id,
            23599
        );
        assert_eq!(
            app.world().resource::<NetClientState>().phase,
            crate::net::transport::ClientLinkPhase::Disconnected
        );
        act(&mut app, LobbyAction::ConfirmCreateRole);
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.account_name, "LoginAccount");
        assert_eq!(profile.role_name, "NewHero");
        assert_eq!(profile.active_role_key.as_ref().unwrap().server_id, 77);
        assert!(profile.has_saved_role("LoginAccount", 17));
        assert!(profile.has_saved_role("LoginAccount", 42));
        assert!(profile.has_saved_role("LoginAccount", 77));
        assert!(!app.world().resource::<MainLobbyUiState>().force_create);
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("LoginAccount", 77));
        assert_eq!(saved.role_name, "NewHero");
        assert!(!saved.sex_male);
        assert_eq!(saved.head_item_id, 23599);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancelling_remodel_restores_owned_role_after_gender_hair_and_color_previews() {
        for (index, exit) in [
            LobbyAction::CloseEstablishPanel,
            LobbyAction::SwitchTab(LobbyTab::Settings),
            LobbyAction::BackToLogin,
        ]
        .into_iter()
        .enumerate()
        {
            let path = std::env::temp_dir().join(format!(
                "devx-remodel-cancel-{}-{index}.json",
                std::process::id()
            ));
            let (mut app, committed) = owned_remodel_app(path.clone());
            let unchanged_save = std::fs::read(&path).unwrap();
            let preview = app.world().resource::<PlayerProfileSave>();
            assert!(!preview.sex_male);
            assert_eq!(preview.head_item_id, 23501);
            assert_eq!(preview.skin_color_id, 10);
            assert_eq!(preview.hair_color_id, 101);
            assert_eq!(preview.gold, committed.gold);
            assert_eq!(preview.local_roles, committed.local_roles);

            // A delayed event from the hidden creation input cannot rename a remodelled role.
            app.world_mut().write_message(UiTextInputChanged {
                entity: Entity::PLACEHOLDER,
                tag: "establish_callsign".into(),
                value: "Unpaid".into(),
                submitted: false,
            });
            app.update();
            act(&mut app, exit);
            assert_eq!(app.world().resource::<PlayerProfileSave>(), &committed);
            assert!(
                app.world()
                    .resource::<MainLobbyUiState>()
                    .establish_preview
                    .is_none()
            );
            assert!(app.world().resource::<MainLobbyStageState>().hero_dirty);
            assert_eq!(std::fs::read(&path).unwrap(), unchanged_save);
            let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
            assert!(saved.activate_role("OwnedAccount", 42));
            assert_eq!(saved, committed);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn saving_during_remodel_keeps_unaccepted_preview_out_of_the_owned_save() {
        let path = std::env::temp_dir().join(format!(
            "devx-remodel-unaccepted-save-{}.json",
            std::process::id()
        ));
        let (mut app, committed) = owned_remodel_app(path.clone());
        act(&mut app, LobbyAction::SaveProfileNow);
        assert!(!app.world().resource::<PlayerProfileSave>().sex_male);
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("OwnedAccount", 42));
        assert_eq!(saved, committed);
        app.world_mut()
            .run_system_once(cancel_establish_on_exit)
            .unwrap();
        assert_eq!(app.world().resource::<PlayerProfileSave>(), &committed);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn accepted_remodel_keeps_preview_and_charges_native_cost_once_for_duplicate_clicks() {
        let path =
            std::env::temp_dir().join(format!("devx-remodel-accepted-{}.json", std::process::id()));
        let (mut app, committed) = owned_remodel_app(path.clone());
        for _ in 0..2 {
            app.world_mut().write_message(BoundUiClick {
                panel_name: "EstablishPanel".into(),
                node_name: "btn_reset_role".into(),
                entity: Entity::PLACEHOLDER,
            });
        }
        app.update();
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.gold, committed.gold - 3_000);
        assert_eq!(profile.role_name, committed.role_name);
        assert!(!profile.sex_male);
        assert_eq!(profile.head_item_id, 23501);
        assert_eq!(profile.skin_color_id, 10);
        assert_eq!(profile.hair_color_id, 101);
        let accepted = profile.clone();
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Overview
        );
        assert!(
            app.world()
                .resource::<MainLobbyUiState>()
                .establish_preview
                .is_none()
        );
        act(&mut app, LobbyAction::CloseEstablishPanel);
        act(&mut app, LobbyAction::SwitchTab(LobbyTab::Establish));
        act(&mut app, LobbyAction::SetGenderMale(true));
        act(&mut app, LobbyAction::CloseEstablishPanel);
        assert_eq!(app.world().resource::<PlayerProfileSave>(), &accepted);
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("OwnedAccount", 42));
        assert_eq!(saved.gold, 3_000);
        assert_eq!(saved.role_name, "Hero");
        assert!(!saved.sex_male);
        assert_eq!(saved.head_item_id, 23501);
        assert_eq!(saved.skin_color_id, 10);
        assert_eq!(saved.hair_color_id, 101);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn create_button_commits_current_nickname_to_the_authenticated_accounts_role() {
        let path =
            std::env::temp_dir().join(format!("devx-native-create-{}.json", std::process::id()));
        let mut app = character_action_app(path.clone());
        app.world_mut()
            .resource_mut::<MainLobbyUiState>()
            .force_create = true;
        app.world_mut()
            .resource_mut::<MainLobbyUiState>()
            .active_tab = LobbyTab::Establish;
        app.world_mut()
            .resource_mut::<AuthMgr>()
            .set_auth("LoginIdentity", "Session");
        app.world_mut().resource_mut::<AuthMgr>().server_id = 42;
        app.world_mut()
            .resource_mut::<PlayerProfileSave>()
            .activate_role("LoginIdentity", 42);
        act(&mut app, LobbyAction::SetGenderMale(false));
        app.world_mut().write_message(UiTextInputChanged {
            entity: Entity::PLACEHOLDER,
            tag: "establish_callsign".into(),
            value: "Hero".into(),
            submitted: false,
        });
        app.world_mut().write_message(BoundUiClick {
            panel_name: "EstablishPanel".into(),
            node_name: "btn_creat".into(),
            entity: Entity::PLACEHOLDER,
        });
        app.update();
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.account_name, "LoginIdentity");
        assert_eq!(profile.role_name, "Hero");
        assert!(!profile.sex_male);
        assert!(profile.has_saved_role("LoginIdentity", 42));
        assert!(!profile.has_saved_role("Hero", 42));
        assert!(!app.world().resource::<MainLobbyUiState>().force_create);
        let mut saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert!(saved.activate_role("LoginIdentity", 42));
        assert_eq!(saved.role_name, "Hero");
        assert!(!saved.sex_male);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn remodel_checks_native_cost_and_keeps_nickname_out_of_appearance_validation() {
        let path =
            std::env::temp_dir().join(format!("devx-native-remodel-{}.json", std::process::id()));
        let mut app = character_action_app(path.clone());
        app.world_mut().resource_mut::<PlayerProfileSave>().gold = 2_999;
        app.world_mut()
            .resource_mut::<PlayerProfileSave>()
            .role_name
            .clear();
        app.world_mut()
            .resource_mut::<MainLobbyUiState>()
            .active_tab = LobbyTab::Establish;
        app.world_mut().write_message(BoundUiClick {
            panel_name: "EstablishPanel".into(),
            node_name: "btn_reset_role".into(),
            entity: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(app.world().resource::<PlayerProfileSave>().gold, 2_999);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Establish
        );
        assert!(!path.exists());
        app.world_mut().resource_mut::<PlayerProfileSave>().gold = 3_000;
        app.world_mut().write_message(BoundUiClick {
            panel_name: "EstablishPanel".into(),
            node_name: "btn_reset_role".into(),
            entity: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(app.world().resource::<PlayerProfileSave>().gold, 0);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Overview
        );
        assert!(
            app.world()
                .resource::<PlayerProfileSave>()
                .role_name
                .is_empty()
        );
        assert!(path.exists());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn establish_visuals_follow_native_slots_after_wrapper_names_change() {
        for male in [true, false] {
            let mut doc = load_ui_panel_doc("ui_panels/EstablishPanel.json").unwrap();
            doc.textures.clear();
            fn clear_graphics(node: &mut UiPanelNodeDto) {
                node.graphic = None;
                for child in &mut node.children {
                    clear_graphics(child);
                }
            }
            clear_graphics(&mut doc.root);
            // PPtr-bound slots survive wrapper changes; literal old paths do not.
            for child in &mut doc.root.children {
                if child.name == "m_zuo" {
                    child.name = "reexported_controls".into();
                } else if child.name == "m_name" {
                    child.name = "reexported_name".into();
                }
            }

            let mut app = App::new();
            app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
                .add_systems(
                    Startup,
                    move |mut commands: Commands, assets: Res<AssetServer>| {
                        commands.spawn(Node::default()).with_children(|root| {
                            let bound = spawn_retained_panel_into(
                                root,
                                &doc,
                                &assets,
                                None,
                                &FontSource::sans_serif(),
                                &UiRetainedOptions {
                                    animate: false,
                                    interactive_whitelist: Some(HashSet::new()),
                                    ..default()
                                },
                            );
                            prepare_establish_panel_widgets(&bound, male, &mut root.commands());
                            root.commands().insert_resource(EstablishFixture(bound));
                        });
                    },
                );
            app.update();

            let bound = &app.world().resource::<EstablishFixture>().0;
            for (slot, button, selected) in [(9, "btn_male", male), (6, "btn_female", !male)] {
                assert_eq!(
                    bound.game_object_slot(slot),
                    bound.by_canvas_path(&format!("reexported_controls/sex/{button}"))
                );
                for (child, active) in [("On", selected), ("Off", !selected)] {
                    let entity = establish_slot_child(bound, slot, child).unwrap();
                    assert_eq!(
                        app.world().get::<Visibility>(entity).unwrap(),
                        &if active {
                            Visibility::Inherited
                        } else {
                            Visibility::Hidden
                        }
                    );
                    assert_eq!(
                        app.world().get::<Node>(entity).unwrap().display,
                        if active { Display::Flex } else { Display::None }
                    );
                }
            }
            let placeholder = establish_slot_child(bound, 1, "Placeholder").unwrap();
            assert_eq!(
                app.world().get::<Visibility>(placeholder).unwrap(),
                &Visibility::Inherited
            );
            assert_eq!(
                app.world().get::<Node>(placeholder).unwrap().display,
                Display::Flex
            );
            let text = establish_slot_child(bound, 1, "Text").unwrap();
            assert_eq!(
                app.world().get::<Node>(text).unwrap().display,
                Display::Flex
            );
        }
    }

    #[test]
    fn clearing_establish_nickname_clears_the_name_checked_by_creation() {
        let mut app = App::new();
        app.init_resource::<PlayerSessionPrefs>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<PlayerProfileStorage>()
            .insert_resource(MainLobbyUiState {
                active_tab: LobbyTab::Establish,
                force_create: true,
                ..default()
            })
            .add_message::<UiTextInputChanged>()
            .add_message::<UiSliderChanged>()
            .add_message::<UiToggleChanged>()
            .add_systems(Update, handle_lobby_widget_events);
        let account = app
            .world()
            .resource::<PlayerProfileSave>()
            .account_name
            .clone();
        let login_account = app
            .world()
            .resource::<PlayerSessionPrefs>()
            .account_name
            .clone();
        for value in ["Survivor", "", "   "] {
            app.world_mut().write_message(UiTextInputChanged {
                entity: Entity::PLACEHOLDER,
                tag: "establish_callsign".into(),
                value: value.into(),
                submitted: false,
            });
            app.update();
            let profile = app.world().resource::<PlayerProfileSave>();
            assert_eq!(profile.role_name, value);
            assert_eq!(profile.account_name, account);
            assert_eq!(
                app.world().resource::<PlayerSessionPrefs>().account_name,
                login_account
            );
        }
    }

    #[test]
    fn native_choices_keep_template_art_offsets_and_separate_runtime_identities() {
        let mut doc = load_ui_panel_doc("ui_panels/EstablishPanel.json").unwrap();
        let template = find_panel_node_dto(&doc.root, "m_cell").unwrap().clone();
        let hair = find_panel_node_dto(&doc.root, "m_cell_1").unwrap().clone();
        let original_image = find_panel_node_dto(&template, "Image").unwrap().clone();
        let stride = find_panel_node_dto(&doc.root, "scp_role")
            .unwrap()
            .widget_props
            .as_ref()
            .and_then(|props| props.scroll_cell_size)
            .unwrap();
        assert_eq!(stride, [110.0, 160.0]);
        let choices = instantiate_establish_strip(
            &mut doc,
            "scp_role",
            "m_cell",
            "m_role_face_icon",
            vec![
                (
                    "face_a".into(),
                    "ui/face_a.png".into(),
                    true,
                    LobbyAction::SelectEstablishRole(1),
                ),
                (
                    "face_b".into(),
                    "ui/face_b.png".into(),
                    false,
                    LobbyAction::SelectEstablishRole(2),
                ),
            ],
        );
        assert_eq!(choices.len(), 2);
        let first = find_panel_node_dto(&doc.root, "face_a").unwrap();
        let second = find_panel_node_dto(&doc.root, "face_b").unwrap();
        assert!(first.go_ref.is_none() && second.go_ref.is_none());
        assert_eq!(first.canvas_rect, template.canvas_rect);
        assert!((second.canvas_rect[0] - first.canvas_rect[0] - stride[0]).abs() < 0.001);
        let image = find_panel_node_dto(second, "Image").unwrap();
        assert_eq!(&image.canvas_rect[2..], &original_image.canvas_rect[2..]);
        assert!(
            (image.canvas_rect[0]
                - second.canvas_rect[0]
                - (original_image.canvas_rect[0] - template.canvas_rect[0]))
                .abs()
                < 0.001
        );
        assert!(!find_panel_node_dto(second, "m_select").unwrap().active_self);
        assert_eq!(
            find_panel_node_dto(&doc.root, "m_cell_1")
                .unwrap()
                .canvas_rect,
            hair.canvas_rect
        );
    }

    #[test]
    fn color_choices_keep_native_padding_and_hide_unused_slots() {
        let mut doc = load_ui_panel_doc("ui_panels/EstablishPanel.json").unwrap();
        let original = find_panel_node_dto(&doc.root, "m_skin_colors")
            .unwrap()
            .clone();
        let actions = instantiate_establish_colors(
            &mut doc,
            &GameConfigs::default(),
            "m_skin_colors",
            &[1, 2, 3],
            2,
            LobbyAction::SelectSkinColorId,
        );
        assert_eq!(actions.len(), 3);
        let row = find_panel_node_dto(&doc.root, "m_skin_colors").unwrap();
        for (idx, toggle) in row.children.iter().enumerate() {
            assert_eq!(toggle.active_self, idx < 3);
            if idx < 3 {
                let color =
                    find_panel_node_dto(toggle, &format!("m_skin_colors_choice_{}", idx + 1))
                        .unwrap();
                assert_eq!(
                    color.canvas_rect,
                    find_panel_node_dto(&original.children[idx], "m_color")
                        .unwrap()
                        .canvas_rect
                );
                assert_eq!(
                    find_panel_node_dto(toggle, "Checkmark")
                        .unwrap()
                        .active_self,
                    idx == 1
                );
            }
        }
    }

    #[test]
    fn nickname_input_uses_native_text_rect_and_character_limit() {
        let mut doc = load_ui_panel_doc("ui_panels/EstablishPanel.json").unwrap();
        doc.textures.clear();
        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .add_systems(
                Startup,
                move |mut commands: Commands, assets: Res<AssetServer>| {
                    commands.spawn(Node::default()).with_children(|root| {
                        let bound = spawn_retained_panel_into(
                            root,
                            &doc,
                            &assets,
                            None,
                            &FontSource::sans_serif(),
                            &UiRetainedOptions {
                                animate: false,
                                interactive_whitelist: Some(HashSet::new()),
                                ..default()
                            },
                        );
                        let constants: serde_json::Value = serde_json::from_slice(
                            &std::fs::read(
                                crate::config::resolve_assets_root().join("config/cfg.Consts.json"),
                            )
                            .unwrap(),
                        )
                        .unwrap();
                        let configs = GameConfigs {
                            native_consts: serde_json::from_value(constants["records"][0].clone())
                                .unwrap(),
                            ..default()
                        };
                        bind_establish_name_input(
                            &bound,
                            &doc,
                            "Player",
                            &LocalizationDb::default(),
                            &configs,
                            &mut root.commands(),
                        );
                        root.commands().insert_resource(EstablishFixture(bound));
                    });
                },
            );
        app.update();
        let bound = &app.world().resource::<EstablishFixture>().0;
        let native = bound.game_object_slot(1).unwrap();
        let input = app.world().get::<UiTextInput>(native).unwrap();
        assert_eq!(input.value, "Player");
        assert_eq!(input.max_len, 7);
        assert!(input.count_utf16_units);
        let text = establish_slot_child(bound, 1, "Text").unwrap();
        assert_eq!(input.text_entity, bound.node_text_child.get(&text).copied());
        assert_eq!(
            app.world().get::<UiTextInputPlaceholder>(native).unwrap().0,
            establish_slot_child(bound, 1, "Placeholder").unwrap()
        );
    }
}

#[cfg(test)]
mod footer_tests {
    use std::time::Duration;

    use crate::ui::panel_loader::{
        UiPanelGraphicDto, UiPanelNodeDto, UiPreviewInteractionState, drive_ui_panel_animations,
    };

    use super::*;

    #[derive(Resource)]
    struct FooterFixture {
        bound: BoundUiPanel,
        controller: Entity,
    }

    fn footer_app(pose: MainPanelFooterPose) -> App {
        let mut doc = load_ui_panel_doc("ui_panels/MainPanel.json").unwrap();
        for name in [
            MAIN_PANEL_FOOTER_OPEN_CLIPS[1],
            MAIN_PANEL_FOOTER_CLOSE_CLIPS[1],
        ] {
            assert!(
                doc.animations.iter().any(|clip| clip.name == name),
                "missing APK footer clip {name}"
            );
        }
        // Exercise the exported hierarchy, bindings and tracks without starting image I/O.
        doc.textures.clear();
        fn strip_text(node: &mut UiPanelNodeDto) {
            if matches!(node.graphic, Some(UiPanelGraphicDto::Text { .. })) {
                node.graphic = None;
            }
            for child in &mut node.children {
                strip_text(child);
            }
        }
        strip_text(&mut doc.root);

        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_resource::<Time>()
            .init_resource::<MainLobbyUiState>()
            .init_resource::<UiPreviewInteractionState>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<PlayerProfileStorage>()
            .init_resource::<MainLobbyStageState>()
            .init_resource::<NetClientState>()
            .init_resource::<crate::war_choice::WarChoiceState>()
            .init_resource::<NextState<AppState>>()
            .init_resource::<AuthMgr>()
            .init_resource::<PlatformMgr>()
            .add_message::<BoundUiClick>()
            .add_systems(
                Startup,
                move |mut commands: Commands, assets: Res<AssetServer>| {
                    commands
                        .spawn((
                            Node {
                                width: Val::Px(1920.0),
                                height: Val::Px(1080.0),
                                ..default()
                            },
                            UiPanelFrame {
                                ref_w: 1920.0,
                                ref_h: 1080.0,
                                fullscreen: false,
                            },
                        ))
                        .with_children(|root| {
                            let bound = spawn_retained_panel_into(
                                root,
                                &doc,
                                &assets,
                                None,
                                &FontSource::sans_serif(),
                                &UiRetainedOptions {
                                    fit_scale: 1.0,
                                    interactive_whitelist: Some(HashSet::from([
                                        "btn_show".into(),
                                        "btn_hide".into(),
                                    ])),
                                    ..default()
                                },
                            );
                            let controller = bound.by_canvas_path("").unwrap();
                            let footer = MainPanelFooter::from_panel(&bound, pose).unwrap();
                            root.commands().entity(controller).insert(footer);
                            root.commands()
                                .insert_resource(FooterFixture { bound, controller });
                        });
                },
            )
            .add_systems(
                Update,
                (
                    handle_lobby_bound_clicks,
                    update_main_panel_footer,
                    handle_main_panel_footer_clicks,
                    drive_ui_panel_animations,
                )
                    .chain(),
            );
        step(&mut app, 0);
        app
    }

    fn step(app: &mut App, millis: u64) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_millis(millis));
        app.update();
    }

    fn assert_active(app: &App, entity: Entity, active: bool) {
        assert_eq!(
            app.world().get::<Visibility>(entity).unwrap(),
            &if active {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            }
        );
        assert_eq!(
            app.world().get::<Node>(entity).unwrap().display,
            if active { Display::Flex } else { Display::None }
        );
    }

    fn assert_clips(app: &App, names: &[&str]) {
        let animator_entity = app
            .world()
            .resource::<FooterFixture>()
            .bound
            .animator_entity
            .unwrap();
        let animator = app.world().get::<UiPanelAnimator>(animator_entity).unwrap();
        let actual = animator
            .active_clips
            .iter()
            .map(|&index| animator.clips[index].name.as_str())
            .collect::<Vec<_>>();
        let expected = names
            .iter()
            .copied()
            .filter(|name| animator.clips.iter().any(|clip| clip.name == *name))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn main_panel_footer_uses_native_slots_and_animated_arrow_cycle() {
        let mut app = footer_app(MainPanelFooterPose::PrefabCollapsed);
        let fixture = app.world().resource::<FooterFixture>();
        let controller = fixture.controller;
        let show = fixture.bound.game_object_slot(92).unwrap();
        let hide = fixture.bound.game_object_slot(94).unwrap();
        let holder = fixture.bound.game_object_slot(116).unwrap();
        assert_eq!(
            Some(show),
            fixture.bound.by_canvas_path("down/Image/btn_show")
        );
        assert_eq!(
            Some(hide),
            fixture
                .bound
                .by_canvas_path("down/m_btns_holder/Viewport/m_middle_btns/btn_hide")
        );
        assert_eq!(
            Some(holder),
            fixture.bound.by_canvas_path("down/m_btns_holder")
        );
        let show_artwork = fixture
            .bound
            .by_canvas_path("down/Image/btn_show/Image")
            .unwrap();
        let hide_artwork = fixture
            .bound
            .by_canvas_path("down/m_btns_holder/Viewport/m_middle_btns/btn_hide/Image")
            .unwrap();
        assert_active(&app, show, true);
        assert_active(&app, hide, false);
        assert_active(&app, holder, false);

        let animator_entity = app
            .world()
            .resource::<FooterFixture>()
            .bound
            .animator_entity
            .unwrap();
        let mut animator = app
            .world_mut()
            .get_mut::<UiPanelAnimator>(animator_entity)
            .unwrap();
        animator.active_clips.clear();
        animator
            .clips
            .retain(|clip| !["DowntoUp", "UptoDown"].contains(&clip.name.as_str()));
        app.world_mut().trigger(Activate {
            entity: show_artwork,
        });
        step(&mut app, 20);
        assert_clips(&app, &MAIN_PANEL_FOOTER_OPEN_CLIPS);
        assert_eq!(
            app.world()
                .get::<UiPanelAnimator>(animator_entity)
                .unwrap()
                .active_clips
                .len(),
            1,
            "a missing native row controller must leave the row at its prefab pose"
        );
        assert_active(&app, holder, true);
        assert_active(&app, hide, true);
        assert_active(&app, show, true);
        for _ in 0..3 {
            step(&mut app, 20);
        }
        assert_active(&app, show, true);
        step(&mut app, 20);
        assert_active(&app, show, false);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().footer_pose,
            MainPanelFooterPose::Expanded
        );
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().active_tab,
            LobbyTab::Overview
        );
        assert!(
            !app.world().resource::<MainLobbyUiState>().dirty,
            "footer animation must not rebuild the panel"
        );
        assert!(
            app.world()
                .get::<UiPanelAnimator>(animator_entity)
                .unwrap()
                .playing,
            "the native visibility yield precedes the 0.133 second chat clip endpoint"
        );
        step(&mut app, 40);
        assert!(
            !app.world()
                .get::<UiPanelAnimator>(animator_entity)
                .unwrap()
                .playing,
            "the chat clip must finish at its exported endpoint"
        );

        app.world_mut().trigger(Activate {
            entity: hide_artwork,
        });
        step(&mut app, 20);
        assert_clips(&app, &MAIN_PANEL_FOOTER_CLOSE_CLIPS);
        assert_active(&app, holder, true);
        for _ in 0..3 {
            step(&mut app, 20);
        }
        assert_active(&app, holder, true);
        step(&mut app, 20);
        assert_active(&app, holder, false);
        assert_active(&app, hide, false);
        assert_active(&app, show, true);
        assert_eq!(
            app.world().get::<MainPanelFooter>(controller).unwrap().pose,
            MainPanelFooterPose::Collapsed
        );
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().footer_pose,
            MainPanelFooterPose::Collapsed
        );
    }

    #[test]
    fn main_panel_footer_rejects_unbound_clicks_and_incomplete_native_clip_pairs() {
        let mut app = footer_app(MainPanelFooterPose::PrefabCollapsed);
        let fixture = app.world().resource::<FooterFixture>();
        let controller = fixture.controller;
        let holder = fixture.bound.game_object_slot(116).unwrap();
        let show = fixture.bound.game_object_slot(92).unwrap();
        let animator_entity = fixture.bound.animator_entity.unwrap();
        let unrelated = app.world_mut().spawn_empty().id();
        app.world_mut().write_message(BoundUiClick {
            panel_name: "MainPanel".into(),
            node_name: "btn_show".into(),
            entity: unrelated,
        });
        step(&mut app, 20);
        assert!(
            app.world()
                .get::<MainPanelFooter>(controller)
                .unwrap()
                .transitions
                .is_empty()
        );
        assert_active(&app, holder, false);

        let mut animator = app
            .world_mut()
            .get_mut::<UiPanelAnimator>(animator_entity)
            .unwrap();
        animator.active_clips.clear();
        animator.playing = false;
        animator
            .clips
            .retain(|clip| clip.name != "Mainpanel_chat_downtoup");
        app.world_mut().trigger(Activate { entity: show });
        step(&mut app, 20);
        assert!(
            app.world()
                .get::<MainPanelFooter>(controller)
                .unwrap()
                .transitions
                .is_empty()
        );
        assert_active(&app, holder, false);
        assert_active(&app, show, true);
        assert!(
            app.world()
                .get::<UiPanelAnimator>(animator_entity)
                .unwrap()
                .active_clips
                .is_empty()
        );
    }

    #[test]
    fn main_panel_footer_retains_native_waits_during_rapid_reverse_clicks() {
        let mut app = footer_app(MainPanelFooterPose::PrefabCollapsed);
        let fixture = app.world().resource::<FooterFixture>();
        let controller = fixture.controller;
        let show = fixture.bound.game_object_slot(92).unwrap();
        let hide = fixture.bound.game_object_slot(94).unwrap();
        let holder = fixture.bound.game_object_slot(116).unwrap();
        app.world_mut().trigger(Activate { entity: show });
        step(&mut app, 20);
        app.world_mut().trigger(Activate { entity: hide });
        step(&mut app, 20);
        assert_clips(&app, &MAIN_PANEL_FOOTER_CLOSE_CLIPS);
        assert_eq!(
            app.world()
                .get::<MainPanelFooter>(controller)
                .unwrap()
                .transitions
                .len(),
            2
        );
        for _ in 0..3 {
            step(&mut app, 20);
        }
        assert_active(&app, show, false);
        assert_active(&app, holder, true);
        assert_eq!(
            app.world()
                .get::<MainPanelFooter>(controller)
                .unwrap()
                .transitions
                .len(),
            1
        );
        step(&mut app, 20);
        assert_active(&app, show, true);
        assert_active(&app, hide, false);
        assert_active(&app, holder, false);
        assert!(
            app.world()
                .get::<MainPanelFooter>(controller)
                .unwrap()
                .transitions
                .is_empty()
        );
    }

    #[test]
    fn main_panel_footer_restores_expanded_pose_on_rebuild() {
        let app = footer_app(MainPanelFooterPose::Expanded);
        let fixture = app.world().resource::<FooterFixture>();
        assert_active(&app, fixture.bound.game_object_slot(92).unwrap(), false);
        assert_active(&app, fixture.bound.game_object_slot(94).unwrap(), true);
        assert_active(&app, fixture.bound.game_object_slot(116).unwrap(), true);
        assert_clips(&app, &MAIN_PANEL_FOOTER_OPEN_CLIPS);
        let animator = app
            .world()
            .get::<UiPanelAnimator>(fixture.bound.animator_entity.unwrap())
            .unwrap();
        assert!(
            !animator.playing,
            "restoring a panel must sample the final pose without replaying it"
        );
    }

    #[test]
    fn main_panel_collapsed_reflow_keeps_btn_skinupgrade_clear_of_btn_hide() {
        let mut doc = load_ui_panel_doc("ui_panels/MainPanel.json").unwrap();
        let opts = UiRetainedOptions {
            fullscreen: true,
            fit_scale: 1.0,
            localize_text: false,
            preview_mode: false,
            hidden_nodes: HashSet::from([
                "m_posture_tip".to_owned(),
                "btn_Gm".to_owned(),
                "btn_Back_to_game".to_owned(),
            ]),
            ..default()
        };
        crate::ui::panel_loader::reflow_panel_layout_groups(&mut doc, None, &opts);
        let skin = find_panel_node_dto(&doc.root, "btn_skinupgrade").unwrap();
        let hide = find_panel_node_dto(&doc.root, "btn_hide").unwrap();
        assert!(
            skin.canvas_rect[0] + skin.canvas_rect[2] <= hide.canvas_rect[0] - 1.0,
            "btn_skinupgrade {:?} must remain left of btn_hide {:?}",
            skin.canvas_rect,
            hide.canvas_rect
        );
    }

    #[test]
    fn lobby_service_actions_mutate_and_persist_lobby_meta_via_role_snapshot() {
        use super::establish_tests::{act, character_action_app};

        let tmp = std::env::temp_dir().join("bevy_zero_game_lobby_meta_actions_test.json");
        let _ = std::fs::remove_file(&tmp);

        let mut app = character_action_app(tmp.clone());
        let configs = crate::config::load_small_configs_for_tests();
        let shop_id = configs
            .shop_cfgs
            .first()
            .map(|s| s.shop_id)
            .unwrap_or(5);
        *app.world_mut().resource_mut::<GameConfigs>() = configs;

        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.activate_role("LobbyTestAcc", 10);
            profile.role_name = "LobbyHero".into();
            profile.gold = 20_000;
            profile.coupons = 500;
            profile.diamond = 500;
            profile.complete_role_creation("LobbyTestAcc", 10);
        }

        act(&mut app, LobbyAction::ShopBuyItem(shop_id));
        act(&mut app, LobbyAction::UpgradeTalentTier(0));
        act(&mut app, LobbyAction::UnlockNextTalent(0));
        act(&mut app, LobbyAction::SaveBlueprintSlot);
        act(&mut app, LobbyAction::ClaimMailReward);
        act(&mut app, LobbyAction::ClaimAchievementReward);
        act(&mut app, LobbyAction::AddSampleFriend);
        act(&mut app, LobbyAction::ApplyOrCreateLegion(true));
        act(&mut app, LobbyAction::SendChatQuickMessage);
        act(&mut app, LobbyAction::ClaimDailySignIn);
        act(&mut app, LobbyAction::CycleLobbyTitleOrBg);

        let before = app.world().resource::<PlayerProfileSave>().clone();
        assert!(!before.lobby_store_items.is_empty(), "ShopBuyItem should grant item");
        assert_eq!(before.lobby_meta.talent_physique_lv, 2);
        assert!(!before.lobby_meta.unlocked_talent_ids.is_empty());
        assert!(before.lobby_meta.saved_blueprints.len() >= 2);
        assert!(before.lobby_meta.claimed_mail_ids.contains(&1));
        assert!(!before.lobby_meta.claimed_achievement_ids.is_empty());
        assert!(before
            .lobby_meta
            .friends
            .iter()
            .any(|f| f.name.starts_with("Survivor_")));
        assert_eq!(before.lobby_meta.legion_name, "Nova Survivors");
        assert!(before
            .lobby_meta
            .chat_history
            .iter()
            .any(|m| m.sender == "LobbyHero" && m.text.contains("Squad check")));
        assert!(before.lobby_meta.signed_in_days.contains(&2));
        assert_ne!(
            before.lobby_meta.active_title,
            crate::config::LobbyMetaSave::default().active_title
        );

        let mut restored = PlayerProfileSave::load_from_disk_or_default(&tmp);
        assert!(restored.activate_role("LobbyTestAcc", 10));
        assert_eq!(restored.lobby_meta, before.lobby_meta);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn clicking_main_panel_head_icon_opens_role_info_panel() {
        let mut doc = load_ui_panel_doc("ui_panels/MainPanel.json").unwrap();
        lobby_panels::mark_nodes_interactive_recursive(
            &mut doc.root,
            &["m_head_icon", "m_touxiangk", "txt_player_name", "txt_id"],
        );
        let head_icon = find_panel_node_dto(&doc.root, "m_head_icon").unwrap();
        assert!(head_icon.is_interactive, "m_head_icon must be interactive");

        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let root_e = app.world_mut().spawn_empty().id();
        let e = app.world_mut().spawn_empty().id();
        let mut bound = BoundUiPanel {
            panel_name: "MainPanel".to_owned(),
            ..default()
        };
        bound.by_path.insert(String::new(), root_e);
        bound
            .by_path
            .insert("m_ding/zuo/head/head/m_head_icon".to_owned(), e);
        bound
            .nodes
            .entry("m_head_icon".to_owned())
            .or_default()
            .push(e);
        lobby_panels::bind_main_panel(&bound, app.world_mut().commands());
        app.update();

        let b = app
            .world()
            .get::<NativeLobbyBindings>(root_e)
            .expect("MainPanel bindings must attach to root");
        let act = b.action(&BoundUiClick {
            panel_name: "MainPanel".to_owned(),
            node_name: "m_head_icon".to_owned(),
            entity: e,
        });
        assert!(matches!(
            act,
            Some(LobbyAction::OpenNativePanel(NativeLobbyPanel::RoleInfo))
        ));
    }
}
