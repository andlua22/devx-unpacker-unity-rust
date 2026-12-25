//! Engine-independent controller model and transition and blend-tree evaluator.
use super::AssetRef;
use std::collections::HashMap;
use std::f32::consts::PI;

/// Animator controller parameter definition and initial value.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorParamDef {
    pub name: String,
    pub kind_label: String,
    pub default_display: String,
}

/// Condition predicate attached to a state transition.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorTransitionCondition {
    pub param_name: String,
    pub mode_label: String,
    pub threshold: f32,
}

/// Outgoing state transition within an Animator state machine layer.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorTransitionDef {
    pub destination_state_idx: Option<usize>,
    pub is_exit: bool,
    pub is_any_state: bool,
    pub has_exit_time: bool,
    pub exit_time: f32,
    pub duration: f32,
    pub conditions: Vec<AnimatorTransitionCondition>,
}

/// Child blending mode encoded in a Unity `BlendTreeConstant` node (`m_BlendType`).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendTreeKind {
    #[default]
    SimpleClip,
    Blend1D,
    Blend2DSimpleDirectional,
    Blend2DFreeformDirectional,
    Blend2DFreeformCartesian,
    Direct,
}

impl BlendTreeKind {
    /// Decodes Unity's `m_BlendType` integer constant, or `None` for a value Unity does not have.
    ///
    /// The runtime `BlendTreeConstant` stores the editor's `BlendTreeType` number (observed in
    /// a bundle built by Unity 2021.3.23f1). A leaf stores 0 too, so only a node with children
    /// has a blend type; a leaf is [`Self::SimpleClip`].
    pub fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Blend1D),
            1 => Some(Self::Blend2DSimpleDirectional),
            2 => Some(Self::Blend2DFreeformDirectional),
            3 => Some(Self::Blend2DFreeformCartesian),
            4 => Some(Self::Direct),
            _ => None,
        }
    }

    /// Short display label describing the blend algorithm.
    pub fn label(self) -> &'static str {
        match self {
            Self::SimpleClip => "Clip",
            Self::Blend1D => "1D Blend",
            Self::Blend2DSimpleDirectional => "2D Simple Dir",
            Self::Blend2DFreeformDirectional => "2D Freeform Dir",
            Self::Blend2DFreeformCartesian => "2D Freeform Cart",
            Self::Direct => "Direct",
        }
    }
}

/// Single node inside a state's parsed `m_BlendTreeConstantArray`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Default)]
pub struct BlendTreeNodeDef {
    pub kind: BlendTreeKind,
    pub clip_id: Option<usize>,
    pub param_x: Option<String>,
    pub param_y: Option<String>,
    pub child_indices: Vec<usize>,
    pub thresholds_1d: Vec<f32>,
    pub positions_2d: Vec<[f32; 2]>,
    /// Unity's `m_ChildNeighborListArray` of a Freeform Directional node: for each child, the
    /// children that bound its weight. Empty means that every other child does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub neighbors_2d: Vec<Vec<usize>>,
    pub direct_params: Vec<Option<String>>,
    pub normalized_direct: bool,
}

/// Single state inside an `AnimatorController` state machine.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorStateDef {
    pub index: usize,
    pub name: String,
    pub tag: String,
    pub speed: f32,
    pub is_loop: bool,
    pub is_default: bool,
    pub leaf_clip_indices: Vec<usize>,
    pub blend_tree: Vec<BlendTreeNodeDef>,
    pub transitions: Vec<AnimatorTransitionDef>,
}

impl AnimatorStateDef {
    fn local_time(&self, time: f32, duration: f32) -> f32 {
        if self.is_loop && !(0.0..=duration).contains(&time) {
            time.rem_euclid(duration)
        } else {
            time.clamp(0., duration)
        }
    }

    /// Evaluates normalized `(clip_link_idx, weight)` pairs across the state's BlendTree for `params`.
    pub fn evaluate_clip_weights(
        &self,
        params: &HashMap<String, SimParamValue>,
    ) -> Vec<(usize, f32)> {
        if self.blend_tree.is_empty() {
            return self
                .leaf_clip_indices
                .first()
                .map_or_else(Vec::new, |&c| vec![(c, 1.0)]);
        }
        let mut accum: HashMap<usize, f32> = HashMap::new();
        eval_blend_node(&self.blend_tree, 0, 1.0, params, 0, &mut accum);
        if accum.is_empty() {
            return self
                .leaf_clip_indices
                .first()
                .map_or_else(Vec::new, |&c| vec![(c, 1.0)]);
        }
        let total: f32 = accum.values().sum();
        let mut out: Vec<(usize, f32)> = if total > 1e-6 {
            accum
                .into_iter()
                .filter(|&(_, w)| w > 1e-4)
                .map(|(c, w)| (c, w / total))
                .collect()
        } else {
            accum.into_iter().collect()
        };
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }
}

/// Decoded layer referencing a state machine.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorLayerDef {
    pub name: String,
    pub state_machine_idx: usize,
    pub default_weight: f32,
    pub blending_mode: i32,
}

/// Decoded state machine graph.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorStateMachineDef {
    pub default_state: usize,
    pub states: Vec<AnimatorStateDef>,
    pub any_state_transitions: Vec<AnimatorTransitionDef>,
}

/// Linked `AnimationClip` reference inside `m_AnimationClips`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorClipLink {
    pub index: usize,
    pub asset_ref: Option<AssetRef>,
    pub name_hint: String,
}

/// Complete decoded `AnimatorController` state machine summary.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct DecodedAnimatorController {
    pub name: String,
    pub parameters: Vec<AnimatorParamDef>,
    pub layers: Vec<AnimatorLayerDef>,
    pub state_machines: Vec<AnimatorStateMachineDef>,
    pub clip_links: Vec<AnimatorClipLink>,
}

/// Live simulation parameter value driving [`AnimatorSimState`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq)]
pub enum SimParamValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    Trigger(bool),
}

impl SimParamValue {
    fn as_f32(self) -> f32 {
        match self {
            Self::Float(v) => v,
            Self::Int(v) => v as f32,
            Self::Bool(b) | Self::Trigger(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }

    fn as_bool(self) -> bool {
        match self {
            Self::Float(v) => v > 0.5,
            Self::Int(v) => v != 0,
            Self::Bool(b) | Self::Trigger(b) => b,
        }
    }
}

/// Active cross-fade transition inside [`AnimatorSimState`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy)]
pub struct AnimatorActiveTransition {
    pub target_state_idx: usize,
    pub target_time_secs: f32,
    pub elapsed_secs: f32,
    pub duration_secs: f32,
}

/// Output snapshot produced by [`AnimatorSimState::step`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorSimStep {
    pub current_state_idx: usize,
    pub state_time_secs: f32,
    pub state_clip_weights: Vec<(usize, f32)>,
    pub transition_target_idx: Option<usize>,
    pub transition_time_secs: f32,
    pub transition_alpha: f32,
    pub target_clip_weights: Vec<(usize, f32)>,
}

/// Interactive state-machine simulator for a decoded [`DecodedAnimatorController`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone)]
pub struct AnimatorSimState {
    pub layer_idx: usize,
    pub current_state_idx: usize,
    pub state_time_secs: f32,
    pub active_transition: Option<AnimatorActiveTransition>,
    pub params: HashMap<String, SimParamValue>,
}

impl AnimatorSimState {
    /// Initializes simulation parameters and enters the default state for `layer_idx`.
    pub fn from_controller(ctrl: &DecodedAnimatorController, layer_idx: usize) -> Self {
        let mut params = HashMap::with_capacity(ctrl.parameters.len());
        for p in &ctrl.parameters {
            let val = match p.kind_label.as_str() {
                "Float" => SimParamValue::Float(p.default_display.trim().parse().unwrap_or(0.0)),
                "Int" => SimParamValue::Int(p.default_display.trim().parse().unwrap_or(0)),
                "Bool" => SimParamValue::Bool(p.default_display.trim() == "true"),
                "Trigger" => SimParamValue::Trigger(false),
                _ => SimParamValue::Bool(false),
            };
            params.insert(p.name.clone(), val);
        }
        let clamped_layer = layer_idx.min(ctrl.layers.len().saturating_sub(1));
        let default_state_idx = ctrl
            .layers
            .get(clamped_layer)
            .and_then(|l| ctrl.state_machines.get(l.state_machine_idx))
            .map_or(0, |sm| {
                sm.states
                    .iter()
                    .find(|s| s.is_default || s.index == sm.default_state)
                    .map_or(0, |s| s.index)
            });

        Self {
            layer_idx: clamped_layer,
            current_state_idx: default_state_idx,
            state_time_secs: 0.0,
            active_transition: None,
            params,
        }
    }

    /// Fires a named `Trigger` parameter (consumed once a matching transition begins).
    pub fn fire_trigger(&mut self, name: &str) {
        self.params
            .insert(name.to_owned(), SimParamValue::Trigger(true));
    }

    /// Resets state machine clock and transitions back to the layer's default state.
    pub fn reset(&mut self, ctrl: &DecodedAnimatorController) {
        let preserved_params = self.params.clone();
        *self = Self::from_controller(ctrl, self.layer_idx);
        for (k, v) in preserved_params {
            self.params.insert(
                k,
                match v {
                    SimParamValue::Trigger(_) => SimParamValue::Trigger(false),
                    other => other,
                },
            );
        }
    }

    /// Advances state machine clocks by `dt` seconds and evaluates transition conditions.
    pub fn step(
        &mut self,
        ctrl: &DecodedAnimatorController,
        dt: f32,
        mut state_duration_fn: impl FnMut(usize) -> f32,
    ) -> AnimatorSimStep {
        let sm = ctrl
            .layers
            .get(self.layer_idx)
            .and_then(|l| ctrl.state_machines.get(l.state_machine_idx));
        let Some(sm) = sm else {
            return AnimatorSimStep {
                current_state_idx: 0,
                state_time_secs: 0.0,
                state_clip_weights: Vec::new(),
                transition_target_idx: None,
                transition_time_secs: 0.0,
                transition_alpha: 0.0,
                target_clip_weights: Vec::new(),
            };
        };

        let cur_state = sm
            .states
            .iter()
            .find(|s| s.index == self.current_state_idx)
            .or_else(|| sm.states.first());
        let Some(cur_state) = cur_state else {
            return AnimatorSimStep {
                current_state_idx: 0,
                state_time_secs: 0.0,
                state_clip_weights: Vec::new(),
                transition_target_idx: None,
                transition_time_secs: 0.0,
                transition_alpha: 0.0,
                target_clip_weights: Vec::new(),
            };
        };
        self.current_state_idx = cur_state.index;

        let cur_dur = state_duration_fn(cur_state.index).max(1e-3);
        self.state_time_secs += dt.max(0.0) * cur_state.speed;
        let normalized_t = self.state_time_secs / cur_dur;
        self.state_time_secs = cur_state.local_time(self.state_time_secs, cur_dur);

        if let Some(ref mut tr) = self.active_transition {
            let tgt_dur = state_duration_fn(tr.target_state_idx).max(1e-3);
            if let Some(target) = sm.states.iter().find(|s| s.index == tr.target_state_idx) {
                tr.target_time_secs =
                    target.local_time(tr.target_time_secs + dt.max(0.0) * target.speed, tgt_dur);
            }
            tr.elapsed_secs += dt.max(0.0);
            if tr.elapsed_secs >= tr.duration_secs.max(1e-4) {
                self.current_state_idx = tr.target_state_idx;
                self.state_time_secs = tr.target_time_secs;
                self.active_transition = None;
            }
        } else {
            let mut fired: Option<&AnimatorTransitionDef> = None;
            for tr in &sm.any_state_transitions {
                if let Some(dst) = tr.destination_state_idx
                    && dst != self.current_state_idx
                    && transition_matches(tr, normalized_t, &self.params)
                {
                    fired = Some(tr);
                    break;
                }
            }
            if fired.is_none() {
                for tr in &cur_state.transitions {
                    if transition_matches(tr, normalized_t, &self.params) {
                        fired = Some(tr);
                        break;
                    }
                }
            }
            if let Some(tr) = fired {
                for cond in &tr.conditions {
                    if let Some(SimParamValue::Trigger(_)) = self.params.get(&cond.param_name) {
                        self.params
                            .insert(cond.param_name.clone(), SimParamValue::Trigger(false));
                    }
                }
                let next_idx = if tr.is_exit {
                    sm.default_state
                } else {
                    tr.destination_state_idx.unwrap_or(sm.default_state)
                };
                if tr.duration <= 1e-3 {
                    self.current_state_idx = next_idx;
                    self.state_time_secs = 0.0;
                } else {
                    self.active_transition = Some(AnimatorActiveTransition {
                        target_state_idx: next_idx,
                        target_time_secs: 0.0,
                        elapsed_secs: 0.0,
                        duration_secs: tr.duration,
                    });
                }
            }
        }

        let final_cur = sm.states.iter().find(|s| s.index == self.current_state_idx);
        let state_clip_weights = final_cur
            .map(|s| s.evaluate_clip_weights(&self.params))
            .unwrap_or_default();

        match self.active_transition {
            Some(tr) => {
                let target_clip_weights = sm
                    .states
                    .iter()
                    .find(|s| s.index == tr.target_state_idx)
                    .map(|s| s.evaluate_clip_weights(&self.params))
                    .unwrap_or_default();
                AnimatorSimStep {
                    current_state_idx: self.current_state_idx,
                    state_time_secs: self.state_time_secs,
                    state_clip_weights,
                    transition_target_idx: Some(tr.target_state_idx),
                    transition_time_secs: tr.target_time_secs,
                    transition_alpha: (tr.elapsed_secs / tr.duration_secs.max(1e-4))
                        .clamp(0.0, 1.0),
                    target_clip_weights,
                }
            }
            None => AnimatorSimStep {
                current_state_idx: self.current_state_idx,
                state_time_secs: self.state_time_secs,
                state_clip_weights,
                transition_target_idx: None,
                transition_time_secs: 0.0,
                transition_alpha: 0.0,
                target_clip_weights: Vec::new(),
            },
        }
    }
}

fn eval_blend_node(
    nodes: &[BlendTreeNodeDef],
    node_idx: usize,
    weight: f32,
    params: &HashMap<String, SimParamValue>,
    depth: usize,
    accum: &mut HashMap<usize, f32>,
) {
    if weight <= 1e-5 || depth >= 16 {
        return;
    }
    let Some(node) = nodes.get(node_idx) else {
        return;
    };
    if node.child_indices.is_empty() {
        if let Some(cid) = node.clip_id {
            *accum.entry(cid).or_insert(0.0) += weight;
        }
        return;
    }

    let n = node.child_indices.len();
    let mut local_w = vec![0.0f32; n];
    match node.kind {
        BlendTreeKind::SimpleClip => {
            if let Some(cid) = node.clip_id {
                *accum.entry(cid).or_insert(0.0) += weight;
                return;
            }
            local_w[0] = 1.0;
        }
        BlendTreeKind::Blend1D => {
            let p = node
                .param_x
                .as_deref()
                .and_then(|k| params.get(k))
                .map_or(0.0, |v| v.as_f32());
            eval_1d_weights(p, &node.thresholds_1d, &mut local_w);
        }
        BlendTreeKind::Blend2DSimpleDirectional
        | BlendTreeKind::Blend2DFreeformDirectional
        | BlendTreeKind::Blend2DFreeformCartesian => {
            let px = node
                .param_x
                .as_deref()
                .and_then(|k| params.get(k))
                .map_or(0.0, |v| v.as_f32());
            let py = node
                .param_y
                .as_deref()
                .and_then(|k| params.get(k))
                .map_or(0.0, |v| v.as_f32());
            let polar = (node.kind == BlendTreeKind::Blend2DFreeformDirectional)
                .then_some(node.neighbors_2d.as_slice());
            eval_2d_gradient_band_weights([px, py], &node.positions_2d, polar, &mut local_w);
        }
        BlendTreeKind::Direct => {
            let mut sum = 0.0f32;
            for (i, w) in local_w.iter_mut().enumerate() {
                let raw = node
                    .direct_params
                    .get(i)
                    .and_then(|p| p.as_deref())
                    .and_then(|k| params.get(k))
                    .map_or(0.0, |v| v.as_f32().max(0.0));
                *w = raw;
                sum += raw;
            }
            if node.normalized_direct && sum > 1e-5 {
                for w in &mut local_w {
                    *w /= sum;
                }
            } else if sum <= 1e-5 {
                local_w[0] = 1.0;
            }
        }
    }

    for (i, &child_idx) in node.child_indices.iter().enumerate() {
        let cw = local_w[i];
        if cw > 1e-5 {
            eval_blend_node(nodes, child_idx, weight * cw, params, depth + 1, accum);
        }
    }
}

fn eval_1d_weights(p: f32, thresholds: &[f32], out: &mut [f32]) {
    let n = out.len();
    if n == 0 {
        return;
    }
    if n == 1 || thresholds.len() < n {
        out[0] = 1.0;
        return;
    }
    let mut order: Vec<(usize, f32)> = (0..n).map(|i| (i, thresholds[i])).collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    if p <= order[0].1 {
        out[order[0].0] = 1.0;
        return;
    }
    if p >= order[n - 1].1 {
        out[order[n - 1].0] = 1.0;
        return;
    }
    for win in order.windows(2) {
        let (ia, ta) = win[0];
        let (ib, tb) = win[1];
        if p >= ta && p <= tb {
            let span = tb - ta;
            if span.abs() < 1e-6 {
                out[ia] = 1.0;
            } else {
                let t = ((p - ta) / span).clamp(0.0, 1.0);
                out[ia] = 1.0 - t;
                out[ib] = t;
            }
            return;
        }
    }
    out[order[0].0] = 1.0;
}

/// Gradient band weights of a 2D blend tree.
///
/// Without `polar` the bands are Cartesian. With it, they are the polar ones of Freeform
/// Directional, and it holds the node's neighbour lists. Both forms reproduce the weights that
/// Unity 2021.3.23f1 reports for its own blend trees of that type. Simple Directional also takes
/// the Cartesian path here, which is not what Unity does for it.
fn eval_2d_gradient_band_weights(
    p: [f32; 2],
    positions: &[[f32; 2]],
    polar: Option<&[Vec<usize>]>,
    out: &mut [f32],
) {
    let n = out.len();
    if n == 0 {
        return;
    }
    if n == 1 || positions.len() < n {
        out[0] = 1.0;
        return;
    }
    for (i, pos) in positions.iter().take(n).enumerate() {
        let dx = p[0] - pos[0];
        let dy = p[1] - pos[1];
        if dx * dx + dy * dy < 1e-8 {
            out[i] = 1.0;
            return;
        }
    }
    let positions = &positions[..n];
    let mut sum = 0.0f32;
    for (i, w) in out.iter_mut().enumerate() {
        *w = match polar {
            Some(neighbors) => {
                let own = (neighbors.len() == n).then(|| neighbors[i].as_slice());
                polar_band(p, positions, i, own)
            }
            None => cartesian_band(p, positions, i),
        };
        sum += *w;
    }
    if sum > 1e-6 {
        for w in out.iter_mut() {
            *w /= sum;
        }
    } else if polar.is_some() {
        // Unity shares the weight equally when no child reaches the sample.
        out.fill(1.0 / n as f32);
    } else {
        let mut best_i = 0;
        let mut best_d2 = f32::INFINITY;
        for (i, &pos) in positions.iter().enumerate() {
            let d2 = (p[0] - pos[0]).powi(2) + (p[1] - pos[1]).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                best_i = i;
            }
        }
        out[best_i] = 1.0;
    }
}

fn cartesian_band(p: [f32; 2], positions: &[[f32; 2]], i: usize) -> f32 {
    let pi = positions[i];
    let dpx = p[0] - pi[0];
    let dpy = p[1] - pi[1];
    let mut w_i = 1.0f32;
    for (j, &pj) in positions.iter().enumerate() {
        if i == j {
            continue;
        }
        let ex = pj[0] - pi[0];
        let ey = pj[1] - pi[1];
        let len2 = ex * ex + ey * ey;
        if len2 < 1e-8 {
            continue;
        }
        let h = 1.0 - (dpx * ex + dpy * ey) / len2;
        w_i = w_i.min(h.clamp(0.0, 1.0));
    }
    w_i.max(0.0)
}

/// The band of child `i` in (angle, length) space: the angle in radians, and the length
/// difference over the mean length of the two children. A child at the origin has no direction.
fn polar_band(p: [f32; 2], positions: &[[f32; 2]], i: usize, neighbors: Option<&[usize]>) -> f32 {
    const ORIGIN: f32 = 1e-5;
    let angle = |from: [f32; 2], to: [f32; 2]| {
        let cross = from[0] * to[1] - from[1] * to[0];
        cross.atan2(from[0] * to[0] + from[1] * to[1])
    };
    let pi = positions[i];
    let mag_i = pi[0].hypot(pi[1]);
    let mag_p = p[0].hypot(p[1]);
    let at_origin = mag_i < ORIGIN;
    let sample_angle = if at_origin || mag_p < ORIGIN {
        0.0
    } else {
        angle(pi, p)
    };
    // A child also fades with the sample's angle from it, to nothing in the opposite direction.
    let mut band = 1.0 - sample_angle.abs() / PI;
    let mut bound_by = |j: usize| {
        let Some(&pj) = positions.get(j).filter(|_| i != j) else {
            return;
        };
        let mag_j = pj[0].hypot(pj[1]);
        let mean = (mag_i + mag_j) * 0.5;
        if mean < ORIGIN {
            return;
        }
        let pair_angle = if at_origin {
            if mag_p < ORIGIN { 0.0 } else { angle(pj, p) }
        } else if mag_j < ORIGIN {
            sample_angle
        } else {
            let a = angle(pi, pj);
            // Opposite children count as +180 degrees from both sides.
            if a.abs() > PI - 1e-6 { PI } else { a }
        };
        let pair_length = (mag_j - mag_i) / mean;
        let len2 = pair_angle * pair_angle + pair_length * pair_length;
        if len2 < 1e-10 {
            return;
        }
        let dot = sample_angle * pair_angle + (mag_p - mag_i) / mean * pair_length;
        band = band.min(1.0 - dot / len2);
    };
    match neighbors {
        Some(list) => list.iter().copied().for_each(&mut bound_by),
        None => (0..positions.len()).for_each(&mut bound_by),
    }
    band.clamp(0.0, 1.0)
}

fn transition_matches(
    tr: &AnimatorTransitionDef,
    normalized_time: f32,
    params: &HashMap<String, SimParamValue>,
) -> bool {
    if tr.has_exit_time && normalized_time < tr.exit_time {
        return false;
    }
    if tr.conditions.is_empty() {
        return tr.has_exit_time;
    }
    tr.conditions.iter().all(|c| {
        let Some(&val) = params.get(&c.param_name) else {
            return false;
        };
        match c.mode_label.as_str() {
            "If (true)" => val.as_bool(),
            "IfNot (false)" => !val.as_bool(),
            ">" => val.as_f32() > c.threshold,
            "<" => val.as_f32() < c.threshold,
            "==" => (val.as_f32() - c.threshold).abs() < 1e-4,
            "!=" => (val.as_f32() - c.threshold).abs() >= 1e-4,
            _ => false,
        }
    })
}
