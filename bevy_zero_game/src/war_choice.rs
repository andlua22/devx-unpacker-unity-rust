//! Native WarChoicePanel selection state, real GS BattleServer directory browser, and GS->BS
//! handoff startup coordination.

use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::FontSource;
use std::collections::{HashMap, HashSet};

use crate::config::{
    GameConfigs, LocalizationDb, PlayerProfileSave, PlayerProfileStorage, ZhanJuCfgEntry,
};
use crate::net::gs::{BattleModeRules, Client2Gs, short_mode_label};
use crate::net::protocol::BsServerInfoDto;
use crate::net::transport::NetClientState;
use crate::states::AppState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_fit_scale, load_ui_panel_doc, spawn_retained_panel_stage,
};
use crate::ui::widgets::{
    UiTextInput, UiTextInputChanged, UiTextInputPlaceholder, attach_text_input_observers,
    handle_text_input_typing,
};

#[derive(Resource, Debug)]
pub struct WarChoiceState {
    pub requested_mode: u8,
    pub game_mode: u8,
    pub region_id: i32,
    pub war_type: i32,
    pub page: usize,
    pub search: String,
    pub competition: bool,
    pub selected_battle: Option<BattleSelection>,
    pub history: Vec<BattleSelection>,
    pub status: String,
    pub last_directory_rev: u32,
    pub pending_join_bs_id: Option<u32>,
    pub confirm_bs_id: Option<u32>,
    pub popup_open: bool,
    pub subscribe_panel_open: bool,
    pub help_panel_open: bool,
    pub unlock_panel_open: bool,
    pub community_filter_idx: usize,
    pub download_drawer_open: bool,
    pub password_input: String,
    pub liked_bs: HashSet<u32>,
    pub disliked_bs: HashSet<u32>,
    pub shared_counts: HashMap<u32, u32>,
    pub reported_bs: HashSet<u32>,
}

impl Default for WarChoiceState {
    fn default() -> Self {
        Self {
            requested_mode: 0,
            game_mode: 0,
            region_id: 0,
            war_type: 1,
            page: 1,
            search: String::new(),
            competition: false,
            selected_battle: None,
            history: Vec::new(),
            status: String::new(),
            last_directory_rev: 0,
            pending_join_bs_id: None,
            confirm_bs_id: None,
            popup_open: false,
            subscribe_panel_open: false,
            help_panel_open: false,
            unlock_panel_open: false,
            community_filter_idx: 0,
            download_drawer_open: false,
            password_input: String::new(),
            liked_bs: HashSet::new(),
            disliked_bs: HashSet::new(),
            shared_counts: HashMap::new(),
            reported_bs: HashSet::new(),
        }
    }
}

/// Active BattleServer match selection passed to BattleLoader / terrain loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BattleSelection {
    pub server_id: u32,
    pub region_id: i32,
    pub game_mode: u8,
    pub map_id: i32,
}

impl WarChoiceState {
    /// Returns all APK `cfg.ZhanJuCfg.json` modes matching the active Official / Competition /
    /// Community tab (including PVE, Fierce, Frenzy, Guard, Base, Firepower, Nostalgia).
    pub fn visible_modes<'a>(&self, configs: &'a GameConfigs) -> Vec<&'a ZhanJuCfgEntry> {
        let mut modes: Vec<_> = configs
            .zhanju_cfgs
            .iter()
            .filter(|mode| {
                if self.competition {
                    mode.show_in_competition_selection_panel || matches!(mode.id, 11 | 12)
                } else if matches!(self.game_mode, 8 | 16) {
                    matches!(mode.id, 8 | 16)
                } else {
                    !matches!(mode.id, 8 | 16)
                }
            })
            .collect();
        modes.sort_by_key(|mode| (mode.sort_id, mode.id));
        modes
    }

    fn reset_page(&mut self) {
        self.page = 1;
        self.search.clear();
    }
}

#[derive(Component)]
struct WarChoiceRoot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WarAction {
    Close,
    ToggleModes,
    ToggleRegions,
    SetMode(u8),
    SetRegion(i32),
    Tab(i32),
    Competition,
    Official,
    Community,
    NextPage,
    PreviousPage,
    Search,
    JoinBs(u32),
    ConfirmJoin(u32),
    CloseConfirm,
    ClosePopup,
    ToggleDownloadDrawer,
    ToggleCountDownPopup,
    CloseSubscribe,
    ToggleSubscribePlan(u8),
    CloseHelp,
    CloseUnlock,
    ConfirmUnlockJoin(u32),
    SelectCommunityFilter(usize),
    LikeBs(u32),
    DislikeBs(u32),
    ShareBs(u32),
    ReportBs(u32),
    PreviewBs(u32),
    Help,
}

#[derive(Component)]
struct WarChoiceBindings {
    bound: BoundUiPanel,
    confirm_bound: Option<BoundUiPanel>,
    popup_bound: Option<BoundUiPanel>,
    subscribe_bound: Option<BoundUiPanel>,
    help_bound: Option<BoundUiPanel>,
    unlock_bound: Option<BoundUiPanel>,
    actions: HashMap<Entity, WarAction>,
}

const ITEMS: &str = "GameObject/m_recording/GANme/Image/scp_items/content";
const FRIENDS: &str = "GameObject/m_recording/GANme/Image/scp_friends/content";
const MODES: &str = "GameObject/m_recording/GANme/Image/m_moshi/m_choose/scp_model/content";
const REGIONS: &str = "GameObject/m_recording/GANme/Image/m_area/buyoing/m_scpArea/scp_area/content";

fn node_at<'a>(root: &'a UiPanelNodeDto, path: &str) -> Option<&'a UiPanelNodeDto> {
    let mut node = root;
    for name in path.split('/').filter(|part| !part.is_empty()) {
        node = node.children.iter().find(|child| child.name == name)?;
    }
    Some(node)
}

fn node_at_mut<'a>(root: &'a mut UiPanelNodeDto, path: &str) -> Option<&'a mut UiPanelNodeDto> {
    let mut node = root;
    for name in path.split('/').filter(|part| !part.is_empty()) {
        node = node.children.iter_mut().find(|child| child.name == name)?;
    }
    Some(node)
}

fn edit_named(node: &mut UiPanelNodeDto, name: &str, text: Option<&str>, active: Option<bool>) {
    if node.name == name {
        if let Some(value) = text
            && let Some(UiPanelGraphicDto::Text { text, .. }) = node.graphic.as_mut()
        {
            *text = value.to_owned();
        }
        if let Some(value) = active {
            node.active_self = value;
        }
    }
    for child in &mut node.children {
        edit_named(child, name, text, active);
    }
}

fn translate_clone(node: &mut UiPanelNodeDto, dy: f32) {
    node.go_ref = None;
    node.canvas_rect[1] += dy;
    if let Some(rect) = node.canvas_render_rect.as_mut() {
        rect[1] += dy;
    }
    for child in &mut node.children {
        translate_clone(child, dy);
    }
}

fn replace_rows(doc: &mut UiPanelDoc, path: &str, rows: Vec<UiPanelNodeDto>, stride: f32) {
    let Some(content) = node_at_mut(&mut doc.root, path) else {
        return;
    };
    let height = content.canvas_rect[3].max(rows.len() as f32 * stride);
    content.canvas_rect[3] = height;
    if let Some(rect) = content.canvas_render_rect.as_mut() {
        rect[3] = height;
    }
    content.local_rect[3] = height;
    content.children = rows;
}

fn bind_path(bindings: &mut WarChoiceBindings, path: &str, action: WarAction) {
    let prefix = format!("{path}/");
    for (candidate, &entity) in &bindings.bound.by_path {
        if candidate == path || candidate.starts_with(&prefix) {
            bindings.actions.insert(entity, action);
        }
    }
}

fn bind_slot(bindings: &mut WarChoiceBindings, slot: usize, action: WarAction) {
    let Some(entity) = bindings.bound.game_object_slot(slot) else {
        return;
    };
    let Some(path) = bindings
        .bound
        .by_path
        .iter()
        .find_map(|(path, &target)| (target == entity).then_some(path.clone()))
    else {
        return;
    };
    bind_path(bindings, &path, action);
}

fn translate_subtree_y(node: &mut UiPanelNodeDto, dy: f32) {
    node.canvas_rect[1] += dy;
    if let Some(rect) = node.canvas_render_rect.as_mut() {
        rect[1] += dy;
    }
    for child in &mut node.children {
        translate_subtree_y(child, dy);
    }
}

fn bind_bound_name(
    actions: &mut HashMap<Entity, WarAction>,
    target_bound: &BoundUiPanel,
    name: &str,
    action: WarAction,
) {
    let suffix = format!("/{name}");
    let matched_paths: Vec<String> = target_bound
        .by_path
        .keys()
        .filter(|p| p.as_str() == name || p.ends_with(&suffix))
        .cloned()
        .collect();
    for path in matched_paths {
        let prefix = format!("{path}/");
        for (candidate, &entity) in &target_bound.by_path {
            if candidate == &path || candidate.starts_with(&prefix) {
                actions.insert(entity, action);
            }
        }
    }
}

fn mode_display_label(mode_id: u8, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    if mode_id == 0 {
        return "All Modes".to_owned();
    }
    if let Some(cfg) = configs.zhanju_cfgs.iter().find(|m| m.id == mode_id) {
        let translated = l10n.tr(&cfg.name);
        if !translated.is_empty() && (translated != cfg.name || cfg.name.is_ascii()) {
            return translated.to_owned();
        }
    }
    short_mode_label(mode_id).to_owned()
}

fn map_display_label(map_id: u8, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let id = i32::from(map_id);
    if crate::world_physics::is_installed_playable_map(id) {
        let spec = crate::world_physics::map_world_spec(id);
        let lang_code = l10n
            .active_language()
            .map(|e| e.gme_language_type.to_ascii_lowercase())
            .unwrap_or_default();
        return if lang_code.starts_with("uk") || lang_code.starts_with("ua") {
            spec.name_ua.to_owned()
        } else if lang_code.starts_with("ru") {
            spec.name_ru.to_owned()
        } else if lang_code.starts_with("zh") || lang_code.starts_with("cn") {
            spec.name_cn.to_owned()
        } else {
            spec.name_en.to_owned()
        };
    }
    if let Some(map) = configs.battle_maps.iter().find(|m| m.id == id) {
        let translated = l10n.tr(&map.name);
        if !translated.is_empty() && (translated != map.name || map.name.is_ascii()) {
            return translated.to_owned();
        }
        if !map.mditu_scene_name.is_empty() {
            return map.mditu_scene_name.clone();
        }
    }
    format!("Map#{map_id}")
}

pub struct WarChoicePlugin;

impl Plugin for WarChoicePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WarChoiceState>()
            .add_systems(OnEnter(AppState::WarChoice), enter_war_choice)
            .add_systems(OnExit(AppState::WarChoice), leave_war_choice)
            .add_systems(
                Update,
                (
                    handle_war_choice.after(handle_text_input_typing),
                    bridge_warchoice_status_to_alert_box,
                )
                    .run_if(in_state(AppState::WarChoice)),
            );
    }
}

/// A join asked for on this panel does not outlive it.
fn leave_war_choice(mut client_gs: ResMut<Client2Gs>) {
    client_gs.cancel_bs_handoff();
}

fn bridge_warchoice_status_to_alert_box(
    mut state: ResMut<WarChoiceState>,
    mut alert_mgr: ResMut<crate::ui::alert_box::AlertMgr>,
) {
    if !state.status.is_empty() {
        let msg = std::mem::take(&mut state.status);
        alert_mgr.show(msg);
    }
}

fn sync_directory_request(state: &WarChoiceState, client_gs: &mut Client2Gs) {
    client_gs.request_bs_directory(
        state.region_id.max(0) as u8,
        state.game_mode,
        state.war_type.max(0) as u8,
        state.competition,
        state.page.max(1) as u16,
        &state.search,
    );
}

#[allow(clippy::too_many_arguments)]
fn enter_war_choice(
    mut commands: Commands,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    mut state: ResMut<WarChoiceState>,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    mut client_gs: ResMut<Client2Gs>,
    windows: Query<&Window>,
) {
    state.competition = false;
    state.war_type = 1;
    state.reset_page();
    state.pending_join_bs_id = None;
    state.confirm_bs_id = None;
    state.popup_open = false;
    state.subscribe_panel_open = false;
    state.help_panel_open = false;
    state.unlock_panel_open = false;
    state.download_drawer_open = false;
    state.password_input.clear();
    state.status.clear();
    if state.requested_mode == 1 {
        state.game_mode = 18;
    } else if state.requested_mode == 9 {
        state.game_mode = 9;
    } else if matches!(state.game_mode, 8 | 16 | 18 | 7) {
        state.game_mode = 0;
    }
    state.region_id = 0;
    state.last_directory_rev = client_gs.bs_directory_rev;
    sync_directory_request(&state, &mut client_gs);
    spawn_war_choice(
        &mut commands,
        &asset_server,
        &configs,
        &profile,
        &l10n,
        &client_gs,
        &state,
        &windows,
    );
}

fn build_visible_rows(
    state: &WarChoiceState,
    client_gs: &Client2Gs,
    profile: &PlayerProfileSave,
) -> Vec<BsServerInfoDto> {
    if state.war_type == 2 {
        let mut hist_ids: Vec<BattleSelection> = state.history.clone();
        for &saved_id in &profile.lobby_meta.war_history_bs_ids {
            if !hist_ids.iter().any(|h| h.server_id == saved_id) {
                let match_bs = client_gs
                    .bs_directory_page
                    .iter()
                    .find(|b| b.bs_id == saved_id);
                let (gm, reg, mid) = match_bs
                    .map(|b| (b.mode, i32::from(b.region_id), i32::from(b.map_id)))
                    .unwrap_or((1, 1, 1));
                hist_ids.push(BattleSelection {
                    server_id: saved_id,
                    region_id: reg,
                    game_mode: gm,
                    map_id: mid,
                });
            }
        }
        return hist_ids
            .iter()
            .filter_map(|sel| {
                client_gs
                    .bs_directory_page
                    .iter()
                    .find(|b| b.bs_id == sel.server_id || b.mode == sel.game_mode)
                    .cloned()
                    .or_else(|| {
                        let rules = BattleModeRules::from_mode(i32::from(sel.game_mode), None);
                        Some(BsServerInfoDto {
                            bs_id: sel.server_id,
                            region_id: sel.region_id.max(1) as u8,
                            mode: sel.game_mode,
                            submode: rules.gather_multiplier,
                            war_type: 0,
                            map_id: sel.map_id.max(1) as u8,
                            online_num: 32,
                            online_max: u16::from(rules.max_players),
                            close_time_hours: rules.battle_hours,
                            ping_ms: 28,
                            has_password: false,
                            name: format!(
                                "History-{} {}",
                                sel.server_id,
                                short_mode_label(sel.game_mode)
                            ),
                            ip: client_gs
                                .gs_addr
                                .map(|a| a.ip().to_string())
                                .unwrap_or_else(|| "127.0.0.1".to_owned()),
                            port: crate::net::gs::DEFAULT_BS_PORT,
                        })
                    })
            })
            .collect();
    }
    client_gs.bs_directory_page.clone()
}

#[allow(clippy::too_many_arguments)]
fn spawn_war_choice(
    commands: &mut Commands,
    asset_server: &AssetServer,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
    l10n: &LocalizationDb,
    client_gs: &Client2Gs,
    state: &WarChoiceState,
    windows: &Query<&Window>,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/WarChoicePanel.json") else {
        error!("Native WarChoicePanel is missing");
        return;
    };
    let mode_name = mode_display_label(state.game_mode, configs, l10n);
    edit_named(&mut doc.root, "txt_choosedModel", Some(&mode_name), None);
    let region_label = if state.region_id == 0 {
        "All Regions"
    } else {
        configs
            .zhanju_regions
            .iter()
            .find(|region| region.id == state.region_id)
            .map_or("All Regions", |region| region.name_en.as_str())
    };
    edit_named(&mut doc.root, "txt_btnChooesArea", Some(region_label), None);

    for name in [
        "m_scpArea",
        "m_choose",
        "btn_buildLocked",
        "btn_gameLocked",
    ] {
        edit_named(&mut doc.root, name, None, Some(false));
    }
    edit_named(&mut doc.root, "scp_items", None, Some(state.war_type < 3));
    edit_named(&mut doc.root, "scp_friends", None, Some(state.war_type >= 3));
    edit_named(&mut doc.root, "btn_download", None, Some(true));
    edit_named(&mut doc.root, "m_downloadContent", None, Some(state.download_drawer_open));
    edit_named(&mut doc.root, "m_countDown", None, Some(true));
    edit_named(&mut doc.root, "txt_daxiao", Some("Ready 100%"), None);
    if let Some(tip) = node_at_mut(
        &mut doc.root,
        "GameObject/m_recording/GANme/Image/m_area/Image",
    ) {
        tip.active_self = false;
    }

    let is_community = !state.competition && state.war_type == 1 && matches!(state.game_mode, 8 | 16);
    let is_official = !state.competition && state.war_type == 1 && !is_community;
    for (name, active) in [
        ("btn_office", is_official),
        ("btn_community", is_community),
        ("btn_history", !state.competition && state.war_type == 2),
        ("btn_friend", !state.competition && state.war_type == 3),
        ("btn_team", !state.competition && state.war_type == 4),
        ("btn_competition", state.competition),
    ] {
        if let Some(node) = find_named_mut(&mut doc.root, name) {
            edit_named(node, "On", None, Some(active));
            edit_named(node, "Off", None, Some(!active));
        }
    }

    let mode_template = node_at(&doc.root, &format!("{MODES}/m_cell")).cloned();
    let modes = state.visible_modes(configs);
    let mode_rows = if let Some(template) = mode_template {
        let mut out = Vec::with_capacity(modes.len() + 6);
        let mut all_row = template.clone();
        translate_clone(&mut all_row, 0.0);
        all_row.name = "mode_0".to_owned();
        edit_named(&mut all_row, "txt_info", Some("All Modes"), None);
        edit_named(&mut all_row, "m_checkmark", None, Some(state.game_mode == 0));
        out.push(all_row);
        for (index, mode) in modes.iter().enumerate() {
            let mut row = template.clone();
            translate_clone(&mut row, (index + 1) as f32 * 60.0);
            row.name = format!("mode_{}", mode.id);
            let label = mode_display_label(mode.id, configs, l10n);
            edit_named(&mut row, "txt_info", Some(&label), None);
            edit_named(
                &mut row,
                "m_checkmark",
                None,
                Some(mode.id == state.game_mode),
            );
            out.push(row);
        }
        if is_community {
            let comm_opts: Vec<String> = configs
                .community_cfgs
                .iter()
                .filter(|c| !c.drop_down_strings.is_empty() || !c.ui_desc.is_empty())
                .take(4)
                .map(|c| {
                    let base = l10n.tr(&c.ui_desc);
                    if let Some(first_opt) = c.drop_down_strings.first() {
                        format!("{base}: {}", l10n.tr(first_opt))
                    } else {
                        base.to_owned()
                    }
                })
                .collect();
            let offset_base = modes.len() + 1;
            for (c_idx, label) in comm_opts.iter().enumerate() {
                let mut row = template.clone();
                translate_clone(&mut row, (offset_base + c_idx) as f32 * 60.0);
                row.name = format!("community_filter_{c_idx}");
                edit_named(&mut row, "txt_info", Some(label), None);
                edit_named(
                    &mut row,
                    "m_checkmark",
                    None,
                    Some(c_idx == state.community_filter_idx),
                );
                out.push(row);
            }
        }
        out
    } else {
        Vec::new()
    };
    replace_rows(&mut doc, MODES, mode_rows, 60.0);

    let region_template = node_at(&doc.root, &format!("{REGIONS}/m_cell")).cloned();
    let region_rows = if let Some(template) = region_template {
        let mut out = Vec::with_capacity(configs.zhanju_regions.len() + 1);
        let mut all_row = template.clone();
        translate_clone(&mut all_row, 0.0);
        all_row.name = "region_0".to_owned();
        all_row.is_interactive = true;
        all_row.widget_kind = Some("EmptyButton".to_owned());
        edit_named(&mut all_row, "txt_area", Some("All Regions"), None);
        edit_named(&mut all_row, "txt_choosedArea", Some("All Regions"), None);
        edit_named(&mut all_row, "m_choose", None, Some(state.region_id == 0));
        out.push(all_row);
        for (index, region) in configs.zhanju_regions.iter().enumerate() {
            let mut row = template.clone();
            translate_clone(&mut row, (index + 1) as f32 * 48.0);
            row.name = format!("region_{}", region.id);
            row.is_interactive = true;
            row.widget_kind = Some("EmptyButton".to_owned());
            edit_named(&mut row, "txt_area", Some(&region.name_en), None);
            edit_named(&mut row, "txt_choosedArea", Some(&region.name_en), None);
            edit_named(
                &mut row,
                "m_choose",
                None,
                Some(region.id == state.region_id),
            );
            out.push(row);
        }
        out
    } else {
        Vec::new()
    };
    replace_rows(&mut doc, REGIONS, region_rows, 48.0);

    let visible_rows = build_visible_rows(state, client_gs, profile);
    let active_list_path = if state.war_type >= 3 { FRIENDS } else { ITEMS };
    let mut rows = Vec::with_capacity(visible_rows.len());
    if let Some(template) = node_at(&doc.root, &format!("{active_list_path}/m_cell")).cloned() {
        for (idx, bs) in visible_rows.iter().enumerate() {
            let mut row = template.clone();
            translate_clone(&mut row, idx as f32 * 107.0);
            row.name = format!("bs_{}", bs.bs_id);
            row.is_interactive = true;
            row.widget_kind = Some("EmptyButton".to_owned());
            let bs_mode = mode_display_label(bs.mode, configs, l10n);
            let bs_map = map_display_label(bs.map_id, configs, l10n);
            let num_text = format!("{}/{}", bs.online_num, bs.online_max);
            let time_text = if bs.close_time_hours == 0 {
                "Perm".to_owned()
            } else {
                format!("{}h", bs.close_time_hours)
            };
            let ping_text = format!("{}ms", bs.ping_ms);
            edit_named(&mut row, "txt_name", Some(&bs.name), None);
            edit_named(&mut row, "txt_model", Some(&bs_mode), None);
            edit_named(&mut row, "txt_map", Some(&bs_map), None);
            for widen in ["txt_map", "txt_model"] {
                if let Some(wn) = find_named_mut(&mut row, widen) {
                    wn.canvas_rect[2] = wn.canvas_rect[2].max(230.0);
                    if let Some(ref mut rr) = wn.canvas_render_rect {
                        rr[2] = rr[2].max(230.0);
                    }
                    if let Some(ref mut sd) = wn.size_delta {
                        sd[0] = sd[0].max(230.0);
                    }
                }
            }
            edit_named(&mut row, "txt_num", Some(&num_text), None);
            edit_named(&mut row, "txt_time", Some(&time_text), None);
            edit_named(&mut row, "txt_ping", Some(&ping_text), None);
            if state.war_type >= 3 {
                let host = if state.war_type == 3 {
                    format!("Friend Host: Ally #{}", idx + 1)
                } else {
                    format!("Squad Host: Unit #{}", idx + 1)
                };
                edit_named(&mut row, "txt_friendName", Some(&host), None);
            }

            let baoman = bs.online_num * 10 >= bs.online_max.max(1) * 9;
            let huobao = !baoman && bs.online_num * 2 >= bs.online_max.max(1);
            let liuchang = !baoman && !huobao;
            edit_named(&mut row, "m_baoman", None, Some(baoman));
            edit_named(&mut row, "m_huobao", None, Some(huobao));
            edit_named(&mut row, "m_liuchang", None, Some(liuchang));
            edit_named(
                &mut row,
                "m_recommend",
                None,
                Some(bs.mode == 1 || bs.mode == 7),
            );
            edit_named(&mut row, "m_password", None, Some(bs.has_password));
            edit_named(&mut row, "m_fanzuobi", None, Some(false));
            edit_named(&mut row, "m_ResDownLoad", None, Some(false));
            rows.push(row);
        }
    }
    replace_rows(&mut doc, active_list_path, rows, 107.0);

    let page_str = format!("{}/{}", client_gs.bs_page.max(1), client_gs.bs_page_max.max(1));
    edit_named(&mut doc.root, "txt_page", Some(&page_str), None);
    edit_named(&mut doc.root, "txt_countTime", Some("00:00"), None);
    if let Some(btn_help) = find_named_mut(&mut doc.root, "btn_help") {
        translate_subtree_y(btn_help, -56.0);
    }

    let win_size = windows
        .iter()
        .next()
        .map(|window| Vec2::new(window.width(), window.height()))
        .unwrap_or(Vec2::new(1920.0, 1080.0));
    let scale = compute_panel_fit_scale(doc.reference_width, doc.reference_height, win_size, true);

    let confirm_bs = state.confirm_bs_id.and_then(|cid| {
        visible_rows
            .iter()
            .chain(client_gs.bs_directory_page.iter())
            .find(|b| b.bs_id == cid)
            .cloned()
    });

    let mut result = None;
    let mut confirm_bound_opt: Option<BoundUiPanel> = None;
    let mut popup_bound_opt: Option<BoundUiPanel> = None;
    let mut subscribe_bound_opt: Option<BoundUiPanel> = None;
    let mut help_bound_opt: Option<BoundUiPanel> = None;
    let mut unlock_bound_opt: Option<BoundUiPanel> = None;

    commands
        .spawn((
            WarChoiceRoot,
            DespawnOnExit(AppState::WarChoice),
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|parent| {
            let (_, bound) = spawn_retained_panel_stage(
                parent,
                &doc,
                asset_server,
                Some(l10n),
                &FontSource::sans_serif(),
                scale,
                &UiRetainedOptions {
                    fullscreen: true,
                    viewport_size: Some(win_size),
                    fit_scale: scale,
                    localize_text: true,
                    ..default()
                },
            );
            result = Some(bound);

            if let Some(ref bs) = confirm_bs
                && let Ok(mut cdoc) = load_ui_panel_doc("ui_panels/WarChoiceConfirmPanel.json")
            {
                let bs_mode = mode_display_label(bs.mode, configs, l10n);
                let bs_map = map_display_label(bs.map_id, configs, l10n);
                let map_spec = crate::world_physics::map_world_spec(i32::from(bs.map_id));
                for tex in &mut cdoc.textures {
                    if tex.asset_path.as_deref() == Some("ui/WarChoiceConfirmPanel_1.png") {
                        tex.asset_path = map_spec.confirm_banner_texture.map(str::to_owned);
                    }
                }
                let rules = BattleModeRules::from_mode(i32::from(bs.mode), Some(configs));
                edit_named(&mut cdoc.root, "txt_title", Some(&bs.name), None);
                edit_named(
                    &mut cdoc.root,
                    "txt_desc",
                    Some(&format!(
                        "Mode: {bs_mode}\nMap: {bs_map}\nPlayers: {}/{} • Ping: {}ms\nRules: {}\nUDP BattleServer: {}:{}",
                        bs.online_num,
                        bs.online_max,
                        bs.ping_ms,
                        rules.hud_summary(),
                        bs.ip,
                        bs.port
                    )),
                    None,
                );
                edit_named(&mut cdoc.root, "m_password", None, Some(bs.has_password));
                edit_named(&mut cdoc.root, "m_master", None, Some(true));
                edit_named(
                    &mut cdoc.root,
                    "txt_mastername",
                    Some("Official Survival Host"),
                    None,
                );
                let likes = 42 + u32::from(state.liked_bs.contains(&bs.bs_id));
                let dislikes = 2 + u32::from(state.disliked_bs.contains(&bs.bs_id));
                let shares = state.shared_counts.get(&bs.bs_id).copied().unwrap_or(8);
                edit_named(&mut cdoc.root, "txt_likenum", Some(&likes.to_string()), None);
                edit_named(
                    &mut cdoc.root,
                    "txt_notlikenum",
                    Some(&dislikes.to_string()),
                    None,
                );
                edit_named(&mut cdoc.root, "btn_sharenum", Some(&shares.to_string()), None);
                edit_named(
                    &mut cdoc.root,
                    "txt_jubao",
                    Some(if state.reported_bs.contains(&bs.bs_id) {
                        "Reported"
                    } else {
                        "Report"
                    }),
                    None,
                );
                let cscale =
                    compute_panel_fit_scale(cdoc.reference_width, cdoc.reference_height, win_size, true);
                parent
                    .spawn((
                        ZIndex(20),
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|overlay| {
                        let (_, cbound) = spawn_retained_panel_stage(
                            overlay,
                            &cdoc,
                            asset_server,
                            Some(l10n),
                            &FontSource::sans_serif(),
                            cscale,
                            &UiRetainedOptions {
                                fullscreen: true,
                                viewport_size: Some(win_size),
                                fit_scale: cscale,
                                localize_text: true,
                                ..default()
                            },
                        );
                        confirm_bound_opt = Some(cbound);
                    });
            }

            if state.popup_open
                && let Ok(mut pdoc) = load_ui_panel_doc("ui_panels/WarChoicePopupPanel.json")
            {
                if let Some(template) =
                    node_at(&pdoc.root, "obj/all_di/wzd2/scp_area/content/m_cell").cloned()
                {
                    let mut p_rows = Vec::new();
                    let mut entries: Vec<(i32, String, String)> = vec![(
                        0,
                        "All Regions".to_owned(),
                        format!("{} servers", client_gs.bs_directory_page.len()),
                    )];
                    for (r_idx, reg) in configs.zhanju_regions.iter().enumerate() {
                        entries.push((
                            reg.id,
                            reg.name_en.clone(),
                            format!("{}ms", 18 + r_idx * 9),
                        ));
                    }
                    for (i, (reg_id, label, tag)) in entries.into_iter().enumerate() {
                        let mut r = template.clone();
                        translate_clone(&mut r, i as f32 * 76.0);
                        r.name = format!("popup_region_{reg_id}");
                        r.is_interactive = true;
                        r.widget_kind = Some("Button".to_owned());
                        edit_named(&mut r, "txt_name", Some(&label), None);
                        edit_named(&mut r, "txt_ping", Some(&tag), None);
                        edit_named(&mut r, "m_light", None, Some(reg_id == state.region_id));
                        p_rows.push(r);
                    }
                    replace_rows(&mut pdoc, "obj/all_di/wzd2/scp_area/content", p_rows, 76.0);
                }
                let pscale = compute_panel_fit_scale(
                    pdoc.reference_width,
                    pdoc.reference_height,
                    win_size,
                    true,
                );
                parent
                    .spawn((
                        ZIndex(25),
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|overlay| {
                        let (_, pbound) = spawn_retained_panel_stage(
                            overlay,
                            &pdoc,
                            asset_server,
                            Some(l10n),
                            &FontSource::sans_serif(),
                            pscale,
                            &UiRetainedOptions {
                                fullscreen: true,
                                viewport_size: Some(win_size),
                                fit_scale: pscale,
                                localize_text: true,
                                ..default()
                            },
                        );
                        popup_bound_opt = Some(pbound);
                    });
            }

            if state.subscribe_panel_open
                && let Ok(mut sdoc) = load_ui_panel_doc("ui_panels/WarSubscribePanel.json")
            {
                edit_named(&mut sdoc.root, "btn_unbuy", None, Some(false));
                edit_named(
                    &mut sdoc.root,
                    "txt_name1",
                    Some("Starter Combat Knife x1"),
                    None,
                );
                edit_named(&mut sdoc.root, "txt_name2", Some("Field Bandage x5"), None);
                edit_named(&mut sdoc.root, "txt_name3", Some("9mm Ammunition x30"), None);
                edit_named(
                    &mut sdoc.root,
                    "txt_name4",
                    Some("Priority Queue Access"),
                    None,
                );
                edit_named(
                    &mut sdoc.root,
                    "txt_name5",
                    Some("Daily Supply Drop Bonus"),
                    None,
                );
                edit_named(&mut sdoc.root, "txt_name6", Some("Tactical Backpack"), None);
                edit_named(
                    &mut sdoc.root,
                    "txt_money",
                    Some(&profile.coupons.to_string()),
                    None,
                );
                let sub_active = !profile.lobby_meta.subscribed_war_modes.is_empty();
                edit_named(&mut sdoc.root, "txt_time", Some("30d Active"), Some(sub_active));
                edit_named(&mut sdoc.root, "txt_notopen", Some("Not Subscribed"), Some(!sub_active));
                edit_named(&mut sdoc.root, "btn_money", None, Some(!sub_active));
                edit_named(&mut sdoc.root, "btn_unmoney", None, Some(sub_active));
                edit_named(&mut sdoc.root, "txt_priceone", Some("120 Gold"), None);
                edit_named(&mut sdoc.root, "txt_pricetwo", Some("300 Gold"), None);
                edit_named(&mut sdoc.root, "txt_price", Some("Claim Pack"), None);
                edit_named(&mut sdoc.root, "txt_gobtn", Some("View Pass"), None);
                let sscale = compute_panel_fit_scale(
                    sdoc.reference_width,
                    sdoc.reference_height,
                    win_size,
                    true,
                );
                parent
                    .spawn((
                        ZIndex(26),
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|overlay| {
                        let (_, sbound) = spawn_retained_panel_stage(
                            overlay,
                            &sdoc,
                            asset_server,
                            Some(l10n),
                            &FontSource::sans_serif(),
                            sscale,
                            &UiRetainedOptions {
                                fullscreen: true,
                                viewport_size: Some(win_size),
                                fit_scale: sscale,
                                localize_text: true,
                                hide_offscreen_nodes: true,
                                ..default()
                            },
                        );
                        subscribe_bound_opt = Some(sbound);
                    });
            }

            if state.help_panel_open
                && let Ok(mut hdoc) = load_ui_panel_doc("ui_panels/HelpPanel.json")
            {
                let h_entry = configs.help_info_cfgs.first();
                let h_title = h_entry
                    .map(|h| l10n.tr(&h.title))
                    .filter(|s| !s.is_empty())
                    .unwrap_or("War Mode Guide & Rules");
                let h_desc = h_entry
                    .map(|h| l10n.tr(&h.desc))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(
                        "Gather wood, stone, and ore, place a Tool Cupboard to protect your base, and contest island supply drops.",
                    );
                edit_named(&mut hdoc.root, "txt_title", Some(h_title), None);
                edit_named(&mut hdoc.root, "txt_desc", Some(h_desc), None);
                let hscale = compute_panel_fit_scale(
                    hdoc.reference_width,
                    hdoc.reference_height,
                    win_size,
                    true,
                );
                parent
                    .spawn((
                        ZIndex(27),
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|overlay| {
                        let (_, hbound) = spawn_retained_panel_stage(
                            overlay,
                            &hdoc,
                            asset_server,
                            Some(l10n),
                            &FontSource::sans_serif(),
                            hscale,
                            &UiRetainedOptions {
                                fullscreen: true,
                                viewport_size: Some(win_size),
                                fit_scale: hscale,
                                localize_text: true,
                                ..default()
                            },
                        );
                        help_bound_opt = Some(hbound);
                    });
            }

            if state.unlock_panel_open
                && let Ok(mut udoc) = load_ui_panel_doc("ui_panels/ZhanJuUnlockPanel.json")
            {
                let target_mode = state
                    .pending_join_bs_id
                    .and_then(|bid| visible_rows.iter().find(|b| b.bs_id == bid).map(|b| b.mode))
                    .unwrap_or(state.game_mode.max(1));
                let intro = configs
                    .newbie_tips_model_introduce_cfgs
                    .iter()
                    .find(|m| m.id == i32::from(target_mode))
                    .or_else(|| configs.newbie_tips_model_introduce_cfgs.first());
                let rules = BattleModeRules::from_mode(i32::from(target_mode), Some(configs));
                let title = intro
                    .map(|m| l10n.tr(&m.war_situation_name).to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| mode_display_label(target_mode, configs, l10n));
                let mut cond_lines = vec![format!("Mode Rules: {}", rules.hud_summary())];
                if let Some(m) = intro {
                    for attr in m.model_info.iter().take(4) {
                        let a = l10n.tr(&attr.attribute);
                        let c = l10n.tr(&attr.content);
                        if !a.is_empty() || !c.is_empty() {
                            cond_lines.push(format!("{a}: {c}"));
                        }
                    }
                }
                edit_named(&mut udoc.root, "txt_title", Some(&title), None);
                edit_named(
                    &mut udoc.root,
                    "txt_cond_normal",
                    Some(&cond_lines.join("\n")),
                    Some(true),
                );
                edit_named(&mut udoc.root, "txt_cond_dashen", None, Some(false));
                let uscale = compute_panel_fit_scale(
                    udoc.reference_width,
                    udoc.reference_height,
                    win_size,
                    true,
                );
                parent
                    .spawn((
                        ZIndex(28),
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|overlay| {
                        let (_, ubound) = spawn_retained_panel_stage(
                            overlay,
                            &udoc,
                            asset_server,
                            Some(l10n),
                            &FontSource::sans_serif(),
                            uscale,
                            &UiRetainedOptions {
                                fullscreen: true,
                                viewport_size: Some(win_size),
                                fit_scale: uscale,
                                localize_text: true,
                                ..default()
                            },
                        );
                        unlock_bound_opt = Some(ubound);
                    });
            }
        });

    let Some(bound) = result else { return };
    let mut bindings = WarChoiceBindings {
        bound,
        confirm_bound: confirm_bound_opt,
        popup_bound: popup_bound_opt,
        subscribe_bound: subscribe_bound_opt,
        help_bound: help_bound_opt,
        unlock_bound: unlock_bound_opt,
        actions: HashMap::new(),
    };
    for (slot, action) in [
        (4, WarAction::Close),
        (21, WarAction::ToggleModes),
        (9, WarAction::ToggleRegions),
        (24, WarAction::Official),
        (25, WarAction::Community),
        (26, WarAction::Tab(2)),
        (27, WarAction::Tab(3)),
        (28, WarAction::Tab(4)),
        (32, WarAction::Competition),
        (5, WarAction::PreviousPage),
        (6, WarAction::NextPage),
        (19, WarAction::Search),
        (20, WarAction::Help),
        (41, WarAction::ToggleDownloadDrawer),
    ] {
        bind_slot(&mut bindings, slot, action);
    }
    if let Some(daojishi) = bindings.bound.first("btn_daojishi") {
        bindings.actions.insert(daojishi, WarAction::ToggleCountDownPopup);
    }
    for bs in &visible_rows {
        bind_path(
            &mut bindings,
            &format!("{active_list_path}/bs_{}", bs.bs_id),
            WarAction::JoinBs(bs.bs_id),
        );
        bind_path(
            &mut bindings,
            &format!("{active_list_path}/bs_{}/Content/btn_look", bs.bs_id),
            WarAction::PreviewBs(bs.bs_id),
        );
    }
    if let Some(ref cbound) = bindings.confirm_bound.clone()
        && let Some(bs_id) = state.confirm_bs_id
    {
        for (btn_name, act) in [
            ("btn_confirm", WarAction::ConfirmJoin(bs_id)),
            ("btn_close", WarAction::CloseConfirm),
            ("btn_change", WarAction::CloseConfirm),
            ("btn_like", WarAction::LikeBs(bs_id)),
            ("btn_notlike", WarAction::DislikeBs(bs_id)),
            ("btn_share", WarAction::ShareBs(bs_id)),
            ("btn_jubao", WarAction::ReportBs(bs_id)),
        ] {
            bind_bound_name(&mut bindings.actions, cbound, btn_name, act);
        }
        if let Some(inp) = cbound.first("inp_password") {
            let mut entity = commands.entity(inp);
            entity.insert((
                Pickable::default(),
                UiTextInput {
                    tag: "war_confirm_pw".to_owned(),
                    value: state.password_input.clone(),
                    max_len: 16,
                    is_password: crate::settings::setting_value(profile, "PasswordLockKey") != 0.,
                    count_utf16_units: true,
                    ..default()
                },
            ));
            attach_text_input_observers(&mut entity);
        }
    }
    if let Some(ref pbound) = bindings.popup_bound.clone() {
        bind_bound_name(&mut bindings.actions, pbound, "btn_close", WarAction::ClosePopup);
        bind_bound_name(
            &mut bindings.actions,
            pbound,
            "popup_region_0",
            WarAction::SetRegion(0),
        );
        for reg in &configs.zhanju_regions {
            bind_bound_name(
                &mut bindings.actions,
                pbound,
                &format!("popup_region_{}", reg.id),
                WarAction::SetRegion(reg.id),
            );
        }
    }
    if let Some(ref sbound) = bindings.subscribe_bound.clone() {
        bind_bound_name(
            &mut bindings.actions,
            sbound,
            "btn_close",
            WarAction::CloseSubscribe,
        );
        for (btn, mode_tier) in [
            ("btn_buyone", 1_u8),
            ("btn_buytwo", 2),
            ("btn_gift", 3),
            ("btn_money", 1),
            ("btn_unmoney", 0),
            ("btn_toshop", 1),
        ] {
            bind_bound_name(
                &mut bindings.actions,
                sbound,
                btn,
                WarAction::ToggleSubscribePlan(mode_tier),
            );
        }
    }
    if let Some(ref hbound) = bindings.help_bound.clone() {
        for btn in ["btn_close", "btn_confirm"] {
            bind_bound_name(&mut bindings.actions, hbound, btn, WarAction::CloseHelp);
        }
    }
    if let Some(ref ubound) = bindings.unlock_bound.clone() {
        let join_id = state
            .pending_join_bs_id
            .or_else(|| visible_rows.first().map(|b| b.bs_id))
            .unwrap_or(1);
        for btn in ["btn_close", "btn_fanzuobi", "btn_tongxz", "btn_recharge"] {
            bind_bound_name(&mut bindings.actions, ubound, btn, WarAction::CloseUnlock);
        }
        bind_bound_name(
            &mut bindings.actions,
            ubound,
            "btn_continue",
            WarAction::ConfirmUnlockJoin(join_id),
        );
    }
    bind_path(&mut bindings, &format!("{MODES}/mode_0"), WarAction::SetMode(0));
    for mode in modes {
        bind_path(
            &mut bindings,
            &format!("{MODES}/mode_{}", mode.id),
            WarAction::SetMode(mode.id),
        );
    }
    for c_idx in 0..4 {
        bind_path(
            &mut bindings,
            &format!("{MODES}/community_filter_{c_idx}"),
            WarAction::SelectCommunityFilter(c_idx),
        );
    }
    bind_path(
        &mut bindings,
        &format!("{REGIONS}/region_0"),
        WarAction::SetRegion(0),
    );
    for region in &configs.zhanju_regions {
        bind_path(
            &mut bindings,
            &format!("{REGIONS}/region_{}", region.id),
            WarAction::SetRegion(region.id),
        );
    }
    if let Some(input) = bindings.bound.game_object_slot(11) {
        let path = bindings
            .bound
            .by_path
            .iter()
            .find_map(|(path, &entity)| (entity == input).then_some(path.clone()))
            .unwrap_or_default();
        let text_entity = bindings.bound.by_canvas_path(&format!("{path}/Text"));
        let mut entity = commands.entity(input);
        entity.insert(UiTextInput {
            tag: "war_search".to_owned(),
            value: state.search.clone(),
            max_len: 0,
            count_utf16_units: true,
            text_entity,
            ..default()
        });
        if let Some(placeholder) = bindings.bound.by_canvas_path(&format!("{path}/Placeholder")) {
            entity.insert(UiTextInputPlaceholder(placeholder));
        }
        attach_text_input_observers(&mut entity);
    }
    if let Some(root) = bindings.bound.by_canvas_path("") {
        commands.entity(root).insert(bindings);
    }
}

fn find_named_mut<'a>(
    node: &'a mut UiPanelNodeDto,
    name: &str,
) -> Option<&'a mut UiPanelNodeDto> {
    if node.name == name {
        return Some(node);
    }
    node.children
        .iter_mut()
        .find_map(|child| find_named_mut(child, name))
}

#[derive(SystemParam)]
struct WarChoiceCtx<'w> {
    configs: Res<'w, GameConfigs>,
    profile: ResMut<'w, PlayerProfileSave>,
    profile_storage: Option<Res<'w, PlayerProfileStorage>>,
    l10n: Res<'w, LocalizationDb>,
    client_gs: ResMut<'w, Client2Gs>,
    client: ResMut<'w, NetClientState>,
    audio: Option<ResMut<'w, crate::audio_mgr::AudioManager>>,
}

#[allow(clippy::too_many_arguments)]
fn handle_war_choice(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut clicks: MessageReader<BoundUiClick>,
    mut edits: MessageReader<UiTextInputChanged>,
    bindings: Query<&WarChoiceBindings>,
    roots: Query<Entity, With<WarChoiceRoot>>,
    mut state: ResMut<WarChoiceState>,
    asset_server: Res<AssetServer>,
    windows: Query<&Window>,
    mut next_state: ResMut<NextState<AppState>>,
    mut ctx: WarChoiceCtx,
    mut visibility: Query<&mut Visibility>,
    mut nodes: Query<&mut Node>,
) {
    let mut rebuild = false;

    if ctx.client_gs.bs_directory_rev != state.last_directory_rev {
        state.last_directory_rev = ctx.client_gs.bs_directory_rev;
        rebuild = true;
    }

    if std::mem::take(&mut ctx.client_gs.handoff_unanswered) {
        state.pending_join_bs_id = None;
        state.status = "The GlobalServer did not answer. Try to join again.".to_owned();
        rebuild = true;
    }

    if let Some(ticket) = ctx.client_gs.take_pending_bs_handoff() {
        let version = if ctx.configs.version.str_v.is_empty() {
            "3.14.0.0"
        } else {
            ctx.configs.version.str_v.as_str()
        };
        let battle = BattleSelection {
            server_id: ticket.bs_id,
            region_id: i32::from(ticket.region_id),
            game_mode: ticket.game_mode,
            map_id: i32::from(ticket.map_id),
        };
        state.pending_join_bs_id = None;
        state.confirm_bs_id = None;
        match ctx.client.connect_to_bs_handoff(
            &mut commands,
            &ticket,
            &ctx.configs,
            version,
            ctx.l10n.selected_lang_index,
            ctx.profile.active_role_key.as_ref().map(|key| key.server_id),
        ) {
            Ok(()) => {
                state.selected_battle = Some(battle.clone());
                if !state.history.contains(&battle) {
                    state.history.push(battle);
                }
                if !ctx
                    .profile
                    .lobby_meta
                    .war_history_bs_ids
                    .contains(&ticket.bs_id)
                {
                    ctx.profile
                        .lobby_meta
                        .war_history_bs_ids
                        .push(ticket.bs_id);
                    if let Some(ref storage) = ctx.profile_storage {
                        let _ = ctx.profile.save_to_disk(&storage.0);
                    }
                }
                next_state.set(AppState::LoadingScene);
                return;
            }
            Err(error) => {
                state.status = error;
                rebuild = true;
            }
        }
    }

    let mut actions = Vec::new();
    for edit in edits.read() {
        if edit.tag == "war_search" {
            state.search = edit.value.clone();
            if edit.submitted {
                actions.push(WarAction::Search);
            }
        } else if edit.tag == "war_confirm_pw" {
            state.password_input = edit.value.clone();
        }
    }
    if keys.just_pressed(KeyCode::Escape) {
        if state.unlock_panel_open {
            actions.push(WarAction::CloseUnlock);
        } else if state.help_panel_open {
            actions.push(WarAction::CloseHelp);
        } else if state.subscribe_panel_open {
            actions.push(WarAction::CloseSubscribe);
        } else if state.popup_open {
            actions.push(WarAction::ClosePopup);
        } else if state.confirm_bs_id.is_some() {
            actions.push(WarAction::CloseConfirm);
        } else {
            actions.push(WarAction::Close);
        }
    }
    for click in clicks.read().filter(|click| {
        matches!(
            click.panel_name.as_str(),
            "WarChoicePanel"
                | "WarChoiceConfirmPanel"
                | "WarChoicePopupPanel"
                | "WarSubscribePanel"
                | "HelpPanel"
                | "ZhanJuUnlockPanel"
        )
    }) {
        let mut matched = false;
        for binding in &bindings {
            if let Some(&action) = binding.actions.get(&click.entity) {
                actions.push(action);
                matched = true;
            }
        }
        if !matched {
            if click.panel_name == "WarChoiceConfirmPanel"
                && let Some(bs_id) = state.confirm_bs_id
            {
                let fallback = match click.node_name.as_str() {
                    "btn_confirm" => Some(WarAction::ConfirmJoin(bs_id)),
                    "btn_close" | "btn_change" => Some(WarAction::CloseConfirm),
                    "btn_like" => Some(WarAction::LikeBs(bs_id)),
                    "btn_notlike" => Some(WarAction::DislikeBs(bs_id)),
                    "btn_share" => Some(WarAction::ShareBs(bs_id)),
                    "btn_jubao" => Some(WarAction::ReportBs(bs_id)),
                    _ => None,
                };
                if let Some(act) = fallback {
                    actions.push(act);
                }
            } else if click.panel_name == "WarChoicePopupPanel"
                && click.node_name == "btn_close"
            {
                actions.push(WarAction::ClosePopup);
            } else if click.panel_name == "WarSubscribePanel"
                && click.node_name == "btn_close"
            {
                actions.push(WarAction::CloseSubscribe);
            } else if click.panel_name == "HelpPanel"
                && matches!(click.node_name.as_str(), "btn_close" | "btn_confirm")
            {
                actions.push(WarAction::CloseHelp);
            } else if click.panel_name == "ZhanJuUnlockPanel"
                && click.node_name == "btn_close"
            {
                actions.push(WarAction::CloseUnlock);
            }
        }
    }
    for action in actions {
        if let Some(ref mut au) = ctx.audio {
            match action {
                WarAction::Close
                | WarAction::CloseConfirm
                | WarAction::ClosePopup
                | WarAction::CloseSubscribe
                | WarAction::CloseHelp
                | WarAction::CloseUnlock => {
                    crate::audio_mgr::SoundEffectMgr::play_close_btn(au);
                }
                WarAction::ConfirmJoin(_) | WarAction::ConfirmUnlockJoin(_) => {
                    crate::audio_mgr::SoundEffectMgr::play_start_fight_btn(au);
                }
                _ => crate::audio_mgr::SoundEffectMgr::play_common_btn(au),
            }
        }
        match action {
            WarAction::Close => {
                next_state.set(AppState::MainLobby);
                return;
            }
            WarAction::ToggleModes => {
                for binding in &bindings {
                    if let Some(entity) = binding.bound.game_object_slot(22) {
                        let show = nodes.get(entity).is_ok_and(|node| node.display == Display::None);
                        BoundUiPanel::set_entity_active(entity, show, &mut visibility, &mut nodes);
                    }
                }
            }
            WarAction::ToggleRegions => {
                state.popup_open = !state.popup_open;
                rebuild = true;
            }
            WarAction::SetMode(mode) => {
                state.game_mode = mode;
                state.reset_page();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::SetRegion(region) => {
                state.region_id = region;
                state.popup_open = false;
                state.reset_page();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::Tab(tab) => {
                state.competition = false;
                if matches!(state.game_mode, 8 | 16) || state.game_mode == 0 {
                    state.game_mode = 7;
                }
                state.war_type = tab;
                state.reset_page();
                state.status.clear();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::Official => {
                state.competition = false;
                state.game_mode = 7;
                state.war_type = 1;
                state.reset_page();
                state.status.clear();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::Competition => {
                state.competition = true;
                if let Some(mode) = ctx
                    .configs
                    .zhanju_cfgs
                    .iter()
                    .find(|mode| mode.show_in_competition_selection_panel)
                {
                    state.game_mode = mode.id;
                }
                state.war_type = 1;
                state.reset_page();
                state.status.clear();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::Community => {
                state.competition = false;
                state.game_mode = 8;
                state.war_type = 1;
                state.reset_page();
                state.status.clear();
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::NextPage => {
                let max_p = usize::from(ctx.client_gs.bs_page_max.max(1));
                if state.page < max_p {
                    state.page += 1;
                    sync_directory_request(&state, &mut ctx.client_gs);
                    rebuild = true;
                }
            }
            WarAction::PreviousPage => {
                if state.page > 1 {
                    state.page -= 1;
                    sync_directory_request(&state, &mut ctx.client_gs);
                    rebuild = true;
                }
            }
            WarAction::Search => {
                let minimum = ctx
                    .configs
                    .native_const_u64("WAR_SEARCH_MINLENGTH")
                    .unwrap_or(3) as usize;
                if !state.search.is_empty() && state.search.encode_utf16().count() < minimum {
                    state.status = ctx.configs.get_string(&ctx.l10n, 956, &[]);
                } else {
                    state.page = 1;
                    state.status.clear();
                    sync_directory_request(&state, &mut ctx.client_gs);
                }
                rebuild = true;
            }
            WarAction::PreviewBs(bs_id) => {
                state.pending_join_bs_id = Some(bs_id);
                state.unlock_panel_open = true;
                rebuild = true;
            }
            WarAction::Help => {
                state.help_panel_open = !state.help_panel_open;
                rebuild = true;
            }
            WarAction::ToggleCountDownPopup => {
                state.subscribe_panel_open = !state.subscribe_panel_open;
                rebuild = true;
            }
            WarAction::CloseSubscribe => {
                state.subscribe_panel_open = false;
                rebuild = true;
            }
            WarAction::ToggleSubscribePlan(tier) => {
                if tier == 0 {
                    ctx.profile.lobby_meta.subscribed_war_modes.clear();
                } else if !ctx.profile.lobby_meta.subscribed_war_modes.contains(&tier) {
                    ctx.profile.lobby_meta.subscribed_war_modes.push(tier);
                }
                if let Some(ref storage) = ctx.profile_storage {
                    let _ = ctx.profile.save_to_disk(&storage.0);
                }
                rebuild = true;
            }
            WarAction::CloseHelp => {
                state.help_panel_open = false;
                rebuild = true;
            }
            WarAction::CloseUnlock => {
                state.unlock_panel_open = false;
                rebuild = true;
            }
            WarAction::ConfirmUnlockJoin(bs_id) => {
                state.unlock_panel_open = false;
                state.confirm_bs_id = Some(bs_id);
                rebuild = true;
            }
            WarAction::SelectCommunityFilter(c_idx) => {
                state.community_filter_idx = c_idx;
                sync_directory_request(&state, &mut ctx.client_gs);
                rebuild = true;
            }
            WarAction::ToggleDownloadDrawer => {
                state.download_drawer_open = !state.download_drawer_open;
                rebuild = true;
            }
            WarAction::ClosePopup => {
                state.popup_open = false;
                rebuild = true;
            }
            WarAction::CloseConfirm => {
                ctx.client_gs.cancel_bs_handoff();
                state.confirm_bs_id = None;
                state.password_input.clear();
                rebuild = true;
            }
            WarAction::LikeBs(bs_id) => {
                state.disliked_bs.remove(&bs_id);
                state.liked_bs.insert(bs_id);
                rebuild = true;
            }
            WarAction::DislikeBs(bs_id) => {
                state.liked_bs.remove(&bs_id);
                state.disliked_bs.insert(bs_id);
                rebuild = true;
            }
            WarAction::ShareBs(bs_id) => {
                *state.shared_counts.entry(bs_id).or_insert(8) += 1;
                state.status = format!("Copied BattleServer #{bs_id} invite link.");
                rebuild = true;
            }
            WarAction::ReportBs(bs_id) => {
                state.reported_bs.insert(bs_id);
                state.status = format!("Reported BattleServer #{bs_id} to GS moderation.");
                rebuild = true;
            }
            WarAction::JoinBs(bs_id) => {
                state.confirm_bs_id = Some(bs_id);
                state.password_input.clear();
                state.popup_open = false;
                rebuild = true;
            }
            WarAction::ConfirmJoin(bs_id) => {
                state.pending_join_bs_id = Some(bs_id);
                state.status = if ctx.client_gs.connected {
                    format!("Requesting GS->BS ticket for BS #{bs_id}...")
                } else {
                    "Connecting to GlobalServer for BS ticket...".to_owned()
                };
                ctx.client_gs.request_bs_handoff(bs_id, &ctx.profile);
                rebuild = true;
            }
        }
    }
    if rebuild {
        for root in &roots {
            commands.entity(root).try_despawn();
        }
        spawn_war_choice(
            &mut commands,
            &asset_server,
            &ctx.configs,
            &ctx.profile,
            &ctx.l10n,
            &ctx.client_gs,
            &state,
            &windows,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_small_configs_from_dir, resolve_assets_root};
    use crate::net::gs::{GlobalServerHandle, poll_client_gs_system, step_global_server_system};
    use bevy::input_focus::InputFocus;
    use bevy::ui_widgets::Activate;

    const NAV_PREFIX: &str = "GameObject/m_recording/GANme/GameObject/GameObject";

    fn tab_active(world: &World, bound: &BoundUiPanel, tab_name: &str) -> (bool, bool) {
        let path = format!("{NAV_PREFIX}/{tab_name}");
        let on = bound
            .by_canvas_path(&format!("{path}/On"))
            .and_then(|e| world.get::<Node>(e))
            .is_some_and(|n| n.display != Display::None);
        let off = bound
            .by_canvas_path(&format!("{path}/Off"))
            .and_then(|e| world.get::<Node>(e))
            .is_some_and(|n| n.display != Display::None);
        (on, off)
    }

    #[test]
    fn war_choice_all_six_nav_tabs_are_clickable_and_toggle_on_off() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::state::app::StatesPlugin,
        ))
        .init_asset::<Image>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<GameConfigs>()
        .init_resource::<PlayerProfileSave>()
        .init_resource::<Client2Gs>()
        .init_resource::<WarChoiceState>()
        .init_resource::<NetClientState>()
        .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
        .insert_resource(LocalizationDb {
            selected_lang_index: 0,
            by_key: HashMap::from([("官方服".into(), vec!["Official".into()])]),
            ..default()
        })
        .insert_state(AppState::WarChoice)
        .add_message::<crate::ui::widgets::UiTextInputChanged>()
        .add_message::<BoundUiClick>()
        .add_systems(OnEnter(AppState::WarChoice), enter_war_choice)
        .add_systems(Update, handle_war_choice);

        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });
        app.update();

        let first_bound = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .expect("WarChoiceBindings must spawn")
            .bound
            .clone();
        assert_eq!(
            tab_active(app.world(), &first_bound, "btn_office"),
            (true, false)
        );
        assert_eq!(
            tab_active(app.world(), &first_bound, "btn_community"),
            (false, true)
        );
        for tab in [
            "btn_office",
            "btn_community",
            "btn_history",
            "btn_friend",
            "btn_team",
            "btn_competition",
        ] {
            let child_name = if tab == "btn_office" { "On" } else { "Off" };
            let path = format!("{NAV_PREFIX}/{tab}/{child_name}");
            let hitbox = first_bound.by_canvas_path(&path).unwrap_or_else(|| {
                panic!("missing sized hitbox for {path}");
            });
            assert!(
                app.world().get::<bevy::ui_widgets::Button>(hitbox).is_some(),
                "{tab} {child_name} child must carry Button hitbox inside 0x0 RadioButton container"
            );
        }

        // Localized static text check
        let office_lbl = first_bound
            .by_canvas_path(&format!("{NAV_PREFIX}/btn_office/On/txt_office_on"))
            .and_then(|e| first_bound.node_text_child.get(&e).copied())
            .and_then(|t| app.world().get::<Text>(t))
            .map(|t| t.0.as_str());
        assert_eq!(office_lbl, Some("Official"));

        // Click through every nav tab and confirm exclusive On/Off switch.
        for (target_tab, expected_war_type, expected_mode, expected_comp) in [
            ("btn_community", 1, 8, false),
            ("btn_history", 2, 7, false),
            ("btn_friend", 3, 7, false),
            ("btn_team", 4, 7, false),
            ("btn_competition", 1, 7, true),
            ("btn_office", 1, 7, false),
        ] {
            let bound_now = app
                .world_mut()
                .query::<&WarChoiceBindings>()
                .single(app.world())
                .unwrap()
                .bound
                .clone();
            let click_target = bound_now
                .by_canvas_path(&format!("{NAV_PREFIX}/{target_tab}/Off"))
                .or_else(|| bound_now.by_canvas_path(&format!("{NAV_PREFIX}/{target_tab}/On")))
                .expect("nav tab hitbox must exist");
            app.world_mut().trigger(Activate {
                entity: click_target,
            });
            app.update();

            let state = app.world().resource::<WarChoiceState>();
            assert_eq!(state.war_type, expected_war_type);
            assert_eq!(state.game_mode, expected_mode);
            assert_eq!(state.competition, expected_comp);

            let updated_bound = app
                .world_mut()
                .query::<&WarChoiceBindings>()
                .single(app.world())
                .unwrap()
                .bound
                .clone();
            for tab in [
                "btn_office",
                "btn_community",
                "btn_history",
                "btn_friend",
                "btn_team",
                "btn_competition",
            ] {
                let want = tab == target_tab;
                assert_eq!(
                    tab_active(app.world(), &updated_bound, tab),
                    (want, !want),
                    "after selecting {target_tab}, tab {tab} highlight mismatch"
                );
            }
        }
    }

    #[test]
    fn war_choice_populates_multi_mode_gs_directory_and_handoffs_to_bs() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let gs = GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Lite_review".to_owned(),
            &configs,
            7777,
        )
        .expect("gs bind");
        let gs_addr = gs.local_addr;

        let mut client_gs = Client2Gs::default();
        client_gs
            .connect_direct_addr(
                gs_addr,
                167,
                "Lite_review".to_owned(),
                "3.14.0.0",
                "Commander_UA",
                0,
            )
            .expect("client2gs bind");

        let profile = PlayerProfileSave {
            role_name: "Commander_UA".to_owned(),
            ..Default::default()
        };

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::state::app::StatesPlugin,
        ))
        .init_asset::<Image>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .insert_resource(configs)
        .insert_resource(profile)
        .insert_resource(gs)
        .insert_resource(client_gs)
        .init_resource::<WarChoiceState>()
        .init_resource::<NetClientState>()
        .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
        .insert_resource(LocalizationDb::default())
        .insert_state(AppState::WarChoice)
        .add_message::<crate::ui::widgets::UiTextInputChanged>()
        .add_message::<BoundUiClick>()
        .add_systems(OnEnter(AppState::WarChoice), enter_war_choice)
        .add_systems(
            Update,
            (
                step_global_server_system,
                poll_client_gs_system,
                handle_war_choice,
            )
                .chain(),
        );

        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });

        for _ in 0..8 {
            app.update();
            if app.world().resource::<Client2Gs>().bs_directory_rev > 0 {
                break;
            }
        }
        // Let handle_war_choice notice bs_directory_rev bump and rebuild rows.
        app.update();

        let bs_rows_count = app
            .world()
            .resource::<Client2Gs>()
            .bs_directory_page
            .len();
        assert!(bs_rows_count >= 2, "expected real BS directory page rows");
        let distinct_modes: std::collections::HashSet<u8> = app
            .world()
            .resource::<Client2Gs>()
            .bs_directory_page
            .iter()
            .map(|b| b.mode)
            .collect();
        assert!(
            distinct_modes.len() >= 4,
            "Page 1 of WarChoice must showcase multiple distinct modes, got {distinct_modes:?}"
        );

        let bound_now = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .clone();
        assert!(
            bound_now.by_canvas_path(&format!("{ITEMS}/local_battle")).is_none(),
            "synthetic local_battle mock row must be gone"
        );
        let first_bs_id = app.world().resource::<Client2Gs>().bs_directory_page[0].bs_id;
        let bs_btn = bound_now
            .by_canvas_path(&format!("{ITEMS}/bs_{first_bs_id}"))
            .expect("real BS row entity must exist");
        app.world_mut().trigger(Activate { entity: bs_btn });
        app.update();

        assert_eq!(
            app.world().resource::<WarChoiceState>().confirm_bs_id,
            Some(first_bs_id),
            "clicking BS row must open WarChoiceConfirmPanel"
        );
        let confirm_bound = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .confirm_bound
            .clone()
            .expect("WarChoiceConfirmPanel bound must exist");
        let confirm_btn = confirm_bound
            .first("btn_confirm")
            .expect("btn_confirm in WarChoiceConfirmPanel");
        app.world_mut().trigger(Activate { entity: confirm_btn });

        for _ in 0..8 {
            app.update();
            if *app.world().resource::<State<AppState>>().get() == AppState::LoadingScene {
                break;
            }
        }
        assert!(
            app.world()
                .resource::<WarChoiceState>()
                .selected_battle
                .as_ref()
                .is_some_and(|b| b.server_id == first_bs_id),
            "confirming WarChoiceConfirmPanel must trigger GS->BS handoff and select battle"
        );
        assert!(
            app.world()
                .resource::<PlayerProfileSave>()
                .lobby_meta
                .war_history_bs_ids
                .contains(&first_bs_id)
        );
    }

    #[test]
    fn war_choice_confirm_social_actions_popup_and_friend_team_tabs() {
        let cfg_dir = resolve_assets_root().join("config");
        let bundle = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let gs = GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Lite_review".to_owned(),
            &configs,
            7777,
        )
        .expect("gs bind");
        let gs_addr = gs.local_addr;
        let mut client_gs = Client2Gs::default();
        client_gs
            .connect_direct_addr(
                gs_addr,
                167,
                "Lite_review".to_owned(),
                "3.14.0.0",
                "Commander_UA",
                0,
            )
            .expect("client2gs bind");

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::state::app::StatesPlugin,
        ))
        .init_asset::<Image>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .insert_resource(configs)
        .init_resource::<PlayerProfileSave>()
        .insert_resource(gs)
        .insert_resource(client_gs)
        .init_resource::<WarChoiceState>()
        .init_resource::<NetClientState>()
        .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
        .insert_resource(LocalizationDb::default())
        .insert_state(AppState::WarChoice)
        .add_message::<crate::ui::widgets::UiTextInputChanged>()
        .add_message::<BoundUiClick>()
        .add_systems(OnEnter(AppState::WarChoice), enter_war_choice)
        .add_systems(
            Update,
            (
                step_global_server_system,
                poll_client_gs_system,
                handle_war_choice,
            )
                .chain(),
        );
        app.world_mut().spawn(Window {
            resolution: (1920, 1080).into(),
            ..default()
        });
        for _ in 0..8 {
            app.update();
            if app.world().resource::<Client2Gs>().bs_directory_rev > 0 {
                break;
            }
        }
        app.update();

        // 1. HelpPanel, WarChoicePopupPanel (regions), WarSubscribePanel & ZhanJuUnlockPanel
        let root_bound = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .clone();
        let help_btn = root_bound.game_object_slot(20).expect("btn_help");
        app.world_mut().trigger(Activate { entity: help_btn });
        app.update();
        assert!(app.world().resource::<WarChoiceState>().help_panel_open);
        let h_close = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .help_bound
            .as_ref()
            .unwrap()
            .first("btn_close")
            .unwrap();
        app.world_mut().trigger(Activate { entity: h_close });
        app.update();
        assert!(!app.world().resource::<WarChoiceState>().help_panel_open);

        let area_btn = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .game_object_slot(9)
            .expect("btn_chooseArea");
        app.world_mut().trigger(Activate { entity: area_btn });
        app.update();
        assert!(app.world().resource::<WarChoiceState>().popup_open);
        let p_close = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .popup_bound
            .as_ref()
            .unwrap()
            .first("btn_close")
            .unwrap();
        app.world_mut().trigger(Activate { entity: p_close });
        app.update();
        assert!(!app.world().resource::<WarChoiceState>().popup_open);

        let sub_btn = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .first("btn_daojishi")
            .expect("btn_daojishi");
        app.world_mut().trigger(Activate { entity: sub_btn });
        app.update();
        assert!(app.world().resource::<WarChoiceState>().subscribe_panel_open);
        let s_buy = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .subscribe_bound
            .as_ref()
            .unwrap()
            .first("btn_buyone")
            .unwrap();
        app.world_mut().trigger(Activate { entity: s_buy });
        app.update();
        assert!(app
            .world()
            .resource::<PlayerProfileSave>()
            .lobby_meta
            .subscribed_war_modes
            .contains(&1));
        let s_close = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .subscribe_bound
            .as_ref()
            .unwrap()
            .first("btn_close")
            .unwrap();
        app.world_mut().trigger(Activate { entity: s_close });
        app.update();
        assert!(!app.world().resource::<WarChoiceState>().subscribe_panel_open);

        // 2. Confirm modal like/share/cancel
        let bs_id = app.world().resource::<Client2Gs>().bs_directory_page[0].bs_id;
        let bs_btn = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .by_canvas_path(&format!("{ITEMS}/bs_{bs_id}"))
            .unwrap();
        app.world_mut().trigger(Activate { entity: bs_btn });
        app.update();
        let cbound = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .confirm_bound
            .clone()
            .unwrap();
        app.world_mut().trigger(Activate {
            entity: cbound.first("btn_like").unwrap(),
        });
        app.update();
        assert!(
            app.world()
                .resource::<WarChoiceState>()
                .liked_bs
                .contains(&bs_id)
        );
        let close_confirm = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .confirm_bound
            .as_ref()
            .unwrap()
            .first("btn_close")
            .unwrap();
        app.world_mut().trigger(Activate {
            entity: close_confirm,
        });
        app.update();
        assert!(app.world().resource::<WarChoiceState>().confirm_bs_id.is_none());

        // 3. Friend (tab 3) & Team (tab 4) populate rooms cleanly
        let friend_btn = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .by_canvas_path(&format!("{NAV_PREFIX}/btn_friend/Off"))
            .unwrap();
        app.world_mut().trigger(Activate { entity: friend_btn });
        for _ in 0..6 {
            app.update();
        }
        assert!(
            !app.world()
                .resource::<Client2Gs>()
                .bs_directory_page
                .is_empty(),
            "Friend tab must receive populated BS rooms from GS"
        );

        // 4. Child hitbox ("body/btn_confirm/light") triggers ConfirmJoin cleanly
        let friend_bs = app.world().resource::<Client2Gs>().bs_directory_page[0].bs_id;
        let friend_btn = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .bound
            .by_canvas_path(&format!("{FRIENDS}/bs_{friend_bs}"))
            .unwrap();
        app.world_mut().trigger(Activate { entity: friend_btn });
        app.update();
        let light_entity = app
            .world_mut()
            .query::<&WarChoiceBindings>()
            .single(app.world())
            .unwrap()
            .confirm_bound
            .as_ref()
            .unwrap()
            .by_canvas_path("body/btn_confirm/light")
            .expect("btn_confirm/light child hitbox must exist");
        app.world_mut().trigger(Activate {
            entity: light_entity,
        });
        app.update();
        let wc = app.world().resource::<WarChoiceState>();
        assert!(
            wc.pending_join_bs_id == Some(friend_bs) || wc.selected_battle.is_some(),
            "Clicking btn_confirm child hitbox must initiate ConfirmJoin for bs_{friend_bs}"
        );
    }
}
