//! A kill feed for everyone, [designed]. The dead player's own death is on `DeathPanel`.

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::config::{GameConfigs, LocalizationDb};
use crate::net::protocol::{
    KILLER_DROWNED, KILLER_FALL, KILLER_PARCHED, KILLER_SELF, KILLER_STARVED, KILLER_WRECK, NetKill,
};
use crate::net::transport::NetClientState;
use crate::states::AppState;

/// How long a line of the feed stays, and how many lines stay at once.
const FEED_SECS: f32 = 6.0;
const FEED_LINES: usize = 4;

#[derive(Component)]
struct FeedColumn;

#[derive(Component)]
struct FeedLine {
    left: f32,
}

/// Words on a dark patch.
fn text_box(words: String, size: f32) -> impl Bundle {
    (
        Pickable::IGNORE,
        Node { padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)), ..default() },
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
        children![(
            Pickable::IGNORE,
            Text::new(words),
            TextFont { font: FontSource::default(), font_size: FontSize::Px(size), ..default() },
            TextColor(Color::WHITE),
        )],
    )
}

type FeedColumns<'w, 's> = Query<'w, 's, (Entity, Option<&'static Children>), With<FeedColumn>>;

pub struct DeathFeedPlugin;

impl Plugin for DeathFeedPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, show_kills.run_if(in_state(AppState::InGame)));
    }
}

fn weapon_name(item_id: i32, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    crate::builder_manager::item_name(item_id, configs, l10n)
}

/// One line of the feed.
fn feed_line(kill: &NetKill, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let victim = &kill.victim;
    if kill.killer.is_empty() {
        let cause = match u8::try_from(-kill.weapon_item).unwrap_or(0) {
            KILLER_SELF => "killed themself",
            KILLER_FALL => "fell to death",
            KILLER_DROWNED => "drowned",
            KILLER_STARVED => "starved",
            KILLER_PARCHED => "died of thirst",
            KILLER_WRECK => "was blown up with a vehicle",
            _ => "died",
        };
        return format!("{victim} {cause}");
    }
    let killer = l10n.tr(&kill.killer);
    if kill.weapon_item > 0 {
        format!("{killer}  [{}]  {victim}", weapon_name(kill.weapon_item, configs, l10n))
    } else {
        format!("{killer}  >  {victim}")
    }
}

fn show_kills(
    mut commands: Commands,
    time: Res<Time>,
    mut client: ResMut<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    (column, mut lines): (FeedColumns, Query<&mut FeedLine>),
) {
    let Ok((column, children)) = column.single() else {
        commands.spawn((
            FeedColumn,
            DespawnOnExit(AppState::InGame),
            Pickable::IGNORE,
            // Over the HUD, under the panels.
            GlobalZIndex(20),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(2.0),
                top: Val::Percent(14.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::FlexStart,
                row_gap: Val::Px(4.0),
                ..default()
            },
        ));
        return;
    };
    let mut shown = Vec::new();
    for &line in children.into_iter().flatten() {
        if let Ok(mut feed) = lines.get_mut(line) {
            feed.left -= time.delta_secs();
            if feed.left > 0.0 {
                shown.push(line);
            } else {
                commands.entity(line).despawn();
            }
        }
    }
    for kill in client.kills.drain(..) {
        let words = feed_line(&kill, &configs, &l10n);
        let line = commands.spawn((FeedLine { left: FEED_SECS }, text_box(words, 18.0), ChildOf(column))).id();
        shown.push(line);
    }
    let over = shown.len().saturating_sub(FEED_LINES);
    for &line in &shown[..over] {
        commands.entity(line).despawn();
    }
}
