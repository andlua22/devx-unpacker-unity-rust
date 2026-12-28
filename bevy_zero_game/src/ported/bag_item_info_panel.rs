//! BagItemInfoPanel, ported from `SC.UI.BagItemInfoPanel`: the "where to get
//! it" box of one item. Its argument is the item id; the crafting page opens it.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::bag_item_info_panel_gen as generated;
use super::bag_item_info_panel_gen::slot;
use super::cfg::{base_item_get_way_cfg, item_get_way_cfg};
use super::runtime::{
    self, ClosePorted, Modal, PortedArg, PortedEntry, PortedOpened, PortedPanel,
};
use crate::config::{GameConfigs, LocalizationDb, resolve_assets_root};
use crate::net::transport::NetClientState;
use crate::survival::SurvivalSessionState;
use crate::ui::alert_box::AlertMgr;
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel};
use crate::ui::widgets::ItemIcons;

pub const PANEL: &str = generated::PANEL;
/// "Details of how to make it show only in a battle". [ARM64 0x193227C]
/// [cfg.Strings]
const ALERT_ONLY_IN_BATTLE: i32 = 701;
/// "Not open yet": there is no market behind the button here. [DESIGNED]
/// [cfg.Strings]
const ALERT_NOT_OPEN: i32 = 532;
/// The one screen a way's button leads to. [cfg.ItemGetWayCfg]
const CRAFT_VIEW: &str = "BagAndBuildPanel";
/// `SurvivalSessionState::battle_mode` on a base island, where
/// `BattleBaseMgr.IsBase` holds.
const BASE_ISLAND: i32 = 9;

/// One way of getting the item.
#[derive(Clone, Debug, Default)]
pub struct Way {
    pub btn_name: String,
    pub btn_icon: String,
    pub desc: String,
    pub view_name: String,
}

/// The ways of an item, from the base island's table there and the other one
/// elsewhere. [ARM64 0x1930F3C]
fn ways(item_id: i32, on_base: bool) -> Vec<Way> {
    let assets = resolve_assets_root();
    let found = if on_base {
        base_item_get_way_cfg::load(&assets).map(|rows| {
            rows.into_iter()
                .find(|row| row.id == item_id)
                .map_or_else(Vec::new, |row| {
                    row.get_way_list
                        .into_iter()
                        .map(|w| Way {
                            btn_name: w.btn_name,
                            btn_icon: w.btn_icon,
                            desc: w.desc,
                            view_name: w.view_name,
                        })
                        .collect()
                })
        })
    } else {
        item_get_way_cfg::load(&assets).map(|rows| {
            rows.into_iter()
                .find(|row| row.id == item_id)
                .map_or_else(Vec::new, |row| {
                    row.get_way_list
                        .into_iter()
                        .map(|w| Way {
                            btn_name: w.btn_name,
                            btn_icon: w.btn_icon,
                            desc: w.desc,
                            view_name: w.view_name,
                        })
                        .collect()
                })
        })
    };
    found.unwrap_or_else(|error| {
        warn!("BagItemInfoPanel: {error}");
        Vec::new()
    })
}

/// The original's own plain fields, and the ways the open box lists.
#[derive(Resource, Default)]
pub struct State {
    pub item_id: i32,
    /// The way of each button that is shown, with the button.
    pub buttons: Vec<(Entity, Way)>,
}

pub struct BagItemInfoPanelPlugin;

impl Plugin for BagItemInfoPanelPlugin {
    fn build(&self, app: &mut App) {
        runtime::register_panel(
            app,
            PortedEntry {
                name: generated::PANEL,
                asset: generated::ASSET,
                slots: generated::SLOTS,
                // And `m_btns`, whose buttons `SetBtnCallBack` listens on.
                clicks: generated::CLICKS
                    .iter()
                    .map(|(slot, _)| *slot)
                    .chain([slot::M_BTNS_OBJ])
                    .collect(),
            },
        );
        runtime::declare_modal(app, generated::PANEL, Modal::Popup);
        app.init_resource::<State>()
            .init_resource::<ItemIcons>()
            .add_systems(Update, (on_open, on_click).chain());
    }
}

/// The nodes the panel writes to.
#[derive(SystemParam)]
struct Nodes<'w, 's> {
    texts: Query<'w, 's, &'static mut Text>,
    visibility: Query<'w, 's, &'static mut Visibility>,
    layout: Query<'w, 's, &'static mut Node>,
    commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
}

impl Nodes<'_, '_> {
    fn set_label(&mut self, panel: &BoundUiPanel, node: Option<Entity>, value: &str) {
        if let Some(node) = node {
            panel.set_entity_text(node, value, &mut self.texts);
        }
    }

    fn set_active(&mut self, node: Option<Entity>, active: bool) {
        if let Some(node) = node {
            BoundUiPanel::set_entity_active(node, active, &mut self.visibility, &mut self.layout);
        }
    }

    /// The prefab's picture has no sprite, so it may have been spawned with none.
    fn set_image(&mut self, node: Option<Entity>, path: Option<String>) {
        if let (Some(node), Some(path)) = (node, path) {
            self.commands
                .entity(node)
                .insert(ImageNode::new(self.assets.load(path)));
        }
    }
}

/// `m_btns.objects`, the buttons of the row in order.
fn buttons_of(panel: &BoundUiPanel) -> Vec<Entity> {
    panel
        .controller_slots
        .values()
        .find_map(|fields| fields.get("objects"))
        .map_or_else(Vec::new, |list| list.iter().flatten().copied().collect())
}

/// `m_icon` or `txt_name` inside a button.
fn part(panel: &BoundUiPanel, button: Entity, name: &str) -> Option<Entity> {
    panel
        .subtree_entities(button)
        .into_iter()
        .find(|node| panel.all(name).contains(node))
}

/// `onShow` and `SetBtnCallBack`. [ARM64 0x1930F3C, 0x19313B8]
#[allow(clippy::too_many_arguments)]
fn on_open(
    mut opened: MessageReader<PortedOpened>,
    mut state: ResMut<State>,
    panels: Query<(&PortedArg, &BoundUiPanel)>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    survival: Option<Res<SurvivalSessionState>>,
    mut icons: ResMut<ItemIcons>,
    mut nodes: Nodes,
    mut close: MessageWriter<ClosePorted>,
) {
    for opened in opened.read().filter(|o| o.panel == generated::PANEL) {
        let Ok((arg, panel)) = panels.get(opened.root) else {
            continue;
        };
        let item_id = i32::try_from(arg.0).unwrap_or(0);
        let (Some(configs), Some(l10n)) = (&configs, &l10n) else {
            continue;
        };
        let Some(item) = configs.item_cfgs.iter().find(|item| item.id == item_id) else {
            close.write(ClosePorted(generated::PANEL));
            continue;
        };
        *state = State {
            item_id,
            buttons: Vec::new(),
        };
        nodes.set_label(panel, panel.game_object_slot(slot::TXT_NAME), l10n.tr(&item.name));
        nodes.set_label(panel, panel.game_object_slot(slot::TXT_DESC), l10n.tr(&item.desc));
        nodes.set_image(panel.game_object_slot(slot::M_ICON), icons.path(configs, item_id));
        nodes.set_active(panel.game_object_slot(slot::M_WAY_DESC), false);
        // The box is about an item, not a stack: none of `ItemHead`'s marks.
        // Its quality frame is not ported, and has no sprite here.
        for field in ["quality", "bind", "broken", "experienceIcon"] {
            nodes.set_active(runtime::item_head(panel, field), false);
        }

        let on_base = survival.as_ref().is_some_and(|s| s.battle_mode == BASE_ISLAND);
        let ways = ways(item_id, on_base);
        for at in [slot::TXT_WAY_GET, slot::M_BTNS_OBJ] {
            nodes.set_active(panel.game_object_slot(at), !ways.is_empty());
        }
        // A drawing that is still locked offers its recipe, a learned one its
        // making.
        let locked = survival.as_ref().and_then(|survival| {
            configs
                .drawing_cfgs
                .iter()
                .find(|drawing| drawing.target_item_id == item_id)
                .map(|drawing| survival.craft_context().is_locked(drawing))
        });
        let buttons = buttons_of(panel);
        let places: Vec<Val> = buttons
            .iter()
            .filter_map(|&button| nodes.layout.get(button).ok().map(|node| node.left))
            .collect();
        for (at, &button) in buttons.iter().enumerate() {
            let way = ways.get(at).filter(|way| {
                !matches!(
                    (way.btn_name.as_str(), locked),
                    ("制造", Some(true)) | ("配方", Some(false))
                )
            });
            nodes.set_active(Some(button), way.is_some());
            let Some(way) = way else {
                continue;
            };
            nodes.set_label(panel, part(panel, button, "txt_name"), l10n.tr(&way.btn_name));
            let icon = configs.resolve_item_icon_asset_path(&way.btn_icon, &resolve_assets_root(), None);
            nodes.set_image(part(panel, button, "m_icon"), icon);
            // The row closes up over a hidden button, as its layout group does.
            if let (Some(&place), Ok(mut node)) =
                (places.get(state.buttons.len()), nodes.layout.get_mut(button))
            {
                node.left = place;
            }
            state.buttons.push((button, way.clone()));
        }
    }
}

/// What a way's button needs.
#[derive(SystemParam)]
struct Ways<'w> {
    survival: Option<ResMut<'w, SurvivalSessionState>>,
    client: Option<Res<'w, NetClientState>>,
    configs: Option<Res<'w, GameConfigs>>,
    l10n: Option<Res<'w, LocalizationDb>>,
    alerts: Option<ResMut<'w, AlertMgr>>,
}

impl Ways<'_> {
    fn alert(&mut self, id: i32) {
        if let (Some(alerts), Some(configs), Some(l10n)) =
            (&mut self.alerts, &self.configs, &self.l10n)
        {
            alerts.force_show_str_id(configs, l10n, id, &[]);
        }
    }

    /// Turns the crafting page to the item, opening it if it is shut.
    fn jump(&mut self, item_id: i32) {
        if let (Some(survival), Some(configs)) = (&mut self.survival, &self.configs) {
            crate::ui::ingame_hud::show_drawing(&configs.drawing_cfgs, survival, item_id);
        }
    }
}

fn on_click(
    mut clicks: MessageReader<BoundUiClick>,
    state: Res<State>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut nodes: Nodes,
    mut ways: Ways,
    mut close: MessageWriter<ClosePorted>,
) {
    for click in clicks.read() {
        let Some((_, panel)) = panels.iter().find(|(p, _)| p.0 == generated::PANEL) else {
            continue;
        };
        if click.panel_name != generated::PANEL {
            continue;
        }
        match runtime::clicked(panel, click, generated::CLICKS) {
            // `<onInit>b__9_0` [ARM64 0x1932194]
            Some(generated::Action::BtnCloseClick) => {
                close.write(ClosePorted(generated::PANEL));
                continue;
            }
            // `<onInit>b__9_1` [ARM64 0x19321FC]
            Some(generated::Action::MExitWayDescClick) => {
                nodes.set_active(panel.game_object_slot(slot::M_WAY_DESC), false);
                continue;
            }
            None => {}
        }
        let Some((_, way)) = state
            .buttons
            .iter()
            .find(|(button, _)| panel.subtree_entities(*button).contains(&click.entity))
        else {
            continue;
        };
        // `<SetBtnCallBack>b__0` [ARM64 0x193227C]
        if !way.desc.is_empty() {
            let text = ways
                .l10n
                .as_ref()
                .map_or(way.desc.as_str(), |l10n| l10n.tr(&way.desc));
            nodes.set_label(panel, panel.game_object_slot(slot::TXT_WAY_DESC), text);
            nodes.set_active(panel.game_object_slot(slot::M_WAY_DESC), true);
        } else if ways
            .client
            .as_ref()
            .is_none_or(|client| client.local_player_id.is_none())
        {
            ways.alert(ALERT_ONLY_IN_BATTLE);
        } else {
            // In a battle the box hides before it looks where the way leads.
            // [ARM64 0x1932448, View.Hide]
            close.write(ClosePorted(generated::PANEL));
            if way.view_name == CRAFT_VIEW {
                ways.jump(state.item_id);
            } else {
                ways.alert(ALERT_NOT_OPEN);
            }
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
        crate::ported::runtime::assert_opens_and_closes(BagItemInfoPanelPlugin, PANEL);
    }

    fn app(item_id: u32) -> App {
        let catalog = CraftCatalog::load_default().unwrap();
        let mut configs = GameConfigs {
            item_cfgs: catalog.items.values().cloned().collect(),
            drawing_cfgs: catalog.drawings.values().cloned().collect(),
            ..default()
        };
        configs
            .strings
            .insert(ALERT_ONLY_IN_BATTLE, "Only in a battle".to_owned());
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .insert_resource(configs)
            .init_resource::<LocalizationDb>()
            .init_resource::<AlertMgr>()
            .init_resource::<SurvivalSessionState>()
            .add_plugins((PortedRuntimePlugin, BagItemInfoPanelPlugin));
        app.world_mut()
            .write_message(OpenPortedAbout(PANEL, item_id));
        app.update();
        app
    }

    fn panel(app: &mut App) -> Option<BoundUiPanel> {
        let mut panels = app.world_mut().query::<(&PortedPanel, &BoundUiPanel)>();
        panels
            .iter(app.world())
            .find(|(p, _)| p.0 == PANEL)
            .map(|(_, bound)| bound.clone())
    }

    fn text_of(app: &App, panel: &BoundUiPanel, node: Entity) -> String {
        let text = panel.node_text_child.get(&node).copied().unwrap_or(node);
        app.world().get::<Text>(text).unwrap().0.clone()
    }

    fn shown(app: &mut App, at: usize) -> bool {
        let node = panel(app).unwrap().game_object_slot(at).unwrap();
        app.world().get::<Node>(node).unwrap().display != Display::None
    }

    fn click(app: &mut App, entity: Entity) {
        app.world_mut().write_message(BoundUiClick {
            panel_name: PANEL.to_owned(),
            node_name: String::new(),
            entity,
        });
        app.update();
    }

    fn labels(app: &mut App) -> Vec<String> {
        let panel = panel(app).unwrap();
        buttons_of(&panel)
            .into_iter()
            .filter(|&button| app.world().get::<Node>(button).unwrap().display != Display::None)
            .map(|button| text_of(app, &panel, part(&panel, button, "txt_name").unwrap()))
            .collect()
    }

    #[test]
    fn way_to_get_box_lists_cfg_rows() {
        // Wood. [cfg.ItemGetWayCfg]
        let mut app = app(50001);
        let rows = ways(50001, false);
        assert_eq!(labels(&mut app), ["分解", "伐木"]);
        assert!(!shown(&mut app, slot::M_WAY_DESC));

        let button = app.world().resource::<State>().buttons[1].0;
        click(&mut app, button);
        assert!(shown(&mut app, slot::M_WAY_DESC));
        let bound = panel(&mut app).unwrap();
        let text = bound.game_object_slot(slot::TXT_WAY_DESC).unwrap();
        assert_eq!(text_of(&app, &bound, text), rows[1].desc);

        let exit = bound.game_object_slot(slot::M_EXIT_WAY_DESC).unwrap();
        click(&mut app, exit);
        assert!(!shown(&mut app, slot::M_WAY_DESC));

        let close = bound.game_object_slot(slot::BTN_CLOSE).unwrap();
        click(&mut app, close);
        app.update();
        assert!(panel(&mut app).is_none());
    }

    #[test]
    fn making_in_a_battle_closes_the_box_over_the_open_crafting_page() {
        let mut app = app(55101);
        let mut client = NetClientState::default();
        client.local_player_id = Some(1);
        app.insert_resource(client);
        // The box is opened from the crafting page, which is therefore open.
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .craft_menu_open = true;
        let button = app.world().resource::<State>().buttons[0].0;
        click(&mut app, button);
        app.update();
        assert!(panel(&mut app).is_none());
        assert!(app.world().resource::<SurvivalSessionState>().craft_menu_open);
        assert_eq!(app.world().resource::<AlertMgr>().active_text(), None);
    }

    #[test]
    fn a_locked_drawing_offers_its_recipe_and_making_needs_a_battle() {
        // An item with "制造" and "配方" and nothing else.
        let locked = |app: &mut App| {
            let configs = app.world().resource::<GameConfigs>();
            let drawing = configs
                .drawing_cfgs
                .iter()
                .find(|d| d.target_item_id == 55101)
                .unwrap()
                .clone();
            let survival = app.world().resource::<SurvivalSessionState>();
            survival.craft_context().is_locked(&drawing)
        };
        let mut app = app(55101);
        let is_locked = locked(&mut app);
        assert_eq!(labels(&mut app), [if is_locked { "配方" } else { "制造" }]);

        // Learned, it offers the making instead.
        let drawing_id = app
            .world()
            .resource::<GameConfigs>()
            .drawing_cfgs
            .iter()
            .find(|d| d.target_item_id == 55101)
            .unwrap()
            .id;
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .learned_drawings
            .insert(drawing_id);
        app.world_mut()
            .write_message(OpenPortedAbout(PANEL, 26000));
        app.update();
        app.world_mut()
            .write_message(OpenPortedAbout(PANEL, 55101));
        app.update();
        app.update();
        assert_eq!(labels(&mut app), ["制造"]);
        let button = app.world().resource::<State>().buttons[0].0;
        click(&mut app, button);
        assert_eq!(
            app.world().resource::<AlertMgr>().active_text(),
            Some("Only in a battle")
        );
    }
}
