//! Build an original, stripped 2021.3 SerializedFile. Exercise the real VFS, type tree,
//! PPtr traversal and sidecar writer without an editor installation or external assets.
use super::*;
use crate::bevy_export::{BevyExportManifest, BevyExportOptions, export_bevy_project};
use devx_unity_io::{ContainerKind, vfs::ingest_bytes};
use devx_unity_schema::ui::UiPanelDoc;
use rabex::{
    files::serializedfile::{SerializedType, builder::SerializedFileBuilder},
    objects::{ClassId, PPtr},
    tpk::TpkTypeTreeBlob,
};
use std::{fs, path::PathBuf};

fn pointer(bytes: &mut Vec<u8>, path_id: i64) {
    bytes.extend(0_i32.to_le_bytes()); // local file
    bytes.extend(path_id.to_le_bytes());
}

fn string(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend((text.len() as i32).to_le_bytes());
    bytes.extend(text.as_bytes());
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

fn object(name: &str, active: bool, components: &[i64]) -> Vec<u8> {
    let mut bytes = (components.len() as i32).to_le_bytes().to_vec();
    for &id in components {
        pointer(&mut bytes, id);
    }
    bytes.extend(0_u32.to_le_bytes()); // layer
    string(&mut bytes, name);
    bytes.extend(0_u16.to_le_bytes()); // tag
    bytes.push(active.into());
    bytes
}

fn transform(
    owner: i64,
    parent: i64,
    children: &[i64],
    position: [f32; 3],
    scale: [f32; 3],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    pointer(&mut bytes, owner);
    for value in [0., 0., 0., 1.].into_iter().chain(position).chain(scale) {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend((children.len() as i32).to_le_bytes());
    for &id in children {
        pointer(&mut bytes, id);
    }
    pointer(&mut bytes, parent);
    bytes
}

fn add(
    file: &mut SerializedFileBuilder<TpkTypeTreeBlob>,
    class: ClassId,
    objects: Vec<(i64, Vec<u8>)>,
) {
    let index = file.add_type_uncached(SerializedType::simple(class, None));
    for (id, bytes) in objects {
        file.add_object_untyped_with(id, class, index, bytes.into())
            .unwrap();
    }
}

#[test]
fn imports_stripped_hierarchy_and_preserves_unknown_component_payload() {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    let mut sphere = Vec::new();
    pointer(&mut sphere, -2);
    pointer(&mut sphere, 0); // no material
    sphere.extend([0, 0, 0, 0]); // trigger, enabled, alignment
    sphere.extend(0.5_f32.to_le_bytes());
    sphere.extend([0; 12]); // center
    add(
        &mut file,
        ClassId::GameObject,
        vec![
            (1, object("Parent", true, &[10])),
            (-2, object("Child", false, &[-20, 30, 99])), // missing component 99
        ],
    );
    add(
        &mut file,
        ClassId::Transform,
        vec![
            (10, transform(1, 0, &[-20], [2., 3., 4.], [2., 1., 1.])),
            (-20, transform(-2, 10, &[], [1., 3., 4.], [2., 1., 1.])),
        ],
    );
    add(
        &mut file,
        ClassId::SphereCollider,
        vec![(30, sphere.clone())],
    );

    let source = "sample/scene.assets";
    let mut workspace = UnityWorkspaceData::new(source.into());
    ingest_bytes(
        source,
        file.write_vec().unwrap(),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    workspace.finalize_indices();
    assert_eq!(workspace.files.len(), 1);
    // Geometry-only exports have no work here. Bevy must still receive the hierarchy.
    assert!(crate::hierarchy::discover_hierarchy_groups(&workspace, None).is_empty());
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path();
    let assets = out.join("assets");
    let mut options = BevyExportOptions {
        assets_only: true,
        max_scenes: 0,
        ..Default::default()
    };
    let disabled = export_bevy_project(&mut workspace, out, &options).unwrap();
    assert!(disabled.manifest.runtime_scenes.is_empty());
    options.max_scenes = 1;
    options.scene_filters = vec!["unrelated".into()];
    let filtered = export_bevy_project(&mut workspace, out, &options).unwrap();
    assert!(filtered.manifest.runtime_scenes.is_empty());
    options.scene_filters = vec!["scene".into()];
    let report = export_bevy_project(&mut workspace, out, &options).unwrap();
    assert_eq!(report.manifest.runtime_scenes.len(), 1, "{report:?}");
    let entry = &report.manifest.runtime_scenes[0];
    assert_eq!(entry.sources, [ObjectId::new(source, 1)]);
    assert_eq!(entry.asset_path, "runtime/scene.unity.json");
    let path = assets.join(&entry.asset_path);
    let bytes = fs::read(&path).unwrap();
    let scene: Scene = serde_json::from_slice(&bytes).unwrap();
    scene.check().unwrap();
    assert_eq!(scene.objects.len(), 2, "{scene:?}");
    let parent = &scene.objects[0];
    let child = &scene.objects[1];
    assert_eq!(parent.name, "Parent");
    assert_eq!(parent.transform.position, [2., 3., 4.]);
    assert_eq!(parent.transform.scale, [2., 1., 1.]);
    assert!(parent.active_self);
    assert_eq!(child.parent.as_ref(), Some(&parent.id));
    assert_eq!(child.id, ObjectId::new(source, -2));
    assert_eq!(child.transform.position, [1., 3., 4.]);
    assert!(!child.active_self);
    let collider = &child.components[1];
    assert_eq!(collider.kind, "SphereCollider");
    assert!(!collider.enabled);
    assert_eq!(collider.fields["m_Radius"], 0.5);
    assert_eq!(collider.extensions["raw_bytes"], serde_json::json!(sphere));
    assert_eq!(scene.warnings.len(), 1);
    assert!(scene.warnings[0].contains("Missing component") && scene.warnings[0].contains("99"));
    assert_eq!(report.warnings, scene.warnings);
    export_bevy_project(&mut workspace, out, &options).unwrap();
    assert_eq!(bytes, fs::read(&path).unwrap());
    let audit = devx_validation::audit(&assets).unwrap();
    assert!(!audit.failed(), "{audit:?}");
    assert_eq!(audit.coverage.scene_objects, 2);
    assert_eq!(audit.coverage.by_subsystem["core"], 2);
    assert_eq!(audit.coverage.unsupported["SphereCollider"], 1);
    assert_eq!(audit.warnings.len(), 2);
    fs::remove_file(path).unwrap();
    let missing = devx_validation::audit(&assets).unwrap();
    assert!(missing.failed() && missing.missing_files.contains(&entry.asset_path));
}

fn add_script(
    file: &mut SerializedFileBuilder<TpkTypeTreeBlob>,
    component_id: i64,
    name: &str,
    namespace: &str,
    assembly: &str,
) {
    let mut script = vec![];
    string(&mut script, name);
    script.extend([0; 20]); // execution order and properties hash
    for text in [name, namespace, assembly] {
        string(&mut script, text);
    }
    let script_id = component_id + 1;
    add(file, ClassId::MonoScript, vec![(script_id, script)]);
    let mut behaviour = vec![];
    pointer(&mut behaviour, 2);
    behaviour.extend([1, 0, 0, 0]);
    pointer(&mut behaviour, script_id);
    string(&mut behaviour, "");
    let ty = file.add_monobehaviour_type(PPtr::local(script_id), None);
    file.add_object_untyped_with(component_id, ClassId::MonoBehaviour, ty, behaviour.into())
        .unwrap();
}

#[test]
fn binary_lifecycle_reaches_the_bevy_asset_loader() {
    use bevy::prelude::{
        App, AssetPlugin, AssetServer, GlobalTransform, MinimalPlugins, On, ResMut, Resource,
    };
    use devx_unity_runtime::{
        GameObject, Lifecycle, Phase, UnityComponent, UnityRuntimePlugin, UnityTime,
        scenes::{LoadMode, SceneManager, unload},
        set_active,
    };

    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    add(
        &mut file,
        ClassId::GameObject,
        vec![
            (1, object("Parent", true, &[10])),
            (2, object("Probe", true, &[20, 21])),
        ],
    );
    add(
        &mut file,
        ClassId::Transform,
        vec![
            (10, transform(1, 0, &[20], [2., 3., 4.], [2., 1., 1.])),
            (20, transform(2, 10, &[], [1., 1., 0.], [1.; 3])),
        ],
    );
    add_script(&mut file, 21, "Probe", "", "Assembly-CSharp.dll");
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("Lifecycle.assets");
    fs::write(&input, file.write_vec().unwrap()).unwrap();
    let mut workspace = devx_unity_io::load_path(input).unwrap();
    let output = tmp.path().join("export");
    let assets = output.join("assets");
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    export_bevy_project(&mut workspace, &output, &options).unwrap();
    let manifest: BevyExportManifest =
        serde_json::from_slice(&fs::read(assets.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest.runtime_scenes.len(), 1);
    let audit = devx_validation::audit(&assets).unwrap();
    assert_eq!(audit.coverage.unsupported["Probe"], 1);
    assert!(!audit.failed(), "{audit:?}");

    #[derive(Resource, Default)]
    struct Trace(Vec<Phase>);
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: assets.to_str().unwrap().into(),
            ..Default::default()
        },
        UnityRuntimePlugin,
    ))
    .init_resource::<Trace>()
    .add_observer(|e: On<Lifecycle>, mut trace: ResMut<Trace>| trace.0.push(e.phase));
    // Waiting for asset IO must never advance the probe's fixed clock.
    app.world_mut().resource_mut::<UnityTime>().manual_delta = Some(0.);
    let handle = app
        .world()
        .resource::<AssetServer>()
        .load(manifest.runtime_scenes[0].asset_path.clone());
    app.world_mut()
        .resource_mut::<SceneManager>()
        .stream(handle.clone(), LoadMode::Single);
    let start = std::time::Instant::now();
    let (instance, parent, child, probe) = loop {
        app.update();
        let manager = app.world().resource::<SceneManager>();
        assert!(manager.errors.is_empty(), "{:?}", manager.errors);
        if let Some((&instance, scene)) = manager.loaded.first_key_value() {
            let entity = |id| scene.entities[&ObjectId::new("Lifecycle.assets", id)];
            break (instance, entity(1), entity(2), entity(21));
        }
        assert!(
            start.elapsed().as_secs() < 10,
            "asset load stalled at {:?}",
            app.world()
                .resource::<AssetServer>()
                .load_state(handle.id())
        );
        std::thread::yield_now();
    };
    assert_eq!(
        app.world().get::<UnityComponent>(probe).unwrap().owner,
        child
    );
    let position = app
        .world()
        .get::<GlobalTransform>(child)
        .unwrap()
        .translation();
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../../../../fixtures/reference/motion.json")).unwrap();
    assert_eq!(serde_json::json!(position.to_array()), expected["position"]);
    set_active(app.world_mut(), parent, false);
    assert!(
        !app.world()
            .get::<GameObject>(child)
            .unwrap()
            .active_in_hierarchy
    );
    set_active(app.world_mut(), parent, true);
    assert!(unload(app.world_mut(), instance));
    assert!(app.world().get_entity(probe).is_err());
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../fixtures/reference/lifecycle.json"
    ))
    .unwrap();
    assert_eq!(
        serde_json::json!(app.world().resource::<Trace>().0),
        expected["events"]
    );
}

fn binary_canvas() -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    add(
        &mut file,
        ClassId::GameObject,
        vec![
            (1, object("Canvas", true, &[10, 11])),
            (2, object("Button", true, &[20, 21, 23])),
        ],
    );
    let rect = |go, parent, children: &[i64], w, h| {
        let mut bytes = transform(go, parent, children, [0.; 3], [1.; 3]);
        // Centered anchors, anchored position, size delta and pivot.
        for value in [0.5_f32, 0.5, 0.5, 0.5, 0., 0., w, h, 0.5, 0.5] {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    };
    add(
        &mut file,
        ClassId::RectTransform,
        vec![
            (10, rect(1, 0, &[20], 1920., 1080.)),
            (20, rect(2, 10, &[], 480., 120.)),
        ],
    );
    let mut canvas = vec![];
    pointer(&mut canvas, 1);
    canvas.push(1);
    canvas.resize(100, 0);
    add(&mut file, ClassId::Canvas, vec![(11, canvas)]);
    add_script(
        &mut file,
        21,
        "Button",
        "UnityEngine.UI",
        "UnityEngine.UI.dll",
    );
    add_script(
        &mut file,
        23,
        "Image",
        "UnityEngine.UI",
        "UnityEngine.UI.dll",
    );

    file.write_vec().unwrap()
}

#[test]
fn exports_binary_canvas_with_the_reference_button_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("Canvas.assets");
    fs::write(&input, binary_canvas()).unwrap();
    let mut workspace = devx_unity_io::load_path(input).unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let out = tmp.path().join("export");
    let report = export_bevy_project(&mut workspace, &out, &options).unwrap();
    assert!(report.manifest.runtime_scenes.is_empty());
    assert_eq!(report.manifest.ui_panels.len(), 1, "{report:?}");
    let entry = &report.manifest.ui_panels[0];
    assert_eq!(entry.sources, [ObjectId::new("Canvas.assets", 1)]);
    let assets = out.join("assets");
    let path = assets.join(&entry.asset_path);
    let bytes = fs::read(&path).unwrap();
    let panel: UiPanelDoc = serde_json::from_slice(&bytes).unwrap();
    let expected: UiPanelDoc =
        serde_json::from_str(include_str!("../../../../fixtures/reference/canvas.json")).unwrap();
    let child = &panel.root.children[0];
    assert_eq!(panel.root.canvas_rect, expected.root.canvas_rect);
    assert_eq!(child.canvas_rect, expected.root.children[0].canvas_rect);
    assert_eq!(child.widget_kind, expected.root.children[0].widget_kind);
    assert_eq!(
        serde_json::json!(child.graphic),
        serde_json::json!(expected.root.children[0].graphic)
    );
    assert!(child.is_interactive && child.active_in_hierarchy);
    let audit = devx_validation::audit(&assets).unwrap();
    assert!(!audit.failed() && audit.warnings.is_empty(), "{audit:?}");
    assert_eq!(audit.coverage.by_subsystem["ui"], 2);
    export_bevy_project(&mut workspace, &out, &options).unwrap();
    assert_eq!(bytes, fs::read(&path).unwrap());
}

#[test]
fn standalone_schema_and_assets_only_merge_are_reproducible() {
    let out = std::env::var_os("DEVX_REGRESSION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
        .join("showcase-regression");
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("Canvas.assets");
    fs::write(&input, binary_canvas()).unwrap();
    let mut ws = devx_unity_io::load_path(input).unwrap();
    let opts = BevyExportOptions {
        project_name: "devx_reference".into(),
        ..Default::default()
    };
    export_bevy_project(&mut ws, &out, &opts).unwrap();
    let assets = out.join("assets");
    assert!(out.join("devx-unity-schema/src/lib.rs").is_file());
    assert!(assets.join("validation.json").is_file());
    let manifest_path = assets.join("manifest.json");
    let mut document: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(
        document["ui_panels"][0]["asset_path"],
        "ui_panels/Canvas.json"
    );
    document.as_object_mut().unwrap().remove("schema_version");
    document["custom"] = serde_json::json!({"unknown": true});
    document["ui_panels"][0]["user_metadata"] = true.into();
    // Keep a second, legacy panel with a controller binding when reimporting the first.
    let panel = include_bytes!("../../../../fixtures/reference/canvas.json");
    fs::write(assets.join("ui_panels/Legacy.json"), panel).unwrap();
    document["ui_panels"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name":"Legacy", "asset_path":"ui_panels/Legacy.json", "source_bundle":"Canvas.unity",
            "reference_width":1920, "reference_height":1080, "node_count":2,
            "text_count":0, "graphic_count":1
        }));
    fs::write(&manifest_path, document.to_string()).unwrap();
    let merge = BevyExportOptions {
        assets_only: true,
        ..opts
    };
    export_bevy_project(&mut ws, &out, &merge).unwrap();
    let first = fs::read(&manifest_path).unwrap();
    let read: BevyExportManifest = serde_json::from_slice(&first).unwrap();
    assert_eq!(read.extensions["custom"]["unknown"], true);
    assert_eq!(read.schema_version, SCHEMA_VERSION);
    assert_eq!(read.ui_panels.len(), 2);
    let merged: serde_json::Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(merged["ui_panels"][0]["user_metadata"], true);
    let validation = fs::read(assets.join("validation.json")).unwrap();
    let audit = devx_validation::audit(&assets).unwrap();
    assert_eq!(audit.coverage.resolved_bindings, 1);
    assert_eq!(audit.coverage.by_subsystem["ui"], 2);
    assert!(!audit.failed(), "{audit:?}");
    assert_eq!(validation, serde_json::to_vec_pretty(&audit).unwrap());
    export_bevy_project(&mut ws, &out, &merge).unwrap();
    assert_eq!(first, fs::read(manifest_path).unwrap());
    assert_eq!(
        validation,
        fs::read(assets.join("validation.json")).unwrap()
    );
}
