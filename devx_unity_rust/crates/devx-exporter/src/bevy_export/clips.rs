//! Which animation clips each model takes, for an export that is done one bundle at a time.
//!
//! One export over all files gives the models of a gender one showcase list, picked among all
//! clips, and every other clip to the one model that fits it best. Neither can be decided from
//! one bundle. So each bundle is surveyed first, and the choice is made once from all surveys,
//! by the same rules.

use super::*;
use devx_unity_io::LoadedAssetFile;

/// The virtual path of the file of a clip, and its path id.
pub(crate) type ClipId = (String, i64);
/// The first of the roots of a model, by virtual path and path id.
pub(crate) type ModelId = (String, i64);

const GENDERS: [RoleClipGender; 3] = [
    RoleClipGender::Male,
    RoleClipGender::Female,
    RoleClipGender::Generic,
];

/// [`Showcase`], as it is kept in a job record.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Verdict {
    Dropped(String),
    Candidate {
        priority: u8,
        of_anim_bundle: bool,
        name: String,
    },
}

/// What the choice of one model for a clip looks at.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Loose {
    name: String,
    container_path: String,
    /// The path hash and path of each track with keys.
    tracks: Vec<(u32, Option<String>)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SurveyClip {
    clip: ClipId,
    /// By the order of `GENDERS`.
    showcase: [Option<Verdict>; 3],
    loose: Option<Result<Loose, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SurveyModel {
    /// Models are offered a clip in this order.
    order: (u8, u8, String),
    id: ModelId,
    gender: Option<RoleClipGender>,
    /// Absent if it draws nothing, and so can get no loose clip.
    targets: Option<ClipTargets>,
}

/// The models and clips of the primary files of one job.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct ClipSurvey {
    models: Vec<SurveyModel>,
    clips: Vec<SurveyClip>,
}

impl ClipSurvey {
    pub(crate) fn files(&self) -> impl Iterator<Item = &str> {
        self.clips.iter().map(|c| c.clip.0.as_str())
    }
}

fn model_id(workspace: &UnityWorkspaceData, group: &DiscoveredHierarchyGroup) -> Option<ModelId> {
    group
        .roots
        .iter()
        .filter_map(|root| {
            let file = workspace.files.get(root.file_index)?;
            Some((file.virtual_path.clone(), root.path_id))
        })
        .min()
}

fn verdicts(
    loaded: &LoadedAssetFile,
    info: &unity_asset_binary::asset::ObjectInfo,
    opts: &BevyExportOptions,
) -> [Option<Verdict>; 3] {
    if !takes_showcase_clips(opts) {
        return [None, None, None];
    }
    GENDERS.map(|gender| {
        Some(
            match showcase_of(loaded, info, &opts.anim_filters, gender)? {
                Showcase::Dropped(reason) => Verdict::Dropped(reason.to_owned()),
                Showcase::Candidate {
                    priority,
                    of_anim_bundle,
                    name,
                } => Verdict::Candidate {
                    priority,
                    of_anim_bundle,
                    name,
                },
            },
        )
    })
}

fn loose(
    loaded: &LoadedAssetFile,
    info: &unity_asset_binary::asset::ObjectInfo,
) -> Result<Loose, String> {
    let object = read_object(loaded, info).map_err(|e| format!("decode: {e}"))?;
    let decoded = decode_animation_clip(&object).map_err(|e| format!("decode: {e}"))?;
    let container_path = loaded
        .bundle_container_paths
        .get(&info.path_id)
        .map(|p| p.to_ascii_lowercase())
        .unwrap_or_default();
    Ok(Loose {
        name: decoded.name.to_ascii_lowercase(),
        container_path,
        tracks: decoded
            .tracks
            .into_iter()
            .filter(|track| !track.times.is_empty())
            .map(|track| (track.path_hash, track.path_name))
            .collect(),
    })
}

/// Looks at the primary files of `scope` as [`extract_assets`] will.
pub(crate) fn survey(
    workspace: &UnityWorkspaceData,
    opts: &BevyExportOptions,
    scope: &Scope,
) -> ClipSurvey {
    let (mut groups, _) = discover_groups(workspace, None, true);
    groups.retain(|g| {
        g.roots
            .first()
            .is_some_and(|r| scope.primary.contains(&r.file_index))
    });
    groups
        .sort_by_key(|g| group_priority_key(workspace, &g.source_bundle, &g.stem, &g.roots, opts));
    let has_non_internal_groups = scope.skip_internal
        || groups
            .iter()
            .any(|g| !g.source_bundle.to_ascii_lowercase().contains("bin/data/"));
    let glb_opts = base_glb_options(workspace, opts);

    let mut survey = ClipSurvey::default();
    for group in &groups {
        if group_skip_reason(workspace, group, has_non_internal_groups, opts).is_some() {
            continue;
        }
        let cat = classify_group(workspace, &group.source_bundle, &group.roots, opts);
        let cap = match cat {
            GlbCategory::Scene => opts.max_scenes,
            GlbCategory::Character => opts.max_characters,
            GlbCategory::Prop => opts.max_props,
        };
        let Some(id) = model_id(workspace, group).filter(|_| cap != Some(0)) else {
            continue;
        };
        let drawn = group.roots.iter().any(|root| {
            let objects = &workspace.files[root.file_index].file.objects;
            objects
                .iter()
                .any(|object| matches!(object.type_id, 33 | 137))
        });
        let targets = drawn
            .then(|| ClipTargets::of(workspace, &group.roots, &glb_opts).ok())
            .flatten()
            .filter(ClipTargets::draws);
        survey.models.push(SurveyModel {
            order: group_priority_key(
                workspace,
                &group.source_bundle,
                &group.stem,
                &group.roots,
                opts,
            ),
            id,
            gender: showcase_gender(workspace, group, &sanitize_stem(&group.stem), cat),
            targets,
        });
    }
    for (file_index, loaded) in workspace.files.iter().enumerate() {
        if !scope.primary.contains(&file_index) {
            continue;
        }
        for info in loaded.file.objects.iter().filter(|info| info.type_id == 74) {
            survey.clips.push(SurveyClip {
                clip: (loaded.virtual_path.clone(), info.path_id),
                showcase: verdicts(loaded, info, opts),
                loose: opts.all.then(|| loose(loaded, info)),
            });
        }
    }
    survey
}

/// The choice over all surveys.
#[derive(Debug, Default)]
pub(crate) struct ClipPlan {
    /// By the order of `GENDERS`.
    showcase: [Vec<ClipId>; 3],
    assigned: BTreeMap<ModelId, Vec<ClipId>>,
    /// The clips that a model of some job takes, from its showcase list or as assigned. A
    /// clip of a showcase list that no model of the gender binds is not one of them.
    taken: HashSet<ClipId>,
    /// Why a clip is missing if no job writes it: file, path id, rank and reason.
    pub hints: Vec<(String, i64, u8, String)>,
    pub losses: Vec<Loss>,
}

/// `surveys` are in the order of their files. Each comes with whether its models are exported
/// and its loose clips looked at; otherwise it only offers clips to the showcase lists.
pub(crate) fn plan(surveys: &[(&ClipSurvey, bool)]) -> ClipPlan {
    let mut plan = ClipPlan::default();
    let clips: Vec<(&SurveyClip, bool)> = surveys
        .iter()
        .flat_map(|(survey, own)| survey.clips.iter().map(|clip| (clip, *own)))
        .collect();

    let mut dropped_of_genders = Vec::new();
    for (gender, list) in plan.showcase.iter_mut().enumerate() {
        let mut by_tier = clips.clone();
        by_tier.sort_by_key(|(c, _)| showcase_tier(&c.clip.0.to_ascii_lowercase()));
        let mut candidates = Vec::new();
        let mut dropped = Vec::new();
        for (clip, _) in by_tier {
            match &clip.showcase[gender] {
                None => {}
                Some(Verdict::Dropped(reason)) => dropped.push((&clip.clip, reason.clone())),
                Some(Verdict::Candidate {
                    priority,
                    of_anim_bundle,
                    name,
                }) => candidates.push((*priority, *of_anim_bundle, name.clone(), &clip.clip)),
            }
        }
        let (picked, over) = rank_showcase(candidates, Vec::new());
        *list = picked.into_iter().cloned().collect();
        dropped.extend(
            over.into_iter()
                .map(|(clip, reason)| (clip, reason.to_owned())),
        );
        dropped_of_genders.push(dropped);
    }
    for (file, path_id) in plan.showcase.iter().flatten() {
        let hint = (
            file.clone(),
            *path_id,
            losses::HINT_PICK - 1,
            UNTAKEN_CLIP.to_owned(),
        );
        plan.hints.push(hint);
    }
    for ((file, path_id), reason) in dropped_of_genders.into_iter().flatten() {
        plan.hints
            .push((file.clone(), *path_id, losses::HINT_PICK, reason));
    }

    let mut models: Vec<&SurveyModel> = surveys
        .iter()
        .filter(|(_, own)| *own)
        .flat_map(|(survey, _)| &survey.models)
        .filter(|model| model.targets.is_some())
        .collect();
    models.sort_by(|a, b| a.order.cmp(&b.order));
    let listed: [HashSet<&ClipId>; 3] = plan.showcase.each_ref().map(|l| l.iter().collect());
    let mut loads = vec![0; models.len()];
    let mut assigned: BTreeMap<ModelId, Vec<ClipId>> = BTreeMap::new();
    for (clip, own) in &clips {
        let Some(loose) = clip.loose.as_ref().filter(|_| *own) else {
            continue;
        };
        let (file, path_id) = &clip.clip;
        let loose = match loose {
            Ok(loose) => loose,
            Err(reason) => {
                plan.losses.push(Loss {
                    source_file: file.clone(),
                    path_id: *path_id,
                    class: "AnimationClip".to_owned(),
                    stage: "animation".to_owned(),
                    reason: reason.clone(),
                });
                continue;
            }
        };
        let candidates = models.iter().enumerate().filter_map(|(index, model)| {
            let tracks = loose.tracks.iter().map(|t| (t.0, t.1.as_deref()));
            let bound = model.targets.as_ref()?.bound(tracks);
            Some((index, model.gender, bound, loads[index]))
        });
        let listed = |gender| {
            GENDERS
                .iter()
                .position(|g| *g == gender)
                .is_some_and(|at| listed[at].contains(&clip.clip))
        };
        match pick_model(candidates, &loose.name, &loose.container_path, listed) {
            Picked::Listed => {
                plan.taken.insert(clip.clip.clone());
            }
            Picked::Model(index) => {
                plan.taken.insert(clip.clip.clone());
                loads[index] += 1;
                assigned
                    .entry(models[index].id.clone())
                    .or_default()
                    .push(clip.clip.clone());
            }
            Picked::Unbound => {
                let reason = UNBOUND_CLIP.to_owned();
                plan.hints
                    .push((file.clone(), *path_id, losses::HINT_PICK - 2, reason));
            }
        }
    }
    plan.assigned = assigned;
    plan
}

/// The clips that the models of one job take.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct JobClips {
    /// The showcase lists of the genders that the job has models of, by the order of
    /// `GENDERS`.
    showcase: [Vec<ClipId>; 3],
    assigned: Vec<(ModelId, Vec<ClipId>)>,
    /// The clips of this job's files that a model of any job takes.
    #[serde(default)]
    elsewhere: Vec<ClipId>,
}

impl ClipPlan {
    /// The part of the plan for the models that `survey` saw.
    pub(crate) fn for_job(&self, survey: &ClipSurvey) -> JobClips {
        let mut clips = JobClips::default();
        clips.elsewhere = survey
            .clips
            .iter()
            .filter(|clip| self.taken.contains(&clip.clip))
            .map(|clip| clip.clip.clone())
            .collect();
        for model in &survey.models {
            if let Some(gender) = model.gender
                && let Some(at) = GENDERS.iter().position(|g| *g == gender)
            {
                clips.showcase[at].clone_from(&self.showcase[at]);
            }
            if let Some(assigned) = self.assigned.get(&model.id) {
                clips.assigned.push((model.id.clone(), assigned.clone()));
            }
        }
        clips
    }
}

/// Where each file of `workspace` is.
fn file_indices(workspace: &UnityWorkspaceData) -> HashMap<&str, usize> {
    workspace
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| (file.virtual_path.as_str(), index))
        .collect()
}

fn refs(indices: &HashMap<&str, usize>, clips: &[ClipId]) -> Vec<AssetRef> {
    clips
        .iter()
        .filter_map(|(file, path_id)| {
            Some(AssetRef {
                file_index: *indices.get(file.as_str())?,
                path_id: *path_id,
            })
        })
        .collect()
}

impl JobClips {
    /// The clips of this job's files that a model takes, in this job or another.
    pub(super) fn elsewhere(&self, workspace: &UnityWorkspaceData) -> BTreeSet<AssetRef> {
        let indices = file_indices(workspace);
        refs(&indices, &self.elsewhere).into_iter().collect()
    }

    /// The files that have to be loaded for the clips.
    pub(crate) fn files(&self) -> impl Iterator<Item = &str> {
        let assigned = self.assigned.iter().flat_map(|a| &a.1);
        self.showcase
            .iter()
            .flatten()
            .chain(assigned)
            .map(|clip| clip.0.as_str())
    }

    /// The male, female and generic showcase lists.
    pub(super) fn lists(
        &self,
        workspace: &UnityWorkspaceData,
    ) -> (Vec<AssetRef>, Vec<AssetRef>, Vec<AssetRef>) {
        let indices = file_indices(workspace);
        let [male, female, generic] = self.showcase.each_ref().map(|list| refs(&indices, list));
        (male, female, generic)
    }

    /// The loose clips by the index of the group that takes them.
    pub(super) fn assigned(
        &self,
        workspace: &UnityWorkspaceData,
        groups: &[DiscoveredHierarchyGroup],
    ) -> HashMap<usize, Vec<AssetRef>> {
        let indices = file_indices(workspace);
        let by_model: HashMap<&ModelId, &Vec<ClipId>> = self
            .assigned
            .iter()
            .map(|(id, clips)| (id, clips))
            .collect();
        groups
            .iter()
            .enumerate()
            .filter_map(|(index, group)| {
                let clips = by_model.get(&model_id(workspace, group)?)?;
                Some((index, refs(&indices, clips)))
            })
            .collect()
    }
}
