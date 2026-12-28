//! Native Unity global alert & dialog overlays (`SC.UI.AlertBox` + `AlertMgr`,
//! `SC.UI.AlertBoxTwo` + `AlertBoxTwoMgr`, and `SC.UI.MessageBoxPanel`).

use std::collections::{HashSet, VecDeque};

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui::UiTransform;

use crate::boss_vehicles::CoastalFreighterState;
use crate::config::{GameConfigs, LocalizationDb, resolve_ui_icon_path};
use crate::net::transport::NetClientState;
use crate::states::AppState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelFrame, UiPanelGraphicDto, UiPanelNodeDto,
    UiRetainedOptions, UiTextureDto, compute_panel_canvas_metrics, find_panel_node_mut,
    load_ui_panel_doc, spawn_retained_panel_into,
};
use crate::world_physics::EnemyKind;

const MAX_QUEUED_ALERTS: usize = 10;

/// Single queued entry mirrored from IL2CPP `AlertInfo`.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AlertInfo {
    pub text: String,
    pub alert_type: i32,
    pub str_id: i32,
}

#[derive(Debug, Clone)]
struct ActiveAlert {
    info: AlertInfo,
    elapsed: f32,
    duration: f32,
}

/// Global transient toast queue mirrored from APK `AlertMgr` (`SC.UI.AlertBox`).
#[derive(Resource, Default, Debug)]
pub struct AlertMgr {
    queue: VecDeque<AlertInfo>,
    active: Option<ActiveAlert>,
    cur_key: i32,
    dirty: bool,
}

#[allow(dead_code)]
impl AlertMgr {
    /// Enqueues a transient `AlertBox` message with default `type = 1`.
    pub fn show(&mut self, tip: impl Into<String>) {
        self.show_typed(tip, 1);
    }

    /// Enqueues a transient `AlertBox` message with an explicit Unity alert `type`.
    pub fn show_typed(&mut self, tip: impl Into<String>, alert_type: i32) {
        self.push_info(AlertInfo {
            text: tip.into(),
            alert_type,
            str_id: 0,
        });
    }

    /// Shows a localized `cfg.Strings` ID once while the same `cur_key` is active.
    pub fn show_str_id(
        &mut self,
        configs: &GameConfigs,
        l10n: &LocalizationDb,
        str_id: i32,
        args: &[&str],
    ) {
        if self.cur_key == str_id && self.active.is_some() {
            return;
        }
        self.force_show_str_id(configs, l10n, str_id, args);
    }

    /// Forces showing a localized `cfg.Strings` ID even if `cur_key` matches.
    pub fn force_show_str_id(
        &mut self,
        configs: &GameConfigs,
        l10n: &LocalizationDb,
        str_id: i32,
        args: &[&str],
    ) {
        let text = configs.get_string(l10n, str_id, args);
        if text.trim().is_empty() {
            return;
        }
        self.cur_key = str_id;
        self.push_info(AlertInfo {
            text,
            alert_type: 1,
            str_id,
        });
    }

    /// Mirrors Unity `AlertMgr.SpaceTime` (`count * -0.1 + 1.1`).
    pub fn space_time(&self) -> f32 {
        (self.queue.len() as f32 * -0.1 + 1.1).clamp(0.45, 1.1)
    }

    /// Dismisses the active toast and advances immediately to the next queued entry.
    pub fn dismiss_current(&mut self) {
        self.cur_key = 0;
        if let Some(next) = self.queue.pop_front() {
            let duration = self.display_duration_for_next();
            self.cur_key = next.str_id;
            self.active = Some(ActiveAlert {
                info: next,
                elapsed: 0.0,
                duration,
            });
        } else {
            self.active = None;
        }
        self.dirty = true;
    }

    /// Clears the active toast and all pending queued messages.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.cur_key = 0;
        if self.active.is_some() {
            self.active = None;
            self.dirty = true;
        }
    }

    /// Returns the currently displayed `AlertBox` text, if any.
    pub fn active_text(&self) -> Option<&str> {
        self.active.as_ref().map(|a| a.info.text.as_str())
    }

    /// Returns the number of queued entries waiting behind the active alert.
    pub fn queued_len(&self) -> usize {
        self.queue.len()
    }

    fn display_duration_for_next(&self) -> f32 {
        if self.queue.is_empty() {
            2.4
        } else {
            (self.space_time() + 0.5).clamp(0.7, 1.6)
        }
    }

    fn push_info(&mut self, info: AlertInfo) {
        if info.text.trim().is_empty() {
            return;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|cur| cur.info.text == info.text)
        {
            if let Some(cur) = self.active.as_mut() {
                cur.elapsed = 0.0;
            }
            return;
        }
        if let Some(last) = self.queue.back()
            && last.text == info.text
        {
            return;
        }
        if self.queue.len() >= MAX_QUEUED_ALERTS {
            self.queue.pop_front();
        }
        self.queue.push_back(info);
        if self.active.is_none()
            && let Some(first) = self.queue.pop_front()
        {
            self.cur_key = first.str_id;
            self.active = Some(ActiveAlert {
                info: first,
                elapsed: 0.0,
                duration: 2.4,
            });
            self.dirty = true;
        }
    }
}

/// Single queued entry mirrored from IL2CPP `AlertTwoInfo`.
#[derive(Debug, Clone)]
pub struct AlertTwoInfo {
    pub tip: String,
    pub time_secs: i32,
    pub icon_path: String,
    pub kind: i32,
}

#[derive(Debug, Clone)]
struct ActiveAlertTwo {
    template: String,
    remaining_secs: i32,
    tick_accum: f32,
    elapsed: f32,
    total_secs: f32,
    icon_path: String,
    kind: i32,
}

/// Global world/countdown banner queue mirrored from APK `AlertBoxTwoMgr` +
/// `cfg.ImageAndTextReminderCfg.json` (`SC.UI.AlertBoxTwo`).
#[derive(Resource, Default, Debug)]
pub struct AlertBoxTwoMgr {
    queue: VecDeque<AlertTwoInfo>,
    active: Option<ActiveAlertTwo>,
    dirty: bool,
    text_dirty: bool,
}

impl AlertBoxTwoMgr {
    /// Enqueues a rich icon banner for `time_secs` seconds.
    pub fn show(
        &mut self,
        tip: impl Into<String>,
        time_secs: i32,
        icon_path: impl Into<String>,
        kind: i32,
    ) {
        let tip = tip.into();
        if tip.trim().is_empty() {
            return;
        }
        let time_secs = time_secs.max(2);
        let icon_path = icon_path.into();
        if self.queue.len() >= MAX_QUEUED_ALERTS {
            self.queue.pop_front();
        }
        self.queue.push_back(AlertTwoInfo {
            tip,
            time_secs,
            icon_path,
            kind,
        });
        if self.active.is_none() {
            self.promote_next();
        }
    }

    /// Shows an `ImageAndTextReminderCfg` entry localized for the active language.
    pub fn show_reminder(
        &mut self,
        configs: &GameConfigs,
        l10n: &LocalizationDb,
        reminder_id: i32,
        args: &[&str],
    ) {
        let Some(cfg) = configs.image_and_text_reminder(reminder_id) else {
            return;
        };
        let mut template = localize_reminder_content(reminder_id, &cfg.content, l10n);
        if cfg.kind == 0 {
            let sub = args.first().copied().unwrap_or("the drop zone");
            template = template.replace("{0}", sub);
        }
        let icon_path = resolve_ui_icon_path(&cfg.icon).unwrap_or_default();
        self.show(template, cfg.time.max(2), icon_path, cfg.kind);
    }

    /// Formats the active banner text (`{0}` substituted with countdown seconds when `kind == 1`).
    pub fn formatted_active_text(&self) -> Option<String> {
        let active = self.active.as_ref()?;
        if active.kind == 1 {
            Some(
                active
                    .template
                    .replace("{0}", &active.remaining_secs.max(0).to_string()),
            )
        } else {
            Some(active.template.clone())
        }
    }

    /// Dismisses the current banner and advances to the next queued item.
    pub fn dismiss_current(&mut self) {
        self.active = None;
        if !self.promote_next() {
            self.dirty = true;
        }
    }

    /// Clears active and queued `AlertBoxTwo` banners.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.text_dirty = false;
        if self.active.is_some() {
            self.active = None;
            self.dirty = true;
        }
    }

    fn promote_next(&mut self) -> bool {
        let Some(next) = self.queue.pop_front() else {
            return false;
        };
        let total = next.time_secs.max(2) as f32;
        self.active = Some(ActiveAlertTwo {
            template: next.tip,
            remaining_secs: next.time_secs.max(1),
            tick_accum: 0.0,
            elapsed: 0.0,
            total_secs: total,
            icon_path: next.icon_path,
            kind: next.kind,
        });
        self.dirty = true;
        self.text_dirty = false;
        true
    }
}

/// Emitted whenever the user confirms or dismisses `MessageBoxPanel`.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct MessageBoxResult {
    pub tag: String,
    pub confirmed: bool,
}

/// Global modal confirmation dialog state mirrored from `SC.UI.MessageBoxPanel`.
#[derive(Resource, Default, Debug)]
pub struct MessageBoxState {
    pub open: bool,
    pub title: String,
    pub message: String,
    pub single_confirm: bool,
    pub show_close: bool,
    pub tag: String,
    elapsed: f32,
    dirty: bool,
}

#[allow(dead_code)]
impl MessageBoxState {
    /// Opens a single-button acknowledgement dialog (`btn_confirm`).
    pub fn show_confirm(
        &mut self,
        title: impl Into<String>,
        msg: impl Into<String>,
        tag: impl Into<String>,
    ) {
        self.open = true;
        self.title = title.into();
        self.message = msg.into();
        self.single_confirm = true;
        self.show_close = true;
        self.tag = tag.into();
        self.elapsed = 0.0;
        self.dirty = true;
    }

    /// Opens a two-button decision dialog (`btn_ok` + `btn_back`).
    pub fn show_yes_no(
        &mut self,
        title: impl Into<String>,
        msg: impl Into<String>,
        tag: impl Into<String>,
    ) {
        self.open = true;
        self.title = title.into();
        self.message = msg.into();
        self.single_confirm = false;
        self.show_close = true;
        self.tag = tag.into();
        self.elapsed = 0.0;
        self.dirty = true;
    }

    /// Closes the modal dialog cleanly without emitting a confirmation result.
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.dirty = true;
        }
    }
}

#[derive(Component)]
struct AlertBoxOverlayRoot;

#[derive(Component)]
struct AlertBoxTwoOverlayRoot;

#[derive(Component)]
struct MessageBoxOverlayRoot;

#[derive(Component)]
enum AlertScaleTarget {
    Alert,
    AlertTwo,
    MessageBox,
}

#[derive(Resource, Default)]
struct WorldAlertTracker {
    was_in_game: bool,
    prev_heli_alive: bool,
    announced_freighter: bool,
}

/// Registers native `AlertBox`, `AlertBoxTwo`, and `MessageBoxPanel` overlays globally.
pub struct AlertBoxPlugin;

impl Plugin for AlertBoxPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AlertMgr>()
            .init_resource::<AlertBoxTwoMgr>()
            .init_resource::<MessageBoxState>()
            .init_resource::<WorldAlertTracker>()
            .add_message::<MessageBoxResult>();
        add_message_box_key_system(app);
        app.add_systems(
                Update,
                (
                    announce_world_events_via_alert_box_two,
                    handle_alert_and_message_box_clicks,
                    tick_alert_managers,
                    sync_alert_box_ui,
                    sync_alert_box_two_ui,
                    sync_message_box_ui,
                )
                    .chain(),
            );
    }
}

/// The confirm box answers its keys before any screen under it reads them.
pub(crate) fn add_message_box_key_system(app: &mut App) {
    app.add_message::<MessageBoxResult>().add_systems(
        PreUpdate,
        answer_message_box_with_keys
            .after(bevy::input::InputSystems)
            .after(crate::smoke_scenario::ScenarioInput)
            .before(crate::settings::sample_actions)
            .before(crate::ported::runtime::PortedSystems),
    );
}

fn localize_reminder_content(reminder_id: i32, raw: &str, l10n: &LocalizationDb) -> String {
    if l10n.selected_lang_index < 0 {
        return raw.to_owned();
    }
    let tr = l10n.tr(raw);
    if tr != raw && !tr.is_empty() {
        return tr.to_owned();
    }
    match reminder_id {
        1 => "Rebels dropped an air supply crate at {0}!".to_owned(),
        2 => "The Freighter has appeared on the map!".to_owned(),
        3 => "Armed Helicopter Boss has appeared on the island!".to_owned(),
        4 => "Armed Helicopter Boss has been destroyed!".to_owned(),
        5 => "The Freighter will leave the sea in 1 minute.".to_owned(),
        6 => "Airstrike terminal is active — launch strikes on enemy territory!".to_owned(),
        7 => "Airstrike incoming against Red Faction in {0}s!".to_owned(),
        8 => "Airstrike incoming against Blue Faction in {0}s!".to_owned(),
        9 => "Zombie Boss has spawned — defeat it to summon a horde!".to_owned(),
        10 => "Blue Faction defeated Zombie Boss — horde attacks Red in {0}s!".to_owned(),
        11 => "Red Faction defeated Zombie Boss — horde attacks Blue in {0}s!".to_owned(),
        12 => "Final Showdown active: supply drops enabled, building disabled!".to_owned(),
        13 => "Zombie horde attacking your territory in {0}s!".to_owned(),
        14 => "A player is opening the Sealed Hangar ({0}s remaining)!".to_owned(),
        _ => raw.to_owned(),
    }
}

fn estimate_alert_text_width(text: &str, font_size: f32) -> f32 {
    let longest_line = text
        .lines()
        .map(|line| {
            line.chars()
                .map(|c| {
                    if c.is_ascii() {
                        font_size * 0.56
                    } else {
                        font_size * 1.05
                    }
                })
                .sum::<f32>()
        })
        .fold(0.0_f32, f32::max);
    longest_line.max(font_size * 4.0)
}

fn set_node_rect(node: &mut UiPanelNodeDto, rect: [f32; 4]) {
    node.canvas_rect = rect;
    node.canvas_render_rect = Some(rect);
    node.size_delta = Some([rect[2], rect[3]]);
}

fn pop_scale_for_elapsed(elapsed: f32) -> f32 {
    let t = (elapsed / 0.14).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t) * (1.0 - t);
    0.84 + 0.16 * eased
}

/// Prepares `ui_panels/AlertBox.json` for a crisp dynamically sized native toast bar.
pub fn prepare_alert_box_doc(doc: &mut UiPanelDoc, text: &str) {
    let est_w = estimate_alert_text_width(text, 28.0).clamp(180.0, 1260.0);
    let lines = text.lines().count().max(1);
    let multi_line = lines > 1 || est_w >= 1220.0;
    let txt_w = (est_w + 28.0).clamp(220.0, 1300.0);
    let bar_w = (txt_w + 88.0).clamp(320.0, 1420.0);
    let bar_h = if multi_line { 78.0 } else { 54.0 };
    let bar_x = 960.0 - bar_w * 0.5;
    let bar_y = 315.0;
    let txt_x = 960.0 - txt_w * 0.5;

    if let Some(m_alert) = find_panel_node_mut(&mut doc.root, "m_alert") {
        m_alert.active_self = true;
        m_alert.is_interactive = true;
        m_alert.widget_kind = Some("Button".to_owned());
        set_node_rect(m_alert, [bar_x, bar_y, bar_w, bar_h]);

        if let Some(img) = find_panel_node_mut(m_alert, "Image") {
            img.active_self = true;
            img.layout_group = None;
            img.content_size_fitter = None;
            img.widget_kind = None;
            set_node_rect(img, [bar_x, bar_y, bar_w, bar_h]);
            if let Some(UiPanelGraphicDto::Image { ref mut color, .. }) = img.graphic {
                color[3] = color[3].max(0.84);
            }
        }
    }

    if let Some(txt) = find_panel_node_mut(&mut doc.root, "txt_alertBox") {
        txt.active_self = true;
        set_node_rect(txt, [txt_x, bar_y, txt_w, bar_h]);
        if let Some(UiPanelGraphicDto::Text {
            text: ref mut dst,
            ref mut font_size,
            ref mut alignment,
            ref mut best_fit,
            ..
        }) = txt.graphic
        {
            *dst = text.to_owned();
            *font_size = 28.0;
            *alignment = devx_unity_schema::ui::UiTextAlignment::MiddleCenter;
            *best_fit = false;
        }
    }
}

/// Prepares `ui_panels/AlertBoxTwo.json` with a dynamically centered banner, optional icon,
/// and non-overlapping text region.
pub fn prepare_alert_box_two_doc(doc: &mut UiPanelDoc, text: &str, icon_path: &str) {
    let est_w = estimate_alert_text_width(text, 27.0).clamp(220.0, 1120.0);
    let has_icon = !icon_path.trim().is_empty();
    let banner_w = (est_w + if has_icon { 360.0 } else { 280.0 }).clamp(520.0, 1540.0);
    let banner_h = 54.0;
    let bar_x = 960.0 - banner_w * 0.5;
    let bar_y = 190.0;

    if has_icon && !doc.textures.iter().any(|t| t.key == icon_path) {
        doc.textures.push(UiTextureDto {
            key: icon_path.to_owned(),
            asset_path: Some(icon_path.to_owned()),
            width: 0,
            height: 0,
            ..Default::default()
        });
    }

    if let Some(root_bar) = find_panel_node_mut(&mut doc.root, "m_alert_Icon") {
        root_bar.active_self = true;
        root_bar.is_interactive = true;
        root_bar.widget_kind = Some("Button".to_owned());
        set_node_rect(root_bar, [bar_x, 180.0, banner_w, 72.0]);

        if let Some(banner_img) = root_bar.children.iter_mut().find(|c| c.name == "Image") {
            banner_img.active_self = true;
            banner_img.layout_group = None;
            banner_img.content_size_fitter = None;
            banner_img.widget_kind = None;
            set_node_rect(banner_img, [bar_x, bar_y, banner_w, banner_h]);

            if let Some(icon_holder) = banner_img
                .children
                .iter_mut()
                .find(|c| c.name == "GameObject")
            {
                icon_holder.active_self = has_icon;
                let frame_x = bar_x + 42.0;
                let frame_y = 181.0;
                set_node_rect(icon_holder, [frame_x, frame_y, 72.0, 70.0]);
                if let Some(frame_bg) = icon_holder.children.iter_mut().find(|c| c.name == "Image") {
                    frame_bg.active_self = has_icon;
                    set_node_rect(frame_bg, [frame_x, frame_y, 72.0, 70.0]);
                }
                if let Some(m_icon) = find_panel_node_mut(icon_holder, "m_icon") {
                    m_icon.active_self = has_icon;
                    set_node_rect(m_icon, [frame_x + 15.0, frame_y + 14.0, 42.0, 42.0]);
                    if has_icon
                        && let Some(UiPanelGraphicDto::Image {
                            ref mut texture_key,
                            ref mut missing_texture,
                            ref mut preserve_aspect,
                            ..
                        }) = m_icon.graphic
                    {
                        *texture_key = Some(icon_path.to_owned());
                        *missing_texture = false;
                        *preserve_aspect = true;
                    }
                }
            }
        }
    }

    if let Some(txt) = find_panel_node_mut(&mut doc.root, "txt_alertBox") {
        txt.active_self = true;
        let text_x = if has_icon {
            bar_x + 130.0
        } else {
            bar_x + 60.0
        };
        let text_w = if has_icon {
            (banner_w - 220.0).max(260.0)
        } else {
            (banner_w - 120.0).max(260.0)
        };
        set_node_rect(txt, [text_x, bar_y + 6.0, text_w, 42.0]);
        if let Some(UiPanelGraphicDto::Text {
            text: ref mut dst,
            ref mut font_size,
            ref mut alignment,
            ref mut best_fit,
            ..
        }) = txt.graphic
        {
            *dst = text.to_owned();
            *font_size = 26.0;
            *alignment = devx_unity_schema::ui::UiTextAlignment::MiddleCenter;
            *best_fit = false;
        }
    }
}

fn translate_message_box_node(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
    if l10n.selected_lang_index >= 0
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic
    {
        let trimmed = text.trim().to_owned();
        let tr = l10n.tr(&trimmed);
        if tr != trimmed {
            *text = tr.to_owned();
        } else {
            *text = match trimmed.as_str() {
                "提示" => "Notice".to_owned(),
                "确 定" | "确定" => "OK".to_owned(),
                "取 消" | "取消" => "Cancel".to_owned(),
                _ => trimmed,
            };
        }
    }
    for ch in &mut node.children {
        translate_message_box_node(ch, l10n);
    }
}

/// Prepares `ui_panels/MessageBoxPanel.json` in single-confirm or two-button mode.
pub fn prepare_message_box_doc(
    doc: &mut UiPanelDoc,
    state: &MessageBoxState,
    l10n: &LocalizationDb,
) {
    translate_message_box_node(&mut doc.root, l10n);

    let title_text = if state.title.trim().is_empty() {
        if l10n.selected_lang_index >= 0 {
            "Notice"
        } else {
            "提示"
        }
    } else {
        state.title.trim()
    };

    if let Some(title) = find_panel_node_mut(&mut doc.root, "txt_title")
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = title.graphic
    {
        *text = title_text.to_owned();
    }

    if let Some(msg) = find_panel_node_mut(&mut doc.root, "txt_msg") {
        set_node_rect(msg, [396.0, 340.0, 1128.0, 304.0]);
        if let Some(UiPanelGraphicDto::Text {
            ref mut text,
            ref mut font_size,
            ref mut alignment,
            ..
        }) = msg.graphic
        {
            *text = state.message.clone();
            *font_size = if state.message.chars().count() > 80 {
                30.0
            } else {
                36.0
            };
            *alignment = devx_unity_schema::ui::UiTextAlignment::MiddleCenter;
        }
    }

    for (name, active) in [
        ("btn_confirm", state.single_confirm),
        ("btn_ok", !state.single_confirm),
        ("btn_back", !state.single_confirm),
        ("btn_close", state.show_close),
    ] {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, name) {
            btn.active_self = active;
            btn.is_interactive = active;
            if active {
                btn.widget_kind = Some("Button".to_owned());
            }
        }
    }
}

struct OverlaySpawnSpec<'a> {
    win_size: Vec2,
    z_index: i32,
    root_interactive_bg: Option<Color>,
    whitelist: &'a [&'a str],
    scale_target: AlertScaleTarget,
}

fn spawn_overlay_frame(
    commands: &mut Commands,
    doc: &UiPanelDoc,
    asset_server: &AssetServer,
    l10n: Option<&LocalizationDb>,
    spec: &OverlaySpawnSpec<'_>,
) -> (Entity, BoundUiPanel) {
    let metrics = compute_panel_canvas_metrics(doc, spec.win_size, true);
    let font = FontSource::sans_serif();
    let wl: HashSet<String> = spec.whitelist.iter().map(|s| (*s).to_owned()).collect();
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(spec.win_size),
        fit_scale: metrics.scale,
        localize_text: false,
        preview_mode: false,
        animate: false,
        interactive_whitelist: Some(wl),
        ..default()
    };

    let mut bound_out = BoundUiPanel::default();
    let mut layer_cmd = commands.spawn((
        GlobalZIndex(spec.z_index),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
    ));
    if let Some(bg) = spec.root_interactive_bg {
        layer_cmd.insert(BackgroundColor(bg));
    } else {
        layer_cmd.insert(Pickable::IGNORE);
    }
    let layer_e = layer_cmd
        .with_children(|layer| {
            layer
                .spawn((
                    match spec.scale_target {
                        AlertScaleTarget::Alert => AlertScaleTarget::Alert,
                        AlertScaleTarget::AlertTwo => AlertScaleTarget::AlertTwo,
                        AlertScaleTarget::MessageBox => AlertScaleTarget::MessageBox,
                    },
                    UiTransform::from_scale(Vec2::splat(0.84)),
                    UiPanelFrame {
                        ref_w: doc.reference_width.max(64.0),
                        ref_h: doc.reference_height.max(64.0),
                        fullscreen: true,
                    },
                    Pickable::IGNORE,
                    Node {
                        position_type: PositionType::Relative,
                        width: Val::Px(metrics.frame_size.x),
                        height: Val::Px(metrics.frame_size.y),
                        overflow: Overflow::visible(),
                        ..default()
                    },
                ))
                .with_children(|frame| {
                    bound_out =
                        spawn_retained_panel_into(frame, doc, asset_server, l10n, &font, &opts);
                });
        })
        .id();
    (layer_e, bound_out)
}

fn tick_alert_managers(
    time: Res<Time>,
    mut alert_mgr: ResMut<AlertMgr>,
    mut alert_two: ResMut<AlertBoxTwoMgr>,
    mut msg_box: ResMut<MessageBoxState>,
    mut scale_q: Query<(&AlertScaleTarget, &mut UiTransform)>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.25);

    if let Some(mut cur) = alert_mgr.active.take() {
        cur.elapsed += dt;
        if cur.elapsed >= cur.duration {
            alert_mgr.dismiss_current();
        } else {
            alert_mgr.active = Some(cur);
        }
    }

    if let Some(mut cur) = alert_two.active.take() {
        cur.elapsed += dt;
        if cur.kind == 1 {
            cur.tick_accum += dt;
            while cur.tick_accum >= 1.0 {
                cur.tick_accum -= 1.0;
                if cur.remaining_secs > 0 {
                    cur.remaining_secs -= 1;
                    alert_two.text_dirty = true;
                }
            }
        }
        if cur.elapsed >= cur.total_secs {
            alert_two.dismiss_current();
        } else {
            alert_two.active = Some(cur);
        }
    }

    if msg_box.open {
        msg_box.elapsed += dt;
    }

    for (target, mut tf) in &mut scale_q {
        let elapsed = match target {
            AlertScaleTarget::Alert => alert_mgr.active.as_ref().map_or(1.0, |a| a.elapsed),
            AlertScaleTarget::AlertTwo => alert_two.active.as_ref().map_or(1.0, |a| a.elapsed),
            AlertScaleTarget::MessageBox => msg_box.elapsed,
        };
        let s = pop_scale_for_elapsed(elapsed);
        tf.scale = Vec2::splat(s);
    }
}

fn sync_alert_box_ui(
    mut commands: Commands,
    mut alert_mgr: ResMut<AlertMgr>,
    existing_q: Query<Entity, With<AlertBoxOverlayRoot>>,
    windows: Query<&Window>,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
) {
    if !alert_mgr.dirty {
        return;
    }
    alert_mgr.dirty = false;
    for e in &existing_q {
        commands.entity(e).try_despawn();
    }
    let Some(text) = alert_mgr.active_text().map(str::to_owned) else {
        return;
    };
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/AlertBox.json") else {
        return;
    };
    prepare_alert_box_doc(&mut doc, &text);
    let win_size = windows
        .iter()
        .next()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));
    let (layer_e, bound) = spawn_overlay_frame(
        &mut commands,
        &doc,
        &asset_server,
        Some(&l10n),
        &OverlaySpawnSpec {
            win_size,
            z_index: 520,
            root_interactive_bg: None,
            whitelist: &["m_alert"],
            scale_target: AlertScaleTarget::Alert,
        },
    );
    commands
        .entity(layer_e)
        .insert((AlertBoxOverlayRoot, bound));
}

fn sync_alert_box_two_ui(
    mut commands: Commands,
    mut alert_two: ResMut<AlertBoxTwoMgr>,
    mut existing_q: Query<(Entity, &BoundUiPanel), With<AlertBoxTwoOverlayRoot>>,
    mut text_q: Query<&mut Text>,
    windows: Query<&Window>,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
) {
    if alert_two.dirty {
        alert_two.dirty = false;
        alert_two.text_dirty = false;
        for (e, _) in &existing_q {
            commands.entity(e).try_despawn();
        }
        let Some(text) = alert_two.formatted_active_text() else {
            return;
        };
        let icon_path = alert_two
            .active
            .as_ref()
            .map(|a| a.icon_path.clone())
            .unwrap_or_default();
        let Ok(mut doc) = load_ui_panel_doc("ui_panels/AlertBoxTwo.json") else {
            return;
        };
        prepare_alert_box_two_doc(&mut doc, &text, &icon_path);
        let win_size = windows
            .iter()
            .next()
            .map(|w| Vec2::new(w.width(), w.height()))
            .unwrap_or(Vec2::new(1280.0, 720.0));
        let (layer_e, bound) = spawn_overlay_frame(
            &mut commands,
            &doc,
            &asset_server,
            Some(&l10n),
            &OverlaySpawnSpec {
                win_size,
                z_index: 500,
                root_interactive_bg: None,
                whitelist: &["m_alert_Icon"],
                scale_target: AlertScaleTarget::AlertTwo,
            },
        );
        commands
            .entity(layer_e)
            .insert((AlertBoxTwoOverlayRoot, bound));
        return;
    }

    if alert_two.text_dirty {
        alert_two.text_dirty = false;
        if let Some(text) = alert_two.formatted_active_text() {
            for (_, bound) in &mut existing_q {
                bound.set_text("txt_alertBox", &text, &mut text_q);
            }
        }
    }
}

fn sync_message_box_ui(
    mut commands: Commands,
    mut msg_box: ResMut<MessageBoxState>,
    existing_q: Query<Entity, With<MessageBoxOverlayRoot>>,
    windows: Query<&Window>,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
) {
    if !msg_box.dirty {
        return;
    }
    msg_box.dirty = false;
    for e in &existing_q {
        commands.entity(e).try_despawn();
    }
    if !msg_box.open {
        return;
    }
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/MessageBoxPanel.json") else {
        return;
    };
    prepare_message_box_doc(&mut doc, &msg_box, &l10n);
    let win_size = windows
        .iter()
        .next()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));
    let (layer_e, bound) = spawn_overlay_frame(
        &mut commands,
        &doc,
        &asset_server,
        Some(&l10n),
        &OverlaySpawnSpec {
            win_size,
            z_index: 450,
            root_interactive_bg: Some(Color::srgba(0.02, 0.03, 0.06, 0.45)),
            whitelist: &["btn_confirm", "btn_ok", "btn_back", "btn_close"],
            scale_target: AlertScaleTarget::MessageBox,
        },
    );
    commands
        .entity(layer_e)
        .insert((MessageBoxOverlayRoot, bound));
}

/// Esc says no and Enter says yes, and the key is used up. The reward popup and
/// the GM panel lie above the box and keep their keys.
fn answer_message_box_with_keys(
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut msg_box: ResMut<MessageBoxState>,
    rewards: Option<Res<crate::ui::reward_panel::RewardShowMgr>>,
    gm: Option<Res<crate::ui::gm_panel::GmPanelState>>,
    mut results: MessageWriter<MessageBoxResult>,
    mut audio: Option<ResMut<crate::audio_mgr::AudioManager>>,
) {
    if !msg_box.open
        || rewards.is_some_and(|rewards| rewards.is_open())
        || gm.is_some_and(|gm| gm.open)
    {
        return;
    }
    let confirmed = if keys.just_pressed(KeyCode::Escape) {
        false
    } else if keys.just_pressed(KeyCode::Enter) {
        true
    } else {
        return;
    };
    keys.clear_just_pressed(KeyCode::Escape);
    keys.clear_just_pressed(KeyCode::Enter);
    let tag = msg_box.tag.clone();
    msg_box.close();
    results.write(MessageBoxResult { tag, confirmed });
    if let Some(ref mut au) = audio {
        if confirmed {
            crate::audio_mgr::SoundEffectMgr::play_common_btn(au);
        } else {
            crate::audio_mgr::SoundEffectMgr::play_close_btn(au);
        }
    }
}

fn handle_alert_and_message_box_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    mut alert_mgr: ResMut<AlertMgr>,
    mut alert_two: ResMut<AlertBoxTwoMgr>,
    mut msg_box: ResMut<MessageBoxState>,
    mut results: MessageWriter<MessageBoxResult>,
    mut audio: Option<ResMut<crate::audio_mgr::AudioManager>>,
) {
    for ev in clicks.read() {
        match (ev.panel_name.as_str(), ev.node_name.as_str()) {
            ("AlertBox", "m_alert") => {
                alert_mgr.dismiss_current();
            }
            ("AlertBoxTwo", "m_alert_Icon") => {
                alert_two.dismiss_current();
            }
            ("MessageBoxPanel", "btn_ok" | "btn_confirm") => {
                let tag = msg_box.tag.clone();
                msg_box.close();
                results.write(MessageBoxResult {
                    tag,
                    confirmed: true,
                });
                if let Some(ref mut au) = audio {
                    crate::audio_mgr::SoundEffectMgr::play_common_btn(au);
                }
            }
            ("MessageBoxPanel", "btn_back" | "btn_close") => {
                let tag = msg_box.tag.clone();
                msg_box.close();
                results.write(MessageBoxResult {
                    tag,
                    confirmed: false,
                });
                if let Some(ref mut au) = audio {
                    crate::audio_mgr::SoundEffectMgr::play_close_btn(au);
                }
            }
            _ => {}
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct WorldAlertCtx<'w> {
    client: Res<'w, NetClientState>,
    freighter: Option<Res<'w, CoastalFreighterState>>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
}

fn announce_world_events_via_alert_box_two(
    state: Res<State<AppState>>,
    smoke: Option<Res<crate::SmokeCaptureConfig>>,
    ctx: WorldAlertCtx,
    mut alert_two: ResMut<AlertBoxTwoMgr>,
    mut tracker: ResMut<WorldAlertTracker>,
) {
    if *state.get() != AppState::InGame {
        if tracker.was_in_game {
            tracker.was_in_game = false;
            tracker.prev_heli_alive = false;
            tracker.announced_freighter = false;
        }
        return;
    }
    if smoke.is_some() {
        return;
    }
    let heli_alive = ctx
        .client
        .enemies
        .values()
        .any(|e| e.kind == EnemyKind::BossHelicopter && e.hp > 0);
    if !tracker.was_in_game {
        tracker.was_in_game = true;
        tracker.prev_heli_alive = heli_alive;
        if heli_alive {
            alert_two.show_reminder(&ctx.configs, &ctx.l10n, 3, &[]);
        }
        if ctx.freighter.as_deref().is_some_and(|f| f.active) && !tracker.announced_freighter {
            tracker.announced_freighter = true;
            alert_two.show_reminder(&ctx.configs, &ctx.l10n, 2, &[]);
        }
        return;
    }
    if heli_alive && !tracker.prev_heli_alive {
        alert_two.show_reminder(&ctx.configs, &ctx.l10n, 3, &[]);
    } else if !heli_alive && tracker.prev_heli_alive {
        alert_two.show_reminder(&ctx.configs, &ctx.l10n, 4, &[]);
    }
    tracker.prev_heli_alive = heli_alive;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_small_configs_from_dir, resolve_assets_root};

    #[test]
    fn alert_box_prefabs_and_reminder_icons_exist_with_no_missing_textures() {
        let assets = resolve_assets_root();
        let configs = crate::config::load_small_configs_for_tests();
        assert_eq!(configs.image_and_text_reminder_cfgs.len(), 14);

        for rel in [
            "ui_panels/AlertBox.json",
            "ui_panels/AlertBoxTwo.json",
            "ui_panels/MessageBoxPanel.json",
        ] {
            let doc = load_ui_panel_doc(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
            assert!(
                !doc.textures.is_empty(),
                "{rel} must reference at least one UI texture"
            );
            for tex in &doc.textures {
                let ap = tex
                    .asset_path
                    .as_deref()
                    .unwrap_or_else(|| panic!("{rel} texture `{}` missing path", tex.key));
                assert!(
                    assets.join(ap).exists(),
                    "{rel} missing texture asset `{ap}`"
                );
            }
        }

        for row in &configs.image_and_text_reminder_cfgs {
            let resolved = resolve_ui_icon_path(&row.icon).unwrap_or_else(|| {
                panic!("ImageAndTextReminder #{} icon `{}` unresolved", row.id, row.icon)
            });
            assert!(
                assets.join(&resolved).exists(),
                "resolved reminder icon `{resolved}` missing on disk"
            );
        }
    }

    #[test]
    fn alert_mgr_queues_dedupes_str_id_caps_at_ten_and_advances() {
        let cfg_dir = resolve_assets_root().join("config");
        let small = load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, small);
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };

        let mut mgr = AlertMgr::default();
        mgr.show_str_id(&configs, &l10n, 44, &[]);
        let first = mgr.active_text().expect("active toast").to_owned();
        assert!(!first.is_empty());

        // Duplicate active `str_id` 44 is ignored while cur_key == 44.
        mgr.show_str_id(&configs, &l10n, 44, &[]);
        assert_eq!(mgr.queued_len(), 0);

        // force_show_str_id bypasses the `cur_key` guard when distinct text is pushed.
        mgr.show("Alert A");
        for idx in 1..=14 {
            mgr.show(format!("Queued Item #{idx}"));
        }
        assert_eq!(mgr.queued_len(), MAX_QUEUED_ALERTS);
        assert!(mgr.space_time() <= 0.6);

        mgr.force_show_str_id(&configs, &l10n, 46, &[]);
        assert_eq!(mgr.queued_len(), MAX_QUEUED_ALERTS);

        mgr.dismiss_current();
        assert_eq!(mgr.active_text(), Some("Queued Item #6"));
        assert_eq!(mgr.queued_len(), MAX_QUEUED_ALERTS - 1);
    }

    #[test]
    fn alert_box_two_mgr_formats_reminder_and_ticks_countdown() {
        let configs = crate::config::load_small_configs_for_tests();
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        let mut mgr = AlertBoxTwoMgr::default();
        mgr.show_reminder(&configs, &l10n, 3, &[]);
        let static_msg = mgr.formatted_active_text().expect("reminder #3 active");
        assert!(static_msg.contains("Helicopter"));
        assert!(
            mgr.active
                .as_ref()
                .is_some_and(|a| a.icon_path.ends_with("tip_3s_zsj.png"))
        );

        mgr.clear();
        mgr.show_reminder(&configs, &l10n, 7, &[]);
        let initial = mgr.formatted_active_text().expect("countdown reminder #7");
        assert!(initial.contains("10s"));

        if let Some(ref mut a) = mgr.active {
            a.remaining_secs -= 3;
        }
        let updated = mgr.formatted_active_text().expect("ticked countdown");
        assert!(updated.contains("7s"));
    }

    #[test]
    fn message_box_state_toggles_single_confirm_vs_yes_no_buttons() {
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        let base_doc = load_ui_panel_doc("ui_panels/MessageBoxPanel.json").unwrap();

        let mut confirm_state = MessageBoxState::default();
        confirm_state.show_confirm("Notice", "Saved!", "saved_tag");
        let mut d1 = base_doc.clone();
        prepare_message_box_doc(&mut d1, &confirm_state, &l10n);
        assert!(find_panel_node_mut(&mut d1.root, "btn_confirm").unwrap().active_self);
        assert!(!find_panel_node_mut(&mut d1.root, "btn_ok").unwrap().active_self);
        assert!(!find_panel_node_mut(&mut d1.root, "btn_back").unwrap().active_self);

        let mut yn_state = MessageBoxState::default();
        yn_state.show_yes_no("Notice", "Return to Main Lobby?", "leave");
        let mut d2 = base_doc;
        prepare_message_box_doc(&mut d2, &yn_state, &l10n);
        assert!(!find_panel_node_mut(&mut d2.root, "btn_confirm").unwrap().active_self);
        assert!(find_panel_node_mut(&mut d2.root, "btn_ok").unwrap().active_self);
        assert!(find_panel_node_mut(&mut d2.root, "btn_back").unwrap().active_self);
    }
}
