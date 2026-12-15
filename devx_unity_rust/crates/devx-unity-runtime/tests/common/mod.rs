use serde_json::json;
use std::{fs, path::PathBuf};

pub fn compare(
    directory: &str,
    name: &str,
    write: impl FnOnce(&std::path::Path),
) -> Result<(), String> {
    let base = std::env::var_os("DEVX_REFERENCE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/reference")
        });
    let out = std::env::var_os("DEVX_REGRESSION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"))
        .join(directory);
    fs::create_dir_all(&out).unwrap();
    let actual = out.join(name);
    let expected = base.join(name);
    assert_ne!(
        base.canonicalize().unwrap(),
        out.canonicalize().unwrap(),
        "refusing to overwrite reference files"
    );
    write(&actual);
    let tolerance = if name.ends_with(".json") { 0.0001 } else { 0. };
    let result = devx_validation::diff::compare(&expected, &actual, tolerance);
    let report = match &result {
        Ok(diff) => json!(diff),
        Err(error) => json!({"error":error}),
    };
    let path = out.join(format!("{name}.diff.json"));
    fs::write(&path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    let diff = result?;
    if diff.changed == 0 {
        return Ok(());
    }
    fs::copy(&expected, out.join(format!("expected-{name}"))).unwrap();
    if name.ends_with(".png") {
        // Mark all mismatches, including alpha-only changes, in an opaque overlay.
        let expected = image::open(expected).unwrap().into_rgba8();
        let mut overlay = image::open(&actual).unwrap().into_rgba8();
        for (actual, expected) in overlay.pixels_mut().zip(expected.pixels()) {
            if actual != expected {
                *actual = image::Rgba([255, 0, 128, 255]);
            }
        }
        overlay.save(out.join(format!("changes-{name}"))).unwrap();
    }
    Err(format!("{path:?} {diff:?}"))
}
