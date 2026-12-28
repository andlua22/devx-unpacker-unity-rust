//! Native lobby controller destinations and retained SettingPanel pages.

use super::*;
use crate::actor_rig::{select_weapon_prop, selectable_weapon_prop_indices};
use crate::ui::panel_loader::{
    BoundNodeButtonMeta, UiAssetRefDto, find_panel_node_dto, shift_node_subtree,
};
use crate::ui::widgets::{
    UiSlider, attach_slider_handle_observers, attach_slider_observers, sync_one_slider_visuals,
};

#[path = "native_store.rs"]
mod native_store;
pub(super) use native_store::sync_native_store;

#[path = "native_settings_input.rs"]
mod native_settings_input;
pub(super) use native_settings_input::capture_native_keys;

#[path = "lobby_services.rs"]
mod lobby_services;
pub(super) use lobby_services::frame_hero_portrait_nodes;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeLobbyPanel {
    Shop,
    ShopRecharge,
    Store,
    RoleInfo,
    RoleInfoChange,
    RoleRename,
    Friends,
    Leaderboard,
    UnionJoin,
    UnionInfo,
    Chat,
    Face,
    Talent,
    TalentOperate,
    TalentSkill,
    TalentCombine,
    TalentTitle,
    TalentResetConfirm,
    TalentGet,
    Help,
    Blueprints,
    WeaponSkins,
    Community,
    Privilege,
    FirstPunch,
    LadderTask,
    Exchange,
    Achievement,
    Activity,
    DailyGift,
    LobbyMarket,
    BlueDiamond,
}

impl NativeLobbyPanel {
    pub(super) fn default_page(self) -> i32 {
        match self {
            Self::Store => 5,
            Self::Shop => 1,
            _ => 0,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Shop => "ShopOutBattlePanel",
            Self::ShopRecharge => "ShopRechargePanel",
            Self::Store => "StorePanel",
            Self::RoleInfo => "InforPanel",
            Self::RoleInfoChange => "InforPanelChangePanel",
            Self::RoleRename => "InforRenamePanel",
            Self::Friends => "FriendPanel",
            Self::Leaderboard => "LeaderboardPanel",
            Self::UnionJoin => "JunTuanJoinPanel",
            Self::UnionInfo => "JunTuanInforPanel",
            Self::Chat => "ChatPanel",
            Self::Face => "FacePanel",
            Self::Talent => "TalentPanel1",
            Self::TalentOperate => "TalentOperatePanel",
            Self::TalentSkill => "TalentSkillPanel",
            Self::TalentCombine => "TalentCombinePanel",
            Self::TalentTitle => "TalentTitlePanel",
            Self::TalentResetConfirm => "TalentResetConfirmPanel",
            Self::TalentGet => "TalentGetPanel",
            Self::Help => "HelpPanel",
            Self::Blueprints => "BluePrintBuildPanel",
            Self::WeaponSkins => "WeaponsInstitutePanel",
            Self::Community => "CommunityEntrancePanel",
            Self::Privilege => "PrivilegePanel",
            Self::FirstPunch => "FirstPunchPanel",
            Self::LadderTask => "LadderTaskPanel",
            Self::Exchange => "VendingExchangePanel",
            Self::Achievement => "AchievementPanel",
            Self::Activity => "ActivityNewPanel",
            Self::DailyGift => "DailyGiftPanel",
            Self::LobbyMarket => "LobbyMarketPanel",
            Self::BlueDiamond => "TeQuanLanZuanPanel",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Shop => "Shop",
            Self::ShopRecharge => "Coupon Recharge",
            Self::Store => "Storage",
            Self::RoleInfo => "Character Info",
            Self::RoleInfoChange => "Edit Profile",
            Self::RoleRename => "Rename Survivor",
            Self::Friends => "Friends",
            Self::Leaderboard => "Leaderboard",
            Self::UnionJoin => "Union",
            Self::UnionInfo => "Legion",
            Self::Chat => "Chat",
            Self::Face => "Appearance",
            Self::Talent => "Talents",
            Self::TalentOperate => "Talent Details",
            Self::TalentSkill => "Talent Skills",
            Self::TalentCombine => "Talent Resonance",
            Self::TalentTitle => "Talent Titles",
            Self::TalentResetConfirm => "Reset Talents",
            Self::TalentGet => "Acquire Talent Points",
            Self::Help => "Guide & Rules",
            Self::Blueprints => "Blueprints",
            Self::WeaponSkins => "Weapon skins",
            Self::Community => "Community",
            Self::Privilege => "Privileges",
            Self::FirstPunch => "First charge",
            Self::LadderTask => "Ladder pass",
            Self::Exchange => "Exchange",
            Self::Achievement => "Achievements",
            Self::Activity => "Activities",
            Self::DailyGift => "Daily gift",
            Self::LobbyMarket => "Lobby market",
            Self::BlueDiamond => "Blue diamonds",
        }
    }
}

#[derive(Component)]
pub(crate) struct NativeLobbyBindings {
    panel_name: String,
    actions: HashMap<Entity, LobbyAction>,
}

impl NativeLobbyBindings {
    pub(super) fn new(bound: &BoundUiPanel) -> Self {
        Self {
            panel_name: bound.panel_name.clone(),
            actions: HashMap::new(),
        }
    }

    pub(crate) fn action(&self, click: &BoundUiClick) -> Option<LobbyAction> {
        (click.panel_name == self.panel_name)
            .then(|| self.actions.get(&click.entity).copied())
            .flatten()
    }

    pub(super) fn bind(&mut self, bound: &BoundUiPanel, entity: Entity, action: LobbyAction) {
        for target in bound.subtree_entities(entity) {
            self.actions.insert(target, action);
        }
        if let Some(path) = entity_path(bound, entity) {
            let prefix = format!("{path}/");
            for (&target, _) in bound.by_path.iter().filter_map(|(candidate, target)| {
                (candidate == path || candidate.starts_with(&prefix)).then_some((target, candidate))
            }) {
                self.actions.insert(target, action);
            }
        }
    }

    pub(super) fn bind_all(&mut self, bound: &BoundUiPanel, name: &str, action: LobbyAction) {
        for &entity in bound.all(name) {
            self.bind(bound, entity, action);
        }
    }

    /// The buttons of this panel that `SUBSTITUTIONS` names.
    pub(super) fn bind_substitutions(&mut self, bound: &BoundUiPanel) {
        for substitution in substitutions(&bound.panel_name) {
            if let Some(action) = substitution.instead.action() {
                self.bind_all(bound, substitution.button, action);
            }
        }
    }

    pub(super) fn bind_root_slot(&mut self, bound: &BoundUiPanel, slot: usize, action: LobbyAction) {
        if let Some(entity) = bound.game_object_slot(slot) {
            self.bind(bound, entity, action);
        }
    }
}

fn entity_path(bound: &BoundUiPanel, entity: Entity) -> Option<&str> {
    bound
        .by_path
        .iter()
        .find_map(|(path, &target)| (target == entity).then_some(path.as_str()))
}

pub(super) fn mark_nodes_interactive_recursive(node: &mut UiPanelNodeDto, names: &[&str]) {
    if names.contains(&node.name.as_str()) {
        node.is_interactive = true;
        if node.widget_kind.is_none() {
            node.widget_kind = Some("Button".to_owned());
        }
    }
    for ch in &mut node.children {
        mark_nodes_interactive_recursive(ch, names);
    }
}

/// What a lobby button does when it does not do what the original's handler
/// does with a server behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Instead {
    /// On screen, and a click only says that it is not open yet.
    NotAvailable,
    /// Opens another exported panel.
    Opens(NativeLobbyPanel),
    /// Asks the original's question, then enters the Personal Island.
    PersonalIsland,
    /// Not shown.
    Hidden,
}

pub(super) struct Substitution {
    pub panel: &'static str,
    pub button: &'static str,
    pub instead: Instead,
    /// Why, for the reader and for the test that asks for it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub reason: &'static str,
}

const fn main_button(button: &'static str, instead: Instead, reason: &'static str) -> Substitution {
    Substitution {
        panel: "MainPanel",
        button,
        instead,
        reason,
    }
}

/// Every substitution of the lobby. Nothing that only lacks a server or a panel
/// is hidden (decided 28.12): it stays on screen and says it is not open. Only
/// a state the game is not in hides a button. Paid, VIP and lottery actions
/// grant and charge nothing.
pub(super) const SUBSTITUTIONS: &[Substitution] = {
    use Instead::{Hidden, NotAvailable, Opens, PersonalIsland};
    &[
        main_button(
            "btn_cheku",
            PersonalIsland,
            "BattleBaseMgr.EnterBattleBase: the base on map 3 is not built yet (step 9, 5b).",
        ),
        main_button(
            "btn_drawing",
            Opens(NativeLobbyPanel::Blueprints),
            "OnDrawing [ARM64 0x17E2F98] asks the server and opens HallDrawingPanel on the reply; that screen is step 14's.",
        ),
        main_button(
            "btn_gold",
            Opens(NativeLobbyPanel::ShopRecharge),
            "[DESIGNED] no click registration of the gold plus button was found.",
        ),
        main_button(
            "btn_Vip",
            NotAvailable,
            "OnVipBtn [ARM64 0x17E513C] opens VipPanel, which the APK does not have.",
        ),
        main_button(
            "btn_yuekan",
            NotAvailable,
            "OnYueKanBtn opens FashionMagazinePanel, which the APK does not have.",
        ),
        main_button(
            "btn_competition",
            NotAvailable,
            "[ARM64 0x1811504] shows the competition scene, which the APK does not have.",
        ),
        main_button(
            "btn_firepower",
            NotAvailable,
            "[ARM64 0x1811760] shows the FirePower scene, which the APK does not have.",
        ),
        main_button(
            "btn_communityServer",
            NotAvailable,
            "[ARM64 0x181192C] opens CommunityGatePanel, which the APK does not have.",
        ),
        main_button(
            "btn_worldcup2022",
            NotAvailable,
            "[ARM64 0x1811D44] opens WorldCup2022BetPanel, which the APK does not have.",
        ),
        main_button(
            "btn_panelJump",
            NotAvailable,
            "OnPanelJumpBtn opens ActivityJumpPanel, which the APK does not have.",
        ),
        main_button(
            "btn_oldUser",
            NotAvailable,
            "[ARM64 0x1811210] opens ReturnPanel, which the APK does not have.",
        ),
        main_button(
            "btn_qitianle",
            NotAvailable,
            "A seven day event of the server; the APK has no QitianlePanel.",
        ),
        main_button(
            "btn_pay_activity",
            NotAvailable,
            "Folds the paid events the server lists; there are none, and nothing is sold.",
        ),
        main_button(
            "btn_vivoright",
            NotAvailable,
            "The vivo store's button (onShow checks the package name); there is no store SDK.",
        ),
        main_button(
            "btn_Shoujihyz",
            NotAvailable,
            "Phone binding opens ShoujihyzPanel, which the APK does not have.",
        ),
        main_button(
            "btn_verifyCode",
            NotAvailable,
            "A button of the original's anti-cheat SDK; no such check is made.",
        ),
        main_button(
            "btn_QQGame",
            NotAvailable,
            "Tencent's platform button; there is no platform SDK.",
        ),
        main_button(
            "btn_cj",
            NotAvailable,
            "MainPanel.onInit hides it; ToCj needs a download of the original server.",
        ),
        main_button(
            "btn_huya",
            NotAvailable,
            "MainPanel.onInit hides it; there is no platform behind it.",
        ),
        main_button(
            "btn_download",
            NotAvailable,
            "Shows resources to download; there is no resource server.",
        ),
        main_button(
            "btn_Gm",
            Hidden,
            "Shown to a GM role only (RoleMgr.IfShowGm).",
        ),
        main_button(
            "btn_Back_to_game",
            Hidden,
            "Shown only while a match runs; it lies where Start is.",
        ),
        Substitution {
            panel: "WeaponsInstitutePanel",
            button: "btn_lvup",
            instead: NotAvailable,
            reason: "A skin upgrade is a server's to grant, and no server rule exists.",
        },
        Substitution {
            panel: "TalentGetPanel",
            button: "btn_open_one",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "TalentGetPanel",
            button: "btn_open_ten",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "TalentGetPanel",
            button: "btn_buyonegold",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "TalentGetPanel",
            button: "btn_buyfivegold",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "ActivityNewPanel",
            button: "btn_open1",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "ActivityNewPanel",
            button: "btn_open10",
            instead: NotAvailable,
            reason: "A lottery: nothing is drawn or charged.",
        },
        Substitution {
            panel: "ActivityNewPanel",
            button: "btn_share_sub",
            instead: NotAvailable,
            reason: "The only button of the wheel page; it shares through a platform SDK.",
        },
        Substitution {
            panel: "ActivityNewPanel",
            button: "btn_convertcdk",
            instead: NotAvailable,
            reason: "A gift code is a server's to check, and no server does.",
        },
        Substitution {
            panel: "DailyGiftPanel",
            button: "btn_GotoConvert",
            instead: NotAvailable,
            reason: "A paid daily pack (cfg.DaylyGiftCfg has a price); nothing is sold.",
        },
        Substitution {
            panel: "FirstPunchPanel",
            button: "btn_punch",
            instead: NotAvailable,
            reason: "A reward for a payment; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "PrivilegePanel",
            button: "btn_get_all",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "PrivilegePanel",
            button: "btn_one_month",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "PrivilegePanel",
            button: "btn_month_by_month",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "PrivilegePanel",
            button: "btn_huifu",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_receive",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_receiveAll",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_getnewmangift",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_gethaohua",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_getyeargift",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_openlanzuan",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_renewlanzuan",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_tipsyear",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_tipshaohua",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
        Substitution {
            panel: "TeQuanLanZuanPanel",
            button: "btn_web",
            instead: NotAvailable,
            reason: "A subscription (VIP) action; nothing is sold, so nothing is given.",
        },
    ]
};

pub(super) fn substitutions(panel: &str) -> impl Iterator<Item = &'static Substitution> {
    SUBSTITUTIONS.iter().filter(move |s| s.panel == panel)
}

impl Instead {
    pub(super) fn action(self) -> Option<LobbyAction> {
        match self {
            Self::NotAvailable => Some(LobbyAction::NotAvailable),
            Self::Opens(panel) => Some(LobbyAction::OpenNativePanel(panel)),
            Self::PersonalIsland => Some(LobbyAction::AskEnterBase),
            Self::Hidden => None,
        }
    }
}

/// Puts on screen the buttons the prefab parks outside it. [DESIGNED]
pub(super) fn arrange_main_panel(doc: &mut UiPanelDoc) {
    fn take(node: &mut UiPanelNodeDto, name: &str) -> Option<UiPanelNodeDto> {
        if let Some(at) = node.children.iter().position(|child| child.name == name) {
            return Some(node.children.remove(at));
        }
        node.children.iter_mut().find_map(|child| take(child, name))
    }
    fn place(node: &mut UiPanelNodeDto, x: f32, y: f32) {
        let [from_x, from_y, ..] = node.canvas_rect;
        shift_node_subtree(node, x - from_x, y - from_y);
    }

    /// The prefab parks these cards beside the screen with a canvas group at
    /// alpha 0, which the server's list changes.
    fn show(node: &mut UiPanelNodeDto) {
        node.canvas_group_alpha = None;
        node.effective_alpha = 1.0;
        for child in &mut node.children {
            show(child);
        }
    }

    // The mode cards: the prefab's column, with its own left edge and card
    // height, one card under the other.
    if let Some([x, y, ..]) =
        find_panel_node_mut(&mut doc.root, "btn_cheku").map(|cheku| cheku.canvas_rect)
    {
        for (row, name) in [
            "btn_competition",
            "btn_firepower",
            "btn_communityServer",
            "btn_huaijiufu",
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(card) = find_panel_node_mut(&mut doc.root, name) {
                place(card, x, y + 136.0 * (row + 1) as f32);
                show(card);
            }
        }
    }
    if let Some(card) = find_panel_node_mut(&mut doc.root, "btn_competition") {
        // Its label shares a name with the server line, which gets the server's name.
        if let Some(label) = find_panel_node_mut(card, "txt_current_server") {
            label.name = "txt_competition".to_owned();
        }
    }
    // Platform buttons that share a place or are parked off screen go into the
    // free band under the currencies. They hang on the same corner as the
    // currency bar, so that no window shape moves them onto it.
    for (name, x) in [
        ("btn_Shoujihyz", 1000.0),
        ("btn_cj", 753.0),
        ("btn_huya", 876.0),
    ] {
        if let Some(mut button) = take(&mut doc.root, name) {
            place(&mut button, x, 62.0);
            if let Some(corner) = find_panel_node_mut(&mut doc.root, "m_ding")
                .and_then(|bar| bar.children.iter_mut().find(|child| child.name == "zuo"))
            {
                corner.children.push(button);
            }
        }
    }
    // The trade house button goes into the empty first place of the row of
    // middle buttons, so that it folds away with them.
    let first = find_panel_node_mut(&mut doc.root, "m_middle_btns").map(|row| row.canvas_rect);
    if let Some([x, ..]) = first
        && let Some(y) = find_panel_node_mut(&mut doc.root, "btn_rank").map(|n| n.canvas_rect[1])
        && let Some(mut button) = take(&mut doc.root, "btn_openserver")
    {
        place(&mut button, x, y);
        if let Some(row) = find_panel_node_mut(&mut doc.root, "m_middle_btns") {
            row.children.insert(0, button);
        }
    }
}

pub(super) fn bind_main_panel(bound: &BoundUiPanel, mut commands: Commands) {
    use NativeLobbyPanel as Panel;
    let mut bindings = NativeLobbyBindings::new(bound);
    // MainPanel.Awake 0x17F4C74 and onInit 0x17DD3D0; exact root GameObjects slots.
    for (slot, panel) in [
        (2, Panel::Shop),
        (13, Panel::Community),
        (18, Panel::Chat),
        (40, Panel::Talent),
        (43, Panel::Friends),
        (47, Panel::Store),
        (53, Panel::Privilege),
        (79, Panel::Blueprints),
        (85, Panel::Achievement),
        (88, Panel::Leaderboard),
        (90, Panel::WeaponSkins),
        (98, Panel::Face),
        (10, Panel::FirstPunch),
        // `OnPassCheck` [ARM64 0x17E55EC] shows the notice panel only when the
        // server sends ladder info with task type 0 and the notice is still
        // wanted; without that info, the tasks.
        (26, Panel::LadderTask),
        (58, Panel::BlueDiamond),
        (87, Panel::LobbyMarket),
        (102, Panel::Activity),
        (144, Panel::DailyGift),
        (146, Panel::Activity),
    ] {
        bindings.bind_root_slot(bound, slot, LobbyAction::OpenNativePanel(panel));
    }
    // `OnUnionBtn` [ARM64 0x17E3634].
    bindings.bind_root_slot(bound, 44, LobbyAction::OpenUnion);
    bindings.bind_root_slot(bound, 3, LobbyAction::SwitchTab(LobbyTab::Settings));
    bindings.bind_root_slot(bound, 4, LobbyAction::OpenMail);
    bindings.bind_root_slot(bound, 30, LobbyAction::OpenWarChoice(0));
    bindings.bind_root_slot(bound, 28, LobbyAction::OpenWarChoice(0));
    // `<onInit>b__16_5` [ARM64 0x17F66EC]: the nostalgia card opens the war choice.
    bindings.bind_root_slot(bound, 133, LobbyAction::OpenWarChoice(1));
    // Currency '+' buttons route to ShopRechargePanel, the third one to the
    // exchange [`<onInit>b__16_11` 0x1811110], Avatar & Frame to InforPanel.
    for (slot, panel) in [
        (7, Panel::ShopRecharge),
        (39, Panel::Exchange),
        (21, Panel::RoleInfo),
        (22, Panel::RoleInfo),
        (24, Panel::RoleInfo),
        (25, Panel::RoleInfo),
    ] {
        bindings.bind_root_slot(bound, slot, LobbyAction::OpenNativePanel(panel));
    }
    for avatar_node in [
        "m_head_icon",
        "m_touxiangk",
        "head",
        "txt_player_name",
        "txt_id",
    ] {
        bindings.bind_all(bound, avatar_node, LobbyAction::OpenNativePanel(Panel::RoleInfo));
    }
    bindings.bind_root_slot(bound, 130, LobbyAction::ShowLobbyHelp);
    if let Some(e) = bound.first("btn_actMgrStore") {
        bindings.bind(bound, e, LobbyAction::OpenNativePanel(Panel::Store));
    }
    if let Some(e) = bound.first("btn_action") {
        bindings.bind(bound, e, LobbyAction::ToggleEmoteDrawer);
    }
    for (idx, action_id) in [120001_i32, 120002, 120003, 120004, 120005, 120006]
        .into_iter()
        .enumerate()
    {
        if let Some(e) = bound.first(&format!("emote_cell_{idx}")) {
            bindings.bind(bound, e, LobbyAction::PlayLobbyEmote(action_id));
        }
    }
    bindings.bind_substitutions(bound);
    if let Some(root) = bound.by_canvas_path("") {
        // The binding registry goes with the root, as on the login screen, so a
        // scenario can click the buttons by name.
        commands.entity(root).insert((bindings, bound.clone()));
    }
}

// SettingPanel.SetPage 0x19C7494: (SettingPage enum, root page slot, root radio slot).
const SETTING_PAGES: [(u8, usize, usize); 7] = [
    (1, 5, 6),
    (2, 12, 13),
    (5, 8, 7),
    (6, 11, 10),
    (7, 16, 15),
    (8, 18, 17),
    (9, 32, 29),
];

#[derive(Component)]
pub(super) struct NativeSettingsPanel {
    bound: BoundUiPanel,
    sliders: Vec<Entity>,
    choices: Vec<NativeSettingChoice>,
    keys: Vec<native_settings_input::NativeKeyRow>,
}

struct NativeSettingChoice {
    key: &'static str,
    value: f32,
    on: Option<Entity>,
    off: Option<Entity>,
}

fn bind_setting_choices(
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    path_id: i64,
    choices: &[(usize, &'static str, f32)],
    bindings: &mut NativeLobbyBindings,
) -> Vec<NativeSettingChoice> {
    let Some(controller) = controller_ref(doc, path_id) else {
        return Vec::new();
    };
    choices
        .iter()
        .filter_map(|&(slot, key, value)| {
            let entity = bound.controller_slot(controller, "GameObjects", slot)?;
            bindings.bind(bound, entity, LobbyAction::SetNativeSetting(key, value));
            Some(NativeSettingChoice {
                key,
                value,
                on: child_entity(bound, entity, "Background/1/Checkmark")
                    .or_else(|| child_entity(bound, entity, "On")),
                off: child_entity(bound, entity, "Off"),
            })
        })
        .collect()
}

const PIC_CONTROLLER: i64 = -5_573_862_520_862_777_783;
const BASIC_CONTROLLER: i64 = -3_157_394_200_045_618_298;
const OPERATE_CONTROLLER: i64 = -3_056_852_252_049_320_441;
const SENSITIVITY_CONTROLLER: i64 = 6_892_356_099_708_331_960;
const TRUSTEESHIP_CONTROLLER: i64 = -2_301_125_079_781_137_651;

const SENSITIVITY_SLIDER_KEYS: [&str; 14] = [
    "m_sensitivity_vertical",
    "m_sensitivity_horizontal",
    "m_sensitivity_red_aim",
    "m_sensitivity_2_aim",
    "m_sensitivity_4_aim",
    "m_sensitivity_8_aim",
    "m_gyro_vertical",
    "m_gyro_horizontal",
    "m_gyro_red_aim",
    "m_gyro_2_aim",
    "m_gyro_4_aim",
    "m_gyro_8_aim",
    "m_free_view_vertical",
    "m_free_view_horizontal",
];

const OPERATE_CHOICES: [(usize, &str, f32); 5] = [
    (0, "OperateTab", 0.0),
    (1, "OperateTab", 1.0),
    (2, "OperatePreset", 0.0),
    (3, "OperatePreset", 1.0),
    (4, "OperatePreset", 2.0),
];

const SENSITIVITY_CHOICES: [(usize, &str, f32); 5] = [
    (13, "SensitivityLevel", 0.0),
    (14, "SensitivityLevel", 1.0),
    (12, "SensitivityLevel", 2.0),
    (0, "SensitivityLevel", 3.0),
    (9, "GyroInvert", 1.0),
];

const TRUSTEESHIP_CHOICES: [(usize, &str, f32); 3] = [
    (1, "AutoFood", 1.0),
    (2, "AutoMedicine", 1.0),
    (8, "AutoDrink", 1.0),
];

const GATHER_CKB_SECTIONS: [(&str, [&str; 6]); 4] = [
    (
        "scp_resource",
        [
            "Gather_scp_resource_0",
            "Gather_scp_resource_1",
            "Gather_scp_resource_2",
            "Gather_scp_resource_3",
            "Gather_scp_resource_4",
            "Gather_scp_resource_5",
        ],
    ),
    (
        "scp_tool",
        [
            "Gather_scp_tool_0",
            "Gather_scp_tool_1",
            "Gather_scp_tool_2",
            "Gather_scp_tool_3",
            "Gather_scp_tool_4",
            "Gather_scp_tool_5",
        ],
    ),
    (
        "scp_weapon",
        [
            "Gather_scp_weapon_0",
            "Gather_scp_weapon_1",
            "Gather_scp_weapon_2",
            "Gather_scp_weapon_3",
            "Gather_scp_weapon_4",
            "Gather_scp_weapon_5",
        ],
    ),
    (
        "scp_collect",
        [
            "Gather_scp_collect_0",
            "Gather_scp_collect_1",
            "Gather_scp_collect_2",
            "Gather_scp_collect_3",
            "Gather_scp_collect_4",
            "Gather_scp_collect_5",
        ],
    ),
];

// SettingGPicPage.OnInit/refresh methods: native SettingMgr keys and chosen values.
const GRAPHICS_CHOICES: [(usize, &str, f32); 32] = [
    (22, "QualityLevel", -1.0),
    (10, "QualityLevel", 0.0),
    (11, "QualityLevel", 1.0),
    (4, "QualityLevel", 2.0),
    (20, "QualityLevel", 4.0),
    (1, "FrameRateQuality", 0.0),
    (2, "FrameRateQuality", 1.0),
    (3, "FrameRateQuality", 2.0),
    (30, "FrameRateQuality", 3.0),
    (5, "RenderQuality", 1.0),
    (6, "RenderQuality", 2.0),
    (7, "RenderQuality", 3.0),
    (8, "RenderQuality", 4.0),
    (9, "RenderQuality", 5.0),
    (15, "ShadowQuality", 1.0),
    (16, "ShadowQuality", 2.0),
    (17, "ShadowQuality", 3.0),
    (18, "ShadowQuality", 4.0),
    (19, "ShadowQuality", 5.0),
    (12, "ResolutionKey", 0.0),
    (13, "ResolutionKey", 1.0),
    (14, "ResolutionKey", 2.0),
    (23, "ModelCutKey", 1.0),
    (24, "ModelCutKey", 0.0),
    (25, "ModelCutKey", 2.0),
    (26, "PasswordLockKey", 0.0),
    (27, "PasswordLockKey", 1.0),
    (28, "MainBottomShowMode", 0.0),
    (29, "MainBottomShowMode", 1.0),
    (31, "CameraSMAAKey", 0.0),
    (32, "CameraSMAAKey", 1.0),
    (0, "ResetGraphics", 0.0),
];

const BASIC_CHOICES: [(usize, &str, f32); 15] = [
    (2, "LeftShootMode", 0.0),
    (3, "LeftShootMode", 1.0),
    (4, "LeftShootMode", 2.0),
    (12, "HelpAim", 1.0),
    (11, "HelpAim", 0.0),
    (10, "HurtFrontKey", 1.0),
    (9, "HurtFrontKey", 0.0),
    (14, "OpenNameKey", 1.0),
    (13, "OpenNameKey", 0.0),
    (24, "GyroMode", 1.0),
    (25, "GyroMode", 0.0),
    (26, "GyroMode", 2.0),
    (36, "OptionsKaijingMode", 0.0),
    (37, "OptionsKaijingMode", 2.0),
    (38, "OptionsKaijingMode", 1.0),
];

pub(super) use crate::settings::setting_value;

pub(super) fn set_native_setting(profile: &mut PlayerProfileSave, key: &str, value: f32) {
    match key {
        "AutoFood" | "AutoMedicine" | "AutoDrink" | "GyroInvert" => {
            let cur = setting_value(profile, key);
            let next = if cur > 0.5 { 0.0 } else { 1.0 };
            profile.native_settings.insert(key.into(), next);
        }
        k if k.starts_with("Gather_scp_") => {
            let cur = setting_value(profile, k);
            let next = if cur > 0.5 { 0.0 } else { 1.0 };
            profile.native_settings.insert(k.into(), next);
        }
        "GatherBatchResource" | "GatherBatchTool" | "GatherBatchWeapon" => {
            let section_idx = match key {
                "GatherBatchResource" => 0,
                "GatherBatchTool" => 1,
                _ => 2,
            };
            for item_key in GATHER_CKB_SECTIONS[section_idx].1 {
                let next = if value > 0.5 {
                    1.0
                } else if setting_value(profile, item_key) > 0.5 {
                    0.0
                } else {
                    1.0
                };
                profile.native_settings.insert(item_key.into(), next);
            }
        }
        "SensitivityLevel" => {
            profile.native_settings.insert(key.into(), value);
            let preset = match value as i32 {
                0 => Some(0.25),
                1 => Some(0.50),
                2 => Some(0.80),
                _ => None,
            };
            if let Some(p) = preset {
                for sk in SENSITIVITY_SLIDER_KEYS {
                    profile.native_settings.insert(sk.into(), p);
                }
            }
        }
        "ResetGraphics" => {
            for (_, key, _) in GRAPHICS_CHOICES {
                profile.native_settings.remove(key);
            }
            profile.native_settings.remove("SkyQuality");
            profile.native_settings.remove("WaterQuality");
            let defaults = PlayerProfileSave::default();
            profile.fps_tier = defaults.fps_tier;
            profile.quality_tier = defaults.quality_tier;
        }
        "FrameRateQuality" => {
            profile.fps_tier = value.clamp(0.0, 3.0) as u8;
            profile.native_settings.insert("QualityLevel".into(), 4.0);
        }
        "QualityLevel" => {
            if value != 4.0 { profile.quality_tier = if value < 0.0 { PlayerProfileSave::default().quality_tier } else { value.min(2.0) as u8 }; }
            profile.native_settings.insert(key.into(), value);
        }
        "GyroMode" => {
            profile
                .native_settings
                .insert("GyroClose".into(), f32::from(u8::from(value == 0.0)));
            profile
                .native_settings
                .insert("GyroOpen".into(), f32::from(u8::from(value == 1.0)));
            profile
                .native_settings
                .insert("GyroOpenJing".into(), f32::from(u8::from(value == 2.0)));
            profile.native_settings.insert(key.into(), value);
        }
        _ => {
            if [
                "ShadowQuality",
                "RenderQuality",
                "SkyQuality",
                "WaterQuality",
                "ResolutionKey",
                "CameraSMAAKey",
            ]
            .contains(&key)
            {
                profile.native_settings.insert("QualityLevel".into(), 4.0);
            }
            profile.native_settings.insert(key.into(), value);
        }
    }
}

fn controller_ref(doc: &UiPanelDoc, path_id: i64) -> Option<UiAssetRefDto> {
    doc.script_bindings.iter().find_map(|binding| {
        binding
            .owner_component_ref
            .filter(|reference| reference.path_id == path_id)
    })
}

fn child_entity(bound: &BoundUiPanel, entity: Entity, child: &str) -> Option<Entity> {
    let path = entity_path(bound, entity)?;
    bound.by_canvas_path(&format!("{path}/{child}"))
}

fn node_dto_by_entity<'a>(
    bound: &BoundUiPanel,
    root: &'a UiPanelNodeDto,
    entity: Entity,
) -> Option<&'a UiPanelNodeDto> {
    let path = entity_path(bound, entity)?;
    if path.is_empty() {
        return Some(root);
    }
    let mut cur = root;
    for seg in path.split('/') {
        cur = cur.children.iter().find(|ch| ch.name == seg)?;
    }
    Some(cur)
}

fn compute_slider_handle_origin_left_pct(
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    slider: Entity,
) -> f32 {
    let Some(slider_node) = node_dto_by_entity(bound, &doc.root, slider) else {
        return 0.0;
    };
    let Some(area) = slider_node
        .children
        .iter()
        .find(|ch| ch.name == "Handle Slide Area")
    else {
        return 0.0;
    };
    let Some(handle) = area.children.iter().find(|ch| ch.name == "Handle") else {
        return 0.0;
    };
    let area_w = area.canvas_rect[2].max(1.0);
    let handle_w = handle
        .size_delta
        .map_or(handle.canvas_rect[2], |s| s[0] * handle.scale[0].abs());
    let pivot_x = handle.pivot.map_or(0.5, |p| p[0]);
    ((handle.anchored_position[0] - handle_w * pivot_x) / area_w) * 100.0
}

pub(super) fn set_active(commands: &mut Commands, entity: Entity, active: bool) {
    commands.entity(entity).insert(if active {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    });
    commands
        .entity(entity)
        .entry::<Node>()
        .and_modify(move |mut node| {
            node.display = if active { Display::Flex } else { Display::None };
        });
}

fn set_doc_active(node: &mut UiPanelNodeDto, reference: UiAssetRefDto, active: bool) -> bool {
    if node.go_ref == Some(reference) {
        node.active_self = active;
        return true;
    }
    node.children
        .iter_mut()
        .any(|child| set_doc_active(child, reference, active))
}

fn root_slot_ref(doc: &UiPanelDoc, slot: usize) -> Option<UiAssetRefDto> {
    doc.script_bindings.iter().find_map(|binding| {
        (binding.owner_path.as_deref() == Some("")
            && binding.field_name == "GameObjects"
            && binding.slot_index == Some(slot))
        .then_some(binding.target_go_ref)
        .flatten()
    })
}

fn apply_settings_fallback_translations(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
    if l10n.selected_lang_index >= 0
        && let Some(crate::ui::panel_loader::UiPanelGraphicDto::Text { ref mut text, .. }) =
            node.graphic
    {
        let trimmed = text.trim();
        if l10n.tr(trimmed) == trimmed
            && let Some(en) = match trimmed {
                "自动饮水" => Some("Auto Drink"),
                "当水量低于30%" => Some("When Water < 30%"),
                "采集工具选择" => Some("Gather Tool Selection"),
                "采集武器选择" => Some("Gather Weapon Selection"),
                "自动采集范围设置" => Some("Auto Gather Zone"),
                "中心点个数" => Some("Center Count"),
                "移除" => Some("Remove"),
                "添加" => Some("Add"),
                "拖动" => Some("Drag"),
                "名称" => Some("Name"),
                "半径" => Some("Radius"),
                "地图" => Some("Map"),
                s if s.contains("选择第一优先级") => Some("1  1st Priority"),
                s if s.contains("选择第二优先级") => Some("2  2nd Priority"),
                _ => None,
            }
        {
            *text = en.to_owned();
        }
    }
    for ch in &mut node.children {
        apply_settings_fallback_translations(ch, l10n);
    }
}

fn prepare_gather_settings_doc(doc: &mut UiPanelDoc, l10n: &LocalizationDb) {
    if let Some(trust) = find_panel_node_mut(&mut doc.root, "m_trusteeship") {
        // Ensure priority radio buttons show a single active state rather than overlapping On+Off.
        for (btn_name, on_active) in [("btn_radio1", true), ("btn_radio2", false)] {
            if let Some(btn) = find_panel_node_mut(trust, btn_name) {
                for ch in &mut btn.children {
                    if ch.name == "On" {
                        ch.active_self = on_active;
                    } else if ch.name == "Off" {
                        ch.active_self = !on_active;
                    }
                }
            }
        }
        let sections: &[(&str, &[(&str, &str)])] = &[
            (
                "scp_resource",
                &[
                    ("Wood", "木头"),
                    ("Stone", "石头"),
                    ("Sulfur", "硫磺"),
                    ("Iron Ore", "铁矿"),
                    ("Titanium", "钛矿"),
                    ("Cloth", "布料"),
                ],
            ),
            (
                "scp_tool",
                &[
                    ("Stone Hatchet", "石斧"),
                    ("Iron Hatchet", "铁斧"),
                    ("Pickaxe", "铁镐"),
                    ("Chainsaw", "电锯"),
                    ("Drill", "电钻"),
                    ("Torch", "火把"),
                ],
            ),
            (
                "scp_weapon",
                &[
                    ("Bow", "弓箭"),
                    ("Pistol", "手枪"),
                    ("SMG", "冲锋枪"),
                    ("Shotgun", "霰弹枪"),
                    ("Rifle", "步枪"),
                    ("Sniper", "狙击枪"),
                ],
            ),
            (
                "scp_collect",
                &[
                    ("Resources", "资源"),
                    ("Ammo", "弹药"),
                    ("Meds", "药品"),
                    ("Food", "食物"),
                    ("Parts", "零件"),
                    ("Blueprints", "图纸"),
                ],
            ),
        ];
        for (scroll_name, labels) in sections {
            let Some(scroll) = find_panel_node_mut(trust, scroll_name) else {
                continue;
            };
            let Some(cell) = find_panel_node_mut(scroll, "m_cell") else {
                continue;
            };
            let Some(ckbs) = find_panel_node_mut(cell, "m_ckbs") else {
                continue;
            };
            let use_en = l10n.selected_lang_index >= 0;
            for (idx, ckb) in ckbs.children.iter_mut().enumerate() {
                ckb.name = format!("Gather_{scroll_name}_{idx}");
                ckb.is_interactive = true;
                ckb.widget_kind = Some("Button".to_owned());
                let label = labels.get(idx).copied().unwrap_or(("Item", "物品"));
                let display = if use_en { label.0 } else { label.1 };
                for ch in &mut ckb.children {
                    if ch.name == "txt_name"
                        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = ch.graphic
                    {
                        *text = display.to_owned();
                    } else if ch.name == "txt_type"
                        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = ch.graphic
                    {
                        text.clear();
                    } else if ch.name == "Background" {
                        for tex in &mut ch.children {
                            match tex.name.as_str() {
                                "m_tex1" => tex.active_self = true,
                                "m_tex0" | "m_tex2" => tex.active_self = false,
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }
}

fn shift_node_y_recursive(node: &mut UiPanelNodeDto, dy: f32) {
    node.canvas_rect[1] += dy;
    if let Some(ref mut rr) = node.canvas_render_rect {
        rr[1] += dy;
    }
    for ch in &mut node.children {
        shift_node_y_recursive(ch, dy);
    }
}

fn prepare_graphics_settings_doc(doc: &mut UiPanelDoc, l10n: &LocalizationDb) {
    let Some(m_pic) = find_panel_node_mut(&mut doc.root, "m_pic") else {
        return;
    };
    let Some(content) = find_panel_node_mut(m_pic, "content") else {
        return;
    };
    if content.children.iter().any(|c| c.name == "sky_quality_row") {
        return;
    }
    let Some(template_idx) = content.children.iter().position(|c| c.name == "zhenshu") else {
        return;
    };
    let template = content.children[template_idx].clone();
    let row_step = 140.3_f32;
    let (sky_title, water_title, tiers): (&str, &str, [&str; 4]) = match l10n.selected_lang_index {
        -1 => ("天空品质", "水面品质", ["低", "中", "高", "超高"]),
        3 => ("Качество неба", "Качество воды", ["Низкое", "Среднее", "Высокое", "Ультра"]),
        8 => ("Якість неба", "Якість води", ["Низька", "Середня", "Висока", "Ультра"]),
        _ => ("Sky Quality", "Water Quality", ["Low", "Medium", "High", "Ultra"]),
    };

    let build_row = |row_name: &str, title: &str, prefix: &str, dy_from_template: f32| {
        let mut row = template.clone();
        clear_cloned_go_refs_recursive(&mut row);
        row.name = row_name.to_owned();
        row.anchored_position[1] -= dy_from_template;
        row.local_rect[1] += dy_from_template;
        shift_node_y_recursive(&mut row, dy_from_template);
        set_node_text(&mut row, "Text", title);
        if let Some(group) = find_panel_node_mut(&mut row, "GameObject") {
            for (idx, btn) in group.children.iter_mut().enumerate().take(4) {
                btn.name = format!("{prefix}_{}", idx + 1);
                btn.is_interactive = true;
                btn.widget_kind = Some("Button".to_owned());
                set_node_text(btn, "Text (4)", tiers[idx]);
            }
        }
        row
    };

    let sky_row = build_row("sky_quality_row", sky_title, "ckb_sky", 0.0);
    let water_row = build_row("water_quality_row", water_title, "ckb_water", row_step);

    let shift_total = row_step * 2.0;
    for ch in content.children.iter_mut().skip(template_idx) {
        ch.anchored_position[1] -= shift_total;
        ch.local_rect[1] += shift_total;
        shift_node_y_recursive(ch, shift_total);
    }
    if let Some(ref mut sd) = content.size_delta {
        sd[1] += shift_total;
    }
    content.local_rect[3] += shift_total;
    content.canvas_rect[3] += shift_total;
    if let Some(ref mut rr) = content.canvas_render_rect {
        rr[3] += shift_total;
    }
    content.children.insert(template_idx, sky_row);
    content.children.insert(template_idx + 1, water_row);
}

pub(super) fn spawn_native_settings(
    root: &mut ChildSpawnerCommands,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/SettingPanel.json") else {
        return;
    };
    prepare_graphics_settings_doc(&mut doc, &ctx.l10n);
    prepare_gather_settings_doc(&mut doc, &ctx.l10n);
    apply_settings_fallback_translations(&mut doc.root, &ctx.l10n);
    let page = if SETTING_PAGES
        .iter()
        .any(|&(page, _, _)| page == ui_state.settings_subtab)
    {
        ui_state.settings_subtab
    } else {
        1
    };
    for (_, page_slot, _) in SETTING_PAGES {
        if let Some(reference) = root_slot_ref(&doc, page_slot) {
            set_doc_active(&mut doc.root, reference, true);
        }
    }
    let fit_scale = compute_panel_canvas_metrics(&doc, win_size, true).scale;
    let mut hidden_nodes = HashSet::from([
        // Desktop build ships complete bundles; mobile partial download tab would collide with footer.
        "btn_donload".to_owned(),
        // Mutually exclusive sponsorship countdown labels; player starts unsponsored in offline lobby.
        "txt_timeText".to_owned(),
        "txt_restime".to_owned(),
        // Transient graphics-quality switching overlay should stay hidden unless applying presets.
        "m_change".to_owned(),
    ]);
    // Keep existing panel defaults (sibling inactive pages) hidden as well.
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale,
        localize_text: true,
        preview_mode: false,
        hidden_nodes: std::mem::take(&mut hidden_nodes),
        ..default()
    };
    let bound =
        spawn_retained_panel_into(root, &doc, &ctx.asset_server, Some(&ctx.l10n), font, &opts);
    let mut bindings = NativeLobbyBindings::new(&bound);
    bindings.bind_root_slot(&bound, 0, LobbyAction::SwitchTab(LobbyTab::Overview));
    for (id, _, button_slot) in SETTING_PAGES {
        bindings.bind_root_slot(&bound, button_slot, LobbyAction::SetSettingsSubtab(id));
        if let Some(button) = bound.game_object_slot(button_slot) {
            for (child, active) in [("On", page == id), ("Off", page != id)] {
                if let Some(entity) = child_entity(&bound, button, child) {
                    set_active(&mut root.commands(), entity, active);
                }
            }
        }
    }
    for (id, page_slot, _) in SETTING_PAGES {
        if let Some(entity) = bound.game_object_slot(page_slot) {
            set_active(&mut root.commands(), entity, id == page);
        }
    }
    let mut sliders = Vec::new();
    for (path_id, tag, value, maximum) in [
        (
            4_541_547_874_680_693_843,
            "music_vol",
            ctx.profile.music_volume,
            1.0,
        ),
        (
            -6_852_542_401_015_897_005,
            "sfx_vol",
            ctx.profile.sfx_volume,
            1.0,
        ),
        (
            -499_810_559_927_316_136,
            "micValume",
            setting_value(&ctx.profile, "micValume"),
            2.0,
        ),
        (
            -5_184_980_954_268_416_437,
            "speakerVlume",
            setting_value(&ctx.profile, "speakerVlume"),
            2.0,
        ),
        (
            3_284_491_459_048_642_750,
            "m_hp_slider",
            setting_value(&ctx.profile, "m_hp_slider"),
            1.0,
        ),
        (
            2_743_705_825_762_134_116,
            "m_food_slider",
            setting_value(&ctx.profile, "m_food_slider"),
            1.0,
        ),
        (
            -7_922_547_356_994_184_616,
            "m_water_slider",
            setting_value(&ctx.profile, "m_water_slider"),
            1.0,
        ),
        (
            4_801_047_010_730_148_757,
            "m_sensitivity_vertical",
            setting_value(&ctx.profile, "m_sensitivity_vertical"),
            1.0,
        ),
        (
            5_335_196_353_855_717_379,
            "m_sensitivity_horizontal",
            setting_value(&ctx.profile, "m_sensitivity_horizontal"),
            1.0,
        ),
        (
            -6_322_264_205_252_010_539,
            "m_sensitivity_red_aim",
            setting_value(&ctx.profile, "m_sensitivity_red_aim"),
            1.0,
        ),
        (
            503_690_842_796_656_983,
            "m_sensitivity_2_aim",
            setting_value(&ctx.profile, "m_sensitivity_2_aim"),
            1.0,
        ),
        (
            -6_873_587_168_486_124_157,
            "m_sensitivity_4_aim",
            setting_value(&ctx.profile, "m_sensitivity_4_aim"),
            1.0,
        ),
        (
            8_251_772_854_945_170_034,
            "m_sensitivity_8_aim",
            setting_value(&ctx.profile, "m_sensitivity_8_aim"),
            1.0,
        ),
        (
            2_130_781_624_656_561_367,
            "m_gyro_vertical",
            setting_value(&ctx.profile, "m_gyro_vertical"),
            1.0,
        ),
        (
            5_165_362_682_353_981_544,
            "m_gyro_horizontal",
            setting_value(&ctx.profile, "m_gyro_horizontal"),
            1.0,
        ),
        (
            -2_163_816_018_373_396_795,
            "m_gyro_red_aim",
            setting_value(&ctx.profile, "m_gyro_red_aim"),
            1.0,
        ),
        (
            8_811_465_231_626_250_445,
            "m_gyro_2_aim",
            setting_value(&ctx.profile, "m_gyro_2_aim"),
            1.0,
        ),
        (
            6_847_080_269_494_415_519,
            "m_gyro_4_aim",
            setting_value(&ctx.profile, "m_gyro_4_aim"),
            1.0,
        ),
        (
            8_697_730_282_979_211_682,
            "m_gyro_8_aim",
            setting_value(&ctx.profile, "m_gyro_8_aim"),
            1.0,
        ),
        (
            -1_438_333_791_061_168_950,
            "m_free_view_vertical",
            setting_value(&ctx.profile, "m_free_view_vertical"),
            1.0,
        ),
        (
            -4_948_967_224_679_400_270,
            "m_free_view_horizontal",
            setting_value(&ctx.profile, "m_free_view_horizontal"),
            1.0,
        ),
    ] {
        let Some(controller) = controller_ref(&doc, path_id) else {
            continue;
        };
        let Some(slider) = bound.controller_slot(controller, "GameObjects", 2) else {
            continue;
        };
        let slider_props = node_dto_by_entity(&bound, &doc.root, slider)
            .and_then(|node| node.widget_props.as_ref());
        let fill = slider_props
            .and_then(|p| p.slider_fill_ref)
            .and_then(|r| bound.by_go_ref.get(&r).copied())
            .or_else(|| child_entity(&bound, slider, "Fill Area/Fill"));
        let handle = slider_props
            .and_then(|p| p.slider_handle_ref)
            .and_then(|r| bound.by_go_ref.get(&r).copied())
            .or_else(|| child_entity(&bound, slider, "Handle Slide Area/Handle"));
        let handle_image = handle
            .and_then(|h| child_entity(&bound, h, "Image"))
            .or_else(|| child_entity(&bound, slider, "Handle Slide Area/Handle/Image"));
        let label = bound
            .controller_slot(controller, "GameObjects", 3)
            .map(|label| bound.node_text_child.get(&label).copied().unwrap_or(label));
        let handle_origin_left_pct = compute_slider_handle_origin_left_pct(&bound, &doc, slider);
        let mut commands = root.commands();
        let mut entity_commands = commands.entity(slider);
        entity_commands.insert(UiSlider {
            tag: if ["music_vol", "sfx_vol"].contains(&tag) {
                tag.to_owned()
            } else {
                format!("native_setting:{tag}")
            },
            min: 0.0,
            max: maximum,
            value: value.clamp(0.0, maximum),
            fill_entity: fill,
            handle_entity: handle,
            label_entity: label,
            handle_origin_left_pct,
        });
        attach_slider_observers(&mut entity_commands);
        for entity in [fill, handle_image].into_iter().flatten() {
            commands.entity(entity).insert(Pickable::IGNORE);
        }
        if let Some(handle_e) = handle {
            let mut hcmd = commands.entity(handle_e);
            hcmd.remove::<Button>()
                .remove::<BoundNodeButtonMeta>();
            attach_slider_handle_observers(&mut hcmd, slider);
        }
        for (slot, step) in [(0, -1), (1, 1)] {
            if let Some(entity) = bound.controller_slot(controller, "GameObjects", slot) {
                bindings.bind(&bound, entity, LobbyAction::AdjustNativeSlider(tag, step));
            }
        }
        sliders.push(slider);
    }
    let mut choices = bind_setting_choices(
        &bound,
        &doc,
        PIC_CONTROLLER,
        &GRAPHICS_CHOICES,
        &mut bindings,
    );
    for (prefix, key) in [("ckb_sky", "SkyQuality"), ("ckb_water", "WaterQuality")] {
        for tier in 1..=4_u8 {
            let btn_name = format!("{prefix}_{tier}");
            if let Some(entity) = bound.first(&btn_name) {
                let val = f32::from(tier);
                bindings.bind(&bound, entity, LobbyAction::SetNativeSetting(key, val));
                choices.push(NativeSettingChoice {
                    key,
                    value: val,
                    on: child_entity(&bound, entity, "Background/1/Checkmark")
                        .or_else(|| child_entity(&bound, entity, "On")),
                    off: child_entity(&bound, entity, "Off"),
                });
            }
        }
    }
    choices.extend(bind_setting_choices(
        &bound,
        &doc,
        BASIC_CONTROLLER,
        &BASIC_CHOICES,
        &mut bindings,
    ));
    choices.extend(bind_setting_choices(
        &bound,
        &doc,
        OPERATE_CONTROLLER,
        &OPERATE_CHOICES,
        &mut bindings,
    ));
    choices.extend(bind_setting_choices(
        &bound,
        &doc,
        SENSITIVITY_CONTROLLER,
        &SENSITIVITY_CHOICES,
        &mut bindings,
    ));
    choices.extend(bind_setting_choices(
        &bound,
        &doc,
        TRUSTEESHIP_CONTROLLER,
        &TRUSTEESHIP_CHOICES,
        &mut bindings,
    ));
    for (radio_name, prio_val) in [("btn_radio1", 0.0), ("btn_radio2", 1.0)] {
        if let Some(entity) = bound.first(radio_name) {
            bindings.bind(&bound, entity, LobbyAction::SetNativeSetting("GatherPriority", prio_val));
            choices.push(NativeSettingChoice {
                key: "GatherPriority",
                value: prio_val,
                on: child_entity(&bound, entity, "On"),
                off: child_entity(&bound, entity, "Off"),
            });
        }
    }
    for (_, keys) in GATHER_CKB_SECTIONS {
        for key in keys {
            if let Some(entity) = bound.first(key) {
                bindings.bind(&bound, entity, LobbyAction::SetNativeSetting(key, 1.0));
                choices.push(NativeSettingChoice {
                    key,
                    value: 1.0,
                    on: child_entity(&bound, entity, "Background/m_tex1"),
                    off: child_entity(&bound, entity, "Background/m_tex0"),
                });
            }
        }
    }
    for (btn_name, batch_key, batch_val) in [
        ("btn_resource_all", "GatherBatchResource", 1.0),
        ("btn_resource_inverse", "GatherBatchResource", 0.0),
        ("btn_tool_all", "GatherBatchTool", 1.0),
        ("btn_tool_inverse", "GatherBatchTool", 0.0),
        ("btn_weapon_all", "GatherBatchWeapon", 1.0),
        ("btn_weapon_inverse", "GatherBatchWeapon", 0.0),
    ] {
        bindings.bind_all(&bound, btn_name, LobbyAction::SetNativeSetting(batch_key, batch_val));
    }
    if let Some(controller) = controller_ref(&doc, BASIC_CONTROLLER) {
        for (slot, action) in [
            (0, LobbyAction::OpenLanguageModal),
            (21, LobbyAction::BackToLogin),
            (17, LobbyAction::NativeServiceUnavailable("Player reports")),
            (
                18,
                LobbyAction::NativeServiceUnavailable("Customer support"),
            ),
            (28, LobbyAction::NativeServiceUnavailable("QR login")),
            (
                35,
                LobbyAction::NativeServiceUnavailable("Account deletion"),
            ),
        ] {
            if let Some(entity) = bound.controller_slot(controller, "GameObjects", slot) {
                bindings.bind(&bound, entity, action);
            }
        }
        // Native basic settings hide battle-only HUD statistics and suicide outside a battle.
        if let Some(entity) = bound.controller_slot(controller, "GameObjects", 8) {
            set_active(&mut root.commands(), entity, false);
        }
    }
    if let Some(root_entity) = bound.by_canvas_path("") {
        let keys =
            native_settings_input::bind_native_keys(&bound, &doc, &ctx.configs, &mut bindings);
        root.commands().entity(root_entity).insert((
            bindings,
            NativeSettingsPanel {
                bound,
                sliders,
                choices,
                keys,
            },
        ));
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sync_native_settings(
    profile: Res<PlayerProfileSave>,
    ui_state: Res<MainLobbyUiState>,
    l10n: Res<LocalizationDb>,
    panels: Query<&NativeSettingsPanel>,
    mut sliders: Query<&mut UiSlider>,
    mut visibility: Query<&mut Visibility>,
    mut nodes: Query<&mut Node>,
    mut texts: Query<&mut Text>,
) {
    for panel in &panels {
        for (id, page_slot, button_slot) in SETTING_PAGES {
            let selected = id == ui_state.settings_subtab.max(1);
            if let Some(entity) = panel.bound.game_object_slot(page_slot) {
                BoundUiPanel::set_entity_active(entity, selected, &mut visibility, &mut nodes);
            }
            if let Some(button) = panel.bound.game_object_slot(button_slot) {
                for (child, active) in [("On", selected), ("Off", !selected)] {
                    if let Some(entity) = child_entity(&panel.bound, button, child) {
                        BoundUiPanel::set_entity_active(
                            entity,
                            active,
                            &mut visibility,
                            &mut nodes,
                        );
                    }
                }
            }
        }
        for &entity in &panel.sliders {
            if let Ok(mut slider) = sliders.get_mut(entity) {
                slider.value =
                    setting_value(&profile, slider.tag.trim_start_matches("native_setting:"));
                sync_one_slider_visuals(&slider, &mut nodes, &mut texts);
                if let Some(fill) = slider.fill_entity
                    && let Ok(mut node) = nodes.get_mut(fill)
                {
                    node.left = Val::Px(0.0);
                    node.top = Val::Px(0.0);
                    node.height = Val::Percent(100.0);
                }
                if let Some(label) = slider.label_entity
                    && let Ok(mut text) = texts.get_mut(label)
                {
                    text.0 = format!("{}", (slider.value * 100.0).round() as i32);
                }
            }
        }
        for choice in &panel.choices {
            let selected = (setting_value(&profile, choice.key) - choice.value).abs() < 0.001;
            if let Some(entity) = choice.on {
                BoundUiPanel::set_entity_active(entity, selected, &mut visibility, &mut nodes);
            }
            if let Some(entity) = choice.off {
                BoundUiPanel::set_entity_active(entity, !selected, &mut visibility, &mut nodes);
            }
        }
        native_settings_input::sync_native_keys(
            &panel.bound,
            &panel.keys,
            &profile,
            &ui_state,
            &l10n,
            &mut texts,
            &mut visibility,
            &mut nodes,
        );
    }
}

pub(super) fn clear_cloned_go_refs_recursive(node: &mut UiPanelNodeDto) {
    node.go_ref = None;
    for child in &mut node.children {
        clear_cloned_go_refs_recursive(child);
    }
}

pub(super) fn set_node_text(node: &mut UiPanelNodeDto, target: &str, value: &str) {
    if let Some(child) = find_panel_node_mut(node, target)
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = child.graphic
    {
        *text = value.to_owned();
    }
}

pub(super) fn set_doc_node_icon_in_node(
    textures: &mut Vec<UiTextureDto>,
    node: &mut UiPanelNodeDto,
    target: &str,
    asset_path: &str,
) {
    if !textures.iter().any(|t| t.key == asset_path) {
        textures.push(UiTextureDto {
            key: asset_path.to_owned(),
            asset_path: Some(asset_path.to_owned()),
            width: 0,
            height: 0,
            ..Default::default()
        });
    }
    if let Some(child) = find_panel_node_mut(node, target) {
        match &mut child.graphic {
            Some(UiPanelGraphicDto::Image {
                texture_key,
                missing_texture,
                color,
                preserve_aspect,
                ..
            }) => {
                *texture_key = Some(asset_path.to_owned());
                *missing_texture = false;
                *color = [1.0, 1.0, 1.0, 1.0];
                *preserve_aspect = true;
            }
            _ => {
                child.graphic = Some(UiPanelGraphicDto::Image {
                    color: [1.0, 1.0, 1.0, 1.0],
                    texture_key: Some(asset_path.to_owned()),
                    missing_texture: false,
                    image_type: Default::default(),
                    preserve_aspect: true,
                    fill_amount: 1.0,
                    fill_method: None,
                    fill_origin: None,
                    border: [0.0; 4],
                    raw_name: None,
                });
            }
        }
    }
}

fn weapon_icon_for_prop(prop_name: &str) -> Option<&'static str> {
    let low = prop_name.to_ascii_lowercase();
    if low.contains("lewis") || low.contains("mg4") {
        Some("ui/wq_lewis_10001.png")
    } else if low.contains("uts") || low.contains("cfq") {
        Some("ui/wq_uts_10001.png")
    } else if low.contains("sdq") {
        Some("ui/wq_sdq_1_30003.png")
    } else if low.contains("xhq") {
        Some("ui/wq_xhq_1.png")
    } else if low.contains("munu") || low.contains("bq") {
        Some("ui/wq_munu.png")
    } else if low.contains("zjq") || low.contains("m4") || low.contains("qbu") {
        Some("ui/affine_2026_11_17/wq_zjq_2_40001.png")
    } else {
        None
    }
}

pub(super) fn spawn_native_weapons_institute(
    root: &mut ChildSpawnerCommands,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/WeaponsInstitutePanel.json") else {
        return;
    };

    // Hide inactive/unused overlays and show only Weapon Armory view by default.
    for hide_name in [
        "m_role",
        "m_choose",
        "m_kill",
        "m_penqi",
        "m_lvupmaterial",
        "btn_gotoget",
        "btn_cannotlvup",
        "btn_alreadylvup",
        "m_lvupred",
        "m_bgrolehead",
        "m_health",
        "m_defence",
        "m_lock",
        "m_lock_xz",
        "m_unlock_xz",
    ] {
        fn hide_all_named(node: &mut UiPanelNodeDto, target: &str) {
            if node.name == target {
                node.active_self = false;
            }
            for ch in &mut node.children {
                hide_all_named(ch, target);
            }
        }
        hide_all_named(&mut doc.root, hide_name);
    }
    for (btn_name, on_active) in [("btn_weapon", true), ("btn_appearance", false)] {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, btn_name) {
            for ch in &mut btn.children {
                if ch.name == "On" {
                    ch.active_self = on_active;
                } else if ch.name == "Off" {
                    ch.active_self = !on_active;
                }
            }
        }
    }

    set_node_text(&mut doc.root, "txt_gold", &ctx.profile.gold.to_string());
    set_node_text(
        &mut doc.root,
        "txt_coupon",
        &ctx.profile.coupons.to_string(),
    );
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_choosetxt", "All Weapons");
    set_node_text(&mut doc.root, "Text (4)", "Owned");
    if let Some(title_node) = find_panel_node_mut(&mut doc.root, "name")
        && let Some(help_btn) = find_panel_node_mut(title_node, "btn_help")
    {
        shift_node_subtree(help_btn, 235.0, 0.0);
    }

    if let Some(eq_prop) = select_weapon_prop(&ctx.manifest, ctx.profile.equipped_prop_idx) {
        let meta = ctx
            .configs
            .weapon_catalog
            .get(ctx.profile.equipped_prop_idx % ctx.configs.weapon_catalog.len().max(1));
        let item_id = meta.map(|w| w.item_id).unwrap_or(0);
        let dmg = meta.map(|w| w.base_damage).unwrap_or(14);
        let q = meta.map(|w| w.quality).unwrap_or(1);
        let cat = meta
            .map(|w| ctx.l10n.tr(&w.category_cn))
            .unwrap_or("Tactical");
        let name_tag = meta
            .map(|w| ctx.l10n.tr(&w.name_cn))
            .unwrap_or(&eq_prop.name);
        let sfx = meta
            .map(|w| w.sound_hint.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("gunshot.ab");
        set_node_text(&mut doc.root, "m_name", name_tag);
        set_node_text(&mut doc.root, "level", "Research Tier");
        set_node_text(&mut doc.root, "m_level_num", &format!("Q{q}/8"));
        set_node_text(&mut doc.root, "txt_attribute", "Weapon Stats");
        set_node_text(&mut doc.root, "txt_weaponPoint", &format!("#{item_id}"));
        set_node_text(
            &mut doc.root,
            "txt_descname",
            &format!("{cat} • {}", eq_prop.name),
        );
        set_node_text(
            &mut doc.root,
            "txt_desccontent",
            &format!(
                "Item #{item_id} | Base Damage {dmg} | Audio {sfx} | {} triangles",
                eq_prop.triangle_count
            ),
        );
        set_node_text(&mut doc.root, "Text_update", "Equipped / Ready");
        if let Some(dmg_row) = find_panel_node_mut(&mut doc.root, "m_damage") {
            set_node_text(dmg_row, "txt_name", "Damage");
            set_node_text(dmg_row, "txt_num", &dmg.to_string());
        }
        if let Some(ammo_row) = find_panel_node_mut(&mut doc.root, "m_ammunition") {
            set_node_text(ammo_row, "txt_name", "Tier");
            set_node_text(ammo_row, "txt_num", &format!("Q{q}"));
        }
        if let Some(rate_row) = find_panel_node_mut(&mut doc.root, "m_rateoffire") {
            set_node_text(rate_row, "txt_name", "Triangles");
            set_node_text(rate_row, "txt_num", &eq_prop.triangle_count.to_string());
        }
        if let Some(recoil_row) = find_panel_node_mut(&mut doc.root, "m_recoil") {
            set_node_text(recoil_row, "txt_name", "Category");
            set_node_text(recoil_row, "txt_num", cat);
        }
    }

    let mut weapon_indices = selectable_weapon_prop_indices(&ctx.manifest);
    if let Some(pos) = weapon_indices
        .iter()
        .position(|&i| i == ctx.profile.equipped_prop_idx)
    {
        weapon_indices.swap(0, pos);
    }
    let mut cell_actions: Vec<(String, usize)> = Vec::new();
    let assets_root = crate::config::resolve_assets_root();
    if let Some(scroll) = find_panel_node_mut(&mut doc.root, "scp_skin")
        && let Some(content) = find_panel_node_mut(scroll, "content")
        && let Some(template) = find_panel_node_dto(content, "m_cell").cloned()
    {
        let stride_y = template.canvas_rect[3].max(160.0);
        let content_x = content.canvas_rect[0];
        let content_y = content.canvas_rect[1];
        content.children.clear();
        for (idx, prop_idx) in weapon_indices.iter().copied().enumerate() {
            let prop = &ctx.manifest.props[prop_idx];
            let equipped = prop_idx == ctx.profile.equipped_prop_idx;
            let meta = ctx
                .configs
                .weapon_catalog
                .get(prop_idx % ctx.configs.weapon_catalog.len().max(1));
            let dmg = meta.map(|w| w.base_damage).unwrap_or(14);
            let q = meta.map(|w| w.quality).unwrap_or(1);
            let name_tag = meta.map(|w| ctx.l10n.tr(&w.name_cn)).unwrap_or(&prop.name);

            let mut cell = template.clone();
            clear_cloned_go_refs_recursive(&mut cell);
            shift_node_subtree(
                &mut cell,
                content_x - template.canvas_rect[0],
                (content_y - template.canvas_rect[1]) + idx as f32 * stride_y,
            );
            let cell_name = format!("m_armory_weapon_{prop_idx}");
            cell.name = cell_name.clone();
            cell.active_self = true;
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            if let Some(sel) = find_panel_node_mut(&mut cell, "m_select") {
                sel.active_self = equipped;
            }
            if let Some(inuse) = find_panel_node_mut(&mut cell, "m_inuse") {
                inuse.active_self = equipped;
                set_node_text(inuse, "text", "In Use");
            }
            if let Some(tryout) = find_panel_node_mut(&mut cell, "m_tryout") {
                tryout.active_self = false;
            }
            if let Some(sep) = find_panel_node_mut(&mut cell, "m_fen_ge_xian") {
                sep.active_self = false;
            }
            let cell_x = cell.canvas_rect[0];
            let cell_y = cell.canvas_rect[1];
            if let Some(icon_node) = find_panel_node_mut(&mut cell, "m_icon") {
                let r = [cell_x + 24.0, cell_y + 44.0, 316.0, 108.0];
                icon_node.canvas_rect = r;
                icon_node.canvas_render_rect = Some(r);
            }
            if let Some(txt_node) = find_panel_node_mut(&mut cell, "txt_name") {
                // Prefab ships `txt_name` with `m_Enabled = 0` (`graphic_enabled: false`) and a
                // negative x offset clipped by `scp_skin`; enable & align cleanly inside the card.
                txt_node.graphic_enabled = true;
                txt_node.active_self = true;
                let r = [cell_x + 24.0, cell_y + 158.0, 320.0, 38.0];
                txt_node.canvas_rect = r;
                txt_node.canvas_render_rect = Some(r);
                if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = txt_node.graphic {
                    *text = format!("{name_tag} (Q{q} • DMG {dmg})");
                }
            }
            if let Some(icon_path) = weapon_icon_for_prop(&prop.name)
                && assets_root.join(icon_path).exists()
                && let Some(icon_node) = find_panel_node_mut(&mut cell, "m_icon")
                && let Some(UiPanelGraphicDto::Image {
                    ref mut texture_key,
                    ..
                }) = icon_node.graphic
            {
                let key = format!("armory_icon_{prop_idx}");
                *texture_key = Some(key.clone());
                doc.textures.push(crate::ui::panel_loader::UiTextureDto {
                    key,
                    asset_path: Some(icon_path.to_owned()),
                    ..default()
                });
            }
            cell_actions.push((cell_name, prop_idx));
            content.children.push(cell);
        }
        let total_h = (weapon_indices.len().max(1) as f32 * stride_y).max(content.canvas_rect[3]);
        content.canvas_rect[3] = total_h;
        if let Some(ref mut rr) = content.canvas_render_rect {
            rr[3] = total_h;
        }
    }

    let mut whitelist = HashSet::from(["btn_back".to_owned(), "btn_lvup".to_owned()]);
    for (name, _) in &cell_actions {
        whitelist.insert(name.clone());
    }
    let mut opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: compute_panel_canvas_metrics(&doc, win_size, true).scale,
        localize_text: true,
        preview_mode: false,
        interactive_whitelist: Some(whitelist),
        ..default()
    };
    opts.hide_offscreen_nodes = true;
    let bound =
        spawn_retained_panel_into(root, &doc, &ctx.asset_server, Some(&ctx.l10n), font, &opts);
    let mut bindings = NativeLobbyBindings::new(&bound);
    bindings.bind_root_slot(&bound, 10, LobbyAction::SwitchTab(LobbyTab::Overview));
    if let Some(back_e) = bound.first("btn_back") {
        bindings.bind(&bound, back_e, LobbyAction::SwitchTab(LobbyTab::Overview));
    }
    bindings.bind_substitutions(&bound);
    for (cell_name, prop_idx) in cell_actions {
        if let Some(entity) = bound.first(&cell_name) {
            bindings.bind(&bound, entity, LobbyAction::EquipWeapon(prop_idx));
        }
    }
    if let Some(entity) = bound.by_canvas_path("") {
        root.commands().entity(entity).insert(bindings);
    }
}

#[cfg(test)]
fn prepare_achievement_panel_doc(doc: &mut UiPanelDoc, profile: &PlayerProfileSave) {
    lobby_services::prepare_achievement_panel_doc_with_cfg(
        doc,
        profile,
        None,
        0,
        &LocalizationDb::default(),
    );
}

pub(super) fn spawn_native_lobby_panel(
    root: &mut ChildSpawnerCommands,
    panel: NativeLobbyPanel,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) {
    if panel == NativeLobbyPanel::Store {
        native_store::spawn_native_store(root, ui_state, ctx, win_size, font);
        return;
    }
    if panel == NativeLobbyPanel::WeaponSkins {
        spawn_native_weapons_institute(root, ctx, win_size, font);
        return;
    }
    let _ =
        lobby_services::spawn_configured_native_panel(root, panel, ui_state, ctx, win_size, font);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn all_native_lobby_panels_exist_and_have_no_missing_textures() {
        let all_panels = [
            NativeLobbyPanel::Shop,
            NativeLobbyPanel::ShopRecharge,
            NativeLobbyPanel::Store,
            NativeLobbyPanel::RoleInfo,
            NativeLobbyPanel::RoleInfoChange,
            NativeLobbyPanel::RoleRename,
            NativeLobbyPanel::Friends,
            NativeLobbyPanel::Leaderboard,
            NativeLobbyPanel::UnionJoin,
            NativeLobbyPanel::Chat,
            NativeLobbyPanel::Face,
            NativeLobbyPanel::Talent,
            NativeLobbyPanel::Blueprints,
            NativeLobbyPanel::WeaponSkins,
            NativeLobbyPanel::Community,
            NativeLobbyPanel::Privilege,
            NativeLobbyPanel::FirstPunch,
            NativeLobbyPanel::LadderTask,
            NativeLobbyPanel::UnionInfo,
            NativeLobbyPanel::Exchange,
            NativeLobbyPanel::Achievement,
            NativeLobbyPanel::Activity,
            NativeLobbyPanel::DailyGift,
            NativeLobbyPanel::LobbyMarket,
            NativeLobbyPanel::BlueDiamond,
        ];
        let assets = crate::config::resolve_assets_root();
        for panel in all_panels {
            let doc = load_ui_panel_doc(&format!("ui_panels/{}.json", panel.name()))
                .unwrap_or_else(|e| panic!("{panel:?} ({}) missing: {e}", panel.name()));
            for tex in &doc.textures {
                if let Some(path) = tex.asset_path.as_deref() {
                    assert!(
                        assets.join(path).exists(),
                        "{panel:?} ({}) missing texture `{path}`",
                        panel.name()
                    );
                }
            }
        }
    }

    #[test]
    fn gather_settings_doc_replaces_wood_placeholders_and_clears_badge_numbers() {
        let mut doc = load_ui_panel_doc("ui_panels/SettingPanel.json").unwrap();
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        prepare_gather_settings_doc(&mut doc, &l10n);
        let scp_res = find_panel_node_dto(&doc.root, "scp_resource").unwrap();
        let texts: Vec<&str> = scp_res
            .children
            .iter()
            .flat_map(|c| &c.children)
            .flat_map(|m| &m.children)
            .flat_map(|ckb| &ckb.children)
            .flat_map(|ckb_ch| &ckb_ch.children)
            .filter_map(|n| match &n.graphic {
                Some(UiPanelGraphicDto::Text { text, .. }) if !text.is_empty() => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Wood") && texts.contains(&"Stone"), "{texts:?}");
        assert!(!texts.contains(&"木头"), "{texts:?}");
    }

    #[test]
    fn graphics_settings_doc_injects_sky_and_water_quality_tiers() {
        let mut doc = load_ui_panel_doc("ui_panels/SettingPanel.json").unwrap();
        let l10n = LocalizationDb {
            selected_lang_index: 8,
            ..default()
        };
        prepare_graphics_settings_doc(&mut doc, &l10n);
        let sky = find_panel_node_dto(&doc.root, "sky_quality_row").expect("sky_quality_row");
        let water = find_panel_node_dto(&doc.root, "water_quality_row").expect("water_quality_row");
        assert!(find_panel_node_dto(sky, "ckb_sky_4").is_some());
        assert!(find_panel_node_dto(water, "ckb_water_4").is_some());

        let mut profile = PlayerProfileSave::default();
        set_native_setting(&mut profile, "SkyQuality", 4.0);
        set_native_setting(&mut profile, "WaterQuality", 2.0);
        assert_eq!(setting_value(&profile, "QualityLevel"), 4.0);
        assert_eq!(setting_value(&profile, "SkyQuality"), 4.0);
        assert_eq!(setting_value(&profile, "WaterQuality"), 2.0);
        set_native_setting(&mut profile, "ResetGraphics", 0.0);
        assert_eq!(setting_value(&profile, "SkyQuality"), 1.0 + f32::from(profile.quality_tier));
    }

    #[test]
    fn achievement_docs_clear_placeholders_and_double_tabs() {
        let mut ach_doc = load_ui_panel_doc("ui_panels/AchievementPanel.json").unwrap();
        let profile = PlayerProfileSave {
            gold: 2500,
            coupons: 45,
            ..default()
        };
        prepare_achievement_panel_doc(&mut ach_doc, &profile);

        let btn_all = find_panel_node_dto(&ach_doc.root, "btn_all").unwrap();
        assert!(
            btn_all
                .children
                .iter()
                .find(|c| c.name == "On")
                .unwrap()
                .active_self
        );
        assert!(
            !btn_all
                .children
                .iter()
                .find(|c| c.name == "Off")
                .unwrap()
                .active_self
        );
        let btn_tab1 = find_panel_node_dto(&ach_doc.root, "btn_tab1").unwrap();
        assert!(
            !btn_tab1
                .children
                .iter()
                .find(|c| c.name == "On")
                .unwrap()
                .active_self
        );
        assert!(
            btn_tab1
                .children
                .iter()
                .find(|c| c.name == "Off")
                .unwrap()
                .active_self
        );
        for dot in ["m_all_red", "m_tab1_red", "m_award_red"] {
            assert!(
                !find_panel_node_dto(&ach_doc.root, dot).unwrap().active_self,
                "{dot} should be hidden"
            );
        }
        assert!(matches!(
            &find_panel_node_dto(&ach_doc.root, "txt_gold").unwrap().graphic,
            Some(UiPanelGraphicDto::Text { text, .. }) if text == "2500"
        ));
        assert!(matches!(
            &find_panel_node_dto(&ach_doc.root, "txt_coupon").unwrap().graphic,
            Some(UiPanelGraphicDto::Text { text, .. }) if text == "45"
        ));
        assert!(matches!(
            &find_panel_node_dto(&ach_doc.root, "txt_progress").unwrap().graphic,
            Some(UiPanelGraphicDto::Text { text, .. }) if text == "1/12"
        ));
    }

    #[test]
    fn bind_main_panel_routes_header_and_mode_slots_without_unavailable_services() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let mut by_path = HashMap::from([("".to_owned(), root)]);
        let mut go_slots: Vec<Option<Entity>> = vec![None; 150];
        let mut slot_entities = HashMap::new();
        for (idx, slot_ref) in go_slots.iter_mut().enumerate() {
            let e = world.spawn_empty().id();
            by_path.insert(format!("slot_{idx}"), e);
            *slot_ref = Some(e);
            slot_entities.insert(idx, e);
        }
        let mut slots = HashMap::new();
        slots.insert("GameObjects".to_owned(), go_slots);
        // The buttons of the table are found by name; give them their slots.
        let nodes = [
            ("btn_cheku", 112),
            ("btn_drawing", 84),
            ("btn_gold", 9),
            ("btn_competition", 68),
            ("btn_firepower", 81),
            ("btn_communityServer", 122),
        ]
        .map(|(name, slot)| (name.to_owned(), vec![slot_entities[&slot]]));
        let bound = BoundUiPanel {
            panel_name: "MainPanel".to_owned(),
            ref_w: 1920.0,
            ref_h: 1080.0,
            nodes: HashMap::from(nodes),
            by_path,
            by_go_ref: HashMap::new(),
            children_of: HashMap::new(),
            text_nodes: HashMap::new(),
            node_text_child: HashMap::new(),
            tex_handles: HashMap::new(),
            slots,
            controller_slots: HashMap::new(),
            animator_entity: None,
        };
        world
            .run_system_once(move |commands: Commands| {
                bind_main_panel(&bound, commands);
            })
            .expect("bind_main_panel");

        let bindings = world
            .get::<NativeLobbyBindings>(root)
            .expect("NativeLobbyBindings on root");
        let click = |entity: Entity| BoundUiClick {
            panel_name: "MainPanel".to_owned(),
            node_name: String::new(),
            entity,
        };
        for (&idx, &e) in &slot_entities {
            if let Some(act) = bindings.action(&click(e)) {
                assert!(
                    !matches!(act, LobbyAction::NativeServiceUnavailable(_)),
                    "MainPanel slot {idx} must not route to NativeServiceUnavailable"
                );
            }
        }
        for (slot, expected_panel) in [
            (7usize, NativeLobbyPanel::ShopRecharge),
            (9, NativeLobbyPanel::ShopRecharge),
            (39, NativeLobbyPanel::Exchange),
            (26, NativeLobbyPanel::LadderTask),
            (84, NativeLobbyPanel::Blueprints),
            (21, NativeLobbyPanel::RoleInfo),
            (22, NativeLobbyPanel::RoleInfo),
        ] {
            let act = bindings.action(&click(slot_entities[&slot]));
            assert!(
                matches!(act, Some(LobbyAction::OpenNativePanel(p)) if p == expected_panel),
                "slot {slot} routed unexpectedly"
            );
        }
        assert!(matches!(
            bindings.action(&click(slot_entities[&4])),
            Some(LobbyAction::OpenMail)
        ));
        assert!(matches!(
            bindings.action(&click(slot_entities[&112])),
            Some(LobbyAction::AskEnterBase)
        ));
        assert!(matches!(
            bindings.action(&click(slot_entities[&44])),
            Some(LobbyAction::OpenUnion)
        ));
        assert!(matches!(
            bindings.action(&click(slot_entities[&130])),
            Some(LobbyAction::ShowLobbyHelp)
        ));
        for slot in [68, 81, 122] {
            assert!(matches!(
                bindings.action(&click(slot_entities[&slot])),
                Some(LobbyAction::NotAvailable)
            ));
        }
    }

    #[test]
    fn every_substitution_has_a_reason() {
        fn has(node: &UiPanelNodeDto, name: &str) -> bool {
            node.name == name || node.children.iter().any(|child| has(child, name))
        }
        let mut seen = HashSet::new();
        for substitution in SUBSTITUTIONS {
            let Substitution {
                panel,
                button,
                reason,
                ..
            } = substitution;
            assert!(!reason.trim().is_empty(), "{button} has no reason");
            assert!(seen.insert((panel, button)), "{button} is listed twice");
            let doc = load_ui_panel_doc(&format!("ui_panels/{panel}.json")).unwrap();
            assert!(has(&doc.root, button), "{panel} has no {button}");
            if let Instead::Opens(target) = substitution.instead {
                load_ui_panel_doc(&format!("ui_panels/{}.json", target.name())).unwrap();
            }
        }
    }
}
