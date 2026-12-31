//! How the player died, over the middle of the screen, and a kill feed for everyone. [designed] until the
//! original's `DeathPanel`; the sentences are those of `cfg.Strings` where it has one.

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};

use crate::config::{GameConfigs, LocalizationDb};
use crate::net::protocol::{
    KILLER_DROWNED, KILLER_FALL, KILLER_MONSTER, KILLER_PARCHED, KILLER_PLAYER, KILLER_SELF, KILLER_STARVED,
    KILLER_WRECK, NetDeathInfo, NetKill,
};
use crate::net::transport::NetClientState;
use crate::states::AppState;

/// How long the death line and a line of the feed stay, and how many lines stay at once.
const DEATH_SECS: f32 = 8.0;
const FEED_SECS: f32 = 6.0;
const FEED_LINES: usize = 4;

#[derive(Component)]
struct FeedColumn;

#[derive(Component)]
struct FeedLine {
    left: f32,
}

#[derive(Component)]
struct Banner {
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
        app.add_systems(Update, show_deaths.run_if(in_state(AppState::InGame)));
    }
}

fn weapon_name(item_id: i32, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    crate::builder_manager::item_name(item_id, configs, l10n)
}

/// What the victim reads.
fn death_line(info: &NetDeathInfo, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let string = |id: i32, args: &[&str]| configs.get_string(l10n, id, args);
    let killer = l10n.tr(&info.killer_name).to_string();
    match info.killer_kind {
        // `cfg.Strings` 224 "punched to death by {0}" and 221 "killed by {0} with a {1}".
        KILLER_PLAYER if info.weapon_item == 0 => string(224, &[&killer]),
        KILLER_PLAYER => string(221, &[&killer, &weapon_name(info.weapon_item, configs, l10n)]),
        KILLER_MONSTER => format!("You were killed by {killer}"),
        KILLER_SELF => string(222, &[]),
        KILLER_FALL => string(223, &[]),
        KILLER_DROWNED => string(225, &[]),
        KILLER_STARVED => "You starved to death".to_owned(),
        KILLER_PARCHED => "You died of thirst".to_owned(),
        KILLER_WRECK => string(593, &[]),
        _ => string(288, &[]),
    }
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

fn show_deaths(
    mut commands: Commands,
    time: Res<Time>,
    mut client: ResMut<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    (column, mut banners, mut lines): (FeedColumns, Query<(Entity, &mut Banner)>, Query<&mut FeedLine>),
) {
    for (banner, mut shown) in &mut banners {
        shown.left -= time.delta_secs();
        if shown.left <= 0.0 {
            commands.entity(banner).despawn();
        }
    }
    if let Some(info) = client.death.take() {
        for (banner, _) in &banners {
            commands.entity(banner).despawn();
        }
        commands
            .spawn((
                Banner { left: DEATH_SECS },
                DespawnOnExit(AppState::InGame),
                Pickable::IGNORE,
                GlobalZIndex(20),
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    top: Val::Percent(24.0),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
            ))
            .with_children(|banner| {
                banner.spawn(text_box(death_line(&info, &configs, &l10n), 26.0));
            });
    }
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
