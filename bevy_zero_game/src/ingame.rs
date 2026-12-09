//! Phase 3 networked `InGame` survival vertical slice:
//! - Streams real exported `lite4.0.apk` terrain chunks (`a-55..d-02`) via [`TerrainColliderGrid`]
//! - Replicates up to 100 players/bots over real island elevation and placed buildings
//! - Supports resource gathering (trees, ore boulders, crates), grid/socket building placement
//!   (`diji_lv1..gongzuotai_lv1`), tier upgrades (`Lv.1..Lv.4`), hinged doors (`[E]`), crafting
//!   (`[Tab]`), and hitscan combat + VFX tracers (`Pure Bevy 0.20`).

use std::collections::HashMap;

use bevy::camera::ClearColorConfig;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::system::SystemParam;
use bevy::gltf::Gltf;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::Button;

use crate::actor_rig::{
    AnimState, BoundActorRole, BoundAnimationSet, CharacterAnimDriver, UsesBakedGltfAnim,
    animate_bip001_rigs, apply_character_skin_and_hair_tints, bind_native_character_animations,
    bind_rigid_character_hair, build_gltf_animation_set, drive_native_character_animations,
    find_hand_socket_entity, pick_clip_for_state, retarget_native_character_parts,
    select_weapon_prop, spawn_modular_character_from_profile,
};
use crate::battle::BattleLoadingSet;
use crate::builder_manager::{BuildPartCatalog, BuilderManagerState, evaluate_build_placement};
use crate::config::{AssetManifest, BaseSaveData, GameConfigs, KeybindProfile, PlayerProfileSave};
use crate::net::protocol::{
    BTN_AIM, BTN_ATTACK, BTN_CROUCH, BTN_HAS_GUN, BTN_JUMP, BTN_MELEE, BTN_PRONE, BTN_RELOAD,
    BTN_SPRINT, MAX_PLAYERS, OP_CONSUME_BANDAGE, OP_ENTER_EXIT_VEHICLE, OP_HIT_ENEMY,
    OP_LOOT_DROP, OP_PLACE_BUILD, OP_REFUEL_OR_TOGGLE_POWER, OP_ROTATE_BUILD, OP_TOGGLE_DOOR,
    OP_UPGRADE_BUILD,
};
use crate::net::transport::{NetClientState, NetServerHandle};
use crate::states::{AppState, InGameRoot};
use crate::survival::{HotbarItem, SurvivalSessionState, apply_structure_tier_and_door_pose};
use crate::world_physics::{
    BuildPieceKind, EnemyKind, ReplicatedEnemy, ReplicatedResourceNode, SEA_LEVEL_Y,
    TerrainColliderGrid, VehicleKind, WATER_SWIM_DEPTH, WorldHitTarget,
    generate_default_resource_nodes, raycast_vehicles, raycast_world, water_depth_at,
};

const NODE_RENDER_RADIUS: f32 = 12_000.0;

#[derive(Component)]
pub(crate) struct LocalArenaAvatar;

#[derive(Component)]
pub(crate) struct LocalArenaWeaponMount {
    prop_idx: usize,
}

/// Authoritative intra-frame simulation schedule ordering for `InGame`.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum InGameSimSet {
    Input,
    PlayerControl,
    Animation,
    Camera,
}

pub(crate) type ArenaFollowCamera = crate::third_person_camera::VThirdPersonCamera;

#[derive(Component)]
struct SpawnedResourceVisual {
    id: u16,
    depleted: bool,
}

#[derive(Component)]
struct SpawnedStructureVisual {
    id: u32,
    tier: u8,
    is_open: bool,
    synced: bool,
}

#[derive(Component, Default)]
struct BuildGhostPreview {
    current_kind: Option<BuildPieceKind>,
    applied_valid: Option<bool>,
    skinned: bool,
}

#[derive(Component)]
struct TracerFx {
    ttl: f32,
}

#[derive(Component)]
struct ParticleBurstFx {
    vel: Vec3,
    ttl: f32,
    max_ttl: f32,
}

#[derive(Component)]
pub(crate) struct SpawnedEnemyVisual {
    pub(crate) id: u16,
    pub(crate) kind: EnemyKind,
    was_dead: bool,
    was_attacking: bool,
    vfx_cd: f32,
    gltf_handle: Handle<Gltf>,
    anim_bound: bool,
}

#[derive(Component)]
struct SpawnedLootVisual {
    id: u16,
    base_y: f32,
}

#[derive(Resource)]
#[allow(dead_code)]
pub(crate) struct ArenaSharedAssets {
    pub(crate) peer_mesh: Handle<Mesh>,
    pub(crate) bot_mat: Handle<StandardMaterial>,
    pub(crate) human_mat: Handle<StandardMaterial>,
    ghost_mat_ok: Handle<StandardMaterial>,
    ghost_mat_bad: Handle<StandardMaterial>,
    pub(crate) tracer_mesh: Handle<Mesh>,
    pub(crate) tracer_mat: Handle<StandardMaterial>,
    pub(crate) particle_mesh: Handle<Mesh>,
    pub(crate) spark_mat: Handle<StandardMaterial>,
    pub(crate) chip_mat: Handle<StandardMaterial>,
    pub(crate) blood_mat: Handle<StandardMaterial>,
    pub(crate) electric_mat: Handle<StandardMaterial>,
    pub(crate) base_nodes: Vec<ReplicatedResourceNode>,
    _pinned_node_scenes: [Handle<WorldAsset>; 4],
}

#[derive(Component)]
pub(crate) struct SpawnedVehicleVisual {
    pub(crate) id: u16,
    pub(crate) kind: crate::world_physics::VehicleKind,
    rotor_phase: f32,
    engine_sfx_cd: f32,
    was_driven: bool,
}

/// Registers the Phase 3 & 4 playable island arena, terrain streamer, AI enemies/bosses,
/// turrets, loot drops, spatial audio, and net sync.
pub struct InGamePlugin;

impl Plugin for InGamePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SurvivalSessionState>()
            .add_systems(OnEnter(AppState::LoadingScene), enter_ingame_arena)
            .add_systems(OnEnter(AppState::InGame), start_battle_play)
            .add_systems(OnExit(AppState::InGame), exit_ingame_arena)
            .add_systems(OnEnter(AppState::MainLobby), (
                crate::states::despawn_roots_with::<InGameRoot>, cleanup_arena_resources,
            ))
            .add_systems(OnEnter(AppState::LoginLobby), (
                crate::states::despawn_roots_with::<InGameRoot>, cleanup_arena_resources,
            ))
            .add_systems(Update, (
                sync_resource_nodes_system,
                sync_replicated_structures_system,
                sync_replicated_enemies_system,
                bind_and_drive_enemy_anims_system,
                sync_replicated_loot_drops_system,
                sync_replicated_vehicles_system,
                sync_ingame_weapon_socket,
                reconcile_local_avatar_system,
                bind_native_character_animations,
                retarget_native_character_parts,
                bind_rigid_character_hair,
                apply_character_skin_and_hair_tints,
            ).chain().in_set(BattleLoadingSet::PrepareWorld)
                .run_if(in_state(AppState::LoadingScene)))
            .configure_sets(
                Update,
                (
                    InGameSimSet::Input,
                    InGameSimSet::PlayerControl,
                    InGameSimSet::Animation,
                    InGameSimSet::Camera,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                (
                    handle_ingame_hotkeys_and_actions,
                    animate_ocean_water_system,
                    sync_resource_nodes_system,
                    sync_replicated_structures_system,
                    sync_replicated_enemies_system,
                    bind_and_drive_enemy_anims_system,
                    sync_replicated_loot_drops_system,
                    sync_replicated_vehicles_system,
                    sync_ingame_weapon_socket,
                )
                    .chain()
                    .in_set(InGameSimSet::Input)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                (
                    reconcile_local_avatar_system,
                    bind_native_character_animations,
                    retarget_native_character_parts,
                    bind_rigid_character_hair,
                    drive_native_character_animations,
                    apply_character_skin_and_hair_tints,
                    animate_bip001_rigs,
                    update_build_ghost_and_tracers,
                )
                    .chain()
                    .in_set(InGameSimSet::Animation)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                arena_camera_controller_system
                    .in_set(InGameSimSet::Camera)
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

#[derive(SystemParam)]
struct ArenaEnterCtx<'w> {
    manifest: Res<'w, AssetManifest>,
    profile: Res<'w, PlayerProfileSave>,
    configs: Res<'w, GameConfigs>,
    war_choice: Res<'w, crate::war_choice::WarChoiceState>,
    client: Res<'w, NetClientState>,
    asset_server: Res<'w, AssetServer>,
    survival: ResMut<'w, SurvivalSessionState>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    easy_water_mats: ResMut<'w, Assets<crate::game_shaders::EasyWaterMaterial>>,
    server_opt: Option<ResMut<'w, NetServerHandle>>,
}

fn enter_ingame_arena(mut commands: Commands, mut ctx: ArenaEnterCtx) {
    *ctx.survival = SurvivalSessionState::default();
    if let Some(battle) = &ctx.war_choice.selected_battle {
        ctx.survival.craft_mode = match battle.game_mode {
            13 | 14 => crate::crafting::CraftMode::Civilization,
            15 | 16 => crate::crafting::CraftMode::Firepower,
            18 => crate::crafting::CraftMode::Nostalgia,
            _ => crate::crafting::CraftMode::Island,
        };
        ctx.survival.battle_mode = if battle.game_mode == 9 { 9 } else { 0 };
    }
    if let Some(ref mut srv) = ctx.server_opt
        && srv.world.structures.is_empty()
        && let Some(saved) = BaseSaveData::load_from_disk(
            &srv.world
                .saved_base_path(ctx.client.local_player_id.unwrap_or(1)),
        )
    {
        let expected_owner = crate::config::LocalRoleKey {
            account_name: ctx.profile.account_name.clone(),
            server_id: srv.world.storage_server_id,
        };
        ctx.survival.status_banner = if saved.owner_key.as_ref() != Some(&expected_owner) {
            "Saved base owner does not match the active account/server".to_owned()
        } else {
            match srv.world.import_saved_base(&saved) {
                Ok(()) => format!("Restored saved base ({} buildings)", saved.structures.len()),
                Err(error) => format!("Base restore failed: {error}"),
            }
        };
        ctx.survival.status_banner_secs = 4.0;
    }
    let terrain = TerrainColliderGrid::load_default();
    let base_nodes = generate_default_resource_nodes(&terrain);
    let spawn_ground = terrain.ground_y(0.0, 0.0);

    let ghost_mesh = ctx.meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let ghost_mat_ok = ctx.materials.add(StandardMaterial {
        base_color: Color::srgba(0.18, 0.88, 0.42, 0.42),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });
    let ghost_mat_bad = ctx.materials.add(StandardMaterial {
        base_color: Color::srgba(0.92, 0.24, 0.22, 0.42),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });
    info!(
        "Baked {} terrain triangles across island chunks for pure-Bevy physics",
        terrain.triangle_count()
    );

    commands.insert_resource(ArenaSharedAssets {
        peer_mesh: ctx.meshes.add(Capsule3d::new(0.34, 1.05)),
        bot_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(0.28, 0.72, 0.94),
            perceptual_roughness: 0.65,
            ..default()
        }),
        human_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(0.95, 0.64, 0.24),
            perceptual_roughness: 0.55,
            ..default()
        }),
        ghost_mat_ok: ghost_mat_ok.clone(),
        ghost_mat_bad,
        tracer_mesh: ctx.meshes.add(Cuboid::new(0.05, 0.05, 1.0)),
        tracer_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.85, 0.35),
            emissive: LinearRgba::rgb(2.2, 1.5, 0.4),
            unlit: true,
            ..default()
        }),
        particle_mesh: ctx.meshes.add(Cuboid::new(0.11, 0.11, 0.11)),
        spark_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.72, 0.22),
            emissive: LinearRgba::rgb(2.8, 1.4, 0.2),
            unlit: true,
            ..default()
        }),
        chip_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(0.58, 0.44, 0.30),
            perceptual_roughness: 0.85,
            ..default()
        }),
        blood_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(0.82, 0.12, 0.12),
            emissive: LinearRgba::rgb(0.8, 0.05, 0.05),
            perceptual_roughness: 0.5,
            ..default()
        }),
        electric_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgb(0.28, 0.92, 1.0),
            emissive: LinearRgba::rgb(0.6, 2.8, 4.2),
            unlit: true,
            ..default()
        }),
        base_nodes,
        _pinned_node_scenes: [
            ctx.asset_server.load(format!(
                "{}#Scene0",
                crate::world_physics::ResourceNodeKind::PineTree.glb_asset_path()
            )),
            ctx.asset_server.load(format!(
                "{}#Scene0",
                crate::world_physics::ResourceNodeKind::PalmTree.glb_asset_path()
            )),
            ctx.asset_server.load(format!(
                "{}#Scene0",
                crate::world_physics::ResourceNodeKind::OreBoulder.glb_asset_path()
            )),
            ctx.asset_server.load(format!(
                "{}#Scene0",
                crate::world_physics::ResourceNodeKind::SupplyCrate.glb_asset_path()
            )),
        ],
    });
    let static_prop_tank_y = terrain.ground_y(28.5, -14.0).max(SEA_LEVEL_Y + 0.35);
    commands.insert_resource(terrain);

    let rig = ArenaFollowCamera::new(
        Vec3::new(
            0.42 * 0.15_f32.cos(),
            spawn_ground + 1.68,
            -0.42 * 0.15_f32.sin(),
        ),
        0.15,
        0.22,
        4.8,
    );
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        Camera3d::default(),
        SpatialListener::new(1.8),
        Camera {
            order: -1,
            clear_color: ClearColorConfig::Custom(Color::srgb(0.46, 0.72, 0.94)),
            ..default()
        },
        DistanceFog {
            color: Color::srgba(0.62, 0.80, 0.95, 1.0),
            falloff: FogFalloff::Linear {
                start: 900.0,
                end: 3200.0,
            },
            ..default()
        },
        Tonemapping::TonyMcMapface,
        Transform::from_xyz(0.0, spawn_ground + 4.0, 6.0).looking_at(rig.focus, Vec3::Y),
        rig,
    ));

    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        DirectionalLight {
            illuminance: 16_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(24.0, 48.0, 18.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Island coastal ocean water plane at SEA_LEVEL_Y + EasyWater WESL shader.
    let ocean_mesh = ctx
        .meshes
        .add(Plane3d::default().mesh().size(12000.0, 12000.0));
    let ocean_mat = ctx
        .easy_water_mats
        .add(crate::game_shaders::EasyWaterMaterial::default());
    commands.spawn((
        InGameRoot,
        OceanWaterSurface,
        DespawnOnExit(AppState::InGame),
        Name::new("IslandOceanPlane"),
        Mesh3d(ocean_mesh),
        MeshMaterial3d(ocean_mat),
        Transform::from_xyz(0.0, SEA_LEVEL_Y, 0.0),
    ));

    // Static non-drivable `project_tanke_01` scene landmark prop (`sceneprefab/project_tanke_01.ab`),
    // rotated upright (-90° X) and strictly lacking `SpawnedVehicleVisual` / `ReplicatedVehicle`.
    let prop_tank_h: Handle<WorldAsset> = ctx.asset_server.load("models/project_tanke_01.glb#Scene0");
    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            Name::new("StaticProp_project_tanke_01"),
            Visibility::default(),
            Transform::from_xyz(28.5, static_prop_tank_y, -14.0)
                .with_rotation(Quat::from_rotation_y(0.42))
                .with_scale(Vec3::splat(0.68)),
        ))
        .with_children(|parent| {
            parent.spawn((
                InGameRoot,
                WorldAssetRoot(prop_tank_h),
                Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)),
            ));
        });

    // Real 3D GLB build hologram ghost root (populated dynamically per `BuildPieceKind`).
    let _ = ghost_mesh;
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        BuildGhostPreview::default(),
        Name::new("BuildGhostPreview"),
        Visibility::Hidden,
        Transform::from_xyz(0.0, spawn_ground, 0.0),
    ));

    // Customized modular survivor avatar (`PlayerProfileSave`): body + head + gloves + shoes + hair.
    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            LocalArenaAvatar,
            crate::player_controller::BasePlayerController::new_local(1),
            crate::player_controller::PlayerController::default(),
            CharacterAnimDriver {
                sex_male: ctx.profile.sex_male,
                ..default()
            },
            UsesBakedGltfAnim,
            Name::new("LocalPlayerAvatar"),
            Visibility::default(),
            Transform::from_xyz(0.0, spawn_ground, 0.0),
        ))
        .with_children(|parent| {
            spawn_modular_character_from_profile(
                parent,
                &ctx.asset_server,
                &ctx.manifest,
                &ctx.configs,
                &ctx.profile,
            );
        });
}

fn start_battle_play(
    mut cameras: Query<&mut Camera, With<ArenaFollowCamera>>,
    profile: Res<PlayerProfileSave>,
    mut client: ResMut<NetClientState>,
    mut audio: ResMut<crate::audio_mgr::AudioManager>,
    alert_mgr: Option<ResMut<crate::ui::alert_box::AlertMgr>>,
) {
    if let Some(mut am) = alert_mgr {
        am.clear();
    }
    for mut camera in &mut cameras {
        camera.order = 0;
    }
    client.send_player_sex(profile.sex_male);
    if profile.music_volume > 0.01 {
        audio.play_music_bg("bgm_wenmingchongqi", 0.28);
    }
}

fn exit_ingame_arena(commands: Commands, mut client: ResMut<NetClientState>) {
    client.disconnect();
    cleanup_arena_resources(commands);
}

fn cleanup_arena_resources(mut commands: Commands) {
    commands.remove_resource::<ArenaSharedAssets>();
    commands.remove_resource::<TerrainColliderGrid>();
}

#[derive(Component)]
struct OceanWaterSurface;

fn animate_ocean_water_system(
    time: Res<Time>,
    mut ocean_q: Query<&mut Transform, With<OceanWaterSurface>>,
) {
    let wave = (time.elapsed_secs() * 1.4).sin() * 0.06;
    for mut tf in &mut ocean_q {
        tf.translation.y = SEA_LEVEL_Y + wave;
    }
}

#[derive(SystemParam)]
struct InGameInputCtx<'w> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_btn: Res<'w, ButtonInput<MouseButton>>,
    manifest: Res<'w, AssetManifest>,
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, PlayerProfileSave>,
    audio: ResMut<'w, crate::audio_mgr::AudioManager>,
    fx: ResMut<'w, crate::effect_mgr::EffectMgr>,
    build_mgr_opt: Option<Res<'w, crate::builder_manager::BuildManager>>,
    survival: ResMut<'w, SurvivalSessionState>,
    builder_opt: Option<ResMut<'w, BuilderManagerState>>,
    catalog_opt: Option<Res<'w, BuildPartCatalog>>,
    battle_map_opt: Option<ResMut<'w, crate::ui::battle_map::BattleMapState>>,
    client: ResMut<'w, NetClientState>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
    server_opt: Option<ResMut<'w, NetServerHandle>>,
    gm_panel_opt: Option<Res<'w, crate::ui::gm_panel::GmPanelState>>,
    veh_pred_opt: Option<ResMut<'w, crate::vehicle_monitor::LocalVehiclePrediction>>,
    next_state: ResMut<'w, NextState<AppState>>,
}

type LocalAvatarQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static Transform,
        Option<&'static crate::player_controller::PlayerController>,
    ),
    (With<LocalArenaAvatar>, Without<ArenaFollowCamera>),
>;

#[allow(clippy::too_many_arguments)]
fn handle_ingame_hotkeys_and_actions(
    mut commands: Commands,
    mut ctx: InGameInputCtx,
    gun_opt: Option<Res<crate::weapons::ActiveGunController>>,
    cam_q: Query<&Transform, With<ArenaFollowCamera>>,
    avatar_q: LocalAvatarQuery,
    ui_hovered_q: Query<&Hovered, With<Button>>,
) {
    let dt = ctx.time.delta_secs();
    ctx.survival.attack_cooldown = (ctx.survival.attack_cooldown - dt).max(0.0);
    ctx.survival.hit_marker_secs = (ctx.survival.hit_marker_secs - dt).max(0.0);
    if ctx.survival.status_banner_secs > 0.0 {
        ctx.survival.status_banner_secs = (ctx.survival.status_banner_secs - dt).max(0.0);
        if ctx.survival.status_banner_secs <= 0.0 {
            ctx.survival.status_banner.clear();
        }
    }
    ctx.survival.base_power_pct = ctx.client.base_power_pct;
    let any_ui_hovered = ui_hovered_q.iter().any(|h| h.get());

    let k_interact = KeybindProfile::keycode(&ctx.profile.keybinds.interact_key);
    let k_rotate = KeybindProfile::keycode(&ctx.profile.keybinds.rotate_key);
    let k_upgrade = KeybindProfile::keycode(&ctx.profile.keybinds.upgrade_key);
    let k_craft = KeybindProfile::keycode(&ctx.profile.keybinds.craft_key);
    let k_heal = KeybindProfile::keycode(&ctx.profile.keybinds.heal_key);
    let k_turret = KeybindProfile::keycode(&ctx.profile.keybinds.turret_key);
    let k_generator = KeybindProfile::keycode(&ctx.profile.keybinds.generator_key);
    let k_save = KeybindProfile::keycode(&ctx.profile.keybinds.save_base_key);

    if ctx.keys.just_pressed(k_craft) || ctx.keys.just_pressed(KeyCode::Tab) {
        if ctx.survival.craft_menu_open
            && ctx.survival.bag_build_tab != crate::survival::BagBuildTab::Craft
        {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Craft;
        } else {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Craft;
            ctx.survival.craft_menu_open = !ctx.survival.craft_menu_open;
        }
    }
    if ctx.keys.just_pressed(KeyCode::KeyI) && k_craft != KeyCode::KeyI {
        if ctx.survival.craft_menu_open
            && ctx.survival.bag_build_tab != crate::survival::BagBuildTab::Bag
        {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Bag;
        } else {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Bag;
            ctx.survival.craft_menu_open = !ctx.survival.craft_menu_open;
        }
    }
    if ctx.gm_panel_opt.as_deref().is_some_and(|g| g.open) {
        return;
    }
    if ctx.keys.just_pressed(KeyCode::Escape) {
        if ctx.survival.map_open
            || ctx.battle_map_opt.as_deref().is_some_and(|m| m.open)
        {
            ctx.survival.map_open = false;
            if let Some(ref mut map_state) = ctx.battle_map_opt {
                map_state.open = false;
                map_state.mark_palette_open = false;
            }
        } else if ctx.survival.craft_menu_open {
            ctx.survival.craft_menu_open = false;
        } else if ctx.survival.build_mode || ctx.survival.custom_build_override.is_some() {
            ctx.survival.exit_build_mode();
            if let Some(ref mut b) = ctx.builder_opt {
                b.build_bar_expanded = false;
            }
        } else {
            ctx.next_state.set_if_different(AppState::MainLobby);
        }
        return;
    }
    if ctx.keys.just_pressed(k_save)
        && let Some(srv) = ctx.server_opt.as_deref()
    {
        let owner = ctx.client.local_player_id.unwrap_or(1);
        let save = srv.world.export_saved_base(owner);
        ctx.survival.status_banner = match save.save_atomic(&srv.world.saved_base_path(owner)) {
            Ok(()) => format!("Saved base ({} structures)", save.structures.len()),
            Err(e) => format!("Base save failed: {e}"),
        };
        ctx.survival.status_banner_secs = 3.5;
    }

    // Dedicated Build-Mode toggle `[V]` + `[1..7]` quick-slots or `[1..4]` build categories.
    if ctx.keys.just_pressed(KeyCode::KeyV) {
        ctx.survival.toggle_build_mode();
        if let Some(ref mut b) = ctx.builder_opt {
            b.build_bar_expanded = ctx.survival.build_mode;
        }
    }
    let slot_keys = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
    ];
    for (idx, k) in slot_keys.iter().enumerate() {
        if ctx.keys.just_pressed(*k) {
            ctx.survival.custom_build_override = None;
            if ctx.survival.build_mode {
                if idx < HotbarItem::BUILD_CATEGORY_PIECES.len() {
                    let pair = HotbarItem::BUILD_CATEGORY_PIECES[idx];
                    ctx.survival.active_build_cat = idx;
                    ctx.survival.active_build_piece = if ctx.survival.active_build_piece == pair[0] {
                        pair[1]
                    } else {
                        pair[0]
                    };
                }
            } else {
                ctx.survival.active_slot = idx;
            }
        }
    }
    if (ctx.survival.build_mode || ctx.survival.custom_build_override.is_some())
        && ctx.mouse_btn.just_pressed(MouseButton::Right)
    {
        ctx.survival.exit_build_mode();
        if let Some(ref mut b) = ctx.builder_opt {
            b.build_bar_expanded = false;
        }
    }
    if ctx.keys.just_pressed(k_turret) {
        ctx.survival.custom_build_override = match ctx.survival.custom_build_override {
            Some(BuildPieceKind::Turret) => Some(BuildPieceKind::ElectricTurret),
            Some(BuildPieceKind::ElectricTurret) => None,
            _ => Some(BuildPieceKind::Turret),
        };
    }
    if ctx.keys.just_pressed(k_generator) {
        ctx.survival.custom_build_override = match ctx.survival.custom_build_override {
            Some(BuildPieceKind::Generator) => Some(BuildPieceKind::Battery),
            Some(BuildPieceKind::Battery) => None,
            _ => Some(BuildPieceKind::Generator),
        };
    }
    if ctx.keys.just_pressed(k_rotate) {
        let delta = match ctx.survival.active_item() {
            HotbarItem::Build(kind) => ctx
                .catalog_opt
                .as_deref()
                .map_or(1, |c| c.rot_step_delta(kind)),
            _ => 1,
        };
        ctx.survival.build_rot_steps = (ctx.survival.build_rot_steps + delta) & 3;
        if !matches!(ctx.survival.active_item(), HotbarItem::Build(_))
            && let Some(sid) = ctx.survival.aimed_structure_id
            && let Some(st) = ctx.client.structures.get(&sid)
            && ctx
                .catalog_opt
                .as_deref()
                .is_none_or(|c| c.can_rotate_after_build(st.kind))
        {
            ctx.client
                .send_world_op(OP_ROTATE_BUILD, sid, 0, 0, Vec3::ZERO);
        }
    }
    if ctx.keys.just_pressed(k_heal) {
        ctx.client
            .send_world_op(OP_CONSUME_BANDAGE, 0, 0, 0, Vec3::ZERO);
        if ctx.client.bandages > 0 && ctx.client.hp < 100 {
            ctx.audio.play_2d("bag_yaoping", 0.85);
            let cur_p = ctx
                .client
                .local_player_state()
                .map(|p| Vec3::from_array(p.pos))
                .unwrap_or(Vec3::ZERO);
            ctx.fx
                .play_effect_at_world_pos(16, cur_p + Vec3::Y * 1.0, 0.0, Some(&ctx.configs));
        }
    }

    // Determine active hand prop matching [1] Rifle / [2] Axe / [3] Knife / [4-0] Building Hammer.
    ctx.survival.equipped_prop_override = match ctx.survival.active_item() {
        HotbarItem::Rifle => Some(
            gun_opt
                .as_deref()
                .and_then(|g| g.current_preset())
                .and_then(|p| p.prop_idx)
                .unwrap_or(ctx.profile.equipped_prop_idx),
        ),
        HotbarItem::Hatchet => ctx.manifest.props.iter().position(|p| p.name == "wq_shifu"),
        HotbarItem::Knife => ctx
            .manifest
            .props
            .iter()
            .position(|p| p.name.contains("bishou")),
        HotbarItem::Build(_) => ctx
            .manifest
            .props
            .iter()
            .position(|p| p.name == "wq_jianzaochui")
            .or(Some(ctx.profile.equipped_prop_idx)),
        HotbarItem::QuickItem(_) | HotbarItem::Empty => None,
    };

    let local_pid = ctx.client.local_player_id.unwrap_or(0);
    let driving_v = ctx
        .client
        .vehicles
        .values()
        .find(|v| local_pid != 0 && v.driver_id == local_pid)
        .cloned();
    if let Some(ref dv) = driving_v {
        ctx.survival.driving_vehicle_id = dv.id;
        ctx.survival.active_vehicle_kind = Some(dv.kind);
        ctx.survival.active_vehicle_fuel_pct = dv.fuel_pct();
        ctx.survival.active_vehicle_hp = dv.hp;
        ctx.survival.active_vehicle_max_hp = dv.max_hp;
    } else {
        ctx.survival.driving_vehicle_id = 0;
        ctx.survival.active_vehicle_kind = None;
        ctx.survival.active_vehicle_speed = 0.0;
    }

    // Stream WASD + Sprint + Jump/Posture/Aim/Weapon flags + Yaw over UDP 30Hz input packet.
    let (cam_tf_opt, cam_fwd, cam_right) = if let Ok(cam_tf) = cam_q.single() {
        (
            Some(*cam_tf),
            Vec3::new(cam_tf.forward().x, 0.0, cam_tf.forward().z).normalize_or_zero(),
            Vec3::new(cam_tf.right().x, 0.0, cam_tf.right().z).normalize_or_zero(),
        )
    } else {
        (None, Vec3::NEG_Z, Vec3::X)
    };

    let (av_pos_opt, pc_crouch, pc_prone, pc_aiming, pc_reloading) = match avatar_q.single() {
        Ok((av_tf, pc_opt)) => (
            Some(av_tf.translation),
            pc_opt.is_some_and(|p| p.crouch_toggled),
            pc_opt.is_some_and(|p| p.prone_toggled),
            pc_opt.is_some_and(|p| p.aiming),
            pc_opt.is_some_and(|p| p.reloading),
        ),
        Err(_) => (None, false, false, false, false),
    };

    let modal_open = ctx.survival.craft_menu_open
        || ctx.survival.map_open
        || ctx.gm_panel_opt.as_deref().is_some_and(|g| g.open);
    let sprinting = ctx.keys.pressed(KeyCode::ShiftLeft) || ctx.keys.pressed(KeyCode::ShiftRight);
    let active_item = ctx.survival.active_item();
    let has_gun = active_item == HotbarItem::Rifle;
    let is_melee = matches!(active_item, HotbarItem::Hatchet | HotbarItem::Knife);
    let mut buttons = 0_u16;
    if ctx.mouse_btn.pressed(MouseButton::Left) && !modal_open && !any_ui_hovered {
        buttons |= BTN_ATTACK;
    }
    if sprinting {
        buttons |= BTN_SPRINT;
    }
    if pc_crouch || (ctx.survival.in_water && !modal_open && ctx.keys.pressed(KeyCode::ControlLeft))
    {
        buttons |= BTN_CROUCH;
    }
    if pc_prone {
        buttons |= BTN_PRONE;
    }
    if pc_aiming && has_gun {
        buttons |= BTN_AIM;
    }
    if pc_reloading && has_gun {
        buttons |= BTN_RELOAD;
    }
    if has_gun {
        buttons |= BTN_HAS_GUN;
    }
    if is_melee {
        buttons |= BTN_MELEE;
    }

    let (wish_xz, yaw) = if let Some(ref dv) = driving_v {
        let mut throttle = 0.0_f32;
        let mut steer = 0.0_f32;
        let mut ascend = false;
        let mut descend = false;
        if !modal_open {
            if ctx.keys.pressed(KeyCode::KeyW) {
                throttle += 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyS) {
                throttle -= 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyD) {
                steer += 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyA) {
                steer -= 1.0;
            }
            if ctx.keys.pressed(KeyCode::Space) {
                buttons |= BTN_JUMP;
                ascend = true;
            }
            if ctx.keys.pressed(KeyCode::ControlLeft) || ctx.keys.pressed(KeyCode::KeyC) {
                buttons |= BTN_CROUCH;
                descend = true;
            }
        }
        if let Some(ref mut pred) = ctx.veh_pred_opt {
            pred.input = crate::world_physics::VehicleDriveInput {
                throttle,
                steer,
                ascend,
                descend,
                boost: sprinting,
            };
        }
        ctx.survival.active_vehicle_speed =
            (throttle.abs() * dv.kind.max_speed()) * if sprinting { 1.32 } else { 1.0 };
        (Vec2::new(steer, throttle), dv.yaw)
    } else {
        if let Some(ref mut pred) = ctx.veh_pred_opt {
            pred.input = crate::world_physics::VehicleDriveInput::default();
        }
        let mut wish = Vec3::ZERO;
        if !modal_open {
            if ctx.keys.pressed(KeyCode::KeyW) {
                wish += cam_fwd;
            }
            if ctx.keys.pressed(KeyCode::KeyS) {
                wish -= cam_fwd;
            }
            if ctx.keys.pressed(KeyCode::KeyD) {
                wish += cam_right;
            }
            if ctx.keys.pressed(KeyCode::KeyA) {
                wish -= cam_right;
            }
            if ctx.keys.just_pressed(KeyCode::Space) {
                buttons |= BTN_JUMP;
            }
        }
        let raw_xz = Vec2::new(wish.x, wish.z).normalize_or_zero();
        let w_xz = if pc_aiming && has_gun {
            raw_xz * 0.62
        } else {
            raw_xz
        };
        let y = if (pc_aiming || (buttons & BTN_ATTACK != 0)) && has_gun {
            cam_fwd.x.atan2(cam_fwd.z)
        } else if w_xz.length_squared() > 0.01 {
            w_xz.x.atan2(w_xz.y)
        } else {
            cam_fwd.x.atan2(cam_fwd.z)
        };
        (w_xz, y)
    };
    ctx.client.send_input([wish_xz.x, wish_xz.y], yaw, buttons);

    let player_pos = if let Some(av_pos) = av_pos_opt {
        let depth = water_depth_at(av_pos);
        ctx.survival.water_depth = depth;
        ctx.survival.in_water = depth > WATER_SWIM_DEPTH;
        ctx.survival.underwater = depth > WATER_SWIM_DEPTH + 0.55;
        if ctx.survival.underwater {
            ctx.survival.oxygen = (ctx.survival.oxygen - dt * 10.0).max(0.0);
        } else {
            ctx.survival.oxygen = (ctx.survival.oxygen + dt * 22.0).min(100.0);
        }
        ctx.survival.game_time_hours = (ctx.survival.game_time_hours + dt * 0.08) % 24.0;
        ctx.survival.hunger = (ctx.survival.hunger - dt * 0.04).max(0.0);
        ctx.survival.thirst = (ctx.survival.thirst - dt * 0.06).max(0.0);
        ctx.survival.nearby_workbenches = ctx
            .client
            .structures
            .values()
            .filter(|s| {
                s.kind == BuildPieceKind::Workbench
                    && s.hp > 0
                    && s.pos.distance_squared(av_pos) <= 4.5 * 4.5
            })
            .map(|s| crate::crafting::WorkbenchAccess {
                facility_id: i64::from(s.id),
                kind: 1,
                level: i32::from(s.tier),
            })
            .collect();
        av_pos
    } else {
        Vec3::ZERO
    };

    if wish_xz.length_squared() > 0.01 {
        let surface_hint = if ctx.survival.in_water {
            "shui"
        } else if player_pos.y < 1.2 {
            "shatan"
        } else {
            "caodi"
        };
        ctx.audio.play_footstep_for_surface(
            surface_hint,
            player_pos,
            sprinting,
            dt,
            &ctx.configs,
        );
    }

    let Some(terrain) = ctx.terrain_opt.as_deref() else {
        return;
    };
    let Some(shared) = ctx.shared_opt.as_deref() else {
        return;
    };
    if let Some(chunk) = terrain.chunk_name_at(player_pos.x, player_pos.z) {
        ctx.survival.active_chunk = chunk.to_owned();
    }

    // Check proximity vehicles, loot drops, and power generators (`[F]` Interact).
    let near_drop = ctx
        .client
        .loot_drops
        .values()
        .filter(|d| d.pos.distance(player_pos) <= 4.6)
        .min_by(|a, b| {
            a.pos
                .distance_squared(player_pos)
                .total_cmp(&b.pos.distance_squared(player_pos))
        })
        .cloned();
    let near_vehicle = ctx
        .client
        .vehicles
        .values()
        .filter(|v| v.driver_id == 0 && v.hp > 0 && v.pos.distance(player_pos) <= 7.5)
        .min_by(|a, b| {
            a.pos
                .distance_squared(player_pos)
                .total_cmp(&b.pos.distance_squared(player_pos))
        })
        .cloned();
    let near_gen = ctx
        .client
        .structures
        .values()
        .filter(|s| {
            s.kind == BuildPieceKind::Generator && s.hp > 0 && s.pos.distance(player_pos) <= 6.5
        })
        .min_by(|a, b| {
            a.pos
                .distance_squared(player_pos)
                .total_cmp(&b.pos.distance_squared(player_pos))
        })
        .cloned();

    ctx.survival.aimed_loot_drop_id = near_drop.as_ref().map(|d| d.id);
    if ctx.keys.just_pressed(k_interact) {
        if driving_v.is_some() {
            ctx.client
                .send_world_op(OP_ENTER_EXIT_VEHICLE, 0, 0, 0, Vec3::ZERO);
            ctx.audio.play_2d("vehicle_common_xia", 0.85);
        } else if let Some(ref veh) = near_vehicle {
            ctx.client
                .send_world_op(OP_ENTER_EXIT_VEHICLE, u32::from(veh.id), 0, 0, Vec3::ZERO);
            ctx.audio.play_2d("vehicle_common_shang", 0.85);
            let start_sfx = match veh.kind {
                VehicleKind::GunshipHeli => "vehicle_zhishengji_qidong",
                VehicleKind::HuracanSportsCar => "vehicle_lanbojini_qidong",
                k if k.is_watercraft() => "Vehicle_boat_qidong",
                k if k.is_tank() => "vehicle_kuanglongtk_qidong",
                _ => "vehicle_hanma_qidong",
            };
            ctx.audio.play_2d(start_sfx, 0.65);
        } else if let Some(drop) = near_drop.as_ref() {
            ctx.client
                .send_world_op(OP_LOOT_DROP, u32::from(drop.id), 0, 0, Vec3::ZERO);
            ctx.audio.play_2d("sheshi_chuwuxiang_kai", 0.85);
        } else if let Some(ref gen_st) = near_gen {
            ctx.client
                .send_world_op(OP_REFUEL_OR_TOGGLE_POWER, gen_st.id, 0, 0, Vec3::ZERO);
            ctx.audio.play_2d("sheshi_fadianji_yxz", 0.70);
        }
    }

    // Raycast world from camera center for crosshair context, build snap, doors, vehicles, and combat!
    let Some(cam_tf) = cam_tf_opt else {
        ctx.survival.ghost_valid = false;
        return;
    };
    let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
    let enemies: Vec<ReplicatedEnemy> = ctx.client.enemies.values().cloned().collect();
    let nodes: Vec<_> = shared
        .base_nodes
        .iter()
        .map(|n| {
            let mut copy = n.clone();
            if let Some(&hp_ovr) = ctx.client.damaged_node_hps.get(&n.id) {
                copy.hp = hp_ovr;
            }
            copy
        })
        .collect();
    let local_id = ctx.client.local_player_id;
    let peers: Vec<(u16, Vec3)> = ctx
        .client
        .visible_peers
        .values()
        .filter(|p| Some(p.player_id) != local_id)
        .map(|p| (p.player_id, Vec3::from_array(p.pos)))
        .collect();
    let vehicles_vec: Vec<_> = ctx.client.vehicles.values().cloned().collect();

    let ray_origin = cam_tf.translation + cam_tf.forward() * 1.2;
    let look_ray = Ray3d::new(ray_origin, cam_tf.forward());
    let hit_world = raycast_world(
        terrain,
        &structures,
        &nodes,
        &enemies,
        &peers,
        look_ray,
        95.0,
        local_id,
    );
    let hit_veh = raycast_vehicles(look_ray, 95.0, &vehicles_vec);
    let hit = match (hit_world, hit_veh) {
        (Some(w), Some(v)) if v.dist < w.dist => Some(v),
        (Some(w), _) => Some(w),
        (None, v) => v,
    };

    ctx.survival.aimed_vehicle_id = match hit.map(|h| h.target) {
        Some(WorldHitTarget::Vehicle(vid)) if hit.is_some_and(|h| h.dist <= 16.0) => Some(vid),
        _ => None,
    };

    // Track aimed structure for [E/F] door / power / [U] upgrade context prompts.
    ctx.survival.aimed_structure_id = match hit.map(|h| h.target) {
        Some(WorldHitTarget::Structure(sid)) if hit.is_some_and(|h| h.dist <= 12.0) => Some(sid),
        _ => None,
    };

    if let Some(sid) = ctx.survival.aimed_structure_id
        && let Some((st_kind, st_pos)) = ctx.client.structures.get(&sid).map(|s| (s.kind, s.pos))
    {
        if (ctx.keys.just_pressed(KeyCode::KeyE) || ctx.keys.just_pressed(k_interact))
            && matches!(st_kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
        {
            ctx.client
                .send_world_op(OP_TOGGLE_DOOR, sid, 0, 0, Vec3::ZERO);
            ctx.audio.play_2d("sheshi_chuwuxiang_kai", 0.75);
        } else if ctx.keys.just_pressed(k_upgrade) {
            ctx.client
                .send_world_op(OP_UPGRADE_BUILD, sid, 0, 0, Vec3::ZERO);
            ctx.audio.play_at_pos(487, st_pos, Some(&ctx.configs));
            ctx.fx
                .play_effect_at_world_pos(35, st_pos, 0.0, Some(&ctx.configs));
        }
    }

    if let Some(ref dv) = driving_v {
        ctx.survival.ghost_valid = false;
        let interact_lbl = KeybindProfile::short_label(&ctx.profile.keybinds.interact_key);
        ctx.survival.hovered_prompt = if dv.kind.is_aircraft() {
            format!(
                "Flying {} | [W/S] Thrust [A/D] Yaw [Space/Ctrl] Alt [LMB] Cannon [{interact_lbl}] Exit",
                dv.kind.label()
            )
        } else if dv.kind.is_watercraft() {
            format!(
                "Sailing {} | [W/S] Throttle [A/D] Rudder [Shift] Boost [H] Horn [{interact_lbl}] Exit",
                dv.kind.label()
            )
        } else if dv.kind == VehicleKind::HuracanSportsCar {
            format!(
                "Driving {} | [W/S] Drive [A/D] Steer [Shift] Nitro [LMB/H] Horn [K] Skin [{interact_lbl}] Exit",
                dv.kind.label()
            )
        } else if dv.kind == VehicleKind::CustomShopTank {
            format!(
                "Driving {} | [W/S] Drive [A/D] Steer [LMB] Cannon [Space] MG [K] Skin [{interact_lbl}] Exit",
                dv.kind.label()
            )
        } else if dv.kind == VehicleKind::ArmoredTank {
            format!(
                "Driving {} | [W/S] Drive [A/D] Steer [LMB] Cannon [Space] MG [{interact_lbl}] Exit",
                dv.kind.label()
            )
        } else {
            format!(
                "Driving {} | [W/S] Drive [A/D] Steer [Shift] Boost [LMB] Horn [{interact_lbl}] Exit",
                dv.kind.label()
            )
        };
        if ctx.mouse_btn.just_pressed(MouseButton::Left)
            && !ctx.survival.craft_menu_open
            && !any_ui_hovered
            && ctx.survival.attack_cooldown <= 0.0
        {
            ctx.survival.attack_cooldown = 0.55;
            if dv.kind == VehicleKind::HuracanSportsCar {
                ctx.audio.play_2d("vehicle_lanbojini_laba", 0.88);
            } else if dv.kind == VehicleKind::OffroadJeep {
                ctx.audio.play_2d("vehicle_hanma_laba", 0.85);
            } else if dv.kind.is_watercraft() {
                ctx.audio.play_2d("Vehicle_boat_qidong", 0.85);
            } else {
                let muzzle = dv.pos + Vec3::Y * 1.8;
                let end = hit
                    .map(|h| h.point)
                    .unwrap_or(muzzle + cam_tf.forward() * 65.0);
                spawn_tracer_beam(&mut commands, shared, muzzle, end);
                ctx.fx.play_muzzle_dir(
                    1,
                    muzzle,
                    (end - muzzle).normalize_or(Vec3::Z),
                    Some(&ctx.configs),
                );
                ctx.fx
                    .play_effect_at_world_pos(7, end, 0.0, Some(&ctx.configs));
                ctx.audio.play_2d("gunshot_jiqiangpaotai_end", 0.90);
                let cannon_dmg = match dv.kind {
                    VehicleKind::CustomShopTank => 85,
                    VehicleKind::ArmoredTank => 68,
                    _ => 52,
                };
                if let Some(h) = hit
                    && let WorldHitTarget::Enemy(eid) = h.target
                {
                    ctx.client
                        .send_world_op(OP_HIT_ENEMY, u32::from(eid), 0, cannon_dmg, h.point);
                }
            }
        }
        return;
    }

    let active_item = ctx.survival.active_item();
    match active_item {
        HotbarItem::Build(kind) => {
            // Allow up to 48m camera-ray distance AND fallback forward horizon ground point so
            // players aiming horizontally can always snap and build foundations/turrets reliably!
            let build_hit = hit.filter(|h| h.dist <= 48.0).unwrap_or_else(|| {
                let fwd_pt = player_pos + cam_fwd * 4.5;
                let gy = terrain.ground_y(fwd_pt.x, fwd_pt.z);
                crate::world_physics::WorldRayHit {
                    dist: 8.0,
                    point: Vec3::new(fwd_pt.x, gy, fwd_pt.z),
                    normal: Vec3::Y,
                    target: WorldHitTarget::Terrain,
                }
            });

            let free_build = ctx
                .builder_opt
                .as_deref()
                .is_some_and(|b| b.free_build_mode);
            let eval = evaluate_build_placement(
                terrain,
                &structures,
                player_pos,
                &build_hit,
                kind,
                ctx.survival.build_rot_steps,
                free_build,
                ctx.client.wood,
            );
            let detect_overlap = !free_build
                && eval.valid
                && ctx.build_mgr_opt.as_deref().is_some_and(|bm| {
                    bm.check_detect_overlap(
                        crate::builder_manager::BuildManager::base_part_id(kind, 1),
                        eval.pos,
                        kind,
                        &structures,
                    )
                });
            let can_place = eval.valid && !detect_overlap;
            let snap_pos = eval.pos;
            let snap_rot = eval.rot_steps;
            let reason = if detect_overlap {
                format!("{} overlaps restricted build zone", kind.label())
            } else {
                eval.reason
            };
            if let Some(ref mut builder) = ctx.builder_opt {
                builder.last_preview_valid = can_place;
                builder.last_preview_pos = snap_pos;
                builder.last_preview_rot_steps = snap_rot;
                builder.last_preview_reason.clone_from(&reason);
                builder.last_snapped_to_socket = eval.snapped_to_socket;
                builder.last_stability_pct = eval.stability_pct;
            }

            ctx.survival.ghost_valid = can_place;
            ctx.survival.ghost_pos = snap_pos;
            ctx.survival.ghost_rot_steps = snap_rot;
            ctx.survival.ghost_kind = kind;
            ctx.survival.hovered_prompt = reason;

            if can_place
                && ctx.mouse_btn.just_pressed(MouseButton::Left)
                && !modal_open
                && !any_ui_hovered
            {
                ctx.client
                    .send_world_op(OP_PLACE_BUILD, 0, kind as u8, snap_rot, snap_pos);
                ctx.audio.play_at_pos(486, snap_pos, Some(&ctx.configs));
                ctx.fx
                    .play_effect_at_world_pos(35, snap_pos, 0.0, Some(&ctx.configs));
                ctx.fx.play_effect_at_world_pos(
                    14,
                    snap_pos + Vec3::Y * 0.5,
                    0.0,
                    Some(&ctx.configs),
                );
            }
        }
        HotbarItem::Rifle
        | HotbarItem::Hatchet
        | HotbarItem::Knife
        | HotbarItem::QuickItem(_)
        | HotbarItem::Empty => {
            ctx.survival.ghost_valid = false;
            let interact_lbl = KeybindProfile::short_label(&ctx.profile.keybinds.interact_key);
            ctx.survival.hovered_prompt = if let Some(ref veh) = near_vehicle {
                format!(
                    "[{interact_lbl}] Board {} (Fuel {}%)",
                    veh.kind.label(),
                    veh.fuel_pct()
                )
            } else if let Some(drop) = near_drop.as_ref() {
                format!("[{interact_lbl}] Loot {}", drop.kind.label())
            } else if let Some(ref gen_st) = near_gen {
                format!(
                    "[{interact_lbl}] {} Generator (Grid {}%)",
                    if gen_st.is_open {
                        "Toggle/Refuel"
                    } else {
                        "Start/Refuel"
                    },
                    ctx.client.base_power_pct
                )
            } else {
                match hit.map(|h| (h.dist, h.target)) {
                    Some((d, WorldHitTarget::Vehicle(vid))) if d <= 32.0 => {
                        let v_lbl = ctx
                            .client
                            .vehicles
                            .get(&vid)
                            .map(|v| v.kind.label())
                            .unwrap_or("Vehicle");
                        format!("{v_lbl} ({d:.0}m) - Walk closer & press [{interact_lbl}] to board")
                    }
                    Some((d, WorldHitTarget::Enemy(eid))) if d <= 85.0 => {
                        let e_lbl = enemies
                            .iter()
                            .find(|e| e.id == eid)
                            .map(|e| format!("{} ({} HP)", e.kind.label(), e.hp))
                            .unwrap_or_else(|| format!("Enemy #{eid}"));
                        format!("[LMB] Attack {e_lbl} ({d:.0}m)")
                    }
                    Some((d, WorldHitTarget::ResourceNode(nid))) if d <= 22.0 => {
                        let kind_label = nodes
                            .iter()
                            .find(|n| n.id == nid)
                            .map(|n| n.kind.label())
                            .unwrap_or("Node");
                        format!("[LMB] Harvest {kind_label}")
                    }
                    Some((d, WorldHitTarget::Structure(sid))) if d <= 12.0 => {
                        let st = ctx.client.structures.get(&sid);
                        if st.is_some_and(|s| {
                            matches!(s.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
                        }) {
                            "[E] Open/Close Door | [U] Upgrade Tier".to_owned()
                        } else if st.is_some_and(|s| s.kind == BuildPieceKind::Generator) {
                            format!(
                                "[{interact_lbl}] Refuel/Toggle Generator | Grid Power {}%",
                                ctx.client.base_power_pct
                            )
                        } else {
                            format!(
                                "[U] Upgrade to Lv.{} | Aim Build Piece",
                                st.map(|s| (s.tier + 1).min(4)).unwrap_or(2)
                            )
                        }
                    }
                    Some((d, WorldHitTarget::Player(pid))) if d <= 80.0 => {
                        format!("[LMB] Fire at Player #{pid} ({d:.0}m)")
                    }
                    _ => format!(
                        "[LMB] Attack/Gather | [4-0/T/G] Build | [{interact_lbl}] Vehicle/Power | [Tab] Craft"
                    ),
                }
            };
        }
    }
}

fn sync_resource_nodes_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    client: Res<NetClientState>,
    shared_opt: Option<Res<ArenaSharedAssets>>,
    avatar_q: Query<&Transform, With<LocalArenaAvatar>>,
    mut existing_q: Query<(Entity, &mut SpawnedResourceVisual, &mut Visibility)>,
) {
    let Some(shared) = shared_opt else {
        return;
    };
    let center = avatar_q
        .single()
        .map(|tf| Vec2::new(tf.translation.x, tf.translation.z))
        .unwrap_or(Vec2::ZERO);

    let mut present: HashMap<u16, Entity> = HashMap::new();
    for (entity, mut vis_state, mut vis) in &mut existing_q {
        let depleted = client
            .damaged_node_hps
            .get(&vis_state.id)
            .is_some_and(|&hp| hp == 0);
        if depleted != vis_state.depleted {
            vis_state.depleted = depleted;
            *vis = if depleted {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            };
        }
        present.insert(vis_state.id, entity);
    }

    for node in &shared.base_nodes {
        let d = center.distance(Vec2::new(node.pos.x, node.pos.z));
        if d > NODE_RENDER_RADIUS || present.contains_key(&node.id) {
            continue;
        }
        let depleted = client
            .damaged_node_hps
            .get(&node.id)
            .is_some_and(|&hp| hp == 0);
        let h: Handle<WorldAsset> =
            asset_server.load(format!("{}#Scene0", node.kind.glb_asset_path()));
        let mut ec = commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedResourceVisual {
                id: node.id,
                depleted,
            },
            Name::new(format!("ResourceNode_{}", node.id)),
            WorldAssetRoot(h),
            if depleted {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            },
            Transform::from_translation(node.pos).with_rotation(Quat::from_rotation_y(node.yaw)),
        ));
        if matches!(
            node.kind,
            crate::world_physics::ResourceNodeKind::PineTree
                | crate::world_physics::ResourceNodeKind::PalmTree
        ) {
            ec.insert(crate::game_shaders::FoliageWindTarget);
        }
    }
}

#[derive(SystemParam)]
struct StructureSyncCtx<'w> {
    manifest: Res<'w, AssetManifest>,
    configs: Res<'w, GameConfigs>,
    asset_server: Res<'w, AssetServer>,
    audio: ResMut<'w, crate::audio_mgr::AudioManager>,
    fx: ResMut<'w, crate::effect_mgr::EffectMgr>,
    client: Res<'w, NetClientState>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
}

#[allow(clippy::too_many_arguments)]
fn sync_replicated_structures_system(
    mut commands: Commands,
    mut ctx: StructureSyncCtx,
    mut existing_q: Query<(Entity, &mut SpawnedStructureVisual, Option<&Children>)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut vis_q: Query<&mut Visibility>,
    mut tf_q: Query<&mut Transform>,
) {
    let mut present = HashMap::new();
    for (entity, mut vis_meta, children_opt) in &mut existing_q {
        let Some(rep) = ctx.client.structures.get(&vis_meta.id) else {
            commands.entity(entity).try_despawn();
            continue;
        };
        present.insert(vis_meta.id, entity);
        let has_children = children_opt.is_some_and(|c| !c.is_empty());

        // Trigger Phase 4 Auto-Turret & Phase 5 Tesla-Turret muzzle flash, tracer/lightning, and spatial SFX.
        if matches!(
            rep.kind,
            BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
        ) && !vis_meta.is_open
            && rep.is_open
        {
            vis_meta.is_open = true;
            let is_tesla = rep.kind == BuildPieceKind::ElectricTurret;
            let muzzle = rep.pos + Vec3::new(0.0, if is_tesla { 1.75 } else { 1.35 }, 0.0);
            let target_pt = ctx
                .client
                .enemies
                .values()
                .filter(|e| e.hp > 0)
                .min_by(|a, b| {
                    a.pos
                        .distance_squared(rep.pos)
                        .total_cmp(&b.pos.distance_squared(rep.pos))
                })
                .map(|e| e.pos + Vec3::Y * 1.1)
                .unwrap_or(muzzle + Vec3::Z * 10.0);
            if let Some(shared) = ctx.shared_opt.as_deref() {
                if is_tesla {
                    spawn_colored_beam(
                        &mut commands,
                        shared,
                        muzzle,
                        target_pt,
                        shared.electric_mat.clone(),
                        1.8,
                        0.14,
                    );
                } else {
                    spawn_tracer_beam(&mut commands, shared, muzzle, target_pt);
                }
            }
            if is_tesla {
                ctx.fx
                    .play_effect_at_world_pos(6, target_pt, 0.0, Some(&ctx.configs));
            } else {
                ctx.fx.play_muzzle_dir(
                    1,
                    muzzle,
                    (target_pt - muzzle).normalize_or(Vec3::Z),
                    Some(&ctx.configs),
                );
            }
            let sfx_clip = if is_tesla {
                "sheshi_diancipaota_yxz"
            } else {
                "gunshot_jiqiangpaotai_end"
            };
            ctx.audio.play_named_at_pos(sfx_clip, muzzle, 55.0, 0.85);
        } else if rep.kind == BuildPieceKind::Generator && !vis_meta.is_open && rep.is_open {
            vis_meta.is_open = true;
            let gen_pos = rep.pos + Vec3::new(0.0, 1.1, 0.0);
            ctx.fx
                .play_effect_at_world_pos(6, gen_pos, 0.0, Some(&ctx.configs));
            ctx.audio
                .play_named_at_pos("sheshi_fadianji_yxz", gen_pos, 55.0, 0.70);
        } else if matches!(
            rep.kind,
            BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
        ) {
            vis_meta.is_open = rep.is_open;
        }

        if !matches!(
            rep.kind,
            BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
        ) && has_children
            && (!vis_meta.synced || vis_meta.tier != rep.tier || vis_meta.is_open != rep.is_open)
        {
            vis_meta.tier = rep.tier;
            vis_meta.is_open = rep.is_open;
            vis_meta.synced = true;
            apply_structure_tier_and_door_pose(
                entity,
                rep.tier,
                rep.is_open,
                &children_q,
                &names_q,
                &mut vis_q,
                &mut tf_q,
            );
        }
    }

    for (&id, rep) in &ctx.client.structures {
        if present.contains_key(&id) {
            continue;
        }
        let stem = rep.kind.glb_stem();
        let asset_path = ctx
            .manifest
            .build_parts
            .iter()
            .chain(ctx.manifest.props.iter())
            .find(|p| p.name == stem)
            .map(|p| p.asset_path.clone())
            .unwrap_or_else(|| format!("models/{stem}.glb"));
        let h: Handle<WorldAsset> = ctx.asset_server.load(format!("{asset_path}#Scene0"));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedStructureVisual {
                id,
                tier: rep.tier,
                is_open: rep.is_open,
                synced: false,
            },
            Name::new(format!("Built_{stem}_{id}")),
            WorldAssetRoot(h),
            Visibility::default(),
            Transform::from_translation(rep.pos)
                .with_rotation(Quat::from_rotation_y(rep.yaw_radians())),
        ));
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ActiveVehicleSkinParams<'w> {
    tanks: Option<Res<'w, crate::boss_vehicles::CustomTankRegistry>>,
    huracans: Option<Res<'w, crate::boss_vehicles::HuracanSkinRegistry>>,
    offroads: Option<Res<'w, crate::boss_vehicles::OffroadCarSkinRegistry>>,
}

#[allow(clippy::too_many_arguments)]
fn sync_replicated_vehicles_system(
    mut commands: Commands,
    time: Res<Time>,
    configs: Res<GameConfigs>,
    asset_server: Res<AssetServer>,
    mut audio: ResMut<crate::audio_mgr::AudioManager>,
    mut fx: ResMut<crate::effect_mgr::EffectMgr>,
    client: Res<NetClientState>,
    pred_opt: Option<Res<crate::vehicle_monitor::LocalVehiclePrediction>>,
    skins: ActiveVehicleSkinParams,
    mut existing_q: Query<(
        Entity,
        &mut SpawnedVehicleVisual,
        &mut Transform,
        Option<&Children>,
    )>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    auto_rot_q: Query<(), With<crate::boss_vehicles::GltfAutoRotation>>,
    mut part_tf_q: Query<&mut Transform, Without<SpawnedVehicleVisual>>,
) {
    let dt = time.delta_secs();
    let alpha = (15.0 * dt).clamp(0.0, 1.0);
    let mut present = HashMap::new();

    for (entity, mut meta, mut tf, children_opt) in &mut existing_q {
        let Some(rep) = client.vehicles.get(&meta.id) else {
            commands.entity(entity).try_despawn();
            continue;
        };
        present.insert(meta.id, entity);
        let speed_est = (rep.pos - tf.translation).length() / dt.max(0.001);
        let locally_predicted = pred_opt
            .as_deref()
            .and_then(|p| p.vehicle.as_ref())
            .is_some_and(|pv| pv.id == meta.id);
        if !locally_predicted {
            tf.translation = tf.translation.lerp(rep.pos, alpha);
            let target_rot = if meta.kind == VehicleKind::GunshipHeli && rep.driver_id != 0 && speed_est > 1.0 {
                Quat::from_euler(EulerRot::YXZ, rep.yaw, 0.14, 0.0)
            } else {
                Quat::from_rotation_y(rep.yaw)
            };
            tf.rotation = tf.rotation.slerp(target_rot, alpha);
        }

        let is_driven = rep.driver_id != 0;
        meta.engine_sfx_cd = (meta.engine_sfx_cd - dt).max(0.0);
        if is_driven && speed_est > 1.8 && meta.engine_sfx_cd <= 0.0 {
            meta.engine_sfx_cd = 1.6;
            let engine_sfx = match meta.kind {
                VehicleKind::GunshipHeli => "vehicle_zhishengji_feixingman",
                VehicleKind::HuracanSportsCar => "vehicle_lanbojini_fadong",
                k if k.is_watercraft() => "Vehicle_boat_xingshi",
                k if k.is_tank() => "vehicle_kuanglongtk_fadong",
                _ => "vehicle_hanma_fadong",
            };
            audio.play_named_at_pos(engine_sfx, rep.pos, 60.0, 0.45);
            if !meta.kind.is_aircraft() {
                fx.play_effect_at_world_pos(5, rep.pos + Vec3::Y * 0.3, 0.0, Some(&configs));
            }
        }
        meta.was_driven = is_driven;

        // Spin helicopter main rotor blades gently only as fallback if `GltfAutoRotation` is absent.
        if meta.kind == VehicleKind::GunshipHeli
            && is_driven
            && let Some(children) = children_opt
            && !has_descendant_with(children, &children_q, &auto_rot_q)
        {
            meta.rotor_phase += dt * 18.0;
            spin_heli_rotors_recursive(children, &children_q, &names_q, &mut part_tf_q, dt * 18.0);
        }
    }

    for (&id, rep) in &client.vehicles {
        if present.contains_key(&id) {
            continue;
        }
        let (stem, scale_f) = crate::boss_vehicles::resolve_active_vehicle_model(
            rep.kind,
            skins.tanks.as_deref(),
            skins.huracans.as_deref(),
            skins.offroads.as_deref(),
        );
        let h: Handle<WorldAsset> = asset_server.load(format!("models/{stem}.glb#Scene0"));
        let scale = Vec3::splat(scale_f);
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedVehicleVisual {
                id,
                kind: rep.kind,
                rotor_phase: 0.0,
                engine_sfx_cd: 0.0,
                was_driven: rep.driver_id != 0,
            },
            Name::new(format!("Vehicle_{stem}_{id}")),
            WorldAssetRoot(h),
            Visibility::default(),
            Transform::from_translation(rep.pos)
                .with_rotation(Quat::from_rotation_y(rep.yaw))
                .with_scale(scale),
        ));
    }
}

fn has_descendant_with(
    children: &Children,
    children_q: &Query<&Children>,
    marker_q: &Query<(), With<crate::boss_vehicles::GltfAutoRotation>>,
) -> bool {
    for child in children.iter() {
        if marker_q.contains(child) {
            return true;
        }
        if let Ok(grand) = children_q.get(child)
            && has_descendant_with(grand, children_q, marker_q)
        {
            return true;
        }
    }
    false
}

fn spin_heli_rotors_recursive(
    children: &Children,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    tf_q: &mut Query<&mut Transform, Without<SpawnedVehicleVisual>>,
    delta_rad: f32,
) {
    for child in children.iter() {
        if let Ok(name) = names_q.get(child) {
            let lower = name.as_str().to_ascii_lowercase();
            if (lower.contains("luoxuan") || lower.contains("rotor") || lower.contains("prop"))
                && let Ok(mut c_tf) = tf_q.get_mut(child)
            {
                if c_tf.translation.z < -2.5 {
                    c_tf.rotate_x(delta_rad * 1.6);
                } else {
                    let signed_delta =
                        if lower.contains("luoxuanjiang_2") || lower.contains("rotor_2") {
                            -delta_rad
                        } else {
                            delta_rad
                        };
                    c_tf.rotate_y(signed_delta);
                }
            }
        }
        if let Ok(grand) = children_q.get(child) {
            spin_heli_rotors_recursive(grand, children_q, names_q, tf_q, delta_rad);
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_replicated_enemies_system(
    mut commands: Commands,
    time: Res<Time>,
    manifest: Res<AssetManifest>,
    configs: Res<GameConfigs>,
    mut audio: ResMut<crate::audio_mgr::AudioManager>,
    mut fx: ResMut<crate::effect_mgr::EffectMgr>,
    asset_server: Res<AssetServer>,
    client: Res<NetClientState>,
    mut existing_q: Query<(
        Entity,
        &mut SpawnedEnemyVisual,
        &mut Transform,
        &mut Visibility,
        &mut CharacterAnimDriver,
    )>,
) {
    let dt = time.delta_secs();
    let alpha = (14.0 * dt).clamp(0.0, 1.0);
    let mut present = HashMap::new();
    for (entity, mut meta, mut tf, mut vis, mut driver) in &mut existing_q {
        let Some(rep) = client.enemies.get(&meta.id) else {
            commands.entity(entity).try_despawn();
            continue;
        };
        present.insert(meta.id, entity);
        let dead = rep.hp == 0;
        if !meta.was_dead && dead {
            let die_sfx = match meta.kind {
                EnemyKind::BossHelicopter => "vehicle_wzzhishengji_zhuihui",
                EnemyKind::BossTank => "vehicle_tank_baozha",
                _ => "monster_jiangshi3_die",
            };
            audio.play_named_at_pos(die_sfx, rep.pos, 75.0, 0.85);
            if meta.kind.is_world_boss() {
                fx.play_effect_at_world_pos(7, rep.pos + Vec3::Y * 1.4, 0.0, Some(&configs));
            }
        }
        if !dead && !meta.was_attacking && rep.is_attacking {
            audio.play_named_at_pos("monster_jiangshi1_gj", rep.pos, 75.0, 0.75);
        }
        meta.was_dead = dead;
        meta.was_attacking = rep.is_attacking;
        if meta.kind.is_world_boss() && (rep.smoke || rep.burning || (!dead && rep.hp * 2 < rep.max_hp)) {
            meta.vfx_cd -= dt;
            if meta.vfx_cd <= 0.0 {
                meta.vfx_cd = 0.35;
                let eff_id = if rep.burning { 22 } else { 21 };
                fx.play_effect_at_world_pos(eff_id, rep.pos + Vec3::Y * 1.8, 0.0, Some(&configs));
            }
        }

        *vis = if dead && !rep.crashed {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        tf.translation = tf.translation.lerp(rep.pos, alpha);
        tf.rotation = tf.rotation.slerp(Quat::from_rotation_y(rep.yaw), alpha);
        driver.has_weapon = false;
        driver.speed_norm = if rep.is_moving { 0.9 } else { 0.0 };
        driver.state = if rep.is_attacking {
            AnimState::Attack
        } else if rep.is_moving {
            AnimState::Walk
        } else {
            AnimState::Idle
        };
    }

    for (&id, rep) in &client.enemies {
        if present.contains_key(&id) {
            continue;
        }
        let stem = rep.kind.glb_stem();
        let asset_path = manifest
            .characters
            .iter()
            .find(|c| c.name == stem)
            .map(|c| c.asset_path.clone())
            .unwrap_or_else(|| format!("models/{stem}.glb"));
        let scene_h: Handle<WorldAsset> = asset_server.load(format!("{asset_path}#Scene0"));
        let gltf_h: Handle<Gltf> = asset_server.load(asset_path);
        let scale = match rep.kind {
            EnemyKind::PortBrute => 1.15,
            EnemyKind::BossTank => 0.82,
            _ => 1.0,
        };
        let mut ec = commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedEnemyVisual {
                id,
                kind: rep.kind,
                was_dead: rep.hp == 0,
                was_attacking: rep.is_attacking,
                vfx_cd: 0.0,
                gltf_handle: gltf_h,
                anim_bound: false,
            },
            CharacterAnimDriver {
                has_weapon: false,
                ..default()
            },
            Name::new(format!("Enemy_{stem}_{id}")),
            if rep.hp == 0 && !rep.crashed {
                Visibility::Hidden
            } else {
                Visibility::default()
            },
            Transform::from_translation(rep.pos)
                .with_rotation(Quat::from_rotation_y(rep.yaw))
                .with_scale(Vec3::splat(scale)),
        ));
        if rep.kind == EnemyKind::PortBossMech {
            ec.insert(UsesBakedGltfAnim);
        }
        ec.with_children(|p| {
            p.spawn(WorldAssetRoot(scene_h));
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_and_drive_enemy_anims_system(
    mut commands: Commands,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    children_q: Query<&Children>,
    mut enemies_q: Query<(Entity, &mut SpawnedEnemyVisual, &CharacterAnimDriver)>,
    mut players_q: Query<(
        &mut AnimationPlayer,
        Option<&BoundAnimationSet>,
        Option<&mut AnimationTransitions>,
    )>,
) {
    for (root, mut meta, driver) in &mut enemies_q {
        if matches!(
            meta.kind,
            EnemyKind::BossHelicopter | EnemyKind::BossTank
        ) {
            meta.anim_bound = true;
            continue;
        }
        let Some(gltf) = gltfs.get(&meta.gltf_handle) else {
            continue;
        };
        if gltf.animations.is_empty() {
            meta.anim_bound = true;
            continue;
        }
        let mut stack = vec![root];
        while let Some(e) = stack.pop() {
            if let Ok((mut player, bound_opt, trans_opt)) = players_q.get_mut(e) {
                if !meta.anim_bound && bound_opt.is_none() {
                    if let Some((graph_h, transitions, set)) = build_gltf_animation_set(
                        gltf,
                        meta.kind.glb_stem(),
                        BoundActorRole::Other,
                        driver.state,
                        0,
                        f32::from(meta.id) * 0.35,
                        false,
                        &mut player,
                        &mut graphs,
                    ) {
                        commands.entity(e).insert((graph_h, transitions, set));
                        meta.anim_bound = true;
                    }
                } else if let (Some(bound), Some(mut transitions)) = (bound_opt, trans_opt)
                    && let Some((_, clip_node)) = pick_clip_for_state(driver.state, &bound.nodes)
                    && !player.is_playing_animation(clip_node)
                {
                    transitions
                        .play(
                            &mut player,
                            clip_node,
                            std::time::Duration::from_millis(180),
                        )
                        .repeat();
                }
            }
            if let Ok(ch) = children_q.get(e) {
                for c in ch.iter() {
                    stack.push(c);
                }
            }
        }
    }
}

fn sync_replicated_loot_drops_system(
    mut commands: Commands,
    time: Res<Time>,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    client: Res<NetClientState>,
    mut existing_q: Query<(Entity, &SpawnedLootVisual, &mut Transform)>,
) {
    let t = time.elapsed_secs();
    let mut present = HashMap::new();
    for (entity, loot, mut tf) in &mut existing_q {
        if let Some(rep) = client.loot_drops.get(&loot.id) {
            present.insert(loot.id, entity);
            tf.translation.x = rep.pos.x;
            tf.translation.z = rep.pos.z;
            tf.translation.y = loot.base_y + 0.14 + (t * 2.4 + f32::from(loot.id)).sin() * 0.08;
            tf.rotate_y(time.delta_secs() * 1.1);
        } else {
            commands.entity(entity).try_despawn();
        }
    }

    for (&id, rep) in &client.loot_drops {
        if present.contains_key(&id) {
            continue;
        }
        let stem = rep.kind.glb_stem();
        let asset_path = manifest
            .props
            .iter()
            .find(|p| p.name == stem)
            .map(|p| p.asset_path.clone())
            .unwrap_or_else(|| format!("models/{stem}.glb"));
        let h: Handle<WorldAsset> = asset_server.load(format!("{asset_path}#Scene0"));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedLootVisual {
                id,
                base_y: rep.pos.y,
            },
            Name::new(format!("LootDrop_{stem}_{id}")),
            WorldAssetRoot(h),
            Transform::from_translation(rep.pos + Vec3::Y * 0.14),
        ));
    }
}

type AvatarWeaponQuery<'w, 's> =
    Query<'w, 's, (Entity, Option<&'static Children>), With<LocalArenaAvatar>>;

#[derive(SystemParam)]
struct WeaponSocketCtx<'w> {
    manifest: Res<'w, AssetManifest>,
    profile: Res<'w, PlayerProfileSave>,
    survival: Res<'w, SurvivalSessionState>,
    asset_server: Res<'w, AssetServer>,
}

fn sync_ingame_weapon_socket(
    mut commands: Commands,
    ctx: WeaponSocketCtx,
    avatar_q: AvatarWeaponQuery,
    mount_q: Query<(Entity, &LocalArenaWeaponMount)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
) {
    let want_prop = ctx
        .survival
        .equipped_prop_override
        .unwrap_or(ctx.profile.equipped_prop_idx);
    if let Ok((_, mount)) = mount_q.single()
        && mount.prop_idx == want_prop
    {
        return;
    }

    let Ok((avatar_entity, root_children)) = avatar_q.single() else {
        return;
    };
    let Some(children) = root_children else {
        return;
    };
    if children.is_empty() {
        return;
    }
    let Some(socket) = find_hand_socket_entity(avatar_entity, &children_q, &names_q) else {
        return;
    };

    for (e, _) in &mount_q {
        commands.entity(e).try_despawn();
    }

    if let Some(weapon) = select_weapon_prop(&ctx.manifest, want_prop) {
        let h: Handle<WorldAsset> = ctx
            .asset_server
            .load(format!("{}#Scene0", weapon.asset_path));
        commands.spawn((
            LocalArenaWeaponMount {
                prop_idx: want_prop,
            },
            Name::new(format!("InGameWeapon_{}", weapon.name)),
            WorldAssetRoot(h),
            ChildOf(socket),
            crate::actor_rig::weapon_hand_socket_transform(&weapon.name),
        ));
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_build_ghost_and_tracers(
    mut commands: Commands,
    time: Res<Time>,
    asset_server: Res<AssetServer>,
    survival: Res<SurvivalSessionState>,
    holo_opt: Option<Res<crate::game_shaders::SharedHologramMaterials>>,
    mut ghost_q: Query<
        (Entity, &mut BuildGhostPreview, &mut Transform, &mut Visibility),
        Without<ParticleBurstFx>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    std_mat_q: Query<(), With<MeshMaterial3d<StandardMaterial>>>,
    mut holo_mat_q: Query<&mut MeshMaterial3d<crate::game_shaders::BuildHologramMaterial>>,
    mut child_vis_q: Query<&mut Visibility, (Without<BuildGhostPreview>, Without<ParticleBurstFx>)>,
    mut tracer_q: Query<(Entity, &mut TracerFx)>,
    mut particle_q: Query<
        (Entity, &mut ParticleBurstFx, &mut Transform),
        Without<BuildGhostPreview>,
    >,
) {
    let dt = time.delta_secs();
    for (e, mut fx) in &mut tracer_q {
        fx.ttl -= dt;
        if fx.ttl <= 0.0 {
            commands.entity(e).try_despawn();
        }
    }
    for (e, mut p, mut tf) in &mut particle_q {
        p.ttl -= dt;
        if p.ttl <= 0.0 {
            commands.entity(e).try_despawn();
        } else {
            p.vel.y -= 13.5 * dt;
            tf.translation += p.vel * dt;
            let s = (p.ttl / p.max_ttl).clamp(0.15, 1.0);
            tf.scale = Vec3::splat(s);
        }
    }

    let Ok((ghost_e, mut ghost, mut tf, mut vis)) = ghost_q.single_mut() else {
        return;
    };

    if matches!(survival.active_item(), HotbarItem::Build(_)) && survival.ghost_pos != Vec3::ZERO {
        if ghost.current_kind != Some(survival.ghost_kind) {
            if let Ok(ch) = children_q.get(ghost_e) {
                for child in ch.iter() {
                    commands.entity(child).try_despawn();
                }
            }
            ghost.current_kind = Some(survival.ghost_kind);
            ghost.applied_valid = None;
            ghost.skinned = false;
            let model_h: Handle<WorldAsset> =
                asset_server.load(format!("models/{}.glb#Scene0", survival.ghost_kind.glb_stem()));
            commands.spawn((ChildOf(ghost_e), WorldAssetRoot(model_h), Transform::IDENTITY));
        }

        tf.translation = survival.ghost_pos;
        tf.rotation = Quat::from_rotation_y(
            f32::from(survival.ghost_rot_steps & 3) * std::f32::consts::FRAC_PI_2,
        );
        tf.scale = Vec3::ONE;
        *vis = Visibility::Visible;

        if let Some(holo) = holo_opt.as_deref() {
            let want_holo = if survival.ghost_valid {
                &holo.valid
            } else {
                &holo.invalid
            };
            let mut stack: Vec<Entity> = children_q
                .get(ghost_e)
                .map(|c| c.iter().collect())
                .unwrap_or_default();
            while let Some(e) = stack.pop() {
                if let Ok(name) = names_q.get(e) {
                    let low = name.as_str().to_ascii_lowercase();
                    let hide_helper = low.starts_with("cube")
                        || low.contains("collider")
                        || low == "boxinfo"
                        || low == "shield"
                        || low.contains("_lod")
                        || (low.strip_prefix("model_").is_some_and(|r| {
                            !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())
                        }) && low != "model_1")
                        || ((low.contains("_lv2")
                            || low.contains("_lv3")
                            || low.contains("_lv4")
                            || low.contains("_lv5"))
                            && !low.contains("_lv1"));
                    if hide_helper && let Ok(mut cv) = child_vis_q.get_mut(e) {
                        *cv = Visibility::Hidden;
                    }
                }
                if std_mat_q.contains(e) {
                    commands
                        .entity(e)
                        .remove::<MeshMaterial3d<StandardMaterial>>()
                        .insert(MeshMaterial3d(want_holo.clone()));
                } else if let Ok(mut hm) = holo_mat_q.get_mut(e)
                    && hm.0 != *want_holo
                {
                    hm.0 = want_holo.clone();
                }
                if let Ok(ch) = children_q.get(e) {
                    stack.extend(ch.iter());
                }
            }
            ghost.applied_valid = Some(survival.ghost_valid);
        }
    } else {
        *vis = Visibility::Hidden;
    }
}

#[allow(clippy::type_complexity)]
fn reconcile_local_avatar_system(
    time: Res<Time>,
    client: Res<NetClientState>,
    survival: Res<SurvivalSessionState>,
    pred_opt: Option<Res<crate::vehicle_monitor::LocalVehiclePrediction>>,
    cam_q: Query<&Transform, (With<ArenaFollowCamera>, Without<LocalArenaAvatar>)>,
    mut local_q: Query<
        (
            &mut Transform,
            &mut Visibility,
            Option<&crate::player_controller::PlayerController>,
        ),
        With<LocalArenaAvatar>,
    >,
) {
    let Some(srv_local) = client.local_player_state() else {
        return;
    };
    let Ok((mut tf, mut vis, pc_opt)) = local_q.single_mut() else {
        return;
    };
    if let Some((pred_pos, pred_yaw)) = pred_opt
        .as_deref()
        .and_then(|p| p.active_pose(survival.driving_vehicle_id))
    {
        // Lock avatar & camera anchor directly to 60fps predicted vehicle pose (eliminates heli jitter).
        tf.translation = pred_pos;
        tf.rotation = Quat::from_rotation_y(pred_yaw);
    } else {
        let target = Vec3::new(srv_local.pos[0], srv_local.pos[1], srv_local.pos[2]);
        let alpha = (18.0 * time.delta_secs()).clamp(0.0, 1.0);
        tf.translation = tf.translation.lerp(target, alpha);
        let desired_yaw = if survival.driving_vehicle_id == 0
            && pc_opt.is_some_and(|pc| pc.aiming)
            && let Ok(cam_tf) = cam_q.single()
        {
            let fwd = Vec2::new(cam_tf.forward().x, cam_tf.forward().z);
            if fwd.length_squared() > 1e-4 {
                fwd.x.atan2(fwd.y)
            } else {
                srv_local.yaw
            }
        } else {
            srv_local.yaw
        };
        tf.rotation = tf.rotation.slerp(Quat::from_rotation_y(desired_yaw), alpha);
    }
    let first_person_scoped = pc_opt.is_some_and(|pc| pc.scope_toggled && pc.ads_blend > 0.55);
    let want_vis = if survival.driving_vehicle_id != 0 || first_person_scoped {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    if *vis != want_vis {
        *vis = want_vis;
    }
}

#[derive(SystemParam)]
struct CamInputCtx<'w, 's> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_btn: Res<'w, ButtonInput<MouseButton>>,
    motion: Res<'w, AccumulatedMouseMotion>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    survival: Res<'w, SurvivalSessionState>,
    client: ResMut<'w, NetClientState>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
    bag_opt: Option<Res<'w, crate::bag_mgr::BagMgr>>,
    gm_panel_opt: Option<Res<'w, crate::ui::gm_panel::GmPanelState>>,
    windows: Query<'w, 's, &'static Window>,
    cursor_q: Query<
        'w,
        's,
        &'static mut bevy::window::CursorOptions,
        With<bevy::window::PrimaryWindow>,
    >,
}

#[allow(clippy::type_complexity)]
fn arena_camera_controller_system(
    mut ctx: CamInputCtx,
    mut cursor_locked: Local<bool>,
    mut scope_zoom_bias: Local<f32>,
    avatar_q: Query<
        (
            &Transform,
            Option<&crate::player_controller::BasePlayerController>,
            Option<&crate::player_controller::PlayerController>,
        ),
        (With<LocalArenaAvatar>, Without<ArenaFollowCamera>),
    >,
    mut cam_q: Query<(&mut Transform, &mut ArenaFollowCamera, Option<&mut Projection>)>,
) {
    let Ok((mut tf, mut rig, proj_opt)) = cam_q.single_mut() else {
        return;
    };
    let dt = ctx.time.delta_secs();
    let modal_open = ctx.survival.craft_menu_open
        || ctx.survival.map_open
        || ctx.gm_panel_opt.as_deref().is_some_and(|g| g.open);
    if modal_open || ctx.keys.just_pressed(KeyCode::Escape) {
        *cursor_locked = false;
    } else if ctx.keys.just_pressed(KeyCode::AltLeft) || ctx.keys.just_pressed(KeyCode::AltRight) {
        *cursor_locked = !*cursor_locked;
    }
    for mut copts in &mut ctx.cursor_q {
        let want_grab = if *cursor_locked && !modal_open {
            bevy::window::CursorGrabMode::Locked
        } else {
            bevy::window::CursorGrabMode::None
        };
        if copts.grab_mode != want_grab {
            copts.grab_mode = want_grab;
        }
        let want_vis = !(*cursor_locked && !modal_open);
        if copts.visible != want_vis {
            copts.visible = want_vis;
        }
    }

    if rig.smoke_override {
        let cos_p = rig.pitch.cos();
        let offset = Vec3::new(
            rig.radius * cos_p * rig.yaw.sin(),
            rig.radius * rig.pitch.sin(),
            rig.radius * cos_p * rig.yaw.cos(),
        );
        let cam_pos = rig.focus + offset;
        *tf = Transform::from_translation(cam_pos).looking_at(rig.focus, Vec3::Y);
        return;
    }

    use crate::third_person_camera::CameraStateKind;
    let look_sens = ArenaFollowCamera::fov_scaled_look_sensitivity(0.0055, rig.current_state.fov_deg);
    if !modal_open {
        if *cursor_locked
            || ctx.mouse_btn.pressed(MouseButton::Right)
            || ctx.mouse_btn.pressed(MouseButton::Middle)
        {
            rig.yaw -= ctx.motion.delta.x * look_sens;
            rig.pitch = (rig.pitch + ctx.motion.delta.y * look_sens).clamp(-0.65, 1.32);
        }
        let yaw_turn = f32::from(ctx.keys.pressed(KeyCode::ArrowLeft))
            - f32::from(ctx.keys.pressed(KeyCode::ArrowRight));
        let pitch_turn = f32::from(ctx.keys.pressed(KeyCode::ArrowDown))
            - f32::from(ctx.keys.pressed(KeyCode::ArrowUp));
        rig.yaw += yaw_turn * 2.1 * dt;
        rig.pitch = (rig.pitch + pitch_turn * 1.6 * dt).clamp(-0.65, 1.32);

        let scroll_y = match ctx.scroll.unit {
            MouseScrollUnit::Line => ctx.scroll.delta.y * 0.8,
            MouseScrollUnit::Pixel => ctx.scroll.delta.y * 0.02,
        };
        if rig.current_state_kind == CameraStateKind::Scope {
            *scope_zoom_bias = (*scope_zoom_bias - scroll_y * 2.5).clamp(-10.0, 14.0);
        } else {
            rig.user_zoom_offset = (rig.user_zoom_offset - scroll_y).clamp(-1.8, 34.0);
            rig.radius = (rig.radius - scroll_y).clamp(2.2, 42.0);
        }
    }

    let (
        av_pos,
        moving,
        sprinting,
        crouching,
        prone,
        scope_toggled,
        ads_blend,
        recoil_pitch,
        recoil_yaw,
    ) = match avatar_q.single() {
        Ok((av_tf, base_opt, pc_opt)) => (
            av_tf.translation,
            base_opt.is_some_and(|b| b.move_xz.length_squared() > 0.04),
            base_opt.is_some_and(|b| b.sprinting),
            pc_opt.is_some_and(|p| p.crouch_toggled),
            pc_opt.is_some_and(|p| p.prone_toggled),
            pc_opt.is_some_and(|p| p.scope_toggled),
            pc_opt.map_or(0.0, |p| p.ads_blend),
            pc_opt.map_or(0.0, |p| p.recoil_pitch),
            pc_opt.map_or(0.0, |p| p.recoil_yaw),
        ),
        Err(_) => (Vec3::ZERO, false, false, false, false, false, 0.0, 0.0, 0.0),
    };

    let base_optic_fov = ctx
        .bag_opt
        .as_deref()
        .map_or(26.0, |b| b.active_scope_fov_deg());
    let optic_fov = (base_optic_fov + *scope_zoom_bias).clamp(10.0, 44.0);
    let scope_height = if prone {
        0.50
    } else if crouching {
        1.14
    } else {
        1.62
    };
    rig.list_data.states[CameraStateKind::Scope as usize].fov_deg = optic_fov;
    rig.list_data.states[CameraStateKind::Scope as usize].height = scope_height;
    if rig.current_state_kind == CameraStateKind::Scope {
        rig.current_state.fov_deg = optic_fov;
        rig.current_state.height = scope_height;
    } else {
        *scope_zoom_bias = 0.0;
    }
    let next_state = if ctx.client.hp == 0 {
        CameraStateKind::Dead
    } else if let Some(vk) = ctx.survival.active_vehicle_kind {
        if vk == VehicleKind::GunshipHeli {
            CameraStateKind::Helicopter
        } else if vk.is_tank() {
            CameraStateKind::Tank
        } else if vk.is_watercraft() {
            CameraStateKind::Boat
        } else {
            CameraStateKind::CarGo
        }
    } else if ctx.survival.in_water {
        CameraStateKind::Swim
    } else if matches!(ctx.survival.active_item(), HotbarItem::Build(_)) {
        CameraStateKind::Build
    } else if ads_blend > 0.35 && scope_toggled {
        CameraStateKind::Scope
    } else if ads_blend > 0.35 {
        CameraStateKind::Aim
    } else if prone {
        CameraStateKind::Prone
    } else if crouching {
        CameraStateKind::Crouch
    } else if moving && sprinting {
        CameraStateKind::StandRush
    } else {
        CameraStateKind::Stand
    };
    if rig.change_state(next_state) {
        ctx.client.send_camera_state(next_state as u8);
    }

    let aspect = ctx
        .windows
        .iter()
        .next()
        .map_or(16.0 / 9.0, |w| w.width() / w.height().max(1.0));
    let structures: Vec<_> = ctx.client.structures.values().cloned().collect();
    let (new_tf, fov_deg) = rig.camera_movement(
        av_pos,
        ads_blend,
        recoil_pitch,
        recoil_yaw,
        aspect,
        ctx.terrain_opt.as_deref(),
        &structures,
        dt,
        ctx.time.elapsed_secs(),
    );
    *tf = new_tf;
    if let Some(mut proj) = proj_opt
        && let Projection::Perspective(ref mut persp) = *proj
    {
        persp.fov = fov_deg.to_radians();
    }
}

#[allow(dead_code)]
pub(crate) fn spawn_tracer_beam(
    commands: &mut Commands,
    shared: &ArenaSharedAssets,
    start: Vec3,
    end: Vec3,
) {
    spawn_colored_beam(
        commands,
        shared,
        start,
        end,
        shared.tracer_mat.clone(),
        1.0,
        0.08,
    );
}

pub(crate) fn spawn_colored_beam(
    commands: &mut Commands,
    shared: &ArenaSharedAssets,
    start: Vec3,
    end: Vec3,
    mat: Handle<StandardMaterial>,
    thickness: f32,
    ttl: f32,
) {
    let delta = end - start;
    let len = delta.length().max(0.2);
    let mid = (start + end) * 0.5;
    let dir = delta / len;
    let rot = Quat::from_rotation_arc(Vec3::Z, dir);
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        TracerFx { ttl },
        Mesh3d(shared.tracer_mesh.clone()),
        MeshMaterial3d(mat),
        Transform::from_translation(mid)
            .with_rotation(rot)
            .with_scale(Vec3::new(thickness, thickness, len)),
    ));
}

pub(crate) fn spawn_particle_burst(
    commands: &mut Commands,
    shared: &ArenaSharedAssets,
    origin: Vec3,
    count: usize,
    speed: f32,
    mat: Handle<StandardMaterial>,
) {
    for i in 0..count {
        let theta = (i as f32 / count.max(1) as f32) * std::f32::consts::TAU;
        let elev = 0.55 + ((i * 37) % 10) as f32 * 0.08;
        let vel = Vec3::new(
            theta.cos() * speed * 0.65,
            elev * speed,
            theta.sin() * speed * 0.65,
        );
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            ParticleBurstFx {
                vel,
                ttl: 0.36,
                max_ttl: 0.36,
            },
            Mesh3d(shared.particle_mesh.clone()),
            MeshMaterial3d(mat.clone()),
            Transform::from_translation(origin),
        ));
    }
}

/// Ensures [`MAX_PLAYERS`] remains linked across InGame UI telemetry.
#[allow(dead_code)]
fn _max_players_ref() -> usize {
    MAX_PLAYERS
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn coaxial_heli_rotors_counter_rotate_around_vertical_mast() {
        let mut world = World::new();
        let rest_rot = Quat::from_xyzw(-std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2);
        let root = world.spawn((Name::new("npc_wuzhuangzhishengji_1"), Transform::IDENTITY)).id();
        let mut r1 = Entity::PLACEHOLDER;
        let mut r2 = Entity::PLACEHOLDER;
        world.entity_mut(root).with_children(|p| {
            r1 = p
                .spawn((
                    Name::new("npc_wuzhuangzhishengji_1_luoxuanjiang_1"),
                    Transform::from_rotation(rest_rot),
                ))
                .id();
            r2 = p
                .spawn((
                    Name::new("npc_wuzhuangzhishengji_1_luoxuanjiang_2"),
                    Transform::from_rotation(rest_rot),
                ))
                .id();
        });

        let step = 0.5_f32;
        world
            .run_system_once(
                move |children_q: Query<&Children>,
                      names_q: Query<&Name>,
                      mut tf_q: Query<&mut Transform, Without<SpawnedVehicleVisual>>| {
                    let children = children_q.get(root).unwrap();
                    spin_heli_rotors_recursive(children, &children_q, &names_q, &mut tf_q, step);
                },
            )
            .unwrap();

        let rot1 = world.get::<Transform>(r1).unwrap().rotation;
        let rot2 = world.get::<Transform>(r2).unwrap().rotation;
        // Rotor forward (+Z in local mesh space -> +Y mast in parent space) must stay upright.
        assert!((rot1 * Vec3::Z - Vec3::Y).length() < 1e-4);
        assert!((rot2 * Vec3::Z - Vec3::Y).length() < 1e-4);
        // Horizontal blade axes counter-rotate by opposite yaw angles around Y.
        let blade1 = rot1 * Vec3::X;
        let blade2 = rot2 * Vec3::X;
        assert!((blade1.z - (-step.sin())).abs() < 1e-4);
        assert!((blade2.z - step.sin()).abs() < 1e-4);
        assert!((blade1.y).abs() < 1e-4 && (blade2.y).abs() < 1e-4);
    }
}
