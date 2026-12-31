//! Retained `m_bag_page` inside `BagAndBuildPanel.json`, mirroring APK `BagPage` + `BagMgr`.

use bevy::ecs::query::QueryFilter;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::bag_mgr::{BagMgr, BagSelection, BagZone, EQUIP_SLOT_COUNT, QUICK_USE_COUNT};
use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave};
use crate::net::protocol::SAFE_BOX_CELLS;
use crate::survival::{BagBuildTab, SurvivalSessionState};
use crate::ui::panel_loader::{
    BoundUiPanel, UiAssetRefDto, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto,
    find_panel_node_mut, shift_node_subtree, strip_rich_text_tags,
};
use crate::ui::retained_cells::{CloneSpec, clone_cell, node_by_ref, node_by_ref_mut};

use super::native_crafting::{
    cell_controller, controller_ref, field_slot_ref, hide_entity, place_cell, slot_ref,
};
use super::{CraftUiCatalog, InGameHudAction, on_ingame_hud_action};

/// The button that merges stacks. The prefab's 合成 reads "Craft", which this
/// does not do; the original hides the button on an item. [DESIGNED]
const STACK_ALL: &str = "Stack All";

const BAG_PAGE_CONTROLLER: i64 = 5_461_538_358_005_607_355;
const SHORTCUT_LIST_CONTROLLER: i64 = -8_992_502_069_975_731_674;

const EQUIP_SLOT_NAMES: [&str; EQUIP_SLOT_COUNT] = [
    "tou",
    "shangyi",
    "xiazhuang",
    "xiezi",
    "chenyi",
    "kuzi",
    "2",
    "3",
    "4",
];

#[derive(Component)]
pub(super) struct BagStatsCardText;

#[derive(Clone)]
struct BagGridCell {
    root: Entity,
    has: Entity,
    no_has: Entity,
    frame: Entity,
    icon: Entity,
    select: Entity,
    num_text: Entity,
}

#[derive(Clone)]
struct QuickBarCell {
    hitbox: Entity,
    icon: Entity,
    select: Entity,
    num_text: Entity,
}

#[derive(Clone)]
struct EquipSlotCell {
    root: Entity,
    empty_icon: Entity,
    item_icon: Entity,
}

pub(super) struct PreparedBagPage {
    page_controller: UiAssetRefDto,
    desc_controller: UiAssetRefDto,
    pub(super) bag_cells: Vec<CloneSpec>,
    pub(super) coffer_cells: Vec<CloneSpec>,
    bag_content: UiAssetRefDto,
    coffer_content: UiAssetRefDto,
    bag_view: [f32; 2],
    coffer_view: [f32; 2],
    bag_step: [f32; 2],
    coffer_step: [f32; 2],
    bag_art: [f32; 2],
    coffer_art: [f32; 2],
    bag_cols: usize,
    coffer_cols: usize,
    hero_tex_ref: Option<UiAssetRefDto>,
    pub(super) equip_slot_refs: Vec<(UiAssetRefDto, UiAssetRefDto, UiAssetRefDto)>,
    onekey_btn_ref: Option<UiAssetRefDto>,
    shortcut_bg_refs: Vec<Option<UiAssetRefDto>>,
}

#[derive(Component)]
pub(super) struct NativeBagPage {
    page: Vec<Entity>,
    desc: Vec<Entity>,
    bag_cells: Vec<BagGridCell>,
    coffer_cells: Vec<BagGridCell>,
    quick_cells: Vec<QuickBarCell>,
    equip_cells: Vec<EquipSlotCell>,
    bag_content: Entity,
    coffer_content: Entity,
    bag_view: [f32; 2],
    coffer_view: [f32; 2],
    bag_step: [f32; 2],
    coffer_step: [f32; 2],
    bag_art: [f32; 2],
    coffer_art: [f32; 2],
    bag_cols: usize,
    coffer_cols: usize,
    desc_buttons_box_h: f32,
}

fn find_desc_controller(doc: &UiPanelDoc) -> Result<UiAssetRefDto, String> {
    doc.script_bindings
        .iter()
        .find(|b| b.owner_path.as_deref() == Some("m_bag_page/m_desc"))
        .and_then(|b| b.owner_component_ref)
        .ok_or_else(|| "m_bag_page/m_desc controller is missing".to_owned())
}

fn set_node_label_direct(node: &mut UiPanelNodeDto, value: &str) {
    if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic {
        *text = value.to_owned();
    }
    for ch in &mut node.children {
        if ch.name == "Text" || ch.name == "txt_on" || ch.name == "txt_off" {
            set_node_label_direct(ch, value);
        }
    }
}

fn hide_named_children_recursive(node: &mut UiPanelNodeDto, names: &[&str]) {
    if names.contains(&node.name.as_str()) {
        node.active_self = false;
        return;
    }
    for ch in &mut node.children {
        hide_named_children_recursive(ch, names);
    }
}

fn prune_named_children_recursive(node: &mut UiPanelNodeDto, names: &[&str]) {
    node.children.retain(|ch| !names.contains(&ch.name.as_str()));
    for ch in &mut node.children {
        prune_named_children_recursive(ch, names);
    }
}

fn prepare_grid_template(tpl: &mut UiPanelNodeDto) {
    prune_named_children_recursive(tpl, &["m_lock"]);
    prune_named_children_recursive(
        tpl,
        &[
            "m_binding",
            "m_durability",
            "m_equip_select",
            "m_gun_part",
            "m_new",
            "m_novice_effect",
            "m_baohu",
            "m_usetime",
            "m_energy",
            "xiuli",
            "txt_bullet_num",
        ],
    );
    if let Some(has) = tpl.children.iter_mut().find(|c| c.name == "m_has") {
        has.children.retain(|c| c.name != "Image");
    }
}

pub(super) fn prepare_bag_page(doc: &mut UiPanelDoc) -> Result<PreparedBagPage, String> {
    let page_controller = controller_ref(doc, BAG_PAGE_CONTROLLER)?;
    let desc_controller = find_desc_controller(doc)?;

    // Hide popup overlays / drag ghosts in `m_bag_page` by default.
    for slot in [3, 5, 6, 8] {
        let r = slot_ref(doc, page_controller, slot)?;
        if let Some(node) = node_by_ref_mut(&mut doc.root, r) {
            node.active_self = false;
        }
    }

    // Set crisp header titles inside `m_cofferTitle` & `m_bagTitle`.
    if let Some(bag_page) = find_panel_node_mut(&mut doc.root, "m_bag_page") {
        if let Some(coffer_title) = find_panel_node_mut(bag_page, "m_cofferTitle") {
            set_node_label_direct(coffer_title, "Safe Box");
        }
        if let Some(bag_title) = find_panel_node_mut(bag_page, "m_bagTitle") {
            set_node_label_direct(bag_title, "Backpack (36)");
        }
    }

    // Prepare `m_equipment`: hide offscreen / 3D-camera editor chrome, keep 9 slots + stats card cleanly aligned.
    let mut hero_tex_ref = None;
    let mut onekey_btn_ref = None;
    let mut equip_slot_refs = Vec::with_capacity(EQUIP_SLOT_COUNT);
    let eq_root_ref = slot_ref(doc, page_controller, 18)?;
    if let Some(eq_root) = node_by_ref_mut(&mut doc.root, eq_root_ref) {
        for ch in &mut eq_root.children {
            match ch.name.as_str() {
                "Image" | "GameObject (1)" => ch.active_self = false,
                "GameObject" => {
                    for sub in &mut ch.children {
                        if matches!(
                            sub.name.as_str(),
                            "btn_equipment" | "btn_equipment_r" | "GameObject"
                        ) {
                            sub.active_self = false;
                        }
                    }
                }
                "btn_onekey_equip" => {
                    onekey_btn_ref = ch.go_ref;
                    set_node_label_direct(ch, "Auto Equip");
                }
                "m_model_root" => {
                    for sub in &mut ch.children {
                        if sub.name == "m_hero_tex" {
                            // Fit cleanly in the gap between the two armor columns without overlapping slots or OneKey button.
                            sub.canvas_rect = [1036.0, 275.0, 660.0, 520.0];
                            sub.canvas_render_rect = None;
                            if let Some(UiPanelGraphicDto::RawImage { ref mut color, .. }) =
                                sub.graphic
                            {
                                *color = [0.05, 0.08, 0.13, 0.78];
                            } else if let Some(UiPanelGraphicDto::Image {
                                ref mut color, ..
                            }) = sub.graphic
                            {
                                *color = [0.05, 0.08, 0.13, 0.78];
                            }
                            hero_tex_ref = sub.go_ref;
                        } else if sub.name != "m_hero_tex" {
                            sub.active_self = false;
                        }
                    }
                }
                "m_equipments" => {
                    hide_named_children_recursive(
                        ch,
                        &[
                            "m_durability",
                            "m_binding",
                            "m_usetime",
                            "m_energy",
                            "lockImage",
                        ],
                    );
                    for slot_name in EQUIP_SLOT_NAMES {
                        if let Some(slot_node) =
                            ch.children.iter_mut().find(|n| n.name == slot_name)
                        {
                            let r = slot_node.go_ref.ok_or_else(|| {
                                format!("Equip slot {slot_name} go_ref is missing")
                            })?;
                            let empty_r = slot_node
                                .children
                                .iter()
                                .find(|n| n.name == "m_no_equipment")
                                .and_then(|n| n.go_ref)
                                .ok_or_else(|| {
                                    format!("Equip slot {slot_name} m_no_equipment missing")
                                })?;
                            let item_r = slot_node
                                .children
                                .iter()
                                .find(|n| n.name == "m_equipment_icon")
                                .and_then(|n| n.go_ref)
                                .ok_or_else(|| {
                                    format!("Equip slot {slot_name} m_equipment_icon missing")
                                })?;
                            equip_slot_refs.push((r, empty_r, item_r));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Prepare `m_desc` detail card: clamp oversized description bar & normalize vertical button stack column.
    let desc_root_ref = slot_ref(doc, page_controller, 2)?;
    if let Some(desc_root) = node_by_ref_mut(&mut doc.root, desc_root_ref) {
        hide_named_children_recursive(
            desc_root,
            &[
                "m_addOilPanel",
                "m_wrj_add",
                "m_part_root",
                "m_durability_root",
                "txt_protect_time",
                "txt_box_countdown",
                "btn_destroy",
                "btn_sell",
                "btn_disrobe_skin",
                "btn_disrobe_gun_part",
                "btn_unload_bullet",
                "btn_tohand_equip",
                "btn_peeling",
            ],
        );
        if let Some(go2) = desc_root.children.iter_mut().find(|c| c.name == "GameObject (2)") {
            for child in &mut go2.children {
                if child.name == "Image (6)" {
                    child.canvas_rect = [826.0, 524.0, 610.0, 220.0];
                    child.canvas_render_rect = None;
                    if let Some(desc_txt) = find_panel_node_mut(child, "txt_desc_desc") {
                        desc_txt.canvas_rect = [840.0, 534.0, 582.0, 200.0];
                        desc_txt.canvas_render_rect = None;
                        // The prefab's size stays. Its stand-in text, one unbroken Chinese
                        // run, would shrink the label to 10 px when the panel is spawned.
                        if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = desc_txt.graphic {
                            text.clear();
                        }
                    }
                } else if child.name == "Image" {
                    if let Some(naijiu) = find_panel_node_mut(child, "naijiu") {
                        naijiu.canvas_rect = [826.0, 444.0, 610.0, 54.0];
                        naijiu.canvas_render_rect = None;
                        if let Some(UiPanelGraphicDto::Image { ref mut color, .. }) =
                            naijiu.graphic
                        {
                            *color = [0.10, 0.14, 0.20, 0.65];
                        }
                        if let Some(shuliang) = find_panel_node_mut(naijiu, "shuliang") {
                            shuliang.canvas_rect = [850.0, 452.0, 560.0, 38.0];
                            shuliang.canvas_render_rect = None;
                            if let Some(lbl) = find_panel_node_mut(shuliang, "Text (1)") {
                                lbl.canvas_rect = [856.0, 452.0, 140.0, 38.0];
                                lbl.canvas_render_rect = None;
                                if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) =
                                    lbl.graphic
                                {
                                    *text = "Amount:".to_owned();
                                }
                            }
                            if let Some(num_txt) = find_panel_node_mut(shuliang, "txt_num_desc") {
                                num_txt.canvas_rect = [1004.0, 452.0, 380.0, 38.0];
                                num_txt.canvas_render_rect = None;
                            }
                        }
                    }
                } else if child.name == "GameObject" {
                    // Replace negative Unity VerticalLayoutGroup container bounds with onscreen column bounds.
                    child.canvas_rect = [1471.0, 150.0, 200.0, 820.0];
                    child.canvas_render_rect = None;
                    // The buttons keep the prefab's own labels, which are
                    // localized, but for the one that merges stacks.
                    for btn in &mut child.children {
                        let dy = 150.0 - btn.canvas_rect[1];
                        if dy.abs() > 0.1 {
                            shift_node_subtree(btn, 0.0, dy);
                        }
                        if btn.name == "btn_combination" {
                            set_node_label_direct(btn, STACK_ALL);
                        }
                    }
                }
            }
        }
    }

    // Prepare 7 shortcut bar slot backgrounds as hitboxes & clean decorative child clutter.
    let shortcut_ctrl = controller_ref(doc, SHORTCUT_LIST_CONTROLLER)?;
    let mut shortcut_bg_refs = Vec::with_capacity(QUICK_USE_COUNT);
    for i in 0..QUICK_USE_COUNT {
        let item_ref = field_slot_ref(doc, shortcut_ctrl, "objects", i)?;
        let item_node = node_by_ref_mut(&mut doc.root, item_ref)
            .ok_or_else(|| format!("shortcut_bar_item[{i}] missing"))?;
        hide_named_children_recursive(
            item_node,
            &[
                "m_bind",
                "m_durability",
                "m_equip_select",
                "m_gun_part",
                "m_gun_part_red",
                "xiuli",
                "m_baohu",
                "Image",
                "txt_bullet_num",
            ],
        );
        let bg_ref = item_node
            .children
            .iter()
            .find(|c| c.name == "Background")
            .and_then(|c| c.go_ref);
        shortcut_bg_refs.push(bg_ref);
    }

    // Clone 36 bag cells & 6 coffer cells into their respective ScrollViews.
    let bag_tpl_ref = slot_ref(doc, page_controller, 1)?;
    let coffer_tpl_ref = slot_ref(doc, page_controller, 12)?;
    let mut bag_template = node_by_ref(&doc.root, bag_tpl_ref)
        .cloned()
        .ok_or("scp_bag/content/m_cell template missing")?;
    let mut coffer_template = node_by_ref(&doc.root, coffer_tpl_ref)
        .cloned()
        .ok_or("scp_coffer/content/m_cell template missing")?;

    let bag_cell_ctrl = cell_controller(doc, bag_tpl_ref)?;
    let coffer_cell_ctrl = cell_controller(doc, coffer_tpl_ref)?;

    let cell_slot_indices = [3_usize, 7, 8, 10, 12, 14];
    let bag_targets = cell_slot_indices
        .iter()
        .map(|&s| slot_ref(doc, bag_cell_ctrl, s))
        .collect::<Result<Vec<_>, _>>()?;
    let coffer_targets = cell_slot_indices
        .iter()
        .map(|&s| slot_ref(doc, coffer_cell_ctrl, s))
        .collect::<Result<Vec<_>, _>>()?;

    let mut locked_template = coffer_template.clone();
    prepare_grid_template(&mut bag_template);
    prepare_grid_template(&mut coffer_template);
    // The cells past the safe box keep the prefab's lock.
    let lock = find_panel_node_mut(&mut locked_template, "m_lock").map(|node| node.clone());
    prepare_grid_template(&mut locked_template);
    if let (Some(lock), Some(empty)) = (lock, find_panel_node_mut(&mut locked_template, "m_no_has")) {
        empty.children.push(lock);
    }

    let scroll_meta = |slot: usize| -> Result<(UiAssetRefDto, [f32; 2], [f32; 2], usize), String> {
        let r = slot_ref(doc, page_controller, slot)?;
        let node = node_by_ref(&doc.root, r).ok_or("Native bag scroll missing")?;
        let props = node.widget_props.as_ref().ok_or("Bag scroll props missing")?;
        let step = props.scroll_cell_size.unwrap_or([127.0, 130.0]);
        let cols = usize::try_from(props.scroll_cols.unwrap_or(6).max(1)).unwrap_or(6);
        let content = node
            .children
            .first()
            .and_then(|c| c.go_ref)
            .ok_or("Bag scroll content go_ref missing")?;
        Ok((content, [node.canvas_rect[2], node.canvas_rect[3]], step, cols))
    };

    let (bag_content, bag_view, bag_step, bag_cols) = scroll_meta(10)?;
    let (coffer_content, coffer_view, coffer_step, coffer_cols) = scroll_meta(13)?;

    let mut bag_cells = Vec::with_capacity(36);
    let mut bag_nodes = Vec::with_capacity(36);
    for idx in 0..36 {
        let (node, spec) = clone_cell(&bag_template, &bag_targets, format!("native_bag_cell_{idx}"))?;
        bag_nodes.push(node);
        bag_cells.push(spec);
    }
    node_by_ref_mut(&mut doc.root, bag_content)
        .ok_or("scp_bag/content missing")?
        .children = bag_nodes;

    let mut coffer_cells = Vec::with_capacity(6);
    let mut coffer_nodes = Vec::with_capacity(6);
    for idx in 0..6 {
        let template = if idx < SAFE_BOX_CELLS { &coffer_template } else { &locked_template };
        let (node, spec) = clone_cell(
            template,
            &coffer_targets,
            format!("native_coffer_cell_{idx}"),
        )?;
        coffer_nodes.push(node);
        coffer_cells.push(spec);
    }
    node_by_ref_mut(&mut doc.root, coffer_content)
        .ok_or("scp_coffer/content missing")?
        .children = coffer_nodes;

    Ok(PreparedBagPage {
        page_controller,
        desc_controller,
        bag_cells,
        coffer_cells,
        bag_content,
        coffer_content,
        bag_view,
        coffer_view,
        bag_step,
        coffer_step,
        bag_art: [bag_template.canvas_rect[2], bag_template.canvas_rect[3]],
        coffer_art: [coffer_template.canvas_rect[2], coffer_template.canvas_rect[3]],
        bag_cols,
        coffer_cols,
        hero_tex_ref,
        equip_slot_refs,
        onekey_btn_ref,
        shortcut_bg_refs,
    })
}

fn attach_bag_action(commands: &mut Commands, entity: Entity, action: InGameHudAction) {
    commands.entity(entity).insert((
        Pickable::default(),
        bevy::ui_widgets::Button,
        bevy::picking::hover::Hovered::default(),
        action,
        bevy::ui_widgets::observe(on_ingame_hud_action),
    ));
}

fn bind_grid_cell(bound: &BoundUiPanel, spec: &CloneSpec) -> Result<BagGridCell, String> {
    let root = bound
        .first(&spec.name)
        .ok_or_else(|| format!("Cloned bag cell {} did not spawn", spec.name))?;
    let slot_e = |i: usize| {
        bound
            .first(&spec.slots[i])
            .ok_or_else(|| format!("Cloned bag cell slot {} did not spawn", spec.slots[i]))
    };
    Ok(BagGridCell {
        root,
        frame: slot_e(0)?,
        has: slot_e(1)?,
        icon: slot_e(2)?,
        no_has: slot_e(3)?,
        select: slot_e(4)?,
        num_text: slot_e(5)?,
    })
}

pub(super) fn bind_bag_page(
    prepared: &PreparedBagPage,
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    font: &FontSource,
    commands: &mut Commands,
) -> Result<NativeBagPage, String> {
    let page = (0..19)
        .map(|slot| {
            bound
                .controller_slot(prepared.page_controller, "GameObjects", slot)
                .or_else(|| {
                    [1, 3, 4, 5, 6, 8, 12]
                        .contains(&slot)
                        .then_some(Entity::PLACEHOLDER)
                })
                .ok_or_else(|| format!("m_bag_page slot {slot} did not spawn"))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let desc = (0..45)
        .map(|slot| {
            bound
                .controller_slot(prepared.desc_controller, "GameObjects", slot)
                .or_else(|| [23, 40].contains(&slot).then_some(Entity::PLACEHOLDER))
                .unwrap_or(Entity::PLACEHOLDER)
        })
        .collect::<Vec<_>>();

    // Initially hide `m_desc` until an item is selected.
    hide_entity(commands, page[2]);
    // Wire Safe Box collapse/expand buttons.
    if page[16] != Entity::PLACEHOLDER {
        attach_bag_action(commands, page[16], InGameHudAction::BagToggleCofferExpand);
    }
    if page[17] != Entity::PLACEHOLDER {
        attach_bag_action(commands, page[17], InGameHudAction::BagToggleCofferExpand);
        hide_entity(commands, page[17]);
    }

    // Wire `m_desc` buttons.
    for (slot, action) in [
        (0_usize, InGameHudAction::BagCloseDesc),
        (13, InGameHudAction::BagUseSelected),
        (6, InGameHudAction::BagEquipSelected),
        (10, InGameHudAction::BagToShortcut),
        (7, InGameHudAction::BagOutShortcut),
        (43, InGameHudAction::BagToggleCoffer),
        (9, InGameHudAction::BagSplitSelected),
        (1, InGameHudAction::BagCombineStacks),
        (3, InGameHudAction::BagDiscardSelected),
        (44, InGameHudAction::BagFindUse),
    ] {
        if let Some(&e) = desc.get(slot)
            && e != Entity::PLACEHOLDER
        {
            attach_bag_action(commands, e, action);
        }
    }

    // Spawn live survivor stats overlay inside `m_hero_tex`.
    if let Some(hero_ref) = prepared.hero_tex_ref
        && let Some(&hero_e) = bound.by_go_ref.get(&hero_ref)
    {
        commands
            .entity(hero_e)
            .insert((
                BackgroundColor(Color::srgba(0.05, 0.08, 0.13, 0.80)),
                BorderColor::all(Color::srgba(0.42, 0.58, 0.78, 0.55)),
            ))
            .entry::<Node>()
            .and_modify(|mut n| {
                n.border = UiRect::all(Val::Px(1.5));
                n.border_radius = BorderRadius::all(Val::Px(8.0));
            });
        commands.spawn((
            ChildOf(hero_e),
            BagStatsCardText,
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(22.0),
                top: Val::Px(20.0),
                right: Val::Px(22.0),
                ..default()
            },
            Text::new("SURVIVOR LOADOUT"),
            TextFont {
                font: font.clone(),
                font_size: FontSize::Px(15.0),
                ..default()
            },
            TextColor(Color::srgb(0.90, 0.95, 1.0)),
        ));
    }

    if let Some(ok_ref) = prepared.onekey_btn_ref
        && let Some(&ok_e) = bound.by_go_ref.get(&ok_ref)
    {
        attach_bag_action(commands, ok_e, InGameHudAction::BagOneKeyEquip);
    }

    // Bind 36 bag cells + 6 coffer cells.
    let mut bag_cells = Vec::with_capacity(prepared.bag_cells.len());
    for (index, spec) in prepared.bag_cells.iter().enumerate() {
        let cell = bind_grid_cell(bound, spec)?;
        attach_bag_action(
            commands,
            cell.root,
            InGameHudAction::BagSelectSlot(BagSelection {
                zone: BagZone::Bag,
                index,
            }),
        );
        bag_cells.push(cell);
    }

    let mut coffer_cells = Vec::with_capacity(prepared.coffer_cells.len());
    for (index, spec) in prepared.coffer_cells.iter().enumerate() {
        let cell = bind_grid_cell(bound, spec)?;
        attach_bag_action(
            commands,
            cell.root,
            InGameHudAction::BagSelectSlot(BagSelection {
                zone: BagZone::Coffer,
                index,
            }),
        );
        coffer_cells.push(cell);
    }

    // Bind 7 quick-use shortcut slots.
    let shortcut_ctrl = controller_ref(doc, SHORTCUT_LIST_CONTROLLER)?;
    let mut quick_cells = Vec::with_capacity(QUICK_USE_COUNT);
    for index in 0..QUICK_USE_COUNT {
        let item_ref = field_slot_ref(doc, shortcut_ctrl, "objects", index)?;
        let item_ctrl = cell_controller(doc, item_ref)?;
        let select = bound
            .controller_slot(item_ctrl, "GameObjects", 7)
            .ok_or_else(|| format!("shortcut_bar[{index}] m_select missing"))?;
        let icon = bound
            .controller_slot(item_ctrl, "GameObjects", 8)
            .ok_or_else(|| format!("shortcut_bar[{index}] icon missing"))?;
        let num_text = bound
            .controller_slot(item_ctrl, "GameObjects", 10)
            .ok_or_else(|| format!("shortcut_bar[{index}] txt_num missing"))?;
        let hitbox = prepared
            .shortcut_bg_refs
            .get(index)
            .and_then(|r| *r)
            .and_then(|r| bound.by_go_ref.get(&r).copied())
            .unwrap_or(icon);
        attach_bag_action(
            commands,
            hitbox,
            InGameHudAction::BagSelectSlot(BagSelection {
                zone: BagZone::QuickUse,
                index,
            }),
        );
        commands.entity(icon).insert(ImageNode::default());
        hide_entity(commands, icon);
        quick_cells.push(QuickBarCell {
            hitbox,
            icon,
            select,
            num_text,
        });
    }

    // Bind 9 equipment slots.
    let mut equip_cells = Vec::with_capacity(prepared.equip_slot_refs.len());
    for (index, &(r, empty_r, item_r)) in prepared.equip_slot_refs.iter().enumerate() {
        let root = bound
            .by_go_ref
            .get(&r)
            .copied()
            .ok_or_else(|| format!("equip slot[{index}] root missing"))?;
        let empty_icon = bound
            .by_go_ref
            .get(&empty_r)
            .copied()
            .ok_or_else(|| format!("equip slot[{index}] empty icon missing"))?;
        let item_icon = bound
            .by_go_ref
            .get(&item_r)
            .copied()
            .ok_or_else(|| format!("equip slot[{index}] item icon missing"))?;
        attach_bag_action(
            commands,
            root,
            InGameHudAction::BagSelectSlot(BagSelection {
                zone: BagZone::Equip,
                index,
            }),
        );
        commands.entity(item_icon).insert(ImageNode::default());
        hide_entity(commands, item_icon);
        equip_cells.push(EquipSlotCell {
            root,
            empty_icon,
            item_icon,
        });
    }

    let bag_content = bound
        .by_go_ref
        .get(&prepared.bag_content)
        .copied()
        .ok_or("scp_bag/content did not spawn")?;
    let coffer_content = bound
        .by_go_ref
        .get(&prepared.coffer_content)
        .copied()
        .ok_or("scp_coffer/content did not spawn")?;

    Ok(NativeBagPage {
        page,
        desc,
        bag_cells,
        coffer_cells,
        quick_cells,
        equip_cells,
        bag_content,
        coffer_content,
        bag_view: prepared.bag_view,
        coffer_view: prepared.coffer_view,
        bag_step: prepared.bag_step,
        coffer_step: prepared.coffer_step,
        bag_art: prepared.bag_art,
        coffer_art: prepared.coffer_art,
        bag_cols: prepared.bag_cols,
        coffer_cols: prepared.coffer_cols,
        desc_buttons_box_h: 820.0,
    })
}

fn set_active(
    entity: Entity,
    visible: bool,
    nodes: &mut Query<&mut Node>,
    visibility: &mut Query<&mut Visibility>,
) {
    if entity != Entity::PLACEHOLDER {
        BoundUiPanel::set_entity_active(entity, visible, visibility, nodes);
    }
}

fn set_text<F: QueryFilter>(
    bound: &BoundUiPanel,
    entity: Entity,
    value: &str,
    texts: &mut Query<&mut Text, F>,
) {
    let target = bound.node_text_child.get(&entity).copied().unwrap_or(entity);
    if let Ok(mut text) = texts.get_mut(target) {
        text.0 = value.to_owned();
    }
}

fn set_icon(
    entity: Entity,
    item_id: i32,
    ui: &CraftUiCatalog,
    assets: &AssetServer,
    images: &mut Query<&mut ImageNode>,
    commands: &mut Commands,
) {
    if let Ok(mut img) = images.get_mut(entity) {
        if let Some(path) = ui.icons.get(&item_id) {
            img.image = assets.load(path.clone());
            img.color = Color::WHITE;
            commands
                .entity(entity)
                .insert_if_new(crate::ui::panel_loader::AspectFitIcon::default());
        } else {
            img.image = assets.load("ui/BagAndBuildPanel_bg_1.png");
            img.color = Color::srgba(0.60, 0.68, 0.78, 0.55);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn update_bag_panel(
    survival: Res<SurvivalSessionState>,
    bag: Res<BagMgr>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    client: Res<crate::net::transport::NetClientState>,
    ui: Res<CraftUiCatalog>,
    l10n: Res<LocalizationDb>,
    assets: Res<AssetServer>,
    panels: Query<(&super::native_crafting::NativeCraftPanel, &NativeBagPage)>,
    mut nodes: Query<&mut Node>,
    mut visibility: Query<&mut Visibility>,
    mut texts: Query<&mut Text, Without<BagStatsCardText>>,
    mut stats_q: Query<&mut Text, With<BagStatsCardText>>,
    mut images: Query<&mut ImageNode>,
    mut bgs: Query<&mut BackgroundColor>,
    mut commands: Commands,
) {
    if !survival.craft_menu_open || survival.bag_build_tab != BagBuildTab::Bag {
        return;
    }

    for (craft_panel, bag_panel) in &panels {
        let bound = craft_panel.bound();

        // Toggle Safe Box expand/collapse (`scp_coffer`, `btn_shouqi`, `btn_zhankai`).
        set_active(
            bag_panel.page[13],
            bag.coffer_expanded,
            &mut nodes,
            &mut visibility,
        );
        set_active(
            bag_panel.page[16],
            bag.coffer_expanded,
            &mut nodes,
            &mut visibility,
        );
        set_active(
            bag_panel.page[17],
            !bag.coffer_expanded,
            &mut nodes,
            &mut visibility,
        );
        set_text(
            bound,
            bag_panel.page[11],
            &format!("{}/{}", bag.used_slot_count(), bag.bag_capacity),
            &mut texts,
        );
        let coffer_used = bag.coffer_slots.iter().filter(|s| s.is_some()).count();
        let _ = coffer_used;
        let _ = bag.coffer_capacity;

        // Place & populate 36 bag cells.
        let bag_rows = bag_panel.bag_cells.len().div_ceil(bag_panel.bag_cols);
        let bag_content_dim = [
            bag_panel.bag_step[0] * bag_panel.bag_cols as f32,
            (bag_rows as f32 * bag_panel.bag_step[1]).max(bag_panel.bag_view[1]),
        ];
        if let Ok(mut n) = nodes.get_mut(bag_panel.bag_content) {
            n.width = Val::Percent(bag_content_dim[0] / bag_panel.bag_view[0] * 100.0);
            n.height = Val::Percent(bag_content_dim[1] / bag_panel.bag_view[1] * 100.0);
        }
        for (idx, cell) in bag_panel.bag_cells.iter().enumerate() {
            place_cell(
                cell.root,
                [
                    (idx % bag_panel.bag_cols) as f32 * bag_panel.bag_step[0],
                    (idx / bag_panel.bag_cols) as f32 * bag_panel.bag_step[1],
                ],
                bag_panel.bag_art,
                bag_content_dim,
                &mut nodes,
            );
            let slot = bag.bag_slots.get(idx).and_then(Option::as_ref);
            let occupied = slot.is_some();
            let selected = bag.selected
                == Some(BagSelection {
                    zone: BagZone::Bag,
                    index: idx,
                });
            set_active(cell.has, occupied, &mut nodes, &mut visibility);
            set_active(cell.no_has, !occupied, &mut nodes, &mut visibility);
            set_active(cell.frame, occupied, &mut nodes, &mut visibility);
            set_active(cell.select, occupied && selected, &mut nodes, &mut visibility);
            if let Some(item) = slot {
                set_icon(cell.icon, item.item_id, &ui, &assets, &mut images, &mut commands);
                let qty_str = if item.num > 1 {
                    item.num.to_string()
                } else {
                    String::new()
                };
                set_text(bound, cell.num_text, &qty_str, &mut texts);
            }
        }

        // Place & populate 6 coffer cells.
        if bag.coffer_expanded {
            let cof_rows = bag_panel.coffer_cells.len().div_ceil(bag_panel.coffer_cols);
            let cof_dim = [
                bag_panel.coffer_step[0] * bag_panel.coffer_cols as f32,
                (cof_rows as f32 * bag_panel.coffer_step[1]).max(bag_panel.coffer_view[1]),
            ];
            if let Ok(mut n) = nodes.get_mut(bag_panel.coffer_content) {
                n.width = Val::Percent(cof_dim[0] / bag_panel.coffer_view[0] * 100.0);
                n.height = Val::Percent(cof_dim[1] / bag_panel.coffer_view[1] * 100.0);
            }
            for (idx, cell) in bag_panel.coffer_cells.iter().enumerate() {
                place_cell(
                    cell.root,
                    [
                        (idx % bag_panel.coffer_cols) as f32 * bag_panel.coffer_step[0],
                        (idx / bag_panel.coffer_cols) as f32 * bag_panel.coffer_step[1],
                    ],
                    bag_panel.coffer_art,
                    cof_dim,
                    &mut nodes,
                );
                let slot = bag.coffer_slots.get(idx).and_then(Option::as_ref);
                let occupied = slot.is_some();
                let selected = bag.selected
                    == Some(BagSelection {
                        zone: BagZone::Coffer,
                        index: idx,
                    });
                set_active(cell.has, occupied, &mut nodes, &mut visibility);
                set_active(cell.no_has, !occupied, &mut nodes, &mut visibility);
                set_active(cell.frame, occupied, &mut nodes, &mut visibility);
                set_active(cell.select, occupied && selected, &mut nodes, &mut visibility);
                if let Some(item) = slot {
                    set_icon(cell.icon, item.item_id, &ui, &assets, &mut images, &mut commands);
                    let qty_str = if item.num > 1 {
                        item.num.to_string()
                    } else {
                        String::new()
                    };
                    set_text(bound, cell.num_text, &qty_str, &mut texts);
                }
            }
        }

        // Populate 7 quick-use shortcut bar slots.
        for (idx, qcell) in bag_panel.quick_cells.iter().enumerate() {
            let slot = bag.quick_use_slots.get(idx).and_then(Option::as_ref);
            let selected = bag.selected
                == Some(BagSelection {
                    zone: BagZone::QuickUse,
                    index: idx,
                });
            set_active(qcell.select, selected, &mut nodes, &mut visibility);
            let _ = qcell.hitbox;
            if let Some(item) = slot {
                set_active(qcell.icon, true, &mut nodes, &mut visibility);
                set_icon(qcell.icon, item.item_id, &ui, &assets, &mut images, &mut commands);
                set_text(
                    bound,
                    qcell.num_text,
                    &if item.num > 1 {
                        item.num.to_string()
                    } else {
                        format!("[{}]", idx + 1)
                    },
                    &mut texts,
                );
            } else {
                set_active(qcell.icon, false, &mut nodes, &mut visibility);
                set_text(bound, qcell.num_text, &format!("[{}]", idx + 1), &mut texts);
            }
        }

        // Update 9 equipment / optic slots.
        for (idx, ecell) in bag_panel.equip_cells.iter().enumerate() {
            let slot = bag.equip_slots.get(idx).and_then(Option::as_ref);
            let occupied = slot.is_some();
            set_active(ecell.empty_icon, !occupied, &mut nodes, &mut visibility);
            set_active(ecell.item_icon, occupied, &mut nodes, &mut visibility);
            if let Some(item) = slot {
                set_icon(ecell.item_icon, item.item_id, &ui, &assets, &mut images, &mut commands);
            }
            let is_sel = bag.selected
                == Some(BagSelection {
                    zone: BagZone::Equip,
                    index: idx,
                });
            if let Ok(mut bg) = bgs.get_mut(ecell.root) {
                bg.0 = if is_sel {
                    Color::srgba(0.95, 0.76, 0.25, 0.30)
                } else {
                    Color::NONE
                };
            }
        }

        // Toggle `m_desc` detail card vs `m_equipment` stats card (matches APK `BagPage`).
        let selected_item = bag.selected.and_then(|sel| bag.slot(sel).map(|it| (sel, it)));
        set_active(
            bag_panel.page[2],
            selected_item.is_some(),
            &mut nodes,
            &mut visibility,
        );
        set_active(
            bag_panel.page[18],
            selected_item.is_none(),
            &mut nodes,
            &mut visibility,
        );

        if let Some((sel, item)) = selected_item {
            let item_cfg = configs.item_cfgs.iter().find(|i| i.id == item.item_id);
            let name = item_cfg
                .map(|i| strip_rich_text_tags(l10n.tr(&i.name)))
                .unwrap_or_else(|| format!("Item #{}", item.item_id));
            let base_desc = item_cfg
                .map(|i| strip_rich_text_tags(l10n.tr(&i.desc)))
                .unwrap_or_default();
            let extra = if BagMgr::equip_slot_for_item(item.item_id, &configs) == Some(8) {
                format!(
                    "\n[Optic {:.1}x Zoom — equip to enable ADS scope magnification]",
                    item_cfg.and_then(|i| i.extras.get(1)).copied().unwrap_or(1.0)
                )
            } else if let Some(eq) = configs.equip_cfgs.iter().find(|e| e.id == item.item_id) {
                format!(
                    "\n[Armor +{:.0} DEF | Rad +{}]",
                    eq.props.first().copied().unwrap_or(10.0),
                    eq.radiation_armor
                )
            } else if ui.catalog.drawing(item.item_id).is_some() {
                "\n[Blueprint — click Use to permanently learn this recipe]".to_owned()
            } else {
                String::new()
            };

            set_icon(bag_panel.desc[16], item.item_id, &ui, &assets, &mut images, &mut commands);
            set_text(bound, bag_panel.desc[19], &name, &mut texts);
            set_text(
                bound,
                bag_panel.desc[20],
                &format!("x{} (All: {})", item.num, bag.get_item_num(item.item_id)),
                &mut texts,
            );
            set_text(
                bound,
                bag_panel.desc[17],
                &format!("{base_desc}{extra}"),
                &mut texts,
            );

            // Compute visible actions and lay them out vertically with crisp spacing.
            let can_use = BagMgr::can_use_item(item.item_id, item_cfg, &ui.catalog);
            let can_equip = BagMgr::equip_slot_for_item(item.item_id, &configs).is_some();
            let can_to_quick = sel.zone == BagZone::Bag;
            let can_out_quick = sel.zone == BagZone::QuickUse;
            let can_coffer = matches!(sel.zone, BagZone::Bag | BagZone::Coffer);
            let can_split = item.num > 1
                && matches!(sel.zone, BagZone::Bag)
                && bag.bag_slots.iter().any(Option::is_none);
            let can_combine = sel.zone == BagZone::Bag;

            // In the prefab's order, top to bottom.
            let btns = [
                (3_usize, true),
                (44, true),
                (9, can_split),
                (1, can_combine),
                (10, can_to_quick),
                (7, can_out_quick),
                (43, can_coffer),
                (13, can_use),
                (6, can_equip),
            ];
            let mut row = 0_usize;
            for (slot, show) in btns {
                let entity = bag_panel.desc[slot];
                set_active(entity, show, &mut nodes, &mut visibility);
                if show && let Ok(mut n) = nodes.get_mut(entity) {
                    n.top = Val::Percent((row as f32 * 84.0) / bag_panel.desc_buttons_box_h * 100.0);
                    n.height = Val::Percent(75.0 / bag_panel.desc_buttons_box_h * 100.0);
                    n.left = Val::Percent(0.0);
                    n.width = Val::Percent(100.0);
                    row += 1;
                }
            }
        } else if let Ok(mut st) = stats_q.single_mut() {
            let sex_lbl = if profile.sex_male { "Male" } else { "Female" };
            let fashion_lbl = if bag.show_fashion { "Shown" } else { "Armor" };
            let optic_lbl = bag
                .equipped_optic_id
                .map(|_| bag.active_scope_label())
                .unwrap_or("Iron Sights");
            let equipped_count = bag.equip_slots.iter().filter(|s| s.is_some()).count();
            st.0 = format!(
                "SURVIVOR: {} ({sex_lbl})\n\
                 HP: {}/{}   Hunger: {:.0}   Thirst: {:.0}\n\
                 Armor Defense: +{:.0}   Radiation Resist: +{:.0}\n\
                 Equipped Pieces: {}/{} ({fashion_lbl})   Optic: {optic_lbl}\n\
                 Backpack Slots: {}/{} ({}% full)   Safe Box: {}/{}\n\
                 Ammo Stock: {}   Meds: {}\n\n\
                 Click any item in the Backpack, Safe Box, Hotbar, or Armor\n\
                 slots to inspect stats, equip optics/armor, learn blueprints,\n\
                 split/stack items, or press [Auto Equip].",
                profile.role_name,
                client.hp,
                100 + bag.max_hp_bonus,
                survival.hunger,
                survival.thirst,
                bag.armor_defense,
                bag.radiation_resist,
                equipped_count,
                EQUIP_SLOT_COUNT,
                bag.used_slot_count(),
                bag.bag_capacity,
                bag.fill_ratio_pct(),
                bag.coffer_slots.iter().filter(|s| s.is_some()).count(),
                SAFE_BOX_CELLS,
                client.ammo,
                client.bandages,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::panel_loader::load_ui_panel_doc;

    #[test]
    fn the_item_description_keeps_the_prefab_s_text_size() {
        let mut doc = load_ui_panel_doc("ui_panels/BagAndBuildPanel.json").unwrap();
        prepare_bag_page(&mut doc).unwrap();
        // The weapon and equipment pages have labels of the same name; the popup's is meant.
        let popup = find_panel_node_mut(&mut doc.root, "m_desc").unwrap();
        let label = find_panel_node_mut(popup, "txt_desc_desc").unwrap();
        let Some(UiPanelGraphicDto::Text { text, font_size, best_fit, .. }) = &label.graphic else {
            panic!("the description is not a text");
        };
        assert_eq!((*font_size, *best_fit), (28.0, false));
        // The size the panel spawner gives the label, which follows its stand-in text.
        let [_, _, w, h] = label.canvas_rect;
        assert_eq!(crate::ui::panel_loader::fit_text_font_px(text, *font_size, w, h), 28.0);
    }

    #[test]
    fn the_merge_button_does_not_read_craft() {
        let mut doc = load_ui_panel_doc("ui_panels/BagAndBuildPanel.json").unwrap();
        prepare_bag_page(&mut doc).unwrap();
        // The item popup the port shows.
        let popup = find_panel_node_mut(&mut doc.root, "m_desc").unwrap();
        let button = find_panel_node_mut(popup, "btn_combination").unwrap();
        let label = find_panel_node_mut(button, "Text").unwrap();
        let Some(UiPanelGraphicDto::Text { text, .. }) = &label.graphic else {
            panic!("the button has no label");
        };
        assert_eq!(text, STACK_ALL);
    }
}
