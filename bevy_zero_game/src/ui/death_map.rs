//! The map on `DeathPanel`: the death spot and the bags and beds to come back at, on the art of
//! the big map. The tree's own map is not used: it opens on a fixed corner of one map.

use bevy::input::mouse::{AccumulatedMouseScroll, MouseScrollUnit};
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;

use crate::net::protocol::NetDeathInfo;
use crate::sim::ids::part_from_id;
use crate::ui::battle_map::{BattleMapState, MAP_BACKDROP, MAX_ZOOM, MIN_ZOOM, ZOOM_STEP, ZoomSlider};
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};
use crate::world_physics::BuildPieceKind;

/// A marker and what lies on it, and the death spot's, in the canvas units of the prefab.
const BACK: f32 = 50.0;
const FRONT: f32 = 63.0;
const DEAD_FRONT: f32 = 56.0;
/// [designed] How far past its edge the map may be pulled.
const PAN_MARGIN: f32 = 180.0;

const DEAD: [&str; 2] = ["ui/DeathPanel_map_di_2_2.png", "ui/DeathPanel_map_tb_sw.png"];

/// The back and the picture of a point's marker: `m_bed`, `m_bed_cding`, `m_bed_select` and the
/// three of `m_sleep` in the prefab.
fn marker_look(bed: bool, ready: bool, chosen: bool) -> [&'static str; 2] {
    const PALE: &str = "ui/DeathPanel_map_di_2_1.png";
    const FULL: &str = "ui/DeathPanel_map_di_2_2.png";
    let (back, front) = match (bed, chosen, ready) {
        (true, true, _) => (FULL, "ui/DeathPanel_2.png"),
        (true, false, true) => (PALE, "ui/DeathPanel_1.png"),
        (true, false, false) => (PALE, "ui/DeathPanel_3.png"),
        (false, true, _) => (FULL, "ui/DeathPanel_5.png"),
        (false, false, true) => (PALE, "ui/DeathPanel_4.png"),
        (false, false, false) => (FULL, "ui/DeathPanel_6.png"),
    };
    [back, front]
}

/// Where the map is looked at, on the node that shows it.
#[derive(Component, Clone, Copy)]
pub(super) struct View {
    pub(super) zoom: f32,
    pan: Vec2,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: MIN_ZOOM, pan: Vec2::ZERO }
    }
}

/// The parts of the map that change while it is open.
#[derive(Component)]
pub(super) struct DeathMap {
    canvas: Entity,
    slider: Option<ZoomSlider>,
    /// The back and the picture of each point's marker, in the order of the list.
    markers: Vec<[Entity; 2]>,
}

/// One picture of a marker, `size` wide about its middle.
fn picture(commands: &mut Commands, on: Entity, size: f32, path: &'static str, assets: &AssetServer) -> Entity {
    commands
        .spawn((
            ChildOf(on),
            Pickable::IGNORE,
            ImageNode::new(assets.load(path)),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Px(size),
                height: Val::Px(size),
                left: Val::Px(-size * 0.5),
                top: Val::Px(-size * 0.5),
                ..default()
            },
        ))
        .id()
}

/// A point of the map, to hang a marker's pictures on.
fn spot(commands: &mut Commands, canvas: Entity, map: &BattleMapState, pos: [f32; 3]) -> Entity {
    let uv = map.world_to_uv(Vec2::new(pos[0], pos[2]));
    commands
        .spawn((
            ChildOf(canvas),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(uv.x * 100.0),
                top: Val::Percent(uv.y * 100.0),
                ..default()
            },
        ))
        .id()
}

/// Draws the map into the panel's `m_map_scroll`. A marker clicked is its row clicked.
pub(super) fn spawn(
    commands: &mut Commands,
    bound: &BoundUiPanel,
    info: &NetDeathInfo,
    map: &BattleMapState,
    assets: &AssetServer,
    scale: f32,
    view: View,
) {
    let Some(viewport) = bound.first("m_map_scroll") else {
        return;
    };
    let canvas = commands
        .spawn((
            ChildOf(viewport),
            Pickable::IGNORE,
            Node { position_type: PositionType::Absolute, ..default() },
        ))
        .id();
    match &map.artwork {
        Some(art) => commands.entity(canvas).insert(ImageNode::new(art.clone())),
        None => commands.entity(canvas).insert(BackgroundColor(MAP_BACKDROP)),
    };
    let dead = spot(commands, canvas, map, info.pos);
    picture(commands, dead, BACK * scale, DEAD[0], assets);
    picture(commands, dead, DEAD_FRONT * scale, DEAD[1], assets);
    let mut markers = Vec::new();
    for (index, point) in info.respawns.iter().enumerate() {
        let at = spot(commands, canvas, map, point.pos);
        let [back, front] = marker_look(false, true, false);
        let back = picture(commands, at, BACK * scale, back, assets);
        let front = picture(commands, at, FRONT * scale, front, assets);
        markers.push([back, front]);
        // The back takes the clicks.
        commands.entity(back).insert(Pickable::default()).observe(
            move |click: On<PointerClick>, mut clicks: MessageWriter<BoundUiClick>| {
                clicks.write(BoundUiClick {
                    panel_name: super::death_panel::PANEL.to_owned(),
                    node_name: super::death_panel::toggle(index),
                    entity: click.entity,
                });
            },
        );
    }
    // The window takes the drags and the wheel; behind the art is the big map's backdrop.
    commands
        .entity(viewport)
        .insert((
            view,
            DeathMap { canvas, slider: ZoomSlider::of(bound), markers },
            Pickable::default(),
            Hovered::default(),
            BackgroundColor(MAP_BACKDROP),
        ))
        .observe(|drag: On<PointerDrag>, mut views: Query<&mut View>| {
            if let Ok(mut view) = views.get_mut(drag.entity) {
                view.pan += drag.delta;
            }
        });
}

/// Zooms by the wheel and the two buttons, keeps the map in the window and shows each point's
/// state.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    info: &NetDeathInfo,
    chosen: u32,
    buttons: &[String],
    scroll: &AccumulatedMouseScroll,
    assets: &AssetServer,
    maps: &mut Query<(&mut DeathMap, &mut View, &Hovered, &ComputedNode)>,
    nodes: &mut Query<&mut Node>,
    images: &mut Query<&mut ImageNode>,
) {
    for (mut map, mut view, hovered, computed) in maps {
        let mut step = 0.0;
        for name in buttons {
            match name.as_str() {
                "btn_up" => step += ZOOM_STEP,
                "btn_down" => step -= ZOOM_STEP,
                _ => {}
            }
        }
        if hovered.get() {
            step += scroll.delta.y * if scroll.unit == MouseScrollUnit::Line { 0.25 } else { 0.004 };
        }
        let window = computed.size() * computed.inverse_scale_factor;
        let zoom = (view.zoom + step).clamp(MIN_ZOOM, MAX_ZOOM);
        // The middle of the window stays where it is on the map.
        let pan = view.pan * (zoom / view.zoom);
        let side = window.y * zoom;
        let reach = ((Vec2::splat(side) - window) * 0.5).max(Vec2::ZERO) + Vec2::splat(PAN_MARGIN);
        (view.zoom, view.pan) = (zoom, pan.clamp(-reach, reach));
        if let Ok(mut node) = nodes.get_mut(map.canvas) {
            let place = (window - Vec2::splat(side)) * 0.5 + view.pan;
            let mut moved = node.clone();
            (moved.width, moved.height) = (Val::Px(side), Val::Px(side));
            (moved.left, moved.top) = (Val::Px(place.x), Val::Px(place.y));
            node.set_if_neq(moved);
        }
        if let Some(slider) = &mut map.slider {
            slider.show(view.zoom, nodes);
        }
        for (marker, point) in map.markers.iter().zip(&info.respawns) {
            let bed = part_from_id(point.part_id).is_some_and(|(kind, _)| kind == BuildPieceKind::Bed);
            let look = marker_look(bed, point.ready_secs == 0, point.structure_id == chosen);
            for (&entity, path) in marker.iter().zip(look) {
                let art = assets.load(path);
                if let Ok(mut image) = images.get_mut(entity)
                    && image.image != art
                {
                    image.image = art;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_follows_the_row_state() {
        let mut seen = std::collections::HashSet::new();
        let assets = crate::config::resolve_assets_root();
        for bed in [false, true] {
            for (ready, chosen) in [(true, false), (true, true), (false, false)] {
                let look = marker_look(bed, ready, chosen);
                assert!(seen.insert(look), "bed {bed}, ready {ready}, chosen {chosen} looks like another");
                for path in look.into_iter().chain(DEAD) {
                    assert!(assets.join(path).is_file(), "{path}");
                }
            }
        }
    }
}
