//! Restores the bones of an optimised hierarchy. With "Optimize Game Objects" on
//! (`Animator.m_HasTransformHierarchy` false) Unity keeps no Transform per bone: the skeleton is
//! only in the Avatar, a skinned renderer has no `m_Bones`, and the mesh names its bones by the
//! hash of their path. The transforms left below the Animator are "exposed" bones (and renderers),
//! which Unity moves as the bone of the same name.

use std::collections::HashMap;

use devx_unity_io::UnityValue;
use gltf_json as json;
use indexmap::IndexMap;

use super::{GltfBuildCtx, LocalTrsRh, UnityRef, extract_local_trs_rh};
use crate::animator::unwrap_data;

/// The bones restored below one Animator node.
pub(super) struct Skeleton {
    pub(super) animator_node: usize,
    /// Bone path hash to node.
    pub(super) bones: HashMap<u32, usize>,
}

struct Bone {
    parent: usize,
    hash: u32,
    name: String,
    trs: LocalTrsRh,
}

impl GltfBuildCtx<'_> {
    /// Builds the bone nodes of every optimised Animator. Call once the Transform tree is built
    /// and before skins and clips look for their nodes.
    pub(super) fn restore_optimized_hierarchies(&mut self) {
        for (animator_node, avatar_ref) in std::mem::take(&mut self.optimized_animators) {
            match self.avatar_bones(avatar_ref) {
                Some(bones) => self.restore_skeleton(animator_node, &bones),
                None => self.lose(
                    avatar_ref,
                    "Avatar",
                    "skin",
                    "decode: the skeleton of an optimised hierarchy did not decode",
                ),
            }
        }
    }

    fn avatar_bones(&self, avatar_ref: UnityRef) -> Option<Vec<Bone>> {
        let avatar = self.try_read_object(avatar_ref)?;
        bones_of(avatar.class.properties())
    }

    fn restore_skeleton(&mut self, animator_node: usize, bones: &[Bone]) {
        let mut exposed: HashMap<String, usize> = HashMap::new();
        for &child in self.node_children.get(&animator_node).into_iter().flatten() {
            if let Some(name) = self.node_names.get(&child) {
                exposed.entry(name.clone()).or_insert(child);
            }
        }
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for bone in bones {
            *uses.entry(bone.name.as_str()).or_default() += 1;
        }

        // Indexed by Avatar node: node 0 is the Animator.
        let mut built = vec![animator_node];
        let mut by_hash = HashMap::new();
        for bone in bones {
            let parent = built[bone.parent];
            let (translation, rotation, scale) = bone.trs;
            let rotation = rotation.map(json::scene::UnitQuaternion);
            // A name two bones share does not tell which of them a transform is.
            let found = if uses[bone.name.as_str()] == 1 { exposed.remove(&bone.name) } else { None };
            let node = if let Some(node) = found {
                let target = &mut self.root.nodes[node];
                (target.translation, target.rotation, target.scale) = (translation, rotation, scale);
                if parent != animator_node {
                    if let Some(siblings) = self.node_children.get_mut(&animator_node) {
                        siblings.retain(|&sibling| sibling != node);
                    }
                    self.node_children.entry(parent).or_default().push(node);
                }
                node
            } else {
                let node = self.root.nodes.len();
                self.root.nodes.push(json::Node {
                    name: Some(bone.name.clone()),
                    translation,
                    rotation,
                    scale,
                    ..Default::default()
                });
                self.node_names.insert(node, bone.name.clone());
                self.node_children.entry(parent).or_default().push(node);
                node
            };
            built.push(node);
            by_hash.insert(bone.hash, node);
        }
        self.skeletons.push(Skeleton { animator_node, bones: by_hash });
    }

    /// The restored skeleton of the nearest Animator at or above `node`.
    pub(super) fn skeleton_above(&self, node: usize) -> Option<&Skeleton> {
        if self.skeletons.is_empty() {
            return None;
        }
        let parents: HashMap<usize, usize> = self
            .node_children
            .iter()
            .flat_map(|(&parent, kids)| kids.iter().map(move |&kid| (kid, parent)))
            .collect();
        std::iter::successors(Some(node), |at| parents.get(at).copied())
            .find_map(|at| self.skeletons.iter().find(|s| s.animator_node == at))
    }
}

/// The Avatar skeleton without its first node, which is the Animator itself.
fn bones_of(props: &IndexMap<String, UnityValue>) -> Option<Vec<Bone>> {
    let paths: HashMap<u32, &str> = props
        .get("m_TOS")?
        .as_array()?
        .iter()
        .filter_map(|item| {
            let (hash, path) = pair(item)?;
            Some((hash.as_i64()? as u32, path.as_str()?))
        })
        .collect();
    let constant = unwrap_data(props.get("m_Avatar")?)?;
    let skeleton = unwrap_data(constant.get("m_AvatarSkeleton")?)?;
    let pose = unwrap_data(constant.get("m_DefaultPose")?)?;
    let nodes = skeleton.get("m_Node")?.as_array()?;
    let ids = skeleton.get("m_ID")?.as_array()?;
    let transforms = pose.get("m_X")?.as_array()?;
    if nodes.len() != ids.len() || nodes.len() != transforms.len() {
        return None;
    }
    (1..nodes.len())
        .map(|i| {
            let parent = nodes[i].as_object()?.get("m_ParentId")?.as_i64()?;
            // Parents come before their children.
            let parent = usize::try_from(parent).ok().filter(|&p| p < i)?;
            let hash = ids[i].as_i64()? as u32;
            let path = paths.get(&hash)?;
            Some(Bone {
                parent,
                hash,
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                trs: xform_trs(transforms[i].as_object()?),
            })
        })
        .collect()
}

/// A map entry, which reads as an object or as `[first, second]`, by the type tree.
fn pair(item: &UnityValue) -> Option<(&UnityValue, &UnityValue)> {
    match item.as_object() {
        Some(entry) => Some((entry.get("first")?, entry.get("second")?)),
        None => match item.as_array()?.as_slice() {
            [first, second] => Some((first, second)),
            _ => None,
        },
    }
}

/// An Avatar `xform` (`t`, `q`, `s`) in glTF space, the same way as a Transform.
fn xform_trs(xform: &IndexMap<String, UnityValue>) -> LocalTrsRh {
    let as_transform: IndexMap<String, UnityValue> = [("t", "m_LocalPosition"), ("q", "m_LocalRotation"), ("s", "m_LocalScale")]
        .into_iter()
        .filter_map(|(from, to)| Some((to.to_owned(), xform.get(from)?.clone())))
        .collect();
    extract_local_trs_rh(&as_transform)
}

#[cfg(test)]
mod tests {
    use devx_unity_io::{UnityValue, UnityWorkspaceData};
    use serde_json::{Value, json};

    use super::*;
    use crate::gltf_scene::{GltfEmitMode, GltfSceneOptions};

    fn value(json: Value) -> UnityValue {
        serde_json::from_value(json).unwrap()
    }

    fn avatar() -> UnityValue {
        let xform = |y: f32| json!({"t": {"x": 1.0, "y": y, "z": 0.0}, "q": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0}, "s": {"x": 1.0, "y": 1.0, "z": 1.0}});
        value(json!({
            // The two forms a map entry reads as.
            "m_TOS": [[0, ""], [11, "Hips"], {"first": 22, "second": "Hips/Head"}],
            "m_Avatar": {
                "m_AvatarSkeleton": {"data": {"m_Node": [{"m_ParentId": -1}, {"m_ParentId": 0}, {"m_ParentId": 1}], "m_ID": [0, 11, 22]}},
                "m_DefaultPose": {"data": {"m_X": [xform(0.0), xform(2.0), xform(3.0)]}},
            },
        }))
    }

    #[test]
    fn an_exposed_transform_becomes_its_bone_and_the_others_are_built() {
        let bones = bones_of(avatar().as_object().unwrap()).unwrap();
        let workspace = UnityWorkspaceData::new(std::path::PathBuf::new());
        let options = GltfSceneOptions::default();
        let mut ctx = GltfBuildCtx::new(&workspace, &options, GltfEmitMode::EmbeddedGlb, "");
        // The Animator with an exposed head and a transform that is no bone.
        for (name, at) in [("animal", 0), ("Head", 1), ("Muzzle", 2)] {
            ctx.root.nodes.push(json::Node { name: Some(name.to_owned()), ..Default::default() });
            ctx.node_names.insert(at, name.to_owned());
        }
        ctx.node_children.insert(0, vec![1, 2]);

        ctx.restore_skeleton(0, &bones);

        assert_eq!(ctx.root.nodes.len(), 4, "only the hips are new");
        assert_eq!(ctx.node_children[&0], [2, 3]);
        assert_eq!(ctx.node_children[&3], [1]);
        // X is mirrored, as for a Transform.
        assert_eq!(ctx.root.nodes[1].translation, Some([-1.0, 3.0, 0.0]));
        let skeleton = ctx.skeleton_above(1).unwrap();
        assert_eq!((skeleton.bones[&11], skeleton.bones[&22]), (3, 1));
    }
}
