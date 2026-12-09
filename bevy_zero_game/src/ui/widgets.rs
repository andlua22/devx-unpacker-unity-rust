//! Pure-Bevy 0.20.1 retained interactive UI widgets for replicated Unity uGUI panels:
//! selectable color state machine, text input field, horizontal slider, toggle/radio state,
//! mouse-wheel scroll container, and filled progress bar.

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input_focus::{FocusCause, InputFocus};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::{Pressed, ScrollPosition, UiGlobalTransform};
use bevy::ui_widgets::{Activate, Button, observe};

/// Registers all Pure-Bevy widget interaction and synchronization systems.
pub struct UiWidgetsRuntimePlugin;

impl Plugin for UiWidgetsRuntimePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<UiTextInputChanged>()
            .add_message::<UiSliderChanged>()
            .add_message::<UiToggleChanged>()
            .add_systems(
                Update,
                (
                    style_selectable_colors,
                    handle_text_input_typing,
                    sync_text_input_visuals,
                    sync_toggle_visuals,
                    sync_filled_bars,
                    update_scroll_areas,
                ),
            );
    }
}

/// Unity `Selectable` `[normal, highlighted, pressed, disabled]` RGBA colors `[r, g, b, a]`.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiSelectableColors {
    pub colors: [[f32; 4]; 4],
    pub base_tint: Color,
}

impl UiSelectableColors {
    /// Constructs selectable tinting from extracted APK `ColorBlock` arrays.
    pub fn from_unity_block(colors: [[f32; 4]; 4], base_tint: Color) -> Self {
        Self { colors, base_tint }
    }
}

/// Pure-Bevy text input box (`InputField` equivalent).
#[derive(Component, Clone, Debug)]
pub struct UiTextInput {
    pub tag: String,
    pub value: String,
    pub placeholder: String,
    pub max_len: usize,
    /// Unity InputField characterLimit counts C# UTF-16 code units.
    pub count_utf16_units: bool,
    pub is_password: bool,
    pub focused: bool,
    pub submit_on_enter: bool,
    pub text_entity: Option<Entity>,
    pub normal_border: Color,
    pub focused_border: Color,
}

impl Default for UiTextInput {
    fn default() -> Self {
        Self {
            tag: String::new(),
            value: String::new(),
            placeholder: "Enter text...".to_owned(),
            max_len: 32,
            count_utf16_units: false,
            is_password: false,
            focused: false,
            submit_on_enter: true,
            text_entity: None,
            normal_border: Color::srgba(0.45, 0.56, 0.72, 0.85),
            focused_border: Color::srgba(0.95, 0.72, 0.25, 1.0),
        }
    }
}

/// Message emitted when a [`UiTextInput`] value changes or receives `Enter`.
#[allow(dead_code)]
#[derive(Message, Clone, Debug)]
pub struct UiTextInputChanged {
    pub entity: Entity,
    pub tag: String,
    pub value: String,
    pub submitted: bool,
}

/// Original Unity Placeholder object, retaining its exported text, font, color and rectangle.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiTextInputPlaceholder(pub Entity);

/// Pure-Bevy continuous horizontal slider (`Slider` equivalent).
#[derive(Component, Clone, Debug)]
pub struct UiSlider {
    pub tag: String,
    pub min: f32,
    pub max: f32,
    pub value: f32,
    pub fill_entity: Option<Entity>,
    pub handle_entity: Option<Entity>,
    pub label_entity: Option<Entity>,
    /// Native Unity handle left-edge offset inside `Handle Slide Area` (in percent of track width).
    pub handle_origin_left_pct: f32,
}

impl UiSlider {
    /// Returns the slider's normalized progress in `0.0..=1.0`.
    pub fn normalized(&self) -> f32 {
        let span = (self.max - self.min).abs();
        if span <= 1e-5 {
            return 0.0;
        }
        ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    /// Sets value from normalized `t` (`0.0..=1.0`) and returns whether it changed noticeably.
    pub fn set_normalized(&mut self, t: f32) -> bool {
        let clamped = t.clamp(0.0, 1.0);
        let next = self.min + clamped * (self.max - self.min);
        let changed = (next - self.value).abs() > 1e-4;
        self.value = next;
        changed
    }
}

/// Message emitted when a user clicks or drags a [`UiSlider`].
#[allow(dead_code)]
#[derive(Message, Clone, Debug)]
pub struct UiSliderChanged {
    pub entity: Entity,
    pub tag: String,
    pub value: f32,
    pub normalized: f32,
}

/// Pure-Bevy binary toggle (`Toggle` / `RadioButton` equivalent) controlling `On`/`Off` sub-nodes.
#[allow(dead_code)]
#[derive(Component, Clone, Debug)]
pub struct UiToggle {
    pub tag: String,
    pub active: bool,
    pub on_entity: Option<Entity>,
    pub off_entity: Option<Entity>,
}

/// Message emitted when a user clicks a [`UiToggle`].
#[allow(dead_code)]
#[derive(Message, Clone, Debug)]
pub struct UiToggleChanged {
    pub entity: Entity,
    pub tag: String,
    pub active: bool,
}

/// Scrollable viewport container; enabled axes come from `Node::overflow`.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct UiScrollArea {
    pub speed_px: f32,
}

/// Normalized fill bar (`Image.Type.Filled` equivalent) driving `Node::width` or `Node::height`.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiFilledBar {
    pub frac: f32,
    pub horizontal: bool,
}

/// Attaches [`Button`], [`Hovered`], click-to-focus [`UiTextInput`] observers, and border tinting.
pub fn attach_text_input_observers(ec: &mut EntityCommands) {
    ec.insert((
        Button,
        Hovered::default(),
        observe(
            |activate: On<Activate>,
             mut focus: ResMut<InputFocus>,
             mut inputs: Query<(Entity, &mut UiTextInput)>| {
                focus.set(activate.entity, FocusCause::Pressed);
                for (e, mut inp) in &mut inputs {
                    inp.focused = e == activate.entity;
                }
            },
        ),
    ));
}

/// Attaches pointer press/drag normalized evaluation observers to a [`UiSlider`] entity.
pub fn attach_slider_observers(ec: &mut EntityCommands) {
    ec.insert((
        Button,
        Hovered::default(),
        observe(
            |press: On<PointerPress>,
             mut sliders: Query<(&mut UiSlider, &ComputedNode, &UiGlobalTransform)>,
             mut out: MessageWriter<UiSliderChanged>,
             mut nodes: Query<&mut Node>,
             mut texts: Query<&mut Text>| {
                apply_slider_pointer(
                    press.entity,
                    press.pointer.position,
                    &mut sliders,
                    &mut out,
                    &mut nodes,
                    &mut texts,
                );
            },
        ),
        observe(
            |drag: On<PointerDrag>,
             mut sliders: Query<(&mut UiSlider, &ComputedNode, &UiGlobalTransform)>,
             mut out: MessageWriter<UiSliderChanged>,
             mut nodes: Query<&mut Node>,
             mut texts: Query<&mut Text>| {
                apply_slider_pointer(
                    drag.entity,
                    drag.pointer.position,
                    &mut sliders,
                    &mut out,
                    &mut nodes,
                    &mut texts,
                );
            },
        ),
    ));
}

/// Forwards click/drag pointer events on a slider's `Handle` child directly to `slider_entity`.
pub fn attach_slider_handle_observers(handle_cmd: &mut EntityCommands, slider_entity: Entity) {
    handle_cmd.insert((
        Hovered::default(),
        observe(
            move |press: On<PointerPress>,
                  mut sliders: Query<(&mut UiSlider, &ComputedNode, &UiGlobalTransform)>,
                  mut out: MessageWriter<UiSliderChanged>,
                  mut nodes: Query<&mut Node>,
                  mut texts: Query<&mut Text>| {
                apply_slider_pointer(
                    slider_entity,
                    press.pointer.position,
                    &mut sliders,
                    &mut out,
                    &mut nodes,
                    &mut texts,
                );
            },
        ),
        observe(
            move |drag: On<PointerDrag>,
                  mut sliders: Query<(&mut UiSlider, &ComputedNode, &UiGlobalTransform)>,
                  mut out: MessageWriter<UiSliderChanged>,
                  mut nodes: Query<&mut Node>,
                  mut texts: Query<&mut Text>| {
                apply_slider_pointer(
                    slider_entity,
                    drag.pointer.position,
                    &mut sliders,
                    &mut out,
                    &mut nodes,
                    &mut texts,
                );
            },
        ),
    ));
}

fn apply_slider_pointer(
    entity: Entity,
    pointer_logical: Vec2,
    sliders: &mut Query<(&mut UiSlider, &ComputedNode, &UiGlobalTransform)>,
    out: &mut MessageWriter<UiSliderChanged>,
    nodes: &mut Query<&mut Node>,
    texts: &mut Query<&mut Text>,
) {
    let Ok((mut slider, computed, gtf)) = sliders.get_mut(entity) else {
        return;
    };
    let Some(inv) = gtf.try_inverse() else {
        return;
    };
    let inv_scale = computed.inverse_scale_factor.max(1e-4);
    let phys_pos = pointer_logical / inv_scale;
    let local = inv.transform_point2(phys_pos);
    let norm = (local.x / computed.size().x.max(1.0) + 0.5).clamp(0.0, 1.0);
    let changed = slider.set_normalized(norm);
    sync_one_slider_visuals(&slider, nodes, texts);
    if changed {
        out.write(UiSliderChanged {
            entity,
            tag: slider.tag.clone(),
            value: slider.value,
            normalized: slider.normalized(),
        });
    }
}

/// Pushes current `slider` value to its fill bar, thumb handle, and optional percentage text.
pub fn sync_one_slider_visuals(
    slider: &UiSlider,
    nodes: &mut Query<&mut Node>,
    texts: &mut Query<&mut Text>,
) {
    let pct = (slider.normalized() * 100.0).clamp(0.0, 100.0);
    if let Some(fill_e) = slider.fill_entity
        && let Ok(mut n) = nodes.get_mut(fill_e)
    {
        n.left = Val::Px(0.0);
        n.top = Val::Px(0.0);
        n.width = Val::Percent(pct);
        n.height = Val::Percent(100.0);
    }
    if let Some(handle_e) = slider.handle_entity
        && let Ok(mut n) = nodes.get_mut(handle_e)
    {
        n.left = Val::Percent(pct + slider.handle_origin_left_pct);
    }
    if let Some(lbl_e) = slider.label_entity
        && let Ok(mut t) = texts.get_mut(lbl_e)
    {
        let display = if slider.max <= 1.01 {
            format!("{:.0}%", pct)
        } else {
            format!("{:.0}", slider.value)
        };
        if t.0 != display {
            t.0 = display;
        }
    }
}

type SelectableColorsItem<'w> = (
    &'w Hovered,
    Has<Pressed>,
    &'w UiSelectableColors,
    Option<&'w mut BackgroundColor>,
    Option<&'w mut ImageNode>,
);

fn style_selectable_colors(mut q: Query<SelectableColorsItem, With<Button>>) {
    for (hovered, pressed, sel, bg_opt, img_opt) in &mut q {
        let idx = if pressed {
            2
        } else if hovered.get() {
            1
        } else {
            0
        };
        let c = sel.colors[idx];
        let base = sel.base_tint.to_srgba();
        let combined = Color::srgba(
            c[0] * base.red,
            c[1] * base.green,
            c[2] * base.blue,
            (c[3] * base.alpha).clamp(0.0, 1.0),
        );
        if let Some(mut img) = img_opt {
            if img.color != combined {
                img.color = combined;
            }
        } else if let Some(mut bg) = bg_opt
            && base.alpha > 0.004
            && bg.0.alpha() > 0.004
            && bg.0 != combined
        {
            bg.0 = combined;
        }
    }
}

pub(crate) fn handle_text_input_typing(
    mut focus: ResMut<InputFocus>,
    mut key_events: MessageReader<KeyboardInput>,
    mut inputs: Query<(Entity, &mut UiTextInput)>,
    mut out: MessageWriter<UiTextInputChanged>,
) {
    let focused_entity = focus.get();
    for (e, mut inp) in &mut inputs {
        inp.focused = focused_entity == Some(e);
    }

    let Some(target) = focused_entity else {
        key_events.clear();
        return;
    };
    let Ok((_, mut inp)) = inputs.get_mut(target) else {
        key_events.clear();
        return;
    };

    for ev in key_events.read() {
        if ev.state != ButtonState::Pressed {
            continue;
        }
        match &ev.logical_key {
            Key::Backspace => {
                if inp.value.pop().is_some() {
                    out.write(UiTextInputChanged {
                        entity: target,
                        tag: inp.tag.clone(),
                        value: inp.value.clone(),
                        submitted: false,
                    });
                }
            }
            Key::Enter => {
                if inp.submit_on_enter {
                    inp.focused = false;
                    focus.clear();
                    out.write(UiTextInputChanged {
                        entity: target,
                        tag: inp.tag.clone(),
                        value: inp.value.clone(),
                        submitted: true,
                    });
                }
            }
            Key::Escape => {
                inp.focused = false;
                focus.clear();
            }
            Key::Space => {
                push_char_if_fits(&mut inp, ' ', target, &mut out);
            }
            _ => {
                if let Some(ref txt) = ev.text {
                    for ch in txt.chars() {
                        if !ch.is_control() {
                            push_char_if_fits(&mut inp, ch, target, &mut out);
                        }
                    }
                }
            }
        }
    }
}

fn push_char_if_fits(
    inp: &mut UiTextInput,
    ch: char,
    entity: Entity,
    out: &mut MessageWriter<UiTextInputChanged>,
) {
    let (char_count, added) = if inp.count_utf16_units {
        (inp.value.encode_utf16().count(), ch.len_utf16())
    } else {
        (inp.value.chars().count(), 1)
    };
    if inp.max_len > 0 && char_count.saturating_add(added) > inp.max_len {
        return;
    }
    inp.value.push(ch);
    out.write(UiTextInputChanged {
        entity,
        tag: inp.tag.clone(),
        value: inp.value.clone(),
        submitted: false,
    });
}

#[derive(bevy::ecs::query::QueryData)]
#[query_data(mutable)]
struct TextInputVisuals {
    input: &'static UiTextInput,
    border: Option<&'static mut BorderColor>,
    placeholder: Option<&'static UiTextInputPlaceholder>,
}

fn sync_text_input_visuals(
    mut inputs: Query<TextInputVisuals, Changed<UiTextInput>>,
    mut texts: Query<(&mut Text, &mut TextColor)>,
    mut placeholders: Query<(&mut Visibility, &mut Node)>,
) {
    for visuals in &mut inputs {
        let inp = visuals.input;
        let placeholder = visuals.placeholder;
        if let Some(placeholder) = placeholder
            && let Ok((mut visibility, mut node)) = placeholders.get_mut(placeholder.0)
        {
            let show = inp.value.is_empty();
            *visibility = if show {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
            node.display = if show { Display::Flex } else { Display::None };
        }
        if let Some(mut bc) = visuals.border {
            bc.set_all(if inp.focused {
                inp.focused_border
            } else {
                inp.normal_border
            });
        }
        if let Some(text_e) = inp.text_entity
            && let Ok((mut t, mut tc)) = texts.get_mut(text_e)
        {
            let (display, color) = if inp.value.is_empty() && !inp.focused && placeholder.is_none()
            {
                (
                    inp.placeholder.clone(),
                    Color::srgba(0.66, 0.72, 0.82, 0.85),
                )
            } else {
                let core = if inp.is_password {
                    "*".repeat(inp.value.chars().count())
                } else {
                    inp.value.clone()
                };
                let shown = if inp.focused {
                    format!("{core}|")
                } else {
                    core
                };
                (shown, Color::WHITE)
            };
            if t.0 != display {
                t.0 = display;
            }
            tc.0 = color;
        }
    }
}

fn sync_toggle_visuals(
    toggles: Query<&UiToggle, Changed<UiToggle>>,
    mut vis_q: Query<&mut Visibility>,
) {
    for tog in &toggles {
        if let Some(on_e) = tog.on_entity
            && let Ok(mut v) = vis_q.get_mut(on_e)
        {
            *v = if tog.active {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
        if let Some(off_e) = tog.off_entity
            && let Ok(mut v) = vis_q.get_mut(off_e)
        {
            *v = if tog.active {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
        }
    }
}

fn sync_filled_bars(mut bars: Query<(&UiFilledBar, &mut Node), Changed<UiFilledBar>>) {
    for (bar, mut node) in &mut bars {
        let pct = (bar.frac.clamp(0.0, 1.0)) * 100.0;
        if bar.horizontal {
            node.width = Val::Percent(pct);
        } else {
            node.height = Val::Percent(pct);
        }
    }
}

/// Attaches LMB pointer-drag scrolling alongside `MouseWheel` scrolling on a [`UiScrollArea`].
pub fn attach_scroll_drag_observers(ec: &mut EntityCommands) {
    ec.insert(observe(
        |drag: On<PointerDrag>,
         mut areas: Query<(&UiScrollArea, &Node, &ComputedNode, &mut ScrollPosition)>| {
            if drag.button != PointerButton::Primary {
                return;
            }
            let Ok((area, node, computed, mut pos)) = areas.get_mut(drag.entity) else {
                return;
            };
            apply_scroll_drag_delta(area, node, computed, &mut pos, drag.delta);
        },
    ));
}

fn apply_scroll_drag_delta(
    area: &UiScrollArea,
    node: &Node,
    computed: &ComputedNode,
    pos: &mut ScrollPosition,
    delta_logical: Vec2,
) {
    let inv = computed.inverse_scale_factor.max(1e-4);
    let max_scroll_y = ((computed.content_size().y - computed.size().y) * inv).max(0.0);
    let max_scroll_x = ((computed.content_size().x - computed.size().x) * inv).max(0.0);
    let speed = area.speed_px.max(1.0);
    if node.overflow.y == OverflowAxis::Scroll {
        pos.y = (pos.y - delta_logical.y * speed).clamp(0.0, max_scroll_y);
    }
    if node.overflow.x == OverflowAxis::Scroll {
        pos.x = (pos.x - delta_logical.x * speed).clamp(0.0, max_scroll_x);
    }
}

fn update_scroll_areas(
    mut wheels: MessageReader<MouseWheel>,
    mut areas: Query<(
        &UiScrollArea,
        &Hovered,
        &Node,
        &ComputedNode,
        &mut ScrollPosition,
    )>,
) {
    let mut delta_x = 0.0_f32;
    let mut delta_y = 0.0_f32;
    for w in wheels.read() {
        let mult = match w.unit {
            MouseScrollUnit::Line => 36.0,
            MouseScrollUnit::Pixel => 1.0,
        };
        delta_x += w.x * mult;
        delta_y += w.y * mult;
    }
    if delta_y.abs() <= 1e-4 && delta_x.abs() <= 1e-4 {
        return;
    }

    for (area, hovered, node, computed, mut pos) in &mut areas {
        if !hovered.get() {
            continue;
        }
        let inv = computed.inverse_scale_factor.max(1e-4);
        let max_scroll_y = ((computed.content_size().y - computed.size().y) * inv).max(0.0);
        let max_scroll_x = ((computed.content_size().x - computed.size().x) * inv).max(0.0);
        let horizontal = node.overflow.x == OverflowAxis::Scroll;
        let vertical = node.overflow.y == OverflowAxis::Scroll;
        let speed = area.speed_px.max(1.0);
        if vertical {
            pos.y = (pos.y - delta_y * speed).clamp(0.0, max_scroll_y);
        }
        if horizontal {
            // A regular wheel also operates horizontal-only Unity ScrollRects.
            let delta = if vertical || delta_x.abs() > 1e-4 {
                delta_x
            } else {
                delta_y
            };
            pos.x = (pos.x - delta * speed).clamp(0.0, max_scroll_x);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::input::keyboard::KeyCode;

    #[test]
    fn scroll_wheel_respects_native_axes_and_bounds() {
        let mut app = App::new();
        app.add_message::<MouseWheel>()
            .add_systems(Update, update_scroll_areas);
        let computed = ComputedNode {
            size: Vec2::new(100.0, 100.0),
            content_size: Vec2::new(300.0, 400.0),
            inverse_scale_factor: 1.0,
            ..default()
        };
        let mut spawn_area = |overflow| {
            app.world_mut()
                .spawn((
                    UiScrollArea { speed_px: 1.0 },
                    Hovered(true),
                    Node {
                        overflow,
                        ..default()
                    },
                    computed,
                    ScrollPosition::default(),
                ))
                .id()
        };
        let horizontal = spawn_area(Overflow::scroll_x());
        let vertical = spawn_area(Overflow::scroll_y());
        let both = spawn_area(Overflow::scroll());
        let disabled = spawn_area(Overflow::clip());

        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: -2.0,
            y: -3.0,
            phase: bevy::input::touch::TouchPhase::Moved,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(
            app.world().get::<ScrollPosition>(horizontal).unwrap().0,
            Vec2::new(72.0, 0.0)
        );
        assert_eq!(
            app.world().get::<ScrollPosition>(vertical).unwrap().0,
            Vec2::new(0.0, 108.0)
        );
        assert_eq!(
            app.world().get::<ScrollPosition>(both).unwrap().0,
            Vec2::new(72.0, 108.0)
        );
        assert_eq!(
            app.world().get::<ScrollPosition>(disabled).unwrap().0,
            Vec2::ZERO
        );

        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Pixel,
            x: 0.0,
            y: -1000.0,
            phase: bevy::input::touch::TouchPhase::Moved,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(
            app.world().get::<ScrollPosition>(horizontal).unwrap().x,
            200.0
        );
        assert_eq!(
            app.world().get::<ScrollPosition>(horizontal).unwrap().y,
            0.0
        );
        assert_eq!(
            app.world().get::<ScrollPosition>(vertical).unwrap().y,
            300.0
        );
    }

    #[test]
    fn slider_normalization_clamps_to_bounds() {
        let mut s = UiSlider {
            tag: "music".into(),
            min: 0.0,
            max: 1.0,
            value: 0.5,
            fill_entity: None,
            handle_entity: None,
            label_entity: None,
            handle_origin_left_pct: 0.0,
        };
        assert!((s.normalized() - 0.5).abs() < 1e-4);
        assert!(s.set_normalized(1.4));
        assert!((s.value - 1.0).abs() < 1e-4);
        assert!(s.set_normalized(-0.5));
        assert!(s.value.abs() < 1e-4);
    }

    #[test]
    fn slider_handle_origin_offset_keeps_thumb_inside_track() {
        let mut world = World::new();
        let fill = world.spawn(Node::default()).id();
        let handle = world.spawn(Node::default()).id();
        let label = world.spawn(Text::default()).id();
        let s = UiSlider {
            tag: "speaker".into(),
            min: 0.0,
            max: 2.0,
            value: 0.0,
            fill_entity: Some(fill),
            handle_entity: Some(handle),
            label_entity: Some(label),
            handle_origin_left_pct: -13.63,
        };
        let sync = |w: &mut World, val: f32| {
            let mut slider = s.clone();
            slider.value = val;
            let _ = w.run_system_once(move |mut nq: Query<&mut Node>, mut tq: Query<&mut Text>| {
                sync_one_slider_visuals(&slider, &mut nq, &mut tq);
            });
        };
        sync(&mut world, 0.0);
        assert_eq!(world.get::<Node>(handle).unwrap().left, Val::Percent(-13.63));
        assert_eq!(world.get::<Node>(fill).unwrap().width, Val::Percent(0.0));

        sync(&mut world, 2.0);
        assert_eq!(
            world.get::<Node>(handle).unwrap().left,
            Val::Percent(100.0 - 13.63)
        );
        assert_eq!(world.get::<Node>(fill).unwrap().width, Val::Percent(100.0));
        assert_eq!(world.get::<Text>(label).unwrap().0, "2");
    }

    #[test]
    fn text_input_accepts_typing_and_backspace_when_focused() {
        let mut app = App::new();
        app.init_resource::<InputFocus>()
            .add_message::<KeyboardInput>()
            .add_message::<UiTextInputChanged>()
            .add_message::<UiSliderChanged>()
            .add_message::<UiToggleChanged>()
            .add_systems(
                Update,
                (handle_text_input_typing, sync_text_input_visuals).chain(),
            );

        let text_e = app
            .world_mut()
            .spawn((Text::default(), TextColor::WHITE))
            .id();
        let inp_e = app
            .world_mut()
            .spawn(UiTextInput {
                tag: "callsign".into(),
                value: "Hi".into(),
                max_len: 8,
                text_entity: Some(text_e),
                ..default()
            })
            .id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(inp_e, FocusCause::Pressed);

        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: Key::Character("!".into()),
            state: ButtonState::Pressed,
            text: Some("!".into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();

        assert_eq!(app.world().get::<UiTextInput>(inp_e).unwrap().value, "Hi!");
        assert_eq!(app.world().get::<Text>(text_e).unwrap().0, "Hi!|");

        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Backspace,
            logical_key: Key::Backspace,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();

        assert_eq!(app.world().get::<UiTextInput>(inp_e).unwrap().value, "Hi");
    }

    #[test]
    fn native_input_limit_counts_utf16_without_splitting_surrogate_pairs() {
        let mut app = App::new();
        app.init_resource::<InputFocus>()
            .add_message::<KeyboardInput>()
            .add_message::<UiTextInputChanged>()
            .add_systems(Update, handle_text_input_typing);
        let entity = app
            .world_mut()
            .spawn(UiTextInput {
                value: "0123456789".into(),
                max_len: 12,
                count_utf16_units: true,
                ..default()
            })
            .id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(entity, FocusCause::Pressed);
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::KeyA,
            logical_key: Key::Character("😀x".into()),
            state: ButtonState::Pressed,
            text: Some("😀x".into()),
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
        app.update();
        assert_eq!(
            app.world().get::<UiTextInput>(entity).unwrap().value,
            "0123456789😀"
        );
    }

    #[test]
    fn scroll_drag_respects_native_axes_and_bounds() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let computed = ComputedNode {
            size: Vec2::new(100.0, 100.0),
            content_size: Vec2::new(300.0, 400.0),
            inverse_scale_factor: 1.0,
            ..default()
        };
        let spawn_area = |world: &mut World, overflow| {
            let e = world
                .spawn((
                    UiScrollArea { speed_px: 1.0 },
                    Hovered(true),
                    Node {
                        overflow,
                        ..default()
                    },
                    computed,
                    ScrollPosition::default(),
                ))
                .id();
            let _ = world.run_system_once(move |mut commands: Commands| {
                let mut ec = commands.entity(e);
                attach_scroll_drag_observers(&mut ec);
            });
            e
        };
        let vertical = spawn_area(app.world_mut(), Overflow::scroll_y());
        let horizontal = spawn_area(app.world_mut(), Overflow::scroll_x());

        let ptr = bevy::picking::events::Pointer::new(
            bevy::picking::pointer::PointerId::Mouse,
            bevy::picking::pointer::Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1920,
                    height: 1080,
                },
                position: Vec2::ZERO,
            },
        );
        app.world_mut().trigger(PointerDrag {
            entity: vertical,
            pointer: ptr.clone(),
            button: PointerButton::Primary,
            distance: Vec2::new(0.0, -50.0),
            delta: Vec2::new(20.0, -50.0),
        });
        assert_eq!(app.world().get::<ScrollPosition>(vertical).unwrap().0, Vec2::new(0.0, 50.0));

        // Secondary mouse drag must not scroll
        app.world_mut().trigger(PointerDrag {
            entity: vertical,
            pointer: ptr.clone(),
            button: PointerButton::Secondary,
            distance: Vec2::new(0.0, -50.0),
            delta: Vec2::new(0.0, -50.0),
        });
        assert_eq!(app.world().get::<ScrollPosition>(vertical).unwrap().0, Vec2::new(0.0, 50.0));

        app.world_mut().trigger(PointerDrag {
            entity: horizontal,
            pointer: ptr,
            button: PointerButton::Primary,
            distance: Vec2::new(-500.0, -40.0),
            delta: Vec2::new(-500.0, -40.0),
        });
        assert_eq!(app.world().get::<ScrollPosition>(horizontal).unwrap().0, Vec2::new(200.0, 0.0));
    }

    #[test]
    fn text_input_zero_max_len_is_unlimited() {
        let mut app = App::new();
        app.init_resource::<InputFocus>()
            .add_message::<KeyboardInput>()
            .add_message::<UiTextInputChanged>()
            .add_systems(Update, handle_text_input_typing);
        let entity = app
            .world_mut()
            .spawn(UiTextInput {
                value: String::new(),
                max_len: 0,
                count_utf16_units: true,
                ..default()
            })
            .id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(entity, FocusCause::Pressed);
        for ch in ["a", "b", "c", "d"] {
            app.world_mut().write_message(KeyboardInput {
                key_code: KeyCode::KeyA,
                logical_key: Key::Character(ch.into()),
                state: ButtonState::Pressed,
                text: Some(ch.into()),
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            app.update();
        }
        assert_eq!(app.world().get::<UiTextInput>(entity).unwrap().value, "abcd");
    }
}
