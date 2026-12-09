//! Bevy 0.20.1 Pure-Bevy Rebuild Entry Point (`Boot -> PreloadConfigs -> LauncherSplash ->
//! LoginLobby -> MainLobby -> WarChoice -> LoadingScene -> InGame`, plus `--run-gs`/`--run-bs`).

mod actor_rig;
mod audio_mgr;
mod auth;
mod bag_mgr;
mod battle;
mod battle_sc_mgr;
mod boss_vehicles;
mod builder_manager;
mod chat_mgr;
mod config;
mod crafting;
mod effect_mgr;
mod game_shaders;
mod hero_skin;
mod ingame;
mod large_scene;
mod lobby;
mod monster_controller;
mod net;
mod player_controller;
mod res_mgr;
mod role_mgr;
mod states;
mod store_mgr;
mod survival;
mod terrain_material;
mod third_person_camera;
mod ui;
mod vehicle_monitor;
mod war_choice;
mod weapons;
mod world_physics;

use std::path::PathBuf;

use bevy::app::AppExit;
use bevy::ecs::system::SystemParam;
use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;
use bevy::render::view::window::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::tasks::{IoTaskPool, TaskPoolBuilder};

use crate::config::{
    AssetManifest, GameConfigPlugin, GameConfigs, LocalizationDb, PlayerSessionPrefs,
    load_manifest_from_disk, resolve_assets_root,
};
use crate::ingame::InGamePlugin;
use crate::lobby::LobbyPlugin;
use crate::net::BevyNetPlugin;
use crate::net::transport::{NetClientState, run_headless_bs, run_headless_server};
use crate::res_mgr::ResMgrPlugin;
use crate::states::{AppState, AppStatePlugin};
use crate::ui::GameUiPlugin;

#[derive(Resource)]
pub(crate) struct SmokeCaptureConfig {
    out_dir: PathBuf,
    capture_all_tabs: bool,
    captured_splash: bool,
    captured_login: bool,
    captured_server_modal: bool,
    captured_account_modal: bool,
    captured_lobby: bool,
    started_footer_expand: bool,
    captured_footer_expanded: bool,
    started_footer_collapse: bool,
    captured_establish: bool,
    captured_establish_remodel: bool,
    captured_armory: bool,
    captured_settings: bool,
    captured_settings_display: bool,
    captured_settings_gather: bool,
    captured_settings_language: bool,
    smoke_lobby_panel_idx: usize,
    smoke_lobby_panel_opened: bool,
    started_alert_box_smoke: bool,
    captured_alert_box_smoke: bool,
    started_alert_two_smoke: bool,
    captured_alert_two_smoke: bool,
    started_message_box_smoke: bool,
    captured_message_box_smoke: bool,
    started_reward_smoke: bool,
    captured_reward_smoke: bool,
    started_gm_smoke: bool,
    captured_gm_smoke: bool,
    captured_war_choice: bool,
    started_war_choice_confirm: bool,
    captured_war_choice_confirm: bool,
    started_ingame_connect: bool,
    captured_loading: bool,
    seeded_ingame_sample: bool,
    captured_ingame: bool,
    started_heli_closeup: bool,
    captured_heli_closeup: bool,
    started_tank_closeup: bool,
    captured_tank_closeup: bool,
    started_boat_closeup: bool,
    captured_boat_closeup: bool,
    started_combat_peers: bool,
    captured_combat_peers: bool,
    started_ads_aiming: bool,
    captured_ads_aiming: bool,
    started_scope_4x: bool,
    captured_scope_4x: bool,
    started_vfx_shaders: bool,
    captured_vfx_shaders: bool,
    started_easy_build: bool,
    captured_easy_build: bool,
    started_battle_map: bool,
    captured_battle_map: bool,
    started_crafting: bool,
    captured_crafting: bool,
    captured_crafting_completed: bool,
    started_crafting_locked: bool,
    captured_crafting_locked: bool,
    started_bag_panel: bool,
    captured_bag_panel: bool,
    started_bag_equip: bool,
    captured_bag_equip: bool,
    initial_bandages: i32,
    render_ready_frames: u32,
    wait_frames: u32,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(pos) = args.iter().position(|a| a == "--run-gs") {
        let bind_addr = args
            .get(pos + 1)
            .filter(|s| !s.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("0.0.0.0:9211");
        let bundle = crate::config::load_small_configs_from_dir(&resolve_assets_root().join("config"));
        let mut cfgs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut cfgs, None, bundle);
        if let Err(err) = crate::net::gs::run_headless_gs(bind_addr, &cfgs) {
            eprintln!("[GS] Failed to start GlobalServer on {bind_addr}: {err}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--run-bs") {
        let bind_addr = args
            .get(pos + 1)
            .filter(|s| !s.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("0.0.0.0:7777");
        let mode_id = args
            .iter()
            .position(|a| a == "--mode")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(1);
        let bundle = crate::config::load_small_configs_from_dir(&resolve_assets_root().join("config"));
        let mut cfgs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut cfgs, None, bundle);
        run_headless_bs(bind_addr, mode_id, &cfgs);
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--headless-server") {
        let bind_addr = args
            .get(pos + 1)
            .filter(|s| !s.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("0.0.0.0:9211");
        run_headless_server(bind_addr);
        return;
    }

    if args.iter().any(|a| a == "--probe-audio") {
        // Run Bevy's AudioPlugin initialization in an isolated child process so
        // an unreachable or wedged host audio daemon cannot block or poison the
        // main game process.
        let mut probe = App::new();
        probe.add_plugins((
            bevy::app::TaskPoolPlugin::default(),
            AssetPlugin::default(),
            bevy::audio::AudioPlugin::default(),
        ));
        return;
    }
    let smoke_dir = args
        .iter()
        .position(|a| a == "--capture-smoke")
        .and_then(|pos| args.get(pos + 1))
        .map(PathBuf::from);
    let disable_audio = args.iter().any(|a| a == "--no-audio")
        || std::env::var("BEVY_NO_AUDIO").is_ok_and(|v| v == "1");

    run_client(smoke_dir, disable_audio);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AlsaPlaybackCandidate {
    card: u32,
    device: u32,
    priority: u8,
    description: String,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn discover_free_alsa_playback_devices_from_str(
    pcm_proc: &str,
    busy_checker: impl Fn(u32, u32) -> bool,
) -> Vec<AlsaPlaybackCandidate> {
    let mut out = Vec::new();
    for line in pcm_proc.lines() {
        let low = line.to_ascii_lowercase();
        if !low.contains("playback") {
            continue;
        }
        let Some((id_part, desc_part)) = line.split_once(':') else {
            continue;
        };
        let mut nums = id_part.trim().split('-');
        let (Some(card_s), Some(dev_s)) = (nums.next(), nums.next()) else {
            continue;
        };
        let (Ok(card), Ok(device)) = (card_s.parse::<u32>(), dev_s.parse::<u32>()) else {
            continue;
        };
        if busy_checker(card, device) {
            continue;
        }
        let priority = if low.contains("analog") {
            0
        } else if !low.contains("hdmi")
            && !low.contains("displayport")
            && !low.contains("deep buffer")
        {
            1
        } else if low.contains("hdmi") || low.contains("displayport") {
            2
        } else {
            3
        };
        out.push(AlsaPlaybackCandidate {
            card,
            device,
            priority,
            description: desc_part.trim().to_string(),
        });
    }
    out.sort_by_key(|c| (c.priority, c.card, c.device));
    out
}

#[cfg(target_os = "linux")]
fn discover_free_alsa_playback_devices() -> Vec<AlsaPlaybackCandidate> {
    let Ok(pcm_proc) = std::fs::read_to_string("/proc/asound/pcm") else {
        return Vec::new();
    };
    discover_free_alsa_playback_devices_from_str(&pcm_proc, |card, dev| {
        let status_path = format!("/proc/asound/card{card}/pcm{dev}p/sub0/status");
        std::fs::read_to_string(status_path)
            .map(|s| s.contains("state: RUNNING") || s.contains("state: PREPARED"))
            .unwrap_or(false)
    })
}

fn probe_audio_child(
    alsa_config_path: Option<&std::path::Path>,
    timeout: std::time::Duration,
) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--probe-audio")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if let Some(conf) = alsa_config_path {
        cmd.env("ALSA_CONFIG_PATH", conf);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn probe_audio_output_ready(timeout: std::time::Duration) -> bool {
    if probe_audio_child(None, timeout) {
        return true;
    }

    #[cfg(target_os = "linux")]
    {
        let candidates = discover_free_alsa_playback_devices();
        for cand in candidates.into_iter().take(2) {
            for use_dmix in [true, false] {
                let conf_path = std::env::temp_dir().join(format!(
                    "bevy_zero_game_alsa_{}_{}_{}_{}.conf",
                    std::process::id(),
                    cand.card,
                    cand.device,
                    if use_dmix { "dmix" } else { "plug" }
                ));
                let conf_body = if use_dmix {
                    format!(
                        "</usr/share/alsa/alsa.conf>\npcm.dmixer {{\n    type dmix\n    ipc_key {}\n    slave {{\n        pcm \"hw:{},{}\"\n        period_time 0\n        period_size 2048\n        buffer_size 16384\n        rate 48000\n    }}\n}}\npcm.!default {{\n    type plug\n    slave.pcm \"dmixer\"\n}}\nctl.!default {{\n    type hw\n    card {}\n}}\n",
                        47120 + cand.card * 16 + cand.device,
                        cand.card,
                        cand.device,
                        cand.card
                    )
                } else {
                    format!(
                        "</usr/share/alsa/alsa.conf>\npcm.!default {{\n    type plug\n    slave.pcm \"plughw:{},{}\"\n}}\nctl.!default {{\n    type hw\n    card {}\n}}\n",
                        cand.card, cand.device, cand.card
                    )
                };
                if std::fs::write(&conf_path, conf_body).is_err() {
                    continue;
                }
                if probe_audio_child(Some(&conf_path), std::time::Duration::from_millis(900)) {
                    eprintln!(
                        "[audio] Default audio timed out; routed ALSA output to free playback device hw:{},{} ({}, dmix={use_dmix})",
                        cand.card, cand.device, cand.description
                    );
                    // SAFETY: `probe_audio_output_ready` runs synchronously in `run_client` before `App::new()` spawns worker threads.
                    unsafe {
                        std::env::set_var("ALSA_CONFIG_PATH", &conf_path);
                    }
                    return true;
                }
                let _ = std::fs::remove_file(&conf_path);
            }
        }
        eprintln!(
            "[audio] WARNING: Audio output probe timed out on default and fallback ALSA devices (check host PipeWire/wireplumber daemon). Running silently with AudioPlugin disabled."
        );
    }

    false
}

fn run_client(smoke_dir: Option<PathBuf>, disable_audio: bool) {
    // Native terrain glTF material deserialization exceeds Rust's default 2 MiB worker
    // stack. Initialize the asset I/O pool before DefaultPlugins, keeping Bevy's usual
    // quarter-core allocation (one to four workers) and a bounded 8 MiB stack per worker.
    IoTaskPool::get_or_init(|| {
        TaskPoolBuilder::new()
            .num_threads((bevy::tasks::available_parallelism().saturating_add(2) / 4).clamp(1, 4))
            .stack_size(8 * 1024 * 1024)
            .thread_name("IO Task Pool".to_owned())
            .build()
    });
    let assets_root = resolve_assets_root();
    let manifest = load_manifest_from_disk(&assets_root).unwrap_or_else(|e| {
        warn!(
            "Failed to read manifest.json in `{}`: {e}",
            assets_root.display()
        );
        AssetManifest::default()
    });

    let audio_ready = !disable_audio
        && probe_audio_output_ready(std::time::Duration::from_millis(1500));

    let mut app = App::new();
    let default_plugins = DefaultPlugins
        .set(bevy::log::LogPlugin {
            filter: "info,wgpu=error,naga=warn,sctk_adwaita=error,calloop=error".to_owned(),
            ..default()
        })
        .set(AssetPlugin {
            file_path: assets_root.to_string_lossy().into_owned(),
            ..default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: format!("{} — Pure Bevy 0.20 (100P Net)", manifest.project_name),
                mode: if smoke_dir.is_some() {
                    bevy::window::WindowMode::Windowed
                } else {
                    bevy::window::WindowMode::BorderlessFullscreen(
                        bevy::window::MonitorSelection::Current,
                    )
                },
                resolution: (1920, 1080).into(),
                ..default()
            }),
            ..default()
        });
    if audio_ready {
        app.add_plugins(default_plugins);
    } else {
        eprintln!(
            "[audio] Audio device probe timed out (>1.5s) or --no-audio set; launching without hardware audio (restart pipewire/wireplumber for sound)."
        );
        app.add_plugins(default_plugins.disable::<bevy::audio::AudioPlugin>())
            .init_asset::<bevy::audio::AudioSource>()
            .init_asset_loader::<bevy::audio::AudioLoader>();
    }
    app
    .insert_resource(manifest)
    .insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.88, 0.92, 1.0),
        brightness: 550.0,
        ..default()
    })
    .add_plugins((
        AppStatePlugin,
        GameConfigPlugin,
        ResMgrPlugin,
        war_choice::WarChoicePlugin,
        battle::BattlePlugin,
        BevyNetPlugin,
        GameUiPlugin,
        LobbyPlugin,
        InGamePlugin,
        boss_vehicles::BossVehiclesPlugin,
    ))
    .add_plugins((
        player_controller::PlayerControllerPlugin,
        role_mgr::RoleMgrPlugin,
        store_mgr::StoreMgrPlugin,
        chat_mgr::ChatMgrPlugin,
        weapons::WeaponsPlugin,
        effect_mgr::EffectMgrPlugin,
        audio_mgr::AudioMgrPlugin,
        bag_mgr::BagMgrPlugin,
        battle_sc_mgr::BattleScMgrPlugin,
        large_scene::LargeScenePlugin,
        builder_manager::BuilderManagerPlugin,
        terrain_material::TerrainMaterialPlugin,
        game_shaders::GameShadersPlugin,
        vehicle_monitor::VehicleMonitorPlugin,
    ));

    if !audio_ready {
        app.insert_resource(audio_mgr::AudioManager::scan_assets_audio().with_output_enabled(false));
    }

    if let Some(dir) = smoke_dir {
        let _ = std::fs::create_dir_all(&dir);
        app.insert_resource(crate::ui::launcher::SplashCaptureHold(true))
            .insert_resource(crate::ui::loading_panel::BattleLoadingCaptureHold(
                std::env::var("SMOKE_ALL").is_ok_and(|v| v == "1"),
            ))
            .insert_resource(SmokeCaptureConfig {
                out_dir: dir,
                capture_all_tabs: std::env::var("SMOKE_ALL").is_ok_and(|v| v == "1"),
                captured_splash: false,
                captured_login: false,
                captured_server_modal: false,
                captured_account_modal: false,
                captured_lobby: false,
                started_footer_expand: false,
                captured_footer_expanded: false,
                started_footer_collapse: false,
                captured_establish: false,
                captured_establish_remodel: false,
                captured_armory: false,
                captured_settings: false,
                captured_settings_display: false,
                captured_settings_gather: false,
                captured_settings_language: false,
                smoke_lobby_panel_idx: 0,
                smoke_lobby_panel_opened: false,
                started_alert_box_smoke: false,
                captured_alert_box_smoke: false,
                started_alert_two_smoke: false,
                captured_alert_two_smoke: false,
                started_message_box_smoke: false,
                captured_message_box_smoke: false,
                started_reward_smoke: false,
                captured_reward_smoke: false,
                started_gm_smoke: false,
                captured_gm_smoke: false,
                captured_war_choice: false,
                started_war_choice_confirm: false,
                captured_war_choice_confirm: false,
                started_ingame_connect: false,
                captured_loading: false,
                seeded_ingame_sample: false,
                captured_ingame: false,
                started_heli_closeup: false,
                captured_heli_closeup: false,
                started_tank_closeup: false,
                captured_tank_closeup: false,
                started_boat_closeup: false,
                captured_boat_closeup: false,
                started_combat_peers: false,
                captured_combat_peers: false,
                started_ads_aiming: false,
                captured_ads_aiming: false,
                started_scope_4x: false,
                captured_scope_4x: false,
                started_vfx_shaders: false,
                captured_vfx_shaders: false,
                started_easy_build: false,
                captured_easy_build: false,
                started_crafting: false,
                started_battle_map: false,
                captured_battle_map: false,
                captured_crafting: false,
                captured_crafting_completed: false,
                started_crafting_locked: false,
                captured_crafting_locked: false,
                started_bag_panel: false,
                captured_bag_panel: false,
                started_bag_equip: false,
                captured_bag_equip: false,
                initial_bandages: 0,
                render_ready_frames: 0,
                wait_frames: 0,
            })
            .add_systems(Update, smoke_capture_driver);
    }

    app.run();
}

#[derive(SystemParam)]
struct SmokeDriverCtx<'w> {
    configs: Res<'w, GameConfigs>,
    prefs: ResMut<'w, PlayerSessionPrefs>,
    l10n: Res<'w, LocalizationDb>,
    profile: Res<'w, crate::config::PlayerProfileSave>,
    client_gs: ResMut<'w, crate::net::gs::Client2Gs>,
    client: ResMut<'w, NetClientState>,
    survival: ResMut<'w, crate::survival::SurvivalSessionState>,
    terrain_opt: Option<Res<'w, crate::world_physics::TerrainColliderGrid>>,
    large_scene_opt: Option<Res<'w, crate::large_scene::LargeSceneManager>>,
    native_terrain: Res<'w, crate::terrain_material::NativeTerrainReadiness>,
    login_ui: Option<ResMut<'w, crate::ui::login::LoginUiState>>,
    lobby_ui: Option<ResMut<'w, crate::ui::main_lobby::MainLobbyUiState>>,
    battle_map: Option<ResMut<'w, crate::ui::battle_map::BattleMapState>>,
    server_opt: Option<ResMut<'w, crate::net::transport::NetServerHandle>>,
    gun_opt: Option<Res<'w, crate::weapons::ActiveGunController>>,
    bullet_mgr_opt: Option<ResMut<'w, crate::weapons::BulletMgr>>,
    fx_opt: Option<ResMut<'w, crate::effect_mgr::EffectMgr>>,
    shared_opt: Option<Res<'w, crate::ingame::ArenaSharedAssets>>,
    alert_mgr: Option<ResMut<'w, crate::ui::alert_box::AlertMgr>>,
    alert_two: Option<ResMut<'w, crate::ui::alert_box::AlertBoxTwoMgr>>,
    msg_box: Option<ResMut<'w, crate::ui::alert_box::MessageBoxState>>,
    store_mgr: Option<ResMut<'w, crate::store_mgr::StoreMgr>>,
    reward_mgr: Option<ResMut<'w, crate::ui::reward_panel::RewardShowMgr>>,
    gm_panel: Option<ResMut<'w, crate::ui::gm_panel::GmPanelState>>,
}

const SMOKE_LOBBY_PANELS: &[(&str, &str)] = &[
    ("Achievement", "03i_achievement_panel.png"),
    ("Mail", "03j_mail_panel.png"),
    ("Shop", "03k_shop_panel.png"),
    ("Talent", "03l_talent_panel.png"),
    ("TalentOperate", "03l2_talent_operate.png"),
    ("TalentSkill", "03l3_talent_skill.png"),
    ("Help", "03l4_help_panel.png"),
    ("Blueprints", "03m_blueprint_panel.png"),
    ("Friends", "03n_friends_panel.png"),
    ("UnionJoin", "03o_legions_panel.png"),
    ("Leaderboard", "03p_leaderboard_panel.png"),
    ("Chat", "03q_chat_panel.png"),
    ("Activity", "03r_activity_panel.png"),
    ("RoleInfo", "03s_role_info_panel.png"),
    ("Store", "03t_store_panel.png"),
    ("StoreArmor", "03t2_store_armor.png"),
    ("StoreVehicles", "03t3_store_vehicles.png"),
    ("StoreVehiclesHeli", "03t4_store_vehicles_heli.png"),
];

#[allow(clippy::too_many_arguments)]
fn smoke_capture_driver(
    mut commands: Commands,
    state: Res<State<AppState>>,
    mut next_state: ResMut<NextState<AppState>>,
    asset_server: Res<AssetServer>,
    imgs: Query<&ImageNode>,
    scenes: Query<(&WorldAssetRoot, Option<&Name>)>,
    buttons: Query<(Entity, &crate::ui::panel_loader::UiPanelInteractiveLabel)>,
    mut cam_q: Query<&mut crate::ingame::ArenaFollowCamera>,
    named_tf_q: Query<(&Name, &Transform), Without<crate::ingame::ArenaFollowCamera>>,
    mut pc_q: Query<
        &mut crate::player_controller::PlayerController,
        With<crate::ingame::LocalArenaAvatar>,
    >,
    mut bag: ResMut<crate::bag_mgr::BagMgr>,
    mut clicks: MessageWriter<crate::ui::panel_loader::BoundUiClick>,
    mut cfg: ResMut<SmokeCaptureConfig>,
    mut splash_hold: Option<ResMut<crate::ui::launcher::SplashCaptureHold>>,
    mut ctx: SmokeDriverCtx,
    mut exit: MessageWriter<AppExit>,
) {
    if state.is_changed() {
        info!("Smoke capture entered state {:?}", state.get());
        cfg.wait_frames = 0;
        cfg.render_ready_frames = 0;
        return;
    }
    let all_loaded = !imgs.is_empty()
        && imgs.iter().all(|n| {
            n.image.path().is_none() || asset_server.is_loaded_with_dependencies(n.image.id())
        });
    let all_scenes_loaded = scenes
        .iter()
        .all(|(s, _)| asset_server.is_loaded_with_dependencies(s.0.id()));
    cfg.wait_frames += 1;
    let expected_terrain = scenes
        .iter()
        .filter(|(_, name)| name.is_some_and(|name| name.as_str().starts_with("TerrainChunk_")))
        .count();
    let all_chunks_mounted = ctx.large_scene_opt.as_deref().is_none_or(|ls| {
        ctx.terrain_opt
            .as_deref()
            .is_none_or(|t| ls.active_scenes.len() >= t.chunk_bounds.len())
    });
    if *state.get() == AppState::InGame
        && all_chunks_mounted
        && all_scenes_loaded
        && expected_terrain > 0
        && ctx.native_terrain.resolved_count > 0
        && ctx.native_terrain.pending_count == 0
    {
        cfg.render_ready_frames += 1;
    } else {
        cfg.render_ready_frames = 0;
    }
    if cfg.wait_frames.is_multiple_of(180) {
        info!(
            "Smoke wait state={:?} frames={} all_loaded={} all_scenes={} native_terrain={}/{} pending_terrain={} render_ready_frames={}",
            state.get(),
            cfg.wait_frames,
            all_loaded,
            all_scenes_loaded,
            ctx.native_terrain.resolved_count,
            expected_terrain,
            ctx.native_terrain.pending_count,
            cfg.render_ready_frames
        );
    }
    match state.get() {
        AppState::LauncherSplash if !cfg.captured_splash && all_loaded && cfg.wait_frames >= 80 => {
            cfg.captured_splash = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("01_splash.png")));
        }
        AppState::LauncherSplash if cfg.captured_splash && cfg.wait_frames >= 16 => {
            if let Some(ref mut hold) = splash_hold {
                hold.0 = false;
            }
        }
        AppState::LoginLobby if !cfg.captured_login && all_loaded && cfg.wait_frames >= 48 => {
            cfg.captured_login = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("02_login.png")));
        }
        AppState::LoginLobby
            if cfg.capture_all_tabs
                && cfg.captured_login
                && !cfg.captured_server_modal
                && !ctx.prefs.server_modal_open
                && cfg.wait_frames >= 16 =>
        {
            ctx.prefs.server_modal_open = true;
            if let Some(ref mut lu) = ctx.login_ui {
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::LoginLobby
            if cfg.capture_all_tabs
                && !cfg.captured_server_modal
                && ctx.prefs.server_modal_open
                && all_loaded
                && cfg.wait_frames >= 28 =>
        {
            cfg.captured_server_modal = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("02b_server_modal.png")));
        }
        AppState::LoginLobby
            if cfg.capture_all_tabs
                && cfg.captured_server_modal
                && !cfg.captured_account_modal
                && !ctx.prefs.account_modal_open
                && cfg.wait_frames >= 16 =>
        {
            ctx.prefs.server_modal_open = false;
            ctx.prefs.account_modal_open = true;
            if let Some(ref mut lu) = ctx.login_ui {
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::LoginLobby
            if cfg.capture_all_tabs
                && !cfg.captured_account_modal
                && ctx.prefs.account_modal_open
                && all_loaded
                && cfg.wait_frames >= 28 =>
        {
            cfg.captured_account_modal = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("02c_account_modal.png")));
        }
        AppState::LoginLobby
            if cfg.captured_login
                && (!cfg.capture_all_tabs || cfg.captured_account_modal)
                && cfg.wait_frames >= 16 =>
        {
            ctx.prefs.server_modal_open = false;
            ctx.prefs.account_modal_open = false;
            next_state.set_if_different(AppState::MainLobby);
        }
        AppState::MainLobby
            if !cfg.captured_lobby && all_loaded && all_scenes_loaded && cfg.wait_frames >= 120 =>
        {
            cfg.captured_lobby = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03_main_lobby.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_lobby
                && !cfg.started_footer_expand
                && cfg.wait_frames >= 16 =>
        {
            if let Some((entity, _)) = buttons.iter().find(|(_, label)| label.0 == "btn_show") {
                clicks.write(crate::ui::panel_loader::BoundUiClick {
                    panel_name: "MainPanel".into(),
                    node_name: "btn_show".into(),
                    entity,
                });
                cfg.started_footer_expand = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.started_footer_expand
                && !cfg.captured_footer_expanded
                && all_loaded
                && cfg.wait_frames >= 30 =>
        {
            cfg.captured_footer_expanded = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(
                    cfg.out_dir.join("03a_main_lobby_expanded.png"),
                ));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_footer_expanded
                && !cfg.started_footer_collapse
                && cfg.wait_frames >= 16 =>
        {
            if let Some((entity, _)) = buttons.iter().find(|(_, label)| label.0 == "btn_hide") {
                clicks.write(crate::ui::panel_loader::BoundUiClick {
                    panel_name: "MainPanel".into(),
                    node_name: "btn_hide".into(),
                    entity,
                });
                cfg.started_footer_collapse = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_lobby
                && cfg.started_footer_collapse
                && !cfg.captured_establish
                && cfg.wait_frames >= 18
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab != crate::ui::main_lobby::LobbyTab::Establish
                }) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.active_tab = crate::ui::main_lobby::LobbyTab::Establish;
                lu.force_create = true;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && !cfg.captured_establish
                && all_loaded
                && cfg.wait_frames >= 42
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Establish
                }) =>
        {
            cfg.captured_establish = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03b_establish.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_establish
                && !cfg.captured_establish_remodel
                && cfg.wait_frames >= 18
                && ctx.lobby_ui.as_deref().is_some_and(|u| u.force_create) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.force_create = false;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_establish
                && !cfg.captured_establish_remodel
                && all_loaded
                && cfg.wait_frames >= 42
                && ctx.lobby_ui.as_deref().is_some_and(|u| !u.force_create) =>
        {
            cfg.captured_establish_remodel = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03e_establish_remodel.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_establish_remodel
                && !cfg.captured_armory
                && cfg.wait_frames >= 18
                && ctx
                    .lobby_ui
                    .as_deref()
                    .is_some_and(|u| u.active_tab != crate::ui::main_lobby::LobbyTab::Armory) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.active_tab = crate::ui::main_lobby::LobbyTab::Armory;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && !cfg.captured_armory
                && all_loaded
                && cfg.wait_frames >= 36
                && ctx
                    .lobby_ui
                    .as_deref()
                    .is_some_and(|u| u.active_tab == crate::ui::main_lobby::LobbyTab::Armory) =>
        {
            cfg.captured_armory = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03c_armory.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_armory
                && !cfg.captured_settings
                && cfg.wait_frames >= 18
                && ctx
                    .lobby_ui
                    .as_deref()
                    .is_some_and(|u| u.active_tab != crate::ui::main_lobby::LobbyTab::Settings) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.active_tab = crate::ui::main_lobby::LobbyTab::Settings;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && !cfg.captured_settings
                && all_loaded
                && cfg.wait_frames >= 36
                && ctx
                    .lobby_ui
                    .as_deref()
                    .is_some_and(|u| u.active_tab == crate::ui::main_lobby::LobbyTab::Settings) =>
        {
            cfg.captured_settings = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03d_settings.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings
                && !cfg.captured_settings_display
                && cfg.wait_frames >= 16
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && u.settings_subtab != 6
                }) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.settings_subtab = 6;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings
                && !cfg.captured_settings_display
                && all_loaded
                && cfg.wait_frames >= 18
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && u.settings_subtab == 6
                }) =>
        {
            cfg.captured_settings_display = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03f_settings_display.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings_display
                && !cfg.captured_settings_gather
                && cfg.wait_frames >= 16
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && u.settings_subtab != 5
                }) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.settings_subtab = 5;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings_display
                && !cfg.captured_settings_gather
                && all_loaded
                && cfg.wait_frames >= 18
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && u.settings_subtab == 5
                }) =>
        {
            cfg.captured_settings_gather = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03f2_settings_gather.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings_gather
                && !cfg.captured_settings_language
                && cfg.wait_frames >= 16
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && !u.language_modal_open
                }) =>
        {
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.settings_subtab = 1;
                lu.language_modal_open = true;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings_gather
                && !cfg.captured_settings_language
                && all_loaded
                && cfg.wait_frames >= 28
                && ctx.lobby_ui.as_deref().is_some_and(|u| {
                    u.active_tab == crate::ui::main_lobby::LobbyTab::Settings
                        && u.language_modal_open
                }) =>
        {
            cfg.captured_settings_language = true;
            cfg.wait_frames = 0;
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.language_modal_open = false;
            }
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03g_settings_language.png")));
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_settings_language
                && cfg.smoke_lobby_panel_idx < SMOKE_LOBBY_PANELS.len() =>
        {
            let (panel_name, file_name) = SMOKE_LOBBY_PANELS[cfg.smoke_lobby_panel_idx];
            if !cfg.smoke_lobby_panel_opened && cfg.wait_frames >= 12 {
                if let Some(ref mut sm) = ctx.store_mgr {
                    sm.store_category = match panel_name {
                        "StoreArmor" => crate::store_mgr::StoreCategory::Armor,
                        "StoreVehicles" | "StoreVehiclesHeli" => {
                            crate::store_mgr::StoreCategory::Vehicles
                        }
                        _ => crate::store_mgr::StoreCategory::Goods,
                    };
                    sm.store_sub_tab = if panel_name == "StoreVehiclesHeli" { 4 } else { 0 };
                    sm.selected_instance_id = None;
                }
                if let Some(ref mut lu) = ctx.lobby_ui {
                    lu.open_smoke_native_panel(panel_name);
                }
                cfg.smoke_lobby_panel_opened = true;
                cfg.wait_frames = 0;
            } else if cfg.smoke_lobby_panel_opened
                && all_loaded
                && cfg.wait_frames >= 28
                && ctx
                    .lobby_ui
                    .as_deref()
                    .is_some_and(|u| u.is_native_panel_active(panel_name))
            {
                cfg.smoke_lobby_panel_idx += 1;
                cfg.smoke_lobby_panel_opened = false;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join(file_name)));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.smoke_lobby_panel_idx >= SMOKE_LOBBY_PANELS.len()
                && !cfg.captured_alert_box_smoke =>
        {
            if !cfg.started_alert_box_smoke && cfg.wait_frames >= 12 {
                if let Some(ref mut lu) = ctx.lobby_ui {
                    lu.active_tab = crate::ui::main_lobby::LobbyTab::Overview;
                    lu.dirty = true;
                }
                if let Some(ref mut am) = ctx.alert_mgr {
                    am.show("Equipped Tactical Armor Skin #149999!");
                }
                cfg.started_alert_box_smoke = true;
                cfg.wait_frames = 0;
            } else if cfg.started_alert_box_smoke && all_loaded && cfg.wait_frames >= 28 {
                cfg.captured_alert_box_smoke = true;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join("03u_alert_box.png")));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_alert_box_smoke
                && !cfg.captured_alert_two_smoke =>
        {
            if !cfg.started_alert_two_smoke && cfg.wait_frames >= 10 {
                if let Some(ref mut am) = ctx.alert_mgr {
                    am.clear();
                }
                if let Some(ref mut a2) = ctx.alert_two {
                    a2.show_reminder(&ctx.configs, &ctx.l10n, 3, &[]);
                }
                cfg.started_alert_two_smoke = true;
                cfg.wait_frames = 0;
            } else if cfg.started_alert_two_smoke && all_loaded && cfg.wait_frames >= 28 {
                cfg.captured_alert_two_smoke = true;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join("03v_alert_box_two.png")));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_alert_two_smoke
                && !cfg.captured_message_box_smoke =>
        {
            if !cfg.started_message_box_smoke && cfg.wait_frames >= 10 {
                if let Some(ref mut a2) = ctx.alert_two {
                    a2.clear();
                }
                if let Some(ref mut mb) = ctx.msg_box {
                    mb.show_yes_no("Notice", "Return to Main Lobby?", "smoke_demo");
                }
                cfg.started_message_box_smoke = true;
                cfg.wait_frames = 0;
            } else if cfg.started_message_box_smoke && all_loaded && cfg.wait_frames >= 28 {
                cfg.captured_message_box_smoke = true;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join("03w_message_box.png")));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_message_box_smoke
                && !cfg.captured_reward_smoke =>
        {
            if !cfg.started_reward_smoke && cfg.wait_frames >= 10 {
                if let Some(ref mut mb) = ctx.msg_box {
                    mb.close();
                }
                if let Some(ref mut rm) = ctx.reward_mgr {
                    let mut grants = crate::ui::reward_panel::resolve_drop_id_rewards(
                        &ctx.configs,
                        &ctx.l10n,
                        20010,
                    );
                    if grants.is_empty() {
                        grants = crate::ui::reward_panel::resolve_drop_id_rewards(
                            &ctx.configs,
                            &ctx.l10n,
                            3413,
                        );
                    }
                    rm.show_rewards("7-Day Sign-In: Day 1", grants);
                }
                cfg.started_reward_smoke = true;
                cfg.wait_frames = 0;
            } else if cfg.started_reward_smoke && all_loaded && cfg.wait_frames >= 28 {
                cfg.captured_reward_smoke = true;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join("03x_reward_panel.png")));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_reward_smoke
                && !cfg.captured_gm_smoke =>
        {
            if !cfg.started_gm_smoke && cfg.wait_frames >= 10 {
                if let Some(ref mut rm) = ctx.reward_mgr {
                    rm.dismiss_current();
                }
                if let Some(ref mut gm) = ctx.gm_panel {
                    gm.open = true;
                    gm.push_log("GM Console ready (`F9` or `/gm` in ChatPanel).");
                }
                cfg.started_gm_smoke = true;
                cfg.wait_frames = 0;
            } else if cfg.started_gm_smoke && all_loaded && cfg.wait_frames >= 24 {
                cfg.captured_gm_smoke = true;
                cfg.wait_frames = 0;
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(cfg.out_dir.join("03y_gm_panel.png")));
            }
        }
        AppState::MainLobby
            if cfg.capture_all_tabs
                && cfg.captured_gm_smoke
                && !cfg.captured_war_choice
                && cfg.wait_frames >= 12 =>
        {
            if let Some(ref mut gm) = ctx.gm_panel {
                gm.open = false;
                gm.dirty = true;
            }
            if let Some(ref mut lu) = ctx.lobby_ui {
                lu.active_tab = crate::ui::main_lobby::LobbyTab::Overview;
                lu.dirty = true;
            }
            cfg.wait_frames = 0;
            next_state.set_if_different(AppState::WarChoice);
        }
        AppState::WarChoice
            if cfg.capture_all_tabs
                && !cfg.captured_war_choice
                && all_loaded
                && ctx.client_gs.bs_directory_rev > 0
                && !ctx.client_gs.bs_directory_page.is_empty()
                && cfg.wait_frames >= 24 =>
        {
            cfg.captured_war_choice = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("03h_war_choice.png")));
        }
        AppState::WarChoice
            if cfg.capture_all_tabs
                && cfg.captured_war_choice
                && !cfg.started_war_choice_confirm
                && cfg.wait_frames >= 12 =>
        {
            if let Some((entity, label)) =
                buttons.iter().find(|(_, label)| label.0.starts_with("bs_"))
            {
                clicks.write(crate::ui::panel_loader::BoundUiClick {
                    panel_name: "WarChoicePanel".into(),
                    node_name: label.0.clone(),
                    entity,
                });
                cfg.started_war_choice_confirm = true;
                cfg.wait_frames = 0;
            } else if cfg.wait_frames >= 36 {
                cfg.started_war_choice_confirm = true;
                cfg.captured_war_choice_confirm = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::WarChoice
            if cfg.capture_all_tabs
                && cfg.started_war_choice_confirm
                && !cfg.captured_war_choice_confirm
                && all_loaded
                && cfg.wait_frames >= 24
                && (buttons.iter().any(|(_, label)| label.0 == "btn_confirm")
                    || cfg.wait_frames >= 72) =>
        {
            cfg.captured_war_choice_confirm = true;
            cfg.wait_frames = 0;
            if buttons.iter().any(|(_, label)| label.0 == "btn_confirm") {
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(
                        cfg.out_dir.join("03h2_war_choice_confirm.png"),
                    ));
            }
        }
        AppState::WarChoice
            if cfg.capture_all_tabs
                && cfg.captured_war_choice_confirm
                && !cfg.started_ingame_connect
                && cfg.wait_frames >= 16 =>
        {
            cfg.started_ingame_connect = true;
            cfg.wait_frames = 0;
            if let Some((entity, _)) = buttons.iter().find(|(_, label)| label.0 == "btn_confirm") {
                clicks.write(crate::ui::panel_loader::BoundUiClick {
                    panel_name: "WarChoiceConfirmPanel".into(),
                    node_name: "btn_confirm".into(),
                    entity,
                });
            } else if let Some(bs_id) = ctx.client_gs.bs_directory_page.first().map(|b| b.bs_id) {
                ctx.client_gs.request_bs_handoff(bs_id, &ctx.profile);
            }
        }
        AppState::MainLobby
            if !cfg.started_ingame_connect
                && cfg.captured_lobby
                && !cfg.capture_all_tabs
                && ctx.client_gs.bs_directory_rev > 0
                && cfg.wait_frames >= 20 =>
        {
            cfg.started_ingame_connect = true;
            cfg.wait_frames = 0;
            if let Some(bs_id) = ctx.client_gs.default_bs_for_deploy().map(|b| b.bs_id) {
                ctx.client_gs.request_bs_handoff(bs_id, &ctx.profile);
            }
        }
        AppState::MainLobby
            if !cfg.capture_all_tabs
                && cfg.started_ingame_connect
                && ctx.client_gs.pending_handoff.is_some() =>
        {
            let ver = if ctx.configs.version.str_v.is_empty() {
                "3.14.0.0"
            } else {
                ctx.configs.version.str_v.as_str()
            };
            if let Some(ticket) = ctx.client_gs.take_pending_bs_handoff() {
                let _ = ctx.client.connect_to_bs_handoff(
                    &mut commands,
                    &ticket,
                    &ctx.configs,
                    ver,
                    ctx.l10n.selected_lang_index,
                );
                next_state.set_if_different(AppState::LoadingScene);
            }
        }
        AppState::LoadingScene
            if cfg.capture_all_tabs
                && !cfg.captured_loading
                && all_loaded
                && cfg.wait_frames >= 8 =>
        {
            cfg.captured_loading = true;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04_loading_scene.png")))
                .observe(|_: On<ScreenshotCaptured>, mut hold: ResMut<crate::ui::loading_panel::BattleLoadingCaptureHold>| {
                hold.0 = false;
                });
        }
        AppState::InGame if !cfg.seeded_ingame_sample && cfg.wait_frames >= 40 => {
            cfg.seeded_ingame_sample = true;
            if let Some(terrain) = ctx.terrain_opt.as_deref() {
                let gy = terrain.ground_y(0.0, -4.2);
                ctx.client.send_world_op(
                    crate::net::protocol::OP_PLACE_BUILD,
                    0,
                    crate::world_physics::BuildPieceKind::Foundation as u8,
                    0,
                    Vec3::new(0.0, gy - 1.25, -4.2),
                );
                let gx = terrain.ground_y(-4.2, -5.5);
                ctx.client.send_world_op(
                    crate::net::protocol::OP_PLACE_BUILD,
                    0,
                    crate::world_physics::BuildPieceKind::Generator as u8,
                    0,
                    Vec3::new(-4.2, gx, -5.5),
                );
                ctx.client.send_world_op(
                    crate::net::protocol::OP_PLACE_BUILD,
                    0,
                    crate::world_physics::BuildPieceKind::ElectricTurret as u8,
                    0,
                    Vec3::new(0.0, gy + 0.75, -4.2),
                );
            }
        }
        AppState::InGame
            if !cfg.captured_ingame
                && cfg.seeded_ingame_sample
                && cfg.render_ready_frames >= 60 =>
        {
            cfg.captured_ingame = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04_ingame.png")));
        }
        AppState::InGame
            if cfg.captured_ingame
                && !cfg.started_heli_closeup
                && cfg.wait_frames >= 12 =>
        {
            if let Some((_, heli_tf)) = named_tf_q
                .iter()
                .find(|(n, _)| n.as_str().starts_with("Vehicle_npc_wuzhuangzhishengji_1_"))
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = heli_tf.translation + Vec3::new(0.0, 2.0, 0.0);
                rig.yaw = 0.72;
                rig.pitch = 0.24;
                rig.radius = 16.5;
                cfg.started_heli_closeup = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::InGame
            if cfg.started_heli_closeup
                && !cfg.captured_heli_closeup
                && all_scenes_loaded
                && cfg.wait_frames >= 12 =>
        {
            cfg.captured_heli_closeup = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04b_heli_closeup.png")));
        }
        AppState::InGame
            if cfg.captured_heli_closeup && !cfg.started_tank_closeup && cfg.wait_frames >= 12 =>
        {
            if let Some((_, tank_tf)) = named_tf_q
                .iter()
                .find(|(n, _)| n.as_str().starts_with("Vehicle_npc_boss_1_4"))
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_npc_boss_1_"))
                })
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_car_huracanpaoche_02_"))
                })
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = tank_tf.translation + Vec3::new(0.0, 1.5, 0.0);
                rig.yaw = 0.65;
                rig.pitch = 0.25;
                rig.radius = 12.5;
                cfg.started_tank_closeup = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::InGame
            if cfg.started_tank_closeup
                && !cfg.captured_tank_closeup
                && all_scenes_loaded
                && cfg.wait_frames >= 12 =>
        {
            cfg.captured_tank_closeup = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04d_tank_closeup.png")));
        }
        AppState::InGame
            if cfg.captured_tank_closeup && !cfg.started_boat_closeup && cfg.wait_frames >= 12 =>
        {
            if let Ok(mut rig) = cam_q.single_mut() {
                if let Some((_, boat_tf)) = named_tf_q
                    .iter()
                    .find(|(n, _)| n.as_str().starts_with("Vehicle_ship_kuaiting_01_"))
                    .or_else(|| {
                        named_tf_q
                            .iter()
                            .find(|(n, _)| n.as_str().starts_with("Vehicle_ship_"))
                    })
                    .or_else(|| {
                        named_tf_q
                            .iter()
                            .find(|(n, _)| n.as_str() == "CoastalFreighter_huolun")
                    })
                {
                    rig.smoke_override = true;
                    rig.focus = boat_tf.translation + Vec3::new(0.0, 0.9, 0.0);
                    rig.yaw = 0.85;
                    rig.pitch = 0.28;
                    rig.radius = 13.5;
                } else {
                    rig.smoke_override = true;
                    rig.focus = Vec3::new(0.0, 32.0, 0.0);
                    rig.yaw = 0.75;
                    rig.pitch = 0.44;
                    rig.radius = 160.0;
                }
                cfg.started_boat_closeup = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::InGame
            if cfg.started_boat_closeup
                && !cfg.captured_boat_closeup
                && all_scenes_loaded
                && cfg.wait_frames >= 12 =>
        {
            cfg.captured_boat_closeup = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04e_boat_closeup.png")));
        }
        AppState::InGame
            if cfg.captured_boat_closeup
                && !cfg.started_combat_peers
                && cfg.wait_frames >= 12 =>
        {
            if let Some(ref mut srv) = ctx.server_opt {
                srv.world.set_stress_bots_enabled(true);
            }
            if let Some((_, av_tf)) = named_tf_q
                .iter()
                .find(|(n, _)| n.as_str() == "LocalPlayerAvatar")
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = av_tf.translation + Vec3::new(0.0, 1.55, 0.0);
                rig.yaw = 0.35;
                rig.pitch = 0.16;
                rig.radius = 9.0;
            }
            cfg.started_combat_peers = true;
            cfg.wait_frames = 0;
        }
        AppState::InGame
            if cfg.started_combat_peers
                && !cfg.captured_combat_peers
                && cfg.wait_frames == 22 =>
        {
            if let (Some(shared), Some(gun), Some(mgr), Some((_, av_tf))) = (
                ctx.shared_opt.as_deref(),
                ctx.gun_opt.as_deref(),
                ctx.bullet_mgr_opt.as_deref_mut(),
                named_tf_q
                    .iter()
                    .find(|(n, _)| n.as_str() == "LocalPlayerAvatar"),
            ) && let Some(preset) = gun.current_preset()
            {
                let muzzle = av_tf.translation + Vec3::new(0.32, 1.46, -0.35);
                let aim_dir = Vec3::new(0.42, 0.03, -0.90).normalize();
                mgr.shoot_bullet(&mut commands, shared, preset, muzzle, aim_dir, 0.4, 1);
            }
        }
        AppState::InGame
            if cfg.started_combat_peers
                && !cfg.captured_combat_peers
                && all_scenes_loaded
                && cfg.wait_frames >= 25 =>
        {
            if let (Some(shared), Some(gun), Some(mgr), Some((_, av_tf))) = (
                ctx.shared_opt.as_deref(),
                ctx.gun_opt.as_deref(),
                ctx.bullet_mgr_opt.as_deref_mut(),
                named_tf_q
                    .iter()
                    .find(|(n, _)| n.as_str() == "LocalPlayerAvatar"),
            ) && let Some(preset) = gun.current_preset()
            {
                let muzzle = av_tf.translation + Vec3::new(0.32, 1.46, -0.35);
                let aim_dir = Vec3::new(0.42, 0.03, -0.90).normalize();
                mgr.shoot_bullet(&mut commands, shared, preset, muzzle, aim_dir, 0.3, 2);
                crate::ingame::spawn_particle_burst(
                    &mut commands,
                    shared,
                    muzzle,
                    8,
                    3.4,
                    shared.spark_mat.clone(),
                );
                crate::ingame::spawn_colored_beam(
                    &mut commands,
                    shared,
                    muzzle,
                    muzzle + aim_dir * 16.0,
                    shared.tracer_mat.clone(),
                    1.35,
                    0.14,
                );
            }
            cfg.captured_combat_peers = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04f_combat_peers.png")));
        }
        AppState::InGame
            if cfg.captured_combat_peers && !cfg.started_ads_aiming && cfg.wait_frames >= 12 =>
        {
            cfg.started_ads_aiming = true;
            cfg.wait_frames = 0;
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
            }
            ctx.survival.map_open = false;
            ctx.survival.craft_menu_open = false;
            ctx.survival.custom_build_override = None;
            ctx.survival.active_slot = 0;
            ctx.survival.hit_marker_secs = 0.9;
            for mut pc in &mut pc_q {
                pc.smoke_aim_override = Some((true, false));
                pc.aiming = true;
                pc.ads_blend = 1.0;
                pc.scope_toggled = false;
            }
        }
        AppState::InGame
            if cfg.started_ads_aiming
                && !cfg.captured_ads_aiming
                && all_loaded
                && cfg.wait_frames >= 22 =>
        {
            cfg.captured_ads_aiming = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04g_ads_aiming.png")));
        }
        AppState::InGame
            if cfg.captured_ads_aiming && !cfg.started_scope_4x && cfg.wait_frames >= 12 =>
        {
            cfg.started_scope_4x = true;
            cfg.wait_frames = 0;
            bag.equipped_optic_id = Some(53602);
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
            }
            for mut pc in &mut pc_q {
                pc.smoke_aim_override = Some((true, true));
                pc.aiming = true;
                pc.ads_blend = 1.0;
                pc.scope_toggled = true;
            }
        }
        AppState::InGame
            if cfg.started_scope_4x
                && !cfg.captured_scope_4x
                && all_loaded
                && cfg.wait_frames >= 22 =>
        {
            cfg.captured_scope_4x = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04h_scope_4x.png")));
        }
        AppState::InGame
            if cfg.captured_scope_4x && !cfg.started_vfx_shaders && cfg.wait_frames >= 12 =>
        {
            cfg.started_vfx_shaders = true;
            cfg.wait_frames = 0;
            for mut pc in &mut pc_q {
                pc.smoke_aim_override = None;
                pc.aiming = false;
                pc.ads_blend = 0.0;
                pc.scope_toggled = false;
            }
            let base_p = ctx
                .client
                .local_player_state()
                .map(|p| Vec3::from_array(p.pos))
                .unwrap_or(Vec3::ZERO);
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = true;
                cam_tf.focus = base_p + Vec3::new(0.0, 2.2, 4.5);
                cam_tf.yaw = 0.35;
                cam_tf.pitch = 0.24;
                cam_tf.radius = 12.5;
            }
            if let Some(ref mut fx) = ctx.fx_opt {
                fx.play_effect_at_world_pos(
                    7,
                    base_p + Vec3::new(1.5, 2.2, 5.5),
                    0.0,
                    Some(&ctx.configs),
                );
                fx.play_muzzle_dir(
                    1,
                    base_p + Vec3::new(-1.2, 1.8, 3.0),
                    Vec3::new(0.4, 0.1, 0.9),
                    Some(&ctx.configs),
                );
                fx.play_effect_at_world_pos(
                    6,
                    base_p + Vec3::new(2.2, 1.4, 4.0),
                    0.0,
                    Some(&ctx.configs),
                );
            }
        }
        AppState::InGame
            if cfg.started_vfx_shaders
                && !cfg.captured_vfx_shaders
                && all_loaded
                && cfg.wait_frames >= 7 =>
        {
            cfg.captured_vfx_shaders = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04i_vfx_and_shaders.png")));
        }
        AppState::InGame
            if cfg.captured_vfx_shaders && !cfg.started_easy_build && cfg.wait_frames >= 12 =>
        {
            cfg.started_easy_build = true;
            cfg.wait_frames = 0;
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
                cam_tf.pitch = 0.38;
            }
            ctx.survival
                .enter_build_mode(crate::world_physics::BuildPieceKind::Foundation);
        }
        AppState::InGame
            if cfg.started_easy_build
                && !cfg.captured_easy_build
                && all_loaded
                && cfg.wait_frames >= 22 =>
        {
            cfg.captured_easy_build = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04j_easy_build_system.png")));
        }
        AppState::InGame
            if cfg.captured_easy_build && !cfg.started_battle_map && cfg.wait_frames >= 12 =>
        {
            ctx.survival.exit_build_mode();
            ctx.survival.active_slot = 0;
            cfg.started_battle_map = true;
            cfg.wait_frames = 0;
            for mut pc in &mut pc_q {
                pc.smoke_aim_override = None;
                pc.aiming = false;
                pc.ads_blend = 0.0;
                pc.scope_toggled = false;
            }
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
            }
            ctx.survival.map_open = true;
            if let Some(ref mut map_state) = ctx.battle_map {
                map_state.open = true;
                map_state.add_marker(
                    Vec2::new(35.0, -25.0),
                    crate::ui::battle_map::MapMarkerKind::Attack,
                );
            }
        }
        AppState::InGame
            if cfg.started_battle_map
                && !cfg.captured_battle_map
                && all_loaded
                && cfg.wait_frames >= 18 =>
        {
            cfg.captured_battle_map = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04c_battle_map.png")));
        }
        AppState::InGame
            if cfg.captured_battle_map && !cfg.started_crafting && cfg.wait_frames >= 12 =>
        {
            ctx.survival.map_open = false;
            if let Some(ref mut map_state) = ctx.battle_map {
                map_state.open = false;
            }
            if let Ok(mut rig) = cam_q.single_mut() {
                rig.smoke_override = false;
                rig.radius = 5.8;
                rig.pitch = 0.22;
                rig.yaw = 0.15;
            }
            cfg.started_crafting = true;
            cfg.wait_frames = 0;
            cfg.initial_bandages = ctx.client.inventory.get(&55101).copied().unwrap_or(0);
            ctx.survival.craft_menu_open = true;
            ctx.survival.craft_selected_drawing = Some(57100);
            ctx.survival.craft_quantity = 5;
            ctx.client
                .send_craft_request(57100, 5, -1)
                .expect("smoke production request");
        }
        AppState::InGame
            if cfg.started_crafting
                && !cfg.captured_crafting
                && !ctx.client.craft_queue.is_empty()
                && all_loaded
                && cfg.wait_frames >= 30 =>
        {
            cfg.captured_crafting = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("05_crafting.png")));
        }
        AppState::InGame
            if cfg.captured_crafting
                && !cfg.captured_crafting_completed
                && ctx.client.craft_queue.is_empty()
                && ctx.client.inventory.get(&55101).copied().unwrap_or(0)
                    == cfg.initial_bandages + 5 =>
        {
            cfg.captured_crafting_completed = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("05b_crafting_completed.png")));
        }
        AppState::InGame
            if cfg.captured_crafting_completed
                && !cfg.started_crafting_locked
                && cfg.wait_frames >= 12 =>
        {
            cfg.started_crafting_locked = true;
            cfg.wait_frames = 0;
            ctx.survival.craft_menu_open = true;
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Craft;
            if let Some(d) = ctx.configs.drawing_cfgs.iter().find(|d| d.id == 57008) {
                ctx.survival.craft_primary_tab = d.big_type;
                ctx.survival.craft_secondary_tab = d.small_type;
            }
            ctx.survival.craft_selected_queue = None;
            ctx.survival.craft_selected_drawing = Some(57008);
        }
        AppState::InGame
            if cfg.started_crafting_locked
                && !cfg.captured_crafting_locked
                && all_loaded
                && cfg.wait_frames >= 18 =>
        {
            cfg.captured_crafting_locked = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("05c_crafting_locked.png")));
        }
        AppState::InGame
            if cfg.captured_crafting_locked && !cfg.started_bag_panel && cfg.wait_frames >= 12 =>
        {
            cfg.started_bag_panel = true;
            cfg.wait_frames = 0;
            ctx.survival.craft_menu_open = true;
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Bag;
            let pick = bag
                .bag_slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|it| it.item_id == 53601))
                .or_else(|| bag.bag_slots.iter().position(Option::is_some))
                .unwrap_or(0);
            bag.selected = Some(crate::bag_mgr::BagSelection {
                zone: crate::bag_mgr::BagZone::Bag,
                index: pick,
            });
        }
        AppState::InGame
            if cfg.started_bag_panel
                && !cfg.captured_bag_panel
                && all_loaded
                && cfg.wait_frames >= 18 =>
        {
            cfg.captured_bag_panel = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("05d_bag_panel.png")));
        }
        AppState::InGame
            if cfg.captured_bag_panel && !cfg.started_bag_equip && cfg.wait_frames >= 10 =>
        {
            cfg.started_bag_equip = true;
            cfg.wait_frames = 0;
            if let Some(q_idx) = bag
                .bag_slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|it| it.item_id == 55101))
                .or_else(|| bag.bag_slots.iter().position(Option::is_some))
            {
                bag.selected = Some(crate::bag_mgr::BagSelection {
                    zone: crate::bag_mgr::BagZone::Bag,
                    index: q_idx,
                });
                let _ = bag.move_to_quickbar(Some(0));
            }
            bag.selected = None;
            bag.onekey_equip(&ctx.configs);
        }
        AppState::InGame
            if cfg.started_bag_equip
                && !cfg.captured_bag_equip
                && all_loaded
                && cfg.wait_frames >= 14 =>
        {
            cfg.captured_bag_equip = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("05e_bag_equipment.png")));
        }
        _ if cfg.captured_bag_equip && cfg.wait_frames >= 20 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::app::TaskPoolPlugin;
    use bevy::state::app::StatesPlugin;
    use bevy::time::{TimePlugin, TimeUpdateStrategy};
    use std::path::Path;

    use crate::config::LocalizationDb;
    use crate::states::AppState;

    #[test]
    fn manifest_loads_and_referenced_assets_exist_on_disk() {
        let manifest = load_manifest_from_disk(Path::new("assets"))
            .expect("assets/manifest.json must exist alongside bevy_zero_game");

        let total_glbs = manifest.scenes.len()
            + manifest.characters.len()
            + manifest.props.len()
            + manifest.build_parts.len()
            + manifest.world_props.len();
        assert!(
            total_glbs > 0,
            "manifest must reference at least one exported .glb"
        );
        assert!(
            !manifest.ui_panels.is_empty(),
            "manifest must reference Phase 1 exported ui_panels/*.json"
        );

        for entry in manifest
            .scenes
            .iter()
            .chain(manifest.characters.iter())
            .chain(manifest.props.iter())
            .chain(manifest.build_parts.iter())
            .chain(manifest.world_props.iter())
        {
            let full = Path::new("assets").join(&entry.asset_path);
            let bytes = std::fs::read(&full)
                .unwrap_or_else(|_| panic!("missing glb file: {}", full.display()));
            assert!(
                bytes.starts_with(b"glTF"),
                "invalid GLB header at {}",
                full.display()
            );
        }

        for media in manifest
            .audio
            .iter()
            .chain(manifest.fonts.iter())
            .chain(manifest.ui_sprites.iter())
        {
            let full = Path::new("assets").join(&media.asset_path);
            assert!(full.is_file(), "missing media file: {}", full.display());
        }

        for panel in &manifest.ui_panels {
            let full = Path::new("assets").join(&panel.asset_path);
            assert!(full.is_file(), "missing ui panel json: {}", full.display());
        }

        for audio_entry in &manifest.audio {
            let full = Path::new("assets").join(&audio_entry.asset_path);
            let bytes = std::fs::read(&full)
                .unwrap_or_else(|_| panic!("missing audio file: {}", full.display()));
            let source = bevy::audio::AudioSource {
                bytes: bytes.into(),
            };
            let mut decoder =
                <bevy::audio::AudioSource as bevy::audio::Decodable>::decoder(&source);
            assert!(
                decoder.next().is_some(),
                "exported audio asset `{}` decoded 0 samples",
                full.display()
            );
        }
    }

    #[test]
    fn boot_preload_transitions_cleanly_to_launcher_splash() {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            TimePlugin,
            StatesPlugin,
            AppStatePlugin,
            GameConfigPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::FixedTimesteps(1));

        for _ in 0..4 {
            app.update();
            if *app.world().resource::<State<AppState>>().get() == AppState::LauncherSplash {
                break;
            }
        }

        assert_eq!(
            *app.world().resource::<State<AppState>>().get(),
            AppState::LauncherSplash
        );
        let configs = app.world().resource::<crate::config::GameConfigs>();
        assert!(configs.loaded_small);
        assert_eq!(configs.version.str_v, "3.14.0.0");
        assert!(
            !app.world()
                .resource::<LocalizationDb>()
                .index_entries
                .is_empty()
        );

        // Drain async MultiLanguageCfg.json IoTaskPool task deterministically with strict deadline.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app
            .world()
            .resource::<crate::config::GameConfigs>()
            .loaded_multilang
        {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for MultiLanguageCfg async load"
            );
            std::thread::yield_now();
            app.update();
        }
        assert!(app.world().resource::<LocalizationDb>().by_key.len() > 40_000);
        let configs = app.world().resource::<crate::config::GameConfigs>();
        assert!(configs.item_catalog_count > 10_000);
        assert!(!configs.weapon_catalog.is_empty());

        app.world_mut()
            .resource_mut::<NextState<AppState>>()
            .set(AppState::MainLobby);
        app.update();
        assert_eq!(
            *app.world().resource::<State<AppState>>().get(),
            AppState::MainLobby
        );
    }

    #[test]
    fn parse_proc_asound_pcm_prioritizes_free_analog_playback() {
        let sample = "\
00-00: ALC897 Analog : ALC897 Analog : playback 1 : capture 1
00-03: HDMI 0 : HDMI 0 : playback 1
01-00: HDA Intel PCH : CX20724 Analog : playback 1 : capture 1
01-31: HDA Intel PCH : Deep Buffer : playback 1
02-00: Mic Input : USB Audio : capture 1
";
        let cands = discover_free_alsa_playback_devices_from_str(sample, |card, dev| {
            card == 1 && dev == 0
        });
        let ids: Vec<(u32, u32)> = cands.iter().map(|c| (c.card, c.device)).collect();
        assert_eq!(ids, vec![(0, 0), (0, 3), (1, 31)]);
        assert_eq!(cands[0].priority, 0);
        assert_eq!(cands[1].priority, 2);
        assert_eq!(cands[2].priority, 3);
    }
}
