//! A CPU simulation of the typed particle data.
//!
//! Simulated: delay, duration and looping, prewarm, rate over time and distance, bursts, the
//! start values, the point, sphere, hemisphere, cone, box (volume, shell and edges), circle, edge
//! and rectangle shapes, gravity, linear velocity and force over lifetime, size, colour and
//! rotation over lifetime, and the scaling modes. The faces and edges of a box are picked alike,
//! whatever their size. In a world simulation space the scaling mode applies to where particles
//! start and to their size, not to their velocity.
//!
//! Not simulated: every other module and shape (they emit from the emitter's origin along its
//! forward axis), orbital and radial velocity, custom simulation spaces (taken as world space)
//! and Unity's random number generator, so individual particles do not match Unity's.

use bevy::prelude::*;
use devx_unity_schema::{coordinates, particle::*};
use std::f32::consts::TAU;

const MOST_PARTICLES: usize = 65_536;

/// Why the data of a `ParticleSystem` component could not be read.
#[derive(Component, Debug)]
pub struct ParticleSystemError(pub String);

#[derive(Debug, Clone)]
pub struct Particle {
    /// In world space.
    pub position: Vec3,
    pub age: f32,
    pub lifetime: f32,
    /// The diameter of a billboard.
    pub size: f32,
    pub color: [f32; 4],
    /// About the view axis, in radians.
    pub rotation: f32,
    /// Position and velocity in the simulation space.
    at: Vec3,
    velocity: Vec3,
    start_size: f32,
    start_color: [f32; 4],
    gravity: f32,
    seed: u64,
}

/// What a particle draws between two bounds, each on its own.
#[derive(Clone, Copy)]
enum Property {
    Lifetime,
    Speed,
    Size,
    Color,
    Gravity,
    Rotation,
    VelocityX,
    VelocityY,
    VelocityZ,
    SpeedModifier,
    ForceX,
    ForceY,
    ForceZ,
    SizeOverLifetime,
    ColorOverLifetime,
    RotationOverLifetime,
}

const VELOCITY: [Property; 3] = [Property::VelocityX, Property::VelocityY, Property::VelocityZ];
const FORCE: [Property; 3] = [Property::ForceX, Property::ForceY, Property::ForceZ];

/// The draw of one property, or one axis of it, of the particle of `seed`.
fn draw(seed: u64, property: Property) -> f32 {
    Random(seed ^ (property as u64).wrapping_mul(0xd6e8_feb8_6659_fd93)).next()
}

#[derive(Debug, Clone, Copy)]
struct Random(u64);

impl Random {
    /// From 0 up to 1.
    fn next(&mut self) -> f32 {
        (self.bits() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn bits(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

#[derive(Component, Debug)]
pub struct ParticleSystem {
    pub data: ParticleSystemData,
    pub particles: Vec<Particle>,
    /// Whether it emits. It starts as `play_on_awake`; living particles go on either way.
    pub playing: bool,
    /// The scale of the emitter's own `Transform`, which the `Local` scaling mode applies alone.
    pub local_scale: Vec3,
    /// The scale that the scaling mode gives positions and sizes, as of the last emission or
    /// update. [`Particle::size`] does not include it.
    pub scale: Vec3,
    /// Seconds of emission so far, the start delay taken off.
    time: f32,
    fraction: f32,
    last_position: Option<Vec3>,
    random: Random,
}

/// A vector of Unity's space in Bevy's.
fn mirrored(v: [f32; 3]) -> Vec3 {
    Vec3::from_array(coordinates::position(v))
}

fn evaluate3(curves: &[MinMaxCurve; 3], time: f32, seed: u64, axes: [Property; 3]) -> Vec3 {
    mirrored(std::array::from_fn(|i| {
        curves[i].evaluate(time, draw(seed, axes[i]))
    }))
}

impl ParticleSystem {
    pub fn new(data: ParticleSystemData, seed: u64) -> Self {
        let seed = if data.auto_random_seed {
            seed
        } else {
            u64::from(data.random_seed)
        };
        let mut random = Random(seed);
        let delay = data.start_delay.evaluate(0.0, random.next()).max(0.0);
        Self {
            playing: data.play_on_awake,
            data,
            local_scale: Vec3::ONE,
            scale: Vec3::ONE,
            particles: Vec::new(),
            time: -delay,
            fraction: 0.0,
            last_position: None,
            random,
        }
    }

    /// The `Transform` scale that a child of the emitter needs for each unit of
    /// [`Particle::size`]: what it inherits from the emitter is replaced by [`Self::scale`].
    pub fn child_scale(&self, emitter: &GlobalTransform) -> Vec3 {
        let inherited = emitter.to_scale_rotation_translation().0;
        Vec3::select(
            inherited.cmpeq(Vec3::ZERO),
            Vec3::ZERO,
            self.scale / inherited,
        )
    }

    fn duration(&self) -> f32 {
        self.data.duration.max(0.01)
    }

    /// Where `time` is in the cycle, from 0 to 1.
    fn phase(&self, time: f32) -> f32 {
        let duration = self.duration();
        if self.data.looping {
            (time / duration).fract().max(0.0)
        } else {
            (time / duration).clamp(0.0, 1.0)
        }
    }

    /// Advances the system, with `emitter` where it is now.
    pub fn step(&mut self, delta: f32, emitter: &GlobalTransform) {
        let delta = delta * self.data.simulation_speed;
        if !(delta > 0.0 && delta.is_finite()) {
            return;
        }
        let first = self.last_position.is_none();
        if first && self.playing && self.data.looping && self.data.prewarm {
            let duration = self.duration();
            let steps = (duration * 30.0).ceil().clamp(1.0, 600.0);
            for _ in 0..steps as u32 {
                self.advance(duration / steps, emitter);
            }
        }
        self.advance(delta, emitter);
    }

    fn advance(&mut self, delta: f32, emitter: &GlobalTransform) {
        let position = emitter.translation();
        let moved = self
            .last_position
            .map_or(0.0, |last| last.distance(position));
        self.last_position = Some(position);
        self.update_particles(delta, emitter);
        if !self.playing {
            return;
        }
        let before = self.time;
        self.time += delta;
        let end = if self.data.looping {
            f32::INFINITY
        } else {
            self.duration()
        };
        let (from, to) = (before.max(0.0), self.time.min(end));
        if to <= from {
            return;
        }
        let Some(emission) = &self.data.emission else {
            return;
        };
        let phase = self.phase(from);
        let (over_time, over_distance) = (self.random.next(), self.random.next());
        self.fraction += emission.rate_over_time.evaluate(phase, over_time).max(0.0) * (to - from)
            + emission.rate_over_distance.evaluate(phase, over_distance).max(0.0) * moved;
        let mut count = self.fraction as usize;
        self.fraction = self.fraction.fract();

        let duration = self.duration();
        let cycles = (from / duration).floor() as u32..=(to / duration).floor() as u32;
        for burst in &emission.bursts {
            for cycle in cycles.clone().take(1024) {
                let start = cycle as f32 * duration;
                let repeats = match burst.cycles {
                    0 if burst.interval > 0.0 => u32::MAX,
                    n => n.max(1),
                };
                for repeat in 0..repeats.min(4096) {
                    let at = burst.time + repeat as f32 * burst.interval.max(0.0);
                    if at >= duration || start + at >= to {
                        break;
                    }
                    if start + at >= from && self.random.next() < burst.probability {
                        let n = burst.count.evaluate(at / duration, self.random.next());
                        count = count.saturating_add(n.round().max(0.0) as usize);
                    }
                }
            }
        }
        self.emit(count, emitter);
        // Whole cycles are dropped, so that the time stays exact however long it runs.
        if self.data.looping && self.time >= duration {
            self.time %= duration;
        }
    }

    /// What positions of the emitter's space are taken through, and what the shape alone is
    /// scaled by, for the scaling mode (`ParticleSystemScalingMode`: 0 hierarchy, 1 local,
    /// 2 shape).
    fn scaled(&mut self, emitter: &GlobalTransform) -> (GlobalTransform, Vec3) {
        let (scale, rotation, translation) = emitter.to_scale_rotation_translation();
        let (own, shape) = match self.data.scaling_mode {
            1 => (self.local_scale, Vec3::ONE),
            2 => (Vec3::ONE, scale),
            _ => {
                self.scale = scale;
                return (*emitter, Vec3::ONE);
            }
        };
        self.scale = own;
        let frame = Transform {
            translation,
            rotation,
            scale: own,
        };
        (frame.into(), shape)
    }

    /// Adds `count` particles at once, up to the limit of the system.
    pub fn emit(&mut self, count: usize, emitter: &GlobalTransform) {
        let most = (self.data.max_particles as usize).min(MOST_PARTICLES);
        let count = count.min(most.saturating_sub(self.particles.len()));
        let phase = self.phase(self.time.max(0.0));
        let local = self.data.simulation_space == 0;
        let (frame, shape_scale) = self.scaled(emitter);
        for _ in 0..count {
            let (at, direction) = self.shape_point();
            let at = at * shape_scale;
            let seed = self.random.bits();
            let data = &self.data;
            let speed = data.start_speed.evaluate(phase, draw(seed, Property::Speed));
            let (at, velocity) = if local {
                (at, direction * speed)
            } else {
                (
                    frame.transform_point(at),
                    emitter.rotation() * direction * speed,
                )
            };
            let size = data.start_size.x.evaluate(phase, draw(seed, Property::Size));
            let color = data.start_color.evaluate(phase, draw(seed, Property::Color));
            let lifetime = data
                .start_lifetime
                .evaluate(phase, draw(seed, Property::Lifetime));
            let turn = if self.random.next() < data.flip_rotation {
                -1.0
            } else {
                1.0
            };
            let mut particle = Particle {
                position: if local {
                    frame.transform_point(at)
                } else {
                    at
                },
                age: 0.0,
                lifetime,
                size,
                color,
                rotation: turn
                    * data
                        .start_rotation
                        .z
                        .evaluate(phase, draw(seed, Property::Rotation)),
                at,
                velocity,
                start_size: size,
                start_color: color,
                gravity: data
                    .gravity_modifier
                    .evaluate(phase, draw(seed, Property::Gravity)),
                seed,
            };
            self.over_lifetime(&mut particle);
            self.particles.push(particle);
        }
    }

    fn over_lifetime(&self, p: &mut Particle) {
        let time = (p.age / p.lifetime.max(1e-6)).clamp(0.0, 1.0);
        if let Some(size) = &self.data.size_over_lifetime {
            let random = draw(p.seed, Property::SizeOverLifetime);
            p.size = p.start_size * size.x.evaluate(time, random);
        }
        if let Some(color) = &self.data.color_over_lifetime {
            let over = color.evaluate(time, draw(p.seed, Property::ColorOverLifetime));
            p.color = std::array::from_fn(|i| p.start_color[i] * over[i]);
        }
    }

    fn update_particles(&mut self, delta: f32, emitter: &GlobalTransform) {
        let local = self.data.simulation_space == 0;
        let rotation = emitter.rotation();
        let (frame, _) = self.scaled(emitter);
        // A vector of world or emitter space in the simulation space.
        let oriented = |v: Vec3, world: bool| match (local, world) {
            (true, true) => rotation.inverse() * v,
            (false, false) => rotation * v,
            _ => v,
        };
        let mut particles = std::mem::take(&mut self.particles);
        particles.retain_mut(|p| {
            p.age += delta;
            if p.age >= p.lifetime {
                return false;
            }
            let time = p.age / p.lifetime;
            let mut acceleration = oriented(Vec3::new(0.0, -9.81, 0.0) * p.gravity, true);
            if let Some(force) = &self.data.force {
                let pushed = evaluate3(&force.force, time, p.seed, FORCE);
                acceleration += oriented(pushed, force.world_space);
            }
            p.velocity += acceleration * delta;
            let mut velocity = p.velocity;
            if let Some(over) = &self.data.velocity {
                let added = evaluate3(&over.linear, time, p.seed, VELOCITY);
                velocity += oriented(added, over.world_space);
                let random = draw(p.seed, Property::SpeedModifier);
                velocity *= over.speed_modifier.evaluate(time, random);
            }
            p.at += velocity * delta;
            p.position = if local {
                frame.transform_point(p.at)
            } else {
                p.at
            };
            if let Some(over) = &self.data.rotation_over_lifetime {
                let random = draw(p.seed, Property::RotationOverLifetime);
                p.rotation += over.z.evaluate(time, random) * delta;
            }
            self.over_lifetime(p);
            true
        });
        self.particles = particles;
    }

    /// A point of the shape and the direction of a particle that starts there, in the emitter's
    /// space.
    fn shape_point(&mut self) -> (Vec3, Vec3) {
        let forward = Vec3::Z;
        let Some(shape) = &self.data.shape else {
            return (Vec3::ZERO, forward);
        };
        let random = &mut self.random;
        let radius = shape.radius.value;
        let arc = shape.arc.value.to_radians();
        let inner = (1.0 - shape.radius_thickness.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        // How far from the centre, evenly over a disc or a ball.
        let disc = |u: f32| (inner * inner + (1.0 - inner * inner) * u).sqrt();
        let around = |u: f32| {
            let (sin, cos) = (u * arc.min(TAU)).sin_cos();
            Vec3::new(cos, sin, 0.0)
        };
        let (at, direction) = match shape.kind {
            0..=3 => {
                let cube = inner.powi(3);
                let distance = (cube + (1.0 - cube) * random.next()).cbrt();
                let z = random.next() * 2.0 - 1.0;
                let mut out = around(random.next()) * (1.0 - z * z).sqrt();
                out.z = if shape.kind >= 2 { z.abs() } else { z };
                (out * radius * distance, out)
            }
            4 | 7..=9 => {
                let distance = disc(random.next());
                let out = around(random.next());
                let (sin, cos) = (shape.angle.to_radians() * distance).sin_cos();
                let direction = out * sin + forward * cos;
                let mut at = out * radius * distance;
                if shape.kind >= 8 {
                    at += direction * shape.length * random.next();
                }
                (at, direction)
            }
            5 | 15 | 16 => {
                let mut at = Vec3::new(random.next(), random.next(), random.next()) - 0.5;
                if shape.kind != 5 {
                    // A shell keeps one coordinate on a face; an edge keeps the two others.
                    let axis = ((random.next() * 3.0) as usize).min(2);
                    for i in 0..3 {
                        if (i == axis) == (shape.kind == 15) {
                            at[i] = if random.next() < 0.5 { -0.5 } else { 0.5 };
                        }
                    }
                }
                (at, forward)
            }
            10 | 11 => {
                let distance = disc(random.next());
                let out = around(random.next());
                (out * radius * distance, out)
            }
            12 => (
                Vec3::X * radius * (random.next() * 2.0 - 1.0),
                Vec3::Y,
            ),
            18 => (
                Vec3::new(random.next() - 0.5, random.next() - 0.5, 0.0),
                forward,
            ),
            _ => (Vec3::ZERO, forward),
        };
        let [x, y, z] = shape.rotation.map(f32::to_radians);
        // Unity turns about Z, then X, then Y.
        let turn = Quat::from_euler(EulerRot::YXZ, y, x, z);
        let scale = Vec3::from_array(shape.scale);
        let at = turn * (at * scale) + Vec3::from_array(shape.position);
        let direction = (turn * direction).normalize_or_zero();
        (mirrored(at.to_array()), mirrored(direction.to_array()))
    }
}
