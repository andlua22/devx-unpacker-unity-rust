//! The cfg tables that the server rules and the client share, read once per process.
//! `GameConfigs` and `VehicleCombatTable` take these rows from here.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use serde::Deserialize;

use super::ids::{HELICOPTER_MONSTER_TABLE, MONSTER_TABLE, MonsterRef, PORT_BOSS_MONSTER_TABLE, TANK_MONSTER_TABLE};

use crate::config::{
    AirDropBoxCfgEntry, BoxCfgEntry, BuildPartEntry, BulletCfgEntry, CarCfgEntry, CloseWeaponEntry, CutPlantCfgEntry, ModeBlockDropCfgEntry, WorkbenchLevelUpCfgEntry,
    DecodedOcFile, DropItemCfgEntry, EquipCfgEntry, DropItemDetailCfgEntry, GunCfgEntry, HelicopterMonsterCfgEntry,
    HeatEffectCfgEntry, MineCfgEntry, SuperMineCfgEntry, MonsterCfgEntry, PortBossMonsterEntry, TankMonsterCfgEntry, ThrowCfgEntry, TreeCfgEntry,
    VehicleCfgEntry,
    read_json_or_warn, resolve_assets_root,
};

/// A part that warms who stands by it, from `cfg.BuildingHeatCfg`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct BuildingHeatRow {
    pub id: i32,
    pub is_enable: bool,
    pub radius: f32,
}

/// How long an item takes and how fast one walks meanwhile, from `cfg.UseItemCfg`.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct UseItemRow {
    pub id: i32,
    pub lie_use_time: f32,
    pub stand_use_time: f32,
    pub walk_speed_rate: f32,
}

/// A skill's cooldown, cost and numbers, from `cfg.Skill`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SkillRow {
    pub id: i32,
    pub cd: i32,
    pub cost_params: Vec<i32>,
    pub task_params: Vec<String>,
}

/// The fresh water of a map, from `cfg.MapCfg`, in the axes of the original.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct MapRow {
    pub id: i32,
    pub fresh_water_rect_x: f32,
    pub fresh_water_rect_z: f32,
    pub fresh_water_rect_width: f32,
    pub fresh_water_rect_height: f32,
}

#[derive(Debug, Default)]
pub(crate) struct GameTables {
    /// The HP of a part is `material_info.hp`. `BuildPartEntry::hp` is 0 in every row.
    pub build_parts: Vec<BuildPartEntry>,
    pub vehicles: Vec<VehicleCfgEntry>,
    pub cars: Vec<CarCfgEntry>,
    pub monsters: Vec<MonsterCfgEntry>,
    pub helicopter_monsters: Vec<HelicopterMonsterCfgEntry>,
    pub tank_monsters: Vec<TankMonsterCfgEntry>,
    pub port_boss_monsters: Vec<PortBossMonsterEntry>,
    pub close_weapons: Vec<CloseWeaponEntry>,
    /// The three gun tables give the damage of a monster that carries a gun.
    pub guns: Vec<GunCfgEntry>,
    pub bullets: Vec<BulletCfgEntry>,
    pub throws: Vec<ThrowCfgEntry>,
    pub boxes: Vec<BoxCfgEntry>,
    pub air_drop_boxes: Vec<AirDropBoxCfgEntry>,
    pub drop_items: Vec<DropItemCfgEntry>,
    pub drop_details: Vec<DropItemDetailCfgEntry>,
    pub mines: Vec<MineCfgEntry>,
    pub trees: Vec<TreeCfgEntry>,
    pub super_mines: Vec<SuperMineCfgEntry>,
    pub cut_plants: Vec<CutPlantCfgEntry>,
    pub mode_blocks: Vec<ModeBlockDropCfgEntry>,
    pub workbench_levels: Vec<WorkbenchLevelUpCfgEntry>,
    pub heat_effects: Vec<HeatEffectCfgEntry>,
    pub building_heat: Vec<BuildingHeatRow>,
    pub maps: Vec<MapRow>,
    pub use_items: Vec<UseItemRow>,
    pub skills: Vec<SkillRow>,
    pub equips: Vec<EquipCfgEntry>,
    /// One line, starting with the file name, for each table that could not be read.
    pub warnings: Vec<String>,
}

impl GameTables {
    /// The cfg name of a monster, in the words of the original.
    pub(crate) fn monster_name(&self, monster: MonsterRef) -> String {
        let id = monster.id;
        let name = match monster.table {
            MONSTER_TABLE => self.monsters.iter().find(|row| row.id == id).map(|row| &row.name),
            HELICOPTER_MONSTER_TABLE => self.helicopter_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
            TANK_MONSTER_TABLE => self.tank_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
            PORT_BOSS_MONSTER_TABLE => self.port_boss_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
            _ => None,
        };
        name.cloned().unwrap_or_default()
    }

    /// The tables of the installed assets.
    pub fn shared() -> Arc<Self> {
        static TABLES: OnceLock<Arc<GameTables>> = OnceLock::new();
        TABLES
            .get_or_init(|| Arc::new(Self::load(&resolve_assets_root().join("config"))))
            .clone()
    }

    /// [`Self::shared`] when `dir` is the installed config folder, else a fresh read of `dir`.
    pub fn for_dir(dir: &Path) -> Arc<Self> {
        let installed = resolve_assets_root().join("config");
        match (std::fs::canonicalize(dir), std::fs::canonicalize(installed)) {
            (Ok(a), Ok(b)) if a == b => Self::shared(),
            _ => Arc::new(Self::load(dir)),
        }
    }

    fn load(dir: &Path) -> Self {
        fn rows<T: for<'de> Deserialize<'de> + Default>(
            dir: &Path,
            filename: &str,
            warnings: &mut Vec<String>,
        ) -> Vec<T> {
            read_json_or_warn::<DecodedOcFile<T>>(dir, filename, warnings).records
        }
        let mut warnings = Vec::new();
        Self {
            build_parts: rows(dir, "cfg.BuildPart.json", &mut warnings),
            vehicles: rows(dir, "cfg.VehicleCfg.json", &mut warnings),
            cars: rows(dir, "cfg.CarCfg.json", &mut warnings),
            monsters: rows(dir, "cfg.MonsterCfg.json", &mut warnings),
            helicopter_monsters: rows(dir, "cfg.HelicopterMonsterCfg.json", &mut warnings),
            tank_monsters: rows(dir, "cfg.TankMonsterCfg.json", &mut warnings),
            port_boss_monsters: rows(dir, "cfg.PortBossMonsterCfg.json", &mut warnings),
            close_weapons: rows(dir, "cfg.CloseWeaponCfg.json", &mut warnings),
            guns: rows(dir, "cfg.GunCfg.json", &mut warnings),
            bullets: rows(dir, "cfg.BulletCfg.json", &mut warnings),
            throws: rows(dir, "cfg.ThrowCfg.json", &mut warnings),
            boxes: rows(dir, "cfg.BoxCfg.json", &mut warnings),
            air_drop_boxes: rows(dir, "cfg.AirDropBoxCfg.json", &mut warnings),
            drop_items: rows(dir, "cfg.DropItemCfg.json", &mut warnings),
            drop_details: rows(dir, "cfg.DropItemDetailCfg.json", &mut warnings),
            mines: rows(dir, "cfg.MineCfg.json", &mut warnings),
            trees: rows(dir, "cfg.TreeCfg.json", &mut warnings),
            super_mines: rows(dir, "cfg.SuperMineCfg.json", &mut warnings),
            cut_plants: rows(dir, "cfg.CutPlantCfg.json", &mut warnings),
            mode_blocks: rows(dir, "cfg.ModeBlockDropCfg.json", &mut warnings),
            workbench_levels: rows(dir, "cfg.WorkbenchLevelUpCfg.json", &mut warnings),
            heat_effects: rows(dir, "cfg.HeatEffectCfg.json", &mut warnings),
            building_heat: rows(dir, "cfg.BuildingHeatCfg.json", &mut warnings),
            maps: rows(dir, "cfg.MapCfg.json", &mut warnings),
            use_items: rows(dir, "cfg.UseItemCfg.json", &mut warnings),
            skills: rows(dir, "cfg.Skill.json", &mut warnings),
            equips: rows(dir, "cfg.EquipCfg.json", &mut warnings),
            warnings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_tables_hold_every_row() {
        let tables = GameTables::shared();
        assert!(tables.warnings.is_empty(), "{:?}", tables.warnings);
        assert_eq!(tables.build_parts.len(), 667);
        assert_eq!(tables.vehicles.len(), 140);
        assert_eq!(tables.monsters.len(), 422);
        assert!(!tables.cars.is_empty());
        assert!(!tables.helicopter_monsters.is_empty());
        assert!(!tables.tank_monsters.is_empty());
        assert!(!tables.port_boss_monsters.is_empty());
        assert!(!tables.close_weapons.is_empty());
    }
}
