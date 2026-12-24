//! AnnouncePanel, ported from `SC.UI.AnnouncePanel`: the server's notice, or
//! the user agreement or privacy policy split into pages.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::ui::ScrollPosition;

use super::announce_panel_gen as generated;
use super::announce_panel_gen::slot;
use super::runtime::{self, ClosePorted, OpenPorted, PortedEntry, PortedOpened, PortedPanel};
use crate::config::{GameConfigs, LocalizationDb, resolve_assets_root};
use crate::ui::panel_loader::{BoundUiClick, BoundUiPanel, UiPanelScaledText};

/// UTF-16 units on one page (`m_maxLen`). [ARM64 0x18D95CC]
const PAGE_UNITS: usize = 5000;
/// `MultiLanguageMgr.CurrentLanguageIndex` of Korean. No row of
/// cfg.MultiLanguageIndexCfg has it. [ARM64 0x2127948]
const KOREAN: i32 = 11;
/// Size of the body text; the loader would fit the prefab's long placeholder
/// into the box instead. [AnnouncePanel prefab]
const DESC_FONT_PX: f32 = 30.0;

const TITLE_NOTICE: i32 = 603; // [ARM64 0x18D8A18] [cfg.Strings]
const TITLE_AGREEMENT: i32 = 1290; // [ARM64 0x18D8A18] [cfg.Strings]
const TITLE_PRIVACY: i32 = 1291; // [ARM64 0x18D8A18] [cfg.Strings]

/// `AnnouncePanel.AnnounceType`, with the original's values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnnounceType {
    #[default]
    Announce = 1,
    Proto = 2,
    Private = 3,
}

/// Opens the panel, as `ViewMgr.ShowView<AnnouncePanel>(type)` does. A plain
/// [`OpenPorted`] is the call without a type and shows the notice. While the
/// panel is open, or already asked for, another call is dropped with its type.
/// [ARM64 0x21818C4, 0x2182038]
#[derive(Message, Clone, Copy, Debug)]
pub struct ShowAnnounce(pub AnnounceType);

/// `NoticeMgr._strNoticeContent`. The original downloads it from the notice
/// server, one file per language (`NoticeMgr.CheckDownloadNotice` 0x1E03D78),
/// so it stays empty until something here plays that server.
#[derive(Resource, Default)]
pub struct NoticeContent(pub String);

/// `LoginMgr.showNotice`: the login screen still has the notice to show.
/// Set when the manager is made [ARM64 0x1DAD7AC], cleared on closing.
#[derive(Resource)]
pub struct LoginNotice(pub bool);

impl Default for LoginNotice {
    fn default() -> Self {
        Self(true)
    }
}

/// The original's own plain fields.
#[derive(Resource)]
pub struct State {
    pub m_type: AnnounceType,
    pub m_str_content: String,
    pub m_n_page: i32,
    pub max_page: i32,
    /// The `param` of the next `onShow`.
    param: Option<AnnounceType>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            m_type: AnnounceType::Announce, // [ARM64 0x18D9C00]
            m_str_content: String::new(),
            m_n_page: 1, // [ARM64 0x18D9C00]
            max_page: 0,
            param: None,
        }
    }
}

pub struct AnnouncePanelPlugin;

impl Plugin for AnnouncePanelPlugin {
    fn build(&self, app: &mut App) {
        runtime::register_panel(
            app,
            PortedEntry {
                name: generated::PANEL,
                asset: generated::ASSET,
                slots: generated::SLOTS,
                clicks: generated::CLICKS.iter().map(|(slot, _)| *slot).collect(),
            },
        );
        app.init_resource::<State>()
            .init_resource::<NoticeContent>()
            .init_resource::<LoginNotice>()
            .add_message::<ShowAnnounce>()
            .add_systems(
                Update,
                (
                    on_show_request,
                    on_open,
                    on_notice_change,
                    on_click,
                    on_escape,
                )
                    .chain(),
            )
            // After the loader's resize, which restores the prefab's rectangle.
            .add_systems(PostUpdate, size_content.before(bevy::ui::UiSystems::Layout));
    }
}

/// The nodes the panel writes to.
#[derive(SystemParam)]
struct Nodes<'w, 's> {
    texts: Query<'w, 's, &'static mut Text>,
    scaled: Query<'w, 's, &'static mut UiPanelScaledText>,
    visibility: Query<'w, 's, &'static mut Visibility>,
    layout: Query<'w, 's, &'static mut Node>,
    parents: Query<'w, 's, &'static ChildOf>,
    scrolls: Query<'w, 's, &'static mut ScrollPosition>,
}

impl Nodes<'_, '_> {
    fn set_label(&mut self, panel: &BoundUiPanel, slot: usize, value: &str) {
        if let Some(node) = panel.game_object_slot(slot) {
            panel.set_entity_text(node, value, &mut self.texts);
        }
    }

    fn set_active(&mut self, panel: &BoundUiPanel, slot: usize, active: bool) {
        if let Some(node) = panel.game_object_slot(slot) {
            BoundUiPanel::set_entity_active(node, active, &mut self.visibility, &mut self.layout);
        }
    }

    /// The body text. The files end lines with CR LF, of which only the LF is
    /// drawn here. [DESIGNED]
    fn set_desc(&mut self, panel: &BoundUiPanel, value: &str) {
        self.set_label(panel, slot::TXT_DESC, &value.replace('\r', ""));
    }

    /// `SetY(txt_desc, 0)`: the scroll view goes back to the first line.
    /// [ARM64 0x18D8FDC]
    fn scroll_to_top(&mut self, panel: &BoundUiPanel) {
        let Some(desc) = panel.game_object_slot(slot::TXT_DESC) else {
            return;
        };
        if let Ok(view) = self.parents.get(desc)
            && let Ok(mut scroll) = self.scrolls.get_mut(view.parent())
        {
            scroll.0 = Vec2::ZERO;
        }
    }

    fn use_prefab_font(&mut self, panel: &BoundUiPanel) {
        let text = panel
            .game_object_slot(slot::TXT_DESC)
            .and_then(|node| panel.node_text_child.get(&node));
        if let Some(&text) = text
            && let Ok(mut scaled) = self.scaled.get_mut(text)
        {
            scaled.base_px = DESC_FONT_PX;
        }
    }
}

fn on_show_request(
    mut requests: MessageReader<ShowAnnounce>,
    mut state: ResMut<State>,
    mut open: MessageWriter<OpenPorted>,
    panels: Query<&PortedPanel>,
) {
    // The first request wins.
    let first = requests.read().next().copied();
    requests.clear();
    if let Some(ShowAnnounce(kind)) = first
        && !panels.iter().any(|p| p.0 == generated::PANEL)
    {
        state.param = Some(kind);
        open.write(OpenPorted(generated::PANEL));
    }
}

/// `onShow`. [ARM64 0x18D8A18]
fn on_open(
    mut opened: MessageReader<PortedOpened>,
    mut state: ResMut<State>,
    panels: Query<&BoundUiPanel>,
    notice: Res<NoticeContent>,
    configs: Option<Res<GameConfigs>>,
    l10n: Option<Res<LocalizationDb>>,
    mut nodes: Nodes,
) {
    for opened in opened.read().filter(|o| o.panel == generated::PANEL) {
        let Ok(panel) = panels.get(opened.root) else {
            continue;
        };
        let kind = state.param.take().unwrap_or_default();
        *state = State {
            m_type: kind,
            ..default()
        };
        nodes.use_prefab_font(panel);
        let title = match kind {
            AnnounceType::Announce => TITLE_NOTICE,
            AnnounceType::Proto => TITLE_AGREEMENT,
            AnnounceType::Private => TITLE_PRIVACY,
        };
        if let (Some(configs), Some(l10n)) = (&configs, &l10n) {
            let title = configs.get_string(l10n, title, &[]);
            nodes.set_label(panel, slot::TXT_TITLE, &title);
        }
        if kind == AnnounceType::Announce {
            notice_change(&state, panel, &notice, &mut nodes);
            nodes.set_active(panel, slot::M_INP_NUM, false);
        } else {
            nodes.set_active(panel, slot::M_INP_NUM, true);
            let korean = l10n
                .as_ref()
                .is_some_and(|l| l.selected_lang_index == KOREAN);
            let text = load_text(legal_file(kind, korean));
            load_info_file_complete(&mut state, panel, text, &mut nodes);
        }
    }
}

/// The file under `gameconfig/`. `PlatformMgr.IsOverSea` always says yes in
/// this build [ARM64 0x1F0AB0C], so `proto.txt` and `private.txt` are never
/// read.
fn legal_file(kind: AnnounceType, korean: bool) -> &'static str {
    match (kind, korean) {
        (AnnounceType::Private, true) => "private_kr.txt",
        (AnnounceType::Private, false) => "private_os.txt",
        (_, true) => "proto_kr.txt",
        (_, false) => "proto_os.txt",
    }
}

/// `FileOperation.LoadText`, at once rather than in a coroutine. The whole file
/// is decoded as UTF-8, so its byte-order mark stays as the first UTF-16 unit
/// of the text and counts towards the pages [ARM64 0x360F5B8]. A file that
/// cannot be read shows as empty [ARM64 0x2105ABC].
fn load_text(file: &str) -> String {
    let path = resolve_assets_root().join("gameconfig").join(file);
    match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            warn!("AnnouncePanel: {}: {error}", path.display());
            String::new()
        }
    }
}

/// `LoadInfoFileComplete`. [ARM64 0x18D95CC]
fn load_info_file_complete(
    state: &mut State,
    panel: &BoundUiPanel,
    text: String,
    nodes: &mut Nodes,
) {
    let units = text.encode_utf16().count();
    state.m_str_content = text;
    state.m_n_page = 1;
    state.max_page = units.div_ceil(PAGE_UNITS) as i32;
    if units > PAGE_UNITS {
        nodes.set_active(panel, slot::M_INP_NUM, true);
        show_next_page(state, panel, nodes);
    } else {
        nodes.set_active(panel, slot::M_INP_NUM, false);
        nodes.set_desc(panel, &state.m_str_content);
    }
}

/// The text of a page counted from 1; the last one takes all that is left.
/// Like C# `Substring`, it counts UTF-16 units. [ARM64 0x18D97C8]
fn page_text(content: &str, page: i32, max_page: i32) -> String {
    let units: Vec<u16> = content.encode_utf16().collect();
    let before = usize::try_from(page - 1).unwrap_or(0);
    let start = (before * PAGE_UNITS).min(units.len());
    let end = if page == max_page {
        units.len()
    } else {
        (start + PAGE_UNITS).min(units.len())
    };
    String::from_utf16_lossy(&units[start..end])
}

/// `ShowNextPage`. [ARM64 0x18D97C8]
fn show_next_page(state: &mut State, panel: &BoundUiPanel, nodes: &mut Nodes) {
    if state.m_n_page < 0 {
        state.m_n_page = 1;
    }
    nodes.set_label(panel, slot::TXT_PAGE, &state.m_n_page.to_string());
    let page = page_text(&state.m_str_content, state.m_n_page, state.max_page);
    nodes.set_desc(panel, &page);
    nodes.scroll_to_top(panel);
}

/// `NoticeChange`: only the notice follows the server's text. [ARM64 0x18D8FDC]
fn notice_change(state: &State, panel: &BoundUiPanel, notice: &NoticeContent, nodes: &mut Nodes) {
    if state.m_type != AnnounceType::Announce {
        return;
    }
    nodes.set_desc(panel, &notice.0);
    nodes.scroll_to_top(panel);
}

/// The `onNoticeLoadedComplete` subscription, held from `onInit`
/// [ARM64 0x18D871C] to `onDestroy` [ARM64 0x18D91C0]: only open panels hear it.
fn on_notice_change(
    notice: Res<NoticeContent>,
    state: Res<State>,
    panels: Query<(&PortedPanel, &BoundUiPanel)>,
    mut nodes: Nodes,
) {
    if !notice.is_changed() {
        return;
    }
    for (_, panel) in panels.iter().filter(|(p, _)| p.0 == generated::PANEL) {
        notice_change(&state, panel, &notice, &mut nodes);
    }
}

/// `CloseImpl`. [ARM64 0x18D9360] On the first close the original also reports
/// event "114" (announcement closed) through `PlatformMgr.LoginProcessToBDC`;
/// a server would only have to take that report.
fn close_impl(login: &mut LoginNotice, close: &mut MessageWriter<ClosePorted>) {
    login.0 = false;
    close.write(ClosePorted(generated::PANEL));
}

fn on_click(
    mut clicks: MessageReader<BoundUiClick>,
    mut state: ResMut<State>,
    mut login: ResMut<LoginNotice>,
    mut close: MessageWriter<ClosePorted>,
    panels: Query<&BoundUiPanel>,
    mut nodes: Nodes,
) {
    for click in clicks.read() {
        for panel in &panels {
            match runtime::clicked(panel, click, generated::CLICKS) {
                // `<onInit>b__7_0` [ARM64 0x18D9C64]
                Some(generated::Action::BtnConfirmClick) => close_impl(&mut login, &mut close),
                // `<onInit>b__7_1` [ARM64 0x18D9C70]
                Some(generated::Action::BtnAddClick) if state.m_n_page < state.max_page => {
                    state.m_n_page += 1;
                    show_next_page(&mut state, panel, &mut nodes);
                }
                // `<onInit>b__7_2` [ARM64 0x18D9C8C]
                Some(generated::Action::BtnReduceClick) if state.m_n_page >= 2 => {
                    state.m_n_page -= 1;
                    show_next_page(&mut state, panel, &mut nodes);
                }
                _ => {}
            }
        }
    }
}

/// Escape closes the panel as its button does. [DESIGNED]
fn on_escape(
    keys: Option<Res<ButtonInput<KeyCode>>>,
    panels: Query<&PortedPanel>,
    mut login: ResMut<LoginNotice>,
    mut close: MessageWriter<ClosePorted>,
) {
    if keys.is_some_and(|k| k.just_pressed(KeyCode::Escape))
        && panels.iter().any(|p| p.0 == generated::PANEL)
    {
        close_impl(&mut login, &mut close);
    }
}

/// `_contentRect.sizeDelta = (width, preferredHeight)`: the body is as tall as
/// its text, from the top of the scroll view. [ARM64 0x18D8FDC]
fn size_content(panels: Query<(&PortedPanel, &BoundUiPanel)>, mut nodes: Query<&mut Node>) {
    for (_, panel) in panels.iter().filter(|(p, _)| p.0 == generated::PANEL) {
        let Some(desc) = panel.game_object_slot(slot::TXT_DESC) else {
            continue;
        };
        if let Ok(mut node) = nodes.get_mut(desc)
            && (node.height != Val::Auto || node.top != Val::Px(0.0))
        {
            node.height = Val::Auto;
            node.top = Val::Px(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ported::runtime::PortedRuntimePlugin;

    fn app() -> App {
        let mut configs = GameConfigs::default();
        for (id, text) in [(603, "Notice"), (1290, "Terms"), (1291, "Privacy")] {
            configs.strings.insert(id, text.to_owned());
        }
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .insert_resource(configs)
            .init_resource::<LocalizationDb>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_plugins((PortedRuntimePlugin, AnnouncePanelPlugin));
        app
    }

    fn show(app: &mut App, kind: AnnounceType) {
        app.world_mut().write_message(ShowAnnounce(kind));
        app.update();
        app.update();
    }

    fn panel(app: &mut App) -> Option<BoundUiPanel> {
        let mut panels = app.world_mut().query::<(&PortedPanel, &BoundUiPanel)>();
        panels
            .iter(app.world())
            .find(|(p, _)| p.0 == generated::PANEL)
            .map(|(_, bound)| bound.clone())
    }

    fn node(app: &mut App, slot: usize) -> Entity {
        panel(app).unwrap().game_object_slot(slot).unwrap()
    }

    fn label(app: &mut App, slot: usize) -> String {
        let node = node(app, slot);
        let text = panel(app).unwrap().node_text_child[&node];
        app.world().get::<Text>(text).unwrap().0.clone()
    }

    fn pager_shown(app: &mut App) -> bool {
        let node = node(app, slot::M_INP_NUM);
        app.world().get::<Node>(node).unwrap().display != Display::None
    }

    fn click(app: &mut App, slot: usize) {
        let entity = node(app, slot);
        app.world_mut().write_message(BoundUiClick {
            panel_name: generated::PANEL.to_owned(),
            node_name: String::new(),
            entity,
        });
        app.update();
        app.update();
    }

    #[test]
    fn opens_with_every_slot_and_closes() {
        crate::ported::runtime::assert_opens_and_closes(AnnouncePanelPlugin, generated::PANEL);
    }

    #[test]
    fn without_a_type_it_shows_the_notice_and_no_pager() {
        let mut app = app();
        app.world_mut().write_message(OpenPorted(generated::PANEL));
        app.update();
        assert_eq!(label(&mut app, slot::TXT_TITLE), "Notice");
        assert_eq!(label(&mut app, slot::TXT_DESC), "");
        assert!(!pager_shown(&mut app));

        app.world_mut().resource_mut::<NoticeContent>().0 = "Server down\r\nat 5".into();
        app.update();
        assert_eq!(label(&mut app, slot::TXT_DESC), "Server down\nat 5");
    }

    #[test]
    fn a_notice_that_arrived_earlier_is_shown_on_opening() {
        let mut app = app();
        app.world_mut().resource_mut::<NoticeContent>().0 = "early".into();
        app.update();
        show(&mut app, AnnounceType::Announce);
        assert_eq!(label(&mut app, slot::TXT_DESC), "early");
    }

    #[test]
    fn a_changed_notice_is_read_from_the_top() {
        let mut app = app();
        show(&mut app, AnnounceType::Announce);
        let desc = node(&mut app, slot::TXT_DESC);
        let view = app.world().get::<ChildOf>(desc).unwrap().parent();
        app.world_mut()
            .get_mut::<ScrollPosition>(view)
            .expect("the body is in a scroll view")
            .0 = Vec2::new(0.0, 200.0);
        app.world_mut().resource_mut::<NoticeContent>().0 = "new".into();
        app.update();
        assert_eq!(
            app.world().get::<ScrollPosition>(view).unwrap().0,
            Vec2::ZERO
        );
    }

    #[test]
    fn a_call_while_it_is_open_is_dropped_with_its_type() {
        let mut app = app();
        show(&mut app, AnnounceType::Announce);
        show(&mut app, AnnounceType::Proto);
        assert_eq!(label(&mut app, slot::TXT_TITLE), "Notice");
        click(&mut app, slot::BTN_CONFIRM);
        app.world_mut().write_message(OpenPorted(generated::PANEL));
        app.update();
        assert_eq!(label(&mut app, slot::TXT_TITLE), "Notice");

        // Of two calls at once, the first opens it.
        click(&mut app, slot::BTN_CONFIRM);
        app.world_mut()
            .write_message(ShowAnnounce(AnnounceType::Proto));
        show(&mut app, AnnounceType::Private);
        assert_eq!(label(&mut app, slot::TXT_TITLE), "Terms");
    }

    #[test]
    fn a_file_is_read_whole_with_its_byte_order_mark() {
        for file in [
            "proto_os.txt",
            "private_os.txt",
            "proto_kr.txt",
            "private_kr.txt",
        ] {
            let path = resolve_assets_root().join("gameconfig").join(file);
            let text = load_text(file);
            assert!(text.starts_with('\u{feff}'), "{file}");
            assert_eq!(text.as_bytes(), std::fs::read(path).unwrap(), "{file}");
        }
        assert_eq!(load_text("no_such_file.txt"), "");
    }

    #[test]
    fn the_body_is_as_tall_as_its_text_in_the_prefab_size() {
        let mut app = app();
        show(&mut app, AnnounceType::Announce);
        let desc = node(&mut app, slot::TXT_DESC);
        let layout = app.world().get::<Node>(desc).unwrap();
        assert_eq!((layout.top, layout.height), (Val::Px(0.0), Val::Auto));
        let text = panel(&mut app).unwrap().node_text_child[&desc];
        let scaled = app.world().get::<UiPanelScaledText>(text).unwrap();
        assert_eq!(scaled.base_px, 30.0);
    }

    #[test]
    fn the_policies_have_their_own_title_and_pages() {
        for (kind, title, file) in [
            (AnnounceType::Proto, "Terms", "proto_os.txt"),
            (AnnounceType::Private, "Privacy", "private_os.txt"),
        ] {
            let mut app = app();
            show(&mut app, kind);
            let text = load_text(file);
            let pages = text.encode_utf16().count().div_ceil(5000) as i32;
            assert!(pages > 1, "{file} is one page");
            assert_eq!(label(&mut app, slot::TXT_TITLE), title);
            assert_eq!(app.world().resource::<State>().max_page, pages);
            assert!(pager_shown(&mut app));
            assert_eq!(label(&mut app, slot::TXT_PAGE), "1");
            let first = page_text(&text, 1, pages).replace('\r', "");
            assert_eq!(label(&mut app, slot::TXT_DESC), first);

            // A notice that arrives now must not replace the policy.
            app.world_mut().resource_mut::<NoticeContent>().0 = "new".into();
            app.update();
            assert_eq!(label(&mut app, slot::TXT_DESC), first);
        }
    }

    #[test]
    fn the_pager_turns_pages_and_stops_at_both_ends() {
        let mut app = app();
        show(&mut app, AnnounceType::Proto);
        let text = load_text("proto_os.txt");
        let last = app.world().resource::<State>().max_page;
        let desc = node(&mut app, slot::TXT_DESC);
        let view = app.world().get::<ChildOf>(desc).unwrap().parent();

        click(&mut app, slot::BTN_REDUCE);
        assert_eq!(label(&mut app, slot::TXT_PAGE), "1");
        app.world_mut()
            .get_mut::<ScrollPosition>(view)
            .expect("the body is in a scroll view")
            .0 = Vec2::new(0.0, 200.0);
        for page in 2..=last {
            click(&mut app, slot::BTN_ADD);
            assert_eq!(label(&mut app, slot::TXT_PAGE), page.to_string());
        }
        assert_eq!(
            app.world().get::<ScrollPosition>(view).unwrap().0,
            Vec2::ZERO
        );
        click(&mut app, slot::BTN_ADD);
        assert_eq!(label(&mut app, slot::TXT_PAGE), last.to_string());
        let end = page_text(&text, last, last).replace('\r', "");
        assert_eq!(label(&mut app, slot::TXT_DESC), end);
        click(&mut app, slot::BTN_REDUCE);
        assert_eq!(label(&mut app, slot::TXT_PAGE), (last - 1).to_string());

        // Opening again starts at the first page.
        click(&mut app, slot::BTN_CONFIRM);
        show(&mut app, AnnounceType::Proto);
        assert_eq!(label(&mut app, slot::TXT_PAGE), "1");
    }

    #[test]
    fn pages_are_cut_in_utf16_units() {
        // The first page ends between the halves of a surrogate pair.
        let text = format!("{}\u{1f600}tail", "a".repeat(4999));
        assert_eq!(page_text(&text, 1, 2).encode_utf16().count(), 5000);
        assert!(page_text(&text, 2, 2).ends_with("tail"));
        assert_eq!(page_text(&text, 2, 2).encode_utf16().count(), 5);
        // The last page is not limited to 5000.
        assert_eq!(page_text(&"b".repeat(7000), 1, 1).len(), 7000);
    }

    #[test]
    fn a_text_that_fits_one_page_has_no_pager() {
        fn feed(
            In(text): In<String>,
            mut state: ResMut<State>,
            panels: Query<&BoundUiPanel>,
            mut nodes: Nodes,
        ) {
            let panel = panels.single().unwrap();
            load_info_file_complete(&mut state, panel, text, &mut nodes);
        }
        use bevy::ecs::system::RunSystemOnce;
        let mut app = app();
        show(&mut app, AnnounceType::Proto);
        for (units, pages) in [(5000, 1), (5001, 2)] {
            app.world_mut()
                .run_system_once_with(feed, "c".repeat(units))
                .unwrap();
            assert_eq!(app.world().resource::<State>().max_page, pages);
            assert_eq!(pager_shown(&mut app), pages > 1);
            assert_eq!(label(&mut app, slot::TXT_DESC), "c".repeat(5000));
        }
    }

    #[test]
    fn korean_reads_the_korean_files() {
        assert_eq!(legal_file(AnnounceType::Proto, true), "proto_kr.txt");
        assert_eq!(legal_file(AnnounceType::Private, true), "private_kr.txt");
        let mut app = app();
        app.world_mut()
            .resource_mut::<LocalizationDb>()
            .selected_lang_index = 11;
        show(&mut app, AnnounceType::Private);
        let text = load_text("private_kr.txt");
        assert!(!text.is_empty());
        assert_eq!(app.world().resource::<State>().m_str_content, text);
    }

    #[test]
    fn the_button_and_escape_close_it_and_settle_the_login_notice() {
        let mut app = app();
        show(&mut app, AnnounceType::Announce);
        assert!(app.world().resource::<LoginNotice>().0);
        click(&mut app, slot::BTN_CONFIRM);
        assert!(panel(&mut app).is_none());
        assert!(!app.world().resource::<LoginNotice>().0);

        app.world_mut().resource_mut::<LoginNotice>().0 = true;
        show(&mut app, AnnounceType::Announce);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        app.update();
        assert!(panel(&mut app).is_none());
        assert!(!app.world().resource::<LoginNotice>().0);
    }
}
