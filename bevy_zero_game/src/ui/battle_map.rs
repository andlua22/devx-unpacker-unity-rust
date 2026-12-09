//! Native `BattleMinimap` + interactive `BattleMapPanel` (`M` key) with `Map_map.png`,
//! zoom/pan controls, live world markers (player, vehicles, bosses, structures, loot),
//! `cfg.MapIconCfg.json` legend filtering, and custom tactical markers synced to the compass.

use std::collections::{HashMap, HashSet};

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use bevy::ui_widgets::{Activate, Button, observe};

use crate::config::{GameConfigs, LocalizationDb};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, find_panel_node_dto, find_panel_node_mut, load_ui_panel_doc,
    spawn_retained_panel_into,
};
use crate::ui::widgets::{
    UiTextInput, UiTextInputChanged, attach_text_input_observers,
};
use crate::world_physics::{BuildPieceKind, EnemyKind, VehicleKind};

/// Default half-extent in world meters covered edge-to-edge by `Map_map.png`.
pub const DEFAULT_MAP_HALF_EXTENT: f32 = 280.0;

/// Maximum tactical custom markers simultaneously displayed on map, minimap, and compass.
pub const MAX_CUSTOM_MARKERS: usize = 8;

/// Tactical ping category matching `BattleMapPanel2_single_icon_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MapMarkerKind {
    #[default]
    Attack,
    Defend,
    Item,
}

impl MapMarkerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Attack => "Attack",
            Self::Defend => "Defend",
            Self::Item => "Supply",
        }
    }

    pub fn icon_path(self) -> &'static str {
        match self {
            Self::Attack => "ui/affine_2026_11_17/BattleMapPanel2_single_icon_attack.png",
            Self::Defend => "ui/affine_2026_11_17/BattleMapPanel2_single_icon_defend.png",
            Self::Item => "ui/affine_2026_11_17/BattleMapPanel2_single_icon_item.png",
        }
    }

    pub fn tint(self) -> Color {
        match self {
            Self::Attack => Color::srgb(0.96, 0.34, 0.28),
            Self::Defend => Color::srgb(0.30, 0.72, 0.98),
            Self::Item => Color::srgb(0.98, 0.82, 0.28),
        }
    }
}

/// Player-placed tactical map pin rendered on `BattleMapPanel`, `BattleMinimap`, and compass.
#[derive(Debug, Clone)]
pub struct CustomMapMarker {
    pub id: u32,
    pub world_xz: Vec2,
    pub kind: MapMarkerKind,
    pub label: String,
}

/// Persistent in-game full-map & tactical marker controller resource.
#[derive(Resource)]
pub struct BattleMapState {
    pub open: bool,
    pub zoom: f32,
    pub pan_offset: Vec2,
    pub selected_mark_kind: MapMarkerKind,
    pub mark_palette_open: bool,
    pub show_vehicles: bool,
    pub show_bosses: bool,
    pub show_structures: bool,
    pub coord_x_text: String,
    pub coord_z_text: String,
    pub markers: Vec<CustomMapMarker>,
    next_marker_id: u32,
    pub world_half_extent: f32,
}

impl Default for BattleMapState {
    fn default() -> Self {
        Self {
            open: false,
            zoom: 1.0,
            pan_offset: Vec2::ZERO,
            selected_mark_kind: MapMarkerKind::Attack,
            mark_palette_open: false,
            show_vehicles: true,
            show_bosses: true,
            show_structures: true,
            coord_x_text: "0".to_owned(),
            coord_z_text: "0".to_owned(),
            markers: Vec::new(),
            next_marker_id: 1,
            world_half_extent: DEFAULT_MAP_HALF_EXTENT,
        }
    }
}

impl BattleMapState {
    /// Adds a custom tactical marker clamped inside the active map bounds and returns its ID.
    pub fn add_marker(&mut self, world_xz: Vec2, kind: MapMarkerKind) -> u32 {
        let clamped = world_xz.clamp(
            Vec2::splat(-self.world_half_extent),
            Vec2::splat(self.world_half_extent),
        );
        if self.markers.len() >= MAX_CUSTOM_MARKERS {
            self.markers.remove(0);
        }
        let id = self.next_marker_id;
        self.next_marker_id = self.next_marker_id.wrapping_add(1).max(1);
        self.markers.push(CustomMapMarker {
            id,
            world_xz: clamped,
            kind,
            label: format!("{} ({:.0}, {:.0})", kind.label(), clamped.x, clamped.y),
        });
        id
    }

    pub fn delete_last_marker(&mut self) -> bool {
        self.markers.pop().is_some()
    }

    pub fn clear_markers(&mut self) {
        self.markers.clear();
    }
}

/// Converts Bevy world `(x, z)` coordinates into normalized `[0, 1]` UV coordinates on `Map_map.png`.
///
/// North in Bevy arena chunks (`d-01`) corresponds to negative world Z and maps to top (`v < 0.5`).
#[inline]
pub fn world_to_map_uv(world_xz: Vec2, half_extent: f32) -> Vec2 {
    let denom = (half_extent * 2.0).max(1.0);
    Vec2::new(
        (world_xz.x / denom + 0.5).clamp(0.02, 0.98),
        (0.5 + world_xz.y / denom).clamp(0.02, 0.98),
    )
}

/// Inverse of [`world_to_map_uv`] converting normalized `[0, 1]` map coordinates back into world `(x, z)`.
#[inline]
pub fn map_uv_to_world(uv: Vec2, half_extent: f32) -> Vec2 {
    Vec2::new(
        (uv.x - 0.5) * 2.0 * half_extent,
        (uv.y - 0.5) * 2.0 * half_extent,
    )
}

/// Returns signed normalized compass offset `[-1, 1]` (or `None` when no marker exists) plus kind
/// for the latest custom marker relative to camera forward.
pub fn active_compass_marker_bearing(
    player_xz: Vec2,
    cam_yaw: f32,
    markers: &[CustomMapMarker],
) -> Option<(f32, MapMarkerKind)> {
    let marker = markers.last()?;
    let delta = marker.world_xz - player_xz;
    if delta.length_squared() < 1.0 {
        return Some((0.0, marker.kind));
    }
    let dir = delta.normalize();
    let cam_fwd = Vec2::new(-cam_yaw.sin(), -cam_yaw.cos());
    let cam_right = Vec2::new(-cam_fwd.y, cam_fwd.x);
    let side = dir.dot(cam_right);
    let forward = dir.dot(cam_fwd);
    let angle = side.atan2(forward);
    Some(((angle / std::f32::consts::FRAC_PI_2).clamp(-1.0, 1.0), marker.kind))
}

#[derive(Component)]
struct BattleMapOverlayRoot {
    bound: BoundUiPanel,
    map_viewport_entity: Option<Entity>,
    map_canvas_entity: Option<Entity>,
    palette_entity: Option<Entity>,
    mark_type_text: Option<Entity>,
    coords_label: Option<Entity>,
    player_pin: Option<Entity>,
    pin_pool: Vec<MapPinWidgets>,
}

#[derive(Clone, Copy)]
struct MapPinWidgets {
    root: Entity,
    icon: Entity,
}

#[derive(Component, Clone, Copy)]
enum MapPanelAction {
    Close,
    ToggleFilterVehicles,
    ToggleFilterBosses,
    ToggleFilterStructures,
    ZoomStep(f32),
    ResetView,
}

#[derive(Component)]
struct MapInfoReadoutText;

/// Prepares `BattleMapPanel.json` for clean full-screen tactical rendering with `Map_map.png`.
pub fn prepare_battle_map_panel_doc(doc: &mut UiPanelDoc, state: &BattleMapState) {
    for hide_name in [
        "m_StencilMask",
        "m_blackblock",
        "m_exbuildingImg",
        "m_map_line_root",
        "m_last_drive",
        "fanmaiji",
        "m_shouhuoji",
        "m_fanmaiji",
        "m_lookModel",
        "m_fanzhongli",
        "m_lineDrawer",
        "m_dolphinArea",
        "m_buildTouchSet",
        "m_kongxibiaozhi",
        "m_kongxizhuangzhi_root",
        "m_sangshishouling",
        "m_choosed",
        "m_left",
        "m_map_slide_root",
        "m_role_sprite",
        "m_VendingMachineLine",
        "m_icons",
        "m_self_vehicle_parent",
        "m_teamMapInfos",
        "m_shouHuoJi_img",
        "m_fanzhongli_img",
        "btn_transfer",
        "btn_latter_map_setting",
        "m_tip",
        "tip_ts",
        "buff",
    ] {
        hide_all_named(&mut doc.root, hide_name);
    }

    if let Some(m_map) = find_panel_node_mut(&mut doc.root, "m_Map") {
        let sz = 1080.0 * state.zoom.clamp(1.0, 4.0);
        let left = (1468.0 - sz) * 0.5;
        let top = (1080.0 - sz) * 0.5;
        let r = [left, top, sz, sz];
        m_map.canvas_rect = r;
        m_map.canvas_render_rect = Some(r);
        m_map.is_interactive = true;
    }
    if let Some(palette) = find_panel_node_mut(&mut doc.root, "m_select_single_mark_style") {
        palette.active_self = state.mark_palette_open;
    }
    set_node_text(&mut doc.root, "txt_mark_type", state.selected_mark_kind.label());
    if let Some(btn_confirm) = find_panel_node_mut(&mut doc.root, "btn_confirm_mark") {
        set_node_text(btn_confirm, "Text", "Mark");
    }
    if let Some(inp_x) = find_panel_node_mut(&mut doc.root, "inp_x") {
        set_node_text(inp_x, "X", "X:");
    }
    if let Some(inp_z) = find_panel_node_mut(&mut doc.root, "inp_z") {
        set_node_text(inp_z, "y", "Z:");
    }
    if let Some(you) = find_panel_node_mut(&mut doc.root, "you") {
        set_node_text(you, "Text", "Tactical Map");
    }
    set_node_text(&mut doc.root, "txt_feiji", "Gunship: Active");
    set_node_text(&mut doc.root, "txt_kongtou", "Airdrop: Ready");
}

fn hide_all_named(node: &mut UiPanelNodeDto, target: &str) {
    if node.name == target {
        node.active_self = false;
    }
    for ch in &mut node.children {
        hide_all_named(ch, target);
    }
}

fn set_node_text(node: &mut UiPanelNodeDto, target: &str, value: &str) {
    if let Some(child) = find_panel_node_mut(node, target)
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = child.graphic
    {
        *text = value.to_owned();
    }
}

/// Registers full-screen `BattleMapPanel` systems under `AppState::InGame`.
pub struct BattleMapPlugin;

impl Plugin for BattleMapPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BattleMapState>()
            .add_systems(OnEnter(AppState::InGame), spawn_battle_map_overlay)
            .add_systems(
                Update,
                (
                    handle_battle_map_inputs,
                    handle_battle_map_drag_and_zoom,
                    sync_battle_map_overlay,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

fn spawn_battle_map_overlay(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    windows: Query<&Window>,
    mut map_state: ResMut<BattleMapState>,
) {
    *map_state = BattleMapState::default();
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/BattleMapPanel.json") else {
        warn!("BattleMapPanel.json missing; tactical map overlay unavailable");
        return;
    };
    prepare_battle_map_panel_doc(&mut doc, &map_state);

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920.0, 1080.0), |w| Vec2::new(w.width(), w.height()));
    let fit_scale = compute_panel_canvas_metrics(&doc, win_size, true).scale;
    let whitelist = HashSet::from([
        "btn_close".to_owned(),
        "btn_mark_type".to_owned(),
        "btn_delete_mark".to_owned(),
        "btn_clear_marks".to_owned(),
        "btn_confirm_mark".to_owned(),
        "btn_single_mark_attack".to_owned(),
        "btn_single_mark_defend".to_owned(),
        "btn_single_mark_item".to_owned(),
    ]);
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale,
        localize_text: false,
        preview_mode: false,
        hide_offscreen_nodes: true,
        interactive_whitelist: Some(whitelist),
        ..default()
    };

    let font = FontSource::sans_serif();
    let init_x = map_state.coord_x_text.clone();
    let init_z = map_state.coord_z_text.clone();
    let mut overlay_info: Option<BattleMapOverlayRoot> = None;

    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            ZIndex(35),
            Visibility::Hidden,
            Node {
                position_type: PositionType::Absolute,
                display: Display::None,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.84)),
        ))
        .with_children(|outer| {
            let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
            let frame_e = outer
                .spawn(Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(metrics.frame_size.x),
                    height: Val::Px(metrics.frame_size.y),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|frame| {
                    let bound =
                        spawn_retained_panel_into(frame, &doc, &asset_server, Some(&l10n), &font, &opts);

                    let map_viewport_entity = bound.first("m_map_scroll");
                    let map_canvas_entity = bound.first("m_Map");
                    let palette_entity = bound.first("m_select_single_mark_style");
                    let mark_type_text = bound
                        .first("txt_mark_type")
                        .and_then(|e| bound.node_text_child.get(&e).copied());

                    if let Some(vp) = map_viewport_entity {
                        frame.commands().entity(vp).entry::<Node>().and_modify(|mut n| {
                            n.overflow = Overflow::clip();
                        });
                    }

                    // Bind X / Z coordinate inputs cleanly inside `m_coordinate_root`.
                    for (name, tag, initial) in [
                        ("inp_x", "map_coord_x", init_x),
                        ("inp_z", "map_coord_z", init_z),
                    ] {
                        if let Some(inp_e) = bound.first(name) {
                            let text_child = find_panel_node_dto(&doc.root, name)
                                .and_then(|dto| dto.children.iter().find(|c| c.name == "Text"))
                                .and_then(|c| c.go_ref)
                                .and_then(|r| bound.by_go_ref.get(&r))
                                .and_then(|e| bound.node_text_child.get(e))
                                .copied();
                            if let Some(tc) = text_child {
                                let initial_text = initial.clone();
                                frame.commands().entity(tc).entry::<Text>().and_modify(
                                    move |mut t| {
                                        t.0 = initial_text;
                                    },
                                );
                            }
                            let mut cmds = frame.commands();
                            let mut ec = cmds.entity(inp_e);
                            ec.insert((
                                Pickable::default(),
                                UiTextInput {
                                    tag: tag.to_owned(),
                                    value: initial,
                                    placeholder: String::new(),
                                    max_len: 6,
                                    count_utf16_units: true,
                                    is_password: false,
                                    text_entity: text_child,
                                    ..default()
                                },
                            ));
                            attach_text_input_observers(&mut ec);
                        }
                    }

                    // Spawn player arrow & pooled entity/marker pins directly inside `m_Map` so they
                    // move & zoom 1:1 with `Map_map.png`.
                    let mut player_pin = None;
                    let mut pin_pool = Vec::with_capacity(48);
                    if let Some(map_e) = map_canvas_entity {
                        frame.commands().entity(map_e).insert(Pickable::default()).observe(on_map_canvas_click);
                        let p_id = frame
                            .commands()
                            .spawn((
                                ChildOf(map_e),
                                Pickable::IGNORE,
                                ImageNode::new(
                                    asset_server
                                        .load("ui/affine_2026_11_17/BattleMapPanel_zhixiang_3.png"),
                                ),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Percent(50.0),
                                    top: Val::Percent(50.0),
                                    margin: UiRect::all(Val::Px(-14.0)),
                                    width: Val::Px(28.0),
                                    height: Val::Px(28.0),
                                    ..default()
                                },
                            ))
                            .id();
                        player_pin = Some(p_id);

                        for _ in 0..48 {
                            let pin_root = frame
                                .commands()
                                .spawn((
                                    ChildOf(map_e),
                                    Pickable::IGNORE,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        display: Display::None,
                                        left: Val::Percent(50.0),
                                        top: Val::Percent(50.0),
                                        margin: UiRect::all(Val::Px(-12.0)),
                                        width: Val::Px(24.0),
                                        height: Val::Px(24.0),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        ..default()
                                    },
                                ))
                                .id();
                            let icon = frame
                                .commands()
                                .spawn((
                                    ChildOf(pin_root),
                                    Pickable::IGNORE,
                                    ImageNode::new(
                                        asset_server
                                            .load("ui/affine_2026_11_17/BattleMapPanel2_single_icon_attack.png"),
                                    ),
                                    Node {
                                        width: Val::Px(22.0),
                                        height: Val::Px(22.0),
                                        ..default()
                                    },
                                ))
                                .id();
                            pin_pool.push(MapPinWidgets { root: pin_root, icon });
                        }
                    }

                    // Populate clean right-sidebar tactical controls inside `you` (`[1471.2..1920.0]`).
                    let coords_label = Some(spawn_right_sidebar_controls(frame, &font, metrics.scale));

                    overlay_info = Some(BattleMapOverlayRoot {
                        bound,
                        map_viewport_entity,
                        map_canvas_entity,
                        palette_entity,
                        mark_type_text,
                        coords_label,
                        player_pin,
                        pin_pool,
                    });
                })
                .id();
            let _ = frame_e;
        })
        .insert(
            overlay_info.expect("BattleMapOverlayRoot initialized inside child builder"),
        );
}

fn spawn_right_sidebar_controls(
    frame: &mut ChildSpawnerCommands,
    font: &FontSource,
    scale: f32,
) -> Entity {
    let sx = 1492.0 * scale;
    let sy = 190.0 * scale;
    let sw = 408.0 * scale;
    let mut readout_e = Entity::PLACEHOLDER;

    frame
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(sx),
                top: Val::Px(sy),
                width: Val::Px(sw),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px((10.0 * scale).max(6.0)),
                padding: UiRect::all(Val::Px((12.0 * scale).max(8.0))),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.06, 0.09, 0.14, 0.78)),
            BorderColor::all(Color::srgba(0.35, 0.50, 0.70, 0.65)),
        ))
        .with_children(|col| {
            readout_e = col
                .spawn((
                    MapInfoReadoutText,
                    Pickable::IGNORE,
                    Text::new("Zoom 1.0x | Markers: 0/8"),
                    TextFont {
                        font: font.clone(),
                        font_size: FontSize::Px((15.0 * scale).clamp(11.0, 16.0)),
                        ..default()
                    },
                    TextColor(Color::srgb(0.92, 0.96, 1.0)),
                ))
                .id();

            // Layer toggle & Zoom strip
            col.spawn(Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(6.0),
                row_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|row| {
                for (label, act) in [
                    ("Vehicles", MapPanelAction::ToggleFilterVehicles),
                    ("Bosses", MapPanelAction::ToggleFilterBosses),
                    ("Structures", MapPanelAction::ToggleFilterStructures),
                    ("Zoom +", MapPanelAction::ZoomStep(0.5)),
                    ("Zoom -", MapPanelAction::ZoomStep(-0.5)),
                    ("Reset View", MapPanelAction::ResetView),
                    ("Close [M]", MapPanelAction::Close),
                ] {
                    row.spawn((
                        Button,
                        Hovered::default(),
                        act,
                        Node {
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(5.0)),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.15, 0.22, 0.32)),
                        BorderColor::all(Color::srgb(0.42, 0.60, 0.82)),
                        observe(on_map_panel_action),
                    ))
                    .with_children(|b| {
                        b.spawn((
                            Pickable::IGNORE,
                            Text::new(label),
                            TextFont {
                                font: font.clone(),
                                font_size: FontSize::Px((13.5 * scale).clamp(10.5, 15.0)),
                                ..default()
                            },
                            TextColor(Color::WHITE),
                        ));
                    });
                }
            });
        });

    readout_e
}

fn on_map_panel_action(
    activate: On<Activate>,
    actions: Query<&MapPanelAction>,
    mut map_state: ResMut<BattleMapState>,
    mut survival: ResMut<SurvivalSessionState>,
) {
    let Ok(&act) = actions.get(activate.entity) else {
        return;
    };
    match act {
        MapPanelAction::Close => {
            map_state.open = false;
            map_state.mark_palette_open = false;
            survival.map_open = false;
        }
        MapPanelAction::ToggleFilterVehicles => map_state.show_vehicles = !map_state.show_vehicles,
        MapPanelAction::ToggleFilterBosses => map_state.show_bosses = !map_state.show_bosses,
        MapPanelAction::ToggleFilterStructures => {
            map_state.show_structures = !map_state.show_structures
        }
        MapPanelAction::ZoomStep(delta) => {
            map_state.zoom = (map_state.zoom + delta).clamp(1.0, 4.0);
        }
        MapPanelAction::ResetView => {
            map_state.zoom = 1.0;
            map_state.pan_offset = Vec2::ZERO;
        }
    }
}

fn on_map_canvas_click(
    click: On<PointerClick>,
    map_q: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut map_state: ResMut<BattleMapState>,
) {
    if !map_state.open || click.button == PointerButton::Middle {
        return;
    }
    let Ok((computed, gt)) = map_q.get(click.entity) else {
        return;
    };
    let size = computed.size();
    if size.x <= 1.0 || size.y <= 1.0 {
        return;
    }
    let pos = click.pointer.position;
    let center = gt.translation;
    let uv = ((pos - center) / size) + Vec2::splat(0.5);
    if !(0.0..=1.0).contains(&uv.x) || !(0.0..=1.0).contains(&uv.y) {
        return;
    }
    let world_xz = map_uv_to_world(uv, map_state.world_half_extent);
    let kind = map_state.selected_mark_kind;
    map_state.add_marker(world_xz, kind);
}

#[allow(clippy::too_many_arguments)]
fn handle_battle_map_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    mut map_state: ResMut<BattleMapState>,
    mut survival: ResMut<SurvivalSessionState>,
    mut clicks: MessageReader<BoundUiClick>,
    mut text_changes: MessageReader<UiTextInputChanged>,
    overlay_q: Query<&BattleMapOverlayRoot>,
) {
    for ev in text_changes.read() {
        match ev.tag.as_str() {
            "map_coord_x" => map_state.coord_x_text = ev.value.clone(),
            "map_coord_z" => map_state.coord_z_text = ev.value.clone(),
            _ => {}
        }
    }

    if keys.just_pressed(KeyCode::KeyM) && !survival.craft_menu_open {
        map_state.open = !map_state.open;
        map_state.mark_palette_open = false;
    }
    survival.map_open = map_state.open;

    let Ok(overlay) = overlay_q.single() else {
        return;
    };
    for click in clicks.read() {
        if click.panel_name != overlay.bound.panel_name {
            continue;
        }
        match click.node_name.as_str() {
            "btn_close" => {
                map_state.open = false;
                map_state.mark_palette_open = false;
                survival.map_open = false;
            }
            "btn_mark_type" => {
                map_state.mark_palette_open = !map_state.mark_palette_open;
            }
            "btn_single_mark_attack" => {
                map_state.selected_mark_kind = MapMarkerKind::Attack;
                map_state.mark_palette_open = false;
            }
            "btn_single_mark_defend" => {
                map_state.selected_mark_kind = MapMarkerKind::Defend;
                map_state.mark_palette_open = false;
            }
            "btn_single_mark_item" => {
                map_state.selected_mark_kind = MapMarkerKind::Item;
                map_state.mark_palette_open = false;
            }
            "btn_delete_mark" => {
                map_state.delete_last_marker();
            }
            "btn_clear_marks" => {
                map_state.clear_markers();
            }
            "btn_confirm_mark" => {
                let wx = map_state.coord_x_text.trim().parse::<f32>().unwrap_or(0.0);
                let wz = map_state.coord_z_text.trim().parse::<f32>().unwrap_or(0.0);
                let kind = map_state.selected_mark_kind;
                map_state.add_marker(Vec2::new(wx, wz), kind);
            }
            _ => {}
        }
    }
}

fn handle_battle_map_drag_and_zoom(
    mouse_btn: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut map_state: ResMut<BattleMapState>,
) {
    if !map_state.open {
        return;
    }
    let scroll_y = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y * 0.25,
        MouseScrollUnit::Pixel => scroll.delta.y * 0.004,
    };
    if scroll_y.abs() > 0.001 {
        map_state.zoom = (map_state.zoom + scroll_y).clamp(1.0, 4.0);
    }
    if (mouse_btn.pressed(MouseButton::Left) || mouse_btn.pressed(MouseButton::Right))
        && motion.delta.length_squared() > 0.0
    {
        map_state.pan_offset += motion.delta;
        let max_pan = (1080.0 * (map_state.zoom - 1.0) * 0.5) + 180.0;
        map_state.pan_offset = map_state.pan_offset.clamp(Vec2::splat(-max_pan), Vec2::splat(max_pan));
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_battle_map_overlay(
    asset_server: Res<AssetServer>,
    windows: Query<&Window>,
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    map_state: Res<BattleMapState>,
    freighter_opt: Option<Res<crate::boss_vehicles::CoastalFreighterState>>,
    mut root_q: Query<(&BattleMapOverlayRoot, &mut Visibility, &mut Node)>,
    mut nodes_q: Query<
        &mut Node,
        Without<BattleMapOverlayRoot>,
    >,
    mut vis_q: Query<&mut Visibility, Without<BattleMapOverlayRoot>>,
    mut imgs_q: Query<&mut ImageNode>,
    mut tfs_q: Query<&mut UiTransform>,
    mut texts_q: Query<&mut Text>,
) {
    let Ok((overlay, mut root_vis, mut root_node)) = root_q.single_mut() else {
        return;
    };
    if !map_state.open {
        *root_vis = Visibility::Hidden;
        root_node.display = Display::None;
        return;
    }
    *root_vis = Visibility::Inherited;
    root_node.display = Display::Flex;

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920.0, 1080.0), |w| Vec2::new(w.width(), w.height()));
    let scale = (win_size.x / 1920.0).min(win_size.y / 1080.0).max(0.25);

    if let (Some(vp_e), Some(map_e)) = (overlay.map_viewport_entity, overlay.map_canvas_entity)
        && let Ok([mut vp_node, mut map_node]) = nodes_q.get_many_mut([vp_e, map_e])
    {
        let vp_w = 1468.0 * scale;
        let vp_h = 1080.0 * scale;
        vp_node.width = Val::Px(vp_w);
        vp_node.height = Val::Px(vp_h);
        let sz = 1080.0 * scale * map_state.zoom.clamp(1.0, 4.0);
        map_node.width = Val::Px(sz);
        map_node.height = Val::Px(sz);
        map_node.left = Val::Px((vp_w - sz) * 0.5 + map_state.pan_offset.x * scale);
        map_node.top = Val::Px((vp_h - sz) * 0.5 + map_state.pan_offset.y * scale);
    }

    if let Some(palette_e) = overlay.palette_entity {
        BoundUiPanel::set_entity_active(
            palette_e,
            map_state.mark_palette_open,
            &mut vis_q,
            &mut nodes_q,
        );
    }
    if let Some(mark_txt) = overlay.mark_type_text
        && let Ok(mut t) = texts_q.get_mut(mark_txt)
    {
        t.0 = map_state.selected_mark_kind.label().to_owned();
    }

    if let Some(readout_e) = overlay.coords_label
        && let Ok(mut t) = texts_q.get_mut(readout_e)
    {
        let p = client
            .local_player_state()
            .map(|lp| format!("Pos ({:.0}, {:.0})", lp.pos[0], lp.pos[2]))
            .unwrap_or_else(|| "Pos (0, 0)".to_owned());
        let last_pin = map_state
            .markers
            .last()
            .map(|m| format!("\nPin #{}: {}", m.id, m.label))
            .unwrap_or_default();
        t.0 = format!(
            "{p} | Zoom {:.1}x | Markers {}/{MAX_CUSTOM_MARKERS}\nVeh: {} ({}) | Bosses: {} ({}) | Builds: {} ({}){last_pin}",
            map_state.zoom,
            map_state.markers.len(),
            client.vehicles.len(),
            if map_state.show_vehicles { "ON" } else { "OFF" },
            client
                .enemies
                .values()
                .filter(|e| e.hp > 0 && e.kind.is_world_boss())
                .count(),
            if map_state.show_bosses { "ON" } else { "OFF" },
            client.structures.len(),
            if map_state.show_structures { "ON" } else { "OFF" },
        );
    }

    // Place local player directional arrow.
    if let Some(pin_e) = overlay.player_pin
        && let Some(lp) = client.local_player_state()
    {
        let uv = world_to_map_uv(Vec2::new(lp.pos[0], lp.pos[2]), map_state.world_half_extent);
        if let Ok(mut n) = nodes_q.get_mut(pin_e) {
            n.left = Val::Percent(uv.x * 100.0);
            n.top = Val::Percent(uv.y * 100.0);
        }
        if let Ok(mut tf) = tfs_q.get_mut(pin_e) {
            tf.rotation = Rot2::radians(-lp.yaw);
        }
    }

    // Populate pooled pins: custom tactical markers first, then vehicles, bosses, structures, loot.
    let mut entries: Vec<(Vec2, &'static str, Color, f32)> = Vec::new();
    for m in &map_state.markers {
        entries.push((m.world_xz, m.kind.icon_path(), m.kind.tint(), 26.0));
    }
    if map_state.show_vehicles {
        for v in client.vehicles.values() {
            let tint = match v.kind {
                VehicleKind::GunshipHeli => Color::srgb(0.98, 0.85, 0.30),
                VehicleKind::ArmoredTank => Color::srgb(0.45, 0.88, 0.98),
                VehicleKind::CustomShopTank => Color::srgb(0.98, 0.56, 0.22),
                VehicleKind::Speedboat => Color::srgb(0.28, 0.94, 0.92),
                VehicleKind::WoodenBoat => Color::srgb(0.48, 0.92, 0.72),
                VehicleKind::OffroadJeep => Color::WHITE,
                VehicleKind::CargoTruck => Color::srgb(0.86, 0.78, 0.58),
                VehicleKind::HuracanSportsCar => Color::srgb(1.0, 0.35, 0.42),
            };
            entries.push((
                Vec2::new(v.pos.x, v.pos.z),
                "ui/affine_2026_11_17/BattleMapPanel_zaiju_che.png",
                tint,
                22.0,
            ));
        }
        if let Some(fr) = freighter_opt.as_deref().filter(|f| f.active) {
            entries.push((
                Vec2::new(fr.pos.x, fr.pos.z),
                "ui/affine_2026_11_17/BattleMapPanel_zaiju_che.png",
                Color::srgb(0.55, 0.82, 1.0),
                24.0,
            ));
        }
    }
    if map_state.show_bosses {
        for e in client.enemies.values() {
            if e.hp > 0 && e.kind.is_world_boss() {
                let tint = match e.kind {
                    EnemyKind::BossHelicopter => Color::srgb(1.0, 0.52, 0.18),
                    EnemyKind::BossTank => Color::srgb(0.96, 0.20, 0.28),
                    _ => Color::srgb(1.0, 0.36, 0.28),
                };
                entries.push((
                    Vec2::new(e.pos.x, e.pos.z),
                    "ui/affine_2026_11_17/BattleMapPanel_icon_monster.png",
                    tint,
                    28.0,
                ));
            }
        }
    }
    if map_state.show_structures {
        for s in client.structures.values() {
            let tex = match s.kind {
                BuildPieceKind::Turret | BuildPieceKind::ElectricTurret => {
                    "ui/affine_2026_11_17/BattleMapPanel_map_tb_10.png"
                }
                BuildPieceKind::Generator | BuildPieceKind::Battery => {
                    "ui/affine_2026_11_17/BattleMapPanel_lingdigui.png"
                }
                _ => "ui/affine_2026_11_17/1BattlePanel_map_lingdigui.png",
            };
            entries.push((
                Vec2::new(s.pos.x, s.pos.z),
                tex,
                Color::srgb(0.40, 0.95, 0.62),
                18.0,
            ));
        }
    }
    let _ = &configs.map_icons;

    for (idx, pin) in overlay.pin_pool.iter().enumerate() {
        if let Some((w_xz, icon_path, tint, size_px)) = entries.get(idx).copied() {
            let uv = world_to_map_uv(w_xz, map_state.world_half_extent);
            if let Ok(mut n) = nodes_q.get_mut(pin.root) {
                n.display = Display::Flex;
                n.left = Val::Percent(uv.x * 100.0);
                n.top = Val::Percent(uv.y * 100.0);
                n.width = Val::Px(size_px);
                n.height = Val::Px(size_px);
                n.margin = UiRect::all(Val::Px(-size_px * 0.5));
            }
            if let Ok(mut img) = imgs_q.get_mut(pin.icon) {
                img.image = asset_server.load(icon_path);
                img.color = tint;
            }
            if let Ok(mut in_node) = nodes_q.get_mut(pin.icon) {
                in_node.width = Val::Px(size_px);
                in_node.height = Val::Px(size_px);
            }
        } else if let Ok(mut n) = nodes_q.get_mut(pin.root) {
            n.display = Display::None;
        }
    }
    let _ = HashMap::<String, Entity>::new;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_map_uv_roundtrips_and_clamps_cleanly() {
        let half = DEFAULT_MAP_HALF_EXTENT;
        for sample in [
            Vec2::new(0.0, 0.0),
            Vec2::new(42.5, -68.0),
            Vec2::new(-180.0, 120.0),
        ] {
            let uv = world_to_map_uv(sample, half);
            let back = map_uv_to_world(uv, half);
            assert!((back - sample).length() < 0.05, "{sample:?} -> {uv:?} -> {back:?}");
        }
        let clipped = world_to_map_uv(Vec2::new(5000.0, -5000.0), half);
        assert!((clipped.x - 0.98).abs() < 1e-4);
        assert!((clipped.y - 0.02).abs() < 1e-4);
    }

    #[test]
    fn battle_map_marker_add_delete_clear_and_compass_bearing() {
        let mut st = BattleMapState::default();
        let id1 = st.add_marker(Vec2::new(30.0, -40.0), MapMarkerKind::Attack);
        assert_eq!(st.markers.len(), 1);
        assert_eq!(st.markers[0].id, id1);

        let bearing = active_compass_marker_bearing(Vec2::ZERO, 0.0, &st.markers).unwrap();
        assert_eq!(bearing.1, MapMarkerKind::Attack);
        assert!(bearing.0 > 0.2, "eastward target (+X) should point right on compass");

        assert!(st.delete_last_marker());
        assert!(st.markers.is_empty());

        for i in 0..12 {
            st.add_marker(Vec2::new(i as f32 * 5.0, 0.0), MapMarkerKind::Item);
        }
        assert_eq!(st.markers.len(), MAX_CUSTOM_MARKERS);
        st.clear_markers();
        assert!(st.markers.is_empty());
    }

    #[test]
    fn battle_map_panel_doc_prepares_cleanly_without_black_or_vending_clutter() {
        let mut doc = load_ui_panel_doc("ui_panels/BattleMapPanel.json").unwrap();
        let st = BattleMapState::default();
        prepare_battle_map_panel_doc(&mut doc, &st);
        for hidden in ["m_blackblock", "m_shouhuoji", "m_fanmaiji", "m_lookModel"] {
            assert!(
                !find_panel_node_dto(&doc.root, hidden).unwrap().active_self,
                "{hidden} must be hidden on open"
            );
        }
        let map_node = find_panel_node_dto(&doc.root, "m_Map").unwrap();
        assert_eq!(map_node.canvas_rect[2], 1080.0);
        assert_eq!(map_node.canvas_rect[3], 1080.0);
    }
}
