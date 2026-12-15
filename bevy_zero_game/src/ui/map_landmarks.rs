use std::path::Path;

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource, FontStyle, FontWeight};
use bevy::ui::Val2;

use super::{BattleMapState, MapView, RADAR_VIEW_FRACTION};
use crate::config::{DecodedOcFile, LocalizationDb, MapIconCfgEntry};

const NATIVE_CANVAS: f32 = 8640.0;
const RADAR_WIDTH: f32 = 260.0 / RADAR_VIEW_FRACTION;
const RADAR_LABEL_CAP: f32 = 18.0;
const RADAR_SPRITE_CAP: f32 = 24.0;

#[derive(serde::Deserialize)]
pub(super) struct LandmarkSource {
    table: String,
    atlas: String,
}

impl LandmarkSource {
    pub(super) fn load(&self, root: &Path, map_id: i32, lite: &[MapIconCfgEntry], l10n: &LocalizationDb) -> Vec<Landmark> {
        let external;
        let rows = if self.table == "config/cfg.MapIconCfg.json" {
            lite
        } else {
            let table = std::fs::read(root.join(&self.table)).and_then(|bytes| {
                serde_json::from_slice::<DecodedOcFile<MapIconCfgEntry>>(&bytes).map_err(std::io::Error::other)
            });
            match table {
                Ok(table) => external = table.records,
                Err(err) => { warn!(map_id, table = self.table, %err, "Cannot load map landmarks"); return Vec::new(); }
            }
            &external
        };
        rows.iter().filter(|row| row.map_id == map_id)
            .filter_map(|row| Landmark::from_row(row, &self.atlas, l10n)).collect()
    }
}

pub(in crate::ui) struct Landmark {
    pub(super) uv: Vec2,
    graphic: Graphic,
    visible_scale: [f32; 2],
}

enum Graphic {
    Label { text: String, size: f32, color: Color, style: i32 },
    Sprite { path: String, size: Vec2 },
}

impl Landmark {
    fn from_row(row: &MapIconCfgEntry, atlas: &str, l10n: &LocalizationDb) -> Option<Self> {
        let pos = if l10n.selected_lang_index >= 0 && row.pos2.len() == 2 { &row.pos2 } else { &row.pos1 };
        let &[east, north] = pos.as_slice() else { return None; };
        let uv = Vec2::splat(0.5) + Vec2::new(east, -north) / NATIVE_CANVAS;
        let graphic = match row.icon_type {
            1 if !row.image.is_empty() => Graphic::Sprite {
                path: format!("{atlas}/{}.png", row.image), size: Vec2::new(row.width, row.height),
            },
            2 if !row.text.is_empty() => Graphic::Label {
                text: l10n.localized_value(&row.languages).unwrap_or_else(|| l10n.tr(&row.text)).to_owned(),
                size: row.font_size, style: row.font_style,
                color: Srgba::hex(&row.color).map(Color::from).unwrap_or(Color::WHITE),
            },
            _ => return None,
        };
        Some(Self { uv, graphic, visible_scale: row.visible_scale.as_slice().try_into().unwrap_or([0.01, 1.01]) })
    }
}

#[derive(Component)]
pub(in crate::ui) struct RadarLandmarkLayer;

#[derive(Component)]
pub(crate) struct LandmarkLayer(pub(crate) MapView);

#[derive(Component)]
pub(super) struct MapPoi {
    range: [f32; 2],
    font_size: f32,
}

fn design_scale(view: MapView, zoom: f32) -> f32 {
    match view {
        MapView::Tactical => 1080.0 * zoom / NATIVE_CANVAS,
        MapView::Radar => RADAR_WIDTH / NATIVE_CANVAS,
    }
}

pub(in crate::ui) fn spawn_layer(commands: &mut Commands, parent: Entity, view: MapView, marks: &[Landmark], assets: &AssetServer) {
    if marks.is_empty() { return; }
    let extent = if view == MapView::Radar { 100.0 / RADAR_VIEW_FRACTION } else { 100.0 };
    let mut layer = commands.spawn((ChildOf(parent), LandmarkLayer(view), Pickable::IGNORE, Node {
        position_type: PositionType::Absolute, left: px(0), top: px(0), width: percent(extent),
        height: percent(extent), overflow: Overflow::clip(), ..default()
    }));
    if view == MapView::Radar { layer.insert((RadarLandmarkLayer, Visibility::Hidden)); }
    layer.with_children(|children| {
        for mark in marks {
            let node = Node {
                position_type: PositionType::Absolute, left: percent(mark.uv.x * 100.0), top: percent(mark.uv.y * 100.0), ..default()
            };
            let centered = UiTransform::from_translation(Val2::percent(-50, -50));
            let mut poi = MapPoi { range: mark.visible_scale, font_size: 0.0 };
            match &mark.graphic {
                Graphic::Label { text, size, color, style } => {
                    poi.font_size = *size;
                    children.spawn((poi, Pickable::IGNORE, centered, node, Text::new(text.clone()),
                        TextLayout::justify(Justify::Center).with_no_wrap(), TextColor(*color),
                        TextShadow { offset: Vec2::splat(1.25), color: Color::BLACK },
                        TextFont { font: FontSource::sans_serif(),
                            weight: if matches!(style, 2 | 4) { FontWeight::BOLD } else { FontWeight::NORMAL },
                            style: if matches!(style, 3 | 4) { FontStyle::Italic } else { FontStyle::Normal }, ..default() }));
                }
                Graphic::Sprite { path, size } => {
                    let mut extent = *size * (100.0 / NATIVE_CANVAS);
                    if view == MapView::Radar {
                        extent *= (RADAR_SPRITE_CAP / (size.max_element() * design_scale(view, 1.0))).min(1.0);
                    }
                    children.spawn((poi, Pickable::IGNORE, centered, ImageNode::new(assets.load(path.clone())),
                        Node { width: percent(extent.x), height: percent(extent.y), ..node }));
                }
            }
        }
    });
}

pub(super) fn sync_landmarks(
    map: Res<BattleMapState>,
    layers: Query<(&LandmarkLayer, &ComputedNode)>,
    mut marks: Query<(&MapPoi, &ChildOf, &mut Node, Option<&mut TextFont>)>,
) {
    for (poi, parent, mut node, font) in &mut marks {
        let Ok((layer, canvas)) = layers.get(parent.parent()) else { continue; };
        if layer.0 == MapView::Tactical && !map.open { continue; }
        let factor = design_scale(layer.0, map.zoom);
        let display = if (poi.range[0]..=poi.range[1]).contains(&factor) { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if display == Display::Flex && let Some(mut font) = font && !canvas.is_empty() {
            let width = canvas.size().x * canvas.inverse_scale_factor();
            let mut pixels = width * poi.font_size / NATIVE_CANVAS;
            if layer.0 == MapView::Radar { pixels = pixels.min(width * RADAR_LABEL_CAP / RADAR_WIDTH); }
            let size = FontSize::Px(pixels.round().max(8.0));
            if font.font_size != size { font.font_size = size; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_small_configs_for_tests, resolve_assets_root};
    use crate::ui::battle_map::installed_art;
    use crate::ui::panel_loader::{find_panel_node_dto, load_ui_panel_doc};

    #[test]
    fn localized_positions_use_the_centered_prefab_canvas_not_world_meters() {
        let doc = load_ui_panel_doc("ui_panels/BattleMapPanel.json").unwrap();
        assert_eq!(find_panel_node_dto(&doc.root, "m_Map").unwrap().size_delta, Some([NATIVE_CANVAS; 2]));
        let row = MapIconCfgEntry { icon_type: 2, text: "矿场".into(), pos1: vec![-4320., 4320.],
            pos2: vec![2160., 1080.], color: "#BE42C9C8".into(), font_style: 2, ..default() };
        let mut l10n = LocalizationDb { selected_lang_index: -1, ..default() };
        l10n.by_key.insert(row.text.clone(), vec!["Mine".into()]);
        assert_eq!(Landmark::from_row(&row, "", &l10n).unwrap().uv, Vec2::ZERO);
        l10n.selected_lang_index = 8;
        let mark = Landmark::from_row(&row, "", &l10n).unwrap();
        assert_eq!(mark.uv, Vec2::new(0.75, 0.375));
        let Graphic::Label { text, color, style, .. } = mark.graphic else { panic!("not a label") };
        assert_eq!((text.as_str(), style, color), ("Mine", 2, Color::srgba_u8(190, 66, 201, 200)));
    }

    #[test]
    fn installed_landmarks_match_the_edition_and_atlas_without_duplicate_mode_icons() {
        let root = resolve_assets_root();
        let configs = load_small_configs_for_tests();
        let l10n = LocalizationDb { selected_lang_index: -1, ..default() };
        for (id, expected_labels, expected_sprites) in [(1, 42, 38), (2, 30, 10), (5, 49, 35)] {
            let map = configs.battle_maps.iter().find(|map| map.id == id).unwrap();
            let source = installed_art(&root, map).unwrap().landmarks.unwrap();
            let marks = source.load(&root, id, &configs.map_icons, &l10n);
            let labels: Vec<_> = marks.iter().filter_map(|mark| match &mark.graphic {
                Graphic::Label { text, .. } => Some((text.as_str(), mark.uv)),
                Graphic::Sprite { path, .. } => { assert!(root.join(path).is_file(), "{path}"); None }
            }).collect();
            assert_eq!(labels.len(), expected_labels);
            assert_eq!(marks.len() - labels.len(), expected_sprites);
            if id == 2 {
                let mine_uv = Vec2::splat(0.5) + Vec2::new(-2784., -2634.) / 8640.;
                assert!(labels.contains(&("铁矿场", mine_uv)));
                assert!(!labels.iter().any(|(name, _)| *name == "北境雪地"));
                assert_eq!(marks.iter().filter(|mark| matches!(&mark.graphic,
                    Graphic::Sprite { path, .. } if path == "ui/maps/full-mapmarks/icon_caikuangji.png")).count(), 2);
                let en = source.load(&root, id, &configs.map_icons, &LocalizationDb::default());
                assert!(en.iter().any(|mark| matches!(&mark.graphic, Graphic::Label { text, .. } if text == "Iron Mine")));
                assert!(en.iter().all(|mark| !matches!(&mark.graphic, Graphic::Label { text, .. } if !text.is_ascii())));
            }
        }
    }

    #[test]
    fn visible_scale_reveals_detail_by_map_zoom_not_window_size() {
        let mut app = App::new();
        app.insert_resource(BattleMapState { open: true, ..default() }).add_systems(Update, sync_landmarks);
        let layer = app.world_mut().spawn((LandmarkLayer(MapView::Tactical), Node::default())).id();
        let radar = app.world_mut().spawn((LandmarkLayer(MapView::Radar), Node::default())).id();
        let mut add = |parent| app.world_mut().spawn((ChildOf(parent), Node::default(),
            MapPoi { range: [0.5, 1.01], font_size: 0.0 })).id();
        let detail = add(layer);
        let radar_detail = add(radar);
        app.update();
        assert_eq!(app.world().get::<Node>(detail).unwrap().display, Display::None);
        app.world_mut().resource_mut::<BattleMapState>().zoom = 4.0;
        app.update();
        assert_eq!(app.world().get::<Node>(detail).unwrap().display, Display::Flex);
        assert_eq!(app.world().get::<Node>(radar_detail).unwrap().display, Display::None);
    }
}
