//! Native `AudioManager` / `AudioMgr`, `AudioBase`, and `SoundEffectMgr` runtime backed by
//! `cfg.SoundCfg.json`, `cfg.SceneSoundCfg.json`, `cfg.FootSoundGroundTextureCfg.json`, and
//! BattleServer (`OP_SYNC_SOUND` / `PacketKind::BattleEvents`).

use std::collections::HashMap;

use bevy::audio::{AudioPlayer, AudioSink, PlaybackSettings, Volume};
use bevy::prelude::*;

use crate::config::{GameConfigs, PlayerProfileSave, resolve_assets_root};
use crate::large_scene::LargeSceneManager;
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::world_physics::SEA_LEVEL_Y;

/// Authentic `SoundEffectMgr` UI & gameplay clip constants mapped from APK bytecode.
pub struct SoundEffectMgr;

#[allow(dead_code)]
impl SoundEffectMgr {
    pub const COMMON_BTN: &'static str = "ui_dianji";
    pub const CLOSE_BTN: &'static str = "ui_close";
    pub const START_FIGHT_BTN: &'static str = "ui_fight";
    pub const TEAM_ADD: &'static str = "ui_team_join";
    pub const TEAM_REMOVE: &'static str = "ui_team_leave";
    pub const GET_AWARD: &'static str = "ui_reward";
    pub const FRIEND_ONLINE: &'static str = "ui_fried";
    pub const NO_SOUND: &'static str = "NoSound";

    pub fn play_common_btn(audio: &mut AudioManager) {
        audio.play_2d(Self::COMMON_BTN, 0.85);
    }

    pub fn play_close_btn(audio: &mut AudioManager) {
        audio.play_2d(Self::CLOSE_BTN, 0.85);
    }

    pub fn play_start_fight_btn(audio: &mut AudioManager) {
        audio.play_2d(Self::START_FIGHT_BTN, 0.90);
    }

    pub fn play_get_award(audio: &mut AudioManager) {
        audio.play_2d(Self::GET_AWARD, 0.90);
    }
}

/// Active playback tracker component attached to spawned sound entities (`AudioBase` parity).
#[derive(Component, Debug, Clone)]
pub struct AudioBase {
    pub sound_id: i32,
    #[allow(dead_code)]
    pub clip_name: String,
    pub world_pos: Option<Vec3>,
    pub target_entity: Option<Entity>,
    pub radius: f32,
    pub base_volume: f32,
    pub pitch: f32,
    pub is_bgm: bool,
    pub fade_out_remaining: Option<f32>,
    pub fade_out_duration: f32,
}

#[derive(Debug, Clone)]
pub enum AudioCommand {
    PlayMusicBg {
        clip_name: String,
        volume_mult: f32,
    },
    StopMusicBg {
        fade_secs: Option<f32>,
    },
    Play2d {
        sound_id: i32,
        clip_name: String,
        volume_mult: f32,
    },
    PlayAtPos {
        sound_id: i32,
        clip_name: String,
        pos: Vec3,
        radius: f32,
        volume_mult: f32,
    },
    #[allow(dead_code)]
    PlayOnTarget {
        sound_id: i32,
        clip_name: String,
        target: Entity,
        radius: f32,
        volume_mult: f32,
        looping: bool,
    },
    SetLoopOnTarget {
        sound_id: i32,
        clip_name: String,
        target: Entity,
        radius: f32,
        volume_mult: f32,
        pitch: f32,
    },
    StopOnTarget {
        target: Option<Entity>,
        sound_id: i32,
    },
}

const MAX_ACTIVE_SFX_SINKS: usize = 32;
const MIN_SAME_CLIP_INTERVAL_SECS: f32 = 0.035;

/// Pure-Bevy `AudioManager` / `AudioMgr` resource managing UI SFX, BGM fades, 3D radius attenuation,
/// ground texture footsteps, and biome scene ambient schedules.
#[derive(Resource)]
pub struct AudioManager {
    pub audio_file_index: HashMap<String, String>,
    pub pending: Vec<AudioCommand>,
    pub current_bgm: String,
    pub output_enabled: bool,
    cached_sources: HashMap<String, Handle<AudioSource>>,
    last_clip_secs: HashMap<String, f32>,
    scene_timers: HashMap<i32, f32>,
    footstep_cursor: usize,
    footstep_cd: f32,
}

#[allow(dead_code)]
pub type AudioMgr = AudioManager;

impl Default for AudioManager {
    fn default() -> Self {
        Self::scan_assets_audio()
    }
}

impl AudioManager {
    /// Builds an `AudioManager` pre-indexed against `assets/audio/*.wav`.
    pub fn scan_assets_audio() -> Self {
        let mut audio_file_index = HashMap::new();
        let audio_dir = resolve_assets_root().join("audio");
        if let Ok(entries) = std::fs::read_dir(&audio_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("wav")
                    && let Some(fname) = path.file_name().and_then(|n| n.to_str())
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    audio_file_index.insert(stem.trim().to_ascii_lowercase(), format!("audio/{fname}"));
                }
            }
        }
        Self {
            audio_file_index,
            pending: Vec::new(),
            current_bgm: String::new(),
            output_enabled: true,
            cached_sources: HashMap::new(),
            last_clip_secs: HashMap::new(),
            scene_timers: HashMap::new(),
            footstep_cursor: 0,
            footstep_cd: 0.0,
        }
    }

    pub fn with_output_enabled(mut self, enabled: bool) -> Self {
        self.output_enabled = enabled;
        self
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_file_index(audio_file_index: HashMap<String, String>) -> Self {
        Self {
            audio_file_index,
            pending: Vec::new(),
            current_bgm: String::new(),
            output_enabled: true,
            cached_sources: HashMap::new(),
            last_clip_secs: HashMap::new(),
            scene_timers: HashMap::new(),
            footstep_cursor: 0,
            footstep_cd: 0.0,
        }
    }

    fn get_or_load_source(&mut self, assets: &AssetServer, rel: &str) -> Handle<AudioSource> {
        if let Some(handle) = self.cached_sources.get(rel) {
            return handle.clone();
        }
        let handle = assets.load(rel.to_owned());
        self.cached_sources.insert(rel.to_owned(), handle.clone());
        handle
    }

    fn try_prepare_sfx_source(
        &mut self,
        assets: &AssetServer,
        clip_name: &str,
        now: f32,
        active_sfx_count: &mut usize,
    ) -> Option<Handle<AudioSource>> {
        let rel = self.resolve_clip_asset_path(clip_name)?;
        if *active_sfx_count >= MAX_ACTIVE_SFX_SINKS
            || self
                .last_clip_secs
                .get(&rel)
                .is_some_and(|&prev| now - prev < MIN_SAME_CLIP_INTERVAL_SECS)
        {
            return None;
        }
        self.last_clip_secs.insert(rel.clone(), now);
        *active_sfx_count += 1;
        Some(self.get_or_load_source(assets, &rel))
    }

    /// Computes linear spatial attenuation in `[0.0, 1.0]` given distance and `SoundCfg.radius`.
    pub fn distance_attenuation(dist: f32, radius: f32) -> f32 {
        devx_unity_runtime::environment::distance_attenuation(dist, radius)
    }

    /// Resolves any clip stem or `SoundCfg.path` into a real `audio/*.wav` relative path.
    pub fn resolve_clip_asset_path(&self, raw_name: &str) -> Option<String> {
        let trimmed = raw_name.trim().rsplit('/').next().unwrap_or("");
        let stem = trimmed
            .trim_end_matches(".wav")
            .trim_end_matches(".WAV")
            .trim_end_matches(".ab")
            .trim_end_matches(".AB")
            .trim()
            .to_ascii_lowercase();
        if stem.is_empty() || stem == "nosound" {
            return None;
        }
        if let Some(exact) = self.audio_file_index.get(&stem) {
            return Some(exact.clone());
        }
        if stem == "ui_fight"
            && let Some(fb) = self.audio_file_index.get("ui_dianji")
        {
            return Some(fb.clone());
        }
        if let Some((prefix, _)) = stem.rsplit_once('_') {
            let mut candidates: Vec<(&String, &String)> = self
                .audio_file_index
                .iter()
                .filter(|(k, _)| k.starts_with(prefix))
                .collect();
            candidates.sort_by(|a, b| a.0.cmp(b.0));
            if let Some((_, found)) = candidates.first() {
                return Some((*found).clone());
            }
        }
        None
    }

    fn resolve_sound_cfg(&self, sound_id: i32, configs: Option<&GameConfigs>) -> (String, f32, f32) {
        if let Some(cfg) = configs.and_then(|c| c.sound_cfg(sound_id)) {
            let vol = if cfg.volume > 0.0 {
                (cfg.volume / 100.0).clamp(0.10, 1.0)
            } else {
                0.78
            };
            let radius = if cfg.radius > 1.0 { cfg.radius } else { 45.0 };
            return (cfg.path.clone(), radius, vol);
        }
        let fallback_name = match sound_id {
            482..=485 => "sheshi_cuihui_mutou",
            486 | 490 => "sheshi_fangzhi",
            487 => "sheshi_shengji_mutoshi",
            488 => "sheshi_shengji_shitotie",
            489 => "sheshi_shengji_tietogang",
            274 => "combat_dilei_baozha",
            660..=662 => "vehicle_helicopter_fly",
            667..=669 => "vehicle_tank_move",
            _ => "",
        };
        (fallback_name.to_owned(), 45.0, 0.78)
    }

    /// Plays a surface-accurate spatial impact sound (bullet / melee hit).
    pub fn play_bullet_impact_sfx(&mut self, surface_tag: &str, pos: Vec3) {
        let clip = match surface_tag {
            "flesh" | "enemy" | "player" => "combat_kandao_body1",
            "metal" | "vehicle" => "sheshi_cuihui_tie",
            "stone" => "sheshi_cuihui_shitou",
            "wood" => "gunattack_mutou",
            "water" => "footsteps_move_shui_01",
            "explosion" => "combat_dilei_baozha",
            _ => "sheshi_cuihui_mutou",
        };
        self.play_named_at_pos(clip, pos, 55.0, 0.65);
    }

    pub fn play_music_bg(&mut self, clip_name: &str, volume_mult: f32) {
        if self.current_bgm.eq_ignore_ascii_case(clip_name) {
            return;
        }
        self.current_bgm = clip_name.to_owned();
        self.pending.push(AudioCommand::PlayMusicBg {
            clip_name: clip_name.to_owned(),
            volume_mult: volume_mult.clamp(0.0, 1.0),
        });
    }

    pub fn stop_music_bg(&mut self) {
        self.current_bgm.clear();
        self.pending
            .push(AudioCommand::StopMusicBg { fade_secs: None });
    }

    #[allow(dead_code)]
    pub fn stop_music_bg_fade_out(&mut self, secs: f32) {
        self.current_bgm.clear();
        self.pending.push(AudioCommand::StopMusicBg {
            fade_secs: Some(secs.max(0.1)),
        });
    }

    pub fn play_2d(&mut self, clip_name: &str, volume_mult: f32) {
        if clip_name.eq_ignore_ascii_case(SoundEffectMgr::NO_SOUND) {
            return;
        }
        self.pending.push(AudioCommand::Play2d {
            sound_id: -1,
            clip_name: clip_name.to_owned(),
            volume_mult: volume_mult.clamp(0.0, 1.0),
        });
    }

    #[allow(dead_code)]
    pub fn play_id(&mut self, sound_id: i32, configs: Option<&GameConfigs>) {
        let (clip_name, _, vol) = self.resolve_sound_cfg(sound_id, configs);
        if clip_name.is_empty() {
            return;
        }
        self.pending.push(AudioCommand::Play2d {
            sound_id,
            clip_name,
            volume_mult: vol,
        });
    }

    pub fn play_at_pos(&mut self, sound_id: i32, pos: Vec3, configs: Option<&GameConfigs>) {
        let (clip_name, radius, vol) = self.resolve_sound_cfg(sound_id, configs);
        if clip_name.is_empty() {
            return;
        }
        self.pending.push(AudioCommand::PlayAtPos {
            sound_id,
            clip_name,
            pos,
            radius,
            volume_mult: vol,
        });
    }

    pub fn play_named_at_pos(&mut self, clip_name: &str, pos: Vec3, radius: f32, volume_mult: f32) {
        self.pending.push(AudioCommand::PlayAtPos {
            sound_id: -1,
            clip_name: clip_name.to_owned(),
            pos,
            radius,
            volume_mult: volume_mult.clamp(0.0, 1.0),
        });
    }

    #[allow(dead_code)]
    pub fn play_on_target(
        &mut self,
        sound_id: i32,
        clip_override: Option<&str>,
        target: Entity,
        looping: bool,
        configs: Option<&GameConfigs>,
    ) {
        let (cfg_name, radius, vol) = self.resolve_sound_cfg(sound_id, configs);
        let clip_name = clip_override
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or(cfg_name);
        if clip_name.is_empty() {
            return;
        }
        self.pending.push(AudioCommand::PlayOnTarget {
            sound_id,
            clip_name,
            target,
            radius,
            volume_mult: vol,
            looping,
        });
    }

    pub fn stop_play_on_target(&mut self, target: Option<Entity>, sound_id: i32) {
        self.pending
            .push(AudioCommand::StopOnTarget { target, sound_id });
    }

    /// Starts, modulates, or stops a continuous spatial loop (`AudioSink` volume + pitch speed)
    /// attached to `target` under channel `sound_id`.
    pub fn set_loop_on_target(
        &mut self,
        sound_id: i32,
        clip_name: &str,
        target: Entity,
        radius: f32,
        volume_mult: f32,
        pitch: f32,
    ) {
        self.pending.push(AudioCommand::SetLoopOnTarget {
            sound_id,
            clip_name: clip_name.to_owned(),
            target,
            radius,
            volume_mult: volume_mult.clamp(0.0, 1.0),
            pitch: pitch.clamp(0.45, 2.25),
        });
    }

    /// Selects and enqueues a surface-aware footstep clip from `cfg.FootSoundGroundTextureCfg.json`.
    pub fn pick_footstep_sound_id(
        &mut self,
        surface_tex_hint: &str,
        configs: &GameConfigs,
    ) -> i32 {
        let hint_low = surface_tex_hint.to_ascii_lowercase();
        let entry = configs
            .foot_sound_ground_cfgs
            .iter()
            .find(|f| f.tex.to_ascii_lowercase() == hint_low)
            .or_else(|| {
                configs
                    .foot_sound_ground_cfgs
                    .iter()
                    .find(|f| hint_low.contains(&f.tex.to_ascii_lowercase()))
            })
            .or_else(|| configs.foot_sound_ground_cfgs.first());
        let Some(entry) = entry else {
            return -1;
        };
        if entry.sound_ids.is_empty() {
            return -1;
        }
        let idx = self.footstep_cursor % entry.sound_ids.len();
        self.footstep_cursor = self.footstep_cursor.wrapping_add(1);
        entry.sound_ids[idx]
    }

    pub fn play_footstep_for_surface(
        &mut self,
        surface_tex_hint: &str,
        pos: Vec3,
        sprinting: bool,
        dt: f32,
        configs: &GameConfigs,
    ) {
        self.footstep_cd = (self.footstep_cd - dt).max(0.0);
        if self.footstep_cd > 0.0 {
            return;
        }
        self.footstep_cd = if sprinting { 0.31 } else { 0.46 };
        let sound_id = self.pick_footstep_sound_id(surface_tex_hint, configs);
        if sound_id > 0 {
            self.play_at_pos(sound_id, pos, Some(configs));
        } else {
            let clip = if pos.y < SEA_LEVEL_Y + 0.15 {
                "footsteps_move_shui_01"
            } else {
                "footsteps_move_caodi_02"
            };
            self.play_named_at_pos(clip, pos, 28.0, 0.35);
        }
    }
}

/// Registers `AudioManager` / `AudioMgr` systems across Lobby & InGame.
pub struct AudioMgrPlugin;

impl Plugin for AudioMgrPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AudioManager>()
            .add_systems(OnExit(AppState::InGame), cleanup_ingame_audio_system)
            .add_systems(
                Update,
                (
                    drain_net_sounds_system,
                    tick_scene_ambient_sounds_system,
                    tick_audio_manager_system,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                tick_audio_manager_system.run_if(not(in_state(AppState::InGame))),
            );
    }
}

fn cleanup_ingame_audio_system(mut audio: ResMut<AudioManager>) {
    audio.stop_music_bg();
    audio.scene_timers.clear();
}

fn drain_net_sounds_system(
    mut client: ResMut<NetClientState>,
    configs: Res<GameConfigs>,
    mut audio: ResMut<AudioManager>,
) {
    let local_id = client.local_player_id.unwrap_or(0);
    for snd in client.drain_net_sounds() {
        if snd.stop {
            audio.stop_play_on_target(None, snd.sound_id);
            continue;
        }
        // Avoid double-playing own local build/shoot feedback unless initiated remotely.
        if snd.target_player_id != 0 && snd.target_player_id == local_id {
            continue;
        }
        audio.play_at_pos(snd.sound_id, Vec3::from_array(snd.pos), Some(&configs));
    }
}

fn tick_scene_ambient_sounds_system(
    time: Res<Time>,
    configs: Res<GameConfigs>,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    large_scene_opt: Option<Res<LargeSceneManager>>,
    mut audio: ResMut<AudioManager>,
) {
    let Some(scene_name) = large_scene_opt
        .as_deref()
        .and_then(|ls| ls.current_cell_scene.as_deref())
    else {
        return;
    };
    let hour = survival.game_time_hours.rem_euclid(24.0);
    let is_day = !crate::day_night::is_night(hour);
    let dt = time.delta_secs();
    let player_pos = client
        .local_player_state()
        .map_or(Vec3::ZERO, |p| Vec3::from_array(p.pos));

    let triggers: Vec<(i32, i32, f32)> = configs
        .scene_sound_cfgs
        .iter()
        .filter(|s| {
            s.scene_name.eq_ignore_ascii_case(scene_name)
                && (s.day_type == 0
                    || (s.day_type == 1 && is_day)
                    || (s.day_type == 2 && !is_day))
        })
        .take(2)
        .map(|s| (s.id, s.sound_id, s.space_time.max(12.0)))
        .collect();

    for (entry_id, sound_id, space_time) in triggers {
        let timer = audio.scene_timers.entry(entry_id).or_insert(space_time * 0.5);
        *timer -= dt;
        if *timer <= 0.0 {
            *timer = space_time;
            audio.play_at_pos(sound_id, player_pos, Some(&configs));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn tick_audio_manager_system(
    mut commands: Commands,
    time: Res<Time>,
    asset_server: Option<Res<AssetServer>>,
    profile: Res<PlayerProfileSave>,
    mut audio: ResMut<AudioManager>,
    cam_q: Query<&Transform, With<Camera3d>>,
    target_tfs: Query<&GlobalTransform>,
    mut active_q: Query<(Entity, &mut AudioBase, &mut AudioSink)>,
) {
    if !audio.output_enabled {
        audio.pending.clear();
        return;
    }
    let dt = time.delta_secs();
    let now = time.elapsed_secs();
    let listener_pos = cam_q.iter().next().map_or(Vec3::ZERO, |t| t.translation);
    let mut active_sfx_count = active_q.iter().filter(|(_, b, _)| !b.is_bgm).count();
    let cmds = std::mem::take(&mut audio.pending);

    for cmd in cmds {
        match cmd {
            AudioCommand::StopMusicBg { fade_secs } => {
                for (e, mut base, _) in &mut active_q {
                    if !base.is_bgm {
                        continue;
                    }
                    if let Some(fade) = fade_secs {
                        base.fade_out_remaining = Some(fade);
                        base.fade_out_duration = fade;
                    } else {
                        commands.entity(e).try_despawn();
                    }
                }
            }
            AudioCommand::PlayMusicBg {
                clip_name,
                volume_mult,
            } => {
                for (e, base, _) in &active_q {
                    if base.is_bgm {
                        commands.entity(e).try_despawn();
                    }
                }
                let Some(ref assets) = asset_server else {
                    continue;
                };
                if let Some(rel) = audio.resolve_clip_asset_path(&clip_name) {
                    let vol = (volume_mult * profile.music_volume).clamp(0.0, 1.0);
                    let src = audio.get_or_load_source(assets, &rel);
                    commands.spawn((
                        AudioBase {
                            sound_id: -1,
                            clip_name,
                            world_pos: None,
                            target_entity: None,
                            radius: 0.0,
                            base_volume: volume_mult,
                            pitch: 1.0,
                            is_bgm: true,
                            fade_out_remaining: None,
                            fade_out_duration: 0.0,
                        },
                        AudioPlayer::new(src),
                        PlaybackSettings::LOOP.with_volume(Volume::Linear(vol)),
                    ));
                }
            }
            AudioCommand::Play2d {
                sound_id,
                clip_name,
                volume_mult,
            } => {
                let Some(ref assets) = asset_server else {
                    continue;
                };
                if let Some(src) =
                    audio.try_prepare_sfx_source(assets, &clip_name, now, &mut active_sfx_count)
                {
                    let vol = (volume_mult * profile.sfx_volume).clamp(0.0, 1.0);
                    commands.spawn((
                        AudioBase {
                            sound_id,
                            clip_name,
                            world_pos: None,
                            target_entity: None,
                            radius: 0.0,
                            base_volume: volume_mult,
                            pitch: 1.0,
                            is_bgm: false,
                            fade_out_remaining: None,
                            fade_out_duration: 0.0,
                        },
                        AudioPlayer::new(src),
                        PlaybackSettings::DESPAWN.with_volume(Volume::Linear(vol)),
                    ));
                }
            }
            AudioCommand::PlayAtPos {
                sound_id,
                clip_name,
                pos,
                radius,
                volume_mult,
            } => {
                let Some(ref assets) = asset_server else {
                    continue;
                };
                let atten = AudioManager::distance_attenuation(listener_pos.distance(pos), radius);
                let vol = (volume_mult * profile.sfx_volume * atten).clamp(0.0, 1.0);
                if vol <= 0.005 {
                    continue;
                }
                if let Some(src) =
                    audio.try_prepare_sfx_source(assets, &clip_name, now, &mut active_sfx_count)
                {
                    commands.spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        AudioBase {
                            sound_id,
                            clip_name,
                            world_pos: Some(pos),
                            target_entity: None,
                            radius,
                            base_volume: volume_mult,
                            pitch: 1.0,
                            is_bgm: false,
                            fade_out_remaining: None,
                            fade_out_duration: 0.0,
                        },
                        AudioPlayer::new(src),
                        PlaybackSettings::DESPAWN.with_volume(Volume::Linear(vol)),
                    ));
                }
            }
            AudioCommand::PlayOnTarget {
                sound_id,
                clip_name,
                target,
                radius,
                volume_mult,
                looping,
            } => {
                let Some(ref assets) = asset_server else {
                    continue;
                };
                let already = active_q
                    .iter()
                    .any(|(_, b, _)| b.target_entity == Some(target) && b.sound_id == sound_id);
                if already {
                    continue;
                }
                if let Some(rel) = audio.resolve_clip_asset_path(&clip_name) {
                    let pos = target_tfs
                        .get(target)
                        .map(|gt| gt.translation())
                        .unwrap_or(listener_pos);
                    let atten =
                        AudioManager::distance_attenuation(listener_pos.distance(pos), radius);
                    let vol = (volume_mult * profile.sfx_volume * atten).clamp(0.0, 1.0);
                    let settings = if looping {
                        PlaybackSettings::LOOP
                    } else {
                        PlaybackSettings::DESPAWN
                    }
                    .with_volume(Volume::Linear(vol));
                    let src = audio.get_or_load_source(assets, &rel);
                    commands.spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        AudioBase {
                            sound_id,
                            clip_name,
                            world_pos: Some(pos),
                            target_entity: Some(target),
                            radius,
                            base_volume: volume_mult,
                            pitch: 1.0,
                            is_bgm: false,
                            fade_out_remaining: None,
                            fade_out_duration: 0.0,
                        },
                        AudioPlayer::new(src),
                        settings,
                    ));
                }
            }
            AudioCommand::SetLoopOnTarget {
                sound_id,
                clip_name,
                target,
                radius,
                volume_mult,
                pitch,
            } => {
                if volume_mult <= 0.002
                    || clip_name.is_empty()
                    || clip_name.eq_ignore_ascii_case(SoundEffectMgr::NO_SOUND)
                {
                    for (e, base, _) in &active_q {
                        if !base.is_bgm
                            && base.target_entity == Some(target)
                            && base.sound_id == sound_id
                        {
                            commands.entity(e).try_despawn();
                        }
                    }
                    continue;
                }

                let clamped_pitch = pitch.clamp(0.45, 2.25);
                let mut updated_existing = false;
                for (e, mut base, _) in &mut active_q {
                    if !base.is_bgm
                        && base.target_entity == Some(target)
                        && base.sound_id == sound_id
                    {
                        if base.clip_name.eq_ignore_ascii_case(&clip_name) {
                            base.base_volume = volume_mult;
                            base.pitch = clamped_pitch;
                            base.radius = radius;
                            updated_existing = true;
                        } else {
                            commands.entity(e).try_despawn();
                        }
                    }
                }
                if updated_existing {
                    continue;
                }

                let Some(ref assets) = asset_server else {
                    continue;
                };
                if let Some(rel) = audio.resolve_clip_asset_path(&clip_name) {
                    let pos = target_tfs
                        .get(target)
                        .map(|gt| gt.translation())
                        .unwrap_or(listener_pos);
                    let atten =
                        AudioManager::distance_attenuation(listener_pos.distance(pos), radius);
                    let vol = (volume_mult * profile.sfx_volume * atten).clamp(0.0, 1.0);
                    let src = audio.get_or_load_source(assets, &rel);
                    commands.spawn((
                        InGameRoot,
                        DespawnOnExit(AppState::InGame),
                        AudioBase {
                            sound_id,
                            clip_name,
                            world_pos: Some(pos),
                            target_entity: Some(target),
                            radius,
                            base_volume: volume_mult,
                            pitch: clamped_pitch,
                            is_bgm: false,
                            fade_out_remaining: None,
                            fade_out_duration: 0.0,
                        },
                        AudioPlayer::new(src),
                        PlaybackSettings::LOOP
                            .with_volume(Volume::Linear(vol))
                            .with_speed(clamped_pitch),
                    ));
                }
            }
            AudioCommand::StopOnTarget { target, sound_id } => {
                for (e, base, _) in &active_q {
                    if !base.is_bgm
                        && (target.is_none() || base.target_entity == target)
                        && (sound_id < 0 || base.sound_id == sound_id)
                    {
                        commands.entity(e).try_despawn();
                    }
                }
            }
        }
    }

    for (e, mut base, mut sink) in &mut active_q {
        if let Some(target) = base.target_entity {
            if let Ok(gt) = target_tfs.get(target) {
                base.world_pos = Some(gt.translation());
            } else {
                commands.entity(e).try_despawn();
                continue;
            }
        }
        let mut mul = if base.is_bgm {
            profile.music_volume
        } else {
            profile.sfx_volume
        };
        if let Some(pos) = base.world_pos {
            mul *= AudioManager::distance_attenuation(listener_pos.distance(pos), base.radius);
        }
        if let Some(rem) = base.fade_out_remaining.as_mut() {
            *rem -= dt;
            if *rem <= 0.0 {
                commands.entity(e).try_despawn();
                continue;
            }
            mul *= (*rem / base.fade_out_duration.max(0.01)).clamp(0.0, 1.0);
        }
        sink.set_volume(Volume::Linear((base.base_volume * mul).clamp(0.0, 1.0)));
        if !base.is_bgm {
            sink.set_speed(base.pitch.clamp(0.45, 2.25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DecodedOcFile, FootSoundGroundTextureCfgEntry};

    #[test]
    fn scans_audio_resolves_fallback_attenuates_and_cycles_footsteps() {
        let scanned = AudioManager::scan_assets_audio();
        assert!(!scanned.audio_file_index.is_empty());
        assert_eq!(
            scanned.resolve_clip_asset_path("ui_fight").as_deref(),
            Some("audio/ui_dianji.wav")
        );

        let mut custom = AudioManager::from_file_index(HashMap::from([(
            "ui_dianji".to_owned(),
            "audio/ui_dianji.wav".to_owned(),
        )]));
        assert_eq!(
            custom.resolve_clip_asset_path("ui_fight").as_deref(),
            Some("audio/ui_dianji.wav")
        );
        assert!(custom.resolve_clip_asset_path(SoundEffectMgr::NO_SOUND).is_none());

        assert!((AudioManager::distance_attenuation(0.0, 50.0) - 1.0).abs() < 1e-5);
        assert_eq!(AudioManager::distance_attenuation(50.0, 50.0), 0.0);
        assert!(
            AudioManager::distance_attenuation(10.0, 50.0)
                > AudioManager::distance_attenuation(30.0, 50.0)
        );

        let raw = std::fs::read_to_string(
            resolve_assets_root().join("config/cfg.FootSoundGroundTextureCfg.json"),
        )
        .unwrap();
        let file: DecodedOcFile<FootSoundGroundTextureCfgEntry> =
            serde_json::from_str(&raw).unwrap();
        let configs = GameConfigs {
            foot_sound_ground_cfgs: file.records,
            ..default()
        };
        let first = custom.pick_footstep_sound_id("fangkongdong_di_01", &configs);
        let second = custom.pick_footstep_sound_id("fangkongdong_di_01", &configs);
        let third = custom.pick_footstep_sound_id("fangkongdong_di_01", &configs);
        assert_eq!((first, second, third), (2000, 2001, 2002));
    }

    #[test]
    fn disabled_output_clears_pending_commands_without_spawning_audio() {
        let mut app = App::new();
        app.init_resource::<Time<()>>()
            .init_resource::<PlayerProfileSave>()
            .insert_resource(
                AudioManager::from_file_index(HashMap::from([(
                    "ui_dianji".to_owned(),
                    "audio/ui_dianji.wav".to_owned(),
                )]))
                .with_output_enabled(false),
            )
            .add_systems(Update, tick_audio_manager_system);

        {
            let mut mgr = app.world_mut().resource_mut::<AudioManager>();
            SoundEffectMgr::play_common_btn(&mut mgr);
            mgr.play_music_bg("bgm_wenmingchongqi", 0.5);
            assert_eq!(mgr.pending.len(), 2);
        }
        app.update();

        let mgr = app.world().resource::<AudioManager>();
        assert!(mgr.pending.is_empty());
        let mut q = app.world_mut().query::<&AudioBase>();
        assert_eq!(q.iter(app.world()).count(), 0);
    }
}
