//! One job: loads a bundle with what it refers to, exports it, and keeps what the publish step
//! needs to name and account for its files. Runs in a process of its own, so that all of its
//! memory is gone when it ends.

use super::profile::{Export, GlbStep, UnpackStep};
use super::units::{self, InputKind, Unit};
use super::{PipelineError, Result, digest, file_digest};
use crate::bevy_export::clips::{self, ClipSurvey, JobClips};
use crate::bevy_export::{Scope, extract_assets};
use crate::clip_sidecar::ClipBook;
use crate::export_ledger::{self, Inventory};
use crate::hierarchy::{
    discover_hierarchy_groups, sanitize_stem, select_animation_clips, write_hierarchy_glb,
};
use crate::names::{Names, Owner, Portable};
use crate::{ExportAssetOptions, build_export_artifact_with_cache, source_file_of};
use devx_codecs::gltf_scene::GltfSceneOptions;
use devx_codecs::material_extras::ShaderRules;
use devx_core::AssetCatalog;
use devx_plugin_api::{AssetRef, InMemoryHostContext};
use devx_plugins_builtin::default_plugin_registry;
use devx_unity_io::{UnityWorkspaceData, losses};
use devx_unity_schema::{BevyExportManifest, Loss};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The record of a finished job, beside its files.
pub const RECORD: &str = "job.json";
/// Scene textures, which are named by their content.
pub const TEXTURES: &str = "textures";
/// The staged files.
pub const FILES: &str = "files";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The bundle that the job exports.
    Primary,
    /// Loaded because the primary one refers to it.
    Dependency,
    /// Named by `with`, or referred to by such a bundle.
    Context,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobUnit {
    pub unit: Unit,
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSpec {
    pub key: String,
    pub input: PathBuf,
    pub kind: InputKind,
    /// The primary unit and its dependencies, then the context, each part sorted by id.
    pub units: Vec<JobUnit>,
    pub export: Export,
    /// The profile's shader names.
    pub shaders: ShaderRules,
    /// See [`Scope::skip_internal`].
    pub skip_internal: bool,
    /// Looks at the models and clips of the primary unit and exports nothing.
    pub survey: bool,
    /// See [`Scope::clips`].
    pub clips: Option<JobClips>,
    /// Where the job writes.
    pub out: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct JobRecord {
    pub key: String,
    pub staged: Vec<Portable>,
    /// Of a survey.
    pub survey: Option<ClipSurvey>,
    /// Of a `bevy` job, with tokens for names.
    pub manifest: Option<BevyExportManifest>,
    /// The text of `project_settings.json`, of a `bevy` job that loaded the global managers. Kept
    /// as text, since a number read back from JSON may differ in its last digit.
    #[serde(default)]
    pub project_settings: Option<String>,
    pub losses: Vec<Loss>,
    /// Source file, path id, rank and reason.
    pub hints: Vec<(String, i64, u8, String)>,
    /// Token paths and scene textures, with the objects in them.
    pub written: BTreeMap<String, BTreeMap<String, BTreeSet<i64>>>,
    pub inventory: Inventory,
    /// Source file, GameObject and Transform of the roots of runtime scenes.
    pub transforms: Vec<(String, i64, i64)>,
    pub warnings: Vec<String>,
    /// SHA-256 of every file of the job, by its path below the job directory.
    pub digests: BTreeMap<String, String>,
}

impl JobRecord {
    /// The record in `dir`, if it is the one of `key` and all of its files are as written.
    pub(super) fn cached(dir: &Path, key: &str) -> Option<Self> {
        let bytes = std::fs::read(dir.join(RECORD)).ok()?;
        let record: Self = serde_json::from_slice(&bytes).ok()?;
        let intact = record.key == key
            && record
                .digests
                .iter()
                .all(|(path, sha)| file_digest(&dir.join(path)).is_ok_and(|found| found == *sha));
        intact.then_some(record)
    }
}

/// Runs the job that `spec` describes and writes its record into `spec.out`.
pub fn execute(spec: &JobSpec) -> Result<()> {
    let listed: Vec<&Unit> = spec.units.iter().map(|u| &u.unit).collect();
    let (workspace, ranges) = units::load(&spec.input, spec.kind, &listed)?;
    let mut scope = Scope {
        skip_internal: spec.skip_internal,
        clips: spec.clips.clone(),
        ..Scope::default()
    };
    for (unit, range) in spec.units.iter().zip(ranges) {
        match unit.role {
            Role::Primary => scope.primary.extend(range),
            Role::Context => scope.context.extend(range),
            Role::Dependency => {}
        }
    }
    std::fs::create_dir_all(spec.out.join(FILES))?;
    let mut record = match &spec.export {
        Export::Bevy(step) if spec.survey => JobRecord {
            survey: Some(clips::survey(&workspace, &step.options(), &scope)),
            warnings: load_warnings(&workspace),
            ..JobRecord::default()
        },
        Export::Bevy(step) => {
            let mut options = step.options();
            options.shader_rules.clone_from(&spec.shaders);
            bevy(spec, workspace, &scope, &options)?
        }
        Export::Glb(step) => glb(spec, workspace, &scope, step)?,
        Export::Unpack(step) => unpack(spec, workspace, &scope, step)?,
    };
    record.key.clone_from(&spec.key);
    for dir in [FILES, TEXTURES] {
        let path = spec.out.join(dir);
        if !path.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let name = format!("{dir}/{}", entry.file_name().to_string_lossy());
            let sha = file_digest(&entry.path())?;
            record.digests.insert(name, sha);
        }
    }
    let bytes = serde_json::to_vec(&record).map_err(PipelineError::json)?;
    crate::names::write_atomic(&spec.out.join(RECORD), &bytes)?;
    Ok(())
}

fn names_for(spec: &JobSpec) -> Result<(Names, PathBuf)> {
    let root = spec.out.join("assets");
    std::fs::create_dir_all(&root)?;
    Ok((Names::seeded(&root, &spec.input, &spec.key)?, root))
}

fn bevy(
    spec: &JobSpec,
    mut workspace: UnityWorkspaceData,
    scope: &Scope,
    opts: &crate::bevy_export::BevyExportOptions,
) -> Result<JobRecord> {
    let (mut names, root) = names_for(spec)?;
    let recording = losses::LossScope::start();
    let extracted = extract_assets(&mut workspace, &mut names, &root, opts, Some(scope))?;
    for loss in &workspace.load_losses {
        losses::push(loss.clone());
    }
    let recorded = recording.finish();
    let mut record = JobRecord {
        staged: names.detach(&spec.out.join(FILES))?,
        inventory: Inventory::of(&workspace, |i| scope.primary.contains(&i)),
        warnings: extracted.warnings,
        losses: recorded.losses.into_iter().collect(),
        ..JobRecord::default()
    };
    for (file, objects) in recorded.hints {
        for (path_id, (rank, reason)) in objects {
            record.hints.push((file.clone(), path_id, rank, reason));
        }
    }
    // Scene textures are recorded under the directory of this job.
    for (output, objects) in recorded.written {
        let output = Path::new(&output)
            .strip_prefix(&root)
            .map_or_else(|_| output.clone(), |p| p.to_string_lossy().into_owned());
        record.written.entry(output).or_default().extend(objects);
    }
    let transform = export_ledger::transforms_in(&workspace);
    for source in extracted
        .manifest
        .runtime_scenes
        .iter()
        .flat_map(|e| &e.sources)
    {
        if let Some(found) = transform(&source.source_file, source.path_id) {
            let file = source.source_file.clone();
            record.transforms.push((file, source.path_id, found));
        }
    }
    record.manifest = Some(extracted.manifest);
    record.project_settings = extracted
        .project_settings
        .map(|settings| serde_json::to_string_pretty(&settings))
        .transpose()
        .map_err(PipelineError::json)?;
    let textures = root.join("scenes/textures");
    if textures.is_dir() {
        std::fs::rename(textures, spec.out.join(TEXTURES))?;
    }
    std::fs::remove_dir_all(root)?;
    Ok(record)
}

/// What could not be loaded, for the steps that write no loss record.
fn load_warnings(workspace: &UnityWorkspaceData) -> Vec<String> {
    workspace
        .load_losses
        .iter()
        .map(|l| format!("{}: {}", l.source_file, l.reason))
        .collect()
}

/// The object that stands for the roots of a model, whatever order they were loaded in.
fn root_owner(
    names: &mut Names,
    workspace: &UnityWorkspaceData,
    roots: &[AssetRef],
    label: &str,
) -> Option<Owner> {
    let (file, path_id) = roots
        .iter()
        .filter_map(|r| Some((&workspace.files.get(r.file_index)?.virtual_path, r.path_id)))
        .min()?;
    Some(names.owner(file, path_id, label))
}

fn glb(
    spec: &JobSpec,
    workspace: UnityWorkspaceData,
    scope: &Scope,
    step: &GlbStep,
) -> Result<JobRecord> {
    let (mut names, root) = names_for(spec)?;
    let roots: Vec<AssetRef> = discover_hierarchy_groups(&workspace, None)
        .into_iter()
        .flat_map(|g| g.roots)
        .filter(|r| scope.primary.contains(&r.file_index))
        .collect();
    let mut record = JobRecord {
        warnings: load_warnings(&workspace),
        ..JobRecord::default()
    };
    let primary = spec.units.iter().find(|u| u.role == Role::Primary);
    let id = primary.map_or("", |u| u.unit.id.as_str());
    if roots.is_empty() {
        record
            .warnings
            .push(format!("{id}: no hierarchy, so no model"));
    } else {
        let filters: Vec<String> = step
            .anim_clips
            .iter()
            .map(|f| f.trim().to_ascii_lowercase())
            .filter(|f| !f.is_empty())
            .collect();
        let clips = select_animation_clips(&workspace, &filters, !scope.context.is_empty(), |i| {
            scope.context.contains(&i)
        });
        let stem = step.file.as_deref().map_or_else(
            || {
                let name = id.rsplit('/').next().unwrap_or(id);
                sanitize_stem(name.rsplit_once('.').map_or(name, |(stem, _)| stem))
            },
            |file| file.strip_suffix(".glb").unwrap_or(file).to_owned(),
        );
        let token = names.stage("", "glb");
        let report = write_hierarchy_glb(
            &workspace,
            &roots,
            &clips,
            &token.file,
            &GltfSceneOptions {
                shader_rules: spec.shaders.clone(),
                ..step.options()
            },
        )?;
        // A `glb` step has no ledger of its own: the publish step takes these records.
        let path = names.companion(&token, "clips.json");
        let animations = &report.summary.clips;
        let (sidecar, lost) = ClipBook::default().write_unlisted(&workspace, animations, &path)?;
        record.losses = lost;
        if let Some(owner) = root_owner(&mut names, &workspace, &roots, &stem) {
            let companions: &[&str] = if sidecar { &["clips.json"] } else { &[] };
            names.claim(&token, &stem, owner, companions);
        }
    }
    record.staged = names.detach(&spec.out.join(FILES))?;
    std::fs::remove_dir_all(root)?;
    Ok(record)
}

fn exporter_id(kind: &str, asked: Option<&str>, default: &str, known: &[&str]) -> Result<String> {
    let asked = asked.unwrap_or(default).to_ascii_lowercase();
    if known.contains(&asked.as_str()) {
        Ok(format!("builtin.{asked}"))
    } else {
        Err(PipelineError::Other(format!(
            "unknown {kind} format `{asked}`"
        )))
    }
}

fn unpack(
    spec: &JobSpec,
    workspace: UnityWorkspaceData,
    scope: &Scope,
    step: &UnpackStep,
) -> Result<JobRecord> {
    let opts = ExportAssetOptions {
        texture_exporter_id: exporter_id(
            "texture",
            step.tex.as_deref(),
            "png",
            &["png", "jpg", "webp", "bmp", "dds", "tga"],
        )?,
        mesh_exporter_id: exporter_id(
            "mesh",
            step.mesh.as_deref(),
            "obj",
            &["obj", "fbx", "glb", "dae", "ply", "stl"],
        )?,
        ..ExportAssetOptions::default()
    };
    let (mut names, root) = names_for(spec)?;
    let mut record = JobRecord {
        warnings: load_warnings(&workspace),
        ..JobRecord::default()
    };
    let catalog = AssetCatalog::from_workspace(Arc::new(workspace));
    let registry = default_plugin_registry();
    let mut host = InMemoryHostContext::with_assets(
        catalog.entries.iter().map(|e| e.summary.clone()).collect(),
    );
    let mut cache = HashMap::new();
    let class = step.class.as_deref();
    let chosen: HashSet<&str> = step.pick.keys().map(String::as_str).collect();
    for entry in &catalog.entries {
        let asset = entry.asset_ref;
        if !scope.primary.contains(&asset.file_index)
            || class.is_some_and(|c| !entry.summary.class_name.eq_ignore_ascii_case(c))
        {
            continue;
        }
        let built = build_export_artifact_with_cache(
            &catalog, asset, &registry, &mut host, &opts, &mut cache,
        );
        let artifact = match built {
            Ok(artifact) => artifact,
            Err(e) => {
                let source = source_file_of(&catalog, asset.file_index);
                record
                    .warnings
                    .push(format!("{source} {}: {e}", asset.path_id));
                continue;
            }
        };
        let relative = if chosen.is_empty() {
            artifact.relative_path
        } else {
            let name = artifact
                .relative_path
                .rsplit('/')
                .next()
                .unwrap_or_default();
            match step.pick.get(name) {
                Some(target) => target.clone(),
                None => continue,
            }
        };
        let (dir, file) = relative.rsplit_once('/').unwrap_or(("", &relative));
        // Only plain parts: nothing may be written outside of the directory.
        let dir: Vec<&str> = dir
            .split('/')
            .filter(|p| !matches!(*p, "" | "." | ".."))
            .collect();
        let (stem, extension) = file.rsplit_once('.').unwrap_or((file, ""));
        let source = source_file_of(&catalog, asset.file_index).to_owned();
        let owner = names.owner(&source, asset.path_id, stem);
        names.add(&dir.join("/"), stem, extension, &artifact.bytes, owner)?;
    }
    record.staged = names.detach(&spec.out.join(FILES))?;
    std::fs::remove_dir_all(root)?;
    Ok(record)
}

/// The key of a job: the tool, the options and the contents of every bundle that it loads.
pub(super) fn key_of(tool: &str, spec: &JobSpec) -> Result<String> {
    let units: Vec<(String, Role)> = spec
        .units
        .iter()
        .map(|u| (units::identity(&u.unit), u.role))
        .collect();
    let how = (
        &spec.export,
        &spec.shaders,
        spec.skip_internal,
        spec.survey,
        &spec.clips,
    );
    let text = serde_json::to_vec(&(tool, spec.kind, how, units)).map_err(PipelineError::json)?;
    Ok(digest(&text))
}
