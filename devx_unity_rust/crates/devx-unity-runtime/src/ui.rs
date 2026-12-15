use super::*;
use schema::{
    AssetRef,
    ui::{UiPanelDoc, UiPanelNodeDto, UiScaleMode, UiScriptBindingDto},
};

#[cfg(feature = "ui-presentation")]
mod native;
#[cfg(feature = "ui-presentation")]
pub use native::{CanvasPresentationPlugin, CanvasViewport};

pub fn resolve_binding(
    binding: &UiScriptBindingDto<Option<AssetRef>>,
    ids: &HashMap<AssetRef, Entity>,
    paths: &HashMap<String, Entity>,
    first: impl FnOnce(&str) -> Option<Entity>,
) -> Option<Entity> {
    // A skipped inactive target must never bind to a same-named sibling.
    if let Some(id) = binding.target_go_ref {
        ids.get(&id).copied()
    } else if let Some(path) = &binding.target_path {
        paths.get(path).copied()
    } else {
        first(&binding.target_name)
    }
}
#[derive(Component, Default)]
pub struct UiBindings(pub HashMap<(Option<AssetRef>, String, Option<usize>), Entity>);
#[derive(Component)]
pub struct Canvas(pub UiPanelDoc);
/// Document preorder, independent of Bevy child order and auxiliary artwork entities.
#[derive(Component)]
struct CanvasNodes(Vec<Entity>);
#[derive(Component)]
pub struct RectTransform {
    pub rect: [f32; 4],
    pub widget: Option<String>,
}
pub struct UiPlugin;
impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, bind.in_set(UnitySet::Load))
            .add_observer(unbind);
    }
}
fn unbind(remove: On<Remove<Canvas>>, mut commands: Commands, panels: Query<&CanvasNodes>) {
    if let Ok(old) = panels.get(remove.entity) {
        commands.entity(old.0[0]).try_despawn();
        commands
            .entity(remove.entity)
            .try_remove::<(CanvasNodes, UiBindings)>();
    }
}
fn bind(
    mut commands: Commands,
    panels: Query<(Entity, &Canvas, Option<&CanvasNodes>), Changed<Canvas>>,
) {
    for (entity, canvas, old) in &panels {
        if let Some(old) = old {
            commands.entity(old.0[0]).try_despawn();
        }
        let mut nodes = Vec::new();
        let mut ids = HashMap::new();
        let mut paths = HashMap::new();
        let mut names = HashMap::new();
        let mut slots = UiBindings::default();
        let mut stack = vec![(entity, &canvas.0.root, String::new())];
        while let Some((parent, node, path)) = stack.pop() {
            let mut spawned = commands.spawn((
                Name::new(node.name.clone()),
                ChildOf(parent),
                RectTransform {
                    rect: node.canvas_rect,
                    widget: node.widget_kind.clone(),
                },
            ));
            if let Some(r) = node.go_ref {
                ids.insert(r, spawned.id());
                if let Some(id) = canvas.0.identity(r) {
                    spawned.insert(GameObject {
                        id,
                        active_self: node.active_self,
                        active_in_hierarchy: false,
                    });
                }
            }
            let id = spawned.id();
            nodes.push(id);
            names.entry(node.name.clone()).or_insert(id);
            for child in node.children.iter().rev() {
                stack.push((
                    id,
                    child,
                    if path.is_empty() {
                        child.name.clone()
                    } else {
                        format!("{path}/{}", child.name)
                    },
                ))
            }
            paths.insert(path, id);
        }
        for b in &canvas.0.script_bindings {
            if let Some(target) = resolve_binding(b, &ids, &paths, |name| names.get(name).copied())
            {
                slots.0.insert(
                    (b.owner_component_ref, b.field_name.clone(), b.slot_index),
                    target,
                );
            }
        }
        commands.entity(entity).insert((slots, CanvasNodes(nodes)));
    }
}
/// Unity CanvasScaler result: physical viewport and its corresponding logical canvas dimensions.
#[derive(Debug, Clone, Copy)]
pub struct UiPanelCanvasMetrics {
    pub scale: f32,
    pub canvas_size: Vec2,
    pub frame_size: Vec2,
}

pub fn compute_panel_canvas_metrics(
    doc: &UiPanelDoc,
    viewport: Vec2,
    fullscreen: bool,
) -> UiPanelCanvasMetrics {
    let reference = Vec2::new(
        doc.reference_width.max(64.0),
        doc.reference_height.max(64.0),
    );
    if fullscreen && doc.scale_mode == UiScaleMode::ScaleWithScreenSize {
        let viewport = viewport.max(Vec2::ONE);
        let ratios = viewport / reference;
        let matched = doc.match_width_or_height.clamp(0.0, 1.0);
        let scale = (ratios.x.ln() * (1.0 - matched) + ratios.y.ln() * matched).exp();
        UiPanelCanvasMetrics {
            scale,
            canvas_size: viewport / scale,
            frame_size: viewport,
        }
    } else {
        let scale = compute_panel_fit_scale(reference.x, reference.y, viewport, fullscreen);
        UiPanelCanvasMetrics {
            scale,
            canvas_size: reference,
            frame_size: reference * scale,
        }
    }
}

#[derive(Clone, Copy)]
struct CanvasAffine {
    origin: Vec2,
    x: Vec2,
    y: Vec2,
}

impl CanvasAffine {
    fn point(self, point: Vec2) -> Vec2 {
        self.origin + self.x * point.x + self.y * point.y
    }
}

/// Reflows exported rectangles from their solved baseline, retaining layout-group and template edits.
/// Only the parent-size contribution of native anchors changes; affine artwork stays in bind geometry.
pub fn reflow_panel_doc(source: &UiPanelDoc, canvas_size: Vec2) -> UiPanelDoc {
    let mut doc = source.clone();
    let reference = Vec2::new(source.reference_width, source.reference_height);
    let identity = CanvasAffine {
        origin: Vec2::ZERO,
        x: Vec2::X,
        y: Vec2::Y,
    };
    reflow_canvas_node(
        &source.root,
        &mut doc.root,
        reference,
        canvas_size,
        identity,
        identity,
        reference.y,
        canvas_size.y,
    );
    doc.reference_width = canvas_size.x;
    doc.reference_height = canvas_size.y;
    doc
}

#[allow(clippy::too_many_arguments)]
fn reflow_canvas_node(
    source: &UiPanelNodeDto,
    target: &mut UiPanelNodeDto,
    source_parent_size: Vec2,
    target_parent_size: Vec2,
    source_parent: CanvasAffine,
    target_parent: CanvasAffine,
    source_canvas_h: f32,
    target_canvas_h: f32,
) {
    let Some((anchor_min, anchor_max, pivot)) = source
        .anchor_min
        .zip(source.anchor_max)
        .zip(source.pivot)
        .map(|((min, max), pivot)| (min, max, pivot))
    else {
        return;
    };
    let (sin, cos) = (-source.rotation_z_deg).to_radians().sin_cos();
    let local_x = Vec2::new(cos, sin) * source.scale[0];
    let local_y = Vec2::new(-sin, cos) * source.scale[1];
    let source_x = source_parent.x * local_x.x + source_parent.y * local_x.y;
    let source_y = source_parent.x * local_y.x + source_parent.y * local_y.y;
    let parent_basis = Mat2::from_cols(source_parent.x, source_parent.y);
    if source_x.length_squared() < 1e-10
        || source_y.length_squared() < 1e-10
        || parent_basis.determinant().abs() < 1e-10
    {
        return;
    }
    let art = source.canvas_render_rect.unwrap_or(source.canvas_rect);
    let source_size = Vec2::new(art[2] / source_x.length(), art[3] / source_y.length());
    let pivot = Vec2::from_array(pivot);
    let center = Vec2::new(
        art[0] + art[2] * 0.5,
        source_canvas_h - art[1] - art[3] * 0.5,
    );
    let local_center = parent_basis.inverse() * (center - source_parent.origin);
    let source_pivot = local_center
        - local_x * (source_size.x * (0.5 - pivot.x))
        - local_y * (source_size.y * (0.5 - pivot.y));
    let source_origin = source_pivot - source_size * pivot;
    let delta = target_parent_size - source_parent_size;
    let anchor_min = Vec2::from_array(anchor_min);
    let anchor_max = Vec2::from_array(anchor_max);
    let target_size = (source_size + (anchor_max - anchor_min) * delta).max(Vec2::ZERO);
    let target_origin = source_origin + anchor_min * delta;
    let target_x = target_parent.x * local_x.x + target_parent.y * local_x.y;
    let target_y = target_parent.x * local_y.x + target_parent.y * local_y.y;
    let target_pivot = target_parent.point(target_origin + target_size * pivot);
    let source_map = CanvasAffine {
        origin: source_parent.point(source_pivot)
            - source_x * (source_size.x * pivot.x)
            - source_y * (source_size.y * pivot.y),
        x: source_x,
        y: source_y,
    };
    let target_map = CanvasAffine {
        origin: target_pivot
            - target_x * (target_size.x * pivot.x)
            - target_y * (target_size.y * pivot.y),
        x: target_x,
        y: target_y,
    };
    let corners = [
        Vec2::ZERO,
        Vec2::new(target_size.x, 0.0),
        Vec2::new(0.0, target_size.y),
        target_size,
    ]
    .map(|point| target_map.point(point));
    let minimum = corners
        .into_iter()
        .fold(Vec2::splat(f32::INFINITY), Vec2::min);
    let maximum = corners
        .into_iter()
        .fold(Vec2::splat(f32::NEG_INFINITY), Vec2::max);
    target.canvas_rect = [
        minimum.x,
        target_canvas_h - maximum.y,
        maximum.x - minimum.x,
        maximum.y - minimum.y,
    ];
    let center = target_map.point(target_size * 0.5);
    let render_size = Vec2::new(
        target_size.x * target_x.length(),
        target_size.y * target_y.length(),
    );
    target.canvas_render_rect = Some([
        center.x - render_size.x * 0.5,
        target_canvas_h - center.y - render_size.y * 0.5,
        render_size.x,
        render_size.y,
    ]);
    target.canvas_parent_basis = Some([
        [target_parent.x.x, -target_parent.x.y],
        [target_parent.y.x, -target_parent.y.y],
    ]);
    for (source_child, target_child) in source.children.iter().zip(&mut target.children) {
        reflow_canvas_node(
            source_child,
            target_child,
            source_size,
            target_size,
            source_map,
            target_map,
            source_canvas_h,
            target_canvas_h,
        );
    }
}

/// Computes uniform aspect-fit scale factor for a panel inside the game window.
pub fn compute_panel_fit_scale(ref_w: f32, ref_h: f32, win_size: Vec2, fullscreen: bool) -> f32 {
    if fullscreen {
        return (win_size.x / ref_w.max(1.0))
            .min(win_size.y / ref_h.max(1.0))
            .clamp(0.25, 2.5);
    }
    let avail_w = (win_size.x - 40.0).max(200.0);
    let avail_h = (win_size.y - 170.0).max(160.0);
    (avail_w / ref_w.max(1.0))
        .min(avail_h / ref_h.max(1.0))
        .clamp(0.1, 2.5)
}
