//! Build an original, stripped 2021.3 SerializedFile. Exercise the real VFS, type tree,
//! PPtr traversal and sidecar writer without an editor installation or external assets.
use super::*;
use crate::bevy_export::{BevyExportManifest, BevyExportOptions, export_bevy_project};
use devx_unity_io::{ContainerKind, losses, read_object, vfs::ingest_bytes};
use devx_unity_schema::ui::UiPanelDoc;
use rabex::{
    files::serializedfile::{SerializedType, builder::SerializedFileBuilder},
    objects::{ClassId, PPtr},
    tpk::TpkTypeTreeBlob,
    typetree::TypeTreeNode,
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
        max_scenes: Some(0),
        ..Default::default()
    };
    let disabled = export_bevy_project(&mut workspace, out, &options).unwrap();
    assert!(disabled.manifest.runtime_scenes.is_empty());
    options.max_scenes = Some(1);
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

pub(crate) fn binary_canvas() -> Vec<u8> {
    canvas_with_buttons(1)
}

/// A canvas of `count` buttons. Button `n`, from 2, has GameObject `n` and RectTransform `n * 10`.
pub(crate) fn canvas_with_buttons(count: i64) -> Vec<u8> {
    canvas_with(count, &[], Vec::new())
}

/// [`canvas_with_buttons`] with the components `canvas` on GameObject 1 too, and the objects
/// `extra` in the file.
pub(crate) fn canvas_with(
    count: i64,
    canvas: &[i64],
    extra: Vec<(ClassId, i64, serde_json::Value)>,
) -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    let buttons = 2..2 + count;
    let root = [&[10, 11], canvas].concat();
    let mut objects = vec![(1, object("Canvas", true, &root))];
    objects.extend(buttons.clone().map(|n| {
        let components = [n * 10, n * 10 + 1, n * 10 + 3];
        (n, object("Button", true, &components))
    }));
    add(&mut file, ClassId::GameObject, objects);
    let rect = |go, parent, children: &[i64], w, h| {
        let mut bytes = transform(go, parent, children, [0.; 3], [1.; 3]);
        // Centered anchors, anchored position, size delta and pivot.
        for value in [0.5_f32, 0.5, 0.5, 0.5, 0., 0., w, h, 0.5, 0.5] {
            bytes.extend(value.to_le_bytes());
        }
        bytes
    };
    let children: Vec<_> = buttons.clone().map(|n| n * 10).collect();
    let mut rects = vec![(10, rect(1, 0, &children, 1920., 1080.))];
    rects.extend(buttons.clone().map(|n| (n * 10, rect(n, 10, &[], 480., 120.))));
    add(&mut file, ClassId::RectTransform, rects);
    for (class, id, value) in extra {
        let mut bytes = Vec::new();
        encode(&tpk.get_typetree_node(class, &version).unwrap(), &value, &mut bytes);
        add(&mut file, class, vec![(id, bytes)]);
    }
    let mut canvas = vec![];
    pointer(&mut canvas, 1);
    canvas.push(1);
    canvas.resize(100, 0);
    add(&mut file, ClassId::Canvas, vec![(11, canvas)]);
    for n in buttons {
        let (engine, assembly) = ("UnityEngine.UI", "UnityEngine.UI.dll");
        add_script(&mut file, n * 10 + 1, "Button", engine, assembly);
        add_script(&mut file, n * 10 + 3, "Image", engine, assembly);
    }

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

/// Serializes an object from its type tree. Fields that `value` does not name are zero or empty.
fn encode(node: &TypeTreeNode, value: &serde_json::Value, out: &mut Vec<u8>) {
    let int = value
        .as_i64()
        .unwrap_or_else(|| value.as_bool().map_or(0, i64::from));
    let items = value.as_array().map_or(&[][..], Vec::as_slice);
    match node.m_Type.as_str() {
        "bool" | "char" | "UInt8" | "SInt8" => out.push(int as u8),
        "UInt16" | "unsigned short" | "SInt16" | "short" => out.extend((int as u16).to_le_bytes()),
        "int" | "SInt32" | "UInt32" | "unsigned int" | "Type*" => {
            out.extend((int as u32).to_le_bytes())
        }
        "SInt64" | "long long" | "UInt64" | "unsigned long long" | "FileSize" => {
            out.extend(int.to_le_bytes())
        }
        "float" => out.extend((value.as_f64().unwrap_or(0.) as f32).to_le_bytes()),
        "double" => out.extend(value.as_f64().unwrap_or(0.).to_le_bytes()),
        "string" => {
            string(out, value.as_str().unwrap_or_default());
        }
        // A number stands for that many 0x7f bytes.
        "TypelessData" if value.is_u64() => {
            let len = value.as_u64().unwrap() as usize;
            out.extend((len as i32).to_le_bytes());
            out.resize(out.len() + len, 0x7f);
        }
        "TypelessData" => {
            out.extend((items.len() as i32).to_le_bytes());
            out.extend(items.iter().map(|byte| byte.as_u64().unwrap() as u8));
        }
        _ if node.children.len() == 1 && node.children[0].m_Type == "Array" => {
            let array = &node.children[0];
            out.extend((items.len() as i32).to_le_bytes());
            for item in items {
                encode(&array.children[1], item, out);
            }
            if array.requires_align() {
                out.resize(out.len().next_multiple_of(4), 0);
            }
        }
        _ => {
            for child in &node.children {
                encode(child, &value[child.m_Name.as_str()], out);
            }
        }
    }
    if node.requires_align() {
        out.resize(out.len().next_multiple_of(4), 0);
    }
}

pub(crate) fn assets_file(objects: Vec<(ClassId, i64, serde_json::Value)>) -> Vec<u8> {
    assets_file_with_externals(&[], objects)
}

pub(crate) fn assets_file_with_externals(
    externals: &[&str],
    objects: Vec<(ClassId, i64, serde_json::Value)>,
) -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    for external in externals {
        file.get_or_insert_external(external);
    }
    for (class, id, value) in objects {
        let mut bytes = Vec::new();
        encode(&tpk.get_typetree_node(class, &version).unwrap(), &value, &mut bytes);
        add(&mut file, class, vec![(id, bytes)]);
    }
    file.write_vec().unwrap()
}

/// GameObject 1 with Animator 2, whose controller 3 holds the Mecanim clip 4, which switches
/// its owner on. The clip loops; without `loop_time` the type tree of the file has no
/// `m_MuscleClip.m_LoopTime` to say so.
pub(crate) fn animated_file(loop_time: bool) -> Vec<u8> {
    use serde_json::json;
    fn hide_loop_time(node: &mut TypeTreeNode) {
        if node.m_Name == "m_LoopTime" {
            node.m_Name = "m_Unknown".into();
        }
        node.children.iter_mut().for_each(hide_loop_time);
    }
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, true);
    // `isActive` of the GameObject itself.
    let binding = json!({"typeID": 1, "attribute": 2086281974_u32, "path": 0});
    let objects = [
        (
            ClassId::GameObject,
            1,
            json!({"m_Component": [{"component": {"m_PathID": 2}}], "m_Name": "Owner"}),
        ),
        (ClassId::Animator, 2, json!({"m_Controller": {"m_PathID": 3}})),
        (
            ClassId::AnimatorController,
            3,
            json!({"m_AnimationClips": [{"m_PathID": 4}]}),
        ),
        (
            ClassId::AnimationClip,
            4,
            json!({
                "m_Name": "Spin",
                "m_MuscleClip": {
                    "m_StopTime": 1.0,
                    "m_LoopTime": true,
                    "m_Clip": {"data": {"m_ConstantClip": {"data": [1.0]}}},
                },
                "m_ClipBindingConstant": {"genericBindings": [binding]},
            }),
        ),
    ];
    for (class, id, value) in objects {
        let mut tree = tpk.get_typetree_node(class, &version).unwrap();
        let mut bytes = Vec::new();
        encode(&tree, &value, &mut bytes);
        if !loop_time {
            hide_loop_time(&mut tree);
        }
        let index = file.add_type_uncached(SerializedType::simple(class, Some(tree)));
        file.add_object_untyped_with(id, class, index, bytes.into())
            .unwrap();
    }
    file.write_vec().unwrap()
}

#[test]
fn a_controller_clip_without_loop_time_is_recorded() {
    let animator = AssetRef {
        file_index: 0,
        path_id: 2,
    };
    for loop_time in [true, false] {
        let mut workspace = UnityWorkspaceData::new("sample".into());
        let kind = ContainerKind::SerializedFile;
        let bytes = animated_file(loop_time);
        ingest_bytes("sample/a.assets", bytes, kind, &mut workspace).unwrap();
        workspace.finalize_indices();
        let object = read(&workspace, animator).unwrap();

        let scope = losses::LossScope::start();
        let found = controller(&workspace, animator, &object).unwrap();
        let lost: Vec<_> = scope
            .finish()
            .losses
            .into_iter()
            .map(|l| (l.path_id, l.class, l.stage))
            .collect();

        assert_eq!(found.clips.len(), 1);
        assert_eq!(found.clips[0].as_ref().unwrap().loop_time, loop_time);
        let record = (4, "AnimationClip".to_owned(), "decode".to_owned());
        assert_eq!(lost, if loop_time { vec![] } else { vec![record] });
    }
}

/// A GameObject with a mesh renderer, at path ids `first..first + 4`.
pub(crate) fn renderer(
    first: i64,
    mesh: i64,
    materials: &[i64],
) -> Vec<(ClassId, i64, serde_json::Value)> {
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    let materials: Vec<_> = materials.iter().map(|&id| to(id)).collect();
    let components: Vec<_> = (1..4).map(|n| json!({"component": to(first + n)})).collect();
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    vec![
        (
            ClassId::GameObject,
            first,
            json!({"m_Component": components, "m_Name": format!("Object{first}"), "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            first + 1,
            json!({"m_GameObject": to(first), "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
        (
            ClassId::MeshFilter,
            first + 2,
            json!({"m_GameObject": to(first), "m_Mesh": to(mesh)}),
        ),
        (
            ClassId::MeshRenderer,
            first + 3,
            json!({"m_GameObject": to(first), "m_Enabled": true, "m_Materials": materials}),
        ),
    ]
}

pub(crate) fn triangle() -> serde_json::Value {
    let vertices: Vec<u8> = [0_f32, 0., 0., 1., 0., 0., 0., 1., 0.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    serde_json::json!({
        "m_Name": "Triangle",
        "m_SubMeshes": [{"indexCount": 3, "vertexCount": 3}],
        "m_IndexBuffer": [0, 0, 1, 0, 2, 0],
        "m_VertexData": {"m_VertexCount": 3, "m_Channels": [{"dimension": 3}], "m_DataSize": vertices},
    })
}

#[test]
fn bevy_export_losses_are_reported() {
    use serde_json::json;
    // One group with a good mesh, a broken mesh and a material whose texture is missing.
    let mut first = renderer(1, 20, &[30]);
    first.extend(renderer(5, 21, &[]));
    first.push((ClassId::Mesh, 20, triangle()));
    first.push((ClassId::Mesh, 21, json!({"m_Name": "Broken"})));
    let texture = json!({"first": "_MainTex", "second": {"m_Texture": {"m_PathID": 999}}});
    first.push((
        ClassId::Material,
        30,
        json!({"m_Name": "Paint", "m_SavedProperties": {"m_TexEnvs": [texture]}}),
    ));
    // A second good group, which does not fit under a limit of one prop.
    let mut second = renderer(1, 20, &[]);
    second.push((ClassId::Mesh, 20, triangle()));

    let mut workspace = UnityWorkspaceData::new("sample".into());
    for (source, objects) in [("sample/a.assets", first), ("sample/b.assets", second)] {
        let kind = ContainerKind::SerializedFile;
        ingest_bytes(source, assets_file(objects), kind, &mut workspace).unwrap();
    }
    workspace.finalize_indices();

    let tmp = tempfile::tempdir().unwrap();
    let assets = tmp.path().join("assets");
    let mut options = BevyExportOptions {
        assets_only: true,
        max_props: Some(1),
        ..Default::default()
    };
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let found: Vec<_> = report
        .losses
        .iter()
        .map(|l| {
            let kind = l.reason.split(':').next().unwrap();
            (l.source_file.as_str(), l.path_id, l.class.as_str(), l.stage.as_str(), kind)
        })
        .collect();
    assert_eq!(
        found,
        [
            ("sample/a.assets", 21, "Mesh", "mesh", "decode"),
            ("sample/a.assets", 999, "Texture2D", "texture", "missing-texture"),
            ("sample/b.assets", 2, "HierarchyGroup", "group", "cap"),
            ("sample/b.assets", 20, "Mesh", "sweep", "cap"),
        ],
        "{:?}",
        report.losses
    );
    assert_eq!(report.discovered_groups, 2);
    assert_eq!(report.manifest.props.len(), 1);

    let audit = devx_validation::audit(&assets).unwrap();
    assert_eq!(audit.losses, report.losses);
    assert!(audit.has_damage_losses());
    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(assets.join("validation.json")).unwrap()).unwrap();
    assert_eq!(saved["losses"], serde_json::to_value(&report.losses).unwrap());

    // Without limits the second group is exported. Its earlier cap loss leaves `losses.json`.
    options.remove_limits();
    let unlimited = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    assert_eq!(unlimited.manifest.props.len(), 2);
    assert_eq!(unlimited.losses, report.losses[..2]);
    assert_eq!(devx_validation::audit(&assets).unwrap().losses, unlimited.losses);
}

#[test]
fn type_tree_warnings_become_losses() {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    // A component count far beyond the object's bytes.
    let mut damaged = i32::MAX.to_le_bytes().to_vec();
    damaged.extend([0; 32]);
    add(&mut file, ClassId::GameObject, vec![(1, damaged)]);
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(
        "sample/damaged.assets",
        file.write_vec().unwrap(),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    workspace.finalize_indices();

    let scope = losses::LossScope::start();
    let (loaded, info) = workspace.object_info(0, 1).unwrap();
    let _ = read_object(loaded, info);
    let found = scope.finish().losses;
    assert!(!found.is_empty());
    assert!(found.iter().all(|l| l.path_id == 1 && l.class == "GameObject"), "{found:?}");
    assert!(found.iter().all(|l| !l.is_cap_or_filter()), "{found:?}");
}

#[test]
fn nothing_is_read_after_a_length_that_runs_past_the_object() {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    let mut bytes = Vec::new();
    let tree = tpk.get_typetree_node(ClassId::Mesh, &version).unwrap();
    encode(&tree, &triangle(), &mut bytes);
    // The length of `m_IndexBuffer`, which is followed by its six bytes.
    let buffer = [6, 0, 0, 0, 0, 0, 1, 0, 2, 0];
    let at = bytes.windows(10).position(|w| w == buffer).unwrap();
    bytes[at..at + 4].copy_from_slice(&i32::MAX.to_le_bytes());
    add(&mut file, ClassId::Mesh, vec![(1, bytes)]);
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(
        "sample/damaged.assets",
        file.write_vec().unwrap(),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    workspace.finalize_indices();

    let (loaded, info) = workspace.object_info(0, 1).unwrap();
    let object = read_object(loaded, info).unwrap();
    let fields: Vec<_> = object.typetree_warnings().iter().map(|w| &w.field).collect();
    assert_eq!(fields, ["m_IndexBuffer"]);
    assert!(object.get("m_SubMeshes").is_some());
    assert!(object.get("m_VertexData").is_none());
}
