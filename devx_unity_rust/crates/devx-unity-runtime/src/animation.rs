//! Controller evaluation, weighted local-space pose sampling and event crossings.
use super::*;
use schema::{
    DecodedAnimationClip, DecodedAnimationTrack, TrackProperty,
    animator::{AnimatorSimState, AnimatorSimStep, SimParamValue},
    coordinates,
    scene::Controller,
};
use std::collections::BTreeMap;

/// Extra layers are ordered as in the controller and share the base layer's parameters.
pub struct AnimatorLayer {
    pub state: AnimatorSimState,
    pub last: Option<AnimatorSimStep>,
    pub weight: f32,
}
#[derive(Component)]
pub struct Animator {
    pub state: AnimatorSimState,
    pub last: Option<AnimatorSimStep>,
    pub apply_root_motion: bool,
    pub targets: HashMap<u32, Entity>,
    pub additional_layers: Vec<AnimatorLayer>,
    bind_pose: HashMap<Entity, Transform>,
    written: Vec<Channel>,
}
#[derive(Event, Debug)]
pub struct AnimationEvent {
    pub owner: Entity,
    pub clip: usize,
    pub time: f32,
    pub method: String,
    /// The clip's event, for the argument that `method` takes.
    pub args: schema::AnimationClipEvent,
}
pub struct AnimationPlugin;
impl Plugin for AnimationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (bind, animate).chain().in_set(Simulation::Animate));
    }
}
fn bind(
    mut commands: Commands,
    animators: Query<(Entity, &UnityComponent), Added<UnityComponent>>,
    nodes: Query<(&Name, Option<&Children>), With<GameObject>>,
    transforms: Query<&Transform>,
) {
    for (id, c) in &animators {
        let Some(controller) = &c.data.controller else {
            continue;
        };
        let mut targets = HashMap::new();
        let mut stack = vec![(c.owner, String::new())];
        while let Some((e, path)) = stack.pop() {
            targets.insert(schema::unity_path_crc32(&path), e);
            if let Ok((_, Some(children))) = nodes.get(e) {
                for child in children.iter() {
                    if let Ok((name, _)) = nodes.get(child) {
                        stack.push((
                            child,
                            if path.is_empty() {
                                name.to_string()
                            } else {
                                format!("{path}/{name}")
                            },
                        ));
                    }
                }
            }
        }
        let bind_pose = targets
            .values()
            .filter_map(|&target| transforms.get(target).ok().map(|pose| (target, *pose)))
            .collect();
        commands.entity(id).insert(Animator {
            state: AnimatorSimState::from_controller(&controller.graph, 0),
            last: None,
            apply_root_motion: c.data.fields["m_ApplyRootMotion"] == true
                || c.data.fields["m_ApplyRootMotion"] == 1,
            targets,
            bind_pose,
            written: Vec::new(),
            additional_layers: controller
                .graph
                .layers
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, layer)| AnimatorLayer {
                    state: AnimatorSimState::from_controller(&controller.graph, i),
                    last: None,
                    weight: layer.default_weight,
                })
                .collect(),
        });
    }
}
fn sample(track: &DecodedAnimationTrack, t: f32) -> Option<Vec4> {
    let n = track.times.len();
    if n == 0 {
        return None;
    }
    let i = track.times.partition_point(|&x| x <= t).saturating_sub(1);
    let j = (i + 1).min(n - 1);
    let w = ((t - track.times[i]) / (track.times[j] - track.times[i]).max(1e-7)).clamp(0., 1.);
    let vals = &track.values;
    if track.property == TrackProperty::Rotation {
        let get = |k: usize| -> Option<Quat> {
            Some(Quat::from_array(coordinates::rotation(
                vals.get(k * 4..k * 4 + 4)?.try_into().ok()?,
            )))
        };
        Some(Vec4::from_array(get(i)?.slerp(get(j)?, w).to_array()))
    } else {
        let get = |k: usize| -> Option<Vec3> {
            let v: [f32; 3] = vals.get(k * 3..k * 3 + 3)?.try_into().ok()?;
            Some(Vec3::from_array(
                if track.property == TrackProperty::Translation {
                    coordinates::position(v)
                } else {
                    v
                },
            ))
        };
        Some(get(i)?.lerp(get(j)?, w).extend(0.))
    }
}
/// Exclude the starting instant and include the end, in either playback direction.
pub fn crossings(
    clip: &DecodedAnimationClip,
    start: f32,
    end: f32,
    looping: bool,
) -> Vec<(f32, String)> {
    crossings_with_clip_time(clip, start, end, looping)
        .into_iter()
        .map(|(absolute_time, event)| (absolute_time, event.function.clone()))
        .collect()
}

fn crossings_with_clip_time(
    clip: &DecodedAnimationClip,
    start: f32,
    end: f32,
    looping: bool,
) -> Vec<(f32, &schema::AnimationClipEvent)> {
    let d = clip.duration_secs;
    if end == start || d <= 0. || !start.is_finite() || !end.is_finite() {
        return vec![];
    }
    let direction = (end - start).signum();
    let (start, end) = (start * direction, end * direction);
    let mut events = vec![];
    for event in &clip.events {
        let mut at = event.time * direction;
        if looping && at <= start {
            at += ((start - at) / d).floor().mul_add(d, d)
        }
        while at > start && at <= end {
            events.push((at * direction, event));
            if !looping || at + d <= at {
                break;
            }
            at += d;
        }
    }
    events.sort_by(|a, b| (direction * a.0).total_cmp(&(direction * b.0)));
    events
}
type Channel = (Entity, TrackProperty);

fn quat(v: Vec4) -> Quat {
    Quat::from_array(v.to_array()).normalize()
}
fn vector(q: Quat) -> Vec4 {
    Vec4::from_array(q.to_array())
}

// Compose complete cycles as rigid transforms. Each loop moves in the facing direction
// left by its predecessor, even if a frame spans many turns.
fn repeat_motion(mut cycle: Isometry3d, loops: i32) -> Isometry3d {
    if loops < 0 {
        cycle = cycle.inverse();
    }
    let mut n = loops.unsigned_abs();
    let mut motion = Isometry3d::IDENTITY;
    while n != 0 {
        if n & 1 != 0 {
            motion = motion * cycle;
            motion.rotation = motion.rotation.normalize();
        }
        n >>= 1;
        cycle = cycle * cycle;
        cycle.rotation = cycle.rotation.normalize();
    }
    motion
}

#[derive(Default)]
struct RootTracks<'a> {
    position: Option<&'a DecodedAnimationTrack>,
    rotation: Option<&'a DecodedAnimationTrack>,
}
impl RootTracks<'_> {
    fn at(&self, time: f32) -> Isometry3d {
        let position = self
            .position
            .and_then(|t| sample(t, time))
            .unwrap_or_default();
        let rotation = self
            .rotation
            .and_then(|t| sample(t, time))
            .map_or(Quat::IDENTITY, quat);
        Isometry3d::new(position.truncate(), rotation)
    }
    fn delta(&self, interval: Interval) -> Isometry3d {
        let start = self.at(interval.start);
        let end = self.at(interval.time);
        if interval.loops == 0 {
            return start.inverse_mul(end);
        }
        let origin = self.at(0.);
        let cycle = origin.inverse_mul(self.at(interval.duration));
        start.inverse_mul(origin) * repeat_motion(cycle, interval.loops) * origin.inverse_mul(end)
    }
}

#[derive(Clone, Copy)]
struct Interval {
    start: f32,
    end: f32,
    time: f32,
    duration: f32,
    loops: i32,
}

#[derive(Default)]
struct LayerPose {
    channels: BTreeMap<Channel, (Vec4, f32)>,
    /// Summed weight of the sampled clips, with or without root curves.
    motion_weight: f32,
}
impl LayerPose {
    fn add(&mut self, channel: Channel, mut value: Vec4, weight: f32) {
        let (sum, total) = self.channels.entry(channel).or_default();
        if channel.1 == TrackProperty::Rotation && value.dot(*sum) < 0. {
            value = -value;
        }
        *sum += value * weight;
        *total += weight;
    }
}

struct Evaluation<'a> {
    controller: &'a Controller,
    owner: Entity,
    root: Option<Entity>,
    targets: &'a HashMap<u32, Entity>,
    bind_pose: &'a HashMap<Entity, Transform>,
    pose: BTreeMap<Channel, Vec4>,
    events: Vec<(f32, AnimationEvent)>,
}
impl Evaluation<'_> {
    fn reference(&self, (target, kind): Channel) -> Vec4 {
        let bind = if Some(target) == self.root && kind != TrackProperty::Scale {
            Transform::IDENTITY
        } else {
            self.bind_pose.get(&target).copied().unwrap_or_default()
        };
        match kind {
            TrackProperty::Rotation => vector(bind.rotation),
            TrackProperty::Translation => bind.translation.extend(0.),
            TrackProperty::Scale => bind.scale.extend(0.),
        }
    }

    fn blend(&mut self, layer: LayerPose, weight: f32, additive: bool) {
        for (key, (sum, total)) in layer.channels {
            let lower = self
                .pose
                .get(&key)
                .copied()
                .unwrap_or_else(|| self.reference(key));
            // A fade to a state without this curve returns to the underlying pose.
            let root_motion = Some(key.0) == self.root
                && matches!(key.1, TrackProperty::Translation | TrackProperty::Rotation);
            // A state without clips adds no motion weight, so fading into one does not
            // slow the root (as Unity does in playback.json). A clip without root
            // curves does count, as standing still.
            let amount = if root_motion {
                weight * (total / layer.motion_weight).min(1.)
            } else {
                weight * total.min(1.)
            };
            let value = sum / total;
            let mixed = match key.1 {
                TrackProperty::Rotation => {
                    let from = quat(lower);
                    let to = if additive {
                        from * quat(value)
                    } else {
                        quat(value)
                    };
                    vector(from.slerp(to, amount))
                }
                TrackProperty::Scale if additive => lower * Vec4::ONE.lerp(value, amount),
                _ if additive => lower + value * amount,
                _ => lower.lerp(value, amount),
            };
            self.pose.insert(key, mixed);
        }
    }

    fn sample_clip(
        &self,
        layer: &mut LayerPose,
        clip: &DecodedAnimationClip,
        interval: Interval,
        w: f32,
        additive: bool,
    ) {
        layer.motion_weight += w;
        let mut root = RootTracks::default();
        for track in &clip.tracks {
            let Some(&target) = self.targets.get(&track.path_hash) else {
                continue;
            };
            if Some(target) == self.root {
                match track.property {
                    TrackProperty::Translation => {
                        root.position = Some(track);
                        continue;
                    }
                    TrackProperty::Rotation => {
                        root.rotation = Some(track);
                        continue;
                    }
                    TrackProperty::Scale => {}
                }
            }
            let Some(mut value) = sample(track, interval.time) else {
                continue;
            };
            // The exchange format has no alternate additive reference clip. Use sample zero.
            if additive && let Some(base) = sample(track, 0.) {
                value = match track.property {
                    TrackProperty::Rotation => vector(quat(base).inverse() * quat(value)),
                    TrackProperty::Translation => value - base,
                    TrackProperty::Scale => {
                        let mut ratio = Vec4::ONE;
                        for i in 0..3 {
                            if base[i].abs() > 1e-6 {
                                ratio[i] = value[i] / base[i];
                            }
                        }
                        ratio
                    }
                };
            }
            layer.add((target, track.property), value, w);
        }
        if root.position.is_some() || root.rotation.is_some() {
            let delta = root.delta(interval);
            if root.position.is_some() {
                layer.add(
                    (self.owner, TrackProperty::Translation),
                    Vec3::from(delta.translation).extend(0.),
                    w,
                );
            }
            if root.rotation.is_some() {
                layer.add(
                    (self.owner, TrackProperty::Rotation),
                    vector(delta.rotation),
                    w,
                );
            }
        }
    }

    fn sample_transition_completion(
        &mut self,
        (source_state_idx, source_start_secs): (usize, f32),
        dt: f32,
        state: &AnimatorSimState,
        layer_weight: f32,
        additive: bool,
        authored: &[Channel],
    ) {
        let graph = &self.controller.graph;
        let Some(layer) = graph.layers.get(state.layer_idx) else {
            return;
        };
        let Some(machine) = graph.state_machines.get(layer.state_machine_idx) else {
            return;
        };
        let Some(source) = machine.states.iter().find(|s| s.index == source_state_idx) else {
            return;
        };
        let state_duration = source
            .leaf_clip_indices
            .first()
            .and_then(|&index| self.controller.clips.get(index)?.as_ref())
            .map_or(1.0, |clip| clip.duration_secs.max(1e-3));
        let source_end_secs = source_start_secs + dt.max(0.0) * source.speed;
        let source_local_end =
            if source.is_loop && !(0.0..=state_duration).contains(&source_end_secs) {
                source_end_secs.rem_euclid(state_duration)
            } else {
                source_end_secs.clamp(0.0, state_duration)
            };
        let source_interval_end = if source.is_loop {
            source_end_secs
        } else {
            source_local_end
        };
        let mut root_pose = LayerPose::default();

        for (clip_idx, clip_weight) in source.evaluate_clip_weights(&state.params) {
            if clip_weight <= 0.0 {
                continue;
            }
            let Some(Some(clip)) = self.controller.clips.get(clip_idx) else {
                continue;
            };
            let clip_duration = clip.duration_secs.max(1e-3);
            let ratio = clip_duration / state_duration;
            let interval = Interval {
                start: source_start_secs * ratio,
                end: source_interval_end * ratio,
                time: source_local_end * ratio,
                duration: clip_duration,
                loops: if source.is_loop {
                    ((source_end_secs - source_local_end) / state_duration).round() as i32
                } else {
                    0
                },
            };

            if source.speed.abs() > 1e-6 {
                for (time, event) in
                    crossings_with_clip_time(clip, interval.start, interval.end, source.is_loop)
                {
                    let elapsed = (time - interval.start) / (ratio * source.speed);
                    self.events.push((
                        elapsed,
                        AnimationEvent {
                            owner: self.owner,
                            clip: clip_idx,
                            time: event.time,
                            method: event.function.clone(),
                            args: event.clone(),
                        },
                    ));
                }
            }

            // Without root motion these tracks are ordinary poses; a per-frame delta
            // written as a pose would move the actor to the delta itself.
            if self.root != Some(self.owner) {
                continue;
            }
            root_pose.motion_weight += clip_weight;
            let mut root = RootTracks::default();
            for track in &clip.tracks {
                if self.targets.get(&track.path_hash) != Some(&self.owner) {
                    continue;
                }
                match track.property {
                    TrackProperty::Translation => root.position = Some(track),
                    TrackProperty::Rotation => root.rotation = Some(track),
                    TrackProperty::Scale => {}
                }
            }
            if root.position.is_some() || root.rotation.is_some() {
                let delta = root.delta(interval);
                if root.position.is_some() {
                    root_pose.add(
                        (self.owner, TrackProperty::Translation),
                        Vec3::from(delta.translation).extend(0.0),
                        clip_weight,
                    );
                }
                if root.rotation.is_some() {
                    root_pose.add(
                        (self.owner, TrackProperty::Rotation),
                        vector(delta.rotation),
                        clip_weight,
                    );
                }
            }
        }

        // Preserve any root channel authored by the destination. A source channel
        // absent from that state still receives its final outgoing delta.
        root_pose
            .channels
            .retain(|channel, _| !authored.contains(channel));
        self.blend(root_pose, layer_weight.clamp(0.0, 1.0), additive);
    }

    fn advance(
        &mut self,
        state: &mut AnimatorSimState,
        dt: f32,
        weight: f32,
    ) -> Option<AnimatorSimStep> {
        let controller = self.controller;
        let graph = &controller.graph;
        let layer = graph.layers.get(state.layer_idx)?;
        let sm = graph.state_machines.get(layer.state_machine_idx)?;
        let find = |id: usize| sm.states.iter().find(|s| s.index == id);
        let duration = |id| {
            find(id)
                .and_then(|s| s.leaf_clip_indices.first())
                .and_then(|&i| controller.clips.get(i)?.as_ref())
                .map_or(1., |c| c.duration_secs.max(1e-3))
        };
        let old = (
            state.current_state_idx,
            state.state_time_secs,
            state.active_transition,
        );
        let step = state.step(graph, dt, duration);
        if weight <= 0. {
            return Some(step);
        }
        let additive = state.layer_idx != 0 && layer.blending_mode == 1;
        let mut pose = LayerPose::default();
        let completing = old.2.filter(|tr| {
            step.transition_target_idx.is_none() && step.current_state_idx == tr.target_state_idx
        });
        // A self-transition runs two copies of one state, each on its own clock.
        for (idx, time, weights, mix, incoming) in [
            (
                Some(step.current_state_idx),
                step.state_time_secs,
                &step.state_clip_weights,
                1. - step.transition_alpha,
                completing.is_some(),
            ),
            (
                step.transition_target_idx,
                step.transition_time_secs,
                &step.target_clip_weights,
                step.transition_alpha,
                true,
            ),
        ] {
            let Some(s) = idx.and_then(find) else {
                continue;
            };
            let previous = if incoming {
                old.2
                    .filter(|tr| tr.target_state_idx == s.index)
                    .map(|tr| tr.target_time_secs)
            } else {
                (old.0 == s.index).then_some(old.1)
            };
            let start = previous.unwrap_or(0.);
            let end = if previous.is_some() && s.is_loop {
                start + dt * s.speed
            } else {
                time
            };
            let length = duration(s.index);
            for &(i, w) in weights {
                let Some(Some(clip)) = controller.clips.get(i) else {
                    continue;
                };
                let w = w * mix;
                if w <= 0. {
                    continue;
                }
                // Blend tree children share the phase of the state, even with different durations.
                let d = clip.duration_secs.max(1e-3);
                let ratio = d / length;
                let interval = Interval {
                    start: start * ratio,
                    end: end * ratio,
                    time: time * ratio,
                    duration: d,
                    loops: ((end - time) / length).round() as i32,
                };
                for (t, event) in
                    crossings_with_clip_time(clip, interval.start, interval.end, s.is_loop)
                {
                    let elapsed = (t - interval.start) / (ratio * s.speed);
                    self.events.push((
                        elapsed,
                        AnimationEvent {
                            owner: self.owner,
                            clip: i,
                            time: event.time,
                            method: event.function.clone(),
                            args: event.clone(),
                        },
                    ));
                }
                self.sample_clip(&mut pose, clip, interval, w, additive);
            }
        }
        let authored: Vec<Channel> = pose.channels.keys().copied().collect();
        self.blend(pose, weight.clamp(0., 1.), additive);
        if completing.is_some() {
            self.sample_transition_completion(
                (old.0, old.1),
                dt,
                state,
                weight,
                additive,
                &authored,
            );
        }
        Some(step)
    }

    fn apply(
        mut self,
        written: &mut Vec<Channel>,
        poses: &mut Query<&mut Transform>,
        commands: &mut Commands,
    ) {
        // Reset formerly animated channels once when the last layer driving them is muted.
        let mut channels = std::mem::take(&mut self.pose);
        let previous = std::mem::take(written);
        written.extend(channels.keys().copied());
        for key in previous {
            channels.entry(key).or_insert_with(|| self.reference(key));
        }
        // Channel order applies translation in the actor's previous orientation before turning.
        for ((target, kind), value) in channels {
            let Ok(mut tr) = poses.get_mut(target) else {
                continue;
            };
            match kind {
                TrackProperty::Translation if Some(target) == self.root => {
                    let delta = tr.rotation * value.truncate();
                    tr.translation += delta;
                }
                TrackProperty::Rotation if Some(target) == self.root => {
                    tr.rotation = (tr.rotation * quat(value)).normalize()
                }
                TrackProperty::Translation => tr.translation = value.truncate(),
                TrackProperty::Rotation => tr.rotation = quat(value),
                TrackProperty::Scale => tr.scale = value.truncate(),
            }
        }
        let mut events = self.events;
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, event) in events {
            commands.trigger(event);
        }
    }
}

fn animate(
    mut commands: Commands,
    clock: Res<UnityTime>,
    mut animators: Query<(&mut Animator, &UnityComponent)>,
    objects: Query<&GameObject>,
    mut poses: Query<&mut Transform>,
) {
    for (mut animator, c) in &mut animators {
        if !c.data.enabled || !objects.get(c.owner).is_ok_and(|go| go.active_in_hierarchy) {
            continue;
        }
        let Some(controller) = &c.data.controller else {
            continue;
        };
        let a = &mut *animator;
        let mut eval = Evaluation {
            controller,
            owner: c.owner,
            root: a.apply_root_motion.then_some(c.owner),
            targets: &a.targets,
            bind_pose: &a.bind_pose,
            pose: default(),
            events: default(),
        };
        // Take the snapshot before any state machine consumes a trigger.
        for layer in &mut a.additional_layers {
            layer.state.params.clone_from(&a.state.params);
        }
        a.last = eval.advance(&mut a.state, clock.delta, 1.);
        for layer in &mut a.additional_layers {
            layer.last = eval.advance(&mut layer.state, clock.delta, layer.weight);
            for (key, value) in &layer.state.params {
                if matches!(value, SimParamValue::Trigger(false))
                    && let Some(SimParamValue::Trigger(fired)) = a.state.params.get_mut(key)
                {
                    *fired = false;
                }
            }
        }
        eval.apply(&mut a.written, &mut poses, &mut commands);
    }
}
