//! Pure Bevy `0.20.1` WESL shaders ported from `lite4.0.apk` `assets/shader/shaders.ab`:
//! - `EasyWaterMaterial` (`assets/shaders/easy_water.wesl` <- `EWater/Reflective/EasyWater14_C2TBDOR`)
//! - `BuildHologramMaterial` (`assets/shaders/building_alpha.wesl` <- `_URP/Custom/BulidingAlpha` / `HolographicEffect`)
//! - `VfxAdditiveMaterial` (`assets/shaders/vfx_particle_add.wesl` <- `particle_add` / `lizirongjie`)
//! - `VfxAlphaBlendMaterial` (`assets/shaders/vfx_particle_blend.wesl` <- `particle_alphablend`)
//! - `FoliageWindMaterial` (`assets/shaders/foliage_wind.wesl` <- `Grass` wind sway)
//! - `CharacterRimMaterial` (`assets/shaders/character_rim.wesl` <- `Lit/Rim` + `Hair/ChangeColor`)
//! - `ScopeLensUiMaterial` (`assets/shaders/scope_lens.wesl` <- `_URP/Scope`)

use std::collections::HashMap;

use bevy::material::OpaqueRendererMethod;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialPipeline, MaterialPipelineKey,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use bevy::ui_render::prelude::{UiMaterial, UiMaterialPlugin};

use crate::actor_rig::{
    CharacterPartTintKind, OriginalMaterialBaseColor, parse_skin_hex_color,
};
use crate::config::{GameConfigs, PlayerProfileSave};
use crate::states::AppState;

/// Registers all custom game `.wesl` materials, `UiMaterial` scope optics, and automatic mesh upgraders.
pub struct GameShadersPlugin;

impl Plugin for GameShadersPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            MaterialPlugin::<EasyWaterMaterial>::default(),
            MaterialPlugin::<BuildHologramMaterial>::default(),
            MaterialPlugin::<VfxAdditiveMaterial>::default(),
            MaterialPlugin::<VfxAlphaBlendMaterial>::default(),
            MaterialPlugin::<FoliageWindMaterial>::default(),
            MaterialPlugin::<CharacterRimMaterial>::default(),
            UiMaterialPlugin::<ScopeLensUiMaterial>::default(),
        ))
        .init_resource::<FoliageMaterialCache>()
        .init_resource::<CharacterRimCache>()
        .add_systems(
            OnEnter(AppState::LoadingScene),
            (cleanup_ingame_shader_caches, init_shared_hologram_materials).chain(),
        )
        .add_systems(OnEnter(AppState::InGame), init_shared_hologram_materials)
        .add_systems(
            OnEnter(AppState::MainLobby),
            |mut c: ResMut<CharacterRimCache>| c.by_key.clear(),
        )
        .add_systems(
            OnEnter(AppState::MainLobby),
            cleanup_ingame_shader_caches,
        )
        .add_systems(
            Update,
            (
                tick_water_and_holo_uniforms_system,
                upgrade_foliage_wind_materials_system,
                upgrade_character_rim_materials_system,
            )
                .run_if(in_state(AppState::InGame)),
        )
        .add_systems(
            Update,
            upgrade_character_rim_materials_system.run_if(in_state(AppState::MainLobby)),
        );
    }
}

fn cleanup_ingame_shader_caches(
    mut commands: Commands,
    mut foliage: ResMut<FoliageMaterialCache>,
    mut chars: ResMut<CharacterRimCache>,
) {
    foliage.by_std.clear();
    chars.by_key.clear();
    commands.remove_resource::<SharedHologramMaterials>();
}

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct EasyWaterUniforms {
    pub deep_color: Vec4,
    pub shallow_color: Vec4,
    pub foam_color: Vec4,
    pub sun_dir_gloss: Vec4,
    pub wave_params: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct EasyWaterMaterial {
    #[uniform(0)]
    pub uniforms: EasyWaterUniforms,
}

impl Default for EasyWaterMaterial {
    fn default() -> Self {
        Self {
            uniforms: EasyWaterUniforms {
                deep_color: Vec4::new(0.02, 0.22, 0.36, 0.90),
                shallow_color: Vec4::new(0.08, 0.44, 0.58, 0.78),
                foam_color: Vec4::new(0.92, 0.96, 1.0, 0.72),
                sun_dir_gloss: Vec4::new(0.42, 0.78, 0.32, 0.68),
                wave_params: Vec4::new(0.0, 1.45, 1.12, 0.95),
            },
        }
    }
}

impl Material for EasyWaterMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/easy_water.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct BuildHologramUniforms {
    pub main_color: Vec4,
    pub rim_color: Vec4,
    pub params: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct BuildHologramMaterial {
    #[uniform(0)]
    pub uniforms: BuildHologramUniforms,
}

impl Material for BuildHologramMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/building_alpha.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

#[derive(Resource, Clone)]
pub struct SharedHologramMaterials {
    pub valid: Handle<BuildHologramMaterial>,
    pub invalid: Handle<BuildHologramMaterial>,
}

fn init_shared_hologram_materials(
    mut commands: Commands,
    mut mats: ResMut<Assets<BuildHologramMaterial>>,
) {
    let valid = mats.add(BuildHologramMaterial {
        uniforms: BuildHologramUniforms {
            main_color: Vec4::new(0.14, 0.92, 0.48, 0.45),
            rim_color: Vec4::new(0.32, 1.0, 0.84, 1.0),
            params: Vec4::new(0.0, 14.0, 2.2, 0.34),
        },
    });
    let invalid = mats.add(BuildHologramMaterial {
        uniforms: BuildHologramUniforms {
            main_color: Vec4::new(0.95, 0.22, 0.20, 0.48),
            rim_color: Vec4::new(1.0, 0.42, 0.32, 1.0),
            params: Vec4::new(0.0, 14.0, 2.2, 0.38),
        },
    });
    commands.insert_resource(SharedHologramMaterials { valid, invalid });
}

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct VfxParticleUniforms {
    pub color: Vec4,
    pub flipbook: Vec4,
    pub params: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct VfxAdditiveMaterial {
    #[uniform(0)]
    pub uniforms: VfxParticleUniforms,
    #[texture(1)]
    #[sampler(2)]
    pub texture: Handle<Image>,
}

impl Material for VfxAdditiveMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/vfx_particle_add.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Add
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct VfxAlphaBlendMaterial {
    #[uniform(0)]
    pub uniforms: VfxParticleUniforms,
    #[texture(1)]
    #[sampler(2)]
    pub texture: Handle<Image>,
}

impl Material for VfxAlphaBlendMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/vfx_particle_blend.wesl".into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, ShaderType, Default)]
pub struct FoliageWindUniforms {
    pub time_wind: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug, Default)]
pub struct FoliageWindExt {
    #[uniform(100)]
    pub uniforms: FoliageWindUniforms,
}

impl MaterialExtension for FoliageWindExt {
    fn vertex_shader() -> ShaderRef {
        "shaders/foliage_wind.wesl".into()
    }
}

pub type FoliageWindMaterial = ExtendedMaterial<StandardMaterial, FoliageWindExt>;

/// Marker inserted on tree resource-node roots so their meshes upgrade to [`FoliageWindMaterial`].
#[derive(Component)]
pub struct FoliageWindTarget;

#[derive(Resource, Default)]
struct FoliageMaterialCache {
    by_std: HashMap<AssetId<StandardMaterial>, Handle<FoliageWindMaterial>>,
}

#[derive(Clone, Copy, Debug, ShaderType, Default)]
pub struct CharacterRimUniforms {
    pub tint_color: Vec4,
    pub rim_color: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug, Default)]
pub struct CharacterRimExt {
    #[uniform(100)]
    pub uniforms: CharacterRimUniforms,
}

impl MaterialExtension for CharacterRimExt {
    fn fragment_shader() -> ShaderRef {
        "shaders/character_rim.wesl".into()
    }
}

pub type CharacterRimMaterial = ExtendedMaterial<StandardMaterial, CharacterRimExt>;

#[derive(Component)]
pub struct CharacterRimResolved;

#[derive(Resource, Default)]
struct CharacterRimCache {
    by_key: HashMap<(AssetId<StandardMaterial>, i32, u8), Handle<CharacterRimMaterial>>,
}

#[derive(Clone, Copy, Debug, ShaderType)]
pub struct ScopeLensUniforms {
    pub params: Vec4,
    pub tint: Vec4,
}

#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct ScopeLensUiMaterial {
    #[uniform(0)]
    pub uniforms: ScopeLensUniforms,
}

impl UiMaterial for ScopeLensUiMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/scope_lens.wesl".into()
    }
}

fn tick_water_and_holo_uniforms_system(
    time: Res<Time>,
    mut water_mats: ResMut<Assets<EasyWaterMaterial>>,
    mut holo_mats: ResMut<Assets<BuildHologramMaterial>>,
    mut foliage_mats: ResMut<Assets<FoliageWindMaterial>>,
) {
    let t = time.elapsed_secs();
    for (_, mat) in water_mats.iter_mut() {
        mat.uniforms.wave_params.x = t;
    }
    for (_, mat) in holo_mats.iter_mut() {
        mat.uniforms.params.x = t;
    }
    for (_, mat) in foliage_mats.iter_mut() {
        mat.extension.uniforms.time_wind.x = t;
    }
}

#[allow(clippy::too_many_arguments)]
fn upgrade_foliage_wind_materials_system(
    mut commands: Commands,
    targets: Query<Entity, With<FoliageWindTarget>>,
    children_q: Query<&Children>,
    std_meshes: Query<&MeshMaterial3d<StandardMaterial>>,
    mut std_mats: ResMut<Assets<StandardMaterial>>,
    mut wind_mats: ResMut<Assets<FoliageWindMaterial>>,
    mut cache: ResMut<FoliageMaterialCache>,
) {
    let mut stack: Vec<Entity> = targets.iter().collect();
    while let Some(e) = stack.pop() {
        if let Ok(mat_h) = std_meshes.get(e) {
            let new_h = if let Some(cached) = cache.by_std.get(&mat_h.0.id()) {
                Some(cached.clone())
            } else if let Some(base) = std_mats.get(&mat_h.0).cloned() {
                let mut fwd = base;
                fwd.opaque_render_method = OpaqueRendererMethod::Forward;
                let h = wind_mats.add(ExtendedMaterial {
                    base: fwd,
                    extension: FoliageWindExt {
                        uniforms: FoliageWindUniforms {
                            time_wind: Vec4::new(0.0, 0.14, 1.85, 0.38),
                        },
                    },
                });
                cache.by_std.insert(mat_h.0.id(), h.clone());
                Some(h)
            } else {
                None
            };
            if let Some(h) = new_h {
                commands
                    .entity(e)
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert(MeshMaterial3d(h));
            }
        }
        if let Ok(ch) = children_q.get(e) {
            stack.extend(ch.iter());
        }
    }
    let _ = &mut std_mats;
}

#[allow(clippy::too_many_arguments)]
fn upgrade_character_rim_materials_system(
    mut commands: Commands,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    part_roots: Query<(Entity, &CharacterPartTintKind)>,
    children_q: Query<&Children>,
    std_meshes: Query<(
        &MeshMaterial3d<StandardMaterial>,
        Option<&OriginalMaterialBaseColor>,
    )>,
    mut rim_meshes: Query<
        (&MeshMaterial3d<CharacterRimMaterial>, &CharacterRimResolved),
        Without<MeshMaterial3d<StandardMaterial>>,
    >,
    std_mats: Res<Assets<StandardMaterial>>,
    mut rim_mats: ResMut<Assets<CharacterRimMaterial>>,
    mut cache: ResMut<CharacterRimCache>,
) {
    let resolve_hex_vec4 = |id: i32| -> Vec4 {
        let col = configs
            .skin_color_by_id(id)
            .map(|s| {
                let hex = if s.show_color.is_empty() {
                    &s.color1
                } else {
                    &s.show_color
                };
                parse_skin_hex_color(hex)
            })
            .unwrap_or(Color::WHITE);
        let lin = col.to_linear();
        Vec4::new(lin.red, lin.green, lin.blue, 0.34)
    };
    let skin_vec = resolve_hex_vec4(profile.skin_color_id);
    let hair_vec = resolve_hex_vec4(profile.hair_color_id);

    for (root_e, &kind) in &part_roots {
        let (key_id, key_kind, tint_vec, rim_col) = match kind {
            CharacterPartTintKind::Skin => (
                profile.skin_color_id,
                0_u8,
                skin_vec,
                Vec4::new(0.95, 0.85, 0.78, 0.07),
            ),
            CharacterPartTintKind::Hair => (
                profile.hair_color_id,
                1_u8,
                hair_vec,
                Vec4::new(0.85, 0.90, 1.0, 0.16),
            ),
            CharacterPartTintKind::Cloth => (
                0,
                2_u8,
                Vec4::new(1.0, 1.0, 1.0, 0.0),
                Vec4::new(0.70, 0.84, 1.0, 0.18),
            ),
        };

        let mut stack = vec![root_e];
        while let Some(e) = stack.pop() {
            if let Ok((std_h, orig_opt)) = std_meshes.get(e) {
                let key = (std_h.0.id(), key_id, key_kind);
                let new_h = if let Some(cached) = cache.by_key.get(&key) {
                    Some(cached.clone())
                } else if let Some(mut base) = std_mats.get(&std_h.0).cloned() {
                    if let Some(orig) = orig_opt {
                        base.base_color = orig.0;
                    }
                    if kind == CharacterPartTintKind::Skin {
                        base.perceptual_roughness = base.perceptual_roughness.max(0.76);
                        base.metallic = 0.0;
                    }
                    base.opaque_render_method = OpaqueRendererMethod::Forward;
                    let h = rim_mats.add(ExtendedMaterial {
                        base,
                        extension: CharacterRimExt {
                            uniforms: CharacterRimUniforms {
                                tint_color: tint_vec,
                                rim_color: rim_col,
                            },
                        },
                    });
                    cache.by_key.insert(key, h.clone());
                    Some(h)
                } else {
                    None
                };
                if let Some(h) = new_h {
                    commands
                        .entity(e)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert((MeshMaterial3d(h), CharacterRimResolved));
                }
            } else if let Ok((rim_h, _)) = rim_meshes.get_mut(e)
                && let Some(mut mat) = rim_mats.get_mut(&rim_h.0)
            {
                mat.extension.uniforms.tint_color = tint_vec;
            }
            if let Ok(ch) = children_q.get(e) {
                stack.extend(ch.iter());
            }
        }
    }
}
