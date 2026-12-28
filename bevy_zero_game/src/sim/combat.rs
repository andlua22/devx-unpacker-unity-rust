//! Infantry combat: shots, ammo and reload, melee, and hits on players and monsters.

use bevy::prelude::*;

use crate::combat_consts::{HIT_FLAG_SPLASH, HitZone, melee_zone_factor};
use crate::gun_stats::scaled_damage;
use crate::net::protocol::{
    NetEffectBroadcast, NetSoundBroadcast, PLAYER_ANIM_RELOAD, PLAYER_ANIM_SWIM_IDLE,
    PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM, TICK_HZ,
};
use crate::net::transport::{ServerShot, ServerWorld};
use crate::sim::{
    EXPLOSIVE_PLAYER_RADIUS_M, IRON_ITEM_ID, PLAYER_HIT_RADIUS_M, RIFLE_AMMO_ITEM_ID,
    SHOT_HIT_WINDOW_TICKS, STONE_ITEM_ID, WOOD_ITEM_ID,
};
use crate::world_physics::{LootDropKind, WATER_SWIM_DEPTH};

impl ServerWorld {
    fn ammo_item_for_gun(gun_id: i32) -> i32 {
        if gun_id == crate::weapons::HARPOON_ID {
            53904
        } else {
            RIFLE_AMMO_ITEM_ID
        }
    }

    /// Validates one firearm discharge against `cfg.GunCfg` and consumes its authoritative ammo.
    fn begin_authoritative_shot(&mut self, pid: u16, gun_id: i32) -> bool {
        let Some(stats) = self.gun_stats.get(gun_id).cloned() else {
            return false;
        };
        let Some(shooter_pos) = self.players.get(&pid).map(|player| player.pos) else {
            return false;
        };
        if self.terrain.water_depth(shooter_pos) > WATER_SWIM_DEPTH && !stats.use_in_water {
            return false;
        }
        let tick = self.tick;
        let Some(player) = self.players.get_mut(&pid) else {
            return false;
        };
        if player.hp == 0
            || !player.has_gun
            || i32::from(player.held_item_id) != gun_id
            || player.reloading
        {
            return false;
        }
        if let Some(shot) = player.last_shot
            && shot.gun_id == gun_id
            && shot.tick == tick
            && player.pending_shot_hits > 0
        {
            return true;
        }
        if let Some(shot) = player.last_shot
            && shot.gun_id == gun_id
        {
            let elapsed = tick.wrapping_sub(shot.tick) as f32 / TICK_HZ as f32;
            let required = stats.fire_interval.min(stats.auto_fire_interval).max(0.0);
            if elapsed + (1.0 / TICK_HZ as f32) < required {
                return false;
            }
        }

        let ammo_item = Self::ammo_item_for_gun(gun_id);
        let reserve = player
            .inventory
            .amount(ammo_item)
            .clamp(0, i32::from(u16::MAX)) as u16;
        if reserve == 0 {
            return false;
        }
        let current_magazine = *player
            .gun_magazines
            .entry(gun_id)
            .or_insert(stats.mag_capacity.min(reserve));
        if current_magazine == 0 {
            return false;
        }
        if !player.spend(&[(ammo_item, 1)]) {
            return false;
        }
        player
            .gun_magazines
            .insert(gun_id, current_magazine.saturating_sub(1));
        player.last_shot = Some(ServerShot {
            gun_id,
            tick,
            origin: player.pos,
        });
        player.pending_shot_hits = if stats.is_explosive {
            16
        } else {
            u16::from(stats.pellets.max(1))
        };
        true
    }

    fn has_pending_shot(&self, pid: u16) -> bool {
        self.players.get(&pid).is_some_and(|player| {
            player.pending_shot_hits > 0
                && player.last_shot.is_some_and(|shot| {
                    self.tick.wrapping_sub(shot.tick) <= SHOT_HIT_WINDOW_TICKS
                })
        })
    }

    fn authoritative_player_hit_damage(
        &self,
        attacker_id: u16,
        victim_id: u16,
        param_a: u8,
        hit_point: [f32; 3],
    ) -> Option<u16> {
        if attacker_id == victim_id {
            return None;
        }
        let attacker = self.players.get(&attacker_id)?;
        if attacker.pending_shot_hits == 0 {
            return None;
        }
        let shot = attacker.last_shot?;
        if self.tick.wrapping_sub(shot.tick) > SHOT_HIT_WINDOW_TICKS {
            return None;
        }
        let stats = self.gun_stats.get(shot.gun_id)?;
        let victim = self.players.get(&victim_id)?;
        if victim.hp == 0 {
            return None;
        }
        let point = Vec3::from_array(hit_point);
        if !point.is_finite() {
            return None;
        }
        if shot.origin.distance(point) > stats.range_m.max(1.0) * 1.15 + 4.0 {
            return None;
        }
        if param_a & HIT_FLAG_SPLASH != 0 {
            let distance = victim.pos.distance(point);
            if distance > EXPLOSIVE_PLAYER_RADIUS_M {
                return None;
            }
            Some(stats.player_splash_damage(distance))
        } else {
            if victim.pos.distance(point) > PLAYER_HIT_RADIUS_M {
                return None;
            }
            Some(stats.damage_at_zone(&self.combat_consts, HitZone::from_wire(param_a)))
        }
    }

    /// The server's own path of a swing: it damages what the ray meets and never
    /// goes through the shot operations.
    pub(crate) fn resolve_melee(&mut self, pid: u16, tool: u8, direction: Vec3) {
        let Some(player) = self.players.get_mut(&pid) else { return; };
        let Some(aim) = Dir3::new(direction).ok() else { return; };
        if player.hp == 0 || self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH
            || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid)
            || player.last_swing_tick.is_some_and(|tick| self.tick.wrapping_sub(tick) < 11) { return; }
        let (reach, damage) = match tool {
            0 => (1.65, 12),
            1 if player.inventory.amount(51011) > 0 => (2.35, self.hand_tools.axe_damage),
            2 if player.inventory.amount(51015) > 0 => (1.95, self.hand_tools.knife_damage),
            _ => return,
        };
        player.last_swing_tick = Some(self.tick);
        let origin = crate::world_physics::hand_origin(player.pos, player.prone, player.crouch);
        let peers: Vec<_> = self
            .players
            .values()
            .filter(|peer| {
                peer.hp > 0
                    && !self.vehicles.iter().any(|vehicle| {
                        vehicle.driver_id == peer.player_id && !vehicle.kind.exposes_driver_visual()
                    })
            })
            .map(|peer| {
                if self
                    .vehicles
                    .iter()
                    .any(|vehicle| vehicle.driver_id == peer.player_id)
                {
                    crate::world_physics::PlayerHitbox::new_seated(peer.player_id, peer.pos, peer.yaw)
                } else {
                    crate::world_physics::PlayerHitbox::new(
                        peer.player_id,
                        peer.pos,
                        peer.yaw,
                        peer.prone,
                        peer.crouch,
                        matches!(
                            peer.anim_state,
                            PLAYER_ANIM_SWIM_IDLE
                                | PLAYER_ANIM_SWIM_MOVE
                                | PLAYER_ANIM_UNDERWATER_SWIM
                        ),
                    )
                }
            })
            .collect();
        let ray = Ray3d::new(origin, aim);
        let world_hit = crate::world_physics::raycast_world(
            &self.terrain,
            &self.structures,
            &self.nodes,
            &self.enemies,
            &peers,
            ray,
            reach,
            Some(pid),
        );
        let veh_hit = crate::world_physics::raycast_vehicles(ray, reach, &self.vehicles);
        let Some(hit) =
            crate::world_physics::resolve_world_or_vehicle_hit(world_hit, veh_hit, &self.vehicles)
        else {
            return;
        };
        use crate::world_physics::WorldHitTarget;
        match hit.target {
            WorldHitTarget::ResourceNode(id) => self.op_harvest_node(pid, u32::from(id), tool),
            WorldHitTarget::Enemy(id) => self.hit_enemy(pid, id, damage),
            WorldHitTarget::Vehicle(id) => self.damage_vehicle(pid, id, damage),
            WorldHitTarget::Player(id) if self.battle_rules.pvp_enabled => {
                let Some(victim) = peers.iter().find(|peer| peer.id == id) else { return; };
                let zone = HitZone::from_body_fraction(victim.body_fraction(hit.point));
                self.damage_player(pid, id, scaled_damage(damage, 1.0, melee_zone_factor(zone)));
            }
            _ => return,
        }
        self.pending_effects.push(NetEffectBroadcast { effect_id: 4, pos: hit.point.to_array(), yaw: 0.0, target_player_id: 0 });
    }

    pub(crate) fn step_reload(&mut self, dt: f32) {
        for player in self.players.values_mut() {
            if player.reload_timer > 0.0 {
                player.reload_timer = (player.reload_timer - dt).max(0.0);
                if player.reload_timer <= 0.0 {
                    player.reloading = false;
                    let gun_id = i32::from(player.held_item_id);
                    if let Some(stats) = self.gun_stats.get(gun_id) {
                        let reserve = player
                            .inventory
                            .amount(Self::ammo_item_for_gun(gun_id))
                            .clamp(0, i32::from(u16::MAX)) as u16;
                        player
                            .gun_magazines
                            .insert(gun_id, stats.mag_capacity.min(reserve));
                    }
                }
            }
        }
    }

    pub(crate) fn op_hit_player(&mut self, pid: u16, target_id: u32, param_a: u8, pos: [f32; 3]) {
        if !self.battle_rules.pvp_enabled {
            return;
        }
        let victim_id = target_id as u16;
        if self
            .vehicles
            .iter()
            .any(|v| v.driver_id == victim_id && !v.kind.exposes_driver_visual())
        {
            return;
        }
        if !self.has_pending_shot(pid) {
            let gun_id = self
                .players
                .get(&pid)
                .map_or(0, |player| i32::from(player.held_item_id));
            if !self.begin_authoritative_shot(pid, gun_id) {
                return;
            }
        }
        let Some(dmg) =
            self.authoritative_player_hit_damage(pid, victim_id, param_a, pos)
        else {
            return;
        };
        if let Some(attacker) = self.players.get_mut(&pid) {
            attacker.pending_shot_hits = attacker.pending_shot_hits.saturating_sub(1);
        }
        self.damage_player(pid, victim_id, dmg);
    }

    /// Takes `dmg` from a player on behalf of `pid`; a kill respawns the victim
    /// and pays the attacker.
    fn damage_player(&mut self, pid: u16, victim_id: u16, dmg: u16) {
        let Some(victim) = self.players.get_mut(&victim_id) else {
            return;
        };
        victim.hp = victim.hp.saturating_sub(dmg);
        if victim.hp == 0 {
            for v in &mut self.vehicles {
                if v.driver_id == victim_id {
                    v.driver_id = 0;
                }
            }
            let max_hp = victim.max_hp;
            self.respawn(victim_id, crate::sim::MAX_RESPAWN_RADIUS, max_hp, true, true);
            if let Some(attacker) = self.players.get_mut(&pid) {
                attacker.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 25)]);
                attacker.grant(&self.craft_catalog, &[(STONE_ITEM_ID, 15)]);
                attacker.grant(&self.craft_catalog, &[(RIFLE_AMMO_ITEM_ID, 10)]);
            }
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_spend_ammo(&mut self, pid: u16, target_id: u32) {
        if !self.begin_authoritative_shot(pid, target_id as i32) {
            return;
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_hit_enemy(&mut self, pid: u16, target_id: u32, param_b: u8, vehicle_damage: Option<u16>) {
        let enemy_id = target_id as u16;
        let dmg = vehicle_damage.unwrap_or_else(|| u16::from(param_b.clamp(5, 85)));
        self.hit_enemy(pid, enemy_id, dmg);
    }

    /// Damages a monster for `pid` and pays the kill.
    fn hit_enemy(&mut self, pid: u16, enemy_id: u16, dmg: u16) {
        if let Some((killed_kind, drop_pos)) = self.damage_enemy(enemy_id, dmg) {
            if let Some(attacker) = self.players.get_mut(&pid) {
                let mult = if killed_kind.is_world_boss() { 4 } else { 1 };
                attacker.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 15 * mult)]);
                attacker.grant(&self.craft_catalog, &[(IRON_ITEM_ID, 8 * mult)]);
            }
            let exp_gain = if killed_kind.is_world_boss() { 500 } else { 150 };
            self.grant_battle_exp(pid, exp_gain);
            self.pending_effects.push(NetEffectBroadcast {
                effect_id: if killed_kind.is_world_boss() { 39 } else { 4 },
                pos: [drop_pos.x, drop_pos.y + 0.5, drop_pos.z],
                yaw: 0.0,
                target_player_id: pid,
            });
            if killed_kind.is_world_boss() {
                self.pending_sounds.push(NetSoundBroadcast {
                    sound_id: 274,
                    pos: [drop_pos.x, drop_pos.y, drop_pos.z],
                    target_player_id: pid,
                    stop: false,
                });
            }
            let drop_kind = if killed_kind.is_world_boss() {
                LootDropKind::SeniorCrate
            } else {
                LootDropKind::DropSack
            };
            self.spawn_loot_drop(drop_kind, drop_pos);
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_reload_weapon(&mut self, pid: u16) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let reload_secs = self
            .gun_stats
            .get(i32::from(p.held_item_id))
            .map_or(1.6, |stats| stats.reload_secs);
        p.reloading = true;
        p.reload_timer = reload_secs;
        p.anim_state = PLAYER_ANIM_RELOAD;
        self.world_rev = self.world_rev.wrapping_add(1);
    }
}
