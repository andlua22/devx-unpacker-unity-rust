//! The order of one server tick and the dispatch of world operations.

use std::net::SocketAddr;

use bevy::prelude::*;

use crate::net::protocol::{
    self, BagAction, OP_BAG_ACTION, OP_CHANGE_BUILDING_SKIN,
    OP_CHANGE_CAMERA_STATE, OP_LEARN_DRAWING, OP_PICKUP_BUILDING, OP_SYNC_EFFECT,
    OP_SYNC_PLAYER_SEX, OP_SYNC_SOUND, PLAYER_ANIM_AIM_IDLE, PLAYER_ANIM_RUN, PLAYER_ANIM_SHOOT,
    PLAYER_ANIM_WALK,
};
use crate::net::transport::ServerWorld;
use crate::sim::{PLAYER_MOVE_SPEED, PLAYER_SPRINT_SPEED};
use crate::world_physics::{WATER_SWIM_DEPTH, step_player_kinematics};

/// The fields of one `PacketKind::WorldOp`.
#[derive(Debug, Clone, Copy)]
pub struct WorldOpRequest {
    pub op: u8,
    pub target_id: u32,
    pub param_a: u8,
    pub param_b: u8,
    pub arg: i32,
    pub pos: [f32; 3],
}

impl ServerWorld {
    /// [`Self::apply_world_request`] for the operations that carry no `arg`.
    #[cfg(test)]
    pub fn apply_world_op(
        &mut self,
        addr: &SocketAddr,
        op: u8,
        target_id: u32,
        param_a: u8,
        param_b: u8,
        pos: [f32; 3],
    ) {
        let request = WorldOpRequest { op, target_id, param_a, param_b, arg: 0, pos };
        self.apply_world_request(addr, request);
    }

    /// Processes an authoritative building, harvest, combat, or crafting request from a client.
    pub fn apply_world_request(&mut self, addr: &SocketAddr, request: WorldOpRequest) {
        let WorldOpRequest { op, target_id, param_a, param_b, arg, pos } = request;
        let Some(&pid) = self.addr_to_id.get(addr) else {
            return;
        };
        let is_vehicle_shot = matches!(
            op,
            protocol::OP_HIT_ENEMY | protocol::OP_HIT_VEHICLE
        ) && self.vehicles.iter().any(|v| v.driver_id == pid && v.hp > 0);
        let vehicle_damage = if is_vehicle_shot {
            self.authorize_vehicle_shot(pid, param_a, Vec3::from_array(pos))
        } else {
            None
        };
        if is_vehicle_shot && vehicle_damage.is_none() {
            return;
        }
        if !self.players.contains_key(&pid) {
            return;
        }
        match op {
            protocol::OP_MELEE_SWING => self.resolve_melee(pid, param_a, Vec3::from_array(pos)),
            protocol::OP_HARVEST_NODE => self.op_harvest_node(pid, target_id, param_a),
            protocol::OP_HIT_PLAYER => self.op_hit_player(pid, target_id, param_a, pos),
            protocol::OP_HIT_VEHICLE => self.op_hit_vehicle(pid, target_id, pos, vehicle_damage),
            protocol::OP_RESET_VEHICLE => self.op_reset_vehicle(pid, target_id),
            protocol::OP_PLACE_BUILD => self.op_place_build(pid, arg, target_id, pos),
            protocol::OP_UPGRADE_BUILD => self.op_upgrade_build(pid, target_id),
            protocol::OP_TOGGLE_DOOR => self.op_toggle_door(target_id),
            // Native production uses the signed 32-bit CraftRequest message.
            protocol::OP_CRAFT_RECIPE => (),
            // The quick key uses a bandage by the same rule as the bag.
            protocol::OP_CONSUME_BANDAGE => self.bag_use(pid, crate::sim::BANDAGE_ITEM_ID),
            protocol::OP_SPEND_AMMO => self.op_spend_ammo(pid, target_id),
            protocol::OP_HIT_ENEMY => self.op_hit_enemy(pid, target_id, param_a, pos, vehicle_damage),
            protocol::OP_DETONATE => self.op_detonate(pid, pos),
            protocol::OP_LOOT_DROP => self.op_loot_drop(pid, target_id),
            protocol::OP_ENTER_EXIT_VEHICLE => self.op_enter_exit_vehicle(pid, target_id, param_a),
            protocol::OP_REFUEL_OR_TOGGLE_POWER => self.op_refuel_or_toggle_power(pid, target_id),
            protocol::OP_REPAIR_VEHICLE => self.op_repair_vehicle(pid, target_id),
            protocol::OP_DEMOLISH_BUILD => self.op_demolish_build(pid, target_id),
            protocol::OP_ROTATE_BUILD => self.op_rotate_build(pid, target_id),
            protocol::OP_REPAIR_BUILD => self.op_repair_build(pid, target_id),
            protocol::OP_RELOAD_WEAPON => self.op_reload_weapon(pid),
            OP_CHANGE_BUILDING_SKIN => self.op_change_building_skin(pid, target_id, arg),
            OP_PICKUP_BUILDING => self.op_pickup_building(pid, target_id),
            OP_SYNC_EFFECT => self.op_sync_effect(pid, target_id, param_a, pos),
            OP_SYNC_SOUND => self.op_sync_sound(pid, target_id, param_b, pos),
            OP_CHANGE_CAMERA_STATE => self.op_camera_state(pid, param_a),
            OP_SYNC_PLAYER_SEX => self.op_player_sex(pid, param_a),
            OP_LEARN_DRAWING => self.op_learn_drawing(pid, target_id),
            OP_BAG_ACTION => self.op_bag_action(pid, target_id, param_a, param_b),
            _ => {}
        }
    }

    pub(crate) fn op_bag_action(&mut self, pid: u16, target_id: u32, param_a: u8, param_b: u8) {
        let item_id = target_id as i32;
        let qty = i32::from(param_b.max(1));
        match BagAction::from_wire(param_a) {
            Some(BagAction::Use) => self.bag_use(pid, item_id),
            Some(BagAction::Discard) => self.bag_discard(pid, item_id, qty),
            None => {}
        }
    }

    /// Advances the world by one tick of `dt` seconds. Returns the ids of the players who are driving.
    pub(crate) fn step_sim(&mut self, dt: f32) -> Vec<u16> {
        self.tick = self.tick.wrapping_add(1);
        self.step_needs(dt);
        for player in self.players.values_mut().filter(|player| !player.is_bot) {
            match player.craft_queue.advance(
                &self.craft_catalog,
                &mut player.inventory,
                f64::from(dt),
            ) {
                Ok(grants) if !grants.is_empty() => self.world_rev = self.world_rev.wrapping_add(1),
                Ok(_) => {}
                Err(error) => warn!(
                    "Production queue for player {} could not advance: {error}",
                    player.player_id
                ),
            }
        }
        let t = self.tick as f32 * dt;

        self.step_nodes(dt);

        self.step_loot_drops(dt);

        self.step_power_grid(dt);
        self.step_enemies(dt, t);
        self.step_turrets(dt);
        self.step_vehicles(dt);

        self.step_reload(dt);

        let driving_ids: Vec<u16> = self
            .vehicles
            .iter()
            .filter_map(|v| (v.driver_id != 0).then_some(v.driver_id))
            .collect();
        for player in self.players.values_mut() {
            if player.is_bot {
                let orbit_speed = 0.25 + ((player.player_id % 5) as f32) * 0.05;
                let phase = f32::from(player.player_id) * 0.37 + t * orbit_speed;
                let radius = 12.0 + (player.player_id % 6) as f32 * 9.0;
                let nx = self.terrain.spawn_xz.x + phase.cos() * radius;
                let nz = self.terrain.spawn_xz.y + phase.sin() * radius;
                let ny = self.terrain.ground_y(nx, nz);
                let next_pos = Vec3::new(nx, ny, nz);
                let delta = Vec2::new(next_pos.x - player.pos.x, next_pos.z - player.pos.z);
                player.pos = next_pos;
                if delta.length_squared() > 1e-6 {
                    player.yaw = delta.x.atan2(delta.y);
                }
                player.has_gun = true;
                let cycle = ((t + f32::from(player.player_id) * 0.43) % 6.0).abs();
                if cycle < 0.45 {
                    player.aiming = true;
                    player.anim_state = PLAYER_ANIM_SHOOT;
                } else if cycle < 1.3 {
                    player.aiming = true;
                    player.anim_state = PLAYER_ANIM_AIM_IDLE;
                } else if (player.player_id % 3) == 0 {
                    player.aiming = false;
                    player.anim_state = PLAYER_ANIM_RUN;
                } else {
                    player.aiming = false;
                    player.anim_state = PLAYER_ANIM_WALK;
                }
            } else if !driving_ids.contains(&player.player_id) {
                let posture_mult = if player.prone {
                    0.32
                } else if player.crouch {
                    0.55
                } else if player.aiming {
                    0.70
                } else {
                    1.0
                };
                let base_speed = if player.sprint && !player.crouch && !player.prone && !player.aiming
                {
                    PLAYER_SPRINT_SPEED
                } else {
                    PLAYER_MOVE_SPEED
                };
                let swimming = self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH - 0.15;
                let speed = if swimming { if player.sprint { 3.5 } else { 2.4 } } else { base_speed * posture_mult };
                let jump = std::mem::take(&mut player.jump_pressed);
                step_player_kinematics(
                    &self.terrain,
                    &self.structures,
                    &self.nodes,
                    &mut player.pos,
                    player.wish_xz,
                    &mut player.velocity,
                    &mut player.grounded,
                    jump || (swimming && player.ascend_held),
                    player.descend,
                    speed,
                    dt,
                );
                player.anim_state = player.movement_animation(self.terrain.water_depth(player.pos));
            }
        }

        driving_ids
    }
}
