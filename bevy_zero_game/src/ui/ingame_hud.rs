//! LoadingScene transition screen (native BattleLoadingPanel + battle resource readiness) and
//! Phase 3+ Pure-Bevy 1:1 native `BattlePanel` HUD (`m_kedu` compass, `m_map` native radar,
//! `xue_je_fs` vitals, `xia` native hotbar/build bar, `m_buildBaseBtns` contextual operations,
//! `m_shuixia` underwater O2 HUD, `m_boss_headInfo`, and `BagAndBuildPanel` crafting overlay).

use std::collections::{BTreeMap, HashSet};

use bevy::ecs::system::SystemParam;
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use bevy::ui_render::prelude::MaterialNode;
use bevy::ui_widgets::{Activate, Button, observe};

use crate::audio_mgr::{AudioManager, SoundEffectMgr};
use crate::bag_mgr::{BagMgr, BagSelection, BagUseOutcome, BagZone};
use crate::sim::gear::ARMOUR_SLOTS;
use crate::battle_sc_mgr::BattleScMgr;
use crate::builder_manager::{
    BuilderManagerState, BuilderOpKind, PlacementStock, device_part, held_devices, part_ops, part_shortage,
    perform_builder_operation, use_device_slot,
};
use crate::config::{
    DrawingCfgEntry, GameConfigs, LocalizationDb, PlayerProfileSave, resolve_assets_root,
};
use crate::crafting::{CraftCatalog, CraftContext};
use crate::effect_mgr::EffectMgr;
use crate::ingame::{DemolishAsked, ObjectMenuAsked};
use crate::ported::cfg::do_button_cfg;
use crate::ported::runtime::OpenPortedAbout;
use crate::net::protocol::{
    BagAction, OP_DEMOLISH_BUILD, OP_REPAIR_BUILD, OP_ROTATE_BUILD, OP_UPGRADE_BUILD,
};
use crate::net::transport::{NetClientState, NetServerHandle};
use crate::sim::ids::part_id;
use crate::states::{AppState, InGameRoot, LoadingSceneUiRoot};
use crate::survival::{BagBuildTab, HotbarItem, SurvivalSessionState};
use crate::ui::aim_info::{AimPanel, update_aim_panel};
use crate::ui::battle_map::{BattleMapState, active_compass_marker_bearing};
use crate::ui::panel_loader::{
    AspectFitIcon, BoundUiClick, BoundUiPanel, UiPaletteButton, UiPanelDoc, UiPanelGraphicDto,
    UiPanelNodeDto, UiRetainedOptions, apply_panel_default_view_rules, compute_panel_canvas_metrics,
    compute_panel_fit_scale, find_panel_node_mut, load_ui_panel_doc, shift_node_subtree,
    spawn_fullscreen_backdrop, spawn_retained_panel_into, spawn_retained_panel_stage,
    strip_rich_text_tags,
};
use crate::ui::widgets::UiFilledBar;
use crate::world_physics::{BuildPieceKind, EnemyKind, VehicleKind};

#[path = "native_bag.rs"]
mod native_bag;
#[path = "native_crafting.rs"]
mod native_crafting;
#[path = "object_menu.rs"]
mod object_menu;
#[path = "radar.rs"]
mod radar;
pub(crate) use native_crafting::show_drawing;
use native_crafting::{
    spawn_crafting_panel, update_crafting_panel, update_crafting_quantity_input,
};

#[derive(Resource, Default)]
struct LoadingSceneTimer(f32);

#[derive(Component)]
struct CrosshairPromptText;

#[derive(Component)]
struct CraftOverlayRoot;

#[derive(Component)]
struct BattleLiveHudLayer;

#[derive(Resource, Default)]
struct CraftUiCatalog {
    catalog: CraftCatalog,
    icons: BTreeMap<i32, String>,
}

#[derive(Component)]
struct CrosshairHintPill;

#[derive(Component, Clone, Copy)]
struct MinimapBlip(usize);

#[derive(Component)]
struct MinimapPlayerArrow;

#[derive(Component)]
struct MinimapViewport;

#[derive(Component)]
struct ScopeReticleOverlay;

#[derive(Component)]
struct ScopeReticleImage;

#[derive(Component)]
struct ScopeRangeText;

#[derive(Component)]
struct BuildSubBarRoot;

#[derive(Component, Clone, Copy)]
struct BuildSubTile {
    kind: BuildPieceKind,
}

/// The `m_operatesPanel` entities that follow the aimed structure.
#[derive(Component, Default)]
struct OperatesPanel {
    root: Option<Entity>,
    /// Upgrade, Move, Rotate, Demolish and Repair of the hammer's column, shown as the part has
    /// them.
    part_rows: [Option<Entity>; 5],
    /// `m_buildBaseBtns`, the hammer's column.
    hammer: Option<Entity>,
    /// Its buttons, top to bottom.
    hammer_buttons: Vec<Entity>,
    /// `m_buildoperatesbtns`, the object's column, over the same place.
    object: object_menu::ObjectColumn,
}

/// The operate buttons whose key works in build mode: the button's text, its
/// name and its cfg.PCKeyCodeCfg action.
#[derive(Component)]
struct OperateKeyLabels(Vec<(Entity, Option<&'static str>, i32)>);

#[derive(Component)]
struct NativeBattlePanelHolder {
    bound: BoundUiPanel,
    frame_scale: f32,
    frame_aspect: f32,
    scope_lens_mat: Handle<crate::game_shaders::ScopeLensUiMaterial>,
    compass_strip: Option<Entity>,
    compass_marker_root: Option<Entity>,
    compass_marker_bg: Option<Entity>,
    compass_marker_icon: Option<Entity>,
    hp_fill: Option<Entity>,
    hp_text: Option<Entity>,
    hunger_fill: Option<Entity>,
    hunger_text: Option<Entity>,
    water_fill: Option<Entity>,
    water_text: Option<Entity>,
    game_time_text: Option<Entity>,
    day_icon: Option<Entity>,
    night_icon: Option<Entity>,
    heli_has_icon: Option<Entity>,
    underwater_root: Option<Entity>,
    oxygen_fill: Option<Entity>,
    oxygen_text: Option<Entity>,
    water_depth_text: Option<Entity>,
    boss_root: Option<Entity>,
    boss_name_text: Option<Entity>,
    boss_hp_fill: Option<Entity>,
    build_types_root: Option<Entity>,
    build_limit_root: Option<Entity>,
    build_root_num_text: Option<Entity>,
    build_part_num_text: Option<Entity>,
    bag_items_root: Option<Entity>,
    free_build_btn: Option<Entity>,
    free_build_on: Option<Entity>,
    free_build_off: Option<Entity>,
    change_btn_light: Option<Entity>,
    exp_fill: Option<Entity>,
    level_text: Option<Entity>,
    radiation_root: Option<Entity>,
    radiation_text: Option<Entity>,
    boss_head_icon: Option<Entity>,
    crosshair_root: Option<Entity>,
    crosshair_arms: [Option<Entity>; 4],
    /// The arms of the gun's crosshair and the point shown without one.
    crosshair_gun: Option<Entity>,
    crosshair_point: Option<Entity>,
    hit_marker: Option<Entity>,
    pack_rate_text: Option<Entity>,
    /// The craft gears on the backpack button, shown while something is made.
    pack_slider: Option<Entity>,
    pack_fill: Option<Entity>,
    item_icons: [Option<Entity>; 7],
    item1_gun_info: Option<Entity>,
    item1_blue_pips: [Option<Entity>; 5],
    item_highlights: [Option<Entity>; 7],
    item_nums: [Option<Entity>; 7],
    drink_btn: Option<Entity>,
    drink_fresh: Option<Entity>,
    drink_sea: Option<Entity>,
    heat_root: Option<Entity>,
    heat_desc: Option<Entity>,
    heat_values: Vec<Entity>,
    heat_detail: Option<Entity>,
}

#[allow(dead_code)]
#[derive(Component, Clone, Copy)]
enum InGameHudAction {
    ToggleCraftMenu,
    SelectBagBuildTab(BagBuildTab),
    ToggleMapOverlay,
    DisconnectToLobby,
    SaveBaseNow,
    SelectCraftRecipe(i32),
    AdjustCraftQuantity(i32),
    MaxCraftQuantity,
    SelectCraftPrimary(i32),
    SelectCraftSecondary(i32),
    SelectCraftQueue(usize),
    CancelCraftQueue,
    LearnCraftDrawing,
    AcquireCraftDrawing,
    SubmitCraftRecipe,
    BagSelectSlot(BagSelection),
    BagCloseDesc,
    BagUseSelected,
    BagEquipSelected,
    BagToShortcut,
    BagOutShortcut,
    BagToggleCoffer,
    BagToggleCofferExpand,
    BagSplitSelected,
    BagCombineStacks,
    BagDiscardSelected,
    BagOneKeyEquip,
    BagFindUse,
    CraftProductInfo,
    CraftMaterialInfo(usize),
    ToggleCraftUseFilter,
    SelectBuildPiece(BuildPieceKind),
    /// A cell of the Device row.
    SelectDevice(i32),
}

/// Registers UI systems for `LoadingScene` and 1:1 native `BattlePanel` HUD overlays.
pub struct InGameHudPlugin;

impl Plugin for InGameHudPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(crate::ui::battle_chat::BattleChatPlugin)
            .add_plugins(crate::ui::bag_toasts::BagToastsPlugin)
            .add_plugins(crate::ui::death_feed::DeathFeedPlugin)
            .init_resource::<LoadingSceneTimer>()
            .init_resource::<CraftUiCatalog>()
            .init_resource::<object_menu::ObjectMenu>()
            .init_resource::<object_menu::RowNames>()
            .add_message::<DemolishAsked>()
            .add_message::<ObjectMenuAsked>()
            .add_systems(OnEnter(AppState::LoadingScene), spawn_loading_scene_ui)
            .add_systems(
                Update,
                update_loading_scene_ui
                    .after(crate::battle::BattleLoadingSet::Readiness)
                    .run_if(in_state(AppState::LoadingScene)),
            )
            .add_systems(OnEnter(AppState::InGame), spawn_ingame_hud.after(super::battle_map::select_battle_map))
            .add_systems(OnExit(AppState::InGame), object_menu::forget_object_menu)
            .add_systems(
                Update,
                (
                    handle_native_battle_panel_clicks,
                    handle_ingame_message_box_results,
                    bridge_survival_banner_to_alert_box,
                    update_ingame_survival_widgets,
                    super::use_time::update,
                    super::save_self::update,
                    super::pick_list::update,
                    super::skill_button::update,
                    (
                        object_menu::open_and_shut_object_menu,
                        object_menu::click_object_menu,
                        object_menu::ask_demolish,
                        object_menu::answer_demolish,
                        update_operates_panel,
                        update_aim_panel,
                        update_device_row,
                        mark_build_category,
                        object_menu::update_object_menu,
                    )
                        .chain(),
                    update_operate_key_labels,
                    sync_battle_live_hud_visibility,
                    radar::update_background,
                    update_battle_minimap_blips,
                    update_crafting_quantity_input,
                    update_crafting_panel,
                    native_bag::update_bag_panel,
                    announce_discard,
                )
                    .chain()
                    .after(crate::ui::main_lobby::BattleSettingsSet)
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

fn spawn_loading_scene_ui(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    windows: Query<&Window>,
    mut timer: ResMut<LoadingSceneTimer>,
) {
    timer.0 = 0.0;
    let doc = load_ui_panel_doc("ui_panels/BattleLoadingPanel.json").ok();
    let font_source = FontSource::sans_serif();
    let win_size = windows
        .iter()
        .next()
        .map(|w| Vec2::new(w.width(), w.height()))
        .unwrap_or(Vec2::new(1280.0, 720.0));
    let ref_w = doc
        .as_ref()
        .map(|d| d.reference_width.max(64.0))
        .unwrap_or(1920.0);
    let ref_h = doc
        .as_ref()
        .map(|d| d.reference_height.max(64.0))
        .unwrap_or(1080.0);
    let fit_scale = compute_panel_fit_scale(ref_w, ref_h, win_size, true);

    let backdrop = crate::ui::loading_panel::select_load_panel_backdrop(&configs, true);

    let mut bound_panel = None;
    let root_e = commands
        .spawn((
            LoadingSceneUiRoot,
            DespawnOnExit(AppState::LoadingScene),
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|outer| {
            spawn_fullscreen_backdrop(
                outer,
                &asset_server,
                None,
                Color::srgb(0.03, 0.05, 0.08),
                0.0,
            );
            if let Some(ref panel_doc) = doc {
                let mut opts = UiRetainedOptions {
                    fullscreen: true,
                    viewport_size: Some(win_size),
                    fit_scale,
                    localize_text: true,
                    preview_mode: false,
                    ..default()
                };
                apply_panel_default_view_rules(
                    "BattleLoadingPanel",
                    Some(&l10n),
                    Some(&configs),
                    &mut opts,
                );
                let (_stage_e, bound) = spawn_retained_panel_stage(
                    outer,
                    panel_doc,
                    &asset_server,
                    Some(&l10n),
                    &font_source,
                    fit_scale,
                    &opts,
                );
                bound_panel = Some(bound);
            }
        })
        .id();

    if let Some(bound) = bound_panel {
        if let Some(bg_e) = bound.first("m_bg") {
            let mut img = ImageNode::new(asset_server.load(backdrop)).with_color(Color::WHITE);
            img.image_mode = NodeImageMode::Stretch;
            commands.entity(bg_e).insert(img);
        }
        commands.entity(root_e).insert(bound);
    }
}

#[allow(clippy::too_many_arguments)]
fn update_loading_scene_ui(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mut timer: ResMut<LoadingSceneTimer>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut client: ResMut<NetClientState>,
    load: Res<crate::battle::BattleLoadState>,
    capture_hold: Option<Res<crate::ui::loading_panel::BattleLoadingCaptureHold>>,
    mut next_state: ResMut<NextState<AppState>>,
    bound_q: Query<&BoundUiPanel, With<LoadingSceneUiRoot>>,
    mut text_q: Query<&mut Text>,
    mut nodes: Query<&mut Node>,
    mut bars: Query<&mut UiFilledBar>,
) {
    timer.0 += time.delta_secs();

    if keys.just_pressed(KeyCode::Escape) {
        client.disconnect();
        next_state.set_if_different(AppState::MainLobby);
        return;
    }

    if let Ok(bound) = bound_q.single() {
        if let Some(fill) = bound.first("Fill") {
            BoundUiPanel::set_slider_fill(fill, load.fraction, &mut nodes, &mut bars);
        }
        if let Some(percent) = bound.game_object_slot(5) {
            bound.set_entity_text(
                percent,
                &format!("{:.2}%", load.fraction.clamp(0.0, 1.0) * 100.0),
                &mut text_q,
            );
        }
        if let Some(error) = &load.error {
            bound.set_text(
                "txt_tips",
                &format!("{error}\nEsc: return to lobby"),
                &mut text_q,
            );
        }
    }

    if load.error.is_none()
        && !configs.battle_loading_tips.is_empty()
        && let Ok(bound) = bound_q.single()
    {
        let weighted: Vec<&str> = configs
            .battle_loading_tips
            .iter()
            .filter(|t| t.weight > 0.0)
            .map(|t| t.content.as_str())
            .collect();
        let raw_tip = if !weighted.is_empty() {
            let idx = ((timer.0 / 3.5) as usize) % weighted.len();
            weighted[idx]
        } else {
            &configs.battle_loading_tips[0].content
        };
        let tip = strip_rich_text_tags(l10n.tr(raw_tip));
        bound.set_text("txt_tips", &tip, &mut text_q);
    }

    if !capture_hold.as_deref().is_some_and(|hold| hold.0)
        && load.phase == crate::battle::BattleLoadPhase::Ready
    {
        next_state.set_if_different(AppState::InGame);
    }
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

fn move_down(node: &mut UiPanelNodeDto, by: f32) {
    node.canvas_rect[1] += by;
    if let Some(rect) = &mut node.canvas_render_rect {
        rect[1] += by;
    }
    for child in &mut node.children {
        move_down(child, by);
    }
}

/// How the battle HUD spawns `BattlePanel`: only the named nodes take a click.
pub fn battle_panel_options(win_size: Vec2, fit_scale: f32) -> UiRetainedOptions {
    let whitelist = HashSet::from([
        "btn_zhizao".to_owned(),
        "btn_pack".to_owned(),
        "btn_changeButton".to_owned(),
        "btn_freeBuildModel".to_owned(),
        "btn_kaijing".to_owned(),
        "btn_drinkWater".to_owned(),
        "btn_skill".to_owned(),
        "m_reneng".to_owned(),
        "btn_setting".to_owned(),
        "m_Item1".to_owned(),
        "m_Item2".to_owned(),
        "m_Item3".to_owned(),
        "m_Item4".to_owned(),
        "m_Item5".to_owned(),
        "m_Item6".to_owned(),
        "m_Item7".to_owned(),
        "btn_fundation".to_owned(),
        "btn_wall".to_owned(),
        "btn_floor".to_owned(),
        "btn_stair".to_owned(),
        "btn_window".to_owned(),
        "btn_null".to_owned(),
        "btn_obstacle".to_owned(),
        "btn_lantu".to_owned(),
        "btn_opUp".to_owned(),
        "btn_opRotate".to_owned(),
        "btn_opDestory".to_owned(),
        "btn_opRepair".to_owned(),
        "btn_opChangeSkin".to_owned(),
        "btn_opMove".to_owned(),
        // The rows of the object menu, `m_buildoperatesbtns`.
        "b".to_owned(),
        "btn_chat".to_owned(),
        "btn_quckChat".to_owned(),
    ]);
    UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale,
        localize_text: false,
        preview_mode: false,
        hide_offscreen_nodes: true,
        interactive_whitelist: Some(whitelist),
        ..default()
    }
}

/// The buttons of `m_buildPartTypes` with their words; the first seven stand at the index of
/// their category in `HotbarItem::BUILD_CATEGORY_PIECES`.
const BUILD_CATEGORY_BUTTONS: [(&str, &str); 8] = [
    ("btn_fundation", "地基"),
    ("btn_wall", "墙壁"),
    ("btn_window", "门窗"),
    ("btn_stair", "楼梯"),
    ("btn_floor", "天花板"),
    ("btn_obstacle", "路障"),
    ("btn_null", "设备"),
    // Blueprints are no category of ours, so it is never marked.
    ("btn_lantu", "蓝图"),
];

/// The light tile (the toggle's `Checkmark`) and the word of every category button, each with
/// the category that shows it.
#[derive(Component)]
struct BuildCategoryMarks(Vec<(usize, Entity)>);

impl BuildCategoryMarks {
    fn bind(panel: &BoundUiPanel) -> Self {
        Self(
            BUILD_CATEGORY_BUTTONS
                .iter()
                .enumerate()
                .flat_map(|(category, (button, _))| {
                    ["Background/Checkmark", "Text"].into_iter().filter_map(move |child| {
                        let path = format!("m_root/m_zhu/xia/build/m_buildPartTypes/{button}/{child}");
                        panel.by_canvas_path(&path).map(|mark| (category, mark))
                    })
                })
                .collect(),
        )
    }
}

/// As the toggles of the original: the light tile and the word only on the chosen category.
fn mark_build_category(
    survival: Res<SurvivalSessionState>,
    marks: Query<&BuildCategoryMarks>,
    mut vis: Query<&mut Visibility>,
    mut nodes: Query<&mut Node>,
) {
    let lit = (survival.build_mode && !survival.category_closed).then_some(survival.active_build_cat);
    for &(category, mark) in marks.iter().flat_map(|marks| &marks.0) {
        BoundUiPanel::set_entity_active(mark, lit == Some(category), &mut vis, &mut nodes);
    }
}

/// The category buttons in the original's words, in the language of the game.
fn name_build_categories(doc: &mut UiPanelDoc, l10n: &LocalizationDb) {
    for (button, key) in BUILD_CATEGORY_BUTTONS {
        if let Some(button) = find_panel_node_mut(&mut doc.root, button) {
            set_node_text(button, "Text", l10n.tr(key));
        }
    }
}

/// Hides everything under `node` that is not `keep`, a child of it or on the way to it; says
/// whether `node` leads to it.
fn keep_only(node: &mut UiPanelNodeDto, keep: &str) -> bool {
    if node.name == keep {
        return true;
    }
    let mut leads = false;
    for child in &mut node.children {
        if keep_only(child, keep) {
            leads = true;
        } else {
            child.active_self = false;
        }
    }
    leads
}

/// Puts the key of the roll under its button, in the words of its cooldown number.
fn name_the_roll_key(button: &mut UiPanelNodeDto) {
    let Some(mut key) = find_panel_node_mut(button, "txt_skillCD").map(|node| node.clone()) else {
        return;
    };
    key.name = "txt_skillKey".into();
    let [x, y, w, h] = button.canvas_rect;
    key.canvas_rect = [x, y + h - 8.0, w, 28.0];
    key.canvas_render_rect = Some(key.canvas_rect);
    if let Some(UiPanelGraphicDto::Text { ref mut text, ref mut font_size, .. }) = key.graphic {
        (*text, *font_size) = ("X".to_owned(), 24.0);
    }
    button.children.push(key);
}

/// Puts the words of the drink hint and of the warmth tooltip in the game's language, and the
/// bound key where the prefab has a stand-in.
fn name_needs_nodes(doc: &mut UiPanelDoc, l10n: &LocalizationDb, key: &str) {
    fn translate(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
        if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic {
            *text = l10n.tr(text).to_owned();
        }
        for child in &mut node.children {
            translate(child, l10n);
        }
    }
    if let Some(desc) = find_panel_node_mut(&mut doc.root, "m_heat_desc") {
        translate(desc, l10n);
    }
    if let Some(button) = find_panel_node_mut(&mut doc.root, "btn_drinkWater")
        && let Some(hint) = find_panel_node_mut(button, "pc")
    {
        set_node_text(hint, "txt", key);
        translate(hint, l10n);
        // [designed] Under the button: the prefab's place covers the drop of water.
        move_down(hint, 62.0);
    }
}

/// Prepares `BattlePanel.json` for clean PC desktop gameplay: hides `BlackBase`, mobile touch
/// virtual joysticks/buttons (`m_TouchPad`, `yaogan`, `Shoot`, `m_swimPanel`, etc.), damage flashes,
/// inactive status banners, and initializes hotbar slots `m_Item1..m_Item7` + vitals sliders.
pub fn prepare_battle_panel_doc(doc: &mut UiPanelDoc) {
    // These take their click on a child image, which the whitelist does not name. The Skin
    // button is also written as not interactable.
    for name in ["btn_setting", "btn_quckChat", "btn_opChangeSkin", "btn_opMove", "m_reneng"] {
        if let Some(button) = find_panel_node_mut(&mut doc.root, name) {
            button.is_interactive = true;
            button.widget_kind = Some("Button".into());
        }
    }
    // Of the touch controls on the right, only the roll's button is for a mouse too.
    if let Some(shoot) = find_panel_node_mut(&mut doc.root, "Shoot") {
        keep_only(shoot, "btn_skill");
    }
    // [designed] The original has no key for it on a keyboard; ours is named under the button.
    if let Some(button) = find_panel_node_mut(&mut doc.root, "btn_skill") {
        name_the_roll_key(button);
    }
    for hide_name in [
        "BlackBase",
        "m_TouchPad",
        "yaogan",
        "jing",
        "btn_HelpOther",
        "m_skillDuration",
        "m_swimPanel",
        "m_dolphinBtns",
        "m_qiuqian",
        "m_reduceHpFull",
        "m_reduceHpFullWhite",
        "m_xueDir",
        "m_ReduceHpImage",
        "m_PulmonaryPanel",
        "TeamPlayerName",
        "txt_PlayerPos",
        "btn_Gm",
        "btn_GmCommunity",
        "m_stealthGrassTips",
        "m_excapeCoolDown",
        "m_enterEscape",
        "m_monsterTime",
        "m_qiangzhan",
        "m_quick_mark_style",
        "m_quickMarks",
        "btn_quicklook",
        "btn_MarketProfit",
        "btn_expCard",
        "btn_diuShiDongXi",
        "btn_WardRank",
        "btn_killrank",
        "btn_baseBossTime",
        "btn_penqi",
        "btn_competitionScoreRank",
        "zi_dong_cai_ji",
        "btn_seflAim",
        "btn_czwrj",
        "btn_quick_mark",
        "m_shengyin",
        "m_leftTop",
        "m_kills",
        "exp_huo_qu",
        "you_xiao_tiem_tip",
        "tip_shang",
        "m_lingdiguibuzu",
        "m_yuyin_xiangguan",
        "m_gme",
        "btn_competitionLeaveWord",
        "fs",
        "m_plantFinishTimeSlider",
        "btn_operate",
        "m_buildChilds",
        "scp_bagBuilds",
        "btn_getWater",
        "m_newbee_effect",
        "xiuli",
        "m_durationSlider",
        "m_bind",
        "m_baohu",
        "m_cornorIcon",
        "m_myarmorSlilder",
        "btn_smartHp",
        "btn_smartFood",
        "btn_smartWater",
        "m_reduceHp10",
        "m_reduceHp",
        "m_addHp",
        "m_jieEffect",
        "m_waerEffect",
        "m_swim_fuel",
        "m_nightIcon",
        "m_nightDi",
        "m_huanghunDi",
        "m_qingchenDi",
        "m_airDrop_Mark",
        "m_freighter_mark",
        "m_helicopter_no",
        "shanghai",
        "m_zhunxing2",
        "m_zhunxing3",
        "m_zhunxing4",
        "m_levelupTips",
        "m_Upgrade_effect",
        "m_boss_battery_sli",
        "m_boss_energySlider",
        "m_OriginalCivilizationMode",
        "m_IndustrialCivilizationMode",
        "m_ModernCivilizationMode",
        "btn_civi",
        "btn_civi_new",
        "btn_baseUpgrade",
        "btn_Baserank",
        "btn_help",
    ] {
        hide_all_named(&mut doc.root, hide_name);
    }
    if let Some(hit) = find_panel_node_mut(&mut doc.root, "m_shanghaizhunxing") {
        hit.active_self = false;
    }
    for slot_name in [
        "m_Item2", "m_Item3", "m_Item4", "m_Item5", "m_Item6", "m_Item7",
    ] {
        if let Some(slot_node) = find_panel_node_mut(&mut doc.root, slot_name) {
            hide_all_named(slot_node, "m_gunInfo");
        }
    }
    if let Some(exp_tiao) = find_panel_node_mut(&mut doc.root, "m_exp_tiao")
        && let Some(fill) = find_panel_node_mut(exp_tiao, "Fill")
        && let Some(UiPanelGraphicDto::Image { ref mut color, .. }) = fill.graphic
    {
        *color = [0.28, 0.78, 0.98, 0.95];
    }

    if let Some(map) = find_panel_node_mut(&mut doc.root, "m_map") {
        hide_all_named(map, "m_StencilMask");
        if let Some(view) = find_panel_node_mut(map, "ditu") { view.children.clear(); }
    }

    // Remove duplicate shortcut badge node inside `m_buildBaseBtns` (`pc`) and keep crisp text labels.
    if let Some(btns) = find_panel_node_mut(&mut doc.root, "m_buildBaseBtns") {
        hide_all_named(btns, "pc");
        for (btn_name, label, show) in [
            ("btn_opUp", "Upgrade", true),
            ("btn_opMove", "Move", true),
            ("btn_opRotate", "Rotate", true),
            ("btn_opDestory", "Demolish", true),
            ("btn_opRepair", "Repair", true),
            ("btn_opChangeSkin", "Skin", true),
            ("btn_installEwall", "", false),
            ("btn_desotryEwall", "", false),
            ("btn_removeEwall", "", false),
            // The original's column never gets a pick-up row: Move stands where it was.
            ("btn_opRecycle", "", false),
            ("btn_opHideCollider", "", false),
            ("btn_opShowCollider", "", false),
        ] {
            if let Some(btn) = find_panel_node_mut(btns, btn_name) {
                btn.active_self = show;
                if show {
                    set_node_text(btn, "Text", label);
                }
            }
        }
    }

    // The dump left the face of the Skin button far above its place, where the offscreen
    // rule of the spawner drops it: put it back on the button.
    if let Some(button) = find_panel_node_mut(&mut doc.root, "btn_opChangeSkin") {
        let top = button.canvas_rect[1];
        for face in &mut button.children {
            // As far under the top of the button as the faces of the other buttons are.
            move_down(face, top + 2.5 - face.canvas_rect[1]);
        }
    }

    object_menu::prepare_object_menu(doc);

    // Nothing in the port has a shield or shows a battery over the crosshair.
    if let Some(head) = find_panel_node_mut(&mut doc.root, "m_headInfo") {
        hide_all_named(head, "m_energySlider");
        hide_all_named(head, "m_battery_sli");
        set_node_text(head, "txt_player_name", "");
    }

    // Initialize clean fill heights & crisp fill colors inside HP / Hunger / Water sliders.
    // Note: BattlePanel.json fill rects already share top-left anchors inside their frames.
    for (fill_name, col, w, h) in [
        ("m_mybloodFillImage", [0.22, 0.84, 0.44, 0.92], 160.6, 29.7),
        ("m_myhungerFillImage", [0.92, 0.64, 0.22, 0.90], 161.1, 30.3),
        ("m_myWaterFillImage", [0.24, 0.72, 0.96, 0.90], 161.3, 30.8),
    ] {
        if let Some(fill) = find_panel_node_mut(&mut doc.root, fill_name) {
            fill.canvas_rect[2] = w;
            fill.canvas_rect[3] = h;
            if let Some(ref mut rr) = fill.canvas_render_rect {
                rr[2] = w;
                rr[3] = h;
            }
            if let Some(UiPanelGraphicDto::Image { ref mut color, .. }) = fill.graphic {
                *color = col;
            }
        }
    }
    if let Some(tmp_fill) = find_panel_node_mut(&mut doc.root, "m_mybloodtmpFillImage") {
        tmp_fill.active_self = false;
    }
    set_node_text(&mut doc.root, "txt_mybloodNum", "100/100");
    set_node_text(&mut doc.root, "txt_hunger", "100/500");
    set_node_text(&mut doc.root, "txt_bodyWater", "100/500");
    set_node_text(&mut doc.root, "txt_gameTime", "12:30");

    if let Some(boss) = find_panel_node_mut(&mut doc.root, "m_boss_headInfo")
        && let Some(bg) = find_panel_node_mut(boss, "m_boss_BloodFill2")
        && let Some(UiPanelGraphicDto::Image { ref mut color, .. }) = bg.graphic
    {
        *color = [0.92, 0.24, 0.22, 0.95];
    }

    for index in 1..=7 {
        if let Some(slot) = find_panel_node_mut(&mut doc.root, &format!("m_Item{index}")) {
            if let Some(icon) = find_panel_node_mut(slot, "m_icon") {
                icon.active_self = true;
                if let Some(UiPanelGraphicDto::Image { texture_key, color, .. }) = &mut icon.graphic {
                    *texture_key = None;
                    *color = [0.0; 4];
                }
            }
            if let Some(label) = find_panel_node_mut(slot, "txt_num")
                && let Some(UiPanelGraphicDto::Text { text, .. }) = &mut label.graphic { text.clear(); }
        }
    }

    // The blueprint button has no key, so no key badge.
    if let Some(btn) = find_panel_node_mut(&mut doc.root, "btn_lantu") {
        for badge in btn.children.iter_mut().filter(|child| child.name.starts_with("pc")) {
            (badge.active_self, badge.active_in_hierarchy) = (false, false);
        }
    }
    if let Some(fb) = find_panel_node_mut(&mut doc.root, "btn_freeBuildModel") {
        set_node_text(fb, "off", "Snap");
        set_node_text(fb, "on", "Free");
    }
    set_node_text(&mut doc.root, "txt_root_num", "Foundations 0/100");
    set_node_text(&mut doc.root, "txt_part_num", "Parts 0/100");
    for limit_txt in ["txt_root_num", "txt_part_num"] {
        if let Some(n) = find_panel_node_mut(&mut doc.root, limit_txt)
            && let Some(UiPanelGraphicDto::Text { ref mut color, .. }) = n.graphic
        {
            *color = [0.95, 0.98, 1.0, 1.0];
        }
    }
    set_node_text(&mut doc.root, "txt_pack_rate", "");
    // `BattlePanel.onShow` switches the turning gear of the craft button off.
    if let Some(craft) = find_panel_node_mut(&mut doc.root, "btn_zhizao")
        && let Some(gear) = find_panel_node_mut(craft, "m_chilun")
    {
        gear.active_self = false;
        gear.active_in_hierarchy = false;
    }

    // The chat line crosses the build counts where the panel puts them, so they
    // sit above it and the build bar that stands on it [DESIGNED].
    if let Some(chat_top) = find_panel_node_mut(&mut doc.root, "btn_chat").map(|chat| chat.canvas_rect[1])
        && let Some(limit) = find_panel_node_mut(&mut doc.root, "m_build_limit")
        && let Some(bottom) = find_panel_node_mut(limit, "txt_part_num")
            .map(|text| text.canvas_rect[1] + text.canvas_rect[3])
    {
        // The chat button's top is 232 units over the foot.
        shift_node_subtree(limit, 0.0, chat_top - (BUILD_COUNTS_OVER_FOOT - 232.0) - bottom);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_ingame_hud(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    map: Res<BattleMapState>,
    client: Res<NetClientState>,
    windows: Query<&Window>,
    mut survival: ResMut<SurvivalSessionState>,
    mut scope_lens_mats: ResMut<Assets<crate::game_shaders::ScopeLensUiMaterial>>,
    profile: Res<PlayerProfileSave>,
) {
    let font_source = FontSource::sans_serif();
    let catalog = CraftCatalog::from_configs(&configs);
    let visible = catalog.visible_drawings(&survival.craft_context());
    if !visible
        .iter()
        .any(|drawing| Some(drawing.id) == survival.craft_selected_drawing)
    {
        survival.craft_selected_drawing = visible
            .iter()
            .find(|drawing| drawing.is_default)
            .map(|drawing| drawing.id);
    }
    survival.craft_quantity = survival
        .craft_selected_drawing
        .and_then(|id| catalog.drawing(id))
        .map_or(0, |drawing| {
            survival
                .craft_quantity
                .clamp(0, maximum_craft_quantity(drawing, &client.inventory))
        });
    let assets_root = resolve_assets_root();
    let stem_index = GameConfigs::build_ui_icon_stem_index(&assets_root);
    let icons: BTreeMap<_, _> = catalog
        .items
        .values()
        .filter_map(|item| {
            configs
                .resolve_inventory_icon(item, &assets_root, &stem_index)
                .map(|path| (item.id, path))
        })
        .collect();

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1920.0, 1080.0), |w| {
            Vec2::new(w.width(), w.height())
        });

    let mut holder_opt: Option<NativeBattlePanelHolder> = None;
    let mut canvas_size: Option<Vec2> = None;

    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|outer| {
            // Layer 1: Native APK BattlePanel HUD (`BattleLiveHudLayer`, hidden during Craft or Map modal)
            if let Ok(mut doc) = load_ui_panel_doc("ui_panels/BattlePanel.json") {
                prepare_battle_panel_doc(&mut doc);
                name_build_categories(&mut doc, &l10n);
                name_needs_nodes(&mut doc, &l10n, &crate::settings::action_label(&configs, &profile, 20));
                let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
                let opts = battle_panel_options(win_size, metrics.scale);
                canvas_size = Some(metrics.canvas_size);

                outer
                    .spawn((
                        BattleLiveHudLayer,
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            width: Val::Px(metrics.frame_size.x),
                            height: Val::Px(metrics.frame_size.y),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                    ))
                    .with_children(|frame| {
                        let bound = spawn_retained_panel_into(
                            frame,
                            &doc,
                            &asset_server,
                            Some(&l10n),
                            &font_source,
                            &opts,
                        );
                        super::skill_button::bind(&mut frame.commands(), &bound, &asset_server);

                        if let Some(kedu) = bound.first("m_kedu")
                            && let Some(k_img) = bound.by_canvas_path("m_root/m_kedu/Image")
                        {
                            let _ = kedu;
                            frame.commands().entity(k_img).entry::<Node>().and_modify(|mut n| {
                                n.overflow = Overflow::clip();
                            });
                        }

                        if let Some(ditu_e) = bound.first("ditu") {
                            frame.commands().entity(ditu_e).insert((MinimapViewport, BackgroundColor(super::battle_map::MAP_BACKDROP)));
                            frame.commands().entity(ditu_e).entry::<Node>().and_modify(|mut n| {
                                n.overflow = Overflow::clip();
                            });
                            if let Some(art) = map.artwork.as_ref() {
                                frame.commands().spawn((ChildOf(ditu_e), super::battle_map::MapView::Radar,
                                    radar::RadarBackground, Pickable::IGNORE, ImageNode::new(art.clone()),
                                    Visibility::Hidden, Node { position_type: PositionType::Absolute, ..default() }));
                                super::battle_map::landmarks::spawn_layer(&mut frame.commands(), ditu_e,
                                    super::battle_map::MapView::Radar, &map.landmarks, &asset_server);
                            } else {
                                frame.commands().spawn((ChildOf(ditu_e), super::battle_map::MapView::Radar,
                                    super::battle_map::missing_art_notice(&l10n, metrics.scale)));
                            }
                            // Pooled blips (Enemies, Bosses, Vehicles, Structures, Loot, Custom Markers)
                            for i in 0..24 {
                                frame.commands().spawn((
                                    ChildOf(ditu_e),
                                    MinimapBlip(i),
                                    Pickable::IGNORE,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        display: Display::None,
                                        left: Val::Px(0.0),
                                        top: Val::Px(0.0),
                                        width: Val::Px(6.0),
                                        height: Val::Px(6.0),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                    BackgroundColor(Color::srgb(0.95, 0.25, 0.25)),
                                ));
                            }
                            // Centered directional player arrow (`1BattlePanel_map_xiaojianjiao.png`)
                            frame.commands().spawn((
                                ChildOf(ditu_e),
                                MinimapPlayerArrow,
                                Pickable::IGNORE,
                                ImageNode::new(
                                    asset_server
                                        .load("ui/affine_2026_11_17/1BattlePanel_map_xiaojianjiao.png"),
                                ),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: percent(50),
                                    top: percent(50),
                                    margin: UiRect::all(px(-8)),
                                    width: Val::Px(16.0),
                                    height: Val::Px(16.0),
                                    ..default()
                                },
                            ));
                            // Transparent click overlay on minimap to open `BattleMapPanel`
                            frame.commands().spawn((
                                ChildOf(ditu_e),
                                Button,
                                Hovered::default(),
                                InGameHudAction::ToggleMapOverlay,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    width: Val::Percent(100.0),
                                    height: Val::Percent(100.0),
                                    ..default()
                                },
                                BackgroundColor(Color::NONE),
                                observe(on_ingame_hud_action),
                            ));
                        }

                        spawn_device_row(frame, metrics);
                        spawn_build_sub_bar(
                            frame,
                            &asset_server,
                            &font_source,
                            metrics,
                            &configs,
                            &l10n,
                            &client.inventory,
                        );

                        let lens_mat = scope_lens_mats.add(crate::game_shaders::ScopeLensUiMaterial {
                            uniforms: crate::game_shaders::ScopeLensUniforms {
                                params: Vec4::new(
                                    (metrics.frame_size.x / metrics.frame_size.y.max(1.0)).max(0.5),
                                    0.36,
                                    2.0,
                                    0.0,
                                ),
                                tint: Vec4::new(0.08, 0.14, 0.18, 0.97),
                            },
                        });
                        let lens_mat_handle = lens_mat.clone();
                        frame
                            .spawn((
                                ScopeReticleOverlay,
                                GlobalZIndex(60),
                                Pickable::IGNORE,
                                MaterialNode(lens_mat),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    width: Val::Percent(100.0),
                                    height: Val::Percent(100.0),
                                    display: Display::None,
                                    justify_content: JustifyContent::Center,
                                    align_items: AlignItems::Center,
                                    ..default()
                                },
                            ))
                            .with_children(|scope| {
                                scope.spawn((
                                    ScopeReticleImage,
                                    Pickable::IGNORE,
                                    ImageNode::default(),
                                    Node {
                                        display: Display::None,
                                        ..default()
                                    },
                                ));
                                scope.spawn((
                                    Pickable::IGNORE,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        top: Val::Percent(89.5),
                                        padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                                        border_radius: BorderRadius::all(Val::Px(5.0)),
                                        ..default()
                                    },
                                    BackgroundColor(Color::srgba(0.03, 0.05, 0.08, 0.86)),
                                ))
                                .with_children(|badge| {
                                    badge.spawn((
                                        ScopeRangeText,
                                        Pickable::IGNORE,
                                        Text::new("4x OPTIC | ---m | [MMB] Exit Scope"),
                                        TextFont {
                                            font: font_source.clone(),
                                            font_size: FontSize::Px(13.0),
                                            ..default()
                                        },
                                        TextColor(Color::srgba(0.88, 0.97, 1.0, 0.96)),
                                    ));
                                });
                            });

                        let compass_strip = bound.first("m_compassImage");
                        let compass_marker_root = bound.first("m_marks");
                        let compass_marker_bg = bound.first("markBg");
                        let compass_marker_icon = bound.first("markIcon");
                        let hp_fill = bound.first("m_mybloodFillImage");
                        let hp_text = bound
                            .first("txt_mybloodNum")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let hunger_fill = bound.first("m_myhungerFillImage");
                        let hunger_text = bound
                            .first("txt_hunger")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let water_fill = bound.first("m_myWaterFillImage");
                        let water_text = bound
                            .first("txt_bodyWater")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let game_time_text = bound
                            .first("txt_gameTime")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let day_icon = bound.first("m_dayIcon");
                        let night_icon = bound.first("m_nightIcon");
                        let heli_has_icon = bound.first("m_helicopter_has");
                        let underwater_root = bound.first("m_shuixia");
                        let oxygen_fill = bound.first("m_swim_oxygen").and_then(|_| {
                            bound.by_canvas_path(
                                "m_root/m_zhu/m_shuixia/Image/m_swim_oxygen/Fill Area/Fill",
                            )
                        });
                        let oxygen_text = bound
                            .by_canvas_path(
                                "m_root/m_zhu/m_shuixia/Image/m_swim_oxygen/Fill Area/GameObject/Text",
                            )
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let water_depth_text = bound
                            .first("txt_waterDepth")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let boss_root = bound.first("m_boss_headInfo");
                        let boss_name_text = bound
                            .first("txt_boss_player_name")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let boss_hp_fill = bound.first("m_boss_BloodFill2");
                        let build_types_root = bound.first("m_buildPartTypes");
                        frame.commands().spawn((
                            BuildCategoryMarks::bind(&bound),
                            InGameRoot,
                            DespawnOnExit(AppState::InGame),
                        ));
                        let build_limit_root = bound.first("m_build_limit");
                        let build_root_num_text = bound
                            .first("txt_root_num")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let build_part_num_text = bound
                            .first("txt_part_num")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let bag_items_root = bound.first("m_bagItems");
                        let free_build_btn = bound.first("btn_freeBuildModel");
                        let free_build_on = free_build_btn.and_then(|_| {
                            bound.by_canvas_path("m_root/m_zhu/xia/build/btn_freeBuildModel/On")
                        });
                        let free_build_off = free_build_btn.and_then(|_| {
                            bound.by_canvas_path("m_root/m_zhu/xia/build/btn_freeBuildModel/Off")
                        });
                        let change_btn_light = bound.first("m_changeButtonLight");
                        let exp_fill = bound.by_canvas_path(
                            "m_root/m_zhu/xia/m_exp_tiao/m_sld_exp/Fill Area/Fill",
                        );
                        let level_text = bound
                            .by_canvas_path("m_root/m_zhu/xia/m_exp_tiao/Image/txt_level")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let radiation_root = bound.first("fs");
                        let radiation_text = bound
                            .first("txt_radiation")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let boss_head_icon = bound.first("m_boss_player_head_icon");
                        if let Some(ic_e) = boss_head_icon {
                            frame.commands().entity(ic_e).insert((
                                ImageNode::new(
                                    asset_server.load("ui/BattleMapPanel_icon_monster.png"),
                                ),
                                AspectFitIcon::default(),
                            ));
                        }

                        let mut item_highlights = [None; 7];
                        let mut item_nums = [None; 7];
                        let mut item_icons = [None; 7];
                        for i in 0..7 {
                            let slot_p = format!("m_root/m_zhu/xia/wupin/m_bagItems/m_Item{}", i + 1);
                            item_highlights[i] =
                                bound.by_canvas_path(&format!("{slot_p}/m_heightLignt"));
                            item_nums[i] = bound
                                .by_canvas_path(&format!("{slot_p}/m_s/txt_num"))
                                .and_then(|e| bound.node_text_child.get(&e).copied());
                            item_icons[i] = bound.by_canvas_path(&format!("{slot_p}/m_s/m_icon"));
                            if let Some(ic_e) = item_icons[i] {
                                frame.commands().entity(ic_e).insert((AspectFitIcon::default(), ImageNode::default(), Visibility::Hidden));
                            }
                        }
                        let crosshair_root = bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing");
                        let crosshair_gun = bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxing1");
                        let crosshair_point = bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxingPoint");
                        let crosshair_arms = [
                            bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxing1/m_AimUp"),
                            bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxing1/m_AimDown"),
                            bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxing1/m_AimLeft"),
                            bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing/m_zhunxing1/m_AimRight"),
                        ];
                        let hit_marker =
                            bound.by_canvas_path("m_root/m_mobileWatch/m_shanghaizhunxing");
                        let pack_rate_text = bound
                            .first("txt_pack_rate")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let pack_slider = bound.first("m_pack_slider");
                        let pack_fill = bound
                            .by_canvas_path("m_root/m_zhu/xia/build/btn_pack/m_pack_slider/Fill Area/Fill");
                        if let Some(fill) = pack_fill {
                            // The green rises from the bottom; its height is set with the percent.
                            frame.commands().entity(fill).remove::<UiFilledBar>();
                        }
                        let item1_gun_info = bound.by_canvas_path(
                            "m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo",
                        );
                        let item1_blue_pips = [
                            bound.by_canvas_path("m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo/m_bluePoint/Image (5)"),
                            bound.by_canvas_path("m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo/m_bluePoint/Image (6)"),
                            bound.by_canvas_path("m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo/m_bluePoint/Image (7)"),
                            bound.by_canvas_path("m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo/m_bluePoint/Image (8)"),
                            bound.by_canvas_path("m_root/m_zhu/xia/wupin/m_bagItems/m_Item1/m_gunInfo/m_bluePoint/Image (9)"),
                        ];
                        let drink_btn = bound.first("btn_drinkWater");
                        let drink_fresh = bound.first("m_danshui");
                        let drink_sea = bound.first("m_haishui");
                        let heat_root = bound.first("m_reneng");
                        let heat_desc = bound.first("m_heat_desc");
                        let heat_values = bound
                            .all("txt_heat_value")
                            .iter()
                            .filter_map(|e| bound.node_text_child.get(e).copied())
                            .collect();
                        let heat_detail = bound
                            .first("txt_heat_desc_detail")
                            .and_then(|e| bound.node_text_child.get(&e).copied());

                        holder_opt = Some(NativeBattlePanelHolder {
                            bound,
                            frame_scale: metrics.scale,
                            frame_aspect: (metrics.frame_size.x / metrics.frame_size.y.max(1.0))
                                .max(0.5),
                            scope_lens_mat: lens_mat_handle,
                            compass_strip,
                            compass_marker_root,
                            compass_marker_bg,
                            compass_marker_icon,
                            hp_fill,
                            hp_text,
                            hunger_fill,
                            hunger_text,
                            water_fill,
                            water_text,
                            game_time_text,
                            day_icon,
                            night_icon,
                            heli_has_icon,
                            underwater_root,
                            oxygen_fill,
                            oxygen_text,
                            water_depth_text,
                            boss_root,
                            boss_name_text,
                            boss_hp_fill,
                            build_types_root,
                            build_limit_root,
                            build_root_num_text,
                            build_part_num_text,
                            bag_items_root,
                            free_build_btn,
                            free_build_on,
                            free_build_off,
                            change_btn_light,
                            exp_fill,
                            level_text,
                            radiation_root,
                            radiation_text,
                            boss_head_icon,
                            crosshair_root,
                            crosshair_arms,
                            crosshair_gun,
                            crosshair_point,
                            hit_marker,
                            pack_rate_text,
                            pack_slider,
                            pack_fill,
                            item_icons,
                            item1_gun_info,
                            item1_blue_pips,
                            item_highlights,
                            item_nums,
                            drink_btn,
                            drink_fresh,
                            drink_sea,
                            heat_root,
                            heat_desc,
                            heat_values,
                            heat_detail,
                        });
                    });
            }

            super::use_time::spawn(outer, &asset_server, &l10n, &font_source, win_size);
            super::save_self::spawn(outer, &asset_server, &l10n, &font_source, win_size);
            super::pick_list::spawn(outer, &asset_server, &l10n, &font_source, win_size);

            // Contextual interaction hint docked cleanly above hotbar (hidden unless active).
            outer
                .spawn((
                    CrosshairHintPill,
                    Pickable::IGNORE,
                    Node {
                        position_type: PositionType::Absolute,
                        bottom: Val::Px(132.0),
                        display: Display::None,
                        padding: UiRect::axes(Val::Px(12.0), Val::Px(5.0)),
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.05, 0.08, 0.13, 0.84)),
                    BorderColor::all(Color::srgba(0.38, 0.54, 0.78, 0.72)),
                ))
                .with_children(|pill| {
                    pill.spawn((
                        CrosshairPromptText,
                        Pickable::IGNORE,
                        Text::default(),
                        TextFont {
                            font: font_source.clone(),
                            font_size: FontSize::Px(12.5),
                            ..default()
                        },
                        TextColor(Color::srgb(0.92, 0.96, 1.0)),
                    ));
                });

            // Layer 2: Native `BagAndBuildPanel` crafting overlay
            spawn_crafting_panel(
                outer,
                &asset_server,
                &font_source,
                &catalog,
                &l10n,
                win_size,
            );
        });

    if let Some(holder) = holder_opt {
        crate::ui::battle_chat::spawn_battle_chat(&mut commands, &holder.bound, holder.frame_scale);
        let operates = OperatesPanel {
            root: holder.bound.first("m_operatesPanel"),
            part_rows: ["btn_opUp", "btn_opMove", "btn_opRotate", "btn_opDestory", "btn_opRepair"]
                .map(|name| holder.bound.first(name)),
            hammer: holder.bound.first("m_buildBaseBtns"),
            hammer_buttons: ["btn_opUp", "btn_opMove", "btn_opRotate", "btn_opDestory", "btn_opRepair", "btn_opChangeSkin"]
                .into_iter()
                .filter_map(|name| holder.bound.first(name))
                .collect(),
            object: object_menu::ObjectColumn::bind(&holder.bound),
        };
        // The hammer buttons name their key after their label; the badge of a category button
        // holds its key alone.
        let hammer = [
            ("btn_opUp", "Upgrade", 716),
            ("btn_opMove", "Move", 717),
            ("btn_opDestory", "Demolish", 720),
            ("btn_opRepair", "Repair", 718),
        ]
            .map(|(button, name, action)| (button, Some(name), action));
        let categories = ["btn_fundation", "btn_wall", "btn_window", "btn_stair", "btn_floor", "btn_obstacle", "btn_null"]
            .into_iter()
            .zip(701..)
            .map(|(button, action)| (button, None, action));
        let keys = OperateKeyLabels(
            hammer
                .into_iter()
                .chain(categories)
                .filter_map(|(button, name, action)| {
                    let nodes = holder.bound.subtree_entities(holder.bound.first(button)?);
                    // The badge's text comes after the button's own.
                    let mut texts = nodes.into_iter().filter(|node| holder.bound.all("Text").contains(node));
                    let text = if name.is_some() { texts.next() } else { texts.next_back() }?;
                    let text = holder.bound.node_text_child.get(&text).copied().unwrap_or(text);
                    Some((text, name, action))
                })
                .collect(),
        );
        let canvas = canvas_size.unwrap_or(win_size);
        if let Some(aim) = AimPanel::bind(&holder.bound, canvas, holder.frame_scale) {
            commands.spawn((InGameRoot, DespawnOnExit(AppState::InGame), aim));
        }
        commands.spawn((InGameRoot, DespawnOnExit(AppState::InGame), holder, operates, keys));
    }
    commands.insert_resource(CraftUiCatalog { catalog, icons });
}

fn build_piece_icon_and_short(kind: BuildPieceKind) -> (&'static str, &'static str) {
    match kind {
        BuildPieceKind::Foundation => ("ui/buildpart/dj_sb_1.png", "Found"),
        BuildPieceKind::TriangleFoundation => ("ui/buildpart/dj_sj_1.png", "TriFound"),
        BuildPieceKind::Ramp => ("ui/buildpart/dj_tj_1.png", "Ramp"),
        BuildPieceKind::Wall => ("ui/buildpart/qb_qb_1.png", "Wall"),
        BuildPieceKind::HalfWall => ("ui/buildpart/qb_bq_1.png", "HalfWall"),
        BuildPieceKind::WindowWall => ("ui/buildpart/qb_chq_1.png", "Window"),
        BuildPieceKind::Fence => ("ui/buildpart/qb_wl_1.png", "Fence"),
        BuildPieceKind::Roof => ("ui/buildpart/db_sb_1.png", "Roof"),
        BuildPieceKind::TriangleRoof => ("ui/buildpart/db_sj_1.png", "TriRoof"),
        BuildPieceKind::SlopedRoof => ("ui/buildpart/qb_wd_1.png", "Sloped"),
        BuildPieceKind::LStairs => ("ui/buildpart/lt_l_1.png", "L-Stairs"),
        BuildPieceKind::DoorFrame => ("ui/buildpart/qb_mk_1.png", "Frame"),
        BuildPieceKind::Door => ("ui/buildpart/qb_dsm_1.png", "Door"),
        BuildPieceKind::DoubleDoor => ("ui/buildpart/qb_ssm_1.png", "DblDoor"),
        BuildPieceKind::Workbench => ("ui/buildpart/tb_dianchizhizuotai.png", "Bench"),
        BuildPieceKind::TerritoryCabinet => ("ui/buildpart/zw_gjg.png", "TC"),
        BuildPieceKind::Furnace => ("ui/buildpart/zw_xrl.png", "Furnace"),
        BuildPieceKind::RefiningDevice => ("ui/buildpart/tb_jinlianzhuangzhi.png", "Refiner"),
        BuildPieceKind::Turret => ("ui/buildpart/zw_zd_1.png", "Turret"),
        BuildPieceKind::ElectricTurret => ("ui/buildpart/zw_dcp.png", "Tesla"),
        BuildPieceKind::Generator => ("ui/buildpart/dq_fdj.png", "Gen"),
        BuildPieceKind::Battery => ("ui/buildpart/tb_xdc.png", "Battery"),
    }
}

/// The left edge and the widest span of the build sub bar on screen. It ends before the Snap
/// button, which starts 358 canvas units right of the middle, and before the column of hammer
/// buttons, which keeps 718 units off the window's right edge and reaches down beside the bar.
/// Tiles that do not fit shrink [designed].
fn build_sub_bar_span(metrics: devx_unity_runtime::ui::UiPanelCanvasMetrics) -> (f32, f32) {
    let (width, scale) = (metrics.frame_size.x, metrics.scale);
    let end = (width * 0.5 + 352.0 * scale).min(width - 724.0 * scale);
    (end - 564.0 * scale, 564.0 * scale)
}

/// How high over the screen's foot the build bar stands: over the chat line [designed].
fn build_sub_bar_bottom(metrics: devx_unity_runtime::ui::UiPanelCanvasMetrics) -> f32 {
    218.0 * metrics.scale
}

const BUILD_TILE_HEIGHT: f32 = 78.0;
const BUILD_BAR_PADDING: f32 = 6.0;
/// How high over the screen's foot the build counts end, in canvas units: over the bar [designed].
const BUILD_COUNTS_OVER_FOOT: f32 = 316.0;

/// The line under a tile's icon. A price of one item is the structure's own, so its name is left
/// out: "Refiner (1 Deep Refining Device)" overflows the tile.
fn build_tile_label(short_lbl: &str, price: &PlacementStock) -> String {
    if price.need == 1 {
        format!("{short_lbl} x1")
    } else {
        format!("{short_lbl} ({} {})", price.need, price.item_name)
    }
}

/// The row of held devices, `scp_bagBuilds`.
#[derive(Component)]
struct DeviceRow {
    /// Logical pixels of a canvas unit.
    scale: f32,
}

/// The row as the prefab lays it out, in canvas units: it starts this far left of the middle,
/// and its cells stand this far apart. It stands as high as the build bar, over the chat line
/// [designed].
const DEVICE_ROW_LEFT: f32 = 332.5;
const DEVICE_CELL: f32 = 85.5;
const DEVICE_CELL_GAP: f32 = 9.5;
const DEVICE_ICON: f32 = 80.75;

fn spawn_device_row(frame: &mut ChildSpawnerCommands, metrics: devx_unity_runtime::ui::UiPanelCanvasMetrics) {
    let scale = metrics.scale;
    frame.spawn((
        DeviceRow { scale },
        Pickable::IGNORE,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(metrics.frame_size.x * 0.5 - DEVICE_ROW_LEFT * scale),
            bottom: Val::Px(build_sub_bar_bottom(metrics)),
            display: Display::None,
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(DEVICE_CELL_GAP * scale),
            ..default()
        },
    ));
}

/// What the row was last filled with: the row, the held items and the picked one.
type DeviceRowShown = (Option<Entity>, Vec<(i32, i32)>, Option<i32>);

/// One cell for each held device item, with its count. An item whose part the port cannot place
/// is listed dimmed.
#[allow(clippy::too_many_arguments)]
fn update_device_row(
    mut commands: Commands,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    craft_ui: Res<CraftUiCatalog>,
    asset_server: Res<AssetServer>,
    mut row_q: Query<(Entity, &DeviceRow, &mut Node)>,
    mut shown: Local<DeviceRowShown>,
) {
    let Ok((row, &DeviceRow { scale }, mut node)) = row_q.single_mut() else {
        return;
    };
    let open = survival.build_mode && survival.device_row;
    let display = if open { Display::Flex } else { Display::None };
    if node.display != display {
        node.display = display;
    }
    if !open {
        return;
    }
    let held = held_devices(&configs, &client.inventory);
    if (shown.0, &shown.1, shown.2) == (Some(row), &held, survival.device_item) {
        return;
    }
    *shown = (Some(row), held.clone(), survival.device_item);
    let font = FontSource::sans_serif();
    commands.entity(row).despawn_children().with_children(|row| {
        for (item, num) in held {
            let placeable = device_part(item).is_some();
            let picked = survival.device_item == Some(item);
            let tint = if placeable { 1.0 } else { 0.35 };
            row.spawn((
                Button,
                Hovered::default(),
                InGameHudAction::SelectDevice(item),
                Node {
                    width: Val::Px(DEVICE_CELL * scale),
                    height: Val::Px(DEVICE_CELL * scale),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    border: UiRect::all(Val::Px(2.0 * scale)),
                    ..default()
                },
                BackgroundColor(if picked {
                    Color::srgba(0.72, 0.72, 0.72, 0.85)
                } else {
                    Color::srgba(0.0, 0.0, 0.0, 0.55)
                }),
                BorderColor::all(Color::srgba(0.45, 0.30, 0.20, 0.9)),
                observe(on_ingame_hud_action),
            ))
            .with_children(|cell| {
                let text = |value: String, size: f32| {
                    (
                        Pickable::IGNORE,
                        Text::new(value),
                        TextFont { font: font.clone(), font_size: FontSize::Px(size * scale), ..default() },
                        TextColor(Color::srgba(1.0, 1.0, 1.0, if placeable { 1.0 } else { 0.8 })),
                    )
                };
                match craft_ui.icons.get(&item) {
                    Some(path) => {
                        cell.spawn((
                            Pickable::IGNORE,
                            ImageNode::new(asset_server.load(path.clone())).with_color(Color::WHITE.with_alpha(tint)),
                            AspectFitIcon::default(),
                            Node {
                                width: Val::Px(DEVICE_ICON * scale),
                                height: Val::Px(DEVICE_ICON * scale),
                                ..default()
                            },
                        ));
                    }
                    None => {
                        cell.spawn(text(crate::builder_manager::item_name(item, &configs, &l10n), 14.0));
                    }
                }
                if !placeable {
                    cell.spawn((
                        text("cannot be placed yet".to_owned(), 13.0),
                        TextLayout::justify(Justify::Center),
                        Node { position_type: PositionType::Absolute, top: Val::Px(2.0), ..default() },
                    ));
                }
                cell.spawn((
                    text(num.to_string(), 24.0),
                    Node {
                        position_type: PositionType::Absolute,
                        right: Val::Px(5.0 * scale),
                        bottom: Val::Px(1.0 * scale),
                        ..default()
                    },
                ));
            });
        }
    });
}

fn spawn_build_sub_bar(
    frame: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    font: &FontSource,
    metrics: devx_unity_runtime::ui::UiPanelCanvasMetrics,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    inventory: &BTreeMap<i32, i32>,
) {
    let s = metrics.scale.clamp(0.7, 1.3);
    let (left, max_width) = build_sub_bar_span(metrics);
    frame
        .spawn((
            BuildSubBarRoot,
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(left),
                max_width: Val::Px(max_width),
                bottom: Val::Px(build_sub_bar_bottom(metrics)),
                display: Display::None,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(6.0 * s),
                padding: UiRect::axes(Val::Px(8.0 * s), Val::Px(BUILD_BAR_PADDING * s)),
                border_radius: BorderRadius::all(Val::Px(8.0 * s)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.08, 0.14, 0.78)),
        ))
        .with_children(|bar| {
            let ordered = [
                BuildPieceKind::Foundation,
                BuildPieceKind::TriangleFoundation,
                BuildPieceKind::Ramp,
                BuildPieceKind::Wall,
                BuildPieceKind::HalfWall,
                BuildPieceKind::WindowWall,
                BuildPieceKind::Fence,
                BuildPieceKind::Roof,
                BuildPieceKind::TriangleRoof,
                BuildPieceKind::SlopedRoof,
                BuildPieceKind::LStairs,
                BuildPieceKind::DoorFrame,
                BuildPieceKind::Door,
                BuildPieceKind::DoubleDoor,
                BuildPieceKind::Workbench,
                BuildPieceKind::TerritoryCabinet,
                BuildPieceKind::Furnace,
                BuildPieceKind::RefiningDevice,
                BuildPieceKind::Turret,
                BuildPieceKind::ElectricTurret,
                BuildPieceKind::Generator,
                BuildPieceKind::Battery,
            ];
            for kind in ordered {
                let (icon_path, short_lbl) = build_piece_icon_and_short(kind);
                let price = PlacementStock::of(kind, configs, l10n, inventory);
                bar.spawn((
                    BuildSubTile { kind },
                    Button,
                    Hovered::default(),
                    InGameHudAction::SelectBuildPiece(kind),
                    Node {
                        width: Val::Px(74.0 * s),
                        min_width: Val::Px(0.0),
                        height: Val::Px(BUILD_TILE_HEIGHT * s),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        padding: UiRect::all(Val::Px(4.0 * s)),
                        border: UiRect::all(Val::Px(1.5)),
                        border_radius: BorderRadius::all(Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.11, 0.16, 0.24, 0.88)),
                    BorderColor::all(Color::srgba(0.38, 0.54, 0.74, 0.72)),
                    observe(on_ingame_hud_action),
                ))
                .with_children(|tile| {
                    tile.spawn((
                        Pickable::IGNORE,
                        ImageNode::new(asset_server.load(icon_path)),
                        Node {
                            width: Val::Px(40.0 * s),
                            height: Val::Px(40.0 * s),
                            ..default()
                        },
                    ));
                    tile.spawn((
                        Pickable::IGNORE,
                        Text::new(build_tile_label(short_lbl, &price)),
                        TextFont {
                            font: font.clone(),
                            font_size: FontSize::Px((10.0 * s).clamp(9.0, 12.0)),
                            ..default()
                        },
                        TextColor(Color::srgb(0.92, 0.96, 1.0)),
                    ));
                });
            }
        });
}

fn spawn_ingame_btn(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: InGameHudAction,
    font: &FontSource,
) -> Entity {
    let palette = UiPaletteButton::default();
    parent
        .spawn((
            Button,
            Hovered::default(),
            action,
            palette,
            Node {
                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::all(Val::Px(4.0)),
                ..default()
            },
            BackgroundColor(palette.normal),
            BorderColor::all(Color::srgb(0.40, 0.56, 0.78)),
            observe(on_ingame_hud_action),
        ))
        .with_children(|btn| {
            btn.spawn((
                Pickable::IGNORE,
                Text::new(label.to_owned()),
                TextFont {
                    font: font.clone(),
                    font_size: FontSize::Px(11.5),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        })
        .id()
}

#[derive(SystemParam)]
struct HudActionCtx<'w> {
    server_opt: Option<ResMut<'w, NetServerHandle>>,
    client: ResMut<'w, NetClientState>,
    survival: ResMut<'w, SurvivalSessionState>,
    bag: Option<ResMut<'w, BagMgr>>,
    builder: Option<ResMut<'w, BuilderManagerState>>,
    map_state: Option<ResMut<'w, BattleMapState>>,
    next_state: ResMut<'w, NextState<AppState>>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    craft_catalog: Res<'w, CraftUiCatalog>,
    audio: Option<ResMut<'w, AudioManager>>,
    fx: Option<ResMut<'w, EffectMgr>>,
    open: MessageWriter<'w, OpenPortedAbout>,
    demolish: MessageWriter<'w, DemolishAsked>,
}

/// What lies in the safe box can only be taken out again.
fn refuses_safe_item(
    bag: &BagMgr,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    survival: &mut SurvivalSessionState,
) -> bool {
    if bag.selected.is_none_or(|sel| sel.zone != BagZone::Coffer) {
        return false;
    }
    // `cfg.Strings` 2047: "you cannot equip an item stored in a safe", said of every use here.
    survival.status_banner = configs.get_string(l10n, 2047, &[]);
    survival.status_banner_secs = 2.5;
    true
}

/// Tells the server which pieces of armour were put on or taken off.
fn send_worn_changes(client: &mut NetClientState, before: [i32; ARMOUR_SLOTS], after: [i32; ARMOUR_SLOTS]) {
    for (before, after) in before.into_iter().zip(after) {
        if before != after {
            client.send_bag_action(before, BagAction::Unequip, 0);
            client.send_bag_action(after, BagAction::Equip, 0);
        }
    }
}

fn handle_native_battle_panel_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    holder_q: Query<&NativeBattlePanelHolder>,
    mut local_pc_q: Query<
        &mut crate::player_controller::PlayerController,
        With<crate::ingame::LocalArenaAvatar>,
    >,
    mut ctx: HudActionCtx,
) {
    // Nor a click meant for a modal screen over the HUD.
    if ctx.survival.settings_blocks_input() || ctx.survival.modal_cursor { clicks.clear(); return; }
    let Ok(holder) = holder_q.single() else {
        return;
    };
    for click in clicks.read() {
        if click.panel_name != holder.bound.panel_name {
            continue;
        }
        if let Some(ref mut au) = ctx.audio {
            if click.node_name == "btn_setting" {
                SoundEffectMgr::play_close_btn(au);
            } else {
                SoundEffectMgr::play_common_btn(au);
            }
        }
        match click.node_name.as_str() {
            "btn_drinkWater" => ctx.survival.drink_asked = true,
            "btn_skill" => ctx.survival.roll_asked = true,
            "btn_pack" => {
                if ctx.survival.craft_menu_open && ctx.survival.bag_build_tab == BagBuildTab::Bag {
                    ctx.survival.craft_menu_open = false;
                } else {
                    ctx.survival.craft_menu_open = true;
                    ctx.survival.bag_build_tab = BagBuildTab::Bag;
                }
            }
            "btn_zhizao" => {
                if ctx.survival.craft_menu_open && ctx.survival.bag_build_tab == BagBuildTab::Craft
                {
                    ctx.survival.craft_menu_open = false;
                } else {
                    ctx.survival.craft_menu_open = true;
                    ctx.survival.bag_build_tab = BagBuildTab::Craft;
                }
            }
            "btn_kaijing" => {
                if let Ok(mut pc) = local_pc_q.single_mut() {
                    pc.scope_toggled = !pc.scope_toggled;
                    pc.aiming = pc.scope_toggled;
                }
            }
            "btn_changeButton" => {
                ctx.survival.toggle_build_mode();
                if let Some(ref mut b) = ctx.builder {
                    b.build_bar_expanded = ctx.survival.build_mode;
                }
            }
            "btn_freeBuildModel" => {
                if let Some(ref mut b) = ctx.builder {
                    b.free_build_mode = !b.free_build_mode;
                }
            }
            "m_Item1" => select_slot(&mut ctx.survival, 0, &ctx.configs),
            "m_Item2" => select_slot(&mut ctx.survival, 1, &ctx.configs),
            "m_Item3" => select_slot(&mut ctx.survival, 2, &ctx.configs),
            "m_Item4" | "m_Item5" | "m_Item6" | "m_Item7" => {
                let idx = match click.node_name.as_str() {
                    "m_Item4" => 3,
                    "m_Item5" => 4,
                    "m_Item6" => 5,
                    _ => 6,
                };
                select_slot(&mut ctx.survival, idx, &ctx.configs);
                if let Some(ref mut bag) = ctx.bag
                    && let Some(outcome) = bag.use_quick_slot(idx, &ctx.configs, &ctx.craft_catalog.catalog)
                {
                    match outcome {
                        BagUseOutcome::Healed { item_id } | BagUseOutcome::Consumed { item_id } => {
                            ctx.client.send_bag_action(item_id, BagAction::Use, 1);
                        }
                        // The server answers with a notice.
                        BagUseOutcome::UsedInWorld { item_id } => {
                            ctx.client.send_bag_action(item_id, BagAction::Use, 1);
                        }
                        _ => {}
                    }
                }
            }
            "btn_fundation" => ctx.survival.press_category(0),
            "btn_wall" => ctx.survival.press_category(1),
            "btn_window" => ctx.survival.press_category(2),
            "btn_stair" => ctx.survival.press_category(3),
            "btn_floor" => ctx.survival.press_category(4),
            "btn_obstacle" => ctx.survival.press_category(5),
            "btn_null" => ctx.survival.press_category(HotbarItem::DEVICE_CATEGORY),
            // Blueprints are not ported.
            "btn_lantu" => {
                ctx.survival.status_banner = "Blueprints are not available yet".to_owned();
                ctx.survival.status_banner_secs = 3.0;
            }
            "btn_opUp" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    dispatch_builder_op(BuilderOpKind::Upgrade, sid, &mut ctx);
                }
            }
            "btn_opRotate" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    dispatch_builder_op(BuilderOpKind::Rotate, sid, &mut ctx);
                }
            }
            "btn_opRepair" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    dispatch_builder_op(BuilderOpKind::Repair, sid, &mut ctx);
                }
            }
            "btn_opDestory" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    ctx.demolish.write(DemolishAsked(sid));
                }
            }
            "btn_opChangeSkin" => {
                // [designed] No part has a skin to show yet, and skins are account goods:
                // the button says so and changes nothing.
                ctx.survival.status_banner = "Building skins are not available yet".to_owned();
                ctx.survival.status_banner_secs = 3.5;
            }
            "btn_opMove" => {
                if let Some(sid) = ctx.survival.aimed_structure_id
                    && let Some((kind, rot_steps)) = ctx.client.structures.get(&sid).map(|s| (s.kind, s.rot_steps))
                {
                    ctx.survival.toggle_move(sid, kind, rot_steps);
                }
            }
            _ => {}
        }
    }
}

fn dispatch_builder_op(op_kind: BuilderOpKind, sid: u32, ctx: &mut HudActionCtx) {
    if let Some(part) = ctx.client.structures.get(&sid)
        && let Some(line) = part_shortage(op_kind, part, &ctx.client.inventory, &ctx.configs, &ctx.l10n)
    {
        ctx.survival.status_banner = line;
        ctx.survival.status_banner_secs = 3.5;
        return;
    }
    let configs = &ctx.configs;
    if let (Some(au), Some(fx)) = (ctx.audio.as_deref_mut(), ctx.fx.as_deref_mut()) {
        perform_builder_operation(op_kind, sid, &mut ctx.client, configs, au, fx);
        return;
    }
    let pos = ctx
        .client
        .structures
        .get(&sid)
        .map_or(Vec3::ZERO, |s| s.pos);
    match op_kind {
        BuilderOpKind::Upgrade => {
            ctx.client.send_world_op(OP_UPGRADE_BUILD, sid, 0, 0, pos);
        }
        BuilderOpKind::Repair => {
            ctx.client.send_world_op(OP_REPAIR_BUILD, sid, 0, 0, pos);
        }
        BuilderOpKind::Rotate => {
            ctx.client.send_world_op(OP_ROTATE_BUILD, sid, 0, 0, pos);
        }
        BuilderOpKind::Demolish => {
            ctx.client.send_world_op(OP_DEMOLISH_BUILD, sid, 0, 0, pos);
        }
    }
}

fn handle_ingame_message_box_results(
    mut results: MessageReader<crate::ui::alert_box::MessageBoxResult>,
    mut next_state: ResMut<NextState<AppState>>,
) {
    for ev in results.read() {
        if ev.tag == "leave_battle" && ev.confirmed {
            next_state.set_if_different(AppState::MainLobby);
        }
    }
}

fn bridge_survival_banner_to_alert_box(
    mut survival: ResMut<SurvivalSessionState>,
    mut alert_mgr: ResMut<crate::ui::alert_box::AlertMgr>,
) {
    if !survival.status_banner.is_empty() {
        let msg = std::mem::take(&mut survival.status_banner);
        survival.status_banner_secs = 0.0;
        alert_mgr.show(msg);
    }
}

fn select_slot(survival: &mut SurvivalSessionState, slot: usize, configs: &GameConfigs) {
    survival.exit_build_mode();
    survival.active_slot = slot % 7;
    use_device_slot(survival, slot, configs);
}

fn on_ingame_hud_action(
    activate: On<Activate>,
    actions: Query<&InGameHudAction>,
    mut ctx: HudActionCtx,
) {
    if ctx.survival.settings_blocks_input() { return; }
    let Ok(&act) = actions.get(activate.entity) else {
        return;
    };
    if let Some(ref mut au) = ctx.audio {
        SoundEffectMgr::play_common_btn(au);
    }
    match act {
        InGameHudAction::ToggleCraftMenu => {
            ctx.survival.craft_menu_open = !ctx.survival.craft_menu_open;
        }
        InGameHudAction::SelectBagBuildTab(tab) => {
            ctx.survival.bag_build_tab = tab;
            ctx.survival.craft_menu_open = true;
        }
        InGameHudAction::ToggleMapOverlay => {
            if let Some(ref mut m) = ctx.map_state {
                m.open = !m.open;
                ctx.survival.map_open = m.open;
            }
        }
        InGameHudAction::DisconnectToLobby => {
            ctx.next_state.set_if_different(AppState::MainLobby);
        }
        InGameHudAction::SaveBaseNow => {
            if let Some(ref srv) = ctx.server_opt {
                let owner = ctx.client.local_player_id.unwrap_or(1);
                ctx.survival.status_banner = match srv.world.save_base(owner) {
                    Ok(structures) => format!("Saved base ({structures} structures)"),
                    Err(e) => format!("Base save failed: {e}"),
                };
                ctx.survival.status_banner_secs = 3.5;
            }
        }
        InGameHudAction::SelectCraftRecipe(drawing_id) => {
            if let Some(drawing) = ctx.craft_catalog.catalog.drawing(drawing_id) {
                ctx.survival.craft_selected_drawing = Some(drawing_id);
                ctx.survival.craft_selected_queue = None;
                ctx.survival.craft_quantity =
                    maximum_craft_quantity(drawing, &ctx.client.inventory).min(1);
            }
        }
        InGameHudAction::AdjustCraftQuantity(delta) => {
            if let Some(drawing) = ctx
                .survival
                .craft_selected_drawing
                .and_then(|id| ctx.craft_catalog.catalog.drawing(id))
            {
                let max = maximum_craft_quantity(drawing, &ctx.client.inventory);
                ctx.survival.craft_quantity = ctx
                    .survival
                    .craft_quantity
                    .saturating_add(delta)
                    .clamp(0, max);
            }
        }
        InGameHudAction::MaxCraftQuantity => {
            if let Some(drawing) = ctx
                .survival
                .craft_selected_drawing
                .and_then(|id| ctx.craft_catalog.catalog.drawing(id))
            {
                ctx.survival.craft_quantity =
                    maximum_craft_quantity(drawing, &ctx.client.inventory);
            }
        }
        InGameHudAction::SelectCraftPrimary(tab) => {
            ctx.survival.craft_primary_tab = tab;
            ctx.survival.craft_secondary_tab = native_crafting::secondary_tabs(tab)
                .first()
                .copied()
                .unwrap_or(tab);
            native_crafting::reset_category_selection(
                &ctx.craft_catalog.catalog,
                &mut ctx.survival,
                &ctx.client.inventory,
            );
        }
        InGameHudAction::SelectCraftSecondary(tab) => {
            ctx.survival.craft_secondary_tab = tab;
            native_crafting::reset_category_selection(
                &ctx.craft_catalog.catalog,
                &mut ctx.survival,
                &ctx.client.inventory,
            );
        }
        InGameHudAction::SelectCraftQueue(index) => {
            if let Some(entry) = ctx.client.craft_queue.get(index) {
                ctx.survival.craft_selected_queue = Some(index);
                ctx.survival.craft_selected_drawing = Some(entry.drawing_id);
            }
        }
        InGameHudAction::CancelCraftQueue => {
            ctx.survival.status_banner = "This production cannot be cancelled yet".to_owned();
            ctx.survival.status_banner_secs = 3.5;
        }
        InGameHudAction::LearnCraftDrawing => {
            if let Some(drawing_id) = ctx.survival.craft_selected_drawing {
                let bp_owned = ctx.client.inventory.get(&drawing_id).copied().unwrap_or(0);
                let catalog = &ctx.craft_catalog.catalog;
                if catalog.drawing(drawing_id).is_some_and(|d| catalog.makes_account_item(d)) {
                    ctx.survival.status_banner = "Account item: not made in battle".to_owned();
                    ctx.survival.status_banner_secs = 3.5;
                } else if bp_owned > 0 && catalog.drawing(drawing_id).is_some() {
                    ctx.client.send_learn_drawing(drawing_id);
                    ctx.survival.learned_drawings.insert(drawing_id);
                    let name = ctx
                        .craft_catalog
                        .catalog
                        .drawing(drawing_id)
                        .and_then(|d| ctx.craft_catalog.catalog.item(d.target_item_id))
                        .map(|i| strip_rich_text_tags(&i.name))
                        .unwrap_or_else(|| format!("Recipe #{drawing_id}"));
                    ctx.survival.status_banner = format!("Learned recipe: {name}");
                    ctx.survival.status_banner_secs = 3.5;
                } else {
                    ctx.survival.status_banner =
                        "A matching blueprint in your bag is required to learn this recipe"
                            .to_owned();
                    ctx.survival.status_banner_secs = 3.5;
                }
            }
        }
        // `btn_get`: where to get the drawing itself. [ARM64 0x1940E68]
        InGameHudAction::AcquireCraftDrawing => {
            if let Some(drawing_id) = ctx.survival.craft_selected_drawing {
                open_item_info(&mut ctx.open, drawing_id);
            }
        }
        InGameHudAction::CraftProductInfo | InGameHudAction::CraftMaterialInfo(_) => {
            let drawing = ctx
                .survival
                .craft_selected_drawing
                .and_then(|id| ctx.craft_catalog.catalog.drawing(id));
            let item_id = match act {
                InGameHudAction::CraftMaterialInfo(index) => {
                    drawing.and_then(|d| d.material.get(index)).map(|m| m.item_id)
                }
                _ => drawing.map(|d| d.target_item_id),
            };
            if let Some(item_id) = item_id {
                open_item_info(&mut ctx.open, item_id);
            }
        }
        InGameHudAction::ToggleCraftUseFilter => {
            if let Some((item_id, on)) = ctx.survival.craft_use_item {
                ctx.survival.craft_use_item = Some((item_id, !on));
                native_crafting::reset_category_selection(
                    &ctx.craft_catalog.catalog,
                    &mut ctx.survival,
                    &ctx.client.inventory,
                );
            }
        }
        InGameHudAction::BagFindUse => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if let Some(item_id) = bag.selected.and_then(|sel| bag.slot(sel)).map(|i| i.item_id) {
                bag.selected = None;
                native_crafting::show_uses(
                    &ctx.craft_catalog.catalog,
                    &mut ctx.survival,
                    &ctx.client.inventory,
                    item_id,
                );
            }
        }
        InGameHudAction::SubmitCraftRecipe => {
            let result = prepare_craft_request(&ctx.configs, &ctx.survival, &ctx.client.inventory)
                .and_then(|(drawing_id, create_num, facility_id)| {
                    ctx.client
                        .send_craft_request(drawing_id, create_num, facility_id)
                        .map(|_| ())
                });
            if let Err(error) = result {
                ctx.survival.status_banner = error;
                ctx.survival.status_banner_secs = 3.5;
            }
        }
        InGameHudAction::BagSelectSlot(sel) => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if sel.zone == BagZone::Coffer && sel.index >= crate::net::protocol::SAFE_BOX_CELLS {
                // [designed] The last two cells are never unlocked here.
                ctx.survival.status_banner = "This Safe Box cell is locked".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            } else if bag.selected == Some(sel) {
                bag.selected = None;
            } else if bag.slot(sel).is_some() {
                bag.selected = Some(sel);
            }
        }
        InGameHudAction::BagCloseDesc => {
            if let Some(ref mut bag) = ctx.bag {
                bag.selected = None;
            }
        }
        InGameHudAction::BagUseSelected => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if refuses_safe_item(bag, &ctx.configs, &ctx.l10n, &mut ctx.survival) {
                return;
            }
            let worn = bag.worn_armour();
            match bag.use_selected(&ctx.configs, &ctx.craft_catalog.catalog) {
                Some(
                    BagUseOutcome::Healed { item_id }
                    | BagUseOutcome::Consumed { item_id }
                    | BagUseOutcome::UsedInWorld { item_id },
                ) => {
                    ctx.client.send_bag_action(item_id, BagAction::Use, 1);
                }
                Some(BagUseOutcome::LearnedDrawing { drawing_id }) => {
                    ctx.client.send_learn_drawing(drawing_id);
                    ctx.survival.learned_drawings.insert(drawing_id);
                    ctx.survival.status_banner = format!("Learned blueprint #{drawing_id}");
                    ctx.survival.status_banner_secs = 3.5;
                }
                Some(BagUseOutcome::EquippedOptic { .. }) => {
                    ctx.survival.status_banner =
                        format!("Equipped optic ({})", bag.active_scope_label());
                    ctx.survival.status_banner_secs = 3.0;
                }
                Some(BagUseOutcome::EquippedGun { item_id, slot }) => {
                    ctx.survival.exit_build_mode();
                    ctx.survival.active_slot = slot;
                    ctx.survival.status_banner = format!("Weapon {item_id} readied in slot [{}]", slot + 1);
                    ctx.survival.status_banner_secs = 3.0;
                }
                None => {
                    ctx.survival.status_banner = "This item cannot be used directly".to_owned();
                    ctx.survival.status_banner_secs = 2.5;
                }
            }
            send_worn_changes(&mut ctx.client, worn, bag.worn_armour());
        }
        InGameHudAction::BagEquipSelected => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if refuses_safe_item(bag, &ctx.configs, &ctx.l10n, &mut ctx.survival) {
                return;
            }
            let worn = bag.worn_armour();
            match bag.equip_or_unequip_selected(&ctx.configs) {
                Ok(Some(item_id)) => {
                    ctx.survival.status_banner = format!(
                        "Equipment updated (DEF +{:.0} | Optic: {})",
                        bag.armor_defense,
                        bag.equipped_optic_id.map_or("None", |_| bag.active_scope_label())
                    );
                    ctx.survival.status_banner_secs = 3.0;
                    let _ = item_id;
                }
                Ok(None) => {}
                Err(msg) => {
                    ctx.survival.status_banner = msg;
                    ctx.survival.status_banner_secs = 2.5;
                }
            }
            send_worn_changes(&mut ctx.client, worn, bag.worn_armour());
        }
        InGameHudAction::BagToShortcut => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if bag.move_to_quickbar(None) {
                ctx.survival.status_banner = "Pinned item to quick-use hotbar".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            } else {
                ctx.survival.status_banner = "Quick-use hotbar is full".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            }
        }
        InGameHudAction::BagOutShortcut => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if bag.remove_from_quickbar(&ctx.configs) {
                ctx.survival.status_banner = "Returned item from hotbar to backpack".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            }
        }
        InGameHudAction::BagToggleCoffer => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            match bag.safe_box_request(&ctx.configs) {
                Ok((item_id, action, param, amount)) => {
                    ctx.client.send_world_op_arg(
                        crate::net::protocol::OP_BAG_ACTION,
                        item_id as u32,
                        action as u8,
                        param,
                        amount,
                        Vec3::ZERO,
                    );
                    bag.selected = None;
                }
                // Nothing is selected.
                Err(0) => {}
                Err(string_id) => {
                    let name = bag
                        .selected
                        .and_then(|sel| bag.slot(sel))
                        .map(|item| crate::builder_manager::item_name(item.item_id, &ctx.configs, &ctx.l10n))
                        .unwrap_or_default();
                    ctx.survival.status_banner = ctx.configs.get_string(&ctx.l10n, string_id, &[&name]);
                    ctx.survival.status_banner_secs = 2.5;
                }
            }
        }
        InGameHudAction::BagToggleCofferExpand => {
            if let Some(ref mut bag) = ctx.bag {
                bag.coffer_expanded = !bag.coffer_expanded;
            }
        }
        // `BagPage.OnClickSplit`: the count is chosen in `BagSplitPanel`.
        InGameHudAction::BagSplitSelected => {
            let ins_id = ctx
                .bag
                .as_ref()
                .and_then(|bag| bag.selected.and_then(|sel| bag.slot(sel)))
                .and_then(|item| u32::try_from(item.ins_id).ok());
            if let Some(ins_id) = ins_id {
                ctx.open
                    .write(OpenPortedAbout(crate::ported::bag_split_panel::PANEL, ins_id));
            }
        }
        InGameHudAction::BagCombineStacks => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            let merged = bag.combine_stacks(&ctx.configs);
            ctx.survival.status_banner = if merged > 0 {
                format!("Merged {merged} stack(s)")
            } else {
                "No duplicate partial stacks to combine".to_owned()
            };
            ctx.survival.status_banner_secs = 2.5;
        }
        InGameHudAction::BagDiscardSelected => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if refuses_safe_item(bag, &ctx.configs, &ctx.l10n, &mut ctx.survival) {
                return;
            }
            if let Some((item_id, qty)) = bag.discard_selected() {
                // The op carries one byte, so a larger stack goes out in several sacks.
                let mut left = qty;
                while left > 0 {
                    let part = left.min(i32::from(u8::MAX));
                    ctx.client.send_bag_action(item_id, BagAction::Discard, part as u8);
                    left -= part;
                }
            }
        }
        InGameHudAction::BagOneKeyEquip => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            let worn = bag.worn_armour();
            let equipped = bag.onekey_equip(&ctx.configs);
            send_worn_changes(&mut ctx.client, worn, bag.worn_armour());
            ctx.survival.status_banner = if equipped > 0 {
                format!(
                    "Auto-equipped {equipped} piece(s) (DEF +{:.0})",
                    bag.armor_defense
                )
            } else {
                "All best gear/optics already equipped".to_owned()
            };
            ctx.survival.status_banner_secs = 3.0;
        }
        InGameHudAction::SelectDevice(item) => {
            if let Some((kind, _)) = device_part(item) {
                ctx.survival.pick_device(item, kind);
            } else {
                let name = crate::builder_manager::item_name(item, &ctx.configs, &ctx.l10n);
                ctx.survival.status_banner = format!("{name} cannot be placed yet");
                ctx.survival.status_banner_secs = 3.0;
            }
        }
        InGameHudAction::SelectBuildPiece(kind) => {
            ctx.survival.enter_build_mode(kind);
            if let Some(ref mut b) = ctx.builder {
                b.build_bar_expanded = ctx.survival.build_mode;
            }
        }
    }
}

/// Shows `BagItemInfoPanel`, the "where to get it" box, for an item.
fn open_item_info(open: &mut MessageWriter<OpenPortedAbout>, item_id: i32) {
    if let Ok(item_id) = u32::try_from(item_id) {
        open.write(OpenPortedAbout(crate::ported::bag_item_info_panel::PANEL, item_id));
    }
}

/// Says that the server took the discarded stack (`SDiscardItemHandle`, cfg.Strings
/// 42). [ARM64 0x1950C40]
fn announce_discard(
    mut bag: ResMut<BagMgr>,
    mut alerts: ResMut<crate::ui::alert_box::AlertMgr>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
) {
    if bag.discard_confirmed {
        bag.discard_confirmed = false;
        alerts.force_show_str_id(&configs, &l10n, 42, &[]);
    }
}

/// Product batches affordable from current native ingredient quantities.
fn maximum_craft_quantity(drawing: &DrawingCfgEntry, inventory: &BTreeMap<i32, i32>) -> i32 {
    let mut required = BTreeMap::<i32, i64>::new();
    for material in &drawing.material {
        if material.num <= 0 {
            return 0;
        }
        *required.entry(material.item_id).or_default() += i64::from(material.num);
    }
    required
        .into_iter()
        .fold(drawing.once_max_create.max(0), |max, (item_id, num)| {
            let stock = i64::from(inventory.get(&item_id).copied().unwrap_or(0).max(0));
            max.min((stock / num).min(i64::from(i32::MAX)) as i32)
        })
}

/// Keeps the selected native identity and signed quantity intact for the transport.
pub fn prepare_craft_request(
    configs: &GameConfigs,
    survival: &SurvivalSessionState,
    inventory: &BTreeMap<i32, i32>,
) -> Result<(i32, i32, i64), String> {
    let drawing_id = survival.craft_selected_drawing.ok_or("Select a recipe")?;
    let drawing = configs
        .drawing_cfgs
        .iter()
        .find(|drawing| drawing.id == drawing_id)
        .ok_or("Unknown recipe")?;
    if survival.craft_quantity <= 0 || survival.craft_quantity > drawing.once_max_create {
        return Err("Invalid production quantity".to_owned());
    }
    if survival.craft_context().is_locked(drawing) {
        return Err("Recipe has not been learned".to_owned());
    }
    if survival.craft_quantity > maximum_craft_quantity(drawing, inventory) {
        return Err("Insufficient materials".to_owned());
    }
    Ok((drawing_id, survival.craft_quantity, -1))
}

#[derive(SystemParam)]
struct HudSurvivalStateCtx<'w> {
    asset_server: Res<'w, AssetServer>,
    images: Res<'w, Assets<Image>>,
    l10n: Res<'w, LocalizationDb>,
    configs: Option<Res<'w, GameConfigs>>,
    client: Res<'w, NetClientState>,
    survival: Res<'w, SurvivalSessionState>,
    bag: Res<'w, BagMgr>,
    craft_ui: Res<'w, CraftUiCatalog>,
    builder_opt: Option<Res<'w, BuilderManagerState>>,
    map_opt: Option<Res<'w, BattleMapState>>,
    gun_opt: Option<Res<'w, crate::weapons::ActiveGunController>>,
    battle_sc: Option<Res<'w, BattleScMgr>>,
    terrain_opt: Option<Res<'w, crate::world_physics::TerrainColliderGrid>>,
    scope_lens_mats: ResMut<'w, Assets<crate::game_shaders::ScopeLensUiMaterial>>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct ScopeAndBuildQueries<'w, 's> {
    /// The panel buttons under a held press.
    held: Query<'w, 's, &'static crate::ui::panel_loader::BoundNodeButtonMeta, With<bevy::ui::Pressed>>,
    scope_overlay_q: Query<
        'w,
        's,
        (&'static mut Node, &'static mut Visibility, &'static ComputedNode),
        (
            With<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<BattleLiveHudLayer>,
            Without<BuildSubBarRoot>,
            Without<BuildSubTile>,
        ),
    >,
    scope_img_q: Query<
        'w,
        's,
        (&'static mut ImageNode, &'static mut Node, &'static mut UiTransform),
        (
            With<ScopeReticleImage>,
            Without<ScopeReticleOverlay>,
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<BattleLiveHudLayer>,
            Without<BuildSubBarRoot>,
            Without<BuildSubTile>,
        ),
    >,
    scope_range_q: Query<
        'w,
        's,
        &'static mut Text,
        (
            With<ScopeRangeText>,
            Without<CrosshairPromptText>,
        ),
    >,
    sub_bar_q: Query<
        'w,
        's,
        &'static mut Node,
        (
            With<BuildSubBarRoot>,
            Without<BuildSubTile>,
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
        ),
    >,
    sub_tile_q: Query<
        'w,
        's,
        (
            &'static BuildSubTile,
            &'static mut Node,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        (
            Without<BuildSubBarRoot>,
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
        ),
    >,
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_ingame_survival_widgets(
    mut hud: HudSurvivalStateCtx,
    cam_q: Query<(&Transform, &crate::ingame::ArenaFollowCamera)>,
    local_ctrl_q: Query<
        (
            &crate::player_controller::BasePlayerController,
            &crate::player_controller::PlayerController,
        ),
        With<crate::ingame::LocalArenaAvatar>,
    >,
    holder_q: Query<&NativeBattlePanelHolder>,
    mut scope_build_q: ScopeAndBuildQueries,
    mut prompt_q: Query<
        &mut Text,
        (
            With<CrosshairPromptText>,
            Without<ScopeRangeText>,
        ),
    >,
    mut hint_pill_q: Query<
        &mut Node,
        (
            With<CrosshairHintPill>,
            Without<CraftOverlayRoot>,
            Without<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
            Without<BuildSubBarRoot>,
            Without<BuildSubTile>,
        ),
    >,
    mut craft_q: Query<
        &mut Node,
        (
            With<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
            Without<BuildSubBarRoot>,
            Without<BuildSubTile>,
        ),
    >,
    mut all_nodes: Query<
        &mut Node,
        (
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<ScopeReticleOverlay>,
            Without<ScopeReticleImage>,
            Without<BuildSubBarRoot>,
            Without<BuildSubTile>,
        ),
    >,
    mut all_vis: Query<
        &mut Visibility,
        (
            Without<CraftOverlayRoot>,
            Without<CrosshairHintPill>,
            Without<BattleLiveHudLayer>,
            Without<ScopeReticleOverlay>,
        ),
    >,
    mut all_imgs: Query<
        &mut ImageNode,
        (Without<ScopeReticleOverlay>, Without<ScopeReticleImage>),
    >,
    mut all_texts: Query<
        &mut Text,
        (
            Without<CrosshairPromptText>,
            Without<ScopeRangeText>,
        ),
    >,
) {
    if let Ok(mut text) = prompt_q.single_mut() {
        text.0.clone_from(&hud.survival.hovered_prompt);
    }
    let h_scale = holder_q.single().map_or(1.0, |h| h.frame_scale);
    let show_scope_early = local_ctrl_q
        .single()
        .is_ok_and(|(_, pc)| pc.aiming && pc.scope_toggled && pc.ads_blend > 0.55)
        && !hud.survival.craft_menu_open
        && !hud.survival.map_open
        && hud
            .gun_opt
            .as_deref()
            .and_then(|g| g.current_preset())
            .is_some();
    if let Ok(mut pill) = hint_pill_q.single_mut() {
        let show_build_ui = hud.survival.build_mode;
        // Above the chat line of the panel.
        pill.bottom = Val::Px(if show_build_ui { 312.0 } else { 240.0 } * h_scale);
        let show = !show_scope_early
            && !hud.survival.craft_menu_open && !hud.survival.map_open
            && !hud.survival.hovered_prompt.is_empty()
            && (hud.survival.hint_target || hud.survival.action_prompt
                || hud.survival.driving_vehicle_id != 0 || show_build_ui);
        pill.display = if show { Display::Flex } else { Display::None };
    }
    if let Ok(mut craft_node) = craft_q.single_mut() {
        craft_node.display = if hud.survival.craft_menu_open {
            Display::Flex
        } else {
            Display::None
        };
    }

    let Ok(h) = holder_q.single() else {
        return;
    };
    let s = h.frame_scale;

    // 1. Compass strip (`m_kedu/Image/m_compassImage`) + custom tactical marker bearing (`biaoji/m_marks`)
    let cam_yaw = cam_q.iter().next().map_or(0.0, |(_, c)| c.yaw);
    if let Some(strip_e) = h.compass_strip
        && let Ok(mut node) = all_nodes.get_mut(strip_e)
    {
        let norm_yaw = (-cam_yaw).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let left_px = (-320.0 - norm_yaw * 824.0) * s;
        node.left = Val::Px(left_px);
    }
    if let Some(m_root) = h.compass_marker_root {
        let player_xz = hud
            .client
            .local_player_state()
            .map_or(Vec2::ZERO, |p| Vec2::new(p.pos[0], p.pos[2]));
        let bearing = hud
            .map_opt
            .as_deref()
            .and_then(|m| active_compass_marker_bearing(player_xz, cam_yaw, &m.markers));
        if let Some((offset_norm, kind)) = bearing {
            BoundUiPanel::set_entity_active(m_root, true, &mut all_vis, &mut all_nodes);
            if let Ok(mut n) = all_nodes.get_mut(m_root) {
                n.left = Val::Px((300.0 + offset_norm * 270.0) * s);
            }
            if let Some(bg) = h.compass_marker_bg
                && let Ok(mut img) = all_imgs.get_mut(bg)
            {
                img.color = kind.tint();
            }
            if let Some(ic) = h.compass_marker_icon
                && let Ok(mut img) = all_imgs.get_mut(ic)
            {
                img.image = hud.asset_server.load(kind.icon_path());
            }
        } else {
            BoundUiPanel::set_entity_active(m_root, false, &mut all_vis, &mut all_nodes);
        }
    }

    // 2. Vitals (`xue_je_fs` HP, Hunger, Thirst)
    if let Some(e) = h.hp_fill
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        let max_hp = (100 + hud.bag.max_hp_bonus).max(1) as f32;
        let frac = (f32::from(hud.client.hp) / max_hp).clamp(0.0, 1.0);
        n.width = Val::Px(160.6 * s * frac);
        n.height = Val::Px(29.7 * s);
        if let Ok(mut img) = all_imgs.get_mut(e) {
            img.color = if frac > 0.55 {
                Color::srgba(0.22, 0.84, 0.44, 0.94)
            } else if frac > 0.25 {
                Color::srgba(0.92, 0.68, 0.22, 0.94)
            } else {
                Color::srgba(0.92, 0.26, 0.24, 0.94)
            };
        }
    }
    if let Some(e) = h.hp_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        t.0 = format!("{}/{}", hud.client.hp, 100 + hud.bag.max_hp_bonus);
    }
    let needs = hud.configs.as_deref().map(|configs| configs.combat_consts.needs).unwrap_or_default();
    if let Some(e) = h.hunger_fill
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        n.width = Val::Px(161.1 * s * (hud.survival.hunger / needs.hunger_max).clamp(0.0, 1.0));
        n.height = Val::Px(30.3 * s);
    }
    if let Some(e) = h.hunger_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        // The original writes the value over the maximum [observed ARM64 0x14C285C].
        t.0 = format!("{:.0}/{:.0}", hud.survival.hunger, needs.hunger_max);
    }
    if let Some(e) = h.water_fill
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        n.width = Val::Px(161.3 * s * (hud.survival.thirst / needs.thirst_max).clamp(0.0, 1.0));
        n.height = Val::Px(30.8 * s);
    }
    if let Some(e) = h.water_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        t.0 = format!("{:.0}/{:.0}", hud.survival.thirst, needs.thirst_max);
    }

    // The drink button, with the drop of the water it stands for.
    let fresh = hud.survival.drink_water;
    for (entity, shown) in [(h.drink_btn, fresh.is_some()), (h.drink_fresh, fresh == Some(true)), (h.drink_sea, fresh == Some(false))] {
        if let Some(e) = entity {
            BoundUiPanel::set_entity_active(e, shown, &mut all_vis, &mut all_nodes);
        }
    }
    // The warmth, and what it gives while the flame is held [observed ARM64
    // `BattlePanel.<AttachNonCombatBtnEvent>`].
    let heat = i32::from(hud.survival.heat);
    if let Some(e) = h.heat_root {
        BoundUiPanel::set_entity_active(e, heat > 0, &mut all_vis, &mut all_nodes);
    }
    let held = scope_build_q.held.iter().any(|button| button.node_name == "m_reneng");
    if let Some(e) = h.heat_desc {
        BoundUiPanel::set_entity_active(e, heat > 0 && held, &mut all_vis, &mut all_nodes);
    }
    if heat > 0
        && let Some(configs) = hud.configs.as_deref()
        && let Some(row) = configs.heat_effect_cfgs.iter().filter(|row| row.id <= heat).max_by_key(|row| row.id)
    {
        for &e in &h.heat_values {
            if let Ok(mut t) = all_texts.get_mut(e) {
                t.0 = heat.to_string();
            }
        }
        if let Some(e) = h.heat_detail
            && let Ok(mut t) = all_texts.get_mut(e)
        {
            let args = [needs.heat_secs.round() as i32, row.restore_hp, row.restore_hunger].map(|value| value.to_string());
            t.0 = configs.get_string(&hud.l10n, 853, &args.each_ref().map(String::as_str));
        }
    }

    // 3. Day/night clock + Helicopter boss radar icon (`m_map/zhou_ye`)
    let hrs = hud.survival.game_time_hours.rem_euclid(24.0);
    let hh = hrs.floor() as u32;
    let mm = ((hrs - hrs.floor()) * 60.0).floor() as u32;
    if let Some(e) = h.game_time_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        t.0 = format!("{hh:02}:{mm:02}");
    }
    let is_day = !crate::day_night::is_night(hrs);
    if let Some(d) = h.day_icon {
        BoundUiPanel::set_entity_active(d, is_day, &mut all_vis, &mut all_nodes);
    }
    if let Some(n) = h.night_icon {
        BoundUiPanel::set_entity_active(n, !is_day, &mut all_vis, &mut all_nodes);
    }
    if let Some(hi) = h.heli_has_icon {
        let has_heli = hud
            .client
            .vehicles
            .values()
            .any(|v| v.kind == VehicleKind::GunshipHeli && v.hp > 0)
            || hud
                .client
                .enemies
                .values()
                .any(|e| e.kind == EnemyKind::BossHelicopter && e.hp > 0);
        BoundUiPanel::set_entity_active(hi, has_heli, &mut all_vis, &mut all_nodes);
    }

    // 4. Underwater Oxygen (`m_shuixia`)
    if let Some(uw) = h.underwater_root {
        BoundUiPanel::set_entity_active(uw, hud.survival.in_water, &mut all_vis, &mut all_nodes);
    }
    if let Some(o2_e) = h.oxygen_fill
        && let Ok(mut n) = all_nodes.get_mut(o2_e)
    {
        n.height = Val::Px(149.0 * s * (hud.survival.oxygen / 100.0).clamp(0.0, 1.0));
    }
    if let Some(o2_e) = h.oxygen_text
        && let Ok(mut t) = all_texts.get_mut(o2_e)
    {
        t.0 = format!("{:.0}", hud.survival.oxygen.clamp(0.0, 100.0));
    }
    if let Some(wt_e) = h.water_depth_text
        && let Ok(mut t) = all_texts.get_mut(wt_e)
    {
        t.0 = format!("{:.1}m", hud.survival.water_depth);
    }

    // 5. Boss HP bar (`m_boss_headInfo`) when any world boss nearby & alive
    if let Some(boss_root) = h.boss_root {
        let player_pos = hud
            .client
            .local_player_state()
            .map_or(Vec3::ZERO, |p| Vec3::from_array(p.pos));
        let active_boss = hud
            .client
            .enemies
            .values()
            .filter(|e| {
                e.hp > 0 && e.kind.is_world_boss() && e.pos.distance(player_pos) <= 135.0
            })
            .min_by(|a, b| {
                a.pos
                    .distance_squared(player_pos)
                    .total_cmp(&b.pos.distance_squared(player_pos))
            });
        if let Some(boss) = active_boss {
            BoundUiPanel::set_entity_active(boss_root, true, &mut all_vis, &mut all_nodes);
            if let Some(te) = h.boss_name_text
                && let Ok(mut t) = all_texts.get_mut(te)
            {
                let status_tag = if boss.burning {
                    " [BURNING]"
                } else if boss.smoke {
                    " [SMOKE]"
                } else {
                    ""
                };
                t.0 = format!("{}{status_tag} ({}/{})", boss.kind.label(), boss.hp, boss.max_hp);
            }
            if let Some(fe) = h.boss_hp_fill
                && let Ok(mut n) = all_nodes.get_mut(fe)
            {
                let frac = (boss.hp as f32 / boss.max_hp.max(1) as f32).clamp(0.0, 1.0);
                n.width = Val::Px(322.7 * s * frac);
            }
            if let Some(ic_e) = h.boss_head_icon
                && let Ok(mut img) = all_imgs.get_mut(ic_e)
            {
                let icon_path = hud.configs.as_deref().map_or_else(
                    || match boss.kind {
                        EnemyKind::BossHelicopter | EnemyKind::BossTank => {
                            "ui/BattleMapPanel_icon_monster.png".to_owned()
                        }
                        _ => "ui/head_k_sangshi.png".to_owned(),
                    },
                    |cfgs| crate::monster_controller::head_icon_asset(boss.cfg, cfgs),
                );
                img.image = hud.asset_server.load(icon_path);
                img.color = Color::WHITE;
            }
        } else {
            BoundUiPanel::set_entity_active(boss_root, false, &mut all_vis, &mut all_nodes);
        }
    }

    // 5b. Battle EXP bar (`m_exp_tiao`), level text, and radiation indicator (`fs`)
    if let Some(sc) = hud.battle_sc.as_deref() {
        if let Some(fe) = h.exp_fill
            && let Ok(mut n) = all_nodes.get_mut(fe)
        {
            let frac = (sc.exp as f32 / sc.next_level_exp.max(1) as f32).clamp(0.0, 1.0);
            n.width = Val::Px(876.0 * s * frac);
        }
        if let Some(le) = h.level_text
            && let Ok(mut t) = all_texts.get_mut(le)
        {
            t.0 = format!("{}", sc.level);
        }
        if let Some(re) = h.radiation_root {
            let show_rad = sc.is_enter_radiation || sc.radiation > 0.5;
            BoundUiPanel::set_entity_active(re, show_rad, &mut all_vis, &mut all_nodes);
        }
        if let Some(rt) = h.radiation_text
            && let Ok(mut t) = all_texts.get_mut(rt)
        {
            t.0 = format!("{:.0}", sc.radiation);
        }
    } else if let Some(re) = h.radiation_root {
        BoundUiPanel::set_entity_active(re, false, &mut all_vis, &mut all_nodes);
    }

    // 7. Bottom quickbar (7 player slots) XOR exclusive build bar (`btn_changeButton` / `KeyV`)
    let show_build_bar = !show_scope_early
        && hud.survival.build_mode;
    if let Ok(mut sb_node) = scope_build_q.sub_bar_q.single_mut() {
        // The Device category has its own row, of held items.
        sb_node.display = if show_build_bar && !hud.survival.category_closed && hud.survival.active_build_cat != HotbarItem::DEVICE_CATEGORY {
            Display::Flex
        } else {
            Display::None
        };
    }
    let active_build_kind = match hud.survival.active_item() {
        HotbarItem::Build(k) => k,
        _ => hud.survival.ghost_kind,
    };
    let category = HotbarItem::BUILD_CATEGORY_PIECES[hud.survival.active_build_cat];
    for (tile, mut tn, mut tbg, mut tborder) in &mut scope_build_q.sub_tile_q {
        let vis_tile = show_build_bar && !hud.survival.category_closed && category.contains(&tile.kind);
        tn.display = if vis_tile {
            Display::Flex
        } else {
            Display::None
        };
        let is_selected = tile.kind == active_build_kind;
        *tbg = BackgroundColor(if is_selected {
            Color::srgba(0.18, 0.42, 0.32, 0.94)
        } else {
            Color::srgba(0.10, 0.14, 0.22, 0.88)
        });
        *tborder = BorderColor::all(if is_selected {
            Color::srgb(0.32, 0.96, 0.62)
        } else {
            Color::srgba(0.36, 0.52, 0.72, 0.68)
        });
    }
    if let Some(bl) = h.build_limit_root {
        BoundUiPanel::set_entity_active(bl, show_build_bar, &mut all_vis, &mut all_nodes);
    }
    if let Some(fb) = h.free_build_btn {
        BoundUiPanel::set_entity_active(fb, show_build_bar, &mut all_vis, &mut all_nodes);
    }
    if show_build_bar {
        let root_cnt = hud
            .client
            .structures
            .values()
            .filter(|st| {
                matches!(
                    st.kind,
                    BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation
                )
            })
            .count();
        let total_cnt = hud.client.structures.len();
        let stab = hud
            .builder_opt
            .as_deref()
            .map_or(100, |b| b.last_stability_pct);
        if let Some(rn) = h.build_root_num_text
            && let Ok(mut t) = all_texts.get_mut(rn)
        {
            t.0 = format!("Foundations {root_cnt}/100");
        }
        if let Some(pn) = h.build_part_num_text
            && let Ok(mut t) = all_texts.get_mut(pn)
        {
            t.0 = format!("Parts {total_cnt}/100 | Stability {stab}%");
        }
    }
    if let Some(bt) = h.build_types_root {
        BoundUiPanel::set_entity_active(bt, show_build_bar, &mut all_vis, &mut all_nodes);
    }
    if let Some(bi) = h.bag_items_root {
        BoundUiPanel::set_entity_active(bi, !show_build_bar, &mut all_vis, &mut all_nodes);
    }
    let is_free = hud.builder_opt.as_deref().is_some_and(|b| b.free_build_mode);
    if let Some(on_e) = h.free_build_on {
        BoundUiPanel::set_entity_active(on_e, show_build_bar && is_free, &mut all_vis, &mut all_nodes);
    }
    if let Some(off_e) = h.free_build_off {
        BoundUiPanel::set_entity_active(off_e, show_build_bar && !is_free, &mut all_vis, &mut all_nodes);
    }
    if let Some(c_light) = h.change_btn_light {
        BoundUiPanel::set_entity_active(c_light, show_build_bar, &mut all_vis, &mut all_nodes);
    }
    let active_gun = hud.gun_opt.as_deref().and_then(|g| g.current_preset().map(|p| (g, p)));
    if let Some(info_e) = h.item1_gun_info {
        BoundUiPanel::set_entity_active(info_e, active_gun.is_some(), &mut all_vis, &mut all_nodes);
    }
    for (idx, pip_opt) in h.item1_blue_pips.iter().enumerate() {
        if let Some(pip_e) = *pip_opt {
            let lit = active_gun.is_some() && idx == 0 && hud.bag.equipped_optic_id.is_some();
            BoundUiPanel::set_entity_active(pip_e, lit, &mut all_vis, &mut all_nodes);
        }
    }
    // `BattlePanel.OnItemListChange`: the gears, the percent and the green fill show the
    // first job of the queue, and only while there is one.
    let crafted = hud.client.craft_queue.first().map(craft_share);
    if let Some(slider) = h.pack_slider {
        BoundUiPanel::set_entity_active(slider, crafted.is_some(), &mut all_vis, &mut all_nodes);
    }
    if let Some(share) = crafted {
        if let Some(pack_t) = h.pack_rate_text
            && let Ok(mut t) = all_texts.get_mut(pack_t)
        {
            // `cfg.Strings` 268, rounded up as `b__0` does.
            let percent = ((share * 100.0).ceil() as u32).to_string();
            t.0 = hud
                .configs
                .as_deref()
                .map_or_else(|| format!("{percent}%"), |configs| configs.get_string(&hud.l10n, 268, &[&percent]));
        }
        if let Some(fill) = h.pack_fill {
            if let Ok(mut node) = all_nodes.get_mut(fill) {
                node.top = Val::Percent((1.0 - share) * 100.0);
                node.height = Val::Percent(share * 100.0);
            }
            // Cut the picture to the part that shows, so that it is not squashed.
            if let Ok(mut img) = all_imgs.get_mut(fill)
                && let Some(size) = hud.images.get(&img.image).map(|image| image.size().as_vec2())
            {
                img.rect = Some(Rect::new(0.0, size.y * (1.0 - share), size.x, size.y));
            }
        }
    }
    for i in 0..7 {
        let sel = !show_build_bar && hud.survival.active_slot == i;
        if let Some(hl) = h.item_highlights[i] {
            BoundUiPanel::set_entity_active(hl, sel, &mut all_vis, &mut all_nodes);
        }
        let slotted = hud.bag.quick_use_slots.get(i).and_then(Option::as_ref);
        if let Some(ic_e) = h.item_icons[i] {
            let icon_path_opt = slotted.and_then(|item| hud.craft_ui.icons.get(&item.item_id).cloned());
            if let Some(path) = icon_path_opt {
                if let Ok(mut vis) = all_vis.get_mut(ic_e) {
                    *vis = Visibility::Inherited;
                }
                if let Ok(mut img) = all_imgs.get_mut(ic_e) {
                    img.image = hud.asset_server.load(path);
                    img.color = Color::WHITE;
                }
            } else if let Ok(mut vis) = all_vis.get_mut(ic_e) {
                *vis = Visibility::Hidden;
            }
        }
        if let Some(nt) = h.item_nums[i]
            && let Ok(mut t) = all_texts.get_mut(nt)
        {
            t.0 = match slotted {
                Some(item) if sel && active_gun.is_some_and(|(_, preset)| preset.id == item.item_id) => {
                    format!("{}/{}", active_gun.unwrap().0.cur_mag, crate::weapons::reserve_ammo(&hud.client, active_gun.map(|(_, preset)| &preset.stats)))
                }
                Some(item) if item.num > 1 => format!("x{}", item.num),
                Some(_) => format!("[{}]", i + 1),
                None => String::new(),
            };
        }
    }

    // 8. Dynamic crosshair spread, hit marker flash (`m_shanghaizhunxing`), and ADS Scope Reticle overlay
    let (aiming, ads_blend, scope_toggled) = local_ctrl_q
        .single()
        .map(|(_, pc)| (pc.aiming, pc.ads_blend, pc.scope_toggled))
        .unwrap_or((false, 0.0, false));
    let optic = crate::optics::Optic::equipped(hud.survival.active_item(), hud.bag.equipped_optic_id);
    let show_scope = optic.is_some() && aiming
        && scope_toggled
        && ads_blend > 0.55
        && !hud.survival.craft_menu_open
        && !hud.survival.map_open
        && active_gun.is_some();

    if let Ok((mut sn, mut sv, computed)) = scope_build_q.scope_overlay_q.single_mut() {
        sn.display = if show_scope {
            Display::Flex
        } else {
            Display::None
        };
        *sv = if show_scope {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if let Some(optic) = optic.filter(|_| show_scope) {
            let aspect = if computed.size().y > 0.0 { computed.size().x / computed.size().y } else { h.frame_aspect };
            let aperture = 0.36 * aspect.min(1.0);
            if let Some(mut mat) = hud.scope_lens_mats.get_mut(&h.scope_lens_mat) {
                mat.uniforms.params = Vec4::new(aspect, aperture, optic.shader_mode(), 0.0);
            }
            if let Ok((mut image, mut node, mut transform)) = scope_build_q.scope_img_q.single_mut() {
                if let Some((path, width, height, aim_y)) = optic.sprite() {
                    node.display = Display::Flex;
                    image.image = hud.asset_server.load(path);
                    node.width = Val::Auto;
                    node.aspect_ratio = Some(width / height);
                    node.height = Val::Percent(if optic == crate::optics::Optic::Vss { aperture * 200.0 } else { height / 720.0 * 100.0 * aspect.min(1.0) });
                    transform.translation = Val2::percent(0.0, (0.5 - aim_y / height) * 100.0);
                } else { node.display = Display::None; }
            }
            if let Ok(mut rt) = scope_build_q.scope_range_q.single_mut() {
                let dist_str = if let Some((cam_tf, _)) = cam_q.iter().next()
                    && let Some(terrain) = hud.terrain_opt.as_deref()
                {
                    let structures: Vec<_> = hud.client.structures.values().cloned().collect();
                    let enemies: Vec<_> = hud.client.enemies.values().cloned().collect();
                    let ray = Ray3d::new(
                        cam_tf.translation + *cam_tf.forward() * 0.6,
                        cam_tf.forward(),
                    );
                    crate::world_physics::raycast_world(
                        terrain,
                        &structures,
                        &[],
                        &enemies,
                        &[],
                        ray,
                        250.0,
                        hud.client.local_player_id,
                    )
                    .map_or_else(|| ">250m".to_owned(), |hit| format!("{:.0}m", hit.dist))
                } else {
                    "---m".to_owned()
                };
                rt.0 = format!(
                    "{} | Range {dist_str} | [Scroll] Zoom | [MMB] Exit Scope",
                    optic.label()
                );
            }
        }
    }

    if let Some(ch_root) = h.crosshair_root {
        let show_crosshair = !show_scope && !hud.survival.craft_menu_open && !hud.survival.map_open;
        BoundUiPanel::set_entity_active(ch_root, show_crosshair, &mut all_vis, &mut all_nodes);
        if show_crosshair {
            // `BattlePanel.OnSyncAimRadius`: the arms stand the aim circle's radius off the
            // middle, and without a gun only the point is shown. Their parent is 100 units
            // across, so a unit is a percent.
            let armed = active_gun.is_some();
            for (entity, shown) in [(h.crosshair_gun, armed), (h.crosshair_point, !armed)] {
                if let Some(entity) = entity {
                    BoundUiPanel::set_entity_active(entity, shown, &mut all_vis, &mut all_nodes);
                }
            }
            let spread_pct = active_gun.map_or(0.0, |(gun, _)| gun.aim.radius());
            if let Some(up) = h.crosshair_arms[0]
                && let Ok(mut n) = all_nodes.get_mut(up)
            {
                n.top = Val::Percent(29.0 - spread_pct);
            }
            if let Some(dn) = h.crosshair_arms[1]
                && let Ok(mut n) = all_nodes.get_mut(dn)
            {
                n.top = Val::Percent(50.0 + spread_pct);
            }
            if let Some(lf) = h.crosshair_arms[2]
                && let Ok(mut n) = all_nodes.get_mut(lf)
            {
                n.left = Val::Percent(29.0 - spread_pct);
            }
            if let Some(rt) = h.crosshair_arms[3]
                && let Ok(mut n) = all_nodes.get_mut(rt)
            {
                n.left = Val::Percent(50.0 + spread_pct);
            }
        }
    }
    if let Some(hm) = h.hit_marker {
        BoundUiPanel::set_entity_active(
            hm,
            hud.survival.hit_marker_secs > 0.0,
            &mut all_vis,
            &mut all_nodes,
        );
    }
}

/// How far along the first job of the craft queue is, `0..1`: the time gone of the
/// item being made over the time of all that are left of the job
/// (`ScProduceMgr.ChangeFinishTime` counts them together).
fn craft_share(job: &crate::net::protocol::NetCraftQueueDto) -> f32 {
    let whole = job.batch_ms as f32 * job.remaining_count.max(1) as f32;
    (job.batch_ms.saturating_sub(job.remaining_ms) as f32 / whole.max(1.0)).clamp(0.0, 1.0)
}

/// Shows the operate panel while a placed structure is aimed at or its menu is
/// open, with the hammer's column when a hammer or a piece is in hand and the
/// object's otherwise, and in it the buttons that the part has for this player.
fn update_operates_panel(
    panel_q: Query<&OperatesPanel>,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    menu: Option<Res<object_menu::ObjectMenu>>,
    mut vis_q: Query<&mut Visibility>,
    mut node_q: Query<&mut Node>,
) {
    let Ok(panel) = panel_q.single() else {
        return;
    };
    let open_on = menu.and_then(|menu| menu.open_on);
    let aimed = open_on.or(survival.aimed_structure_id);
    if let Some(root) = panel.root {
        BoundUiPanel::set_entity_active(root, aimed.is_some(), &mut vis_q, &mut node_q);
    }
    // The two columns lie over each other, as in the original.
    let hammer = open_on.is_none()
        && (survival.build_mode
            || matches!(survival.active_item(), HotbarItem::Hammer | HotbarItem::Build(_)));
    for (column, on) in [(panel.hammer, hammer), (panel.object.root, !hammer)] {
        if let Some(column) = column {
            BoundUiPanel::set_entity_active(column, on, &mut vis_q, &mut node_q);
        }
    }
    let ops = aimed
        .and_then(|id| client.structures.get(&id))
        .map(|part| part_ops(part, &client))
        .unwrap_or_default();
    let rows_on = [ops.upgrade, ops.relocate, ops.rotate, ops.demolish, ops.repair];
    for (button, on) in panel.part_rows.into_iter().zip(rows_on) {
        if let Some(button) = button {
            BoundUiPanel::set_entity_active(button, on, &mut vis_q, &mut node_q);
        }
    }
    close_up(&panel.hammer_buttons, &mut node_q);
}

/// The original's column is a `VerticalLayoutGroup`: the shown buttons stand one under another
/// from its top, with no room kept for a hidden one.
fn close_up(buttons: &[Entity], node_q: &mut Query<&mut Node>) {
    let mut top = 0.0;
    for &button in buttons {
        let Ok(mut node) = node_q.get_mut(button) else {
            continue;
        };
        let Val::Percent(height) = node.height else {
            continue;
        };
        if node.display == Display::None {
            continue;
        }
        if node.top != Val::Percent(top) {
            node.top = Val::Percent(top);
        }
        top += height;
    }
}

/// Names the bound key on each operate button while the key works, which is in
/// build mode. Rotate has none: in build mode its key turns the piece in hand. The
/// category buttons show theirs on their badge.
fn update_operate_key_labels(
    panel_q: Query<&OperateKeyLabels>,
    survival: Res<SurvivalSessionState>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    mut text_q: Query<&mut Text>,
) {
    let Ok(labels) = panel_q.single() else {
        return;
    };
    for &(entity, name, action) in &labels.0 {
        let key = || crate::settings::action_label(&configs, &profile, action);
        let label = match name {
            Some(name) if survival.build_mode => format!("{name} [{}]", key()),
            Some(name) => name.to_owned(),
            None => key(),
        };
        if let Ok(mut text) = text_q.get_mut(entity)
            && text.0 != label
        {
            text.0 = label;
        }
    }
}

#[allow(clippy::type_complexity)]
fn sync_battle_live_hud_visibility(
    survival: Res<SurvivalSessionState>,
    cam_q: Query<&crate::ingame::ArenaFollowCamera>,
    mut live_layers: Query<(&mut Visibility, &mut Node), With<BattleLiveHudLayer>>,
    mut hint_q: Query<
        (&mut Visibility, &mut Node),
        (With<CrosshairHintPill>, Without<BattleLiveHudLayer>),
    >,
) {
    let show_live = !survival.craft_menu_open && !survival.map_open && !survival.settings_open;
    for (mut vis, mut node) in &mut live_layers {
        *vis = if show_live {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        node.display = if show_live {
            Display::Flex
        } else {
            Display::None
        };
    }
    let hide_hint = survival.settings_open || survival.craft_menu_open
        || survival.map_open
        || cam_q.iter().any(|cam| cam.smoke_override);
    for (mut vis, mut node) in &mut hint_q {
        if hide_hint {
            *vis = Visibility::Hidden;
            node.display = Display::None;
        } else {
            *vis = Visibility::Inherited;
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn update_battle_minimap_blips(
    client: Res<NetClientState>,
    viewport: Query<&ComputedNode, With<MinimapViewport>>,
    map_opt: Option<Res<BattleMapState>>,
    freighter_opt: Option<Res<crate::boss_vehicles::CoastalFreighterState>>,
    avatar: Query<&Transform, With<crate::ingame::LocalArenaAvatar>>,
    mut arrow_q: Query<&mut UiTransform, With<MinimapPlayerArrow>>,
    mut blip_q: Query<(&MinimapBlip, &mut Node, &mut BackgroundColor)>,
) {
    let Some(local) = client.local_player_state() else {
        return;
    };
    let Ok(view) = viewport.single() else { return; };
    let half = view.size() * (view.inverse_scale_factor() * 0.5);
    if half.min_element() <= 0.0 { return; }
    let Some(map) = map_opt.as_deref() else { return; };
    let (origin, forward) = avatar.single().map_or_else(
        |_| (Vec2::new(local.pos[0], local.pos[2]), Vec2::new(local.yaw.sin(), local.yaw.cos())),
        |pose| (pose.translation.xz(), (pose.rotation * Vec3::Z).xz()));

    if let Ok(mut arrow_tf) = arrow_q.single_mut() {
        arrow_tf.rotation = map.radar_heading(origin, forward);
    }

    let mut blips = Vec::new();
    let mut push_world = |w_xz: Vec2, sz: f32, col: Color| {
        let offset = map.radar_offset(origin, w_xz, 1.0) * half;
        if (offset.abs() + sz * 0.5).cmple(half).all() {
            blips.push((offset, sz, col));
        }
    };

    if let Some(map_state) = map_opt.as_deref() {
        for m in &map_state.markers {
            push_world(m.world_xz, 8.0, m.kind.tint());
        }
    }
    for peer in client.visible_peers.values().filter(|peer| peer.player_id != local.player_id) {
        push_world(Vec2::new(peer.pos[0], peer.pos[2]), 5.0, Color::srgb(0.95, 0.52, 0.73));
    }
    for e in client.enemies.values() {
        if e.hp == 0 {
            continue;
        }
        let (col, sz) = match e.kind {
            EnemyKind::BossHelicopter => (Color::srgb(1.0, 0.48, 0.14), 9.5),
            EnemyKind::BossTank => (Color::srgb(0.95, 0.14, 0.28), 9.5),
            EnemyKind::PortBossMech => (Color::srgb(1.0, 0.18, 0.22), 9.0),
            _ => (Color::srgb(0.95, 0.32, 0.30), 5.5),
        };
        push_world(Vec2::new(e.pos.x, e.pos.z), sz, col);
    }
    for v in client.vehicles.values().filter(|vehicle| vehicle.driver_id != local.player_id) {
        let col = match v.kind {
            VehicleKind::CustomShopTank => Color::srgb(1.0, 0.72, 0.24),
            VehicleKind::HuracanSportsCar => Color::srgb(1.0, 0.38, 0.42),
            k if k.is_watercraft() => Color::srgb(0.32, 0.94, 0.96),
            _ => Color::srgb(0.96, 0.98, 1.0),
        };
        push_world(Vec2::new(v.pos.x, v.pos.z), 7.0, col);
    }
    if let Some(fr) = freighter_opt.as_deref().filter(|f| f.active) {
        push_world(
            Vec2::new(fr.pos.x, fr.pos.z),
            8.0,
            Color::srgb(0.45, 0.78, 1.0),
        );
    }
    for d in client.loot_drops.values() {
        push_world(Vec2::new(d.pos.x, d.pos.z), 5.5, Color::srgb(0.28, 0.90, 0.95));
    }
    for st in client.structures.values().filter(|_| map.show_structures) {
        let col = match st.kind {
            BuildPieceKind::Turret => Color::srgb(0.35, 0.88, 0.55),
            BuildPieceKind::ElectricTurret => Color::srgb(0.25, 0.85, 1.0),
            BuildPieceKind::Generator | BuildPieceKind::Battery => Color::srgb(0.98, 0.90, 0.25),
            _ => Color::srgb(0.96, 0.68, 0.24),
        };
        push_world(Vec2::new(st.pos.x, st.pos.z), 4.5, col);
    }

    blips.sort_by(|left, right| left.0.length_squared().total_cmp(&right.0.length_squared()).then(left.0.x.total_cmp(&right.0.x)));
    for (tag, mut node, mut bg) in &mut blip_q {
        if let Some(&(offset, sz, col)) = blips.get(tag.0) {
            let Vec2 { x: bx, y: by } = offset + half - sz * 0.5;
            node.display = Display::Flex;
            node.left = Val::Px(bx);
            node.top = Val::Px(by);
            node.width = Val::Px(sz);
            node.height = Val::Px(sz);
            *bg = BackgroundColor(col);
        } else {
            node.display = Display::None;
        }
    }
}

#[cfg(test)]
mod crafting_tests {
    use super::*;
    use crate::config::DecodedOcFile;
    use crate::world_physics::ReplicatedStructure;
    use crate::ui::panel_loader::find_panel_node_dto;
    use std::sync::OnceLock;

    fn configs() -> GameConfigs {
        static DRAWINGS: OnceLock<Vec<DrawingCfgEntry>> = OnceLock::new();
        GameConfigs {
            drawing_cfgs: DRAWINGS
                .get_or_init(|| {
                    let decoded: DecodedOcFile<DrawingCfgEntry> = serde_json::from_str(
                        &std::fs::read_to_string(
                            resolve_assets_root().join("config/cfg.DrawingCfg.json"),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                    decoded.records
                })
                .clone(),
            ..default()
        }
    }

    #[test]
    fn the_craft_gears_count_the_time_of_the_first_job() {
        let job = |remaining_count, remaining_ms| crate::net::protocol::NetCraftQueueDto {
            drawing_id: 1,
            remaining_count,
            remaining_ms,
            batch_ms: 10_000,
            facility_id: 0,
        };
        assert_eq!(craft_share(&job(1, 10_000)), 0.0);
        assert_eq!(craft_share(&job(1, 6_100)), 0.39);
        assert_eq!(craft_share(&job(3, 5_000)), 5_000.0 / 30_000.0);
        assert_eq!(craft_share(&job(1, 0)), 1.0);
    }

    #[test]
    fn selected_native_recipe_and_large_quantity_survive_request_preparation() {
        let configs = configs();
        let mut survival = SurvivalSessionState {
            craft_selected_drawing: Some(57100),
            craft_quantity: 999,
            ..default()
        };
        let stock = BTreeMap::from([(50003, 4995)]);
        assert_eq!(
            prepare_craft_request(&configs, &survival, &stock),
            Ok((57100, 999, -1))
        );
        survival.craft_selected_drawing = Some(57021);
        survival.craft_quantity = 3;
        assert_eq!(
            prepare_craft_request(
                &configs,
                &survival,
                &BTreeMap::from([(50008, 30), (50017, 15)])
            ),
            Ok((57021, 3, -1))
        );
        survival.craft_selected_drawing = Some(7);
        assert!(prepare_craft_request(&configs, &survival, &stock).is_err());
        survival.craft_selected_drawing = Some(57100);
        for quantity in [-1, 0, 1000] {
            survival.craft_quantity = quantity;
            assert!(prepare_craft_request(&configs, &survival, &stock).is_err());
        }
    }

    #[test]
    fn quantities_use_native_material_ids_and_combined_ingredient_stock() {
        let configs = configs();
        let mut drawing = configs
            .drawing_cfgs
            .iter()
            .find(|row| row.id == 57100)
            .unwrap()
            .clone();
        assert_eq!(
            maximum_craft_quantity(&drawing, &BTreeMap::from([(50003, 10)])),
            2
        );
        assert_eq!(
            maximum_craft_quantity(&drawing, &BTreeMap::from([(50001, 100)])),
            0
        );
        drawing.material.push(crate::config::DrawingMaterialEntry {
            item_id: 50003,
            num: 2,
        });
        assert_eq!(
            maximum_craft_quantity(&drawing, &BTreeMap::from([(50003, 10)])),
            1
        );
        let survival = SurvivalSessionState {
            craft_quantity: 3,
            ..default()
        };
        assert!(
            prepare_craft_request(&configs, &survival, &BTreeMap::from([(50003, 10)])).is_err()
        );
    }

    #[test]
    fn recipe_selection_and_quantity_controls_apply_before_submission() {
        let configs = configs();
        let mut app = App::new();
        app.insert_resource(CraftUiCatalog {
            catalog: CraftCatalog::from_configs(&configs),
            icons: BTreeMap::new(),
        })
        .insert_resource(configs)
        .init_resource::<LocalizationDb>()
        .init_resource::<NetClientState>()
        .init_resource::<SurvivalSessionState>()
        .add_message::<OpenPortedAbout>()
        .add_message::<DemolishAsked>()
        .init_resource::<NextState<AppState>>();
        app.world_mut()
            .resource_mut::<NetClientState>()
            .inventory
            .insert(50003, 10);
        let select = app
            .world_mut()
            .spawn((
                InGameHudAction::SelectCraftRecipe(57100),
                observe(on_ingame_hud_action),
            ))
            .id();
        let plus = app
            .world_mut()
            .spawn((
                InGameHudAction::AdjustCraftQuantity(1),
                observe(on_ingame_hud_action),
            ))
            .id();
        let minus = app
            .world_mut()
            .spawn((
                InGameHudAction::AdjustCraftQuantity(-1),
                observe(on_ingame_hud_action),
            ))
            .id();
        let max = app
            .world_mut()
            .spawn((
                InGameHudAction::MaxCraftQuantity,
                observe(on_ingame_hud_action),
            ))
            .id();
        app.world_mut().trigger(Activate { entity: select });
        app.world_mut().trigger(Activate { entity: plus });
        app.world_mut().trigger(Activate { entity: plus });
        assert_eq!(
            app.world()
                .resource::<SurvivalSessionState>()
                .craft_quantity,
            2
        );
        app.world_mut().trigger(Activate { entity: minus });
        assert_eq!(
            app.world()
                .resource::<SurvivalSessionState>()
                .craft_quantity,
            1
        );
        app.world_mut().trigger(Activate { entity: max });
        assert_eq!(
            app.world()
                .resource::<SurvivalSessionState>()
                .craft_quantity,
            2
        );
        let survival = app.world().resource::<SurvivalSessionState>();
        let configs = app.world().resource::<GameConfigs>();
        let client = app.world().resource::<NetClientState>();
        assert_eq!(
            prepare_craft_request(configs, survival, &client.inventory),
            Ok((57100, 2, -1))
        );
    }

    #[test]
    fn crafting_open_hides_live_battle_hud_and_restores_on_close() {
        let mut app = App::new();
        app.init_resource::<SurvivalSessionState>()
            .add_systems(Update, sync_battle_live_hud_visibility);
        let hud = app
            .world_mut()
            .spawn((BattleLiveHudLayer, Visibility::Inherited, Node::default()))
            .id();
        let hint = app
            .world_mut()
            .spawn((CrosshairHintPill, Visibility::Inherited, Node::default()))
            .id();
        let craft = app
            .world_mut()
            .spawn((CraftOverlayRoot, Node::default()))
            .id();

        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .craft_menu_open = true;
        app.update();
        assert_eq!(app.world().get::<Node>(hud).unwrap().display, Display::None);
        assert_eq!(
            app.world().get::<Visibility>(hud).unwrap(),
            &Visibility::Hidden
        );
        assert_eq!(
            app.world().get::<Node>(hint).unwrap().display,
            Display::None
        );
        assert_eq!(
            app.world().get::<Node>(craft).unwrap().display,
            Display::Flex
        );

        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .craft_menu_open = false;
        app.update();
        assert_eq!(app.world().get::<Node>(hud).unwrap().display, Display::Flex);
        assert_eq!(
            app.world().get::<Visibility>(hud).unwrap(),
            &Visibility::Inherited
        );
        assert_eq!(
            app.world().get::<Visibility>(hint).unwrap(),
            &Visibility::Inherited
        );
    }

    #[test]
    fn battle_panel_prep_hides_black_base_and_mobile_touch_and_binds_hotbar_icons() {
        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        for hidden in ["BlackBase", "m_TouchPad", "yaogan", "btn_fire", "m_swimPanel"] {
            assert!(
                !find_panel_node_dto(&doc.root, hidden).unwrap().active_self,
                "{hidden} must be hidden for desktop HUD"
            );
        }
        let item1 = find_panel_node_dto(&doc.root, "m_Item1").unwrap();
        let icon1 = find_panel_node_dto(item1, "m_icon").unwrap();
        assert!(icon1.active_self);
        assert!(matches!(&icon1.graphic, Some(UiPanelGraphicDto::Image { texture_key: None, color, .. }) if color[3] == 0.0));
        let assets = resolve_assets_root();
        for tex in &doc.textures {
            if let Some(p) = tex.asset_path.as_deref() {
                assert!(assets.join(p).exists(), "missing BattlePanel texture {p}");
            }
        }
    }

    #[test]
    fn a_one_item_price_shows_only_its_number() {
        let price = |need, name: &str| PlacementStock { item_name: name.to_owned(), need, have: 0, short: String::new() };
        assert_eq!(build_tile_label("Refiner", &price(1, "Deep Refining Device")), "Refiner x1");
        assert_eq!(build_tile_label("Wall", &price(50, "Wood")), "Wall (50 Wood)");
    }

    #[test]
    fn operate_panel_offers_upgrade_only_while_the_aimed_part_has_a_next_level() {
        let mut app = App::new();
        app.init_resource::<SurvivalSessionState>()
            .init_resource::<NetClientState>()
            .add_systems(Update, update_operates_panel);
        let root = app.world_mut().spawn((Visibility::Inherited, Node::default())).id();
        let button = app.world_mut().spawn((Visibility::Inherited, Node::default())).id();
        app.world_mut().spawn(OperatesPanel {
            root: Some(root),
            part_rows: [Some(button), None, None, None, None],
            ..default()
        });
        let parts = [
            (BuildPieceKind::Wall, 1, true),
            (BuildPieceKind::Wall, 4, true),
            (BuildPieceKind::Wall, 5, false),
            (BuildPieceKind::Workbench, 2, true),
            (BuildPieceKind::Workbench, 3, false),
            (BuildPieceKind::Turret, 1, false),
            (BuildPieceKind::Generator, 1, false),
            (BuildPieceKind::Battery, 1, false),
            (BuildPieceKind::ElectricTurret, 1, false),
            (BuildPieceKind::Furnace, 1, false),
            (BuildPieceKind::TerritoryCabinet, 1, false),
            (BuildPieceKind::Foundation, 1, true),
        ];
        let shown = |app: &App, e: Entity| {
            let display = app.world().get::<Node>(e).unwrap().display;
            let visibility = *app.world().get::<Visibility>(e).unwrap();
            assert_eq!(display == Display::None, visibility == Visibility::Hidden);
            display != Display::None
        };
        for (id, (kind, tier, upgrade)) in (1u32..).zip(parts) {
            app.world_mut().resource_mut::<NetClientState>().structures.insert(
                id,
                ReplicatedStructure {
                    id,
                    owner_id: 1,
                    kind,
                    tier,
                    is_open: false,
                    pos: Vec3::ZERO,
                    rot_steps: 0,
                    hp: 1,
                    max_hp: 1,
                },
            );
            app.world_mut()
                .resource_mut::<SurvivalSessionState>()
                .aimed_structure_id = Some(id);
            app.update();
            assert!(shown(&app, root), "{kind:?} lv{tier}: panel");
            assert_eq!(shown(&app, button), upgrade, "{kind:?} lv{tier}: upgrade");
        }
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .aimed_structure_id = None;
        app.update();
        assert!(!shown(&app, root) && !shown(&app, button));
    }

    /// Every button of the hammer's column has its face on it, the Skin one too.
    #[test]
    fn every_operate_button_has_its_face_on_it() {
        use crate::ui::panel_loader::find_panel_node_dto;

        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        for name in ["btn_opUp", "btn_opMove", "btn_opRotate", "btn_opDestory", "btn_opRepair", "btn_opChangeSkin"] {
            let button = find_panel_node_dto(&doc.root, name).unwrap();
            let [_, top, _, height] = button.canvas_rect;
            let [_, y, _, h] = button.children[0].canvas_rect;
            assert!(y >= top && y + h <= top + height + 0.5, "{name}: face at {y}, button at {top}");
            assert!(button.is_interactive, "{name} takes no click");
        }
    }

    #[test]
    fn the_operate_buttons_close_up_over_a_hidden_one() {
        let mut app = App::new();
        app.init_resource::<SurvivalSessionState>()
            .init_resource::<NetClientState>()
            .add_systems(Update, update_operates_panel);
        // As the panel spawns them: each in its authored slot of the column.
        let buttons: Vec<Entity> = [0.0, 25.0, 75.0]
            .into_iter()
            .map(|top| {
                let node = Node { top: Val::Percent(top), height: Val::Percent(10.0), ..default() };
                app.world_mut().spawn((Visibility::Inherited, node)).id()
            })
            .collect();
        app.world_mut().spawn(OperatesPanel {
            part_rows: [Some(buttons[0]), None, None, None, None],
            hammer_buttons: buttons.clone(),
            ..default()
        });
        app.update();
        // Nothing is aimed at, so there is no upgrade.
        let top = |app: &App, e| app.world().get::<Node>(e).unwrap().top;
        assert_eq!(
            (top(&app, buttons[1]), top(&app, buttons[2])),
            (Val::Percent(0.0), Val::Percent(10.0))
        );
    }

    #[test]
    fn battle_panel_seven_quick_slots_and_build_mode_toggle_are_exclusive() {
        let mut s = SurvivalSessionState::default();
        assert!(!s.build_mode);
        assert_eq!(s.active_item(), HotbarItem::Empty);
        s.quick_slot_items[0] = Some(52001);
        assert_eq!(s.active_item(), HotbarItem::Firearm(52001));
        // Slots 4..=7 default to empty player quick-slots, never build pieces.
        s.active_slot = 3;
        assert_eq!(s.active_item(), HotbarItem::Empty);
        s.quick_slot_items[4] = Some(55101);
        s.active_slot = 4;
        assert_eq!(s.active_item(), HotbarItem::QuickItem(55101));

        // Toggling dedicated Build Mode switches exclusively to build piece and back.
        s.toggle_build_mode();
        assert!(s.build_mode);
        assert_eq!(s.active_item(), HotbarItem::Build(BuildPieceKind::Foundation));
        s.toggle_build_mode();
        assert!(!s.build_mode);
        assert_eq!(s.active_item(), HotbarItem::QuickItem(55101));
    }

    /// The light tile and the word of the category whose row is open, on the panel as shipped.
    #[test]
    fn only_the_open_category_has_its_light_tile_and_word() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_resource::<SurvivalSessionState>()
            .add_systems(Startup, |mut commands: Commands, assets: Res<AssetServer>| {
                let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
                prepare_battle_panel_doc(&mut doc);
                let options = battle_panel_options(Vec2::new(1920.0, 1080.0), 1.0);
                commands.spawn(Node::default()).with_children(|frame| {
                    let bound = spawn_retained_panel_into(frame, &doc, &assets, None, &FontSource::sans_serif(), &options);
                    frame.commands().spawn(BuildCategoryMarks::bind(&bound));
                });
            })
            .add_systems(Update, mark_build_category);
        app.update();
        // The buttons with a light tile and a word shown, by their category.
        let lit = |app: &mut App| {
            app.update();
            let world = app.world_mut();
            let marks = world.query::<&BuildCategoryMarks>().single(world).unwrap().0.clone();
            assert_eq!(marks.len(), 16, "a tile and a word on each of the eight buttons");
            marks
                .into_iter()
                .filter(|&(_, mark)| world.get::<Visibility>(mark) != Some(&Visibility::Hidden))
                .map(|(category, _)| category)
                .collect::<Vec<_>>()
        };
        let press = |app: &mut App, category| {
            app.world_mut().resource_mut::<SurvivalSessionState>().press_category(category)
        };
        assert_eq!(lit(&mut app), [0_usize; 0], "nothing out of build mode");
        press(&mut app, 1);
        assert_eq!(lit(&mut app), [1, 1]);
        press(&mut app, 4);
        assert_eq!(lit(&mut app), [4, 4]);
        // The lit button again closes its row and takes the preview away.
        press(&mut app, 4);
        assert_eq!(lit(&mut app), [0_usize; 0]);
        let survival = app.world().resource::<SurvivalSessionState>();
        assert!(survival.build_mode && survival.nothing_in_hand());
        press(&mut app, 0);
        assert_eq!(lit(&mut app), [0, 0]);
        assert!(!app.world().resource::<SurvivalSessionState>().nothing_in_hand());
        // The Device button is a category like the others.
        press(&mut app, HotbarItem::DEVICE_CATEGORY);
        assert_eq!(lit(&mut app), [6, 6]);
        press(&mut app, HotbarItem::DEVICE_CATEGORY);
        assert_eq!(lit(&mut app), [0_usize; 0]);
    }

    /// The steps stand in the foundation row, so it is that button they light.
    #[test]
    fn the_steps_belong_to_the_foundation_row() {
        let mut survival = SurvivalSessionState::default();
        survival.enter_build_mode(BuildPieceKind::Ramp);
        assert_eq!(survival.active_build_cat, 0);
        survival.press_category(3);
        assert_eq!((survival.active_build_piece, survival.active_build_cat), (BuildPieceKind::LStairs, 3));
    }

    #[test]
    fn water_holsters_tools_keeps_slot_and_clears_build_ghost() {
        let mut session = SurvivalSessionState::default();
        session.quick_slot_items[..3].copy_from_slice(&[Some(52221), Some(crate::weapons::HARPOON_ID), Some(51015)]);
        session.enter_build_mode(BuildPieceKind::Wall);
        session.ghost_valid = true;
        session.ghost_pos = Vec3::ONE;
        session.in_water = true;
        session.exit_build_mode();
        session.enter_build_mode(BuildPieceKind::Generator);
        assert!(!session.build_mode && !session.ghost_valid && session.ghost_pos == Vec3::ZERO);
        assert_eq!(session.active_item(), HotbarItem::Empty);
        session.active_slot = 1;
        assert_eq!(session.active_item().held_id(), crate::weapons::HARPOON_ID as u16);
        session.active_slot = 2;
        assert_eq!(session.active_item(), HotbarItem::Empty);
        session.in_water = false;
        assert_eq!(session.active_item(), HotbarItem::Knife);
        assert_eq!(session.quick_slot_items[0], Some(52221));
        session.map_open = true;
        session.toggle_build_mode();
        assert!(!session.build_mode);
        session.map_open = false;
        session.driving_vehicle_id = 7;
        session.toggle_build_mode();
        assert!(!session.build_mode && session.active_item() == HotbarItem::Empty);
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use crate::world_physics::{LootDropKind, ReplicatedLootDrop};

    /// The prompt pill over the real action system, the player high above the
    /// ground so the camera ray meets nothing.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        crate::ingame::add_prompt_system(&mut app, Vec3::new(0.0, 200.0, 0.0));
        app.init_resource::<BagMgr>()
            .init_resource::<CraftUiCatalog>()
            .init_resource::<LocalizationDb>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<crate::game_shaders::ScopeLensUiMaterial>>()
            .add_systems(PostUpdate, update_ingame_survival_widgets);
        app.world_mut()
            .spawn((CrosshairHintPill, Node { display: Display::None, ..default() }));
        app.world_mut().spawn((CrosshairPromptText, Text::default()));
        app
    }

    fn drop_a_sack(app: &mut App) {
        app.world_mut().resource_mut::<NetClientState>().loot_drops.insert(1, ReplicatedLootDrop {
            id: 1,
            kind: LootDropKind::DropSack,
            pos: Vec3::new(1.0, 200.0, 0.0),
            stacks: Vec::new(),
            table_id: 0,
            unlock_secs: 0.0,
            discarded: false,
            box_pile: false,
            ttl_secs: 60.0,
            owner: None,
        });
    }

    /// The line the player reads, or `None` while the pill is hidden.
    fn pill(app: &mut App) -> Option<String> {
        app.update();
        let world = app.world_mut();
        let shown = world
            .query_filtered::<&Node, With<CrosshairHintPill>>()
            .single(world)
            .unwrap()
            .display
            != Display::None;
        let mut text = world.query_filtered::<&Text, With<CrosshairPromptText>>();
        shown.then(|| text.single(world).unwrap().0.clone())
    }

    #[test]
    fn a_loot_sack_shows_the_prompt_with_nothing_aimed() {
        let mut app = app();
        assert_eq!(pill(&mut app), None, "the default key hint stays hidden");
        drop_a_sack(&mut app);
        let line = pill(&mut app).expect("no prompt by a sack");
        assert!(app.world().resource::<SurvivalSessionState>().aim_info.is_none());
        assert_eq!(line, format!("[F] Loot {}", LootDropKind::DropSack.label()));
    }

    #[test]
    fn rebinding_action_11_changes_the_prompt() {
        let mut app = app();
        drop_a_sack(&mut app);
        let configs = app.world().resource::<GameConfigs>().clone();
        let key = crate::settings::unity_key(KeyCode::KeyG).unwrap();
        crate::settings::bind_chord(&mut app.world_mut().resource_mut::<PlayerProfileSave>(), &configs, 11, 0, vec![key])
            .unwrap();
        assert_eq!(pill(&mut app), Some(format!("[G] Loot {}", LootDropKind::DropSack.label())));
    }

    #[test]
    fn a_driven_vehicle_names_the_bound_keys() {
        let configs = crate::config::load_small_configs_for_tests();
        let profile = PlayerProfileSave::default();
        let line = |kind, skinned| crate::ingame::driving_prompt(kind, skinned, "X", &configs, &profile);
        assert_eq!(line(VehicleKind::GunshipHeli, false),
            "Flying X | [W/S] Thrust [A/D] Yaw [Up/Down] Alt [Mouse 1] Cannon [F] Exit");
        assert_eq!(line(VehicleKind::ArmoredTank, false),
            "Driving X | [W/S] Drive [A/D] Steer [Mouse 1] Cannon [Space] MG [F] Exit");
        assert_eq!(line(VehicleKind::HuracanSportsCar, true),
            "Driving X | [W/S] Drive [A/D] Steer [Shift] Nitro [Mouse 1] Horn [K] Skin [F] Exit");
    }

    /// On the panel as shipped, and reflowed to other window shapes.
    #[test]
    fn the_build_counts_do_not_cross_the_chat_line() {
        use crate::ui::panel_loader::{find_panel_node_dto, reflow_panel_doc};

        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        for window in [Vec2::new(1920.0, 1080.0), Vec2::new(1920.0, 1005.0), Vec2::new(1280.0, 1024.0), Vec2::new(2560.0, 1080.0)] {
            let canvas = compute_panel_canvas_metrics(&doc, window, true).canvas_size;
            let shown = reflow_panel_doc(&doc, canvas);
            let rect = |name| find_panel_node_dto(&shown.root, name).unwrap().canvas_rect;
            let [chat, icon] = [rect("btn_chat"), rect("txt_chat")];
            let chat_top = chat[1].min(icon[1]);
            for count in ["txt_root_num", "txt_part_num"] {
                let [_, y, _, height] = rect(count);
                assert!(y + height <= chat_top + 0.5, "{window}: {count} ends at {} below {chat_top}", y + height);
                assert!(y >= 0.0);
            }
        }
    }

    /// The bar is ours: it must leave the panel's own nodes readable and clickable.
    #[test]
    fn the_build_bar_covers_no_button_count_or_chat_line() {
        use crate::ui::panel_loader::{find_panel_node_dto, reflow_panel_doc};

        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        for window in [
            Vec2::new(1920.0, 1080.0), Vec2::new(1920.0, 1005.0), Vec2::new(1280.0, 720.0), Vec2::new(1280.0, 1024.0),
            Vec2::new(2560.0, 1080.0), Vec2::new(3840.0, 2160.0),
        ] {
            let metrics = compute_panel_canvas_metrics(&doc, window, true);
            let shown = reflow_panel_doc(&doc, metrics.canvas_size);
            let rect = |name| find_panel_node_dto(&shown.root, name).unwrap().canvas_rect.map(|v| v * metrics.scale);
            let (left, max_width) = build_sub_bar_span(metrics);
            let right = left + max_width;
            let [snap, column] = [rect("btn_freeBuildModel")[0], rect("btn_opUp")[0]];
            let limit = snap.min(column);
            assert!(left >= 0.0 && right <= limit, "{window}: the bar spans {left}..{right}, {limit} is taken");
            assert!(right >= limit - 12.0 * metrics.scale, "{window}: the bar stops short of its room");
            let end = window.y - build_sub_bar_bottom(metrics);
            let top = end - (BUILD_TILE_HEIGHT + 2.0 * BUILD_BAR_PADDING) * metrics.scale.clamp(0.7, 1.3);
            assert!(end <= rect("txt_chat")[1], "{window}: the bar ends at {end}, over the chat line");
            for count in ["txt_root_num", "txt_part_num"] {
                let [_, y, _, height] = rect(count);
                assert!(y + height <= top, "{window}: {count} ends at {}, the bar starts at {top}", y + height);
            }
        }
    }

    #[test]
    fn operate_buttons_name_their_key_only_in_build_mode() {
        let mut app = App::new();
        app.insert_resource(crate::config::load_small_configs_for_tests())
            .init_resource::<PlayerProfileSave>()
            .init_resource::<SurvivalSessionState>()
            .add_systems(Update, update_operate_key_labels);
        let text = app.world_mut().spawn(Text::default()).id();
        app.world_mut().spawn(OperateKeyLabels(vec![(text, Some("Demolish"), 720)]));
        app.update();
        assert_eq!(app.world().get::<Text>(text).unwrap().0, "Demolish");
        app.world_mut().resource_mut::<SurvivalSessionState>().build_mode = true;
        app.update();
        assert_eq!(app.world().get::<Text>(text).unwrap().0, "Demolish [J]");
    }
}
