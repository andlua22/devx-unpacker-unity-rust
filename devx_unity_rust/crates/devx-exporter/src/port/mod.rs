//! The porting ledger: one tracked file per feature of the original game, saying
//! which methods it has, how far each is, and which checks have passed. It holds
//! names, addresses and hashes only, never recovered code.

pub mod brief;
pub mod cfg;
pub mod install;
pub mod plan;
pub mod scaffold;
pub mod verify;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Panel,
    System,
    Table,
    Scene,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Todo,
    Briefed,
    Installed,
    Scaffolded,
    Implemented,
    Verified,
    Blocked,
}

impl Status {
    pub const ALL: [(Status, &'static str); 7] = [
        (Status::Todo, "todo"),
        (Status::Briefed, "briefed"),
        (Status::Installed, "installed"),
        (Status::Scaffolded, "scaffolded"),
        (Status::Implemented, "implemented"),
        (Status::Verified, "verified"),
        (Status::Blocked, "blocked"),
    ];

    /// Whether other features can build on this one.
    fn usable(self) -> bool {
        matches!(self, Status::Implemented | Status::Verified)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MethodStatus {
    #[default]
    Todo,
    Ported,
    NotApplicable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Method {
    pub name: String,
    pub rva: String,
    #[serde(default)]
    pub status: MethodStatus,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// What the original binary and assets say; `plan` rewrites all of it but the
/// method statuses and notes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub apk_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    pub class: String,
    #[serde(default)]
    pub methods: Vec<Method>,
    /// Panels some method of the class can open.
    #[serde(default)]
    pub opens: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub module: String,
    pub plugin: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub command: String,
    pub exit: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    /// The files the check looked at, relative to the ledger's parent, with
    /// their SHA-256 then (empty for a file that was not there).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, String>,
    #[serde(default)]
    pub duration_ms: u64,
    /// [`Feature::source_sha256`] when the check ran.
    pub source_sha256: String,
    /// Seconds since the Unix epoch.
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feature {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub status: Status,
    /// Lower is sooner.
    pub priority: u32,
    /// The group of work it was put in by hand. `next` takes the lowest first
    /// and features without one last; `plan` keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<u32>,
    #[serde(default)]
    pub deps: BTreeSet<String>,
    pub source: Source,
    /// Candidate configuration classes: ones a method calls into.
    #[serde(default)]
    pub cfg_tables: BTreeSet<String>,
    pub target: Target,
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub unknowns: Vec<String>,
    /// SHA-256 of the panel JSON `port install` last left in the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blocked: String,
}

impl Feature {
    /// Changes when the game version or the set of methods does, not when work
    /// on them is recorded.
    pub fn source_sha256(&self) -> String {
        let mut hash = Sha256::new();
        let parts = [&self.source.apk_sha256, &self.source.class]
            .into_iter()
            .chain(self.source.methods.iter().flat_map(|m| [&m.name, &m.rva]));
        for part in parts {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The newest run of each check.
    fn latest_checks(&self) -> BTreeMap<&str, &Check> {
        self.checks.iter().map(|c| (c.name.as_str(), c)).collect()
    }

    /// A check ran against something that has changed since. `base` is the
    /// ledger's parent directory.
    pub fn stale(&self, base: &Path) -> bool {
        let current = self.source_sha256();
        self.latest_checks()
            .values()
            .any(|check| check.outdated(base, &current))
    }

    /// Why the feature cannot be called done; empty when it can.
    pub fn missing(&self, base: &Path) -> Vec<String> {
        let mut missing = Vec::new();
        if self.status == Status::Blocked {
            missing.push(format!("blocked: {}", self.blocked));
        }
        for method in &self.source.methods {
            match method.status {
                MethodStatus::Todo => missing.push(format!("method {} is todo", method.name)),
                MethodStatus::NotApplicable if method.note.trim().is_empty() => missing.push(
                    format!("method {} is not_applicable without a note", method.name),
                ),
                _ => {}
            }
        }
        let current = self.source_sha256();
        let checks = self.latest_checks();
        if checks.is_empty() {
            missing.push("no check has run".to_owned());
        }
        for (name, check) in checks {
            if check.outdated(base, &current) {
                missing.push(format!("check {name} is stale"));
            } else if check.exit == verify::NEEDS_REVIEW {
                missing.push(format!(
                    "check {name} needs review: look, then `port accept {}`",
                    self.id
                ));
            } else if check.exit != 0 {
                missing.push(format!("check {name} failed with exit {}", check.exit));
            }
        }
        missing
    }
}

/// SHA-256 of a file, or empty when it cannot be read.
fn content_sha256(path: &Path) -> String {
    std::fs::read(path).map_or_else(
        |_| String::new(),
        |bytes| {
            Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        },
    )
}

impl Check {
    fn outdated(&self, base: &Path, source_sha256: &str) -> bool {
        self.source_sha256 != source_sha256
            || self
                .inputs
                .iter()
                .any(|(path, sha)| content_sha256(&base.join(path)) != *sha)
    }
}

/// `<root>/features/<id>.json`.
pub struct Ledger {
    features: PathBuf,
}

impl Ledger {
    pub fn new(root: &Path) -> Self {
        Self {
            features: root.join("features"),
        }
    }

    fn path(&self, id: &str) -> io::Result<PathBuf> {
        let plain = !id.is_empty()
            && !id.starts_with('.')
            && id.chars().all(|c| c.is_alphanumeric() || "._-".contains(c));
        if !plain {
            return Err(io::Error::other(format!("`{id}` is not a feature id")));
        }
        Ok(self.features.join(format!("{id}.json")))
    }

    pub fn load(&self, id: &str) -> io::Result<Feature> {
        let path = self.path(id)?;
        let text = std::fs::read(&path)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
        serde_json::from_slice(&text)
            .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))
    }

    pub fn load_all(&self) -> io::Result<BTreeMap<String, Feature>> {
        let mut all = BTreeMap::new();
        let entries = match std::fs::read_dir(&self.features) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(all),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Some(id) = path.file_stem().and_then(|s| s.to_str())
            {
                all.insert(id.to_owned(), self.load(id)?);
            }
        }
        Ok(all)
    }

    /// Writes the feature unless the file already says the same; returns
    /// whether it wrote.
    pub fn save(&self, feature: &Feature) -> io::Result<bool> {
        let path = self.path(&feature.id)?;
        let mut json = serde_json::to_vec_pretty(feature).map_err(io::Error::other)?;
        json.push(b'\n');
        if std::fs::read(&path).is_ok_and(|old| old == json) {
            return Ok(false);
        }
        std::fs::create_dir_all(&self.features)?;
        let partial = path.with_extension("json.partial");
        std::fs::write(&partial, json)?;
        std::fs::rename(partial, path)?;
        Ok(true)
    }
}

/// The feature to work on: the most urgent unfinished one of the earliest wave,
/// or the dependency that has to come before it.
pub fn next(features: &BTreeMap<String, Feature>) -> Option<&Feature> {
    let mut open: Vec<&Feature> = features
        .values()
        .filter(|f| !f.status.usable() && f.status != Status::Blocked)
        .collect();
    open.sort_by(|a, b| {
        let key = |f: &Feature| (f.wave.unwrap_or(u32::MAX), f.priority);
        (key(a), &a.id).cmp(&(key(b), &b.id))
    });
    'candidates: for candidate in open {
        let mut feature = candidate;
        let mut seen = BTreeSet::new();
        while seen.insert(&feature.id) {
            let unmet = feature
                .deps
                .iter()
                .find(|dep| !features.get(*dep).is_some_and(|d| d.status.usable()));
            let Some(dep) = unmet else {
                return Some(feature);
            };
            match features.get(dep) {
                Some(dep) if dep.status != Status::Blocked => feature = dep,
                _ => continue 'candidates,
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn feature(id: &str, priority: u32) -> Feature {
        Feature {
            id: id.to_owned(),
            kind: Kind::Panel,
            title: id.to_owned(),
            status: Status::Todo,
            priority,
            wave: None,
            deps: BTreeSet::new(),
            source: Source {
                apk_sha256: "a".to_owned(),
                class: id.to_owned(),
                methods: vec![Method {
                    name: "onInit".to_owned(),
                    rva: "0x10".to_owned(),
                    status: MethodStatus::Todo,
                    note: String::new(),
                }],
                ..Source::default()
            },
            cfg_tables: BTreeSet::new(),
            target: Target {
                module: String::new(),
                plugin: String::new(),
            },
            checks: Vec::new(),
            unknowns: Vec::new(),
            installed_sha256: None,
            blocked: String::new(),
        }
    }

    #[test]
    fn done_needs_every_method_and_a_current_passing_check() {
        let mut f = feature("MailPanel", 0);
        assert_eq!(
            f.missing(Path::new(".")),
            ["method onInit is todo", "no check has run"]
        );
        f.source.methods[0].status = MethodStatus::NotApplicable;
        let before = f.source_sha256();
        f.checks.push(Check {
            name: "test".to_owned(),
            command: "cargo test".to_owned(),
            exit: 1,
            artifact_sha256: None,
            inputs: BTreeMap::new(),
            duration_ms: 0,
            source_sha256: before.clone(),
            at: 1,
        });
        assert_eq!(
            f.missing(Path::new(".")),
            [
                "method onInit is not_applicable without a note",
                "check test failed with exit 1"
            ]
        );
        f.source.methods[0].note = "Unity only".to_owned();
        f.checks.push(Check {
            exit: 0,
            at: 2,
            ..f.checks[0].clone()
        });
        let base = Path::new(".");
        assert!(f.missing(base).is_empty() && !f.stale(base));
        // Recording work does not invalidate a check; a new method does.
        assert_eq!(f.source_sha256(), before);
        f.source.methods.push(Method {
            name: "onShow".to_owned(),
            rva: "0x20".to_owned(),
            status: MethodStatus::Ported,
            note: String::new(),
        });
        assert!(f.stale(base));
        assert_eq!(f.missing(base), ["check test is stale"]);
    }

    #[test]
    fn a_check_goes_stale_when_a_file_it_looked_at_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("module.rs");
        std::fs::write(&file, "a").unwrap();
        let mut f = feature("MailPanel", 0);
        f.source.methods.clear();
        f.checks.push(Check {
            name: "screenshot".to_owned(),
            command: "port verify".to_owned(),
            exit: verify::NEEDS_REVIEW,
            artifact_sha256: None,
            inputs: [("module.rs".to_owned(), content_sha256(&file))].into(),
            duration_ms: 0,
            source_sha256: f.source_sha256(),
            at: 1,
        });
        assert!(!f.stale(dir.path()));
        assert_eq!(
            f.missing(dir.path()),
            ["check screenshot needs review: look, then `port accept MailPanel`"]
        );
        std::fs::write(&file, "b").unwrap();
        assert!(f.stale(dir.path()));
    }

    #[test]
    fn next_goes_to_the_dependency_first_and_skips_the_blocked() {
        let mut all: BTreeMap<_, _> = [("A", 0), ("B", 5), ("C", 7)]
            .map(|(id, p)| (id.to_owned(), feature(id, p)))
            .into();
        all.get_mut("A").unwrap().deps.insert("B".to_owned());
        assert_eq!(next(&all).unwrap().id, "B");
        all.get_mut("B").unwrap().status = Status::Blocked;
        assert_eq!(next(&all).unwrap().id, "C");
        all.get_mut("B").unwrap().status = Status::Verified;
        assert_eq!(next(&all).unwrap().id, "A");
    }
}
