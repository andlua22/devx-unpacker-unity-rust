//! What a document holds of particle systems besides their serialized fields: the typed form of
//! each system and renderer, and the materials, textures and meshes that they use.
//!
//! Everything dropped or guessed gets a loss record of stage `particle`.

use super::{identity, read};
use crate::names::Names;
use crate::prefab::resolve_pptr_ref;
use devx_codecs::gltf_scene::{GltfSceneOptions, material_document};
use devx_codecs::texture::{TextureDecodeOptions, decode_sprite, decode_texture2d, encode_png};
use devx_plugin_api::DecodedImage;
use devx_unity_io::{
    UnityObject, UnityValue, UnityWorkspaceData, class_name_for, losses, shared_tpk_registry,
    unity_value_to_json,
};
use devx_unity_schema::{AssetRef, ObjectId, particle::*, scene::ComponentData};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};

const MESH_FILTER: i32 = 33;
const PARTICLE_SYSTEM: i32 = 198;
const PARTICLE_RENDERER: i32 = 199;
const TEXTURE_2D: i32 = 28;
const SPRITE: i32 = 213;
const STAGE: &str = "particle";

/// The extensions of a component that hold the typed forms.
const SYSTEM_KEY: &str = "particle_system";
const RENDERER_KEY: &str = "particle_renderer";

fn lose(ws: &UnityWorkspaceData, r: AssetRef, class: &str, reason: &str) {
    if let Some(file) = ws.files.get(r.file_index) {
        losses::record(&file.virtual_path, r.path_id, class, STAGE, reason);
    }
}

/// As [`unity_value_to_json`], but a number that JSON cannot hold becomes its name, which the
/// typed reader understands.
pub(crate) fn json_fields(value: &UnityValue) -> Value {
    match value {
        UnityValue::Float(f) if f.is_nan() => "nan".into(),
        UnityValue::Float(f) if f.is_infinite() => {
            if *f > 0.0 { "inf" } else { "-inf" }.into()
        }
        UnityValue::Array(items) => items.iter().map(json_fields).collect(),
        UnityValue::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), json_fields(value)))
                .collect(),
        ),
        other => unity_value_to_json(other, None),
    }
}

/// What a `PPtr` of `r`'s file points at, or why it cannot be found.
pub(crate) fn target(
    ws: &UnityWorkspaceData,
    r: AssetRef,
    file_id: i64,
    path_id: i64,
) -> Result<AssetRef, String> {
    let external = i32::try_from(file_id).ok();
    if let Some(file_index) = external.and_then(|id| ws.resolve_external_file(r.file_index, id)) {
        if ws.object_info(file_index, path_id).is_some() {
            return Ok(AssetRef {
                file_index,
                path_id,
            });
        }
        let file = &ws.files[file_index].virtual_path;
        return Err(format!("`{file}` holds no object {path_id}"));
    }
    Err(
        match external.and_then(|id| ws.external_file_name(r.file_index, id)) {
            Some(name) => format!("`{name}`, which holds object {path_id}, is not loaded"),
            None => format!("the file {file_id} of object {path_id} is unknown"),
        },
    )
}

/// Adds the typed form of a particle system or renderer to `component`.
pub(super) fn complete(
    ws: &UnityWorkspaceData,
    r: AssetRef,
    obj: &UnityObject,
    component: &mut ComponentData,
) {
    let type_id = obj.info.type_id;
    if !matches!(type_id, PARTICLE_SYSTEM | PARTICLE_RENDERER) {
        return;
    }
    let class = class_name_for(type_id);
    let fields = Value::Object(
        obj.class
            .properties()
            .iter()
            .map(|(key, value)| (key.clone(), json_fields(value)))
            .collect(),
    );
    let mut resolve = |what: &'static str, pptr: &Value| {
        let file_id = pptr["m_FileID"].as_i64().unwrap_or(0);
        let path_id = pptr["m_PathID"].as_i64().unwrap_or(0);
        target(ws, r, file_id, path_id)
            .map(|found| identity(ws, found))
            .map_err(|why| {
                lose(ws, r, &class, &format!("decode: a {what} is left out: {why}"));
            })
            .ok()
    };
    let typed = if type_id == PARTICLE_SYSTEM {
        ParticleSystemData::read(&fields, &mut resolve).map(|(mut data, problems)| {
            emitting_geometry(ws, r, &mut data);
            if !data.untyped_modules.is_empty() {
                let modules = data.untyped_modules.join(", ");
                let reason = format!(
                    "decode: the enabled modules {modules} are only in the serialized fields"
                );
                lose(ws, r, &class, &reason);
            }
            (SYSTEM_KEY, serde_json::to_value(data), problems)
        })
    } else {
        ParticleRendererData::read(&fields, &mut resolve)
            .map(|(data, problems)| (RENDERER_KEY, serde_json::to_value(data), problems))
    };
    let why = match typed {
        Ok((key, Ok(value), problems)) => {
            if !problems.is_empty() {
                let reason = format!("decode: zero was taken where {}", problems.join("; "));
                lose(ws, r, &class, &reason);
            }
            component.extensions.insert(key.to_owned(), value);
            return;
        }
        Ok((_, Err(e), _)) => e.to_string(),
        Err(why) => why,
    };
    lose(ws, r, &class, &format!("decode: no typed data: {why}"));
}

/// Fills in the mesh or sprite of the renderer that a shape emits from, so that the shape names
/// its geometry.
fn emitting_geometry(ws: &UnityWorkspaceData, r: AssetRef, data: &mut ParticleSystemData) {
    let Some(shape) = data.shape.as_mut() else {
        return;
    };
    let drawn = |renderer: &Option<ObjectId>, what: &str| {
        let renderer = renderer.as_ref()?;
        let found = drawn_by(ws, renderer, what);
        if found.is_none() {
            let reason = format!(
                "decode: the {what} of the renderer that the shape emits from was not found"
            );
            lose(ws, r, "ParticleSystem", &reason);
        }
        found
    };
    if shape.mesh_renderer.is_some() {
        shape.mesh = drawn(&shape.mesh_renderer, "m_Mesh");
    }
    if shape.sprite_renderer.is_some() {
        shape.sprite = drawn(&shape.sprite_renderer, "m_Sprite");
    }
}

/// What the renderer `id` draws in its field `what`. A `MeshRenderer` draws the mesh of the
/// `MeshFilter` beside it.
fn drawn_by(ws: &UnityWorkspaceData, id: &ObjectId, what: &str) -> Option<ObjectId> {
    let file_index = ws
        .files
        .iter()
        .position(|f| ObjectId::new(&f.virtual_path, 0).source_file == id.source_file)?;
    let renderer = AssetRef {
        file_index,
        path_id: id.path_id,
    };
    let mut object = read(ws, renderer)?;
    let mut holder = renderer;
    if object.get(what).is_none() {
        let go = resolve_pptr_ref(ws, file_index, object.get("m_GameObject")?)?;
        let owner = read(ws, go)?;
        (holder, object) = crate::ui_canvas::collect_go_component_refs(ws, go.file_index, &owner)
            .into_iter()
            .filter_map(|c| Some((c, read(ws, c)?)))
            .find(|(_, c)| c.info.type_id == MESH_FILTER)?;
    }
    let found = resolve_pptr_ref(ws, holder.file_index, object.get(what)?)?;
    Some(identity(ws, found))
}

type Cache<T> = HashMap<ObjectId, Option<T>>;

/// The assets that the particle systems of one run use. Each is read once.
#[derive(Default)]
pub(crate) struct ParticleExport {
    files: HashMap<String, usize>,
    /// How many files of the workspace `files` covers.
    indexed: usize,
    materials: Cache<ParticleMaterial>,
    /// The textures that each material names.
    bound: HashMap<ObjectId, Vec<ObjectId>>,
    textures: Cache<ParticleTexture>,
    meshes: Cache<ParticleMesh>,
}

/// What one document uses, and what of the workspace it holds.
#[derive(Default)]
pub(crate) struct Used {
    pub assets: ParticleAssets,
    /// The objects to report as written into the document.
    written: Vec<AssetRef>,
    /// The systems and renderers of the document, typed or not.
    held: Vec<AssetRef>,
}

impl Used {
    /// The value of the document's `particle_assets`, when the systems use anything.
    pub(crate) fn value(&self) -> Option<Value> {
        (!self.assets.is_empty()).then(|| json!(self.assets))
    }

    /// Reports what the document at `path` holds, once it is written.
    pub(crate) fn mark(&self, ws: &UnityWorkspaceData, path: &str) {
        for r in &self.written {
            if let Some(file) = ws.files.get(r.file_index) {
                losses::written(path, &file.virtual_path, r.path_id);
            }
        }
        for r in &self.held {
            if let Some(file) = ws.files.get(r.file_index) {
                losses::held(&file.virtual_path, r.path_id);
            }
        }
    }
}

impl ParticleExport {
    fn object(&mut self, ws: &UnityWorkspaceData, id: &ObjectId) -> Option<AssetRef> {
        if self.indexed != ws.files.len() {
            self.indexed = ws.files.len();
            self.files = ws
                .files
                .iter()
                .enumerate()
                .map(|(index, f)| (ObjectId::new(&f.virtual_path, 0).source_file, index))
                .collect();
        }
        Some(AssetRef {
            file_index: *self.files.get(&id.source_file)?,
            path_id: id.path_id,
        })
    }

    /// Reads what the systems and renderers among `components` use, and writes the textures.
    pub(crate) fn collect<'a>(
        &mut self,
        ws: &UnityWorkspaceData,
        names: &mut Names,
        max_texture_dim: Option<u32>,
        components: impl Iterator<Item = &'a ComponentData>,
    ) -> Used {
        let mut used = Used::default();
        let (mut materials, mut textures, mut meshes) =
            (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for component in components {
            if matches!(
                component.kind.as_str(),
                "ParticleSystem" | "ParticleSystemRenderer"
            ) {
                used.held.extend(self.object(ws, &component.id));
            }
            let typed = |key: &str| component.extensions.get(key).cloned();
            if let Some(value) = typed(SYSTEM_KEY)
                && let Ok(data) = serde_json::from_value::<ParticleSystemData>(value)
            {
                used.written.extend(self.object(ws, &component.id));
                if let Some(shape) = data.shape {
                    meshes.extend(shape.mesh);
                    textures.extend(shape.texture.map(|t| t.texture));
                    textures.extend(shape.sprite);
                }
                textures.extend(data.texture_sheet.into_iter().flat_map(|t| t.sprites));
            }
            if let Some(value) = typed(RENDERER_KEY)
                && let Ok(data) = serde_json::from_value::<ParticleRendererData>(value)
            {
                used.written.extend(self.object(ws, &component.id));
                materials.extend(data.materials.into_iter().flatten());
                meshes.extend(data.meshes);
            }
        }
        for id in materials {
            if let Some(material) = self.material(ws, &id, STAGE) {
                textures.extend(self.bound.get(&id).into_iter().flatten().cloned());
                used.written.extend(self.object(ws, &id));
                used.assets.materials.push(material);
            }
        }
        for id in textures {
            if let Some(texture) = self.texture(ws, names, max_texture_dim, &id, PARTICLE_FILES) {
                used.assets.textures.push(texture);
            }
        }
        for id in meshes {
            if let Some(mesh) = self.mesh(ws, &id) {
                used.written.extend(self.object(ws, &id));
                used.assets.meshes.push(mesh);
            }
        }
        used
    }

    /// A material that is no particle system's, such as a skybox, with those of its textures
    /// that can be exported below `files`. What cannot be read gets a loss record.
    pub(super) fn material_with_textures(
        &mut self,
        ws: &UnityWorkspaceData,
        names: &mut Names,
        max_texture_dim: Option<u32>,
        r: AssetRef,
        files: Destination,
    ) -> Option<(ParticleMaterial, Vec<ParticleTexture>)> {
        let id = identity(ws, r);
        let material = self.material(ws, &id, files.stage)?;
        let bound: BTreeSet<ObjectId> =
            self.bound.get(&id).into_iter().flatten().cloned().collect();
        let textures = bound
            .iter()
            .filter_map(|id| self.texture(ws, names, max_texture_dim, id, files))
            .collect();
        Some((material, textures))
    }

    fn material(
        &mut self,
        ws: &UnityWorkspaceData,
        id: &ObjectId,
        stage: &str,
    ) -> Option<ParticleMaterial> {
        if let Some(found) = self.materials.get(id) {
            return found.clone();
        }
        let r = self.object(ws, id)?;
        let found = match material_document(ws, r, &GltfSceneOptions::default()) {
            Ok(material) => {
                let bound = material.textures.iter().map(|&t| identity(ws, t)).collect();
                self.bound.insert(id.clone(), bound);
                Some(ParticleMaterial {
                    id: id.clone(),
                    name: material.name,
                    devx_material: material.extra,
                })
            }
            Err(why) => {
                let file = &ws.files[r.file_index].virtual_path;
                let reason = format!("decode: {why}");
                losses::record(file, r.path_id, "Material", stage, reason);
                None
            }
        };
        self.materials.insert(id.clone(), found.clone());
        found
    }

    /// The PNG of a `Texture2D` or of a sprite.
    fn texture(
        &mut self,
        ws: &UnityWorkspaceData,
        names: &mut Names,
        max_dim: Option<u32>,
        id: &ObjectId,
        files: Destination,
    ) -> Option<ParticleTexture> {
        if let Some(found) = self.textures.get(id) {
            return found.clone();
        }
        let r = self.object(ws, id)?;
        let found = texture(ws, names, max_dim, r, files)
            .map_err(|(class, why)| {
                if let Some(file) = ws.files.get(r.file_index) {
                    losses::record(&file.virtual_path, r.path_id, &class, files.stage, why);
                }
            })
            .ok();
        self.textures.insert(id.clone(), found.clone());
        found
    }

    fn mesh(&mut self, ws: &UnityWorkspaceData, id: &ObjectId) -> Option<ParticleMesh> {
        if let Some(found) = self.meshes.get(id) {
            return found.clone();
        }
        let r = self.object(ws, id)?;
        let found = mesh(ws, r)
            .map_err(|why| lose(ws, r, "Mesh", &format!("decode: {why}")))
            .ok();
        self.meshes.insert(id.clone(), found.clone());
        found
    }
}

/// Where the textures of a material go, and the stage of what is said about them.
#[derive(Clone, Copy)]
pub(super) struct Destination {
    pub dir: &'static str,
    pub stage: &'static str,
}

const PARTICLE_FILES: Destination = Destination {
    dir: "particles",
    stage: STAGE,
};

fn texture(
    ws: &UnityWorkspaceData,
    names: &mut Names,
    max_dim: Option<u32>,
    r: AssetRef,
    files: Destination,
) -> Result<ParticleTexture, (String, String)> {
    let Some(object) = read(ws, r) else {
        return Err((
            "Texture2D".to_owned(),
            "missing-texture: the texture is missing or unreadable".to_owned(),
        ));
    };
    let class = class_name_for(object.info.type_id);
    let fail = |why: String| (class.clone(), why);
    let file = &ws.files[r.file_index];
    let version = Some(file.file.unity_version.as_str())
        .filter(|version| !version.is_empty() && !version.starts_with("0."))
        .map_or_else(|| crate::bevy_export::unity_version_of(ws), str::to_owned);
    let mut image: DecodedImage = match object.info.type_id {
        TEXTURE_2D => decode_texture2d(
            &object,
            &version,
            &ws.streams,
            TextureDecodeOptions {
                flip_vertical: true,
                ..Default::default()
            },
        ),
        SPRITE => decode_sprite(&object, r.file_index, &version, ws, shared_tpk_registry().as_ref())
            .map(|sprite| sprite.image),
        _ => return Err(fail(format!("missing-texture: a {class} is not exported"))),
    }
    .map_err(|e| fail(format!("decode: {e}")))?;

    if let Some(max) = max_dim.filter(|&max| max > 0)
        && (image.width > max || image.height > max)
        && let Some(full) =
            image::RgbaImage::from_raw(image.width, image.height, image.rgba8.clone())
    {
        let reason = format!(
            "cap: {}x{} downscaled to fit {max} px",
            image.width, image.height
        );
        losses::record(&file.virtual_path, r.path_id, &class, files.stage, reason);
        let resized = image::DynamicImage::ImageRgba8(full)
            .resize(max, max, image::imageops::FilterType::Triangle)
            .to_rgba8();
        (image.width, image.height) = resized.dimensions();
        image.rgba8 = resized.into_raw();
    }

    let png = encode_png(&image).map_err(|e| fail(format!("decode: {e}")))?;
    let name = object.name().unwrap_or_default();
    let stem = crate::hierarchy::sanitize_stem(&name);
    let owner = names.owner(&file.virtual_path, r.path_id, &name);
    let dir = files.dir;
    let asset_path = names
        .add_image(dir, &stem, &png, owner)
        .map_err(|e| fail(format!("write: {dir}/{stem}.png: {e}")))?;
    losses::written(&asset_path, &file.virtual_path, r.path_id);

    let settings = object.get("m_TextureSettings").and_then(UnityValue::as_object);
    let setting = |key: &str| {
        let value = settings.and_then(|s| s.get(key)).and_then(UnityValue::as_i64);
        value.and_then(|v| i32::try_from(v).ok())
    };
    Ok(ParticleTexture {
        id: identity(ws, r),
        name,
        asset_path,
        width: image.width,
        height: image.height,
        wrap: setting("m_WrapU").zip(setting("m_WrapV")).map(<[i32; 2]>::from),
        filter: setting("m_FilterMode"),
    })
}

/// Puts zero where a value is not finite, which JSON cannot hold, and says whether it did.
fn finite<const N: usize>(values: &mut [[f32; N]]) -> bool {
    let mut changed = false;
    for value in values.iter_mut().flatten() {
        if !value.is_finite() {
            *value = 0.0;
            changed = true;
        }
    }
    changed
}

fn mesh(ws: &UnityWorkspaceData, r: AssetRef) -> Result<ParticleMesh, String> {
    let object = read(ws, r)
        .filter(|object| object.info.type_id == 43)
        .ok_or("the mesh is missing or unreadable")?;
    let version = Some(ws.files[r.file_index].file.unity_version.as_str())
        .filter(|version| !version.is_empty() && !version.starts_with("0."))
        .map_or_else(|| crate::bevy_export::unity_version_of(ws), str::to_owned);
    let decoded = devx_codecs::mesh::decode_mesh_full(&object, &version, &ws.streams)
        .map_err(|e| e.to_string())?;
    if decoded.base.indices.is_empty() {
        return Err("the mesh has no triangles".into());
    }

    let mut left_out: Vec<&str> = decoded.dropped_attributes.clone();
    if decoded.skin.is_some() {
        left_out.push("skin weights");
    }
    if !decoded.blend_shapes.is_empty() {
        left_out.push("blend shapes");
    }
    if decoded.normals_unreadable {
        left_out.push("the normals that it stores");
    }
    let mut base = decoded.base;
    if decoded.normals_computed {
        // Those of the decoder are not the mesh's own.
        base.normals.clear();
    }
    if base.submeshes.iter().any(|s| s.topology != 0) {
        left_out.push("the topology of a submesh that is not a triangle list");
    }
    let mut mesh = ParticleMesh {
        id: identity(ws, r),
        name: base.name,
        positions: base.positions,
        normals: base.normals,
        tangents: decoded.tangents,
        colors: decoded.colors,
        uvs: base.uvs,
        extra_uvs: decoded.extra_uvs,
        indices: base.indices,
        submeshes: base
            .submeshes
            .iter()
            .map(|s| [s.first_index, s.index_count])
            .collect(),
    };
    let mut changed = finite(&mut mesh.positions);
    changed |= finite(&mut mesh.normals);
    changed |= finite(&mut mesh.tangents);
    changed |= finite(&mut mesh.colors);
    changed |= finite(&mut mesh.uvs);
    for uvs in &mut mesh.extra_uvs {
        changed |= finite(uvs);
    }
    if changed {
        left_out.push("values that are not finite (now zero)");
    }
    if !left_out.is_empty() {
        let reason = format!("decode: the mesh is written without {}", left_out.join(", "));
        lose(ws, r, "Mesh", &reason);
    }
    Ok(mesh)
}
