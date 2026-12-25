//! The `scene_settings` of a hierarchy document: fog, ambient light, sky, sun and lightmaps of
//! each scene file that it holds.
//!
//! What a scene names and the export does not hold gets a loss record.

use super::particles::{Destination, ParticleExport, json_fields, target};
use super::{identity, read};
use crate::names::Names;
use devx_unity_io::{UnityObject, UnityValue, UnityWorkspaceData, class_name_for, losses};
use devx_unity_schema::{AssetRef, ObjectId, settings::*};
use serde_json::Value;
use std::collections::BTreeSet;

const RENDER_SETTINGS: i32 = 104;
const LIGHTMAP_SETTINGS: i32 = 157;
/// The stage of what a document lacks of the settings of its scene.
pub(crate) const STAGE: &str = "scene_settings";
const SKYBOX_FILES: Destination = Destination {
    dir: "skybox",
    stage: STAGE,
};
const LIGHTMAP_NOTE: &str =
    "baked lightmaps exist; their textures are not exported and nothing renders them yet";

/// What one hierarchy document takes of the settings, and the objects that it then holds.
#[derive(Default)]
pub(crate) struct SettingsUsed {
    pub settings: Vec<SceneSettings>,
    written: Vec<AssetRef>,
}

impl SettingsUsed {
    /// Reports what the document at `path` holds, once it is written.
    pub(crate) fn mark(&self, ws: &UnityWorkspaceData, path: &str) {
        for r in &self.written {
            if let Some(file) = ws.files.get(r.file_index) {
                losses::written(path, &file.virtual_path, r.path_id);
            }
        }
    }
}

fn lose(ws: &UnityWorkspaceData, r: AssetRef, class: &str, reason: &str) {
    if let Some(file) = ws.files.get(r.file_index) {
        losses::record(&file.virtual_path, r.path_id, class, STAGE, reason);
    }
}

fn objects_of(
    ws: &UnityWorkspaceData,
    file_index: usize,
    class_id: i32,
) -> impl Iterator<Item = AssetRef> + '_ {
    ws.files[file_index]
        .file
        .objects
        .iter()
        .filter(move |info| info.type_id == class_id)
        .map(move |info| AssetRef {
            file_index,
            path_id: info.path_id,
        })
}

/// The settings of the scene files that hold `roots`. The textures of their skyboxes are
/// written under the names of `names`.
pub(crate) fn collect(
    ws: &UnityWorkspaceData,
    names: &mut Names,
    materials: &mut ParticleExport,
    max_texture_dim: Option<u32>,
    roots: &[AssetRef],
) -> SettingsUsed {
    let mut used = SettingsUsed::default();
    let files: BTreeSet<usize> = roots.iter().map(|r| r.file_index).collect();
    for file_index in files {
        if file_index >= ws.files.len() {
            continue;
        }
        for r in objects_of(ws, file_index, RENDER_SETTINGS) {
            let Some(object) = read(ws, r) else {
                continue;
            };
            let mut scene = Reader {
                ws,
                r,
                object: &object,
                missing: Vec::new(),
            };
            let skybox = scene
                .reference("m_SkyboxMaterial", "skybox material")
                .and_then(|sky| {
                    let found = materials.material_with_textures(
                        ws,
                        names,
                        max_texture_dim,
                        sky,
                        SKYBOX_FILES,
                    );
                    if found.is_none() {
                        let reason = "decode: the skybox material could not be read";
                        lose(ws, r, "RenderSettings", reason);
                    } else {
                        used.written.push(sky);
                    }
                    found
                });
            let mut settings = scene.settings();
            settings.skybox = skybox.map(|(material, textures)| Skybox { material, textures });
            used.written.push(r);
            if let Some((lightmaps, source)) = lightmaps(ws, file_index) {
                settings.lightmaps = lightmaps;
                used.written.push(source);
            }
            used.settings.push(settings);
        }
    }
    used
}

/// Reads the fields of one object and remembers those that it does not have.
struct Reader<'a> {
    ws: &'a UnityWorkspaceData,
    r: AssetRef,
    object: &'a UnityObject,
    missing: Vec<String>,
}

impl Reader<'_> {
    fn number(&mut self, key: &str) -> f64 {
        let found = self.object.get(key).and_then(number);
        match found.filter(|n| n.is_finite()) {
            Some(n) => n,
            None => {
                self.missing.push(key.to_owned());
                0.0
            }
        }
    }

    fn color(&mut self, key: &str) -> [f32; 4] {
        let map = self.object.get(key).and_then(UnityValue::as_object);
        ["r", "g", "b", "a"].map(|channel| {
            let found = map.and_then(|m| m.get(channel)).and_then(number);
            match found.filter(|n| n.is_finite()) {
                Some(n) => n as f32,
                None => {
                    self.missing.push(format!("{key}.{channel}"));
                    0.0
                }
            }
        })
    }

    /// The object that the field `key` points at; `None` for a null pointer.
    fn reference(&mut self, key: &str, what: &str) -> Option<AssetRef> {
        let Some(map) = self.object.get(key).and_then(UnityValue::as_object) else {
            self.missing.push(key.to_owned());
            return None;
        };
        let id = |name: &str| map.get(name).and_then(UnityValue::as_i64).unwrap_or(0);
        let (file_id, path_id) = (id("m_FileID"), id("m_PathID"));
        if path_id == 0 {
            return None;
        }
        target(self.ws, self.r, file_id, path_id)
            .map_err(|why| {
                let reason = format!("decode: the {what} is left out: {why}");
                lose(self.ws, self.r, "RenderSettings", &reason);
            })
            .ok()
    }

    /// Everything but the skybox and the lightmaps.
    fn settings(mut self) -> SceneSettings {
        let fog_mode = self.number("m_FogMode");
        let fog = Fog {
            enabled: self.number("m_Fog") != 0.0,
            mode: match fog_mode as i64 {
                1 => Some(FogMode::Linear),
                2 => Some(FogMode::Exponential),
                3 => Some(FogMode::ExponentialSquared),
                _ => None,
            },
            color: self.color("m_FogColor"),
            density: self.number("m_FogDensity") as f32,
            start: self.number("m_LinearFogStart") as f32,
            end: self.number("m_LinearFogEnd") as f32,
        };
        let ambient_mode = self.number("m_AmbientMode");
        let ambient = Ambient {
            mode: match ambient_mode as i64 {
                0 => Some(AmbientMode::Skybox),
                1 => Some(AmbientMode::Trilight),
                3 => Some(AmbientMode::Flat),
                4 => Some(AmbientMode::Custom),
                _ => None,
            },
            sky_color: self.color("m_AmbientSkyColor"),
            equator_color: self.color("m_AmbientEquatorColor"),
            ground_color: self.color("m_AmbientGroundColor"),
            intensity: self.number("m_AmbientIntensity") as f32,
            probe: self.probe(),
        };
        for (known, field, value) in [
            (fog.mode.is_some(), "m_FogMode", fog_mode),
            (ambient.mode.is_some(), "m_AmbientMode", ambient_mode),
        ] {
            if !known && !self.missing.iter().any(|m| m == field) {
                let reason = format!("decode: the value {value} of `{field}` is not known");
                lose(self.ws, self.r, "RenderSettings", &reason);
            }
        }
        let sun = self
            .reference("m_Sun", "sun")
            .map(|sun| identity(self.ws, sun));
        // `DefaultReflectionMode` 1 takes the cubemap that the scene names.
        if self.number("m_DefaultReflectionMode") == 1.0
            && self
                .reference("m_CustomReflection", "custom reflection")
                .is_some()
        {
            let reason = "filter: the custom reflection cubemap is not exported";
            lose(self.ws, self.r, "RenderSettings", reason);
        }
        if !self.missing.is_empty() {
            let missing = self.missing.join(", ");
            let reason = format!("decode: zero was taken for {missing}, which cannot be read");
            lose(self.ws, self.r, "RenderSettings", &reason);
        }
        SceneSettings {
            source: identity(self.ws, self.r),
            fog,
            ambient,
            skybox: None,
            sun,
            lightmaps: None,
            fields: fields_of(self.object),
        }
    }

    fn probe(&mut self) -> Option<Vec<f32>> {
        let map = self
            .object
            .get("m_AmbientProbe")
            .and_then(UnityValue::as_object);
        let values: Option<Vec<f32>> = (0..27)
            .map(|i| {
                let value = map?.get(&format!("sh[{i:>2}]")).and_then(number)?;
                value.is_finite().then_some(value as f32)
            })
            .collect();
        match values {
            Some(values) => values.iter().any(|&v| v != 0.0).then_some(values),
            None => {
                self.missing.push("m_AmbientProbe".to_owned());
                None
            }
        }
    }
}

fn number(value: &UnityValue) -> Option<f64> {
    match value {
        UnityValue::Bool(b) => Some(f64::from(u8::from(*b))),
        other => other.as_f64().or_else(|| other.as_i64().map(|n| n as f64)),
    }
}

/// Every serialized field of `object`.
pub(crate) fn fields_of(object: &UnityObject) -> Value {
    Value::Object(
        object
            .class
            .properties()
            .iter()
            .map(|(key, value)| (key.clone(), json_fields(value)))
            .collect(),
    )
}

/// The baked lightmaps of a scene file and the `LightmapSettings` that was read for them.
fn lightmaps(ws: &UnityWorkspaceData, file_index: usize) -> Option<(Option<Lightmaps>, AssetRef)> {
    let r = objects_of(ws, file_index, LIGHTMAP_SETTINGS).next()?;
    let object = read(ws, r)?;
    let class = class_name_for(LIGHTMAP_SETTINGS);
    let Some(entries) = object.get("m_Lightmaps").and_then(UnityValue::as_array) else {
        lose(ws, r, &class, "decode: `m_Lightmaps` cannot be read");
        return Some((None, r));
    };
    let map_of = |value: &UnityValue| -> Option<(i64, i64)> {
        let map = value.as_object()?;
        let id = |name: &str| map.get(name).and_then(UnityValue::as_i64);
        Some((id("m_FileID")?, id("m_PathID")?))
    };
    let texture = |entry: &UnityValue, key: &str| -> Option<ObjectId> {
        let (file_id, path_id) = entry.as_object()?.get(key).and_then(map_of)?;
        if path_id == 0 {
            return None;
        }
        match target(ws, r, file_id, path_id) {
            Ok(found) => {
                if let Some(file) = ws.files.get(found.file_index) {
                    let reason = "filter: a baked lightmap, which nothing renders yet";
                    losses::hint(&file.virtual_path, path_id, losses::HINT_USE, reason);
                }
                Some(identity(ws, found))
            }
            Err(why) => {
                let reason = format!("decode: a lightmap texture is left out: {why}");
                lose(ws, r, &class, &reason);
                None
            }
        }
    };
    let maps: Vec<Lightmap> = entries
        .iter()
        .map(|entry| Lightmap {
            color: texture(entry, "m_Lightmap"),
            directional: texture(entry, "m_DirLightmap"),
            shadow_mask: texture(entry, "m_ShadowMask"),
        })
        .collect();
    let probes = object.get("m_LightProbes").and_then(map_of);
    if probes.is_some_and(|(_, path_id)| path_id != 0) {
        lose(
            ws,
            r,
            &class,
            "filter: the baked light probes are not exported",
        );
    }
    if maps.is_empty() {
        return Some((None, r));
    }
    let reason = format!(
        "filter: the {} baked lightmaps are not exported",
        maps.len()
    );
    lose(ws, r, &class, &reason);
    let mode = object.get("m_LightmapsMode").and_then(UnityValue::as_i64);
    let lightmaps = Lightmaps {
        source: identity(ws, r),
        mode: mode.and_then(|m| i32::try_from(m).ok()),
        maps,
        note: LIGHTMAP_NOTE.to_owned(),
    };
    Some((Some(lightmaps), r))
}

#[cfg(test)]
mod tests;
