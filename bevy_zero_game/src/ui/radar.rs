use bevy::prelude::*;

use crate::ingame::LocalArenaAvatar;
use crate::net::transport::NetClientState;
use crate::ui::battle_map::{BattleMapState, RADAR_VIEW_FRACTION};
use crate::ui::battle_map::landmarks::RadarLandmarkLayer;

#[derive(Component)]
pub(super) struct RadarBackground;

type RadarLayerFilter = (With<RadarLandmarkLayer>, Without<RadarBackground>);

fn radar_view(map: &BattleMapState, origin: Vec2) -> Rect {
    Rect::from_center_half_size(map.texture_uv(origin), Vec2::splat(0.5 * RADAR_VIEW_FRACTION))
}

fn layer_origin(view: Rect) -> Vec2 {
    -view.min / view.size()
}

fn visible_crop(view: Rect, size: Vec2) -> Option<(Rect, Rect)> {
    let clipped = view.intersect(Rect::from_corners(Vec2::ZERO, Vec2::ONE));
    if clipped.is_empty() { return None; }
    let texels = Rect::from_corners(clipped.min * size, clipped.max * size);
    let layout = Rect::from_corners((clipped.min - view.min) / view.size(), (clipped.max - view.min) / view.size());
    Some((texels, layout))
}

pub(super) fn update_background(
    map: Res<BattleMapState>,
    client: Res<NetClientState>,
    avatars: Query<&Transform, With<LocalArenaAvatar>>,
    mut backgrounds: Query<(&mut ImageNode, &mut Node, &mut Visibility), With<RadarBackground>>,
    mut landmarks: Query<(&mut Node, &mut Visibility), RadarLayerFilter>,
    images: Res<Assets<Image>>,
) {
    let Ok((mut image, mut node, mut visibility)) = backgrounds.single_mut() else { return; };
    let origin = avatars.single().ok().map(|pose| pose.translation.xz())
        .or_else(|| client.local_player_state().map(|player| Vec2::new(player.pos[0], player.pos[2])));
    let crop = origin.zip(images.get(&image.image)).and_then(|(origin, asset)| {
        let view = radar_view(&map, origin);
        visible_crop(view, asset.size().as_vec2()).map(|crop| (view, crop))
    });
    let Some((view, (texels, layout))) = crop else {
        visibility.set_if_neq(Visibility::Hidden);
        if let Ok((_, mut visible)) = landmarks.single_mut() { visible.set_if_neq(Visibility::Hidden); }
        return;
    };
    if let Ok((mut layer, mut visible)) = landmarks.single_mut() {
        let pos = layer_origin(view) * 100.0;
        let origin = (percent(pos.x), percent(pos.y));
        if (layer.left, layer.top) != origin { (layer.left, layer.top) = origin; }
        visible.set_if_neq(Visibility::Inherited);
    }
    if image.rect != Some(texels) { image.rect = Some(texels); }
    let (left, top, width, height) = (percent(layout.min.x * 100.0), percent(layout.min.y * 100.0),
        percent(layout.width() * 100.0), percent(layout.height() * 100.0));
    if (node.left, node.top, node.width, node.height) != (left, top, width, height) {
        (node.left, node.top, node.width, node.height) = (left, top, width, height);
    }
    visibility.set_if_neq(Visibility::Inherited);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_art_and_blips_agree_including_at_world_edges() {
        let size = Vec2::new(2048.0, 2048.0);
        for id in crate::world_physics::INSTALLED_PLAYABLE_MAP_IDS {
            let map = BattleMapState::for_map(id);
            for position in [Vec2::splat(0.5), Vec2::new(0.002, 0.998), Vec2::new(1.0, 0.0)] {
                let origin = map.uv_to_world(position);
                let view = radar_view(&map, origin);
                let (texels, layout) = visible_crop(view, size).unwrap();
                assert!(texels.min.cmpge(Vec2::ZERO).all() && texels.max.cmple(size).all());
                for texel in [texels.min, texels.center(), texels.max] {
                    let world = map.uv_to_world(texel / size);
                    let screen = layout.min + ((texel - texels.min) / texels.size()) * layout.size();
                    assert!(map.radar_offset(origin, world, 130.0).distance((screen - 0.5) * 260.0) < 0.002);
                    assert!(screen.distance(layer_origin(view) + (texel / size) / RADAR_VIEW_FRACTION) < 0.00002);
                }
            }
            assert!(visible_crop(radar_view(&map, map.uv_to_world(Vec2::splat(2.0))), size).is_none());
        }
    }
}
