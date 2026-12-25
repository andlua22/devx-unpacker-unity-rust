//! Placement tables of the game's `sceneinfo/*.oc` files, written as `mapN_objects.bin`
//! (`BZSO` v1, read by `bevy_zero_game/src/scene_objects.rs`).
//!
//! A port of `bevy_zero_game/tools/import_sceneinfo_world.py` (maps 1, 3, 5 and 6) and of the
//! placements of `import_heightfield_maps.py` (maps 2 and 4). The record layouts, the rules and
//! the name lists are theirs, and the output is byte for byte theirs. What the skipped bytes of
//! a record mean is unknown.
//!
//! The `.oc` files are downloaded data: every count is checked against the bytes that are left,
//! and files are read up to a size limit.

use crate::cdn_download::md5_hex;
use devx_unity_schema::Loss;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
mod tests;

/// The maps this module knows how to assemble.
pub const MAPS: [i32; 6] = [1, 2, 3, 4, 5, 6];

/// The largest real table is under 2 MiB.
const MAX_FILE: u64 = 64 << 20;
/// Limit for all tables of one run. The real ones add up to under 100 MiB.
const MAX_TOTAL: u64 = 512 << 20;
/// Real positions stay within a few kilometres of the origin.
const MAX_COORDINATE: f32 = 1e8;
/// Every record that refers to a name copies or hashes all of it. The longest real one is 45 bytes.
const MAX_NAME: usize = 256;

const SKIPPED_PREFIXES: [&str; 2] = ["plant_guanmu_", "plant_shuicao_"];
/// Stand-ins chosen by name for three prefabs that have no `sceneprefab` bundle.
const ALIASES: [(&str, &str); 3] = [
    ("component_huojia_01", "project_huojia_01"),
    ("component_lajitong_01", "project_lajitong_01"),
    (
        "component_anxiaomiaoshoubancheng_01",
        "project_tiehuojia_01",
    ),
];
const SOLID_WALL: u8 = 1;
const WALKABLE_DECK: u8 = 2;
const DECK_WORDS: [&str; 15] = [
    "matou",
    "paodao",
    "dimian",
    "qiao",
    "pingtai",
    "antai",
    "louti",
    "xiepo",
    "taijie",
    "diji",
    "banfang",
    "jizhuangxiang",
    "container",
    "huochexiang",
    "tingjiping",
];
const NON_SOLID_WORDS: [&str; 20] = [
    "tree_",
    "plant_",
    "grass_",
    "dibiaoxian",
    "lajitong",
    "lajidui",
    "jiushengquan",
    "ludeng",
    "luodideng",
    "deng_",
    "xinxiping",
    "yindaopai",
    "lupai",
    "biaozhipai",
    "guanggaopai",
    "qizi",
    "zhangpeng_biao",
    "chuanglian",
    "boli",
    "tiesiwang",
];
/// Tree species name in `TreeCfg` to the prefab that stands for it.
const TREE_MODELS: [(&str, &str); 10] = [
    ("榆树", "tree_tongyongshu_01"),
    ("白桦树", "tree_baihuashu_01"),
    ("高杉树", "tree_gaoshanshu_01"),
    ("松树", "tree_songshu_01"),
    ("枯树", "tree_kushu_01"),
    ("铁树", "tree_redaishu_01"),
    ("棕榈树", "tree_zonglvshu_01"),
    ("竹子", "tree_zhuzi_01"),
    ("白杨树", "tree_tongyongshu_02"),
    ("仙人掌", "plant_xianrenzhang_01"),
];

/// A map whose chunks are listed by a `scenecell` table, or named here.
struct ChunkMap {
    cells: Option<&'static str>,
    fixed: &'static [&'static str],
    /// Listed chunks that the Python importer leaves out.
    excluded: &'static [&'static str],
}

/// A heightfield map: one table of buildings and one of trees, each pinned to one CDN revision.
struct Heightfield<'a> {
    trees: (&'a str, &'a str),
    buildings: (&'a str, &'a str),
    /// The older table of map 2 has no list of stealth grass.
    stealth_list: bool,
}

const MAP2: Heightfield<'static> = Heightfield {
    trees: ("trees_map2", "1419c972c4f6d3282def5d5e7e39b649"),
    buildings: ("i-081matou", "b33a756dc1ec498308f18badeda11da7"),
    stealth_list: false,
};
const MAP4: Heightfield<'static> = Heightfield {
    trees: ("trees_mobamap", "79865dc5d0b7af03b72cd80f72cc6e84"),
    buildings: ("m-016matou", "223a65991cd8a2b632a904a652191c63"),
    stealth_list: true,
};

fn chunk_map(map_id: i32) -> Option<ChunkMap> {
    let (cells, fixed, excluded): (_, &[&str], &[&str]) = match map_id {
        // `z-01` is the personal island, which is map 6.
        1 => (Some("scenecell"), &[], &["z-01"]),
        3 => (Some("scenecell_jidi"), &[], &["e-7_01"]),
        5 => (Some("scenecell_map5"), &[], &[]),
        6 => (None, &["z-01"], &[]),
        _ => return None,
    };
    Some(ChunkMap {
        cells,
        fixed,
        excluded,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum SceneinfoError {
    #[error("{} sceneinfo table(s) missing from the input directories:\n  {}", .0.len(), .0.join("\n  "))]
    Missing(Vec<String>),
    #[error("{path}: {reason}")]
    Invalid { path: String, reason: String },
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

type Result<T> = std::result::Result<T, SceneinfoError>;

fn invalid(path: &Path, reason: impl Into<String>) -> SceneinfoError {
    SceneinfoError::Invalid {
        path: path.display().to_string(),
        reason: reason.into(),
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> SceneinfoError {
    let path = path.display().to_string();
    move |source| SceneinfoError::Io { path, source }
}

#[derive(Debug, Clone)]
pub struct SceneinfoOptions {
    /// Directories that hold `*.oc` files.
    pub inputs: Vec<PathBuf>,
    /// Directory with `scenecell*.json` (or the APK's `.obj`) and, for maps 2 and 4,
    /// `cfg.TreeCfg.json`.
    pub config: PathBuf,
    /// `prefab_bounds.json`: local bounding box of every exported prefab.
    pub bounds: PathBuf,
    pub out_dir: PathBuf,
    pub maps: Vec<i32>,
}

#[derive(Debug, Clone)]
pub struct MapReport {
    pub map_id: i32,
    pub tables: usize,
    /// Placements read from the tables, without small shrubs.
    pub placements: usize,
    /// Placements written.
    pub instances: usize,
    pub prefabs: usize,
    pub tiers: [usize; 4],
    pub solid_walls: usize,
    pub walkable_decks: usize,
    pub losses: Vec<Loss>,
}

/// Where a placement sits in its table. It steers the streaming tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Tree,
    Thing,
    Big,
    Shell,
    Frame,
    Furniture,
}

/// One placement in Unity's left-handed coordinates, angles in degrees.
#[derive(Debug, Clone)]
struct Placement {
    role: Role,
    stem: Arc<str>,
    pos: [f32; 3],
    scale: [f32; 3],
    angles: [f32; 3],
}

/// What was read, and what was left out on the way.
#[derive(Debug, Default)]
struct Decoded {
    placements: Vec<Placement>,
    tables: usize,
    notes: Notes,
}

/// Counted losses: (table or map, reason) to the number of placements.
#[derive(Debug, Default)]
struct Notes(BTreeMap<(String, String), usize>);

impl Notes {
    fn add(&mut self, source: &str, reason: impl Into<String>, count: usize) {
        if count > 0 {
            *self
                .0
                .entry((source.to_owned(), reason.into()))
                .or_default() += count;
        }
    }

    fn into_losses(self) -> Vec<Loss> {
        self.0
            .into_iter()
            .map(|((source_file, reason), count)| Loss {
                source_file,
                path_id: 0,
                class: "SceneInfo".to_owned(),
                stage: "sceneinfo".to_owned(),
                reason: format!("{reason} ({count})"),
            })
            .collect()
    }
}

struct Reader<'a> {
    data: &'a [u8],
}

type Parsed<T> = std::result::Result<T, String>;

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Parsed<&'a [u8]> {
        let (head, tail) = self
            .data
            .split_at_checked(len)
            .ok_or_else(|| format!("truncated: {len} byte(s) wanted, {} left", self.data.len()))?;
        self.data = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Parsed<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    /// A list length. `min_size` is the smallest size of one element, so that a length that the
    /// file cannot hold is refused before anything is done with it.
    fn count(&mut self, min_size: usize) -> Parsed<usize> {
        let raw = i32::from_le_bytes(self.array()?);
        usize::try_from(raw)
            .ok()
            .filter(|&n| n <= self.data.len() / min_size)
            .ok_or_else(|| {
                format!(
                    "list length {raw} does not fit in {} byte(s)",
                    self.data.len()
                )
            })
    }

    fn name(&mut self) -> Parsed<Arc<str>> {
        let len = self.count(1)?;
        if len > MAX_NAME {
            return Err(format!("a name of {len} bytes is over {MAX_NAME}"));
        }
        let text = std::str::from_utf8(self.take(len)?).map_err(|_| "a name is not UTF-8")?;
        Ok(text.trim().to_lowercase().into())
    }

    fn names(&mut self) -> Parsed<Vec<Arc<str>>> {
        (0..self.count(4)?).map(|_| self.name()).collect()
    }

    fn floats(&mut self) -> Parsed<[f32; 3]> {
        let mut out = [0.0; 3];
        for value in &mut out {
            *value = f32::from_le_bytes(self.array()?);
            if !value.is_finite() || value.abs() > MAX_COORDINATE {
                return Err(format!("placement value {value} is out of range"));
            }
        }
        Ok(out)
    }

    /// Position, scale, angles and prefab index, then `extra` bytes of unknown meaning.
    fn placement(
        &mut self,
        role: Role,
        names: &[Arc<str>],
        extra: usize,
        table: &str,
        out: &mut Decoded,
    ) -> Parsed<()> {
        let pos = self.floats()?;
        let scale = self.floats()?;
        let mut angles = self.floats()?;
        let index = i16::from_le_bytes(self.array()?);
        self.take(extra)?;
        let Some(stem) = usize::try_from(index).ok().and_then(|i| names.get(i)) else {
            out.notes.add(
                table,
                format!("decode: prefab index {index} is not in the name list"),
                1,
            );
            return Ok(());
        };
        if stem.is_empty() {
            out.notes.add(table, "decode: empty prefab name", 1);
        } else if SKIPPED_PREFIXES.iter().any(|p| stem.starts_with(p)) {
            out.notes
                .add(table, format!("filter: small shrub `{stem}`"), 1);
        } else {
            // The game keeps trees upright (`TreeObject.CopyByInstance`, per the Python importer).
            if role == Role::Tree {
                let tilted = angles[0] != 0.0 || angles[2] != 0.0;
                let reason = "filter: tree pitch and roll set to 0";
                out.notes.add(table, reason, usize::from(tilted));
                angles = [0.0, angles[1], 0.0];
            }
            out.placements.push(Placement {
                role,
                stem: stem.clone(),
                pos,
                scale,
                angles,
            });
        }
        Ok(())
    }
}

/// One `gs.battle.scmsg.SceneInfo` chunk. The first byte is skipped, its meaning is unknown.
fn parse_table(data: &[u8], stealth_list: bool, table: &str, out: &mut Decoded) -> Parsed<()> {
    let mut r = Reader { data };
    r.take(1)?;
    let prefabs = r.names()?;
    let (mut grass, mut stealth) = (0, 0);
    let cell_size = if stealth_list { 28 } else { 24 };
    for _ in 0..r.count(cell_size)? {
        r.take(8)?; // terrain x, y
        let names = r.names()?;
        let count = r.count(40)?;
        r.take(count * 40)?;
        grass += count;
        for _ in 0..r.count(43)? {
            r.placement(Role::Tree, &names, 5, table, out)?;
        }
        if stealth_list {
            let count = r.count(42)?;
            r.take(count * 42)?;
            stealth += count;
        }
        for _ in 0..r.count(38)? {
            r.placement(Role::Thing, &names, 0, table, out)?;
        }
    }
    for _ in 0..r.count(38)? {
        r.placement(Role::Big, &prefabs, 0, table, out)?;
    }
    for _ in 0..r.count(72)? {
        r.take(60)?; // occlusion group header
        for role in [Role::Shell, Role::Frame, Role::Furniture] {
            for _ in 0..r.count(63)? {
                r.placement(role, &prefabs, 1 + 16 + 4, table, out)?;
                let count = r.count(2)?;
                r.take(count * 2)?;
            }
        }
    }
    if !r.data.is_empty() {
        return Err(format!("{} byte(s) after the last list", r.data.len()));
    }
    out.tables += 1;
    out.notes
        .add(table, "filter: grass instances are not written", grass);
    out.notes.add(
        table,
        "filter: stealth grass instances are not written",
        stealth,
    );
    Ok(())
}

/// The trees of a heightfield map: a count, then east, height, north, species and instance.
fn parse_trees(
    data: &[u8],
    species: &BTreeMap<i64, &'static str>,
    table: &str,
    out: &mut Decoded,
) -> Parsed<()> {
    const RECORD: usize = 17;
    let mut r = Reader { data };
    let count = u32::from_le_bytes(r.array()?) as usize;
    if count.checked_mul(RECORD) != Some(r.data.len()) {
        return Err(format!(
            "{count} tree record(s) do not take {} byte(s)",
            r.data.len()
        ));
    }
    let stems: BTreeMap<&str, Arc<str>> = TREE_MODELS
        .iter()
        .map(|&(_, stem)| (stem, stem.into()))
        .collect();
    let mut written = 0;
    for _ in 0..count {
        let pos = r.floats()?;
        let [id] = r.array()?;
        let instance = u32::from_le_bytes(r.array()?);
        let Some(stem) = species.get(&i64::from(id)).and_then(|s| stems.get(s)) else {
            out.notes
                .add(table, format!("decode: no model for tree species {id}"), 1);
            continue;
        };
        written += 1;
        out.placements.push(Placement {
            role: Role::Tree,
            stem: stem.clone(),
            pos,
            scale: [1.0; 3],
            angles: [0.0, (instance % 360) as f32, 0.0],
        });
    }
    out.tables += 1;
    out.notes.add(
        table,
        "decode: tree model guessed from the species name, yaw from the instance number, scale 1",
        written,
    );
    Ok(())
}

/// Unity Euler angles (Z, then X, then Y) as a quaternion with X mirrored.
fn rotation(angles: [f32; 3]) -> [f64; 4] {
    let [(sx, cx), (sy, cy), (sz, cz)] = angles.map(|a| {
        let half = f64::from(a).to_radians() * 0.5;
        (half.sin(), half.cos())
    });
    let (qx1, qy1, qz1, qw1) = (cy * sx, sy * cx, -sy * sx, cy * cx);
    let qx = qx1 * cz + qy1 * sz;
    let qy = -qx1 * sz + qy1 * cz;
    let qz = qw1 * sz + qz1 * cz;
    let qw = qw1 * cz - qz1 * sz;
    let n = (qx * qx + qy * qy + qz * qz + qw * qw).sqrt();
    if n < 1e-8 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [qx / n, -qy / n, -qz / n, qw / n]
}

fn rotate([x, y, z, w]: [f64; 4], [vx, vy, vz]: [f64; 3]) -> [f64; 3] {
    let tx = 2.0 * (y * vz - z * vy);
    let ty = 2.0 * (z * vx - x * vz);
    let tz = 2.0 * (x * vy - y * vx);
    [
        vx + w * tx + (y * tz - z * ty),
        vy + w * ty + (z * tx - x * tz),
        vz + w * tz + (x * ty - y * tx),
    ]
}

/// Size of the world-space box around a placed local box.
fn world_size(local: &[f64; 6], pos: [f64; 3], quat: [f64; 4], scale: [f64; 3]) -> [f64; 3] {
    let (mut min, mut max) = ([1e9; 3], [-1e9; 3]);
    for corner in 0..8 {
        // X is the outer loop and Z the inner one.
        let pick = |axis: usize| {
            let side = (corner >> (2 - axis)) & 1;
            local[side * 3 + axis] * scale[axis]
        };
        let turned = rotate(quat, [pick(0), pick(1), pick(2)]);
        for axis in 0..3 {
            let world = pos[axis] + turned[axis];
            if world < min[axis] {
                min[axis] = world;
            }
            if world > max[axis] {
                max[axis] = world;
            }
        }
    }
    [max[0] - min[0], max[1] - min[1], max[2] - min[2]]
}

/// Streaming tier and collision flags. Both are guesses from the name and size of the prefab:
/// the tables do not hold them.
fn classify(role: Role, stem: &str, [sx, sy, sz]: [f64; 3]) -> (u8, u8) {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| stem.starts_with(p));
    let horizontal = sx.max(sz);
    let longest = sx.max(sy).max(sz);
    let tree = role == Role::Tree || starts(&["tree_", "plant_xianrenzhang_"]);
    let building = starts(&[
        "building", "buliding", "buding", "buiding", "yingdi", "jichang", "rongdong",
    ]);
    let rock = starts(&["rock_", "stone_", "sg_", "green rock"]);
    let tier = if tree {
        2
    } else {
        match role {
            Role::Big | Role::Shell | Role::Frame => u8::from(!(longest >= 4.0 || building)),
            Role::Furniture => {
                if longest >= 4.5 {
                    1
                } else {
                    3
                }
            }
            Role::Thing | Role::Tree => {
                if (building && longest >= 5.5) || longest >= 14.0 {
                    0
                } else if longest >= 1.75 || building || rock {
                    1
                } else {
                    3
                }
            }
        }
    };
    let mut flags = 0;
    if !tree && !NON_SOLID_WORDS.iter().any(|w| stem.contains(w)) {
        if DECK_WORDS.iter().any(|w| stem.contains(w)) && horizontal >= 2.2 {
            flags |= WALKABLE_DECK;
            if sy >= 1.1 {
                flags |= SOLID_WALL;
            }
        } else if building && horizontal >= 2.2 && sy >= 1.2 {
            flags |= SOLID_WALL;
            if sy <= 8.5 || horizontal >= 6.0 {
                flags |= WALKABLE_DECK;
            }
        } else if rock && horizontal >= 2.0 && sy >= 1.1 {
            flags |= SOLID_WALL;
            if sy <= 6.0 && horizontal >= 2.8 {
                flags |= WALKABLE_DECK;
            }
        } else if starts(&["project_", "poject_", "gaosuluzhang"]) && horizontal >= 1.8 && sy >= 1.0
        {
            flags |= SOLID_WALL;
            if sy <= 4.2 && sx.min(sz) >= 1.4 {
                flags |= WALKABLE_DECK;
            }
        }
    }
    (tier, flags)
}

type Bounds = HashMap<String, [f64; 6]>;

/// The `BZSO` v1 file of one map, little-endian:
/// `"BZSO"`, `u32` version, `i32` map, `u32` prefab count, `u32` instance count;
/// per prefab `u16` length, name and six `f32` of local bounds;
/// per instance position, rotation and scale (ten `f32`), `u16` prefab, `u8` tier, `u8` flags.
fn compile(map_id: i32, decoded: Decoded, bounds: &Bounds) -> Parsed<(Vec<u8>, MapReport)> {
    let Decoded {
        placements,
        tables,
        mut notes,
    } = decoded;
    let source = format!("map{map_id}");
    let mut seen = HashSet::new();
    let mut trees_per_cell: HashMap<(i64, i64), usize> = HashMap::new();
    let mut index: HashMap<&str, u16> = HashMap::new();
    let mut prefabs: Vec<(&str, &[f64; 6])> = Vec::new();
    let mut body = Vec::new();
    let mut report = MapReport {
        map_id,
        tables,
        placements: placements.len(),
        instances: 0,
        prefabs: 0,
        tiers: [0; 4],
        solid_walls: 0,
        walkable_decks: 0,
        losses: Vec::new(),
    };
    for placement in &placements {
        let original: &str = &placement.stem;
        let alias = ALIASES.iter().find(|(from, _)| *from == original);
        let name = alias.map_or(original, |&(_, to)| to);
        let Some((stem, local)) = bounds.get_key_value(name) else {
            notes.add(
                &source,
                format!("decode: no local bounds for prefab `{name}`, placements not written"),
                1,
            );
            continue;
        };
        let stem: &str = stem;
        let pos = [-placement.pos[0], placement.pos[1], placement.pos[2]].map(f64::from);
        // Neighbouring chunks repeat placements: one per prefab and 5 cm.
        let near = pos.map(|v| (v * 20.0).round_ties_even() as i64);
        if !seen.insert((stem, near)) {
            notes.add(&source, "filter: same prefab within 5 cm of another", 1);
            continue;
        }
        if placement.role == Role::Tree || stem.starts_with("tree_") {
            let cell = (
                (pos[0] / 100.0).floor() as i64,
                (pos[2] / 100.0).floor() as i64,
            );
            let count = trees_per_cell.entry(cell).or_default();
            if *count >= 64 {
                notes.add(&source, "cap: more than 64 trees in a 100 m cell", 1);
                continue;
            }
            *count += 1;
        }
        let quat = rotation(placement.angles);
        let scale = placement.scale.map(f64::from);
        if scale.iter().any(|s| s.abs() < 1e-3) {
            notes.add(&source, "filter: scale below 0.001", 1);
            continue;
        }
        let size = world_size(local, pos, quat, scale);
        let (tier, flags) = classify(placement.role, stem, size);
        let prefab = match index.get(stem) {
            Some(&i) => i,
            None => {
                let i = u16::try_from(prefabs.len()).map_err(|_| "more than 65536 prefabs")?;
                index.insert(stem, i);
                prefabs.push((stem, local));
                i
            }
        };
        if let Some(&(from, to)) = alias {
            notes.add(
                &source,
                format!("decode: `{to}` placed for `{from}`, a guess by name"),
                1,
            );
        }
        report.instances += 1;
        report.tiers[usize::from(tier)] += 1;
        report.solid_walls += usize::from(flags & SOLID_WALL != 0);
        report.walkable_decks += usize::from(flags & WALKABLE_DECK != 0);
        for value in pos.into_iter().chain(quat).chain(scale) {
            body.extend_from_slice(&(value as f32).to_le_bytes());
        }
        body.extend_from_slice(&prefab.to_le_bytes());
        body.extend_from_slice(&[tier, flags]);
    }
    notes.add(
        &source,
        "decode: tier and collision flags guessed from prefab name and size",
        report.instances,
    );

    let instances = u32::try_from(report.instances).map_err(|_| "too many instances")?;
    let mut bytes = b"BZSO".to_vec();
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&map_id.to_le_bytes());
    bytes.extend_from_slice(&(prefabs.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&instances.to_le_bytes());
    for (stem, local) in &prefabs {
        let len = u16::try_from(stem.len()).map_err(|_| "a prefab name is over 65535 bytes")?;
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(stem.as_bytes());
        for &value in *local {
            bytes.extend_from_slice(&(value as f32).to_le_bytes());
        }
    }
    bytes.append(&mut body);
    report.prefabs = prefabs.len();
    report.losses = notes.into_losses();
    Ok((bytes, report))
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    // A pipe or a device could block or never end.
    if !fs::metadata(path).map_err(io_error(path))?.is_file() {
        return Err(invalid(path, "not a regular file"));
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut data))
        .map_err(io_error(path))?;
    if data.len() as u64 > limit {
        return Err(invalid(path, format!("larger than {limit} bytes")));
    }
    Ok(data)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_limited(path, MAX_FILE)?).map_err(|e| invalid(path, e.to_string()))
}

/// The `*.oc` files of the input directories, by lowercase file stem.
struct Tables {
    files: BTreeMap<String, Vec<PathBuf>>,
    read: u64,
}

impl Tables {
    fn scan(inputs: &[PathBuf]) -> Result<Self> {
        let mut files: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for dir in inputs {
            let mut paths = fs::read_dir(dir)
                .and_then(|entries| {
                    entries
                        .map(|e| e.map(|e| e.path()))
                        .collect::<std::io::Result<Vec<_>>>()
                })
                .map_err(io_error(dir))?;
            paths.sort();
            for path in paths {
                if path.extension().is_some_and(|e| e == "oc")
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    files.entry(stem.to_lowercase()).or_default().push(path);
                }
            }
        }
        Ok(Self { files, read: 0 })
    }

    /// Reads a table that `scan` found. Two files of one name have to be equal: there is no way
    /// to tell which is right.
    fn read(&mut self, name: &str) -> Result<(PathBuf, Vec<u8>)> {
        let paths = self.files.get(name).map(Vec::as_slice).unwrap_or_default();
        let Some((first, others)) = paths.split_first() else {
            return Err(SceneinfoError::Missing(vec![name.to_owned()]));
        };
        let data = read_limited(first, MAX_FILE)?;
        for other in others {
            if read_limited(other, MAX_FILE)? != data {
                return Err(invalid(
                    other,
                    format!("differs from {} of the same name", first.display()),
                ));
            }
        }
        self.read += data.len() as u64;
        if self.read > MAX_TOTAL {
            return Err(invalid(first, "the tables add up to more than 512 MiB"));
        }
        Ok((first.clone(), data))
    }
}

#[derive(Deserialize)]
struct SceneCells {
    /// `cells` in the game's copy, `sceneList` in the APK.
    #[serde(alias = "sceneList")]
    cells: Vec<SceneCell>,
}

#[derive(Deserialize)]
struct SceneCell {
    #[serde(default, rename = "smallSceneList")]
    chunks: Vec<String>,
}

/// The chunks of a map, sorted as the Python importer reads them.
fn chunk_names(
    map: &ChunkMap,
    config: &Path,
    source: &str,
    notes: &mut Notes,
) -> Result<Vec<String>> {
    let mut names: BTreeSet<String> = map.fixed.iter().map(|&s| s.to_owned()).collect();
    if let Some(stem) = map.cells {
        let mut path = config.join(format!("{stem}.json"));
        if !path.exists() {
            path = config.join(format!("{stem}.obj"));
        }
        let table: SceneCells = read_json(&path)?;
        for name in table.cells.iter().flat_map(|c| &c.chunks) {
            names.insert(name.trim().to_lowercase());
        }
        if names.is_empty() {
            return Err(invalid(&path, "lists no chunks"));
        }
    }
    for &name in map.excluded {
        if names.remove(name) {
            notes.add(
                source,
                format!("filter: listed chunk `{name}` is left out of this map"),
                1,
            );
        }
    }
    Ok(names.into_iter().collect())
}

#[derive(Deserialize)]
struct TreeCfg {
    records: Vec<TreeRow>,
}

#[derive(Deserialize)]
struct TreeRow {
    id: i64,
    name: String,
}

fn tree_species(config: &Path) -> Result<BTreeMap<i64, &'static str>> {
    let cfg: TreeCfg = read_json(&config.join("cfg.TreeCfg.json"))?;
    let mut species = BTreeMap::new();
    for row in cfg.records {
        match TREE_MODELS.iter().find(|(name, _)| *name == row.name) {
            Some(&(_, stem)) => species.insert(row.id, stem),
            None => species.remove(&row.id),
        };
    }
    Ok(species)
}

/// The tables of one map, with what has to be read from the configuration to use them.
enum Plan<'a> {
    Chunks(Vec<String>),
    Heightfield(&'a Heightfield<'a>),
}

fn pinned(tables: &mut Tables, (name, digest): (&str, &str)) -> Result<(PathBuf, Vec<u8>)> {
    let (path, data) = tables.read(name)?;
    let found = md5_hex(&data);
    if found != digest {
        return Err(invalid(
            &path,
            format!("unexpected CDN revision: MD5 {found}, expected {digest}"),
        ));
    }
    Ok((path, data))
}

fn decode_chunks(tables: &mut Tables, names: &[String], out: &mut Decoded) -> Result<()> {
    for name in names {
        let (path, data) = tables.read(name)?;
        parse_table(&data, true, name, out).map_err(|e| invalid(&path, e))?;
    }
    Ok(())
}

fn decode_heightfield(
    tables: &mut Tables,
    map: &Heightfield<'_>,
    species: &BTreeMap<i64, &'static str>,
    out: &mut Decoded,
) -> Result<()> {
    let (path, data) = pinned(tables, map.buildings)?;
    parse_table(&data, map.stealth_list, map.buildings.0, out).map_err(|e| invalid(&path, e))?;
    let (path, data) = pinned(tables, map.trees)?;
    parse_trees(&data, species, map.trees.0, out).map_err(|e| invalid(&path, e))
}

/// Writes `map{N}_objects.bin` and `map{N}_losses.json` for every map asked for.
///
/// Nothing is written unless every map decodes. All missing tables are listed at once.
pub fn decode_sceneinfo(options: &SceneinfoOptions) -> Result<Vec<MapReport>> {
    decode_pinned(options, &MAP2, &MAP4)
}

/// [`decode_sceneinfo`] with the tables of maps 2 and 4 passed in, so that a test can replace them.
fn decode_pinned<'a>(
    options: &SceneinfoOptions,
    map2: &'a Heightfield<'a>,
    map4: &'a Heightfield<'a>,
) -> Result<Vec<MapReport>> {
    let mut tables = Tables::scan(&options.inputs)?;
    let mut plans = Vec::new();
    let mut missing = Vec::new();
    for map_id in options.maps.iter().copied().collect::<BTreeSet<_>>() {
        let mut decoded = Decoded::default();
        let plan = match (map_id, chunk_map(map_id)) {
            (_, Some(map)) => Plan::Chunks(chunk_names(
                &map,
                &options.config,
                &format!("map{map_id}"),
                &mut decoded.notes,
            )?),
            (2, None) => Plan::Heightfield(map2),
            (4, None) => Plan::Heightfield(map4),
            _ => {
                return Err(invalid(
                    &options.config,
                    format!("unknown map {map_id}, the maps are {MAPS:?}"),
                ));
            }
        };
        let needed: Vec<&str> = match &plan {
            Plan::Chunks(names) => names.iter().map(String::as_str).collect(),
            Plan::Heightfield(map) => vec![map.buildings.0, map.trees.0],
        };
        missing.extend(
            needed
                .into_iter()
                .filter(|&name| !tables.files.contains_key(name))
                .map(|name| format!("map {map_id}: {name}.oc")),
        );
        plans.push((map_id, plan, decoded));
    }
    if !missing.is_empty() {
        return Err(SceneinfoError::Missing(missing));
    }

    let bounds: Bounds = read_json(&options.bounds)?;
    if bounds.values().flatten().any(|&v| !(v as f32).is_finite()) {
        return Err(invalid(&options.bounds, "a bound does not fit in 32 bits"));
    }
    let mut outputs = Vec::new();
    for (map_id, plan, mut decoded) in plans {
        match plan {
            Plan::Chunks(names) => decode_chunks(&mut tables, &names, &mut decoded)?,
            Plan::Heightfield(map) => {
                let species = tree_species(&options.config)?;
                decode_heightfield(&mut tables, map, &species, &mut decoded)?;
            }
        }
        outputs.push(compile(map_id, decoded, &bounds).map_err(|e| invalid(&options.bounds, e))?);
    }

    let out = &options.out_dir;
    fs::create_dir_all(out).map_err(io_error(out))?;
    let mut reports = Vec::new();
    for (bytes, report) in outputs {
        let losses =
            serde_json::to_vec_pretty(&report.losses).map_err(|e| invalid(out, e.to_string()))?;
        for (name, data) in [
            (format!("map{}_losses.json", report.map_id), losses),
            (format!("map{}_objects.bin", report.map_id), bytes),
        ] {
            let path = out.join(&name);
            let staged = out.join(format!("{name}.pending"));
            fs::write(&staged, data)
                .and_then(|()| fs::rename(&staged, &path))
                .map_err(io_error(&path))?;
        }
        reports.push(report);
    }
    Ok(reports)
}
