//! Downed and rescue. The original puts a player in `DownWaitSaveState`, offers him the
//! pacemaker, the self-rescue defibrillator and giving up, and lets another stand him up in a
//! rescue that moving or another action breaks off [observed `SavePeopleState`,
//! `BattleSaveSelfPanel`]. How long he lasts and with how much health is [designed].

use bevy::math::{Vec2, Vec3, Vec3Swizzles};

use crate::net::protocol::{NOTICE_NO_DEFIBRILLATOR, NOTICE_NO_PACEMAKER, NOTICE_SELF_RESCUING};
use crate::net::transport::ServerWorld;
use crate::sim::DamageSource;
use crate::world_physics::{hand_origin, reach_is_clear};

/// [designed] How long one lasts down, the health he holds meanwhile and gets back up with,
/// and how fast he crawls, m/s.
pub(crate) const DOWNED_SECS: f32 = 60.0;
pub(crate) const DOWNED_HP: u16 = 30;
pub(crate) const DOWNED_SPEED: f32 = 0.8;
/// `ConstsBs.SAVE_PLAYER_NEED_TIME`, a rescue by another [observed value].
pub(crate) const RESCUE_SECS: f32 = 10.0;
/// `Consts.SELF_RRBIRTH_TIME`; that it times the defibrillator is [inferred].
pub(crate) const SELF_REVIVE_SECS: f32 = 10.0;
pub(crate) const PACEMAKER_ID: i32 = 8;
pub(crate) const DEFIBRILLATOR_ID: i32 = 99;
/// [designed] How near a rescuer stands, and how far one may shift and still be at it.
pub(crate) const RESCUE_REACH: f32 = 2.5;
const STILL: f32 = 0.3;

/// The `param_a` of [`crate::net::protocol::OP_SELF_RESCUE`].
pub(crate) const GIVE_UP: u8 = 0;
pub(crate) const USE_PACEMAKER: u8 = 1;
pub(crate) const USE_DEFIBRILLATOR: u8 = 2;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Downed {
    /// Seconds until he dies; they stand still while he is being stood up.
    pub left: f32,
    /// What brought him down, for the death message.
    pub source: DamageSource,
    pub revival: Option<Revival>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Revival {
    /// The rescuer, or `None` for one's own defibrillator.
    pub by: Option<u16>,
    pub left: f32,
    /// Where the one at work stood and the health he had when he began.
    at: Vec3,
    hp: u16,
}

impl ServerWorld {
    /// Whether anything could stand `pid` up: another player on his feet, or one of the two
    /// items in his own bag.
    pub(crate) fn can_be_saved(&self, pid: u16) -> bool {
        let Some(player) = self.players.get(&pid).filter(|p| !p.is_bot) else {
            return false;
        };
        [PACEMAKER_ID, DEFIBRILLATOR_ID].iter().any(|&id| player.inventory.amount(id) > 0)
            || self
                .players
                .values()
                .any(|other| other.player_id != pid && !other.is_bot && other.hp > 0 && other.downed.is_none())
    }

    pub(crate) fn go_down(&mut self, source: DamageSource, pid: u16) {
        for vehicle in &mut self.vehicles {
            if vehicle.driver_id == pid {
                vehicle.driver_id = 0;
            }
        }
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        player.hp = DOWNED_HP;
        player.downed = Some(Downed { left: DOWNED_SECS, source, revival: None });
        player.using = None;
        player.roll = Default::default();
        (player.reloading, player.reload_timer) = (false, 0.0);
        (player.attacking, player.aiming, player.sprint, player.crouch) = (false, false, false, false);
        player.prone = true;
        player.has_gun = false;
        player.held_item_id = 0;
        player.wish_xz = Vec2::ZERO;
        player.velocity = Vec3::ZERO;
    }

    fn die_downed(&mut self, pid: u16) {
        if let Some(downed) = self.players.get(&pid).and_then(|p| p.downed) {
            self.kill_player(downed.source, pid);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// One who leaves while down dies of it; says whether he did.
    pub(crate) fn abandon(&mut self, pid: u16) -> bool {
        let down = self.players.get(&pid).is_some_and(|p| p.downed.is_some());
        self.die_downed(pid);
        down
    }

    fn revive(&mut self, pid: u16) {
        if let Some(player) = self.players.get_mut(&pid) {
            player.downed = None;
            player.hp = DOWNED_HP.min(player.max_hp);
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_self_rescue(&mut self, pid: u16, choice: u8) {
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        let Some(mut downed) = player.downed else {
            return;
        };
        let own = downed.revival.is_some_and(|revival| revival.by.is_none());
        match choice {
            GIVE_UP => self.die_downed(pid),
            USE_PACEMAKER if own => self.pending_notices.push((pid, NOTICE_SELF_RESCUING, 0)),
            USE_PACEMAKER => {
                if player.spend(&[(PACEMAKER_ID, 1)]) {
                    self.revive(pid);
                } else {
                    self.pending_notices.push((pid, NOTICE_NO_PACEMAKER, 0));
                }
            }
            USE_DEFIBRILLATOR if !own => {
                if player.inventory.amount(DEFIBRILLATOR_ID) > 0 {
                    let at = player.pos;
                    downed.revival = Some(Revival { by: None, left: SELF_REVIVE_SECS, at, hp: player.hp });
                    player.downed = Some(downed);
                } else {
                    self.pending_notices.push((pid, NOTICE_NO_DEFIBRILLATOR, 0));
                }
            }
            _ => {}
        }
    }

    /// Begins to stand up `target`, who lies beside `pid`.
    pub(crate) fn op_rescue(&mut self, pid: u16, target: u16) {
        if pid == target || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid) {
            return;
        }
        let Some(rescuer) = self.players.get(&pid).filter(|p| p.hp > 0 && p.downed.is_none()) else {
            return;
        };
        let (at, hp) = (rescuer.pos, rescuer.hp);
        if !self.players.get(&target).is_some_and(|p| self.beside(at, p.pos, RESCUE_REACH)) {
            return;
        }
        let Some(player) = self.players.get_mut(&target) else {
            return;
        };
        let Some(downed) = player.downed.as_mut().filter(|downed| downed.revival.is_none()) else {
            return;
        };
        downed.revival = Some(Revival { by: Some(pid), left: RESCUE_SECS, at, hp });
    }

    /// [designed] Whether one who stands at `at` can see to him who lies at `lies`: within
    /// `reach`, with nothing between.
    fn beside(&self, at: Vec3, lies: Vec3, reach: f32) -> bool {
        lies.distance(at) <= reach
            && reach_is_clear(&self.terrain, &self.structures, hand_origin(at, false, false), lies)
    }

    fn revival_holds(&self, pid: u16, revival: &Revival) -> bool {
        let Some(worker) = self.players.get(&revival.by.unwrap_or(pid)) else {
            return false;
        };
        let still = worker.pos.xz().distance(revival.at.xz()) <= STILL;
        match revival.by {
            // Crawling off breaks off one's own.
            None => still && worker.wish_xz == Vec2::ZERO && worker.inventory.amount(DEFIBRILLATOR_ID) > 0,
            Some(by) => {
                still
                    && worker.hp >= revival.hp
                    && worker.downed.is_none()
                    && !worker.attacking
                    && !worker.reloading
                    && worker.using.is_none()
                    && !self.vehicles.iter().any(|vehicle| vehicle.driver_id == by)
                    && self.players.get(&pid).is_some_and(|p| self.beside(worker.pos, p.pos, RESCUE_REACH + STILL))
            }
        }
    }

    pub(crate) fn step_downed(&mut self, dt: f32) {
        let down: Vec<u16> = self.players.values().filter(|p| p.downed.is_some()).map(|p| p.player_id).collect();
        for pid in down {
            let Some(mut downed) = self.players.get(&pid).and_then(|p| p.downed) else {
                continue;
            };
            downed.revival = downed.revival.filter(|revival| self.revival_holds(pid, revival));
            let mut stands = false;
            match &mut downed.revival {
                Some(revival) => {
                    revival.left -= dt;
                    // Half a tick of slack, so that sums of `dt` end on their tick.
                    stands = revival.left <= dt * 0.5;
                }
                None => downed.left -= dt,
            }
            let Some(player) = self.players.get_mut(&pid) else {
                continue;
            };
            player.downed = Some(downed);
            if stands {
                let own = downed.revival.is_some_and(|revival| revival.by.is_none());
                if !own || player.spend(&[(DEFIBRILLATOR_ID, 1)]) {
                    self.revive(pid);
                }
            } else if downed.revival.is_none() && (downed.left <= dt * 0.5 || !self.can_be_saved(pid)) {
                self.die_downed(pid);
            }
        }
    }

    /// Breaks off what `pid` does to stand somebody up, himself or another.
    pub(crate) fn cancel_revival_by(&mut self, pid: u16) {
        for player in self.players.values_mut() {
            let own = player.player_id == pid;
            if let Some(downed) = &mut player.downed
                && downed.revival.is_some_and(|revival| revival.by.map_or(own, |by| by == pid))
            {
                downed.revival = None;
            }
        }
    }

    /// The work that runs on `pid`, his own or the one he does for another.
    pub(crate) fn revival_of(&self, pid: u16) -> Option<Revival> {
        let of = |id: u16| self.players.get(&id).and_then(|p| p.downed).and_then(|downed| downed.revival);
        of(pid).or_else(|| {
            self.players.keys().filter_map(|&id| of(id)).find(|revival| revival.by == Some(pid))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{BTN_PRONE, ContainerKind, OP_CANCEL_USE, OP_RESCUE, OP_SELF_RESCUE, PacketKind, USE_RESCUE};
    use crate::sim::DamageKind;
    use crate::world_physics::{BuildPieceKind, ReplicatedStructure};
    use std::net::SocketAddr;

    const DT: f32 = 1.0 / 30.0;

    fn join(world: &mut ServerWorld, port: u16) -> (SocketAddr, u16) {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let pid = world.accept_or_reject_client(address, format!("Player_{port}")).unwrap();
        // Something for a death to drop.
        world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(crate::sim::WOOD_ITEM_ID, 10)]);
        (address, pid)
    }

    fn pair() -> (ServerWorld, (SocketAddr, u16), (SocketAddr, u16)) {
        let mut world = ServerWorld::new("Downed test");
        world.enemies.clear();
        let first = join(&mut world, 31070);
        let second = join(&mut world, 31071);
        let pos = world.players[&first.1].pos;
        world.players.get_mut(&second.1).unwrap().pos = pos + Vec3::X;
        (world, first, second)
    }

    fn shoot(world: &mut ServerWorld, by: u16, pid: u16, damage: u16) {
        world.damage_player(DamageSource::new(DamageKind::Gun, by), pid, damage);
    }

    fn run(world: &mut ServerWorld, secs: f32) {
        for _ in 0..(secs / DT).round() as u32 {
            world.step_and_build_snapshots(DT);
        }
    }

    fn deaths(world: &ServerWorld) -> usize {
        world.loot_drops.iter().filter(|drop| drop.owner.is_some()).count()
    }

    #[test]
    fn a_shot_player_is_downed_and_bleeds_out_in_60_s() {
        let (mut world, (address, pid), (_, other)) = pair();
        shoot(&mut world, other, pid, 10_000);
        let player = &world.players[&pid];
        assert!(player.downed.is_some());
        assert_eq!(player.hp, DOWNED_HP);
        // No weapons and no jumping; he lies.
        world.apply_input(&address, [0.0; 2], 0.0, 0, 52001);
        assert_eq!((world.players[&pid].held_item_id, world.players[&pid].prone), (0, true));
        run(&mut world, 59.5);
        assert!(world.players[&pid].downed.is_some());
        assert_eq!(deaths(&world), 0);
        run(&mut world, 1.0);
        assert!(world.players[&pid].downed.is_none());
        assert_eq!(deaths(&world), 1);
    }

    #[test]
    fn further_hits_drain_the_pool_and_a_fall_kills_outright() {
        let (mut world, (_, pid), (_, other)) = pair();
        shoot(&mut world, other, pid, 10_000);
        shoot(&mut world, other, pid, 10);
        assert_eq!(world.players[&pid].hp, DOWNED_HP - 10);
        shoot(&mut world, other, pid, 100);
        assert!(world.players[&pid].downed.is_none());
        assert_eq!(deaths(&world), 1);

        let (mut world, (_, pid), _) = pair();
        world.damage_player(DamageSource::new(DamageKind::Fall, pid), pid, 10_000);
        assert!(world.players[&pid].downed.is_none());
        assert_eq!(deaths(&world), 1);
    }

    #[test]
    fn a_pacemaker_revives_at_once() {
        let (mut world, (address, pid), (_, other)) = pair();
        {
            let player = world.players.get_mut(&pid).unwrap();
            player.grant(&world.craft_catalog, &[(PACEMAKER_ID, 2)]);
        }
        shoot(&mut world, other, pid, 10_000);
        world.apply_world_op(&address, OP_SELF_RESCUE, 0, USE_PACEMAKER, 0, [0.0; 3]);
        let player = &world.players[&pid];
        assert!(player.downed.is_none());
        assert_eq!((player.hp, player.inventory.amount(PACEMAKER_ID)), (DOWNED_HP, 1));
    }

    #[test]
    fn a_defibrillator_takes_10_s_and_crawling_breaks_it_off() {
        let (mut world, (address, pid), (_, other)) = pair();
        {
            let player = world.players.get_mut(&pid).unwrap();
            player.grant(&world.craft_catalog, &[(DEFIBRILLATOR_ID, 1)]);
        }
        shoot(&mut world, other, pid, 10_000);
        world.apply_world_op(&address, OP_SELF_RESCUE, 0, USE_DEFIBRILLATOR, 0, [0.0; 3]);
        run(&mut world, 5.0);
        world.apply_input(&address, [1.0, 0.0], 0.0, BTN_PRONE, 0);
        run(&mut world, 1.0);
        let player = &world.players[&pid];
        assert!(player.downed.is_some_and(|downed| downed.revival.is_none()));
        assert_eq!(player.inventory.amount(DEFIBRILLATOR_ID), 1);
        world.apply_input(&address, [0.0; 2], 0.0, BTN_PRONE, 0);
        run(&mut world, 1.0);
        world.apply_world_op(&address, OP_SELF_RESCUE, 0, USE_DEFIBRILLATOR, 0, [0.0; 3]);
        run(&mut world, 10.0);
        let player = &world.players[&pid];
        assert!(player.downed.is_none());
        assert_eq!(player.inventory.amount(DEFIBRILLATOR_ID), 0);
    }

    #[test]
    fn a_wall_stops_a_rescue_and_a_door_that_shuts_breaks_it_off() {
        let (mut world, (_, pid), (helper, other)) = pair();
        let at = world.players[&other].pos;
        world.players.get_mut(&pid).unwrap().pos = at + Vec3::Z * 2.0;
        shoot(&mut world, other, pid, 10_000);
        let part = |kind| ReplicatedStructure::shape(kind, at + Vec3::Z, 0);
        let revival = |world: &ServerWorld| world.players[&pid].downed.and_then(|downed| downed.revival).is_some();
        for kind in [BuildPieceKind::Wall, BuildPieceKind::Door] {
            world.structures = vec![part(kind)];
            world.apply_world_op(&helper, OP_RESCUE, u32::from(pid), 0, 0, [0.0; 3]);
            assert!(!revival(&world), "{kind:?}");
        }
        let mut door = part(BuildPieceKind::Door);
        door.is_open = true;
        world.structures = vec![door];
        world.apply_world_op(&helper, OP_RESCUE, u32::from(pid), 0, 0, [0.0; 3]);
        run(&mut world, 1.0);
        assert!(revival(&world));
        world.structures[0].is_open = false;
        run(&mut world, 0.1);
        assert!(!revival(&world));
    }

    #[test]
    fn a_second_player_revives_in_10_s_and_an_interrupted_rescue_does_not() {
        let (mut world, (_, pid), (helper, other)) = pair();
        shoot(&mut world, other, pid, 10_000);
        world.apply_world_op(&helper, OP_RESCUE, u32::from(pid), 0, 0, [0.0; 3]);
        run(&mut world, 5.0);
        shoot(&mut world, pid, other, 1);
        run(&mut world, 6.0);
        assert!(world.players[&pid].downed.is_some());
        world.apply_world_op(&helper, OP_RESCUE, u32::from(pid), 0, 0, [0.0; 3]);
        run(&mut world, 9.8);
        assert!(world.players[&pid].downed.is_some());
        run(&mut world, 0.3);
        assert!(world.players[&pid].downed.is_none());
        assert_eq!(world.players[&pid].hp, DOWNED_HP);
        assert_eq!(deaths(&world), 0);
    }

    #[test]
    fn the_downed_cannot_loot_and_both_see_the_rescue_bar() {
        let (mut world, (address, pid), (helper, other)) = pair();
        let pos = world.players[&pid].pos;
        world.drop_death_box(pos, vec![(crate::sim::WOOD_ITEM_ID, 5)], "Someone".to_owned());
        let id = u32::from(world.loot_drops.last().unwrap().id);
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_some());
        shoot(&mut world, other, pid, 10_000);
        assert!(world.open_container(&address, Some(ContainerKind::Drop), id).is_none());
        world.apply_world_op(&helper, OP_RESCUE, u32::from(pid), 0, 0, [0.0; 3]);
        // ProgressSync of each.
        let bars = |world: &mut ServerWorld| -> Vec<(SocketAddr, i32, u16)> {
            let mut bars: Vec<_> = world
                .step_and_build_snapshots(DT)
                .into_iter()
                .filter_map(|(to, packet)| match packet {
                    PacketKind::ProgressSync(p) => Some((to, p.use_item, p.downed_left_ms)),
                    _ => None,
                })
                .collect();
            bars.sort();
            bars
        };
        let seen = bars(&mut world);
        assert_eq!(seen.iter().map(|bar| (bar.0, bar.1)).collect::<Vec<_>>(), [(address, USE_RESCUE), (helper, USE_RESCUE)]);
        assert!(seen[0].2 > 59_000 && seen[1].2 == 0, "{seen:?}");
        world.apply_world_op(&helper, OP_CANCEL_USE, 0, 0, 0, [0.0; 3]);
        assert!(world.players[&pid].downed.is_some_and(|downed| downed.revival.is_none()));
    }

    #[test]
    fn a_solo_player_without_items_dies_at_once() {
        let mut world = ServerWorld::new("Downed test");
        world.enemies.clear();
        let (_, pid) = join(&mut world, 31072);
        shoot(&mut world, 0, pid, 10_000);
        assert!(world.players[&pid].downed.is_none());
        assert_eq!(deaths(&world), 1);
    }

    #[test]
    fn a_downed_player_who_leaves_dies_and_one_left_alone_does_too() {
        let (mut world, (address, pid), (helper, other)) = pair();
        shoot(&mut world, other, pid, 10_000);
        world.remove_addr(&address);
        assert_eq!(deaths(&world), 1);
        assert!(!world.players.contains_key(&pid));

        let (address, pid) = join(&mut world, 31070);
        // He comes back dead, and asks to stand up.
        assert!(world.players[&pid].is_dead());
        world.op_rebirth(pid, 0);
        world.players.get_mut(&pid).unwrap().pos = world.players[&other].pos;
        world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(54003, 1)]);
        let _ = address;
        shoot(&mut world, other, pid, 10_000);
        assert!(world.players[&pid].downed.is_some());
        world.remove_addr(&helper);
        run(&mut world, 0.1);
        assert!(world.players[&pid].downed.is_none());
    }
}
