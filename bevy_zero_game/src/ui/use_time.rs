//! `UseTimePanel`: what is being used, the ring and the seconds left of it, and Cancel.

use bevy::prelude::*;
use bevy::ui_render::prelude::MaterialNode;

use super::panel_loader::{
    BoundUiClick, UiRetainedOptions, compute_panel_canvas_metrics, load_ui_panel_doc, spawn_retained_panel_into,
};
use crate::config::{GameConfigs, LocalizationDb};
use crate::game_shaders::RadialFillUiMaterial;
use crate::net::protocol::USE_RESCUE;
use crate::sim::downed::DEFIBRILLATOR_ID;
use crate::survival::SurvivalSessionState;

const PANEL: &str = "UseTimePanel";
const RING_PICTURE: &str = "ui/UseTimePanel_shiyong_1.png";

/// The layer of the panel, hidden while nothing is in use.
#[derive(Component)]
pub(crate) struct UseTimeView {
    name: Option<Entity>,
    secs: Option<Entity>,
    ring: Option<Entity>,
    material: Option<Handle<RadialFillUiMaterial>>,
}

/// Puts the panel, hidden, into the HUD.
pub(crate) fn spawn(
    hud: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    font: &bevy::text::FontSource,
    window: Vec2,
) {
    let Ok(doc) = load_ui_panel_doc("ui_panels/UseTimePanel.json") else {
        return;
    };
    let metrics = compute_panel_canvas_metrics(&doc, window, true);
    let options = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(window),
        fit_scale: metrics.scale,
        localize_text: true,
        interactive_whitelist: Some(std::collections::HashSet::from(["btn_Cancel".to_owned()])),
        ..default()
    };
    let mut view = UseTimeView { name: None, secs: None, ring: None, material: None };
    let mut layer = hud.spawn((
        Name::new(PANEL),
        Pickable::IGNORE,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(metrics.frame_size.x),
            height: Val::Px(metrics.frame_size.y),
            ..default()
        },
    ));
    layer.with_children(|frame| {
        let bound = spawn_retained_panel_into(frame, &doc, asset_server, Some(l10n), font, &options);
        view.name = bound.first_text("txt_use_item_name");
        view.secs = bound.first_text("txt_use_time");
        view.ring = bound.first("m_use_time");
    });
    layer.insert(view);
}

/// Shows the use the server reports, and passes on a press of Cancel.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Option<Res<GameConfigs>>,
    l10n: Res<LocalizationDb>,
    mut survival: ResMut<SurvivalSessionState>,
    mut clicks: MessageReader<BoundUiClick>,
    mut materials: Option<ResMut<Assets<RadialFillUiMaterial>>>,
    mut views: Query<(&mut UseTimeView, &mut Visibility)>,
    mut texts: Query<&mut Text>,
) {
    for click in clicks.read() {
        if click.panel_name == PANEL && click.node_name == "btn_Cancel" {
            survival.use_cancel_asked = true;
        }
    }
    let Ok((mut view, mut visibility)) = views.single_mut() else {
        return;
    };
    let shown = if survival.using_item != 0 { Visibility::Inherited } else { Visibility::Hidden };
    visibility.set_if_neq(shown);
    if survival.using_item == 0 {
        return;
    }
    let mut write = |entity: Option<Entity>, words: String| {
        if let Some(mut text) = entity.and_then(|entity| texts.get_mut(entity).ok())
            && text.0 != words
        {
            text.0 = words;
        }
    };
    if let Some(configs) = configs.as_deref() {
        let item = configs.item_cfgs.iter().find(|row| row.id == survival.using_item);
        let item = item.map_or("", |row| l10n.tr(&row.name));
        let words = match survival.using_item {
            // `cfg.Strings` 228, a rescue, and 2282, one's own defibrillator.
            USE_RESCUE => configs.get_string(&l10n, 228, &[]),
            DEFIBRILLATOR_ID => configs.get_string(&l10n, 2282, &[]),
            // `cfg.Strings` 232, "Using {0}".
            _ => configs.get_string(&l10n, 232, &[item]),
        };
        write(view.name, words);
    }
    write(view.secs, format!("{:.1}", survival.use_left.max(0.0)));
    let left = (survival.use_left / survival.use_total.max(0.001)).clamp(0.0, 1.0);
    let Some(materials) = materials.as_deref_mut() else {
        return;
    };
    if let Some(handle) = &view.material {
        if let Some(mut material) = materials.get_mut(handle) {
            material.fill.x = left;
        }
    } else if let Some(ring) = view.ring {
        let handle = materials.add(RadialFillUiMaterial {
            fill: Vec4::new(left, 0.0, 0.0, 0.0),
            texture: asset_server.load(RING_PICTURE),
        });
        commands.entity(ring).remove::<ImageNode>().insert(MaterialNode(handle.clone()));
        view.material = Some(handle);
    }
}
