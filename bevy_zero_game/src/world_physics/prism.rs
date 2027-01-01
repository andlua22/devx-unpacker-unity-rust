//! The solid of a placed part: an upright prism over the convex outline that its footprint,
//! turned by its heading, makes on the ground. A square part is a box, the triangle foundation
//! and ceiling a wedge.

use bevy::prelude::*;

const MOST_CORNERS: usize = 4;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Prism {
    /// World x and z, going round.
    corners: [Vec2; MOST_CORNERS],
    len: usize,
    pub bottom: f32,
    pub top: f32,
}

impl Prism {
    /// Over `outline`, three or four corners going round as x and z in the frame of a part at
    /// `origin` that heads `yaw` radians.
    pub fn new(outline: &[Vec2], origin: Vec3, yaw: f32, bottom: f32, top: f32) -> Self {
        let turn = Quat::from_rotation_y(yaw);
        let len = outline.len().min(MOST_CORNERS);
        let mut corners = [Vec2::ZERO; MOST_CORNERS];
        for (corner, point) in corners.iter_mut().zip(outline) {
            *corner = origin.xz() + (turn * Vec3::new(point.x, 0.0, point.y)).xz();
        }
        Self { corners, len, bottom, top }
    }

    /// A rectangle of `half` sizes about `centre` in the frame of the part.
    pub fn rectangle(half: Vec2, centre: Vec2, origin: Vec3, yaw: f32, bottom: f32, top: f32) -> Self {
        let (low, high) = (centre - half, centre + half);
        Self::new(&[low, Vec2::new(high.x, low.y), high, Vec2::new(low.x, high.y)], origin, yaw, bottom, top)
    }

    pub fn corners(&self) -> &[Vec2] {
        &self.corners[..self.len]
    }

    pub fn middle(&self) -> Vec2 {
        self.corners().iter().sum::<Vec2>() / self.len as f32
    }

    /// Each side as a point of it and the direction that leaves the prism through it.
    fn sides(&self) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
        let middle = self.middle();
        (0..self.len).map(move |i| {
            let (a, b) = (self.corners[i], self.corners[(i + 1) % self.len]);
            let out = (b - a).perp().normalize_or_zero();
            (a, if out.dot(a - middle) < 0.0 { -out } else { out })
        })
    }

    /// The upright box that holds it.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let first = self.corners[0];
        let (low, high) =
            self.corners().iter().fold((first, first), |(low, high), &c| (low.min(c), high.max(c)));
        (Vec3::new(low.x, self.bottom, low.y), Vec3::new(high.x, self.top, high.y))
    }

    /// The point of the outline's area nearest to `point`.
    pub fn closest_xz(&self, point: Vec2) -> Vec2 {
        if self.sides().all(|(a, out)| (point - a).dot(out) <= 0.0) {
            return point;
        }
        (0..self.len)
            .map(|i| {
                let (a, b) = (self.corners[i], self.corners[(i + 1) % self.len]);
                let along = ((point - a).dot(b - a) / (b - a).length_squared().max(1e-9)).clamp(0.0, 1.0);
                a + (b - a) * along
            })
            .min_by(|a, b| a.distance_squared(point).total_cmp(&b.distance_squared(point)))
            .unwrap_or(point)
    }

    /// How far outside the outline `point` is; nothing when it is over it.
    pub fn distance_xz(&self, point: Vec2) -> f32 {
        self.closest_xz(point).distance(point)
    }

    pub fn closest_point(&self, point: Vec3) -> Vec3 {
        let flat = self.closest_xz(point.xz());
        Vec3::new(flat.x, point.y.clamp(self.bottom, self.top), flat.y)
    }

    pub fn contains(&self, point: Vec3) -> bool {
        (self.bottom..=self.top).contains(&point.y) && self.sides().all(|(a, out)| (point.xz() - a).dot(out) <= 1e-5)
    }

    /// The same, drawn in by `by` on every side.
    pub fn drawn_in(&self, by: f32) -> Self {
        let sides: Vec<_> = self.sides().collect();
        let mut drawn = *self;
        for i in 0..self.len {
            // The corner between the side before it and its own: both move by `by`.
            let (before, own) = (sides[(i + self.len - 1) % self.len].1, sides[i].1);
            drawn.corners[i] = self.corners[i] - (before + own) * (by / (1.0 + before.dot(own)).max(1e-3));
        }
        (drawn.bottom, drawn.top) = (self.bottom + by, self.top - by);
        drawn
    }

    /// Where a ray first meets it and the direction of the face, or the start of one from inside.
    pub fn ray(&self, origin: Vec3, dir: Vec3) -> Option<(f32, Vec3)> {
        let (mut enter, mut leave, mut face) = (0.0_f32, f32::MAX, Vec3::Y);
        // Each plane as how far the origin is outside it and how fast the ray leaves it.
        let sides = self.sides().map(|(a, out)| ((origin.xz() - a).dot(out), dir.xz().dot(out), Vec3::new(out.x, 0.0, out.y)));
        let ends = [(origin.y - self.top, dir.y, Vec3::Y), (self.bottom - origin.y, -dir.y, Vec3::NEG_Y)];
        for (outside, leaving, out) in sides.chain(ends) {
            if leaving.abs() < 1e-7 {
                if outside > 0.0 {
                    return None;
                }
                continue;
            }
            let at = -outside / leaving;
            if leaving < 0.0 {
                if at > enter {
                    (enter, face) = (at, out);
                }
            } else {
                leave = leave.min(at);
            }
            if enter > leave {
                return None;
            }
        }
        Some((enter, face))
    }

    /// Whether the two run into each other by more than `slack`.
    pub fn meets(&self, other: &Self, slack: f32) -> bool {
        let over = |axis: Vec2| {
            let span = |prism: &Self| {
                prism.corners().iter().fold((f32::MAX, f32::MIN), |(low, high), c| (low.min(c.dot(axis)), high.max(c.dot(axis))))
            };
            let ((low, high), (other_low, other_high)) = (span(self), span(other));
            high.min(other_high) - low.max(other_low) > slack
        };
        self.top.min(other.top) - self.bottom.max(other.bottom) > slack
            && self.sides().chain(other.sides()).all(|(_, axis)| over(axis))
    }

    /// Moves a circle of `radius` that reaches into it out, by the nearest side.
    pub fn push_out_circle(&self, px: &mut f32, pz: &mut f32, radius: f32) {
        let at = Vec2::new(*px, *pz);
        let away = at - self.closest_xz(at);
        let pushed = if away.length_squared() >= radius * radius {
            return;
        } else if away.length_squared() > 1e-6 {
            at + away.normalize() * (radius - away.length())
        } else {
            // The centre is inside: out by the side it is nearest to.
            let Some((deep, out)) = self
                .sides()
                .map(|(a, out)| ((at - a).dot(out), out))
                .max_by(|a, b| a.0.total_cmp(&b.0))
            else {
                return;
            };
            at + out * (radius - deep)
        };
        (*px, *pz) = (pushed.x, pushed.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(at: Vec3, yaw: f32) -> Prism {
        Prism::rectangle(Vec2::splat(2.0), Vec2::ZERO, at, yaw.to_radians(), at.y - 2.0, at.y + 2.0)
    }

    #[test]
    fn turned_boxes_meet_by_their_own_sides() {
        let one = square(Vec3::ZERO, 37.0);
        let along = Quat::from_rotation_y(37.0_f32.to_radians()) * Vec3::X;
        assert!(!one.meets(&square(along * 4.0, 37.0), 0.05), "neighbours touch");
        assert!(one.meets(&square(along * 3.0, 37.0), 0.05));
        // The upright boxes that hold them run into each other long before they do.
        assert!(!one.meets(&square(Vec3::X * 5.6, 45.0), 0.05));
        assert!(one.bounds().1.x > 2.0);
    }

    #[test]
    fn a_ray_and_a_circle_meet_a_wall_at_45_degrees_where_it_is() {
        let wall = Prism::rectangle(Vec2::new(2.1, 0.24), Vec2::ZERO, Vec3::ZERO, 45.0_f32.to_radians(), 0.0, 4.0);
        let normal = Quat::from_rotation_y(45.0_f32.to_radians()) * Vec3::Z;
        let (distance, face) = wall.ray(normal * 3.0 + Vec3::Y, -normal).unwrap();
        assert!((distance - 2.76).abs() < 1e-4 && face.abs_diff_eq(normal, 1e-4), "{distance} {face}");
        assert!(wall.ray(Vec3::new(1.5, 1.0, 1.5), Vec3::Z).is_none());
        let start = normal * 0.4;
        let (mut x, mut z) = (start.x, start.z);
        wall.push_out_circle(&mut x, &mut z, 0.42);
        assert!(Vec3::new(x, 0.0, z).abs_diff_eq(normal * 0.66, 1e-4), "{x} {z}");
        // From inside it goes out by the nearer face.
        let (mut x, mut z) = (normal.x * -0.1, normal.z * -0.1);
        wall.push_out_circle(&mut x, &mut z, 0.42);
        assert!(Vec3::new(x, 0.0, z).abs_diff_eq(normal * -0.66, 1e-4), "{x} {z}");
    }

    #[test]
    fn a_wedge_is_not_its_box() {
        let inradius = 2.0 / 3.0_f32.sqrt();
        let outline = [Vec2::new(-2.0, -inradius), Vec2::new(2.0, -inradius), Vec2::new(0.0, 2.0 * inradius)];
        let wedge = Prism::new(&outline, Vec3::ZERO, 0.0, -2.0, 2.0);
        assert!(wedge.contains(Vec3::new(0.0, 0.0, 2.0)));
        assert!(!wedge.contains(Vec3::new(1.8, 0.0, 1.5)));
        assert!(wedge.ray(Vec3::new(1.8, 5.0, 1.5), Vec3::NEG_Y).is_none());
        let drawn = wedge.drawn_in(0.1);
        assert!((drawn.corners()[0].y - (0.1 - inradius)).abs() < 1e-4, "{:?}", drawn.corners());
    }
}
