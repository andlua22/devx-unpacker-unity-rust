//! The minimap's icons and coordinates and the compass maths.
//!
//! The original's minimap (`BattleMinimap`) shows no monsters, strangers, loot, other vehicles
//! or buildings but your own cabinet; only what is listed in [`Mark`] is drawn here, over the
//! resources nearby that the map settings switch on.

use bevy::picking::Pickable;
use bevy::prelude::*;

use crate::boss_vehicles::CoastalFreighterState;
use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave};
use crate::ingame::{ArenaSharedAssets, LocalArenaAvatar};
use crate::net::transport::NetClientState;
use crate::ui::battle_map::{BattleMapState, CustomMapMarker};
use crate::ui::map_resources::{DIE_POS_MINIMAP, ResourceGroup, death_places, resource_marks};
use crate::world_physics::{BuildPieceKind, EnemyKind};

/// `m_compassImage`: 1648 units for a full turn, seen through a window of 650.
const STRIP_WIDTH: f32 = 1648.0;
const WINDOW_WIDTH: f32 = 650.0;

/// cfg.Strings "({0},{1})".
const COORDINATE_STRING: i32 = 263;

/// Degrees clockwise from the top of the map, the strip's 北, of the way from `from` along `way`.
pub(super) fn heading_deg(map: &BattleMapState, from: Vec2, way: Vec2) -> f32 {
    map.radar_heading(from, from + way - from).as_degrees().rem_euclid(360.0)
}

/// The way the camera of that yaw looks, on the ground.
pub(super) fn camera_way(yaw: f32) -> Vec2 {
    Vec2::new(-yaw.sin(), -yaw.cos())
}

fn wrap180(degrees: f32) -> f32 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// Where the strip and its second copy start, from the window's left edge, so that the middle
/// of the window reads `heading` and the window has no blank part.
pub(super) fn strip_lefts(heading: f32) -> [f32; 2] {
    let offset = wrap180(heading) * STRIP_WIDTH / 360.0;
    let left = (WINDOW_WIDTH - STRIP_WIDTH) * 0.5 - offset;
    [left, left + STRIP_WIDTH.copysign(offset)]
}

/// How far from the middle of the compass a mark at `bearing` stands. [designed] One that is
/// out of the window stays at its edge.
pub(super) fn mark_offset(heading: f32, bearing: f32) -> f32 {
    let half = WINDOW_WIDTH * 0.5;
    (wrap180(bearing - heading) * STRIP_WIDTH / 360.0).clamp(-half, half)
}

/// The side of `m_main_tag` and its fellows, in the panel's units.
const RESOURCE_SIZE: f32 = 35.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    Cabinet,
    DeathBox,
    Freighter,
    Helicopter,
    LastDriven,
    Pin,
}

impl Mark {
    /// Its pictures from the bottom up, each with its size in the panel's units.
    fn pictures(self) -> &'static [(&'static str, [f32; 2])] {
        const BACKING: (&str, [f32; 2]) = ("ui/affine_2026_11_17/1BattlePanel_map_di_2_1.png", [35.0; 2]);
        match self {
            Self::Cabinet => &[BACKING, ("ui/affine_2026_11_17/1BattlePanel_map_lingdigui.png", [35.0; 2])],
            // `m_die_dropitem_pos`.
            Self::DeathBox => &[("ui/1BattlePanel_map_di_2_2.png", [50.0; 2]), ("ui/1BattlePanel_map_tb_sw.png", [70.0; 2])],
            Self::Freighter => &[BACKING, ("ui/affine_2026_11_17/1BattlePanel_map_huolun.png", [35.0; 2])],
            // cfg.MapImageCfg 2.
            Self::Helicopter => &[("ui/zj_wzzsj.png", [40.0; 2])],
            Self::LastDriven => &[("ui/affine_2026_11_17/1BattlePanel_zaiju_che.png", [60.0, 22.0])],
            Self::Pin => &[("ui/affine_2026_11_17/1BattlePanel_Map_huang.png", [28.8, 44.1])],
        }
    }

    /// A pin stands on its point; the others lie over theirs.
    fn lift(self) -> f32 {
        if self == Self::Pin { 0.5 } else { 0.0 }
    }
}

/// What the minimap marks, in the order it is drawn.
pub(super) fn marks(
    client: &NetClientState,
    pins: &[CustomMapMarker],
    freighter: Option<Vec2>,
    last_driven: Option<u16>,
    death_boxes: &[[f32; 2]],
) -> Vec<(Mark, Vec2)> {
    let me = client.local_player_id;
    let mut own: Vec<_> = client.structures.values()
        .filter(|part| part.kind == BuildPieceKind::TerritoryCabinet && Some(part.owner_id) == me)
        .collect();
    own.sort_by_key(|part| part.id);
    let mut marks: Vec<_> = own.iter().map(|part| (Mark::Cabinet, part.pos.xz())).collect();
    marks.extend(freighter.map(|at| (Mark::Freighter, at)));
    marks.extend(client.enemies.values()
        .filter(|enemy| enemy.kind == EnemyKind::BossHelicopter && enemy.hp > 0)
        .map(|enemy| (Mark::Helicopter, enemy.pos.xz())));
    marks.extend(last_driven.and_then(|id| client.vehicles.get(&id))
        .filter(|vehicle| Some(vehicle.driver_id) != me)
        .map(|vehicle| (Mark::LastDriven, vehicle.pos.xz())));
    marks.extend(death_boxes.iter().map(|&at| (Mark::DeathBox, Vec2::from_array(at))));
    marks.extend(pins.iter().map(|pin| (Mark::Pin, pin.world_xz)));
    marks
}

/// The layer the icons are drawn on, over the map's art.
#[derive(Component, Default)]
pub(super) struct MinimapLayer {
    scale: f32,
    /// The vehicle the player drove last.
    last_driven: Option<u16>,
}

#[derive(Component)]
pub(super) struct MinimapIcon;

#[derive(Component)]
pub(super) struct MinimapArrow;

/// `txt_coordinate` and `txt_posYInMap`.
#[derive(Component, Clone, Copy)]
pub(super) enum PlaceText {
    Coordinate,
    Height,
}

/// The icons' layer and the player's arrow with its cone, in the middle of `ditu`.
pub(super) fn spawn(commands: &mut Commands, ditu: Entity, assets: &AssetServer, scale: f32) {
    commands.spawn((ChildOf(ditu), MinimapLayer { scale, last_driven: None }, Pickable::IGNORE, Node {
        position_type: PositionType::Absolute, width: percent(100), height: percent(100), ..default()
    }));
    for (path, size) in [
        ("ui/affine_2026_11_17/1BattlePanel_zhixiang_fangxiang.png", Vec2::new(120.0, 104.0)),
        ("ui/affine_2026_11_17/1BattlePanel_zhixiang_1.png", Vec2::splat(80.0)),
    ] {
        let size = size * scale;
        commands.spawn((ChildOf(ditu), MinimapArrow, Pickable::IGNORE, ImageNode::new(assets.load(path)), Node {
            position_type: PositionType::Absolute, left: percent(50), top: percent(50),
            margin: UiRect { left: px(-size.x * 0.5), top: px(-size.y * 0.5), ..default() },
            width: px(size.x), height: px(size.y), ..default()
        }));
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn update_icons(
    mut commands: Commands,
    client: Res<NetClientState>,
    map: Option<Res<BattleMapState>>,
    freighter: Option<Res<CoastalFreighterState>>,
    shared: Option<Res<ArenaSharedAssets>>,
    profile: Res<PlayerProfileSave>,
    configs: Res<GameConfigs>,
    assets: Res<AssetServer>,
    avatar: Query<&Transform, With<LocalArenaAvatar>>,
    mut layers: Query<(Entity, &mut MinimapLayer, &ComputedNode, Option<&Children>)>,
    mut arrows: Query<&mut UiTransform, With<MinimapArrow>>,
    mut icons: Query<(&mut Node, &mut ImageNode), With<MinimapIcon>>,
) {
    let (Some(map), Some(local)) = (map, client.local_player_state()) else { return; };
    let Ok((layer_entity, mut layer, view, children)) = layers.single_mut() else { return; };
    let half = view.size() * (view.inverse_scale_factor() * 0.5);
    if half.min_element() <= 0.0 { return; }
    let (origin, forward) = avatar.single().map_or_else(
        |_| (Vec2::new(local.pos[0], local.pos[2]), Vec2::new(local.yaw.sin(), local.yaw.cos())),
        |pose| (pose.translation.xz(), (pose.rotation * Vec3::Z).xz()));
    let heading = map.radar_heading(origin, forward);
    for mut arrow in &mut arrows {
        arrow.rotation = heading;
    }
    if let Some(driven) = client.vehicles.values().find(|v| Some(v.driver_id) == client.local_player_id) {
        layer.last_driven = Some(driven.id);
    }

    let mut pictures = Vec::new();
    let mut put = |image: Handle<Image>, at: Vec2, size: [f32; 2], lift: f32| {
        let size = Vec2::from_array(size) * layer.scale;
        let corner = map.radar_offset(origin, at, 1.0) * half - size * Vec2::new(0.5, 0.5 + lift);
        if (corner + size).cmpgt(-half).all() && corner.cmplt(half).all() {
            pictures.push((image, corner + half, size));
        }
    };

    // The resources lie under the marks.
    if let Some(shared) = shared {
        let (wanted, images): (Vec<_>, Vec<_>) = ResourceGroup::ALL.into_iter()
            .flat_map(|group| group.ids().iter().map(move |&id| (group, id)))
            .filter(|&(group, id)| group.shown(&profile, id))
            .filter_map(|(group, id)| {
                Some(((group, id), assets.load::<Image>(group.picture(&configs, id)?)))
            })
            .unzip();
        for (index, at) in resource_marks(&client, &shared.base_nodes, map.map_id, origin, &wanted) {
            put(images[index].clone(), at, [RESOURCE_SIZE; 2], 0.0);
        }
    }
    let freighter = freighter.as_deref().filter(|f| f.active).map(|f| f.pos.xz());
    let death_boxes = death_places(&client, &profile, DIE_POS_MINIMAP);
    for (mark, at) in marks(&client, &map.markers, freighter, layer.last_driven, death_boxes) {
        for &(path, size) in mark.pictures() {
            put(assets.load(path), at, size, mark.lift());
        }
    }

    let children: Vec<Entity> = children.map(|c| c.iter().collect()).unwrap_or_default();
    for (index, (image, corner, size)) in pictures.iter().enumerate() {
        let node = Node {
            position_type: PositionType::Absolute, left: px(corner.x), top: px(corner.y),
            width: px(size.x), height: px(size.y), ..default()
        };
        let image = image.clone();
        if let Some(Ok((mut old, mut shown))) = children.get(index).map(|&child| icons.get_mut(child)) {
            old.set_if_neq(node);
            if shown.image != image { shown.image = image; }
        } else {
            commands.spawn((ChildOf(layer_entity), MinimapIcon, Pickable::IGNORE, ImageNode::new(image), node));
        }
    }
    for &child in children.iter().skip(pictures.len()) {
        if let Ok((mut node, _)) = icons.get_mut(child) && node.display != Display::None {
            node.display = Display::None;
        }
    }
}

/// The original's `(x,z)` and height: the world's metres from the map's corner, whose east is
/// our `-x`.
pub(super) fn coordinates(position: Vec3, offset: f32) -> (i32, i32, i32) {
    let offset = offset as i32;
    ((-position.x) as i32 + offset, position.z as i32 + offset, position.y as i32)
}

pub(super) fn update_place(
    client: Res<NetClientState>,
    map: Option<Res<BattleMapState>>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    avatar: Query<&Transform, With<LocalArenaAvatar>>,
    mut texts: Query<(&PlaceText, &mut Text)>,
) {
    let position = avatar.single().ok().map(|pose| pose.translation)
        .or_else(|| client.local_player_state().map(|player| Vec3::from_array(player.pos)));
    let (Some(map), Some(position)) = (map, position) else { return; };
    let offset = configs.battle_maps.iter().find(|row| row.id == map.map_id).map_or(0.0, |row| row.offset);
    let (x, z, y) = coordinates(position, offset);
    for (kind, mut text) in &mut texts {
        let next = match kind {
            PlaceText::Coordinate => configs.get_string(&l10n, COORDINATE_STRING, &[&x.to_string(), &z.to_string()]),
            PlaceText::Height => y.to_string(),
        };
        if text.0 != next { text.0 = next; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::NetPlayerState;
    use crate::net::transport::ServerWorld;
    use crate::sim::tables::GameTables;
    use crate::world_physics::{ReplicatedStructure, ReplicatedVehicle, VehicleKind};

    fn close(a: f32, b: f32) -> bool {
        wrap180(a - b).abs() < 0.01
    }

    #[test]
    fn compass_centre_reads_heading() {
        let map = BattleMapState::for_map(3);
        for (yaw, heading) in [(180.0_f32, 0.0), (90.0, 90.0), (0.0, 180.0), (270.0, 270.0)] {
            let read = heading_deg(&map, Vec2::ZERO, camera_way(yaw.to_radians()));
            assert!(close(read, heading), "yaw {yaw}: {read}");
            // The strip's middle, 北, shifted by the heading, is under the window's middle.
            let [left, _] = strip_lefts(read);
            let under = (WINDOW_WIDTH * 0.5 - left - STRIP_WIDTH * 0.5) * 360.0 / STRIP_WIDTH;
            assert!(close(under, heading), "yaw {yaw}: {under}");
        }
    }

    #[test]
    fn compass_strip_covers_the_window_at_every_heading() {
        for heading in 0..360 {
            let mut spans = strip_lefts(heading as f32).map(|left| (left, left + STRIP_WIDTH));
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(spans[0].0 <= 0.0 && spans[1].1 >= WINDOW_WIDTH, "{heading}: {spans:?}");
            assert!((spans[0].1 - spans[1].0).abs() < 0.01, "{heading}: {spans:?}");
        }
    }

    #[test]
    fn a_compass_mark_stands_at_the_strips_scale_and_stays_in_the_window() {
        assert_eq!(mark_offset(350.0, 350.0), 0.0);
        assert!((mark_offset(350.0, 20.0) - 30.0 * STRIP_WIDTH / 360.0).abs() < 0.01);
        assert_eq!(mark_offset(0.0, 170.0), 325.0);
        assert_eq!(mark_offset(0.0, 190.0), -325.0);
    }

    #[test]
    fn minimap_shows_no_zombies_loot_or_strangers() {
        let mut client = NetClientState::default();
        client.local_player_id = Some(1);
        client.visible_peers.insert(2, NetPlayerState {
            player_id: 2, pos: [1.0; 3], yaw: 0.0, anim_state: 0, flags: 0, held_item_id: 0,
        });
        for enemy in ServerWorld::new_for_map("minimap", 1).enemies {
            if enemy.kind != EnemyKind::BossHelicopter {
                client.enemies.insert(enemy.id, enemy);
            }
        }
        assert!(client.enemies.values().any(|enemy| enemy.hp > 0));
        client.loot_drops.insert(1, crate::sim::loot::field_sack(Vec3::ZERO));
        let jeep = VehicleKind::OffroadJeep.vehicle_cfg_id();
        let mut vehicle = ReplicatedVehicle::spawn(&GameTables::shared(), 7, jeep, Vec3::ZERO, 0.0).unwrap();
        vehicle.driver_id = 2;
        client.vehicles.insert(7, vehicle);
        let part = |id, owner_id, kind| ReplicatedStructure {
            id, owner_id, ..ReplicatedStructure::shape(kind, Vec3::ZERO, 0)
        };
        client.structures.insert(1, part(1, 2, BuildPieceKind::TerritoryCabinet));
        client.structures.insert(2, part(2, 1, BuildPieceKind::Foundation));
        client.structures.insert(3, part(3, 1, BuildPieceKind::Turret));
        assert_eq!(marks(&client, &[], None, None, &[]), []);

        // Your own cabinet and the vehicle you left are marked.
        client.structures.insert(4, part(4, 1, BuildPieceKind::TerritoryCabinet));
        let shown: Vec<_> = marks(&client, &[], Some(Vec2::ONE), Some(7), &[]).iter().map(|m| m.0).collect();
        assert_eq!(shown, [Mark::Cabinet, Mark::Freighter, Mark::LastDriven]);
    }

    #[test]
    fn coordinate_text_adds_the_offset() {
        assert_eq!(coordinates(Vec3::new(1180.7, 50.6, -1283.4), 5000.0), (3820, 3717, 50));
        assert_eq!(coordinates(Vec3::new(-1180.5, 50.6, 1283.6), 0.0), (1180, 1283, 50));
        // What the big map's two boxes take is what the minimap reads.
        let mut map = BattleMapState::for_map(3);
        map.coordinate_offset = 5000.0;
        assert_eq!(map.point_of_coordinates(3820.0, 3717.0), Vec2::new(1180.0, -1283.0));
    }
}
