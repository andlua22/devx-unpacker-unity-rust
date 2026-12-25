//! Names what the curves and events of a decoded clip point at: node paths, properties,
//! scripts and objects.
//!
//! Unity stores a CRC32 of the node path and of the property. A name is only given when a
//! string of the loaded files, or a field that every file spells the same, has that CRC32.
//! What stays without a name is unknown, and the export records it.

use devx_unity_io::{
    UnityObject, UnityValue, UnityWorkspaceData, class_name_for, extract_i32_field,
    extract_i64_field, losses::LossScope, read_object,
};
use devx_unity_schema::{ClipCurve, ClipObjectRef, DecodedAnimationClip, unity_path_crc32};
use std::collections::HashMap;

/// Serialized fields of Unity's own classes, for when no component of the class is loaded.
const KNOWN_PROPERTIES: [&str; 15] = [
    "m_IsActive",
    "m_Enabled",
    "m_Time",
    "m_Alpha",
    "m_AnchoredPosition.x",
    "m_AnchoredPosition.y",
    "m_SizeDelta.x",
    "m_SizeDelta.y",
    "m_LocalPosition.x",
    "m_LocalPosition.y",
    "m_LocalPosition.z",
    "m_Color.r",
    "m_Color.g",
    "m_Color.b",
    "m_Color.a",
];

/// The root motion curves of an `Animator` by their index. Source: the muscle order of
/// AssetRipper's `HumanPoseMuscle`; in lite4.0.apk the curves 10 to 13 are unit quaternions.
/// The muscles after them are not listed here.
const ROOT_MOTION: [&str; 14] = [
    "MotionT.x",
    "MotionT.y",
    "MotionT.z",
    "MotionQ.x",
    "MotionQ.y",
    "MotionQ.z",
    "MotionQ.w",
    "RootT.x",
    "RootT.y",
    "RootT.z",
    "RootQ.x",
    "RootQ.y",
    "RootQ.z",
    "RootQ.w",
];

/// What the top four bits of a material property curve pick: a part of a vector, of a colour,
/// or the number itself. Source: the values in lite4.0.apk against its material properties
/// (`_ST` vectors use 0 to 3, colours 4 to 7, numbers 8).
const MATERIAL_PARTS: [&str; 9] = [".x", ".y", ".z", ".w", ".r", ".g", ".b", ".a", ""];

/// Unity's `BindingCustomType` of a blend shape weight, a material property and a muscle.
/// Source: AssetStudio's `AnimationClipConverter`.
const BLEND_SHAPE: u8 = 20;
const RENDERER_MATERIAL: u8 = 22;
const ANIMATOR_MUSCLE: u8 = 8;

/// Components of one class whose fields are collected.
const SAMPLES: usize = 8;

type Names = HashMap<u32, String>;

/// A loaded object: the index of its file and its path id.
type Object = (usize, i64);

/// Indexes the loaded files, each part when a curve first needs it.
#[derive(Default)]
pub struct ClipResolver {
    /// How many files the indices are of.
    files: usize,
    avatar_paths: Option<Names>,
    node_paths: Option<Names>,
    materials: Option<Names>,
    blend_shapes: Option<Names>,
    class_fields: HashMap<i32, Names>,
    script_fields: Option<HashMap<Object, Names>>,
}

fn read(ws: &UnityWorkspaceData, file: usize, path_id: i64) -> Option<UnityObject> {
    let (loaded, info) = ws.object_info(file, path_id)?;
    read_object(loaded, info).ok()
}

/// Every loaded object of a class.
fn objects_of(ws: &UnityWorkspaceData, class_id: i32) -> impl Iterator<Item = Object> + '_ {
    ws.files.iter().enumerate().flat_map(move |(file, loaded)| {
        let of_class = loaded
            .file
            .objects
            .iter()
            .filter(move |o| o.type_id == class_id);
        of_class.map(move |o| (file, o.path_id))
    })
}

/// The object a reference from `file` points to, if its file is loaded.
fn target(ws: &UnityWorkspaceData, file: usize, file_id: i32, path_id: i64) -> Option<Object> {
    if path_id == 0 {
        return None;
    }
    let file = if file_id == 0 {
        file
    } else {
        ws.resolve_external_file(file, file_id)?
    };
    ws.object_info(file, path_id).map(|_| (file, path_id))
}

fn pptr_target(ws: &UnityWorkspaceData, file: usize, value: Option<&UnityValue>) -> Option<Object> {
    let map = value?.as_object()?;
    let file_id = map.get("m_FileID").and_then(extract_i32_field).unwrap_or(0);
    let path_id = map.get("m_PathID").and_then(extract_i64_field)?;
    target(ws, file, file_id, path_id)
}

fn name_of(object: &UnityObject) -> Option<String> {
    let field = |key| {
        object
            .get(key)
            .and_then(UnityValue::as_str)
            .filter(|s| !s.is_empty())
    };
    match field("m_ClassName") {
        Some(class) => Some(match field("m_Namespace") {
            Some(namespace) => format!("{namespace}.{class}"),
            None => class.to_owned(),
        }),
        None => field("m_Name").map(str::to_owned),
    }
}

/// Fills in what a reference points to.
fn name_object(ws: &UnityWorkspaceData, file: usize, reference: &mut ClipObjectRef) {
    let Some((target_file, path_id)) = target(ws, file, reference.file_id, reference.path_id)
    else {
        return;
    };
    let Some((loaded, info)) = ws.object_info(target_file, path_id) else {
        return;
    };
    reference.source_file = Some(loaded.virtual_path.clone());
    reference.class = Some(class_name_for(info.type_id));
    reference.name = read_object(loaded, info).ok().as_ref().and_then(name_of);
}

/// The property path of every field, as Unity writes it in a curve binding.
fn field_paths(value: &UnityValue, path: &str, depth: u8, out: &mut Names) {
    if depth == 0 {
        return;
    }
    let mut field = |path: String, value| {
        field_paths(value, &path, depth - 1, out);
        out.insert(unity_path_crc32(&path), path);
    };
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            match path {
                "" => field(key.clone(), value),
                _ => field(format!("{path}.{key}"), value),
            }
        }
    } else if let Some(items) = value.as_array() {
        for (index, value) in items.iter().take(SAMPLES).enumerate() {
            field(format!("{path}.Array.data[{index}]"), value);
        }
    }
}

fn add_fields(object: &UnityObject, out: &mut Names) {
    for (key, value) in object.class.properties() {
        field_paths(value, key, 6, out);
        out.insert(unity_path_crc32(key), key.clone());
    }
}

/// `Avatar.m_TOS`: the paths of the bones of each avatar.
fn avatar_paths(ws: &UnityWorkspaceData) -> Names {
    let mut paths = Names::new();
    for (file, path_id) in objects_of(ws, 90) {
        let Some(avatar) = read(ws, file, path_id) else {
            continue;
        };
        let table = avatar.get("m_TOS").and_then(UnityValue::as_array);
        for pair in table
            .into_iter()
            .flatten()
            .filter_map(UnityValue::as_object)
        {
            let hash = pair.get("first").and_then(extract_i64_field);
            let path = pair.get("second").and_then(UnityValue::as_str);
            if let (Some(hash), Some(path)) = (hash, path) {
                paths.insert(hash as u32, path.to_owned());
            }
        }
    }
    paths
}

/// The path of every loaded node below each of its ancestors, one of which holds the
/// `Animator` that the path of a curve starts at.
fn node_paths(ws: &UnityWorkspaceData) -> Names {
    let mut nodes: HashMap<Object, (String, Option<Object>)> = HashMap::new();
    for class_id in [4, 224] {
        for (file, path_id) in objects_of(ws, class_id) {
            let Some(transform) = read(ws, file, path_id) else {
                continue;
            };
            let owner = pptr_target(ws, file, transform.get("m_GameObject"))
                .and_then(|(file, id)| read(ws, file, id));
            let Some(name) = owner.as_ref().and_then(name_of) else {
                continue;
            };
            let parent = pptr_target(ws, file, transform.get("m_Father"));
            nodes.insert((file, path_id), (name, parent));
        }
    }
    let mut paths = Names::new();
    for start in nodes.keys() {
        let mut path = String::new();
        let mut at = Some(*start);
        // The bound ends a loop of parents in a broken file.
        for _ in 0..64 {
            let Some((name, parent)) = at.and_then(|at| nodes.get(&at)) else {
                break;
            };
            path = match path.is_empty() {
                true => name.clone(),
                false => format!("{name}/{path}"),
            };
            paths
                .entry(unity_path_crc32(&path))
                .or_insert_with(|| path.clone());
            at = *parent;
        }
    }
    paths
}

/// The saved properties of every material, by the 28 bits of their CRC32 that a curve keeps.
fn material_properties(ws: &UnityWorkspaceData) -> Names {
    let mut names = Names::new();
    for (file, path_id) in objects_of(ws, 21) {
        let Some(material) = read(ws, file, path_id) else {
            continue;
        };
        let Some(saved) = material
            .get("m_SavedProperties")
            .and_then(UnityValue::as_object)
        else {
            continue;
        };
        for (list, suffix) in [
            ("m_TexEnvs", "_ST"),
            ("m_Floats", ""),
            ("m_Colors", ""),
            ("m_Ints", ""),
        ] {
            let entries = saved.get(list).and_then(UnityValue::as_array);
            for entry in entries.into_iter().flatten() {
                // A pair reads as an object or as `[first, second]`, by the type tree.
                let first = match entry.as_object() {
                    Some(pair) => pair.get("first"),
                    None => entry.as_array().and_then(|pair| pair.first()),
                };
                if let Some(name) = first.and_then(UnityValue::as_str) {
                    let name = format!("{name}{suffix}");
                    names.insert(unity_path_crc32(&name) & 0x0FFF_FFFF, name);
                }
            }
        }
    }
    names
}

/// The blend shape channels of every mesh, by `nameHash`.
fn blend_shapes(ws: &UnityWorkspaceData) -> Names {
    let mut names = Names::new();
    for (file, path_id) in objects_of(ws, 43) {
        let Some(mesh) = read(ws, file, path_id) else {
            continue;
        };
        let channels = mesh
            .get("m_Shapes")
            .and_then(UnityValue::as_object)
            .and_then(|shapes| shapes.get("channels"))
            .and_then(UnityValue::as_array);
        for channel in channels
            .into_iter()
            .flatten()
            .filter_map(UnityValue::as_object)
        {
            let Some(name) = channel.get("name").and_then(UnityValue::as_str) else {
                continue;
            };
            if let Some(hash) = channel.get("nameHash").and_then(extract_i64_field) {
                names.insert(hash as u32, name.to_owned());
            }
        }
    }
    names
}

fn class_fields(ws: &UnityWorkspaceData, class_id: i32) -> Names {
    let mut names = Names::new();
    for (file, path_id) in objects_of(ws, class_id).take(SAMPLES) {
        if let Some(component) = read(ws, file, path_id) {
            add_fields(&component, &mut names);
        }
    }
    names
}

fn script_fields(ws: &UnityWorkspaceData) -> HashMap<Object, Names> {
    let mut seen: HashMap<Object, usize> = HashMap::new();
    let mut fields: HashMap<Object, Names> = HashMap::new();
    for (file, path_id) in objects_of(ws, 114) {
        let Some(behaviour) = read(ws, file, path_id) else {
            continue;
        };
        let Some(script) = pptr_target(ws, file, behaviour.class.properties().get("m_Script"))
        else {
            continue;
        };
        let count = seen.entry(script).or_default();
        if *count < SAMPLES {
            *count += 1;
            add_fields(&behaviour, fields.entry(script).or_default());
        }
    }
    fields
}

impl ClipResolver {
    fn path(&mut self, ws: &UnityWorkspaceData, hash: u32) -> Option<String> {
        if hash == 0 {
            return Some(String::new());
        }
        let avatars = self.avatar_paths.get_or_insert_with(|| avatar_paths(ws));
        if let Some(path) = avatars.get(&hash) {
            return Some(path.clone());
        }
        let nodes = self.node_paths.get_or_insert_with(|| node_paths(ws));
        nodes.get(&hash).cloned()
    }

    fn property(
        &mut self,
        ws: &UnityWorkspaceData,
        file: usize,
        curve: &ClipCurve,
    ) -> Option<String> {
        let hash = curve.attribute;
        match curve.custom_type {
            RENDERER_MATERIAL => {
                let part = MATERIAL_PARTS.get((hash >> 28) as usize)?;
                let names = self
                    .materials
                    .get_or_insert_with(|| material_properties(ws));
                let name = names.get(&(hash & 0x0FFF_FFFF))?;
                return Some(format!("material.{name}{part}"));
            }
            BLEND_SHAPE => {
                let names = self.blend_shapes.get_or_insert_with(|| blend_shapes(ws));
                return names.get(&hash).map(|name| format!("blendShape.{name}"));
            }
            ANIMATOR_MUSCLE if curve.class_id == 95 => {
                return ROOT_MOTION
                    .get(hash as usize)
                    .map(|name| (*name).to_owned());
            }
            _ => {}
        }
        let known = KNOWN_PROPERTIES
            .iter()
            .find(|name| unity_path_crc32(name) == hash);
        if let Some(name) = known {
            return Some((*name).to_owned());
        }
        if curve.class_id == 114 {
            let script = curve.script.as_ref()?;
            let script = target(ws, file, script.file_id, script.path_id)?;
            let fields = self.script_fields.get_or_insert_with(|| script_fields(ws));
            return fields.get(&script)?.get(&hash).cloned();
        }
        let class_id = curve.class_id;
        let fields = self.class_fields.entry(class_id);
        fields
            .or_insert_with(|| class_fields(ws, class_id))
            .get(&hash)
            .cloned()
    }

    /// Fills in the names of the curves and events of `clip`, which is in file `file`.
    pub fn resolve(
        &mut self,
        ws: &UnityWorkspaceData,
        file: usize,
        clip: &mut DecodedAnimationClip,
    ) {
        if self.files != ws.files.len() {
            *self = Self {
                files: ws.files.len(),
                ..Self::default()
            };
        }
        // What is read only to find a name is not exported, so its losses are not this run's.
        let _quiet = LossScope::start();
        for curve in &mut clip.curves {
            if let Some(script) = &mut curve.script {
                name_object(ws, file, script);
            }
            for object in &mut curve.objects {
                name_object(ws, file, object);
            }
            // A legacy curve already has its path and property as text.
            if curve.path.is_none() {
                curve.path = self.path(ws, curve.path_hash);
            }
            if curve.property.is_none() {
                curve.property = self.property(ws, file, curve);
            }
        }
        for event in &mut clip.events {
            if let Some(object) = &mut event.object {
                name_object(ws, file, object);
            }
        }
    }
}
