//! `DeathPanel`: a dead player reads how he died and what he lost, and chooses where to come
//! back. The tree is the original's; who is hidden in it, and the scrim under it, is [designed].

use bevy::ecs::system::SystemParam;
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontSource;

use crate::audio_mgr::AudioManager;
use crate::config::{GameConfigs, LocalizationDb};
use crate::net::protocol::{
    KILLER_BLAST, KILLER_DROWNED, KILLER_FALL, KILLER_MONSTER, KILLER_PARCHED, KILLER_PLAYER, KILLER_SELF,
    KILLER_STARVED, KILLER_WRECK, NetDeathInfo, NetRespawnPoint, OP_REBIRTH,
};
use crate::net::transport::NetClientState;
use crate::ported::runtime::{Modal, Modals};
use crate::states::AppState;
use crate::survival::SurvivalSessionState;
use crate::ui::battle_map::BattleMapState;
use crate::ui::death_map::{self, DeathMap};
use crate::world_physics::BuildPieceKind;
use crate::ui::widgets::ItemIcons;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, find_panel_node_mut, load_ui_panel_doc, spawn_retained_panel_into,
};

pub(super) const PANEL: &str = "DeathPanel";
/// `cfg.SoundCfg` 531, `ui_die`.
const SOUND_DIE: i32 = 531;
/// The lost items stand four across, at the pitch of `scp_loss`; [designed] to fit its width.
const LOSS_COLUMNS: usize = 4;
const LOSS_PITCH: Vec2 = Vec2::new(107.5, 108.0);
/// The height of a row of `scp_rebirth`.
const POINT_PITCH: f32 = 71.1;

pub struct DeathPanelPlugin;

impl Plugin for DeathPanelPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, show_death_panel.run_if(in_state(AppState::InGame)))
            .add_systems(OnExit(AppState::InGame), close_death_panel);
    }
}

/// What the panel on the screen was built from, and what is chosen on it.
#[derive(Component)]
struct DeathView {
    shown: NetDeathInfo,
    /// The bag or bed that is checked, or 0 for a random place.
    chosen: u32,
}

/// The death without its clocks: only a change of this draws the panel anew.
fn layout_of(info: &NetDeathInfo) -> NetDeathInfo {
    let mut layout = info.clone();
    for point in &mut layout.respawns {
        point.ready_secs = 0;
    }
    layout
}

/// The first point that is ready, else a random place.
fn first_ready(points: &[NetRespawnPoint]) -> u32 {
    points.iter().find(|point| point.ready_secs == 0).map_or(0, |point| point.structure_id)
}

/// The toggle of the row of point `index`.
pub(super) fn toggle(index: usize) -> String {
    format!("ckb_select_{index}")
}

/// What the dead player reads first: `cfg.Strings` by the cause.
fn death_sentence(info: &NetDeathInfo, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let string = |id: i32, args: &[&str]| configs.get_string(l10n, id, args);
    let killer = info.killer_name.as_str();
    match info.killer_kind {
        KILLER_PLAYER if info.weapon_item == 0 => string(224, &[killer]),
        KILLER_PLAYER => {
            let weapon = crate::builder_manager::item_name(info.weapon_item, configs, l10n);
            string(1442, &[killer, &weapon])
        }
        KILLER_BLAST => string(287, &[killer]),
        KILLER_MONSTER => string(321, &[l10n.tr(killer)]),
        KILLER_SELF => string(222, &[]),
        KILLER_FALL => string(223, &[]),
        KILLER_DROWNED => string(225, &[]),
        KILLER_STARVED => string(295, &[]),
        KILLER_PARCHED => string(983, &[]),
        KILLER_WRECK => string(593, &[]),
        _ => string(288, &[]),
    }
}

fn hide(root: &mut UiPanelNodeDto, name: &str) {
    if let Some(node) = find_panel_node_mut(root, name) {
        node.active_self = false;
    }
}

fn set_words(root: &mut UiPanelNodeDto, name: &str, words: &str) {
    if let Some(node) = find_panel_node_mut(root, name)
        && let Some(UiPanelGraphicDto::Text { text, .. }) = &mut node.graphic
    {
        words.clone_into(text);
    }
}

/// Moves a node and all in it `by` canvas units, right and down.
fn shift(node: &mut UiPanelNodeDto, by: Vec2) {
    fn canvas(node: &mut UiPanelNodeDto, by: Vec2) {
        node.canvas_rect[0] += by.x;
        node.canvas_rect[1] += by.y;
        if let Some(rect) = node.canvas_render_rect.as_mut() {
            rect[0] += by.x;
            rect[1] += by.y;
        }
        for child in &mut node.children {
            canvas(child, by);
        }
    }
    node.anchored_position[0] += by.x;
    node.anchored_position[1] -= by.y;
    node.local_rect[0] += by.x;
    node.local_rect[1] += by.y;
    canvas(node, by);
}

/// Makes a list's content tall enough for its rows, so that it scrolls. Its pivot is the top.
fn stretch(content: &mut UiPanelNodeDto, height: f32) {
    let extra = height - content.canvas_rect[3];
    if extra <= 0.0 {
        return;
    }
    content.local_rect[3] += extra;
    content.canvas_rect[3] += extra;
    if let Some(rect) = content.canvas_render_rect.as_mut() {
        rect[3] += extra;
    }
    if let Some(size) = content.size_delta.as_mut() {
        size[1] += extra;
    }
}

/// The content of the list `scroll` and the row it holds as a template, taken out.
fn list<'a>(root: &'a mut UiPanelNodeDto, scroll: &str) -> Option<(&'a mut UiPanelNodeDto, UiPanelNodeDto)> {
    let content = find_panel_node_mut(find_panel_node_mut(root, scroll)?, "content")?;
    let template = content.children.pop()?;
    Some((content, template))
}

fn rename(root: &mut UiPanelNodeDto, from: &str, to: String) {
    if let Some(node) = find_panel_node_mut(root, from) {
        node.name = to;
    }
}

/// Dresses the exported tree for one death.
fn prepare(doc: &mut UiPanelDoc, info: &NetDeathInfo, configs: &GameConfigs, l10n: &LocalizationDb) {
    let root = &mut doc.root;
    // Not drawn: the queue window, a second tab and button that are off the screen, the report
    // of a player, and the close button the original hides too.
    for name in ["m_QueueUp", "btn_rebirth_tab", "btn_rebirth_rander", "btn_report", "btn_close"] {
        hide(root, name);
    }
    // The map is drawn by `death_map` into an empty window.
    if let Some(map) = find_panel_node_mut(root, "m_map_scroll") {
        map.children.clear();
        map.widget_kind = None;
    }
    set_words(root, "txt_dead_desc", &death_sentence(info, configs, l10n));
    if matches!(info.killer_kind, KILLER_PLAYER | KILLER_BLAST) {
        set_words(root, "txt_name", &info.killer_name);
        // The battle server knows no level.
        hide(root, "txt_level");
    } else {
        hide(root, "m_killed_player");
    }
    if let Some((content, mut template)) = list(root, "scp_loss") {
        hide(&mut template, "xiuli");
        hide(&mut template, "Image");
        for (index, row) in info.lost.iter().enumerate() {
            let mut cell = template.clone();
            cell.name = format!("loss_{index}");
            set_words(&mut cell, "txt_num", &row.amount.to_string());
            rename(&mut cell, "m_icon", format!("loss_icon_{index}"));
            let at = Vec2::new((index % LOSS_COLUMNS) as f32, (index / LOSS_COLUMNS) as f32);
            shift(&mut cell, at * LOSS_PITCH);
            content.children.push(cell);
        }
        stretch(content, info.lost.len().div_ceil(LOSS_COLUMNS) as f32 * LOSS_PITCH.y);
    }
    if let Some((content, template)) = list(root, "scp_rebirth") {
        for (index, point) in info.respawns.iter().enumerate() {
            let mut row = template.clone();
            row.name = format!("point_{index}");
            // Deleting a point is not ported yet.
            for name in ["m_random_root", "m_mecha", "btn_delete"] {
                hide(&mut row, name);
            }
            // A bag's or a bed's part has the number of its item.
            let bed = crate::sim::ids::part_from_id(point.part_id).is_some_and(|(kind, _)| kind == BuildPieceKind::Bed);
            hide(&mut row, if bed { "m_sleeping_bag" } else { "m_bed" });
            set_words(&mut row, "txt_name", &crate::builder_manager::item_name(point.part_id, configs, l10n));
            rename(&mut row, "ckb_select", toggle(index));
            rename(&mut row, "Background", format!("box_{index}"));
            rename(&mut row, "Checkmark", format!("check_{index}"));
            rename(&mut row, "m_time", format!("time_{index}"));
            rename(&mut row, "txt_time", format!("secs_{index}"));
            shift(&mut row, Vec2::new(0.0, index as f32 * POINT_PITCH));
            content.children.push(row);
        }
        let mut random = template;
        hide(&mut random, "m_rebirth_pos");
        shift(&mut random, Vec2::new(0.0, info.respawns.len() as f32 * POINT_PITCH));
        content.children.push(random);
        stretch(content, (info.respawns.len() + 1) as f32 * POINT_PITCH);
    }
}

/// The parts of the panel that change while it is open.
#[derive(SystemParam)]
struct Parts<'w, 's> {
    views: Views<'w, 's>,
    maps: Query<'w, 's, (&'static mut DeathMap, &'static mut death_map::View, &'static Hovered, &'static ComputedNode)>,
    images: Query<'w, 's, &'static mut ImageNode>,
    shown: Query<'w, 's, &'static mut Visibility>,
    nodes: Query<'w, 's, &'static mut Node>,
    texts: Query<'w, 's, &'static mut Text>,
}

type Views<'w, 's> = Query<'w, 's, (Entity, &'static mut DeathView, Option<&'static BoundUiPanel>)>;

/// What the panel is drawn and heard with.
#[derive(SystemParam)]
struct Looks<'w, 's> {
    map: Res<'w, BattleMapState>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    windows: Query<'w, 's, &'static Window>,
    audio: Option<ResMut<'w, AudioManager>>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    assets: Res<'w, AssetServer>,
    items: ResMut<'w, ItemIcons>,
}

fn spawn(
    commands: &mut Commands,
    info: &NetDeathInfo,
    chosen: u32,
    looks: &mut Looks,
    window: Vec2,
    map_view: death_map::View,
) {
    let mut doc = match load_ui_panel_doc("ui_panels/DeathPanel.json") {
        Ok(doc) => doc,
        Err(error) => {
            warn!("{error}");
            return;
        }
    };
    prepare(&mut doc, info, &looks.configs, &looks.l10n);
    let metrics = compute_panel_canvas_metrics(&doc, window, true);
    let options = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(window),
        fit_scale: metrics.scale,
        localize_text: true,
        interactive_whitelist: Some(
            ["btn_rebirth", "ckb_select_random", "btn_up", "btn_down"]
                .map(str::to_owned)
                .into_iter()
                .chain((0..info.respawns.len()).map(toggle))
                .collect(),
        ),
        ..default()
    };
    let scrim = commands
        .spawn((
            Name::new(PANEL),
            DeathView { shown: layout_of(info), chosen },
            DespawnOnExit(AppState::InGame),
            // Over the HUD, under the ported panels.
            GlobalZIndex(40),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.07, 0.07, 0.08)),
        ))
        .id();
    commands.entity(scrim).with_children(|parent| {
        parent
            .spawn((
                Pickable::IGNORE,
                Node { width: Val::Px(metrics.frame_size.x), height: Val::Px(metrics.frame_size.y), ..default() },
            ))
            .with_children(|frame| {
                let font = FontSource::sans_serif();
                let bound =
                    spawn_retained_panel_into(frame, &doc, &looks.assets, Some(&looks.l10n), &font, &options);
                let mut commands = frame.commands();
                for (index, row) in info.lost.iter().enumerate() {
                    if let Some(entity) = bound.first(&format!("loss_icon_{index}"))
                        && let Some(path) = looks.items.path(&looks.configs, row.item_id)
                    {
                        commands.entity(entity).insert(ImageNode::new(looks.assets.load(path)));
                    }
                }
                death_map::spawn(&mut commands, &bound, info, &looks.map, &looks.assets, metrics.scale, map_view);
                commands.entity(scrim).insert(bound);
            });
    });
}

fn close_death_panel(mut commands: Commands, views: Query<Entity, With<DeathView>>, mut modals: ResMut<Modals>) {
    for view in &views {
        commands.entity(view).despawn();
    }
    modals.close(PANEL);
}

fn show_death_panel(
    mut commands: Commands,
    mut client: ResMut<NetClientState>,
    survival: Res<SurvivalSessionState>,
    mut looks: Looks,
    mut modals: ResMut<Modals>,
    mut clicks: MessageReader<BoundUiClick>,
    mut parts: Parts,
) {
    let clicked: Vec<String> =
        clicks.read().filter(|click| click.panel_name == PANEL).map(|click| click.node_name.clone()).collect();
    let mut view = parts.views.iter_mut().next();
    if survival.dead_secs <= 0.0 {
        if let Some((view, ..)) = view {
            commands.entity(view).despawn();
            modals.close(PANEL);
            client.death = None;
        }
        return;
    }
    let Some(info) = &client.death else {
        return;
    };
    let Some((_, view, bound)) = view.as_mut().filter(|(_, view, _)| view.shown == layout_of(info)) else {
        // The choice lives on while its point does.
        let kept = view.as_ref().map(|(_, view, _)| view.chosen).filter(|&chosen| {
            chosen == 0 || info.respawns.iter().any(|point| point.structure_id == chosen)
        });
        if let Some((view, ..)) = view {
            commands.entity(view).despawn();
        } else {
            let Looks { audio, configs, .. } = &mut looks;
            if let Some(audio) = audio {
                audio.play_id(SOUND_DIE, Some(configs));
            }
            modals.open(PANEL, Modal::Held);
        }
        let window = looks.windows.iter().next().map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width(), w.height()));
        let map_view = parts.maps.iter().next().map_or_else(default, |(_, view, ..)| *view);
        let chosen = kept.unwrap_or_else(|| first_ready(&info.respawns));
        spawn(&mut commands, info, chosen, &mut looks, window, map_view);
        return;
    };
    for name in &clicked {
        if name == "btn_rebirth" {
            client.send_world_op(OP_REBIRTH, view.chosen, 0, 0, Vec3::ZERO);
            return;
        }
        if name == "ckb_select_random" {
            view.chosen = 0;
        } else if let Some((_, point)) =
            info.respawns.iter().enumerate().find(|&(index, _)| *name == toggle(index))
            && point.ready_secs == 0
        {
            view.chosen = point.structure_id;
        }
    }
    death_map::show(info, view.chosen, &clicked, &looks.scroll, &looks.assets, &mut parts.maps, &mut parts.nodes, &mut parts.images);
    let Some(bound) = bound else {
        return;
    };
    let mut set = |name: String, active: bool| bound.set_active(&name, active, &mut parts.shown, &mut parts.nodes);
    // The random row stands last, and its mark is the one that no point has renamed.
    set("Checkmark".to_owned(), view.chosen == 0);
    for (index, point) in info.respawns.iter().enumerate() {
        let ready = point.ready_secs == 0;
        set(format!("box_{index}"), ready);
        set(format!("time_{index}"), !ready);
        set(format!("check_{index}"), view.chosen == point.structure_id);
        if !ready {
            bound.set_text(&format!("secs_{index}"), &point.ready_secs.to_string(), &mut parts.texts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::NetItemRow;

    fn configs() -> GameConfigs {
        let dir = crate::config::resolve_assets_root().join("config");
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, crate::config::load_small_configs_from_dir(&dir));
        crate::config::load_item_cfgs(&mut configs);
        configs
    }

    #[test]
    fn every_cause_has_its_string() {
        let (configs, l10n) = (configs(), LocalizationDb::default());
        let mut seen = std::collections::HashSet::new();
        for killer_kind in 0..=KILLER_BLAST {
            let info = NetDeathInfo { killer_kind, killer_name: "Hunter".to_owned(), ..Default::default() };
            let words = death_sentence(&info, &configs, &l10n);
            assert!(!words.contains("String#") && !words.contains('{'), "{killer_kind}: {words}");
            let named = matches!(killer_kind, KILLER_PLAYER | KILLER_MONSTER | KILLER_BLAST);
            assert_eq!(words.contains("Hunter"), named, "{killer_kind}: {words}");
            assert!(seen.insert(words.clone()), "{killer_kind} says again: {words}");
        }
        let shot = NetDeathInfo {
            killer_kind: KILLER_PLAYER,
            killer_name: "Hunter".to_owned(),
            weapon_item: 52001,
            ..Default::default()
        };
        let words = death_sentence(&shot, &configs, &l10n);
        let weapon = crate::builder_manager::item_name(52001, &configs, &l10n);
        assert!(words.contains(&weapon) && words.contains("Hunter"), "{words}");
    }

    #[test]
    fn preselects_the_first_ready_point() {
        let point = |structure_id, ready_secs| NetRespawnPoint { structure_id, part_id: 26022, pos: [0.0; 3], ready_secs };
        assert_eq!(first_ready(&[point(3, 20), point(4, 0), point(5, 0)]), 4);
        assert_eq!(first_ready(&[point(3, 20)]), 0);
        assert_eq!(first_ready(&[]), 0);
    }

    #[test]
    fn a_row_for_every_point_and_the_random_place_last() {
        let (configs, l10n) = (configs(), LocalizationDb::default());
        let point = |structure_id, part_id| NetRespawnPoint { structure_id, part_id, pos: [0.0; 3], ready_secs: 0 };
        let info = NetDeathInfo {
            killer_kind: KILLER_FALL,
            respawns: vec![point(3, 26022), point(4, 26030)],
            ..Default::default()
        };
        let mut doc = load_ui_panel_doc("ui_panels/DeathPanel.json").unwrap();
        prepare(&mut doc, &info, &configs, &l10n);
        let content = &mut find_panel_node_mut(&mut doc.root, "scp_rebirth").unwrap().children[0];
        assert_eq!(content.children.len(), 3);
        let on = |row: &mut UiPanelNodeDto, name: &str| find_panel_node_mut(row, name).unwrap().active_self;
        let [bag, bed, random] = &mut content.children[..] else { panic!() };
        assert!(on(bag, "m_sleeping_bag") && !on(bag, "m_bed") && !on(bag, "m_random_root"));
        assert!(on(bed, "m_bed") && !on(bed, "m_sleeping_bag"));
        assert!(!on(random, "m_rebirth_pos") && on(random, "ckb_select_random"));
        assert!((random.canvas_rect[1] - bag.canvas_rect[1] - 2.0 * POINT_PITCH).abs() < 0.01);
    }

    #[test]
    fn the_panel_holds_a_cell_for_every_lost_row() {
        let (configs, l10n) = (configs(), LocalizationDb::default());
        let lost = (0..14).map(|_| NetItemRow { item_id: 50001, amount: 3, wear: 0 }).collect();
        let info = NetDeathInfo { killer_kind: KILLER_FALL, lost, ..Default::default() };
        let mut doc = load_ui_panel_doc("ui_panels/DeathPanel.json").unwrap();
        prepare(&mut doc, &info, &configs, &l10n);
        let content = &find_panel_node_mut(&mut doc.root, "scp_loss").unwrap().children[0];
        assert_eq!(content.children.len(), 14);
        let (first, last) = (content.children[0].canvas_rect, content.children[13].canvas_rect);
        assert_eq!((last[0] - first[0], last[1] - first[1]), (107.5, 324.0));
        // Tall enough to scroll to the last row.
        assert!(content.canvas_rect[3] >= last[1] + last[3] - content.canvas_rect[1]);
        assert!(!find_panel_node_mut(&mut doc.root, "m_killed_player").unwrap().active_self);
    }
}
