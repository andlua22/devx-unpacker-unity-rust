//! BagSplitPanel, ported from `SC.UI.BagSplitPanel` as the bag opens it: how
//! many of a stack to move into a slot of their own. The furnace, tool box,
//! recycler, car and base transport screens that also open it are not in this
//! build, so their buttons and the transport cost stay off.

use bevy::prelude::*;

use super::bag_split_panel_gen as generated;
use super::bag_split_panel_gen::slot;
use super::runtime::{
    self, ClosePorted, Modal, PortedArg, PortedEntry, PortedOpened, PortedPanel,
};
use crate::bag_mgr::BagMgr;
use crate::config::{GameConfigs, LocalizationDb};
use crate::ui::alert_box::AlertMgr;
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};
use crate::ui::widgets::{
    ItemIcons, UiTextInput, UiTextInputChanged, UiTextInputPlaceholder, attach_text_input_observers,
};

pub const PANEL: &str = generated::PANEL;
const INPUT_TAG: &str = "bag_split_count";
/// "Please split a correct number". [ARM64 0x143A1F4] [cfg.Strings]
const ALERT_WRONG_COUNT: i32 = 346;
/// "Bag is full": there is no slot for the new stack. The original leaves this
/// to its server. [DESIGNED]
const ALERT_BAG_FULL: i32 = 26;
/// Digits a count can have. The prefab's field has no limit. [DESIGNED]
const MAX_DIGITS: usize = 9;

/// The original's own plain fields.
#[derive(Resource, Default)]
pub struct State {
    pub instance_id: u64,
    pub use_num: i32,
    pub max_num: i32,
}

pub struct BagSplitPanelPlugin;

impl Plugin for BagSplitPanelPlugin {
    fn build(&self, app: &mut App) {
        runtime::register_panel(
            app,
            PortedEntry {
                name: generated::PANEL,
                asset: generated::ASSET,
                slots: generated::SLOTS,
                // And the input field, which takes a click to focus it.
                clicks: generated::CLICKS
                    .iter()
                    .map(|(slot, _)| *slot)
                    .chain([slot::INP_NUM])
                    .collect(),
            },
        );
        runtime::declare_modal(app, generated::PANEL, Modal::Popup);
        app.init_resource::<State>()
            .init_resource::<ItemIcons>()
            .add_message::<UiTextInputChanged>()
            .add_systems(Update, (on_open, on_input, on_click).chain());
    }
}

/// `onShow`. [ARM64 0x1438D54]
#[allow(clippy::too_many_arguments)]
fn on_open(
    mut commands: Commands,
    mut opened: MessageReader<PortedOpened>,
    mut state: ResMut<State>,
    panels: Query<(&PortedArg, &BoundUiPanel)>,
    bag: Option<Res<BagMgr>>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    mut icons: ResMut<ItemIcons>,
    assets: Res<AssetServer>,
    mut texts: Query<&mut Text>,
    mut visibility: Query<&mut Visibility>,
    mut layout: Query<&mut Node>,
    mut close: MessageWriter<ClosePorted>,
) {
    for opened in opened.read().filter(|o| o.panel == generated::PANEL) {
        let Ok((arg, panel)) = panels.get(opened.root) else {
            continue;
        };
        let item = bag
            .as_ref()
            .and_then(|bag| bag.item_by_ins(u64::from(arg.0)));
        let (Some(item), Some(configs), Some(l10n)) = (item, &configs, &l10n) else {
            close.write(ClosePorted(generated::PANEL));
            continue;
        };
        state.instance_id = item.ins_id;
        state.max_num = item.num;
        // Half, toward zero. [ARM64 0x1438D54]
        state.use_num = item.num / 2;

        let label = |at: usize, value: &str, texts: &mut Query<&mut Text>| {
            if let Some(node) = panel.game_object_slot(at) {
                panel.set_entity_text(node, value, texts);
            }
        };
        let name = configs
            .item_cfgs
            .iter()
            .find(|cfg| cfg.id == item.item_id)
            .map_or(String::new(), |cfg| l10n.tr(&cfg.name).to_owned());
        label(slot::TXT_NAME, &name, &mut texts);
        label(slot::TXT_HAS_NUM, &item.num.to_string(), &mut texts);
        label(slot::TXT_SPLIT_NUM, &state.use_num.to_string(), &mut texts);
        // The prefab's picture has no sprite, so it was spawned with none.
        if let (Some(node), Some(path)) = (
            panel.game_object_slot(slot::M_ICON),
            icons.path(configs, item.item_id),
        ) {
            commands
                .entity(node)
                .insert(ImageNode::new(assets.load(path)));
        }
        // `ItemHead.Fill`: its marks show for a bound or a broken stack.
        let broken = item.max_durability > 0.0 && item.durability <= 0.0;
        for (field, on) in [("bind", item.is_binding), ("broken", broken)] {
            if let Some(node) = runtime::item_head(panel, field) {
                BoundUiPanel::set_entity_active(node, on, &mut visibility, &mut layout);
            }
        }
        // Only the bag opens it here: `btn_confirm` and its title.
        for (at, on) in [
            (slot::BTN_CONFIRM, true),
            (slot::TXT_CHAI_FEN, true),
            (slot::TXT_XUAN_ZE_SHU_LIANG, false),
            (slot::BTN_RONG_LU, false),
            (slot::BTN_YING_HUO, false),
            (slot::BTN_LING_DI_GUI, false),
            (slot::BTN_ONE_TO_MULTI, false),
            (slot::BTN_JIA_YOU, false),
            (slot::BTN_TRANSPORT, false),
            (slot::M_TRANS_COST, false),
        ] {
            if let Some(node) = panel.game_object_slot(at) {
                BoundUiPanel::set_entity_active(node, on, &mut visibility, &mut layout);
            }
        }
        input_field(&mut commands, panel, state.use_num);
    }
}

/// Makes `inp_num` a field that takes a whole number.
fn input_field(commands: &mut Commands, panel: &BoundUiPanel, value: i32) {
    let Some(input) = panel.game_object_slot(slot::INP_NUM) else {
        return;
    };
    let text = panel
        .subtree_entities(input)
        .into_iter()
        .find(|node| panel.all("Text").contains(node))
        .and_then(|node| panel.node_text_child.get(&node).copied());
    let mut field = commands.entity(input);
    field.insert((
        Pickable::default(),
        UiTextInput {
            tag: INPUT_TAG.to_owned(),
            value: value.to_string(),
            placeholder: String::new(),
            max_len: MAX_DIGITS,
            text_entity: text,
            ..default()
        },
    ));
    // `txt_split_num` is the field's placeholder in the prefab.
    if let Some(placeholder) = panel.game_object_slot(slot::TXT_SPLIT_NUM) {
        field.insert(UiTextInputPlaceholder(placeholder));
    }
    attach_text_input_observers(&mut field);
}

/// `OnInputValueChange`: an empty field keeps the last count, a larger number
/// means the whole stack. [ARM64 0x143A538]
fn counted(state: &mut State, typed: &str) -> bool {
    let Ok(count) = typed.parse::<i32>() else {
        return false;
    };
    state.use_num = count.min(state.max_num);
    true
}

fn open_panel<'a>(panels: &'a Query<(&PortedPanel, &BoundUiPanel)>) -> Option<&'a BoundUiPanel> {
    panels
        .iter()
        .find(|(p, _)| p.0 == generated::PANEL)
        .map(|(_, bound)| bound)
}

fn on_input(
    mut changes: MessageReader<UiTextInputChanged>,
    mut state: ResMut<State>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut inputs: Query<&mut UiTextInput>,
    mut texts: Query<&mut Text>,
) {
    for change in changes.read().filter(|change| change.tag == INPUT_TAG) {
        let digits: String = change.value.chars().filter(char::is_ascii_digit).collect();
        if let Ok(mut input) = inputs.get_mut(change.entity)
            && input.value != digits
        {
            input.value.clone_from(&digits);
        }
        if counted(&mut state, &digits)
            && let Some(panel) = open_panel(&panels)
            && let Some(node) = panel.game_object_slot(slot::TXT_SPLIT_NUM)
        {
            panel.set_entity_text(node, &state.use_num.to_string(), &mut texts);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn on_click(
    mut clicks: MessageReader<BoundUiClick>,
    mut state: ResMut<State>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut inputs: Query<&mut UiTextInput>,
    mut texts: Query<&mut Text>,
    mut bag: Option<ResMut<BagMgr>>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    mut alerts: Option<ResMut<AlertMgr>>,
    mut close: MessageWriter<ClosePorted>,
) {
    for click in clicks.read() {
        let Some(panel) = open_panel(&panels) else {
            continue;
        };
        let Some(action) = runtime::clicked(panel, click, generated::CLICKS) else {
            continue;
        };
        let new_count = match action {
            // [ARM64 0x143A384]
            generated::Action::OnClickUp => {
                (state.use_num < state.max_num).then(|| state.use_num + 1)
            }
            // [ARM64 0x143A420]
            generated::Action::OnClickDown => (state.use_num >= 2).then(|| state.use_num - 1),
            // [ARM64 0x143A4B8]
            generated::Action::OnClickMax => Some(state.max_num),
            generated::Action::OnClose => {
                close.write(ClosePorted(generated::PANEL));
                None
            }
            // [ARM64 0x143A1F4]
            generated::Action::OnClickConfirm => {
                let fits = state.use_num >= 1 && state.use_num < state.max_num;
                let split = fits
                    && match (&mut bag, &configs) {
                        (Some(bag), Some(configs)) => {
                            bag.split(state.instance_id, state.use_num, configs)
                        }
                        _ => false,
                    };
                if split {
                    close.write(ClosePorted(generated::PANEL));
                } else if let (Some(alerts), Some(configs), Some(l10n)) =
                    (&mut alerts, &configs, &l10n)
                {
                    let id = if fits { ALERT_BAG_FULL } else { ALERT_WRONG_COUNT };
                    alerts.force_show_str_id(configs, l10n, id, &[]);
                }
                None
            }
            // Their screens are not in this build; the buttons are off.
            generated::Action::OnClickYingHuo
            | generated::Action::OnClickLingDiGui
            | generated::Action::OnClickOneToMulti
            | generated::Action::OnClickJiaYou
            | generated::Action::OnClickTransport => None,
        };
        let (Some(count), Some(input)) = (new_count, panel.game_object_slot(slot::INP_NUM)) else {
            continue;
        };
        state.use_num = count;
        if let Ok(mut input) = inputs.get_mut(input) {
            input.value = count.to_string();
        }
        if let Some(node) = panel.game_object_slot(slot::TXT_SPLIT_NUM) {
            panel.set_entity_text(node, &count.to_string(), &mut texts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crafting::CraftCatalog;
    use crate::ported::runtime::{OpenPortedAbout, PortedRuntimePlugin};

    #[test]
    fn opens_with_every_slot_and_closes() {
        crate::ported::runtime::assert_opens_and_closes(BagSplitPanelPlugin, PANEL);
    }

    fn app() -> (App, u64) {
        let catalog = CraftCatalog::load_default().unwrap();
        let mut configs = GameConfigs {
            item_cfgs: catalog.items.values().cloned().collect(),
            ..default()
        };
        configs.strings.insert(ALERT_WRONG_COUNT, "Wrong count".to_owned());
        configs.strings.insert(ALERT_BAG_FULL, "Bag is full".to_owned());
        let mut bag = BagMgr::default();
        bag.sync_from_inventory(&[(50001, 100)].into(), &configs);
        let wood = bag.bag_slots.iter().flatten().next().unwrap().ins_id;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .insert_resource(configs)
            .insert_resource(bag)
            .init_resource::<LocalizationDb>()
            .init_resource::<AlertMgr>()
            .add_plugins((PortedRuntimePlugin, BagSplitPanelPlugin));
        app.world_mut()
            .write_message(OpenPortedAbout(PANEL, u32::try_from(wood).unwrap()));
        app.update();
        (app, wood)
    }

    fn panel(app: &mut App) -> Option<BoundUiPanel> {
        let mut panels = app.world_mut().query::<(&PortedPanel, &BoundUiPanel)>();
        panels
            .iter(app.world())
            .find(|(p, _)| p.0 == PANEL)
            .map(|(_, bound)| bound.clone())
    }

    fn click(app: &mut App, at: usize) {
        let entity = panel(app).unwrap().game_object_slot(at).unwrap();
        app.world_mut().write_message(BoundUiClick {
            panel_name: PANEL.to_owned(),
            node_name: String::new(),
            entity,
        });
        app.update();
    }

    fn typed(app: &mut App, value: &str) {
        let entity = panel(app).unwrap().game_object_slot(slot::INP_NUM).unwrap();
        app.world_mut().write_message(UiTextInputChanged {
            entity,
            tag: INPUT_TAG.to_owned(),
            value: value.to_owned(),
            submitted: false,
        });
        app.update();
    }

    fn count(app: &App) -> i32 {
        app.world().resource::<State>().use_num
    }

    fn stacks(app: &App) -> Vec<i32> {
        let bag = app.world().resource::<BagMgr>();
        bag.bag_slots.iter().flatten().map(|item| item.num).collect()
    }

    #[test]
    fn the_chosen_count_is_split() {
        let (mut app, _) = app();
        assert_eq!(count(&app), 50, "half the stack at first");
        let bound = panel(&mut app).unwrap();
        let icon = bound.game_object_slot(slot::M_ICON).unwrap();
        assert!(app.world().get::<ImageNode>(icon).is_some(), "the wood's picture");
        for field in ["bind", "broken"] {
            let mark = runtime::item_head(&bound, field).unwrap();
            let node = app.world().get::<Node>(mark).unwrap();
            assert_eq!(node.display, Display::None, "{field}");
        }
        click(&mut app, slot::BTN_UP);
        click(&mut app, slot::BTN_UP);
        click(&mut app, slot::BTN_DOWN);
        assert_eq!(count(&app), 51);
        click(&mut app, slot::BTN_MAX);
        assert_eq!(count(&app), 100);
        click(&mut app, slot::BTN_CONFIRM);
        assert_eq!(stacks(&app), [100], "the whole stack is not a split");
        assert_eq!(
            app.world().resource::<AlertMgr>().active_text(),
            Some("Wrong count")
        );
        typed(&mut app, "500");
        assert_eq!(count(&app), 100, "no more than the stack");
        typed(&mut app, "");
        assert_eq!(count(&app), 100, "an empty field keeps the last count");
        typed(&mut app, "3x0");
        assert_eq!(count(&app), 30, "digits only");
        click(&mut app, slot::BTN_CONFIRM);
        app.update();
        assert_eq!(stacks(&app), [70, 30]);
        assert!(panel(&mut app).is_none(), "a split closes the panel");
    }

    #[test]
    fn a_full_bag_keeps_the_stack_whole() {
        let (mut app, _) = app();
        let mut bag = app.world_mut().resource_mut::<BagMgr>();
        let stack = bag.bag_slots.iter().flatten().next().unwrap().clone();
        for slot in bag.bag_slots.iter_mut().filter(|slot| slot.is_none()) {
            *slot = Some(stack.clone());
        }
        click(&mut app, slot::BTN_CONFIRM);
        assert_eq!(stacks(&app)[0], 100);
        assert_eq!(
            app.world().resource::<AlertMgr>().active_text(),
            Some("Bag is full")
        );
        assert!(panel(&mut app).is_some());
    }

    #[test]
    fn a_stack_that_is_gone_shows_no_panel() {
        let (mut app, _) = app();
        app.world_mut()
            .write_message(OpenPortedAbout(PANEL, 9_999_999));
        app.update();
        app.update();
        assert!(panel(&mut app).is_none());
    }
}
