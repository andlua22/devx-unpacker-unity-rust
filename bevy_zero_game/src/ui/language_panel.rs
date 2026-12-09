//! Shared native `LanguagePanel.json` modal used identically by `SettingPanel` and `LoginPanel`.

use std::collections::HashSet;

use bevy::prelude::*;
use bevy::text::FontSource;

use crate::config::LocalizationDb;
use crate::ui::panel_loader::{
    UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions, compute_panel_canvas_metrics,
    find_panel_node_mut, load_ui_panel_doc, shift_node_subtree, spawn_retained_panel_into,
};

/// Prefix added to dynamically cloned `LanguagePanel` cell button names.
pub const LANGUAGE_CELL_PREFIX: &str = "m_lang_cell_";

/// Extracts the `MultiLanguageIndexEntry::index` from a clicked `LanguagePanel` cell name.
pub fn parse_language_cell_click(node_name: &str) -> Option<i32> {
    node_name.strip_prefix(LANGUAGE_CELL_PREFIX)?.parse::<i32>().ok()
}

fn clear_cloned_go_refs(node: &mut UiPanelNodeDto) {
    node.go_ref = None;
    for child in &mut node.children {
        clear_cloned_go_refs(child);
    }
}

fn localize_non_cell_texts(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
    if node.name == "scp_language_list" {
        return;
    }
    if let Some(UiPanelGraphicDto::Text { text, .. }) = &mut node.graphic {
        let translated = l10n.tr(text.trim());
        if translated != text.trim() {
            *text = translated.to_owned();
        }
    }
    for child in &mut node.children {
        localize_non_cell_texts(child, l10n);
    }
}

/// Populates `LanguagePanel.json` (`scp_language_list/content`) by cloning its `m_cell` prefab node
/// across `cfg.MultiLanguageIndexCfg.json` in a 3-column grid and highlighting the active language.
pub fn prepare_language_panel_doc(doc: &mut UiPanelDoc, l10n: &LocalizationDb) -> Vec<String> {
    localize_non_cell_texts(&mut doc.root, l10n);
    let mut cell_names = Vec::new();
    let Some(scroll) = find_panel_node_mut(&mut doc.root, "scp_language_list") else {
        return cell_names;
    };
    let Some(content) = find_panel_node_mut(scroll, "content") else {
        return cell_names;
    };
    let Some(template) = content
        .children
        .iter()
        .find(|ch| ch.name == "m_cell")
        .cloned()
    else {
        return cell_names;
    };

    let cell_w = template.canvas_rect[2].max(100.0);
    let cell_h = template.canvas_rect[3].max(48.0);
    let content_x = content.canvas_rect[0];
    let content_y = content.canvas_rect[1];
    let min_h = content.canvas_rect[3].max(cell_h);
    let cols = ((content.canvas_rect[2] / cell_w).floor() as usize).clamp(1, 4);

    content.children.clear();
    for (idx, entry) in l10n.index_entries.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let mut cell = template.clone();
        clear_cloned_go_refs(&mut cell);
        let dx = (content_x - template.canvas_rect[0]) + col as f32 * cell_w;
        let dy = (content_y - template.canvas_rect[1]) + row as f32 * cell_h;
        shift_node_subtree(&mut cell, dx, dy);

        let cell_name = format!("{LANGUAGE_CELL_PREFIX}{}", entry.index);
        cell.name = cell_name.clone();
        cell.active_self = true;
        cell.is_interactive = true;
        cell.widget_kind = Some("Button".to_owned());

        let active = entry.index == l10n.selected_lang_index;
        if let Some(m_sel) = find_panel_node_mut(&mut cell, "m_select") {
            m_sel.active_self = active;
        }
        if let Some(sel) = find_panel_node_mut(&mut cell, "select") {
            sel.active_self = !active;
        }
        if let Some(txt) = find_panel_node_mut(&mut cell, "txt_language_name")
            && let Some(UiPanelGraphicDto::Text { text, .. }) = &mut txt.graphic
        {
            *text = LocalizationDb::native_label_for(entry);
        }

        cell_names.push(cell_name);
        content.children.push(cell);
    }

    let rows = l10n.index_entries.len().div_ceil(cols).max(1);
    let total_h = (rows as f32 * cell_h).max(min_h);
    content.canvas_rect[3] = total_h;
    if let Some(ref mut r) = content.canvas_render_rect {
        r[3] = total_h;
    }

    cell_names
}

/// Spawns the exported native `LanguagePanel.json` overlay inside a full-screen scrim layer.
pub fn spawn_native_language_modal(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    win_size: Vec2,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/LanguagePanel.json") else {
        return;
    };
    let cell_names = prepare_language_panel_doc(&mut doc, l10n);
    let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
    let mut whitelist = HashSet::from(["btn_close_rec".to_owned()]);
    whitelist.extend(cell_names);

    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: metrics.scale,
        localize_text: false,
        preview_mode: false,
        interactive_whitelist: Some(whitelist),
        ..default()
    };

    parent
        .spawn((
            ZIndex(40),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.04, 0.08, 0.72)),
        ))
        .with_children(|scrim| {
            scrim
                .spawn(Node {
                    position_type: PositionType::Relative,
                    width: Val::Px(metrics.frame_size.x),
                    height: Val::Px(metrics.frame_size.y),
                    ..default()
                })
                .with_children(|frame| {
                    let _ = spawn_retained_panel_into(
                        frame,
                        &doc,
                        asset_server,
                        Some(l10n),
                        font,
                        &opts,
                    );
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MultiLanguageIndexEntry;
    use crate::ui::panel_loader::find_panel_node_dto;
    use std::collections::HashMap;

    #[test]
    fn prepare_language_panel_doc_clones_all_config_languages_in_3_col_grid() {
        let mut doc =
            load_ui_panel_doc("ui_panels/LanguagePanel.json").expect("LanguagePanel must load");
        let entries: Vec<MultiLanguageIndexEntry> = [-1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
            .into_iter()
            .enumerate()
            .map(|(id, index)| MultiLanguageIndexEntry {
                id: id as i32,
                index,
                ..default()
            })
            .collect();
        let l10n = LocalizationDb {
            index_entries: entries,
            selected_lang_index: 8,
            ..default()
        };

        let names = prepare_language_panel_doc(&mut doc, &l10n);
        assert_eq!(names.len(), 11);
        assert_eq!(parse_language_cell_click(&names[0]), Some(-1));
        assert_eq!(parse_language_cell_click("m_lang_cell_8"), Some(8));

        let content = find_panel_node_dto(&doc.root, "content").unwrap();
        assert_eq!(content.children.len(), 11);

        let mut active_count = 0usize;
        for (idx, cell) in content.children.iter().enumerate() {
            assert!(cell.is_interactive);
            assert!(cell.go_ref.is_none());
            let m_sel = find_panel_node_dto(cell, "m_select").unwrap();
            let sel = find_panel_node_dto(cell, "select").unwrap();
            if idx == 9 {
                assert!(m_sel.active_self);
                assert!(!sel.active_self);
                active_count += 1;
                if let Some(UiPanelGraphicDto::Text { text, .. }) =
                    &find_panel_node_dto(cell, "txt_language_name")
                        .unwrap()
                        .graphic
                {
                    assert_eq!(text, "Українська");
                } else {
                    panic!("expected Text graphic on txt_language_name");
                }
            } else {
                assert!(!m_sel.active_self);
                assert!(sel.active_self);
            }
        }
        assert_eq!(active_count, 1);

        let col0 = content.children[0].canvas_rect;
        let col1 = content.children[1].canvas_rect;
        let row1 = content.children[3].canvas_rect;
        assert!((col1[0] - col0[0] - col0[2]).abs() < 1.0);
        assert!((col1[1] - col0[1]).abs() < 1.0);
        assert!((row1[0] - col0[0]).abs() < 1.0);
        assert!((row1[1] - col0[1] - col0[3]).abs() < 1.0);
    }

    #[test]
    fn language_panel_localizes_title_without_translating_native_language_names() {
        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Image>()
            .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
            .add_message::<crate::ui::panel_loader::BoundUiClick>();
        let entries = vec![
            MultiLanguageIndexEntry {
                id: 1,
                index: -1,
                ..default()
            },
            MultiLanguageIndexEntry {
                id: 2,
                index: 8,
                ..default()
            },
        ];
        let l10n = LocalizationDb {
            index_entries: entries,
            selected_lang_index: 0,
            by_key: HashMap::from([
                ("选择语言".into(), vec!["Language".into()]),
                ("简体中文".into(), vec!["English".into()]),
            ]),
        };
        app.add_systems(
            Startup,
            move |mut commands: Commands, assets: Res<AssetServer>| {
                commands.spawn(Node::default()).with_children(|parent| {
                    spawn_native_language_modal(
                        parent,
                        &assets,
                        &l10n,
                        Vec2::new(1920.0, 1080.0),
                        &FontSource::sans_serif(),
                    );
                });
            },
        );
        app.update();
        let mut texts = app.world_mut().query::<&Text>();
        let collected: Vec<String> = texts.iter(app.world()).map(|t| t.0.clone()).collect();
        assert!(collected.iter().any(|t| t == "Language"), "{collected:?}");
        assert!(collected.iter().any(|t| t == "简体中文"), "{collected:?}");
        assert!(collected.iter().any(|t| t == "Українська"), "{collected:?}");
        assert!(!collected.iter().any(|t| t == "选择语言"), "{collected:?}");
    }
}
