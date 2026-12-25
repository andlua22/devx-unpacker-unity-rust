//! What a sidecar holds of colliders besides their serialized fields, which have the shape,
//! centre, size and trigger flag: the geometry of the meshes that `MeshCollider`s use and the
//! physic materials that colliders name.

use super::{identity, read};
use crate::prefab::resolve_pptr_ref;
use devx_unity_io::{UnityObject, UnityValue, UnityWorkspaceData, losses, unity_value_to_json};
use devx_unity_schema::{AssetRef, scene::*};
use std::collections::HashMap;

const MESH_CLASS: i32 = 43;
const MESH_COLLIDER: i32 = 64;
const PHYSIC_MATERIAL: i32 = 134;

/// The fields that a reader of a collider needs, by class id.
fn needed(class_id: i32) -> Option<&'static [&'static str]> {
    Some(match class_id {
        MESH_COLLIDER => &["m_IsTrigger", "m_Material", "m_Convex", "m_Mesh"],
        // BoxCollider, SphereCollider, CapsuleCollider and WheelCollider.
        65 => &["m_IsTrigger", "m_Material", "m_Center", "m_Size"],
        135 => &["m_IsTrigger", "m_Material", "m_Center", "m_Radius"],
        136 => &["m_IsTrigger", "m_Material", "m_Center", "m_Radius", "m_Height", "m_Direction"],
        // A wheel is no trigger and has no physic material.
        146 => &["m_Center", "m_Radius"],
        _ => return None,
    })
}

/// Records what a sidecar lacks of its colliders. The stage is one of something written in part,
/// so the record stays until a run writes the object into a hierarchy document again.
fn lose(ws: &UnityWorkspaceData, r: AssetRef, class: &str, reason: &str) {
    let file = &ws.files[r.file_index].virtual_path;
    losses::record(file, r.path_id, class, "collision", reason);
}

/// The collision meshes of one scene.
#[derive(Default)]
pub(super) struct Colliders {
    pub meshes: Vec<CollisionMesh>,
    /// The objects whose `collision` records the sidecar of this scene replaces: the meshes in
    /// `meshes`, the colliders and their `GameObject`s.
    pub written: Vec<AssetRef>,
    decoded: HashMap<AssetRef, Result<(), String>>,
}

impl Colliders {
    /// The layer of the `GameObject` `obj` at `go`, which its colliders are in.
    pub(super) fn layer(
        &mut self,
        ws: &UnityWorkspaceData,
        go: AssetRef,
        obj: &UnityObject,
    ) -> Option<u32> {
        let layer = obj
            .get("m_Layer")
            .and_then(UnityValue::as_i64)
            .and_then(|layer| u32::try_from(layer).ok());
        if layer.is_none() {
            lose(ws, go, "GameObject", "decode: the layer could not be read");
            self.written.push(go);
        }
        layer
    }

    /// Completes `component`, read from `obj` at `r` on the `GameObject` `go`, if it is a collider.
    pub(super) fn complete(
        &mut self,
        ws: &UnityWorkspaceData,
        go: AssetRef,
        r: AssetRef,
        obj: &UnityObject,
        component: &mut ComponentData,
    ) {
        let Some(needed) = needed(obj.info.type_id) else {
            return;
        };
        self.written.extend([go, r]);
        for field in needed.iter().filter(|field| obj.get(field).is_none()) {
            let reason = format!("decode: the collider has no readable {field}");
            lose(ws, r, &component.kind, &reason);
        }
        material(ws, r, obj, component);
        if obj.info.type_id == MESH_COLLIDER {
            self.mesh(ws, r, obj, component);
        }
    }

    fn mesh(
        &mut self,
        ws: &UnityWorkspaceData,
        r: AssetRef,
        obj: &UnityObject,
        component: &mut ComponentData,
    ) {
        // A collider without a mesh has no geometry to lose.
        let found = target(ws, r.file_index, obj.get("m_Mesh")).and_then(|mesh| {
            let Some(mesh) = mesh else {
                return Ok(None);
            };
            let known = self.decoded.get(&mesh).cloned();
            known.unwrap_or_else(|| self.add(ws, mesh)).map(|()| Some(mesh))
        });
        match found {
            Ok(Some(mesh)) => {
                let convex = match obj.get("m_Convex") {
                    Some(UnityValue::Bool(convex)) => Some(*convex),
                    Some(value) => value.as_i64().map(|convex| convex != 0),
                    None => None,
                };
                let link = serde_json::json!({"mesh": identity(ws, mesh), "convex": convex});
                component.extensions.insert("collision_mesh".into(), link);
            }
            Ok(None) => {}
            Err(why) => lose(ws, r, &component.kind, &format!("decode: no geometry: {why}")),
        }
    }

    /// Decodes a mesh that was not met before.
    fn add(&mut self, ws: &UnityWorkspaceData, r: AssetRef) -> Result<(), String> {
        let result = match decode(ws, r) {
            Ok((mesh, left_out)) => {
                if let Some(reason) = left_out {
                    lose(ws, r, "Mesh", &reason);
                }
                self.meshes.push(mesh);
                self.written.push(r);
                Ok(())
            }
            Err(why) => {
                // Also under the mesh, which would otherwise be recorded as just not drawn.
                if ws.object_info(r.file_index, r.path_id).is_some() {
                    lose(ws, r, "Mesh", &format!("decode: {why}"));
                }
                Err(why)
            }
        };
        self.decoded.insert(r, result.clone());
        result
    }
}

/// The object that a reference field points at, `None` when it points at nothing.
fn target(
    ws: &UnityWorkspaceData,
    file_index: usize,
    value: Option<&UnityValue>,
) -> Result<Option<AssetRef>, String> {
    let Some((value, map)) = value.and_then(|value| Some((value, value.as_object()?))) else {
        return Ok(None);
    };
    let id = |key| map.get(key).and_then(UnityValue::as_i64).unwrap_or(0);
    let (file_id, path_id) = (id("m_FileID"), id("m_PathID"));
    if path_id == 0 {
        return Ok(None);
    }
    if let Some(found) = resolve_pptr_ref(ws, file_index, value) {
        return Ok(Some(found));
    }
    let name = i32::try_from(file_id)
        .ok()
        .and_then(|file_id| ws.external_file_name(file_index, file_id));
    Err(match name {
        Some(name) => format!("`{name}`, which holds object {path_id}, is not loaded"),
        None => format!("the file {file_id} of object {path_id} is unknown"),
    })
}

/// The geometry of the mesh at `r`, and what of it had to be left out.
fn decode(
    ws: &UnityWorkspaceData,
    r: AssetRef,
) -> Result<(CollisionMesh, Option<String>), String> {
    let object = read(ws, r)
        .filter(|object| object.info.type_id == MESH_CLASS)
        .ok_or("the mesh is missing or unreadable")?;
    let version = Some(ws.files[r.file_index].file.unity_version.as_str())
        .filter(|version| !version.is_empty() && !version.starts_with("0."))
        .map_or_else(|| crate::bevy_export::unity_version_of(ws), str::to_owned);
    let mesh = devx_codecs::mesh::decode_mesh(&object, &version, &ws.streams)
        .map_err(|e| e.to_string())?;
    if !mesh.positions.iter().flatten().all(|v| v.is_finite()) {
        return Err("a position of the mesh is not a finite number".into());
    }
    if mesh.indices.is_empty() {
        return Err("the mesh has no triangles".into());
    }
    let left_out = left_out(&object, mesh.indices.len() as u64 / 3);
    let mesh = CollisionMesh {
        id: identity(ws, r),
        name: mesh.name,
        positions: mesh.positions,
        indices: mesh.indices,
    };
    Ok((mesh, left_out))
}

/// What the submeshes declare and the `kept` triangles of the decoder lack.
fn left_out(object: &UnityObject, kept: u64) -> Option<String> {
    let mut declared = 0;
    let mut strips = false;
    for submesh in object.get("m_SubMeshes")?.as_array()? {
        let number = |key| {
            let value = submesh.as_object().and_then(|submesh| submesh.get(key));
            value.and_then(UnityValue::as_i64).unwrap_or(0).max(0) as u64
        };
        match number("topology") {
            0 => declared += number("indexCount") / 3,
            // A strip repeats indices on purpose, so its triangles cannot be counted.
            1 => strips = true,
            2 => declared += number("indexCount") / 4 * 2,
            other => {
                return Some(format!(
                    "decode: a submesh of topology {other} has no triangles and is left out"
                ));
            }
        }
    }
    (!strips && kept < declared).then(|| {
        let lost = declared - kept;
        format!("decode: {lost} of {declared} triangles index a missing vertex and are left out")
    })
}

fn material(
    ws: &UnityWorkspaceData,
    r: AssetRef,
    obj: &UnityObject,
    component: &mut ComponentData,
) {
    let found = target(ws, r.file_index, obj.get("m_Material")).and_then(|material| {
        let Some(material) = material else {
            return Ok(None);
        };
        let object = read(ws, material)
            .filter(|object| object.info.type_id == PHYSIC_MATERIAL)
            .ok_or("it is missing or unreadable")?;
        Ok(Some((material, object)))
    });
    match found {
        Ok(Some((material, object))) => {
            let fields: serde_json::Map<_, _> = object
                .class
                .properties()
                .iter()
                .map(|(key, value)| (key.clone(), unity_value_to_json(value, None)))
                .collect();
            let value = serde_json::json!({"id": identity(ws, material), "fields": fields});
            component.extensions.insert("physic_material".into(), value);
        }
        Ok(None) => {}
        Err(why) => {
            let reason = format!("decode: the physic material is left out: {why}");
            lose(ws, r, &component.kind, &reason);
        }
    }
}
