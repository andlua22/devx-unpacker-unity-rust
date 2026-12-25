//! `project_settings.json`, from the global managers that a player build keeps under
//! `assets/bin/Data`: tags and layers, physics, time, quality and the render pipeline.
//!
//! What cannot be read is left out or `null`, and gets a loss record.

use crate::prefab::resolve_pptr_ref;
use crate::runtime_scene::particles::{json_fields, target};
use crate::runtime_scene::settings::fields_of;
use crate::ui_canvas::read_workspace_object as read;
use devx_unity_io::{UnityObject, UnityValue, UnityWorkspaceData, class_name_for, losses};
use devx_unity_schema::{AssetRef, ObjectId, SCHEMA_VERSION, settings::*};
use serde_json::{Map, Value, json};
use unity_asset_binary::reader::ByteOrder;

pub(crate) const FILE_NAME: &str = "project_settings.json";
const STAGE: &str = "project_settings";

const TIME_MANAGER: i32 = 5;
const GRAPHICS_SETTINGS: i32 = 30;
const QUALITY_SETTINGS: i32 = 47;
const PHYSICS_MANAGER: i32 = 55;
const TAG_MANAGER: i32 = 78;

const UNIVERSAL_CLASS: &str = "UniversalRenderPipelineAsset";
/// The `k_AssetVersion` of the assets that [`UNIVERSAL_LAYOUT`] describes.
const UNIVERSAL_VERSION: i64 = 9;

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Int,
    Float,
    Floats(&'static [&'static str]),
    Pointer,
    Pointers,
}

/// The serialized fields of a `UniversalRenderPipelineAsset` in the order they are stored.
/// Source: the `[SerializeField]` fields of that class in the order of their declaration, as the
/// IL2CPP metadata of a 2021.3 player lists them (`dump-il2cpp --filter-type`). A player build
/// stores no type tree for it.
const UNIVERSAL_LAYOUT: [(&str, Kind); 59] = {
    const XY: &[&str] = &["x", "y"];
    const XYZ: &[&str] = &["x", "y", "z"];
    use Kind::{Bool, Float, Floats, Int, Pointer, Pointers};
    [
        ("k_AssetVersion", Int),
        ("k_AssetPreviousVersion", Int),
        ("m_RendererType", Int),
        ("m_RendererData", Pointer),
        ("m_RendererDataList", Pointers),
        ("m_DefaultRendererIndex", Int),
        ("m_RequireDepthTexture", Bool),
        ("m_RequireOpaqueTexture", Bool),
        ("m_OpaqueDownsampling", Int),
        ("m_SupportsTerrainHoles", Bool),
        ("m_StoreActionsOptimization", Int),
        ("m_SupportsHDR", Bool),
        ("m_MSAA", Int),
        ("m_RenderScale", Float),
        ("m_UpscalingFilter", Int),
        ("m_FsrOverrideSharpness", Bool),
        ("m_FsrSharpness", Float),
        ("m_MainLightRenderingMode", Int),
        ("m_MainLightShadowsSupported", Bool),
        ("m_MainLightShadowmapResolution", Int),
        ("m_AdditionalLightsRenderingMode", Int),
        ("m_AdditionalLightsPerObjectLimit", Int),
        ("m_AdditionalLightShadowsSupported", Bool),
        ("m_AdditionalLightsShadowmapResolution", Int),
        ("m_AdditionalLightsShadowResolutionTierLow", Int),
        ("m_AdditionalLightsShadowResolutionTierMedium", Int),
        ("m_AdditionalLightsShadowResolutionTierHigh", Int),
        ("m_ReflectionProbeBlending", Bool),
        ("m_ReflectionProbeBoxProjection", Bool),
        ("m_ShadowDistance", Float),
        ("m_ShadowCascadeCount", Int),
        ("m_Cascade2Split", Float),
        ("m_Cascade3Split", Floats(XY)),
        ("m_Cascade4Split", Floats(XYZ)),
        ("m_CascadeBorder", Float),
        ("m_ShadowDepthBias", Float),
        ("m_ShadowNormalBias", Float),
        ("m_SoftShadowsSupported", Bool),
        ("m_ConservativeEnclosingSphere", Bool),
        ("m_NumIterationsEnclosingSphere", Int),
        ("m_AdditionalLightsCookieResolution", Int),
        ("m_AdditionalLightsCookieFormat", Int),
        ("m_UseSRPBatcher", Bool),
        ("m_SupportsDynamicBatching", Bool),
        ("m_MixedLightingSupported", Bool),
        ("m_SupportsLightLayers", Bool),
        ("m_DebugLevel", Int),
        ("m_UseAdaptivePerformance", Bool),
        ("m_ColorGradingMode", Int),
        ("m_ColorGradingLutSize", Int),
        ("m_UseFastSRGBLinearConversion", Bool),
        ("m_ShadowType", Int),
        ("m_LocalShadowsSupported", Bool),
        ("m_LocalShadowsAtlasResolution", Int),
        ("m_MaxPixelLights", Int),
        ("m_ShadowAtlasResolution", Int),
        ("m_ShaderVariantLogLevel", Int),
        ("m_VolumeFrameworkUpdateMode", Int),
        ("m_ShadowCascades", Int),
    ]
};

fn lose(ws: &UnityWorkspaceData, r: AssetRef, reason: &str) {
    if let Some((file, info)) = ws.object_info(r.file_index, r.path_id) {
        let class = class_name_for(info.type_id);
        losses::record(&file.virtual_path, r.path_id, &class, STAGE, reason);
    }
}

fn identity(ws: &UnityWorkspaceData, r: AssetRef) -> ObjectId {
    ObjectId::new(&ws.files[r.file_index].virtual_path, r.path_id)
}

/// The manager of class `class_id`: the one under `bin/Data` if there is one, else the first
/// by file name. Others get a loss record.
fn manager(ws: &UnityWorkspaceData, class_id: i32) -> Option<AssetRef> {
    let mut found: Vec<_> = ws
        .files
        .iter()
        .enumerate()
        .flat_map(|(file_index, loaded)| {
            let path = loaded.virtual_path.as_str();
            let outside = !path.to_ascii_lowercase().contains("bin/data/");
            loaded
                .file
                .objects
                .iter()
                .filter(move |info| info.type_id == class_id)
                .map(move |info| {
                    let r = AssetRef {
                        file_index,
                        path_id: info.path_id,
                    };
                    ((outside, path, info.path_id), r)
                })
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, other) in found.iter().skip(1) {
        lose(
            ws,
            *other,
            "filter: project_settings.json holds the settings of another file",
        );
    }
    found.first().map(|(_, r)| *r)
}

/// The fields of one serialized object or struct, remembering those that it does not have.
struct Fields<'a, F: Fn(&str) -> Option<&'a UnityValue>> {
    get: F,
    missing: Vec<String>,
}

impl<'a, F: Fn(&str) -> Option<&'a UnityValue>> Fields<'a, F> {
    fn new(get: F) -> Self {
        Self {
            get,
            missing: Vec::new(),
        }
    }

    fn take<T>(&mut self, key: &str, read: impl FnOnce(&'a UnityValue) -> Option<T>) -> Option<T> {
        let found = (self.get)(key).and_then(read);
        if found.is_none() {
            self.missing.push(key.to_owned());
        }
        found
    }

    fn int(&mut self, key: &str) -> Option<i64> {
        self.take(key, int)
    }

    fn float(&mut self, key: &str) -> Option<f32> {
        self.take(key, float)
    }

    fn text(&mut self, key: &str) -> String {
        let found = self.take(key, UnityValue::as_str);
        found.unwrap_or_default().to_owned()
    }

    fn report(self, ws: &UnityWorkspaceData, r: AssetRef, of: &str) {
        if !self.missing.is_empty() {
            let missing = self.missing.join(", ");
            lose(ws, r, &format!("decode: {of}cannot read {missing}"));
        }
    }
}

fn int(value: &UnityValue) -> Option<i64> {
    match value {
        UnityValue::Bool(b) => Some(i64::from(*b)),
        other => other.as_i64(),
    }
}

fn float(value: &UnityValue) -> Option<f32> {
    let found = value
        .as_f64()
        .or_else(|| value.as_i64().map(|n| n as f64))?;
    found.is_finite().then_some(found as f32)
}

/// A `UInt32`, also when it was read as a signed number.
fn bits(value: &UnityValue) -> Option<u32> {
    let n = value.as_i64()?;
    u32::try_from(n)
        .ok()
        .or_else(|| i32::try_from(n).ok().map(|n| n as u32))
}

fn vector(value: &UnityValue) -> Option<[f32; 3]> {
    let map = value.as_object()?;
    let axis = |name: &str| map.get(name).and_then(float);
    Some([axis("x")?, axis("y")?, axis("z")?])
}

fn strings(value: &UnityValue) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// The settings of the input, or `None` when it holds no manager that they come from.
pub(crate) fn extract(ws: &UnityWorkspaceData) -> Option<ProjectSettings> {
    let mut out = ProjectSettings {
        schema_version: SCHEMA_VERSION,
        ..Default::default()
    };
    let mut any = false;
    // The managers that are there, read; one that cannot be read gets a record from the reader.
    let mut open = |class_id: i32, out: &mut ProjectSettings| {
        let r = manager(ws, class_id)?;
        any = true;
        let object = read(ws, r)?;
        let file = &ws.files[r.file_index];
        if out.unity_version.is_empty() {
            out.unity_version.clone_from(&file.file.unity_version);
        }
        out.sources
            .insert(class_name_for(class_id), identity(ws, r));
        Some((r, object))
    };
    if let Some((r, object)) = open(TAG_MANAGER, &mut out) {
        tags(ws, r, &object, &mut out);
    }
    if let Some((r, object)) = open(PHYSICS_MANAGER, &mut out) {
        out.physics = Some(physics(ws, r, &object));
    }
    if let Some((r, object)) = open(TIME_MANAGER, &mut out) {
        let mut fields = Fields::new(|key| object.get(key));
        out.time = Some(TimeSettings {
            fixed_timestep: fields.float("Fixed Timestep"),
            maximum_allowed_timestep: fields.float("Maximum Allowed Timestep"),
            time_scale: fields.float("m_TimeScale"),
            maximum_particle_timestep: fields.float("Maximum Particle Timestep"),
        });
        fields.report(ws, r, "");
    }
    let mut assets = Vec::new();
    if let Some((r, object)) = open(GRAPHICS_SETTINGS, &mut out) {
        match object.get("m_CustomRenderPipeline") {
            Some(pointer) => {
                out.render_pipeline = asset_of(ws, r, pointer, &mut assets);
            }
            None => lose(ws, r, "decode: cannot read m_CustomRenderPipeline"),
        }
    }
    if let Some((r, object)) = open(QUALITY_SETTINGS, &mut out) {
        out.quality = Some(quality(ws, r, &object, &mut assets));
    }
    out.render_pipeline_assets = assets
        .into_iter()
        .map(|asset| pipeline(ws, asset))
        .collect();
    any.then_some(out)
}

fn tags(ws: &UnityWorkspaceData, r: AssetRef, object: &UnityObject, out: &mut ProjectSettings) {
    let mut fields = Fields::new(|key| object.get(key));
    out.tags = fields.take("tags", strings).unwrap_or_default();
    out.layers = fields.take("layers", strings).unwrap_or_default();
    out.sorting_layers = fields
        .take("m_SortingLayers", |v| {
            v.as_array()?
                .iter()
                .map(|layer| {
                    let layer = layer.as_object()?;
                    Some(SortingLayer {
                        name: layer.get("name")?.as_str()?.to_owned(),
                        unique_id: bits(layer.get("uniqueID")?)?,
                    })
                })
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or_default();
    fields.report(ws, r, "");
}

fn physics(ws: &UnityWorkspaceData, r: AssetRef, object: &UnityObject) -> PhysicsSettings {
    let mut fields = Fields::new(|key| object.get(key));
    let settings = PhysicsSettings {
        gravity: fields.take("m_Gravity", vector),
        layer_collision_matrix: fields
            .take("m_LayerCollisionMatrix", |v| {
                let rows = v.as_array()?.iter().map(bits).collect::<Option<Vec<_>>>()?;
                (rows.len() == 32).then_some(rows)
            })
            .unwrap_or_default(),
        fields: fields_of(object),
    };
    fields.report(ws, r, "");
    settings
}

/// The object that `pointer` names, added to `assets` when it is a new one.
fn asset_of(
    ws: &UnityWorkspaceData,
    r: AssetRef,
    pointer: &UnityValue,
    assets: &mut Vec<AssetRef>,
) -> Option<ObjectId> {
    let id = |name: &str| pointer.as_object()?.get(name)?.as_i64();
    let (Some(file_id), Some(path_id)) = (id("m_FileID"), id("m_PathID")) else {
        lose(
            ws,
            r,
            "decode: cannot read the pointer to a render pipeline asset",
        );
        return None;
    };
    if path_id == 0 {
        return None;
    }
    match target(ws, r, file_id, path_id) {
        Ok(found) => {
            if !assets.contains(&found) {
                assets.push(found);
            }
            Some(identity(ws, found))
        }
        Err(why) => {
            lose(
                ws,
                r,
                &format!("decode: a render pipeline asset is left out: {why}"),
            );
            None
        }
    }
}

fn quality(
    ws: &UnityWorkspaceData,
    r: AssetRef,
    object: &UnityObject,
    assets: &mut Vec<AssetRef>,
) -> QualitySettings {
    let mut fields = Fields::new(|key| object.get(key));
    let current_level = fields.int("m_CurrentQuality");
    let entries = fields.take("m_QualitySettings", UnityValue::as_array);
    fields.report(ws, r, "");
    let levels = entries
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, entry)| {
            let map = entry.as_object();
            let mut fields = Fields::new(|key| map.and_then(|map| map.get(key)));
            let pointer = fields.take("customRenderPipeline", Some);
            let level = QualityLevel {
                name: fields.text("name"),
                lod_bias: fields.float("lodBias"),
                maximum_lod_level: fields.int("maximumLODLevel"),
                shadows: fields.int("shadows"),
                shadow_distance: fields.float("shadowDistance"),
                shadow_cascades: fields.int("shadowCascades"),
                pixel_light_count: fields.int("pixelLightCount"),
                anti_aliasing: fields.int("antiAliasing"),
                v_sync_count: fields.int("vSyncCount"),
                render_pipeline: pointer.and_then(|p| asset_of(ws, r, p, assets)),
                fields: json_fields(entry),
            };
            fields.report(ws, r, &format!("quality level {index}: "));
            level
        })
        .collect();
    QualitySettings {
        current_level,
        levels,
    }
}

/// A position in the bytes of a little-endian object.
#[derive(Clone, Copy)]
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let found = self.data.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(found)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn align(&mut self) {
        self.at = self.at.next_multiple_of(4);
    }

    fn int(&mut self) -> Option<i32> {
        self.array().map(i32::from_le_bytes)
    }

    fn float(&mut self) -> Option<f32> {
        self.array().map(f32::from_le_bytes)
    }

    fn bool(&mut self) -> Option<bool> {
        let [byte] = self.array()?;
        self.align();
        (byte < 2).then_some(byte == 1)
    }

    fn pointer(&mut self) -> Option<(i32, i64)> {
        Some((self.int()?, self.array().map(i64::from_le_bytes)?))
    }

    fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.int()?).ok()?;
        let text = String::from_utf8(self.take(len)?.to_vec()).ok()?;
        self.align();
        Some(text)
    }

    fn value(&mut self, kind: Kind) -> Option<Value> {
        let pointer = |(file_id, path_id)| json!({"m_FileID": file_id, "m_PathID": path_id});
        // JSON has no NaN or infinity, so they are written as their names.
        let number = |f: f32| json_fields(&UnityValue::Float(f.into()));
        Some(match kind {
            Kind::Bool => self.bool()?.into(),
            Kind::Int => self.int()?.into(),
            Kind::Float => number(self.float()?),
            Kind::Floats(names) => {
                let mut map = Map::new();
                for &name in names {
                    map.insert(name.to_owned(), number(self.float()?));
                }
                map.into()
            }
            Kind::Pointer => pointer(self.pointer()?),
            Kind::Pointers => {
                let count = usize::try_from(self.int()?).ok()?;
                let mut items = Vec::new();
                for _ in 0..count {
                    items.push(pointer(self.pointer()?));
                }
                items.into()
            }
        })
    }
}

/// What the header of a `MonoBehaviour` says, and where its own fields start.
struct Behaviour<'a> {
    script: (i64, i64),
    name: String,
    rest: Bytes<'a>,
}

fn behaviour(data: &[u8]) -> Option<Behaviour<'_>> {
    let mut bytes = Bytes { data, at: 0 };
    bytes.pointer()?; // m_GameObject
    bytes.bool()?; // m_Enabled
    let (file_id, path_id) = bytes.pointer()?;
    let name = bytes.string()?;
    Some(Behaviour {
        script: (file_id.into(), path_id),
        name,
        rest: bytes,
    })
}

fn universal_fields(mut bytes: Bytes<'_>) -> Option<Map<String, Value>> {
    let mut fields = Map::new();
    for (name, kind) in UNIVERSAL_LAYOUT {
        fields.insert(name.to_owned(), bytes.value(kind)?);
    }
    // A layout that is not this one does not end where the object does.
    (bytes.at == bytes.data.len()).then_some(fields)
}

/// The typed settings of `fields`, and the names of those that cannot be read.
fn universal(fields: Map<String, Value>) -> (UniversalPipeline, Vec<&'static str>) {
    let int = |key: &str| {
        let value = fields.get(key)?;
        value.as_i64().or_else(|| value.as_bool().map(i64::from))
    };
    let flag = |key: &str| int(key).map(|n| n != 0);
    let float = |key: &str| fields.get(key)?.as_f64().map(|n| n as f32);
    let universal = UniversalPipeline {
        shadow_distance: float("m_ShadowDistance"),
        shadow_cascade_count: int("m_ShadowCascadeCount"),
        main_light_shadows: flag("m_MainLightShadowsSupported"),
        main_light_shadowmap_resolution: int("m_MainLightShadowmapResolution"),
        soft_shadows: flag("m_SoftShadowsSupported"),
        render_scale: float("m_RenderScale"),
        msaa_samples: int("m_MSAA"),
        hdr: flag("m_SupportsHDR"),
        fields: Value::Null,
    };
    let missing = [
        ("m_ShadowDistance", universal.shadow_distance.is_none()),
        (
            "m_ShadowCascadeCount",
            universal.shadow_cascade_count.is_none(),
        ),
        (
            "m_MainLightShadowsSupported",
            universal.main_light_shadows.is_none(),
        ),
        (
            "m_MainLightShadowmapResolution",
            universal.main_light_shadowmap_resolution.is_none(),
        ),
        ("m_SoftShadowsSupported", universal.soft_shadows.is_none()),
        ("m_RenderScale", universal.render_scale.is_none()),
        ("m_MSAA", universal.msaa_samples.is_none()),
        ("m_SupportsHDR", universal.hdr.is_none()),
    ];
    let missing = missing
        .iter()
        .filter(|(_, none)| *none)
        .map(|(key, _)| *key);
    let missing = missing.collect();
    let universal = UniversalPipeline {
        fields: Value::Object(fields),
        ..universal
    };
    (universal, missing)
}

/// The class of the `MonoScript` that the `MonoBehaviour` `r` points at.
fn script_class(ws: &UnityWorkspaceData, r: AssetRef, pointer: (i64, i64)) -> Option<String> {
    let script = target(ws, r, pointer.0, pointer.1).ok()?;
    let object = read(ws, script)?;
    Some(object.get("m_ClassName")?.as_str()?.to_owned())
}

/// The pipeline asset `r`, with its settings if it is a Universal one that can be decoded.
fn pipeline(ws: &UnityWorkspaceData, r: AssetRef) -> RenderPipelineAsset {
    let mut asset = RenderPipelineAsset {
        id: identity(ws, r),
        name: String::new(),
        class: String::new(),
        universal: None,
    };
    let fields = ws
        .object_info(r.file_index, r.path_id)
        .and_then(|(loaded, info)| {
            // With a type tree the file says itself what the fields are.
            if loaded.file.enable_type_tree {
                let object = read(ws, r)?;
                let script = resolve_pptr_ref(ws, r.file_index, object.get("m_Script")?)?;
                asset.name = object.name().unwrap_or_default();
                asset.class = read(ws, script)?.get("m_ClassName")?.as_str()?.to_owned();
                let typed = object.get("m_ShadowDistance").is_some();
                let fields = fields_of(&object);
                return fields.as_object().filter(|_| typed).cloned();
            }
            if !matches!(loaded.file.header.byte_order(), ByteOrder::Little) {
                return None;
            }
            let found = behaviour(loaded.file.object_bytes(info).ok()?)?;
            asset.class = script_class(ws, r, found.script).unwrap_or_default();
            asset.name = found.name;
            let mut version = found.rest;
            let known = asset.class == UNIVERSAL_CLASS
                && version.int().map(i64::from) == Some(UNIVERSAL_VERSION);
            known.then(|| universal_fields(found.rest)).flatten()
        });
    if asset.class == UNIVERSAL_CLASS
        && let Some((universal, missing)) = fields.map(universal)
    {
        if !missing.is_empty() {
            let missing = missing.join(", ");
            lose(ws, r, &format!("decode: cannot read {missing}"));
        }
        asset.universal = Some(universal);
    }
    if asset.universal.is_none() {
        let class = match asset.class.as_str() {
            "" => "an unknown class",
            class => class,
        };
        let reason =
            format!("decode: the settings of the render pipeline asset of {class} are not decoded");
        lose(ws, r, &reason);
    }
    asset
}

#[cfg(test)]
mod tests;
