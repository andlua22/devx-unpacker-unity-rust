//! What a glTF material cannot hold of a Unity `Material`: the `devx_material` extra, and the
//! shader names that make a game's materials more than the generic glTF approximation.

mod builtin;

use crate::material::{DecodedMaterial, MaterialTextureSlot, parse_kv_pairs};
use devx_unity_io::UnityValue;
use devx_unity_schema::ObjectId;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use unity_asset_binary::object::UnityObject;

/// The version of the `devx_material` object.
const VERSION: u32 = 1;

/// Shader names of one game that change how its materials become glTF materials. The exporter
/// knows none of its own: without rules every material gets the generic approximation and its
/// `devx_material` extra.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderRules {
    /// Blinn-Phong surfaces: `_SpecColor` becomes `KHR_materials_specular`, the normal map is
    /// `_NSMap`, smoothness and occlusion come from texture alpha, and there is no emission.
    pub simple_lit: Vec<String>,
    /// Surfaces without specular highlights and without emission.
    pub diffuse: Vec<String>,
    /// Splat terrain, written as the `devx_terrain` extra.
    pub terrain: Option<TerrainRules>,
}

/// Which materials with a `_Control` map are splat terrain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainRules {
    /// How many `_Splat<i>` layers each shader reads.
    pub layers: BTreeMap<String, usize>,
    /// Other shaders whose name contains this read four layers.
    pub family: String,
    /// The name taken for a shader whose own name is not known. `{layers}` stands for the
    /// number of bound `_Splat<i>` maps.
    pub assumed: String,
}

impl TerrainRules {
    pub(crate) fn assumed_name(&self, bound_layers: usize) -> String {
        self.assumed
            .replace("{layers}", &bound_layers.max(1).to_string())
    }

    pub(crate) fn layers_of(&self, shader: &str) -> Option<usize> {
        self.layers.get(shader).copied().or_else(|| {
            (!self.family.is_empty() && shader.contains(&self.family)).then_some(4)
        })
    }
}

/// The name of the shader that `Resources/unity_builtin_extra` holds at `path_id`.
pub fn builtin_shader_name(path_id: i64) -> Option<&'static str> {
    let index = builtin::SHADERS
        .binary_search_by_key(&path_id, |&(id, _)| id)
        .ok()?;
    Some(builtin::SHADERS[index].1)
}

/// A value of a pass's render state: a constant, or the material property that sets it.
#[derive(Debug, Clone)]
struct StateValue {
    property: Option<String>,
    value: f64,
}

/// What a material needs of its `Shader` object.
#[derive(Debug, Clone, Default)]
pub(crate) struct ShaderFacts {
    pub name: Option<String>,
    /// The `Queue` tag, which applies when the material has no queue of its own.
    queue: Option<String>,
    /// `m_State` of the pass that draws the surface, by the names of its fields.
    state: HashMap<&'static str, StateValue>,
    pass: Option<String>,
    /// The defaults of the properties, for state that names one the material does not store.
    defaults: HashMap<String, f64>,
    /// `_EmissionMap` packs other data, and only its blue channel glows, as the property's own
    /// description says ("Metallic(G) Emission(B) Noise(A)").
    pub emission_in_blue: bool,
}

/// A field of a pass's render state.
fn state_value(owner: &IndexMap<String, UnityValue>, field: &str) -> Option<StateValue> {
    let entry = owner.get(field)?.as_object()?;
    let value = entry.get("val").and_then(number)?;
    let property = entry
        .get("name")
        .and_then(UnityValue::as_str)
        .filter(|name| !name.is_empty() && *name != "<noninit>")
        .map(str::to_owned);
    Some(StateValue { property, value })
}

/// Whether the pass is not one for shadows, depth or another auxiliary purpose.
fn is_surface_pass(state: &IndexMap<String, UnityValue>) -> bool {
    let tags = tags_of(state);
    tag(&tags, "lightmode")
        .is_none_or(|mode| !AUXILIARY_PASSES.contains(&mode.to_ascii_lowercase().as_str()))
}

/// Whether the pass can write colour. A depth pre-pass has a constant `ColorMask 0`.
fn writes_color(state: &IndexMap<String, UnityValue>) -> bool {
    let target = state.get("rtBlend0").and_then(UnityValue::as_object);
    target
        .and_then(|target| state_value(target, "colMask"))
        .is_none_or(|mask| mask.property.is_some() || mask.value != 0.0)
}

/// Whether the pass always culls front faces, and so draws only the inside of a closed mesh.
fn culls_front(state: &IndexMap<String, UnityValue>) -> bool {
    state_value(state, "culling")
        .is_some_and(|cull| cull.property.is_none() && cull.value == 1.0)
}

/// Passes that do not draw the surface itself.
const AUXILIARY_PASSES: &[&str] = &[
    "shadowcaster",
    "depthonly",
    "depthnormals",
    "depthnormalsonly",
    "meta",
    "motionvectors",
    "sceneselectionpass",
    "picking",
];

const BLEND_FIELDS: &[(&str, &str, &str)] = &[
    ("src", "srcBlend", "_SrcBlend"),
    ("dst", "destBlend", "_DstBlend"),
    ("src_alpha", "srcBlendAlpha", "_SrcBlendAlpha"),
    ("dst_alpha", "destBlendAlpha", "_DstBlendAlpha"),
    ("op", "blendOp", "_BlendOp"),
    ("op_alpha", "blendOpAlpha", "_BlendOpAlpha"),
];

const PASS_FIELDS: &[(&str, &str, &str)] = &[
    ("cull", "culling", "_Cull"),
    ("zwrite", "zWrite", "_ZWrite"),
    ("ztest", "zTest", "_ZTest"),
];

fn number(value: &UnityValue) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|n| n as f64))
}

fn tags_of(owner: &IndexMap<String, UnityValue>) -> Vec<(String, String)> {
    let Some(tags) = owner
        .get("m_Tags")
        .and_then(UnityValue::as_object)
        .and_then(|t| t.get("tags"))
    else {
        return Vec::new();
    };
    parse_kv_pairs(tags)
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_ascii_lowercase(), value.as_str()?.to_owned())))
        .collect()
}

fn tag<'a>(tags: &'a [(String, String)], key: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

impl ShaderFacts {
    pub fn read(shader: &UnityObject) -> Self {
        let mut facts = Self::default();
        let Some(form) = shader
            .class
            .properties()
            .get("m_ParsedForm")
            .and_then(UnityValue::as_object)
        else {
            return facts;
        };
        facts.name = form
            .get("m_Name")
            .and_then(UnityValue::as_str)
            .map(str::to_owned);
        let properties = form
            .get("m_PropInfo")
            .and_then(UnityValue::as_object)
            .and_then(|info| info.get("m_Props"))
            .and_then(UnityValue::as_array);
        for property in properties.into_iter().flatten() {
            let Some(property) = property.as_object() else {
                continue;
            };
            let Some(name) = property.get("m_Name").and_then(UnityValue::as_str) else {
                continue;
            };
            if let Some(default) = property.get("m_DefValue[0]").and_then(number) {
                facts.defaults.insert(name.to_owned(), default);
            }
            facts.emission_in_blue |= name == "_EmissionMap"
                && property
                    .get("m_Description")
                    .and_then(UnityValue::as_str)
                    .is_some_and(|text| text.contains("Emission(B)"));
        }
        // The first subshader is the one for the most capable hardware.
        let Some(subshader) = form
            .get("m_SubShaders")
            .and_then(UnityValue::as_array)
            .and_then(|all| all.first())
            .and_then(UnityValue::as_object)
        else {
            return facts;
        };
        facts.queue = tag(&tags_of(subshader), "queue").map(str::to_owned);
        // Each pass with whether it is a normal one: a `UsePass` (1) and a `GrabPass` (2) have
        // no state of their own.
        let passes: Vec<_> = subshader
            .get("m_Passes")
            .and_then(UnityValue::as_array)
            .into_iter()
            .flatten()
            .filter_map(UnityValue::as_object)
            .filter_map(|pass| {
                let state = pass.get("m_State").and_then(UnityValue::as_object)?;
                let kind = pass.get("m_Type").and_then(number);
                Some((kind.is_none_or(|kind| kind == 0.0), state))
            })
            .collect();
        let surface = || {
            let normal = passes.iter().filter(|(normal, _)| *normal);
            normal
                .map(|&(_, state)| state)
                .filter(|state| is_surface_pass(state))
        };
        // A shader may draw the back faces in colour ahead of the forward pass.
        let Some(state) = surface()
            .find(|state| writes_color(state) && !culls_front(state))
            .or_else(|| surface().find(|state| writes_color(state)))
            .or_else(|| surface().next())
            .or_else(|| passes.first().map(|&(_, state)| state))
        else {
            return facts;
        };
        if facts.queue.is_none() {
            facts.queue = tag(&tags_of(state), "queue").map(str::to_owned);
        }
        facts.pass = state
            .get("m_Name")
            .and_then(UnityValue::as_str)
            .map(str::to_owned);
        let target = state.get("rtBlend0").and_then(UnityValue::as_object);
        for &(key, field, _) in BLEND_FIELDS {
            if let Some(value) = target.and_then(|target| state_value(target, field)) {
                facts.state.insert(key, value);
            }
        }
        if let Some(value) = target.and_then(|target| state_value(target, "colMask")) {
            facts.state.insert("color_mask", value);
        }
        for &(key, field, _) in PASS_FIELDS {
            if let Some(value) = state_value(state, field) {
                facts.state.insert(key, value);
            }
        }
        facts
    }
}

/// Unity's enums are stored as floats.
fn state_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < f64::from(i32::MAX) {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn stored(material: &DecodedMaterial, property: &str) -> Option<f64> {
    let float = material.floats.iter().find(|(name, _)| name == property);
    float.map(|&(_, v)| f64::from(v)).or_else(|| {
        let int = material.ints.iter().find(|(name, _)| name == property);
        int.map(|&(_, v)| f64::from(v))
    })
}

/// Blend, cull and depth state, with Unity's `BlendMode`, `BlendOp`, `CullMode` (0 off,
/// 1 front, 2 back), `CompareFunction` and `ColorWriteMask` numbers.
///
/// With the shader, a field comes from the pass, or from the property the pass names. Without
/// it, only what the material stores under URP's usual names is known, and the shader may not
/// use it. `null` when neither says anything.
fn render_state(material: &DecodedMaterial, facts: Option<&ShaderFacts>) -> Value {
    let facts = facts.filter(|facts| !facts.state.is_empty());
    let value = |key: &str, usual: &str| match facts {
        Some(facts) => facts.state.get(key).map(|state| {
            state
                .property
                .as_deref()
                .and_then(|name| {
                    stored(material, name).or_else(|| facts.defaults.get(name).copied())
                })
                .unwrap_or(state.value)
        }),
        None => stored(material, usual),
    };
    let mut known = false;
    let mut field = |key: &str, usual: &str| {
        let value = value(key, usual);
        known |= value.is_some();
        value.map_or(Value::Null, state_number)
    };
    let blend: Map<String, Value> = BLEND_FIELDS
        .iter()
        .map(|&(key, _, usual)| (key.to_owned(), field(key, usual)))
        .collect();
    let mut state = Map::new();
    for &(key, _, usual) in PASS_FIELDS {
        state.insert(key.to_owned(), field(key, usual));
    }
    state.insert("color_mask".to_owned(), field("color_mask", "_ColorMask"));
    if !known {
        return Value::Null;
    }
    state.insert("blend".to_owned(), blend.into());
    let source = if facts.is_some() { "shader" } else { "material" };
    state.insert("source".to_owned(), source.into());
    if let Some(pass) = facts.and_then(|f| f.pass.as_deref()).filter(|p| !p.is_empty()) {
        state.insert("pass".to_owned(), pass.into());
    }
    state.into()
}

/// The shader that a material refers to.
pub(crate) struct ShaderOfMaterial<'a> {
    pub id: ObjectId,
    pub name: Option<&'a str>,
    pub facts: Option<&'a ShaderFacts>,
}

/// One texture property of a material.
pub(crate) struct TextureBinding<'a> {
    pub slot: &'a MaterialTextureSlot,
    /// `None` for a property without a texture.
    pub texture: Option<ObjectId>,
}

/// The `devx_material` extra, and the names of the values that are not finite and so are
/// written as `null`.
///
/// Every saved property of the material is in it, whatever the shader, with Unity's names and
/// values: colours are not clamped, and `scale` and `offset` are not converted to glTF UVs.
/// The exporter adds the `index` of a texture once it knows every texture of the file.
pub(crate) fn devx_material(
    source: ObjectId,
    object: &UnityObject,
    material: &DecodedMaterial,
    shader: Option<&ShaderOfMaterial<'_>>,
    textures: &[TextureBinding<'_>],
) -> (Value, Vec<String>) {
    let mut non_finite = Vec::new();
    let mut check = |name: &str, values: &[f32]| {
        if values.iter().any(|v| !v.is_finite()) {
            non_finite.push(name.to_owned());
        }
    };
    let mut floats = Map::new();
    for (name, value) in &material.floats {
        check(name, &[*value]);
        floats.insert(name.clone(), json!(value));
    }
    let ints: Map<String, Value> = material
        .ints
        .iter()
        .map(|(name, value)| (name.clone(), json!(value)))
        .collect();
    let mut colors = Map::new();
    for (name, value) in &material.colors {
        check(name, value);
        colors.insert(name.clone(), json!(value));
    }
    let mut slots = Map::new();
    for binding in textures {
        let slot = binding.slot;
        // A scale or offset that is not finite is recorded with `devx_texture_st`.
        let mut entry = Map::new();
        entry.insert("scale".to_owned(), json!(slot.scale));
        entry.insert("offset".to_owned(), json!(slot.offset));
        entry.insert("texture".to_owned(), json!(binding.texture));
        slots.insert(slot.property_name.clone(), entry.into());
    }

    let props = object.class.properties();
    let strings = |key: &str| -> Vec<&str> {
        let array = props.get(key).and_then(UnityValue::as_array);
        array
            .into_iter()
            .flatten()
            .filter_map(UnityValue::as_str)
            .collect()
    };
    let mut keywords: Vec<&str> = material.valid_keywords.iter().map(String::as_str).collect();
    // Before Unity 2021 the keywords are one string.
    if let Some(old) = props.get("m_ShaderKeywords").and_then(UnityValue::as_str) {
        keywords.extend(old.split_whitespace());
    }
    let tags: Map<String, Value> = material
        .string_tags
        .iter()
        .map(|(key, value)| (key.clone(), json!(value)))
        .collect();

    let state = render_state(material, shader.and_then(|s| s.facts));
    let shader = shader.map(|shader| {
        json!({
            "name": shader.name,
            "source_file": shader.id.source_file,
            "path_id": shader.id.path_id,
            "queue": shader.facts.and_then(|f| f.queue.as_deref()),
        })
    });
    let extra = json!({
        "version": VERSION,
        "source_file": source.source_file,
        "path_id": source.path_id,
        "shader": shader,
        "keywords": keywords,
        "invalid_keywords": strings("m_InvalidKeywords"),
        "render_queue": material.render_queue,
        "tags": tags,
        "disabled_passes": strings("disabledShaderPasses"),
        "floats": floats,
        "ints": ints,
        "colors": colors,
        "textures": slots,
        "render_state": state,
    });
    (extra, non_finite)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_table_is_sorted_and_names_the_usual_shaders() {
        assert!(builtin::SHADERS.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (path_id, name) in [
            (7, "Legacy Shaders/Diffuse"),
            (46, "Standard"),
            (200, "Legacy Shaders/Particles/Additive"),
            (10720, "Mobile/Particles/Additive"),
            (10753, "Sprites/Default"),
        ] {
            assert_eq!(builtin_shader_name(path_id), Some(name), "{path_id}");
        }
        assert_eq!(builtin_shader_name(0), None);
    }

    #[test]
    fn without_the_shader_only_what_the_material_stores_is_state() {
        let mut material = DecodedMaterial {
            name: "glow".into(),
            shader_file_id: 0,
            shader_path_id: 1,
            render_queue: -1,
            valid_keywords: vec![],
            string_tags: vec![],
            textures: vec![],
            colors: vec![],
            floats: vec![("_Smoothness".into(), 0.5)],
            ints: vec![],
        };
        assert_eq!(render_state(&material, None), Value::Null);
        material.floats.extend([("_SrcBlend".into(), 5.0), ("_Cull".into(), 0.0)]);
        material.ints.push(("_ZWrite".into(), 0));
        let state = render_state(&material, None);
        assert_eq!(state["source"], "material");
        assert_eq!((&state["blend"]["src"], &state["blend"]["dst"]), (&json!(5), &Value::Null));
        assert_eq!((&state["cull"], &state["zwrite"]), (&json!(0), &json!(0)));
    }
}
