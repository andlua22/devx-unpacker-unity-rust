use super::*;
use crate::bevy_export::{BevyExportOptions, export_bevy_project};
use crate::names::Names;
use crate::repack::{BundleFileEntry, build_unityfs_bundle};
use crate::runtime_scene::tests::{assets_file_with_externals, renderer, triangle};
use devx_unity_io::load_path;
use devx_unity_schema::{BevyExportManifest, BevyMediaEntry};
use rabex::files::bundlefile::CompressionType;
use rabex::objects::ClassId;
use serde_json::{Value, json};
use std::fs;
use std::io::Write as _;

type Objects = Vec<(ClassId, i64, Value)>;

fn bundle(cab: &str, externals: &[&str], objects: Objects) -> Vec<u8> {
    let entry = BundleFileEntry {
        name: cab.to_owned(),
        bytes: assets_file_with_externals(externals, objects),
        is_serialized_file: true,
    };
    build_unityfs_bundle("2021.3.23f1", &[entry], CompressionType::None).unwrap()
}

fn texture(name: &str, red: u8) -> Value {
    json!({"m_Name": name, "m_Width": 1, "m_Height": 1, "m_TextureFormat": 4, "m_MipCount": 1,
           "m_ImageCount": 1, "m_TextureDimension": 2, "m_CompleteImageSize": 4,
           "image data": [red, 0, 0, 255]})
}

/// A model whose material and texture are in the bundle of `CAB-paint`.
fn model() -> Vec<u8> {
    let mut objects = renderer(1, 20, &[]);
    objects[3].2["m_Materials"] = json!([{"m_FileID": 1, "m_PathID": 30}]);
    objects.push((ClassId::Mesh, 20, triangle()));
    bundle("CAB-model", &["archive:/CAB-paint/CAB-paint"], objects)
}

/// A material, its texture and a second texture that nothing uses.
fn paint(red: u8) -> Vec<u8> {
    let env = json!({"first": "_MainTex", "second": {"m_Texture": {"m_PathID": 31}}});
    let material = json!({"m_Name": "Paint", "m_SavedProperties": {"m_TexEnvs": [env]}});
    bundle(
        "CAB-paint",
        &[],
        vec![
            (ClassId::Material, 30, material),
            (ClassId::Texture2D, 31, texture("skin", red)),
            (ClassId::Texture2D, 32, texture("spare", 9)),
        ],
    )
}

/// A skinned model of one bone, `Bone`.
fn skinned() -> Vec<u8> {
    let one = json!({"x": 1.0, "y": 1.0, "z": 1.0});
    let node = |id: i64, name: &str, father: i64, child: Option<i64>, component: Option<i64>| {
        let components: Vec<_> = std::iter::once(id + 1)
            .chain(component)
            .map(|c| json!({"component": {"m_PathID": c}}))
            .collect();
        let children: Vec<_> = child.iter().map(|&c| json!({"m_PathID": c})).collect();
        [
            (
                ClassId::GameObject,
                id,
                json!({"m_Component": components, "m_Name": name, "m_IsActive": true}),
            ),
            (
                ClassId::Transform,
                id + 1,
                json!({"m_GameObject": {"m_PathID": id}, "m_Father": {"m_PathID": father},
                       "m_Children": children, "m_LocalRotation": {"w": 1.0},
                       "m_LocalScale": one}),
            ),
        ]
    };
    let mut objects = Vec::from(node(1, "Hero", 0, Some(11), None));
    objects.extend(node(10, "Bone", 2, None, Some(12)));
    let skin = json!({"m_GameObject": {"m_PathID": 10}, "m_Enabled": true,
                      "m_Mesh": {"m_PathID": 20}});
    objects.push((ClassId::SkinnedMeshRenderer, 12, skin));
    objects.push((ClassId::Mesh, 20, triangle()));
    bundle("CAB-hero", &[], objects)
}

fn clips(cab: &str, names: &[(&str, &str)]) -> Vec<u8> {
    let objects = names
        .iter()
        .zip(1..)
        .map(|(&(name, path), id)| {
            let key = |time: f32| json!({"time": time, "value": {"x": time, "y": 0.0, "z": 0.0}});
            let curve = json!({"path": path, "curve": {"m_Curve": [key(0.0), key(1.0)]}});
            let clip = json!({"m_Name": name, "m_SampleRate": 30.0, "m_PositionCurves": [curve]});
            (ClassId::AnimationClip, id, clip)
        })
        .collect();
    bundle(cab, &[], objects)
}

#[test]
fn clips_of_other_bundles_go_to_models_as_in_one_export() {
    let setup = Setup::new();
    let input = setup.path("in");
    fs::create_dir_all(input.join("anim")).unwrap();
    fs::write(input.join("model/man_hero.ab"), skinned()).unwrap();
    // The showcase takes one clip of a name, so the second `walk` is a loose one.
    let first = clips("CAB-a", &[("walk", "Bone"), ("lost", "Nowhere")]);
    fs::write(input.join("anim/a.ab"), first).unwrap();
    fs::write(input.join("anim/b.ab"), clips("CAB-b", &[("walk", "Bone")])).unwrap();

    let report = setup.run("out", false).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    // The clip bundles and every bundle that draws something.
    assert_eq!((report.surveys, report.planned), (5, 7));

    let whole = setup.path("whole");
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    options.remove_limits();
    let mut workspace = load_path(input).unwrap();
    let exported = export_bevy_project(&mut workspace, &whole, &options).unwrap();
    let count = exported.object_counts["AnimationClip"];
    assert_eq!((count.written, count.lost), (2, 1));

    let (ours, theirs) = (setup.path("out/assets"), whole.join("assets"));
    let same = |path: &str| {
        let read = |root: &Path| fs::read(root.join(path)).unwrap();
        assert!(read(&ours) == read(&theirs), "{path} differs");
    };
    same("models/man_hero.glb");
    assert_eq!(
        json_of(&ours.join("losses.json")),
        json_of(&theirs.join("losses.json"))
    );

    let again = setup.run("out", false).unwrap();
    assert_eq!(
        (again.surveys_cached, again.cached, again.exported),
        (5, 7, 0)
    );
}

#[test]
fn a_showcase_clip_that_no_model_takes_keeps_its_events_as_in_one_export() {
    let setup = Setup::new();
    let input = setup.path("in");
    fs::create_dir_all(input.join("anim")).unwrap();
    fs::write(input.join("model/man_hero.ab"), skinned()).unwrap();
    // Listed for the showcase of the hero's gender, which has no node of that path.
    let key = |time: f32| json!({"time": time, "value": {"x": time, "y": 0.0, "z": 0.0}});
    let curve = json!({"path": "Nowhere", "curve": {"m_Curve": [key(0.0), key(1.0)]}});
    let clip = json!({"m_Name": "wave", "m_SampleRate": 30.0, "m_PositionCurves": [curve],
                      "m_Events": [{"time": 0.5, "functionName": "PlaySound", "intParameter": 7}]});
    let wave = bundle("CAB-wave", &[], vec![(ClassId::AnimationClip, 1, clip)]);
    fs::write(input.join("anim/wave.ab"), wave).unwrap();

    let report = setup.run("out", false).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let whole = setup.path("whole");
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    options.remove_limits();
    let mut workspace = load_path(input).unwrap();
    export_bevy_project(&mut workspace, &whole, &options).unwrap();

    let (ours, theirs) = (setup.path("out/assets"), whole.join("assets"));
    let sidecar = json_of(&theirs.join("animations/wave.json"));
    assert_eq!(sidecar["clips"][0]["events"][0]["int"], 7);
    assert_eq!(json_of(&ours.join("animations/wave.json")), sidecar);
    assert_eq!(
        json_of(&ours.join("losses.json")),
        json_of(&theirs.join("losses.json"))
    );
}

/// An input folder, a profile for all of it, and an output directory beside them.
struct Setup {
    dir: tempfile::TempDir,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        for folder in ["model", "tex", "ui/icons"] {
            fs::create_dir_all(input.join(folder)).unwrap();
        }
        fs::write(input.join("model/hero.ab"), model()).unwrap();
        // A second model of the same name, in another folder.
        fs::create_dir_all(input.join("model/other")).unwrap();
        fs::write(input.join("model/other/hero.ab"), {
            let mut objects = renderer(1, 20, &[]);
            objects.push((ClassId::Mesh, 20, triangle()));
            bundle("CAB-other", &[], objects)
        })
        .unwrap();
        fs::write(input.join("tex/paint.ab"), paint(200)).unwrap();
        // A raw texture, which is a UI image only if no bundle has a sprite.
        let icon = vec![(ClassId::Texture2D, 1, texture("coin", 5))];
        fs::write(
            input.join("ui/icons/coin.ab"),
            bundle("CAB-coin", &[], icon),
        )
        .unwrap();
        let setup = Self { dir };
        setup.profile("steps:\n- name: all\n  input: in\n  bevy: {}\n");
        setup
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn profile(&self, text: &str) {
        fs::write(self.path("profile.yaml"), text).unwrap();
    }

    fn options(&self, out: &str, resume: bool) -> RunOptions {
        RunOptions {
            profile: Some(self.path("profile.yaml")),
            out: self.path(out),
            jobs: 2,
            max_memory_mb: 4096,
            resume,
            replace_profile: false,
            runner: Runner::Inline,
        }
    }

    fn run(&self, out: &str, resume: bool) -> Result<Report> {
        run(&self.options(out, resume), &mut |_| {})
    }

    /// A resumed run in which every job that has to run fails.
    fn run_failing(&self, out: &str) -> Report {
        let options = RunOptions {
            runner: Runner::Process(vec!["false".into()]),
            ..self.options(out, true)
        };
        run(&options, &mut |_| {}).unwrap()
    }
}

/// Every file below `root` by its path.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut paths = Vec::new();
    units::walk(root, root, &mut paths).unwrap();
    paths
        .into_iter()
        .map(|path| {
            let bytes = fs::read(root.join(&path)).unwrap();
            (path, bytes)
        })
        .collect()
}

fn json_of(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn the_output_is_that_of_one_export_over_all_bundles() {
    let setup = Setup::new();
    let report = setup.run("out", false).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!((report.planned, report.cached, report.exported), (4, 0, 4));

    let whole = setup.path("whole");
    let mut options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    options.remove_limits();
    let mut workspace = load_path(setup.path("in")).unwrap();
    export_bevy_project(&mut workspace, &whole, &options).unwrap();

    let (ours, theirs) = (setup.path("out/assets"), whole.join("assets"));
    let assets = |root: &Path| -> Vec<String> { files(root).into_keys().collect() };
    assert_eq!(assets(&ours), assets(&theirs));
    for (path, bytes) in files(&theirs) {
        // The record of exports lists where the input is from the output directory.
        if !matches!(
            path.as_str(),
            "manifest.json" | "exports.json" | "validation.json"
        ) {
            assert!(files(&ours)[&path] == bytes, "{path} differs");
        }
    }
    let losses = |root: &Path| json_of(&root.join("losses.json"));
    assert_eq!(losses(&ours), losses(&theirs));
    let sorted = |root: &Path, list: &str| -> Vec<String> {
        let mut entries: Vec<String> = json_of(&root.join("manifest.json"))[list]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect();
        entries.sort();
        entries
    };
    for list in ["scenes", "characters", "props", "ui_sprites"] {
        assert_eq!(sorted(&ours, list), sorted(&theirs, list), "{list}");
    }
}

#[test]
fn a_second_run_is_cached_and_a_stopped_one_is_resumed() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let out = setup.path("out");
    let complete = files(&out);
    let again = setup.run("out", false).unwrap();
    assert_eq!(
        (again.cached, again.exported, again.synced.written),
        (4, 0, 0)
    );
    assert_eq!(files(&out), complete);

    // As a run that stopped after two jobs, in the middle of the third.
    let other = setup.path("other");
    setup.run("other", false).unwrap();
    let log = other.join(".devx-pipeline/log.jsonl");
    let lines: Vec<String> = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let mut stopped = lines[..4].join("\n");
    stopped.push_str("\n{\"event\":\"jo");
    fs::write(&log, stopped).unwrap();
    fs::remove_dir_all(other.join("assets")).unwrap();
    let jobs: Vec<_> = fs::read_dir(other.join(".devx-pipeline/jobs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    fs::remove_dir_all(&jobs[0]).unwrap();
    // A kept file that has changed is made again.
    let kept = jobs[1].join("job.json");
    fs::write(kept, "{}").unwrap();
    assert!(!status(&other).unwrap().complete);
    let refused = setup.run("other", false).unwrap_err().to_string();
    assert!(refused.contains("--resume"), "{refused}");
    let resumed = setup.run("other", true).unwrap();
    assert_eq!((resumed.cached, resumed.exported), (2, 2));
    assert_eq!(files(&other), complete);
    let status = status(&other).unwrap();
    assert!(status.complete && status.changed.is_empty());
    assert_eq!(status.steps["all"].done, 4);
}

#[test]
fn a_run_stopped_while_publishing_is_finished() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let out = setup.path("out");
    let complete = files(&out);
    // The log ends with what was about to be published, and only some of it got there.
    let log = out.join(".devx-pipeline/log.jsonl");
    let text = fs::read_to_string(&log).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    assert_eq!(lines.pop().as_deref(), Some("{\"event\":\"end\"}"));
    let published = lines.pop().unwrap();
    lines.push(published.replace("\"published\"", "\"publishing\""));
    fs::write(&log, lines.join("\n") + "\n").unwrap();
    fs::remove_file(out.join("assets/ui/coin.png")).unwrap();
    fs::remove_file(out.join("assets/manifest.json")).unwrap();

    let resumed = setup.run("out", true).unwrap();
    assert_eq!((resumed.cached, resumed.synced.written), (4, 2));
    assert_eq!(files(&out), complete);
}

#[test]
fn a_changed_bundle_is_exported_again_and_so_is_what_depends_on_it() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    fs::write(setup.path("in/tex/paint.ab"), paint(100)).unwrap();
    let report = setup.run("out", false).unwrap();
    // The paint itself and the model that wears it.
    assert_eq!((report.cached, report.exported), (2, 2));
}

#[test]
fn only_files_that_the_log_owns_are_removed_or_replaced() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let out = setup.path("out");
    let mine = out.join("assets/ui/mine.png");
    fs::write(&mine, "not the pipeline's").unwrap();
    let coin = out.join("assets/ui/coin.png");
    assert!(coin.is_file());

    // Without the icon bundle its image is stale.
    setup.profile("steps:\n- name: all\n  input: in\n  bundles: [model, tex]\n  bevy: {}\n");
    let report = setup.run("out", false).unwrap();
    assert!(!coin.exists(), "a stale file of the pipeline is removed");
    assert!(mine.is_file(), "a file of someone else stays");
    assert_eq!(report.synced.removed, 1);

    // A file of someone else where the pipeline has to write stops the publish.
    fs::write(&coin, "not the pipeline's either").unwrap();
    let before = files(&out.join("assets"));
    setup.profile("steps:\n- name: all\n  input: in\n  bevy: {}\n");
    let refused = setup.run("out", false).unwrap_err().to_string();
    assert!(refused.contains("assets/ui/coin.png"), "{refused}");
    assert_eq!(files(&out.join("assets")), before);
    fs::remove_file(&coin).unwrap();
    setup.run("out", true).unwrap();
    assert!(coin.is_file());

    // A published file that was changed is not removed when it goes stale.
    fs::write(&coin, "edited").unwrap();
    setup.profile("steps:\n- name: all\n  input: in\n  bundles: [model, tex]\n  bevy: {}\n");
    let report = setup.run("out", false).unwrap();
    assert_eq!(report.synced.kept, ["assets/ui/coin.png"]);
    assert_eq!(fs::read(&coin).unwrap(), b"edited");
}

#[test]
fn unpack_and_glb_steps_write_the_picked_files() {
    let setup = Setup::new();
    setup.profile(
        "input: in\nsteps:\n\
         - name: skins\n  bundles: [tex/]\n  out: ui\n  unpack:\n    class: Texture2D\n    pick: {skin.png: scopes/sight.png}\n\
         - name: models\n  bundles: [model/hero]\n  out: models\n  glb: {zero_root: true}\n",
    );
    let report = setup.run("out", false).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let out = setup.path("out");
    assert!(out.join("ui/scopes/sight.png").is_file());
    assert!(out.join("models/hero.glb").is_file());
    assert!(!out.join("ui/scopes/spare.png").exists());

    setup.profile(
        "input: in\nsteps:\n- name: models\n  bundles: [model/]\n  except: [other]\n  glb: {}\n",
    );
    let report = setup.run("excepted", false).unwrap();
    assert_eq!((report.planned, report.exported), (1, 1));

    setup.profile("input: in\nsteps:\n- name: skins\n  unpack:\n    pick: {none.png: none.png}\n");
    let report = setup.run("missing", false).unwrap();
    assert!(
        report.failed[0].0.contains("none.png"),
        "{:?}",
        report.failed
    );
}

#[test]
fn a_glb_step_publishes_the_sidecar_of_its_clips_and_what_they_lose() {
    // A clip with an event and a curve for each of `paths`.
    let walk = |paths: &[&str]| {
        let curves: Vec<_> = paths
            .iter()
            .map(|path| {
                let key = |time: f32| json!({"time": time, "value": {"x": time, "y": 0.0}});
                json!({"path": path, "curve": {"m_Curve": [key(0.0), key(1.0)]}})
            })
            .collect();
        let event = json!({"time": 0.5, "functionName": "Say", "data": "hello"});
        let clip = json!({"m_Name": "walk", "m_SampleRate": 30.0, "m_PositionCurves": curves,
                          "m_Events": [event]});
        bundle("CAB-walk", &[], vec![(ClassId::AnimationClip, 1, clip)])
    };
    let setup = Setup::new();
    fs::create_dir_all(setup.path("in/anim")).unwrap();
    fs::write(setup.path("in/model/man_hero.ab"), skinned()).unwrap();
    fs::write(setup.path("in/anim/walk.ab"), walk(&["Bone", "Nowhere"])).unwrap();
    setup.profile(
        "input: in\nsteps:\n- name: models\n  bundles: [model/man_hero]\n  with: [anim/]\n  \
         out: models\n  glb: {}\n",
    );

    let report = setup.run("out", false).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    let models = setup.path("out/models");
    let names = || -> Vec<String> { files(&models).into_keys().collect() };
    assert_eq!(
        names(),
        ["losses.json", "man_hero.clips.json", "man_hero.glb"]
    );
    let sidecar = json_of(&models.join("man_hero.clips.json"));
    assert_eq!(sidecar["clips"][0]["events"][0]["string"], "hello");
    let losses = json_of(&models.join("losses.json"));
    assert_eq!(losses.as_array().unwrap().len(), 1, "{losses}");
    assert_eq!(losses[0]["stage"], "curve");
    let reason = losses[0]["reason"].as_str().unwrap();
    assert!(reason.starts_with("filter: 1 of 2 transform curves"), "{reason}");

    // A job from the cache says the same.
    let again = setup.run("out", false).unwrap();
    assert_eq!((again.cached, again.synced.written), (1, 0));
    assert_eq!(json_of(&models.join("losses.json")), losses);

    // With nothing lost any more, the record of the loss goes.
    fs::write(setup.path("in/anim/walk.ab"), walk(&["Bone"])).unwrap();
    setup.run("out", false).unwrap();
    assert_eq!(names(), ["man_hero.clips.json", "man_hero.glb"]);
}

#[test]
fn a_directory_is_loaded_in_the_order_of_its_names() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["m", "c", "x", "a", "k", "b", "z", "d", "q", "f"] {
        fs::write(dir.path().join(format!("{name}.ab")), paint(1)).unwrap();
    }
    let workspace = load_path(dir.path()).unwrap();
    let loaded: Vec<&str> = workspace
        .files
        .iter()
        .map(|f| f.virtual_path.as_str())
        .collect();
    let mut sorted = loaded.clone();
    sorted.sort_unstable();
    assert_eq!(loaded, sorted);
}

#[test]
fn a_profile_is_checked() {
    let base = Path::new(".");
    let refused = |text: &str| Profile::parse(text, base).unwrap_err();
    let step = |body: &str| format!("input: in\nsteps:\n- name: a\n{body}");
    assert!(refused(&step("")).contains("one of"));
    assert!(refused(&step("  bevy: {}\n  glb: {}\n")).contains("one of"));
    assert!(refused(&step("  bevy: {max_props: 3}\n")).contains("max_props"));
    assert!(refused(&step("  out: ../x\n  bevy: {}\n")).contains("below"));
    assert!(refused(&step("  unpack: {pick: {a.png: /etc/a.png}}\n")).contains("below"));
    assert!(Profile::parse(&step("  bevy: {disable: [audio, ui_panels]}\n"), base).is_ok());
    let options = BevyStep {
        disable: vec![Kind::Audio],
        ..BevyStep::default()
    }
    .options();
    assert_eq!(
        (options.max_audio, options.max_fonts, options.all),
        (Some(0), None, true)
    );
}

/// What is published: everything in the output but the pipeline's own directory.
fn published(out: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = files(out);
    all.retain(|path, _| !path.starts_with(".devx-pipeline"));
    all
}

/// Two bundles of one name, so one GLB has the plain name and one a suffix.
const TWINS: &str = "steps:\n- name: models\n  input: in\n  bundles: [model/]\n  out: models\n  glb: {}\n";

#[test]
fn a_failed_job_publishes_nothing_over_an_earlier_publish() {
    for profile in [TWINS, "steps:\n- name: all\n  input: in\n  bevy: {}\n"] {
        // Whichever of the two fails.
        for (bundle, other) in [("model/hero.ab", 7), ("model/other/hero.ab", 8)] {
            let setup = Setup::new();
            setup.profile(profile);
            setup.run("out", false).unwrap();
            let out = setup.path("out");
            let before = published(&out);
            let mut objects = renderer(1, 20, &[]);
            objects.push((ClassId::Mesh, 20, triangle()));
            objects.push((ClassId::Texture2D, 40, texture("new", other)));
            fs::write(setup.path("in").join(bundle), bundle_of(objects)).unwrap();

            let report = setup.run_failing("out");
            assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
            assert!(report.failed[0].0.ends_with(bundle), "{:?}", report.failed);
            assert!(report.held);
            assert_eq!(published(&out), before);
            assert_eq!(status(&out).unwrap().failed.len(), 1);

            let mended = setup.run("out", true).unwrap();
            assert!(mended.failed.is_empty() && !mended.held);
        }
    }
}

#[test]
fn a_first_run_publishes_what_did_not_fail() {
    let setup = Setup::new();
    setup.profile("input: in\nsteps:\n- name: skins\n  unpack:\n    pick: {skin.png: a.png, none.png: b.png}\n");
    let report = setup.run("out", false).unwrap();
    assert!(!report.failed.is_empty() && !report.held);
    assert!(setup.path("out/a.png").is_file());
}

fn bundle_of(objects: Objects) -> Vec<u8> {
    bundle("CAB-changed", &[], objects)
}

#[test]
fn a_second_run_into_one_directory_is_refused_while_the_first_goes_on() {
    let setup = Setup::new();
    let out = setup.path("out");
    let mut refusals = Vec::new();
    run(&setup.options("out", false), &mut |_| {
        assert_eq!(status(&out).unwrap().running, Some(std::process::id()));
        refusals.push(setup.run("out", true).map(|_| ()));
    })
    .unwrap();
    assert!(!refusals.is_empty());
    for refused in refusals {
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("is running"), "{refused}");
    }
    assert_eq!(status(&out).unwrap().running, None);

    // The file stays, and a lock on it is what counts, not what it says.
    let lock = out.join(".devx-pipeline/lock");
    let held = fs::File::open(&lock).unwrap();
    held.try_lock().unwrap();
    fs::write(&lock, "").unwrap();
    assert!(setup.run("out", false).is_err());
    drop(held);
    setup.run("out", false).unwrap();
    assert_eq!(fs::read(&lock).unwrap(), b"");
}

/// Publishes `skin.png` and `spare.png` into `ui`, then sets up a run that wants them in
/// `to` instead.
fn moved_skins(to: &str) -> Setup {
    let setup = Setup::new();
    let unpack = |out: &str| {
        format!(
            "input: in\nsteps:\n- name: skins\n  bundles: [tex/]\n  out: {out}\n  \
             unpack: {{pick: {{skin.png: skin.png, spare.png: spare.png}}}}\n"
        )
    };
    setup.profile(&unpack("ui"));
    setup.run("out", false).unwrap();
    setup.profile(&unpack(to));
    setup
}

#[test]
fn a_file_where_a_directory_has_to_go_stops_the_publish_before_it_starts() {
    for user in ["new", "new/deeper"] {
        let setup = moved_skins("new/deeper/still");
        let out = setup.path("out");
        fs::create_dir_all(out.join(user).parent().unwrap()).unwrap();
        fs::write(out.join(user), "mine").unwrap();
        let before = published(&out);
        let refused = setup.run("out", false).unwrap_err().to_string();
        assert!(refused.ends_with(&format!(": {user}")), "{refused}");
        assert_eq!(published(&out), before);
    }

    // A directory that the run only creates, with nothing in it.
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let out = setup.path("out");
    fs::remove_dir(out.join("assets/audio")).unwrap();
    fs::write(out.join("assets/audio"), "mine").unwrap();
    fs::write(setup.path("in/tex/paint.ab"), paint(100)).unwrap();
    let before = published(&out);
    let refused = setup.run("out", false).unwrap_err().to_string();
    assert!(refused.contains("assets/audio"), "{refused}");
    assert_eq!(published(&out), before);
}

#[test]
fn a_stale_file_that_stands_where_a_directory_goes_is_removed_first() {
    let setup = Setup::new();
    let pick = |to: &str| {
        format!("input: in\nsteps:\n- name: skins\n  unpack:\n    pick: {{skin.png: {to}}}\n")
    };
    setup.profile(&pick("a.png"));
    setup.run("out", false).unwrap();
    setup.profile(&pick("a.png/b.png"));
    let report = setup.run("out", false).unwrap();
    assert_eq!((report.synced.removed, report.synced.written), (1, 1));
    assert!(setup.path("out/a.png/b.png").is_file());
}

#[test]
fn a_log_that_names_a_file_outside_the_output_is_refused() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let victim = setup.path("victim.txt");
    fs::write(&victim, "mine").unwrap();
    let log = setup.path("out/.devx-pipeline/log.jsonl");
    let text = fs::read_to_string(&log).unwrap();
    let sha = digest(b"mine");
    for (event, name) in [
        ("published", "../victim.txt"),
        ("publishing", "assets/../../victim.txt"),
        ("published", victim.to_str().unwrap()),
        ("published", ""),
    ] {
        let line = json!({"event": event, "files": {name: sha}});
        fs::write(&log, format!("{text}{line}\n")).unwrap();
        let refused = setup.run("out", true).unwrap_err().to_string();
        assert!(refused.contains("not a path below"), "{refused}");
        assert!(status(&setup.path("out")).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"mine");
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_leads_out_of_the_output_is_not_followed() {
    use std::os::unix::fs::symlink;
    // Stale files behind the link are left.
    let setup = moved_skins("new");
    let (out, away) = (setup.path("out"), setup.path("away"));
    fs::rename(out.join("ui"), &away).unwrap();
    symlink(&away, out.join("ui")).unwrap();
    let before = files(&away);
    let report = setup.run("out", false).unwrap();
    assert_eq!(files(&away), before);
    assert_eq!(report.synced.removed, 0);
    assert_eq!(report.synced.kept, ["ui/skin.png", "ui/spare.png"]);

    // Nothing is written through one either.
    let setup = moved_skins("new");
    let (out, away) = (setup.path("out"), setup.path("away"));
    fs::create_dir_all(&away).unwrap();
    symlink(&away, out.join("new")).unwrap();
    let before = published(&out);
    let refused = setup.run("out", false).unwrap_err().to_string();
    assert!(refused.ends_with(": new"), "{refused}");
    assert!(files(&away).is_empty());
    assert_eq!(published(&out), before);

    // A link to a directory of the output is as good as the directory.
    fs::remove_file(out.join("new")).unwrap();
    fs::create_dir_all(out.join("real")).unwrap();
    symlink("real", out.join("new")).unwrap();
    setup.run("out", true).unwrap();
    assert!(out.join("real/skin.png").is_file());
}

#[cfg(unix)]
#[test]
fn a_link_where_a_file_has_to_go_is_in_the_way() {
    let setup = moved_skins("new");
    let out = setup.path("out");
    fs::create_dir_all(out.join("new")).unwrap();
    let link = out.join("new/skin.png");
    // One that leads nowhere, and one to the very bytes that would be written.
    for target in [setup.path("nowhere"), out.join("ui/skin.png")] {
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let refused = setup.run("out", true).unwrap_err().to_string();
        assert!(refused.ends_with(": new/skin.png"), "{refused}");
        assert_eq!(fs::read_link(&link).unwrap(), target);
    }
}

#[test]
fn another_profile_replaces_the_files_only_if_asked_to() {
    let setup = Setup::new();
    setup.run("out", false).unwrap();
    let out = setup.path("out");
    let before = published(&out);
    let other = setup.path("other.yaml");
    fs::write(&other, TWINS).unwrap();
    let mut options = setup.options("out", false);
    options.profile = Some(other);
    let refused = run(&options, &mut |_| {}).unwrap_err().to_string();
    assert!(refused.contains("--replace-profile"), "{refused}");
    assert_eq!(published(&out), before);
    setup.run("out", false).unwrap();

    // The permission does not carry over from a run that published nothing.
    options.replace_profile = true;
    options.resume = true;
    options.runner = Runner::Process(vec!["false".into()]);
    assert!(run(&options, &mut |_| {}).unwrap().held);
    options.replace_profile = false;
    options.runner = Runner::Inline;
    assert!(run(&options, &mut |_| {}).is_err());
    assert_eq!(published(&out), before);

    options.replace_profile = true;
    let report = run(&options, &mut |_| {}).unwrap();
    assert!(report.synced.removed > 0);
    assert!(out.join("models/hero.glb").is_file());
    // It is the profile of the directory now.
    options.replace_profile = false;
    run(&options, &mut |_| {}).unwrap();
}

/// Publishing runs in this process, whose memory nothing limits, so it may not hold a document
/// of a job: a scene hierarchy can be hundreds of megabytes.
#[cfg(target_os = "linux")]
#[test]
fn publishing_does_not_hold_a_large_document() {
    const ALONE: &str = "DEVX_TEST_ALONE";
    if std::env::var_os(ALONE).is_none() {
        // In a process of its own, so that no other test's memory is counted.
        let name = "pipeline::tests::publishing_does_not_hold_a_large_document";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    const MB: u64 = 1 << 20;
    let dir = tempfile::tempdir().unwrap();
    let job = dir.path().join("job");
    fs::create_dir_all(job.join("assets")).unwrap();
    let mut names = Names::seeded(&job.join("assets"), dir.path(), "job").unwrap();
    let token = names.stage("runtime", "unity.json");
    {
        let mut file = std::io::BufWriter::new(fs::File::create(&token.file).unwrap());
        let id = |path_id: i64| format!(r#"{{"source_file":"a","path_id":{path_id}}}"#);
        write!(
            file,
            r#"{{"schema_version":2,"name":"{}","objects":[{{"id":{},"name":"big","#,
            token.stem,
            id(1)
        )
        .unwrap();
        write!(
            file,
            r#""components":[{{"id":{},"kind":"Transform","fields":{{"points":[[0,0,0]"#,
            id(2)
        )
        .unwrap();
        for _ in 0..2_000_000 {
            file.write_all(b",[1.25,2.5,3.75]").unwrap();
        }
        file.write_all(b"]}}]}]}").unwrap();
        file.flush().unwrap();
    }
    let size = fs::metadata(&token.file).unwrap().len();
    assert!(size > 30 * MB);
    let owner = names.owner("a", 1, "big");
    names.claim(&token, "big", owner, &[]);
    let manifest = BevyExportManifest {
        runtime_scenes: vec![BevyMediaEntry {
            name: token.stem.clone(),
            asset_path: token.path.clone(),
            kind: "unity.json".into(),
            sources: Vec::new(),
        }],
        ..BevyExportManifest::default()
    };
    let record = job::JobRecord {
        staged: names.detach(&job.join(job::FILES)).unwrap(),
        manifest: Some(manifest),
        ..job::JobRecord::default()
    };
    let profile = Profile::parse("input: .\nsteps:\n- name: s\n  bevy: {}\n", dir.path()).unwrap();
    let finished = [publish::Finished {
        number: 0,
        step: &profile.steps[0],
        input: dir.path(),
        record,
        dir: job,
    }];
    let (merge, out) = (dir.path().join("merge"), dir.path().join("out"));

    // Resets the high-water mark to what is held now.
    fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = schedule::own_peak();
    publish::assemble(&merge, &out, &finished, &BTreeMap::new()).unwrap();
    let grown = schedule::own_peak().saturating_sub(before);

    let written = merge.join("assets/runtime/big.unity.json");
    assert!(fs::metadata(written).unwrap().len() + 1000 > size);
    let audit = json_of(&merge.join("assets/validation.json"));
    assert_eq!(audit["coverage"]["scene_objects"], 1, "{audit}");
    assert!(grown < 16 * MB, "{} MB for {} MB", grown / MB, size / MB);
}

#[test]
fn the_shader_names_of_the_profile_reach_the_jobs() {
    let lit = json!({"m_Name": "Lit", "m_Shader": {"m_PathID": 40}});
    let shader = json!({"m_ParsedForm": {"m_Name": "Game/Lit"}});
    let mut objects = renderer(1, 20, &[]);
    objects[3].2["m_Materials"] = json!([{"m_PathID": 30}]);
    objects.push((ClassId::Mesh, 20, triangle()));
    objects.push((ClassId::Material, 30, lit));
    objects.push((ClassId::Shader, 40, shader));
    let lit = bundle("CAB-lit", &[], objects);
    // A `glb` step takes the names as its options, a `bevy` step through `export-bevy`.
    for step in ["glb", "bevy"] {
        let setup = Setup::new();
        fs::write(setup.path("in/model/lit.ab"), &lit).unwrap();
        let steps = format!(
            "steps:\n- name: a\n  input: in\n  bundles: [model/lit]\n  {step}: {{}}\n"
        );
        let surface = || {
            let written = files(&setup.path("out"));
            let glb = written
                .iter()
                .find(|(path, _)| path.to_string().ends_with(".glb"))
                .unwrap()
                .1;
            let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let gltf: Value = serde_json::from_slice(&glb[20..20 + length]).unwrap();
            let extras = &gltf["materials"][0]["extras"];
            assert_eq!(extras["devx_material"]["shader"]["name"], "Game/Lit");
            extras.get("devx_surface_shader").cloned()
        };

        setup.profile(&steps);
        assert_eq!(setup.run("out", false).unwrap().exported, 1);
        assert_eq!(surface(), None, "{step}");
        // Other names are another export.
        setup.profile(&format!("shaders: {{diffuse: [Game/Lit]}}\n{steps}"));
        let again = setup.run("out", true).unwrap();
        assert_eq!((again.cached, again.exported), (0, 1));
        assert_eq!(surface(), Some(json!("Game/Lit")), "{step}");
    }
}

#[test]
fn the_profile_of_the_game_lists_its_shaders() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../bevy_zero_game/tools/pipeline.yaml");
    let rules = Profile::read(&path).unwrap().shaders;
    assert_eq!(rules.simple_lit, ["_URP/SimpleLit", "_URP/Rock.SimpleLit"]);
    assert_eq!(rules.diffuse, ["_URP/Foliage/Tree.VertexLit", "_URP/LambertLit"]);
    let terrain = rules.terrain.unwrap();
    assert_eq!(terrain.layers["_URP/TerrainMeshBase/3 Textures"], 3);
    assert_eq!(terrain.family, "TerrainMeshBase");
    assert!(terrain.assumed.contains("{layers}"));
}
