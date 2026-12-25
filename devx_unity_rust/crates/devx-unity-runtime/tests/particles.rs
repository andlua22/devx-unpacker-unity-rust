use bevy::prelude::*;
use devx_unity_runtime::environment::{Particle, ParticleSystem};
use devx_unity_schema::particle::*;

fn constant(value: f32) -> MinMaxCurve {
    MinMaxCurve::Constant { value }
}

fn system() -> ParticleSystemData {
    ParticleSystemData {
        duration: 1.0,
        looping: true,
        play_on_awake: true,
        simulation_speed: 1.0,
        max_particles: 100,
        start_lifetime: constant(10.0),
        start_speed: constant(2.0),
        start_size: Size {
            x: constant(4.0),
            yz: None,
        },
        ..Default::default()
    }
}

fn run(data: ParticleSystemData, steps: usize, delta: f32) -> ParticleSystem {
    let mut system = ParticleSystem::new(data, 1);
    for _ in 0..steps {
        system.step(delta, &GlobalTransform::IDENTITY);
    }
    system
}

#[test]
fn bursts_repeat_each_cycle_after_the_delay() {
    let mut data = system();
    data.start_delay = constant(0.5);
    data.emission = Some(Emission {
        bursts: vec![Burst {
            time: 0.25,
            count: constant(3.0),
            cycles: 2,
            interval: 0.25,
            probability: 1.0,
        }],
        ..Default::default()
    });
    // The delay is 0.5 s; bursts fire at 0.25 and 0.5 of each second after it.
    let count = |seconds: usize| run(data.clone(), seconds, 0.125).particles.len();
    assert_eq!([count(6), count(7), count(9), count(15), count(17)], [0, 3, 6, 9, 12]);
    let mut once = data.clone();
    once.looping = false;
    assert_eq!(run(once, 40, 0.125).particles.len(), 6);
}

#[test]
fn particles_take_the_start_values_and_those_over_their_lifetime() {
    let mut data = system();
    data.start_lifetime = constant(1.0);
    data.max_particles = 3;
    data.emission = Some(Emission {
        rate_over_time: constant(16.0),
        ..Default::default()
    });
    data.size_over_lifetime = Some(Size {
        x: MinMaxCurve::Curve {
            multiplier: 1.0,
            max: Curve {
                keys: [(0.0, 1.0), (1.0, 0.0)]
                    .map(|(time, value)| Keyframe {
                        time,
                        value,
                        in_slope: -1.0,
                        out_slope: -1.0,
                        weighted_mode: 0,
                        in_weight: 0.0,
                        out_weight: 0.0,
                    })
                    .to_vec(),
                ..Default::default()
            },
        },
        yz: None,
    });
    let system = run(data, 3, 0.25);
    assert_eq!(system.particles.len(), 3);
    let oldest = &system.particles[0];
    // Without a shape a particle moves along +Z at its start speed.
    assert!(oldest.position.abs_diff_eq(Vec3::Z, 1e-5), "{:?}", oldest.position);
    assert!((oldest.size - 2.0).abs() < 1e-5, "{}", oldest.size);
}

/// A system that only emits what it is told to, with particles that stay where they start.
fn still() -> ParticleSystemData {
    let mut data = system();
    data.start_speed = constant(0.0);
    data
}

fn shaped(kind: i32) -> ParticleSystemData {
    let mut data = still();
    data.shape = Some(Shape {
        kind,
        scale: [1.0; 3],
        radius: ShapeValue {
            value: 2.0,
            ..Default::default()
        },
        arc: ShapeValue {
            value: 360.0,
            ..Default::default()
        },
        ..Default::default()
    });
    data
}

fn emitted(data: ParticleSystemData, count: usize, emitter: &GlobalTransform) -> Vec<Particle> {
    let mut system = ParticleSystem::new(data, 1);
    system.emit(count, emitter);
    system.particles
}

#[test]
fn shapes_place_their_particles() {
    let at = |kind| {
        emitted(shaped(kind), 64, &GlobalTransform::IDENTITY)
            .iter()
            .map(|p| p.position.abs().to_array())
            .collect::<Vec<_>>()
    };
    let half = |v: f32| (v - 0.5).abs() < 1e-6;
    // A sphere of radius 2, filled to its centre only with a radius thickness.
    assert!(at(0).iter().all(|&p| (Vec3::from(p).length() - 2.0).abs() < 1e-5));
    // Box: inside; shell: on a face; edge: on an edge.
    let inside = at(5);
    assert!(inside.iter().all(|p| p.iter().all(|&v| v <= 0.5)));
    assert!(inside.iter().any(|p| p.iter().all(|&v| v < 0.45)));
    for (kind, on) in [(15, 1), (16, 2)] {
        let found = at(kind);
        assert!(found.iter().all(|p| p.iter().all(|&v| v <= 0.5 + 1e-6)));
        let held = |p: &[f32; 3]| p.iter().filter(|&&v| half(v)).count();
        assert!(found.iter().all(|p| held(p) == on), "{kind}: {found:?}");
    }
}

#[test]
fn each_property_and_axis_draws_for_itself() {
    let two = MinMaxCurve::TwoConstants {
        min: -1.0,
        max: 1.0,
    };
    let mut data = still();
    data.velocity = Some(Velocity {
        linear: [two.clone(), two.clone(), constant(0.0)],
        speed_modifier: constant(1.0),
        ..Default::default()
    });
    data.start_lifetime = MinMaxCurve::TwoConstants {
        min: 10.0,
        max: 20.0,
    };
    data.start_size.x = data.start_lifetime.clone();
    let mut system = ParticleSystem::new(data, 1);
    system.emit(32, &GlobalTransform::IDENTITY);
    system.step(1.0, &GlobalTransform::IDENTITY);
    let particles = &system.particles;
    // The x of Unity is mirrored, so equal draws would make x = -y.
    assert!(
        particles
            .iter()
            .any(|p| (p.position.x.abs() - p.position.y.abs()).abs() > 0.2),
        "{particles:?}"
    );
    assert!(
        particles.iter().any(|p| (p.lifetime - p.size).abs() > 2.0),
        "{particles:?}"
    );
}

#[test]
fn gravity_force_and_velocity_move_particles() {
    let mut data = still();
    data.gravity_modifier = constant(1.0);
    data.force = Some(Force {
        force: [constant(4.0), constant(0.0), constant(0.0)],
        ..Default::default()
    });
    data.velocity = Some(Velocity {
        linear: [constant(0.0), constant(0.0), constant(3.0)],
        speed_modifier: constant(1.0),
        ..Default::default()
    });
    let mut system = ParticleSystem::new(data, 1);
    system.emit(1, &GlobalTransform::IDENTITY);
    system.step(1.0, &GlobalTransform::IDENTITY);
    // Unity's x and z, mirrored.
    let expected = Vec3::new(-4.0, -9.81, 3.0);
    let found = system.particles[0].position;
    assert!(found.abs_diff_eq(expected, 1e-4), "{found}");
}

#[test]
fn a_prewarmed_loop_starts_full() {
    let mut data = system();
    data.emission = Some(Emission {
        rate_over_time: constant(16.0),
        ..Default::default()
    });
    assert_eq!(run(data.clone(), 1, 0.0625).particles.len(), 1);
    data.prewarm = true;
    assert_eq!(run(data, 1, 0.0625).particles.len(), 17);
}

#[test]
fn the_scaling_mode_says_whose_scale_applies() {
    // The emitter is twice its own size, and its parent makes three times that.
    let emitter = GlobalTransform::from(Transform::from_scale(Vec3::splat(6.0)));
    let found = |mode| {
        let mut data = shaped(0);
        data.scaling_mode = mode;
        data.velocity = Some(Velocity {
            linear: [constant(0.0), constant(1.0), constant(0.0)],
            speed_modifier: constant(1.0),
            ..Default::default()
        });
        let mut system = ParticleSystem::new(data, 1);
        system.local_scale = Vec3::splat(2.0);
        system.emit(1, &emitter);
        let start = system.particles[0].position;
        system.step(1.0, &emitter);
        let moved = system.particles[0].position - start;
        // What a child of the emitter has to take back of the scale that it inherits.
        assert!((system.child_scale(&emitter) * 6.0).abs_diff_eq(system.scale, 1e-5));
        (start.length(), moved.y, system.scale.x)
    };
    // Hierarchy, local and shape: the start on a sphere of radius 2, a second at 1 unit a second
    // and the scale of the size.
    for (mode, expected) in [(0, (12.0, 6.0, 6.0)), (1, (4.0, 2.0, 2.0)), (2, (12.0, 1.0, 1.0))] {
        let (start, moved, size) = found(mode);
        assert!(
            (start - expected.0).abs() < 1e-4 && (moved - expected.1).abs() < 1e-4,
            "{mode}: {start} {moved}"
        );
        assert_eq!(size, expected.2, "{mode}");
    }
}
