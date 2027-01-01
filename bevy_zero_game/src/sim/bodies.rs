//! A player who has gone leaves a sleeping body. Thirty minutes after a character goes offline
//! others can open its backpack and take everything (`cfg.HelpInfoCfg` 27, base mode
//! [observed text]). That the body can be killed, what that drops, and that its owner wakes
//! where it lies are [designed]. Bodies live in memory, as do the players who left.

use std::net::SocketAddr;

use bevy::prelude::*;

use super::death::lost_items;
use super::loot::piles;
use crate::config::SavedDeath;
use crate::crafting::ItemAmount;
use crate::net::protocol::{
    ContainerKind, KILLER_BLAST, KILLER_PLAYER, MAX_CONTAINER_ROWS, NOTICE_BAG_FULL, NetItemRow, NetKill, PacketKind,
};
use crate::net::transport::{ServerPlayer, ServerWorld};
use crate::sim::rebirth::AUTO_REBIRTH_SECS;
use crate::sim::{DamageKind, DamageSource};
use crate::world_physics::PlayerHitbox;

/// How long one lies before his bag opens [observed text].
pub(crate) const BODY_LOOT_SECS: f32 = 30.0 * 60.0;

/// The server setting, [designed]: `BEVY_OFFLINE_BODIES=0` leaves no bodies, and
/// `BEVY_BODY_LOOT_SECS` shortens the wait.
pub(crate) fn body_settings() -> (bool, f32) {
    let on = std::env::var("BEVY_OFFLINE_BODIES").map_or(true, |value| value != "0");
    let secs = std::env::var("BEVY_BODY_LOOT_SECS").ok().and_then(|value| value.parse().ok());
    (on, secs.filter(|secs: &f32| secs.is_finite() && *secs >= 0.0).unwrap_or(BODY_LOOT_SECS))
}

/// What is left in the world of one who has gone. His bag stays with what the server keeps of
/// him, so nothing is held twice.
#[derive(Debug, Clone)]
pub(crate) struct Body {
    pub account: String,
    pub role_name: String,
    pub sex_male: bool,
    pub pos: Vec3,
    pub yaw: f32,
    pub hp: u16,
    pub max_hp: u16,
    pub asleep_secs: f32,
}

impl ServerWorld {
    pub(crate) fn leave_body(&mut self, player: &ServerPlayer) {
        let body = Body {
            account: player.account_name.clone(),
            role_name: player.role_name.clone(),
            sex_male: player.sex_male,
            pos: player.pos,
            yaw: player.yaw,
            hp: player.hp,
            max_hp: player.max_hp,
            asleep_secs: 0.0,
        };
        self.bodies.insert(player.player_id, body);
    }

    /// Takes up the body of `account`, who is back.
    pub(crate) fn wake_body(&mut self, account: &str) -> Option<(u16, Body)> {
        let id = *self.bodies.iter().find(|(_, body)| body.account == account)?.0;
        let body = self.bodies.remove(&id)?;
        // One account can have left more than one, if it was here twice.
        self.bodies.retain(|_, other| other.account != account);
        Some((id, body))
    }

    /// The sleepers lie flat.
    pub(crate) fn body_hitboxes(&self) -> impl Iterator<Item = PlayerHitbox> + '_ {
        self.bodies.iter().map(|(&id, body)| PlayerHitbox::new(id, body.pos, body.yaw, true, false, false))
    }

    pub(crate) fn step_bodies(&mut self, dt: f32) {
        for body in self.bodies.values_mut() {
            body.asleep_secs += dt;
        }
    }

    pub(crate) fn damage_body(&mut self, source: DamageSource, id: u16, damage: u16) {
        let Some(body) = self.bodies.get_mut(&id) else {
            return;
        };
        body.hp = body.hp.saturating_sub(damage);
        if body.hp == 0 {
            self.kill_body(source, id);
        }
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// The death of a sleeper: what a death loses is left in a box, and he comes back dead,
    /// to choose where to stand up [designed].
    fn kill_body(&mut self, source: DamageSource, id: u16) {
        let Some(body) = self.bodies.remove(&id) else {
            return;
        };
        let killer = self.players.get(&source.attacker).map_or_else(String::new, |p| p.role_name.clone());
        let killer_kind = match source.kind {
            _ if killer.is_empty() => 0,
            DamageKind::Blast => KILLER_BLAST,
            _ => KILLER_PLAYER,
        };
        self.pending_kills.push(NetKill { killer: killer.clone(), victim: body.role_name, weapon_item: source.weapon });
        let mut lost = Vec::new();
        if let Some(saved) = self.saved_players.get_mut(&body.account) {
            let droppable = lost_items(&self.craft_catalog, &saved.inventory, &saved.kept.equipment);
            let amounts: Vec<_> = droppable.iter().map(|&(item_id, num)| ItemAmount { item_id, num }).collect();
            if saved.inventory.consume_atomic(&amounts).is_ok() {
                lost = droppable;
            }
            // Hunger and thirst start anew.
            saved.kept.needs = None;
            saved.kept.death = Some(SavedDeath {
                map_id: self.terrain.map_id,
                x: body.pos.x,
                y: body.pos.y,
                z: body.pos.z,
                killer_kind,
                killer_name: killer,
                weapon_item: source.weapon,
                body_part: source.body_part.map_or(0, |part| part as u8 + 1),
                lost: lost.clone(),
                secs_left: AUTO_REBIRTH_SECS,
            });
        }
        if !lost.is_empty() {
            let stacks = piles(&self.craft_catalog, &lost);
            self.drop_death_box(body.pos, stacks, body.account);
        }
    }

    /// The looter and the account of the body `id`, when its bag is open to him.
    fn body_in_reach(&self, addr: &SocketAddr, id: u32) -> Option<(u16, String)> {
        let pid = *self.addr_to_id.get(addr)?;
        let at = self.players.get(&pid).filter(|p| p.hp > 0 && p.downed.is_none())?.pos;
        let body = self.bodies.get(&u16::try_from(id).ok()?)?;
        (body.asleep_secs >= self.body_loot_secs && self.loot_reaches(at, body.pos))
            .then(|| (pid, body.account.clone()))
    }

    /// The stacks of a sleeper's bag that a death would have lost.
    fn body_stacks(&self, account: &str) -> Vec<(i32, i32)> {
        self.saved_players.get(account).map_or_else(Vec::new, |saved| {
            piles(&self.craft_catalog, &lost_items(&self.craft_catalog, &saved.inventory, &saved.kept.equipment))
        })
    }

    pub(crate) fn open_body(&self, addr: &SocketAddr, id: u32) -> Option<PacketKind> {
        let (_, account) = self.body_in_reach(addr, id)?;
        Some(body_rows(id, &self.body_stacks(&account)))
    }

    /// Moves up to `amount` of `item_id`, or all that fits when it is 0, out of a sleeper's
    /// bag into the looter's.
    pub(crate) fn take_from_body(&mut self, addr: &SocketAddr, id: u32, item_id: i32, amount: i32) -> Option<PacketKind> {
        let (pid, account) = self.body_in_reach(addr, id)?;
        let mut wanted = if item_id == 0 { i32::MAX } else { amount };
        let stacks = self.body_stacks(&account);
        let (saved, looter) = (self.saved_players.get_mut(&account)?, self.players.get_mut(&pid)?);
        let mut taken = false;
        for &(row_item, num) in &stacks {
            if wanted <= 0 || (item_id != 0 && row_item != item_id) {
                continue;
            }
            let take = num.min(wanted);
            let stack = [ItemAmount { item_id: row_item, num: take }];
            if looter.inventory.add_atomic(&self.craft_catalog, &stack).is_ok() {
                // What was listed is there to take.
                let removed = saved.inventory.consume_atomic(&stack);
                debug_assert!(removed.is_ok());
                taken = true;
                if item_id != 0 {
                    wanted -= take;
                }
            }
        }
        if taken {
            self.world_rev = self.world_rev.wrapping_add(1);
        } else if stacks.iter().any(|&(row_item, _)| item_id == 0 || row_item == item_id) {
            self.pending_notices.push((pid, NOTICE_BAG_FULL, 0));
        }
        Some(body_rows(id, &self.body_stacks(&account)))
    }
}

fn body_rows(id: u32, stacks: &[(i32, i32)]) -> PacketKind {
    let rows: Vec<_> = stacks
        .iter()
        .take(MAX_CONTAINER_ROWS)
        .map(|&(item_id, amount)| NetItemRow { item_id, amount, wear: 0 })
        .collect();
    PacketKind::ContainerSync {
        kind: Some(ContainerKind::Body),
        id,
        name: String::new(),
        slots: rows.len() as u16,
        page: 0,
        pages: 1,
        rows,
        upkeep: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{DamageKind, WOOD_ITEM_ID};

    const DT: f32 = 1.0 / 30.0;

    fn join(world: &mut ServerWorld, port: u16, account: &str) -> (SocketAddr, u16) {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let pid = world.accept_or_reject_client(address, account.to_owned()).unwrap();
        (address, pid)
    }

    /// A looter beside a sleeper who holds 120 wood.
    fn sleeper() -> (ServerWorld, SocketAddr, u16, u32) {
        let mut world = ServerWorld::new("Body test");
        world.enemies.clear();
        world.loot_drops.clear();
        world.body_loot_secs = 1800.0;
        let (looter, pid) = join(&mut world, 31080, "Looter");
        let (gone, sleeper) = join(&mut world, 31081, "Sleeper");
        let pos = world.players[&pid].pos + Vec3::X;
        world.players.get_mut(&sleeper).unwrap().pos = pos;
        assert_eq!(wood(&world, sleeper), 120);
        world.remove_addr(&gone);
        (world, looter, pid, u32::from(sleeper))
    }

    fn wood(world: &ServerWorld, pid: u16) -> i32 {
        world.players[&pid].inventory.amount(WOOD_ITEM_ID)
    }

    #[test]
    fn a_sleeper_is_lootable_after_30_minutes_not_before() {
        let (mut world, looter, pid, id) = sleeper();
        world.step_bodies(1799.0);
        assert!(world.open_body(&looter, id).is_none());
        assert!(world.take_from_body(&looter, id, 0, 0).is_none());
        world.step_bodies(1.0);
        let had = wood(&world, pid);
        let Some(PacketKind::ContainerSync { rows, .. }) = world.open_body(&looter, id) else {
            panic!("the bag does not open");
        };
        assert!(rows.iter().any(|row| row.item_id == WOOD_ITEM_ID && row.amount > 0));
        assert!(!rows.is_empty());
        world.take_from_body(&looter, id, WOOD_ITEM_ID, 50).unwrap();
        assert_eq!(wood(&world, pid), had + 50);
        assert_eq!(world.saved_players["Sleeper"].inventory.amount(WOOD_ITEM_ID), 70);
    }

    #[test]
    fn a_sleeper_is_not_looted_through_walls() {
        let (mut world, looter, pid, id) = sleeper();
        world.step_bodies(1800.0);
        let at = world.bodies[&(id as u16)].pos;
        world.players.get_mut(&pid).unwrap().pos = at - Vec3::X * 3.0;
        let kind = crate::world_physics::BuildPieceKind::Wall;
        world.structures = (0..3_u8)
            .map(|i| crate::world_physics::ReplicatedStructure::shape(kind, at - Vec3::X * (0.7 + f32::from(i) * 0.7), 1))
            .collect();
        let had = wood(&world, pid);
        assert!(world.open_body(&looter, id).is_none());
        assert!(world.take_from_body(&looter, id, 0, 0).is_none());
        assert_eq!(wood(&world, pid), had);
        world.structures.clear();
        assert!(world.open_body(&looter, id).is_some());
    }

    #[test]
    fn rejoining_after_looting_shows_the_loss() {
        let (mut world, looter, _, id) = sleeper();
        world.step_bodies(1800.0);
        let at = world.bodies[&(id as u16)].pos;
        world.take_from_body(&looter, id, 0, 0).unwrap();
        let (_, back) = join(&mut world, 31081, "Sleeper");
        assert!(world.bodies.is_empty());
        let player = &world.players[&back];
        assert_eq!((u32::from(back), player.pos, player.inventory.amount(WOOD_ITEM_ID)), (id, at, 0));
        // The starter hand items stayed with him.
        assert_eq!(player.inventory.amount(51011), 1);
    }

    #[test]
    fn a_killed_sleeper_leaves_a_box_and_comes_back_dead() {
        let (mut world, _, pid, id) = sleeper();
        let at = world.bodies[&(id as u16)].pos;
        let source = DamageSource { weapon: 52001, ..DamageSource::new(DamageKind::Gun, pid) };
        world.damage_player(source, id as u16, 40);
        assert_eq!(world.bodies[&(id as u16)].hp, 60);
        world.damage_player(source, id as u16, 100);
        assert!(world.bodies.is_empty());
        let boxed: i32 = world
            .loot_drops
            .iter()
            .filter(|drop| drop.owner.as_deref() == Some("Sleeper"))
            .flat_map(|drop| &drop.stacks)
            .filter(|(item_id, _)| *item_id == WOOD_ITEM_ID)
            .map(|(_, num)| num)
            .sum();
        assert_eq!(boxed, 120);
        let (address, back) = join(&mut world, 31081, "Sleeper");
        let player = &world.players[&back];
        assert_eq!(player.inventory.amount(WOOD_ITEM_ID), 0);
        assert!(player.is_dead());
        assert_eq!((player.hp, player.pos), (0, at));
        let told = world.step_and_build_snapshots(DT);
        assert!(told.iter().any(|(to, packet)| *to == address
            && matches!(packet, PacketKind::DeathInfo(info) if info.killer_kind == KILLER_PLAYER)));
    }

    #[test]
    fn a_swing_reaches_a_sleeper() {
        let (mut world, looter, _, id) = sleeper();
        world.battle_rules.pvp_enabled = true;
        world.structures.clear();
        world.nodes = Default::default();
        world.vehicles.clear();
        world.tick += 16;
        world.apply_world_op(&looter, crate::net::protocol::OP_MELEE_SWING, 0, 0, 0, [1.0, -0.9, 0.0]);
        assert!(world.bodies[&(id as u16)].hp < 100);
    }

    #[test]
    fn a_setting_leaves_no_bodies_and_the_downed_leave_none() {
        let mut world = ServerWorld::new("Body test");
        world.offline_bodies = false;
        let (gone, _) = join(&mut world, 31082, "Gone");
        world.remove_addr(&gone);
        assert!(world.bodies.is_empty());
        world.offline_bodies = true;
        let (_, other) = join(&mut world, 31083, "Other");
        let (gone, pid) = join(&mut world, 31082, "Gone");
        world.damage_player(DamageSource::new(DamageKind::Gun, other), pid, 10_000);
        assert!(world.players[&pid].downed.is_some());
        world.remove_addr(&gone);
        assert!(world.bodies.is_empty());
    }

    #[test]
    fn a_sleeper_is_seen_asleep_and_not_counted_online() {
        let (mut world, looter, _, id) = sleeper();
        let packets = world.step_and_build_snapshots(DT);
        let seen = packets.iter().find_map(|(to, packet)| match packet {
            PacketKind::WorldSnapshot { total_online, peers, .. } if *to == looter => {
                peers.iter().find(|peer| u32::from(peer.player_id) == id).map(|peer| (*total_online, peer.anim_state))
            }
            _ => None,
        });
        assert_eq!(seen, Some((1, crate::net::protocol::PLAYER_ANIM_SLEEPING)));
    }
}
