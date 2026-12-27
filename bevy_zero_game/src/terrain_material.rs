//! Native TerrainMeshBase splat rendering from DevX glTF material extras.
//! Keeps the APK's RGBA control map, tiled albedo layers and smoothness channels distinct.
use std::collections::HashMap;

use bevy::asset::LoadState;
use bevy::material::OpaqueRendererMethod;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use serde::Deserialize;

use crate::battle::BattleLoadingSet;

mod control;
use control::{TerrainControlPlugin, TerrainSource};

pub struct TerrainMaterialPlugin;

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct NativeTerrainReadinessSet;

impl Plugin for TerrainMaterialPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            TerrainControlPlugin,
            MaterialPlugin::<TerrainMaterial>::default(),
        ))
        .init_resource::<TerrainMaterialCache>()
        .init_resource::<NativeTerrainReadiness>()
        .add_systems(
            Update,
            (restore_native_terrain_materials, update_terrain_readiness)
                .chain()
                .after(BattleLoadingSet::PrepareWorld)
                .in_set(NativeTerrainReadinessSet),
        );
    }
}

pub(crate) type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainLayers>;

#[derive(Clone, Copy, Debug, ShaderType)]
struct TerrainUniforms {
    scales: Vec4,
    smoothness: Vec4,
    layer_mask: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub(crate) struct TerrainLayers {
    #[uniform(100)]
    uniforms: TerrainUniforms,
    #[texture(101)]
    #[sampler(102)]
    control: Handle<Image>,
    #[texture(103)]
    #[sampler(104)]
    layer0: Handle<Image>,
    #[texture(105)]
    layer1: Handle<Image>,
    #[texture(106)]
    layer2: Handle<Image>,
    #[texture(107)]
    layer3: Handle<Image>,
}

impl MaterialExtension for TerrainLayers {
    fn fragment_shader() -> ShaderRef {
        "shaders/terrain_layers.wesl".into()
    }
}

#[derive(Resource, Default)]
struct TerrainMaterialCache {
    materials: HashMap<AssetId<StandardMaterial>, Handle<TerrainMaterial>>,
    linear_controls: HashMap<AssetId<Image>, Handle<Image>>,
    images: HashMap<AssetId<Image>, Handle<Image>>,
    logged_resolved_count: usize,
}

#[derive(Deserialize)]
struct TerrainExtras {
    devx_terrain: NativeTerrain,
}

#[derive(Deserialize)]
struct NativeTerrain {
    version: u32,
    shader: String,
    control_texture: usize,
    layers: Vec<NativeLayer>,
}

#[derive(Deserialize)]
struct NativeLayer {
    texture: usize,
    scale: f32,
    smoothness: f32,
}

#[derive(Component)]
struct TerrainMaterialResolved;

#[derive(Component)]
pub(crate) struct NativeTerrainMaterial;

#[derive(Resource, Default)]
pub struct NativeTerrainReadiness {
    pub resolved_count: usize,
    pub pending_count: usize,
    pub image_total: usize,
    pub image_loaded: usize,
    pub failed_image: Option<String>,
}

fn update_terrain_readiness(
    query: Query<(), With<NativeTerrainMaterial>>,
    pending: Query<
        &TerrainSource,
        (
            Without<TerrainMaterialResolved>,
            With<MeshMaterial3d<StandardMaterial>>,
        ),
    >,
    chunk_roots: Query<(&WorldAssetRoot, Option<&Name>, Option<&Children>)>,
    asset_server: Res<AssetServer>,
    large_scene_opt: Option<Res<crate::large_scene::LargeSceneManager>>,
    mut readiness: ResMut<NativeTerrainReadiness>,
    mut cache: ResMut<TerrainMaterialCache>,
) {
    readiness.resolved_count = query.iter().count();
    // A chunk may contain several native materials. Counting resolved meshes alone could
    // hide another chunk/material that is still waiting for its textures.
    let pending_submeshes = pending.iter().count();
    let unspawned_chunk_scenes = chunk_roots
        .iter()
        .filter(|(root, name, children)| {
            name.is_some_and(|n| n.as_str().starts_with("TerrainChunk_"))
                && (!asset_server.is_loaded_with_dependencies(root.0.id())
                    || children.is_none_or(|c| c.is_empty()))
        })
        .count();
    let mut image_total: usize = 0;
    let mut image_loaded: usize = 0;
    let mut failed_image = pending
        .iter()
        .find_map(|source| source.0.as_ref().err().cloned());
    for handle in cache.images.values() {
        image_total += 1;
        if asset_server.is_loaded_with_dependencies(handle.id()) {
            image_loaded += 1;
        } else if failed_image.is_none()
            && let Some(LoadState::Failed(err)) = asset_server.get_load_state(handle.id())
        {
            failed_image = Some(format!("{:?}: {err}", handle.path()));
        }
    }
    let unready_images = image_total.saturating_sub(image_loaded);
    let unmounted_chunks = usize::from(
        large_scene_opt
            .as_deref()
            .is_some_and(|ls| !ls.b_init_finish),
    );
    readiness.image_total = image_total;
    readiness.image_loaded = image_loaded;
    readiness.failed_image = failed_image;
    readiness.pending_count =
        pending_submeshes + unspawned_chunk_scenes + unready_images + unmounted_chunks;
    if readiness.resolved_count == 0 {
        cache.logged_resolved_count = 0;
    } else if readiness.pending_count == 0
        && cache.logged_resolved_count != readiness.resolved_count
    {
        cache.logged_resolved_count = readiness.resolved_count;
        info!(
            "Native terrain splat materials ready ({} terrain submeshes, {} shared textures)",
            readiness.resolved_count, readiness.image_total
        );
    }
}

fn restore_native_terrain_materials(
    mut commands: Commands,
    query: Query<
        (Entity, &MeshMaterial3d<StandardMaterial>, &TerrainSource),
        Without<TerrainMaterialResolved>,
    >,
    standard_materials: Res<Assets<StandardMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut cache: ResMut<TerrainMaterialCache>,
) {
    for (entity, source_handle, binding) in &query {
        let Ok(native) = &binding.0 else {
            continue;
        };
        if let Some(handle) = cache.materials.get(&source_handle.id()) {
            commands
                .entity(entity)
                .try_remove::<MeshMaterial3d<StandardMaterial>>()
                .try_insert((
                    MeshMaterial3d(handle.clone()),
                    TerrainMaterialResolved,
                    NativeTerrainMaterial,
                ));
            continue;
        }
        let Some(base) = standard_materials.get(&source_handle.0) else {
            continue;
        };
        let Some(path) = source_handle.0.path() else {
            continue;
        };

        let source = &native.control;
        let Some(original) = images.get(source) else {
            continue;
        };
        let control = if !original.texture_descriptor.format.is_srgb() {
            source.clone()
        } else if let Some(handle) = cache.linear_controls.get(&source.id()) {
            handle.clone()
        } else {
            let mut linear = original.clone();
            linear.texture_descriptor.format =
                linear.texture_descriptor.format.remove_srgb_suffix();
            let handle = images.add(linear);
            cache.linear_controls.insert(source.id(), handle.clone());
            handle
        };
        for image in native.images() {
            cache
                .images
                .entry(image.id())
                .or_insert_with(|| image.clone());
        }
        let layers: [Handle<Image>; 4] = std::array::from_fn(|index| {
            let layer = native.layers.get(index).unwrap_or(&native.layers[0]);
            layer.image.clone()
        });

        let mut base = base.clone();
        base.base_color_texture = None;
        base.metallic_roughness_texture = None;
        base.occlusion_texture = None;
        base.normal_map_texture = None;
        base.base_color = Color::WHITE;
        base.metallic = 0.0;
        base.reflectance = 0.05;
        base.opaque_render_method = OpaqueRendererMethod::Forward;
        let layer_count = native.layers.len();
        let handle = terrain_materials.add(ExtendedMaterial {
            base,
            extension: TerrainLayers {
                uniforms: TerrainUniforms {
                    scales: Vec4::from_array(std::array::from_fn(|i| {
                        native.layers.get(i).map_or(1.0, |layer| layer.scale)
                    })),
                    smoothness: Vec4::from_array(std::array::from_fn(|i| {
                        native.layers.get(i).map_or(0.0, |layer| layer.smoothness)
                    })),
                    layer_mask: Vec4::from_array(std::array::from_fn(|i| {
                        if i < layer_count { 1.0 } else { 0.0 }
                    })),
                },
                control,
                layer0: layers[0].clone(),
                layer1: layers[1].clone(),
                layer2: layers[2].clone(),
                layer3: layers[3].clone(),
            },
        });
        cache.materials.insert(source_handle.id(), handle.clone());
        commands
            .entity(entity)
            .try_remove::<MeshMaterial3d<StandardMaterial>>()
            .try_insert((
                MeshMaterial3d(handle),
                TerrainMaterialResolved,
                NativeTerrainMaterial,
            ));
        debug!(
            "Restored native terrain material {} with {} tiled layers",
            path, layer_count
        );
    }
}
