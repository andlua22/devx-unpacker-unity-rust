//! Base electricity: generator fuel, the power grid, turrets and refuelling.

use bevy::prelude::*;

use crate::net::protocol::NOTICE_NO_PRIVILEGES;
use crate::net::transport::ServerWorld;
use crate::sim::{DamageKind, DamageSource, IRON_ITEM_ID, WOOD_ITEM_ID};
use crate::world_physics::{BuildPieceKind, LootDropKind, ReplicatedStructure};

/// [designed] How near a player is to a generator to work it.
const GENERATOR_REACH: f32 = 9.0;

impl ServerWorld {
    /// Stores the fuel and the on/off switch of a generator that was just added.
    pub(crate) fn init_generator_fuel(&mut self, id: u32, fuel: f32, active: bool) {
        self.generator_fuels.insert(id, fuel);
        self.generator_active.insert(id, active);
    }

    pub(crate) fn step_power_grid(&mut self, dt: f32) {
        let mut active_gen_positions: Vec<Vec3> = Vec::new();
        let mut fuel_sum = 0.0_f32;
        let mut active_gens = 0usize;

        for st in &mut self.structures {
            if st.kind != BuildPieceKind::Generator {
                continue;
            }
            if st.hp == 0 {
                st.is_open = false;
                continue;
            }
            let fuel = self.generator_fuels.entry(st.id).or_insert(500.0);
            let want_on = *self.generator_active.entry(st.id).or_insert(true);
            let running = want_on && *fuel > 0.1;
            if running {
                *fuel = (*fuel - 0.65 * dt).max(0.0);
                fuel_sum += (*fuel / 1000.0).clamp(0.0, 1.0);
                active_gens += 1;
                active_gen_positions.push(st.pos);
            }
            if st.is_open != running {
                st.is_open = running;
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }

        // Batteries charge and relay grid power within 28m of any active Generator.
        for st in &mut self.structures {
            if st.kind == BuildPieceKind::Battery {
                let powered = st.hp > 0
                    && active_gen_positions
                        .iter()
                        .any(|gp| gp.distance_squared(st.pos) <= 28.0 * 28.0);
                if st.is_open != powered {
                    st.is_open = powered;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
        }

        let new_pct = if active_gens > 0 {
            ((fuel_sum / active_gens as f32) * 100.0)
                .round()
                .clamp(1.0, 100.0) as u8
        } else {
            0
        };
        if new_pct != self.base_power_pct {
            self.base_power_pct = new_pct;
        }
    }

    fn is_pos_powered(&self, pos: Vec3) -> bool {
        self.structures.iter().any(|s| {
            matches!(s.kind, BuildPieceKind::Generator | BuildPieceKind::Battery)
                && s.hp > 0
                && s.is_open
                && s.pos.distance_squared(pos) <= 28.0 * 28.0
        })
    }

    pub(crate) fn step_turrets(&mut self, dt: f32) {
        let mut drops_to_spawn: Vec<(LootDropKind, Vec3, u16, u16)> = Vec::new();
        for idx in 0..self.structures.len() {
            let kind = self.structures[idx].kind;
            if !matches!(
                kind,
                BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
            ) {
                continue;
            }
            let sid = self.structures[idx].id;
            let owner_id = self.structures[idx].owner_id;
            let t_pos = self.structures[idx].pos;
            let prev_open = self.structures[idx].is_open;
            if kind == BuildPieceKind::ElectricTurret && !self.is_pos_powered(t_pos) {
                if prev_open {
                    self.structures[idx].is_open = false;
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
                continue;
            }
            let (range, fire_cd, dmg) = if kind == BuildPieceKind::ElectricTurret {
                (26.0_f32, 0.45_f32, 34_u16)
            } else {
                (24.0_f32, 0.55_f32, 22_u16)
            };

            let cd = self.turret_cooldowns.entry(sid).or_insert(0.0);
            *cd = (*cd - dt).max(0.0);

            // Find closest living monster/boss within range.
            let target_idx = self
                .enemies
                .iter()
                .enumerate()
                .filter(|(_, e)| e.hp > 0)
                .map(|(i, e)| (i, e.pos.distance_squared(t_pos)))
                .filter(|&(_, d2)| d2 <= range * range)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);

            if let Some(ei) = target_idx {
                let e_pos = self.enemies[ei].pos;
                let dx = e_pos.x - t_pos.x;
                let dz = e_pos.z - t_pos.z;
                if *cd <= 0.0 {
                    *cd = fire_cd;
                    let _ = (dx, dz);
                    let e_id = self.enemies[ei].id;
                    if let Some((killed_kind, drop_pos)) = self.damage_enemy(DamageSource::new(DamageKind::Turret, owner_id), e_id, dmg) {
                        let dk = if killed_kind.is_world_boss() {
                            LootDropKind::SeniorCrate
                        } else {
                            LootDropKind::DropSack
                        };
                        drops_to_spawn.push((dk, drop_pos, owner_id, 10));
                    }
                    self.world_rev = self.world_rev.wrapping_add(1);
                }
            }
            let now_open = *self.turret_cooldowns.get(&sid).unwrap_or(&0.0) > 0.25;
            self.structures[idx].is_open = now_open;
            if now_open != prev_open {
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }
        for (dk, dpos, owner_id, bonus) in drops_to_spawn {
            self.spawn_loot_drop(dk, dpos);
            if let Some(owner) = self.players.get_mut(&owner_id) {
                owner.grant(
                    &self.craft_catalog,
                    &[(WOOD_ITEM_ID, (u32::from(bonus)) as i32)],
                );
            }
        }
    }

    /// The generator the request means: the named one, else the nearest, and only one the
    /// player gets at.
    fn generator_at_hand(&self, pid: u16, target_id: u32) -> Option<&ReplicatedStructure> {
        let feet = self.players.get(&pid)?.pos;
        let at_hand = |id: u32| {
            let part = &self.structures[self.part_at_hand(pid, id, GENERATOR_REACH)?];
            (part.kind == BuildPieceKind::Generator && part.hp > 0).then_some(part)
        };
        at_hand(target_id).or_else(|| {
            self.structures
                .iter()
                .filter_map(|s| at_hand(s.id))
                .min_by(|a, b| a.pos.distance_squared(feet).total_cmp(&b.pos.distance_squared(feet)))
        })
    }

    /// [designed] Only the one who built a generator fuels and switches it.
    pub(crate) fn op_refuel_or_toggle_power(&mut self, pid: u16, target_id: u32) {
        let Some((gid, owner_id)) = self.generator_at_hand(pid, target_id).map(|s| (s.id, s.owner_id)) else {
            return;
        };
        if owner_id != pid {
            self.pending_notices.push((pid, NOTICE_NO_PRIVILEGES, 0));
            return;
        }
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        {
            let cur_fuel = *self.generator_fuels.get(&gid).unwrap_or(&0.0);
            let cur_active = *self.generator_active.get(&gid).unwrap_or(&true);
            if cur_fuel < 400.0 && p.wood() >= 15 && p.iron() >= 10 {
                if !p.spend(&[(WOOD_ITEM_ID, 15), (IRON_ITEM_ID, 10)]) {
                    return;
                }
                let f = self.generator_fuels.entry(gid).or_insert(0.0);
                *f = (*f + 350.0).min(1000.0);
                self.generator_active.insert(gid, true);
            } else {
                self.generator_active.insert(gid, !cur_active);
            }
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }
}
