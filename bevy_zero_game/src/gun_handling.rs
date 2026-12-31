//! How a firearm spreads and kicks, as `Gun.cs` reads it from `cfg.GunCfg.factors`
//! (`CaulateAimRadius`, `DoOneShootRecoil`, `DoCameraRecoilUp`,
//! `DoCameraRecoilHorizontal` and `CalShootPosAndDir`).

use bevy::math::{Vec2, Vec3};

/// Half the height of the canvas the crosshair stands on, 1920x1080.
/// [designed] The original spreads its shots over screen pixels, so its angle
/// changes with the device; we take the screen on which a unit is a pixel.
const HALF_SCREEN_UNITS: f32 = 540.0;

/// The handling columns of one gun row.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GunHandling {
    /// Columns 0 to 2: the aim circle standing still, moving and in the air.
    pub move_radius: [f32; 3],
    /// Columns 3, 4 and 5: how fast that circle widens, closes, and closes at least.
    pub move_widen: f32,
    pub move_close: f32,
    pub move_close_min: f32,
    /// Columns 6 and 7: what a shot adds to the circle, and the most it can add.
    pub shot_bloom: f32,
    pub bloom_cap: f32,
    /// Columns 8 and 9: how fast that addition dies down, and at least.
    pub bloom_decay: f32,
    pub bloom_decay_min: f32,
    /// Columns 10 and 11: how fast the circle follows it, and closes at least.
    pub bloom_follow: f32,
    pub bloom_follow_min: f32,
    /// Columns 18 to 21: how many shots in a row kick left and right.
    pub left_run: [f32; 2],
    pub right_run: [f32; 2],
    /// Columns 22 and 23: the circle sizes from which a shot kicks harder.
    pub tiers: [f32; 2],
    /// Sideways kick in degrees by tier, columns 25 to 27 and 80 to 82.
    pub yaw_kick: [[f32; 2]; 3],
    /// Upward kick in degrees by tier, columns 28 to 30 and 83 to 85.
    pub pitch_kick: [[f32; 2]; 3],
    /// Columns 40, 41 and 42: the share of the upward kick that comes back, and the
    /// speeds in degrees a second of the kick and of the way back.
    pub pitch_return: f32,
    pub pitch_rise: f32,
    pub pitch_fall: f32,
    /// Columns 31, 43 and 44: the same sideways.
    pub yaw_return: f32,
    pub yaw_rise: f32,
    pub yaw_fall: f32,
    /// A pause longer than this starts the left and right runs anew
    /// (column 45 times the single fire interval of column 53).
    pub run_reset_secs: f32,
    /// Columns 77 and 76: the share of the circle shots spread over, from the hip
    /// (iron sights too) and through a mounted sight.
    pub hip_spread: f32,
    pub sight_spread: f32,
}

impl GunHandling {
    pub fn from_factors(factors: &[f32]) -> Self {
        let at = |index: usize| factors.get(index).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
        let range = |low: usize, high: usize| [at(low), at(high)];
        Self {
            move_radius: [at(0), at(1), at(2)],
            move_widen: at(3),
            move_close: at(4),
            move_close_min: at(5),
            shot_bloom: at(6),
            bloom_cap: at(7),
            bloom_decay: at(8),
            bloom_decay_min: at(9),
            bloom_follow: at(10),
            bloom_follow_min: at(11),
            left_run: range(18, 19),
            right_run: range(20, 21),
            tiers: [at(22), at(23)],
            yaw_kick: std::array::from_fn(|tier| range(25 + tier, 80 + tier)),
            pitch_kick: std::array::from_fn(|tier| range(28 + tier, 83 + tier)),
            pitch_return: at(40),
            pitch_rise: at(41),
            pitch_fall: at(42),
            yaw_return: at(31),
            yaw_rise: at(43),
            yaw_fall: at(44),
            run_reset_secs: at(53) * 0.001 * at(45),
            hip_spread: at(77),
            sight_spread: at(76),
        }
    }
}

/// [designed] A small generator for the kicks and the spread.
#[derive(Debug, Clone, Default)]
pub struct Dice(u32);

impl Dice {
    /// A number in `0.0..1.0`.
    fn roll(&mut self) -> f32 {
        let mut x = if self.0 == 0 { 0x9e37_79b9 } else { self.0 };
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    fn between(&mut self, [low, high]: [f32; 2]) -> f32 {
        low + (high - low) * self.roll()
    }

    /// A whole number from `low` to `high`, both included.
    fn count(&mut self, [low, high]: [f32; 2]) -> i32 {
        let (low, high) = (low as i32, (high as i32).max(low as i32));
        (low + (self.roll() * (high - low + 1) as f32) as i32).min(high)
    }

    /// Where each of `pellets` rounds of one shot lands off the middle of a circle
    /// of `radius`, in canvas units. A shotgun sets its pellets evenly round it.
    pub fn spread(&mut self, radius: f32, pellets: u8) -> Vec<Vec2> {
        let pellets = pellets.max(1);
        let step = std::f32::consts::TAU / f32::from(pellets);
        let phase = self.roll() * step;
        (0..pellets)
            .map(|pellet| Vec2::from_angle(phase + step * f32::from(pellet)) * self.roll() * radius)
            .collect()
    }
}

/// The direction through a point `offset` canvas units off the middle of a view.
pub fn spread_direction(forward: Vec3, right: Vec3, up: Vec3, offset: Vec2, fov_y_deg: f32) -> Vec3 {
    let per_unit = (fov_y_deg.to_radians() * 0.5).tan() / HALF_SCREEN_UNITS;
    (forward + (right * offset.x + up * offset.y) * per_unit).normalize_or(forward)
}

/// Eases `value` to `target`; on the way down it goes at least `min_speed`.
fn ease(value: f32, target: f32, rate: f32, min_speed: f32, dt: f32) -> f32 {
    let next = value + (target - value) * (rate * dt).clamp(0.0, 1.0);
    if target < value { next.min(value - min_speed * dt).max(target) } else { next }
}

/// The circle a gun's shots spread in, in canvas units, and the crosshair's size.
#[derive(Debug, Clone, Default)]
pub struct AimCircle {
    walk: f32,
    bloom_target: f32,
    bloom: f32,
}

impl AimCircle {
    pub fn radius(&self) -> f32 {
        self.walk + self.bloom
    }

    pub fn shot(&mut self, gun: &GunHandling) {
        self.bloom_target += gun.shot_bloom;
    }

    pub fn step(&mut self, gun: &GunHandling, dt: f32, moving: bool, airborne: bool) {
        let goal = gun.move_radius[if airborne { 2 } else { usize::from(moving) }];
        self.walk = if self.walk <= goal {
            ease(self.walk, goal, gun.move_widen, 0.0, dt)
        } else {
            ease(self.walk, goal, gun.move_close, gun.move_close_min, dt)
        };
        let target = self.bloom_target.min(gun.bloom_cap);
        self.bloom_target = ease(target, 0.0, gun.bloom_decay, gun.bloom_decay_min, dt);
        self.bloom = ease(self.bloom, self.bloom_target, gun.bloom_follow, gun.bloom_follow_min, dt)
            .min(gun.bloom_cap);
    }
}

/// One axis of the kick: out to `goal`, then part of the way back.
#[derive(Debug, Clone, Default)]
struct Swing {
    at: f32,
    goal: f32,
    speed: f32,
    back_share: f32,
    back_speed: f32,
    returning: bool,
    moving: bool,
}

impl Swing {
    /// Starts a kick and gives back what the last one had reached, which stays.
    fn kick(&mut self, goal: f32, speed: f32, back_share: f32, back_speed: f32) -> f32 {
        let reached = self.at;
        *self = Self { at: 0.0, goal, speed, back_share, back_speed, returning: false, moving: true };
        reached
    }

    /// Moves on by `dt`; what the finished kick leaves behind is given back once.
    fn step(&mut self, dt: f32) -> f32 {
        if !self.moving {
            return 0.0;
        }
        let step = self.speed * dt;
        self.at += (self.goal - self.at).clamp(-step, step);
        if (self.goal - self.at).abs() > 0.01 {
            return 0.0;
        }
        self.at = self.goal;
        if !self.returning {
            self.returning = true;
            self.goal *= 1.0 - self.back_share;
            self.speed = self.back_speed;
            return 0.0;
        }
        self.moving = false;
        std::mem::take(&mut self.at)
    }
}

/// The kick of the view. Angles are in degrees, up and left positive.
#[derive(Debug, Clone, Default)]
pub struct Recoil {
    pitch: Swing,
    yaw: Swing,
    left: i32,
    right: i32,
    /// Seconds since the last shot; none before the first.
    idle: Option<f32>,
    pub dice: Dice,
}

impl Recoil {
    /// Forgets the run of left and right kicks, as another gun starts its own.
    pub fn reset_runs(&mut self) {
        self.idle = None;
    }

    /// Kicks for a shot fired while the circle has `radius`. Gives back, as
    /// (up, left), what the view keeps of the kick before.
    pub fn shot(&mut self, gun: &GunHandling, radius: f32) -> Vec2 {
        if self.idle.is_none_or(|idle| idle > gun.run_reset_secs) {
            (self.left, self.right) = (0, 0);
            if self.dice.roll() < 0.5 {
                self.left = self.dice.count(gun.left_run);
            } else {
                self.right = self.dice.count(gun.right_run);
            }
        }
        self.idle = Some(0.0);
        let tier = gun.tiers.iter().filter(|from| **from <= radius).count();
        let side = if self.left < 1 {
            self.right -= 1;
            if self.right <= 0 {
                self.left = self.dice.count(gun.left_run);
            }
            -1.0
        } else {
            self.left -= 1;
            if self.left <= 0 {
                self.right = self.dice.count(gun.right_run);
            }
            1.0
        };
        let sideways = side * self.dice.between(gun.yaw_kick[tier]);
        let upward = self.dice.between(gun.pitch_kick[tier]);
        Vec2::new(
            self.pitch.kick(upward, gun.pitch_rise, gun.pitch_return, gun.pitch_fall),
            self.yaw.kick(sideways, gun.yaw_rise, gun.yaw_return, gun.yaw_fall),
        )
    }

    /// Moves the kick on. Gives back what the view now keeps, as (up, left).
    pub fn step(&mut self, dt: f32) -> Vec2 {
        if let Some(idle) = self.idle.as_mut() {
            *idle += dt;
        }
        Vec2::new(self.pitch.step(dt), self.yaw.step(dt))
    }

    /// How far the view is turned for the moment, as (up, left).
    pub fn offset(&self) -> Vec2 {
        Vec2::new(self.pitch.at, self.yaw.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gun(id: i32) -> GunHandling {
        let guns = crate::gun_stats::GunStatsTable::load_from_config_dir(
            &crate::config::resolve_assets_root().join("config"),
        )
        .unwrap();
        guns.get(id).unwrap().handling
    }

    #[test]
    fn the_kick_and_circle_columns_are_read_where_gun_cs_reads_them() {
        let pistol = gun(52001);
        assert_eq!((pistol.pitch_rise, pistol.pitch_fall, pistol.pitch_return), (5.0, 7.0, 0.2));
        assert_eq!((pistol.yaw_rise, pistol.yaw_fall), (9.0, 10.0));
        let rifle = gun(52211);
        assert_eq!(rifle.move_radius, [14.0, 32.0, 50.0]);
        assert_eq!((rifle.shot_bloom, rifle.bloom_cap), (4.0, 40.0));
        assert_eq!(rifle.pitch_kick, [[0.34, 0.35], [0.45, 0.55], [0.5, 0.55]]);
        assert_eq!(rifle.yaw_kick, [[0.2, 0.2], [0.2, 0.25], [0.2, 0.27]]);
        assert_eq!((rifle.hip_spread, rifle.sight_spread), (1.0, 0.0));
    }

    #[test]
    fn the_circle_widens_with_walking_and_shots_and_closes_again() {
        let rifle = gun(52211);
        let mut aim = AimCircle::default();
        let run = |aim: &mut AimCircle, moving, airborne, secs: f32| {
            for _ in 0..(secs * 60.0) as u32 {
                aim.step(&rifle, 1.0 / 60.0, moving, airborne);
            }
            aim.radius()
        };
        assert!((run(&mut aim, false, false, 3.0) - 14.0).abs() < 0.1);
        assert!((run(&mut aim, true, false, 3.0) - 32.0).abs() < 0.1);
        assert!((run(&mut aim, true, true, 3.0) - 50.0).abs() < 0.1);
        assert!((run(&mut aim, false, false, 3.0) - 14.0).abs() < 0.1);
        for _ in 0..30 {
            aim.shot(&rifle);
            run(&mut aim, false, false, 0.1);
        }
        let bloomed = aim.radius();
        assert!(bloomed > 30.0 && bloomed <= 14.0 + 40.0, "{bloomed}");
        assert!((run(&mut aim, false, false, 5.0) - 14.0).abs() < 0.1);
    }

    #[test]
    fn a_kick_rises_at_its_speed_and_keeps_what_does_not_come_back() {
        let pistol = gun(52001);
        let mut recoil = Recoil::default();
        assert_eq!(recoil.shot(&pistol, 0.0), Vec2::ZERO);
        let mut kept = recoil.step(0.02);
        // 5 degrees a second upward.
        assert!((recoil.offset().x - 0.1).abs() < 1e-5, "{:?}", recoil.offset());
        let mut peak = 0.0_f32;
        for _ in 0..200 {
            peak = peak.max(recoil.offset().x);
            kept += recoil.step(0.001);
        }
        let [low, high] = pistol.pitch_kick[0];
        assert!(peak >= low - 0.02 && peak <= high + 1e-5, "{peak}");
        assert_eq!(recoil.offset(), Vec2::ZERO);
        assert!((kept.x - peak * 0.8).abs() < 0.01, "kept {kept:?} of {peak}");
        // A shot before the way back is done keeps all that the last one reached.
        recoil.shot(&pistol, 0.0);
        recoil.step(0.02);
        assert!((recoil.shot(&pistol, 0.0).x - 0.1).abs() < 1e-5);
    }

    #[test]
    fn sideways_kicks_come_in_runs_and_a_wide_circle_kicks_harder() {
        let rifle = gun(52211);
        let mut recoil = Recoil::default();
        let mut sides = Vec::new();
        for _ in 0..40 {
            recoil.shot(&rifle, 45.0);
            recoil.step(0.09);
            sides.push(recoil.offset().y > 0.0);
            assert!(recoil.offset().x >= rifle.pitch_kick[2][0].min(rifle.pitch_rise * 0.09) - 0.01);
        }
        let runs: Vec<usize> = sides.chunk_by(|a, b| a == b).map(<[bool]>::len).collect();
        assert!(runs.len() > 3, "{runs:?}");
        // Columns 18 to 21 give 2 to 7 to one side and 3 to 7 to the other.
        assert!(runs[1..runs.len() - 1].iter().all(|run| (2..=7).contains(run)), "{runs:?}");
    }

    #[test]
    fn shots_spread_inside_the_circle_and_pellets_evenly_round_it() {
        let mut dice = Dice::default();
        for _ in 0..100 {
            assert!(dice.spread(30.0, 1)[0].length() <= 30.0);
        }
        let pellets = dice.spread(10.0, 4);
        assert_eq!(pellets.len(), 4);
        for pair in pellets.windows(2) {
            assert!((pair[0].angle_to(pair[1]) - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        }
        let ahead = spread_direction(Vec3::NEG_Z, Vec3::X, Vec3::Y, Vec2::new(0.0, HALF_SCREEN_UNITS), 60.0);
        assert!((ahead.angle_between(Vec3::NEG_Z).to_degrees() - 30.0).abs() < 1e-3);
    }
}
