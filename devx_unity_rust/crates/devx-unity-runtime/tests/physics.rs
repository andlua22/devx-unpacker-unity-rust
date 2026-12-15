use bevy::prelude::*;
use devx_unity_runtime::{
    UnityRuntimePlugin, UnityTime,
    physics::{CharacterController, PhysicsWorld},
    scenes::{LoadMode, SceneManager, instantiate},
    schema::{ObjectId, coordinates, scene::Scene},
    set_active,
};
use serde_json::{Value, json};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6};

fn id(i: i64) -> ObjectId {
    ObjectId::new("Physics.unity", i)
}
fn cuboid(i: i64, position: Vec3, size: Vec3, rotation: Quat) -> Value {
    json!({"id":id(i), "name":"Box", "transform":{
        "position": coordinates::position(position.to_array()),
        "rotation": coordinates::rotation(rotation.to_array())},
        "components":[{"id":id(i+100), "kind":"BoxCollider",
        "fields":{"m_Size":{"x":size.x,"y":size.y,"z":size.z}}}]})
}
fn actor(position: Vec3) -> Value {
    json!({"id":id(1), "name":"Actor", "transform":{"position":coordinates::position(position.to_array())},
        "components":[{"id":id(2), "kind":"CharacterController", "fields":{"m_SlopeLimit":35}}]})
}
fn setup(objects: Vec<Value>) -> (App, Entity, Entity) {
    let scene: Scene =
        serde_json::from_value(json!({"name":"Physics", "objects":objects})).unwrap();
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin);
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(0.02);
    let instance = instantiate(app.world_mut(), &scene, LoadMode::Single).unwrap();
    app.update();
    let map = &app.world().resource::<SceneManager>().loaded[&instance].entities;
    let [body, controller] = [1, 2].map(|i| map[&id(i)]);
    (app, body, controller)
}
fn step(app: &mut App, controller: Entity, delta: Vec3) -> bool {
    app.world_mut()
        .get_mut::<CharacterController>(controller)
        .unwrap()
        .displacement = delta;
    app.update();
    app.world()
        .get::<CharacterController>(controller)
        .unwrap()
        .grounded
}
fn check_position(app: &App, body: Entity, expected: Vec3) {
    let actual = app
        .world()
        .get::<GlobalTransform>(body)
        .unwrap()
        .translation();
    assert!(
        actual.abs_diff_eq(expected, 1e-4),
        "{actual:?} != {expected:?}"
    );
}
#[test]
fn rotated_queries_reject_empty_corners_of_the_broad_bounds() {
    let rotation = Quat::from_rotation_y(FRAC_PI_4);
    let (app, _, _) = setup(vec![
        actor(Vec3::Y * 5.),
        cuboid(3, Vec3::ZERO, Vec3::new(6., 2., 0.2), rotation),
    ]);
    let world = app.world().resource::<PhysicsWorld>();
    let n = rotation * Vec3::Z;
    let (entity, dist, normal) = world.raycast(n * 4., -n * 2., 4.).unwrap();
    assert!((dist - 3.9).abs() < 1e-5 && normal.abs_diff_eq(n, 1e-5));
    assert!(world.raycast(n * 4., -n, 3.8).is_none());
    assert!(world.raycast(Vec3::ZERO, Vec3::X, 100.).is_none());
    assert_eq!(
        world.overlap_sphere(n * 0.19, 0.1).collect::<Vec<_>>(),
        [entity]
    );
    let corner = Vec3::new(1.5, 0., 1.5);
    assert_eq!(world.overlap_sphere(corner, 0.1).count(), 0);
    assert!(world.raycast(corner + Vec3::Y * 4., -Vec3::Y, 8.).is_none());
}
#[test]
fn ray_starting_on_a_face_gets_its_outward_normal() {
    let (app, _, _) = setup(vec![
        actor(Vec3::Y * 4.),
        cuboid(3, Vec3::ZERO, Vec3::ONE * 2., Quat::IDENTITY),
    ]);
    let world = app.world().resource::<PhysicsWorld>();
    let (_, distance, normal) = world.raycast(Vec3::X, -Vec3::X, 1.).unwrap();
    assert_eq!(distance, 0.);
    assert_eq!(normal, Vec3::X);
}
#[test]
fn fast_motion_slides_past_triggers_and_disabled_boxes() {
    let wall = |i, x| cuboid(i, Vec3::X * x, Vec3::new(0.1, 5., 20.), Quat::IDENTITY);
    let mut trigger = wall(3, 1.);
    trigger["components"][0]["fields"]["m_IsTrigger"] = json!(true);
    let mut disabled = wall(4, 2.);
    disabled["components"][0]["enabled"] = json!(false);
    let mut inactive = wall(5, 3.);
    inactive["active_self"] = json!(false);
    let (mut app, body, cc) = setup(vec![
        actor(Vec3::ZERO),
        trigger,
        disabled,
        inactive,
        wall(6, 4.),
    ]);
    assert_eq!(app.world().resource::<PhysicsWorld>().0.len(), 2);
    assert!(!step(&mut app, cc, Vec3::new(100., 0., 4.)));
    check_position(&app, body, Vec3::new(3.45, 0., 4.));
    assert!(!step(&mut app, cc, -Vec3::X));
    check_position(&app, body, Vec3::new(2.45, 0., 4.));
}
#[test]
fn parent_scale_rotation_and_activity_apply_to_capsule_and_world_displacement() {
    let mut child = actor(Vec3::ZERO);
    child["parent"] = json!(id(3));
    let parent = json!({"id":id(3),"name":"Parent","transform":{"position":[-1.,0.,0.],"scale":[2.,2.,2.],
        "rotation":Quat::from_rotation_y(-FRAC_PI_2).to_array()}});
    let (mut app, body, cc) = setup(vec![
        child,
        parent,
        cuboid(4, Vec3::X * 6., Vec3::new(2., 10., 10.), Quat::IDENTITY),
    ]);
    let parent = app.world().get::<ChildOf>(body).unwrap().parent();
    set_active(app.world_mut(), parent, false);
    assert!(!step(&mut app, cc, Vec3::Z * 2.));
    set_active(app.world_mut(), parent, true);
    app.update();
    check_position(&app, body, Vec3::X);
    step(&mut app, cc, Vec3::X * 10.);
    check_position(&app, body, Vec3::X * 4.);
}
#[test]
fn ground_probe_clears_on_leaving_a_platform_and_hitting_a_ceiling() {
    let platform = |i, y| cuboid(i, Vec3::Y * y, Vec3::new(4., 1., 4.), Quat::IDENTITY);
    let (mut app, body, cc) = setup(vec![
        actor(Vec3::Y * 2.),
        platform(3, -0.5),
        platform(4, 4.5),
    ]);
    assert!(step(&mut app, cc, -Vec3::Y * 20.));
    check_position(&app, body, Vec3::Y);
    assert!(step(&mut app, cc, Vec3::ZERO));
    assert!(!step(&mut app, cc, Vec3::Y * 20.));
    check_position(&app, body, Vec3::Y * 3.);
    assert!(step(&mut app, cc, -Vec3::Y * 2.));
    assert!(!step(&mut app, cc, Vec3::X * 3.));
    check_position(&app, body, Vec3::new(3., 1., 0.));
}
#[test]
fn slope_limit_allows_climbing_gentle_slopes_and_stops_steep_ascent() {
    for angle in [FRAC_PI_6, FRAC_PI_4] {
        let initial = Vec3::Y * (0.5 + 0.5 / angle.cos());
        let slope = cuboid(
            3,
            -Vec3::Y * 0.5 / angle.cos(),
            Vec3::new(30., 1., 30.),
            Quat::from_rotation_z(angle),
        );
        let (mut app, body, cc) = setup(vec![actor(initial), slope]);
        let walkable = angle == FRAC_PI_6;
        assert_eq!(step(&mut app, cc, Vec3::X + Vec3::Z), walkable);
        let tangent = Vec3::new(angle.cos(), angle.sin(), 0.);
        check_position(
            &app,
            body,
            initial
                + Vec3::Z
                + if walkable {
                    tangent * angle.cos()
                } else {
                    Vec3::ZERO
                },
        );
    }
}
#[test]
fn overlapping_capsule_recovers_before_moving_even_if_spine_is_inside_a_wall() {
    for x in [0.25, 0.75] {
        let (mut app, body, cc) = setup(vec![
            actor(Vec3::X * x),
            cuboid(3, Vec3::ZERO, Vec3::new(1., 5., 5.), Quat::IDENTITY),
        ]);
        step(&mut app, cc, Vec3::new(-4., 0., 1.));
        check_position(&app, body, Vec3::new(1., 0., 1.));
    }
}
