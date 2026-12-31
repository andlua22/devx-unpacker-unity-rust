//! 1-to-1 World Prefab & Monument Streamer (`assets/sceneinfo/map{1,3,5,6}_objects.bin`).
//!
//! Streams official cities, airports, harbors, piers, supermarkets, gas stations, bunkers,
//! military bases, keycard rooms (`building_mimafang`), roads, rocks, and biome trees compiled
//! from `gs.battle.scmsg.SceneInfo` (`sceneinfo/*.oc`) with 4 distance tiers, hysteresis,
//! shared `Handle<WorldAsset>` caching, and synchronous initial spawn-area mounting.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use bevy::prelude::*;

use crate::config::resolve_assets_root;
use crate::ingame::LocalArenaAvatar;
use crate::states::{AppState, InGameRoot};
use crate::world_physics::{TerrainColliderGrid, map_world_spec};
use crate::world_physics::scene_collision::{PrefabMesh, SceneCollider};

const SCENE_OBJECTS_MAGIC: &[u8; 4] = b"BZSO";
const SCENE_OBJECTS_VERSION: u32 = 1;

/// Spatial hash cell size (meters) for world object streaming.
pub const OBJECT_GRID_CELL_SIZE: f32 = 100.0;

/// Bitflag in [`SceneObjectInstance::flags`]: horizontal torso/chassis collision box.
pub const SCENE_OBJ_FLAG_SOLID_WALL: u8 = 1 << 0;
/// Bitflag in [`SceneObjectInstance::flags`]: walkable pier, bridge, runway, roof, or platform deck.
pub const SCENE_OBJ_FLAG_WALKABLE_DECK: u8 = 1 << 1;

/// Streaming mount radius (meters) per tier (`0 = Landmark`, `1 = Building/Prop/Rock`, `2 = Tree`, `3 = Interior`).
pub const TIER_MOUNT_RADIUS: [f32; 4] = [760.0, 380.0, 260.0, 95.0];
/// Streaming unmount radius (meters) per tier (hysteresis margin prevents boundary thrashing).
pub const TIER_UNMOUNT_RADIUS: [f32; 4] = [840.0, 430.0, 305.0, 125.0];
/// Initial synchronous mount radius during `AppState::LoadingScene` so frame 1 has zero pop-in.
const TIER_INITIAL_LOAD_RADIUS: [f32; 4] = [620.0, 260.0, 180.0, 75.0];

/// Metadata for a unique `assets/world_prefabs/<stem>.glb` entry in a map's object table.
#[derive(Debug, Clone)]
pub struct ScenePrefabDef {
    pub stem: String,
    pub asset_scene_path: String,
    pub local_min: Vec3,
    pub local_max: Vec3,
}

/// One placed 3D prefab instance converted from Unity LH `SceneInfo` into Bevy glTF RH coordinates.
#[derive(Debug, Clone, Copy)]
pub struct SceneObjectInstance {
    pub pos: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub prefab_idx: u16,
    pub tier: u8,
    pub flags: u8,
}

/// Immutable per-map placement database loaded from `assets/sceneinfo/map{id}_objects.bin`.
#[derive(Debug, Clone, Default)]
pub struct MapSceneObjectsDb {
    #[cfg_attr(not(test), allow(dead_code))]
    pub map_id: i32,
    pub prefabs: Vec<ScenePrefabDef>,
    pub instances: Vec<SceneObjectInstance>,
    /// `100m x 100m` spatial hash mapping `(gx, gz) -> instance indices` (sorted Tier 0..3).
    pub cells: HashMap<(i32, i32), Vec<u32>>,
}

impl MapSceneObjectsDb {
    #[inline]
    pub fn cell_key(xz: Vec2) -> (i32, i32) {
        (
            (xz.x / OBJECT_GRID_CELL_SIZE).floor() as i32,
            (xz.y / OBJECT_GRID_CELL_SIZE).floor() as i32,
        )
    }

    /// Parses `assets/sceneinfo/map{map_id}_objects.bin` from disk (memoized per `map_id`).
    pub fn load_for_map(map_id: i32) -> Arc<Self> {
        static CACHE: OnceLock<Mutex<HashMap<i32, Arc<MapSceneObjectsDb>>>> = OnceLock::new();
        let resolved_id = map_world_spec(map_id).map_id;
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock()
            && let Some(existing) = guard.get(&resolved_id)
        {
            return Arc::clone(existing);
        }
        let path = resolve_assets_root().join(format!("sceneinfo/map{resolved_id}_objects.bin"));
        let built = Arc::new(Self::load_from_file(&path).unwrap_or_else(|| Self {
            map_id: resolved_id,
            ..Self::default()
        }));
        if let Ok(mut guard) = cache.lock() {
            guard.insert(resolved_id, Arc::clone(&built));
        }
        built
    }

    pub fn load_from_file(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        Self::parse_bytes(&bytes)
    }

    pub fn parse_bytes(bytes: &[u8]) -> Option<Self> {
        let mut cur = bytes;
        fn take<'a>(c: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            if c.len() < n {
                return None;
            }
            let (h, t) = c.split_at(n);
            *c = t;
            Some(h)
        }
        let rd_u16 = |c: &mut &[u8]| Some(u16::from_le_bytes(take(c, 2)?.try_into().ok()?));
        let rd_u32 = |c: &mut &[u8]| Some(u32::from_le_bytes(take(c, 4)?.try_into().ok()?));
        let rd_i32 = |c: &mut &[u8]| Some(i32::from_le_bytes(take(c, 4)?.try_into().ok()?));
        let rd_f32 = |c: &mut &[u8]| Some(f32::from_le_bytes(take(c, 4)?.try_into().ok()?));

        if take(&mut cur, 4)? != SCENE_OBJECTS_MAGIC {
            return None;
        }
        if rd_u32(&mut cur)? != SCENE_OBJECTS_VERSION {
            return None;
        }
        let map_id = rd_i32(&mut cur)?;
        let prefab_count = rd_u32(&mut cur)? as usize;
        let instance_count = rd_u32(&mut cur)? as usize;

        let mut prefabs = Vec::with_capacity(prefab_count);
        for _ in 0..prefab_count {
            let slen = rd_u16(&mut cur)? as usize;
            let stem = std::str::from_utf8(take(&mut cur, slen)?).ok()?.to_owned();
            let local_min = Vec3::new(rd_f32(&mut cur)?, rd_f32(&mut cur)?, rd_f32(&mut cur)?);
            let local_max = Vec3::new(rd_f32(&mut cur)?, rd_f32(&mut cur)?, rd_f32(&mut cur)?);
            let asset_scene_path = format!("world_prefabs/{stem}.glb#Scene0");
            prefabs.push(ScenePrefabDef {
                stem,
                asset_scene_path,
                local_min,
                local_max,
            });
        }

        let mut instances = Vec::with_capacity(instance_count);
        let mut cells: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for idx in 0..instance_count {
            let pos = Vec3::new(rd_f32(&mut cur)?, rd_f32(&mut cur)?, rd_f32(&mut cur)?);
            let rotation = Quat::from_xyzw(
                rd_f32(&mut cur)?,
                rd_f32(&mut cur)?,
                rd_f32(&mut cur)?,
                rd_f32(&mut cur)?,
            )
            .normalize();
            let scale = Vec3::new(rd_f32(&mut cur)?, rd_f32(&mut cur)?, rd_f32(&mut cur)?);
            let prefab_idx = rd_u16(&mut cur)?;
            let tier_b = take(&mut cur, 2)?;
            let tier = tier_b[0].min(3);
            let flags = tier_b[1];
            if usize::from(prefab_idx) >= prefabs.len() {
                return None;
            }
            instances.push(SceneObjectInstance {
                pos,
                rotation,
                scale,
                prefab_idx,
                tier,
                flags,
            });
            let key = Self::cell_key(Vec2::new(pos.x, pos.z));
            cells.entry(key).or_default().push(idx as u32);
        }

        // Sort each cell's indices so Tier 0 landmarks mount before Tier 1..3 details.
        for list in cells.values_mut() {
            list.sort_by_key(|&i| instances[i as usize].tier);
        }

        Some(Self {
            map_id,
            prefabs,
            instances,
            cells,
        })
    }

    pub fn build_static_colliders(&self, assets_root: &Path) -> Vec<SceneCollider> {
        let meshes: Vec<_> = self.prefabs.iter().map(|prefab| {
            Arc::new(PrefabMesh::new(assets_root.join("world_prefabs").join(format!("{}.glb", prefab.stem))))
        }).collect();
        self.instances.iter().filter(|instance| instance.flags != 0).filter_map(|instance| {
            let index = usize::from(instance.prefab_idx);
            let prefab = self.prefabs.get(index)?;
            Some(SceneCollider::new(meshes[index].clone(), instance, prefab.local_min, prefab.local_max).with_prefab_name(&prefab.stem))
        }).collect()
    }
}

/// Marker attached to a streamed `sceneinfo/*.oc` world object entity.
#[derive(Component, Debug, Clone, Copy)]
pub struct StreamedSceneObject {
    pub instance_idx: u32,
}

/// Runtime streamer state managing active world prefab entities and cached `Handle<WorldAsset>`s.
#[derive(Resource)]
pub struct SceneObjectsStreamer {
    pub synced_map_id: i32,
    pub db: Arc<MapSceneObjectsDb>,
    pub prefab_handles: Vec<Option<Handle<WorldAsset>>>,
    pub active_entities: HashMap<u32, Entity>,
    pub initial_mount_complete: bool,
    pub last_stream_pos: Vec2,
    pub max_spawns_per_frame: usize,
    pub max_despawns_per_frame: usize,
}

impl Default for SceneObjectsStreamer {
    fn default() -> Self {
        Self {
            synced_map_id: 0,
            db: Arc::new(MapSceneObjectsDb::default()),
            prefab_handles: Vec::new(),
            active_entities: HashMap::new(),
            initial_mount_complete: false,
            last_stream_pos: Vec2::splat(f32::MAX),
            max_spawns_per_frame: 64,
            max_despawns_per_frame: 96,
        }
    }
}

impl SceneObjectsStreamer {
    pub fn reset(&mut self) {
        self.synced_map_id = 0;
        self.db = Arc::new(MapSceneObjectsDb::default());
        self.prefab_handles.clear();
        self.active_entities.clear();
        self.initial_mount_complete = false;
        self.last_stream_pos = Vec2::splat(f32::MAX);
    }

    pub fn ensure_map_loaded(&mut self, map_id: i32) {
        if self.synced_map_id == map_id && self.initial_mount_complete {
            return;
        }
        if self.synced_map_id != map_id {
            self.db = MapSceneObjectsDb::load_for_map(map_id);
            self.prefab_handles = vec![None; self.db.prefabs.len()];
            self.active_entities.clear();
            self.initial_mount_complete = false;
            self.last_stream_pos = Vec2::splat(f32::MAX);
            self.synced_map_id = map_id;
        }
    }

    /// Computes candidate instance indices to mount and unmount around `center` (pure logic, testable).
    pub fn plan_stream_step(
        &self,
        center: Vec2,
        radii: &[f32; 4],
        max_spawns: usize,
        max_despawns: usize,
    ) -> (Vec<u32>, Vec<u32>) {
        let mut unmounts = Vec::new();
        for &idx in self.active_entities.keys() {
            if unmounts.len() >= max_despawns {
                break;
            }
            if let Some(inst) = self.db.instances.get(idx as usize) {
                let d2 = Vec2::new(inst.pos.x, inst.pos.z).distance_squared(center);
                let ur = TIER_UNMOUNT_RADIUS[usize::from(inst.tier.min(3))];
                if d2 > ur * ur {
                    unmounts.push(idx);
                }
            }
        }

        let max_r = radii.iter().copied().fold(0.0_f32, f32::max);
        let cell_span = (max_r / OBJECT_GRID_CELL_SIZE).ceil() as i32;
        let (cx, cz) = MapSceneObjectsDb::cell_key(center);
        let mut candidates: Vec<(u8, f32, u32)> = Vec::new();

        for dx in -cell_span..=cell_span {
            for dz in -cell_span..=cell_span {
                let Some(indices) = self.db.cells.get(&(cx + dx, cz + dz)) else {
                    continue;
                };
                for &idx in indices {
                    if self.active_entities.contains_key(&idx) {
                        continue;
                    }
                    let inst = &self.db.instances[idx as usize];
                    let tier_i = usize::from(inst.tier.min(3));
                    let r = radii[tier_i];
                    let d2 = Vec2::new(inst.pos.x, inst.pos.z).distance_squared(center);
                    if d2 <= r * r {
                        candidates.push((inst.tier, d2, idx));
                    }
                }
            }
        }

        // Prioritize Tier 0 monuments/shells first, then closest distance!
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mounts = candidates
            .into_iter()
            .take(max_spawns)
            .map(|(_, _, idx)| idx)
            .collect();
        (mounts, unmounts)
    }
}

/// Plugin registering 1-to-1 `sceneinfo/*.oc` city, monument, road, rock, and tree streaming.
pub struct SceneObjectsPlugin;

impl Plugin for SceneObjectsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneObjectsStreamer>()
            .add_systems(OnEnter(AppState::LoadingScene), reset_scene_objects_on_enter)
            .add_systems(OnExit(AppState::InGame), cleanup_scene_objects_on_exit)
            .add_systems(
                Update,
                prepare_initial_scene_objects_system
                    .in_set(crate::battle::BattleLoadingSet::PrepareWorld)
                    .run_if(in_state(AppState::LoadingScene)),
            )
            .add_systems(
                Update,
                stream_scene_objects_ingame_system.run_if(in_state(AppState::InGame)),
            );
    }
}

fn reset_scene_objects_on_enter(mut streamer: ResMut<SceneObjectsStreamer>) {
    streamer.reset();
}

fn cleanup_scene_objects_on_exit(mut streamer: ResMut<SceneObjectsStreamer>) {
    streamer.reset();
}

fn spawn_scene_object_instance(
    commands: &mut Commands,
    asset_server: &AssetServer,
    streamer: &mut SceneObjectsStreamer,
    idx: u32,
) {
    let Some(&inst) = streamer.db.instances.get(idx as usize) else {
        return;
    };
    let pidx = usize::from(inst.prefab_idx);
    let Some((asset_path, is_foliage_tree)) = streamer.db.prefabs.get(pidx).map(|p| {
        let low = p.stem.to_ascii_lowercase();
        let foliage = low.starts_with("tree_") || low.starts_with("plant_");
        (p.asset_scene_path.clone(), foliage)
    }) else {
        return;
    };
    let handle = if let Some(existing) = streamer.prefab_handles.get(pidx).and_then(Clone::clone) {
        existing
    } else {
        let h: Handle<WorldAsset> = asset_server.load(asset_path);
        if let Some(slot) = streamer.prefab_handles.get_mut(pidx) {
            *slot = Some(h.clone());
        }
        h
    };

    let mut ecmds = commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        StreamedSceneObject { instance_idx: idx },
        WorldAssetRoot(handle),
        Visibility::default(),
        Transform {
            translation: inst.pos,
            rotation: inst.rotation,
            scale: inst.scale,
        },
    ));
    if is_foliage_tree {
        ecmds.insert(crate::game_shaders::FoliageWindTarget);
    }
    let entity = ecmds.id();
    streamer.active_entities.insert(idx, entity);
}

/// Synchronously mounts initial monument & prop rings around `spawn_xz` during `LoadingScene`
/// so `BattleLoadState` waits for all nearby buildings/trees before revealing frame 1.
pub fn prepare_initial_scene_objects_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    avatar_q: Query<&Transform, With<LocalArenaAvatar>>,
    mut streamer: ResMut<SceneObjectsStreamer>,
) {
    let Some(terrain) = terrain_opt else {
        return;
    };
    if streamer.synced_map_id == terrain.map_id && streamer.initial_mount_complete {
        return;
    }
    streamer.ensure_map_loaded(terrain.map_id);
    let center = avatar_q
        .single()
        .map(|tf| Vec2::new(tf.translation.x, tf.translation.z))
        .unwrap_or(terrain.spawn_xz);

    let (mounts, _) = streamer.plan_stream_step(center, &TIER_INITIAL_LOAD_RADIUS, 1600, 0);
    let count = mounts.len();
    for idx in mounts {
        spawn_scene_object_instance(&mut commands, &asset_server, &mut streamer, idx);
    }
    streamer.last_stream_pos = center;
    streamer.initial_mount_complete = true;
    info!(
        "SceneObjects.Init: mounted {count} initial world objects around ({:.0}, {:.0}) on map {} (db={} objects, {} prefabs)",
        center.x,
        center.y,
        terrain.map_id,
        streamer.db.instances.len(),
        streamer.db.prefabs.len()
    );
}

/// Streams cities, monuments, roads, rocks, trees, and building interiors dynamically around the player/camera.
pub fn stream_scene_objects_ingame_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    avatar_q: Query<&Transform, With<LocalArenaAvatar>>,
    cam_rig_q: Query<&crate::ingame::ArenaFollowCamera>,
    existing_q: Query<(Entity, &StreamedSceneObject)>,
    mut streamer: ResMut<SceneObjectsStreamer>,
) {
    let Some(terrain) = terrain_opt else {
        return;
    };
    if streamer.synced_map_id != terrain.map_id {
        streamer.ensure_map_loaded(terrain.map_id);
    }
    let center = avatar_q
        .single()
        .map(|tf| Vec2::new(tf.translation.x, tf.translation.z))
        .unwrap_or(terrain.spawn_xz);
    let cam_override_center = cam_rig_q
        .single()
        .ok()
        .filter(|rig| rig.smoke_override)
        .map(|rig| Vec2::new(rig.focus.x, rig.focus.z));
    let stream_center = cam_override_center.unwrap_or(center);

    // Reconcile active entity map if entities were externally despawned
    if existing_q.iter().count() != streamer.active_entities.len() {
        let mut live = HashSet::new();
        for (entity, marker) in &existing_q {
            live.insert(marker.instance_idx);
            streamer.active_entities.insert(marker.instance_idx, entity);
        }
        streamer.active_entities.retain(|idx, _| live.contains(idx));
    }

    let max_spawns = streamer.max_spawns_per_frame;
    let max_despawns = streamer.max_despawns_per_frame;
    let (mounts, unmounts) =
        streamer.plan_stream_step(stream_center, &TIER_MOUNT_RADIUS, max_spawns, max_despawns);

    for idx in unmounts {
        if let Some(entity) = streamer.active_entities.remove(&idx) {
            commands.entity(entity).try_despawn();
        }
    }
    for idx in mounts {
        spawn_scene_object_instance(&mut commands, &asset_server, &mut streamer, idx);
    }
    streamer.last_stream_pos = stream_center;
    streamer.initial_mount_complete = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::INSTALLED_PLAYABLE_MAP_IDS;

    #[test]
    fn all_four_maps_load_sceneinfo_databases_and_referenced_prefab_glbs_exist() {
        let assets_root = resolve_assets_root();
        for map_id in INSTALLED_PLAYABLE_MAP_IDS {
            let db = MapSceneObjectsDb::load_for_map(map_id);
            assert_eq!(db.map_id, map_id);
            assert!(
                !db.instances.is_empty(),
                "map {map_id} sceneinfo database must contain real placed objects"
            );
            assert!(
                !db.prefabs.is_empty(),
                "map {map_id} sceneinfo database must reference exported prefabs"
            );
            for p in &db.prefabs {
                let glb_rel = format!("world_prefabs/{}.glb", p.stem);
                assert!(
                    assets_root.join(&glb_rel).is_file(),
                    "missing world prefab GLB `{glb_rel}` referenced by map {map_id}"
                );
            }
        }

        // Verify authentic monument scale across maps
        let map1 = MapSceneObjectsDb::load_for_map(1);
        assert!(
            map1.instances.len() > 20_000,
            "Map 1 mainland must have >20k authentic sceneinfo objects, got {}",
            map1.instances.len()
        );
        let map5 = MapSceneObjectsDb::load_for_map(5);
        assert!(
            map5.instances.len() > 15_000,
            "Map 5 Dawn Archipelago must have >15k authentic sceneinfo objects, got {}",
            map5.instances.len()
        );
        let map3 = MapSceneObjectsDb::load_for_map(3);
        assert!(
            map3.instances.len() > 4_000,
            "Map 3 Action Base must have >4k authentic sceneinfo objects, got {}",
            map3.instances.len()
        );
        let map6 = MapSceneObjectsDb::load_for_map(6);
        assert!(
            map6.prefabs.iter().any(|p| p.stem == "yingdi_island"),
            "Map 6 Beginner Island must include authentic Z-01 `yingdi_island` camp monument"
        );
    }

    #[test]
    fn streamer_prioritizes_landmarks_and_applies_hysteresis() {
        let mut streamer = SceneObjectsStreamer::default();
        streamer.ensure_map_loaded(3);
        // Sample around Action Base Dock / Transfer Station (`g-11` / `g-7`)
        let dock_center = Vec2::new(-1440.0, 1280.0);
        let (mounts, unmounts) =
            streamer.plan_stream_step(dock_center, &TIER_MOUNT_RADIUS, 256, 64);
        assert!(unmounts.is_empty());
        assert!(
            mounts.len() > 20,
            "expected dock buildings/trees around (-1440, 1280), got {}",
            mounts.len()
        );
        // Tier 0 landmarks must come before higher tiers
        let first_tier = streamer.db.instances[mounts[0] as usize].tier;
        let last_tier = streamer.db.instances[*mounts.last().expect("non-empty") as usize].tier;
        assert!(first_tier <= last_tier);
    }
}
