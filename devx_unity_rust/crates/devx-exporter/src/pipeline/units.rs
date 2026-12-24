//! The bundles of an input, what each one refers to, and the closure that a job has to load.

use super::digest;
use devx_unity_io::vfs::ingest_bytes;
use devx_unity_io::{
    ContainerKind, UnityValue, UnityWorkspaceData, WorkspaceLoadOptions, load_path_with_options,
    read_object,
};
use devx_unity_schema::Loss;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};

const ZIP_EXTENSIONS: [&str; 5] = ["zip", "apk", "xapk", "obb", "ipa"];
/// The unit that holds what an archive has outside of its bundles, such as `bin/Data`.
const CORE: &str = "(core)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputKind {
    Directory,
    File,
    Archive,
}

/// One bundle: what a job exports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    /// Its path as a run over the whole input would name it.
    pub id: String,
    /// The files or archive entries that hold it: the split parts of one file in order, then
    /// the stream files beside it. Empty for the core of an archive.
    pub parts: Vec<String>,
    /// How many of `parts` are split pieces of the bundle itself.
    pub splits: usize,
    pub sha: String,
    /// Bytes before parsing, for the memory estimate.
    pub size: u64,
}

impl Unit {
    pub fn is_core(&self) -> bool {
        self.parts.is_empty()
    }
}

/// What a unit provides and refers to.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scan {
    /// Lowercased names of its serialized files.
    provides: BTreeSet<String>,
    /// Lowercased names of the files its objects point into.
    externals: BTreeSet<String>,
    /// `AssetBundle.m_Dependencies`.
    bundles: BTreeSet<String>,
    /// Nothing of Unity is in it, so it is no unit.
    empty: bool,
    /// It has animation clips.
    clips: bool,
    /// It has something that draws a mesh.
    models: bool,
}

#[derive(Debug)]
pub struct Input {
    pub path: PathBuf,
    pub kind: InputKind,
    /// Sorted by id, part by part.
    pub units: Vec<Unit>,
    scans: Vec<Scan>,
}

fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn bundle_key(path: &str) -> String {
    let path = path
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase();
    path.strip_prefix("assets/")
        .map_or_else(|| path.clone(), str::to_owned)
}

pub(super) fn kind_of(path: &Path) -> Result<InputKind, String> {
    if path.is_dir() {
        return Ok(InputKind::Directory);
    }
    if !path.is_file() {
        return Err(format!("input {} does not exist", path.display()));
    }
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let zip = ZIP_EXTENSIONS
        .iter()
        .any(|z| extension.eq_ignore_ascii_case(z));
    Ok(if zip {
        InputKind::Archive
    } else {
        InputKind::File
    })
}

/// Every file below `dir`, as a path relative to `root`. Links are not followed, as in the loader.
pub(super) fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(root, &entry.path(), out)?;
        } else if kind.is_file() {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap_or(&path);
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

fn is_stream(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    low.ends_with(".ress") || low.ends_with(".resource")
}

/// The unit id, parts and number of split parts of every file of a directory.
fn directory_files(root: &Path) -> std::io::Result<Vec<(String, Vec<String>, usize)>> {
    let mut all = Vec::new();
    walk(root, root, &mut all)?;
    let mut groups: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let mut streams = Vec::new();
    for path in all {
        let name = base_name(&path);
        if matches!(name.as_str(), "desktop.ini" | ".ds_store" | "thumbs.db")
            || name.ends_with(".pdb")
            || name.ends_with(".exe")
        {
            continue;
        }
        let split = path.rsplit_once('.').and_then(|(base, extension)| {
            Some((
                base.to_owned(),
                extension.strip_prefix("split")?.parse::<usize>().ok()?,
            ))
        });
        match split {
            Some((base, index)) => groups.entry(base).or_default().push((index, path)),
            None if is_stream(&path) => streams.push(path),
            None => groups.entry(path.clone()).or_default().push((0, path)),
        }
    }
    let mut files: Vec<(String, Vec<String>, usize)> = groups
        .into_iter()
        .map(|(id, mut parts)| {
            parts.sort();
            let parts: Vec<String> = parts.into_iter().map(|p| p.1).collect();
            let splits = parts.len();
            (id, parts, splits)
        })
        .collect();
    // `sharedassets0.resource` and `x.assets.resS` belong to the file of that name.
    for stream in streams {
        let Some((stem, _)) = stream.rsplit_once('.') else {
            continue;
        };
        for (id, parts, _) in &mut files {
            if id == stem || id.rsplit_once('.').is_some_and(|(s, _)| s == stem) {
                parts.push(stream.clone());
            }
        }
    }
    Ok(files)
}

fn read_parts(root: &Path, parts: &[String]) -> Result<Vec<Vec<u8>>, String> {
    parts
        .iter()
        .map(|part| {
            let path = if part.is_empty() {
                root.to_path_buf()
            } else {
                root.join(part)
            };
            std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
        })
        .collect()
}

type Archive = zip::ZipArchive<std::io::BufReader<std::fs::File>>;

fn open_archive(path: &Path) -> Result<Archive, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| failed(&e))?;
    zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| failed(&e))
}

fn read_entry(archive: &mut Archive, name: &str) -> Result<Vec<u8>, String> {
    let failed = |e: &dyn std::fmt::Display| format!("archive entry {name}: {e}");
    let mut entry = archive.by_name(name).map_err(|e| failed(&e))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).map_err(|e| failed(&e))?;
    Ok(bytes)
}

fn unit_digest(buffers: &[Vec<u8>]) -> String {
    let mut hasher = Sha256::new();
    for buffer in buffers {
        hasher.update((buffer.len() as u64).to_le_bytes());
        hasher.update(buffer);
    }
    super::hex(&hasher.finalize())
}

/// Parses the bytes of one unit into `workspace`, as loading a directory or an archive does.
fn ingest_unit(
    workspace: &mut UnityWorkspaceData,
    kind: InputKind,
    id: &str,
    parts: &[String],
    splits: usize,
    mut buffers: Vec<Vec<u8>>,
) {
    let streams = buffers.split_off(splits.min(buffers.len()));
    let main = if buffers.len() == 1 {
        buffers.pop().unwrap_or_default()
    } else {
        buffers.concat()
    };
    let container = match kind {
        InputKind::Directory => ContainerKind::Directory,
        InputKind::File => ContainerKind::SerializedFile,
        InputKind::Archive => ContainerKind::Archive,
    };
    let beside = parts.iter().skip(splits).cloned().zip(streams);
    for (name, bytes) in std::iter::once((id.to_owned(), main)).chain(beside) {
        if let Err(e) = ingest_bytes(&name, bytes, container, workspace) {
            workspace.load_losses.push(Loss {
                source_file: name,
                path_id: 0,
                class: "File".to_owned(),
                stage: "load".to_owned(),
                reason: format!("decode: {e}"),
            });
        }
    }
}

/// The core of an archive, with everything a job does not use left out.
fn load_core(path: &Path) -> Result<UnityWorkspaceData, String> {
    let options = WorkspaceLoadOptions {
        lazy_bundle_threshold_bytes: 0,
    };
    let mut workspace = load_path_with_options(path, options).map_err(|e| e.to_string())?;
    workspace.script_artifacts.clear();
    workspace.raw_artifacts.clear();
    Ok(workspace)
}

fn scan_of(workspace: &UnityWorkspaceData) -> Scan {
    let mut scan = Scan {
        empty: workspace.files.is_empty() && workspace.load_losses.is_empty(),
        ..Scan::default()
    };
    for loaded in &workspace.files {
        for info in &loaded.file.objects {
            scan.clips |= info.type_id == 74;
            scan.models |= matches!(info.type_id, 33 | 137);
        }
        scan.provides.insert(base_name(&loaded.virtual_path));
        for external in &loaded.file.externals {
            for name in [&external.path, &external.temp_empty] {
                let name = base_name(name);
                if !name.is_empty() && !name.ends_with(".ress") && !name.ends_with(".resource") {
                    scan.externals.insert(name);
                }
            }
        }
        for info in loaded.file.objects.iter().filter(|i| i.type_id == 142) {
            let Ok(object) = read_object(loaded, info) else {
                continue;
            };
            if let Some(UnityValue::Array(deps)) = object.class.get("m_Dependencies") {
                let names = deps.iter().filter_map(UnityValue::as_str).map(str::trim);
                scan.bundles
                    .extend(names.filter(|n| !n.is_empty()).map(bundle_key));
            }
        }
    }
    scan
}

/// Scans of earlier runs, by unit id and digest.
pub type ScanCache = BTreeMap<String, Scan>;

fn cache_key(id: &str, sha: &str) -> String {
    format!("{id}\n{sha}")
}

impl Input {
    /// Lists and hashes the units of `path`. Only a unit that `known` does not have is parsed,
    /// one at a time.
    pub fn open(path: &Path, known: &ScanCache, found: &mut ScanCache) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("input {}: {e}", path.display()))?;
        let kind = kind_of(&path)?;
        let mut units: Vec<(Unit, Scan)> = Vec::new();
        let mut take = |mut unit: Unit, buffers: Vec<Vec<u8>>| {
            unit.sha = unit_digest(&buffers);
            unit.size = buffers.iter().map(|b| b.len() as u64).sum();
            let key = cache_key(&unit.id, &unit.sha);
            let scan = known.get(&key).cloned().unwrap_or_else(|| {
                let mut workspace = UnityWorkspaceData::new(path.clone());
                ingest_unit(
                    &mut workspace,
                    kind,
                    &unit.id,
                    &unit.parts,
                    unit.splits,
                    buffers,
                );
                scan_of(&workspace)
            });
            found.insert(key, scan.clone());
            if !scan.empty {
                units.push((unit, scan));
            }
        };
        let unit = |id: String, parts: Vec<String>, splits: usize| Unit {
            id,
            parts,
            splits,
            sha: String::new(),
            size: 0,
        };
        match kind {
            InputKind::Directory => {
                for (id, parts, splits) in
                    directory_files(&path).map_err(|e| format!("{}: {e}", path.display()))?
                {
                    let buffers = read_parts(&path, &parts)?;
                    take(unit(id, parts, splits), buffers);
                }
            }
            InputKind::File => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let parts = vec![String::new()];
                let buffers = read_parts(&path, &parts)?;
                take(unit(name.into_owned(), parts, 1), buffers);
            }
            InputKind::Archive => {
                let core = load_core(&path)?;
                let prefix = format!(
                    "{}/",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
                let mut archive = open_archive(&path)?;
                for bundle in &core.deferred_bundles {
                    let buffers = vec![read_entry(&mut archive, &bundle.entry_name)?];
                    let parts = vec![bundle.entry_name.clone()];
                    take(unit(bundle.virtual_path.clone(), parts, 1), buffers);
                }
                let scan = scan_of(&core);
                if !scan.empty {
                    // The entries that are not units of their own, by what the archive says
                    // of them.
                    let bundles: BTreeSet<&str> = core
                        .deferred_bundles
                        .iter()
                        .map(|b| b.entry_name.as_str())
                        .collect();
                    let mut hasher = Sha256::new();
                    let mut size = 0;
                    for index in 0..archive.len() {
                        let entry = archive.by_index_raw(index).map_err(|e| e.to_string())?;
                        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
                        let loaded = name.starts_with("assets/") || name.contains("/Data/");
                        if loaded && !bundles.contains(name.as_str()) {
                            hasher.update(name.as_bytes());
                            hasher.update(entry.crc32().to_le_bytes());
                            hasher.update(entry.size().to_le_bytes());
                            size += entry.size();
                        }
                    }
                    let mut core_unit = unit(format!("{prefix}{CORE}"), Vec::new(), 0);
                    core_unit.sha = super::hex(&hasher.finalize());
                    core_unit.size = size;
                    units.push((core_unit, scan));
                }
            }
        }
        // The order in which the loader reads a directory, so that what goes to the first of
        // equals goes to the same one.
        units.sort_by(|a, b| Path::new(&a.0.id).cmp(Path::new(&b.0.id)));
        let (units, scans) = units.into_iter().unzip();
        Ok(Self {
            path,
            kind,
            units,
            scans,
        })
    }

    pub fn has_clips(&self, unit: usize) -> bool {
        self.scans[unit].clips
    }

    pub fn has_models(&self, unit: usize) -> bool {
        self.scans[unit].models
    }

    /// The units whose path holds one of the `filters`; all of them without filters.
    pub fn matching(&self, filters: &[String]) -> Vec<usize> {
        let needles: Vec<String> = filters
            .iter()
            .flat_map(|f| f.split('|'))
            .map(|f| f.trim().to_ascii_lowercase())
            .filter(|f| !f.is_empty())
            .collect();
        (0..self.units.len())
            .filter(|&i| {
                let id = self.units[i].id.to_ascii_lowercase();
                needles.is_empty() || needles.iter().any(|n| id.contains(n))
            })
            .collect()
    }

    /// Who provides each file name and bundle path; the first unit by id wins.
    pub fn providers(&self) -> Providers {
        let mut providers = Providers::default();
        for (index, (unit, scan)) in self.units.iter().zip(&self.scans).enumerate() {
            for name in &scan.provides {
                providers.files.entry(name.clone()).or_insert(index);
            }
            let id = match self.kind {
                InputKind::Archive => unit.id.split_once('/').map_or("", |(_, entry)| entry),
                _ => &unit.id,
            };
            providers.bundles.entry(bundle_key(id)).or_insert(index);
        }
        providers
    }

    /// The units that `seeds` refer to, directly or through others, without the seeds.
    pub fn dependencies(&self, providers: &Providers, seeds: &[usize]) -> BTreeSet<usize> {
        let mut seen: BTreeSet<usize> = seeds.iter().copied().collect();
        let mut queue: VecDeque<usize> = seeds.iter().copied().collect();
        while let Some(at) = queue.pop_front() {
            let scan = &self.scans[at];
            let by_file = scan
                .externals
                .iter()
                .filter(|name| !scan.provides.contains(*name))
                .filter_map(|name| providers.files.get(name));
            let by_path = scan.bundles.iter().filter_map(|b| providers.bundles.get(b));
            for &next in by_file.chain(by_path) {
                if seen.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        for seed in seeds {
            seen.remove(seed);
        }
        seen
    }
}

#[derive(Debug, Default)]
pub struct Providers {
    files: HashMap<String, usize>,
    bundles: HashMap<String, usize>,
}

/// Loads `units` of an input in their order. Returns the workspace and, for each unit, the
/// indices of its files.
pub fn load(
    path: &Path,
    kind: InputKind,
    units: &[&Unit],
) -> Result<(UnityWorkspaceData, Vec<std::ops::Range<usize>>), String> {
    let core = units.iter().any(|u| u.is_core());
    let mut workspace = if core {
        load_core(path)?
    } else {
        UnityWorkspaceData::new(path.to_path_buf())
    };
    // Nothing may be loaded that the plan did not name.
    workspace.deferred_bundles.clear();
    let core_files = 0..workspace.files.len();
    let mut archive = match kind {
        InputKind::Archive => Some(open_archive(path)?),
        _ => None,
    };
    let mut ranges = Vec::with_capacity(units.len());
    for unit in units {
        if unit.is_core() {
            ranges.push(core_files.clone());
            continue;
        }
        let buffers = match &mut archive {
            Some(archive) => vec![read_entry(archive, &unit.parts[0])?],
            None => read_parts(path, &unit.parts)?,
        };
        if unit_digest(&buffers) != unit.sha {
            return Err(format!("{} changed while the pipeline ran", unit.id));
        }
        let start = workspace.files.len();
        ingest_unit(
            &mut workspace,
            kind,
            &unit.id,
            &unit.parts,
            unit.splits,
            buffers,
        );
        ranges.push(start..workspace.files.len());
    }
    workspace.finalize_indices();
    Ok((workspace, ranges))
}

/// The digest of the planned contents of one unit, as part of a job key.
pub(super) fn identity(unit: &Unit) -> String {
    digest(format!("{}\n{}", unit.id, unit.sha).as_bytes())
}
