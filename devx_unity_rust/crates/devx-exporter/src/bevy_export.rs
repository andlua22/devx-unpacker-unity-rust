//! Standalone Bevy `0.20.1` zero-logic showcase & sandbox project generator.
//!
//! Exports real 3D scenes, rigged/textured characters, props, animations, audio clips,
//! TrueType/OpenType fonts, and UI sprites from loaded/deferred Unity bundles into a
//! ready-to-run Bevy `0.20.1` crate with `manifest.json` and multi-mode stage viewer.

use crate::clip_sidecar::ClipBook;
use crate::export_ledger::{self, Previous};
use crate::hierarchy::{
    DiscoveredHierarchyGroup, derive_bundle_stem, discover_groups, sanitize_stem,
    write_hierarchy_glb,
};
use crate::names::{Commit, Legacy, Names, Owner, Resolution, Unowned, recover, write_atomic};
use crate::runtime_scene::particles::ParticleExport;
use crate::{ExportError, ExportResult};
use devx_codecs::audio::decode_audio_clip;
use devx_codecs::animation::decode_animation_clip;
use devx_codecs::gltf_scene::{ClipTargets, GltfSceneOptions, SharedExternalTextureCache};
use devx_codecs::material_extras::ShaderRules;
use devx_codecs::text_font::decode_font;
use devx_codecs::texture::{TextureDecodeOptions, decode_sprite_cached, decode_texture2d, encode_png};
use devx_plugin_api::{AssetRef, DecodedImage};
use devx_unity_io::{
    UnityObject, UnityValue, UnityWorkspaceData, class_name_for, losses, read_object,
    shared_tpk_registry,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Configuration for generating a Bevy `0.20.1` zero-logic showcase project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BevyExportOptions {
    pub project_name: String,
    pub scene_filters: Vec<String>,
    pub character_filters: Vec<String>,
    pub prop_filters: Vec<String>,
    pub anim_filters: Vec<String>,
    pub audio_filters: Vec<String>,
    /// `None` means no limit, here and in the other `max_*` fields.
    pub max_scenes: Option<usize>,
    pub max_characters: Option<usize>,
    pub max_props: Option<usize>,
    pub max_audio: Option<usize>,
    pub max_fonts: Option<usize>,
    pub max_ui_sprites: Option<usize>,
    #[serde(default)]
    pub ui_sprite_filters: Vec<String>,
    /// When true, exports UI sprites under `ui/icons/<bundle_stem>/<sprite>.png` so
    /// multiple icon bundles never collide or get renamed on identical file stems.
    #[serde(default)]
    pub preserve_sprite_bundle_subdir: bool,
    pub ui_panel_filters: Vec<String>,
    pub max_ui_panels: Option<usize>,
    /// Nodes extracted per UI panel.
    #[serde(default = "default_max_ui_nodes")]
    pub max_ui_nodes: Option<usize>,
    pub max_texture_dim: Option<u32>,
    /// Takes nothing by name (`export-bevy --all`): every deferred bundle is loaded, and each
    /// animation clip that is not a showcase pick goes to the model it binds to best.
    #[serde(default)]
    pub all: bool,
    /// When true, updates `<out_dir>/assets` and merges `<out_dir>/assets/manifest.json`
    /// without overwriting custom `Cargo.toml` / `src/*.rs` game files.
    pub assets_only: bool,
    /// [`GltfSceneOptions::include_inactive`] for every model of the export.
    #[serde(default)]
    pub include_inactive: bool,
    /// The game's shader names. Without them every material gets the generic approximation.
    #[serde(default)]
    pub shader_rules: ShaderRules,
}

impl Default for BevyExportOptions {
    fn default() -> Self {
        Self {
            project_name: "bevy_zero_game".to_owned(),
            scene_filters: Vec::new(),
            character_filters: Vec::new(),
            prop_filters: Vec::new(),
            anim_filters: Vec::new(),
            audio_filters: Vec::new(),
            max_scenes: Some(6),
            max_characters: Some(8),
            max_props: Some(10),
            max_audio: Some(24),
            max_fonts: Some(4),
            max_ui_sprites: Some(32),
            ui_sprite_filters: Vec::new(),
            preserve_sprite_bundle_subdir: false,
            ui_panel_filters: Vec::new(),
            max_ui_panels: Some(6),
            max_ui_nodes: default_max_ui_nodes(),
            max_texture_dim: Some(1024),
            all: false,
            assets_only: false,
            include_inactive: false,
            shader_rules: ShaderRules::default(),
        }
    }
}

impl BevyExportOptions {
    /// Removes every count limit, the texture size limit and the picking by name
    /// (`export-bevy --all`).
    pub fn remove_limits(&mut self) {
        self.all = true;
        self.max_ui_nodes = None;
        self.max_scenes = None;
        self.max_characters = None;
        self.max_props = None;
        self.max_audio = None;
        self.max_fonts = None;
        self.max_ui_sprites = None;
        self.max_ui_panels = None;
        self.max_texture_dim = None;
    }
}

fn default_max_ui_nodes() -> Option<usize> {
    Some(crate::ui_canvas::DEFAULT_MAX_UI_NODES)
}

fn at_cap(len: usize, cap: Option<usize>) -> bool {
    cap.is_some_and(|cap| len >= cap)
}

fn cap_reason(option: &str, cap: Option<usize>) -> String {
    format!("cap: {option}={} reached", cap.unwrap_or_default())
}

pub(crate) mod clips;

pub use devx_unity_schema::{BevyExportManifest, BevyGlbEntry, BevyMediaEntry, BevyUiPanelEntry};
use devx_unity_schema::{Loss, ObjectId, SCHEMA_VERSION};

/// Summary report returned to the CLI or GUI caller after exporting a Bevy project.
#[derive(Debug, Clone)]
pub struct BevyExportReport {
    pub output_dir: PathBuf,
    pub manifest: BevyExportManifest,
    pub warnings: Vec<String>,
    /// What this run found but did not write, or wrote incompletely.
    pub losses: Vec<Loss>,
    /// Mesh, texture, clip, sprite, audio and font objects of the loaded files, by class.
    pub object_counts: BTreeMap<String, ObjectCount>,
    /// Hierarchy groups found in the loaded files. Each one is either an entry of
    /// `manifest` or a loss with stage `group`.
    pub discovered_groups: usize,
}

/// `discovered == written + lost`: a lost object is in no output file and has a loss record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ObjectCount {
    pub discovered: usize,
    pub written: usize,
    pub lost: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlbCategory {
    Scene,
    Character,
    Prop,
}

/// Generates a complete standalone Bevy `0.20.1` showcase project in `out_dir` from `workspace`.
///
/// When `workspace.deferred_bundles` is populated (e.g. an `.apk`), curated/filtered bundles are
/// automatically loaded alongside their transitive `.ab` dependencies before extraction.
pub fn export_bevy_project(
    workspace: &mut UnityWorkspaceData,
    out_dir: &Path,
    opts: &BevyExportOptions,
) -> ExportResult<BevyExportReport> {
    let assets_dir = out_dir.join("assets");
    // Before anything is read: the run before this one may have stopped half way.
    recover(&assets_dir)?;
    // What is there already decides the names. A full export replaces the manifest, so it
    // does without one that cannot be read.
    let mut existing = None;
    if assets_dir.join("manifest.json").is_file() {
        let bytes = std::fs::read(assets_dir.join("manifest.json"))?;
        match serde_json::from_slice::<BevyExportManifest>(&bytes) {
            Ok(manifest) => existing = Some(manifest),
            Err(e) if opts.assets_only => {
                return Err(ExportError::Yaml(format!("invalid existing manifest: {e}")));
            }
            Err(_) => {}
        }
    }
    let mut previous = if opts.assets_only {
        Previous::read(&assets_dir)?
    } else {
        Previous::read_names(&assets_dir)
    };
    let scope = losses::LossScope::start();
    let scenes_dir = assets_dir.join("scenes");
    let models_dir = assets_dir.join("models");
    let audio_dir = assets_dir.join("audio");
    let fonts_dir = assets_dir.join("fonts");
    let ui_dir = assets_dir.join("ui");
    let ui_panels_dir = assets_dir.join("ui_panels");

    for d in [
        &scenes_dir,
        &models_dir,
        &audio_dir,
        &fonts_dir,
        &ui_dir,
        &ui_panels_dir,
    ] {
        std::fs::create_dir_all(d)?;
    }
    let mut names = Names::new(&assets_dir, &workspace.root_path)?;
    let Extracted {
        manifest,
        mut warnings,
        discovered_groups,
        project_settings,
    } = extract_assets(workspace, &mut names, &assets_dir, opts, None)?;

    // Every file of the run now gets its name, in place of the token it was written under.
    // Nothing in the output changes before the commit.
    let (mut resolution, mut commit) = names.finish(
        previous.assets(),
        &legacy_owners(existing.as_ref(), &previous),
        Unowned::Similar,
    )?;
    let manifest = final_manifest(&manifest, &resolution)?;
    previous.follow_moves(&resolution.moved);

    // Write (or merge in `--assets-only` mode) `assets/manifest.json`.
    let manifest_path = assets_dir.join("manifest.json");
    let manifest_text = if opts.assets_only && manifest_path.is_file() {
        merge_manifest(&manifest_path, &manifest, &resolution)?
    } else {
        serde_json::to_string_pretty(&manifest)
            .map_err(|e| ExportError::Yaml(format!("manifest serialize: {e}")))?
    };
    commit.put("manifest.json", manifest_text.as_bytes())?;
    // An input without the managers leaves what an earlier run wrote.
    if let Some(settings) = &project_settings {
        let text = serde_json::to_vec_pretty(settings)
            .map_err(|e| ExportError::Yaml(format!("project settings serialize: {e}")))?;
        commit.put(crate::project_settings::FILE_NAME, &text)?;
    }
    follow_moves_in_documents(&mut commit, &mut resolution)?;

    for loss in &workspace.load_losses {
        losses::push(loss.clone());
    }
    // In `--assets-only` mode the manifest also names what earlier runs exported.
    let written_manifest = if opts.assets_only {
        serde_json::from_str(&manifest_text)
            .map_err(|e| ExportError::Yaml(format!("invalid merged manifest: {e}")))?
    } else {
        manifest.clone()
    };
    let mut record = scope.finish();
    for (output, objects) in std::mem::take(&mut record.written) {
        let into = record.written.entry(resolution.path(&output)).or_default();
        for (file, ids) in objects {
            into.entry(file).or_default().extend(ids);
        }
    }
    let input = export_ledger::Input {
        inventory: export_ledger::Inventory::of(workspace, |_| true),
        transform: &export_ledger::transforms_in(workspace),
        holds: &export_ledger::holds_in(workspace),
    };
    let settled = export_ledger::settle(
        &input,
        &assets_dir,
        previous,
        record,
        &written_manifest,
        resolution.assets,
        &mut commit,
    )?;
    commit.commit()?;
    // Bevy crate files, which follow from the manifest.
    if !opts.assets_only {
        write_bevy_project_files(out_dir, &manifest)?;
    }

    write_validation(&assets_dir, warnings.clone())?;
    Ok(BevyExportReport {
        output_dir: out_dir.to_path_buf(),
        manifest,
        warnings: std::mem::take(&mut warnings),
        losses: settled.losses,
        object_counts: settled.object_counts,
        discovered_groups,
    })
}

/// Writes `validation.json` for what is in `assets_dir`.
pub(crate) fn write_validation(assets_dir: &Path, warnings: Vec<String>) -> ExportResult<()> {
    let mut audit = devx_validation::audit(assets_dir).map_err(ExportError::Yaml)?;
    audit.export_warnings = warnings;
    write_atomic(&assets_dir.join("validation.json"), &serde_json::to_vec_pretty(&audit)
        .map_err(|e|ExportError::Yaml(e.to_string()))?)?;
    Ok(())
}

/// The files of a workspace that one pipeline job exports. The others are there to resolve
/// references.
#[derive(Debug, Default)]
pub(crate) struct Scope {
    /// Files whose objects the job exports and accounts for.
    pub primary: HashSet<usize>,
    /// Files loaded only for what the primary ones may take from them by name.
    pub context: HashSet<usize>,
    /// Another job has hierarchies that are not built into the player, so the built-in ones
    /// are skipped here, as a run over all files would.
    pub skip_internal: bool,
    /// The animation clips that the models take, as decided over the jobs of all bundles.
    /// Without it they are picked among the loaded files.
    pub clips: Option<clips::JobClips>,
}

fn in_scope(scope: Option<&Scope>, file_index: usize) -> bool {
    scope.is_none_or(|scope| scope.primary.contains(&file_index))
}

/// What a run has made, before any of it has its name.
pub(crate) struct Extracted {
    pub manifest: BevyExportManifest,
    pub warnings: Vec<String>,
    pub discovered_groups: usize,
    /// `project_settings.json`, when a loaded file holds the managers that it is made of.
    pub project_settings: Option<devx_unity_schema::settings::ProjectSettings>,
}

pub(crate) fn unity_version_of(workspace: &UnityWorkspaceData) -> String {
    workspace
        .files
        .iter()
        .map(|f| f.file.unity_version.clone())
        .find(|v| !v.is_empty() && !v.starts_with("0."))
        .unwrap_or_else(|| "2021.3.0f1".to_owned())
}

/// The options of a model, before what its category changes.
fn base_glb_options(workspace: &UnityWorkspaceData, opts: &BevyExportOptions) -> GltfSceneOptions {
    GltfSceneOptions {
        include_textures: true,
        include_materials: true,
        include_skinning: true,
        include_animations: true,
        fallback_unity_version: unity_version_of(workspace),
        max_texture_dim: opts.max_texture_dim,
        zero_root_transform: false,
        skip_secondary_lods: true,
        include_inactive: opts.include_inactive,
        shader_rules: opts.shader_rules.clone(),
        ..Default::default()
    }
}

/// Writes every asset of `workspace`, or of the primary files of `scope`, under the tokens of
/// `names`. A [`losses::LossScope`] has to be open around it.
pub(crate) fn extract_assets(
    workspace: &mut UnityWorkspaceData,
    names: &mut Names,
    assets_dir: &Path,
    opts: &BevyExportOptions,
    scope: Option<&Scope>,
) -> ExportResult<Extracted> {
    let scenes_dir = assets_dir.join("scenes");
    let mut warnings = Vec::new();
    let mut loaded_bundle_paths = HashSet::new();

    // 1. Select & load deferred bundles with transitive dependencies if any remain deferred.
    if !workspace.deferred_bundles.is_empty() && opts.all {
        if let Err(err) = workspace.load_deferred_bundles_with_deps(None) {
            warnings.push(format!("dependency load: {err}"));
            let file = workspace.root_path.to_string_lossy().into_owned();
            losses::record(&file, 0, "AssetBundle", "load", format!("decode: {err}"));
        }
    } else if !workspace.deferred_bundles.is_empty() {
        let scene_vpaths = if opts.max_scenes == Some(0) {
            Vec::new()
        } else {
            select_deferred_candidates(
                workspace,
                &opts.scene_filters,
                &[
                    "sceneprefab/building_mimafang",
                    "sceneprefab/a-34",
                    "sceneprefab/",
                    "scene/",
                    "map/",
                    "env/",
                ],
                opts.max_scenes.map_or(usize::MAX, |n| n.saturating_mul(2).max(4)),
            )
        };
        let char_vpaths = if opts.max_characters == Some(0) {
            Vec::new()
        } else {
            select_deferred_candidates(
                workspace,
                &opts.character_filters,
                &[
                    "role/man_clothes_chushijuese",
                    "role/man_trousers_chushijuese",
                    "role/man_glove_chushijuese",
                    "role/man_shoes_chushijuese",
                    "role/man_hair_chushijuese",
                    "role/woman_clothes_chushijuese",
                    "role/woman_trousers_chushijuese",
                    "role/woman_glove_chushijuese",
                    "role/woman_shoes_chushijuese",
                    "role/woman_hair_chushijuese",
                    "role/man_liantifu",
                    "role/monster_xlt",
                    "role/boss_gangkoushouling",
                    "role/woman_head",
                    "role/man_head",
                    "role/",
                    "partskinmesh/",
                ],
                opts.max_characters.map_or(usize::MAX, |n| n.saturating_mul(2).max(4)),
            )
        };
        let prop_vpaths = if opts.max_props == Some(0) {
            Vec::new()
        } else {
            select_deferred_candidates(
                workspace,
                &opts.prop_filters,
                &[
                    "model/wq_qbu97",
                    "model/ak47",
                    "model/baseballbat",
                    "model/wq_bishou",
                    "model/wq_",
                    "part/",
                    "model/",
                    "weapon/",
                    "prop/",
                ],
                opts.max_props.map_or(usize::MAX, |n| n.saturating_mul(2).max(4)),
            )
        };
        let anim_vpaths = if opts.max_characters != Some(0) || !opts.anim_filters.is_empty() {
            select_deferred_candidates(
                workspace,
                &opts.anim_filters,
                &["anim/", "role/animationbundle", "role/role.ab"],
                opts.max_characters.map_or(usize::MAX, |_| 8),
            )
        } else {
            Vec::new()
        };
        let audio_vpaths = if opts.max_audio == Some(0) {
            Vec::new()
        } else {
            select_deferred_candidates(
                workspace,
                &opts.audio_filters,
                &[
                    "wq_bq_1_gunshot",
                    "wq_ump9_1_gunshot",
                    "wq_m92_1_gunshot",
                    "wq_mg4_1_gunshot",
                    "wq_jiqiangpaotai_gunshot",
                    "gunattack_mutou",
                    "sheshi_cuihui_shitou",
                    "sheshi_tizi_fangxia",
                    "sheshi_chuwuxiang_kai",
                    "combat_banzhuan_body2",
                    "common_mensui",
                    "bag_yaoping",
                    "footsteps_move_caodi_02",
                    "monster_jiangshi1_gj",
                    "monster_jiangshi3_die",
                    "animal_yezhu_daiji",
                    "combat_dilei_baozha",
                    "bgm_wenmingchongqi",
                    "sound/",
                    "audio/",
                ],
                opts.max_audio.map_or(usize::MAX, |n| n.max(4)),
            )
        };
        let font_vpaths = if opts.max_fonts == Some(0) {
            Vec::new()
        } else {
            let limit = opts.max_fonts.map_or(usize::MAX, |n| n.min(4));
            select_deferred_candidates(workspace, &[], &["fonts/", "font/"], limit)
        };
        let ui_vpaths = if opts.max_ui_sprites == Some(0) {
            Vec::new()
        } else if !opts.ui_sprite_filters.is_empty() {
            select_deferred_candidates(
                workspace,
                &opts.ui_sprite_filters,
                &[],
                opts.max_ui_sprites.map_or(usize::MAX, |n| n.max(64)),
            )
        } else {
            select_deferred_candidates(
                workspace,
                &[],
                &["icon/", "uiatlas/", "ui/"],
                opts.max_ui_sprites.map_or(usize::MAX, |_| 3),
            )
        };
        let ui_panel_vpaths = select_deferred_ui_panel_candidates(
            workspace,
            &opts.ui_panel_filters,
            opts.max_ui_panels.unwrap_or(usize::MAX),
        );

        let all_picks = scene_vpaths
            .into_iter()
            .chain(char_vpaths)
            .chain(prop_vpaths)
            .chain(anim_vpaths)
            .chain(audio_vpaths)
            .chain(font_vpaths)
            .chain(ui_vpaths)
            .chain(ui_panel_vpaths);

        for vpath in all_picks {
            if !loaded_bundle_paths.insert(vpath.clone()) {
                continue;
            }
            if let Err(err) = workspace.load_deferred_bundles_with_deps(Some(&vpath)) {
                warnings.push(format!("dependency load `{vpath}`: {err}"));
                losses::record(&vpath, 0, "AssetBundle", "load", format!("decode: {err}"));
            }
        }
        for bundle in workspace.deferred_bundles.iter().filter(|b| !b.loaded) {
            if !workspace.load_losses.iter().any(|l| l.source_file == bundle.virtual_path) {
                let reason = "filter: not selected for loading by the name patterns, filters or limits";
                losses::record(&bundle.virtual_path, 0, "AssetBundle", "load", reason);
            }
        }
    }

    let unity_version = unity_version_of(workspace);

    let scene_tex_dir = scenes_dir.join("textures");
    std::fs::create_dir_all(&scene_tex_dir)?;
    let shared_scene_tex_cache: SharedExternalTextureCache = Arc::new(Mutex::new(HashMap::new()));

    let base_glb_opts = base_glb_options(workspace, opts);

    let planned = scope.and_then(|scope| scope.clips.as_ref());
    let (male_clips, female_clips, generic_clips) =
        if let Some(planned) = planned {
            planned.lists(workspace)
        } else if takes_showcase_clips(opts) {
            let collect = |gender| collect_role_animation_clips(workspace, &opts.anim_filters, gender);
            let (male, male_dropped) = collect(RoleClipGender::Male);
            let (female, female_dropped) = collect(RoleClipGender::Female);
            let (generic, generic_dropped) = collect(RoleClipGender::Generic);
            // A clip that one list keeps is reported as picked, whatever the others say.
            for &clip in male.iter().chain(&female).chain(&generic) {
                hint(workspace, clip, losses::HINT_PICK - 1, UNTAKEN_CLIP);
            }
            for (clip, reason) in male_dropped.into_iter().chain(female_dropped).chain(generic_dropped) {
                hint(workspace, clip, losses::HINT_PICK, reason);
            }
            (male, female, generic)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
    let (mut groups, mut runtime_groups) = discover_groups(workspace, None, true);
    for list in [&mut groups, &mut runtime_groups] {
        list.retain(|g| g.roots.first().is_some_and(|r| in_scope(scope, r.file_index)));
    }
    let discovered_groups = groups.len() + runtime_groups.len();
    groups.sort_by_key(|g| group_priority_key(workspace, &g.source_bundle, &g.stem, &g.roots, opts));
    let has_non_internal_groups = scope.is_some_and(|scope| scope.skip_internal)
        || groups
            .iter()
            .any(|g| !g.source_bundle.to_ascii_lowercase().contains("bin/data/"));

    let mut manifest = BevyExportManifest {
        schema_version: SCHEMA_VERSION,
        project_name: sanitize_package_name(&opts.project_name),
        unity_version,
        ..Default::default()
    };

    // Give scene AudioSources stable references to clips selected by this export.
    export_audio_assets(
        workspace,
        names,
        opts.max_audio,
        &opts.audio_filters,
        &mut manifest,
        &mut warnings,
    );

    let assigned_clips = if let Some(planned) = planned {
        planned.assigned(workspace, &groups)
    } else if opts.all {
        assign_leftover_clips(
            workspace,
            &groups,
            has_non_internal_groups,
            [&male_clips, &female_clips, &generic_clips],
            opts,
            &base_glb_opts,
            scope,
        )
    } else {
        HashMap::new()
    };

    let mut book = ClipBook::default();
    let mut particles = ParticleExport::default();
    for (group_index, group) in groups.into_iter().enumerate() {
        if let Some(reason) = group_skip_reason(workspace, &group, has_non_internal_groups, opts) {
            lose_group(workspace, &group, reason);
            continue;
        }
        let cat = classify_group(workspace, &group.source_bundle, &group.roots, opts);
        let (subdir, cur_len, cap, cap_name) = match cat {
            GlbCategory::Scene => {
                ("scenes", manifest.scenes.len(), opts.max_scenes, "max_scenes")
            }
            GlbCategory::Character => (
                "models",
                manifest.characters.len(),
                opts.max_characters,
                "max_characters",
            ),
            GlbCategory::Prop => ("models", manifest.props.len(), opts.max_props, "max_props"),
        };
        if at_cap(cur_len, cap) {
            lose_group(workspace, &group, cap_reason(cap_name, cap));
            continue;
        }

        let stem = sanitize_stem(&group.stem);

        let mut extra_for_group: Vec<AssetRef> = match showcase_gender(workspace, &group, &stem, cat) {
            Some(RoleClipGender::Female) => female_clips.clone(),
            Some(RoleClipGender::Male) => male_clips.clone(),
            Some(RoleClipGender::Generic) => generic_clips.clone(),
            None => Vec::new(),
        };
        if let Some(clips) = assigned_clips.get(&group_index) {
            extra_for_group.extend(clips);
        }
        let glb_opts = if cat == GlbCategory::Scene {
            GltfSceneOptions {
                zero_root_transform: false,
                external_texture_dir: Some(scene_tex_dir.clone()),
                max_control_texture_dim: opts.max_texture_dim.map(|_| 512),
                shared_texture_cache: Some(shared_scene_tex_cache.clone()),
                ..base_glb_opts.clone()
            }
        } else {
            GltfSceneOptions {
                zero_root_transform: cat != GlbCategory::Scene,
                ..base_glb_opts.clone()
            }
        };
        let token = names.stage(subdir, "glb");
        match write_hierarchy_glb(
            workspace,
            &group.roots,
            &extra_for_group,
            &token.file,
            &glb_opts,
        ) {
            Ok(rep) => {
                if rep.summary.mesh_count == 0 {
                    runtime_groups.push(group);
                    continue;
                }
                let (mut scene, collision_objects) = crate::runtime_scene::extract(
                    workspace,
                    &group.roots,
                    &token.stem,
                    &token.path,
                    &rep.summary,
                    &manifest.audio,
                );
                let components = scene.objects.iter_mut().flat_map(|o| &mut o.components);
                book.resolve_controllers(workspace, components);
                let mut used = particles.collect(
                    workspace,
                    names,
                    opts.max_texture_dim,
                    scene.objects.iter().flat_map(|o| &o.components),
                );
                scene.particle_assets =
                    Some(std::mem::take(&mut used.assets)).filter(|assets| !assets.is_empty());
                let mut settings = crate::runtime_scene::settings::collect(
                    workspace,
                    names,
                    &mut particles,
                    opts.max_texture_dim,
                    &group.roots,
                );
                scene.scene_settings = std::mem::take(&mut settings.settings);
                let clips_file = names.companion(&token, "clips.json");
                let has_clips = book.write_model(workspace, &rep.summary.clips, &clips_file)?;
                book.keep_model(&rep.summary.clips);
                warnings.extend(scene.warnings.iter().cloned());
                let hierarchy = if scene.objects.is_empty() {
                    None
                } else {
                    let path = format!("{subdir}/{}.unity.json", token.stem);
                    std::fs::write(names.companion(&token, "unity.json"), serde_json::to_vec(&scene)
                        .map_err(|e| ExportError::Yaml(format!("scene serialize: {e}")))?)?;
                    mark_scene_clips(workspace, &path, &scene, &mut book);
                    for &object in &collision_objects {
                        mark_written(workspace, &path, object);
                    }
                    used.mark(workspace, &path);
                    settings.mark(workspace, &path);
                    Some(path)
                };
                if let Some(owner) = root_owner(names, workspace, &group.roots, &stem) {
                    let companions: Vec<&str> = [
                        (hierarchy.is_some(), "unity.json"),
                        (has_clips, "clips.json"),
                    ]
                    .into_iter()
                    .filter_map(|(written, ext)| written.then_some(ext))
                    .collect();
                    names.claim(&token, &stem, owner, &companions);
                }
                let glb_path = token.path.clone();
                for &object in rep.summary.written.iter().chain(&group.roots) {
                    mark_written(workspace, &glb_path, object);
                }
                let entry = BevyGlbEntry {
                    sources: group.roots.iter().map(|r| ObjectId::new(&workspace.files[r.file_index].virtual_path, r.path_id)).collect(),
                    hierarchy,
                    name: token.stem.clone(),
                    asset_path: token.path.clone(),
                    source_bundle: group.source_bundle,
                    node_count: rep.summary.node_count,
                    mesh_count: rep.summary.mesh_count,
                    material_count: rep.summary.material_count,
                    texture_count: rep.summary.texture_count,
                    skin_count: rep.summary.skin_count,
                    animation_count: rep.summary.animation_count,
                    triangle_count: rep.summary.triangle_count,
                    animation_names: rep.summary.animation_names,
                };
                match cat {
                    GlbCategory::Scene => manifest.scenes.push(entry),
                    GlbCategory::Character => manifest.characters.push(entry),
                    GlbCategory::Prop => manifest.props.push(entry),
                }
            }
            Err(err) => {
                warnings.push(format!("glb `{stem}`: {err}"));
                if let Some(root) = group.roots.first() {
                    let file = &workspace.files[root.file_index].virtual_path;
                    let reason = format!("decode: GLB export failed: {err}");
                    losses::record(file, root.path_id, "HierarchyGroup", "glb", reason);
                }
                runtime_groups.push(group);
            }
        }
    }

    // Preserve non-visual scenes without taking slots away from the existing GLB viewer.
    // A clip that is still unwritten was meant for a model that did not take it.
    for &clip in assigned_clips.values().flatten() {
        let reason = "filter: the model that it binds best was not written with it";
        hint(workspace, clip, losses::HINT_PICK - 1, reason);
    }

    for group in runtime_groups {
        if is_excluded_ui_or_meta_group(workspace, &group.source_bundle, &group.stem, &group.roots, opts) {
            lose_group(workspace, &group, "filter: UI or meta bundle");
            continue;
        }
        if !opts.scene_filters.is_empty()
            && !matches_any_filter(&group.source_bundle, &opts.scene_filters)
            && !matches_any_filter(&group.stem, &opts.scene_filters)
        {
            lose_group(workspace, &group, "filter: no --scene filter matches");
            continue;
        }
        if at_cap(manifest.scenes.len() + manifest.runtime_scenes.len(), opts.max_scenes) {
            lose_group(workspace, &group, cap_reason("max_scenes", opts.max_scenes));
            continue;
        }
        let stem = sanitize_stem(&group.stem);
        let token = names.stage("runtime", "unity.json");
        let (mut scene, collision_objects) = crate::runtime_scene::extract(
            workspace, &group.roots, &token.stem, "", &Default::default(), &manifest.audio,
        );
        let components = scene.objects.iter_mut().flat_map(|o| &mut o.components);
        book.resolve_controllers(workspace, components);
        warnings.extend(scene.warnings.iter().cloned());
        if scene.objects.is_empty() {
            lose_group(workspace, &group, "decode: no GameObject resolved, so nothing was written");
            continue;
        }
        let mut used = particles.collect(
            workspace,
            names,
            opts.max_texture_dim,
            scene.objects.iter().flat_map(|o| &o.components),
        );
        scene.particle_assets =
            Some(std::mem::take(&mut used.assets)).filter(|assets| !assets.is_empty());
        let mut settings = crate::runtime_scene::settings::collect(
            workspace,
            names,
            &mut particles,
            opts.max_texture_dim,
            &group.roots,
        );
        scene.scene_settings = std::mem::take(&mut settings.settings);
        let path = token.path.clone();
        std::fs::write(&token.file, serde_json::to_vec(&scene)
            .map_err(|e| ExportError::Yaml(format!("scene serialize: {e}")))?)?;
        if let Some(owner) = root_owner(names, workspace, &group.roots, &stem) {
            names.claim(&token, &stem, owner, &[]);
        }
        mark_scene_clips(workspace, &path, &scene, &mut book);
        for &object in &collision_objects {
            mark_written(workspace, &path, object);
        }
        used.mark(workspace, &path);
        settings.mark(workspace, &path);
        for &root in &group.roots {
            mark_written(workspace, &path, root);
        }
        manifest.runtime_scenes.push(BevyMediaEntry {
            name: token.stem.clone(),
            asset_path: path,
            kind: "unity.json".into(),
            sources: scene.objects.into_iter().filter(|o| o.parent.is_none()).map(|o| o.id).collect(),
        });
    }

    // 4. Extract fonts (`class_id == 128`).
    export_font_assets(workspace, names, opts.max_fonts, &mut manifest, &mut warnings);

    // 5. Extract UI sprites (`class_id == 213` -> PNG, fallback `Texture2D` from UI bundles).
    export_ui_sprite_assets(
        workspace,
        names,
        opts,
        scope,
        &mut manifest,
        &mut warnings,
    );

    // 6. Extract Unity uGUI panel layouts (`assets/ui_panels/*.json` + referenced sprites).
    export_ui_panel_assets(
        workspace,
        names,
        opts,
        scope,
        &mut manifest,
        &mut warnings,
        &mut book,
        &mut particles,
    );

    // 7. Clips that no model holds, and what of each clip is in no file.
    let elsewhere = planned.map(|p| p.elsewhere(workspace)).unwrap_or_default();
    let primary = |file_index| in_scope(scope, file_index);
    book.finish(workspace, names, opts.all, primary, &elsewhere)?;

    Ok(Extracted {
        manifest,
        warnings,
        discovered_groups,
        project_settings: crate::project_settings::extract(workspace),
    })
}

/// The object that stands for a hierarchy group, whatever order its files were loaded in.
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

/// What is known about files that are on disk but that no record owns.
fn legacy_owners(
    existing: Option<&BevyExportManifest>,
    previous: &Previous,
) -> HashMap<String, Legacy> {
    let mut owners: HashMap<String, Legacy> = HashMap::new();
    for (path, objects) in previous.outputs() {
        let known = &mut owners.entry(path.clone()).or_default().objects;
        for (file, ids) in objects {
            known.extend(ids.iter().map(|&id| ObjectId::new(file, id)));
        }
    }
    let Some(manifest) = existing else {
        return owners;
    };
    let models = [
        &manifest.scenes,
        &manifest.characters,
        &manifest.props,
        &manifest.build_parts,
        &manifest.world_props,
    ];
    for entry in models.into_iter().flatten() {
        let known = owners.entry(entry.asset_path.clone()).or_default();
        known.objects.extend(entry.sources.iter().cloned());
        known.source_bundle = Some(entry.source_bundle.clone());
    }
    for entry in &manifest.ui_panels {
        let known = owners.entry(entry.asset_path.clone()).or_default();
        known.objects.extend(entry.sources.iter().cloned());
        known.source_bundle = Some(entry.source_bundle.clone());
    }
    let media = [
        &manifest.runtime_scenes,
        &manifest.audio,
        &manifest.fonts,
        &manifest.ui_sprites,
    ];
    for entry in media.into_iter().flatten() {
        let known = owners.entry(entry.asset_path.clone()).or_default();
        known.objects.extend(entry.sources.iter().cloned());
    }
    owners
}

/// The manifest of this run with its final names.
pub(crate) fn final_manifest(
    manifest: &BevyExportManifest,
    resolution: &Resolution,
) -> ExportResult<BevyExportManifest> {
    let invalid = |e: serde_json::Error| ExportError::Yaml(format!("manifest serialize: {e}"));
    let text = serde_json::to_string(manifest).map_err(invalid)?;
    let mut named: BevyExportManifest =
        serde_json::from_str(&resolution.rewrite(&text)).map_err(invalid)?;
    // A file that several objects share names all of them, whichever this run loaded.
    for entry in &mut named.ui_sprites {
        if let Some(asset) = resolution.assets.get(&entry.asset_path)
            && asset.owners.len() > 1
        {
            entry.sources = asset.owners.iter().map(Owner::id).collect();
            entry.sources.dedup();
            if let Some(owner) = asset.owners.first()
                && !owner.label.is_empty()
            {
                entry.name.clone_from(&owner.label);
            }
        }
    }
    Ok(named)
}

/// Points the documents of earlier runs at the files that this run moves.
fn follow_moves_in_documents(commit: &mut Commit, resolution: &mut Resolution) -> ExportResult<()> {
    if resolution.moved.is_empty() {
        return Ok(());
    }
    for dir in ["scenes", "models", "runtime", "ui_panels"] {
        for path in commit.files(dir)? {
            // The documents of this run already have the final names.
            if !path.ends_with(".json") || resolution.written.contains(&path) {
                continue;
            }
            let text = String::from_utf8(commit.read(&path)?)
                .map_err(|e| ExportError::Yaml(format!("{path} is not UTF-8: {e}")))?;
            let mut changed = resolution.follow_moves(&text);
            // A sidecar or runtime scene repeats its own name.
            if let Some((old, _)) = resolution.moved.iter().find(|(_, new)| **new == path)
                && let (Some(old), Some(new)) = (file_stem(old), file_stem(&path))
            {
                let field = |stem: &str| format!("\"name\":\"{stem}\"");
                changed = changed.replacen(&field(&old), &field(&new), 1);
            }
            if changed != text {
                resolution.rewritten(&path, text.as_bytes(), changed.as_bytes());
                commit.put(&path, changed.as_bytes())?;
            }
        }
    }
    Ok(())
}

/// The name of a file without any of its extensions.
fn file_stem(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    Some(name.split('.').next()?.to_owned())
}

/// Records that no export entry exists for a whole hierarchy group.
fn lose_group(
    workspace: &UnityWorkspaceData,
    group: &DiscoveredHierarchyGroup,
    reason: impl Into<String>,
) {
    let reason = reason.into();
    if let Some(root) = group.roots.first() {
        let file = &workspace.files[root.file_index].virtual_path;
        losses::record(file, root.path_id, "HierarchyGroup", "group", reason.clone());
    }
    // What the files of the group hold is left out with it, unless something else takes it.
    let roots: BTreeSet<usize> = group.roots.iter().map(|root| root.file_index).collect();
    let bundles: HashSet<&str> = roots
        .iter()
        .filter_map(|&index| workspace.files[index].container_name.as_deref())
        .collect();
    for (index, loaded) in workspace.files.iter().enumerate() {
        let sibling = loaded.container_name.as_deref().is_some_and(|name| bundles.contains(name));
        if !sibling && !roots.contains(&index) {
            continue;
        }
        for info in loaded.file.objects.iter().filter(|info| export_ledger::is_swept(info.type_id)) {
            losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_GROUP, &reason);
        }
    }
}

fn is_excluded_deferred_bundle(virtual_path_low: &str) -> bool {
    virtual_path_low.contains("scenetexture/")
        || (virtual_path_low.contains("animationbundle")
            && !virtual_path_low.contains("role/animationbundle"))
        || virtual_path_low.contains("panel")
        || virtual_path_low.contains("localization")
        || virtual_path_low.contains("/lua")
        || virtual_path_low.contains("/shader")
}

fn select_deferred_ui_panel_candidates(
    workspace: &UnityWorkspaceData,
    user_filters: &[String],
    limit: usize,
) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut picked = Vec::new();
    let mut seen = HashSet::new();

    if !user_filters.is_empty() {
        // Group sorted matches per filter so an earlier broad filter never starves later ones,
        // excluding atlas/texture helper bundles (auto-pulled via `load_deferred_bundles_with_deps`).
        let mut per_filter_queues: Vec<Vec<String>> = Vec::with_capacity(user_filters.len());
        for pat in user_filters {
            let p = pat.trim().to_ascii_lowercase();
            if p.is_empty() {
                continue;
            }
            let mut matches: Vec<_> = workspace
                .deferred_bundles
                .iter()
                .filter(|b| {
                    let low = b.virtual_path.to_ascii_lowercase();
                    let is_helper_asset = low.contains("uiatlas")
                        || low.contains("/texture/")
                        || low.contains("/icon/");
                    matches_filter_pattern(&low, &p) && !is_helper_asset && b.compressed_size > 1024
                })
                .collect();
            matches.sort_by(|a, b| {
                let a_low = a.virtual_path.to_ascii_lowercase();
                let b_low = b.virtual_path.to_ascii_lowercase();
                let a_stem = Path::new(&a_low)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                let b_stem = Path::new(&b_low)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                let a_exact = a_stem == p;
                let b_exact = b_stem == p;
                let a_ui = a_low.contains("panel") || a_low.contains("ui/");
                let b_ui = b_low.contains("panel") || b_low.contains("ui/");
                b_exact
                    .cmp(&a_exact)
                    .then_with(|| b_ui.cmp(&a_ui))
                    .then_with(|| a.virtual_path.len().cmp(&b.virtual_path.len()))
            });
            per_filter_queues.push(
                matches
                    .into_iter()
                    .map(|m| m.virtual_path.clone())
                    .collect(),
            );
        }

        let max_len = per_filter_queues.iter().map(Vec::len).max().unwrap_or(0);
        for round in 0..max_len {
            for queue in &per_filter_queues {
                if let Some(vp) = queue.get(round)
                    && seen.insert(vp.clone())
                {
                    picked.push(vp.clone());
                    if picked.len() >= limit {
                        return picked;
                    }
                }
            }
        }
        return picked;
    }

    let mut candidates: Vec<_> = workspace
        .deferred_bundles
        .iter()
        .filter(|b| {
            let low = b.virtual_path.to_ascii_lowercase();
            let is_ui_panel = low.starts_with("ui/")
                || low.contains("/ui/")
                || (low.contains("panel")
                    && !low.contains("uiatlas")
                    && !low.contains("icon")
                    && !low.contains("texture"));
            is_ui_panel && b.compressed_size > 4096 && !low.contains("localization")
        })
        .collect();
    candidates.sort_by(|a, b| {
        let alow = a.virtual_path.to_ascii_lowercase();
        let blow = b.virtual_path.to_ascii_lowercase();
        let a_pri = alow.contains("loading")
            || alow.contains("setting")
            || alow.contains("login")
            || alow.contains("main");
        let b_pri = blow.contains("loading")
            || blow.contains("setting")
            || blow.contains("login")
            || blow.contains("main");
        b_pri
            .cmp(&a_pri)
            .then_with(|| (a.compressed_size > 20_000).cmp(&(b.compressed_size > 20_000)).reverse())
            .then_with(|| a.virtual_path.len().cmp(&b.virtual_path.len()))
    });
    for c in candidates {
        if seen.insert(c.virtual_path.clone()) {
            picked.push(c.virtual_path.clone());
            if picked.len() >= limit {
                break;
            }
        }
    }
    picked
}

fn select_deferred_candidates(
    workspace: &UnityWorkspaceData,
    user_filters: &[String],
    default_patterns: &[&str],
    limit: usize,
) -> Vec<String> {
    let mut picked = Vec::new();
    let mut seen = HashSet::new();

    if !user_filters.is_empty() {
        // Round-robin sorted matches per filter so an earlier broad filter never starves later ones.
        let mut queues: Vec<Vec<String>> = Vec::with_capacity(user_filters.len());
        for pat in user_filters {
            let trimmed = pat.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut matches: Vec<_> = workspace
                .deferred_bundles
                .iter()
                .filter(|b| matches_filter_pattern(&b.virtual_path.to_ascii_lowercase(), trimmed))
                .collect();
            matches.sort_by_key(|a| {
                let is_tex_shard = a.virtual_path.to_ascii_lowercase().contains("scenetexture/");
                (is_tex_shard, std::cmp::Reverse(a.compressed_size))
            });
            queues.push(matches.into_iter().map(|m| m.virtual_path.clone()).collect());
        }
        let max_len = queues.iter().map(Vec::len).max().unwrap_or(0);
        for round in 0..max_len {
            for q in &queues {
                if let Some(vp) = q.get(round)
                    && seen.insert(vp.clone())
                {
                    picked.push(vp.clone());
                    if picked.len() >= limit {
                        return picked;
                    }
                }
            }
        }
        return picked;
    }

    for pat in default_patterns {
        let mut matches: Vec<_> = workspace
            .deferred_bundles
            .iter()
            .filter(|b| {
                let low = b.virtual_path.to_ascii_lowercase();
                low.contains(pat) && b.compressed_size > 2048 && !is_excluded_deferred_bundle(&low)
            })
            .collect();
        matches.sort_by(|a, b| {
            // Prefer moderately sized realistic bundles without stalling on giant archives first,
            // while preferring non-trivial (>10 KB) bundles over stubs.
            let a_big = a.compressed_size > 10_000;
            let b_big = b.compressed_size > 10_000;
            b_big
                .cmp(&a_big)
                .then_with(|| a.virtual_path.len().cmp(&b.virtual_path.len()))
        });
        for m in matches {
            if seen.insert(m.virtual_path.clone()) {
                picked.push(m.virtual_path.clone());
                if picked.len() >= limit {
                    return picked;
                }
            }
        }
    }

    picked
}

fn matches_filter_pattern(haystack_low: &str, pattern: &str) -> bool {
    pattern
        .split('|')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .any(|alt| haystack_low.contains(&alt))
}

fn matches_any_filter(haystack: &str, filters: &[String]) -> bool {
    let low = haystack.to_ascii_lowercase();
    filters
        .iter()
        .any(|f| !f.trim().is_empty() && matches_filter_pattern(&low, f))
}

fn is_ui_button_clip_name(name_low: &str) -> bool {
    matches!(
        name_low,
        "normal" | "highlighted" | "pressed" | "selected" | "disabled" | "show" | "hide" | "open" | "close"
    ) || name_low.contains("highlighted")
        || name_low.contains("pressed")
        || name_low.contains("disabled")
        || name_low.contains("selected")
        || name_low.contains("laddertask")
        || name_low.contains("panel")
        || name_low.contains("button")
        || name_low.contains("btn_")
        || name_low.contains("_btn")
        || name_low.contains("ui_")
        || name_low.contains("_ui")
        || name_low.contains("popup")
        || name_low.contains("dialog")
        || name_low.contains("hud")
        || name_low.contains("reddot")
        || name_low.contains("tooltip")
        || name_low.contains("leaderboard")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum RoleClipGender {
    Generic,
    Male,
    Female,
}

fn clip_matches_role_gender(name_low: &str, cpath_low: &str, gender: RoleClipGender) -> bool {
    let is_woman_only = cpath_low.contains("/woman/")
        || cpath_low.contains("woman@")
        || name_low.starts_with("woman")
        || name_low.contains("womankongshou");
    let is_man_only = cpath_low.contains("/man/")
        || cpath_low.contains("tongyong/xiashen/zhan_run")
        || cpath_low.contains("tongyong/xiashen/zhan_rush")
        || cpath_low.contains("tongyong/xiashen/zhan_stand")
        || ((cpath_low.is_empty() || !is_woman_only)
            && (name_low.starts_with("zhan_run_")
                || name_low.starts_with("zhan_rush_")
                || name_low == "zhan_stand01"));

    match gender {
        RoleClipGender::Male => !is_woman_only,
        RoleClipGender::Female => !is_man_only,
        RoleClipGender::Generic => !is_woman_only,
    }
}

fn role_clip_priority(name_low: &str, cpath_low: &str, gender: RoleClipGender) -> Option<u8> {
    if !clip_matches_role_gender(name_low, cpath_low, gender) {
        return None;
    }
    match gender {
        RoleClipGender::Female => {
            if cpath_low.contains("/woman/")
                && (name_low.contains("kongshou_zhan_idle")
                    || name_low.contains("kongshou_zhan_run_")
                    || name_low.contains("kongshou_zhan_rush_")
                    || name_low == "zhan_stand01")
            {
                return Some(0);
            }
            if name_low.starts_with("womankongshou_zhan_")
                || name_low.starts_with("woman@bishou_zhan_run_")
                || (name_low.starts_with("kongshou_zhan_run_") && !cpath_low.contains("/man/"))
                || (name_low.starts_with("kongshou_zhan_rush_") && !cpath_low.contains("/man/"))
            {
                return Some(1);
            }
        }
        RoleClipGender::Male => {
            if matches!(
                name_low,
                "kongshou_zhan_idle01"
                    | "kongshou_zhan_idle02"
                    | "zhan_stand01"
                    | "zhan_run_front01"
                    | "zhan_run_front02"
                    | "zhan_rush_front01"
                    | "kongshou_dun_stand01"
            ) {
                return Some(0);
            }
            if !name_low.contains('@')
                && (name_low.starts_with("zhan_run_")
                    || name_low.starts_with("zhan_rush_")
                    || name_low.starts_with("kongshou_zhan_run_")
                    || name_low.starts_with("kongshou_zhan_rush_"))
            {
                return Some(1);
            }
        }
        RoleClipGender::Generic => {
            if name_low == "kongshou_zhan_idle01"
                || name_low == "idle"
                || name_low == "idle01"
                || name_low == "walk"
                || name_low == "run"
                || name_low == "jump"
            {
                return Some(0);
            }
        }
    }
    if matches!(
        name_low,
        "dun_run_front01"
            | "dun_rush_front01"
            | "kongshou_dun_stand01"
            | "kongshou_swim_idle01"
            | "kongshou_swim_rush01"
            | "kongshou_lie_idle"
            | "kongshou_pa_shoushang_walk01"
            | "kongshou_zhan_jump_idle02"
            | "kongshou_zhan_attack01"
            | "pa_walk_front01"
            | "tongyong@kongshou_shuixia_swim_front01"
            | "akm_hengwo_zhan_huandan01"
            | "shouqiang_zhan_huandan01"
            | "wq_m4_1_zhan_miaozhun_stand01"
            | "wq_m4_1_zhan_miaozhun_attack01"
            | "wq_bq_1_zhan_miaozhun_stand01"
            | "wq_bq_1_zhan_miaozhun_attack01"
            | "shouqiang_zhan_miaozhun_stand01"
            | "shouqiang_zhan_miaozhun_attack01"
            | "wq_sdq_2_zhan_miaozhun_stand01"
            | "wq_sdq_2_zhan_miaozhun_attack01"
            | "mg4_zhan_miaozhun_stand01"
            | "mg4_zhan_miaozhun_attack01"
            | "huojiantong_zhan_miaozhun_stand01"
            | "huojiantong_zhan_miaozhun_attack01"
            | "jujiqiang_pa_miaozhun_stand01"
            | "jujiqiang_dun_miaozhun_stand01"
            | "jujiqiang_zhan_rush_front01"
            | "shuangshouchui_zhan_attack01"
            | "shuangshouchui_zhan_attack02"
            | "shuangshouchui_zhan_stand01"
            | "shuangshouchui_zhan_rush01"
            | "dao_zhan_rush_front01"
            | "dao_dun_rush_front01"
            | "dao_zhan_attack01"
            | "dao_zhan_attack02"
            | "fu_zhan_attack_01"
            | "gao_zhan_attack01"
            | "tongyong@bishou_zhan_stand01"
            | "tongyong@bishou_zhan_attack01"
            | "tongyong@bishou_zhan_attack02"
            | "tongyong@bishou_zhan_run_front01"
            | "tongyong@bishou_dun_stand01"
            | "tongyong@bishou_dun_attack01"
            | "tongyong@bishou_dun_rush_front01"
            | "idle"
            | "idle01"
            | "walk"
            | "run"
            | "jump"
    ) || name_low.contains("kongshou_zhan_jump_idle")
        || name_low.contains("kongshou_swim_")
    {
        return Some(2);
    }
    None
}

/// Showcase clips are picked from the files of animations first and those of UI last.
fn showcase_tier(path_low: &str) -> u8 {
    if path_low.contains("anim/") || path_low.contains("partanim/") {
        0
    } else if path_low.contains("role/animationbundle") || path_low.contains("partskinmesh/") {
        1
    } else if path_low.contains("role/") {
        2
    } else if path_low.contains("panel")
        || path_low.contains("/ui")
        || path_low.contains("uiatlas")
        || path_low == "resources.assets"
    {
        4
    } else {
        3
    }
}

/// What the showcase list of one gender makes of a clip.
enum Showcase {
    Dropped(&'static str),
    Candidate {
        priority: u8,
        of_anim_bundle: bool,
        name: String,
    },
}

/// `None` for a clip that is not for the gender, or cannot be read.
fn showcase_of(
    loaded: &devx_unity_io::LoadedAssetFile,
    info: &unity_asset_binary::asset::ObjectInfo,
    anim_filters: &[String],
    gender: RoleClipGender,
) -> Option<Showcase> {
    let path_low = loaded.virtual_path.to_ascii_lowercase();
    let is_role_anim_bundle = path_low.contains("role/animationbundle")
        || path_low.contains("role/role.ab")
        || (path_low.contains("animationbundle") && !anim_filters.is_empty());
    let is_ui_bundle = (!is_role_anim_bundle && path_low.contains("animationbundle"))
        || path_low.contains("panel")
        || path_low.contains("/ui/")
        || path_low.starts_with("ui/")
        || path_low.contains("uiatlas")
        || path_low == "resources.assets";
    if is_ui_bundle {
        let reason = "filter: clips of UI bundles are not showcase animations";
        return Some(Showcase::Dropped(reason));
    }
    let obj = read_object(loaded, info).ok()?;
    let name_low = obj.name().unwrap_or_default().trim().to_ascii_lowercase();
    if name_low.is_empty() || is_ui_button_clip_name(&name_low) {
        let reason = "filter: an unnamed or UI button clip is not a showcase animation";
        return Some(Showcase::Dropped(reason));
    }
    let cpath_low = loaded
        .bundle_container_paths
        .get(&info.path_id)
        .map(|p| p.to_ascii_lowercase())
        .unwrap_or_default();
    if !clip_matches_role_gender(&name_low, &cpath_low, gender) {
        return None;
    }
    let explicit_hit = anim_filters.iter().any(|filter| {
        if let Some(exact) = filter.trim().strip_prefix('=') {
            name_low.eq_ignore_ascii_case(exact)
        } else {
            matches_filter_pattern(&name_low, filter)
                || (!cpath_low.is_empty() && matches_filter_pattern(&cpath_low, filter))
        }
    });
    let priority = if explicit_hit {
        0
    } else if let Some(p) = role_clip_priority(&name_low, &cpath_low, gender) {
        p
    } else if !is_role_anim_bundle {
        3
    } else {
        return Some(Showcase::Dropped("filter: not picked as a showcase animation"));
    };
    Some(Showcase::Candidate {
        priority,
        of_anim_bundle: is_role_anim_bundle,
        name: name_low,
    })
}

/// One clip for each name, up to the limit, of candidates that are given in the order of
/// their files. Each is its priority, whether it is of an animation bundle, its name and the
/// clip.
fn rank_showcase<T>(
    mut ranked_candidates: Vec<(u8, bool, String, T)>,
    mut dropped: Vec<(T, &'static str)>,
) -> (Vec<T>, Vec<(T, &'static str)>) {
    const MAX_SHOWCASE_CLIPS: usize = 80;
    const MAX_ANIMATIONBUNDLE_CLIPS: usize = 64;
    ranked_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    let mut clips = Vec::new();
    let mut seen_names = HashSet::new();
    let mut bundle_added = 0usize;
    for (_, is_role_anim_bundle, name_low, clip) in ranked_candidates {
        if clips.len() >= MAX_SHOWCASE_CLIPS
            || (is_role_anim_bundle && bundle_added >= MAX_ANIMATIONBUNDLE_CLIPS)
        {
            dropped.push((clip, "cap: over the showcase clip limit (80, 64 from animation bundles)"));
            continue;
        }
        if !seen_names.insert(name_low) {
            dropped.push((clip, "filter: another clip with the same name was chosen"));
            continue;
        }
        clips.push(clip);
        if is_role_anim_bundle {
            bundle_added += 1;
        }
    }
    (clips, dropped)
}

fn collect_role_animation_clips(
    workspace: &UnityWorkspaceData,
    anim_filters: &[String],
    gender: RoleClipGender,
) -> (Vec<AssetRef>, Vec<(AssetRef, &'static str)>) {
    let mut file_order: Vec<usize> = (0..workspace.files.len()).collect();
    file_order.sort_by_key(|&idx| {
        let low = workspace.files[idx].virtual_path.to_ascii_lowercase();
        (showcase_tier(&low), idx)
    });

    let mut ranked_candidates = Vec::new();
    let mut dropped = Vec::new();
    for file_index in file_order {
        let loaded = &workspace.files[file_index];
        for info in loaded.file.objects.iter().filter(|info| info.type_id == 74) {
            let clip = AssetRef { file_index, path_id: info.path_id };
            match showcase_of(loaded, info, anim_filters, gender) {
                None => {}
                Some(Showcase::Dropped(reason)) => dropped.push((clip, reason)),
                Some(Showcase::Candidate { priority, of_anim_bundle, name }) => {
                    ranked_candidates.push((priority, of_anim_bundle, name, clip));
                }
            }
        }
    }
    rank_showcase(ranked_candidates, dropped)
}

/// Why no model is built for a group that has something to draw.
fn group_skip_reason(
    workspace: &UnityWorkspaceData,
    group: &DiscoveredHierarchyGroup,
    has_non_internal_groups: bool,
    opts: &BevyExportOptions,
) -> Option<&'static str> {
    if has_non_internal_groups && group.source_bundle.to_ascii_lowercase().contains("bin/data/") {
        return Some("filter: built-in bin/data files are skipped");
    }
    if is_excluded_ui_or_meta_group(workspace, &group.source_bundle, &group.stem, &group.roots, opts) {
        return Some("filter: UI or meta bundle");
    }
    let matched = |filters: &[String]| {
        filters.is_empty()
            || matches_any_filter(&group.source_bundle, filters)
            || matches_any_filter(&group.stem, filters)
    };
    match classify_group(workspace, &group.source_bundle, &group.roots, opts) {
        GlbCategory::Scene if !matched(&opts.scene_filters) => Some("filter: no --scene filter matches"),
        GlbCategory::Character if !matched(&opts.character_filters) => {
            Some("filter: no --char filter matches")
        }
        GlbCategory::Prop if !matched(&opts.prop_filters) => Some("filter: no --prop filter matches"),
        _ => None,
    }
}

fn takes_showcase_clips(opts: &BevyExportOptions) -> bool {
    opts.max_characters != Some(0) || !opts.anim_filters.is_empty()
}

/// The showcase clip list that a model takes. Buildings, props and weapons take none.
fn showcase_gender(
    workspace: &UnityWorkspaceData,
    group: &DiscoveredHierarchyGroup,
    stem: &str,
    cat: GlbCategory,
) -> Option<RoleClipGender> {
    let stem_low = stem.to_ascii_lowercase();
    if stem_low.starts_with("wq_")
        || !(cat == GlbCategory::Character || group_has_skinned_mesh(workspace, &group.roots))
    {
        return None;
    }
    let bundle_low = group.source_bundle.to_ascii_lowercase();
    Some(
        if stem_low.contains("woman")
            || stem_low.starts_with("nv")
            || bundle_low.contains("/woman_")
        {
            RoleClipGender::Female
        } else if stem_low.starts_with("man_")
            || stem_low.contains("_man_")
            || bundle_low.contains("/man_")
        {
            RoleClipGender::Male
        } else {
            RoleClipGender::Generic
        },
    )
}

const UNBOUND_CLIP: &str = "filter: it binds to no node below the root of an exported model";
const UNTAKEN_CLIP: &str = "filter: picked as a showcase animation, but no exported model takes it";

enum Picked<I> {
    /// A model that it binds to takes it from a showcase list.
    Listed,
    Model(I),
    Unbound,
}

/// The model that gets a loose clip. Each model is its index, gender, the number of tracks of
/// the clip that bind to it, and the number of loose clips it has.
fn pick_model<I>(
    models: impl Iterator<Item = (I, Option<RoleClipGender>, usize, usize)>,
    name_low: &str,
    cpath_low: &str,
    listed: impl Fn(RoleClipGender) -> bool,
) -> Picked<I> {
    // Its own gender first, then the most bound tracks, then a model that takes showcase
    // clips, then the model with the fewest of these.
    let mut best = None;
    let mut taken = false;
    for (index, gender, bound, load) in models {
        if bound == 0 {
            continue;
        }
        taken |= gender.is_some_and(&listed);
        let wanted = gender.unwrap_or(RoleClipGender::Generic);
        let fits = clip_matches_role_gender(name_low, cpath_low, wanted);
        let score = (fits, bound, gender.is_some(), std::cmp::Reverse(load));
        if best.as_ref().is_none_or(|(old, _)| score > *old) {
            best = Some((score, index));
        }
    }
    match best {
        _ if taken => Picked::Listed,
        Some((_, index)) => Picked::Model(index),
        None => Picked::Unbound,
    }
}

/// `--all`: every clip that no showcase list gets onto a model goes to one model, the one whose
/// nodes it binds to best. Giving each clip to every model would multiply the output by the
/// number of models. Returns the clips by group index.
fn assign_leftover_clips(
    workspace: &UnityWorkspaceData,
    groups: &[DiscoveredHierarchyGroup],
    has_non_internal_groups: bool,
    showcase: [&[AssetRef]; 3],
    opts: &BevyExportOptions,
    glb_opts: &GltfSceneOptions,
    scope: Option<&Scope>,
) -> HashMap<usize, Vec<AssetRef>> {
    let [male, female, generic] = showcase.map(|list| list.iter().copied().collect::<HashSet<_>>());
    let listed = |gender| match gender {
        RoleClipGender::Male => &male,
        RoleClipGender::Female => &female,
        RoleClipGender::Generic => &generic,
    };
    let mut models = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let drawn = group.roots.iter().any(|root| {
            let objects = &workspace.files[root.file_index].file.objects;
            objects.iter().any(|object| matches!(object.type_id, 33 | 137))
        });
        if !drawn || group_skip_reason(workspace, group, has_non_internal_groups, opts).is_some() {
            continue;
        }
        let cat = classify_group(workspace, &group.source_bundle, &group.roots, opts);
        let gender = showcase_gender(workspace, group, &sanitize_stem(&group.stem), cat);
        // A hierarchy that cannot be walked is reported when its model is built.
        if let Ok(targets) = ClipTargets::of(workspace, &group.roots, glb_opts)
            && targets.draws()
        {
            models.push((index, gender, targets));
        }
    }

    let mut assigned: HashMap<usize, Vec<AssetRef>> = HashMap::new();
    for (file_index, loaded) in workspace.files.iter().enumerate() {
        // A context file is there for its showcase clips; its other clips are another job's.
        if scope.is_some_and(|scope| scope.context.contains(&file_index)) {
            continue;
        }
        for info in loaded.file.objects.iter().filter(|info| info.type_id == 74) {
            let clip = AssetRef { file_index, path_id: info.path_id };
            let lose = |reason: String| {
                let file = &loaded.virtual_path;
                losses::record(file, info.path_id, "AnimationClip", "animation", reason);
            };
            let object = match read_object(loaded, info) {
                Ok(object) => object,
                Err(e) => {
                    lose(format!("decode: {e}"));
                    continue;
                }
            };
            let decoded = match decode_animation_clip(&object) {
                Ok(decoded) => decoded,
                Err(e) => {
                    lose(format!("decode: {e}"));
                    continue;
                }
            };
            let name_low = decoded.name.to_ascii_lowercase();
            let cpath_low = loaded
                .bundle_container_paths
                .get(&info.path_id)
                .map(|p| p.to_ascii_lowercase())
                .unwrap_or_default();
            let candidates = models.iter().map(|(index, gender, targets)| {
                let load = assigned.get(index).map_or(0, Vec::len);
                (*index, *gender, targets.bound_tracks(&decoded), load)
            });
            let listed = |gender| listed(gender).contains(&clip);
            match pick_model(candidates, &name_low, &cpath_low, listed) {
                Picked::Listed => {}
                Picked::Model(index) => assigned.entry(index).or_default().push(clip),
                Picked::Unbound => hint(workspace, clip, losses::HINT_PICK - 2, UNBOUND_CLIP),
            }
        }
    }
    assigned
}

fn group_has_skinned_mesh(workspace: &UnityWorkspaceData, roots: &[AssetRef]) -> bool {
    let mut checked_files = HashSet::new();
    for root in roots {
        if !checked_files.insert(root.file_index) {
            continue;
        }
        if let Some(loaded) = workspace.files.get(root.file_index)
            && loaded.file.objects.iter().any(|o| o.type_id == 137)
        {
            return true;
        }
    }
    false
}

fn is_ui_panel_name(low: &str) -> bool {
    low.contains("panel")
        || low.contains("canvas")
        || low.contains("uiview")
        || low.contains("uipop")
        || low.contains("uiwindow")
        || low.contains("uipanel")
        || low.contains("dialog")
        || low.contains("popup")
        || low.contains("leaderboard")
        || low.contains("animationbundle")
        || low.starts_with("ui_")
        || low.ends_with("_ui")
}

fn is_excluded_ui_or_meta_group(
    workspace: &UnityWorkspaceData,
    source_bundle: &str,
    stem: &str,
    roots: &[AssetRef],
    opts: &BevyExportOptions,
) -> bool {
    let bundle_low = source_bundle.to_ascii_lowercase();
    let stem_low = stem.to_ascii_lowercase();
    let wants_scenetex = opts
        .scene_filters
        .iter()
        .chain(opts.character_filters.iter())
        .chain(opts.prop_filters.iter())
        .any(|f| f.to_ascii_lowercase().contains("scenetexture"));
    if bundle_low.contains("scenetexture/") && !wants_scenetex {
        return true;
    }

    let user_requested = matches_any_filter(source_bundle, &opts.scene_filters)
        || matches_any_filter(source_bundle, &opts.character_filters)
        || matches_any_filter(source_bundle, &opts.prop_filters)
        || matches_any_filter(stem, &opts.scene_filters)
        || matches_any_filter(stem, &opts.character_filters)
        || matches_any_filter(stem, &opts.prop_filters);
    if user_requested {
        return false;
    }

    if is_ui_panel_name(&bundle_low)
        || is_ui_panel_name(&stem_low)
        || bundle_low.contains("/ui/")
        || bundle_low.starts_with("ui/")
        || bundle_low.contains("uiatlas")
        || bundle_low.ends_with(".sharedassets")
    {
        return true;
    }

    if let Some(first) = roots.first()
        && let Some(loaded) = workspace.files.get(first.file_index)
    {
        let mut ui_count = 0usize;
        let mut mesh_count = 0usize;
        let mut has_skin = false;
        for o in &loaded.file.objects {
            match o.type_id {
                222 | 224 => ui_count += 1,
                23 => mesh_count += 1,
                137 => has_skin = true,
                _ => {}
            }
        }
        if !has_skin && ui_count > 0 && ui_count >= mesh_count {
            return true;
        }
    }

    false
}

fn group_priority_key(
    workspace: &UnityWorkspaceData,
    source_bundle: &str,
    stem: &str,
    roots: &[AssetRef],
    opts: &BevyExportOptions,
) -> (u8, u8, String) {
    let low = source_bundle.to_ascii_lowercase();
    let user_hit = matches_any_filter(&low, &opts.scene_filters)
        || matches_any_filter(&low, &opts.character_filters)
        || matches_any_filter(&low, &opts.prop_filters)
        || matches_any_filter(stem, &opts.scene_filters)
        || matches_any_filter(stem, &opts.character_filters)
        || matches_any_filter(stem, &opts.prop_filters);
    let has_skin = group_has_skinned_mesh(workspace, roots);
    let skin_rank = u8::from(!has_skin);

    if user_hit && !low.contains("scenetexture/") {
        return (0, skin_rank, stem.to_owned());
    }
    let is_curated = low.contains("sceneprefab/")
        || low.contains("role/")
        || low.contains("partskinmesh/")
        || low.contains("model/");
    if is_curated {
        return (1, skin_rank, stem.to_owned());
    }
    let is_internal_stub = low.contains("bin/data/")
        || low.contains("scenetexture/")
        || low.ends_with(".sharedassets")
        || low == "resources.assets";
    if !is_internal_stub {
        return (2, skin_rank, stem.to_owned());
    }
    if low.contains("bin/data/") {
        return (4, skin_rank, stem.to_owned());
    }
    (3, skin_rank, stem.to_owned())
}

fn classify_group(
    workspace: &UnityWorkspaceData,
    source_bundle: &str,
    roots: &[AssetRef],
    opts: &BevyExportOptions,
) -> GlbCategory {
    let low = source_bundle.to_ascii_lowercase();
    if matches_any_filter(&low, &opts.scene_filters) && !low.contains("scenetexture/") {
        return GlbCategory::Scene;
    }
    if matches_any_filter(&low, &opts.character_filters) {
        return GlbCategory::Character;
    }
    if matches_any_filter(&low, &opts.prop_filters) {
        return GlbCategory::Prop;
    }
    if low.contains("scene/")
        || low.contains("sceneprefab/")
        || low.contains("building")
        || low.contains("terrain")
        || low.contains("a-34")
    {
        return GlbCategory::Scene;
    }
    if low.contains("role/")
        || low.contains("partskinmesh/")
        || low.contains("monster")
        || low.contains("woman_")
        || low.contains("man_")
        || low.contains("character")
        || low.contains("hero")
    {
        return GlbCategory::Character;
    }
    if low.contains("model/")
        || low.contains("weapon/")
        || low.contains("prop/")
        || low.contains("part/")
    {
        return GlbCategory::Prop;
    }

    // Fallback inspection: require real SkinnedMeshRenderer (`137`), not Animator (`95`),
    // so UI prefabs or animated props do not get classified as Characters.
    if group_has_skinned_mesh(workspace, roots) {
        return GlbCategory::Character;
    }
    if let Some(first) = roots.first()
        && let Some(loaded) = workspace.files.get(first.file_index)
    {
        let transform_count = loaded
            .file
            .objects
            .iter()
            .filter(|o| o.type_id == 4)
            .count();
        if transform_count > 40 {
            return GlbCategory::Scene;
        }
    }

    GlbCategory::Prop
}

fn ordered_file_indices(workspace: &UnityWorkspaceData, preferred_tags: &[&str]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..workspace.files.len()).collect();
    order.sort_by_key(|&idx| {
        let low = workspace.files[idx].virtual_path.to_ascii_lowercase();
        let is_internal = low.contains("bin/data/");
        let is_pref = preferred_tags.iter().any(|t| low.contains(t));
        (is_internal, !is_pref, idx)
    });
    order
}

/// The manifest at `manifest_path` with what `incoming` adds to it.
fn merge_manifest(
    manifest_path: &Path,
    incoming: &BevyExportManifest,
    resolution: &Resolution,
) -> ExportResult<String> {
    let existing_raw = std::fs::read_to_string(manifest_path)?;
    let mut root_val: serde_json::Value = serde_json::from_str(&resolution.follow_moves(&existing_raw))
        .map_err(|e| ExportError::Yaml(format!("manifest parse: {e}")))?;
    serde_json::from_value::<BevyExportManifest>(root_val.clone())
        .map_err(|e|ExportError::Yaml(format!("invalid existing manifest: {e}")))?;
    root_val["schema_version"] = SCHEMA_VERSION.into();
    // Models and runtime scenes are named after their files.
    for (old, new) in &resolution.moved {
        let (Some(old), Some(stem)) = (file_stem(old), file_stem(new)) else {
            continue;
        };
        let entries = root_val
            .as_object_mut()
            .into_iter()
            .flatten()
            .filter(|(key, _)| !matches!(key.as_str(), "audio" | "fonts" | "ui_sprites" | "ui_panels"))
            .filter_map(|(_, value)| value.as_array_mut())
            .flatten();
        for entry in entries {
            if entry["asset_path"] == new.as_str() && entry["name"] == old.as_str() {
                entry["name"] = stem.clone().into();
            }
        }
    }
    let incoming_val = serde_json::to_value(incoming)
        .map_err(|e| ExportError::Yaml(format!("manifest serialize: {e}")))?;

    if let (Some(dst_obj), Some(src_obj)) = (root_val.as_object_mut(), incoming_val.as_object()) {
        for key in [
            "scenes",
            "runtime_scenes",
            "characters",
            "props",
            "audio",
            "fonts",
            "ui_sprites",
            "ui_panels",
        ] {
            let Some(src_arr) = src_obj.get(key).and_then(|v| v.as_array()) else {
                continue;
            };
            let dst_entry = dst_obj
                .entry(key)
                .or_insert_with(|| serde_json::Value::Array(Vec::new()));
            let Some(dst_arr) = dst_entry.as_array_mut() else {
                continue;
            };
            let mut seen_paths: HashSet<String> = dst_arr
                .iter()
                .filter_map(|item| {
                    item.get("asset_path")
                        .and_then(|p| p.as_str())
                        .map(ToOwned::to_owned)
                })
                .collect();
            for item in src_arr {
                let path = item
                    .get("asset_path")
                    .and_then(|p| p.as_str())
                    .unwrap_or_default();
                if path.is_empty() {
                    continue;
                }
                if seen_paths.insert(path.to_owned()) {
                    dst_arr.push(item.clone());
                } else if let Some(slot) = dst_arr.iter_mut().find(|d| {
                    d.get("asset_path").and_then(|p| p.as_str()) == Some(path)
                }) && let (Some(existing), Some(update)) = (slot.as_object_mut(), item.as_object()) {
                    existing.remove("hierarchy");
                    existing.extend(update.clone());
                }
            }
        }
    }

    serde_json::to_string_pretty(&root_val)
        .map_err(|e| ExportError::Yaml(format!("manifest serialize: {e}")))
}

fn export_audio_assets(
    workspace: &UnityWorkspaceData,
    names: &mut Names,
    limit: Option<usize>,
    audio_filters: &[String],
    manifest: &mut BevyExportManifest,
    warnings: &mut Vec<String>,
) {
    let mut order = ordered_file_indices(workspace, &["sound/", "audio/", "bgm/", "sfx/"]);
    if !audio_filters.is_empty() {
        order.sort_by_key(|&idx| {
            let vp = &workspace.files[idx].virtual_path;
            let stem = Path::new(vp)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let matched = matches_any_filter(vp, audio_filters)
                || matches_any_filter(stem, audio_filters);
            !matched
        });
    }
    for file_index in order {
        let loaded = &workspace.files[file_index];
        if !audio_filters.is_empty() && !matches_any_filter(&loaded.virtual_path, audio_filters) {
            let has_match = loaded.file.objects.iter().any(|o| {
                o.type_id == 83
                    && read_object(loaded, o)
                        .ok()
                        .and_then(|obj| obj.name())
                        .is_some_and(|n| matches_any_filter(&n, audio_filters))
            });
            if !has_match {
                for info in loaded.file.objects.iter().filter(|o| o.type_id == 83) {
                    let reason = "filter: no --audio filter matches";
                    losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, reason);
                }
                continue;
            }
        }
        for info in &loaded.file.objects {
            if info.type_id != 83 {
                continue;
            }
            let lose = |reason: String| {
                losses::record(&loaded.virtual_path, info.path_id, "AudioClip", "audio", reason);
            };
            if at_cap(manifest.audio.len(), limit) {
                let reason = cap_reason("max_audio", limit);
                losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, &reason);
                continue;
            }
            let Ok(obj) = read_object(loaded, info) else {
                continue;
            };
            let ver = if !loaded.file.unity_version.is_empty() && !loaded.file.unity_version.starts_with("0.") {
                loaded.file.unity_version.as_str()
            } else {
                manifest.unity_version.as_str()
            };
            match decode_audio_clip(&obj, ver, &workspace.streams) {
                Ok(decoded) => {
                    if decoded.sub_streams.len() > 1 {
                        lose(format!(
                            "decode: only the first of {} sub-sounds is written",
                            decoded.sub_streams.len()
                        ));
                    }
                    let clip = &decoded.primary;
                    let (ext, bytes) = if !clip.samples_i16.is_empty() && clip.sample_rate > 0 {
                        match devx_codecs::audio::encode_wav(clip) {
                            Ok(wav) => ("wav", wav),
                            Err(e) => {
                                warnings.push(format!("audio wav encode {}: {e}", info.path_id));
                                lose(format!("decode: WAV encode: {e}"));
                                continue;
                            }
                        }
                    } else if let Some((raw_ext, raw_bytes)) = &clip.raw_container {
                        let ext_low = raw_ext.to_ascii_lowercase();
                        let fmt_low = clip.source_format.to_ascii_lowercase();
                        if raw_bytes.starts_with(b"OggS")
                            || ext_low == "ogg"
                            || fmt_low.contains("ogg")
                        {
                            ("ogg", raw_bytes.clone())
                        } else if raw_bytes.starts_with(b"RIFF")
                            || ext_low == "wav"
                            || fmt_low.contains("wav")
                        {
                            ("wav", raw_bytes.clone())
                        } else if ext_low == "mp3" || fmt_low.contains("mp3") {
                            ("mp3", raw_bytes.clone())
                        } else {
                            lose(format!("decode: `{ext_low}` audio is not exported"));
                            continue;
                        }
                    } else {
                        lose("decode: no samples and no encoded stream".to_owned());
                        continue;
                    };
                    let mut stem = sanitize_stem(&decoded.name);
                    if stem == "asset" {
                        stem = derive_bundle_stem(&loaded.virtual_path, file_index);
                    }
                    let owner = names.owner(&loaded.virtual_path, info.path_id, &decoded.name);
                    match names.add("audio", &stem, ext, &bytes, owner) {
                        Ok(asset_path) => {
                            losses::written(&asset_path, &loaded.virtual_path, info.path_id);
                            manifest.audio.push(BevyMediaEntry {
                                sources: vec![ObjectId::new(&loaded.virtual_path, info.path_id)],
                                name: decoded.name.clone(),
                                asset_path,
                                kind: ext.to_owned(),
                            });
                        }
                        Err(e) => lose(format!("write: audio/{stem}.{ext}: {e}")),
                    }
                }
                Err(e) => {
                    warnings.push(format!("audio {}: {e}", info.path_id));
                    lose(format!("decode: {e}"));
                }
            }
        }
    }
}

fn export_font_assets(
    workspace: &UnityWorkspaceData,
    names: &mut Names,
    limit: Option<usize>,
    manifest: &mut BevyExportManifest,
    warnings: &mut Vec<String>,
) {
    for loaded in &workspace.files {
        for info in &loaded.file.objects {
            if info.type_id != 128 {
                continue;
            }
            let lose = |reason: String| {
                losses::record(&loaded.virtual_path, info.path_id, "Font", "font", reason);
            };
            if at_cap(manifest.fonts.len(), limit) {
                let reason = cap_reason("max_fonts", limit);
                losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, &reason);
                continue;
            }
            let Ok(obj) = read_object(loaded, info) else {
                continue;
            };
            match decode_font(&obj) {
                Ok(font) => {
                    let ext = font.format.extension();
                    if ext != "ttf" && ext != "otf" {
                        lose(format!("decode: `{ext}` fonts are not exported"));
                        continue;
                    }
                    let stem = sanitize_stem(&font.name);
                    let owner = names.owner(&loaded.virtual_path, info.path_id, &font.name);
                    match names.add("fonts", &stem, ext, &font.data, owner) {
                        Ok(asset_path) => {
                            losses::written(&asset_path, &loaded.virtual_path, info.path_id);
                            manifest.fonts.push(BevyMediaEntry {
                                sources: vec![ObjectId::new(&loaded.virtual_path, info.path_id)],
                                name: font.name,
                                asset_path,
                                kind: ext.to_owned(),
                            });
                        }
                        Err(e) => lose(format!("write: fonts/{stem}.{ext}: {e}")),
                    }
                }
                Err(e) => {
                    warnings.push(format!("font {}: {e}", info.path_id));
                    lose(format!("decode: {e}"));
                }
            }
        }
    }
}

fn export_ui_sprite_assets(
    workspace: &UnityWorkspaceData,
    names: &mut Names,
    opts: &BevyExportOptions,
    scope: Option<&Scope>,
    manifest: &mut BevyExportManifest,
    warnings: &mut Vec<String>,
) {
    let limit = opts.max_ui_sprites;
    let ui_sprite_filters = opts.ui_sprite_filters.as_slice();
    let preserve_bundle_subdir = opts.preserve_sprite_bundle_subdir;
    let tpk = shared_tpk_registry();
    let mut tex_cache: HashMap<(usize, i64), DecodedImage> = HashMap::new();
    // Names of the sprites in `ui/`; a raw texture of the same name is left out.
    let mut sprite_names = HashSet::new();
    let mut files_with_sprites = HashSet::new();
    let mut exported_rel_paths = HashSet::new();

    let mut file_order: Vec<usize> = if ui_sprite_filters.is_empty() {
        ordered_file_indices(workspace, &["icon", "uiatlas", "/ui"])
    } else {
        let mut order = Vec::with_capacity(workspace.files.len());
        let mut seen_fi = HashSet::new();
        for (i, loaded) in workspace.files.iter().enumerate() {
            if matches_any_filter(&loaded.virtual_path, ui_sprite_filters) && seen_fi.insert(i) {
                order.push(i);
            }
        }
        for i in ordered_file_indices(workspace, &["icon", "uiatlas", "/ui", "texture"]) {
            if seen_fi.insert(i) {
                order.push(i);
            }
        }
        for i in 0..workspace.files.len() {
            if seen_fi.insert(i) {
                order.push(i);
            }
        }
        order
    };
    file_order.retain(|&index| in_scope(scope, index));

    for file_index in file_order.iter().copied() {
        let loaded = &workspace.files[file_index];
        let bundle_match = !ui_sprite_filters.is_empty()
            && matches_any_filter(&loaded.virtual_path, ui_sprite_filters);
        let bundle_subdir = preserve_bundle_subdir
            .then(|| derive_bundle_stem(&loaded.virtual_path, file_index));
        for info in &loaded.file.objects {
            if info.type_id != 213 {
                continue;
            }
            let lose = |reason: String| {
                losses::record(&loaded.virtual_path, info.path_id, "Sprite", "ui_sprite", reason);
            };
            let skip = |reason: &str| {
                losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, reason);
            };
            if ui_sprite_filters.is_empty() && at_cap(manifest.ui_sprites.len(), limit) {
                skip(&cap_reason("max_ui_sprites", limit));
                continue;
            }
            let cpath_opt = loaded.bundle_container_paths.get(&info.path_id);
            let cpath_match = !ui_sprite_filters.is_empty()
                && cpath_opt.is_some_and(|cp| matches_any_filter(cp, ui_sprite_filters));
            let Ok(obj) = read_object(loaded, info) else {
                continue;
            };
            if !ui_sprite_filters.is_empty() && !bundle_match && !cpath_match {
                let name_match = obj
                    .name()
                    .as_deref()
                    .is_some_and(|n| matches_any_filter(n, ui_sprite_filters));
                if !name_match {
                    skip("filter: no --ui-sprite filter matches");
                    continue;
                }
            }
            if at_cap(manifest.ui_sprites.len(), limit) {
                skip(&cap_reason("max_ui_sprites", limit));
                continue;
            }
            let ver = if !loaded.file.unity_version.is_empty() && !loaded.file.unity_version.starts_with("0.") {
                loaded.file.unity_version.as_str()
            } else {
                manifest.unity_version.as_str()
            };
            match decode_sprite_cached(&obj, file_index, ver, workspace, &*tpk, &mut tex_cache) {
                Ok(sp) if sp.image.width > 4 && sp.image.height > 4 => {
                    if !ui_sprite_filters.is_empty()
                        && !bundle_match
                        && !cpath_match
                        && !matches_any_filter(&sp.name, ui_sprite_filters)
                    {
                        skip("filter: no --ui-sprite filter matches");
                        continue;
                    }
                    let png = match encode_png(&sp.image) {
                        Ok(png) => png,
                        Err(e) => {
                            lose(format!("decode: PNG encode: {e}"));
                            continue;
                        }
                    };
                    let dir = bundle_subdir
                        .as_ref()
                        .map_or_else(|| "ui".to_owned(), |sub| format!("ui/icons/{sub}"));
                    let base_stem = sanitize_stem(&sp.name);
                    let owner = names.owner(&loaded.virtual_path, info.path_id, &sp.name);
                    let asset_path = match names.add_image(&dir, &base_stem, &png, owner) {
                        Ok(asset_path) => asset_path,
                        Err(e) => {
                            lose(format!("write: {dir}/{base_stem}.png: {e}"));
                            continue;
                        }
                    };
                    if bundle_subdir.is_none() {
                        sprite_names.insert(base_stem);
                    }
                    files_with_sprites.insert(file_index);
                    losses::written(&asset_path, &loaded.virtual_path, info.path_id);
                    hint_cut_texture(workspace, file_index, &obj);
                    if exported_rel_paths.insert(asset_path.clone()) {
                        manifest.ui_sprites.push(BevyMediaEntry {
                            sources: vec![ObjectId::new(&loaded.virtual_path, info.path_id)],
                            name: sp.name,
                            asset_path,
                            kind: "sprite".to_owned(),
                        });
                    }
                }
                Ok(_) => skip("filter: smaller than 5 px"),
                Err(e) => {
                    warnings.push(format!("sprite {}: {e}", info.path_id));
                    lose(format!("decode: {e}"));
                }
            }
            trim_texture_cache(&mut tex_cache);
        }
    }

    // Fallback to UI bundle Texture2Ds if no `Sprite` objects matched or explicit filters look for raw Texture2Ds.
    if manifest.ui_sprites.is_empty() || !ui_sprite_filters.is_empty() {
        for file_index in file_order {
            let loaded = &workspace.files[file_index];
            if preserve_bundle_subdir && files_with_sprites.contains(&file_index) {
                for info in loaded.file.objects.iter().filter(|o| o.type_id == 28) {
                    let reason = "filter: the bundle's sprites were exported instead";
                    losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, reason);
                }
                continue;
            }
            let low = loaded.virtual_path.to_ascii_lowercase();
            let bundle_match = !ui_sprite_filters.is_empty()
                && matches_any_filter(&loaded.virtual_path, ui_sprite_filters);
            if ui_sprite_filters.is_empty()
                && !low.contains("icon")
                && !low.contains("ui")
                && !low.contains("atlas")
            {
                continue;
            }
            let bundle_subdir = preserve_bundle_subdir
                .then(|| derive_bundle_stem(&loaded.virtual_path, file_index));
            for info in &loaded.file.objects {
                if info.type_id != 28 {
                    continue;
                }
                let lose = |reason: String| {
                    losses::record(&loaded.virtual_path, info.path_id, "Texture2D", "ui_sprite", reason);
                };
                let skip = |reason: &str| {
                    losses::hint(&loaded.virtual_path, info.path_id, losses::HINT_PICK, reason);
                };
                if ui_sprite_filters.is_empty() && at_cap(manifest.ui_sprites.len(), limit) {
                    skip(&cap_reason("max_ui_sprites", limit));
                    continue;
                }
                let cpath_opt = loaded.bundle_container_paths.get(&info.path_id);
                let cpath_match = !ui_sprite_filters.is_empty()
                    && cpath_opt.is_some_and(|cp| matches_any_filter(cp, ui_sprite_filters));
                let Ok(obj) = read_object(loaded, info) else {
                    continue;
                };
                let name = obj.name().unwrap_or_else(|| format!("ui_{}", info.path_id));
                if !ui_sprite_filters.is_empty()
                    && !bundle_match
                    && !cpath_match
                    && !matches_any_filter(&name, ui_sprite_filters)
                {
                    skip("filter: no --ui-sprite filter matches");
                    continue;
                }
                let sanitized = sanitize_stem(&name);
                if bundle_subdir.is_none() && sprite_names.contains(&sanitized) {
                    skip(&format!("filter: `{sanitized}` is already exported under that name"));
                    continue;
                }
                if at_cap(manifest.ui_sprites.len(), limit) {
                    skip(&cap_reason("max_ui_sprites", limit));
                    continue;
                }
                let decoded = decode_texture2d(
                    &obj,
                    manifest.unity_version.as_str(),
                    &workspace.streams,
                    TextureDecodeOptions {
                        flip_vertical: true,
                        ..Default::default()
                    },
                )
                .and_then(|img| encode_png(&img));
                if let Err(e) = &decoded {
                    lose(format!("decode: {e}"));
                }
                if let Ok(png) = decoded {
                    let dir = bundle_subdir
                        .as_ref()
                        .map_or_else(|| "ui".to_owned(), |sub| format!("ui/icons/{sub}"));
                    let owner = names.owner(&loaded.virtual_path, info.path_id, &name);
                    let asset_path = match names.add_image(&dir, &sanitized, &png, owner) {
                        Ok(asset_path) => asset_path,
                        Err(e) => {
                            lose(format!("write: {dir}/{sanitized}.png: {e}"));
                            continue;
                        }
                    };
                    losses::written(&asset_path, &loaded.virtual_path, info.path_id);
                    if exported_rel_paths.insert(asset_path.clone()) {
                        manifest.ui_sprites.push(BevyMediaEntry {
                            sources: vec![ObjectId::new(&loaded.virtual_path, info.path_id)],
                            name,
                            asset_path,
                            kind: "texture2d".to_owned(),
                        });
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn export_ui_panel_assets(
    workspace: &UnityWorkspaceData,
    names: &mut Names,
    opts: &BevyExportOptions,
    scope: Option<&Scope>,
    manifest: &mut BevyExportManifest,
    warnings: &mut Vec<String>,
    book: &mut ClipBook,
    particles: &mut ParticleExport,
) {
    use crate::ui_canvas::{UiExtractionCache, extract_ui_canvas_cached};

    let mut ui_cache = UiExtractionCache::default();
    let mut seen_roots: HashSet<AssetRef> = HashSet::new();
    let extract_cap = match opts.max_ui_panels {
        Some(0) => 0,
        Some(n) => (n * 4).max(32),
        None => usize::MAX,
    };

    // Collect candidate root GameObjects from loaded UI/panel bundles or Canvases.
    let mut candidate_roots: Vec<(bool, usize, AssetRef, bool)> = Vec::new();
    for (file_index, loaded) in workspace.files.iter().enumerate() {
        if !in_scope(scope, file_index) {
            continue;
        }
        let low = loaded.virtual_path.to_ascii_lowercase();
        let bundle_stem = derive_bundle_stem(&loaded.virtual_path, file_index).to_ascii_lowercase();
        let exact_bundle_hit = !opts.ui_panel_filters.is_empty()
            && opts.ui_panel_filters.iter().any(|f| {
                f.split('|')
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty())
                    .any(|p| bundle_stem == p)
            });
        let is_ui_bundle = low.starts_with("ui/")
            || low.contains("/ui/")
            || low.contains("panel");
        let filter_match = opts.ui_panel_filters.is_empty()
            || matches_any_filter(&loaded.virtual_path, &opts.ui_panel_filters);

        if is_ui_bundle || filter_match {
            for (&path_id, cpath) in &loaded.bundle_container_paths {
                let cpath_low = cpath.to_ascii_lowercase();
                if !cpath_low.ends_with(".prefab") {
                    continue;
                }
                if !opts.ui_panel_filters.is_empty()
                    && !matches_any_filter(&loaded.virtual_path, &opts.ui_panel_filters)
                    && !matches_any_filter(cpath, &opts.ui_panel_filters)
                {
                    continue;
                }
                if loaded
                    .file
                    .objects
                    .iter()
                    .any(|o| o.path_id == path_id && o.type_id == 1)
                {
                    candidate_roots.push((exact_bundle_hit, file_index, AssetRef { file_index, path_id }, true));
                }
            }
        }

        // Also inspect explicit Canvas (`class_id == 223`) or root RectTransform (`224`) when
        // container paths are absent (e.g. standalone `.prefab` / unpacked `.assets`).
        if filter_match {
            for info in &loaded.file.objects {
                if info.type_id == 223 {
                    candidate_roots.push((
                        exact_bundle_hit,
                        file_index,
                        AssetRef {
                            file_index,
                            path_id: info.path_id,
                        },
                        is_ui_bundle,
                    ));
                }
            }
        } else {
            for info in loaded.file.objects.iter().filter(|info| info.type_id == 223) {
                let reason = "filter: no --ui-panel filter matches";
                losses::record(&loaded.virtual_path, info.path_id, "Canvas", "ui_panel", reason);
            }
        }
    }
    candidate_roots.sort_by_key(|(exact, fi, aref, is_ui)| (!*exact, !*is_ui, *fi, aref.path_id));

    // Only the sort keys of each panel are kept here. A panel is extracted again when it is
    // written, so that no more than one panel and its images are held at a time.
    struct Candidate {
        root: AssetRef,
        id: ObjectId,
        /// Whether it has graphics or buttons, then how much it draws.
        order: (bool, usize, usize, usize),
    }
    let max_nodes = opts.max_ui_nodes.unwrap_or(usize::MAX);
    let mut panels: Vec<Candidate> = Vec::new();

    for (_exact, _fi, cand_ref, _is_ui_bundle) in candidate_roots {
        let lose = |reason: String| {
            if let Some((loaded, info)) = workspace.object_info(cand_ref.file_index, cand_ref.path_id) {
                let class = class_name_for(info.type_id);
                losses::record(&loaded.virtual_path, cand_ref.path_id, &class, "ui_panel", reason);
            }
        };
        // A panel of particle systems alone does not use up the cap: it sorts after the others.
        if panels.iter().filter(|panel| panel.order.0).count() >= extract_cap {
            let cap = cap_reason("max_ui_panels", opts.max_ui_panels);
            lose(format!("{cap}, so this candidate was not examined"));
            continue;
        }
        let Some(extracted) = extract_ui_canvas_cached(workspace, cand_ref, max_nodes, &mut ui_cache)
        else {
            // The extractor returns nothing for a root without UI, so no panel is lost here.
            continue;
        };
        ui_cache.trim(TEXTURE_CACHE_BYTES);
        let document = &extracted.document;
        let drawn = document.stats.graphic_count > 0 || document.stats.interactive_count > 0;
        // A particle system draws without being a graphic.
        if !document.has_ui_content() || !(drawn || document.root.has_particle_system()) {
            let reason = if document.stats.truncated {
                "cap: the panel node limit was reached"
            } else {
                "filter: nothing to draw or click"
            };
            lose(reason.to_owned());
            continue;
        }
        if !opts.ui_panel_filters.is_empty()
            && !matches_any_filter(&document.source_bundle, &opts.ui_panel_filters)
            && !matches_any_filter(&document.name, &opts.ui_panel_filters)
        {
            lose("filter: no --ui-panel filter matches".to_owned());
            continue;
        }
        if !seen_roots.insert(document.root_ref) {
            continue;
        }
        let stats = &document.stats;
        panels.push(Candidate {
            root: cand_ref,
            id: ObjectId::new(&document.source_bundle, document.root_ref.path_id),
            order: (
                drawn,
                stats.resolved_texture_count,
                stats.active_graphic_count,
                stats.graphic_count,
            ),
        });
    }

    panels.sort_by_key(|panel| std::cmp::Reverse(panel.order));
    let kept = opts.max_ui_panels.unwrap_or(usize::MAX).min(panels.len());
    for dropped in panels.split_off(kept) {
        lose_panel(&dropped.id, "GameObject", cap_reason("max_ui_panels", opts.max_ui_panels));
    }

    let mut exported_tex_paths: HashMap<String, String> = HashMap::new();

    for panel in panels {
        let Some(mut extracted) = extract_ui_canvas_cached(workspace, panel.root, max_nodes, &mut ui_cache)
        else {
            continue;
        };
        ui_cache.trim(TEXTURE_CACHE_BYTES);
        let doc = &mut extracted.document;
        record_missing_panel_textures(doc);
        let panel_id = ObjectId::new(&doc.source_bundle, doc.root_ref.path_id);
        for meta in &mut doc.textures {
            if let Some(existing_path) = exported_tex_paths.get(&meta.key) {
                mark_panel_texture(workspace, existing_path, meta.source_ref);
                meta.asset_path = Some(existing_path.clone());
                continue;
            }
            let Some(img) = extracted.images.get(&meta.key) else {
                let reason = format!("missing-texture: `{}` has no image", meta.name);
                lose_panel(&panel_id, "Texture2D", reason);
                continue;
            };
            let png = match encode_png(img) {
                Ok(png) => png,
                Err(e) => {
                    let reason = format!("decode: PNG encode of `{}`: {e}", meta.name);
                    lose_panel(&panel_id, "Texture2D", reason);
                    continue;
                }
            };
            let base_stem = sanitize_stem(&meta.name);
            let Some(source) = workspace.files.get(meta.source_ref.file_index) else {
                continue;
            };
            let owner = names.panel_owner(&source.virtual_path, meta.source_ref.path_id, &meta.name);
            let rel = match names.add_image("ui", &base_stem, &png, owner) {
                Ok(rel) => rel,
                Err(e) => {
                    let reason = format!("write: ui/{base_stem}.png: {e}");
                    lose_panel(&panel_id, "Texture2D", reason);
                    continue;
                }
            };
            mark_panel_texture(workspace, &rel, meta.source_ref);
            meta.asset_path = Some(rel.clone());
            exported_tex_paths.insert(meta.key.clone(), rel);
        }

        if doc.stats.missing_texture_count > 0 {
            warnings.push(format!(
                "UI panel `{}` ({}): {} resolved sprites, {} missing external sprite/atlas refs",
                doc.name,
                doc.source_bundle,
                doc.stats.resolved_texture_count,
                doc.stats.missing_texture_count,
            ));
        }

        let mut nodes = vec![&mut doc.root];
        while let Some(node) = nodes.pop() {
            book.resolve_controllers(workspace, node.components.iter_mut());
            nodes.extend(&mut node.children);
        }

        let mut components = Vec::new();
        let mut nodes = vec![&doc.root];
        while let Some(node) = nodes.pop() {
            components.extend(&node.components);
            nodes.extend(&node.children);
        }
        let used = particles.collect(
            workspace,
            names,
            opts.max_texture_dim,
            components.into_iter(),
        );
        if let Some(value) = used.value() {
            doc.extensions.insert("particle_assets".to_owned(), value);
        }

        let panel_stem = sanitize_stem(&doc.name);
        let owner = names.owner(&panel_id.source_file, panel_id.path_id, &doc.name);
        let written = serde_json::to_vec_pretty(doc)
            .map_err(|e| format!("serialize error: {e}"))
            .and_then(|bytes| {
                names
                    .add("ui_panels", &panel_stem, "json", &bytes, owner)
                    .map_err(|e| format!("write error: {e}"))
            });
        let panel_rel = match written {
            Ok(path) => path,
            Err(e) => {
                warnings.push(format!("ui_panel `{}` {e}", doc.name));
                let reason = format!("write: ui_panels/{panel_stem}.json: {e}");
                lose_panel(&panel_id, "GameObject", reason);
                continue;
            }
        };

        if doc.stats.truncated {
            let reason = "cap: the panel node limit was reached";
            losses::record(&panel_id.source_file, panel_id.path_id, "GameObject", "ui_nodes", reason);
        }
        used.mark(workspace, &panel_rel);
        // The clips are written into the panel document, and its nodes are exported with it.
        for &clip in &extracted.clips {
            mark_written(workspace, &panel_rel, clip);
            book.keep_panel_clip(clip);
        }
        let mut nodes = vec![&doc.root];
        while let Some(node) = nodes.pop() {
            mark_written(workspace, &panel_rel, node.go_ref);
            mark_controller_clips(workspace, &panel_rel, node.components.iter(), &mut *book);
            nodes.extend(&node.children);
        }
        mark_written(workspace, &panel_rel, doc.root_ref);
        manifest.ui_panels.push(BevyUiPanelEntry {
            sources: vec![ObjectId::new(&doc.source_bundle, doc.root_ref.path_id)],
            name: doc.name.clone(),
            asset_path: panel_rel,
            source_bundle: doc.source_bundle.clone(),
            reference_width: doc.reference_width,
            reference_height: doc.reference_height,
            node_count: doc.stats.node_count,
            graphic_count: doc.stats.graphic_count,
            text_count: doc.stats.text_count,
            resolved_texture_count: doc.stats.resolved_texture_count,
            missing_texture_count: doc.stats.missing_texture_count,
        });
    }
}

/// Decoded images kept between panels and sprites before the cache is emptied.
const TEXTURE_CACHE_BYTES: usize = 512 << 20;

fn trim_texture_cache(cache: &mut HashMap<(usize, i64), DecodedImage>) {
    if cache.values().map(|image| image.rgba8.len()).sum::<usize>() > TEXTURE_CACHE_BYTES {
        cache.clear();
    }
}

/// Reports that the object is in `output`, a path below the assets directory.
fn mark_written(workspace: &UnityWorkspaceData, output: &str, object: AssetRef) {
    if let Some(file) = workspace.files.get(object.file_index) {
        losses::written(output, &file.virtual_path, object.path_id);
    }
}

fn hint(workspace: &UnityWorkspaceData, object: AssetRef, rank: u8, reason: &str) {
    if let Some(file) = workspace.files.get(object.file_index) {
        losses::hint(&file.virtual_path, object.path_id, rank, reason);
    }
}

/// The animation clips that a runtime or sidecar scene carries in its controllers.
fn mark_scene_clips(
    workspace: &UnityWorkspaceData,
    output: &str,
    scene: &devx_unity_schema::scene::Scene,
    book: &mut ClipBook,
) {
    let components = scene.objects.iter().flat_map(|object| &object.components);
    mark_controller_clips(workspace, output, components, book);
}

/// The clips in the controllers of `components` are held whole by the document `output`.
fn mark_controller_clips<'a>(
    workspace: &UnityWorkspaceData,
    output: &str,
    components: impl Iterator<Item = &'a devx_unity_schema::scene::ComponentData>,
    book: &mut ClipBook,
) {
    for controller in components.filter_map(|component| component.controller.as_ref()) {
        for (link, clip) in controller.graph.clip_links.iter().zip(&controller.clips) {
            if let (Some(object), Some(_)) = (link.asset_ref, clip) {
                mark_written(workspace, output, object);
                book.keep_scene_clip(object);
            }
        }
    }
}

/// A sprite's PNG holds only its part of the texture, so the texture itself is not written.
fn hint_cut_texture(workspace: &UnityWorkspaceData, file_index: usize, sprite: &UnityObject) {
    let texture = sprite
        .get("m_RD")
        .and_then(UnityValue::as_object)
        .and_then(|data| data.get("texture"))
        .and_then(|texture| crate::prefab::resolve_pptr_ref(workspace, file_index, texture));
    if let Some(texture) = texture {
        let reason = "filter: only the sprites cut from it were written";
        hint(workspace, texture, losses::HINT_USE, reason);
    }
}

fn mark_panel_texture(workspace: &UnityWorkspaceData, output: &str, source: AssetRef) {
    mark_written(workspace, output, source);
    if let Some((loaded, info)) = workspace.object_info(source.file_index, source.path_id)
        && info.type_id == 213
        && let Ok(sprite) = read_object(loaded, info)
    {
        hint_cut_texture(workspace, source.file_index, &sprite);
    }
}

fn lose_panel(id: &ObjectId, class: &str, reason: impl Into<String>) {
    losses::record(&id.source_file, id.path_id, class, "ui_panel", reason);
}

/// One loss for each drawn node of an exported panel whose sprite or texture is missing.
fn record_missing_panel_textures(doc: &crate::ui_canvas::UiCanvasDocument) {
    use crate::ui_canvas::UiGraphic;
    let mut stack = vec![&doc.root];
    while let Some(node) = stack.pop() {
        if let Some(
            UiGraphic::Image { missing_texture: true, .. }
            | UiGraphic::RawImage { missing_texture: true, .. },
        ) = &node.graphic
            && let Some(id) = doc.identity(node.go_ref)
        {
            let reason = format!("missing-texture: node `{}`", node.name);
            lose_panel(&id, "GameObject", reason);
        }
        stack.extend(&node.children);
    }
}

fn sanitize_package_name(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        s = format!("devx_{s}");
    }
    s
}

pub(crate) fn write_bevy_project_files(out_dir: &Path, manifest: &BevyExportManifest) -> ExportResult<()> {
    let src_dir = out_dir.join("src");
    std::fs::create_dir_all(&src_dir)?;

    // Bundle the exact wire format with the standalone project, even off the workspace.
    let schema_dir = out_dir.join("devx-unity-schema");
    std::fs::create_dir_all(schema_dir.join("src/particle"))?;
    std::fs::write(schema_dir.join("Cargo.toml"), r#"[package]
name = "devx-unity-schema"
version = "0.1.0"
edition = "2024"
[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
"#)?;
    for (file, source) in [
        ("lib.rs", include_str!("../../devx-unity-schema/src/lib.rs")),
        ("ui.rs", include_str!("../../devx-unity-schema/src/ui.rs")),
        ("scene.rs", include_str!("../../devx-unity-schema/src/scene.rs")),
        (
            "settings.rs",
            include_str!("../../devx-unity-schema/src/settings.rs"),
        ),
        ("animator.rs", include_str!("../../devx-unity-schema/src/animator.rs")),
        ("particle.rs", include_str!("../../devx-unity-schema/src/particle.rs")),
        ("particle/read.rs", include_str!("../../devx-unity-schema/src/particle/read.rs")),
        // `particle.rs` declares it, so the crate's tests need it.
        ("particle/tests.rs", include_str!("../../devx-unity-schema/src/particle/tests.rs")),
        ("coordinates.rs", include_str!("../../devx-unity-schema/src/coordinates.rs")),
    ] {
        std::fs::write(schema_dir.join("src").join(file), source)?;
    }
    let cargo_toml = format!(
        r#"[workspace]

[package]
name = "{}"
version = "0.1.0"
edition = "2024"

[dependencies]
devx-unity-schema = {{ path = "devx-unity-schema" }}
bevy = {{ version = "=0.20.1", features = ["wav", "symphonia-wav", "mp3", "vorbis"] }}
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = "1.0"

[profile.dev.package."*"]
opt-level = 2
"#,
        manifest.project_name
    );
    std::fs::write(out_dir.join("Cargo.toml"), cargo_toml)?;

    let readme = format!(
        r#"# {} (Bevy 0.20.1 Zero-Logic Playable Sandbox)

Generated by **DevX Unity Rust** (`devx-exporter`) from Unity `{}`.
Strictly zero proprietary game logic — uses standard Bevy `0.20.1` third-person locomotion, animation state crossfading, socket attachment, and audio playback.

## Controls
- `F1` — Scene Explorer ({} scenes)
- `F2` — Battle Stage Arena Sandbox ({} characters + {} props)
- `F3` — Model & Animation Studio
- `Tab` / `C` — Cycle Control Mode (`PlayThirdPerson` -> `Orbit` -> `Free-Fly`)
- `WASD` (+ `Shift` Sprint) — Move Player (in `PlayThirdPerson`), or Pan / Fly Camera
- `Space` — Jump (in `PlayThirdPerson`)
- `F` — Action / Attack clip + SFX trigger (in `PlayThirdPerson`)
- `V` — Attach / Detach Weapon or Prop to Character Hand Socket
- `B` — Cycle Attached Weapon / Prop
- `[` / `]` — Previous / Next Scene
- `,` / `.` — Previous / Next Character or Model
- `N` — Next Animation Clip (`P` Pause/Resume)
- `M` — Play / Cycle Audio Track
- `G` — Toggle Axis & Floor Grid Gizmos
- `H` — Toggle HUD Overlay

## Run & Verify
```bash
cargo run --release
cargo test
```
"#,
        manifest.project_name,
        manifest.unity_version,
        manifest.scenes.len(),
        manifest.characters.len(),
        manifest.props.len()
    );
    std::fs::write(out_dir.join("README.md"), readme)?;
    std::fs::write(src_dir.join("main.rs"), BEVY_SHOWCASE_MAIN_RS)?;
    Ok(())
}

const BEVY_SHOWCASE_MAIN_RS: &str = r##"//! Bevy 0.20.1 Zero-Logic Playable Asset Sandbox & Battle Stage.
//!
//! Spawns extracted Unity scenes, rigged animated characters, weapon/prop models,
//! extracted fonts, UI sprites, and audio clips directly from `assets/manifest.json`
//! without any proprietary gameplay, damage, AI, or networking logic.

use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::gltf::Gltf;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::light::GlobalAmbientLight;
use bevy::picking::hover::Hovered;
use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource, Justify};
use bevy::ui::widget::NodeImageMode;
use bevy::ui::{Pressed, UiTransform};
use bevy::ui_widgets::{observe, Activate, Button};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

use devx_unity_schema::BevyGlbEntry as GlbAssetEntry;

#[derive(Debug, Clone, Deserialize, Default, Resource, Deref, DerefMut)]
#[serde(transparent)]
pub struct AssetManifest(pub devx_unity_schema::BevyExportManifest);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    SceneExplorer,
    BattleStage,
    ModelStudio,
    UiPanels,
}

impl ViewMode {
    fn label(self) -> &'static str {
        match self {
            Self::SceneExplorer => "1: Scene Explorer",
            Self::BattleStage => "2: Battle Stage",
            Self::ModelStudio => "3: Model & Anim Studio",
            Self::UiPanels => "4: UI Panels",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlMode {
    PlayThirdPerson,
    Orbit,
    FreeFly,
}

impl ControlMode {
    fn label(self) -> &'static str {
        match self {
            Self::PlayThirdPerson => "Play (WASD+Jump+F)",
            Self::Orbit => "Orbit",
            Self::FreeFly => "Free-Fly",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::PlayThirdPerson => Self::Orbit,
            Self::Orbit => Self::FreeFly,
            Self::FreeFly => Self::PlayThirdPerson,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnimState {
    Idle,
    Walk,
    Run,
    Jump,
    Attack,
}

impl AnimState {
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Walk => "Walk",
            Self::Run => "Run",
            Self::Jump => "Jump",
            Self::Attack => "Attack",
        }
    }
}

#[derive(Resource)]
struct ShowcaseState {
    mode: ViewMode,
    control_mode: ControlMode,
    scene_index: usize,
    model_index: usize,
    prop_index: usize,
    prop_attached: bool,
    clip_index: usize,
    audio_index: usize,
    anim_paused: bool,
    show_gizmos: bool,
    show_hud: bool,
    dirty_rebuild: bool,
    dirty_clip_switch: bool,
    dirty_prop_attach: bool,
    stage_gen: u64,
    ui_panel_index: usize,
    active_ui_panel_name: String,
    last_ui_click_label: String,
    font: Option<Handle<Font>>,
    emblem: Option<Handle<Image>>,
}

impl Default for ShowcaseState {
    fn default() -> Self {
        Self {
            mode: ViewMode::BattleStage,
            control_mode: ControlMode::PlayThirdPerson,
            scene_index: 0,
            model_index: 0,
            prop_index: 0,
            prop_attached: true,
            clip_index: 0,
            audio_index: 0,
            anim_paused: false,
            show_gizmos: true,
            show_hud: true,
            dirty_rebuild: true,
            dirty_clip_switch: false,
            dirty_prop_attach: false,
            stage_gen: 0,
            ui_panel_index: 0,
            active_ui_panel_name: String::new(),
            last_ui_click_label: String::new(),
            font: None,
            emblem: None,
        }
    }
}

#[derive(Component)]
struct StageContent;

#[derive(Component)]
struct StageActorGltf {
    label: String,
    gltf: Handle<Gltf>,
    phase_offset_secs: f32,
}

#[derive(Component)]
struct PlayerCharacter {
    stage_gen: u64,
    velocity: Vec2,
    vertical_vel: f32,
    grounded: bool,
    attack_timer: f32,
    anim_state: AnimState,
    last_applied_state: Option<AnimState>,
    manual_override: bool,
}

impl Default for PlayerCharacter {
    fn default() -> Self {
        Self {
            stage_gen: 0,
            velocity: Vec2::ZERO,
            vertical_vel: 0.0,
            grounded: true,
            attack_timer: 0.0,
            anim_state: AnimState::Idle,
            last_applied_state: None,
            manual_override: false,
        }
    }
}

#[derive(Component)]
struct PartnerCharacter;

#[derive(Component)]
struct AttachedProp;

#[derive(Component)]
struct PropSocketSynced;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum BoundActorRole {
    Player,
    Other,
}

#[derive(Component)]
struct BoundAnimationSet {
    role: BoundActorRole,
    nodes: Vec<(String, AnimationNodeIndex)>,
}

#[derive(Component)]
struct OrbitRig {
    focus: Vec3,
    yaw: f32,
    pitch: f32,
    radius: f32,
}

#[derive(Component)]
struct ShowcaseAudio;

#[derive(Component)]
struct HudRoot;

#[derive(Component)]
struct HudButton;

#[derive(Component)]
struct HudStatusText;

#[derive(Component)]
struct UiPanelRoot;

#[derive(Component)]
struct UiPanelFrame {
    ref_w: f32,
    ref_h: f32,
}

#[derive(Component)]
struct UiPanelScaledText {
    base_px: f32,
}

#[derive(Component)]
struct UiPanelInteractiveLabel(String);

#[derive(Component, Clone, Copy)]
enum HudAction {
    SetMode(ViewMode),
    PrevScene,
    NextScene,
    PrevModel,
    NextModel,
    PrevUiPanel,
    NextUiPanel,
    ToggleAttachProp,
    NextAttachProp,
    TriggerAction,
    NextClip,
    TogglePause,
    ToggleControlMode,
    PlayNextAudio,
    ToggleGizmos,
}

fn main() {
    let manifest = load_manifest_from_disk().unwrap_or_else(|e| {
        warn!("Failed to read assets/manifest.json: {e}");
        AssetManifest::default()
    });

    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: format!("{} — Bevy 0.20 Zero-Logic Sandbox", manifest.project_name),
                resolution: (1440, 900).into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(manifest)
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.88, 0.92, 1.0),
            brightness: 550.0,
            ..default()
        })
        .init_resource::<ShowcaseState>()
        .add_systems(Startup, setup_stage_and_hud)
        .add_systems(
            Update,
            (
                handle_keyboard_shortcuts,
                ApplyDeferred,
                rebuild_stage_if_dirty,
                ApplyDeferred,
                bind_loaded_gltf_animations,
                third_person_player_movement_system,
                sync_attached_prop_socket_system,
                update_animation_controls,
                camera_controller_system,
                draw_stage_gizmos,
                resize_ui_panel_frames,
                style_hud_buttons,
                update_hud_status_text,
            )
                .chain(),
        )
        .run();
}

fn load_manifest_from_disk() -> Result<AssetManifest, String> {
    let path = std::path::Path::new("assets/manifest.json");
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

fn combined_models(manifest: &AssetManifest) -> Vec<&GlbAssetEntry> {
    manifest
        .characters
        .iter()
        .chain(manifest.props.iter())
        .chain(manifest.scenes.iter())
        .collect()
}

fn setup_stage_and_hud(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    manifest: Res<AssetManifest>,
    mut state: ResMut<ShowcaseState>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if let Some(first_font) = manifest.fonts.first() {
        state.font = Some(asset_server.load(first_font.asset_path.clone()));
    }
    if let Some(first_ui) = manifest.ui_sprites.first() {
        state.emblem = Some(asset_server.load(first_ui.asset_path.clone()));
    }
    if manifest.characters.is_empty() && !manifest.scenes.is_empty() {
        state.mode = ViewMode::SceneExplorer;
        state.control_mode = ControlMode::Orbit;
    } else if manifest.scenes.is_empty() && manifest.characters.is_empty() && !manifest.props.is_empty()
    {
        state.mode = ViewMode::ModelStudio;
        state.control_mode = ControlMode::Orbit;
    } else if manifest.scenes.is_empty()
        && manifest.characters.is_empty()
        && manifest.props.is_empty()
        && !manifest.ui_panels.is_empty()
    {
        state.mode = ViewMode::UiPanels;
        state.control_mode = ControlMode::Orbit;
    }

    let initial_rig = OrbitRig {
        focus: Vec3::new(0.0, 1.0, 0.0),
        yaw: 0.45,
        pitch: 0.35,
        radius: 9.0,
    };
    commands.spawn((
        Camera3d::default(),
        Tonemapping::TonyMcMapface,
        Transform::from_xyz(4.0, 4.5, 8.5).looking_at(initial_rig.focus, Vec3::Y),
        initial_rig,
    ));

    // Key directional sunlight with soft shadows + rim fill light.
    commands.spawn((
        DirectionalLight {
            illuminance: 14_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(12.0, 18.0, 10.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        PointLight {
            color: Color::srgb(0.45, 0.70, 1.0),
            intensity: 350_000.0,
            range: 45.0,
            ..default()
        },
        Transform::from_xyz(-7.0, 5.0, -7.0),
    ));

    // Clean arena plinth floor.
    let floor_mesh = meshes.add(Cylinder::new(14.0, 0.25));
    let floor_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.14, 0.16, 0.20),
        perceptual_roughness: 0.78,
        metallic: 0.12,
        ..default()
    });
    commands.spawn((
        Name::new("StageFloor"),
        Mesh3d(floor_mesh),
        MeshMaterial3d(floor_mat),
        Transform::from_xyz(0.0, -0.13, 0.0),
    ));

    spawn_hud(&mut commands, &manifest, &state);
}

fn spawn_hud(commands: &mut Commands, manifest: &AssetManifest, state: &ShowcaseState) {
    let font_source = state
        .font
        .clone()
        .map(FontSource::from)
        .unwrap_or_else(FontSource::sans_serif);

    commands
        .spawn((
            HudRoot,
            ZIndex(20),
            Pickable::IGNORE,
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::all(Val::Px(14.0)),
                ..default()
            },
        ))
        .with_children(|root| {
            // Top bar with emblem + mode switcher + sandbox controls.
            root.spawn((
                Node {
                    flex_direction: FlexDirection::Row,
                    flex_wrap: FlexWrap::Wrap,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(6.0),
                    row_gap: Val::Px(6.0),
                    padding: UiRect::all(Val::Px(10.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.07, 0.09, 0.13, 0.88)),
                BorderColor::all(Color::srgba(0.32, 0.45, 0.65, 0.7)),
            ))
            .with_children(|bar| {
                if let Some(emblem) = &state.emblem {
                    bar.spawn((
                        ImageNode::new(emblem.clone()),
                        Node {
                            width: Val::Px(34.0),
                            height: Val::Px(34.0),
                            ..default()
                        },
                    ));
                }
                bar.spawn((
                    Text::new(format!("{} | Bevy 0.20 Sandbox", manifest.project_name)),
                    TextFont {
                        font: font_source.clone(),
                        font_size: FontSize::Px(16.0),
                        ..default()
                    },
                    TextColor(Color::WHITE),
                ));

                spawn_hud_button(bar, "Scene [F1]", HudAction::SetMode(ViewMode::SceneExplorer), &font_source);
                spawn_hud_button(bar, "Battle Stage [F2]", HudAction::SetMode(ViewMode::BattleStage), &font_source);
                spawn_hud_button(bar, "Model Studio [F3]", HudAction::SetMode(ViewMode::ModelStudio), &font_source);
                spawn_hud_button(bar, "UI Panels [F4]", HudAction::SetMode(ViewMode::UiPanels), &font_source);
                spawn_hud_button(bar, "Mode [Tab/C]", HudAction::ToggleControlMode, &font_source);
                spawn_hud_button(bar, "< Scene", HudAction::PrevScene, &font_source);
                spawn_hud_button(bar, "Scene >", HudAction::NextScene, &font_source);
                spawn_hud_button(bar, "< Hero", HudAction::PrevModel, &font_source);
                spawn_hud_button(bar, "Hero >", HudAction::NextModel, &font_source);
                spawn_hud_button(bar, "< UI [U]", HudAction::PrevUiPanel, &font_source);
                spawn_hud_button(bar, "UI > [I]", HudAction::NextUiPanel, &font_source);
                spawn_hud_button(bar, "Socket Prop [V]", HudAction::ToggleAttachProp, &font_source);
                spawn_hud_button(bar, "Prop > [B]", HudAction::NextAttachProp, &font_source);
                spawn_hud_button(bar, "Action [F]", HudAction::TriggerAction, &font_source);
                spawn_hud_button(bar, "Anim [N]", HudAction::NextClip, &font_source);
                spawn_hud_button(bar, "Pause [P]", HudAction::TogglePause, &font_source);
                spawn_hud_button(bar, "SFX [M]", HudAction::PlayNextAudio, &font_source);
                spawn_hud_button(bar, "Grid [G]", HudAction::ToggleGizmos, &font_source);
            });

            // Bottom telemetry card.
            root.spawn((
                Node {
                    padding: UiRect::all(Val::Px(10.0)),
                    border: UiRect::all(Val::Px(1.0)),
                    align_self: AlignSelf::FlexStart,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.07, 0.09, 0.13, 0.85)),
                BorderColor::all(Color::srgba(0.32, 0.45, 0.65, 0.65)),
            ))
            .with_children(|panel| {
                panel.spawn((
                    HudStatusText,
                    Text::new("Loading assets..."),
                    TextFont {
                        font: font_source,
                        font_size: FontSize::Px(14.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.88, 0.93, 0.98)),
                ));
            });
        });
}

fn spawn_hud_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: HudAction,
    font: &FontSource,
) {
    parent
        .spawn((
            Button,
            HudButton,
            Hovered::default(),
            action,
            Node {
                padding: UiRect::axes(Val::Px(9.0), Val::Px(5.0)),
                border: UiRect::all(Val::Px(1.0)),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.16, 0.21, 0.30)),
            BorderColor::all(Color::srgb(0.35, 0.48, 0.68)),
            observe(
                |activate: On<Activate>,
                 actions: Query<&HudAction>,
                 mut state: ResMut<ShowcaseState>,
                 manifest: Res<AssetManifest>,
                 asset_server: Res<AssetServer>,
                 existing_audio: Query<Entity, With<ShowcaseAudio>>,
                 mut player_q: Query<&mut PlayerCharacter>,
                 mut commands: Commands| {
                    let Ok(&act) = actions.get(activate.entity) else {
                        return;
                    };
                    apply_hud_action(
                        act,
                        &mut state,
                        &manifest,
                        &asset_server,
                        &existing_audio,
                        &mut player_q,
                        &mut commands,
                    );
                },
            ),
        ))
        .with_children(|btn| {
            btn.spawn((
                Text::new(label.to_owned()),
                TextFont {
                    font: font.clone(),
                    font_size: FontSize::Px(13.0),
                    ..default()
                },
                TextColor(Color::WHITE),
            ));
        });
}

fn spawn_next_audio_sfx(
    state: &mut ShowcaseState,
    manifest: &AssetManifest,
    asset_server: &AssetServer,
    existing_audio: &Query<Entity, With<ShowcaseAudio>>,
    commands: &mut Commands,
) {
    if manifest.audio.is_empty() {
        return;
    }
    for e in existing_audio.iter() {
        commands.entity(e).try_despawn();
    }
    let track = &manifest.audio[state.audio_index % manifest.audio.len()];
    state.audio_index = (state.audio_index + 1) % manifest.audio.len();
    commands.spawn((
        ShowcaseAudio,
        AudioPlayer::new(asset_server.load(track.asset_path.clone())),
        PlaybackSettings::DESPAWN,
    ));
}

fn apply_hud_action(
    action: HudAction,
    state: &mut ShowcaseState,
    manifest: &AssetManifest,
    asset_server: &AssetServer,
    existing_audio: &Query<Entity, With<ShowcaseAudio>>,
    player_q: &mut Query<&mut PlayerCharacter>,
    commands: &mut Commands,
) {
    let models = combined_models(manifest);
    match action {
        HudAction::SetMode(m) => {
            state.mode = m;
            state.dirty_rebuild = true;
        }
        HudAction::PrevScene if !manifest.scenes.is_empty() => {
            state.scene_index =
                (state.scene_index + manifest.scenes.len() - 1) % manifest.scenes.len();
            state.dirty_rebuild = true;
        }
        HudAction::NextScene if !manifest.scenes.is_empty() => {
            state.scene_index = (state.scene_index + 1) % manifest.scenes.len();
            state.dirty_rebuild = true;
        }
        HudAction::PrevModel if !models.is_empty() => {
            state.model_index = (state.model_index + models.len() - 1) % models.len();
            state.clip_index = 0;
            state.dirty_rebuild = true;
        }
        HudAction::NextModel if !models.is_empty() => {
            state.model_index = (state.model_index + 1) % models.len();
            state.clip_index = 0;
            state.dirty_rebuild = true;
        }
        HudAction::PrevUiPanel if !manifest.ui_panels.is_empty() => {
            state.ui_panel_index =
                (state.ui_panel_index + manifest.ui_panels.len() - 1) % manifest.ui_panels.len();
            state.mode = ViewMode::UiPanels;
            state.dirty_rebuild = true;
        }
        HudAction::NextUiPanel if !manifest.ui_panels.is_empty() => {
            state.ui_panel_index = (state.ui_panel_index + 1) % manifest.ui_panels.len();
            state.mode = ViewMode::UiPanels;
            state.dirty_rebuild = true;
        }
        HudAction::ToggleAttachProp => {
            state.prop_attached = !state.prop_attached;
            state.dirty_prop_attach = true;
        }
        HudAction::NextAttachProp if !manifest.props.is_empty() => {
            state.prop_index = (state.prop_index + 1) % manifest.props.len();
            state.prop_attached = true;
            state.dirty_prop_attach = true;
        }
        HudAction::TriggerAction => {
            for mut p in player_q.iter_mut() {
                p.attack_timer = 0.55;
                p.manual_override = false;
            }
            spawn_next_audio_sfx(state, manifest, asset_server, existing_audio, commands);
        }
        HudAction::NextClip => {
            state.clip_index = state.clip_index.wrapping_add(1);
            state.dirty_clip_switch = true;
            for mut p in player_q.iter_mut() {
                p.manual_override = true;
            }
        }
        HudAction::TogglePause => {
            state.anim_paused = !state.anim_paused;
            state.dirty_clip_switch = true;
        }
        HudAction::ToggleControlMode => {
            state.control_mode = state.control_mode.next();
        }
        HudAction::PlayNextAudio => {
            spawn_next_audio_sfx(state, manifest, asset_server, existing_audio, commands);
        }
        HudAction::ToggleGizmos => state.show_gizmos = !state.show_gizmos,
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_keyboard_shortcuts(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<ShowcaseState>,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    existing_audio: Query<Entity, With<ShowcaseAudio>>,
    mut player_q: Query<&mut PlayerCharacter>,
    mut hud_vis: Query<&mut Visibility, With<HudRoot>>,
    mut commands: Commands,
) {
    if keys.just_pressed(KeyCode::F1) {
        apply_hud_action(HudAction::SetMode(ViewMode::SceneExplorer), &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::F2) {
        apply_hud_action(HudAction::SetMode(ViewMode::BattleStage), &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::F3) {
        apply_hud_action(HudAction::SetMode(ViewMode::ModelStudio), &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::F4) {
        apply_hud_action(HudAction::SetMode(ViewMode::UiPanels), &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyU) {
        apply_hud_action(HudAction::PrevUiPanel, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::KeyI) {
        apply_hud_action(HudAction::NextUiPanel, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        apply_hud_action(HudAction::PrevScene, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::BracketRight) {
        apply_hud_action(HudAction::NextScene, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::Comma) {
        apply_hud_action(HudAction::PrevModel, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    } else if keys.just_pressed(KeyCode::Period) {
        apply_hud_action(HudAction::NextModel, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyV) {
        apply_hud_action(HudAction::ToggleAttachProp, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyB) {
        apply_hud_action(HudAction::NextAttachProp, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyF) {
        apply_hud_action(HudAction::TriggerAction, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyN) {
        apply_hud_action(HudAction::NextClip, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyP) {
        apply_hud_action(HudAction::TogglePause, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyC) || keys.just_pressed(KeyCode::Tab) {
        apply_hud_action(HudAction::ToggleControlMode, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyM) {
        apply_hud_action(HudAction::PlayNextAudio, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyG) {
        apply_hud_action(HudAction::ToggleGizmos, &mut state, &manifest, &asset_server, &existing_audio, &mut player_q, &mut commands);
    }
    if keys.just_pressed(KeyCode::KeyH) {
        state.show_hud = !state.show_hud;
        for mut v in &mut hud_vis {
            *v = if state.show_hud { Visibility::Visible } else { Visibility::Hidden };
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild_stage_if_dirty(
    mut commands: Commands,
    mut state: ResMut<ShowcaseState>,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    existing_stage: Query<Entity, (With<StageContent>, Without<ChildOf>)>,
    existing_ui_panels: Query<Entity, (With<UiPanelRoot>, Without<ChildOf>)>,
    windows: Query<&Window>,
    mut orbit_q: Query<&mut OrbitRig>,
) {
    if !state.dirty_rebuild {
        return;
    }
    state.dirty_rebuild = false;
    state.stage_gen = state.stage_gen.wrapping_add(1);
    state.dirty_prop_attach = true;

    for e in existing_stage.iter() {
        commands.entity(e).try_despawn();
    }
    for e in existing_ui_panels.iter() {
        commands.entity(e).try_despawn();
    }

    let spawn_glb = |commands: &mut Commands,
                     asset_server: &AssetServer,
                     entry: &GlbAssetEntry,
                     transform: Transform,
                     phase: f32|
     -> Entity {
        let scene_handle: Handle<WorldAsset> =
            asset_server.load(format!("{}#Scene0", entry.asset_path));
        let gltf_handle: Handle<Gltf> = asset_server.load(entry.asset_path.clone());
        commands
            .spawn((
                StageContent,
                Name::new(entry.name.clone()),
                WorldAssetRoot(scene_handle),
                StageActorGltf {
                    label: entry.name.clone(),
                    gltf: gltf_handle,
                    phase_offset_secs: phase,
                },
                transform,
            ))
            .id()
    };

    match state.mode {
        ViewMode::SceneExplorer => {
            if let Some(scene) = manifest.scenes.get(state.scene_index % manifest.scenes.len().max(1))
            {
                spawn_glb(
                    &mut commands,
                    &asset_server,
                    scene,
                    Transform::IDENTITY,
                    0.0,
                );
            }
            if let Ok(mut rig) = orbit_q.single_mut() {
                rig.focus = Vec3::new(0.0, 2.0, 0.0);
                rig.radius = 18.0;
            }
        }
        ViewMode::BattleStage => {
            // Optional backdrop scene placed behind the combat showcase pad.
            if !manifest.scenes.is_empty() {
                let scene = &manifest.scenes[state.scene_index % manifest.scenes.len()];
                spawn_glb(
                    &mut commands,
                    &asset_server,
                    scene,
                    Transform::from_xyz(0.0, 0.0, -8.0),
                    0.0,
                );
            }
            // Spawn playable hero + arena partner from extracted characters (zero combat logic).
            if !manifest.characters.is_empty() {
                let count = manifest.characters.len();
                let hero = &manifest.characters[state.model_index % count];
                let hero_entity = spawn_glb(
                    &mut commands,
                    &asset_server,
                    hero,
                    Transform::from_xyz(-2.2, 0.0, 0.0)
                        .looking_at(Vec3::new(2.2, 0.0, 0.0), Vec3::Y),
                    0.0,
                );
                commands.entity(hero_entity).insert(PlayerCharacter {
                    stage_gen: state.stage_gen,
                    ..default()
                });

                if count > 1 {
                    let partner = &manifest.characters[(state.model_index + 1) % count];
                    let partner_entity = spawn_glb(
                        &mut commands,
                        &asset_server,
                        partner,
                        Transform::from_xyz(2.2, 0.0, 0.0)
                            .looking_at(Vec3::new(-2.2, 0.0, 0.0), Vec3::Y),
                        0.35,
                    );
                    commands.entity(partner_entity).insert(PartnerCharacter);
                }
            }
            // Spawn extracted weapon/prop models as display plinth props around the arena edge.
            for (i, prop) in manifest.props.iter().take(4).enumerate() {
                let x = -3.0 + (i as f32) * 2.0;
                spawn_glb(
                    &mut commands,
                    &asset_server,
                    prop,
                    Transform::from_xyz(x, 0.4, 3.2),
                    0.0,
                );
            }
            if let Ok(mut rig) = orbit_q.single_mut() {
                rig.focus = Vec3::new(-2.2, 1.15, 0.0);
                rig.radius = 6.2;
            }
        }
        ViewMode::ModelStudio => {
            let models = combined_models(&manifest);
            if !models.is_empty() {
                let entry = models[state.model_index % models.len()];
                let e = spawn_glb(
                    &mut commands,
                    &asset_server,
                    entry,
                    Transform::IDENTITY,
                    0.0,
                );
                if entry.skin_count > 0 {
                    commands.entity(e).insert(PlayerCharacter {
                        stage_gen: state.stage_gen,
                        ..default()
                    });
                }
            }
            if let Ok(mut rig) = orbit_q.single_mut() {
                rig.focus = Vec3::new(0.0, 1.0, 0.0);
                rig.radius = 4.5;
            }
        }
        ViewMode::UiPanels => {
            let win_size = windows
                .iter()
                .next()
                .map(|w| Vec2::new(w.width(), w.height()))
                .unwrap_or(Vec2::new(1440.0, 900.0));
            spawn_active_ui_panel(&mut commands, &manifest, &mut state, &asset_server, win_size);
        }
    }
}

use devx_unity_schema::ui::{UiPanelDoc, UiPanelNodeDto, UiGraphic as UiPanelGraphicDto, UiImageType};

fn compute_panel_fit_scale(ref_w: f32, ref_h: f32, win_size: Vec2) -> f32 {
    let avail_w = (win_size.x - 40.0).max(200.0);
    let avail_h = (win_size.y - 170.0).max(160.0);
    (avail_w / ref_w.max(1.0))
        .min(avail_h / ref_h.max(1.0))
        .clamp(0.1, 2.5)
}

fn spawn_active_ui_panel(
    commands: &mut Commands,
    manifest: &AssetManifest,
    state: &mut ShowcaseState,
    asset_server: &AssetServer,
    win_size: Vec2,
) {
    let font_source = state
        .font
        .clone()
        .map(FontSource::from)
        .unwrap_or_else(FontSource::sans_serif);

    if manifest.ui_panels.is_empty() {
        state.active_ui_panel_name = "None".to_owned();
        commands
            .spawn((
                UiPanelRoot,
                ZIndex(5),
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(14.0),
                    right: Val::Px(14.0),
                    top: Val::Px(88.0),
                    bottom: Val::Px(64.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|root| {
                root.spawn((
                    Text::new("No UI panels exported in assets/ui_panels/. Re-export with --ui-panel or increase Max UI."),
                    TextFont {
                        font: font_source.clone(),
                        font_size: FontSize::Px(18.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.85, 0.88, 0.94)),
                ));
            });
        return;
    }

    let entry = &manifest.ui_panels[state.ui_panel_index % manifest.ui_panels.len()];
    state.active_ui_panel_name = entry.name.clone();
    let json_path = std::path::Path::new("assets").join(&entry.asset_path);
    let Ok(raw_json) = std::fs::read_to_string(&json_path) else {
        state.active_ui_panel_name = format!("{} (Missing JSON)", entry.name);
        return;
    };
    let Ok(doc) = serde_json::from_str::<UiPanelDoc>(&raw_json) else {
        state.active_ui_panel_name = format!("{} (Parse error)", entry.name);
        return;
    };

    let mut tex_handles: HashMap<String, Handle<Image>> = HashMap::new();
    for tex in &doc.textures {
        if let Some(ref rel_path) = tex.asset_path {
            tex_handles.insert(tex.key.clone(), asset_server.load(rel_path.clone()));
        }
    }

    let ref_w = doc.reference_width.max(64.0);
    let ref_h = doc.reference_height.max(64.0);
    let fit_scale = compute_panel_fit_scale(ref_w, ref_h, win_size);

    commands
        .spawn((
            UiPanelRoot,
            ZIndex(5),
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(14.0),
                right: Val::Px(14.0),
                top: Val::Px(88.0),
                bottom: Val::Px(64.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                UiPanelFrame { ref_w, ref_h },
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(ref_w * fit_scale),
                    height: Val::Px(ref_h * fit_scale),
                    overflow: Overflow::clip(),
                    border: UiRect::all(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.08, 0.10, 0.14, 0.90)),
                BorderColor::all(Color::srgba(0.35, 0.52, 0.78, 0.85)),
            ))
            .with_children(|frame| {
                spawn_ui_panel_nodes_depth_first(
                    frame,
                    &doc.root,
                    ref_w,
                    ref_h,
                    fit_scale,
                    &tex_handles,
                    &font_source,
                );
            });
        });
}

fn spawn_ui_panel_nodes_depth_first(
    frame: &mut ChildSpawnerCommands,
    node: &UiPanelNodeDto,
    ref_w: f32,
    ref_h: f32,
    fit_scale: f32,
    tex_handles: &HashMap<String, Handle<Image>>,
    font_source: &FontSource,
) {
    if !node.active_in_hierarchy {
        return;
    }

    let [_, _, rw, rh] = node.canvas_rect;
    let has_rect = rw >= 1.0 && rh >= 1.0;
    let draw_graphic = node.graphic_enabled && (!node.clips_children || node.show_mask_graphic);

    if has_rect && (draw_graphic && node.graphic.is_some() || node.is_interactive) {
        if let Some(ref g) = node.graphic.as_ref().filter(|_| draw_graphic) {
            match g {
                UiPanelGraphicDto::Image {
                    color,
                    texture_key,
                    missing_texture,
                    image_type,
                    border,
                    ..
                } => {
                    let alpha = (color[3] * node.effective_alpha).clamp(0.0, 1.0);
                    if alpha > 0.004 {
                        let tint = Color::srgba(color[0], color[1], color[2], alpha);
                        let tex_handle =
                            texture_key.as_deref().and_then(|k| tex_handles.get(k)).cloned();
                        if let Some(h) = tex_handle {
                            let mut img_node = ImageNode::new(h).with_color(tint);
                            img_node.flip_x = node.flip_x;
                            img_node.flip_y = node.flip_y;
                            if *image_type == UiImageType::Sliced && border.iter().any(|&b| b > 0.5) {
                                img_node.image_mode = NodeImageMode::Sliced(TextureSlicer {
                                    border: BorderRect {
                                        min_inset: Vec2::new(border[0], border[1]),
                                        max_inset: Vec2::new(border[2], border[3]),
                                    },
                                    ..default()
                                });
                            }
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                Some(img_node),
                                None,
                            );
                        } else if *missing_texture {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                Some(Color::srgba(color[0], color[1], color[2], (alpha * 0.14).max(0.04))),
                            );
                        } else if color[0] > 0.90 && color[1] > 0.90 && color[2] > 0.90 && rw > 48.0 && rh > 48.0 {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                None,
                            );
                        } else {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                Some(tint),
                            );
                        }
                    }
                }
                UiPanelGraphicDto::RawImage {
                    color,
                    texture_key,
                    missing_texture,
                    ..
                } => {
                    let alpha = (color[3] * node.effective_alpha).clamp(0.0, 1.0);
                    if alpha > 0.004 {
                        let tint = Color::srgba(color[0], color[1], color[2], alpha);
                        let tex_handle =
                            texture_key.as_deref().and_then(|k| tex_handles.get(k)).cloned();
                        if let Some(h) = tex_handle {
                            let mut img_node = ImageNode::new(h).with_color(tint);
                            img_node.flip_x = node.flip_x;
                            img_node.flip_y = node.flip_y;
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                Some(img_node),
                                None,
                            );
                        } else if *missing_texture {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                Some(Color::srgba(color[0], color[1], color[2], (alpha * 0.14).max(0.04))),
                            );
                        } else if color[0] > 0.90 && color[1] > 0.90 && color[2] > 0.90 && rw > 48.0 && rh > 48.0 {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                None,
                            );
                        } else {
                            spawn_ui_element(
                                frame,
                                node,
                                ref_w,
                                ref_h,
                                None,
                                Some(tint),
                            );
                        }
                    }
                }
                UiPanelGraphicDto::Text {
                    text,
                    color,
                    font_size,
                    alignment,
                    rich_text,
                    ..
                } => {
                    let alpha = (color[3] * node.effective_alpha).clamp(0.0, 1.0);
                    if alpha > 0.004 && !text.is_empty() {
                        let clean = if *rich_text && text.contains('<') {
                            strip_rich_text_tags(text)
                        } else {
                            text.clone()
                        };
                        if !clean.is_empty() {
                            let justify = match alignment.horizontal_factor() {
                                0.5 => {
                                    Justify::Center
                                }
                                1.0 => Justify::Right,
                                _ => Justify::Left,
                            };
                            frame.spawn((
                                Pickable::IGNORE,
                                ui_panel_layout(
                                    node.canvas_render_rect.unwrap_or(node.canvas_rect),
                                    [0.0, 0.0, ref_w, ref_h],
                                ),
                                ui_panel_artwork_transform(node),
                                UiPanelScaledText {
                                    base_px: (*font_size).max(8.0),
                                },
                                Text::new(clean),
                                TextFont {
                                    font: font_source.clone(),
                                    font_size: FontSize::Px((*font_size * fit_scale).clamp(7.0, 128.0)),
                                    ..default()
                                },
                                TextLayout::justify(justify),
                                TextColor(Color::srgba(color[0], color[1], color[2], alpha)),
                            ));
                        }
                    }
                }
            }
        } else if node.is_interactive {
            spawn_ui_element(
                frame,
                node,
                ref_w,
                ref_h,
                None,
                Some(Color::srgba(0.2, 0.65, 0.9, 0.08)),
            );
        }
    }

    for child in &node.children {
        spawn_ui_panel_nodes_depth_first(
            frame,
            child,
            ref_w,
            ref_h,
            fit_scale,
            tex_handles,
            font_source,
        );
    }
}

fn ui_panel_layout(rect: [f32; 4], parent_rect: [f32; 4]) -> Node {
    let [x, y, w, h] = rect;
    let [px, py, pw, ph] = parent_rect;
    Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(((x - px) / pw.max(1.0)) * 100.0),
        top: Val::Percent(((y - py) / ph.max(1.0)) * 100.0),
        width: Val::Percent((w / pw.max(1.0)) * 100.0),
        height: Val::Percent((h / ph.max(1.0)) * 100.0),
        overflow: Overflow::clip(),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        ..default()
    }
}

fn ui_panel_artwork_transform(node: &UiPanelNodeDto) -> UiTransform {
    // Exported canvas rotation already includes ancestors. The viewer flattens descendants
    // onto the frame, so apply it once to artwork rather than rotating logical containers.
    UiTransform::from_rotation(Rot2::degrees(
        node.canvas_rotation_z_deg.unwrap_or(node.rotation_z_deg),
    ))
}

fn spawn_ui_element(
    frame: &mut ChildSpawnerCommands,
    node: &UiPanelNodeDto,
    ref_w: f32,
    ref_h: f32,
    image_node: Option<ImageNode>,
    bg_color: Option<Color>,
) {
    let canvas = [0.0, 0.0, ref_w, ref_h];
    let artwork_rect = node.canvas_render_rect.unwrap_or(node.canvas_rect);
    let mut layout = ui_panel_layout(
        if node.is_interactive { node.canvas_rect } else { artwork_rect },
        canvas,
    );
    if node.is_interactive {
        layout.overflow = Overflow::visible();
    }
    let mut ec = frame.spawn((Name::new(node.name.clone()), layout));
    if node.is_interactive {
        // Picking keeps the exported logical bounds. The child renders the original artwork
        // dimensions around its center, avoiding a second stretch into the rotated AABB.
        ec.with_children(|parent| {
            let mut artwork = parent.spawn((
                Pickable::IGNORE,
                ui_panel_layout(artwork_rect, node.canvas_rect),
                ui_panel_artwork_transform(node),
            ));
            if let Some(img) = image_node {
                artwork.insert(img);
            }
            if let Some(bg) = bg_color {
                artwork.insert(BackgroundColor(bg));
            }
        });
        ec.insert((
            Button,
            Hovered::default(),
            UiPanelInteractiveLabel(node.name.clone()),
            observe(
                |activate: On<Activate>,
                 labels: Query<&UiPanelInteractiveLabel>,
                 mut state: ResMut<ShowcaseState>,
                 manifest: Res<AssetManifest>,
                 asset_server: Res<AssetServer>,
                 existing_audio: Query<Entity, With<ShowcaseAudio>>,
                 mut commands: Commands| {
                    if let Ok(lbl) = labels.get(activate.entity) {
                        state.last_ui_click_label = format!("Clicked `{}`", lbl.0);
                        spawn_next_audio_sfx(
                            &mut state,
                            &manifest,
                            &asset_server,
                            &existing_audio,
                            &mut commands,
                        );
                    }
                },
            ),
        ));
    } else {
        ec.insert((Pickable::IGNORE, ui_panel_artwork_transform(node)));
        if let Some(img) = image_node {
            ec.insert(img);
        }
        if let Some(bg) = bg_color {
            ec.insert(BackgroundColor(bg));
        }
    }
}

fn strip_rich_text_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for tc in chars.by_ref() {
                if tc == '>' {
                    closed = true;
                    break;
                }
                tag.push(tc);
                if tag.len() > 32 {
                    break;
                }
            }
            if !closed {
                out.push('<');
                out.push_str(&tag);
            } else {
                let low = tag.trim().to_ascii_lowercase();
                let known = low == "b"
                    || low == "/b"
                    || low == "i"
                    || low == "/i"
                    || low == "/color"
                    || low == "/size"
                    || low.starts_with("color=")
                    || low.starts_with("size=");
                if !known {
                    out.push('<');
                    out.push_str(&tag);
                    out.push('>');
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn resize_ui_panel_frames(
    windows: Query<&Window>,
    mut frame_q: Query<(&UiPanelFrame, &mut Node)>,
    mut text_q: Query<(&UiPanelScaledText, &mut TextFont)>,
) {
    let Some(win) = windows.iter().next() else {
        return;
    };
    let win_size = Vec2::new(win.width(), win.height());
    let mut active_scale = None;
    for (frame, mut node) in &mut frame_q {
        let scale = compute_panel_fit_scale(frame.ref_w, frame.ref_h, win_size);
        node.width = Val::Px(frame.ref_w * scale);
        node.height = Val::Px(frame.ref_h * scale);
        active_scale = Some(scale);
    }
    if let Some(scale) = active_scale {
        for (scaled, mut tf) in &mut text_q {
            tf.font_size = FontSize::Px((scaled.base_px * scale).clamp(7.0, 128.0));
        }
    }
}

fn pick_clip_for_state(
    anim_state: AnimState,
    nodes: &[(String, AnimationNodeIndex)],
) -> Option<(usize, AnimationNodeIndex)> {
    if nodes.is_empty() {
        return None;
    }
    let patterns: &[&str] = match anim_state {
        AnimState::Attack => &["attack", "fire", "shoot", "slash", "strike", "gj", "hit", "skill"],
        AnimState::Jump => &["jump", "tiao", "leap", "air"],
        AnimState::Run => &["run", "sprint", "dash", "pao", "jog"],
        AnimState::Walk => &["walk", "move", "zou"],
        AnimState::Idle => &["idle", "stand", "daiji", "wait", "breath"],
    };
    for pat in patterns {
        if let Some((idx, (_, node))) = nodes
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name.to_ascii_lowercase().contains(pat))
        {
            return Some((idx, *node));
        }
    }
    // Fallback cleanly to Run/Walk for locomotion or Idle/first clip otherwise.
    if anim_state == AnimState::Run
        && let Some(hit) = pick_clip_for_state(AnimState::Walk, nodes)
    {
        return Some(hit);
    }
    if matches!(anim_state, AnimState::Attack | AnimState::Jump | AnimState::Walk)
        && let Some(hit) = pick_clip_for_state(AnimState::Idle, nodes)
    {
        return Some(hit);
    }
    Some((0, nodes[0].1))
}

fn bind_loaded_gltf_animations(
    mut commands: Commands,
    parents: Query<&ChildOf>,
    actors: Query<(&StageActorGltf, Has<PlayerCharacter>)>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut players: Query<(Entity, &mut AnimationPlayer), Without<AnimationGraphHandle>>,
    state: Res<ShowcaseState>,
) {
    for (player_entity, mut player) in &mut players {
        // Walk up `ChildOf` chain to locate owning `StageActorGltf`.
        let mut cursor = player_entity;
        let mut found_actor = None;
        for _ in 0..16 {
            if let Ok(actor_info) = actors.get(cursor) {
                found_actor = Some(actor_info);
                break;
            }
            if let Ok(parent) = parents.get(cursor) {
                cursor = parent.parent();
            } else {
                break;
            }
        }
        let Some((actor, is_player)) = found_actor else {
            continue;
        };
        let Some(gltf) = gltfs.get(&actor.gltf) else {
            continue;
        };
        if gltf.animations.is_empty() {
            continue;
        }

        let mut graph = AnimationGraph::new();
        let mut nodes = Vec::with_capacity(gltf.animations.len());
        for (idx, clip) in gltf.animations.iter().enumerate() {
            let clip_name = gltf
                .named_animations
                .iter()
                .find(|(_, h)| *h == clip)
                .map(|(k, _)| k.to_string())
                .unwrap_or_else(|| format!("{}_Clip{idx}", actor.label));
            let node_idx = graph.add_clip(clip.clone(), 1.0, graph.root);
            nodes.push((clip_name, node_idx));
        }

        let start_node = if is_player {
            pick_clip_for_state(AnimState::Idle, &nodes)
                .map(|(_, n)| n)
                .unwrap_or(nodes[0].1)
        } else if let Some((_, idle_n)) = pick_clip_for_state(AnimState::Idle, &nodes) {
            idle_n
        } else {
            nodes[state.clip_index % nodes.len()].1
        };

        let mut transitions = AnimationTransitions::new();
        let active = transitions.play(&mut player, start_node, Duration::ZERO).repeat();
        active.seek_to(actor.phase_offset_secs);
        if state.anim_paused {
            active.pause();
        }

        let role = if is_player {
            BoundActorRole::Player
        } else {
            BoundActorRole::Other
        };

        commands.entity(player_entity).try_insert((
            AnimationGraphHandle(graphs.add(graph)),
            transitions,
            BoundAnimationSet { role, nodes },
        ));
    }
}

fn third_person_player_movement_system(
    time: Res<Time>,
    state: Res<ShowcaseState>,
    keys: Res<ButtonInput<KeyCode>>,
    cam_q: Query<&Transform, (With<Camera3d>, Without<PlayerCharacter>)>,
    mut player_q: Query<(&mut Transform, &mut PlayerCharacter)>,
) {
    if state.control_mode != ControlMode::PlayThirdPerson {
        return;
    }
    let Ok((mut tf, mut player)) = player_q.single_mut() else {
        return;
    };
    let dt = time.delta_secs();

    let (cam_fwd, cam_right) = if let Ok(cam_tf) = cam_q.single() {
        (
            Vec3::new(cam_tf.forward().x, 0.0, cam_tf.forward().z).normalize_or_zero(),
            Vec3::new(cam_tf.right().x, 0.0, cam_tf.right().z).normalize_or_zero(),
        )
    } else {
        (Vec3::NEG_Z, Vec3::X)
    };

    let mut input_dir = Vec3::ZERO;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        input_dir += cam_fwd;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        input_dir -= cam_fwd;
    }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        input_dir += cam_right;
    }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        input_dir -= cam_right;
    }

    let is_sprinting = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let move_speed = if is_sprinting { 6.8 } else { 3.5 };
    let wish = input_dir.normalize_or_zero() * move_speed;
    player.velocity = Vec2::new(wish.x, wish.z);

    if wish.length_squared() > 0.01 {
        player.manual_override = false;
        tf.translation.x += wish.x * dt;
        tf.translation.z += wish.z * dt;

        let target_rot = Transform::from_translation(tf.translation)
            .looking_at(tf.translation + wish.normalize_or_zero(), Vec3::Y)
            .rotation;
        let turn_alpha = (12.0 * dt).min(1.0);
        tf.rotation = tf.rotation.slerp(target_rot, turn_alpha);
    }

    // Clamp onto the 14m stage plinth radius smoothly.
    let horiz = Vec2::new(tf.translation.x, tf.translation.z);
    if horiz.length() > 13.0 {
        let clamped = horiz.normalize() * 13.0;
        tf.translation.x = clamped.x;
        tf.translation.z = clamped.y;
    }

    if keys.just_pressed(KeyCode::Space) && player.grounded {
        player.vertical_vel = 6.8;
        player.grounded = false;
        player.manual_override = false;
    }

    player.vertical_vel -= 18.0 * dt;
    tf.translation.y += player.vertical_vel * dt;
    if tf.translation.y <= 0.0 {
        tf.translation.y = 0.0;
        player.vertical_vel = 0.0;
        player.grounded = true;
    }

    if player.attack_timer > 0.0 {
        player.attack_timer = (player.attack_timer - dt).max(0.0);
    }

    player.anim_state = if player.attack_timer > 0.0 {
        AnimState::Attack
    } else if !player.grounded {
        AnimState::Jump
    } else if wish.length_squared() > 0.05 {
        if is_sprinting {
            AnimState::Run
        } else {
            AnimState::Walk
        }
    } else {
        AnimState::Idle
    };
}

fn find_hand_socket_entity(
    root: Entity,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
) -> Option<Entity> {
    const SOCKET_PATTERNS: &[&str] = &[
        "weapon",
        "r_hand",
        "righthand",
        "hand_r",
        "bip001 r hand",
        "bip001_r_hand",
        "mixamorig:righthand",
        "wrist_r",
        "r_wrist",
        "hand.r",
        "grip",
        "socket",
    ];
    let mut stack = vec![root];
    let mut best: Option<(usize, Entity)> = None;
    while let Some(e) = stack.pop() {
        if let Ok(name) = names_q.get(e) {
            let low = name.as_str().to_ascii_lowercase();
            for (rank, pat) in SOCKET_PATTERNS.iter().enumerate() {
                if low.contains(pat) {
                    if best.is_none_or(|(best_rank, _)| rank < best_rank) {
                        best = Some((rank, e));
                    }
                    break;
                }
            }
        }
        if let Ok(children) = children_q.get(e) {
            for child in children.iter() {
                stack.push(child);
            }
        }
    }
    best.map(|(_, e)| e)
}

#[allow(clippy::too_many_arguments)]
fn sync_attached_prop_socket_system(
    mut commands: Commands,
    mut state: ResMut<ShowcaseState>,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    existing_attached: Query<Entity, With<AttachedProp>>,
    player_q: Query<(Entity, &PlayerCharacter, Option<&Children>, Has<PropSocketSynced>)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
) {
    let Ok((player_entity, player, root_children, synced)) = player_q.single() else {
        return;
    };
    if player.stage_gen != state.stage_gen {
        return;
    }

    if !state.dirty_prop_attach && synced {
        return;
    }

    // Wait until the WorldAsset scene hierarchy children have materialized before scanning sockets.
    let Some(children) = root_children else {
        return;
    };
    if children.is_empty() {
        return;
    }
    state.dirty_prop_attach = false;

    for e in existing_attached.iter() {
        commands.entity(e).try_despawn();
    }

    if state.prop_attached && !manifest.props.is_empty() {
        let prop = &manifest.props[state.prop_index % manifest.props.len()];
        let scene_handle: Handle<WorldAsset> =
            asset_server.load(format!("{}#Scene0", prop.asset_path));
        let (mount_target, local_tf) =
            if let Some(socket) = find_hand_socket_entity(player_entity, &children_q, &names_q) {
                (socket, Transform::IDENTITY)
            } else {
                (player_entity, Transform::from_xyz(0.32, 0.95, 0.25))
            };
        commands.spawn((
            AttachedProp,
            Name::new(format!("Attached_{}", prop.name)),
            WorldAssetRoot(scene_handle),
            ChildOf(mount_target),
            local_tf,
        ));
    }

    if !synced {
        commands.entity(player_entity).try_insert(PropSocketSynced);
    }
}

fn update_animation_controls(
    mut state: ResMut<ShowcaseState>,
    mut player_char_q: Query<&mut PlayerCharacter>,
    mut q: Query<(
        &mut AnimationPlayer,
        &mut AnimationTransitions,
        &BoundAnimationSet,
    )>,
) {
    let manual_switch = state.dirty_clip_switch;
    state.dirty_clip_switch = false;

    let player_state = player_char_q.single_mut().ok();
    let (cur_anim_state, last_applied, manual_override) = if let Some(ref p) = player_state {
        (p.anim_state, p.last_applied_state, p.manual_override)
    } else {
        (AnimState::Idle, None, true)
    };

    let auto_state_changed = state.control_mode == ControlMode::PlayThirdPerson
        && !manual_override
        && last_applied != Some(cur_anim_state);

    let mut applied_now = false;
    for (mut anim_player, mut transitions, set) in &mut q {
        if set.nodes.is_empty() {
            continue;
        }
        if manual_switch {
            let (_, node) = &set.nodes[state.clip_index % set.nodes.len()];
            let active = transitions
                .play(&mut anim_player, *node, Duration::from_millis(180))
                .repeat();
            if state.anim_paused {
                active.pause();
            } else {
                active.resume();
            }
        } else if auto_state_changed
            && set.role == BoundActorRole::Player
            && let Some((_, node)) = pick_clip_for_state(cur_anim_state, &set.nodes)
        {
            let active = transitions
                .play(&mut anim_player, node, Duration::from_millis(160))
                .repeat();
            if state.anim_paused {
                active.pause();
            } else {
                active.resume();
            }
            applied_now = true;
        }
    }

    if applied_now && let Some(mut p) = player_state {
        p.last_applied_state = Some(cur_anim_state);
    }
}

#[allow(clippy::too_many_arguments)]
fn camera_controller_system(
    time: Res<Time>,
    state: Res<ShowcaseState>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_btn: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    player_q: Query<&Transform, (With<PlayerCharacter>, Without<Camera3d>)>,
    mut cam_q: Query<(&mut Transform, &mut OrbitRig), With<Camera3d>>,
) {
    let Ok((mut tf, mut rig)) = cam_q.single_mut() else {
        return;
    };
    let dt = time.delta_secs();
    let drag_delta = motion.delta;

    match state.control_mode {
        ControlMode::PlayThirdPerson => {
            if mouse_btn.pressed(MouseButton::Left) || mouse_btn.pressed(MouseButton::Right) {
                rig.yaw -= drag_delta.x * 0.007;
                rig.pitch = (rig.pitch + drag_delta.y * 0.007).clamp(-1.25, 1.35);
            }
            let scroll_y = match scroll.unit {
                MouseScrollUnit::Line => scroll.delta.y * 0.65,
                MouseScrollUnit::Pixel => scroll.delta.y * 0.015,
            };
            rig.radius = (rig.radius - scroll_y).clamp(1.5, 60.0);

            if let Ok(p_tf) = player_q.single() {
                let desired = p_tf.translation + Vec3::new(0.0, 1.15, 0.0);
                rig.focus = rig.focus.lerp(desired, (10.0 * dt).min(1.0));
            } else {
                let speed = 6.0 * dt;
                let fwd = Vec3::new(tf.forward().x, 0.0, tf.forward().z).normalize_or_zero();
                let right = Vec3::new(tf.right().x, 0.0, tf.right().z).normalize_or_zero();
                if keys.pressed(KeyCode::KeyW) {
                    rig.focus += fwd * speed;
                }
                if keys.pressed(KeyCode::KeyS) {
                    rig.focus -= fwd * speed;
                }
                if keys.pressed(KeyCode::KeyA) {
                    rig.focus -= right * speed;
                }
                if keys.pressed(KeyCode::KeyD) {
                    rig.focus += right * speed;
                }
            }

            let cos_p = rig.pitch.cos();
            let offset = Vec3::new(
                rig.radius * cos_p * rig.yaw.sin(),
                rig.radius * rig.pitch.sin(),
                rig.radius * cos_p * rig.yaw.cos(),
            );
            *tf = Transform::from_translation(rig.focus + offset).looking_at(rig.focus, Vec3::Y);
        }
        ControlMode::Orbit => {
            if mouse_btn.pressed(MouseButton::Left) || mouse_btn.pressed(MouseButton::Right) {
                rig.yaw -= drag_delta.x * 0.007;
                rig.pitch = (rig.pitch + drag_delta.y * 0.007).clamp(-1.35, 1.35);
            }
            if mouse_btn.pressed(MouseButton::Middle) {
                let right = tf.right();
                let up = tf.up();
                let pan_scale = rig.radius * 0.0015;
                rig.focus += (-right * drag_delta.x + up * drag_delta.y) * pan_scale;
            }
            let scroll_y = match scroll.unit {
                MouseScrollUnit::Line => scroll.delta.y * 0.65,
                MouseScrollUnit::Pixel => scroll.delta.y * 0.015,
            };
            rig.radius = (rig.radius - scroll_y).clamp(1.0, 90.0);

            let speed = 6.0 * dt;
            let fwd = Vec3::new(tf.forward().x, 0.0, tf.forward().z).normalize_or_zero();
            let right = Vec3::new(tf.right().x, 0.0, tf.right().z).normalize_or_zero();
            if keys.pressed(KeyCode::KeyW) {
                rig.focus += fwd * speed;
            }
            if keys.pressed(KeyCode::KeyS) {
                rig.focus -= fwd * speed;
            }
            if keys.pressed(KeyCode::KeyA) {
                rig.focus -= right * speed;
            }
            if keys.pressed(KeyCode::KeyD) {
                rig.focus += right * speed;
            }

            let cos_p = rig.pitch.cos();
            let offset = Vec3::new(
                rig.radius * cos_p * rig.yaw.sin(),
                rig.radius * rig.pitch.sin(),
                rig.radius * cos_p * rig.yaw.cos(),
            );
            *tf = Transform::from_translation(rig.focus + offset).looking_at(rig.focus, Vec3::Y);
        }
        ControlMode::FreeFly => {
            if mouse_btn.pressed(MouseButton::Right) || mouse_btn.pressed(MouseButton::Left) {
                rig.yaw -= drag_delta.x * 0.004;
                rig.pitch = (rig.pitch - drag_delta.y * 0.004).clamp(-1.45, 1.45);
                tf.rotation = Quat::from_euler(EulerRot::YXZ, rig.yaw, rig.pitch, 0.0);
            }
            let mut move_dir = Vec3::ZERO;
            if keys.pressed(KeyCode::KeyW) {
                move_dir += *tf.forward();
            }
            if keys.pressed(KeyCode::KeyS) {
                move_dir -= *tf.forward();
            }
            if keys.pressed(KeyCode::KeyD) {
                move_dir += *tf.right();
            }
            if keys.pressed(KeyCode::KeyA) {
                move_dir -= *tf.right();
            }
            if keys.pressed(KeyCode::KeyE) {
                move_dir += Vec3::Y;
            }
            if keys.pressed(KeyCode::KeyQ) {
                move_dir -= Vec3::Y;
            }
            let mul = if keys.pressed(KeyCode::ShiftLeft) { 2.8 } else { 1.0 };
            tf.translation += move_dir.normalize_or_zero() * 9.0 * mul * dt;
        }
    }
}

fn draw_stage_gizmos(state: Res<ShowcaseState>, mut gizmos: Gizmos) {
    if !state.show_gizmos {
        return;
    }
    gizmos.grid(
        Isometry3d::from_translation(Vec3::new(0.0, 0.01, 0.0))
            * Isometry3d::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        UVec2::new(26, 26),
        Vec2::splat(1.0),
        Color::srgba(0.35, 0.45, 0.62, 0.35),
    );
    gizmos.axes(Transform::IDENTITY, 1.0);
}

type HudButtonHoverQuery<'w, 's> = Query<
    'w,
    's,
    (&'static Hovered, Has<Pressed>, &'static mut BackgroundColor),
    (With<Button>, With<HudButton>),
>;

fn style_hud_buttons(mut buttons: HudButtonHoverQuery<'_, '_>) {
    for (hovered, pressed, mut bg) in &mut buttons {
        *bg = match (pressed, hovered.get()) {
            (true, _) => BackgroundColor(Color::srgb(0.28, 0.56, 0.85)),
            (false, true) => BackgroundColor(Color::srgb(0.23, 0.33, 0.48)),
            (false, false) => BackgroundColor(Color::srgb(0.14, 0.19, 0.27)),
        };
    }
}

fn update_hud_status_text(
    state: Res<ShowcaseState>,
    manifest: Res<AssetManifest>,
    player_q: Query<&PlayerCharacter>,
    bound_anims: Query<&BoundAnimationSet>,
    mut text_q: Query<&mut Text, With<HudStatusText>>,
) {
    let Ok(mut text) = text_q.single_mut() else {
        return;
    };
    let models = combined_models(&manifest);
    let scene_label = manifest
        .scenes
        .get(state.scene_index % manifest.scenes.len().max(1))
        .map(|s| {
            format!(
                "{} ({} meshes, {} tex, {} tris)",
                s.name, s.mesh_count, s.texture_count, s.triangle_count
            )
        })
        .unwrap_or_else(|| "None".to_owned());
    let model_label = models
        .get(state.model_index % models.len().max(1))
        .map(|m| {
            format!(
                "{} ({} nodes, {} mats, {} skins, {} anims)",
                m.name, m.node_count, m.material_count, m.skin_count, m.animation_count
            )
        })
        .unwrap_or_else(|| "None".to_owned());
    let prop_label = if state.prop_attached && !manifest.props.is_empty() {
        manifest.props[state.prop_index % manifest.props.len()].name.as_str()
    } else {
        "Detached"
    };
    let player_ok = player_q.single().ok();
    let player_state = player_ok
        .map(|p| p.anim_state.label())
        .unwrap_or("None");
    let player_set = bound_anims
        .iter()
        .find(|s| s.role == BoundActorRole::Player && !s.nodes.is_empty())
        .or_else(|| bound_anims.iter().find(|s| !s.nodes.is_empty()));
    let active_clip = if let Some(set) = player_set {
        if let Some(p) = player_ok
            && state.control_mode == ControlMode::PlayThirdPerson
            && !p.manual_override
            && let Some((idx, _)) = pick_clip_for_state(p.anim_state, &set.nodes)
        {
            set.nodes[idx].0.as_str()
        } else {
            set.nodes[state.clip_index % set.nodes.len()].0.as_str()
        }
    } else {
        "None"
    };
    let audio_name = manifest
        .audio
        .get(state.audio_index % manifest.audio.len().max(1))
        .map(|a| a.name.as_str())
        .unwrap_or("None");

    let ui_info = if manifest.ui_panels.is_empty() {
        "None".to_owned()
    } else {
        let idx = (state.ui_panel_index % manifest.ui_panels.len()) + 1;
        let name = if state.active_ui_panel_name.is_empty() {
            manifest.ui_panels[state.ui_panel_index % manifest.ui_panels.len()]
                .name
                .as_str()
        } else {
            state.active_ui_panel_name.as_str()
        };
        if state.last_ui_click_label.is_empty() {
            format!("{name} ({idx}/{})", manifest.ui_panels.len())
        } else {
            format!("{name} ({idx}/{}) [{}]", manifest.ui_panels.len(), state.last_ui_click_label)
        }
    };

    **text = format!(
        "Unity {} | {} | Ctrl: {} | State: {} | Scene: {} | Hero: {} | Socket: {} | Clip: {} {} | UI: {} | SFX: {} ({})",
        manifest.unity_version,
        state.mode.label(),
        state.control_mode.label(),
        player_state,
        scene_label,
        model_label,
        prop_label,
        active_clip,
        if state.anim_paused { "(Paused)" } else { "" },
        ui_info,
        audio_name,
        manifest.audio.len(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_panel_artwork_preserves_hit_bounds_and_flat_rotation() {
        let node: UiPanelNodeDto = serde_json::from_str(r#"{
            "name": "RotatedButton",
            "active_in_hierarchy": true,
            "canvas_rect": [40.0, 20.0, 20.0, 40.0],
            "canvas_render_rect": [30.0, 30.0, 40.0, 20.0],
            "canvas_rotation_z_deg": 90.0,
            "rotation_z_deg": -90.0,
            "is_interactive": true,
            "graphic": {"kind": "image", "color": [0.0, 0.0, 0.0, 1.0]},
            "children": [{
                "name": "CounterRotatedArtwork",
                "active_in_hierarchy": true,
                "canvas_rect": [70.0, 20.0, 40.0, 20.0],
                "canvas_render_rect": [70.0, 20.0, 40.0, 20.0],
                "canvas_rotation_z_deg": 0.0,
                "rotation_z_deg": -90.0,
                "graphic": {"kind": "image", "color": [0.0, 0.0, 0.0, 1.0]}
            }, {
                "name": "RotatedText",
                "active_in_hierarchy": true,
                "canvas_rect": [120.0, 20.0, 20.0, 40.0],
                "canvas_render_rect": [110.0, 30.0, 40.0, 20.0],
                "canvas_rotation_z_deg": -90.0,
                "graphic": {"kind": "text", "text": "Rotated label", "color": [1.0, 1.0, 1.0, 1.0], "font_size": 12.0}
            }]
        }"#).expect("affine panel fixture");
        let mut world = World::new();
        let frame = world.spawn(Node::default()).id();
        world.commands().entity(frame).with_children(|parent| {
            spawn_ui_panel_nodes_depth_first(
                parent,
                &node,
                200.0,
                100.0,
                1.0,
                &HashMap::new(),
                &FontSource::sans_serif(),
            );
        });
        world.flush();

        let mut named = world.query::<(Entity, &Name)>();
        let hitbox = named.iter(&world)
            .find(|(_, name)| name.as_str() == "RotatedButton")
            .map(|(entity, _)| entity).expect("logical hitbox");
        let counter_rotated = named.iter(&world)
            .find(|(_, name)| name.as_str() == "CounterRotatedArtwork")
            .map(|(entity, _)| entity).expect("flat descendant artwork");
        let bounds = world.get::<Node>(hitbox).expect("hitbox bounds");
        assert_eq!(bounds.left, Val::Percent(20.0));
        assert_eq!(bounds.top, Val::Percent(20.0));
        assert_eq!(bounds.width, Val::Percent(10.0));
        assert_eq!(bounds.height, Val::Percent(40.0));
        assert_eq!(world.get::<UiTransform>(hitbox).expect("logical transform").rotation, Rot2::IDENTITY);

        let artwork = world.get::<Children>(hitbox).expect("artwork child")[0];
        let artwork_bounds = world.get::<Node>(artwork).expect("unrotated artwork box");
        assert_eq!(artwork_bounds.left, Val::Percent(-50.0));
        assert_eq!(artwork_bounds.top, Val::Percent(25.0));
        assert_eq!(artwork_bounds.width, Val::Percent(200.0));
        assert_eq!(artwork_bounds.height, Val::Percent(50.0));
        assert_eq!(world.get::<UiTransform>(artwork).expect("artwork transform").rotation, Rot2::degrees(90.0));
        assert_eq!(world.get::<ChildOf>(counter_rotated).expect("frame parent").parent(), frame);
        assert_eq!(world.get::<UiTransform>(counter_rotated).expect("cumulative transform").rotation, Rot2::IDENTITY);

        let mut texts = world.query::<(Entity, &Text)>();
        let text = texts.iter(&world).find(|(_, text)| text.0 == "Rotated label")
            .map(|(entity, _)| entity).expect("rotated text artwork");
        let text_bounds = world.get::<Node>(text).expect("text artwork bounds");
        assert_eq!(text_bounds.width, Val::Percent(20.0));
        assert_eq!(text_bounds.height, Val::Percent(20.0));
        assert_eq!(world.get::<UiTransform>(text).expect("text transform").rotation, Rot2::degrees(-90.0));

        let legacy: UiPanelNodeDto = serde_json::from_str(
            r#"{"name":"Legacy", "canvas_rect":[0.0,0.0,40.0,20.0], "rotation_z_deg":-90.0}"#,
        ).expect("legacy panel fixture");
        assert_eq!(legacy.canvas_render_rect, None);
        assert_eq!(ui_panel_artwork_transform(&legacy).rotation, Rot2::degrees(-90.0));
    }

    #[test]
    fn manifest_loads_and_referenced_assets_exist_on_disk() {
        let raw = std::fs::read_to_string("assets/manifest.json")
            .expect("assets/manifest.json must exist alongside the generated Bevy project");
        let manifest: AssetManifest =
            serde_json::from_str(&raw).expect("manifest.json must parse into AssetManifest");

        let total_glbs = manifest.scenes.len() + manifest.characters.len() + manifest.props.len();
        assert!(
            total_glbs > 0 || !manifest.ui_panels.is_empty() || !manifest.runtime_scenes.is_empty(),
            "manifest must reference a GLB, UI panel or runtime scene"
        );

        for scene in &manifest.runtime_scenes {
            let path = std::path::Path::new("assets").join(&scene.asset_path);
            let data = std::fs::read(&path).expect("missing runtime scene");
            let scene: devx_unity_schema::scene::Scene = serde_json::from_slice(&data)
                .expect("invalid runtime scene");
            scene.check().expect("invalid runtime hierarchy");
        }

        for entry in manifest
            .scenes
            .iter()
            .chain(manifest.characters.iter())
            .chain(manifest.props.iter())
        {
            let full = std::path::Path::new("assets").join(&entry.asset_path);
            let bytes = std::fs::read(&full)
                .unwrap_or_else(|_| panic!("missing glb file: {}", full.display()));
            assert!(bytes.starts_with(b"glTF"), "invalid GLB header at {}", full.display());
        }

        for media in manifest
            .audio
            .iter()
            .chain(manifest.fonts.iter())
            .chain(manifest.ui_sprites.iter())
        {
            let full = std::path::Path::new("assets").join(&media.asset_path);
            assert!(full.is_file(), "missing media file: {}", full.display());
        }

        for audio_entry in &manifest.audio {
            let full = std::path::Path::new("assets").join(&audio_entry.asset_path);
            let bytes = std::fs::read(&full)
                .unwrap_or_else(|_| panic!("missing audio file: {}", full.display()));
            let source = bevy::audio::AudioSource {
                bytes: bytes.into(),
            };
            let mut decoder = <bevy::audio::AudioSource as bevy::audio::Decodable>::decoder(&source);
            assert!(
                decoder.next().is_some(),
                "exported audio asset `{}` decoded 0 samples",
                full.display()
            );
        }

        for panel in &manifest.ui_panels {
            let full = std::path::Path::new("assets").join(&panel.asset_path);
            let raw_panel = std::fs::read_to_string(&full)
                .unwrap_or_else(|_| panic!("missing UI panel file: {}", full.display()));
            let doc: UiPanelDoc = serde_json::from_str(&raw_panel)
                .unwrap_or_else(|e| panic!("invalid UI panel json {}: {e}", full.display()));
            for tex in &doc.textures {
                if let Some(ref rel) = tex.asset_path {
                    let tex_full = std::path::Path::new("assets").join(rel);
                    assert!(
                        tex_full.is_file(),
                        "missing UI panel texture file: {}",
                        tex_full.display()
                    );
                }
            }
        }
    }
}
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_crate_package_names() {
        assert_eq!(sanitize_package_name("My Game 2026!"), "my_game_2026_");
        assert_eq!(sanitize_package_name("42abc"), "devx_42abc");
    }

    #[test]
    fn bevy_manifest_roundtrips_ui_panels() {
        let manifest = BevyExportManifest {
            project_name: "demo".into(),
            unity_version: "2022.3.0f1".into(),
            ui_panels: vec![BevyUiPanelEntry {
                name: "SettingPanel".into(),
                sources: Vec::new(),
                asset_path: "ui_panels/setting_panel.json".into(),
                source_bundle: "ui/settingpanel.ab".into(),
                reference_width: 1920.0,
                reference_height: 1080.0,
                node_count: 120,
                graphic_count: 45,
                text_count: 18,
                resolved_texture_count: 10,
                missing_texture_count: 0,
            }],
            ..Default::default()
        };
        let json = serde_json::to_string(&manifest).unwrap();
        let parsed: BevyExportManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.ui_panels.len(), 1);
        assert_eq!(parsed.ui_panels[0].name, "SettingPanel");
        assert_eq!(parsed.ui_panels[0].reference_width, 1920.0);
    }

    #[test]
    fn matches_any_filter_supports_pipe_alternation() {
        let filters = vec!["man_tou | woman_tou".to_owned(), "loginaccout".to_owned()];
        assert!(matches_any_filter("assets/icon/head1/MAN_TOU_3_1.png", &filters));
        assert!(matches_any_filter("ui/loginaccoutpanel.ab", &filters));
        assert!(!matches_any_filter("sound/gunshot.ab", &filters));
        assert!(BevyExportOptions::default().ui_sprite_filters.is_empty());
    }

    #[test]
    fn role_clip_gender_separates_male_and_female_locomotion_paths() {
        assert!(!clip_matches_role_gender(
            "kongshou_zhan_idle01",
            "assets/roles/animations/woman/quanshen/kongshou_zhan_idle01.anim",
            RoleClipGender::Male
        ));
        assert!(clip_matches_role_gender(
            "kongshou_zhan_idle01",
            "assets/roles/animations/woman/quanshen/kongshou_zhan_idle01.anim",
            RoleClipGender::Female
        ));
        assert!(!clip_matches_role_gender(
            "zhan_run_front01",
            "assets/roles/animations/tongyong/xiashen/zhan_run_front01.anim",
            RoleClipGender::Female
        ));
        assert!(clip_matches_role_gender(
            "zhan_run_front01",
            "assets/roles/animations/tongyong/xiashen/zhan_run_front01.anim",
            RoleClipGender::Male
        ));
        assert_eq!(
            role_clip_priority(
                "kongshou_zhan_run_front01",
                "assets/roles/animations/woman/xiashen/kongshou_zhan_run_front01.anim",
                RoleClipGender::Female
            ),
            Some(0)
        );
    }

    #[test]
    fn identical_ui_png_lookup_reuses_canonical_name_without_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let sample = b"PNG_BYTES_A";
        std::fs::create_dir(dir.path().join("ui")).unwrap();
        std::fs::write(dir.path().join("ui/btn_common.png"), sample).unwrap();
        let export = |png: &[u8], path_id: i64| {
            let mut names = Names::new(dir.path(), dir.path()).unwrap();
            let owner = names.owner("atlas.assets", path_id, "btn_common");
            let token = names.add_image("ui", "btn_common", png, owner).unwrap();
            let (resolution, commit) = names
                .finish(&BTreeMap::new(), &HashMap::new(), Unowned::Similar)
                .unwrap();
            commit.commit().unwrap();
            resolution.path(&token)
        };
        assert_eq!(export(sample, 1), "ui/btn_common.png");
        let other = export(b"DIFFERENT_PNG", 2);
        assert!(other.starts_with("ui/btn_common_"), "{other}");
        assert_eq!(std::fs::read(dir.path().join("ui/btn_common.png")).unwrap(), sample);
        assert_eq!(std::fs::read(dir.path().join(other)).unwrap(), b"DIFFERENT_PNG");
    }
}
