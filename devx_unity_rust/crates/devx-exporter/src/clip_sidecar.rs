//! What the glTF of a clip cannot hold: its events, loop time and every curve that is not a
//! Transform curve, as JSON beside the models and, for a clip that no model holds, on its own.
//!
//! Each curve binding of a clip that has such a file ends up in a model, in the file, or in a
//! loss record of the stage [`STAGE`]. An export with a ledger settles the records with
//! [`ClipBook::finish`], one without it takes them from [`ClipBook::write_unlisted`].

use crate::hierarchy::sanitize_stem;
use crate::names::Names;
use crate::{ExportError, ExportResult};
use devx_codecs::animation::{MAX_SAMPLES, decode_animation_clip};
use devx_codecs::clip_resolve::ClipResolver;
use devx_codecs::gltf_scene::SceneClip;
use devx_plugin_api::AssetRef;
use devx_unity_io::{UnityWorkspaceData, losses, read_object};
use devx_unity_schema::{
    AnimationSidecar, DecodedAnimationClip, Loss, ObjectId, SCHEMA_VERSION, SidecarClip,
    TrackProperty, UnboundTrack, scene::ComponentData,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The loss stage of a part of a clip. Such a record does not say that the clip is missing.
pub(crate) const STAGE: &str = "curve";

/// The directory of the clips that no model holds.
const DIRECTORY: &str = "animations";

/// A resolved clip, and which Transform curves it has instead of their keys.
struct Clip {
    data: DecodedAnimationClip,
    tracks: Vec<UnboundTrack>,
}

/// The clips of one export run and where each of them went.
#[derive(Default)]
pub(crate) struct ClipBook {
    resolver: ClipResolver,
    clips: BTreeMap<AssetRef, Option<Clip>>,
    /// The clips of written models, with the Transform curves that none of those holds.
    models: BTreeMap<AssetRef, BTreeSet<UnboundTrack>>,
    /// Clips that a written UI panel plays.
    panels: BTreeSet<AssetRef>,
    /// Clips that a written runtime scene holds whole.
    scenes: BTreeSet<AssetRef>,
}

fn source(workspace: &UnityWorkspaceData, clip: AssetRef) -> Option<ObjectId> {
    let file = workspace.files.get(clip.file_index)?;
    Some(ObjectId::new(&file.virtual_path, clip.path_id))
}

fn document(clips: Vec<SidecarClip>) -> ExportResult<Vec<u8>> {
    serde_json::to_vec(&AnimationSidecar {
        schema_version: SCHEMA_VERSION,
        clips,
    })
    .map_err(|e| ExportError::Yaml(format!("animation sidecar serialize: {e}")))
}

impl ClipBook {
    fn clip(&mut self, workspace: &UnityWorkspaceData, at: AssetRef) -> Option<&Clip> {
        let resolver = &mut self.resolver;
        self.clips
            .entry(at)
            .or_insert_with(|| {
                let (loaded, info) = workspace.object_info(at.file_index, at.path_id)?;
                if info.type_id != 74 {
                    return None;
                }
                // A failure to read is recorded by `read_object`.
                let object = read_object(loaded, info).ok()?;
                let mut data = decode_animation_clip(&object)
                    .inspect_err(|e| {
                        let reason = format!("decode: {e}");
                        let file = &loaded.virtual_path;
                        losses::record(file, at.path_id, "AnimationClip", "animation", reason);
                    })
                    .ok()?;
                resolver.resolve(workspace, at.file_index, &mut data);
                let tracks = std::mem::take(&mut data.tracks);
                let tracks = tracks
                    .iter()
                    .map(|track| UnboundTrack {
                        path_hash: track.path_hash,
                        property: track.property,
                    })
                    .collect();
                Some(Clip { data, tracks })
            })
            .as_ref()
    }

    /// Writes the sidecar of a model with these animations to `path`, and says whether there
    /// was anything to write. Call [`Self::keep_model`] if the model is kept.
    pub(crate) fn write_model(
        &mut self,
        workspace: &UnityWorkspaceData,
        animations: &[SceneClip],
        path: &Path,
    ) -> ExportResult<bool> {
        let mut clips = Vec::with_capacity(animations.len());
        for animation in animations {
            let Some(source) = source(workspace, animation.clip) else {
                continue;
            };
            if let Some(clip) = self.clip(workspace, animation.clip) {
                clips.push(SidecarClip {
                    source,
                    unbound_tracks: animation.unbound_tracks.clone(),
                    clip: clip.data.clone(),
                });
            }
        }
        if clips.is_empty() {
            return Ok(false);
        }
        std::fs::write(path, document(clips)?)?;
        Ok(true)
    }

    /// [`Self::write_model`] for an export that keeps no ledger. Says whether `path` was
    /// written, and returns what of the clips is in neither the model nor that file.
    pub(crate) fn write_unlisted(
        &mut self,
        workspace: &UnityWorkspaceData,
        animations: &[SceneClip],
        path: &Path,
    ) -> ExportResult<(bool, Vec<Loss>)> {
        let recording = losses::LossScope::start();
        let written = self.write_model(workspace, animations, path)?;
        for animation in animations {
            let Some(source) = source(workspace, animation.clip) else {
                continue;
            };
            if let Some(clip) = self.clip(workspace, animation.clip) {
                let unbound = &animation.unbound_tracks;
                let unheld = clip.tracks.iter().filter(|t| unbound.contains(t)).count();
                record_losses(&source, clip, unheld, 0, true);
            }
        }
        Ok((written, recording.finish().losses.into_iter().collect()))
    }

    pub(crate) fn keep_model(&mut self, animations: &[SceneClip]) {
        for animation in animations {
            let unbound = animation.unbound_tracks.iter().cloned().collect();
            self.models
                .entry(animation.clip)
                .and_modify(|missing: &mut BTreeSet<UnboundTrack>| {
                    missing.retain(|track| animation.unbound_tracks.contains(track));
                })
                .or_insert(unbound);
        }
    }

    /// Names what the clips in the controllers of `components` point at, before the document
    /// that holds them is written.
    pub(crate) fn resolve_controllers<'a>(
        &mut self,
        workspace: &UnityWorkspaceData,
        components: impl Iterator<Item = &'a mut ComponentData>,
    ) {
        for controller in components.filter_map(|component| component.controller.as_mut()) {
            for (link, clip) in controller
                .graph
                .clip_links
                .iter()
                .zip(&mut controller.clips)
            {
                if let (Some(at), Some(clip)) = (link.asset_ref, clip) {
                    self.resolver.resolve(workspace, at.file_index, clip);
                }
            }
        }
    }

    pub(crate) fn keep_scene_clip(&mut self, clip: AssetRef) {
        self.scenes.insert(clip);
    }

    pub(crate) fn keep_panel_clip(&mut self, clip: AssetRef) {
        self.panels.insert(clip);
    }

    /// Writes the clips that no model holds and records what of each clip is in no file.
    ///
    /// Those are the clips of the primary files that a panel plays and, with `all`, every other
    /// one. `elsewhere` are clips that a model of another job takes.
    pub(crate) fn finish(
        mut self,
        workspace: &UnityWorkspaceData,
        names: &mut Names,
        all: bool,
        primary: impl Fn(usize) -> bool,
        elsewhere: &BTreeSet<AssetRef>,
    ) -> ExportResult<()> {
        let mut clips: BTreeSet<AssetRef> = self.models.keys().copied().collect();
        clips.extend(&self.panels);
        clips.extend(&self.scenes);
        if all {
            for (file_index, loaded) in workspace.files.iter().enumerate() {
                let animations = loaded.file.objects.iter().filter(|info| info.type_id == 74);
                clips.extend(animations.map(|info| AssetRef {
                    file_index,
                    path_id: info.path_id,
                }));
            }
            clips.retain(|c| {
                primary(c.file_index) || self.models.contains_key(c) || self.scenes.contains(c)
            });
        }
        for at in clips {
            let Some(source) = source(workspace, at) else {
                continue;
            };
            let missing = self.models.get(&at).cloned();
            let in_panel = self.panels.contains(&at);
            let in_scene = self.scenes.contains(&at);
            let Some(clip) = self.clip(workspace, at) else {
                continue;
            };
            let only_transforms = clip.data.curves.is_empty() && clip.data.events.is_empty();
            let alone = missing.is_none()
                && (all || in_panel)
                && primary(at.file_index)
                && (!only_transforms || clip.tracks.is_empty())
                && (!elsewhere.contains(&at) || clip.tracks.is_empty());
            if alone {
                let unbound_tracks = clip.tracks.clone();
                let bytes = document(vec![SidecarClip {
                    source: source.clone(),
                    unbound_tracks,
                    clip: clip.data.clone(),
                }])?;
                let owner = names.owner(&source.source_file, source.path_id, &clip.data.name);
                let stem = sanitize_stem(&clip.data.name);
                let output = names.add(DIRECTORY, &stem, "json", &bytes, owner)?;
                // With Transform curves left out, the file does not hold the clip.
                if clip.tracks.is_empty() {
                    losses::written(&output, &source.source_file, source.path_id);
                }
            }
            // Else the record that the whole clip is missing covers it.
            if missing.is_none() && !alone && !in_scene && !in_panel {
                continue;
            }
            // A panel plays rotations and scales in two dimensions, and no position of a
            // `Transform`.
            let flat = |t: &&UnboundTrack| in_panel && t.property != TrackProperty::Translation;
            let (unheld, flattened) = match &missing {
                _ if in_scene => (0, 0),
                Some(missing) => (
                    clip.tracks.iter().filter(|t| missing.contains(t)).count(),
                    0,
                ),
                None => {
                    let flattened = clip.tracks.iter().filter(flat).count();
                    (clip.tracks.len() - flattened, flattened)
                }
            };
            record_losses(&source, clip, unheld, flattened, missing.is_some());
        }
        Ok(())
    }
}

/// One record for each kind of part of `clip` that no file holds. `unheld` is the number of
/// its Transform curves that are in no file, `flattened` of those that only a panel holds.
fn record_losses(source: &ObjectId, clip: &Clip, unheld: usize, flattened: usize, in_model: bool) {
    let lose = |reason: String| {
        let (file, id) = (&source.source_file, source.path_id);
        losses::record(file, id, "AnimationClip", STAGE, reason);
    };
    let data = &clip.data;
    let total = clip.tracks.len();
    if unheld > 0 {
        let place = match in_model {
            true => "address no node of an exported model that plays the clip",
            false => "are in no exported model",
        };
        lose(format!(
            "filter: {unheld} of {total} transform curves {place}"
        ));
    }
    if flattened > 0 {
        lose(format!(
            "filter: of {flattened} of {total} transform curves a UI panel holds only the x and y scale and the z rotation"
        ));
    }
    let unresolved: Vec<_> = data.curves.iter().filter(|c| !c.is_resolved()).collect();
    if let Some(first) = unresolved.first() {
        let count = |unknown: fn(&devx_unity_schema::ClipCurve) -> bool| {
            unresolved.iter().filter(|c| unknown(c)).count()
        };
        lose(format!(
            "decode: {} of {} other curves are unresolved ({} without a node path, {} without a property name, {} without a script); the first is of {} with attribute {} on path hash {}",
            unresolved.len(),
            data.curves.len(),
            count(|c| c.path.is_none()),
            count(|c| c.property.is_none()),
            count(|c| c.class_id == 114 && c.script.as_ref().is_none_or(|s| s.name.is_none())),
            first.component,
            first.attribute,
            first.path_hash,
        ));
    }
    let mut dropped: BTreeMap<&str, usize> = BTreeMap::new();
    for reason in &data.dropped {
        *dropped.entry(reason).or_default() += 1;
    }
    for (reason, count) in dropped {
        lose(format!("decode: {count} curves are not read: {reason}"));
    }
    if data.truncated {
        lose(format!(
            "decode: the clip is longer than {MAX_SAMPLES} samples, so it is sampled to that many"
        ));
    }
    let objects = data.events.iter().filter_map(|e| e.object.as_ref());
    let objects = objects.chain(data.curves.iter().flat_map(|c| &c.objects));
    let unknown = objects
        .filter(|o| o.path_id != 0 && o.source_file.is_none())
        .count();
    if unknown > 0 {
        lose(format!(
            "decode: {unknown} referenced objects are in files that are not loaded or are missing"
        ));
    }
}
