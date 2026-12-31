//! Vehicles: driving, ramming, mounted weapons, entry, reset, repair and destruction.

use bevy::prelude::*;

use crate::net::protocol::{NOTICE_NO_WAY_OUT, NetEffectBroadcast, NetSoundBroadcast, TICK_HZ};
use crate::net::transport::ServerWorld;
use crate::sim::{DamageKind, DamageSource, WOOD_ITEM_ID};
use crate::world_physics::{
    LootDropKind, PLAYER_RADIUS, ReplicatedVehicle, hand_origin, reach_is_clear, sample_surface_height,
};

impl ServerWorld {
    pub(crate) fn step_vehicles(&mut self, dt: f32) {
        let mut killed_drops: Vec<(LootDropKind, Vec3, u16)> = Vec::new();
        for vi in 0..self.vehicles.len() {
            let driver_id = self.vehicles[vi].driver_id;
            let (throttle, steer, ascend, descend, boost) = if driver_id != 0 {
                if let Some(p) = self.players.get(&driver_id) {
                    (p.wish_xz.y, p.wish_xz.x, p.ascend_held, p.descend, p.sprint)
                } else {
                    self.vehicles[vi].driver_id = 0;
                    (0.0, 0.0, false, false, false)
                }
            } else {
                (0.0, 0.0, false, false, false)
            };

            let mut v = self.vehicles[vi].clone();
            crate::world_physics::step_vehicle_kinematics(
                &self.terrain,
                &self.structures,
                &mut v,
                crate::world_physics::VehicleDriveInput {
                    throttle,
                    steer,
                    ascend,
                    descend,
                    boost,
                },
                dt,
            );
            let v_pos = v.pos;
            let v_speed = v.forward_speed().abs();
            let (seat_pos, _) = v.driver_seat_world_pose();
            let seat_yaw = v.yaw;
            let v_driver = v.driver_id;
            self.vehicles[vi] = v;

            if v_driver != 0
                && let Some(p) = self.players.get_mut(&v_driver)
            {
                p.pos = seat_pos;
                p.yaw = seat_yaw;
                p.velocity = Vec3::ZERO;
                p.grounded = true;
                p.anim_state = 0;
            }

            // Roadkill damage when ramming enemies at speed (> 8.5 m/s).
            if v_driver != 0 && v_speed > 8.5 && self.vehicles[vi].weapon_cooldown <= 0.0 {
                let hit_id = self
                    .enemies
                    .iter()
                    .find(|e| e.hp > 0 && e.pos.distance_squared(v_pos) <= 2.8 * 2.8)
                    .map(|e| e.id);
                if let Some(eid) = hit_id {
                    self.vehicles[vi].weapon_cooldown = 0.45;
                    self.vehicles[vi].velocity.x *= 0.65;
                    self.vehicles[vi].velocity.z *= 0.65;
                    if let Some((killed_kind, drop_pos)) = self.damage_enemy(DamageSource::new(DamageKind::Ram, v_driver), eid, 42) {
                        let dk = if killed_kind.is_world_boss() {
                            LootDropKind::SeniorCrate
                        } else {
                            LootDropKind::DropSack
                        };
                        killed_drops.push((dk, drop_pos, v_driver));
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }
        // Vehicle-vs-vehicle horizontal circle pushout & momentum exchange.
        for i in 0..self.vehicles.len() {
            for j in (i + 1)..self.vehicles.len() {
                if self.vehicles[i].hp == 0 || self.vehicles[j].hp == 0 {
                    continue;
                }
                let dy = (self.vehicles[i].pos.y - self.vehicles[j].pos.y).abs();
                if dy > 2.6 {
                    continue;
                }
                let ri = self.vehicles[i].kind.half_extents().x.max(1.1);
                let rj = self.vehicles[j].kind.half_extents().x.max(1.1);
                let r_sum = ri + rj;
                let diff = self.vehicles[i].pos.xz() - self.vehicles[j].pos.xz();
                let d2 = diff.length_squared();
                if d2 > 1e-5 && d2 < r_sum * r_sum {
                    let d = d2.sqrt();
                    let n = diff / d;
                    let pen = (r_sum - d) * 0.5;
                    self.vehicles[i].pos.x += n.x * pen;
                    self.vehicles[i].pos.z += n.y * pen;
                    self.vehicles[j].pos.x -= n.x * pen;
                    self.vehicles[j].pos.z -= n.y * pen;
                    let rel_v =
                        (self.vehicles[i].velocity.xz() - self.vehicles[j].velocity.xz()).dot(n);
                    if rel_v < 0.0 {
                        let impulse = n * (rel_v * 0.72);
                        self.vehicles[i].velocity.x -= impulse.x;
                        self.vehicles[i].velocity.z -= impulse.y;
                        self.vehicles[j].velocity.x += impulse.x;
                        self.vehicles[j].velocity.z += impulse.y;
                    }
                }
            }
        }

        for (dk, dpos, driver_id) in killed_drops {
            self.spawn_loot_drop(dk, dpos);
            if let Some(p) = self.players.get_mut(&driver_id) {
                p.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 15)]);
            }
        }
    }

    /// Resolves the cfg-mounted weapon for a player's current vehicle seat.
    ///
    /// `slot` mirrors the client selector: `0` = primary cannon/rocket launcher,
    /// `1` = secondary machine gun. Returns `None` outside a vehicle or for an
    /// unknown mount so callers fall back to the legacy infantry path.
    pub(crate) fn authorize_vehicle_shot(&mut self, pid: u16, slot: u8, target: Vec3) -> Option<u16> {
        let vehicle = self
            .vehicles
            .iter()
            .find(|v| v.driver_id == pid && v.hp > 0)?;
        let spec = self.vehicle_combat.vehicle(vehicle.cfg_id)?;
        let weapon = if slot == 1 {
            spec.secondary()
        } else {
            spec.primary()
        }?;
        if vehicle.pos.distance(target) > weapon.range_m() + 6.0 {
            return None;
        }
        let key = (pid, slot);
        let tick = self.tick;
        if let Some(&last) = self.vehicle_fire_ticks.get(&key) {
            let elapsed = tick.wrapping_sub(last) as f32 / TICK_HZ as f32;
            if elapsed + (1.0 / TICK_HZ as f32) < weapon.cooldown_secs() {
                return None;
            }
        }
        self.vehicle_fire_ticks.insert(key, tick);
        Some(weapon.damage())
    }

    /// [designed] Where a driver gets out of `vehicle`: beside it or behind it, with nothing
    /// between the seat and that spot, where no part would push him. The second number is the
    /// height of the floor there. `None` if there is no such spot.
    fn way_out(&self, vehicle: &ReplicatedVehicle) -> Option<(Vec3, f32)> {
        let half = vehicle.kind.half_extents();
        let turn = Quat::from_rotation_y(vehicle.yaw);
        let (aside, behind) = ((half.x + 1.0).max(2.8), (half.z + 1.0).max(2.8));
        let (seat, _) = vehicle.driver_seat_world_pose();
        let hand = seat.with_y(seat.y.max(vehicle.pos.y) + 0.6);
        [Vec3::X * aside, Vec3::NEG_X * aside, Vec3::NEG_Z * behind].into_iter().find_map(|offset| {
            let side = vehicle.pos + turn * offset;
            let floor = sample_surface_height(&self.terrain, &self.structures, side.x, side.z, side.y + 0.4)
                .max(self.terrain.sea_level_y - 2.6);
            let spot = side.with_y(side.y.max(floor));
            // The look stops 0.2 m short of its end, so it goes past the spot by the body.
            let beyond = spot + (spot - hand).with_y(0.0).normalize_or_zero() * (PLAYER_RADIUS + 0.2);
            (reach_is_clear(&self.terrain, &self.structures, hand, beyond)
                && !self.structures.iter().any(|part| part.pushes_player(spot)))
            .then_some((spot, floor))
        })
    }

    /// Damages a vehicle; its wreck costs the driver 65 HP.
    pub(crate) fn damage_vehicle(&mut self, source: DamageSource, veh_id: u16, dmg: u16) {
        let pid = source.attacker;
        let mut blast_victim: Option<(u16, ReplicatedVehicle)> = None;
        if let Some(v) = self
            .vehicles
            .iter_mut()
            .find(|v| v.id == veh_id && v.hp > 0)
        {
            v.hp = v.hp.saturating_sub(u32::from(dmg));
            if v.hp == 0 {
                let prev_driver = std::mem::replace(&mut v.driver_id, 0);
                v.velocity = Vec3::ZERO;
                let v_pos = v.pos;
                self.pending_effects.push(NetEffectBroadcast {
                    effect_id: 39,
                    pos: [v_pos.x, v_pos.y + 0.8, v_pos.z],
                    yaw: 0.0,
                    target_player_id: pid,
                });
                self.pending_sounds.push(NetSoundBroadcast {
                    sound_id: 274,
                    pos: [v_pos.x, v_pos.y, v_pos.z],
                    target_player_id: pid,
                    stop: false,
                });
                if prev_driver != 0 {
                    blast_victim = Some((prev_driver, v.clone()));
                }
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        if let Some((driver_id, wreck)) = blast_victim {
            // A driver who survives is put beside the wreck, or stays in it if it is walled in.
            let out = self.way_out(&wreck);
            if let Some((spot, _)) = out
                && let Some(driver) = self.players.get_mut(&driver_id)
                && driver.hp > 65
            {
                driver.pos = spot;
            }
            self.damage_player(DamageSource::new(DamageKind::Wreck, pid), driver_id, 65);
        }
    }

    pub(crate) fn op_reset_vehicle(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        let req_id = target_id as u16;
        if let Some(v) = self.vehicles.iter_mut().find(|v| {
            (v.id == req_id || (req_id == 0 && v.driver_id == 0))
                && v.pos.distance_squared(p_pos) <= 12.0 * 12.0
        }) {
            v.attitude = default();
            v.velocity = Vec3::ZERO;
            if v.kind.is_watercraft() {
                v.pos.y = self.terrain.water_surface_y(v.pos.xz()) - 0.12;
            } else {
                v.pos.y = crate::world_physics::sample_surface_height(
                    &self.terrain,
                    &self.structures,
                    v.pos.x,
                    v.pos.z,
                    v.pos.y + 3.0,
                );
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_enter_exit_vehicle(&mut self, pid: u16, target_id: u32, seat: u8) {
        // Seat 0 is the driver. Passenger seats are reserved in the protocol but not ported.
        if seat != 0 {
            return;
        }
        let Some(p) = self.players.get(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if let Some(index) = self.vehicles.iter().position(|v| v.driver_id == pid) {
            let Some((spot, floor)) = self.way_out(&self.vehicles[index]) else {
                self.pending_notices.push((pid, NOTICE_NO_WAY_OUT, 0));
                return;
            };
            let v = &mut self.vehicles[index];
            v.driver_id = 0;
            let velocity = v.velocity;
            if let Some(driver) = self.players.get_mut(&pid) {
                driver.pos = spot;
                driver.velocity = velocity;
                driver.grounded = spot.y <= floor + 0.015 && velocity.y <= 0.0;
                driver.jump_pressed = false;
                driver.wish_xz = Vec2::ZERO;
            }
            self.world_rev = self.world_rev.wrapping_add(1);
            return;
        }
        // A free vehicle within 9 m that the hand reaches: the named one, else the nearest.
        let hand = hand_origin(p_pos, false, false);
        let pick = self
            .vehicles
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                v.driver_id == 0
                    && v.hp > 0
                    && v.pos.distance_squared(p_pos) <= 9.0 * 9.0
                    && reach_is_clear(&self.terrain, &self.structures, hand, v.pos)
            })
            .min_by(|(_, a), (_, b)| {
                let rank = |v: &ReplicatedVehicle| (v.id != target_id as u16, v.pos.distance_squared(p_pos));
                let (a, b) = (rank(a), rank(b));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
            .map(|(index, _)| index);
        if let Some(vi) = pick {
            self.vehicles[vi].driver_id = pid;
            let (seat_pos, _) = self.vehicles[vi].driver_seat_world_pose();
            let seat_yaw = self.vehicles[vi].yaw;
            if let Some(driver) = self.players.get_mut(&pid) {
                driver.pos = seat_pos;
                driver.yaw = seat_yaw;
                driver.velocity = Vec3::ZERO;
                driver.wish_xz = Vec2::ZERO;
                driver.jump_pressed = false;
                driver.grounded = true;
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Spends the whole `fixMaterials` list of the vehicle's row and restores full HP.
    /// [designed]: the amount the original restores is unknown (`GetBaseReducedNum` is not ported).
    pub(crate) fn op_repair_vehicle(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        let Some(v) = self
            .vehicles
            .iter_mut()
            .filter(|v| {
                v.driver_id == pid
                    || v.id == target_id as u16
                    || v.pos.distance_squared(p_pos) <= 10.0 * 10.0
            })
            .min_by(|a, b| {
                a.pos
                    .distance_squared(p_pos)
                    .total_cmp(&b.pos.distance_squared(p_pos))
            })
        else {
            return;
        };
        if v.hp >= v.max_hp && v.fuel >= v.max_fuel {
            return;
        }
        let Some(cost) = self.vehicle_combat.vehicle(v.cfg_id).and_then(|spec| spec.repair_cost()) else {
            return;
        };
        if !p.spend(cost) {
            return;
        }
        v.hp = v.max_hp;
        // [designed] until using a refuel item exists.
        v.fuel = (v.fuel + 150.0).min(v.max_fuel);
        self.world_rev = self.world_rev.wrapping_add(1);
    }
}
