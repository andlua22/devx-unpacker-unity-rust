//! Complete Unity scene / prefab hierarchy -> glTF 2.0 binary (`.glb`) exporter.
//!
//! Traverses `GameObject` / `Transform` / `RectTransform` trees across resolved
//! `.ab` bundle dependencies, assembling rigged skeletons (`SkinnedMeshRenderer`),
//! PBR `Material` + `Texture2D` images, and `AnimationClip` keyframes in right-handed
//! glTF 2.0 coordinates ready for Bevy 0.20 (`WorldAssetRoot` / `SceneRoot`).

use crate::animation::{DecodedAnimationClip, TrackProperty, decode_animation_clip, unity_path_crc32};
use crate::material_extras::{
    ShaderFacts, ShaderOfMaterial, ShaderRules, TextureBinding, builtin_shader_name, devx_material,
};
use crate::material::{DecodedMaterial, MaterialAlphaMode, MaterialTextureSlot, decode_material};
use crate::mesh::{DecodedMeshFull, EXTRA_UV_NAMES, decode_mesh_full, pack_glb};
use crate::scene_extract::{
    collect_fallback_clip_refs, extract_lod_group_renderers,
    extract_static_batch_submesh_indices, resolve_scene_root_transforms,
    resolve_standalone_mesh_roots,
};
use crate::texture::{TextureDecodeOptions, decode_texture2d, encode_png};
use crate::{CodecError, CodecResult};
use devx_plugin_api::{AssetRef, DecodedImage};
use devx_unity_schema::{ObjectId, UnboundTrack};
use devx_unity_io::{
    UnityValue, UnityWorkspaceData, extract_bool_field, extract_i32_field, extract_i64_field,
    losses, read_object,
};
use gltf_json as json;
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use json::validation::Checked;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use unity_asset_binary::object::UnityObject;

mod optimized;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TexturePacking {
    Original,
    MetallicGloss,
    OcclusionAlpha,
    SmoothnessAlpha(u8),
    EmissionBlue,
}

impl TexturePacking {
    fn convert(self, rgba: &mut [u8]) {
        if self == Self::Original { return; }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = pixel[3];
            let packed = match self {
                Self::Original => unreachable!(),
                Self::MetallicGloss => [0, 255 - alpha, pixel[0], 255],
                Self::OcclusionAlpha => [alpha, alpha, alpha, 255],
                Self::EmissionBlue => [pixel[2], pixel[2], pixel[2], 255],
                Self::SmoothnessAlpha(scale) => [255, 255 - ((u16::from(alpha) * u16::from(scale) + 127) / 255) as u8, 0, 255],
            };
            pixel.copy_from_slice(&packed);
        }
    }
}

pub type SharedExternalTextureCache = Arc<Mutex<HashMap<(usize, i64, TexturePacking), String>>>;

type UnityRef = (usize, i64);
type MeshCacheKey = (UnityRef, Vec<Option<usize>>, Option<Vec<usize>>);

/// Options controlling what data is embedded in an exported hierarchy `.glb`.
#[derive(Debug, Clone)]
pub struct GltfSceneOptions {
    pub include_textures: bool,
    pub include_materials: bool,
    pub include_skinning: bool,
    pub include_animations: bool,
    pub fallback_unity_version: String,
    /// Optional max edge length (width/height) for embedded PNG textures (`None` = native size).
    pub max_texture_dim: Option<u32>,
    /// Clears root-node translation & rotation for standalone Character/Prop prefabs so they spawn
    /// cleanly centered at origin (`false` preserves full scene world placement).
    pub zero_root_transform: bool,
    /// Excludes `LOD1+` fallback renderers inside `LODGroup` (`class_id == 205`) when `LOD0` exists,
    /// avoiding coplanar Z-fighting in Bevy scenes (`false` preserves all LOD levels).
    pub skip_secondary_lods: bool,
    /// Also exports the `GameObject`s that are inactive below a root, for prefabs whose code
    /// turns them on, such as the upgrade levels of a building part. glTF has no hidden nodes,
    /// so whoever draws the model has to hide them. The hierarchy sidecar has `active_self`.
    pub include_inactive: bool,
    /// Optional shared directory where `.glb` image payloads are written as deduplicated PNG files
    /// (`uri: "textures/<stem>_<hash>.png"`) instead of being duplicated inside every `.glb`.
    pub external_texture_dir: Option<PathBuf>,
    /// Optional separate max dimension applied specifically to terrain `_Control` splat weight maps.
    pub max_control_texture_dim: Option<u32>,
    /// Optional cross-export cache mapping `(file_index, path_id, metallic_gloss)` -> relative URI.
    pub shared_texture_cache: Option<SharedExternalTextureCache>,
    /// Exports only the Transform/bone hierarchy and animations (skipping all Mesh/Skin/Texture payloads).
    pub skeleton_only: bool,
    /// Optional explicit name override for the top-level root node (e.g. `"RoleAnimRoot"`).
    pub root_name_override: Option<String>,
    /// The game's shader names. Without them every material gets the generic approximation.
    pub shader_rules: ShaderRules,
}

impl Default for GltfSceneOptions {
    fn default() -> Self {
        Self {
            include_textures: true,
            include_materials: true,
            include_skinning: true,
            include_animations: true,
            fallback_unity_version: "2021.3.0f1".to_owned(),
            max_texture_dim: None,
            zero_root_transform: false,
            skip_secondary_lods: false,
            include_inactive: false,
            external_texture_dir: None,
            max_control_texture_dim: None,
            shared_texture_cache: None,
            skeleton_only: false,
            root_name_override: None,
            shader_rules: ShaderRules::default(),
        }
    }
}

/// Statistics returned after building a scene/prefab `.glb`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GltfSceneSummary {
    /// Static primitives on emitted transform nodes, indexed by the source Transform.
    #[serde(skip)]
    pub static_primitives: BTreeMap<AssetRef, Vec<(usize,usize,Option<usize>)>>,
    pub node_count: usize,
    pub mesh_count: usize,
    pub material_count: usize,
    pub texture_count: usize,
    pub skin_count: usize,
    pub animation_count: usize,
    pub triangle_count: usize,
    pub bone_names: Vec<String>,
    pub animation_names: Vec<String>,
    /// Meshes, textures and animation clips that are in the glTF buffer. External textures are
    /// reported to [`losses::written`] as their files are written.
    #[serde(skip)]
    pub written: Vec<AssetRef>,
    /// The clips of the glTF animations, in their order.
    #[serde(skip)]
    pub clips: Vec<SceneClip>,
}

/// A clip that is one of the animations of a model.
#[derive(Debug, Clone)]
pub struct SceneClip {
    pub clip: AssetRef,
    /// The Transform tracks of the clip that are not in the model.
    pub unbound_tracks: Vec<UnboundTrack>,
}

/// External `.gltf` bundle output containing JSON text, binary `.bin` buffer, and PNG textures.
#[derive(Debug, Clone)]
pub struct GltfExternalBundle {
    pub gltf_json: String,
    pub bin_bytes: Vec<u8>,
    pub textures: Vec<(String, Vec<u8>)>,
    pub summary: GltfSceneSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GltfEmitMode {
    EmbeddedGlb,
    ExternalFiles,
}

const LOD_REASON: &str = "filter: a LOD1+ renderer; only LOD0 is exported";
const DISABLED_REASON: &str = "filter: its renderer is disabled";

/// The `m_FileID` and `m_PathID` of a non-null `PPtr`.
fn pptr_ids(val: &UnityValue) -> Option<(i32, i64)> {
    let obj = val.as_object()?;
    let pid = obj.get("m_PathID").and_then(extract_i64_field)?;
    let fid = obj.get("m_FileID").and_then(extract_i32_field).unwrap_or(0);
    (pid != 0).then_some((fid, pid))
}

/// One material on its own, for what draws with it outside a glTF model.
#[derive(Debug, Clone)]
pub struct MaterialDocument {
    pub name: String,
    /// The `devx_material` object of the glTF materials.
    pub extra: serde_json::Value,
    /// The textures that its properties hold and that are loaded.
    pub textures: Vec<AssetRef>,
}

/// Reads the `Material` at `material`. A shader or texture that is not loaded gets a loss record.
///
/// # Errors
///
/// When there is no readable `Material` there.
pub fn material_document(
    workspace: &UnityWorkspaceData,
    material: AssetRef,
    opts: &GltfSceneOptions,
) -> CodecResult<MaterialDocument> {
    let missing = |what: &str| CodecError::MalformedData(what.to_owned());
    let mut ctx = GltfBuildCtx::new(workspace, opts, GltfEmitMode::EmbeddedGlb, "");
    let mat_ref = (material.file_index, material.path_id);
    let object = ctx
        .try_read_object(mat_ref)
        .filter(|object| object.class_id() == 21)
        .ok_or_else(|| missing("the material is missing or unreadable"))?;
    let decoded = decode_material(&object)?;
    let shader = ctx.material_shader(mat_ref, &decoded);
    let textures = decoded
        .textures
        .iter()
        .filter_map(|slot| {
            ctx.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
        })
        .map(|(file_index, path_id)| AssetRef {
            file_index,
            path_id,
        })
        .collect();
    let (extra, _) = ctx.material_extras(mat_ref, &object, &decoded, shader.as_ref());
    Ok(MaterialDocument {
        name: decoded.name,
        extra,
        textures,
    })
}

/// Exports one or more Unity hierarchy roots (Prefabs, Transforms, GameObjects,
/// Renderers, AssetBundles, or standalone Meshes) plus optional extra animation clips
/// into a single right-handed `.glb` byte stream.
pub fn export_hierarchy_to_glb(
    workspace: &UnityWorkspaceData,
    roots: &[AssetRef],
    extra_clips: &[AssetRef],
    opts: &GltfSceneOptions,
) -> CodecResult<(Vec<u8>, GltfSceneSummary)> {
    let ctx = build_gltf_scene_core(workspace, roots, extra_clips, opts, GltfEmitMode::EmbeddedGlb, "UnitySceneBuffer")?;
    let summary = build_gltf_summary(&ctx);
    let glb = pack_glb(&ctx.root, ctx.bin)?;
    Ok((glb, summary))
}

/// Exports one or more Unity hierarchy roots into separated `.gltf` JSON + `<bin_stem>.bin`
/// + `textures/*.png` bytes cleanly without duplicating scene assembly logic.
pub fn export_hierarchy_to_gltf_files(
    workspace: &UnityWorkspaceData,
    roots: &[AssetRef],
    extra_clips: &[AssetRef],
    bin_stem: &str,
    opts: &GltfSceneOptions,
) -> CodecResult<GltfExternalBundle> {
    let clean_stem: String = bin_stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') { c } else { '_' })
        .collect();
    let stem = if clean_stem.is_empty() {
        "scene".to_owned()
    } else {
        clean_stem
    };
    let mut ctx = build_gltf_scene_core(
        workspace,
        roots,
        extra_clips,
        opts,
        GltfEmitMode::ExternalFiles,
        &format!("{stem}.bin"),
    )?;
    if let Some(buf) = ctx.root.buffers.first_mut() {
        buf.uri = Some(format!("{stem}.bin"));
    }
    let summary = build_gltf_summary(&ctx);
    let gltf_json = json::serialize::to_string_pretty(&ctx.root)
        .map_err(|e| CodecError::MalformedData(format!("gltf serialize error: {e}")))?;
    Ok(GltfExternalBundle {
        gltf_json,
        bin_bytes: ctx.bin,
        textures: ctx.external_textures,
        summary,
    })
}

/// The nodes an animation track can address on the model of some roots.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ClipTargets {
    // Ordered, so that what is written of them is the same every time.
    hashes: std::collections::BTreeMap<u32, usize>,
    paths: std::collections::BTreeMap<String, usize>,
    root: usize,
    draws: bool,
}

impl ClipTargets {
    /// Whether the hierarchy has something to draw.
    pub const fn draws(&self) -> bool {
        self.draws
    }

    /// Walks the hierarchy of `roots` without reading meshes or textures.
    pub fn of(
        workspace: &UnityWorkspaceData,
        roots: &[AssetRef],
        opts: &GltfSceneOptions,
    ) -> CodecResult<Self> {
        let opts = GltfSceneOptions { skeleton_only: true, ..opts.clone() };
        let mut ctx = GltfBuildCtx::new(workspace, &opts, GltfEmitMode::EmbeddedGlb, "");
        let mut top_nodes = Vec::new();
        for tr_ref in resolve_scene_root_transforms(workspace, roots) {
            if let Some(node) = ctx.build_transform_subtree(tr_ref, true)? {
                top_nodes.push(json::Index::new(node as u32));
            }
        }
        ctx.restore_optimized_hierarchies();
        ctx.index_avatars_if_none();
        let (hashes, paths) = ctx.build_node_path_maps(&top_nodes);
        let root = top_nodes.first().map_or(0, |index: &json::Index<json::Node>| index.value());
        let (hashes, paths) = (hashes.into_iter().collect(), paths.into_iter().collect());
        Ok(Self { hashes, paths, root, draws: ctx.draws })
    }

    /// How many tracks of `clip` address a node below the root. A track of the root itself
    /// binds to every model, so it does not tell one model from another.
    pub fn bound_tracks(&self, clip: &DecodedAnimationClip) -> usize {
        self.bound(
            clip.tracks
                .iter()
                .filter(|track| !track.times.is_empty())
                .map(|track| (track.path_hash, track.path_name.as_deref())),
        )
    }

    /// [`Self::bound_tracks`] of the path hash and path of every track that has keys.
    pub fn bound<'a>(&self, tracks: impl Iterator<Item = (u32, Option<&'a str>)>) -> usize {
        tracks
            .filter_map(|(hash, path)| {
                let by_path = || self.paths.get(path?);
                self.hashes.get(&hash).or_else(by_path)
            })
            .filter(|&&node| node != self.root)
            .count()
    }
}

fn build_gltf_summary(ctx: &GltfBuildCtx<'_>) -> GltfSceneSummary {
    let bone_names: Vec<String> = ctx
        .bone_node_indices
        .iter()
        .filter_map(|idx| ctx.node_names.get(idx).cloned())
        .collect();

    let animation_names: Vec<String> = ctx
        .root
        .animations
        .iter()
        .filter_map(|a| a.name.clone())
        .collect();

    let mut static_primitives = BTreeMap::new();
    for (&(file_index, path_id), &node_index) in &ctx.transform_to_node {
        let node = &ctx.root.nodes[node_index];
        if let Some(mesh) = node.mesh && node.skin.is_none() {
            let parts = ctx.root.meshes[mesh.value()].primitives.iter().enumerate()
                .map(|(i,p)|(mesh.value(),i,p.material.map(|m|m.value()))).collect();
            static_primitives.insert(AssetRef{file_index,path_id},parts);
        }
    }
    GltfSceneSummary {
        static_primitives,
        node_count: ctx.root.nodes.len(),
        mesh_count: ctx.root.meshes.len(),
        material_count: ctx.root.materials.len(),
        texture_count: ctx.root.textures.len(),
        skin_count: ctx.root.skins.len(),
        animation_count: ctx.root.animations.len(),
        triangle_count: ctx.triangle_count,
        bone_names,
        animation_names,
        clips: ctx.clips.clone(),
        written: ctx
            .written
            .iter()
            .map(|&(file_index, path_id)| AssetRef { file_index, path_id })
            .collect(),
    }
}

fn build_gltf_scene_core<'a>(
    workspace: &'a UnityWorkspaceData,
    roots: &[AssetRef],
    extra_clips: &[AssetRef],
    opts: &'a GltfSceneOptions,
    emit_mode: GltfEmitMode,
    buffer_name: &str,
) -> CodecResult<GltfBuildCtx<'a>> {
    let mut ctx = GltfBuildCtx::new(workspace, opts, emit_mode, buffer_name);

    let root_transforms = resolve_scene_root_transforms(workspace, roots);
    if opts.skip_secondary_lods {
        ctx.collect_secondary_lod_renderers(&root_transforms);
    }
    let mut root_node_indices = Vec::new();
    for tr_ref in root_transforms {
        if let Some(node_idx) = ctx.build_transform_subtree(tr_ref, true)? {
            root_node_indices.push(node_idx);
        }
    }

    // Also allow direct export of standalone Mesh roots if no Transform was resolved.
    let mut failed_root = None;
    if root_node_indices.is_empty() {
        for r in resolve_standalone_mesh_roots(workspace, roots) {
            let uref = (r.file_index, r.path_id);
            if let Some(obj) = ctx.try_read_object(uref)
                && obj.class_id() == 43
            {
                // A mesh that fails is left out; `build_gltf_mesh` records it.
                let gltf_mesh = match ctx.build_gltf_mesh(uref, &[], false, None) {
                    Ok(built) => built,
                    Err(e) => {
                        failed_root.get_or_insert(e);
                        continue;
                    }
                };
                let mesh_name = obj.name().unwrap_or_else(|| format!("Mesh_{}", r.path_id));
                let node_idx = ctx.push_node(json::Node {
                    name: Some(mesh_name.clone()),
                    mesh: Some(gltf_mesh.mesh_idx),
                    ..Default::default()
                }, uref, &mesh_name);
                root_node_indices.push(node_idx);
            }
        }
    }

    if root_node_indices.is_empty() {
        return Err(failed_root.unwrap_or_else(|| {
            CodecError::MalformedData(
                "no exportable GameObject, Transform, or Mesh found for selected roots".to_owned(),
            )
        }));
    }

    ctx.write_material_extras();
    ctx.restore_optimized_hierarchies();

    // Bind deferred skins after the entire bone node forest exists.
    ctx.finalize_pending_skins()?;

    // Ensure every scene root lists top-level bones / orphan ancestors safely.
    let mut top_nodes: Vec<json::Index<json::Node>> = Vec::new();
    let mut seen_top = HashSet::new();
    for idx in root_node_indices {
        if seen_top.insert(idx) {
            top_nodes.push(json::Index::new(idx as u32));
        }
    }
    for idx in ctx.extra_scene_roots.clone() {
        if seen_top.insert(idx) {
            top_nodes.push(json::Index::new(idx as u32));
        }
    }

    if opts.zero_root_transform {
        for &top_idx in &top_nodes {
            if let Some(node) = ctx.root.nodes.get_mut(top_idx.value()) {
                node.translation = None;
                // Only strip pure Y-axis turnaround rotations; preserve ±90° X/Z pitch conversions
                // used to map Z-up static vehicle/prop meshes into Y-up glTF space.
                if let Some(q) = node.rotation
                    && q.0[0].abs() < 0.05
                    && q.0[2].abs() < 0.05
                {
                    node.rotation = None;
                }
            }
        }
    }

    // Write computed children arrays onto parent gltf nodes.
    for (parent_idx, kids) in &ctx.node_children {
        if let Some(node) = ctx.root.nodes.get_mut(*parent_idx)
            && !kids.is_empty()
        {
            node.children = Some(kids.iter().map(|&c| json::Index::new(c as u32)).collect());
        }
    }

    // Collect and bake animations into glTF Animation channels.
    if opts.include_animations {
        ctx.build_animations(roots, extra_clips, &top_nodes)?;
    }

    let scene_idx = json::Index::push(
        &mut ctx.root.scenes,
        json::Scene {
            name: Some("UnityHierarchy".to_owned()),
            extensions: None,
            extras: Default::default(),
            nodes: top_nodes,
        },
    );
    ctx.root.scene = Some(scene_idx);

    while !ctx.bin.len().is_multiple_of(4) {
        ctx.bin.push(0);
    }
    if let Some(buf) = ctx.root.buffers.first_mut() {
        buf.byte_length = json::validation::USize64::from(ctx.bin.len());
    } else {
        json::Index::push(
            &mut ctx.root.buffers,
            json::Buffer {
                byte_length: json::validation::USize64::from(ctx.bin.len()),
                name: Some(buffer_name.to_owned()),
                uri: None,
                extensions: None,
                extras: Default::default(),
            },
        );
    }

    Ok(ctx)
}

#[derive(Clone)]
struct CachedMeshGeometry {
    vertex_count: usize,
    pos_acc: json::Index<json::Accessor>,
    norm_acc: json::Index<json::Accessor>,
    uv_acc: json::Index<json::Accessor>,
    /// `TANGENT`, `COLOR_0` and `TEXCOORD_1` to `TEXCOORD_3`, those that the mesh has.
    extra_accs: Vec<(json::mesh::Semantic, json::Index<json::Accessor>)>,
    joints_acc: Option<json::Index<json::Accessor>>,
    weights_acc: Option<json::Index<json::Accessor>>,
    bind_poses_row_major: Vec<[f32; 16]>,
    bone_name_hashes: Vec<u32>,
    submesh_indices: Vec<(json::Index<json::Accessor>, usize)>,
    morph_targets: Vec<json::mesh::MorphTarget>,
    morph_weights: Vec<f32>,
}

struct BuiltGltfMesh {
    mesh_idx: json::Index<json::Mesh>,
    has_skin_attributes: bool,
    bind_poses_row_major: Vec<[f32; 16]>,
    bone_name_hashes: Vec<u32>,
}

struct PendingSkin {
    node_idx: usize,
    mesh_ref: UnityRef,
    bind_poses_row_major: Vec<[f32; 16]>,
    bone_refs: Vec<Option<UnityRef>>,
    /// The bones by path hash, when the renderer has no `bone_refs`.
    bone_hashes: Vec<u32>,
    root_bone_ref: Option<UnityRef>,
}

struct GltfBuildCtx<'a> {
    workspace: &'a UnityWorkspaceData,
    opts: &'a GltfSceneOptions,
    emit_mode: GltfEmitMode,
    external_textures: Vec<(String, Vec<u8>)>,
    used_tex_paths: HashSet<String>,
    root: json::Root,
    bin: Vec<u8>,
    buffer_idx: json::Index<json::Buffer>,

    transform_to_node: HashMap<UnityRef, usize>,
    node_names: HashMap<usize, String>,
    node_children: BTreeMap<usize, Vec<usize>>,
    extra_scene_roots: Vec<usize>,
    visiting_transforms: HashSet<UnityRef>,

    texture_cache: HashMap<(UnityRef, TexturePacking), json::Index<json::Texture>>,
    material_cache: HashMap<UnityRef, json::Index<json::Material>>,
    shader_cache: HashMap<UnityRef, Option<Arc<ShaderFacts>>>,
    pending_material_extras: Vec<PendingMaterialExtras>,
    default_sampler: Option<json::Index<json::texture::Sampler>>,
    mesh_geo_cache: HashMap<UnityRef, CachedMeshGeometry>,
    mesh_mat_cache: HashMap<MeshCacheKey, usize>,

    pending_skins: Vec<PendingSkin>,
    /// Node and Avatar of each Animator whose bones have no Transform.
    optimized_animators: Vec<(usize, UnityRef)>,
    skeletons: Vec<optimized::Skeleton>,
    bone_node_indices: BTreeSet<usize>,
    collected_anim_clips: Vec<UnityRef>,
    avatar_tos: HashMap<u32, String>,
    primary_lod_renderers: HashSet<UnityRef>,
    secondary_lod_renderers: HashSet<UnityRef>,
    triangle_count: usize,
    written: BTreeSet<UnityRef>,
    clips: Vec<SceneClip>,
    /// The hierarchy has an enabled renderer with a mesh, so a model is written for it.
    draws: bool,
}

impl<'a> GltfBuildCtx<'a> {
    fn new(
        workspace: &'a UnityWorkspaceData,
        opts: &'a GltfSceneOptions,
        emit_mode: GltfEmitMode,
        buffer_name: &str,
    ) -> Self {
        let mut root = json::Root {
            asset: json::Asset {
                generator: Some("devx-codecs (DevX Unity Rust Scene Exporter)".to_owned()),
                version: "2.0".to_owned(),
                ..Default::default()
            },
            ..Default::default()
        };
        let buffer_idx = json::Index::push(
            &mut root.buffers,
            json::Buffer {
                byte_length: json::validation::USize64::from(0usize),
                name: Some(buffer_name.to_owned()),
                uri: None,
                extensions: None,
                extras: Default::default(),
            },
        );
        Self {
            workspace,
            opts,
            emit_mode,
            external_textures: Vec::new(),
            used_tex_paths: HashSet::new(),
            root,
            bin: Vec::new(),
            buffer_idx,
            transform_to_node: HashMap::new(),
            node_names: HashMap::new(),
            node_children: BTreeMap::new(),
            extra_scene_roots: Vec::new(),
            visiting_transforms: HashSet::new(),
            texture_cache: HashMap::new(),
            material_cache: HashMap::new(),
            shader_cache: HashMap::new(),
            pending_material_extras: Vec::new(),
            default_sampler: None,
            mesh_geo_cache: HashMap::new(),
            mesh_mat_cache: HashMap::new(),
            pending_skins: Vec::new(),
            optimized_animators: Vec::new(),
            skeletons: Vec::new(),
            bone_node_indices: BTreeSet::new(),
            collected_anim_clips: Vec::new(),
            avatar_tos: HashMap::new(),
            primary_lod_renderers: HashSet::new(),
            secondary_lod_renderers: HashSet::new(),
            triangle_count: 0,
            written: BTreeSet::new(),
            clips: Vec::new(),
            draws: false,
        }
    }

    /// Scans loaded files touched by `root_transforms` for enabled `LODGroup` (`class_id == 205`)
    /// components and records renderers exclusive to `m_LODs[1..]` so only `LOD0` renders.
    fn collect_secondary_lod_renderers(&mut self, root_transforms: &[UnityRef]) {
        let file_indices: BTreeSet<usize> = root_transforms.iter().map(|&(fi, _)| fi).collect();
        for fi in file_indices {
            let Some(loaded) = self.workspace.files.get(fi) else {
                continue;
            };
            let lod_ids: Vec<i64> = loaded
                .file
                .objects
                .iter()
                .filter(|info| info.type_id == 205)
                .map(|info| info.path_id)
                .collect();
            for pid in lod_ids {
                if let Some(obj) = self.try_read_object((fi, pid)) {
                    let (lod0, sec) =
                        extract_lod_group_renderers(self.workspace, fi, obj.class.properties());
                    self.primary_lod_renderers.extend(lod0);
                    self.secondary_lod_renderers.extend(sec);
                }
            }
        }
        for prim in &self.primary_lod_renderers {
            self.secondary_lod_renderers.remove(prim);
        }
    }

    fn is_secondary_lod(&self, comp_ref: UnityRef) -> bool {
        self.opts.skip_secondary_lods
            && self.secondary_lod_renderers.contains(&comp_ref)
            && !self.primary_lod_renderers.contains(&comp_ref)
    }

    fn unity_version_for(&self, file_index: usize) -> &str {
        self.workspace
            .files
            .get(file_index)
            .map(|f| f.file.unity_version.as_str())
            .filter(|v| !v.is_empty() && !v.starts_with("0."))
            .unwrap_or(&self.opts.fallback_unity_version)
    }

    fn lose(&self, uref: UnityRef, class: &str, stage: &str, reason: impl Into<String>) {
        let file = self.workspace.files.get(uref.0).map_or("", |f| f.virtual_path.as_str());
        losses::record(file, uref.1, class, stage, reason);
    }

    fn try_read_object(&self, uref: UnityRef) -> Option<UnityObject> {
        let Some((loaded, info)) = self.workspace.object_info(uref.0, uref.1) else {
            self.lose(uref, "Object", "read", "decode: the referenced object does not exist");
            return None;
        };
        // `read_object` records its own failures.
        read_object(loaded, info).ok()
    }

    /// Resolves a reference the export needs, and records it when its file is not loaded.
    /// `class` is what the field points to.
    fn resolve_pptr(&self, source_file: usize, val: &UnityValue, class: &str) -> Option<UnityRef> {
        let (fid, pid) = pptr_ids(val)?;
        let Some(target_file) = self.workspace.resolve_external_file(source_file, fid) else {
            let reason = "decode: referenced, but this external file is not loaded";
            self.lose_external(source_file, fid, pid, class, reason);
            return None;
        };
        Some((target_file, pid))
    }

    /// Records a reference into a file that is not loaded, under that file's name.
    fn lose_external(&self, source_file: usize, fid: i32, pid: i64, class: &str, reason: &str) {
        let name = self.external_name(source_file, fid);
        losses::record(&name, pid, class, "reference", reason);
    }

    /// What a file that is not loaded is called.
    fn external_name(&self, source_file: usize, fid: i32) -> String {
        match self.workspace.external_file_name(source_file, fid) {
            Some(name) => name.to_owned(),
            None => {
                let file = self.workspace.files.get(source_file).map_or("", |f| f.virtual_path.as_str());
                format!("{file}#m_FileID={fid}")
            }
        }
    }

    /// The id of what a PPtr of `source_file` points at, whether or not its file is loaded.
    fn object_id(&self, source_file: usize, fid: i32, pid: i64) -> ObjectId {
        match self.workspace.resolve_external_file(source_file, fid) {
            Some(file) => {
                let file = self.workspace.files.get(file).map_or("", |f| f.virtual_path.as_str());
                ObjectId::new(file, pid)
            }
            None => ObjectId::new(&self.external_name(source_file, fid), pid),
        }
    }

    fn mesh_hint(&self, mesh: UnityRef, rank: u8, reason: &str) {
        if let Some(file) = self.workspace.files.get(mesh.0) {
            losses::hint(&file.virtual_path, mesh.1, rank, reason);
        }
    }

    /// Notes why the meshes of an inactive subtree are not drawn. Records nothing itself.
    fn hint_hidden_meshes(&self, tr_ref: UnityRef, seen: &mut HashSet<UnityRef>) {
        let read = |uref: UnityRef| {
            let (loaded, info) = self.workspace.object_info(uref.0, uref.1)?;
            read_object(loaded, info).ok()
        };
        if !seen.insert(tr_ref) {
            return;
        }
        let Some(transform) = read(tr_ref) else {
            return;
        };
        let props = transform.class.properties();
        if let Some(go_ref) = props
            .get("m_GameObject")
            .and_then(|v| self.resolve_optional_pptr(tr_ref.0, v))
            && let Some(go) = read(go_ref)
            && let Some(components) = go.class.properties().get("m_Component").and_then(|v| v.as_array())
        {
            for item in components {
                let value = item
                    .as_object()
                    .and_then(|m| m.get("component").or_else(|| m.get("second")))
                    .unwrap_or(item);
                let Some(comp_ref) = self.resolve_optional_pptr(go_ref.0, value) else {
                    continue;
                };
                if let Some(comp) = read(comp_ref)
                    && matches!(comp.class_id(), 33 | 137)
                    && let Some(mesh) = comp
                        .class
                        .properties()
                        .get("m_Mesh")
                        .and_then(|v| self.resolve_optional_pptr(comp_ref.0, v))
                {
                    let reason = "filter: only used under an inactive GameObject";
                    self.mesh_hint(mesh, losses::HINT_RENDERER, reason);
                }
            }
        }
        for child in props.get("m_Children").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(child) = self.resolve_optional_pptr(tr_ref.0, child) {
                self.hint_hidden_meshes(child, seen);
            }
        }
    }

    /// The same for a lookup the export can do without, such as a script name.
    fn resolve_optional_pptr(&self, source_file: usize, val: &UnityValue) -> Option<UnityRef> {
        let (fid, pid) = pptr_ids(val)?;
        Some((self.workspace.resolve_external_file(source_file, fid)?, pid))
    }

    fn build_transform_subtree(
        &mut self,
        tr_ref: UnityRef,
        is_root: bool,
    ) -> CodecResult<Option<usize>> {
        if let Some(&existing) = self.transform_to_node.get(&tr_ref) {
            return Ok(Some(existing));
        }
        if !self.visiting_transforms.insert(tr_ref) {
            // Cycle guard on malformed hierarchies.
            self.lose(tr_ref, "Transform", "hierarchy", "decode: the Transform hierarchy has a cycle");
            return Ok(None);
        }

        let Some(tr_obj) = self.try_read_object(tr_ref) else {
            self.visiting_transforms.remove(&tr_ref);
            return Ok(None);
        };
        let props = tr_obj.class.properties();

        let (t, r, s) = extract_local_trs_rh(props);

        let mut node_name = format!("Transform_{}", tr_ref.1);
        let mut go_components = Vec::new();
        if let Some(go_ref) = props
            .get("m_GameObject")
            .and_then(|v| self.resolve_pptr(tr_ref.0, v, "GameObject"))
            && let Some(go_obj) = self.try_read_object(go_ref)
        {
            if !is_root
                && !self.opts.include_inactive
                && go_obj
                    .class
                    .properties()
                    .get("m_IsActive")
                    .and_then(extract_bool_field)
                    .is_some_and(|active| !active)
            {
                if losses::active() {
                    self.hint_hidden_meshes(tr_ref, &mut HashSet::new());
                }
                self.visiting_transforms.remove(&tr_ref);
                return Ok(None);
            }
            if let Some(n) = go_obj
                .class
                .properties()
                .get("m_Name")
                .and_then(|v| v.as_str())
                && !n.is_empty()
            {
                node_name = n.to_owned();
            }
            if let Some(arr) = go_obj
                .class
                .properties()
                .get("m_Component")
                .and_then(|v| v.as_array())
            {
                for item in arr {
                    let comp_val = item
                        .as_object()
                        .and_then(|m| m.get("component").or_else(|| m.get("second")))
                        .unwrap_or(item);
                    if let Some(comp_ref) = self.resolve_pptr(go_ref.0, comp_val, "Component") {
                        go_components.push(comp_ref);
                    }
                }
            }
        }

        if is_root
            && let Some(ref override_name) = self.opts.root_name_override
            && !override_name.is_empty()
        {
            node_name = override_name.clone();
        }

        let node_idx = self.push_node(
            json::Node {
                name: Some(node_name.clone()),
                translation: t,
                rotation: r.map(json::scene::UnitQuaternion),
                scale: s,
                ..Default::default()
            },
            tr_ref,
            &node_name,
        );

        // Attach MeshFilter+MeshRenderer, SkinnedMeshRenderer, Animator, Animation.
        self.process_gameobject_components(node_idx, &go_components)?;

        // Traverse child transforms cleanly.
        let mut child_refs = Vec::new();
        if let Some(children) = props.get("m_Children").and_then(|v| v.as_array()) {
            for item in children {
                if let Some(c_ref) = self.resolve_pptr(tr_ref.0, item, "Transform") {
                    child_refs.push(c_ref);
                }
            }
        }
        let mut child_indices = Vec::new();
        for c_ref in child_refs {
            if let Some(c_idx) = self.build_transform_subtree(c_ref, false)? {
                child_indices.push(c_idx);
            }
        }
        if !child_indices.is_empty() {
            self.node_children.entry(node_idx).or_default().extend(child_indices);
        }

        self.visiting_transforms.remove(&tr_ref);
        Ok(Some(node_idx))
    }

    fn ensure_transform_chain_in_scene(&mut self, tr_ref: UnityRef) -> CodecResult<Option<usize>> {
        if let Some(&idx) = self.transform_to_node.get(&tr_ref) {
            return Ok(Some(idx));
        }
        let Some(tr_obj) = self.try_read_object(tr_ref) else {
            return Ok(None);
        };
        let props = tr_obj.class.properties();
        let father_ref = props
            .get("m_Father")
            .and_then(|v| self.resolve_pptr(tr_ref.0, v, "Transform"));

        let parent_idx = if let Some(f_ref) = father_ref {
            if self.visiting_transforms.contains(&f_ref) {
                None
            } else {
                self.visiting_transforms.insert(tr_ref);
                let p = self.ensure_transform_chain_in_scene(f_ref)?;
                self.visiting_transforms.remove(&tr_ref);
                p
            }
        } else {
            None
        };

        let (t, r, s) = extract_local_trs_rh(props);
        let mut node_name = format!("Bone_{}", tr_ref.1);
        if let Some(go_ref) = props
            .get("m_GameObject")
            .and_then(|v| self.resolve_pptr(tr_ref.0, v, "GameObject"))
            && let Some(go_obj) = self.try_read_object(go_ref)
            && let Some(n) = go_obj
                .class
                .properties()
                .get("m_Name")
                .and_then(|v| v.as_str())
            && !n.is_empty()
        {
            node_name = n.to_owned();
        }

        let node_idx = self.push_node(
            json::Node {
                name: Some(node_name.clone()),
                translation: t,
                rotation: r.map(json::scene::UnitQuaternion),
                scale: s,
                ..Default::default()
            },
            tr_ref,
            &node_name,
        );

        if let Some(p_idx) = parent_idx {
            self.node_children.entry(p_idx).or_default().push(node_idx);
        } else {
            self.extra_scene_roots.push(node_idx);
        }
        Ok(Some(node_idx))
    }

    fn push_node(&mut self, node: json::Node, tr_ref: UnityRef, name: &str) -> usize {
        let idx = self.root.nodes.len();
        self.root.nodes.push(node);
        self.transform_to_node.insert(tr_ref, idx);
        self.node_names.insert(idx, name.to_owned());
        idx
    }

    fn process_gameobject_components(
        &mut self,
        node_idx: usize,
        comp_refs: &[UnityRef],
    ) -> CodecResult<()> {
        let mut mf_mesh: Option<UnityRef> = None;
        let mut mr_mats: Option<Vec<Option<UnityRef>>> = None;
        let mut mr_enabled = true;
        let mut mr_submesh_subset: Option<Vec<usize>> = None;
        let mut mr_batch_root_ref: Option<UnityRef> = None;
        let mut mr_hidden = None;

        for &comp_ref in comp_refs {
            let Some(comp_obj) = self.try_read_object(comp_ref) else {
                continue;
            };
            let props = comp_obj.class.properties();
            match comp_obj.class_id() {
                205 => {
                    if self.opts.skip_secondary_lods {
                        let (lod0, sec) =
                            extract_lod_group_renderers(self.workspace, comp_ref.0, props);
                        self.primary_lod_renderers.extend(lod0);
                        self.secondary_lod_renderers.extend(sec);
                    }
                }
                33 => {
                    // MeshFilter
                    if let Some(m_ref) = props
                        .get("m_Mesh")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "Mesh"))
                    {
                        mf_mesh = Some(m_ref);
                    }
                }
                64 | 199 => {
                    // MeshCollider and ParticleSystemRenderer meshes are not drawn.
                    if let Some(m_ref) = props
                        .get("m_Mesh")
                        .and_then(|v| self.resolve_optional_pptr(comp_ref.0, v))
                    {
                        let reason = if comp_obj.class_id() == 64 {
                            "filter: a MeshCollider mesh is not drawn"
                        } else {
                            "filter: a particle renderer's mesh is not drawn"
                        };
                        self.mesh_hint(m_ref, losses::HINT_USE, reason);
                    }
                }
                23 => {
                    // MeshRenderer
                    let secondary = self.is_secondary_lod(comp_ref);
                    mr_enabled = !secondary
                        && props
                            .get("m_Enabled")
                            .and_then(extract_bool_field)
                            .unwrap_or(true);
                    if !mr_enabled {
                        mr_hidden = Some(if secondary { LOD_REASON } else { DISABLED_REASON });
                    }
                    mr_mats = Some(self.read_material_list(comp_ref.0, props));
                    mr_submesh_subset = extract_static_batch_submesh_indices(props);
                    mr_batch_root_ref = props
                        .get("m_StaticBatchRoot")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "Transform"));
                }
                137 => {
                    // SkinnedMeshRenderer
                    let secondary = self.is_secondary_lod(comp_ref);
                    let enabled = !secondary
                        && props
                            .get("m_Enabled")
                            .and_then(extract_bool_field)
                            .unwrap_or(true);
                    if !enabled
                        && let Some(m_ref) = props
                            .get("m_Mesh")
                            .and_then(|v| self.resolve_optional_pptr(comp_ref.0, v))
                    {
                        let reason = if secondary { LOD_REASON } else { DISABLED_REASON };
                        self.mesh_hint(m_ref, losses::HINT_RENDERER, reason);
                    }
                    let has_mesh = props
                        .get("m_Mesh")
                        .and_then(|v| self.resolve_optional_pptr(comp_ref.0, v))
                        .is_some();
                    self.draws |= enabled && has_mesh;
                    if !enabled || self.opts.skeleton_only {
                        continue;
                    }
                    if let Some(m_ref) = props
                        .get("m_Mesh")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "Mesh"))
                    {
                        let mats = self.read_material_list(comp_ref.0, props);
                        // A mesh that fails is left out; `build_gltf_mesh` records it.
                        let Ok(built) =
                            self.build_gltf_mesh(m_ref, &mats, self.opts.include_skinning, None)
                        else {
                            continue;
                        };
                        let bind_poses_row_major = built.bind_poses_row_major.clone();
                        self.attach_mesh_to_node(node_idx, built.mesh_idx);

                        if self.opts.include_skinning && built.has_skin_attributes {
                            let bone_refs = props
                                .get("m_Bones")
                                .and_then(|v| v.as_array())
                                .map(|arr| {
                                    arr.iter()
                                        .map(|item| self.resolve_pptr(comp_ref.0, item, "Transform"))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            let root_bone_ref = props
                                .get("m_RootBone")
                                .and_then(|v| self.resolve_pptr(comp_ref.0, v, "Transform"));
                            // An optimised hierarchy has no bone Transforms.
                            let bone_hashes = if bone_refs.is_empty() {
                                built.bone_name_hashes
                            } else {
                                Vec::new()
                            };
                            if !bone_refs.is_empty() || !bone_hashes.is_empty() {
                                self.pending_skins.push(PendingSkin {
                                    node_idx,
                                    mesh_ref: m_ref,
                                    bind_poses_row_major,
                                    bone_refs,
                                    bone_hashes,
                                    root_bone_ref,
                                });
                            }
                        }
                    }
                }
                95 => {
                    // Animator -> m_Avatar + m_Controller
                    if let Some(avatar_ref) = props
                        .get("m_Avatar")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "Avatar"))
                    {
                        self.collect_avatar_tos(avatar_ref);
                        if props.get("m_HasTransformHierarchy").and_then(extract_bool_field) == Some(false) {
                            self.optimized_animators.push((node_idx, avatar_ref));
                        }
                    }
                    if let Some(ctrl_ref) = props
                        .get("m_Controller")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "AnimatorController"))
                    {
                        self.collect_clips_from_controller(ctrl_ref);
                    }
                }
                111 => {
                    // Legacy Animation component
                    if let Some(c_ref) = props
                        .get("m_Animation")
                        .and_then(|v| self.resolve_pptr(comp_ref.0, v, "AnimationClip"))
                    {
                        self.collected_anim_clips.push(c_ref);
                    }
                    if let Some(arr) = props.get("m_Animations").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(c_ref) = self.resolve_pptr(comp_ref.0, item, "AnimationClip") {
                                self.collected_anim_clips.push(c_ref);
                            }
                        }
                    }
                }
                114 => {
                    // MonoBehaviour: preserve `AutoRotation` axis/speed in RH glTF coordinates.
                    let is_auto_rotation = props
                        .get("m_Script")
                        .and_then(|v| self.resolve_optional_pptr(comp_ref.0, v))
                        .and_then(|s_ref| self.try_read_object(s_ref))
                        .and_then(|s_obj| {
                            s_obj
                                .class
                                .properties()
                                .get("m_ClassName")
                                .and_then(|v| v.as_str())
                                .map(|n| n == "AutoRotation")
                        })
                        .unwrap_or(false)
                        || (props.contains_key("Speed")
                            && (props.contains_key("X")
                                || props.contains_key("Y")
                                || props.contains_key("Z")));
                    if is_auto_rotation
                        && let (Some(x), Some(y), Some(z), Some(speed)) = (
                            props.get("X").and_then(extract_unity_bool_flag),
                            props.get("Y").and_then(extract_unity_bool_flag),
                            props.get("Z").and_then(extract_unity_bool_flag),
                            props
                                .get("Speed")
                                .and_then(UnityValue::as_f64)
                                .map(|v| v as f32),
                        )
                        && let Some((axis, rh_speed)) =
                            unity_auto_rotation_to_gltf_rh(x, y, z, speed)
                    {
                        let unity_enabled = props
                            .get("m_Enabled")
                            .and_then(extract_unity_bool_flag)
                            .unwrap_or(true);
                        self.attach_node_auto_rotation_extra(
                            node_idx,
                            axis,
                            rh_speed,
                            unity_enabled,
                        );
                    }
                }
                _ => {}
            }
        }

        if let Some(m_ref) = mf_mesh {
            if let Some(reason) = mr_hidden {
                self.mesh_hint(m_ref, losses::HINT_RENDERER, reason);
            } else if mr_mats.is_none() {
                let reason = "filter: its MeshFilter has no MeshRenderer";
                self.mesh_hint(m_ref, losses::HINT_USE, reason);
            }
        }

        self.draws |= mf_mesh.is_some() && mr_enabled && mr_mats.is_some();

        // Only export MeshFilter when an active MeshRenderer is present (skip invisible
        // MeshFilter + MeshCollider / unrendered helper GameObjects).
        if !self.opts.skeleton_only
            && let Some(m_ref) = mf_mesh
            && mr_enabled
            && let Some(mats) = mr_mats
            // A mesh that fails is left out; `build_gltf_mesh` records it.
            && let Ok(built) =
                self.build_gltf_mesh(m_ref, &mats, false, mr_submesh_subset.as_deref())
        {
            if mr_submesh_subset.is_some() {
                // Static-batched geometry already encodes world/`m_StaticBatchRoot` vertex positions.
                // Place it on an identity node so the local Transform does not double-transform it.
                let batch_name = format!(
                    "{}_StaticBatch",
                    self.node_names
                        .get(&node_idx)
                        .map(String::as_str)
                        .unwrap_or("Mesh")
                );
                let batch_idx = self.root.nodes.len();
                self.root.nodes.push(json::Node {
                    name: Some(batch_name),
                    mesh: Some(built.mesh_idx),
                    ..Default::default()
                });
                if let Some(root_ref) = mr_batch_root_ref
                    && let Some(root_idx) = self.ensure_transform_chain_in_scene(root_ref)?
                {
                    self.node_children
                        .entry(root_idx)
                        .or_default()
                        .push(batch_idx);
                } else {
                    self.extra_scene_roots.push(batch_idx);
                }
            } else {
                self.attach_mesh_to_node(node_idx, built.mesh_idx);
            }
        }

        Ok(())
    }

    fn attach_node_auto_rotation_extra(
        &mut self,
        node_idx: usize,
        axis: [f32; 3],
        rh_speed: f32,
        unity_enabled: bool,
    ) {
        let Some(node) = self.root.nodes.get_mut(node_idx) else {
            return;
        };
        let payload = json!({
            "axis": axis,
            "speed_deg_per_frame": rh_speed,
            "unity_enabled": unity_enabled,
        });
        let mut obj = node
            .extras
            .as_ref()
            .and_then(|raw| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw.get()).ok())
            .unwrap_or_default();
        obj.insert("devx_auto_rotation".to_owned(), payload);
        if let Ok(raw) = json::extras::RawValue::from_string(serde_json::Value::Object(obj).to_string()) {
            node.extras = Some(raw);
        }
    }

    fn attach_mesh_to_node(&mut self, node_idx: usize, mesh_idx: json::Index<json::Mesh>) {
        if let Some(node) = self.root.nodes.get_mut(node_idx)
            && node.mesh.is_none()
        {
            node.mesh = Some(mesh_idx);
            return;
        }
        // If a single GameObject somehow had both MeshRenderer + SkinnedMeshRenderer, spawn a child node.
        let child_idx = self.root.nodes.len();
        self.root.nodes.push(json::Node {
            name: Some(format!("Renderer_{child_idx}")),
            mesh: Some(mesh_idx),
            ..Default::default()
        });
        self.node_children.entry(node_idx).or_default().push(child_idx);
    }

    fn read_material_list(
        &self,
        source_file: usize,
        props: &indexmap::IndexMap<String, UnityValue>,
    ) -> Vec<Option<UnityRef>> {
        props
            .get("m_Materials")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| self.resolve_pptr(source_file, item, "Material"))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn build_gltf_mesh(
        &mut self,
        mesh_ref: UnityRef,
        mat_refs: &[Option<UnityRef>],
        want_skin: bool,
        submesh_subset: Option<&[usize]>,
    ) -> CodecResult<BuiltGltfMesh> {
        let built = self.build_gltf_mesh_parts(mesh_ref, mat_refs, want_skin, submesh_subset);
        match &built {
            Ok(_) => {
                self.written.insert(mesh_ref);
            }
            Err(e) => self.lose(mesh_ref, "Mesh", "mesh", format!("decode: {e}")),
        }
        built
    }

    fn build_gltf_mesh_parts(
        &mut self,
        mesh_ref: UnityRef,
        mat_refs: &[Option<UnityRef>],
        want_skin: bool,
        submesh_subset: Option<&[usize]>,
    ) -> CodecResult<BuiltGltfMesh> {
        let mut gltf_mats: Vec<Option<usize>> = Vec::with_capacity(mat_refs.len());
        if self.opts.include_materials {
            for mr in mat_refs {
                let idx = if let Some(r) = mr {
                    self.get_or_create_material(*r).map(|i| i.value())
                } else {
                    None
                };
                gltf_mats.push(idx);
            }
        } else {
            gltf_mats.resize(mat_refs.len(), None);
        }

        let geo = if let Some(cached) = self.mesh_geo_cache.get(&mesh_ref) {
            cached.clone()
        } else {
            let (loaded, info) = self.workspace.object_info(mesh_ref.0, mesh_ref.1).ok_or_else(|| {
                CodecError::MalformedData(format!(
                    "Mesh {} missing from file #{}",
                    mesh_ref.1, mesh_ref.0
                ))
            })?;
            let mesh_obj = read_object(loaded, info)
                .map_err(|e| CodecError::MalformedData(format!("Mesh {}: {e}", mesh_ref.1)))?;
            let ver = self.unity_version_for(mesh_ref.0).to_owned();
            let decoded = decode_mesh_full(&mesh_obj, &ver, &self.workspace.streams)?;
            let cached = self.upload_mesh_geometry(&decoded, mesh_ref)?;
            self.mesh_geo_cache.insert(mesh_ref, cached.clone());
            cached
        };

        let use_skin = want_skin
            && geo.joints_acc.is_some()
            && geo.weights_acc.is_some()
            && !geo.bind_poses_row_major.is_empty();

        let subset_key = submesh_subset.map(<[usize]>::to_vec);
        let cache_key = (mesh_ref, gltf_mats.clone(), subset_key);
        if let Some(&existing_mesh_idx) = self.mesh_mat_cache.get(&cache_key) {
            return Ok(BuiltGltfMesh {
                mesh_idx: json::Index::new(existing_mesh_idx as u32),
                has_skin_attributes: use_skin,
                bind_poses_row_major: geo.bind_poses_row_major.clone(),
                bone_name_hashes: geo.bone_name_hashes.clone(),
            });
        }

        let mut base_attrs = BTreeMap::new();
        base_attrs.insert(Checked::Valid(json::mesh::Semantic::Positions), geo.pos_acc);
        base_attrs.insert(Checked::Valid(json::mesh::Semantic::Normals), geo.norm_acc);
        base_attrs.insert(Checked::Valid(json::mesh::Semantic::TexCoords(0)), geo.uv_acc);
        for (semantic, acc) in &geo.extra_accs {
            base_attrs.insert(Checked::Valid(semantic.clone()), *acc);
        }
        if use_skin
            && let (Some(j_acc), Some(w_acc)) = (geo.joints_acc, geo.weights_acc)
        {
            base_attrs.insert(Checked::Valid(json::mesh::Semantic::Joints(0)), j_acc);
            base_attrs.insert(Checked::Valid(json::mesh::Semantic::Weights(0)), w_acc);
        }

        let targets_opt = (!geo.morph_targets.is_empty()).then(|| geo.morph_targets.clone());
        let weights_opt = (!geo.morph_weights.is_empty()).then(|| geo.morph_weights.clone());

        let selected: Vec<(json::Index<json::Accessor>, usize)> = match submesh_subset {
            Some(subset) => subset
                .iter()
                .filter_map(|&idx| {
                    let submesh = geo.submesh_indices.get(idx).copied();
                    if submesh.is_none() {
                        let reason = format!("decode: static batch submesh {idx} does not exist");
                        self.lose(mesh_ref, "Mesh", "mesh", reason);
                    }
                    submesh
                })
                .collect(),
            None => geo.submesh_indices.clone(),
        };
        let mut primitives = Vec::with_capacity(selected.len());
        for (sub_i, (idx_acc, idx_count)) in selected.iter().enumerate() {
            let mat_idx = gltf_mats
                .get(sub_i)
                .copied()
                .flatten()
                .or_else(|| gltf_mats.last().copied().flatten())
                .map(|i| json::Index::new(i as u32));
            primitives.push(json::mesh::Primitive {
                attributes: base_attrs.clone(),
                extensions: None,
                extras: Default::default(),
                indices: Some(*idx_acc),
                material: mat_idx,
                mode: Checked::Valid(json::mesh::Mode::Triangles),
                targets: targets_opt.clone(),
            });
            self.triangle_count += idx_count / 3;
        }

        let mesh_name = self
            .try_read_object(mesh_ref)
            .and_then(|o| o.name())
            .unwrap_or_else(|| format!("Mesh_{}", mesh_ref.1));
        let mesh_idx = json::Index::push(
            &mut self.root.meshes,
            json::Mesh {
                name: Some(mesh_name),
                extensions: None,
                extras: Default::default(),
                primitives,
                weights: weights_opt,
            },
        );
        self.mesh_mat_cache.insert(cache_key, mesh_idx.value());

        let _ = geo.vertex_count;
        Ok(BuiltGltfMesh {
            mesh_idx,
            has_skin_attributes: use_skin,
            bind_poses_row_major: geo.bind_poses_row_major,
            bone_name_hashes: geo.bone_name_hashes,
        })
    }

    fn upload_mesh_geometry(
        &mut self,
        decoded: &DecodedMeshFull,
        mesh_ref: UnityRef,
    ) -> CodecResult<CachedMeshGeometry> {
        let base = &decoded.base;
        if base.positions.is_empty() || base.indices.is_empty() {
            return Err(CodecError::MalformedData(format!(
                "Mesh '{}' has empty geometry",
                base.name
            )));
        }

        // Convert Unity left-handed vertex coordinates & UVs to glTF right-handed space:
        // Position/Normal: [-x, y, z]
        // UV0: [u, 1.0 - v] (Unity V=0 is bottom; glTF & PNG V=0 is top)
        let mut min_pos = [f32::INFINITY; 3];
        let mut max_pos = [f32::NEG_INFINITY; 3];
        let pos_off = self.align_bin_4();
        for p in &base.positions {
            let rh = [-p[0], p[1], p[2]];
            for axis in 0..3 {
                min_pos[axis] = min_pos[axis].min(rh[axis]);
                max_pos[axis] = max_pos[axis].max(rh[axis]);
                self.bin.extend_from_slice(&rh[axis].to_le_bytes());
            }
        }
        let pos_len = self.bin.len() - pos_off;
        let pos_view = self.push_buffer_view(pos_off, pos_len, Some(json::buffer::Target::ArrayBuffer));
        let pos_acc = self.push_accessor(
            pos_view,
            base.positions.len(),
            json::accessor::ComponentType::F32,
            json::accessor::Type::Vec3,
            Some(json!(min_pos)),
            Some(json!(max_pos)),
        );

        let norm_off = self.align_bin_4();
        for n in &base.normals {
            let mut rh = [-n[0], n[1], n[2]];
            let len = (rh[0] * rh[0] + rh[1] * rh[1] + rh[2] * rh[2]).sqrt();
            if len > 1e-6 {
                rh[0] /= len;
                rh[1] /= len;
                rh[2] /= len;
            } else {
                rh = [0.0, 1.0, 0.0];
            }
            for f in rh {
                self.bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let norm_len = self.bin.len() - norm_off;
        let norm_view =
            self.push_buffer_view(norm_off, norm_len, Some(json::buffer::Target::ArrayBuffer));
        let norm_acc = self.push_accessor(
            norm_view,
            base.normals.len(),
            json::accessor::ComponentType::F32,
            json::accessor::Type::Vec3,
            None,
            None,
        );

        let uv_off = self.align_bin_4();
        for uv in &base.uvs {
            let gltf_uv = [uv[0], 1.0 - uv[1]];
            for f in gltf_uv {
                self.bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        let uv_len = self.bin.len() - uv_off;
        let uv_view = self.push_buffer_view(uv_off, uv_len, Some(json::buffer::Target::ArrayBuffer));
        let uv_acc = self.push_accessor(
            uv_view,
            base.uvs.len(),
            json::accessor::ComponentType::F32,
            json::accessor::Type::Vec2,
            None,
            None,
        );

        let extra_accs = self.upload_extra_attributes(decoded, mesh_ref);

        let (joints_acc, weights_acc, bind_poses_row_major) = if let Some(skin) = &decoded.skin {
            let bp = skin.bind_poses_row_major.clone();
            if skin.joints.len() == base.positions.len()
                && skin.weights.len() == base.positions.len()
            {
                let max_joint = bp.len().saturating_sub(1).min(u16::MAX as usize) as u16;
                let j_off = self.align_bin_4();
                for j in &skin.joints {
                    for &idx in j {
                        let clamped = if bp.is_empty() { idx } else { idx.min(max_joint) };
                        self.bin.extend_from_slice(&clamped.to_le_bytes());
                    }
                }
                let j_len = self.bin.len() - j_off;
                let j_view = self.push_buffer_view(
                    j_off,
                    j_len,
                    Some(json::buffer::Target::ArrayBuffer),
                );
                let j_acc = self.push_accessor(
                    j_view,
                    skin.joints.len(),
                    json::accessor::ComponentType::U16,
                    json::accessor::Type::Vec4,
                    None,
                    None,
                );

                let w_off = self.align_bin_4();
                for w in &skin.weights {
                    for f in w {
                        self.bin.extend_from_slice(&f.to_le_bytes());
                    }
                }
                let w_len = self.bin.len() - w_off;
                let w_view = self.push_buffer_view(
                    w_off,
                    w_len,
                    Some(json::buffer::Target::ArrayBuffer),
                );
                let w_acc = self.push_accessor(
                    w_view,
                    skin.weights.len(),
                    json::accessor::ComponentType::F32,
                    json::accessor::Type::Vec4,
                    None,
                    None,
                );
                (Some(j_acc), Some(w_acc), bp)
            } else {
                let reason = format!(
                    "decode: {} joints and {} weights for {} vertices, so the skin is dropped",
                    skin.joints.len(),
                    skin.weights.len(),
                    base.positions.len()
                );
                self.lose(mesh_ref, "Mesh", "skin", reason);
                (None, None, bp)
            }
        } else {
            (None, None, Vec::new())
        };

        // Upload triangle indices per submesh with flipped winding `(i0, i2, i1)` because X was mirrored.
        let mut submesh_indices = Vec::new();
        let slices = if base.submeshes.is_empty() {
            vec![devx_plugin_api::SubMeshSlice {
                first_index: 0,
                index_count: base.indices.len() as u32,
                topology: 0,
            }]
        } else {
            base.submeshes.clone()
        };

        for slice in slices {
            let start = slice.first_index as usize;
            let end = start.saturating_add(slice.index_count as usize).min(base.indices.len());
            let tri_len = end.saturating_sub(start) / 3 * 3;
            if tri_len == 0 {
                if slice.index_count > 0 {
                    let reason = format!(
                        "decode: submesh at index {start} with {} indices has no triangle",
                        slice.index_count
                    );
                    self.lose(mesh_ref, "Mesh", "mesh", reason);
                }
                continue;
            }
            let raw = &base.indices[start..end];
            let idx_off = self.align_bin_4();
            for tri in raw[..tri_len].as_chunks::<3>().0 {
                self.bin.extend_from_slice(&tri[0].to_le_bytes());
                self.bin.extend_from_slice(&tri[2].to_le_bytes());
                self.bin.extend_from_slice(&tri[1].to_le_bytes());
            }
            let byte_len = self.bin.len() - idx_off;
            let idx_view = self.push_buffer_view(
                idx_off,
                byte_len,
                Some(json::buffer::Target::ElementArrayBuffer),
            );
            let idx_acc = self.push_accessor(
                idx_view,
                tri_len,
                json::accessor::ComponentType::U32,
                json::accessor::Type::Scalar,
                None,
                None,
            );
            submesh_indices.push((idx_acc, tri_len));
        }

        let mut morph_targets = Vec::new();
        let mut morph_weights = Vec::new();
        let vcount = base.positions.len();
        for bs in &decoded.blend_shapes {
            if bs.vertex_indices.is_empty() {
                continue;
            }
            let mut dense_dp = vec![[0.0f32; 3]; vcount];
            let mut dense_dn = vec![[0.0f32; 3]; vcount];
            for k in 0..bs.vertex_indices.len().min(bs.position_deltas.len()) {
                let vi = bs.vertex_indices[k] as usize;
                if vi >= vcount {
                    continue;
                }
                let dp = bs.position_deltas[k];
                dense_dp[vi] = [-dp[0], dp[1], dp[2]];
                if bs.has_normals && let Some(dn) = bs.normal_deltas.get(k) {
                    dense_dn[vi] = [-dn[0], dn[1], dn[2]];
                }
            }
            let mut min_d = [f32::INFINITY; 3];
            let mut max_d = [f32::NEG_INFINITY; 3];
            let dp_off = self.align_bin_4();
            for d in &dense_dp {
                for axis in 0..3 {
                    min_d[axis] = min_d[axis].min(d[axis]);
                    max_d[axis] = max_d[axis].max(d[axis]);
                    self.bin.extend_from_slice(&d[axis].to_le_bytes());
                }
            }
            let dp_len = self.bin.len() - dp_off;
            let dp_view = self.push_buffer_view(dp_off, dp_len, Some(json::buffer::Target::ArrayBuffer));
            let dp_acc = self.push_accessor(
                dp_view,
                vcount,
                json::accessor::ComponentType::F32,
                json::accessor::Type::Vec3,
                Some(json!(min_d)),
                Some(json!(max_d)),
            );

            let dn_acc = if bs.has_normals {
                let dn_off = self.align_bin_4();
                for n in &dense_dn {
                    for f in n {
                        self.bin.extend_from_slice(&f.to_le_bytes());
                    }
                }
                let dn_len = self.bin.len() - dn_off;
                let dn_view =
                    self.push_buffer_view(dn_off, dn_len, Some(json::buffer::Target::ArrayBuffer));
                Some(self.push_accessor(
                    dn_view,
                    vcount,
                    json::accessor::ComponentType::F32,
                    json::accessor::Type::Vec3,
                    None,
                    None,
                ))
            } else {
                None
            };

            morph_targets.push(json::mesh::MorphTarget {
                positions: Some(dp_acc),
                normals: dn_acc,
                tangents: None,
            });
            morph_weights.push(bs.default_weight);
        }

        Ok(CachedMeshGeometry {
            vertex_count: base.positions.len(),
            bone_name_hashes: decoded.skin.as_ref().map(|skin| skin.bone_name_hashes.clone()).unwrap_or_default(),
            pos_acc,
            norm_acc,
            uv_acc,
            extra_accs,
            joints_acc,
            weights_acc,
            bind_poses_row_major,
            submesh_indices,
            morph_targets,
            morph_weights,
        })
    }

    /// Writes the tangents, colours and UV1 to UV3 that `decoded` has, in glTF coordinates.
    fn upload_extra_attributes(
        &mut self,
        decoded: &DecodedMeshFull,
        mesh_ref: UnityRef,
    ) -> Vec<(json::mesh::Semantic, json::Index<json::Accessor>)> {
        use json::accessor::Type;
        use json::mesh::Semantic;

        let base = &decoded.base;
        let vcount = base.positions.len();
        let mut out = Vec::new();
        if !decoded.dropped_attributes.is_empty() {
            let reason = format!(
                "decode: {} could not be read for every vertex, so left out",
                decoded.dropped_attributes.join(", ")
            );
            self.lose(mesh_ref, "Mesh", "mesh", reason);
        }

        // Accessors cannot hold NaN or infinity, so those are replaced and recorded.
        let mut non_finite = Vec::new();
        if decoded.tangents.len() == vcount {
            if decoded.tangents.as_flattened().iter().any(|f| !f.is_finite()) {
                non_finite.push("tangents");
            }
            let tangents = decoded.tangents.iter().zip(&base.normals);
            let tangents = tangents.map(|(&tangent, &normal)| gltf_tangent(tangent, normal));
            let acc = self.push_vertex_floats(tangents.collect(), Type::Vec4);
            out.push((Semantic::Tangents, acc));
        }
        if decoded.colors.len() == vcount {
            let mut colors = decoded.colors.clone();
            if zero_non_finite(&mut colors) {
                non_finite.push("colours");
            }
            // glTF colours are linear factors in 0..=1.
            let colors = colors.iter().map(|c| c.map(|f| f.clamp(0.0, 1.0)));
            let acc = self.push_vertex_floats(colors.collect(), Type::Vec4);
            out.push((Semantic::Colors(0), acc));
        }
        // glTF numbers UV sets without gaps, so a set below a stored one is written as zeros,
        // like a missing UV0.
        let sets = decoded
            .extra_uvs
            .iter()
            .rposition(|uvs| uvs.len() == vcount)
            .map_or(0, |last| last + 1);
        for (set, uvs) in (1..).zip(&decoded.extra_uvs[..sets]) {
            let flipped = if uvs.len() == vcount {
                let mut flipped: Vec<_> = uvs.iter().map(|&[u, v]| [u, 1.0 - v]).collect();
                if zero_non_finite(&mut flipped) {
                    non_finite.push(EXTRA_UV_NAMES[usize::try_from(set - 1).unwrap_or(0)]);
                }
                flipped
            } else {
                vec![[0.0; 2]; vcount]
            };
            let acc = self.push_vertex_floats(flipped, Type::Vec2);
            out.push((Semantic::TexCoords(set), acc));
        }
        if !non_finite.is_empty() {
            let reason = format!(
                "decode: {} held NaN or infinity, which were replaced",
                non_finite.join(", ")
            );
            self.lose(mesh_ref, "Mesh", "mesh", reason);
        }
        out
    }

    /// Appends one `f32` vertex attribute with `N` components per vertex.
    fn push_vertex_floats<const N: usize>(
        &mut self,
        values: Vec<[f32; N]>,
        type_: json::accessor::Type,
    ) -> json::Index<json::Accessor> {
        let off = self.align_bin_4();
        for f in values.as_flattened() {
            self.bin.extend_from_slice(&f.to_le_bytes());
        }
        let len = self.bin.len() - off;
        let view = self.push_buffer_view(off, len, Some(json::buffer::Target::ArrayBuffer));
        let component = json::accessor::ComponentType::F32;
        self.push_accessor(view, values.len(), component, type_, None, None)
    }

    fn finalize_pending_skins(&mut self) -> CodecResult<()> {
        let skins = std::mem::take(&mut self.pending_skins);
        for ps in skins {
            let mut bones = Vec::with_capacity(ps.bone_refs.len());
            for b_opt in &ps.bone_refs {
                bones.push(if let Some(b_ref) = *b_opt {
                    self.ensure_transform_chain_in_scene(b_ref)?
                } else {
                    None
                });
            }
            if !ps.bone_hashes.is_empty() {
                let skeleton = self.skeleton_above(ps.node_idx);
                bones = ps
                    .bone_hashes
                    .iter()
                    .map(|hash| skeleton.and_then(|s| s.bones.get(hash).copied()))
                    .collect();
            }
            let mut joint_indices = Vec::with_capacity(bones.len());
            let mut unresolved = 0usize;
            for resolved in bones {
                if let Some(j_idx) = resolved {
                    self.bone_node_indices.insert(j_idx);
                    joint_indices.push(json::Index::new(j_idx as u32));
                } else {
                    unresolved += 1;
                    // Fall back cleanly to the skinned mesh node itself so glTF indices remain valid.
                    joint_indices.push(json::Index::new(ps.node_idx as u32));
                }
            }
            if unresolved > 0 {
                let reason = format!(
                    "decode: {unresolved} of {} bones did not resolve",
                    joint_indices.len()
                );
                self.lose(ps.mesh_ref, "Mesh", "skin", reason);
            }
            if joint_indices.is_empty() || unresolved == joint_indices.len() {
                continue;
            }

            let skeleton = ps
                .root_bone_ref
                .and_then(|r| self.ensure_transform_chain_in_scene(r).ok().flatten())
                .map(|i| json::Index::new(i as u32));

            // Upload inverseBindMatrices (column-major f32x16 converted via S * M * S).
            let ibm_off = self.align_bin_4();
            for j_slot in 0..joint_indices.len() {
                let row_major = ps
                    .bind_poses_row_major
                    .get(j_slot)
                    .copied()
                    .unwrap_or([
                        1.0, 0.0, 0.0, 0.0,
                        0.0, 1.0, 0.0, 0.0,
                        0.0, 0.0, 1.0, 0.0,
                        0.0, 0.0, 0.0, 1.0,
                    ]);
                let col_major_rh = unity_bindpose_row_major_to_gltf_col_major(&row_major);
                for f in col_major_rh {
                    self.bin.extend_from_slice(&f.to_le_bytes());
                }
            }
            let ibm_len = self.bin.len() - ibm_off;
            let ibm_view = self.push_buffer_view(ibm_off, ibm_len, None);
            let ibm_acc = self.push_accessor(
                ibm_view,
                joint_indices.len(),
                json::accessor::ComponentType::F32,
                json::accessor::Type::Mat4,
                None,
                None,
            );

            let skin_idx = json::Index::push(
                &mut self.root.skins,
                json::Skin {
                    name: Some(format!("Skin_{}", ps.mesh_ref.1)),
                    inverse_bind_matrices: Some(ibm_acc),
                    joints: joint_indices,
                    skeleton,
                    extensions: None,
                    extras: Default::default(),
                },
            );
            if let Some(node) = self.root.nodes.get_mut(ps.node_idx) {
                node.skin = Some(skin_idx);
            }
        }
        Ok(())
    }

    fn get_or_create_material(&mut self, mat_ref: UnityRef) -> Option<json::Index<json::Material>> {
        if let Some(&idx) = self.material_cache.get(&mat_ref) {
            return Some(idx);
        }
        let Some((loaded, info)) = self.workspace.object_info(mat_ref.0, mat_ref.1) else {
            let reason = "decode: the referenced material does not exist";
            self.lose(mat_ref, "Material", "material", reason);
            return None;
        };
        let mat_obj = read_object(loaded, info).ok()?;
        if mat_obj.class_id() != 21 {
            let reason = format!("decode: class {} is not a Material", mat_obj.class_id());
            self.lose(mat_ref, mat_obj.class_name(), "material", reason);
            return None;
        }
        let decoded: DecodedMaterial = decode_material(&mat_obj)
            .inspect_err(|e| self.lose(mat_ref, "Material", "material", format!("decode: {e}")))
            .ok()?;
        // Why a texture of this material is not written, unless a slot below takes it.
        for slot in decoded.textures.iter().filter(|slot| slot.texture_path_id != 0) {
            if let Some(file) = self.workspace.resolve_external_file(mat_ref.0, slot.texture_file_id)
                && let Some(loaded) = self.workspace.files.get(file)
            {
                let property = &slot.property_name;
                let reason = format!("filter: a material holds it in `{property}`, which is not exported");
                let file = &loaded.virtual_path;
                losses::hint(file, slot.texture_path_id, losses::HINT_USE, &reason);
            }
        }
        let shader = self.material_shader(mat_ref, &decoded);
        let shader_name = shader.as_ref().and_then(|shader| shader.name.as_deref());
        let terrain = self.export_terrain_layer_metadata(mat_ref, &decoded, shader_name);
        let rules = &self.opts.shader_rules;
        let listed = |names: &[String]| shader_name.is_some_and(|name| names.iter().any(|n| n == name));
        let simple = listed(&rules.simple_lit);
        let diffuse = listed(&rules.diffuse);
        let base_smoothness = simple && decoded.find_float(&["_BaseMapAlphaAsSmoothness"]).unwrap_or(0.0) > 0.0;
        let spec = decoded.find_color(&["_SpecColor"]).unwrap_or([0.5; 4]);
        let normal_slot = if simple {
            (!base_smoothness && decoded.valid_keywords.iter().any(|keyword| keyword == "_NORMALMAP"))
                .then(|| decoded.find_texture_slot(&["_NSMap"])).flatten()
        } else { decoded.normal_slot() };
        let base_color = decoded.base_color();
        let metallic = decoded.metallic_factor();
        let mut roughness = decoded.roughness_factor();

        let base_color_texture = if self.opts.include_textures {
            decoded.albedo_slot().and_then(|slot| {
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
                    .and_then(|tref| self.get_or_create_texture(tref, TexturePacking::Original))
                    .map(|idx| self.texture_info(idx, slot))
            })
        } else {
            None
        };

        let metallic_roughness_texture = if self.opts.include_textures {
            let smooth_slot = if base_smoothness { decoded.albedo_slot() } else { normal_slot.filter(|_| simple) };
            let source = smooth_slot.map(|slot| (slot, TexturePacking::SmoothnessAlpha((spec[3].clamp(0., 1.) * 255.).round() as u8)))
                .or_else(|| decoded.metallic_gloss_slot().map(|slot| (slot, TexturePacking::MetallicGloss)));
            source.and_then(|(slot, packing)| {
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
                    .and_then(|tref| self.get_or_create_texture(tref, packing))
                    .inspect(|_| { if matches!(packing, TexturePacking::SmoothnessAlpha(_)) { roughness = 1.0; } })
                    .map(|idx| self.texture_info(idx, slot))
            })
        } else {
            None
        };

        let normal_texture = if self.opts.include_textures {
            normal_slot.and_then(|slot| {
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
                    .and_then(|tref| self.get_or_create_texture(tref, TexturePacking::Original))
                    .map(|idx| json::material::NormalTexture {
                        index: idx,
                        scale: decoded.find_float(&["_BumpScale"]).unwrap_or(1.0),
                        tex_coord: 0,
                        extensions: self.texture_transform(slot).map(|others| {
                            json::extensions::material::NormalTexture { others }
                        }),
                        extras: Default::default(),
                    })
            })
        } else {
            None
        };

        let occlusion_texture = if simple && !base_smoothness && self.opts.include_textures && decoded.alpha_mode() == MaterialAlphaMode::Opaque {
            decoded.albedo_slot().and_then(|slot| {
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
                    .and_then(|tref| self.get_or_create_texture(tref, TexturePacking::OcclusionAlpha))
                    .map(|index| json::material::OcclusionTexture {
                        index,
                        strength: json::material::StrengthFactor(1.0),
                        tex_coord: 0,
                        extensions: self.texture_transform(slot).map(|others| {
                            json::extensions::material::OcclusionTexture { others }
                        }),
                        extras: Default::default(),
                    })
            })
        } else { None };
        let in_blue = shader.as_ref().and_then(|shader| shader.facts.as_ref()).is_some_and(|facts| facts.emission_in_blue);
        let glow = if in_blue { decoded.emissive_color_by_alpha() } else { decoded.emissive_color() };
        let emission_active = !simple && !diffuse && decoded.has_active_emission() && (!in_blue || glow.is_some());
        let emission_packing = if in_blue { TexturePacking::EmissionBlue } else { TexturePacking::Original };
        let emissive_texture = if self.opts.include_textures && emission_active {
            decoded.emission_slot().and_then(|slot| {
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
                    .and_then(|tref| self.get_or_create_texture(tref, emission_packing))
                    .map(|idx| self.texture_info(idx, slot))
            })
        } else {
            None
        };

        let (alpha_mode, alpha_cutoff) = match decoded.alpha_mode() {
            MaterialAlphaMode::Opaque => (Checked::Valid(json::material::AlphaMode::Opaque), None),
            MaterialAlphaMode::Mask { cutoff } => (
                Checked::Valid(json::material::AlphaMode::Mask),
                Some(json::material::AlphaCutoff(cutoff)),
            ),
            MaterialAlphaMode::Blend => (Checked::Valid(json::material::AlphaMode::Blend), None),
        };

        let emissive_factor = json::material::EmissiveFactor(if emission_active {
            glow.unwrap_or([1.0, 1.0, 1.0])
        } else {
            [0.0, 0.0, 0.0]
        });

        let extensions = (simple || diffuse).then(|| {
            use json::extensions::material::{Material, Specular, SpecularColorFactor, SpecularFactor};
            let name = "KHR_materials_specular";
            if !self.root.extensions_used.iter().any(|used| used == name) { self.root.extensions_used.push(name.into()); }
            let color = [spec[0], spec[1], spec[2]].map(|value| value.clamp(0.0, 1.0));
            let factor = if diffuse || decoded.find_float(&["_SpecularHighlights"]) == Some(0.0) { 0.0 } else { color.into_iter().fold(0.0, f32::max) };
            Material { specular: Some(Specular { specular_factor: SpecularFactor(factor), specular_color_factor: SpecularColorFactor(color.map(|value| value / factor.max(0.0001)).map(|value| value.min(1.0))), ..Default::default() }), ..Default::default() }
        });
        let double_sided = decoded.double_sided();
        let mut extras = serde_json::Map::new();
        if let Some(terrain) = terrain {
            extras.insert("devx_terrain".to_owned(), terrain);
        } else if simple || diffuse {
            extras.insert("devx_surface_shader".to_owned(), json!(shader_name));
        }
        let (generic, textures) = self.material_extras(mat_ref, &mat_obj, &decoded, shader.as_ref());
        extras.insert("devx_material".to_owned(), generic);
        let st = self.raw_texture_st(mat_ref, &decoded);
        if !st.is_empty() {
            extras.insert("devx_texture_st".to_owned(), st.into());
        }
        let mat_idx = json::Index::push(
            &mut self.root.materials,
            json::Material {
                name: Some(decoded.name),
                alpha_cutoff,
                alpha_mode,
                double_sided,
                pbr_metallic_roughness: json::material::PbrMetallicRoughness {
                    base_color_factor: json::material::PbrBaseColorFactor(base_color),
                    base_color_texture,
                    metallic_factor: json::material::StrengthFactor(metallic),
                    roughness_factor: json::material::StrengthFactor(roughness),
                    metallic_roughness_texture,
                    extensions: None,
                    extras: Default::default(),
                },
                normal_texture,
                occlusion_texture,
                emissive_texture,
                emissive_factor,
                extensions,
                extras: Default::default(),
            },
        );
        self.pending_material_extras.push(PendingMaterialExtras {
            material: mat_idx.value(),
            extras,
            textures,
        });
        self.material_cache.insert(mat_ref, mat_idx);
        Some(mat_idx)
    }

    /// Writes the extras of every material. It runs after all of them are made, so that
    /// `devx_material` can name the textures that a later material added to the file.
    fn write_material_extras(&mut self) {
        for mut pending in std::mem::take(&mut self.pending_material_extras) {
            let slots = pending
                .extras
                .get_mut("devx_material")
                .and_then(|generic| generic.get_mut("textures"));
            if let Some(slots) = slots {
                for (property, texture) in &pending.textures {
                    let key = (*texture, TexturePacking::Original);
                    if let Some(index) = self.texture_cache.get(&key)
                        && let Some(slot) = slots.get_mut(property)
                    {
                        slot["index"] = json!(index.value());
                    }
                }
            }
            if let Some(material) = self.root.materials.get_mut(pending.material) {
                let text = serde_json::Value::Object(pending.extras).to_string();
                material.extras = json::extras::RawValue::from_string(text).ok();
            }
        }
    }

    /// Retains native TerrainMeshBase layer textures and shader scalars for a per-fragment
    /// renderer. A control map is blend data, never an albedo image. Keeping originals avoids
    /// flattening 40-90 repeated tiles into a low-resolution whole-chunk texture.
    fn export_terrain_layer_metadata(&mut self, mat_ref: UnityRef, material: &DecodedMaterial, shader_name: Option<&str>) -> Option<serde_json::Value> {
        if !self.opts.include_textures { return None; }
        let rules = self.opts.shader_rules.terrain.as_ref()?;
        let control_slot = material.find_texture_slot(&["_Control"])?;
        let control_ref = self.resolve_material_tex_pptr(mat_ref.0, control_slot.texture_file_id, control_slot.texture_path_id)?;
        let shader_name: String = shader_name.map(str::to_owned).unwrap_or_else(|| {
            let active_splats = (0..4)
                .filter(|&i| {
                    let key = format!("_Splat{i}");
                    material
                        .find_texture_slot(&[&key])
                        .is_some_and(|s| s.texture_path_id != 0)
                })
                .count();
            rules.assumed_name(active_splats)
        });
        let max_layer_slots = rules.layers_of(&shader_name)?;
        let control = self.get_or_create_texture_ext(control_ref, TexturePacking::Original, true)?;
        let control_uri = self.root.textures.get(control.value())
            .and_then(|t| self.root.images.get(t.source.value()))
            .and_then(|img| img.uri.clone());
        let mut layers = Vec::new();
        for index in 0..max_layer_slots {
            let name = format!("_Splat{index}");
            let Some(slot) = material.find_texture_slot(&[&name]) else {
                continue;
            };
            let Some(texture_ref) =
                self.resolve_material_tex_pptr(mat_ref.0, slot.texture_file_id, slot.texture_path_id)
            else {
                continue;
            };
            let Some(texture) = self.get_or_create_texture(texture_ref, TexturePacking::Original) else {
                continue;
            };
            let layer_uri = self.root.textures.get(texture.value())
                .and_then(|t| self.root.images.get(t.source.value()))
                .and_then(|img| img.uri.clone());
            let normal_name = format!("_Splat{index}_Normal");
            let normal = material.find_texture_slot(&[&normal_name]).and_then(|s| {
                self.resolve_material_tex_pptr(mat_ref.0, s.texture_file_id, s.texture_path_id)
                    .and_then(|r| self.get_or_create_texture(r, TexturePacking::Original))
            });
            layers.push(json!({
                "texture": texture.value(),
                "uri": layer_uri,
                "normal_texture": normal.map(|n| n.value()),
                "scale": material.find_float(&[&format!("_Splat{index}_S")]).unwrap_or(1.0),
                "smoothness": material.find_float(&[&format!("_Splat{index}_Smoothness")]).unwrap_or(0.5),
                "source_property": name,
            }));
        }
        if layers.is_empty() {
            return None;
        }
        Some(json!({
            "version": 1,
            "shader": shader_name,
            "control_texture": control.value(),
            "control_uri": control_uri,
            "control_st": [control_slot.scale[0], control_slot.scale[1], control_slot.offset[0], control_slot.offset[1]],
            "normal_enabled": material.valid_keywords.iter().any(|k| k == "_NORMALMAP"),
            "layers": layers,
        }))
    }

    /// The `devx_texture_st` extra: `m_Scale` and `m_Offset`, as Unity stores them, of every slot
    /// that has tiling or an offset, bound or not. A slot that is not listed has neither.
    fn raw_texture_st(&self, mat_ref: UnityRef, material: &DecodedMaterial) -> serde_json::Map<String, serde_json::Value> {
        let mut st = serde_json::Map::new();
        let mut non_finite = Vec::new();
        for slot in material.textures.iter().filter(|slot| has_texture_st(slot)) {
            if is_finite_st(slot) {
                st.insert(slot.property_name.clone(), json!({"scale": slot.scale, "offset": slot.offset}));
            } else {
                non_finite.push(slot.property_name.as_str());
            }
        }
        if !non_finite.is_empty() {
            let reason = format!(
                "decode: the tiling of {} held NaN or infinity and was left out",
                non_finite.join(", ")
            );
            self.lose(mat_ref, "Material", "material", reason);
        }
        st
    }

    /// The `KHR_texture_transform` of a texture that `slot` binds, or `None` without tiling or
    /// offset.
    ///
    /// Unity samples `uv * scale + offset` with V = 0 at the bottom. UVs and images are both
    /// flipped on export, so in glTF the same texel is at
    /// `uv * scale + [offset.x, 1 - scale.y - offset.y]`.
    fn texture_transform(&mut self, slot: &MaterialTextureSlot) -> Option<serde_json::Map<String, serde_json::Value>> {
        if !has_texture_st(slot) || !is_finite_st(slot) {
            return None;
        }
        let name = "KHR_texture_transform";
        if !self.root.extensions_used.iter().any(|used| used == name) {
            self.root.extensions_used.push(name.into());
        }
        // Raw JSON for all three kinds of texture info: the typed field of `texture::Info` would
        // write `"texCoord": null`, and normal and occlusion textures have no typed field.
        let offset = [slot.offset[0], 1.0 - slot.scale[1] - slot.offset[1]];
        let transform = json!({"offset": offset, "scale": slot.scale});
        Some([(name.to_owned(), transform)].into_iter().collect())
    }

    /// A base-colour, metallic-roughness or emissive texture, with the transform of its slot.
    fn texture_info(&mut self, index: json::Index<json::Texture>, slot: &MaterialTextureSlot) -> json::texture::Info {
        json::texture::Info {
            index,
            tex_coord: 0,
            extensions: self.texture_transform(slot).map(|others| {
                json::extensions::texture::Info { others, ..Default::default() }
            }),
            extras: Default::default(),
        }
    }

    /// The shader of a material: from its object, or by path id for one of
    /// `unity_builtin_extra`, which bundles refer to without carrying it.
    fn material_shader(&mut self, mat_ref: UnityRef, material: &DecodedMaterial) -> Option<MaterialShader> {
        let (fid, pid) = (material.shader_file_id, material.shader_path_id);
        if pid == 0 {
            return None;
        }
        let file = self.workspace.resolve_external_file(mat_ref.0, fid);
        let path = match file {
            Some(file) => self.workspace.files.get(file).map(|f| f.virtual_path.clone()),
            None => self.workspace.external_file_name(mat_ref.0, fid).map(str::to_owned),
        };
        let builtin = path
            .filter(|path| is_builtin_extra(path))
            .and_then(|_| builtin_shader_name(pid));
        let facts = file.and_then(|file| self.shader_facts((file, pid)));
        if file.is_none() && builtin.is_none() {
            let reason = "decode: referenced, but this external file is not loaded, so the shader's name is unknown";
            self.lose_external(mat_ref.0, fid, pid, "Shader", reason);
        }
        let name = facts
            .as_ref()
            .and_then(|facts| facts.name.clone())
            .or_else(|| builtin.map(str::to_owned));
        Some(MaterialShader { id: self.object_id(mat_ref.0, fid, pid), name, facts })
    }

    fn shader_facts(&mut self, shader: UnityRef) -> Option<Arc<ShaderFacts>> {
        if let Some(facts) = self.shader_cache.get(&shader) {
            return facts.clone();
        }
        let facts = self.try_read_object(shader).map(|object| Arc::new(ShaderFacts::read(&object)));
        self.shader_cache.insert(shader, facts.clone());
        facts
    }

    /// The `devx_material` extra of a material, without texture indices, and the object that
    /// each of its texture properties holds.
    fn material_extras(
        &self,
        mat_ref: UnityRef,
        object: &UnityObject,
        material: &DecodedMaterial,
        shader: Option<&MaterialShader>,
    ) -> (serde_json::Value, Vec<(String, UnityRef)>) {
        let mut loaded = Vec::new();
        let textures: Vec<TextureBinding<'_>> = material
            .textures
            .iter()
            .map(|slot| {
                let (fid, pid) = (slot.texture_file_id, slot.texture_path_id);
                if pid != 0
                    && let Some(file) = self.workspace.resolve_external_file(mat_ref.0, fid)
                {
                    loaded.push((slot.property_name.clone(), (file, pid)));
                }
                let texture = (pid != 0).then(|| self.object_id(mat_ref.0, fid, pid));
                TextureBinding { slot, texture }
            })
            .collect();
        let shader = shader.map(|shader| ShaderOfMaterial {
            id: shader.id.clone(),
            name: shader.name.as_deref(),
            facts: shader.facts.as_deref(),
        });
        let source = self.object_id(mat_ref.0, 0, mat_ref.1);
        let (extra, non_finite) = devx_material(source, object, material, shader.as_ref(), &textures);
        if !non_finite.is_empty() {
            let reason = format!(
                "decode: {} held NaN or infinity and was written as null",
                non_finite.join(", ")
            );
            self.lose(mat_ref, "Material", "material", reason);
        }
        (extra, loaded)
    }

    fn resolve_material_tex_pptr(
        &self,
        source_file: usize,
        file_id: i32,
        path_id: i64,
    ) -> Option<UnityRef> {
        if path_id == 0 {
            return None;
        }
        let Some(f) = self.workspace.resolve_external_file(source_file, file_id) else {
            let reason = "missing-texture: referenced, but this external file is not loaded";
            self.lose_external(source_file, file_id, path_id, "Texture2D", reason);
            return None;
        };
        Some((f, path_id))
    }

    fn get_or_create_texture(
        &mut self,
        tex_ref: UnityRef,
        packing: TexturePacking,
    ) -> Option<json::Index<json::Texture>> {
        self.get_or_create_texture_ext(tex_ref, packing, false)
    }

    fn get_or_create_texture_ext(
        &mut self,
        tex_ref: UnityRef,
        packing: TexturePacking,
        is_control: bool,
    ) -> Option<json::Index<json::Texture>> {
        let key = (tex_ref, packing);
        if let Some(&idx) = self.texture_cache.get(&key) {
            return Some(idx);
        }

        let cache_key = (tex_ref.0, tex_ref.1, packing);
        if self.emit_mode == GltfEmitMode::EmbeddedGlb
            && self.opts.external_texture_dir.is_some()
            && let Some(ref shared_cache) = self.opts.shared_texture_cache
            && let Ok(guard) = shared_cache.lock()
            && let Some(rel_uri) = guard.get(&cache_key).cloned()
        {
            drop(guard);
            self.written_external_texture(tex_ref, &rel_uri);
            let tex_obj = self.try_read_object(tex_ref);
            let tex_name = tex_obj
                .as_ref()
                .and_then(UnityObject::name)
                .unwrap_or_else(|| format!("Texture_{}", tex_ref.1));
            let image_idx = json::Index::push(
                &mut self.root.images,
                json::Image {
                    name: Some(tex_name.clone()),
                    buffer_view: None,
                    mime_type: None,
                    uri: Some(rel_uri),
                    extensions: None,
                    extras: Default::default(),
                },
            );
            let sampler_idx = tex_obj
                .as_ref()
                .map(|o| self.texture_sampler(o))
                .unwrap_or_else(|| self.ensure_default_sampler());
            let tex_idx = json::Index::push(
                &mut self.root.textures,
                json::Texture {
                    name: Some(tex_name),
                    sampler: Some(sampler_idx),
                    source: image_idx,
                    extensions: None,
                    extras: Default::default(),
                },
            );
            self.texture_cache.insert(key, tex_idx);
            return Some(tex_idx);
        }

        let Some((loaded, info)) = self.workspace.object_info(tex_ref.0, tex_ref.1) else {
            let reason = "missing-texture: the referenced texture does not exist";
            self.lose(tex_ref, "Texture2D", "texture", reason);
            return None;
        };
        let tex_obj = read_object(loaded, info).ok()?;
        if tex_obj.class_id() != 28 {
            let reason = format!("missing-texture: class {} is not exported as a texture", tex_obj.class_id());
            self.lose(tex_ref, tex_obj.class_name(), "texture", reason);
            return None;
        }
        let ver = self.unity_version_for(tex_ref.0).to_owned();
        let mut decoded: DecodedImage = decode_texture2d(
            &tex_obj,
            &ver,
            &self.workspace.streams,
            TextureDecodeOptions {
                flip_vertical: true,
                ..Default::default()
            },
        )
        .inspect_err(|e| self.lose(tex_ref, "Texture2D", "texture", format!("decode: {e}")))
        .ok()?;

        packing.convert(&mut decoded.rgba8);

        let effective_max_dim = if is_control {
            self.opts.max_control_texture_dim.or(self.opts.max_texture_dim)
        } else {
            self.opts.max_texture_dim
        };
        if let Some(max_dim) = effective_max_dim
            && max_dim > 0
            && (decoded.width > max_dim || decoded.height > max_dim)
            && let Some(buf) = RgbaImage::from_raw(decoded.width, decoded.height, decoded.rgba8.clone())
        {
            let reason = format!(
                "cap: {}x{} downscaled to fit {max_dim} px",
                decoded.width, decoded.height
            );
            self.lose(tex_ref, "Texture2D", "texture", reason);
            let dyn_img = DynamicImage::ImageRgba8(buf);
            let resized = dyn_img.resize(max_dim, max_dim, FilterType::Triangle).to_rgba8();
            decoded.width = resized.width();
            decoded.height = resized.height();
            decoded.rgba8 = resized.into_raw();
        }

        let png_bytes = encode_png(&decoded)
            .inspect_err(|e| self.lose(tex_ref, "Texture2D", "texture", format!("decode: {e}")))
            .ok()?;
        let tex_name = tex_obj
            .name()
            .unwrap_or_else(|| format!("Texture_{}", tex_ref.1));
        let image_idx = match self.emit_mode {
            GltfEmitMode::EmbeddedGlb => {
                if let Some(ref ext_dir) = self.opts.external_texture_dir {
                    let clean: String = tex_name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    let stem = if clean.is_empty() {
                        format!("tex_{}", tex_ref.1)
                    } else {
                        clean
                    };
                    let hash = fnv1a_64(&png_bytes);
                    let fname = format!("{stem}_{hash:016x}.png");
                    let rel_uri = format!("textures/{fname}");
                    let disk_path = ext_dir.join(&fname);
                    if !disk_path.exists()
                        && let Err(e) = std::fs::create_dir_all(ext_dir)
                            .and_then(|()| {
                                // Renamed into place, so it is never half written.
                                let partial = disk_path.with_extension("partial");
                                std::fs::write(&partial, &png_bytes)?;
                                std::fs::rename(&partial, &disk_path)
                            })
                    {
                        self.lose(tex_ref, "Texture2D", "texture", format!("write: {rel_uri}: {e}"));
                    } else {
                        self.written_external_texture(tex_ref, &rel_uri);
                    }
                    if let Some(ref shared_cache) = self.opts.shared_texture_cache
                        && let Ok(mut guard) = shared_cache.lock()
                    {
                        guard.insert(cache_key, rel_uri.clone());
                    }
                    json::Index::push(
                        &mut self.root.images,
                        json::Image {
                            name: Some(tex_name.clone()),
                            buffer_view: None,
                            mime_type: None,
                            uri: Some(rel_uri),
                            extensions: None,
                            extras: Default::default(),
                        },
                    )
                } else {
                    let off = self.align_bin_4();
                    self.bin.extend_from_slice(&png_bytes);
                    let view = self.push_buffer_view(off, png_bytes.len(), None);
                    json::Index::push(
                        &mut self.root.images,
                        json::Image {
                            name: Some(tex_name.clone()),
                            buffer_view: Some(view),
                            mime_type: Some(json::image::MimeType("image/png".to_owned())),
                            uri: None,
                            extensions: None,
                            extras: Default::default(),
                        },
                    )
                }
            }
            GltfEmitMode::ExternalFiles => {
                let clean: String = tex_name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let stem = if clean.is_empty() {
                    format!("tex_{}", tex_ref.1)
                } else {
                    clean
                };
                let mut rel = format!("textures/{stem}.png");
                let mut n = 2usize;
                while !self.used_tex_paths.insert(rel.clone()) {
                    rel = format!("textures/{stem}_{n}.png");
                    n += 1;
                }
                self.external_textures.push((rel.clone(), png_bytes));
                json::Index::push(
                    &mut self.root.images,
                    json::Image {
                        name: Some(tex_name.clone()),
                        buffer_view: None,
                        mime_type: None,
                        uri: Some(rel),
                        extensions: None,
                        extras: Default::default(),
                    },
                )
            }
        };
        let sampler_idx = self.texture_sampler(&tex_obj);
        let tex_idx = json::Index::push(
            &mut self.root.textures,
            json::Texture {
                name: Some(tex_name),
                sampler: Some(sampler_idx),
                source: image_idx,
                extensions: None,
                extras: Default::default(),
            },
        );
        self.texture_cache.insert(key, tex_idx);
        if self.opts.external_texture_dir.is_none() {
            self.written.insert(tex_ref);
        }
        Some(tex_idx)
    }

    /// Reports a texture whose PNG is beside the model, whether or not the model is kept.
    fn written_external_texture(&self, tex_ref: UnityRef, rel_uri: &str) {
        if let Some(dir) = &self.opts.external_texture_dir
            && let Some(file) = self.workspace.files.get(tex_ref.0)
        {
            let path = dir.join(rel_uri.trim_start_matches("textures/"));
            if path.is_file() {
                losses::written(&path.to_string_lossy(), &file.virtual_path, tex_ref.1);
            }
        }
    }

    fn texture_sampler(&mut self, texture: &UnityObject) -> json::Index<json::texture::Sampler> {
        let Some(settings) = texture.class.properties().get("m_TextureSettings").and_then(UnityValue::as_object) else {
            return self.ensure_default_sampler();
        };
        let wrap = |field: &str| match settings.get(field).and_then(extract_i32_field).unwrap_or(0) {
            1 => json::texture::WrappingMode::ClampToEdge,
            2 => json::texture::WrappingMode::MirroredRepeat,
            _ => json::texture::WrappingMode::Repeat,
        };
        let (mag, min) = match settings.get("m_FilterMode").and_then(extract_i32_field).unwrap_or(1) {
            0 => (json::texture::MagFilter::Nearest, json::texture::MinFilter::NearestMipmapNearest),
            2 => (json::texture::MagFilter::Linear, json::texture::MinFilter::LinearMipmapLinear),
            _ => (json::texture::MagFilter::Linear, json::texture::MinFilter::LinearMipmapNearest),
        };
        json::Index::push(&mut self.root.samplers, json::texture::Sampler {
            mag_filter: Some(Checked::Valid(mag)), min_filter: Some(Checked::Valid(min)),
            name: texture.name().map(|name| format!("{name}_Sampler")),
            wrap_s: Checked::Valid(wrap("m_WrapU")), wrap_t: Checked::Valid(wrap("m_WrapV")),
            extensions: None, extras: Default::default(),
        })
    }

    fn ensure_default_sampler(&mut self) -> json::Index<json::texture::Sampler> {
        if let Some(idx) = self.default_sampler {
            return idx;
        }
        let idx = json::Index::push(
            &mut self.root.samplers,
            json::texture::Sampler {
                mag_filter: Some(Checked::Valid(json::texture::MagFilter::Linear)),
                min_filter: Some(Checked::Valid(json::texture::MinFilter::LinearMipmapLinear)),
                name: Some("DefaultSampler".to_owned()),
                wrap_s: Checked::Valid(json::texture::WrappingMode::Repeat),
                wrap_t: Checked::Valid(json::texture::WrappingMode::Repeat),
                extensions: None,
                extras: Default::default(),
            },
        );
        self.default_sampler = Some(idx);
        idx
    }

    fn collect_avatar_tos(&mut self, avatar_ref: UnityRef) {
        let Some(obj) = self.try_read_object(avatar_ref) else {
            return;
        };
        if let Some(arr) = obj
            .class
            .properties()
            .get("m_TOS")
            .and_then(|v| v.as_array())
        {
            for item in arr {
                if let Some(pair) = item.as_object()
                    && let Some(hash) = pair.get("first").and_then(extract_i64_field)
                    && let Some(path) = pair.get("second").and_then(|v| v.as_str())
                {
                    self.avatar_tos.insert(hash as u32, path.to_owned());
                }
            }
        }
    }

    fn collect_clips_from_controller(&mut self, ctrl_ref: UnityRef) {
        let Some(obj) = self.try_read_object(ctrl_ref) else {
            return;
        };
        let props = obj.class.properties();
        if let Some(arr) = props.get("m_AnimationClips").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(c_ref) = self.resolve_pptr(ctrl_ref.0, item, "AnimationClip") {
                    self.collected_anim_clips.push(c_ref);
                }
            }
        }
        if let Some(base_ctrl) = props
            .get("m_Controller")
            .and_then(|v| self.resolve_pptr(ctrl_ref.0, v, "AnimatorController"))
            && base_ctrl != ctrl_ref
        {
            self.collect_clips_from_controller(base_ctrl);
        }
        if let Some(overrides) = props.get("m_Clips").and_then(|v| v.as_array()) {
            for ov in overrides {
                if let Some(m) = ov.as_object()
                    && let Some(clip_val) = m.get("m_OverrideClip")
                    && let Some(c_ref) = self.resolve_pptr(ctrl_ref.0, clip_val, "AnimationClip")
                {
                    self.collected_anim_clips.push(c_ref);
                }
            }
        }
    }

    fn build_animations(
        &mut self,
        roots: &[AssetRef],
        extra_clips: &[AssetRef],
        top_nodes: &[json::Index<json::Node>],
    ) -> CodecResult<()> {
        let clip_refs = collect_fallback_clip_refs(
            self.workspace,
            roots,
            extra_clips,
            &self.collected_anim_clips,
        );

        if clip_refs.is_empty() {
            return Ok(());
        }

        self.index_avatars_if_none();
        let (hash_to_node, path_to_node) = self.build_node_path_maps(top_nodes);

        for c_ref in clip_refs {
            let Some(obj) = self.try_read_object(c_ref) else {
                continue;
            };
            if obj.class_id() != 74 {
                continue;
            }
            let clip = match decode_animation_clip(&obj) {
                Ok(clip) => clip,
                Err(e) => {
                    self.lose(c_ref, "AnimationClip", "animation", format!("decode: {e}"));
                    continue;
                }
            };
            if let Some(unbound_tracks) =
                self.push_decoded_animation_clip(&clip, &hash_to_node, &path_to_node)
            {
                self.written.insert(c_ref);
                self.clips.push(SceneClip {
                    clip: AssetRef {
                        file_index: c_ref.0,
                        path_id: c_ref.1,
                    },
                    unbound_tracks,
                });
            } else if let Some(file) = self.workspace.files.get(c_ref.0) {
                let reason = if clip.tracks.is_empty() {
                    "filter: it has no transform curve that can be decoded"
                } else {
                    "filter: none of its transform curves binds to a node of an exported model"
                };
                losses::hint(&file.virtual_path, c_ref.1, losses::HINT_USE, reason);
            }
        }

        Ok(())
    }

    /// Indexes every Avatar `m_TOS` dictionary of the workspace, for a skeleton or clothing
    /// prefab whose Animator lives in a separate bundle.
    fn index_avatars_if_none(&mut self) {
        if self.avatar_tos.is_empty() {
            for (f_idx, lf) in self.workspace.files.iter().enumerate() {
                for obj_info in &lf.file.objects {
                    if obj_info.type_id == 90 {
                        self.collect_avatar_tos((f_idx, obj_info.path_id));
                    }
                }
            }
        }
    }

    fn build_node_path_maps(
        &self,
        top_nodes: &[json::Index<json::Node>],
    ) -> (HashMap<u32, usize>, HashMap<String, usize>) {
        let mut hash_to_node: HashMap<u32, usize> = HashMap::new();
        let mut path_to_node: HashMap<String, usize> = HashMap::new();
        let mut name_only_to_node: HashMap<String, usize> = HashMap::new();

        if let Some(first_root) = top_nodes.first() {
            hash_to_node.insert(0, first_root.value());
            path_to_node.insert(String::new(), first_root.value());
        }

        let mut stack: Vec<(usize, Vec<String>)> = top_nodes
            .iter()
            .map(|i| {
                let idx = i.value();
                let n = self.node_names.get(&idx).cloned().unwrap_or_default();
                (idx, vec![n])
            })
            .collect();

        while let Some((node_idx, segments)) = stack.pop() {
            let short_name = segments.last().cloned().unwrap_or_default();
            if !short_name.is_empty() {
                name_only_to_node.entry(short_name).or_insert(node_idx);
            }

            // Register full path and every suffix down to `node` (Unity AnimationClips are relative
            // to the Animator Transform, which could be scene root or one level inside).
            for start in 0..segments.len() {
                let rel = segments[start..].join("/");
                if !rel.is_empty() {
                    let h = unity_path_crc32(&rel);
                    hash_to_node.entry(h).or_insert(node_idx);
                    path_to_node.entry(rel).or_insert(node_idx);
                }
            }

            if let Some(children) = self.node_children.get(&node_idx) {
                for &child_idx in children {
                    let cname = self.node_names.get(&child_idx).cloned().unwrap_or_default();
                    let mut child_segs = segments.clone();
                    child_segs.push(cname);
                    stack.push((child_idx, child_segs));
                }
            }
        }

        // A restored bone is the node of its own hash, whatever else has the same path.
        for skeleton in &self.skeletons {
            hash_to_node.extend(&skeleton.bones);
        }

        // Cross-register Avatar `m_TOS` hashes against resolved node paths.
        for (&tos_hash, tos_path) in &self.avatar_tos {
            if let Some(&n) = path_to_node.get(tos_path) {
                hash_to_node.entry(tos_hash).or_insert(n);
            } else if let Some((_, tail)) = tos_path.rsplit_once('/')
                && let Some(&n) = name_only_to_node.get(tail)
            {
                hash_to_node.entry(tos_hash).or_insert(n);
            } else if let Some(&n) = name_only_to_node.get(tos_path) {
                hash_to_node.entry(tos_hash).or_insert(n);
            }
        }

        (hash_to_node, path_to_node)
    }

    fn push_decoded_animation_clip(
        &mut self,
        clip: &DecodedAnimationClip,
        hash_to_node: &HashMap<u32, usize>,
        path_to_node: &HashMap<String, usize>,
    ) -> Option<Vec<UnboundTrack>> {
        let mut unbound = Vec::new();
        let mut channels = Vec::new();
        let mut samplers = Vec::new();
        let mut targeted_pairs: HashSet<(usize, u8)> = HashSet::new();
        let mut has_duration_span = false;

        for track in &clip.tracks {
            let lost = UnboundTrack {
                path_hash: track.path_hash,
                property: track.property,
            };
            if track.times.is_empty() {
                unbound.push(lost);
                continue;
            }
            let target_node = hash_to_node.get(&track.path_hash).copied().or_else(|| {
                track
                    .path_name
                    .as_ref()
                    .and_then(|p| path_to_node.get(p).copied())
            });
            let Some(node_idx) = target_node else {
                unbound.push(lost);
                continue;
            };

            let prop_tag = match track.property {
                TrackProperty::Translation => 0u8,
                TrackProperty::Rotation => 1u8,
                TrackProperty::Scale => 2u8,
            };
            if !targeted_pairs.insert((node_idx, prop_tag)) {
                // glTF spec forbids two channels targeting the same (node, path) in one Animation.
                unbound.push(lost);
                continue;
            }

            let stride = match track.property {
                TrackProperty::Rotation => 4usize,
                TrackProperty::Translation | TrackProperty::Scale => 3usize,
            };
            let key_count = track.times.len().min(track.values.len() / stride);
            if key_count == 0 {
                unbound.push(lost);
                continue;
            }

            // Build monotonically increasing non-negative timestamps & shortest-arc RH values.
            let mut clean_times: Vec<f32> = Vec::with_capacity(key_count);
            let mut clean_vals: Vec<f32> = Vec::with_capacity(key_count * stride);
            let mut prev_quat: Option<[f32; 4]> = None;

            for k in 0..key_count {
                let t = track.times[k].max(0.0);
                if let Some(&last_t) = clean_times.last()
                    && (t - last_t).abs() < 1e-6
                {
                    continue;
                }
                clean_times.push(t);
                let src = &track.values[k * stride..(k + 1) * stride];
                match track.property {
                    TrackProperty::Translation => {
                        clean_vals.push(-src[0]);
                        clean_vals.push(src[1]);
                        clean_vals.push(src[2]);
                    }
                    TrackProperty::Scale => {
                        clean_vals.push(src[0]);
                        clean_vals.push(src[1]);
                        clean_vals.push(src[2]);
                    }
                    TrackProperty::Rotation => {
                        let mut q = [src[0], -src[1], -src[2], src[3]];
                        let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
                        if n > 1e-6 {
                            q[0] /= n;
                            q[1] /= n;
                            q[2] /= n;
                            q[3] /= n;
                        } else {
                            q = [0.0, 0.0, 0.0, 1.0];
                        }
                        if let Some(pq) = prev_quat {
                            let dot = pq[0] * q[0] + pq[1] * q[1] + pq[2] * q[2] + pq[3] * q[3];
                            if dot < 0.0 {
                                q = [-q[0], -q[1], -q[2], -q[3]];
                            }
                        }
                        prev_quat = Some(q);
                        clean_vals.extend_from_slice(&q);
                    }
                }
            }

            if clean_times.is_empty() {
                continue;
            }
            let raw_span = clean_times.last().copied().unwrap_or(0.0)
                - clean_times.first().copied().unwrap_or(0.0);
            compact_gltf_keyframes(
                &mut clean_times,
                &mut clean_vals,
                stride,
                !has_duration_span && raw_span > 1e-5,
            );
            if clean_times.len() >= 2 {
                has_duration_span = true;
            }
            let min_t = *clean_times.first().unwrap_or(&0.0);
            let max_t = *clean_times.last().unwrap_or(&0.0);

            let t_off = self.align_bin_4();
            for t in &clean_times {
                self.bin.extend_from_slice(&t.to_le_bytes());
            }
            let t_len = self.bin.len() - t_off;
            let t_view = self.push_buffer_view(t_off, t_len, None);
            let t_acc = self.push_accessor(
                t_view,
                clean_times.len(),
                json::accessor::ComponentType::F32,
                json::accessor::Type::Scalar,
                Some(json!([min_t])),
                Some(json!([max_t])),
            );

            let v_off = self.align_bin_4();
            for v in &clean_vals {
                self.bin.extend_from_slice(&v.to_le_bytes());
            }
            let v_len = self.bin.len() - v_off;
            let v_view = self.push_buffer_view(v_off, v_len, None);
            let v_type = if stride == 4 {
                json::accessor::Type::Vec4
            } else {
                json::accessor::Type::Vec3
            };
            let v_acc = self.push_accessor(
                v_view,
                clean_times.len(),
                json::accessor::ComponentType::F32,
                v_type,
                None,
                None,
            );

            let sampler_idx = json::Index::push(
                &mut samplers,
                json::animation::Sampler {
                    extensions: None,
                    extras: Default::default(),
                    input: t_acc,
                    interpolation: Checked::Valid(json::animation::Interpolation::Linear),
                    output: v_acc,
                },
            );

            let gltf_prop = match track.property {
                TrackProperty::Translation => json::animation::Property::Translation,
                TrackProperty::Rotation => json::animation::Property::Rotation,
                TrackProperty::Scale => json::animation::Property::Scale,
            };

            channels.push(json::animation::Channel {
                sampler: sampler_idx,
                target: json::animation::Target {
                    extensions: None,
                    extras: Default::default(),
                    node: json::Index::new(node_idx as u32),
                    path: Checked::Valid(gltf_prop),
                },
                extensions: None,
                extras: Default::default(),
            });
        }

        if channels.is_empty() {
            return None;
        }

        self.root.animations.push(json::Animation {
            name: Some(clip.name.clone()),
            channels,
            samplers,
            extensions: None,
            extras: Default::default(),
        });
        Some(unbound)
    }

    fn align_bin_4(&mut self) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        self.bin.len()
    }

    fn push_buffer_view(
        &mut self,
        offset: usize,
        len: usize,
        target: Option<json::buffer::Target>,
    ) -> json::Index<json::buffer::View> {
        json::Index::push(
            &mut self.root.buffer_views,
            json::buffer::View {
                buffer: self.buffer_idx,
                byte_length: json::validation::USize64::from(len),
                byte_offset: Some(json::validation::USize64::from(offset)),
                byte_stride: None,
                name: None,
                target: target.map(Checked::Valid),
                extensions: None,
                extras: Default::default(),
            },
        )
    }

    fn push_accessor(
        &mut self,
        buffer_view: json::Index<json::buffer::View>,
        count: usize,
        component_type: json::accessor::ComponentType,
        type_: json::accessor::Type,
        min: Option<serde_json::Value>,
        max: Option<serde_json::Value>,
    ) -> json::Index<json::Accessor> {
        json::Index::push(
            &mut self.root.accessors,
            json::Accessor {
                buffer_view: Some(buffer_view),
                byte_offset: None,
                count: json::validation::USize64::from(count),
                component_type: Checked::Valid(json::accessor::GenericComponentType(component_type)),
                extensions: None,
                extras: Default::default(),
                type_: Checked::Valid(type_),
                min,
                max,
                normalized: false,
                name: None,
                sparse: None,
            },
        )
    }
}

/// Converts Unity row-major `m_BindPose` matrix to right-handed glTF column-major matrix
/// via mirror conjugation `M' = S * M * S` where `S = diag(-1, 1, 1, 1)`.
pub use devx_unity_schema::coordinates::unity_bindpose_row_major_to_gltf_col_major;

/// The extras of a material that are not written yet.
struct PendingMaterialExtras {
    /// The index of the material in the glTF file.
    material: usize,
    extras: serde_json::Map<String, serde_json::Value>,
    /// The texture properties whose object is in a loaded file.
    textures: Vec<(String, UnityRef)>,
}

/// What `get_or_create_material` knows about the shader of a material.
struct MaterialShader {
    id: ObjectId,
    name: Option<String>,
    facts: Option<Arc<ShaderFacts>>,
}

fn is_builtin_extra(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.eq_ignore_ascii_case("unity_builtin_extra")
}

/// Whether the slot has tiling or an offset.
fn has_texture_st(slot: &MaterialTextureSlot) -> bool {
    slot.scale != [1.0, 1.0] || slot.offset != [0.0, 0.0]
}

/// Whether the transform in glTF coordinates can be written as JSON.
fn is_finite_st(slot: &MaterialTextureSlot) -> bool {
    let [sx, sy] = slot.scale;
    let [ox, oy] = slot.offset;
    [sx, sy, ox, oy, 1.0 - sy - oy].iter().all(|value| value.is_finite())
}

/// Replaces NaN and infinity with zero. True when there were any.
fn zero_non_finite<const N: usize>(values: &mut [[f32; N]]) -> bool {
    let mut found = false;
    for value in values.as_flattened_mut() {
        if !value.is_finite() {
            *value = 0.0;
            found = true;
        }
    }
    found
}

/// A Unity vertex tangent in glTF space. The direction is mirrored like the position. A mirror
/// reverses the cross product that gives the bitangent, so the handedness `w` flips. glTF wants a
/// unit tangent: a degenerate one is replaced by a direction at right angles to the normal.
fn gltf_tangent([x, y, z, w]: [f32; 4], normal: [f32; 3]) -> [f32; 4] {
    let unit = |v: [f32; 3]| {
        let len = v[0].hypot(v[1]).hypot(v[2]);
        (len.is_finite() && len > 1e-6).then(|| v.map(|c| c / len))
    };
    let [x, y, z] = unit([-x, y, z]).unwrap_or_else(|| {
        let n = unit([-normal[0], normal[1], normal[2]]).unwrap_or([0.0, 1.0, 0.0]);
        let axis = if n[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let along = axis[0] * n[0] + axis[1] * n[1] + axis[2] * n[2];
        let across = std::array::from_fn(|i| axis[i] - along * n[i]);
        unit(across).unwrap_or([1.0, 0.0, 0.0])
    });
    [x, y, z, if w < 0.0 { 1.0 } else { -1.0 }]
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

pub type LocalTrsRh = (Option<[f32; 3]>, Option<[f32; 4]>, Option<[f32; 3]>);

/// Extracts local translation, rotation quaternion, and scale from a Unity `Transform`
/// converted into right-handed Y-up space (`[-x, y, z]`, conjugated quaternion).
pub fn extract_local_trs_rh(props: &indexmap::IndexMap<String, UnityValue>) -> LocalTrsRh {
    let t = props
        .get("m_LocalPosition")
        .and_then(|v| v.as_object())
        .and_then(|o| {
            let x = o.get("x").and_then(UnityValue::as_f64)? as f32;
            let y = o.get("y").and_then(UnityValue::as_f64)? as f32;
            let z = o.get("z").and_then(UnityValue::as_f64)? as f32;
            Some(devx_unity_schema::coordinates::position([x,y,z]))
        });

    let r = props
        .get("m_LocalRotation")
        .and_then(|v| v.as_object())
        .and_then(|o| {
            let x = o.get("x").and_then(UnityValue::as_f64)? as f32;
            let y = o.get("y").and_then(UnityValue::as_f64)? as f32;
            let z = o.get("z").and_then(UnityValue::as_f64)? as f32;
            let w = o.get("w").and_then(UnityValue::as_f64)? as f32;
            Some(devx_unity_schema::coordinates::rotation([x,y,z,w]))
        });

    let s = props
        .get("m_LocalScale")
        .and_then(|v| v.as_object())
        .and_then(|o| {
            let x = o.get("x").and_then(UnityValue::as_f64)? as f32;
            let y = o.get("y").and_then(UnityValue::as_f64)? as f32;
            let z = o.get("z").and_then(UnityValue::as_f64)? as f32;
            Some([x, y, z])
        });

    (t, r, s)
}

/// Maps a Unity `AutoRotation` (`X`/`Y`/`Z` + `Speed`) component into right-handed glTF local
/// `(axis, speed_deg_per_frame)` under the exporter's `S = diag(-1, 1, 1)` X-mirror convention.
pub fn unity_auto_rotation_to_gltf_rh(
    x: bool,
    y: bool,
    z: bool,
    speed: f32,
) -> Option<([f32; 3], f32)> {
    if z {
        Some(([0.0, 0.0, 1.0], -speed))
    } else if x {
        Some(([1.0, 0.0, 0.0], speed))
    } else if y {
        Some(([0.0, 1.0, 0.0], -speed))
    } else {
        None
    }
}

fn extract_unity_bool_flag(val: &UnityValue) -> Option<bool> {
    val.as_bool()
        .or_else(|| val.as_i64().map(|n| n != 0))
        .or_else(|| val.as_f64().map(|f| f != 0.0))
}

fn compact_gltf_keyframes(
    times: &mut Vec<f32>,
    vals: &mut Vec<f32>,
    stride: usize,
    keep_two_if_constant: bool,
) {
    let n = times.len();
    if n <= 1 || vals.len() < n * stride {
        return;
    }

    let first = &vals[0..stride];
    let is_const = (1..n).all(|k| {
        let cur = &vals[k * stride..(k + 1) * stride];
        first.iter().zip(cur.iter()).all(|(a, b)| (a - b).abs() <= 1e-5)
    });
    if is_const {
        if keep_two_if_constant && n >= 2 {
            let last_t = times[n - 1];
            let v0: Vec<f32> = first.to_vec();
            times.truncate(1);
            times.push(last_t);
            vals.truncate(stride);
            vals.extend_from_slice(&v0);
        } else {
            times.truncate(1);
            vals.truncate(stride);
        }
        return;
    }

    if n <= 2 {
        return;
    }

    let tol = 1.5e-4_f32;
    let mut kept_t = Vec::with_capacity(n);
    let mut kept_v = Vec::with_capacity(vals.len());
    let mut i = 0usize;
    kept_t.push(times[0]);
    kept_v.extend_from_slice(&vals[0..stride]);

    while i + 1 < n {
        let mut best_j = i + 1;
        for j in (i + 2)..n {
            let t0 = times[i];
            let t1 = times[j];
            let dt = (t1 - t0).max(1e-8);
            let v0 = &vals[i * stride..(i + 1) * stride];
            let v1 = &vals[j * stride..(j + 1) * stride];
            let mut ok = true;
            for m in (i + 1)..j {
                let alpha = ((times[m] - t0) / dt).clamp(0.0, 1.0);
                let vm = &vals[m * stride..(m + 1) * stride];
                if stride == 4 {
                    let mut interp = [
                        v0[0] + (v1[0] - v0[0]) * alpha,
                        v0[1] + (v1[1] - v0[1]) * alpha,
                        v0[2] + (v1[2] - v0[2]) * alpha,
                        v0[3] + (v1[3] - v0[3]) * alpha,
                    ];
                    let len = (interp[0] * interp[0]
                        + interp[1] * interp[1]
                        + interp[2] * interp[2]
                        + interp[3] * interp[3])
                        .sqrt();
                    if len > 1e-6 {
                        for c in &mut interp {
                            *c /= len;
                        }
                    }
                    let dot = (interp[0] * vm[0]
                        + interp[1] * vm[1]
                        + interp[2] * vm[2]
                        + interp[3] * vm[3])
                        .abs();
                    if 1.0 - dot > 2e-5 {
                        ok = false;
                        break;
                    }
                } else if (0..stride).any(|c| {
                    let pred = v0[c] + (v1[c] - v0[c]) * alpha;
                    (pred - vm[c]).abs() > tol
                }) {
                    ok = false;
                    break;
                }
            }
            if ok {
                best_j = j;
            } else {
                break;
            }
        }
        i = best_j;
        kept_t.push(times[i]);
        kept_v.extend_from_slice(&vals[i * stride..(i + 1) * stride]);
    }

    *times = kept_t;
    *vals = kept_v;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packed_emission_map_keeps_only_its_blue_channel() {
        // Metallic in green, emission in blue, noise in alpha: the green must not glow.
        let mut texels = [0, 153, 0, 255, 0, 153, 200, 10];
        TexturePacking::EmissionBlue.convert(&mut texels);
        assert_eq!(texels, [0, 0, 0, 255, 200, 200, 200, 255]);
    }

    #[test]
    fn auto_rotation_rh_conversion_handles_axis_priority_and_mirroring() {
        assert_eq!(
            unity_auto_rotation_to_gltf_rh(true, false, false, 12.0),
            Some(([1.0, 0.0, 0.0], 12.0))
        );
        assert_eq!(
            unity_auto_rotation_to_gltf_rh(false, true, false, 12.0),
            Some(([0.0, 1.0, 0.0], -12.0))
        );
        assert_eq!(
            unity_auto_rotation_to_gltf_rh(false, false, true, 1000.0),
            Some(([0.0, 0.0, 1.0], -1000.0))
        );
        // Unity `AutoRotation::Update()` prioritizes `Z` before `X` before `Y`.
        assert_eq!(
            unity_auto_rotation_to_gltf_rh(true, true, true, 45.0),
            Some(([0.0, 0.0, 1.0], -45.0))
        );
        assert_eq!(unity_auto_rotation_to_gltf_rh(false, false, false, 10.0), None);
    }

    #[test]
    fn bindpose_mirror_transpose_preserves_translation_x_flip() {
        let mut unity_m = [
            1.0, 0.0, 0.0, 2.0,
            0.0, 1.0, 0.0, 3.0,
            0.0, 0.0, 1.0, -4.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        // Add an XY rotation term to verify off-diagonal conjugation sign flip.
        unity_m[1] = 0.25;
        unity_m[4] = -0.25;
        let col = unity_bindpose_row_major_to_gltf_col_major(&unity_m);
        // Column 3 (indices 12,13,14,15) holds glTF translation [-2.0, 3.0, -4.0, 1.0].
        assert_eq!(col[12], -2.0);
        assert_eq!(col[13], 3.0);
        assert_eq!(col[14], -4.0);
        assert_eq!(col[15], 1.0);
        // Row 0 Col 1 in col-major is index 4 -> negated `-0.25`.
        assert_eq!(col[4], -0.25);
        // Row 1 Col 0 in col-major is index 1 -> negated `+0.25`.
        assert_eq!(col[1], 0.25);
    }

    #[test]
    fn a_degenerate_tangent_becomes_a_unit_vector_across_the_normal() {
        for normal in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.6, 0.8, 0.0], [0.0; 3]] {
            let [x, y, z, w] = gltf_tangent([0.0, 0.0, 0.0, 1.0], normal);
            assert!((x.hypot(y).hypot(z) - 1.0).abs() < 1e-6);
            assert!((-x * normal[0] + y * normal[1] + z * normal[2]).abs() < 1e-6);
            assert_eq!(w, -1.0);
        }
    }

    #[test]
    fn a_non_finite_tangent_or_normal_still_gives_a_unit_tangent() {
        let bad = [
            [f32::INFINITY, 0.0, 0.0],
            [0.0, f32::NEG_INFINITY, 0.0],
            [f32::NAN, 0.0, 0.0],
        ];
        for tangent in bad {
            for normal in bad {
                let [x, y, z] = tangent;
                let [x, y, z, _] = gltf_tangent([x, y, z, 1.0], normal);
                assert!((x.hypot(y).hypot(z) - 1.0).abs() < 1e-6, "{tangent:?} {normal:?}");
            }
        }
    }

    #[test]
    fn miroring_quaternion_produces_valid_unit_rotation() {
        let mut map = indexmap::IndexMap::new();
        let mut pos = indexmap::IndexMap::new();
        pos.insert("x".into(), UnityValue::Float(1.5));
        pos.insert("y".into(), UnityValue::Float(2.0));
        pos.insert("z".into(), UnityValue::Float(-3.0));
        map.insert("m_LocalPosition".into(), UnityValue::Object(pos));

        let mut rot = indexmap::IndexMap::new();
        rot.insert("x".into(), UnityValue::Float(0.0));
        rot.insert("y".into(), UnityValue::Float(std::f64::consts::FRAC_1_SQRT_2));
        rot.insert("z".into(), UnityValue::Float(0.0));
        rot.insert("w".into(), UnityValue::Float(std::f64::consts::FRAC_1_SQRT_2));
        map.insert("m_LocalRotation".into(), UnityValue::Object(rot));

        let (t, r, _) = extract_local_trs_rh(&map);
        assert_eq!(t, Some([-1.5, 2.0, -3.0]));
        let r = r.unwrap();
        assert!((r[1] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((r[3] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }

    #[test]
    fn animation_export_preserves_weapon_socket_channel_via_suffix_path() {
        let ws = UnityWorkspaceData::new(std::path::PathBuf::new());
        let opts = GltfSceneOptions::default();
        let mut ctx = GltfBuildCtx::new(&ws, &opts, GltfEmitMode::EmbeddedGlb, "buf");
        let root = ctx.push_node(
            json::Node {
                name: Some("man_clothes".into()),
                ..Default::default()
            },
            (0, 1),
            "man_clothes",
        );
        let hand = ctx.push_node(
            json::Node {
                name: Some("Bip001 R Hand".into()),
                ..Default::default()
            },
            (0, 2),
            "Bip001 R Hand",
        );
        let socket = ctx.push_node(
            json::Node {
                name: Some("wuqi_guadian".into()),
                ..Default::default()
            },
            (0, 3),
            "wuqi_guadian",
        );
        ctx.node_children.insert(root, vec![hand]);
        ctx.node_children.insert(hand, vec![socket]);
        let rel_path = "Bip001/Bip001 R Hand/wuqi_guadian";
        let hash = unity_path_crc32("Bip001 R Hand/wuqi_guadian");
        let (hash_to_node, path_to_node) = ctx.build_node_path_maps(&[json::Index::new(root as u32)]);
        assert_eq!(hash_to_node.get(&hash).copied(), Some(socket));
        let _ = rel_path;
        let clip = DecodedAnimationClip {
            name: "wq_m4_1_zhan_miaozhun_stand01".into(),
            duration_secs: 0.5,
            sample_rate: 30.0,
            wrap_mode: 2,
            loop_time: true,
            tracks: vec![crate::animation::DecodedAnimationTrack {
                path_hash: hash,
                path_name: None,
                property: TrackProperty::Rotation,
                times: vec![0.0, 0.5],
                values: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.0, 0.968],
            }],
            total_curves: 4,
            streamed_curves: 0,
            dense_curves: 4,
            constant_curves: 0,
            events: Vec::new(),
            ..Default::default()
        };
        ctx.push_decoded_animation_clip(&clip, &hash_to_node, &path_to_node);
        assert_eq!(ctx.root.animations.len(), 1);
        assert_eq!(ctx.root.animations[0].channels[0].target.node.value(), socket);
    }
}
