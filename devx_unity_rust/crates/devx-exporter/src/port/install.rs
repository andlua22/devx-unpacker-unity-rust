//! Puts a freshly exported panel into the game: shows what would change, reuses
//! identical images, keeps the previous files and leaves them as they were when
//! a write fails.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};

/// Differences smaller than this are rounding.
const TOLERANCE: f64 = 0.001;

const GEOMETRY: [&str; 9] = [
    "anchor_min",
    "anchor_max",
    "anchored_position",
    "size_delta",
    "pivot",
    "scale",
    "rotation_z_deg",
    "canvas_rect",
    "local_rect",
];

#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    pub dry_run: bool,
    /// Install even though nodes a script binding points at are gone.
    pub accept_removed: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub new_panel: bool,
    pub added_nodes: Vec<String>,
    pub removed_nodes: Vec<String>,
    /// Removed nodes a binding pointed at.
    pub removed_bound: Vec<String>,
    pub moved_nodes: Vec<String>,
    pub changed_bindings: Vec<String>,
    /// Images the game does not have yet, relative to the assets directory.
    pub new_images: Vec<String>,
    pub reused_images: usize,
    /// Whether anything differs from what is installed.
    pub changed: bool,
    pub installed_sha256: String,
}

fn failed(path: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| failed(path, e))?;
    serde_json::from_slice(&bytes).map_err(|e| failed(path, e))
}

/// Writes beside the file and renames over it, so it is never half written.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    std::fs::write(&partial, bytes).map_err(|e| failed(&partial, e))?;
    std::fs::rename(&partial, path).map_err(|e| failed(path, e))
}

/// Node identity -> (hierarchy path, node). A path id can repeat between files,
/// so the path is part of the identity.
fn nodes(doc: &Value) -> BTreeMap<(i64, String), &Value> {
    let mut found = BTreeMap::new();
    let mut stack = vec![(String::new(), &doc["root"])];
    while let Some((path, node)) = stack.pop() {
        let id = node["go_ref"]["path_id"].as_i64().unwrap_or_default();
        found.insert((id, path.clone()), node);
        for child in node["children"].as_array().into_iter().flatten() {
            let name = child["name"].as_str().unwrap_or_default();
            stack.push((format!("{path}/{name}"), child));
        }
    }
    found
}

/// (field, slot, owner) -> target.
fn bindings(doc: &Value) -> BTreeMap<String, i64> {
    doc["script_bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let key = format!(
                "{}.{}[{}] of {}",
                b["script_name"].as_str().unwrap_or_default(),
                b["field_name"].as_str().unwrap_or_default(),
                b["slot_index"]
                    .as_u64()
                    .map_or(String::new(), |i| i.to_string()),
                b["owner_path"].as_str().unwrap_or_default(),
            );
            (
                key,
                b["target_go_ref"]["path_id"].as_i64().unwrap_or_default(),
            )
        })
        .collect()
}

/// `ui_70_-12` -> `ui_-12`: the number names a file by load order.
fn without_ordinal(text: &str) -> Option<String> {
    let (ordinal, id) = text.strip_prefix("ui_")?.split_once('_')?;
    (ordinal.parse::<u32>().is_ok() && id.parse::<i64>().is_ok()).then(|| format!("ui_{id}"))
}

/// The same content, whatever order the source files were loaded in.
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => match (a.as_i64(), b.as_i64()) {
            (Some(a), Some(b)) => a == b,
            _ => {
                (a.as_f64().unwrap_or_default() - b.as_f64().unwrap_or_default()).abs() <= TOLERANCE
            }
        },
        (Value::String(a), Value::String(b)) => {
            a == b || without_ordinal(a).is_some_and(|a| without_ordinal(b) == Some(a))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            let is_ref = a.contains_key("path_id");
            a.len() == b.len()
                && a.iter().all(|(key, a)| {
                    b.get(key)
                        .is_some_and(|b| is_ref && key == "file_index" || equivalent(a, b))
                })
        }
        _ => a == b,
    }
}

fn png_files(dir: &Path, found: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            png_files(&entry.path(), found)?;
        } else if entry.path().extension().is_some_and(|e| e == "png") {
            found.push((entry.path(), meta.len()));
        }
    }
    Ok(())
}

/// Finds images already in the game by content.
struct Images {
    by_size: HashMap<u64, Vec<PathBuf>>,
}

impl Images {
    fn new(assets: &Path) -> Result<Self, String> {
        let mut files = Vec::new();
        png_files(&assets.join("ui"), &mut files).map_err(|e| failed(assets, e))?;
        // The shortest path first: the original over later copies of it.
        files.sort_by_key(|(path, _)| (path.as_os_str().len(), path.clone()));
        let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
        for (path, size) in files {
            by_size.entry(size).or_default().push(path);
        }
        Ok(Self { by_size })
    }

    /// `preferred` wins when several files hold the same image.
    fn find(&self, bytes: &[u8], preferred: Option<&Path>) -> Option<&Path> {
        let same = |path: &Path| std::fs::read(path).is_ok_and(|other| other == bytes);
        let candidates = self.by_size.get(&(bytes.len() as u64))?;
        candidates
            .iter()
            .find(|path| Some(path.as_path()) == preferred && same(path))
            .or_else(|| candidates.iter().find(|path| same(path)))
            .map(PathBuf::as_path)
    }
}

/// Installs `ui_panels/<id>.json` and its images from an export at `fresh`
/// into the assets directory `live`, keeping the previous files in `backup`.
pub fn install(
    fresh: &Path,
    live: &Path,
    backup: &Path,
    id: &str,
    options: Options,
) -> Result<Report, String> {
    let file = format!("ui_panels/{id}.json");
    let mut doc = read_json(&fresh.join(&file))?;
    let target = live.join(&file);
    let old_bytes = match std::fs::read(&target) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(failed(&target, e)),
    };
    let old: Option<Value> = old_bytes
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|e| failed(&target, e))?;
    let mut report = Report {
        new_panel: old.is_none(),
        ..Report::default()
    };

    // Point every texture at a file the game has, or plan to add one.
    let images = Images::new(live)?;
    let installed: HashMap<&str, &str> = old
        .iter()
        .flat_map(|old| old["textures"].as_array().into_iter().flatten())
        .filter_map(|t| Some((t["name"].as_str()?, t["asset_path"].as_str()?)))
        .collect();
    let mut to_copy: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for texture in doc["textures"].as_array_mut().into_iter().flatten() {
        let Some(path) = texture["asset_path"].as_str().map(str::to_owned) else {
            continue;
        };
        let source = fresh.join(&path);
        let bytes = std::fs::read(&source).map_err(|e| failed(&source, e))?;
        let name = texture["name"].as_str().unwrap_or_default();
        let preferred = installed.get(name).map(|path| live.join(path));
        let chosen = match images.find(&bytes, preferred.as_deref()) {
            Some(found) => {
                report.reused_images += 1;
                found
                    .strip_prefix(live)
                    .map_err(|e| failed(found, e))?
                    .to_string_lossy()
                    .into_owned()
            }
            None => {
                // Never overwrite a different image of the same name.
                let chosen = if live.join(&path).exists() {
                    let digest = sha256(&bytes);
                    format!("{}_{}.png", path.trim_end_matches(".png"), &digest[..8])
                } else {
                    path.clone()
                };
                to_copy.insert(chosen.clone(), bytes);
                chosen
            }
        };
        texture["asset_path"] = Value::String(chosen);
    }
    report.new_images = to_copy.keys().cloned().collect();

    if let Some(old) = &old {
        let (before, after) = (nodes(old), nodes(&doc));
        let shown = |key: &(i64, String)| format!("{} ({})", key.1, key.0);
        report.added_nodes = after
            .keys()
            .filter(|k| !before.contains_key(*k))
            .map(shown)
            .collect();
        let bound: BTreeSet<i64> = bindings(old).into_values().collect();
        for (key, node) in &before {
            let Some(now) = after.get(key) else {
                report.removed_nodes.push(shown(key));
                if bound.contains(&key.0) {
                    report.removed_bound.push(shown(key));
                }
                continue;
            };
            if GEOMETRY.iter().any(|f| !equivalent(&node[*f], &now[*f])) {
                report.moved_nodes.push(shown(key));
            }
        }
        let (before, after) = (bindings(old), bindings(&doc));
        let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        report.changed_bindings = keys
            .into_iter()
            .filter(|k| before.get(*k) != after.get(*k))
            .cloned()
            .collect();
    }
    report.changed = !to_copy.is_empty() || old.as_ref().is_none_or(|old| !equivalent(old, &doc));

    let bytes = if report.changed {
        serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?
    } else {
        old_bytes.clone().unwrap_or_default()
    };
    report.installed_sha256 = sha256(&bytes);

    // The manifest entry comes from the export, pointing at the same panel.
    let manifest_path = live.join("manifest.json");
    let mut manifest = read_json(&manifest_path)?;
    let listed = |m: &Value| {
        m["ui_panels"]
            .as_array()
            .and_then(|all| all.iter().position(|p| p["name"] == id))
    };
    let fresh_manifest = read_json(&fresh.join("manifest.json"))?;
    let entry = listed(&fresh_manifest)
        .map(|i| fresh_manifest["ui_panels"][i].clone())
        .ok_or_else(|| format!("the export's manifest does not list {id}"))?;
    let entries = manifest["ui_panels"]
        .as_array_mut()
        .ok_or_else(|| failed(&manifest_path, "no ui_panels list"))?;
    let manifest_changed = match entries.iter_mut().find(|p| p["name"] == id) {
        Some(held) if equivalent(held, &entry) => false,
        Some(held) => {
            *held = entry;
            true
        }
        None => {
            entries.push(entry);
            true
        }
    };
    report.changed |= manifest_changed;

    if options.dry_run || !report.changed {
        return Ok(report);
    }
    if !report.removed_bound.is_empty() && !options.accept_removed {
        return Err(format!(
            "bound nodes would be removed (pass --accept-removed): {}",
            report.removed_bound.join(", ")
        ));
    }

    std::fs::create_dir_all(backup).map_err(|e| failed(backup, e))?;
    let keep = |name: &str, bytes: &[u8]| replace(&backup.join(name), bytes);
    let manifest_before = std::fs::read(&manifest_path).map_err(|e| failed(&manifest_path, e))?;
    keep("manifest.json", &manifest_before)?;
    if let Some(old) = &old_bytes {
        keep(&format!("{id}.json"), old)?;
    }
    // Images are only ever added, so a failure leaves no one worse off.
    for (path, bytes) in &to_copy {
        let path = live.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
        }
        replace(&path, bytes)?;
    }
    std::fs::create_dir_all(live.join("ui_panels")).map_err(|e| failed(&target, e))?;
    replace(&target, &bytes)?;
    if manifest_changed {
        let text = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        if let Err(error) = replace(&manifest_path, &text) {
            let restored = match &old_bytes {
                Some(old) => replace(&target, old),
                None => std::fs::remove_file(&target).map_err(|e| failed(&target, e)),
            };
            return Err(match restored {
                Ok(()) => format!("{error}; the panel was put back"),
                Err(second) => format!("{error}; and putting the panel back failed: {second}"),
            });
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn panel(ordinal: u32, texture: &str, child: Option<i64>, x: f64) -> Vec<u8> {
        let node = |id: i64, name: &str| {
            json!({"name": name, "go_ref": {"file_index": ordinal, "path_id": id},
                   "anchored_position": [x, 0.0], "children": []})
        };
        let mut root = node(1, "P");
        root["children"] = json!(
            child
                .map(|id| node(id, "btn"))
                .into_iter()
                .collect::<Vec<_>>()
        );
        serde_json::to_vec(&json!({
            "name": "P", "root": root,
            "textures": [{"key": format!("ui_{ordinal}_7"), "name": "a", "asset_path": texture}],
            "script_bindings": [{"script_name": "GameObjectData", "field_name": "GameObjects",
                "slot_index": 0, "owner_path": "", "target_go_ref": {"path_id": 2}}],
        }))
        .unwrap()
    }

    fn manifest(panels: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"ui_panels": panels, "audio": [1]})).unwrap()
    }

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (fresh, live) = (dir.path().join("fresh"), dir.path().join("live"));
        put(
            &fresh.join("ui_panels/P.json"),
            &panel(3, "ui/a.png", Some(2), 0.0),
        );
        put(&fresh.join("ui/a.png"), b"image");
        put(
            &fresh.join("manifest.json"),
            &manifest(json!([{"name": "P", "node_count": 2}])),
        );
        put(&live.join("manifest.json"), &manifest(json!([])));
        put(&live.join("ui/old/shared.png"), b"image");
        let backup = dir.path().join("backup");
        (dir, fresh, live, backup)
    }

    #[test]
    fn a_dry_run_writes_nothing_and_a_second_install_changes_nothing() {
        let (_dir, fresh, live, backup) = setup();
        let dry = Options {
            dry_run: true,
            ..Options::default()
        };
        let report = install(&fresh, &live, &backup, "P", dry).unwrap();
        assert!(report.changed && report.new_panel && report.new_images.is_empty());
        assert!(!live.join("ui_panels/P.json").exists() && !backup.exists());
        assert_eq!(
            std::fs::read(live.join("manifest.json")).unwrap(),
            manifest(json!([]))
        );

        let report = install(&fresh, &live, &backup, "P", Options::default()).unwrap();
        assert_eq!(report.reused_images, 1);
        let doc = read_json(&live.join("ui_panels/P.json")).unwrap();
        assert_eq!(doc["textures"][0]["asset_path"], "ui/old/shared.png");
        let listed = read_json(&live.join("manifest.json")).unwrap();
        assert_eq!(listed["audio"], json!([1]));
        assert_eq!(listed["ui_panels"][0]["name"], "P");

        // Another load order renumbers the files; that is not a change.
        put(
            &fresh.join("ui_panels/P.json"),
            &panel(9, "ui/a.png", Some(2), 0.0005),
        );
        let again = install(&fresh, &live, &backup, "P", Options::default()).unwrap();
        assert!(!again.changed, "{again:?}");
        assert_eq!(again.installed_sha256, report.installed_sha256);
    }

    #[test]
    fn a_lost_bound_node_stops_the_install_until_accepted() {
        let (_dir, fresh, live, backup) = setup();
        install(&fresh, &live, &backup, "P", Options::default()).unwrap();
        put(
            &fresh.join("ui_panels/P.json"),
            &panel(3, "ui/a.png", None, 5.0),
        );
        let error = install(&fresh, &live, &backup, "P", Options::default()).unwrap_err();
        assert!(error.contains("/btn (2)"), "{error}");
        let accept = Options {
            accept_removed: true,
            ..Options::default()
        };
        let report = install(&fresh, &live, &backup, "P", accept).unwrap();
        assert_eq!(report.moved_nodes, [" (1)"]);
        assert_eq!(report.removed_bound.len(), 1);
    }

    #[test]
    fn a_failed_manifest_write_puts_the_panel_back() {
        let (_dir, fresh, live, backup) = setup();
        install(&fresh, &live, &backup, "P", Options::default()).unwrap();
        let before = std::fs::read(live.join("ui_panels/P.json")).unwrap();
        put(
            &fresh.join("ui_panels/P.json"),
            &panel(3, "ui/a.png", Some(2), 9.0),
        );
        put(
            &fresh.join("manifest.json"),
            &manifest(json!([{"name": "P", "node_count": 3}])),
        );
        // A directory where the temporary file goes makes the write fail.
        std::fs::create_dir(live.join("manifest.json.partial")).unwrap();
        let error = install(&fresh, &live, &backup, "P", Options::default()).unwrap_err();
        assert!(error.ends_with("the panel was put back"), "{error}");
        assert_eq!(
            std::fs::read(live.join("ui_panels/P.json")).unwrap(),
            before
        );
        assert_eq!(std::fs::read(backup.join("P.json")).unwrap(), before);
    }
}
