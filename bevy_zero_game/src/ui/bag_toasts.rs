//! The "+N" lines of what just came into the bag, from the difference between
//! two inventories the server sent [DESIGNED].

use std::collections::BTreeMap;

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::config::{GameConfigs, LocalizationDb};
use crate::net::transport::NetClientState;
use crate::states::AppState;
use crate::ui::panel_loader::strip_rich_text_tags;
use crate::ui::widgets::spawn_item_cell;

/// How long a line stays, and how many stay at once.
const SECONDS: f32 = 2.5;
const LINES: usize = 5;

#[derive(Component)]
struct GainColumn;

#[derive(Component)]
struct GainToast {
    left: f32,
}

type GainColumns<'w, 's> =
    Query<'w, 's, (Entity, Option<&'static Children>), With<GainColumn>>;

pub struct BagToastsPlugin;

impl Plugin for BagToastsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, show_bag_gains.run_if(in_state(AppState::InGame)));
    }
}

fn show_bag_gains(
    mut commands: Commands,
    time: Res<Time>,
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut seen: Local<Option<BTreeMap<i32, i32>>>,
    (column, mut toasts): (GainColumns, Query<&mut GainToast>),
) {
    let Ok((column, lines)) = column.single() else {
        // A new battle: what its first inventory holds is not a gain.
        *seen = None;
        commands.spawn((
            GainColumn,
            DespawnOnExit(AppState::InGame),
            Pickable::IGNORE,
            // Over the HUD, under the panels.
            GlobalZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                right: Val::Percent(2.0),
                top: Val::Percent(42.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexEnd,
                row_gap: Val::Px(4.0),
                ..default()
            },
        ));
        return;
    };
    let mut shown = Vec::new();
    for &line in lines.into_iter().flatten() {
        if let Ok(mut toast) = toasts.get_mut(line) {
            toast.left -= time.delta_secs();
            if toast.left > 0.0 {
                shown.push(line);
            } else {
                commands.entity(line).despawn();
            }
        }
    }
    if !client.inventory_synced() {
        *seen = None;
        return;
    }
    if seen.as_ref() == Some(&client.inventory) {
        return;
    }
    let Some(before) = seen.replace(client.inventory.clone()) else {
        return;
    };
    for (&item_id, &count) in &client.inventory {
        let gained = count - before.get(&item_id).copied().unwrap_or(0);
        if gained <= 0 {
            continue;
        }
        let name = configs
            .item_cfgs
            .iter()
            .find(|item| item.id == item_id)
            .map(|item| strip_rich_text_tags(l10n.tr(&item.name)))
            .unwrap_or_default();
        let icon = spawn_item_cell(&mut commands, Val::Px(32.0), item_id, 1, None);
        commands.entity(icon).insert(Pickable::IGNORE);
        let text = commands
            .spawn((
                Pickable::IGNORE,
                Text::new(format!("+{gained} {name}")),
                TextFont {
                    font: FontSource::sans_serif(),
                    font_size: FontSize::Px(16.0),
                    ..default()
                },
                TextColor::WHITE,
            ))
            .id();
        let line = commands
            .spawn((
                GainToast { left: SECONDS },
                Pickable::IGNORE,
                Node {
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.75)),
                ChildOf(column),
            ))
            .add_children(&[icon, text])
            .id();
        shown.push(line);
    }
    let over = shown.len().saturating_sub(LINES);
    for &line in &shown[..over] {
        commands.entity(line).despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn lines(app: &mut App) -> Vec<String> {
        let mut columns = app
            .world_mut()
            .query_filtered::<&Children, With<GainColumn>>();
        let Ok(toasts) = columns.single(app.world()) else {
            return Vec::new();
        };
        let toasts: Vec<_> = toasts.iter().collect();
        toasts
            .into_iter()
            .flat_map(|toast| app.world().get::<Children>(toast).unwrap().iter())
            .filter_map(|part| app.world().get::<Text>(part).map(|t| t.0.clone()))
            .collect()
    }

    #[test]
    fn a_bag_gain_is_shown_once_and_not_on_joining() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .insert_state(AppState::InGame)
            .insert_resource(crate::config::load_small_configs_for_tests())
            .init_resource::<LocalizationDb>()
            .init_resource::<NetClientState>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                // Virtual time takes at most this much in one frame.
                Duration::from_millis(250),
            ))
            .add_plugins(BagToastsPlugin);
        app.update();
        let put = |app: &mut App, counts: &[(i32, i32)]| {
            app.world_mut()
                .resource_mut::<NetClientState>()
                .put_inventory(counts.iter().copied().collect());
            app.update();
        };
        put(&mut app, &[(999_001, 10)]);
        assert!(lines(&mut app).is_empty(), "the joining inventory is no gain");
        put(&mut app, &[(999_001, 4), (999_002, 3)]);
        assert_eq!(lines(&mut app), ["+3 "], "only what grew");
        // It leaves after its time.
        (0..8).for_each(|_| app.update());
        assert_eq!(lines(&mut app), ["+3 "]);
        (0..4).for_each(|_| app.update());
        assert!(lines(&mut app).is_empty());
        for count in 1..=8 {
            put(&mut app, &[(999_002, 3 + count)]);
        }
        assert!(lines(&mut app).len() <= LINES);
    }
}
