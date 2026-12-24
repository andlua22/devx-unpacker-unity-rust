use bevy::prelude::*;
use devx_unity_runtime::{
    UnityRuntimePlugin, UnityTime,
    animation::{AnimationEvent, Animator},
    scenes::{LoadMode, SceneManager, instantiate},
};
use devx_unity_schema::{
    DecodedAnimationTrack, ObjectId, TrackProperty, animator::SimParamValue, scene::Scene,
};
use serde_json::json;

mod common;

#[derive(Resource, Default)]
struct EventLog(Vec<(String, f32)>);

fn state_name(scene: &Scene, index: usize) -> &str {
    let machine = &scene.objects[0].components[0]
        .controller
        .as_ref()
        .unwrap()
        .graph
        .state_machines[0];
    &machine
        .states
        .iter()
        .find(|state| state.index == index)
        .unwrap()
        .name
}

fn state_duration(scene: &Scene, index: usize) -> f32 {
    let controller = scene.objects[0].components[0].controller.as_ref().unwrap();
    let state = controller.graph.state_machines[0]
        .states
        .iter()
        .find(|state| state.index == index)
        .unwrap();
    state
        .leaf_clip_indices
        .first()
        .and_then(|clip| controller.clips[*clip].as_ref())
        .map_or(1.0, |clip| clip.duration_secs.max(1e-3))
}

#[test]
fn fixed_playback_samples_track_transitions_root_motion_and_events() {
    let mut scene: Scene = serde_json::from_str(include_str!(
        "../../../fixtures/reference/movement.unity.json"
    ))
    .unwrap();
    // Keep the shared movement fixture stable for existing animation regressions.
    // Unity's playback probe authors this same rotation directly on its clip.
    let rotation_times = [0., 0.25, 0.5, 0.75, 1.];
    let rotation_values = rotation_times
        .iter()
        .flat_map(|time| Quat::from_rotation_y(std::f32::consts::FRAC_PI_2 * time).to_array())
        .collect();
    scene.objects[0].components[0]
        .controller
        .as_mut()
        .unwrap()
        .clips[0]
        .as_mut()
        .unwrap()
        .tracks
        .push(DecodedAnimationTrack {
            path_hash: 0,
            path_name: None,
            property: TrackProperty::Rotation,
            times: rotation_times.to_vec(),
            values: rotation_values,
        });
    let mut app = App::new();
    app.add_plugins(UnityRuntimePlugin)
        .init_resource::<EventLog>()
        .add_observer(|event: On<AnimationEvent>, mut log: ResMut<EventLog>| {
            log.0.push((event.method.clone(), event.time));
        });
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(0.25);
    let instance = instantiate(app.world_mut(), &scene, LoadMode::Single).unwrap();
    let ids = &app.world().resource::<SceneManager>().loaded[&instance].entities;
    let actor = ids[&ObjectId::new("Motion.unity", 1)];
    let animator_entity = ids[&ObjectId::new("Motion.unity", 2)];
    let mut samples = Vec::with_capacity(5);

    let sample = |app: &mut App, frame: u32, time: f32| {
        let animator = app.world().get::<Animator>(animator_entity).unwrap();
        let step = animator.last.as_ref().unwrap();
        let current = state_name(&scene, step.current_state_idx).to_owned();
        let next = step
            .transition_target_idx
            .map(|index| state_name(&scene, index).to_owned())
            .unwrap_or_else(|| "none".into());
        let (state_time, in_transition, transition_time) = (
            step.state_time_secs / state_duration(&scene, step.current_state_idx),
            step.transition_target_idx.is_some(),
            step.transition_alpha,
        );
        let pose = *app.world().get::<Transform>(actor).unwrap();
        let events = std::mem::take(&mut app.world_mut().resource_mut::<EventLog>().0);
        json!({
            "frame": frame,
            "time": time,
            "state": current,
            "stateTime": state_time,
            "nextState": next,
            "inTransition": in_transition,
            "transitionTime": transition_time,
            "position": pose.translation.to_array(),
            "rotation": pose.rotation.to_array(),
            "events": events.into_iter().map(|(method, time)| json!({
                "method": method,
                "time": time
            })).collect::<Vec<_>>()
        })
    };

    app.update();
    samples.push(sample(&mut app, 1, 0.25));
    app.update();
    samples.push(sample(&mut app, 2, 0.5));
    app.world_mut()
        .get_mut::<Animator>(animator_entity)
        .unwrap()
        .state
        .params
        .insert("Speed".into(), SimParamValue::Float(2.));
    app.update();
    samples.push(sample(&mut app, 3, 0.75));
    app.update();
    samples.push(sample(&mut app, 4, 1.0));
    app.update();
    samples.push(sample(&mut app, 5, 1.25));
    app.update();
    samples.push(sample(&mut app, 6, 1.5));
    app.update();
    samples.push(sample(&mut app, 7, 1.75));

    let sample_timeline = |index: usize| &samples[index];
    let machine = &scene.objects[0].components[0]
        .controller
        .as_ref()
        .unwrap()
        .graph
        .state_machines[0];
    let expected_states = ["Slide", "Slide", "Slide", "Slide", "Rest", "Rest", "Rest"];
    let expected_targets = ["none", "none", "Rest", "Rest", "none", "none", "none"];
    let expected_state_times = [0.25, 0.5, 0.75, 1.0, 0.5, 0.75, 1.0];
    let expected_transition_times = [0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0];
    for index in 0..samples.len() {
        let sample = sample_timeline(index);
        assert_eq!(sample["frame"], index + 1);
        assert_eq!(sample["time"], (index + 1) as f32 * 0.25);
        assert_eq!(sample["state"], expected_states[index]);
        assert_eq!(sample["nextState"], expected_targets[index]);
        assert_eq!(sample["inTransition"], matches!(index, 2 | 3));
        assert!((sample["stateTime"].as_f64().unwrap() - expected_state_times[index]).abs() < 1e-6);
        assert!(
            (sample["transitionTime"].as_f64().unwrap() - expected_transition_times[index]).abs()
                < 1e-6
        );
        let state_idx = machine
            .states
            .iter()
            .find(|state| state.name == sample["state"].as_str().unwrap())
            .unwrap()
            .index;
        assert_eq!(state_idx, if index < 4 { 0 } else { 1 });
    }
    for index in [0, 4] {
        assert_eq!(sample_timeline(index)["events"][0]["method"], "Step");
        assert!(
            (sample_timeline(index)["events"][0]["time"]
                .as_f64()
                .unwrap()
                - 0.25)
                .abs()
                < 1e-6
        );
    }
    for index in [1, 2, 3, 5, 6] {
        assert!(
            sample_timeline(index)["events"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    for index in 0..samples.len() {
        let sample = sample_timeline(index);
        let position: Vec3 = serde_json::from_value(sample["position"].clone()).unwrap();
        let rotation: Quat = serde_json::from_value(sample["rotation"].clone()).unwrap();
        assert!(position.is_finite());
        assert!((rotation.length() - 1.0).abs() < 1e-5);
        if (1..=4).contains(&index) {
            let previous: Vec3 =
                serde_json::from_value(sample_timeline(index - 1)["position"].clone()).unwrap();
            let previous_rotation: Quat =
                serde_json::from_value(sample_timeline(index - 1)["rotation"].clone()).unwrap();
            assert_ne!(position, previous);
            assert!(!rotation.abs_diff_eq(previous_rotation, 1e-5));
        }
    }
    for index in [5, 6] {
        assert_eq!(
            sample_timeline(index)["position"],
            sample_timeline(4)["position"]
        );
        assert_eq!(
            sample_timeline(index)["rotation"],
            sample_timeline(4)["rotation"]
        );
    }

    common::compare("reference-actual", "playback.json", |path| {
        std::fs::write(path, json!({"samples": samples}).to_string()).unwrap()
    })
    .unwrap();
}
