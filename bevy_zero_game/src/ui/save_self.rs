//! `BattleSaveSelfPanel`: what a downed player can do, with the pacemaker, the self-rescue
//! defibrillator and giving up on its three buttons. The keys 1, 2 and 3 are [designed].

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::FontSource;

use crate::config::LocalizationDb;
use crate::net::protocol::OP_SELF_RESCUE;
use crate::net::transport::NetClientState;
use crate::sim::downed::{DEFIBRILLATOR_ID, GIVE_UP, PACEMAKER_ID, USE_DEFIBRILLATOR, USE_PACEMAKER};
use crate::survival::SurvivalSessionState;
use crate::ui::panel_loader::{
    BoundUiClick, UiRetainedOptions, compute_panel_canvas_metrics, load_ui_panel_doc, spawn_retained_panel_into,
};

const PANEL: &str = "BattleSaveSelfPanel";

/// The buttons as they stand, with their keys.
const BUTTONS: [(&str, KeyCode, u8); 3] = [
    ("btn_saveSelf", KeyCode::Digit1, USE_PACEMAKER),
    ("btn_detachSelf", KeyCode::Digit2, USE_DEFIBRILLATOR),
    ("btn_giveUp", KeyCode::Digit3, GIVE_UP),
];

#[derive(Component)]
pub(crate) struct SaveSelfView {
    /// The marks over a button whose item the bag lacks.
    missing: [Option<Entity>; 2],
}

/// Puts the panel, hidden, into the HUD.
pub(crate) fn spawn(
    hud: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    l10n: &LocalizationDb,
    font: &FontSource,
    window: Vec2,
) {
    let Ok(doc) = load_ui_panel_doc("ui_panels/BattleSaveSelfPanel.json") else {
        return;
    };
    let metrics = compute_panel_canvas_metrics(&doc, window, true);
    let options = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(window),
        fit_scale: metrics.scale,
        localize_text: true,
        interactive_whitelist: Some(BUTTONS.iter().map(|(node, ..)| (*node).to_owned()).collect()),
        ..default()
    };
    let mut missing = [None; 2];
    let mut layer = hud.spawn((
        Name::new(PANEL),
        Pickable::IGNORE,
        Visibility::Hidden,
        Node {
            position_type: PositionType::Absolute,
            width: Val::Px(metrics.frame_size.x),
            height: Val::Px(metrics.frame_size.y),
            // [designed] Raised, clear of the bar of `UseTimePanel` under it.
            top: Val::Px(-120.0 * metrics.scale),
            ..default()
        },
    ));
    layer.with_children(|frame| {
        let bound = spawn_retained_panel_into(frame, &doc, asset_server, Some(l10n), font, &options);
        missing = [bound.first("m_image_no_saveitem"), bound.first("m_image_no_saveitem_type2")];
        // The heartbeat on a button that can be used is a particle effect, which is not drawn.
    });
    layer.insert(SaveSelfView { missing });
}

pub(crate) fn update(
    keys: Res<ButtonInput<KeyCode>>,
    mut client: ResMut<NetClientState>,
    survival: Res<SurvivalSessionState>,
    mut clicks: MessageReader<BoundUiClick>,
    mut views: Query<(&SaveSelfView, &mut Visibility)>,
    mut marks: Query<&mut Visibility, Without<SaveSelfView>>,
) {
    let down = survival.downed_secs > 0.0;
    let mut asked = None;
    for click in clicks.read() {
        if click.panel_name == PANEL {
            asked = BUTTONS.iter().find(|(node, ..)| *node == click.node_name).map(|&(_, _, choice)| choice).or(asked);
        }
    }
    let Ok((view, mut visibility)) = views.single_mut() else {
        return;
    };
    visibility.set_if_neq(if down { Visibility::Inherited } else { Visibility::Hidden });
    if !down {
        return;
    }
    if !survival.modal_blocks_input {
        asked = BUTTONS.iter().find(|(_, key, _)| keys.just_pressed(*key)).map(|&(_, _, choice)| choice).or(asked);
    }
    if let Some(choice) = asked {
        client.send_world_op(OP_SELF_RESCUE, 0, choice, 0, Vec3::ZERO);
    }
    for (mark, item_id) in view.missing.into_iter().zip([PACEMAKER_ID, DEFIBRILLATOR_ID]) {
        if let Some(mut shown) = mark.and_then(|mark| marks.get_mut(mark).ok()) {
            let held = client.inventory.get(&item_id).copied().unwrap_or(0) > 0;
            shown.set_if_neq(if held { Visibility::Hidden } else { Visibility::Inherited });
        }
    }
}
