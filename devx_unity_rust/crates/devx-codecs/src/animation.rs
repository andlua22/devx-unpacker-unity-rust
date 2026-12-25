//! Pure-Rust Unity `AnimationClip` (`class_id == 74`) unpacker covering
//! `m_MuscleClip` (`StreamedClip` + `DenseClip` + `ConstantClip`), legacy keyframe curves,
//! and Unity hierarchy path CRC32 hashes.

use crate::{CodecResult};
use devx_unity_io::{UnityValue, class_name_for, extract_bool_field, extract_i32_field};
use unity_asset_binary::object::UnityObject;

pub use devx_unity_schema::{AnimationClipEvent, ClipCurve, ClipObjectRef};
pub use devx_unity_schema::{DecodedAnimationClip, DecodedAnimationTrack, TrackProperty};
pub use devx_unity_schema::{UiAnimChannel, DecodedUiAnimTrack, DecodedUiAnimationClip};

pub use devx_unity_schema::unity_path_crc32;

/// `m_MuscleClip.m_LoopTime`, the Loop Time setting of a Mecanim clip.
fn read_loop_time(obj: &UnityObject) -> Option<bool> {
    obj.class
        .properties()
        .get("m_MuscleClip")
        .and_then(UnityValue::as_object)
        .and_then(|mc| mc.get("m_LoopTime"))
        .and_then(extract_bool_field)
}

/// The loss to record for a written clip whose `loop_time` is a default and was not read from
/// `obj`. A legacy clip loops by its `wrap_mode`, so nothing is missing from one.
pub fn loop_time_loss(obj: &UnityObject) -> Option<&'static str> {
    let legacy = obj
        .class
        .properties()
        .get("m_Legacy")
        .and_then(extract_bool_field)
        == Some(true);
    (!legacy && read_loop_time(obj).is_none())
        .then_some("decode: no m_MuscleClip.m_LoopTime, loop_time is written as false")
}

/// The most keys a curve is sampled to: 5 minutes at 120 keys a second.
pub const MAX_SAMPLES: usize = 36_000;

fn number(map: &indexmap::IndexMap<String, UnityValue>, key: &str) -> f32 {
    map.get(key).and_then(UnityValue::as_f64).unwrap_or(0.0) as f32
}

fn text(map: &indexmap::IndexMap<String, UnityValue>, key: &str) -> String {
    let value = map.get(key).and_then(UnityValue::as_str);
    value.unwrap_or_default().to_owned()
}

/// A `PPtr` that points somewhere. Its target is looked up by `clip_resolve`.
fn object_ref(value: Option<&UnityValue>) -> Option<ClipObjectRef> {
    let map = value?.as_object()?;
    let path_id = map.get("m_PathID").and_then(UnityValue::as_i64)?;
    (path_id != 0).then(|| ClipObjectRef {
        file_id: map.get("m_FileID").and_then(extract_i32_field).unwrap_or(0),
        path_id,
        ..ClipObjectRef::default()
    })
}

fn parse_events(props: &indexmap::IndexMap<String, UnityValue>) -> Vec<AnimationClipEvent> {
    let events = props.get("m_Events").and_then(UnityValue::as_array);
    events
        .into_iter()
        .flatten()
        .filter_map(UnityValue::as_object)
        .map(|event| AnimationClipEvent {
            time: sanitize_f32(number(event, "time"), 0.0),
            function: text(event, "functionName"),
            string: text(event, "data"),
            float: sanitize_f32(number(event, "floatParameter"), 0.0),
            int: event
                .get("intParameter")
                .and_then(extract_i32_field)
                .unwrap_or(0),
            object: object_ref(event.get("objectReferenceParameter")),
        })
        .collect()
}

/// What the curve bindings of a clip give.
#[derive(Default)]
struct Bindings {
    tracks: Vec<DecodedAnimationTrack>,
    curves: Vec<ClipCurve>,
    dropped: Vec<String>,
    /// A curve needs more than [`MAX_SAMPLES`] keys.
    truncated: bool,
}

impl Bindings {
    fn count(&self) -> usize {
        self.tracks.len() + self.curves.len() + self.dropped.len()
    }
}

/// Decodes a Unity `AnimationClip` (`class_id == 74`): Transform curves into sampled tracks,
/// every other curve into `curves`, and its events.
pub fn decode_animation_clip(obj: &UnityObject) -> CodecResult<DecodedAnimationClip> {
    let props = obj.class.properties();
    let name = props
        .get("m_Name")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .or_else(|| obj.name())
        .unwrap_or_else(|| "AnimationClip".to_owned());

    let sample_rate = props
        .get("m_SampleRate")
        .and_then(UnityValue::as_f64)
        .unwrap_or(30.0)
        .max(1.0) as f32;
    let wrap_mode = props
        .get("m_WrapMode")
        .and_then(extract_i32_field)
        .unwrap_or(0);
    let loop_time = read_loop_time(obj).unwrap_or(false);

    let events = parse_events(props);
    let muscle = props.get("m_MuscleClip").and_then(UnityValue::as_object);
    let start_time = muscle.map_or(0.0, |mc| number(mc, "m_StartTime"));
    let stop_time = muscle.map_or(0.0, |mc| number(mc, "m_StopTime"));
    let muscle_duration = (stop_time - start_time).max(0.0);
    let binding_constant = props
        .get("m_ClipBindingConstant")
        .and_then(UnityValue::as_object);
    let generic = binding_constant
        .and_then(|b| b.get("genericBindings"))
        .and_then(UnityValue::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let clip = DecodedAnimationClip {
        name,
        sample_rate,
        wrap_mode,
        loop_time,
        events,
        start_time,
        stop_time,
        ..DecodedAnimationClip::default()
    };

    // 1. Try modern Mecanim `m_MuscleClip` + `m_ClipBindingConstant`.
    if let Some(clip_data) = muscle
        .and_then(|mc| mc.get("m_Clip"))
        .and_then(UnityValue::as_object)
        .and_then(|c| c.get("data"))
        .and_then(UnityValue::as_object)
        && binding_constant.is_some()
    {
        let streamed = parse_streamed_clip(clip_data.get("m_StreamedClip"));
        let dense = parse_dense_clip(clip_data.get("m_DenseClip"));
        let constants = parse_constant_clip(clip_data.get("m_ConstantClip"));

        let streamed_curves = streamed.curve_count;
        let dense_curves = dense.curve_count;
        let constant_curves = constants.len();

        let mut scalars: Vec<ScalarCurve> =
            Vec::with_capacity(streamed_curves + dense_curves + constant_curves);
        scalars.extend(streamed.curves);
        scalars.extend(dense.curves);
        for v in constants {
            scalars.push(ScalarCurve::Constant(v));
        }
        let total_curves = scalars.len();

        if total_curves > 0 {
            let mapping = binding_constant
                .and_then(|b| b.get("pptrCurveMapping"))
                .and_then(UnityValue::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let bindings =
                decode_generic_bindings(generic, mapping, &scalars, muscle_duration, sample_rate);
            return Ok(DecodedAnimationClip {
                duration_secs: muscle_duration,
                binding_count: bindings.count(),
                tracks: bindings.tracks,
                curves: bindings.curves,
                dropped: bindings.dropped,
                truncated: bindings.truncated,
                total_curves,
                streamed_curves,
                dense_curves,
                constant_curves,
                ..clip
            });
        }
    }

    // 2. Fallback: legacy `m_PositionCurves`, `m_RotationCurves` and the other curve arrays.
    let (mut bindings, legacy_duration) = decode_legacy_curves(props, sample_rate);
    let mut duration_secs = legacy_duration;
    let mut stop_time = legacy_duration;
    if bindings.count() == 0 {
        // A Mecanim clip without curve data. Its events fire only if it lasts; a clip with
        // neither keeps the duration 0 that playback has always seen.
        stop_time = clip.stop_time;
        if !clip.events.is_empty() {
            duration_secs = muscle_duration;
        }
        let lost = "the clip has bindings but no curve data";
        bindings.dropped = vec![lost.to_owned(); generic.len()];
    }
    Ok(DecodedAnimationClip {
        duration_secs,
        stop_time,
        binding_count: bindings.count(),
        total_curves: bindings.tracks.len(),
        tracks: bindings.tracks,
        curves: bindings.curves,
        dropped: bindings.dropped,
        truncated: bindings.truncated,
        ..clip
    })
}

#[derive(Debug, Clone)]
enum ScalarCurve {
    Streamed(Vec<StreamedKey>),
    Dense {
        begin_time: f32,
        sample_rate: f32,
        samples: Vec<f32>,
    },
    Constant(f32),
}

#[derive(Debug, Clone, Copy)]
struct StreamedKey {
    time: f32,
    coeff: [f32; 4], // a*dt^3 + b*dt^2 + c*dt + d
}

impl ScalarCurve {
    fn is_constant(&self) -> bool {
        match self {
            Self::Constant(_) => true,
            Self::Streamed(keys) => keys.len() <= 1,
            Self::Dense { samples, .. } => samples.len() <= 1,
        }
    }

    fn eval(&self, t: f32) -> f32 {
        match self {
            Self::Constant(v) => *v,
            Self::Dense {
                begin_time,
                sample_rate,
                samples,
            } => {
                if samples.is_empty() {
                    return 0.0;
                }
                if samples.len() == 1 || *sample_rate <= 0.0 {
                    return samples[0];
                }
                let fpos = ((t - *begin_time) * *sample_rate).max(0.0);
                let i0 = (fpos.floor() as usize).min(samples.len() - 1);
                let i1 = (i0 + 1).min(samples.len() - 1);
                let alpha = (fpos - i0 as f32).clamp(0.0, 1.0);
                samples[i0] + (samples[i1] - samples[i0]) * alpha
            }
            Self::Streamed(keys) => {
                if keys.is_empty() {
                    return 0.0;
                }
                // Find the latest key with key.time <= t.
                let idx = keys.partition_point(|k| k.time <= t).saturating_sub(1);
                let key = &keys[idx];
                if !key.time.is_finite() || key.time < -1e10 {
                    // Sentinel pre-start key holds initial constant value in coeff[3].
                    return key.coeff[3];
                }
                let dt = (t - key.time).max(0.0);
                let [a, b, c, d] = key.coeff;
                ((a * dt + b) * dt + c) * dt + d
            }
        }
    }
}

struct ParsedStreamed {
    curve_count: usize,
    curves: Vec<ScalarCurve>,
}

fn parse_streamed_clip(val: Option<&UnityValue>) -> ParsedStreamed {
    let Some(obj) = val.and_then(UnityValue::as_object) else {
        return ParsedStreamed {
            curve_count: 0,
            curves: Vec::new(),
        };
    };
    let curve_count = obj
        .get("curveCount")
        .and_then(extract_i32_field)
        .unwrap_or(0)
        .max(0) as usize;
    let Some(data_arr) = obj.get("data").and_then(UnityValue::as_array) else {
        return ParsedStreamed {
            curve_count,
            curves: vec![ScalarCurve::Constant(0.0); curve_count],
        };
    };

    let words: Vec<u32> = data_arr
        .iter()
        .filter_map(|v| v.as_i64().map(|n| n as u32))
        .collect();

    let mut per_curve_keys: Vec<Vec<StreamedKey>> = vec![Vec::new(); curve_count];
    let mut cursor = 0usize;
    while cursor + 2 <= words.len() {
        let time = f32::from_bits(words[cursor]);
        let key_count = words[cursor + 1] as usize;
        cursor += 2;
        if key_count > 100_000 || cursor + key_count * 5 > words.len() {
            break;
        }
        for _ in 0..key_count {
            let curve_idx = words[cursor] as usize;
            let coeff = [
                f32::from_bits(words[cursor + 1]),
                f32::from_bits(words[cursor + 2]),
                f32::from_bits(words[cursor + 3]),
                f32::from_bits(words[cursor + 4]),
            ];
            cursor += 5;
            if let Some(bucket) = per_curve_keys.get_mut(curve_idx) {
                bucket.push(StreamedKey { time, coeff });
            }
        }
    }

    let curves = per_curve_keys
        .into_iter()
        .map(ScalarCurve::Streamed)
        .collect();
    ParsedStreamed {
        curve_count,
        curves,
    }
}

struct ParsedDense {
    curve_count: usize,
    curves: Vec<ScalarCurve>,
}

fn parse_dense_clip(val: Option<&UnityValue>) -> ParsedDense {
    let Some(obj) = val.and_then(UnityValue::as_object) else {
        return ParsedDense {
            curve_count: 0,
            curves: Vec::new(),
        };
    };
    let begin_time = obj
        .get("m_BeginTime")
        .and_then(UnityValue::as_f64)
        .unwrap_or(0.0) as f32;
    let sample_rate = obj
        .get("m_SampleRate")
        .and_then(UnityValue::as_f64)
        .unwrap_or(30.0) as f32;
    let frame_count = obj
        .get("m_FrameCount")
        .and_then(extract_i32_field)
        .unwrap_or(0)
        .max(0) as usize;
    let curve_count = obj
        .get("m_CurveCount")
        .and_then(extract_i32_field)
        .unwrap_or(0)
        .max(0) as usize;

    let samples_flat: Vec<f32> = obj
        .get("m_SampleArray")
        .and_then(UnityValue::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                .collect()
        })
        .unwrap_or_default();

    let mut curves = Vec::with_capacity(curve_count);
    for c in 0..curve_count {
        let mut col = Vec::with_capacity(frame_count);
        for f in 0..frame_count {
            let idx = f * curve_count + c;
            if let Some(&s) = samples_flat.get(idx) {
                col.push(s);
            }
        }
        curves.push(ScalarCurve::Dense {
            begin_time,
            sample_rate,
            samples: col,
        });
    }

    ParsedDense {
        curve_count,
        curves,
    }
}

fn parse_constant_clip(val: Option<&UnityValue>) -> Vec<f32> {
    val.and_then(UnityValue::as_object)
        .and_then(|o| o.get("data"))
        .and_then(UnityValue::as_array)
        .map(|arr| {
            arr.iter()
                .map(|v| v.as_f64().unwrap_or(0.0) as f32)
                .collect()
        })
        .unwrap_or_default()
}

fn binding_width(type_id: i32, attribute: i32) -> usize {
    if type_id == 4 {
        match attribute {
            1 | 3 | 4 => 3, // localPosition, localScale, localEulerAngles
            2 => 4,         // localRotation quaternion
            _ => 1,
        }
    } else {
        1
    }
}

fn build_sample_times(duration: f32, sample_rate: f32, all_constant: bool) -> Vec<f32> {
    if all_constant || duration <= 1e-5 {
        return vec![0.0];
    }
    let dt = (1.0 / sample_rate.max(24.0)).max(1.0 / 120.0);
    let steps = (duration / dt).ceil() as usize;
    let steps = steps.clamp(1, MAX_SAMPLES);
    let mut times = Vec::with_capacity(steps + 1);
    for i in 0..steps {
        times.push((i as f32 / steps as f32) * duration);
    }
    times.push(duration);
    times
}

fn exceeds_sample_limit(duration: f32, sample_rate: f32) -> bool {
    let dt = (1.0 / sample_rate.max(24.0)).max(1.0 / 120.0);
    duration.is_finite() && (duration / dt).ceil() > MAX_SAMPLES as f32
}

/// The keys of one scalar curve. A key inside a run of equal values is left out, which does
/// not change the line between the keys. `None` if a value is not finite.
fn sample_curve(
    curve: &ScalarCurve,
    duration: f32,
    sample_rate: f32,
) -> Option<(Vec<f32>, Vec<f32>)> {
    let times = build_sample_times(duration, sample_rate, curve.is_constant());
    let values: Vec<f32> = times.iter().map(|&t| curve.eval(t)).collect();
    if values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let inside_run = |i: usize| {
        i > 0 && i + 1 < values.len() && values[i - 1] == values[i] && values[i] == values[i + 1]
    };
    let kept = (0..values.len()).filter(|&i| !inside_run(i));
    Some(kept.map(|i| (times[i], values[i])).unzip())
}

/// Turns the values of a curve of object references, which are indices into the clip's
/// `pptrCurveMapping`, into indices into the curve's own list.
fn take_objects(curve: &mut ClipCurve, mapping: &[UnityValue]) -> bool {
    let mut used: Vec<usize> = Vec::new();
    for value in &mut curve.values {
        let index = value.round();
        if index < 0.0 || index as usize >= mapping.len() {
            return false;
        }
        let index = index as usize;
        let at = used.iter().position(|&i| i == index).unwrap_or_else(|| {
            used.push(index);
            used.len() - 1
        });
        *value = at as f32;
    }
    // A null reference is a value too: it keeps its place with path id 0.
    curve.objects = used
        .into_iter()
        .map(|i| object_ref(Some(&mapping[i])).unwrap_or_default())
        .collect();
    true
}

fn decode_generic_bindings(
    bindings: &[UnityValue],
    mapping: &[UnityValue],
    scalars: &[ScalarCurve],
    duration: f32,
    sample_rate: f32,
) -> Bindings {
    let mut out = Bindings::default();
    let mut curve_cursor = 0usize;

    for b in bindings {
        let Some(m) = b.as_object() else {
            out.dropped.push("a binding is not a structure".to_owned());
            continue;
        };
        let type_id = m.get("typeID").and_then(extract_i32_field).unwrap_or(0);
        // A CRC32: the upper half of the values does not fit an `i32`.
        let attribute = m.get("attribute").and_then(UnityValue::as_i64).unwrap_or(0) as u32;
        let custom_type = m.get("customType").and_then(extract_i32_field).unwrap_or(0) as u8;
        let is_pptr = m
            .get("isPPtrCurve")
            .and_then(extract_i32_field)
            .unwrap_or(0)
            != 0
            || m.get("isPPtrCurve").and_then(extract_bool_field) == Some(true);
        let path_hash = m.get("path").and_then(UnityValue::as_i64).unwrap_or(0) as u32;
        let transform = type_id == 4 && matches!(attribute, 1..=4) && !is_pptr;
        let width = if transform {
            binding_width(type_id, attribute as i32)
        } else {
            1
        };

        if curve_cursor + width > scalars.len() {
            curve_cursor += width;
            out.dropped.push(format!(
                "class {type_id} attribute {attribute} has no curve data"
            ));
            continue;
        }

        let slice = &scalars[curve_cursor..curve_cursor + width];
        curve_cursor += width;
        out.truncated |= exceeds_sample_limit(duration, sample_rate)
            && !slice.iter().all(ScalarCurve::is_constant);

        if !transform {
            let Some((times, values)) = sample_curve(&slice[0], duration, sample_rate) else {
                out.dropped.push(format!(
                    "class {type_id} attribute {attribute} has values that are not finite"
                ));
                continue;
            };
            let mut curve = ClipCurve {
                path_hash,
                class_id: type_id,
                component: class_name_for(type_id),
                script: object_ref(m.get("script")),
                attribute,
                custom_type,
                times,
                values,
                ..ClipCurve::default()
            };
            if is_pptr && !take_objects(&mut curve, mapping) {
                out.dropped.push(format!(
                    "class {type_id} attribute {attribute} refers to an object that the clip does not list"
                ));
                continue;
            }
            out.curves.push(curve);
            continue;
        }

        let all_const = slice.iter().all(ScalarCurve::is_constant);
        let times = build_sample_times(duration, sample_rate, all_const);
        let (property, values) = match attribute {
            1 => {
                let mut vals = Vec::with_capacity(times.len() * 3);
                for &t in &times {
                    vals.push(sanitize_f32(slice[0].eval(t), 0.0));
                    vals.push(sanitize_f32(slice[1].eval(t), 0.0));
                    vals.push(sanitize_f32(slice[2].eval(t), 0.0));
                }
                (TrackProperty::Translation, vals)
            }
            2 => {
                let mut vals = Vec::with_capacity(times.len() * 4);
                let mut prev = [0.0f32, 0.0, 0.0, 1.0];
                for &t in &times {
                    let mut q = normalize_quat([
                        sanitize_f32(slice[0].eval(t), 0.0),
                        sanitize_f32(slice[1].eval(t), 0.0),
                        sanitize_f32(slice[2].eval(t), 0.0),
                        sanitize_f32(slice[3].eval(t), 1.0),
                    ]);
                    if dot4(prev, q) < 0.0 {
                        q = [-q[0], -q[1], -q[2], -q[3]];
                    }
                    prev = q;
                    vals.extend_from_slice(&q);
                }
                (TrackProperty::Rotation, vals)
            }
            3 => {
                let mut vals = Vec::with_capacity(times.len() * 3);
                for &t in &times {
                    vals.push(sanitize_f32(slice[0].eval(t), 1.0));
                    vals.push(sanitize_f32(slice[1].eval(t), 1.0));
                    vals.push(sanitize_f32(slice[2].eval(t), 1.0));
                }
                (TrackProperty::Scale, vals)
            }
            4 => {
                let mut vals = Vec::with_capacity(times.len() * 4);
                let mut prev = [0.0f32, 0.0, 0.0, 1.0];
                for &t in &times {
                    let ex = sanitize_f32(slice[0].eval(t), 0.0).to_radians();
                    let ey = sanitize_f32(slice[1].eval(t), 0.0).to_radians();
                    let ez = sanitize_f32(slice[2].eval(t), 0.0).to_radians();
                    let mut q = euler_xyz_extrinsic_to_quat(ex, ey, ez);
                    if dot4(prev, q) < 0.0 {
                        q = [-q[0], -q[1], -q[2], -q[3]];
                    }
                    prev = q;
                    vals.extend_from_slice(&q);
                }
                (TrackProperty::Rotation, vals)
            }
            // `transform` admits 1 to 4 only.
            _ => continue,
        };

        out.tracks.push(DecodedAnimationTrack {
            path_hash,
            path_name: None,
            property,
            times,
            values,
        });
    }

    out
}

fn legacy_keys(
    curve: &indexmap::IndexMap<String, UnityValue>,
) -> Vec<&indexmap::IndexMap<String, UnityValue>> {
    let keys = curve
        .get("curve")
        .and_then(UnityValue::as_object)
        .and_then(|c| c.get("m_Curve"))
        .and_then(UnityValue::as_array);
    keys.into_iter()
        .flatten()
        .filter_map(UnityValue::as_object)
        .collect()
}

/// A legacy float curve at `t`: the cubic through two keys and their slopes, which holds the
/// first value when a slope is infinite, as Unity's stepped keys are.
fn hermite(keys: &[[f32; 4]], t: f32) -> f32 {
    let next = keys.partition_point(|k| k[0] <= t);
    let [t0, v0, _, out_slope] = keys[next.saturating_sub(1)];
    let Some(&[t1, v1, in_slope, _]) = keys.get(next) else {
        return v0;
    };
    let dt = t1 - t0;
    if next == 0 || dt <= 0.0 || !out_slope.is_finite() || !in_slope.is_finite() {
        return v0;
    }
    let s = (t - t0) / dt;
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0
        + (s3 - 2.0 * s2 + s) * dt * out_slope
        + (-2.0 * s3 + 3.0 * s2) * v1
        + (s3 - s2) * dt * in_slope
}

/// The part of a legacy float or object curve that names what it animates.
fn legacy_curve_target(curve: &indexmap::IndexMap<String, UnityValue>) -> ClipCurve {
    let path = text(curve, "path");
    let property = text(curve, "attribute");
    let class_id = curve
        .get("classID")
        .and_then(extract_i32_field)
        .unwrap_or(0);
    ClipCurve {
        path_hash: unity_path_crc32(&path),
        path: Some(path),
        class_id,
        component: class_name_for(class_id),
        script: object_ref(curve.get("script")),
        attribute: unity_path_crc32(&property),
        property: (!property.is_empty()).then_some(property),
        ..ClipCurve::default()
    }
}

fn decode_legacy_curves(
    props: &indexmap::IndexMap<String, UnityValue>,
    sample_rate: f32,
) -> (Bindings, f32) {
    let mut out = Bindings::default();
    let mut max_time = 0.0f32;
    let array = |field: &str| {
        let items = props.get(field).and_then(UnityValue::as_array);
        items.map(Vec::as_slice).unwrap_or_default()
    };

    for (field, property) in [
        ("m_PositionCurves", TrackProperty::Translation),
        ("m_RotationCurves", TrackProperty::Rotation),
        ("m_ScaleCurves", TrackProperty::Scale),
    ] {
        for item in array(field) {
            let Some(m) = item.as_object() else {
                out.dropped
                    .push(format!("an entry of {field} is not a structure"));
                continue;
            };
            let path = text(m, "path");
            let path_hash = unity_path_crc32(&path);
            let keys = legacy_keys(m);

            let mut times = Vec::with_capacity(keys.len());
            let mut values = Vec::new();
            let mut prev_q = [0.0f32, 0.0, 0.0, 1.0];
            for km in keys {
                let t = number(km, "time");
                let Some(val_map) = km.get("value").and_then(UnityValue::as_object) else {
                    continue;
                };
                max_time = max_time.max(t);
                times.push(t);
                let [x, y, z] = ["x", "y", "z"].map(|axis| number(val_map, axis));
                if property == TrackProperty::Rotation {
                    let w = val_map.get("w").and_then(UnityValue::as_f64).unwrap_or(1.0) as f32;
                    let mut q = normalize_quat([x, y, z, w]);
                    if dot4(prev_q, q) < 0.0 {
                        q = [-q[0], -q[1], -q[2], -q[3]];
                    }
                    prev_q = q;
                    values.extend_from_slice(&q);
                } else {
                    values.extend_from_slice(&[x, y, z]);
                }
            }

            if times.is_empty() {
                out.dropped.push(format!("a curve of {field} has no keys"));
                continue;
            }
            out.tracks.push(DecodedAnimationTrack {
                path_hash,
                path_name: (!path.is_empty()).then_some(path),
                property,
                times,
                values,
            });
        }
    }

    for item in array("m_FloatCurves") {
        let Some(m) = item.as_object() else {
            out.dropped
                .push("an entry of m_FloatCurves is not a structure".to_owned());
            continue;
        };
        let keys: Vec<[f32; 4]> = legacy_keys(m)
            .into_iter()
            .map(|k| ["time", "value", "inSlope", "outSlope"].map(|field| number(k, field)))
            .collect();
        let Some(&[end, ..]) = keys.last() else {
            out.dropped
                .push("a curve of m_FloatCurves has no keys".to_owned());
            continue;
        };
        max_time = max_time.max(end);
        out.truncated |= exceeds_sample_limit(end, sample_rate) && keys.len() > 1;
        let times = build_sample_times(end, sample_rate, keys.len() == 1);
        let values: Vec<f32> = times.iter().map(|&t| hermite(&keys, t)).collect();
        if values.iter().any(|v| !v.is_finite()) {
            out.dropped
                .push("a curve of m_FloatCurves has values that are not finite".to_owned());
            continue;
        }
        out.curves.push(ClipCurve {
            times,
            values,
            ..legacy_curve_target(m)
        });
    }

    for item in array("m_PPtrCurves") {
        let Some(m) = item.as_object() else {
            out.dropped
                .push("an entry of m_PPtrCurves is not a structure".to_owned());
            continue;
        };
        let keys = m.get("curve").and_then(UnityValue::as_array);
        let mut curve = legacy_curve_target(m);
        for key in keys.into_iter().flatten().filter_map(UnityValue::as_object) {
            let t = number(key, "time");
            max_time = max_time.max(t);
            curve.times.push(t);
            curve.values.push(curve.objects.len() as f32);
            curve
                .objects
                .push(object_ref(key.get("value")).unwrap_or_default());
        }
        if curve.times.is_empty() {
            out.dropped
                .push("a curve of m_PPtrCurves has no keys".to_owned());
            continue;
        }
        out.curves.push(curve);
    }

    for (field, reason) in [
        (
            "m_EulerCurves",
            "a legacy Euler rotation curve is not decoded",
        ),
        (
            "m_CompressedRotationCurves",
            "a compressed legacy rotation curve is not decoded",
        ),
    ] {
        let lost = array(field).iter().map(|_| reason.to_owned());
        out.dropped.extend(lost);
    }

    (out, max_time)
}

fn sanitize_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

fn dot4(a: [f32; 4], b: [f32; 4]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

fn normalize_quat(q: [f32; 4]) -> [f32; 4] {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if len > 1e-6 {
        [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

/// Converts Unity `genericBindings` `attribute == 4` (`localEulerAnglesRaw` / FBX `XYZ`
/// extrinsic `R_z * R_y * R_x`) Euler angles (radians) into a left-handed unit quaternion.
fn euler_xyz_extrinsic_to_quat(rx: f32, ry: f32, rz: f32) -> [f32; 4] {
    let (sx, cx) = (rx * 0.5).sin_cos();
    let (sy, cy) = (ry * 0.5).sin_cos();
    let (sz, cz) = (rz * 0.5).sin_cos();
    normalize_quat([
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    ])
}

/// Extracts Euler Z angle (in degrees) from a unit quaternion `[x, y, z, w]`.
fn quat_to_z_deg(q: [f32; 4]) -> f32 {
    let siny_cosp = 2.0 * (q[3] * q[2] + q[0] * q[1]);
    let cosy_cosp = 1.0 - 2.0 * (q[1] * q[1] + q[2] * q[2]);
    siny_cosp.atan2(cosy_cosp).to_degrees()
}

/// Maps a Unity `GenericBinding` `(type_id, attribute)` hash to UI animation channels + scalar offsets.
fn ui_channels_for_binding(type_id: i32, attribute: i32) -> &'static [(usize, UiAnimChannel)] {
    // Verified CRC32 property hashes in Unity 2019-2022 GenericBinding constants.
    const CRC_ANCHORED_POS_X: i32 = 1460864421;
    const CRC_ANCHORED_POS_Y: i32 = 538195251;
    const CRC_SIZE_DELTA_X: i32 = 1967290853;
    const CRC_SIZE_DELTA_Y: i32 = 38095219;
    const CRC_LOCAL_POS_X: i32 = -1757729409_i32; // 2537237887u32 as i32
    const CRC_LOCAL_POS_Y: i32 = -532931095_i32; // 3762036201u32 as i32
    const CRC_COLOR_A: i32 = 304273561;
    const CRC_CANVAS_ALPHA: i32 = 1574349066;
    const CRC_IS_ACTIVE: i32 = 2086281974_u32 as i32;

    match (type_id, attribute) {
        (4, 3) => &[(0, UiAnimChannel::LocalScaleX), (1, UiAnimChannel::LocalScaleY)],
        (4, 4) => &[(2, UiAnimChannel::LocalEulerZDeg)],
        (224, CRC_ANCHORED_POS_X) | (224, CRC_LOCAL_POS_X) => &[(0, UiAnimChannel::AnchoredPosX)],
        (224, CRC_ANCHORED_POS_Y) | (224, CRC_LOCAL_POS_Y) => &[(0, UiAnimChannel::AnchoredPosY)],
        (224, CRC_SIZE_DELTA_X) => &[(0, UiAnimChannel::SizeDeltaX)],
        (224, CRC_SIZE_DELTA_Y) => &[(0, UiAnimChannel::SizeDeltaY)],
        (114 | 225, CRC_COLOR_A) | (225 | 114, CRC_CANVAS_ALPHA) => &[(0, UiAnimChannel::ColorAlpha)],
        (1, CRC_IS_ACTIVE) => &[(0, UiAnimChannel::Active)],
        _ => &[],
    }
}

/// Decodes a Unity `AnimationClip` (`class_id == 74`) into sampled uGUI animation tracks.
pub fn decode_ui_animation_clip(obj: &UnityObject) -> CodecResult<DecodedUiAnimationClip> {
    let props = obj.class.properties();
    let name = props
        .get("m_Name")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .filter(|s| !s.is_empty())
        .or_else(|| obj.name())
        .unwrap_or_else(|| "AnimationClip".to_owned());

    let sample_rate = props
        .get("m_SampleRate")
        .and_then(UnityValue::as_f64)
        .unwrap_or(60.0)
        .max(1.0) as f32;
    let wrap_mode = props
        .get("m_WrapMode")
        .and_then(extract_i32_field)
        .unwrap_or(0);
    let loop_time = read_loop_time(obj).unwrap_or(false);

    let mut tracks = Vec::new();
    let mut duration_secs = 0.0f32;

    if let (Some(mc), Some(bindings_obj)) = (
        props.get("m_MuscleClip").and_then(UnityValue::as_object),
        props.get("m_ClipBindingConstant").and_then(UnityValue::as_object),
    ) {
        let start_time = mc.get("m_StartTime").and_then(UnityValue::as_f64).unwrap_or(0.0) as f32;
        let stop_time = mc.get("m_StopTime").and_then(UnityValue::as_f64).unwrap_or(0.0) as f32;
        duration_secs = (stop_time - start_time).max(0.0);

        if let Some(clip_data) = mc
            .get("m_Clip")
            .and_then(UnityValue::as_object)
            .and_then(|c| c.get("data"))
            .and_then(UnityValue::as_object)
        {
            let streamed = parse_streamed_clip(clip_data.get("m_StreamedClip"));
            let dense = parse_dense_clip(clip_data.get("m_DenseClip"));
            let constants = parse_constant_clip(clip_data.get("m_ConstantClip"));
            let mut scalars: Vec<ScalarCurve> =
                Vec::with_capacity(streamed.curve_count + dense.curve_count + constants.len());
            scalars.extend(streamed.curves);
            scalars.extend(dense.curves);
            for v in constants {
                scalars.push(ScalarCurve::Constant(v));
            }

            if let Some(arr) = bindings_obj.get("genericBindings").and_then(UnityValue::as_array) {
                let mut cursor = 0usize;
                for b in arr {
                    let Some(m) = b.as_object() else {
                        continue;
                    };
                    let type_id = m.get("typeID").and_then(extract_i32_field).unwrap_or(0);
                    let attribute = m.get("attribute").and_then(extract_i32_field).unwrap_or(0);
                    let is_pptr = m.get("isPPtrCurve").and_then(extract_i32_field).unwrap_or(0) != 0;
                    let path_hash = m.get("path").and_then(UnityValue::as_i64).unwrap_or(0) as u32;
                    let width = binding_width(type_id, attribute);
                    if is_pptr || cursor + width > scalars.len() {
                        cursor += width;
                        continue;
                    }
                    let slice = &scalars[cursor..cursor + width];
                    cursor += width;

                    if type_id == 4 && attribute == 2 && width == 4 {
                        let all_const = slice.iter().all(ScalarCurve::is_constant);
                        let times = build_sample_times(duration_secs, sample_rate, all_const);
                        let values = times
                            .iter()
                            .map(|&t| {
                                quat_to_z_deg(normalize_quat([
                                    sanitize_f32(slice[0].eval(t), 0.0),
                                    sanitize_f32(slice[1].eval(t), 0.0),
                                    sanitize_f32(slice[2].eval(t), 0.0),
                                    sanitize_f32(slice[3].eval(t), 1.0),
                                ]))
                            })
                            .collect();
                        tracks.push(DecodedUiAnimTrack {
                            path_hash,
                            path_name: None,
                            channel: UiAnimChannel::LocalEulerZDeg,
                            times,
                            values,
                        });
                        continue;
                    }

                    for &(slot, channel) in ui_channels_for_binding(type_id, attribute) {
                        if let Some(curve) = slice.get(slot) {
                            let all_const = curve.is_constant();
                            let times = build_sample_times(duration_secs, sample_rate, all_const);
                            let default_v = match channel {
                                UiAnimChannel::LocalScaleX | UiAnimChannel::LocalScaleY | UiAnimChannel::ColorAlpha | UiAnimChannel::Active => 1.0,
                                _ => 0.0,
                            };
                            let values = times
                                .iter()
                                .map(|&t| sanitize_f32(curve.eval(t), default_v))
                                .collect();
                            tracks.push(DecodedUiAnimTrack {
                                path_hash,
                                path_name: None,
                                channel,
                                times,
                                values,
                            });
                        }
                    }
                }
            }
        }
    }

    Ok(DecodedUiAnimationClip {
        name,
        duration_secs,
        sample_rate,
        wrap_mode,
        loop_time,
        tracks,
        events: parse_events(props),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use unity_asset_binary::asset::types::ObjectInfo;
    use unity_asset_core::UnityClass;

    #[test]
    fn samples_constant_dense_and_streamed_curves() {
        let c = ScalarCurve::Constant(2.5);
        assert_eq!(c.eval(0.5), 2.5);

        let d = ScalarCurve::Dense {
            begin_time: 0.0,
            sample_rate: 10.0,
            samples: vec![0.0, 10.0],
        };
        assert!((d.eval(0.05) - 5.0).abs() < 1e-4);

        let s = ScalarCurve::Streamed(vec![
            StreamedKey {
                time: -3e38,
                coeff: [0.0, 0.0, 0.0, 1.0],
            },
            StreamedKey {
                time: 0.0,
                coeff: [0.0, 0.0, 2.0, 1.0],
            },
        ]);
        assert!((s.eval(0.5) - 2.0).abs() < 1e-5);
    }

    fn clip_object(legacy: bool, loop_time: Option<UnityValue>) -> UnityObject {
        let mut muscle = UnityClass::new(0, "ClipMuscleConstant".into(), "0".into());
        muscle.set("m_StopTime".into(), UnityValue::Float(1.0));
        if let Some(value) = loop_time {
            muscle.set("m_LoopTime".into(), value);
        }
        let mut clip = UnityClass::new(74, "AnimationClip".into(), "1".into());
        clip.set("m_Name".into(), UnityValue::String("clip".into()));
        clip.set("m_Legacy".into(), UnityValue::Bool(legacy));
        clip.set("m_WrapMode".into(), UnityValue::Integer(0));
        clip.set(
            "m_MuscleClip".into(),
            UnityValue::Object(muscle.properties().clone()),
        );
        UnityObject::from_info_and_class(ObjectInfo::new(1, 0, 0, 74, 0), clip)
    }

    #[test]
    fn both_decoders_read_loop_time_and_leave_wrap_mode() {
        for (value, expected) in [
            (UnityValue::Bool(true), true),
            (UnityValue::Bool(false), false),
            (UnityValue::Integer(1), true),
        ] {
            let object = clip_object(false, Some(value));
            let clip = decode_animation_clip(&object).expect("clip");
            let ui = decode_ui_animation_clip(&object).expect("UI clip");
            assert_eq!((clip.loop_time, clip.wrap_mode), (expected, 0));
            assert_eq!((ui.loop_time, ui.wrap_mode), (expected, 0));
            assert!(loop_time_loss(&object).is_none());
        }
    }

    fn value(json: serde_json::Value) -> UnityValue {
        match json {
            serde_json::Value::Null => UnityValue::Null,
            serde_json::Value::Bool(b) => UnityValue::Bool(b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(n) => UnityValue::Integer(n),
                None => UnityValue::Float(n.as_f64().unwrap()),
            },
            serde_json::Value::String(s) => UnityValue::String(s),
            serde_json::Value::Array(a) => UnityValue::Array(a.into_iter().map(value).collect()),
            serde_json::Value::Object(o) => {
                UnityValue::Object(o.into_iter().map(|(k, v)| (k, value(v))).collect())
            }
        }
    }

    /// A Mecanim clip of one second whose curves are constants.
    fn muscle_clip(bindings: serde_json::Value, constants: &[f32]) -> UnityObject {
        let fields = serde_json::json!({
            "m_Name": "clip",
            "m_MuscleClip": {
                "m_StartTime": 0.0,
                "m_StopTime": 1.0,
                "m_LoopTime": true,
                "m_Clip": {"data": {"m_ConstantClip": {"data": constants}}},
            },
            "m_ClipBindingConstant": {
                "genericBindings": bindings,
                "pptrCurveMapping": [{"m_FileID": 0, "m_PathID": 7}],
            },
            "m_Events": [{
                "time": 0.5,
                "functionName": "PlaySound",
                "data": "grass",
                "floatParameter": 1.5,
                "intParameter": 42,
                "objectReferenceParameter": {"m_FileID": 0, "m_PathID": 9},
            }],
        });
        let mut clip = UnityClass::new(74, "AnimationClip".into(), "1".into());
        let UnityValue::Object(fields) = value(fields) else {
            unreachable!()
        };
        for (key, value) in fields {
            clip.set(key, value);
        }
        UnityObject::from_info_and_class(ObjectInfo::new(1, 0, 0, 74, 0), clip)
    }

    fn binding(type_id: i32, attribute: u32, custom_type: u8) -> serde_json::Value {
        serde_json::json!({"typeID": type_id, "attribute": attribute, "customType": custom_type,
                           "isPPtrCurve": 0, "path": unity_path_crc32("Bone")})
    }

    #[test]
    fn an_is_active_curve_and_a_blend_shape_curve_are_kept() {
        let active = unity_path_crc32("m_IsActive");
        let shape = unity_path_crc32("smile");
        let clip = muscle_clip(
            serde_json::json!([binding(1, active, 0), binding(137, shape, 20)]),
            &[1.0, 75.0],
        );
        let clip = decode_animation_clip(&clip).unwrap();
        assert!(clip.tracks.is_empty() && clip.dropped.is_empty());
        assert_eq!((clip.binding_count, clip.curves.len()), (2, 2));
        let found: Vec<_> = clip
            .curves
            .iter()
            .map(|c| {
                (
                    c.component.as_str(),
                    c.attribute,
                    c.custom_type,
                    c.values.clone(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("GameObject", active, 0, vec![1.0]),
                ("SkinnedMeshRenderer", shape, 20, vec![75.0]),
            ]
        );
        // Without the files around it, a clip names no path and no property.
        assert!(
            clip.curves
                .iter()
                .all(|c| c.path.is_none() && c.property.is_none())
        );
    }

    #[test]
    fn a_curve_of_objects_and_a_curve_without_data_are_told_apart() {
        let mut sprite = binding(212, 1, 23);
        sprite["isPPtrCurve"] = 1.into();
        let lost = binding(1, unity_path_crc32("m_IsActive"), 0);
        let clip = decode_animation_clip(&muscle_clip(serde_json::json!([sprite, lost]), &[0.0]));
        let clip = clip.unwrap();
        assert_eq!(
            (clip.binding_count, clip.curves.len(), clip.dropped.len()),
            (2, 1, 1)
        );
        assert_eq!(clip.curves[0].values, [0.0]);
        assert_eq!(clip.curves[0].objects[0].path_id, 7);
    }

    #[test]
    fn the_loop_flag_and_every_event_argument_are_read() {
        let object = muscle_clip(serde_json::json!([]), &[0.0]);
        let clip = decode_animation_clip(&object).unwrap();
        assert!(clip.loop_time);
        assert_eq!(
            (clip.start_time, clip.stop_time, clip.duration_secs),
            (0.0, 1.0, 1.0)
        );
        let event = &clip.events[0];
        assert_eq!(
            (event.time, event.function.as_str(), event.string.as_str()),
            (0.5, "PlaySound", "grass")
        );
        assert_eq!((event.float, event.int), (1.5, 42));
        assert_eq!(event.object.as_ref().map(|o| o.path_id), Some(9));
        assert_eq!(
            decode_ui_animation_clip(&object).unwrap().events,
            clip.events
        );

        // The document form is read back, and so is the tuple of older documents.
        let text = serde_json::to_string(&clip.events).unwrap();
        let read: Vec<AnimationClipEvent> = serde_json::from_str(&text).unwrap();
        assert_eq!(read, clip.events);
        let old: Vec<AnimationClipEvent> = serde_json::from_str(r#"[[0.5, "Step"]]"#).unwrap();
        assert_eq!(old, [AnimationClipEvent::from((0.5, "Step"))]);
    }

    #[test]
    fn a_long_clip_is_not_cut_to_2000_keys() {
        assert_eq!(build_sample_times(100.0, 30.0, false).len(), 3001);
        assert!(!exceeds_sample_limit(100.0, 30.0));
        assert!(exceeds_sample_limit(2000.0, 30.0));
        assert_eq!(
            build_sample_times(2000.0, 30.0, false).len(),
            MAX_SAMPLES + 1
        );
    }

    #[test]
    fn a_missing_loop_time_is_a_loss_unless_the_clip_is_legacy() {
        let object = clip_object(false, None);
        assert!(!decode_ui_animation_clip(&object).expect("UI clip").loop_time);
        assert!(loop_time_loss(&object).is_some_and(|reason| reason.starts_with("decode: ")));
        assert!(loop_time_loss(&clip_object(true, None)).is_none());
    }

    #[test]
    fn crc32_matches_known_standard_vector_and_ui_attributes() {
        assert_eq!(unity_path_crc32("123456789"), 0xCBF4_3926);
        assert_eq!(unity_path_crc32("m_AnchoredPosition.x"), 1460864421);
        assert_eq!(unity_path_crc32("m_AnchoredPosition.y"), 538195251);
        assert_eq!(unity_path_crc32("m_Color.a"), 304273561);
        assert_eq!(unity_path_crc32("m_SizeDelta.x"), 1967290853);
        assert_eq!(unity_path_crc32("m_SizeDelta.y"), 38095219);
        assert_eq!(unity_path_crc32("m_Alpha"), 1574349066);
        assert_eq!(unity_path_crc32("m_LocalPosition.x"), 2537237887);
        assert_eq!(unity_path_crc32("m_LocalPosition.y"), 3762036201);
        assert_eq!(unity_path_crc32("m_IsActive"), 2086281974);
    }

    #[test]
    fn attribute_4_raw_euler_matches_bip001_spine_fbx_xyz_extrinsic_rest_pose() {
        let q_lh = euler_xyz_extrinsic_to_quat(
            (-45.0083_f32).to_radians(),
            90.0_f32.to_radians(),
            45.0083_f32.to_radians(),
        );
        // Right-handed glTF conversion `[x, -y, -z, w]` must align with `Bip001 Spine` rest
        // quaternion `[-0.5, -0.5, -0.5, 0.5]` (up to double-cover sign), NOT a 90-deg twist.
        let q_rh = [q_lh[0], -q_lh[1], -q_lh[2], q_lh[3]];
        let rest = [-0.5_f32, -0.5, -0.5, 0.5];
        let dot = dot4(q_rh, rest).abs();
        assert!(
            dot > 0.9999,
            "expected Spine raw Euler to match rest pose (dot={dot}, q_rh={q_rh:?})"
        );
    }
}
