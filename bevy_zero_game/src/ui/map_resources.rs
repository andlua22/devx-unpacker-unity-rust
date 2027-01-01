//! The resources the minimap marks near the player (`BattleMinimap.Update{Mains,Plants,Trees,
//! Lajitong,Xiangzi}Pos`) and the switches of `BattleMapSettingPanel` that choose them.

use bevy::prelude::*;

use crate::config::{GameConfigs, PlayerProfileSave};
use crate::net::transport::NetClientState;
use crate::sim::tables::GameTables;
use crate::world_physics::{NodeField, ResourceNodeKind};

/// `BattleMinimap._smallIconDistance`: a resource is marked within this much of the player
/// along each axis [observed].
const RESOURCE_RANGE_M: f32 = 150.0;
/// The original marks no resources on this map [observed].
const UNMARKED_MAP_ID: i32 = 3;

/// The five lists of `BattleMapSettingPanel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResourceGroup {
    Ore,
    Plant,
    Tree,
    Barrel,
    Chest,
}

impl ResourceGroup {
    pub(crate) const ALL: [Self; 5] = [Self::Ore, Self::Plant, Self::Tree, Self::Barrel, Self::Chest];

    /// What the group's box switches: ores by `cfg.MineCfg` row (`cfg.Consts` MAP_SMALL_ICON
    /// after `BattleMinimap.ConvertId`), plants by `cfg.CutPlantCfg` row, trees by
    /// `cfg.TreeCfg.treeType`, barrels and boxes by `cfg.BoxCfg` row [observed]. Coral and
    /// the super ores have no switch of their own.
    pub(crate) fn ids(self) -> &'static [i32] {
        match self {
            Self::Ore => &[10001, 10003, 10005, 10010, 10011, 10014, 10015, 10016, 10017, 10018],
            Self::Plant => &[3, 1, 5, 21],
            Self::Tree => &[1, 2],
            Self::Barrel => &[20001, 20002, 20006],
            Self::Chest => &[20003, 20004, 20005],
        }
    }

    fn key(self, id: i32) -> String {
        let name = match self {
            Self::Ore => "ore",
            Self::Plant => "plant",
            Self::Tree => "tree",
            Self::Barrel => "barrel",
            Self::Chest => "box",
        };
        format!("{name}:{id}")
    }

    /// Ores, plants and barrels start on, trees and boxes off [observed `MapMgr`].
    pub(crate) fn shown(self, profile: &PlayerProfileSave, id: i32) -> bool {
        profile.map_resources.get(&self.key(id)).copied()
            .unwrap_or(matches!(self, Self::Ore | Self::Plant | Self::Barrel))
    }

    pub(crate) fn set_shown(self, profile: &mut PlayerProfileSave, id: i32, shown: bool) {
        profile.map_resources.insert(self.key(id), shown);
    }

    /// The picture of `id`, `None` for one the cfg gives none.
    pub(crate) fn picture(self, configs: &GameConfigs, id: i32) -> Option<String> {
        let constant = |name: &str| {
            let rank = self.ids().iter().position(|&other| other == id)? + 1;
            configs.native_consts.get(&format!("{name}{rank}_ICON_IN_MAP"))?.as_str().map(str::to_owned)
        };
        let name = match self {
            Self::Ore => configs.item_cfgs.iter().find(|row| row.id == id)?.extrasstring.first()?.clone(),
            Self::Plant => GameTables::shared().cut_plants.iter().find(|row| row.id == id)?
                .little_battle_map_icon.clone(),
            Self::Tree => constant("TREE")?,
            Self::Barrel => constant("LAJITONG")?,
            Self::Chest => constant("XIANGZI")?,
        };
        (!name.is_empty()).then(|| format!("ui/icons/{}.png", name.to_ascii_lowercase()))
    }
}

/// The group and id a node is switched by, `None` for a node the minimap never marks.
pub(crate) fn resource_of(kind: ResourceNodeKind) -> Option<(ResourceGroup, i32)> {
    let (group, id) = if let Some(row) = kind.mine_id() {
        // `BattleMinimap.ConvertId`: the other rows of an ore count as the plain one.
        (ResourceGroup::Ore, match row {
            10007 | 10009 | 10012 => 10005,
            10008 => 10003,
            10013 => 10010,
            row => row,
        })
    } else if let Some(row) = kind.plant_id() {
        (ResourceGroup::Plant, row)
    } else if let Some(spec) = kind.loot_box() {
        let chest = ResourceGroup::Chest.ids().contains(&spec.box_id);
        (if chest { ResourceGroup::Chest } else { ResourceGroup::Barrel }, spec.box_id)
    } else if kind.is_tree() {
        (ResourceGroup::Tree, if matches!(kind, ResourceNodeKind::MapCactus(..)) { 2 } else { 1 })
    } else {
        return None;
    };
    group.ids().contains(&id).then_some((group, id))
}

/// Where the resources of the switched-on `wanted` stand near `origin`, each with its place
/// in that list. A node that is down is not marked.
pub(crate) fn resource_marks(
    client: &NetClientState,
    nodes: &NodeField,
    map_id: i32,
    origin: Vec2,
    wanted: &[(ResourceGroup, i32)],
) -> Vec<(usize, Vec2)> {
    if map_id == UNMARKED_MAP_ID || wanted.is_empty() {
        return Vec::new();
    }
    // A super ore stands where its plain node was, under the same id.
    let plain = nodes.near(origin, RESOURCE_RANGE_M)
        .filter(|node| !client.super_ores.contains_key(&node.id))
        .map(|node| (node, client.damaged_node_hps.get(&node.id).copied().unwrap_or(node.hp)));
    plain.chain(client.super_ores.values().map(|node| (node, node.hp)))
        .filter(|&(node, hp)| hp > 0
            && (node.pos.xz() - origin).abs().max_element() <= RESOURCE_RANGE_M)
        .filter_map(|(node, _)| {
            let resource = resource_of(node.kind)?;
            let index = wanted.iter().position(|&other| other == resource)?;
            Some((index, node.pos.xz()))
        })
        .collect()
}

/// The original's two switches for the death place, `MapMgr.DiePos` for the big map and
/// `DiePosLittleMap` for the minimap, under its `PlayerPrefs` names. Both start on.
pub(crate) const DIE_POS_BIG_MAP: &str = "DiePos";
pub(crate) const DIE_POS_MINIMAP: &str = "DiePosLittleMap";

pub(crate) fn switch_on(profile: &PlayerProfileSave, key: &str) -> bool {
    profile.map_resources.get(key).copied().unwrap_or(true)
}

/// The death place a map with the switch `key` shows: none or one.
pub(crate) fn death_places<'a>(client: &'a NetClientState, profile: &PlayerProfileSave, key: &str) -> &'a [[f32; 2]] {
    match &client.progress {
        Some(progress) if switch_on(profile, key) => progress.death_box.as_slice(),
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::{RESOURCE_KINDS, ReplicatedResourceNode};

    fn node(id: u16, kind: ResourceNodeKind, x: f32, z: f32) -> ReplicatedResourceNode {
        ReplicatedResourceNode {
            id, kind, pos: Vec3::new(x, 0.0, z), yaw: 0.0, hp: 1, max_hp: 1, respawn_secs: 0.0,
        }
    }

    #[test]
    fn resource_icons_stop_at_150_m() {
        let mut client = NetClientState::default();
        let ore = |id, x, z| node(id, ResourceNodeKind::StoneOre, x, z);
        let nodes: NodeField = vec![
            ore(1, 149.0, -149.0),
            ore(2, 151.0, 0.0),
            ore(3, 0.0, -151.0),
            ore(4, 10.0, 0.0),
            node(5, ResourceNodeKind::PineTree, 5.0, 0.0),
            ore(6, 20.0, 0.0),
        ].into();
        client.damaged_node_hps.insert(6, 0);
        let wanted = [(ResourceGroup::Ore, 10001)];
        let mut near = resource_marks(&client, &nodes, 1, Vec2::ZERO, &wanted);
        near.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        assert_eq!(near, [(0, Vec2::new(10.0, 0.0)), (0, Vec2::new(149.0, -149.0))]);
        assert_eq!(resource_marks(&client, &nodes, 3, Vec2::ZERO, &wanted), []);

        // A super ore is marked instead of the node it was made of.
        client.damaged_node_hps.insert(4, 0);
        client.super_ores.insert(4, node(4, ResourceNodeKind::SuperOre(10012), 10.0, 0.0));
        let wanted = [(ResourceGroup::Ore, 10005)];
        assert_eq!(resource_marks(&client, &nodes, 1, Vec2::ZERO, &wanted), [(0, Vec2::new(10.0, 0.0))]);
    }

    #[test]
    fn every_marked_resource_has_a_picture() {
        let configs = crate::config::load_item_configs_for_tests();
        let root = crate::config::resolve_assets_root();
        for group in ResourceGroup::ALL {
            for &id in group.ids() {
                let path = group.picture(&configs, id).unwrap_or_else(|| panic!("{group:?} {id}"));
                assert!(root.join(&path).is_file(), "{group:?} {id}: {path}");
            }
        }
        // Copper and the better boxes have none, as in the original.
        let unmarked: Vec<_> = RESOURCE_KINDS.into_iter()
            .chain((0..8).map(ResourceNodeKind::LootBox))
            .filter(|&kind| resource_of(kind).is_none())
            .collect();
        assert_eq!(unmarked, [
            ResourceNodeKind::CopperOre, ResourceNodeKind::LootBox(6), ResourceNodeKind::LootBox(7),
        ]);
    }

    #[test]
    fn resource_toggles_persist() {
        let mut profile = PlayerProfileSave::default();
        let on = |profile: &PlayerProfileSave| ResourceGroup::ALL.map(|group| group.shown(profile, group.ids()[0]));
        assert_eq!(on(&profile), [true, true, false, true, false]);
        ResourceGroup::Tree.set_shown(&mut profile, 1, true);
        ResourceGroup::Ore.set_shown(&mut profile, 10001, false);
        let path = std::env::temp_dir()
            .join(format!("devx_resource_switches_{}.json", std::process::id()));
        profile.save_to_disk(&path).unwrap();
        let read = PlayerProfileSave::decode_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(on(&read), [false, true, true, true, false]);
        // Tree 1 and plant 1 are switched apart.
        assert!(ResourceGroup::Plant.shown(&read, 1) && !ResourceGroup::Tree.shown(&read, 2));
    }
}
