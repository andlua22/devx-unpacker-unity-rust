//! The object menu, `m_buildoperatesbtns`: the aimed structure's name over its
//! rows, which the held interact key opens with a free cursor, and the question
//! asked before anything is demolished.

use std::collections::HashMap;

use super::*;
use crate::builder_manager::part_ops;
use crate::sim::building::next_tier;
use crate::ingame::{DEMOLISH_TAG, DemolishAsked, ObjectMenuAsked};
use crate::net::protocol::{OP_DEMOLISH_BUILD, OP_REFUEL_OR_TOGGLE_POWER, OP_TOGGLE_DOOR};
use crate::ported::runtime::{ClosePorted, Modal, Modals};
use crate::ui::alert_box::MessageBoxState;
use crate::ui::panel_loader::fit_text_font_px;
use crate::world_physics::ReplicatedStructure;

/// The menu's name on the modal stack.
pub(crate) const OBJECT_MENU: &str = "ObjectMenu";
/// "Confirm demolition?" [cfg.Strings]
const CONFIRM_DEMOLISH: i32 = 340;
/// `txt_aimedBtnsTopName`: its font size and its box. [observed BattlePanel]
const TITLE_PX: f32 = 27.0;
const TITLE_BOX: Vec2 = Vec2::new(225.0, 42.0);

/// One row of the menu. Which rows a structure has is not known from the
/// original, whose server side fills them. [DESIGNED]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    OpenDoor,
    CloseDoor,
    /// Starts, stops or refuels a generator. The port's own row.
    Generator { on: bool },
    Upgrade,
    Demolish,
}

impl Row {
    /// Its row of `cfg.DoButtonCfg`.
    fn cfg_id(self) -> Option<i32> {
        match self {
            Self::OpenDoor => Some(100),
            Self::CloseDoor => Some(101),
            Self::Upgrade => Some(3),
            Self::Demolish => Some(2),
            Self::Generator { .. } => None,
        }
    }

    /// Whether a tap on the interact key does this.
    fn on_tap(self) -> bool {
        !matches!(self, Self::Upgrade | Self::Demolish)
    }
}

/// The rows of a structure, top to bottom; Demolish only where the player may.
pub(super) fn rows_for(part: &ReplicatedStructure, may_demolish: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    match part.kind {
        BuildPieceKind::Door | BuildPieceKind::DoubleDoor => rows.push(if part.is_open {
            Row::CloseDoor
        } else {
            Row::OpenDoor
        }),
        BuildPieceKind::Generator => rows.push(Row::Generator { on: part.is_open }),
        _ => {}
    }
    if next_tier(part.kind, part.tier).is_some() {
        rows.push(Row::Upgrade);
    }
    if may_demolish {
        rows.push(Row::Demolish);
    }
    rows
}

/// The names of `cfg.DoButtonCfg`, by row id.
#[derive(Resource)]
pub(super) struct RowNames(HashMap<i32, String>);

impl Default for RowNames {
    fn default() -> Self {
        match do_button_cfg::load(&resolve_assets_root()) {
            Ok(rows) => Self(rows.into_iter().map(|row| (row.id, row.name)).collect()),
            Err(error) => {
                warn!("object menu: {error}");
                Self(HashMap::new())
            }
        }
    }
}

impl RowNames {
    fn label(&self, row: Row, l10n: &LocalizationDb) -> String {
        match row {
            Row::Generator { on: true } => "Toggle/Refuel".to_owned(),
            Row::Generator { on: false } => "Start/Refuel".to_owned(),
            _ => row
                .cfg_id()
                .and_then(|id| self.0.get(&id))
                .map_or_else(String::new, |name| l10n.tr(name).to_owned()),
        }
    }
}

/// The structure the menu was opened on; `None` while it is shut.
#[derive(Resource, Default)]
pub(super) struct ObjectMenu {
    pub open_on: Option<u32>,
    /// What a click on each node of a shown row does.
    rows: Vec<(Entity, Row)>,
}

/// The column's own nodes.
#[derive(Default)]
pub(super) struct ObjectColumn {
    pub root: Option<Entity>,
    /// The text of `txt_aimedBtnsTopName`.
    title: Option<Entity>,
    /// Each row, the text of its label and every node of it that takes a
    /// click: the pointer lands on the row's child image, not on the row.
    rows: Vec<(Entity, Entity, Vec<Entity>)>,
}

impl ObjectColumn {
    pub fn bind(panel: &BoundUiPanel) -> Self {
        let text_of = |node: Entity| panel.node_text_child.get(&node).copied().unwrap_or(node);
        let root = panel.first("m_buildoperatesbtns");
        let nodes = root.map_or_else(Vec::new, |root| panel.subtree_entities(root));
        let rows = nodes
            .iter()
            .filter(|node| panel.all("b").contains(node))
            .filter_map(|&row| {
                let parts = panel.subtree_entities(row);
                let label = *parts
                    .iter()
                    .find(|node| panel.all("txt_btnFonts").contains(node))?;
                Some((row, text_of(label), parts))
            })
            .collect();
        Self {
            root,
            title: panel.first("txt_aimedBtnsTopName").map(text_of),
            rows,
        }
    }
}

/// Hides what the column has for touch hints and extra rows.
pub(super) fn prepare_object_menu(doc: &mut UiPanelDoc) {
    if let Some(menu) = find_panel_node_mut(&mut doc.root, "m_buildoperatesbtns") {
        for name in ["pc", "m_newbee_effect", "m_extraBtns"] {
            hide_all_named(menu, name);
        }
    }
}

/// The title over the rows. The original writes the aimed part's own name
/// there [ARM64 0x14BDB04]; here it is the name of the part's item. [DESIGNED]
fn structure_name(part: &ReplicatedStructure, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let id = part_id(part.kind, part.tier);
    configs
        .item_cfgs
        .iter()
        .find(|item| item.id == id)
        .map_or_else(|| part.kind.label().to_owned(), |item| l10n.tr(&item.name).to_owned())
}

/// Writes the name and the rows of the structure aimed at, or of the one the
/// menu is open on.
#[allow(clippy::too_many_arguments)]
pub(super) fn update_object_menu(
    panel_q: Query<&OperatesPanel>,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    profile: Res<PlayerProfileSave>,
    names: Res<RowNames>,
    mut menu: ResMut<ObjectMenu>,
    mut texts: Query<&mut Text>,
    mut fonts: Query<&mut TextFont>,
    mut visibility: Query<&mut Visibility>,
    mut layout: Query<&mut Node>,
) {
    let Ok(panel) = panel_q.single() else {
        return;
    };
    let part = menu
        .open_on
        .or(survival.aimed_structure_id)
        .and_then(|id| client.structures.get(&id));
    let rows = part.map_or_else(Vec::new, |part| rows_for(part, part_ops(part, &client).demolish));
    let mut write = |node: Entity, value: String| {
        if let Ok(mut text) = texts.get_mut(node)
            && text.0 != value
        {
            text.0 = value;
        }
    };
    if let (Some(part), Some(title)) = (part, panel.object.title) {
        let name = structure_name(part, &configs, &l10n);
        // The original cuts off what does not fit; a long name is made smaller here,
        // so that it neither covers the first row nor loses a word. [DESIGNED]
        let px = FontSize::Px(fit_text_font_px(&name, TITLE_PX, TITLE_BOX.x, TITLE_BOX.y));
        if let Ok(mut font) = fonts.get_mut(title)
            && font.font_size != px
        {
            font.font_size = px;
        }
        write(title, name);
    }
    let mut shown = Vec::new();
    for (index, &(node, label, ref parts)) in panel.object.rows.iter().enumerate() {
        let row = rows.get(index).copied();
        BoundUiPanel::set_entity_active(node, row.is_some(), &mut visibility, &mut layout);
        let Some(row) = row else {
            continue;
        };
        let mut value = names.label(row, &l10n);
        // The key that does it without the menu.
        if menu.open_on.is_none()
            && row.on_tap()
            && survival.tap_structure_id == part.map(|part| part.id)
        {
            let key = crate::settings::action_label(&configs, &profile, 11);
            value = format!("{value} [{key}]");
        }
        write(label, value);
        shown.extend(parts.iter().map(|&part| (part, row)));
    }
    menu.rows = shown;
}

fn shut(menu: &mut ObjectMenu, modals: &mut Modals) {
    menu.open_on = None;
    modals.close(OBJECT_MENU);
}

/// A battle left with the menu open takes it along.
pub(super) fn forget_object_menu(mut menu: ResMut<ObjectMenu>, mut modals: ResMut<Modals>) {
    shut(&mut menu, &mut modals);
}

/// Opens the menu when the held key asks, and shuts it on Esc, on another press
/// of the key, or when its structure is gone.
pub(super) fn open_and_shut_object_menu(
    mut asked: MessageReader<ObjectMenuAsked>,
    mut closed: MessageReader<ClosePorted>,
    actions: Option<Res<crate::settings::GameActions>>,
    client: Res<NetClientState>,
    mut menu: ResMut<ObjectMenu>,
    mut modals: ResMut<Modals>,
) {
    let escaped = closed.read().filter(|c| c.0 == OBJECT_MENU).count() > 0;
    let again = actions.is_some_and(|actions| actions.down(11));
    if let Some(id) = menu.open_on
        && (escaped || again || client.hp == 0 || !client.structures.contains_key(&id))
    {
        shut(&mut menu, &mut modals);
    }
    if let Some(&ObjectMenuAsked(id)) = asked.read().last()
        && client.structures.contains_key(&id)
    {
        menu.open_on = Some(id);
        modals.open(OBJECT_MENU, Modal::Dialog);
    }
}

/// A click on a row does it and shuts the menu.
pub(super) fn click_object_menu(
    mut clicks: MessageReader<BoundUiClick>,
    mut menu: ResMut<ObjectMenu>,
    mut modals: ResMut<Modals>,
    mut ctx: HudActionCtx,
) {
    for click in clicks.read() {
        let Some(&(_, row)) = menu.rows.iter().find(|(node, _)| *node == click.entity) else {
            continue;
        };
        // Not through a screen that lies over the HUD.
        if ctx.survival.settings_blocks_input()
            || (ctx.survival.modal_cursor && menu.open_on.is_none())
        {
            continue;
        }
        let Some(id) = menu.open_on.or(ctx.survival.aimed_structure_id) else {
            continue;
        };
        if let Some(ref mut audio) = ctx.audio {
            SoundEffectMgr::play_common_btn(audio);
        }
        match row {
            Row::OpenDoor | Row::CloseDoor => {
                ctx.client.send_world_op(OP_TOGGLE_DOOR, id, 0, 0, Vec3::ZERO);
            }
            Row::Generator { .. } => {
                ctx.client
                    .send_world_op(OP_REFUEL_OR_TOGGLE_POWER, id, 0, 0, Vec3::ZERO);
            }
            Row::Upgrade => dispatch_builder_op(BuilderOpKind::Upgrade, id, &mut ctx),
            Row::Demolish => {
                ctx.demolish.write(DemolishAsked(id));
            }
        }
        shut(&mut menu, &mut modals);
    }
}

/// Every way of demolishing asks first. [seen r229]
pub(super) fn ask_demolish(
    mut asked: MessageReader<DemolishAsked>,
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut message_box: ResMut<MessageBoxState>,
) {
    for &DemolishAsked(id) in asked.read() {
        if !message_box.open && client.structures.contains_key(&id) {
            message_box.show_yes_no(
                "",
                configs.get_string(&l10n, CONFIRM_DEMOLISH, &[]),
                format!("{DEMOLISH_TAG}{id}"),
            );
        }
    }
}

/// Demolishes when the question was answered with yes.
pub(super) fn answer_demolish(
    mut results: MessageReader<crate::ui::alert_box::MessageBoxResult>,
    mut client: ResMut<NetClientState>,
) {
    for result in results.read() {
        if !result.confirmed {
            continue;
        }
        let id = result
            .tag
            .strip_prefix(DEMOLISH_TAG)
            .and_then(|id| id.parse::<u32>().ok());
        if let Some(part) = id.and_then(|id| client.structures.get(&id)) {
            let (id, pos) = (part.id, part.pos);
            client.send_world_op(OP_DEMOLISH_BUILD, id, 0, 0, pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::time::{TimePlugin, TimeUpdateStrategy};

    use super::*;
    use crate::net::protocol::TICK_HZ;
    use crate::net::transport::{ClientLinkPhase, NetServerHandle, step_embedded_server_system};
    use crate::ui::alert_box::MessageBoxResult;

    fn part(kind: BuildPieceKind, tier: u8, is_open: bool) -> ReplicatedStructure {
        ReplicatedStructure {
            id: 1,
            owner_id: 1,
            kind,
            tier,
            is_open,
            pos: Vec3::ZERO,
            rot_steps: 0,
            hp: 1,
            max_hp: 1,
        }
    }

    #[test]
    fn menu_rows_follow_the_object() {
        use Row::{CloseDoor, Demolish, Generator, OpenDoor, Upgrade};
        for (kind, tier, open, rows) in [
            (BuildPieceKind::Door, 1, false, vec![OpenDoor, Upgrade, Demolish]),
            (BuildPieceKind::DoubleDoor, 1, true, vec![CloseDoor, Upgrade, Demolish]),
            (BuildPieceKind::Wall, 1, false, vec![Upgrade, Demolish]),
            (BuildPieceKind::Wall, 5, false, vec![Demolish]),
            (BuildPieceKind::Furnace, 1, false, vec![Demolish]),
            (BuildPieceKind::Generator, 1, false, vec![Generator { on: false }, Demolish]),
        ] {
            assert_eq!(rows_for(&part(kind, tier, open), true), rows, "{kind:?} {tier} {open}");
            let kept: Vec<Row> = rows.iter().copied().filter(|&row| row != Row::Demolish).collect();
            assert_eq!(rows_for(&part(kind, tier, open), false), kept, "{kind:?} {tier} {open}");
        }
        // The names are the original's. [cfg.DoButtonCfg]
        let names = RowNames::default();
        let l10n = LocalizationDb::default();
        let labels: Vec<_> = [OpenDoor, CloseDoor, Upgrade, Demolish]
            .map(|row| names.label(row, &l10n))
            .into();
        assert_eq!(labels, ["开门", "关门", "升级", "拆除"]);
        // The column is in the prepared panel, without its touch hints.
        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        let menu = find_panel_node_mut(&mut doc.root, "m_buildoperatesbtns").unwrap();
        assert!(menu.active_self);
        assert!(!find_panel_node_mut(menu, "pc").unwrap().active_self);
        assert!(find_panel_node_mut(menu, "b").unwrap().active_self);
    }

    /// A system that asks for one thing twice stops the game when it starts.
    #[test]
    fn the_menu_systems_start() {
        use bevy::ecs::system::IntoSystem;
        let mut world = World::new();
        IntoSystem::into_system(click_object_menu).initialize(&mut world);
        IntoSystem::into_system(open_and_shut_object_menu).initialize(&mut world);
        IntoSystem::into_system(update_object_menu).initialize(&mut world);
        IntoSystem::into_system(update_operates_panel).initialize(&mut world);
        IntoSystem::into_system(handle_native_battle_panel_clicks).initialize(&mut world);
        IntoSystem::into_system(ask_demolish).initialize(&mut world);
        IntoSystem::into_system(answer_demolish).initialize(&mut world);
    }

    /// The prepared `BattlePanel` as the HUD spawns it, with the systems of
    /// its object column over the structures given.
    fn column_app(structures: &[ReplicatedStructure]) -> App {
        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        prepare_battle_panel_doc(&mut doc);
        doc.textures.clear();
        let options = battle_panel_options(Vec2::new(1920.0, 1080.0), 1.0);
        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
            .init_resource::<NetClientState>()
            .init_resource::<SurvivalSessionState>()
            .init_resource::<NextState<AppState>>()
            .init_resource::<GameConfigs>()
            .init_resource::<CraftUiCatalog>()
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<RowNames>()
            .init_resource::<ObjectMenu>()
            .init_resource::<Modals>()
            .add_message::<BoundUiClick>()
            .add_message::<OpenPortedAbout>()
            .add_message::<DemolishAsked>()
            .add_systems(
                Startup,
                move |mut commands: Commands, assets: Res<AssetServer>| {
                    let mut object = None;
                    commands.spawn(Node::default()).with_children(|root| {
                        let font = bevy::text::FontSource::sans_serif();
                        let bound = crate::ui::panel_loader::spawn_retained_panel_into(
                            root, &doc, &assets, None, &font, &options,
                        );
                        object = Some(ObjectColumn::bind(&bound));
                    });
                    commands.spawn(OperatesPanel {
                        root: None,
                        part_rows: [None; 5],
                        hammer: None,
                        hammer_buttons: Vec::new(),
                        object: object.unwrap(),
                    });
                },
            )
            .add_systems(Update, (click_object_menu, update_object_menu).chain());
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        for part in structures {
            client.structures.insert(part.id, part.clone());
        }
        app
    }

    /// The nodes of each row of the column that take a click, the row first.
    fn row_buttons(app: &mut App) -> Vec<Vec<Entity>> {
        let mut columns = app.world_mut().query::<&OperatesPanel>();
        let column = columns.single(app.world()).unwrap();
        let rows = column.object.rows.clone();
        let takes_a_click = |part: &Entity| {
            app.world()
                .get::<crate::ui::panel_loader::BoundNodeButtonMeta>(*part)
                .is_some()
        };
        rows.iter()
            .map(|(_, _, parts)| parts.iter().copied().filter(takes_a_click).collect())
            .collect()
    }

    #[test]
    fn a_long_name_is_made_small_enough_for_the_title() {
        let title_px = |name: &str| {
            let mut app = column_app(&[part(BuildPieceKind::Wall, 1, false)]);
            app.world_mut().resource_mut::<GameConfigs>().item_cfgs.push(crate::config::ItemCfgEntry {
                id: part_id(BuildPieceKind::Wall, 1),
                name: name.to_owned(),
                ..Default::default()
            });
            app.world_mut().resource_mut::<ObjectMenu>().open_on = Some(1);
            app.update();
            let mut columns = app.world_mut().query::<&OperatesPanel>();
            let title = columns.single(app.world()).unwrap().object.title.unwrap();
            assert_eq!(app.world().get::<Text>(title).unwrap().0, name);
            app.world().get::<TextFont>(title).unwrap().font_size
        };
        assert_eq!(title_px("Wall"), FontSize::Px(TITLE_PX));
        let FontSize::Px(long) = title_px("Deep Refining Device") else {
            panic!("a size in pixels");
        };
        // One line of it is no wider than the box.
        assert!(long < 19.0, "{long}");
    }

    #[test]
    fn a_click_on_a_row_s_child_image_does_the_row() {
        let mut app = column_app(&[part(BuildPieceKind::Wall, 1, false)]);
        app.world_mut().resource_mut::<ObjectMenu>().open_on = Some(1);
        app.update();
        // The second row of a wall is Demolish. A real pointer lands on the
        // last node over it, its child.
        let row = row_buttons(&mut app)[1].clone();
        assert!(row.len() > 1, "the row has a child that takes the click");
        app.world_mut().trigger(bevy::ui_widgets::Activate {
            entity: row[row.len() - 1],
        });
        app.update();
        let asked: Vec<_> = app
            .world_mut()
            .resource_mut::<Messages<DemolishAsked>>()
            .drain()
            .collect();
        assert_eq!(asked, [DemolishAsked(1)]);
        assert_eq!(app.world().resource::<ObjectMenu>().open_on, None);
    }

    #[test]
    fn a_row_names_the_key_only_while_a_tap_would_do_it() {
        let mut app = column_app(&[part(BuildPieceKind::Door, 1, false)]);
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .aimed_structure_id = Some(1);
        let mut first_label = |tap: Option<u32>| {
            app.world_mut()
                .resource_mut::<SurvivalSessionState>()
                .tap_structure_id = tap;
            app.update();
            let mut columns = app.world_mut().query::<&OperatesPanel>();
            let column = columns.single(app.world()).unwrap();
            let label = column.object.rows[0].1;
            app.world().get::<Text>(label).unwrap().0.clone()
        };
        let named = first_label(Some(1));
        // A vehicle or a drop in reach, or the car driven, takes the tap.
        let unnamed = first_label(None);
        assert_eq!(unnamed, "开门");
        assert!(named.starts_with("开门 ["), "{named}");
    }

    #[test]
    fn demolish_waits_for_confirm() {
        let server = NetServerHandle::bind("127.0.0.1:0", "DemolishConfirm").unwrap();
        let addr = server.local_addr();
        let mut configs = GameConfigs::default();
        configs
            .strings
            .insert(CONFIRM_DEMOLISH, "Confirm demolition?".to_owned());
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .insert_resource(configs)
            .init_resource::<NetClientState>()
            .init_resource::<LocalizationDb>()
            .init_resource::<MessageBoxState>()
            .add_message::<DemolishAsked>()
            .add_message::<MessageBoxResult>()
            .add_systems(
                FixedUpdate,
                (step_embedded_server_system, |mut client: ResMut<NetClientState>| {
                    client.poll_receive("Demolisher", "3.14.0.0", 0);
                })
                    .chain(),
            )
            .add_systems(Update, (ask_demolish, answer_demolish));
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.connect(addr, "3.14.0.0", "Demolisher", 0).unwrap();
        for _ in 0..16 {
            app.update();
        }
        assert_eq!(app.world().resource::<NetClientState>().phase, ClientLinkPhase::Connected);
        let at = app.world().resource::<NetServerHandle>().world.players.values().next().unwrap().pos;
        app.world_mut().resource_mut::<NetClientState>().send_place_build(BuildPieceKind::Foundation, 0, at + Vec3::new(5.0, -1.25, 0.0));
        let run = |app: &mut App| (0..10).for_each(|_| app.update());
        run(&mut app);
        let standing = |app: &App| {
            let client = app.world().resource::<NetClientState>();
            client.structures.keys().copied().collect::<Vec<_>>()
        };
        let wall = standing(&app)[0];

        for confirmed in [false, true] {
            app.world_mut().write_message(DemolishAsked(wall));
            run(&mut app);
            assert_eq!(standing(&app), [wall], "nothing before the answer");
            let mut message_box = app.world_mut().resource_mut::<MessageBoxState>();
            assert!(message_box.open);
            assert_eq!(message_box.message, "Confirm demolition?");
            let tag = message_box.tag.clone();
            message_box.close();
            app.world_mut()
                .write_message(MessageBoxResult { tag, confirmed });
            run(&mut app);
            assert_eq!(standing(&app).is_empty(), confirmed);
        }
    }
}
