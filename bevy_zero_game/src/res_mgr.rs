//! Resource Server manager (`ResMgr` / `ServerPath` / `ResConfig.txt` + `addressconfig.txt`).
//!
//! Coordinates remote update/asset bundle URLs (`ResMgr`), manifest readiness, and per-map
//! scene resource descriptors (`cfg.MapCfg.json`) before transitioning into `Battle`.

use bevy::prelude::*;

use crate::config::{AssetManifest, GameConfigs, ServerPath};

/// Resolved bundle and scene asset paths for one map in `cfg.MapCfg.json`.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapResDescriptor {
    pub map_id: i32,
    pub name: String,
    pub battle_ab_name: String,
    pub scene_cell_list_file: String,
    pub scene_height_map: String,
    pub texture: String,
    pub installed_locally: bool,
}

/// Client resource manager mirroring the APK's `ResMgr` + `ServerPath` singleton state.
#[derive(Resource, Debug, Clone, Default)]
pub struct ResMgr {
    pub server_path: ServerPath,
    pub res_root_path: String,
    pub is_open_res_divide: bool,
    pub local_version: String,
    pub manifest_asset_count: usize,
    pub is_all_load_finished: bool,
}

impl ResMgr {
    /// Synchronizes `ResMgr` metadata from loaded `GameConfigs` (`addressconfig.txt`, `ResConfig.txt`,
    /// `version.txt`) and the local `AssetManifest`.
    pub fn sync_from_configs(&mut self, configs: &GameConfigs, manifest: Option<&AssetManifest>) {
        self.server_path = configs.server_path.clone();
        self.res_root_path = configs.res_config.res_root_path.clone();
        self.is_open_res_divide = configs.res_config.is_open_res_divide;
        if !configs.version.str_v.is_empty() {
            self.local_version = configs.version.str_v.clone();
        }
        if let Some(m) = manifest {
            self.manifest_asset_count = m.scenes.len()
                + m.characters.len()
                + m.props.len()
                + m.build_parts.len()
                + m.world_props.len()
                + m.ui_sprites.len()
                + m.ui_panels.len();
        }
        self.is_all_load_finished = configs.loaded_small;
    }

    /// Resolves a relative resource path (e.g. `res/battle_map1.ab` or `version/FileList.txt`)
    /// against `ServerPath::active_res_url()` from `addressconfig.txt`.
    #[allow(dead_code)]
    pub fn resolve_remote_url(&self, rel: &str) -> String {
        let base = self.server_path.active_res_url().trim_end_matches('/');
        let rel_clean = rel.trim_start_matches('/');
        if base.is_empty() {
            rel_clean.to_owned()
        } else if rel_clean.is_empty() {
            format!("{base}/")
        } else {
            format!("{base}/{rel_clean}")
        }
    }

    /// Resolves map bundle paths (`GetMapPathsById`) from `cfg.MapCfg.json`.
    #[allow(dead_code)]
    pub fn resolve_map_paths(
        &self,
        configs: &GameConfigs,
        map_id: i32,
    ) -> Option<MapResDescriptor> {
        let entry = configs.battle_maps.iter().find(|m| m.id == map_id)?;
        Some(MapResDescriptor {
            map_id: entry.id,
            name: entry.name.clone(),
            battle_ab_name: entry.battle_ab_name.clone(),
            scene_cell_list_file: entry.scene_cell_list_file.clone(),
            scene_height_map: entry.scene_height_map.clone(),
            texture: entry.texture.clone(),
            installed_locally: crate::world_physics::is_installed_playable_map(entry.id),
        })
    }
}

/// Retains strong handles to the modular character scenes spawned across Lobby/InGame
/// so rapid `MainLobby -> WarChoice -> LoadingScene -> InGame` transitions never drop and
/// reload active character sub-assets mid-spawn.
///
/// A part is pinned by what it was requested as. A scene part holds its `#Scene0` alone:
/// requesting the GLB itself beside it reads the file again, which replaces the scene and respawns
/// what was spawned from it. A part with [`SceneOfGltf`] holds the GLB too, or the next actor's
/// request for it would read the file again and replace the pinned scene.
///
/// [`SceneOfGltf`]: crate::actor_rig::SceneOfGltf
#[derive(Resource, Default)]
pub struct PinnedCharacterAssets {
    pub handles: std::collections::HashMap<String, Handle<WorldAsset>>,
    pub gltfs: std::collections::HashMap<String, Handle<Gltf>>,
}

/// Registers [`ResMgr`] and keeps it synchronized with `GameConfigs` & `AssetManifest`.
pub struct ResMgrPlugin;

impl Plugin for ResMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ResMgr>()
            .init_resource::<PinnedCharacterAssets>()
            .add_systems(
                Update,
                (
                    crate::actor_rig::spawn_gltf_scenes,
                    sync_res_mgr_from_configs.run_if(|configs: Res<GameConfigs>, res_mgr: Res<ResMgr>| {
                        configs.loaded_small && !res_mgr.is_all_load_finished
                    }),
                    pin_spawned_character_part_assets,
                ),
            );
    }
}

#[allow(clippy::type_complexity)]
pub(crate) fn pin_spawned_character_part_assets(
    mut pinned: ResMut<PinnedCharacterAssets>,
    // The root, not the tint: with [`SceneOfGltf`] the scene arrives frames after the part.
    parts: Query<
        (&WorldAssetRoot, Option<&crate::actor_rig::SceneOfGltf>),
        (
            With<crate::actor_rig::CharacterPartTintKind>,
            Added<WorldAssetRoot>,
        ),
    >,
) {
    for (root, source) in &parts {
        if let Some(asset_path) = root.0.path() {
            let base = asset_path.path().to_string_lossy().replace('\\', "/");
            if let Some(source) = source {
                pinned.gltfs.entry(base.clone()).or_insert_with(|| source.0.clone());
            }
            pinned.handles.entry(base).or_insert_with(|| root.0.clone());
        }
    }
}

fn sync_res_mgr_from_configs(
    configs: Res<GameConfigs>,
    manifest: Option<Res<AssetManifest>>,
    mut res_mgr: ResMut<ResMgr>,
) {
    res_mgr.sync_from_configs(&configs, manifest.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_remote_resource_urls_and_map_paths_from_addressconfig() {
        let configs = crate::config::load_small_configs_for_tests();
        let mut res_mgr = ResMgr::default();
        res_mgr.sync_from_configs(&configs, None);

        assert!(res_mgr.is_all_load_finished);
        assert_eq!(res_mgr.local_version, "3.14.0.0");
        assert!(
            res_mgr
                .resolve_remote_url("assetbundle/battle_map1")
                .starts_with("http")
        );
        assert!(
            res_mgr
                .resolve_remote_url("/version/FileList.txt")
                .contains("/version/FileList.txt")
        );

        let map1 = res_mgr
            .resolve_map_paths(&configs, 1)
            .expect("Map 1 must exist in cfg.MapCfg.json");
        assert_eq!(map1.battle_ab_name, "battle_map1");
        assert!(map1.installed_locally);

        let map5 = res_mgr
            .resolve_map_paths(&configs, 5)
            .expect("Map 5 must exist in cfg.MapCfg.json");
        assert_eq!(map5.battle_ab_name, "battle_map5");
        assert!(map5.installed_locally);

        let map3 = res_mgr
            .resolve_map_paths(&configs, 3)
            .expect("Map 3 must exist in cfg.MapCfg.json");
        assert!(map3.installed_locally);

        let map6 = res_mgr
            .resolve_map_paths(&configs, 6)
            .expect("Map 6 (Personal Island) must exist in cfg.MapCfg.json");
        assert!(map6.installed_locally);

        let map2 = res_mgr
            .resolve_map_paths(&configs, 2)
            .expect("Map 2 must exist in cfg.MapCfg.json");
        assert!(map2.installed_locally);
        assert!(res_mgr.resolve_map_paths(&configs, 4).unwrap().installed_locally);
    }
}
