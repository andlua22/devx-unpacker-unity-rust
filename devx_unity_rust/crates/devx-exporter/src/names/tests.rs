use super::commit::fault;
use super::*;
use crate::bevy_export::{
    BevyExportManifest, BevyExportOptions, BevyExportReport, export_bevy_project,
};
use crate::repack::{BundleFileEntry, build_unityfs_bundle};
use crate::runtime_scene::tests::{assets_file, triangle};
use crate::{ExportAssetOptions, export_batch_directory};
use devx_core::AssetCatalog;
use devx_plugin_api::{AssetRef, InMemoryHostContext, PluginRegistry};
use devx_unity_io::{ContainerKind, UnityWorkspaceData, load_path, vfs::ingest_bytes};
use rabex::files::bundlefile::CompressionType;
use rabex::objects::ClassId;
use serde_json::{Value, json};
use std::fs;

type Objects = Vec<(ClassId, i64, Value)>;

fn to(id: i64) -> Value {
    json!({"m_PathID": id})
}

/// A model `hero` with a mesh, an animation of its own child, an `AudioSource`, and a sprite
/// `icon`, an audio clip `shot`. Everything that `seed` colours differs between bundles.
fn hero(seed: u8) -> Objects {
    let child = format!("Arm{seed}");
    let components = |ids: &[i64]| {
        ids.iter()
            .map(|&id| json!({"component": to(id)}))
            .collect::<Vec<_>>()
    };
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    let key =
        |time: f32| json!({"time": time, "value": {"x": time, "y": f32::from(seed), "z": 0.0}});
    let curve = json!({"path": child.clone(), "curve": {"m_Curve": [key(0.0), key(1.0)]}});
    let pixels: Vec<u8> = (0..64).flat_map(|_| [seed, 0, 0, 255]).collect();
    let rect = json!({"x": 0.0, "y": 0.0, "width": 8.0, "height": 8.0});
    vec![
        (
            ClassId::GameObject,
            1,
            json!({"m_Component": components(&[2, 3, 4, 5]), "m_Name": "Hero", "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            2,
            json!({"m_GameObject": to(1), "m_Children": [to(7)],
                   "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one.clone()}),
        ),
        (
            ClassId::MeshFilter,
            3,
            json!({"m_GameObject": to(1), "m_Mesh": to(20)}),
        ),
        (
            ClassId::MeshRenderer,
            4,
            json!({"m_GameObject": to(1), "m_Enabled": true}),
        ),
        (
            ClassId::AudioSource,
            5,
            json!({"m_GameObject": to(1), "m_Enabled": true, "m_audioClip": to(40)}),
        ),
        (
            ClassId::GameObject,
            6,
            json!({"m_Component": components(&[7]), "m_Name": child, "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            7,
            json!({"m_GameObject": to(6), "m_Father": to(2),
                   "m_LocalRotation": {"w": 1.0}, "m_LocalScale": one}),
        ),
        (ClassId::Mesh, 20, triangle()),
        (
            ClassId::AnimationClip,
            30,
            json!({"m_Name": "walk", "m_SampleRate": 30.0, "m_PositionCurves": [curve]}),
        ),
        (
            ClassId::AudioClip,
            40,
            json!({"m_Name": "shot", "m_Channels": 1, "m_Frequency": 8000, "m_BitsPerSample": 16,
                   "m_CompressionFormat": 0,
                   "m_Resource": {"m_Source": format!("hero{seed}.resource"), "m_Size": 8}}),
        ),
        (
            ClassId::Texture2D,
            50,
            json!({"m_Name": "atlas", "m_Width": 8, "m_Height": 8, "m_TextureFormat": 4,
                   "m_MipCount": 1, "m_ImageCount": 1, "m_TextureDimension": 2,
                   "m_CompleteImageSize": 256, "image data": pixels}),
        ),
        (
            ClassId::Sprite,
            60,
            json!({"m_Name": "icon", "m_Rect": rect.clone(), "m_PixelsToUnits": 100.0,
                   "m_RD": {"texture": to(50), "textureRect": rect}}),
        ),
    ]
}

/// The bundles `names`, as if each were `<name>/hero.ab` below the input.
fn bundles(names: &[&str]) -> UnityWorkspaceData {
    let mut workspace = UnityWorkspaceData::new("sample".into());
    for &name in names {
        let seed = name.bytes().next().unwrap();
        ingest_bytes(
            &format!("{name}/hero{seed}.resource"),
            [seed; 8].to_vec(),
            ContainerKind::SerializedFile,
            &mut workspace,
        )
        .unwrap();
        ingest_bytes(
            &format!("{name}/hero.ab/CAB-{name}"),
            assets_file(hero(seed)),
            ContainerKind::SerializedFile,
            &mut workspace,
        )
        .unwrap();
    }
    workspace.finalize_indices();
    workspace
}

fn all() -> BevyExportOptions {
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    options.remove_limits();
    options
}

/// Every file below `root` by its path. The arrays of the manifest follow the order of the
/// runs, so they are compared sorted.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mut bytes = fs::read(&path).unwrap();
            // The audit lists its findings in the order of the manifest.
            if name.ends_with("validation.json") {
                let mut audit: Value = serde_json::from_slice(&bytes).unwrap();
                if let Some(warnings) = audit["warnings"].as_array_mut() {
                    warnings.sort_by_key(|w| w.as_str().map(str::to_owned));
                }
                bytes = serde_json::to_vec_pretty(&audit).unwrap();
            }
            if name.ends_with("manifest.json") {
                let mut manifest: Value = serde_json::from_slice(&bytes).unwrap();
                for value in manifest.as_object_mut().unwrap().values_mut() {
                    if let Some(entries) = value.as_array_mut() {
                        entries.sort_by_key(|e| e["asset_path"].as_str().map(str::to_owned));
                    }
                }
                bytes = serde_json::to_vec_pretty(&sorted_keys(manifest)).unwrap();
            }
            found.insert(name, bytes);
        }
    }
    found
}

/// A merge writes the manifest through a JSON value, which orders keys its own way.
fn sorted_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => map
            .into_iter()
            .map(|(k, v)| (k, sorted_keys(v)))
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(items) => items.into_iter().map(sorted_keys).collect(),
        other => other,
    }
}

fn run(out: &Path, names: &[&str]) {
    let report = export_bevy_project(&mut bundles(names), out, &all()).unwrap();
    assert!(
        report.losses.iter().all(|l| l.is_cap_or_filter()),
        "{:?}",
        report.losses
    );
}

fn assert_same(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) {
    let names = |t: &BTreeMap<String, Vec<u8>>| t.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(a), names(b));
    for (name, bytes) in a {
        assert_eq!(
            String::from_utf8_lossy(bytes),
            String::from_utf8_lossy(&b[name]),
            "{name}"
        );
    }
}

fn manifest(out: &Path) -> BevyExportManifest {
    serde_json::from_slice(&fs::read(out.join("assets/manifest.json")).unwrap()).unwrap()
}

#[test]
fn separate_runs_in_both_orders_equal_one_combined_run() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| tmp.path().join(name);
    run(&dir("ab"), &["a"]);
    run(&dir("ab"), &["b"]);
    run(&dir("ba"), &["b"]);
    run(&dir("ba"), &["a"]);
    run(&dir("one"), &["a", "b"]);
    run(&dir("eno"), &["b", "a"]);

    let one = tree(&dir("one"));
    for other in ["ab", "ba", "eno"] {
        assert_same(&tree(&dir(other)), &one);
    }

    // Nothing is lost: two of each, one under the plain name and one with a suffix.
    for (prefix, suffix) in [
        ("assets/models/hero", ".glb"),
        ("assets/models/hero", ".unity.json"),
        ("assets/ui/icon", ".png"),
        ("assets/audio/shot", ".wav"),
    ] {
        let found: Vec<&String> = one
            .keys()
            .filter(|name| name.starts_with(prefix) && name.ends_with(suffix))
            .collect();
        assert_eq!(found.len(), 2, "{prefix}*{suffix}: {:?}", one.keys());
        assert_eq!(found[0], &format!("{prefix}{suffix}"));
        assert_eq!(found[1].len(), found[0].len() + 9, "{found:?}");
        assert_ne!(one[found[0]], one[found[1]]);
    }
    assert!(!one.keys().any(|name| name.contains(".staging")));
    let manifest = manifest(&dir("ba"));
    assert_eq!(
        (
            manifest.characters.len() + manifest.props.len(),
            manifest.scenes.len()
        ),
        (2, 0)
    );
    for model in manifest.characters.iter().chain(&manifest.props) {
        assert_eq!(model.asset_path, format!("models/{}.glb", model.name));
        assert_eq!(model.animation_names, ["walk"], "{}", model.name);
        // The sidecar followed the model: its own name, and the sound of its own bundle.
        let sidecar = model.hierarchy.as_deref().unwrap();
        assert_eq!(sidecar, format!("models/{}.unity.json", model.name));
        let scene: Value =
            serde_json::from_slice(&fs::read(dir("ba").join("assets").join(sidecar)).unwrap())
                .unwrap();
        assert_eq!(scene["name"], model.name);
        let sound = manifest
            .audio
            .iter()
            .find(|a| a.sources[0].source_file == model.sources[0].source_file)
            .unwrap();
        let text = scene.to_string();
        assert!(
            text.contains(&format!("\"{}\"", sound.asset_path)),
            "{text}"
        );
    }

    // A repeated run changes nothing.
    run(&dir("ab"), &["b"]);
    run(&dir("ab"), &["a"]);
    assert_same(&tree(&dir("ab")), &one);
}

#[test]
fn a_run_without_a_collision_keeps_the_plain_names() {
    let tmp = tempfile::tempdir().unwrap();
    run(tmp.path(), &["b"]);
    let names = tree(tmp.path());
    for name in [
        "models/hero.glb",
        "models/hero.unity.json",
        "ui/icon.png",
        "audio/shot.wav",
    ] {
        assert!(names.contains_key(&format!("assets/{name}")), "{name}");
    }
}

#[test]
fn files_of_the_same_name_in_two_folders_are_two_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| tmp.path().join(name);
    // Both hold `hero.ab` with one CAB name, so only the folder tells them apart.
    for (folder, seed) in [("input/a", b'a'), ("input/b", b'b')] {
        fs::create_dir_all(dir(folder)).unwrap();
        let entry = BundleFileEntry {
            name: "CAB-hero".into(),
            bytes: assets_file(hero(seed)),
            is_serialized_file: true,
        };
        let bundle = build_unityfs_bundle("2021.3.23f1", &[entry], CompressionType::None).unwrap();
        fs::write(dir(folder).join("hero.ab"), bundle).unwrap();
        fs::write(dir(folder).join(format!("hero{seed}.resource")), [seed; 8]).unwrap();
    }
    let export = |out: &str, input: &str| {
        let mut workspace = load_path(dir(input)).unwrap();
        export_bevy_project(&mut workspace, &dir(out), &all()).unwrap();
    };
    export("ab", "input/a");
    export("ab", "input/b");
    export("ba", "input/b");
    export("ba", "input/a");
    export("one", "input");

    // The manifest and the ledger hold paths below the input, which differs here.
    let outputs = |name: &str| {
        let mut files = tree(&dir(name).join("assets"));
        files.retain(|path, _| {
            path.ends_with(".glb") || path.ends_with(".png") || path.ends_with(".wav")
        });
        files
    };
    let one = outputs("one");
    assert_eq!(one.len(), 6, "{:?}", one.keys());
    assert_same(&outputs("ab"), &one);
    assert_same(&outputs("ba"), &one);
    // Another input root over the same files is not another source.
    export("ab", "input");
    assert_same(&outputs("ab"), &one);
}

#[test]
fn a_file_without_a_record_is_replaced_only_by_the_same_asset() {
    let tmp = tempfile::tempdir().unwrap();
    let assets = tmp.path().join("assets");
    let forget = || fs::remove_file(assets.join("exports.json")).unwrap();
    run(tmp.path(), &["a"]);
    let first = tree(tmp.path());

    // A tree of an earlier version has no record: the same bundle takes its files back.
    forget();
    run(tmp.path(), &["a"]);
    let again = tree(tmp.path());
    // The record differs: it now says that these paths were there before it.
    for (name, bytes) in first
        .iter()
        .filter(|(name, _)| *name != "assets/exports.json")
    {
        assert_eq!(&again[name], bytes, "{name}");
    }
    assert_eq!(again.len(), first.len());

    // Another bundle leaves them alone: the manifest says whose they are.
    forget();
    run(tmp.path(), &["b"]);
    let both = tree(tmp.path());
    for name in ["models/hero.glb", "audio/shot.wav"] {
        let name = format!("assets/{name}");
        assert_eq!(both[&name], first[&name], "{name}");
    }
    assert_eq!(both["assets/ui/icon.png"], first["assets/ui/icon.png"]);
}

#[test]
fn a_moved_input_keeps_its_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let export = |folder: &str, seed: u8| {
        let input = tmp.path().join(folder);
        fs::create_dir_all(&input).unwrap();
        fs::write(input.join("hero.assets"), assets_file(hero(seed))).unwrap();
        fs::write(input.join(format!("hero{seed}.resource")), [seed; 8]).unwrap();
        let mut workspace = load_path(&input).unwrap();
        export_bevy_project(&mut workspace, &out, &all()).unwrap();
    };
    let icons = || tree(&out.join("assets/ui")).into_keys().collect::<Vec<_>>();
    export("first/data", b'a');
    // Same folder name, new content: the old input is gone, so this is its new version.
    fs::remove_dir_all(tmp.path().join("first")).unwrap();
    export("second/data", b'b');
    assert_eq!(icons(), ["icon.png"]);
    // Other folder name, same content.
    fs::remove_dir_all(tmp.path().join("second")).unwrap();
    export("renamed", b'b');
    assert_eq!(icons(), ["icon.png"]);
    // While the old input is still there, a file of the same name is another source.
    export("other", b'c');
    assert_eq!(icons().len(), 2);
}

#[test]
fn a_later_run_moves_documents_to_the_new_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("out");
    fs::create_dir_all(root.join("ui")).unwrap();
    let input = tmp.path().join("in");
    let export = |file: &str, previous: &BTreeMap<String, Asset>| {
        let mut names = Names::new(&root, &input).unwrap();
        let owner = names.owner(file, 1, "icon");
        let token = names
            .add_image("ui", "icon", file.as_bytes(), owner)
            .unwrap();
        let (resolution, commit) = names
            .finish(previous, &HashMap::new(), Unowned::Similar)
            .unwrap();
        commit.commit().unwrap();
        (resolution.path(&token), resolution)
    };
    let (first, before) = export("z.assets", &BTreeMap::new());
    assert_eq!(first, "ui/icon.png");
    let (second, after) = export("a.assets", &before.assets);
    assert_eq!(second, "ui/icon.png");
    let moved = &after.moved["ui/icon.png"];
    assert!(moved.starts_with("ui/icon_"), "{moved}");
    assert_eq!(fs::read(root.join(moved)).unwrap(), b"z.assets");
    assert_eq!(fs::read(root.join("ui/icon.png")).unwrap(), b"a.assets");
    let document = r#"{"a":"ui/icon.png","b":"other/ui/icon.png","c":"ui/icon.png#x"}"#;
    assert_eq!(
        after.follow_moves(document),
        format!(r#"{{"a":"{moved}","b":"other/ui/icon.png","c":"{moved}#x"}}"#)
    );
}

#[test]
fn a_numbered_file_of_an_earlier_version_keeps_its_asset() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("ui")).unwrap();
    // Two images of one size under one name, as an earlier version wrote them.
    let image = |tail: u8| [[0; 16].as_slice(), &[0, 0, 0, 8, 0, 0, 0, 8, tail]].concat();
    fs::write(root.join("ui/bar.png"), image(1)).unwrap();
    fs::write(root.join("ui/bar_2.png"), image(2)).unwrap();
    let mut previous = BTreeMap::new();
    for _ in 0..2 {
        let mut names = Names::new(root, &root.join("in")).unwrap();
        let owner = names.owner("atlas.assets", 2, "bar");
        let token = names.add_image("ui", "bar", &image(2), owner).unwrap();
        let (resolution, commit) = names
            .finish(&previous, &HashMap::new(), Unowned::Similar)
            .unwrap();
        commit.commit().unwrap();
        // Only this image is exported, so the size alone would have given it `bar.png`.
        assert_eq!(resolution.path(&token), "ui/bar_2.png");
        assert_eq!(fs::read(root.join("ui/bar.png")).unwrap(), image(1));
        previous = resolution.assets;
    }
}

fn unpack(out: &Path, names: &[&str]) -> Vec<String> {
    try_unpack(out, names).unwrap()
}

fn try_unpack(out: &Path, names: &[&str]) -> crate::ExportResult<Vec<String>> {
    let mut workspace = UnityWorkspaceData::new("sample".into());
    for &name in names {
        ingest_bytes(
            &format!("{name}.assets"),
            assets_file(vec![(
                ClassId::TextAsset,
                1,
                json!({"m_Name": "notes", "m_Script": name}),
            )]),
            ContainerKind::SerializedFile,
            &mut workspace,
        )
        .unwrap();
    }
    workspace.finalize_indices();
    let assets: Vec<AssetRef> = (0..workspace.files.len())
        .map(|file_index| AssetRef {
            file_index,
            path_id: 1,
        })
        .collect();
    let report = export_batch_directory(
        &AssetCatalog::from_workspace(workspace.into()),
        &assets,
        out,
        &PluginRegistry::default(),
        &mut InMemoryHostContext::default(),
        &ExportAssetOptions::default(),
        |_, _| {},
    )?;
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut paths: Vec<String> = report
        .exported_files
        .iter()
        .map(|p| p.strip_prefix(out).unwrap().to_string_lossy().into_owned())
        .collect();
    paths.sort();
    Ok(paths)
}

#[test]
fn repeated_unpacks_reuse_the_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| tmp.path().join(name);
    let first = unpack(&dir("ab"), &["a"]);
    assert_eq!(unpack(&dir("ab"), &["a"]), first);
    unpack(&dir("ab"), &["b"]);
    unpack(&dir("ba"), &["b"]);
    unpack(&dir("ba"), &["a"]);
    let both = unpack(&dir("one"), &["a", "b"]);
    assert_eq!(both.len(), 2);
    assert_same(&tree(&dir("ab")), &tree(&dir("one")));
    assert_same(&tree(&dir("ba")), &tree(&dir("one")));
    // Running it all again adds no `_1` copies.
    assert_eq!(unpack(&dir("one"), &["a", "b"]), both);
    assert_same(&tree(&dir("ab")), &tree(&dir("one")));
}

fn try_run(out: &Path, names: &[&str]) -> crate::ExportResult<BevyExportReport> {
    export_bevy_project(&mut bundles(names), out, &all())
}

/// Every file that the record below `root` names holds what the record says.
fn assert_record_matches(root: &Path, record: &str) {
    let record: Value = serde_json::from_slice(&fs::read(root.join(record)).unwrap()).unwrap();
    let assets = record.get("assets").unwrap_or(&record).clone();
    let assets: BTreeMap<String, Asset> = serde_json::from_value(assets).unwrap();
    assert!(!assets.is_empty());
    for (path, asset) in &assets {
        for (ext, file) in asset.files(path) {
            let bytes = fs::read(root.join(&file)).unwrap();
            assert_eq!(asset.sha256.get(ext), Some(&digest_of(&bytes)), "{file}");
        }
    }
}

/// What runs leave behind of themselves below `root`.
fn leftovers(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with(".devx-") {
                found.push(name);
            } else if path.is_dir() {
                pending.push(path);
            }
        }
    }
    found
}

/// The files of each asset that a run of `bundles` wrote, below `assets`.
fn media(out: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = tree(&out.join("assets"));
    files.retain(|path, _| [".glb", ".png", ".wav"].iter().any(|e| path.ends_with(e)));
    files
}

/// Stops the last export of a sequence at each of its steps in turn. The next export must
/// finish what was begun and end with what a sequence without a failure ends with.
fn interrupt_everywhere(before: &dyn Fn(&Path), last: &[&str]) -> usize {
    let tmp = tempfile::tempdir().unwrap();
    let expected = tmp.path().join("expected");
    before(&expected);
    run(&expected, last);
    let expected = tree(&expected);
    for step in 0.. {
        let out = tmp.path().join(format!("step{step}"));
        before(&out);
        let untouched = tree(&out);
        fault::after(step);
        let result = try_run(&out, last);
        fault::never();
        if result.is_ok() {
            assert_same(&tree(&out), &expected);
            return step;
        }
        if step == 0 {
            // Stopped before the journal: nothing has changed and nothing is left.
            assert_same(&tree(&out), &untouched);
            assert_eq!(leftovers(&out), Vec::<String>::new());
        }
        run(&out, last);
        assert_same(&tree(&out), &expected);
        assert_record_matches(&out.join("assets"), "exports.json");
        assert_eq!(leftovers(&out), Vec::<String>::new(), "step {step}");
    }
    unreachable!()
}

#[test]
fn an_export_that_stops_at_any_step_is_finished_by_the_next() {
    // The run moves the files of `b` and rewrites its documents.
    let steps = interrupt_everywhere(&|out| run(out, &["b"]), &["a"]);
    assert!(steps > 10, "{steps}");
    // This one deletes: with the files of `a` gone, those of `b` take the plain names.
    let without_a = |out: &Path| {
        run(out, &["a"]);
        run(out, &["b"]);
        for name in [
            "models/hero.glb",
            "models/hero.unity.json",
            "ui/icon.png",
            "audio/shot.wav",
        ] {
            fs::remove_file(out.join("assets").join(name)).unwrap();
        }
    };
    let steps = interrupt_everywhere(&without_a, &["b"]);
    assert!(steps > 8, "{steps}");

    let tmp = tempfile::tempdir().unwrap();
    without_a(tmp.path());
    run(tmp.path(), &["b"]);
    // Nothing of `b` stays under its suffix.
    let names: Vec<String> = media(tmp.path()).into_keys().collect();
    assert_eq!(names, ["audio/shot.wav", "models/hero.glb", "ui/icon.png"]);
    assert!(
        !fs::read_dir(tmp.path().join("assets/models"))
            .unwrap()
            .any(|e| e.unwrap().file_name().to_string_lossy().contains('_'))
    );
}

#[test]
fn a_run_that_cannot_write_a_document_harms_no_other_asset() {
    let tmp = tempfile::tempdir().unwrap();
    let one = tmp.path().join("one");
    run(&one, &["a", "b"]);
    for name in ["manifest.json.partial", "losses.json.partial"] {
        let out = tmp.path().join(name);
        run(&out, &["b"]);
        let blocker = out.join("assets").join(name);
        fs::create_dir(&blocker).unwrap();
        // It may fail or not, as long as the next run makes it right.
        let _ = try_run(&out, &["a"]);
        fs::remove_dir(&blocker).unwrap();
        run(&out, &["a"]);
        assert_same(&tree(&out), &tree(&one));
    }

    let dir = |name: &str| tmp.path().join(name);
    unpack(&dir("expected"), &["a", "b"]);
    unpack(&dir("unpack"), &["b"]);
    let blocker = dir("unpack").join("devx-exports.json.partial");
    fs::create_dir(&blocker).unwrap();
    let _ = try_unpack(&dir("unpack"), &["a"]);
    fs::remove_dir(&blocker).unwrap();
    unpack(&dir("unpack"), &["a"]);
    assert_same(&tree(&dir("unpack")), &tree(&dir("expected")));
}

#[test]
fn an_unpack_that_stops_at_any_step_is_finished_by_the_next() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = |name: &str| tmp.path().join(name);
    unpack(&dir("expected"), &["a", "b"]);
    let mut step = 0;
    loop {
        let out = dir(&format!("step{step}"));
        unpack(&out, &["b"]);
        fault::after(step);
        let result = try_unpack(&out, &["a"]);
        fault::never();
        unpack(&out, &["a"]);
        assert_same(&tree(&out), &tree(&dir("expected")));
        assert_record_matches(&out, UNPACK_RECORD);
        assert_eq!(leftovers(&out), Vec::<String>::new(), "step {step}");
        if result.is_ok() {
            break;
        }
        step += 1;
    }
    assert!(step > 3, "{step}");
}

/// One run that exports images into `ui`: the source file, the path id, the name, the content
/// and whether it is a panel's own image. Returns the path of each.
fn images(
    root: &Path,
    previous: &BTreeMap<String, Asset>,
    images: &[(&str, i64, &str, &str, bool)],
) -> (Vec<String>, Resolution) {
    let mut names = Names::new(root, &root.join("in")).unwrap();
    let tokens: Vec<String> = images
        .iter()
        .map(|&(file, id, name, content, panel)| {
            let owner = if panel {
                names.panel_owner(file, id, name)
            } else {
                names.owner(file, id, name)
            };
            names
                .add_image("ui", name, content.as_bytes(), owner)
                .unwrap()
        })
        .collect();
    let (resolution, commit) = names
        .finish(previous, &HashMap::new(), Unowned::Similar)
        .unwrap();
    commit.commit().unwrap();
    let paths = tokens.iter().map(|t| resolution.path(t)).collect();
    (paths, resolution)
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap()
}

#[test]
fn a_recorded_file_that_has_changed_is_neither_moved_nor_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let z = [("z.assets", 1, "icon", "z", false)];
    let (_, first) = images(root, &BTreeMap::new(), &z);
    fs::write(root.join("ui/icon.png"), "edited").unwrap();
    // `a` sorts first and would take the name, and `z` would move.
    let (paths, second) = images(root, &first.assets, &[("a.assets", 1, "icon", "a", false)]);
    assert!(paths[0].starts_with("ui/icon_"), "{paths:?}");
    assert_eq!(second.moved, BTreeMap::new());
    assert_eq!(read(root, "ui/icon.png"), "edited");
    assert_eq!(read(root, &paths[0]), "a");
    // Its own object replaces it, and then it is as recorded again.
    let (paths, third) = images(root, &second.assets, &z);
    assert_eq!(paths, ["ui/icon.png"]);
    assert_eq!(read(root, "ui/icon.png"), "z");
    assert_eq!(third.assets["ui/icon.png"].sha256["png"], digest_of(b"z"));
}

#[test]
fn a_recovery_deletes_only_what_is_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let a = [("a.assets", 1, "icon", "a", false)];
    let z = [("z.assets", 1, "icon", "z", false)];
    let (_, first) = images(root, &BTreeMap::new(), &a);
    let (paths, second) = images(root, &first.assets, &z);
    let suffixed = paths[0].clone();
    fs::remove_file(root.join("ui/icon.png")).unwrap();
    // `z` takes the plain name. The run stops after its journal, before the first change.
    let mut names = Names::new(root, &root.join("in")).unwrap();
    let owner = names.owner("z.assets", 1, "icon");
    names.add_image("ui", "icon", b"z", owner).unwrap();
    let (_, commit) = names
        .finish(&second.assets, &HashMap::new(), Unowned::Similar)
        .unwrap();
    fault::after(1);
    assert!(commit.commit().is_err());
    fault::never();
    fs::write(root.join(&suffixed), "edited").unwrap();
    // A file that has appeared where one has to go stops the recovery, and stays.
    fs::write(root.join("ui/icon.png"), "theirs").unwrap();
    let error = recover(root).unwrap_err().to_string();
    assert!(error.contains("move it away"), "{error}");
    assert_eq!(read(root, "ui/icon.png"), "theirs");
    fs::remove_file(root.join("ui/icon.png")).unwrap();
    recover(root).unwrap();
    assert_eq!(read(root, &suffixed), "edited");
    assert_eq!(read(root, "ui/icon.png"), "z");
    assert_eq!(leftovers(root), Vec::<String>::new());
}

#[test]
fn a_journal_cannot_reach_outside_of_its_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("out");
    fs::create_dir(&root).unwrap();
    fs::write(tmp.path().join("victim"), "v").unwrap();
    fs::create_dir(root.join(".devx-staging-x")).unwrap();
    let journal = json!({"staging": ".devx-staging-x", "moves": {},
        "removes": {"../victim": digest_of(b"v")}});
    fs::write(root.join(JOURNAL), journal.to_string()).unwrap();
    assert!(recover(&root).is_err());
    assert_eq!(read(tmp.path(), "victim"), "v");
}

#[test]
fn a_target_that_is_a_directory_fails_the_run_before_it_changes_anything() {
    let tmp = tempfile::tempdir().unwrap();
    run(tmp.path(), &["b"]);
    fs::remove_file(tmp.path().join("assets/audio/shot.wav")).unwrap();
    fs::create_dir(tmp.path().join("assets/audio/shot.wav")).unwrap();
    let before = tree(tmp.path());
    assert!(try_run(tmp.path(), &["b"]).is_err());
    assert_same(&tree(tmp.path()), &before);
    assert_eq!(leftovers(tmp.path()), Vec::<String>::new());
}

#[test]
fn a_staging_directory_of_the_user_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path();
    fs::create_dir(out.join(".staging")).unwrap();
    fs::write(out.join(".staging/mine"), "mine").unwrap();
    unpack(out, &["a"]);
    assert_eq!(read(out, ".staging/mine"), "mine");
    assert_eq!(leftovers(out), Vec::<String>::new());
    // A run that is given up takes its own directory with it, and no other.
    let first = Names::new(out, out).unwrap();
    let second = Names::new(out, out).unwrap();
    assert_eq!(leftovers(out).len(), 2);
    drop(first);
    assert_eq!(leftovers(out).len(), 1);
    drop(second);
    assert_eq!(leftovers(out), Vec::<String>::new());
    assert_eq!(read(out, ".staging/mine"), "mine");
}

/// Writes `hero(seed)` as loose files, the serialized one in two parts if `split`.
fn loose(folder: &Path, seed: u8, split: bool) {
    fs::create_dir_all(folder).unwrap();
    let bytes = assets_file(hero(seed));
    if split {
        let (first, second) = bytes.split_at(bytes.len() / 2);
        fs::write(folder.join("level0.split0"), first).unwrap();
        fs::write(folder.join("level0.split1"), second).unwrap();
    } else {
        fs::write(folder.join("level0"), bytes).unwrap();
    }
    fs::write(folder.join(format!("hero{seed}.resource")), [seed; 8]).unwrap();
}

fn export(out: &Path, input: &Path) {
    export_bevy_project(&mut load_path(input).unwrap(), out, &all()).unwrap();
}

#[test]
fn two_games_of_one_layout_are_two_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    for split in [true, false] {
        let base = root.join(format!("split-{split}"));
        let out = base.join("out");
        for (game, seed) in [("game1", b'a'), ("game2", b'b')] {
            loose(&base.join(game).join("data"), seed, split);
        }
        // As typed: relative to the working directory, not to the output.
        let relative = PathBuf::from(relative_to(&base, &here));
        export(&out, &relative.join("game1/data"));
        export(&out, &relative.join("game2/data"));
        assert_eq!(media(&out).len(), 6, "{split}: {:?}", media(&out).keys());
        // Neither the form of the path nor a repeat makes another source.
        export(&out, &base.join("game1/data"));
        export(&out, &relative.join("game2/data"));
        assert_eq!(media(&out).len(), 6, "{split}: {:?}", media(&out).keys());
        // The key, which names are made from, has the folders of the input, also when the
        // input is relative and split.
        let record: Value =
            serde_json::from_slice(&fs::read(out.join("assets/exports.json")).unwrap()).unwrap();
        let record = record["assets"].to_string();
        assert!(record.contains("\"key\":\"data/level0\""), "{record}");
    }
}

#[test]
fn names_do_not_depend_on_where_the_output_is() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (game, seed) in [("game1", b'a'), ("game2", b'b')] {
        loose(&root.join(game).join("data"), seed, false);
    }
    // Loaded first, since the second output lies inside an input.
    let mut inputs = ["game1", "game2"].map(|g| load_path(root.join(g).join("data")).unwrap());
    let outputs = [root.join("far/from/all/out"), root.join("game2/data/out")];
    for out in &outputs {
        for workspace in &mut inputs {
            export_bevy_project(workspace, out, &all()).unwrap();
        }
    }
    assert_eq!(media(&outputs[0]).len(), 6);
    assert_same(&media(&outputs[0]), &media(&outputs[1]));
}

#[test]
fn a_string_of_the_game_is_never_taken_for_a_placeholder() {
    let tmp = tempfile::tempdir().unwrap();
    let mut objects = hero(b'a');
    let text = "10~0~20 ~1~";
    for (class, id, object) in &mut objects {
        if *class == ClassId::GameObject && *id == 6 {
            object["m_Name"] = text.into();
        }
    }
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(
        "hero97.resource",
        [b'a'; 8].to_vec(),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    ingest_bytes(
        "a/hero.ab/CAB-a",
        assets_file(objects),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    workspace.finalize_indices();
    export_bevy_project(&mut workspace, tmp.path(), &all()).unwrap();
    let sidecar = read(tmp.path(), "assets/models/hero.unity.json");
    assert!(
        sidecar.contains(&format!("\"name\":\"{text}\"")),
        "{sidecar}"
    );
}

#[test]
fn a_full_export_takes_its_names_from_the_record() {
    let tmp = tempfile::tempdir().unwrap();
    let full = BevyExportOptions {
        assets_only: false,
        ..all()
    };
    let out = tmp.path().join("full");
    // `b` has the plain names until `a`, which sorts first, comes.
    export_bevy_project(&mut bundles(&["b"]), &out, &full).unwrap();
    export_bevy_project(&mut bundles(&["a"]), &out, &full).unwrap();
    let one = tmp.path().join("one");
    run(&one, &["a", "b"]);
    assert_same(&media(&out), &media(&one));
    assert_record_matches(&out.join("assets"), "exports.json");
}

#[test]
fn a_full_export_does_without_a_damaged_record() {
    let tmp = tempfile::tempdir().unwrap();
    run(tmp.path(), &["a"]);
    let record = tmp.path().join("assets/exports.json");
    for damage in ["{", "[]", r#"{"assets":{"ui/icon.png":{}}}"#] {
        fs::write(&record, damage).unwrap();
        // A run that adds to the output has to stop.
        assert!(try_run(tmp.path(), &["a"]).is_err());
        let full = BevyExportOptions {
            assets_only: false,
            ..all()
        };
        export_bevy_project(&mut bundles(&["a"]), tmp.path(), &full).unwrap();
        assert_record_matches(&tmp.path().join("assets"), "exports.json");
    }
}

#[test]
fn files_clash_by_their_whole_path_without_regard_to_case() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("run");
    fs::create_dir(&root).unwrap();
    let two = [
        ("a.assets", 1, "Icon", "A", false),
        ("z.assets", 1, "icon", "z", false),
    ];
    let (paths, _) = images(&root, &BTreeMap::new(), &two);
    assert_eq!(paths[0], "ui/Icon.png");
    assert!(paths[1].starts_with("ui/icon_"), "{paths:?}");

    // So is a name that is held before the others are handed out, here by a changed file.
    let root = tmp.path().join("held");
    fs::create_dir(&root).unwrap();
    let (_, first) = images(&root, &BTreeMap::new(), &two[..1]);
    fs::write(root.join("ui/Icon.png"), "edited").unwrap();
    let (paths, _) = images(&root, &first.assets, &two[1..]);
    assert!(paths[0].starts_with("ui/icon_"), "{paths:?}");

    // A file without a record is in the way whatever its case.
    let root = tmp.path().join("unowned");
    fs::create_dir_all(root.join("ui")).unwrap();
    fs::write(root.join("ui/ICON.png"), "theirs").unwrap();
    let (paths, _) = images(&root, &BTreeMap::new(), &two[1..]);
    assert!(paths[0].starts_with("ui/icon_"), "{paths:?}");
    assert_eq!(read(&root, "ui/ICON.png"), "theirs");

    // A model and its sidecar keep one name.
    let root = tmp.path().join("models");
    fs::create_dir(&root).unwrap();
    let mut names = Names::new(&root, &root.join("in")).unwrap();
    let tokens = [("a.assets", "Hero"), ("z.assets", "hero")].map(|(file, stem)| {
        let token = names.stage("models", "glb");
        fs::write(&token.file, file).unwrap();
        fs::write(names.companion(&token, "unity.json"), "{}").unwrap();
        let owner = names.owner(file, 1, stem);
        names.claim(&token, stem, owner, &["unity.json"]);
        token
    });
    let (resolution, commit) = names
        .finish(&BTreeMap::new(), &HashMap::new(), Unowned::Similar)
        .unwrap();
    commit.commit().unwrap();
    assert_eq!(resolution.path(&tokens[0].path), "models/Hero.glb");
    let other = resolution.path(&tokens[1].path);
    assert!(other.starts_with("models/hero_"), "{other}");
    for path in ["models/Hero.glb", &other] {
        let sidecar = path.replace(".glb", ".unity.json");
        assert!(root.join(&sidecar).is_file(), "{sidecar}");
    }

    // Extensions that differ are different paths.
    let out = tmp.path().join("unpack");
    let mut unpack = Unpack::open(&out, &tmp.path().join("in")).unwrap();
    for (path, source) in [("cfg.txt", "a.assets"), ("cfg.json", "z.assets")] {
        unpack.add(path, b"x", source, 1).unwrap();
    }
    assert_eq!(
        unpack.finish().unwrap(),
        [out.join("cfg.txt"), out.join("cfg.json")]
    );
}

#[test]
fn a_sprite_has_the_plain_name_before_a_panel_image() {
    let tmp = tempfile::tempdir().unwrap();
    // By its source alone the panel's image would be first.
    let both = [
        ("a.assets", 1, "frame", "panel", true),
        ("z.assets", 1, "frame", "sprite", false),
    ];
    let (paths, _) = images(tmp.path(), &BTreeMap::new(), &both);
    assert!(paths[0].starts_with("ui/frame_"), "{paths:?}");
    assert_eq!(paths[1], "ui/frame.png");
}

#[test]
fn a_file_that_one_object_still_holds_has_not_moved() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let shared = [
        ("a.assets", 1, "icon", "same", false),
        ("z.assets", 1, "icon", "same", false),
    ];
    let (paths, first) = images(root, &BTreeMap::new(), &shared);
    assert_eq!(paths, ["ui/icon.png", "ui/icon.png"]);
    // `z` has changed and leaves the shared file. `a` keeps it, and so its references.
    let (paths, second) = images(
        root,
        &first.assets,
        &[("z.assets", 1, "icon", "new", false)],
    );
    assert!(paths[0].starts_with("ui/icon_"), "{paths:?}");
    assert_eq!(second.moved, BTreeMap::new());
    assert_eq!(read(root, "ui/icon.png"), "same");
    assert_eq!(read(root, &paths[0]), "new");
}

#[test]
fn an_image_that_runs_share_names_all_of_its_objects() {
    let tmp = tempfile::tempdir().unwrap();
    // `a2` holds what `a` holds.
    run(tmp.path(), &["a"]);
    run(tmp.path(), &["a2"]);
    let sources: Vec<String> = ["a/hero.ab/CAB-a", "a2/hero.ab/CAB-a2"]
        .map(String::from)
        .into();
    let manifest = manifest(tmp.path());
    let icons: Vec<_> = manifest.ui_sprites.iter().collect();
    assert_eq!(icons.len(), 1);
    let named: Vec<&String> = icons[0].sources.iter().map(|s| &s.source_file).collect();
    assert_eq!(named, sources.iter().collect::<Vec<_>>());
    let ledger: Value = serde_json::from_str(&read(tmp.path(), "assets/exports.json")).unwrap();
    let holds: Vec<&String> = ledger["outputs"]["ui/icon.png"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(holds, sources.iter().collect::<Vec<_>>());
}

#[test]
fn nothing_is_written_over_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    run(&out, &["b"]);
    // A second link to each file sees what is written into it, and nothing of a file that
    // another one replaces.
    let links = tmp.path().join("links");
    let before = tree(&out);
    for name in before.keys() {
        let link = links.join(name);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::hard_link(out.join(name), link).unwrap();
    }
    let raw: Vec<Vec<u8>> = before
        .keys()
        .map(|n| fs::read(out.join(n)).unwrap())
        .collect();
    run(&out, &["a"]);
    for (name, bytes) in before.keys().zip(raw) {
        assert_eq!(
            String::from_utf8_lossy(&fs::read(links.join(name)).unwrap()),
            String::from_utf8_lossy(&bytes),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_scene_texture_is_renamed_into_place() {
    let tmp = tempfile::tempdir().unwrap();
    let mut objects = hero(b'a');
    for (class, _, object) in &mut objects {
        if *class == ClassId::MeshRenderer {
            object["m_Materials"] = json!([to(70)]);
        }
    }
    objects.push((
        ClassId::Material,
        70,
        json!({"m_Name": "mat", "m_SavedProperties":
            {"m_TexEnvs": [{"first": "_MainTex", "second": {"m_Texture": to(50)}}]}}),
    ));
    let mut workspace = UnityWorkspaceData::new("sample".into());
    ingest_bytes(
        "scene/a/hero.ab/CAB-a",
        assets_file(objects),
        ContainerKind::SerializedFile,
        &mut workspace,
    )
    .unwrap();
    workspace.finalize_indices();
    let out = tmp.path().join("out");
    export_bevy_project(&mut workspace, &out, &all()).unwrap();
    let textures = out.join("assets/scenes/textures");
    let texture = fs::read_dir(&textures)
        .unwrap()
        .next()
        .expect("the scene has a texture")
        .unwrap()
        .path();
    // Writing into this path would go through the link; renaming over it replaces it.
    let elsewhere = tmp.path().join("elsewhere.png");
    fs::remove_file(&texture).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &texture).unwrap();
    export_bevy_project(&mut workspace, &out, &all()).unwrap();
    assert!(!elsewhere.exists());
    assert!(fs::symlink_metadata(&texture).unwrap().is_file());
}

#[test]
fn an_unpacked_asset_cannot_take_the_name_of_the_record() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path();
    let taken = [
        "devx-exports.json",
        "DevX-Exports.JSON",
        ".devx-journal.json",
    ];
    for round in 0..2 {
        let mut unpack = Unpack::open(out, &out.join("in")).unwrap();
        for (id, name) in (1..).zip(taken) {
            unpack.add(name, name.as_bytes(), "a.assets", id).unwrap();
        }
        let paths = unpack.finish().unwrap();
        for (path, name) in paths.iter().zip(taken) {
            assert_eq!(fs::read(path).unwrap(), name.as_bytes(), "{round} {path:?}");
        }
        assert_record_matches(out, UNPACK_RECORD);
    }
    // Nor can a name lead outside of the directory.
    let inner = out.join("inner");
    let mut unpack = Unpack::open(&inner, &out.join("in")).unwrap();
    unpack.add("../escape.txt", b"x", "a.assets", 1).unwrap();
    assert_eq!(unpack.finish().unwrap(), [inner.join("escape.txt")]);
}

/// Gives one, seven or all of the bytes asked for in turn.
struct Trickle<'a>(&'a [u8], usize);

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.1 += 1;
        let most = [1, 7, usize::MAX][self.1 % 3];
        let len = most.min(into.len()).min(self.0.len());
        into[..len].copy_from_slice(&self.0[..len]);
        self.0 = &self.0[len..];
        Ok(len)
    }
}

#[test]
fn tokens_are_replaced_in_a_stream_as_in_a_text() {
    let tokens: HashMap<String, String> = [("~run-1~", "one"), ("~run-23~", "a longer name")]
        .map(|(token, stem)| (token.to_owned(), stem.to_owned()))
        .into();
    let odd = "~run-1~ ~~ ~run-2~run-23~ ~run-4~ é~run-1~~run-1~ ~run-1 ~";
    // Across the end of a block, at every place in a token.
    let long: String = (0..10)
        .map(|at| "x".repeat((1 << 16) - at) + "~run-23~")
        .collect();
    for text in ["", "~", "~run-1~", odd, &long, &"~run-1~y".repeat(30_000)] {
        for trickled in [false, true] {
            let mut out = Vec::new();
            if trickled {
                stream_tokens(Trickle(text.as_bytes(), 0), &tokens, &mut out).unwrap();
            } else {
                stream_tokens(text.as_bytes(), &tokens, &mut out).unwrap();
            }
            assert!(out == replace_tokens(text, &tokens).as_bytes());
        }
        let mut out = Vec::new();
        stream_tokens(text.as_bytes(), &HashMap::new(), &mut out).unwrap();
        assert!(out == text.as_bytes());
    }
}
