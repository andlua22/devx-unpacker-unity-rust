use super::*;
use crate::config::{CarCfgEntry, DecodedOcFile, PlaneCfgEntry, ShipCfgEntry, VehicleCfgEntry};

#[derive(Clone, Copy)]
pub(super) struct Handling {
    pub forward: f32,
    pub reverse: f32,
    pub boost: f32,
    pub acceleration: f32,
    pub brake: f32,
    pub steer: f32,
    pub fast_steer: f32,
    pub fast_at: f32,
    pub ceiling: f32,
    pub mass_kg: f32,
    pub com_y: f32,
}

impl Handling {
    pub fn mass_tons_factor(self) -> f32 {
        (2400.0 / self.mass_kg.max(1200.0)).sqrt()
    }

    pub fn for_kind(kind: VehicleKind) -> Self {
        static TABLE: OnceLock<[Handling; 8]> = OnceLock::new();
        TABLE.get_or_init(|| {
            fn rows<T: serde::de::DeserializeOwned + Default>(root: &Path, table: &str) -> Vec<T> {
                let path = root.join(format!("cfg.{table}Cfg.json"));
                std::fs::File::open(&path).ok().and_then(|file| serde_json::from_reader::<_, DecodedOcFile<T>>(file).ok())
                    .map(|data| data.records).unwrap_or_else(|| { warn!("No vehicle tuning at {}", path.display()); Vec::new() })
            }
            let root = resolve_assets_root().join("config");
            let cars = rows::<CarCfgEntry>(&root, "Car");
            let boats = rows::<ShipCfgEntry>(&root, "Ship");
            let planes = rows::<PlaneCfgEntry>(&root, "Plane");
            let vehicles = rows::<VehicleCfgEntry>(&root, "Vehicle");
            std::array::from_fn(|index| {
                let kind = VehicleKind::from_u8(index as u8);
                let id = kind.vehicle_cfg_id();
                let mut handling = Handling {
                    forward: 12.0,
                    reverse: 3.0,
                    boost: 12.0,
                    acceleration: 8.0,
                    brake: 12.0,
                    steer: 0.65,
                    fast_steer: 0.45,
                    fast_at: 20.0,
                    ceiling: 80.0,
                    mass_kg: 2200.0,
                    com_y: 0.36,
                };
                if let Some(car) = cars.iter().find(|row| row.id == id) {
                    handling.mass_kg = car.mass.max(1200.0);
                    handling.com_y = car.com_y.clamp(0.18, 0.55) * kind.visual_scale();
                    handling.forward = car.max_speed / 3.6;
                    handling.boost = car.max_speed_with_nitrogen / 3.6;
                    handling.reverse = handling.forward * 0.45;
                    handling.steer = car.steer_angle.to_radians();
                    handling.fast_steer = car.highspeed_steer_angle.to_radians();
                    handling.fast_at = car.highspeed_steer_at_speed / 3.6;
                    let wheels = if kind.is_tank() {
                        8.0
                    } else if car.drive_type == 2 {
                        4.0
                    } else {
                        2.0
                    };
                    let load = car.mass.max(1.0) * kind.wheel_radius();
                    handling.acceleration = (car.engine_torque * 5.83 * 2.0 * wheels / load).clamp(5.8, 15.5);
                    handling.brake = (car.brake_torque * 4.0 / load).clamp(11.0, 24.0);
                } else if let Some(boat) = boats.iter().find(|row| row.id == id) {
                    handling.mass_kg = boat.mass.max(1200.0);
                    handling.com_y = 0.28;
                    handling.forward = boat.max_speed / 3.6;
                    handling.boost = handling.forward;
                    handling.reverse = boat.max_back_speed / 3.6;
                    handling.steer = boat.turn_speed.to_radians();
                    handling.acceleration = boat.engine_torque / boat.mass.max(1.0);
                    handling.brake = handling.acceleration;
                } else if let Some(plane) = planes.iter().find(|row| row.id == id) {
                    handling.mass_kg = plane.mass.max(2500.0);
                    handling.com_y = 0.45;
                    handling.forward = vehicles.iter().find(|row| row.id == id).map_or(handling.forward, |row| row.max_speed);
                    handling.boost = handling.forward;
                    handling.reverse = handling.forward;
                    handling.steer = plane.turn_speed.to_radians();
                    handling.ceiling = plane.max_fly_height;
                    handling.acceleration = plane.forward_force / plane.mass.max(1.0);
                    handling.brake = handling.acceleration;
                }
                handling
            })
        })[kind as usize]
    }
}

impl VehicleKind {
    fn wheel_footprint(self) -> Vec3 {
        let (track_half, front, rear) = match self {
            Self::OffroadJeep => (1.03, 1.90, 1.68),
            Self::ArmoredTank => (1.66, 2.40, 3.23),
            Self::CustomShopTank => (1.49, 2.07, 2.64),
            Self::CargoTruck => (1.84, 0.93, 4.85),
            Self::HuracanSportsCar => (0.90, 1.215, 1.70),
            _ => unreachable!("watercraft and aircraft have no wheel footprint"),
        };
        Vec3::new(track_half, front, rear) * self.visual_scale()
    }

    pub(super) fn wheelbase(self) -> f32 {
        let footprint = self.wheel_footprint();
        footprint.y + footprint.z
    }

    pub(super) fn track_half_width(self) -> f32 {
        self.wheel_footprint().x
    }

    pub fn suspension_travel(self) -> f32 {
        if !self.has_real_wheels() { return 0.0; }
        self.visual_scale() * if self == Self::CargoTruck { 0.30 } else { 0.20 }
    }
}

#[derive(Clone, Copy)]
pub(super) struct WheelSupport { pub height: f32, pub grade: f32, pub bank: f32 }

pub(super) fn wheel_support(kind: VehicleKind, point: Vec2, forward: Vec2, ceiling: f32, surface: impl Fn(Vec2, f32) -> f32) -> WheelSupport {
    let center = surface(point, ceiling);
    let footprint = kind.wheel_footprint();
    let side = Vec2::new(forward.y, -forward.x) * footprint.x;
    let axle = |distance: f32| {
        let sample = |offset: Vec2| {
            let reach = offset.length() + kind.suspension_travel();
            let height = surface(point + offset, center.min(ceiling) + reach);
            if (height - center).abs() <= reach { height } else { center }
        };
        let left = sample(forward * distance - side);
        let right = sample(forward * distance + side);
        ((left + right) * 0.5, (right - left) / (2.0 * footprint.x))
    };
    let (front, front_bank) = axle(footprint.y);
    let (rear, rear_bank) = axle(-footprint.z);
    let grade = (front - rear) / (footprint.y + footprint.z);
    WheelSupport { height: center.max(front - grade * footprint.y), grade, bank: (front_bank + rear_bank) * 0.5 }
}

pub(super) fn clip_velocity(velocity: &mut Vec3, outward: Vec2) {
    let normal = outward.normalize_or_zero();
    let into = velocity.xz().dot(normal).min(0.0);
    velocity.x -= into * normal.x;
    velocity.z -= into * normal.y;
}

pub(super) fn deflect_along_obstacle(yaw: &mut f32, velocity: &mut Vec3, outward: Vec2, dt: f32) {
    let Some(normal) = outward.try_normalize() else { return };
    clip_velocity(velocity, normal);
    let forward = Vec2::new(yaw.sin(), yaw.cos());
    let signed_fwd = velocity.xz().dot(forward);
    if signed_fwd.abs() > 0.35 {
        let travel_dir = if signed_fwd >= 0.0 { forward } else { -forward };
        let into_travel = travel_dir.dot(normal);
        if into_travel < -0.02 {
            let travel_right = Vec2::new(travel_dir.y, -travel_dir.x);
            *yaw += travel_right.dot(normal) * (-into_travel) * 4.2 * dt;
            let scrape = (1.0 - (-into_travel).clamp(0.0, 1.0) * 2.2 * dt).max(0.86);
            velocity.x *= scrape;
            velocity.z *= scrape;
        }
    }
}

pub(super) fn slide_at_edge(start: Vec2, next: &mut Vec3, velocity: &mut Vec3, blocked: impl Fn(Vec2) -> bool) {
    let movement = next.xz() - start;
    if movement.length_squared() < 1e-10 || !blocked(next.xz()) { return; }
    let mut safe = start;
    let mut hit = next.xz();
    for _ in 0..8 {
        let mid = (safe + hit) * 0.5;
        if blocked(mid) { hit = mid; } else { safe = mid; }
    }
    let mut outward = Vec2::ZERO;
    for direction in [Vec2::X, Vec2::Y, Vec2::new(0.70710677, 0.70710677), Vec2::new(0.70710677, -0.70710677)] {
        let probe = direction * 0.12;
        outward += direction * (i32::from(blocked(hit - probe)) - i32::from(blocked(hit + probe))) as f32;
    }
    let normal = outward.try_normalize().unwrap_or_else(|| -movement.normalize());
    let remaining = next.xz() - safe;
    let slide = safe + remaining - normal * remaining.dot(normal).min(0.0);
    let end = if blocked(slide) { safe } else { slide };
    next.x = end.x;
    next.z = end.y;
    clip_velocity(velocity, normal);
}

pub(super) fn parking_site(terrain: &TerrainColliderGrid, kind: VehicleKind, preferred: Vec2, yaw: f32, parked: &[ReplicatedVehicle]) -> Option<Vec3> {
    let forward = Vec2::new(yaw.sin(), yaw.cos());
    let half = kind.half_extents();
    let clearance_r = half.x.max(1.0) + 0.35;
    let wheel_clear_y = kind.wheel_radius().max(0.42);
    let valid = |point: Vec2| {
        if parked.iter().any(|other| other.pos.xz().distance(point) < half.z + other.kind.half_extents().z + 0.8) { return None; }
        let (height, center_normal) = terrain.sample_height_and_normal(point.x, point.y)?;
        if center_normal.y < 0.78 { return None; }
        let mut previous_y = height;
        let mut distance = -half.z;
        while distance <= half.z + 9.0 {
            let mut probe = point + forward * distance;
            let (floor, normal) = terrain.sample_height_and_normal(probe.x, probe.y)?;
            if floor < terrain.water_surface_y(probe) + 0.15 || normal.y < 0.74 || (floor - previous_y).abs() > 1.35 { return None; }
            if terrain.resolve_static_circle_xz(&mut probe.x, &mut probe.y, clearance_r, floor + wheel_clear_y, floor + 2.0 * half.y)
                || terrain.sample_static_deck_y(probe.x, probe.y, floor + half.y * 2.0).is_some_and(|deck| deck > floor + wheel_clear_y) { return None; }
            previous_y = floor;
            distance += 1.5;
        }
        Some(Vec3::new(point.x, height, point.y))
    };
    if let Some(site) = valid(preferred) { return Some(site); }
    for ring in 1..=16 {
        for direction in 0..16 {
            let angle = yaw + direction as f32 * std::f32::consts::TAU / 16.0;
            if let Some(site) = valid(preferred + Vec2::new(angle.cos(), angle.sin()) * (3 * ring) as f32) { return Some(site); }
        }
    }
    None
}
