//! Opening, closing and click routing shared by the ported panels.

use bevy::prelude::*;
use bevy::text::FontSource;

use crate::config::LocalizationDb;
use crate::states::AppState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiPanelNodeDto, UiRetainedOptions,
    compute_panel_canvas_metrics, load_ui_panel_doc, spawn_retained_panel_stage,
};

/// Above the lobby and login screens.
const PORTED_Z: i32 = 50;

#[derive(Message, Clone, Copy, Debug)]
pub struct OpenPorted(pub &'static str);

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
    let targets: Vec<_> = doc
        .script_bindings
        .iter()
        .filter(|b| {
            b.field_name == "GameObjects"
                && b.owner_path.as_deref() == Some("")
                && b.slot_index.is_some_and(|i| slots.contains(&i))
        })
        .filter_map(|b| b.target_go_ref)
        .collect();
    mark(&mut doc.root, &targets);
}

#[allow(clippy::too_many_arguments)]
fn open_panels(
    mut commands: Commands,
    mut requests: MessageReader<OpenPorted>,
    mut opened: MessageWriter<PortedOpened>,
    registry: Res<PanelRegistry>,
    open: Query<&PortedPanel>,
    assets: Res<AssetServer>,
    l10n: Option<Res<LocalizationDb>>,
    state: Option<Res<State<AppState>>>,
    windows: Query<&Window>,
) {
    let mut spawned: Vec<&str> = open.iter().map(|p| p.0).collect();
    for &OpenPorted(name) in requests.read() {
        if spawned.contains(&name) {
            continue;
        }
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
            GlobalZIndex(PORTED_Z),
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
        let root = root.insert(bound).id();
        spawned.push(entry.name);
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

pub struct PortedRuntimePlugin;

impl Plugin for PortedRuntimePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PanelRegistry>()
            .add_message::<OpenPorted>()
            .add_message::<ClosePorted>()
            .add_message::<PortedOpened>()
            .add_message::<BoundUiClick>()
            // Before `Update`, so a panel's systems see it in the same frame.
            .add_systems(PreUpdate, (close_panels, open_panels).chain());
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
