//! The battle input line and the chat preview, on BattlePanel's own chat nodes
//! (`m_root/m_zhu/chat/btn_chat` and `txt_chat`). Enter opens the line, Enter
//! sends it, Esc closes it, and the game reads no key or mouse button while it is
//! open [DESIGNED].
//! A command such as "/code 1234" goes to the server as typed.

use bevy::input::InputSystems;
use bevy::input::keyboard::{KeyboardFocusLost, KeyboardInput};
use bevy::input_focus::{FocusCause, InputFocus};
use bevy::prelude::*;
use bevy::text::{FontSize, FontSource};
use std::collections::HashSet;

use crate::chat_mgr::{ChatChannel, ChatMgr};
use crate::config::{GameConfigs, LocalizationDb};
use crate::net::transport::NetClientState;
use crate::settings::GameActions;
use crate::states::AppState;
use crate::survival::SurvivalSessionState;
use crate::ui::alert_box::{AlertMgr, MessageBoxState};
use crate::ui::battle_map::BattleMapState;
use crate::ui::gm_panel::GmPanelState;
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};
use crate::ui::widgets::{UiTextInput, UiTextInputChanged, handle_text_input_typing};

/// cfg.PCKeyCodeCfg btn_chat.
const CHAT_ACTION: i32 = 305;
const INPUT_TAG: &str = "battle_chat";
/// Lines shown above the input while it is open [DESIGNED].
const HISTORY_LINES: usize = 5;
/// cfg.Strings "not open yet" line, for the quick-chat button.
const NOT_OPEN_STRING: i32 = 532;

#[derive(Resource, Default)]
pub struct BattleChat {
    pub open: bool,
}

#[derive(Component)]
struct BattleChatInput;

#[derive(Component)]
struct BattleChatHistory;

/// The panel's own text line, which shows the newest message.
#[derive(Component)]
struct BattleChatPreview;

pub struct BattleChatPlugin;

impl Plugin for BattleChatPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BattleChat>()
            .add_systems(
                PreUpdate,
                hold_game_keys
                    .after(InputSystems)
                    .after(crate::smoke_scenario::ScenarioInput)
                    // In every state, so that no release is missed.
                    .before(crate::settings::sample_actions),
            )
            .add_systems(
                Update,
                // After the typing system, so the Enter that opens the line is not
                // also read as the Enter that sends it.
                (run_battle_chat, show_chat_lines)
                    .chain()
                    .after(handle_text_input_typing)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(OnExit(AppState::InGame), close_battle_chat);
    }
}

/// Puts the input line over the panel's chat button and marks the preview text.
pub fn spawn_battle_chat(commands: &mut Commands, bound: &BoundUiPanel, scale: f32) {
    if let Some(text) = bound.first("txt_chat") {
        let text = bound.node_text_child.get(&text).copied().unwrap_or(text);
        commands.entity(text).insert(BattleChatPreview);
    }
    if let Some(button) = bound.first("btn_chat") {
        spawn_input_line(commands, button, scale);
    }
}

fn spawn_input_line(commands: &mut Commands, parent: Entity, scale: f32) {
    let font = TextFont {
        font: FontSource::sans_serif(),
        font_size: FontSize::Px((20.0 * scale).max(11.0)),
        ..default()
    };
    let text = commands.spawn((Text::default(), font.clone(), TextColor::WHITE)).id();
    let history = commands
        .spawn((
            BattleChatHistory,
            Text::default(),
            font,
            TextColor::WHITE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                bottom: Val::Percent(100.0),
                width: Val::Percent(100.0),
                padding: UiRect::all(Val::Px(6.0 * scale)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.03, 0.05, 0.92)),
        ))
        .id();
    commands
        .spawn((
            BattleChatInput,
            UiTextInput {
                tag: INPUT_TAG.to_owned(),
                placeholder: String::new(),
                max_len: ChatChannel::max_chars(0),
                text_entity: Some(text),
                ..default()
            },
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                padding: UiRect::horizontal(Val::Px(8.0 * scale)),
                border: UiRect::all(Val::Px(1.0)),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::srgb(0.02, 0.03, 0.05)),
            BorderColor::all(Color::srgba(0.95, 0.72, 0.25, 1.0)),
            // Above the panel's own line and the prompt pill.
            GlobalZIndex(10),
            ChildOf(parent),
        ))
        .add_children(&[text, history]);
}

/// The keys that close the line.
const CLOSING_KEYS: [KeyCode; 3] = [KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Escape];

/// Which of [`CLOSING_KEYS`] are physically down, and which of those have been
/// down since the line was last open. `ButtonInput` cannot say: it was emptied,
/// and reads the next auto-repeat as a new press.
#[derive(Default)]
struct ClosingKeys {
    down: HashSet<KeyCode>,
    swallowed: HashSet<KeyCode>,
}

/// Typing is not playing: every game key and mouse button reads as released
/// while the line is open, and the key that closed it until it is let go. The
/// interface still takes clicks, which picking reads from the window's own
/// messages.
fn hold_game_keys(
    chat: Res<BattleChat>,
    mut events: MessageReader<KeyboardInput>,
    mut focus_lost: MessageReader<KeyboardFocusLost>,
    mut closing: Local<ClosingKeys>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
) {
    for event in events.read().filter(|event| CLOSING_KEYS.contains(&event.key_code)) {
        if event.state.is_pressed() {
            closing.down.insert(event.key_code);
        } else {
            closing.down.remove(&event.key_code);
            closing.swallowed.remove(&event.key_code);
        }
    }
    // A window out of focus never hears the release.
    if focus_lost.read().count() > 0 {
        *closing = ClosingKeys::default();
    }
    if chat.open {
        closing.swallowed = closing.down.clone();
        keys.reset_all();
        mouse.reset_all();
    } else {
        for &key in &closing.swallowed {
            keys.reset(key);
        }
    }
}

fn close_battle_chat(mut chat: ResMut<BattleChat>, mut focus: ResMut<InputFocus>) {
    if chat.open {
        chat.open = false;
        focus.clear();
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ChatContext<'w> {
    time: Res<'w, Time>,
    actions: Res<'w, GameActions>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    survival: Res<'w, SurvivalSessionState>,
    map_opt: Option<Res<'w, BattleMapState>>,
    gm_opt: Option<Res<'w, GmPanelState>>,
    message_box_opt: Option<Res<'w, MessageBoxState>>,
    chat_mgr: ResMut<'w, ChatMgr>,
    client: ResMut<'w, NetClientState>,
    alerts: ResMut<'w, AlertMgr>,
}

impl ChatContext<'_> {
    /// No other screen that takes the keyboard is open.
    fn free(&self) -> bool {
        !self.survival.settings_blocks_input()
            && !self.survival.craft_menu_open
            && !self.survival.map_open
            && !self.survival.modal_cursor
            && !self.map_opt.as_deref().is_some_and(|map| map.open)
            && !self.gm_opt.as_deref().is_some_and(|gm| gm.open)
            && !self.message_box_opt.as_deref().is_some_and(|message| message.open)
    }
}

fn run_battle_chat(
    mut ctx: ChatContext,
    mut chat: ResMut<BattleChat>,
    mut focus: ResMut<InputFocus>,
    mut clicks: MessageReader<BoundUiClick>,
    mut edits: MessageReader<UiTextInputChanged>,
    mut inputs: Query<(Entity, &mut UiTextInput, &mut Node), With<BattleChatInput>>,
    text_inputs: Query<(), With<UiTextInput>>,
) {
    let mut clicked_open = false;
    for click in clicks.read().filter(|click| click.panel_name == "BattlePanel") {
        match click.node_name.as_str() {
            "btn_chat" => clicked_open = true,
            "btn_quckChat" => {
                let notice = ctx.configs.get_string(&ctx.l10n, NOT_OPEN_STRING, &[]);
                ctx.alerts.show(notice);
            }
            _ => {}
        }
    }
    for edit in edits.read().filter(|edit| edit.tag == INPUT_TAG && edit.submitted) {
        if edit.value.trim().is_empty() {
            continue;
        }
        match ctx.chat_mgr.prepare_battle_line(&edit.value, ctx.time.elapsed_secs_f64(), &ctx.configs) {
            Ok(line) => ctx.client.send_chat(ChatChannel::BattleSession.as_u8(), &line),
            Err(error) => ctx.alerts.show(error.display_tip()),
        }
    }
    let Ok((entity, mut input, mut node)) = inputs.single_mut() else {
        chat.open = false;
        return;
    };
    if chat.open {
        // Enter and Esc drop the focus; another screen takes over the keyboard.
        if focus.get() != Some(entity) || !ctx.free() {
            if focus.get() == Some(entity) {
                focus.clear();
            }
            chat.open = false;
            node.display = Display::None;
        }
    } else if (ctx.actions.down(CHAT_ACTION) || clicked_open)
        // Bevy focuses the window itself, so only another text field keeps the line shut.
        && !focus.get().is_some_and(|focused| text_inputs.contains(focused))
        && ctx.free()
    {
        chat.open = true;
        input.value.clear();
        node.display = Display::Flex;
        focus.set(entity, FocusCause::Pressed);
    }
}

/// "[Battle]  Name:text", as cfg.Strings 632 to 636 name the channels.
fn chat_line(configs: &GameConfigs, l10n: &LocalizationDb, message: &(u8, u16, String, String)) -> String {
    let (channel, _, sender, text) = message;
    let id = match ChatChannel::from_u8(*channel) {
        ChatChannel::World => 633,
        ChatChannel::Private => 634,
        ChatChannel::Team => 635,
        ChatChannel::Legion => 636,
        _ => 632,
    };
    configs.get_string(l10n, id, &[&format!("{sender}:{text}")])
}

/// The newest message on the panel's line, and the last few above the open input.
/// Read from the battle server's own list.
fn show_chat_lines(
    client: Res<NetClientState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut preview: Query<&mut Text, (With<BattleChatPreview>, Without<BattleChatHistory>)>,
    mut history: Query<(&mut Text, &mut Node), With<BattleChatHistory>>,
) {
    let newest = client.chat_messages.last().map_or_else(String::new, |message| chat_line(&configs, &l10n, message));
    for mut text in &mut preview {
        if text.0 != newest {
            text.0.clone_from(&newest);
        }
    }
    let first = client.chat_messages.len().saturating_sub(HISTORY_LINES);
    let lines: Vec<_> = client.chat_messages[first..].iter().map(|message| chat_line(&configs, &l10n, message)).collect();
    let lines = lines.join("\n");
    for (mut text, mut node) in &mut history {
        let display = if lines.is_empty() { Display::None } else { Display::Flex };
        if node.display != display {
            node.display = display;
        }
        if text.0 != lines {
            text.0.clone_from(&lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::transport::{ClientLinkPhase, NetServerHandle};
    use bevy::input::ButtonState;
    use bevy::input::keyboard::Key;

    /// The chat over the real input, action and typing systems, in battle.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin, bevy::input::InputPlugin))
            .insert_state(AppState::InGame)
            .insert_resource(crate::config::load_small_configs_for_tests())
            .init_resource::<crate::config::PlayerProfileSave>()
            .init_resource::<LocalizationDb>()
            .init_resource::<SurvivalSessionState>()
            .init_resource::<NetClientState>()
            .init_resource::<ChatMgr>()
            .init_resource::<AlertMgr>()
            .init_resource::<InputFocus>()
            .init_resource::<crate::ui::panel_loader::UiPreviewInteractionState>()
            .add_plugins(AssetPlugin::default())
            .init_asset::<Image>()
            .add_message::<BoundUiClick>()
            .add_message::<UiTextInputChanged>()
            .add_systems(Update, handle_text_input_typing)
            .add_plugins((crate::settings::SettingsPlugin, BattleChatPlugin));
        app.world_mut().spawn((BattleChatPreview, Text::default()));
        let button = app.world_mut().spawn(Node::default()).id();
        app.add_systems(Startup, move |mut commands: Commands| spawn_input_line(&mut commands, button, 1.0));
        app.update();
        // As in the game, where the window holds the focus from the start.
        let window = app.world_mut().spawn_empty().id();
        app.world_mut().resource_mut::<InputFocus>().set(window, FocusCause::Pressed);
        app
    }

    fn key(app: &mut App, key_code: KeyCode, logical_key: Key, state: ButtonState) {
        let text = match &logical_key {
            Key::Character(text) if state == ButtonState::Pressed => Some(text.clone()),
            _ => None,
        };
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key,
            state,
            text,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    fn tap(app: &mut App, key_code: KeyCode, logical_key: Key) {
        key(app, key_code, logical_key.clone(), ButtonState::Pressed);
        key(app, key_code, logical_key, ButtonState::Released);
    }

    fn typed(app: &mut App) -> String {
        let mut inputs = app.world_mut().query_filtered::<&UiTextInput, With<BattleChatInput>>();
        inputs.single(app.world()).unwrap().value.clone()
    }

    fn walking(app: &App) -> bool {
        app.world().resource::<GameActions>().held(1)
    }

    #[test]
    fn typing_does_not_move_the_player() {
        let mut app = app();
        let forward = Key::Character("w".into());
        key(&mut app, KeyCode::KeyW, forward.clone(), ButtonState::Pressed);
        assert!(walking(&app));
        key(&mut app, KeyCode::KeyW, forward.clone(), ButtonState::Released);

        tap(&mut app, KeyCode::Enter, Key::Enter);
        assert!(app.world().resource::<BattleChat>().open, "Enter opens the line");
        key(&mut app, KeyCode::KeyW, forward, ButtonState::Pressed);
        assert!(!walking(&app));
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::KeyW));
        assert_eq!(typed(&mut app), "w");

        tap(&mut app, KeyCode::Escape, Key::Escape);
        assert!(!app.world().resource::<BattleChat>().open, "Esc closes it");
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape));
    }

    fn mouse(app: &mut App, state: ButtonState) {
        app.world_mut().write_message(bevy::input::mouse::MouseButtonInput {
            button: MouseButton::Left,
            state,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    /// cfg.PCKeyCodeCfg 21, fire, on the left mouse button.
    #[test]
    fn a_click_while_typing_does_not_fire() {
        let mut app = app();
        let firing = |app: &App| {
            let actions = app.world().resource::<GameActions>();
            actions.held(21) || actions.down(21)
        };
        mouse(&mut app, ButtonState::Pressed);
        assert!(firing(&app));

        tap(&mut app, KeyCode::Enter, Key::Enter);
        assert!(app.world().resource::<BattleChat>().open);
        app.update();
        assert!(!firing(&app), "a trigger held as the line opens lets go");
        mouse(&mut app, ButtonState::Released);
        mouse(&mut app, ButtonState::Pressed);
        assert!(!firing(&app));
        assert!(!app.world().resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left));

        // Held over the closing Enter, it stays let go until it is pressed again.
        tap(&mut app, KeyCode::Enter, Key::Enter);
        assert!(!app.world().resource::<BattleChat>().open);
        app.update();
        assert!(!firing(&app));
        mouse(&mut app, ButtonState::Released);
        mouse(&mut app, ButtonState::Pressed);
        assert!(firing(&app));
    }

    /// The window repeats a held key as more presses of it.
    #[test]
    fn a_held_enter_or_esc_is_not_pressed_again_after_the_line_closes() {
        fn repeat(app: &mut App, key_code: KeyCode, logical_key: Key) {
            app.world_mut().write_message(KeyboardInput {
                key_code,
                logical_key,
                state: ButtonState::Pressed,
                text: None,
                repeat: true,
                window: Entity::PLACEHOLDER,
            });
            app.update();
        }
        let mut app = app();
        let open = |app: &App| app.world().resource::<BattleChat>().open;
        let pressed = |app: &App, key| app.world().resource::<ButtonInput<KeyCode>>().just_pressed(key);
        for (code, logical) in [(KeyCode::Enter, Key::Enter), (KeyCode::Escape, Key::Escape)] {
            // Held from opening it: the line stays.
            key(&mut app, KeyCode::Enter, Key::Enter, ButtonState::Pressed);
            repeat(&mut app, KeyCode::Enter, Key::Enter);
            assert!(open(&app));
            key(&mut app, KeyCode::Enter, Key::Enter, ButtonState::Released);

            // Held from closing it: the game never sees the key again.
            key(&mut app, code, logical.clone(), ButtonState::Pressed);
            assert!(!open(&app));
            for _ in 0..2 {
                repeat(&mut app, code, logical.clone());
                assert!(!open(&app), "{code:?} opened the line again");
                assert!(!pressed(&app, code), "{code:?} read as a new press");
            }
            key(&mut app, code, logical.clone(), ButtonState::Released);

            // Let go, it is a key like any other.
            key(&mut app, code, logical.clone(), ButtonState::Pressed);
            assert!(pressed(&app, code));
            key(&mut app, code, logical, ButtonState::Released);
            // The Enter just checked opened the line again.
            if open(&app) {
                tap(&mut app, KeyCode::Escape, Key::Escape);
            }
        }
    }

    #[test]
    fn a_line_typed_in_one_app_shows_in_the_other_apps_preview() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "ChatTest").unwrap();
        let addr = server.local_addr();
        let mut apps = [app(), app()];
        for (app, name) in apps.iter_mut().zip(["Ann", "Bob"]) {
            app.world_mut().resource_mut::<NetClientState>().connect(addr, "3.14.0.0", name, 0).unwrap();
            app.add_systems(PreUpdate, move |mut client: ResMut<NetClientState>| {
                client.poll_receive(name, "3.14.0.0", 0);
            });
        }
        let pump = |server: &mut NetServerHandle, apps: &mut [App; 2], done: &dyn Fn(&[App; 2]) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !done(apps) {
                assert!(std::time::Instant::now() < deadline, "the server never answered");
                server.poll_and_step(1.0 / 30.0);
                apps.iter_mut().for_each(App::update);
                std::thread::yield_now();
            }
        };
        pump(&mut server, &mut apps, &|apps| {
            apps.iter().all(|app| app.world().resource::<NetClientState>().phase == ClientLinkPhase::Connected)
        });

        let [ann, _] = &mut apps;
        tap(ann, KeyCode::Enter, Key::Enter);
        for (code, letter) in [(KeyCode::Slash, "/"), (KeyCode::KeyC, "c")] {
            tap(ann, code, Key::Character(letter.into()));
        }
        tap(ann, KeyCode::Space, Key::Space);
        tap(ann, KeyCode::Digit1, Key::Character("1".into()));
        tap(ann, KeyCode::Enter, Key::Enter);
        assert!(!ann.world().resource::<BattleChat>().open, "Enter sends and closes");

        let preview = |app: &App| {
            let world = app.world();
            world.iter_entities().find(|entity| entity.contains::<BattleChatPreview>())
                .and_then(|entity| entity.get::<Text>()).map(|text| text.0.clone()).unwrap_or_default()
        };
        pump(&mut server, &mut apps, &|apps| !preview(&apps[1]).is_empty());
        let expected = apps[1].world().resource::<GameConfigs>()
            .get_string(apps[1].world().resource::<LocalizationDb>(), 632, &["Ann:/c 1"]);
        assert_eq!(preview(&apps[1]), expected);
        assert!(expected.contains("Ann:/c 1"), "{expected}");
    }

    #[test]
    fn the_quick_chat_button_of_the_real_panel_says_it_is_not_open() {
        use crate::ui::panel_loader::{BoundNodeButtonMeta, load_ui_panel_doc, spawn_retained_panel_into};
        use bevy::ecs::system::RunSystemOnce;

        let mut app = app();
        let mut doc = load_ui_panel_doc("ui_panels/BattlePanel.json").unwrap();
        crate::ui::ingame_hud::prepare_battle_panel_doc(&mut doc);
        app.world_mut()
            .run_system_once(move |mut commands: Commands, assets: Res<AssetServer>| {
                let opts = crate::ui::ingame_hud::battle_panel_options(Vec2::new(1920.0, 1080.0), 1.0);
                commands.spawn(Node::default()).with_children(|frame| {
                    spawn_retained_panel_into(frame, &doc, &assets, None, &FontSource::sans_serif(), &opts);
                });
            })
            .unwrap();
        app.update();

        let mut buttons = app.world_mut().query::<(Entity, &BoundNodeButtonMeta)>();
        let quick: Vec<_> = buttons
            .iter(app.world())
            .filter(|(_, meta)| meta.node_name == "btn_quckChat")
            .map(|(entity, _)| entity)
            .collect();
        assert!(!quick.is_empty(), "the quick-chat button takes no click");
        for entity in quick {
            app.world_mut().resource_mut::<AlertMgr>().clear();
            app.world_mut().trigger(bevy::ui_widgets::Activate { entity });
            app.update();
            let expected = app.world().resource::<GameConfigs>()
                .get_string(app.world().resource::<LocalizationDb>(), NOT_OPEN_STRING, &[]);
            assert!(!expected.is_empty());
            assert_eq!(app.world().resource::<AlertMgr>().active_text(), Some(expected.as_str()));
        }
    }
}
