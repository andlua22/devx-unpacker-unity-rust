//! The typed form of Unity's `ParticleSystem` and `ParticleSystemRenderer`, read from their
//! serialized fields, and of the materials, textures and meshes that they use.
//!
//! Values are Unity's: left-handed space, angles of the main and rotation modules in radians,
//! shape angles and rotation in degrees, and colours as stored. A module is `None` when it is
//! disabled; the serialized fields of the component still hold its values.
//!
//! Sources: the field names are those of the typetrees of 2019.4 and 2021.3 files. The numbers
//! of the enums are those of Unity's scripting API (`ParticleSystemCurveMode`,
//! `ParticleSystemGradientMode`, `ParticleSystemShapeType`, `ParticleSystemRenderMode`,
//! `ParticleSystemSimulationSpace`).

use crate::ObjectId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod read;

/// A curve tangent, which is infinite where the curve steps: JSON has no number for that.
mod tangent {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub fn serialize<S: Serializer>(value: &f32, serializer: S) -> Result<S::Ok, S::Error> {
        if value.is_finite() {
            serializer.serialize_f32(*value)
        } else if value.is_nan() {
            serializer.serialize_str("nan")
        } else if *value > 0.0 {
            serializer.serialize_str("inf")
        } else {
            serializer.serialize_str("-inf")
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        super::read::number(&value).ok_or_else(|| serde::de::Error::custom("not a tangent"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub time: f32,
    pub value: f32,
    #[serde(with = "tangent")]
    pub in_slope: f32,
    #[serde(with = "tangent")]
    pub out_slope: f32,
    /// `WeightedMode`: 1 the incoming tangent is weighted, 2 the outgoing one, 3 both.
    pub weighted_mode: i32,
    pub in_weight: f32,
    pub out_weight: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub keys: Vec<Keyframe>,
    pub pre_infinity: i32,
    pub post_infinity: i32,
}

impl Curve {
    /// The value at `time`. Outside the keys it is that of the nearest one: particle curves are
    /// sampled from 0 to 1, so the infinity modes are not applied.
    pub fn evaluate(&self, time: f32) -> f32 {
        let next = self.keys.partition_point(|key| key.time <= time);
        let Some(a) = next.checked_sub(1).and_then(|i| self.keys.get(i)) else {
            return self.keys.first().map_or(0.0, |key| key.value);
        };
        let Some(b) = self.keys.get(next) else {
            return a.value;
        };
        let span = b.time - a.time;
        if span <= 0.0 || !a.out_slope.is_finite() || !b.in_slope.is_finite() {
            return a.value;
        }
        // A cubic Bezier. Unweighted handles are a third of the segment, which makes it the
        // Hermite spline and its parameter linear in time.
        let third = 1.0 / 3.0;
        let out_weighted = a.weighted_mode & 2 != 0;
        let in_weighted = b.weighted_mode & 1 != 0;
        let w0 = if out_weighted { a.out_weight } else { third };
        let w1 = if in_weighted { b.in_weight } else { third };
        let x = ((time - a.time) / span).clamp(0.0, 1.0);
        let bezier = |s: f32, p: [f32; 4]| {
            let r = 1.0 - s;
            r * r * r * p[0] + 3.0 * r * r * s * p[1] + 3.0 * r * s * s * p[2] + s * s * s * p[3]
        };
        let mut s = x;
        if out_weighted || in_weighted {
            let (mut low, mut high) = (0.0, 1.0);
            for _ in 0..24 {
                s = 0.5 * (low + high);
                if bezier(s, [0.0, w0, 1.0 - w1, 1.0]) < x {
                    low = s;
                } else {
                    high = s;
                }
            }
        }
        let p1 = a.value + a.out_slope * w0 * span;
        let p2 = b.value - b.in_slope * w1 * span;
        bezier(s, [a.value, p1, p2, b.value])
    }
}

/// `MinMaxCurve`. The multiplier of the curve modes is Unity's `scalar`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MinMaxCurve {
    Constant { value: f32 },
    Curve { multiplier: f32, max: Curve },
    TwoCurves { multiplier: f32, min: Curve, max: Curve },
    TwoConstants { min: f32, max: f32 },
}

impl Default for MinMaxCurve {
    fn default() -> Self {
        Self::Constant { value: 0.0 }
    }
}

impl MinMaxCurve {
    /// The value at `time` of a particle or system whose draw between the two bounds is
    /// `random`, from 0 to 1.
    pub fn evaluate(&self, time: f32, random: f32) -> f32 {
        let mix = |a: f32, b: f32| a + (b - a) * random;
        match self {
            Self::Constant { value } => *value,
            Self::Curve { multiplier, max } => multiplier * max.evaluate(time),
            Self::TwoCurves {
                multiplier,
                min,
                max,
            } => multiplier * mix(min.evaluate(time), max.evaluate(time)),
            Self::TwoConstants { min, max } => mix(*min, *max),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientMode {
    #[default]
    Blend,
    Fixed,
    PerceptualBlend,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColorKey {
    pub time: f32,
    pub color: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AlphaKey {
    pub time: f32,
    pub alpha: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub mode: GradientMode,
    pub color_keys: Vec<ColorKey>,
    pub alpha_keys: Vec<AlphaKey>,
}

impl Gradient {
    /// The colour at `time`. A perceptual blend is mixed like a plain one.
    pub fn evaluate(&self, time: f32) -> [f32; 4] {
        fn sample<const N: usize>(
            keys: impl Iterator<Item = (f32, [f32; N])>,
            time: f32,
            fixed: bool,
        ) -> [f32; N] {
            let mut previous: Option<(f32, [f32; N])> = None;
            for (at, value) in keys {
                if time <= at {
                    return match previous {
                        Some((from, old)) if !fixed && at > from => {
                            let t = (time - from) / (at - from);
                            std::array::from_fn(|i| old[i] + (value[i] - old[i]) * t)
                        }
                        _ => value,
                    };
                }
                previous = Some((at, value));
            }
            previous.map_or([1.0; N], |(_, value)| value)
        }
        let fixed = self.mode == GradientMode::Fixed;
        let [r, g, b] = sample(self.color_keys.iter().map(|k| (k.time, k.color)), time, fixed);
        let [a] = sample(self.alpha_keys.iter().map(|k| (k.time, [k.alpha])), time, fixed);
        [r, g, b, a]
    }
}

/// `MinMaxGradient`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MinMaxGradient {
    Color { color: [f32; 4] },
    Gradient { max: Gradient },
    TwoColors { min: [f32; 4], max: [f32; 4] },
    TwoGradients { min: Gradient, max: Gradient },
    /// The colour at a random point of the gradient.
    RandomColor { max: Gradient },
}

impl Default for MinMaxGradient {
    fn default() -> Self {
        Self::Color { color: [1.0; 4] }
    }
}

impl MinMaxGradient {
    pub fn evaluate(&self, time: f32, random: f32) -> [f32; 4] {
        let mix = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * random);
        match self {
            Self::Color { color } => *color,
            Self::Gradient { max } => max.evaluate(time),
            Self::TwoColors { min, max } => mix(*min, *max),
            Self::TwoGradients { min, max } => mix(min.evaluate(time), max.evaluate(time)),
            Self::RandomColor { max } => max.evaluate(random),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Burst {
    pub time: f32,
    pub count: MinMaxCurve,
    /// 0 repeats without end.
    pub cycles: u32,
    pub interval: f32,
    pub probability: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Emission {
    pub rate_over_time: MinMaxCurve,
    pub rate_over_distance: MinMaxCurve,
    pub bursts: Vec<Burst>,
}

/// A radius, arc or mesh spawn of a shape, and how the emitter walks over it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShapeValue {
    pub value: f32,
    pub mode: i32,
    pub spread: f32,
    pub speed: MinMaxCurve,
}

/// The texture that a shape samples to colour or discard particles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapeTexture {
    pub texture: ObjectId,
    pub clip_channel: i32,
    pub clip_threshold: f32,
    pub uv_channel: i32,
    pub color_affects_particles: bool,
    pub alpha_affects_particles: bool,
    pub bilinear_filtering: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    /// `ParticleSystemShapeType`.
    pub kind: i32,
    pub angle: f32,
    pub length: f32,
    pub radius: ShapeValue,
    pub radius_thickness: f32,
    pub donut_radius: f32,
    pub arc: ShapeValue,
    pub box_thickness: [f32; 3],
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    pub align_to_direction: bool,
    pub random_direction_amount: f32,
    pub spherical_direction_amount: f32,
    pub random_position_amount: f32,
    pub placement_mode: i32,
    pub mesh_spawn: ShapeValue,
    pub mesh_normal_offset: f32,
    /// The only submesh that emits, when the shape is limited to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_material_index: Option<i32>,
    pub use_mesh_colors: bool,
    /// Only the reference that `kind` uses is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_renderer: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite_renderer: Option<ObjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<ShapeTexture>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Velocity {
    pub linear: [MinMaxCurve; 3],
    pub orbital: [MinMaxCurve; 3],
    pub orbital_offset: [MinMaxCurve; 3],
    pub radial: MinMaxCurve,
    pub speed_modifier: MinMaxCurve,
    pub world_space: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LimitVelocity {
    pub limit: [MinMaxCurve; 3],
    pub magnitude: MinMaxCurve,
    pub separate_axes: bool,
    pub world_space: bool,
    pub dampen: f32,
    pub drag: MinMaxCurve,
    pub drag_uses_size: bool,
    pub drag_uses_velocity: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InheritVelocity {
    pub mode: i32,
    pub curve: MinMaxCurve,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Force {
    pub force: [MinMaxCurve; 3],
    pub world_space: bool,
    pub randomize_per_frame: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorBySpeed {
    pub color: MinMaxGradient,
    pub range: [f32; 2],
}

/// Multipliers of the size. `y` and `z` are set with separate axes; otherwise `x` scales all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub x: MinMaxCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yz: Option<[MinMaxCurve; 2]>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SizeBySpeed {
    pub size: Size,
    pub range: [f32; 2],
}

/// Angular velocity in radians a second. `x` and `y` are set with separate axes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rotation {
    pub z: MinMaxCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xy: Option<[MinMaxCurve; 2]>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RotationBySpeed {
    pub rotation: Rotation,
    pub range: [f32; 2],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Noise {
    pub strength: [MinMaxCurve; 3],
    pub separate_axes: bool,
    pub frequency: f32,
    pub damping: bool,
    pub octaves: i32,
    pub octave_multiplier: f32,
    pub octave_scale: f32,
    pub quality: i32,
    pub scroll_speed: MinMaxCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remap: Option<[MinMaxCurve; 3]>,
    pub position_amount: MinMaxCurve,
    pub rotation_amount: MinMaxCurve,
    pub size_amount: MinMaxCurve,
}

/// Texture sheet animation (`UVModule`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TextureSheet {
    /// 0 a grid of tiles, 1 a list of sprites.
    pub mode: i32,
    /// 0 over the lifetime, 1 by speed, 2 at `fps`.
    pub time_mode: i32,
    pub fps: f32,
    pub tiles_x: i32,
    pub tiles_y: i32,
    /// 0 the whole sheet, 1 a single row.
    pub animation_type: i32,
    pub row_mode: i32,
    pub row_index: i32,
    pub frame_over_time: MinMaxCurve,
    pub start_frame: MinMaxCurve,
    pub cycles: f32,
    pub speed_range: [f32; 2],
    pub flip_u: f32,
    pub flip_v: f32,
    pub uv_channel_mask: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sprites: Vec<ObjectId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trails {
    pub mode: i32,
    pub ratio: f32,
    pub lifetime: MinMaxCurve,
    pub min_vertex_distance: f32,
    pub texture_mode: i32,
    pub ribbon_count: i32,
    pub world_space: bool,
    pub die_with_particles: bool,
    pub size_affects_width: bool,
    pub size_affects_lifetime: bool,
    pub inherit_particle_color: bool,
    pub color_over_lifetime: MinMaxGradient,
    pub width_over_trail: MinMaxCurve,
    pub color_over_trail: MinMaxGradient,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubEmitter {
    /// The `ParticleSystem` that is emitted.
    pub emitter: ObjectId,
    /// 0 birth, 1 collision, 2 death, 3 trigger, 4 manual.
    pub trigger: i32,
    pub properties: i32,
    pub probability: f32,
}

/// One of the two custom streams that a particle shader may read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CustomData {
    Disabled,
    Vector { components: Vec<MinMaxCurve> },
    Color { color: MinMaxGradient },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParticleSystemData {
    pub duration: f32,
    pub looping: bool,
    pub prewarm: bool,
    pub play_on_awake: bool,
    pub simulation_speed: f32,
    /// 0 local, 1 world, 2 `custom_space`.
    pub simulation_space: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_space: Option<ObjectId>,
    pub scaling_mode: i32,
    pub use_unscaled_time: bool,
    pub stop_action: i32,
    pub auto_random_seed: bool,
    pub random_seed: u32,
    pub max_particles: u32,
    pub start_delay: MinMaxCurve,
    pub start_lifetime: MinMaxCurve,
    pub start_speed: MinMaxCurve,
    pub start_size: Size,
    pub start_rotation: Rotation,
    /// The share of particles that turn the other way.
    pub flip_rotation: f32,
    pub start_color: MinMaxGradient,
    pub gravity_modifier: MinMaxCurve,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<Emission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<Velocity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_velocity: Option<LimitVelocity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherit_velocity: Option<InheritVelocity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<Force>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_over_lifetime: Option<MinMaxGradient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_by_speed: Option<ColorBySpeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_over_lifetime: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_by_speed: Option<SizeBySpeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_over_lifetime: Option<Rotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_by_speed: Option<RotationBySpeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise: Option<Noise>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_sheet: Option<TextureSheet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trails: Option<Trails>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_emitters: Vec<SubEmitter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_data: Option<[CustomData; 2]>,
    /// Enabled modules that have no typed form; their values are only in the serialized fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untyped_modules: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    #[default]
    Billboard,
    Stretch,
    HorizontalBillboard,
    VerticalBillboard,
    Mesh,
    None,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParticleRendererData {
    pub render_mode: RenderMode,
    /// `m_Materials`: the first draws the particles, the second their trails.
    pub materials: Vec<Option<ObjectId>>,
    /// The meshes of the `mesh` render mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meshes: Vec<ObjectId>,
    pub sort_mode: i32,
    pub sorting_layer_id: i64,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub sorting_fudge: f32,
    pub min_particle_size: f32,
    pub max_particle_size: f32,
    pub camera_velocity_scale: f32,
    pub velocity_scale: f32,
    pub length_scale: f32,
    pub normal_direction: f32,
    /// `ParticleSystemRenderSpace`: 0 view, 1 world, 2 local, 3 facing, 4 velocity.
    pub alignment: i32,
    pub pivot: [f32; 3],
    pub flip: [f32; 3],
    pub allow_roll: bool,
    pub mask_interaction: i32,
    /// `ParticleSystemVertexStream` numbers, when the renderer sets its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_vertex_streams: Vec<u8>,
}

/// Reads a `PPtr` of the named class that is not null. `None` when it leads nowhere; the
/// function then has to say so.
pub type Resolve<'a> = dyn FnMut(&'static str, &Value) -> Option<ObjectId> + 'a;

impl ParticleSystemData {
    /// Reads the serialized fields of a `ParticleSystem`. The second value names what could
    /// not be read and was given a zero in its place.
    ///
    /// # Errors
    ///
    /// Without an `InitialModule` there is nothing to read.
    pub fn read(fields: &Value, resolve: &mut Resolve<'_>) -> Result<(Self, Vec<String>), String> {
        read::system(fields, resolve)
    }
}

impl ParticleRendererData {
    /// As [`ParticleSystemData::read`], for a `ParticleSystemRenderer`.
    ///
    /// # Errors
    ///
    /// Without a render mode there is nothing to read.
    pub fn read(fields: &Value, resolve: &mut Resolve<'_>) -> Result<(Self, Vec<String>), String> {
        read::renderer(fields, resolve)
    }
}

/// A material of a renderer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticleMaterial {
    pub id: ObjectId,
    pub name: String,
    /// The same object as the `devx_material` extra of a glTF material: shader, render state,
    /// keywords and every saved property. Its textures name entries of `textures`.
    pub devx_material: Value,
}

/// A texture, or the image of a sprite, as a PNG file of the export.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParticleTexture {
    pub id: ObjectId,
    pub name: String,
    /// Relative to the assets directory. The image is upright: Unity's V = 0 is its last row.
    pub asset_path: String,
    pub width: u32,
    pub height: u32,
    /// `TextureWrapMode`: 0 repeat, 1 clamp, 2 mirror. `None` for a sprite.
    pub wrap: Option<[i32; 2]>,
    /// `FilterMode`: 0 point, 1 bilinear, 2 trilinear. `None` for a sprite.
    pub filter: Option<i32>,
}

/// A mesh as Unity stores it: in its local space, left-handed, V = 0 at the bottom. A channel
/// that the mesh does not store is empty, except `uvs`, which is then all zero.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ParticleMesh {
    pub id: ObjectId,
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tangents: Vec<[f32; 4]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    /// UV channels 1 to 3.
    pub extra_uvs: [Vec<[f32; 2]>; 3],
    pub indices: Vec<u32>,
    /// First index and number of indices of each submesh.
    pub submeshes: Vec<[u32; 2]>,
}

/// What the particle systems of one document use, each object once.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ParticleAssets {
    #[serde(default)]
    pub materials: Vec<ParticleMaterial>,
    #[serde(default)]
    pub textures: Vec<ParticleTexture>,
    #[serde(default)]
    pub meshes: Vec<ParticleMesh>,
}

impl ParticleAssets {
    pub fn is_empty(&self) -> bool {
        self.materials.is_empty() && self.textures.is_empty() && self.meshes.is_empty()
    }
}

#[cfg(test)]
mod tests;
