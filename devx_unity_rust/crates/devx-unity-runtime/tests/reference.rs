use bevy::prelude::*;
use devx_unity_runtime::{
    animation::{AnimationEvent, Animator},
    scenes::{LoadMode, SceneManager, instantiate, unload},
    ui::{Canvas, UiBindings, compute_panel_canvas_metrics, reflow_panel_doc},
    *,
};
use devx_unity_schema::{ObjectId, animator::SimParamValue, scene::Scene, ui::UiPanelDoc};
use serde_json::json;
use std::fs;

fn app(delta: f32) -> App {
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin);
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(delta);
    app
}
fn scene() -> Scene {
    serde_json::from_str(include_str!(
        "../../../fixtures/reference/hierarchy.unity.json"
    ))
    .unwrap()
}
fn lookup(app: &App, instance: u64, file: &str, path_id: i64) -> Entity {
    app.world().resource::<SceneManager>().loaded[&instance].entities[&ObjectId::new(file, path_id)]
}
mod common;
/// The serialized fields of a `ParticleSystem`, as a sidecar holds them, cut to what the runtime
/// needs to emit and to age particles.
fn particle_fields(play_on_awake: bool, rate: u32) -> serde_json::Value {
    let constant = |value: f32| json!({"minMaxState": 0, "scalar": value, "minScalar": value});
    json!({
        "lengthInSec": 5, "looping": true, "playOnAwake": play_on_awake, "simulationSpeed": 1,
        "moveWithTransform": 0,
        "InitialModule": {"startLifetime": constant(0.25), "maxNumParticles": 1000},
        "EmissionModule": {"enabled": rate > 0, "rateOverTime": constant(rate as f32),
            "rateOverDistance": constant(0.0), "m_Bursts": []},
    })
}
fn compare(name: &str, write: impl FnOnce(&std::path::Path)) -> Result<(), String> {
    common::compare("reference-actual", name, write)
}
#[derive(Resource, Default)]
struct Trace(Vec<Phase>);
#[test]
fn lifecycle_and_parent_activity() {
    let mut app = app(0.01);
    app.init_resource::<Trace>()
        .add_observer(|e: On<Lifecycle>, mut trace: ResMut<Trace>| trace.0.push(e.phase));
    let id = instantiate(app.world_mut(), &scene(), LoadMode::Single).unwrap();
    let parent = lookup(&app, id, "Probe.unity", 1);
    app.update();
    set_active(app.world_mut(), parent, false);
    set_active(app.world_mut(), parent, true);
    assert!(unload(app.world_mut(), id));
    let trace = &app.world().resource::<Trace>().0;
    compare("lifecycle.json", |path| {
        fs::write(path, json!({"events":trace}).to_string()).unwrap()
    })
    .unwrap();
}
#[derive(Resource, Default)]
struct Steps(Vec<f32>);
#[test]
fn transform_pose_events_transitions_and_root_motion() {
    let mut app = app(0.25);
    app.init_resource::<Steps>()
        .add_observer(|e: On<AnimationEvent>, mut steps: ResMut<Steps>| {
            assert_eq!(e.method, "Step");
            steps.0.push(e.time)
        });
    let id = instantiate(app.world_mut(), &scene(), LoadMode::Single).unwrap();
    let parent = lookup(&app, id, "Probe.unity", 1);
    let child = lookup(&app, id, "Probe.unity", 2);
    app.update();
    let pos = app
        .world()
        .get::<GlobalTransform>(child)
        .unwrap()
        .translation();
    set_active(app.world_mut(), parent, false);
    let active = app
        .world()
        .get::<GameObject>(child)
        .unwrap()
        .active_in_hierarchy;
    let movement: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/reference/movement.unity.json"
    ))
    .unwrap();
    let transition = &movement.objects[0].components[0]
        .controller
        .as_ref()
        .unwrap()
        .graph
        .state_machines[0]
        .states[0]
        .transitions[0];
    let id = instantiate(app.world_mut(), &movement, LoadMode::Single).unwrap();
    assert!(app.world().get_entity(child).is_err());
    let actor = lookup(&app, id, "Motion.unity", 1);
    let anim = lookup(&app, id, "Motion.unity", 2);
    let mut pose = vec![];
    for _ in 0..3 {
        app.update();
        pose.push(app.world().get::<Transform>(actor).unwrap().translation.x)
    }
    let sample = json!({
        "position": pos.to_array(), "active": active, "pose": pose,
        "eventTime": app.world().resource::<Steps>().0[0],
        "transitionDuration": transition.duration,
        "speedThreshold": transition.conditions[0].threshold
    });
    compare("motion.json", |path| {
        fs::write(path, sample.to_string()).unwrap()
    })
    .unwrap();
    app.update();
    app.update();
    assert_eq!(
        app.world().get::<Transform>(actor).unwrap().translation.x,
        -2.5
    );
    assert_eq!(app.world().resource::<Steps>().0.len(), 2);
    app.world_mut()
        .get_mut::<Animator>(anim)
        .unwrap()
        .state
        .params
        .insert("Speed".into(), SimParamValue::Float(2.));
    app.update();
    app.update();
    assert_eq!(
        app.world()
            .get::<Animator>(anim)
            .unwrap()
            .last
            .as_ref()
            .unwrap()
            .transition_alpha,
        0.5
    );
    app.update();
    assert_eq!(
        app.world()
            .get::<Animator>(anim)
            .unwrap()
            .state
            .current_state_idx,
        1
    );
}
#[test]
fn canvas_bindings_and_three_resolution_masks() {
    let mut app = app(0.01);
    let doc: UiPanelDoc =
        serde_json::from_str(include_str!("../../../fixtures/reference/canvas.json")).unwrap();
    let panel = app.world_mut().spawn(Canvas(doc.clone())).id();
    app.update();
    let target = app
        .world()
        .get::<UiBindings>(panel)
        .unwrap()
        .0
        .values()
        .next()
        .unwrap();
    assert_eq!(app.world().get::<Name>(*target).unwrap().as_str(), "Button");
    let mut failures = Vec::new();
    for w in [1280, 1920, 2560] {
        let h = w * 9 / 16;
        let metrics = compute_panel_canvas_metrics(&doc, Vec2::new(w as f32, h as f32), true);
        let reflow = reflow_panel_doc(&doc, metrics.canvas_size);
        let [x, y, width, height] = reflow.root.children[0]
            .canvas_rect
            .map(|n| (n * metrics.scale).round() as u32);
        let mut mask = image::RgbaImage::new(w, h);
        for j in y..y.saturating_add(height).min(h) {
            for i in x..x.saturating_add(width).min(w) {
                mask.put_pixel(i, j, image::Rgba([255; 4]))
            }
        }
        if let Err(error) = compare(&format!("canvas-{w}.png"), |path| mask.save(path).unwrap()) {
            failures.push(error);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn instances_are_isolated_and_invalid_replacement_is_atomic() {
    let mut app = app(0.01);
    let mut data = scene();
    let first = instantiate(app.world_mut(), &data, LoadMode::Single).unwrap();
    let second = instantiate(app.world_mut(), &data, LoadMode::Additive).unwrap();
    assert_ne!(
        lookup(&app, first, "Probe.unity", 1),
        lookup(&app, second, "Probe.unity", 1)
    );
    data.objects[0].parent = Some(data.objects[1].id.clone());
    assert!(instantiate(app.world_mut(), &data, LoadMode::Single).is_err());
    assert_eq!(app.world().resource::<SceneManager>().loaded.len(), 2);
}
#[test]
fn paused_coroutines_and_ordered_events() {
    let mut app = app(0.25);
    app.init_resource::<Steps>()
        .add_observer(|e: On<Invocation>, mut steps: ResMut<Steps>| {
            steps.0.push(e.method.parse().unwrap())
        });
    let id = instantiate(app.world_mut(), &scene(), LoadMode::Single).unwrap();
    app.update();
    let owner = lookup(&app, id, "Probe.unity", 1);
    let event = UnityEvent {
        listeners: vec![(owner, "1".into()), (owner, "2".into())],
    };
    event.invoke(app.world_mut(), json!(0));
    for (wait, value) in [(Yield::Seconds(0.5), 4.), (Yield::Realtime(0.5), 3.)] {
        let mut wait = Some(wait);
        start_coroutine(app.world_mut(), owner, move |world| {
            if wait.is_none() {
                world.resource_mut::<Steps>().0.push(value)
            }
            wait.take()
        });
    }
    app.world_mut().resource_mut::<UnityTime>().time_scale = 0.;
    app.update();
    app.update();
    assert_eq!(app.world().resource::<Steps>().0, vec![1., 2., 3.]);
    app.world_mut().resource_mut::<UnityTime>().time_scale = 1.;
    app.update();
    app.update();
    assert_eq!(app.world().resource::<Steps>().0, vec![1., 2., 3., 4.]);
}

#[test]
fn rotated_queries_and_route_outcomes() {
    use devx_unity_runtime::physics::PhysicsWorld;
    let mut app = app(0.02);
    let mut data: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/reference/navigation.unity.json"
    ))
    .unwrap();
    // Use ten-unit tiles and add the separated island from WorldReference.cs.
    let mesh = data.nav_mesh.as_mut().unwrap();
    for p in &mut mesh.vertices {
        *p = p.map(|x| x * 10.);
    }
    mesh.vertices.extend([
        [-30., 0., 0.],
        [-40., 0., 0.],
        [-30., 0., 10.],
        [-40., 0., 10.],
    ]);
    mesh.triangles.extend([[8, 9, 10], [9, 10, 11]]);
    let rotation = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_4);
    data.objects = vec![
        serde_json::from_value(json!({
            "id":{"source_file":"World.unity","path_id":1},"name":"Panel",
            "transform":{"rotation":rotation.to_array()},
            "components":[{"id":{"source_file":"World.unity","path_id":2},"kind":"BoxCollider",
                "fields":{"m_Size":{"x":6,"y":2,"z":0.2}}}]
        }))
        .unwrap(),
    ];
    let instance = instantiate(app.world_mut(), &data, LoadMode::Single).unwrap();
    app.update();
    let physics = app.world().resource::<PhysicsWorld>();
    let n = Vec3::new(1., 0., 1.).normalize();
    let (_, distance, normal) = physics.raycast(n * 4., -n, 5.).unwrap();
    let contacts = physics.overlap_sphere(n * 0.19, 0.1).count();
    let corner = physics.overlap_sphere(Vec3::new(1.5, 0., 1.5), 0.1).count();
    let collider = lookup(&app, instance, "World.unity", 2);
    app.world_mut()
        .get_mut::<UnityComponent>(collider)
        .unwrap()
        .data
        .enabled = false;
    app.update();
    let hit = app
        .world()
        .resource::<PhysicsWorld>()
        .raycast(n * 4., -n, 5.)
        .is_some();
    let mesh = app.world().resource::<SceneManager>().loaded[&instance]
        .nav_mesh
        .as_ref()
        .unwrap();
    let start = Vec3::new(17.5, 0., 5.);
    let goal = Vec3::new(5., 0., 17.5);
    let path = mesh.calculate_path(start, goal);
    let direct = (goal - start).normalize();
    let sample = json!({
        "rayDistance":distance, "rayNormal":normal.to_array(), "sphereContacts":contacts,
        "cornerContacts":corner,"hitAfterDisable":hit,
        "complete":path.as_ref().is_ok_and(|points|points.back()==Some(&goal)),
        "detour":path.as_ref().is_ok_and(|points|points.iter().any(|p|(*p-start).cross(direct).length()>0.001)),
        "islandReachable":mesh.calculate_path(start,Vec3::new(35.,0.,5.)).is_ok(),
    });
    compare("world.json", |file| {
        fs::write(file, sample.to_string()).unwrap()
    })
    .unwrap();
}

fn component(id: i64, kind: &str, fields: serde_json::Value) -> schema::scene::ComponentData {
    serde_json::from_value(json!({
        "id":{"source_file":"World","path_id":id},"kind":kind,"fields":fields
    }))
    .unwrap()
}

#[test]
fn particle_systems_take_the_typed_form_and_the_local_scale() {
    use devx_unity_runtime::environment::ParticleSystem;
    use devx_unity_schema::particle::*;
    let constant = |value| MinMaxCurve::Constant { value };
    // It differs from the serialized fields in each value that is checked.
    let typed = ParticleSystemData {
        duration: 1.0,
        play_on_awake: true,
        simulation_speed: 1.0,
        scaling_mode: 1,
        max_particles: 100,
        start_lifetime: constant(3.0),
        emission: Some(Emission {
            bursts: vec![Burst {
                time: 0.0,
                count: constant(5.0),
                cycles: 1,
                interval: 0.0,
                probability: 1.0,
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let system: devx_unity_schema::scene::ComponentData = serde_json::from_value(json!({
        "id": {"source_file": "World", "path_id": 1}, "kind": "ParticleSystem",
        "fields": particle_fields(true, 8), "particle_system": typed,
    }))
    .unwrap();
    let mut app = app(0.25);
    let mut data = scene();
    data.objects.truncate(1);
    data.objects[0].transform = Default::default();
    data.objects[0].transform.scale = [2.0; 3];
    data.objects[0].components = vec![system];
    let id = instantiate(app.world_mut(), &data, LoadMode::Single).unwrap();
    app.update();
    let owner = lookup(&app, id, "World", 1);
    let found = app.world().get::<ParticleSystem>(owner).unwrap();
    assert_eq!(found.data, typed);
    assert_eq!(found.particles.len(), 5);
    assert_eq!(found.particles[0].lifetime, 3.0);
    assert_eq!(found.local_scale, Vec3::splat(2.0));
}

#[test]
fn environment_properties_and_particle_lifetime() {
    use devx_unity_runtime::environment::{
        AudioSource, Light, LodGroup, Material, ParticleSystem, Terrain,
    };
    let mut app = app(0.25);
    let mut data = scene();
    data.objects.truncate(1);
    data.objects[0].transform = Default::default();
    data.objects[0].components = vec![
        // The same linear ramp as EnvironmentReference.cs, sampled at its corners.
        component(
            1,
            "Terrain",
            json!({"size":[32,1,32],"heights":[[0,0.5],[0.5,1]]}),
        ),
        component(2, "Material", json!({"_Metallic":0.25,"_Glossiness":0.75})),
        component(3, "Light", json!({"m_Intensity":2,"m_Range":15})),
        component(
            4,
            "LODGroup",
            json!({"m_LODs":[{"screenRelativeHeight":0.5},{"screenRelativeHeight":0.125}]}),
        ),
        component(5, "AudioSource", json!({"m_Volume":0.75,"MaxDistance":30})),
        component(6, "ParticleSystem", particle_fields(false, 0)),
    ];
    let id = instantiate(app.world_mut(), &data, LoadMode::Single).unwrap();
    app.update();
    let [terrain, material, light, lod, audio, burst] =
        [1, 2, 3, 4, 5, 6].map(|i| lookup(&app, id, "World", i));
    // As the capture does: two particles at once, then a sample before and after they expire.
    app.world_mut()
        .get_mut::<ParticleSystem>(burst)
        .unwrap()
        .emit(2, &GlobalTransform::IDENTITY);
    let count = |app: &App| {
        app.world()
            .get::<ParticleSystem>(burst)
            .unwrap()
            .particles
            .len()
    };
    let mut counts = vec![count(&app)];
    for dt in [0.125, 0.25] {
        app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(dt);
        app.update();
        counts.push(count(&app));
    }
    let world = app.world();
    let material = world.get::<Material>(material).unwrap();
    let light = world.get::<Light>(light).unwrap();
    let audio = world.get::<AudioSource>(audio).unwrap();
    let sample = json!({
        "height":world.get::<Terrain>(terrain).unwrap().height(10.,20.),
        "metallic":material.metallic, "roughness":material.roughness,
        "intensity":light.intensity, "lightRange":light.range,
        "lodHeights":world.get::<LodGroup>(lod).unwrap().thresholds,
        "volume":audio.volume, "audioRange":audio.radius, "particleCounts":counts
    });
    compare("environment.json", |file| {
        fs::write(file, sample.to_string()).unwrap()
    })
    .unwrap();
}

#[test]
fn imported_physics_environment_effects_and_navigation() {
    use devx_unity_runtime::{
        environment::{
            AudioSource, Light, LodGroup, Material, NavMeshAgent, ParticleSystem, Terrain,
        },
        physics::*,
    };
    let mut app = app(0.25);
    let mut data = scene();
    data.objects[0].transform = Default::default();
    data.objects[1].parent = None;
    data.objects[1].transform.position = [0., 3., 0.];
    data.objects[0].components = vec![
        component(1, "BoxCollider", json!({"m_Size":{"x":10,"y":2,"z":10}})),
        component(
            2,
            "Terrain",
            json!({"size":[1,10,1],"heights":[[0,1],[1,0]]}),
        ),
        component(3, "Light", json!({"m_Intensity":2})),
        component(
            4,
            "LODGroup",
            json!({"m_Size":2,"m_LODs":[{"screenRelativeHeight":0.5}]}),
        ),
        component(5, "AudioSource", json!({"m_Volume":0.75})),
        component(6, "ParticleSystem", particle_fields(true, 8)),
        component(7, "Material", json!({"_Glossiness":0.75})),
        component(8, "NavMeshAgent", json!({"m_Speed":1})),
    ];
    data.objects[1].components = vec![component(9, "CharacterController", json!({}))];
    let id = instantiate(app.world_mut(), &data, LoadMode::Single).unwrap();
    app.update();
    let body = lookup(&app, id, "Probe.unity", 2);
    let ids: Vec<_> = (1..=9).map(|i| lookup(&app, id, "World", i)).collect();
    let world = app.world_mut();
    let physics = world.resource::<PhysicsWorld>();
    assert_eq!(physics.raycast(Vec3::Y * 4., -Vec3::Y, 10.).unwrap().1, 3.);
    assert_eq!(physics.overlap_sphere(Vec3::Y * 1.5, 0.75).count(), 1);
    assert_eq!(
        world.get::<Terrain>(ids[1]).unwrap().height(0.5, 0.5),
        Some(5.)
    );
    assert_eq!(world.get::<Light>(ids[2]).unwrap().intensity, 2.);
    assert_eq!(world.get::<LodGroup>(ids[3]).unwrap().selected, Some(0));
    assert_eq!(world.get::<AudioSource>(ids[4]).unwrap().gain, 0.75);
    assert_eq!(
        world.get::<ParticleSystem>(ids[5]).unwrap().particles.len(),
        2
    );
    assert_eq!(world.get::<Material>(ids[6]).unwrap().roughness, 0.25);
    world
        .get_mut::<CharacterController>(ids[8])
        .unwrap()
        .displacement = -Vec3::Y * 10.;
    app.update();
    assert!(
        app.world()
            .get::<CharacterController>(ids[8])
            .unwrap()
            .grounded
    );
    assert_eq!(
        app.world().get::<Transform>(body).unwrap().translation.y,
        2.
    );
    app.world_mut()
        .get_mut::<NavMeshAgent>(ids[7])
        .unwrap()
        .waypoints
        .push_back(Vec3::X);
    app.update();
    assert_eq!(
        app.world()
            .get::<Transform>(lookup(&app, id, "Probe.unity", 1))
            .unwrap()
            .translation
            .x,
        0.25
    );
}
#[test]
fn streaming_waits_for_ready_prefab_and_preserves_queue_order() {
    use bevy::asset::AssetPlugin;
    use devx_unity_runtime::scenes::Prefab;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), UnityRuntimePlugin));
    let mut assets = app.world_mut().resource_mut::<Assets<Prefab>>();
    let handle = assets.reserve_handle();
    let next = assets.add(Prefab(scene()));
    let mut mgr = app.world_mut().resource_mut::<SceneManager>();
    mgr.stream(handle.clone(), LoadMode::Single);
    mgr.stream(next, LoadMode::Additive);
    app.update();
    assert!(app.world().resource::<SceneManager>().loaded.is_empty());
    app.world_mut()
        .resource_mut::<Assets<Prefab>>()
        .insert(handle.id(), Prefab(scene()))
        .unwrap();
    app.update();
    app.update();
    assert_eq!(app.world().resource::<SceneManager>().loaded.len(), 2);
}
