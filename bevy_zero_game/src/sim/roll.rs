//! The dodge roll: `cfg.Skill` 101000 and `RollingState` of the original. Every player has it
//! [designed].

use bevy::math::Vec2;

use crate::net::protocol::{NOTICE_ROLL_NO_HUNGER, NOTICE_ROLL_UNDER_WATER, NOTICE_SKILL_COOLING};
use crate::net::transport::ServerWorld;
use crate::world_physics::WATER_SWIM_DEPTH;

pub(crate) const ROLL_SKILL: i32 = 101000;
/// The roll lasts as long as its clip `tongyong@kongshou_zhan_roll` [observed ARM64
/// `RollingState`].
pub(crate) const ROLL_SECS: f32 = 1.0;
/// The next swing within this many seconds hits this much harder [observed, the skill's text in
/// `cfg.ActiveSkillCfg`].
pub(crate) const BOOST_SECS: f32 = 3.0;
const BOOST: f32 = 1.15;

/// What a player's rolls leave behind.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Roll {
    pub dir: Vec2,
    /// Seconds of the roll still to go.
    pub left: f32,
    /// Seconds until the next one, and of the harder swing.
    pub cooldown: f32,
    pub boost: f32,
}

impl Roll {
    pub fn rolling(&self) -> bool {
        self.left > 0.0
    }

    /// What a swing of `damage` does, using up the boost.
    pub fn swing(&mut self, damage: u16) -> u16 {
        if std::mem::take(&mut self.boost) > 0.0 {
            (f32::from(damage) * BOOST).round() as u16
        } else {
            damage
        }
    }
}

/// Seconds between rolls, the hunger one costs and its metres a second.
pub(crate) fn roll_numbers(tables: &crate::sim::tables::GameTables) -> (f32, f32, f32) {
    let row = tables.skills.iter().find(|row| row.id == ROLL_SKILL);
    let cooldown = row.map_or(15.0, |row| row.cd as f32 / 1000.0);
    let hunger = row.and_then(|row| row.cost_params.first()).map_or(3.0, |&cost| cost as f32);
    // `taskParams[1]`, the speed `RollingState` sets.
    let speed = row.and_then(|row| row.task_params.get(1)).and_then(|speed| speed.parse().ok()).unwrap_or(12.0);
    (cooldown, hunger, speed)
}

impl ServerWorld {
    /// Rolls the way the player moves, or faces when standing.
    pub(crate) fn op_roll(&mut self, pid: u16) {
        let (cooldown, cost, _) = roll_numbers(&self.tables);
        if self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid) {
            return;
        }
        let Some(player) = self.players.get_mut(&pid) else {
            return;
        };
        if player.hp == 0 || player.roll.rolling() {
            return;
        }
        let refused = if self.terrain.water_depth(player.pos) > WATER_SWIM_DEPTH {
            Some((NOTICE_ROLL_UNDER_WATER, 0))
        } else if player.roll.cooldown > 0.0 {
            Some((NOTICE_SKILL_COOLING, 0))
        } else if player.hunger < cost {
            Some((NOTICE_ROLL_NO_HUNGER, cost as i32))
        } else {
            None
        };
        if let Some((notice, arg)) = refused {
            self.pending_notices.push((pid, notice, arg));
            return;
        }
        player.hunger -= cost;
        let facing = Vec2::new(player.yaw.sin(), player.yaw.cos());
        let dir = player.wish_xz.try_normalize().unwrap_or(facing);
        player.roll = Roll { dir, left: ROLL_SECS, cooldown, boost: BOOST_SECS };
        // The roll ends a use and a reload, and stands a lying player up into its crouch.
        player.using = None;
        (player.reloading, player.reload_timer) = (false, 0.0);
        (player.prone, player.crouch) = (false, true);
    }

    pub(crate) fn step_rolls(&mut self, dt: f32) {
        for player in self.players.values_mut() {
            player.roll.cooldown = (player.roll.cooldown - dt).max(0.0);
            player.roll.boost = (player.roll.boost - dt).max(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::math::{Vec2, Vec3, Vec3Swizzles};

    use super::*;

    #[test]
    fn a_roll_stops_at_a_compound_wall() {
        // A sprint from here stops after 1.5 m at a `project_weiqiang_01` of map 5.
        let mut world = ServerWorld::new_for_map("Roll test", 5);
        world.enemies.clear();
        let address = "127.0.0.1:31990".parse().unwrap();
        let pid = world.accept_or_reject_client(address, "Roller".to_owned()).unwrap();
        let (start, way) = (Vec3::new(-1162.32, 36.33, -3568.70), Vec2::new(-0.98, 0.2));
        let player = world.players.get_mut(&pid).unwrap();
        (player.pos, player.yaw, player.grounded) = (start, way.x.atan2(way.y), true);
        world.apply_world_op(&address, crate::net::protocol::OP_ROLL, 0, 0, 0, [0.0; 3]);
        for _ in 0..31 {
            world.step_and_build_snapshots(1.0 / 30.0);
        }
        let moved = world.players[&pid].pos.xz().distance(start.xz());
        assert!((0.5..3.0).contains(&moved), "moved {moved}");
    }
}
