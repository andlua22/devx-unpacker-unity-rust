//! Native `BattleMinimap` + interactive `BattleMapPanel` with shared per-map artwork,
//! zoom/pan controls, live world markers (player, vehicles, bosses, structures, loot),
//! `cfg.MapIconCfg.json` legend filtering, and custom tactical markers synced to the compass.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::config::{
    BattleMapCfgEntry, GameConfigs, LocalizationDb, PlayerProfileSave, PlayerProfileStorage,
    resolve_assets_root,
};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    UiTextureDto,
    compute_panel_canvas_metrics, find_panel_node_dto, find_panel_node_mut, load_ui_panel_doc,
    spawn_retained_panel_into,
};
use crate::ui::widgets::{
    UiTextInput, UiTextInputChanged, attach_text_input_observers,
};
use crate::ui::alert_box::AlertMgr;
use crate::ui::map_resources::{DIE_POS_BIG_MAP, DIE_POS_MINIMAP, ResourceGroup, death_places, switch_on};
use crate::war_choice::WarChoiceState;
use crate::world_physics::{
    BuildPieceKind, EnemyKind, TerrainColliderGrid, VehicleKind, map_world_spec,
};

#[path = "map_landmarks.rs"]
pub(super) mod landmarks;
pub(crate) use landmarks::LandmarkLayer;

pub(super) const RADAR_VIEW_FRACTION: f32 = 260.0 / (2048.0 * 2.0);
pub(super) const MAP_BACKDROP: Color = Color::srgb(0.095, 0.115, 0.13);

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
    pub world_xz: Vec2,
    pub kind: MapMarkerKind,
}

/// Persistent in-game full-map & tactical marker controller resource.
#[derive(Resource)]
pub struct BattleMapState {
    pub open: bool,
    pub zoom: f32,
    pub pan_offset: Vec2,
    pub selected_mark_kind: MapMarkerKind,
    pub mark_palette_open: bool,
    /// The "buildings not maintained" check box. With no cabinet in the port,
    /// that is every building. [DESIGNED]
    pub show_structures: bool,
    /// The map settings panel lies over the map.
    pub settings_panel_open: bool,
    /// The resource list unfolded in the settings panel.
    resource_list: Option<ResourceGroup>,
    pub coord_x_text: String,
    pub coord_z_text: String,
    /// `MapCfg.offset`, added to the world's metres in the coordinates a player reads.
    pub coordinate_offset: f32,
    pub markers: Vec<CustomMapMarker>,
    pub map_id: i32,
    pub map_center_xz: Vec2,
    pub world_half_extent: f32,
    pub flip_x: bool,
    pub flip_z: bool,
    pub(crate) artwork: Option<Handle<Image>>,
    pub(super) landmarks: Vec<landmarks::Landmark>,
}

impl Default for BattleMapState {
    fn default() -> Self {
        Self::for_map(1)
    }
}

impl BattleMapState {
    pub(crate) fn landmark_uv(&self, index: usize) -> Option<Vec2> {
        self.landmarks.get(index).map(|landmark| landmark.uv)
    }

    pub fn for_map(map_id: i32) -> Self {
        let spec = map_world_spec(map_id);
        Self {
            open: false,
            zoom: 1.0,
            pan_offset: Vec2::ZERO,
            selected_mark_kind: MapMarkerKind::Attack,
            mark_palette_open: false,
            show_structures: true,
            settings_panel_open: false,
            resource_list: None,
            markers: Vec::new(),
            map_id: spec.map_id,
            map_center_xz: spec.map_center_xz,
            world_half_extent: spec.map_half_extent,
            flip_x: spec.map_flip_x,
            flip_z: spec.map_flip_z,
            artwork: None,
            landmarks: Vec::new(),
            coord_x_text: format!("{}", (-spec.spawn_xz.x) as i32),
            coord_z_text: format!("{}", spec.spawn_xz.y as i32),
            coordinate_offset: 0.0,
        }
    }

    fn apply_config_projection(&mut self, map: &BattleMapCfgEntry, source: Option<&MapArtSource>) {
        let (length, size, offset) = source.and_then(|art| art.projection.as_ref())
            .map_or((map.length, map.map_size, map.offset), |projection| (projection.length, projection.map_size, projection.offset));
        if map.id != self.map_id || map_world_spec(map.id).is_beginner_island || length <= 0.0 {
            return;
        }
        let spawn = map_world_spec(map.id).spawn_xz;
        self.coordinate_offset = map.offset;
        self.coord_x_text = format!("{}", (-spawn.x) as i32 + map.offset as i32);
        self.coord_z_text = format!("{}", spawn.y as i32 + map.offset as i32);
        let center = (length * 0.5).trunc() - offset;
        self.map_center_xz = Vec2::new(-center, center);
        self.world_half_extent = 0.5 * size.max(length);
    }

    /// The world point of the minimap's `(x,z)`, whose east is our `-x`.
    pub fn point_of_coordinates(&self, x: f32, z: f32) -> Vec2 {
        Vec2::new(self.coordinate_offset - x, z - self.coordinate_offset)
    }

    /// Converts Bevy world `(x, z)` into `[0, 1]` UV coordinates on this map's texture.
    #[inline]
    pub fn world_to_uv(&self, world_xz: Vec2) -> Vec2 {
        self.texture_uv(world_xz).clamp(Vec2::ZERO, Vec2::ONE)
    }

    pub fn texture_uv(&self, world_xz: Vec2) -> Vec2 {
        let denom = (self.world_half_extent * 2.0).max(1.0);
        let dx = (world_xz.x - self.map_center_xz.x) / denom;
        let dz = (world_xz.y - self.map_center_xz.y) / denom;
        let u = if self.flip_x { 0.5 - dx } else { 0.5 + dx };
        let v = if self.flip_z { 0.5 - dz } else { 0.5 + dz };
        Vec2::new(u, v)
    }

    pub fn radar_offset(&self, center: Vec2, point: Vec2, radius_px: f32) -> Vec2 {
        (self.texture_uv(point) - self.texture_uv(center)) * (radius_px * 2.0 / RADAR_VIEW_FRACTION)
    }

    pub fn radar_heading(&self, center: Vec2, forward: Vec2) -> Rot2 {
        let direction = self.radar_offset(center, center + forward, 1.0);
        Rot2::radians(direction.x.atan2(-direction.y))
    }

    /// Converts `[0, 1]` UV coordinates on this map's satellite texture back into Bevy world `(x, z)`.
    #[inline]
    pub fn uv_to_world(&self, uv: Vec2) -> Vec2 {
        let span = 2.0 * self.world_half_extent;
        let dx = if self.flip_x { 0.5 - uv.x } else { uv.x - 0.5 };
        let dz = if self.flip_z { 0.5 - uv.y } else { uv.y - 0.5 };
        Vec2::new(
            self.map_center_xz.x + dx * span,
            self.map_center_xz.y + dz * span,
        )
    }

    /// Adds a custom tactical marker clamped inside the active map bounds.
    pub fn add_marker(&mut self, world_xz: Vec2, kind: MapMarkerKind) {
        let min_b = self.map_center_xz - Vec2::splat(self.world_half_extent);
        let max_b = self.map_center_xz + Vec2::splat(self.world_half_extent);
        let clamped = world_xz.clamp(min_b, max_b);
        if self.markers.len() >= MAX_CUSTOM_MARKERS {
            self.markers.remove(0);
        }
        self.markers.push(CustomMapMarker {
            world_xz: clamped,
            kind,
        });
    }

    pub fn delete_last_marker(&mut self) -> bool {
        self.markers.pop().is_some()
    }

    pub fn clear_markers(&mut self) {
        self.markers.clear();
    }

    /// Shuts the map with whatever lies over it.
    /// Shuts the map with whatever lies over it.
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.mark_palette_open = false;
        self.settings_panel_open = false;
    }

    fn zoom_by(&mut self, delta: f32) {
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
    }

    /// A click on one of the check boxes. `false` when the port has nothing the
    /// box could show or hide.
    fn press_check_box(&mut self, name: &str, profile: &mut PlayerProfileSave) -> bool {
        match name {
            CHECK_STRUCTURES => self.show_structures = !self.show_structures,
            CHECK_DIE_POS => flip_switch(profile, DIE_POS_BIG_MAP),
            _ => return false,
        }
        true
    }

    fn check_box_on(&self, name: &str, profile: &PlayerProfileSave) -> bool {
        match name {
            CHECK_STRUCTURES => self.show_structures,
            CHECK_DIE_POS => switch_on(profile, DIE_POS_BIG_MAP),
            _ => false,
        }
    }
}

pub(super) const MIN_ZOOM: f32 = 1.0;
pub(super) const MAX_ZOOM: f32 = 4.0;
/// One press of the slider's buttons. [DESIGNED]
pub(super) const ZOOM_STEP: f32 = 0.5;
/// The fill's left, width and top and the handle's top at a zoom, from where
/// the prefab has them with the slider full. The fill shrinks about its middle,
/// so the middle moves down by half of what is missing.
fn slider_places([left, width, top, at]: [f32; 4], zoom: f32) -> [f32; 4] {
    let level = ((zoom - MIN_ZOOM) / (MAX_ZOOM - MIN_ZOOM)).clamp(0.0, 1.0);
    let missing = 1.0 - level;
    [
        left + width * missing * 0.5,
        width * level,
        top + 50.0 * missing,
        at + 100.0 * missing,
    ]
}

/// The zoom slider of a map panel: its fill, its handle and where the prefab has them.
pub(super) struct ZoomSlider {
    fill: Entity,
    handle: Entity,
    rest: Option<[f32; 4]>,
}

impl ZoomSlider {
    pub(super) fn of(bound: &BoundUiPanel) -> Option<Self> {
        let owner = bound.first("m_map_slide")?;
        let within = |name: &str| {
            let all = bound.all(name);
            bound.subtree_entities(owner).into_iter().find(|entity| all.contains(entity))
        };
        Some(Self { fill: within("Fill")?, handle: within("Handle")?, rest: None })
    }

    /// The slider runs from the bottom up. Its fill is a level bar that the prefab turns
    /// upright.
    pub(super) fn show<F: bevy::ecs::query::QueryFilter>(&mut self, zoom: f32, nodes: &mut Query<&mut Node, F>) {
        let percent = |value: Val| match value {
            Val::Percent(percent) => Some(percent),
            _ => None,
        };
        if self.rest.is_none()
            && let Ok([fill, handle]) = nodes.get_many_mut([self.fill, self.handle])
            && let (Some(left), Some(width), Some(top), Some(at)) =
                (percent(fill.left), percent(fill.width), percent(fill.top), percent(handle.top))
        {
            self.rest = Some([left, width, top, at]);
        }
        let Some(rest) = self.rest else {
            return;
        };
        let [left, width, top, at] = slider_places(rest, zoom);
        if let Ok(mut node) = nodes.get_mut(self.fill) {
            node.left = Val::Percent(left);
            node.width = Val::Percent(width);
            node.top = Val::Percent(top);
        }
        if let Ok(mut node) = nodes.get_mut(self.handle) {
            node.top = Val::Percent(at);
        }
    }
}

/// "Not open yet". [cfg.Strings]
const NOT_OPEN_STRING: i32 = 532;
/// "Buildings and facilities not maintained" and "death place": the boxes with
/// something to show. The others wait for tool cabinets, team mates and
/// launchers.
const CHECK_STRUCTURES: &str = "ckb_no_toolbox_build";
const CHECK_DIE_POS: &str = "ckb_die_pos";
/// The same for the minimap, in the settings panel.
const SETTING_DIE_POS: &str = "btn_die_pos";
/// The most pins the map draws.
const PINS: usize = 48;
const CHECK_BOXES: [&str; 5] = [
    "ckb_tool_box_pos",
    "ckb_team_pos",
    "ckb_die_pos",
    CHECK_STRUCTURES,
    "ckb_no_fasheqi",
];
/// Buttons of the map that have nothing behind them: teleport and the list of
/// vending machines.
const MAP_NOT_OPEN: [&str; 2] = ["btn_transfer", "btn_shouhuoji_xiala"];
/// The switches of the settings panel that the map cannot follow yet.
const SETTING_NOT_OPEN: [&str; 6] = [
    "btn_tool_box",
    "btn_second_battle",
    "btn_team_mark",
    "btn_airdrop",
    "d1",
    "d2",
];

/// A resource row of the settings panel: its list folds under it, its box turns the whole
/// group, and each button of the list one id of it.
struct ResourceRow {
    group: ResourceGroup,
    row: &'static str,
    toggle: &'static str,
    list: &'static str,
    /// In the order of the ids they turn [observed], as their captions say.
    buttons: &'static [(&'static str, i32)],
}

const RESOURCE_ROWS: [ResourceRow; 5] = [
    ResourceRow {
        group: ResourceGroup::Ore, row: "btn_main", toggle: "m_main_toggle", list: "m_mains",
        buttons: &[("btn_main_1", 10001), ("btn_main_2", 10003), ("btn_main_4", 10005),
            ("btn_main_5", 10010), ("btn_main_6", 10011)],
    },
    ResourceRow {
        group: ResourceGroup::Plant, row: "btn_plant", toggle: "btn_plant_toggle", list: "m_plants",
        buttons: &[("btn_plant_1", 3), ("btn_plant_3", 1), ("btn_plant_5", 5)],
    },
    ResourceRow {
        group: ResourceGroup::Tree, row: "btn_tree", toggle: "btn_tree_Toggle", list: "m_trees",
        buttons: &[("btn_tree_1", 1), ("btn_tree_2", 2)],
    },
    ResourceRow {
        group: ResourceGroup::Barrel, row: "btn_lajitong", toggle: "btn_lajitong_toggle", list: "m_lajitong",
        buttons: &[("btn_btn_lajitong_2", 20001), ("btn_lajitong_1", 20002), ("btn_lajitong_2", 20006)],
    },
    ResourceRow {
        group: ResourceGroup::Chest, row: "btn_xiangzi", toggle: "btn_xiangzi_toggle", list: "m_xiangzi",
        buttons: &[("btn_xiangzi_2", 20003), ("btn_xiangzi_1", 20004), ("btn_xiangzi_3", 20005)],
    },
];

impl ResourceRow {
    /// Its box is ticked while every button of its list is on.
    fn all_on(&self, profile: &PlayerProfileSave) -> bool {
        self.buttons.iter().all(|&(_, id)| self.group.shown(profile, id))
    }
}

fn flip_switch(profile: &mut PlayerProfileSave, key: &str) {
    let on = !switch_on(profile, key);
    profile.map_resources.insert(key.to_owned(), on);
}

/// What a press of `name` does to the settings panel's switches: unfolds or folds a list,
/// turns resource ids on or off, or the minimap's death place. `false` for a name that is no
/// part of them.
fn press_resource(
    name: &str,
    open: &mut Option<ResourceGroup>,
    profile: &mut PlayerProfileSave,
) -> bool {
    if name == SETTING_DIE_POS {
        flip_switch(profile, DIE_POS_MINIMAP);
        return true;
    }
    for row in &RESOURCE_ROWS {
        if name == row.row {
            *open = (*open != Some(row.group)).then_some(row.group);
        } else if name == row.toggle {
            let on = !row.all_on(profile);
            for &id in row.group.ids() {
                row.group.set_shown(profile, id, on);
            }
        } else if let Some(&(_, id)) = row.buttons.iter().find(|button| button.0 == name) {
            let on = !row.group.shown(profile, id);
            row.group.set_shown(profile, id, on);
        } else {
            continue;
        }
        return true;
    }
    false
}

#[derive(Component)]
struct BattleMapOverlayRoot {
    bound: BoundUiPanel,
    map_viewport_entity: Option<Entity>,
    map_canvas_entity: Option<Entity>,
    palette_entity: Option<Entity>,
    mark_type_text: Option<Entity>,
    /// Each check box's name and its tick.
    ticks: Vec<(&'static str, Entity)>,
    slider: Option<ZoomSlider>,
    player_pin: Option<Entity>,
    pin_pool: Vec<MapPinWidgets>,
    /// The bar of countdowns at the top of the map, and its text.
    timers: Option<(Entity, Entity)>,
}

#[derive(Component)]
struct BattleMapSettingRoot {
    bound: BoundUiPanel,
    /// The unfolded list and the switches it was drawn with.
    open: Option<ResourceGroup>,
    switches: BTreeMap<String, bool>,
}

#[derive(Clone, Copy)]
struct MapPinWidgets {
    root: Entity,
    icon: Entity,
}

/// Removes the prefab preview; the live canvas receives the selected world's image handle.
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
        // The countdowns of the air drop, the plane and the cargo ship, which
        // the port does not run yet.
        "m_refresh",
        // The opened lists of vending machines, with their sample rows.
        "m_shouhuoji_xiala",
        "m_fanmaiji_xiala",
        "m_VendingMachineBtnEF",
        "m_buildTouchSet",
        "m_kongxibiaozhi",
        "m_kongxizhuangzhi_root",
        "m_sangshishouling",
        "m_choosed",
        "m_role_sprite",
        "m_VendingMachineLine",
        "m_icons",
        "m_self_vehicle_parent",
        "m_teamMapInfos",
        "m_shouHuoJi_img",
        "m_fanzhongli_img",
        "m_tip",
        "tip_ts",
        "buff",
    ] {
        hide_all_named(&mut doc.root, hide_name);
    }

    if let Some(m_map) = find_panel_node_mut(&mut doc.root, "m_Map") {
        if let Some(UiPanelGraphicDto::RawImage { texture_key: Some(key), .. }) = m_map.graphic.take() {
            doc.textures.retain(|texture| texture.key != key);
        }
        for ch in &mut m_map.children {
            ch.active_self = false;
        }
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
            .add_systems(OnEnter(AppState::InGame), (select_battle_map, spawn_battle_map_overlay).chain())
            .add_systems(
                Update,
                (
                    handle_battle_map_inputs,
                    sync_map_setting_panel,
                    handle_battle_map_drag_and_zoom,
                    sync_battle_map_overlay,
                    landmarks::sync_landmarks,
                )
                    .chain()
                    .after(crate::ui::main_lobby::BattleSettingsSet)
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct MapProjection {
    length: f32,
    map_size: f32,
    offset: f32,
}

#[derive(serde::Deserialize)]
struct MapArtSource {
    pid: i32,
    texture: String,
    projection: Option<MapProjection>,
    landmarks: Option<landmarks::LandmarkSource>,
}

impl MapArtSource {
    fn image_path(&self) -> String { format!("ui/maps/{}.png", self.texture) }
}

fn installed_art(root: &Path, map: &BattleMapCfgEntry) -> Option<MapArtSource> {
    let world = map_world_spec(map.id);
    if world.is_beginner_island || world.map_id != map.id {
        return None;
    }
    let bytes = std::fs::read(root.join("ui/maps/sources.json")).ok()?;
    let mut sources: HashMap<i32, MapArtSource> = serde_json::from_slice(&bytes).ok()?;
    let source = sources.remove(&map.id)?;
    if source.pid != map.small_map_pid { return None; }
    root.join(source.image_path()).is_file().then_some(source)
}

pub(super) fn select_battle_map(
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    war_choice_opt: Option<Res<WarChoiceState>>,
    mut map_state: ResMut<BattleMapState>,
) {
    let active_map_id = terrain_opt
        .as_deref()
        .map(|t| t.map_id)
        .or_else(|| {
            war_choice_opt
                .as_deref()
                .and_then(|wc| wc.selected_battle.as_ref().map(|b| b.map_id))
        })
        .unwrap_or(1);
    *map_state = BattleMapState::for_map(active_map_id);
    if let Some(map) = configs.battle_maps.iter().find(|map| map.id == active_map_id) {
        let root = resolve_assets_root();
        let source = installed_art(&root, map);
        map_state.apply_config_projection(map, source.as_ref());
        if let Some(source) = source {
            map_state.artwork = Some(asset_server.load(source.image_path()));
            if let Some(data) = source.landmarks {
                map_state.landmarks = data.load(&root, map.id, &configs.map_icons, &l10n);
            }
        }
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapView { Radar, Tactical }

#[derive(Component)]
pub(crate) struct MissingMapArt;

pub(super) fn missing_art_notice(l10n: &LocalizationDb, scale: f32) -> impl Bundle {
    let text = match l10n.selected_lang_index {
        -1 => "地图纹理不可用",
        3 => "Нет текстуры карты",
        8 => "Немає текстури карти",
        _ => "Map texture unavailable",
    };
    (MissingMapArt, Pickable::IGNORE, Text::new(text), TextLayout::justify(Justify::Center),
        TextFont { font_size: FontSize::Px((16.0 * scale).max(9.0)), ..default() },
        TextColor(Color::WHITE), TextShadow::default(),
        Node { position_type: PositionType::Absolute, width: percent(100), bottom: percent(10), ..default() })
}

fn spawn_battle_map_overlay(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    windows: Query<&Window>,
    map_state: Res<BattleMapState>,
    profile: Res<PlayerProfileSave>,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/BattleMapPanel.json") else {
        warn!("BattleMapPanel.json missing; tactical map overlay unavailable");
        return;
    };
    prepare_battle_map_panel_doc(&mut doc, &map_state);

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920.0, 1080.0), |w| Vec2::new(w.width(), w.height()));
    spawn_map_setting_panel(&mut commands, &asset_server, &l10n, &profile, win_size, None, false);
    let fit_scale = compute_panel_canvas_metrics(&doc, win_size, true).scale;
    let whitelist = [
        "btn_close",
        "btn_mark_type",
        "btn_delete_mark",
        "btn_clear_marks",
        "btn_confirm_mark",
        "btn_single_mark_attack",
        "btn_single_mark_defend",
        "btn_single_mark_item",
        "btn_latter_map_setting",
        "btn_up",
        "btn_down",
    ]
    .into_iter()
    .chain(CHECK_BOXES)
    .chain(MAP_NOT_OPEN)
    .map(str::to_owned)
    .collect();
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale,
        localize_text: true,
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

                    let mut timers = None;
                    if let Some(vp) = map_viewport_entity {
                        timers = Some(spawn_timer_bar(&mut frame.commands(), vp, fit_scale));
                        if map_state.artwork.is_none() {
                            frame.commands().spawn((ChildOf(vp), missing_art_notice(&l10n, fit_scale)));
                        }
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

                    // Pins inherit the map canvas' pan and zoom.
                    let mut player_pin = None;
                    let mut pin_pool = Vec::with_capacity(48);
                    if let Some(map_e) = map_canvas_entity {
                        frame.commands().entity(map_e).insert(MapView::Tactical);
                        if let Some(handle) = map_state.artwork.as_ref() {
                            frame.commands().entity(map_e).insert(ImageNode::new(handle.clone()));
                            landmarks::spawn_layer(&mut frame.commands(), map_e, &map_state.landmarks, &asset_server);
                        } else {
                            frame.commands().entity(map_e).insert(BackgroundColor(MAP_BACKDROP));
                        }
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

                        for _ in 0..PINS {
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

                    let within = |owner: &str, name: &str| {
                        let owner = bound.first(owner)?;
                        let all = bound.all(name);
                        bound.subtree_entities(owner).into_iter().find(|e| all.contains(e))
                    };
                    let ticks = CHECK_BOXES
                        .into_iter()
                        .filter_map(|name| Some((name, within(name, "Checkmark")?)))
                        .collect();
                    let slider = ZoomSlider::of(&bound);

                    overlay_info = Some(BattleMapOverlayRoot {
                        bound,
                        map_viewport_entity,
                        map_canvas_entity,
                        palette_entity,
                        mark_type_text,
                        ticks,
                        slider,
                        player_pin,
                        pin_pool,
                        timers,
                    });
                })
                .id();
            let _ = frame_e;
        })
        .insert(
            overlay_info.expect("BattleMapOverlayRoot initialized inside child builder"),
        );
}

/// The rows of the settings panel that are shown, from the top, and the room each takes. The
/// export has no layout group on `m_radioBtns`, and leaves the tree and box rows off the
/// screen. [designed]
const SETTING_ROWS: [&str; 8] = [
    "btn_tool_box", "btn_team_mark", "btn_die_pos", "btn_main",
    "btn_plant", "btn_tree", "btn_lajitong", "btn_xiangzi",
];
const SETTING_ROW_PITCH: f32 = 57.0;
/// How far apart the buttons of the plant list are.
const LIST_PITCH: f32 = 64.0;

fn move_panel_node(node: &mut UiPanelNodeDto, by: Vec2) {
    node.canvas_rect[0] += by.x;
    node.canvas_rect[1] += by.y;
    if let Some(rect) = node.canvas_render_rect.as_mut() {
        rect[0] += by.x;
        rect[1] += by.y;
    }
    for child in &mut node.children {
        move_panel_node(child, by);
    }
}

/// Makes a node `extra` units taller downwards, whatever its pivot.
fn grow_panel_node(node: &mut UiPanelNodeDto, extra: f32) {
    node.anchored_position[1] -= extra * (1.0 - node.pivot.map_or(0.5, |pivot| pivot[1]));
    node.local_rect[3] += extra;
    node.canvas_rect[3] += extra;
    if let Some(rect) = node.canvas_render_rect.as_mut() {
        rect[3] += extra;
    }
    if let Some(size) = node.size_delta.as_mut() {
        size[1] += extra;
    }
}

/// The export leaves the tree and box rows as bare templates, with no picture behind them, on
/// their arrows, boxes or for themselves. They and their lists are drawn as the plant row is,
/// with their own captions and with the icon of their first kind. [designed]
fn dress_bare_row(doc: &mut UiPanelDoc, entry: &ResourceRow, icon: &str) {
    let Some(mut row) = find_panel_node_dto(&doc.root, "btn_plant").cloned() else { return };
    let Some(bare) = find_panel_node_mut(&mut doc.root, entry.row) else { return };
    let by = Vec2::new(
        bare.canvas_rect[0] - row.canvas_rect[0],
        bare.canvas_rect[1] - row.canvas_rect[1],
    );
    let caption = find_panel_node_dto(bare, "txt_on").and_then(|node| node.graphic.clone());
    // The list is the plant list, with a copy of its first button for each of this row's.
    if let Some(list) = row.children.iter_mut().find(|child| child.name == "m_plants")
        && let Some(template) = list.children.iter().find(|child| child.name == "btn_plant_1").cloned()
    {
        list.name = entry.list.to_owned();
        list.children = entry.buttons.iter().enumerate().filter_map(|(index, &(name, _))| {
            let own = find_panel_node_dto(bare, name)?;
            let mut button = template.clone();
            let down = index as f32 * LIST_PITCH;
            button.name = name.to_owned();
            button.anchored_position[1] -= down;
            button.local_rect[1] += down;
            move_panel_node(&mut button, Vec2::new(0.0, down));
            for part in ["txt_on", "Image (1)"] {
                if let Some(into) = find_panel_node_mut(&mut button, part) {
                    into.graphic = find_panel_node_dto(own, part).and_then(|node| node.graphic.clone());
                }
            }
            Some(button)
        }).collect();
    }
    move_panel_node(&mut row, by);
    row.name = entry.row.to_owned();
    row.anchored_position = bare.anchored_position;
    row.local_rect = bare.local_rect;
    if let Some(toggle) = find_panel_node_mut(&mut row, "btn_plant_toggle") {
        toggle.name = entry.toggle.to_owned();
    }
    if let Some(text) = find_panel_node_mut(&mut row, "txt_on") {
        text.graphic = caption;
    }
    // The picture beside the caption.
    if let Some(picture) = find_panel_node_mut(&mut row, "Image")
        .and_then(|back| back.children.iter_mut().find(|child| child.name == "Image"))
        && let Some(UiPanelGraphicDto::Image { texture_key, .. }) = picture.graphic.as_mut()
    {
        *texture_key = Some(icon.to_owned());
        doc.textures.push(UiTextureDto {
            key: icon.to_owned(),
            asset_path: Some(icon.to_owned()),
            ..Default::default()
        });
    }
    *bare = row;
}

/// Puts the rows one under another, with the list of `open` unfolded between them, and ticks
/// what is on.
fn prepare_map_setting_doc(
    doc: &mut UiPanelDoc,
    open: Option<ResourceGroup>,
    profile: &PlayerProfileSave,
) {
    hide_all_named(&mut doc.root, "open");
    for row in [
        "btn_tool_box",
        "btn_second_battle",
        "btn_team_mark",
        "btn_airdrop",
        "btn_die_pos",
    ] {
        if let Some(row) = find_panel_node_mut(&mut doc.root, row) {
            hide_all_named(row, "close");
        }
    }
    for (name, icon) in [("btn_tree", 2), ("btn_xiangzi", 21)] {
        if let Some(entry) = RESOURCE_ROWS.iter().find(|entry| entry.row == name) {
            dress_bare_row(doc, entry, &format!("ui/icons/maptb/battlepanel_map_tb_{icon}.png"));
        }
    }
    let show = |node: &mut UiPanelNodeDto, name: &str, shown: bool| {
        if let Some(node) = find_panel_node_mut(node, name) {
            node.active_self = shown;
        }
    };
    for entry in &RESOURCE_ROWS {
        let Some(row) = find_panel_node_mut(&mut doc.root, entry.row) else { continue };
        // The export marks the boxes and the buttons of a list as pressable, not the row.
        row.is_interactive = true;
        row.widget_kind = Some("Button".to_owned());
        let unfolded = open == Some(entry.group);
        show(row, entry.list, unfolded);
        show(row, "open", unfolded);
        show(row, "close", !unfolded);
        show(row, "Checkmark", entry.all_on(profile));
        for &(name, id) in entry.buttons {
            // A button's toggle switches the tick alone and leaves its box [observed].
            if let Some(on) = find_panel_node_mut(row, name).and_then(|button| find_panel_node_mut(button, "On")) {
                show(on, "Image (1)", entry.group.shown(profile, id));
            }
        }
    }

    if let Some(on) = find_panel_node_mut(&mut doc.root, SETTING_DIE_POS).and_then(|row| find_panel_node_mut(row, "On")) {
        show(on, "Image (1)", switch_on(profile, DIE_POS_MINIMAP));
    }

    let Some(first) = find_panel_node_mut(&mut doc.root, SETTING_ROWS[0]) else { return };
    let mut at = Vec2::new(first.canvas_rect[0], first.canvas_rect[1]);
    let mut bottom = at.y;
    for name in SETTING_ROWS {
        let Some(row) = find_panel_node_mut(&mut doc.root, name) else { continue };
        let by = at - Vec2::new(row.canvas_rect[0], row.canvas_rect[1]);
        row.anchored_position[0] += by.x;
        row.anchored_position[1] -= by.y;
        row.local_rect[0] += by.x;
        row.local_rect[1] += by.y;
        move_panel_node(row, by);
        bottom = at.y + row.canvas_rect[3];
        at.y += SETTING_ROW_PITCH;
        let list = RESOURCE_ROWS.iter()
            .find(|entry| entry.row == name && open == Some(entry.group))
            .and_then(|entry| find_panel_node_mut(row, entry.list));
        if let Some(list) = list {
            let end = list.children.iter()
                .map(|child| child.canvas_rect[1] + child.canvas_rect[3])
                .fold(at.y, f32::max);
            bottom = end;
            at.y = end + 4.0;
        }
    }

    // A list that reaches past the panel makes it taller; the original's scrolls. [designed]
    let Some(view) = find_panel_node_mut(&mut doc.root, "radioBtnsscp") else { return };
    let extra = bottom - (view.canvas_rect[1] + view.canvas_rect[3]);
    if extra <= 0.0 {
        return;
    }
    grow_panel_node(view, extra);
    show(view, "m_radioBtns", true);
    if let Some(rows) = find_panel_node_mut(view, "m_radioBtns") {
        grow_panel_node(rows, extra);
    }
    if let Some(back) = find_panel_node_mut(&mut doc.root, "GameObject")
        .and_then(|frame| frame.children.iter_mut().find(|child| child.name == "Image"))
    {
        grow_panel_node(back, extra);
    }
}

/// The settings panel over the map, hidden until its button is pressed.
#[allow(clippy::too_many_arguments)]
fn spawn_map_setting_panel(
    commands: &mut Commands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    profile: &PlayerProfileSave,
    win_size: Vec2,
    open: Option<ResourceGroup>,
    shown: bool,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/BattleMapSettingPanel.json") else {
        warn!("BattleMapSettingPanel.json missing; the map settings are unavailable");
        return;
    };
    prepare_map_setting_doc(&mut doc, open, profile);
    let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: metrics.scale,
        localize_text: true,
        preview_mode: false,
        hide_offscreen_nodes: true,
        interactive_whitelist: Some(
            std::iter::once("btn_close")
                .chain(SETTING_NOT_OPEN)
                .chain(RESOURCE_ROWS.iter().flat_map(|entry| {
                    [entry.row, entry.toggle].into_iter().chain(entry.buttons.iter().map(|button| button.0))
                }))
                .map(str::to_owned)
                .collect(),
        ),
        ..default()
    };
    let mut bound_panel = None;
    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            ZIndex(36),
            if shown { Visibility::Inherited } else { Visibility::Hidden },
            Pickable::default(),
            Node {
                position_type: PositionType::Absolute,
                display: if shown { Display::Flex } else { Display::None },
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|outer| {
            outer
                .spawn(Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(metrics.frame_size.x),
                    height: Val::Px(metrics.frame_size.y),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|frame| {
                    bound_panel = Some(spawn_retained_panel_into(
                        frame,
                        &doc,
                        asset_server,
                        Some(l10n),
                        &FontSource::sans_serif(),
                        &opts,
                    ));
                });
        })
        .insert(BattleMapSettingRoot {
            bound: bound_panel.expect("spawned inside the child builder"),
            open,
            switches: profile.map_resources.clone(),
        });
}

/// Shows the settings panel, and draws it anew when a list or a switch has changed.
fn sync_map_setting_panel(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    profile: Res<PlayerProfileSave>,
    windows: Query<&Window>,
    map_state: Res<BattleMapState>,
    mut root_q: Query<(Entity, &BattleMapSettingRoot, &mut Visibility, &mut Node)>,
) {
    let shown = map_state.open && map_state.settings_panel_open;
    for (entity, root, mut visibility, mut node) in &mut root_q {
        if root.open != map_state.resource_list || root.switches != profile.map_resources {
            let win_size = windows
                .iter()
                .next()
                .map_or(Vec2::new(1920.0, 1080.0), |w| Vec2::new(w.width(), w.height()));
            commands.entity(entity).despawn();
            spawn_map_setting_panel(
                &mut commands, &asset_server, &l10n, &profile, win_size, map_state.resource_list, shown,
            );
            continue;
        }
        *visibility = if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        node.display = if shown { Display::Flex } else { Display::None };
    }
}

fn on_map_canvas_click(
    click: On<PointerClick>,
    map_q: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut map_state: ResMut<BattleMapState>,
) {
    if !map_state.open || map_state.settings_panel_open || click.button == PointerButton::Middle {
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
    let world_xz = map_state.uv_to_world(uv);
    let kind = map_state.selected_mark_kind;
    map_state.add_marker(world_xz, kind);
}

#[allow(clippy::too_many_arguments)]
fn handle_battle_map_inputs(
    actions: Res<crate::settings::GameActions>,
    mut map_state: ResMut<BattleMapState>,
    mut survival: ResMut<SurvivalSessionState>,
    mut clicks: MessageReader<BoundUiClick>,
    mut text_changes: MessageReader<UiTextInputChanged>,
    overlay_q: Query<&BattleMapOverlayRoot>,
    setting_q: Query<&BattleMapSettingRoot>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut alerts: Option<ResMut<AlertMgr>>,
    mut profile: ResMut<PlayerProfileSave>,
    storage: Res<PlayerProfileStorage>,
) {
    if survival.settings_blocks_input() { clicks.clear(); text_changes.clear(); return; }
    for ev in text_changes.read() {
        match ev.tag.as_str() {
            "map_coord_x" => map_state.coord_x_text = ev.value.clone(),
            "map_coord_z" => map_state.coord_z_text = ev.value.clone(),
            _ => {}
        }
    }

    if actions.down(24) && !survival.craft_menu_open && !survival.modal_cursor {
        if map_state.open {
            map_state.close();
        } else {
            map_state.open = true;
            map_state.mark_palette_open = false;
        }
    }
    survival.map_open = map_state.open;

    let Ok(overlay) = overlay_q.single() else {
        return;
    };
    let mut not_open = false;
    let setting = setting_q.single().ok().map(|root| &root.bound.panel_name);
    for click in clicks.read() {
        let name = click.node_name.as_str();
        if Some(&click.panel_name) == setting {
            if name == "btn_close" {
                map_state.settings_panel_open = false;
            } else if press_resource(name, &mut map_state.resource_list, &mut profile) {
                if let Err(error) = profile.save_to_disk(&storage.0) {
                    warn!("the map settings were not saved: {error}");
                }
            } else {
                not_open |= SETTING_NOT_OPEN.contains(&name);
            }
            continue;
        }
        if click.panel_name != overlay.bound.panel_name || map_state.settings_panel_open {
            continue;
        }
        match name {
            "btn_close" => {
                map_state.close();
                survival.map_open = false;
            }
            "btn_latter_map_setting" => map_state.settings_panel_open = true,
            "btn_up" => map_state.zoom_by(ZOOM_STEP),
            "btn_down" => map_state.zoom_by(-ZOOM_STEP),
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
                let point = map_state.point_of_coordinates(wx, wz);
                map_state.add_marker(point, kind);
            }
            _ if CHECK_BOXES.contains(&name) => {
                not_open |= !map_state.press_check_box(name, &mut profile);
                if name == CHECK_DIE_POS && let Err(error) = profile.save_to_disk(&storage.0) {
                    warn!("the map settings were not saved: {error}");
                }
            }
            _ => not_open |= MAP_NOT_OPEN.contains(&name),
        }
    }
    if not_open && let Some(alerts) = alerts.as_mut() {
        alerts.show(configs.get_string(&l10n, NOT_OPEN_STRING, &[]));
    }
}

fn handle_battle_map_drag_and_zoom(
    mouse_btn: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mut map_state: ResMut<BattleMapState>,
) {
    if !map_state.open || map_state.settings_panel_open {
        return;
    }
    let scroll_y = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y * 0.25,
        MouseScrollUnit::Pixel => scroll.delta.y * 0.004,
    };
    if scroll_y.abs() > 0.001 {
        map_state.zoom_by(scroll_y);
    }
    if (mouse_btn.pressed(MouseButton::Left) || mouse_btn.pressed(MouseButton::Right))
        && motion.delta.length_squared() > 0.0
    {
        map_state.pan_offset += motion.delta;
        let max_pan = (1080.0 * (map_state.zoom - 1.0) * 0.5) + 180.0;
        map_state.pan_offset = map_state.pan_offset.clamp(Vec2::splat(-max_pan), Vec2::splat(max_pan));
    }
}

/// A bar over the top of the map for the countdowns, hidden until there is one.
/// Returns the bar and its text.
fn spawn_timer_bar(commands: &mut Commands, viewport: Entity, scale: f32) -> (Entity, Entity) {
    let bar = commands
        .spawn((
            ChildOf(viewport),
            Pickable::IGNORE,
            ZIndex(5),
            Node {
                position_type: PositionType::Absolute,
                display: Display::None,
                width: percent(100),
                top: percent(2),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .id();
    let text = commands
        .spawn((
            ChildOf(bar),
            Pickable::IGNORE,
            Text::default(),
            TextFont { font_size: FontSize::Px((22.0 * scale).max(11.0)), ..default() },
            TextColor(Color::WHITE),
            BackgroundColor(Color::srgba(0.05, 0.05, 0.05, 0.8)),
            Node { padding: UiRect::axes(px(12), px(4)), ..default() },
        ))
        .id();
    (bar, text)
}

/// The countdowns over the map as the original words them; `u16::MAX` = the map has none.
fn timer_line(l10n: &LocalizationDb, heli_secs: u16, airdrop_secs: u16) -> Option<String> {
    let parts: Vec<String> = [("武直倒计时 {0}", heli_secs), ("空投倒计时 {0}", airdrop_secs)]
        .into_iter()
        .filter(|&(_, secs)| secs != u16::MAX)
        .map(|(key, secs)| l10n.tr(key).replace("{0}", &format!("{:02}:{:02}", secs / 60, secs % 60)))
        .collect();
    (!parts.is_empty()).then(|| parts.join("   "))
}

#[allow(clippy::too_many_arguments)]
fn sync_battle_map_overlay(
    asset_server: Res<AssetServer>,
    windows: Query<&Window>,
    client: Res<NetClientState>,
    l10n: Res<LocalizationDb>,
    map_state: Res<BattleMapState>,
    freighter_opt: Option<Res<crate::boss_vehicles::CoastalFreighterState>>,
    mut root_q: Query<(&mut BattleMapOverlayRoot, &mut Visibility, &mut Node)>,
    mut nodes_q: Query<
        &mut Node,
        Without<BattleMapOverlayRoot>,
    >,
    mut vis_q: Query<&mut Visibility, Without<BattleMapOverlayRoot>>,
    mut imgs_q: Query<&mut ImageNode>,
    mut tfs_q: Query<&mut UiTransform>,
    mut texts_q: Query<&mut Text>,
    profile: Res<PlayerProfileSave>,
) {
    let Ok((mut overlay, mut root_vis, mut root_node)) = root_q.single_mut() else {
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

    for &(name, tick) in &overlay.ticks {
        BoundUiPanel::set_entity_active(tick, map_state.check_box_on(name, &profile), &mut vis_q, &mut nodes_q);
    }
    if let Some(slider) = &mut overlay.slider {
        slider.show(map_state.zoom, &mut nodes_q);
    }

    if let Some((bar, text)) = overlay.timers {
        let line = client
            .progress
            .as_ref()
            .and_then(|progress| timer_line(&l10n, progress.next_heli_secs, progress.next_airdrop_secs));
        if let Ok(mut node) = nodes_q.get_mut(bar) {
            node.display = if line.is_some() { Display::Flex } else { Display::None };
        }
        if let Ok(mut shown) = texts_q.get_mut(text) {
            shown.0 = line.unwrap_or_default();
        }
    }

    // Place local player directional arrow.
    if let Some(pin_e) = overlay.player_pin
        && let Some(lp) = client.local_player_state()
    {
        let uv = map_state.world_to_uv(Vec2::new(lp.pos[0], lp.pos[2]));
        if let Ok(mut n) = nodes_q.get_mut(pin_e) {
            n.left = Val::Percent(uv.x * 100.0);
            n.top = Val::Percent(uv.y * 100.0);
        }
        if let Ok(mut tf) = tfs_q.get_mut(pin_e) {
            tf.rotation = Rot2::radians(-lp.yaw);
        }
    }

    let deaths = death_places(&client, &profile, DIE_POS_BIG_MAP);
    let entries = map_pins(&map_state, &client, freighter_opt.as_deref(), deaths);
    for (idx, pin) in overlay.pin_pool.iter().enumerate() {
        if let Some((w_xz, icon_path, tint, size_px)) = entries.get(idx).copied() {
            let uv = map_state.world_to_uv(w_xz);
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
}

/// What the map marks beside the player: the placed marks first, then vehicles,
/// world bosses and structures, each with its image, tint and size.
fn map_pins(
    map_state: &BattleMapState,
    client: &NetClientState,
    freighter: Option<&crate::boss_vehicles::CoastalFreighterState>,
    death_boxes: &[[f32; 2]],
) -> Vec<(Vec2, &'static str, Color, f32)> {
    let mut entries: Vec<(Vec2, &'static str, Color, f32)> = Vec::new();
    for m in &map_state.markers {
        entries.push((m.world_xz, m.kind.icon_path(), m.kind.tint(), 26.0));
    }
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
    if let Some(fr) = freighter.filter(|f| f.active) {
        entries.push((
            Vec2::new(fr.pos.x, fr.pos.z),
            "ui/affine_2026_11_17/BattleMapPanel_zaiju_che.png",
            Color::srgb(0.55, 0.82, 1.0),
            24.0,
        ));
    }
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
    // The death places lie over the rest, and the pool's end is theirs.
    entries.truncate(PINS.saturating_sub(death_boxes.len() * 2));
    for &at in death_boxes {
        // `m_die_dropitem_pos`: its back and the picture on it.
        for (path, size) in [
            ("ui/affine_2026_11_17/BattleMapPanel__di_2_2.png", 32.0),
            ("ui/affine_2026_11_17/BattleMapPanel__tb_sw.png", 40.0),
        ] {
            entries.push((Vec2::from_array(at), path, Color::WHITE, size));
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radar_arrow_and_blip_coincide_with_satellite_texels_on_every_map() {
        for id in crate::world_physics::INSTALLED_PLAYABLE_MAP_IDS {
            let map = BattleMapState::for_map(id);
            let center = map_world_spec(id).spawn_xz;
            let radius = 97.0;
            let width = 2.0 * radius / RADAR_VIEW_FRACTION;
            let world_radius = map.world_half_extent * RADAR_VIEW_FRACTION;
            let image_corner = Vec2::splat(radius) - map.texture_uv(center) * width;
            for forward in [Vec2::X, Vec2::NEG_Y, Vec2::ONE.normalize()] {
                let landmark = center + forward * world_radius * 0.5;
                let expected = image_corner + map.texture_uv(landmark) * width;
                let offset = map.radar_offset(center, landmark, radius);
                assert!(expected.distance(Vec2::splat(radius) + offset) < 0.001);
                assert!(((map.radar_heading(center, forward) * Vec2::NEG_Y) * radius * 0.5).distance(offset) < 0.02);
                assert!(map.radar_offset(center, center + forward * world_radius * 1.5, radius).length() > radius);
            }
        }
    }

    #[test]
    fn world_map_uv_roundtrips_and_clamps_cleanly() {
        for config in crate::config::load_small_configs_for_tests().battle_maps {
            let mut map = BattleMapState::for_map(config.id);
            map.apply_config_projection(&config, installed_art(&resolve_assets_root(), &config).as_ref());
            let expected_half = [5000., 3600., 2048., 1800., 5120., 320.][(config.id - 1) as usize];
            assert_eq!(map.world_half_extent, expected_half);
            for uv in [Vec2::splat(0.5), Vec2::new(0.001, 0.999), Vec2::new(0.0, 1.0)] {
                assert!(map.world_to_uv(map.uv_to_world(uv)).distance(uv) < 0.000_01);
            }
            assert_eq!(map.world_to_uv(map.uv_to_world(Vec2::new(1.5, -1.0))), Vec2::X);
        }
    }

    #[test]
    fn battle_map_marker_add_delete_clear() {
        let mut st = BattleMapState::default();
        st.add_marker(Vec2::new(30.0, -40.0), MapMarkerKind::Attack);
        assert_eq!(st.markers.len(), 1);
        assert_eq!(st.markers[0].world_xz, Vec2::new(30.0, -40.0));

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
        assert!(map_node.graphic.is_none());
        assert!(!doc.textures.iter().any(|tex| tex.asset_path.as_deref().is_some_and(|path| path.ends_with("/Map_map.png"))));
        assert_eq!(map_node.canvas_rect[2], 1080.0);
        assert_eq!(map_node.canvas_rect[3], 1080.0);
    }

    #[test]
    fn each_shown_check_box_hides_its_icons() {
        let mut doc = load_ui_panel_doc("ui_panels/BattleMapPanel.json").unwrap();
        let mut map = BattleMapState::default();
        prepare_battle_map_panel_doc(&mut doc, &map);
        let mut client = NetClientState::default();
        client.structures.insert(
            1,
            crate::world_physics::ReplicatedStructure {
                id: 1,
                owner_id: 1,
                kind: BuildPieceKind::Wall,
                tier: 1,
                is_open: false,
                pos: Vec3::ZERO,
                rot_steps: 0,
                hp: 1,
                max_hp: 1,
            },
        );
        client.progress = Some(Box::new(crate::net::protocol::NetProgress {
            death_box: Some([5.0, 5.0]),
            ..Default::default()
        }));
        let mut profile = PlayerProfileSave::default();
        let pins = |map: &BattleMapState, profile: &PlayerProfileSave| {
            map_pins(map, &client, None, death_places(&client, profile, DIE_POS_BIG_MAP)).len()
        };
        // A wall, and a death place of two pictures.
        assert_eq!(pins(&map, &profile), 3);
        for name in CHECK_BOXES {
            let shown = find_panel_node_dto(&doc.root, name).unwrap();
            assert!(shown.active_self, "{name}");
            let on = map.check_box_on(name, &profile);
            let hides = match name {
                CHECK_STRUCTURES => 1,
                CHECK_DIE_POS => 2,
                _ => 0,
            };
            assert_eq!(map.press_check_box(name, &mut profile), hides > 0, "{name}");
            if hides > 0 {
                assert!(on && !map.check_box_on(name, &profile));
                assert_eq!(pins(&map, &profile), 3 - hides);
                map.press_check_box(name, &mut profile);
            } else {
                // Nothing to show: off, and it stays off.
                assert!(!on && !map.check_box_on(name, &profile), "{name}");
            }
            assert_eq!(pins(&map, &profile), 3, "{name}");
        }
    }

    #[test]
    fn the_zoom_slider_runs_from_the_bottom_up() {
        let rest = [-10.0, 50.0, 40.0, -8.0];
        assert_eq!(slider_places(rest, MAX_ZOOM), rest);
        // Empty, at the lower end of the track.
        assert_eq!(slider_places(rest, MIN_ZOOM), [15.0, 0.0, 90.0, 92.0]);
    }

    #[test]
    fn a_map_without_a_plane_or_helicopter_shows_no_countdown() {
        let l10n = LocalizationDb::default();
        assert_eq!(timer_line(&l10n, u16::MAX, u16::MAX), None);
        assert_eq!(timer_line(&l10n, u16::MAX, 306).as_deref(), Some("空投倒计时 05:06"));
        assert_eq!(timer_line(&l10n, 0, 306).as_deref(), Some("武直倒计时 00:00   空投倒计时 05:06"));
    }

    #[test]
    fn the_resource_switches_of_the_settings_panel() {
        let mut profile = PlayerProfileSave::default();
        let mut open = None;
        // A group's box turns all of it on, a button one id, and the box follows.
        assert!(press_resource("btn_tree_Toggle", &mut open, &mut profile));
        assert!([1, 2].into_iter().all(|id| ResourceGroup::Tree.shown(&profile, id)));
        assert!(press_resource("btn_main_1", &mut open, &mut profile));
        assert!(!ResourceGroup::Ore.shown(&profile, 10001) && ResourceGroup::Ore.shown(&profile, 10003));
        assert!(!RESOURCE_ROWS[0].all_on(&profile) && open.is_none());
        // A row unfolds its list, and folds it again.
        assert!(press_resource("btn_xiangzi", &mut open, &mut profile));
        assert_eq!(open, Some(ResourceGroup::Chest));
        // The minimap's death place is a switch of its own, apart from the big map's.
        assert!(press_resource("btn_die_pos", &mut open, &mut profile));
        assert!(!switch_on(&profile, DIE_POS_MINIMAP) && switch_on(&profile, DIE_POS_BIG_MAP));
        assert_eq!(open, Some(ResourceGroup::Chest));

        let mut doc = load_ui_panel_doc("ui_panels/BattleMapSettingPanel.json").unwrap();
        prepare_map_setting_doc(&mut doc, open, &profile);
        let on = |name: &str| find_panel_node_dto(&doc.root, name).unwrap().active_self;
        assert!(on("m_xiangzi") && !on("m_mains") && !on("m_trees"));
        let mut above = 0.0;
        for row in SETTING_ROWS {
            let top = find_panel_node_dto(&doc.root, row).unwrap().canvas_rect[1];
            assert!(top > above, "{row}");
            above = top;
        }
        for entry in &RESOURCE_ROWS {
            for name in [entry.row, entry.toggle, entry.list].into_iter().chain(entry.buttons.iter().map(|b| b.0)) {
                assert!(find_panel_node_dto(&doc.root, name).is_some(), "{name}");
            }
        }
        press_resource("btn_xiangzi", &mut open, &mut profile);
        assert_eq!(open, None);
    }

    #[test]
    fn no_debug_line_sidebar_or_fake_timers() {
        let mut doc = load_ui_panel_doc("ui_panels/BattleMapPanel.json").unwrap();
        prepare_battle_map_panel_doc(&mut doc, &BattleMapState::default());
        for timer in ["m_refresh", "m_shouhuoji_xiala", "m_fanmaiji_xiala"] {
            assert!(!find_panel_node_dto(&doc.root, timer).unwrap().active_self, "{timer}");
        }
        // The buttons with nothing behind them are still there.
        for shown in ["m_left", "m_map_slide_root", "btn_transfer", "btn_latter_map_setting"] {
            assert!(find_panel_node_dto(&doc.root, shown).unwrap().active_self, "{shown}");
        }
        let settings = load_ui_panel_doc("ui_panels/BattleMapSettingPanel.json").unwrap();
        for name in SETTING_NOT_OPEN.into_iter().chain(["btn_close"]) {
            assert!(find_panel_node_dto(&settings.root, name).is_some(), "{name}");
        }
    }

    #[test]
    fn artwork_uses_only_the_selected_config_pid_and_installed_texture() {
        let root = resolve_assets_root();
        let configs = crate::config::load_small_configs_for_tests();
        for (id, pid, stem) in [(1, 836, "map_map1"), (2, 837, "map_map2new"), (3, 290, "map_map_jd_yw"),
            (4, 357, "map_map_hldj_zw"), (5, 839, "map_map5"), (6, 602, "")] {
            let map = configs.battle_maps.iter().find(|map| map.id == id).unwrap();
            assert_eq!(map.small_map_pid, pid);
            let resolved = installed_art(&root, map);
            if id == crate::world_physics::BEGINNER_ISLAND_MAP_ID {
                assert!(resolved.is_none());
            } else {
                let source = resolved.unwrap();
                assert_eq!(source.image_path(), format!("ui/maps/{stem}.png"));
                assert_eq!(source.landmarks.is_some(), matches!(id, 1 | 2 | 5));
            }
            assert!(installed_art(&root, &BattleMapCfgEntry { small_map_pid: 838, ..map.clone() }).is_none());
        }
        assert!(installed_art(&root, &BattleMapCfgEntry { id: 97, small_map_pid: 836, ..default() }).is_none());
    }

    #[test]
    fn for_map_projects_spawn_hub_cleanly_even_without_art() {
        let assets_root = resolve_assets_root();
        for map_id in crate::world_physics::INSTALLED_PLAYABLE_MAP_IDS {
            let spec = map_world_spec(map_id);
            let st = BattleMapState::for_map(map_id);
            if let Some(path) = spec.confirm_banner_texture { assert!(assets_root.join(path).is_file(), "{path}"); }
            let uv = st.world_to_uv(spec.spawn_xz);
            assert!(
                (0.10..=0.90).contains(&uv.x) && (0.10..=0.90).contains(&uv.y),
                "map {map_id} spawn {:?} projected out of interior UV bounds: {uv:?}",
                spec.spawn_xz
            );
            let roundtrip = st.uv_to_world(uv);
            assert!(
                (roundtrip - spec.spawn_xz).length() < 0.5,
                "map {map_id} UV roundtrip drift: {:?} -> {uv:?} -> {roundtrip:?}",
                spec.spawn_xz
            );
        }
    }
}
