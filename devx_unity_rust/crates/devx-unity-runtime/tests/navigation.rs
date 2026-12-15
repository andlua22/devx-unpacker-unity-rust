use bevy::prelude::*;
use devx_unity_runtime::{
    UnityComponent, UnityRuntimePlugin, UnityTime,
    navigation::{NavMesh, NavMeshAgent, PathError},
    scenes::{LoadMode, SceneManager, instantiate, unload},
    schema::{
        ObjectId,
        scene::{NavMeshData, Scene},
    },
    set_active,
};

fn scene() -> Scene {
    serde_json::from_str(include_str!(
        "../../../fixtures/reference/navigation.unity.json"
    ))
    .unwrap()
}
fn point(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0., z)
}
#[test]
fn bends_around_a_missing_tile_and_keeps_flat_straights_direct() {
    let mesh = NavMesh::from_data(scene().nav_mesh.as_ref().unwrap()).unwrap();
    let start = point(1.75, 0.5);
    let goal = point(0.5, 1.75);
    let path = mesh.calculate_path(start, goal).unwrap();
    assert_eq!(path.back(), Some(&goal));
    assert!(path.len() > 1);
    assert_eq!(path, mesh.calculate_path(start, goal).unwrap());
    let mut from = start;
    for to in path {
        for i in 0..=100 {
            let p = from.lerp(to, i as f32 / 100.);
            assert!(
                p.x <= 1.00001 || p.z <= 1.00001,
                "cut across the gap at {p:?}"
            );
        }
        from = to;
    }
    let end = point(0.1, 0.25);
    assert_eq!(mesh.calculate_path(start, end).unwrap(), [end]);
    assert!(mesh.calculate_path(start, start).unwrap().is_empty());
}
#[test]
fn disconnected_floors_and_off_mesh_requests_preserve_the_previous_route() {
    let mut data = scene().nav_mesh.unwrap();
    data.vertices
        .extend([[0., 3., 0.], [-1., 3., 0.], [0., 3., 1.]]);
    data.triangles.push([8, 9, 10]);
    let mesh = NavMesh::from_data(&data).unwrap();
    let mut agent = NavMeshAgent {
        speed: 1.,
        waypoints: default(),
    };
    let start = point(0.2, 0.2);
    let end = point(0.4, 0.2);
    agent.set_destination(&mesh, start, end).unwrap();
    for (a, b, error) in [
        (start, start + Vec3::Y * 3., PathError::Unreachable),
        (start, point(1.5, 1.5), PathError::DestinationOffMesh),
        (start, Vec3::NAN, PathError::DestinationOffMesh),
        (-start, end, PathError::StartOffMesh),
        (start + Vec3::Y, end, PathError::StartOffMesh),
    ] {
        assert_eq!(agent.set_destination(&mesh, a, b), Err(error));
        assert_eq!(agent.waypoints, [end]);
    }
}
#[test]
fn slope_change_keeps_the_shared_edge_at_its_authored_height() {
    let mesh = NavMesh::from_data(&NavMeshData {
        vertices: vec![[0., 0., 0.], [-1., 1., 0.], [0., 1., 1.], [-1., 0., 1.]],
        triangles: vec![[0, 1, 2], [1, 2, 3]],
    })
    .unwrap();
    let end = point(1., 1.);
    assert_eq!(
        mesh.calculate_path(Vec3::ZERO, end).unwrap(),
        [Vec3::new(0.5, 1., 0.5), end]
    );
}
#[test]
fn invalid_mesh_cannot_replace_an_existing_scene() {
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin);
    let good = scene();
    let id = instantiate(app.world_mut(), &good, LoadMode::Single).unwrap();
    for triangles in [
        vec![],
        vec![[0, 1, 99]],
        vec![[0, 1, 2]],
        vec![[1, 3, 4], [4, 1, 3]],
        vec![[0, 1, 3], [1, 3, 4], [1, 3, 5]],
    ] {
        let mut bad = good.clone();
        bad.nav_mesh.as_mut().unwrap().triangles = triangles;
        assert!(bad.check().unwrap_err().contains("nav_mesh"));
        assert!(instantiate(app.world_mut(), &bad, LoadMode::Single).is_err());
        assert!(
            app.world().resource::<SceneManager>().loaded[&id]
                .nav_mesh
                .is_some()
        );
    }
    let mut bad = good.clone();
    bad.nav_mesh.as_mut().unwrap().vertices[0][0] = f32::INFINITY;
    assert!(bad.check().is_err());
    let second = instantiate(app.world_mut(), &good, LoadMode::Additive).unwrap();
    assert!(unload(app.world_mut(), id));
    let mgr = app.world().resource::<SceneManager>();
    assert_eq!(mgr.loaded.len(), 1);
    assert!(mgr.loaded[&second].nav_mesh.is_some());
}
#[test]
fn parented_agent_moves_in_world_units_and_pauses_with_its_owner_or_clock() {
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin);
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(0.25);
    let id = instantiate(app.world_mut(), &scene(), LoadMode::Single).unwrap();
    app.update();
    let instance = &app.world().resource::<SceneManager>().loaded[&id];
    let [parent, body, component] =
        [1, 2, 3].map(|i| instance.entities[&ObjectId::new("Navigation.unity", i)]);
    let pos = |app: &App| {
        app.world()
            .get::<GlobalTransform>(body)
            .unwrap()
            .translation()
    };
    let start = pos(&app);
    let end = point(0.5, 1.75);
    let mut query = app.world_mut().query::<&mut NavMeshAgent>();
    app.world_mut()
        .resource_scope(|world, scenes: Mut<SceneManager>| {
            let mesh = scenes.loaded[&id].nav_mesh.as_ref().unwrap();
            query
                .get_mut(world, component)
                .unwrap()
                .set_destination(mesh, start, end)
                .unwrap();
        });
    set_active(app.world_mut(), parent, false);
    app.update();
    set_active(app.world_mut(), parent, true);
    app.world_mut().resource_mut::<UnityTime>().time_scale = 0.;
    app.update();
    app.world_mut().resource_mut::<UnityTime>().time_scale = 1.;
    app.world_mut()
        .get_mut::<UnityComponent>(component)
        .unwrap()
        .data
        .enabled = false;
    app.update();
    assert_eq!(pos(&app), start);
    app.world_mut()
        .get_mut::<UnityComponent>(component)
        .unwrap()
        .data
        .enabled = true;
    app.update();
    assert!((pos(&app).distance(start) - 0.25).abs() < 1e-5);
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(5.);
    app.update();
    assert!(pos(&app).abs_diff_eq(end, 1e-5));
    assert!(
        app.world()
            .get::<NavMeshAgent>(component)
            .unwrap()
            .waypoints
            .is_empty()
    );
}
