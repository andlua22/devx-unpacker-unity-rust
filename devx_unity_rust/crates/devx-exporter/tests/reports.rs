//! Run the same CLI that a CI job or a game team uses. Keep fixtures independent per test.
use devx_unity_schema::{BevyExportManifest, BevyGlbEntry, BevyMediaEntry, BevyUiPanelEntry};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const CANVAS: &str = include_str!("../../../fixtures/reference/canvas.json");
const MOTION: &str = include_str!("../../../fixtures/reference/movement.unity.json");

fn cli(dir: &Path, args: &[&str], status: i32) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_devx_cli"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(status), "{args:?} {result:?}");
    if status == 1 {
        assert!(
            String::from_utf8_lossy(&result.stderr).starts_with("error:"),
            "{result:?}"
        );
    }
    result
}

fn report(dir: &Path, args: &[&str], status: i32) -> Value {
    let result = cli(dir, args, status);
    serde_json::from_slice(&result.stdout).unwrap_or_else(|e| panic!("{e}: {result:?}"))
}

fn write_manifest(dir: &Path, manifest: &BevyExportManifest) {
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec(manifest).unwrap(),
    )
    .unwrap();
}

fn export(dir: &Path) -> BevyExportManifest {
    fs::create_dir(dir.join("ui_panels")).unwrap();
    fs::write(dir.join("ui_panels/Canvas.json"), CANVAS).unwrap();
    fs::write(dir.join("motion.unity.json"), MOTION).unwrap();
    // The audit checks asset references. No renderer is needed for this file-existence check.
    fs::write(dir.join("motion.glb"), b"glTF").unwrap();
    let manifest = BevyExportManifest {
        project_name: "Reference".into(),
        unity_version: "2021.3.23f1".into(),
        scenes: vec![BevyGlbEntry {
            name: "Motion".into(),
            asset_path: "motion.glb".into(),
            hierarchy: Some("motion.unity.json".into()),
            ..Default::default()
        }],
        ui_panels: vec![BevyUiPanelEntry {
            name: "Canvas".into(),
            asset_path: "ui_panels/Canvas.json".into(),
            node_count: 2,
            ..Default::default()
        }],
        ..Default::default()
    };
    write_manifest(dir, &manifest);
    manifest
}

#[test]
fn clean_export_and_unlisted_panels_are_audited_deterministically() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    export(dir);
    let valid = report(dir, &["validate", ".", "--strict"], 0);
    let coverage = report(dir, &["coverage", "."], 0);
    assert_eq!(valid["coverage"], coverage);
    assert_eq!(
        coverage,
        json!({
            "manifest_panels":1, "disk_panels":1, "parsed_panels":1, "nodes":2,
            "bindings":1, "resolved_bindings":1, "scene_objects":1,
            "by_subsystem":{"animation":1}, "unsupported":{}
        })
    );
    let original = fs::read(dir.join("manifest.json")).unwrap();
    for name in ["Z", "A"] {
        fs::write(dir.join(format!("ui_panels/{name}.json")), CANVAS).unwrap();
    }
    let normal = cli(dir, &["validate", "."], 0);
    let strict = cli(dir, &["validate", "--strict", "."], 1);
    assert_eq!(normal.stdout, strict.stdout);
    let audit: Value = serde_json::from_slice(&normal.stdout).unwrap();
    assert_eq!(
        audit["unlisted_panels"],
        json!(["ui_panels/A.json", "ui_panels/Z.json"])
    );
    assert_eq!(audit["coverage"]["parsed_panels"], 3);
    assert_eq!(fs::read(dir.join("manifest.json")).unwrap(), original);
}

#[test]
fn strict_validation_fails_on_damage_but_not_on_caps_and_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    export(dir);
    let loss = |reason: &str| {
        json!({"source_file":"a.assets", "path_id":1, "class":"Mesh", "stage":"mesh", "reason":reason})
    };
    let chosen = json!([loss("cap: max_props=1 reached"), loss("filter: no --prop filter matches")]);
    fs::write(dir.join("losses.json"), chosen.to_string()).unwrap();
    let result = report(dir, &["validate", ".", "--strict"], 0);
    assert_eq!(result["losses"], chosen);
    for kind in ["decode", "missing-texture", "type-tree", "write"] {
        let damaged = json!([loss(&format!("{kind}: broken"))]);
        fs::write(dir.join("losses.json"), damaged.to_string()).unwrap();
        cli(dir, &["validate", "."], 0);
        cli(dir, &["validate", ".", "--strict"], 1);
    }
}

#[test]
fn navigation_mesh_is_checked_during_cli_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut manifest = export(dir);
    let file = "navigation.unity.json";
    manifest.runtime_scenes.push(BevyMediaEntry {
        asset_path: file.into(),
        ..Default::default()
    });
    write_manifest(dir, &manifest);
    let source = include_str!("../../../fixtures/reference/navigation.unity.json");
    fs::write(dir.join(file), source).unwrap();
    let valid = report(dir, &["validate", ".", "--strict"], 0);
    assert_eq!(valid["coverage"]["by_subsystem"]["navigation"], 1);
    let mut scene: Value = serde_json::from_str(source).unwrap();
    scene["nav_mesh"]["triangles"][2][0] = json!(99);
    fs::write(dir.join(file), scene.to_string()).unwrap();
    let failed = report(dir, &["validate", "."], 1);
    assert_eq!(
        failed["errors"],
        json!(["navigation.unity.json: nav_mesh triangle 2 references a missing vertex"])
    );
}

#[test]
fn unsupported_components_survive_and_warn_while_broken_references_fail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut manifest = export(dir);
    let mut panel: Value = serde_json::from_str(CANVAS).unwrap();
    panel["root"]["components"] = json!([{
        "id":{"source_file":"Canvas.unity", "path_id":3}, "kind":"CustomProbe", "raw_bytes":[1,2,255]
    }]);
    let path = dir.join("ui_panels/Canvas.json");
    let original = panel.to_string();
    fs::write(&path, &original).unwrap();
    let result = report(dir, &["validate", "."], 0);
    assert_eq!(result["coverage"]["unsupported"], json!({"CustomProbe":1}));
    assert!(
        result["warnings"][0]
            .as_str()
            .unwrap()
            .contains("CustomProbe")
    );
    assert_eq!(report(dir, &["validate", ".", "--strict"], 1), result);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    // A dangling explicit reference must never bind to the still-present same-named Button.
    panel["script_bindings"][0]["target_go_ref"]["path_id"] = 999.into();
    panel["textures"] = json!([{"key":"icon","asset_path":"absent.png"}]);
    panel["animations"] = json!([{"name":"Move","tracks":[{
        "path_hash":0,"channel":"active","times":[1,0],"values":[0,1]
    }]}]);
    fs::write(&path, panel.to_string()).unwrap();
    manifest.audio.push(BevyMediaEntry {
        asset_path: "missing.ogg".into(),
        ..Default::default()
    });
    manifest.props.push(BevyGlbEntry {
        asset_path: "../outside.glb".into(),
        ..Default::default()
    });
    write_manifest(dir, &manifest);
    let mut scene: Value = serde_json::from_str(MOTION).unwrap();
    scene["objects"][0]["parent"] = json!({"source_file":"Motion.unity", "path_id":55});
    fs::write(dir.join("motion.unity.json"), scene.to_string()).unwrap();
    let failed = report(dir, &["validate", "."], 1);
    assert_eq!(
        failed["missing_files"],
        json!(["absent.png", "missing.ogg"])
    );
    assert_eq!(failed["coverage"]["resolved_bindings"], 0);
    let errors = failed["errors"].to_string();
    for message in [
        "dangling Probe.action",
        "missing parent",
        "invalid asset path",
        "invalid keyframes",
    ] {
        assert!(errors.contains(message), "{errors}");
    }
}

#[test]
fn malformed_inputs_and_unsupported_versions_have_nonzero_exit_status() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut manifest = export(dir);
    fs::write(dir.join("ui_panels/Canvas.json"), b"{").unwrap();
    let malformed = report(dir, &["validate", "."], 1);
    assert_eq!(malformed["coverage"]["parsed_panels"], 0);
    assert!(
        malformed["errors"][0]
            .as_str()
            .unwrap()
            .contains("Canvas.json")
    );
    manifest.schema_version = u32::MAX;
    write_manifest(dir, &manifest);
    for action in ["coverage", "validate"] {
        let output = cli(dir, &[action, "."], 1);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unsupported DevX schema version")
        );
    }
    for args in [
        &["diff"][..],
        &["coverage", ".", "--strict"],
        &["validate"],
        &["diff", "a", "b", "--tolerance"],
    ] {
        cli(dir, args, 1);
    }
}

#[test]
fn json_diff_keeps_path_ids_and_callback_order_exact() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let a = json!({"path_id":9007199254740993_i64,"pose":[0.25],"events":["Start","Update"]});
    let mut b = a.clone();
    b["pose"][0] = 0.375.into();
    fs::write(dir.join("a.json"), a.to_string()).unwrap();
    fs::write(dir.join("b.json"), b.to_string()).unwrap();
    let args = ["diff", "a.json", "b.json"];
    let difference = report(dir, &args, 1);
    assert_eq!(
        difference,
        json!({"changed":1,"samples":["/pose/0"],"max_error":0.125})
    );
    let tolerant = ["diff", "a.json", "b.json", "--tolerance", "0.125"];
    assert_eq!(report(dir, &tolerant, 0)["changed"], 0);
    b["events"] = json!(["Update", "Start"]);
    b["path_id"] = 9007199254740992_i64.into();
    fs::write(dir.join("b.json"), b.to_string()).unwrap();
    assert_eq!(
        report(dir, &tolerant, 1)["samples"],
        json!(["/events/0", "/events/1", "/path_id"])
    );
    b["path_id"] = 9007199254740992.0.into();
    fs::write(dir.join("b.json"), b.to_string()).unwrap();
    assert_eq!(report(dir, &tolerant, 1)["changed"], 3);
    for tolerance in ["-1", "NaN", "inf", "bad"] {
        cli(
            dir,
            &["diff", "a.json", "a.json", "--tolerance", tolerance],
            1,
        );
    }
}

#[test]
fn rgba_diff_counts_pixels_and_includes_alpha() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut image = image::RgbaImage::new(2, 1);
    image.save(dir.join("a.png")).unwrap();
    image.put_pixel(0, 0, image::Rgba([1, 2, 1, 1]));
    image.put_pixel(1, 0, image::Rgba([0, 0, 0, 3]));
    image.save(dir.join("b.png")).unwrap();
    let args = ["diff", "a.png", "b.png", "--tolerance", "2"];
    assert_eq!(
        report(dir, &args, 1),
        json!({"changed":1,"samples":["1,0"],"max_error":3.0})
    );
    assert_eq!(
        report(dir, &["diff", "a.png", "b.png", "--tolerance", "3"], 0)["changed"],
        0
    );
    image::RgbaImage::new(1, 2).save(dir.join("b.png")).unwrap();
    let invalid = cli(dir, &args, 1);
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("dimensions differ"));
}

#[test]
fn script_ir_links_overloads_and_panel_resources_and_emits_compilable_rust() {
    use devx_script_ir::{Script, Symbol};
    use devx_unity_schema::ObjectId;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("canvas.json"), CANVAS).unwrap();
    fs::write(
        dir.join("probe.json"),
        include_str!("../../../fixtures/reference/probe.ir.json"),
    )
    .unwrap();
    let doc = report(
        dir,
        &["script-ir", "probe.json", "--panel", "canvas.json"],
        0,
    );
    let script: Script = serde_json::from_value(doc).unwrap();
    let field = Symbol::Field(0);
    let owner = Symbol::Component(ObjectId::new("Canvas.unity", 3));
    let target = Symbol::Resource(ObjectId::new("Canvas.unity", 2));
    let links = |from: &Symbol, to: &Symbol| {
        script
            .neighbors(from)
            .any(|l| &l.from == from && &l.to == to)
    };
    assert!(links(&field, &owner));
    assert!(links(&owner, &target));
    for destination in [
        &field,
        &Symbol::Method(9),
        &Symbol::Method(11),
        &Symbol::Api("GameObject.SetActive".into()),
    ] {
        assert!(links(&Symbol::Method(7), destination), "{destination:?}");
    }
    assert!(links(&Symbol::Method(9), &field));
    assert!(
        script
            .diagnostics
            .iter()
            .any(|msg| msg.contains("Method 9"))
    );
    assert!(
        !script
            .diagnostics
            .iter()
            .any(|msg| msg.contains("Method 11"))
    );
    for (view, expected) in [("csharp", &script.csharp), ("pseudo-c", &script.pseudo_c)] {
        let source = cli(dir, &["script-ir", "probe.json", "--view", view], 0);
        assert_eq!(
            String::from_utf8(source.stdout).unwrap().trim_end(),
            expected
        );
    }
    cli(dir, &["script-ir", "probe.json", "--view", "missing"], 1);
    let rust = cli(dir, &["script-ir", "probe.json", "--view", "rust"], 0);
    let source = String::from_utf8(rust.stdout).unwrap();
    assert!(source.contains("UNVERIFIED scaffold"));
    assert_eq!(
        source.matches("todo!(\"UNVERIFIED\")").count(),
        script.methods.len()
    );
    assert!(source.contains(": f32,") && source.contains(": Option<()>,"));
    fs::write(dir.join("probe.rs"), source).unwrap();
    let compiled = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .current_dir(dir)
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=metadata",
            "probe.rs",
        ])
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
}

#[test]
fn a_view_controller_is_joined_to_its_panel_slots() {
    use devx_script_ir::{Script, Symbol};
    use devx_unity_schema::ObjectId;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut panel: Value = serde_json::from_str(CANVAS).unwrap();
    panel["name"] = "MailPanel".into();
    let slot = |index: usize, name: &str| {
        json!({
            "script_name": "GameObjectData", "field_name": "GameObjects",
            "slot_index": index, "owner_path": "", "target_name": name,
            "target_go_ref": {"file_index": 0, "path_id": index + 2},
        })
    };
    panel["script_bindings"] = json!([
        slot(0, "btn_back"),
        slot(1, "txt_title"),
        slot(2, "Image (3)"),
    ]);
    fs::write(dir.join("panel.json"), panel.to_string()).unwrap();
    let field = |name: &str, offset: i32| json!({"name": name, "ty": "GameObject", "offset": offset, "is_static": false});
    let ir = json!({
        "assembly": "Assembly-CSharp.dll", "name": "SC.UI.MailPanel", "base": "View",
        "fields": [field("m_close", 0x50), field("txt_title", 0x58)],
        "methods": [],
        // Slot 0 was read from the setup method; the field is named differently.
        "controller": [{"slot": 0, "field": "m_close", "evidence": "ARM64 assignment"}],
    });
    fs::write(dir.join("mail.json"), ir.to_string()).unwrap();

    let doc = report(dir, &["script-ir", "mail.json", "--panel", "panel.json"], 0);
    let script: Script = serde_json::from_value(doc).unwrap();
    let held: Vec<_> = script
        .controller
        .iter()
        .map(|c| (c.slot, c.field.as_str(), c.evidence.as_str()))
        .collect();
    assert_eq!(
        held,
        [
            (0, "m_close", "ARM64 assignment"),
            (1, "txt_title", "name candidate"),
        ]
    );
    assert!(
        script
            .diagnostics
            .iter()
            .any(|d| d.contains("slot 2 (Image (3))"))
    );
    let target = |id: i64| Symbol::Resource(ObjectId::new("Canvas.unity", id));
    for (field, id) in [(0, 2), (1, 3)] {
        assert!(
            script
                .neighbors(&Symbol::Field(field))
                .any(|l| l.to == target(id)),
            "field {field} is not linked to its slot object"
        );
    }
}

#[test]
fn a_feature_is_not_done_while_a_method_is_todo() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("features")).unwrap();
    let file = dir.path().join("features/MailPanel.json");
    std::fs::write(
        &file,
        r#"{"id":"MailPanel","kind":"panel","title":"MailPanel","priority":0,
"source":{"apk_sha256":"a","class":"SC.UI.MailPanel",
"methods":[{"name":"onInit","rva":"0x10"}]},
"target":{"module":"ported::mail_panel","plugin":"MailPanelPlugin"}}"#,
    )
    .unwrap();
    let out = cli(dir.path(), &["port", "done", "MailPanel", "--dir", "."], 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("method onInit is todo"));
    let out = cli(dir.path(), &["port", "status", "--dir", "."], 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("todo        1") && text.contains("total       1"),
        "{text}"
    );
}

/// Stands in for cargo: lints clean unless `fail-clippy` is there, runs the
/// module's one test, and "plays" the scenario by writing what the game would.
const STUB_CARGO: &str = r#"#!/bin/sh
case "$1" in
  clippy) [ -f fail-clippy ] && echo 'src/ported/canvas.rs:1:1: warning: unused'; exit 0 ;;
  nextest) echo '        PASS [   0.010s] (1/1) game::bin/game ported::canvas::tests::opens'; exit 0 ;;
  run)
    mkdir -p "$6" && cp capture.png "$6/Canvas.png"
    echo '{"ok": true, "steps": [], "captures": ["Canvas.png"]}' > "$6/result.json"
    exit 0 ;;
esac
exit 9
"#;

#[cfg(unix)]
#[test]
fn verify_waits_for_a_review_and_goes_stale_with_the_module() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    for sub in [
        "game/assets",
        "game/src/ported",
        "port/features",
        "port/scenarios",
        "bin",
    ] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    export(&dir.join("game/assets"));
    let module = dir.join("game/src/ported/canvas.rs");
    fs::write(&module, "// ported").unwrap();
    fs::write(dir.join("port/scenarios/Canvas.json"), "{}").unwrap();
    fs::write(
        dir.join("port/features/Canvas.json"),
        r#"{"id":"Canvas","kind":"panel","title":"Canvas","priority":0,
"source":{"apk_sha256":"a","class":"Canvas",
"methods":[{"name":"onInit","rva":"0x10","status":"ported"}]},
"target":{"module":"ported::canvas","plugin":"CanvasPlugin"}}"#,
    )
    .unwrap();
    let shot = |shade: u8| {
        image::RgbaImage::from_pixel(40, 40, image::Rgba([shade, shade, shade, 255]))
            .save(dir.join("game/capture.png"))
            .unwrap();
    };
    shot(10);
    let stub = dir.join("bin/cargo");
    fs::write(&stub, STUB_CARGO).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let port = |args: &[&str], status: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_devx_cli"))
            .current_dir(dir)
            .env("PATH", &path)
            .arg("port")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(status), "{args:?} {out:?}");
        out
    };
    let verify = |status: i32| -> Value {
        let out = port(&["verify", "Canvas", "--game", "game"], status);
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
    };
    let exits = |summary: &Value| -> Vec<(String, i64)> {
        summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["name"].as_str().unwrap().to_owned(),
                    c["exit"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    let expect = |screenshot: i64| {
        [
            ("validate", 0),
            ("clippy", 0),
            ("test", 0),
            ("scenario", 0),
            ("screenshot", screenshot),
        ]
        .map(|(name, exit)| (name.to_owned(), exit))
        .to_vec()
    };

    let first = verify(0);
    assert_eq!(first["needs_review"], true, "{first:#}");
    assert_eq!(exits(&first), expect(2));
    let refused = port(&["done", "Canvas"], 1);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("needs review"));
    port(&["accept", "Canvas", "--game", "game"], 0);
    assert!(dir.join("port/baselines/Canvas/Canvas.png").is_file());

    let second = verify(0);
    assert_eq!(second["needs_review"], false, "{second:#}");
    assert_eq!(second["status"], "implemented");
    port(&["done", "Canvas"], 0);
    let ledger = fs::read_to_string(dir.join("port/features/Canvas.json")).unwrap();
    assert!(!ledger.contains(dir.to_str().unwrap()), "{ledger}");
    // Long enough for a fresh time to differ.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    verify(0);
    assert_eq!(
        fs::read_to_string(dir.join("port/features/Canvas.json")).unwrap(),
        ledger
    );

    fs::write(&module, "// changed").unwrap();
    let out = port(&["status"], 0);
    assert!(String::from_utf8_lossy(&out.stdout).contains("stale: Canvas"));
    let refused = port(&["done", "Canvas"], 1);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("is stale"));

    shot(200);
    fs::write(dir.join("game/fail-clippy"), "").unwrap();
    let failed = verify(1);
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["status"], "implemented");
    assert_eq!(
        exits(&failed)
            .into_iter()
            .filter(|(_, exit)| *exit != 0)
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        ["clippy", "screenshot"]
    );
}

#[test]
fn decode_sceneinfo_names_the_tables_it_lacks() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sceneinfo")).unwrap();
    let args = [
        "decode-sceneinfo",
        "sceneinfo",
        "out",
        "--config",
        ".",
        "--bounds",
        "prefab_bounds.json",
        "--maps",
        "6",
    ];
    let result = cli(dir.path(), &args, 1);
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.contains("map 6: z-01.oc"), "{message}");
    assert!(!dir.path().join("out").exists());
    cli(dir.path(), &["decode-sceneinfo", "sceneinfo"], 1);
}
