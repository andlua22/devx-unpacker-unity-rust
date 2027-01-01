//! Authentic APK `vThirdPersonCamera`, `vThirdPersonCameraState`, `vThirdPersonCameraListData`,
//! `CameraShakeEffect`, and `ClipPlanePoints` controller in pure Bevy `0.20.1`.
//!
//! Eliminates sprint horizontal camera drift by locking XZ look-at tracking directly on the
//! current frame while preserving smooth state parameter blending (`defaultDistance`, `height`,
//! `right`, `fov`) and 5-ray near-clip terrain/structure wall culling (`CullingRayCast`).

use bevy::prelude::*;
use serde::Deserialize;

use crate::world_physics::{ReplicatedStructure, TerrainColliderGrid};

/// APK `TPCameraMode` projection behavior.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TpCameraMode {
    #[default]
    FreeDirectional,
    FixedAngle,
    FixedPoint,
}

/// Canonical gameplay camera states matching APK `BattleCamera` / `vThirdPersonCamera` presets.
/// The `Drive*` states and `MechaControl` are the names of cfg.VehicleCfg `mainCameraStateName`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum CameraStateKind {
    #[default]
    Stand = 0,
    StandRush = 1,
    Crouch = 2,
    Prone = 3,
    Aim = 4,
    Scope = 5,
    Build = 6,
    Swim = 7,
    DriveCar = 8,
    DriveShip = 9,
    DriveTank = 10,
    DriveSmallPlane = 11,
    Dead = 12,
    DriveMoto = 13,
    DriveMiddlePlane = 14,
    DriveBigPlane = 15,
    DriveBigTank = 16,
    MechaControl = 17,
}

#[allow(dead_code)]
impl CameraStateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stand => "Stand",
            Self::StandRush => "StandRush",
            Self::Crouch => "Crouch",
            Self::Prone => "Prone",
            Self::Aim => "Aim",
            Self::Scope => "Scope",
            Self::Build => "Build",
            Self::Swim => "Swim",
            Self::DriveCar => "DriveCar",
            Self::DriveShip => "DriveShip",
            Self::DriveTank => "DriveTank",
            Self::DriveSmallPlane => "DriveSmallPlane",
            Self::Dead => "Dead",
            Self::DriveMoto => "DriveMoto",
            Self::DriveMiddlePlane => "DriveMiddlePlane",
            Self::DriveBigPlane => "DriveBigPlane",
            Self::DriveBigTank => "DriveBigTank",
            Self::MechaControl => "MechaControl",
        }
    }

    /// The state of camera.ab that this one takes its values from. `Aim` and
    /// `Build` are our own.
    fn original_name(self) -> Option<&'static str> {
        match self {
            Self::Aim | Self::Build => None,
            Self::Prone => Some("Pa"),
            Self::Scope => Some("jimiao"),
            Self::Dead => Some("Die"),
            _ => Some(self.label()),
        }
    }

    /// The camera of the vehicle of cfg.VehicleCfg row `cfg_id` with its
    /// `mainCameraStateName`.
    pub fn for_vehicle(cfg_id: i32, state_name: &str) -> Self {
        // [DESIGNED] the newer tables name a state for the maglev motorbikes whose values
        // are in a newer camera.ab than we have, so they ride with the motorbike camera.
        if state_name == "DriveMaglevMoto" {
            return Self::DriveMoto;
        }
        [
            Self::DriveCar, Self::DriveShip, Self::DriveTank, Self::DriveSmallPlane, Self::DriveMoto,
            Self::DriveMiddlePlane, Self::DriveBigPlane, Self::DriveBigTank, Self::MechaControl,
        ]
        .into_iter()
        .find(|kind| kind.label() == state_name)
        // [DESIGNED] two rows name no state: the helicopter monster flies, the other drives.
        .unwrap_or(if cfg_id == 86400 { Self::DriveSmallPlane } else { Self::DriveCar })
    }
}

/// Parameters describing a single `vThirdPersonCameraState` profile.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct VThirdPersonCameraState {
    pub name: &'static str,
    pub mode: TpCameraMode,
    pub default_distance: f32,
    pub max_distance: f32,
    pub min_distance: f32,
    pub height: f32,
    pub right: f32,
    pub look_at_position: Vec3,
    pub fov_deg: f32,
    pub smooth_follow: f32,
    pub y_min_limit: f32,
    pub y_max_limit: f32,
    pub culling_height: f32,
    pub culling_min_dist: f32,
}

impl Default for VThirdPersonCameraState {
    fn default() -> Self {
        Self {
            name: "Stand",
            mode: TpCameraMode::FreeDirectional,
            default_distance: 4.8,
            max_distance: 42.0,
            min_distance: 2.2,
            height: 1.68,
            right: 0.42,
            look_at_position: Vec3::new(0.42, 1.68, 0.0),
            fov_deg: 60.0,
            smooth_follow: 10.0,
            y_min_limit: -0.55,
            y_max_limit: 1.30,
            culling_height: 0.45,
            culling_min_dist: 1.15,
        }
    }
}

impl VThirdPersonCameraState {
    pub fn lerp_toward(&self, target: &Self, t: f32) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            name: target.name,
            mode: target.mode,
            default_distance: self.default_distance + (target.default_distance - self.default_distance) * k,
            max_distance: self.max_distance + (target.max_distance - self.max_distance) * k,
            min_distance: self.min_distance + (target.min_distance - self.min_distance) * k,
            height: self.height + (target.height - self.height) * k,
            right: self.right + (target.right - self.right) * k,
            look_at_position: self.look_at_position.lerp(target.look_at_position, k),
            fov_deg: self.fov_deg + (target.fov_deg - self.fov_deg) * k,
            smooth_follow: target.smooth_follow,
            y_min_limit: target.y_min_limit,
            y_max_limit: target.y_max_limit,
            culling_height: target.culling_height,
            culling_min_dist: target.culling_min_dist,
        }
    }
}

/// Collection mirroring APK `vThirdPersonCameraListData`.
#[derive(Debug, Clone)]
pub struct VThirdPersonCameraListData {
    pub states: [VThirdPersonCameraState; 18],
}

/// The part of a dumped `vThirdPersonCameraState` the port reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OriginalState {
    #[serde(rename = "Name")]
    name: String,
    default_distance: f32,
    look_at_position: OriginalPoint,
    fov: f32,
    y_min_limit: f32,
    y_max_limit: f32,
    culling_min_dist: f32,
}

#[derive(Deserialize)]
struct OriginalPoint {
    x: f32,
    y: f32,
}

#[derive(Deserialize)]
struct OriginalStates {
    #[serde(rename = "tpCameraStates")]
    states: Vec<OriginalState>,
}

impl Default for VThirdPersonCameraListData {
    fn default() -> Self {
        let base = VThirdPersonCameraState::default();
        let make = |name, dist, height, right, fov| VThirdPersonCameraState {
            name,
            default_distance: dist,
            height,
            right,
            look_at_position: Vec3::new(right, height, 0.0),
            fov_deg: fov,
            ..base.clone()
        };
        let mut list = Self {
            states: [
                make("Stand", 4.8, 1.68, 0.42, 60.0),
                make("StandRush", 5.2, 1.68, 0.42, 66.0),
                make("Crouch", 4.3, 1.18, 0.45, 58.0),
                make("Prone", 3.9, 0.62, 0.45, 56.0),
                VThirdPersonCameraState {
                    min_distance: 1.5,
                    ..make("Aim", 2.45, 1.60, 0.56, 46.0)
                },
                VThirdPersonCameraState {
                    min_distance: 0.0,
                    culling_min_dist: 0.0,
                    ..make("Scope", 0.0, 1.62, 0.0, 26.0)
                },
                make("Build", 6.2, 2.10, 0.25, 62.0),
                make("Swim", 5.4, 1.25, 0.28, 62.0),
                make("DriveCar", 8.2, 2.25, 0.0, 64.0),
                make("DriveShip", 9.6, 2.45, 0.0, 65.0),
                make("DriveTank", 11.4, 2.75, 0.0, 65.0),
                make("DriveSmallPlane", 13.8, 3.10, 0.0, 68.0),
                make("Dead", 7.0, 1.20, 0.0, 58.0),
                make("DriveMoto", 8.2, 2.25, 0.0, 64.0),
                make("DriveMiddlePlane", 13.8, 3.10, 0.0, 68.0),
                make("DriveBigPlane", 13.8, 3.10, 0.0, 68.0),
                make("DriveBigTank", 11.4, 2.75, 0.0, 65.0),
                make("MechaControl", 8.2, 2.25, 0.0, 64.0),
            ],
        };
        // The values above only stand in when the original's file cannot be read.
        let path = crate::config::resolve_assets_root().join("config/camera_states.json");
        match std::fs::read_to_string(&path).map_err(|error| error.to_string())
            .and_then(|text| list.apply_original(&text).map_err(|error| error.to_string()))
        {
            Ok(missing) if missing.is_empty() => {}
            Ok(missing) => warn!("{} lacks the camera states {missing:?}", path.display()),
            Err(error) => warn!("Camera states were not read from {}: {error}", path.display()),
        }
        list
    }
}

impl VThirdPersonCameraListData {
    pub fn get(&self, kind: CameraStateKind) -> &VThirdPersonCameraState {
        &self.states[kind as usize]
    }

    /// Takes the original's distance, look-at point, field of view and pitch
    /// limits from the dump of its camera states. Returns the names not in it.
    fn apply_original(&mut self, json: &str) -> Result<Vec<&'static str>, serde_json::Error> {
        use CameraStateKind as Kind;
        let original: OriginalStates = serde_json::from_str(json)?;
        let mut missing = Vec::new();
        for kind in [
            Kind::Stand, Kind::StandRush, Kind::Crouch, Kind::Prone, Kind::Scope, Kind::Swim, Kind::Dead,
            Kind::DriveCar, Kind::DriveShip, Kind::DriveTank, Kind::DriveSmallPlane, Kind::DriveMoto,
            Kind::DriveMiddlePlane, Kind::DriveBigPlane, Kind::DriveBigTank, Kind::MechaControl,
        ] {
            let Some(name) = kind.original_name() else { continue; };
            let Some(from) = original.states.iter().find(|state| state.name == name) else {
                missing.push(name);
                continue;
            };
            let state = &mut self.states[kind as usize];
            // Negative pitch looks up, as in the original.
            state.y_min_limit = from.y_min_limit.to_radians();
            state.y_max_limit = from.y_max_limit.to_radians();
            // The scope stays at the eye, with the field of view of its optic.
            if kind == Kind::Scope {
                continue;
            }
            state.default_distance = from.default_distance;
            // [DESIGNED] the wheel may zoom in to half of it, or to 2.2 m from the far cameras.
            state.min_distance = (from.default_distance * 0.5).min(2.2);
            // lookAt.x is the shoulder offset, lookAt.y the height.
            state.right = from.look_at_position.x;
            state.height = from.look_at_position.y;
            state.look_at_position = Vec3::new(state.right, state.height, 0.0);
            state.fov_deg = from.fov;
            state.culling_min_dist = from.culling_min_dist;
        }
        // [DESIGNED] aiming never pulls the camera back from where standing has it.
        let stand = self.get(Kind::Stand).default_distance;
        let aim = &mut self.states[Kind::Aim as usize];
        aim.default_distance = aim.default_distance.min(stand);
        // Our aiming and building cameras tilt as far as the standing one, so
        // that the view does not jump when they take over.
        let (min, max) = (self.get(Kind::Stand).y_min_limit, self.get(Kind::Stand).y_max_limit);
        for kind in [Kind::Aim, Kind::Build] {
            (self.states[kind as usize].y_min_limit, self.states[kind as usize].y_max_limit) = (min, max);
        }
        Ok(missing)
    }
}

/// Impulse camera shake overlay matching APK `CameraShakeEffect`.
#[derive(Debug, Clone, Default)]
pub struct CameraShakeEffect {
    pub intensity: f32,
    pub duration: f32,
    pub elapsed: f32,
}

impl CameraShakeEffect {
    #[allow(dead_code)]
    pub fn trigger_shake(&mut self, intensity: f32, duration: f32) {
        self.intensity = intensity.max(0.0);
        self.duration = duration.max(0.01);
        self.elapsed = 0.0;
    }

    pub fn sample_offset(&mut self, dt: f32, time_seed: f32) -> Vec3 {
        if self.intensity <= 1e-4 || self.elapsed >= self.duration {
            return Vec3::ZERO;
        }
        self.elapsed += dt;
        let fade = (1.0 - (self.elapsed / self.duration)).clamp(0.0, 1.0);
        let mag = self.intensity * fade;
        let phase = (time_seed + self.elapsed) * 58.0;
        Vec3::new(
            phase.sin() * mag,
            (phase * 1.37).cos() * mag * 0.75,
            (phase * 0.83).sin() * mag * 0.4,
        )
    }
}

/// Near-clip rectangle corners around the desired camera position (`ClipPlanePoints`).
#[derive(Debug, Clone, Copy)]
pub struct ClipPlanePoints {
    pub upper_left: Vec3,
    pub upper_right: Vec3,
    pub lower_left: Vec3,
    pub lower_right: Vec3,
}

impl ClipPlanePoints {
    pub fn compute(cam_pos: Vec3, cam_rot: Quat, fov_deg: f32, aspect: f32, near: f32) -> Self {
        let half_h = (fov_deg.to_radians() * 0.5).tan() * near;
        let half_w = half_h * aspect.max(0.5);
        let forward = cam_rot * -Vec3::Z;
        let right = cam_rot * Vec3::X;
        let up = cam_rot * Vec3::Y;
        let center = cam_pos + forward * near;
        Self {
            upper_left: center - right * half_w + up * half_h,
            upper_right: center + right * half_w + up * half_h,
            lower_left: center - right * half_w - up * half_h,
            lower_right: center + right * half_w - up * half_h,
        }
    }

    pub fn corners(self) -> [Vec3; 4] {
        [
            self.upper_left,
            self.upper_right,
            self.lower_left,
            self.lower_right,
        ]
    }
}

/// Pure-Bevy 1:1 `vThirdPersonCamera` rig component (re-exported as `ArenaFollowCamera`).
#[derive(Component, Debug, Clone)]
pub struct VThirdPersonCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub radius: f32,
    pub focus: Vec3,
    pub smoke_override: bool,
    pub current_state_kind: CameraStateKind,
    pub current_state: VThirdPersonCameraState,
    pub lerp_state: VThirdPersonCameraState,
    pub list_data: VThirdPersonCameraListData,
    pub smooth_between_state: f32,
    pub smoothed_height: f32,
    pub shake: CameraShakeEffect,
    pub current_cpos_distance: f32,
    pub user_zoom_offset: f32,
    /// [DESIGNED] The player's multiplier on the distance of every third-person state.
    pub distance_scale: f32,
}

impl VThirdPersonCamera {
    pub fn follow_car_heading(&mut self, forward: Vec3, dt: f32) {
        let target = (-forward.x).atan2(-forward.z);
        let delta = target - self.yaw;
        self.yaw += delta.sin().atan2(delta.cos()) * (1.0 - (-5.0 * dt).exp());
    }

    /// The radians a pixel of mouse travel turns the view. As in the original,
    /// which turns by a ray through the screen, it shrinks with what the screen
    /// shows: `base_sens` holds at the world camera's 56 degrees.
    pub fn fov_scaled_look_sensitivity(base_sens: f32, fov_deg: f32) -> f32 {
        let tan_half = |fov: f32| (fov.to_radians() * 0.5).tan();
        base_sens * tan_half(fov_deg) / tan_half(crate::optics::WORLD_FOV)
    }

    pub fn new(initial_focus: Vec3, yaw: f32, pitch: f32, radius: f32) -> Self {
        let list_data = VThirdPersonCameraListData::default();
        let state = list_data.get(CameraStateKind::Stand).clone();
        Self {
            yaw,
            pitch,
            radius,
            focus: initial_focus,
            smoke_override: false,
            current_state_kind: CameraStateKind::Stand,
            current_state: state.clone(),
            lerp_state: state,
            list_data,
            smooth_between_state: 8.5,
            smoothed_height: 1.68,
            shake: CameraShakeEffect::default(),
            current_cpos_distance: radius,
            user_zoom_offset: 0.0,
            distance_scale: 1.0,
        }
    }

    /// Transitions target camera preset (`ChangeState`). Returns `true` if state changed.
    pub fn change_state(&mut self, next: CameraStateKind) -> bool {
        if self.current_state_kind == next {
            return false;
        }
        // The sight opens and shuts at once, with no blend from or to the other cameras.
        let sight = [self.current_state_kind, next].contains(&CameraStateKind::Scope);
        self.current_state_kind = next;
        self.current_state = self.list_data.get(next).clone();
        if sight {
            self.lerp_state = self.current_state.clone();
            self.smoothed_height = self.current_state.height;
        }
        true
    }

    /// Keeps what a gun's kick leaves behind, as (up, left) in degrees.
    pub fn keep_kick(&mut self, kick: Vec2) {
        if kick == Vec2::ZERO {
            return;
        }
        self.pitch = (self.pitch - kick.x.to_radians())
            .clamp(self.current_state.y_min_limit, self.current_state.y_max_limit);
        self.yaw += kick.y.to_radians();
    }

    /// Smoothly blends `lerp_state` parameters (`default_distance`, `height`, `right`, `fov_deg`)
    /// without introducing any horizontal XZ position lag (`DoChangeState`).
    pub fn do_change_state(&mut self, dt: f32) {
        let alpha = (self.smooth_between_state * dt).clamp(0.0, 1.0);
        self.lerp_state = self.lerp_state.lerp_toward(&self.current_state, alpha);
        let h_alpha = (12.0 * dt).clamp(0.0, 1.0);
        self.smoothed_height += (self.lerp_state.height - self.smoothed_height) * h_alpha;
    }

    /// Computes horizontal-lag-free camera transform and executes 5-ray terrain + structure culling.
    #[allow(clippy::too_many_arguments)]
    pub fn camera_movement(
        &mut self,
        target_pos: Vec3,
        ads_blend: f32,
        recoil_pitch: f32,
        recoil_yaw: f32,
        aspect: f32,
        terrain_opt: Option<&TerrainColliderGrid>,
        structures: &[ReplicatedStructure],
        dt: f32,
        time_secs: f32,
    ) -> (Transform, f32) {
        self.do_change_state(dt);

        // Lock XZ anchor directly on the player's current-frame XZ (zero sprint drift!).
        let eff_yaw = self.yaw + recoil_yaw;
        let eff_pitch = (self.pitch - recoil_pitch)
            .clamp(self.lerp_state.y_min_limit, self.lerp_state.y_max_limit);
        let cos_p = eff_pitch.cos();
        let dir = Vec3::new(
            cos_p * eff_yaw.sin(),
            eff_pitch.sin(),
            cos_p * eff_yaw.cos(),
        )
        .normalize_or_zero();

        if self.current_state_kind == CameraStateKind::Scope {
            // True 1st-person optical sight camera: eye center looking forward with zero shoulder
            // parallax and zero 3rd-person orbit offset so reticles sit dead-center on target.
            let eye_pos = Vec3::new(
                target_pos.x,
                target_pos.y + self.current_state.height,
                target_pos.z,
            );
            let look_fwd = -dir;
            let look_target = eye_pos + look_fwd * 25.0;
            self.focus = look_target;
            let shake_off = self.shake.sample_offset(dt, time_secs) * 0.35;
            let tf = Transform::from_translation(eye_pos + shake_off).looking_at(look_target, Vec3::Y);
            return (tf, self.lerp_state.fov_deg);
        }

        let right_vec = Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin());
        let right_offset = self.lerp_state.right + ads_blend * 0.10;
        self.focus = Vec3::new(target_pos.x, 0.0, target_pos.z)
            + right_vec * right_offset
            + Vec3::Y * (target_pos.y + self.smoothed_height - ads_blend * 0.08);

        let default_distance = self.lerp_state.default_distance * self.distance_scale;
        let base_dist = (default_distance + self.user_zoom_offset)
            .clamp(self.lerp_state.min_distance, self.lerp_state.max_distance);
        let target_ads_dist = default_distance.min(2.45);
        let desired_dist = base_dist + (target_ads_dist - base_dist) * ads_blend;

        let ideal_cam_pos = self.focus + dir * desired_dist;
        let ideal_tf = Transform::from_translation(ideal_cam_pos).looking_at(self.focus, Vec3::Y);
        let clip_pts = ClipPlanePoints::compute(
            ideal_cam_pos,
            ideal_tf.rotation,
            self.lerp_state.fov_deg,
            aspect,
            0.12,
        );

        let culled = Self::culling_ray_cast(
            self.focus,
            dir,
            desired_dist,
            self.lerp_state.culling_min_dist,
            self.lerp_state.culling_height,
            clip_pts,
            terrain_opt,
            structures,
        );
        self.current_cpos_distance = if culled < self.current_cpos_distance {
            culled
        } else {
            let rec_alpha = (14.0 * dt).clamp(0.0, 1.0);
            self.current_cpos_distance + (culled - self.current_cpos_distance) * rec_alpha
        };

        let shake_off = self.shake.sample_offset(dt, time_secs);
        let mut cam_pos = self.focus + dir * self.current_cpos_distance + shake_off;
        if let Some(terrain) = terrain_opt {
            let ground = terrain.ground_y(cam_pos.x, cam_pos.z);
            if cam_pos.y < ground + 0.55 {
                cam_pos.y = ground + 0.55;
            }
        }
        let tf = Transform::from_translation(cam_pos).looking_at(self.focus, Vec3::Y);
        (tf, self.lerp_state.fov_deg)
    }

    /// Evaluates 5 rays (center + 4 `ClipPlanePoints`) against terrain heightfield & building AABBs.
    #[allow(clippy::too_many_arguments)]
    pub fn culling_ray_cast(
        origin: Vec3,
        dir: Vec3,
        max_dist: f32,
        min_dist: f32,
        culling_height: f32,
        clip_pts: ClipPlanePoints,
        terrain_opt: Option<&TerrainColliderGrid>,
        structures: &[ReplicatedStructure],
    ) -> f32 {
        let mut best_dist = max_dist.max(min_dist);
        let ideal_cam = origin + dir * best_dist;
        let mut targets = [Vec3::ZERO; 5];
        targets[0] = ideal_cam;
        let corners = clip_pts.corners();
        targets[1..5].copy_from_slice(&corners);

        for target_pt in targets {
            let ray_vec = target_pt - origin;
            let ray_len = ray_vec.length();
            if ray_len <= 1e-4 {
                continue;
            }
            let ray_dir = ray_vec / ray_len;

            if let Some(terrain) = terrain_opt {
                if let Some((distance, _, _)) = terrain.raycast(origin, ray_dir, best_dist) {
                    best_dist = best_dist.min((distance - 0.15).max(0.12));
                }
                let steps = 8;
                for i in 1..=steps {
                    let frac = i as f32 / steps as f32;
                    let d = ray_len * frac;
                    let pt = origin + ray_dir * d;
                    let gy = terrain.ground_y(pt.x, pt.z) + culling_height;
                    if pt.y < gy {
                        best_dist = best_dist.min((d * 0.92).max(min_dist));
                        break;
                    }
                }
            }

            for s in structures {
                if s.hp == 0 || (s.is_open && matches!(s.kind, crate::world_physics::BuildPieceKind::Door | crate::world_physics::BuildPieceKind::DoubleDoor)) { continue; }
                if let Some((hit_d, _)) = s.solid().ray(origin, ray_dir)
                    && hit_d > 0.05
                    && hit_d <= best_dist
                {
                    best_dist = best_dist.min((hit_d - 0.15).max(0.12));
                }
            }
        }
        best_dist
    }
}

pub(crate) fn ray_aabb_intersect(
    origin: Vec3,
    dir: Vec3,
    min: Vec3,
    max: Vec3,
    max_dist: f32,
) -> Option<f32> {
    let mut tmin = 0.0_f32;
    let mut tmax = max_dist;
    for axis in 0..3 {
        let inv_d = if dir[axis].abs() > 1e-6 {
            1.0 / dir[axis]
        } else {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        };
        let mut t0 = (min[axis] - origin[axis]) * inv_d;
        let mut t1 = (max[axis] - origin[axis]) * inv_d;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return None;
        }
    }
    (tmin > 0.05 && tmin <= max_dist).then_some(tmin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::BuildPieceKind;

    #[test]
    fn camera_states_load_from_data() {
        let text = std::fs::read_to_string(crate::config::resolve_assets_root().join("config/camera_states.json")).unwrap();
        let mut list = VThirdPersonCameraListData::default();
        assert_eq!(list.apply_original(&text).unwrap(), Vec::<&str>::new());
        let stand = list.get(CameraStateKind::Stand);
        assert_eq!((stand.default_distance, stand.fov_deg, stand.right, stand.height), (1.7, 56.0, 0.2, 1.85));
        assert_eq!((stand.y_min_limit, stand.y_max_limit), ((-70.0_f32).to_radians(), 60.0_f32.to_radians()));
        for (kind, distance) in [
            (CameraStateKind::Prone, 1.3), (CameraStateKind::DriveCar, 8.0), (CameraStateKind::DriveMoto, 5.0),
            (CameraStateKind::DriveBigTank, 9.0), (CameraStateKind::Scope, 0.0),
            // Ours is 2.45 m, which is farther than the original stands.
            (CameraStateKind::Aim, 1.7),
        ] {
            assert_eq!(list.get(kind).default_distance, distance, "{kind:?}");
        }
    }

    #[test]
    fn every_modelled_vehicle_resolves_a_camera_state() {
        let tables = crate::sim::tables::GameTables::shared();
        let list = VThirdPersonCameraListData::default();
        let models = crate::config::resolve_assets_root().join("models");
        let mut modelled = 0;
        for row in &tables.vehicles {
            let kind = CameraStateKind::for_vehicle(row.id, &row.main_camera_state_name);
            // A named state is the row's own, but for the one we have no values of.
            if row.main_camera_state_name == "DriveMaglevMoto" {
                assert_eq!(kind, CameraStateKind::DriveMoto, "vehicle {}", row.id);
            } else if !row.main_camera_state_name.is_empty() {
                assert_eq!(kind.label(), row.main_camera_state_name, "vehicle {}", row.id);
            }
            let stem = row.ab_path.rsplit('/').next().and_then(|file| file.strip_suffix(".ab")).unwrap_or_default();
            if models.join(format!("{stem}.glb")).is_file() {
                modelled += 1;
                assert!(list.get(kind).default_distance > 0.0, "vehicle {}", row.id);
            }
        }
        assert!(modelled > 20, "{modelled}");
        assert_eq!(CameraStateKind::for_vehicle(86400, ""), CameraStateKind::DriveSmallPlane);
        assert_eq!(CameraStateKind::for_vehicle(87777, ""), CameraStateKind::DriveCar);
    }

    #[test]
    fn the_distance_setting_scales_the_camera() {
        let mut rig = VThirdPersonCamera::new(Vec3::ZERO, 0.0, 0.0, 4.8);
        let mut distance = |scale: f32| {
            rig.distance_scale = scale;
            let mut tf = Transform::default();
            for frame in 0..120 {
                tf = rig.camera_movement(Vec3::Y * 10.0, 0.0, 0.0, 0.0, 16.0 / 9.0, None, &[], 1.0 / 60.0, frame as f32).0;
            }
            tf.translation.distance(rig.focus)
        };
        assert!((distance(1.0) - 1.7).abs() < 0.02);
        assert!((distance(2.0) - 3.4).abs() < 0.02);
    }

    #[test]
    fn car_camera_tracks_behind_the_nose_across_the_yaw_seam() {
        let mut rig = VThirdPersonCamera::new(Vec3::ZERO, 3.0, 0.25, 4.8);
        let nose = Quat::from_rotation_y(0.15) * Vec3::Z;
        rig.follow_car_heading(nose, 1.0 / 60.0);
        assert!(rig.yaw > 3.0 && rig.yaw < 3.1);
        for _ in 0..60 {
            rig.follow_car_heading(nose, 1.0 / 60.0);
        }
        let rear = Vec3::new(rig.yaw.sin(), 0.0, rig.yaw.cos());
        assert!(rear.dot(nose) < -0.999);
    }

    #[test]
    fn sprint_has_zero_xz_camera_drift_and_state_blends_smoothly() {
        let mut rig = VThirdPersonCamera::new(Vec3::ZERO, 0.0, 0.25, 4.8);
        assert!(rig.change_state(CameraStateKind::StandRush));
        let mut target = Vec3::ZERO;
        let speed = 8.4;
        let dt = 1.0 / 60.0;

        for frame in 1..=60 {
            target.z += speed * dt;
            let (tf, fov) =
                rig.camera_movement(target, 0.0, 0.0, 0.0, 16.0 / 9.0, None, &[], dt, frame as f32 * dt);
            let expected_x = target.x + rig.lerp_state.right;
            let xz_err = Vec2::new(rig.focus.x - expected_x, rig.focus.z - target.z).length();
            assert!(
                xz_err < 0.01,
                "frame {frame} XZ drift {xz_err} exceeded 0.01m (fov={fov})"
            );
            assert!(tf.translation.is_finite());
        }

        let stand_fov = rig.lerp_state.fov_deg;
        assert!(rig.change_state(CameraStateKind::Aim));
        let (_, mid_fov) =
            rig.camera_movement(target, 0.0, 0.0, 0.0, 16.0 / 9.0, None, &[], 0.05, 1.05);
        assert!(
            mid_fov < stand_fov && mid_fov > 46.0,
            "FOV should blend smoothly between StandRush ({stand_fov}) and Aim (46), got {mid_fov}"
        );
    }

    #[test]
    fn scope_state_places_camera_at_eye_with_zero_offset_and_scales_sensitivity() {
        let mut rig = VThirdPersonCamera::new(Vec3::ZERO, 0.0, 0.0, 4.8);
        assert!(rig.change_state(CameraStateKind::Scope));
        let player_pos = Vec3::new(10.0, 18.0, 20.0);
        let (tf, fov) =
            rig.camera_movement(player_pos, 1.0, 0.0, 0.0, 16.0 / 9.0, None, &[], 0.25, 1.0);
        assert!(
            (tf.translation - (player_pos + Vec3::Y * 1.62)).length() < 0.01,
            "1st-person scope camera must sit at player eye height with zero parallax offset, got {}",
            tf.translation
        );
        assert!(fov < 35.0);
        // The 8x sight's 7 degrees turns about an eighth as fast as the world camera.
        let turn = |fov| VThirdPersonCamera::fov_scaled_look_sensitivity(0.007, fov);
        assert_eq!(turn(56.0), 0.007);
        assert!((turn(56.0) / turn(7.0) - 8.69).abs() < 0.01);
    }

    #[test]
    fn culling_ray_cast_pulls_camera_in_front_of_blocking_wall() {
        let origin = Vec3::new(0.0, 1.7, 0.0);
        let dir = Vec3::new(0.0, 0.0, 1.0);
        let max_dist = 5.0;
        let ideal_cam = origin + dir * max_dist;
        let ideal_tf = Transform::from_translation(ideal_cam).looking_at(origin, Vec3::Y);
        let clip = ClipPlanePoints::compute(ideal_cam, ideal_tf.rotation, 60.0, 16.0 / 9.0, 0.12);

        let wall = ReplicatedStructure {
            id: 99,
            owner_id: 1,
            kind: BuildPieceKind::Wall,
            tier: 1,
            pos: Vec3::new(0.0, 0.0, 2.5),
            yaw_deg: 0,
            hp: 250,
            max_hp: 250,
            is_open: false,
        };
        let free = VThirdPersonCamera::culling_ray_cast(
            origin,
            dir,
            max_dist,
            1.15,
            0.45,
            clip,
            None,
            &[],
        );
        let culled = VThirdPersonCamera::culling_ray_cast(
            origin,
            dir,
            max_dist,
            1.15,
            0.45,
            clip,
            None,
            &[wall],
        );
        assert!((free - max_dist).abs() < 1e-4);
        assert!(culled < 2.6, "expected wall cull < 2.6m, got {culled}");
    }
}
