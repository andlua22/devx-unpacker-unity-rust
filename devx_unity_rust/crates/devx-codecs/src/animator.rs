//! Pure-Rust decoder for Unity `AnimatorController` (`class_id == 91`) state machines,
//! layers, parameters, transitions, and linked `AnimationClip`s.

use crate::CodecResult;
use devx_plugin_api::AssetRef;
use devx_unity_io::{
    UnityObject, UnityValue, UnityWorkspaceData, extract_i32_field, extract_i64_field, losses,
};
use std::collections::HashMap;

pub use devx_unity_schema::animator::*;

/// Decodes a Unity `AnimatorController` (`class_id == 91`) binary TypeTree payload.
pub fn decode_animator_controller(
    obj: &UnityObject,
    file_index: usize,
    workspace: &UnityWorkspaceData,
) -> CodecResult<DecodedAnimatorController> {
    let props = obj.class.properties();
    let name = obj
        .name()
        .unwrap_or_else(|| "AnimatorController".to_owned());

    let mut tos: HashMap<u32, String> = HashMap::new();
    if let Some(arr) = props.get("m_TOS").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(m) = item.as_object()
                && let Some(h) = m.get("first").and_then(extract_i64_field)
                && let Some(s) = m.get("second").and_then(|v| v.as_str())
            {
                tos.insert(h as u32, s.to_owned());
            }
        }
    }

    // Resolve `m_AnimationClips` PPtr array.
    let mut clip_links = Vec::new();
    if let Some(arr) = props.get("m_AnimationClips").and_then(|v| v.as_array()) {
        for (index, item) in arr.iter().enumerate() {
            let asset_ref = item.as_object().and_then(|m| {
                let pid = m.get("m_PathID").and_then(extract_i64_field)?;
                if pid == 0 {
                    return None;
                }
                let fid = m.get("m_FileID").and_then(extract_i32_field).unwrap_or(0);
                let target_file = workspace.resolve_external_file(file_index, fid)?;
                Some(AssetRef {
                    file_index: target_file,
                    path_id: pid,
                })
            });
            let name_hint = asset_ref
                .and_then(|r| workspace.object_info(r.file_index, r.path_id))
                .and_then(|(l, info)| devx_unity_io::read_object(l, info).ok())
                .and_then(|o| o.name())
                .unwrap_or_else(|| format!("Clip[{index}]"));
            clip_links.push(AnimatorClipLink {
                index,
                asset_ref,
                name_hint,
            });
        }
    }

    let ctrl_props = props
        .get("m_Controller")
        .and_then(|v| v.as_object());

    // Default values table
    let defaults_obj = ctrl_props
        .and_then(|c| c.get("m_DefaultValues"))
        .and_then(unwrap_data);
    let bool_defaults = extract_bool_vec(defaults_obj.and_then(|d| d.get("m_BoolValues")));
    let int_defaults = extract_i32_vec(defaults_obj.and_then(|d| d.get("m_IntValues")));
    let float_defaults = extract_f32_vec(defaults_obj.and_then(|d| d.get("m_FloatValues")));

    let mut parameters = Vec::new();
    if let Some(values) = ctrl_props
        .and_then(|c| c.get("m_Values"))
        .and_then(unwrap_data)
        .and_then(|d| d.get("m_ValueArray"))
        .and_then(|v| v.as_array())
    {
        for (idx, item) in values.iter().enumerate() {
            let Some(d) = unwrap_data(item) else {
                continue;
            };
            let id_hash = d.get("m_ID").and_then(extract_i64_field).unwrap_or(0) as u32;
            let p_name = tos
                .get(&id_hash)
                .cloned()
                .unwrap_or_else(|| format!("param_{idx}_{id_hash:#x}"));
            let ty = d.get("m_Type").and_then(extract_i32_field).unwrap_or(1);
            let val_idx = d.get("m_Index").and_then(extract_i32_field).unwrap_or(0) as usize;
            let (kind_label, default_display) = match ty {
                1 => (
                    "Float",
                    format!("{:.3}", float_defaults.get(val_idx).copied().unwrap_or(0.0)),
                ),
                3 => (
                    "Int",
                    format!("{}", int_defaults.get(val_idx).copied().unwrap_or(0)),
                ),
                4 => (
                    "Bool",
                    format!("{}", bool_defaults.get(val_idx).copied().unwrap_or(false)),
                ),
                9 => ("Trigger", "false".to_owned()),
                _ => ("Unknown", format!("ty={ty}")),
            };
            parameters.push(AnimatorParamDef {
                name: p_name,
                kind_label: kind_label.into(),
                default_display,
            });
        }
    }

    let mut layers = Vec::new();
    if let Some(layer_arr) = ctrl_props
        .and_then(|c| c.get("m_LayerArray"))
        .and_then(|v| v.as_array())
    {
        for (idx, item) in layer_arr.iter().enumerate() {
            let Some(d) = unwrap_data(item) else {
                continue;
            };
            let binding = d.get("m_Binding").and_then(extract_i64_field).unwrap_or(0) as u32;
            let lname = tos
                .get(&binding)
                .cloned()
                .unwrap_or_else(|| format!("Layer {idx}"));
            layers.push(AnimatorLayerDef {
                name: lname,
                state_machine_idx: d
                    .get("m_StateMachineIndex")
                    .and_then(extract_i32_field)
                    .unwrap_or(0) as usize,
                default_weight: d
                    .get("m_DefaultWeight")
                    .and_then(UnityValue::as_f64)
                    .unwrap_or(0.0) as f32,
                blending_mode: d
                    .get("(int&)m_LayerBlendingMode")
                    .or_else(|| d.get("m_LayerBlendingMode"))
                    .and_then(extract_i32_field)
                    .unwrap_or(0),
            });
        }
    }

    let mut state_machines = Vec::new();
    if let Some(sm_arr) = ctrl_props
        .and_then(|c| c.get("m_StateMachineArray"))
        .and_then(|v| v.as_array())
    {
        for sm_item in sm_arr {
            let Some(sm_d) = unwrap_data(sm_item) else {
                continue;
            };
            let default_state = sm_d
                .get("m_DefaultState")
                .and_then(extract_i32_field)
                .unwrap_or(0)
                .max(0) as usize;

            let any_state_transitions = sm_d
                .get("m_AnyStateTransitionConstantArray")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|t| parse_transition(unwrap_data(t)?, &tos, true))
                        .collect()
                })
                .unwrap_or_default();

            let mut states = Vec::new();
            if let Some(st_arr) = sm_d
                .get("m_StateConstantArray")
                .and_then(|v| v.as_array())
            {
                for (st_idx, st_item) in st_arr.iter().enumerate() {
                    let Some(sd) = unwrap_data(st_item) else {
                        continue;
                    };
                    let name_id = sd.get("m_NameID").and_then(extract_i64_field).unwrap_or(0) as u32;
                    let path_id = sd.get("m_PathID").and_then(extract_i64_field).unwrap_or(0) as u32;
                    let st_name = tos
                        .get(&name_id)
                        .or_else(|| tos.get(&path_id))
                        .cloned()
                        .unwrap_or_else(|| format!("State_{st_idx}"));
                    let tag_id = sd.get("m_TagID").and_then(extract_i64_field).unwrap_or(0) as u32;
                    let tag = tos.get(&tag_id).cloned().unwrap_or_default();
                    let speed = sd.get("m_Speed").and_then(UnityValue::as_f64).unwrap_or(1.0) as f32;
                    let is_loop = sd
                        .get("m_Loop")
                        .and_then(UnityValue::as_bool)
                        .unwrap_or(false);

                    let (leaf_clip_indices, blend_tree) =
                        parse_state_blend_tree(sd, &tos, |reason| {
                            if let Some(file) = workspace.files.get(file_index) {
                                let path_id = obj.info.path_id;
                                let class = "AnimatorController";
                                losses::record(
                                    &file.virtual_path,
                                    path_id,
                                    class,
                                    "decode",
                                    reason,
                                );
                            }
                        });

                    let transitions = sd
                        .get("m_TransitionConstantArray")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| parse_transition(unwrap_data(t)?, &tos, false))
                                .collect()
                        })
                        .unwrap_or_default();

                    states.push(AnimatorStateDef {
                        index: st_idx,
                        name: st_name,
                        tag,
                        speed,
                        is_loop,
                        is_default: st_idx == default_state,
                        leaf_clip_indices,
                        blend_tree,
                        transitions,
                    });
                }
            }

            state_machines.push(AnimatorStateMachineDef {
                default_state,
                states,
                any_state_transitions,
            });
        }
    }

    Ok(DecodedAnimatorController {
        name,
        parameters,
        layers,
        state_machines,
        clip_links,
    })
}

fn parse_transition(
    d: &indexmap::IndexMap<String, UnityValue>,
    tos: &HashMap<u32, String>,
    is_any_state: bool,
) -> Option<AnimatorTransitionDef> {
    let dest = d.get("m_DestinationState").and_then(extract_i32_field).unwrap_or(-1);
    let is_exit = !(0..30000).contains(&dest);
    let destination_state_idx = if is_exit { None } else { Some(dest as usize) };
    let has_exit_time = d
        .get("m_HasExitTime")
        .and_then(UnityValue::as_bool)
        .unwrap_or(false);
    let exit_time = d
        .get("m_ExitTime")
        .and_then(UnityValue::as_f64)
        .unwrap_or(1.0) as f32;
    let duration = d
        .get("m_TransitionDuration")
        .and_then(UnityValue::as_f64)
        .unwrap_or(0.25) as f32;

    let mut conditions = Vec::new();
    if let Some(cond_arr) = d
        .get("m_ConditionConstantArray")
        .and_then(|v| v.as_array())
    {
        for c_item in cond_arr {
            let Some(cd) = unwrap_data(c_item) else {
                continue;
            };
            let ev_id = cd.get("m_EventID").and_then(extract_i64_field).unwrap_or(0) as u32;
            let param_name = tos
                .get(&ev_id)
                .cloned()
                .unwrap_or_else(|| format!("{ev_id:#x}"));
            let mode = cd.get("m_ConditionMode").and_then(extract_i32_field).unwrap_or(0);
            let mode_label = match mode {
                1 => "If (true)",
                2 => "IfNot (false)",
                3 => ">",
                4 => "<",
                6 => "==",
                7 => "!=",
                _ => "cond",
            };
            let threshold = cd
                .get("m_EventThreshold")
                .and_then(UnityValue::as_f64)
                .unwrap_or(0.0) as f32;
            conditions.push(AnimatorTransitionCondition {
                param_name,
                mode_label: mode_label.into(),
                threshold,
            });
        }
    }

    Some(AnimatorTransitionDef {
        destination_state_idx,
        is_exit,
        is_any_state,
        has_exit_time,
        exit_time,
        duration,
        conditions,
    })
}

pub(crate) fn unwrap_data(v: &UnityValue) -> Option<&indexmap::IndexMap<String, UnityValue>> {
    let obj = v.as_object()?;
    if let Some(inner) = obj.get("data").and_then(|d| d.as_object()) {
        Some(inner)
    } else {
        Some(obj)
    }
}

fn extract_bool_vec(v: Option<&UnityValue>) -> Vec<bool> {
    v.and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(UnityValue::as_bool).collect())
        .unwrap_or_default()
}

fn extract_i32_vec(v: Option<&UnityValue>) -> Vec<i32> {
    v.and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(extract_i32_field).collect())
        .unwrap_or_default()
}

fn extract_f32_vec(v: Option<&UnityValue>) -> Vec<f32> {
    v.and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(UnityValue::as_f64)
                .map(|f| f as f32)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_state_blend_tree(
    sd: &indexmap::IndexMap<String, UnityValue>,
    tos: &HashMap<u32, String>,
    mut lose: impl FnMut(String),
) -> (Vec<usize>, Vec<BlendTreeNodeDef>) {
    let mut leaf_clip_indices = Vec::new();
    let mut blend_tree = Vec::new();
    let Some(bt_arr) = sd
        .get("m_BlendTreeConstantArray")
        .and_then(|v| v.as_array())
    else {
        return (leaf_clip_indices, blend_tree);
    };

    for bt in bt_arr {
        let Some(bt_d) = unwrap_data(bt) else {
            continue;
        };
        let Some(nodes) = bt_d.get("m_NodeArray").and_then(|v| v.as_array()) else {
            continue;
        };
        for node in nodes {
            let Some(nd) = unwrap_data(node) else {
                continue;
            };
            let clip_id = nd
                .get("m_ClipID")
                .and_then(extract_i32_field)
                .filter(|&ci| ci >= 0)
                .map(|ci| {
                    let u = ci as usize;
                    if !leaf_clip_indices.contains(&u) {
                        leaf_clip_indices.push(u);
                    }
                    u
                });

            if blend_tree.len() < nodes.len() {
                let resolve_param = |key: &str| -> Option<String> {
                    let hash = nd.get(key).and_then(extract_i64_field)? as u32;
                    (hash != u32::MAX).then(|| tos.get(&hash).cloned()).flatten()
                };
                let child_indices: Vec<usize> = nd
                    .get("m_ChildIndices")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(extract_i32_field)
                            .filter(|&i| i >= 0)
                            .map(|i| i as usize)
                            .collect()
                    })
                    .unwrap_or_default();
                // Unity stores type 0 (1D) on a leaf as well, which only plays its clip.
                let kind = if child_indices.is_empty() {
                    BlendTreeKind::SimpleClip
                } else {
                    let raw = nd.get("m_BlendType").and_then(extract_i32_field);
                    raw.and_then(BlendTreeKind::from_raw).unwrap_or_else(|| {
                        let raw = raw.map_or_else(|| "missing".to_owned(), |r| r.to_string());
                        lose(format!(
                            "guess: a blend tree node has m_BlendType {raw}, which is unknown; it plays one clip"
                        ));
                        BlendTreeKind::SimpleClip
                    })
                };
                let thresholds_1d = nd
                    .get("m_Blend1dData")
                    .and_then(unwrap_data)
                    .map(|d| extract_f32_vec(d.get("m_ChildThresholdArray")))
                    .unwrap_or_default();
                let positions_2d = nd
                    .get("m_Blend2dData")
                    .and_then(unwrap_data)
                    .and_then(|d| d.get("m_ChildPositionArray"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                let po = unwrap_data(p)?;
                                let x = po.get("x").and_then(UnityValue::as_f64).unwrap_or(0.0) as f32;
                                let y = po.get("y").and_then(UnityValue::as_f64).unwrap_or(0.0) as f32;
                                Some([x, y])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // Only the Freeform Directional evaluation reads the neighbour lists.
                let neighbors_2d = nd
                    .get("m_Blend2dData")
                    .filter(|_| kind == BlendTreeKind::Blend2DFreeformDirectional)
                    .and_then(unwrap_data)
                    .and_then(|d| d.get("m_ChildNeighborListArray"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|list| {
                                let list = unwrap_data(list);
                                extract_i32_vec(list.and_then(|l| l.get("m_NeighborArray")))
                                    .into_iter()
                                    .filter_map(|i| usize::try_from(i).ok())
                                    .collect()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let direct_data = nd.get("m_BlendDirectData").and_then(unwrap_data);
                let direct_params = direct_data
                    .and_then(|d| d.get("m_ChildBlendEventIDArray"))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|v| {
                                let h = extract_i64_field(v)? as u32;
                                (h != u32::MAX).then(|| tos.get(&h).cloned()).flatten()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let normalized_direct = direct_data
                    .and_then(|d| d.get("m_NormalizedBlendValues"))
                    .and_then(UnityValue::as_bool)
                    .unwrap_or(false);

                blend_tree.push(BlendTreeNodeDef {
                    kind,
                    clip_id,
                    param_x: resolve_param("m_BlendEventID"),
                    param_y: resolve_param("m_BlendEventYID"),
                    child_indices,
                    thresholds_1d,
                    positions_2d,
                    neighbors_2d,
                    direct_params,
                    normalized_direct,
                });
            }
        }
    }
    (leaf_clip_indices, blend_tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animator_simulator_evaluates_conditions_and_crossfades() {
        let ctrl = DecodedAnimatorController {
            name: "HeroCtrl".into(),
            parameters: vec![
                AnimatorParamDef {
                    name: "Speed".into(),
                    kind_label: "Float".into(),
                    default_display: "0.000".into(),
                },
                AnimatorParamDef {
                    name: "Attack".into(),
                    kind_label: "Trigger".into(),
                    default_display: "false".into(),
                },
            ],
            layers: vec![AnimatorLayerDef {
                name: "Base".into(),
                state_machine_idx: 0,
                default_weight: 1.0,
                blending_mode: 0,
            }],
            state_machines: vec![AnimatorStateMachineDef {
                default_state: 0,
                states: vec![
                    AnimatorStateDef {
                        index: 0,
                        name: "Idle".into(),
                        tag: String::new(),
                        speed: 1.0,
                        is_loop: true,
                        is_default: true,
                        leaf_clip_indices: vec![0],
                        blend_tree: Vec::new(),
                        transitions: vec![AnimatorTransitionDef {
                            destination_state_idx: Some(1),
                            is_exit: false,
                            is_any_state: false,
                            has_exit_time: false,
                            exit_time: 1.0,
                            duration: 0.2,
                            conditions: vec![AnimatorTransitionCondition {
                                param_name: "Speed".into(),
                                mode_label: ">".into(),
                                threshold: 0.5,
                            }],
                        }],
                    },
                    AnimatorStateDef {
                        index: 1,
                        name: "Run".into(),
                        tag: String::new(),
                        speed: 1.0,
                        is_loop: true,
                        is_default: false,
                        leaf_clip_indices: vec![1],
                        blend_tree: Vec::new(),
                        transitions: vec![AnimatorTransitionDef {
                            destination_state_idx: Some(2),
                            is_exit: false,
                            is_any_state: false,
                            has_exit_time: false,
                            exit_time: 1.0,
                            duration: 0.0,
                            conditions: vec![AnimatorTransitionCondition {
                                param_name: "Attack".into(),
                                mode_label: "If (true)".into(),
                                threshold: 0.0,
                            }],
                        }],
                    },
                    AnimatorStateDef {
                        index: 2,
                        name: "Slash".into(),
                        tag: String::new(),
                        speed: 1.0,
                        is_loop: false,
                        is_default: false,
                        leaf_clip_indices: vec![2],
                        blend_tree: Vec::new(),
                        transitions: vec![AnimatorTransitionDef {
                            destination_state_idx: Some(0),
                            is_exit: false,
                            is_any_state: false,
                            has_exit_time: true,
                            exit_time: 0.9,
                            duration: 0.0,
                            conditions: vec![],
                        }],
                    },
                ],
                any_state_transitions: Vec::new(),
            }],
            clip_links: Vec::new(),
        };

        let mut sim = AnimatorSimState::from_controller(&ctrl, 0);
        let s0 = sim.step(&ctrl, 0.1, |_| 1.0);
        assert_eq!(s0.current_state_idx, 0);
        assert!(s0.transition_target_idx.is_none());

        sim.params.insert("Speed".into(), SimParamValue::Float(1.0));
        let s1 = sim.step(&ctrl, 0.05, |_| 1.0);
        assert_eq!(s1.transition_target_idx, Some(1));

        let s2 = sim.step(&ctrl, 0.25, |_| 1.0);
        assert_eq!(s2.current_state_idx, 1);
        assert!(s2.transition_target_idx.is_none());

        sim.fire_trigger("Attack");
        let s3 = sim.step(&ctrl, 0.05, |_| 1.0);
        assert_eq!(s3.current_state_idx, 2);
        assert_eq!(sim.params.get("Attack"), Some(&SimParamValue::Trigger(false)));

        let s4 = sim.step(&ctrl, 0.95, |_| 1.0);
        assert_eq!(s4.current_state_idx, 0);
    }

    #[test]
    fn blend_tree_evaluates_1d_and_2d_child_weights() {
        let bt_state = AnimatorStateDef {
            index: 0,
            name: "Locomotion1D".into(),
            tag: String::new(),
            speed: 1.0,
            is_loop: true,
            is_default: true,
            leaf_clip_indices: vec![0, 1, 2],
            blend_tree: vec![
                BlendTreeNodeDef {
                    kind: BlendTreeKind::Blend1D,
                    param_x: Some("Speed".into()),
                    child_indices: vec![1, 2, 3],
                    thresholds_1d: vec![0.0, 1.0, 3.0],
                    ..Default::default()
                },
                BlendTreeNodeDef {
                    clip_id: Some(0),
                    ..Default::default()
                },
                BlendTreeNodeDef {
                    clip_id: Some(1),
                    ..Default::default()
                },
                BlendTreeNodeDef {
                    clip_id: Some(2),
                    ..Default::default()
                },
            ],
            transitions: Vec::new(),
        };

        let mut params = HashMap::new();
        params.insert("Speed".into(), SimParamValue::Float(2.0));
        let w = bt_state.evaluate_clip_weights(&params);
        assert_eq!(w.len(), 2);
        let w1 = w.iter().find(|x| x.0 == 1).map_or(0.0, |x| x.1);
        let w2 = w.iter().find(|x| x.0 == 2).map_or(0.0, |x| x.1);
        assert!((w1 - 0.5).abs() < 1e-4 && (w2 - 0.5).abs() < 1e-4);

        let bt2d = AnimatorStateDef {
            index: 1,
            name: "Strafe2D".into(),
            tag: String::new(),
            speed: 1.0,
            is_loop: true,
            is_default: false,
            leaf_clip_indices: vec![0, 1, 2],
            blend_tree: vec![
                BlendTreeNodeDef {
                    kind: BlendTreeKind::Blend2DFreeformDirectional,
                    param_x: Some("VelX".into()),
                    param_y: Some("VelY".into()),
                    child_indices: vec![1, 2, 3],
                    positions_2d: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
                    ..Default::default()
                },
                BlendTreeNodeDef { clip_id: Some(0), ..Default::default() },
                BlendTreeNodeDef { clip_id: Some(1), ..Default::default() },
                BlendTreeNodeDef { clip_id: Some(2), ..Default::default() },
            ],
            transitions: Vec::new(),
        };
        params.insert("VelX".into(), SimParamValue::Float(0.5));
        params.insert("VelY".into(), SimParamValue::Float(0.5));
        let w2d = bt2d.evaluate_clip_weights(&params);
        let sum: f32 = w2d.iter().map(|x| x.1).sum();
        assert!((sum - 1.0).abs() < 1e-4);
        assert!(w2d.iter().any(|&(cid, wt)| (cid == 1 || cid == 2) && wt > 0.3));
    }

    fn object(fields: Vec<(&str, UnityValue)>) -> UnityValue {
        UnityValue::Object(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    fn ints(values: &[i64]) -> UnityValue {
        UnityValue::Array(values.iter().map(|&v| UnityValue::Integer(v)).collect())
    }

    /// A state with one parent node of `blend_type` over two clips, as `m_StateConstantArray` has it.
    fn two_clip_state(blend_type: i64) -> UnityValue {
        let leaf = |clip| {
            object(vec![
                ("m_BlendType", UnityValue::Integer(0)),
                ("m_ClipID", UnityValue::Integer(clip)),
                ("m_ChildIndices", ints(&[])),
            ])
        };
        let thresholds = UnityValue::Array(vec![UnityValue::Float(0.0), UnityValue::Float(1.0)]);
        let parent = object(vec![
            ("m_BlendType", UnityValue::Integer(blend_type)),
            ("m_BlendEventID", UnityValue::Integer(7)),
            ("m_ClipID", UnityValue::Integer(i64::from(u32::MAX))),
            ("m_ChildIndices", ints(&[1, 2])),
            (
                "m_Blend1dData",
                object(vec![("m_ChildThresholdArray", thresholds)]),
            ),
        ]);
        let nodes = UnityValue::Array(vec![parent, leaf(0), leaf(1)]);
        let tree = object(vec![("m_NodeArray", nodes)]);
        object(vec![(
            "m_BlendTreeConstantArray",
            UnityValue::Array(vec![tree]),
        )])
    }

    fn parse(state: &UnityValue) -> (Vec<BlendTreeNodeDef>, Vec<String>) {
        let tos = HashMap::from([(7, "Speed"), (8, "x"), (9, "y")].map(|(h, n)| (h, n.to_owned())));
        let mut lost = Vec::new();
        let state = state.as_object().expect("state");
        let (_, tree) = parse_state_blend_tree(state, &tos, |reason| lost.push(reason));
        (tree, lost)
    }

    fn weights(tree: Vec<BlendTreeNodeDef>, params: &[(&str, f32)]) -> Vec<f32> {
        let clips = tree
            .iter()
            .filter_map(|n| n.clip_id)
            .max()
            .map_or(0, |c| c + 1);
        let state = AnimatorStateDef {
            index: 0,
            name: String::new(),
            tag: String::new(),
            speed: 1.0,
            is_loop: true,
            is_default: true,
            leaf_clip_indices: (0..clips).collect(),
            blend_tree: tree,
            transitions: Vec::new(),
        };
        let params = params
            .iter()
            .map(|&(name, value)| (name.to_owned(), SimParamValue::Float(value)))
            .collect();
        let mut out = vec![0.0; clips];
        for (clip, weight) in state.evaluate_clip_weights(&params) {
            out[clip] = weight;
        }
        out
    }

    fn assert_weights(got: &[f32], want: &[f32]) {
        let close =
            got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4);
        assert!(close, "got {got:?}, want {want:?}");
    }

    #[test]
    fn blend_type_zero_with_children_decodes_as_1d() {
        let (tree, lost) = parse(&two_clip_state(0));
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(tree[0].kind, BlendTreeKind::Blend1D);
        // The leaves store type 0 too, and stay single clips.
        assert_eq!(tree[1].kind, BlendTreeKind::SimpleClip);
        assert_eq!(tree[2].kind, BlendTreeKind::SimpleClip);
        assert_weights(&weights(tree, &[("Speed", 0.5)]), &[0.5, 0.5]);
    }

    #[test]
    fn blend_types_follow_unity_blend_tree_type() {
        use BlendTreeKind::*;
        let kinds = [
            Blend1D,
            Blend2DSimpleDirectional,
            Blend2DFreeformDirectional,
            Blend2DFreeformCartesian,
            Direct,
        ];
        for (raw, kind) in (0..).zip(kinds) {
            assert_eq!(
                parse(&two_clip_state(raw)).0[0].kind,
                kind,
                "m_BlendType {raw}"
            );
        }
        let (tree, lost) = parse(&two_clip_state(5));
        assert_eq!(tree[0].kind, BlendTreeKind::SimpleClip);
        assert_eq!(lost.len(), 1);
        assert!(
            lost[0].starts_with("guess:") && lost[0].contains('5'),
            "{lost:?}"
        );
    }

    /// The lists are read from `m_Blend2dData`, laid out as a bundle built by Unity 2021.3.23f1
    /// stores it.
    #[test]
    fn freeform_directional_neighbor_lists_are_decoded() {
        let node = |fields| object(vec![("data", object(fields))]);
        let leaf = |clip| {
            node(vec![
                ("m_ClipID", UnityValue::Integer(clip)),
                ("m_ChildIndices", ints(&[])),
            ])
        };
        let positions = [0.0, 1.0, 2.0].map(|y| {
            object(vec![
                ("x", UnityValue::Float(0.0)),
                ("y", UnityValue::Float(y)),
            ])
        });
        let neighbors =
            [&[1][..], &[0, 2], &[1]].map(|list| object(vec![("m_NeighborArray", ints(list))]));
        let blend_2d = node(vec![
            (
                "m_ChildPositionArray",
                UnityValue::Array(positions.to_vec()),
            ),
            (
                "m_ChildNeighborListArray",
                UnityValue::Array(neighbors.to_vec()),
            ),
        ]);
        let parent = node(vec![
            ("m_BlendType", UnityValue::Integer(2)),
            ("m_BlendEventID", UnityValue::Integer(8)),
            ("m_BlendEventYID", UnityValue::Integer(9)),
            ("m_ChildIndices", ints(&[1, 2, 3])),
            ("m_Blend2dData", blend_2d),
        ]);
        let nodes = UnityValue::Array(vec![parent, leaf(0), leaf(1), leaf(2)]);
        let trees = UnityValue::Array(vec![node(vec![("m_NodeArray", nodes)])]);

        let (tree, lost) = parse(&object(vec![("m_BlendTreeConstantArray", trees)]));
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(tree[0].neighbors_2d, [vec![1], vec![0, 2], vec![1]]);
        // With every child bounding every other, the farther clip would change these.
        assert_weights(
            &weights(tree, &[("x", 1.5), ("y", 0.0)]),
            &[0.067399, 0.466300, 0.466300],
        );
    }

    /// A 2D node over clips `0..positions.len()` with the given neighbour lists.
    fn tree_2d(
        kind: BlendTreeKind,
        positions: &[[f32; 2]],
        neighbors: &[&[usize]],
    ) -> Vec<BlendTreeNodeDef> {
        let mut tree = vec![BlendTreeNodeDef {
            kind,
            param_x: Some("x".into()),
            param_y: Some("y".into()),
            child_indices: (1..=positions.len()).collect(),
            positions_2d: positions.to_vec(),
            neighbors_2d: neighbors.iter().map(|list| list.to_vec()).collect(),
            ..Default::default()
        }];
        tree.extend((0..positions.len()).map(|clip| BlendTreeNodeDef {
            clip_id: Some(clip),
            ..Default::default()
        }));
        tree
    }

    /// Expected weights are what `Animator.GetCurrentAnimatorClipInfo` returned in Unity
    /// 2021.3.23f1 for blend trees with these positions.
    #[test]
    fn freeform_directional_weights_match_unity() {
        use BlendTreeKind::{Blend2DFreeformCartesian, Blend2DFreeformDirectional};
        let at = |tree, x, y| weights(tree, &[("x", x), ("y", y)]);
        let cross = [[0.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [1.0, 0.0], [0.0, -1.0]];
        let polar = || tree_2d(Blend2DFreeformDirectional, &cross, &[]);
        assert_weights(
            &at(polar(), -0.75, 0.75),
            &[0.074976, 0.462512, 0.462512, 0.0, 0.0],
        );
        assert_weights(
            &at(polar(), 1.5, 0.75),
            &[0.0, 0.295167, 0.0, 0.704833, 0.0],
        );
        let cartesian = tree_2d(Blend2DFreeformCartesian, &cross, &[]);
        assert_weights(&at(cartesian, -0.75, 0.75), &[0.2, 0.4, 0.4, 0.0, 0.0]);

        let one = tree_2d(Blend2DFreeformDirectional, &[[0.0, 0.0], [0.0, 1.0]], &[]);
        assert_weights(&at(one, 0.75, 0.0), &[0.536085, 0.463915]);

        // Opposite both children, none reaches the sample and Unity shares the weight.
        let ahead = tree_2d(Blend2DFreeformDirectional, &[[0.0, 2.0], [0.0, 3.0]], &[]);
        assert_weights(&at(ahead, 0.0, -2.25), &[0.5, 0.5]);

        // The idle does not neighbour the farther clip, so it does not bound it.
        let line = [[0.0, 0.0], [0.0, 1.0], [0.0, 2.0]];
        let neighbors: [&[usize]; 3] = [&[1], &[0, 2], &[1]];
        let line = tree_2d(Blend2DFreeformDirectional, &line, &neighbors);
        assert_weights(&at(line, 1.5, 0.0), &[0.067399, 0.466300, 0.466300]);
    }
}
