//! `project_settings.json` of synthetic global managers.
use super::FILE_NAME;
use crate::bevy_export::{BevyExportOptions, BevyExportReport, export_bevy_project};
use crate::runtime_scene::tests::{encoded, raw_assets_file};
use devx_unity_io::{ContainerKind, UnityWorkspaceData, vfs::ingest_bytes};
use devx_unity_schema::{Loss, ObjectId, settings::*};
use rabex::objects::ClassId;
use serde_json::{Value, json};
use std::{fs, path::Path};

const SOURCE: &str = "game/bin/Data/globalgamemanagers";

fn to(id: i64) -> Value {
    json!({"m_PathID": id})
}

#[derive(Clone, Copy)]
enum Item {
    Int(i32),
    Float(f32),
    Flag(bool),
    Pointer(i64),
    Count(i32),
}

/// The fields of a Universal pipeline asset of version 9, in the order a player stores them.
fn universal_values(version: i32) -> Vec<Item> {
    use Item::{Count as N, Flag as B, Float as F, Int as I, Pointer as P};
    [
        // Versions, renderer type, renderer data and list, default renderer.
        &[I(version), I(9), I(1), P(0), N(2), P(61), P(62), I(1)][..],
        // Depth, opaque, downsampling, terrain holes, store actions, HDR, MSAA, scale.
        &[
            B(false),
            B(true),
            I(1),
            B(false),
            I(0),
            B(true),
            I(4),
            F(0.75),
        ],
        // Upscaling and FSR.
        &[I(0), B(false), F(0.92)],
        // Main light, additional lights and their shadow tiers, probes.
        &[
            I(1),
            B(true),
            I(2048),
            I(1),
            I(4),
            B(false),
            I(512),
            I(128),
            I(256),
            I(513),
        ],
        &[B(false), B(true)],
        // Shadows: distance, cascades and their splits, border, biases, softness.
        &[
            F(80.0),
            I(3),
            F(0.25),
            F(0.1),
            F(0.3),
            F(0.067),
            F(0.2),
            F(0.467),
        ],
        &[F(0.1), F(1.0), F(0.5), B(true), B(false), I(64)],
        // Cookies, batching, light layers.
        &[I(2048), I(3), B(true), B(false), B(true), B(false)],
        // Debug level to the obsolete cascade option.
        &[
            I(0),
            B(true),
            I(0),
            I(32),
            B(false),
            I(1),
            B(false),
            I(256),
            I(0),
            I(256),
        ],
        &[I(0), I(0), I(2)],
    ]
    .concat()
}

fn pointer(bytes: &mut Vec<u8>, path_id: i64) {
    bytes.extend(0_i32.to_le_bytes());
    bytes.extend(path_id.to_le_bytes());
}

fn behaviour(script: i64, name: &str, values: &[Item]) -> Vec<u8> {
    let mut bytes = Vec::new();
    pointer(&mut bytes, 0);
    bytes.extend([1, 0, 0, 0]);
    pointer(&mut bytes, script);
    bytes.extend((name.len() as i32).to_le_bytes());
    bytes.extend(name.as_bytes());
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    for value in values {
        match *value {
            Item::Int(n) | Item::Count(n) => bytes.extend(n.to_le_bytes()),
            Item::Float(f) => bytes.extend(f.to_le_bytes()),
            Item::Flag(b) => bytes.extend([u8::from(b), 0, 0, 0]),
            Item::Pointer(id) => pointer(&mut bytes, id),
        }
    }
    bytes
}

fn level(name: &str, lod_bias: f32, distance: f32, pipeline: i64) -> Value {
    json!({"name": name, "lodBias": lod_bias, "shadowDistance": distance, "shadows": 2,
        "shadowCascades": 4, "pixelLightCount": 3, "antiAliasing": 2, "vSyncCount": 1,
        "maximumLODLevel": 1, "softParticles": true, "customRenderPipeline": to(pipeline)})
}

fn layers() -> Vec<String> {
    let mut layers = vec![String::new(); 32];
    (layers[0], layers[8]) = ("Default".into(), "Bullet".into());
    layers
}

/// Every layer collides with every other one, but 0 and 8.
fn matrix() -> Vec<u32> {
    let mut rows = vec![u32::MAX; 32];
    (rows[0], rows[8]) = (!(1 << 8), !1);
    rows
}

/// The managers, with the pipeline asset 20 whose script is 21.
fn managers(asset: Vec<u8>) -> Vec<(ClassId, i64, Vec<u8>)> {
    let typed = |class, id, value: Value| (class, id, encoded(class, &value));
    vec![
        typed(
            ClassId::TagManager,
            1,
            json!({"tags": ["Water", "Door"], "layers": layers(), "m_SortingLayers": [
                {"name": "Default", "uniqueID": 0}, {"name": "Front", "uniqueID": 3_000_000_000_u32},
            ]}),
        ),
        typed(
            ClassId::PhysicsManager,
            2,
            json!({"m_Gravity": {"x": 0.0, "y": -9.5, "z": 0.0}, "m_BounceThreshold": 2.0,
                "m_LayerCollisionMatrix": matrix()}),
        ),
        typed(
            ClassId::TimeManager,
            3,
            json!({"Fixed Timestep": 0.02, "Maximum Allowed Timestep": 0.1, "m_TimeScale": 1.0,
                "Maximum Particle Timestep": 0.03}),
        ),
        typed(
            ClassId::QualitySettings,
            4,
            json!({"m_CurrentQuality": 1, "m_QualitySettings": [
                level("Low", 0.5, 20.0, 0), level("High", 1.5, 100.0, 20),
            ]}),
        ),
        typed(
            ClassId::GraphicsSettings,
            5,
            json!({"m_CustomRenderPipeline": to(20)}),
        ),
        (ClassId::MonoBehaviour, 20, asset),
        typed(
            ClassId::MonoScript,
            21,
            json!({"m_Name": "UniversalRenderPipelineAsset",
                "m_ClassName": "UniversalRenderPipelineAsset"}),
        ),
    ]
}

fn workspace(source: &str, objects: Vec<(ClassId, i64, Vec<u8>)>) -> UnityWorkspaceData {
    let mut workspace = UnityWorkspaceData::new("game".into());
    let kind = ContainerKind::SerializedFile;
    ingest_bytes(source, raw_assets_file(objects), kind, &mut workspace).unwrap();
    workspace.finalize_indices();
    workspace
}

fn export(workspace: &mut UnityWorkspaceData, out: &Path) -> BevyExportReport {
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    export_bevy_project(workspace, out, &options).unwrap()
}

fn read(out: &Path) -> ProjectSettings {
    serde_json::from_slice(&fs::read(out.join("assets").join(FILE_NAME)).unwrap()).unwrap()
}

fn good_asset() -> Vec<u8> {
    behaviour(21, "Urp", &universal_values(9))
}

#[test]
fn the_managers_become_project_settings() {
    let mut workspace = workspace(SOURCE, managers(good_asset()));
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    assert!(report.losses.is_empty(), "{:?}", report.losses);
    let settings = read(tmp.path());
    let id = |path_id| ObjectId::new(SOURCE, path_id);
    assert_eq!(settings.sources["TagManager"], id(1));
    assert_eq!(settings.sources.len(), 5);
    assert_eq!(settings.tags, ["Water", "Door"]);
    assert_eq!(settings.layers, layers());
    let front = SortingLayer {
        name: "Front".into(),
        unique_id: 3_000_000_000,
    };
    assert_eq!(settings.sorting_layers[1], front);

    let physics = settings.physics.unwrap();
    assert_eq!(physics.gravity, Some([0.0, -9.5, 0.0]));
    assert_eq!(physics.layer_collision_matrix, matrix());
    assert_eq!(physics.collides(0, 8), Some(false));
    assert_eq!(physics.collides(8, 8), Some(true));
    assert_eq!(physics.collides(8, 32), None);
    assert_eq!(physics.fields["m_BounceThreshold"], 2.0);
    let time = settings.time.unwrap();
    assert_eq!(time.fixed_timestep, Some(0.02));
    assert_eq!(time.maximum_particle_timestep, Some(0.03));

    let quality = settings.quality.unwrap();
    assert_eq!(quality.current_level, Some(1));
    let [low, high] = quality.levels.as_slice() else {
        panic!("{:?}", quality.levels);
    };
    assert_eq!((low.name.as_str(), low.lod_bias), ("Low", Some(0.5)));
    assert_eq!(
        (low.shadow_distance, low.render_pipeline.clone()),
        (Some(20.0), None)
    );
    assert_eq!(
        (high.lod_bias, high.shadow_distance),
        (Some(1.5), Some(100.0))
    );
    assert_eq!((high.shadows, high.maximum_lod_level), (Some(2), Some(1)));
    assert_eq!(high.render_pipeline, Some(id(20)));
    assert_eq!(high.fields["softParticles"], true);

    assert_eq!(settings.render_pipeline, Some(id(20)));
    let [asset] = settings.render_pipeline_assets.as_slice() else {
        panic!("{:?}", settings.render_pipeline_assets);
    };
    assert_eq!((&asset.id, asset.name.as_str()), (&id(20), "Urp"));
    let universal = asset.universal.as_ref().unwrap();
    assert_eq!(universal.shadow_distance, Some(80.0));
    assert_eq!(universal.shadow_cascade_count, Some(3));
    assert_eq!(universal.render_scale, Some(0.75));
    assert_eq!(universal.msaa_samples, Some(4));
    assert_eq!(universal.main_light_shadowmap_resolution, Some(2048));
    assert_eq!(
        (
            universal.hdr,
            universal.main_light_shadows,
            universal.soft_shadows
        ),
        (Some(true), Some(true), Some(true))
    );
    assert_eq!(universal.fields["m_RendererDataList"][1]["m_PathID"], 62);
    assert_eq!(
        universal.fields["m_AdditionalLightsShadowResolutionTierHigh"],
        513
    );
    assert_eq!(universal.fields["m_ShadowCascades"], 2);
}

/// An asset of another version, or that does not end where the known fields do, is not read.
#[test]
fn a_pipeline_asset_of_another_layout_is_recorded_and_not_guessed() {
    let mut longer = good_asset();
    longer.extend([0; 4]);
    let mut shorter = good_asset();
    shorter.truncate(shorter.len() - 4);
    for asset in [behaviour(21, "Urp", &universal_values(10)), longer, shorter] {
        let mut workspace = workspace(SOURCE, managers(asset));
        let tmp = tempfile::tempdir().unwrap();
        let report = export(&mut workspace, tmp.path());
        let settings = read(tmp.path());
        let [asset] = settings.render_pipeline_assets.as_slice() else {
            panic!("{:?}", settings.render_pipeline_assets);
        };
        assert!(asset.universal.is_none());
        assert_eq!(asset.class, "UniversalRenderPipelineAsset");
        let lost: Vec<_> = report
            .losses
            .iter()
            .map(|l| (l.path_id, l.stage.as_str()))
            .collect();
        assert_eq!(lost, [(20, "project_settings")]);
    }
}

/// JSON has no NaN or infinity: they stay as names, and a typed value that lacks is recorded.
#[test]
fn a_pipeline_asset_number_that_is_not_finite_is_named_and_recorded() {
    let mut values = universal_values(9);
    let at = |wanted: f32, values: &[Item]| {
        let found = values
            .iter()
            .position(|v| matches!(v, Item::Float(f) if *f == wanted));
        found.unwrap()
    };
    let distance = at(80.0, &values);
    values[distance] = Item::Float(f32::NAN);
    // The first of the two numbers of `m_Cascade3Split`.
    let split = at(0.1, &values);
    values[split] = Item::Float(f32::INFINITY);
    let mut workspace = workspace(SOURCE, managers(behaviour(21, "Urp", &values)));
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    let settings = read(tmp.path());
    let universal = settings.render_pipeline_assets[0].universal.as_ref();
    let universal = universal.unwrap();
    assert_eq!(universal.shadow_distance, None);
    assert_eq!(universal.shadow_cascade_count, Some(3));
    assert_eq!(universal.fields["m_ShadowDistance"], "nan");
    assert_eq!(universal.fields["m_Cascade3Split"]["x"], "inf");
    let [loss] = report.losses.as_slice() else {
        panic!("{:?}", report.losses);
    };
    assert_eq!(
        (loss.path_id, loss.stage.as_str()),
        (20, "project_settings")
    );
    assert_eq!(loss.reason, "decode: cannot read m_ShadowDistance");
}

#[test]
fn an_input_without_managers_leaves_the_settings_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path();
    let mut other = workspace("game/level0", vec![]);
    export(&mut other, out);
    assert!(!out.join("assets").join(FILE_NAME).exists());

    export(&mut workspace(SOURCE, managers(good_asset())), out);
    let written = fs::read(out.join("assets").join(FILE_NAME)).unwrap();
    export(&mut other, out);
    assert_eq!(
        written,
        fs::read(out.join("assets").join(FILE_NAME)).unwrap()
    );
}

/// Managers outside `bin/Data` give way to those in it.
#[test]
fn the_settings_of_bin_data_are_taken() {
    let mut workspace = workspace(SOURCE, managers(good_asset()));
    let time = encoded(ClassId::TimeManager, &json!({"Fixed Timestep": 0.5}));
    let copy = raw_assets_file(vec![(ClassId::TimeManager, 3, time)]);
    let kind = ContainerKind::SerializedFile;
    ingest_bytes("game/a.assets", copy, kind, &mut workspace).unwrap();
    workspace.finalize_indices();
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    assert_eq!(read(tmp.path()).time.unwrap().fixed_timestep, Some(0.02));
    let lost: Vec<_> = report
        .losses
        .iter()
        .map(|l| l.source_file.as_str())
        .collect();
    assert_eq!(lost, ["game/a.assets"]);
}

/// Runs a pipeline over `profile`, whose inputs are beside it in `dir`.
fn run_profile(dir: &Path, profile: &str) -> std::path::PathBuf {
    use crate::pipeline::{RunOptions, Runner, run};
    let path = dir.join("profile.yaml");
    fs::write(&path, profile).unwrap();
    let options = RunOptions {
        profile: Some(path),
        out: dir.join("out"),
        jobs: 1,
        max_memory_mb: 4096,
        resume: false,
        replace_profile: false,
        runner: Runner::Inline,
    };
    let report = run(&options, &mut |_| {}).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    options.out
}

#[test]
fn a_pipeline_records_the_settings_that_it_does_not_publish() {
    let dir = tempfile::tempdir().unwrap();
    let time = |step: f32| {
        let time = encoded(ClassId::TimeManager, &json!({"Fixed Timestep": step}));
        raw_assets_file(vec![(ClassId::TimeManager, 3, time)])
    };
    let inputs = [
        ("first", "globalgamemanagers", 0.02),
        ("second", "other.assets", 0.5),
    ];
    for (input, file, step) in inputs {
        fs::create_dir_all(dir.path().join(input)).unwrap();
        fs::write(dir.path().join(input).join(file), time(step)).unwrap();
    }
    let out = run_profile(
        dir.path(),
        "steps:\n- name: a\n  input: first\n  bevy: {}\n- name: b\n  input: second\n  bevy: {}\n",
    );
    let settings = read(&out);
    assert_eq!(settings.time.unwrap().fixed_timestep, Some(0.02));
    let losses = fs::read(out.join("assets/losses.json")).unwrap();
    let losses: Vec<Loss> = serde_json::from_slice(&losses).unwrap();
    let lost: Vec<_> = losses
        .iter()
        .filter(|l| l.stage == "project_settings")
        .collect();
    let [loss] = lost.as_slice() else {
        panic!("{losses:?}");
    };
    assert_eq!((loss.class.as_str(), loss.path_id), ("TimeManager", 3));
    assert_eq!(loss.source_file, "other.assets");
    assert!(loss.reason.contains("another input"), "{}", loss.reason);
}

#[test]
fn a_pipeline_publishes_the_settings_of_one_export() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in");
    fs::create_dir_all(&input).unwrap();
    fs::write(
        input.join("globalgamemanagers"),
        raw_assets_file(managers(good_asset())),
    )
    .unwrap();
    let out = run_profile(dir.path(), "steps:\n- name: all\n  input: in\n  bevy: {}\n");

    let whole = dir.path().join("whole");
    export(&mut devx_unity_io::load_path(input).unwrap(), &whole);
    let text = |root: &Path| fs::read_to_string(root.join("assets").join(FILE_NAME)).unwrap();
    let (ours, theirs) = (text(&out), text(&whole));
    assert!(ours == theirs, "{ours}\n---\n{theirs}");
}
