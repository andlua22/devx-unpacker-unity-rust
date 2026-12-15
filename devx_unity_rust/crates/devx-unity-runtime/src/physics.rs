use super::*;
pub fn sample_triangle_xz_height(a: Vec3, b: Vec3, c: Vec3, px: f32, pz: f32) -> Option<f32> {
    let v0x = b.x - a.x;
    let v0z = b.z - a.z;
    let v1x = c.x - a.x;
    let v1z = c.z - a.z;
    let v2x = px - a.x;
    let v2z = pz - a.z;
    let denom = v0x * v1z - v1x * v0z;
    if denom.abs() < 1e-7 {
        return None;
    }
    let inv = 1.0 / denom;
    let v = (v2x * v1z - v1x * v2z) * inv;
    let w = (v0x * v2z - v2x * v0z) * inv;
    let u = 1.0 - v - w;
    if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 {
        Some(u * a.y + v * b.y + w * c.y)
    } else {
        None
    }
}

pub fn ray_triangle_intersect(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let h = dir.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-7 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = inv * s.dot(h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = inv * dir.dot(q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = inv * e2.dot(q);
    (t > 1e-4).then_some(t)
}

pub fn ray_aabb_intersect(origin: Vec3, dir: Vec3, bmin: Vec3, bmax: Vec3) -> Option<(f32, Vec3)> {
    let mut tmin = 0.0_f32;
    let mut tmax = f32::MAX;
    let mut hit_normal = Vec3::Y;

    for axis in 0..3 {
        let o = origin[axis];
        let d = dir[axis];
        if d.abs() < 1e-7 {
            if o < bmin[axis] || o > bmax[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (bmin[axis] - o) * inv;
            let mut t2 = (bmax[axis] - o) * inv;
            let mut n_sign = -1.0_f32;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
                n_sign = 1.0;
            }
            if t1 > tmin {
                tmin = t1;
                let mut n = Vec3::ZERO;
                n[axis] = n_sign;
                hit_normal = n;
            }
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some((tmin, hit_normal))
}

#[derive(Component, Debug)]
pub struct Collider {
    pub center: Vec3,
    pub half_size: Vec3,
    pub trigger: bool,
}
#[derive(Component, Debug)]
pub struct CharacterController {
    pub radius: f32,
    pub height: f32,
    pub center: Vec3,
    pub displacement: Vec3,
    pub grounded: bool,
    pub slope_limit_degrees: f32,
}
#[derive(Clone, Debug)]
pub struct Bounds {
    pub owner: Entity,
    pub min: Vec3,
    pub max: Vec3,
    pub trigger: bool,
    pub rotation: Quat,
    pub half_size: Vec3,
}
#[derive(Resource, Default)]
pub struct PhysicsWorld(pub Vec<Bounds>);
impl PhysicsWorld {
    pub fn raycast(&self, from: Vec3, direction: Vec3, max: f32) -> Option<(Entity, f32, Vec3)> {
        if !from.is_finite() || max.is_nan() || max < 0. {
            return None;
        }
        let direction = direction.try_normalize()?;
        self.0
            .iter()
            .filter_map(|b| {
                let inverse = b.rotation.inverse();
                let local = inverse * (from - b.center());
                let gap = local.abs() - b.half_size;
                if gap.max_element() <= 0. {
                    // Inside rays miss. A point exactly on a face has a normal even
                    // when its entry time is zero or the ray points out of the box.
                    let face = (0..3).find(|&axis| gap[axis] == 0.)?;
                    let mut normal = Vec3::ZERO;
                    normal[face] = local[face].signum();
                    return Some((b.owner, 0., b.rotation * normal));
                }
                let (d, n) =
                    ray_aabb_intersect(local, inverse * direction, -b.half_size, b.half_size)?;
                (d <= max).then_some((b.owner, d, b.rotation * n))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
    pub fn overlap_sphere(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Entity> + '_ {
        self.0
            .iter()
            .filter(move |b| {
                let local = b.rotation.inverse() * (center - b.center());
                radius >= 0.
                    && local.distance_squared(local.clamp(-b.half_size, b.half_size))
                        <= radius * radius
            })
            .map(|b| b.owner)
    }
}
pub struct PhysicsPlugin;
impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PhysicsWorld>().add_systems(
            Update,
            (bind, collect, move_characters, collect)
                .chain()
                .in_set(Simulation::Collide),
        );
    }
}
fn bind(mut commands: Commands, added: Query<(Entity, &UnityComponent), Added<UnityComponent>>) {
    for (id, c) in &added {
        let f = &c.data.fields;
        let vec = |key: &str, default: f32| {
            Vec3::from_array(schema::coordinates::position(
                ["x", "y", "z"].map(|axis| f[key][axis].as_f64().map_or(default, |x| x as f32)),
            ))
        };
        let center = vec("m_Center", 0.);
        match c.data.kind.as_str() {
            "BoxCollider" => {
                commands.entity(id).insert(Collider {
                    center,
                    half_size: vec("m_Size", 1.).abs() * 0.5,
                    trigger: f["m_IsTrigger"] == true || f["m_IsTrigger"] == 1,
                });
            }
            "CharacterController" => {
                commands.entity(id).insert(CharacterController {
                    center,
                    radius: f["m_Radius"].as_f64().unwrap_or(0.5) as f32,
                    height: f["m_Height"].as_f64().unwrap_or(2.) as f32,
                    displacement: Vec3::ZERO,
                    grounded: false,
                    slope_limit_degrees: f["m_SlopeLimit"].as_f64().unwrap_or(45.) as f32,
                });
            }
            _ => {}
        }
    }
}
fn collect(
    mut physics: ResMut<PhysicsWorld>,
    transforms: bevy::transform::helper::TransformHelper,
    objects: Query<&GameObject>,
    colliders: Query<(&Collider, &UnityComponent)>,
) {
    physics.0.clear();
    for (collider, c) in &colliders {
        if !c.data.enabled || !objects.get(c.owner).is_ok_and(|go| go.active_in_hierarchy) {
            continue;
        }
        let Ok(tr) = transforms.compute_global_transform(c.owner) else {
            continue;
        };
        let center = tr.transform_point(collider.center);
        let matrix = tr.affine().matrix3;
        if matrix.determinant().abs() < 1e-9 {
            continue;
        }
        let (scale, rotation, _) = tr.to_scale_rotation_translation();
        let rotation = rotation.normalize();
        let half_size = scale.abs() * collider.half_size;
        let matrix = Mat3::from_quat(rotation);
        let half = matrix.x_axis.abs() * half_size.x
            + matrix.y_axis.abs() * half_size.y
            + matrix.z_axis.abs() * half_size.z;
        physics.0.push(Bounds {
            owner: c.owner,
            min: center - half,
            max: center + half,
            trigger: collider.trigger,
            rotation,
            half_size,
        });
    }
}
impl Bounds {
    fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    fn recovery(&self, center: Vec3, radius: f32, spine: f32) -> Option<Vec3> {
        let extent = Vec3::new(radius, radius + spine, radius);
        if (center - extent).cmpge(self.max).any() || (center + extent).cmple(self.min).any() {
            return None;
        }
        let separation = self.separation(center, spine);
        let distance = separation.length();
        if distance >= radius - 1e-6 {
            return None;
        }
        if distance > 1e-6 {
            return Some(separation * ((radius - distance) / distance));
        }
        // If the spine intersects the box there is no unique closest pair. Test
        // faces of the box extended by the spine, including its new side faces.
        let offset = center - self.center();
        let mut best = f32::INFINITY;
        let mut correction = Vec3::ZERO;
        for edge in Vec3::AXES.map(|axis| self.rotation * axis) {
            for axis in [edge, edge.cross(Vec3::Y)] {
                let Some(n) = axis.try_normalize() else {
                    continue;
                };
                let support = (self.rotation.inverse() * n).abs().dot(self.half_size)
                    + spine * n.y.abs()
                    + radius;
                let projection = offset.dot(n);
                let depth = support - projection.abs();
                if depth < best {
                    best = depth;
                    correction = n * depth.copysign(projection);
                }
            }
        }
        Some(correction)
    }

    // Closest pair between a vertical capsule's spine and an oriented box. In box
    // space the derivative of squared distance along the segment is monotone.
    fn separation(&self, center: Vec3, spine: f32) -> Vec3 {
        let inverse = self.rotation.inverse();
        let start = inverse * (center - self.center());
        let axis = inverse * Vec3::Y;
        let distance = |t| {
            let p: Vec3 = start + axis * t;
            p - p.clamp(-self.half_size, self.half_size)
        };
        if axis.y.abs() == 1. && axis.x == 0. && axis.z == 0. {
            return self.rotation * distance((-start.y * axis.y).clamp(-spine, spine));
        }
        let (mut lo, mut hi) = (-spine, spine);
        if distance(lo).dot(axis) >= 0. {
            return self.rotation * distance(lo);
        }
        if distance(hi).dot(axis) <= 0. {
            return self.rotation * distance(hi);
        }
        for _ in 0..20 {
            let mid = (lo + hi) * 0.5;
            if distance(mid).dot(axis) < 0. {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        self.rotation * distance((lo + hi) * 0.5)
    }

    fn sweep(&self, start: Vec3, delta: Vec3, radius: f32, spine: f32) -> Option<(f32, Vec3)> {
        let end = start + delta;
        let extent = Vec3::new(radius, radius + spine, radius);
        if (start.min(end) - extent).cmpgt(self.max).any()
            || (start.max(end) + extent).cmplt(self.min).any()
        {
            return None;
        }
        // Advance only as far as the current separating plane. Re-evaluate near edges.
        let mut fraction = 0.;
        for _ in 0..20 {
            let separation = self.separation(start + delta * fraction, spine);
            let normal = separation.try_normalize()?;
            let closing = -delta.dot(normal);
            if closing <= 1e-6 {
                return None;
            }
            let gap = separation.length() - radius;
            if gap <= 1e-5 {
                return Some((fraction, normal));
            }
            fraction += gap / closing;
            if fraction > 1. {
                return None;
            }
        }
        None
    }
}

impl PhysicsWorld {
    fn slide(
        &self,
        owner: Entity,
        center: Vec3,
        scale: Vec3,
        cc: &mut CharacterController,
    ) -> Vec3 {
        let radius = (cc.radius * scale.x.max(scale.z)).max(1e-5);
        let spine = (cc.height * scale.y * 0.5 - radius).max(0.);
        let up = cc
            .slope_limit_degrees
            .clamp(0., 90.)
            .to_radians()
            .cos()
            .max(1e-5);
        let solid = || self.0.iter().filter(|b| !b.trigger && b.owner != owner);
        let mut position = center;
        let mut delta = std::mem::take(&mut cc.displacement);
        for _ in 0..5 {
            let Some(correction) = solid()
                .filter_map(|b| b.recovery(position, radius, spine))
                .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
            else {
                break;
            };
            position += correction;
        }
        for _ in 0..5 {
            if delta.length_squared() < 1e-12 {
                break;
            }
            let contact = solid()
                .filter_map(|b| b.sweep(position, delta, radius, spine))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((fraction, normal)) = contact else {
                position += delta;
                break;
            };
            position += fraction * delta;
            delta *= 1. - fraction;
            let rise = delta.y.max(0.);
            delta -= normal * delta.dot(normal).min(0.);
            if normal.y < up && delta.y > rise {
                // Prevent an uphill step without losing the sideways component.
                delta.y = rise;
                let horizontal = normal.with_y(0.);
                delta -= horizontal * (delta.dot(normal) / horizontal.length_squared());
            }
        }
        // Use the final contact, so stepping off an edge clears grounded in this frame.
        cc.grounded = solid().any(|b| {
            b.sweep(position, -Vec3::Y * 0.001, radius, spine)
                .is_some_and(|(_, n)| n.y >= up)
        });
        position - center
    }
}

/// Displacements are in world space. Only the resolved delta returns to parent space.
fn move_characters(
    physics: Res<PhysicsWorld>,
    mut controllers: Query<(&UnityComponent, &mut CharacterController)>,
    objects: Query<(&GameObject, Option<&ChildOf>)>,
    mut transforms: ParamSet<(
        bevy::transform::helper::TransformHelper,
        Query<&mut Transform>,
    )>,
) {
    for (c, mut cc) in &mut controllers {
        let Ok((go, parent)) = objects.get(c.owner) else {
            continue;
        };
        if !go.active_in_hierarchy || !c.data.enabled {
            cc.displacement = Vec3::ZERO;
            cc.grounded = false;
            continue;
        }
        let Ok(global) = transforms.p0().compute_global_transform(c.owner) else {
            continue;
        };
        let matrix = global.affine().matrix3;
        if matrix.determinant().abs() < 1e-9 {
            continue;
        }
        let scale = Vec3::new(
            matrix.x_axis.length(),
            matrix.y_axis.length(),
            matrix.z_axis.length(),
        );
        let center = global.transform_point(cc.center);
        let mut delta = physics.slide(c.owner, center, scale, &mut cc);
        if let Some(parent) = parent {
            let Ok(parent) = transforms.p0().compute_global_transform(parent.parent()) else {
                continue;
            };
            delta = parent.affine().inverse().transform_vector3(delta);
        }
        if delta != Vec3::ZERO
            && let Ok(mut local) = transforms.p1().get_mut(c.owner)
        {
            local.translation += delta;
        }
    }
}
