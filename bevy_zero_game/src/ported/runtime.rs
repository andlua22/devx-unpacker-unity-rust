//! Opening, closing and click routing shared by the ported panels.

use bevy::prelude::*;
use bevy::text::FontSource;

use crate::config::LocalizationDb;
use crate::states::AppState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, load_ui_panel_doc, spawn_retained_panel_stage,
};

/// Above the lobby and login screens; panels opened later go above this.
const PORTED_Z: i32 = 50;

/// Opens a panel on top of the others, or raises it if it is open.
#[derive(Message, Clone, Copy, Debug)]
pub struct OpenPorted(pub &'static str);

/// [`OpenPorted`] about one thing, such as a structure or a drop, by its id. A
/// panel open about something else is made anew.
#[allow(dead_code)]
#[derive(Message, Clone, Copy, Debug)]
pub struct OpenPortedAbout(pub &'static str, pub u32);

/// What an open panel is about; its module reads it at [`PortedOpened`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortedArg(pub u32);

/// What a screen takes from the player while it is up in battle. Each one frees
/// the cursor.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modal {
    /// Stops movement and fire; Esc and its own X close it.
    Dialog,
    /// As [`Modal::Dialog`], but it lies over the bag and the crafting page it
    /// was opened from, which stay.
    Popup,
    /// Stops movement and fire; it ends by a choice, a timer or its own code.
    Held,
    /// Ends as [`Modal::Held`] does, and the player still moves, as a downed one
    /// crawls.
    Crawl,
}

/// The modal screens that are open, bottom first.
#[derive(Resource, Default)]
pub struct Modals(Vec<(&'static str, Modal)>);

impl Modals {
    /// Puts a screen on top, also one that is open already.
    pub fn open(&mut self, name: &'static str, kind: Modal) {
        self.close(name);
        self.0.push((name, kind));
    }

    pub fn close(&mut self, name: &str) {
        self.0.retain(|(open, _)| *open != name);
    }

    fn raise(&mut self, name: &str) {
        if let Some(at) = self.0.iter().position(|(open, _)| *open == name) {
            let entry = self.0.remove(at);
            self.0.push(entry);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_open(&self, name: &str) -> bool {
        self.0.iter().any(|(open, _)| *open == name)
    }

    pub fn top(&self) -> Option<(&'static str, Modal)> {
        self.0.last().copied()
    }

    pub fn frees_cursor(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn blocks_input(&self) -> bool {
        self.0.iter().any(|(_, kind)| *kind != Modal::Crawl)
    }

    /// A screen is open that the bag and the map must not cover.
    pub fn covers_bag(&self) -> bool {
        self.0.iter().any(|(_, kind)| *kind != Modal::Popup)
    }
}

/// The ported panels that are modal, by name.
#[derive(Resource, Default)]
struct ModalPanels(Vec<(&'static str, Modal)>);

/// Makes a ported panel modal: opening it puts it on [`Modals`] and closing it,
/// by any way, takes it off.
pub fn declare_modal(app: &mut App, name: &'static str, kind: Modal) {
    app.init_resource::<ModalPanels>();
    app.world_mut()
        .resource_mut::<ModalPanels>()
        .0
        .push((name, kind));
}

/// Where popups begin: over the bag and crafting page, under the confirm box.
const POPUP_Z: i32 = 250;

/// Marks one cell of a list, so that a click anywhere in it names the cell.
#[derive(Component, Clone, Copy, Debug)]
pub struct ListCell(pub usize);

/// The cell a click landed in.
pub fn clicked_cell(
    click: &BoundUiClick,
    cells: &Query<&ListCell>,
    parents: &Query<&ChildOf>,
) -> Option<usize> {
    std::iter::once(click.entity)
        .chain(parents.iter_ancestors(click.entity))
        .find_map(|entity| cells.get(entity).ok())
        .map(|cell| cell.0)
}

/// Where panels open and close, in `PreUpdate`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PortedSystems;

#[derive(Message, Clone, Copy, Debug)]
pub struct ClosePorted(pub &'static str);

/// Sent once a panel's entities exist, for the panel's own setup.
#[derive(Message, Clone, Copy, Debug)]
pub struct PortedOpened {
    pub panel: &'static str,
    /// Carries [`PortedPanel`] and [`BoundUiPanel`].
    #[allow(dead_code)]
    pub root: Entity,
}

#[derive(Component, Clone, Copy, Debug)]
pub struct PortedPanel(pub &'static str);

pub struct PortedEntry {
    pub name: &'static str,
    pub asset: &'static str,
    /// Root `GameObjects` slots the panel's code holds.
    #[cfg_attr(not(test), allow(dead_code))]
    pub slots: &'static [usize],
    /// The slots it registers click listeners on.
    pub clicks: Vec<usize>,
}

#[derive(Resource, Default)]
pub struct PanelRegistry(pub Vec<PortedEntry>);

pub fn register_panel(app: &mut App, entry: PortedEntry) {
    app.init_resource::<PanelRegistry>();
    app.world_mut()
        .resource_mut::<PanelRegistry>()
        .0
        .push(entry);
}

/// A node an `ItemHead` in the panel holds, by its field name.
pub fn item_head(panel: &BoundUiPanel, field: &str) -> Option<Entity> {
    panel
        .controller_slots
        .values()
        .find_map(|fields| fields.get(field)?.first().copied().flatten())
}

/// The action whose listener slot holds the clicked node; the innermost wins.
pub fn clicked<A: Copy>(
    panel: &BoundUiPanel,
    click: &BoundUiClick,
    actions: &[(usize, A)],
) -> Option<A> {
    if click.panel_name != panel.panel_name {
        return None;
    }
    actions
        .iter()
        .filter_map(|&(slot, action)| {
            let nodes = panel.subtree_entities(panel.game_object_slot(slot)?);
            nodes
                .contains(&click.entity)
                .then_some((nodes.len(), action))
        })
        .min_by_key(|(size, _)| *size)
        .map(|(_, action)| action)
}

/// A listener makes its object clickable in the original, button or not.
fn make_clickable(doc: &mut UiPanelDoc, slots: &[usize]) {
    fn mark(node: &mut UiPanelNodeDto, targets: &[devx_unity_schema::AssetRef]) {
        if node.go_ref.is_some_and(|r| targets.contains(&r)) {
            node.is_interactive = true;
        }
        for child in &mut node.children {
            mark(child, targets);
        }
    }
    let targets = slot_targets(doc, slots);
    mark(&mut doc.root, &targets);
}

/// The objects in the root's `GameObjects` slots of those numbers.
pub fn slot_targets(doc: &UiPanelDoc, slots: &[usize]) -> Vec<devx_unity_schema::AssetRef> {
    doc.script_bindings
        .iter()
        .filter(|b| {
            b.field_name == "GameObjects"
                && b.owner_path.as_deref() == Some("")
                && b.slot_index.is_some_and(|i| slots.contains(&i))
        })
        .filter_map(|b| b.target_go_ref)
        .collect()
}

/// A panel's place in the stack: open already, or to be made.
struct Stacked {
    name: &'static str,
    entity: Option<Entity>,
    arg: Option<u32>,
}

#[allow(clippy::too_many_arguments)]
fn open_panels(
    mut commands: Commands,
    mut requests: MessageReader<OpenPorted>,
    mut about: MessageReader<OpenPortedAbout>,
    mut opened: MessageWriter<PortedOpened>,
    registry: Res<PanelRegistry>,
    open: Query<(Entity, &PortedPanel, &GlobalZIndex, Option<&PortedArg>)>,
    mut modals: ResMut<Modals>,
    declared: Res<ModalPanels>,
    assets: Res<AssetServer>,
    l10n: Option<Res<LocalizationDb>>,
    state: Option<Res<State<AppState>>>,
    windows: Query<&Window>,
) {
    let requests: Vec<_> = requests
        .read()
        .map(|&OpenPorted(name)| (name, None))
        .chain(
            about
                .read()
                .map(|&OpenPortedAbout(name, arg)| (name, Some(arg))),
        )
        .collect();
    if requests.is_empty() {
        return;
    }
    let mut stack: Vec<_> = open.iter().collect();
    stack.sort_by_key(|(_, _, z, _)| z.0);
    let mut stack: Vec<Stacked> = stack
        .into_iter()
        .map(|(entity, panel, _, arg)| Stacked {
            name: panel.0,
            entity: Some(entity),
            arg: arg.map(|a| a.0),
        })
        .collect();
    for (name, arg) in requests {
        let mut top = Stacked {
            name,
            entity: None,
            arg,
        };
        if let Some(at) = stack.iter().position(|p| p.name == name) {
            let found = stack.remove(at);
            if arg.is_none() || arg == found.arg {
                modals.raise(name);
                top = found;
            } else if let Some(old) = found.entity {
                commands.entity(old).despawn();
            }
        }
        stack.push(top);
    }
    let (mut below, mut above) = (PORTED_Z, POPUP_Z);
    for panel in &stack {
        let popup = declared
            .0
            .iter()
            .any(|&(name, kind)| name == panel.name && kind == Modal::Popup);
        let layer = if popup { &mut above } else { &mut below };
        let z = *layer;
        *layer += 1;
        if let Some(entity) = panel.entity {
            commands.entity(entity).insert(GlobalZIndex(z));
            continue;
        }
        let name = panel.name;
        let Some(entry) = registry.0.iter().find(|e| e.name == name) else {
            warn!("no ported panel named {name}");
            continue;
        };
        let mut doc = match load_ui_panel_doc(entry.asset) {
            Ok(doc) => doc,
            Err(error) => {
                warn!("{error}");
                continue;
            }
        };
        make_clickable(&mut doc, &entry.clicks);
        let size = windows.iter().next().map_or(Vec2::new(1280.0, 720.0), |w| {
            Vec2::new(w.width(), w.height())
        });
        let scale = compute_panel_canvas_metrics(&doc, size, true).scale;
        let options = UiRetainedOptions {
            fullscreen: true,
            viewport_size: Some(size),
            fit_scale: scale,
            localize_text: true,
            ..default()
        };
        let mut bound = BoundUiPanel::default();
        let mut root = commands.spawn((
            PortedPanel(entry.name),
            GlobalZIndex(z),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ));
        root.with_children(|outer| {
            bound = spawn_retained_panel_stage(
                outer,
                &doc,
                &assets,
                l10n.as_deref(),
                // The game's own screens' font, not the monospace default.
                &FontSource::sans_serif(),
                scale,
                &options,
            )
            .1;
        });
        if let Some(state) = &state {
            root.insert(DespawnOnExit(*state.get()));
        }
        if let Some(arg) = panel.arg {
            root.insert(PortedArg(arg));
        }
        let root = root.insert(bound).id();
        opened.write(PortedOpened {
            panel: entry.name,
            root,
        });
    }
}

fn close_panels(
    mut commands: Commands,
    mut requests: MessageReader<ClosePorted>,
    open: Query<(Entity, &PortedPanel)>,
) {
    for &ClosePorted(name) in requests.read() {
        for (entity, _) in open.iter().filter(|(_, p)| p.0 == name) {
            commands.entity(entity).despawn();
        }
    }
}

fn add_modal(
    added: On<Add<PortedPanel>>,
    panels: Query<&PortedPanel>,
    declared: Res<ModalPanels>,
    mut modals: ResMut<Modals>,
) {
    let Ok(panel) = panels.get(added.entity) else {
        return;
    };
    if let Some(&(name, kind)) = declared.0.iter().find(|(name, _)| *name == panel.0) {
        modals.open(name, kind);
    }
}

fn remove_modal(
    removed: On<Remove<PortedPanel>>,
    panels: Query<&PortedPanel>,
    mut modals: ResMut<Modals>,
) {
    if let Ok(panel) = panels.get(removed.entity) {
        modals.close(panel.0);
    }
}

pub struct PortedRuntimePlugin;

impl Plugin for PortedRuntimePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PanelRegistry>()
            .init_resource::<ModalPanels>()
            .init_resource::<Modals>()
            .add_message::<OpenPorted>()
            .add_message::<OpenPortedAbout>()
            .add_message::<ClosePorted>()
            .add_message::<PortedOpened>()
            .add_message::<BoundUiClick>()
            .add_observer(add_modal)
            .add_observer(remove_modal)
            // Before `Update`, so a panel's systems see it in the same frame.
            .add_systems(PreUpdate, (close_panels, open_panels).chain().in_set(PortedSystems));
    }
}

#[cfg(test)]
fn headless<M>(plugin: impl bevy::app::Plugins<M>) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .add_plugins(plugin);
    app
}

#[cfg(test)]
fn open_check_close(app: &mut App, name: &'static str) {
    app.world_mut().write_message(OpenPorted(name));
    app.update();
    let mut panels = app.world_mut().query::<(&PortedPanel, &BoundUiPanel)>();
    let bound = panels
        .iter(app.world())
        .find(|(p, _)| p.0 == name)
        .map(|(_, bound)| bound.clone())
        .unwrap_or_else(|| panic!("{name} did not open"));
    let registry = app.world().resource::<PanelRegistry>();
    let entry = registry.0.iter().find(|e| e.name == name).unwrap();
    for &slot in entry.slots {
        assert!(
            bound.game_object_slot(slot).is_some(),
            "{name}: slot {slot} has no node"
        );
    }
    app.world_mut().write_message(ClosePorted(name));
    app.update();
    let mut open = app.world_mut().query::<&PortedPanel>();
    assert!(open.iter(app.world()).all(|p| p.0 != name), "{name} stayed");
}

/// For each panel's own test: it opens, every slot it reads exists, it closes.
#[cfg(test)]
pub fn assert_opens_and_closes(plugin: impl Plugin, name: &'static str) {
    let mut app = headless((PortedRuntimePlugin, plugin));
    open_check_close(&mut app, name);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(app: &mut App) -> Vec<(&'static str, i32, Option<u32>)> {
        let mut panels = app
            .world_mut()
            .query::<(&PortedPanel, &GlobalZIndex, Option<&PortedArg>)>();
        let mut stack: Vec<_> = panels
            .iter(app.world())
            .map(|(p, z, arg)| (p.0, z.0, arg.map(|a| a.0)))
            .collect();
        stack.sort_by_key(|(_, z, _)| *z);
        stack
    }

    #[test]
    fn a_panel_opens_with_an_argument_on_top_and_is_raised_by_a_second_call() {
        let mut app = headless(crate::ported::PortedPlugin);
        app.world_mut().write_message(OpenPortedAbout("MailPanel", 7));
        app.update();
        app.world_mut().write_message(OpenPorted("AnnouncePanel"));
        app.update();
        assert_eq!(
            stack(&mut app),
            [("MailPanel", 50, Some(7)), ("AnnouncePanel", 51, None)]
        );
        // The same thing again only raises it; another thing remakes it.
        app.world_mut().write_message(OpenPortedAbout("MailPanel", 7));
        app.update();
        assert_eq!(
            stack(&mut app),
            [("AnnouncePanel", 50, None), ("MailPanel", 51, Some(7))]
        );
        app.world_mut().write_message(OpenPortedAbout("MailPanel", 9));
        app.update();
        assert_eq!(
            stack(&mut app),
            [("AnnouncePanel", 50, None), ("MailPanel", 51, Some(9))]
        );
    }

    #[test]
    fn declared_panels_go_on_and_off_the_modal_stack() {
        let mut app = headless(crate::ported::PortedPlugin);
        declare_modal(&mut app, "MailPanel", Modal::Dialog);
        declare_modal(&mut app, "AnnouncePanel", Modal::Crawl);
        let top = |app: &App| app.world().resource::<Modals>().top().map(|(name, _)| name);
        app.world_mut().write_message(OpenPorted("MailPanel"));
        app.update();
        app.world_mut().write_message(OpenPorted("AnnouncePanel"));
        app.update();
        assert_eq!(top(&app), Some("AnnouncePanel"));
        app.world_mut().write_message(OpenPortedAbout("MailPanel", 1));
        app.update();
        assert_eq!(top(&app), Some("MailPanel"), "a remade panel stays listed");
        app.world_mut().write_message(ClosePorted("MailPanel"));
        app.update();
        assert_eq!(top(&app), Some("AnnouncePanel"));
        let modals = app.world().resource::<Modals>();
        assert!(modals.frees_cursor() && !modals.blocks_input());
        // A screen change despawns a panel without a close message.
        let mut panels = app.world_mut().query_filtered::<Entity, With<PortedPanel>>();
        let entity = panels.single(app.world()).unwrap();
        app.world_mut().despawn(entity);
        assert_eq!(top(&app), None);
    }

    #[test]
    fn a_click_names_the_list_cell_it_landed_in() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let cell = world.spawn(ListCell(29)).id();
        let part = world.spawn(ChildOf(cell)).id();
        let outside = world.spawn_empty().id();
        for (entity, expected) in [(part, Some(29)), (cell, Some(29)), (outside, None)] {
            let click = BoundUiClick {
                panel_name: String::new(),
                node_name: String::new(),
                entity,
            };
            let found = world
                .run_system_once(move |cells: Query<&ListCell>, parents: Query<&ChildOf>| {
                    clicked_cell(&click, &cells, &parents)
                })
                .unwrap();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn a_ported_panel_is_written_in_the_game_font() {
        let mut app = headless(crate::ported::PortedPlugin);
        app.world_mut().write_message(OpenPorted("AnnouncePanel"));
        app.world_mut().write_message(OpenPorted("MailPanel"));
        app.update();
        let mut fonts = app.world_mut().query::<&TextFont>();
        let game = FontSource::sans_serif();
        let (mut texts, mut others) = (0, 0);
        for font in fonts.iter(app.world()) {
            texts += 1;
            others += u32::from(font.font != game);
        }
        assert!(texts > 0, "neither panel has a text");
        assert_eq!(others, 0, "{others} of {texts} texts use another font");
    }

    #[test]
    fn every_registered_panel_opens_and_closes() {
        let mut app = headless(crate::ported::PortedPlugin);
        let names: Vec<_> = app
            .world()
            .resource::<PanelRegistry>()
            .0
            .iter()
            .map(|e| e.name)
            .collect();
        for name in names {
            open_check_close(&mut app, name);
        }
    }
}
