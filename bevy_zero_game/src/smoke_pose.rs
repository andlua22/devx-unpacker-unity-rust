use bevy::mesh::{
    VertexAttributeValues,
    skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
};
use bevy::prelude::*;

use crate::actor_rig::{
    AnimState, BoundAnimationSet, CharacterAnimDriver, CharacterBodyAnimation, CharacterBodyGltf,
};
use crate::{
    SmokeCaptureConfig, SwimCapture, ingame::LocalArenaAvatar, world_physics::TerrainColliderGrid,
};

#[derive(Default, Resource)]
pub(super) struct PoseProof {
    pub checked: [bool; 3],
    first: [Option<(f32, Vec3, Vec3)>; 3],
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sample_local_pose(
    capture: Res<SmokeCaptureConfig>,
    mut proof: ResMut<PoseProof>,
    terrain: Res<TerrainColliderGrid>,
    avatars: Query<(&Children, &GlobalTransform, &CharacterAnimDriver), With<LocalArenaAvatar>>,
    bodies: Query<(&CharacterBodyGltf, &CharacterBodyAnimation)>,
    players: Query<(&BoundAnimationSet, &AnimationPlayer)>,
    transforms: Query<&GlobalTransform>,
    children: Query<&Children>,
    names: Query<&Name>,
    meshes: Query<(
        &Mesh3d,
        Option<&SkinnedMesh>,
        &InheritedVisibility,
        &ViewVisibility,
    )>,
    assets: Res<Assets<Mesh>>,
    bindposes: Res<Assets<SkinnedMeshInverseBindposes>>,
    materials: Res<Assets<bevy_atmos::water::WaterMaterial>>,
    water: Query<&MeshMaterial3d<bevy_atmos::water::WaterMaterial>>,
) {
    let stage = match capture.swim_capture {
        SwimCapture::NotStarted if !capture.captured_ingame => 0,
        SwimCapture::Surface => 1,
        SwimCapture::Stroke(_) => 2,
        _ => return,
    };
    if proof.checked[stage] || capture.wait_frames < 8 || !capture.wait_frames.is_multiple_of(8) {
        return;
    }
    if stage != 0
        && !water.iter().any(|handle| {
            materials
                .get(&handle.0)
                .is_some_and(|mat| mat.extension.sky.is_some() && mat.extension.params.w > 0.0)
        })
    {
        return;
    }
    let Ok((parts, avatar, driver)) = avatars.single() else {
        return;
    };
    let Some((body, binding)) = parts.iter().find_map(|part| bodies.get(part).ok()) else {
        return;
    };
    let Ok((set, player)) = players.get(binding.player) else {
        return;
    };
    if (stage == 1 && driver.state != AnimState::SwimIdle)
        || (stage == 2 && driver.state != AnimState::Swim)
    {
        return;
    }
    let inverse = avatar.affine().inverse();
    let bone = |name: &str| {
        binding
            .bones
            .get(name)
            .and_then(|bone| transforms.get(*bone).ok())
            .map(|transform| inverse.transform_point3(transform.translation()))
    };
    let Some((label, time)) = set
        .nodes
        .iter()
        .find(|(_, index)| Some(*index) == set.last_played)
        .and_then(|(label, index)| Some((label, player.animation(*index)?.seek_time())))
    else {
        return;
    };
    let (Some(head), Some(hand), Some(foot)) = (
        bone("Bip001 Head"),
        bone("Bip001 R Hand"),
        bone("Bip001 L Foot"),
    ) else {
        return;
    };
    let waterline = terrain.water_surface_y(avatar.translation().xz()) - avatar.translation().y;
    if stage != 0
        && (!(-0.16..0.49).contains(&(head.y - waterline))
            || driver.preferred_clip.as_ref() != Some(label))
    {
        return;
    }
    let mut skinned_parts = Vec::new();
    for part in parts.iter() {
        for entity in children.iter_descendants(part) {
            let Ok((handle, skin, inherited, visible)) = meshes.get(entity) else {
                continue;
            };
            let bounds = skin.and_then(|skin| {
                let mesh = assets.get(&handle.0)?;
                let VertexAttributeValues::Float32x3(positions) =
                    mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok()??
                else {
                    return None;
                };
                let VertexAttributeValues::Uint16x4(indices) = mesh
                    .try_attribute_option(Mesh::ATTRIBUTE_JOINT_INDEX)
                    .ok()??
                else {
                    return None;
                };
                let VertexAttributeValues::Float32x4(weights) = mesh
                    .try_attribute_option(Mesh::ATTRIBUTE_JOINT_WEIGHT)
                    .ok()??
                else {
                    return None;
                };
                let matrices: Vec<_> = skin
                    .joints
                    .iter()
                    .zip(bindposes.get(&skin.inverse_bindposes)?.iter())
                    .map(|(&entity, bind)| {
                        Some(Mat4::from(inverse * transforms.get(entity).ok()?.affine()) * *bind)
                    })
                    .collect::<Option<_>>()?;
                let mut min = Vec3::splat(f32::INFINITY);
                let mut max = -min;
                for ((position, joints), weights) in positions.iter().zip(indices).zip(weights) {
                    let mut deformed = Vec3::ZERO;
                    for (&joint, &weight) in joints
                        .iter()
                        .zip(weights)
                        .filter(|(_, weight)| **weight > 0.0)
                    {
                        deformed += matrices
                            .get(usize::from(joint))?
                            .transform_point3(Vec3::from(*position))
                            * weight;
                    }
                    min = min.min(deformed);
                    max = max.max(deformed);
                }
                Some((min, max))
            });
            if inherited.get()
                && visible.get()
                && bounds.is_some_and(|(min, max)| {
                    min.is_finite()
                        && max.is_finite()
                        && min.abs().max(max.abs()).max_element() < 3.0
                        && (max - min).length_squared() > 0.001
                })
                && let Ok(name) = names.get(part)
                && !skinned_parts.contains(&name.as_str())
            {
                skinned_parts.push(name.as_str());
            }
        }
    }
    if !["CharPart_Body", "CharPart_Head"]
        .iter()
        .all(|label| skinned_parts.contains(label))
        || (!body.label.contains("liantifu") && !skinned_parts.contains(&"CharPart_Trousers"))
    {
        return;
    }
    if let Some((first_time, first_hand, first_foot)) = proof.first[stage] {
        if (first_time - time).abs() < 0.001
            || hand.distance(first_hand).max(foot.distance(first_foot)) < 0.003
        {
            return;
        }
        proof.checked[stage] = true;
        info!(map = terrain.map_id, body = %body.label, pose = ?driver.state, clip = %label, ?skinned_parts,
            head_above_water = head.y - waterline, ?hand, ?foot, "Smoke verified visible skinned parts and moving joints");
    } else {
        proof.first[stage] = Some((time, hand, foot));
    }
}
