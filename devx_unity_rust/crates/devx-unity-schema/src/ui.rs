use super::{AssetRef, DecodedUiAnimationClip, ObjectId, legacy_version, read_version};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn half() -> f32 {
    0.5
}
fn one() -> f32 {
    1.0
}

/// The game may detach cloned nodes and load old panels without anchor metadata.
pub type UiPanelDoc = UiCanvasDocument<Option<AssetRef>, Option<[f32; 2]>>;
pub type UiPanelNodeDto = UiCanvasNode<Option<AssetRef>, Option<[f32; 2]>>;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiScaleMode {
    ConstantPixelSize,
    #[default]
    ScaleWithScreenSize,
    ConstantPhysicalSize,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiImageType {
    #[default]
    Simple,
    Sliced,
    Tiled,
    Filled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiTextAlignment {
    UpperLeft,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    #[default]
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

impl UiTextAlignment {
    /// Horizontal normalized alignment factor in `0.0..=1.0` (`0` = left, `0.5` = center, `1` = right).
    pub fn horizontal_factor(self) -> f32 {
        match self {
            Self::UpperLeft | Self::MiddleLeft | Self::LowerLeft => 0.0,
            Self::UpperCenter | Self::MiddleCenter | Self::LowerCenter => 0.5,
            Self::UpperRight | Self::MiddleRight | Self::LowerRight => 1.0,
        }
    }

    /// Vertical normalized alignment factor in `0.0..=1.0` (`0` = top, `0.5` = middle, `1` = bottom).
    pub fn vertical_factor(self) -> f32 {
        match self {
            Self::UpperLeft | Self::UpperCenter | Self::UpperRight => 0.0,
            Self::MiddleLeft | Self::MiddleCenter | Self::MiddleRight => 0.5,
            Self::LowerLeft | Self::LowerCenter | Self::LowerRight => 1.0,
        }
    }
}

/// Decoded sprite/texture metadata referenced by [`UiGraphic`] entries via `key`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UiTextureAssetMeta {
    pub key: String,
    pub name: String,
    pub source_ref: AssetRef,
    pub is_sprite: bool,
    pub width: u32,
    pub height: u32,
    /// 9-slice border in texture pixels: `[left, top, right, bottom]`.
    pub border: [f32; 4],
    /// Relative asset path inside an exported project (e.g. `"ui/btn_123.png"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_path: Option<String>,
}

/// Visual graphic component attached to a UI [`UiCanvasNode`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiGraphic {
    Image {
        color: [f32; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture_key: Option<String>,
        #[serde(default)]
        missing_texture: bool,
        #[serde(default)]
        image_type: UiImageType,
        #[serde(default)]
        preserve_aspect: bool,
        #[serde(default = "one")]
        fill_amount: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_method: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_origin: Option<u8>,
        /// 9-slice border in pixels `[left, top, right, bottom]`.
        #[serde(default)]
        border: [f32; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_name: Option<String>,
    },
    RawImage {
        color: [f32; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        texture_key: Option<String>,
        #[serde(default)]
        missing_texture: bool,
        #[serde(default)]
        uv_rect: [f32; 4],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_name: Option<String>,
    },
    Text {
        text: String,
        color: [f32; 4],
        font_size: f32,
        #[serde(default)]
        alignment: UiTextAlignment,
        #[serde(default)]
        rich_text: bool,
        #[serde(default)]
        best_fit: bool,
        #[serde(default)]
        min_size: f32,
        #[serde(default)]
        max_size: f32,
        #[serde(default)]
        line_spacing: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_ref: Option<AssetRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outline_color: Option<[f32; 4]>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLayoutGroupKind {
    Horizontal,
    Vertical,
    Grid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiLayoutGroupDto {
    pub kind: UiLayoutGroupKind,
    pub padding: [f32; 4],
    pub spacing: [f32; 2],
    pub child_alignment: u8,
    pub child_control_width: bool,
    pub child_control_height: bool,
    pub child_force_expand_width: bool,
    pub child_force_expand_height: bool,
    pub child_scale_width: bool,
    pub child_scale_height: bool,
    pub reverse_arrangement: bool,
    pub cell_size: [f32; 2],
    pub start_corner: u8,
    pub start_axis: u8,
    pub constraint: u8,
    pub constraint_count: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct UiContentSizeFitterDto {
    pub horizontal_fit: u8,
    pub vertical_fit: u8,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct UiLayoutElementDto {
    pub ignore_layout: bool,
    pub min_width: f32,
    pub min_height: f32,
    pub preferred_width: f32,
    pub preferred_height: f32,
    pub flexible_width: f32,
    pub flexible_height: f32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct UiAspectRatioFitterDto {
    pub mode: u8,
    pub ratio: f32,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiWidgetPropsDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<[[f32; 4]; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_graphic_ref: Option<AssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider_range: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider_fill_ref: Option<AssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider_handle_ref: Option<AssetRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider_direction: Option<u8>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub slider_whole_numbers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_on: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_hv: Option<[bool; 2]>,
    /// Native UIScrollPanel cell stride, independent of the template artwork dimensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_cell_size: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_rows: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll_cols: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub char_limit: Option<i32>,
    #[serde(default)]
    pub is_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(bound(deserialize = "R: Deserialize<'de> + Default"))]
pub struct UiScriptBindingDto<R = AssetRef> {
    #[serde(default)]
    pub script_name: String,
    #[serde(default)]
    pub field_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_index: Option<usize>,
    #[serde(default)]
    pub target_name: String,
    #[serde(default)]
    pub target_go_ref: R,
    /// Controller owner path relative to the panel root; an empty string identifies the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_path: Option<String>,
    /// Exact target's hierarchy path relative to the panel root (not a name-based lookup).
    /// Duplicate sibling names can share a path; `target_go_ref` remains authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_go_ref: Option<AssetRef>,
    /// Distinguishes multiple controller components even when they share an owner GameObject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_component_ref: Option<AssetRef>,
}

/// One node in an extracted uGUI `RectTransform` hierarchy.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    default,
    bound(
        deserialize = "R: Deserialize<'de> + Default, V: Deserialize<'de> + From<[f32; 2]> + Default"
    )
)]
pub struct UiCanvasNode<R = AssetRef, V = [f32; 2]> {
    pub name: String,
    pub go_ref: R,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<crate::scene::ComponentData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect_ref: Option<AssetRef>,
    pub active_self: bool,
    pub active_in_hierarchy: bool,
    #[serde(default)]
    pub anchor_min: V,
    #[serde(default)]
    pub anchor_max: V,
    pub anchored_position: [f32; 2],
    #[serde(default)]
    pub size_delta: V,
    #[serde(default)]
    pub pivot: V,
    pub scale: [f32; 3],
    /// Local Z rotation in top-down canvas degrees (Unity's counter-clockwise angle negated).
    pub rotation_z_deg: f32,
    /// Cumulative top-down artwork rotation after ancestor transforms, separate from scale flips.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_rotation_z_deg: Option<f32>,
    /// Artwork rectangle before applying `canvas_rotation_z_deg`, centered in canvas space.
    /// Unlike `canvas_rect` (the world AABB), its dimensions retain the transformed axis lengths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_render_rect: Option<[f32; 4]>,
    /// Parent affine basis columns mapping native Unity anchored-position deltas into
    /// top-down canvas deltas, including ancestor rotation and signed scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_parent_basis: Option<[[f32; 2]; 2]>,
    /// Resolved rectangle `[x, y, width, height]` in top-down canvas coordinates.
    pub canvas_rect: [f32; 4],
    /// Resolved rectangle `[x, y, width, height]` relative to parent's top-left corner.
    pub local_rect: [f32; 4],
    pub flip_x: bool,
    pub flip_y: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_group_alpha: Option<f32>,
    #[serde(default)]
    pub ignore_parent_groups: bool,
    pub effective_alpha: f32,
    pub clips_children: bool,
    pub show_mask_graphic: bool,
    pub has_canvas: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_sorting_order: Option<i32>,
    pub graphic_enabled: bool,
    pub is_interactive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_props: Option<UiWidgetPropsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_group: Option<UiLayoutGroupDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_size_fitter: Option<UiContentSizeFitterDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_element: Option<UiLayoutElementDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio_fitter: Option<UiAspectRatioFitterDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphic: Option<UiGraphic>,
    #[serde(default)]
    pub children: Vec<UiCanvasNode<R, V>>,
}

impl<R: Default, V: From<[f32; 2]>> Default for UiCanvasNode<R, V> {
    fn default() -> Self {
        Self {
            name: String::new(),
            go_ref: R::default(),
            components: Vec::new(),
            rect_ref: None,
            active_self: true,
            active_in_hierarchy: true,
            anchor_min: [0.5, 0.5].into(),
            anchor_max: [0.5, 0.5].into(),
            anchored_position: [0.0, 0.0],
            size_delta: [100.0, 100.0].into(),
            pivot: [0.5, 0.5].into(),
            scale: [1.0, 1.0, 1.0],
            rotation_z_deg: 0.0,
            canvas_rotation_z_deg: None,
            canvas_render_rect: None,
            canvas_parent_basis: None,
            canvas_rect: [0.0; 4],
            local_rect: [0.0; 4],
            flip_x: false,
            flip_y: false,
            canvas_group_alpha: None,
            ignore_parent_groups: false,
            effective_alpha: 1.0,
            clips_children: false,
            show_mask_graphic: true,
            has_canvas: false,
            canvas_sorting_order: None,
            graphic_enabled: true,
            is_interactive: false,
            widget_kind: None,
            widget_props: None,
            layout_group: None,
            content_size_fitter: None,
            layout_element: None,
            aspect_ratio_fitter: None,
            graphic: None,
            children: Vec::new(),
        }
    }
}

/// Summary counts for quick UI validation and HUD reporting.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiCanvasStats {
    pub node_count: usize,
    pub active_node_count: usize,
    pub rect_transform_count: usize,
    pub canvas_renderer_count: usize,
    pub has_canvas_component: bool,
    pub graphic_count: usize,
    pub active_graphic_count: usize,
    pub image_count: usize,
    pub raw_image_count: usize,
    pub text_count: usize,
    pub interactive_count: usize,
    pub resolved_texture_count: usize,
    pub missing_texture_count: usize,
    pub truncated: bool,
}

/// Complete serializable representation of a Unity uGUI Canvas / panel prefab.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(bound(
    deserialize = "R: Deserialize<'de> + Default, V: Deserialize<'de> + From<[f32; 2]> + Default"
))]
pub struct UiCanvasDocument<R = AssetRef, V: From<[f32; 2]> = [f32; 2]> {
    #[serde(default = "legacy_version", deserialize_with = "read_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_files: BTreeMap<usize, String>,
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
    pub name: String,
    #[serde(default)]
    pub root_ref: AssetRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_ref: Option<AssetRef>,
    #[serde(default)]
    pub source_bundle: String,
    pub reference_width: f32,
    pub reference_height: f32,
    #[serde(default)]
    pub scale_mode: UiScaleMode,
    #[serde(default = "half")]
    pub match_width_or_height: f32,
    pub root: UiCanvasNode<R, V>,
    #[serde(default)]
    pub textures: Vec<UiTextureAssetMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script_bindings: Vec<UiScriptBindingDto<R>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<DecodedUiAnimationClip>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub stats: UiCanvasStats,
}

impl<R: Default, V: From<[f32; 2]>> Default for UiCanvasDocument<R, V> {
    fn default() -> Self {
        Self {
            schema_version: crate::SCHEMA_VERSION,
            source_files: BTreeMap::new(),
            extensions: BTreeMap::new(),
            name: String::new(),
            root_ref: AssetRef::default(),
            selected_ref: None,
            source_bundle: String::new(),
            reference_width: 0.,
            reference_height: 0.,
            scale_mode: UiScaleMode::default(),
            match_width_or_height: half(),
            root: UiCanvasNode::default(),
            textures: Vec::new(),
            script_bindings: Vec::new(),
            animations: Vec::new(),
            warnings: Vec::new(),
            stats: UiCanvasStats::default(),
        }
    }
}

impl<R, V: From<[f32; 2]>> UiCanvasDocument<R, V> {
    pub fn identity(&self, reference: AssetRef) -> Option<ObjectId> {
        let file = self.source_files.get(&reference.file_index).or_else(|| {
            (reference.file_index == self.root_ref.file_index).then_some(&self.source_bundle)
        })?;
        (!file.is_empty() && reference.path_id != 0).then(|| ObjectId::new(file, reference.path_id))
    }

    /// Returns `true` when the hierarchy contains enough uGUI structure to merit 2D Canvas preview.
    pub fn has_ui_content(&self) -> bool {
        let s = &self.stats;
        s.has_canvas_component
            || s.graphic_count > 0
            || s.interactive_count > 0
            || (s.rect_transform_count > 0
                && (s.canvas_renderer_count > 0
                    || s.node_count > 1
                    || self.root.has_particle_system()))
    }
}

impl<R, V> UiCanvasNode<R, V> {
    /// Whether this node or one below it has a `ParticleSystem`.
    pub fn has_particle_system(&self) -> bool {
        self.components.iter().any(|c| c.kind == "ParticleSystem")
            || self.children.iter().any(Self::has_particle_system)
    }
}
