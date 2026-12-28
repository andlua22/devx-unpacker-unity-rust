//! Runs every check a ported panel has to pass and records them in its ledger
//! entry: asset validation, clippy, the module's tests, the scenario in the
//! running game, and its screenshots against accepted ones.

use super::{Check, Feature, MethodStatus, Status, content_sha256};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const PASSED: i32 = 0;
pub const FAILED: i32 = 1;
/// There is nothing accepted to compare a screenshot with yet.
pub const NEEDS_REVIEW: i32 = 2;

/// A pixel differs when any channel differs by more than this.
const PIXEL_TOLERANCE: f64 = 8.0;
/// The share of pixels that may differ.
const PIXELS_ALLOWED: f64 = 0.001;
/// Lines of a failed command shown.
const TAIL: usize = 30;

/// Canonical paths of the ledger and the game.
pub struct Paths {
    pub ledger: PathBuf,
    pub game: PathBuf,
}

impl Paths {
    pub fn new(ledger: &Path, game: &Path) -> Result<Self, String> {
        let find = |p: &Path| {
            p.canonicalize()
                .map_err(|e| format!("{}: {e}", p.display()))
        };
        Ok(Self {
            ledger: find(ledger)?,
            game: find(game)?,
        })
    }

    pub fn base(&self) -> &Path {
        self.ledger.parent().unwrap_or(&self.ledger)
    }

    /// As recorded: relative where possible, so the ledger names no home.
    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(self.base())
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    pub fn captures(&self, id: &str) -> PathBuf {
        self.ledger.join(".verify").join(id)
    }

    fn baselines(&self, id: &str) -> PathBuf {
        self.ledger.join("baselines").join(id)
    }

    fn scenario(&self, id: &str) -> PathBuf {
        self.ledger.join("scenarios").join(format!("{id}.json"))
    }

    /// The files whose change makes a panel's checks stale.
    fn inputs(&self, feature: &Feature) -> BTreeMap<String, String> {
        let module = super::scaffold::module_name(feature);
        let ported = self.game.join("src/ported");
        [
            self.game
                .join("assets/ui_panels")
                .join(format!("{}.json", feature.id)),
            ported.join(format!("{module}.rs")),
            ported.join(format!("{module}_gen.rs")),
            // Hand-written code every ported panel draws through. Not mod.rs:
            // each scaffold rewrites it.
            ported.join("runtime.rs"),
            self.game.join("src/ui/panel_loader.rs"),
            self.scenario(&feature.id),
        ]
        .into_iter()
        .map(|path| (self.shown(&path), content_sha256(&path)))
        .collect()
    }
}

/// What one check found.
struct Found {
    command: String,
    exit: i32,
    detail: String,
    artifact_sha256: Option<String>,
    /// The end of a failed command's output.
    log: String,
}

impl Found {
    fn new(command: impl Into<String>, problem: Option<String>) -> Self {
        Self {
            command: command.into(),
            exit: if problem.is_some() { FAILED } else { PASSED },
            detail: problem.unwrap_or_default(),
            artifact_sha256: None,
            log: String::new(),
        }
    }
}

/// Runs cargo in the game's directory; returns the exit code and all output.
fn cargo(paths: &Paths, args: &[&str]) -> (i32, String) {
    let mut command = Command::new("cargo");
    command.args(args).current_dir(&paths.game);
    // Two jobs: the game's link steps do not fit in memory with many.
    if std::env::var_os("CARGO_BUILD_JOBS").is_none() {
        command.env("CARGO_BUILD_JOBS", "2");
    }
    match command.output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.code().unwrap_or(-1), text)
        }
        Err(e) => (-1, format!("cargo: {e}")),
    }
}

fn tail(text: &str) -> String {
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(TAIL)..].join("\n")
}

fn from_cargo(paths: &Paths, args: &[&str], problem: impl Fn(&str) -> Option<String>) -> Found {
    let (code, output) = cargo(paths, args);
    let problem = if code == 0 {
        problem(&output)
    } else {
        Some(format!("cargo exited with {code}"))
    };
    let mut found = Found::new(format!("cargo {}", args.join(" ")), problem);
    if found.exit != PASSED {
        found.log = tail(&output);
    }
    found
}

fn validate(paths: &Paths, id: &str) -> Found {
    let panel = format!("ui_panels/{id}.json");
    let problem = match devx_validation::audit(&paths.game.join("assets")) {
        Err(e) => Some(e),
        Ok(audit) if audit.failed() => {
            let mut first = audit.errors.iter().chain(&audit.missing_files);
            Some(format!(
                "{} errors, {} missing files, such as {}",
                audit.errors.len(),
                audit.missing_files.len(),
                first.next().map_or("", String::as_str)
            ))
        }
        Ok(audit) if audit.unlisted_panels.contains(&panel) => {
            Some(format!("{panel} is not in the manifest"))
        }
        Ok(_) if !paths.game.join("assets").join(&panel).is_file() => {
            Some(format!("{panel} is not there"))
        }
        Ok(_) => None,
    };
    Found::new("validate", problem)
}

fn clippy(paths: &Paths) -> Found {
    // The game has warnings of its own; only those in ported code count.
    let args = ["clippy", "--all-targets", "--message-format=short"];
    from_cargo(paths, &args, |output| {
        output
            .lines()
            .find(|l| l.starts_with("src/ported/") && l.contains("warning"))
            .map(str::to_owned)
    })
}

/// Whether `cargo nextest run` says a test of the module passed. Its lines read
/// `PASS [ 0.01s] (1/9) package::bin/name ported::module::tests::name`.
fn module_test_passed(output: &str, module: &str) -> bool {
    let own = format!("ported::{module}::");
    output.lines().map(str::trim_start).any(|line| {
        // LEAK is a pass that left a process or a pipe behind.
        (line.starts_with("PASS ") || line.starts_with("LEAK "))
            && line
                .split_whitespace()
                .next_back()
                .is_some_and(|name| name.starts_with(&own))
    })
}

fn tests(paths: &Paths, module: &str) -> Found {
    // The flags keep the lines the same whatever the user's settings are.
    let args = [
        "nextest",
        "run",
        "ported::",
        "--color=never",
        "--status-level=pass",
        "--no-tests=pass",
    ];
    from_cargo(paths, &args, |output| {
        (!module_test_passed(output, module))
            .then(|| format!("no test of ported::{module} ran"))
    })
}

/// Runs the scenario in the game; also returns the screenshots it took.
fn scenario(paths: &Paths, id: &str) -> (Found, Vec<String>) {
    let file = paths.scenario(id);
    let out = paths.captures(id);
    let fail = |problem: String| (Found::new("scenario", Some(problem)), Vec::new());
    if !file.is_file() {
        return fail(format!("{} is not there", paths.shown(&file)));
    }
    // Nothing from an earlier run may count.
    if out.exists()
        && let Err(e) = std::fs::remove_dir_all(&out)
    {
        return fail(format!("{}: {e}", out.display()));
    }
    let (file_text, out_text) = (file.to_string_lossy(), out.to_string_lossy());
    let args = [
        "run",
        "--",
        "--smoke-scenario",
        &file_text,
        "--out",
        &out_text,
        "--no-audio",
    ];
    let result = out.join("result.json");
    let read = || -> Option<Value> { serde_json::from_slice(&std::fs::read(&result).ok()?).ok() };
    let mut found = from_cargo(paths, &args, |_| match read() {
        Some(r) if r["ok"] == true => None,
        _ => Some("result.json does not report success".to_owned()),
    });
    found.command = format!(
        "cargo run -- --smoke-scenario {} --out {} --no-audio",
        paths.shown(&file),
        paths.shown(&out)
    );
    let report = read().unwrap_or_default();
    if found.exit != PASSED
        && let Some(step) = report["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["status"] == "failed")
    {
        found.detail = format!("{}: {}", step["step"], step["message"]);
    }
    let captures = report["captures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    (found, captures)
}

/// One hash over the named files, in order.
fn combined_sha256(dir: &Path, names: &[String]) -> String {
    let mut hash = Sha256::new();
    for name in names {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(content_sha256(&dir.join(name)).as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `None` when the images are alike.
fn image_difference(taken: &Path, accepted: &Path) -> Result<Option<String>, String> {
    let difference = devx_validation::diff::compare(taken, accepted, PIXEL_TOLERANCE)?;
    let (width, height) =
        image::image_dimensions(taken).map_err(|e| format!("{}: {e}", taken.display()))?;
    let share = difference.changed as f64 / (f64::from(width) * f64::from(height));
    Ok((share > PIXELS_ALLOWED).then(|| format!("{:.2}% of pixels differ", share * 100.0)))
}

fn screenshots(paths: &Paths, id: &str, captures: &[String]) -> Found {
    let (taken, accepted) = (paths.captures(id), paths.baselines(id));
    let mut review = Vec::new();
    let mut problem = captures
        .is_empty()
        .then(|| "the scenario captured nothing".to_owned());
    for name in captures {
        let baseline = accepted.join(name);
        if !baseline.is_file() {
            review.push(paths.shown(&taken.join(name)));
            continue;
        }
        match image_difference(&taken.join(name), &baseline) {
            Ok(None) => {}
            Ok(Some(found)) | Err(found) => problem = Some(format!("{name}: {found}")),
        }
    }
    let mut found = Found::new("screenshot", problem);
    if found.exit == PASSED && !review.is_empty() {
        found.exit = NEEDS_REVIEW;
        found.detail = format!("look at {}", review.join(", "));
    }
    found.artifact_sha256 = Some(combined_sha256(&taken, captures));
    found
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Runs the checks, replaces the feature's record of them and returns a
/// summary. `log` receives the output of failed commands.
pub fn verify(feature: &mut Feature, paths: &Paths, log: &mut dyn FnMut(&str, &str)) -> Value {
    let id = feature.id.clone();
    let module = super::scaffold::module_name(feature).to_owned();
    let inputs = paths.inputs(feature);
    let source_sha256 = feature.source_sha256();
    let mut checks = Vec::new();
    let mut summary = Vec::new();
    let mut record = |name: &str, started: Instant, found: Found| {
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if !found.log.is_empty() {
            log(name, &found.log);
        }
        summary.push(json!({
            "name": name,
            "exit": found.exit,
            "seconds": duration_ms as f64 / 1000.0,
            "detail": found.detail,
        }));
        checks.push(Check {
            name: name.to_owned(),
            command: found.command,
            exit: found.exit,
            artifact_sha256: found.artifact_sha256,
            inputs: inputs.clone(),
            duration_ms,
            source_sha256: source_sha256.clone(),
            at: now(),
        });
    };

    let started = Instant::now();
    record("validate", started, validate(paths, &id));
    let started = Instant::now();
    record("clippy", started, clippy(paths));
    let started = Instant::now();
    record("test", started, tests(paths, &module));
    let started = Instant::now();
    let (found, captures) = scenario(paths, &id);
    let ran = found.exit == PASSED;
    record("scenario", started, found);
    if ran {
        let started = Instant::now();
        record("screenshot", started, screenshots(paths, &id, &captures));
    }

    // A check that found the same again keeps its earlier time, so that
    // verifying unchanged work leaves the ledger file as it was.
    for check in &mut checks {
        let found_before = feature.checks.iter().find(|old| {
            **old
                == Check {
                    at: old.at,
                    duration_ms: old.duration_ms,
                    ..check.clone()
                }
        });
        if let Some(old) = found_before {
            check.at = old.at;
            check.duration_ms = old.duration_ms;
        }
    }
    let ok = checks.iter().all(|c| c.exit != FAILED);
    let needs_review = checks.iter().any(|c| c.exit == NEEDS_REVIEW);
    feature.checks = checks;
    let ported = feature
        .source
        .methods
        .iter()
        .all(|m| m.status != MethodStatus::Todo);
    // A verified feature that no longer checks out goes back a step.
    let fell_back = feature.status == Status::Verified && !(ok && !needs_review);
    let reached = ok && ported && feature.status < Status::Implemented;
    if fell_back || reached {
        feature.status = Status::Implemented;
    }
    json!({
        "id": id,
        "ok": ok,
        "needs_review": needs_review,
        "status": feature.status,
        "checks": summary,
    })
}

/// Makes the screenshots of the last `verify` the ones to compare with.
pub fn accept(feature: &mut Feature, paths: &Paths) -> Result<Vec<String>, String> {
    let id = feature.id.clone();
    if feature.stale(paths.base()) {
        return Err(format!("{id} changed since it was verified; verify again"));
    }
    let scenario_passed = feature
        .checks
        .iter()
        .any(|c| c.name == "scenario" && c.exit == PASSED);
    let Some(check) = feature.checks.iter_mut().find(|c| c.name == "screenshot") else {
        return Err(format!("{id} has no screenshots; run port verify"));
    };
    let taken = paths.captures(&id);
    let report: Value = std::fs::read(taken.join("result.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| format!("{}: no result.json", taken.display()))?;
    let captures: Vec<String> = report["captures"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    let looked_at = check.artifact_sha256.as_deref();
    if !scenario_passed || looked_at != Some(&combined_sha256(&taken, &captures)) {
        return Err(format!(
            "the screenshots in {} are not the verified ones; verify again",
            paths.shown(&taken)
        ));
    }
    let accepted = paths.baselines(&id);
    std::fs::create_dir_all(&accepted).map_err(|e| format!("{}: {e}", accepted.display()))?;
    for name in &captures {
        std::fs::copy(taken.join(name), accepted.join(name)).map_err(|e| format!("{name}: {e}"))?;
    }
    check.exit = PASSED;
    check.command = format!("port accept {id}");
    check.at = now();
    Ok(captures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_in_runtime_rs_makes_a_check_stale() {
        let dir = tempfile::tempdir().unwrap();
        let (ledger, game) = (dir.path().join("port"), dir.path().join("game"));
        let ported = game.join("src/ported");
        std::fs::create_dir_all(&ledger).unwrap();
        std::fs::create_dir_all(&ported).unwrap();
        std::fs::create_dir_all(game.join("src/ui")).unwrap();
        let paths = Paths::new(&ledger, &game).unwrap();
        for shared in [
            ported.join("runtime.rs"),
            game.join("src/ui/panel_loader.rs"),
        ] {
            std::fs::write(&shared, "before").unwrap();
            let mut feature = crate::port::tests::feature("MailPanel", 0);
            feature.target.module = "ported::mail_panel".to_owned();
            feature.checks.push(Check {
                name: "screenshot".to_owned(),
                command: "port verify".to_owned(),
                exit: NEEDS_REVIEW,
                artifact_sha256: None,
                inputs: paths.inputs(&feature),
                duration_ms: 0,
                source_sha256: feature.source_sha256(),
                at: 1,
            });
            assert!(!feature.stale(paths.base()));
            std::fs::write(&shared, "after").unwrap();
            assert!(feature.stale(paths.base()), "{}", shared.display());
        }
    }

    #[test]
    fn nextest_output_shows_the_module_test_ran() {
        // As nextest 0.9 writes them, from a run of the game's tests.
        let passed = "    Starting 398 tests across 1 binary\n        \
            PASS [   0.144s] (157/398) bevy_zero_game::bin/bevy_zero_game \
            ported::announce_panel::tests::a_file_is_read\n";
        assert!(module_test_passed(passed, "announce_panel"));
        // Another module's test, or a module whose name only starts alike.
        assert!(!module_test_passed(passed, "mail_panel"));
        assert!(!module_test_passed(passed, "announce"));
        let failed = passed.replace("PASS", "FAIL");
        assert!(!module_test_passed(&failed, "announce_panel"));
    }
}
