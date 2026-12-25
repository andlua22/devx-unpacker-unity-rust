//! What an export wrote and what it lost, also across `--assets-only` runs.
//!
//! `losses.json` is what `validate` reads. `exports.json` lists the objects in each output
//! file, so that a later run does not report them lost.

use crate::bevy_export::ObjectCount;
use crate::names::{Asset, Commit};
use crate::{ExportError, ExportResult};
use devx_unity_io::losses::{ObjectSet, Record};
use devx_unity_io::{UnityWorkspaceData, class_name_for};
use devx_unity_schema::{AssetRef, BevyExportManifest, Loss, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// Mesh, `Texture2D`, `Cubemap`, `Texture3D`, `Texture2DArray`, `CubemapArray`,
/// `AnimationClip`, `Sprite`, `AudioClip`, `Font`, `ParticleSystem`, `ParticleSystemRenderer`,
/// `RenderSettings` and `LightmapSettings`.
/// Each object of these classes ends up in an output file or in a loss record.
const SWEPT: [i32; 14] = [
    43, 28, 89, 117, 187, 188, 74, 213, 83, 128, 198, 199, 104, 157,
];

/// Stages of records about something that was written, but not completely.
const PARTIAL_STAGES: [&str; 9] = [
    "texture",
    "particle",
    "mesh",
    "collision",
    "skin",
    "ui_nodes",
    "audio",
    crate::clip_sidecar::STAGE,
    crate::runtime_scene::settings::STAGE,
];

/// Stages of records that only say that something was not written.
const SKIP_STAGES: [&str; 4] = ["sweep", "group", "ui_panel", "load"];

#[cfg(test)]
mod tests;

pub(crate) fn is_swept(class_id: i32) -> bool {
    SWEPT.contains(&class_id)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Exports {
    /// Objects by the output file that holds them, relative to the assets directory.
    outputs: BTreeMap<String, ObjectSet>,
    /// Files that a run has loaded.
    loaded: BTreeSet<String>,
    /// Who each named output file belongs to.
    #[serde(default)]
    assets: BTreeMap<String, Asset>,
}

/// What an earlier run left behind.
#[derive(Debug, Default)]
pub(crate) struct Previous {
    losses: Vec<Loss>,
    exports: Exports,
}

fn parse<T: serde::de::DeserializeOwned>(path: &Path) -> ExportResult<Option<T>> {
    if !path.is_file() {
        return Ok(None);
    }
    serde_json::from_slice(&std::fs::read(path)?)
        .map(Some)
        .map_err(|e| ExportError::Yaml(format!("invalid existing {}: {e}", path.display())))
}

impl Previous {
    pub(crate) fn read(assets_dir: &Path) -> ExportResult<Self> {
        Ok(Self {
            losses: parse(&assets_dir.join("losses.json"))?.unwrap_or_default(),
            exports: parse(&assets_dir.join("exports.json"))?.unwrap_or_default(),
        })
    }
}

impl Previous {
    /// Only the names, for a full export: it replaces the rest, and does without a record that
    /// cannot be read.
    pub(crate) fn read_names(assets_dir: &Path) -> Self {
        let exports: Exports = parse(&assets_dir.join("exports.json"))
            .ok()
            .flatten()
            .unwrap_or_default();
        Self {
            losses: Vec::new(),
            exports: Exports {
                assets: exports.assets,
                ..Exports::default()
            },
        }
    }

    pub(crate) fn assets(&self) -> &BTreeMap<String, Asset> {
        &self.exports.assets
    }

    /// The objects that earlier runs put into each file.
    pub(crate) fn outputs(&self) -> &BTreeMap<String, ObjectSet> {
        &self.exports.outputs
    }

    pub(crate) fn follow_moves(&mut self, moved: &BTreeMap<String, String>) {
        let outputs = std::mem::take(&mut self.exports.outputs);
        for (path, objects) in outputs {
            let path = moved.get(&path).cloned().unwrap_or(path);
            let into = self.exports.outputs.entry(path).or_default();
            for (file, ids) in objects {
                into.entry(file).or_default().extend(ids);
            }
        }
    }
}

/// The ledger of one finished run.
pub(crate) struct Settled {
    /// This run's losses.
    pub losses: Vec<Loss>,
    pub object_counts: BTreeMap<String, ObjectCount>,
}

type Key<'a> = (&'a str, i64);

fn key(loss: &Loss) -> Key<'_> {
    (&loss.source_file, loss.path_id)
}

fn only_skipped(loss: &Loss) -> bool {
    loss.is_cap_or_filter() && SKIP_STAGES.contains(&loss.stage.as_str())
}

fn contains(set: &ObjectSet, (file, path_id): Key<'_>) -> bool {
    set.get(file).is_some_and(|ids| ids.contains(&path_id))
}

fn add(set: &mut ObjectSet, file: &str, path_id: i64) {
    set.entry(file.to_owned()).or_default().insert(path_id);
}

fn base_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn fallback_reason(class_id: i32) -> &'static str {
    match class_id {
        43 => "filter: no exported hierarchy draws it",
        28 => "filter: no exported material, sprite or panel uses it",
        74 => "filter: no exported model, scene or panel plays it",
        213 => "filter: neither exported as a UI sprite nor used by an exported panel",
        89 | 117 | 187 | 188 => "filter: this texture class is not exported",
        198 | 199 => "filter: no exported hierarchy or panel document holds it",
        104 | 157 => "filter: no exported hierarchy document holds it",
        _ => "filter: not exported by this run",
    }
}

/// What a run had in front of it, which the written and lost objects have to add up to.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct Inventory {
    /// The swept objects: source file, path id and class id.
    pub objects: Vec<(String, i64, i32)>,
    /// Every file that was loaded.
    pub files: Vec<String>,
}

impl Inventory {
    /// The files of `workspace`, and the swept objects of those that `include` accepts.
    pub(crate) fn of(workspace: &UnityWorkspaceData, include: impl Fn(usize) -> bool) -> Self {
        let mut out = Self::default();
        for (index, loaded) in workspace.files.iter().enumerate() {
            out.files.push(loaded.virtual_path.clone());
            if include(index) {
                let swept = loaded.file.objects.iter().filter(|i| is_swept(i.type_id));
                out.objects.extend(
                    swept.map(|i| (loaded.virtual_path.clone(), i.path_id, i.type_id)),
                );
            }
        }
        out
    }
}

/// Records every swept object that was neither written nor already recorded.
fn sweep(inventory: &Inventory, record: &mut Record, written: &ObjectSet) {
    let mut recorded = ObjectSet::new();
    // A record about a part of a clip does not say why the clip itself is missing. Nor does one
    // about a particle system or renderer that no document holds: it is made whenever the
    // component is read, which the ranking of UI panels does too.
    let of_objects = record.losses.iter().filter(|l| {
        let particle = l.stage == "particle"
            && matches!(l.class.as_str(), "ParticleSystem" | "ParticleSystemRenderer");
        l.stage != crate::clip_sidecar::STAGE && (!particle || contains(&record.held, key(l)))
    });
    for loss in of_objects {
        add(&mut recorded, &loss.source_file, loss.path_id);
    }
    for (file, path_id, class_id) in &inventory.objects {
        let object = (file.as_str(), *path_id);
        if contains(written, object) || contains(&recorded, object) {
            continue;
        }
        let hint = record.hints.get(file).and_then(|ids| ids.get(path_id));
        let reason = hint.map_or_else(|| fallback_reason(*class_id), |(_, reason)| reason);
        record.losses.insert(Loss {
            source_file: file.clone(),
            path_id: *path_id,
            class: class_name_for(*class_id),
            stage: "sweep".to_owned(),
            reason: reason.to_owned(),
        });
    }
}

/// The objects a manifest names. A runtime scene names GameObjects, while the losses of a
/// hierarchy are keyed on its root Transform, so both are listed.
fn manifest_objects(
    transform: &dyn Fn(&str, i64) -> Option<i64>,
    manifest: &BevyExportManifest,
) -> ObjectSet {
    let mut set = ObjectSet::new();
    let models = manifest
        .scenes
        .iter()
        .chain(&manifest.characters)
        .chain(&manifest.props);
    let media = manifest
        .audio
        .iter()
        .chain(&manifest.fonts)
        .chain(&manifest.ui_sprites);
    let named = models
        .flat_map(|e| &e.sources)
        .chain(media.flat_map(|e| &e.sources))
        .chain(manifest.ui_panels.iter().flat_map(|e| &e.sources));
    for id in named {
        add(&mut set, &id.source_file, id.path_id);
    }
    for ObjectId {
        source_file,
        path_id,
    } in manifest.runtime_scenes.iter().flat_map(|e| &e.sources)
    {
        add(&mut set, source_file, *path_id);
        if let Some(transform) = transform(source_file, *path_id) {
            add(&mut set, source_file, transform);
        }
    }
    set
}

/// The Transform of the GameObject `path_id` in each file of a workspace.
pub(crate) fn transforms_in(
    workspace: &UnityWorkspaceData,
) -> impl Fn(&str, i64) -> Option<i64> {
    let files: HashMap<&str, usize> = workspace
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| (file.virtual_path.as_str(), index))
        .collect();
    move |source_file, path_id| {
        let file_index = *files.get(source_file)?;
        transform_of(workspace, AssetRef { file_index, path_id })
    }
}

/// Whether a loaded file of this base name holds the object.
pub(crate) fn holds_in(workspace: &UnityWorkspaceData) -> impl Fn(&str, i64) -> bool {
    move |name, path_id| {
        workspace.files.iter().any(|file| {
            base_name(&file.virtual_path) == name
                && file.file.objects.iter().any(|o| o.path_id == path_id)
        })
    }
}

/// What the ledger has to know about the input of a run.
pub(crate) struct Input<'a> {
    pub inventory: Inventory,
    pub transform: &'a dyn Fn(&str, i64) -> Option<i64>,
    /// Whether a loaded file of a base name holds an object.
    pub holds: &'a dyn Fn(&str, i64) -> bool,
}

fn transform_of(workspace: &UnityWorkspaceData, game_object: AssetRef) -> Option<i64> {
    let object = crate::ui_canvas::read_workspace_object(workspace, game_object)?;
    crate::ui_canvas::collect_go_component_refs(workspace, game_object.file_index, &object)
        .into_iter()
        .find(|c| {
            workspace
                .object_info(c.file_index, c.path_id)
                .is_some_and(|(_, info)| matches!(info.type_id, 4 | 224))
        })
        .map(|c| c.path_id)
}

/// Completes the losses of a run, merges them with the earlier ones and puts both files into
/// `commit`. `manifest` is the manifest as it will be written, after any merge.
pub(crate) fn settle(
    input: &Input<'_>,
    assets_dir: &Path,
    previous: Previous,
    mut record: Record,
    manifest: &BevyExportManifest,
    assets: BTreeMap<String, Asset>,
    commit: &mut Commit,
) -> ExportResult<Settled> {
    let mut outputs = BTreeMap::new();
    let mut written = ObjectSet::new();
    // What the hierarchy documents of this run hold, and what its other files do.
    let (mut in_documents, mut elsewhere) = (ObjectSet::new(), ObjectSet::new());
    for (output, objects) in std::mem::take(&mut record.written) {
        let of_kind = if output.ends_with(".unity.json") {
            &mut in_documents
        } else {
            &mut elsewhere
        };
        for (file, ids) in &objects {
            written.entry(file.clone()).or_default().extend(ids);
            of_kind.entry(file.clone()).or_default().extend(ids);
        }
        let relative = Path::new(&output)
            .strip_prefix(assets_dir)
            .map_or_else(|_| output.clone(), |p| p.to_string_lossy().into_owned());
        let into: &mut ObjectSet = outputs.entry(relative).or_default();
        for (file, ids) in objects {
            into.entry(file).or_default().extend(ids);
        }
    }
    let inventory = &input.inventory;
    sweep(inventory, &mut record, &written);

    // Earlier outputs that are still there and that this run did not write again.
    let mut exports = previous.exports;
    exports
        .outputs
        .retain(|path, _| commit.exists(path));
    exports.outputs.extend(outputs);
    // A file that several objects share also holds those that this run did not load.
    for (path, asset) in assets.iter().filter(|(_, asset)| asset.owners.len() > 1) {
        let into = exports.outputs.entry(path.clone()).or_default();
        for owner in &asset.owners {
            add(into, &owner.source_file, owner.path_id);
        }
    }
    exports.assets = assets;
    let loaded_now: BTreeSet<&str> = inventory.files.iter().map(String::as_str).collect();
    exports
        .loaded
        .extend(loaded_now.iter().map(|&path| path.to_owned()));

    let mut exported = manifest_objects(input.transform, manifest);
    for objects in exports.outputs.values() {
        for (file, ids) in objects {
            exported.entry(file.clone()).or_default().extend(ids);
        }
    }

    // A file, or anything inside a bundle.
    let inside = |paths: &BTreeSet<&str>, name: &str| {
        let prefix = format!("{name}/");
        paths.contains(name)
            || paths
                .range(prefix.as_str()..)
                .next()
                .is_some_and(|path| path.starts_with(&prefix))
    };
    let loaded_ever: BTreeSet<&str> = exports.loaded.iter().map(String::as_str).collect();
    let obsolete = |loss: &Loss| {
        if loss.path_id == 0 {
            loss.is_cap_or_filter()
                && loss.stage == "load"
                && inside(&loaded_ever, &loss.source_file)
        } else {
            only_skipped(loss) && contains(&exported, key(loss))
        }
    };
    let current: Vec<Loss> = std::mem::take(&mut record.losses)
        .into_iter()
        .filter(|loss| !obsolete(loss))
        .collect();

    let mut skipped_now = ObjectSet::new();
    for loss in current.iter().filter(|loss| only_skipped(loss)) {
        add(&mut skipped_now, &loss.source_file, loss.path_id);
    }
    // A reference into a file that was not loaded, which now is and holds the object.
    let resolved = |loss: &Loss| {
        loss.stage == "reference" && (input.holds)(&base_name(&loss.source_file), loss.path_id)
    };
    let mut recorded: BTreeSet<Loss> = previous
        .losses
        .into_iter()
        .filter(|loss| {
            let examined = if loss.path_id == 0 {
                // A file that loads now is reported again below if it is still broken.
                inside(&loaded_now, &loss.source_file)
            } else {
                // A write replaces what was said to be missing from the file that it rewrites.
                // Only a hierarchy document holds colliders, and of a mesh it holds no more
                // than the collision geometry.
                let rewritten = match (loss.stage.as_str(), loss.class.as_str()) {
                    ("collision", _) => &in_documents,
                    // Panel documents hold particle systems too.
                    ("particle", _) => &written,
                    (_, "Mesh") => &elsewhere,
                    _ => &written,
                };
                contains(rewritten, key(loss))
                    || contains(&record.read, key(loss))
                        && !PARTIAL_STAGES.contains(&loss.stage.as_str())
                    || only_skipped(loss) && contains(&skipped_now, key(loss))
                    || resolved(loss)
            };
            !examined && !obsolete(loss)
        })
        .collect();
    recorded.extend(current.iter().cloned());

    let mut lost = ObjectSet::new();
    for loss in &recorded {
        add(&mut lost, &loss.source_file, loss.path_id);
    }
    let mut object_counts: BTreeMap<String, ObjectCount> = BTreeMap::new();
    let mut seen = ObjectSet::new();
    for (file, path_id, class_id) in &inventory.objects {
        let object = (file.as_str(), *path_id);
        if contains(&seen, object) {
            continue;
        }
        add(&mut seen, file, *path_id);
        let count = object_counts.entry(class_name_for(*class_id)).or_default();
        count.discovered += 1;
        if contains(&exported, object) {
            count.written += 1;
        } else if contains(&lost, object) {
            count.lost += 1;
        }
    }

    let recorded: Vec<Loss> = recorded.into_iter().collect();
    for (name, bytes) in [
        ("losses.json", serde_json::to_vec_pretty(&recorded)),
        ("exports.json", serde_json::to_vec(&exports)),
    ] {
        let bytes = bytes.map_err(|e| ExportError::Yaml(format!("{name} serialize: {e}")))?;
        commit.put(name, &bytes)?;
    }
    Ok(Settled {
        losses: current,
        object_counts,
    })
}
