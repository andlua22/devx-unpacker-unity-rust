//! What a scene says about its fog and lighting, and what the player says about tags, layers,
//! physics, time and quality.
//!
//! Colors are `[r, g, b, a]` as they are serialized, without a color space conversion.
use crate::{
    ObjectId,
    particle::{ParticleMaterial, ParticleTexture},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Unity's `FogMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FogMode {
    Linear,
    Exponential,
    ExponentialSquared,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fog {
    pub enabled: bool,
    /// `None` when the stored number is not one that is known.
    pub mode: Option<FogMode>,
    pub color: [f32; 4],
    /// Of the two exponential modes.
    pub density: f32,
    /// Of the linear mode, as is `end`.
    pub start: f32,
    pub end: f32,
}

/// Unity's `AmbientMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbientMode {
    /// The light of the skybox, which `probe` holds.
    Skybox,
    /// The three colors.
    Trilight,
    /// `sky_color` alone.
    Flat,
    Custom,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ambient {
    /// `None` when the stored number is not one that is known.
    pub mode: Option<AmbientMode>,
    pub sky_color: [f32; 4],
    pub equator_color: [f32; 4],
    pub ground_color: [f32; 4],
    pub intensity: f32,
    /// The 27 coefficients of `m_AmbientProbe`, by their index. Absent when all are zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Vec<f32>>,
}

/// The material that draws the sky, in the forms of [`crate::particle::ParticleAssets`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skybox {
    pub material: ParticleMaterial,
    /// Those of the textures of the material that could be exported.
    #[serde(default)]
    pub textures: Vec<ParticleTexture>,
}

/// The textures of one baked lightmap.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lightmap {
    pub color: Option<ObjectId>,
    pub directional: Option<ObjectId>,
    pub shadow_mask: Option<ObjectId>,
}

/// That a scene has baked lightmaps. Their textures are not exported.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lightmaps {
    /// The `LightmapSettings`.
    pub source: ObjectId,
    /// Unity's `LightmapsMode`: 0 non-directional, 1 directional.
    pub mode: Option<i32>,
    /// In the order that `m_LightmapIndex` of a renderer counts them.
    pub maps: Vec<Lightmap>,
    pub note: String,
}

/// The `RenderSettings` and lightmaps of one scene file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SceneSettings {
    /// The `RenderSettings`. The objects of its scene have the same `source_file`.
    pub source: ObjectId,
    pub fog: Fog,
    pub ambient: Ambient,
    /// Absent when the scene names none, or when the material cannot be read, which has a loss
    /// record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skybox: Option<Skybox>,
    /// The `Light` component that `m_Sun` names. `None` when the scene assigns none; Unity
    /// then takes the brightest directional light.
    pub sun: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightmaps: Option<Lightmaps>,
    /// Every serialized field of the `RenderSettings`.
    #[serde(default)]
    pub fields: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SortingLayer {
    pub name: String,
    pub unique_id: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PhysicsSettings {
    pub gravity: Option<[f32; 3]>,
    /// Bit `b` of row `a` is set when the layers `a` and `b` collide. Empty when it could not be
    /// read.
    pub layer_collision_matrix: Vec<u32>,
    /// Every serialized field of the `PhysicsManager`.
    #[serde(default)]
    pub fields: Value,
}

impl PhysicsSettings {
    /// Whether the layers `a` and `b` collide; `None` when the matrix does not say.
    pub fn collides(&self, a: u32, b: u32) -> Option<bool> {
        let row = self.layer_collision_matrix.get(usize::try_from(a).ok()?)?;
        (b < 32).then(|| row & (1 << b) != 0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TimeSettings {
    pub fixed_timestep: Option<f32>,
    pub maximum_allowed_timestep: Option<f32>,
    pub time_scale: Option<f32>,
    pub maximum_particle_timestep: Option<f32>,
}

/// One level of the `QualitySettings`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualityLevel {
    pub name: String,
    pub lod_bias: Option<f32>,
    pub maximum_lod_level: Option<i64>,
    /// Unity's `ShadowQuality`: 0 off, 1 hard only, 2 hard and soft.
    pub shadows: Option<i64>,
    /// Of the built-in pipeline; see [`ProjectSettings::render_pipeline`].
    pub shadow_distance: Option<f32>,
    pub shadow_cascades: Option<i64>,
    pub pixel_light_count: Option<i64>,
    pub anti_aliasing: Option<i64>,
    pub v_sync_count: Option<i64>,
    /// The asset that replaces [`ProjectSettings::render_pipeline`] at this level.
    pub render_pipeline: Option<ObjectId>,
    /// Every serialized field of the level.
    #[serde(default)]
    pub fields: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualitySettings {
    /// The level that the build stores as current. A script can change it, and every value of a
    /// level, at run time.
    pub current_level: Option<i64>,
    pub levels: Vec<QualityLevel>,
}

/// What a `UniversalRenderPipelineAsset` says about rendering.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UniversalPipeline {
    pub shadow_distance: Option<f32>,
    pub shadow_cascade_count: Option<i64>,
    pub main_light_shadows: Option<bool>,
    pub main_light_shadowmap_resolution: Option<i64>,
    pub soft_shadows: Option<bool>,
    pub render_scale: Option<f32>,
    /// Samples for each pixel; 1 is off.
    pub msaa_samples: Option<i64>,
    pub hdr: Option<bool>,
    /// Every serialized field of the asset.
    #[serde(default)]
    pub fields: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderPipelineAsset {
    pub id: ObjectId,
    pub name: String,
    /// The class of its script.
    pub class: String,
    /// Absent for another pipeline, or an asset that could not be decoded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universal: Option<UniversalPipeline>,
}

/// `project_settings.json`: the settings that a player build stores for the whole game.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub schema_version: u32,
    pub unity_version: String,
    /// The object that each part was read from, by its class.
    pub sources: BTreeMap<String, ObjectId>,
    /// The tags that the project added, in the order they are stored.
    pub tags: Vec<String>,
    /// The names of the 32 layers, by number; an unnamed one is empty.
    pub layers: Vec<String>,
    /// In the order they are drawn.
    pub sorting_layers: Vec<SortingLayer>,
    pub physics: Option<PhysicsSettings>,
    pub time: Option<TimeSettings>,
    pub quality: Option<QualitySettings>,
    /// The asset of the scriptable render pipeline that the `GraphicsSettings` name; `None` for
    /// the built-in pipeline. With a Universal pipeline the shadow distance, cascades and
    /// resolution are those of the asset, not of the quality level.
    pub render_pipeline: Option<ObjectId>,
    /// The pipeline assets that the graphics and quality settings name.
    pub render_pipeline_assets: Vec<RenderPipelineAsset>,
}
