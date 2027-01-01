//! The dead: what holds one dead, and how he comes back.

use bevy::prelude::*;

use crate::net::protocol::PLAYER_ANIM_DEAD;
use crate::net::transport::{ServerPlayer, ServerWorld};
use crate::sim::{roll, spawn_ring_pos};
use crate::world_physics::map_world_spec;

/// `ConstsBs.AUTO_REBIRTH_TIME`; that the server picks a random place when it runs out is
/// [designed].
pub(crate) const AUTO_REBIRTH_SECS: f32 = 60.0;
/// [designed] What a random place is chosen by: how many places are tried, how far a monster's
/// notice ends before it, and how far it is from any building.
const RANDOM_TRIES: u32 = 1000;
const MONSTER_MARGIN: f32 = 10.0;
const BUILDING_MARGIN: f32 = 8.0;

impl ServerPlayer {
    pub(crate) fn is_dead(&self) -> bool {
        self.kept.death.is_some()
    }

    /// Lays a dead player down: he does nothing until he comes back.
    pub(crate) fn lie_dead(&mut self) {
        self.hp = 0;
        self.anim_state = PLAYER_ANIM_DEAD;
        self.wish_xz = Vec2::ZERO;
        (self.attacking, self.aiming, self.sprint, self.crouch, self.prone) = (false, false, false, false, false);
        (self.ascend_held, self.descend, self.jump_pressed, self.has_gun) = (false, false, false, false);
        (self.reloading, self.reload_timer, self.held_item_id) = (false, 0.0, 0);
        (self.using, self.downed, self.fall) = (None, None, None);
        self.roll = roll::Roll::default();
    }
}

impl ServerWorld {
    /// A dead player asks to come back: at a random place when `target` is 0.
    pub(crate) fn op_rebirth(&mut self, pid: u16, target: u32) {
        if !self.players.get(&pid).is_some_and(ServerPlayer::is_dead) || target != 0 {
            return;
        }
        let pos = self.random_rebirth_pos(pid);
        self.rise(pid, pos);
    }

    /// Ends the death of `pid`: he stands at `pos` with full health.
    fn rise(&mut self, pid: u16, pos: Vec3) {
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        player.kept.death = None;
        let max_hp = player.max_hp;
        self.revive_at(pid, pos, max_hp, true);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// One who joins, or is taken to another map, with a death still on him: on the map he
    /// died on he lies where he did, and on another he is alive again [designed].
    pub(crate) fn settle_death(&mut self, pid: u16) {
        let map_id = self.terrain.map_id;
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        let Some(death) = &player.kept.death else {
            return;
        };
        if death.map_id != map_id {
            let pos = spawn_ring_pos(&self.terrain, pid);
            self.rise(pid, pos);
            return;
        }
        player.pos = Vec3::new(death.x, death.y, death.z);
        player.velocity = Vec3::ZERO;
        player.lie_dead();
        self.tell_death(pid);
    }

    /// The clocks of the dead. Each is told anew every second, as a datagram may be lost.
    pub(crate) fn step_dead(&mut self, dt: f32) {
        let mut over = Vec::new();
        let mut told = Vec::new();
        for (&pid, player) in &mut self.players {
            let Some(death) = &mut player.kept.death else {
                continue;
            };
            death.secs_left -= dt;
            // Half a tick of slack, so that sums of `dt` end on their tick.
            if death.secs_left <= dt * 0.5 {
                over.push(pid);
            } else if self.tick.is_multiple_of(30) {
                told.push(pid);
            }
        }
        for pid in told {
            self.tell_death(pid);
        }
        for pid in over {
            self.op_rebirth(pid, 0);
        }
    }

    /// [designed] A random place on dry, open land of the map, away from monsters and
    /// buildings; on the ring round the map's spawn if none is found.
    pub(crate) fn random_rebirth_pos(&mut self, pid: u16) -> Vec3 {
        let spec = map_world_spec(self.terrain.map_id);
        for _ in 0..RANDOM_TRIES {
            let offset = Vec2::new(self.loot_rng.unit(), self.loot_rng.unit()) * 2.0 - Vec2::ONE;
            if let Some(pos) = self.dry_open_land(spec.map_center_xz + offset * spec.map_half_extent) {
                return pos;
            }
        }
        spawn_ring_pos(&self.terrain, pid)
    }

    pub(crate) fn dry_open_land(&self, at: Vec2) -> Option<Vec3> {
        let (y, normal) = self.terrain.sample_height_and_normal(at.x, at.y)?;
        let pos = Vec3::new(at.x, y, at.y);
        let dry = y > self.terrain.sea_level_y + 0.5 && y > self.terrain.water_surface_y(at) + 0.5;
        let open = dry
            && normal.y >= 0.85
            // Room round him, so that he does not stand up in a cleft between rocks.
            && !self.terrain.static_circle_blocked(at, 2.5, y + 0.2, y + 3.0)
            && self.structures.iter().all(|part| part.pos.xz().distance(at) > BUILDING_MARGIN)
            && self.enemies.iter().filter(|enemy| enemy.hp > 0).all(|enemy| {
                let notices = self.monster_specs.spec(enemy.cfg).map_or(0.0, |spec| spec.defence_range);
                enemy.pos.xz().distance(at) > notices + MONSTER_MARGIN
            });
        open.then_some(pos)
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;
    use crate::net::protocol::{BTN_JUMP, BTN_SPRINT, OP_MELEE_SWING, OP_REBIRTH, PacketKind};
    use crate::sim::loot::LootRng;
    use crate::sim::{DamageKind, DamageSource, MAX_RESPAWN_RADIUS};

    const DT: f32 = 1.0 / 30.0;

    fn join(world: &mut ServerWorld, port: u16) -> (SocketAddr, u16) {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let pid = world.accept_or_reject_client(address, format!("Player_{port}")).unwrap();
        (address, pid)
    }

    fn world() -> (ServerWorld, SocketAddr, u16) {
        let mut world = ServerWorld::new("Rebirth test");
        world.enemies.clear();
        world.loot_rng = LootRng::new(7);
        let (address, pid) = join(&mut world, 31090);
        (world, address, pid)
    }

    fn kill(world: &mut ServerWorld, pid: u16) {
        world.damage_player(DamageSource::new(DamageKind::Fall, pid), pid, 10_000);
    }

    #[test]
    fn a_dead_player_takes_no_input() {
        let (mut world, address, pid) = world();
        kill(&mut world, pid);
        let at = world.players[&pid].pos;
        world.apply_input(&address, [1.0, 1.0], 1.0, BTN_SPRINT | BTN_JUMP, 52001);
        world.apply_world_op(&address, OP_MELEE_SWING, 0, 0, 0, [0.0, 0.0, 1.0]);
        for _ in 0..30 {
            world.step_sim(DT);
        }
        let player = &world.players[&pid];
        assert_eq!((player.hp, player.pos, player.held_item_id, player.wish_xz), (0, at, 0, Vec2::ZERO));
        // Nor does anything hurt him again.
        let boxes = world.loot_drops.len();
        kill(&mut world, pid);
        assert_eq!((world.loot_drops.len(), world.pending_kills.len()), (boxes, 1));
    }

    #[test]
    fn a_dead_player_rejoins_dead() {
        let (mut world, address, pid) = world();
        kill(&mut world, pid);
        let at = world.players[&pid].pos;
        for _ in 0..90 {
            world.step_sim(DT);
        }
        world.remove_addr(&address);
        assert!(world.bodies.is_empty(), "the dead leave no sleeper");
        world.pending_deaths.clear();
        let (_, back) = join(&mut world, 31090);
        let player = &world.players[&back];
        assert_eq!((player.is_dead(), player.hp, player.pos), (true, 0, at));
        let left = player.kept.death.as_ref().unwrap().secs_left;
        assert!((left - 57.0).abs() < 0.1, "{left} s left");
        assert!(world.pending_deaths.iter().any(|(to, info)| *to == back && !info.lost.is_empty()));
    }

    #[test]
    fn a_dead_player_of_another_map_is_alive_again() {
        let (mut world, _, pid) = world();
        kill(&mut world, pid);
        world.players.get_mut(&pid).unwrap().kept.death.as_mut().unwrap().map_id += 1;
        world.settle_death(pid);
        let player = &world.players[&pid];
        assert_eq!((player.is_dead(), player.hp), (false, player.max_hp));
    }

    #[test]
    fn random_respawns_are_on_land_and_apart() {
        let (mut world, address, pid) = world();
        let spec = map_world_spec(world.terrain.map_id);
        let mut places: Vec<Vec3> = Vec::new();
        for _ in 0..12 {
            kill(&mut world, pid);
            world.apply_world_op(&address, OP_REBIRTH, 0, 0, 0, [0.0; 3]);
            let player = &world.players[&pid];
            assert_eq!((player.is_dead(), player.hp), (false, player.max_hp));
            let pos = player.pos;
            let ground = world.terrain.ground_y(pos.x, pos.z);
            assert!((pos.y - ground).abs() < 0.01 && pos.y > world.terrain.sea_level_y, "{pos:?}");
            assert!(pos.y > world.terrain.water_surface_y(pos.xz()), "under water at {pos:?}");
            let off = (pos.xz() - spec.map_center_xz).abs();
            assert!(off.max_element() <= spec.map_half_extent, "{pos:?} is off the map");
            assert!(places.iter().all(|other| other.distance(pos) > 20.0), "{pos:?} again: {places:?}");
            places.push(pos);
        }
    }

    #[test]
    fn the_server_brings_the_dead_back_after_60_s() {
        let (mut world, _, pid) = world();
        kill(&mut world, pid);
        for _ in 0..(59.9 / DT) as u32 {
            world.step_dead(DT);
        }
        assert!(world.players[&pid].is_dead());
        for _ in 0..6 {
            world.step_dead(DT);
        }
        assert!(!world.players[&pid].is_dead());
    }

    #[test]
    fn a_dead_player_is_told_again_every_second_and_how_long_is_left() {
        let (mut world, address, pid) = world();
        kill(&mut world, pid);
        let (mut told, mut left) = (0, 0);
        for _ in 0..90 {
            for (to, packet) in world.step_and_build_snapshots(DT) {
                match packet {
                    PacketKind::DeathInfo(_) if to == address => told += 1,
                    PacketKind::ProgressSync(progress) if to == address => left = progress.dead_left_ms,
                    _ => {}
                }
            }
        }
        assert!(told >= 3, "told {told} times in 3 s");
        assert_eq!(left, 58_000);
    }

    #[test]
    fn bots_still_respawn() {
        let (mut world, _, pid) = world();
        let bot = world.players.get_mut(&pid).unwrap();
        bot.is_bot = true;
        bot.max_hp = 130;
        kill(&mut world, pid);
        let bot = &world.players[&pid];
        assert_eq!((bot.is_dead(), bot.hp), (false, 130));
        let off = bot.pos.xz().distance(world.terrain.spawn_xz);
        assert!((off - MAX_RESPAWN_RADIUS).abs() < 0.01, "respawned {off} m out");
    }

    #[test]
    fn the_dead_make_nothing() {
        let (mut world, address, pid) = world();
        kill(&mut world, pid);
        let PacketKind::CraftResult { accepted, reason, .. } = world.apply_craft_request(&address, 1, 51011, 1, 0) else {
            panic!("a CraftResult");
        };
        assert_eq!((accepted, reason.as_str()), (false, "You are dead"));
    }
}
