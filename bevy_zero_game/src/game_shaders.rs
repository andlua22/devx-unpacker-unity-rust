//! Pure Bevy `0.20.1` WESL shaders ported from `lite4.0.apk` `assets/shader/shaders.ab`:
//! - `BuildHologramMaterial` (`assets/shaders/building_alpha.wesl` <- `_URP/Custom/BulidingAlpha` / `HolographicEffect`)
//! - `VfxAdditiveMaterial` (`assets/shaders/vfx_particle_add.wesl` <- `particle_add` / `lizirongjie`)
//! - `VfxAlphaBlendMaterial` (`assets/shaders/vfx_particle_blend.wesl` <- `particle_alphablend`)
//! - `FoliageWindMaterial` (`assets/shaders/foliage_wind.wesl` <- `Grass` wind sway)
//! - `CharacterRimMaterial` (`assets/shaders/character_rim.wesl` <- `Lit/Rim` + `Hair/ChangeColor`)
//! - `ScopeLensUiMaterial` (`assets/shaders/scope_lens.wesl` <- `_URP/Scope`)

use std::collections::HashMap;

use bevy::asset::LoadContext;
use bevy::gltf::extensions::{
    ErasedGltfExtensionHandler, GltfExtensionHandler, GltfExtensionHandlers,
};
use bevy::gltf::{GltfMaterial, gltf};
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
use serde::Deserialize;

use crate::actor_rig::{
    CharacterPartTintKind, OriginalMaterialBaseColor, parse_skin_hex_color,
};
use crate::config::{GameConfigs, PlayerProfileSave};
use crate::states::AppState;

/// Registers all custom game `.wesl` materials, `UiMaterial` scope optics, and automatic mesh upgraders.
pub struct GameShadersPlugin;

impl Plugin for GameShadersPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "shaders/scope_lens.wesl");
        bevy::asset::embedded_asset!(app, "shaders/radial_fill.wesl");
        register_urp_surface_extension(app);
        app.add_plugins((
            MaterialPlugin::<BuildHologramMaterial>::default(),
            MaterialPlugin::<VfxAdditiveMaterial>::default(),
            MaterialPlugin::<VfxAlphaBlendMaterial>::default(),
            MaterialPlugin::<FoliageWindMaterial>::default(),
            MaterialPlugin::<CharacterRimMaterial>::default(),
            UiMaterialPlugin::<ScopeLensUiMaterial>::default(),
            UiMaterialPlugin::<RadialFillUiMaterial>::default(),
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
                tick_holo_and_foliage_uniforms,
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

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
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

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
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

    fn enable_prepass() -> bool {
        // Swaying foliage displaces vertices in `foliage_wind.wesl`; skipping the static depth
        // prepass prevents un-swayed prepass depth from punching sky-blue ClearColor silhouettes
        // through trees when `ContactShadows` (`DepthPrepass`) is active on `Camera3d`.
        false
    }
}

pub type FoliageWindMaterial = ExtendedMaterial<StandardMaterial, FoliageWindExt>;

/// Marker inserted on tree resource-node & world-prefab roots so their meshes upgrade to [`FoliageWindMaterial`].
#[derive(Component)]
pub struct FoliageWindTarget;

#[derive(Component)]
struct FoliageWindResolved;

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
        "embedded://bevy_zero_game/shaders/scope_lens.wesl".into()
    }
}

/// A picture that is filled around: the time left of an item in use or of a cooldown.
#[derive(Asset, AsBindGroup, TypePath, Clone, Debug)]
pub struct RadialFillUiMaterial {
    /// `x` is the part shown, `y` the turn it starts at, from the top.
    #[uniform(0)]
    pub fill: Vec4,
    #[texture(1)]
    #[sampler(2)]
    pub texture: Handle<Image>,
}

impl UiMaterial for RadialFillUiMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://bevy_zero_game/shaders/radial_fill.wesl".into()
    }
}

fn tick_holo_and_foliage_uniforms(
    time: Res<Time>,
    mut holo_mats: ResMut<Assets<BuildHologramMaterial>>,
    mut foliage_mats: ResMut<Assets<FoliageWindMaterial>>,
) {
    let t = time.elapsed_secs();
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
    targets: Query<Entity, (With<FoliageWindTarget>, Without<FoliageWindResolved>)>,
    children_q: Query<&Children>,
    std_meshes: Query<&MeshMaterial3d<StandardMaterial>>,
    std_mats: Res<Assets<StandardMaterial>>,
    mut wind_mats: ResMut<Assets<FoliageWindMaterial>>,
    mut cache: ResMut<FoliageMaterialCache>,
) {
    for root in &targets {
        let mut stack = vec![root];
        let mut upgraded_any = false;
        let mut pending_std = false;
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
                    pending_std = true;
                    None
                };
                if let Some(h) = new_h {
                    upgraded_any = true;
                    commands
                        .entity(e)
                        .try_remove::<MeshMaterial3d<StandardMaterial>>()
                        .try_insert(MeshMaterial3d(h));
                }
            }
            if let Ok(ch) = children_q.get(e) {
                stack.extend(ch.iter());
            }
        }
        if upgraded_any && !pending_std {
            commands.entity(root).try_insert(FoliageWindResolved);
        }
    }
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
                Vec4::new(0.95, 0.85, 0.78, 0.014),
            ),
            CharacterPartTintKind::Hair => (
                profile.hair_color_id,
                1_u8,
                hair_vec,
                Vec4::new(0.85, 0.90, 1.0, 0.024),
            ),
            CharacterPartTintKind::Cloth => (
                0,
                2_u8,
                Vec4::new(1.0, 1.0, 1.0, 0.0),
                Vec4::new(0.70, 0.84, 1.0, 0.020),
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
                    base.metallic = 0.0;
                    base.reflectance = 0.08;
                    match kind {
                        CharacterPartTintKind::Skin => {
                            base.perceptual_roughness = base.perceptual_roughness.max(0.82);
                        }
                        CharacterPartTintKind::Cloth => {
                            base.perceptual_roughness = base.perceptual_roughness.max(0.85);
                        }
                        CharacterPartTintKind::Hair => {
                            base.perceptual_roughness = base.perceptual_roughness.max(0.68);
                        }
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
                        .try_remove::<MeshMaterial3d<StandardMaterial>>()
                        .try_insert((MeshMaterial3d(h), CharacterRimResolved));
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

#[derive(Deserialize, Default)]
struct DevxMaterialExtras {
    devx_surface_shader: Option<String>,
    devx_terrain: Option<serde_json::Value>,
}

/// Adapts a Bevy [`StandardMaterial`] loaded from a DevX-exported glTF so its BRDF matches
/// the APK's decompiled Unity URP shaders (`_URP/LambertLit`, `_URP/Foliage/Tree.VertexLit`,
/// `_URP/Rock.SimpleLit`, `_URP/SimpleLit`, and `KHR_materials_specular`) instead of Bevy's
/// default `reflectance = 0.5` plastic Fresnel sheen.
pub fn adapt_urp_surface_material(
    mat: &mut StandardMaterial,
    mat_name: Option<&str>,
    shader_name: Option<&str>,
    specular_factor: Option<f32>,
) -> bool {
    let low_name = mat_name.unwrap_or("").trim().to_ascii_lowercase();
    let has_albedo_tex = mat.base_color_texture.is_some();
    let is_glass_name = low_name.contains("boli") || low_name.contains("glass");

    // 1. Untextured architectural/industrial glass (`building_airport_boli_ba`, `project_fangdanboli_01_d`).
    if !has_albedo_tex && is_glass_name {
        mat.base_color = Color::srgba(0.54, 0.70, 0.78, 0.32);
        mat.alpha_mode = AlphaMode::Blend;
        mat.perceptual_roughness = 0.14;
        mat.metallic = 0.05;
        mat.reflectance = 0.42;
        mat.double_sided = true;
        mat.cull_mode = None;
        return true;
    }

    // 2. Untextured solid-white placeholder trim (`assemble-mat`, bunker floor fallback).
    if !has_albedo_tex
        && (low_name == "assemble-mat"
            || low_name.starts_with("default")
            || low_name.contains("fangkongdong_di"))
    {
        let c = mat.base_color.to_srgba();
        if c.red > 0.94 && c.green > 0.94 && c.blue > 0.94 {
            mat.base_color = Color::srgb(0.54, 0.55, 0.57);
        }
        mat.reflectance = 0.04;
        mat.perceptual_roughness = 0.90;
        mat.metallic = 0.0;
        return true;
    }

    // 3. `_URP/Foliage/Tree.VertexLit` & botanical canopies (`tree_*`, `plant_*`, `yezishu*`, `guanmu*`).
    let is_foliage = matches!(
        shader_name,
        Some("_URP/Foliage/Tree.VertexLit" | "Tree_AlphaTest_LOD2")
    ) || low_name.starts_with("tree_")
        || low_name.starts_with("plant_")
        || low_name.contains("yezishu")
        || low_name.contains("guanmu")
        || low_name.starts_with("grass");
    if is_foliage {
        mat.reflectance = 0.02;
        mat.metallic = 0.0;
        mat.perceptual_roughness = 0.92;
        mat.diffuse_transmission = 0.26;
        mat.double_sided = true;
        mat.cull_mode = None;
        if let AlphaMode::Mask(cutoff) = mat.alpha_mode {
            mat.alpha_mode = AlphaMode::Mask(cutoff.clamp(0.28, 0.55));
        }
        let c = mat.base_color.to_srgba();
        if c.red > 0.95 && c.green > 0.95 && c.blue > 0.95 {
            mat.base_color = Color::srgba(0.90, 0.94, 0.88, c.alpha);
        }
        return true;
    }

    // 4. `_URP/Rock.SimpleLit` & cliffs/boulders (`stone_*`, `rock_*`, `sg_*`, `yanshi*`).
    let is_rock = shader_name == Some("_URP/Rock.SimpleLit")
        || low_name.starts_with("stone_")
        || low_name.starts_with("rock_")
        || low_name.starts_with("sg_")
        || low_name.contains("yanshi")
        || low_name.contains("cliff");
    if is_rock {
        let spec = specular_factor.unwrap_or(0.0);
        mat.reflectance = (spec * 0.14).clamp(0.0, 0.05);
        mat.metallic = 0.0;
        mat.perceptual_roughness = mat.perceptual_roughness.max(0.86);
        let c = mat.base_color.to_srgba();
        if c.red > 0.94 && c.green > 0.94 && c.blue > 0.94 {
            // Matches APK `_URP/Rock.SimpleLit` `_Brightness` (~0.6..0.8) so rocks keep rich mineral contrast.
            mat.base_color = Color::srgba(0.82, 0.81, 0.78, c.alpha);
        }
        return true;
    }

    // 5. `_URP/LambertLit` — pure diffuse lighting with zero specular reflection in Unity URP.
    if matches!(
        shader_name,
        Some("_URP/LambertLit" | "_URP/LambertLit.FarView")
    ) {
        mat.reflectance = 0.0;
        mat.metallic = 0.0;
        mat.perceptual_roughness = 0.96;
        return true;
    }

    // 6. `_URP/SimpleLit` — Blinn-Phong `_SpecColor` without PBR Fresnel `F90 -> 1.0` grazing glare.
    if matches!(shader_name, Some("_URP/SimpleLit" | "_URP/Road.SimpleLit")) && !is_glass_name {
        let spec = specular_factor.unwrap_or(0.35);
        mat.reflectance = (spec * 0.28).clamp(0.0, 0.14);
        mat.metallic = 0.0;
        mat.perceptual_roughness = mat.perceptual_roughness.max(0.66);
        return true;
    }

    // 7. Vehicles, world bosses, character gear & weapons (`hanma`, `car_*`, `ship*`, `plane_*`, `npc_*`).
    // Without an IBL reflection probe, high glTF `metallic` (e.g. 0.8 on `hanma`, 0.32 on tanks)
    // kills diffuse camo saturation while `reflectance = 0.5` adds a pale grey-white specular wash.
    if !is_glass_name {
        if low_name.contains("luntai") || low_name.contains("lvdai") {
            mat.metallic = 0.04;
            mat.perceptual_roughness = 0.86;
            mat.reflectance = 0.06;
            return true;
        }
        if low_name.contains("paoche") || low_name.contains("huracan") {
            mat.metallic = 0.08;
            mat.perceptual_roughness = mat.perceptual_roughness.clamp(0.32, 0.44);
            mat.reflectance = 0.30;
            return true;
        }
        if low_name.starts_with("car_")
            || low_name.starts_with("hanma")
            || low_name.starts_with("ship")
            || low_name.starts_with("plane_")
            || low_name.starts_with("npc_")
            || low_name.starts_with("moto_")
        {
            mat.metallic = mat.metallic.min(0.08);
            mat.perceptual_roughness = mat.perceptual_roughness.clamp(0.66, 0.84);
            mat.reflectance = 0.14;
            let c = mat.base_color.to_srgba();
            if c.red > 0.95 && c.green > 0.95 && c.blue > 0.95 {
                mat.base_color = Color::srgba(0.90, 0.90, 0.88, c.alpha);
            }
            return true;
        }
        if low_name.starts_with("man_")
            || low_name.starts_with("woman_")
            || low_name.starts_with("gun_")
            || low_name.starts_with("weapon_")
        {
            mat.metallic = mat.metallic.min(0.12);
            mat.perceptual_roughness = mat.perceptual_roughness.max(0.76);
            mat.reflectance = 0.10;
            return true;
        }
    }

    // 8. Generic `KHR_materials_specular` or architectural `building_*` / `road_*` / `project_*` surfaces.
    if !is_glass_name {
        if let Some(spec) = specular_factor {
            mat.reflectance = (spec * 0.35).clamp(0.0, 0.22);
            if spec <= 0.05 {
                mat.perceptual_roughness = mat.perceptual_roughness.max(0.88);
            }
            return true;
        }
        if (low_name.starts_with("building_")
            || low_name.starts_with("buliding_")
            || low_name.starts_with("road_")
            || low_name.starts_with("project_"))
            && mat.metallic < 0.2
        {
            mat.reflectance = mat.reflectance.min(0.14);
            mat.perceptual_roughness = mat.perceptual_roughness.max(0.68);
            return true;
        }
    }

    false
}

fn gltf_to_standard_material(material: &GltfMaterial) -> StandardMaterial {
    StandardMaterial {
        base_color: material.base_color,
        base_color_channel: material.base_color_channel.clone(),
        base_color_texture: material.base_color_texture.clone(),
        emissive: material.emissive,
        emissive_channel: material.emissive_channel.clone(),
        emissive_texture: material.emissive_texture.clone(),
        perceptual_roughness: material.perceptual_roughness,
        metallic: material.metallic,
        metallic_roughness_channel: material.metallic_roughness_channel.clone(),
        metallic_roughness_texture: material.metallic_roughness_texture.clone(),
        reflectance: material.reflectance,
        specular_tint: material.specular_tint,
        specular_transmission: material.specular_transmission,
        thickness: material.thickness,
        ior: material.ior,
        attenuation_distance: material.attenuation_distance,
        attenuation_color: material.attenuation_color,
        normal_map_channel: material.normal_map_channel.clone(),
        normal_map_texture: material.normal_map_texture.clone(),
        occlusion_channel: material.occlusion_channel.clone(),
        occlusion_texture: material.occlusion_texture.clone(),
        clearcoat: material.clearcoat,
        clearcoat_perceptual_roughness: material.clearcoat_perceptual_roughness,
        anisotropy_strength: material.anisotropy_strength,
        anisotropy_rotation: material.anisotropy_rotation,
        double_sided: material.double_sided,
        cull_mode: material.cull_mode,
        unlit: material.unlit,
        alpha_mode: material.alpha_mode,
        uv_transform: material.uv_transform,
        ..Default::default()
    }
}

/// Call after `DefaultPlugins`: the handler works on what the PBR glTF handler made before it.
fn register_urp_surface_extension(app: &App) {
    if let Some(handlers) = app.world().get_resource::<GltfExtensionHandlers>()
        && let Some(mut guard) = handlers.0.try_write()
    {
        guard.push(Box::new(UrpSurfaceGltfExtension));
    }
}

#[derive(Default)]
struct UrpSurfaceGltfExtension;

impl GltfExtensionHandler for UrpSurfaceGltfExtension {
    fn dyn_clone(&self) -> Box<dyn ErasedGltfExtensionHandler> {
        Box::new(Self)
    }

    fn on_material(
        &mut self,
        load_context: &mut LoadContext<'_>,
        gltf_material: &gltf::Material,
        _material: Handle<GltfMaterial>,
        material_asset: &GltfMaterial,
        material_label: &str,
    ) {
        let extras = gltf_material
            .extras()
            .as_ref()
            .and_then(|raw| serde_json::from_str::<DevxMaterialExtras>(raw.get()).ok())
            .unwrap_or_default();
        if extras.devx_terrain.is_some() {
            return;
        }
        let specular_factor = gltf_material.specular().map(|s| s.specular_factor());
        let mut std_mat = gltf_to_standard_material(material_asset);
        if adapt_urp_surface_material(
            &mut std_mat,
            gltf_material.name(),
            extras.devx_surface_shader.as_deref(),
            specular_factor,
        ) {
            // Replace the PBR handler's material under its own label. Never point the mesh at a
            // second label: the scene keeps the first as a dependency, nothing else holds it, and
            // Bevy frees it. If its textures have not arrived by then, the scene never finishes
            // loading.
            load_context.add_labeled_asset(format!("{material_label}/std"), std_mat);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::io::file::FileAssetReader;
    use bevy::asset::io::{AssetReader, AssetReaderError, AssetSourceBuilder, AssetSourceId, PathStream, Reader};
    use bevy::tasks::futures_lite::future::yield_now;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Reads the real assets, but holds back the statue textures of chunk c-21 until released.
    #[derive(Clone)]
    struct LateStatueTextures {
        files: Arc<FileAssetReader>,
        release: Arc<AtomicBool>,
    }

    impl AssetReader for LateStatueTextures {
        async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
            if path.to_string_lossy().contains("project_fuhuodaoshixiang") {
                while !self.release.load(Ordering::Relaxed) {
                    yield_now().await;
                }
            }
            self.files.read(path).await
        }

        async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
            self.files.read_meta(path).await
        }

        async fn read_directory<'a>(&'a self, path: &'a Path) -> Result<Box<PathStream>, AssetReaderError> {
            self.files.read_directory(path).await
        }

        async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
            self.files.is_directory(path).await
        }
    }

    fn update_until(app: &mut App, what: &str, done: impl Fn(&World) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(app.world()) {
            assert!(Instant::now() < deadline, "{what}");
            app.update();
            std::thread::yield_now();
        }
    }

    // The loading screen waits for every scene `with_dependencies`. Map 1 stayed on it whenever a
    // chunk was parsed before the textures of one of its upgraded materials had arrived.
    #[test]
    fn a_scene_finishes_loading_when_textures_of_an_upgraded_material_arrive_late() {
        let release = Arc::new(AtomicBool::new(false));
        let reader = LateStatueTextures {
            files: Arc::new(FileAssetReader::new(crate::config::resolve_assets_root())),
            release: release.clone(),
        };
        let mut app = App::new();
        app.register_asset_source(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(reader.clone())),
        )
        .add_plugins(crate::test_app::headless_plugins());
        register_urp_surface_extension(&app);
        app.finish();
        app.cleanup();

        let server = app.world().resource::<AssetServer>().clone();
        let scene: Handle<WorldAsset> = server.load("scenes/c-21.glb#Scene0");
        update_until(&mut app, "c-21 was not parsed", |world| {
            world.resource::<Assets<WorldAsset>>().contains(&scene)
        });
        // Frames in which a sub-asset that nothing holds is freed.
        for _ in 0..4 {
            app.update();
        }
        assert!(!server.is_loaded_with_dependencies(scene.id()), "the textures were not held back");
        release.store(true, Ordering::Relaxed);
        update_until(&mut app, "c-21 never finished loading", |_| {
            server.is_loaded_with_dependencies(scene.id())
        });

        // The scene still wears the adapted material.
        let world = &app.world().resource::<Assets<WorldAsset>>().get(&scene).unwrap().world;
        let materials = app.world().resource::<Assets<StandardMaterial>>();
        let statue: Vec<f32> = world
            .try_query::<(&bevy::gltf::GltfMaterialName, &MeshMaterial3d<StandardMaterial>)>()
            .unwrap()
            .iter(world)
            .filter(|(name, _)| name.0.starts_with("project_fuhuodaoshixiang"))
            .map(|(_, material)| materials.get(&material.0).unwrap().reflectance)
            .collect();
        assert!(!statue.is_empty());
        assert!(statue.iter().all(|&reflectance| reflectance == 0.14), "{statue:?}");
    }

    #[test]
    fn urp_surface_adapter_eliminates_chalky_plastic_glare_on_trees_rocks_buildings_and_glass() {
        let mut lambert = StandardMaterial::default();
        assert!(adapt_urp_surface_material(
            &mut lambert,
            Some("building_cangku_01"),
            Some("_URP/LambertLit"),
            Some(0.0),
        ));
        assert_eq!(lambert.reflectance, 0.0);
        assert!(lambert.perceptual_roughness >= 0.95);

        let mut tree = StandardMaterial {
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        };
        assert!(adapt_urp_surface_material(
            &mut tree,
            Some("tree_tongyongshu_04_d"),
            Some("_URP/Foliage/Tree.VertexLit"),
            Some(0.0),
        ));
        assert!(tree.reflectance <= 0.03);
        assert!(tree.diffuse_transmission > 0.2);
        assert!(tree.double_sided && tree.cull_mode.is_none());

        let mut rock = StandardMaterial::default();
        assert!(adapt_urp_surface_material(
            &mut rock,
            Some("stone_shamo_01_d"),
            Some("_URP/Rock.SimpleLit"),
            Some(0.0),
        ));
        assert!(rock.reflectance <= 0.05);
        assert!(rock.perceptual_roughness >= 0.85);
        assert!(rock.base_color.to_srgba().red < 0.86);

        let mut glass = StandardMaterial::default();
        assert!(adapt_urp_surface_material(
            &mut glass,
            Some("building_airport_boli_ba"),
            None,
            None,
        ));
        assert!(matches!(glass.alpha_mode, AlphaMode::Blend));
        assert!(glass.base_color.to_srgba().alpha < 0.4);

        let mut tank = StandardMaterial {
            metallic: 0.8,
            perceptual_roughness: 0.38,
            ..default()
        };
        assert!(adapt_urp_surface_material(
            &mut tank,
            Some("car_kuanglongtk_01"),
            None,
            None,
        ));
        assert!(tank.metallic <= 0.10);
        assert!(tank.perceptual_roughness >= 0.65);
        assert!(tank.reflectance <= 0.16);
        assert!(!FoliageWindExt::enable_prepass());
    }

    /// A streamed chunk is unloaded in the frame its meshes get another material.
    #[test]
    fn material_swap_survives_a_mesh_despawned_in_the_same_frame() {
        let mut std_mats = Assets::<StandardMaterial>::default();
        let material = std_mats.add(StandardMaterial::default());
        let mut app = App::new();
        app.insert_resource(std_mats)
            .init_resource::<Assets<FoliageWindMaterial>>()
            .init_resource::<FoliageMaterialCache>();
        let root = app
            .world_mut()
            .spawn(FoliageWindTarget)
            .with_child(MeshMaterial3d(material))
            .id();
        let unload = move |mut commands: Commands| commands.entity(root).despawn();
        app.add_systems(
            Update,
            (unload, upgrade_foliage_wind_materials_system).chain_ignore_deferred(),
        );
        app.update();
        assert!(app.world().get_entity(root).is_err());
    }

    /// The original's Lit shaders read only the blue channel of their `_EmissionMap`
    /// "Metallic(G) Emission(B) Noise(A)". A model exported with the whole map glows green.
    #[test]
    fn installed_models_glow_only_with_grey_emission_maps() {
        fn glbs(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
            for path in std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() {
                    glbs(&path, found);
                } else if path.extension().is_some_and(|e| e == "glb") {
                    found.push(path);
                }
            }
        }
        let root = crate::config::resolve_assets_root();
        let mut files = Vec::new();
        for dir in ["models", "scenes", "world_prefabs"] {
            glbs(&root.join(dir), &mut files);
        }
        let (mut maps, mut wrong) = (0, Vec::new());
        for path in files {
            let bytes = std::fs::read(&path).unwrap();
            let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let gltf: serde_json::Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
            for material in gltf["materials"].as_array().into_iter().flatten() {
                let number = |v: &serde_json::Value| v.as_f64().unwrap_or(0.0);
                let factor: Vec<f64> = material["emissiveFactor"].as_array().into_iter().flatten().map(number).collect();
                if factor.iter().all(|c| *c <= 0.001) {
                    continue;
                }
                // _URP/Lit and _URP/Scene.Lit scale the glow by the colour's alpha.
                let source = &material["extras"]["devx_material"];
                let packed = [-1363253621126534003_i64, 187855770507922330]
                    .iter()
                    .any(|id| source["shader"]["path_id"].as_i64() == Some(*id));
                if let Some(colour) = source["colors"]["_EmissionColor"].as_array().filter(|_| packed) {
                    let alpha = number(&colour[3]).clamp(0.0, 1.0);
                    if factor.iter().zip(colour).any(|(f, c)| (f - number(c).clamp(0.0, 1.0) * alpha).abs() > 0.003) {
                        wrong.push(format!("{}: factor {factor:?}", path.display()));
                    }
                }
                let Some(texture) = material["emissiveTexture"]["index"].as_u64() else {
                    continue;
                };
                let image = gltf["textures"][texture as usize]["source"].as_u64().unwrap();
                let view = gltf["images"][image as usize]["bufferView"].as_u64().unwrap();
                let view = &gltf["bufferViews"][view as usize];
                // The BIN chunk follows the JSON chunk behind its own 8 byte header.
                let start = 28 + json_len + view["byteOffset"].as_u64().unwrap_or(0) as usize;
                let data = &bytes[start..start + view["byteLength"].as_u64().unwrap() as usize];
                let decoded = Image::from_buffer(
                    data,
                    bevy::image::ImageType::MimeType(gltf["images"][image as usize]["mimeType"].as_str().unwrap()),
                    bevy::image::CompressedImageFormats::NONE,
                    true,
                    bevy::image::ImageSampler::Default,
                    bevy::asset::RenderAssetUsages::MAIN_WORLD,
                )
                .unwrap();
                let pixels = decoded.try_into_dynamic().unwrap().into_rgb8();
                maps += 1;
                if pixels.pixels().any(|p| p[0] != p[1] || p[1] != p[2]) {
                    wrong.push(format!("{}: coloured emission map", path.display()));
                }
            }
        }
        assert!(maps > 0, "no emission map was read");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
