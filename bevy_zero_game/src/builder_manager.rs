//! Pure-Bevy 1:1 `EasyBuildSystem` `BuildManager` & `BuilderBehaviour` controller backed by
//! decoded `cfg.BuildPart.json`, socket support validation, and UDP structure operations.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use bevy::prelude::*;

use crate::audio_mgr::AudioManager;
use crate::config::{
    BuildPartEntry, BuildSkinCfgEntry, DecodedOcFile, GameConfigs,
    LocalizationDb, resolve_assets_root,
};
use crate::effect_mgr::EffectMgr;
use crate::net::protocol::{
    OP_DEMOLISH_BUILD, OP_REPAIR_BUILD, OP_ROTATE_BUILD, OP_UPGRADE_BUILD,
};
use crate::net::transport::NetClientState;
use crate::sim::building::{
    BTN_DEMOLISH, BTN_MOVE, BTN_REPAIR, next_tier, part_row, place_cost, repair_cost, turns_after_build, upgrade_cost,
};
use crate::sim::ids::part_id;
use crate::sim::tables::GameTables;
use crate::states::AppState;
use crate::survival::{HotbarItem, SurvivalSessionState};
use crate::ui::panel_loader::strip_rich_text_tags;
use crate::sim::building::PLACE_REACH;
use crate::world_physics::{
    BuildPieceKind, ReplicatedStructure, TerrainColliderGrid, WorldRayHit, compute_build_snap, hand_gets_at,
};

/// How far apart two pieces may stand and still hold each other up.
const SNAP_CELL: f32 = 5.5;

/// Authentic `EasyBuildSystem` socket category (`SocketType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketType {
    Socket,
    Attachment,
}

/// Allowed snap piece & local offset transform on a socket (`PartOffset`).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PartOffset {
    pub part_type: BuildPieceKind,
    pub position: Vec3,
    /// Its heading against the parent's.
    pub yaw_deg: u16,
    pub scale: Vec3,
}

/// Authored socket descriptor on a structural piece (`SocketBehaviour`).
#[allow(dead_code)]
#[derive(Component, Debug, Clone)]
pub struct SocketBehaviour {
    pub parent_structure_id: u32,
    pub socket_id: u8,
    pub socket_type: SocketType,
    pub world_pos: Vec3,
    pub occupied_by: Option<u32>,
    pub part_offsets: Vec<PartOffset>,
}

/// Replicated building component tracking stability, socket graph, skin, and parent (`PartBehaviour`).
#[allow(dead_code)]
#[derive(Component, Debug, Clone)]
pub struct PartBehaviour {
    pub structure_id: u32,
    pub part_id: i32,
    pub kind: BuildPieceKind,
    pub tier: u8,
    pub skin_id: i32,
    pub stability: f32,
    pub grounded: bool,
    pub parent_id: Option<u32>,
    pub child_ids: Vec<u32>,
    pub sockets: Vec<SocketBehaviour>,
}

/// Explicit rejection reason matching `CantBuildType` in `BuilderBehaviour`.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CantBuildReason {
    #[default]
    None,
    InsufficientMaterial,
    TooFar,
    Underwater,
    SteepSlope,
    SocketOccupied,
    MissingSupport,
    DetectOverlap,
}

/// Authoritative client-side `BuildManager` holding all `622` `BuildPart.json` entries,
/// `BuildSkinCfg` variants, and the live `part_dic`.
#[derive(Resource, Default)]
pub struct BuildManager {
    pub by_id: HashMap<i32, BuildPartEntry>,
    pub part_dic: HashMap<u32, PartBehaviour>,
    pub skins_by_build_id: HashMap<i32, Vec<BuildSkinCfgEntry>>,
    pub synced: bool,
}

impl BuildManager {
    pub fn sync_from_configs(&mut self, configs: &GameConfigs) {
        if self.synced && !self.by_id.is_empty() {
            return;
        }
        self.by_id = configs
            .build_parts
            .iter()
            .map(|e| (e.id, e.clone()))
            .collect();
        self.skins_by_build_id.clear();
        for skin in &configs.build_skin_cfgs {
            self.skins_by_build_id
                .entry(skin.build_id)
                .or_default()
                .push(skin.clone());
        }
        self.synced = !self.by_id.is_empty();
    }

    /// Generates `EasyBuildSystem` sockets for a placed `ReplicatedStructure`.
    pub fn sockets_for_structure(s: &ReplicatedStructure) -> Vec<SocketBehaviour> {
        let mut out = Vec::new();
        let yaw = Quat::from_rotation_y(s.yaw_radians());
        let wall_kinds = [
            BuildPieceKind::Wall,
            BuildPieceKind::HalfWall,
            BuildPieceKind::WindowWall,
            BuildPieceKind::DoorFrame,
            BuildPieceKind::Fence,
        ];
        let roof_kinds = [
            BuildPieceKind::Roof,
            BuildPieceKind::TriangleRoof,
            BuildPieceKind::SlopedRoof,
        ];
        match s.kind {
            BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation => {
                let half = crate::world_physics::BUILD_GRID_SIZE * 0.5;
                let edges = [
                    (Vec3::new(0.0, 2.0, half), Vec3::new(0.0, 0.0, half * 2.0)),
                    (Vec3::new(half, 2.0, 0.0), Vec3::new(half * 2.0, 0.0, 0.0)),
                    (Vec3::new(0.0, 2.0, -half), Vec3::new(0.0, 0.0, -half * 2.0)),
                    (Vec3::new(-half, 2.0, 0.0), Vec3::new(-half * 2.0, 0.0, 0.0)),
                ];
                for (i, (edge_off, adj_off)) in edges.into_iter().enumerate() {
                    let mut offsets = Vec::with_capacity(8);
                    for wk in wall_kinds {
                        offsets.push(PartOffset {
                            part_type: wk,
                            position: edge_off,
                            yaw_deg: i as u16 * 90,
                            scale: Vec3::ONE,
                        });
                    }
                    offsets.push(PartOffset {
                        part_type: BuildPieceKind::Foundation,
                        position: adj_off,
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    });
                    offsets.push(PartOffset {
                        part_type: BuildPieceKind::TriangleFoundation,
                        position: adj_off,
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    });
                    offsets.push(PartOffset {
                        part_type: BuildPieceKind::Ramp,
                        position: adj_off.normalize() * crate::world_physics::STEPS_FROM_CENTRE,
                        yaw_deg: i as u16 * 90,
                        scale: Vec3::ONE,
                    });
                    out.push(SocketBehaviour {
                        parent_structure_id: s.id,
                        socket_id: i as u8,
                        socket_type: SocketType::Socket,
                        world_pos: s.pos + yaw * edge_off,
                        occupied_by: None,
                        part_offsets: offsets,
                    });
                }
                let center_off = Vec3::new(0.0, 2.0, 0.0);
                out.push(SocketBehaviour {
                    parent_structure_id: s.id,
                    socket_id: 4,
                    socket_type: SocketType::Attachment,
                    world_pos: s.pos + center_off,
                    occupied_by: None,
                    part_offsets: [
                        BuildPieceKind::LStairs,
                        BuildPieceKind::Workbench,
                        BuildPieceKind::TerritoryCabinet,
                        BuildPieceKind::Furnace,
                        BuildPieceKind::RefiningDevice,
                        BuildPieceKind::Generator,
                        BuildPieceKind::Battery,
                        BuildPieceKind::Turret,
                        BuildPieceKind::ElectricTurret,
                        BuildPieceKind::SleepingBag,
                        BuildPieceKind::Bed,
                    ]
                    .into_iter()
                    .map(|part_type| PartOffset {
                        part_type,
                        position: center_off,
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    })
                    .collect(),
                });
            }
            BuildPieceKind::Wall
            | BuildPieceKind::HalfWall
            | BuildPieceKind::WindowWall
            | BuildPieceKind::DoorFrame => {
                let story_h = if s.kind == BuildPieceKind::HalfWall {
                    2.0
                } else {
                    crate::world_physics::BUILD_STORY_HEIGHT
                };
                let half = crate::world_physics::BUILD_GRID_SIZE * 0.5;
                let mut top_offsets = Vec::new();
                for rk in roof_kinds {
                    top_offsets.push(PartOffset {
                        part_type: rk,
                        position: Vec3::new(0.0, story_h, half),
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    });
                    top_offsets.push(PartOffset {
                        part_type: rk,
                        position: Vec3::new(0.0, story_h, -half),
                        yaw_deg: 180,
                        scale: Vec3::ONE,
                    });
                }
                for wk in wall_kinds {
                    top_offsets.push(PartOffset {
                        part_type: wk,
                        position: Vec3::new(0.0, story_h, 0.0),
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    });
                }
                out.push(SocketBehaviour {
                    parent_structure_id: s.id,
                    socket_id: 0,
                    socket_type: SocketType::Socket,
                    world_pos: s.pos + Vec3::new(0.0, story_h, 0.0),
                    occupied_by: None,
                    part_offsets: top_offsets,
                });
                if s.kind == BuildPieceKind::DoorFrame {
                    out.push(SocketBehaviour {
                        parent_structure_id: s.id,
                        socket_id: 1,
                        socket_type: SocketType::Attachment,
                        world_pos: s.pos,
                        occupied_by: None,
                        part_offsets: vec![
                            PartOffset {
                                part_type: BuildPieceKind::Door,
                                position: Vec3::ZERO,
                                yaw_deg: 0,
                                scale: Vec3::ONE,
                            },
                            PartOffset {
                                part_type: BuildPieceKind::DoubleDoor,
                                position: Vec3::ZERO,
                                yaw_deg: 0,
                                scale: Vec3::ONE,
                            },
                        ],
                    });
                }
            }
            BuildPieceKind::Roof | BuildPieceKind::TriangleRoof => {
                let span = crate::world_physics::BUILD_GRID_SIZE;
                let half = span * 0.5;
                let edges = [
                    (Vec3::new(0.0, 0.0, span), Vec3::new(0.0, 0.0, half)),
                    (Vec3::new(span, 0.0, 0.0), Vec3::new(half, 0.0, 0.0)),
                    (Vec3::new(0.0, 0.0, -span), Vec3::new(0.0, 0.0, -half)),
                    (Vec3::new(-span, 0.0, 0.0), Vec3::new(-half, 0.0, 0.0)),
                ];
                for (i, (off, wall_off)) in edges.into_iter().enumerate() {
                    let mut offsets = Vec::new();
                    for rk in roof_kinds {
                        offsets.push(PartOffset {
                            part_type: rk,
                            position: off,
                            yaw_deg: 0,
                            scale: Vec3::ONE,
                        });
                    }
                    for wk in wall_kinds {
                        offsets.push(PartOffset {
                            part_type: wk,
                            position: wall_off,
                            yaw_deg: i as u16 * 90,
                            scale: Vec3::ONE,
                        });
                    }
                    out.push(SocketBehaviour {
                        parent_structure_id: s.id,
                        socket_id: i as u8,
                        socket_type: SocketType::Socket,
                        world_pos: s.pos + yaw * off,
                        occupied_by: None,
                        part_offsets: offsets,
                    });
                }
                out.push(SocketBehaviour {
                    parent_structure_id: s.id,
                    socket_id: 4,
                    socket_type: SocketType::Attachment,
                    world_pos: s.pos,
                    occupied_by: None,
                    part_offsets: [
                        BuildPieceKind::LStairs,
                        BuildPieceKind::Workbench,
                        BuildPieceKind::TerritoryCabinet,
                        BuildPieceKind::Furnace,
                        BuildPieceKind::RefiningDevice,
                        BuildPieceKind::Generator,
                        BuildPieceKind::Battery,
                        BuildPieceKind::Turret,
                        BuildPieceKind::ElectricTurret,
                        BuildPieceKind::SleepingBag,
                        BuildPieceKind::Bed,
                    ]
                    .into_iter()
                    .map(|part_type| PartOffset {
                        part_type,
                        position: Vec3::ZERO,
                        yaw_deg: 0,
                        scale: Vec3::ONE,
                    })
                    .collect(),
                });
            }
            _ => {}
        }
        out
    }

    /// Rebuilds `part_dic`, updates socket occupancy, runs structural stability BFS starting from
    /// grounded Foundations/Ramps, and returns any unsupported structure IDs (`stability <= 0.0`).
    pub fn recompute_stability(
        &mut self,
        structures: &[ReplicatedStructure],
        structure_skins: &HashMap<u32, i32>,
    ) -> Vec<u32> {
        self.part_dic.clear();
        let mut by_id_idx: HashMap<u32, usize> = HashMap::with_capacity(structures.len());
        let mut stabilities = vec![0.0_f32; structures.len()];
        let mut parents = vec![None; structures.len()];
        let mut queue = VecDeque::new();

        for (i, s) in structures.iter().enumerate() {
            by_id_idx.insert(s.id, i);
            let grounded = matches!(
                s.kind,
                BuildPieceKind::Foundation
                    | BuildPieceKind::TriangleFoundation
                    | BuildPieceKind::Ramp
                    | BuildPieceKind::Workbench
                    | BuildPieceKind::Turret
                    | BuildPieceKind::Generator
                    | BuildPieceKind::Battery
                    | BuildPieceKind::ElectricTurret
                    | BuildPieceKind::TerritoryCabinet
                    | BuildPieceKind::Furnace
                    | BuildPieceKind::RefiningDevice
                    | BuildPieceKind::SleepingBag
                    | BuildPieceKind::Bed
            );
            if grounded {
                stabilities[i] = 1.0;
                queue.push_back(i);
            }
        }

        // By cell, as a base of many pieces is too much to compare piece by piece.
        let mut cells: HashMap<IVec3, Vec<usize>> = HashMap::new();
        for (i, s) in structures.iter().enumerate() {
            cells.entry((s.pos / SNAP_CELL).floor().as_ivec3()).or_default().push(i);
        }
        // The pieces of the cells around a point, in the order of the list.
        let around = |at: Vec3| -> Vec<usize> {
            let cell = (at / SNAP_CELL).floor().as_ivec3();
            let mut near: Vec<usize> = (0..27)
                .filter_map(|n| cells.get(&(cell + IVec3::new(n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1))))
                .flatten()
                .copied()
                .collect();
            near.sort_unstable();
            near
        };

        let mut visited: HashSet<usize> = queue.iter().copied().collect();
        while let Some(curr_idx) = queue.pop_front() {
            let curr = &structures[curr_idx];
            let next_stab = stabilities[curr_idx] - 0.20;
            if next_stab <= 0.05 {
                continue;
            }
            for cand_idx in around(curr.pos) {
                let cand = &structures[cand_idx];
                if visited.contains(&cand_idx) {
                    continue;
                }
                let max_snap = match cand.kind {
                    BuildPieceKind::Door | BuildPieceKind::DoubleDoor => 1.35,
                    _ => SNAP_CELL,
                };
                if curr.pos.distance(cand.pos) <= max_snap {
                    stabilities[cand_idx] = next_stab;
                    parents[cand_idx] = Some(curr.id);
                    visited.insert(cand_idx);
                    queue.push_back(cand_idx);
                }
            }
        }

        let mut unsupported = Vec::new();
        for (i, s) in structures.iter().enumerate() {
            let mut sockets = Self::sockets_for_structure(s);
            for sock in &mut sockets {
                if let Some(occ) = around(sock.world_pos)
                    .into_iter()
                    .map(|j| &structures[j])
                    .find(|o| o.id != s.id && o.pos.distance_squared(sock.world_pos) < 0.8)
                {
                    sock.occupied_by = Some(occ.id);
                }
            }
            let stab = stabilities[i];
            if stab <= 0.0 {
                unsupported.push(s.id);
            }
            let part_id = part_id(s.kind, s.tier);
            let skin_id = structure_skins.get(&s.id).copied().unwrap_or(0);
            self.part_dic.insert(
                s.id,
                PartBehaviour {
                    structure_id: s.id,
                    part_id,
                    kind: s.kind,
                    tier: s.tier,
                    skin_id,
                    stability: stab,
                    grounded: stab >= 0.99,
                    parent_id: parents[i],
                    child_ids: Vec::new(),
                    sockets,
                },
            );
        }
        // Populate child_ids cleanly.
        let parent_links: Vec<(u32, u32)> = self
            .part_dic
            .iter()
            .filter_map(|(&id, p)| p.parent_id.map(|pid| (pid, id)))
            .collect();
        for (pid, cid) in parent_links {
            if let Some(parent) = self.part_dic.get_mut(&pid) {
                parent.child_ids.push(cid);
            }
        }
        unsupported
    }
}

/// Executes an EasyBuildSystem `BuilderBehaviour` structure action with VFX, AudioMgr SFX, and BS RPC.
#[allow(dead_code)]
pub fn perform_builder_operation(
    op_kind: BuilderOpKind,
    target_id: u32,
    client: &mut NetClientState,
    configs: &GameConfigs,
    audio: &mut AudioManager,
    fx: &mut EffectMgr,
) {
    let pos = client
        .structures
        .get(&target_id)
        .map_or(Vec3::ZERO, |s| s.pos);
    match op_kind {
        BuilderOpKind::Upgrade => {
            // Nothing to ask for, and nothing to play, at the top of the chain.
            if client
                .structures
                .get(&target_id)
                .is_some_and(|s| next_tier(s.kind, s.tier).is_none())
            {
                return;
            }
            client.send_world_op(OP_UPGRADE_BUILD, target_id, 0, 0, pos);
            fx.play_effect_at_world_pos(35, pos, 0.0, Some(configs));
            audio.play_at_pos(487, pos, Some(configs));
        }
        BuilderOpKind::Repair => {
            client.send_world_op(OP_REPAIR_BUILD, target_id, 0, 0, pos);
            audio.play_at_pos(486, pos, Some(configs));
        }
        BuilderOpKind::Rotate => {
            client.send_world_op(OP_ROTATE_BUILD, target_id, 0, 0, pos);
            audio.play_at_pos(486, pos, Some(configs));
        }
        BuilderOpKind::Demolish => {
            client.send_world_op(OP_DEMOLISH_BUILD, target_id, 0, 0, pos);
            fx.play_effect_at_world_pos(25, pos, 0.0, Some(configs));
            audio.play_at_pos(482, pos, Some(configs));
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuilderOpKind {
    Upgrade,
    Repair,
    Rotate,
    Demolish,
}

/// Operating mode mirroring `EasyBuildSystem.Runtimes.Internal.Builder.BuilderBehaviour`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BuilderMode {
    #[default]
    Inactive,
    Placement,
    Operate,
}

/// Catalog resolving each [`BuildPieceKind`] to its authentic `cfg.BuildPart.json` record.
#[derive(Resource, Clone, Default)]
pub struct BuildPartCatalog {
    by_kind: HashMap<u8, BuildPartEntry>,
    pub total_records: usize,
}

impl BuildPartCatalog {
    /// Builds the catalog from decoded `BuildPartEntry` records.
    pub fn from_entries(entries: &[BuildPartEntry]) -> Self {
        let mut by_kind = HashMap::new();
        for kind in BuildPieceKind::ALL {
            if let Some(entry) = entries.iter().find(|e| e.id == part_id(kind, 1)) {
                by_kind.insert(kind as u8, entry.clone());
            }
        }
        Self {
            by_kind,
            total_records: entries.len(),
        }
    }

    /// Loads `cfg.BuildPart.json` directly from assets (handy for offline tests).
    #[cfg_attr(not(test), expect(dead_code))]
    pub fn load_default() -> Result<Self, String> {
        let path = resolve_assets_root().join("config/cfg.BuildPart.json");
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let file: DecodedOcFile<BuildPartEntry> = serde_json::from_str(&raw)
            .map_err(|e| format!("failed to parse {}: {e}", path.display()))?;
        Ok(Self::from_entries(&file.records))
    }

    /// Returns the authentic `cfg.BuildPart.json` entry for `kind`.
    pub fn entry_for(&self, kind: BuildPieceKind) -> Option<&BuildPartEntry> {
        self.by_kind.get(&(kind as u8))
    }

    /// How far one press of the turn key turns a part of `kind`, in degrees: cfg `OnceAngle`,
    /// none for the steps.
    pub fn turn_step(&self, kind: BuildPieceKind) -> u16 {
        self.entry_for(kind).map_or(90, |e| e.once_angle.rem_euclid(360) as u16)
    }

    /// The heading that `turns` presses of the turn key give a part of `kind`.
    pub fn turned(&self, kind: BuildPieceKind, turns: u8) -> u16 {
        (u32::from(turns) * u32::from(self.turn_step(kind)) % 360) as u16
    }
}

/// After this many presses of the turn key every part is as it was: a full turn in steps of 90,
/// 120 or 180 degrees.
pub const TURNS: u8 = 12;

/// Live client-side `BuildManager` / `BuilderBehaviour` placement and operation state.
#[derive(Resource)]
pub struct BuilderManagerState {
    pub mode: BuilderMode,
    pub selected_piece: BuildPieceKind,
    /// Presses of the turn key, of [`TURNS`].
    pub turns: u8,
    pub free_build_mode: bool,
    pub build_bar_expanded: bool,
    pub aimed_structure_id: Option<u32>,
    pub aimed_structure_dist: f32,
    pub last_preview_valid: bool,
    pub last_preview_pos: Vec3,
    pub last_preview_yaw_deg: u16,
    pub last_preview_reason: String,
    pub last_snapped_to_socket: bool,
    pub last_stability_pct: u8,
    catalog_synced: bool,
}

impl Default for BuilderManagerState {
    fn default() -> Self {
        Self {
            mode: BuilderMode::Inactive,
            selected_piece: BuildPieceKind::Foundation,
            turns: 0,
            free_build_mode: false,
            build_bar_expanded: false,
            aimed_structure_id: None,
            aimed_structure_dist: f32::MAX,
            last_preview_valid: false,
            last_preview_pos: Vec3::ZERO,
            last_preview_yaw_deg: 0,
            last_preview_reason: String::new(),
            last_snapped_to_socket: false,
            last_stability_pct: 100,
            catalog_synced: false,
        }
    }
}

/// What placing a piece takes, beside what the player holds of that item.
#[derive(Debug, Clone)]
pub struct PlacementStock {
    pub item_name: String,
    pub need: i32,
    pub have: i32,
    /// The original's line for the shortage, empty while nothing is short.
    pub short: String,
}

/// `cfg.Strings` "缺少材料：".
const LACKING_STRING: i32 = 135;

/// The original's line for a short bag: `cfg.Strings` 135, the number that is missing and the
/// item [observed video: "Lacking Material:300Stone"]. `None` when the bag has all of `cost`.
pub(crate) fn shortage_line(
    cost: &[(i32, i32)],
    inventory: &BTreeMap<i32, i32>,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
) -> Option<String> {
    let (item, missing) = cost
        .iter()
        .map(|&(item, num)| (item, num.saturating_sub(inventory.get(&item).copied().unwrap_or(0))))
        .find(|&(_, missing)| missing > 0)?;
    let prefix = configs.get_string(l10n, LACKING_STRING, &[]);
    Some(format!("{prefix}{missing}{}", item_name(item, configs, l10n)))
}

/// What the bag lacks for an upgrade or a repair of a placed part, which the original says
/// before it asks the server.
pub(crate) fn part_shortage(
    op: BuilderOpKind,
    part: &ReplicatedStructure,
    inventory: &BTreeMap<i32, i32>,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
) -> Option<String> {
    let tables = GameTables::shared();
    let cost = match op {
        BuilderOpKind::Upgrade => upgrade_cost(&tables, part.kind, part.tier),
        BuilderOpKind::Repair => repair_cost(&tables, part.kind, part.tier, part.hp, part.max_hp),
        _ => None,
    }?;
    shortage_line(&cost, inventory, configs, l10n)
}

/// The operate rows that a placed part has for this player, as `UpdateBuildBasebtn` filters
/// the `btns` of its cfg row [ARM64 0x14C1A10].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PartOps {
    pub upgrade: bool,
    pub relocate: bool,
    pub rotate: bool,
    pub repair: bool,
    pub demolish: bool,
}

pub(crate) fn part_ops(part: &ReplicatedStructure, client: &NetClientState) -> PartOps {
    let tables = GameTables::shared();
    let Some(row) = part_row(&tables, part.kind, part.tier) else {
        return PartOps::default();
    };
    let own = client.local_player_id.is_none_or(|me| part.owner_id == me);
    PartOps {
        // A workbench has no upgrade button in cfg; the port upgrades it here [designed].
        upgrade: next_tier(part.kind, part.tier).is_some(),
        // [designed] Only its builder moves or turns a part, which is what the server allows.
        relocate: own && row.btns.contains(&BTN_MOVE),
        rotate: own && turns_after_build(&tables, part.kind, part.tier),
        repair: row.btns.contains(&BTN_REPAIR) && part.hp < part.max_hp,
        // [designed] Another player's part only where the server allows raiding.
        demolish: row.btns.contains(&BTN_DEMOLISH) && client.may_demolish(part.id),
    }
}

impl PlacementStock {
    /// For a part that is only moved: nothing is paid.
    pub fn free() -> Self {
        Self { item_name: String::new(), need: 0, have: 0, short: String::new() }
    }

    /// Reads the cost the server charges. A shape without one cannot be paid for.
    pub fn of(
        kind: BuildPieceKind,
        configs: &GameConfigs,
        l10n: &LocalizationDb,
        inventory: &BTreeMap<i32, i32>,
    ) -> Self {
        Self::of_tier(kind, 1, configs, l10n, inventory)
    }

    /// The same for a shape placed at a tier, which only a device item is.
    pub fn of_tier(
        kind: BuildPieceKind,
        tier: u8,
        configs: &GameConfigs,
        l10n: &LocalizationDb,
        inventory: &BTreeMap<i32, i32>,
    ) -> Self {
        let (item_id, need) = place_cost(&GameTables::shared(), kind, tier).unwrap_or((0, i32::MAX));
        Self {
            short: shortage_line(&[(item_id, need)], inventory, configs, l10n).unwrap_or_default(),
            item_name: item_name(item_id, configs, l10n),
            need,
            have: inventory.get(&item_id).copied().unwrap_or(0),
        }
    }
}

/// The `cfg.ItemCfg` types the Device row lists.
const DEVICE_ROW_TYPES: [i32; 2] = [78, 126];
/// The types a quick slot turns into a placement preview.
const DEVICE_SLOT_TYPES: [i32; 2] = [78, 181];
/// The item "Automatic Rifle Device" is a part of its own in the original. The port's gun turret
/// is the part that costs one of it, so the item places that turret. [designed]
const GUN_DEVICE_ITEM: i32 = 26038;

/// The shape and tier that a device item places: a part of the port that costs one of the item
/// itself. [designed] `None` for an item whose part has no shape here.
pub(crate) fn device_part(item_id: i32) -> Option<(BuildPieceKind, u8)> {
    if item_id == GUN_DEVICE_ITEM {
        return Some((BuildPieceKind::Turret, 1));
    }
    let (kind, tier) = crate::sim::ids::part_from_id(item_id)?;
    (place_cost(&GameTables::shared(), kind, tier)? == (item_id, 1)).then_some((kind, tier))
}

/// The held items of the Device row with their counts, by item id [designed].
pub(crate) fn held_devices(configs: &GameConfigs, inventory: &BTreeMap<i32, i32>) -> Vec<(i32, i32)> {
    inventory
        .iter()
        .filter(|&(&item, &num)| {
            num > 0 && configs.item_cfgs.iter().any(|row| row.id == item && DEVICE_ROW_TYPES.contains(&row.item_type))
        })
        .map(|(&item, &num)| (item, num))
        .collect()
}

/// Enters build mode with the preview of the device in a quick slot.
pub(crate) fn use_device_slot(survival: &mut SurvivalSessionState, slot: usize, configs: &GameConfigs) {
    let Some(item) = survival.quick_slot_items.get(slot).copied().flatten() else {
        return;
    };
    let usable = configs.item_cfgs.iter().any(|row| row.id == item && DEVICE_SLOT_TYPES.contains(&row.item_type));
    if let Some((kind, _)) = device_part(item).filter(|_| usable)
        && survival.device_item != Some(item)
    {
        survival.pick_device(item, kind);
    }
}

pub(crate) fn item_name(item_id: i32, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    configs
        .item_cfgs
        .iter()
        .find(|item| item.id == item_id)
        .map_or_else(
            || format!("Item #{item_id}"),
            |item| strip_rich_text_tags(l10n.tr(&item.name)),
        )
}

/// The upgrade from `tier` as a prompt names it, with what the server charges for it: it refuses
/// a short bag without a word. `None` at the last level.
pub fn upgrade_offer(
    kind: BuildPieceKind,
    tier: u8,
    configs: &GameConfigs,
    l10n: &LocalizationDb,
) -> Option<String> {
    let level = next_tier(kind, tier)?;
    let price: Vec<_> = upgrade_cost(&GameTables::shared(), kind, tier)?
        .into_iter()
        .map(|(item_id, num)| format!("-{num} {}", item_name(item_id, configs, l10n)))
        .collect();
    Some(format!("Upgrade to Lv.{level} ({})", price.join(", ")))
}

/// Result of evaluating a candidate building placement against sockets, collisions, terrain, and material stock.
#[derive(Debug, Clone)]
pub struct BuildPlacementEval {
    pub valid: bool,
    pub pos: Vec3,
    pub yaw_deg: u16,
    pub snapped_to_socket: bool,
    pub stability_pct: u8,
    pub reason: String,
}

fn find_best_socket_snap(
    structures: &[ReplicatedStructure],
    hit_point: Vec3,
    kind: BuildPieceKind,
    user_yaw: u16,
) -> Option<(Vec3, u16, u8)> {
    // Deployables place freely on floors/terrain rather than locking solely to the tile center.
    if matches!(
        kind,
        BuildPieceKind::Workbench
            | BuildPieceKind::Turret
            | BuildPieceKind::Generator
            | BuildPieceKind::Battery
            | BuildPieceKind::ElectricTurret
            | BuildPieceKind::TerritoryCabinet
            | BuildPieceKind::Furnace
            | BuildPieceKind::RefiningDevice
            | BuildPieceKind::SleepingBag
            | BuildPieceKind::Bed
    ) {
        return None;
    }

    let is_door = matches!(kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor);
    let max_snap_radius = if is_door { 3.2 } else { 2.65 };
    // By the distance to the socket or to the part's place, whichever is nearer, and then to
    // the place: one socket of a wall's top holds the ceiling on either side.
    let mut best: Option<((f32, f32), Vec3, u16, u8)> = None;

    for parent in structures {
        let yaw = Quat::from_rotation_y(parent.yaw_radians());
        for sock in BuildManager::sockets_for_structure(parent) {
            for po in &sock.part_offsets {
                if po.part_type != kind {
                    continue;
                }
                let cand_pos = parent.pos + yaw * po.position;
                let to_place = hit_point.distance(cand_pos);
                let dist = hit_point.distance(sock.world_pos).min(to_place);
                if dist > max_snap_radius {
                    continue;
                }
                let cand_rot = if is_door {
                    parent.yaw_deg
                } else if matches!(
                    kind,
                    BuildPieceKind::Foundation
                        | BuildPieceKind::TriangleFoundation
                        | BuildPieceKind::Roof
                        | BuildPieceKind::TriangleRoof
                        | BuildPieceKind::SlopedRoof
                        | BuildPieceKind::LStairs
                ) {
                    user_yaw
                } else {
                    (parent.yaw_deg + po.yaw_deg) % 360
                };
                let candidate = ReplicatedStructure::shape(kind, cand_pos, cand_rot);
                if structures.iter().any(|existing| candidate.overlaps(existing)) {
                    continue;
                }
                let parent_stab = match parent.kind {
                    BuildPieceKind::Foundation
                    | BuildPieceKind::TriangleFoundation
                    | BuildPieceKind::Ramp => 100_u8,
                    BuildPieceKind::Wall
                    | BuildPieceKind::HalfWall
                    | BuildPieceKind::WindowWall
                    | BuildPieceKind::DoorFrame => 85,
                    _ => 70,
                };
                if best.is_none_or(|b| (dist, to_place) < b.0) {
                    best = Some(((dist, to_place), cand_pos, cand_rot, parent_stab));
                }
            }
        }
    }

    best.map(|(_, p, r, stab)| (p, r, stab))
}

/// Whether parts of `kind` stand in a socket of another part and nowhere else.
fn hangs(kind: BuildPieceKind) -> bool {
    matches!(
        kind,
        BuildPieceKind::Wall
            | BuildPieceKind::HalfWall
            | BuildPieceKind::WindowWall
            | BuildPieceKind::Fence
            | BuildPieceKind::DoorFrame
            | BuildPieceKind::Door
            | BuildPieceKind::DoubleDoor
            | BuildPieceKind::Roof
            | BuildPieceKind::TriangleRoof
            | BuildPieceKind::SlopedRoof
    )
}

/// What holds `part` up, for the preview and for the server: what hangs stands where a socket
/// of another part takes its kind, the steps hang on a foundation and the stairs stand on a
/// foundation or floor. The bed lies on the top of a foundation or floor, as its prefab may not
/// stand on the ground (`CanGround` 0, `RequireSockets` 1). Foundations, the sleeping bag and the
/// other devices need nothing. A saved base is not asked.
pub(crate) fn supported(structures: &[ReplicatedStructure], part: &ReplicatedStructure) -> bool {
    let mut others = structures.iter().filter(|other| other.id != part.id);
    let floor = |other: &ReplicatedStructure| {
        matches!(other.kind, BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation)
    };
    match part.kind {
        BuildPieceKind::Ramp => others.any(|other| {
            floor(other)
                && (other.pos.y - part.pos.y).abs() < 0.5
                && other.pos.xz().distance(part.pos.xz()) <= crate::world_physics::STEPS_FROM_CENTRE + 0.15
        }),
        BuildPieceKind::LStairs => others.any(|other| {
            (floor(other) || matches!(other.kind, BuildPieceKind::Roof | BuildPieceKind::TriangleRoof))
                && other.pos.distance(part.pos) <= 5.0
        }),
        BuildPieceKind::Bed => others.any(|other| {
            (floor(other) || matches!(other.kind, BuildPieceKind::Roof | BuildPieceKind::TriangleRoof))
                && other.top_walkable_y(part.pos.x, part.pos.z).is_some_and(|top| (part.pos.y - top).abs() < 0.3)
        }),
        kind if hangs(kind) => others.any(|parent| {
            let yaw = Quat::from_rotation_y(parent.yaw_radians());
            BuildManager::sockets_for_structure(parent).iter().flat_map(|socket| &socket.part_offsets).any(|offer| {
                // A wall or door stands along its socket; a ceiling or roof may face any way.
                let along = match kind {
                    BuildPieceKind::Roof | BuildPieceKind::TriangleRoof | BuildPieceKind::SlopedRoof => true,
                    BuildPieceKind::Door | BuildPieceKind::DoubleDoor => (part.yaw_deg + 360 - parent.yaw_deg) % 180 == 0,
                    _ => (part.yaw_deg + 720 - parent.yaw_deg - offer.yaw_deg) % 180 == 0,
                };
                offer.part_type == kind && along && part.pos.distance(parent.pos + yaw * offer.position) < 0.05
            })
        }),
        _ => true,
    }
}

/// Evaluates 1:1 socket snapping, structural support, duplicate overlap, slope, waterline, and resource cost.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_build_placement(
    terrain: &TerrainColliderGrid,
    structures: &[ReplicatedStructure],
    player_pos: Vec3,
    hit: &WorldRayHit,
    kind: BuildPieceKind,
    yaw_deg: u16,
    free_build_mode: bool,
    stock: &PlacementStock,
) -> BuildPlacementEval {
    // What hangs goes into its socket in either mode: there is no building without one.
    let (pos, snapped_yaw, snapped_to_socket, stability_pct) = if free_build_mode && !hangs(kind) && kind != BuildPieceKind::Ramp {
        (hit.point, yaw_deg, false, 100)
    } else if let Some((s_pos, s_rot, stab)) =
        find_best_socket_snap(structures, hit.point, kind, yaw_deg)
    {
        (s_pos, s_rot, true, stab)
    } else {
        let (p, r) = compute_build_snap(terrain, structures, hit.point, hit.target, kind, yaw_deg);
        let stab = match kind {
            BuildPieceKind::Foundation
            | BuildPieceKind::TriangleFoundation
            | BuildPieceKind::Ramp
            | BuildPieceKind::Workbench
            | BuildPieceKind::Turret
            | BuildPieceKind::Generator
            | BuildPieceKind::Battery
            | BuildPieceKind::ElectricTurret
            | BuildPieceKind::TerritoryCabinet
            | BuildPieceKind::Furnace
            | BuildPieceKind::RefiningDevice
            | BuildPieceKind::SleepingBag
            | BuildPieceKind::Bed => 100,
            BuildPieceKind::Roof | BuildPieceKind::TriangleRoof | BuildPieceKind::SlopedRoof => 70,
            _ => 85,
        };
        (p, r, false, stab)
    };

    if stock.have < stock.need {
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: stock.short.clone(),
        };
    }

    if pos.distance(player_pos) > 22.0 {
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: "Too far to build here".to_owned(),
        };
    }

    if pos.y < terrain.sea_level_y - 1.2 {
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: format!("Cannot build {} deep underwater", kind.label()),
        };
    }

    if matches!(
        kind,
        BuildPieceKind::Foundation | BuildPieceKind::TriangleFoundation
    ) && !snapped_to_socket
        && hit.normal.y < 0.35
        && !free_build_mode
    {
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: "Slope too steep for Foundation".to_owned(),
        };
    }

    // No two parts in one place, and no device in a wall, door or ceiling.
    let candidate = ReplicatedStructure::shape(kind, pos, snapped_yaw);
    if let Some(other) = structures.iter().find(|s| candidate.overlaps(s)) {
        let reason = if candidate.is_device() == other.is_device() {
            format!("{} socket already occupied", kind.label())
        } else {
            format!("{} would run into the {}", kind.label(), other.kind.label())
        };
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason,
        };
    }

    // Walls, doors, ceilings and roofs hang on a socket, never on the grid under the aim
    // [observed `RequireSockets` 1 on the original's wall, window wall, door frame, door and
    // ceiling; designed for the others]. The server asks for the same support.
    if !supported(structures, &candidate) || hangs(kind) && !snapped_to_socket {
        let need = match kind {
            BuildPieceKind::Door | BuildPieceKind::DoubleDoor => "a Doorframe",
            BuildPieceKind::Roof | BuildPieceKind::TriangleRoof | BuildPieceKind::SlopedRoof => "Walls or Roofs",
            BuildPieceKind::LStairs | BuildPieceKind::Bed => "a Foundation or Floor",
            _ => "a Foundation",
        };
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: format!("{} requires {need} socket support", kind.label()),
        };
    }

    // The server refuses it too: out of the builder's sight, or into him.
    let shape = ReplicatedStructure::shape(kind, pos, snapped_yaw);
    if !hand_gets_at(terrain, structures, player_pos, &shape, PLACE_REACH) || shape.pushes_player(player_pos) {
        return BuildPlacementEval {
            valid: false,
            pos,
            yaw_deg: snapped_yaw,
            snapped_to_socket,
            stability_pct,
            reason: "Cannot place in this location".to_owned(),
        };
    }

    let snap_tag = if snapped_to_socket {
        "Socket Snap"
    } else if free_build_mode {
        "Free"
    } else {
        "Grid"
    };
    BuildPlacementEval {
        valid: true,
        pos,
        yaw_deg: snapped_yaw,
        snapped_to_socket,
        stability_pct,
        reason: format!(
            "Place {} (-{} {}) | {} ({stability_pct}%)",
            kind.label(),
            stock.need,
            stock.item_name,
            snap_tag,
        ),
    }
}

/// Synchronizes [`BuildPartCatalog`], [`BuildManager`], and [`BuilderManagerState`] during `InGame`.
pub struct BuilderManagerPlugin;

impl Plugin for BuilderManagerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BuildPartCatalog>()
            .init_resource::<BuildManager>()
            .init_resource::<BuilderManagerState>()
            .add_systems(
                Update,
                sync_builder_manager_state.run_if(in_state(AppState::InGame)),
            );
    }
}

fn sync_builder_manager_state(
    configs: Res<GameConfigs>,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    mut catalog: ResMut<BuildPartCatalog>,
    mut builder: ResMut<BuilderManagerState>,
    mut mgr_opt: Option<ResMut<BuildManager>>,
    mut last_rev: Local<(u32, usize)>,
) {
    if (!builder.catalog_synced || catalog.total_records == 0) && !configs.build_parts.is_empty() {
        *catalog = BuildPartCatalog::from_entries(&configs.build_parts);
        builder.catalog_synced = true;
    }
    if let Some(ref mut mgr) = mgr_opt {
        mgr.sync_from_configs(&configs);
        // Not `world_rev`: a turret's shot raises that, and this takes tens of ms in a big base.
        let rev = (client.structures_rev, client.structure_skins.len());
        if *last_rev != rev {
            *last_rev = rev;
            let list: Vec<ReplicatedStructure> = client.structures.values().cloned().collect();
            let _ = mgr.recompute_stability(&list, &client.structure_skins);
        }
    }

    match survival.active_item() {
        HotbarItem::Build(kind) => {
            builder.mode = BuilderMode::Placement;
            builder.selected_piece = kind;
            builder.build_bar_expanded = true;
        }
        _ => {
            builder.mode = if survival.aimed_structure_id.is_some() {
                BuilderMode::Operate
            } else {
                BuilderMode::Inactive
            };
        }
    }
    builder.turns = survival.build_turns;
    builder.aimed_structure_id = survival.aimed_structure_id;
    builder.aimed_structure_dist = survival
        .aimed_structure_id
        .and_then(|sid| client.structures.get(&sid))
        .zip(client.local_player_state())
        .map(|(s, p)| s.pos.distance(Vec3::from_array(p.pos)))
        .unwrap_or(f32::MAX);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::{SEA_LEVEL_Y, WorldHitTarget};

    fn stock(have: i32) -> PlacementStock {
        PlacementStock { item_name: "Wood".to_owned(), need: 50, have, short: "Not enough Wood".to_owned() }
    }

    #[test]
    fn a_preview_at_the_players_own_feet_is_refused() {
        let terrain = TerrainColliderGrid::default();
        let spot = Vec3::Y * (terrain.sea_level_y + 1.0);
        let ground = WorldRayHit { dist: 2.0, point: spot, normal: Vec3::Y, target: WorldHitTarget::Terrain };
        for (beside, valid) in [(0.0, false), (1.2, false), (2.0, true)] {
            let player = spot + Vec3::X * beside;
            let eval = evaluate_build_placement(
                &terrain, &[], player, &ground, BuildPieceKind::ElectricTurret, 0, true, &stock(50),
            );
            assert_eq!(eval.valid, valid, "{player}: {}", eval.reason);
        }
    }

    #[test]
    fn loads_real_build_part_cfg_and_maps_all_piece_kinds() {
        let catalog = BuildPartCatalog::load_default().expect("cfg.BuildPart.json must load");
        assert!(catalog.total_records >= 500);
        for kind in BuildPieceKind::ALL {
            assert!(
                catalog.entry_for(kind).is_some(),
                "BuildPieceKind::{kind:?} must map to a decoded BuildPart record"
            );
        }
        assert_eq!(catalog.turn_step(BuildPieceKind::Foundation), 90);
        assert_eq!(catalog.turn_step(BuildPieceKind::TriangleFoundation), 120);
        assert_eq!(catalog.turn_step(BuildPieceKind::Wall), 180);
        assert_eq!(catalog.turn_step(BuildPieceKind::Ramp), 0);
        assert_eq!(catalog.turned(BuildPieceKind::TriangleFoundation, 2), 240);
        for kind in BuildPieceKind::ALL {
            assert_eq!(catalog.entry_for(kind).unwrap().id, part_id(kind, 1), "{kind:?}");
        }
        assert_eq!(catalog.turn_step(BuildPieceKind::Generator), 90);
        assert_eq!(catalog.turn_step(BuildPieceKind::Battery), 90);
    }

    #[test]
    fn placement_stock_is_the_server_cost_beside_the_held_amount_of_that_item() {
        let inventory = BTreeMap::from([(50001, 30), (26006, 1), (26024, 9)]);
        let (configs, l10n) = (GameConfigs::default(), LocalizationDb::default());
        for (kind, need, have) in [
            (BuildPieceKind::Wall, 50, 30),
            (BuildPieceKind::Workbench, 1, 9),
            (BuildPieceKind::TerritoryCabinet, 1, 1),
        ] {
            let stock = PlacementStock::of(kind, &configs, &l10n, &inventory);
            assert_eq!((stock.need, stock.have), (need, have), "{kind:?}");
        }
    }

    #[test]
    fn a_device_item_places_the_part_that_costs_it() {
        for (item, part) in [
            (26024, Some((BuildPieceKind::Workbench, 1))),
            (26022, Some((BuildPieceKind::SleepingBag, 1))),
            (26030, Some((BuildPieceKind::Bed, 1))),
            (26025, Some((BuildPieceKind::Workbench, 2))),
            (26006, Some((BuildPieceKind::TerritoryCabinet, 1))),
            (26038, Some((BuildPieceKind::Turret, 1))),
            (27650, Some((BuildPieceKind::ElectricTurret, 1))),
            // A wall is built of wood, not of a wall; C4 has no shape.
            (24012, None),
            (24013, None),
            (27631, None),
        ] {
            assert_eq!(device_part(item), part, "{item}");
        }
    }

    #[test]
    fn the_device_row_holds_the_held_items_of_its_two_types() {
        let configs = crate::config::load_item_configs_for_tests();
        // A workbench, the gun device, a C4 charge, wood and a cabinet that is used up.
        let bag = BTreeMap::from([(26024, 2), (26038, 1), (27631, 3), (50001, 40), (26006, 0)]);
        assert_eq!(held_devices(&configs, &bag), [(26024, 2), (26038, 1), (27631, 3)]);
    }

    #[test]
    fn a_device_is_previewed_only_after_it_is_picked() {
        let mut survival = SurvivalSessionState::default();
        survival.toggle_device_row();
        assert!(survival.build_mode && survival.device_row && survival.nothing_in_hand());
        survival.pick_device(26024, BuildPieceKind::Workbench);
        assert_eq!(survival.device_item, Some(26024));
        assert!(survival.device_row && !survival.nothing_in_hand());
        survival.pick_device(26024, BuildPieceKind::Workbench);
        assert!(survival.nothing_in_hand(), "the same cell cancels");
        survival.pick_device(26040, BuildPieceKind::Generator);
        survival.toggle_device_row();
        assert!(!survival.device_row && survival.nothing_in_hand(), "closing drops the preview");
        survival.enter_build_mode(BuildPieceKind::Wall);
        assert!(!survival.device_row && !survival.nothing_in_hand());

        let configs = crate::config::load_item_configs_for_tests();
        survival.exit_build_mode();
        survival.quick_slot_items[0] = Some(26038);
        use_device_slot(&mut survival, 0, &configs);
        assert_eq!((survival.build_mode, survival.device_item), (true, Some(26038)));
        assert_eq!(survival.active_build_piece, BuildPieceKind::Turret);
    }

    #[test]
    fn a_short_bag_is_told_in_the_original_s_words() {
        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let terrain = TerrainColliderGrid::default();
        let ground = WorldRayHit { dist: 4.0, point: Vec3::ZERO, normal: Vec3::Y, target: WorldHitTarget::Terrain };
        for (kind, item_id, have, missing) in [(BuildPieceKind::Furnace, 26508, 0, 1), (BuildPieceKind::Wall, 50001, 30, 20)] {
            let stock = PlacementStock::of(kind, &configs, &l10n, &BTreeMap::from([(item_id, have)]));
            let eval = evaluate_build_placement(&terrain, &[], Vec3::ZERO, &ground, kind, 0, true, &stock);
            // cfg.Strings 135, in the untranslated words of the tables.
            assert_eq!(eval.reason, format!("缺少材料：{missing}{}", item_name(item_id, &configs, &l10n)), "{kind:?}");
        }
    }

    #[test]
    fn a_placed_part_has_the_rows_of_its_cfg_and_of_the_player() {
        let part = |kind, tier, owner_id, hp| ReplicatedStructure {
            id: 1,
            owner_id,
            kind,
            tier,
            pos: Vec3::ZERO,
            yaw_deg: 0,
            hp,
            max_hp: 100,
            is_open: false,
        };
        let mut client = NetClientState::default();
        client.local_player_id = Some(3);
        let ops = |upgrade, rotate, repair, demolish| PartOps { upgrade, relocate: false, rotate, repair, demolish };
        let device = |upgrade, rotate| PartOps { upgrade, relocate: true, rotate, repair: false, demolish: true };
        for (piece, want) in [
            (part(BuildPieceKind::Wall, 1, 3, 100), ops(true, true, false, true)),
            (part(BuildPieceKind::Wall, 5, 3, 40), ops(false, true, true, true)),
            // No Rotate button in cfg for a ramp; a sloped roof may not be turned once built.
            (part(BuildPieceKind::Ramp, 1, 3, 100), ops(true, false, false, true)),
            (part(BuildPieceKind::SlopedRoof, 1, 3, 100), ops(true, false, false, true)),
            (part(BuildPieceKind::LStairs, 1, 3, 100), ops(true, false, false, true)),
            // Only devices have a Move button.
            (part(BuildPieceKind::Workbench, 1, 3, 100), device(true, true)),
            (part(BuildPieceKind::Furnace, 1, 3, 100), device(false, true)),
            (part(BuildPieceKind::Workbench, 1, 4, 100), ops(true, false, false, true)),
            // Another's part is not turned.
            (part(BuildPieceKind::Wall, 1, 4, 99), ops(true, false, true, true)),
        ] {
            assert_eq!(part_ops(&piece, &client), want, "{:?} lv{} of {}", piece.kind, piece.tier, piece.owner_id);
        }

        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let wall = part(BuildPieceKind::Wall, 1, 3, 50);
        for op in [BuilderOpKind::Upgrade, BuilderOpKind::Repair] {
            let line = part_shortage(op, &wall, &BTreeMap::new(), &configs, &l10n).expect("an empty bag is short");
            assert!(line.starts_with("缺少材料："), "{line}");
        }
        let full = BTreeMap::from([(50001, 9999), (50006, 9999)]);
        assert_eq!(part_shortage(BuilderOpKind::Upgrade, &wall, &full, &configs, &l10n), None);
        assert_eq!(part_shortage(BuilderOpKind::Demolish, &wall, &BTreeMap::new(), &configs, &l10n), None);
    }

    #[test]
    fn an_upgrade_offer_names_the_price_of_the_next_level() {
        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let name = |id| item_name(id, &configs, &l10n);
        for (kind, tier, level, num, item_id) in [
            (BuildPieceKind::Workbench, 1, 2, 300, 50030),
            (BuildPieceKind::Workbench, 2, 3, 1000, 50030),
            (BuildPieceKind::Wall, 1, 2, 300, 50006),
        ] {
            let expected = format!("Upgrade to Lv.{level} (-{num} {})", name(item_id));
            assert_eq!(upgrade_offer(kind, tier, &configs, &l10n), Some(expected), "{kind:?} lv{tier}");
        }
        assert!(!name(50030).starts_with("Item #"), "{}", name(50030));
        assert_eq!(upgrade_offer(BuildPieceKind::Workbench, 3, &configs, &l10n), None);
    }

    #[test]
    fn socket_snapping_places_wall_on_foundation_and_rejects_duplicate_overlap() {
        let terrain = TerrainColliderGrid::default();
        let foundation = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            kind: BuildPieceKind::Foundation,
            tier: 1,
            pos: Vec3::new(0.0, SEA_LEVEL_Y + 2.0, 0.0),
            yaw_deg: 0,
            hp: 250,
            max_hp: 250,
            is_open: false,
        };
        let wall_hit = WorldRayHit {
            dist: 4.0,
            point: Vec3::new(2.0, SEA_LEVEL_Y + 4.0, 0.0),
            normal: Vec3::Y,
            target: WorldHitTarget::Structure(1),
        };
        let eval_ok = evaluate_build_placement(
            &terrain,
            std::slice::from_ref(&foundation),
            Vec3::new(0.0, SEA_LEVEL_Y + 4.0, 3.0),
            &wall_hit,
            BuildPieceKind::Wall,
            0,
            false,
            &stock(100),
        );
        assert!(eval_ok.valid, "wall should snap to foundation edge: {}", eval_ok.reason);

        // Duplicate identical piece at the snapped coordinate must be rejected.
        let existing_wall = ReplicatedStructure {
            id: 2,
            owner_id: 1,
            kind: BuildPieceKind::Wall,
            tier: 1,
            pos: eval_ok.pos,
            yaw_deg: eval_ok.yaw_deg,
            hp: 250,
            max_hp: 250,
            is_open: false,
        };
        let eval_dup = evaluate_build_placement(
            &terrain,
            &[foundation, existing_wall],
            Vec3::new(0.0, SEA_LEVEL_Y + 4.0, 3.0),
            &wall_hit,
            BuildPieceKind::Wall,
            0,
            false,
            &stock(100),
        );
        assert!(!eval_dup.valid, "duplicate socket placement must fail");

        // A door without a doorframe fails in either mode, as the server refuses it.
        let terrain_hit = WorldRayHit {
            dist: 4.0,
            point: Vec3::new(6.0, SEA_LEVEL_Y + 4.0, 0.0),
            normal: Vec3::Y,
            target: WorldHitTarget::Terrain,
        };
        let unsupported = evaluate_build_placement(
            &terrain,
            &[],
            Vec3::new(4.0, SEA_LEVEL_Y + 4.0, 2.0),
            &terrain_hit,
            BuildPieceKind::Door,
            0,
            false,
            &stock(100),
        );
        assert!(!unsupported.valid);
        let free_ok = evaluate_build_placement(
            &terrain,
            &[],
            Vec3::new(4.0, SEA_LEVEL_Y + 4.0, 2.0),
            &terrain_hit,
            BuildPieceKind::Door,
            0,
            true,
            &stock(100),
        );
        assert!(!free_ok.valid);
        // A foundation goes anywhere in that mode.
        let free_foundation = evaluate_build_placement(
            &terrain,
            &[],
            Vec3::new(4.0, SEA_LEVEL_Y + 4.0, 2.0),
            &terrain_hit,
            BuildPieceKind::Foundation,
            0,
            true,
            &stock(100),
        );
        assert!(free_foundation.valid && free_foundation.pos == terrain_hit.point);
    }

    /// Joined foundations make one floor and one wall: a snapped neighbour stands 4.0 m from
    /// its parent at the same height, and a wall on its edge 2.0 m from the middle, wherever
    /// the parent stands.
    #[test]
    fn snapped_parts_stand_at_the_socket_pitch() {
        let terrain = TerrainColliderGrid::load_default();
        let parent = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            ..ReplicatedStructure::shape(BuildPieceKind::Foundation, Vec3::new(10.3, 40.0, 7.7), 0)
        };
        let snapped = |kind, hit_off: Vec3| {
            let hit = WorldRayHit {
                dist: 4.0,
                point: parent.pos + hit_off,
                normal: Vec3::Y,
                target: WorldHitTarget::Terrain,
            };
            let stock = PlacementStock { item_name: "Wood".to_owned(), need: 0, have: 0, short: String::new() };
            let eval = evaluate_build_placement(&terrain, std::slice::from_ref(&parent), parent.pos, &hit, kind, 0, false, &stock);
            assert!(eval.valid && eval.snapped_to_socket, "{kind:?}: {}", eval.reason);
            eval.pos - parent.pos
        };
        assert!(snapped(BuildPieceKind::Foundation, Vec3::new(3.5, 1.0, 0.0)).abs_diff_eq(Vec3::new(4.0, 0.0, 0.0), 1e-4));
        assert!(snapped(BuildPieceKind::Wall, Vec3::new(0.0, 2.0, 1.8)).abs_diff_eq(Vec3::new(0.0, 2.0, 2.0), 1e-4));
    }

    /// The steps snap to the edge of a foundation at its height, turned outward, and stand
    /// nowhere without one.
    #[test]
    fn steps_snap_to_a_foundation_edge() {
        let terrain = TerrainColliderGrid::load_default();
        let parent = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            ..ReplicatedStructure::shape(BuildPieceKind::Foundation, Vec3::new(10.3, 40.0, 7.7), 0)
        };
        let stock = PlacementStock { item_name: "Wood".to_owned(), need: 0, have: 0, short: String::new() };
        let place = |structures: &[ReplicatedStructure], hit_off: Vec3| {
            let hit = WorldRayHit {
                dist: 4.0,
                point: parent.pos + hit_off,
                normal: Vec3::Y,
                target: WorldHitTarget::Terrain,
            };
            evaluate_build_placement(&terrain, structures, parent.pos, &hit, BuildPieceKind::Ramp, 0, false, &stock)
        };
        for (aim, out, yaw) in [(Vec3::X, Vec3::X, 90), (Vec3::NEG_X, Vec3::NEG_X, 270), (Vec3::Z, Vec3::Z, 0), (Vec3::NEG_Z, Vec3::NEG_Z, 180)] {
            let eval = place(std::slice::from_ref(&parent), aim * 4.0 + Vec3::Y);
            assert!(eval.valid, "{aim}: {}", eval.reason);
            assert!((eval.pos - parent.pos).abs_diff_eq(out * 4.55, 1e-3), "{aim}: {}", eval.pos - parent.pos);
            assert_eq!(eval.yaw_deg, yaw);
        }
        assert!(!place(&[], Vec3::X * 4.0).valid);
    }

    #[test]
    fn the_preview_refuses_what_the_builder_cannot_see() {
        let terrain = TerrainColliderGrid::default();
        let stock = PlacementStock::free();
        let feet = Vec3::Y * 40.0;
        let wall = ReplicatedStructure::shape(BuildPieceKind::Wall, feet + Vec3::Z * 3.0, 0);
        let spot = feet + Vec3::Z * 6.0;
        let hit = WorldRayHit { dist: 6.0, point: spot, normal: Vec3::Y, target: WorldHitTarget::Terrain };
        let eval = |parts: &[ReplicatedStructure]| {
            evaluate_build_placement(&terrain, parts, feet, &hit, BuildPieceKind::Furnace, 0, true, &stock)
        };
        assert!(eval(&[]).valid);
        let mut screen = wall;
        screen.id = 1;
        assert!(!eval(std::slice::from_ref(&screen)).valid);
    }

    /// A ceiling or wall aimed past every socket is refused: before, it went to the grid cell
    /// under the aim, inside a foundation. No foundation goes partly into another.
    #[test]
    fn parts_never_go_into_one_another() {
        let terrain = TerrainColliderGrid::load_default();
        let at = |id, kind, pos| ReplicatedStructure { id, owner_id: 1, ..ReplicatedStructure::shape(kind, pos, 0) };
        let ground = at(1, BuildPieceKind::Foundation, Vec3::new(10.3, 40.0, 7.7));
        // A wall gives the support that was enough for a ceiling before.
        let parts = [ground.clone(), at(2, BuildPieceKind::Wall, ground.pos + Vec3::new(0.0, 2.0, 2.0))];
        let stock = PlacementStock { item_name: "Wood".to_owned(), need: 0, have: 0, short: String::new() };
        let hit = WorldRayHit {
            dist: 4.0,
            point: ground.pos + Vec3::new(9.0, 1.0, 0.0),
            normal: Vec3::Y,
            target: WorldHitTarget::Terrain,
        };
        for kind in [BuildPieceKind::Roof, BuildPieceKind::Wall] {
            let eval = evaluate_build_placement(&terrain, &parts, ground.pos, &hit, kind, 0, false, &stock);
            assert!(!eval.valid && !eval.snapped_to_socket, "{kind:?}: {}", eval.reason);
        }
        assert!(at(3, BuildPieceKind::Foundation, ground.pos + Vec3::X * 2.5).overlaps(&ground));
        assert!(!at(3, BuildPieceKind::Foundation, ground.pos + Vec3::X * 4.0).overlaps(&ground));
    }

    /// The ceiling goes to the side of the wall's top that is aimed at.
    #[test]
    fn a_wall_holds_the_ceiling_on_the_side_aimed_at() {
        let terrain = TerrainColliderGrid::load_default();
        let wall = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            ..ReplicatedStructure::shape(BuildPieceKind::Wall, Vec3::new(10.3, 40.0, 7.7), 0)
        };
        let stock = PlacementStock { item_name: "Wood".to_owned(), need: 0, have: 0, short: String::new() };
        for side in [1.0, -1.0] {
            let hit = WorldRayHit {
                dist: 4.0,
                point: wall.pos + Vec3::new(0.0, 3.8, side * 0.24),
                normal: Vec3::Z * side,
                target: WorldHitTarget::Structure(1),
            };
            let eval = evaluate_build_placement(&terrain, std::slice::from_ref(&wall), wall.pos, &hit, BuildPieceKind::Roof, 0, false, &stock);
            assert!(eval.valid, "{}", eval.reason);
            assert!((eval.pos - wall.pos).abs_diff_eq(Vec3::new(0.0, 4.0, side * 2.0), 1e-4), "{}", eval.pos - wall.pos);
        }
    }

    #[test]
    fn aim_detection_selects_closest_placed_structure_for_operations() {
        let survival = SurvivalSessionState {
            aimed_structure_id: Some(7),
            build_turns: 2,
            active_slot: 0,
            ..default()
        };
        let mut app = App::new();
        let mut client = NetClientState::default();
        client.local_player_id = Some(1);
        client.structures.insert(
            7,
            ReplicatedStructure {
                id: 7,
                owner_id: 1,
                kind: BuildPieceKind::Foundation,
                tier: 1,
                pos: Vec3::new(0.0, SEA_LEVEL_Y + 2.0, 5.0),
                yaw_deg: 0,
                hp: 250,
                max_hp: 250,
                is_open: false,
            },
        );
        app.insert_resource(GameConfigs::default())
            .insert_resource(survival)
            .insert_resource(client)
            .init_resource::<BuildPartCatalog>()
            .init_resource::<BuilderManagerState>()
            .add_systems(Update, sync_builder_manager_state);
        app.update();

        let b = app.world().resource::<BuilderManagerState>();
        assert_eq!(b.mode, BuilderMode::Operate);
        assert_eq!(b.aimed_structure_id, Some(7));
        assert_eq!(b.turns, 2);

        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .enter_build_mode(BuildPieceKind::Foundation);
        app.update();
        let b2 = app.world().resource::<BuilderManagerState>();
        assert_eq!(b2.mode, BuilderMode::Placement);
        assert_eq!(b2.selected_piece, BuildPieceKind::Foundation);
    }

    #[test]
    fn sockets_detect_overlap_and_bfs_stability_behave_as_expected() {
        let foundation = ReplicatedStructure {
            id: 1,
            owner_id: 1,
            kind: BuildPieceKind::Foundation,
            tier: 1,
            pos: Vec3::ZERO,
            yaw_deg: 0,
            hp: 250,
            max_hp: 250,
            is_open: false,
        };
        let sockets = BuildManager::sockets_for_structure(&foundation);
        assert_eq!(sockets.len(), 5);
        assert_eq!(
            sockets
                .iter()
                .filter(|s| s.socket_type == SocketType::Socket)
                .count(),
            4
        );

        let doorframe = ReplicatedStructure {
            id: 2,
            kind: BuildPieceKind::DoorFrame,
            pos: Vec3::new(0.0, 0.5, 2.0),
            ..foundation.clone()
        };
        let df_sockets = BuildManager::sockets_for_structure(&doorframe);
        assert_eq!(df_sockets.len(), 2);
        assert!(
            df_sockets
                .iter()
                .any(|s| s.socket_type == SocketType::Attachment)
        );

        let supported_wall = ReplicatedStructure {
            id: 3,
            kind: BuildPieceKind::Wall,
            pos: Vec3::new(0.0, 0.5, -2.0),
            ..foundation.clone()
        };
        let floating_roof = ReplicatedStructure {
            id: 4,
            kind: BuildPieceKind::Roof,
            pos: Vec3::new(40.0, 12.0, 40.0),
            ..foundation.clone()
        };

        let mut mgr = BuildManager::default();
        let unsupported = mgr.recompute_stability(
            &[foundation, supported_wall, floating_roof],
            &HashMap::new(),
        );
        assert_eq!(unsupported, vec![4]);
        assert!((mgr.part_dic[&1].stability - 1.0).abs() < 1e-4);
        assert_eq!(mgr.part_dic[&3].parent_id, Some(1));
        assert!(mgr.part_dic[&3].stability > 0.5);
        assert_eq!(mgr.part_dic[&4].stability, 0.0);
    }

    /// The search goes by cells of 5.5 m: support passes their borders, also below zero.
    #[test]
    fn support_passes_the_borders_of_the_search_cells() {
        let mut mgr = BuildManager::default();
        let piece = |id, kind, x: f32, z: f32| ReplicatedStructure {
            id,
            owner_id: 1,
            kind,
            tier: 1,
            pos: Vec3::new(x, -0.1, z),
            yaw_deg: 0,
            hp: 100,
            max_hp: 100,
            is_open: false,
        };
        let pieces = [
            piece(1, BuildPieceKind::Foundation, -0.1, 5.4),
            piece(2, BuildPieceKind::Wall, 5.3, 5.6),
            piece(3, BuildPieceKind::Wall, 10.7, 11.1),
            piece(4, BuildPieceKind::Wall, -5.55, 5.4),
            piece(5, BuildPieceKind::Wall, -11.2, 5.4),
        ];
        assert_eq!(mgr.recompute_stability(&pieces, &HashMap::new()), [3, 5]);
        // 2 and 4 stand on the foundation, 3 is 7.7 m from 2 and 5 is 5.65 m from 4.
        let parents: Vec<_> = [2, 3, 4, 5].map(|id| mgr.part_dic[&id].parent_id).to_vec();
        assert_eq!(parents, [Some(1), None, Some(1), None]);
    }

    #[test]
    fn magnetic_socket_snap_supports_all_new_build_pieces() {
        let terrain = TerrainColliderGrid::load_default();
        let found = ReplicatedStructure {
            id: 10,
            owner_id: 1,
            kind: BuildPieceKind::Foundation,
            tier: 1,
            pos: Vec3::new(0.0, 15.0, 0.0),
            yaw_deg: 0,
            hp: 250,
            max_hp: 250,
            is_open: false,
        };
        let wall_hit = WorldRayHit {
            dist: 3.0,
            point: Vec3::new(0.0, 17.0, 2.05),
            normal: Vec3::Y,
            target: WorldHitTarget::Structure(10),
        };
        for wall_kind in [
            BuildPieceKind::WindowWall,
            BuildPieceKind::HalfWall,
            BuildPieceKind::Fence,
        ] {
            let eval = evaluate_build_placement(
                &terrain,
                std::slice::from_ref(&found),
                Vec3::new(0.0, 17.0, 0.0),
                &wall_hit,
                wall_kind,
                0,
                false,
                &stock(200),
            );
            assert!(eval.valid, "{wall_kind:?} should snap validly to foundation edge");
            assert!(eval.snapped_to_socket);
            assert!((eval.pos.y - 17.0).abs() < 0.05);
        }

        let df = ReplicatedStructure {
            id: 11,
            kind: BuildPieceKind::DoorFrame,
            pos: Vec3::new(0.0, 17.0, 2.0),
            ..found.clone()
        };
        let door_hit = WorldRayHit {
            dist: 2.0,
            point: Vec3::new(0.0, 17.5, 2.0),
            normal: Vec3::Z,
            target: WorldHitTarget::Structure(11),
        };
        let d_eval = evaluate_build_placement(
            &terrain,
            &[found.clone(), df.clone()],
            Vec3::new(0.0, 17.0, 0.0),
            &door_hit,
            BuildPieceKind::DoubleDoor,
            180,
            false,
            &stock(200),
        );
        assert!(d_eval.valid && d_eval.snapped_to_socket);
        assert_eq!(d_eval.yaw_deg, 0);

        let roof_hit = WorldRayHit {
            dist: 3.0,
            point: Vec3::new(0.0, 21.0, 0.2),
            normal: Vec3::Y,
            target: WorldHitTarget::Structure(11),
        };
        let r_eval = evaluate_build_placement(
            &terrain,
            &[found.clone(), df],
            Vec3::new(0.0, 17.0, 0.0),
            &roof_hit,
            BuildPieceKind::SlopedRoof,
            0,
            false,
            &stock(200),
        );
        assert!(r_eval.valid && r_eval.snapped_to_socket);

        let adj_eval = evaluate_build_placement(
            &terrain,
            std::slice::from_ref(&found),
            Vec3::new(0.0, 17.0, 0.0),
            &WorldRayHit {
                dist: 3.0,
                point: Vec3::new(2.2, 16.9, 0.0),
                normal: Vec3::Y,
                target: WorldHitTarget::Structure(10),
            },
            BuildPieceKind::TriangleFoundation,
            0,
            false,
            &stock(200),
        );
        assert!(adj_eval.valid && adj_eval.snapped_to_socket);

        let tc_eval = evaluate_build_placement(
            &terrain,
            std::slice::from_ref(&found),
            Vec3::new(0.0, 17.0, 2.5),
            &WorldRayHit {
                dist: 2.0,
                point: Vec3::new(0.5, 17.0, 0.5),
                normal: Vec3::Y,
                target: WorldHitTarget::Structure(10),
            },
            BuildPieceKind::TerritoryCabinet,
            0,
            false,
            &stock(200),
        );
        assert!(tc_eval.valid);
    }
}
