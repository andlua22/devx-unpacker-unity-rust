use std::{path::PathBuf, sync::{Arc, OnceLock}};

use bevy::prelude::*;

use super::{parse_glb_world_triangles, ray_aabb_intersect, ray_triangle_intersect, sample_triangle_xz_height};
use crate::scene_objects::{SCENE_OBJ_FLAG_SOLID_WALL, SCENE_OBJ_FLAG_WALKABLE_DECK, SceneObjectInstance};

type Face = [Vec3; 3];

#[derive(Debug)]
pub struct PrefabMesh {
    path: PathBuf,
    geometry: OnceLock<FaceTree>,
}

impl PrefabMesh {
    pub fn new(path: PathBuf) -> Self {
        Self { path, geometry: OnceLock::new() }
    }

    fn geometry(&self) -> &FaceTree {
        self.geometry.get_or_init(|| {
            let faces = std::fs::read(&self.path).ok()
                .and_then(|bytes| parse_glb_world_triangles(&bytes).ok())
                .map(|(tris, _, _)| tris.into_iter().map(|tri| [tri.a, tri.b, tri.c]).collect())
                .unwrap_or_else(|| { warn!("Missing collision geometry: {}", self.path.display()); Vec::new() });
            FaceTree::new(faces)
        })
    }
}

#[derive(Debug)]
struct FaceTree {
    faces: Vec<Face>,
    nodes: Vec<Branch>,
}

#[derive(Debug)]
struct Branch {
    min: Vec3,
    max: Vec3,
    end: usize,
    leaf: std::ops::Range<usize>,
}

impl FaceTree {
    fn new(mut faces: Vec<Face>) -> Self {
        let mut nodes = Vec::new();
        if !faces.is_empty() { Self::partition(&mut faces, 0, &mut nodes); }
        Self { faces, nodes }
    }

    fn partition(faces: &mut [Face], first: usize, nodes: &mut Vec<Branch>) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for &vertex in faces.iter().flatten() { min = min.min(vertex); max = max.max(vertex); }
        let index = nodes.len();
        nodes.push(Branch { min, max, end: 0, leaf: first..first + faces.len() });
        if faces.len() > 12 {
            let axis = (max - min).max_position();
            let mid = faces.len() / 2;
            let center = |face: &Face| face[0][axis] + face[1][axis] + face[2][axis];
            faces.select_nth_unstable_by(mid, |left, right| center(left).total_cmp(&center(right)));
            let (left, right) = faces.split_at_mut(mid);
            nodes[index].leaf = 0..0;
            Self::partition(left, first, nodes);
            Self::partition(right, first + mid, nodes);
        }
        nodes[index].end = nodes.len();
    }
}

#[derive(Debug, Clone)]
pub struct SceneCollider {
    mesh: Arc<PrefabMesh>,
    transform: Mat4,
    inverse: Mat4,
    pub(super) world_min: Vec3,
    pub(super) world_max: Vec3,
    flags: u8,
    /// A rock or boulder, which is a shell with no inside to stand in: it pushes
    /// from outside only and its gentle faces are floors.
    rock: bool,
    mirrored: bool,
}

fn transform_bounds(matrix: Mat4, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let center = matrix.transform_point3((min + max) * 0.5);
    let half = (max - min) * 0.5;
    let extent = (matrix.x_axis.abs() * half.x + matrix.y_axis.abs() * half.y + matrix.z_axis.abs() * half.z).truncate();
    (center - extent, center + extent)
}

impl SceneCollider {
    pub fn new(mesh: Arc<PrefabMesh>, instance: &SceneObjectInstance, min: Vec3, max: Vec3) -> Self {
        let transform = Mat4::from_scale_rotation_translation(instance.scale, instance.rotation, instance.pos);
        let (world_min, world_max) = transform_bounds(transform, min, max);
        Self { mesh, transform, inverse: transform.inverse(), world_min, world_max, flags: instance.flags, rock: false, mirrored: transform.determinant() < 0.0 }
    }

    /// [designed] Which objects are rocks goes by the prefab's name, with the
    /// prefixes `tools/import_sceneinfo_world.py` uses for them.
    pub(crate) fn with_prefab_name(mut self, stem: &str) -> Self {
        self.rock = ["rock_", "stone_", "sg_", "green rock"].iter().any(|prefix| stem.starts_with(prefix));
        self
    }

    pub(super) fn is_rock(&self) -> bool {
        self.rock
    }

    fn visit(&self, min: Vec3, max: Vec3, mut visit: impl FnMut(Face)) {
        if min.cmpgt(self.world_max).any() || max.cmplt(self.world_min).any() { return; }
        let (min, max) = transform_bounds(self.inverse, min, max);
        let tree = self.mesh.geometry();
        let mut index = 0;
        while let Some(node) = tree.nodes.get(index) {
            if min.cmpgt(node.max + Vec3::splat(0.001)).any() || max.cmplt(node.min - Vec3::splat(0.001)).any() {
                index = node.end;
                continue;
            }
            for face in &tree.faces[node.leaf.clone()] { visit(face.map(|point| self.transform.transform_point3(point))); }
            index += 1;
        }
    }

    pub(super) fn top_walkable_y(&self, px: f32, pz: f32, ceiling: f32) -> Option<f32> {
        // [designed] A solid rock is a floor too where it is flat enough, or a
        // player would jump or walk into it through its top.
        let solid_rock = self.rock && self.flags & SCENE_OBJ_FLAG_SOLID_WALL != 0;
        if !(solid_rock || self.flags & SCENE_OBJ_FLAG_WALKABLE_DECK != 0) || ceiling < self.world_min.y { return None; }
        let mut best: Option<f32> = None;
        self.visit(Vec3::new(px, self.world_min.y, pz), Vec3::new(px, ceiling.min(self.world_max.y), pz), |[first, second, third]| {
            let normal = (second - first).cross(third - first);
            if normal.y.abs() >= normal.length() * 0.68
                && let Some(height) = sample_triangle_xz_height(first, second, third, px, pz)
                && height <= ceiling && best.is_none_or(|old| height > old) { best = Some(height); }
        });
        best
    }

    pub(super) fn raycast(&self, origin: Vec3, dir: Vec3, distance: f32) -> Option<(f32, Vec3)> {
        let (entry, _) = ray_aabb_intersect(origin, dir, self.world_min, self.world_max)?;
        if entry > distance { return None; }
        let end = origin + dir * distance;
        let mut best = None;
        self.visit(origin.min(end), origin.max(end), |[first, second, third]| {
            if let Some(hit) = ray_triangle_intersect(origin, dir, first, second, third)
                && hit <= distance && best.is_none_or(|(old, _)| hit < old) {
                let normal = (second - first).cross(third - first).normalize_or_zero();
                best = Some((hit, if normal.dot(dir) > 0.0 { -normal } else { normal }));
            }
        });
        best
    }

    /// With `from_outside_only` a rock's face lets through whoever is behind it,
    /// so that someone inside a rock can walk out. Without it the face pushes from
    /// both sides, which is what a search for a free place needs.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_out_circle_xz(&self, px: &mut f32, pz: &mut f32, radius: f32, bottom: f32, top: f32, from_outside_only: bool) -> bool {
        if self.flags & SCENE_OBJ_FLAG_SOLID_WALL == 0 { return false; }
        let mut center = Vec2::new(*px, *pz);
        let before = center;
        self.visit(Vec3::new(*px-radius, bottom, *pz-radius), Vec3::new(*px+radius, top, *pz+radius), |face| {
            let normal = (face[1] - face[0]).cross(face[2] - face[0]).normalize_or_zero();
            if normal.y.abs() >= 0.68 { return; }
            let mut lower = [Vec3::ZERO; 6];
            let mut upper = [Vec3::ZERO; 6];
            let count = clip_height(&face, bottom, true, &mut lower);
            let count = clip_height(&lower[..count], top, false, &mut upper);
            if count < 2 { return; }
            if from_outside_only && self.rock {
                // Which side he is on is told at his chest, or at the nearest height
                // the clipped face has: a face that begins above or below the chest
                // would otherwise let him in from outside.
                let (low, high) = upper[..count].iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), point| (low.min(point.y), high.max(point.y)));
                let height = (bottom + 0.65).clamp(low, high);
                let outward = if self.mirrored { -normal } else { normal };
                if outward.dot(Vec3::new(center.x, height, center.y) - face[0]) < 0.0 { return; }
            }
            let mut previous = upper[count - 1].xz();
            let mut closest = previous;
            let mut min_dist = f32::INFINITY;
            let mut left = false;
            let mut right = false;
            let mut area = 0.0;
            for point in &upper[..count] {
                let next = point.xz();
                let edge = next - previous;
                let relative = center - previous;
                let side = edge.perp_dot(relative);
                left |= side > 1e-5;
                right |= side < -1e-5;
                area += (previous - center).perp_dot(next - center);
                let fraction = (edge.dot(relative) / edge.length_squared().max(1e-12)).clamp(0.0, 1.0);
                let sample = previous + fraction * edge;
                let dist = center.distance_squared(sample);
                if dist < min_dist { min_dist = dist; closest = sample; }
                previous = next;
            }
            let inside = area.abs() > 1e-5 && !(left && right);
            if inside || min_dist < radius * radius {
                let mut dir = (center - closest).try_normalize().unwrap_or_else(|| normal.xz().normalize_or_zero());
                if inside { dir = -dir; }
                center = closest + dir * radius;
            }
        });
        *px = center.x;
        *pz = center.y;
        before.distance_squared(center) > 1e-10
    }

    #[cfg(test)]
    pub(super) fn fixture(faces: Vec<Face>, translation: Vec3, rotation: Quat, flags: u8) -> Self {
        Self::scaled_fixture(faces, translation, rotation, Vec3::ONE, flags)
    }

    #[cfg(test)]
    pub(super) fn scaled_fixture(faces: Vec<Face>, translation: Vec3, rotation: Quat, scale: Vec3, flags: u8) -> Self {
        let tree = FaceTree::new(faces);
        let (min, max) = (tree.nodes[0].min, tree.nodes[0].max);
        let mesh = PrefabMesh {path: PathBuf::new(), geometry: OnceLock::from(tree)};
        Self::new(Arc::new(mesh), &SceneObjectInstance { pos: translation, rotation, scale, tier: 0, flags, prefab_idx: 0 }, min, max)
    }
}

fn clip_height(input: &[Vec3], height: f32, above: bool, output: &mut [Vec3; 6]) -> usize {
    let Some(mut previous) = input.last().copied() else { return 0 };
    let mut count = 0;
    for &next in input {
        let keep = |point: Vec3| if above { point.y >= height } else { point.y <= height };
        if keep(previous) != keep(next) {
            output[count] = previous.lerp(next, (height - previous.y) / (next.y - previous.y));
            count += 1;
        }
        if keep(next) { output[count] = next; count += 1; }
        previous = next;
    }
    count
}
