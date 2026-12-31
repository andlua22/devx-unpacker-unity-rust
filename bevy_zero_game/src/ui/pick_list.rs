//! `PickPanel`: what lies in the drop beside the player. A click takes a row; the X folds the
//! list into its "Pick" button. On the keys [designed], the interact key takes the marked row,
//! held it takes all, and the wheel moves the mark.

use std::collections::HashSet;

use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::prelude::*;

use super::panel_loader::{
    AspectFitIcon, BoundUiClick, UiAssetRefDto, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, find_panel_node_mut, load_ui_panel_doc, shift_node_subtree,
    spawn_retained_panel_into,
};
use super::retained_cells::clone_cell;
use crate::config::{GameConfigs, LocalizationDb, resolve_assets_root};
use crate::net::protocol::ContainerKind;
use crate::net::transport::NetClientState;
use crate::survival::SurvivalSessionState;

const PANEL: &str = "PickPanel";
/// The rows the prefab's list has room for.
const ROWS: usize = 4;
const ROW_STEP: f32 = 71.0;
/// How often the server is asked what lies in the drop, as others take from it too.
const ASK_SECS: f32 = 0.5;

#[derive(Component)]
pub(crate) struct PickView {
    folded: Option<Entity>,
    open: Option<Entity>,
    rows: Vec<PickRow>,
}

struct PickRow {
    root_name: String,
    root: Entity,
    mark: Entity,
    name: Entity,
    num: Entity,
    icon: Entity,
}

/// The first row shown, so that the marked one is among them.
fn first_row(highlight: usize) -> usize {
    highlight.saturating_sub(ROWS - 1)
}

fn child_ref(node: &UiPanelNodeDto, name: &str) -> Option<UiAssetRefDto> {
    node.children.iter().find(|child| child.name == name)?.go_ref
}

/// Four rows of the prefab's one, and the bound names of each: (root, mark, name, count, icon).
fn prepare(doc: &mut UiPanelDoc) -> Option<Vec<[String; 5]>> {
    let content = find_panel_node_mut(&mut doc.root, "content")?;
    let mut template = content.children.first()?.clone();
    // Marks of an item's state, none of which the list knows. A clone shows every node, so
    // they are cut out.
    template.children.retain(|child| {
        !["Image (1)", "xiuli", "m_armor_value", "m_novice_effect", "jiaobiao"].contains(&child.name.as_str())
    });
    // The prefab fades the mark in by a tween it does not export.
    if let Some(mark) = find_panel_node_mut(&mut template, "m_hl_bg")
        && let Some(UiPanelGraphicDto::Image { color, .. }) = &mut mark.graphic
    {
        // [designed] Faint enough that the white count stays readable over it.
        color[3] = 0.35;
    }
    template.is_interactive = true;
    let targets = [
        template.go_ref?,
        child_ref(&template, "m_hl_bg")?,
        child_ref(&template, "txt_name")?,
        child_ref(&template, "txt_num")?,
        child_ref(&template, "m_icon")?,
    ];
    let mut bound = Vec::with_capacity(ROWS);
    content.children.clear();
    for row in 0..ROWS {
        let mut source = template.clone();
        shift_node_subtree(&mut source, 0.0, row as f32 * ROW_STEP);
        let (cell, spec) = clone_cell(&source, &targets, format!("pick_row{row}")).ok()?;
        content.children.push(cell);
        bound.push(<[String; 5]>::try_from(spec.slots).ok()?);
    }
    Some(bound)
}

/// Puts the panel, hidden, into the HUD.
pub(crate) fn spawn(
    hud: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    font: &bevy::text::FontSource,
    window: Vec2,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/PickPanel.json") else {
        return;
    };
    let Some(names) = prepare(&mut doc) else {
        warn!("PickPanel: the list of the prefab was not found");
        return;
    };
    let metrics = compute_panel_canvas_metrics(&doc, window, true);
    let clickable: HashSet<String> = names
        .iter()
        .map(|row| row[0].clone())
        .chain(["btn_close".to_owned(), "btn_pic".to_owned()])
        .collect();
    let options = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(window),
        fit_scale: metrics.scale,
        localize_text: true,
        interactive_whitelist: Some(clickable),
        ..default()
    };
    let mut view = PickView { folded: None, open: None, rows: Vec::new() };
    let mut layer = hud.spawn((
        Name::new(PANEL),
        Pickable::IGNORE,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(metrics.frame_size.x),
            height: Val::Px(metrics.frame_size.y),
            ..default()
        },
    ));
    layer.with_children(|frame| {
        let bound = spawn_retained_panel_into(frame, &doc, asset_server, Some(l10n), font, &options);
        view.folded = bound.first("btn_pic");
        view.open = bound.first("m_panel");
        for [root, mark, name, num, icon] in names {
            let (Some(at), Some(mark), Some(name), Some(num), Some(icon)) = (
                bound.first(&root),
                bound.first(&mark),
                bound.first_text(&name),
                bound.first_text(&num),
                bound.first(&icon),
            ) else {
                warn!("PickPanel: a row was not spawned");
                continue;
            };
            view.rows.push(PickRow { root_name: root, root: at, mark, name, num, icon });
        }
    });
    layer.insert(view);
}

/// Asks what the drop in reach holds, shows it, and takes what is clicked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update(
    mut commands: Commands,
    time: Res<Time>,
    asset_server: Res<AssetServer>,
    configs: Option<Res<GameConfigs>>,
    l10n: Res<LocalizationDb>,
    scroll: Option<Res<AccumulatedMouseScroll>>,
    mut client: ResMut<NetClientState>,
    mut survival: ResMut<SurvivalSessionState>,
    mut clicks: MessageReader<BoundUiClick>,
    mut ask_in: Local<f32>,
    views: Query<(Entity, &PickView)>,
    mut shown: Query<&mut Visibility>,
    mut texts: Query<&mut Text>,
) {
    let target = survival
        .aimed_loot_drop_id
        // A locked crate is not asked, as each answer would be a notice.
        .filter(|id| client.loot_drops.get(id).is_some_and(|drop| drop.unlock_secs <= 0.0))
        .map(|id| (ContainerKind::Drop, id))
        // The server answers for a sleeper only when his bag is open.
        .or_else(|| survival.aimed_body_id.map(|id| (ContainerKind::Body, id)))
        .filter(|_| !survival.screen_blocks_input() && survival.driving_vehicle_id == 0);
    if target != survival.pick.drop {
        survival.pick = crate::survival::PickList { drop: target, ..default() };
        *ask_in = 0.0;
    }
    if let Some(from) = target {
        *ask_in -= time.delta_secs();
        if *ask_in <= 0.0 {
            *ask_in = ASK_SECS;
            client.send_open(from);
        }
    }
    let rows: Vec<(i32, i32)> = match &client.container {
        Some((open, rows)) if target.is_some_and(|(kind, id)| (kind, u32::from(id)) == *open) => {
            rows.iter().map(|row| (row.item_id, row.amount)).collect()
        }
        _ => Vec::new(),
    };
    let pick = &mut survival.pick;
    pick.rows = rows;
    pick.highlight = pick.highlight.min(pick.rows.len().saturating_sub(1));
    let wheel = scroll.map_or(0.0, |scroll| scroll.delta.y);
    if pick.open() && wheel != 0.0 {
        // The wheel turned toward the player goes down the list.
        let next = pick.highlight as isize - wheel.signum() as isize;
        pick.highlight = next.clamp(0, pick.rows.len() as isize - 1) as usize;
    }

    let Ok((layer, view)) = views.single() else {
        clicks.clear();
        return;
    };
    let first = first_row(pick.highlight);
    for click in clicks.read() {
        if click.panel_name != PANEL {
            continue;
        }
        match click.node_name.as_str() {
            "btn_close" => pick.collapsed = true,
            "btn_pic" => pick.collapsed = false,
            name => {
                let row = view.rows.iter().position(|row| row.root_name == name);
                if let Some(row) = row
                    && let Some(drop) = pick.drop
                    && let Some(&(item_id, amount)) = pick.rows.get(first + row)
                {
                    pick.highlight = first + row;
                    client.send_take_row(drop, item_id, amount);
                }
            }
        }
    }

    let mut show = |entity: Entity, visible: bool| {
        if let Ok(mut visibility) = shown.get_mut(entity) {
            visibility.set_if_neq(if visible { Visibility::Inherited } else { Visibility::Hidden });
        }
    };
    show(layer, !pick.rows.is_empty());
    if let Some(folded) = view.folded {
        show(folded, pick.collapsed);
    }
    if let Some(open) = view.open {
        show(open, !pick.collapsed);
    }
    let Some(configs) = configs else {
        return;
    };
    for (index, row) in view.rows.iter().enumerate() {
        let Some(&(item_id, amount)) = pick.rows.get(first + index) else {
            show(row.root, false);
            continue;
        };
        show(row.root, true);
        show(row.mark, first + index == pick.highlight);
        let item = configs.item_cfgs.iter().find(|item| item.id == item_id);
        let label = item.map_or_else(|| format!("#{item_id}"), |item| l10n.tr(&item.name).to_string());
        // `cfg.Strings` 281, "×{0}".
        let count = configs.get_string(&l10n, 281, &[&amount.to_string()]);
        let mut fresh = false;
        for (entity, words) in [(row.name, label), (row.num, count)] {
            if let Ok(mut text) = texts.get_mut(entity)
                && text.0 != words
            {
                text.0 = words;
                fresh = true;
            }
        }
        // The icon changes with the words.
        if fresh
            && let Some(path) = item.and_then(|item| {
                configs.resolve_inventory_icon(item, &resolve_assets_root(), &default())
            })
        {
            commands.entity(row.icon).insert((ImageNode::new(asset_server.load(path)), AspectFitIcon::default()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prefab_gives_four_rows_with_their_own_names() {
        let mut doc = load_ui_panel_doc("ui_panels/PickPanel.json").unwrap();
        let rows = prepare(&mut doc).unwrap();
        assert_eq!(rows.len(), ROWS);
        let names: HashSet<&String> = rows.iter().flatten().collect();
        assert_eq!(names.len(), ROWS * 5);
        assert_eq!((first_row(0), first_row(3), first_row(4), first_row(9)), (0, 0, 1, 6));
    }
}
