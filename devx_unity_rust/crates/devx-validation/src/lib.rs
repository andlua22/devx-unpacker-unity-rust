//! Read-only audit of a DevX assets directory. BTree collections keep reports reproducible.
use devx_unity_schema::{
    BevyExportManifest, Loss,
    scene::{self, ComponentData, Scene},
    ui::{UiGraphic, UiPanelDoc},
};
use serde::{
    Serialize,
    de::{DeserializeOwned, IgnoredAny},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};
pub mod diff;

#[derive(Default, Debug, Serialize)]
pub struct Coverage {
    pub manifest_panels: usize,
    pub disk_panels: usize,
    pub parsed_panels: usize,
    pub nodes: usize,
    pub bindings: usize,
    pub resolved_bindings: usize,
    pub scene_objects: usize,
    pub by_subsystem: BTreeMap<&'static str, usize>,
    pub unsupported: BTreeMap<String, usize>,
}
#[derive(Default, Debug, Serialize)]
pub struct Audit {
    pub schema_version: u32,
    pub unity_version: String,
    pub coverage: Coverage,
    pub unlisted_panels: Vec<String>,
    pub missing_files: BTreeSet<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub export_warnings: Vec<String>,
    /// What the export dropped, from `losses.json`.
    pub losses: Vec<Loss>,
}
fn json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))
}
/// As [`json`], but without holding the text: a scene hierarchy can be hundreds of megabytes.
fn streamed<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|e| format!("{}: {e}", path.display()))
}
impl Audit {
    pub fn failed(&self) -> bool {
        !self.missing_files.is_empty() || !self.errors.is_empty()
    }
    /// True for losses the export options did not ask for: decode, missing-texture,
    /// type-tree and write losses. `validate --strict` fails on them.
    pub fn has_damage_losses(&self) -> bool {
        self.losses.iter().any(|loss| !loss.is_cap_or_filter())
    }
    fn file(&mut self, root: &Path, path: &str) -> Option<PathBuf> {
        if path.is_empty()
            || Path::new(path)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            self.errors.push(format!("invalid asset path {path:?}"));
            return None;
        }
        let Ok(file) = root.join(path).canonicalize() else {
            self.missing_files.insert(path.into());
            return None;
        };
        if !file.starts_with(root) || !file.is_file() {
            self.errors.push(format!("invalid asset file {path}"));
            return None;
        }
        Some(file)
    }
    fn component<F>(&mut self, file: &str, c: &ComponentData<F>) {
        if let Some(category) = scene::subsystem(&c.kind) {
            *self.coverage.by_subsystem.entry(category).or_default() += 1;
            if c.kind == "Animator"
                && c.controller
                    .as_ref()
                    .is_none_or(|a| a.clips.iter().any(Option::is_none))
            {
                self.warnings
                    .push(format!("{file}: incomplete Animator {:?}", c.id));
            }
        } else {
            *self.coverage.unsupported.entry(c.kind.clone()).or_default() += 1;
            self.warnings
                .push(format!("{file}: unsupported {} {:?}", c.kind, c.id));
        }
    }
    fn hierarchy(&mut self, root: &Path, path: &str) {
        let Some(file) = self.file(root, path) else {
            return;
        };
        match streamed::<Scene<IgnoredAny>>(&file) {
            Err(e) => self.errors.push(e),
            Ok(scene) => {
                if let Err(e) = scene.check() {
                    self.errors.push(format!("{path}: {e}"));
                }
                self.coverage.scene_objects += scene.objects.len();
                for o in scene.objects {
                    for c in o.components {
                        self.component(path, &c)
                    }
                }
                self.warnings
                    .extend(scene.warnings.into_iter().map(|w| format!("{path}: {w}")));
            }
        }
    }
    fn panel(&mut self, root: &Path, path: &str, doc: UiPanelDoc) {
        self.coverage.parsed_panels += 1;
        let mut keys = BTreeSet::new();
        for tex in &doc.textures {
            if !keys.insert(&tex.key) {
                self.errors
                    .push(format!("{path}: duplicate texture key {}", tex.key))
            }
            if let Some(p) = &tex.asset_path {
                self.file(root, p);
            } else {
                self.warnings
                    .push(format!("{path}: texture {} has no file", tex.key));
            }
        }
        let mut ids = BTreeSet::new();
        let mut paths = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut stack = vec![(&doc.root, String::new())];
        while let Some((node, p)) = stack.pop() {
            self.coverage.nodes += 1;
            if let Some(id) = node.go_ref {
                if !ids.insert(id) {
                    self.errors
                        .push(format!("{path}: duplicate GameObject {id:?}"))
                }
                if doc.schema_version >= 2 && doc.identity(id).is_none() {
                    self.errors
                        .push(format!("{path}: missing source identity {id:?}"))
                }
            }
            for c in &node.components {
                self.component(path, c)
            }
            names.insert(&node.name);
            if let Some(
                UiGraphic::Image {
                    texture_key,
                    missing_texture,
                    ..
                }
                | UiGraphic::RawImage {
                    texture_key,
                    missing_texture,
                    ..
                },
            ) = &node.graphic
            {
                if let Some(k) = texture_key
                    && !keys.contains(k)
                {
                    self.errors
                        .push(format!("{path}: {p} references unknown texture {k}"))
                }
                if *missing_texture {
                    self.warnings
                        .push(format!("{path}: {p} unresolved texture"));
                }
            }
            stack.extend(node.children.iter().rev().map(|n| {
                (
                    n,
                    if p.is_empty() {
                        n.name.clone()
                    } else {
                        format!("{p}/{}", n.name)
                    },
                )
            }));
            paths.insert(p);
        }
        if doc.root_ref.path_id != 0 && Some(doc.root_ref) != doc.root.go_ref {
            self.errors
                .push(format!("{path}: inconsistent root reference"))
        }
        for b in &doc.script_bindings {
            self.coverage.bindings += 1;
            let resolved = if let Some(id) = b.target_go_ref {
                ids.contains(&id)
            } else if let Some(p) = &b.target_path {
                paths.contains(p)
            } else {
                names.contains(&b.target_name)
            };
            if resolved && b.owner_go_ref.is_none_or(|o| ids.contains(&o)) {
                self.coverage.resolved_bindings += 1
            } else {
                self.errors.push(format!(
                    "{path}: dangling {}.{} -> {}",
                    b.script_name, b.field_name, b.target_name
                ))
            }
        }
        for clip in &doc.animations {
            for track in &clip.tracks {
                if track.times.len() != track.values.len()
                    || track.times.windows(2).any(|t| t[0] > t[1])
                {
                    self.errors
                        .push(format!("{path}: invalid keyframes in {}", clip.name));
                }
            }
        }
        if doc.stats.truncated {
            self.warnings.push(format!("{path}: truncated panel"))
        }
        self.warnings
            .extend(doc.warnings.into_iter().map(|w| format!("{path}: {w}")));
    }
}
pub fn audit(root: &Path) -> Result<Audit, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let m: BevyExportManifest = json(&root.join("manifest.json"))?;
    let mut report = Audit {
        schema_version: m.schema_version,
        unity_version: m.unity_version,
        ..Default::default()
    };
    let losses = root.join("losses.json");
    if losses.is_file() {
        report.losses = json(&losses)?;
    }
    for e in m.audio.iter().chain(&m.fonts).chain(&m.ui_sprites) {
        report.file(&root, &e.asset_path);
    }
    for e in m
        .scenes
        .iter()
        .chain(&m.props)
        .chain(&m.characters)
        .chain(&m.world_props)
        .chain(&m.build_parts)
    {
        report.file(&root, &e.asset_path);
        if let Some(path) = &e.hierarchy {
            report.hierarchy(&root, path);
        }
    }
    for e in m.runtime_scenes {
        report.hierarchy(&root, &e.asset_path);
    }
    let listed: BTreeSet<_> = m.ui_panels.iter().map(|e| e.asset_path.clone()).collect();
    report.coverage.manifest_panels = m.ui_panels.len();
    if listed.len() != m.ui_panels.len() {
        report
            .errors
            .push("duplicate panel path in manifest".into())
    }
    let mut disk = BTreeSet::new();
    let dir = root.join("ui_panels");
    if dir.exists() {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let p = entry.map_err(|e| e.to_string())?.path();
            if p.is_file() && p.extension().is_some_and(|ext| ext == "json") {
                disk.insert(
                    p.strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    report.coverage.disk_panels = disk.len();
    report.unlisted_panels = disk.difference(&listed).cloned().collect();
    for path in listed.union(&disk) {
        if let Some(file) = report.file(&root, path) {
            match json(&file) {
                Ok(doc) => report.panel(&root, path, doc),
                Err(e) => report.errors.push(e),
            }
        }
    }
    Ok(report)
}
