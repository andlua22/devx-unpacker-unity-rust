//! Hierarchies remain in Unity local space until instantiated.
use crate::{
    DecodedAnimationClip, ObjectId, animator::DecodedAnimatorController, legacy_version,
    particle::ParticleAssets, read_version, settings::SceneSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalTransform {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}
impl Default for LocalTransform {
    fn default() -> Self {
        Self {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Controller {
    pub graph: DecodedAnimatorController,
    /// Slots are indices into graph.clip_links. Missing clips keep their slot.
    pub clips: Vec<Option<DecodedAnimationClip>>,
}
fn enabled() -> bool {
    true
}
/// `F` is what is kept of the serialized fields, which hold most of a large hierarchy. A reader
/// that does not look at them takes [`serde::de::IgnoredAny`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(bound(deserialize = "F: Deserialize<'de> + Default"))]
pub struct ComponentData<F = Value> {
    pub id: ObjectId,
    pub kind: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub fields: F,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<Controller>,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(bound(deserialize = "F: Deserialize<'de> + Default"))]
pub struct GameObjectData<F = Value> {
    pub id: ObjectId,
    pub name: String,
    #[serde(default)]
    pub parent: Option<ObjectId>,
    #[serde(default = "enabled")]
    pub active_self: bool,
    /// `m_Layer` of the object; absent in older exports, or when it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    #[serde(default)]
    pub transform: LocalTransform,
    #[serde(default)]
    pub components: Vec<ComponentData<F>>,
}
/// The geometry of a `Mesh` that a `MeshCollider` uses, as Unity stores it: in the local space of
/// the mesh, left-handed. A collider names it in its `collision_mesh.mesh`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollisionMesh {
    pub id: ObjectId,
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    /// Indices into `positions`, three for each triangle of all submeshes.
    pub indices: Vec<u32>,
}
/// An optional, supplied triangulation in Unity world space. Adjacent faces share
/// indices. Separate layers can overlap in XZ without creating a connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NavMeshData {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[usize; 3]>,
}
impl NavMeshData {
    /// Entry i is the neighbor across the edge from vertex i to (i + 1) % 3.
    pub fn neighbors(&self) -> Result<Vec<[Option<usize>; 3]>, String> {
        if self.triangles.is_empty() || !self.vertices.iter().flatten().all(|v| v.is_finite()) {
            return Err("nav_mesh requires triangles and finite vertices".into());
        }
        let mut neighbors = vec![[None; 3]; self.triangles.len()];
        let mut edges = BTreeMap::<_, (usize, usize, bool)>::new();
        for (face, &triangle) in self.triangles.iter().enumerate() {
            if triangle.iter().any(|&i| i >= self.vertices.len()) {
                return Err(format!(
                    "nav_mesh triangle {face} references a missing vertex"
                ));
            }
            let [a, b, c] = triangle.map(|i| self.vertices[i]);
            let area = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
            if !area.is_finite() || area.abs() < 1e-7 {
                return Err(format!("nav_mesh triangle {face} is degenerate in XZ"));
            }
            for slot in 0..3 {
                let (u, v) = (triangle[slot], triangle[(slot + 1) % 3]);
                let key = (u.min(v), u.max(v));
                let side = (u < v) == (area > 0.);
                if let Some(&(other, index, opposite)) = edges.get(&key) {
                    if opposite == side || neighbors[other][index].is_some() {
                        return Err(format!(
                            "nav_mesh has overlapping or non-manifold faces at edge {key:?}"
                        ));
                    }
                    neighbors[other][index] = Some(face);
                    neighbors[face][slot] = Some(other);
                } else {
                    edges.insert(key, (face, slot, side));
                }
            }
        }
        Ok(neighbors)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(bound(deserialize = "F: Deserialize<'de> + Default"))]
pub struct Scene<F = Value> {
    #[serde(default = "legacy_version", deserialize_with = "read_version")]
    pub schema_version: u32,
    pub name: String,
    pub objects: Vec<GameObjectData<F>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nav_mesh: Option<NavMeshData>,
    /// Each mesh once, however many colliders use it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collision_meshes: Vec<CollisionMesh>,
    /// The materials, textures and meshes that the particle systems of the scene use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub particle_assets: Option<ParticleAssets>,
    /// Fog, ambient light, sky and lightmaps, one entry for each scene file of the hierarchy
    /// that has `RenderSettings`. A prefab has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene_settings: Vec<SceneSettings>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}
impl<F> Scene<F> {
    /// Reject invalid graphs before mutating a world. Linear traversal apart from map lookups.
    pub fn check(&self) -> Result<(), String> {
        self.check_hierarchy()?;
        if let Some(data) = &self.nav_mesh {
            data.neighbors()?;
        }
        Ok(())
    }
    pub fn check_hierarchy(&self) -> Result<(), String> {
        let mut parents = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for o in &self.objects {
            for id in std::iter::once(&o.id).chain(o.components.iter().map(|c| &c.id)) {
                if id.source_file.is_empty() || id.path_id == 0 || !ids.insert(id) {
                    return Err(format!("invalid or duplicate identity {id:?}"));
                }
            }
            parents.insert(&o.id, o.parent.as_ref());
        }
        let mut done = BTreeSet::new();
        for o in &self.objects {
            let mut seen = BTreeSet::new();
            let mut next = Some(&o.id);
            while let Some(id) = next {
                if done.contains(id) {
                    break;
                }
                if !seen.insert(id) {
                    return Err(format!("parent cycle at {id:?}"));
                }
                next = *parents
                    .get(id)
                    .ok_or_else(|| format!("missing parent {id:?}"))?;
            }
            done.append(&mut seen);
        }
        Ok(())
    }
}

/// Names handled by the compatibility plugins. Script fields are always retained.
pub fn subsystem(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "Transform" | "GameObject" | "ScriptableObject" => "core",
        "RectTransform" | "Canvas" | "CanvasRenderer" | "CanvasGroup" | "CanvasScaler"
        | "Button" | "Image" | "RawImage" | "Text" | "Slider" | "Toggle" | "ScrollRect"
        | "InputField" | "Mask" | "RectMask2D" => "ui",
        "Animator" => "animation",
        "BoxCollider" | "CharacterController" => "physics",
        "Material" | "Terrain" | "Light" | "LODGroup" => "rendering",
        "AudioSource" | "ParticleSystem" => "effects",
        "NavMeshAgent" => "navigation",
        _ => return None,
    })
}
