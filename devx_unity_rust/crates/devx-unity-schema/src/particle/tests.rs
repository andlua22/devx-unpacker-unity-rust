use super::*;
use serde_json::json;

fn key(time: f32, value: f32, in_slope: Value, out_slope: Value) -> Value {
    json!({"time": time, "value": value, "inSlope": in_slope, "outSlope": out_slope,
        "weightedMode": 0, "inWeight": 0.333_333_34, "outWeight": 0.333_333_34})
}

fn curve(keys: Vec<Value>) -> Value {
    json!({"m_Curve": keys, "m_PreInfinity": 2, "m_PostInfinity": 2})
}

fn min_max(state: i32, scalar: f32, min_scalar: f32, max: Vec<Value>, min: Vec<Value>) -> Value {
    json!({"minMaxState": state, "scalar": scalar, "minScalar": min_scalar,
        "maxCurve": curve(max), "minCurve": curve(min)})
}

fn constant(value: f32) -> Value {
    min_max(0, value, value, vec![], vec![])
}

fn white_to_clear_red() -> Value {
    let mut gradient = serde_json::Map::new();
    for i in 0..8 {
        gradient.insert(format!("key{i}"), json!({"r": 0, "g": 0, "b": 0, "a": 0}));
        gradient.insert(format!("ctime{i}"), 0.into());
        gradient.insert(format!("atime{i}"), 0.into());
    }
    gradient.insert("key0".into(), json!({"r": 1, "g": 1, "b": 1, "a": 1}));
    gradient.insert("key1".into(), json!({"r": 1, "g": 0, "b": 0, "a": 0}));
    gradient.insert("ctime1".into(), 65535.into());
    // The alpha keys have times of their own: 0.6 of the way.
    gradient.insert("atime1".into(), 39321.into());
    gradient.insert("m_Mode".into(), 0.into());
    gradient.insert("m_NumColorKeys".into(), 2.into());
    gradient.insert("m_NumAlphaKeys".into(), 2.into());
    gradient.into()
}

fn color(state: i32) -> Value {
    json!({"minMaxState": state, "minColor": {"r": 0, "g": 0, "b": 0, "a": 1},
        "maxColor": {"r": 1, "g": 0.5, "b": 0.25, "a": 1},
        "minGradient": white_to_clear_red(), "maxGradient": white_to_clear_red()})
}

fn system() -> Value {
    let ramp = || vec![key(0.0, 0.0, json!(1), json!(1)), key(1.0, 1.0, json!(1), json!(1))];
    let flat = |value| vec![key(0.0, value, json!(0), json!(0))];
    let steps = vec![
        key(0.0, 2.0, json!("inf"), json!("inf")),
        key(0.5, 4.0, json!("inf"), json!("inf")),
    ];
    json!({
        "lengthInSec": 2, "looping": true, "prewarm": false, "playOnAwake": true,
        "simulationSpeed": 1, "moveWithTransform": 1, "scalingMode": 1,
        "useUnscaledTime": false, "stopAction": 0, "autoRandomSeed": false, "randomSeed": -1,
        "startDelay": constant(0.0),
        "InitialModule": {
            "startLifetime": min_max(3, 3.0, 1.0, vec![], vec![]),
            "startSpeed": min_max(1, 10.0, 10.0, ramp(), vec![]),
            "startSize": min_max(2, 2.0, 2.0, ramp(), flat(0.5)),
            "startRotation": constant(0.5),
            "size3D": false, "rotation3D": false, "randomizeRotationDirection": 0,
            "startColor": color(2), "gravityModifier": constant(0.0), "maxNumParticles": 50,
        },
        "EmissionModule": {"enabled": true, "rateOverTime": min_max(1, 4.0, 4.0, steps, vec![]),
            "rateOverDistance": constant(0.0), "m_Bursts": [
                {"time": 0.25, "countCurve": min_max(3, 8.0, 3.0, vec![], vec![]),
                    "cycleCount": 0, "repeatInterval": 0.5, "probability": 0.75},
                {"time": 1, "countCurve": constant(5.0), "cycleCount": 2,
                    "repeatInterval": 0.01, "probability": 1},
            ]},
        "ColorModule": {"enabled": true, "gradient": color(1)},
        "ShapeModule": {"enabled": false},
        "CollisionModule": {"enabled": true},
        "SubModule": {"enabled": true, "subEmitters": [
            {"emitter": {"m_FileID": 0, "m_PathID": 0}, "type": 0, "properties": 0,
                "emitProbability": 1},
            {"emitter": {"m_FileID": 0, "m_PathID": 7}, "type": 2, "properties": 0,
                "emitProbability": 0.5},
        ]},
    })
}

fn resolve(_: &'static str, pptr: &Value) -> Option<ObjectId> {
    Some(ObjectId::new("a", pptr["m_PathID"].as_i64()?))
}

#[test]
fn curves_gradients_and_bursts_are_read_whole() {
    let (data, problems) = ParticleSystemData::read(&system(), &mut resolve).unwrap();
    assert_eq!(problems, Vec::<String>::new());
    assert_eq!(data.duration, 2.0);
    assert_eq!(data.simulation_space, 1);
    assert_eq!(data.random_seed, u32::MAX);
    assert_eq!(data.max_particles, 50);
    assert!(data.shape.is_none() && data.velocity.is_none());
    assert_eq!(data.untyped_modules, ["collision"]);

    assert_eq!(
        data.start_lifetime,
        MinMaxCurve::TwoConstants { min: 1.0, max: 3.0 }
    );
    assert_eq!(data.start_lifetime.evaluate(0.0, 0.5), 2.0);
    // The ramp with slopes of 1 is a straight line.
    assert!((data.start_speed.evaluate(0.3, 0.0) - 3.0).abs() < 1e-5);
    // Two curves: 2 * between 0.5 and the ramp at 0.75.
    assert!((data.start_size.x.evaluate(0.75, 0.5) - 1.25).abs() < 1e-5);

    let emission = data.emission.unwrap();
    assert_eq!(emission.rate_over_time.evaluate(0.49, 0.0), 8.0);
    assert_eq!(emission.rate_over_time.evaluate(0.5, 0.0), 16.0);
    assert_eq!(emission.bursts.len(), 2);
    assert_eq!(
        emission.bursts[0],
        Burst {
            time: 0.25,
            count: MinMaxCurve::TwoConstants { min: 3.0, max: 8.0 },
            cycles: 0,
            interval: 0.5,
            probability: 0.75,
        }
    );
    assert_eq!(emission.bursts[1].cycles, 2);

    let fade = data.color_over_lifetime.unwrap();
    let [r, g, b, a] = fade.evaluate(0.5, 0.0);
    assert_eq!([r, g, b], [1.0, 0.5, 0.5]);
    assert!((a - 1.0 / 6.0).abs() < 1e-5, "{a}");
    let MinMaxGradient::Gradient { max } = fade else {
        panic!("{fade:?}");
    };
    assert_eq!(max.color_keys[1].time, 1.0);
    assert_eq!(max.alpha_keys[1].time, 0.6);
    assert_eq!(data.start_color.evaluate(0.0, 0.0), [0.0, 0.0, 0.0, 1.0]);

    assert_eq!(data.sub_emitters.len(), 1);
    assert_eq!(data.sub_emitters[0].emitter, ObjectId::new("a", 7));
}

#[test]
fn an_infinite_tangent_survives_json() {
    let (data, _) = ParticleSystemData::read(&system(), &mut resolve).unwrap();
    let text = serde_json::to_string(&data).unwrap();
    assert!(text.contains("\"in_slope\":\"inf\""), "{text}");
    assert_eq!(serde_json::from_str::<ParticleSystemData>(&text).unwrap(), data);
}

#[test]
fn what_cannot_be_read_is_named() {
    let mut fields = system();
    fields["InitialModule"]
        .as_object_mut()
        .unwrap()
        .remove("startSpeed");
    fields["EmissionModule"]["rateOverTime"]["minMaxState"] = 9.into();
    let (_, problems) = ParticleSystemData::read(&fields, &mut resolve).unwrap();
    assert_eq!(
        problems,
        [
            "no readable InitialModule.startSpeed",
            "EmissionModule.rateOverTime has the unknown mode 9"
        ]
    );
    assert!(ParticleSystemData::read(&json!({}), &mut resolve).is_err());
    assert!(ParticleRendererData::read(&json!({"m_RenderMode": 9}), &mut resolve).is_err());
}

#[test]
fn a_weighted_tangent_bends_the_curve() {
    let mut a = Keyframe {
        time: 0.0,
        value: 0.0,
        in_slope: 0.0,
        out_slope: 0.0,
        weighted_mode: 0,
        in_weight: 1.0 / 3.0,
        out_weight: 1.0 / 3.0,
    };
    let b = Keyframe {
        time: 1.0,
        value: 1.0,
        ..a
    };
    let smooth = Curve {
        keys: vec![a, b],
        ..Curve::default()
    };
    assert!((smooth.evaluate(0.25) - 0.156_25).abs() < 1e-5);
    a.weighted_mode = 2;
    a.out_weight = 0.9;
    let held = Curve {
        keys: vec![a, b],
        ..Curve::default()
    };
    assert!(held.evaluate(0.25) < 0.1);
    assert!((held.evaluate(1.0) - 1.0).abs() < 1e-6);
}
