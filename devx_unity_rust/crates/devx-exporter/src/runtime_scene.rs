//! Emit the original object hierarchy alongside a rendered GLB, including inactive children.
use self::colliders::Colliders;
use crate::prefab::resolve_pptr_ref;
use crate::ui_canvas::{
    collect_children_refs, collect_go_component_refs, read_workspace_object as read,
    resolve_owning_game_object,
};
use devx_unity_io::{UnityObject, UnityValue, UnityWorkspaceData, losses, unity_value_to_json};
use devx_unity_schema::{AssetRef, ObjectId, SCHEMA_VERSION, scene::*};
use std::collections::BTreeSet;

mod colliders;
pub(crate) mod particles;
pub(crate) mod settings;

fn identity(ws: &UnityWorkspaceData, r: AssetRef) -> ObjectId {
    ObjectId::new(&ws.files[r.file_index].virtual_path, r.path_id)
}
fn lose(ws: &UnityWorkspaceData, r: AssetRef, class: &str, reason: &str) {
    let file = &ws.files[r.file_index].virtual_path;
    losses::record(file, r.path_id, class, "hierarchy", reason);
}
fn flag(obj: &UnityObject, name: &str) -> bool {
    !matches!(
        obj.get(name),
        Some(UnityValue::Integer(0) | UnityValue::Bool(false))
    )
}
fn vector<const N: usize>(object: &UnityObject, key: &str, mut v: [f32; N]) -> [f32; N] {
    if let Some(m) = object.get(key).and_then(UnityValue::as_object) {
        for (component, axis) in v.iter_mut().zip(["x", "y", "z", "w"]) {
            if let Some(n) = m.get(axis).and_then(UnityValue::as_f64) {
                *component = n as f32;
            }
        }
    }
    v
}
fn controller(ws: &UnityWorkspaceData, r: AssetRef, obj: &UnityObject) -> Option<Controller> {
    let reference = resolve_pptr_ref(ws, r.file_index, obj.get("m_Controller")?)?;
    let graph = devx_codecs::animator::decode_animator_controller(
        &read(ws, reference)?,
        reference.file_index,
        ws,
    )
    .inspect_err(|e| lose(ws, reference, "AnimatorController", &format!("decode: {e}")))
    .ok()?;
    let clips = graph
        .clip_links
        .iter()
        .map(|link| {
            let clip = link.asset_ref?;
            let object = read(ws, clip)?;
            let decoded = devx_codecs::animation::decode_animation_clip(&object)
                .inspect_err(|e| lose(ws, clip, "AnimationClip", &format!("decode: {e}")))
                .ok()?;
            if let Some(reason) = devx_codecs::animation::loop_time_loss(&object) {
                let file = &ws.files[clip.file_index].virtual_path;
                losses::record(file, clip.path_id, "AnimationClip", "decode", reason);
            }
            Some(decoded)
        })
        .collect();
    Some(Controller { graph, clips })
}

pub(crate) fn component(ws: &UnityWorkspaceData, r: AssetRef, obj: &UnityObject) -> ComponentData {
    let mut fields = serde_json::Map::new();
    for (k, v) in obj.class.properties() {
        fields.insert(k.clone(), unity_value_to_json(v, None));
    }
    let mut extensions = std::collections::BTreeMap::new();
    let kind = if obj.info.type_id == 114 {
        let script = obj
            .get("m_Script")
            .and_then(|v| resolve_pptr_ref(ws, r.file_index, v))
            .and_then(|a| read(ws, a));
        let name = script
            .as_ref()
            .and_then(|s| s.get("m_ClassName"))
            .and_then(UnityValue::as_str)
            .unwrap_or("MonoBehaviour");
        extensions.insert("mono_behaviour".into(), true.into());
        name.to_owned()
    } else if obj.class_name().starts_with("Class_") {
        // Stripped files may only expose the numeric class even when the TPK knows its name.
        devx_unity_io::class_name_for(obj.info.type_id)
    } else {
        obj.class_name().to_owned()
    };
    if (subsystem(&kind).is_none() || obj.info.type_id == 114) && !obj.raw_data().is_empty() {
        extensions.insert("raw_bytes".into(), serde_json::json!(obj.raw_data()));
    }
    let mut component = ComponentData {
        id: identity(ws, r),
        enabled: flag(obj, "m_Enabled"),
        controller: if kind == "Animator" {
            controller(ws, r, obj)
        } else {
            None
        },
        kind,
        fields: fields.into(),
        extensions,
    };
    particles::complete(ws, r, obj, &mut component);
    component
}

/// The hierarchy below `roots`, and the objects whose `collision` records it replaces.
pub(crate) fn extract(
    ws: &UnityWorkspaceData,
    roots: &[AssetRef],
    name: &str,
    glb: &str,
    summary: &devx_codecs::gltf_scene::GltfSceneSummary,
    audio: &[devx_unity_schema::BevyMediaEntry],
) -> (Scene, Vec<AssetRef>) {
    let mut colliders = Colliders::default();
    let mut scene = Scene {
        schema_version: SCHEMA_VERSION,
        name: name.into(),
        objects: vec![],
        nav_mesh: None,
        collision_meshes: vec![],
        particle_assets: None,
        scene_settings: vec![],
        warnings: vec![],
        extensions: Default::default(),
    };
    let mut pending: Vec<_> = roots.iter().rev().map(|r| (*r, None)).collect();
    let mut seen = BTreeSet::new();
    while let Some((reference, parent)) = pending.pop() {
        let Some(go) = resolve_owning_game_object(ws, reference) else {
            scene
                .warnings
                .push(format!("No GameObject for {:?}", identity(ws, reference)));
            continue;
        };
        if !seen.insert(go) {
            scene
                .warnings
                .push(format!("Repeated child {:?}", identity(ws, go)));
            continue;
        }
        let Some(obj) = read(ws, go) else {
            lose(ws, go, "GameObject", "decode: the GameObject could not be read");
            scene
                .warnings
                .push(format!("Missing GameObject {:?}", identity(ws, go)));
            continue;
        };
        let mut data = GameObjectData {
            layer: colliders.layer(ws, go, &obj),
            id: identity(ws, go),
            parent,
            name: obj.name().unwrap_or_default(),
            active_self: flag(&obj, "m_IsActive"),
            components: vec![],
            transform: Default::default(),
        };
        let refs = collect_go_component_refs(ws, go.file_index, &obj);
        if obj
            .get("m_Component")
            .and_then(UnityValue::as_array)
            .is_some_and(|a| a.len() != refs.len())
        {
            lose(ws, go, "GameObject", "decode: a component reference did not resolve");
            scene
                .warnings
                .push(format!("Unresolved component on {:?}", data.id));
        }
        for r in refs {
            let Some(comp) = read(ws, r) else {
                lose(ws, r, "Component", "decode: the component is missing or unreadable");
                scene
                    .warnings
                    .push(format!("Missing component {:?}", identity(ws, r)));
                continue;
            };
            if matches!(comp.info.type_id, 4 | 224) {
                data.transform = LocalTransform {
                    position: vector(&comp, "m_LocalPosition", [0.; 3]),
                    scale: vector(&comp, "m_LocalScale", [1.; 3]),
                    rotation: vector(&comp, "m_LocalRotation", [0., 0., 0., 1.]),
                };
                let children = collect_children_refs(ws, r.file_index, &comp);
                if comp
                    .get("m_Children")
                    .and_then(UnityValue::as_array)
                    .is_some_and(|a| a.len() != children.len())
                {
                    lose(ws, go, "GameObject", "decode: a child reference did not resolve");
                    scene
                        .warnings
                        .push(format!("Unresolved child on {:?}", data.id));
                }
                pending.extend(
                    children
                        .into_iter()
                        .rev()
                        .map(|r| (r, Some(data.id.clone()))),
                );
            }
            let mut component = component(ws, r, &comp);
            colliders.complete(ws, go, r, &comp, &mut component);
            if let Some(primitives) = summary.static_primitives.get(&r) {
                let parts = primitives
                    .iter()
                    .map(|(mesh, primitive, material)| {
                        serde_json::json!({
                            "mesh": format!("{glb}#Mesh{mesh}/Primitive{primitive}"),
                            "material": material.map(|i| format!("{glb}#Material{i}/std")),
                        })
                    })
                    .collect();
                component
                    .extensions
                    .insert("primitives".into(), serde_json::Value::Array(parts));
            }
            let reference = |key: &str| resolve_pptr_ref(ws, r.file_index, comp.get(key)?);
            if component.kind == "AudioSource"
                && let Some(clip) = reference("m_audioClip").or_else(|| reference("m_Clip"))
            {
                let id = identity(ws, clip);
                if let Some(media) = audio.iter().find(|e| e.sources.contains(&id)) {
                    component.fields["asset_path"] = media.asset_path.clone().into();
                } else {
                    scene
                        .warnings
                        .push(format!("Audio clip not exported {id:?}"))
                }
            }
            if component.kind == "Terrain"
                && let Some(terrain) = reference("m_TerrainData").and_then(|a| read(ws, a))
                && let Ok(t) = devx_codecs::terrain::decode_terrain_data(&terrain)
                    .inspect_err(|e| lose(ws, r, "Terrain", &format!("decode: heights: {e}")))
                && t.width >= 2
            {
                component.fields["size"] = serde_json::json!(t.size);
                component.fields["heights"] =
                    serde_json::json!(t.heights.chunks_exact(t.width as usize).collect::<Vec<_>>());
            }
            if component.kind == "LODGroup"
                && let Some(levels) = comp.get("m_LODs").and_then(UnityValue::as_array)
            {
                let links = levels
                    .iter()
                    .map(|l| {
                        l.as_object()
                            .and_then(|l| l.get("renderers"))
                            .and_then(UnityValue::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|v| {
                                resolve_pptr_ref(ws, r.file_index, v.as_object()?.get("renderer")?)
                            })
                            .map(|id| identity(ws, id))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                component
                    .extensions
                    .insert("lod_renderers".into(), serde_json::json!(links));
            }
            data.components.push(component);
        }
        scene.objects.push(data);
    }
    scene.collision_meshes = colliders.meshes;
    (scene, colliders.written)
}

#[cfg(test)]
pub(crate) mod tests;
