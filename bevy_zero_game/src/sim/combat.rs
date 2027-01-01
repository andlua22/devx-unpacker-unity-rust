//! Infantry combat: shots, ammo and reload, melee, and the server's verdict on every hit.

use bevy::prelude::*;

use crate::combat_consts::{HitZone, melee_zone_factor};
use crate::gun_stats::{GunStats, scaled_damage};
use crate::net::protocol::{
    MELEE_HELD_TOOL, NetEffectBroadcast, NetSoundBroadcast, OP_HIT_ENEMY, PLAYER_ANIM_RELOAD,
    PLAYER_ANIM_SWIM_IDLE, PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM, TICK_HZ,
};
use crate::net::transport::{ServerPlayer, ServerShot, ServerWorld};
use crate::sim::gathering::{NODE_HIT_SLACK_M, NodeHit};
use crate::sim::swing::min_ticks;
use crate::survival::GATHER_TOOL_IDS;
use crate::world_physics::ResourceNodeKind;
use crate::sim::{
    BLAST_EDGE_LOSS, DamageKind, DamageSource, HIT_RADIUS_M, MAX_PENDING_SHOTS,
    SHOT_HIT_WINDOW_TICKS, VEHICLE_HIT_FACTOR, WOOD_ITEM_ID,
};
use crate::world_physics::{LootDropKind, PlayerHitbox, WATER_SWIM_DEPTH};

/// [designed] The reach of a swing with the hammer or an axe, in metres.
const HAMMER_REACH_M: f32 = 2.35;

/// [designed] How far a swing goes from the hand, by the tool code of `OP_MELEE_SWING`: the bare
/// hand, the hammer, the knife and a held gathering tool, which reaches as far as the hammer.
pub(crate) fn swing_reach(tool: u8) -> f32 {
    match tool {
        1 | MELEE_HELD_TOOL => HAMMER_REACH_M,
        2 => 1.95,
        _ => 1.65,
    }
}
/// [designed] How far above the shooter's hand a second path of a shot is tried.
const MUZZLE_LIFT_M: f32 = 0.15;

impl ServerWorld {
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
            || player.using.is_some()
            || player.roll.rolling()
            || !player.has_gun
            || i32::from(player.held_item_id) != gun_id
            || player.reloading
        {
            return false;
        }
        if let Some((last_gun, last_tick)) = player.last_fire
            && last_gun == gun_id
        {
            let elapsed = tick.wrapping_sub(last_tick) as f32 / TICK_HZ as f32;
            let required = stats.fire_interval.min(stats.auto_fire_interval).max(0.0);
            if elapsed + (1.0 / TICK_HZ as f32) < required {
                return false;
            }
        }

        let ammo = stats.shot_ammo(|item_id| player.inventory.amount(item_id));
        let reserve = ammo.held.clamp(0, i32::from(u16::MAX)) as u16;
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
        if !player.spend(&[(ammo.item_id, 1)]) {
            return false;
        }
        player
            .gun_magazines
            .insert(gun_id, current_magazine.saturating_sub(1));
        player.last_fire = Some((gun_id, tick));
        player
            .shots
            .retain(|shot| tick.wrapping_sub(shot.tick) <= SHOT_HIT_WINDOW_TICKS);
        while player.shots.len() >= MAX_PENDING_SHOTS {
            player.shots.pop_front();
        }
        player.shots.push_back(ServerShot {
            gun_id,
            ammo_id: ammo.ammo_id,
            tick,
            origin: crate::world_physics::hand_origin(player.pos, player.prone, player.crouch),
            hits: if stats.is_explosive { 1 } else { u16::from(stats.pellets.max(1)) },
            blast: stats.is_explosive,
            gathered: false,
        });
        let cost = [self.combat_consts.shoot_consume_hunger, self.combat_consts.shoot_consume_thirsty];
        self.spend_needs(pid, cost);
        true
    }

    fn has_direct_shot(&self, pid: u16) -> bool {
        self.players.get(&pid).is_some_and(|player| {
            player.shots.iter().any(|shot| {
                !shot.blast && self.tick.wrapping_sub(shot.tick) <= SHOT_HIT_WINDOW_TICKS
            })
        })
    }

    /// The oldest shot of `pid` that a hit at `point` may use: live, of the asked
    /// kind, in range and with a clear path.
    fn shot_for_hit(&self, pid: u16, point: Vec3, blast: bool) -> Option<(usize, ServerShot)> {
        self.shot_reaching(pid, point, |shot| shot.blast == blast)
    }

    /// The oldest live shot of `pid` that `wanted` accepts and that reaches `point`.
    fn shot_reaching(
        &self,
        pid: u16,
        point: Vec3,
        wanted: impl Fn(&ServerShot) -> bool,
    ) -> Option<(usize, ServerShot)> {
        if !point.is_finite() {
            return None;
        }
        self.players.get(&pid)?.shots.iter().copied().enumerate().find(|(_, shot)| {
            wanted(shot)
                && self.tick.wrapping_sub(shot.tick) <= SHOT_HIT_WINDOW_TICKS
                && self.gun_stats.get(shot.gun_id).is_some_and(|stats| {
                    shot.origin.distance(point) <= stats.range_m.max(1.0) * 1.15 + 4.0
                        && !self.shot_is_blocked(shot.origin, point, stats)
                })
        })
    }

    /// Uses one hit of a queued shot of `pid` that reaches `point` to gather.
    /// [designed] The pellets of one shot gather once.
    pub(crate) fn take_gathering_shot(&mut self, pid: u16, point: Vec3) -> bool {
        let Some((index, _)) = self.shot_reaching(pid, point, |shot| !shot.blast && !shot.gathered) else {
            return false;
        };
        if let Some(shot) = self.players.get_mut(&pid).and_then(|player| player.shots.get_mut(index)) {
            shot.gathered = true;
        }
        self.spend_hit(pid, index);
        true
    }

    /// Uses one hit of a queued shot of `pid` that reaches `point`, if there is one.
    pub(crate) fn take_direct_hit(&mut self, pid: u16, point: Vec3) -> bool {
        let Some((index, _)) = self.shot_for_hit(pid, point, false) else {
            return false;
        };
        self.spend_hit(pid, index);
        true
    }

    fn spend_hit(&mut self, pid: u16, index: usize) {
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        if let Some(shot) = player.shots.get_mut(index) {
            shot.hits = shot.hits.saturating_sub(1);
            if shot.hits == 0 {
                player.shots.remove(index);
            }
        }
    }

    /// [designed] Whether terrain or a structure is in the way of a shot from
    /// `from` to `to`. The client's projectile leaves the muzzle, a little above the
    /// hand that `from` is, so a path that is clear from either counts.
    fn shot_is_blocked(&self, from: Vec3, to: Vec3, stats: &GunStats) -> bool {
        self.arc_is_blocked(from, to, stats) && self.arc_is_blocked(from + Vec3::Y * MUZZLE_LIFT_M, to, stats)
    }

    /// Whether the arc of a projectile from `from` to `to` meets terrain or a structure.
    fn arc_is_blocked(&self, from: Vec3, to: Vec3, stats: &GunStats) -> bool {
        let gravity = stats.drop_acceleration();
        let flight = from.distance(to) / stats.bullet_speed.max(1.0);
        // The point lies on what was struck, which must not count as being in the way. A
        // rocket meets the ground at a shallow angle, so its end is raised off it.
        let (to, slack) = if stats.is_explosive { (to + Vec3::Y * 0.25, 0.3) } else { (to, 0.1) };
        let steps = if gravity > 0.0 { 4 } else { 1 };
        let at = |step: u32| {
            let share = step as f32 / steps as f32;
            from.lerp(to, share) + Vec3::Y * (0.5 * gravity * flight * flight * share * (1.0 - share))
        };
        (0..steps).any(|step| {
            self.is_blocked(at(step), at(step + 1), if step + 1 == steps { slack } else { 0.0 })
        })
    }

    /// Whether the segment meets terrain or a structure more than `slack` short of its end.
    pub(crate) fn is_blocked(&self, from: Vec3, to: Vec3, slack: f32) -> bool {
        let reach = from.distance(to) - slack;
        let Ok(direction) = Dir3::new(to - from) else {
            return false;
        };
        reach > 0.0
            && crate::world_physics::raycast_world(
                &self.terrain,
                &self.structures,
                &[],
                &[],
                &[],
                Ray3d::new(from, direction),
                reach,
                None,
            )
            .is_some()
    }

    /// The damage of one direct hit of `shot`, times `factor`.
    fn hit_damage(&self, shot: &ServerShot, factor: f32) -> u16 {
        self.gun_stats.get(shot.gun_id).map_or(0, |stats| {
            let role = self.gun_stats.role_factor(shot.ammo_id).unwrap_or(stats.role_damage_factor);
            scaled_damage(stats.base_damage, role, factor)
        })
    }

    fn gun_source(attacker: u16, shot: &ServerShot, body_part: Option<HitZone>) -> DamageSource {
        DamageSource {
            weapon: shot.gun_id,
            ammo: shot.ammo_id,
            body_part,
            ..DamageSource::new(DamageKind::Gun, attacker)
        }
    }

    /// The hitbox of a player who can be hit; a driver inside a closed hull has none.
    fn player_hitbox(&self, peer: &ServerPlayer) -> Option<PlayerHitbox> {
        let vehicle = self.vehicles.iter().find(|vehicle| vehicle.driver_id == peer.player_id);
        if let Some(vehicle) = vehicle {
            return vehicle
                .kind
                .exposes_driver_visual()
                .then(|| PlayerHitbox::new_seated(peer.player_id, peer.pos, peer.yaw));
        }
        Some(PlayerHitbox::new(
            peer.player_id,
            peer.pos,
            peer.yaw,
            peer.prone,
            peer.crouch,
            matches!(
                peer.anim_state,
                PLAYER_ANIM_SWIM_IDLE | PLAYER_ANIM_SWIM_MOVE | PLAYER_ANIM_UNDERWATER_SWIM
            ),
        ))
    }

    /// Where the player or sleeper `id` is, and his hitbox if he can be hit.
    fn hit_target(&self, id: u16) -> Option<(Vec3, Option<PlayerHitbox>)> {
        match self.players.get(&id) {
            Some(player) => (player.hp > 0).then(|| (player.pos, self.player_hitbox(player))),
            None => self.body_hitboxes().find(|hitbox| hitbox.id == id).map(|hitbox| (self.bodies[&id].pos, Some(hitbox))),
        }
    }

    /// The server's own path of a swing: it damages what the ray meets and never
    /// goes through the shot operations.
    pub(crate) fn resolve_melee(&mut self, pid: u16, tool: u8, direction: Vec3) {
        let Some(player) = self.players.get_mut(&pid) else { return; };
        let Some(aim) = Dir3::new(direction).ok() else { return; };
        // [designed] In deep water only the bare hand works, and only on coral.
        let swimming = self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH;
        if player.hp == 0 || player.using.is_some() || player.roll.rolling() || swimming && tool != 0
            || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid) { return; }
        let held = i32::from(player.held_item_id);
        // No punch from a hand that holds a close weapon; in the water only the hand works.
        let armed = !swimming
            && (matches!(held, 51011 | 51015) || GATHER_TOOL_IDS.contains(&held))
            && player.inventory.amount(held) > 0;
        let (reach, damage, weapon, node_hit) = match tool {
            0 if !armed => (swing_reach(tool), 12, 0, NodeHit::Hand),
            1 if player.inventory.amount(51011) > 0 => {
                (swing_reach(tool), self.hand_tools.axe_damage, 51011, NodeHit::Hammer)
            }
            2 if player.inventory.amount(51015) > 0 => (swing_reach(tool), self.hand_tools.knife_damage, 51015, NodeHit::Knife),
            // The tool is the one the server knows to be in the player's hand.
            MELEE_HELD_TOOL if GATHER_TOOL_IDS.contains(&held) && player.inventory.amount(held) > 0 => {
                let Some(row) = self.tables.close_weapons.iter().find(|row| row.id == held) else {
                    return;
                };
                let damage = u16::try_from(row.base_damage).unwrap_or(0);
                (swing_reach(tool), damage, held, NodeHit::Tool(held))
            }
            _ => return,
        };
        // No sooner than the clip of the latest blow lets another weapon in, nor than this
        // weapon's own clip lets it strike again, whatever was swung in between.
        let now = self.tick;
        let resting = |&(item, tick): &(i32, u32), next: i32| now.wrapping_sub(tick) < min_ticks(item, next);
        if player.swings.last().is_some_and(|latest| resting(latest, weapon))
            || player.swings.iter().any(|blow| blow.0 == weapon && resting(blow, weapon))
        {
            return;
        }
        player.swings.retain(|&(item, _)| item != weapon);
        player.swings.push((weapon, now));
        let damage = player.roll.swing(damage);
        let origin = crate::world_physics::hand_origin(player.pos, player.prone, player.crouch);
        let peers: Vec<_> = self
            .players
            .values()
            .filter(|peer| peer.hp > 0)
            .filter_map(|peer| self.player_hitbox(peer))
            .chain(self.body_hitboxes())
            .collect();
        let ray = Ray3d::new(origin, aim);
        let world_hit = crate::world_physics::raycast_world(
            &self.terrain,
            &self.structures,
            self.nodes.along(ray, reach),
            &self.enemies,
            &peers,
            ray,
            reach,
            Some(pid),
        );
        let veh_hit = crate::world_physics::raycast_vehicles(ray, reach, &self.vehicles);
        let hit = crate::world_physics::resolve_world_or_vehicle_hit(world_hit, veh_hit, &self.vehicles);
        // A plant in front of whatever else the swing would meet takes it.
        if !swimming
            && let Some((plant, distance, point)) = self.plant_on_ray(ray, reach)
            && hit.as_ref().is_none_or(|hit| distance <= origin.distance(hit.point))
        {
            self.cut_plant(pid, plant);
            // Wood chips, as off a wild plant.
            self.pending_effects.push(NetEffectBroadcast { effect_id: 14, pos: point.to_array(), yaw: 0.0, target_player_id: 0 });
            return;
        }
        let Some(hit) = hit else {
            return;
        };
        use crate::world_physics::WorldHitTarget;
        if swimming && !matches!(hit.target, WorldHitTarget::ResourceNode(id)
            if self.nodes.iter().any(|node| node.id == id && node.kind == ResourceNodeKind::Coral))
        {
            return;
        }
        let source = DamageSource { weapon, ..DamageSource::new(DamageKind::Melee, pid) };
        // Blood only off a body; anything else shows what it is made of.
        let mut effect_id = 4;
        match hit.target {
            WorldHitTarget::ResourceNode(id) => {
                effect_id = self.nodes.iter().find(|node| node.id == id).map_or(6, |node| node.kind.hit_effect());
                self.hit_node(pid, id, node_hit);
            }
            WorldHitTarget::Enemy(id) => self.hit_enemy(source, id, damage),
            WorldHitTarget::Vehicle(id) => {
                effect_id = 6;
                self.damage_vehicle(source, id, damage);
            }
            WorldHitTarget::Player(id) if self.battle_rules.pvp_enabled => {
                let Some(victim) = peers.iter().find(|peer| peer.id == id) else { return; };
                let zone = HitZone::from_body_fraction(victim.body_fraction(hit.point));
                let source = DamageSource { body_part: Some(zone), ..source };
                self.damage_player(source, id, scaled_damage(damage, 1.0, melee_zone_factor(zone)));
            }
            _ => return,
        }
        self.pending_effects.push(NetEffectBroadcast { effect_id, pos: hit.point.to_array(), yaw: 0.0, target_player_id: 0 });
    }

    pub(crate) fn step_reload(&mut self, dt: f32) {
        for player in self.players.values_mut() {
            if player.reload_timer > 0.0 {
                player.reload_timer = (player.reload_timer - dt).max(0.0);
                if player.reload_timer <= 0.0 {
                    player.reloading = false;
                    let gun_id = i32::from(player.held_item_id);
                    if let Some(stats) = self.gun_stats.get(gun_id) {
                        let reserve = stats
                            .shot_ammo(|item_id| player.inventory.amount(item_id))
                            .held
                            .clamp(0, i32::from(u16::MAX)) as u16;
                        player
                            .gun_magazines
                            .insert(gun_id, stats.mag_capacity.min(reserve));
                    }
                }
            }
        }
    }

    /// The body zone of the hit comes from where `pos` lies on the target, never from the client.
    pub(crate) fn op_hit_player(&mut self, pid: u16, target_id: u32, pos: [f32; 3]) {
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
        if !self.has_direct_shot(pid) {
            let gun_id = self
                .players
                .get(&pid)
                .map_or(0, |player| i32::from(player.held_item_id));
            if !self.begin_authoritative_shot(pid, gun_id) {
                return;
            }
        }
        let point = Vec3::from_array(pos);
        let near = self.hit_target(victim_id).is_some_and(|(at, _)| at.distance(point) <= HIT_RADIUS_M);
        if victim_id == pid || !near {
            return;
        }
        let Some((index, shot)) = self.shot_for_hit(pid, point, false) else {
            return;
        };
        let Some(hitbox) = self.hit_target(victim_id).and_then(|(_, hitbox)| hitbox) else {
            return;
        };
        let zone = HitZone::from_body_fraction(hitbox.body_fraction(point));
        let dmg = self.hit_damage(&shot, self.combat_consts.zone_damage_factor(zone));
        self.spend_hit(pid, index);
        self.damage_player(Self::gun_source(pid, &shot, Some(zone)), victim_id, dmg);
    }

    /// Takes `dmg` from a player; a kill leaves the bag behind.
    pub(crate) fn damage_player(&mut self, source: DamageSource, victim_id: u16, dmg: u16) {
        let Some(victim) = self.players.get_mut(&victim_id) else {
            self.damage_body(source, victim_id, dmg);
            return;
        };
        if victim.is_dead() {
            return;
        }
        // [designed] These kill outright, a downed one too.
        let outright = matches!(source.kind, DamageKind::Fall | DamageKind::Drown | DamageKind::Needs | DamageKind::Wreck);
        let downed = victim.downed.is_some();
        victim.hp = if downed && outright { 0 } else { victim.hp.saturating_sub(dmg) };
        if victim.hp == 0 {
            if !outright && !downed && self.can_be_saved(victim_id) {
                self.go_down(source, victim_id);
            } else {
                self.kill_player(source, victim_id);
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

    /// Whether the monster or vehicle that `op` names lives and `point` is on
    /// it or beside it, for the gun of a driver as for any other.
    pub(crate) fn hit_is_on_target(&self, op: u8, target_id: u16, point: Vec3) -> bool {
        let nearest = if op == OP_HIT_ENEMY {
            self.enemies.iter().find(|enemy| enemy.id == target_id && enemy.hp > 0).map(|enemy| enemy.closest_point(point))
        } else {
            self.vehicles.iter().find(|vehicle| vehicle.id == target_id && vehicle.hp > 0).map(|vehicle| vehicle.closest_point(point))
        };
        nearest.is_some_and(|nearest| nearest.distance(point) <= HIT_RADIUS_M)
    }

    /// A monster hit: a vehicle gun's damage, or else that of a queued shot.
    pub(crate) fn op_hit_enemy(&mut self, pid: u16, target_id: u32, pos: [f32; 3], vehicle_damage: Option<u16>) {
        let enemy_id = target_id as u16;
        if let Some(dmg) = vehicle_damage {
            self.hit_enemy(DamageSource::new(DamageKind::VehicleWeapon, pid), enemy_id, dmg);
            return;
        }
        let point = Vec3::from_array(pos);
        let Some((index, shot)) = self.shot_for_hit(pid, point, false) else {
            return;
        };
        let Some(fraction) = self.enemies.iter().find(|enemy| enemy.id == enemy_id).map(|enemy| enemy.body_fraction(point)) else {
            return;
        };
        let zone = HitZone::from_body_fraction(fraction);
        let dmg = self.hit_damage(&shot, self.combat_consts.zone_damage_factor(zone));
        self.spend_hit(pid, index);
        self.hit_enemy(Self::gun_source(pid, &shot, Some(zone)), enemy_id, dmg);
    }

    /// A vehicle hit: a vehicle gun's damage, or else that of a queued shot.
    pub(crate) fn op_hit_vehicle(&mut self, pid: u16, target_id: u32, pos: [f32; 3], vehicle_damage: Option<u16>) {
        let veh_id = target_id as u16;
        if let Some(dmg) = vehicle_damage {
            self.damage_vehicle(DamageSource::new(DamageKind::VehicleWeapon, pid), veh_id, dmg);
            return;
        }
        let point = Vec3::from_array(pos);
        let Some((index, shot)) = self.shot_for_hit(pid, point, false) else {
            return;
        };
        let dmg = self.gun_stats.get(shot.gun_id).map_or(0, |stats| {
            scaled_damage(stats.base_damage, 1.0, VEHICLE_HIT_FACTOR)
        });
        self.spend_hit(pid, index);
        self.damage_vehicle(Self::gun_source(pid, &shot, None), veh_id, dmg);
    }

    /// The explosion of a rocket of `pid` at `pos`: it hurts monsters, vehicles and
    /// players in its `ThrowCfg` radius that it can see, the shooter too.
    pub(crate) fn op_detonate(&mut self, pid: u16, pos: [f32; 3]) {
        let point = Vec3::from_array(pos);
        let Some((index, shot)) = self.shot_for_hit(pid, point, true) else {
            return;
        };
        if let Some(player) = self.players.get_mut(&pid) {
            player.shots.remove(index);
        }
        let Some((damage, radius)) = self.gun_stats.blast(shot.ammo_id) else {
            return;
        };
        // Off the surface it went off on, towards the shooter.
        let origin = point + (shot.origin - point).normalize_or(Vec3::Y) * 0.2 + Vec3::Y * 0.1;
        // [designed] The share of the damage for a target whose nearest point is
        // `nearest` and whose middle is `middle`.
        let share = |nearest: Vec3, middle: Vec3| {
            let distance = nearest.distance(point);
            (distance <= radius && !self.is_blocked(origin, middle, 0.0))
                .then(|| 1.0 - BLAST_EDGE_LOSS * distance / radius)
        };
        let pvp = self.battle_rules.pvp_enabled;
        let players: Vec<(u16, f32)> = self
            .players
            .values()
            .filter(|peer| peer.hp > 0 && (pvp || peer.player_id == pid))
            .filter_map(|peer| self.player_hitbox(peer))
            .chain(self.body_hitboxes().filter(|_| pvp))
            .filter_map(|hitbox| {
                Some((hitbox.id, share(hitbox.closest_point(point), hitbox.center())?))
            })
            .collect();
        let vehicles: Vec<(u16, f32)> = self
            .vehicles
            .iter()
            .filter(|vehicle| vehicle.hp > 0)
            .filter_map(|vehicle| Some((vehicle.id, share(vehicle.closest_point(point), vehicle.center())?)))
            .collect();
        let enemies: Vec<(u16, f32)> = self
            .enemies
            .iter()
            .filter(|enemy| enemy.hp > 0)
            .filter_map(|enemy| Some((enemy.id, share(enemy.closest_point(point), enemy.center())?)))
            .collect();
        let plants: Vec<u32> = self
            .plants
            .iter()
            .filter(|plant| share(plant.pos, plant.pos + Vec3::Y * 0.4).is_some())
            .map(|plant| plant.id)
            .collect();

        let source = DamageSource { kind: DamageKind::Blast, ..Self::gun_source(pid, &shot, None) };
        let role = self.gun_stats.role_factor(shot.ammo_id).unwrap_or(1.0);
        // Players first: a driver the blast kills is out of the seat before the wreck.
        for (id, share) in players {
            self.damage_player(source, id, scaled_damage(damage, role, share));
        }
        for (id, share) in vehicles {
            self.damage_vehicle(source, id, scaled_damage(damage, 1.0, share));
        }
        for (id, share) in enemies {
            self.hit_enemy(source, id, scaled_damage(damage, 1.0, share));
        }
        self.burn_plants(pid, &plants);
        // [designed] A rocket gathers the node it goes off on.
        let struck = self
            .nodes
            .iter()
            .filter(|node| node.hp > 0)
            .map(|node| (node.closest_point(point).distance(point), node.id))
            .filter(|(distance, _)| *distance <= NODE_HIT_SLACK_M)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, id)) = struck {
            self.hit_node(pid, id, NodeHit::Rocket);
        }
    }

    /// Damages a monster and pays the attacker for a kill.
    fn hit_enemy(&mut self, source: DamageSource, enemy_id: u16, dmg: u16) {
        let pid = source.attacker;
        if let Some((killed_kind, drop_pos)) = self.damage_enemy(source, enemy_id, dmg) {
            if let Some(attacker) = self.players.get_mut(&pid) {
                let mult = if killed_kind.is_world_boss() { 4 } else { 1 };
                attacker.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, 15 * mult)]);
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
