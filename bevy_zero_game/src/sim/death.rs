//! A death: what the body leaves, and what the player is told. The way back is in
//! [`crate::sim::rebirth`].

use bevy::prelude::*;

use crate::config::{SavedDeath, SavedDeathBox};
use crate::crafting::{CraftCatalog, ItemInventory};
use crate::net::protocol::{
    KILLER_BLAST, KILLER_DROWNED, KILLER_FALL, KILLER_MONSTER, KILLER_PARCHED, KILLER_PLAYER, KILLER_SELF,
    KILLER_STARVED, KILLER_WRECK, NetDeathInfo, NetItemRow, NetKill,
};
use crate::net::transport::{ServerPlayer, ServerWorld};
use crate::sim::loot::{DEATH_BOX_SECS, MAX_DEATH_BOXES, piles};
use crate::sim::rebirth::AUTO_REBIRTH_SECS;
use crate::sim::{DamageKind, DamageSource, MAX_RESPAWN_RADIUS};

/// What a saved death box may hold at most.
const MAX_SAVED_STACKS: usize = 128;
const MAX_SAVED_COUNT: i32 = 100_000;

/// What of `inventory` a death leaves in the box: all of it, what is worn and held too. The
/// safe box is not in the bag. Account items are never in a bag, and are left where they are
/// should one be.
pub(crate) fn lost_items(catalog: &CraftCatalog, inventory: &ItemInventory) -> Vec<(i32, i32)> {
    inventory
        .counts()
        .iter()
        .filter(|&(&item_id, &num)| num > 0 && !catalog.is_account_item(item_id))
        .map(|(&item_id, &num)| (item_id, num))
        .collect()
}

impl ServerWorld {
    /// The death of a player whose health is gone: the bag is left in a box at the body. He
    /// then stays dead until he chooses where to come back; a bot comes back at once.
    pub(crate) fn kill_player(&mut self, source: DamageSource, victim_id: u16) {
        if self.players.get(&victim_id).is_none_or(ServerPlayer::is_dead) {
            return;
        }
        for vehicle in &mut self.vehicles {
            if vehicle.driver_id == victim_id {
                vehicle.driver_id = 0;
            }
        }
        let Some((mut death, kill)) = self.death_of(source, victim_id) else {
            return;
        };
        death.lost = self.drop_bag(victim_id);
        self.pending_kills.push(kill);
        let Some(victim) = self.players.get_mut(&victim_id) else {
            return;
        };
        victim.downed = None;
        victim.gun_magazines.clear();
        victim.shots.clear();
        (victim.reloading, victim.reload_timer) = (false, 0.0);
        // [designed] A wreck leaves the velocity, as the body is thrown with it.
        let reset_velocity = source.kind != DamageKind::Wreck;
        if victim.is_bot {
            let max_hp = victim.max_hp;
            self.respawn(victim_id, MAX_RESPAWN_RADIUS, max_hp, reset_velocity, true);
            return;
        }
        if reset_velocity {
            victim.velocity = Vec3::ZERO;
        }
        victim.kept.death = Some(death);
        victim.lie_dead();
        self.tell_death(victim_id);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// Sends `pid`, if he is dead, what he is told of it.
    pub(crate) fn tell_death(&mut self, pid: u16) {
        let Some(death) = self.players.get(&pid).and_then(|player| player.kept.death.as_ref()) else {
            return;
        };
        let (pos, respawns) = ([death.x, death.y, death.z], self.rebirth_points(pid));
        let info = NetDeathInfo {
            killer_kind: death.killer_kind,
            killer_name: death.killer_name.clone(),
            // No level is known to the battle server.
            level: 0,
            weapon_item: death.weapon_item,
            body_part: death.body_part,
            page: 0,
            pages: 1,
            lost: death.lost.iter().map(|&(item_id, amount)| NetItemRow { item_id, amount, wear: 0 }).collect(),
            respawns,
            pos,
        };
        self.pending_deaths.push((pid, info));
    }

    /// The death boxes of `account` on this map, as its save keeps them.
    pub(crate) fn saved_death_boxes(&self, account: &str) -> Vec<SavedDeathBox> {
        self.loot_drops
            .iter()
            .filter(|drop| drop.owner.as_deref() == Some(account) && !drop.stacks.is_empty())
            .map(|drop| SavedDeathBox {
                map_id: self.terrain.map_id,
                x: drop.pos.x,
                y: drop.pos.y,
                z: drop.pos.z,
                secs: drop.ttl_secs.max(0.0).ceil() as u32,
                stacks: drop.stacks.clone(),
            })
            .collect()
    }

    /// Puts the saved death boxes of `account` on this map back, instead of those it has.
    pub(crate) fn restore_death_boxes(&mut self, account: &str, saved: &[SavedDeathBox]) {
        self.loot_drops.retain(|drop| drop.owner.as_deref() != Some(account));
        let map_id = self.terrain.map_id;
        for dead in saved.iter().filter(|dead| dead.map_id == map_id).take(MAX_DEATH_BOXES) {
            let pos = Vec3::new(dead.x, dead.y, dead.z);
            // The file is not trusted: no account items, no empty stacks, no endless piles.
            let stacks: Vec<(i32, i32)> = dead
                .stacks
                .iter()
                .copied()
                .filter(|&(id, num)| num > 0 && self.craft_catalog.item(id).is_some() && !self.craft_catalog.is_account_item(id))
                .take(MAX_SAVED_STACKS)
                .map(|(id, num)| (id, num.min(MAX_SAVED_COUNT)))
                .collect();
            let secs = (dead.secs as f32).min(DEATH_BOX_SECS);
            if pos.is_finite() && secs > 0.0 && !stacks.is_empty() {
                let stacks = piles(&self.craft_catalog, &stacks);
                self.push_death_box(pos, stacks, account.to_owned());
                if let Some(drop) = self.loot_drops.last_mut() {
                    drop.ttl_secs = secs;
                }
            }
        }
    }

    /// Who or what killed `victim_id`, without the lost rows, and the line of the kill feed.
    /// Read before the body is moved.
    fn death_of(&self, source: DamageSource, victim_id: u16) -> Option<(SavedDeath, NetKill)> {
        let victim = self.players.get(&victim_id)?;
        let other = (source.attacker != victim_id).then(|| self.players.get(&source.attacker)).flatten();
        let (killer_kind, killer_name) = match source.kind {
            DamageKind::Fall => (KILLER_FALL, String::new()),
            DamageKind::Drown => (KILLER_DROWNED, String::new()),
            DamageKind::Needs if victim.hunger <= 0.0 => (KILLER_STARVED, String::new()),
            DamageKind::Needs => (KILLER_PARCHED, String::new()),
            DamageKind::Wreck => (KILLER_WRECK, String::new()),
            DamageKind::Monster => {
                let name = source.monster.map_or_else(String::new, |monster| self.tables.monster_name(monster));
                (KILLER_MONSTER, name)
            }
            kind => match other {
                Some(other) if kind == DamageKind::Blast => (KILLER_BLAST, other.role_name.clone()),
                Some(other) => (KILLER_PLAYER, other.role_name.clone()),
                None if source.attacker == victim_id => (KILLER_SELF, String::new()),
                // One who has left since he downed the victim.
                None => (0, String::new()),
            },
        };
        let by_a_player = matches!(killer_kind, KILLER_PLAYER | KILLER_BLAST);
        let weapon_item = if by_a_player { source.weapon } else { 0 };
        let kill = NetKill {
            killer: killer_name.clone(),
            victim: victim.role_name.clone(),
            weapon_item: match killer_kind {
                KILLER_MONSTER => 0,
                _ if by_a_player => weapon_item,
                kind => -i32::from(kind),
            },
        };
        let death = SavedDeath {
            map_id: self.terrain.map_id,
            x: victim.pos.x,
            y: victim.pos.y,
            z: victim.pos.z,
            killer_kind,
            killer_name,
            weapon_item,
            body_part: source.body_part.map_or(0, |part| part as u8 + 1),
            lost: Vec::new(),
            secs_left: AUTO_REBIRTH_SECS,
        };
        Some((death, kill))
    }

    /// Moves what a death loses from the bag of `pid` into a death box where the body lies,
    /// and says what that was.
    fn drop_bag(&mut self, pid: u16) -> Vec<(i32, i32)> {
        let Some(player) = self.players.get_mut(&pid) else {
            return Vec::new();
        };
        let lost = lost_items(&self.craft_catalog, &player.inventory);
        if lost.is_empty() || !player.spend(&lost) {
            return Vec::new();
        }
        player.prune_equipment();
        let pos = player.pos;
        let owner = player.account_name.clone();
        let stacks = piles(&self.craft_catalog, &lost);
        self.drop_death_box(pos, stacks, owner);
        lost
    }

    /// Puts a death box holding `stacks` on whatever is under `pos`: a floor, or the ground.
    pub(crate) fn drop_death_box(&mut self, pos: Vec3, stacks: Vec<(i32, i32)>, owner: String) {
        let under = crate::world_physics::raycast_world(
            &self.terrain,
            &self.structures,
            &[],
            &[],
            &[],
            Ray3d::new(pos + Vec3::Y * 0.5, Dir3::NEG_Y),
            200.0,
            None,
        );
        let ground = self.terrain.ground_y(pos.x, pos.z);
        let y = under.map_or(ground, |hit| hit.point.y.max(ground));
        self.push_death_box(Vec3::new(pos.x, y, pos.z), stacks, owner);
        self.world_rev = self.world_rev.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bag_mgr::STONE_AXE_ID;
    use crate::net::protocol::{ContainerKind, PacketKind};
    use crate::net::gs::BattleModeRules;
    use crate::sim::{BANDAGE_ITEM_ID, RIFLE_AMMO_ITEM_ID, STARTER_HIDE_HELMET_ID, STONE_ITEM_ID, WOOD_ITEM_ID};
    use crate::world_physics::{BuildPieceKind, LootDropKind, ReplicatedStructure};

    fn world() -> (ServerWorld, std::net::SocketAddr, u16) {
        let mut world = ServerWorld::new("Death test");
        world.loot_drops.clear();
        let address = "127.0.0.1:31061".parse().unwrap();
        let pid = world.accept_or_reject_client(address, "Mortal".to_owned()).unwrap();
        (world, address, pid)
    }

    fn kill(world: &mut ServerWorld, pid: u16) {
        world.damage_player(DamageSource::new(DamageKind::Fall, pid), pid, 10_000);
    }

    fn held(world: &ServerWorld, pid: u16, item_id: i32) -> i32 {
        world.players[&pid].inventory.amount(item_id)
    }

    #[test]
    fn death_drops_worn_armour_and_keeps_the_safe_box() {
        let (mut world, address, pid) = world();
        let player = world.players.get_mut(&pid).unwrap();
        player.grant(&world.craft_catalog, &[(51015, 1)]);
        world.equip(pid, STARTER_HIDE_HELMET_ID);
        world.store_safe(pid, BANDAGE_ITEM_ID, 1);
        let before = world.players[&pid].inventory.counts().clone();
        let at = world.players[&pid].pos;
        kill(&mut world, pid);

        // What he wore and held goes with the bag; the safe box stays.
        for &id in before.keys() {
            assert_eq!(held(&world, pid, id), 0, "item {id}");
        }
        assert_eq!(world.players[&pid].kept.equipment, [0; 9]);
        assert_eq!(world.players[&pid].kept.safe_box[0].amount, 1);
        assert_eq!(world.players[&pid].hp, 0);

        // The box holds exactly what left the bag.
        assert_eq!(world.loot_drops.len(), 1);
        let drop = &world.loot_drops[0];
        assert_eq!((drop.kind, drop.ttl_secs, drop.owner.as_deref()), (LootDropKind::DeathBox, DEATH_BOX_SECS, Some("Mortal")));
        for (&id, &num) in &before {
            let boxed: i32 = drop.stacks.iter().filter(|stack| stack.0 == id).map(|stack| stack.1).sum();
            assert_eq!(boxed + held(&world, pid, id), num, "item {id}");
        }
        assert!(drop.pos.xz().distance(at.xz()) < 0.1);

        // Coming back, walking there and taking it gives the bag back.
        let id = u32::from(drop.id);
        world.op_rebirth(pid, 0);
        assert_eq!(world.players[&pid].hp, world.players[&pid].max_hp);
        assert_eq!(world.players[&pid].hunger, world.combat_consts.needs.hunger_start);
        world.players.get_mut(&pid).unwrap().pos = world.loot_drops[0].pos;
        world.take_from_container(&address, ContainerKind::Drop, id, 0, 0);
        assert!(world.loot_drops.is_empty());
        // The box's own stone axe comes on top of the one he came back with.
        let mut expected = before;
        *expected.get_mut(&STONE_AXE_ID).unwrap() += 1;
        assert_eq!(world.players[&pid].inventory.counts(), &expected);
        world.equip(pid, STARTER_HIDE_HELMET_ID);
        assert_eq!(world.players[&pid].kept.equipment[0], STARTER_HIDE_HELMET_ID);
    }

    #[test]
    fn a_new_player_and_one_back_from_death_have_a_stone_axe() {
        let (mut world, _, pid) = world();
        assert_eq!(held(&world, pid, STONE_AXE_ID), 1);
        // Thrown away, or left in a chest: the next death brings one back, in a mode too.
        for rules in [BattleModeRules::default(), BattleModeRules { gather_multiplier: 3, ..Default::default() }] {
            world.battle_rules = rules;
            let player = world.players.get_mut(&pid).unwrap();
            assert!(player.spend(&[(STONE_AXE_ID, 1)]));
            let told = world.world_rev;
            world.kill_player(DamageSource::new(DamageKind::Fall, pid), pid);
            world.op_rebirth(pid, 0);
            assert_eq!(held(&world, pid, STONE_AXE_ID), 1);
            // His client takes a bag only under a newer revision, with or without a box.
            assert_ne!(world.world_rev, told);
        }
        // The axes he had go to the box, and he comes back with one.
        world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(STONE_AXE_ID, 1)]);
        world.loot_drops.clear();
        kill(&mut world, pid);
        world.op_rebirth(pid, 0);
        assert_eq!(held(&world, pid, STONE_AXE_ID), 1);
        let boxed: i32 = world.loot_drops[0].stacks.iter().filter(|stack| stack.0 == STONE_AXE_ID).map(|stack| stack.1).sum();
        assert_eq!(boxed, 2);
    }

    #[test]
    fn death_icon_ends_with_the_box() {
        let (mut world, address, pid) = world();
        let other = "127.0.0.1:31063".parse().unwrap();
        world.accept_or_reject_client(other, "Stranger".to_owned()).unwrap();
        // The place each of the two is told of in the next tick that tells them anything.
        let told = |world: &mut ServerWorld| {
            let mut told = [None, None];
            for (to, packet) in world.step_and_build_snapshots(1.0 / 30.0) {
                if let PacketKind::ProgressSync(progress) = packet {
                    told[usize::from(to == other)] = Some(progress.death_box);
                }
            }
            told
        };
        assert_eq!(told(&mut world)[0], Some(None));
        let at = world.players[&pid].pos;
        kill(&mut world, pid);
        assert_eq!(told(&mut world), [Some(Some([at.x, at.z])), None]);
        world.op_rebirth(pid, 0);
        let id = u32::from(world.loot_drops[0].id);
        world.players.get_mut(&pid).unwrap().pos = world.loot_drops[0].pos;
        world.take_from_container(&address, ContainerKind::Drop, id, 0, 0);
        assert_eq!(told(&mut world)[0], Some(None));
    }

    #[test]
    fn forty_later_sacks_do_not_remove_the_death_box() {
        let (mut world, _, pid) = world();
        kill(&mut world, pid);
        let id = world.loot_drops[0].id;
        for x in 0..40 {
            world.spawn_loot_drop(LootDropKind::DropSack, Vec3::X * x as f32);
        }
        assert!(world.loot_drops.iter().any(|drop| drop.id == id));
    }

    #[test]
    fn death_info_names_killer_weapon_and_lost_rows() {
        let (mut world, _, pid) = world();
        let other = world.accept_or_reject_client("127.0.0.1:31062".parse().unwrap(), "Killer".to_owned()).unwrap();
        world.players.get_mut(&other).unwrap().role_name = "Hunter".to_owned();
        let source = DamageSource { weapon: 52001, ..DamageSource::new(DamageKind::Gun, other) };
        // Down, then dead.
        world.damage_player(source, pid, 10_000);
        world.damage_player(source, pid, 10_000);
        let (told, info) = world.pending_deaths.pop().unwrap();
        assert_eq!(told, pid);
        assert_eq!((info.killer_kind, info.killer_name.as_str(), info.weapon_item), (KILLER_PLAYER, "Hunter", 52001));
        let wood = info.lost.iter().find(|row| row.item_id == WOOD_ITEM_ID).unwrap();
        assert_eq!(wood.amount, 120);
        // The revolver he held is among the losses.
        assert!(info.lost.iter().any(|row| row.item_id == 52001 && row.amount == 1));
        let kill = world.pending_kills.pop().unwrap();
        assert_eq!((kill.killer.as_str(), kill.weapon_item), ("Hunter", 52001));
    }

    #[test]
    fn a_fall_death_has_no_killer() {
        let (mut world, _, pid) = world();
        kill(&mut world, pid);
        let (_, info) = world.pending_deaths.pop().unwrap();
        assert_eq!((info.killer_kind, info.killer_name.as_str(), info.weapon_item), (KILLER_FALL, "", 0));
        assert_eq!(world.pending_kills.pop().unwrap().weapon_item, -i32::from(KILLER_FALL));
    }

    #[test]
    fn a_monster_death_names_the_monster() {
        let (mut world, _, pid) = world();
        let monster = crate::sim::ids::monster_ref(crate::world_physics::EnemyKind::Infected);
        let source = DamageSource { monster: Some(monster), ..DamageSource::new(DamageKind::Monster, 0) };
        world.damage_player(source, pid, 10_000);
        let (_, info) = world.pending_deaths.pop().unwrap();
        assert_eq!(info.killer_kind, KILLER_MONSTER);
        assert!(!info.killer_name.is_empty());
    }

    #[test]
    fn there_are_at_most_sixteen_death_boxes() {
        let (mut world, _, pid) = world();
        for _ in 0..MAX_DEATH_BOXES + 3 {
            world.players.get_mut(&pid).unwrap().grant(&world.craft_catalog, &[(STONE_ITEM_ID, 1)]);
            kill(&mut world, pid);
            world.op_rebirth(pid, 0);
        }
        assert_eq!(world.loot_drops.iter().filter(|drop| drop.kind == LootDropKind::DeathBox).count(), MAX_DEATH_BOXES);
    }

    #[test]
    fn a_death_box_survives_save_and_reload() {
        let dir = std::env::temp_dir().join(format!("bevy_zero_game_death_box_{}", std::process::id()));
        let path = dir.join("base.json");
        std::fs::create_dir_all(&dir).unwrap();
        let (mut world, _, pid) = world();
        kill(&mut world, pid);
        let (at, stacks) = (world.loot_drops[0].pos, world.loot_drops[0].stacks.clone());
        let left = world.players[&pid].inventory.clone();
        world.save_base_to(pid, &path).unwrap();
        let saved = crate::config::BaseSaveData::load_from_disk(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let (mut next, _, pid) = self::world();
        // Twice, as a second restore must not make a second box.
        next.import_saved_base(&saved).unwrap();
        next.import_saved_base(&saved).unwrap();
        assert_eq!(next.players[&pid].inventory, left);
        let boxes: Vec<_> = next.loot_drops.iter().filter(|drop| drop.kind == LootDropKind::DeathBox).collect();
        assert_eq!(boxes.len(), 1);
        assert_eq!((boxes[0].pos, &boxes[0].stacks), (at, &stacks));
        assert_eq!(boxes[0].ttl_secs, DEATH_BOX_SECS);
    }

    #[test]
    fn a_death_pays_the_killer_nothing() {
        let (mut world, _, pid) = world();
        let other = world.accept_or_reject_client("127.0.0.1:31062".parse().unwrap(), "Killer".to_owned()).unwrap();
        let had: Vec<i32> = [WOOD_ITEM_ID, STONE_ITEM_ID, RIFLE_AMMO_ITEM_ID].map(|id| held(&world, other, id)).to_vec();
        world.damage_player(DamageSource::new(DamageKind::Gun, other), pid, 10_000);
        let has: Vec<i32> = [WOOD_ITEM_ID, STONE_ITEM_ID, RIFLE_AMMO_ITEM_ID].map(|id| held(&world, other, id)).to_vec();
        assert_eq!(has, had);
    }

    #[test]
    fn a_death_on_a_floor_leaves_the_box_on_the_floor() {
        let (mut world, _, pid) = world();
        let ground = world.players[&pid].pos;
        let floor = ground + Vec3::Y * 4.0;
        let structure = ReplicatedStructure {
            id: 9001,
            owner_id: pid,
            kind: BuildPieceKind::Foundation,
            tier: 1,
            pos: floor,
            rot_steps: 0,
            hp: 100,
            max_hp: 100,
            is_open: false,
        };
        let top = structure.world_aabb().1.y;
        world.structures.push(structure);
        world.players.get_mut(&pid).unwrap().pos = Vec3::new(floor.x, top, floor.z);
        kill(&mut world, pid);
        assert!((world.loot_drops[0].pos.y - top).abs() < 0.2, "{} {}", world.loot_drops[0].pos.y, top);
    }
}
