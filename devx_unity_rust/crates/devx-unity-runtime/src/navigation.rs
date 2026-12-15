//! World-space navigation on supplied, indexed triangle meshes.
use crate::{GameObject, UnityComponent, UnityTime, physics::sample_triangle_xz_height};
use bevy::prelude::*;
use devx_unity_schema::{coordinates, scene::NavMeshData};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
};

#[derive(Clone, Debug)]
struct Face {
    vertices: [Vec3; 3],
    center: Vec3,
    adjacent: [Option<usize>; 3],
}
#[derive(Clone, Debug)]
pub struct NavMesh {
    faces: Vec<Face>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    StartOffMesh,
    DestinationOffMesh,
    Unreachable,
}
impl NavMesh {
    pub fn from_data(data: &NavMeshData) -> Result<Self, String> {
        let adjacent = data.neighbors()?;
        let faces = data
            .triangles
            .iter()
            .zip(adjacent)
            .map(|(indices, adjacent)| {
                let vertices =
                    indices.map(|i| Vec3::from_array(coordinates::position(data.vertices[i])));
                let [a, b, c] = vertices;
                Face {
                    vertices,
                    center: a / 3. + b / 3. + c / 3.,
                    adjacent,
                }
            })
            .collect();
        Ok(Self { faces })
    }

    // Require a surface point, allowing for transform roundoff. This also stops
    // agents on a bridge from selecting a road directly underneath it.
    fn locate(&self, p: Vec3) -> Option<usize> {
        if !p.is_finite() {
            return None;
        }
        self.faces
            .iter()
            .enumerate()
            .filter_map(|(i, face)| {
                let [a, b, c] = face.vertices;
                let y = sample_triangle_xz_height(a, b, c, p.x, p.z)?;
                let error = (p.y - y).abs();
                (error <= 1e-3).then_some((i, error))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Find a connected corridor by A* with centroid distance as edge cost and
    /// heuristic. The input triangle index breaks ties, independent of hash order.
    fn corridor(&self, start: usize, end: usize) -> Result<Vec<usize>, PathError> {
        let mut previous = vec![None; self.faces.len()];
        let mut costs = vec![f64::INFINITY; self.faces.len()];
        let mut closed = vec![false; self.faces.len()];
        costs[start] = 0.;
        let mut open = BinaryHeap::from([Reverse((0_u64, start))]);
        let center = |i: usize| self.faces[i].center.as_dvec3();
        while let Some(Reverse((_, i))) = open.pop() {
            if closed[i] {
                continue;
            }
            if i == end {
                let mut path = vec![i];
                while let Some(parent) = previous[*path.last().unwrap()] {
                    path.push(parent);
                }
                path.reverse();
                return Ok(path);
            }
            closed[i] = true;
            for next in self.faces[i].adjacent.into_iter().flatten() {
                let candidate = costs[i] + center(i).distance(center(next));
                if candidate < costs[next] {
                    previous[next] = Some(i);
                    costs[next] = candidate;
                    let estimate = candidate + center(next).distance(center(end));
                    // The IEEE bit patterns of nonnegative distances sort numerically.
                    open.push(Reverse((estimate.to_bits(), next)));
                }
            }
        }
        Err(PathError::Unreachable)
    }

    /// Both endpoints use Bevy world coordinates. The result excludes the start.
    pub fn calculate_path(
        &self,
        start: Vec3,
        destination: Vec3,
    ) -> Result<VecDeque<Vec3>, PathError> {
        let first = self.locate(start).ok_or(PathError::StartOffMesh)?;
        let last = self
            .locate(destination)
            .ok_or(PathError::DestinationOffMesh)?;
        if first == last {
            return Ok(if start == destination {
                VecDeque::new()
            } else {
                VecDeque::from([destination])
            });
        }
        let faces = self.corridor(first, last)?;
        let mut path = VecDeque::from([start]);
        for pair in faces.windows(2) {
            let face = &self.faces[pair[0]];
            let i = face
                .adjacent
                .iter()
                .position(|&other| other == Some(pair[1]))
                .unwrap();
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % 3];
            let crossing = cross_edge(*path.back().unwrap(), destination, a, b);
            push_point(&mut path, crossing);
        }
        push_point(&mut path, destination);
        path.pop_front();
        Ok(path)
    }
}

// Cross the shared edge on a straight course to the goal where possible. For a
// bend use the midpoint. Consecutive points always lie in a common convex face.
fn cross_edge(from: Vec3, to: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let direction = (to - from).xz();
    let edge = (b - a).xz();
    let offset = (a - from).xz();
    let denom = direction.perp_dot(edge);
    if denom.abs() > 1e-8 {
        let t = offset.perp_dot(edge) / denom;
        let u = offset.perp_dot(direction) / denom;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return a.lerp(b, u);
        }
    }
    a.midpoint(b)
}
fn push_point(path: &mut VecDeque<Vec3>, point: Vec3) {
    let n = path.len();
    let last = path[n - 1];
    if last == point {
        return;
    }
    if n >= 2 {
        let a = path[n - 2];
        let direction = (point - a).normalize_or_zero();
        if (last - a).cross(direction).length_squared() < 1e-10 && (last - a).dot(point - last) > 0.
        {
            path.pop_back();
        }
    }
    path.push_back(point);
}

#[derive(Component, Debug)]
pub struct NavMeshAgent {
    pub speed: f32,
    pub waypoints: VecDeque<Vec3>,
}
impl NavMeshAgent {
    /// A failed request leaves the agent on its previous route.
    pub fn set_destination(
        &mut self,
        mesh: &NavMesh,
        start: Vec3,
        destination: Vec3,
    ) -> Result<(), PathError> {
        self.waypoints = mesh.calculate_path(start, destination)?;
        Ok(())
    }
    fn advance(&mut self, mut position: Vec3, mut budget: f32) -> Vec3 {
        while let Some(&target) = self.waypoints.front() {
            let diff = target - position;
            let distance = diff.length();
            if !distance.is_finite() {
                break;
            }
            if distance > budget {
                return position + diff * (budget / distance);
            }
            position = target;
            self.waypoints.pop_front();
            budget -= distance;
        }
        position
    }
}

pub(crate) fn navigate(
    clock: Res<UnityTime>,
    mut agents: Query<(&UnityComponent, &mut NavMeshAgent)>,
    objects: Query<(&GameObject, Option<&ChildOf>)>,
    mut transforms: ParamSet<(
        bevy::transform::helper::TransformHelper,
        Query<&mut Transform>,
    )>,
) {
    for (c, mut agent) in &mut agents {
        let budget = agent.speed * clock.delta;
        if !c.data.enabled || agent.waypoints.is_empty() || !budget.is_finite() || budget <= 0. {
            continue;
        }
        let Ok((go, parent)) = objects.get(c.owner) else {
            continue;
        };
        if !go.active_in_hierarchy {
            continue;
        }
        let frame = if let Some(parent) = parent {
            let Ok(global) = transforms.p0().compute_global_transform(parent.parent()) else {
                continue;
            };
            let frame = global.affine();
            if frame.matrix3.determinant().abs() < 1e-9 {
                continue;
            }
            frame
        } else {
            bevy::math::Affine3A::IDENTITY
        };
        if let Ok(mut local) = transforms.p1().get_mut(c.owner) {
            let from = frame.transform_point3(local.translation);
            let to = agent.advance(from, budget);
            if from != to {
                local.translation = frame.inverse().transform_point3(to);
            }
        }
    }
}
