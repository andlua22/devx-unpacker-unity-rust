//! Authentic APK `LargeSceneManager` and `SceneCellList` grid cell streamer driven by
//! `assets/config/scenecell.json` (`100m` cell lookup, hysteresis, and frame-budgeted mounts).

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use crate::config::{AssetManifest, GameConfigs, SceneCellEntry, resolve_assets_root};
use crate::ingame::LocalArenaAvatar;
use crate::states::{AppState, InGameRoot};
use crate::world_physics::{PERSONAL_ISLAND_MAP_ID, TerrainColliderGrid, map_world_spec};

/// Marker attached to a spawned chunk root managed by [`LargeSceneManager`].
#[derive(Component)]
pub struct StreamedChunkEntity {
    pub name: String,
}

/// Spatial hash over `assets/config/scenecell.json` (`100m` grid cells `(xPos, zPos)`).
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct SceneCellList {
    by_grid: HashMap<(i32, i32), SceneCellEntry>,
    pub total_cells: usize,
}

impl SceneCellList {
    pub fn from_entries(entries: &[SceneCellEntry]) -> Self {
        let mut by_grid = HashMap::with_capacity(entries.len());
        for c in entries {
            let gx = (c.x_pos / 100.0).floor() as i32;
            let gz = (c.z_pos / 100.0).floor() as i32;
            by_grid.insert((gx, gz), c.clone());
        }
        Self {
            by_grid,
            total_cells: entries.len(),
        }
    }

    /// Returns the 100m grid key for a world XZ position.
    pub fn grid_key(world_xz: Vec2) -> (i32, i32) {
        (
            (world_xz.x / 100.0).floor() as i32,
            (world_xz.y / 100.0).floor() as i32,
        )
    }

    /// Looks up the `SceneCellEntry` containing `world_xz`.
    pub fn get_cell_by_pos(&self, world_xz: Vec2) -> Option<&SceneCellEntry> {
        self.by_grid.get(&Self::grid_key(world_xz))
    }

    /// Returns the primary scene name (`"d-01"`, `"junshijidi_terrain_04"`, etc.) at `world_xz`.
    pub fn scene_name_at(&self, world_xz: Vec2) -> Option<&str> {
        self.get_cell_by_pos(world_xz)
            .and_then(|c| c.small_scene_list.first())
            .map(String::as_str)
    }

    /// Collects every cell whose center lies within `radius` meters of `world_xz`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cells_in_radius(&self, world_xz: Vec2, radius: f32) -> Vec<&SceneCellEntry> {
        let step_r = (radius / 100.0).ceil() as i32;
        let (cx, cz) = Self::grid_key(world_xz);
        let r2 = radius * radius;
        let mut out = Vec::new();
        for dx in -step_r..=step_r {
            for dz in -step_r..=step_r {
                if let Some(cell) = self.by_grid.get(&(cx + dx, cz + dz)) {
                    let center = Vec2::new(cell.x_pos + 50.0, cell.z_pos + 50.0);
                    if center.distance_squared(world_xz) <= r2 {
                        out.push(cell);
                    }
                }
            }
        }
        out
    }
}

/// Authoritative APK `LargeSceneManager` resource streaming terrain chunks with hysteresis and
/// frame-budgeted mounts (`showSceneDistance`, `maxSenceDistanceToLoad`, `checkToPreloadsceneDistance`).
#[allow(dead_code)]
#[derive(Resource)]
pub struct LargeSceneManager {
    pub show_scene_distance: f32,
    pub max_scene_distance_to_load: f32,
    pub check_to_preload_scene_distance: f32,
    pub max_ops_per_frame: usize,
    pub cell_list: SceneCellList,
    pub active_scenes: HashMap<String, Entity>,
    pub preloaded_handles: HashMap<String, Handle<WorldAsset>>,
    pub b_init_finish: bool,
    pub mount_all_chunks: bool,
    pub last_check_pos: Vec2,
    pub current_cell_scene: Option<String>,
    cell_index_synced: bool,
    synced_map_id: i32,
}

impl Default for LargeSceneManager {
    fn default() -> Self {
        Self {
            show_scene_distance: 540.0,
            max_scene_distance_to_load: 720.0,
            check_to_preload_scene_distance: 150.0,
            max_ops_per_frame: 2,
            cell_list: SceneCellList::default(),
            active_scenes: HashMap::new(),
            preloaded_handles: HashMap::new(),
            b_init_finish: false,
            mount_all_chunks: true,
            last_check_pos: Vec2::new(f32::MAX, f32::MAX),
            current_cell_scene: None,
            cell_index_synced: false,
            synced_map_id: 0,
        }
    }
}

/// Pure cell streaming decision produced for tests & runtime orchestration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellStreamPlan {
    pub mount_names: Vec<String>,
    pub unmount_names: Vec<String>,
    pub preload_names: Vec<String>,
}

impl LargeSceneManager {
    /// Computes budgeted mounts (<= `max_ops_per_frame`), preloads, and hysteresis unmounts.
    pub fn plan_step(
        &self,
        center: Vec2,
        terrain: &TerrainColliderGrid,
        installed_names: &HashSet<String>,
        already_active: &HashSet<String>,
    ) -> CellStreamPlan {
        let mut plan = CellStreamPlan::default();
        let unmount_thresh = self.max_scene_distance_to_load + 40.0;

        let installed_upper: HashSet<String> = installed_names
            .iter()
            .map(|n| n.to_ascii_uppercase())
            .collect();
        let mut mount_candidates: Vec<(f32, String)> = Vec::new();
        for meta in &terrain.chunk_bounds {
            if !installed_upper.contains(&meta.name.to_ascii_uppercase()) {
                continue;
            }
            let clamped = center.clamp(meta.min_xz, meta.max_xz);
            let dist = center.distance(clamped);
            if already_active.contains(&meta.name) {
                if dist > unmount_thresh && plan.unmount_names.len() < self.max_ops_per_frame {
                    plan.unmount_names.push(meta.name.clone());
                }
            } else if dist <= self.show_scene_distance {
                mount_candidates.push((dist, meta.name.clone()));
            } else if dist <= self.max_scene_distance_to_load
                && !self.preloaded_handles.contains_key(&meta.name)
            {
                plan.preload_names.push(meta.name.clone());
            }
        }
        mount_candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, name) in mount_candidates.into_iter().take(self.max_ops_per_frame) {
            plan.mount_names.push(name);
        }
        plan
    }

    pub fn reset(&mut self) {
        self.active_scenes.clear();
        self.preloaded_handles.clear();
        self.b_init_finish = false;
        self.last_check_pos = Vec2::new(f32::MAX, f32::MAX);
        self.current_cell_scene = None;
        self.cell_index_synced = false;
        self.synced_map_id = 0;
    }
}

#[derive(serde::Deserialize)]
struct RawSceneCellFile {
    #[serde(default)]
    cells: Vec<SceneCellEntry>,
}

fn load_scene_cells_for_map(map_id: i32, configs: &GameConfigs) -> SceneCellList {
    if map_id == PERSONAL_ISLAND_MAP_ID {
        let mut entries = Vec::with_capacity(36);
        for gx in 31..=36 {
            for gz in 7..=12 {
                entries.push(SceneCellEntry {
                    x_pos: (gx * 100) as f32,
                    z_pos: (gz * 100) as f32,
                    small_scene_list: vec!["ISLAND".to_owned()],
                });
            }
        }
        return SceneCellList::from_entries(&entries);
    }
    if map_id == 1 && !configs.scene_cells.is_empty() {
        return SceneCellList::from_entries(&configs.scene_cells);
    }
    let spec = map_world_spec(map_id);
    let path = resolve_assets_root().join(spec.scene_cell_file);
    if let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(mut parsed) = serde_json::from_str::<RawSceneCellFile>(&raw)
        && !parsed.cells.is_empty()
    {
        // Unity `scenecell_jidi` and `scenecell_map5` store LH `+X`; glTF RH terrain uses `x_rh = -x_lh`.
        if matches!(map_id, 2..=5) {
            for cell in &mut parsed.cells {
                cell.x_pos = if matches!(map_id, 2 | 4) { -cell.x_pos } else { -cell.x_pos - 100.0 };
            }
        }
        return SceneCellList::from_entries(&parsed.cells);
    }
    SceneCellList::from_entries(&configs.scene_cells)
}

/// Registers `LargeSceneManager` and cell streaming systems.
pub struct LargeScenePlugin;

impl Plugin for LargeScenePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LargeSceneManager>()
            .add_systems(OnEnter(AppState::LoadingScene), reset_large_scene_on_enter)
            .add_systems(OnExit(AppState::InGame), cleanup_large_scene_on_exit)
            .add_systems(
                Update,
                check_scene_to_active_system
                    .in_set(crate::battle::BattleLoadingSet::PrepareWorld)
                    .run_if(in_state(AppState::LoadingScene)),
            )
            .add_systems(
                Update,
                check_scene_to_active_system.run_if(in_state(AppState::InGame)),
            );
    }
}

fn reset_large_scene_on_enter(
    configs: Res<GameConfigs>,
    mut mgr: ResMut<LargeSceneManager>,
) {
    mgr.reset();
    if !configs.scene_cells.is_empty() {
        mgr.cell_list = SceneCellList::from_entries(&configs.scene_cells);
        mgr.cell_index_synced = true;
    }
}

fn cleanup_large_scene_on_exit(mut mgr: ResMut<LargeSceneManager>) {
    mgr.reset();
}

/// Executes APK `InitCellWhenBegin` + `CheckSceneToActive` budgeted scene cell streaming.
#[allow(clippy::too_many_arguments)]
pub fn check_scene_to_active_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    manifest: Res<AssetManifest>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    avatar_q: Query<&Transform, With<LocalArenaAvatar>>,
    chunk_q: Query<(Entity, &StreamedChunkEntity)>,
    mut mgr: ResMut<LargeSceneManager>,
) {
    let Some(terrain) = terrain_opt else {
        return;
    };
    if !mgr.cell_index_synced || mgr.synced_map_id != terrain.map_id {
        mgr.cell_list = load_scene_cells_for_map(terrain.map_id, &configs);
        mgr.cell_index_synced = true;
        mgr.synced_map_id = terrain.map_id;
    }
    let center = avatar_q
        .single()
        .map(|tf| Vec2::new(tf.translation.x, tf.translation.z))
        .unwrap_or(terrain.spawn_xz);

    if let Some(cell_scene) = mgr.cell_list.scene_name_at(center).map(ToOwned::to_owned) {
        mgr.current_cell_scene = Some(cell_scene);
    }

    mgr.active_scenes.clear();
    let mut active_names = HashSet::new();
    for (e, c) in &chunk_q {
        mgr.active_scenes.insert(c.name.clone(), e);
        active_names.insert(c.name.clone());
    }

    let installed_names: HashSet<String> = manifest
        .scenes
        .iter()
        .map(|s| s.name.to_ascii_uppercase())
        .collect();
    let path_by_name: HashMap<&str, &str> = terrain
        .chunk_bounds
        .iter()
        .map(|m| (m.name.as_str(), m.asset_path.as_str()))
        .collect();

    if mgr.mount_all_chunks {
        let total_installed_chunks = terrain
            .chunk_bounds
            .iter()
            .filter(|m| installed_names.contains(&m.name.to_ascii_uppercase()))
            .count();
        let mut remaining: Vec<(f32, &str, &str)> = terrain
            .chunk_bounds
            .iter()
            .filter(|m| {
                installed_names.contains(&m.name.to_ascii_uppercase())
                    && !active_names.contains(&m.name)
            })
            .map(|m| {
                let d = center.distance(center.clamp(m.min_xz, m.max_xz));
                (d, m.name.as_str(), m.asset_path.as_str())
            })
            .collect();
        if !remaining.is_empty() {
            remaining.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, name, asset_path) in remaining.into_iter().take(64) {
                let h = mgr
                    .preloaded_handles
                    .entry(name.to_owned())
                    .or_insert_with(|| asset_server.load(format!("{asset_path}#Scene0")))
                    .clone();
                let entity = commands
                    .spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        StreamedChunkEntity {
                            name: name.to_owned(),
                        },
                        Name::new(format!("TerrainChunk_{name}")),
                        WorldAssetRoot(h),
                        Transform::IDENTITY,
                    ))
                    .id();
                mgr.active_scenes.insert(name.to_owned(), entity);
                active_names.insert(name.to_owned());
            }
            mgr.last_check_pos = center;
            mgr.b_init_finish = active_names.len() >= total_installed_chunks;
            return;
        }
        mgr.last_check_pos = center;
        mgr.b_init_finish = true;
        return;
    }

    if !mgr.b_init_finish {
        // `InitCellWhenBegin`: mount all immediate spawn chunks right away so LoadingScene finishes.
        for meta in &terrain.chunk_bounds {
            if !installed_names.contains(&meta.name.to_ascii_uppercase()) {
                continue;
            }
            let dist = center.distance(center.clamp(meta.min_xz, meta.max_xz));
            if dist <= mgr.show_scene_distance && !active_names.contains(&meta.name) {
                let h: Handle<WorldAsset> = asset_server.load(format!("{}#Scene0", meta.asset_path));
                mgr.preloaded_handles.insert(meta.name.clone(), h.clone());
                let entity = commands
                    .spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        StreamedChunkEntity {
                            name: meta.name.clone(),
                        },
                        Name::new(format!("TerrainChunk_{}", meta.name)),
                        WorldAssetRoot(h),
                        Transform::IDENTITY,
                    ))
                    .id();
                mgr.active_scenes.insert(meta.name.clone(), entity);
                active_names.insert(meta.name.clone());
            }
        }
        mgr.last_check_pos = center;
        mgr.b_init_finish = true;
        return;
    }

    let moved = center.distance(mgr.last_check_pos);
    let has_missing_near = terrain.chunk_bounds.iter().any(|m| {
        installed_names.contains(&m.name.to_ascii_uppercase())
            && !active_names.contains(&m.name)
            && center.distance(center.clamp(m.min_xz, m.max_xz)) <= mgr.show_scene_distance
    });
    if moved < 16.0 && !has_missing_near {
        return;
    }
    mgr.last_check_pos = center;

    let plan = mgr.plan_step(center, &terrain, &installed_names, &active_names);
    for name in plan.preload_names {
        if let Some(&asset_path) = path_by_name.get(name.as_str()) {
            let h: Handle<WorldAsset> = asset_server.load(format!("{asset_path}#Scene0"));
            mgr.preloaded_handles.insert(name, h);
        }
    }
    for name in plan.unmount_names {
        if let Some(entity) = mgr.active_scenes.remove(&name) {
            commands.entity(entity).try_despawn();
        }
    }
    for name in plan.mount_names {
        let Some(&asset_path) = path_by_name.get(name.as_str()) else {
            continue;
        };
        let h = mgr
            .preloaded_handles
            .entry(name.clone())
            .or_insert_with(|| asset_server.load(format!("{asset_path}#Scene0")))
            .clone();
        let entity = commands
            .spawn((
                InGameRoot,
                DespawnOnExit(AppState::InGame),
                StreamedChunkEntity { name: name.clone() },
                Name::new(format!("TerrainChunk_{name}")),
                WorldAssetRoot(h),
                Transform::IDENTITY,
            ))
            .id();
        mgr.active_scenes.insert(name, entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolve_assets_root;
    use crate::world_physics::ChunkWorldBounds;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct TestSceneCellFile {
        cells: Vec<SceneCellEntry>,
    }

    #[test]
    fn dawn_and_firepower_stream_the_same_native_chunk_used_for_ground_collision() {
        for (map_id, center, expected) in [
            (2, Vec2::new(-2304.0, 6400.0), "I-093"),
            (4, Vec2::new(-1792.0, 1280.0), "M-016"),
        ] {
            assert!(crate::world_physics::is_installed_playable_map(map_id));
            let cells = load_scene_cells_for_map(map_id, &GameConfigs::default());
            let grid = TerrainColliderGrid::load_for_map(map_id);
            assert_eq!(cells.scene_name_at(center), Some(expected));
            assert_eq!(grid.chunk_name_at(center.x, center.y), Some(expected));
        }
    }

    #[test]
    fn loads_real_scenecell_and_plans_budgeted_hysteresis_streaming() {
        let raw =
            std::fs::read_to_string(resolve_assets_root().join("config/scenecell.json")).unwrap();
        let parsed: TestSceneCellFile = serde_json::from_str(&raw).unwrap();
        let list = SceneCellList::from_entries(&parsed.cells);
        assert_eq!(list.total_cells, 5029);
        assert_eq!(
            list.scene_name_at(Vec2::new(-4920.0, -1120.0)),
            Some("junshijidi_terrain_04")
        );
        assert!(!list.cells_in_radius(Vec2::new(-4900.0, -1100.0), 250.0).is_empty());

        let mut terrain = TerrainColliderGrid::default();
        let make_chunk = |name: &str, min: f32, max: f32| ChunkWorldBounds {
            name: name.to_owned(),
            asset_path: format!("scenes/{name}.glb"),
            min_xz: Vec2::new(min, 0.0),
            max_xz: Vec2::new(max, 50.0),
        };
        terrain.chunk_bounds = vec![
            make_chunk("near_a", 0.0, 50.0),
            make_chunk("near_b", 100.0, 150.0),
            make_chunk("near_c", 200.0, 250.0),
            make_chunk("hyst_band", 600.0, 650.0),
            make_chunk("far_unmount", 800.0, 850.0),
        ];

        let installed: HashSet<String> = terrain
            .chunk_bounds
            .iter()
            .map(|c| c.name.clone())
            .collect();
        let already_active =
            HashSet::from(["hyst_band".to_owned(), "far_unmount".to_owned()]);
        let mgr = LargeSceneManager::default();
        let plan = mgr.plan_step(Vec2::ZERO, &terrain, &installed, &already_active);

        assert_eq!(plan.mount_names, vec!["near_a", "near_b"]);
        assert_eq!(plan.unmount_names, vec!["far_unmount"]);
        assert!(!plan.unmount_names.contains(&"hyst_band".to_owned()));
    }
}
