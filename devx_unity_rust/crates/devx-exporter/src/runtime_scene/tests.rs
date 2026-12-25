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
use std::{collections::BTreeMap, fs, path::PathBuf};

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

fn rect_transform(owner: i64, parent: i64, children: &[i64], w: f32, h: f32) -> Vec<u8> {
    let mut bytes = transform(owner, parent, children, [0.; 3], [1.; 3]);
    // Centered anchors, anchored position, size delta and pivot.
    for value in [0.5_f32, 0.5, 0.5, 0.5, 0., 0., w, h, 0.5, 0.5] {
        bytes.extend(value.to_le_bytes());
    }
    bytes
}

/// GameObject 1 with a `RectTransform` and `ParticleSystem` 60, and nothing else: no canvas
/// and no graphic.
pub(crate) fn ui_particle_prefab() -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    let spark = object("Spark", true, &[10, 60]);
    add(&mut file, ClassId::GameObject, vec![(1, spark)]);
    let rect = rect_transform(1, 0, &[], 100., 100.);
    add(&mut file, ClassId::RectTransform, vec![(10, rect)]);
    let tree = tpk
        .get_typetree_node(ClassId::ParticleSystem, &version)
        .unwrap();
    let mut system = Vec::new();
    let fields = serde_json::json!({"m_GameObject": {"m_PathID": 1}});
    encode(&tree, &fields, &mut system);
    add(&mut file, ClassId::ParticleSystem, vec![(60, system)]);
    file.write_vec().unwrap()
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
    let rect = rect_transform;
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

/// Every module that a source file under `dir` declares has its file, also those of its tests,
/// without which the copied crate can be neither tested nor formatted.
fn assert_modules_are_there(dir: &std::path::Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_modules_are_there(&path);
            continue;
        }
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let below = match stem {
            "lib" | "mod" => dir.to_owned(),
            _ => dir.join(stem),
        };
        for line in fs::read_to_string(&path).unwrap().lines() {
            let line = line.trim().trim_start_matches("pub ");
            let Some(name) = line.strip_prefix("mod ").and_then(|l| l.strip_suffix(';')) else {
                continue;
            };
            assert!(
                below.join(format!("{name}.rs")).is_file()
                    || below.join(name).join("mod.rs").is_file(),
                "{} declares `{name}`",
                path.display()
            );
        }
    }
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
    assert_modules_are_there(&out.join("devx-unity-schema/src"));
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
        // JSON has no infinity, so it is spelled out.
        "float" if value.as_str() == Some("inf") => out.extend(f32::INFINITY.to_le_bytes()),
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

/// An object of `class` as a 2021.3 player serializes it.
pub(crate) fn encoded(class: ClassId, value: &serde_json::Value) -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tree = TpkTypeTreeBlob::embedded()
        .get_typetree_node(class, &version)
        .unwrap();
    let mut bytes = Vec::new();
    encode(&tree, value, &mut bytes);
    bytes
}

/// A stripped file of objects that are serialized already.
pub(crate) fn raw_assets_file(objects: Vec<(ClassId, i64, Vec<u8>)>) -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, false);
    for (class, id, bytes) in objects {
        add(&mut file, class, vec![(id, bytes)]);
    }
    file.write_vec().unwrap()
}

pub(crate) fn assets_file(objects: Vec<(ClassId, i64, serde_json::Value)>) -> Vec<u8> {
    assets_file_with_externals(&[], objects)
}

pub(crate) fn assets_file_with_externals(
    externals: &[&str],
    objects: Vec<(ClassId, i64, serde_json::Value)>,
) -> Vec<u8> {
    assets_file_hiding(externals, &[], objects)
}

/// [`assets_file_with_externals`], where the type tree that the file carries for a class of
/// `hidden` calls a field otherwise, so that a reader finds none of that name.
fn assets_file_hiding(
    externals: &[&str],
    hidden: &[(ClassId, &str)],
    objects: Vec<(ClassId, i64, serde_json::Value)>,
) -> Vec<u8> {
    let version = "2021.3.23f1".parse().unwrap();
    let tpk = TpkTypeTreeBlob::embedded();
    let offsets = Default::default();
    let type_trees = !hidden.is_empty();
    let mut file = SerializedFileBuilder::new(&version, &tpk, &offsets, type_trees);
    for external in externals {
        file.get_or_insert_external(external);
    }
    for (class, id, value) in objects {
        let mut tree = tpk.get_typetree_node(class, &version).unwrap();
        let mut bytes = Vec::new();
        encode(&tree, &value, &mut bytes);
        if type_trees {
            for child in &mut tree.children {
                if hidden.contains(&(class, child.m_Name.as_str())) {
                    child.m_Name = "m_Unknown".into();
                }
            }
            let index = file.add_type_uncached(SerializedType::simple(class, Some(tree)));
            file.add_object_untyped_with(id, class, index, bytes.into())
                .unwrap();
        } else {
            add(&mut file, class, vec![(id, bytes)]);
        }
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

#[test]
fn colliders_keep_their_geometry_material_and_layer() {
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    let go = |id: i64, name: &str, layer: u32, components: &[i64]| {
        let components: Vec<_> = components.iter().map(|&c| json!({"component": to(c)})).collect();
        let value = json!({
            "m_Component": components, "m_Name": name, "m_Layer": layer, "m_IsActive": true,
        });
        (ClassId::GameObject, id, value)
    };
    let transform = |id: i64, owner: i64, father: i64, children: &[i64]| {
        let children: Vec<_> = children.iter().map(|&c| to(c)).collect();
        let value = json!({
            "m_GameObject": to(owner), "m_Father": to(father), "m_Children": children,
            "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one,
        });
        (ClassId::Transform, id, value)
    };
    let mesh_collider = |id: i64, owner: i64, mesh: serde_json::Value, convex: bool| {
        let value = json!({"m_GameObject": to(owner), "m_Mesh": mesh, "m_Convex": convex});
        (ClassId::MeshCollider, id, value)
    };
    let mut half_broken = triangle();
    half_broken["m_SubMeshes"][0]["indexCount"] = 6.into();
    half_broken["m_IndexBuffer"] = json!([0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 9, 0]);
    let file = assets_file_with_externals(
        &["Library/unity default resources"],
        vec![
            go(1, "Shapes", 8, &[2, 3, 4, 5, 6, 7]),
            transform(2, 1, 0, &[11]),
            (
                ClassId::BoxCollider,
                3,
                json!({
                    "m_GameObject": to(1), "m_Material": to(30), "m_IsTrigger": true,
                    "m_Size": {"x": 2.0, "y": 3.0, "z": 4.0}, "m_Center": {"y": 0.5},
                }),
            ),
            (ClassId::SphereCollider, 4, json!({"m_GameObject": to(1), "m_Radius": 1.5})),
            (
                ClassId::CapsuleCollider,
                5,
                json!({"m_GameObject": to(1), "m_Radius": 0.5, "m_Height": 2.0, "m_Direction": 1}),
            ),
            (ClassId::WheelCollider, 6, json!({"m_GameObject": to(1), "m_Radius": 0.25})),
            mesh_collider(7, 1, to(20), true),
            go(10, "Meshes", 12, &[11, 12, 13, 14, 15, 16, 17, 18]),
            transform(11, 10, 2, &[]),
            mesh_collider(12, 10, to(20), false),
            mesh_collider(13, 10, to(21), false),
            mesh_collider(14, 10, json!({"m_FileID": 1, "m_PathID": 10210}), false),
            mesh_collider(15, 10, to(0), false),
            mesh_collider(16, 10, to(999), false),
            mesh_collider(17, 10, to(22), false),
            (ClassId::BoxCollider, 18, json!({"m_GameObject": to(10), "m_Material": to(998)})),
            (ClassId::Mesh, 20, triangle()),
            (ClassId::Mesh, 21, json!({"m_Name": "Broken"})),
            (ClassId::Mesh, 22, half_broken),
            (
                ClassId::PhysicsMaterial,
                30,
                json!({"m_Name": "Ice", "dynamicFriction": 0.25, "bounciness": 0.5}),
            ),
        ],
    );
    let source = "sample/colliders.assets";
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(source, file, ContainerKind::SerializedFile, &mut workspace).unwrap();
    workspace.finalize_indices();
    let tmp = tempfile::tempdir().unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let bytes = fs::read(tmp.path().join("assets").join(path)).unwrap();
    let scene: Scene = serde_json::from_slice(&bytes).unwrap();
    scene.check().unwrap();

    let layers: Vec<_> = scene.objects.iter().map(|o| o.layer).collect();
    assert_eq!(layers, [Some(8), Some(12)]);
    // Two colliders share mesh 20, which is held once. Mesh 22 lost its second triangle.
    let meshes: Vec<_> = scene.collision_meshes.iter().map(|m| m.id.path_id).collect();
    assert_eq!(meshes, [20, 22]);
    for mesh in &scene.collision_meshes {
        assert_eq!(mesh.positions, [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
        assert_eq!(mesh.indices, [0, 1, 2]);
    }
    let components: BTreeMap<_, _> = scene
        .objects
        .iter()
        .flat_map(|o| &o.components)
        .map(|c| (c.id.path_id, c))
        .collect();
    let link = |id: i64| components[&id].extensions.get("collision_mesh");
    let mesh_20 = json!(ObjectId::new(source, 20));
    assert_eq!(link(7), Some(&json!({"mesh": mesh_20, "convex": true})));
    assert_eq!(link(12), Some(&json!({"mesh": mesh_20, "convex": false})));
    assert_eq!(link(17).unwrap()["mesh"]["path_id"], 22);
    for id in [13, 14, 15, 16] {
        assert_eq!(link(id), None, "{id}");
    }
    let shape = &components[&3].fields;
    assert_eq!(shape["m_Size"], json!({"x": 2.0, "y": 3.0, "z": 4.0}));
    assert_eq!(shape["m_Center"]["y"], 0.5);
    assert_eq!(shape["m_IsTrigger"], true);
    let material = &components[&3].extensions["physic_material"];
    assert_eq!(material["id"], json!(ObjectId::new(source, 30)));
    assert_eq!(material["fields"]["m_Name"], "Ice");
    assert_eq!(material["fields"]["dynamicFriction"], 0.25);
    assert_eq!(material["fields"]["bounciness"], 0.5);
    assert!(!components[&4].extensions.contains_key("physic_material"));
    assert_eq!(components[&4].fields["m_Radius"], 1.5);
    assert_eq!(components[&5].fields["m_Height"], 2.0);
    assert_eq!(components[&5].fields["m_Direction"], 1);
    assert_eq!(components[&6].fields["m_Radius"], 0.25);

    let found: Vec<_> = report
        .losses
        .iter()
        .filter(|l| matches!(l.class.as_str(), "Mesh" | "MeshCollider" | "BoxCollider"))
        .map(|l| (l.path_id, l.stage.as_str(), l.reason.as_str()))
        .collect();
    assert_eq!(
        found.iter().map(|l| (l.0, l.1)).collect::<Vec<_>>(),
        [
            (13, "collision"),
            (14, "collision"),
            (16, "collision"),
            (18, "collision"),
            (21, "collision"),
            (22, "collision"),
        ],
        "{found:#?}"
    );
    assert!(found[0].2.starts_with("decode: no geometry: "), "{found:#?}");
    assert!(found[1].2.contains("unity default resources"), "{found:#?}");
    assert!(found[2].2.ends_with("the mesh is missing or unreadable"), "{found:#?}");
    assert!(found[3].2.starts_with("decode: the physic material"), "{found:#?}");
    assert!(found[5].2.starts_with("decode: 1 of 2 triangles"), "{found:#?}");
    let meshes = &report.object_counts["Mesh"];
    assert_eq!((meshes.discovered, meshes.written, meshes.lost), (3, 2, 1));

    // A second run records the same, and writes the same sidecar.
    let again = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    assert_eq!(again.losses, report.losses);
    assert_eq!(bytes, fs::read(tmp.path().join("assets").join(path)).unwrap());
    assert_eq!(devx_validation::audit(tmp.path().join("assets").as_path()).unwrap().losses, report.losses);
}

#[test]
fn a_model_sidecar_holds_the_mesh_that_only_its_collider_uses() {
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    // A drawn object with a MeshCollider whose mesh no renderer draws.
    let mut objects = renderer(1, 20, &[]);
    let components: Vec<_> = (2..6).map(|id| json!({"component": to(id)})).collect();
    objects[0].2["m_Component"] = components.into();
    objects.push((ClassId::MeshCollider, 5, json!({"m_GameObject": to(1), "m_Mesh": to(21)})));
    objects.push((ClassId::Mesh, 20, triangle()));
    objects.push((ClassId::Mesh, 21, triangle()));
    let source = "sample/a.assets";
    let mut workspace = UnityWorkspaceData::new("sample".into());
    let kind = ContainerKind::SerializedFile;
    ingest_bytes(source, assets_file(objects), kind, &mut workspace).unwrap();
    workspace.finalize_indices();
    let tmp = tempfile::tempdir().unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let path = report.manifest.props[0].hierarchy.as_ref().unwrap();
    let scene: Scene =
        serde_json::from_slice(&fs::read(tmp.path().join("assets").join(path)).unwrap()).unwrap();
    let meshes: Vec<_> = scene.collision_meshes.iter().map(|m| &m.id).collect();
    assert_eq!(meshes, [&ObjectId::new(source, 21)]);
    assert!(report.losses.iter().all(|l| l.class != "Mesh"), "{:?}", report.losses);
    assert_eq!(report.object_counts["Mesh"].written, 2);
}

#[test]
fn what_a_sidecar_lacks_of_its_colliders_stays_recorded_until_it_is_written_again() {
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    // A vertex that is not a number, and a count that no file of this size can hold.
    let mut not_finite = triangle();
    let mut vertices: Vec<u8> = vec![0; 36];
    vertices[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    not_finite["m_VertexData"]["m_DataSize"] = vertices.into();
    let mut too_long = triangle();
    too_long["m_VertexData"]["m_VertexCount"] = u32::MAX.into();
    // Two triangles on their own vertices, the second through `baseVertex`, and a third whose
    // `baseVertex` is past every vertex.
    let mut offset = triangle();
    let vertices: Vec<u8> = (0..18_u8).flat_map(|v| f32::from(v).to_le_bytes()).collect();
    offset["m_VertexData"]["m_VertexCount"] = 6.into();
    offset["m_VertexData"]["m_DataSize"] = vertices.into();
    offset["m_SubMeshes"] = json!([
        {"indexCount": 3}, {"indexCount": 3, "baseVertex": 3},
        {"indexCount": 3, "baseVertex": u32::MAX},
    ]);

    let objects = || {
        let components: Vec<_> = (2..10).map(|id| json!({"component": to(id)})).collect();
        let collider = |id: i64, mesh: serde_json::Value| {
            let value = json!({"m_GameObject": to(1), "m_Mesh": mesh});
            (ClassId::MeshCollider, id, value)
        };
        vec![
            (
                ClassId::GameObject,
                1,
                json!({"m_Component": components, "m_Name": "Shapes", "m_Layer": 3}),
            ),
            (ClassId::Transform, 2, json!({"m_GameObject": to(1)})),
            collider(3, json!({"m_FileID": 1, "m_PathID": 40})),
            collider(4, to(21)),
            collider(5, to(22)),
            collider(6, to(23)),
            (ClassId::BoxCollider, 7, json!({"m_GameObject": to(1), "m_Material": to(998)})),
            (ClassId::SphereCollider, 8, json!({"m_GameObject": to(1), "m_Radius": 1.0})),
            collider(9, to(24)),
            (ClassId::Mesh, 21, json!({"m_Name": "Broken"})),
            (ClassId::Mesh, 22, not_finite.clone()),
            (ClassId::Mesh, 23, too_long.clone()),
            (ClassId::Mesh, 24, offset.clone()),
        ]
    };
    let externals = ["Library/unity default resources"];
    let source = "sample/colliders.assets";
    let load = |hidden: &[(ClassId, &str)], resources: bool| {
        let file = assets_file_hiding(&externals, hidden, objects());
        let mut workspace = UnityWorkspaceData::new("sample".into());
        let kind = ContainerKind::SerializedFile;
        ingest_bytes(source, file, kind, &mut workspace).unwrap();
        if resources {
            let file = assets_file(vec![(ClassId::Mesh, 40, triangle())]);
            let path = "sample/unity default resources";
            ingest_bytes(path, file, kind, &mut workspace).unwrap();
        }
        workspace.finalize_indices();
        workspace
    };
    let tmp = tempfile::tempdir().unwrap();
    let assets = tmp.path().join("assets");
    let recorded = || {
        let bytes = fs::read(assets.join("losses.json")).unwrap();
        let losses: Vec<devx_unity_schema::Loss> = serde_json::from_slice(&bytes).unwrap();
        let ours = losses.iter().filter(|l| l.stage == "collision");
        ours.map(|l| (l.path_id, l.class.clone(), l.reason.clone()))
            .collect::<Vec<_>>()
    };
    let ids = |found: &[(i64, String, String)]| found.iter().map(|l| l.0).collect::<Vec<_>>();
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let hidden = [
        (ClassId::GameObject, "m_Layer"),
        (ClassId::SphereCollider, "m_Radius"),
    ];
    let mut workspace = load(&hidden, false);
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let path = assets.join(&report.manifest.runtime_scenes[0].asset_path);
    let bytes = fs::read(&path).unwrap();
    let scene: Scene = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(scene.objects[0].layer, None);
    let meshes: Vec<_> = scene.collision_meshes.iter().map(|m| m.id.path_id).collect();
    assert_eq!(meshes, [24]);
    assert_eq!(scene.collision_meshes[0].indices, [0, 1, 2, 3, 4, 5]);
    let first = recorded();
    assert_eq!(ids(&first), [1, 3, 4, 5, 6, 7, 8, 21, 22, 23, 24], "{first:#?}");
    assert_eq!(first[0].2, "decode: the layer could not be read");
    assert_eq!(first[6].2, "decode: the collider has no readable m_Radius");
    assert!(first[8].2.ends_with("is not a finite number"), "{first:#?}");
    assert!(first[9].2.contains("declares 4294967295 vertices"), "{first:#?}");
    assert!(first[10].2.starts_with("decode: 1 of 3 triangles"), "{first:#?}");

    // A run that reads the scene but writes no sidecar leaves the old one as it was.
    options.scene_filters = vec!["unrelated".into()];
    export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    assert_eq!(bytes, fs::read(&path).unwrap());
    assert_eq!(recorded(), first);

    // A run that writes it again, with the fields and the missing file, replaces the records.
    options.scene_filters.clear();
    let mut workspace = load(&[], true);
    export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let scene: Scene = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(scene.objects[0].layer, Some(3));
    let second = recorded();
    assert_eq!(ids(&second), [4, 5, 6, 7, 21, 22, 23, 24], "{second:#?}");
}

#[test]
fn a_model_and_a_sidecar_each_replace_only_their_own_records_of_a_shared_mesh() {
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    let shared = json!({"m_FileID": 1, "m_PathID": 20});
    // Position and colour per vertex. Broken, a colour is not a number, which only a model
    // lacks, and the second triangle indexes a missing vertex, which the sidecar lacks too.
    let mesh = |broken: bool| {
        let mut mesh = triangle();
        let mut data = Vec::new();
        for (vertex, position) in [[0_f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]].iter().enumerate() {
            let colour = if broken && vertex == 0 { f32::NAN } else { 1. };
            let values = position.iter().copied().chain([colour, 1., 1., 1.]);
            data.extend(values.flat_map(f32::to_le_bytes));
        }
        mesh["m_VertexData"] = json!({
            "m_VertexCount": 3,
            // Of the fourteen channels of the version, the fourth is the colour.
            "m_Channels": [
                {"dimension": 3}, {}, {}, {"offset": 12, "dimension": 4},
                {}, {}, {}, {}, {}, {}, {}, {}, {}, {},
            ],
            "m_DataSize": data,
        });
        if broken {
            mesh["m_SubMeshes"][0]["indexCount"] = 6.into();
            mesh["m_IndexBuffer"] = json!([0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 9, 0]);
        }
        mesh
    };
    let load = |names: &[&str], broken: bool| {
        let mut workspace = UnityWorkspaceData::new("sample".into());
        for &name in names {
            let bytes = match name {
                // The GameObject keeps the mesh from being exported as a model of its own.
                "shared.assets" => assets_file(vec![
                    (
                        ClassId::GameObject,
                        1,
                        json!({"m_Component": [{"component": to(2)}], "m_Name": "Store"}),
                    ),
                    (ClassId::Transform, 2, json!({"m_GameObject": to(1)})),
                    (ClassId::Mesh, 20, mesh(broken)),
                ]),
                "drawn.assets" => {
                    let mut objects = renderer(1, 20, &[]);
                    objects[2].2["m_Mesh"] = shared.clone();
                    assets_file_with_externals(&["shared.assets"], objects)
                }
                _ => {
                    let components = [to(2), to(3)].map(|c| json!({"component": c}));
                    let go = json!({"m_Component": components, "m_Name": "Solid"});
                    let collider = json!({"m_GameObject": to(1), "m_Mesh": shared});
                    let objects = vec![
                        (ClassId::GameObject, 1, go),
                        (ClassId::Transform, 2, json!({"m_GameObject": to(1)})),
                        (ClassId::MeshCollider, 3, collider),
                    ];
                    assets_file_with_externals(&["shared.assets"], objects)
                }
            };
            let path = format!("sample/{name}");
            ingest_bytes(&path, bytes, ContainerKind::SerializedFile, &mut workspace).unwrap();
        }
        workspace.finalize_indices();
        workspace
    };
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let all = ["shared.assets", "drawn.assets", "solid.assets"];
    // Each later run writes one of the two files that hold the mesh.
    for (second, other) in [("solid.assets", "mesh"), ("drawn.assets", "collision")] {
        let tmp = tempfile::tempdir().unwrap();
        let run = |names: &[&str], broken: bool| {
            let mut workspace = load(names, broken);
            export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
            let bytes = fs::read(tmp.path().join("assets/losses.json")).unwrap();
            let losses: Vec<devx_unity_schema::Loss> = serde_json::from_slice(&bytes).unwrap();
            let of_mesh = losses.into_iter().filter(|l| l.path_id == 20);
            of_mesh.map(|l| l.stage).collect::<Vec<_>>()
        };
        assert_eq!(run(&all, true), ["collision", "mesh"]);
        assert_eq!(run(&["shared.assets", second], true), ["collision", "mesh"], "{second}");
        // Repaired, the file that the run writes lacks nothing; the other one is as it was.
        assert_eq!(run(&["shared.assets", second], false), [other], "{second}");
    }
}

#[test]
fn particle_systems_are_typed_and_bring_what_they_use() {
    use devx_unity_schema::particle::{MinMaxCurve, ParticleRendererData, ParticleSystemData};
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    let key = |time: f32, value: f32| {
        json!({"time": time, "value": value, "inSlope": "inf", "outSlope": "inf"})
    };
    let components: Vec<_> = [2, 3, 4].map(|id| json!({"component": to(id)})).into();
    let other: Vec<_> = [11, 12].map(|id| json!({"component": to(id)})).into();
    let system = json!({
        "m_GameObject": to(1), "lengthInSec": 2.0, "looping": true,
        "InitialModule": {"startLifetime": {
            "minMaxState": 1, "scalar": 2.0,
            "maxCurve": {"m_Curve": [key(0.0, 1.0), key(0.5, 3.0)]},
        }},
        "EmissionModule": {"enabled": true, "m_Bursts": [
            {"time": 0.5, "countCurve": {"scalar": 7.0}, "cycleCount": 1, "probability": 1.0},
        ]},
        "ShapeModule": {"enabled": true, "type": 6, "m_Mesh": to(20)},
    });
    let file = assets_file(vec![
        (
            ClassId::GameObject,
            1,
            json!({"m_Component": components, "m_Name": "Fx", "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            2,
            json!({"m_GameObject": to(1), "m_Children": [to(11)],
                "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
        (ClassId::ParticleSystem, 3, system),
        (
            ClassId::ParticleSystemRenderer,
            4,
            json!({"m_GameObject": to(1), "m_RenderMode": 4, "m_Mesh": to(20),
                "m_Materials": [to(30), to(999)], "m_SortingOrder": 3}),
        ),
        (
            ClassId::GameObject,
            10,
            json!({"m_Component": other, "m_Name": "Odd", "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            11,
            json!({"m_GameObject": to(10), "m_Father": to(2),
                "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
        (
            ClassId::ParticleSystemRenderer,
            12,
            json!({"m_GameObject": to(10), "m_RenderMode": 9}),
        ),
        // No GameObject lists it.
        (ClassId::ParticleSystem, 50, json!({})),
        (ClassId::Mesh, 20, triangle()),
        (
            ClassId::Material,
            30,
            json!({"m_Name": "Glow", "m_SavedProperties": {"m_TexEnvs": [
                {"first": "_MainTex", "second": {"m_Texture": to(40),
                    "m_Scale": {"x": 1.0, "y": 1.0}}},
            ]}}),
        ),
        (
            ClassId::Texture2D,
            40,
            json!({"m_Name": "Spark", "m_Width": 2, "m_Height": 2, "m_TextureFormat": 4,
                "m_MipCount": 1, "m_ImageCount": 1, "m_CompleteImageSize": 16,
                "image data": vec![200; 16]}),
        ),
    ]);
    let source = "sample/fx.assets";
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(source, file, ContainerKind::SerializedFile, &mut workspace).unwrap();
    workspace.finalize_indices();
    let tmp = tempfile::tempdir().unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let assets = tmp.path().join("assets");
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let bytes = fs::read(assets.join(path)).unwrap();
    let scene: Scene = serde_json::from_slice(&bytes).unwrap();
    let components: BTreeMap<_, _> = scene
        .objects
        .iter()
        .flat_map(|o| &o.components)
        .map(|c| (c.id.path_id, c))
        .collect();
    let id = |path_id| ObjectId::new(source, path_id);

    let data: ParticleSystemData =
        serde_json::from_value(components[&3].extensions["particle_system"].clone()).unwrap();
    assert_eq!(data.duration, 2.0);
    let MinMaxCurve::Curve { multiplier, max } = &data.start_lifetime else {
        panic!("{:?}", data.start_lifetime);
    };
    assert_eq!((*multiplier, max.keys.len()), (2.0, 2));
    assert!(max.keys[0].out_slope.is_infinite());
    // The curve steps at its second key.
    assert_eq!(data.start_lifetime.evaluate(0.49, 0.0), 2.0);
    assert_eq!(data.start_lifetime.evaluate(0.5, 0.0), 6.0);
    let burst = &data.emission.unwrap().bursts[0];
    assert_eq!(burst.count, MinMaxCurve::Constant { value: 7.0 });
    assert_eq!(data.shape.unwrap().mesh, Some(id(20)));

    let renderer: ParticleRendererData =
        serde_json::from_value(components[&4].extensions["particle_renderer"].clone()).unwrap();
    assert_eq!(renderer.materials, [Some(id(30)), None]);
    assert_eq!(renderer.meshes, [id(20)]);
    assert_eq!(renderer.sorting_order, 3);
    assert!(!components[&12].extensions.contains_key("particle_renderer"));

    let used = scene.particle_assets.unwrap();
    assert_eq!(used.materials[0].id, id(30));
    assert_eq!(used.materials[0].name, "Glow");
    let slot = &used.materials[0].devx_material["textures"]["_MainTex"];
    assert_eq!(slot["texture"], json!(id(40)));
    assert_eq!(used.textures[0].id, id(40));
    assert!(assets.join(&used.textures[0].asset_path).is_file());
    assert_eq!(used.meshes[0].positions.len(), 3);
    assert_eq!(used.meshes[0].indices.len(), 3);
    // The mesh stores none, and none are made up for it.
    assert!(used.meshes[0].normals.is_empty());

    let found: Vec<_> = report
        .losses
        .iter()
        .filter(|l| l.class.starts_with("Particle"))
        .map(|l| (l.path_id, l.stage.as_str()))
        .collect();
    // The missing material, the unknown render mode and the system without a GameObject.
    assert_eq!(found, [(4, "particle"), (12, "particle"), (50, "sweep")]);
    let count = |class: &str| {
        let count = &report.object_counts[class];
        (count.discovered, count.written, count.lost)
    };
    assert_eq!(count("ParticleSystem"), (2, 1, 1));
    assert_eq!(count("ParticleSystemRenderer"), (2, 1, 1));
    assert_eq!(count("Mesh"), (1, 1, 0));
    assert_eq!(count("Texture2D"), (1, 1, 0));

    // A second run records the same, and writes the same sidecar.
    let again = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    assert_eq!(again.losses, report.losses);
    assert_eq!(bytes, fs::read(assets.join(path)).unwrap());
}

/// A system whose shape emits from a `MeshRenderer` and whose sheet is a list of sprites.
#[test]
fn particle_systems_bring_sprites_and_the_meshes_of_renderers() {
    use devx_unity_schema::particle::ParticleSystemData;
    use serde_json::json;
    let to = |id: i64| json!({"m_PathID": id});
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    let rect = json!({"x": 0.0, "y": 0.0, "width": 2.0, "height": 2.0});
    // A triangle with normals in the given vertex format, after the position of each vertex.
    let with_normals = |format: u8| {
        let data: Vec<u8> = [[0_f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]]
            .into_iter()
            .flat_map(|[x, y, z]| [x, y, z, 0., 0., -1.])
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut mesh = triangle();
        mesh["m_VertexData"] = json!({"m_VertexCount": 3, "m_DataSize": data, "m_Channels": [
            {"dimension": 3}, {"offset": 12, "format": format, "dimension": 3},
        ]});
        mesh
    };
    let components: Vec<_> = [2, 3, 4].map(|id| json!({"component": to(id)})).into();
    let mut objects = vec![
        (
            ClassId::GameObject,
            1,
            json!({"m_Component": components, "m_Name": "Fx", "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            2,
            json!({"m_GameObject": to(1), "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
        (
            ClassId::ParticleSystem,
            3,
            json!({
                "m_GameObject": to(1),
                "ShapeModule": {"enabled": true, "type": 13, "m_MeshRenderer": to(63)},
                "UVModule": {"enabled": true, "mode": 1, "sprites": [{"sprite": to(80)}]},
            }),
        ),
        (
            ClassId::ParticleSystemRenderer,
            4,
            json!({"m_GameObject": to(1), "m_RenderMode": 4, "m_Mesh": to(22)}),
        ),
        (ClassId::Mesh, 21, with_normals(0)),
        // No such vertex format.
        (ClassId::Mesh, 22, with_normals(200)),
        (
            ClassId::Texture2D,
            40,
            json!({"m_Name": "Sheet", "m_Width": 2, "m_Height": 2, "m_TextureFormat": 4,
                "m_MipCount": 1, "m_ImageCount": 1, "m_CompleteImageSize": 16,
                "image data": vec![200; 16]}),
        ),
        (
            ClassId::Sprite,
            80,
            json!({"m_Name": "Flake", "m_Rect": rect.clone(), "m_PixelsToUnits": 100.0,
                "m_RD": {"texture": to(40), "textureRect": rect}}),
        ),
    ];
    objects.extend(renderer(60, 21, &[]));
    let source = "sample/fx.assets";
    let mut workspace = UnityWorkspaceData::new("sample".into());
    let kind = ContainerKind::SerializedFile;
    ingest_bytes(source, assets_file(objects), kind, &mut workspace).unwrap();
    workspace.finalize_indices();
    let tmp = tempfile::tempdir().unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let report = export_bevy_project(&mut workspace, tmp.path(), &options).unwrap();
    let assets = tmp.path().join("assets");
    // The model of the mesh renderer holds the particle system, in its sidecar.
    let manifest = &report.manifest;
    let models = manifest
        .scenes
        .iter()
        .chain(&manifest.characters)
        .chain(&manifest.props)
        .filter_map(|entry| entry.hierarchy.as_ref());
    let runtime = manifest.runtime_scenes.iter().map(|entry| &entry.asset_path);
    let scene: Scene = models
        .chain(runtime)
        .map(|path| fs::read(assets.join(path)).unwrap())
        .map(|bytes| serde_json::from_slice::<Scene>(&bytes).unwrap())
        .find(|scene| scene.particle_assets.is_some())
        .unwrap();
    let system = scene
        .objects
        .iter()
        .flat_map(|o| &o.components)
        .find(|c| c.id.path_id == 3)
        .unwrap();
    let data: ParticleSystemData =
        serde_json::from_value(system.extensions["particle_system"].clone()).unwrap();
    let id = |path_id| ObjectId::new(source, path_id);
    assert_eq!(data.shape.unwrap().mesh, Some(id(21)));
    assert_eq!(data.texture_sheet.unwrap().sprites, [id(80)]);

    let used = scene.particle_assets.unwrap();
    let sprite = &used.textures[0];
    assert_eq!((&sprite.id, sprite.width, sprite.height), (&id(80), 2, 2));
    assert!(assets.join(&sprite.asset_path).is_file());
    let meshes: Vec<_> = used
        .meshes
        .iter()
        .map(|m| (m.id.path_id, m.normals.clone()))
        .collect();
    assert_eq!(meshes, [(21, vec![[0., 0., -1.]; 3]), (22, vec![])]);
    let lost: Vec<_> = report
        .losses
        .iter()
        .filter(|l| l.path_id == 22)
        .map(|l| l.reason.as_str())
        .collect();
    assert_eq!(
        lost,
        ["decode: the mesh is written without the normals that it stores"]
    );
}
