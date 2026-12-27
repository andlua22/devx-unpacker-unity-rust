//! Native UI for imported Canvas documents. Bound entities remain the hit targets.
use super::*;
use bevy::{
    picking::Pickable,
    ui::{Pressed, UiSystems},
    ui_widgets::Button,
};
use schema::ui::{UiGraphic, UiImageType, UiTextureAssetMeta};

/// Override the target camera's logical viewport size for a single Canvas.
#[derive(Component, Copy, Clone, Debug)]
pub struct CanvasViewport(pub Vec2);

/// Add after UnityRuntimePlugin for UI-only apps. Included in PresentationPlugin.
pub struct CanvasPresentationPlugin;
impl Plugin for CanvasPresentationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, attach.after(UnitySet::Load))
            .add_systems(PostUpdate, activity.before(UiSystems::Prepare))
            .add_systems(
                PostUpdate,
                resize
                    .after(UiSystems::Propagate)
                    .before(UiSystems::Content),
            )
            .add_observer(detach);
    }
}

#[derive(Component)]
struct Panel {
    size: Vec2,
    owns_node: bool,
}
#[derive(Component)]
struct Element {
    active: bool,
    scaled: bool,
    button: bool,
    art: Option<Artwork>,
}
#[derive(Clone, Copy)]
struct Artwork {
    frame: Entity,
    label: Option<Entity>,
    aspect: Option<f32>,
}

fn detach(remove: On<Remove<Canvas>>, panels: Query<&Panel>, mut commands: Commands) {
    if let Ok(panel) = panels.get(remove.entity) {
        let mut entity = commands.entity(remove.entity);
        entity.try_remove::<Panel>();
        if panel.owns_node {
            entity.try_remove::<(Node, Pickable)>();
        }
    }
}

// Traversal matches bind(), including disabled nodes and duplicate names.
fn walk(root: &UiPanelNodeDto) -> impl Iterator<Item = (&UiPanelNodeDto, Vec2)> {
    let mut stack = vec![(root, Vec2::ZERO)];
    std::iter::from_fn(move || {
        let (node, parent) = stack.pop()?;
        let origin = Vec2::new(node.canvas_rect[0], node.canvas_rect[1]);
        stack.extend(node.children.iter().rev().map(|child| (child, origin)));
        Some((node, parent))
    })
}

type NewPanel<'a> = (
    Entity,
    &'a Canvas,
    &'a CanvasNodes,
    Has<Node>,
    Option<&'a Panel>,
);
fn attach(
    mut commands: Commands,
    assets: Option<Res<AssetServer>>,
    panels: Query<NewPanel, Changed<CanvasNodes>>,
) {
    for (id, canvas, nodes, has_node, old) in &panels {
        let doc = &canvas.0;
        if !has_node {
            commands.entity(id).insert((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                Pickable::IGNORE,
            ));
        }
        commands.entity(id).insert(Panel {
            size: Vec2::ZERO,
            owns_node: !has_node || old.is_some_and(|p| p.owns_node),
        });
        let textures: HashMap<_, _> = doc.textures.iter().map(|t| (t.key.as_str(), t)).collect();
        for (&entity, (node, _)) in nodes.0.iter().zip(walk(&doc.root)) {
            let art = artwork(&mut commands, assets.as_deref(), &textures, node);
            let mut target = commands.entity(entity);
            target.insert((
                Node {
                    position_type: PositionType::Absolute,
                    overflow: if node.clips_children {
                        Overflow::clip()
                    } else {
                        Overflow::visible()
                    },
                    ..default()
                },
                Pickable::IGNORE,
                Element {
                    active: node.active_self,
                    scaled: node.scale[0].abs() > 0.0001 && node.scale[1].abs() > 0.0001,
                    button: node.is_interactive
                        && matches!(node.widget_kind.as_deref(), Some("Button" | "EmptyButton")),
                    art,
                },
            ));
            if let Some(order) = node.canvas_sorting_order {
                target.insert(GlobalZIndex(order));
            }
            if let Some(art) = art {
                // Draw behind the bound children. Only artwork gets the cumulative rotation.
                target.insert_child(0, art.frame);
            }
        }
    }
}

fn artwork(
    commands: &mut Commands,
    assets: Option<&AssetServer>,
    textures: &HashMap<&str, &UiTextureAssetMeta>,
    node: &UiPanelNodeDto,
) -> Option<Artwork> {
    let graphic = node.graphic.as_ref()?;
    if !node.graphic_enabled || (node.clips_children && !node.show_mask_graphic) {
        return None;
    }
    let tint =
        |[r, g, b, a]: [f32; 4]| Color::srgba(r, g, b, (a * node.effective_alpha).clamp(0., 1.));
    let mut style = Node {
        position_type: PositionType::Absolute,
        ..default()
    };
    let rotation = node.canvas_rotation_z_deg.unwrap_or(node.rotation_z_deg);
    let mut frame = commands.spawn((
        UiTransform::from_rotation(Rot2::degrees(rotation)),
        Pickable::IGNORE,
    ));
    let mut art = Artwork {
        frame: frame.id(),
        label: None,
        aspect: None,
    };
    match graphic {
        UiGraphic::Text {
            text,
            color,
            alignment,
            ..
        } => {
            style.align_items = match alignment.vertical_factor() {
                0.0 => AlignItems::FlexStart,
                1.0 => AlignItems::FlexEnd,
                _ => AlignItems::Center,
            };
            let justify = match alignment.horizontal_factor() {
                0.0 => Justify::Left,
                1.0 => Justify::Right,
                _ => Justify::Center,
            };
            frame.with_children(|parent| {
                art.label = Some(
                    parent
                        .spawn((
                            Text::new(text.clone()),
                            TextColor(tint(*color)),
                            TextLayout::justify(justify),
                            Node {
                                width: percent(100),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .id(),
                );
            });
        }
        UiGraphic::Image {
            color,
            texture_key,
            missing_texture,
            ..
        }
        | UiGraphic::RawImage {
            color,
            texture_key,
            missing_texture,
            ..
        } => {
            let texture = texture_key
                .as_deref()
                .and_then(|k| textures.get(k).copied());
            if let (Some(server), Some(texture)) = (assets, texture)
                && let Some(path) = &texture.asset_path
            {
                let mut image = ImageNode::new(server.load(path.clone())).with_color(tint(*color));
                image.flip_x = node.flip_x;
                image.flip_y = node.flip_y;
                image.image_mode = NodeImageMode::Stretch;
                let dims = Vec2::new(texture.width as f32, texture.height as f32);
                if let UiGraphic::Image {
                    image_type,
                    preserve_aspect,
                    border,
                    ..
                } = graphic
                {
                    if *preserve_aspect && dims.min_element() > 0. {
                        art.aspect = Some(dims.x / dims.y);
                    }
                    image.image_mode = match image_type {
                        UiImageType::Sliced if border.iter().any(|&v| v > 0.) => {
                            NodeImageMode::Sliced(TextureSlicer {
                                border: BorderRect {
                                    min_inset: Vec2::new(border[0], border[1]),
                                    max_inset: Vec2::new(border[2], border[3]),
                                },
                                ..default()
                            })
                        }
                        UiImageType::Tiled => NodeImageMode::Tiled {
                            tile_x: true,
                            tile_y: true,
                            stretch_value: 1.,
                        },
                        _ => NodeImageMode::Stretch,
                    };
                } else if let UiGraphic::RawImage {
                    uv_rect: [x, y, w, h],
                    ..
                } = graphic
                    && dims.min_element() > 0.
                    && *w != 0.
                    && *h != 0.
                {
                    // Unity UVs start at the bottom left. Bevy's source rect starts at the top left.
                    let a = Vec2::new(*x, 1. - y) * dims;
                    let b = Vec2::new(x + w, 1. - y - h) * dims;
                    image.rect = Some(Rect::from_corners(a, b));
                    image.flip_x ^= *w < 0.;
                    image.flip_y ^= *h < 0.;
                }
                frame.insert(image);
            } else if !missing_texture && texture_key.is_none() {
                frame.insert(BackgroundColor(tint(*color)));
            }
        }
    }
    frame.insert(style);
    Some(art)
}

// Process parents first so legacy nodes without an ObjectId also gate their descendants.
fn activity(
    mut commands: Commands,
    panels: Query<&CanvasNodes, With<Panel>>,
    elements: Query<(&Element, &ChildOf, Option<&GameObject>, Has<Button>)>,
    mut styles: Query<&mut Node>,
) {
    for nodes in &panels {
        for &id in &nodes.0 {
            let Ok((element, parent, go, button)) = elements.get(id) else {
                continue;
            };
            let visible = element.scaled
                && go.map_or(element.active, |go| go.active_in_hierarchy)
                && styles
                    .get(parent.parent())
                    .is_ok_and(|p| p.display != Display::None);
            let display = if visible {
                Display::Flex
            } else {
                Display::None
            };
            if let Ok(mut style) = styles.get_mut(id)
                && style.display != display
            {
                style.display = display;
            }
            if element.button && button != visible {
                if visible {
                    commands.entity(id).insert((Button, Pickable::default()));
                } else {
                    commands
                        .entity(id)
                        .try_remove::<(Button, Pressed)>()
                        .try_insert(Pickable::IGNORE);
                }
            }
        }
    }
}

fn position(style: &mut Node, [x, y, w, h]: [f32; 4], parent: Vec2, scale: f32) {
    style.left = px((x - parent.x) * scale);
    style.top = px((y - parent.y) * scale);
    style.width = px(w.max(0.) * scale);
    style.height = px(h.max(0.) * scale);
}

type LayoutPanel<'a> = (
    &'a Canvas,
    &'a CanvasNodes,
    &'a mut Panel,
    &'a ComputedUiRenderTargetInfo,
    Option<&'a CanvasViewport>,
);
fn resize(
    mut panels: Query<LayoutPanel>,
    mut elements: Query<(&mut RectTransform, &Element)>,
    mut styles: Query<&mut Node>,
    mut fonts: Query<&mut TextFont>,
) {
    for (canvas, nodes, mut panel, target, size) in &mut panels {
        let viewport = size.map_or_else(|| target.logical_size(), |s| s.0);
        if !viewport.is_finite() || viewport.min_element() <= 0. || panel.size == viewport {
            continue;
        }
        panel.size = viewport;
        let metrics = compute_panel_canvas_metrics(&canvas.0, viewport, true);
        let doc = reflow_panel_doc(&canvas.0, metrics.canvas_size);
        let scale = metrics.scale;
        let offset = (viewport - metrics.frame_size) * 0.5 / scale;
        for (&id, (node, mut parent)) in nodes.0.iter().zip(walk(&doc.root)) {
            let Ok((mut rect, element)) = elements.get_mut(id) else {
                continue;
            };
            rect.rect = node.canvas_rect;
            if id == nodes.0[0] {
                parent -= offset;
            }
            if let Ok(mut style) = styles.get_mut(id) {
                position(&mut style, node.canvas_rect, parent, scale);
            }
            let Some(art) = element.art else { continue };
            let mut bounds = node.canvas_render_rect.unwrap_or(node.canvas_rect);
            if let Some(aspect) = art.aspect {
                let w = bounds[2].min(bounds[3] * aspect);
                let h = w / aspect;
                bounds[0] += (bounds[2] - w) * 0.5;
                bounds[1] += (bounds[3] - h) * 0.5;
                bounds[2] = w;
                bounds[3] = h;
            }
            if let Ok(mut style) = styles.get_mut(art.frame) {
                position(
                    &mut style,
                    bounds,
                    Vec2::new(rect.rect[0], rect.rect[1]),
                    scale,
                );
            }
            if let Some(label) = art.label
                && let Ok(mut font) = fonts.get_mut(label)
                && let Some(UiGraphic::Text { font_size, .. }) = node.graphic
            {
                font.font_size = FontSize::Px((font_size * scale).max(1.));
            }
        }
    }
}
