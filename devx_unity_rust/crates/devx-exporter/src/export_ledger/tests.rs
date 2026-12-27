use crate::bevy_export::{BevyExportOptions, BevyExportReport, ObjectCount, export_bevy_project};
use crate::repack::{BundleFileEntry, build_unityfs_bundle};
use devx_codecs::gltf_scene::{GltfSceneOptions, export_hierarchy_to_glb};
use devx_codecs::material_extras::{ShaderRules, TerrainRules};
use crate::runtime_scene::tests::{
    assets_file, assets_file_with_externals, binary_canvas, canvas_with, canvas_with_buttons,
    renderer, triangle, ui_particle_prefab,
};
use crate::hierarchy::{
    collect_loaded_animation_clips, discover_hierarchy_groups, export_all_hierarchies,
    export_hierarchy_glb, export_hierarchy_gltf_dir,
};
use devx_plugin_api::AssetRef;
use devx_unity_io::{
    ContainerKind, UnityWorkspaceData, WorkspaceLoadOptions, load_path, load_path_with_options,
    losses::LossScope, vfs::ingest_bytes,
};
use devx_unity_schema::{
    AnimationSidecar, Loss,
    scene::{ComponentData, Scene},
    ui::UiPanelDoc,
    unity_path_crc32,
};
use rabex::files::bundlefile::CompressionType;
use rabex::objects::ClassId;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Write, path::Path};

type Objects = Vec<(ClassId, i64, Value)>;

const DISABLED: &str = "filter: its renderer is disabled";
const UNUSED_CLIP: &str = "filter: picked as a showcase animation, but no exported model takes it";

fn to(id: i64) -> Value {
    json!({"m_PathID": id})
}

/// A GameObject at `id` with its Transform at `id + 1`.
fn node(
    id: i64,
    name: &str,
    active: bool,
    parent: i64,
    children: &[i64],
    extra: &[i64],
) -> Objects {
    let components: Vec<_> = std::iter::once(id + 1)
        .chain(extra.iter().copied())
        .map(|component| json!({"component": to(component)}))
        .collect();
    let children: Vec<_> = children.iter().map(|&child| to(child)).collect();
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    vec![
        (
            ClassId::GameObject,
            id,
            json!({"m_Component": components, "m_Name": name, "m_IsActive": active}),
        ),
        (
            ClassId::Transform,
            id + 1,
            json!({"m_GameObject": to(id), "m_Father": to(parent), "m_Children": children,
                   "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
    ]
}

fn texture(name: &str) -> Value {
    json!({"m_Name": name, "m_Width": 1, "m_Height": 1, "m_TextureFormat": 4, "m_MipCount": 1,
           "m_ImageCount": 1, "m_TextureDimension": 2, "m_CompleteImageSize": 4,
           "image data": [255, 0, 0, 255]})
}

fn material(texture: Value) -> Value {
    let env = json!({"first": "_MainTex", "second": {"m_Texture": texture}});
    json!({"m_Name": "Paint", "m_SavedProperties": {"m_TexEnvs": [env]}})
}

fn clip(name: &str, path: &str) -> Value {
    let key = |time: f32| json!({"time": time, "value": {"x": time, "y": 0.0, "z": 0.0}});
    let curve = json!({"path": path, "curve": {"m_Curve": [key(0.0), key(1.0)]}});
    json!({"m_Name": name, "m_SampleRate": 30.0, "m_PositionCurves": [curve]})
}

fn workspace(files: Vec<(&str, Vec<u8>)>) -> UnityWorkspaceData {
    let mut workspace = UnityWorkspaceData::new("sample".into());
    for (source, bytes) in files {
        ingest_bytes(source, bytes, ContainerKind::SerializedFile, &mut workspace).unwrap();
    }
    workspace.finalize_indices();
    workspace
}

fn export(
    workspace: &mut UnityWorkspaceData,
    out: &Path,
    options: &BevyExportOptions,
) -> BevyExportReport {
    export_bevy_project(workspace, out, options).unwrap()
}

fn saved(out: &Path) -> Vec<Loss> {
    serde_json::from_slice(&fs::read(out.join("assets/losses.json")).unwrap()).unwrap()
}

/// The reason of the one record of each object.
fn reasons(out: &Path) -> BTreeMap<(String, i64), String> {
    let mut found = BTreeMap::new();
    for loss in saved(out) {
        let key = (loss.source_file.clone(), loss.path_id);
        assert_eq!(
            found.insert(key, loss.reason.clone()),
            None,
            "two records: {loss:?}"
        );
    }
    found
}

fn count(report: &BevyExportReport, class: &str) -> (usize, usize, usize) {
    let ObjectCount {
        discovered,
        written,
        lost,
    } = report.object_counts.get(class).copied().unwrap_or_default();
    (discovered, written, lost)
}

fn assert_all_accounted(report: &BevyExportReport) {
    for (class, n) in &report.object_counts {
        assert_eq!(n.discovered, n.written + n.lost, "{class}: {n:?}");
    }
}

fn all() -> BevyExportOptions {
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    options.remove_limits();
    options
}

/// A Mecanim clip of one second with constant curves, each the `typeID`, `customType`,
/// attribute and node path of a binding and its value.
fn mecanim_clip(name: &str, curves: &[(i32, u8, u32, &str, &[f32])], events: Value) -> Value {
    let bindings: Vec<_> = curves
        .iter()
        .map(|&(class, custom, attribute, path, _)| {
            json!({"typeID": class, "customType": custom, "attribute": attribute,
                   "path": unity_path_crc32(path)})
        })
        .collect();
    let values: Vec<f32> = curves.iter().flat_map(|curve| curve.4).copied().collect();
    let data = json!({"m_ConstantClip": {"data": values}});
    json!({
        "m_Name": name,
        "m_SampleRate": 30.0,
        "m_MuscleClip": {"m_StopTime": 1.0, "m_LoopTime": true, "m_Clip": {"data": data}},
        "m_ClipBindingConstant": {"genericBindings": bindings},
        "m_Events": events,
    })
}

#[test]
fn what_a_model_cannot_hold_of_a_clip_is_in_a_sidecar_or_recorded() {
    let mut objects = node(1, "Hero", true, 0, &[11], &[]);
    objects.extend(node(10, "Bone", true, 2, &[], &[12]));
    let skin = json!({"m_GameObject": to(10), "m_Enabled": true, "m_Mesh": to(20)});
    objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
    let mut mesh = triangle();
    let channel = json!({"name": "smile", "nameHash": unity_path_crc32("smile"),
                         "frameIndex": 0, "frameCount": 1});
    mesh["m_Shapes"] = json!({"channels": [channel]});
    objects.push((ClassId::Mesh, 20, mesh));
    let active = unity_path_crc32("m_IsActive");
    let event = json!({"time": 0.5, "functionName": "Say", "data": "hello", "intParameter": 3});
    let walk = mecanim_clip(
        "walk",
        &[
            (4, 0, 1, "Bone", &[1.0, 2.0, 3.0]),
            (4, 0, 1, "Nowhere", &[1.0, 2.0, 3.0]),
            (1, 0, active, "Bone", &[0.0]),
            (137, 20, unity_path_crc32("smile"), "Bone", &[75.0]),
            (137, 0, 12345, "Bone", &[1.0]),
            // The clip data ends before this binding.
            (137, 0, 999, "Bone", &[]),
        ],
        json!([event]),
    );
    objects.push((ClassId::AnimationClip, 300, walk));
    // Nothing of it is a Transform curve, so no model holds it.
    let shout = mecanim_clip("shout", &[(1, 0, active, "Bone", &[1.0])], json!([event]));
    objects.push((ClassId::AnimationClip, 301, shout));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());
    assert_all_accounted(&report);
    assert_eq!(count(&report, "AnimationClip"), (2, 2, 0));

    let read = |path: &Path| -> AnimationSidecar {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    };
    let model = &report
        .manifest
        .characters
        .first()
        .unwrap_or_else(|| &report.manifest.props[0]);
    let beside = tmp
        .path()
        .join("assets")
        .join(&model.asset_path)
        .with_extension("clips.json");
    let clips = read(&beside).clips;
    assert_eq!(clips.len(), 1);
    let walk = &clips[0].clip;
    assert!(walk.loop_time);
    assert_eq!(
        (walk.stop_time, walk.binding_count, walk.tracks.len()),
        (1.0, 6, 0)
    );
    assert_eq!(clips[0].unbound_tracks.len(), 1);
    assert_eq!(
        clips[0].unbound_tracks[0].path_hash,
        unity_path_crc32("Nowhere")
    );
    assert_eq!(walk.events[0].string, "hello");
    assert_eq!(walk.events[0].int, 3);
    let curves: Vec<_> = walk
        .curves
        .iter()
        .map(|c| {
            (
                c.path.as_deref(),
                c.component.as_str(),
                c.property.as_deref(),
                c.values[0],
            )
        })
        .collect();
    assert_eq!(
        curves,
        [
            (Some("Bone"), "GameObject", Some("m_IsActive"), 0.0),
            (
                Some("Bone"),
                "SkinnedMeshRenderer",
                Some("blendShape.smile"),
                75.0
            ),
            (Some("Bone"), "SkinnedMeshRenderer", None, 1.0),
        ]
    );
    let alone = read(&tmp.path().join("assets/animations/shout.json")).clips;
    assert_eq!(alone[0].source.path_id, 301);
    assert_eq!(
        alone[0].clip.curves[0].property.as_deref(),
        Some("m_IsActive")
    );

    let found: Vec<_> = saved(tmp.path())
        .into_iter()
        .filter(|l| l.class == "AnimationClip")
        .map(|l| (l.path_id, l.stage, l.reason))
        .collect();
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found
            .iter()
            .all(|(id, stage, _)| *id == 300 && stage == "curve"),
        "{found:?}"
    );
    let reasons: Vec<_> = found.iter().map(|f| f.2.as_str()).collect();
    assert_eq!(
        reasons[0],
        "decode: 1 curves are not read: class 137 attribute 999 has no curve data"
    );
    assert!(
        reasons[1].starts_with("decode: 1 of 3 other curves are unresolved"),
        "{reasons:?}"
    );
    assert!(
        reasons[2].starts_with("filter: 1 of 2 transform curves"),
        "{reasons:?}"
    );

    // A second run over the same output keeps the records and the files.
    let report = export(&mut workspace, tmp.path(), &all());
    assert_all_accounted(&report);
    assert_eq!(
        saved(tmp.path())
            .iter()
            .filter(|l| l.stage == "curve")
            .count(),
        3
    );
    assert!(beside.is_file() && tmp.path().join("assets/animations/shout.json").is_file());
}

/// An Animator at path id 900 with the controller of one clip, which switches the node at
/// `path` on. Its GameObject is 1.
fn switching_animator(path: &str) -> Objects {
    let active = unity_path_crc32("m_IsActive");
    let switch = mecanim_clip("switch", &[(1, 0, active, path, &[1.0])], json!([]));
    vec![
        (
            ClassId::Animator,
            900,
            json!({"m_GameObject": to(1), "m_Enabled": true, "m_Controller": to(901)}),
        ),
        (
            ClassId::AnimatorController,
            901,
            json!({"m_AnimationClips": [to(902)]}),
        ),
        (ClassId::AnimationClip, 902, switch),
    ]
}

/// The path and property of the curve of the one controller clip in `components`.
fn switched(components: &[&ComponentData]) -> (Option<String>, Option<String>) {
    let mut clips = components
        .iter()
        .filter_map(|c| c.controller.as_ref())
        .flat_map(|c| c.clips.iter().flatten());
    let curve = &clips.next().unwrap().curves[0];
    assert!(clips.next().is_none());
    (curve.path.clone(), curve.property.clone())
}

fn named(path: &str) -> (Option<String>, Option<String>) {
    (Some(path.to_owned()), Some("m_IsActive".to_owned()))
}

#[test]
fn the_clips_of_controllers_in_documents_name_what_they_point_at() {
    // Without a mesh the hierarchy is a runtime document, with one it is beside a model.
    for meshed in [false, true] {
        let mut objects = node(1, "Owner", true, 0, &[11], &[900]);
        let extra: &[i64] = if meshed { &[12] } else { &[] };
        objects.extend(node(10, "Child", true, 2, &[], extra));
        if meshed {
            let skin = json!({"m_GameObject": to(10), "m_Enabled": true, "m_Mesh": to(20)});
            objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
            objects.push((ClassId::Mesh, 20, triangle()));
        }
        objects.extend(switching_animator("Child"));
        let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
        let tmp = tempfile::tempdir().unwrap();
        let report = export(&mut workspace, tmp.path(), &all());
        assert_all_accounted(&report);

        let assets = tmp.path().join("assets");
        let path = match report.manifest.runtime_scenes.first() {
            Some(entry) => assets.join(&entry.asset_path),
            None => {
                let model = report.manifest.characters.iter();
                let model = model.chain(&report.manifest.props).next().unwrap();
                assets.join(&model.asset_path).with_extension("unity.json")
            }
        };
        assert_eq!(report.manifest.runtime_scenes.is_empty(), meshed);
        let scene: Scene = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let components: Vec<_> = scene.objects.iter().flat_map(|o| &o.components).collect();
        assert_eq!(switched(&components), named("Child"), "meshed: {meshed}");
    }

    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("Canvas.assets");
    let canvas = canvas_with(1, &[900], switching_animator("Button"));
    fs::write(&input, canvas).unwrap();
    let mut workspace = load_path(input).unwrap();
    let out = tmp.path().join("export");
    let report = export(&mut workspace, &out, &all());
    assert_all_accounted(&report);
    let panel = &report.manifest.ui_panels[0];
    let bytes = fs::read(out.join("assets").join(&panel.asset_path)).unwrap();
    let panel: UiPanelDoc = serde_json::from_slice(&bytes).unwrap();
    let components: Vec<_> = panel.root.components.iter().collect();
    assert_eq!(switched(&components), named("Button"));
}

#[test]
fn an_export_without_a_ledger_lists_what_a_model_and_its_sidecar_do_not_hold() {
    let mut objects = node(1, "Hero", true, 0, &[11], &[]);
    objects.extend(node(10, "Bone", true, 2, &[], &[12]));
    let skin = json!({"m_GameObject": to(10), "m_Enabled": true, "m_Mesh": to(20)});
    objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
    objects.push((ClassId::Mesh, 20, triangle()));
    let walk = mecanim_clip(
        "walk",
        &[
            (4, 0, 1, "Bone", &[1.0, 2.0, 3.0]),
            (4, 0, 1, "Nowhere", &[1.0, 2.0, 3.0]),
            (137, 0, 12345, "Bone", &[1.0]),
        ],
        json!([]),
    );
    objects.push((ClassId::AnimationClip, 300, walk));
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let roots: Vec<AssetRef> = discover_hierarchy_groups(&workspace, None)
        .into_iter()
        .flat_map(|group| group.roots)
        .collect();
    let clips = collect_loaded_animation_clips(&workspace);
    let options = GltfSceneOptions::default();

    let lost = |model: &Path| -> Vec<(i64, String, String)> {
        assert!(model.with_extension("clips.json").is_file(), "{model:?}");
        let path = model.with_extension("clips.losses.json");
        let losses: Vec<Loss> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        losses
            .into_iter()
            .map(|l| {
                let kind = l.reason.split_once(" (").map_or(&*l.reason, |r| r.0);
                (l.path_id, l.stage, kind.to_owned())
            })
            .collect()
    };
    let curve = |reason: &str| (300, "curve".to_owned(), reason.to_owned());
    let expected = [
        curve("decode: 1 of 1 other curves are unresolved"),
        curve("filter: 1 of 2 transform curves address no node of an exported model that plays the clip"),
    ];

    let tmp = tempfile::tempdir().unwrap();
    let glb = tmp.path().join("one.glb");
    export_hierarchy_glb(&workspace, &roots, &clips, &glb, &options).unwrap();
    assert_eq!(lost(&glb), expected);

    let gltf = tmp.path().join("two.gltf");
    export_hierarchy_gltf_dir(&workspace, &roots, &clips, &gltf, &options).unwrap();
    assert_eq!(lost(&gltf), expected);

    let all_dir = tmp.path().join("all");
    let reports = export_all_hierarchies(&workspace, &all_dir, None, None, true, &options).unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(lost(&reports[0].output_path), expected);
}

#[test]
fn inactive_objects_are_in_a_model_only_when_asked_for() {
    // A root with one active and one inactive child, each with a mesh.
    let mut objects = node(1, "Part", true, 0, &[11, 21], &[]);
    for (first, name, active) in [(10, "Level1", true), (20, "Level2", false)] {
        let mut level = renderer(first, 100 + first, &[]);
        level[0].2["m_Name"] = name.into();
        level[0].2["m_IsActive"] = active.into();
        level[1].2["m_Father"] = to(2);
        objects.extend(level);
        objects.push((ClassId::Mesh, 100 + first, triangle()));
    }
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);

    for (include_inactive, names, meshes) in [
        (false, vec!["Part", "Level1"], (2, 1, 1)),
        (true, vec!["Part", "Level1", "Level2"], (2, 2, 0)),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let mut options = all();
        options.include_inactive = include_inactive;
        let report = export(&mut workspace, tmp.path(), &options);
        assert_all_accounted(&report);
        assert_eq!(count(&report, "Mesh"), meshes);
        let model = &report.manifest.props[0];
        assert_eq!(model.mesh_count, meshes.1);
        let glb = fs::read(tmp.path().join("assets").join(&model.asset_path)).unwrap();
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let gltf: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        let found: Vec<_> = gltf["nodes"].as_array().unwrap().iter().map(|n| &n["name"]).collect();
        assert_eq!(found, names);
    }
}

#[test]
fn every_discovered_object_is_written_or_recorded() {
    let mut objects = renderer(1, 100, &[50]);
    // A disabled renderer, an inactive child, and a MeshFilter without a renderer.
    let mut disabled = renderer(10, 101, &[]);
    disabled[3].2["m_Enabled"] = false.into();
    objects.extend(disabled);
    objects.extend(node(20, "Parent", true, 0, &[31], &[]));
    let mut inactive = renderer(30, 102, &[]);
    inactive[0].2["m_IsActive"] = false.into();
    inactive[1].2["m_Father"] = to(21);
    objects.extend(inactive);
    objects.extend(node(40, "Bare", true, 0, &[], &[42]));
    objects.push((
        ClassId::MeshFilter,
        42,
        json!({"m_GameObject": to(40), "m_Mesh": to(103)}),
    ));
    // Two levels of detail.
    objects.extend(node(60, "Levels", true, 0, &[71, 81], &[62]));
    for (first, mesh) in [(70, 105), (80, 106)] {
        let mut level = renderer(first, mesh, &[]);
        level[1].2["m_Father"] = to(61);
        objects.extend(level);
    }
    let lods: Vec<_> = [73, 83]
        .map(|id| json!({"renderers": [{"renderer": to(id)}]}))
        .into();
    objects.push((
        ClassId::LODGroup,
        62,
        json!({"m_GameObject": to(60), "m_Enabled": true, "m_LODs": lods}),
    ));
    for id in 100..=106 {
        objects.push((ClassId::Mesh, id, triangle()));
    }
    let mut paint = material(to(200));
    let env = json!({"first": "_DetailMask", "second": {"m_Texture": to(202)}});
    paint["m_SavedProperties"]["m_TexEnvs"]
        .as_array_mut()
        .unwrap()
        .push(env);
    objects.push((ClassId::Material, 50, paint));
    objects.push((ClassId::Texture2D, 202, texture("Mask")));
    objects.push((ClassId::Texture2D, 200, texture("Used")));
    objects.push((ClassId::Texture2D, 201, texture("Unused")));
    objects.push((ClassId::AnimationClip, 300, clip("walk", "Bone")));
    objects.push((ClassId::AnimationClip, 301, clip("", "Bone")));
    objects.push((ClassId::AudioClip, 400, json!({"m_Name": "Sound"})));
    objects.push((ClassId::Font, 500, json!({"m_Name": "Letters"})));
    objects.push((ClassId::Sprite, 600, json!({"m_Name": "Icon"})));

    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let options = BevyExportOptions {
        assets_only: true,
        max_audio: Some(0),
        max_fonts: Some(0),
        max_ui_sprites: Some(0),
        ..Default::default()
    };
    let report = export(&mut workspace, tmp.path(), &options);

    assert_all_accounted(&report);
    assert_eq!(count(&report, "Mesh"), (7, 2, 5));
    assert_eq!(count(&report, "Texture2D"), (3, 1, 2));
    assert_eq!(count(&report, "AnimationClip"), (2, 0, 2));
    assert_eq!(count(&report, "AudioClip"), (1, 0, 1));
    assert_eq!(count(&report, "Font"), (1, 0, 1));
    assert_eq!(count(&report, "Sprite"), (1, 0, 1));
    let found: Vec<_> = reasons(tmp.path())
        .into_iter()
        .map(|((_, id), reason)| (id, reason))
        .collect();
    let expected = [
        (101, DISABLED),
        (102, "filter: only used under an inactive GameObject"),
        (103, "filter: its MeshFilter has no MeshRenderer"),
        (104, "filter: no exported hierarchy draws it"),
        (106, "filter: a LOD1+ renderer; only LOD0 is exported"),
        (201, "filter: no exported material, sprite or panel uses it"),
        (
            202,
            "filter: a material holds it in `_DetailMask`, which is not exported",
        ),
        (300, UNUSED_CLIP),
        // The unnamed clip is tried against the model in its file, which says more.
        (
            301,
            "filter: none of its transform curves binds to a node of an exported model",
        ),
        (400, "cap: max_audio=0 reached"),
        (500, "cap: max_fonts=0 reached"),
        (600, "cap: max_ui_sprites=0 reached"),
    ];
    assert_eq!(found, expected.map(|(id, reason)| (id, reason.to_owned())));
}

#[test]
fn media_that_is_filtered_or_does_not_decode_is_recorded() {
    let objects = vec![
        (ClassId::AudioClip, 400, json!({"m_Name": "Sound"})),
        (ClassId::Font, 500, json!({"m_Name": "Letters"})),
        (ClassId::Sprite, 600, json!({"m_Name": "Icon"})),
    ];
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let mut options = all();
    options.audio_filters = vec!["music".into()];
    options.ui_sprite_filters = vec!["button".into()];
    let report = export(&mut workspace, tmp.path(), &options);
    assert_all_accounted(&report);
    let found = reasons(tmp.path());
    let at = |id| found[&("sample/a.assets".to_owned(), id)].as_str();
    assert_eq!(at(400), "filter: no --audio filter matches");
    assert_eq!(at(600), "filter: no --ui-sprite filter matches");

    // Without the filters each of them is tried, and none can be decoded.
    let report = export(&mut workspace, tmp.path(), &all());
    assert_all_accounted(&report);
    let found: Vec<_> = saved(tmp.path())
        .into_iter()
        .map(|l| (l.path_id, l.stage, l.reason.starts_with("decode: ")))
        .collect();
    let expected = [(400, "audio"), (500, "font"), (600, "ui_sprite")];
    assert_eq!(
        found,
        expected.map(|(id, stage)| (id, stage.to_owned(), true))
    );
}

#[test]
fn panels_left_out_or_cut_short_are_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("Canvas.assets");
    fs::write(&input, binary_canvas()).unwrap();
    let mut workspace = load_path(input).unwrap();
    let out = tmp.path().join("export");
    let panel = |options: &BevyExportOptions, workspace: &mut UnityWorkspaceData| {
        export(workspace, &out, options);
        // The panel's root GameObject is 1 and its Canvas, the candidate, is 11.
        saved(&out)
            .into_iter()
            .filter(|l| l.path_id == 1 || l.path_id == 11)
            .map(|l| (l.stage, l.reason))
            .collect::<Vec<_>>()
    };
    let record = |stage: &str, reason: &str| vec![(stage.to_owned(), reason.to_owned())];
    let base = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };

    let mut options = base.clone();
    options.max_ui_panels = Some(0);
    let found = panel(&options, &mut workspace);
    let not_examined = "cap: max_ui_panels=0 reached, so this candidate was not examined";
    assert_eq!(found, record("ui_panel", not_examined));

    let mut options = base.clone();
    options.ui_panel_filters = vec!["shop".into()];
    let found = panel(&options, &mut workspace);
    assert_eq!(
        found,
        record("ui_panel", "filter: no --ui-panel filter matches")
    );

    // Nothing that can be drawn is within the limit.
    let cut = "cap: the panel node limit was reached";
    let mut options = base.clone();
    options.max_ui_nodes = Some(1);
    assert_eq!(panel(&options, &mut workspace), record("ui_panel", cut));

    assert_eq!(panel(&all(), &mut workspace), []);

    // One of two buttons is within the limit.
    let input = tmp.path().join("Buttons.assets");
    fs::write(&input, canvas_with_buttons(2)).unwrap();
    let mut buttons = load_path(input).unwrap();
    let cut_out = tmp.path().join("cut-export");
    let mut options = base.clone();
    options.max_ui_nodes = Some(2);
    let report = export(&mut buttons, &cut_out, &options);
    assert_eq!(report.manifest.ui_panels.len(), 1);
    let found: Vec<_> = saved(&cut_out)
        .into_iter()
        .filter(|l| l.stage == "ui_nodes")
        .map(|l| (l.path_id, l.reason))
        .collect();
    assert_eq!(found, [(1, cut.to_owned())]);
    export(&mut buttons, &cut_out, &all());
    assert!(saved(&cut_out).iter().all(|l| l.stage != "ui_nodes"));

    // Two panels where one may be written.
    let two = tmp.path().join("two");
    fs::create_dir(&two).unwrap();
    for name in ["A.assets", "B.assets"] {
        fs::write(two.join(name), binary_canvas()).unwrap();
    }
    let mut workspace = load_path(two).unwrap();
    let mut options = base;
    options.max_ui_panels = Some(1);
    let out = tmp.path().join("two-export");
    let report = export(&mut workspace, &out, &options);
    assert_eq!(report.manifest.ui_panels.len(), 1);
    let dropped: Vec<_> = saved(&out)
        .into_iter()
        .filter(|l| l.stage == "ui_panel")
        .map(|l| (l.path_id, l.reason))
        .collect();
    assert_eq!(dropped, [(1, "cap: max_ui_panels=1 reached".to_owned())]);
}

#[test]
fn all_lifts_the_showcase_clip_limits_and_picking_by_name() {
    // A skinned model with one bone.
    let mut objects = node(1, "Hero", true, 0, &[11], &[]);
    objects.extend(node(10, "Bone", true, 2, &[], &[12]));
    let skin = json!({"m_GameObject": to(10), "m_Enabled": true, "m_Mesh": to(20)});
    objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
    objects.push((ClassId::Mesh, 20, triangle()));
    // One more named clip than the showcase takes, an unnamed one and one that binds nowhere.
    for id in 0..81 {
        objects.push((
            ClassId::AnimationClip,
            1000 + id,
            clip(&format!("clip{id:02}"), "Bone"),
        ));
    }
    objects.push((ClassId::AnimationClip, 2000, clip("", "Bone")));
    objects.push((ClassId::AnimationClip, 2001, clip("lost", "Nowhere")));
    let ui = vec![(ClassId::AnimationClip, 3000, clip("fade", "Bone"))];
    let mut workspace = workspace(vec![
        ("sample/a.assets", assets_file(objects)),
        ("sample/panel.assets", assets_file(ui)),
    ]);
    let tmp = tempfile::tempdir().unwrap();

    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    let report = export(&mut workspace, tmp.path(), &options);
    assert_all_accounted(&report);
    assert_eq!(count(&report, "AnimationClip"), (84, 80, 4));
    let found: Vec<_> = saved(tmp.path())
        .into_iter()
        .filter(|l| l.class == "AnimationClip")
        .map(|l| l.reason)
        .collect();
    assert!(
        found.contains(&"cap: over the showcase clip limit (80, 64 from animation bundles)".into()),
        "{found:?}"
    );
    let ui_reason = "filter: clips of UI bundles are not showcase animations";
    assert!(found.contains(&ui_reason.into()), "{found:?}");

    let report = export(&mut workspace, tmp.path(), &all());
    assert_all_accounted(&report);
    assert_eq!(count(&report, "AnimationClip"), (84, 83, 1));
    let found = reasons(tmp.path());
    assert_eq!(
        found[&("sample/a.assets".to_owned(), 2001)],
        "filter: it binds to no node below the root of an exported model"
    );
}

#[test]
fn all_loads_the_bundles_that_no_name_pattern_picks() {
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, triangle()));
    let entry = BundleFileEntry {
        name: "CAB-test".into(),
        bytes: assets_file(objects),
        is_serialized_file: true,
    };
    let bundle = build_unityfs_bundle("2021.3.23f1", &[entry], CompressionType::None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let apk = tmp.path().join("sample.apk");
    let mut zip = zip::ZipWriter::new(fs::File::create(&apk).unwrap());
    let stored = zip::write::SimpleFileOptions::default();
    zip.start_file("assets/zzz/unmatched.ab", stored).unwrap();
    zip.write_all(&bundle).unwrap();
    zip.finish().unwrap();
    let load = || {
        let options = WorkspaceLoadOptions {
            lazy_bundle_threshold_bytes: 0,
        };
        load_path_with_options(&apk, options).unwrap()
    };

    let out = tmp.path().join("export");
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    export(&mut load(), &out, &options);
    let not_loaded = "filter: not selected for loading by the name patterns, filters or limits";
    let found = saved(&out);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].class.as_str(), found[0].reason.as_str()),
        ("AssetBundle", not_loaded)
    );

    let report = export(&mut load(), &out, &all());
    assert_eq!(count(&report, "Mesh"), (1, 1, 0));
    assert_eq!(saved(&out), []);
}

#[test]
fn a_later_run_clears_the_cap_record_of_a_runtime_scene() {
    let objects = node(1, "Empty", true, 0, &[], &[]);
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let mut none = BevyExportOptions {
        assets_only: true,
        max_scenes: Some(0),
        ..Default::default()
    };
    export(&mut workspace, tmp.path(), &none);
    let found = saved(tmp.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].reason, "cap: max_scenes=0 reached");

    let report = export(&mut workspace, tmp.path(), &all());
    assert_eq!(report.manifest.runtime_scenes.len(), 1);
    assert_eq!(saved(tmp.path()), []);

    // The scene stays exported when a later run does not write it. Without `exports.json`, as
    // after an export by an earlier version, only the manifest says so.
    fs::remove_file(tmp.path().join("assets/exports.json")).unwrap();
    none.scene_filters = vec!["nothing".into()];
    export(&mut workspace, tmp.path(), &none);
    assert_eq!(saved(tmp.path()), []);
}

#[test]
fn a_partial_rerun_does_not_report_exported_objects_as_lost() {
    let mut objects = renderer(1, 20, &[30]);
    objects.push((ClassId::Mesh, 20, triangle()));
    objects.push((ClassId::Material, 30, material(to(40))));
    objects.push((ClassId::Texture2D, 40, texture("Used")));
    objects.push((ClassId::AudioClip, 400, json!({"m_Name": "Sound"})));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    export(&mut workspace, tmp.path(), &all());
    let first = saved(tmp.path());
    assert_eq!(first.iter().map(|l| l.path_id).collect::<Vec<_>>(), [400]);

    let narrow = BevyExportOptions {
        assets_only: true,
        max_props: Some(0),
        max_characters: Some(0),
        max_audio: Some(0),
        ..Default::default()
    };
    let report = export(&mut workspace, tmp.path(), &narrow);
    assert_all_accounted(&report);
    assert_eq!(count(&report, "Mesh"), (1, 1, 0));
    assert_eq!(count(&report, "Texture2D"), (1, 1, 0));
    let second = saved(tmp.path());
    assert!(
        second.iter().all(|l| l.path_id != 20 && l.path_id != 40),
        "{second:?}"
    );
    // The failure to decode the audio clip is not replaced by this run's cap.
    assert!(second.contains(&first[0]), "{second:?}");
}

#[test]
fn a_later_run_clears_the_records_of_repaired_assets() {
    let scene = |mesh: Value| {
        let mut objects = renderer(1, 20, &[]);
        objects.extend(renderer(5, 21, &[]));
        objects.push((ClassId::Mesh, 20, triangle()));
        objects.push((ClassId::Mesh, 21, mesh));
        workspace(vec![("sample/a.assets", assets_file(objects))])
    };
    let tmp = tempfile::tempdir().unwrap();
    export(&mut scene(json!({"m_Name": "Broken"})), tmp.path(), &all());
    let found = saved(tmp.path());
    assert_eq!(
        found
            .iter()
            .map(|l| (l.path_id, l.stage.as_str()))
            .collect::<Vec<_>>(),
        [(21, "mesh")]
    );

    export(&mut scene(triangle()), tmp.path(), &all());
    assert_eq!(saved(tmp.path()), []);
}

#[test]
fn files_that_do_not_parse_are_recorded_until_they_do() {
    let good = assets_file(vec![(ClassId::Mesh, 20, triangle())]);
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("half.assets"), &good[..64]).unwrap();
    fs::write(input.join("broken.ab"), b"UnityFS\0\0\0\0\x07garbage").unwrap();
    let out = tmp.path().join("export");
    export(&mut load_path(&input).unwrap(), &out, &all());
    let found: Vec<_> = saved(&out)
        .into_iter()
        .map(|l| {
            (
                l.source_file,
                l.class,
                l.stage,
                l.reason.starts_with("decode: "),
            )
        })
        .collect();
    let expected = ["broken.ab", "half.assets"];
    assert_eq!(
        found,
        expected.map(|name| (name.to_owned(), "File".to_owned(), "load".to_owned(), true))
    );

    fs::remove_file(input.join("broken.ab")).unwrap();
    fs::write(input.join("half.assets"), &good).unwrap();
    export(&mut load_path(&input).unwrap(), &out, &all());
    let found = saved(&out);
    assert!(
        !found
            .iter()
            .any(|l| l.source_file == "half.assets" && l.class == "File"),
        "{found:?}"
    );
}

#[test]
fn a_missing_reference_names_the_external_file_and_the_expected_class() {
    let mut objects = renderer(1, 42, &[]);
    objects[2].2["m_Mesh"] = json!({"m_FileID": 1, "m_PathID": 42});
    let external = "archive:/CAB-other/CAB-other";
    let file = assets_file_with_externals(&[external], objects);
    let tmp = tempfile::tempdir().unwrap();
    export(
        &mut workspace(vec![("sample/a.assets", file.clone())]),
        tmp.path(),
        &all(),
    );
    let found = saved(tmp.path());
    let reference = found
        .iter()
        .find(|l| l.stage == "reference")
        .expect("a reference record");
    assert_eq!(
        (
            reference.source_file.as_str(),
            reference.path_id,
            reference.class.as_str()
        ),
        (external, 42, "Mesh")
    );

    // With the external file loaded the reference resolves.
    let other = assets_file(vec![(ClassId::Mesh, 42, triangle())]);
    let mut both = workspace(vec![("sample/a.assets", file), (external, other)]);
    export(&mut both, tmp.path(), &all());
    let found = saved(tmp.path());
    assert!(found.iter().all(|l| l.stage != "reference"), "{found:?}");
}

#[test]
fn a_recovered_oversized_texture_is_not_damage() {
    let mut big = texture("Big");
    let side = 2100;
    big["m_Width"] = side.into();
    big["m_Height"] = side.into();
    big["m_CompleteImageSize"] = (side * side * 4).into();
    big["image data"] = (side * side * 4).into();
    let mut objects = renderer(1, 20, &[30]);
    objects.push((ClassId::Mesh, 20, triangle()));
    objects.push((ClassId::Material, 30, material(to(40))));
    objects.push((ClassId::Texture2D, 40, big));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());
    assert_eq!(count(&report, "Texture2D"), (1, 1, 0));
    assert_eq!(saved(tmp.path()), []);
}

/// The mesh `path_id` of the only file of `workspace`, decoded.
fn decoded(workspace: &UnityWorkspaceData, path_id: i64) -> devx_plugin_api::DecodedMesh {
    let (loaded, info) = workspace.object_info(0, path_id).unwrap();
    let object = devx_unity_io::read_object(loaded, info).unwrap();
    devx_codecs::mesh::decode_mesh(&object, "2021.3.23f1", &workspace.streams).unwrap()
}

#[test]
fn a_mesh_with_more_than_a_million_bytes_of_buffers_is_read_whole() {
    // 1.2 MB of vertex data and 1.2 MB of 32-bit indices. The vertex data follows the indices.
    let vertices: Vec<u8> = (0..100_000)
        .flat_map(|i| [i as f32, (i % 2) as f32, 1.0])
        .flat_map(f32::to_le_bytes)
        .collect();
    let indices: Vec<u8> = (0..300_000_u32)
        .flat_map(|i| (i % 100_000).to_le_bytes())
        .collect();
    assert_eq!((vertices.len(), indices.len()), (1_200_000, 1_200_000));
    let mut mesh = triangle();
    mesh["m_IndexFormat"] = 1.into();
    mesh["m_SubMeshes"] = json!([{"indexCount": 300_000, "vertexCount": 100_000}]);
    mesh["m_IndexBuffer"] = indices.into();
    mesh["m_VertexData"]["m_VertexCount"] = 100_000.into();
    mesh["m_VertexData"]["m_DataSize"] = vertices.into();
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, mesh));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());

    assert_eq!(count(&report, "Mesh"), (1, 1, 0));
    assert_eq!(saved(tmp.path()), []);
    let mesh = decoded(&workspace, 20);
    assert_eq!((mesh.positions.len(), mesh.indices.len()), (100_000, 300_000));
    assert_eq!(mesh.positions.last(), Some(&[99_999.0, 1.0, 1.0]));
    assert_eq!(mesh.indices.last(), Some(&99_999));
}

/// A triangle whose vertices are in a stream that nothing loaded holds.
fn mesh_without_its_vertex_data() -> Value {
    let mut mesh = triangle();
    mesh["m_VertexData"]["m_DataSize"] = json!([]);
    mesh["m_StreamData"] = json!({"path": "archive:/CAB-gone/CAB-gone.resS", "size": 36});
    mesh
}

#[test]
fn a_mesh_without_its_vertex_data_is_lost_instead_of_zeroed() {
    let mesh = mesh_without_its_vertex_data();
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, mesh));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());

    assert_eq!(count(&report, "Mesh"), (1, 0, 1));
    let found = saved(tmp.path());
    let lost = found.iter().find(|l| l.path_id == 20).expect("a mesh record");
    assert_eq!(lost.stage, "mesh");
    assert!(
        lost.reason.starts_with("decode: ")
            && lost.reason.contains("declares 3 vertices")
            && !lost.is_cap_or_filter(),
        "{lost:?}"
    );
}

#[test]
fn a_mesh_with_an_unknown_position_format_is_lost_instead_of_zeroed() {
    let mut mesh = triangle();
    mesh["m_VertexData"]["m_Channels"] = json!([{"dimension": 3, "format": 12}]);
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, mesh));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());

    assert_eq!(count(&report, "Mesh"), (1, 0, 1));
    let found = saved(tmp.path());
    let lost = found.iter().find(|l| l.path_id == 20).expect("a mesh record");
    assert_eq!(lost.stage, "mesh");
    assert!(
        lost.reason.starts_with("decode: ")
            && lost.reason.contains("holds only 0 positions")
            && !lost.is_cap_or_filter(),
        "{lost:?}"
    );
}

#[test]
fn a_lost_skinned_mesh_does_not_take_its_model_with_it() {
    // A good prop mesh on the root and a skinned child whose mesh cannot be read.
    let mut objects = renderer(1, 20, &[]);
    objects[1].2["m_Children"] = json!([to(11)]);
    objects.extend(node(10, "Skin", true, 2, &[], &[12]));
    let skin = json!({"m_GameObject": to(10), "m_Enabled": true, "m_Mesh": to(21)});
    objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
    objects.push((ClassId::Mesh, 20, triangle()));
    objects.push((ClassId::Mesh, 21, mesh_without_its_vertex_data()));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());

    assert_all_accounted(&report);
    assert_eq!(count(&report, "Mesh"), (2, 1, 1));
    let found = saved(tmp.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].path_id, found[0].stage.as_str()), (21, "mesh"));
    let models: Vec<_> = fs::read_dir(tmp.path().join("assets/models"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    for extension in ["glb", "json"] {
        let written = |path: &&std::path::PathBuf| path.extension().is_some_and(|e| e == extension);
        assert_eq!(models.iter().filter(written).count(), 1, "{models:?}");
    }
}

#[test]
fn a_lost_standalone_mesh_root_does_not_take_the_others_with_it() {
    let objects = vec![
        (ClassId::Mesh, 20, mesh_without_its_vertex_data()),
        (ClassId::Mesh, 21, triangle()),
    ];
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let export = |ids: &[i64]| {
        let roots: Vec<_> = ids
            .iter()
            .map(|&path_id| AssetRef {
                file_index: 0,
                path_id,
            })
            .collect();
        export_hierarchy_to_glb(&workspace, &roots, &[], &Default::default())
    };

    let (_, summary) = export(&[20, 21]).unwrap();
    assert_eq!(summary.mesh_count, 1);
    assert_eq!(
        summary.written,
        [AssetRef {
            file_index: 0,
            path_id: 21
        }]
    );
    // With no other root, the export fails for the reason that the mesh did.
    let error = export(&[20]).err().unwrap().to_string();
    assert!(error.contains("declares 3 vertices"), "{error}");
}

/// A triangle that stores a tangent, a colour and UV0 to UV3, interleaved in one stream. The
/// tangents are in stream `tangent_stream`, which holds no data unless it is stream 0.
fn mesh_with_every_attribute(tangent_stream: u8) -> Value {
    // Float32 is format 0 and UNorm8 is format 2.
    let channel = |offset: u8, format: u8, dimension: u8| {
        json!({"stream": 0, "offset": offset, "format": format, "dimension": dimension})
    };
    let mut channels = vec![
        channel(0, 0, 3),
        channel(12, 0, 3),
        channel(24, 0, 4),
        channel(40, 2, 4),
        channel(44, 0, 2),
        channel(52, 0, 2),
        channel(60, 0, 2),
        channel(68, 0, 2),
    ];
    channels[2]["stream"] = tangent_stream.into();
    channels.resize(14, json!({}));
    let positions = [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let tangents = [[1.0_f32, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, -1.0], [0.6, 0.8, 0.0, -1.0]];
    let colors = [[255_u8, 0, 0, 255], [0, 255, 0, 51], [0, 0, 255, 0]];
    let mut data = Vec::new();
    for vertex in 0..3 {
        let floats = |values: &[f32]| -> Vec<u8> {
            values.iter().flat_map(|f| f.to_le_bytes()).collect()
        };
        data.extend(floats(&positions[vertex]));
        data.extend(floats(&[0.0, 0.0, 1.0]));
        data.extend(floats(&tangents[vertex]));
        data.extend(colors[vertex]);
        for set in 0..4_u8 {
            data.extend(floats(&[f32::from(set), 0.25]));
        }
    }
    let mut mesh = triangle();
    mesh["m_VertexData"]["m_Channels"] = channels.into();
    mesh["m_VertexData"]["m_DataSize"] = data.into();
    mesh
}

/// The JSON and binary chunks of the GLB of the mesh `path_id` of the only file of `workspace`.
fn mesh_glb(workspace: &UnityWorkspaceData, path_id: i64) -> (Value, Vec<u8>) {
    let root = AssetRef {
        file_index: 0,
        path_id,
    };
    let (glb, _) = export_hierarchy_to_glb(workspace, &[root], &[], &Default::default()).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    (json, glb[28 + json_len..].to_vec())
}

/// The floats of the attribute `name` of the first primitive, one array per vertex.
fn floats<const N: usize>((json, bin): &(Value, Vec<u8>), name: &str) -> Vec<[f32; N]> {
    let attribute = &json["meshes"][0]["primitives"][0]["attributes"][name];
    let accessor = &json["accessors"][attribute.as_u64().unwrap() as usize];
    assert_eq!(accessor["componentType"], 5126, "{name}");
    assert_eq!(accessor["type"], format!("VEC{N}"), "{name}");
    let view = &json["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
    let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let count = accessor["count"].as_u64().unwrap() as usize;
    bin[offset..offset + count * N * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&bytes| f32::from_le_bytes(bytes))
        .collect::<Vec<_>>()
        .as_chunks::<N>()
        .0
        .to_vec()
}

fn attribute_names(json: &Value) -> Vec<&str> {
    let attributes = json["meshes"][0]["primitives"][0]["attributes"].as_object();
    let mut names: Vec<_> = attributes.unwrap().keys().map(String::as_str).collect();
    names.sort_unstable();
    names
}

#[test]
fn a_model_keeps_tangents_colours_and_every_uv_set() {
    let objects = vec![(ClassId::Mesh, 20, mesh_with_every_attribute(0))];
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let glb = mesh_glb(&workspace, 20);

    assert_eq!(
        attribute_names(&glb.0),
        [
            "COLOR_0",
            "NORMAL",
            "POSITION",
            "TANGENT",
            "TEXCOORD_0",
            "TEXCOORD_1",
            "TEXCOORD_2",
            "TEXCOORD_3"
        ]
    );
    // X is mirrored with the positions, and the mirror flips the handedness.
    assert_eq!(
        floats::<4>(&glb, "TANGENT"),
        [[-1.0, 0.0, 0.0, -1.0], [0.0, 1.0, 0.0, 1.0], [-0.6, 0.8, 0.0, 1.0]]
    );
    assert_eq!(
        floats::<4>(&glb, "COLOR_0"),
        [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.2], [0.0, 0.0, 1.0, 0.0]]
    );
    for set in 0..4_u8 {
        let uvs = floats::<2>(&glb, &format!("TEXCOORD_{set}"));
        assert_eq!(uvs, [[f32::from(set), 0.75]; 3]);
    }
}

/// One vertex channel of a test mesh: slot, stream, format, dimension and the bytes of each of
/// the three vertices.
type TestChannel = (usize, u8, u8, u8, [Vec<u8>; 3]);

/// A channel of Float32 values in stream 0.
fn float_channel<const N: usize>(slot: usize, values: [[f32; N]; 3]) -> TestChannel {
    let bytes = values.map(|v| v.iter().flat_map(|f| f.to_le_bytes()).collect());
    (slot, 0, 0, N as u8, bytes)
}

/// A triangle whose vertex data has `slots` channel slots, of which `used` are stored, in slot
/// order. Positions and normals are added.
fn mesh_with_channels(slots: usize, used: &[TestChannel]) -> Value {
    let mut all = vec![
        float_channel(0, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
        float_channel(1, [[0.0, 0.0, 1.0]; 3]),
    ];
    all.extend_from_slice(used);
    let mut channels = vec![json!({}); slots];
    let mut data = Vec::new();
    for stream in 0..=all.iter().map(|c| c.1).max().unwrap() {
        data.resize(data.len().next_multiple_of(16), 0_u8);
        let in_stream: Vec<_> = all.iter().filter(|c| c.1 == stream).collect();
        let mut offset = 0;
        for &&(slot, _, format, dimension, ref bytes) in &in_stream {
            channels[slot] = json!({
                "stream": stream, "offset": offset, "format": format, "dimension": dimension
            });
            offset += bytes[0].len();
        }
        for vertex in 0..3 {
            data.extend(in_stream.iter().flat_map(|c| c.4[vertex].iter().copied()));
        }
    }
    let mut mesh = triangle();
    mesh["m_VertexData"]["m_Channels"] = channels.into();
    mesh["m_VertexData"]["m_DataSize"] = data.into();
    mesh
}

#[test]
fn colours_are_opaque_clamped_and_a_missing_lower_uv_set_is_zero() {
    let mesh = mesh_with_channels(
        14,
        &[
            float_channel(3, [[2.0, -1.0, 0.5], [0.25, 1.5, 0.0], [0.0, 0.0, 9.0]]),
            float_channel(4, [[0.0, 0.25]; 3]),
            float_channel(6, [[2.0, 0.25]; 3]),
        ],
    );
    let objects = vec![(ClassId::Mesh, 20, mesh)];
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let glb = mesh_glb(&workspace, 20);

    assert_eq!(
        floats::<4>(&glb, "COLOR_0"),
        [[1.0, 0.0, 0.5, 1.0], [0.25, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]]
    );
    assert_eq!(floats::<2>(&glb, "TEXCOORD_1"), [[0.0, 0.0]; 3]);
    assert_eq!(floats::<2>(&glb, "TEXCOORD_2"), [[2.0, 0.75]; 3]);
    assert!(!attribute_names(&glb.0).contains(&"TEXCOORD_3"));
}

/// Unity 4 has six channel slots and Unity 5 to 2017 have eight. The colour is packed in one
/// value of format 2, in a stream of its own, so its size also decides the stream stride.
#[test]
fn older_channel_layouts_keep_tangents_packed_colours_and_uv_sets() {
    let colors = [[255_u8, 0, 0, 255], [0, 255, 0, 51], [0, 0, 255, 0]];
    for (slots, tangent_slot, uv_sets) in [(6, 5, 2), (8, 7, 4)] {
        let mut used: Vec<TestChannel> = vec![(2, 1, 2, 1, colors.map(Vec::from))];
        used.extend((0..uv_sets).map(|set| float_channel(3 + set, [[set as f32, 0.25]; 3])));
        used.push(float_channel(tangent_slot, [[1.0, 0.0, 0.0, 1.0]; 3]));
        let objects = vec![(ClassId::Mesh, 20, mesh_with_channels(slots, &used))];
        let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
        let glb = mesh_glb(&workspace, 20);

        assert_eq!(floats::<4>(&glb, "TANGENT"), [[-1.0, 0.0, 0.0, -1.0]; 3]);
        assert_eq!(
            floats::<4>(&glb, "COLOR_0"),
            [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.2], [0.0, 0.0, 1.0, 0.0]],
            "{slots} channels"
        );
        for set in 0..uv_sets {
            let uvs = floats::<2>(&glb, &format!("TEXCOORD_{set}"));
            assert_eq!(uvs, [[set as f32, 0.75]; 3], "{slots} channels");
        }
        let past = format!("TEXCOORD_{uv_sets}");
        assert!(!attribute_names(&glb.0).contains(&past.as_str()));
    }
}

#[test]
fn non_finite_vertex_values_are_replaced_and_recorded_once() {
    let (nan, inf) = (f32::NAN, f32::INFINITY);
    let mesh = mesh_with_channels(
        14,
        &[
            float_channel(2, [[inf, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]]),
            float_channel(3, [[nan, inf, 0.5, 1.0], [0.5; 4], [0.5; 4]]),
            float_channel(4, [[0.0, 0.25]; 3]),
            float_channel(5, [[nan, 0.25], [0.5, -inf], [0.5, 0.25]]),
        ],
    );
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, mesh));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    export(&mut workspace, tmp.path(), &all());

    let found = saved(tmp.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].path_id, found[0].stage.as_str()), (20, "mesh"));
    assert_eq!(
        found[0].reason,
        "decode: tangents, colours, UV1 held NaN or infinity, which were replaced"
    );
    let glb = mesh_glb(&workspace, 20);
    assert_eq!(floats::<2>(&glb, "TEXCOORD_1"), [[0.0, 0.75], [0.5, 0.0], [0.5, 0.75]]);
    assert_eq!(floats::<4>(&glb, "COLOR_0")[0], [0.0, 0.0, 0.5, 1.0]);
    let tangents = floats::<4>(&glb, "TANGENT");
    for [x, y, z, _] in tangents {
        assert!((x.hypot(y).hypot(z) - 1.0).abs() < 1e-6);
    }
}

#[test]
fn an_unreadable_vertex_attribute_is_left_out_and_recorded() {
    let mut objects = renderer(1, 20, &[]);
    objects.push((ClassId::Mesh, 20, mesh_with_every_attribute(1)));
    let mut workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path(), &all());

    assert_eq!(count(&report, "Mesh"), (1, 1, 0));
    let found = saved(tmp.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].path_id, found[0].stage.as_str()), (20, "mesh"));
    assert!(
        found[0].reason.starts_with("decode: tangents") && !found[0].is_cap_or_filter(),
        "{found:?}"
    );
    let glb = mesh_glb(&workspace, 20);
    assert!(!attribute_names(&glb.0).contains(&"TANGENT"));
    assert!(attribute_names(&glb.0).contains(&"COLOR_0"));
}

#[test]
fn tiling_and_offset_are_written_for_every_texture_of_a_material() {
    let env = |name: &str, texture: i64, scale: [f32; 2], offset: [f32; 2]| {
        let st = |[x, y]: [f32; 2]| json!({"x": x, "y": y});
        json!({"first": name,
               "second": {"m_Texture": to(texture), "m_Scale": st(scale), "m_Offset": st(offset)}})
    };
    let paint = |name: &str, envs: Vec<Value>| {
        let white = json!({"r": 1.0, "g": 1.0, "b": 1.0, "a": 1.0});
        json!({"m_Name": name, "m_SavedProperties": {
            "m_TexEnvs": envs, "m_Colors": [{"first": "_EmissionColor", "second": white}]}})
    };
    let tiled = ([2.0, 3.0], [0.25, 0.5]);
    let (one, zero) = ([1.0, 1.0], [0.0, 0.0]);
    // A simple URP shader takes its occlusion from the albedo alpha, and `_NSMap`.
    let mut simple = paint(
        "Simple",
        vec![env("_MainTex", 204, tiled.0, tiled.1), env("_NSMap", 205, [4.0, 1.0], zero)],
    );
    simple["m_Shader"] = to(70);
    simple["m_ValidKeywords"] = json!(["_NORMALMAP"]);
    let lit = paint(
        "Lit",
        vec![
            env("_MainTex", 200, tiled.0, tiled.1),
            env("_BumpMap", 201, [4.0, 1.0], zero),
            env("_MetallicGlossMap", 202, one, zero),
            env("_EmissionMap", 203, one, [0.5, 0.25]),
            env("_DetailMask", 0, [5.0, 5.0], zero),
        ],
    );
    let plain = paint("Plain", vec![env("_MainTex", 200, one, zero)]);
    let mut broken = paint(
        "Broken",
        vec![env("_MainTex", 200, one, zero), env("_BumpMap", 201, [4.0, 1.0], zero)],
    );
    // Finite as JSON, infinite as the `f32` that Unity stores.
    broken["m_SavedProperties"]["m_TexEnvs"][0]["second"]["m_Scale"]["x"] = 1e39.into();

    let mut objects = Objects::new();
    for (first, material) in [(1, 50), (10, 51), (20, 52), (30, 53)] {
        objects.extend(renderer(first, 100, &[material]));
    }
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, lit));
    objects.push((ClassId::Material, 51, simple));
    objects.push((ClassId::Material, 52, plain));
    objects.push((ClassId::Material, 53, broken));
    objects.push((ClassId::Shader, 70, json!({"m_ParsedForm": {"m_Name": "_URP/SimpleLit"}})));
    for id in 200..=205 {
        objects.push((ClassId::Texture2D, id, texture(&format!("Map{id}"))));
    }
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let roots = [2, 11, 21, 31].map(|path_id| AssetRef { file_index: 0, path_id });
    let scope = LossScope::start();
    let options = GltfSceneOptions {
        shader_rules: ShaderRules {
            simple_lit: vec!["_URP/SimpleLit".to_owned()],
            ..Default::default()
        },
        ..Default::default()
    };
    let (glb, _) = export_hierarchy_to_glb(&workspace, &roots, &[], &options).unwrap();
    let losses = scope.finish().losses;
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let gltf: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();

    let used = gltf["extensionsUsed"].as_array().unwrap();
    assert!(used.contains(&"KHR_texture_transform".into()), "{used:?}");
    assert_eq!(gltf.get("extensionsRequired"), None);
    let named = |name: &str| {
        let materials = gltf["materials"].as_array().unwrap();
        materials.iter().find(|m| m["name"] == name).unwrap()
    };
    let transform = |texture: &Value| texture["extensions"]["KHR_texture_transform"].clone();
    // V is flipped: `offset.y` is `1 - scale.y - offset.y`. No other member is written.
    let base = json!({"offset": [0.25, -2.5], "scale": [2.0, 3.0]});
    let across = json!({"offset": [0.0, 0.0], "scale": [4.0, 1.0]});

    let lit = named("Lit");
    let pbr = &lit["pbrMetallicRoughness"];
    assert_eq!(transform(&pbr["baseColorTexture"]), base);
    assert_eq!(transform(&lit["normalTexture"]), across);
    assert_eq!(pbr["metallicRoughnessTexture"].get("extensions"), None);
    assert!(pbr["metallicRoughnessTexture"]["index"].is_u64());
    assert_eq!(
        transform(&lit["emissiveTexture"]),
        json!({"offset": [0.5, -0.25], "scale": [1.0, 1.0]})
    );
    assert_eq!(
        lit["extras"]["devx_texture_st"],
        json!({
            "_MainTex": {"scale": [2.0, 3.0], "offset": [0.25, 0.5]},
            "_BumpMap": {"scale": [4.0, 1.0], "offset": [0.0, 0.0]},
            "_EmissionMap": {"scale": [1.0, 1.0], "offset": [0.5, 0.25]},
            "_DetailMask": {"scale": [5.0, 5.0], "offset": [0.0, 0.0]},
        })
    );

    let simple = named("Simple");
    assert_eq!(transform(&simple["occlusionTexture"]), base);
    assert_eq!(transform(&simple["normalTexture"]), across);
    assert_eq!(transform(&simple["pbrMetallicRoughness"]["metallicRoughnessTexture"]), across);
    assert_eq!(simple["extras"]["devx_surface_shader"], "_URP/SimpleLit");
    assert!(simple["extras"]["devx_texture_st"]["_MainTex"].is_object());

    let plain = named("Plain");
    assert_eq!(plain["pbrMetallicRoughness"]["baseColorTexture"].get("extensions"), None);
    assert_eq!(plain["extras"].get("devx_texture_st"), None);
    assert_eq!(plain["extras"].get("devx_surface_shader"), None);

    // An infinite value is written nowhere and recorded. The other slots keep theirs.
    let broken = named("Broken");
    let base_color = &broken["pbrMetallicRoughness"]["baseColorTexture"];
    assert!(base_color["index"].is_u64());
    assert_eq!(base_color.get("extensions"), None);
    assert_eq!(transform(&broken["normalTexture"]), across);
    assert_eq!(
        broken["extras"]["devx_texture_st"],
        json!({"_BumpMap": {"scale": [4.0, 1.0], "offset": [0.0, 0.0]}})
    );
    let lost: Vec<_> = losses
        .iter()
        .filter(|loss| loss.path_id == 53)
        .map(|loss| (loss.class.as_str(), loss.stage.as_str(), loss.reason.as_str()))
        .collect();
    let reason = "decode: the tiling of _MainTex held NaN or infinity and was left out";
    assert_eq!(lost, [("Material", "material", reason)]);

    // The same texel as in Unity: `uv * scale + offset` with V flipped before and after.
    let [u, v] = [0.125_f64, 0.75];
    let unity = [u * 2.0 + 0.25, 1.0 - (v * 3.0 + 0.5)];
    let written = &base;
    let gltf_uv = [u, 1.0 - v];
    for axis in 0..2 {
        let scale = written["scale"][axis].as_f64().unwrap();
        let offset = written["offset"][axis].as_f64().unwrap();
        assert_eq!(gltf_uv[axis] * scale + offset, unity[axis]);
    }
}

/// The materials of the GLB of `roots`, by name.
fn glb_materials(
    workspace: &UnityWorkspaceData,
    roots: &[i64],
    options: &GltfSceneOptions,
) -> (BTreeMap<String, Value>, Value) {
    let roots: Vec<_> = roots
        .iter()
        .map(|&path_id| AssetRef { file_index: 0, path_id })
        .collect();
    let (glb, _) = export_hierarchy_to_glb(workspace, &roots, &[], options).unwrap();
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let gltf: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let materials = gltf["materials"].as_array().unwrap().iter();
    let materials = materials
        .map(|m| (m["name"].as_str().unwrap().to_owned(), m.clone()))
        .collect();
    (materials, gltf)
}

fn pairs(entries: &[(&str, Value)]) -> Vec<Value> {
    let pair = |(name, value): &(&str, Value)| json!({"first": name, "second": value});
    entries.iter().map(pair).collect()
}

#[test]
fn a_material_of_an_unknown_shader_keeps_every_property() {
    let st = |x: f32, y: f32| json!({"x": x, "y": y});
    let env = |texture: Value, scale: Value, offset: Value| {
        json!({"m_Texture": texture, "m_Scale": scale, "m_Offset": offset})
    };
    let rgba = |r: f32, g: f32, b: f32, a: f32| json!({"r": r, "g": g, "b": b, "a": a});
    let material = json!({
        "m_Name": "Glow",
        "m_Shader": to(70),
        "m_ValidKeywords": ["_EMISSION", "_GLOW_ON"],
        "m_InvalidKeywords": ["_GONE"],
        "m_CustomRenderQueue": 3100,
        "stringTagMap": [{"first": "RenderType", "second": "Transparent"}],
        "disabledShaderPasses": ["SHADOWCASTER"],
        "m_SavedProperties": {
            "m_TexEnvs": pairs(&[
                ("_MainTex", env(to(200), st(1.0, 1.0), st(0.0, 0.0))),
                ("_NoiseTex", env(to(201), st(2.0, 3.0), st(0.25, 0.5))),
                ("_Empty", env(to(0), st(4.0, 1.0), st(0.0, 0.0))),
            ]),
            "m_Ints": pairs(&[("_Frames", json!(16))]),
            "m_Floats": pairs(&[("_Strength", json!(-2.5)), ("_DstBlendMode", json!(1.0)),
                ("_Metallic", json!(7.0))]),
            "m_Colors": pairs(&[("_TintColor", rgba(4.0, 0.5, -1.0, 2.0))]),
        },
    });
    let constant = |val: f32| json!({"val": val, "name": "<noninit>"});
    let named = |val: f32, name: &str| json!({"val": val, "name": name});
    let pass = |mode: &str, cull: Value, dst: Value| {
        json!({"m_State": {
            "m_Name": mode,
            "m_Tags": {"tags": [{"first": "LIGHTMODE", "second": mode}]},
            "culling": cull,
            "zWrite": constant(0.0),
            "zTest": constant(4.0),
            "rtBlend0": {
                "srcBlend": constant(5.0), "destBlend": dst,
                "srcBlendAlpha": constant(1.0), "destBlendAlpha": constant(0.0),
                "blendOp": constant(0.0), "blendOpAlpha": constant(0.0),
                "colMask": constant(14.0),
            },
        }})
    };
    let shader = json!({"m_ParsedForm": {
        "m_Name": "Custom/Nobody Knows",
        "m_PropInfo": {"m_Props": [{"m_Name": "_Side", "m_Type": 2, "m_DefValue[0]": 1.0}]},
        "m_SubShaders": [{
            "m_Tags": {"tags": [{"first": "QUEUE", "second": "Transparent"}]},
            "m_Passes": [
                pass("ShadowCaster", constant(2.0), constant(0.0)),
                pass("UniversalForward", named(0.0, "_Side"), named(0.0, "_DstBlendMode")),
            ],
        }],
    }});
    let mut objects = renderer(1, 100, &[50]);
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, material));
    objects.push((ClassId::Shader, 70, shader));
    objects.push((ClassId::Texture2D, 200, texture("Main")));
    objects.push((ClassId::Texture2D, 201, texture("Noise")));
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let (materials, _) = glb_materials(&workspace, &[2], &Default::default());

    let id = |path_id: i64| json!({"source_file": "sample/a.assets", "path_id": path_id});
    let glow = &materials["Glow"]["extras"]["devx_material"];
    assert_eq!(
        *glow,
        json!({
            "version": 1,
            "source_file": "sample/a.assets",
            "path_id": 50,
            "shader": {"name": "Custom/Nobody Knows", "source_file": "sample/a.assets",
                       "path_id": 70, "queue": "Transparent"},
            "keywords": ["_EMISSION", "_GLOW_ON"],
            "invalid_keywords": ["_GONE"],
            "render_queue": 3100,
            "tags": {"RenderType": "Transparent"},
            "disabled_passes": ["SHADOWCASTER"],
            "floats": {"_Strength": -2.5, "_DstBlendMode": 1.0, "_Metallic": 7.0},
            "ints": {"_Frames": 16},
            "colors": {"_TintColor": [4.0, 0.5, -1.0, 2.0]},
            "textures": {
                "_MainTex": {"scale": [1.0, 1.0], "offset": [0.0, 0.0], "texture": id(200),
                             "index": 0},
                "_NoiseTex": {"scale": [2.0, 3.0], "offset": [0.25, 0.5], "texture": id(201)},
                "_Empty": {"scale": [4.0, 1.0], "offset": [0.0, 0.0], "texture": null},
            },
            // The forward pass: culling is the default of `_Side`, which the material does
            // not store, and the destination factor is the material's `_DstBlendMode`.
            "render_state": {
                "source": "shader", "pass": "UniversalForward",
                "blend": {"src": 5, "dst": 1, "src_alpha": 1, "dst_alpha": 0, "op": 0,
                          "op_alpha": 0},
                "cull": 1, "zwrite": 0, "ztest": 4, "color_mask": 14,
            },
        })
    );
    // No rule names it, so the generic approximation applies and no other shader extra.
    assert_eq!(materials["Glow"]["extras"].get("devx_surface_shader"), None);
}

#[test]
fn render_state_is_that_of_the_pass_that_draws_the_surface() {
    let constant = |val: f32| json!({"val": val, "name": "<noninit>"});
    let pass = |name: &str, mode: &str, kind: i32, color_mask: f32, dst: f32| {
        json!({"m_Type": kind, "m_State": {
            "m_Name": name,
            "m_Tags": {"tags": [{"first": "LIGHTMODE", "second": mode}]},
            "rtBlend0": {"srcBlend": constant(5.0), "destBlend": constant(dst),
                         "colMask": constant(color_mask)},
        }})
    };
    let shader = |passes: Value| {
        json!({"m_ParsedForm": {"m_Name": "Game/Alpha", "m_SubShaders": [{"m_Passes": passes}]}})
    };
    // A grab pass and a depth pre-pass ahead of the forward pass, and a depth mask alone.
    let alpha = shader(json!([
        pass("Grab", "Always", 2, 15.0, 1.0),
        pass("ZOnly", "PreForward", 0, 0.0, 0.0),
        pass("ForwardLit", "UniversalForward", 0, 15.0, 10.0),
    ]));
    let mask = shader(json!([
        pass("Shadow", "ShadowCaster", 0, 0.0, 0.0),
        pass("Mask", "UniversalForward", 0, 0.0, 0.0),
    ]));
    // A pass of the back faces writes colour ahead of the forward pass. A shader with no
    // other colour pass than that draws them.
    let culled = |name: &str, mode: &str, cull: f32| {
        let mut pass = pass(name, mode, 0, 15.0, 10.0);
        pass["m_State"]["culling"] = constant(cull);
        pass
    };
    let translucent = shader(json!([
        culled("ZOnly", "PreForward", 1.0),
        culled("ForwardLit", "UniversalForward", 2.0),
    ]));
    let back = shader(json!([
        culled("BackFaces", "UniversalForward", 1.0),
        culled("MoreBackFaces", "SRPDefaultUnlit", 1.0),
    ]));
    let using = |name: &str, shader: i64| json!({"m_Name": name, "m_Shader": to(shader)});
    let mut objects = renderer(1, 100, &[50]);
    objects.extend(renderer(10, 100, &[51]));
    objects.extend(renderer(20, 100, &[52]));
    objects.extend(renderer(30, 100, &[53]));
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, using("Alpha", 70)));
    objects.push((ClassId::Material, 51, using("Mask", 71)));
    objects.push((ClassId::Material, 52, using("Translucent", 72)));
    objects.push((ClassId::Material, 53, using("Back", 73)));
    objects.push((ClassId::Shader, 70, alpha));
    objects.push((ClassId::Shader, 71, mask));
    objects.push((ClassId::Shader, 72, translucent));
    objects.push((ClassId::Shader, 73, back));
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let (materials, _) = glb_materials(&workspace, &[2, 11, 21, 31], &Default::default());

    let state = |name: &str| materials[name]["extras"]["devx_material"]["render_state"].clone();
    let alpha = state("Alpha");
    assert_eq!(alpha["pass"], "ForwardLit");
    assert_eq!((&alpha["blend"]["dst"], &alpha["color_mask"]), (&json!(10), &json!(15)));
    let mask = state("Mask");
    assert_eq!((&mask["pass"], &mask["color_mask"]), (&json!("Mask"), &json!(0)));
    let translucent = state("Translucent");
    assert_eq!((&translucent["pass"], &translucent["cull"]), (&json!("ForwardLit"), &json!(2)));
    let back = state("Back");
    assert_eq!((&back["pass"], &back["cull"]), (&json!("BackFaces"), &json!(1)));
}

#[test]
fn a_texture_that_a_later_material_adds_has_its_index_in_every_material() {
    let slot = |name: &str, texture: i64| {
        json!({"first": name, "second": {"m_Texture": to(texture)}})
    };
    let paint = |name: &str, slots: Vec<Value>| {
        json!({"m_Name": name, "m_SavedProperties": {"m_TexEnvs": slots}})
    };
    let mut objects = renderer(1, 100, &[50]);
    objects.extend(renderer(10, 100, &[51]));
    objects.push((ClassId::Mesh, 100, triangle()));
    let first = paint("First", vec![slot("_MainTex", 200), slot("_Mask", 201)]);
    objects.push((ClassId::Material, 50, first));
    objects.push((ClassId::Material, 51, paint("Second", vec![slot("_MainTex", 201)])));
    for id in [200, 201] {
        objects.push((ClassId::Texture2D, id, texture(&format!("Map{id}"))));
    }
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let (materials, _) = glb_materials(&workspace, &[2, 11], &Default::default());

    let added = &materials["Second"]["pbrMetallicRoughness"]["baseColorTexture"]["index"];
    assert!(added.is_u64());
    let mask = &materials["First"]["extras"]["devx_material"]["textures"]["_Mask"];
    assert_eq!(mask["index"], *added);
}

#[test]
fn a_value_that_is_not_finite_is_null_and_recorded() {
    let broken = json!({"m_Name": "Broken", "m_SavedProperties": {
        "m_Floats": pairs(&[("_Bad", json!(12345.0)), ("_Good", json!(2.0))]),
        // Finite as JSON, infinite as the `f32` that Unity stores.
        "m_Colors": pairs(&[("_Glow", json!({"r": 1e39, "g": 0.0, "b": 0.0, "a": 1.0}))]),
    }});
    let mut objects = renderer(1, 100, &[50]);
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, broken));
    let mut bytes = assets_file(objects);
    // JSON has no NaN, so it takes the place of the marker in the written file.
    let marker = 12345_f32.to_le_bytes();
    let at = bytes.windows(4).position(|window| window == marker).unwrap();
    bytes[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    let workspace = workspace(vec![("sample/a.assets", bytes)]);
    let scope = LossScope::start();
    let (materials, _) = glb_materials(&workspace, &[2], &Default::default());
    let losses = scope.finish().losses;

    let extra = &materials["Broken"]["extras"]["devx_material"];
    assert_eq!(extra["floats"], json!({"_Bad": null, "_Good": 2.0}));
    assert_eq!(extra["colors"]["_Glow"], json!([null, 0.0, 0.0, 1.0]));
    let lost: Vec<_> = losses
        .iter()
        .filter(|loss| loss.path_id == 50)
        .map(|loss| (loss.class.as_str(), loss.stage.as_str(), loss.reason.as_str()))
        .collect();
    let reason = "decode: _Bad, _Glow held NaN or infinity and was written as null";
    assert_eq!(lost, [("Material", "material", reason)]);
}

#[test]
fn builtin_shaders_are_named_by_path_id_and_missing_ones_are_recorded() {
    let using = |name: &str, file: i32, path_id: i64| {
        json!({"m_Name": name, "m_Shader": {"m_FileID": file, "m_PathID": path_id}})
    };
    let mut objects = renderer(1, 100, &[50]);
    objects.extend(renderer(10, 100, &[51]));
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, using("Spark", 1, 200)));
    objects.push((ClassId::Material, 51, using("Elsewhere", 2, 200)));
    let externals = ["Resources/unity_builtin_extra", "archive:/CAB-shaders/CAB-shaders"];
    let bytes = assets_file_with_externals(&externals, objects);
    let workspace = workspace(vec![("sample/a.assets", bytes)]);
    let scope = LossScope::start();
    let (materials, _) = glb_materials(&workspace, &[2, 11], &Default::default());
    let losses = scope.finish().losses;

    let shader = |name: &str| materials[name]["extras"]["devx_material"]["shader"].clone();
    assert_eq!(
        shader("Spark"),
        json!({"name": "Legacy Shaders/Particles/Additive",
               "source_file": "Resources/unity_builtin_extra", "path_id": 200, "queue": null})
    );
    assert_eq!(
        shader("Elsewhere"),
        json!({"name": null, "source_file": "archive:/CAB-shaders/CAB-shaders",
               "path_id": 200, "queue": null})
    );
    let shaders: Vec<_> = losses.iter().filter(|l| l.class == "Shader").collect();
    assert_eq!(shaders.len(), 1, "{shaders:?}");
    assert_eq!(shaders[0].source_file, "archive:/CAB-shaders/CAB-shaders");
}

#[test]
fn shader_rules_decide_what_is_terrain() {
    let slot = |name: &str, texture: i64| {
        json!({"first": name, "second": {"m_Texture": to(texture)}})
    };
    let ground = json!({
        "m_Name": "Ground",
        "m_Shader": to(70),
        "m_SavedProperties": {"m_TexEnvs": [
            slot("_Control", 200), slot("_Splat0", 201), slot("_Splat1", 202),
            slot("_Splat2", 203),
        ]},
    });
    let mut objects = renderer(1, 100, &[50]);
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, ground));
    let shader = json!({"m_ParsedForm": {"m_Name": "Game/Ground/2"}});
    objects.push((ClassId::Shader, 70, shader));
    for id in 200..=203 {
        objects.push((ClassId::Texture2D, id, texture(&format!("Map{id}"))));
    }
    let workspace = workspace(vec![("sample/a.assets", assets_file(objects))]);
    let terrain = |rules: ShaderRules| {
        let options = GltfSceneOptions { shader_rules: rules, ..Default::default() };
        let (materials, _) = glb_materials(&workspace, &[2], &options);
        materials["Ground"]["extras"].get("devx_terrain").cloned()
    };
    assert_eq!(terrain(ShaderRules::default()), None);
    let rules = ShaderRules {
        terrain: Some(TerrainRules {
            layers: BTreeMap::from([("Game/Ground/2".to_owned(), 2)]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let written = terrain(rules).unwrap();
    assert_eq!(written["shader"], "Game/Ground/2");
    assert_eq!(written["layers"].as_array().unwrap().len(), 2);

    // The shader is in a file that is not loaded, so the name is the assumed one, filled with
    // the number of bound splat maps, and only the family of that name makes it terrain. The
    // family reads four layers, so `_Splat3` is one of them; the empty slots are not.
    let ground = json!({
        "m_Name": "Ground",
        "m_Shader": {"m_FileID": 1, "m_PathID": 70},
        "m_SavedProperties": {"m_TexEnvs": [
            slot("_Control", 200), slot("_Splat0", 201), slot("_Splat1", 0),
            slot("_Splat2", 0), slot("_Splat3", 202),
        ]},
    });
    let mut objects = renderer(1, 100, &[50]);
    objects.push((ClassId::Mesh, 100, triangle()));
    objects.push((ClassId::Material, 50, ground));
    for id in 200..=202 {
        objects.push((ClassId::Texture2D, id, texture(&format!("Map{id}"))));
    }
    let externals = ["archive:/CAB-shaders/CAB-shaders"];
    let bytes = assets_file_with_externals(&externals, objects);
    let workspace = self::workspace(vec![("sample/b.assets", bytes)]);
    let options = GltfSceneOptions {
        shader_rules: ShaderRules {
            terrain: Some(TerrainRules {
                family: "Game/Ground".to_owned(),
                assumed: "Game/Ground/{layers} Textures".to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let (materials, _) = glb_materials(&workspace, &[2], &options);
    let extras = &materials["Ground"]["extras"];
    assert_eq!(extras["devx_material"]["shader"]["name"], Value::Null);
    assert_eq!(extras["devx_terrain"]["shader"], "Game/Ground/2 Textures");
    let layers = extras["devx_terrain"]["layers"].as_array().unwrap();
    let read: Vec<_> = layers
        .iter()
        .map(|layer| &layer["source_property"])
        .collect();
    assert_eq!(read, ["_Splat0", "_Splat3"]);
}

/// A canvas with `ParticleSystem` 60 and its renderer on the canvas's GameObject, and `buttons`
/// buttons below it.
fn canvas_with_particles(buttons: i64) -> Vec<u8> {
    let system = json!({"m_GameObject": to(1), "CollisionModule": {"enabled": true}});
    let renderer = json!({"m_GameObject": to(1), "m_Materials": [to(70)]});
    let extra = vec![
        (ClassId::ParticleSystem, 60, system),
        (ClassId::ParticleSystemRenderer, 61, renderer),
        (ClassId::Material, 70, material(to(71))),
        (ClassId::Texture2D, 71, texture("Spark")),
    ];
    canvas_with(buttons, &[60, 61], extra)
}

fn load(files: &[(&str, Vec<u8>)]) -> (tempfile::TempDir, UnityWorkspaceData) {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("input");
    fs::create_dir(&input).unwrap();
    for (name, bytes) in files {
        fs::write(input.join(name), bytes).unwrap();
    }
    let workspace = load_path(input).unwrap();
    (tmp, workspace)
}

/// The panels are ranked by reading each, and only those under the cap are written.
#[test]
fn a_particle_system_of_a_panel_that_is_not_written_says_why() {
    let files = ["A.assets", "B.assets"].map(|name| (name, canvas_with_particles(1)));
    let (tmp, mut workspace) = load(&files);
    let options = BevyExportOptions {
        assets_only: true,
        max_ui_panels: Some(1),
        ..Default::default()
    };
    let out = tmp.path().join("export");
    let report = export(&mut workspace, &out, &options);
    assert_eq!(report.manifest.ui_panels.len(), 1);
    let written = &report.manifest.ui_panels[0].source_bundle;
    let stages = |id: i64, here: bool| {
        saved(&out)
            .into_iter()
            .filter(|l| l.path_id == id && (&l.source_file == written) == here)
            .map(|l| l.stage)
            .collect::<Vec<_>>()
    };
    // What the written document lacks of the system, and nothing of its renderer.
    assert_eq!(stages(60, true), ["particle"]);
    assert_eq!(stages(61, true), [""; 0]);
    assert_eq!(stages(60, false), ["particle", "sweep"]);
    assert_eq!(stages(61, false), ["sweep"]);
    assert_eq!(count(&report, "ParticleSystem"), (2, 1, 1));
    assert_eq!(count(&report, "ParticleSystemRenderer"), (2, 1, 1));
}

#[test]
fn a_panel_of_particle_systems_alone_is_written() {
    let (tmp, mut workspace) = load(&[("fx.assets", canvas_with_particles(0))]);
    let out = tmp.path().join("export");
    let report = export(&mut workspace, &out, &all());
    assert_eq!(report.manifest.ui_panels.len(), 1);
    assert_eq!(count(&report, "ParticleSystem"), (1, 1, 0));
    assert_eq!(count(&report, "ParticleSystemRenderer"), (1, 1, 0));
    assert_eq!(count(&report, "Texture2D"), (1, 1, 0));
    let path = out.join("assets").join(&report.manifest.ui_panels[0].asset_path);
    let doc: UiPanelDoc = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let system = doc.root.components.iter().find(|c| c.id.path_id == 60);
    assert!(system.unwrap().extensions.contains_key("particle_system"));
    let used = &doc.extensions["particle_assets"];
    assert_eq!(used["materials"][0]["name"], "Paint");
    assert_eq!(used["textures"][0]["name"], "Spark");

    // One object, without a canvas, a graphic or a child.
    let (tmp, mut workspace) = load(&[("spark.assets", ui_particle_prefab())]);
    let paths = &mut workspace.files[0].bundle_container_paths;
    paths.insert(1, "assets/fx/spark.prefab".to_owned());
    let out = tmp.path().join("export");
    let report = export(&mut workspace, &out, &all());
    assert_eq!(report.manifest.ui_panels.len(), 1);
    assert_eq!(count(&report, "ParticleSystem"), (1, 1, 0));
}

/// Under a cap, panels with graphics or buttons come first and are still all examined.
#[test]
fn panels_of_particle_systems_do_not_take_the_places_of_others() {
    let names: Vec<_> = (0..33).map(|n| format!("p{n:02}.assets")).collect();
    let mut files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), canvas_with_particles(0)))
        .collect();
    files.push(("z.assets", canvas_with_particles(1)));
    let (tmp, mut workspace) = load(&files);
    let options = BevyExportOptions {
        assets_only: true,
        max_ui_panels: Some(1),
        ..Default::default()
    };
    let report = export(&mut workspace, &tmp.path().join("export"), &options);
    let written: Vec<_> = report
        .manifest
        .ui_panels
        .iter()
        .map(|p| p.source_bundle.ends_with("z.assets"))
        .collect();
    assert_eq!(written, [true]);
}
