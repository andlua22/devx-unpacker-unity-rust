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
use crate::bag_mgr::{BagMgr, BagSelection, BagUseOutcome};
use crate::battle_sc_mgr::BattleScMgr;
use crate::builder_manager::{
    BuildManager, BuilderManagerState, BuilderOpKind, perform_builder_operation,
};
use crate::config::{
    DrawingCfgEntry, GameConfigs, LocalizationDb, resolve_assets_root, resolve_ui_icon_path,
};
use crate::crafting::{CraftCatalog, CraftContext};
use crate::effect_mgr::EffectMgr;
use crate::net::protocol::{
    OP_DEMOLISH_BUILD, OP_REPAIR_BUILD, OP_ROTATE_BUILD, OP_UPGRADE_BUILD,
};
use crate::net::transport::{NetClientState, NetServerHandle};
use crate::states::{AppState, InGameRoot, LoadingSceneUiRoot};
use crate::survival::{BagBuildTab, HotbarItem, SurvivalSessionState};
use crate::ui::battle_map::{BattleMapState, active_compass_marker_bearing, world_to_map_uv};
use crate::ui::panel_loader::{
    AspectFitIcon, BoundUiClick, BoundUiPanel, UiPaletteButton, UiPanelDoc, UiPanelGraphicDto,
    UiPanelNodeDto, UiRetainedOptions, apply_panel_default_view_rules, compute_panel_canvas_metrics,
    compute_panel_fit_scale, find_panel_node_mut, load_ui_panel_doc,
    spawn_fullscreen_backdrop, spawn_retained_panel_into, spawn_retained_panel_stage,
    strip_rich_text_tags,
};
use crate::ui::widgets::UiFilledBar;
use crate::world_physics::{BuildPieceKind, EnemyKind, VehicleKind};

#[path = "native_bag.rs"]
mod native_bag;
#[path = "native_crafting.rs"]
mod native_crafting;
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
struct MinimapMapImage;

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
    water_depth_text: Option<Entity>,
    boss_root: Option<Entity>,
    boss_name_text: Option<Entity>,
    boss_hp_fill: Option<Entity>,
    operates_root: Option<Entity>,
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
    hit_marker: Option<Entity>,
    pack_rate_text: Option<Entity>,
    item_icons: [Option<Entity>; 7],
    item1_gun_info: Option<Entity>,
    item1_blue_pips: [Option<Entity>; 5],
    item_highlights: [Option<Entity>; 7],
    item_nums: [Option<Entity>; 7],
}

#[allow(dead_code)]
#[derive(Component, Clone, Copy)]
enum InGameHudAction {
    ToggleCraftMenu,
    SelectBagBuildTab(BagBuildTab),
    ToggleMapOverlay,
    DisconnectToLobby,
    SelectTurretBuild,
    SelectGeneratorBuild,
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
    SelectBuildPiece(BuildPieceKind),
}

/// Registers UI systems for `LoadingScene` and 1:1 native `BattlePanel` HUD overlays.
pub struct InGameHudPlugin;

impl Plugin for InGameHudPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LoadingSceneTimer>()
            .init_resource::<CraftUiCatalog>()
            .add_systems(OnEnter(AppState::LoadingScene), spawn_loading_scene_ui)
            .add_systems(
                Update,
                update_loading_scene_ui
                    .after(crate::battle::BattleLoadingSet::Readiness)
                    .run_if(in_state(AppState::LoadingScene)),
            )
            .add_systems(OnEnter(AppState::InGame), spawn_ingame_hud)
            .add_systems(
                Update,
                (
                    handle_native_battle_panel_clicks,
                    handle_ingame_message_box_results,
                    bridge_survival_banner_to_alert_box,
                    update_ingame_survival_widgets,
                    sync_battle_live_hud_visibility,
                    update_battle_minimap_blips,
                    update_crafting_quantity_input,
                    update_crafting_panel,
                    native_bag::update_bag_panel,
                )
                    .chain()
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

/// Prepares `BattlePanel.json` for clean PC desktop gameplay: hides `BlackBase`, mobile touch
/// virtual joysticks/buttons (`m_TouchPad`, `yaogan`, `Shoot`, `m_swimPanel`, etc.), damage flashes,
/// inactive status banners, and initializes hotbar slots `m_Item1..m_Item7` + vitals sliders.
pub fn prepare_battle_panel_doc(doc: &mut UiPanelDoc) {
    for hide_name in [
        "BlackBase",
        "m_TouchPad",
        "yaogan",
        "jing",
        "Shoot",
        "btn_HelpOther",
        "m_swimPanel",
        "m_dolphinBtns",
        "m_qiuqian",
        "m_reduceHpFull",
        "m_reduceHpFullWhite",
        "m_xueDir",
        "m_ReduceHpImage",
        "m_PulmonaryPanel",
        "m_headInfo",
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
        "btn_quckChat",
        "chat",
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
        "m_reneng",
        "fs",
        "m_plantFinishTimeSlider",
        "m_buildoperatesbtns",
        "btn_operate",
        "m_buildChilds",
        "scp_bagBuilds",
        "btn_lantu",
        "btn_obstacle",
        "btn_getWater",
        "btn_drinkWater",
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

    // Remove duplicate shortcut badge node inside `m_buildBaseBtns` (`pc`) and keep crisp text labels.
    if let Some(btns) = find_panel_node_mut(&mut doc.root, "m_buildBaseBtns") {
        hide_all_named(btns, "pc");
        for (btn_name, label, show) in [
            ("btn_opUp", "Upgrade [U]", true),
            ("btn_opMove", "Move", false),
            ("btn_opRotate", "Rotate [R]", true),
            ("btn_opDestory", "Demolish", true),
            ("btn_opRepair", "Repair", true),
            ("btn_opChangeSkin", "Skin", true),
            ("btn_installEwall", "", false),
            ("btn_desotryEwall", "", false),
            ("btn_removeEwall", "", false),
            ("btn_opRecycle", "PickUp", true),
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
    set_node_text(&mut doc.root, "txt_hunger", "94");
    set_node_text(&mut doc.root, "txt_bodyWater", "92");
    set_node_text(&mut doc.root, "txt_gameTime", "12:30");

    if let Some(boss) = find_panel_node_mut(&mut doc.root, "m_boss_headInfo")
        && let Some(bg) = find_panel_node_mut(boss, "m_boss_BloodFill2")
        && let Some(UiPanelGraphicDto::Image { ref mut color, .. }) = bg.graphic
    {
        *color = [0.92, 0.24, 0.22, 0.95];
    }

    // Bind authentic starter tool icons into slots 1-3 (`m_Item1..m_Item3`) and keep slots 4-7
    // clean empty player quick-slots populated dynamically from `BagMgr::quick_use_slots`.
    let hotbar_specs = [
        ("m_Item1", Some("ui/qbz97.png"), "1", true),
        ("m_Item2", Some("ui/tiechui.png"), "2", true),
        ("m_Item3", Some("ui/tb_junyongbishou_da_1.png"), "3", true),
        ("m_Item4", None, "", false),
        ("m_Item5", None, "", false),
        ("m_Item6", None, "", false),
        ("m_Item7", None, "", false),
    ];
    for (slot_name, tex_path_opt, label, show_icon) in hotbar_specs {
        let key = format!("hotbar_{slot_name}");
        if let Some(tex_path) = tex_path_opt {
            doc.textures.push(crate::ui::panel_loader::UiTextureDto {
                key: key.clone(),
                asset_path: Some(tex_path.to_owned()),
                ..default()
            });
        }
        if let Some(item_node) = find_panel_node_mut(&mut doc.root, slot_name) {
            if let Some(icon) = find_panel_node_mut(item_node, "m_icon") {
                icon.active_self = show_icon;
                if let Some(UiPanelGraphicDto::Image {
                    ref mut texture_key,
                    ref mut color,
                    ..
                }) = icon.graphic
                {
                    *texture_key = tex_path_opt.map(|_| key);
                    *color = if show_icon {
                        [1.0, 1.0, 1.0, 1.0]
                    } else {
                        [1.0, 1.0, 1.0, 0.0]
                    };
                }
            }
            if let Some(txt) = find_panel_node_mut(item_node, "txt_num") {
                txt.active_self = true;
                if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = txt.graphic {
                    *text = label.to_owned();
                }
            }
        }
    }

    // Localize build bar button text and free-build toggle cleanly.
    for (btn_name, label) in [
        ("btn_fundation", "Found [1]"),
        ("btn_wall", "Wall [2]"),
        ("btn_floor", "Roof [3]"),
        ("btn_window", "Door [4]"),
        ("btn_stair", "Ramp"),
        ("btn_null", "Tech [T/G]"),
    ] {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, btn_name) {
            set_node_text(btn, "Text", label);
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
    set_node_text(&mut doc.root, "txt_pack_rate", "Bag");
}

#[allow(clippy::too_many_arguments)]
fn spawn_ingame_hud(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    client: Res<NetClientState>,
    windows: Query<&Window>,
    mut survival: ResMut<SurvivalSessionState>,
    mut scope_lens_mats: ResMut<Assets<crate::game_shaders::ScopeLensUiMaterial>>,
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
                .resolve_item_icon_asset_path(&item.icon, &assets_root, Some(&stem_index))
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
                let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
                let whitelist = HashSet::from([
                    "btn_zhizao".to_owned(),
                    "btn_pack".to_owned(),
                    "btn_changeButton".to_owned(),
                    "btn_freeBuildModel".to_owned(),
                    "btn_kaijing".to_owned(),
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
                    "btn_opUp".to_owned(),
                    "btn_opRotate".to_owned(),
                    "btn_opDestory".to_owned(),
                    "btn_opRepair".to_owned(),
                    "btn_opChangeSkin".to_owned(),
                    "btn_opRecycle".to_owned(),
                ]);
                let opts = UiRetainedOptions {
                    fullscreen: true,
                    viewport_size: Some(win_size),
                    fit_scale: metrics.scale,
                    localize_text: false,
                    preview_mode: false,
                    hide_offscreen_nodes: true,
                    interactive_whitelist: Some(whitelist),
                    ..default()
                };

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

                        // Clip compass (`m_kedu/Image`) and attach `Map_map.png` + blips + click button
                        // inside the native `m_map/GameObject/ditu` radar viewport!
                        if let Some(kedu) = bound.first("m_kedu")
                            && let Some(k_img) = bound.by_canvas_path("m_root/m_kedu/Image")
                        {
                            let _ = kedu;
                            frame.commands().entity(k_img).entry::<Node>().and_modify(|mut n| {
                                n.overflow = Overflow::clip();
                            });
                        }

                        if let Some(ditu_e) = bound.first("ditu") {
                            let radar_sz = 260.0 * metrics.scale;
                            let map_tex = asset_server.load("ui/affine_2026_11_17/Map_map.png");
                            frame.commands().entity(ditu_e).entry::<Node>().and_modify(|mut n| {
                                n.overflow = Overflow::clip();
                            });
                            // Scrollable Map_map.png inside `ditu`
                            frame.commands().spawn((
                                ChildOf(ditu_e),
                                MinimapMapImage,
                                Pickable::IGNORE,
                                ImageNode::new(map_tex),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(0.0),
                                    top: Val::Px(0.0),
                                    width: Val::Px(radar_sz * 2.4),
                                    height: Val::Px(radar_sz * 2.4),
                                    ..default()
                                },
                            ));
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
                                    left: Val::Px(radar_sz * 0.5 - 8.0),
                                    top: Val::Px(radar_sz * 0.5 - 8.0),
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

                        spawn_build_sub_bar(
                            frame,
                            &asset_server,
                            &font_source,
                            metrics.scale,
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
                        let ret_h = metrics.frame_size.y * 0.72;
                        let ret_w = ret_h * (54.0 / 172.0);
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
                                    ImageNode::new(asset_server.load("ui/scopes/sibei_720.png")),
                                    Node {
                                        width: Val::Px(ret_w),
                                        height: Val::Px(ret_h),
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
                                        Text::new("4x OPTIC | ---m | [V] Exit Scope"),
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
                        let water_depth_text = bound
                            .first("txt_waterDepth")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let boss_root = bound.first("m_boss_headInfo");
                        let boss_name_text = bound
                            .first("txt_boss_player_name")
                            .and_then(|e| bound.node_text_child.get(&e).copied());
                        let boss_hp_fill = bound.first("m_boss_BloodFill2");
                        let operates_root = bound.first("m_operatesPanel");
                        let build_types_root = bound.first("m_buildPartTypes");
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
                                frame.commands().entity(ic_e).insert(AspectFitIcon::default());
                            }
                        }
                        let crosshair_root = bound.by_canvas_path("m_root/m_mobileWatch/m_zhunxing");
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
                            water_depth_text,
                            boss_root,
                            boss_name_text,
                            boss_hp_fill,
                            operates_root,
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
                            hit_marker,
                            pack_rate_text,
                            item_icons,
                            item1_gun_info,
                            item1_blue_pips,
                            item_highlights,
                            item_nums,
                        });
                    });
            }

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
                        Text::new("LMB: Fire/Gather | [4-0/T/G] Build | [M] Map | [Tab] Craft"),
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
        commands.spawn((InGameRoot, DespawnOnExit(AppState::InGame), holder));
    }
    commands.insert_resource(CraftUiCatalog { catalog, icons });
}

fn build_category_of(kind: BuildPieceKind) -> u8 {
    match kind {
        BuildPieceKind::Foundation
        | BuildPieceKind::TriangleFoundation
        | BuildPieceKind::Ramp => 0,
        BuildPieceKind::Wall
        | BuildPieceKind::HalfWall
        | BuildPieceKind::WindowWall
        | BuildPieceKind::Fence => 1,
        BuildPieceKind::Roof
        | BuildPieceKind::TriangleRoof
        | BuildPieceKind::SlopedRoof
        | BuildPieceKind::LStairs => 2,
        BuildPieceKind::DoorFrame
        | BuildPieceKind::Door
        | BuildPieceKind::DoubleDoor => 3,
        BuildPieceKind::Workbench
        | BuildPieceKind::TerritoryCabinet
        | BuildPieceKind::Furnace
        | BuildPieceKind::Turret
        | BuildPieceKind::ElectricTurret
        | BuildPieceKind::Generator
        | BuildPieceKind::Battery => 4,
    }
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
        BuildPieceKind::Turret => ("ui/buildpart/zw_zd_1.png", "Turret"),
        BuildPieceKind::ElectricTurret => ("ui/buildpart/zw_dcp.png", "Tesla"),
        BuildPieceKind::Generator => ("ui/buildpart/dq_fdj.png", "Gen"),
        BuildPieceKind::Battery => ("ui/buildpart/tb_xdc.png", "Battery"),
    }
}

fn spawn_build_sub_bar(
    frame: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    font: &FontSource,
    scale: f32,
) {
    let s = scale.clamp(0.7, 1.3);
    frame
        .spawn((
            BuildSubBarRoot,
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(748.0 * s),
                bottom: Val::Px(218.0 * s),
                display: Display::None,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                column_gap: Val::Px(6.0 * s),
                row_gap: Val::Px(4.0 * s),
                padding: UiRect::axes(Val::Px(8.0 * s), Val::Px(6.0 * s)),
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
                BuildPieceKind::Turret,
                BuildPieceKind::ElectricTurret,
                BuildPieceKind::Generator,
                BuildPieceKind::Battery,
            ];
            for kind in ordered {
                let (icon_path, short_lbl) = build_piece_icon_and_short(kind);
                bar.spawn((
                    BuildSubTile { kind },
                    Button,
                    Hovered::default(),
                    InGameHudAction::SelectBuildPiece(kind),
                    Node {
                        width: Val::Px(74.0 * s),
                        height: Val::Px(78.0 * s),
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
                        Text::new(format!("{short_lbl} ({})", kind.wood_cost())),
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
    msg_box: Option<ResMut<'w, crate::ui::alert_box::MessageBoxState>>,
    configs: Res<'w, GameConfigs>,
    craft_catalog: Res<'w, CraftUiCatalog>,
    audio: Option<ResMut<'w, AudioManager>>,
    fx: Option<ResMut<'w, EffectMgr>>,
}

fn handle_native_battle_panel_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    holder_q: Query<&NativeBattlePanelHolder>,
    mut local_pc_q: Query<
        &mut crate::player_controller::PlayerController,
        With<crate::ingame::LocalArenaAvatar>,
    >,
    mut skin_cursor: Local<usize>,
    mut ctx: HudActionCtx,
) {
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
            "btn_setting" => {
                if let Some(ref mut mb) = ctx.msg_box {
                    mb.show_yes_no("Battle Menu", "Return to Main Lobby?", "leave_battle");
                } else {
                    ctx.next_state.set_if_different(AppState::MainLobby);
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
            "m_Item1" => select_slot(&mut ctx.survival, 0),
            "m_Item2" => select_slot(&mut ctx.survival, 1),
            "m_Item3" => select_slot(&mut ctx.survival, 2),
            "m_Item4" | "m_Item5" | "m_Item6" | "m_Item7" => {
                let idx = match click.node_name.as_str() {
                    "m_Item4" => 3,
                    "m_Item5" => 4,
                    "m_Item6" => 5,
                    _ => 6,
                };
                select_slot(&mut ctx.survival, idx);
                if let Some(ref mut bag) = ctx.bag
                    && let Some(outcome) = bag.use_quick_slot(idx, &ctx.configs, &ctx.craft_catalog.catalog)
                {
                    match outcome {
                        BagUseOutcome::Healed { item_id, amount } => {
                            ctx.client.send_bag_action(item_id, 2, 1);
                            ctx.survival.status_banner = format!("Used quick-slot supply (+{amount} HP)");
                            ctx.survival.status_banner_secs = 2.5;
                        }
                        BagUseOutcome::Consumed { item_id } => {
                            ctx.client.send_bag_action(item_id, 2, 1);
                            ctx.survival.status_banner = "Used quick-slot supply".to_owned();
                            ctx.survival.status_banner_secs = 2.5;
                        }
                        _ => {}
                    }
                }
            }
            "btn_fundation" => ctx.survival.enter_build_mode(BuildPieceKind::Foundation),
            "btn_wall" => ctx.survival.enter_build_mode(BuildPieceKind::Wall),
            "btn_floor" => ctx.survival.enter_build_mode(BuildPieceKind::Roof),
            "btn_window" => ctx.survival.enter_build_mode(BuildPieceKind::Door),
            "btn_stair" => ctx.survival.enter_build_mode(BuildPieceKind::Ramp),
            "btn_null" => {
                ctx.survival.custom_build_override = Some(BuildPieceKind::Turret);
                ctx.survival.build_mode = true;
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
                    dispatch_builder_op(BuilderOpKind::Demolish, sid, &mut ctx);
                }
            }
            "btn_opChangeSkin" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    *skin_cursor = skin_cursor.wrapping_add(1);
                    let skin_id = ctx
                        .client
                        .structures
                        .get(&sid)
                        .and_then(|st| {
                            let part_id = BuildManager::base_part_id(st.kind, 1);
                            let list: Vec<i32> = ctx
                                .configs
                                .build_skin_cfgs
                                .iter()
                                .filter(|s| s.build_id == part_id)
                                .map(|s| s.skin_id)
                                .collect();
                            (!list.is_empty()).then(|| list[*skin_cursor % list.len()])
                        })
                        .unwrap_or((*skin_cursor % 4) as i32 + 1);
                    dispatch_builder_op(BuilderOpKind::CycleSkin(skin_id), sid, &mut ctx);
                }
            }
            "btn_opRecycle" => {
                if let Some(sid) = ctx.survival.aimed_structure_id {
                    dispatch_builder_op(BuilderOpKind::PickUp, sid, &mut ctx);
                }
            }
            _ => {}
        }
    }
}

fn dispatch_builder_op(op_kind: BuilderOpKind, sid: u32, ctx: &mut HudActionCtx) {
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
        BuilderOpKind::CycleSkin(skin_id) => {
            let hi = ((skin_id >> 8) & 0xff) as u8;
            let lo = (skin_id & 0xff) as u8;
            ctx.client.send_change_building_skin(sid, hi, lo);
        }
        BuilderOpKind::PickUp => {
            ctx.client.send_pickup_building(sid, pos);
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

fn select_slot(survival: &mut SurvivalSessionState, slot: usize) {
    survival.exit_build_mode();
    survival.active_slot = slot % 7;
}

fn on_ingame_hud_action(
    activate: On<Activate>,
    actions: Query<&InGameHudAction>,
    mut ctx: HudActionCtx,
) {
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
        InGameHudAction::SelectTurretBuild => {
            ctx.survival.custom_build_override = match ctx.survival.custom_build_override {
                Some(BuildPieceKind::Turret) => Some(BuildPieceKind::ElectricTurret),
                Some(BuildPieceKind::ElectricTurret) => None,
                _ => Some(BuildPieceKind::Turret),
            };
        }
        InGameHudAction::SelectGeneratorBuild => {
            ctx.survival.custom_build_override = match ctx.survival.custom_build_override {
                Some(BuildPieceKind::Generator) => Some(BuildPieceKind::Battery),
                Some(BuildPieceKind::Battery) => None,
                _ => Some(BuildPieceKind::Generator),
            };
        }
        InGameHudAction::SaveBaseNow => {
            if let Some(ref srv) = ctx.server_opt {
                let owner = ctx.client.local_player_id.unwrap_or(1);
                let save = srv.world.export_saved_base(owner);
                ctx.survival.status_banner =
                    match save.save_atomic(&srv.world.saved_base_path(owner)) {
                        Ok(()) => format!("Saved base ({} structures)", save.structures.len()),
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
                if bp_owned > 0 {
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
        InGameHudAction::AcquireCraftDrawing => {
            ctx.survival.status_banner =
                "Find blueprints in military crates, bosses, or Research Bench".to_owned();
            ctx.survival.status_banner_secs = 4.0;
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
            if bag.selected == Some(sel) {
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
            match bag.use_selected(&ctx.configs, &ctx.craft_catalog.catalog) {
                Some(BagUseOutcome::Healed { item_id, amount }) => {
                    ctx.client
                        .send_bag_action(item_id, 1, amount.min(u16::from(u8::MAX)) as u8);
                    ctx.survival.status_banner = format!("Used medical item (+{amount} HP)");
                    ctx.survival.status_banner_secs = 3.0;
                }
                Some(BagUseOutcome::LearnedDrawing { drawing_id }) => {
                    ctx.client.send_learn_drawing(drawing_id);
                    ctx.survival.learned_drawings.insert(drawing_id);
                    ctx.survival.status_banner = format!("Learned blueprint #{drawing_id}");
                    ctx.survival.status_banner_secs = 3.5;
                }
                Some(BagUseOutcome::Consumed { item_id }) => {
                    ctx.client.send_bag_action(item_id, 2, 1);
                    ctx.survival.status_banner = "Consumed survival supply".to_owned();
                    ctx.survival.status_banner_secs = 3.0;
                }
                Some(BagUseOutcome::EquippedOptic { item_id }) => {
                    ctx.client.send_bag_action(item_id, 4, 8);
                    ctx.survival.status_banner =
                        format!("Equipped optic ({})", bag.active_scope_label());
                    ctx.survival.status_banner_secs = 3.0;
                }
                Some(BagUseOutcome::EquippedGun { .. }) => {
                    ctx.survival.custom_build_override = None;
                    ctx.survival.active_slot = 0;
                    ctx.survival.status_banner = "Weapon readied in slot [1]".to_owned();
                    ctx.survival.status_banner_secs = 3.0;
                }
                None => {
                    ctx.survival.status_banner = "This item cannot be used directly".to_owned();
                    ctx.survival.status_banner_secs = 2.5;
                }
            }
        }
        InGameHudAction::BagEquipSelected => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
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
            if bag.toggle_coffer_transfer(&ctx.configs) {
                ctx.survival.status_banner = "Transferred item between Backpack and Safe Box".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            } else {
                ctx.survival.status_banner = "Target container has no open slot".to_owned();
                ctx.survival.status_banner_secs = 2.5;
            }
        }
        InGameHudAction::BagToggleCofferExpand => {
            if let Some(ref mut bag) = ctx.bag {
                bag.coffer_expanded = !bag.coffer_expanded;
            }
        }
        InGameHudAction::BagSplitSelected => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            if bag.split_selected(&ctx.configs) {
                ctx.survival.status_banner = "Split stack cleanly".to_owned();
                ctx.survival.status_banner_secs = 2.0;
            } else {
                ctx.survival.status_banner = "No free slot available for split".to_owned();
                ctx.survival.status_banner_secs = 2.5;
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
            if let Some((item_id, qty)) = bag.discard_selected() {
                ctx.client
                    .send_bag_action(item_id, 3, qty.clamp(1, i32::from(u8::MAX)) as u8);
                ctx.survival.status_banner = format!("Dropped item #{item_id} x{qty}");
                ctx.survival.status_banner_secs = 2.5;
            }
        }
        InGameHudAction::BagOneKeyEquip => {
            let Some(ref mut bag) = ctx.bag else {
                return;
            };
            let equipped = bag.onekey_equip(&ctx.configs);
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
        InGameHudAction::SelectBuildPiece(kind) => {
            ctx.survival.custom_build_override = Some(kind);
            if let Some(ref mut b) = ctx.builder {
                b.build_bar_expanded = true;
            }
        }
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
    time: Res<'w, Time>,
    asset_server: Res<'w, AssetServer>,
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
    scope_overlay_q: Query<
        'w,
        's,
        (&'static mut Node, &'static mut Visibility),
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
        (&'static mut ImageNode, &'static mut Node),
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
        **text = hud.survival.hovered_prompt.clone();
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
        let show_build_ui = hud.survival.build_mode || hud.survival.custom_build_override.is_some();
        pill.bottom = if show_build_ui {
            Val::Px(312.0 * h_scale)
        } else {
            Val::Px(132.0)
        };
        let show = !show_scope_early
            && (hud.survival.driving_vehicle_id != 0 || show_build_ui);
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
    if let Some(e) = h.hunger_fill
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        n.width = Val::Px(161.1 * s * (hud.survival.hunger / 100.0).clamp(0.0, 1.0));
        n.height = Val::Px(30.3 * s);
    }
    if let Some(e) = h.hunger_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        t.0 = format!("{:.0}", hud.survival.hunger);
    }
    if let Some(e) = h.water_fill
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        n.width = Val::Px(161.3 * s * (hud.survival.thirst / 100.0).clamp(0.0, 1.0));
        n.height = Val::Px(30.8 * s);
    }
    if let Some(e) = h.water_text
        && let Ok(mut t) = all_texts.get_mut(e)
    {
        t.0 = format!("{:.0}", hud.survival.thirst);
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
    let is_day = (6..19).contains(&hh);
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
                let frac = (f32::from(boss.hp) / f32::from(boss.max_hp.max(1))).clamp(0.0, 1.0);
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
                    |cfgs| crate::monster_controller::MonsterSpec::head_icon_asset(boss.kind, cfgs),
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

    // 6. Contextual `m_operatesPanel` when aiming at placed building structure
    if let Some(op_e) = h.operates_root {
        BoundUiPanel::set_entity_active(
            op_e,
            hud.survival.aimed_structure_id.is_some(),
            &mut all_vis,
            &mut all_nodes,
        );
    }

    // 7. Bottom quickbar (7 player slots) XOR exclusive build bar (`btn_changeButton` / `KeyV`)
    let show_build_bar = !show_scope_early
        && (hud.survival.build_mode || hud.survival.custom_build_override.is_some());
    if let Ok(mut sb_node) = scope_build_q.sub_bar_q.single_mut() {
        sb_node.display = if show_build_bar {
            Display::Flex
        } else {
            Display::None
        };
    }
    let active_build_kind = match hud.survival.active_item() {
        HotbarItem::Build(k) => k,
        _ => hud.survival.ghost_kind,
    };
    let active_build_cat = build_category_of(active_build_kind);
    for (tile, mut tn, mut tbg, mut tborder) in &mut scope_build_q.sub_tile_q {
        let vis_tile = show_build_bar && build_category_of(tile.kind) == active_build_cat;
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
    let any_custom = hud.survival.custom_build_override.is_some();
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
    if let Some(pack_t) = h.pack_rate_text
        && let Ok(mut t) = all_texts.get_mut(pack_t)
    {
        t.0 = format!("{}%", hud.bag.fill_ratio_pct());
    }
    for i in 0..7 {
        let sel = !any_custom && !show_build_bar && hud.survival.active_slot == i;
        if let Some(hl) = h.item_highlights[i] {
            BoundUiPanel::set_entity_active(hl, sel, &mut all_vis, &mut all_nodes);
        }
        let slotted = hud.bag.quick_use_slots.get(i).and_then(Option::as_ref);
        if let Some(ic_e) = h.item_icons[i] {
            let icon_path_opt: Option<String> = if i == 0 && slotted.is_none() {
                active_gun
                    .and_then(|(_, preset)| hud.craft_ui.icons.get(&preset.id).cloned())
                    .or_else(|| Some("ui/qbz97.png".to_owned()))
            } else if i == 1 && slotted.is_none() {
                Some("ui/tiechui.png".to_owned())
            } else if i == 2 && slotted.is_none() {
                Some("ui/tb_junyongbishou_da_1.png".to_owned())
            } else if let Some(slot_it) = slotted {
                hud.craft_ui
                    .icons
                    .get(&slot_it.item_id)
                    .cloned()
                    .or_else(|| {
                        hud.configs
                            .as_deref()
                            .and_then(|cfgs| cfgs.changed_item_icon(slot_it.item_id))
                            .and_then(resolve_ui_icon_path)
                    })
                    .or_else(|| {
                        hud.configs.as_deref().and_then(|cfgs| {
                            cfgs.item_cfgs
                                .iter()
                                .find(|c| c.id == slot_it.item_id)
                                .and_then(|c| resolve_ui_icon_path(&c.icon))
                        })
                    })
            } else {
                None
            };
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
            t.0 = if let Some(slot_it) = slotted {
                if i == 0 {
                    active_gun.map_or_else(
                        || format!("x{}", slot_it.num),
                        |(gun, _)| format!("{}/{}", gun.cur_mag, hud.client.ammo),
                    )
                } else if slot_it.num > 1 {
                    format!("x{}", slot_it.num)
                } else {
                    format!("[{}]", i + 1)
                }
            } else {
                match i {
                    0 => active_gun.map_or_else(
                        || format!("[1] {}", hud.client.ammo),
                        |(gun, _)| format!("{}/{}", gun.cur_mag, hud.client.ammo),
                    ),
                    1 => "[2]".to_owned(),
                    2 => "[3]".to_owned(),
                    _ => String::new(),
                }
            };
        }
    }

    // 8. Dynamic crosshair spread, hit marker flash (`m_shanghaizhunxing`), and ADS Scope Reticle overlay
    let (aiming, ads_blend, scope_toggled, moving) = local_ctrl_q
        .single()
        .map(|(b, pc)| {
            (
                pc.aiming,
                pc.ads_blend,
                pc.scope_toggled,
                b.move_xz.length_squared() > 0.01,
            )
        })
        .unwrap_or((false, 0.0, false, false));
    let recoil = hud.gun_opt.as_deref().map_or(0.0, |g| g.recoil_step as f32);
    let show_scope = aiming
        && scope_toggled
        && ads_blend > 0.55
        && !hud.survival.craft_menu_open
        && !hud.survival.map_open
        && active_gun.is_some();

    if let Ok((mut sn, mut sv)) = scope_build_q.scope_overlay_q.single_mut() {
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
        if show_scope {
            let optic_mode = match hud.bag.equipped_optic_id {
                Some(53603) => 4.0,
                Some(53606) => 3.0,
                Some(53602) => 2.0,
                Some(53601) => 1.0,
                _ => 2.0,
            };
            if let Some(mut mat) = hud.scope_lens_mats.get_mut(&h.scope_lens_mat) {
                mat.uniforms.params = Vec4::new(
                    h.frame_aspect,
                    0.36,
                    optic_mode,
                    hud.time.elapsed_secs(),
                );
                mat.uniforms.tint = Vec4::new(0.08, 0.14, 0.18, 0.97);
            }
            let (reticle_path, aspect_w_over_h, frac_h) = match hud.bag.equipped_optic_id {
                Some(53603) => ("ui/scopes/babei_720.png", 94.0_f32 / 201.0_f32, 0.76_f32),
                _ => ("ui/scopes/sibei_720.png", 54.0_f32 / 172.0_f32, 0.72_f32),
            };
            let ret_h = 1080.0 * s * frac_h;
            let ret_w = ret_h * aspect_w_over_h;
            if let Ok((mut simg, mut snode)) = scope_build_q.scope_img_q.single_mut() {
                simg.image = hud.asset_server.load(reticle_path);
                snode.width = Val::Px(ret_w);
                snode.height = Val::Px(ret_h);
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
                    "{} | Range {dist_str} | [Scroll] Zoom | [V] Exit Scope",
                    hud.bag.active_scope_label()
                );
            }
        }
    }

    if let Some(ch_root) = h.crosshair_root {
        let show_crosshair = !show_scope && !hud.survival.craft_menu_open && !hud.survival.map_open;
        BoundUiPanel::set_entity_active(ch_root, show_crosshair, &mut all_vis, &mut all_nodes);
        if show_crosshair {
            let spread_pct = ((1.0 - ads_blend) * 11.0
                + if moving { 7.0 } else { 0.0 }
                + recoil * 45.0)
                .clamp(2.0, 26.0);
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
    let show_live = !survival.craft_menu_open && !survival.map_open;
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
    let hide_hint = survival.craft_menu_open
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
    holder_q: Query<&NativeBattlePanelHolder>,
    map_opt: Option<Res<BattleMapState>>,
    freighter_opt: Option<Res<crate::boss_vehicles::CoastalFreighterState>>,
    mut map_img_q: Query<
        &mut Node,
        (
            With<MinimapMapImage>,
            Without<MinimapBlip>,
            Without<MinimapPlayerArrow>,
        ),
    >,
    mut arrow_q: Query<
        &mut UiTransform,
        (
            With<MinimapPlayerArrow>,
            Without<MinimapBlip>,
            Without<MinimapMapImage>,
        ),
    >,
    mut blip_q: Query<
        (&MinimapBlip, &mut Node, &mut BackgroundColor),
        (Without<MinimapMapImage>, Without<MinimapPlayerArrow>),
    >,
) {
    let Some(local) = client.local_player_state() else {
        return;
    };
    let s = holder_q.single().map(|h| h.frame_scale).unwrap_or(1.0);
    let radar_px = 260.0 * s;
    let half_px = radar_px * 0.5;
    let half_extent = map_opt
        .as_deref()
        .map_or(crate::ui::battle_map::DEFAULT_MAP_HALF_EXTENT, |m| {
            m.world_half_extent
        });
    let origin = Vec2::new(local.pos[0], local.pos[2]);

    // Pan underlying Map_map.png so the player stays centered inside `ditu` (`260x260 * s`).
    if let Ok(mut img_node) = map_img_q.single_mut() {
        let map_w = radar_px * 2.4;
        let uv = world_to_map_uv(origin, half_extent);
        img_node.width = Val::Px(map_w);
        img_node.height = Val::Px(map_w);
        img_node.left = Val::Px(half_px - uv.x * map_w);
        img_node.top = Val::Px(half_px - uv.y * map_w);
    }
    if let Ok(mut arrow_tf) = arrow_q.single_mut() {
        arrow_tf.rotation = Rot2::radians(-local.yaw);
    }

    let range_m = 110.0;
    let scale = (half_px - 6.0) / range_m;
    let mut blips: Vec<(f32, f32, f32, Color)> = Vec::with_capacity(24);
    let mut push_world = |w_xz: Vec2, sz: f32, col: Color| {
        if blips.len() >= 24 {
            return;
        }
        let rel = w_xz - origin;
        let rx = (rel.x * scale).clamp(-half_px + 4.0, half_px - 4.0);
        let dy = (rel.y * scale).clamp(-half_px + 4.0, half_px - 4.0);
        blips.push((half_px + rx - sz * 0.5, half_px + dy - sz * 0.5, sz, col));
    };

    if let Some(map_state) = map_opt.as_deref() {
        for m in &map_state.markers {
            push_world(m.world_xz, 8.0, m.kind.tint());
        }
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
    for v in client.vehicles.values() {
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
    for st in client.structures.values() {
        let col = match st.kind {
            BuildPieceKind::Turret => Color::srgb(0.35, 0.88, 0.55),
            BuildPieceKind::ElectricTurret => Color::srgb(0.25, 0.85, 1.0),
            BuildPieceKind::Generator | BuildPieceKind::Battery => Color::srgb(0.98, 0.90, 0.25),
            _ => Color::srgb(0.96, 0.68, 0.24),
        };
        push_world(Vec2::new(st.pos.x, st.pos.z), 4.5, col);
    }

    for (tag, mut node, mut bg) in &mut blip_q {
        if let Some(&(bx, by, sz, col)) = blips.get(tag.0) {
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
        .init_resource::<NetClientState>()
        .init_resource::<SurvivalSessionState>()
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
        for hidden in ["BlackBase", "m_TouchPad", "yaogan", "Shoot", "m_swimPanel"] {
            assert!(
                !find_panel_node_dto(&doc.root, hidden).unwrap().active_self,
                "{hidden} must be hidden for desktop HUD"
            );
        }
        let item1 = find_panel_node_dto(&doc.root, "m_Item1").unwrap();
        let icon1 = find_panel_node_dto(item1, "m_icon").unwrap();
        assert!(matches!(
            &icon1.graphic,
            Some(UiPanelGraphicDto::Image {
                texture_key: Some(k),
                ..
            }) if k == "hotbar_m_Item1"
        ));
        let assets = resolve_assets_root();
        for tex in &doc.textures {
            if let Some(p) = tex.asset_path.as_deref() {
                assert!(assets.join(p).exists(), "missing BattlePanel texture {p}");
            }
        }
    }

    #[test]
    fn battle_panel_seven_quick_slots_and_build_mode_toggle_are_exclusive() {
        let mut s = SurvivalSessionState::default();
        assert!(!s.build_mode);
        assert_eq!(s.active_item(), HotbarItem::Rifle);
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
}
