//! Plays a scripted scenario against the running game and records what
//! happened: `--smoke-scenario <file.json> --out <dir>`. Exits 0 when every
//! step passed with no missing asset and no logged error, otherwise 1.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::camera::RenderTarget;
use bevy::input::InputSystems;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input::touch::TouchPhase;
use bevy::log::tracing::field::{Field, Visit};
use bevy::log::tracing_subscriber::{Layer, layer::Context};
use bevy::log::{BoxedLayer, tracing};
use bevy::picking::hover::{HoverMap, Hovered};
use bevy::picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy::ui::UiGlobalTransform;
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::{PrimaryWindow, WindowRef};
use serde::{Deserialize, Serialize};

use crate::bag_mgr::BagMgr;
use crate::config::{GameConfigs, PlayerProfileStorage};
use crate::net::transport::NetClientState;
use crate::ported::runtime::{
    ClosePorted, ListCell, OpenPorted, OpenPortedAbout, PanelRegistry, PortedPanel, clicked_cell,
};
use crate::states::AppState;
use crate::ui::panel_loader::{BoundNodeButtonMeta, BoundUiClick, BoundUiPanel};
use crate::ui::panel_report;
use crate::ui::widgets::{spawn_item_cell, spawn_scroll_list};

/// Frames with nothing loading before the screen counts as ready.
const SETTLED_FRAMES: u32 = 30;
/// Logged errors kept in the result.
const MAX_ERRORS: usize = 100;
/// Frames the pointer rests on a node before it acts, for picking to see it.
const HOVER_FRAMES: u32 = 3;
/// The panel name of the `list` step's screen.
const LIST: &str = "ScenarioList";
/// The item its rows show, wood.
const LIST_ITEM: i32 = 50001;

const STATES: [AppState; 8] = [
    AppState::Boot,
    AppState::PreloadConfigs,
    AppState::LauncherSplash,
    AppState::LoginLobby,
    AppState::MainLobby,
    AppState::WarChoice,
    AppState::LoadingScene,
    AppState::InGame,
];

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Time limit for the whole run.
    #[serde(default = "default_seconds")]
    pub seconds: u64,
    /// Frame limit for one step.
    #[serde(default = "default_step_frames")]
    pub step_frames: u32,
    pub steps: Vec<Step>,
}

fn default_seconds() -> u64 {
    120
}

fn default_step_frames() -> u32 {
    1800
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Switches to a screen.
    Goto(String),
    /// Waits for the game to reach a screen by itself.
    WaitState(String),
    /// Opens a ported panel.
    Open(String),
    /// Opens a ported panel about something, as the row or button of it would.
    OpenAbout {
        panel: String,
        arg: u32,
    },
    Close(String),
    /// Until nothing on screen is still loading.
    WaitReady,
    WaitFrames(u32),
    /// Activates the button in one of a panel's `GameObjects` slots.
    Click {
        panel: String,
        slot: usize,
    },
    Key(String),
    /// Every slot the panel's code reads has a node.
    AssertSlots(String),
    /// Activates a named button of any panel on screen, ported or not.
    ClickNode {
        panel: String,
        node: String,
    },
    AssertClosed(String),
    AssertVisible {
        panel: String,
        slot: usize,
    },
    AssertHidden {
        panel: String,
        slot: usize,
    },
    AssertText {
        panel: String,
        slot: usize,
        equals: String,
    },
    /// Saves `<name>.png`.
    Capture(String),
    /// Puts the client where a server would have to bring it, for a gameplay
    /// screen. A connected server's next snapshot replaces it.
    Put(ClientState),
    /// Shows a scrolling list of that many rows built from the shared pieces,
    /// as the panel `ScenarioList` with nodes `list`, `status` and `row1` on.
    List(usize),
    /// Turns the mouse wheel over a node.
    Wheel {
        panel: String,
        node: String,
        lines: f32,
    },
    /// Presses and releases the mouse on a node's middle; fails when something
    /// else is under the pointer there.
    Tap {
        panel: String,
        node: String,
    },
    AssertNodeText {
        panel: String,
        node: String,
        equals: String,
    },
    /// Writes `controls.json`: the controls with no action, of the open panels
    /// and of every panel the client loads.
    ReportControls,
}

/// What `put` sets; what is left out stays.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct ClientState {
    /// 0 is a death.
    #[serde(default)]
    pub hp: Option<u16>,
    /// The whole inventory, as item id and count.
    #[serde(default)]
    pub bag: Option<BTreeMap<i32, i32>>,
}

#[derive(Serialize, Debug)]
struct StepResult {
    step: String,
    status: &'static str,
    frames: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Serialize, Debug)]
struct Outcome<'a> {
    ok: bool,
    steps: &'a [StepResult],
    captures: &'a [String],
    missing_assets: &'a [String],
    errors: Vec<String>,
}

/// Errors logged since the start, filled by [`error_layer`].
#[derive(Resource, Clone, Default)]
pub struct ErrorLog(Arc<Mutex<Vec<String>>>);

#[derive(Resource)]
pub struct Run {
    scenario: Scenario,
    out: PathBuf,
    started: Instant,
    results: Vec<StepResult>,
    /// Frames spent in the current step.
    frames: u32,
    settled: u32,
    captures: Vec<String>,
    missing: Vec<String>,
    done: bool,
}

impl Run {
    fn new(scenario: Scenario, out: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        // A result from an earlier run must not pass for this one.
        match std::fs::remove_file(out.join("result.json")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
        Ok(Self {
            scenario,
            out,
            started: Instant::now(),
            results: Vec::new(),
            frames: 0,
            settled: 0,
            captures: Vec::new(),
            missing: Vec::new(),
            done: false,
        })
    }

    pub fn load(file: &Path, out: PathBuf) -> Result<Self, String> {
        let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let scenario =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        Self::new(scenario, out)
    }
}

struct ErrorCollector(ErrorLog);

impl<S: tracing::Subscriber> Layer<S> for ErrorCollector {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() != tracing::Level::ERROR {
            return;
        }
        struct Message(String);
        impl Visit for Message {
            fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        if let Ok(mut log) = self.0.0.lock()
            && log.len() < MAX_ERRORS
        {
            log.push(format!("{}: {}", event.metadata().target(), message.0));
        }
    }
}

/// For `LogPlugin::custom_layer`.
pub fn error_layer(app: &mut App) -> Option<BoxedLayer> {
    let log = ErrorLog::default();
    app.insert_resource(log.clone());
    Some(Box::new(ErrorCollector(log)))
}

struct ScenarioPlugin;

/// Where a scenario presses its keys, in `PreUpdate`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScenarioInput;

impl Plugin for ScenarioPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreUpdate, drive.after(InputSystems).in_set(ScenarioInput))
            .add_systems(Update, show_list_click);
    }
}

/// Adds the scenario to the game. A thread ends the process if frames stop.
pub fn install(app: &mut App, run: Run) {
    let limit = Duration::from_secs(run.scenario.seconds + 30);
    let result = run.out.join("result.json");
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        eprintln!("[smoke] the game stopped responding");
        let _ = std::fs::write(result, r#"{"ok": false, "errors": ["the game hung"]}"#);
        std::process::exit(1);
    });
    // A scenario plays with a new profile kept beside its screenshots: the
    // player's own is neither changed nor able to change what is captured.
    let profile = run.out.join("profile.json");
    let _ = std::fs::remove_file(&profile);
    app.insert_resource(PlayerProfileStorage(profile))
        .insert_resource(run)
        .insert_resource(bevy::winit::WinitSettings::continuous())
        .add_plugins(ScenarioPlugin)
        .add_systems(Last, record_missing_assets);
}

fn record_missing_assets(
    mut failures: MessageReader<bevy::asset::UntypedAssetLoadFailedEvent>,
    mut run: ResMut<Run>,
) {
    for failure in failures.read() {
        let path = failure.path.to_string();
        if !run.missing.contains(&path) {
            run.missing.push(path);
        }
    }
}

fn state_named(name: &str) -> Result<AppState, String> {
    STATES
        .into_iter()
        .find(|state| format!("{state:?}") == name)
        .ok_or_else(|| format!("no screen named {name}"))
}

fn key_named(name: &str) -> Result<KeyCode, String> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [
        KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO,
        KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    ];
    match name.as_bytes() {
        [letter @ b'A'..=b'Z'] => Ok(LETTERS[usize::from(letter - b'A')]),
        _ => match name {
            "Escape" => Ok(Escape),
            "Enter" => Ok(Enter),
            "Space" => Ok(Space),
            "Tab" => Ok(Tab),
            "Backspace" => Ok(Backspace),
            _ => Err(format!("no key named {name}")),
        },
    }
}

fn registered(world: &World, name: &str) -> Result<(&'static str, &'static [usize]), String> {
    world
        .resource::<PanelRegistry>()
        .0
        .iter()
        .find(|e| e.name == name)
        .map(|e| (e.name, e.slots))
        .ok_or_else(|| format!("no ported panel named {name}"))
}

fn open_panel(world: &mut World, name: &str) -> Option<BoundUiPanel> {
    world
        .query::<(&PortedPanel, &BoundUiPanel)>()
        .iter(world)
        .find(|(panel, _)| panel.0 == name)
        .map(|(_, bound)| bound.clone())
}

fn slot_node(world: &mut World, panel: &str, slot: usize) -> Result<Entity, String> {
    registered(world, panel)?;
    open_panel(world, panel)
        .ok_or_else(|| format!("{panel} is not open"))?
        .game_object_slot(slot)
        .ok_or_else(|| format!("{panel} has no node in slot {slot}"))
}

/// The node of that name, or else the child that takes its clicks: a toggle
/// with no size of its own is clicked on its picture.
fn named_node(world: &mut World, panel: &str, node: &str) -> Result<Entity, String> {
    let hitbox = world
        .query::<(Entity, &BoundNodeButtonMeta)>()
        .iter(world)
        .filter(|(_, meta)| meta.panel_name == panel && meta.node_name == node)
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>();
    if let Some(&entity) = hitbox.iter().find(|&&entity| visible(world, entity)) {
        return Ok(entity);
    }
    world
        .query::<&BoundUiPanel>()
        .iter(world)
        .find(|bound| bound.panel_name == panel)
        .ok_or_else(|| format!("{panel} is not on screen"))?
        .first(node)
        .ok_or_else(|| format!("{panel} has no node {node}"))
}

/// A player's click, which only a visible button gets.
fn activate(world: &mut World, entity: Entity, what: &str) -> Result<bool, String> {
    if world.get::<BoundNodeButtonMeta>(entity).is_none() {
        return Err(format!("{what} is not clickable"));
    }
    if !visible(world, entity) {
        return Err(format!("{what} is hidden"));
    }
    world.trigger(Activate { entity });
    Ok(true)
}

/// As the screen would show it: the nearest explicit visibility decides, and
/// nothing under a node without layout is drawn.
fn visible(world: &World, entity: Entity) -> bool {
    let mut at = Some(entity);
    let mut decided = None;
    while let Some(entity) = at {
        if world
            .get::<Node>(entity)
            .is_some_and(|n| n.display == Display::None)
        {
            return false;
        }
        if decided.is_none() {
            decided = match world.get::<Visibility>(entity) {
                Some(Visibility::Hidden) => Some(false),
                Some(Visibility::Visible) => Some(true),
                _ => None,
            };
        }
        at = world.get::<ChildOf>(entity).map(ChildOf::parent);
    }
    decided.unwrap_or(true)
}

fn text_under(world: &World, entity: Entity, into: &mut String) {
    if let Some(text) = world.get::<Text>(entity) {
        into.push_str(&text.0);
    }
    if let Some(span) = world.get::<TextSpan>(entity) {
        into.push_str(&span.0);
    }
    for &child in world.get::<Children>(entity).into_iter().flatten() {
        text_under(world, child, into);
    }
}

fn nothing_loading(world: &mut World) -> bool {
    let assets = world.resource::<AssetServer>().clone();
    let settled = |id: bevy::asset::UntypedAssetId| {
        assets.is_loaded_with_dependencies(id)
            || assets.get_load_state(id).is_some_and(|s| s.is_failed())
    };
    world
        .query::<&ImageNode>()
        .iter(world)
        .all(|node| node.image.path().is_none() || settled(node.image.id().untyped()))
        && world
            .query::<&WorldAssetRoot>()
            .iter(world)
            .all(|root| root.0.path().is_none() || settled(root.0.id().untyped()))
}

/// Sends the mouse to a node's middle, or does something with it there.
fn pointer(world: &mut World, entity: Entity, action: PointerAction) -> Result<(), String> {
    let (Some(node), Some(transform)) = (
        world.get::<ComputedNode>(entity),
        world.get::<UiGlobalTransform>(entity),
    ) else {
        return Err("the node has no layout".to_owned());
    };
    let position = transform.translation * node.inverse_scale_factor;
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .map_err(|e| e.to_string())?;
    let target = RenderTarget::Window(WindowRef::Primary)
        .normalize(Some(window))
        .ok_or("there is no window")?;
    world.write_message(PointerInput::new(
        PointerId::Mouse,
        Location { target, position },
        action,
    ));
    Ok(())
}

/// The mouse is over the node or one of its parts.
fn under_pointer(world: &World, node: Entity) -> bool {
    let Some(hovered) = world
        .get_resource::<HoverMap>()
        .and_then(|map| map.get(&PointerId::Mouse))
    else {
        return false;
    };
    hovered.keys().any(|&hit| {
        std::iter::successors(Some(hit), |&at| {
            world.get::<ChildOf>(at).map(ChildOf::parent)
        })
        .any(|at| at == node)
    })
}

/// Moves to the node and waits; an error if it is then not what the mouse is over.
fn hover(world: &mut World, frames: u32, node: Entity, what: &str) -> Result<bool, String> {
    pointer(world, node, PointerAction::Move { delta: Vec2::ZERO })?;
    if frames < HOVER_FRAMES {
        return Ok(false);
    }
    if under_pointer(world, node) {
        Ok(true)
    } else {
        Err(format!("{what} is covered or out of view"))
    }
}

/// The `list` step's screen.
#[derive(Component)]
struct ScenarioList;

fn spawn_list(world: &mut World, rows: usize) {
    let mut nodes = std::collections::HashMap::<String, Vec<Entity>>::new();
    let mut commands = world.commands();
    let font = TextFont {
        font: bevy::text::FontSource::sans_serif(),
        font_size: bevy::text::FontSize::Px(18.0),
        ..default()
    };
    let status = commands
        .spawn((Text::new(""), font.clone(), TextColor::WHITE))
        .id();
    let (list, viewport) = spawn_scroll_list(&mut commands, Val::Px(380.0), Val::Px(420.0));
    nodes.insert("status".to_owned(), vec![status]);
    nodes.insert("list".to_owned(), vec![viewport]);
    for index in 0..rows {
        let name = format!("row{}", index + 1);
        let share = (index + 1) as f32 / rows as f32;
        let icon = spawn_item_cell(
            &mut commands,
            Val::Px(40.0),
            LIST_ITEM,
            index as i32 + 1,
            Some(share),
        );
        let text = commands
            .spawn((
                Text::new(format!("Row {}", index + 1)),
                font.clone(),
                TextColor::WHITE,
            ))
            .id();
        let row = commands
            .spawn((
                ListCell(index),
                Button,
                Hovered::default(),
                BoundNodeButtonMeta {
                    panel_name: LIST.to_owned(),
                    node_name: name.clone(),
                    preview_mode: false,
                },
                Node {
                    height: Val::Px(44.0),
                    flex_shrink: 0.0,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(10.0),
                    ..default()
                },
                observe(
                    |activate: On<Activate>,
                     metas: Query<&BoundNodeButtonMeta>,
                     mut clicks: MessageWriter<BoundUiClick>| {
                        if let Ok(meta) = metas.get(activate.entity) {
                            clicks.write(BoundUiClick {
                                panel_name: meta.panel_name.clone(),
                                node_name: meta.node_name.clone(),
                                entity: activate.entity,
                            });
                        }
                    },
                ),
                ChildOf(viewport),
            ))
            .add_children(&[icon, text])
            .id();
        nodes.insert(name, vec![row]);
    }
    let frame = commands
        .spawn((
            Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                padding: UiRect::all(Val::Px(12.0)),
                ..default()
            },
            BackgroundColor(Color::srgb(0.05, 0.07, 0.11)),
        ))
        .add_children(&[status, list])
        .id();
    commands
        .spawn((
            ScenarioList,
            BoundUiPanel {
                panel_name: LIST.to_owned(),
                nodes,
                ..default()
            },
            GlobalZIndex(90),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .add_child(frame);
    world.flush();
}

/// Writes which row of the `list` step's screen was clicked.
fn show_list_click(
    mut clicks: MessageReader<BoundUiClick>,
    cells: Query<&ListCell>,
    parents: Query<&ChildOf>,
    lists: Query<&BoundUiPanel, With<ScenarioList>>,
    mut texts: Query<&mut Text>,
) {
    for click in clicks.read() {
        if click.panel_name == LIST
            && let Some(cell) = clicked_cell(click, &cells, &parents)
            && let Ok(panel) = lists.single()
            && let Some(status) = panel.first("status")
            && let Ok(mut text) = texts.get_mut(status)
        {
            text.0 = format!("Clicked row {}", cell + 1);
        }
    }
}

/// One frame of a step: `true` once it has passed.
fn advance(world: &mut World, run: &mut Run, step: &Step) -> Result<bool, String> {
    let first = run.frames == 0;
    match step {
        Step::Goto(name) => {
            let target = state_named(name)?;
            if *world.resource::<State<AppState>>().get() == target {
                return Ok(true);
            }
            if first {
                world.resource_mut::<NextState<AppState>>().set(target);
            }
            Ok(false)
        }
        Step::WaitState(name) => {
            Ok(*world.resource::<State<AppState>>().get() == state_named(name)?)
        }
        Step::Open(name) => {
            let (panel, _) = registered(world, name)?;
            if first {
                world.write_message(OpenPorted(panel));
            }
            Ok(open_panel(world, name).is_some())
        }
        Step::OpenAbout { panel: name, arg } => {
            let (panel, _) = registered(world, name)?;
            if first {
                world.write_message(OpenPortedAbout(panel, *arg));
            }
            Ok(open_panel(world, name).is_some())
        }
        Step::Close(name) => {
            let (panel, _) = registered(world, name)?;
            if first {
                world.write_message(ClosePorted(panel));
            }
            Ok(open_panel(world, name).is_none())
        }
        Step::WaitReady => {
            run.settled = if nothing_loading(world) {
                run.settled + 1
            } else {
                0
            };
            Ok(run.settled >= SETTLED_FRAMES)
        }
        Step::WaitFrames(frames) => Ok(run.frames >= *frames),
        Step::Click { panel, slot } => {
            let entity = slot_node(world, panel, *slot)?;
            activate(world, entity, &format!("{panel} slot {slot}"))
        }
        Step::ClickNode { panel, node } => {
            let entity = named_node(world, panel, node)?;
            activate(world, entity, &format!("{panel} node {node}"))
        }
        Step::AssertClosed(name) => {
            registered(world, name)?;
            match open_panel(world, name) {
                None => Ok(true),
                Some(_) => Err(format!("{name} is open")),
            }
        }
        Step::Key(name) => {
            let key = key_named(name)?;
            let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
            if first {
                keys.press(key);
                Ok(false)
            } else {
                keys.release(key);
                Ok(true)
            }
        }
        Step::AssertSlots(name) => {
            let (_, slots) = registered(world, name)?;
            let bound = open_panel(world, name).ok_or_else(|| format!("{name} is not open"))?;
            let missing: Vec<_> = slots
                .iter()
                .filter(|&&slot| bound.game_object_slot(slot).is_none())
                .collect();
            if missing.is_empty() {
                Ok(true)
            } else {
                Err(format!("{name} has no node in slots {missing:?}"))
            }
        }
        Step::AssertVisible { panel, slot } | Step::AssertHidden { panel, slot } => {
            let entity = slot_node(world, panel, *slot)?;
            let wanted = matches!(step, Step::AssertVisible { .. });
            if visible(world, entity) == wanted {
                Ok(true)
            } else {
                let found = if wanted { "hidden" } else { "visible" };
                Err(format!("{panel} slot {slot} is {found}"))
            }
        }
        Step::AssertText {
            panel,
            slot,
            equals,
        } => {
            let entity = slot_node(world, panel, *slot)?;
            let mut text = String::new();
            text_under(world, entity, &mut text);
            if text == *equals {
                Ok(true)
            } else {
                Err(format!("{panel} slot {slot} reads {text:?}"))
            }
        }
        Step::Put(state) => {
            let mut client = world
                .get_resource_mut::<NetClientState>()
                .ok_or("there is no client")?;
            if let Some(hp) = state.hp {
                client.hp = hp;
            }
            if let Some(bag) = &state.bag {
                client.put_inventory(bag.clone());
                // The bag follows the inventory only in a battle; a screen opened
                // about one of its stacks needs them elsewhere too.
                if world.contains_resource::<BagMgr>() && world.contains_resource::<GameConfigs>() {
                    world.resource_scope(|world, mut stacks: Mut<BagMgr>| {
                        stacks.sync_from_inventory(bag, world.resource::<GameConfigs>());
                    });
                }
            }
            Ok(true)
        }
        Step::List(rows) => {
            spawn_list(world, *rows);
            Ok(true)
        }
        Step::Wheel { panel, node, lines } => {
            let entity = named_node(world, panel, node)?;
            if !hover(world, run.frames, entity, node)? {
                return Ok(false);
            }
            let window = world
                .query_filtered::<Entity, With<PrimaryWindow>>()
                .single(world)
                .map_err(|e| e.to_string())?;
            world.write_message(MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.0,
                y: *lines,
                phase: TouchPhase::Moved,
                window,
            });
            Ok(true)
        }
        Step::Tap { panel, node } => {
            let entity = named_node(world, panel, node)?;
            if run.frames <= HOVER_FRAMES {
                if hover(world, run.frames, entity, node)? {
                    pointer(world, entity, PointerAction::Press(PointerButton::Primary))?;
                }
                return Ok(false);
            }
            pointer(world, entity, PointerAction::Release(PointerButton::Primary))?;
            Ok(true)
        }
        Step::AssertNodeText {
            panel,
            node,
            equals,
        } => {
            let entity = named_node(world, panel, node)?;
            let mut text = String::new();
            text_under(world, entity, &mut text);
            if text == *equals {
                Ok(true)
            } else {
                Err(format!("{panel} node {node} reads {text:?}"))
            }
        }
        Step::ReportControls => {
            let open = panel_report::unbound_open_controls(world)?;
            let registry = world
                .get_resource::<PanelRegistry>()
                .ok_or("there is no panel registry")?;
            let all = panel_report::unbound_controls(registry)?;
            let listed = |panels: &BTreeMap<String, Vec<String>>| {
                panels
                    .iter()
                    .map(|(panel, names)| {
                        (panel.clone(), serde_json::json!({"count": names.len(), "unbound": names}))
                    })
                    .collect::<serde_json::Map<_, _>>()
            };
            let report = serde_json::json!({"open": listed(&open), "loaded": listed(&all)});
            let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
            let path = run.out.join("controls.json");
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(true)
        }
        Step::Capture(name) => {
            if name.is_empty() || name.contains(['/', '\\', '.']) {
                return Err(format!("{name:?} is not a file name"));
            }
            let file = format!("{name}.png");
            let path = run.out.join(&file);
            if first {
                match std::fs::remove_file(&path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(e.to_string());
                    }
                    _ => {}
                }
                world
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path));
                return Ok(false);
            }
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
                run.captures.push(file);
                return Ok(true);
            }
            Ok(false)
        }
    }
}

fn drive(world: &mut World) {
    if world.resource::<Run>().done {
        return;
    }
    world.resource_scope(|world, mut run: Mut<Run>| {
        let index = run.results.len();
        let Some(step) = run.scenario.steps.get(index).cloned() else {
            return finish(world, &mut run);
        };
        let limit = match step {
            Step::WaitFrames(frames) => frames.saturating_add(1),
            _ => run.scenario.step_frames,
        };
        let outcome = if run.started.elapsed() > Duration::from_secs(run.scenario.seconds) {
            Err("the time limit passed".to_owned())
        } else {
            match advance(world, &mut run, &step) {
                Ok(false) if run.frames >= limit => Err(format!("not done in {limit} frames")),
                other => other,
            }
        };
        run.frames += 1;
        let (status, message) = match outcome {
            Ok(false) => return,
            Ok(true) => ("passed", None),
            Err(message) => ("failed", Some(message)),
        };
        let frames = run.frames;
        run.results.push(StepResult {
            step: format!("{step:?}"),
            status,
            frames,
            message,
        });
        run.frames = 0;
        run.settled = 0;
        if status == "failed" {
            finish(world, &mut run);
        }
    });
}

fn finish(world: &mut World, run: &mut Run) {
    run.done = true;
    let ran = run.results.len();
    let skipped: Vec<_> = run.scenario.steps[ran..]
        .iter()
        .map(|step| StepResult {
            step: format!("{step:?}"),
            status: "not_run",
            frames: 0,
            message: None,
        })
        .collect();
    run.results.extend(skipped);
    let errors = world
        .get_resource::<ErrorLog>()
        .and_then(|log| log.0.lock().ok().map(|e| e.clone()))
        .unwrap_or_default();
    let ok = run.results.iter().all(|r| r.status == "passed")
        && run.missing.is_empty()
        && errors.is_empty();
    let outcome = Outcome {
        ok,
        steps: &run.results,
        captures: &run.captures,
        missing_assets: &run.missing,
        errors,
    };
    let written = serde_json::to_vec_pretty(&outcome)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            std::fs::write(run.out.join("result.json"), bytes).map_err(|e| e.to_string())
        });
    if let Err(error) = &written {
        eprintln!("[smoke] result.json: {error}");
    }
    for failed in outcome.steps.iter().filter(|r| r.status == "failed") {
        eprintln!(
            "[smoke] {}: {}",
            failed.step,
            failed.message.as_deref().unwrap_or_default()
        );
    }
    eprintln!(
        "[smoke] {}; {} missing assets, {} errors",
        if ok { "passed" } else { "failed" },
        outcome.missing_assets.len(),
        outcome.errors.len()
    );
    world.write_message(if ok && written.is_ok() {
        AppExit::Success
    } else {
        AppExit::error()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::panel_loader::{BoundUiClick, UiPreviewInteractionState};

    #[derive(Resource, Default)]
    struct Clicks(Vec<(String, String)>);

    fn record_clicks(mut clicks: MessageReader<BoundUiClick>, mut seen: ResMut<Clicks>) {
        let new = clicks.read();
        seen.0
            .extend(new.map(|c| (c.panel_name.clone(), c.node_name.clone())));
    }

    /// Runs the step machine headless; returns the parsed `result.json` and
    /// the clicks the panels received.
    fn play(name: &str, scenario: &str) -> (serde_json::Value, Vec<(String, String)>) {
        let out = std::env::temp_dir().join(format!("smoke-{}-{name}", std::process::id()));
        let run = Run::new(serde_json::from_str(scenario).unwrap(), out.clone()).unwrap();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::state::app::StatesPlugin,
        ))
        .init_asset::<Image>()
        .init_asset::<Font>()
        .init_asset::<bevy::world_serialization::WorldAsset>()
        .init_state::<AppState>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<UiPreviewInteractionState>()
        .init_resource::<crate::net::transport::NetClientState>()
        .init_resource::<Clicks>()
        .insert_resource(run)
        .add_plugins((crate::ported::PortedPlugin, ScenarioPlugin))
        .add_systems(Update, record_clicks);
        for _ in 0..20_000 {
            app.update();
            if app.world().resource::<Run>().done {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let text = std::fs::read_to_string(out.join("result.json")).expect("no result.json");
        std::fs::remove_dir_all(out).unwrap();
        let result = serde_json::from_str(&text).unwrap();
        (result, std::mem::take(&mut app.world_mut().resource_mut::<Clicks>().0))
    }

    fn statuses(result: &serde_json::Value) -> Vec<&str> {
        result["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["status"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn a_scenario_opens_clicks_and_closes_a_panel() {
        let (result, clicks) = play(
            "open",
            r#"{"steps": [
                {"goto": "LoginLobby"},
                {"open": "AnnouncePanel"},
                "wait_ready",
                {"assert_slots": "AnnouncePanel"},
                {"assert_visible": {"panel": "AnnouncePanel", "slot": 2}},
                {"click": {"panel": "AnnouncePanel", "slot": 2}},
                {"key": "Escape"},
                {"close": "AnnouncePanel"}
            ]}"#,
        );
        assert_eq!(result["ok"], true, "{result:#}");
        assert_eq!(statuses(&result), ["passed"; 8]);
        assert_eq!(clicks.len(), 1, "{clicks:?}");
        assert_eq!(clicks[0].0, "AnnouncePanel");
    }

    #[test]
    fn a_scenario_puts_client_state_and_lists_rows() {
        let (result, _) = play(
            "state",
            r#"{"steps": [
                {"put": {"hp": 0, "bag": {"50001": 100}}},
                {"list": 40},
                {"assert_node_text": {"panel": "ScenarioList", "node": "row30", "equals": "Row 30"}},
                {"click_node": {"panel": "ScenarioList", "node": "row30"}},
                {"wait_frames": 2},
                {"assert_node_text": {"panel": "ScenarioList", "node": "status", "equals": "Clicked row 30"}}
            ]}"#,
        );
        assert_eq!(result["ok"], true, "{result:#}");
    }

    #[test]
    fn a_missing_panel_or_an_endless_wait_fails_the_run() {
        let (result, _) = play(
            "missing",
            r#"{"steps": [{"open": "NoSuchPanel"}, "wait_ready"]}"#,
        );
        assert_eq!(result["ok"], false);
        assert_eq!(statuses(&result), ["failed", "not_run"]);
        assert_eq!(
            result["steps"][0]["message"],
            "no ported panel named NoSuchPanel"
        );

        // Nothing renders here, so the screenshot never arrives.
        let (result, _) = play(
            "endless",
            r#"{"step_frames": 5, "steps": [{"capture": "a"}]}"#,
        );
        assert_eq!(result["steps"][0]["message"], "not done in 5 frames");
    }
}
