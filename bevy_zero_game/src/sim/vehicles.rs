//! Vehicles: driving, ramming, mounted weapons, entry, reset, repair and destruction.

use bevy::prelude::*;

use crate::net::protocol::{NetEffectBroadcast, NetSoundBroadcast, TICK_HZ};
use crate::net::transport::ServerWorld;
use crate::sim::WOOD_ITEM_ID;
use crate::world_physics::LootDropKind;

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
                    if let Some((killed_kind, drop_pos)) = self.damage_enemy(eid, 42) {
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

    pub(crate) fn op_hit_vehicle(&mut self, pid: u16, target_id: u32, param_b: u8, vehicle_damage: Option<u16>) {
        let dmg = vehicle_damage.unwrap_or_else(|| u16::from(param_b.clamp(4, 180)));
        self.damage_vehicle(pid, target_id as u16, dmg);
    }

    /// Damages a vehicle for `pid`; its wreck costs the driver 65 HP.
    pub(crate) fn damage_vehicle(&mut self, pid: u16, veh_id: u16, dmg: u16) {
        let mut blast_victim: Option<(u16, Vec3)> = None;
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
                    blast_victim = Some((prev_driver, v_pos));
                }
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
        if let Some((driver_id, v_pos)) = blast_victim
            && let Some(driver) = self.players.get_mut(&driver_id)
        {
            driver.hp = driver.hp.saturating_sub(65);
            if driver.hp == 0 {
                let max_hp = driver.max_hp;
                self.respawn(driver_id, crate::sim::MAX_RESPAWN_RADIUS, max_hp, false, true);
            } else {
                driver.pos = v_pos + Vec3::new(2.4, 0.6, 0.0);
            }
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
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if let Some(v) = self.vehicles.iter_mut().find(|v| v.driver_id == pid) {
            v.driver_id = 0;
            let side = Quat::from_rotation_y(v.yaw) * Vec3::X;
            let raw_exit = v.pos + side * 2.8;
            let floor = crate::world_physics::sample_surface_height(
                &self.terrain, &self.structures, raw_exit.x, raw_exit.z, raw_exit.y + 0.4,
            ).max(self.terrain.sea_level_y - 2.6);
            if let Some(driver) = self.players.get_mut(&pid) {
                driver.pos = raw_exit.with_y(raw_exit.y.max(floor));
                driver.velocity = v.velocity;
                driver.grounded = driver.pos.y <= floor + 0.015 && driver.velocity.y <= 0.0;
                driver.jump_pressed = false;
                driver.wish_xz = Vec2::ZERO;
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        } else {
            let target_vid = target_id as u16;
            let pick_idx = self
                .vehicles
                .iter()
                .position(|v| {
                    v.id == target_vid
                        && v.driver_id == 0
                        && v.hp > 0
                        && v.pos.distance_squared(p_pos) <= 9.0 * 9.0
                })
                .or_else(|| {
                    self.vehicles
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| {
                            v.driver_id == 0
                                && v.hp > 0
                                && v.pos.distance_squared(p_pos) <= 9.0 * 9.0
                        })
                        .min_by(|(_, a), (_, b)| {
                            a.pos
                                .distance_squared(p_pos)
                                .total_cmp(&b.pos.distance_squared(p_pos))
                        })
                        .map(|(i, _)| i)
                });
            if let Some(vi) = pick_idx {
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
