//! The client's side of the server's wallet (`net::wallet`): the only place
//! where an answer changes gold, coupons and diamond, and where what was paid
//! for or claimed is handed over. [designed]

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave, PlayerProfileStorage};
use crate::lobby::MainLobbyStageState;
use crate::net::gs::Client2Gs;
use crate::net::protocol::*;
use crate::net::wallet::{WalletReply, WalletRequest};
use crate::states::AppState;
use crate::store_mgr::StoreMgr;
use crate::ui::main_lobby::{LobbyTab, MainLobbyUiState, persist_profile_with_toast};
use crate::ui::reward_panel::{self as rewards, RewardItemGrant, RewardShowMgr};

/// Said when there is no server to ask. [designed]
pub(crate) const OFFLINE_NOTICE: &str = "Server offline. Nothing was changed.";
/// Said when a request was sent and no answer came; it may have been done. [designed]
const UNANSWERED_NOTICE: &str = "The server does not answer. Your request will be sent again.";

/// In the lobby: says when the server stopped answering, and brings its balance
/// once per connection, as soon as there is a role.
pub(crate) fn sync_wallet(
    state: Res<State<AppState>>,
    profile: Res<PlayerProfileSave>,
    client_gs: Option<ResMut<Client2Gs>>,
    ui_state: Option<ResMut<MainLobbyUiState>>,
) {
    let Some(mut gs) = client_gs else {
        return;
    };
    if *state.get() != AppState::MainLobby {
        return;
    }
    if gs.wallet_unanswered
        && let Some(mut ui_state) = ui_state
    {
        gs.wallet_unanswered = false;
        ui_state.status_toast = UNANSWERED_NOTICE.to_owned();
        ui_state.dirty = true;
    }
    // A draft role has no balance of its own yet.
    if profile.active_role_key.is_some()
        && !gs.wallet_synced
        && gs.serves(&profile)
    {
        gs.request_wallet(&profile, WalletRequest::new(LOBBY_OP_SYNC_WALLET, 0, 0));
    }
}

#[derive(SystemParam)]
pub(crate) struct WalletCtx<'w> {
    client_gs: Option<ResMut<'w, Client2Gs>>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    profile: ResMut<'w, PlayerProfileSave>,
    storage: Res<'w, PlayerProfileStorage>,
    ui_state: ResMut<'w, MainLobbyUiState>,
    stage_state: Option<ResMut<'w, MainLobbyStageState>>,
    store: Option<ResMut<'w, StoreMgr>>,
    reward_mgr: Option<ResMut<'w, RewardShowMgr>>,
}

/// Takes over each answer: the balance first, then what an accepted request buys.
pub(crate) fn apply_wallet_replies(mut ctx: WalletCtx, mut out: MessageWriter<WalletReply>) {
    if ctx.client_gs.as_ref().is_none_or(|gs| gs.wallet_replies.is_empty()) {
        return;
    }
    let Some(gs) = &mut ctx.client_gs else {
        return;
    };
    let account = gs.account.clone();
    for reply in std::mem::take(&mut gs.wallet_replies) {
        // An answer for an account that has signed out is not this player's.
        if account != ctx.profile.account_name {
            continue;
        }
        ctx.profile.gold = u64::from(reply.balance.gold);
        ctx.profile.coupons = u64::from(reply.balance.coupons);
        ctx.profile.diamond = u64::from(reply.balance.diamond);
        let message = if reply.hands_over() {
            deliver(&mut ctx, &reply.request).unwrap_or_else(|| reply.message.clone())
        } else {
            reply.message.clone()
        };
        let toast = if message.is_empty() {
            ctx.ui_state.status_toast.clone()
        } else {
            message
        };
        persist_profile_with_toast(&ctx.profile, &ctx.storage.0, &mut ctx.ui_state, &toast);
        ctx.ui_state.dirty = true;
        out.write(reply);
    }
}

/// What an accepted request hands over, and what to say about it.
fn deliver(ctx: &mut WalletCtx, request: &WalletRequest) -> Option<String> {
    let id = request.target_id;
    match request.op {
        LOBBY_OP_SHOP_BUY => {
            let qty = request.param.max(1) as u32;
            let mut fallback = StoreMgr::default();
            let store = ctx.store.as_deref_mut().unwrap_or(&mut fallback);
            let item = store.deliver_purchase(id, qty, &ctx.configs, &mut ctx.profile)?;
            Some(format!("Purchased x{qty} item #{item}!"))
        }
        LOBBY_OP_SELL | LOBBY_OP_DISMANTLE => {
            let mut fallback = StoreMgr::default();
            let store = ctx.store.as_deref_mut().unwrap_or(&mut fallback);
            store.remove_one(id, &mut ctx.profile);
            ctx.ui_state.store_selected_instance = store.selected_instance_id;
            // The server said what it paid.
            None
        }
        LOBBY_OP_CLAIM_ACHIEVEMENT => {
            if ctx.profile.lobby_meta.claimed_achievement_ids.contains(&id) {
                return None;
            }
            ctx.profile.lobby_meta.claimed_achievement_ids.push(id);
            let title = crate::ui::main_lobby::achievement_title(&ctx.configs, &ctx.l10n, id);
            let grants = rewards::achievement_grants(&ctx.configs, &ctx.l10n, id);
            let summary = hand_over(ctx, &title, grants);
            Some(format!("Claimed {title} ({summary})!"))
        }
        LOBBY_OP_CLAIM_SIGNIN => {
            let day = id.max(0) as u32;
            if ctx.profile.lobby_meta.signed_in_days.contains(&day) {
                return None;
            }
            ctx.profile.lobby_meta.signed_in_days.push(day);
            let grants = rewards::sign_in_grants(&ctx.configs, &ctx.l10n, day);
            let summary = hand_over(ctx, &format!("7-Day Sign-In: Day {day}"), grants);
            Some(format!("Checked in Day {day} ({summary})!"))
        }
        LOBBY_OP_CLAIM_ACTIVITY => {
            if ctx.profile.lobby_meta.claimed_activity_ids.contains(&id) {
                return None;
            }
            ctx.profile.lobby_meta.claimed_activity_ids.push(id);
            let grants = rewards::activity_grants(&ctx.configs, &ctx.l10n, id);
            let summary = hand_over(ctx, &format!("Event Task #{id}"), grants);
            Some(format!("Claimed Event #{id} ({summary})!"))
        }
        LOBBY_OP_RESET_TALENT => Some(crate::ui::main_lobby::reset_talents(
            &mut ctx.profile,
            &ctx.configs,
        )),
        LOBBY_OP_REMODEL_ROLE => {
            let chosen = request.appearance.as_deref()?;
            // The preview is over: the chosen look is the role's now.
            ctx.ui_state.end_establish_preview(&mut ctx.profile);
            crate::ui::main_lobby::take_appearance(chosen, &mut ctx.profile);
            if let Some(key) = ctx.profile.active_role_key.clone() {
                ctx.profile
                    .complete_role_creation(&key.account_name, key.server_id);
            }
            if let Some(stage) = &mut ctx.stage_state {
                stage.hero_dirty = true;
            }
            if ctx.ui_state.active_tab == LobbyTab::Establish {
                ctx.ui_state.active_tab = LobbyTab::Overview;
            }
            Some("Appearance remodeled & saved.".to_owned())
        }
        LOBBY_OP_EXPAND_BLUEPRINT => {
            let first = ctx.profile.lobby_meta.saved_blueprints.first_mut()?;
            first.part_count += 4;
            first.floor_count += 1;
            Some("Expanded blueprint capacity!".to_owned())
        }
        // A mail's reward popup says enough; the mail panel hands it out.
        LOBBY_OP_CLAIM_MAIL => Some(String::new()),
        _ => None,
    }
}

fn hand_over(ctx: &mut WalletCtx, title: &str, grants: Vec<RewardItemGrant>) -> String {
    rewards::apply_grants_to_profile(&mut ctx.profile, &grants, &ctx.configs);
    let summary = rewards::format_reward_summary(&grants);
    if let Some(mgr) = &mut ctx.reward_mgr {
        mgr.show_rewards(title, grants);
    }
    summary
}

/// A GlobalServer inside the test's own world: the real rules, no sockets.
#[cfg(test)]
pub(crate) mod test_server {
    use bevy::ecs::system::RunSystemOnce;

    use super::*;
    use crate::net::wallet::{Balance, WalletBook, WalletRules};

    #[derive(Resource)]
    struct Book(WalletBook);

    /// Signs the app's profile in; its configs must already be loaded.
    pub(crate) fn connect(app: &mut App) {
        let profile = app.world().resource::<PlayerProfileSave>();
        let mut gs = Client2Gs::connected_as(&profile.account_name);
        if let Some(key) = &profile.active_role_key {
            gs.gs_server_id = key.server_id;
        }
        let rules = WalletRules::from_configs(app.world().resource::<GameConfigs>());
        app.insert_resource(gs)
            .insert_resource(Book(WalletBook::new(rules, None)))
            .add_message::<WalletReply>();
    }

    /// Answers everything asked so far and takes the answers over.
    pub(crate) fn answer(app: &mut App) {
        let answer = |mut gs: ResMut<Client2Gs>,
                      mut book: ResMut<Book>,
                      profile: Res<PlayerProfileSave>| {
            let mut balance = Balance::of(&profile);
            for asked in gs.asked() {
                let account = gs.account.clone();
                let (accepted, after, message) = book.0.apply(
                    &account,
                    asked.op,
                    asked.target_id,
                    asked.param,
                    &balance.encode(),
                );
                balance = after;
                gs.answer_wallet(asked.op, asked.target_id, accepted, after, message);
            }
        };
        app.world_mut().run_system_once(answer).expect("test server");
        app.world_mut()
            .run_system_once(apply_wallet_replies)
            .expect("wallet replies");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::wallet::Balance;

    /// Every `.gold`, `.coupons` or `.diamond` that is assigned or borrowed to
    /// be changed, outside the test modules.
    fn wallet_writes(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut in_tests = false;
        let mut test_attribute = false;
        for (number, line) in source.lines().enumerate() {
            if in_tests {
                in_tests = line != "}";
                continue;
            }
            if test_attribute && line.starts_with("mod ") {
                in_tests = !line.ends_with(';');
                continue;
            }
            test_attribute = line == "#[cfg(test)]";
            for field in [".gold", ".coupons", ".diamond"] {
                for (at, _) in line.match_indices(field) {
                    let rest = line[at + field.len()..].trim_start();
                    let assigned = (rest.starts_with('=') && !rest.starts_with("=="))
                        || ["+=", "-=", "*=", "/="].iter().any(|op| rest.starts_with(op));
                    let lent = line[..at]
                        .rfind("&mut ")
                        .is_some_and(|from| !line[from + 5..at].contains([' ', '(', ',']));
                    if assigned || lent {
                        found.push(format!("{}: {}", number + 1, line.trim()));
                    }
                }
            }
        }
        found
    }

    #[test]
    fn no_wallet_write_outside_the_response_handler_and_gm() {
        let caught = "a.gold = 1;\nb.coupons -= 2;\nf(&mut c.diamond);\n\
                      if d.gold == 0 {}\n#[cfg(test)]\nmod tests {\n    e.gold = 3;\n}\n";
        assert_eq!(wallet_writes(caught).len(), 3);

        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut folders = vec![src.join("ui")];
        let mut files = vec![src.join("store_mgr.rs")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        // This file takes the server's answer; the GM panel gives money itself.
        files.retain(|p| !p.ends_with("ui/wallet.rs") && !p.ends_with("ui/gm_panel.rs"));
        assert!(files.len() > 10);
        for file in files {
            let writes = wallet_writes(&std::fs::read_to_string(&file).unwrap());
            assert!(writes.is_empty(), "{}: {writes:?}", file.display());
        }
    }

    #[test]
    fn the_lobby_says_when_the_server_stops_answering() {
        let mut gs = Client2Gs::connected_as("A");
        gs.wallet_unanswered = true;
        let mut app = App::new();
        app.insert_resource(State::new(AppState::MainLobby))
            .init_resource::<PlayerProfileSave>()
            .init_resource::<MainLobbyUiState>()
            .insert_resource(gs)
            .add_systems(Update, sync_wallet);
        app.update();
        let said = &app.world().resource::<MainLobbyUiState>().status_toast;
        assert_eq!(said, UNANSWERED_NOTICE);
        assert!(!app.world().resource::<Client2Gs>().wallet_unanswered);
    }

    #[test]
    fn a_refused_purchase_leaves_the_profile_equal_to_the_reply() {
        let path = std::env::temp_dir().join(format!("devx-wallet-reply-{}.json", std::process::id()));
        let gs = Client2Gs::connected_as(&PlayerProfileSave::default().account_name);
        let mut app = App::new();
        app.add_message::<WalletReply>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<MainLobbyUiState>()
            .init_resource::<StoreMgr>()
            .insert_resource(PlayerProfileStorage(path.clone()))
            .insert_resource(gs)
            .add_systems(Update, apply_wallet_replies);
        let before = app.world().resource::<PlayerProfileSave>().clone();

        let asked = WalletRequest::new(LOBBY_OP_SHOP_BUY, 990_001, 2);
        let mut gs = app.world_mut().resource_mut::<Client2Gs>();
        assert!(gs.request_wallet(&before, asked));
        app.update();
        // Asking changes nothing.
        assert_eq!(app.world().resource::<PlayerProfileSave>(), &before);

        let balance = Balance { gold: 11, coupons: 22, diamond: 33 };
        app.world_mut().resource_mut::<Client2Gs>().answer_wallet(
            LOBBY_OP_SHOP_BUY,
            990_001,
            false,
            balance,
            "Insufficient Gold (need 200).".to_owned(),
        );
        app.update();
        let after = app.world().resource::<PlayerProfileSave>();
        assert_eq!(Balance::of(after), balance);
        assert_eq!(after.lobby_store_items, before.lobby_store_items);
        assert_eq!(
            app.world().resource::<MainLobbyUiState>().status_toast,
            "Insufficient Gold (need 200)."
        );
        std::fs::remove_file(path).ok();
    }
}
