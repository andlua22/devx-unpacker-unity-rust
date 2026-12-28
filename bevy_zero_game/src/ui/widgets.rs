//! Pure-Bevy 0.20.1 retained interactive UI widgets for replicated Unity uGUI panels:
//! selectable color state machine, text input field, horizontal slider, toggle/radio state,
//! mouse-wheel scroll container with its bar, filled progress bar, item cell, count
//! stepper and hold button.

use std::collections::HashMap;

use bevy::input::ButtonState;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::input_focus::{FocusCause, InputFocus};
use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::{Pressed, ScrollPosition, UiGlobalTransform};
use bevy::ui_widgets::{Activate, Button, observe};

use crate::config::{GameConfigs, resolve_assets_root};

/// Registers all Pure-Bevy widget interaction and synchronization systems.
pub struct UiWidgetsRuntimePlugin;

impl Plugin for UiWidgetsRuntimePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<UiTextInputChanged>()
            .add_message::<UiSliderChanged>()
            .add_message::<UiToggleChanged>()
            .add_message::<UiStepperChanged>()
            .add_message::<UiHeld>()
            .init_resource::<ItemIcons>()
            .add_systems(
                Update,
                (
                    style_selectable_colors,
                    handle_text_input_typing,
                    sync_text_input_visuals,
                    sync_toggle_visuals,
                    update_scroll_areas,
                    sync_scroll_bars.after(update_scroll_areas),
                    sync_steppers,
                    // These two set bars' fills.
                    (sync_item_cells, tick_hold_buttons).before(sync_filled_bars),
                    sync_filled_bars,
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
            // A held key sends or leaves only once.
            Key::Enter => {
                if inp.submit_on_enter && !ev.repeat {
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
            Key::Escape if !ev.repeat => {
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

/// Item icon paths by item id, looked up once.
#[derive(Resource, Default)]
pub struct ItemIcons {
    stems: Option<HashMap<String, String>>,
    paths: HashMap<i32, String>,
}

impl ItemIcons {
    pub fn path(&mut self, configs: &GameConfigs, item_id: i32) -> Option<String> {
        if let Some(path) = self.paths.get(&item_id) {
            return Some(path.clone());
        }
        let item = configs.item_cfgs.iter().find(|item| item.id == item_id)?;
        let root = resolve_assets_root();
        let stems = self
            .stems
            .get_or_insert_with(|| GameConfigs::build_ui_icon_stem_index(&root));
        let path = configs.resolve_inventory_icon(item, &root, stems)?;
        self.paths.insert(item_id, path.clone());
        Some(path)
    }
}

/// One item in a list or a grid: its icon, how many there are and how worn it
/// is. The nodes are the cell's own ([`spawn_item_cell`]) or a panel prefab's.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiItemCell {
    /// 0 for an empty cell.
    pub item_id: i32,
    /// Written only when there is more than one.
    pub count: i32,
    /// The share of durability left; `None` shows no bar.
    pub wear: Option<f32>,
    /// Carries an `ImageNode`.
    pub icon: Entity,
    pub count_text: Entity,
    pub wear_bar: Entity,
    /// The part of the bar that shrinks; carries a [`UiFilledBar`].
    pub wear_fill: Entity,
}

/// A square cell of `size`. Put it in a row or a grid with `ChildOf`.
#[allow(dead_code)]
pub fn spawn_item_cell(
    commands: &mut Commands,
    size: Val,
    item_id: i32,
    count: i32,
    wear: Option<f32>,
) -> Entity {
    let icon = commands
        .spawn((
            Pickable::IGNORE,
            ImageNode::default(),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(10.0),
                top: Val::Percent(10.0),
                width: Val::Percent(80.0),
                height: Val::Percent(80.0),
                ..default()
            },
        ))
        .id();
    let count_text = commands
        .spawn((
            Pickable::IGNORE,
            Text::default(),
            TextFont {
                font: bevy::text::FontSource::sans_serif(),
                font_size: bevy::text::FontSize::Px(14.0),
                ..default()
            },
            TextColor::WHITE,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(3.0),
                bottom: Val::Px(5.0),
                ..default()
            },
        ))
        .id();
    let wear_fill = commands
        .spawn((
            Pickable::IGNORE,
            UiFilledBar {
                frac: 1.0,
                horizontal: true,
            },
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            },
            BackgroundColor(Color::srgb(0.45, 0.85, 0.35)),
        ))
        .id();
    let wear_bar = commands
        .spawn((
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(8.0),
                bottom: Val::Px(2.0),
                width: Val::Percent(84.0),
                height: Val::Px(3.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.75)),
        ))
        .add_child(wear_fill)
        .id();
    commands
        .spawn((
            UiItemCell {
                item_id,
                count,
                wear,
                icon,
                count_text,
                wear_bar,
                wear_fill,
            },
            Node {
                width: size,
                height: size,
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::srgba(0.08, 0.11, 0.15, 0.9)),
        ))
        .add_children(&[icon, count_text, wear_bar])
        .id()
}

fn sync_item_cells(
    cells: Query<&UiItemCell, Changed<UiItemCell>>,
    mut icons: ResMut<ItemIcons>,
    configs: Option<Res<GameConfigs>>,
    assets: Option<Res<AssetServer>>,
    (mut images, mut texts): (Query<&mut ImageNode>, Query<&mut Text>),
    mut nodes: Query<&mut Node>,
    mut bars: Query<&mut UiFilledBar>,
) {
    for cell in &cells {
        let path = configs
            .as_deref()
            .and_then(|configs| icons.path(configs, cell.item_id));
        if let Some(path) = &path
            && let Some(assets) = &assets
            && let Ok(mut image) = images.get_mut(cell.icon)
        {
            image.image = assets.load(path.clone());
        }
        if let Ok(mut node) = nodes.get_mut(cell.icon) {
            node.display = if path.is_some() {
                Display::Flex
            } else {
                Display::None
            };
        }
        if let Ok(mut text) = texts.get_mut(cell.count_text) {
            text.0 = if cell.item_id != 0 && cell.count > 1 {
                cell.count.to_string()
            } else {
                String::new()
            };
        }
        let wear = cell.wear.filter(|_| cell.item_id != 0);
        if let Ok(mut node) = nodes.get_mut(cell.wear_bar) {
            node.display = if wear.is_some() {
                Display::Flex
            } else {
                Display::None
            };
        }
        if let (Some(wear), Ok(mut bar)) = (wear, bars.get_mut(cell.wear_fill)) {
            bar.frac = wear.clamp(0.0, 1.0);
        }
    }
}

/// The smallest a scroll bar's handle gets, as a share of the bar.
const MIN_HANDLE: f32 = 0.08;

/// The bar beside a scrolling list: its handle shows where the view is and how
/// much of the content it holds, and pressing or dragging the bar scrolls.
#[derive(Component, Clone, Copy, Debug)]
pub struct UiScrollBar {
    /// The [`UiScrollArea`] it drives.
    pub area: Entity,
    pub handle: Entity,
}

/// The handle's height and top as shares of the bar, or `None` when the content
/// fits the view.
fn scroll_handle(view: f32, content: f32, position: f32) -> Option<(f32, f32)> {
    if content <= view + 0.5 || view <= 0.0 {
        return None;
    }
    let height = (view / content).max(MIN_HANDLE);
    let at = (position / (content - view)).clamp(0.0, 1.0);
    Some((height, at * (1.0 - height)))
}

fn sync_scroll_bars(
    bars: Query<&UiScrollBar>,
    areas: Query<(&ComputedNode, &ScrollPosition)>,
    mut nodes: Query<&mut Node>,
) {
    for bar in &bars {
        let Ok((computed, position)) = areas.get(bar.area) else {
            continue;
        };
        let Ok(mut node) = nodes.get_mut(bar.handle) else {
            continue;
        };
        let inv = computed.inverse_scale_factor.max(1e-4);
        let mut handle = node.clone();
        match scroll_handle(
            computed.size().y * inv,
            computed.content_size().y * inv,
            position.y,
        ) {
            Some((height, top)) => {
                handle.display = Display::Flex;
                handle.height = Val::Percent(height * 100.0);
                handle.top = Val::Percent(top * 100.0);
            }
            None => handle.display = Display::None,
        }
        node.set_if_neq(handle);
    }
}

/// Scrolls the bar's list so that the handle's middle comes under the pointer.
fn scroll_to_pointer(
    bar_entity: Entity,
    pointer_logical: Vec2,
    bars: &Query<(&UiScrollBar, &ComputedNode, &UiGlobalTransform)>,
    areas: &mut Query<(&ComputedNode, &mut ScrollPosition)>,
) {
    let Ok((bar, track, transform)) = bars.get(bar_entity) else {
        return;
    };
    let (Ok((computed, mut position)), Some(inverse)) =
        (areas.get_mut(bar.area), transform.try_inverse())
    else {
        return;
    };
    let inv = computed.inverse_scale_factor.max(1e-4);
    let (view, content) = (computed.size().y * inv, computed.content_size().y * inv);
    let Some((height, _)) = scroll_handle(view, content, position.y) else {
        return;
    };
    let physical = pointer_logical / track.inverse_scale_factor.max(1e-4);
    let at = inverse.transform_point2(physical).y / track.size().y.max(1.0) + 0.5;
    let share = ((at - height * 0.5) / (1.0 - height).max(1e-4)).clamp(0.0, 1.0);
    position.y = share * (content - view);
}

/// A vertical list that scrolls by wheel, drag or its bar. Returns the list's
/// root, to be placed, and its viewport, to hold the rows; a row needs
/// `flex_shrink: 0.0` so that rows overflow instead of squeezing.
pub fn spawn_scroll_list(commands: &mut Commands, width: Val, height: Val) -> (Entity, Entity) {
    let mut viewport = commands.spawn((
        UiScrollArea { speed_px: 1.0 },
        Hovered::default(),
        ScrollPosition::default(),
        Node {
            flex_grow: 1.0,
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            overflow: Overflow::scroll_y(),
            ..default()
        },
    ));
    attach_scroll_drag_observers(&mut viewport);
    let viewport = viewport.id();
    let handle = commands
        .spawn((
            Pickable::IGNORE,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.95, 0.72, 0.25, 0.9)),
        ))
        .id();
    let bar = commands
        .spawn((
            UiScrollBar {
                area: viewport,
                handle,
            },
            Node {
                width: Val::Px(12.0),
                height: Val::Percent(100.0),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
            observe(
                |press: On<PointerPress>,
                 bars: Query<(&UiScrollBar, &ComputedNode, &UiGlobalTransform)>,
                 mut areas: Query<(&ComputedNode, &mut ScrollPosition)>| {
                    scroll_to_pointer(press.entity, press.pointer.position, &bars, &mut areas);
                },
            ),
            observe(
                |drag: On<PointerDrag>,
                 bars: Query<(&UiScrollBar, &ComputedNode, &UiGlobalTransform)>,
                 mut areas: Query<(&ComputedNode, &mut ScrollPosition)>| {
                    scroll_to_pointer(drag.entity, drag.pointer.position, &bars, &mut areas);
                },
            ),
        ))
        .add_child(handle)
        .id();
    let root = commands
        .spawn(Node {
            width,
            height,
            flex_direction: FlexDirection::Row,
            ..default()
        })
        .add_children(&[viewport, bar])
        .id();
    (root, viewport)
}

/// A count chosen with two buttons, such as how many of a stack to split off.
#[derive(Component, Clone, Debug)]
pub struct UiStepper {
    pub tag: String,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    /// The `Text` that shows the value.
    pub label: Option<Entity>,
}

/// A player changed a [`UiStepper`].
#[allow(dead_code)]
#[derive(Message, Clone, Debug)]
pub struct UiStepperChanged {
    pub entity: Entity,
    pub tag: String,
    pub value: i32,
}

/// Makes `ec` the button that adds `delta` to the stepper.
pub fn attach_stepper_button(ec: &mut EntityCommands, stepper: Entity, delta: i32) {
    ec.insert((
        Button,
        Hovered::default(),
        observe(
            move |_: On<Activate>,
                  mut steppers: Query<&mut UiStepper>,
                  mut out: MessageWriter<UiStepperChanged>| {
                let Ok(mut s) = steppers.get_mut(stepper) else {
                    return;
                };
                let value = s.value.saturating_add(delta).min(s.max).max(s.min);
                if value != s.value {
                    s.value = value;
                    out.write(UiStepperChanged {
                        entity: stepper,
                        tag: s.tag.clone(),
                        value,
                    });
                }
            },
        ),
    ));
}

/// A `- value +` row.
#[allow(dead_code)]
pub fn spawn_stepper(commands: &mut Commands, tag: &str, value: i32, min: i32, max: i32) -> Entity {
    let font = TextFont {
        font: bevy::text::FontSource::sans_serif(),
        font_size: bevy::text::FontSize::Px(18.0),
        ..default()
    };
    let label = commands
        .spawn((Text::default(), font.clone(), TextColor::WHITE))
        .id();
    let stepper = commands
        .spawn((
            UiStepper {
                tag: tag.to_owned(),
                value,
                min,
                max,
                label: Some(label),
            },
            Node {
                align_items: AlignItems::Center,
                column_gap: Val::Px(12.0),
                ..default()
            },
        ))
        .id();
    let [minus, plus] = [("-", -1), ("+", 1)].map(|(face, delta)| {
        let mut button = commands.spawn((
            Node {
                width: Val::Px(32.0),
                height: Val::Px(32.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgb(0.20, 0.28, 0.40)),
            children![(Pickable::IGNORE, Text::new(face), font.clone())],
        ));
        attach_stepper_button(&mut button, stepper, delta);
        button.id()
    });
    commands
        .entity(stepper)
        .add_children(&[minus, label, plus]);
    stepper
}

/// Keeps the value inside its range, which may have changed, and writes it.
fn sync_steppers(
    mut steppers: Query<&mut UiStepper, Changed<UiStepper>>,
    mut texts: Query<&mut Text>,
) {
    for mut stepper in &mut steppers {
        let value = stepper.value.min(stepper.max).max(stepper.min);
        if value != stepper.value {
            stepper.value = value;
        }
        if let Some(label) = stepper.label
            && let Ok(mut text) = texts.get_mut(label)
        {
            text.0 = value.to_string();
        }
    }
}

/// A button that acts once it has been held for `seconds`.
#[derive(Component, Clone, Debug)]
pub struct UiHoldButton {
    pub tag: String,
    pub seconds: f32,
    /// Time held in this press.
    pub held: f32,
    /// A [`UiFilledBar`] that fills while held.
    pub fill: Option<Entity>,
}

impl UiHoldButton {
    pub fn progress(&self) -> f32 {
        (self.held / self.seconds.max(1e-3)).min(1.0)
    }
}

/// A [`UiHoldButton`] was held long enough; one per press.
#[allow(dead_code)]
#[derive(Message, Clone, Debug)]
pub struct UiHeld {
    pub entity: Entity,
    pub tag: String,
}

#[allow(dead_code)]
pub fn attach_hold_button(
    ec: &mut EntityCommands,
    tag: &str,
    seconds: f32,
    fill: Option<Entity>,
) {
    ec.insert((
        Button,
        Hovered::default(),
        UiHoldButton {
            tag: tag.to_owned(),
            seconds,
            held: 0.0,
            fill,
        },
    ));
}

fn tick_hold_buttons(
    time: Option<Res<Time>>,
    mut buttons: Query<(Entity, &mut UiHoldButton, Has<Pressed>, Option<&Hovered>)>,
    mut bars: Query<&mut UiFilledBar>,
    mut out: MessageWriter<UiHeld>,
) {
    let Some(time) = time else {
        return;
    };
    for (entity, mut button, pressed, hovered) in &mut buttons {
        // Sliding off the button lets go of it.
        if pressed && hovered.is_none_or(Hovered::get) {
            if button.held >= button.seconds {
                continue;
            }
            button.held += time.delta_secs();
            if button.held >= button.seconds {
                out.write(UiHeld {
                    entity,
                    tag: button.tag.clone(),
                });
            }
        } else if button.held > 0.0 {
            button.held = 0.0;
        } else {
            continue;
        }
        if let Some(fill) = button.fill
            && let Ok(mut bar) = bars.get_mut(fill)
        {
            bar.frac = button.progress();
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

    fn pointer() -> bevy::picking::events::Pointer {
        bevy::picking::events::Pointer::new(
            bevy::picking::pointer::PointerId::Mouse,
            bevy::picking::pointer::Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1920,
                    height: 1080,
                },
                position: Vec2::ZERO,
            },
        )
    }

    #[test]
    fn an_item_cell_shows_its_icon_count_and_wear() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .add_systems(Update, sync_item_cells);
        let mut icons = ItemIcons::default();
        icons.paths.insert(7, "ui/seven.png".to_owned());
        app.insert_resource(icons)
            .insert_resource(crate::config::load_small_configs_for_tests());
        let cell = app
            .world_mut()
            .run_system_once(|mut commands: Commands| {
                spawn_item_cell(&mut commands, Val::Px(40.0), 7, 12, Some(0.25))
            })
            .unwrap();
        app.update();
        let parts = *app.world().get::<UiItemCell>(cell).unwrap();
        let shown = |app: &App, entity| app.world().get::<Node>(entity).unwrap().display;
        let image = app.world().get::<ImageNode>(parts.icon).unwrap();
        assert_eq!(image.image.path().unwrap().to_string(), "ui/seven.png");
        assert_eq!(app.world().get::<Text>(parts.count_text).unwrap().0, "12");
        assert_eq!(app.world().get::<UiFilledBar>(parts.wear_fill).unwrap().frac, 0.25);
        assert_eq!(shown(&app, parts.wear_bar), Display::Flex);

        let mut changed = app.world_mut().get_mut::<UiItemCell>(cell).unwrap();
        (changed.item_id, changed.count, changed.wear) = (0, 0, None);
        app.update();
        assert_eq!(shown(&app, parts.icon), Display::None);
        assert_eq!(shown(&app, parts.wear_bar), Display::None);
        assert_eq!(app.world().get::<Text>(parts.count_text).unwrap().0, "");
    }

    #[test]
    fn a_scroll_bar_follows_its_list_and_drives_it() {
        assert_eq!(scroll_handle(100.0, 100.0, 0.0), None);
        assert_eq!(scroll_handle(100.0, 400.0, 0.0), Some((0.25, 0.0)));
        assert_eq!(scroll_handle(100.0, 400.0, 300.0), Some((0.25, 0.75)));

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_systems(Update, sync_scroll_bars);
        let (_, viewport) = app
            .world_mut()
            .run_system_once(|mut commands: Commands| {
                spawn_scroll_list(&mut commands, Val::Px(100.0), Val::Px(100.0))
            })
            .unwrap();
        let mut bars = app.world_mut().query::<(Entity, &UiScrollBar)>();
        let (bar, parts) = bars.single(app.world()).map(|(e, b)| (e, *b)).unwrap();
        assert_eq!(parts.area, viewport);
        let size = |height, content| ComputedNode {
            size: Vec2::new(100.0, height),
            content_size: Vec2::new(100.0, content),
            inverse_scale_factor: 1.0,
            ..default()
        };
        app.world_mut()
            .entity_mut(viewport)
            .insert(size(100.0, 400.0));
        app.world_mut()
            .entity_mut(bar)
            .insert(size(100.0, 100.0));
        app.update();
        let handle = app.world().get::<Node>(parts.handle).unwrap();
        assert_eq!(handle.height, Val::Percent(25.0));
        assert_eq!(handle.display, Display::Flex);

        // The pointer at the bar's middle puts the handle's middle there.
        app.world_mut().trigger(PointerDrag {
            entity: bar,
            pointer: pointer(),
            button: PointerButton::Primary,
            distance: Vec2::ZERO,
            delta: Vec2::ZERO,
        });
        assert_eq!(app.world().get::<ScrollPosition>(viewport).unwrap().y, 150.0);
        app.update();
        let handle = app.world().get::<Node>(parts.handle).unwrap();
        assert_eq!(handle.top, Val::Percent(37.5));
    }

    #[test]
    fn a_stepper_stays_in_its_range() {
        let mut app = App::new();
        app.add_message::<UiStepperChanged>()
            .add_systems(Update, sync_steppers);
        let stepper = app
            .world_mut()
            .run_system_once(|mut commands: Commands| {
                spawn_stepper(&mut commands, "split", 1, 1, 2)
            })
            .unwrap();
        app.update();
        let children: Vec<_> = app.world().get::<Children>(stepper).unwrap().to_vec();
        let [minus, label, plus] = children[..] else {
            panic!("minus, value, plus");
        };
        for button in [minus, plus, plus] {
            app.world_mut().trigger(Activate { entity: button });
        }
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().0, "2");
        // Down at the floor is no change; up to the ceiling is one.
        let changes = app
            .world_mut()
            .resource_mut::<Messages<UiStepperChanged>>()
            .drain()
            .count();
        assert_eq!(changes, 1);
        app.world_mut().get_mut::<UiStepper>(stepper).unwrap().max = 1;
        app.update();
        assert_eq!(app.world().get::<UiStepper>(stepper).unwrap().value, 1);
    }

    #[test]
    fn a_hold_button_acts_once_per_press() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(100),
            ))
            .add_message::<UiHeld>()
            .add_systems(Update, tick_hold_buttons);
        let button = app
            .world_mut()
            .spawn(UiHoldButton {
                tag: "rescue".into(),
                seconds: 0.35,
                held: 0.0,
                fill: None,
            })
            .id();
        app.update();
        let mut held = 0;
        let mut frames = |app: &mut App, count| {
            for _ in 0..count {
                app.update();
                held += app
                    .world_mut()
                    .resource_mut::<Messages<UiHeld>>()
                    .drain()
                    .count();
            }
            held
        };
        app.world_mut().entity_mut(button).insert(Pressed);
        assert_eq!(frames(&mut app, 3), 0);
        assert_eq!(frames(&mut app, 5), 1);
        app.world_mut().entity_mut(button).remove::<Pressed>();
        assert_eq!(frames(&mut app, 1), 1);
        assert_eq!(app.world().get::<UiHoldButton>(button).unwrap().progress(), 0.0);
        app.world_mut().entity_mut(button).insert(Pressed);
        assert_eq!(frames(&mut app, 4), 2);
    }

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
