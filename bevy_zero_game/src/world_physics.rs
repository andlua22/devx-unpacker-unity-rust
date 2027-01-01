//! Pure-Bevy / `std` Phase 3 World Geometry, Terrain Collision Grid, Raycasting, and Dynamic
//! Building/Node Collider Engine.
//!
//! Bakes real `assets/scenes/*.glb` terrain chunk meshes directly from exported glTF binary chunks
//! into a uniform 2D spatial lookup grid (`TerrainColliderGrid`), ensuring deterministic height,
//! normal, and raycast queries identically on both the graphical client and `--headless-server`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use bevy::prelude::*;
use serde::Deserialize;

use crate::config::{AssetManifest, LocalizationDb, resolve_assets_root};
use crate::crafting::{
    FURNACE_FACILITY_KIND, REFINER_FACILITY_KIND, WORKBENCH_FACILITY_KIND, WorkbenchAccess,
};
use crate::monster_controller::{MonsterSpec, monster_hp};
use crate::scene_objects::{MapSceneObjectsDb, SceneObjectInstance};
use crate::sim::MAX_RESPAWN_RADIUS;
use crate::sim::loot::{
    LootRng,
};
use crate::sim::ids::{MonsterRef, enemy_from_ref, monster_ref, vehicle_chassis};
use crate::sim::monsters::patrol_circle;
use crate::sim::tables::GameTables;
use crate::vehicle_combat::VehicleCombatSpec;
pub mod scene_collision;
use scene_collision::SceneCollider;
mod vehicle_contact;
use vehicle_contact::{
    Handling, deflect_along_obstacle, slide_at_edge, wheel_support,
};

pub const INSTALLED_PLAYABLE_MAP_IDS: [i32; 6] = [1, 2, 3, 4, 5, 6];

/// The player's own base: the original's `BattleBaseMgr.IsBase` is `CurBsInfo.mapid == 3`
/// [observed ARM64], and cfg.MapCfg 3 is 基地.
pub const BASE_MAP_ID: i32 = 3;
/// cfg.MapCfg 6, 新手引导 [observed]: the beginner island (`scenes/island.glb` here).
pub const BEGINNER_ISLAND_MAP_ID: i32 = 6;
/// [designed] Where the base and its owner stand (the original's x negated). It is in the Base
/// Zone of the map 3 art, beside ConstsBs BASE_CAR_RESET_POS.
pub const BASE_SPOT: Vec2 = Vec2::new(-1178.0, 1286.0);
/// [designed] No resource node stands this near the base spot.
const BASE_CLEAR_RADIUS: f32 = 40.0;

/// Whether the local world resources needed to play this map are installed.
#[inline]
pub fn is_installed_playable_map(map_id: i32) -> bool {
    if !INSTALLED_PLAYABLE_MAP_IDS.contains(&map_id) { return false; }
    if !matches!(map_id, 2 | 4) { return true; }
    static NATIVE_TERRAIN: OnceLock<[bool; 2]> = OnceLock::new();
    NATIVE_TERRAIN.get_or_init(|| {
        let root = resolve_assets_root();
        let manifest = std::fs::read(root.join("manifest.json")).ok()
            .and_then(|raw| serde_json::from_slice::<AssetManifest>(&raw).ok());
        [(2, "i", 196), (4, "m", 36)].map(|(id, prefix, count)| {
            root.join(format!("sceneinfo/map{id}_objects.bin")).is_file()
                && manifest.as_ref().is_some_and(|manifest| (1..=count).all(|index| {
                    let name = format!("{prefix}-{index:03}");
                    let bundle = format!("scene/{name}.ab/");
                    manifest.scenes.iter().any(|entry| entry.name == name && entry.texture_count > 0
                        && entry.source_bundle.starts_with(&bundle) && root.join(&entry.asset_path).is_file())
                }))
        })
    })[usize::from(map_id == 4)]
}

/// Static world layout, sea level, spawn hub, and satellite map UV projection for each playable map.
#[derive(Debug, Clone, Copy)]
pub struct MapWorldSpec {
    pub map_id: i32,
    pub name_en: &'static str,
    pub name_ua: &'static str,
    pub name_ru: &'static str,
    pub name_cn: &'static str,
    pub short_tag: &'static str,
    pub sea_level_y: f32,
    pub spawn_xz: Vec2,
    pub freighter_center_xz: Vec2,
    pub freighter_orbit_radius: f32,
    pub map_center_xz: Vec2,
    pub map_half_extent: f32,
    pub map_flip_x: bool,
    pub map_flip_z: bool,
    pub confirm_banner_texture: Option<&'static str>,
    pub scene_cell_file: &'static str,
    /// The beginner island has no map art of its own.
    pub is_beginner_island: bool,
}

/// Resolves authoritative world metadata for `map_id` (falling back to Map 1 if unknown).
pub fn map_world_spec(map_id: i32) -> MapWorldSpec {
    match map_id {
        2 | 4 => {
            let dawn = map_id == 2;
            let extent = if dawn { 3584.0 } else { 1536.0 };
            MapWorldSpec {
                map_id, name_en: if dawn { "Land of Dawn" } else { "Firepower Showdown" },
                name_ua: if dawn { "Земля світанку" } else { "Вогняне протистояння" },
                name_ru: if dawn { "Земля рассвета" } else { "Огневое противостояние" },
                name_cn: if dawn { "黎明之地" } else { "火力对决" },
                short_tag: if dawn { "Dawn" } else { "Firepower" },
                sea_level_y: if dawn { 10.0 } else { 0.0 },
                spawn_xz: if dawn { Vec2::new(-5530., 3190.) } else { Vec2::new(-1590., 1150.) },
                freighter_center_xz: if dawn { Vec2::new(-5400., 2860.) } else { Vec2::new(-1630., 1030.) },
                freighter_orbit_radius: 100., map_center_xz: Vec2::new(-extent, extent), map_half_extent: extent,
                map_flip_x: true, map_flip_z: true, confirm_banner_texture: None,
                scene_cell_file: if dawn { "config/scenecell_map3.json" } else { "config/scenecell_mapmoba.json" },
                is_beginner_island: false,
            }
        }
        5 => MapWorldSpec {
            map_id: 5,
            name_en: "Dawn Archipelago",
            name_ua: "Архіпелаг Світанку",
            name_ru: "Архипелаг Рассвета",
            name_cn: "曙光群岛",
            short_tag: "Archipelago",
            // Exact ocean plane Y=30.0m from official `Mditu_Island.ab` (`zhanju03_sea_01..05`).
            sea_level_y: 30.0,
            spawn_xz: Vec2::new(-1460.0, 1080.0),
            freighter_center_xz: Vec2::new(-1020.0, 880.0),
            freighter_orbit_radius: 220.0,
            map_center_xz: Vec2::ZERO,
            map_half_extent: 5120.0,
            map_flip_x: true,
            map_flip_z: true,
            confirm_banner_texture: Some("ui/WarChoiceConfirmPanel_map5.png"),
            scene_cell_file: "config/scenecell_map5.json",
            is_beginner_island: false,
        },
        3 => MapWorldSpec {
            map_id: 3,
            // cfg.MultiLanguageCfg 行动基地 [observed]; the Ukrainian name is our own.
            name_en: "Operation Base",
            name_ua: "Оперативна База",
            name_ru: "База операции",
            name_cn: "行动基地",
            short_tag: "Operation Base",
            // Exact ocean plane Y=10.0m from official `mditu_jidi.ab` (`newterrainsea`).
            sea_level_y: 10.0,
            spawn_xz: BASE_SPOT,
            freighter_center_xz: Vec2::new(-1080.0, 740.0),
            freighter_orbit_radius: 220.0,
            map_center_xz: Vec2::new(-2048.0, 2048.0),
            map_half_extent: 2048.0,
            map_flip_x: true,
            map_flip_z: true,
            confirm_banner_texture: Some("ui/WarChoiceConfirmPanel_jidi.png"),
            scene_cell_file: "config/scenecell_jidi.json",
            is_beginner_island: false,
        },
        6 => MapWorldSpec {
            map_id: 6,
            // cfg.MapCfg 6 [observed]; the other languages are our own [designed].
            name_en: "Beginner Island",
            name_ua: "Острів новачка",
            name_ru: "Остров новичка",
            name_cn: "新手引导",
            short_tag: "Beginner Island",
            sea_level_y: 2.05,
            spawn_xz: Vec2::new(3305.0, 910.0),
            freighter_center_xz: Vec2::new(3383.0, 1013.0),
            freighter_orbit_radius: 345.0,
            map_center_xz: Vec2::new(3383.0, 1013.0),
            map_half_extent: 320.0,
            map_flip_x: true,
            map_flip_z: true,
            confirm_banner_texture: None,
            scene_cell_file: "config/scenecell_newbie.json",
            is_beginner_island: true,
        },
        _ => MapWorldSpec {
            map_id: 1,
            name_en: "Civilization Mainland",
            name_ua: "Материк Цивілізації",
            name_ru: "Материк Цивилизации",
            name_cn: "文明大陆",
            short_tag: "Mainland",
            sea_level_y: SEA_LEVEL_Y,
            spawn_xz: Vec2::ZERO,
            freighter_center_xz: Vec2::ZERO,
            freighter_orbit_radius: 420.0,
            map_center_xz: Vec2::ZERO,
            map_half_extent: 5000.0,
            map_flip_x: true,
            map_flip_z: true,
            confirm_banner_texture: Some("ui/WarChoiceConfirmPanel_1.png"),
            scene_cell_file: "config/scenecell.json",
            is_beginner_island: false,
        },
    }
}

/// Size of one horizontal spatial cell in the baked terrain lookup grid (meters).
pub const TERRAIN_CELL_SIZE: f32 = 8.0;

/// How far apart the centres of neighbouring foundations stand: the socket offsets and the
/// 4 m collider of `part/diji_lv1.ab`. Its mesh is 4.2 m across only at the rim strips, which
/// in the original stick 0.1 m into the neighbour.
pub const BUILD_GRID_SIZE: f32 = 4.0;

/// The foundation steps (`dijitaijie_lv1`) stand with their centre this far from the middle of
/// their foundation, at its height [observed socket table of `diji_lv1`].
pub const STEPS_FROM_CENTRE: f32 = 4.55;
/// Half their length, outward from the edge [observed model, z ±2.54].
const STEPS_HALF_LENGTH: f32 = 2.55;
/// How much their treads drop in a metre: 30 degrees [observed model: the treads, and the
/// `step_box` node turned by as much].
const STEPS_DROP: f32 = 0.57735;

/// Vertical height of one building story (`qiangbi_lv1` wall height = 4.0m).
pub const BUILD_STORY_HEIGHT: f32 = 4.0;

/// Water/ocean surface plane matching official `mditu.ab` (`water` / `water_neilushui` at `10.0m`,
/// adjusted to `9.85m` to keep spawn coves dry while submerging coastal reefs & harbors).
pub const SEA_LEVEL_Y: f32 = 9.85;

/// Submersion depth above which player switches from wading into swimming/diving.
pub const WATER_SWIM_DEPTH: f32 = 1.05;
pub const SWIM_FLOAT_DEPTH: f32 = WATER_SWIM_DEPTH + 0.12;

/// Depth in meters below [`SEA_LEVEL_Y`] at `pos` (`0.0` when above water).
#[inline]
pub fn water_depth_at(pos: Vec3) -> f32 {
    (SEA_LEVEL_Y - pos.y).max(0.0)
}

pub fn hand_origin(feet: Vec3, prone: bool, crouch: bool) -> Vec3 {
    feet + Vec3::Y * if prone { 0.38 } else if crouch { 0.9 } else { 1.25 }
}

pub struct PlayerHitbox {
    pub id: u16,
    center: Vec3,
    inverse_yaw: Quat,
    half: Vec3,
    horizontal: bool,
}

impl PlayerHitbox {
    pub fn new(id: u16, feet: Vec3, yaw: f32, prone: bool, crouch: bool, swim: bool) -> Self {
        let (half, height) = if swim { (Vec3::new(0.42, 0.38, 0.85), SWIM_FLOAT_DEPTH - 0.16) }
            else if prone { (Vec3::new(0.4, 0.27, 0.88), 0.27) }
            else if crouch { (Vec3::new(0.42, 0.6, 0.42), 0.6) }
            else { (Vec3::new(0.42, 0.875, 0.42), 0.875) };
        Self { id, center: feet + Vec3::Y * height, inverse_yaw: Quat::from_rotation_y(-yaw), half, horizontal: swim || prone }
    }

    /// Seated character hitbox anchored at the vehicle's `seat_0` cushion (`Bip001` at `y = 0.0`,
    /// thighs `-0.14m` to head top `+0.78m`).
    pub fn new_seated(id: u16, seat_pos: Vec3, yaw: f32) -> Self {
        Self {
            id,
            center: seat_pos + Vec3::Y * 0.32,
            inverse_yaw: Quat::from_rotation_y(-yaw),
            half: Vec3::new(0.38, 0.46, 0.38),
            horizontal: false,
        }
    }

    pub fn body_fraction(&self, point: Vec3) -> f32 {
        let local = self.inverse_yaw * (point - self.center);
        0.5 + 0.5 * if self.horizontal { local.z / self.half.z } else { local.y / self.half.y }
    }

    pub fn center(&self) -> Vec3 {
        self.center
    }

    /// The point of the hitbox nearest to `point`.
    pub fn closest_point(&self, point: Vec3) -> Vec3 {
        let local = self.inverse_yaw * (point - self.center);
        self.center + self.inverse_yaw.inverse() * local.clamp(-self.half, self.half)
    }
}

/// Enumerates Phase 3 & Phase 4 APK building/defense piece families (`cfg.BuildPart.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BuildPieceKind {
    Foundation = 0,
    Wall = 1,
    Roof = 2,
    DoorFrame = 3,
    Door = 4,
    Ramp = 5,
    Workbench = 6,
    Turret = 7,
    Generator = 8,
    Battery = 9,
    ElectricTurret = 10,
    TriangleFoundation = 11,
    HalfWall = 12,
    WindowWall = 13,
    TriangleRoof = 14,
    SlopedRoof = 15,
    LStairs = 16,
    DoubleDoor = 17,
    Fence = 18,
    TerritoryCabinet = 19,
    Furnace = 20,
    RefiningDevice = 21,
    SleepingBag = 22,
    Bed = 23,
}

impl BuildPieceKind {
    pub const ALL: [Self; 24] = [
        Self::Foundation,
        Self::Wall,
        Self::Roof,
        Self::DoorFrame,
        Self::Door,
        Self::Ramp,
        Self::Workbench,
        Self::Turret,
        Self::Generator,
        Self::Battery,
        Self::ElectricTurret,
        Self::TriangleFoundation,
        Self::HalfWall,
        Self::WindowWall,
        Self::TriangleRoof,
        Self::SlopedRoof,
        Self::LStairs,
        Self::DoubleDoor,
        Self::Fence,
        Self::TerritoryCabinet,
        Self::Furnace,
        Self::RefiningDevice,
        Self::SleepingBag,
        Self::Bed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Foundation => "Foundation",
            Self::Wall => "Wall",
            Self::Roof => "Roof/Floor",
            Self::DoorFrame => "Doorframe",
            Self::Door => "Door",
            Self::Ramp => "Stairs/Ramp",
            Self::Workbench => "Workbench",
            Self::Turret => "Auto Turret",
            Self::Generator => "Generator",
            Self::Battery => "Battery Pillar",
            Self::ElectricTurret => "Tesla Turret",
            Self::TriangleFoundation => "Triangle Foundation",
            Self::HalfWall => "Half Wall",
            Self::WindowWall => "Window Wall",
            Self::TriangleRoof => "Triangle Roof",
            Self::SlopedRoof => "Sloped Roof",
            Self::LStairs => "L-Stairs",
            Self::DoubleDoor => "Double Door",
            Self::Fence => "Fence",
            Self::TerritoryCabinet => "Tool Cupboard",
            Self::Furnace => "Furnace",
            Self::RefiningDevice => "Refining Device",
            Self::SleepingBag => "Sleeping Bag",
            Self::Bed => "Bed",
        }
    }

    /// The place on a base that a shape fills, one part to a place; `None` for a device, which
    /// stands anywhere it has room.
    fn place(self) -> Option<PartPlace> {
        Some(match self {
            Self::Foundation | Self::TriangleFoundation => PartPlace::Ground,
            Self::Wall | Self::HalfWall | Self::WindowWall | Self::DoorFrame | Self::Fence => PartPlace::Edge,
            Self::Door | Self::DoubleDoor => PartPlace::Doorway,
            Self::Roof | Self::TriangleRoof | Self::SlopedRoof => PartPlace::Ceiling,
            Self::Ramp => PartPlace::Steps,
            Self::LStairs => PartPlace::Stairs,
            Self::Workbench
            | Self::Turret
            | Self::Generator
            | Self::Battery
            | Self::ElectricTurret
            | Self::TerritoryCabinet
            | Self::Furnace
            | Self::RefiningDevice
            | Self::SleepingBag
            | Self::Bed => return None,
        })
    }

    pub fn glb_stem(self) -> &'static str {
        match self {
            Self::Foundation => "diji_lv1",
            Self::Wall => "qiangbi_lv1",
            Self::Roof => "tianhuaban_lv1",
            Self::DoorFrame => "menkuang_lv1",
            Self::Door => "danshanmen_lv1",
            Self::Ramp => "dijitaijie_lv1",
            Self::Workbench => "gongzuotai_lv1",
            Self::Turret => "jiqiangpaotai_10001",
            Self::Generator => "fadianji",
            Self::Battery => "xudianchizhu_01",
            Self::ElectricTurret => "diancipao_01",
            Self::TriangleFoundation => "sanjiaodiji_lv1",
            Self::HalfWall => "banqiang_lv1",
            Self::WindowWall => "chuanghuqiang_lv1",
            Self::TriangleRoof => "sanjiaotianhuaban_lv1",
            Self::SlopedRoof => "wuding_lv1",
            Self::LStairs => "lxinglouti_lv1",
            Self::DoubleDoor => "shuangshanmen_lv1",
            Self::Fence => "weilan_lv1",
            Self::TerritoryCabinet => "gongjugui01",
            Self::Furnace => "xiaoronglu_1",
            // [observed cfg.BuildPart 26570 model]
            Self::RefiningDevice => "jinlianzhuangzhi_01",
            // The meshes that the prefabs of cfg.BuildPart 26022 and 26030 name.
            Self::SleepingBag => "component_shuidai_10001",
            Self::Bed => "component_danrenchuang",
        }
    }

    /// What the scene of [`Self::glb_stem`] is spawned under: the bed's node has a scale of 100
    /// that its vertices, already metres, do not want.
    pub fn model_scale(self) -> f32 {
        match self {
            Self::Bed => 0.01,
            _ => 1.0,
        }
    }

    /// Half-extents `(hx, hy, hz)` in local piece coordinates (`+Z` forward, `+Y` up).
    pub fn local_half_extents(self) -> Vec3 {
        match self {
            Self::Foundation | Self::TriangleFoundation => Vec3::new(2.0, 2.0, 2.0),
            // [designed] Walls, fences and ceilings stay as wide as the rims, not the original's
            // 4 m: a base that was saved 4.2 m apart keeps no slit between them for shots.
            Self::Wall | Self::DoorFrame | Self::WindowWall => Vec3::new(2.1, 2.0, 0.24),
            Self::HalfWall => Vec3::new(2.1, 1.0, 0.24),
            Self::Fence => Vec3::new(2.1, 0.7, 0.22),
            Self::Door => Vec3::new(1.05, 1.95, 0.18),
            Self::DoubleDoor => Vec3::new(1.5, 1.95, 0.18),
            Self::Roof | Self::TriangleRoof => Vec3::new(2.1, 0.24, 2.1),
            Self::SlopedRoof => Vec3::new(2.1, 1.4, 2.1),
            Self::Ramp => Vec3::new(2.0, 2.0, STEPS_HALF_LENGTH),
            Self::LStairs => Vec3::new(2.0, 2.0, 2.0),
            Self::Workbench => Vec3::new(1.05, 0.70, 0.55),
            Self::Turret => Vec3::new(0.85, 0.95, 0.85),
            Self::Generator => Vec3::new(0.85, 0.85, 0.95),
            Self::Battery => Vec3::new(0.60, 1.05, 0.60),
            Self::ElectricTurret => Vec3::new(0.95, 1.15, 0.95),
            Self::TerritoryCabinet => Vec3::new(0.75, 1.05, 0.55),
            Self::Furnace => Vec3::new(0.85, 0.95, 0.85),
            // From the bounds of the model.
            Self::RefiningDevice => Vec3::new(0.9, 0.87, 0.72),
            // The colliders of the prefabs part/shuidai01.ab and part/danrenchuang.ab.
            Self::SleepingBag => Vec3::new(1.21, 0.08, 0.45),
            Self::Bed => Vec3::new(1.3, 0.415, 0.75),
        }
    }
}

/// What one part of a base stands in the way of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PartPlace {
    Ground,
    Edge,
    Doorway,
    Ceiling,
    Steps,
    Stairs,
}

/// Authoritative placed structure state replicated across clients.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicatedStructure {
    pub id: u32,
    pub owner_id: u16,
    pub kind: BuildPieceKind,
    pub tier: u8,
    pub pos: Vec3,
    /// Its heading in whole degrees, below 360.
    pub yaw_deg: u16,
    pub hp: u16,
    pub max_hp: u16,
    pub is_open: bool,
}

impl ReplicatedStructure {
    /// A closed part of this shape that is not yet built, to ask where it would stand.
    pub fn shape(kind: BuildPieceKind, pos: Vec3, yaw_deg: u16) -> Self {
        Self { id: 0, owner_id: 0, kind, tier: 1, pos, yaw_deg, hp: 1, max_hp: 1, is_open: false }
    }

    /// Whether it is a device, which stands anywhere it has room, and no part of the shell of
    /// a base.
    pub(crate) fn is_device(&self) -> bool {
        self.kind.place().is_none()
    }

    /// [designed] Whether the device reaches into what is solid of a foundation, wall, door or
    /// ceiling. Touching does not count, nor does a door's being open.
    fn pokes_into(&self, part: &Self) -> bool {
        let (mut min, max) = self.world_aabb();
        // The box of a device starts a little below the floor it stands on, and the top of a
        // ceiling is 0.06 m above where one stands on it.
        min.y = self.pos.y + 0.1;
        let (low, high) = part.world_aabb();
        let slack = Vec3::splat(0.05);
        let meets = |(low, high): (Vec3, Vec3)| (min + slack).cmplt(high).all() && (low + slack).cmplt(max).all();
        match part.kind {
            BuildPieceKind::DoorFrame => part.doorframe_sides().into_iter().any(meets),
            _ => meets((low, high)),
        }
    }

    /// The boxes of a doorframe on both sides of the way through it.
    fn doorframe_sides(&self) -> [(Vec3, Vec3); 2] {
        let (min, max) = self.world_aabb();
        // The doorway is cut out of the width, which an odd turn lays along z.
        let across = if self.quarter_turned() { 2 } else { 0 };
        let (mut low_max, mut high_min) = (max, min);
        low_max[across] = self.pos[across] - DOORWAY_HALF;
        high_min[across] = self.pos[across] + DOORWAY_HALF;
        [(min, low_max), (high_min, max)]
    }

    /// [designed] Whether the two cannot both stand: two parts that fill one place at one spot,
    /// two devices whose boxes run into each other, or a device that reaches into a foundation,
    /// wall, door or ceiling.
    pub fn overlaps(&self, other: &Self) -> bool {
        // Boxes that only touch do not count.
        let boxes_meet = || {
            let ((min, max), (other_min, other_max)) = (self.world_aabb(), other.world_aabb());
            let slack = Vec3::splat(0.05);
            (min + slack).cmplt(other_max).all() && (other_min + slack).cmplt(max).all()
        };
        match (self.kind.place(), other.kind.place()) {
            // Foundations and steps share the ground: they may touch and no more.
            (Some(PartPlace::Steps | PartPlace::Ground), Some(PartPlace::Steps | PartPlace::Ground))
            | (None, None) => boxes_meet(),
            (Some(a), Some(b)) => a == b && self.pos.distance_squared(other.pos) < 0.36,
            // Steps and stairs are stood within.
            (None, Some(PartPlace::Ground | PartPlace::Edge | PartPlace::Doorway | PartPlace::Ceiling)) => self.pokes_into(other),
            (Some(PartPlace::Ground | PartPlace::Edge | PartPlace::Doorway | PartPlace::Ceiling), None) => other.pokes_into(self),
            _ => false,
        }
    }

    /// Whether the part's sides push out a player whose feet are at `feet`. The push takes
    /// him to the nearest face, which for one against a wall can be beyond the wall, so no
    /// part is put where it would push somebody.
    pub fn pushes_player(&self, feet: Vec3) -> bool {
        let blocks = match self.kind {
            BuildPieceKind::Door | BuildPieceKind::DoubleDoor => !self.is_open,
            BuildPieceKind::DoorFrame => {
                // Keep side pillars solid while allowing center doorway passage.
                let inv = Quat::from_rotation_y(-self.yaw_radians());
                let local = inv * (Vec3::new(feet.x, 0.0, feet.z) - Vec3::new(self.pos.x, 0.0, self.pos.z));
                local.x.abs() > DOORWAY_HALF
            }
            BuildPieceKind::Wall
            | BuildPieceKind::HalfWall
            | BuildPieceKind::WindowWall
            | BuildPieceKind::Fence
            | BuildPieceKind::Workbench
            | BuildPieceKind::Turret
            | BuildPieceKind::ElectricTurret
            | BuildPieceKind::TerritoryCabinet
            | BuildPieceKind::Furnace
            | BuildPieceKind::RefiningDevice
            // The bag lies too flat to be in anybody's way.
            | BuildPieceKind::Bed => true,
            _ => false,
        };
        let (min, max) = self.world_aabb();
        blocks
            && feet.y + 1.65 >= min.y
            && feet.y <= max.y - 0.15
            && feet.xz().distance_squared(feet.xz().clamp(min.xz(), max.xz())) < PLAYER_RADIUS * PLAYER_RADIUS
    }

    /// [designed] Whether the part stands in the way of a walking monster of this size whose
    /// feet are at `feet`. It is what stops a player, and a foundation too high to step onto,
    /// as a monster does not jump. One too wide for a doorway is stopped by the whole frame.
    pub(crate) fn in_monsters_way(&self, feet: Vec3, radius: f32, height: f32) -> bool {
        let (min, max) = self.world_aabb();
        let stops = match self.kind {
            BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => max.y - feet.y > MONSTER_STEP_UP,
            BuildPieceKind::DoorFrame => {
                let across = if self.quarter_turned() { 2 } else { 0 };
                radius > DOORWAY_HALF || (feet[across] - self.pos[across]).abs() > DOORWAY_HALF
            }
            BuildPieceKind::Door | BuildPieceKind::DoubleDoor => !self.is_open,
            BuildPieceKind::Wall
            | BuildPieceKind::HalfWall
            | BuildPieceKind::WindowWall
            | BuildPieceKind::Fence
            | BuildPieceKind::Workbench
            | BuildPieceKind::Turret
            | BuildPieceKind::ElectricTurret
            | BuildPieceKind::TerritoryCabinet
            | BuildPieceKind::Furnace
            | BuildPieceKind::RefiningDevice
            | BuildPieceKind::Bed => true,
            _ => false,
        };
        stops
            && feet.y + height >= min.y
            && feet.y <= max.y - 0.15
            && feet.xz().distance_squared(feet.xz().clamp(min.xz(), max.xz())) < radius * radius
    }

    /// [designed] Whether the part stops a monster on its way from `from` to `to`. One that
    /// already stands into it, as when it was built there, is let out and not farther in.
    pub(crate) fn bars_monster(&self, from: Vec3, to: Vec3, radius: f32, height: f32) -> bool {
        if !self.in_monsters_way(Vec3::new(to.x, from.y, to.z), radius, height) {
            return false;
        }
        let (min, max) = self.world_aabb();
        let (middle, half) = (((min + max) * 0.5).xz(), ((max - min) * 0.5).xz());
        let off_middle = |at: Vec3| ((at.xz() - middle).abs() / half).max_element();
        !self.in_monsters_way(from, radius, height) || off_middle(to) <= off_middle(from)
    }

    /// Whether `point` is inside what is solid of the part: not an open door, nor the way
    /// through a doorframe, nor the steps, stairs and sloped roof that one stands within.
    fn fills(&self, point: Vec3) -> bool {
        let (min, max) = self.world_aabb();
        point.clamp(min, max) == point
            && match self.kind {
                BuildPieceKind::Door | BuildPieceKind::DoubleDoor => !self.is_open,
                BuildPieceKind::DoorFrame => {
                    let across = if self.quarter_turned() { 2 } else { 0 };
                    (point[across] - self.pos[across]).abs() > DOORWAY_HALF
                }
                BuildPieceKind::Ramp | BuildPieceKind::LStairs | BuildPieceKind::SlopedRoof => false,
                _ => true,
            }
    }

    /// Where a ray from `origin` along `dir` first meets what is solid of the part: nothing of
    /// an open door, and of a doorframe its two sides.
    pub fn ray_hit(&self, origin: Vec3, dir: Vec3) -> Option<(f32, Vec3)> {
        let (min, max) = self.world_aabb();
        match self.kind {
            BuildPieceKind::Door | BuildPieceKind::DoubleDoor if self.is_open => None,
            BuildPieceKind::DoorFrame => {
                self.doorframe_sides()
                    .into_iter()
                    .filter_map(|(min, max)| ray_aabb_intersect(origin, dir, min, max))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
            }
            _ => ray_aabb_intersect(origin, dir, min, max),
        }
    }

    /// Whether the part is between a hand at `from` and `to`, within `reach` of the hand.
    pub(crate) fn screens(&self, from: Vec3, to: Vec3, reach: f32) -> bool {
        let crossed = self.ray_hit(from, (to - from).normalize_or_zero()).is_some_and(|(t, _)| t <= reach);
        crossed
            && match self.kind {
                // One stands and lies on these, inside their boxes.
                BuildPieceKind::Ramp | BuildPieceKind::LStairs | BuildPieceKind::SlopedRoof => {
                    let (min, max) = self.world_aabb();
                    [from, to].into_iter().all(|end| end.clamp(min, max) != end)
                }
                _ => true,
            }
    }

    pub fn yaw_radians(&self) -> f32 {
        f32::from(self.yaw_deg).to_radians()
    }

    /// Whether its width lies along z.
    fn quarter_turned(&self) -> bool {
        (self.yaw_deg + 45) / 90 % 2 == 1
    }

    /// The kind the production queue knows the structure by, if it is a workbench, a furnace
    /// or a refining device.
    pub fn facility_kind(&self) -> Option<i32> {
        match self.kind {
            BuildPieceKind::Workbench => Some(WORKBENCH_FACILITY_KIND),
            BuildPieceKind::Furnace => Some(FURNACE_FACILITY_KIND),
            BuildPieceKind::RefiningDevice => Some(REFINER_FACILITY_KIND),
            _ => None,
        }
    }

    /// What the structure is to the production queue of a player at `from`: a facility within
    /// 4.5 m, the `BuildManager.AimDis` of the original.
    pub fn craft_access(&self, from: Vec3) -> Option<WorkbenchAccess> {
        let kind = self.facility_kind()?;
        (self.hp > 0 && self.pos.distance_squared(from) <= 4.5 * 4.5).then(|| WorkbenchAccess {
            facility_id: i64::from(self.id),
            kind,
            level: i32::from(self.tier),
        })
    }

    pub fn top_walkable_y(&self, x: f32, z: f32) -> Option<f32> {
        let inv_rot = Quat::from_rotation_y(-self.yaw_radians());
        let local = inv_rot * (Vec3::new(x, 0.0, z) - Vec3::new(self.pos.x, 0.0, self.pos.z));
        let half = self.kind.local_half_extents();
        if local.x.abs() > half.x + 0.15 || local.z.abs() > half.z + 0.15 {
            return None;
        }
        match self.kind {
            BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => {
                Some(self.pos.y + 2.0)
            }
            BuildPieceKind::Roof | BuildPieceKind::TriangleRoof => Some(self.pos.y + 0.18),
            BuildPieceKind::Ramp => {
                // From the deck of the foundation at local -z down and outward.
                let run = (local.z + STEPS_HALF_LENGTH).clamp(0.0, 2.0 * STEPS_HALF_LENGTH);
                Some(self.pos.y + 2.0 - run * STEPS_DROP)
            }
            BuildPieceKind::LStairs => {
                // Smoothly slopes up from y + 0.0 at z = -2.0 to y + 4.0 at z = +2.0.
                let t = ((local.z + 2.0) / 4.0).clamp(0.0, 1.0);
                Some(self.pos.y + t * BUILD_STORY_HEIGHT)
            }
            BuildPieceKind::SlopedRoof => {
                let t = ((local.z + 2.1) / 4.2).clamp(0.0, 1.0);
                Some(self.pos.y + t * 2.4)
            }
            _ => None,
        }
    }

    pub fn world_aabb(&self) -> (Vec3, Vec3) {
        let half = self.kind.local_half_extents();
        let rotated_half = if self.quarter_turned() {
            Vec3::new(half.z, half.y, half.x)
        } else {
            half
        };
        let center = match self.kind {
            BuildPieceKind::Wall
            | BuildPieceKind::HalfWall
            | BuildPieceKind::WindowWall
            | BuildPieceKind::Fence
            | BuildPieceKind::DoorFrame
            | BuildPieceKind::Door
            | BuildPieceKind::DoubleDoor
            | BuildPieceKind::SleepingBag
            | BuildPieceKind::Bed => self.pos + Vec3::new(0.0, half.y, 0.0),
            BuildPieceKind::Foundation
            | BuildPieceKind::TriangleFoundation
            | BuildPieceKind::Roof
            | BuildPieceKind::TriangleRoof
            | BuildPieceKind::Ramp => self.pos,
            BuildPieceKind::LStairs
            | BuildPieceKind::SlopedRoof
            | BuildPieceKind::Workbench
            | BuildPieceKind::Turret
            | BuildPieceKind::Generator
            | BuildPieceKind::Battery
            | BuildPieceKind::ElectricTurret
            | BuildPieceKind::TerritoryCabinet
            | BuildPieceKind::Furnace
            | BuildPieceKind::RefiningDevice => self.pos + Vec3::new(0.0, half.y * 0.75, 0.0),
        };
        (center - rotated_half, center + rotated_half)
    }
}

/// A kind of loot box or barrel.
#[derive(Debug, PartialEq)]
pub struct LootBoxSpec {
    /// The `cfg.BoxCfg` row: its name, HP and the effect and sound of breaking.
    pub box_id: i32,
    /// The `cfg.DropItemCfg` table. BoxCfg has no drop field; the order and the
    /// contents of 2501..2508 agree with BoxCfg 20001..20008 [inferred].
    pub drop_id: i32,
    pub model: &'static str,
    /// From the bounds of the model.
    pub radius: f32,
    pub height: f32,
    /// [designed] Battle exp for breaking it: the videos show +300 once, and
    /// BoxCfg has no exp field.
    pub exp: u32,
}

macro_rules! loot_box {
    ($box_id:expr, $drop_id:expr, $stem:literal, $radius:expr, $height:expr, $exp:expr) => {
        LootBoxSpec {
            box_id: $box_id,
            drop_id: $drop_id,
            model: concat!("world_prefabs/", $stem, ".glb"),
            radius: $radius,
            height: $height,
            exp: $exp,
        }
    };
}

pub const LOOT_BOXES: [LootBoxSpec; 8] = [
    loot_box!(20001, 2501, "perfab_lanyoutong_01", 0.30, 0.93, 50),
    loot_box!(20002, 2502, "perfab_huangyoutong_01", 0.30, 0.93, 50),
    loot_box!(20003, 2503, "perfab_poxiangzi_01", 0.45, 0.69, 50),
    loot_box!(20004, 2504, "perfab_bujixiang_01", 0.51, 1.01, 50),
    loot_box!(20005, 2505, "perfab_danyaoxiang_01", 0.70, 0.63, 300),
    loot_box!(20006, 2506, "perfab_hongyoutong_01", 0.30, 0.93, 50),
    loot_box!(20007, 2507, "perfab_gaojidanyaoxiang_01", 0.70, 0.54, 300),
    loot_box!(20008, 2508, "perfab_shipinxiang_01", 0.40, 0.47, 50),
];

/// Harvestable island resource node category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceNodeKind {
    PineTree,
    PalmTree,
    StoneOre,
    IronOre,
    SulfurOre,
    TitaniumOre,
    EnergyOre,
    CopperOre,
    Nettle,
    Berry,
    Mushroom,
    Coral,
    /// An index into [`LOOT_BOXES`].
    LootBox(u8),
    /// A super ore that a detector made of an ore node, by its `cfg.MineCfg` row. It is
    /// no kind of the generated nodes.
    SuperOre(u16),
    /// A tree of the map's scene objects, which is what draws it, with the radius and the
    /// height of its trunk in decimetres.
    MapTree(u8, u8),
    /// A cactus of the map's scene objects, cut as a tree is (cfg.TreeCfg 18-22), with the
    /// radius and the height of its stems in decimetres.
    MapCactus(u8, u8),
}

/// [observed cfg.TreeCfg] The HP of every tree row.
const TREE_HP: u16 = 300;
/// [designed] One hit picks a plant: `cfg.CutPlantCfg` has no HP.
const PLANT_HP: u16 = 1;

/// Every kind of node but the boxes of [`LOOT_BOXES`].
pub const RESOURCE_KINDS: [ResourceNodeKind; 12] = [
    ResourceNodeKind::PineTree,
    ResourceNodeKind::PalmTree,
    ResourceNodeKind::StoneOre,
    ResourceNodeKind::IronOre,
    ResourceNodeKind::SulfurOre,
    ResourceNodeKind::TitaniumOre,
    ResourceNodeKind::EnergyOre,
    ResourceNodeKind::CopperOre,
    ResourceNodeKind::Nettle,
    ResourceNodeKind::Berry,
    ResourceNodeKind::Mushroom,
    ResourceNodeKind::Coral,
];

impl ResourceNodeKind {
    pub fn loot_box(self) -> Option<&'static LootBoxSpec> {
        match self {
            Self::LootBox(index) => LOOT_BOXES.get(usize::from(index)),
            _ => None,
        }
    }

    /// The `cfg.MineCfg` row of an ore node [observed names].
    pub fn mine_id(self) -> Option<i32> {
        match self {
            Self::StoneOre => Some(10001),
            Self::IronOre => Some(10005),
            Self::SulfurOre => Some(10003),
            Self::TitaniumOre => Some(10011),
            Self::EnergyOre => Some(10010),
            Self::CopperOre => Some(10006),
            Self::SuperOre(row) => Some(i32::from(row)),
            _ => None,
        }
    }

    /// The super ore a detector makes of this node, by `cfg.SuperMineCfg` [observed].
    pub fn super_ore(self) -> Option<Self> {
        if matches!(self, Self::SuperOre(_)) {
            return None;
        }
        let tables = GameTables::shared();
        let row = tables.super_mines.iter().find(|row| Some(row.id) == self.mine_id())?;
        u16::try_from(row.after_id).ok().map(Self::SuperOre)
    }

    /// The ore a super ore was made from, which its tool, yield and model follow; any
    /// other node is its own.
    pub fn base_ore(self) -> Self {
        if !matches!(self, Self::SuperOre(_)) {
            return self;
        }
        [Self::StoneOre, Self::IronOre, Self::SulfurOre, Self::TitaniumOre, Self::EnergyOre]
            .into_iter()
            .find(|ore| ore.super_ore() == Some(self))
            .unwrap_or(Self::StoneOre)
    }

    /// The `cfg.CutPlantCfg` row of a wild plant [observed].
    pub fn plant_id(self) -> Option<i32> {
        match self {
            Self::Mushroom => Some(1),
            Self::Nettle => Some(3),
            Self::Berry => Some(5),
            Self::Coral => Some(21),
            _ => None,
        }
    }

    /// The `cfg.EffectCfg` row that a hit on the node shows: wood chips (14) off a tree or
    /// a plant, stone debris (15) off an ore, sparks (6) off a box or barrel. [designed]
    pub fn hit_effect(self) -> i32 {
        if self.mine_id().is_some() {
            15
        } else if self.is_tree() || self.plant_id().is_some() {
            14
        } else {
            6
        }
    }

    pub fn is_tree(self) -> bool {
        matches!(self, Self::PineTree | Self::PalmTree | Self::MapTree(..) | Self::MapCactus(..))
    }

    /// Whether the node stands as one of the map's scene objects, which draws it.
    pub fn is_scene(self) -> bool {
        matches!(self, Self::MapTree(..) | Self::MapCactus(..))
    }

    /// A player walks through a plant.
    pub fn blocks_movement(self) -> bool {
        self.plant_id().is_none()
    }

    /// Whether the model comes with meshes that are not its body, such as a shadow proxy.
    pub fn has_helper_meshes(self) -> bool {
        self.mine_id().is_some() || self.loot_box().is_some()
    }

    /// Ores, plants and boxes are named by their cfg rows, in the language of `l10n`.
    pub fn label(self, l10n: &LocalizationDb) -> String {
        match self {
            Self::PineTree => "Pine Tree".to_owned(),
            Self::PalmTree => "Palm Tree".to_owned(),
            Self::MapTree(..) => "Tree".to_owned(),
            Self::MapCactus(..) => "Cactus".to_owned(),
            Self::StoneOre
            | Self::IronOre
            | Self::SulfurOre
            | Self::TitaniumOre
            | Self::EnergyOre
            | Self::CopperOre
            | Self::SuperOre(_) => {
                let tables = GameTables::shared();
                let row = tables.mines.iter().find(|row| Some(row.id) == self.mine_id());
                row.map_or_else(|| "Ore".to_owned(), |row| l10n.tr(&row.name).to_owned())
            }
            Self::Nettle | Self::Berry | Self::Mushroom | Self::Coral => {
                let tables = GameTables::shared();
                let row = tables.cut_plants.iter().find(|row| Some(row.id) == self.plant_id());
                row.map_or_else(|| "Plant".to_owned(), |row| l10n.tr(&row.name).to_owned())
            }
            Self::LootBox(_) => {
                let tables = GameTables::shared();
                let row = self
                    .loot_box()
                    .and_then(|spec| tables.boxes.iter().find(|row| row.id == spec.box_id));
                row.map_or_else(|| "Loot Box".to_owned(), |row| l10n.tr(&row.name).to_owned())
            }
        }
    }

    pub fn glb_asset_path(self) -> &'static str {
        match self {
            Self::PineTree => "world_prefabs/tree_tongyongshu_02.glb",
            Self::PalmTree => "world_prefabs/tree_yezishu_01.glb",
            // Never loaded: the scene draws each tree with its own model.
            Self::MapTree(..) => "world_prefabs/tree_songshu_01.glb",
            Self::MapCactus(..) => "world_prefabs/plant_xianrenzhang_01.glb",
            Self::StoneOre => "world_prefabs/ore_yanshikuang_01.glb",
            Self::IronOre => "world_prefabs/ore_tiekuang_01.glb",
            Self::SulfurOre => "world_prefabs/ore_liuhuangkuang_01.glb",
            Self::TitaniumOre => "world_prefabs/ore_taikuang_01.glb",
            Self::EnergyOre => "world_prefabs/ore_nengliangkuang_01.glb",
            Self::CopperOre => "world_prefabs/ore_tongkuang_01.glb",
            Self::SuperOre(_) => match self.base_ore() {
                Self::IronOre => "world_prefabs/ore_chaojitiekuang_01.glb",
                Self::SulfurOre => "world_prefabs/ore_chaojiliuhuangkuang_01.glb",
                Self::TitaniumOre => "world_prefabs/ore_chaojitaihejinkuang_01.glb",
                Self::EnergyOre => "world_prefabs/ore_chaojinengliangkuang_01.glb",
                _ => "world_prefabs/ore_chaojiyanshikuang_01.glb",
            },
            Self::Nettle => "world_prefabs/plant_mianhua_01.glb",
            Self::Berry => "world_prefabs/plant_yeguo_01.glb",
            Self::Mushroom => "world_prefabs/plant_mogu_01.glb",
            Self::Coral => "world_prefabs/project_shanhucong01.glb",
            Self::LootBox(_) => self.loot_box().map_or(LOOT_BOXES[0].model, |spec| spec.model),
        }
    }

    pub fn collider_radius(self) -> f32 {
        match self {
            Self::PineTree | Self::PalmTree => 0.75,
            Self::MapTree(radius, _) | Self::MapCactus(radius, _) => f32::from(radius) * 0.1,
            // From the bounds of the models.
            Self::StoneOre
            | Self::IronOre
            | Self::SulfurOre
            | Self::TitaniumOre
            | Self::EnergyOre
            | Self::CopperOre => 0.9,
            Self::SuperOre(_) => 1.7,
            Self::Nettle | Self::Berry => 0.5,
            Self::Mushroom => 0.3,
            Self::Coral => 1.4,
            Self::LootBox(_) => self.loot_box().map_or(0.5, |spec| spec.radius),
        }
    }

    pub fn collider_height(self) -> f32 {
        match self {
            Self::PineTree | Self::PalmTree => 4.2,
            Self::MapTree(_, height) | Self::MapCactus(_, height) => f32::from(height) * 0.1,
            Self::StoneOre
            | Self::IronOre
            | Self::SulfurOre
            | Self::TitaniumOre
            | Self::EnergyOre
            | Self::CopperOre => 1.6,
            Self::SuperOre(_) => 2.8,
            Self::Nettle | Self::Berry => 0.9,
            Self::Mushroom => 0.35,
            Self::Coral => 1.5,
            Self::LootBox(_) => self.loot_box().map_or(1.0, |spec| spec.height),
        }
    }

    pub fn max_hp(self) -> u16 {
        match self {
            Self::PineTree | Self::PalmTree | Self::MapTree(..) | Self::MapCactus(..) => TREE_HP,
            Self::Nettle | Self::Berry | Self::Mushroom | Self::Coral => PLANT_HP,
            Self::StoneOre
            | Self::IronOre
            | Self::SulfurOre
            | Self::TitaniumOre
            | Self::EnergyOre
            | Self::CopperOre
            | Self::SuperOre(_) => {
                let tables = GameTables::shared();
                let row = tables.mines.iter().find(|row| Some(row.id) == self.mine_id());
                row.map_or(1, |row| row.hp.clamp(1, i32::from(u16::MAX)) as u16)
            }
            Self::LootBox(_) => {
                let tables = GameTables::shared();
                let row = self
                    .loot_box()
                    .and_then(|spec| tables.boxes.iter().find(|row| row.id == spec.box_id));
                row.map_or(1, |row| row.hp.clamp(1, i32::from(u16::MAX)) as u16)
            }
        }
    }
}

/// Body class of a monster: its geometry, model and behaviour. The row of the monster tables that
/// gives its HP, speed and damage is `ReplicatedEnemy::cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EnemyKind {
    Infected = 0,
    ArmoredInfected = 1,
    PortBossMech = 2,
    BossHelicopter = 3,
    BossTank = 4,
}

impl EnemyKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Infected => "Infected Stalker",
            Self::ArmoredInfected => "Riot Enforcer",
            Self::PortBossMech => "Port War-Mech X",
            Self::BossHelicopter => "Armed Helicopter Boss",
            Self::BossTank => "Armed Tank Boss",
        }
    }

    pub fn glb_stem(self) -> &'static str {
        match self {
            // The bodies cfg.MonsterCfg 1000 and 1004 name, `sim::ids::monster_ref`'s rows.
            Self::Infected => "npc_js_1",
            Self::ArmoredInfected => "npc_js_6",
            Self::PortBossMech => "boss_gangkoushouling_01",
            Self::BossHelicopter => "npc_wuzhuangzhishengji_1",
            Self::BossTank => "npc_boss_1",
        }
    }

    pub fn damaged_glb_stem(self) -> Option<&'static str> {
        match self {
            Self::BossHelicopter => Some("npc_wuzhuangzhishengji_1_posun"),
            Self::BossTank => Some("npc_boss_1_posun"),
            _ => None,
        }
    }

    pub fn is_world_boss(self) -> bool {
        matches!(
            self,
            Self::PortBossMech | Self::BossHelicopter | Self::BossTank
        )
    }

    pub fn is_airborne(self) -> bool {
        matches!(self, Self::BossHelicopter)
    }

    /// How long a swing of the monster's body lasts: its `attack01` clip [observed
    /// `npc_js_1.ab`, `npc_js_6.ab`]. A boss fires instead, which shows as a flash.
    pub fn attack_clip_secs(self) -> Option<f32> {
        match self {
            Self::Infected => Some(1.333),
            Self::ArmoredInfected => Some(1.4),
            Self::PortBossMech | Self::BossHelicopter | Self::BossTank => None,
        }
    }

    /// [designed] The boxes that shots, blows and blasts meet.
    pub fn collider_radius(self) -> f32 {
        match self {
            Self::Infected | Self::ArmoredInfected => 0.50,
            Self::PortBossMech => 1.35,
            Self::BossHelicopter => 2.60,
            Self::BossTank => 2.50,
        }
    }

    pub fn collider_height(self) -> f32 {
        match self {
            Self::Infected | Self::ArmoredInfected => 1.85,
            Self::PortBossMech => 3.60,
            Self::BossHelicopter => 3.80,
            Self::BossTank => 3.50,
        }
    }
}

/// Authoritative replicated Phase 4 AI monster or World Boss (`PortBossMech`, `BossHelicopter`, `BossTank`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicatedEnemy {
    pub id: u16,
    /// The row of the monster tables.
    pub(crate) cfg: MonsterRef,
    pub kind: EnemyKind,
    pub pos: Vec3,
    pub home_pos: Vec3,
    pub yaw: f32,
    pub is_moving: bool,
    pub is_attacking: bool,
    pub smoke: bool,
    pub burning: bool,
    pub crashed: bool,
    pub rocket_salvo: bool,
    /// Boss machine-gun mount fired this cycle (replicated independently from
    /// `rocket_salvo` so MG tracers keep their native cadence).
    pub machine_gun_salvo: bool,
    pub hp: u32,
    pub max_hp: u32,
    pub attack_cooldown: f32,
    /// Independent bazooka/laser mount cooldown from `cfg.GunCfg`/`cfg.ThrowCfg`.
    pub bazooka_cooldown: f32,
    /// Short server-only "weapon just fired" window replicated through `is_attacking`.
    /// Boss MG cooldowns (80–140 ms) are shorter than the old 1.05 s heuristic, so without
    /// this flash flag clients never saw boss machine-gun tracers.
    pub attack_flash: f32,
    /// Independent bazooka/laser "just fired" window.
    pub bazooka_flash: f32,
    pub respawn_secs: f32,
}

impl ReplicatedEnemy {
    /// The box that rays and blasts meet.
    pub fn aabb(&self) -> (Vec3, Vec3) {
        let r = self.kind.collider_radius();
        let h = self.kind.collider_height();
        (self.pos + Vec3::new(-r, 0.0, -r), self.pos + Vec3::new(r, h, r))
    }

    pub fn center(&self) -> Vec3 {
        let (min, max) = self.aabb();
        (min + max) * 0.5
    }

    /// The height of `point` on the box: 0 at the feet, 1 at the top.
    pub fn body_fraction(&self, point: Vec3) -> f32 {
        let (min, max) = self.aabb();
        (point.y - min.y) / (max.y - min.y)
    }

    pub fn closest_point(&self, point: Vec3) -> Vec3 {
        let (min, max) = self.aabb();
        point.clamp(min, max)
    }
}

impl ReplicatedEnemy {
    /// A whole, standing monster of one row of the four monster tables; `None` without a row.
    /// Every monster is built here.
    pub(crate) fn spawn(tables: &GameTables, id: u16, cfg: MonsterRef, pos: Vec3, yaw: f32) -> Option<Self> {
        let kind = enemy_from_ref(cfg)?;
        let hp = monster_hp(cfg, tables)?;
        Some(Self {
            id,
            cfg,
            kind,
            pos,
            home_pos: pos,
            yaw,
            is_moving: false,
            is_attacking: false,
            smoke: false,
            burning: false,
            crashed: false,
            rocket_salvo: false,
            machine_gun_salvo: false,
            hp,
            max_hp: hp,
            attack_cooldown: 0.0,
            bazooka_cooldown: 0.0,
            attack_flash: 0.0,
            bazooka_flash: 0.0,
            respawn_secs: 0.0,
        })
    }
}

/// Phase 4 loot bag / air-drop crate archetype (`cfg.AirDropBoxCfg.json` & `cfg.DropItemCfg.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LootDropKind {
    DropSack = 0,
    NormalCrate = 1,
    SeniorCrate = 2,
    /// What a dead player carried. Nothing makes one yet.
    DeathBox = 3,
}

impl LootDropKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::DropSack,
            1 => Self::NormalCrate,
            3 => Self::DeathBox,
            _ => Self::SeniorCrate,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DropSack => "Field Loot Bag",
            Self::NormalCrate => "Supply Drop",
            Self::SeniorCrate => "Senior War Crate",
            Self::DeathBox => "Death Box",
        }
    }

    pub fn glb_stem(self) -> &'static str {
        match self {
            // [DESIGNED] a death box looks like a sack for now.
            Self::DropSack | Self::DeathBox => "wupin_madai_low",
            // [observed cfg.AirDropBoxCfg] `model` of rows 2 and 20, which the two crates are.
            Self::NormalCrate | Self::SeniorCrate => "project_wuzixiang_xiao",
        }
    }
}

/// Replicated loot drop entity on the island. The server alone holds what is in it.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicatedLootDrop {
    pub id: u16,
    pub kind: LootDropKind,
    pub pos: Vec3,
    /// What lies in it, as (item id, count) stacks.
    pub stacks: Vec<(i32, i32)>,
    /// The `cfg.DropItemCfg` table a crate rolls when it is first opened; 0 = none.
    pub table_id: i32,
    /// How long the crate stays locked.
    pub unlock_secs: f32,
    /// A player threw it away: these have their own room among the drops.
    pub discarded: bool,
    /// A broken box left it: these have their own room too.
    pub box_pile: bool,
    pub ttl_secs: f32,
    /// The account whose death box this is; the server's, never replicated.
    pub owner: Option<String>,
}

/// Replicated resource node (`ServerWorld` -> all clients).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicatedResourceNode {
    pub id: u16,
    pub kind: ResourceNodeKind,
    pub pos: Vec3,
    pub yaw: f32,
    pub hp: u16,
    pub max_hp: u16,
    pub respawn_secs: f32,
}

impl ReplicatedResourceNode {
    /// The point of the node's box nearest to `point`.
    pub fn closest_point(&self, point: Vec3) -> Vec3 {
        let r = self.kind.collider_radius();
        let h = self.kind.collider_height();
        point.clamp(self.pos + Vec3::new(-r, 0.0, -r), self.pos + Vec3::new(r, h, r))
    }
}

/// The side of a cell of [`NodeField`]'s grid.
const NODE_CELL_M: f32 = 16.0;
/// More than half the width of any node's box.
const NODE_REACH_M: f32 = 4.0;

/// The resource nodes of a map, with a grid over where they stand: a map holds tens of
/// thousands of trees, so what looks for a node at a place asks the grid. A node does not
/// move, as the grid is built from where it stands.
#[derive(Debug, Clone, Default)]
pub struct NodeField {
    nodes: Vec<ReplicatedResourceNode>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

fn node_cell(at: Vec2) -> (i32, i32) {
    ((at.x / NODE_CELL_M).floor() as i32, (at.y / NODE_CELL_M).floor() as i32)
}

impl NodeField {
    fn in_cells(&self, low: (i32, i32), high: (i32, i32)) -> impl Iterator<Item = ((i32, i32), &Vec<u32>)> {
        (low.0..=high.0)
            .flat_map(move |x| (low.1..=high.1).map(move |z| (x, z)))
            .filter_map(|key| Some((key, self.cells.get(&key)?)))
    }

    /// Every node whose box comes within `radius` of `at` on the ground, and some farther ones.
    pub fn near(&self, at: Vec2, radius: f32) -> impl Iterator<Item = &ReplicatedResourceNode> {
        let reach = Vec2::splat(radius + NODE_REACH_M);
        self.in_cells(node_cell(at - reach), node_cell(at + reach))
            .flat_map(|(_, list)| list.iter().map(|&index| &self.nodes[index as usize]))
    }

    /// Every node whose box a ray of `length` may meet, and some beside it.
    pub fn along(&self, ray: Ray3d, length: f32) -> impl Iterator<Item = &ReplicatedResourceNode> {
        let from = ray.origin.xz();
        let span = ray.get_point(length).xz() - from;
        let to = from + span;
        let reach = Vec2::splat(NODE_REACH_M);
        // A cell whose middle is farther from the ray than this holds nothing on it.
        let limit = NODE_CELL_M * std::f32::consts::FRAC_1_SQRT_2 + NODE_REACH_M;
        self.in_cells(node_cell(from.min(to) - reach), node_cell(from.max(to) + reach))
            .filter(move |&((x, z), _)| {
                let middle = (Vec2::new(x as f32, z as f32) + 0.5) * NODE_CELL_M;
                let t = ((middle - from).dot(span) / span.length_squared().max(f32::EPSILON)).clamp(0.0, 1.0);
                middle.distance_squared(from + span * t) <= limit * limit
            })
            .flat_map(|(_, list)| list.iter().map(|&index| &self.nodes[index as usize]))
    }

    /// Builds the grid anew, for a test that moved a node.
    pub fn reindex(&mut self) {
        self.cells.clear();
        for (index, node) in (0..).zip(&self.nodes) {
            self.cells.entry(node_cell(node.pos.xz())).or_default().push(index);
        }
    }

    pub fn into_vec(self) -> Vec<ReplicatedResourceNode> {
        self.nodes
    }
}

impl From<Vec<ReplicatedResourceNode>> for NodeField {
    fn from(nodes: Vec<ReplicatedResourceNode>) -> Self {
        let mut field = Self { nodes, cells: HashMap::new() };
        field.reindex();
        field
    }
}

impl std::ops::Deref for NodeField {
    type Target = [ReplicatedResourceNode];

    fn deref(&self) -> &Self::Target {
        &self.nodes
    }
}

impl std::ops::DerefMut for NodeField {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.nodes
    }
}

impl<'a> IntoIterator for &'a NodeField {
    type Item = &'a ReplicatedResourceNode;
    type IntoIter = std::slice::Iter<'a, ReplicatedResourceNode>;

    fn into_iter(self) -> Self::IntoIter {
        self.nodes.iter()
    }
}

/// Copies of `nodes` with the HP that the server last told of them.
pub fn with_hps<'a>(
    nodes: impl Iterator<Item = &'a ReplicatedResourceNode>,
    hps: &HashMap<u16, u16>,
) -> Vec<ReplicatedResourceNode> {
    nodes
        .map(|node| {
            let mut node = node.clone();
            if let Some(&hp) = hps.get(&node.id) {
                node.hp = hp;
            }
            node
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct TerrainTri {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    normal: Vec3,
    min_x: f32,
    max_x: f32,
    min_z: f32,
    max_z: f32,
}

/// Metadata + XZ bounds of one loaded terrain chunk GLB (`a-55..d-02`).
#[derive(Debug, Clone)]
pub struct ChunkWorldBounds {
    pub name: String,
    pub asset_path: String,
    pub min_xz: Vec2,
    pub max_xz: Vec2,
}

/// Deterministic baked triangle terrain grid built directly from exported `assets/scenes/*.glb`
/// meshes so `--headless-server` and graphical clients share exact terrain elevation.
#[derive(Debug, Clone, Resource)]
pub struct TerrainColliderGrid {
    triangles: Arc<Vec<TerrainTri>>,
    water_triangles: Arc<Vec<TerrainTri>>,
    cells: Arc<HashMap<(i32, i32), Vec<usize>>>,
    static_colliders: Arc<Vec<SceneCollider>>,
    static_cells: Arc<HashMap<(i32, i32), Vec<usize>>>,
    pub map_id: i32,
    pub sea_level_y: f32,
    pub spawn_xz: Vec2,
    pub chunk_bounds: Vec<ChunkWorldBounds>,
    pub min_xz: Vec2,
    pub max_xz: Vec2,
}

impl Default for TerrainColliderGrid {
    fn default() -> Self {
        Self {
            triangles: Arc::new(Vec::new()),
            water_triangles: default(),
            cells: Arc::new(HashMap::new()),
            static_colliders: Arc::new(Vec::new()),
            static_cells: Arc::new(HashMap::new()),
            map_id: 1,
            sea_level_y: SEA_LEVEL_Y,
            spawn_xz: Vec2::ZERO,
            chunk_bounds: Vec::new(),
            min_xz: Vec2::ZERO,
            max_xz: Vec2::ZERO,
        }
    }
}

impl TerrainColliderGrid {
    /// Depth in meters below this map's sea level at `pos` (`0.0` when above water).
    #[inline]
    pub fn water_depth(&self, pos: Vec3) -> f32 {
        (self.water_surface_y(pos.xz()) - pos.y).max(0.0)
    }

    pub fn water_surface_y(&self, point: Vec2) -> f32 {
        self.water_triangles.iter().filter(|tri| point.x >= tri.min_x && point.x <= tri.max_x && point.y >= tri.min_z && point.y <= tri.max_z)
            .filter_map(|tri| sample_triangle_xz_height(tri.a, tri.b, tri.c, point.x, point.y))
            .fold(self.sea_level_y, f32::max)
    }

    /// Parses (or loads from binary disk cache) all Map 1 terrain chunk GLBs in `manifest.scenes`.
    #[allow(dead_code)]
    pub fn load_from_manifest(assets_root: &Path, manifest: &AssetManifest) -> Self {
        Self::load_from_manifest_for_map(1, assets_root, manifest)
    }

    /// Parses (or loads from per-map binary disk cache) all terrain chunk GLBs belonging to `map_id`.
    pub fn load_from_manifest_for_map(
        map_id: i32,
        assets_root: &Path,
        manifest: &AssetManifest,
    ) -> Self {
        let spec = map_world_spec(map_id);
        let resolved_id = spec.map_id;
        let terrain_scenes: Vec<(&str, &str, u64)> = manifest
            .scenes
            .iter()
            .filter(|s| is_terrain_chunk_for_map(resolved_id, &s.name))
            .map(|s| {
                let len = std::fs::metadata(assets_root.join(&s.asset_path))
                    .map(|m| m.len())
                    .unwrap_or(0);
                (s.name.as_str(), s.asset_path.as_str(), len)
            })
            .collect();
        let fingerprint = compute_terrain_cache_fingerprint(&terrain_scenes)
            ^ (resolved_id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let cache_name = if resolved_id == 1 {
            "scenes/terrain_collider_v1.bin".to_owned()
        } else {
            format!("scenes/terrain_collider_map{resolved_id}_v3.bin")
        };
        let cache_path = assets_root.join(cache_name);
        if let Some(mut cached) = try_load_terrain_cache(&cache_path, fingerprint) {
            cached.map_id = resolved_id;
            cached.sea_level_y = spec.sea_level_y;
            cached.spawn_xz = spec.spawn_xz;
            cached.attach_static_scene_colliders(assets_root);
            return cached;
        }

        let mut grid = Self {
            map_id: resolved_id,
            sea_level_y: spec.sea_level_y,
            spawn_xz: spec.spawn_xz,
            ..Self::default()
        };
        let skip_flat_deep_ocean = matches!(resolved_id, 3 | 5);
        let mut tris = Vec::new();
        for (name, asset_path, _) in &terrain_scenes {
            let full_path = assets_root.join(asset_path);
            let Ok(bytes) = std::fs::read(&full_path) else {
                continue;
            };
            if let Ok((chunk_tris, min_xz, max_xz)) = parse_chunk_surfaces(&bytes, Arc::make_mut(&mut grid.water_triangles))
                && !chunk_tris.is_empty()
            {
                if skip_flat_deep_ocean {
                    let mut min_y = f32::MAX;
                    let mut max_y = f32::MIN;
                    for t in &chunk_tris {
                        min_y = min_y.min(t.a.y.min(t.b.y).min(t.c.y));
                        max_y = max_y.max(t.a.y.max(t.b.y).max(t.c.y));
                    }
                    if max_y <= spec.sea_level_y - 0.75 && (max_y - min_y) < 0.45 {
                        continue;
                    }
                }
                grid.chunk_bounds.push(ChunkWorldBounds {
                    name: name.to_ascii_uppercase(),
                    asset_path: (*asset_path).to_owned(),
                    min_xz,
                    max_xz,
                });
                tris.extend(chunk_tris);
            }
        }
        grid.finalize_from_tris(tris);
        let _ = save_terrain_cache(&cache_path, fingerprint, &grid);
        grid.attach_static_scene_colliders(assets_root);
        grid
    }

    /// Indexes static solid buildings, walkable piers/bridges/platforms, and cliff boulders from
    /// `assets/sceneinfo/map{map_id}_objects.bin` into `TERRAIN_CELL_SIZE` spatial buckets.
    fn attach_static_scene_colliders(&mut self, assets_root: &Path) {
        let db = MapSceneObjectsDb::load_for_map(self.map_id);
        if db.instances.is_empty() {
            return;
        }
        let boxes = db.build_static_colliders(assets_root);
        self.set_static_colliders(boxes);
    }

    pub fn set_static_colliders(&mut self, boxes: Vec<SceneCollider>) {
        let mut scells: HashMap<(i32, i32), Vec<usize>> = HashMap::with_capacity(boxes.len());
        for (idx, b) in boxes.iter().enumerate() {
            let x0 = (b.world_min.x / TERRAIN_CELL_SIZE).floor() as i32;
            let x1 = (b.world_max.x / TERRAIN_CELL_SIZE).floor() as i32;
            let z0 = (b.world_min.z / TERRAIN_CELL_SIZE).floor() as i32;
            let z1 = (b.world_max.z / TERRAIN_CELL_SIZE).floor() as i32;
            for gx in x0..=x1 {
                for gz in z0..=z1 {
                    scells.entry((gx, gz)).or_default().push(idx);
                }
            }
        }
        self.static_colliders = Arc::new(boxes);
        self.static_cells = Arc::new(scells);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn static_collider_count(&self) -> usize {
        self.static_colliders.len()
    }

    /// Samples the highest walkable static monument deck/pier/bridge/roof beneath `(x, z)`
    /// up to `max_step_y` so players & ground vehicles walk onto docks and platforms seamlessly.
    pub fn sample_static_deck_y(&self, x: f32, z: f32, max_step_y: f32) -> Option<f32> {
        self.highest_static_floor(x, z, max_step_y, |_| true)
    }

    /// The same, of rocks alone.
    fn sample_rock_floor_y(&self, x: f32, z: f32, max_step_y: f32) -> Option<f32> {
        self.highest_static_floor(x, z, max_step_y, SceneCollider::is_rock)
    }

    fn highest_static_floor(&self, x: f32, z: f32, max_step_y: f32, counts: impl Fn(&SceneCollider) -> bool) -> Option<f32> {
        let gx = (x / TERRAIN_CELL_SIZE).floor() as i32;
        let gz = (z / TERRAIN_CELL_SIZE).floor() as i32;
        let indices = self.static_cells.get(&(gx, gz))?;
        let mut best: Option<f32> = None;
        for &idx in indices {
            let b = &self.static_colliders[idx];
            if counts(b)
                && let Some(top_y) = b.top_walkable_y(x, z, max_step_y)
                && best.is_none_or(|by| top_y > by)
            {
                best = Some(top_y);
            }
        }
        best
    }

    /// Pushes a moving circle `(px, pz, radius)` out of nearby solid monument walls
    /// & boulders. A rock pushes from outside only.
    pub fn resolve_static_circle_xz(
        &self,
        px: &mut f32,
        pz: &mut f32,
        radius: f32,
        min_y: f32,
        max_y: f32,
    ) -> bool {
        self.push_static_circle(px, pz, radius, min_y, max_y, true)
    }

    /// Whether something stands where a thing is to be put. Every face counts from
    /// both sides here, so a place inside a rock is taken.
    pub fn static_circle_blocked(&self, mut point: Vec2, radius: f32, min_y: f32, max_y: f32) -> bool {
        self.push_static_circle(&mut point.x, &mut point.y, radius, min_y, max_y, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_static_circle(
        &self,
        px: &mut f32,
        pz: &mut f32,
        radius: f32,
        min_y: f32,
        max_y: f32,
        from_outside_only: bool,
    ) -> bool {
        if self.static_colliders.is_empty() {
            return false;
        }
        let cell = |pos: f32| (pos / TERRAIN_CELL_SIZE).floor() as i32;
        let mut tested = Vec::new();
        let mut hit_any = false;
        for gx in cell(*px - radius)..=cell(*px + radius) {
            for gz in cell(*pz - radius)..=cell(*pz + radius) {
                let Some(indices) = self.static_cells.get(&(gx, gz)) else {
                    continue;
                };
                for &idx in indices {
                    if tested.contains(&idx) { continue; }
                    tested.push(idx);
                    if self.static_colliders[idx].push_out_circle_xz(px, pz, radius, min_y, max_y, from_outside_only) {
                        hit_any = true;
                    }
                }
            }
        }
        hit_any
    }

    fn finalize_from_tris(&mut self, tris: Vec<TerrainTri>) {
        if self.chunk_bounds.is_empty() {
            self.min_xz = Vec2::ZERO;
            self.max_xz = Vec2::ZERO;
        } else {
            let mut min_b = Vec2::splat(f32::MAX);
            let mut max_b = Vec2::splat(f32::MIN);
            for cb in &self.chunk_bounds {
                min_b = min_b.min(cb.min_xz);
                max_b = max_b.max(cb.max_xz);
            }
            self.min_xz = min_b;
            self.max_xz = max_b;
        }
        let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::with_capacity(tris.len() / 2);
        for (tri_idx, tri) in tris.iter().enumerate() {
            let x0 = (tri.min_x / TERRAIN_CELL_SIZE).floor() as i32;
            let x1 = (tri.max_x / TERRAIN_CELL_SIZE).floor() as i32;
            let z0 = (tri.min_z / TERRAIN_CELL_SIZE).floor() as i32;
            let z1 = (tri.max_z / TERRAIN_CELL_SIZE).floor() as i32;
            for gx in x0..=x1 {
                for gz in z0..=z1 {
                    cells.entry((gx, gz)).or_default().push(tri_idx);
                }
            }
        }
        self.triangles = Arc::new(tris);
        self.cells = Arc::new(cells);
    }

    /// Returns `(min_xz, max_xz)` clamping bounds for entities on this terrain.
    pub fn playable_bounds_xz(&self, margin: f32) -> (Vec2, Vec2) {
        let map = map_world_spec(self.map_id);
        let min = map.map_center_xz - Vec2::splat(map.map_half_extent);
        let max = map.map_center_xz + Vec2::splat(map.map_half_extent);
        if self.chunk_bounds.is_empty() {
            (min, max)
        } else {
            (
                min.min(self.min_xz - Vec2::splat(margin)),
                max.max(self.max_xz + Vec2::splat(margin)),
            )
        }
    }

    /// Loads default Map 1 terrain collider once via in-memory cache, [`resolve_assets_root`], and `manifest.json`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn load_default() -> Self {
        Self::load_for_map(1)
    }

    /// Loads (and memoizes in memory per `map_id`) the baked terrain collider for any installed playable map.
    pub fn load_for_map(map_id: i32) -> Self {
        static MAP_GRIDS: OnceLock<Mutex<HashMap<i32, TerrainColliderGrid>>> = OnceLock::new();
        let resolved_id = map_world_spec(map_id).map_id;
        let cache = MAP_GRIDS.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(existing) = guard.get(&resolved_id)
        {
            return existing.clone();
        }
        let built = {
            let root = resolve_assets_root();
            match std::fs::read_to_string(root.join("manifest.json"))
                .ok()
                .and_then(|raw| serde_json::from_str::<AssetManifest>(&raw).ok())
            {
                Some(manifest) => Self::load_from_manifest_for_map(resolved_id, &root, &manifest),
                None => {
                    let spec = map_world_spec(resolved_id);
                    Self {
                        map_id: resolved_id,
                        sea_level_y: spec.sea_level_y,
                        spawn_xz: spec.spawn_xz,
                        ..Self::default()
                    }
                }
            }
        };
        if let Ok(mut guard) = cache.lock() {
            guard.insert(resolved_id, built.clone());
        }
        built
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// A level floor at height `y` that reaches 300 m from the origin.
    #[cfg(test)]
    pub(crate) fn flat_for_tests(y: f32) -> Self {
        let mut grid = Self::default();
        grid.insert_triangle(TerrainTri {
            a: Vec3::new(-300.0, y, -300.0), b: Vec3::new(300.0, y, -300.0),
            c: Vec3::new(0.0, y, 300.0), normal: Vec3::Y,
            min_x: -300.0, max_x: 300.0, min_z: -300.0, max_z: 300.0,
        });
        grid
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn insert_triangle(&mut self, tri: TerrainTri) {
        let tris = Arc::make_mut(&mut self.triangles);
        let tri_idx = tris.len();
        tris.push(tri);
        let x0 = (tri.min_x / TERRAIN_CELL_SIZE).floor() as i32;
        let x1 = (tri.max_x / TERRAIN_CELL_SIZE).floor() as i32;
        let z0 = (tri.min_z / TERRAIN_CELL_SIZE).floor() as i32;
        let z1 = (tri.max_z / TERRAIN_CELL_SIZE).floor() as i32;
        let cells = Arc::make_mut(&mut self.cells);
        for gx in x0..=x1 {
            for gz in z0..=z1 {
                cells.entry((gx, gz)).or_default().push(tri_idx);
            }
        }
    }

    /// Samples the highest walkable terrain height `(y, normal)` directly beneath `(x, z)`.
    pub fn sample_height_and_normal(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        self.sample_layer(x, z, f32::INFINITY)
    }

    fn sample_layer(&self, x: f32, z: f32, ceiling: f32) -> Option<(f32, Vec3)> {
        let gx = (x / TERRAIN_CELL_SIZE).floor() as i32;
        let gz = (z / TERRAIN_CELL_SIZE).floor() as i32;
        let list = self.cells.get(&(gx, gz))?;
        let mut best: Option<(f32, Vec3)> = None;
        let mut above: Option<(f32, Vec3)> = None;
        for &idx in list {
            let tri = &self.triangles[idx];
            if tri.normal.y.abs() < 0.08
                || x < tri.min_x - 0.001
                || x > tri.max_x + 0.001
                || z < tri.min_z - 0.001
                || z > tri.max_z + 0.001
            {
                continue;
            }
            if let Some(y) = sample_triangle_xz_height(tri.a, tri.b, tri.c, x, z) {
                let up_n = if tri.normal.y < 0.0 {
                    -tri.normal
                } else {
                    tri.normal
                };
                if y > ceiling {
                    if above.is_none_or(|(above_y, _)| y < above_y) { above = Some((y, up_n)); }
                } else if best.is_none_or(|(best_y, _)| y > best_y) {
                    best = Some((y, up_n));
                }
            }
        }
        best.or(above)
    }

    /// Samples un-clamped bathymetric seafloor/terrain elevation at `(x, z)`.
    pub fn seafloor_y(&self, x: f32, z: f32) -> f32 {
        self.sample_height_and_normal(x, z)
            .map(|(y, _)| y)
            .unwrap_or(self.sea_level_y - 3.0)
    }

    /// Samples walkable/wadeable floor elevation cleanly (descending up to 2.6m into coastal
    /// shallows while falling back below sea level beyond loaded island chunks).
    pub fn ground_y(&self, x: f32, z: f32) -> f32 {
        self.sample_height_and_normal(x, z)
            .map(|(y, _)| y.max(self.sea_level_y - 2.6))
            .unwrap_or(self.sea_level_y - 2.6)
    }

    /// Returns the loaded chunk name covering `(x, z)` if any.
    pub fn chunk_name_at(&self, x: f32, z: f32) -> Option<&str> {
        self.chunk_bounds
            .iter()
            .find(|c| x >= c.min_xz.x && x <= c.max_xz.x && z >= c.min_xz.y && z <= c.max_xz.y)
            .map(|c| c.name.as_str())
    }

    /// Raycasts a 3D segment against terrain triangles along traversed cells (DDA/grid march).
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(f32, Vec3, Vec3)> {
        let dir_n = dir.normalize_or_zero();
        if dir_n.length_squared() < 0.5 || max_dist <= 0.0 {
            return None;
        }
        let steps = (max_dist / (TERRAIN_CELL_SIZE * 0.5)).ceil().max(1.0) as i32;
        // A set: a cell of a built-up place holds thousands of triangles.
        let mut tested = std::collections::HashSet::new();
        let mut best: Option<(f32, Vec3, Vec3)> = None;

        for s in 0..=steps {
            let p = origin + dir_n * (s as f32 * (TERRAIN_CELL_SIZE * 0.5)).min(max_dist);
            let gx = (p.x / TERRAIN_CELL_SIZE).floor() as i32;
            let gz = (p.z / TERRAIN_CELL_SIZE).floor() as i32;
            for dx in -1..=1 {
                for dz in -1..=1 {
                    if let Some(sindices) = self.static_cells.get(&(gx + dx, gz + dz)) {
                        for &sidx in sindices {
                            if !tested.insert(usize::MAX - sidx) {
                                continue;
                            }
                            let sc = &self.static_colliders[sidx];
                            if let Some((t, normal)) = sc.raycast(origin, dir_n, max_dist)
                                && best.is_none_or(|(bt, _, _)| t < bt)
                            {
                                best = Some((t, origin + dir_n * t, normal));
                            }
                        }
                    }
                    let Some(indices) = self.cells.get(&(gx + dx, gz + dz)) else {
                        continue;
                    };
                    for &idx in indices {
                        if !tested.insert(idx) {
                            continue;
                        }
                        let tri = &self.triangles[idx];
                        if let Some(t) = ray_triangle_intersect(origin, dir_n, tri.a, tri.b, tri.c)
                            && t > 0.05
                            && t <= max_dist
                            && best.is_none_or(|(bt, _, _)| t < bt)
                        {
                            let up_n = if tri.normal.dot(-dir_n) >= 0.0 {
                                tri.normal
                            } else {
                                -tri.normal
                            };
                            best = Some((t, origin + dir_n * t, up_n));
                        }
                    }
                }
            }
            if let Some((bt, _, _)) = best
                && (s as f32 * (TERRAIN_CELL_SIZE * 0.5)) > bt + TERRAIN_CELL_SIZE
            {
                break;
            }
        }
        best
    }
}

/// What kind of world entity a 3D raycast struck.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldHitTarget {
    Terrain,
    Structure(u32),
    ResourceNode(u16),
    Enemy(u16),
    Player(u16),
    Vehicle(u16),
}

/// Complete hit result from [`raycast_world`].
#[derive(Debug, Clone, Copy)]
pub struct WorldRayHit {
    pub dist: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub target: WorldHitTarget,
}

pub fn sample_surface_height<'a>(
    terrain: &TerrainColliderGrid,
    structures: impl IntoIterator<Item = &'a ReplicatedStructure>,
    x: f32,
    z: f32,
    max_deck_y: f32,
) -> f32 {
    let mut best_y = terrain.sample_layer(x, z, max_deck_y).map_or(terrain.sea_level_y - 3.0, |(height, _)| height);
    if let Some(static_deck_y) = terrain.sample_static_deck_y(x, z, max_deck_y)
        && static_deck_y > best_y
    {
        best_y = static_deck_y;
    }
    for st in structures {
        if let Some(top_y) = st.top_walkable_y(x, z)
            && top_y <= max_deck_y
            && top_y > best_y
        {
            best_y = top_y;
        }
    }
    best_y
}

/// [designed] Whether a hand at `hand` reaches what lies at `at`: neither terrain, a map
/// building nor a placed part is between them. What lies under a low floor is reached on
/// that floor.
pub fn reach_is_clear<'a>(
    terrain: &TerrainColliderGrid,
    structures: impl IntoIterator<Item = &'a ReplicatedStructure> + Clone,
    hand: Vec3,
    at: Vec3,
) -> bool {
    let floor = sample_surface_height(terrain, structures.clone(), at.x, at.z, at.y + 1.0).max(at.y);
    // Low and high over the spot, so that uneven ground does not hide it.
    [0.3, 1.0].into_iter().any(|lift| {
        let to = Vec3::new(at.x, floor + lift, at.z);
        // Short of the end, which may lie on what it rests on. Less than the body's radius,
        // which keeps a body that far off a wall.
        let reach = hand.distance(to) - 0.2;
        reach <= 0.0
            || terrain.raycast(hand, to - hand, reach).is_none()
                && !structures.clone().into_iter().any(|st| st.screens(hand, to, reach))
    })
}

/// [designed] Whether one who stands at `feet` gets at `part`, built or about to be: it is
/// within `reach`, and his hand sees some place of it with no terrain, map building or other
/// part in between. A place of it that runs into another part is not one to see: what a wall
/// holds of a device is no way into the room behind the wall.
pub fn hand_gets_at(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    feet: Vec3,
    part: &ReplicatedStructure,
    reach: f32,
) -> bool {
    // Written so that a place that is not a number is out of reach.
    let in_reach = feet.distance(part.pos) <= reach;
    if !in_reach {
        return false;
    }
    let hand = hand_origin(feet, false, false);
    let (min, max) = part.world_aabb();
    let center = (min + max) * 0.5;
    // A part whose box the hand is in, as one stands in a generator, hides nothing.
    let holds_hand = |other: &ReplicatedStructure| {
        let (min, max) = other.world_aabb();
        other.kind != BuildPieceKind::DoorFrame && hand.clamp(min, max) == hand
    };
    let seen = |point: Vec3| {
        // Just inside the part, off the edges it shares with its neighbours.
        let to = point.clamp(min + Vec3::splat(0.05), max - Vec3::splat(0.05));
        // Short of the end by more for the ground, which a part may be flush with.
        let far = hand.distance(to);
        terrain.raycast(hand, to - hand, far - 0.2).is_none()
            && !structures.iter().any(|other| {
                other.id != part.id && !holds_hand(other) && (other.fills(to) || other.screens(hand, to, far - 0.05))
            })
    };
    // The nearest place of the part, then its middle, faces, edges and corners.
    let ends = [min, center, max];
    seen(hand.clamp(min, max))
        || (0..27).any(|n| seen(Vec3::new(ends[n / 9].x, ends[n / 3 % 3].y, ends[n % 3].z)))
}

// A player's jump and fall, and his speed in water (m/s, m/s2): the original's
// client (CrouchState, FallState, SwimState) and its Unity gravity.
pub const PLAYER_RADIUS: f32 = 0.42;
/// [designed] Half the width of the way through a doorframe.
const DOORWAY_HALF: f32 = 0.72;
/// [designed] How high a walking monster steps up, as a walking player does.
pub(crate) const MONSTER_STEP_UP: f32 = 0.4;
pub const PLAYER_JUMP_SPEED: f32 = 5.0;
pub const PLAYER_GRAVITY: f32 = 9.81;
/// [DESIGNED] from FallState's "gravity x40": the pull a falling player gets on top of gravity.
pub const PLAYER_FALL_EXTRA_GRAVITY: f32 = 39.0;
pub const PLAYER_SWIM_SPEED: f32 = 3.0;

/// Whether a player on foot may sprint with this input, given in the frame of the
/// camera: it has to be within 75 degrees of forward.
pub fn within_sprint_arc(right: f32, forward: f32) -> bool {
    const COS_75_DEGREES: f32 = 0.258_819;
    forward > 0.0 && forward >= COS_75_DEGREES * right.hypot(forward)
}

/// The farthest the body goes across the ground between two looks for walls, half of its
/// radius. A dodge roll of 0.4 m a tick went through walls of map buildings.
const MAX_PLAYER_STEP: f32 = 0.21;

/// Pure-Bevy character controller movement + capsule/AABB collision step for one player tick.
/// A fast one is taken in parts, each no longer than [`MAX_PLAYER_STEP`].
#[allow(clippy::too_many_arguments)]
pub fn step_player_kinematics<'a>(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    nodes: impl IntoIterator<Item = &'a ReplicatedResourceNode>,
    pos: &mut Vec3,
    wish_xz: Vec2,
    velocity: &mut Vec3,
    grounded: &mut bool,
    jump_pressed: bool,
    dive: bool,
    move_speed: f32,
    dt: f32,
) {
    if dt <= 0.0 {
        return;
    }
    let speed = velocity.xz().length().max(if wish_xz == Vec2::ZERO { 0.0 } else { move_speed });
    let parts = (speed * dt / MAX_PLAYER_STEP).ceil().max(1.0) as u32;
    let nodes: Vec<&ReplicatedResourceNode> = nodes.into_iter().collect();
    for part in 0..parts {
        step_player_part(
            terrain,
            structures,
            nodes.iter().copied(),
            pos,
            wish_xz,
            velocity,
            grounded,
            jump_pressed && (part == 0 || terrain.water_depth(*pos) > WATER_SWIM_DEPTH - 0.15),
            dive,
            move_speed,
            dt / parts as f32,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn step_player_part<'a>(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    nodes: impl IntoIterator<Item = &'a ReplicatedResourceNode>,
    pos: &mut Vec3,
    wish_xz: Vec2,
    velocity: &mut Vec3,
    grounded: &mut bool,
    jump_pressed: bool,
    dive: bool,
    move_speed: f32,
    dt: f32,
) {
    let radius = PLAYER_RADIUS;
    let start = *pos;
    let swimming = terrain.water_depth(start) > WATER_SWIM_DEPTH - 0.15;
    let target = wish_xz.clamp_length_max(1.0) * if swimming { move_speed.min(PLAYER_SWIM_SPEED) } else { move_speed };
    let acceleration = if *grounded || swimming { 42.0 } else if target != Vec2::ZERO { 6.0 } else { 0.0 };
    let movement = velocity.xz().move_towards(target, acceleration * dt);
    let (min_b, max_b) = terrain.playable_bounds_xz(240.0);
    pos.x = (pos.x + movement.x * dt).clamp(min_b.x, max_b.x);
    pos.z = (pos.z + movement.y * dt).clamp(min_b.y, max_b.y);

    // Resolve horizontal wall / closed-door / workbench AABBs near the player's torso band.
    let feet_y = pos.y;
    terrain.resolve_static_circle_xz(&mut pos.x, &mut pos.z, radius, feet_y + 0.35, feet_y + 1.68);
    for st in structures {
        if st.pushes_player(*pos) {
            let (bmin, bmax) = st.world_aabb();
            push_circle_out_of_aabb(&mut pos.x, &mut pos.z, radius, bmin, bmax);
        }
    }

    for node in nodes {
        if node.hp == 0 || !node.kind.blocks_movement() || pos.y + 1.68 <= node.pos.y || pos.y >= node.pos.y + node.kind.collider_height() {
            continue;
        }
        let r_sum = radius + node.kind.collider_radius();
        let dx = pos.x - node.pos.x;
        let dz = pos.z - node.pos.z;
        let d2 = dx * dx + dz * dz;
        if d2 > 1e-6 && d2 < r_sum * r_sum {
            let d = d2.sqrt();
            let push = (r_sum - d) / d;
            pos.x += dx * push;
            pos.z += dz * push;
        }
    }

    let walk_distance = movement.length() * dt;
    let step_up = if *grounded { 0.4 + walk_distance } else { 0.02 };
    // [designed] A player in the air finds a rock's face under him from as far below
    // it as a walking one steps up: a rock pushes from outside only, so one whose face
    // he passed would take him in. Terrain and buildings keep the lower reach.
    let rock_reach = (!*grounded).then_some(start.y + 0.4 + walk_distance);
    // The floor at a spot, how high it was looked for, and whether only the longer
    // reach for rocks found it.
    let floor_at = |x, z| {
        let reach = start.y + step_up;
        let floor = sample_surface_height(terrain, structures, x, z, reach);
        match rock_reach.and_then(|high| terrain.sample_rock_floor_y(x, z, high).map(|rock| (rock, high))) {
            Some((rock, high)) if rock > floor.max(reach) => (rock, high, true),
            _ => (floor, reach, false),
        }
    };
    let (mut floor_y, reach, mut rock_above) = floor_at(pos.x, pos.z);
    if floor_y > reach && floor_at(start.x, start.z).0 < floor_y {
        pos.x = start.x;
        pos.z = start.z;
        (floor_y, _, rock_above) = floor_at(pos.x, pos.z);
    }
    let actual_motion = ((pos.xz() - start.xz()) / dt).clamp_length_max(movement.length());
    velocity.x = actual_motion.x;
    velocity.z = actual_motion.y;

    let jumping = jump_pressed && *grounded && !swimming;
    if jumping {
        velocity.y = PLAYER_JUMP_SPEED;
    }

    let initial_vy = velocity.y;
    let gravity = if initial_vy > 0.0 { PLAYER_GRAVITY } else { PLAYER_GRAVITY + PLAYER_FALL_EXTRA_GRAVITY };
    velocity.y = (velocity.y - gravity * dt).max(-32.0);
    // Coastal buoyancy: submerging past WATER_SWIM_DEPTH dampens fall and lets Space swim upward.
    if swimming {
        let surface = terrain.water_surface_y(pos.xz()) - SWIM_FLOAT_DEPTH;
        let float_speed = ((surface - pos.y) * 4.5).clamp(-2.5, if jump_pressed { 4.0 } else { 1.8 });
        let target_vy = if dive { -2.8 } else { float_speed };
        velocity.y = initial_vy + (target_vy - initial_vy) * (1.0 - (-8.0 * dt).exp());
    }
    pos.y += (initial_vy + velocity.y) * 0.5 * dt;

    let step_down = *grounded && !jumping && start.y - floor_y <= (0.65 * walk_distance).min(0.18);
    let on_floor = pos.y <= floor_y || (step_down && velocity.y <= 0.0);
    // A rock face that comes up under a rising player lifts him and does not end his jump.
    *grounded = on_floor && !(rock_above && velocity.y > 0.0);
    if on_floor {
        pos.y = floor_y;
    }
    if *grounded {
        velocity.y = 0.0;
    }
}

/// Raycasts a 3D ray against terrain, placed structures, gatherable nodes, enemies, and player capsules.
#[allow(clippy::too_many_arguments)]
pub fn raycast_world<'a>(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    nodes: impl IntoIterator<Item = &'a ReplicatedResourceNode>,
    enemies: &[ReplicatedEnemy],
    players: &[PlayerHitbox],
    ray: Ray3d,
    max_dist: f32,
    ignore_player: Option<u16>,
) -> Option<WorldRayHit> {
    let origin = ray.origin;
    let dir_n = *ray.direction;
    let mut best: Option<WorldRayHit> = terrain.raycast(origin, dir_n, max_dist).map(
        |(dist, point, normal)| WorldRayHit {
            dist,
            point,
            normal,
            target: WorldHitTarget::Terrain,
        },
    );

    for st in structures {
        if let Some((t, normal)) = st.ray_hit(origin, dir_n)
            && t > 0.05
            && t <= max_dist
            && best.is_none_or(|b| t < b.dist)
        {
            best = Some(WorldRayHit {
                dist: t,
                point: origin + dir_n * t,
                normal,
                target: WorldHitTarget::Structure(st.id),
            });
        }
    }

    for node in nodes {
        if node.hp == 0 {
            continue;
        }
        let center = node.pos + Vec3::new(0.0, node.kind.collider_height() * 0.5, 0.0);
        let half = Vec3::new(
            node.kind.collider_radius(),
            node.kind.collider_height() * 0.5,
            node.kind.collider_radius(),
        );
        if let Some((t, normal)) = ray_aabb_intersect(origin, dir_n, center - half, center + half)
            && t > 0.05
            && t <= max_dist
            && best.is_none_or(|b| t < b.dist)
        {
            best = Some(WorldRayHit {
                dist: t,
                point: origin + dir_n * t,
                normal,
                target: WorldHitTarget::ResourceNode(node.id),
            });
        }
    }

    for enemy in enemies {
        if enemy.hp == 0 {
            continue;
        }
        let (bmin, bmax) = enemy.aabb();
        if let Some((t, normal)) = ray_aabb_intersect(origin, dir_n, bmin, bmax)
            && t > 0.05
            && t <= max_dist
            && best.is_none_or(|b| t < b.dist)
        {
            best = Some(WorldRayHit {
                dist: t,
                point: origin + dir_n * t,
                normal,
                target: WorldHitTarget::Enemy(enemy.id),
            });
        }
    }

    for player in players {
        if ignore_player == Some(player.id) {
            continue;
        }
        if let Some((t, normal)) = ray_aabb_intersect(player.inverse_yaw * (origin - player.center), player.inverse_yaw * dir_n, -player.half, player.half)
            && t > 0.05
            && t <= max_dist
            && best.is_none_or(|b| t < b.dist)
        {
            best = Some(WorldRayHit {
                dist: t,
                point: origin + dir_n * t,
                normal: player.inverse_yaw.inverse() * normal,
                target: WorldHitTarget::Player(player.id),
            });
        }
    }

    best
}

/// [designed] What the crosshair works in a doorway, given `hit`, what its ray met past the
/// openings: the door, open or shut, so that an open one can be shut again, or the frame, so that
/// a door can be put into an empty one. A player, monster or vehicle seen through the doorway
/// stays, and a tree or ore only one close behind it.
pub fn doorway_aim(
    structures: &[ReplicatedStructure],
    ray: Ray3d,
    hit: Option<WorldRayHit>,
    max_dist: f32,
) -> Option<WorldRayHit> {
    /// How far behind a doorway a tree or ore is still the thing aimed at.
    const NODE_DEPTH: f32 = 2.5;
    if hit.is_some_and(|hit| matches!(hit.target, WorldHitTarget::Enemy(_) | WorldHitTarget::Player(_) | WorldHitTarget::Vehicle(_))) {
        return hit;
    }
    let reach = hit.map_or(max_dist, |hit| hit.dist);
    let mut doorway: Option<(bool, WorldRayHit)> = None;
    for st in structures {
        let door = matches!(st.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor);
        if !door && st.kind != BuildPieceKind::DoorFrame {
            continue;
        }
        let (min, max) = st.world_aabb();
        let Some((dist, normal)) = ray_aabb_intersect(ray.origin, *ray.direction, min, max) else {
            continue;
        };
        // A door stands a little behind the face of its frame.
        let behind = if door { 0.1 } else { 0.0 };
        if dist > 0.05
            && dist <= reach + behind
            && doorway.is_none_or(|(best_door, best)| (door, -dist) > (best_door, -best.dist))
        {
            let target = WorldHitTarget::Structure(st.id);
            doorway = Some((door, WorldRayHit { dist, point: ray.get_point(dist), normal, target }));
        }
    }
    if let Some(node) = hit.filter(|hit| matches!(hit.target, WorldHitTarget::ResourceNode(_)))
        && doorway.is_some_and(|(_, met)| node.dist - met.dist <= NODE_DEPTH)
    {
        return Some(node);
    }
    doorway.map(|(_, met)| met).or(hit)
}

/// Computes snapped world placement transform `(pos, yaw_deg)` for a building ghost preview.
pub fn compute_build_snap(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    hit_point: Vec3,
    hit_target: WorldHitTarget,
    kind: BuildPieceKind,
    yaw_deg: u16,
) -> (Vec3, u16) {
    // A foundation lines up with foundations only: over anything else it goes on the grid.
    let ground_part = matches!(kind, BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation);
    if let WorldHitTarget::Structure(sid) = hit_target
        && let Some(parent) = structures.iter().find(|s| s.id == sid)
        && (!ground_part
            || matches!(parent.kind, BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation))
    {
        return snap_relative_to_structure(terrain, parent, hit_point, kind, yaw_deg);
    }

    let gx = (hit_point.x / BUILD_GRID_SIZE).round() * BUILD_GRID_SIZE;
    let gz = (hit_point.z / BUILD_GRID_SIZE).round() * BUILD_GRID_SIZE;
    let gy = terrain.ground_y(gx, gz);
    let pos = match kind {
        // Steps with no foundation by them show where they would stand beside one.
        BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation | BuildPieceKind::Ramp => {
            Vec3::new(gx, gy - 1.25, gz)
        }
        BuildPieceKind::Workbench
        | BuildPieceKind::Turret
        | BuildPieceKind::Generator
        | BuildPieceKind::Battery
        | BuildPieceKind::ElectricTurret
        | BuildPieceKind::TerritoryCabinet
        | BuildPieceKind::Furnace
        | BuildPieceKind::RefiningDevice
        | BuildPieceKind::SleepingBag
        | BuildPieceKind::Bed => Vec3::new(hit_point.x, gy, hit_point.z),
        _ => Vec3::new(gx, gy, gz),
    };
    (pos, yaw_deg)
}

fn snap_relative_to_structure(
    terrain: &TerrainColliderGrid,
    parent: &ReplicatedStructure,
    hit_point: Vec3,
    kind: BuildPieceKind,
    yaw_deg: u16,
) -> (Vec3, u16) {
    let p = parent.pos;
    let half = BUILD_GRID_SIZE * 0.5;
    let delta = hit_point - p;
    match kind {
        BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => {
            let step = if delta.x.abs() >= delta.z.abs() {
                Vec3::new(delta.x.signum() * BUILD_GRID_SIZE, 0.0, 0.0)
            } else {
                Vec3::new(0.0, 0.0, delta.z.signum() * BUILD_GRID_SIZE)
            };
            (p + step, yaw_deg)
        }
        BuildPieceKind::Ramp => {
            // Outward from the edge that the aim is nearest to.
            let base_y = if matches!(
                parent.kind,
                BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation
            ) {
                p.y
            } else {
                terrain.ground_y(p.x, p.z) - 1.25
            };
            let (out, steps) = if delta.x.abs() >= delta.z.abs() {
                (Vec3::X * delta.x.signum(), if delta.x >= 0.0 { 90 } else { 270 })
            } else {
                (Vec3::Z * delta.z.signum(), if delta.z >= 0.0 { 0 } else { 180 })
            };
            let at = p + out * STEPS_FROM_CENTRE;
            (Vec3::new(at.x, base_y, at.z), steps)
        }
        BuildPieceKind::Wall
        | BuildPieceKind::HalfWall
        | BuildPieceKind::WindowWall
        | BuildPieceKind::Fence
        | BuildPieceKind::DoorFrame => {
            let base_y = match parent.kind {
                BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => p.y + 2.0,
                BuildPieceKind::HalfWall => p.y + 2.0,
                _ => p.y + BUILD_STORY_HEIGHT,
            };
            if delta.x.abs() >= delta.z.abs() {
                (
                    Vec3::new(p.x + delta.x.signum() * half, base_y, p.z),
                    90,
                )
            } else {
                (
                    Vec3::new(p.x, base_y, p.z + delta.z.signum() * half),
                    0,
                )
            }
        }
        BuildPieceKind::Door | BuildPieceKind::DoubleDoor => (p, parent.yaw_deg),
        BuildPieceKind::Roof
        | BuildPieceKind::TriangleRoof
        | BuildPieceKind::SlopedRoof => {
            let top_y = match parent.kind {
                BuildPieceKind::Wall
                | BuildPieceKind::WindowWall
                | BuildPieceKind::DoorFrame => p.y + BUILD_STORY_HEIGHT,
                BuildPieceKind::HalfWall => p.y + 2.0,
                BuildPieceKind::Roof | BuildPieceKind::TriangleRoof => p.y,
                BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => {
                    p.y + 2.0 + BUILD_STORY_HEIGHT
                }
                _ => p.y + BUILD_STORY_HEIGHT,
            };
            let base = if matches!(
                parent.kind,
                BuildPieceKind::Wall
                    | BuildPieceKind::HalfWall
                    | BuildPieceKind::WindowWall
                    | BuildPieceKind::DoorFrame
            ) {
                let fwd = Quat::from_rotation_y(parent.yaw_radians()) * Vec3::Z;
                let side_sign = if (hit_point - p).dot(fwd) >= 0.0 { 1.0 } else { -1.0 };
                p + fwd * (half * side_sign)
            } else {
                p
            };
            (Vec3::new(base.x, top_y, base.z), yaw_deg)
        }
        BuildPieceKind::LStairs
        | BuildPieceKind::Workbench
        | BuildPieceKind::Turret
        | BuildPieceKind::Generator
        | BuildPieceKind::Battery
        | BuildPieceKind::ElectricTurret
        | BuildPieceKind::TerritoryCabinet
        | BuildPieceKind::Furnace
        | BuildPieceKind::RefiningDevice
        | BuildPieceKind::SleepingBag
        | BuildPieceKind::Bed => {
            let floor_y = parent
                .top_walkable_y(hit_point.x, hit_point.z)
                .unwrap_or(hit_point.y);
            let snap_xz = if kind == BuildPieceKind::LStairs {
                Vec3::new(p.x, floor_y, p.z)
            } else {
                Vec3::new(hit_point.x, floor_y, hit_point.z)
            };
            (snap_xz, yaw_deg)
        }
    }
}

/// Deterministic island harvestable resource node layout sampled onto actual island terrain.
pub fn generate_default_resource_nodes(terrain: &TerrainColliderGrid) -> Vec<ReplicatedResourceNode> {
    let mut nodes = Vec::new();
    let mut next_id = 1_u16;
    let hub = terrain.spawn_xz;
    let sea_y = terrain.sea_level_y;
    // Which ore stands on an ore spot, the same on the server and on every client.
    let mut ore_rng = LootRng::new(ORE_SEED ^ u64::from(terrain.map_id.unsigned_abs()));
    let titanium_map = TITANIUM_MAPS.contains(&terrain.map_id);
    let mut boulders = 0;
    // [designed] A map with trees of its own gets none of ours: they are its nodes.
    let scene = MapSceneObjectsDb::load_for_map(terrain.map_id);
    let scene_trees = scene.prefabs.iter().any(|prefab| is_scene_tree(&prefab.stem));
    // Place deterministic rings around the active map's spawn hub + clear central meadow for base building.
    for ring in 1..=9 {
        let count = 6 + ring * 3;
        let base_r = 22.0 + (ring as f32) * 24.0;
        for i in 0..count {
            let theta = (i as f32 / count as f32) * std::f32::consts::TAU + (ring as f32) * 0.41;
            let jitter = ((ring * 31 + i * 17) % 13) as f32 - 6.0;
            let r = base_r + jitter;
            if terrain.map_id == BASE_MAP_ID && r < BASE_CLEAR_RADIUS {
                continue;
            }
            let x = hub.x + theta.cos() * r;
            let z = hub.y + theta.sin() * r;
            let Some((y, n)) = terrain.sample_height_and_normal(x, z) else {
                continue;
            };
            if y < sea_y + 0.4 || n.y < 0.72 {
                continue;
            }
            let kind = match terrain.map_id {
                6 => match (ring + i) % 8 {
                    0 | 3 | 6 => ResourceNodeKind::PalmTree,
                    1 | 4 => ResourceNodeKind::PineTree,
                    2 | 5 => ResourceNodeKind::StoneOre,
                    _ => continue,
                },
                3 => match (ring + i) % 8 {
                    0 | 3 => ResourceNodeKind::PineTree,
                    1 | 4 => ResourceNodeKind::StoneOre,
                    2 | 5 => continue,
                    _ => ResourceNodeKind::PalmTree,
                },
                5 => {
                    if y < sea_y + 6.0 {
                        match (ring + i) % 5 {
                            0..=2 => ResourceNodeKind::PalmTree,
                            3 => ResourceNodeKind::StoneOre,
                            _ => continue,
                        }
                    } else {
                        match (ring + i) % 7 {
                            0 | 3 => ResourceNodeKind::PineTree,
                            1 | 4 => ResourceNodeKind::PalmTree,
                            2 | 5 => ResourceNodeKind::StoneOre,
                            _ => continue,
                        }
                    }
                }
                _ => match (ring + i) % 7 {
                    0 | 3 => ResourceNodeKind::PineTree,
                    1 | 4 => ResourceNodeKind::PalmTree,
                    2 | 5 => ResourceNodeKind::StoneOre,
                    _ => continue,
                },
            };
            if scene_trees && kind.is_tree() {
                continue;
            }
            let kind = if kind == ResourceNodeKind::StoneOre { ore_kind(&mut ore_rng, false) } else { kind };
            nodes.push(ReplicatedResourceNode {
                id: next_id,
                kind,
                pos: Vec3::new(x, y, z),
                yaw: theta * 1.7,
                hp: kind.max_hp(),
                max_hp: kind.max_hp(),
                respawn_secs: 0.0,
            });
            next_id = next_id.saturating_add(1);
        }
    }
    if terrain.chunk_bounds.len() > 20 {
        let min_x = (terrain.min_xz.x.floor() as i32).max(-4800);
        let max_x = (terrain.max_xz.x.ceil() as i32).min(4800);
        let min_z = (terrain.min_xz.y.floor() as i32).max(-4800);
        let max_z = (terrain.max_xz.y.ceil() as i32).min(4800);
        if min_x < max_x && min_z < max_z {
            for (ix, gx) in (min_x..=max_x).step_by(280).enumerate() {
                for (iz, gz) in (min_z..=max_z).step_by(280).enumerate() {
                    let jx = (((ix * 73 + iz * 37) % 140) as f32) - 70.0;
                    let jz = (((ix * 41 + iz * 89) % 140) as f32) - 70.0;
                    let x = gx as f32 + jx;
                    let z = gz as f32 + jz;
                    if Vec2::new(x, z).distance_squared(hub) < 265.0 * 265.0 {
                        continue;
                    }
                    let Some((y, n)) = terrain.sample_height_and_normal(x, z) else {
                        continue;
                    };
                    if y <= sea_y + 0.6 || n.y < 0.76 {
                        continue;
                    }
                    let kind = if y < sea_y + 8.0 {
                        ResourceNodeKind::PalmTree
                    } else {
                        match (ix + iz) % 7 {
                            0 | 3 => ResourceNodeKind::PineTree,
                            1 | 4 => ResourceNodeKind::PalmTree,
                            2 | 5 => ResourceNodeKind::StoneOre,
                            _ => continue,
                        }
                    };
                    if scene_trees && kind.is_tree() {
                        continue;
                    }
                    let kind = if kind == ResourceNodeKind::StoneOre {
                        boulders += 1;
                        rare_ore(boulders, ore_kind(&mut ore_rng, titanium_map))
                    } else {
                        kind
                    };
                    let yaw = ((ix * 19 + iz * 53) % 360) as f32 * 0.01745;
                    nodes.push(ReplicatedResourceNode {
                        id: next_id,
                        kind,
                        pos: Vec3::new(x, y, z),
                        yaw,
                        hp: kind.max_hp(),
                        max_hp: kind.max_hp(),
                        respawn_secs: 0.0,
                    });
                    next_id = next_id.saturating_add(1);
                }
            }
        }
    }
    next_id = place_loot_boxes(terrain, &mut nodes, next_id);
    next_id = place_plants(terrain, &mut nodes, next_id);
    next_id = place_mine_clusters(terrain, &mut nodes, next_id);
    next_id = place_corals(terrain, &mut nodes, next_id);
    // Last, so that the nodes this port places stand at the front of the list.
    place_scene_trees(&scene, &mut nodes, next_id);
    nodes
}

/// Whether a scene object of this model is a tree to cut.
pub(crate) fn is_scene_tree(stem: &str) -> bool {
    stem.starts_with("tree_") || is_cactus(stem)
}

/// [observed] The models of cfg.TreeCfg 18-22.
fn is_cactus(stem: &str) -> bool {
    stem.starts_with("plant_xianrenzhang_")
}

/// Where the trunk of each tree model stands: its radius and its offset (x, z) from the
/// model's origin, in metres at scale 1. Measured on the models 1 m up, lower on those that
/// end below that; a clump or a tree of two stems gets one cylinder [designed].
const TREE_TRUNKS: [(&str, f32, f32, f32); 51] = [
    ("tree_baihuashu_01", 0.35, 0.1, 0.0),
    ("tree_baihuashu_02", 0.25, 0.1, 0.0),
    ("tree_baihuashu_03", 0.35, 0.1, 0.0),
    ("tree_gaoshanshu_01", 0.75, 0.1, -0.25),
    ("tree_gaoshanshu_02", 0.75, 0.1, -0.25),
    ("tree_gaoshanshu_03", 0.75, 0.1, -0.25),
    ("tree_gaoshanshu_04", 0.65, 0.1, -0.2),
    ("tree_hongshu_01", 0.1, 0.0, 0.0),
    ("tree_hongshu_02", 0.2, 0.1, -0.05),
    ("tree_hongshu_03", 0.6, 0.15, -0.05),
    ("tree_hongshu_04", 0.1, 0.0, 0.0),
    ("tree_hongshu_05", 0.3, 0.05, -0.15),
    ("tree_hongshu_06", 0.25, 0.0, -0.1),
    ("tree_hongshu_07", 2.6, 0.15, -0.55),
    ("tree_hongshugen_02", 1.5, -0.5, 0.1),
    ("tree_hongshugen_03", 1.2, 0.0, 0.15),
    ("tree_luhui_01", 1.3, 0.1, -0.1),
    ("tree_luhui_02", 1.3, -0.15, -0.15),
    ("tree_kushu_01", 0.65, 0.0, 0.2),
    ("tree_kushu_02", 0.65, 0.0, -0.2),
    ("tree_kushu_03", 1.2, 2.1, 1.6),
    ("tree_kushu_04", 0.3, 0.75, 1.9),
    ("tree_kushu_05", 0.5, 0.1, 0.2),
    ("tree_kushu_06", 0.45, 0.45, 0.55),
    ("tree_redaishu_01", 0.25, 0.0, 0.0),
    ("tree_redaiyulinshu_01", 2.8, 0.0, -0.25),
    ("tree_redaiyulinshu_02", 2.9, 0.0, -0.2),
    ("tree_redaiyulinshu_03", 1.0, 0.0, -0.1),
    ("tree_shamolvshu_01", 0.7, -0.1, -0.2),
    ("tree_shamolvshu_02", 0.85, 0.3, 0.15),
    ("tree_shamolvshu_03", 0.85, -0.05, 0.0),
    ("tree_shamolvshu_04", 0.25, 0.0, 0.0),
    ("tree_songshu_01", 0.75, -0.1, -0.05),
    ("tree_songshu_02", 0.75, -0.1, -0.05),
    ("tree_tongyongshu_01", 0.7, 0.0, -0.2),
    ("tree_tongyongshu_02", 0.65, 0.5, 0.0),
    ("tree_tongyongshu_03", 0.9, 0.2, 0.6),
    ("tree_tongyongshu_04", 0.55, 1.35, 1.2),
    ("tree_tongyongshu_05", 0.55, 1.35, 1.2),
    ("tree_tongyongxiaoshu_01", 0.25, 0.0, 0.3),
    ("tree_tongyongxiaoshu_02", 0.2, 0.2, 0.1),
    ("tree_yezishu_01", 0.55, 0.1, 0.1),
    ("tree_yezishu_02", 1.0, 2.0, 0.0),
    ("tree_zhuzi_01", 0.2, 0.0, 0.1),
    ("tree_zhuzi_02", 1.3, 0.55, 0.5),
    ("tree_zonglvshu_01", 0.55, 0.1, 0.1),
    ("plant_xianrenzhang_01", 0.3, -0.1, 0.0),
    ("plant_xianrenzhang_02", 0.3, -0.3, 0.3),
    ("plant_xianrenzhang_03", 0.4, 0.2, -0.1),
    ("plant_xianrenzhang_04", 1.4, -0.1, 0.1),
    ("plant_xianrenzhang_05", 2.1, 0.7, -0.5),
];

/// The node of an instance of a scene object that is one to cut: its kind and where its
/// trunk stands.
fn scene_node(scene: &MapSceneObjectsDb, instance: &SceneObjectInstance) -> Option<(ResourceNodeKind, Vec3)> {
    let prefab = &scene.prefabs[usize::from(instance.prefab_idx)];
    if !is_scene_tree(&prefab.stem) {
        return None;
    }
    let (radius, x, z) = TREE_TRUNKS.iter().find(|trunk| trunk.0 == prefab.stem)
        .map_or((0.5, 0.0, 0.0), |&(_, radius, x, z)| (radius, x, z));
    let scale = instance.scale.x;
    // As high as the model, up to the height of our own trees.
    let height = (prefab.local_max.y * scale).clamp(0.5, 4.2);
    let kind = if is_cactus(&prefab.stem) { ResourceNodeKind::MapCactus } else { ResourceNodeKind::MapTree };
    let kind = kind((radius * scale * 10.0).round().max(2.0) as u8, (height * 10.0).round() as u8);
    Some((kind, instance.pos + instance.rotation * Vec3::new(x * scale, 0.0, z * scale)))
}

/// Adds a node for every tree of the map's scene objects, in their order.
fn place_scene_trees(scene: &MapSceneObjectsDb, nodes: &mut Vec<ReplicatedResourceNode>, mut next_id: u16) {
    for instance in &scene.instances {
        let Some((kind, pos)) = scene_node(scene, instance) else {
            continue;
        };
        nodes.push(ReplicatedResourceNode {
            id: next_id,
            kind,
            pos,
            yaw: 0.0,
            hp: kind.max_hp(),
            max_hp: kind.max_hp(),
            respawn_secs: 0.0,
        });
        let Some(id) = next_id.checked_add(1) else {
            return;
        };
        next_id = id;
    }
}

/// The node of every instance of the map's scene objects that has one, by the instance's
/// index; `nodes` are those [`generate_default_resource_nodes`] made for the map of `scene`.
pub fn scene_node_ids(scene: &MapSceneObjectsDb, nodes: &[ReplicatedResourceNode]) -> HashMap<u32, u16> {
    let instances = (0..).zip(&scene.instances)
        .filter(|(_, instance)| scene_node(scene, instance).is_some());
    let placed = nodes.iter().filter(|node| node.kind.is_scene());
    instances.zip(placed).map(|((index, _), node)| (index, node.id)).collect()
}

/// Leaves out the ore that a mode bars: `cfg.ModeBlockDropCfg` lists the energy ore and
/// its nodes for mode 18 [observed rows]; that this takes the nodes away is [inferred].
pub fn remove_barred_nodes(nodes: &mut Vec<ReplicatedResourceNode>, mode_id: i32) {
    let blocks = &GameTables::shared().mode_blocks;
    nodes.retain(|node| {
        !node.kind.mine_id().is_some_and(|mine| {
            blocks.iter().any(|row| row.id == mine && row.mode_list.contains(&mode_id))
        })
    });
}

/// [designed] One energy and one copper spot among every 50 boulder spots of the grid. A
/// titanium spot stays.
fn rare_ore(boulder: u32, ore: ResourceNodeKind) -> ResourceNodeKind {
    match boulder % 50 {
        _ if ore == ResourceNodeKind::TitaniumOre => ore,
        10 => ResourceNodeKind::EnergyOre,
        35 => ResourceNodeKind::CopperOre,
        _ => ore,
    }
}

/// [designed] The maps with coral, its count on each and the depth of the sea bed it stands on.
const CORAL_MAPS: [i32; 3] = [1, 2, 5];
const CORALS_PER_MAP: usize = 60;
const CORAL_DEPTH_M: std::ops::RangeInclusive<f32> = 2.0..=10.0;
const CORAL_SEED: u64 = 0x3_0000_0000;

/// Adds the coral of a map to `nodes`, on the sea bed and the same on the server and on
/// every client.
fn place_corals(terrain: &TerrainColliderGrid, nodes: &mut Vec<ReplicatedResourceNode>, mut next_id: u16) -> u16 {
    if !CORAL_MAPS.contains(&terrain.map_id) {
        return next_id;
    }
    let mut rng = LootRng::new(CORAL_SEED ^ u64::from(terrain.map_id.unsigned_abs()));
    let low = terrain.min_xz.max(Vec2::splat(-4800.0));
    let high = terrain.max_xz.min(Vec2::splat(4800.0));
    let mut placed = 0;
    for _ in 0..CORALS_PER_MAP * 400 {
        if placed == CORALS_PER_MAP {
            break;
        }
        let at = low + Vec2::new(rng.unit(), rng.unit()) * (high - low);
        let yaw = rng.unit() * std::f32::consts::TAU;
        let Some((y, _)) = terrain.sample_height_and_normal(at.x, at.y) else {
            continue;
        };
        if !CORAL_DEPTH_M.contains(&(terrain.sea_level_y - y))
            || nodes.iter().any(|node| node.pos.xz().distance_squared(at) < 3.0 * 3.0)
        {
            continue;
        }
        nodes.push(ReplicatedResourceNode {
            id: next_id,
            kind: ResourceNodeKind::Coral,
            pos: Vec3::new(at.x, y, at.y),
            yaw,
            hp: PLANT_HP,
            max_hp: PLANT_HP,
            respawn_secs: 0.0,
        });
        next_id = next_id.saturating_add(1);
        placed += 1;
    }
    next_id
}

/// Seeds of the rolls that lay out a map. [designed]
const ORE_SEED: u64 = 0x1_0000_0000;
const PLANT_SEED: u64 = 0x2_0000_0000;

/// [designed] The maps with titanium; which areas have it in the original is unknown.
const TITANIUM_MAPS: [i32; 3] = [1, 2, 5];

/// [designed] What stands on an ore spot, in percent: stone 50, iron 30, sulfur 18 and
/// titanium 2. Titanium stands only on the grid spots, which lie far from the hub, of
/// [`TITANIUM_MAPS`]; its share is stone elsewhere.
fn ore_kind(rng: &mut LootRng, titanium_here: bool) -> ResourceNodeKind {
    match rng.below(100) {
        0..50 => ResourceNodeKind::StoneOre,
        50..80 => ResourceNodeKind::IronOre,
        80..98 => ResourceNodeKind::SulfurOre,
        _ if titanium_here => ResourceNodeKind::TitaniumOre,
        _ => ResourceNodeKind::StoneOre,
    }
}

/// The side of the canvas that the labels of a map are placed on, as
/// `ui/map_landmarks.rs` draws them.
const MAP_CANVAS: f32 = 8640.0;

/// The world x, z of a map label at `east`, `north` of the canvas, whose picture is the
/// whole map flipped on both axes.
fn label_place(map_id: i32, east: f32, north: f32) -> Vec2 {
    let spec = map_world_spec(map_id);
    spec.map_center_xz + Vec2::new(-east, north) * (2.0 * spec.map_half_extent / MAP_CANVAS)
}

/// The mines the maps name, as (map, x and z, ore) [observed labels]: map 2 from
/// `map_map2new.pois.json`, map 5 from `cfg.MapIconCfg` 153 and 164, and the base from
/// the names painted on its map art, read off the picture [inferred]. [designed] Which
/// ore the two of map 5 hold: their labels name none.
fn named_mines() -> [(i32, Vec2, ResourceNodeKind); 6] {
    [
        (2, label_place(2, -2784.0, 2634.0), ResourceNodeKind::IronOre),
        (2, label_place(2, -2207.0, -531.0), ResourceNodeKind::SulfurOre),
        (5, label_place(5, 3342.0, -58.0), ResourceNodeKind::IronOre),
        (5, label_place(5, -188.0, -259.0), ResourceNodeKind::SulfurOre),
        (BASE_MAP_ID, Vec2::new(-2690.0, 2260.0), ResourceNodeKind::IronOre),
        (BASE_MAP_ID, Vec2::new(-1650.0, 2430.0), ResourceNodeKind::SulfurOre),
    ]
}
/// [designed] The spots of a named mine.
const MINE_SPOTS: usize = 6;

/// Adds the clusters of the named mines of a map: spots on a spiral out from the label,
/// leaving out those under water or on a slope.
fn place_mine_clusters(
    terrain: &TerrainColliderGrid,
    nodes: &mut Vec<ReplicatedResourceNode>,
    mut next_id: u16,
) -> u16 {
    for (_, mine, kind) in named_mines().into_iter().filter(|mine| mine.0 == terrain.map_id) {
        let mut placed = 0;
        // [designed] Outwards by the golden angle, to about 80 m.
        for step in 0..400_u16 {
            if placed == MINE_SPOTS {
                break;
            }
            let angle = f32::from(step) * 2.399_963;
            let at = mine + Vec2::from_angle(angle) * (4.0 * f32::from(step).sqrt());
            let Some((y, normal)) = terrain.sample_height_and_normal(at.x, at.y) else {
                continue;
            };
            if y <= terrain.sea_level_y + 0.6
                || normal.y < 0.76
                || nodes.iter().any(|node| node.pos.xz().distance_squared(at) < 4.0 * 4.0)
            {
                continue;
            }
            nodes.push(ReplicatedResourceNode {
                id: next_id,
                kind,
                pos: Vec3::new(at.x, y, at.y),
                yaw: angle,
                hp: kind.max_hp(),
                max_hp: kind.max_hp(),
                respawn_secs: 0.0,
            });
            next_id = next_id.saturating_add(1);
            placed += 1;
        }
    }
    next_id
}

/// [designed] Loot boxes on a map: the first ones round the hub, the rest over the
/// whole map. The original's places are unknown.
const BOXES_PER_MAP: usize = 60;
const BOXES_NEAR_HUB: usize = 16;
/// [designed] The nearest and farthest a box or plant near the hub stands from it, in metres.
const HUB_RING: (f32, f32) = (24.0, 200.0);
/// [designed] The kinds in the order they are placed, as indices into [`LOOT_BOXES`]:
/// every kind stands near the hub, and the senior ammo crate is the rarest.
const BOX_ORDER: [u8; 15] = [0, 2, 5, 1, 3, 4, 7, 0, 2, 5, 3, 1, 7, 4, 6];
/// [designed] Wild plants on a map, the three kinds in equal parts, placed as the boxes are.
/// The original's plants come from its server, so their places are unknown.
const PLANTS_PER_MAP: usize = 60;
const PLANTS_NEAR_HUB: usize = 18;
const PLANT_KINDS: [ResourceNodeKind; 3] =
    [ResourceNodeKind::Nettle, ResourceNodeKind::Berry, ResourceNodeKind::Mushroom];

/// Adds the loot boxes of a map to `nodes` and returns the next free id.
fn place_loot_boxes(
    terrain: &TerrainColliderGrid,
    nodes: &mut Vec<ReplicatedResourceNode>,
    next_id: u16,
) -> u16 {
    let seed = u64::from(terrain.map_id.unsigned_abs());
    scatter(terrain, nodes, next_id, seed, (BOXES_PER_MAP, BOXES_NEAR_HUB), |index| {
        ResourceNodeKind::LootBox(BOX_ORDER[index % BOX_ORDER.len()])
    })
}

/// Adds the wild plants of a map to `nodes` and returns the next free id.
fn place_plants(
    terrain: &TerrainColliderGrid,
    nodes: &mut Vec<ReplicatedResourceNode>,
    next_id: u16,
) -> u16 {
    let seed = PLANT_SEED ^ u64::from(terrain.map_id.unsigned_abs());
    scatter(terrain, nodes, next_id, seed, (PLANTS_PER_MAP, PLANTS_NEAR_HUB), |index| {
        PLANT_KINDS[index % PLANT_KINDS.len()]
    })
}

/// Puts up to `count` nodes on dry, level ground clear of the other nodes, the first
/// `near` of them round the hub and outside the base's clearing; `kind_of` names each
/// by its index. The same on the server and on every client.
fn scatter(
    terrain: &TerrainColliderGrid,
    nodes: &mut Vec<ReplicatedResourceNode>,
    mut next_id: u16,
    seed: u64,
    (count, near): (usize, usize),
    kind_of: impl Fn(usize) -> ResourceNodeKind,
) -> u16 {
    let mut rng = LootRng::new(seed);
    let hub = terrain.spawn_xz;
    let low = terrain.min_xz.max(Vec2::splat(-4800.0));
    let high = terrain.max_xz.min(Vec2::splat(4800.0));
    let base = terrain.map_id == BASE_MAP_ID;
    let near_min = if base { HUB_RING.0.max(BASE_CLEAR_RADIUS + 1.0) } else { HUB_RING.0 };
    let mut placed = 0;
    for _ in 0..count * 200 {
        if placed == count {
            break;
        }
        let at = if placed < near {
            let angle = rng.unit() * std::f32::consts::TAU;
            let radius = near_min + rng.unit() * (HUB_RING.1 - near_min);
            hub + Vec2::from_angle(angle) * radius
        } else {
            low + Vec2::new(rng.unit(), rng.unit()) * (high - low)
        };
        let yaw = rng.unit() * std::f32::consts::TAU;
        if base && at.distance(BASE_SPOT) < BASE_CLEAR_RADIUS {
            continue;
        }
        let Some((y, normal)) = terrain.sample_height_and_normal(at.x, at.y) else {
            continue;
        };
        if y <= terrain.sea_level_y + 0.6
            || normal.y < 0.76
            || nodes.iter().any(|node| node.pos.xz().distance_squared(at) < 3.0 * 3.0)
        {
            continue;
        }
        let kind = kind_of(placed);
        nodes.push(ReplicatedResourceNode {
            id: next_id,
            kind,
            pos: Vec3::new(at.x, y, at.y),
            yaw,
            hp: kind.max_hp(),
            max_hp: kind.max_hp(),
            respawn_secs: 0.0,
        });
        next_id = next_id.saturating_add(1);
        placed += 1;
    }
    next_id
}

/// Deterministic Phase 4 patrol monster & Port War-Mech boss spawns around walkable island terrain.
pub fn generate_default_enemies(terrain: &TerrainColliderGrid) -> Vec<ReplicatedEnemy> {
    let tables = GameTables::shared();
    let mut enemies = Vec::new();
    let mut next_id = 1_u16;
    let hub = terrain.spawn_xz;
    let sea_y = terrain.sea_level_y;

    // The beginner island: no bosses, only 4 distant training targets on the far northern ridge.
    if terrain.map_id == BEGINNER_ISLAND_MAP_ID {
        for (i, &(x, z, kind)) in [
            (3290.0_f32, 1135.0_f32, EnemyKind::Infected),
            (3340.0, 1145.0, EnemyKind::Infected),
            (3395.0, 1140.0, EnemyKind::ArmoredInfected),
            (3445.0, 1125.0, EnemyKind::Infected),
        ]
        .iter()
        .enumerate()
        {
            let y = terrain.ground_y(x, z);
            if y < sea_y + 0.4 {
                continue;
            }
            let pos = Vec3::new(x, y, z);
            enemies.extend(ReplicatedEnemy::spawn(
                &tables,
                (i + 1) as u16,
                monster_ref(kind),
                pos,
                std::f32::consts::PI,
            ));
        }
        return enemies;
    }

    // 14 zombie runners & brute guards circling outer camp + road ridges (beyond initial spawn buffer).
    let rings: &[(f32, usize, EnemyKind)] = if terrain.map_id == BASE_MAP_ID {
        // [designed] The same monsters, kept well away from the base.
        &[
            (150.0, 8, EnemyKind::Infected),
            (220.0, 8, EnemyKind::Infected),
            (185.0, 4, EnemyKind::ArmoredInfected),
        ]
    } else {
        &[
            (36.0, 8, EnemyKind::Infected),
            (72.0, 8, EnemyKind::Infected),
            (54.0, 4, EnemyKind::ArmoredInfected),
        ]
    };
    for &(radius, count, kind) in rings {
        for i in 0..count {
            let mut theta = (i as f32 / count as f32) * std::f32::consts::TAU + radius * 0.11;
            // [designed] The base keeps all of them: a wet place moves round its ring to dry ground.
            if terrain.map_id == BASE_MAP_ID {
                let free = |turned: f32| {
                    let at = hub + Vec2::from_angle(turned) * radius;
                    terrain.ground_y(at.x, at.y) >= sea_y + 0.4
                        && enemies.iter().all(|enemy: &ReplicatedEnemy| enemy.pos.xz().distance(at) > 15.0)
                };
                let mut turns = (0..72).map(|step| theta + (step as f32 * 5.0).to_radians());
                theta = turns.find(|&turned| free(turned)).unwrap_or(theta);
            }
            let x = hub.x + theta.cos() * radius;
            let z = hub.y + theta.sin() * radius;
            let y = terrain.ground_y(x, z);
            if y < sea_y + 0.4 {
                continue;
            }
            let pos = Vec3::new(x, y, z);
            enemies.extend(ReplicatedEnemy::spawn(
                &tables,
                next_id,
                monster_ref(kind),
                pos,
                theta + std::f32::consts::PI,
            ));
            next_id = next_id.saturating_add(1);
        }
    }

    // [designed] The base has no world bosses of its own. The original's has a tank and an avenger
    // [cfg.HelpInfoCfg text], but where they stand is unknown.
    if terrain.map_id == BASE_MAP_ID {
        return enemies;
    }

    // The Port War-Mech, the helicopter and the tank. [designed] Where they stand is our own
    // choice, not game data. A boss shoots only while it is within its follow range of home, and
    // notices a player within its defence range, so each home is farther than both together from
    // the widest respawn ring. The offsets only give the direction from the hub.
    for (kind, toward, yaw, is_moving) in [
        (EnemyKind::PortBossMech, Vec2::new(34.0, -36.0), -0.75, false),
        (EnemyKind::BossHelicopter, Vec2::new(68.0, -58.0), 0.45, true),
        (EnemyKind::BossTank, Vec2::new(-56.0, 38.0), 1.1, true),
    ] {
        let id = next_id;
        next_id = next_id.saturating_add(1);
        let Some(spec) = MonsterSpec::from_tables(monster_ref(kind), &tables) else {
            continue;
        };
        let distance = MAX_RESPAWN_RADIUS + spec.follow_range + spec.defence_range + BOSS_SITE_MARGIN;
        // The ground a walking boss needs: its body and its patrol circle.
        let clear = if kind.is_airborne() { 0.0 } else { patrol_circle(kind, &spec).0.max(BOSS_BODY_RADIUS) };
        let Some(mut pos) = boss_site(terrain, toward.normalize(), distance, clear) else {
            continue;
        };
        if kind.is_airborne() {
            pos.y += 26.0;
        }
        if let Some(mut boss) = ReplicatedEnemy::spawn(&tables, id, monster_ref(kind), pos, yaw) {
            boss.is_moving = is_moving;
            enemies.push(boss);
        }
    }
    enemies
}

/// [designed] Spare metres between a player on the widest respawn ring and a boss's notice radius.
const BOSS_SITE_MARGIN: f32 = 5.0;
/// [designed] The level ground a walking boss needs round itself, at least.
const BOSS_BODY_RADIUS: f32 = 5.0;

/// The nearest dry, level and unobstructed site at least `distance` metres from the hub, searching
/// the direction `toward` first. `clear` is the radius that must be as good as the centre.
fn boss_site(terrain: &TerrainColliderGrid, toward: Vec2, distance: f32, clear: f32) -> Option<Vec3> {
    let hub = terrain.spawn_xz;
    // A grid without terrain has nothing to check.
    if terrain.triangle_count() == 0 {
        let pos = hub + toward * distance;
        return Some(Vec3::new(pos.x, terrain.sea_level_y + 0.35, pos.y));
    }
    let (min_b, max_b) = terrain.playable_bounds_xz(240.0);
    let dry_floor = |point: Vec2| {
        let (height, normal) = terrain.sample_height_and_normal(point.x, point.y)?;
        let dry = height > terrain.water_surface_y(point) + 0.4;
        let blocked = terrain.static_circle_blocked(point, 2.0, height + 0.5, height + 5.0)
            || terrain.sample_static_deck_y(point.x, point.y, height + 6.0).is_some_and(|deck| deck > height + 0.5);
        (dry && normal.y >= 0.76 && !blocked).then_some(height)
    };
    let site = |centre: Vec2| {
        if centre.cmplt(min_b).any() || centre.cmpgt(max_b).any() {
            return None;
        }
        let height = dry_floor(centre)?;
        let clear_round = [0.5, 1.0].iter().all(|part| {
            (0..12).all(|step| {
                let angle = step as f32 * std::f32::consts::TAU / 12.0;
                clear <= 0.0 || dry_floor(centre + Vec2::from_angle(angle) * clear * *part).is_some()
            })
        });
        clear_round.then_some(Vec3::new(centre.x, height, centre.y))
    };
    for ring in 0..60 {
        let radius = distance + ring as f32 * 6.0;
        // 0, +5, -5, +10, ... degrees off the wanted direction, all the way round.
        for turn in 0..72_i32 {
            let steps = if turn % 2 == 0 { -(turn / 2) } else { turn / 2 + 1 };
            let offset = Vec2::from_angle((steps * 5) as f32 * std::f32::consts::PI / 180.0);
            if let Some(found) = site(hub + offset.rotate(toward) * radius) {
                return Some(found);
            }
        }
    }
    None
}

/// Drivable / flyable / seafaring vehicle archetypes (`cfg.VehicleCfg.json`, `cfg.TankCfg.json`, `cfg.PlaneCfg.json`, `cfg.ShipCfg.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VehicleKind {
    OffroadJeep = 0,
    ArmoredTank = 1,
    GunshipHeli = 2,
    CustomShopTank = 3,
    Speedboat = 4,
    WoodenBoat = 5,
    CargoTruck = 6,
    HuracanSportsCar = 7,
}

impl VehicleKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::OffroadJeep,
            1 => Self::ArmoredTank,
            2 => Self::GunshipHeli,
            3 => Self::CustomShopTank,
            4 => Self::Speedboat,
            5 => Self::WoodenBoat,
            6 => Self::CargoTruck,
            7 => Self::HuracanSportsCar,
            _ => Self::OffroadJeep,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OffroadJeep => "Armored Humvee",
            Self::ArmoredTank => "Fierce Dragon Tank",
            Self::GunshipHeli => "Armed Helicopter",
            Self::CustomShopTank => "Custom Shop Tank",
            Self::Speedboat => "Patrol Speedboat",
            Self::WoodenBoat => "Coastal Boat",
            Self::CargoTruck => "Multi-Rocket Truck",
            Self::HuracanSportsCar => "Lamborghini Huracan",
        }
    }

    /// Uniform visual scale applied to the spawned GLB root so the chassis matches `half_extents`.
    pub fn visual_scale(self) -> f32 {
        match self {
            Self::OffroadJeep => 0.88,
            Self::ArmoredTank => 0.65,
            Self::GunshipHeli => 0.78,
            Self::CustomShopTank => 0.72,
            Self::CargoTruck => 0.75,
            Self::HuracanSportsCar => 0.92,
            _ => 1.0,
        }
    }

    /// World-space rolling radius (meters) of the real wheel meshes after [`Self::visual_scale`].
    pub fn wheel_radius(self) -> f32 {
        match self {
            Self::OffroadJeep => 0.50 * self.visual_scale(),
            Self::ArmoredTank => 0.43 * self.visual_scale(),
            Self::CustomShopTank => 0.385 * self.visual_scale(),
            Self::CargoTruck => 0.68 * self.visual_scale(),
            Self::HuracanSportsCar => 0.37 * self.visual_scale(),
            _ => 0.38,
        }
    }

    /// Whether this vehicle ships articulated real wheel nodes (`FL/FR/RL/RR`, `*_01..06`, or tank road wheels).
    pub fn has_real_wheels(self) -> bool {
        matches!(
            self,
            Self::OffroadJeep
                | Self::CargoTruck
                | Self::HuracanSportsCar
                | Self::ArmoredTank
                | Self::CustomShopTank
        )
    }

    pub fn vehicle_cfg_id(self) -> i32 {
        crate::sim::ids::vehicle_cfg_id(self)
    }

    pub fn car_cfg_id(self) -> Option<i32> {
        match self {
            Self::OffroadJeep => Some(86001),
            Self::CargoTruck => Some(86027),
            Self::ArmoredTank => Some(86009),
            Self::CustomShopTank => Some(86013),
            Self::HuracanSportsCar => Some(86049),
            _ => None,
        }
    }

    pub fn tank_cfg_id(self) -> Option<i32> {
        match self {
            Self::ArmoredTank => Some(86009),
            Self::CustomShopTank => Some(86013),
            _ => None,
        }
    }

    pub fn plane_cfg_id(self) -> Option<i32> {
        match self {
            Self::GunshipHeli => Some(86214),
            _ => None,
        }
    }

    pub fn is_aircraft(self) -> bool {
        matches!(self, Self::GunshipHeli)
    }

    pub fn is_watercraft(self) -> bool {
        matches!(self, Self::Speedboat | Self::WoodenBoat)
    }

    pub fn is_tank(self) -> bool {
        matches!(self, Self::ArmoredTank | Self::CustomShopTank)
    }

    /// Whether the seated driver is visibly exposed through an open deck, open frame, or glass cockpit
    /// (true for boats, cars, trucks, and helicopters; false only for enclosed steel tanks).
    pub fn exposes_driver_visual(self) -> bool {
        !self.is_tank()
    }

    /// Authentic driving clip name from `cfg.{Ship,Car,Plane}Cfg.json` & `role_animations.glb`.
    pub fn driver_anim_clip(self) -> &'static str {
        match self {
            Self::HuracanSportsCar => "zaiju_fenghuolunpaoche_jiashi",
            Self::GunshipHeli => "zuocang_jiashi01",
            Self::Speedboat | Self::WoodenBoat | Self::OffroadJeep | Self::CargoTruck => {
                "zaiju_jiashi01"
            }
            Self::ArmoredTank | Self::CustomShopTank => "zaiju_jiashi03",
        }
    }

    pub fn half_extents(self) -> Vec3 {
        match self {
            Self::OffroadJeep => Vec3::new(1.3, 1.0, 2.3),
            Self::ArmoredTank => Vec3::new(1.8, 1.3, 2.9),
            Self::GunshipHeli => Vec3::new(2.2, 1.6, 3.8),
            Self::CustomShopTank => Vec3::new(1.9, 1.35, 3.0),
            Self::Speedboat => Vec3::new(1.2, 0.9, 3.2),
            Self::WoodenBoat => Vec3::new(1.3, 1.1, 3.7),
            Self::CargoTruck => Vec3::new(1.5, 1.4, 3.3),
            Self::HuracanSportsCar => Vec3::new(1.15, 0.75, 2.25),
        }
    }

    /// Solid hull half-extents for bullet/melee raycasting (open-deck watercraft keep a low hull
    /// box below the gunwales so open air above the deck never blocks shots).
    pub fn hull_raycast_half_extents(self) -> Vec3 {
        match self {
            Self::Speedboat => Vec3::new(1.15, 0.44, 3.15),
            Self::WoodenBoat => Vec3::new(1.25, 0.52, 3.65),
            _ => self.half_extents(),
        }
    }

    /// Exact local driver seat offset from `model_origin()` extracted from each vehicle's GLB
    /// `seat_0` / `seats_0` / `seat1` attach node scaled by [`Self::visual_scale`].
    pub fn seat_offset(self) -> Vec3 {
        let s = self.visual_scale();
        match self {
            Self::OffroadJeep => Vec3::new(0.7138, 0.9075, 0.3632) * s,
            Self::ArmoredTank => Vec3::new(0.585, 1.0, 0.247) * s,
            Self::GunshipHeli => Vec3::new(0.0, 0.98, 1.80) * s,
            Self::CustomShopTank => Vec3::new(0.585, 1.0, 0.247) * s,
            Self::Speedboat => Vec3::new(-0.468, 0.672, 0.588) * s,
            Self::WoodenBoat => Vec3::new(-0.315, 0.907, 0.240) * s,
            Self::CargoTruck => Vec3::new(0.80, 2.00, 3.65) * s,
            Self::HuracanSportsCar => Vec3::new(0.39, 0.44, 0.03) * s,
        }
    }
}

pub fn ground_vehicle_rotation<'a>(
    terrain: &TerrainColliderGrid,
    structures: impl Iterator<Item = &'a ReplicatedStructure> + Clone,
    vehicle: &ReplicatedVehicle,
) -> Quat {
    let pos = vehicle.pos;
    let yaw = Quat::from_rotation_y(vehicle.yaw);
    let travel = vehicle.kind.suspension_travel();
    let support = wheel_support(vehicle.kind, pos.xz(), vehicle.forward_xz().xz(), pos.y + travel, |point, ceiling| {
        sample_surface_height(terrain, structures.clone(), point.x, point.y, ceiling)
    });
    let contact = (1.0 - (pos.y - support.height).max(0.0) / travel).clamp(0.0, 1.0);
    if contact == 0.0 {
        return vehicle.rotation();
    }
    let pitch = -support.grade.atan() * contact;
    let roll = support.bank.atan() * contact;
    yaw * Quat::from_euler(EulerRot::YXZ, 0.0, pitch, roll) * vehicle.attitude.tilt()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleAttitude {
    pub pitch: f32,
    pub roll: f32,
    pub roll_rate: f32,
}

impl VehicleAttitude {
    fn tilt(self) -> Quat { Quat::from_euler(EulerRot::XYZ, self.pitch, 0.0, self.roll) }

    pub fn pack(self) -> [i8; 3] {
        let scale = 127.0 / std::f32::consts::PI;
        [(self.pitch * scale).round() as i8, (self.roll * scale).round() as i8, (self.roll_rate * 16.0).round() as i8]
    }

    pub fn unpack(bytes: [i8; 3]) -> Self {
        let scale = std::f32::consts::PI / 127.0;
        Self { pitch: f32::from(bytes[0]) * scale, roll: f32::from(bytes[1]) * scale, roll_rate: f32::from(bytes[2]) / 16.0 }
    }
}

/// Authoritative Phase 5 replicated vehicle state (`OP_ENTER_EXIT_VEHICLE` + `NetVehicleDto`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplicatedVehicle {
    pub id: u16,
    /// The `cfg.VehicleCfg` row: the identity of the vehicle.
    pub cfg_id: i32,
    /// The chassis class: geometry, physics and behaviour.
    pub kind: VehicleKind,
    /// The model of the row's `abPath`.
    pub glb_stem: Arc<str>,
    pub pos: Vec3,
    pub yaw: f32,
    pub attitude: VehicleAttitude,
    pub velocity: Vec3,
    pub hp: u32,
    pub max_hp: u32,
    pub fuel: f32,
    pub max_fuel: f32,
    /// Fuel burnt per metre (`VehicleCfg.fuelConsume`); client and server both take it from the row.
    pub fuel_consume: f32,
    pub driver_id: u16,
    pub weapon_cooldown: f32,
}

impl ReplicatedVehicle {
    /// The middle of the hull that rays and blasts meet.
    pub fn center(&self) -> Vec3 {
        self.model_origin() + self.rotation() * (Vec3::Y * self.kind.hull_raycast_half_extents().y)
    }

    /// The point of the hull nearest to `point`.
    pub fn closest_point(&self, point: Vec3) -> Vec3 {
        let (center, rotation) = (self.center(), self.rotation());
        let half = self.kind.hull_raycast_half_extents();
        center + rotation * (rotation.inverse() * (point - center)).clamp(-half, half)
    }

    /// A whole, parked vehicle with the HP, tank, consumption and model of its `cfg.VehicleCfg`
    /// row; `None` without a row. Every vehicle is built here.
    pub(crate) fn spawn(tables: &GameTables, id: u16, cfg_id: i32, pos: Vec3, yaw: f32) -> Option<Self> {
        let row = tables.vehicles.iter().find(|row| row.id == cfg_id)?;
        let kind = vehicle_chassis(cfg_id, row.vehicle_type)?;
        let spec = VehicleCombatSpec::chassis(row);
        Some(Self {
            id,
            cfg_id,
            kind,
            glb_stem: model_stem(&row.ab_path).into(),
            pos,
            yaw,
            attitude: default(),
            velocity: Vec3::ZERO,
            hp: spec.max_hp,
            max_hp: spec.max_hp,
            fuel: spec.max_fuel,
            max_fuel: spec.max_fuel,
            fuel_consume: spec.fuel_consume,
            driver_id: 0,
            weapon_cooldown: 0.0,
        })
    }

    /// Whether this is the row its chassis class was built from. The `[K]` skins are models of
    /// those rows only.
    pub fn is_chassis_row(&self) -> bool {
        self.cfg_id == self.kind.vehicle_cfg_id()
    }

    pub fn rotation(&self) -> Quat { Quat::from_rotation_y(self.yaw) * self.attitude.tilt() }

    pub fn model_origin(&self) -> Vec3 {
        if self.kind.has_real_wheels() {
            let rot = self.rotation();
            let up = rot * Vec3::Y;
            let inv_t = ((0.5 - up.y) / 0.5).clamp(0.0, 1.0);
            let pivot_h = self.kind.wheel_radius()
                + (self.kind.half_extents().y - self.kind.wheel_radius()) * inv_t;
            self.pos + (Vec3::Y - up) * pivot_h
        } else {
            self.pos
        }
    }

    /// World-space `(seat_pos, seat_rot)` of the primary driver seat (`seat_0`).
    pub fn driver_seat_world_pose(&self) -> (Vec3, Quat) {
        let rot = self.rotation();
        (self.model_origin() + rot * self.kind.seat_offset(), rot)
    }

    pub fn forward_speed(&self) -> f32 {
        self.velocity.dot(self.forward_xz())
    }

    pub fn forward_xz(&self) -> Vec3 {
        Vec3::new(self.yaw.sin(), 0.0, self.yaw.cos()).normalize_or(Vec3::Z)
    }

    /// The tank in whole percent, as sent to clients. It rounds up and is 0 only once the engine
    /// stops, so that client prediction never stalls a vehicle the server still drives.
    pub fn fuel_pct(&self) -> u8 {
        if self.max_fuel <= 0.0 || self.fuel <= 0.1 {
            0
        } else {
            (self.fuel * 100.0 / self.max_fuel).clamp(0.0, 100.0).ceil() as u8
        }
    }
}

/// The model name in a row's `abPath` ("model/hanma.ab" is "hanma").
fn model_stem(ab_path: &str) -> &str {
    let file = ab_path.rsplit('/').next().unwrap_or(ab_path);
    file.strip_suffix(".ab").unwrap_or(file)
}

/// The model of the `cfg.VehicleCfg` row that stands for a chassis class.
pub fn chassis_model_stem(kind: VehicleKind) -> String {
    let id = kind.vehicle_cfg_id();
    let tables = GameTables::shared();
    let row = tables.vehicles.iter().find(|row| row.id == id);
    row.map_or_else(String::new, |row| model_stem(&row.ab_path).to_owned())
}

/// [designed] The boats moored in deep water off the coastal maps. No vehicle stands on land
/// until somebody brings one out.
pub fn generate_default_vehicles(terrain: &TerrainColliderGrid) -> Vec<ReplicatedVehicle> {
    let sea_y = terrain.sea_level_y;
    let mut vehicles = Vec::new();
    let tables = GameTables::shared();
    let water_moorings: &[(f32, f32, f32, VehicleKind)] = match terrain.map_id {
        2 => &[(-5240., 2560., 0.2, VehicleKind::Speedboat), (-5260., 2560., 0.4, VehicleKind::WoodenBoat)],
        4 => &[(-1630., 1030., 0.2, VehicleKind::Speedboat), (-1650., 1030., 0.4, VehicleKind::WoodenBoat)],
        5 => &[
            (-1250.0, 940.0, 1.2, VehicleKind::Speedboat),
            (-1220.0, 970.0, -0.8, VehicleKind::WoodenBoat),
        ],
        3 => &[
            (-1490.0, 1395.0, 0.4, VehicleKind::Speedboat),
            (-1470.0, 1365.0, 0.2, VehicleKind::WoodenBoat),
        ],
        6 => &[
            (3360.0, 770.0, 3.1, VehicleKind::Speedboat),
            (3390.0, 1220.0, 0.0, VehicleKind::WoodenBoat),
        ],
        _ => &[],
    };
    for &(wx, wz, yaw, kind) in water_moorings {
        if !terrain.chunk_bounds.is_empty() && terrain.seafloor_y(wx, wz) < sea_y - 0.8 {
            let next_id = vehicles.len() as u16 + 1;
            let pos = Vec3::new(wx, sea_y - 0.12, wz);
            vehicles.extend(ReplicatedVehicle::spawn(&tables, next_id, kind.vehicle_cfg_id(), pos, yaw));
        }
    }
    vehicles
}

/// Driver control snapshot passed into [`step_vehicle_kinematics`].
#[derive(Debug, Clone, Copy, Default)]
pub struct VehicleDriveInput {
    pub throttle: f32,
    pub steer: f32,
    pub ascend: bool,
    pub descend: bool,
    pub boost: bool,
}

/// Surface/obstacle contact category emitted by [`step_vehicle_kinematics_with_impact`] when a
/// moving vehicle collides with world geometry or slams down from air.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleImpactKind {
    WallOrObstacle,
    Shoreline,
    HardLandingGround,
    HardLandingWater,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleImpactEvent {
    pub kind: VehicleImpactKind,
    pub impact_speed: f32,
}

/// Pure-Bevy kinematics for ground vehicles, tanks, boats, and helicopters, with terrain safety bounds.
pub fn step_vehicle_kinematics(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    vehicle: &mut ReplicatedVehicle,
    input: VehicleDriveInput,
    dt: f32,
) {
    let _ = step_vehicle_kinematics_with_impact(terrain, structures, vehicle, input, dt);
}

/// Steps vehicle kinematics and returns the strongest collision impulse (`>= 1.6 m/s`) encountered
/// during the tick for authentic crash/scrape/splash audio.
pub fn step_vehicle_kinematics_with_impact(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    vehicle: &mut ReplicatedVehicle,
    input: VehicleDriveInput,
    dt: f32,
) -> Option<VehicleImpactEvent> {
    let mut best_impact: Option<VehicleImpactEvent> = None;
    let mut record_impact = |kind: VehicleImpactKind, speed: f32| {
        if speed >= 1.6
            && best_impact.is_none_or(|prev| speed > prev.impact_speed)
        {
            best_impact = Some(VehicleImpactEvent {
                kind,
                impact_speed: speed,
            });
        }
    };
    let throttle_input = input.throttle;
    let steer_input = input.steer;
    let ascend = input.ascend;
    let descend = input.descend;
    let boost = input.boost;
    if dt <= 0.0 {
        return None;
    }
    let dt = dt.min(0.1);
    vehicle.weapon_cooldown = (vehicle.weapon_cooldown - dt).max(0.0);

    let upright = !vehicle.kind.has_real_wheels() || vehicle.attitude.roll.cos() > 0.0;
    let has_driver = vehicle.driver_id != 0 && upright;
    let has_fuel = vehicle.fuel > 0.1;
    let throttle = if has_driver && has_fuel {
        throttle_input.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let steer = if has_driver && has_fuel {
        steer_input.clamp(-1.0, 1.0)
    } else {
        0.0
    };

    let boost_mult = if boost && throttle > 0.1 && has_fuel {
        1.32
    } else {
        1.0
    };
    let land = !vehicle.kind.is_aircraft() && !vehicle.kind.is_watercraft();
    let speed = vehicle.forward_speed();
    // Tuning comes from the decompiled `cfg.{Car,Ship,Plane,Vehicle}Cfg` rows (CarController /
    // ShipControll / TankVehicle / HelicopterController inputs) instead of hand-picked constants.
    let handling = Handling::for_kind(vehicle.kind);
    let opposing_motion = land
        && !vehicle.kind.is_tank()
        && ((throttle < -0.05 && speed > 0.45) || (throttle > 0.05 && speed < -0.45));
    let target_speed = if opposing_motion {
        // CarController.GearBox + Engine: opposing pedal applies full brakeTorque down to zero
        // before shifting between forward and reverse gears.
        0.0
    } else if throttle >= 0.0 {
        throttle * if boost_mult > 1.0 { handling.boost } else { handling.forward }
    } else {
        throttle * handling.reverse
    };
    let accel = if throttle.abs() > 0.05 {
        if opposing_motion || throttle * speed < -0.35 {
            handling.brake
        } else {
            handling.acceleration * if boost_mult > 1.0 { 1.25 } else { 1.0 }
        }
    } else if land {
        3.2
    } else if vehicle.kind.is_watercraft() {
        4.8
    } else {
        8.5
    };

    let start_y = vehicle.pos.y;
    let surface_at = |pos: Vec3, step_up: f32| {
        sample_surface_height(terrain, structures, pos.x, pos.z, start_y + step_up)
    };
    let droop_slack = (vehicle.kind.suspension_travel() * 0.45).clamp(0.05, 0.10);
    let start_floor = land.then(|| surface_at(vehicle.pos, vehicle.kind.wheel_radius().max(0.45)));
    let supported = start_floor.is_some_and(|floor| vehicle.pos.y <= floor + droop_slack);
    if supported || !land {
        let previous_forward = vehicle.forward_xz();
        let support = land.then(|| {
            wheel_support(
                vehicle.kind,
                vehicle.pos.xz(),
                previous_forward.xz(),
                start_y + (vehicle.kind.wheel_radius() + vehicle.kind.suspension_travel()).max(0.65),
                |point, ceiling| sample_surface_height(terrain, structures, point.x, point.y, ceiling),
            )
        });
        let mut rolling_speed = speed;
        if let Some(sup) = support
            && (has_driver || speed.abs() > 0.1)
            && sup.grade.abs() < 1.35
        {
            rolling_speed -= 9.81 * sup.grade / (1.0 + sup.grade * sup.grade) * dt;
        }
        let mut driven_speed =
            rolling_speed + (target_speed - rolling_speed).clamp(-accel * dt, accel * dt);
        if opposing_motion && driven_speed * speed < 0.0 {
            driven_speed = 0.0;
        }
        let yaw_rate = if land && !vehicle.kind.is_tank() {
            // CarController: front-wheel angle blends from `steerAngle` to `highspeedSteerAngle`
            // as speed approaches `highspeedSteerAtSpeed`; lateral tire friction caps cornering Gs
            // (`~0.85..0.95g` scaled by vehicle mass) so heavy vehicles understeer/drift cleanly
            // instead of snapping or flipping.
            let blend = (driven_speed.abs() / handling.fast_at.max(0.1)).clamp(0.0, 1.0);
            let angle = steer * (handling.steer + (handling.fast_steer - handling.steer) * blend);
            let max_lat_accel = if vehicle.kind == VehicleKind::HuracanSportsCar {
                9.6
            } else if handling.mass_kg >= 10_000.0 {
                7.2
            } else {
                8.6
            };
            let limit = max_lat_accel / driven_speed.abs().max(1.0);
            (driven_speed * angle.tan() / vehicle.kind.wheelbase().max(0.5)).clamp(-limit, limit)
        } else if vehicle.kind.is_watercraft() {
            // ShipControll: heavy hull displacement scales rudder turn rate smoothly.
            let mass_factor = (1600.0 / handling.mass_kg.max(1000.0)).clamp(0.65, 1.05);
            steer * handling.steer * 1.85 * mass_factor * (driven_speed / 4.2).clamp(-1.0, 1.0)
        } else if vehicle.kind.is_tank() {
            // 40-ton TankVehicle tracks pivot deliberately with heavy hull inertia.
            steer * handling.steer * 1.85
        } else {
            // HelicopterController yaws with tail-rotor torque.
            steer * handling.steer * 2.4
        };
        vehicle.yaw -= yaw_rate * dt;
        let forward = vehicle.forward_xz();
        // CarController.SteerHelper: align wheel velocity vector toward the steered heading while
        // preserving natural mass momentum and lateral tire slip on hard high-speed corners.
        let steer_align = if land {
            let helper = if handling.mass_kg >= 10_000.0 { 0.55 } else { 0.68 };
            Quat::from_rotation_y(-yaw_rate * dt * helper) * vehicle.velocity.with_y(0.0)
        } else {
            vehicle.velocity.with_y(0.0)
        };
        let aligned_long = steer_align.dot(forward);
        let rolling = steer_align + forward * (driven_speed - aligned_long);
        let lateral_slip = rolling - forward * rolling.dot(forward);
        let grip = if land {
            if vehicle.kind.is_tank() {
                20.0
            } else if handling.mass_kg >= 10_000.0 {
                11.5
            } else {
                13.5
            }
        } else if vehicle.kind.is_watercraft() {
            2.4
        } else {
            1.2
        };
        let mut horizontal = rolling - lateral_slip * (1.0 - (-grip * dt).exp());
        if !upright { horizontal *= (-4.0 * dt).exp(); }
        let longitudinal_accel = (driven_speed - speed) / dt;
        let lateral_accel = yaw_rate * speed;
        if vehicle.kind.is_aircraft() {
            let blend = 1.0 - (-3.8 * dt).exp();
            let airborne = ascend || start_y > surface_at(vehicle.pos, 1.8).max(terrain.water_surface_y(vehicle.pos.xz()) + 0.25) + 0.35;
            let (pitch, roll) = if airborne { (throttle * 0.18, steer * 0.19) } else { (0.0, 0.0) };
            vehicle.attitude.pitch += (pitch - vehicle.attitude.pitch) * blend;
            vehicle.attitude.roll += (roll - vehicle.attitude.roll) * blend;
            if !airborne { horizontal *= (-10.0 * dt).exp(); }
        } else if vehicle.kind.is_watercraft() {
            let blend = 1.0 - (-3.4 * dt).exp();
            let target_pitch = (-longitudinal_accel * 0.0055).clamp(-0.09, 0.09);
            let target_roll = (-lateral_accel * 0.014).clamp(-0.15, 0.15);
            vehicle.attitude.pitch += (target_pitch - vehicle.attitude.pitch) * blend;
            vehicle.attitude.roll += (target_roll - vehicle.attitude.roll) * blend;
        } else {
            let attitude = &mut vehicle.attitude;
            if upright {
                // CarController.AntiRollBars + low `CarCfg.comY` (`0.36m`) + real `CarCfg.mass`:
                // suspension leans realistically (`~3..7 deg`) into corners with heavy shock damping
                // and strong anti-roll restoring bars, never flipping on flat ground from A/D steering.
                let track = vehicle.kind.track_half_width().max(0.75);
                let mass_tons = (handling.mass_tons_factor()).clamp(0.45, 1.0);
                let roll_lever = (handling.com_y / track).clamp(0.18, 0.42) * mass_tons;
                let cross_slope = support.map_or(0.0, |s| s.bank.clamp(-1.0, 1.0));
                let corner_torque = if vehicle.kind.is_tank() {
                    -lateral_accel * 0.04
                } else {
                    (-lateral_accel * roll_lever * 0.85).clamp(-3.4, 3.4) - 2.2 * cross_slope
                };
                let anti_roll_spring = 28.0 * attitude.roll;
                let shock_damping = 10.5 * attitude.roll_rate;
                attitude.roll_rate += (corner_torque - anti_roll_spring - shock_damping) * dt;
                attitude.roll = (attitude.roll + attitude.roll_rate * dt).clamp(-0.26, 0.26);
            } else {
                // Already overturned (`roll.cos() <= 0`): settle onto the roof until `OP_RESET_VEHICLE`.
                attitude.roll_rate += (-8.0 * (2.0 * attitude.roll).sin() - 4.5 * attitude.roll_rate) * dt;
                let roll = attitude.roll + attitude.roll_rate * dt;
                attitude.roll = roll.sin().atan2(roll.cos());
            }
            let pitch_blend = 1.0 - (-4.5 * dt).exp();
            let max_pitch = if vehicle.kind.is_tank() { 0.04 } else { 0.075 };
            attitude.pitch += ((-longitudinal_accel * 0.0022).clamp(-max_pitch, max_pitch) - attitude.pitch) * pitch_blend;
        }
        vehicle.velocity.x = horizontal.x;
        vehicle.velocity.z = horizontal.z;
    } else if land {
        // Airborne ballistic roll damping.
        vehicle.attitude.roll_rate *= (-2.5 * dt).exp();
        let roll = vehicle.attitude.roll + vehicle.attitude.roll_rate * dt;
        vehicle.attitude.roll = roll.sin().atan2(roll.cos());
    }

    let (min_b, max_b) = terrain.playable_bounds_xz(240.0);
    let mut next_pos = vehicle.pos + vehicle.velocity.with_y(0.0) * dt;
    next_pos.x = next_pos.x.clamp(min_b.x, max_b.x);
    next_pos.z = next_pos.z.clamp(min_b.y, max_b.y);

    // Prevent watercraft from leaving water; slide tangentially along shorelines instead of sticking.
    let sea_y = terrain.water_surface_y(next_pos.xz());
    if vehicle.kind.is_watercraft() {
        let vel_before = vehicle.velocity.xz();
        slide_at_edge(vehicle.pos.xz(), &mut next_pos, &mut vehicle.velocity, |p| {
            terrain.seafloor_y(p.x, p.y) > terrain.water_surface_y(p) - 0.25
        });
        let delta_v = (vel_before - vehicle.velocity.xz()).length();
        record_impact(VehicleImpactKind::Shoreline, delta_v);
    }

    // Push out and slide tangentially along solid monuments, boulders, and player structures.
    let wheel_clear = vehicle.kind.wheel_radius().max(0.45);
    let probe_floor_y = if land {
        terrain
            .sample_layer(next_pos.x, next_pos.z, start_y + 1.8)
            .map_or(next_pos.y, |(y, _)| y.max(next_pos.y))
    } else {
        next_pos.y
    };
    if !vehicle.kind.is_aircraft() || next_pos.y < surface_at(next_pos, 1.8).max(sea_y + 0.25) + 4.5 {
        let half = vehicle.kind.half_extents();
        let before_static = next_pos.xz();
        let vel_before_static = vehicle.velocity.xz();
        if terrain.resolve_static_circle_xz(
            &mut next_pos.x,
            &mut next_pos.z,
            half.x.max(1.0),
            probe_floor_y + wheel_clear,
            probe_floor_y + half.y * 2.0,
        ) {
            let push_out = next_pos.xz() - before_static;
            deflect_along_obstacle(&mut vehicle.yaw, &mut vehicle.velocity, push_out, dt);
            let delta_v = (vel_before_static - vehicle.velocity.xz()).length();
            record_impact(VehicleImpactKind::WallOrObstacle, delta_v);
        }
        for st in structures {
            if matches!(
                st.kind,
                BuildPieceKind::Foundation
                    | BuildPieceKind::TriangleFoundation
                    | BuildPieceKind::Roof
                    | BuildPieceKind::TriangleRoof
                    | BuildPieceKind::Ramp
                    | BuildPieceKind::LStairs
                    | BuildPieceKind::SlopedRoof
            ) || (matches!(st.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
                && st.is_open)
            {
                continue;
            }
            let (bmin, bmax) = st.world_aabb();
            if next_pos.y + half.y * 2.0 < bmin.y || next_pos.y > bmax.y + 0.5 {
                continue;
            }
            let r = half.x.max(1.0);
            let cx = next_pos.x.clamp(bmin.x, bmax.x);
            let cz = next_pos.z.clamp(bmin.z, bmax.z);
            let dx = next_pos.x - cx;
            let dz = next_pos.z - cz;
            let d2 = dx * dx + dz * dz;
            if d2 < r * r {
                let d = d2.sqrt();
                let outward = if d > 1e-4 {
                    next_pos.x = cx + (dx / d) * r;
                    next_pos.z = cz + (dz / d) * r;
                    Vec2::new(dx / d, dz / d)
                } else {
                    next_pos.z -= r;
                    Vec2::NEG_Y
                };
                let vel_before_st = vehicle.velocity.xz();
                deflect_along_obstacle(&mut vehicle.yaw, &mut vehicle.velocity, outward, dt);
                let delta_v = (vel_before_st - vehicle.velocity.xz()).length();
                record_impact(VehicleImpactKind::WallOrObstacle, delta_v);
            }
        }
    }

    let horiz_dist = next_pos.xz().distance(vehicle.pos.xz());
    let deck_step_up = if land {
        if supported {
            wheel_clear + horiz_dist * 1.15
        } else {
            0.35
        }
    } else {
        1.8
    };
    let mut ground_y = surface_at(next_pos, deck_step_up);
    if vehicle.kind.is_aircraft() {
        ground_y = ground_y.max(sea_y + 0.25);
        let mut vert_vel = if has_driver && has_fuel {
            if ascend {
                9.5
            } else if descend {
                -9.0
            } else {
                0.0
            }
        } else {
            -5.5
        };
        if !has_fuel || !has_driver { vert_vel = -16.0; }
        vehicle.velocity.y += ((vert_vel - vehicle.velocity.y) * 3.2).clamp(-9.81, 8.5) * dt;
        next_pos.y = (next_pos.y + vehicle.velocity.y * dt).clamp(ground_y, ground_y + handling.ceiling);
        if (next_pos.y - ground_y).abs() < 0.05 && vehicle.velocity.y < 0.0 {
            if vehicle.velocity.y < -3.2 {
                let kind = if ground_y <= sea_y + 0.35 {
                    VehicleImpactKind::HardLandingWater
                } else {
                    VehicleImpactKind::HardLandingGround
                };
                record_impact(kind, -vehicle.velocity.y);
            }
            vehicle.velocity.y = 0.0;
        }
    } else if vehicle.kind.is_watercraft() {
        let displacement = terrain.water_surface_y(next_pos.xz()) - 0.12 - vehicle.pos.y;
        vehicle.velocity.y += (displacement * 18.0 - vehicle.velocity.y * 6.5) * dt;
        next_pos.y += vehicle.velocity.y * dt;
    } else if let Some(previous_floor) = start_floor {
        // Distinguish continuous drivable terrain/ramps from steep vertical cliff walls (>58 deg).
        let min_walkable_ny = if vehicle.kind.is_tank() { 0.45 } else { 0.52 };
        let max_slope_climb = (wheel_clear * 1.45 + horiz_dist * 1.55).max(0.95);
        let is_cliff = |p: Vec2| {
            let Some((ty, tn)) = terrain.sample_layer(p.x, p.y, start_y + max_slope_climb + 2.0) else {
                return false;
            };
            ty > previous_floor + 0.38 && (ty > start_y + max_slope_climb || tn.y < min_walkable_ny)
        };
        if is_cliff(next_pos.xz()) {
            let vel_before_cliff = vehicle.velocity.xz();
            slide_at_edge(vehicle.pos.xz(), &mut next_pos, &mut vehicle.velocity, is_cliff);
            let delta_v = (vel_before_cliff - vehicle.velocity.xz()).length();
            record_impact(VehicleImpactKind::WallOrObstacle, delta_v);
            let slid_dist = next_pos.xz().distance(vehicle.pos.xz());
            let slid_deck_step = if supported { wheel_clear + slid_dist * 1.15 } else { 0.35 };
            ground_y = surface_at(next_pos, slid_deck_step);
        }

        let initial_vy = vehicle.velocity.y;
        vehicle.velocity.y = (initial_vy - 9.81 * dt).max(-55.0);
        next_pos.y += (initial_vy + vehicle.velocity.y) * 0.5 * dt;

        // Suspension droop keeps tires tracking gentle downhill terrain transitions without
        // micro-airborne chatter, while steep drops/ramps launch into ballistic freefall.
        let gentle_downhill_follow = supported
            && initial_vy <= 0.35
            && previous_floor >= ground_y
            && (previous_floor - ground_y) <= horiz_dist * 0.42 + droop_slack;
        if next_pos.y <= ground_y || gentle_downhill_follow {
            if !supported && initial_vy < -1.8 {
                vehicle.attitude.pitch =
                    (vehicle.attitude.pitch + (-initial_vy * 0.008).min(0.10)).clamp(-0.18, 0.18);
                if initial_vy < -3.4 {
                    let kind = if ground_y <= sea_y + 0.25 {
                        VehicleImpactKind::HardLandingWater
                    } else {
                        VehicleImpactKind::HardLandingGround
                    };
                    record_impact(kind, -initial_vy);
                }
            }
            next_pos.y = ground_y;
            let max_climb = vehicle.velocity.xz().length();
            vehicle.velocity.y = if supported {
                ((ground_y - previous_floor) / dt).clamp(-max_climb, max_climb)
            } else {
                0.0
            };
        }
    }

    // The original client shows fuel / `fuelConsume` as the distance left, so fuel is burnt by the
    // metre. Its helicopter, boat and motorbike prediction subtracts by the second instead, and the
    // server rule is unknown. Boost by 2.4/1.1 is [designed]: the unit of `extraFuelConsume` is unknown.
    if has_driver && has_fuel {
        let metres = vehicle.pos.distance(next_pos);
        let boost_factor = if boost { 2.4 / 1.1 } else { 1.0 };
        vehicle.fuel = (vehicle.fuel - vehicle.fuel_consume * metres * boost_factor).max(0.0);
    }
    vehicle.pos = next_pos;
    best_impact
}

/// Raycasts active world vehicles by oriented AABB centered above `vehicle.model_origin()`.
pub fn raycast_vehicles(
    ray: Ray3d,
    max_dist: f32,
    vehicles: &[ReplicatedVehicle],
) -> Option<WorldRayHit> {
    let origin = ray.origin;
    let dir_n = *ray.direction;
    let mut best: Option<WorldRayHit> = None;
    for v in vehicles {
        if v.hp == 0 {
            continue;
        }
        let h = v.kind.hull_raycast_half_extents();
        let rotation = v.rotation();
        let center = v.center();
        if let Some((dist, normal)) = ray_aabb_intersect(rotation.inverse() * (origin - center), rotation.inverse() * dir_n, -h, h)
            && dist <= best.as_ref().map_or(max_dist, |previous| previous.dist) {
            best = Some(WorldRayHit {
                dist,
                point: origin + dir_n * dist,
                normal: rotation * normal,
                target: WorldHitTarget::Vehicle(v.id),
            });
        }
    }
    best
}

/// Combines a world raycast (`terrain/structures/enemies/players`) with a vehicle hull raycast so
/// shots aimed at an exposed seated driver (`!vehicle.kind.is_tank()`) hit the player through open
/// decks or windshields instead of being swallowed by the outer vehicle AABB, while hull/hood/tank
/// shots hit the vehicle.
pub fn resolve_world_or_vehicle_hit(
    world_hit: Option<WorldRayHit>,
    veh_hit: Option<WorldRayHit>,
    vehicles: &[ReplicatedVehicle],
) -> Option<WorldRayHit> {
    match (world_hit, veh_hit) {
        (Some(w), Some(v)) => {
            if let (WorldHitTarget::Player(pid), WorldHitTarget::Vehicle(vid)) =
                (w.target, v.target)
                && vehicles.iter().any(|veh| {
                    veh.id == vid && veh.driver_id == pid && veh.kind.exposes_driver_visual()
                })
                && w.dist <= v.dist + 2.2
            {
                return Some(w);
            }
            if v.dist < w.dist { Some(v) } else { Some(w) }
        }
        (Some(w), None) => Some(w),
        (None, Some(v)) => Some(v),
        (None, None) => None,
    }
}

/// [designed] Where a plane may drop its crate, as offsets from the hub.
const AIRDROP_SPOTS: [Vec2; 4] =
    [Vec2::new(-18.0, -14.0), Vec2::new(20.0, 18.0), Vec2::new(-42.0, 30.0), Vec2::new(46.0, -32.0)];

/// Where a plane may drop its crate: the spots on dry land.
pub fn airdrop_spots(terrain: &TerrainColliderGrid) -> Vec<Vec3> {
    AIRDROP_SPOTS
        .iter()
        .filter_map(|&spot| {
            let at = terrain.spawn_xz + spot;
            let y = terrain.ground_y(at.x, at.y);
            (y >= terrain.sea_level_y + 0.2).then_some(Vec3::new(at.x, y, at.y))
        })
        .collect()
}

const TERRAIN_CACHE_MAGIC: &[u8; 8] = b"DZTC0003";

fn compute_terrain_cache_fingerprint(entries: &[(&str, &str, u64)]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &(name, path, len) in entries {
        for &b in name.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        for &b in path.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        for b in len.to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

fn try_load_terrain_cache(path: &Path, expected_fp: u64) -> Option<TerrainColliderGrid> {
    let bytes = std::fs::read(path).ok()?;
    let mut cur = bytes.as_slice();
    fn take_bytes<'a>(c: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        if c.len() < n {
            return None;
        }
        let (head, tail) = c.split_at(n);
        *c = tail;
        Some(head)
    }
    let read_u32 = |c: &mut &[u8]| -> Option<u32> {
        Some(u32::from_le_bytes(take_bytes(c, 4)?.try_into().ok()?))
    };
    let read_u64 = |c: &mut &[u8]| -> Option<u64> {
        Some(u64::from_le_bytes(take_bytes(c, 8)?.try_into().ok()?))
    };
    let read_f32 = |c: &mut &[u8]| -> Option<f32> {
        Some(f32::from_le_bytes(take_bytes(c, 4)?.try_into().ok()?))
    };

    if take_bytes(&mut cur, 8)? != TERRAIN_CACHE_MAGIC {
        return None;
    }
    if read_u64(&mut cur)? != expected_fp {
        return None;
    }
    let chunk_count = read_u32(&mut cur)? as usize;
    let mut chunk_bounds = Vec::with_capacity(chunk_count.min(1024));
    for _ in 0..chunk_count {
        let name_len = read_u32(&mut cur)? as usize;
        let name = String::from_utf8(take_bytes(&mut cur, name_len)?.to_vec()).ok()?;
        let path_len = read_u32(&mut cur)? as usize;
        let asset_path = String::from_utf8(take_bytes(&mut cur, path_len)?.to_vec()).ok()?;
        let min_xz = Vec2::new(read_f32(&mut cur)?, read_f32(&mut cur)?);
        let max_xz = Vec2::new(read_f32(&mut cur)?, read_f32(&mut cur)?);
        chunk_bounds.push(ChunkWorldBounds {
            name,
            asset_path,
            min_xz,
            max_xz,
        });
    }
    let tri_count = read_u32(&mut cur)? as usize;
    let water_count = read_u32(&mut cur)? as usize;
    let count = tri_count.checked_add(water_count)?;
    if count > cur.len() / 64 { return None; }
    let mut tris = Vec::with_capacity(count);
    for _ in 0..count {
        let a = Vec3::new(read_f32(&mut cur)?, read_f32(&mut cur)?, read_f32(&mut cur)?);
        let b = Vec3::new(read_f32(&mut cur)?, read_f32(&mut cur)?, read_f32(&mut cur)?);
        let c = Vec3::new(read_f32(&mut cur)?, read_f32(&mut cur)?, read_f32(&mut cur)?);
        let normal = Vec3::new(read_f32(&mut cur)?, read_f32(&mut cur)?, read_f32(&mut cur)?);
        let min_x = read_f32(&mut cur)?;
        let max_x = read_f32(&mut cur)?;
        let min_z = read_f32(&mut cur)?;
        let max_z = read_f32(&mut cur)?;
        tris.push(TerrainTri {
            a,
            b,
            c,
            normal,
            min_x,
            max_x,
            min_z,
            max_z,
        });
    }
    let mut grid = TerrainColliderGrid {
        chunk_bounds,
        water_triangles: Arc::new(tris.split_off(tri_count)),
        ..Default::default()
    };
    grid.finalize_from_tris(tris);
    Some(grid)
}

fn save_terrain_cache(path: &Path, fingerprint: u64, grid: &TerrainColliderGrid) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(16 + grid.chunk_bounds.len() * 48 + grid.triangles.len() * 64);
    out.extend_from_slice(TERRAIN_CACHE_MAGIC);
    out.extend_from_slice(&fingerprint.to_le_bytes());
    out.extend_from_slice(&(grid.chunk_bounds.len() as u32).to_le_bytes());
    for cb in &grid.chunk_bounds {
        out.extend_from_slice(&(cb.name.len() as u32).to_le_bytes());
        out.extend_from_slice(cb.name.as_bytes());
        out.extend_from_slice(&(cb.asset_path.len() as u32).to_le_bytes());
        out.extend_from_slice(cb.asset_path.as_bytes());
        for f in [cb.min_xz.x, cb.min_xz.y, cb.max_xz.x, cb.max_xz.y] {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    out.extend_from_slice(&(grid.triangles.len() as u32).to_le_bytes());
    out.extend_from_slice(&(grid.water_triangles.len() as u32).to_le_bytes());
    for t in grid.triangles.iter().chain(grid.water_triangles.iter()) {
        for f in [
            t.a.x, t.a.y, t.a.z, t.b.x, t.b.y, t.b.z, t.c.x, t.c.y, t.c.z, t.normal.x, t.normal.y,
            t.normal.z, t.min_x, t.max_x, t.min_z, t.max_z,
        ] {
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("bin.tmp.{}", std::process::id()));
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, path)
}

pub fn is_terrain_chunk_for_map(map_id: i32, name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    match map_id {
        2 | 4 => low.strip_prefix(if map_id == 2 { "i-" } else { "m-" }).is_some_and(|suffix| {
            suffix.len() == 3 && suffix.bytes().all(|digit| digit.is_ascii_digit())
                && suffix.parse::<u16>().is_ok_and(|number| (1..=if map_id == 2 { 196 } else { 36 }).contains(&number))
        }),
        5 => {
            let mut parts = low.split('-');
            let (Some(prefix), Some(num), None) = (parts.next(), parts.next(), parts.next()) else {
                return false;
            };
            matches!(prefix, "ea" | "sa" | "wa" | "ma")
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
        }
        3 => {
            let mut parts = low.split('-');
            let (Some(q), Some(num), None) = (parts.next(), parts.next(), parts.next()) else {
                return false;
            };
            q.len() == 1
                && matches!(q.as_bytes()[0], b'e'..=b'h')
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
        }
        6 => low == "island",
        _ => is_terrain_chunk_name(&low),
    }
}

fn is_terrain_chunk_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    if low.starts_with("junshijidi_terrain_") {
        return true;
    }
    let mut parts = low.split('-');
    let (Some(q), Some(num), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    q.len() == 1
        && matches!(q.as_bytes()[0], b'a'..=b'd' | b'z')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
}

fn push_circle_out_of_aabb(px: &mut f32, pz: &mut f32, radius: f32, min: Vec3, max: Vec3) {
    let cx = px.clamp(min.x, max.x);
    let cz = pz.clamp(min.z, max.z);
    let dx = *px - cx;
    let dz = *pz - cz;
    let d2 = dx * dx + dz * dz;
    if d2 >= radius * radius {
        return;
    }
    if d2 > 1e-6 {
        let d = d2.sqrt();
        let push = radius - d;
        *px += (dx / d) * push;
        *pz += (dz / d) * push;
    } else {
        // Center is inside the box; eject along nearest face.
        let left = (*px - min.x).abs();
        let right = (max.x - *px).abs();
        let back = (*pz - min.z).abs();
        let front = (max.z - *pz).abs();
        let min_pen = left.min(right).min(back).min(front);
        if (min_pen - left).abs() < 1e-4 {
            *px = min.x - radius;
        } else if (min_pen - right).abs() < 1e-4 {
            *px = max.x + radius;
        } else if (min_pen - back).abs() < 1e-4 {
            *pz = min.z - radius;
        } else {
            *pz = max.z + radius;
        }
    }
}

use devx_unity_runtime::physics::{ray_aabb_intersect, ray_triangle_intersect, sample_triangle_xz_height};

// --- Lightweight pure-std GLB reader for terrain height baking ----------------------------

#[derive(Deserialize)]
struct GlbDoc {
    #[serde(default)]
    scene: Option<usize>,
    #[serde(default)]
    scenes: Vec<GlbScene>,
    #[serde(default)]
    nodes: Vec<GlbNode>,
    #[serde(default)]
    meshes: Vec<GlbMesh>,
    #[serde(default)]
    accessors: Vec<GlbAccessor>,
    #[serde(default, rename = "bufferViews")]
    buffer_views: Vec<GlbBufferView>,
}

#[derive(Deserialize)]
struct GlbScene {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Deserialize)]
struct GlbNode {
    #[serde(default)]
    name: String,
    #[serde(default)]
    matrix: Option<[f32; 16]>,
    #[serde(default)]
    mesh: Option<usize>,
    #[serde(default)]
    children: Vec<usize>,
    #[serde(default)]
    translation: Option<[f32; 3]>,
    #[serde(default)]
    rotation: Option<[f32; 4]>,
    #[serde(default)]
    scale: Option<[f32; 3]>,
}

#[derive(Deserialize)]
struct GlbMesh {
    #[serde(default)]
    primitives: Vec<GlbPrimitive>,
}

#[derive(Deserialize)]
struct GlbPrimitive {
    #[serde(default)]
    mode: Option<u32>,
    attributes: HashMap<String, usize>,
    #[serde(default)]
    indices: Option<usize>,
}

#[derive(Deserialize)]
struct GlbAccessor {
    #[serde(default, rename = "bufferView")]
    buffer_view: Option<usize>,
    #[serde(default, rename = "byteOffset")]
    byte_offset: usize,
    #[serde(rename = "componentType")]
    component_type: u32,
    count: usize,
}

#[derive(Deserialize)]
struct GlbBufferView {
    #[serde(default, rename = "byteOffset")]
    byte_offset: usize,
    #[serde(rename = "byteLength")]
    byte_length: usize,
    #[serde(default, rename = "byteStride")]
    byte_stride: Option<usize>,
}

fn parse_glb_world_triangles(bytes: &[u8]) -> Result<(Vec<TerrainTri>, Vec2, Vec2), String> {
    parse_chunk_surfaces(bytes, &mut Vec::new())
}

pub fn map_water_node(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "water" || name.starts_with("water (") || name.starts_with("water_") || name == "newterrainsea" || name.starts_with("zhanju03_sea")
}

fn parse_chunk_surfaces(bytes: &[u8], water: &mut Vec<TerrainTri>) -> Result<(Vec<TerrainTri>, Vec2, Vec2), String> {
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err("invalid glTF magic".to_owned());
    }
    let json_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let json_end = 20usize.checked_add(json_len).ok_or("json len overflow")?;
    if bytes.len() < json_end + 8 {
        return Err("missing glTF BIN chunk".to_owned());
    }
    let doc: GlbDoc = serde_json::from_slice(&bytes[20..json_end])
        .map_err(|e| format!("glTF JSON parse: {e}"))?;
    let bin_len = u32::from_le_bytes([
        bytes[json_end],
        bytes[json_end + 1],
        bytes[json_end + 2],
        bytes[json_end + 3],
    ]) as usize;
    let bin_start = json_end + 8;
    let bin_end = bin_start.saturating_add(bin_len).min(bytes.len());
    let bin = &bytes[bin_start..bin_end];

    let mut tris = Vec::new();
    let mut min_xz = Vec2::splat(f32::MAX);
    let mut max_xz = Vec2::splat(f32::MIN);

    let root_nodes = doc
        .scenes
        .get(doc.scene.unwrap_or(0))
        .map(|s| s.nodes.as_slice())
        .unwrap_or(&[]);

    let mut stack: Vec<_> = root_nodes.iter().map(|&node| (node, Mat4::IDENTITY, false)).collect();
    while let Some((n_idx, parent_xf, parent_water)) = stack.pop() {
        let Some(node) = doc.nodes.get(n_idx) else {
            continue;
        };
        let is_water = parent_water || map_water_node(&node.name);
        let t = node.translation.map(Vec3::from_array).unwrap_or(Vec3::ZERO);
        let r = node
            .rotation
            .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize())
            .unwrap_or(Quat::IDENTITY);
        let s = node.scale.map(Vec3::from_array).unwrap_or(Vec3::ONE);
        let xf = parent_xf * node.matrix.map_or_else(|| Mat4::from_scale_rotation_translation(s, r, t), |matrix| Mat4::from_cols_array(&matrix));

        if let Some(m_idx) = node.mesh
            && let Some(mesh) = doc.meshes.get(m_idx)
        {
            for prim in &mesh.primitives {
                if prim.mode.is_some_and(|mode| mode != 4) { continue; }
                if is_water {
                    extract_prim_triangles(&doc, bin, xf, prim, water, &mut Vec2::splat(f32::MAX), &mut Vec2::splat(f32::MIN));
                } else {
                    extract_prim_triangles(&doc, bin, xf, prim, &mut tris, &mut min_xz, &mut max_xz);
                }
            }
        }
        for &child in &node.children {
            stack.push((child, xf, is_water));
        }
    }

    Ok((tris, min_xz, max_xz))
}

fn extract_prim_triangles(
    doc: &GlbDoc,
    bin: &[u8],
    xf: Mat4,
    prim: &GlbPrimitive,
    tris: &mut Vec<TerrainTri>,
    min_xz: &mut Vec2,
    max_xz: &mut Vec2,
) {
    let Some(&pos_acc_idx) = prim.attributes.get("POSITION") else {
        return;
    };
    let Some(positions) = read_vec3_accessor(doc, bin, pos_acc_idx) else {
        return;
    };
    let indices: Vec<u32> = if let Some(idx_acc) = prim.indices {
        read_index_accessor(doc, bin, idx_acc).unwrap_or_default()
    } else {
        (0..positions.len() as u32).collect()
    };

    for chunk in indices.as_chunks::<3>().0 {
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            positions.get(chunk[0] as usize),
            positions.get(chunk[1] as usize),
            positions.get(chunk[2] as usize),
        ) else {
            continue;
        };
        let a = xf.transform_point3(p0);
        let b = xf.transform_point3(p1);
        let c = xf.transform_point3(p2);
        let n = (b - a).cross(c - a).normalize_or_zero();
        if n.length_squared() < 0.5 {
            continue;
        }
        let tri = TerrainTri {
            a,
            b,
            c,
            normal: n,
            min_x: a.x.min(b.x).min(c.x),
            max_x: a.x.max(b.x).max(c.x),
            min_z: a.z.min(b.z).min(c.z),
            max_z: a.z.max(b.z).max(c.z),
        };
        min_xz.x = min_xz.x.min(tri.min_x);
        min_xz.y = min_xz.y.min(tri.min_z);
        max_xz.x = max_xz.x.max(tri.max_x);
        max_xz.y = max_xz.y.max(tri.max_z);
        tris.push(tri);
    }
}

fn read_vec3_accessor(doc: &GlbDoc, bin: &[u8], acc_idx: usize) -> Option<Vec<Vec3>> {
    let acc = doc.accessors.get(acc_idx)?;
    if acc.component_type != 5126 {
        return None;
    }
    let bv = doc.buffer_views.get(acc.buffer_view?)?;
    let stride = bv.byte_stride.unwrap_or(12).max(12);
    let base = bv.byte_offset + acc.byte_offset;
    let end_limit = (bv.byte_offset + bv.byte_length).min(bin.len());
    let mut out = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let off = base + i * stride;
        if off + 12 > end_limit {
            break;
        }
        let x = f32::from_le_bytes(bin[off..off + 4].try_into().ok()?);
        let y = f32::from_le_bytes(bin[off + 4..off + 8].try_into().ok()?);
        let z = f32::from_le_bytes(bin[off + 8..off + 12].try_into().ok()?);
        out.push(Vec3::new(x, y, z));
    }
    Some(out)
}

fn read_index_accessor(doc: &GlbDoc, bin: &[u8], acc_idx: usize) -> Option<Vec<u32>> {
    let acc = doc.accessors.get(acc_idx)?;
    let bv = doc.buffer_views.get(acc.buffer_view?)?;
    let elem_size = match acc.component_type {
        5121 => 1usize,
        5123 => 2usize,
        5125 => 4usize,
        _ => return None,
    };
    let stride = bv.byte_stride.unwrap_or(elem_size).max(elem_size);
    let base = bv.byte_offset + acc.byte_offset;
    let end_limit = (bv.byte_offset + bv.byte_length).min(bin.len());
    let mut out = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let off = base + i * stride;
        if off + elem_size > end_limit {
            break;
        }
        let idx = match acc.component_type {
            5121 => u32::from(bin[off]),
            5123 => u32::from(u16::from_le_bytes([bin[off], bin[off + 1]])),
            5125 => u32::from_le_bytes([bin[off], bin[off + 1], bin[off + 2], bin[off + 3]]),
            _ => unreachable!(),
        };
        out.push(idx);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{node_ids, node_pages};
    use std::collections::BTreeSet;

    #[test]
    fn loads_real_island_terrain_chunks_and_samples_exact_height_and_ray() {
        let grid = TerrainColliderGrid::load_default();
        assert!(
            grid.triangle_count() > 15_000,
            "expected baked terrain triangles from a-55..d-02 chunks, got {}",
            grid.triangle_count()
        );
        let (h, n) = grid
            .sample_height_and_normal(0.0, 0.0)
            .expect("origin (0,0) inside a-57.glb must resolve height");
        assert!(h > 5.0 && h < 85.0, "unexpected center elevation {h}");
        assert!(n.y > 0.3, "expected upward terrain normal, got {n:?}");
        assert_eq!(grid.chunk_name_at(0.0, 0.0), Some("A-57"));

        let hit = grid
            .raycast(Vec3::new(0.0, h + 15.0, 0.0), Vec3::NEG_Y, 30.0)
            .expect("downward ray onto center terrain must hit");
        assert!((hit.1.y - h).abs() < 0.05);
    }

    #[test]
    fn player_kinematics_walk_up_foundation_and_block_on_walls() {
        let mut grid = TerrainColliderGrid::default();
        grid.insert_triangle(TerrainTri {
            a: Vec3::new(-50.0, 10.0, -50.0),
            b: Vec3::new(50.0, 10.0, -50.0),
            c: Vec3::new(0.0, 10.0, 50.0),
            normal: Vec3::Y,
            min_x: -50.0,
            max_x: 50.0,
            min_z: -50.0,
            max_z: 50.0,
        });

        let wall = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            kind: BuildPieceKind::Wall,
            tier: 1,
            pos: Vec3::new(0.0, 10.0, 3.0),
            yaw_deg: 0,
            hp: 200,
            max_hp: 200,
            is_open: false,
        };
        let mut pos = Vec3::new(0.0, 10.0, 2.5);
        let mut velocity = Vec3::ZERO;
        let mut grounded = true;
        // Walk forward (+Z) right into the wall: must stay pushed back outside z < 2.4.
        for _ in 0..10 {
            step_player_kinematics(
                &grid,
                std::slice::from_ref(&wall),
                &[],
                &mut pos,
                Vec2::new(0.0, 1.0),
                &mut velocity,
                &mut grounded,
                false,
                false,
                5.5,
                1.0 / 30.0,
            );
        }
        assert!(pos.z < 2.5, "wall failed to block player z={}", pos.z);
    }

    #[test]
    fn static_monument_colliders_support_walkable_piers_wall_pushout_and_raycasts() {
        use crate::scene_objects::{
            SCENE_OBJ_FLAG_SOLID_WALL, SCENE_OBJ_FLAG_WALKABLE_DECK,
        };

        let mut grid = TerrainColliderGrid::default();
        grid.insert_triangle(TerrainTri {
            a: Vec3::new(-40.0, 10.0, -40.0),
            b: Vec3::new(40.0, 10.0, -40.0),
            c: Vec3::new(0.0, 10.0, 40.0),
            normal: Vec3::Y,
            min_x: -40.0,
            max_x: 40.0,
            min_z: -40.0,
            max_z: 40.0,
        });
        let pier = SceneCollider::fixture(
            quad(Vec3::new(-3.0, 1.4, -3.0), Vec3::X * 6.0, Vec3::Z * 6.0).to_vec(),
            Vec3::new(0.0, 10.0, 8.0), Quat::from_rotation_y(0.35), SCENE_OBJ_FLAG_WALKABLE_DECK);
        let bunker_wall = SceneCollider::fixture(
            quad(Vec3::new(-1.0, 0.0, -3.0), Vec3::Z * 6.0, Vec3::Y * 4.0).to_vec(),
            Vec3::new(12.0, 10.0, 0.0), Quat::IDENTITY, SCENE_OBJ_FLAG_SOLID_WALL);
        grid.set_static_colliders(vec![pier, bunker_wall]);
        assert_eq!(grid.static_collider_count(), 2);

        let h_on_pier = sample_surface_height(&grid, &[], 0.0, 8.0, 11.4);
        assert!((h_on_pier - 11.4).abs() < 1e-3, "expected pier deck 11.4m, got {h_on_pier}");
        assert_eq!(sample_surface_height(&grid, &[], 0.0, 8.0, 10.2), 10.0);

        // 2. Solid monument wall blocks horizontal movement
        let mut p = Vec3::new(10.3, 10.0, 0.0);
        let mut velocity = Vec3::ZERO;
        let mut grounded = true;
        for _ in 0..10 {
            step_player_kinematics(
                &grid,
                &[],
                &[],
                &mut p,
                Vec2::new(1.0, 0.0),
                &mut velocity,
                &mut grounded,
                false,
                false,
                6.0,
                1.0 / 30.0,
            );
        }
        assert!(p.x < 10.65, "monument wall must block player at x < 11.0 - radius, got {}", p.x);

        // 3. Raycast strikes monument wall before max_dist
        let hit = grid
            .raycast(Vec3::new(5.0, 11.5, 0.0), Vec3::X, 20.0)
            .expect("ray must hit bunker wall");
        assert!((hit.0 - 6.0).abs() < 0.05, "expected hit dist ~6.0m, got {}", hit.0);
    }

    fn quad(origin: Vec3, across: Vec3, up: Vec3) -> [[Vec3; 3]; 2] {
        [[origin, origin + across, origin + up], [origin + across, origin + across + up, origin + up]]
    }

    #[test]
    fn doorway_is_open_on_foot_and_in_a_vehicle_without_losing_its_walls_or_deck() {
        use crate::scene_objects::{SCENE_OBJ_FLAG_SOLID_WALL, SCENE_OBJ_FLAG_WALKABLE_DECK};
        let (mut grid, car) = road_and_jeep();
        let mut faces = quad(Vec3::new(-7.0, 0.0, 0.0), Vec3::X * 4.0, Vec3::Y * 5.0).to_vec();
        faces.extend(quad(Vec3::new(3.0, 0.0, 0.0), Vec3::X * 4.0, Vec3::Y * 5.0));
        faces.extend(quad(Vec3::new(-7.0, 5.0, -2.0), Vec3::X * 14.0, Vec3::Z * 4.0));
        grid.set_static_colliders(vec![SceneCollider::fixture(faces, car.pos, Quat::IDENTITY,
            SCENE_OBJ_FLAG_SOLID_WALL | SCENE_OBJ_FLAG_WALKABLE_DECK)]);
        for (lane, open) in [(0.0, true), (5.0, false)] {
            let mut vehicle = car.clone();
            vehicle.pos += Vec3::new(lane, 0.0, -4.0);
            let mut player = vehicle.pos;
            let mut velocity = Vec3::ZERO;
            let mut grounded = true;
            for _ in 0..55 {
                step_vehicle_kinematics(&grid, &[], &mut vehicle, VehicleDriveInput { throttle: 1.0, ..default() }, 1.0/30.0);
                step_player_kinematics(&grid, &[], &[], &mut player, Vec2::Y, &mut velocity, &mut grounded, false, false, 6.0, 1.0/30.0);
            }
            assert_eq!(vehicle.pos.z > 1.0, open, "vehicle {lane}: {:?}", vehicle.pos);
            assert_eq!(player.z > 1.0, open, "player {lane}: {player:?}");
            assert!((vehicle.pos.y - car.pos.y).abs() < 0.1 && (player.y - car.pos.y).abs() < 0.1);
        }
        assert_eq!(grid.sample_static_deck_y(0.0, 0.0, car.pos.y + 0.8), None);
        assert_eq!(grid.sample_static_deck_y(0.0, 0.0, car.pos.y + 5.1), Some(car.pos.y + 5.0));
    }

    fn road_and_jeep() -> (TerrainColliderGrid, ReplicatedVehicle) {
        let mut grid = TerrainColliderGrid::default();
        grid.insert_triangle(TerrainTri {
            a: Vec3::new(-80.0, 12.0, -80.0),
            b: Vec3::new(80.0, 12.0, -80.0),
            c: Vec3::new(0.0, 12.0, 80.0),
            normal: Vec3::Y,
            min_x: -80.0,
            max_x: 80.0,
            min_z: -80.0,
            max_z: 80.0,
        });

        let car = ReplicatedVehicle {
            id: 1,
            cfg_id: VehicleKind::OffroadJeep.vehicle_cfg_id(),
            kind: VehicleKind::OffroadJeep,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, 12.0, 0.0),
            yaw: 0.0,
            velocity: Vec3::ZERO,
            hp: 450,
            max_hp: 450,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 7,
            attitude: default(),
            weapon_cooldown: 0.0,
        };
        (grid, car)
    }

    fn road_piece(kind: BuildPieceKind, height: f32) -> ReplicatedStructure {
        ReplicatedStructure {
            id: 1,
            owner_id: 7,
            kind,
            tier: 1,
            pos: Vec3::Y * height,
            yaw_deg: 0,
            hp: 100,
            max_hp: 100,
            is_open: false,
        }
    }

    #[test]
    fn installed_vehicle_spawns_can_leave_their_berths_and_parking_spaces() {
        let mut stalled = Vec::new();
        for map_id in INSTALLED_PLAYABLE_MAP_IDS {
            let terrain = TerrainColliderGrid::load_for_map(map_id);
            assert!(terrain.triangle_count() > 0);
            for mut vehicle in generate_default_vehicles(&terrain) {
                let start = vehicle.pos;
                vehicle.driver_id = 1;
                let aircraft = vehicle.kind.is_aircraft();
                for tick in 0..60 {
                    let drive = VehicleDriveInput { throttle: if !aircraft || tick >= 30 { 1.0 } else { 0.0 }, ascend: aircraft, ..default() };
                    step_vehicle_kinematics(&terrain, &[], &mut vehicle, drive, 1.0 / 30.0);
                }
                let distance = vehicle.pos.xz().distance(start.xz());
                eprintln!("map {map_id} {:?}: {start:.2} -> {:.2}, {distance:.2} m", vehicle.kind, vehicle.pos);
                if distance < 3.0 || (aircraft && vehicle.pos.y < start.y + 2.0) {
                    stalled.push((map_id, vehicle.kind, distance));
                }
            }
        }
        assert!(stalled.is_empty(), "stalled: {stalled:?}");
    }

    #[test]
    fn hard_corner_keeps_chassis_planted_with_anti_roll_and_upside_down_wheels_cannot_drive() {
        let (terrain, mut jeep) = road_and_jeep();
        jeep.pos.z = -28.0;
        jeep.velocity = Vec3::Z * Handling::for_kind(jeep.kind).forward;
        let hard_turn = VehicleDriveInput { throttle: 1.0, steer: 1.0, ..default() };
        let mut peak_roll = 0.0_f32;
        for _ in 0..240 {
            step_vehicle_kinematics(&terrain, &[], &mut jeep, hard_turn, 1.0 / 60.0);
            peak_roll = peak_roll.max(jeep.attitude.roll.abs());
            assert!(
                (jeep.rotation() * Vec3::Y).y > 0.90,
                "anti-roll bars must keep vehicle planted on flat ground, roll={}",
                jeep.attitude.roll
            );
        }
        assert!(
            peak_roll > 0.03 && peak_roll <= 0.26,
            "expected realistic bounded suspension lean, got {peak_roll} rad"
        );

        // When genuinely overturned (`roll = PI`), upside-down wheels cannot drive and roof clearance holds.
        jeep.attitude.roll = std::f32::consts::PI;
        jeep.attitude.roll_rate = 0.0;
        jeep.velocity = Vec3::ZERO;
        let stopped = jeep.pos;
        for _ in 0..90 {
            step_vehicle_kinematics(&terrain, &[], &mut jeep, hard_turn, 1.0 / 30.0);
        }
        assert!(jeep.pos.distance(stopped) < 0.15);
        assert!(jeep.model_origin().y > jeep.pos.y + jeep.kind.half_extents().y);
    }

    #[test]
    fn boats_recover_to_local_waterline_and_helicopter_lands_without_sliding() {
        let (mut terrain, mut vehicle) = road_and_jeep();
        terrain.sea_level_y = 18.0;
        vehicle.kind = VehicleKind::Speedboat;
        let surface = terrain.water_surface_y(vehicle.pos.xz());
        vehicle.pos.y = surface - 2.0;
        let turn = VehicleDriveInput { throttle: 0.75, steer: 0.55, ..default() };
        for _ in 0..90 { step_vehicle_kinematics(&terrain, &[], &mut vehicle, turn, 1.0 / 30.0); }
        assert!((vehicle.pos.y - surface + 0.12).abs() < 0.01 && vehicle.attitude.roll.abs() > 0.03);
        vehicle.kind = VehicleKind::GunshipHeli;
        vehicle.pos = Vec3::Y * 24.0;
        vehicle.driver_id = 0;
        for _ in 0..150 { step_vehicle_kinematics(&terrain, &[], &mut vehicle, default(), 1.0 / 30.0); }
        assert!((vehicle.pos.y - surface - 0.25).abs() < 0.01 && vehicle.velocity.length() < 0.1);
        assert!((vehicle.rotation() * Vec3::Y).y > 0.999);
    }

    #[test]
    fn swimmer_floats_dives_and_resurfaces_without_posture_chatter() {
        let terrain = TerrainColliderGrid { sea_level_y: 24.0, ..default() };
        for hz in [30, 60, 120] {
            let mut feet = Vec3::Y * (terrain.sea_level_y - SWIM_FLOAT_DEPTH);
            let mut velocity = Vec3::ZERO;
            let mut grounded = false;
            for (seconds, dive, ascend) in [(4, false, false), (1, true, false), (4, false, true)] {
                for _ in 0..seconds * hz {
                    step_player_kinematics(&terrain, &[], &[], &mut feet, Vec2::Y, &mut velocity, &mut grounded, ascend, dive, 8.4, 1.0 / hz as f32);
                    assert!(terrain.water_depth(feet) > WATER_SWIM_DEPTH && velocity.xz().length() <= PLAYER_SWIM_SPEED + 0.001);
                }
                if dive { assert!(terrain.water_depth(feet) > WATER_SWIM_DEPTH + 0.55); }
                else { assert!((terrain.water_depth(feet) - SWIM_FLOAT_DEPTH).abs() < 0.03); }
            }
        }
    }

    #[test]
    fn sprint_needs_input_within_75_degrees_of_forward() {
        for (right, forward, allowed) in [(0.0, 1.0, true), (1.0, 1.0, true), (-1.0, 1.0, true),
            (1.0, 0.28, true), (1.0, 0.25, false), (1.0, 0.0, false), (0.0, -1.0, false), (0.0, 0.0, false)]
        {
            assert_eq!(within_sprint_arc(right, forward), allowed, "{right} {forward}");
        }
    }

    #[test]
    fn hitbox_tracks_posture_and_facing_instead_of_a_standing_pillar() {
        let terrain = TerrainColliderGrid::default();
        let feet = Vec3::Y * 20.0;
        let ray = Ray3d::new(feet + Vec3::new(-3.0, 1.5, 0.0), Dir3::X);
        let upright = PlayerHitbox::new(2, feet, 0.0, false, false, false);
        let hit = raycast_world(&terrain, &[], &[], &[], &[upright], ray, 5.0, None).unwrap();
        assert!(matches!(hit.target, WorldHitTarget::Player(2)));
        let prone = PlayerHitbox::new(2, feet, std::f32::consts::FRAC_PI_2, true, false, false);
        assert!(prone.body_fraction(feet + Vec3::X * 0.8) > 0.9);
        assert!(prone.body_fraction(feet - Vec3::X * 0.8) < 0.1);
        assert!(raycast_world(&terrain, &[], &[], &[], &[prone], ray, 5.0, None).is_none());
    }

    #[test]
    fn ground_vehicle_steering_follows_the_nose_and_reverses_only_when_rolling_backwards() {
        let (terrain, parked) = road_and_jeep();
        let steer = VehicleDriveInput { steer: 1.0, ..default() };
        let mut car = parked.clone();
        let dt = 1.0 / 30.0;
        for _ in 0..30 {
            step_vehicle_kinematics(&terrain, &[], &mut car, steer, dt);
        }
        assert_eq!((car.pos, car.yaw), (parked.pos, parked.yaw));
        for throttle in [1.0, -1.0] {
            let mut car = parked.clone();
            for _ in 0..30 {
                let start = car.pos;
                step_vehicle_kinematics(&terrain, &[], &mut car, VehicleDriveInput { throttle, ..steer }, dt);
                let travel = (car.pos - start).normalize();
                assert!(travel.dot(car.forward_xz()) * throttle > 0.98);
            }
            assert!(car.yaw * throttle < -0.3);
            assert!(car.forward_speed() * throttle > 5.0);
        }
        let mut tank = parked;
        tank.kind = VehicleKind::ArmoredTank;
        step_vehicle_kinematics(&terrain, &[], &mut tank, steer, dt);
        assert!(tank.yaw < 0.0 && tank.velocity == Vec3::ZERO);
    }

    #[test]
    fn ground_vehicle_carries_ramp_momentum_until_it_lands() {
        let (terrain, parked) = road_and_jeep();
        // The house stairs are the part that rises 4 m along +z.
        let ramp = [road_piece(BuildPieceKind::LStairs, parked.pos.y)];
        for dt in [1.0 / 30.0, 1.0 / 60.0] {
            let mut car = parked.clone();
            car.pos.z = -2.1;
            car.velocity = Vec3::Z * 8.0;
            let drive = VehicleDriveInput { throttle: 1.0, ..default() };
            for _ in 0..60 {
                step_vehicle_kinematics(&terrain, &ramp, &mut car, drive, dt);
                if car.pos.z > 2.25 { break; }
            }
            assert!(car.pos.z > 2.25 && car.pos.y > parked.pos.y + BUILD_STORY_HEIGHT);
            assert!(car.velocity.y > 4.0);
            let takeoff = car.clone();
            let midair = VehicleDriveInput { steer: 1.0, throttle: -1.0, ..default() };
            for _ in 0..8 {
                step_vehicle_kinematics(&terrain, &ramp, &mut car, midair, dt);
            }
            assert_eq!(car.yaw, takeoff.yaw);
            assert_eq!(car.velocity.xz(), takeoff.velocity.xz());
            assert!((car.velocity.y - (takeoff.velocity.y - 9.81 * 8.0 * dt)).abs() < 0.001);
            for _ in 0..240 {
                step_vehicle_kinematics(&terrain, &ramp, &mut car, default(), dt);
                if (car.pos.y - parked.pos.y).abs() < 0.001 && car.velocity.y.abs() < 0.001 {
                    break;
                }
            }
            assert!(
                (car.pos.y - parked.pos.y).abs() < 0.001 && car.velocity.y.abs() < 0.001,
                "did not land on road at dt={dt}: pos={:?}, velocity={:?}", car.pos, car.velocity,
            );
        }
    }

    #[test]
    fn player_leaves_deck_with_momentum_and_cannot_jump_again_before_landing() {
        let (terrain, parked) = road_and_jeep();
        let deck = [road_piece(BuildPieceKind::Roof, parked.pos.y + 2.0)];
        let deck_top = deck[0].top_walkable_y(0.0, 0.0).unwrap();
        let dt = 1.0 / 30.0;
        let mut pos = Vec3::new(0.0, deck_top, 2.2);
        let mut velocity = Vec3::Z * 5.0;
        let mut grounded = true;
        step_player_kinematics(&terrain, &deck, &[], &mut pos, Vec2::Y, &mut velocity, &mut grounded, false, false, 5.0, dt);
        assert!(!grounded && pos.y < deck_top && pos.y > deck_top - 0.05);
        step_player_kinematics(&terrain, &deck, &[], &mut pos, Vec2::ZERO, &mut velocity, &mut grounded, true, false, 5.0, dt);
        assert!(velocity.z > 4.9 && velocity.y < -1.0);
        for _ in 0..30 {
            step_player_kinematics(&terrain, &deck, &[], &mut pos, Vec2::ZERO, &mut velocity, &mut grounded, false, false, 5.0, dt);
        }
        assert!(grounded && (pos.y - parked.pos.y).abs() < 0.001);
        step_player_kinematics(&terrain, &deck, &[], &mut pos, Vec2::ZERO, &mut velocity, &mut grounded, true, false, 5.0, dt);
        assert!(!grounded && velocity.y > 4.5 && pos.y > parked.pos.y);
        pos = Vec3::Y * (deck_top + 0.1);
        velocity = Vec3::NEG_Y * 32.0;
        step_player_kinematics(&terrain, &deck, &[], &mut pos, Vec2::ZERO, &mut velocity, &mut grounded, false, false, 5.0, dt);
        assert!(grounded && pos.y == deck_top && velocity.y == 0.0);
    }

    #[test]
    fn vehicle_kinematics_drive_and_heli_ascend() {
        let (grid, mut car) = road_and_jeep();
        for _ in 0..30 {
            step_vehicle_kinematics(
                &grid,
                &[],
                &mut car,
                VehicleDriveInput {
                    throttle: 1.0,
                    ..default()
                },
                1.0 / 30.0,
            );
        }
        assert!(car.pos.z > 4.0, "car must move forward, z={}", car.pos.z);
        assert!(car.fuel < 1000.0, "car must burn fuel");

        let mut heli = ReplicatedVehicle {
            attitude: default(),
            id: 2,
            cfg_id: VehicleKind::GunshipHeli.vehicle_cfg_id(),
            kind: VehicleKind::GunshipHeli,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, 12.0, 0.0),
            yaw: 0.0,
            velocity: Vec3::ZERO,
            hp: 650,
            max_hp: 650,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 7,
            weapon_cooldown: 0.0,
        };
        for _ in 0..30 {
            step_vehicle_kinematics(
                &grid,
                &[],
                &mut heli,
                VehicleDriveInput {
                    throttle: 0.5,
                    ascend: true,
                    ..default()
                },
                1.0 / 30.0,
            );
        }
        assert!(heli.pos.y > 15.0, "heli must gain altitude, y={}", heli.pos.y);
    }

    #[test]
    fn a_driven_vehicle_burns_fuel_by_the_metre() {
        let (grid, mut car) = road_and_jeep();
        car.fuel_consume = 0.5;
        // Fuel burnt and metres moved over `ticks` steps.
        let run = |car: &mut ReplicatedVehicle, input: VehicleDriveInput, ticks: u32| {
            let (fuel, mut metres) = (car.fuel, 0.0);
            for _ in 0..ticks {
                let before = car.pos;
                step_vehicle_kinematics(&grid, &[], car, input, 1.0 / 30.0);
                metres += car.pos.distance(before);
            }
            (fuel - car.fuel, metres)
        };
        let pedal = VehicleDriveInput { throttle: 1.0, ..default() };

        let (burnt, metres) = run(&mut car, VehicleDriveInput::default(), 30);
        assert!(burnt < 0.01 && metres < 0.02, "an idle vehicle: {burnt} over {metres} m");
        for (boost, factor) in [(false, 1.0), (true, 2.4 / 1.1)] {
            let (burnt, metres) = run(&mut car, VehicleDriveInput { boost, ..pedal }, 30);
            assert!(metres > 4.0);
            assert!((burnt - 0.5 * factor * metres).abs() < 0.01, "boost {boost}: {burnt} over {metres} m");
        }
        // Coasting with no pedal burns too, and a vehicle rolling without a driver does not.
        let (burnt, metres) = run(&mut car, VehicleDriveInput::default(), 5);
        assert!(metres > 0.5 && (burnt - 0.5 * metres).abs() < 0.01, "coasting: {burnt} over {metres} m");
        car.driver_id = 0;
        let (burnt, metres) = run(&mut car, pedal, 5);
        assert!(metres > 0.5 && burnt == 0.0, "no driver: {burnt} over {metres} m");
    }

    #[test]
    fn a_tank_with_any_fuel_left_never_reads_empty() {
        let (_, mut car) = road_and_jeep();
        for (fuel, pct) in [(0.0, 0), (0.1, 0), (0.2, 1), (4.0, 1), (990.5, 100), (1000.0, 100)] {
            car.fuel = fuel;
            assert_eq!(car.fuel_pct(), pct, "{fuel}");
        }
        // A client gets `pct * max_fuel / 100` back and must show the same percentage.
        for max_fuel in [100.0, 1000.0] {
            car.max_fuel = max_fuel;
            for pct in 0..=100_u8 {
                car.fuel = f32::from(pct) * max_fuel / 100.0;
                assert_eq!(car.fuel_pct(), pct, "{pct}% of {max_fuel}");
            }
        }
    }

    /// One part to a place: the ceilings of a room stand side by side, and no second wall of any
    /// kind goes onto a taken edge.
    #[test]
    fn one_part_fills_a_place() {
        let at = |kind, x, y, z| ReplicatedStructure::shape(kind, Vec3::new(x, y, z), 0);
        let ceiling = at(BuildPieceKind::Roof, 0.0, 6.0, 0.0);
        assert!(!ceiling.overlaps(&at(BuildPieceKind::Roof, BUILD_GRID_SIZE, 6.0, 0.0)));
        assert!(ceiling.overlaps(&at(BuildPieceKind::SlopedRoof, 0.0, 6.0, 0.0)));

        let wall = at(BuildPieceKind::Wall, 0.0, 2.0, 2.0);
        for kind in [BuildPieceKind::Wall, BuildPieceKind::HalfWall, BuildPieceKind::WindowWall, BuildPieceKind::DoorFrame, BuildPieceKind::Fence] {
            assert!(wall.overlaps(&at(kind, 0.0, 2.0, 2.0)), "{kind:?}");
        }
        assert!(!wall.overlaps(&at(BuildPieceKind::Wall, 0.0, 6.0, 2.0)), "the story above");
        // A door goes into its frame.
        assert!(!at(BuildPieceKind::DoorFrame, 0.0, 2.0, 2.0).overlaps(&at(BuildPieceKind::Door, 0.0, 2.0, 2.0)));

        let ground = at(BuildPieceKind::Foundation, 0.0, 0.0, 0.0);
        assert!(ground.overlaps(&at(BuildPieceKind::TriangleFoundation, 0.0, 0.0, 0.0)));
        assert!(!ground.overlaps(&at(BuildPieceKind::Workbench, 0.0, 2.0, 0.0)));

        let bench = at(BuildPieceKind::Workbench, 0.0, 2.0, 0.0);
        assert!(bench.overlaps(&at(BuildPieceKind::Furnace, 1.0, 2.0, 0.0)));
        assert!(!bench.overlaps(&at(BuildPieceKind::Furnace, 3.0, 2.0, 0.0)));
    }

    /// A device does not reach into a foundation, wall, door or ceiling, and stands against one.
    #[test]
    fn a_device_does_not_run_into_the_shell_of_a_base() {
        use BuildPieceKind::*;
        let at = |kind, x, y, z| ReplicatedStructure::shape(kind, Vec3::new(x, y, z), 0);
        // A furnace is 0.85 m deep each way; walls and doors stand on the floor at height 0.
        for (part, clear) in [(Wall, 1.1), (HalfWall, 1.1), (WindowWall, 1.1), (Fence, 1.08), (Door, 1.04), (DoubleDoor, 1.04)] {
            let shell = at(part, 0.0, 0.0, 0.0);
            let device = |z| at(Furnace, 0.0, 0.0, z);
            assert!(device(0.9).overlaps(&shell) && shell.overlaps(&device(-0.9)), "{part:?}");
            assert!(!device(clear).overlaps(&shell) && !shell.overlaps(&device(-clear)), "{part:?}");
        }
        // Between the sides of a doorframe there is room for the sleeping bag alone.
        let frame = at(DoorFrame, 0.0, 0.0, 0.0);
        assert!(at(Furnace, 1.2, 0.0, 0.0).overlaps(&frame));
        assert!(!at(Battery, 0.0, 0.0, 0.0).overlaps(&frame));
        // On a foundation's deck and on a ceiling it stands; half under the deck it does not go.
        let floor = at(Foundation, 0.0, -2.0, 0.0);
        let ceiling = at(Roof, 0.0, 4.0, 0.0);
        for kind in [Furnace, Bed, SleepingBag, ElectricTurret] {
            assert!(!at(kind, 0.0, 0.0, 0.0).overlaps(&floor), "{kind:?}");
            assert!(!at(kind, 0.0, ceiling.top_walkable_y(0.0, 0.0).unwrap(), 0.0).overlaps(&ceiling), "{kind:?}");
            assert!(at(kind, 0.0, -0.5, 0.0).overlaps(&floor), "{kind:?}");
        }
        // Under a ceiling that half walls carry, a tall device has no room.
        assert!(at(ElectricTurret, 0.0, 0.0, 0.0).overlaps(&at(Roof, 0.0, 2.0, 0.0)));
        assert!(!at(Furnace, 0.0, 0.0, 0.0).overlaps(&at(Roof, 0.0, 2.0, 0.0)));
    }

    /// The steps meet the deck of their foundation and fall away from it, as their treads do,
    /// and no foundation goes where they stand.
    #[test]
    fn steps_go_down_and_outward_from_the_deck() {
        let ground = ReplicatedStructure::shape(BuildPieceKind::Foundation, Vec3::new(3.0, 10.0, 5.0), 0);
        let steps = ReplicatedStructure::shape(BuildPieceKind::Ramp, ground.pos - Vec3::X * STEPS_FROM_CENTRE, 270);
        let deck = ground.top_walkable_y(3.0, 5.0).unwrap();
        assert!((steps.top_walkable_y(1.0, 5.0).unwrap() - deck).abs() < 0.01);
        let outer = steps.top_walkable_y(1.0 - 5.1, 5.0).unwrap();
        assert!((deck - outer - 2.944).abs() < 0.01, "{outer}");
        assert!(!steps.overlaps(&ground));
        let beside = ReplicatedStructure::shape(BuildPieceKind::Foundation, ground.pos - Vec3::X * BUILD_GRID_SIZE, 0);
        assert!(steps.overlaps(&beside) && beside.overlaps(&steps));
    }

    /// One walks up the steps from the ground onto the deck.
    #[test]
    fn steps_are_walked_up_onto_the_deck() {
        let (terrain, parked) = road_and_jeep();
        let found_y = parked.pos.y - 1.25;
        let parts = [
            ReplicatedStructure::shape(BuildPieceKind::Foundation, Vec3::new(0.0, found_y, STEPS_FROM_CENTRE), 0),
            ReplicatedStructure::shape(BuildPieceKind::Ramp, Vec3::new(0.0, found_y, 0.0), 180),
        ];
        let (mut pos, mut velocity, mut grounded) = (Vec3::new(0.0, parked.pos.y, -4.0), Vec3::ZERO, true);
        for _ in 0..60 {
            step_player_kinematics(&terrain, &parts, &[], &mut pos, Vec2::Y, &mut velocity, &mut grounded, false, false, 4.0, 1.0 / 30.0);
        }
        assert!(pos.z > 2.6 && (pos.y - (found_y + 2.0)).abs() < 0.01, "{pos}");
    }

    /// Aimed at the steps, which stand off the grid, a foundation goes to the grid and not one
    /// step from them.
    #[test]
    fn a_foundation_does_not_line_up_with_the_steps() {
        let terrain = TerrainColliderGrid::load_default();
        let steps = ReplicatedStructure { id: 5, ..ReplicatedStructure::shape(BuildPieceKind::Ramp, Vec3::new(3.45, 20.0, 8.0), 270) };
        let (pos, _) = compute_build_snap(&terrain, std::slice::from_ref(&steps), Vec3::new(3.5, 20.0, 7.0), WorldHitTarget::Structure(5), BuildPieceKind::Foundation, 0);
        assert_eq!(pos.xz(), Vec2::new(4.0, 8.0));
    }

    #[test]
    fn water_depth_at_and_seafloor_transitions() {
        assert_eq!(water_depth_at(Vec3::new(0.0, SEA_LEVEL_Y + 2.0, 0.0)), 0.0);
        assert!((water_depth_at(Vec3::new(0.0, SEA_LEVEL_Y - 1.5, 0.0)) - 1.5).abs() < 1e-4);
        assert!(water_depth_at(Vec3::new(0.0, SEA_LEVEL_Y - 1.5, 0.0)) > WATER_SWIM_DEPTH);

        let grid = TerrainColliderGrid::default();
        assert!(grid.seafloor_y(999.0, 999.0) < SEA_LEVEL_Y);
        assert!(grid.ground_y(999.0, 999.0) < SEA_LEVEL_Y);
    }

    #[test]
    fn nested_water_mesh_sets_local_swim_height_but_is_not_walkable_terrain() {
        let doc = serde_json::json!({
            "asset": {"version": "2.0"}, "scenes": [{"nodes": [0, 2]}],
            "nodes": [{"name": "Water_lake", "translation": [0, 5, 0], "children": [1]}, {"name": "surface", "mesh": 0}, {"name": "bank", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}], "buffers": [{"byteLength": 36}]
        });
        let mut json = serde_json::to_vec(&doc).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF".to_vec();
        for header in [2, (28 + json.len() + 36) as u32, json.len() as u32, 0x4e4f534a] { glb.extend(header.to_le_bytes()); }
        glb.extend(json);
        glb.extend(36_u32.to_le_bytes());
        glb.extend(0x004e4942_u32.to_le_bytes());
        for vertex in [Vec3::ZERO, Vec3::Z * 2.0, Vec3::X * 2.0] {
            for coord in vertex.to_array() { glb.extend(coord.to_le_bytes()); }
        }
        let mut water = Vec::new();
        let (land, _, _) = parse_chunk_surfaces(&glb, &mut water).unwrap();
        assert_eq!((land.len(), water.len()), (1, 1));
        let mut grid = TerrainColliderGrid { sea_level_y: -2.0, water_triangles: Arc::new(water), ..default() };
        grid.finalize_from_tris(land);
        assert_eq!(grid.water_surface_y(Vec2::splat(0.5)), 5.0);
        assert_eq!(grid.seafloor_y(0.5, 0.5), 0.0);
        assert_eq!(grid.water_surface_y(Vec2::splat(8.0)), -2.0);
    }

    #[test]
    fn watercraft_floats_on_sea_and_blocks_dry_inland() {
        let mut grid = TerrainColliderGrid::default();
        // Build a dry ridge at z >= 10.0 so a boat driving +Z stops before climbing inland.
        grid.insert_triangle(TerrainTri {
            a: Vec3::new(-40.0, SEA_LEVEL_Y + 4.0, 10.0),
            b: Vec3::new(40.0, SEA_LEVEL_Y + 4.0, 10.0),
            c: Vec3::new(0.0, SEA_LEVEL_Y + 4.0, 60.0),
            normal: Vec3::Y,
            min_x: -40.0,
            max_x: 40.0,
            min_z: 10.0,
            max_z: 60.0,
        });
        let mut boat = ReplicatedVehicle {
            id: 5,
            cfg_id: VehicleKind::Speedboat.vehicle_cfg_id(),
            kind: VehicleKind::Speedboat,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, SEA_LEVEL_Y - 0.12, 0.0),
            yaw: 0.0,
            velocity: Vec3::ZERO,
            hp: 9000,
            max_hp: 9000,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 9,
            attitude: default(),
            weapon_cooldown: 0.0,
        };
        for _ in 0..45 {
            step_vehicle_kinematics(
                &grid,
                &[],
                &mut boat,
                VehicleDriveInput {
                    throttle: 1.0,
                    ..default()
                },
                1.0 / 30.0,
            );
        }
        assert!(
            (boat.pos.y - (SEA_LEVEL_Y - 0.12)).abs() < 1e-4,
            "boat must stay at waterline y={}",
            boat.pos.y
        );
        assert!(
            boat.pos.z <= 10.2,
            "boat must be blocked before dry highland ridge z={}",
            boat.pos.z
        );
    }

    #[test]
    fn boss_heli_and_boss_tank_spawn_and_damage_states() {
        let grid = TerrainColliderGrid::default();
        let enemies = generate_default_enemies(&grid);
        let heli = enemies
            .iter()
            .find(|e| e.kind == EnemyKind::BossHelicopter)
            .expect("BossHelicopter must spawn");
        assert!(heli.pos.y > SEA_LEVEL_Y + 20.0);
        assert_eq!(heli.kind.glb_stem(), "npc_wuzhuangzhishengji_1");
        assert_eq!(
            heli.kind.damaged_glb_stem(),
            Some("npc_wuzhuangzhishengji_1_posun")
        );

        let tank = enemies
            .iter()
            .find(|e| e.kind == EnemyKind::BossTank)
            .expect("BossTank must spawn");
        assert_eq!(tank.kind.glb_stem(), "npc_boss_1");
        assert_eq!(tank.kind.damaged_glb_stem(), Some("npc_boss_1_posun"));
        assert!(tank.kind.is_world_boss());

        assert!(generate_default_vehicles(&grid).is_empty(), "map 1 has no water to moor in");
    }

    #[test]
    fn all_installed_maps_bake_walkable_dry_spawn_hubs_and_distinct_vehicles() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS {
            let spec = map_world_spec(map_id);
            let grid = TerrainColliderGrid::load_for_map(map_id);
            assert_eq!(grid.map_id, map_id);
            assert!(
                grid.triangle_count() > 10_000,
                "map {map_id} ({}) must load real GLB terrain triangles, got {}",
                spec.name_en,
                grid.triangle_count()
            );
            assert!(
                grid.static_collider_count() > 0,
                "map {map_id} ({}) must attach solid sceneinfo monument/boulder colliders",
                spec.name_en
            );
            let spawn_y = grid.ground_y(grid.spawn_xz.x, grid.spawn_xz.y);
            assert!(
                spawn_y > grid.sea_level_y + 1.5,
                "map {map_id} ({}) spawn {:?} must be dry above sea_level_y={}, got y={spawn_y}",
                spec.name_en,
                grid.spawn_xz,
                grid.sea_level_y
            );
            let vehicles = generate_default_vehicles(&grid);
            assert!(vehicles.iter().all(|v| v.kind.is_watercraft()), "map {map_id}: nothing stands on land");
            if map_id != 1 {
                assert!(
                    vehicles.iter().any(|v| v.kind == VehicleKind::Speedboat),
                    "coastal/archipelago map {map_id} must moor a deep-water Speedboat"
                );
            }
            let enemies = generate_default_enemies(&grid);
            let peaceful = matches!(map_id, BASE_MAP_ID | BEGINNER_ISLAND_MAP_ID);
            assert_eq!(!enemies.iter().any(|e| e.kind.is_world_boss()), peaceful, "map {map_id}");
            if map_id == BEGINNER_ISLAND_MAP_ID {
                assert!(
                    enemies.iter().all(|e| {
                        Vec2::new(e.pos.x, e.pos.z).distance(grid.spawn_xz) > 200.0
                    }),
                    "the camp of the beginner island must stay peaceful"
                );
            }
        }
    }

    #[test]
    fn the_base_map_has_its_own_monsters_and_boats_and_no_free_vehicles() {
        let grid = TerrainColliderGrid::load_for_map(BASE_MAP_ID);
        let ground = grid.ground_y(BASE_SPOT.x, BASE_SPOT.y);
        assert!((ground - 50.7).abs() < 1.0, "base spot ground {ground}");

        let enemies = generate_default_enemies(&grid);
        let mut rings = [0_usize; 3];
        for enemy in &enemies {
            let distance = enemy.pos.xz().distance(BASE_SPOT);
            let ring = [150.0_f32, 185.0, 220.0]
                .iter()
                .position(|radius| (distance - radius).abs() < 1.0)
                .unwrap_or_else(|| panic!("monster {distance} m from the base spot"));
            rings[ring] += 1;
        }
        assert_eq!(rings, [8, 4, 8]);

        let vehicles = generate_default_vehicles(&grid);
        let kinds: Vec<_> = vehicles.iter().map(|vehicle| (vehicle.id, vehicle.kind)).collect();
        assert_eq!(
            kinds,
            [(1, VehicleKind::Speedboat), (2, VehicleKind::WoodenBoat)]
        );
        let nodes = generate_default_resource_nodes(&grid);
        assert!(!nodes.is_empty());
        // Only the trees the map itself has stand by the base spot.
        assert!(nodes.iter().filter(|node| !node.kind.is_scene())
            .all(|node| node.pos.xz().distance(BASE_SPOT) >= BASE_CLEAR_RADIUS - 0.01));
    }

    #[test]
    fn map_trees_become_nodes() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let nodes = generate_default_resource_nodes(&grid);
            let scene = MapSceneObjectsDb::load_for_map(map_id);
            let trees: Vec<_> = scene.instances.iter()
                .filter(|instance| is_scene_tree(&scene.prefabs[usize::from(instance.prefab_idx)].stem))
                .collect();
            assert!(!trees.is_empty(), "map {map_id}");
            // None of ours is left beside them.
            assert!(!nodes.iter().any(|node| matches!(node.kind, ResourceNodeKind::PineTree | ResourceNodeKind::PalmTree)));
            let felled: Vec<_> = nodes.iter().filter(|node| node.kind.is_scene()).collect();
            assert_eq!(felled.len(), trees.len(), "map {map_id}");
            // Each stands at its trunk, which only a few models have far from their origin.
            assert!(felled.iter().zip(&trees).all(|(node, tree)| node.pos.distance(tree.pos) <= 2.9 * tree.scale.x), "map {map_id}");
            assert!(trees.iter().all(|tree| TREE_TRUNKS.iter()
                .any(|trunk| trunk.0 == scene.prefabs[usize::from(tree.prefab_idx)].stem)), "map {map_id}");
            // The client finds each tree's node by its instance.
            let ids = scene_node_ids(&scene, &nodes);
            assert_eq!(ids.len(), trees.len(), "map {map_id}");
            let places: HashMap<u16, Vec3> = felled.iter().map(|node| (node.id, node.pos)).collect();
            assert!(ids.iter().all(|(&index, id)| {
                let instance = &scene.instances[index as usize];
                places.get(id) == scene_node(&scene, instance).map(|(_, pos)| pos).as_ref()
            }), "map {map_id}");
        }
    }

    /// The ground and the placements of a map have to come from one revision of the original:
    /// map 2 once had the tables of an older map, with most trees far above or under the ground.
    #[test]
    fn map_trees_stand_on_the_ground() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let scene = MapSceneObjectsDb::load_for_map(map_id);
            let trees: Vec<_> = scene.instances.iter()
                .filter(|instance| is_scene_tree(&scene.prefabs[usize::from(instance.prefab_idx)].stem))
                .collect();
            let grounded = trees.iter().filter(|tree| grid
                .sample_height_and_normal(tree.pos.x, tree.pos.z)
                .is_some_and(|(y, _)| (tree.pos.y - y).abs() < 4.0)).count();
            assert!(grounded * 100 >= trees.len() * 95, "map {map_id}: {grounded} of {}", trees.len());
        }
    }

    #[test]
    fn a_grid_query_returns_only_near_nodes() {
        let grid = TerrainColliderGrid::load_for_map(1);
        let field = NodeField::from(generate_default_resource_nodes(&grid));
        assert!(field.len() > 30_000, "{}", field.len());
        let tree = field.iter().find(|node| node.kind.is_scene()).unwrap();
        let at = tree.pos.xz() + Vec2::new(3.0, -5.0);
        let near: BTreeSet<u16> = field.near(at, 30.0).map(|node| node.id).collect();
        assert!(near.contains(&tree.id));
        assert!(near.len() < 500, "{}", near.len());
        for node in &field {
            let apart = node.pos.xz().distance(at);
            assert!(apart > 30.0 || near.contains(&node.id), "node {} at {apart} m is left out", node.id);
            assert!(apart < 80.0 || !near.contains(&node.id), "node {} at {apart} m is taken", node.id);
        }
        // A ray meets the same node with the grid as with the whole list.
        let eye = tree.pos + Vec3::new(40.0, 1.5, 33.0);
        for turn in 0..90_u8 {
            let way = Vec2::from_angle(f32::from(turn) * std::f32::consts::TAU / 90.0);
            let ray = Ray3d::new(eye, Dir3::new(Vec3::new(way.x, 0.0, way.y)).unwrap());
            let empty = TerrainColliderGrid::default();
            let hit = |nodes: Vec<&ReplicatedResourceNode>| {
                raycast_world(&empty, &[], nodes, &[], &[], ray, 120.0, None).map(|hit| hit.target)
            };
            assert_eq!(hit(field.along(ray, 120.0).collect()), hit(field.iter().collect()), "turn {turn}");
        }
    }

    #[test]
    fn every_installed_map_has_the_same_loot_boxes_each_time() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let nodes = generate_default_resource_nodes(&grid);
            assert_eq!(nodes, generate_default_resource_nodes(&grid));
            let ids: std::collections::BTreeSet<_> = nodes.iter().map(|node| node.id).collect();
            assert_eq!(ids.len(), nodes.len(), "map {map_id}");
            // Every id fits a page of destroyed nodes.
            let sent: std::collections::BTreeSet<_> = node_pages(ids.iter().copied())
                .iter()
                .flat_map(|(&page, bits)| node_ids(page, bits))
                .collect();
            assert_eq!(sent, ids, "map {map_id}");
            let boxes: Vec<_> = nodes.iter().filter(|node| node.kind.loot_box().is_some()).collect();
            assert_eq!(boxes.len(), BOXES_PER_MAP, "map {map_id}");
            let near = boxes.iter().filter(|node| node.pos.xz().distance(grid.spawn_xz) <= HUB_RING.1);
            assert!(near.count() >= BOXES_NEAR_HUB, "map {map_id}");
            if map_id == BASE_MAP_ID {
                assert!(boxes.iter().all(|node| node.pos.xz().distance(BASE_SPOT) >= BASE_CLEAR_RADIUS));
            }
            for kind in RESOURCE_KINDS.into_iter().filter(|kind| {
                // The rare kinds stand on some maps only, and our own trees only on a map
                // without trees of its own.
                !matches!(kind, ResourceNodeKind::PineTree | ResourceNodeKind::PalmTree | ResourceNodeKind::TitaniumOre
                    | ResourceNodeKind::EnergyOre | ResourceNodeKind::CopperOre | ResourceNodeKind::Coral)
            }) {
                // The beginner island has trees, ore and plants too.
                assert!(nodes.iter().any(|node| node.kind == kind), "map {map_id} {kind:?}");
            }
        }
    }

    #[test]
    fn coral_stands_on_the_sea_bed_and_rare_ore_among_the_boulders() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let nodes = generate_default_resource_nodes(&grid);
            let of = |kind| nodes.iter().filter(move |node| node.kind == kind);
            let corals = of(ResourceNodeKind::Coral).count();
            assert_eq!(corals, if CORAL_MAPS.contains(&map_id) { CORALS_PER_MAP } else { 0 }, "map {map_id}");
            for node in of(ResourceNodeKind::Coral) {
                let depth = grid.water_depth(node.pos);
                assert!((1.99..=10.01).contains(&depth), "map {map_id}: {depth}");
            }
            if CORAL_MAPS.contains(&map_id) {
                for kind in [ResourceNodeKind::EnergyOre, ResourceNodeKind::CopperOre] {
                    assert!(of(kind).count() > 0, "map {map_id} {kind:?}");
                }
            }
        }
    }

    #[test]
    fn maps_1_2_and_5_have_titanium() {
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let titanium = generate_default_resource_nodes(&grid)
                .into_iter()
                .filter(|node| node.kind == ResourceNodeKind::TitaniumOre)
                .collect::<Vec<_>>();
            assert_eq!(!titanium.is_empty(), TITANIUM_MAPS.contains(&map_id), "map {map_id}: {}", titanium.len());
            assert!(titanium.iter().all(|node| node.pos.xz().distance(grid.spawn_xz) >= 265.0), "map {map_id}");
        }
    }

    #[test]
    fn the_base_has_an_iron_and_a_sulfur_cluster() {
        for (map_id, at, kind) in named_mines() {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let spots = generate_default_resource_nodes(&grid)
                .into_iter()
                .filter(|node| node.kind == kind && node.pos.xz().distance(at) <= 80.0)
                .count();
            assert!(spots >= MINE_SPOTS, "map {map_id} {kind:?} at {at:?}: {spots}");
        }
    }

    #[test]
    fn every_resource_kind_has_its_model_and_hp() {
        for kind in RESOURCE_KINDS {
            assert!(resolve_assets_root().join(kind.glb_asset_path()).is_file(), "{}", kind.glb_asset_path());
            // cfg.TreeCfg and cfg.MineCfg give 300; one hit picks a plant.
            assert_eq!(kind.max_hp(), if kind.plant_id().is_some() { 1 } else { 300 }, "{kind:?}");
            assert!(!["Ore", "Plant"].contains(&kind.label(&LocalizationDb::default()).as_str()), "{kind:?}");
        }
    }

    #[test]
    fn each_loot_box_has_the_model_and_the_name_of_its_cfg_row() {
        let tables = GameTables::shared();
        for (index, spec) in LOOT_BOXES.iter().enumerate() {
            let row = tables.boxes.iter().find(|row| row.id == spec.box_id).unwrap();
            let stem = row.prefab_name.trim_start_matches("model/").trim_end_matches(".ab");
            assert_eq!(spec.model, format!("world_prefabs/{stem}.glb"));
            assert!(resolve_assets_root().join(spec.model).is_file(), "{}", spec.model);
            let kind = ResourceNodeKind::LootBox(index as u8);
            assert_eq!(i32::from(kind.max_hp()), row.hp);
            assert_ne!(kind.label(&LocalizationDb::default()), "Loot Box");
        }
    }

    #[test]
    fn no_default_boss_can_notice_a_player_at_the_spawn_or_respawn_rings_on_any_installed_map() {
        let tables = GameTables::shared();
        for map_id in INSTALLED_PLAYABLE_MAP_IDS.into_iter().filter(|id| is_installed_playable_map(*id)) {
            let grid = TerrainColliderGrid::load_for_map(map_id);
            let bosses: Vec<_> = generate_default_enemies(&grid)
                .into_iter()
                .filter(|enemy| enemy.kind.is_world_boss())
                .collect();
            let expected = if matches!(map_id, BASE_MAP_ID | BEGINNER_ISLAND_MAP_ID) { 0 } else { 3 };
            assert_eq!(bosses.len(), expected, "map {map_id}");
            for boss in bosses {
                let spec = MonsterSpec::from_tables(boss.cfg, &tables).unwrap();
                // A boss shoots only within its follow range of home, and only a player within
                // its defence range. Every spawn and respawn point is on a ring round the hub.
                let gap = boss.home_pos.xz().distance(grid.spawn_xz)
                    - MAX_RESPAWN_RADIUS
                    - spec.follow_range
                    - spec.defence_range;
                assert!(gap > 1.0, "map {map_id} {:?}: gap {gap}", boss.kind);
                assert!(patrol_circle(boss.kind, &spec).0 <= spec.follow_range, "{:?}", boss.kind);

                let (ground, normal) = grid
                    .sample_height_and_normal(boss.home_pos.x, boss.home_pos.z)
                    .unwrap_or_else(|| panic!("map {map_id} {:?} stands off the terrain", boss.kind));
                assert!(ground > grid.water_surface_y(boss.home_pos.xz()) + 0.3, "map {map_id} {:?} is wet", boss.kind);
                assert!(normal.y >= 0.75, "map {map_id} {:?} stands on a cliff", boss.kind);
                let height = boss.home_pos.y - ground;
                let wanted = if boss.kind.is_airborne() { 26.0 } else { 0.0 };
                assert!((height - wanted).abs() < 0.01, "map {map_id} {:?}: {height} above ground", boss.kind);
            }
        }
    }

    #[test]
    fn vehicles_climb_bumpy_hills_brake_before_reverse_and_slide_past_obstacles() {
        use crate::scene_objects::SCENE_OBJ_FLAG_SOLID_WALL;

        // 1. Downhill-to-uphill valley dip (-14 deg -> +27 deg) must never brick-wall a car or tank.
        let mut hill = TerrainColliderGrid::default();
        let add_quad = |grid: &mut TerrainColliderGrid, z0: f32, y0: f32, z1: f32, y1: f32| {
            let dz = z1 - z0;
            let dy = y1 - y0;
            let n = Vec3::new(0.0, dz, -dy).normalize();
            for tri in [
                [Vec3::new(-20.0, y0, z0), Vec3::new(20.0, y0, z0), Vec3::new(20.0, y1, z1)],
                [Vec3::new(-20.0, y0, z0), Vec3::new(20.0, y1, z1), Vec3::new(-20.0, y1, z1)],
            ] {
                grid.insert_triangle(TerrainTri {
                    a: tri[0],
                    b: tri[1],
                    c: tri[2],
                    normal: n,
                    min_x: -20.0,
                    max_x: 20.0,
                    min_z: z0,
                    max_z: z1,
                });
            }
        };
        add_quad(&mut hill, -20.0, 22.0, 0.0, 17.0);
        add_quad(&mut hill, 0.0, 17.0, 30.0, 32.0);

        for kind in [VehicleKind::OffroadJeep, VehicleKind::HuracanSportsCar, VehicleKind::ArmoredTank] {
            let mut veh = ReplicatedVehicle {
                id: 1,
                cfg_id: kind.vehicle_cfg_id(),
                kind,
                glb_stem: "".into(),
                pos: Vec3::new(0.0, 20.5, -14.0),
                yaw: 0.0,
                attitude: default(),
                velocity: Vec3::ZERO,
                hp: 9000,
                max_hp: 9000,
                fuel: 1000.0,
                max_fuel: 1000.0,
                fuel_consume: 0.017,
                driver_id: 1,
                weapon_cooldown: 0.0,
            };
            let drive = VehicleDriveInput { throttle: 1.0, ..default() };
            for _ in 0..120 {
                step_vehicle_kinematics(&hill, &[], &mut veh, drive, 1.0 / 30.0);
            }
            assert!(
                veh.pos.z > 10.0 && veh.pos.y > 22.0,
                "{kind:?} stalled in valley/hill: pos={:?}, vel={:?}",
                veh.pos,
                veh.velocity
            );
        }

        // 2. Opposing reverse pedal while rolling forward brakes to zero before engaging reverse.
        let (road, mut car) = road_and_jeep();
        car.velocity = Vec3::Z * 12.0;
        let reverse_pedal = VehicleDriveInput { throttle: -1.0, ..default() };
        let mut hit_stop = false;
        for _ in 0..45 {
            step_vehicle_kinematics(&road, &[], &mut car, reverse_pedal, 1.0 / 30.0);
            if car.forward_speed().abs() <= 0.46 {
                hit_stop = true;
                break;
            }
        }
        assert!(hit_stop, "car failed to brake to near-zero before reverse: v={}", car.forward_speed());

        // 3. Oblique wall contact slides forward along the wall instead of pinning the vehicle.
        let (mut walled, mut glider) = road_and_jeep();
        let wall = SceneCollider::fixture(
            quad(Vec3::new(0.0, 0.0, -20.0), Vec3::Z * 40.0, Vec3::Y * 4.0).to_vec(),
            Vec3::new(1.8, glider.pos.y, 0.0),
            Quat::IDENTITY,
            SCENE_OBJ_FLAG_SOLID_WALL,
        );
        walled.set_static_colliders(vec![wall]);
        glider.pos = Vec3::new(0.2, glider.pos.y, -8.0);
        glider.yaw = 0.35;
        for _ in 0..60 {
            step_vehicle_kinematics(&walled, &[], &mut glider, VehicleDriveInput { throttle: 1.0, ..default() }, 1.0 / 30.0);
        }
        assert!(glider.pos.z > 4.0, "vehicle wedged against wall instead of sliding: pos={:?}", glider.pos);
    }

    #[test]
    fn seated_driver_in_boat_or_car_is_shootable_while_hull_and_tank_armor_behave_realistically() {
        let terrain = TerrainColliderGrid::default();

        // 1. Open-deck Speedboat: aiming at the seated driver hits `Player(2)` (headshot >= 0.75),
        //    while aiming low at the bow hull hits `Vehicle(10)`.
        let boat = ReplicatedVehicle {
            id: 10,
            cfg_id: VehicleKind::Speedboat.vehicle_cfg_id(),
            kind: VehicleKind::Speedboat,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, 9.73, 12.0),
            yaw: std::f32::consts::PI,
            attitude: default(),
            velocity: Vec3::ZERO,
            hp: 900,
            max_hp: 900,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 2,
            weapon_cooldown: 0.0,
        };
        let (seat_pos, _) = boat.driver_seat_world_pose();
        let net_driver = crate::net::protocol::NetPlayerState {
            player_id: 2,
            pos: seat_pos.to_array(),
            yaw: boat.yaw,
            anim_state: 0,
            flags: crate::net::protocol::NetPlayerState::FLAG_IN_VEHICLE,
            held_item_id: 0,
        };
        let driver_hb = net_driver
            .hitbox()
            .expect("seated boat driver must expose an active hitbox");

        let head_aim = seat_pos + Vec3::Y * 0.66;
        let shooter_origin = Vec3::new(0.0, 11.2, 0.0);
        let head_ray = Ray3d::new(
            shooter_origin,
            Dir3::new(head_aim - shooter_origin).unwrap(),
        );
        let vehicles = vec![boat.clone()];
        let players = vec![driver_hb];
        let w_hit = raycast_world(&terrain, &[], &[], &[], &players, head_ray, 80.0, Some(1));
        let v_hit = raycast_vehicles(head_ray, 80.0, &vehicles);
        let resolved = resolve_world_or_vehicle_hit(w_hit, v_hit, &vehicles).unwrap();
        assert_eq!(resolved.target, WorldHitTarget::Player(2));
        assert!(players[0].body_fraction(resolved.point) >= 0.75);

        let hull_aim = boat.pos + Vec3::new(0.75, 0.25, -2.2);
        let hull_ray = Ray3d::new(
            shooter_origin,
            Dir3::new(hull_aim - shooter_origin).unwrap(),
        );
        let w_hull = raycast_world(&terrain, &[], &[], &[], &players, hull_ray, 80.0, Some(1));
        let v_hull = raycast_vehicles(hull_ray, 80.0, &vehicles);
        let resolved_hull = resolve_world_or_vehicle_hit(w_hull, v_hull, &vehicles).unwrap();
        assert_eq!(resolved_hull.target, WorldHitTarget::Vehicle(10));

        // 2. Enclosed ArmoredTank: shots aimed at crew inside steel hull hit `Vehicle(20)`, not `Player(3)`.
        let tank = ReplicatedVehicle {
            id: 20,
            cfg_id: VehicleKind::ArmoredTank.vehicle_cfg_id(),
            kind: VehicleKind::ArmoredTank,
            glb_stem: "".into(),
            pos: Vec3::new(0.0, 10.0, 14.0),
            yaw: 0.0,
            attitude: default(),
            velocity: Vec3::ZERO,
            hp: 950,
            max_hp: 950,
            fuel: 1000.0,
            max_fuel: 1000.0,
            fuel_consume: 0.017,
            driver_id: 3,
            weapon_cooldown: 0.0,
        };
        let (tank_seat, _) = tank.driver_seat_world_pose();
        let tank_crew = vec![PlayerHitbox::new_seated(3, tank_seat, tank.yaw)];
        let tank_ray = Ray3d::new(
            shooter_origin,
            Dir3::new((tank_seat + Vec3::Y * 0.35) - shooter_origin).unwrap(),
        );
        let tank_vehicles = vec![tank];
        let w_tank = raycast_world(&terrain, &[], &[], &[], &tank_crew, tank_ray, 80.0, Some(1));
        let v_tank = raycast_vehicles(tank_ray, 80.0, &tank_vehicles);
        let resolved_tank = resolve_world_or_vehicle_hit(w_tank, v_tank, &tank_vehicles).unwrap();
        assert_eq!(resolved_tank.target, WorldHitTarget::Vehicle(20));

        // 3. Wall collision emits deterministic `VehicleImpactKind::WallOrObstacle`.
        let (mut walled, mut car) = road_and_jeep();
        let solid = SceneCollider::fixture(
            quad(Vec3::new(-6.0, 0.0, 4.0), Vec3::X * 12.0, Vec3::Y * 4.0).to_vec(),
            Vec3::new(0.0, car.pos.y, 0.0),
            Quat::IDENTITY,
            crate::scene_objects::SCENE_OBJ_FLAG_SOLID_WALL,
        );
        walled.set_static_colliders(vec![solid]);
        car.pos = Vec3::new(0.0, car.pos.y, 2.2);
        car.yaw = 0.0;
        car.velocity = Vec3::Z * 14.0;
        let mut saw_impact = false;
        for _ in 0..15 {
            if let Some(ev) = step_vehicle_kinematics_with_impact(
                &walled,
                &[],
                &mut car,
                VehicleDriveInput { throttle: 1.0, ..default() },
                1.0 / 30.0,
            ) && ev.kind == VehicleImpactKind::WallOrObstacle
            {
                saw_impact = true;
                break;
            }
        }
        assert!(saw_impact, "ramming solid wall at 14 m/s must emit WallOrObstacle impact");
    }

    /// A closed convex rock between two rings of `sides` corners, its faces wound to
    /// look outwards.
    fn shell(sides: usize, (low_radius, low): (f32, f32), (high_radius, high): (f32, f32)) -> Vec<[Vec3; 3]> {
        let ring = |radius: f32, y: f32, i: usize| {
            let angle = (i as f32 + 0.5) * std::f32::consts::TAU / sides as f32;
            Vec3::new(radius * angle.cos(), y, radius * angle.sin())
        };
        let mut faces = Vec::new();
        for i in 0..sides {
            let (a, b) = (ring(low_radius, low, i), ring(low_radius, low, i + 1));
            let (c, d) = (ring(high_radius, high, i), ring(high_radius, high, i + 1));
            faces.extend([[a, c, b], [b, c, d], [Vec3::Y * high, d, c], [Vec3::Y * low, a, b]]);
        }
        faces
    }

    fn within(shell: &[[Vec3; 3]], point: Vec3) -> bool {
        shell.iter().all(|&[a, b, c]| (b - a).cross(c - a).dot(point - a) < -1e-3)
    }

    fn rock_world(colliders: Vec<SceneCollider>) -> TerrainColliderGrid {
        let mut grid = TerrainColliderGrid::flat_for_tests(0.0);
        // Dry land.
        grid.sea_level_y = -100.0;
        grid.set_static_colliders(colliders);
        grid
    }

    fn solid(faces: Vec<[Vec3; 3]>, name: &str) -> SceneCollider {
        SceneCollider::fixture(faces, Vec3::ZERO, Quat::IDENTITY, crate::scene_objects::SCENE_OBJ_FLAG_SOLID_WALL).with_prefab_name(name)
    }

    /// Walks a player from `from` along `heading`, jumping at the given tick and again
    /// every 27 ticks, and hands each tick's feet and footing to `seen`.
    fn wander(grid: &TerrainColliderGrid, from: Vec3, heading: Vec2, speed: f32, jump_at: Option<u32>, ticks: u32, mut seen: impl FnMut(Vec3, bool)) -> Vec3 {
        let (mut pos, mut velocity, mut grounded) = (from, Vec3::ZERO, true);
        for tick in 0..ticks {
            let jump = jump_at.is_some_and(|first| tick % 27 == first);
            step_player_kinematics(grid, &[], &[], &mut pos, heading, &mut velocity, &mut grounded, jump, false, speed, 1.0 / 30.0);
            seen(pos, grounded);
        }
        pos
    }

    /// Every walk and jump at the rock from eight sides: how many ticks a standing
    /// player had his chest or head in it, and the highest he stood.
    fn assault(grid: &TerrainColliderGrid, rock: &[[Vec3; 3]]) -> (u32, f32) {
        let (mut ticks_inside, mut highest) = (0, 0.0_f32);
        for side in 0..8 {
            let angle = side as f32 * std::f32::consts::TAU / 8.0 + 0.11;
            let away = Vec2::from_angle(angle);
            for speed in [5.0, 6.3] {
                for jump_at in [None, Some(0), Some(4), Some(9), Some(14), Some(19)] {
                    for aside in [0.0, 0.7] {
                        let from = away * 6.0 + away.perp() * aside;
                        wander(grid, Vec3::new(from.x, 0.0, from.y), -away, speed, jump_at, 75, |pos, grounded| {
                            if !grounded { return; }
                            highest = highest.max(pos.y);
                            ticks_inside += u32::from(within(rock, pos + Vec3::Y) || within(rock, pos + Vec3::Y * 1.6));
                        });
                    }
                }
            }
        }
        (ticks_inside, highest)
    }

    #[test]
    fn no_walk_or_jump_at_a_rock_ends_inside_it() {
        // A 45 degree mound, a sheer boulder just too tall to jump from the ground,
        // and a flank that begins above the chest.
        let mound = shell(8, (4.0, -0.01), (1.0, 2.76));
        let boulder = shell(4, (2.26, -0.5), (2.26, 1.45));
        let flank = shell(8, (2.45, 1.5), (1.0, 4.0));
        for (name, rock, top) in [("mound", mound, Some(2.76)), ("boulder", boulder, Some(1.45)), ("flank", flank, None)] {
            let grid = rock_world(vec![solid(rock.clone(), "rock_test")]);
            let (ticks_inside, highest) = assault(&grid, &rock);
            assert_eq!(ticks_inside, 0, "{name}");
            if let Some(top) = top {
                assert!((highest - top).abs() < 0.01, "{name}: stood at most {highest} of {top}");
            }
        }
    }

    #[test]
    fn a_player_inside_a_rock_walks_out_of_it() {
        let rock = shell(8, (3.0, -0.3), (2.0, 2.5));
        let grid = rock_world(vec![solid(rock.clone(), "stone_test")]);
        for side in 0..8 {
            let heading = Vec2::from_angle(side as f32 * std::f32::consts::TAU / 8.0);
            let end = wander(&grid, Vec3::ZERO, heading, 5.0, None, 60, |_, _| {});
            assert!(end.xz().length() > 3.5 && !within(&rock, end + Vec3::Y), "side {side}: {end}");
        }
        // The same rock mirrored pushes from outside still.
        let mirrored = SceneCollider::scaled_fixture(rock.clone(), Vec3::ZERO, Quat::IDENTITY,
            Vec3::new(-1.0, 1.0, 1.0), crate::scene_objects::SCENE_OBJ_FLAG_SOLID_WALL).with_prefab_name("sg_rock_test");
        let grid = rock_world(vec![mirrored]);
        let stopped = wander(&grid, Vec3::new(-6.0, 0.0, 0.0), Vec2::X, 5.0, None, 60, |_, _| {});
        assert!(stopped.x < -2.5, "walked into the mirrored rock: {stopped}");
        let out = wander(&grid, Vec3::ZERO, Vec2::X, 5.0, None, 60, |_, _| {});
        assert!(out.x > 3.5, "shut inside the mirrored rock: {out}");
    }

    #[test]
    fn a_doorway_gives_its_door_to_the_crosshair_open_or_shut_and_an_empty_one_its_frame() {
        let terrain = TerrainColliderGrid::default();
        let part = |id, kind, z| ReplicatedStructure { id, ..ReplicatedStructure::shape(kind, Vec3::new(0.0, 0.0, z), 0) };
        let ray = Ray3d::new(Vec3::Y * 1.5, Dir3::Z);
        let aimed = |parts: &[ReplicatedStructure]| {
            let hit = raycast_world(&terrain, parts, [], &[], &[], ray, 40.0, None);
            doorway_aim(parts, ray, hit, 40.0).map(|hit| hit.target)
        };
        let (frame, wall) = (part(1, BuildPieceKind::DoorFrame, 3.0), part(3, BuildPieceKind::Wall, 7.0));
        for open in [false, true] {
            let mut door = part(2, BuildPieceKind::Door, 3.0);
            door.is_open = open;
            for parts in [vec![frame.clone(), door.clone(), wall.clone()], vec![door, frame.clone()]] {
                assert_eq!(aimed(&parts), Some(WorldHitTarget::Structure(2)), "open {open}");
            }
        }
        assert_eq!(aimed(&[frame.clone(), wall.clone()]), Some(WorldHitTarget::Structure(1)));
        // What stands before the doorway keeps the crosshair.
        assert_eq!(aimed(&[part(4, BuildPieceKind::Wall, 1.5), frame.clone()]), Some(WorldHitTarget::Structure(4)));
        // And so does somebody seen through it.
        let parts = [frame];
        let peer = PlayerHitbox::new(9, Vec3::Z * 6.0, 0.0, false, false, false);
        let hit = raycast_world(&terrain, &parts, [], &[], &[peer], ray, 40.0, None);
        assert_eq!(doorway_aim(&parts, ray, hit, 40.0).map(|hit| hit.target), Some(WorldHitTarget::Player(9)));
        // A tree close behind it is gathered through it; a far one does not keep it from being shut.
        for (z, met) in [(4.0, WorldHitTarget::ResourceNode(5)), (12.0, WorldHitTarget::Structure(1))] {
            let tree = ReplicatedResourceNode { id: 5, kind: ResourceNodeKind::PineTree, pos: Vec3::Z * z, yaw: 0.0, hp: 10, max_hp: 10, respawn_secs: 0.0 };
            let hit = raycast_world(&terrain, &parts, [&tree], &[], &[], ray, 40.0, None);
            assert_eq!(doorway_aim(&parts, ray, hit, 40.0).map(|hit| hit.target), Some(met), "tree at {z}");
        }
    }

    #[test]
    fn a_building_wall_blocks_from_both_sides_and_its_deck_is_no_easier_to_reach() {
        use crate::scene_objects::SCENE_OBJ_FLAG_WALKABLE_DECK;
        let wall = quad(Vec3::new(2.0, 0.0, -5.0), Vec3::Z * 10.0, Vec3::Y * 4.0).to_vec();
        let grid = rock_world(vec![solid(wall, "building_test")]);
        for (from, heading) in [(0.0, Vec2::X), (4.0, Vec2::NEG_X)] {
            let end = wander(&grid, Vec3::new(from, 0.0, 0.0), heading, 5.0, Some(3), 60, |_, _| {});
            assert!((end.x - 2.0) * (from - 2.0) > 0.0, "through the wall from {from}: {end}");
        }
        // A deck 1.6 m up is past a jump from under it; a rock's face there is not.
        let deck = quad(Vec3::new(-2.0, 1.6, -2.0), Vec3::Z * 4.0, Vec3::X * 4.0).to_vec();
        for (name, reached) in [("building_test", false), ("rock_test", true)] {
            let grid = rock_world(vec![SceneCollider::fixture(deck.clone(), Vec3::ZERO, Quat::IDENTITY,
                SCENE_OBJ_FLAG_WALKABLE_DECK).with_prefab_name(name)]);
            let end = wander(&grid, Vec3::ZERO, Vec2::ZERO, 5.0, Some(0), 26, |_, _| {});
            assert_eq!((end.y - 1.6).abs() < 0.01, reached, "{name}: {end}");
        }
    }

    #[test]
    fn a_vehicle_is_stopped_by_a_rock_and_drives_out_of_one() {
        let (mut grid, car) = road_and_jeep();
        let rock = shell(4, (4.24, -0.5), (4.24, 3.0));
        grid.set_static_colliders(vec![SceneCollider::fixture(rock, car.pos + Vec3::Z * 9.0, Quat::IDENTITY,
            crate::scene_objects::SCENE_OBJ_FLAG_SOLID_WALL).with_prefab_name("rock_test")]);
        let drive = VehicleDriveInput { throttle: 1.0, ..default() };
        let mut outside = car.clone();
        for _ in 0..90 {
            step_vehicle_kinematics(&grid, &[], &mut outside, drive, 1.0 / 30.0);
        }
        // The near face is 6 m ahead.
        assert!(outside.pos.z < 6.0, "drove into the rock: {}", outside.pos);
        let mut inside = car.clone();
        inside.pos.z = 9.0;
        for _ in 0..90 {
            step_vehicle_kinematics(&grid, &[], &mut inside, drive, 1.0 / 30.0);
        }
        assert!(inside.pos.z > 14.0, "shut inside the rock: {}", inside.pos);
    }

    #[test]
    fn a_place_inside_a_rock_is_still_taken() {
        let grid = rock_world(vec![solid(shell(4, (4.24, -0.5), (4.24, 3.0)), "green rock_test")]);
        let near_a_face = Vec2::new(2.5, 0.0);
        let mut pushed = near_a_face;
        assert!(!grid.resolve_static_circle_xz(&mut pushed.x, &mut pushed.y, 1.0, 0.4, 2.0), "held inside: {pushed}");
        assert!(grid.static_circle_blocked(near_a_face, 1.0, 0.4, 2.0));
        assert!(grid.static_circle_blocked(Vec2::new(3.5, 0.0), 1.0, 0.4, 2.0));
        assert!(!grid.static_circle_blocked(Vec2::new(8.0, 0.0), 1.0, 0.4, 2.0));
    }
}
