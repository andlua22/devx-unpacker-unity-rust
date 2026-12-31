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
mod combat_consts;
mod config;
mod crafting;
mod day_night;
mod graphics;
mod gun_handling;
mod effect_mgr;
mod game_shaders;
mod gun_stats;
mod hero_skin;
mod ingame;
mod large_scene;
mod lobby;
mod monster_controller;
mod net;
mod optics;
mod player_controller;
mod prop_anim;
mod ported;
mod res_mgr;
mod role_mgr;
mod scene_objects;
mod settings;
mod sim;
mod states;
mod store_mgr;
mod survival;
mod terrain_material;
mod third_person_camera;
mod ui;
mod vehicle_monitor;
mod vehicle_combat;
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
    requested_map: Option<u8>,
    map_search_rev: Option<u32>,
    water_only: bool,
    terrain_overview: bool,
    map_art_probe: Option<u8>,
    settings_probe: Option<u8>,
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
    started_cars_closeup: bool,
    captured_cars_closeup: bool,
    started_tank_closeup: bool,
    captured_tank_closeup: bool,
    started_boat_closeup: bool,
    captured_boat_closeup: bool,
    started_monument_closeup: bool,
    captured_monument_closeup: bool,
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
    swim_capture: SwimCapture,
    initial_bandages: i32,
    render_ready_frames: u32,
    wait_frames: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SwimCapture { NotStarted, Surface, Stroke(Vec2), Done }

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
        crate::config::load_item_cfgs(&mut cfgs);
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
        let map_id = args
            .iter()
            .position(|a| a == "--map")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse::<i32>().ok());
        let bundle = crate::config::load_small_configs_from_dir(&resolve_assets_root().join("config"));
        let mut cfgs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut cfgs, None, bundle);
        if let Some(mid) = map_id {
            crate::net::transport::run_headless_bs_for_map(bind_addr, mode_id, mid, &cfgs);
        } else {
            run_headless_bs(bind_addr, mode_id, &cfgs);
        }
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
    let value_of = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|pos| args.get(pos + 1))
            .map(PathBuf::from)
    };
    let scenario = if args.iter().any(|a| a == "--smoke-scenario") {
        let loaded = match (value_of("--smoke-scenario"), value_of("--out")) {
            (Some(file), Some(out)) => smoke_scenario::Run::load(&file, out),
            _ => Err("--smoke-scenario <file.json> needs --out <dir>".to_owned()),
        };
        match loaded {
            Ok(run) => Some(run),
            Err(error) => {
                eprintln!("[smoke] {error}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    run_client(smoke_dir, disable_audio, scenario);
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

fn run_client(
    smoke_dir: Option<PathBuf>,
    disable_audio: bool,
    scenario: Option<smoke_scenario::Run>,
) {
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
            custom_layer: if scenario.is_some() {
                smoke_scenario::error_layer
            } else {
                |_| None
            },
            ..default()
        })
        .set(AssetPlugin {
            file_path: assets_root.to_string_lossy().into_owned(),
            ..default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: format!("{} — Pure Bevy 0.20 (100P Net)", manifest.project_name),
                mode: if smoke_dir.is_some() || scenario.is_some() {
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
    .add_plugins((devx_unity_runtime::UnityRuntimePlugin, devx_unity_runtime::presentation::PresentationPlugin))
    .insert_resource(manifest)
    .insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.80, 0.88, 1.0),
        brightness: 210.0,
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
        day_night::DayNightPlugin,
        graphics::GraphicsPlugin,
        settings::SettingsPlugin,
        boss_vehicles::BossVehiclesPlugin,
        ported::PortedPlugin,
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
        scene_objects::SceneObjectsPlugin,
        builder_manager::BuilderManagerPlugin,
        terrain_material::TerrainMaterialPlugin,
        game_shaders::GameShadersPlugin,
        vehicle_monitor::VehicleMonitorPlugin,
    ));

    if !audio_ready {
        app.insert_resource(audio_mgr::AudioManager::scan_assets_audio().with_output_enabled(false));
    }

    if let Some(run) = scenario {
        smoke_scenario::install(&mut app, run);
    }

    if let Some(dir) = smoke_dir {
        let _ = std::fs::create_dir_all(&dir);
        app.insert_resource(bevy::winit::WinitSettings::continuous())
            .insert_resource(crate::ui::launcher::SplashCaptureHold(true))
            .insert_resource(crate::ui::loading_panel::BattleLoadingCaptureHold(
                std::env::var("SMOKE_ALL").is_ok_and(|v| v == "1"),
            ))
            .insert_resource(SmokeCaptureConfig {
                out_dir: dir,
                requested_map: std::env::var("BEVY_SMOKE_MAP_ID").ok().map(|value| {
                    value.parse::<u8>().expect("BEVY_SMOKE_MAP_ID must be a numeric map id")
                }),
                map_search_rev: None,
                water_only: std::env::var("BEVY_SMOKE_WATER_ONLY").is_ok_and(|value| value == "1"),
                terrain_overview: std::env::var_os("BEVY_SMOKE_TERRAIN_OVERVIEW").is_some(),
                map_art_probe: std::env::var_os("BEVY_SMOKE_MAP_ART").map(|_| 0),
                settings_probe: std::env::var_os("BEVY_SMOKE_SETTINGS").map(|_| 0),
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
                started_cars_closeup: false,
                captured_cars_closeup: false,
                started_tank_closeup: false,
                captured_tank_closeup: false,
                started_boat_closeup: false,
                captured_boat_closeup: false,
                started_monument_closeup: false,
                captured_monument_closeup: false,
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
                swim_capture: SwimCapture::NotStarted,
                initial_bandages: 0,
                render_ready_frames: 0,
                wait_frames: 0,
            })
            .init_resource::<smoke_pose::PoseProof>()
            .add_systems(Update, smoke_capture_driver)
            .add_systems(Last, smoke_pose::sample_local_pose.run_if(in_state(AppState::InGame)));
        if app.world().resource::<SmokeCaptureConfig>().terrain_overview {
            smoke_terrain::install(&mut app);
            app.add_systems(Update, smoke_terrain::capture.after(smoke_capture_driver).run_if(in_state(AppState::InGame)));
        }
    }

    if app.run().is_error() { std::process::exit(1); }
}

mod smoke_pose;
mod smoke_scenario;
mod smoke_terrain;

/// The reporting rule of the patched ALSA worker (vendor/cpal/PATCH.md), tested here
/// because a patched dependency's own tests are not part of the game's run.
#[cfg(test)]
#[path = "../vendor/cpal/src/host/alsa/recovery.rs"]
mod cpal_alsa_recovery;

#[cfg(test)]
mod test_app {
    use bevy::app::PluginGroupBuilder;
    use bevy::prelude::*;

    /// `DefaultPlugins` with no window, GPU, audio or log: real asset loading for tests.
    pub(crate) fn headless_plugins() -> PluginGroupBuilder {
        DefaultPlugins
            .set(bevy::window::WindowPlugin {
                primary_window: None,
                exit_condition: bevy::window::ExitCondition::DontExit,
                ..default()
            })
            .set(bevy::render::RenderPlugin {
                render_creation: bevy::render::settings::WgpuSettings {
                    backends: None,
                    ..default()
                }
                .into(),
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>()
            .disable::<bevy::audio::AudioPlugin>()
            .disable::<bevy::log::LogPlugin>()
    }
}

impl SmokeCaptureConfig {
    fn select_server(&mut self, client: &mut crate::net::gs::Client2Gs) -> Result<Option<u32>, String> {
        let Some(map) = self.requested_map.filter(|&map| i32::from(map) != crate::world_physics::BEGINNER_ISLAND_MAP_ID) else {
            return Ok(client.default_bs_for_deploy().map(|server| server.bs_id));
        };
        if let Some(server) = client.bs_directory_page.iter().find(|server| server.map_id == map) {
            return Ok(Some(server.bs_id));
        }
        if let Some(rev) = self.map_search_rev {
            return if rev == client.bs_directory_rev { Ok(None) } else { Err(format!("Requested smoke map {map} not in server directory")) };
        }
        let tag = crate::world_physics::map_world_spec(i32::from(map)).short_tag;
        self.map_search_rev = Some(client.bs_directory_rev);
        client.request_bs_directory(0, 0, 0, false, 1, &format!("[{tag}]"));
        Ok(None)
    }
}

#[derive(SystemParam)]
struct SmokeDriverCtx<'w, 's> {
    map_views: Query<'w, 's, (&'static crate::ui::battle_map::MapView, Option<&'static ImageNode>, &'static InheritedVisibility)>,
    map_landmarks: Query<'w, 's, (&'static crate::ui::battle_map::LandmarkLayer, &'static Children, &'static InheritedVisibility)>,
    missing_art: Query<'w, 's, &'static crate::ui::battle_map::MissingMapArt>,
    native_buttons: Query<'w, 's, (Entity, &'static crate::ui::panel_loader::BoundNodeButtonMeta, &'static InheritedVisibility)>,
    pose: Res<'w, smoke_pose::PoseProof>,
    keys: ResMut<'w, ButtonInput<KeyCode>>,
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
    war_choice: ResMut<'w, crate::war_choice::WarChoiceState>,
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
        if *state.get() == AppState::InGame && let Some(requested) = cfg.requested_map
            && ctx.terrain_opt.as_deref().map(|terrain| terrain.map_id) != Some(i32::from(requested))
        {
            error!(requested, actual = ?ctx.terrain_opt.as_deref().map(|terrain| terrain.map_id), "Smoke deployed to the wrong map");
            exit.write(AppExit::error());
        }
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
    if *state.get() == AppState::InGame && cfg.wait_frames > 360
        && ((!cfg.captured_ingame && cfg.seeded_ingame_sample) || cfg.captured_bag_equip || (cfg.water_only && cfg.captured_ingame))
    {
        error!(stage = ?cfg.swim_capture, pose = ?ctx.pose.checked, "Smoke did not observe the expected live character pose");
        exit.write(AppExit::error());
        return;
    }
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
    if *state.get() == AppState::InGame && cfg.terrain_overview { return; }
    if *state.get() == AppState::InGame && let Some(stage) = cfg.map_art_probe {
        use crate::ui::battle_map::MapView;
        let Some(map) = ctx.battle_map.as_deref_mut() else { return; };
        if cfg.wait_frames > 420 {
            error!(stage, map = map.map_id, "Map artwork probe timed out");
            exit.write(AppExit::error());
            return;
        }
        // Names lie on the big map only.
        let labels_ready = |target| match map.map_id {
            _ if target == MapView::Radar => !ctx.map_landmarks.iter().any(|(layer, ..)| layer.0 == target),
            1 | 2 | 5 => ctx.map_landmarks.iter().any(|(layer, marks, visible)| layer.0 == target && !marks.is_empty() && visible.get()),
            _ => ctx.map_landmarks.is_empty(),
        };
        let ready = |target: MapView| labels_ready(target) && ctx.map_views.iter().any(|(view, image, visible)| {
            *view == target && visible.get() && match (&map.artwork, image) {
                // The base map's minimap shows a copy with the captions painted out.
                (Some(handle), Some(image)) => (image.image == *handle || target == MapView::Radar && map.map_id == 3) && asset_server.is_loaded_with_dependencies(handle.id())
                    && (target == MapView::Tactical || image.rect.is_some()),
                (None, None) => map.map_id == crate::world_physics::BEGINNER_ISLAND_MAP_ID && ctx.missing_art.iter().count() == 2,
                _ => false,
            }
        });
        let name = match stage {
            0 if cfg.render_ready_frames > 12 && ready(MapView::Radar) => "battle-radar.png",
            1 if cfg.wait_frames > 12 => {
                map.open = true;
                ctx.survival.map_open = true;
                cfg.map_art_probe = Some(2); cfg.wait_frames = 0; return;
            }
            2 if cfg.wait_frames > 12 && ready(MapView::Tactical) => "battle-map.png",
            3 if cfg.wait_frames > 12 => {
                if let Some(uv) = map.landmark_uv(0) {
                    map.zoom = 2.5;
                    map.pan_offset = (Vec2::splat(0.5) - uv) * (1080.0 * map.zoom);
                    cfg.map_art_probe = Some(4);
                } else {
                    cfg.map_art_probe = Some(5);
                }
                cfg.wait_frames = 0; return;
            }
            4 if cfg.wait_frames > 12 && ready(MapView::Tactical) => "battle-map-zoom.png",
            5 if cfg.wait_frames > 12 => {
                info!(map = map.map_id, texture = ?map.artwork.as_ref().and_then(|handle| handle.path()), "Verified both live map views");
                map.zoom = 1.0; map.pan_offset = Vec2::ZERO;
                map.open = false; ctx.survival.map_open = false; cfg.wait_frames = 0;
                cfg.map_art_probe = None;
                if cfg.settings_probe.is_none() { exit.write(AppExit::Success); }
                return;
            }
            _ => return,
        };
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(cfg.out_dir.join(name)));
        cfg.map_art_probe = Some(stage + 1); cfg.wait_frames = 0; return;
    }
    if *state.get() == AppState::InGame && let Some(stage) = cfg.settings_probe {
        if cfg.wait_frames > 400 { error!(stage, "Battle settings probe timed out"); exit.write(AppExit::error()); return; }
        let mut click = |panel: &str, name: &str| {
            let Some((entity, _, _)) = ctx.native_buttons.iter().find(|(_, button, visible)| visible.get() && button.panel_name == panel && button.node_name == name) else { return false; };
            clicks.write(crate::ui::panel_loader::BoundUiClick { panel_name: panel.into(), node_name: name.into(), entity });
            true
        };
        let done = match stage {
            0 if cfg.render_ready_frames >= 12 => {
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(cfg.out_dir.join("battle-terrain.png")));
                true
            }
            1 if cfg.wait_frames > 10 => click("BattlePanel", "btn_setting"),
            2 if ctx.survival.settings_open && cfg.wait_frames > 8 => click("SettingPanel", "btn_sensitivity"),
            3 if ctx.lobby_ui.as_ref().is_some_and(|ui| ui.settings_subtab == 9) && cfg.wait_frames > 8 => click("SettingPanel", "m_highLevel"),
            4 if crate::settings::setting_value(&ctx.profile, "m_sensitivity_horizontal") == 0.8 && cfg.wait_frames > 12 => {
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(cfg.out_dir.join("battle-settings.png")));
                true
            }
            5 if cfg.wait_frames > 10 => click("SettingPanel", "btn_back"),
            6 if !ctx.survival.settings_open => true,
            7 if cfg.wait_frames > 8 && !ctx.survival.settings_blocks_input() && ctx.client.local_player_state().is_some() => {
                info!(map = ?cfg.requested_map, "Verified in-battle native settings change and return to live match");
                exit.write(AppExit::Success); false
            }
            _ => false,
        };
        if done { cfg.settings_probe = Some(stage+1); cfg.wait_frames = 0; }
        return;
    }
    if *state.get() == AppState::InGame && (cfg.captured_bag_equip || (cfg.water_only && cfg.captured_ingame)) {
        capture_swimmer(&mut commands, &mut cfg, &mut ctx, &mut cam_q, all_scenes_loaded, &mut exit);
        return;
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
            let bs_id = match cfg.select_server(&mut ctx.client_gs) {
                Ok(Some(id)) => id,
                Ok(None) => return,
                Err(reason) => { error!("{reason}"); exit.write(AppExit::error()); return; }
            };
            let row = format!("bs_{bs_id}");
            let chosen_btn = buttons.iter().find(|(_, label)| label.0 == row);
            if let Some((entity, label)) = chosen_btn {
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
            } else if let Ok(Some(id)) = cfg.select_server(&mut ctx.client_gs) {
                ctx.client_gs.request_bs_handoff(id, &ctx.profile);
            }
        }
        AppState::MainLobby
            if !cfg.started_ingame_connect
                && cfg.captured_lobby
                && !cfg.capture_all_tabs
                && ctx.client_gs.bs_directory_rev > 0
                && cfg.wait_frames >= 20 =>
        {
            match cfg.select_server(&mut ctx.client_gs) {
                Ok(Some(id)) => {
                    cfg.started_ingame_connect = true;
                    cfg.wait_frames = 0;
                    ctx.client_gs.request_bs_handoff(id, &ctx.profile);
                }
                Ok(None) => (),
                Err(reason) => { error!("{reason}"); exit.write(AppExit::error()); }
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
            if let Some(mut ticket) = ctx.client_gs.take_pending_bs_handoff() {
                // No room is on the beginner island; a smoke run that asks for it moves the ticket.
                if cfg.requested_map.is_some_and(|map| i32::from(map) == crate::world_physics::BEGINNER_ISLAND_MAP_ID) {
                    ticket.map_id = crate::world_physics::BEGINNER_ISLAND_MAP_ID as u8;
                }
                ctx.war_choice.selected_battle = Some(crate::war_choice::BattleSelection {
                    server_id: ticket.bs_id,
                    region_id: i32::from(ticket.region_id),
                    game_mode: ticket.game_mode,
                    map_id: i32::from(ticket.map_id),
                });
                let _ = ctx.client.connect_to_bs_handoff(
                    &mut commands,
                    &ticket,
                    &ctx.configs,
                    ver,
                    ctx.l10n.selected_lang_index,
                    ctx.profile.active_role_key.as_ref().map(|key| key.server_id),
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
                // The generator and the turret take their items, which the starter inventory
                // lacks. A refused piece is silent, so the capture grants them first.
                if let Some(server) = ctx.server_opt.as_deref_mut() {
                    for item_id in [26040, 27650] {
                        server.world.gm_grant_local_item(item_id, 1);
                    }
                }
                let hub = terrain.spawn_xz;
                let gy = terrain.ground_y(hub.x, hub.y - 4.0);
                ctx.client.send_place_build(
                    crate::world_physics::BuildPieceKind::Foundation,
                    0,
                    Vec3::new(hub.x, gy - 1.25, hub.y - 4.0),
                );
                let gx = terrain.ground_y(hub.x - 4.0, hub.y - 5.5);
                ctx.client.send_place_build(
                    crate::world_physics::BuildPieceKind::Generator,
                    0,
                    Vec3::new(hub.x - 4.0, gx, hub.y - 5.5),
                );
                ctx.client.send_place_build(
                    crate::world_physics::BuildPieceKind::ElectricTurret,
                    0,
                    Vec3::new(hub.x, gy + 0.75, hub.y - 4.0),
                );
            }
        }
        AppState::InGame
            if !cfg.captured_ingame
                && cfg.seeded_ingame_sample
                && ctx.pose.checked[0]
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
                .find(|(n, _)| n.as_str().starts_with("Vehicle_plane_wuzhuangzsj_01_"))
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_plane_"))
                })
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = heli_tf.translation + Vec3::new(0.0, 1.8, 0.0);
                rig.yaw = 0.72;
                rig.pitch = 0.24;
                rig.radius = 14.5;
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
            if cfg.captured_heli_closeup && !cfg.started_cars_closeup && cfg.wait_frames >= 12 =>
        {
            if let Some((_, car_tf)) = named_tf_q
                .iter()
                .find(|(n, _)| n.as_str().starts_with("Vehicle_car_huracanpaoche_"))
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_hanma_"))
                })
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = car_tf.translation + Vec3::new(-0.5, 0.9, -0.5);
                rig.yaw = 0.78;
                rig.pitch = 0.20;
                rig.radius = 10.5;
                cfg.started_cars_closeup = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::InGame
            if cfg.started_cars_closeup
                && !cfg.captured_cars_closeup
                && all_scenes_loaded
                && cfg.wait_frames >= 12 =>
        {
            cfg.captured_cars_closeup = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04c_cars_closeup.png")));
        }
        AppState::InGame
            if cfg.captured_cars_closeup && !cfg.started_tank_closeup && cfg.wait_frames >= 12 =>
        {
            if let Some((_, tank_tf)) = named_tf_q
                .iter()
                .find(|(n, _)| n.as_str().starts_with("Vehicle_car_legaotk_01_"))
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_car_kuanglongtk_01_"))
                })
                .or_else(|| {
                    named_tf_q
                        .iter()
                        .find(|(n, _)| n.as_str().starts_with("Vehicle_car_"))
                })
                && let Ok(mut rig) = cam_q.single_mut()
            {
                rig.smoke_override = true;
                rig.focus = tank_tf.translation + Vec3::new(3.5, 1.6, 0.5);
                rig.yaw = 0.68;
                rig.pitch = 0.24;
                rig.radius = 13.5;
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
                    let hub = ctx
                        .terrain_opt
                        .as_deref()
                        .map_or(Vec2::ZERO, |t| t.spawn_xz);
                    let hy = ctx
                        .terrain_opt
                        .as_deref()
                        .map_or(32.0, |t| t.ground_y(hub.x, hub.y) + 18.0);
                    rig.smoke_override = true;
                    rig.focus = Vec3::new(hub.x, hy, hub.y);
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
                && !cfg.started_monument_closeup
                && cfg.wait_frames >= 12 =>
        {
            if let Ok(mut rig) = cam_q.single_mut() {
                let (focus, yaw, pitch, radius) = match ctx.terrain_opt.as_deref() {
                    Some(t) if t.map_id == 5 => {
                        let p = Vec2::new(-1310.0, 915.0);
                        (Vec3::new(p.x, t.sea_level_y + 14.0, p.y), 0.62, 0.34, 135.0)
                    }
                    Some(t) if t.map_id == 3 => {
                        let p = Vec2::new(-1445.0, 1345.0);
                        (Vec3::new(p.x, t.sea_level_y + 10.0, p.y), 1.48, 0.28, 105.0)
                    }
                    Some(t) if t.map_id == 6 => {
                        let p = Vec2::new(3268.0, 943.0);
                        (Vec3::new(p.x, t.ground_y(p.x, p.y) + 3.8, p.y), -1.15, 0.24, 24.0)
                    }
                    Some(t) => {
                        let p = Vec2::new(-465.0, 22.0);
                        (Vec3::new(p.x, t.ground_y(p.x, p.y) + 9.0, p.y), 0.55, 0.32, 110.0)
                    }
                    None => (Vec3::new(0.0, 24.0, 0.0), 0.55, 0.32, 110.0),
                };
                rig.smoke_override = true;
                rig.focus = focus;
                rig.yaw = yaw;
                rig.pitch = pitch;
                rig.radius = radius;
                cfg.started_monument_closeup = true;
                cfg.wait_frames = 0;
            }
        }
        AppState::InGame
            if cfg.started_monument_closeup
                && !cfg.captured_monument_closeup
                && all_scenes_loaded
                && cfg.wait_frames >= 24 =>
        {
            cfg.captured_monument_closeup = true;
            cfg.wait_frames = 0;
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(cfg.out_dir.join("04e2_monument_city.png")));
        }
        AppState::InGame
            if cfg.captured_monument_closeup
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
                mgr.shoot_bullet(&mut commands, shared, preset, muzzle, &[aim_dir]);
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
                mgr.shoot_bullet(&mut commands, shared, preset, muzzle, &[aim_dir]);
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
            // The third-person aim is that of a gun with no sight.
            bag.equipped_optic_id = None;
            cfg.wait_frames = 0;
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
            }
            ctx.survival.map_open = false;
            ctx.survival.craft_menu_open = false;
            ctx.survival.exit_build_mode();
            ctx.survival.active_slot = 0;
            ctx.survival.hit_marker_secs = 0.9;
            for mut pc in &mut pc_q {
                pc.smoke_aim_override = Some(true);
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
                pc.smoke_aim_override = Some(true);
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
                pc.sight = None;
                pc.ads_blend = 0.0;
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
                pc.sight = None;
                pc.ads_blend = 0.0;
            }
            for mut cam_tf in &mut cam_q {
                cam_tf.smoke_override = false;
            }
            ctx.survival.map_open = true;
            if let Some(ref mut map_state) = ctx.battle_map {
                map_state.open = true;
                let hub = ctx
                    .terrain_opt
                    .as_deref()
                    .map_or(Vec2::ZERO, |t| t.spawn_xz);
                map_state.add_marker(
                    hub + Vec2::new(35.0, -25.0),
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
        _ => {}
    }
}

fn capture_swimmer(commands: &mut Commands, cfg: &mut SmokeCaptureConfig, ctx: &mut SmokeDriverCtx,
    cameras: &mut Query<&mut crate::ingame::ArenaFollowCamera>, all_scenes_loaded: bool, exit: &mut MessageWriter<AppExit>) {
    match cfg.swim_capture {
        SwimCapture::NotStarted if cfg.wait_frames >= 12 => {
            let Some(position) = ctx.client.local_player_id.and_then(|pid| ctx.server_opt.as_deref_mut()?.world.place_swim_capture_player(pid)) else {
                error!("Smoke could not find deep water on the requested map"); exit.write(AppExit::error()); return;
            };
            ctx.survival.craft_menu_open = false;
            ctx.survival.exit_build_mode();
            ctx.survival.active_slot = 0;
            for mut camera in cameras.iter_mut() {
                camera.smoke_override = false;
                camera.user_zoom_offset = -1.7;
                camera.pitch = 0.15;
            }
            info!(?position, "Smoke placed swimmer in deep water; awaiting replicated swim posture");
            cfg.swim_capture = SwimCapture::Surface;
            cfg.wait_frames = 0;
        }
        SwimCapture::Surface if ctx.pose.checked[1] && cfg.wait_frames >= 35 && all_scenes_loaded
            && ctx.survival.in_water && !ctx.survival.underwater && ctx.survival.active_item() == crate::survival::HotbarItem::Empty => {
            info!(depth = ctx.survival.water_depth, "Smoke confirmed surface posture and holstered hands");
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(cfg.out_dir.join("06_swim_surface.png")));
            let Some(player) = ctx.client.local_player_state() else { return; };
            cfg.swim_capture = SwimCapture::Stroke(Vec2::new(player.pos[0], player.pos[2]));
            cfg.wait_frames = 0;
        }
        SwimCapture::Stroke(start) => {
            ctx.keys.press(KeyCode::KeyW);
            if cfg.wait_frames >= 25 && ctx.pose.checked[2] && ctx.survival.in_water && !ctx.survival.underwater
                && ctx.client.local_player_state().is_some_and(|p| Vec2::new(p.pos[0], p.pos[2]).distance(start) > 1.0)
            {
                commands.spawn(Screenshot::primary_window()).observe(save_to_disk(cfg.out_dir.join("06b_swim_stroke.png")));
                cfg.swim_capture = SwimCapture::Done;
                cfg.wait_frames = 0;
            }
        }
        SwimCapture::Done if cfg.wait_frames >= 20 => {
            ctx.keys.release(KeyCode::KeyW);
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
