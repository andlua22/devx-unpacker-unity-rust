//! Puts the files of every job together, the way one export over all bundles would have, and
//! brings the output directory up to date with them.
//!
//! The whole output is first built in a directory of its own, from nothing but the job records,
//! so it does not depend on the order or the history of the runs. Then the files that differ are
//! moved into the output, and the files that the log says it published and that are no longer
//! made are removed. A file that someone else wrote or changed is never touched.

use super::job::{FILES, JobRecord, TEXTURES};
use super::log::{Event, Files, Log};
use super::profile::{Export, Step};
use super::units::walk;
use super::{PipelineError, Result, file_digest};
use crate::bevy_export::clips::ClipPlan;
use crate::bevy_export::{final_manifest, write_bevy_project_files, write_validation};
use crate::export_ledger::{self, Input, Inventory, Previous};
use crate::hierarchy::sanitize_stem;
use crate::names::{Names, Unowned, retoken_text};
use devx_unity_io::losses::Record;
use devx_unity_schema::settings::ProjectSettings;
use devx_unity_schema::{BevyExportManifest, BevyGlbEntry, BevyMediaEntry, Loss, ObjectId};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::FileType;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(super) struct Finished<'a> {
    /// The place of the step in the profile.
    pub number: usize,
    pub step: &'a Step,
    pub input: &'a Path,
    pub record: JobRecord,
    /// The directory of the job.
    pub dir: PathBuf,
}

const DIRECTORIES: [&str; 7] = [
    "scenes",
    "scenes/textures",
    "models",
    "audio",
    "fonts",
    "ui",
    "ui_panels",
];

fn reparse<T: serde::Serialize + serde::de::DeserializeOwned>(
    value: &T,
    tokens: &HashMap<String, String>,
) -> Result<T> {
    let text = serde_json::to_string(value).map_err(PipelineError::json)?;
    serde_json::from_str(&retoken_text(&text, tokens)).map_err(PipelineError::json)
}

fn ui_sprite_filtered(step: &Step) -> bool {
    matches!(&step.export, Export::Bevy(bevy) if !bevy.ui_sprites.is_empty())
}

/// The names of the sprites of all jobs, which shadow raw textures of the same name.
fn sprite_names(jobs: &[&Finished<'_>]) -> HashSet<String> {
    jobs.iter()
        .filter_map(|j| j.record.manifest.as_ref())
        .flat_map(|m| &m.ui_sprites)
        .filter(|e| e.kind == "sprite")
        .map(|e| sanitize_stem(&e.name))
        .collect()
}

/// What the jobs of one root add up to.
#[derive(Default)]
struct Combined {
    manifest: Option<BevyExportManifest>,
    record: Record,
    inventory: Inventory,
    transforms: HashMap<(String, i64), i64>,
    warnings: Vec<String>,
    /// The text of `project_settings.json`.
    project_settings: Option<String>,
}

impl Combined {
    /// The first job that has settings gives them. Other ones, of another input, are recorded.
    fn add_project_settings(&mut self, more: &str) -> Result<()> {
        let Some(kept) = &self.project_settings else {
            self.project_settings = Some(more.to_owned());
            return Ok(());
        };
        if kept == more {
            return Ok(());
        }
        let other: ProjectSettings = serde_json::from_str(more).map_err(PipelineError::json)?;
        for (class, id) in other.sources {
            self.record.losses.insert(Loss {
                source_file: id.source_file,
                path_id: id.path_id,
                class,
                stage: "project_settings".to_owned(),
                reason: "filter: project_settings.json holds the settings of another input"
                    .to_owned(),
            });
        }
        Ok(())
    }

    fn add_manifest(&mut self, mut more: BevyExportManifest) {
        let Some(into) = &mut self.manifest else {
            self.manifest = Some(more);
            return;
        };
        into.build_parts.append(&mut more.build_parts);
        into.world_props.append(&mut more.world_props);
        into.scenes.append(&mut more.scenes);
        into.runtime_scenes.append(&mut more.runtime_scenes);
        into.characters.append(&mut more.characters);
        into.props.append(&mut more.props);
        into.audio.append(&mut more.audio);
        into.fonts.append(&mut more.fonts);
        into.ui_sprites.append(&mut more.ui_sprites);
        into.ui_panels.append(&mut more.ui_panels);
    }
}

/// Links a file into the tree, or copies it.
fn place(from: &Path, to: &Path) -> Result<()> {
    if !to.is_file() && std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// The lowest rank wins, then the first.
fn add_hint(record: &mut Record, file: &str, path_id: i64, rank: u8, reason: &str) {
    let hints = record.hints.entry(file.to_owned()).or_default();
    if hints.get(&path_id).is_none_or(|(old, _)| rank < *old) {
        hints.insert(path_id, (rank, reason.to_owned()));
    }
}

/// Adopts the files of one job into `names` and adds what it says about them.
fn take(
    names: &mut Names,
    job: &Finished<'_>,
    root: &Path,
    shadowing: &HashSet<String>,
    combined: &mut Combined,
) -> Result<()> {
    let record = &job.record;
    names.set_input(job.input);
    // The raw textures of a UI bundle are exported in place of sprites, which one run over all
    // bundles only does if it has no sprite at all, or for a name that no sprite has.
    let filtered = ui_sprite_filtered(job.step);
    let mut shadowed: BTreeMap<String, String> = BTreeMap::new();
    if let Some(manifest) = &record.manifest {
        for entry in manifest.ui_sprites.iter().filter(|e| e.kind == "texture2d") {
            let stem = sanitize_stem(&entry.name);
            let subdirs = matches!(&job.step.export, Export::Bevy(b) if b.sprite_subdirs);
            let drop = if filtered {
                !subdirs && shadowing.contains(&stem)
            } else {
                !shadowing.is_empty()
            };
            if drop {
                shadowed.insert(entry.asset_path.clone(), stem);
            }
        }
    }

    let mut tokens = HashMap::new();
    let mut adopted = Vec::new();
    let mut skipped = HashSet::new();
    for item in &record.staged {
        // An image that a panel also draws stays, without its sprite entry.
        if shadowed.contains_key(&item.token_path()) && !item.of_a_panel() {
            skipped.insert(item.token_path());
            continue;
        }
        let (token, index) = names.adopt(item, &job.dir.join(FILES))?;
        tokens.insert(item.token_stem.clone(), token);
        adopted.extend(index);
    }
    for index in adopted {
        names.retoken(index, &tokens)?;
    }

    let textures = job.dir.join(TEXTURES);
    if textures.is_dir() {
        let into = root.join("scenes/textures");
        std::fs::create_dir_all(&into)?;
        for entry in std::fs::read_dir(textures)? {
            let entry = entry?;
            place(&entry.path(), &into.join(entry.file_name()))?;
        }
    }

    for (output, objects) in &record.written {
        if skipped.contains(output) {
            if filtered && let Some(stem) = shadowed.get(output) {
                let reason = format!("filter: `{stem}` is already exported under that name");
                for (file, ids) in objects {
                    let hints = combined.record.hints.entry(file.clone()).or_default();
                    for &id in ids {
                        hints.entry(id).or_insert_with(|| (3, reason.clone()));
                    }
                }
            }
            continue;
        }
        let output = retoken_text(output, &tokens);
        let into = combined.record.written.entry(output).or_default();
        for (file, ids) in objects {
            into.entry(file.clone()).or_default().extend(ids);
        }
    }
    let unfiltered_fallback = !filtered && !shadowing.is_empty();
    for loss in &record.losses {
        if unfiltered_fallback && loss.stage == "ui_sprite" && loss.class == "Texture2D" {
            continue;
        }
        combined.record.losses.insert(Loss {
            reason: retoken_text(&loss.reason, &tokens),
            ..loss.clone()
        });
    }
    for (file, path_id, rank, reason) in &record.hints {
        add_hint(&mut combined.record, file, *path_id, *rank, reason);
    }
    combined
        .inventory
        .objects
        .extend(record.inventory.objects.iter().cloned());
    combined
        .inventory
        .files
        .extend(record.inventory.files.iter().cloned());
    for (file, object, transform) in &record.transforms {
        combined
            .transforms
            .insert((file.clone(), *object), *transform);
    }
    combined
        .warnings
        .extend(record.warnings.iter().map(|w| retoken_text(w, &tokens)));
    if let Some(settings) = &record.project_settings {
        combined.add_project_settings(settings)?;
    }
    if let Some(manifest) = &record.manifest {
        let mut manifest = manifest.clone();
        manifest
            .ui_sprites
            .retain(|e| !shadowed.contains_key(&e.asset_path));
        combined.add_manifest(reparse(&manifest, &tokens)?);
    }
    Ok(())
}

fn merge_sources(into: &mut Vec<ObjectId>, more: &[ObjectId]) {
    into.extend_from_slice(more);
    into.sort();
    into.dedup();
}

/// One entry for each file, in the order of the paths.
fn tidy(manifest: &mut BevyExportManifest) {
    let glb = |list: &mut Vec<BevyGlbEntry>| {
        list.sort_by(|a, b| a.asset_path.cmp(&b.asset_path));
        list.dedup_by(|next, kept| {
            let same = next.asset_path == kept.asset_path;
            if same {
                merge_sources(&mut kept.sources, &next.sources);
            }
            same
        });
    };
    let media = |list: &mut Vec<BevyMediaEntry>| {
        list.sort_by(|a, b| a.asset_path.cmp(&b.asset_path));
        list.dedup_by(|next, kept| {
            let same = next.asset_path == kept.asset_path;
            if same {
                merge_sources(&mut kept.sources, &next.sources);
            }
            same
        });
    };
    glb(&mut manifest.build_parts);
    glb(&mut manifest.world_props);
    glb(&mut manifest.scenes);
    glb(&mut manifest.characters);
    glb(&mut manifest.props);
    media(&mut manifest.runtime_scenes);
    media(&mut manifest.audio);
    media(&mut manifest.fonts);
    media(&mut manifest.ui_sprites);
    manifest
        .ui_panels
        .sort_by(|a, b| a.asset_path.cmp(&b.asset_path));
    manifest
        .ui_panels
        .dedup_by(|a, b| a.asset_path == b.asset_path);
}

fn assemble_root(
    merge_root: &Path,
    base: &Path,
    jobs: &[&Finished<'_>],
    plans: &BTreeMap<usize, ClipPlan>,
) -> Result<()> {
    std::fs::create_dir_all(merge_root)?;
    let Some(first) = jobs.first() else {
        return Ok(());
    };
    let mut names = Names::seeded(merge_root, first.input, "publish")?;
    names.set_base(base);
    let shadowing = sprite_names(jobs);
    let mut combined = Combined::default();
    // What only the choice over all bundles knows of the clips that are left out.
    let steps: BTreeSet<usize> = jobs.iter().map(|j| j.number).collect();
    for plan in steps.iter().filter_map(|number| plans.get(number)) {
        for (file, path_id, rank, reason) in &plan.hints {
            add_hint(&mut combined.record, file, *path_id, *rank, reason);
        }
        combined.record.losses.extend(plan.losses.iter().cloned());
    }
    for job in jobs {
        take(&mut names, job, merge_root, &shadowing, &mut combined)?;
    }
    let bevy = combined.manifest.is_some();
    if bevy {
        for dir in DIRECTORIES {
            std::fs::create_dir_all(merge_root.join(dir))?;
        }
    }
    let (resolution, mut commit) =
        names.finish(&BTreeMap::new(), &HashMap::new(), Unowned::Identical)?;
    let Some(manifest) = combined.manifest.take() else {
        // Without a `bevy` step there is no ledger to settle. What is left are the records of
        // the clips of `glb` steps.
        if !combined.record.losses.is_empty() {
            let text = serde_json::to_string_pretty(&combined.record.losses)
                .map_err(PipelineError::json)?;
            commit.put("losses.json", text.as_bytes())?;
        }
        commit.commit()?;
        return Ok(());
    };
    let mut manifest = final_manifest(&manifest, &resolution)?;
    tidy(&mut manifest);
    let text = serde_json::to_string_pretty(&manifest).map_err(PipelineError::json)?;
    commit.put("manifest.json", text.as_bytes())?;
    if let Some(text) = &combined.project_settings {
        commit.put(crate::project_settings::FILE_NAME, text.as_bytes())?;
    }

    let mut record = std::mem::take(&mut combined.record);
    for (output, objects) in std::mem::take(&mut record.written) {
        let into = record.written.entry(resolution.path(&output)).or_default();
        for (file, ids) in objects {
            into.entry(file).or_default().extend(ids);
        }
    }
    let mut inventory = std::mem::take(&mut combined.inventory);
    inventory.objects.sort();
    inventory.objects.dedup();
    inventory.files.sort();
    inventory.files.dedup();
    let input = Input {
        inventory,
        transform: &|file, object| combined.transforms.get(&(file.to_owned(), object)).copied(),
        // There is no earlier loss that a loaded object could settle.
        holds: &|_, _| false,
    };
    export_ledger::settle(
        &input,
        merge_root,
        Previous::default(),
        record,
        &manifest,
        resolution.assets,
        &mut commit,
    )?;
    commit.commit()?;
    let project = jobs
        .iter()
        .any(|j| matches!(&j.step.export, Export::Bevy(b) if b.project));
    if project && let Some(out) = merge_root.parent() {
        write_bevy_project_files(out, &manifest)?;
    }
    let mut warnings = std::mem::take(&mut combined.warnings);
    warnings.sort();
    warnings.dedup();
    write_validation(merge_root, warnings)?;
    Ok(())
}

/// Builds the output of `jobs`, which are in the order of the plan, in the empty directory
/// `merge`. `out` is where it will end up.
pub(super) fn assemble(
    merge: &Path,
    out: &Path,
    jobs: &[Finished<'_>],
    plans: &BTreeMap<usize, ClipPlan>,
) -> Result<()> {
    let mut roots: BTreeMap<String, Vec<&Finished<'_>>> = BTreeMap::new();
    for job in jobs {
        roots.entry(job.step.root()).or_default().push(job);
    }
    std::fs::create_dir_all(merge)?;
    for (root, jobs) in roots {
        assemble_root(&merge.join(&root), &out.join(&root), &jobs, plans)?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub struct Synced {
    /// Files of the output as published now.
    pub files: usize,
    pub written: usize,
    pub removed: usize,
    /// Stale files that have changed since they were published, so they are left.
    pub kept: Vec<String>,
}

/// Removes the directories above `path` that are empty now, up to `out`.
fn prune(out: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(at) = dir {
        if at == out || std::fs::remove_dir(at).is_err() {
            break;
        }
        dir = at.parent();
    }
}

/// The directories below `dir`, a part of `root`, as paths below `root` with a `/` at the end;
/// a directory before what is in it.
fn directories(root: &Path, dir: &Path, found: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && !entry.file_name().to_string_lossy().starts_with(".devx") {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap_or(&path);
            found.push(format!("{}/", relative.to_string_lossy().replace('\\', "/")));
            directories(root, &path, found)?;
        }
    }
    Ok(())
}

/// What is at `path` itself, a link not followed. `None` if there is nothing.
fn kind_at(path: &Path) -> std::io::Result<Option<FileType>> {
    match std::fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found.file_type())),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What stands where a directory has to be for `path`: the first of its parents below `out`,
/// which is canonical, that is there and is neither a directory nor a link to one inside `out`.
pub(super) fn blocked<'a>(out: &Path, path: &'a str) -> std::io::Result<Option<&'a str>> {
    for (end, _) in path.match_indices('/') {
        let at = out.join(&path[..end]);
        let Some(kind) = kind_at(&at)? else {
            break;
        };
        let leads_inside = || {
            at.canonicalize()
                .is_ok_and(|to| to.starts_with(out) && to.is_dir())
        };
        if !(kind.is_dir() || kind.is_symlink() && leads_inside()) {
            return Ok(Some(&path[..end]));
        }
    }
    Ok(None)
}

/// Makes `out` hold what `merge` holds, which `profile` made. Nothing changes if a file that
/// is not the pipeline's own is in the way.
pub(super) fn sync(
    merge: &Path,
    out: &Path,
    owned: &BTreeMap<String, BTreeSet<String>>,
    profile: &Path,
    log: &mut Log,
) -> Result<Synced> {
    let mut paths = Vec::new();
    let mut needed = Vec::new();
    if merge.is_dir() {
        walk(merge, merge, &mut paths)?;
        directories(merge, merge, &mut needed)?;
    }
    paths.sort();
    let mut synced = Synced::default();

    // First, since one of them may stand where a directory has to go.
    let mut stale = Vec::new();
    for (path, accepted) in owned {
        if merge.join(path).is_file() {
            continue;
        }
        let target = out.join(path);
        let Some(kind) = kind_at(&target)? else {
            continue;
        };
        if kind.is_file()
            && blocked(out, path)?.is_none()
            && accepted.contains(&file_digest(&target)?)
        {
            stale.push(path.clone());
        } else {
            synced.kept.push(path.clone());
        }
    }
    let going: HashSet<&str> = stale.iter().map(String::as_str).collect();

    let mut new = Files::new();
    let mut moves = Vec::new();
    let mut conflicts = BTreeSet::new();
    // All of them are looked at before anything changes.
    for directory in &needed {
        if let Some(at) = blocked(out, directory)?
            && !going.contains(at)
        {
            conflicts.insert(at.to_owned());
        }
    }
    for path in paths {
        if path.split('/').any(|p| p.starts_with(".devx")) {
            continue;
        }
        let sha = file_digest(&merge.join(&path))?;
        let target = out.join(&path);
        let ours = owned.get(&path);
        // What its parents are was looked at above. Behind a stale file, there is nothing here.
        if let Some(kind) = kind_at(&target)? {
            if !kind.is_file() {
                conflicts.insert(path);
                continue;
            }
            let found = file_digest(&target)?;
            if found == sha {
                // Someone else's file that happens to be the same does not become ours.
                if ours.is_some() {
                    new.insert(path, sha);
                }
                continue;
            }
            if !ours.is_some_and(|all| all.contains(&found)) {
                conflicts.insert(path);
                continue;
            }
        }
        new.insert(path.clone(), sha);
        moves.push(path);
    }
    if !conflicts.is_empty() {
        let shown: Vec<&str> = conflicts.iter().take(10).map(String::as_str).collect();
        return Err(PipelineError::Other(format!(
            "nothing was published: {} path(s) of {} are in the way and are not the pipeline's, \
             or were changed: {}",
            conflicts.len(),
            out.display(),
            shown.join(", ")
        )));
    }

    // What is about to be written or removed is recorded as ours first.
    let mut intent = new.clone();
    for path in &stale {
        if let Some(sha) = owned.get(path).and_then(|all| all.first()) {
            intent.insert(path.clone(), sha.clone());
        }
    }
    let profile = Some(profile.to_path_buf());
    log.append(&Event::Publishing {
        profile: profile.clone(),
        files: intent,
    })?;
    for path in &stale {
        let target = out.join(path);
        std::fs::remove_file(&target)?;
        prune(out, &target);
        synced.removed += 1;
    }
    for path in moves {
        let target = out.join(&path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(merge.join(&path), target)?;
        synced.written += 1;
    }
    // One export leaves the directory of a kind it found nothing of, so this does too.
    for directory in &needed {
        std::fs::create_dir_all(out.join(directory))?;
    }
    synced.files = new.len();
    log.append(&Event::Published {
        profile,
        files: new,
    })?;
    Ok(synced)
}
