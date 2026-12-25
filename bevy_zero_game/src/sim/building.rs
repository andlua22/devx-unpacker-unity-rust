//! Base building: placing and editing structures, the island homestead and base save data.

use bevy::prelude::*;

use crate::crafting::{CraftQueue, ItemInventory};
use crate::net::protocol::{NetEffectBroadcast, NetSoundBroadcast};
use crate::net::transport::ServerWorld;
use crate::sim::{IRON_ITEM_ID, STONE_ITEM_ID, WOOD_ITEM_ID};
use crate::world_physics::{
    BuildPieceKind, PERSONAL_ISLAND_MAP_ID, ReplicatedStructure, WATER_SWIM_DEPTH,
};

impl ServerWorld {
    /// Seeds a starter Personal Island homestead veranda (2x2 foundation + ramp + workbench + furnace
    /// + tool cupboard + fueled generator) when entering a fresh Personal Island with no saved base yet.
    pub fn seed_personal_island_homestead(&mut self, owner_id: u16) {
        if self.terrain.map_id != PERSONAL_ISLAND_MAP_ID || !self.structures.is_empty() {
            return;
        }
        let step = crate::world_physics::BUILD_GRID_SIZE;
        let base_x = ((self.terrain.spawn_xz.x + 14.0) / step).round() * step;
        let base_z = ((self.terrain.spawn_xz.y + 6.0) / step).round() * step;
        let ground_y = self
            .terrain
            .ground_y(base_x, base_z)
            .max(self.terrain.sea_level_y + 0.5);
        let found_y = ground_y - 1.25;
        let deck_y = found_y + 2.0;

        let mut push_piece = |kind: BuildPieceKind, pos: Vec3, rot_steps: u8| -> u32 {
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            let max_hp = kind.max_hp_for_tier(1);
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier: 1,
                is_open: false,
                pos,
                rot_steps,
                hp: max_hp,
                max_hp,
            });
            id
        };

        for ix in 0..2 {
            for iz in 0..2 {
                push_piece(
                    BuildPieceKind::Foundation,
                    Vec3::new(base_x + ix as f32 * step, found_y, base_z + iz as f32 * step),
                    0,
                );
            }
        }
        push_piece(
            BuildPieceKind::Ramp,
            Vec3::new(base_x - step, ground_y, base_z),
            1,
        );
        push_piece(
            BuildPieceKind::Workbench,
            Vec3::new(base_x + 0.4, deck_y, base_z + step - 0.6),
            0,
        );
        push_piece(
            BuildPieceKind::Furnace,
            Vec3::new(base_x + step - 0.4, deck_y, base_z + step - 0.6),
            0,
        );
        push_piece(
            BuildPieceKind::TerritoryCabinet,
            Vec3::new(base_x + step + 0.6, deck_y, base_z + 0.4),
            3,
        );
        let gen_id = push_piece(
            BuildPieceKind::Generator,
            Vec3::new(base_x + 0.4, deck_y, base_z - 0.6),
            0,
        );
        self.init_generator_fuel(gen_id, 100.0, true);
        self.base_power_pct = 100;
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_place_build(&mut self, pid: u16, param_a: u8, param_b: u8, pos: [f32; 3]) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        if p.hp == 0 || p.prone || !p.grounded || self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid) { return; }
        let kind = BuildPieceKind::from_u8(param_a);
        let cost = kind.wood_cost();
        if p.wood() < cost {
            return;
        }
        let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
        let p_pos = Vec3::new(
            pos[0].clamp(min_b.x, max_b.x),
            pos[1],
            pos[2].clamp(min_b.y, max_b.y),
        );
        // Prevent duplicate overlapping placements at the exact same grid socket.
        let duplicate = self
            .structures
            .iter()
            .any(|s| s.kind == kind && s.pos.distance_squared(p_pos) < 0.25);
        if duplicate {
            return;
        }
        if !p.spend(&[(WOOD_ITEM_ID, cost as i32)]) {
            return;
        }
        let max_hp = kind.max_hp_for_tier(1);
        let id = self.next_build_id;
        self.next_build_id = self.next_build_id.wrapping_add(1);
        let is_open = kind == BuildPieceKind::Generator;
        self.structures.push(ReplicatedStructure {
            id,
            owner_id: pid,
            kind,
            tier: 1,
            pos: p_pos,
            rot_steps: param_b & 3,
            hp: max_hp,
            max_hp,
            is_open,
        });
        if kind == BuildPieceKind::Generator {
            self.init_generator_fuel(id, 600.0, true);
        }
        self.pending_effects.push(NetEffectBroadcast {
            effect_id: 35,
            pos: [p_pos.x, p_pos.y, p_pos.z],
            yaw: 0.0,
            target_player_id: pid,
        });
        self.pending_sounds.push(NetSoundBroadcast {
            sound_id: 486,
            pos: [p_pos.x, p_pos.y, p_pos.z],
            target_player_id: pid,
            stop: false,
        });
        self.grant_battle_exp(pid, 120);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_upgrade_build(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let Some(st) = self.structures.iter_mut().find(|s| s.id == target_id) else {
            return;
        };
        if st.tier >= 4 {
            return;
        }
        let stone_cost = u32::from(st.tier) * 20;
        let iron_cost = if st.tier >= 2 {
            u32::from(st.tier - 1) * 15
        } else {
            0
        };
        if p.stone() < stone_cost || p.iron() < iron_cost {
            return;
        }
        if !p.spend(&[
            (STONE_ITEM_ID, stone_cost as i32),
            (IRON_ITEM_ID, iron_cost as i32),
        ]) {
            return;
        }
        st.tier += 1;
        st.max_hp = st.kind.max_hp_for_tier(st.tier);
        st.hp = st.max_hp;
        let st_pos = st.pos;
        let up_sound_id = match st.tier {
            2 => 487,
            3 => 488,
            _ => 489,
        };
        self.pending_effects.push(NetEffectBroadcast {
            effect_id: 35,
            pos: [st_pos.x, st_pos.y, st_pos.z],
            yaw: 0.0,
            target_player_id: pid,
        });
        self.pending_sounds.push(NetSoundBroadcast {
            sound_id: up_sound_id,
            pos: [st_pos.x, st_pos.y, st_pos.z],
            target_player_id: pid,
            stop: false,
        });
        self.grant_battle_exp(pid, 250);
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    pub(crate) fn op_toggle_door(&mut self, target_id: u32) {
        if let Some(st) = self
            .structures
            .iter_mut()
            .find(|s| {
                s.id == target_id
                    && matches!(s.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
            })
        {
            st.is_open = !st.is_open;
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_demolish_build(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        let allow_raid = self.battle_rules.raid_enabled && self.battle_rules.pvp_enabled;
        if let Some(idx) = self.structures.iter().position(|s| {
            s.id == target_id
                && (s.owner_id == pid || allow_raid)
                && s.pos.distance(p_pos) <= 14.0
        }) {
            let removed = self.structures.swap_remove(idx);
            self.generator_fuels.remove(&removed.id);
            self.generator_active.remove(&removed.id);
            self.structure_skins.remove(&removed.id);
            let refund = (removed.kind.wood_cost() / 2).max(1) as i32;
            if let Some(p_mut) = self.players.get_mut(&pid) {
                p_mut.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, refund)]);
            }
            self.pending_effects.push(NetEffectBroadcast {
                effect_id: 25,
                pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                yaw: 0.0,
                target_player_id: pid,
            });
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: 482,
                pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                target_player_id: pid,
                stop: false,
            });
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_rotate_build(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if let Some(st) = self.structures.iter_mut().find(|s| {
            s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
        }) {
            st.rot_steps = (st.rot_steps + 1) & 3;
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_repair_build(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if p.wood() >= 5
            && let Some(st) = self.structures.iter_mut().find(|s| {
                s.id == target_id && s.hp < s.max_hp && s.pos.distance(p_pos) <= 14.0
            })
        {
            st.hp = st.hp.saturating_add(120).min(st.max_hp);
            let st_pos = st.pos;
            if let Some(p_mut) = self.players.get_mut(&pid)
                && !p_mut.spend(&[(WOOD_ITEM_ID, 5)])
            {
                return;
            }
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: 486,
                pos: [st_pos.x, st_pos.y, st_pos.z],
                target_player_id: pid,
                stop: false,
            });
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_build_child_part(&mut self, pid: u16, param_a: u8, param_b: u8, pos: [f32; 3]) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let kind = BuildPieceKind::from_u8(param_a);
        let cost = kind.wood_cost();
        if p.wood() >= cost {
            let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
            let p_pos = Vec3::new(
                pos[0].clamp(min_b.x, max_b.x),
                pos[1],
                pos[2].clamp(min_b.y, max_b.y),
            );
            if !self
                .structures
                .iter()
                .any(|s| s.kind == kind && s.pos.distance_squared(p_pos) < 0.25)
                && p.spend(&[(WOOD_ITEM_ID, cost as i32)])
            {
                let id = self.next_build_id;
                self.next_build_id = self.next_build_id.wrapping_add(1);
                let max_hp = kind.max_hp_for_tier(1);
                self.structures.push(ReplicatedStructure {
                    id,
                    owner_id: pid,
                    kind,
                    tier: 1,
                    pos: p_pos,
                    rot_steps: param_b & 3,
                    hp: max_hp,
                    max_hp,
                    is_open: false,
                });
                self.pending_effects.push(NetEffectBroadcast {
                    effect_id: 35,
                    pos: [p_pos.x, p_pos.y, p_pos.z],
                    yaw: 0.0,
                    target_player_id: pid,
                });
                self.pending_sounds.push(NetSoundBroadcast {
                    sound_id: 486,
                    pos: [p_pos.x, p_pos.y, p_pos.z],
                    target_player_id: pid,
                    stop: false,
                });
                self.grant_battle_exp(pid, 120);
                self.world_rev = self.world_rev.wrapping_add(1);
            }
        }
    }

    pub(crate) fn op_change_building_skin(&mut self, pid: u16, target_id: u32, param_a: u8, param_b: u8) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if let Some(st) = self.structures.iter().find(|s| {
            s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
        }) {
            let skin_id = (i32::from(param_a) << 8) | i32::from(param_b);
            let st_pos = st.pos;
            self.structure_skins.insert(target_id, skin_id);
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: 486,
                pos: [st_pos.x, st_pos.y, st_pos.z],
                target_player_id: pid,
                stop: false,
            });
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_pickup_building(&mut self, pid: u16, target_id: u32) {
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let p_pos = p.pos;
        if let Some(idx) = self.structures.iter().position(|s| {
            s.id == target_id && s.owner_id == pid && s.pos.distance(p_pos) <= 14.0
        }) {
            let removed = self.structures.swap_remove(idx);
            self.generator_fuels.remove(&removed.id);
            self.generator_active.remove(&removed.id);
            self.structure_skins.remove(&removed.id);
            let wood_refund = removed.kind.wood_cost() as i32;
            if let Some(p_mut) = self.players.get_mut(&pid) {
                p_mut.grant(&self.craft_catalog, &[(WOOD_ITEM_ID, wood_refund)]);
            }
            self.pending_effects.push(NetEffectBroadcast {
                effect_id: 25,
                pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                yaw: 0.0,
                target_player_id: pid,
            });
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: 482,
                pos: [removed.pos.x, removed.pos.y, removed.pos.z],
                target_player_id: pid,
                stop: false,
            });
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    /// Exports placed structures and owner inventory into a [`crate::config::BaseSaveData`] snapshot.
    pub fn export_saved_base(&self, owner_id: u16) -> crate::config::BaseSaveData {
        let p = self.players.get(&owner_id);
        let gen_fuel = self
            .generator_fuels
            .values()
            .next()
            .copied()
            .unwrap_or(400.0)
            .clamp(0.0, 1000.0) as u16;
        let structures = self
            .structures
            .iter()
            .filter(|s| s.hp > 0 && s.owner_id == owner_id)
            .map(|s| crate::config::SavedStructureEntry {
                kind: s.kind as u8,
                tier: s.tier,
                x: s.pos.x,
                y: s.pos.y,
                z: s.pos.z,
                yaw_steps: s.rot_steps,
                hp: s.hp,
                max_hp: s.max_hp,
                is_open: s.is_open,
                fuel: self
                    .generator_fuels
                    .get(&s.id)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1000.0) as u16,
            })
            .collect();
        crate::config::BaseSaveData {
            version: 2,
            wood: p.map_or(180, |x| x.wood()),
            stone: p.map_or(90, |x| x.stone()),
            iron: p.map_or(45, |x| x.iron()),
            fiber: p.map_or(40, |x| x.fiber()),
            ammo: p.map_or(60, |x| u32::from(x.ammo())),
            bandages: p.map_or(2, |x| x.bandages().min(255) as u8),
            generator_fuel: gen_fuel,
            structures,
            owner_key: p.map(|player| crate::config::LocalRoleKey {
                account_name: player.account_name.clone(),
                server_id: self.storage_server_id,
            }),
            inventory: p.map(|player| player.inventory.clone()),
            craft_queue: p.map_or_else(CraftQueue::default, |player| player.craft_queue.clone()),
        }
    }

    pub fn saved_base_path(&self, owner_id: u16) -> std::path::PathBuf {
        crate::config::BaseSaveData::resolve_role_save_path(
            self.players
                .get(&owner_id)
                .map_or("", |player| player.account_name.as_str()),
            self.storage_server_id,
        )
    }

    /// Restores persisted base structures and generator fuels into authoritative `ServerWorld`.
    pub fn import_saved_base(&mut self, save: &crate::config::BaseSaveData) -> Result<(), String> {
        if !(1..=2).contains(&save.version) {
            return Err("Unsupported base save version".to_owned());
        }
        if let Some(inventory) = &save.inventory {
            let owner = save
                .owner_key
                .as_ref()
                .ok_or("Inventory snapshot has no owner")?;
            if owner.server_id != self.storage_server_id {
                return Err("Inventory belongs to another server".to_owned());
            }
            let inventory = ItemInventory::from_counts(
                &self.craft_catalog,
                inventory.counts().iter().map(|(&id, &num)| (id, num)),
            )
            .map_err(|error| error.to_string())?;
            save.craft_queue
                .validate(&self.craft_catalog)
                .map_err(|error| error.to_string())?;
            if save.craft_queue.entries.len() > 5 {
                return Err("Saved production queue exceeds BattleServer capacity".to_owned());
            }
            if let Some(player) = self
                .players
                .values_mut()
                .find(|player| player.account_name == owner.account_name && !player.is_bot)
            {
                player.inventory = inventory;
                player.craft_queue = save.craft_queue.clone();
            } else {
                self.saved_production.insert(
                    owner.account_name.clone(),
                    (inventory, save.craft_queue.clone()),
                );
            }
        }
        let owner_id = save
            .owner_key
            .as_ref()
            .and_then(|owner| {
                self.players
                    .values()
                    .find(|player| player.account_name == owner.account_name && !player.is_bot)
                    .map(|player| player.player_id)
            })
            .unwrap_or(0);
        let replaced_ids: Vec<_> = self
            .structures
            .iter()
            .filter(|structure| {
                (owner_id != 0 && structure.owner_id == owner_id)
                    || save.owner_key.as_ref().is_some_and(|owner| {
                        self.detached_building_owners.get(&structure.id)
                            == Some(&owner.account_name)
                    })
            })
            .map(|structure| structure.id)
            .collect();
        self.structures
            .retain(|structure| !replaced_ids.contains(&structure.id));
        for id in replaced_ids {
            self.generator_fuels.remove(&id);
            self.generator_active.remove(&id);
            self.detached_building_owners.remove(&id);
        }
        for entry in &save.structures {
            let kind = BuildPieceKind::from_u8(entry.kind);
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier: entry.tier.clamp(1, 4),
                pos: Vec3::new(entry.x, entry.y, entry.z),
                rot_steps: entry.yaw_steps & 3,
                hp: entry.hp.max(1),
                max_hp: entry
                    .max_hp
                    .max(kind.max_hp_for_tier(entry.tier.clamp(1, 4))),
                is_open: entry.is_open,
            });
            if owner_id == 0
                && let Some(owner) = &save.owner_key
            {
                self.detached_building_owners
                    .insert(id, owner.account_name.clone());
            }
            if kind == BuildPieceKind::Generator {
                let fuel = if entry.fuel > 0 {
                    f32::from(entry.fuel)
                } else {
                    f32::from(save.generator_fuel.max(200))
                };
                self.init_generator_fuel(id, fuel, entry.is_open || fuel > 0.0);
            }
        }
        self.world_rev = self.world_rev.wrapping_add(1);
        Ok(())
    }
}
