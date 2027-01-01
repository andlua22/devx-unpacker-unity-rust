//! Base building: placing and editing structures, the base homestead and base save data.

use bevy::prelude::*;

use crate::builder_manager::supported;
use crate::config::BuildPartEntry;
use crate::crafting::{
    CraftCatalog, CraftQueue, CraftQueueEntry, FURNACE_FACILITY_KIND, ItemInventory,
    REFINER_FACILITY_KIND,
};
use crate::net::protocol::{
    NOTICE_BUILD_LIMIT, NOTICE_CANNOT_PLACE, NOTICE_CANNOT_ROTATE, NOTICE_DOORWAY_TAKEN, NOTICE_NOT_ENOUGH_MATERIALS, NOTICE_NO_PRIVILEGES,
    NetEffectBroadcast, NetSoundBroadcast,
};
use crate::net::transport::{SavedPlayer, ServerWorld};
use crate::sim::ids::{hp_from_u32, part_from_id, part_id, part_levels};
use crate::sim::tables::GameTables;
use crate::world_physics::{BASE_MAP_ID, BuildPieceKind, ReplicatedStructure, WATER_SWIM_DEPTH, hand_gets_at};

/// The cfg.BuildPart row of a shape at a tier.
pub(crate) fn part_row(tables: &GameTables, kind: BuildPieceKind, tier: u8) -> Option<&BuildPartEntry> {
    let id = part_id(kind, tier);
    tables.build_parts.iter().find(|row| row.id == id)
}

/// The values of `cfg.BuildPart` `btns`, `BattlePanel.EnumBuildOperate` [observed dump].
pub(crate) const BTN_DEMOLISH: i32 = 2;
pub(crate) const BTN_MOVE: i32 = 4;
pub(crate) const BTN_ROTATE: i32 = 5;
pub(crate) const BTN_REPAIR: i32 = 6;
/// [designed] How far from the player a part may be put down: the client lets a preview stand up
/// to 22 m off, and the rest is room for the lag.
pub(crate) const PLACE_REACH: f32 = 24.0;
/// [designed] How far from the player a part is upgraded, repaired or demolished.
const PART_REACH: f32 = 14.0;
/// [designed] How far from the player a door is worked: the client names a part from 6 m, and
/// the rest is room for the lag.
const DOOR_REACH: f32 = 7.5;

/// How many of a shape one player may have standing: `cfg.Consts` MAX_SLEEPING_BAG_NUMBER and
/// MAX_BED_NUMBER. `cfg.Strings` 239 names limits for foundations, other parts and cabinets too,
/// which the port does not hold to.
pub(crate) fn place_limit(kind: BuildPieceKind) -> Option<usize> {
    match kind {
        BuildPieceKind::SleepingBag => Some(5),
        BuildPieceKind::Bed => Some(2),
        _ => None,
    }
}

/// Whether a placed part of this shape can be turned: its row has the Rotate button and
/// `canRotateAfterBuild` [observed cfg; that the server holds to it is designed].
pub(crate) fn turns_after_build(tables: &GameTables, kind: BuildPieceKind, tier: u8) -> bool {
    part_row(tables, kind, tier)
        .is_some_and(|row| row.btns.contains(&BTN_ROTATE) && row.can_rotate_after_build)
}

/// The full HP of a shape at a tier.
pub(crate) fn part_hp(tables: &GameTables, kind: BuildPieceKind, tier: u8) -> Option<u16> {
    let info = part_row(tables, kind, tier)?.material_info.as_ref()?;
    Some(hp_from_u32(u32::try_from(info.hp).unwrap_or(0)))
}

/// The item and number that placing a shape at a tier takes. The cfg cost is `materialInfo` of
/// the placed row, as [ARM64 MockServer.OnCBuildJiaju] charges it. Demolish and pickup give back
/// from that of lv1, for shapes placed before this rule too [designed].
pub(crate) fn place_cost(tables: &GameTables, kind: BuildPieceKind, tier: u8) -> Option<(i32, i32)> {
    let info = part_row(tables, kind, tier)?.material_info.as_ref()?;
    Some((info.item_id, info.need_num))
}

/// The tier an upgrade leads to, or `None` at the end of the `nextId` chain.
pub(crate) fn next_tier(kind: BuildPieceKind, tier: u8) -> Option<u8> {
    (tier < part_levels(kind)).then(|| tier + 1)
}

/// What the upgrade from `tier` takes: `materialInfo` of the next row. The Workbench follows
/// `nextId` too, although its rows say `canUpgrade` is false, and takes the materials of
/// `cfg.WorkbenchLevelUpCfg` for the level it reaches [observed rows]. The row's 30 and 60 s
/// are not ported: the upgrade is instant [designed].
pub(crate) fn upgrade_cost(
    tables: &GameTables,
    kind: BuildPieceKind,
    tier: u8,
) -> Option<Vec<(i32, i32)>> {
    let next = next_tier(kind, tier)?;
    if kind == BuildPieceKind::Workbench {
        let row = tables.workbench_levels.iter().find(|row| row.workbench_level == i32::from(next))?;
        return Some(row.material.iter().map(|need| (need.item_id, need.num)).collect());
    }
    let info = part_row(tables, kind, next)?.material_info.as_ref()?;
    Some(vec![(info.item_id, info.need_num)])
}

/// [designed; the server's amounts are unknown] A repair restores full HP and takes the share of
/// every `fixMaterialInfos` entry that the missing HP is of the whole, rounded up.
pub(crate) fn repair_cost(
    tables: &GameTables,
    kind: BuildPieceKind,
    tier: u8,
    hp: u16,
    max_hp: u16,
) -> Option<Vec<(i32, i32)>> {
    let row = part_row(tables, kind, tier)?;
    let missing = u64::from(max_hp.saturating_sub(hp));
    let max_hp = u64::from(max_hp.max(1));
    Some(
        row.fix_material_infos
            .iter()
            .filter(|fix| fix.need_num > 0)
            .map(|fix| {
                let num = (fix.need_num as u64 * missing).div_ceil(max_hp);
                (fix.item_id, i32::try_from(num).unwrap_or(i32::MAX))
            })
            .collect(),
    )
}

/// The device kind a queued job smelts in; `None` for a job that is not smelting.
fn smelting_kind(catalog: &CraftCatalog, entry: &CraftQueueEntry) -> Option<i32> {
    catalog
        .drawing(entry.drawing_id)
        .map(|drawing| drawing.need_workbench)
        .filter(|kind| [FURNACE_FACILITY_KIND, REFINER_FACILITY_KIND].contains(kind))
}

fn device_stands(structures: &[ReplicatedStructure], kind: i32, id: i64) -> bool {
    structures.iter().any(|st| i64::from(st.id) == id && st.facility_kind() == Some(kind))
}

/// [designed] A smelting job goes on only while its device stands. It waits otherwise, in its
/// place and with its materials, and the jobs behind it go on: the queue has no cancel to get
/// them past it.
pub(crate) fn job_runs(
    catalog: &CraftCatalog,
    structures: &[ReplicatedStructure],
    entry: &CraftQueueEntry,
) -> bool {
    smelting_kind(catalog, entry)
        .is_none_or(|kind| device_stands(structures, kind, entry.facility_id))
}

/// [designed] A smelting job belongs to a device of its kind. Where the one it was queued at is
/// gone, or a reload gave the buildings new ids, it goes on at the player's nearest one.
pub(crate) fn rebind_smelting(
    catalog: &CraftCatalog,
    structures: &[ReplicatedStructure],
    player_id: u16,
    pos: Vec3,
    queue: &mut CraftQueue,
) {
    for entry in &mut queue.entries {
        let Some(kind) = smelting_kind(catalog, entry) else {
            continue;
        };
        if device_stands(structures, kind, entry.facility_id) {
            continue;
        }
        let nearest = structures
            .iter()
            .filter(|st| st.owner_id == player_id && st.facility_kind() == Some(kind))
            .min_by(|a, b| a.pos.distance_squared(pos).total_cmp(&b.pos.distance_squared(pos)));
        if let Some(st) = nearest {
            entry.facility_id = i64::from(st.id);
        }
    }
}

impl ServerWorld {
    /// Seeds a starter homestead veranda beside the base spot (2x2 foundation, ramp, workbench,
    /// furnace, tool cupboard and fueled generator), for an owner with no saved base
    /// [designed; no seeding by the original was found].
    pub fn seed_base_homestead(&mut self, owner_id: u16) {
        if self.terrain.map_id != BASE_MAP_ID || !self.structures.is_empty() {
            return;
        }
        let step = crate::world_physics::BUILD_GRID_SIZE;
        // [designed] West of the spot: a hangar of the map stands to the north-east.
        let base_x = ((self.terrain.spawn_xz.x - 14.0) / step).round() * step;
        let base_z = ((self.terrain.spawn_xz.y + 6.0) / step).round() * step;
        let ground_y = self
            .terrain
            .ground_y(base_x, base_z)
            .max(self.terrain.sea_level_y + 0.5);
        let found_y = ground_y - 1.25;
        let deck_y = found_y + 2.0;

        let mut push_piece = |kind: BuildPieceKind, pos: Vec3, yaw_deg: u16| -> u32 {
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            let max_hp = part_hp(&self.tables, kind, 1).unwrap_or(1);
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier: 1,
                is_open: false,
                pos,
                yaw_deg,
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
        // The steps go down and outward, to the west.
        push_piece(
            BuildPieceKind::Ramp,
            Vec3::new(base_x - crate::world_physics::STEPS_FROM_CENTRE, found_y, base_z),
            270,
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
            270,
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

    /// [designed] A furnace or refining device burns while the job a connected player's queue
    /// works on smelts in it.
    pub(crate) fn is_smelting(&self, structure_id: u32) -> bool {
        self.players.values().any(|player| {
            player
                .craft_queue
                .entries
                .iter()
                .find(|entry| job_runs(&self.craft_catalog, &self.structures, entry))
                .is_some_and(|entry| {
                    entry.facility_id == i64::from(structure_id)
                        && smelting_kind(&self.craft_catalog, entry).is_some()
                })
        })
    }

    /// Where the player stands if it can build now: alive, on its feet and not in water or a
    /// vehicle.
    pub(crate) fn builder_pos(&self, pid: u16) -> Option<Vec3> {
        let p = self.players.get(&pid)?;
        let busy = p.hp == 0
            || p.prone
            || !p.grounded
            || self.terrain.water_depth(p.pos) > WATER_SWIM_DEPTH
            || self.vehicles.iter().any(|vehicle| vehicle.driver_id == pid);
        (!busy).then_some(p.pos)
    }

    fn clamp_to_map(&self, pos: [f32; 3]) -> Vec3 {
        let (min_b, max_b) = self.terrain.playable_bounds_xz(240.0);
        Vec3::new(pos[0].clamp(min_b.x, max_b.x), pos[1], pos[2].clamp(min_b.y, max_b.y))
    }

    /// `part` is the lv1 id of the shape to build, or a higher one that is placed from an item
    /// of its own (a workbench of level 2 or 3) [designed]; `yaw` its heading in degrees.
    pub(crate) fn op_place_build(&mut self, pid: u16, part: i32, yaw: u32, pos: [f32; 3]) {
        let Some(builder) = self.builder_pos(pid) else {
            return;
        };
        let Some((kind, tier)) = part_from_id(part) else {
            return;
        };
        let yaw = (yaw % 360) as u16;
        let (Some(cost), Some(max_hp)) =
            (place_cost(&self.tables, kind, tier), part_hp(&self.tables, kind, tier))
        else {
            return;
        };
        if tier != 1 && cost.0 != part {
            return;
        }
        let p_pos = self.clamp_to_map(pos);
        // Written so that a place that is not a number is out of reach.
        let in_reach = p_pos.distance(builder) <= PLACE_REACH;
        if !in_reach {
            self.pending_notices.push((pid, NOTICE_CANNOT_PLACE, 0));
            return;
        }
        let standing = || self.structures.iter().filter(|s| s.owner_id == pid && s.kind == kind).count();
        if place_limit(kind).is_some_and(|limit| standing() >= limit) {
            self.pending_notices.push((pid, NOTICE_BUILD_LIMIT, 0));
            return;
        }
        let shape = ReplicatedStructure::shape(kind, p_pos, yaw);
        if self.structures.iter().any(|s| shape.overlaps(s)) {
            self.pending_notices.push((pid, NOTICE_CANNOT_PLACE, 0));
            return;
        }
        // Not where the builder cannot see it go, such as inside a closed room, nor into
        // somebody.
        if !supported(&self.structures, &shape)
            || !self.gets_at(builder, &shape, PLACE_REACH)
            || self.stands_into_somebody(&shape)
        {
            self.pending_notices.push((pid, NOTICE_CANNOT_PLACE, 0));
            return;
        }
        if !self.players.get_mut(&pid).is_some_and(|p| p.spend(&[cost])) {
            return;
        }
        let id = self.next_build_id;
        self.next_build_id = self.next_build_id.wrapping_add(1);
        let is_open = kind == BuildPieceKind::Generator;
        self.structures.push(ReplicatedStructure {
            id,
            owner_id: pid,
            kind,
            tier,
            pos: p_pos,
            yaw_deg: yaw,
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
        // An upgrade also restores full HP.
        let Some(index) = self.part_at_hand(pid, target_id, PART_REACH) else {
            return;
        };
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let st = &mut self.structures[index];
        let (Some(tier), Some(cost)) = (
            next_tier(st.kind, st.tier),
            upgrade_cost(&self.tables, st.kind, st.tier),
        ) else {
            return;
        };
        let Some(max_hp) = part_hp(&self.tables, st.kind, tier) else {
            return;
        };
        if !p.spend(&cost) {
            self.pending_notices.push((pid, NOTICE_NOT_ENOUGH_MATERIALS, 0));
            return;
        }
        st.tier = tier;
        // cfg gives some shapes less HP at lv5 than at lv4.
        st.max_hp = max_hp;
        st.hp = max_hp;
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

    /// [designed] Only the one who built a door opens and shuts it.
    pub(crate) fn op_toggle_door(&mut self, pid: u16, target_id: u32) {
        let Some(index) = self.part_at_hand(pid, target_id, DOOR_REACH) else {
            return;
        };
        let door = &mut self.structures[index];
        if !matches!(door.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor) {
            return;
        }
        if door.owner_id != pid {
            self.pending_notices.push((pid, NOTICE_NO_PRIVILEGES, 0));
            return;
        }
        let mut turned = door.clone();
        turned.is_open = !turned.is_open;
        // [designed] It does not shut on anybody, whom its push could leave inside.
        if !turned.is_open && self.stands_into_somebody(&turned) {
            self.pending_notices.push((pid, NOTICE_DOORWAY_TAKEN, 0));
            return;
        }
        self.structures[index] = turned;
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// The structure `target_id`, if the player lives and gets at it from where he stands.
    pub(crate) fn part_at_hand(&self, pid: u16, target_id: u32, reach: f32) -> Option<usize> {
        let feet = self.players.get(&pid).filter(|p| p.hp > 0)?.pos;
        let index = self.structures.iter().position(|s| s.id == target_id)?;
        self.gets_at(feet, &self.structures[index], reach).then_some(index)
    }

    fn gets_at(&self, feet: Vec3, part: &ReplicatedStructure, reach: f32) -> bool {
        hand_gets_at(&self.terrain, &self.structures, feet, part, reach)
    }

    /// Whether players may demolish each other's buildings under the rules of this server.
    pub(crate) fn raid_allowed(&self) -> bool {
        self.battle_rules.raid_enabled && self.battle_rules.pvp_enabled
    }

    pub(crate) fn op_demolish_build(&mut self, pid: u16, target_id: u32) {
        let allow_raid = self.raid_allowed();
        if let Some(idx) = self
            .part_at_hand(pid, target_id, PART_REACH)
            .filter(|&idx| self.structures[idx].owner_id == pid || allow_raid)
        {
            let removed = self.structures.swap_remove(idx);
            self.generator_fuels.remove(&removed.id);
            self.generator_active.remove(&removed.id);
            self.structure_skins.remove(&removed.id);
            // [designed] Half the placement cost, rounded down: a cost of one item gives nothing.
            if let Some((item_id, num)) = place_cost(&self.tables, removed.kind, 1)
                && num / 2 > 0
                && let Some(p_mut) = self.players.get_mut(&pid)
            {
                p_mut.grant(&self.craft_catalog, &[(item_id, num / 2)]);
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
        let Some(index) = self
            .part_at_hand(pid, target_id, PART_REACH)
            .filter(|&index| self.structures[index].owner_id == pid)
        else {
            return;
        };
        let mut turned = self.structures[index].clone();
        if !turns_after_build(&self.tables, turned.kind, turned.tier) {
            return;
        }
        let step = part_row(&self.tables, turned.kind, turned.tier).map_or(0, |row| row.once_angle.rem_euclid(360) as u16);
        turned.yaw_deg = (turned.yaw_deg + step) % 360;
        // A turn does not run it into a part that it was clear of, as a long device beside a wall.
        let stood = &self.structures[index];
        let runs_into = self.structures.iter().any(|s| s.id != target_id && turned.overlaps(s) && !stood.overlaps(s));
        if runs_into || self.stands_into_somebody(&turned) {
            self.pending_notices.push((pid, NOTICE_CANNOT_ROTATE, 0));
            return;
        }
        self.structures[index] = turned;
        self.world_rev = self.world_rev.wrapping_add(1);
    }

    /// [designed] Whether `part` would stand into a player or a sleeper, whom its push could
    /// put through a wall.
    fn stands_into_somebody(&self, part: &ReplicatedStructure) -> bool {
        let players = self.players.values().filter(|player| !player.is_dead()).map(|player| player.pos);
        players.chain(self.bodies.values().map(|body| body.pos)).any(|feet| part.pushes_player(feet))
    }

    pub(crate) fn op_repair_build(&mut self, pid: u16, target_id: u32) {
        let Some(index) = self.part_at_hand(pid, target_id, PART_REACH) else {
            return;
        };
        let Some(p) = self.players.get_mut(&pid) else {
            return;
        };
        let st = &mut self.structures[index];
        if st.hp < st.max_hp {
            let Some(cost) = repair_cost(&self.tables, st.kind, st.tier, st.hp, st.max_hp) else {
                return;
            };
            if !p.spend(&cost) {
                self.pending_notices.push((pid, NOTICE_NOT_ENOUGH_MATERIALS, 0));
                return;
            }
            st.hp = st.max_hp;
            let st_pos = st.pos;
            self.pending_sounds.push(NetSoundBroadcast {
                sound_id: 486,
                pos: [st_pos.x, st_pos.y, st_pos.z],
                target_player_id: pid,
                stop: false,
            });
            self.world_rev = self.world_rev.wrapping_add(1);
        }
    }

    pub(crate) fn op_change_building_skin(&mut self, pid: u16, target_id: u32, skin_id: i32) {
        if let Some(index) = self
            .part_at_hand(pid, target_id, PART_REACH)
            .filter(|&index| self.structures[index].owner_id == pid)
        {
            let st_pos = self.structures[index].pos;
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

    /// Puts the player's own placed part with a Move button somewhere else. It keeps its id and
    /// with it its HP, level, skin, fuel and queued jobs; nothing is paid and nothing goes to the
    /// bag. The original sends `CPickUpBuilding` and cancels with `CCancelPickUpBuilding`; here the
    /// part stands until the new place is sent [designed].
    pub(crate) fn op_move_building(&mut self, pid: u16, target_id: u32, yaw: u32, pos: [f32; 3]) {
        let Some(p_pos) = self.builder_pos(pid) else {
            return;
        };
        let pos = self.clamp_to_map(pos);
        let Some(index) = self
            .part_at_hand(pid, target_id, PART_REACH)
            .filter(|&index| self.structures[index].owner_id == pid)
        else {
            return;
        };
        let (kind, tier) = (self.structures[index].kind, self.structures[index].tier);
        let movable = part_row(&self.tables, kind, tier).is_some_and(|row| row.btns.contains(&BTN_MOVE));
        let yaw = (yaw % 360) as u16;
        let mut shape = ReplicatedStructure::shape(kind, pos, yaw);
        // It does not hide its own new place from the hand.
        shape.id = target_id;
        let taken = self.structures.iter().any(|s| s.id != target_id && shape.overlaps(s));
        // Written so that a place that is not a number is out of reach.
        let in_reach = pos.distance(p_pos) <= PLACE_REACH;
        if !movable || !in_reach {
            return;
        }
        if taken
            || !supported(&self.structures, &shape)
            || !self.gets_at(p_pos, &shape, PLACE_REACH)
            || self.stands_into_somebody(&shape)
        {
            self.pending_notices.push((pid, NOTICE_CANNOT_PLACE, 0));
            return;
        }
        let part = &mut self.structures[index];
        (part.pos, part.yaw_deg) = (pos, yaw);
        self.pending_effects.push(NetEffectBroadcast {
            effect_id: 35,
            pos: pos.to_array(),
            yaw: 0.0,
            target_player_id: pid,
        });
        self.pending_sounds.push(NetSoundBroadcast {
            sound_id: 486,
            pos: pos.to_array(),
            target_player_id: pid,
            stop: false,
        });
        self.world_rev = self.world_rev.wrapping_add(1);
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
                part_id: part_id(s.kind, s.tier),
                x: s.pos.x,
                y: s.pos.y,
                z: s.pos.z,
                yaw_deg: s.yaw_deg,
                hp: u32::from(s.hp),
                max_hp: u32::from(s.max_hp),
                is_open: s.is_open,
                fuel: self
                    .generator_fuels
                    .get(&s.id)
                    .copied()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1000.0) as u16,
                fuel_secs: None,
                charge_wh: 0,
                ammo: 0,
                contents: Vec::new(),
                name: String::new(),
                lock_code: String::new(),
                turned_off: false,
                upkeep_secs: 0,
                ready_in: self.rebirth_cooldowns.get(&s.id).map_or(0, |left| left.ceil() as u16),
            })
            .collect();
        crate::config::BaseSaveData {
            version: crate::config::BASE_SAVE_VERSION,
            wood: p.map_or(180, |x| x.wood()),
            stone: p.map_or(90, |x| x.stone()),
            iron: p.map_or(45, |x| x.iron()),
            fiber: p.map_or(40, |x| x.fiber()),
            ammo: p.map_or(60, |x| u32::from(x.ammo())),
            bandages: p.map_or(2, |x| x.bandages().min(255) as u8),
            map_id: self.terrain.map_id,
            generator_fuel: gen_fuel,
            structures,
            owner_key: p.map(|player| crate::config::LocalRoleKey {
                account_name: player.account_name.clone(),
                server_id: self.storage_server_id,
            }),
            inventory: p.map(|player| player.inventory.clone()),
            craft_queue: p.map_or_else(CraftQueue::default, |player| player.craft_queue.clone()),
            learned_drawings: p.map_or_else(Default::default, |player| player.craft_context.learned_drawings.clone()),
            player: p.map_or_else(Default::default, |player| player.kept_now()),
            deployed_vehicles: p.map_or_else(Vec::new, |player| self.saved_vehicles(&player.account_name)),
            plants: p.map_or_else(Vec::new, |player| {
                self.plants
                    .iter()
                    .filter(|plant| plant.account == player.account_name)
                    .map(|plant| crate::config::SavedPlant {
                        map_id: self.terrain.map_id,
                        row: plant.row,
                        x: plant.pos.x,
                        y: plant.pos.y,
                        z: plant.pos.z,
                        grow_secs: plant.grow_secs.ceil() as u32,
                    })
                    .collect()
            }),
            super_ores: self
                .nodes
                .iter()
                .filter(|node| node.hp > 0 && node.kind.base_ore() != node.kind)
                .map(|node| crate::config::SavedSuperOre {
                    map_id: self.terrain.map_id,
                    node_id: node.id,
                    row: node.kind.mine_id().unwrap_or(0),
                    hp: node.hp,
                })
                .collect(),
            death_boxes: p.map_or_else(Vec::new, |player| self.saved_death_boxes(&player.account_name)),
        }
    }

    /// Writes `owner_id`'s save to its file and returns how many buildings the file now holds.
    pub fn save_base(&self, owner_id: u16) -> Result<usize, String> {
        self.save_base_to(owner_id, &self.saved_base_path(owner_id))
    }

    /// A session off the base map may share the base's file. It then writes only the player's
    /// part, and the file keeps the buildings of the base.
    pub(crate) fn save_base_to(&self, owner_id: u16, path: &std::path::Path) -> Result<usize, String> {
        if self.base_restore_failed {
            return Err("The saved base was not restored, so its file is kept".to_owned());
        }
        let mut save = self.export_saved_base(owner_id);
        if let Some(previous) = crate::config::BaseSaveData::load_from_disk(path) {
            // [DESIGNED] A session speaks only for the vehicles on its own map.
            save.deployed_vehicles.extend(
                previous.deployed_vehicles.into_iter().filter(|vehicle| vehicle.map_id != self.terrain.map_id),
            );
            save.plants.extend(previous.plants.into_iter().filter(|plant| plant.map_id != self.terrain.map_id));
            save.super_ores.extend(previous.super_ores.into_iter().filter(|ore| ore.map_id != self.terrain.map_id));
            save.death_boxes.extend(previous.death_boxes.into_iter().filter(|dead| dead.map_id != self.terrain.map_id));
            if self.terrain.map_id != BASE_MAP_ID && previous.map_id == BASE_MAP_ID {
                save.map_id = previous.map_id;
                save.generator_fuel = previous.generator_fuel;
                save.structures = previous.structures;
            }
        }
        save.save_atomic(path)?;
        Ok(save.structures.len())
    }

    /// Saves the local player, if that player is in this world: a save of a session without one
    /// would have no owner.
    pub(crate) fn autosave(&self, owner_id: u16) {
        if self.players.get(&owner_id).is_none_or(|player| player.is_bot) {
            return;
        }
        if let Err(error) = self.save_base(owner_id) {
            warn!("Autosave failed: {error}");
        }
    }

    /// The autosave of a player who is leaving the game. One who is down dies of it first, as
    /// he does when the server puts him away, so that the file does not keep what the death
    /// takes.
    pub(crate) fn autosave_leaving(&mut self, owner_id: u16) {
        self.abandon(owner_id);
        self.autosave(owner_id);
    }

    pub fn saved_base_path(&self, owner_id: u16) -> std::path::PathBuf {
        self.account_save_path(
            self.players
                .get(&owner_id)
                .map_or("", |player| player.account_name.as_str()),
        )
    }

    fn account_save_path(&self, account: &str) -> std::path::PathBuf {
        crate::config::BaseSaveData::role_save_path_in(&self.data_dir, account, self.storage_server_id)
    }

    /// Loads the base file of `account` into a new session, or puts up the starter
    /// homestead, and returns the line to show and its seconds. This runs while the
    /// scene loads, before the server has heard the client's Hello, so the file is
    /// found by the session's account: there is no player yet.
    pub fn restore_saved_base(&mut self, account: &str, owner_id: u16) -> Option<(String, f32)> {
        if self.terrain.map_id == BASE_MAP_ID {
            self.base_owner = Some(account.to_owned());
        }
        if !self.structures.is_empty() {
            return None;
        }
        let mut banner = None;
        let path = self.account_save_path(account);
        let saved = crate::config::BaseSaveData::read_from_disk(&path).unwrap_or_else(|error| {
            warn!("base save `{}` refused: {error}", path.display());
            // No save replaces such a file, so the player is told that nothing will be kept.
            self.base_restore_failed = true;
            banner = Some((format!("Base restore failed: {error}. This session is not saved."), 8.0));
            None
        });
        let has_base = saved.as_ref().is_some_and(|saved| saved.map_id == BASE_MAP_ID);
        if let Some(saved) = saved {
            let expected_owner = crate::config::LocalRoleKey {
                account_name: account.to_owned(),
                server_id: self.storage_server_id,
            };
            let line = if saved.owner_key.as_ref() != Some(&expected_owner) {
                self.base_restore_failed = true;
                "Saved base owner does not match the active account/server".to_owned()
            } else {
                match self.import_saved_base(&saved) {
                    Ok(()) if saved.map_id == self.terrain.map_id => {
                        format!("Restored saved base ({} buildings)", saved.structures.len())
                    }
                    // The buildings are another map's: only the bag and the queue came back.
                    Ok(()) => String::new(),
                    Err(error) => {
                        self.base_restore_failed = true;
                        format!("Base restore failed: {error}")
                    }
                }
            };
            banner = Some((line, 4.0));
        }
        // Until the file holds a base, the starter homestead goes up [designed].
        if !has_base && self.terrain.map_id == BASE_MAP_ID {
            self.seed_base_homestead(owner_id);
            if banner.as_ref().is_none_or(|(line, _)| line.is_empty()) {
                banner = Some(("Welcome to your base!".to_owned(), 4.5));
            }
        }
        banner
    }

    /// What of a saved player state may enter the battle: account items never do.
    fn without_account_items(&self, saved: &crate::config::SavedPlayerState) -> crate::config::SavedPlayerState {
        let account = |id: i32| {
            let account = self.craft_catalog.is_account_item(id);
            if account {
                warn!("Base save: dropped item {id}, which belongs to the account");
            }
            account
        };
        let mut kept = saved.clone();
        for item_id in &mut kept.equipment {
            if account(*item_id) {
                *item_id = 0;
            }
        }
        for cell in &mut kept.safe_box {
            if account(cell.item_id) {
                *cell = Default::default();
            }
        }
        kept.worn.retain(|worn| !account(worn.item_id));
        if let Some(death) = &mut kept.death {
            death.lost.retain(|&(item_id, _)| !account(item_id));
        }
        kept
    }

    /// Restores the saved bag, craft queue and player state into the authoritative `ServerWorld`, and
    /// the structures and generator fuels if this world is on their map.
    pub fn import_saved_base(&mut self, save: &crate::config::BaseSaveData) -> Result<(), String> {
        if save.version != crate::config::BASE_SAVE_VERSION {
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
            // A base saved before account items were refused may hold some. They are
            // dropped here; failing the restore would take the buildings with them.
            let counts = inventory
                .counts()
                .iter()
                .map(|(&id, &num)| (id, num))
                .filter(|&(id, num)| {
                    let account = self.craft_catalog.is_account_item(id);
                    if account {
                        warn!("Base save: dropped {num} of item {id}, which belongs to the account");
                    }
                    !account
                });
            let inventory = ItemInventory::from_counts(&self.craft_catalog, counts)
                .map_err(|error| error.to_string())?;
            save.craft_queue
                .validate(&self.craft_catalog)
                .map_err(|error| error.to_string())?;
            if save.craft_queue.entries.len() > 5 {
                return Err("Saved production queue exceeds BattleServer capacity".to_owned());
            }
            let learned_drawings = save
                .learned_drawings
                .iter()
                .copied()
                .filter(|&id| self.craft_catalog.drawing(id).is_some())
                .collect();
            let kept = self.without_account_items(&save.player);
            if let Some(player) = self
                .players
                .values_mut()
                .find(|player| player.account_name == owner.account_name && !player.is_bot)
            {
                player.inventory = inventory;
                player.craft_queue = save.craft_queue.clone();
                player.craft_context.learned_drawings = learned_drawings;
                player.restore_kept(kept);
                let pid = player.player_id;
                self.settle_death(pid);
            } else {
                self.saved_players.insert(
                    owner.account_name.clone(),
                    SavedPlayer { inventory, craft_queue: save.craft_queue.clone(), learned_drawings, kept },
                );
            }
        }
        if let Some(owner) = &save.owner_key {
            self.restore_plants(&owner.account_name, &save.plants);
            self.restore_vehicles(&owner.account_name, &save.deployed_vehicles);
        }
        self.restore_super_ores(&save.super_ores);
        if let Some(owner) = &save.owner_key {
            self.restore_death_boxes(&owner.account_name, &save.death_boxes);
        }
        if save.map_id != self.terrain.map_id {
            self.world_rev = self.world_rev.wrapping_add(1);
            return Ok(());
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
            self.rebirth_cooldowns.remove(&id);
        }
        for entry in &save.structures {
            let Some((kind, tier)) = part_from_id(entry.part_id) else {
                warn!("Base save: skipped a structure with the unknown part id {}", entry.part_id);
                continue;
            };
            let id = self.next_build_id;
            self.next_build_id = self.next_build_id.wrapping_add(1);
            // Full HP comes from cfg, not from the file, which may hold the numbers of an older
            // build. The piece keeps the share of HP it had left.
            let max_hp = part_hp(&self.tables, kind, tier)
                .unwrap_or_else(|| hp_from_u32(entry.max_hp))
                .max(1);
            let saved_max = u64::from(entry.max_hp.max(1));
            let hp = (u64::from(entry.hp) * u64::from(max_hp) + saved_max / 2) / saved_max;
            self.structures.push(ReplicatedStructure {
                id,
                owner_id,
                kind,
                tier,
                pos: Vec3::new(entry.x, entry.y, entry.z),
                yaw_deg: entry.yaw_deg % 360,
                hp: hp.clamp(1, u64::from(max_hp)) as u16,
                max_hp,
                is_open: entry.is_open,
            });
            if entry.ready_in > 0 && crate::sim::rebirth::cooldown_secs(kind).is_some() {
                self.rebirth_cooldowns.insert(id, f32::from(entry.ready_in));
            }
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
