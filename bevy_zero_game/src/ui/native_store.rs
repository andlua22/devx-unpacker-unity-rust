//! StoreMgr realm: native StorePanel cells across all tabs & left sub-tabs, 1:1 armory backdrop,
//! live in-place tab/sub-tab/item switching without panel rebuilds, and 3D character/vehicle/weapon/building preview.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::store_mgr::{StoreCategory, StoreMgr};
use crate::ui::retained_cells::{CloneSpec, clone_cell, node_by_ref, node_by_ref_mut};

const GOODS_CONTROLLER: i64 = 5_542_449_047_099_618_739;
const MAX_STORE_CELLS: usize = 84;

const STORE_TABS: [(i32, usize); 11] = [
    (5, 0),
    (6, 158),
    (7, 162),
    (10, 166),
    (8, 170),
    (9, 174),
    (11, 178),
    (12, 217),
    (2, 105),
    (13, 251),
    (14, 255),
];

const FASHION_SUB_TABS: [(i32, usize); 8] = [
    (0, 61),  // btn_shizhuangsuit (Suit)
    (1, 43),  // btn_rolesub (Head/Hair)
    (2, 38),  // btn_clothes (Top)
    (3, 39),  // btn_pants (Pants)
    (4, 65),  // btn_glove (Gloves)
    (5, 71),  // btn_fashionshoes (Shoes)
    (6, 75),  // btn_bag (Bag)
    (7, 188), // btn_liantiyi (Jumpsuit)
];

const ARMOR_SUB_TABS: [(i32, usize); 5] = [
    (0, 51), // btn_armorsuit (Suit)
    (1, 55), // btn_toukui (Helmet)
    (2, 53), // btn_shangyi (Chest)
    (3, 57), // btn_xiazhuang (Legs)
    (4, 40), // btn_shoes (Boots)
];

const BUILD_SUB_TABS: [(i32, usize); 5] = [
    (0, 230), // btn_baseBuild (Base)
    (1, 233), // btn_otherBuild (Doors & Roofs)
    (2, 236), // btn_milBuild (Military / Turrets)
    (3, 239), // btn_furniture (Storage / Furniture)
    (4, 246), // btn_functional (Workbenches & Furnaces)
];

const CUSTOM_SUB_TABS: [(i32, usize); 6] = [
    (0, 79),  // btn_guneffect
    (1, 81),  // btn_bombeffect
    (2, 105), // btn_penqi (Spray)
    (3, 251), // btn_accessoryskin
    (4, 104), // btn_baseenter (Base Sign)
    (5, 255), // btn_jiangluosan (Parachute / Vehicles)
];

const SWIM_SUB_TABS: [(i32, usize); 6] = [
    (0, 221), // btn_swimsuit
    (1, 197), // btn_swimcloth
    (2, 201), // btn_glass
    (3, 205), // btn_propeller (Watercraft & Vehicles)
    (4, 209), // btn_oxygenbottle
    (5, 213), // btn_webbed
];

struct StoreCell {
    root: Entity,
    slots: Vec<Entity>,
}

#[derive(Component)]
pub(in crate::ui::main_lobby) struct NativeStorePanel {
    bound: BoundUiPanel,
    content_entity: Option<Entity>,
    cells: Vec<StoreCell>,
    columns: usize,
    cell_size: [f32; 2],
    cell_art: [f32; 2],
}

type PreparedStoreRows = (Vec<CloneSpec>, usize, [f32; 2], [f32; 2]);

fn prepare_store_rows(
    doc: &mut UiPanelDoc,
    item_count: usize,
) -> Result<PreparedStoreRows, String> {
    let viewport = root_slot_ref(doc, 5).ok_or("StorePanel Goods viewport slot 5 is missing")?;
    let template_ref =
        root_slot_ref(doc, 144).ok_or("StorePanel Goods template slot 144 is missing")?;
    let template = node_by_ref(&doc.root, template_ref)
        .cloned()
        .ok_or("StorePanel Goods template is missing")?;
    let controller =
        controller_ref(doc, GOODS_CONTROLLER).ok_or("StorePanel Goods controller is missing")?;
    let mut targets: Vec<_> = doc
        .script_bindings
        .iter()
        .filter(|binding| {
            binding.owner_component_ref == Some(controller) && binding.field_name == "GameObjects"
        })
        .collect();
    targets.sort_by_key(|binding| binding.slot_index);
    let targets = targets
        .into_iter()
        .map(|binding| binding.target_go_ref.ok_or("Store cell has a null target"))
        .collect::<Result<Vec<_>, _>>()?;
    let view = node_by_ref(&doc.root, viewport).ok_or("Goods viewport is missing")?;
    let props = view.widget_props.as_ref();
    let columns = props
        .and_then(|props| props.scroll_cols)
        .unwrap_or(2)
        .max(1) as usize;
    let minimum = (columns
        * props
            .and_then(|props| props.scroll_rows)
            .unwrap_or(2)
            .max(1) as usize)
        .max(MAX_STORE_CELLS);
    let step = props
        .and_then(|props| props.scroll_cell_size)
        .unwrap_or([230.0, 250.0]);
    let art = [template.canvas_rect[2], template.canvas_rect[3]];
    let mut specs = Vec::new();
    let mut rows = Vec::new();
    for index in 0..item_count.max(minimum) {
        let (mut row, spec) =
            clone_cell(&template, &targets, format!("native_store_goods_{index}"))?;
        row.is_interactive = true;
        row.widget_kind = Some("Button".to_owned());
        if let Some(click_name) = spec.slots.get(16)
            && let Some(click_node) = find_panel_node_mut(&mut row, click_name)
        {
            click_node.is_interactive = true;
            click_node.widget_kind = Some("Button".to_owned());
        }
        rows.push(row);
        specs.push(spec);
    }
    let content = node_by_ref_mut(&mut doc.root, viewport)
        .and_then(|view| {
            view.clips_children = true;
            view.canvas_rect[3] = 842.0;
            if let Some(rr) = view.canvas_render_rect.as_mut() {
                rr[3] = 842.0;
            }
            if let Some(sd) = view.size_delta.as_mut() {
                sd[1] = 842.0;
            }
            view.children
                .iter_mut()
                .find(|child| child.name == "content")
        })
        .ok_or("StorePanel Goods content is missing")?;
    content.children = rows;
    Ok((specs, columns, step, art))
}

fn prepare_left_subtab_hitboxes(root: &mut UiPanelNodeDto) {
    for group_name in ["m_armor", "m_shizhuang", "m_custom", "m_sheshi", "m_swim"] {
        let Some(group) = find_panel_node_mut(root, group_name) else {
            continue;
        };
        let buttons = if group_name == "m_shizhuang" {
            find_panel_node_mut(group, "content")
                .map(|c| &mut c.children[..])
                .unwrap_or(&mut [])
        } else {
            &mut group.children[..]
        };
        for btn in buttons {
            let child_rect = btn
                .children
                .iter()
                .find(|ch| ch.name == "On" || ch.name == "Off")
                .map(|ch| ch.canvas_rect);
            if let Some(cr) = child_rect {
                btn.canvas_rect = cr;
                if btn.canvas_render_rect.is_some() {
                    btn.canvas_render_rect = Some(cr);
                }
                if let Some(sd) = btn.size_delta.as_mut() {
                    *sd = [cr[2], cr[3]];
                }
            }
            btn.is_interactive = true;
            btn.widget_kind = Some("Button".to_owned());
            for ch in &mut btn.children {
                if ch.name.contains("red") || ch.name.contains("Red") || ch.name.starts_with("m_") {
                    ch.active_self = false;
                }
            }
        }
    }
}

pub(super) fn spawn_native_store(
    root: &mut ChildSpawnerCommands,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/StorePanel.json") else {
        return;
    };
    let cat = StoreCategory::from_page(ui_state.native_panel_page);
    let fallback_mgr = StoreMgr::default();
    let mgr = ctx.store_mgr.as_deref().unwrap_or(&fallback_mgr);
    let items = mgr.store_items_for_category(cat, &ctx.configs, &ctx.profile);
    let (specs, columns, cell_size, cell_art) = match prepare_store_rows(&mut doc, items.len()) {
        Ok(rows) => rows,
        Err(error) => {
            warn!("Native StorePanel binding: {error}");
            return;
        }
    };
    // Keep Goods viewport, category bar, detail card, left sub-tab groups, and spray board spawned so sync_native_store can toggle them live without rebuilding.
    for slot in [
        1, 5, 9, 22, 30, 50, 60, 99, 103, 157, 182, 196,
    ] {
        if let Some(reference) = root_slot_ref(&doc, slot) {
            set_doc_active(&mut doc.root, reference, true);
        }
    }
    for slot in [
        2, 6, 17, 18, 24, 28, 31, 33, 45, 77, 94, 108, 155, 193, 227,
    ] {
        if let Some(reference) = root_slot_ref(&doc, slot) {
            set_doc_active(&mut doc.root, reference, false);
        }
    }
    // Relabel any leaked Chinese placeholders and isolate active StorePanel views cleanly.
    lobby_services::sanitize_and_localize_tree(&mut doc.root, &ctx.l10n);
    prepare_left_subtab_hitboxes(&mut doc.root);
    for hide in [
        "scp_action",
        "scp_others",
        "scp_suit",
        "m_attribute",
        "m_fashionTrialInfo",
        "m_suitLable",
        "txt_jishu",
        "txt_swim_tip",
        "m_actionTop",
        "txt_tryonTips",
        "m_redgun",
        "m_redrole",
        "m_redarmor",
        "m_redswimsuit",
        "m_redbuild",
        "m_redaction",
        "m_redcustom",
    ] {
        lobby_services::set_node_active_all(&mut doc.root, hide, false);
    }

    // Restore 1:1 Unity Armory Room background (`com_zs_3.png`, key `ui_91_-8550569585031093618`)
    // on `m_weapon_tex` (child 0 of `GameObject`, directly behind `m_model_show` and `Page`).
    if let Some(bg_node) = find_panel_node_mut(&mut doc.root, "m_weapon_tex") {
        let full = [0.0, 0.0, 1920.0, 1080.0];
        bg_node.active_self = true;
        bg_node.graphic_enabled = true;
        bg_node.canvas_rect = full;
        bg_node.canvas_render_rect = Some(full);
        if let Some(sd) = bg_node.size_delta.as_mut() {
            *sd = [1920.0, 1080.0];
        }
        bg_node.graphic = Some(UiPanelGraphicDto::RawImage {
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
            texture_key: Some("ui_91_-8550569585031093618".to_owned()),
            missing_texture: false,
            raw_name: Some("com_zs_3".to_owned()),
        });
    }

    // Make `Image_jiantou` (`>>` top tab scroll arrow at x=775) interactive so clicking it scrolls tabs 5..8 into view.
    if let Some(arrow) = find_panel_node_mut(&mut doc.root, "Image_jiantou") {
        arrow.is_interactive = true;
        arrow.widget_kind = Some("Button".to_owned());
        let rect = [768.0, 12.0, 44.0, 50.0];
        arrow.canvas_rect = rect;
        arrow.canvas_render_rect = Some(rect);
    }

    // Align bottom checkboxes (`btn_showFashion`, `btn_showArmor`, `btn_hideBag`, `m_showInhand`) on a single crisp line.
    for (bname, dx) in [
        ("btn_showFashion", 0.0_f32),
        ("btn_showArmor", 45.0),
        ("btn_hideBag", 90.0),
        ("m_showInhand", 0.0),
    ] {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, bname) {
            if dx != 0.0 {
                lobby_services::shift_node_subtree(btn, dx, 0.0);
            }
            btn.is_interactive = true;
            btn.widget_kind = Some("Button".to_owned());
            if let Some(txt) = find_panel_node_mut(btn, "Text (4)") {
                txt.canvas_rect[1] = 1020.0;
                txt.canvas_rect[2] = 275.0;
                txt.canvas_rect[3] = 40.0;
                if let Some(rr) = txt.canvas_render_rect.as_mut() {
                    rr[1] = 1020.0;
                    rr[2] = 275.0;
                    rr[3] = 40.0;
                }
                if let Some(sd) = txt.size_delta.as_mut() {
                    *sd = [275.0, 40.0];
                }
            }
        }
    }

    if let Some(hero) = find_panel_node_mut(&mut doc.root, "m_Hero_tex") {
        // Match LobbyHeroPortraitRt 1:1 aspect ratio so the 3D hero/vehicle/weapon is never stretched.
        let framed = [775.0, 88.0, 740.0, 740.0];
        hero.canvas_rect = framed;
        if hero.canvas_render_rect.is_some() {
            hero.canvas_render_rect = Some(framed);
        }
        if let Some(sd) = hero.size_delta.as_mut() {
            *sd = [framed[2], framed[3]];
        }
    }
    if let Some(goodsinfo) = find_panel_node_mut(&mut doc.root, "m_goodsinfo")
        && let Some(miaos) = find_panel_node_mut(goodsinfo, "miaos")
    {
        lobby_services::shift_node_subtree(miaos, 680.0, -220.0);
    }

    let mut render_targets = HashMap::new();
    if let Some(ref rt) = ctx.hero_rt {
        render_targets.insert("m_Hero_tex".to_owned(), rt.0.clone());
        render_targets.insert("m_hero_tex".to_owned(), rt.0.clone());
    }
    let options = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: compute_panel_canvas_metrics(&doc, win_size, true).scale,
        localize_text: true,
        preview_mode: false,
        hide_offscreen_nodes: true,
        passthrough_nodes: HashSet::from([
            "m_weapon_tex".to_owned(),
            "m_Hero_tex".to_owned(),
            "m_hero_tex".to_owned(),
            "m_model_show".to_owned(),
        ]),
        render_targets,
        ..default()
    };
    let bound = spawn_retained_panel_into(
        root,
        &doc,
        &ctx.asset_server,
        Some(&ctx.l10n),
        font,
        &options,
    );
    let mut bindings = NativeLobbyBindings::new(&bound);
    bindings.bind_root_slot(&bound, 7, LobbyAction::SwitchTab(LobbyTab::Overview));
    bindings.bind_root_slot(&bound, 13, LobbyAction::UseStoreItem);
    bindings.bind_root_slot(&bound, 14, LobbyAction::StoreSellSelected);
    bindings.bind_root_slot(&bound, 15, LobbyAction::StoreDismantleSelected);
    bindings.bind_root_slot(&bound, 73, LobbyAction::CloseStoreDescription);
    bindings.bind_root_slot(&bound, 8, LobbyAction::SwitchTab(LobbyTab::Establish));
    bindings.bind_root_slot(&bound, 85, LobbyAction::OpenNativePanel(NativeLobbyPanel::Shop));
    bindings.bind_all(&bound, "Image_jiantou", LobbyAction::ToggleStoreTopTabScroll);
    for curr_slot in [87, 89, 91] {
        bindings.bind_root_slot(
            &bound,
            curr_slot,
            LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
        );
    }
    bindings.bind_root_slot(&bound, 67, LobbyAction::ToggleStoreOption(0));
    bindings.bind_root_slot(&bound, 68, LobbyAction::ToggleStoreOption(1));
    bindings.bind_root_slot(&bound, 192, LobbyAction::ToggleStoreOption(2));
    bindings.bind_root_slot(&bound, 44, LobbyAction::ToggleStoreOption(3));
    for (page, slot) in STORE_TABS {
        bindings.bind_root_slot(&bound, slot, LobbyAction::SetNativePanelPage(page));
    }
    for sub_group in [
        &FASHION_SUB_TABS[..],
        &ARMOR_SUB_TABS[..],
        &BUILD_SUB_TABS[..],
        &CUSTOM_SUB_TABS[..],
        &SWIM_SUB_TABS[..],
    ] {
        for &(sub_idx, slot) in sub_group {
            bindings.bind_root_slot(&bound, slot, LobbyAction::SetStoreSubTab(sub_idx));
        }
    }
    let mut cells = Vec::new();
    for (index, spec) in specs.into_iter().enumerate() {
        let Some(root_entity) = bound.first(&spec.name) else {
            continue;
        };
        let slots: Vec<_> = spec
            .slots
            .iter()
            .filter_map(|name| bound.first(name))
            .collect();
        if slots.len() != 24 {
            continue;
        }
        bindings.bind(
            &bound,
            root_entity,
            LobbyAction::SelectStoreCellIndex(index),
        );
        bindings.bind(
            &bound,
            slots[16],
            LobbyAction::SelectStoreCellIndex(index),
        );
        cells.push(StoreCell {
            root: root_entity,
            slots,
        });
    }
    let content_entity = panel_content_entity(&bound);
    if let Some(root_entity) = bound.by_canvas_path("") {
        root.commands().entity(root_entity).insert((
            bindings,
            NativeStorePanel {
                bound,
                content_entity,
                cells,
                columns,
                cell_size,
                cell_art,
            },
        ));
    }
}

fn panel_content_entity(bound: &BoundUiPanel) -> Option<Entity> {
    let vp = bound.game_object_slot(5)?;
    child_entity(bound, vp, "content")
}

fn localize_store_text(raw: &str, l10n: &LocalizationDb, fallback_en: Option<String>) -> String {
    let stripped = crate::ui::panel_loader::strip_rich_text_tags(l10n.tr(raw))
        .trim()
        .to_owned();
    if l10n.selected_lang_index >= 0
        && stripped.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
        && let Some(fb) = fallback_en
    {
        return fb;
    }
    stripped
}

#[allow(clippy::too_many_arguments)]
pub(in crate::ui::main_lobby) fn sync_native_store(
    panels: Query<&NativeStorePanel>,
    profile: Res<PlayerProfileSave>,
    ui_state: Res<MainLobbyUiState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    store_mgr_opt: Option<Res<StoreMgr>>,
    assets: Res<AssetServer>,
    mut nodes: Query<&mut Node>,
    mut visibility: Query<&mut Visibility>,
    mut texts: Query<&mut Text>,
    mut images: Query<&mut ImageNode>,
    mut commands: Commands,
) {
    let fallback_mgr = StoreMgr::default();
    let mgr = store_mgr_opt.as_deref().unwrap_or(&fallback_mgr);
    let cat = StoreCategory::from_page(ui_state.native_panel_page);
    let items = mgr.store_items_for_category_filtered(cat, mgr.store_sub_tab, &configs, &profile);

    for panel in &panels {
        let active =
            |slot, show, nodes: &mut Query<&mut Node>, visibility: &mut Query<&mut Visibility>| {
                if let Some(entity) = panel.bound.game_object_slot(slot) {
                    BoundUiPanel::set_entity_active(entity, show, visibility, nodes);
                }
            };
        for (page, slot) in STORE_TABS {
            if let Some(button) = panel.bound.game_object_slot(slot) {
                let is_on = page == ui_state.native_panel_page
                    || (page == 12 && ui_state.native_panel_page == 14);
                for (name, show) in [("On", is_on), ("Off", !is_on)] {
                    if let Some(entity) = child_entity(&panel.bound, button, name) {
                        BoundUiPanel::set_entity_active(entity, show, &mut visibility, &mut nodes);
                    }
                }
            }
        }
        // Slide top tab strip (`shang/RawImage/m_mask_bg/GameObject/content`) so tabs 5..8 are visible when scrolled or selected.
        let scroll_right = mgr.store_top_scroll_right
            || matches!(ui_state.native_panel_page, 8 | 9 | 11 | 12 | 13 | 14 | 2);
        if let Some(top_content) =
            panel.bound.by_canvas_path("shang/RawImage/m_mask_bg/GameObject/content")
            && let Ok(mut node) = nodes.get_mut(top_content)
        {
            node.left = if scroll_right {
                Val::Percent(-84.5)
            } else {
                Val::Percent(0.0)
            };
        }
        if let Some(swim_tab_btn) = panel.bound.game_object_slot(217) {
            let tab_label = if cat == StoreCategory::Vehicles {
                "Vehicles"
            } else {
                "Swim"
            };
            for (state_name, txt_name) in [("On", "txt_on"), ("Off", "txt_off")] {
                if let Some(state_e) = child_entity(&panel.bound, swim_tab_btn, state_name)
                    && let Some(txt_e) = child_entity(&panel.bound, state_e, txt_name)
                {
                    panel.bound.set_entity_text(txt_e, tab_label, &mut texts);
                }
            }
        }

        // Toggle active left sub-category sidebar group (`m_goods`, `m_shizhuang`, `m_armor`, `m_sheshi`, `m_dongzuo`, `m_custom`, `m_swim`).
        active(
            30,
            matches!(cat, StoreCategory::Goods | StoreCategory::Guns | StoreCategory::Melee),
            &mut nodes,
            &mut visibility,
        );
        active(60, cat == StoreCategory::Fashion, &mut nodes, &mut visibility);
        active(50, cat == StoreCategory::Armor, &mut nodes, &mut visibility);
        active(
            182,
            matches!(cat, StoreCategory::BuildSkins | StoreCategory::Facilities),
            &mut nodes,
            &mut visibility,
        );
        active(99, cat == StoreCategory::Actions, &mut nodes, &mut visibility);
        active(103, cat == StoreCategory::Custom, &mut nodes, &mut visibility);
        active(
            196,
            matches!(cat, StoreCategory::Swim | StoreCategory::Vehicles),
            &mut nodes,
            &mut visibility,
        );
        if matches!(cat, StoreCategory::Swim | StoreCategory::Vehicles) {
            let labels = if cat == StoreCategory::Vehicles {
                [
                    "All Vehicles",
                    "Off-Road",
                    "Battle Tanks",
                    "Speedboats",
                    "Helicopters",
                    "Heavy Trucks",
                ]
            } else {
                [
                    "Drysuit Suit",
                    "Drysuit",
                    "Diving Mask",
                    "Propeller",
                    "Scuba Tank",
                    "Fins",
                ]
            };
            for ((_, slot), label) in SWIM_SUB_TABS.iter().zip(labels) {
                if let Some(button) = panel.bound.game_object_slot(*slot) {
                    for (state_name, txt_name) in [("On", "txt_on"), ("Off", "txt_off")] {
                        if let Some(state_e) = child_entity(&panel.bound, button, state_name)
                            && let Some(txt_e) = child_entity(&panel.bound, state_e, txt_name)
                        {
                            panel.bound.set_entity_text(txt_e, label, &mut texts);
                        }
                    }
                }
            }
        }

        for sub_group in [
            &FASHION_SUB_TABS[..],
            &ARMOR_SUB_TABS[..],
            &BUILD_SUB_TABS[..],
            &CUSTOM_SUB_TABS[..],
            &SWIM_SUB_TABS[..],
        ] {
            for &(sub_idx, slot) in sub_group {
                if let Some(button) = panel.bound.game_object_slot(slot) {
                    for (name, show) in [
                        ("On", sub_idx == mgr.store_sub_tab),
                        ("Off", sub_idx != mgr.store_sub_tab),
                    ] {
                        if let Some(entity) = child_entity(&panel.bound, button, name) {
                            BoundUiPanel::set_entity_active(
                                entity,
                                show,
                                &mut visibility,
                                &mut nodes,
                            );
                        }
                    }
                }
            }
        }

        // Bottom checkboxes visibility & checkmarks per category (`StorePanel.cs`).
        let is_char_tab = matches!(cat, StoreCategory::Fashion | StoreCategory::Armor);
        let is_gun_tab = matches!(cat, StoreCategory::Guns | StoreCategory::Melee);
        active(67, is_char_tab, &mut nodes, &mut visibility);
        active(68, is_char_tab, &mut nodes, &mut visibility);
        active(192, cat == StoreCategory::Fashion, &mut nodes, &mut visibility);
        active(44, is_gun_tab, &mut nodes, &mut visibility);
        for (slot, checked) in [
            (67, mgr.show_fashion_in_lobby),
            (68, mgr.show_armor_in_lobby),
            (192, profile.lobby_meta.hide_backpack),
            (44, mgr.show_gun_in_hand),
        ] {
            if let Some(btn) = panel.bound.game_object_slot(slot)
                && let Some(chk) = child_entity(&panel.bound, btn, "Background/1/Checkmark")
            {
                BoundUiPanel::set_entity_active(chk, checked, &mut visibility, &mut nodes);
            }
        }

        for (slot, value) in [
            (86, profile.diamond),
            (88, profile.coupons),
            (90, profile.gold),
        ] {
            if let Some(entity) = panel.bound.game_object_slot(slot) {
                panel
                    .bound
                    .set_entity_text(entity, &value.to_string(), &mut texts);
            }
        }
        // Keep unified Goods grid visible across all tabs.
        active(5, true, &mut nodes, &mut visibility);
        active(31, items.is_empty(), &mut nodes, &mut visibility);
        if let Some(content_e) = panel.content_entity
            && let Ok(mut content_node) = nodes.get_mut(content_e)
        {
            let rows = items.len().max(1).div_ceil(panel.columns.max(1));
            let content_h = (rows as f32 * panel.cell_size[1]).max(842.0);
            content_node.height = Val::Px(content_h);
        }

        let effective_selected = ui_state
            .store_selected_instance
            .filter(|id| items.iter().any(|it| it.instance_id == *id))
            .or_else(|| items.first().map(|it| it.instance_id));

        for (index, cell) in panel.cells.iter().enumerate() {
            let item = items.get(index);
            BoundUiPanel::set_entity_active(
                cell.root,
                item.is_some(),
                &mut visibility,
                &mut nodes,
            );
            if let Ok(mut node) = nodes.get_mut(cell.root) {
                node.left = Val::Px((index % panel.columns) as f32 * panel.cell_size[0]);
                node.top = Val::Px((index / panel.columns) as f32 * panel.cell_size[1]);
                node.width = Val::Px(panel.cell_art[0]);
                node.height = Val::Px(panel.cell_art[1]);
            }
            for slot in 0..cell.slots.len() {
                if [0, 5, 16].contains(&slot) {
                    continue;
                }
                let show = match slot {
                    3 => item.is_some_and(|it| Some(it.instance_id) == effective_selected),
                    7 => item.is_some(),
                    9 => item.is_some_and(|it| it.equipped),
                    _ => false,
                };
                BoundUiPanel::set_entity_active(
                    cell.slots[slot],
                    show,
                    &mut visibility,
                    &mut nodes,
                );
            }
            BoundUiPanel::set_entity_active(
                cell.slots[0],
                item.is_some(),
                &mut visibility,
                &mut nodes,
            );
            panel.bound.set_entity_text(
                cell.slots[5],
                &item
                    .map(|it| format!("x{}", it.count))
                    .unwrap_or_default(),
                &mut texts,
            );
            if let Some(it) = item
                && let Some(ref icon_path) = it.icon_path
                && let Ok(mut image) = images.get_mut(cell.slots[0])
            {
                image.image = assets.load(icon_path.clone());
                image.color = Color::WHITE;
                commands
                    .entity(cell.slots[0])
                    .insert_if_new(crate::ui::panel_loader::AspectFitIcon::default());
            }
        }

        let selected =
            effective_selected.and_then(|id| items.iter().find(|it| it.instance_id == id));
        let show_spray = selected.is_some_and(|it| it.is_spray_board);
        active(22, show_spray, &mut nodes, &mut visibility);
        if show_spray
            && let Some(sel) = selected
            && let Some(ref icon_path) = sel.icon_path
            && let Some(spray_img_e) = panel.bound.game_object_slot(23)
            && let Ok(mut img) = images.get_mut(spray_img_e)
        {
            img.image = assets.load(icon_path.clone());
            img.color = Color::WHITE;
            commands
                .entity(spray_img_e)
                .insert_if_new(crate::ui::panel_loader::AspectFitIcon::default());
        }

        active(9, selected.is_some(), &mut nodes, &mut visibility);
        active(13, selected.is_some(), &mut nodes, &mut visibility);
        active(14, false, &mut nodes, &mut visibility);
        active(
            15,
            selected.is_some_and(|it| it.instance_id > 0),
            &mut nodes,
            &mut visibility,
        );
        for (slot, value) in [
            (
                10,
                selected
                    .map(|it| {
                        let title = localize_store_text(
                            &it.name,
                            &l10n,
                            Some(format!("{} #{}", cat.label(), it.item_id)),
                        );
                        format!("{title} [{}]", cat.label())
                    })
                    .unwrap_or_default(),
            ),
            (
                11,
                selected
                    .map(|it| {
                        localize_store_text(
                            &it.desc,
                            &l10n,
                            Some(format!("{} Catalog Item #{}", cat.label(), it.item_id)),
                        )
                    })
                    .unwrap_or_default(),
            ),
            (12, String::new()),
            (
                16,
                selected
                    .map(|it| format!("Owned: {}", it.count))
                    .unwrap_or_default(),
            ),
            (
                84,
                selected.map(|it| it.count.to_string()).unwrap_or_default(),
            ),
            (
                93,
                selected
                    .map(|it| {
                        if it.equipped {
                            "Equipped".to_owned()
                        } else {
                            "Equip / Use".to_owned()
                        }
                    })
                    .unwrap_or_else(|| "Equip / Use".to_owned()),
            ),
        ] {
            if let Some(entity) = panel.bound.game_object_slot(slot) {
                panel.bound.set_entity_text(entity, &value, &mut texts);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_store_populates_all_eleven_tabs_with_real_icons() {
        let configs = crate::config::load_small_configs_for_tests();
        let mgr = StoreMgr::default();
        let profile = PlayerProfileSave::default();
        for (page, _slot) in STORE_TABS {
            let cat = StoreCategory::from_page(page);
            let items = mgr.store_items_for_category(cat, &configs, &profile);
            assert!(
                !items.is_empty(),
                "StorePanel tab page={page} ({cat:?}) must not be empty"
            );
            assert!(
                items
                    .iter()
                    .any(|it| it.icon_path.as_ref().is_some_and(|p| p.starts_with("ui/"))),
                "StorePanel tab page={page} ({cat:?}) must resolve real UI icons"
            );
        }
    }

    #[test]
    fn native_store_vehicles_guns_and_builds_resolve_3d_glb_models_and_armor_has_preview() {
        let configs = crate::config::load_small_configs_for_tests();
        let mgr = StoreMgr::default();
        let profile = PlayerProfileSave::default();
        for cat in [
            StoreCategory::Vehicles,
            StoreCategory::Guns,
            StoreCategory::Melee,
            StoreCategory::BuildSkins,
            StoreCategory::Facilities,
        ] {
            let items = mgr.store_items_for_category(cat, &configs, &profile);
            assert!(
                items
                    .iter()
                    .all(|it| it.model_glb.as_ref().is_some_and(|g| g.starts_with("models/"))),
                "Category {cat:?} items must resolve to 3D models/*.glb"
            );
        }
        for cat in [StoreCategory::Fashion, StoreCategory::Armor] {
            let items = mgr.store_items_for_category(cat, &configs, &profile);
            assert!(
                items.iter().all(|it| it.char_preview.is_some()),
                "Category {cat:?} items must carry CharacterEquipPreview"
            );
        }
    }
}
