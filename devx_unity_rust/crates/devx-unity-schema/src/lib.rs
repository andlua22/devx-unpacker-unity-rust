//! Engine-independent Unity 2021.3 interchange. Version 1 predates the version field.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub mod animator;
pub mod coordinates;
pub mod particle;
pub mod scene;
pub mod settings;
pub mod ui;

pub const SCHEMA_VERSION: u32 = 2;

/// Something an export found but did not write, or wrote incompletely.
///
/// `reason` starts with what kind of loss it is: `cap:`, `filter:`, `decode:`,
/// `missing-texture:`, `type-tree:` or `write:`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Loss {
    pub source_file: String,
    pub path_id: i64,
    pub class: String,
    pub stage: String,
    pub reason: String,
}

impl Loss {
    /// True when the export options asked for this loss. Everything else is damaged or
    /// missing data.
    pub fn is_cap_or_filter(&self) -> bool {
        self.reason.starts_with("cap:") || self.reason.starts_with("filter:")
    }
}
fn legacy_version() -> u32 {
    1
}
fn read_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    match u32::deserialize(d)? {
        n @ 1..=SCHEMA_VERSION => Ok(n),
        n => Err(serde::de::Error::custom(format!(
            "unsupported DevX schema version {n}"
        ))),
    }
}

/// Unlike a file index this key survives reordering and merging workspaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObjectId {
    #[serde(deserialize_with = "read_source_file")]
    pub source_file: String,
    pub path_id: i64,
}
fn read_source_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(String::deserialize(d)?.replace('\\', "/"))
}

impl ObjectId {
    pub fn new(source_file: &str, path_id: i64) -> Self {
        Self {
            source_file: source_file.replace('\\', "/"),
            path_id,
        }
    }
}

/// Workspace-local reference to a Unity object inside a container/file catalog.
#[derive(
    Debug, Clone, Default, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
pub struct AssetRef {
    pub file_index: usize,
    pub path_id: i64,
}

/// Exported `.glb` entry recorded in `assets/manifest.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BevyGlbEntry {
    pub name: String,
    pub asset_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<ObjectId>,
    pub source_bundle: String,
    pub node_count: usize,
    pub mesh_count: usize,
    pub material_count: usize,
    pub texture_count: usize,
    pub skin_count: usize,
    pub animation_count: usize,
    pub triangle_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hierarchy: Option<String>,
    pub animation_names: Vec<String>,
}

/// Exported audio/font/UI media entry recorded in `assets/manifest.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BevyMediaEntry {
    pub name: String,
    pub asset_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<ObjectId>,
    pub kind: String,
}

/// Exported Unity uGUI panel layout entry recorded in `assets/manifest.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BevyUiPanelEntry {
    pub name: String,
    pub asset_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<ObjectId>,
    pub source_bundle: String,
    pub reference_width: f32,
    pub reference_height: f32,
    pub node_count: usize,
    pub graphic_count: usize,
    pub text_count: usize,
    #[serde(default)]
    pub resolved_texture_count: usize,
    #[serde(default)]
    pub missing_texture_count: usize,
}

/// Complete manifest written to `<out_dir>/assets/manifest.json` and read by Bevy at startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BevyExportManifest {
    #[serde(default = "legacy_version", deserialize_with = "read_version")]
    pub schema_version: u32,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub build_parts: Vec<BevyGlbEntry>,
    #[serde(default)]
    pub world_props: Vec<BevyGlbEntry>,
    pub project_name: String,
    pub unity_version: String,
    pub scenes: Vec<BevyGlbEntry>,
    /// Standalone Unity hierarchies without a corresponding renderable GLB.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_scenes: Vec<BevyMediaEntry>,
    pub characters: Vec<BevyGlbEntry>,
    pub props: Vec<BevyGlbEntry>,
    pub audio: Vec<BevyMediaEntry>,
    pub fonts: Vec<BevyMediaEntry>,
    pub ui_sprites: Vec<BevyMediaEntry>,
    #[serde(default)]
    pub ui_panels: Vec<BevyUiPanelEntry>,
}

/// Scalar/vector UI property driven by a keyframed uGUI `AnimationClip` track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiAnimChannel {
    LocalEulerZDeg,
    LocalScaleX,
    LocalScaleY,
    AnchoredPosX,
    AnchoredPosY,
    SizeDeltaX,
    SizeDeltaY,
    ColorAlpha,
    Active,
}

/// Decoded single-channel UI property track inside a [`DecodedUiAnimationClip`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedUiAnimTrack {
    pub path_hash: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_name: Option<String>,
    pub channel: UiAnimChannel,
    #[serde(default)]
    pub times: Vec<f32>,
    #[serde(default)]
    pub values: Vec<f32>,
}

/// Decoded UI `AnimationClip` (`RectTransform` / `Graphic` / `Transform` channels) for canvas playback.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DecodedUiAnimationClip {
    pub name: String,
    pub duration_secs: f32,
    pub sample_rate: f32,
    /// Unity's `WrapMode` as stored in `m_WrapMode`; only a legacy `Animation` follows it
    /// (Unity scripting reference: 2 = Loop, 4 = PingPong).
    pub wrap_mode: i32,
    /// `m_MuscleClip.m_LoopTime`: a Mecanim clip repeats while its state plays it. It does not
    /// say that the clip is playing.
    pub loop_time: bool,
    pub tracks: Vec<DecodedUiAnimTrack>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<AnimationClipEvent>,
}

impl Default for BevyExportManifest {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            extensions: BTreeMap::new(),
            project_name: String::new(),
            unity_version: String::new(),
            scenes: vec![],
            runtime_scenes: vec![],
            characters: vec![],
            props: vec![],
            audio: vec![],
            fonts: vec![],
            ui_sprites: vec![],
            ui_panels: vec![],
            build_parts: vec![],
            world_props: vec![],
        }
    }
}
/// Transform channel driven by an animation track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TrackProperty {
    Translation,
    Rotation,
    Scale,
}

impl TrackProperty {
    pub fn label(self) -> &'static str {
        match self {
            Self::Translation => "Translation",
            Self::Rotation => "Rotation",
            Self::Scale => "Scale",
        }
    }
}

/// Decoded keyframed Transform curve track in Unity left-handed space.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecodedAnimationTrack {
    pub path_hash: u32,
    pub path_name: Option<String>,
    pub property: TrackProperty,
    pub times: Vec<f32>,
    /// 3 floats per key for Translation/Scale; 4 `[x, y, z, w]` floats per key for Rotation.
    pub values: Vec<f32>,
}

/// Decoded Unity `AnimationClip` (`class_id == 74`) summary and sampled TRS tracks.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DecodedAnimationClip {
    pub name: String,
    pub duration_secs: f32,
    pub sample_rate: f32,
    /// Unity's `WrapMode` as stored in `m_WrapMode`; only a legacy `Animation` follows it
    /// (Unity scripting reference: 2 = Loop, 4 = PingPong).
    pub wrap_mode: i32,
    /// `m_MuscleClip.m_LoopTime`: a Mecanim clip repeats while its state plays it. It does not
    /// say that the clip is playing.
    pub loop_time: bool,
    pub tracks: Vec<DecodedAnimationTrack>,
    pub total_curves: usize,
    pub streamed_curves: usize,
    pub dense_curves: usize,
    pub constant_curves: usize,
    pub events: Vec<AnimationClipEvent>,
    /// `m_MuscleClip.m_StartTime` and `m_StopTime`; 0 and the last key time of a legacy clip.
    pub start_time: f32,
    pub stop_time: f32,
    /// Every curve that is not one of the Transform `tracks`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<ClipCurve>,
    /// How many curve bindings the clip has: the `tracks`, the `curves` and the `dropped`.
    pub binding_count: usize,
    /// Why each binding that is in neither list could not be read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// The clip is longer than the sample limit, so it has fewer keys than its sample rate asks.
    pub truncated: bool,
}

/// What a clip refers to outside itself: the object of an event, a script or a sprite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipObjectRef {
    /// Unity's `m_FileID` and `m_PathID`, relative to the file of the clip.
    pub file_id: i32,
    pub path_id: i64,
    /// The three below are unknown when the file of the object is not loaded.
    pub source_file: Option<String>,
    pub class: Option<String>,
    /// `m_Name`, or `Namespace.Class` of a `MonoScript`.
    pub name: Option<String>,
}

/// One entry of `m_Events`: Unity calls `function` at `time` with one of the arguments.
///
/// Older documents hold `[time, function]`, which is still read.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AnimationClipEvent {
    pub time: f32,
    pub function: String,
    /// `data`, Unity's `stringParameter`.
    pub string: String,
    pub float: f32,
    pub int: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<ClipObjectRef>,
}

impl From<(f32, &str)> for AnimationClipEvent {
    fn from((time, function): (f32, &str)) -> Self {
        Self {
            time,
            function: function.to_owned(),
            ..Self::default()
        }
    }
}

impl<'de> Deserialize<'de> for AnimationClipEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Tuple(f32, String),
            Fields {
                time: f32,
                function: String,
                #[serde(default)]
                string: String,
                #[serde(default)]
                float: f32,
                #[serde(default)]
                int: i32,
                #[serde(default)]
                object: Option<ClipObjectRef>,
            },
        }
        Ok(match Form::deserialize(deserializer)? {
            Form::Tuple(time, function) => Self::from((time, function.as_str())),
            Form::Fields {
                time,
                function,
                string,
                float,
                int,
                object,
            } => Self {
                time,
                function,
                string,
                float,
                int,
                object,
            },
        })
    }
}

/// A curve of a clip that animates something else than a Transform, sampled like a track.
/// `None` means unknown: the export could not name it and records that as a loss.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipCurve {
    /// CRC32 of the node path below the `Animator`.
    pub path_hash: u32,
    pub path: Option<String>,
    pub class_id: i32,
    /// Class name of the component, or `GameObject`.
    pub component: String,
    /// The `MonoScript` of a `MonoBehaviour` curve.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script: Option<ClipObjectRef>,
    /// The serialized property path, such as `m_IsActive` or `blendShape.smile`.
    pub property: Option<String>,
    /// The hash or index that `property` was found by, and Unity's binding type.
    pub attribute: u32,
    pub custom_type: u8,
    pub times: Vec<f32>,
    pub values: Vec<f32>,
    /// Set for a curve of object references: each value is an index into this list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ClipObjectRef>,
}

impl ClipCurve {
    /// Whether the node, the property and, of a `MonoBehaviour`, the script are all known.
    pub fn is_resolved(&self) -> bool {
        self.path.is_some()
            && self.property.is_some()
            && (self.class_id != 114 || self.script.as_ref().is_some_and(|s| s.name.is_some()))
    }
}

/// `<model>.clips.json`, beside a model, lists its animations in their order in the model.
/// `animations/<clip>.json` holds one clip that no model holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AnimationSidecar {
    #[serde(default = "legacy_version", deserialize_with = "read_version")]
    pub schema_version: u32,
    pub clips: Vec<SidecarClip>,
}

/// A Transform curve of a clip that the model beside the sidecar does not have.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UnboundTrack {
    pub path_hash: u32,
    pub property: TrackProperty,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SidecarClip {
    pub source: ObjectId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unbound_tracks: Vec<UnboundTrack>,
    /// Without its `tracks`: those are in the model.
    #[serde(flatten)]
    pub clip: DecodedAnimationClip,
}

/// Standard IEEE 802.3 CRC32 hash used by Unity `Animator` / `AnimationClip` hierarchy paths.
pub fn unity_path_crc32(path: &str) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in path.as_bytes() {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
