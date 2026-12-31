//! The roll's button of `BattlePanel`, `m_skill`, with its cooldown.

use bevy::prelude::*;
use bevy::ui_render::prelude::MaterialNode;

use super::panel_loader::BoundUiPanel;
use super::widgets::UiFilledBar;
use crate::game_shaders::RadialFillUiMaterial;
use crate::survival::SurvivalSessionState;

/// `cfg.ActiveSkillCfg` 101000, `icon`.
const ICON: &str = "ui/tb_jn_fangun_01.png";

#[derive(Component)]
pub(crate) struct SkillView {
    cooldown: Entity,
    ring: Entity,
    secs: Option<Entity>,
    material: Option<Handle<RadialFillUiMaterial>>,
}

/// Puts the roll's picture on the button and remembers the nodes of its cooldown.
pub(crate) fn bind(commands: &mut Commands, bound: &BoundUiPanel, asset_server: &AssetServer) {
    let (Some(button), Some(icon), Some(cooldown), Some(ring)) = (
        bound.first("btn_skill"),
        bound.first("m_skillIcon"),
        bound.first("m_skillCD"),
        bound.first("m_skillCDImage"),
    ) else {
        return;
    };
    commands.entity(icon).insert(ImageNode::new(asset_server.load(ICON)));
    let secs = bound.first_text("txt_skillCD");
    commands.entity(button).insert(SkillView { cooldown, ring, secs, material: None });
}

/// Shows the seconds left of the cooldown, with the picture drawn back around the button.
pub(crate) fn update(
    mut commands: Commands,
    survival: Res<SurvivalSessionState>,
    mut materials: Option<ResMut<Assets<RadialFillUiMaterial>>>,
    mut views: Query<&mut SkillView>,
    pictures: Query<&ImageNode>,
    mut shown: Query<&mut Visibility>,
    mut texts: Query<&mut Text>,
) {
    let Ok(mut view) = views.single_mut() else {
        return;
    };
    let cooling = survival.roll_cooldown > 0.0;
    let wanted = if cooling { Visibility::Inherited } else { Visibility::Hidden };
    if let Ok(mut visibility) = shown.get_mut(view.cooldown) {
        visibility.set_if_neq(wanted);
    }
    if !cooling {
        return;
    }
    if let Some(mut text) = view.secs.and_then(|entity| texts.get_mut(entity).ok()) {
        let words = format!("{:.0}", survival.roll_cooldown.ceil());
        if text.0 != words {
            text.0 = words;
        }
    }
    let (cooldown, ..) = crate::sim::roll::roll_numbers(&crate::sim::tables::GameTables::shared());
    let left = (survival.roll_cooldown / cooldown).clamp(0.0, 1.0);
    let Some(materials) = materials.as_deref_mut() else {
        return;
    };
    if let Some(handle) = &view.material {
        if let Some(mut material) = materials.get_mut(handle) {
            material.fill.x = left;
        }
    } else if let Ok(picture) = pictures.get(view.ring) {
        // The prefab fills from the bottom.
        let handle = materials.add(RadialFillUiMaterial {
            fill: Vec4::new(left, 0.5, 0.0, 0.0),
            texture: picture.image.clone(),
        });
        // The prefab's fill is empty, which left the node without width; the material fills it now.
        commands.entity(view.ring).remove::<(ImageNode, UiFilledBar)>().insert(MaterialNode(handle.clone()));
        commands.entity(view.ring).entry::<Node>().and_modify(|mut node| node.width = Val::Percent(100.0));
        view.material = Some(handle);
    }
}
