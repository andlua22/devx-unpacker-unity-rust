//! Native `SC.UI.GMPanel` overlay (`KeyCode::F9` or `/gm` in ChatPanel).
//! Default closed (`GmPanelState::open == false`); supports currency/item/equipment grants,
//! vehicle & monster spawns, time progression, God Mode / Infinite Ammo, AlertBox & RewardPanel tests.

use bevy::picking::Pickable;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui::ScrollPosition;
use bevy::ui_widgets::{Activate, Button, observe};

use crate::bag_mgr::BagMgr;
use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave, resolve_ui_icon_path};
use crate::net::gs::Client2Gs;
use crate::net::protocol::LOBBY_OP_GM_SET_WALLET;
use crate::net::transport::{NetClientState, NetServerHandle};
use crate::net::wallet::{Balance, WalletRequest};
use crate::states::AppState;
use crate::survival::SurvivalSessionState;
use crate::ui::alert_box::AlertMgr;
use crate::ui::panel_loader::strip_rich_text_tags;
use crate::ui::reward_panel::{
    RewardItemGrant, RewardShowMgr, apply_grants_to_profile, grant_from_drop_fields,
    currency_of, resolve_drop_id_rewards,
};
use crate::ui::widgets::{UiTextInput, UiTextInputChanged, attach_text_input_observers};
use crate::weapons::ActiveGunController;
use crate::sim::ids::monster_ref;
use crate::world_physics::{EnemyKind, VehicleKind};

/// World mutations triggered from `GMPanel` that take effect inside `InGame` server/client worlds.
#[derive(Clone, Debug, PartialEq)]
pub enum GmWorldCmd {
    SpawnVehicle(VehicleKind),
    SpawnMonster { kind: EnemyKind },
    AdvanceHours(f32),
    HealFull,
    SelfKo,
    GrantBagItem { item_id: i32, num: i32 },
}

/// Persistent `SC.UI.GMPanel` state (`open == false` by default).
#[derive(Resource, Default, Debug)]
pub struct GmPanelState {
    pub open: bool,
    pub god_mode: bool,
    pub infinite_ammo: bool,
    pub command_input: String,
    pub status_log: Vec<String>,
    pub pending_world_cmds: Vec<GmWorldCmd>,
    pub dirty: bool,
}

impl GmPanelState {
    pub fn push_log(&mut self, msg: impl Into<String>) {
        self.status_log.push(msg.into());
        if self.status_log.len() > 14 {
            let drain = self.status_log.len() - 14;
            self.status_log.drain(..drain);
        }
        self.dirty = true;
    }

    pub fn enqueue_world(&mut self, cmd: GmWorldCmd) {
        self.pending_world_cmds.push(cmd);
    }

    pub fn toggle_open(&mut self) {
        self.open = !self.open;
        self.dirty = true;
    }
}

/// Mutable execution context used by both `GMPanel` UI buttons and Chat `/gm` slash commands.
pub struct GmCmdCtx<'a> {
    pub configs: &'a GameConfigs,
    pub l10n: &'a LocalizationDb,
    pub profile: &'a mut PlayerProfileSave,
    pub reward_mgr: Option<&'a mut RewardShowMgr>,
    pub alert_mgr: Option<&'a mut AlertMgr>,
    pub gm: &'a mut GmPanelState,
}

#[derive(Component)]
struct GmPanelOverlayRoot;

#[derive(Component)]
struct GmCommandDisplayText;

#[derive(Component)]
struct GmLogText;

#[derive(Component)]
struct GmStatusBadgesText;

#[derive(Component, Clone, Copy)]
enum GmUiButton {
    SubmitInput,
    Close,
    Exec(&'static str),
}

fn make_item_grant(
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    item_id: i32,
    count: u64,
) -> RewardItemGrant {
    let item = configs.item_cfgs.iter().find(|it| it.id == item_id);
    let name = item
        .map(|it| strip_rich_text_tags(l10n.tr(&it.name)).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Item #{item_id}"));
    let icon_path = configs
        .changed_item_icon(item_id)
        .and_then(resolve_ui_icon_path)
        .or_else(|| item.and_then(|it| resolve_ui_icon_path(&it.icon)))
        .or_else(|| resolve_ui_icon_path("tubiao/tb_jb"));
    RewardItemGrant {
        drop_type: 3,
        item_id,
        count: count.max(1),
        is_binding: false,
        name,
        icon_path,
        quality: item.map_or(3, |it| it.quality.max(1)),
    }
}

/// Gives a depot item to the profile and any other item to the battle bag. An account
/// item that the depot does not take is given to neither: it leaves `grants`, and
/// its name goes into `refused`.
fn grant_items(
    ctx: &mut GmCmdCtx<'_>,
    grants: &mut Vec<RewardItemGrant>,
    refused: &mut Vec<String>,
) {
    let account = crate::crafting::account_item_ids(ctx.configs);
    grants.retain(|grant| {
        if crate::store_mgr::StoreMgr::is_depot_item(grant.item_id, ctx.configs) {
            apply_grants_to_profile(ctx.profile, std::slice::from_ref(grant), ctx.configs);
        } else if ctx.configs.item_cfgs.iter().any(|item| item.id == grant.item_id) {
            if account.contains(&grant.item_id) {
                refused.push(format!("{} (#{})", grant.name, grant.item_id));
                return false;
            }
            ctx.gm.enqueue_world(GmWorldCmd::GrantBagItem { item_id: grant.item_id, num: grant.count.min(i32::MAX as u64) as i32 });
        }
        true
    });
}

/// Gives a GM's drop, money included; a player's money comes from the server.
fn grant_with_money(ctx: &mut GmCmdCtx<'_>, grants: &[RewardItemGrant]) {
    apply_grants_to_profile(ctx.profile, grants, ctx.configs);
    let money = currency_of(grants);
    ctx.profile.gold = ctx.profile.gold.saturating_add(money.gold.into());
    ctx.profile.coupons = ctx.profile.coupons.saturating_add(money.coupons.into());
    ctx.profile.diamond = ctx.profile.diamond.saturating_add(money.diamond.into());
}

/// Runs one command and tells the server about any money it gave, which the
/// player's own server keeps. [designed]
fn run_gm_command(raw: &str, ctx: &mut GmCmdCtx<'_>, client_gs: Option<&mut Client2Gs>) {
    let before = Balance::of(ctx.profile);
    let _ = execute_gm_command(raw, ctx);
    if Balance::of(ctx.profile) != before
        && let Some(gs) = client_gs
    {
        gs.request_wallet(ctx.profile, WalletRequest::new(LOBBY_OP_GM_SET_WALLET, 0, 0));
    }
}

fn parse_vehicle_kind(arg: &str) -> Option<VehicleKind> {
    match arg.trim().to_ascii_lowercase().as_str() {
        "heli" | "helicopter" | "zhishengji" | "fly" | "2" => Some(VehicleKind::GunshipHeli),
        "donate" | "customtank" | "custom_tank" | "tank" | "4" => Some(VehicleKind::CustomShopTank),
        "armored" | "armoredtank" | "1" => Some(VehicleKind::ArmoredTank),
        "jeep" | "car" | "0" => Some(VehicleKind::OffroadJeep),
        "boat" | "speedboat" | "3" => Some(VehicleKind::Speedboat),
        "wooden" | "woodenboat" | "5" => Some(VehicleKind::WoodenBoat),
        "truck" | "kache" | "6" => Some(VehicleKind::CargoTruck),
        "huracan" | "lambo" | "lanbojini" | "supercar" | "paoche" | "7" => {
            Some(VehicleKind::HuracanSportsCar)
        }
        _ => None,
    }
}

fn parse_enemy_kind(arg: &str) -> EnemyKind {
    match arg.trim().to_ascii_lowercase().as_str() {
        "tank" | "boss_tank" | "9002" => EnemyKind::BossTank,
        "heli" | "helicopter" | "9003" => EnemyKind::BossHelicopter,
        "brute" | "9004" => EnemyKind::ArmoredInfected,
        "runner" | "zombie" | "9005" => EnemyKind::Infected,
        _ => EnemyKind::PortBossMech,
    }
}

/// Executes any IL2CPP-compatible GM command (`additem`, `drawall`, `god`, `spawnvehicle`, etc.).
pub fn execute_gm_command(raw: &str, ctx: &mut GmCmdCtx<'_>) -> String {
    let normalized = raw.trim().trim_start_matches('/').trim();
    if normalized.is_empty() {
        let msg = "Enter a GM command (e.g. `drawall`, `additem 52001 1`, `god`).".to_owned();
        ctx.gm.push_log(msg.clone());
        return msg;
    }
    let mut parts = normalized.split_whitespace();
    let mut cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    if cmd == "gm" {
        if let Some(next_cmd) = parts.next() {
            cmd = next_cmd.to_ascii_lowercase();
        } else {
            ctx.gm.toggle_open();
            let msg = format!("GMPanel open = {}", ctx.gm.open);
            ctx.gm.push_log(msg.clone());
            return msg;
        }
    }
    let args: Vec<&str> = parts.collect();
    let mut refused = Vec::new();

    let summary = match cmd.as_str() {
        "additem" => {
            let Some(item_id) = args.first().and_then(|s| s.parse::<i32>().ok()) else {
                let err = "Usage: additem <item_id> [count]".to_owned();
                if let Some(ref mut a) = ctx.alert_mgr {
                    a.show(err.clone());
                }
                ctx.gm.push_log(err.clone());
                return err;
            };
            let count = args
                .get(1)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1)
                .clamp(1, 9999);
            let mut grants = vec![make_item_grant(ctx.configs, ctx.l10n, item_id, count)];
            let item_label = grants[0].name.clone();
            grant_items(ctx, &mut grants, &mut refused);
            if !grants.is_empty()
                && let Some(ref mut rm) = ctx.reward_mgr
            {
                rm.show_rewards(format!("GM Grant: {item_label}"), grants);
            }
            format!("Granted {item_label} (#{item_id}) x{count}")
        }
        "additemregion" => {
            let start = args.first().and_then(|s| s.parse::<i32>().ok()).unwrap_or(50010);
            let end = args.get(1).and_then(|s| s.parse::<i32>().ok()).unwrap_or(start + 4);
            let count = args
                .get(2)
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(1)
                .clamp(1, 999);
            let hi = end.min(start.saturating_add(48)).max(start);
            let mut grants = Vec::new();
            for id in start..=hi {
                if ctx.configs.item_cfgs.iter().any(|it| it.id == id) {
                    grants.push(make_item_grant(ctx.configs, ctx.l10n, id, count));
                }
            }
            grant_items(ctx, &mut grants, &mut refused);
            let n = grants.len();
            if !grants.is_empty()
                && let Some(ref mut rm) = ctx.reward_mgr
            {
                rm.show_rewards(format!("GM Range {start}..={hi}"), grants);
            }
            format!("Granted {n} config items across {start}..={hi} x{count}")
        }
        "gold" => {
            let amt = args.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(5000);
            ctx.profile.gold = ctx.profile.gold.saturating_add(amt);
            format!("+{amt} Gold (total {})", ctx.profile.gold)
        }
        "diamond" | "diamonds" => {
            let amt = args.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(1000);
            ctx.profile.diamond = ctx.profile.diamond.saturating_add(amt);
            format!("+{amt} Diamonds (total {})", ctx.profile.diamond)
        }
        "coupon" | "coupons" => {
            let amt = args.first().and_then(|s| s.parse::<u64>().ok()).unwrap_or(500);
            ctx.profile.coupons = ctx.profile.coupons.saturating_add(amt);
            format!("+{amt} Coupons (total {})", ctx.profile.coupons)
        }
        "talent" => {
            let amt = args.first().and_then(|s| s.parse::<u32>().ok()).unwrap_or(50);
            ctx.profile.lobby_meta.talent_points =
                ctx.profile.lobby_meta.talent_points.saturating_add(amt);
            format!(
                "+{amt} Talent Points (total {})",
                ctx.profile.lobby_meta.talent_points
            )
        }
        "drawall" => {
            let grants = [
                grant_from_drop_fields(ctx.configs, ctx.l10n, 0, 1, 10_000),
                grant_from_drop_fields(ctx.configs, ctx.l10n, 2, 1, 5_000),
                grant_from_drop_fields(ctx.configs, ctx.l10n, 19, 1, 2_000),
                grant_from_drop_fields(ctx.configs, ctx.l10n, 20, 1, 100),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            grant_with_money(ctx, &grants);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM All Currencies", grants);
            }
            "Granted +10k Gold, +5k Diamonds, +2k Coupons, +100 Talent Pts".to_owned()
        }
        "material" => {
            let mats = [
                (50010, 500u64),
                (50011, 400),
                (50030, 250),
                (50031, 200),
                (50047, 150),
                (56008, 120),
            ];
            let mut grants = mats
                .iter()
                .map(|&(id, qty)| make_item_grant(ctx.configs, ctx.l10n, id, qty))
                .collect::<Vec<_>>();
            grant_items(ctx, &mut grants, &mut refused);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM Crafting Materials", grants);
            }
            "Granted full Wood/Stone/Iron/Sulfur/Steel/Rope stack".to_owned()
        }
        "allweapon" => {
            let ids = [52001, 52002, 52003, 52004, 52005, 52006, 52901];
            let mut grants = ids
                .iter()
                .map(|&id| make_item_grant(ctx.configs, ctx.l10n, id, 1))
                .collect::<Vec<_>>();
            grant_items(ctx, &mut grants, &mut refused);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM All Weapons", grants);
            }
            format!("Granted {} firearms & RPG", ids.len())
        }
        "allequip" => {
            let mut ids = vec![53001, 53002, 53003, 53004, 53005, 53006];
            for it in ctx.configs.item_cfgs.iter().filter(|it| matches!(it.item_type, 4 | 5)) {
                if !ids.contains(&it.id) {
                    ids.push(it.id);
                }
                if ids.len() >= 10 {
                    break;
                }
            }
            let mut grants = ids
                .iter()
                .map(|&id| make_item_grant(ctx.configs, ctx.l10n, id, 1))
                .collect::<Vec<_>>();
            grant_items(ctx, &mut grants, &mut refused);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM All Equipment", grants);
            }
            format!("Granted {} tactical armor & optics", ids.len())
        }
        "all_bullet" => {
            let bullets = [(53501, 300u64), (53502, 300), (53503, 180), (53511, 20), (54001, 250)];
            let mut grants = bullets
                .iter()
                .map(|&(id, qty)| make_item_grant(ctx.configs, ctx.l10n, id, qty))
                .collect::<Vec<_>>();
            grant_items(ctx, &mut grants, &mut refused);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM Full Ammo Pack", grants);
            }
            "Granted rifle/SMG/sniper/rocket ammunition".to_owned()
        }
        "all_part" => {
            let parts = [(50051, 5u64), (50038, 10), (50013, 20)];
            let mut grants = parts
                .iter()
                .map(|&(id, qty)| make_item_grant(ctx.configs, ctx.l10n, id, qty))
                .collect::<Vec<_>>();
            grant_items(ctx, &mut grants, &mut refused);
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards("GM Vehicle Parts & Medicals", grants);
            }
            "Granted Helicopter parts, Fuel & Bandages".to_owned()
        }
        "addonehour" => {
            ctx.gm.enqueue_world(GmWorldCmd::AdvanceHours(1.0));
            "Advanced survival clock by +1.0h".to_owned()
        }
        "time" => {
            let hrs = args.first().and_then(|s| s.parse::<f32>().ok()).unwrap_or(1.0);
            ctx.gm.enqueue_world(GmWorldCmd::AdvanceHours(hrs));
            format!("Advanced survival clock by {hrs:+.1}h")
        }
        "god" => {
            ctx.gm.god_mode = !ctx.gm.god_mode;
            ctx.gm.enqueue_world(GmWorldCmd::HealFull);
            if let Some(ref mut a) = ctx.alert_mgr {
                a.show(format!("GM God Mode: {}", if ctx.gm.god_mode { "ON" } else { "OFF" }));
            }
            format!("God Mode = {}", ctx.gm.god_mode)
        }
        "buff" => {
            let enable = !(ctx.gm.god_mode && ctx.gm.infinite_ammo);
            ctx.gm.god_mode = enable;
            ctx.gm.infinite_ammo = enable;
            ctx.gm.enqueue_world(GmWorldCmd::HealFull);
            if let Some(ref mut a) = ctx.alert_mgr {
                a.show(format!(
                    "GM Combat Buff: God={} | InfAmmo={}",
                    ctx.gm.god_mode, ctx.gm.infinite_ammo
                ));
            }
            format!(
                "Combat Buff: God={}, InfiniteAmmo={}",
                ctx.gm.god_mode, ctx.gm.infinite_ammo
            )
        }
        "heal" => {
            ctx.gm.enqueue_world(GmWorldCmd::HealFull);
            "Queued full player & vehicle heal".to_owned()
        }
        "kill_self" => {
            ctx.gm.god_mode = false;
            ctx.gm.enqueue_world(GmWorldCmd::SelfKo);
            "Disabled God Mode & queued self KO".to_owned()
        }
        "fly" => {
            ctx.gm.enqueue_world(GmWorldCmd::SpawnVehicle(VehicleKind::GunshipHeli));
            "Queued Helicopter spawn ahead of player".to_owned()
        }
        "spawnvehicle" => {
            let kind = args
                .first()
                .and_then(|a| parse_vehicle_kind(a))
                .unwrap_or(VehicleKind::CustomShopTank);
            ctx.gm.enqueue_world(GmWorldCmd::SpawnVehicle(kind));
            format!("Queued vehicle spawn: {}", kind.label())
        }
        "spawnmonster" => {
            let kind = parse_enemy_kind(args.first().copied().unwrap_or("9001"));
            ctx.gm.enqueue_world(GmWorldCmd::SpawnMonster { kind });
            format!("Queued monster spawn: {}", kind.label())
        }
        "reward" => {
            let drop_id = args.first().and_then(|s| s.parse::<i32>().ok()).unwrap_or(20010);
            let mut grants = resolve_drop_id_rewards(ctx.configs, ctx.l10n, drop_id);
            if grants.is_empty() {
                grants = vec![
                    grant_from_drop_fields(ctx.configs, ctx.l10n, 0, 1, 250)
                        .unwrap_or_else(|| make_item_grant(ctx.configs, ctx.l10n, 50010, 100)),
                ];
            }
            grant_with_money(ctx, &grants);
            let n = grants.len();
            if let Some(ref mut rm) = ctx.reward_mgr {
                rm.show_rewards(format!("GM Drop #{drop_id}"), grants);
            }
            format!("Triggered RewardPanel for Drop #{drop_id} ({n} items)")
        }
        "alert" => {
            let text = if args.is_empty() {
                "GM Test AlertBox Notice".to_owned()
            } else {
                args.join(" ")
            };
            if let Some(ref mut a) = ctx.alert_mgr {
                a.show(text.clone());
            }
            format!("Dispatched AlertBox: {text}")
        }
        other => {
            let msg = format!("Unknown GM command `{other}`");
            if let Some(ref mut a) = ctx.alert_mgr {
                a.show(msg.clone());
            }
            msg
        }
    };

    let summary = match refused.first() {
        None => summary,
        Some(first) => {
            let notice = if refused.len() == 1 {
                format!("{first} is an account item; it cannot go into the battle bag")
            } else {
                format!("{} account items cannot go into the battle bag, such as {first}", refused.len())
            };
            if let Some(ref mut a) = ctx.alert_mgr {
                a.show(notice.clone());
            }
            // A single refused item granted nothing; a range or a pack reports both.
            if cmd == "additem" {
                notice
            } else {
                format!("{summary}. {notice}")
            }
        }
    };

    ctx.gm.push_log(summary.clone());
    summary
}

fn handle_gm_hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    mut gm: ResMut<GmPanelState>,
    session: Option<Res<crate::survival::SurvivalSessionState>>,
) {
    if session.is_some_and(|session| session.settings_blocks_input()) { return; }
    if keys.just_pressed(KeyCode::F9) {
        gm.toggle_open();
    } else if gm.open && keys.just_pressed(KeyCode::Escape) {
        gm.open = false;
        gm.dirty = true;
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_gm_text_inputs(
    mut inputs: MessageReader<UiTextInputChanged>,
    mut gm: ResMut<GmPanelState>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
    mut profile: ResMut<PlayerProfileSave>,
    mut reward_mgr: Option<ResMut<RewardShowMgr>>,
    mut alert_mgr: Option<ResMut<AlertMgr>>,
    mut client_gs: Option<ResMut<Client2Gs>>,
) {
    let mut submit_text: Option<String> = None;
    for ev in inputs.read() {
        if ev.tag == "gm_cmd_inp" {
            gm.command_input = ev.value.clone();
            if ev.submitted {
                submit_text = Some(ev.value.clone());
            }
        }
    }
    if let Some(raw) = submit_text {
        let mut ctx = GmCmdCtx {
            configs: &configs,
            l10n: &l10n,
            profile: &mut profile,
            reward_mgr: reward_mgr.as_deref_mut(),
            alert_mgr: alert_mgr.as_deref_mut(),
            gm: &mut gm,
        };
        run_gm_command(&raw, &mut ctx, client_gs.as_deref_mut());
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_gm_world_commands_system(
    state: Res<State<AppState>>,
    mut gm: ResMut<GmPanelState>,
    configs: Res<GameConfigs>,
    mut bag_mgr: Option<ResMut<BagMgr>>,
    mut survival: Option<ResMut<SurvivalSessionState>>,
    mut net_client: Option<ResMut<NetClientState>>,
    mut server_opt: Option<ResMut<NetServerHandle>>,
    mut gun: Option<ResMut<ActiveGunController>>,
) {
    // Enforce God Mode and Infinite Ammo continuously while InGame.
    if *state.get() == AppState::InGame {
        if gm.infinite_ammo
            && let Some(ref mut g) = gun
        {
            let cap = g.current_preset().map_or(30, |p| p.stats.mag_capacity);
            if g.cur_mag < cap {
                g.cur_mag = cap;
            }
            if let Some(ref mut nc) = net_client
                && nc.ammo < 120
            {
                nc.ammo = 240;
            }
        }
        if gm.god_mode
            && let Some(ref mut srv) = server_opt
        {
            srv.world.gm_heal_local_players();
        }
    }

    if gm.pending_world_cmds.is_empty() {
        return;
    }
    let cmds = std::mem::take(&mut gm.pending_world_cmds);
    for cmd in cmds {
        match cmd {
            GmWorldCmd::AdvanceHours(delta) => {
                if let Some(ref mut surv) = survival {
                    surv.game_time_hours = (surv.game_time_hours + delta).rem_euclid(24.0);
                }
            }
            GmWorldCmd::GrantBagItem { item_id, num } => {
                if let Some(ref mut nc) = net_client {
                    let e = nc.inventory.entry(item_id).or_insert(0);
                    *e = e.saturating_add(num);
                    if let Some(ref mut bag) = bag_mgr {
                        bag.sync_from_inventory(&nc.inventory, &configs);
                    }
                }
                if let Some(ref mut srv) = server_opt {
                    srv.world.gm_grant_local_item(item_id, num);
                }
            }
            GmWorldCmd::HealFull => {
                if let Some(ref mut srv) = server_opt {
                    srv.world.gm_heal_local_players();
                }
                if let Some(ref mut surv) = survival
                    && surv.active_vehicle_max_hp > 0
                {
                    surv.active_vehicle_hp = surv.active_vehicle_max_hp;
                }
            }
            GmWorldCmd::SelfKo => {
                if let Some(ref mut srv) = server_opt {
                    srv.world.gm_self_ko_local_players();
                }
            }
            GmWorldCmd::SpawnVehicle(kind) => {
                if let Some(ref mut srv) = server_opt {
                    srv.world.gm_spawn_vehicle(kind.vehicle_cfg_id());
                }
            }
            GmWorldCmd::SpawnMonster { kind } => {
                if let Some(ref mut srv) = server_opt {
                    srv.world.gm_spawn_monster(monster_ref(kind));
                }
            }
        }
    }
}

fn gm_action_button(
    parent: &mut ChildSpawnerCommands,
    label: &str,
    action: GmUiButton,
    btn_tex: Handle<Image>,
    font: FontSource,
    tint: Color,
) {
    parent
        .spawn((
            Button,
            Hovered::default(),
            Pickable::default(),
            action,
            ImageNode {
                image: btn_tex,
                color: tint,
                ..default()
            },
            Node {
                width: px(198.0),
                height: px(42.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            observe(
                |activate: On<Activate>,
                 btns: Query<&GmUiButton>,
                 mut gm: ResMut<GmPanelState>,
                 configs: Res<GameConfigs>,
                 l10n: Res<LocalizationDb>,
                 mut profile: ResMut<PlayerProfileSave>,
                 mut reward_mgr: Option<ResMut<RewardShowMgr>>,
                 mut alert_mgr: Option<ResMut<AlertMgr>>,
                 mut client_gs: Option<ResMut<Client2Gs>>| {
                    let Ok(&act) = btns.get(activate.entity) else {
                        return;
                    };
                    match act {
                        GmUiButton::Close => {
                            gm.open = false;
                            gm.dirty = true;
                        }
                        GmUiButton::SubmitInput => {
                            let raw = gm.command_input.clone();
                            let mut ctx = GmCmdCtx {
                                configs: &configs,
                                l10n: &l10n,
                                profile: &mut profile,
                                reward_mgr: reward_mgr.as_deref_mut(),
                                alert_mgr: alert_mgr.as_deref_mut(),
                                gm: &mut gm,
                            };
                            run_gm_command(&raw, &mut ctx, client_gs.as_deref_mut());
                        }
                        GmUiButton::Exec(cmd_str) => {
                            let mut ctx = GmCmdCtx {
                                configs: &configs,
                                l10n: &l10n,
                                profile: &mut profile,
                                reward_mgr: reward_mgr.as_deref_mut(),
                                alert_mgr: alert_mgr.as_deref_mut(),
                                gm: &mut gm,
                            };
                            run_gm_command(cmd_str, &mut ctx, client_gs.as_deref_mut());
                        }
                    }
                },
            ),
        ))
        .with_children(|b| {
            b.spawn((
                Text::new(label),
                TextFont::from(font.clone()).with_font_size(14.0),
                TextColor(Color::srgb(0.97, 0.98, 1.0)),
            ));
        });
}

#[allow(clippy::type_complexity)]
fn sync_gm_panel_overlay(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut gm: ResMut<GmPanelState>,
    roots: Query<Entity, With<GmPanelOverlayRoot>>,
    mut badge_q: Query<
        &mut Text,
        (
            With<GmStatusBadgesText>,
            Without<GmLogText>,
            Without<GmCommandDisplayText>,
        ),
    >,
    mut log_q: Query<
        &mut Text,
        (
            With<GmLogText>,
            Without<GmStatusBadgesText>,
            Without<GmCommandDisplayText>,
        ),
    >,
) {
    if !gm.open {
        for e in &roots {
            commands.entity(e).despawn();
        }
        return;
    }

    if roots.is_empty() {
        let font: FontSource = asset_server.load("fonts/Arial.ttf").into();
        let panel_bg: Handle<Image> = asset_server.load("ui/BagAndBuildPanel_bg_1.png");
        let btn_primary: Handle<Image> = asset_server.load("ui/icons/common/com_anniu_1.png");
        let btn_warn: Handle<Image> = asset_server.load("ui/icons/common/com_anniu_2.png");

        commands
            .spawn((
                Name::new("SC.UI.GMPanel"),
                GmPanelOverlayRoot,
                GlobalZIndex(960),
                Pickable::default(),
                BackgroundColor(Color::srgba(0.02, 0.03, 0.06, 0.72)),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(0.0),
                    top: px(0.0),
                    width: percent(100.0),
                    height: percent(100.0),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|overlay| {
                overlay
                    .spawn((
                        Pickable::default(),
                        ImageNode {
                            image: panel_bg,
                            color: Color::srgba(0.95, 0.97, 1.0, 0.98),
                            ..default()
                        },
                        Node {
                            width: px(920.0),
                            height: px(600.0),
                            padding: UiRect::all(px(20.0)),
                            flex_direction: FlexDirection::Column,
                            row_gap: px(12.0),
                            ..default()
                        },
                    ))
                    .with_children(|card| {
                        // Header row (title + God/Ammo badge + btn_cancel)
                        card.spawn((
                            Node {
                                width: percent(100.0),
                                height: px(46.0),
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ))
                        .with_children(|hdr| {
                            hdr.spawn((
                                Text::new("GM DEVELOPER CONSOLE [F9 / /gm]"),
                                TextFont::from(font.clone()).with_font_size(20.0),
                                TextColor(Color::srgb(0.98, 0.86, 0.38)),
                            ));
                            hdr.spawn((
                                GmStatusBadgesText,
                                Text::new(format!(
                                    "God: {} | InfAmmo: {}",
                                    if gm.god_mode { "ON" } else { "OFF" },
                                    if gm.infinite_ammo { "ON" } else { "OFF" }
                                )),
                                TextFont::from(font.clone()).with_font_size(14.0),
                                TextColor(Color::srgb(0.55, 0.92, 0.68)),
                            ));
                            gm_action_button(
                                hdr,
                                "Close [ESC]",
                                GmUiButton::Close,
                                btn_warn.clone(),
                                font.clone(),
                                Color::WHITE,
                            );
                        });

                        // Command input row (`inp_field` + `btn_submit`)
                        card.spawn((
                            Node {
                                width: percent(100.0),
                                height: px(46.0),
                                flex_direction: FlexDirection::Row,
                                column_gap: px(10.0),
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ))
                        .with_children(|row| {
                            let text_e = row
                                .spawn((
                                    GmCommandDisplayText,
                                    Text::new(gm.command_input.as_str()),
                                    TextFont::from(font.clone()).with_font_size(15.0),
                                    TextColor(Color::srgb(0.95, 0.97, 1.0)),
                                ))
                                .id();
                            let ph_e = row
                                .spawn((
                                    Text::new("Type GM cmd: additem 52001 1, drawall, reward 20010, spawnvehicle tank..."),
                                    TextFont::from(font.clone()).with_font_size(13.0),
                                    TextColor(Color::srgba(0.65, 0.70, 0.78, 0.7)),
                                ))
                                .id();
                            let mut ec = row.spawn((
                                Pickable::default(),
                                BackgroundColor(Color::srgba(0.06, 0.08, 0.12, 0.95)),
                                BorderColor::all(Color::srgba(0.45, 0.65, 0.88, 0.9)),
                                Node {
                                    flex_grow: 1.0,
                                    height: px(42.0),
                                    padding: UiRect::horizontal(px(12.0)),
                                    border: UiRect::all(px(1.5)),
                                    align_items: AlignItems::Center,
                                    ..default()
                                },
                                UiTextInput {
                                    tag: "gm_cmd_inp".to_owned(),
                                    value: gm.command_input.clone(),
                                    placeholder: String::new(),
                                    max_len: 120,
                                    submit_on_enter: true,
                                    text_entity: Some(text_e),
                                    ..default()
                                },
                                super::widgets::UiTextInputPlaceholder(ph_e),
                            ));
                            ec.add_child(text_e);
                            ec.add_child(ph_e);
                            attach_text_input_observers(&mut ec);

                            gm_action_button(
                                row,
                                "Execute Cmd",
                                GmUiButton::SubmitInput,
                                btn_primary.clone(),
                                font.clone(),
                                Color::WHITE,
                            );
                        });

                        // Official `SC.UI.GMPanel` preset action grid (`_addBtns`)
                        card.spawn((
                            Node {
                                width: percent(100.0),
                                flex_direction: FlexDirection::Row,
                                flex_wrap: FlexWrap::Wrap,
                                row_gap: px(10.0),
                                column_gap: px(10.0),
                                ..default()
                            },
                        ))
                        .with_children(|grid| {
                            const PRESETS: [(&str, &str, bool); 16] = [
                                ("DrawAll Currencies", "drawall", true),
                                ("+1000 Gold", "gold 1000", false),
                                ("+500 Diamonds", "diamond 500", false),
                                ("All Materials", "material", true),
                                ("All Weapons", "allweapon", true),
                                ("All Equipment", "allequip", true),
                                ("All Bullets", "all_bullet", false),
                                ("Heli Parts & Fuel", "all_part", false),
                                ("+1 Hour Clock", "addonehour", false),
                                ("God + InfAmmo", "buff", true),
                                ("Full Heal", "heal", false),
                                ("Spawn Helicopter", "fly", true),
                                ("Spawn Donate Tank", "spawnvehicle tank", true),
                                ("Spawn World Boss", "spawnmonster 9002", true),
                                ("Test RewardPanel", "reward 20010", true),
                                ("Test AlertBox", "alert GM AlertBox Ready", false),
                            ];
                            for (lbl, cmd_s, primary) in PRESETS {
                                let tex = if primary {
                                    btn_primary.clone()
                                } else {
                                    btn_warn.clone()
                                };
                                gm_action_button(
                                    grid,
                                    lbl,
                                    GmUiButton::Exec(cmd_s),
                                    tex,
                                    font.clone(),
                                    Color::WHITE,
                                );
                            }
                            gm_action_button(
                                grid,
                                "Self KO",
                                GmUiButton::Exec("kill_self"),
                                btn_warn.clone(),
                                font.clone(),
                                Color::srgb(1.0, 0.65, 0.65),
                            );
                        });

                        // Execution log viewport
                        card.spawn((
                            BackgroundColor(Color::srgba(0.03, 0.05, 0.09, 0.88)),
                            Node {
                                width: percent(100.0),
                                flex_grow: 1.0,
                                padding: UiRect::all(px(10.0)),
                                overflow: Overflow::scroll_y(),
                                ..default()
                            },
                            ScrollPosition::default(),
                        ))
                        .with_children(|log_box| {
                            let joined = if gm.status_log.is_empty() {
                                "Ready. Press F9 or type `/gm` to toggle.".to_owned()
                            } else {
                                gm.status_log.join("\n")
                            };
                            log_box.spawn((
                                GmLogText,
                                Text::new(joined),
                                TextFont::from(font.clone()).with_font_size(13.0),
                                TextColor(Color::srgb(0.84, 0.90, 0.98)),
                            ));
                        });
                    });
            });
        gm.dirty = false;
        return;
    }

    if gm.dirty {
        for mut txt in &mut badge_q {
            txt.0 = format!(
                "God: {} | InfAmmo: {}",
                if gm.god_mode { "ON" } else { "OFF" },
                if gm.infinite_ammo { "ON" } else { "OFF" }
            );
        }
        for mut txt in &mut log_q {
            txt.0 = if gm.status_log.is_empty() {
                "Ready. Press F9 or type `/gm` to toggle.".to_owned()
            } else {
                gm.status_log.join("\n")
            };
        }
        gm.dirty = false;
    }
}

/// Plugin registering `SC.UI.GMPanel` hotkey (`F9`), overlay, and world command executor.
pub struct GmPanelPlugin;

impl Plugin for GmPanelPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GmPanelState>().add_systems(
            Update,
            (
                handle_gm_hotkeys.after(crate::ui::main_lobby::BattleSettingsSet),
                handle_gm_text_inputs,
                apply_gm_world_commands_system,
                sync_gm_panel_overlay,
            )
                .chain(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gm_and_chat_refuse_account_items_with_a_notice() {
        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let mut profile = PlayerProfileSave::default();
        let mut reward_mgr = RewardShowMgr::default();
        let mut alert_mgr = AlertMgr::default();
        let mut gm = GmPanelState::default();
        let mut ctx = GmCmdCtx {
            configs: &configs,
            l10n: &l10n,
            profile: &mut profile,
            reward_mgr: Some(&mut reward_mgr),
            alert_mgr: Some(&mut alert_mgr),
            gm: &mut gm,
        };

        // Gold, an avatar, a price of the lobby shop, a pass box, a mall voucher
        // and an exchange voucher, typed in the panel or in chat. None is a depot
        // item.
        for command in [
            "additem 1",
            "/gm additem 900000000",
            "additem 70035 5",
            "gm additem 31101",
            "additem 82000",
            "/gm additem 70066 3",
        ] {
            let answer = execute_gm_command(command, &mut ctx);
            assert!(answer.contains("cannot go into the battle bag"), "{command}: {answer}");
            assert!(!answer.contains("Granted"), "{command}: {answer}");
        }
        assert!(ctx.gm.pending_world_cmds.is_empty());
        assert!(ctx.profile.lobby_store_items.is_empty());
        assert!(ctx.reward_mgr.as_ref().unwrap().active.is_none());
        let alerts = ctx.alert_mgr.as_ref().unwrap();
        assert!(alerts.active_text().is_some() || alerts.queued_len() > 0);

        // A range keeps what may be granted: the wipe medal 4 and the defibrillator
        // 8 to the bag, the horn 5 and the card 7 to the depot, the rest refused.
        let answer = execute_gm_command("additemregion 1 10", &mut ctx);
        assert!(answer.contains("account items cannot go into the battle bag"), "{answer}");
        assert_eq!(
            ctx.gm.pending_world_cmds,
            [4, 8].map(|item_id| GmWorldCmd::GrantBagItem { item_id, num: 1 })
        );
        assert!(ctx.profile.lobby_store_items.iter().all(|item| [5, 7].contains(&item.item_id)));

        // Every account item that the depot does not take, at once.
        ctx.gm.pending_world_cmds.clear();
        let account = crate::crafting::account_item_ids(&configs);
        let mut grants: Vec<_> = configs
            .item_cfgs
            .iter()
            .filter(|item| {
                account.contains(&item.id)
                    && !crate::store_mgr::StoreMgr::is_depot_item(item.id, &configs)
            })
            .map(|item| RewardItemGrant {
                drop_type: 3,
                item_id: item.id,
                count: 1,
                is_binding: false,
                name: String::new(),
                icon_path: None,
                quality: 1,
            })
            .collect();
        let count = grants.len();
        assert!(count > 1000);
        let mut refused = Vec::new();
        grant_items(&mut ctx, &mut grants, &mut refused);
        assert!(grants.is_empty());
        assert_eq!(refused.len(), count);
        assert!(ctx.gm.pending_world_cmds.is_empty());
    }

    #[test]
    fn gm_panel_defaults_closed_and_executes_commands() {
        let gm_default = GmPanelState::default();
        assert!(!gm_default.open, "GMPanel must be closed by default");

        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let mut profile = PlayerProfileSave::default();
        let start_gold = profile.gold;
        let mut reward_mgr = RewardShowMgr::default();
        let mut alert_mgr = AlertMgr::default();
        let mut gm = GmPanelState::default();

        let mut ctx = GmCmdCtx {
            configs: &configs,
            l10n: &l10n,
            profile: &mut profile,
            reward_mgr: Some(&mut reward_mgr),
            alert_mgr: Some(&mut alert_mgr),
            gm: &mut gm,
        };

        let out_draw = execute_gm_command("drawall", &mut ctx);
        assert!(out_draw.contains("Gold"));
        assert_eq!(ctx.profile.gold, start_gold + 10_000);
        assert!(ctx.reward_mgr.as_ref().unwrap().active.is_some());

        let out_item = execute_gm_command("additem 52001 2", &mut ctx);
        assert!(out_item.contains("52001"));
        assert!(!ctx.profile.lobby_store_items.iter().any(|item| item.item_id == 52001));
        assert!(ctx.gm.pending_world_cmds.contains(&GmWorldCmd::GrantBagItem { item_id: 52001, num: 2 }));
        execute_gm_command("additem 57557 1", &mut ctx);
        assert!(ctx.profile.lobby_store_items.iter().any(|item| item.item_id == 57557 && item.count == 1));
        assert!(!ctx.gm.pending_world_cmds.contains(&GmWorldCmd::GrantBagItem { item_id: 57557, num: 1 }));

        let out_god = execute_gm_command("god", &mut ctx);
        assert!(out_god.contains("true"));
        assert!(ctx.gm.god_mode);

        let _ = execute_gm_command("spawnvehicle tank", &mut ctx);
        assert!(ctx
            .gm
            .pending_world_cmds
            .contains(&GmWorldCmd::SpawnVehicle(VehicleKind::CustomShopTank)));

        let out_alert = execute_gm_command("alert Hello GM", &mut ctx);
        assert!(out_alert.contains("Hello GM"));
    }
}
