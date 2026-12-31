use bevy::prelude::*;

use crate::ingame::LocalArenaAvatar;
use crate::net::transport::NetClientState;
use crate::ui::battle_map::{BattleMapState, RADAR_VIEW_FRACTION};

#[derive(Component)]
pub(super) struct RadarBackground;

/// The minimap shows its own copy of the art, with the captions painted out.
#[derive(Component)]
pub(super) struct CaptionsPainted;

/// The base map, whose art has the names of its places and their icons in the picture. The
/// minimap shows the art at twice its size, so one name filled it. The other maps have their
/// names in `cfg.MapIconCfg`, which only the big map draws.
const CAPTIONED_MAP: i32 = 3;
/// The width of the art the rectangles are measured on.
const CAPTIONS_ART_WIDTH: u32 = 2048;
/// [designed] Left, top, width and height of each name in `map_map_jd_yw`.
const CAPTIONS: [[u32; 4]; 27] = [
    [423, 602, 296, 40], [743, 706, 150, 36], [423, 772, 170, 36], [682, 816, 286, 38],
    [536, 1038, 208, 38], [779, 1056, 170, 36], [1292, 441, 294, 48], [1666, 435, 144, 36],
    [1276, 550, 222, 40], [1139, 625, 98, 34], [1448, 644, 170, 34], [1652, 666, 180, 36],
    [1216, 897, 257, 39], [619, 1249, 98, 34], [366, 1308, 164, 38], [465, 1410, 183, 47],
    [752, 1446, 116, 46], [484, 1599, 221, 37], [815, 1698, 197, 39], [1737, 998, 286, 38],
    [1549, 1085, 151, 35], [1177, 1142, 196, 39], [1393, 1321, 244, 46], [1091, 1339, 151, 36],
    [1689, 1477, 170, 35], [1353, 1580, 100, 36], [1032, 1618, 312, 42],
];

/// The names a road runs through, by their left and top in [`CAPTIONS`].
const BY_A_ROAD: [[u32; 2]; 4] = [[423, 772], [536, 1038], [1448, 644], [1549, 1085]];

/// [designed] Middle and radius of the round icons beside some names, whose dark disc goes whole.
const ICONS: [[u32; 3]; 4] = [[622, 1433, 23], [845, 1468, 23], [1559, 463, 23], [1613, 1343, 23]];

/// Fills the light letters of each rectangle and their dark rims, and each disc whole, from the
/// pixels around them. `data` is RGBA.
fn paint_out(data: &mut [u8], width: u32, height: u32, rects: &[[u32; 4]], discs: &[[u32; 3]]) {
    /// How far round a light pixel is taken with it.
    const RIM: i32 = 4;
    let scale = |v: u32| (v * width + CAPTIONS_ART_WIDTH / 2) / CAPTIONS_ART_WIDTH;
    let at = |x: u32, y: u32| (y * width + x) as usize * 4;
    let lightness = |data: &[u8], x: u32, y: u32| {
        let pixel = &data[at(x, y)..at(x, y) + 3];
        pixel.iter().copied().map(i32::from).max().unwrap_or(0)
    };
    let boxes = rects.iter().map(|&rect| (rect, None))
        .chain(discs.iter().map(|&[x, y, r]| ([x - r - 1, y - r - 1, 2 * r + 2, 2 * r + 2], Some(r))));
    for ([x, y, w, h], disc) in boxes {
        let by_a_road = disc.is_none() && BY_A_ROAD.contains(&[x, y]);
        // Room for the tails of y and g, which must not reach a road's edge.
        let tails = if by_a_road { 6 } else { 0 };
        let (y, h) = (y - tails, h + 2 * tails);
        let (left, top) = (scale(x).min(width), scale(y).min(height));
        let (right, bottom) = (scale(x + w).min(width), scale(y + h).min(height));
        let (w, h) = (right.saturating_sub(left) as i32, bottom.saturating_sub(top) as i32);
        if w == 0 || h == 0 {
            continue;
        }
        let mut edge: Vec<i32> = (left..right)
            .flat_map(|x| [lightness(data, x, top), lightness(data, x, bottom - 1)])
            .collect();
        edge.sort_unstable();
        // Letters are far lighter than the ground along the rectangle's edge.
        let letter = edge[edge.len() / 2] + 40;
        let light: Vec<bool> = (0..h)
            .flat_map(|py| (0..w).map(move |px| (left + px as u32, top + py as u32)))
            .map(|(x, y)| lightness(data, x, y) > letter)
            .collect();
        // A letter has its dark rim all round. Where a road runs through, what is light and runs
        // out of the rectangle is the road, and stays.
        let mut ground = vec![false; light.len()];
        let mut open: Vec<(i32, i32)> = if by_a_road {
            (0..w).flat_map(|px| [(px, 0), (px, h - 1)])
                .chain((0..h).flat_map(|py| [(0, py), (w - 1, py)]))
                .collect()
        } else {
            Vec::new()
        };
        while let Some((px, py)) = open.pop() {
            let inside = (0..w).contains(&px) && (0..h).contains(&py);
            if inside && light[(py * w + px) as usize] && !ground[(py * w + px) as usize] {
                ground[(py * w + px) as usize] = true;
                open.extend([(px - 1, py), (px + 1, py), (px, py - 1), (px, py + 1)]);
            }
        }
        let mut unknown = vec![false; (w * h) as usize];
        for py in 0..h {
            for px in 0..w {
                if let Some(r) = disc {
                    let (dx, dy) = (px - w / 2, py - h / 2);
                    unknown[(py * w + px) as usize] = dx * dx + dy * dy <= (scale(r) * scale(r)) as i32;
                } else if light[(py * w + px) as usize] && !ground[(py * w + px) as usize] {
                    for dy in -RIM..=RIM {
                        for dx in -RIM..=RIM {
                            let (nx, ny) = (px + dx, py + dy);
                            if (0..w).contains(&nx) && (0..h).contains(&ny) && !ground[(ny * w + nx) as usize] {
                                unknown[(ny * w + nx) as usize] = true;
                            }
                        }
                    }
                }
            }
        }
        // From the known pixels inwards, a ring at a time.
        loop {
            let mut filled = Vec::new();
            for py in 0..h {
                for px in 0..w {
                    if !unknown[(py * w + px) as usize] {
                        continue;
                    }
                    let (mut sum, mut count) = ([0_u32; 3], 0);
                    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)] {
                        let (nx, ny) = (px + dx, py + dy);
                        let (gx, gy) = (left as i32 + nx, top as i32 + ny);
                        let inside = (0..w).contains(&nx) && (0..h).contains(&ny);
                        if gx < 0 || gy < 0 || gx >= width as i32 || gy >= height as i32
                            || inside && unknown[(ny * w + nx) as usize]
                        {
                            continue;
                        }
                        let pixel = at(gx as u32, gy as u32);
                        for (channel, total) in sum.iter_mut().enumerate() {
                            *total += u32::from(data[pixel + channel]);
                        }
                        count += 1;
                    }
                    if count > 0 {
                        filled.push((px, py, sum.map(|total| (total / count) as u8)));
                    }
                }
            }
            if filled.is_empty() {
                break;
            }
            for (px, py, colour) in filled {
                unknown[(py * w + px) as usize] = false;
                let pixel = at(left + px as u32, top + py as u32);
                data[pixel..pixel + 3].copy_from_slice(&colour);
            }
        }
    }
}

#[allow(clippy::type_complexity)]
pub(super) fn paint_out_captions(
    mut commands: Commands,
    map: Res<BattleMapState>,
    mut backgrounds: Query<(Entity, &mut ImageNode), (With<RadarBackground>, Without<CaptionsPainted>)>,
    mut images: ResMut<Assets<Image>>,
) {
    if map.map_id != CAPTIONED_MAP {
        return;
    }
    let Ok((entity, mut node)) = backgrounds.single_mut() else { return; };
    let Some(mut art) = images.get(&node.image).cloned() else { return; };
    let size = art.size();
    if let Some(data) = art.data.as_mut().filter(|data| data.len() == (size.x * size.y * 4) as usize) {
        paint_out(data, size.x, size.y, &CAPTIONS, &ICONS);
        node.image = images.add(art);
    } else {
        warn!("The minimap's art is not RGBA; its captions stay");
    }
    commands.entity(entity).insert(CaptionsPainted);
}

fn radar_view(map: &BattleMapState, origin: Vec2) -> Rect {
    Rect::from_center_half_size(map.texture_uv(origin), Vec2::splat(0.5 * RADAR_VIEW_FRACTION))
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
    images: Res<Assets<Image>>,
) {
    let Ok((mut image, mut node, mut visibility)) = backgrounds.single_mut() else { return; };
    let origin = avatars.single().ok().map(|pose| pose.translation.xz())
        .or_else(|| client.local_player_state().map(|player| Vec2::new(player.pos[0], player.pos[2])));
    let crop = origin.zip(images.get(&image.image)).and_then(|(origin, asset)| {
        visible_crop(radar_view(&map, origin), asset.size().as_vec2())
    });
    let Some((texels, layout)) = crop else {
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };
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
    fn a_name_is_painted_out_and_the_road_through_it_is_left() {
        let (width, height) = (CAPTIONS_ART_WIDTH, 1100_u32);
        let ground = [60_u8, 80, 40, 255];
        let mut data: Vec<u8> = ground.repeat((width * height) as usize);
        let at = |x: u32, y: u32| (y * width + x) as usize * 4;
        let [left, top] = BY_A_ROAD[1];
        for x in left + 40..left + 80 {
            data[at(x, top + 18)..][..4].copy_from_slice(&[230, 230, 230, 255]);
            data[at(x, top + 21)..][..4].copy_from_slice(&[10, 10, 10, 255]);
        }
        let road = left + 120;
        for y in 0..height {
            data[at(road, y)..][..4].copy_from_slice(&[200, 190, 170, 255]);
        }
        data[at(2, 2)..][..4].copy_from_slice(&[250, 210, 60, 255]);
        paint_out(&mut data, width, height, &[[left, top, 160, 40]], &[]);
        for y in top..top + 40 {
            for x in left..left + 100 {
                assert_eq!(data[at(x, y)..][..4], ground, "{x},{y}");
            }
            assert_eq!(data[at(road, y)..][..4], [200, 190, 170, 255]);
        }
        // Outside the rectangle nothing changes.
        assert_eq!(data[at(2, 2)], 250);
    }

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
                }
            }
            assert!(visible_crop(radar_view(&map, map.uv_to_world(Vec2::splat(2.0))), size).is_none());
        }
    }
}
