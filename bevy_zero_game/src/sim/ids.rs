//! The mapping between the engine enums (geometry, physics and behaviour classes) and the cfg
//! ids of the rows they stand for. Source of the ids: cfg.BuildPart, cfg.VehicleCfg and the
//! monster tables. The wire and the saves carry these ids, so this module also converts the
//! other values whose wire and save width differs from the one in memory.

use crate::world_physics::{BuildPieceKind, EnemyKind, VehicleKind};

/// cfg.BuildPart ids of each shape from lv1 along `nextId`, in [`BuildPieceKind`] order.
const PART_CHAINS: [&[i32]; 24] = [
    &[24000, 24001, 24002, 24003, 24104], // Foundation
    &[24012, 24013, 24014, 24015, 24107], // Wall
    &[24036, 24037, 24038, 24039, 24113], // Roof
    &[24076, 24077, 24078, 24079, 24123], // DoorFrame
    &[24056, 24057, 24058, 24059, 24118], // Door
    &[24008, 24009, 24010, 24011, 24106], // Ramp
    &[26024, 26025, 26026],               // Workbench
    &[504101],                            // Turret
    &[26040],                             // Generator
    &[26052],                             // Battery
    &[27650],                             // ElectricTurret
    &[24004, 24005, 24006, 24007, 24105], // TriangleFoundation
    &[24016, 24017, 24018, 24019, 24108], // HalfWall
    &[24044, 24045, 24046, 24047, 24115], // WindowWall
    &[24040, 24041, 24042, 24043, 24114], // TriangleRoof
    &[24024, 24025, 24026, 24027, 24110], // SlopedRoof
    &[24028, 24029, 24030, 24031, 24111], // LStairs
    &[24060, 24061, 24062, 24063, 24119], // DoubleDoor
    &[24020, 24021, 24022, 24023, 24109], // Fence
    &[26006],                             // TerritoryCabinet
    &[26508],                             // Furnace
    &[26570],                             // RefiningDevice
    &[26022],                             // SleepingBag
    &[26030],                             // Bed
];

/// Quarter turns as the degrees the wire and the saves carry.
pub(crate) fn yaw_deg(rot_steps: u8) -> u16 {
    u16::from(rot_steps & 3) * 90
}

/// The quarter turns of a wire or save yaw.
pub(crate) fn rot_steps(yaw_deg: u16) -> u8 {
    (yaw_deg / 90 % 4) as u8
}

/// Structure HP is `u16` in memory and `u32` on the wire and in saves.
pub(crate) fn hp_from_u32(hp: u32) -> u16 {
    u16::try_from(hp).unwrap_or(u16::MAX)
}

/// The number of levels the chain of a shape has.
pub(crate) fn part_levels(kind: BuildPieceKind) -> u8 {
    PART_CHAINS[kind as usize].len() as u8
}

/// The part id of a shape at a tier. Tiers count from 1. A tier past the end of the chain gives
/// the last id.
pub(crate) fn part_id(kind: BuildPieceKind, tier: u8) -> i32 {
    let chain = PART_CHAINS[kind as usize];
    chain[usize::from(tier.max(1) - 1).min(chain.len() - 1)]
}

/// The shape and tier of a part id, or `None` for a part that has no shape in the port.
pub(crate) fn part_from_id(id: i32) -> Option<(BuildPieceKind, u8)> {
    BuildPieceKind::ALL.into_iter().find_map(|kind| {
        let level = PART_CHAINS[kind as usize].iter().position(|&part| part == id)?;
        Some((kind, level as u8 + 1))
    })
}

/// cfg.VehicleCfg ids in [`VehicleKind`] order.
const VEHICLE_CFG_IDS: [i32; 8] = [
    86001, // OffroadJeep
    86009, // ArmoredTank
    86214, // GunshipHeli
    86013, // CustomShopTank
    86101, // Speedboat
    86100, // WoodenBoat
    86027, // CargoTruck
    86049, // HuracanSportsCar, the row whose model the port draws
];

pub(crate) fn vehicle_cfg_id(kind: VehicleKind) -> i32 {
    VEHICLE_CFG_IDS[kind as usize]
}

pub(crate) fn vehicle_from_cfg_id(id: i32) -> Option<VehicleKind> {
    let index = VEHICLE_CFG_IDS.iter().position(|&cfg_id| cfg_id == id)?;
    Some(VehicleKind::from_u8(index as u8))
}

/// The chassis class of a cfg.VehicleCfg row. The rows of [`vehicle_cfg_id`] keep their own class.
/// The port has no geometry or physics for the other rows, so each takes a class by its
/// `vehicleType`; 9, the maglev motorbikes of the newer tables, goes with the other
/// motorbikes. [designed]
pub(crate) fn vehicle_chassis(cfg_id: i32, vehicle_type: i32) -> Option<VehicleKind> {
    vehicle_from_cfg_id(cfg_id).or(match vehicle_type {
        0 | 5 | 7 => Some(VehicleKind::OffroadJeep),
        4 => Some(VehicleKind::ArmoredTank),
        2 => Some(VehicleKind::GunshipHeli),
        1 => Some(VehicleKind::Speedboat),
        3 | 6 | 8 | 9 => Some(VehicleKind::HuracanSportsCar),
        _ => None,
    })
}

/// The values of [`MonsterRef::table`].
pub(crate) const MONSTER_TABLE: u8 = 0; // cfg.MonsterCfg
pub(crate) const HELICOPTER_MONSTER_TABLE: u8 = 1; // cfg.HelicopterMonsterCfg
pub(crate) const TANK_MONSTER_TABLE: u8 = 2; // cfg.TankMonsterCfg
pub(crate) const PORT_BOSS_MONSTER_TABLE: u8 = 3; // cfg.PortBossMonsterCfg

/// One row of one of the four monster tables. Their ids overlap, so the table is part of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MonsterRef {
    pub table: u8,
    pub id: i32,
}

/// MonsterCfg 1000 and 1004 for the two infected bodies (chosen by the user on 2026-12-25).
/// These are the rows of the default spawns and of the GM panel.
pub(crate) fn monster_ref(kind: EnemyKind) -> MonsterRef {
    let (table, id) = match kind {
        EnemyKind::Infected => (MONSTER_TABLE, 1000),
        EnemyKind::ArmoredInfected => (MONSTER_TABLE, 1004),
        EnemyKind::PortBossMech => (PORT_BOSS_MONSTER_TABLE, 2),
        EnemyKind::BossHelicopter => (HELICOPTER_MONSTER_TABLE, 1),
        EnemyKind::BossTank => (TANK_MONSTER_TABLE, 1),
    };
    MonsterRef { table, id }
}

/// The body that stands for a row. Every MonsterCfg row but 1004 is drawn as the plain infected.
pub(crate) fn enemy_from_ref(monster: MonsterRef) -> Option<EnemyKind> {
    match monster.table {
        MONSTER_TABLE if monster.id == 1004 => Some(EnemyKind::ArmoredInfected),
        MONSTER_TABLE => Some(EnemyKind::Infected),
        HELICOPTER_MONSTER_TABLE => Some(EnemyKind::BossHelicopter),
        TANK_MONSTER_TABLE => Some(EnemyKind::BossTank),
        PORT_BOSS_MONSTER_TABLE => Some(EnemyKind::PortBossMech),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::tables::GameTables;

    #[test]
    fn part_chains_follow_next_id_in_build_part_cfg() {
        let tables = GameTables::shared();
        for kind in BuildPieceKind::ALL {
            let mut chain = Vec::new();
            let mut next = part_id(kind, 1);
            while next > 0 {
                let row = tables.build_parts.iter().find(|row| row.id == next);
                let row = row.unwrap_or_else(|| panic!("{kind:?}: no BuildPart {next}"));
                chain.push(row.id);
                next = row.next_id;
                assert!(chain.len() <= 8, "{kind:?}: nextId loops");
            }
            assert_eq!(chain, PART_CHAINS[kind as usize], "{kind:?}");
            for (tier, &id) in (1_u8..).zip(&chain) {
                assert_eq!(part_id(kind, tier), id);
                assert_eq!(part_from_id(id), Some((kind, tier)));
            }
            assert_eq!(part_id(kind, u8::MAX), chain[chain.len() - 1]);
        }
        assert_eq!(part_from_id(28000), None);
    }

    #[test]
    fn every_vehicle_id_exists_in_vehicle_cfg() {
        let tables = GameTables::shared();
        for index in 0..VEHICLE_CFG_IDS.len() as u8 {
            let kind = VehicleKind::from_u8(index);
            let id = vehicle_cfg_id(kind);
            assert!(tables.vehicles.iter().any(|row| row.id == id), "{kind:?}: {id}");
            assert_eq!(vehicle_from_cfg_id(id), Some(kind));
            if let Some(car_id) = kind.car_cfg_id() {
                assert_eq!(car_id, id);
                assert!(tables.cars.iter().any(|row| row.id == car_id), "{kind:?}: {car_id}");
            }
        }
        assert_eq!(vehicle_from_cfg_id(86045), None);
    }

    #[test]
    fn a_row_outside_the_eight_takes_its_chassis_from_vehicle_type() {
        use VehicleKind::*;
        for (vehicle_type, kind) in [
            (0, OffroadJeep),
            (1, Speedboat),
            (2, GunshipHeli),
            (3, HuracanSportsCar),
            (4, ArmoredTank),
            (5, OffroadJeep),
            (6, HuracanSportsCar),
            (7, OffroadJeep),
            (8, HuracanSportsCar),
            (9, HuracanSportsCar),
        ] {
            assert_eq!(vehicle_chassis(86045, vehicle_type), Some(kind), "vehicleType {vehicle_type}");
        }
        assert_eq!(vehicle_chassis(86045, 10), None);
        // The eight ignore the type: 86100 and 86101 are both boats in cfg.
        assert_eq!(vehicle_chassis(86100, 1), Some(WoodenBoat));
        assert_eq!(vehicle_chassis(86013, 4), Some(CustomShopTank));
    }

    #[test]
    fn the_two_infected_bodies_are_the_models_their_rows_name() {
        let tables = GameTables::shared();
        for kind in [EnemyKind::Infected, EnemyKind::ArmoredInfected] {
            let row = tables.monsters.iter().find(|row| row.id == monster_ref(kind).id).unwrap();
            assert_eq!(row.model_path, format!("role/{}", kind.glb_stem()), "{kind:?}");
            let model = crate::config::resolve_assets_root().join(format!("models/{}.glb", kind.glb_stem()));
            assert!(model.is_file(), "{model:?}");
        }
    }

    #[test]
    fn every_monster_ref_exists_in_its_table() {
        let tables = GameTables::shared();
        for kind in [
            EnemyKind::Infected,
            EnemyKind::ArmoredInfected,
            EnemyKind::PortBossMech,
            EnemyKind::BossHelicopter,
            EnemyKind::BossTank,
        ] {
            let MonsterRef { table, id } = monster_ref(kind);
            let found = match table {
                MONSTER_TABLE => tables.monsters.iter().any(|row| row.id == id),
                HELICOPTER_MONSTER_TABLE => tables.helicopter_monsters.iter().any(|row| row.id == id),
                TANK_MONSTER_TABLE => tables.tank_monsters.iter().any(|row| row.id == id),
                PORT_BOSS_MONSTER_TABLE => tables.port_boss_monsters.iter().any(|row| row.id == id),
                _ => false,
            };
            assert!(found, "{kind:?}: table {table} id {id}");
            assert_eq!(enemy_from_ref(monster_ref(kind)), Some(kind));
        }
        assert_eq!(enemy_from_ref(MonsterRef { table: 4, id: 1 }), None);
    }
}
