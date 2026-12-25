//! Unity-style objects and lifecycle on Bevy ECS. All application code stays in Rust.
pub use bevy::prelude::Transform;
use bevy::prelude::*;
pub use devx_unity_schema as schema;
use devx_unity_schema::{ObjectId, scene::ComponentData};
use std::collections::{HashMap, HashSet};
pub mod animation;
pub mod environment;
pub mod navigation;
pub mod particles;
pub mod physics;
#[cfg(feature = "presentation")]
pub mod presentation;
pub mod scenes;
pub mod ui;

#[derive(Component, Debug)]
#[require(Transform)]
pub struct GameObject {
    pub id: ObjectId,
    pub active_self: bool,
    pub active_in_hierarchy: bool,
}
/// Components live on separate entities so repeated types and component PathIDs survive.
#[derive(Component, Debug)]
pub struct UnityComponent {
    pub owner: Entity,
    pub data: ComponentData,
}
#[derive(Component, Debug, Default)]
pub struct MonoBehaviour {
    pub enabled: bool,
    awake: bool,
    active: bool,
    started: bool,
}
impl MonoBehaviour {
    pub fn is_active_and_enabled(&self) -> bool {
        self.active
    }
}
#[derive(Asset, TypePath, Debug, serde::Deserialize, serde::Serialize)]
pub struct ScriptableObject {
    pub id: ObjectId,
    pub fields: serde_json::Value,
}

#[derive(Resource, Debug)]
pub struct UnityTime {
    pub time_scale: f32,
    pub delta: f32,
    pub unscaled_delta: f32,
    pub elapsed: f64,
    pub frame: u64,
    pub fixed_delta: f32,
    accumulator: f32,
    pub manual_delta: Option<f32>,
}
impl Default for UnityTime {
    fn default() -> Self {
        Self {
            time_scale: 1.,
            delta: 0.,
            unscaled_delta: 0.,
            elapsed: 0.,
            frame: 0,
            fixed_delta: 0.02,
            accumulator: 0.,
            manual_delta: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Phase {
    Awake,
    OnEnable,
    Start,
    FixedUpdate,
    Update,
    LateUpdate,
    OnDisable,
    OnDestroy,
}
#[derive(Event, Debug, Clone)]
pub struct Lifecycle {
    pub phase: Phase,
    pub component: Entity,
    pub owner: Entity,
}
#[derive(Event, Debug, Clone)]
pub struct Invocation {
    pub target: Entity,
    pub method: String,
    pub argument: serde_json::Value,
}
#[derive(Clone, Default, Debug)]
pub struct UnityEvent {
    pub listeners: Vec<(Entity, String)>,
}
impl UnityEvent {
    pub fn invoke(&self, world: &mut World, argument: serde_json::Value) {
        for (target, method) in &self.listeners {
            if world.get_entity(*target).is_ok() {
                world.trigger(Invocation {
                    target: *target,
                    method: method.clone(),
                    argument: argument.clone(),
                })
            }
        }
    }
}
#[derive(Clone, Debug)]
pub enum Yield {
    NextFrame,
    Seconds(f32),
    Realtime(f32),
}
type CoroutineTask = dyn FnMut(&mut World) -> Option<Yield> + Send + Sync;

struct Coroutine {
    first_frame: u64,
    owner: Entity,
    wait: Yield,
    task: Box<CoroutineTask>,
}
#[derive(Resource, Default)]
struct Coroutines(Vec<Coroutine>);
/// Run to the first yield immediately. Returning None ends the coroutine.
pub fn start_coroutine(
    world: &mut World,
    owner: Entity,
    mut task: impl FnMut(&mut World) -> Option<Yield> + Send + Sync + 'static,
) {
    if world
        .get::<GameObject>(owner)
        .is_some_and(|go| go.active_in_hierarchy)
        && let Some(wait) = task(world)
    {
        let first_frame = world.resource::<UnityTime>().frame + 1;
        world.resource_mut::<Coroutines>().0.push(Coroutine {
            first_frame,
            owner,
            wait,
            task: Box::new(task),
        })
    }
}
fn resume(world: &mut World) {
    let time = world.resource::<UnityTime>();
    let (dt, real, frame) = (time.delta, time.unscaled_delta, time.frame);
    let tasks = std::mem::take(&mut world.resource_mut::<Coroutines>().0);
    for mut co in tasks {
        if !world
            .get::<GameObject>(co.owner)
            .is_some_and(|go| go.active_in_hierarchy)
        {
            continue;
        }
        let ready = frame >= co.first_frame
            && match &mut co.wait {
                Yield::NextFrame => true,
                Yield::Seconds(t) => {
                    *t -= dt;
                    *t <= 0.
                }
                Yield::Realtime(t) => {
                    *t -= real;
                    *t <= 0.
                }
            };
        if ready {
            let Some(wait) = (co.task)(world) else {
                continue;
            };
            co.wait = wait;
        }
        world.resource_mut::<Coroutines>().0.push(co);
    }
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitySet {
    Load,
    Update,
    Simulate,
    Late,
}
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Simulation {
    Animate,
    Navigate,
    Collide,
    Effects,
}
pub struct UnityRuntimePlugin;
impl Plugin for UnityRuntimePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<TransformPlugin>() {
            app.add_plugins(TransformPlugin);
        }
        app.init_resource::<UnityTime>()
            .init_resource::<Coroutines>()
            .configure_sets(
                Update,
                (
                    UnitySet::Load,
                    UnitySet::Update,
                    UnitySet::Simulate,
                    UnitySet::Late,
                )
                    .chain(),
            )
            .configure_sets(
                Update,
                (
                    Simulation::Animate,
                    Simulation::Navigate,
                    Simulation::Collide,
                    Simulation::Effects,
                )
                    .chain()
                    .in_set(UnitySet::Simulate),
            )
            .add_systems(Update, update.in_set(UnitySet::Update))
            .add_systems(Update, (resume, late).chain().in_set(UnitySet::Late))
            .add_plugins((
                scenes::ScenesPlugin,
                ui::UiPlugin,
                animation::AnimationPlugin,
                physics::PhysicsPlugin,
                environment::EnvironmentPlugin,
            ));
    }
}
fn active_objects(world: &mut World) -> HashSet<Entity> {
    let mut children: HashMap<Entity, Vec<Entity>> = HashMap::new();
    let mut queue = Vec::new();
    let mut query = world.query::<(Entity, &GameObject, Option<&ChildOf>)>();
    for (id, go, parent) in query.iter(world) {
        if go.active_self {
            if let Some(p) = parent.filter(|p| world.get::<GameObject>(p.parent()).is_some()) {
                children.entry(p.parent()).or_default().push(id)
            } else {
                queue.push(id)
            }
        }
    }
    let mut active = HashSet::new();
    while let Some(e) = queue.pop() {
        if active.insert(e)
            && let Some(kids) = children.remove(&e)
        {
            queue.extend(kids)
        }
    }
    let mut query = world.query::<(Entity, &mut GameObject)>();
    for (id, mut go) in query.iter_mut(world) {
        let state = active.contains(&id);
        if go.active_in_hierarchy != state {
            go.active_in_hierarchy = state;
        }
    }
    active
}
fn scripts(world: &mut World) -> Vec<(Entity, Entity)> {
    let mut q = world.query_filtered::<(Entity, &UnityComponent), With<MonoBehaviour>>();
    let mut result: Vec<_> = q.iter(world).map(|(id, c)| (id, c.owner)).collect();
    result.sort_by_key(|x| x.0);
    result
}
fn send(world: &mut World, component: Entity, owner: Entity, phase: Phase) {
    world.trigger(Lifecycle {
        phase,
        component,
        owner,
    });
}
fn broadcast(world: &mut World, items: &[(Entity, Entity)], phase: Phase) {
    for &(id, owner) in items {
        if world
            .get::<MonoBehaviour>(id)
            .is_some_and(|b| b.active && b.enabled && b.started)
        {
            send(world, id, owner, phase)
        }
    }
}
fn update(world: &mut World) {
    let real = world
        .get_resource::<Time<Real>>()
        .map_or(0., |t| t.delta_secs());
    let steps = {
        let mut t = world.resource_mut::<UnityTime>();
        t.unscaled_delta = t.manual_delta.unwrap_or(real).max(0.);
        t.delta = t.unscaled_delta * t.time_scale.max(0.);
        t.elapsed += f64::from(t.delta);
        t.frame += 1;
        t.accumulator += t.delta;
        let fixed = t.fixed_delta.max(0.0001);
        let count = ((t.accumulator / fixed).floor() as usize).min(256);
        t.accumulator -= count as f32 * fixed;
        count
    };
    let items = refresh_activity(world);
    for &(id, owner) in &items {
        if let Some(mut b) = world.get_mut::<MonoBehaviour>(id)
            && b.active
            && !b.started
        {
            b.started = true;
            send(world, id, owner, Phase::Start)
        }
    }
    for _ in 0..steps {
        broadcast(world, &items, Phase::FixedUpdate)
    }
    broadcast(world, &items, Phase::Update);
}
fn late(world: &mut World) {
    let items = scripts(world);
    broadcast(world, &items, Phase::LateUpdate);
}

/// Synchronize the hierarchy before the next callback, including same-frame toggles.
pub fn set_active(world: &mut World, entity: Entity, active: bool) {
    if let Some(mut go) = world.get_mut::<GameObject>(entity)
        && go.active_self != active
    {
        go.active_self = active;
        refresh_activity(world);
    }
}
fn refresh_activity(world: &mut World) -> Vec<(Entity, Entity)> {
    let active = active_objects(world);
    let items = scripts(world);
    for &(id, owner) in &items {
        let Some(mut b) = world.get_mut::<MonoBehaviour>(id) else {
            continue;
        };
        if active.contains(&owner) && !b.awake {
            b.awake = true;
            send(world, id, owner, Phase::Awake)
        }
        let Some(mut b) = world.get_mut::<MonoBehaviour>(id) else {
            continue;
        };
        let now = active.contains(&owner) && b.enabled;
        if b.active != now {
            b.active = now;
            send(
                world,
                id,
                owner,
                if now {
                    Phase::OnEnable
                } else {
                    Phase::OnDisable
                },
            );
        }
    }
    world
        .resource_mut::<Coroutines>()
        .0
        .retain(|co| active.contains(&co.owner));
    items
}
