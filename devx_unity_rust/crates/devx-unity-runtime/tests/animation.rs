use bevy::prelude::*;
use devx_unity_runtime::{
    UnityComponent, UnityRuntimePlugin, UnityTime,
    animation::{AnimationEvent, Animator},
    scenes::{LoadMode, SceneManager, instantiate},
};
use devx_unity_schema::{
    DecodedAnimationTrack, ObjectId, TrackProperty, animator::SimParamValue, scene::Scene,
};
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

#[derive(Default, Resource)]
struct Events(Vec<String>);

fn motion() -> Scene {
    serde_json::from_str(include_str!(
        "../../../fixtures/reference/movement.unity.json"
    ))
    .unwrap()
}
fn actor(scene: &Scene, delta: f32) -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin)
        .init_resource::<Events>()
        .add_observer(|e: On<AnimationEvent>, mut events: ResMut<Events>| {
            events.0.push(e.method.clone())
        });
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(delta);
    let instance = instantiate(app.world_mut(), scene, LoadMode::Single).unwrap();
    let ids = &app.world().resource::<SceneManager>().loaded[&instance].entities;
    let [actor, anim] = [1, 2].map(|id| ids[&ObjectId::new("Motion.unity", id)]);
    (app, actor, anim)
}
fn track(property: TrackProperty, values: Vec<f32>) -> DecodedAnimationTrack {
    DecodedAnimationTrack {
        path_hash: 0,
        path_name: None,
        property,
        times: vec![0., 1.],
        values,
    }
}
fn turn() -> DecodedAnimationTrack {
    track(
        TrackProperty::Rotation,
        vec![0., 0., 0., 1., 0., -FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2],
    )
}
fn close(actual: Vec3, expected: Vec3) {
    assert!(
        actual.abs_diff_eq(expected, 1e-4),
        "{actual:?} != {expected:?}"
    );
}
#[test]
fn turning_root_follows_the_same_path_across_loops_and_frame_sizes() {
    let mut scene = motion();
    scene.objects[0].transform.position = [-3., 4., 0.];
    scene.objects[0].transform.rotation = [0., -FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2];
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    let clip = ctrl.clips[0].as_mut().unwrap();
    // A nonzero authored start must never teleport the actor.
    clip.tracks = vec![
        turn(),
        track(TrackProperty::Translation, vec![10., 2., 3., 10., 2., 4.]),
    ];
    for (frames, delta) in [(1, 2.5), (10, 0.25), (25, 0.1)] {
        let (mut app, root, _) = actor(&scene, delta);
        for _ in 0..frames {
            app.update();
        }
        let pose = app.world().get::<Transform>(root).unwrap();
        // Starting along +X, travel +X, then -Z, then half a step along -X.
        close(pose.translation, Vec3::new(3.5, 4., -1.));
        close(
            pose.rotation * Vec3::Z,
            Quat::from_rotation_y(3.5 * FRAC_PI_2) * Vec3::Z,
        );
        assert_eq!(app.world().resource::<Events>().0, ["Step", "Step", "Step"]);
    }
}

#[test]
fn reversed_loops_undo_the_motion_and_paused_states_emit_nothing() {
    let mut scene = motion();
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    ctrl.clips[0].as_mut().unwrap().tracks.push(turn());
    let (mut app, root, anim) = actor(&scene, 1.5);
    app.update();
    let forward = *app.world().get::<Transform>(root).unwrap();
    for speed in [0., -1.] {
        app.world_mut()
            .get_mut::<UnityComponent>(anim)
            .unwrap()
            .data
            .controller
            .as_mut()
            .unwrap()
            .graph
            .state_machines[0]
            .states[0]
            .speed = speed;
        app.update();
        let pose = app.world().get::<Transform>(root).unwrap();
        let expected = if speed == 0. {
            forward
        } else {
            Transform::IDENTITY
        };
        close(pose.translation, expected.translation);
        close(pose.rotation * Vec3::Z, expected.rotation * Vec3::Z);
        assert_eq!(
            app.world().resource::<Events>().0.len(),
            if speed == 0. { 2 } else { 4 }
        );
    }
}

fn layered(mode: i32) -> Scene {
    let mut scene = motion();
    let component = &mut scene.objects[0].components[0];
    component.fields["m_ApplyRootMotion"] = false.into();
    let ctrl = component.controller.as_mut().unwrap();
    let mut layer = ctrl.graph.layers[0].clone();
    layer.name = "Overlay".into();
    layer.state_machine_idx = 1;
    layer.default_weight = 0.5;
    layer.blending_mode = mode;
    ctrl.graph.layers.push(layer);
    let mut machine = ctrl.graph.state_machines[0].clone();
    machine.states[0].leaf_clip_indices = vec![1];
    ctrl.graph.state_machines.push(machine);
    let mut clip = ctrl.clips[0].clone().unwrap();
    clip.name = "Lift".into();
    clip.events = vec![(0.125, "Lift".into())];
    clip.tracks = vec![
        track(TrackProperty::Translation, vec![0., 2., 0., 0., 6., 0.]),
        turn(),
        track(TrackProperty::Scale, vec![2., 2., 2., 4., 4., 4.]),
    ];
    ctrl.clips.push(Some(clip));
    scene
}
#[test]
fn override_and_additive_layers_mix_in_order_without_feedback() {
    for mode in [0, 1] {
        let (mut app, root, anim) = actor(&layered(mode), 0.25);
        app.update();
        assert_eq!(app.world().resource::<Events>().0, ["Lift", "Step"]);
        app.update();
        let pose = app.world().get::<Transform>(root).unwrap();
        let (translation, scale) = if mode == 0 {
            (Vec3::new(-0.5, 2., 0.), 2.)
        } else {
            (Vec3::new(-1., 1., 0.), 1.25)
        };
        close(pose.translation, translation);
        close(pose.scale, Vec3::splat(scale));
        close(
            pose.rotation * Vec3::Z,
            Quat::from_rotation_y(FRAC_PI_2 * 0.25) * Vec3::Z,
        );
        app.world_mut()
            .get_mut::<Animator>(anim)
            .unwrap()
            .additional_layers[0]
            .weight = 0.;
        app.update();
        let pose = app.world().get::<Transform>(root).unwrap();
        close(pose.translation, Vec3::new(-1.5, 0., 0.));
        close(pose.scale, Vec3::ONE);
        close(pose.rotation * Vec3::Z, Vec3::Z);
    }
}
#[test]
fn triggers_reach_all_layers_and_a_nonlooping_target_stops_at_its_end() {
    let mut scene = layered(0);
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    for sm in &mut ctrl.graph.state_machines {
        let tr = &mut sm.states[0].transitions[0];
        tr.conditions[0].mode_label = "If (true)".into();
        tr.conditions[0].param_name = "Go".into();
        tr.duration = 1.5;
        sm.states[1].leaf_clip_indices = vec![0];
    }
    let (mut app, root, anim) = actor(&scene, 0.5);
    app.update();
    app.world_mut()
        .get_mut::<Animator>(anim)
        .unwrap()
        .state
        .fire_trigger("Go");
    app.update();
    let animator = app.world().get::<Animator>(anim).unwrap();
    assert_eq!(animator.state.params["Go"], SimParamValue::Trigger(false));
    assert!(animator.state.active_transition.is_some());
    assert!(
        animator.additional_layers[0]
            .state
            .active_transition
            .is_some()
    );
    for _ in 0..3 {
        app.update();
    }
    let animator = app.world().get::<Animator>(anim).unwrap();
    assert_eq!(animator.state.current_state_idx, 1);
    assert_eq!(animator.additional_layers[0].state.current_state_idx, 1);
    assert_eq!(animator.state.state_time_secs, 1.);
    close(
        app.world().get::<Transform>(root).unwrap().translation,
        -Vec3::X * 2.,
    );
}

#[test]
fn completion_without_root_motion_keeps_bind_pose() {
    let mut scene = motion();
    scene.objects[0].transform.position = [-3., 4., 0.];
    let component = &mut scene.objects[0].components[0];
    component.fields["m_ApplyRootMotion"] = false.into();
    let ctrl = component.controller.as_mut().unwrap();
    ctrl.clips[0].as_mut().unwrap().tracks = vec![
        turn(),
        track(TrackProperty::Translation, vec![10., 2., 3., 10., 2., 4.]),
    ];
    let states = &mut ctrl.graph.state_machines[0].states;
    states[1].leaf_clip_indices.clear();
    let transition = &mut states[0].transitions[0];
    transition.conditions[0].mode_label = "If (true)".into();
    transition.conditions[0].param_name = "Go".into();
    transition.duration = 0.5;
    let (mut app, root, anim) = actor(&scene, 0.25);
    let bind = *app.world().get::<Transform>(root).unwrap();
    app.update();
    app.world_mut()
        .get_mut::<Animator>(anim)
        .unwrap()
        .state
        .fire_trigger("Go");
    let mut completed = false;
    for _ in 0..8 {
        app.update();
        let state = &app.world().get::<Animator>(anim).unwrap().state;
        if state.current_state_idx == 1 && state.active_transition.is_none() {
            completed = true;
            let pose = app.world().get::<Transform>(root).unwrap();
            close(pose.translation, bind.translation);
            close(pose.rotation * Vec3::Z, bind.rotation * Vec3::Z);
        }
    }
    assert!(completed, "the transition never completed");
}

/// The fixture actor walking along +Z, with a "Go" trigger that leaves state 0
/// over a 0.5 s fade.
fn walking() -> Scene {
    let mut scene = motion();
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    let clip = ctrl.clips[0].as_mut().unwrap();
    clip.tracks = vec![track(
        TrackProperty::Translation,
        vec![0., 0., 0., 0., 0., 1.],
    )];
    clip.events.clear();
    let transition = &mut ctrl.graph.state_machines[0].states[0].transitions[0];
    transition.conditions[0].mode_label = "If (true)".into();
    transition.conditions[0].param_name = "Go".into();
    transition.duration = 0.5;
    scene
}
/// Runs six 0.25 s frames, firing "Go" after the first. Returns what the actor
/// moved in each, and whether `layer`'s transition had just finished.
fn fade(scene: &Scene, layer: Option<usize>) -> Vec<(Vec3, bool)> {
    let (mut app, root, anim) = actor(scene, 0.25);
    let (mut frames, mut fading) = (Vec::new(), false);
    for frame in 0..6 {
        if frame == 1 {
            app.world_mut()
                .get_mut::<Animator>(anim)
                .unwrap()
                .state
                .fire_trigger("Go");
        }
        let before = app.world().get::<Transform>(root).unwrap().translation;
        app.update();
        let after = app.world().get::<Transform>(root).unwrap().translation;
        let animator = app.world().get::<Animator>(anim).unwrap();
        let state = layer.map_or(&animator.state, |i| &animator.additional_layers[i].state);
        let now = state.active_transition.is_some();
        frames.push((after - before, fading && !now));
        fading = now;
    }
    frames
}

#[test]
fn fading_into_a_clip_without_root_curves_slows_the_root() {
    let mut scene = walking();
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    let mut still = ctrl.clips[0].clone().unwrap();
    still.tracks.clear();
    ctrl.clips.push(Some(still));
    ctrl.graph.state_machines[0].states[1].leaf_clip_indices = vec![ctrl.clips.len() - 1];
    let frames = fade(&scene, None);
    assert!(
        frames.iter().any(|(step, _)| (step.z - 0.125).abs() < 1e-4),
        "no half-speed frame at the middle of the fade: {frames:?}"
    );
}

#[test]
fn an_upper_layer_keeps_its_last_root_delta_on_the_completion_frame() {
    let mut scene = walking();
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    let mut lunge = ctrl.clips[0].clone().unwrap();
    lunge.tracks = vec![track(
        TrackProperty::Translation,
        vec![0., 0., 0., 1., 0., 0.],
    )];
    ctrl.clips.push(Some(lunge));
    let mut layer = ctrl.graph.layers[0].clone();
    layer.state_machine_idx = 1;
    layer.default_weight = 0.5;
    layer.blending_mode = 0;
    ctrl.graph.layers.push(layer);
    let mut machine = ctrl.graph.state_machines[0].clone();
    machine.states[0].leaf_clip_indices = vec![ctrl.clips.len() - 1];
    machine.states[1].leaf_clip_indices.clear();
    ctrl.graph.state_machines.push(machine);
    // Only the upper layer leaves its state.
    ctrl.graph.state_machines[0].states[0].transitions.clear();
    let frames = fade(&scene, Some(0));
    let (step, _) = frames
        .iter()
        .find(|(_, done)| *done)
        .expect("the upper transition never completed");
    assert!((step.x.abs() - 0.125).abs() < 1e-4, "{frames:?}");
}

#[test]
fn a_self_transition_fires_each_event_once() {
    let mut scene = walking();
    let ctrl = scene.objects[0].components[0].controller.as_mut().unwrap();
    ctrl.clips[0].as_mut().unwrap().events = [(0.1, "a"), (0.35, "b"), (0.6, "c"), (0.85, "d")]
        .map(|(time, name)| (time, name.into()))
        .to_vec();
    ctrl.graph.state_machines[0].states[0].transitions[0].destination_state_idx = Some(0);
    let (mut app, _, anim) = actor(&scene, 0.25);
    app.update();
    app.world_mut()
        .get_mut::<Animator>(anim)
        .unwrap()
        .state
        .fire_trigger("Go");
    app.update();
    assert_eq!(app.world().resource::<Events>().0, ["a", "b"]);
    // Frames 3 and 4 blend the outgoing copy (c, d) with the incoming one (a, b).
    let mut seen = app.world().resource::<Events>().0.len();
    for expected in [&["a", "c"], &["b", "d"]] {
        app.update();
        let mut fired = app.world().resource::<Events>().0[seen..].to_vec();
        seen += fired.len();
        fired.sort();
        assert_eq!(fired, expected);
    }
}
