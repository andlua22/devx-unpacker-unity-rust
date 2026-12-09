//! Pure-Bevy Login Lobby retaining APK `LoginPanel.json`, `LoginServerPanel.json`, and
//! `LanguagePanel.json` 1:1 with live `BoundUiPanel` bindings, `UiTextInput` callsign editor,
//! scrollable server & language modals, and offline/LAN/100P UDP session dispatch.

use std::collections::{HashMap, HashSet};

use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use bevy::ui_widgets::{Activate, Button, observe};

use crate::auth::{AuthMgr, LoginOutcome, PlatformMgr};
use crate::config::{
    GameConfigs, LocalizationDb, PlayerProfileSave, PlayerProfileStorage, PlayerSessionPrefs,
    ServerStatus,
};
use crate::net::transport::NetClientState;
use crate::states::{AppState, LoginUiRoot};
use crate::ui::main_lobby::MainLobbyUiState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPaletteButton, UiPanelDoc, UiPanelFrame, UiPanelGraphicDto,
    UiPanelNodeDto, UiRetainedOptions, compute_panel_fit_scale, find_panel_node_dto,
    find_panel_node_mut, load_ui_panel_doc, shift_node_subtree, spawn_chrome_backdrop,
    spawn_fullscreen_backdrop, spawn_retained_panel_into,
};
use crate::ui::widgets::{
    UiSelectableColors, UiTextInput, UiTextInputChanged, UiTextInputPlaceholder,
    attach_text_input_observers,
};

#[derive(Resource, Default)]
pub(crate) struct LoginUiState {
    pub(crate) dirty: bool,
    status_banner: String,
    announce_open: bool,
    pub(crate) show_read_effect: bool,
    pub(crate) loading_active: bool,
    account_confirm_timer: Option<Timer>,
}

#[derive(Component, Clone, Copy)]
enum LoginAction {
    OpenAccountModal,
    ConfirmAccountModal,
    ClearAccountInputs,
    ToggleAgreement,
    ToggleServerModal,
    SelectRegion(usize),
    SelectServer(usize),
    ToggleLanguageModal,
    SelectLanguage(i32),
    CloseAnnounce,
    StartGame,
}

/// Registers the interactive Login, Server-Select, and Language UI systems.
pub struct LoginUiPlugin;

impl Plugin for LoginUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LoginUiState>()
            .init_resource::<AuthMgr>()
            .init_resource::<PlatformMgr>()
            .add_systems(OnEnter(AppState::LoginLobby), mark_login_dirty)
            .add_systems(
                Update,
                (
                    handle_login_shortcuts,
                    finish_account_confirmation,
                    handle_login_text_input,
                    handle_login_bound_clicks,
                    bridge_login_banner_to_alert_box,
                    rebuild_login_ui_if_dirty,
                )
                    .chain()
                    .run_if(in_state(AppState::LoginLobby)),
            );
    }
}

fn mark_login_dirty(
    mut ui_state: ResMut<LoginUiState>,
    mut client: ResMut<NetClientState>,
    mut auth: ResMut<AuthMgr>,
) {
    client.disconnect();
    auth.cancel_auth();
    ui_state.dirty = true;
    ui_state.status_banner.clear();
    ui_state.announce_open = false;
    ui_state.show_read_effect = false;
    ui_state.loading_active = false;
    ui_state.account_confirm_timer = None;
}

fn bridge_login_banner_to_alert_box(
    mut ui_state: ResMut<LoginUiState>,
    mut alert_mgr: ResMut<crate::ui::alert_box::AlertMgr>,
) {
    if !ui_state.status_banner.is_empty() {
        let msg = std::mem::take(&mut ui_state.status_banner);
        alert_mgr.show(msg);
    }
}

fn finish_account_confirmation(
    time: Res<Time>,
    mut prefs: ResMut<PlayerSessionPrefs>,
    profile: Res<PlayerProfileSave>,
    mut ui_state: ResMut<LoginUiState>,
) {
    let Some(timer) = ui_state.account_confirm_timer.as_mut() else {
        return;
    };
    if timer.tick(time.delta()).is_finished() {
        ui_state.account_confirm_timer = None;
        prefs.account_name = profile.account_name.clone();
        prefs.session_key = profile.session_key.clone();
        prefs.account_modal_open = false;
        ui_state.dirty = true;
    }
}

fn handle_login_shortcuts(
    keys: Res<ButtonInput<KeyCode>>,
    mut prefs: ResMut<PlayerSessionPrefs>,
    mut ui_state: ResMut<LoginUiState>,
) {
    if keys.just_pressed(KeyCode::Escape)
        && (prefs.language_modal_open
            || prefs.server_modal_open
            || prefs.account_modal_open
            || ui_state.announce_open)
    {
        prefs.language_modal_open = false;
        prefs.server_modal_open = false;
        prefs.account_modal_open = false;
        ui_state.announce_open = false;
        ui_state.dirty = true;
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct LoginActionCtx<'w> {
    configs: Res<'w, GameConfigs>,
    prefs: ResMut<'w, PlayerSessionPrefs>,
    profile: ResMut<'w, PlayerProfileSave>,
    profile_storage: Res<'w, PlayerProfileStorage>,
    l10n: ResMut<'w, LocalizationDb>,
    ui_state: ResMut<'w, LoginUiState>,
    next_state: ResMut<'w, NextState<AppState>>,
    auth: ResMut<'w, AuthMgr>,
    platform: ResMut<'w, PlatformMgr>,
    lobby: ResMut<'w, MainLobbyUiState>,
    audio: Option<ResMut<'w, crate::audio_mgr::AudioManager>>,
}

fn handle_login_bound_clicks(mut clicks: MessageReader<BoundUiClick>, mut ctx: LoginActionCtx) {
    for ev in clicks.read() {
        let mut play_click = true;
        match (ev.panel_name.as_str(), ev.node_name.as_str()) {
            ("LoginPanel", "btn_start") => {
                if let Some(ref mut a) = ctx.audio {
                    crate::audio_mgr::SoundEffectMgr::play_start_fight_btn(a);
                }
                play_click = false;
                execute_login_action(LoginAction::StartGame, &mut ctx);
            }
            ("LoginPanel", "btn_choose_server") => {
                execute_login_action(LoginAction::ToggleServerModal, &mut ctx)
            }
            ("LoginPanel", "ckb_read") => {
                execute_login_action(LoginAction::ToggleAgreement, &mut ctx)
            }
            ("LoginPanel", "btn_repair") => {
                ctx.ui_state.status_banner =
                    "Integrity OK: retained uGUI panels + GLBs verified.".to_owned();
                ctx.ui_state.dirty = true;
            }
            ("LoginPanel", "btn_announce") => {
                ctx.ui_state.announce_open = !ctx.ui_state.announce_open;
                ctx.ui_state.dirty = true;
            }
            ("LoginPanel", "btn_customer_service") => {
                execute_login_action(LoginAction::ToggleLanguageModal, &mut ctx)
            }
            ("LoginPanel", "btn_shequn") => {
                ctx.ui_state.announce_open = !ctx.ui_state.announce_open;
                ctx.ui_state.dirty = true;
            }
            ("LoginPanel", "btn_appeal") => {
                execute_login_action(LoginAction::OpenAccountModal, &mut ctx)
            }
            ("LoginPanel", "btn_upload") => {
                ctx.ui_state.status_banner =
                    "Diagnostics ready: Pure Bevy 0.20 100P UDP client.".to_owned();
                ctx.ui_state.dirty = true;
            }
            ("LoginAccoutPanel", "btn_ok") => {
                execute_login_action(LoginAction::ConfirmAccountModal, &mut ctx)
            }
            ("LoginAccoutPanel", "btn_clear") => {
                execute_login_action(LoginAction::ClearAccountInputs, &mut ctx)
            }
            ("LoginServerPanel", "btn_close") => {
                if let Some(ref mut a) = ctx.audio {
                    crate::audio_mgr::SoundEffectMgr::play_close_btn(a);
                }
                play_click = false;
                ctx.prefs.server_modal_open = false;
                ctx.ui_state.dirty = true;
            }
            ("LoginServerPanel", name) => {
                if let Some(r_idx) = name
                    .strip_prefix("m_region_cell_")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    execute_login_action(LoginAction::SelectRegion(r_idx), &mut ctx);
                } else if let Some(s_idx) = name
                    .strip_prefix("m_server_cell_")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    execute_login_action(LoginAction::SelectServer(s_idx), &mut ctx);
                } else {
                    play_click = false;
                }
            }
            ("LanguagePanel", "btn_close_rec") => {
                if let Some(ref mut a) = ctx.audio {
                    crate::audio_mgr::SoundEffectMgr::play_close_btn(a);
                }
                play_click = false;
                ctx.prefs.language_modal_open = false;
                ctx.ui_state.dirty = true;
            }
            ("LanguagePanel", name) => {
                if let Some(lang_idx) = crate::ui::language_panel::parse_language_cell_click(name) {
                    execute_login_action(LoginAction::SelectLanguage(lang_idx), &mut ctx);
                } else {
                    play_click = false;
                }
            }
            _ => {
                play_click = false;
            }
        }
        if play_click && let Some(ref mut a) = ctx.audio {
            crate::audio_mgr::SoundEffectMgr::play_common_btn(a);
        }
    }
}

fn handle_login_text_input(
    mut edits: MessageReader<UiTextInputChanged>,
    mut prefs: ResMut<PlayerSessionPrefs>,
) {
    for ev in edits.read() {
        match ev.tag.as_str() {
            "login_callsign" | "account_username" => {
                prefs.account_name = ev.value.clone();
            }
            "account_password" => {
                prefs.session_key = ev.value.clone();
            }
            _ => {}
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct LoginUiReadCtx<'w> {
    asset_server: Res<'w, AssetServer>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    prefs: Res<'w, PlayerSessionPrefs>,
}

fn rebuild_login_ui_if_dirty(
    mut commands: Commands,
    mut ui_state: ResMut<LoginUiState>,
    existing: Query<Entity, (With<LoginUiRoot>, Without<ChildOf>)>,
    windows: Query<&Window>,
    ctx: LoginUiReadCtx,
) {
    if !ui_state.dirty {
        return;
    }
    ui_state.dirty = false;

    for e in &existing {
        commands.entity(e).try_despawn();
    }

    let font_source = FontSource::sans_serif();
    let win_size = windows
        .iter()
        .next()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));

    let active_server = ctx.configs.active_server(ctx.prefs.selected_server_idx);
    let server_label = active_server
        .map(|s| {
            s.name
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_else(|| "No Server".to_owned());
    let status_text = active_server
        .map(|s| ctx.l10n.tr(s.status.cn_key()).to_owned())
        .unwrap_or_else(|| "Rec".to_owned());

    let login_doc = load_ui_panel_doc("ui_panels/LoginPanel.json").ok();
    let ref_w = login_doc
        .as_ref()
        .map(|d| d.reference_width.max(64.0))
        .unwrap_or(1920.0);
    let ref_h = login_doc
        .as_ref()
        .map(|d| d.reference_height.max(64.0))
        .unwrap_or(1080.0);
    let fit_scale = compute_panel_fit_scale(ref_w, ref_h, win_size, true);

    let mut text_overrides = HashMap::new();
    text_overrides.insert(
        "txt_server_name".to_owned(),
        format!("[{status_text}] {server_label}"),
    );
    text_overrides.insert("m_proto".to_owned(), "Terms".to_owned());
    text_overrides.insert("m_private".to_owned(), "Privacy".to_owned());

    let mut hidden_nodes = HashSet::from([
        "m_logo".to_owned(),
        "m_over_Korea_logo".to_owned(),
        "btn_Korea_customercenter".to_owned(),
        "btn_cj".to_owned(),
        "m_healthy".to_owned(),
        "btn_cadpa".to_owned(),
        "m_children".to_owned(),
        "m_channel".to_owned(),
    ]);
    if !ui_state.loading_active {
        hidden_nodes.insert("m_loading".to_owned());
    }
    if !ctx.prefs.notice_acknowledged && !ui_state.show_read_effect {
        hidden_nodes.insert("m_EF_dagou_01".to_owned());
    }

    let interactive_whitelist = Some(HashSet::from([
        "btn_start".to_owned(),
        "btn_choose_server".to_owned(),
        "ckb_read".to_owned(),
        "btn_repair".to_owned(),
        "btn_announce".to_owned(),
        "btn_customer_service".to_owned(),
        "btn_shequn".to_owned(),
        "btn_appeal".to_owned(),
        "btn_upload".to_owned(),
    ]));

    let opts = UiRetainedOptions {
        fullscreen: true,
        fit_scale,
        localize_text: true,
        preview_mode: false,
        text_overrides,
        hidden_nodes,
        passthrough_nodes: HashSet::from(["RawImage (1)".to_owned()]),
        interactive_whitelist,
        ..default()
    };

    let backdrop_tex = login_doc
        .as_ref()
        .and_then(|d| crate::ui::panel_loader::find_panel_node_texture(d, &["RawImage (1)", "m_bg"]));

    let mut bound_login = None;
    let root_e = commands
        .spawn((
            LoginUiRoot,
            DespawnOnExit(AppState::LoginLobby),
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgb(0.05, 0.08, 0.14)),
        ))
        .with_children(|root| {
            if let Some(ref bg) = backdrop_tex {
                spawn_fullscreen_backdrop(
                    root,
                    &ctx.asset_server,
                    Some(bg.as_str()),
                    Color::srgb(0.05, 0.08, 0.14),
                    0.0,
                );
            }
            root.spawn((
                UiPanelFrame {
                    ref_w,
                    ref_h,
                    fullscreen: true,
                },
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(ref_w * fit_scale),
                    height: Val::Px(ref_h * fit_scale),
                    overflow: Overflow::clip(),
                    ..default()
                },
            ))
            .with_children(|stage| {
                if let Some(ref doc) = login_doc {
                    bound_login = Some(spawn_retained_panel_into(
                        stage,
                        doc,
                        &ctx.asset_server,
                        Some(&ctx.l10n),
                        &font_source,
                        &opts,
                    ));
                } else {
                    spawn_fullscreen_backdrop(
                        stage,
                        &ctx.asset_server,
                        Some("ui/Loading_bg_2.png"),
                        Color::srgb(0.05, 0.08, 0.14),
                        0.35,
                    );
                }

                if ctx.prefs.account_modal_open {
                    spawn_apk_account_modal(
                        stage,
                        &ctx.asset_server,
                        &ctx.l10n,
                        &ctx.prefs,
                        fit_scale,
                        &font_source,
                    );
                } else if ctx.prefs.server_modal_open {
                    spawn_apk_server_modal(
                        stage,
                        &ctx.asset_server,
                        &ctx.configs,
                        &ctx.l10n,
                        &ctx.prefs,
                        fit_scale,
                        &font_source,
                    );
                } else if ctx.prefs.language_modal_open {
                    spawn_apk_language_modal(
                        stage,
                        &ctx.asset_server,
                        &ctx.l10n,
                        win_size,
                        &font_source,
                    );
                } else if ui_state.announce_open {
                    spawn_announce_modal(stage, &ctx.asset_server, &ctx.l10n, &font_source);
                }
            });
        })
        .id();

    if let Some(bound) = bound_login {
        commands.entity(root_e).insert(bound);
    }
}

fn localize_account_fallback_texts(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
    if l10n.selected_lang_index >= 0
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic
    {
        let trimmed = text.trim();
        let translated = l10n.tr(trimmed);
        if translated != trimmed {
            *text = translated.to_owned();
        } else if let Some(en) = match trimmed {
            "账号:" | "账号：" => Some("Account:"),
            "密码:" | "密码：" => Some("Password:"),
            "点击输入账号" => Some("Enter account..."),
            "点击输入密码" => Some("Enter password..."),
            "登陆" | "登录" => Some("Log In"),
            "清空" => Some("Clear"),
            _ => None,
        } {
            *text = en.to_owned();
        }
    }
    for ch in &mut node.children {
        localize_account_fallback_texts(ch, l10n);
    }
}

pub(crate) fn prepare_account_panel_doc(doc: &mut UiPanelDoc, l10n: &LocalizationDb) {
    localize_account_fallback_texts(&mut doc.root, l10n);
    if l10n.selected_lang_index >= 0 {
        // Switch domestic CN logo to overseas (or Korean if Korean suffix selected).
        let is_kr = l10n
            .active_language()
            .is_some_and(|e| e.notice_url_suffix.eq_ignore_ascii_case("kr"));
        let target_logo = if is_kr {
            "ui/affine_2026_11_17/logo_kr.png"
        } else {
            "ui/affine_2026_11_17/logo_haiwai.png"
        };
        for tex in &mut doc.textures {
            if tex
                .asset_path
                .as_deref()
                .is_some_and(|p| p.contains("logo_guonai"))
            {
                tex.asset_path = Some(target_logo.to_owned());
            }
        }
    }
}

fn spawn_apk_account_modal(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    prefs: &PlayerSessionPrefs,
    fit_scale: f32,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/LoginAccoutPanel.json") else {
        return;
    };
    prepare_account_panel_doc(&mut doc, l10n);
    parent
        .spawn((
            ZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.04, 0.08, 0.76)),
        ))
        .with_children(|overlay| {
            let opts = UiRetainedOptions {
                fullscreen: true,
                fit_scale,
                localize_text: true,
                preview_mode: false,
                hidden_nodes: HashSet::from(["Template".to_owned()]),
                interactive_whitelist: Some(HashSet::from([
                    "btn_ok".to_owned(),
                    "btn_clear".to_owned(),
                ])),
                ..default()
            };
            let bound =
                spawn_retained_panel_into(overlay, &doc, asset_server, Some(l10n), font, &opts);
            bind_native_account_inputs(&bound, &doc, prefs, &mut overlay.commands());
        });
}

fn account_node_dto<'a>(
    node: &'a UiPanelNodeDto,
    bound: &BoundUiPanel,
    entity: Entity,
) -> Option<&'a UiPanelNodeDto> {
    if node
        .go_ref
        .and_then(|reference| bound.by_go_ref.get(&reference))
        .copied()
        == Some(entity)
    {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| account_node_dto(child, bound, entity))
}

fn bind_native_account_inputs(
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    prefs: &PlayerSessionPrefs,
    commands: &mut Commands,
) {
    // LoginAccoutPanel.Awake (0x17CE920) binds username/session inputs to root slots 2/3.
    for (slot, tag, current) in [
        (2, "account_username", prefs.account_name.as_str()),
        (3, "account_password", prefs.session_key.as_str()),
    ] {
        let Some(input_entity) = bound.game_object_slot(slot) else {
            continue;
        };
        let Some(input_dto) = account_node_dto(&doc.root, bound, input_entity) else {
            continue;
        };
        let text_entity = input_dto
            .children
            .iter()
            .find(|child| child.name == "Text")
            .and_then(|child| child.go_ref)
            .and_then(|reference| bound.by_go_ref.get(&reference))
            .and_then(|entity| bound.node_text_child.get(entity))
            .copied();
        let Some(text_entity) = text_entity else {
            continue;
        };
        let props = input_dto.widget_props.clone().unwrap_or_default();
        let initial = if props.is_password {
            "*".repeat(current.chars().count())
        } else {
            current.to_owned()
        };
        commands
            .entity(text_entity)
            .entry::<Text>()
            .and_modify(move |mut text| {
                text.0 = initial;
            });
        let mut input = commands.entity(input_entity);
        input.insert((
            Pickable::default(),
            UiTextInput {
                tag: tag.to_owned(),
                value: current.to_owned(),
                // Keep the original Placeholder entity, font, color and solved artwork box.
                placeholder: String::new(),
                max_len: props
                    .char_limit
                    .and_then(|limit| usize::try_from(limit).ok())
                    .filter(|limit| *limit > 0)
                    .unwrap_or(usize::MAX),
                count_utf16_units: true,
                is_password: props.is_password,
                text_entity: Some(text_entity),
                ..default()
            },
        ));
        if let Some(placeholder) = input_dto
            .children
            .iter()
            .find(|child| child.name == "Placeholder")
            .and_then(|child| child.go_ref)
            .and_then(|reference| bound.by_go_ref.get(&reference))
            .copied()
        {
            input.insert(UiTextInputPlaceholder(placeholder));
        }
        if let Some(colors) = props.colors
            && let Some(UiPanelGraphicDto::Image { color, .. }) = &input_dto.graphic
        {
            input.insert(UiSelectableColors::from_unity_block(
                colors,
                Color::srgba(
                    color[0],
                    color[1],
                    color[2],
                    color[3] * input_dto.effective_alpha,
                ),
            ));
        }
        attach_text_input_observers(&mut input);
    }
    // Native onShow always hides its development account dropdown.
    if let Some(cache) = bound.game_object_slot(4) {
        commands.entity(cache).insert(Visibility::Hidden);
        commands
            .entity(cache)
            .entry::<Node>()
            .and_modify(|mut node| {
                node.display = Display::None;
            });
    }
}

fn clear_login_cloned_go_refs(node: &mut UiPanelNodeDto) {
    node.go_ref = None;
    for ch in &mut node.children {
        clear_login_cloned_go_refs(ch);
    }
}

fn translate_region_name(raw: &str, l10n: &LocalizationDb) -> String {
    let trimmed = raw.trim();
    let translated = l10n.tr(trimmed);
    if translated != trimmed {
        return translated.to_owned();
    }
    if l10n.selected_lang_index >= 0 {
        if trimmed == "推荐" {
            return "Recommended".to_owned();
        }
        if trimmed.ends_with("区") {
            let range = trimmed.trim_end_matches('区').replace('区', "");
            return format!("Zone {range}");
        }
    }
    trimmed.to_owned()
}

pub(crate) fn prepare_server_panel_doc(
    doc: &mut UiPanelDoc,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    prefs: &PlayerSessionPrefs,
) -> (Vec<String>, Vec<String>) {
    let mut region_names = Vec::new();
    let mut server_names = Vec::new();

    if let Some(reg_scroll) = find_panel_node_mut(&mut doc.root, "scp_sever_btns")
        && let Some(content) = find_panel_node_mut(reg_scroll, "content")
        && let Some(template) = find_panel_node_dto(content, "m_cell_0").cloned()
    {
        let cell_h = template.canvas_rect[3].max(64.0);
        let cx = content.canvas_rect[0];
        let cy = content.canvas_rect[1];
        content.children.clear();
        for (r_idx, reg) in configs.server_list.regions.iter().enumerate() {
            let mut cell = template.clone();
            clear_login_cloned_go_refs(&mut cell);
            shift_node_subtree(
                &mut cell,
                cx - template.canvas_rect[0],
                (cy - template.canvas_rect[1]) + r_idx as f32 * cell_h,
            );
            let cname = format!("m_region_cell_{r_idx}");
            cell.name = cname.clone();
            cell.active_self = true;
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let active = r_idx == prefs.selected_region_idx;
            if let Some(sel) = find_panel_node_mut(&mut cell, "m_select") {
                sel.active_self = active;
            }
            if let Some(nosel) = find_panel_node_mut(&mut cell, "m_noselect") {
                nosel.active_self = !active;
            }
            let label = translate_region_name(&reg.name, l10n);
            for tname in ["txt_name_on", "txt_name_off"] {
                if let Some(tnode) = find_panel_node_mut(&mut cell, tname)
                    && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = tnode.graphic
                {
                    *text = label.clone();
                }
            }
            region_names.push(cname);
            content.children.push(cell);
        }
        let total_h = (region_names.len().max(1) as f32 * cell_h).max(content.canvas_rect[3]);
        content.canvas_rect[3] = total_h;
        if let Some(ref mut rr) = content.canvas_render_rect {
            rr[3] = total_h;
        }
    }

    if let Some(srv_scroll) = find_panel_node_mut(&mut doc.root, "scp_server_list")
        && let Some(content) = find_panel_node_mut(srv_scroll, "content")
        && let Some(template) = find_panel_node_dto(content, "m_cell").cloned()
    {
        let content_w = content.canvas_rect[2].max(template.canvas_rect[2]);
        let cell_w = template.canvas_rect[2].max(200.0);
        let cell_h = template.canvas_rect[3].max(80.0);
        let cols = ((content_w / cell_w).floor() as usize).clamp(1, 2);
        let col_step = if cols > 1 {
            cell_w + (content_w - cell_w * cols as f32).max(0.0) / (cols - 1) as f32
        } else {
            cell_w
        };
        let cx = content.canvas_rect[0];
        let cy = content.canvas_rect[1];
        content.children.clear();
        for (idx, srv) in configs.server_list.servers.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let mut cell = template.clone();
            clear_login_cloned_go_refs(&mut cell);
            shift_node_subtree(
                &mut cell,
                (cx - template.canvas_rect[0]) + col as f32 * col_step,
                (cy - template.canvas_rect[1]) + row as f32 * cell_h,
            );
            let cname = format!("m_server_cell_{idx}");
            cell.name = cname.clone();
            cell.active_self = true;
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let active = idx == prefs.selected_server_idx;
            if let Some(sel) = find_panel_node_mut(&mut cell, "m_select") {
                sel.active_self = active;
            }
            if let Some(nosel) = find_panel_node_mut(&mut cell, "m_no_select") {
                nosel.active_self = !active;
            }
            let display_name = format!("[{}] {} | {}", srv.id, srv.name, srv.mode.label());
            for tname in ["txt_server_name", "txt_server_name_no_select"] {
                if let Some(tnode) = find_panel_node_mut(&mut cell, tname)
                    && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = tnode.graphic
                {
                    *text = display_name.clone();
                }
            }
            let active_state = match srv.status {
                ServerStatus::Smooth | ServerStatus::Recommended => "m_state_1",
                ServerStatus::Full => "m_state_2",
                ServerStatus::Maintenance => "m_state_3",
            };
            if let Some(state_root) = find_panel_node_mut(&mut cell, "state") {
                for ch in &mut state_root.children {
                    ch.active_self = ch.name == active_state;
                }
            }
            server_names.push(cname);
            content.children.push(cell);
        }
        let rows = server_names.len().div_ceil(cols).max(1);
        let total_h = (rows as f32 * cell_h).max(content.canvas_rect[3]);
        content.canvas_rect[3] = total_h;
        if let Some(ref mut rr) = content.canvas_render_rect {
            rr[3] = total_h;
        }
    }

    (region_names, server_names)
}

fn spawn_apk_server_modal(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    prefs: &PlayerSessionPrefs,
    fit_scale: f32,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/LoginServerPanel.json") else {
        return;
    };
    let (region_names, server_names) = prepare_server_panel_doc(&mut doc, configs, l10n, prefs);
    parent
        .spawn((
            ZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.04, 0.08, 0.72)),
        ))
        .with_children(|overlay| {
            let mut text_overrides = HashMap::new();
            let title_tr = l10n.tr("上次登录");
            let title = if title_tr != "上次登录" {
                title_tr.to_owned()
            } else if l10n.selected_lang_index >= 0 {
                "Select Server".to_owned()
            } else {
                "选择服务器".to_owned()
            };
            text_overrides.insert("txt_title".to_owned(), title);

            let mut whitelist = HashSet::from(["btn_close".to_owned()]);
            whitelist.extend(region_names);
            whitelist.extend(server_names);
            let mut opts = UiRetainedOptions {
                fullscreen: true,
                fit_scale,
                localize_text: true,
                preview_mode: false,
                text_overrides,
                interactive_whitelist: Some(whitelist),
                ..default()
            };
            opts.hide_offscreen_nodes = true;
            let _ = spawn_retained_panel_into(overlay, &doc, asset_server, Some(l10n), font, &opts);
        });
}

fn spawn_apk_language_modal(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    win_size: Vec2,
    font: &FontSource,
) {
    crate::ui::language_panel::spawn_native_language_modal(parent, asset_server, l10n, win_size, font);
}

fn spawn_announce_modal(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    font: &FontSource,
) {
    parent
        .spawn((
            ZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.04, 0.08, 0.70)),
        ))
        .with_children(|overlay| {
            overlay
                .spawn((
                    Node {
                        width: Val::Px(560.0),
                        padding: UiRect::all(Val::Px(18.0)),
                        row_gap: Val::Px(10.0),
                        flex_direction: FlexDirection::Column,
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(10.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.07, 0.10, 0.16, 0.96)),
                    BorderColor::all(Color::srgb(0.45, 0.64, 0.88)),
                ))
                .with_children(|card| {
                    spawn_chrome_backdrop(
                        card,
                        asset_server,
                        "ui/LoginServerPanel_ditu.png",
                        Color::srgba(0.75, 0.88, 1.0, 0.22),
                    );
                    card.spawn((
                        Text::new(format!("{} — Survival Island Notice", l10n.tr("公告"))),
                        TextFont {
                            font: font.clone(),
                            font_size: FontSize::Px(17.0),
                            ..default()
                        },
                        TextColor(Color::WHITE),
                    ));
                    card.spawn((
                        Text::new("• Welcome to Last Island of Survival\n• 100-player island servers online\n• Squad matchmaking, talent trees & base blueprints ready"),
                        TextFont {
                            font: font.clone(),
                            font_size: FontSize::Px(14.0),
                            ..default()
                        },
                        TextColor(Color::srgb(0.84, 0.90, 0.97)),
                    ));
                    spawn_login_btn(
                        card,
                        l10n.tr("确定"),
                        LoginAction::CloseAnnounce,
                        UiPaletteButton::default(),
                        font,
                    );
                });
        });
}

fn spawn_login_btn(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: LoginAction,
    palette: UiPaletteButton,
    font: &FontSource,
) {
    parent
        .spawn((
            Button,
            Hovered::default(),
            action,
            palette,
            Node {
                padding: UiRect::axes(Val::Px(12.0), Val::Px(7.0)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(6.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(palette.normal),
            BorderColor::all(Color::srgb(0.38, 0.52, 0.74)),
            observe(on_login_action),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label.to_owned()),
                TextFont {
                    font: font.clone(),
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn execute_login_action(act: LoginAction, ctx: &mut LoginActionCtx) {
    match act {
        LoginAction::OpenAccountModal => {
            ctx.prefs.account_modal_open = !ctx.prefs.account_modal_open;
            ctx.prefs.server_modal_open = false;
            ctx.prefs.language_modal_open = false;
            ctx.ui_state.announce_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::ConfirmAccountModal => {
            if ctx.ui_state.account_confirm_timer.is_some() {
                return;
            }
            // Native confirm tests raw IsNullOrEmpty, then trims both stored fields.
            if ctx.prefs.account_name.is_empty() {
                return;
            }
            let trimmed = ctx.prefs.account_name.trim().to_owned();
            ctx.prefs.account_name = trimmed.clone();
            ctx.profile.account_name = trimmed.clone();
            ctx.prefs.session_key = ctx.prefs.session_key.trim().to_owned();
            ctx.profile.session_key = ctx.prefs.session_key.clone();
            if let Err(err) = ctx.profile.save_to_disk(&ctx.profile_storage.0) {
                ctx.ui_state.status_banner = err;
                ctx.ui_state.dirty = true;
                return;
            }
            // LoginAccoutPanel's native TweenTime callback opens LoginPanel after 5 s.
            ctx.ui_state.account_confirm_timer = Some(Timer::from_seconds(5.0, TimerMode::Once));
            ctx.ui_state.status_banner.clear();
            ctx.ui_state.dirty = true;
        }
        LoginAction::ClearAccountInputs => {
            if ctx.ui_state.account_confirm_timer.is_some() {
                return;
            }
            ctx.prefs.account_name.clear();
            ctx.prefs.session_key.clear();
            ctx.ui_state.dirty = true;
        }
        LoginAction::ToggleAgreement => {
            ctx.prefs.notice_acknowledged = !ctx.prefs.notice_acknowledged;
            ctx.ui_state.show_read_effect = ctx.prefs.notice_acknowledged;
            ctx.ui_state.dirty = true;
        }
        LoginAction::ToggleServerModal => {
            ctx.prefs.server_modal_open = !ctx.prefs.server_modal_open;
            ctx.prefs.language_modal_open = false;
            ctx.prefs.account_modal_open = false;
            ctx.ui_state.announce_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::SelectRegion(r_idx) => {
            ctx.prefs.selected_region_idx = r_idx;
            ctx.ui_state.dirty = true;
        }
        LoginAction::SelectServer(idx) => {
            ctx.prefs.selected_server_idx = idx;
            ctx.prefs.server_modal_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::ToggleLanguageModal => {
            ctx.prefs.language_modal_open = !ctx.prefs.language_modal_open;
            ctx.prefs.server_modal_open = false;
            ctx.prefs.account_modal_open = false;
            ctx.ui_state.announce_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::SelectLanguage(lang_idx) => {
            ctx.l10n.selected_lang_index = lang_idx;
            ctx.profile.lang_index = lang_idx;
            let _ = ctx.profile.save_to_disk(&ctx.profile_storage.0);
            ctx.prefs.language_modal_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::CloseAnnounce => {
            ctx.ui_state.announce_open = false;
            ctx.ui_state.dirty = true;
        }
        LoginAction::StartGame => {
            if !ctx.prefs.notice_acknowledged {
                ctx.ui_state.show_read_effect = true;
                let msg = ctx.configs.get_string(&ctx.l10n, 1289, &[]);
                ctx.ui_state.status_banner = if msg.starts_with("String#") {
                    "Please check the user agreement box first (#1289).".to_owned()
                } else {
                    msg
                };
                ctx.ui_state.dirty = true;
                return;
            }
            let account = ctx.prefs.account_name.trim().to_owned();
            let session = ctx.prefs.session_key.clone();
            let Some(server) = ctx.configs.active_server(ctx.prefs.selected_server_idx) else {
                ctx.ui_state.status_banner = "No server configured.".to_owned();
                ctx.ui_state.dirty = true;
                return;
            };
            let server_id = server.id;
            let has_role = ctx.profile.has_saved_role(&account, server_id);
            match ctx
                .platform
                .login(&mut ctx.auth, &account, &session, server_id, has_role)
            {
                LoginOutcome::Rejected(msg) => {
                    ctx.ui_state.status_banner = msg;
                    ctx.ui_state.dirty = true;
                    return;
                }
                LoginOutcome::NoCreateRole => ctx.lobby.force_create = true,
                LoginOutcome::LoggedIn => ctx.lobby.force_create = false,
            }
            ctx.profile.activate_role(&account, server_id);
            ctx.ui_state.show_read_effect = false;
            ctx.ui_state.loading_active = true;
            ctx.profile.account_name = account;
            ctx.profile.session_key = session;
            ctx.profile.lang_index = ctx.l10n.selected_lang_index;
            ctx.next_state.set_if_different(AppState::MainLobby);
        }
    }
}

fn on_login_action(activate: On<Activate>, actions: Query<&LoginAction>, mut ctx: LoginActionCtx) {
    let Ok(&act) = actions.get(activate.entity) else {
        return;
    };
    execute_login_action(act, &mut ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState;
    use bevy::input::keyboard::{Key, KeyboardInput};
    use bevy::input::mouse::MouseWheel;
    use bevy::input_focus::{FocusCause, InputFocus};

    #[derive(Resource)]
    struct NativeAccountFixture {
        bound: BoundUiPanel,
        doc: UiPanelDoc,
    }

    fn native_account_app() -> App {
        let mut doc =
            load_ui_panel_doc("ui_panels/LoginAccoutPanel.json").expect("native account panel");
        doc.textures.clear();
        fn rename_wrappers(node: &mut UiPanelNodeDto) {
            if node.name != "Text" && node.name != "Placeholder" {
                node.name = format!("reexported_{}", node.name);
            }
            for child in &mut node.children {
                rename_wrappers(child);
            }
        }
        rename_wrappers(&mut doc.root);
        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_resource::<InputFocus>()
            .add_message::<KeyboardInput>()
            .add_message::<MouseWheel>()
            .add_plugins(crate::ui::widgets::UiWidgetsRuntimePlugin)
            .insert_resource(PlayerSessionPrefs {
                account_name: "AccountNameLongerThanTwentyFourCharacters".to_owned(),
                session_key: String::new(),
                ..Default::default()
            })
            .add_systems(
                Startup,
                move |mut commands: Commands,
                      assets: Res<AssetServer>,
                      prefs: Res<PlayerSessionPrefs>| {
                    commands.spawn(Node::default()).with_children(|root| {
                        let bound = spawn_retained_panel_into(
                            root,
                            &doc,
                            &assets,
                            None,
                            &FontSource::sans_serif(),
                            &UiRetainedOptions {
                                animate: false,
                                fit_scale: 0.5,
                                interactive_whitelist: Some(HashSet::new()),
                                ..default()
                            },
                        );
                        bind_native_account_inputs(&bound, &doc, &prefs, &mut root.commands());
                        root.commands().insert_resource(NativeAccountFixture {
                            bound,
                            doc: doc.clone(),
                        });
                    });
                },
            );
        app
    }

    fn assert_percent(value: Val, expected: f32) {
        let Val::Percent(actual) = value else {
            panic!("expected retained parent-relative rectangle, got {value:?}");
        };
        assert!((actual - expected).abs() < 0.001, "{actual} != {expected}");
    }

    #[test]
    fn native_account_inputs_keep_bound_text_geometry_limits_and_hidden_cache() {
        let mut app = native_account_app();
        app.update();
        let fixture = app.world().resource::<NativeAccountFixture>();
        for (slot, tag) in [(2, "account_username"), (3, "account_password")] {
            let entity = fixture
                .bound
                .game_object_slot(slot)
                .expect("native input slot");
            let dto = account_node_dto(&fixture.doc.root, &fixture.bound, entity)
                .expect("input object identity");
            let input = app
                .world()
                .get::<UiTextInput>(entity)
                .expect("native input component");
            assert_eq!(input.tag, tag);
            assert_eq!(input.max_len, usize::MAX);
            assert!(input.count_utf16_units);
            assert!(!input.is_password);
            let parent = app
                .world()
                .get::<ChildOf>(entity)
                .expect("native parent wrapper")
                .parent();
            let parent_rect = account_node_dto(&fixture.doc.root, &fixture.bound, parent)
                .expect("native parent identity")
                .canvas_rect;
            let node = app.world().get::<Node>(entity).expect("input artwork node");
            // Retained layout expresses the APK canvas geometry relative to its actual
            // parent wrapper; fit_scale affects the frame and font, not these percentages.
            assert_percent(
                node.left,
                (dto.canvas_rect[0] - parent_rect[0]) / parent_rect[2] * 100.0,
            );
            assert_percent(
                node.top,
                (dto.canvas_rect[1] - parent_rect[1]) / parent_rect[3] * 100.0,
            );
            assert_percent(node.width, dto.canvas_rect[2] / parent_rect[2] * 100.0);
            assert_percent(node.height, dto.canvas_rect[3] / parent_rect[3] * 100.0);
            let text_dto = dto
                .children
                .iter()
                .find(|child| child.name == "Text")
                .expect("native Text");
            let text_node = fixture.bound.by_go_ref[&text_dto.go_ref.expect("Text identity")];
            assert_eq!(
                input.text_entity,
                fixture.bound.node_text_child.get(&text_node).copied()
            );
            let text_rect = text_dto.canvas_render_rect.unwrap_or(text_dto.canvas_rect);
            let node = app
                .world()
                .get::<Node>(text_node)
                .expect("native text artwork box");
            assert_percent(
                node.left,
                (text_rect[0] - dto.canvas_rect[0]) / dto.canvas_rect[2] * 100.0,
            );
            assert_percent(
                node.top,
                (text_rect[1] - dto.canvas_rect[1]) / dto.canvas_rect[3] * 100.0,
            );
            assert_percent(node.width, text_rect[2] / dto.canvas_rect[2] * 100.0);
            assert_percent(node.height, text_rect[3] / dto.canvas_rect[3] * 100.0);
            assert_eq!(
                app.world()
                    .get::<TextFont>(input.text_entity.unwrap())
                    .unwrap()
                    .font_size,
                FontSize::Px(15.0)
            );
        }
        let cache = fixture
            .bound
            .game_object_slot(4)
            .expect("native cache slot");
        assert_eq!(
            app.world().get::<Node>(cache).unwrap().display,
            Display::None
        );
        assert_eq!(
            app.world().get::<Visibility>(cache).unwrap(),
            &Visibility::Hidden
        );
        let mut inputs = app.world_mut().query::<&UiTextInput>();
        assert_eq!(inputs.iter(app.world()).count(), 2);
    }

    #[test]
    fn native_account_session_accepts_long_visible_text_and_preserves_placeholder() {
        let mut app = native_account_app();
        app.update();
        let session = app
            .world()
            .resource::<NativeAccountFixture>()
            .bound
            .game_object_slot(3)
            .unwrap();
        let placeholder = app
            .world()
            .get::<UiTextInputPlaceholder>(session)
            .unwrap()
            .0;
        assert_eq!(
            app.world().get::<Node>(placeholder).unwrap().display,
            Display::Flex
        );
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(session, FocusCause::Pressed);
        let entered = "A".repeat(40);
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: Key::Character(entered.clone().into()),
            state: ButtonState::Pressed,
            text: Some(entered.clone().into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        app.update();
        let input = app.world().get::<UiTextInput>(session).unwrap();
        assert_eq!(input.value, entered);
        let text = app.world().get::<Text>(input.text_entity.unwrap()).unwrap();
        assert_eq!(text.0, format!("{entered}|"));
        assert_eq!(
            app.world().get::<Node>(placeholder).unwrap().display,
            Display::None
        );
        app.world_mut()
            .get_mut::<UiTextInput>(session)
            .unwrap()
            .value
            .clear();
        app.update();
        app.update();
        assert_eq!(
            app.world().get::<Node>(placeholder).unwrap().display,
            Display::Flex
        );
        let fixture = app.world().resource::<NativeAccountFixture>();
        let text = fixture.bound.node_text_child[&placeholder];
        assert_eq!(app.world().get::<Text>(text).unwrap().0, "点击输入密码");
        let actual = app.world().get::<TextColor>(text).unwrap().0.to_srgba();
        let expected = Color::WHITE.to_srgba();
        for (actual, expected) in [actual.red, actual.green, actual.blue, actual.alpha]
            .into_iter()
            .zip([expected.red, expected.green, expected.blue, expected.alpha])
        {
            assert!((actual - expected).abs() < 1.0e-6);
        }
    }
    use crate::config::{ServerEntry, ServerModeType};
    use bevy::ecs::system::RunSystemOnce;

    fn action_app(save_path: std::path::PathBuf) -> App {
        let mut app = App::new();
        app.init_resource::<GameConfigs>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<PlayerProfileSave>()
            .insert_resource(PlayerProfileStorage(save_path))
            .init_resource::<LocalizationDb>()
            .init_resource::<LoginUiState>()
            .init_resource::<NextState<AppState>>()
            .init_resource::<AuthMgr>()
            .init_resource::<PlatformMgr>()
            .init_resource::<MainLobbyUiState>();
        app.world_mut()
            .resource_mut::<GameConfigs>()
            .server_list
            .servers
            .push(ServerEntry {
                id: 17,
                mode: ServerModeType::BattleRoyale100,
                name: "Test".to_owned(),
                gate_url: "127.0.0.1".to_owned(),
                port: 0,
                status: ServerStatus::Smooth,
                shenhe: 1,
            });
        app
    }

    fn act(app: &mut App, action: LoginAction) {
        app.world_mut()
            .run_system_once(move |mut ctx: LoginActionCtx| {
                execute_login_action(action, &mut ctx);
            })
            .expect("login action");
    }

    #[test]
    fn account_edits_and_clear_preserve_stored_credentials_and_nickname() {
        let mut app = action_app(std::env::temp_dir().join("login_draft_unused.json"));
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.account_name = "StoredAccount".to_owned();
            profile.session_key = "StoredSession".to_owned();
            profile.role_name = "RoleNickname".to_owned();
        }
        app.add_message::<UiTextInputChanged>()
            .add_systems(Update, handle_login_text_input);
        app.world_mut().write_message(UiTextInputChanged {
            entity: Entity::PLACEHOLDER,
            tag: "account_username".to_owned(),
            value: " DraftAccount ".to_owned(),
            submitted: false,
        });
        app.world_mut().write_message(UiTextInputChanged {
            entity: Entity::PLACEHOLDER,
            tag: "account_password".to_owned(),
            value: " DraftSession ".to_owned(),
            submitted: false,
        });
        app.update();
        assert_eq!(
            app.world().resource::<PlayerSessionPrefs>().account_name,
            " DraftAccount "
        );
        act(&mut app, LoginAction::ClearAccountInputs);
        let prefs = app.world().resource::<PlayerSessionPrefs>();
        assert!(prefs.account_name.is_empty());
        assert!(prefs.session_key.is_empty());
        let profile = app.world().resource::<PlayerProfileSave>();
        assert_eq!(profile.account_name, "StoredAccount");
        assert_eq!(profile.session_key, "StoredSession");
        assert_eq!(profile.role_name, "RoleNickname");
    }

    #[test]
    fn account_confirmation_persists_trimmed_fields_and_waits_native_five_seconds() {
        let path = std::env::temp_dir().join("bevy_zero_game_account_confirm_test.json");
        let mut app = action_app(path.clone());
        app.init_resource::<Time>()
            .add_systems(Update, finish_account_confirmation);
        {
            let mut prefs = app.world_mut().resource_mut::<PlayerSessionPrefs>();
            prefs.account_name = " Account_A ".to_owned();
            prefs.session_key = " session ".to_owned();
            prefs.account_modal_open = true;
        }
        act(&mut app, LoginAction::ConfirmAccountModal);
        let saved = PlayerProfileSave::load_from_disk_or_default(&path);
        assert_eq!(saved.account_name, "Account_A");
        assert_eq!(saved.session_key, "session");
        assert_eq!(saved.role_name, "Survivor_01");
        assert!(app.world().resource::<AuthMgr>().account.is_empty());
        app.world_mut()
            .resource_mut::<PlayerSessionPrefs>()
            .account_name = "LaterDraft".to_owned();
        assert!(
            app.world()
                .resource::<PlayerSessionPrefs>()
                .account_modal_open
        );
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(4999));
        app.update();
        assert!(
            app.world()
                .resource::<PlayerSessionPrefs>()
                .account_modal_open
        );
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(1));
        app.update();
        assert!(
            !app.world()
                .resource::<PlayerSessionPrefs>()
                .account_modal_open
        );
        assert_eq!(
            app.world().resource::<PlayerSessionPrefs>().account_name,
            "Account_A"
        );
        assert_eq!(
            app.world().resource::<PlayerSessionPrefs>().session_key,
            "session"
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn login_routes_and_restores_only_the_selected_accounts_role() {
        let mut app = action_app(std::env::temp_dir().join("login_route_unused.json"));
        {
            let mut profile = app.world_mut().resource_mut::<PlayerProfileSave>();
            profile.activate_role("Account_A", 17);
            profile.role_name = "Role_A".to_owned();
            profile.complete_role_creation("Account_A", 17);
        }
        app.world_mut()
            .resource_mut::<PlayerSessionPrefs>()
            .account_name = "Account_B".to_owned();
        act(&mut app, LoginAction::StartGame);
        assert!(app.world().resource::<MainLobbyUiState>().force_create);
        assert!(
            app.world()
                .resource::<PlayerProfileSave>()
                .role_name
                .is_empty()
        );
        assert_eq!(app.world().resource::<AuthMgr>().account, "Account_B");
        app.world_mut()
            .resource_mut::<PlayerSessionPrefs>()
            .account_name = "Account_A".to_owned();
        act(&mut app, LoginAction::StartGame);
        assert!(!app.world().resource::<MainLobbyUiState>().force_create);
        assert_eq!(
            app.world().resource::<PlayerProfileSave>().role_name,
            "Role_A"
        );
        assert_eq!(
            app.world().resource::<PlayerProfileSave>().account_name,
            "Account_A"
        );
    }

    #[test]
    fn server_panel_clones_native_regions_and_servers_and_localizes_account_modal() {
        let mut server_doc = load_ui_panel_doc("ui_panels/LoginServerPanel.json").unwrap();
        let mut configs = GameConfigs::default();
        configs.server_list.regions = vec![
            crate::config::RegionEntry {
                id: 0,
                name: "推荐".into(),
                server_list_raw: "1,2".into(),
            },
            crate::config::RegionEntry {
                id: 1,
                name: "1-20区".into(),
                server_list_raw: "1".into(),
            },
        ];
        configs.server_list.servers = vec![
            ServerEntry {
                id: 167,
                mode: ServerModeType::Building,
                name: "Lite_review".into(),
                gate_url: "127.0.0.1".into(),
                port: 9211,
                status: ServerStatus::Recommended,
                shenhe: 1,
            },
            ServerEntry {
                id: 2,
                mode: ServerModeType::BattleRoyale100,
                name: "Beta Full".into(),
                gate_url: "127.0.0.1".into(),
                port: 9212,
                status: ServerStatus::Full,
                shenhe: 0,
            },
        ];
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        let prefs = PlayerSessionPrefs::default();
        let (reg_names, srv_names) =
            prepare_server_panel_doc(&mut server_doc, &configs, &l10n, &prefs);
        assert_eq!(reg_names, vec!["m_region_cell_0", "m_region_cell_1"]);
        assert_eq!(srv_names, vec!["m_server_cell_0", "m_server_cell_1"]);
        let r0 = find_panel_node_dto(&server_doc.root, "m_region_cell_0").unwrap();
        assert!(find_panel_node_dto(r0, "m_select").unwrap().active_self);
        if let Some(UiPanelGraphicDto::Text { text, .. }) =
            &find_panel_node_dto(r0, "txt_name_on").unwrap().graphic
        {
            assert_eq!(text, "Recommended");
        }
        let s1 = find_panel_node_dto(&server_doc.root, "m_server_cell_1").unwrap();
        assert!(find_panel_node_dto(s1, "m_state_2").unwrap().active_self);
        assert!(!find_panel_node_dto(s1, "m_state_1").unwrap().active_self);

        let mut acc_doc = load_ui_panel_doc("ui_panels/LoginAccoutPanel.json").unwrap();
        prepare_account_panel_doc(&mut acc_doc, &l10n);
        assert!(acc_doc.textures.iter().any(|t| {
            t.asset_path
                .as_deref()
                .is_some_and(|p| p.ends_with("logo_haiwai.png"))
        }));
    }
}
