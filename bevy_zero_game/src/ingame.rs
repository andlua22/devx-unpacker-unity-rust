//! Phase 3 networked `InGame` survival vertical slice:
//! - Streams real exported `lite4.0.apk` terrain chunks (`a-55..d-02`) via [`TerrainColliderGrid`]
//! - Replicates up to 100 players/bots over real island elevation and placed buildings
//! - Supports resource gathering (trees, ore boulders, crates), grid/socket building placement
//!   (`diji_lv1..gongzuotai_lv1`), tier upgrades (`Lv.1..Lv.5`), hinged doors (`[E]`), crafting
//!   (`[Tab]`), and hitscan combat + VFX tracers (`Pure Bevy 0.20`).

use std::collections::{HashMap, HashSet};

use bevy::asset::RenderAssetUsages;
use bevy::camera::ClearColorConfig;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::system::SystemParam;
use bevy::gltf::Gltf;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::ui_widgets::Button;

use crate::actor_rig::{
    AnimState, BoundActorRole, BoundAnimationSet, CharacterAnimDriver, SceneOfGltf, UsesBakedGltfAnim,
    animate_bip001_rigs, apply_character_skin_and_hair_tints, bind_native_character_animations,
    bind_rigid_character_hair, build_gltf_animation_set, drive_native_character_animations,
    find_hand_socket_entity, pick_clip_for_state, retarget_native_character_parts,
    spawn_modular_character_from_profile,
};
use crate::battle::BattleLoadingSet;
use crate::builder_manager::{
    device_part, held_devices, part_ops, part_shortage, use_device_slot,
    BuildPartCatalog, BuilderManagerState, BuilderOpKind, PlacementStock, evaluate_build_placement, item_name,
    upgrade_offer,
};
use crate::config::{
    AssetManifest, GameConfigs, KeybindProfile, LocalizationDb, PlayerProfileSave,
};
use crate::net::protocol::{
    BTN_AIM, BTN_ATTACK, BTN_CROUCH, BTN_HAS_GUN, BTN_JUMP, BTN_MELEE, BTN_PRONE, BTN_RELOAD,
    BTN_SPRINT, MAX_PLAYERS, OP_CANCEL_USE, OP_CONSUME_BANDAGE, OP_DRINK, OP_ROLL, OP_ENTER_EXIT_VEHICLE, OP_HIT_ENEMY,
    BagAction, OP_HIT_VEHICLE, OP_REFUEL_OR_TOGGLE_POWER, OP_ROTATE_BUILD,
    OP_TOGGLE_DOOR, OP_UPGRADE_BUILD, OP_RESCUE, PLAYER_ANIM_DOWNED, PLAYER_ANIM_SLEEPING, USE_RESCUE,
    ContainerKind,
};
use crate::sim::downed::RESCUE_REACH;
use crate::net::transport::{NetClientState, NetServerHandle};
use crate::ported::runtime::{ClosePorted, Modal, Modals, PortedSystems};
use crate::prop_anim::{PropClips, drive_prop_clips};
use crate::ui::aim_info::{
    AIM_CAMERA_REACH, aim_info, dead_player_boxes, monster_name, structure_name, vehicle_name,
};
use crate::ui::alert_box::MessageBoxState;
use crate::sim::{NodeHit, needed_tool, swing_reach};
use crate::weapons::swing_tool;
use crate::sim::ids::part_id;
use crate::sim::survival::{fresh_water, near_water};
use crate::sim::tables::GameTables;
use crate::scene_objects::{MapSceneObjectsDb, StreamedSceneObject};
use crate::states::{AppState, InGameRoot};
use crate::survival::{
    DoorLeaf, HotbarItem, SurvivalSessionState, apply_structure_tier_and_door_pose, swing_doors,
};
use crate::vehicle_combat::VehicleCombatTable;
use crate::world_physics::{
    LootDropKind,
    BASE_MAP_ID, BuildPieceKind, EnemyKind, ReplicatedEnemy,
    NodeField, TerrainColliderGrid, VehicleKind, WATER_SWIM_DEPTH, WorldHitTarget,
    generate_default_resource_nodes, raycast_vehicles, raycast_world, remove_barred_nodes, scene_node_ids,
    water_depth_at,
};

const NODE_RENDER_RADIUS: f32 = 12_000.0;

#[derive(Component)]
pub(crate) struct LocalArenaAvatar;

#[derive(Component, Default)]
struct PoseBlend {
    tick: Option<u32>,
    from: Vec3,
    fraction: f32,
    duration: f32,
}

impl PoseBlend {
    fn sample(&mut self, tick: u32, rendered: Vec3, target: Vec3, dt: f32) -> Vec3 {
        if self.tick != Some(tick) {
            let ticks = self.tick.map_or(0, |last| tick.wrapping_sub(last));
            self.tick = Some(tick);
            self.from = rendered;
            self.fraction = if ticks == 0 || ticks > 6 || rendered.distance_squared(target) > 16.0 { 1.0 } else { 0.0 };
            self.duration = ticks.clamp(1, 6) as f32 / crate::net::protocol::TICK_HZ as f32;
        }
        self.fraction = (self.fraction + dt / self.duration).min(1.0);
        self.from.lerp(target, self.fraction)
    }
}

#[derive(Component)]
pub(crate) struct LocalArenaWeaponMount {
    held_id: u16,
}

/// Keeps the visible weapon model attached to the avatar's hand socket before weapon input runs.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct WeaponSocketSync;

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
    /// The model of a loot box or ore still shows the meshes that are not its body.
    untrimmed: bool,
}

/// The model of a loot box has a shadow proxy, a shine copy of its body and a low detail
/// copy, and an ore has a shadow proxy, all opaque as exported. They are hidden once the
/// model has spawned. The proxy (`shadow`) only casts in the original [observed: ShadowsOnly
/// in the prefabs, so it is no blob shadow]; here the body casts.
fn hide_node_helpers_system(
    mut commands: Commands,
    mut boxes_q: Query<(Entity, &mut SpawnedResourceVisual)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
) {
    for (root, mut visual) in &mut boxes_q {
        if !visual.untrimmed {
            continue;
        }
        for entity in children_q.iter_descendants(root) {
            let Ok(name) = names_q.get(entity) else {
                continue;
            };
            let name = name.as_str().to_ascii_lowercase();
            if name.starts_with("shadow") || name.starts_with("liuguang") || name.contains("_lod") {
                commands.entity(entity).insert(Visibility::Hidden);
                visual.untrimmed = false;
            }
        }
    }
}

/// A part's own texture as the other parts of a base show theirs, without a highlight. Its alpha
/// is the original's smoothness, so it is drawn opaque.
fn part_material(asset_server: &AssetServer, texture: &'static str) -> StandardMaterial {
    StandardMaterial {
        base_color_texture: Some(asset_server.load(texture)),
        perceptual_roughness: 1.0,
        reflectance: 0.0,
        ..default()
    }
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
    vel: Vec3,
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
    /// Seconds since the monster was seen to die; infinite for one first seen dead.
    dead_secs: f32,
    vfx_cd: f32,
    /// `None` for a vehicle boss.
    gltf_handle: Option<Handle<Gltf>>,
    anim_bound: bool,
}

#[derive(Component)]
struct SpawnedLootVisual {
    id: u16,
    base_y: f32,
    /// A sack bobs and turns [designed]; a crate stands still.
    floats: bool,
    /// The sack's model has spawned with its shine for a skin.
    undressed: bool,
}

/// The sack's own texture. The model names it second, after the shine that the original
/// draws over the same mesh [observed in the export of `wupin_madai_low`], and a mesh
/// takes one material.
const SACK_SKIN: &str = "models/wupin_madai_low.glb#Material1/std";

fn dress_loot_sacks_system(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut sacks_q: Query<(Entity, &mut SpawnedLootVisual)>,
    children_q: Query<&Children>,
    meshes_q: Query<(), With<Mesh3d>>,
) {
    for (root, mut visual) in &mut sacks_q {
        if !visual.undressed {
            continue;
        }
        for entity in children_q.iter_descendants(root) {
            if meshes_q.contains(entity) {
                let skin: Handle<StandardMaterial> = asset_server.load(SACK_SKIN);
                commands.entity(entity).insert(MeshMaterial3d(skin));
                visual.undressed = false;
            }
        }
    }
}

#[derive(Resource)]
#[allow(dead_code)]
pub(crate) struct ArenaSharedAssets {
    harpoon_preview_mesh: Handle<Mesh>,
    harpoon_preview_material: Handle<StandardMaterial>,
    pub(crate) peer_mesh: Handle<Mesh>,
    pub(crate) bot_mat: Handle<StandardMaterial>,
    pub(crate) human_mat: Handle<StandardMaterial>,
    ghost_mat_ok: Handle<StandardMaterial>,
    ghost_mat_bad: Handle<StandardMaterial>,
    pub(crate) tracer_mesh: Handle<Mesh>,
    pub(crate) tracer_mat: Handle<StandardMaterial>,
    pub(crate) tracer_rocket_mat: Handle<StandardMaterial>,
    pub(crate) tracer_electric_mat: Handle<StandardMaterial>,
    pub(crate) decal_mesh: Handle<Mesh>,
    pub(crate) decal_scorch_mat: Handle<StandardMaterial>,
    pub(crate) decal_metal_mat: Handle<StandardMaterial>,
    pub(crate) decal_wood_mat: Handle<StandardMaterial>,
    pub(crate) particle_mesh: Handle<Mesh>,
    pub(crate) spark_mat: Handle<StandardMaterial>,
    pub(crate) chip_mat: Handle<StandardMaterial>,
    pub(crate) blood_mat: Handle<StandardMaterial>,
    pub(crate) electric_mat: Handle<StandardMaterial>,
    pub(crate) base_nodes: NodeField,
    /// The node of each scene object that is one, by its instance.
    scene_nodes: std::collections::HashMap<u32, u16>,
    _pinned_node_scenes: Vec<Handle<WorldAsset>>,
    bag_mat: Handle<StandardMaterial>,
    bed_mat: Handle<StandardMaterial>,
}

impl ArenaSharedAssets {
    /// The material of a part whose model has none.
    fn bare_part_material(&self, kind: BuildPieceKind) -> Option<&Handle<StandardMaterial>> {
        match kind {
            BuildPieceKind::SleepingBag => Some(&self.bag_mat),
            BuildPieceKind::Bed => Some(&self.bed_mat),
            _ => None,
        }
    }
}

#[derive(Component)]
pub(crate) struct SpawnedVehicleVisual {
    pub(crate) id: u16,
    pub(crate) cfg_id: i32,
    pub(crate) kind: crate::world_physics::VehicleKind,
    rotor_phase: f32,
    engine_sfx_cd: f32,
    was_driven: bool,
}

/// Registers the Phase 3 & 4 playable island arena, terrain streamer, AI enemies/bosses,
/// turrets, loot drops, spatial audio, and net sync.
pub struct InGamePlugin;

/// Mirrors the open modal screens and the confirm box into the survival state,
/// which every gate on the cursor, movement and fire reads.
fn sync_modal_state(
    modals: Res<Modals>,
    message_box: Option<Res<MessageBoxState>>,
    mut survival: ResMut<SurvivalSessionState>,
    map: Option<ResMut<crate::ui::battle_map::BattleMapState>>,
    mut covered: Local<bool>,
) {
    // The bag and the map lie above ported panels: a new modal screen shuts them,
    // unless it is a popup of theirs.
    let was_covered = std::mem::replace(&mut *covered, modals.covers_bag());
    if *covered && !was_covered {
        survival.craft_menu_open = false;
        survival.map_open = false;
        if let Some(mut map) = map {
            map.close();
        }
    }
    let asked = message_box.as_deref().filter(|message| message.open);
    let confirm = asked.is_some();
    let cursor = confirm || modals.frees_cursor();
    let blocks = confirm || modals.blocks_input();
    let demolish = asked.is_some_and(|message| message.tag.starts_with(DEMOLISH_TAG))
        && !modals.blocks_input();
    if (
        survival.modal_cursor,
        survival.modal_blocks_input,
        survival.demolish_question,
    ) != (cursor, blocks, demolish)
    {
        survival.modal_cursor = cursor;
        survival.modal_blocks_input = blocks;
        survival.demolish_question = demolish;
    }
}

/// Esc closes the top modal screen that it may, before anything else reads it.
fn close_modal_on_escape(
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut modals: ResMut<Modals>,
    survival: Res<SurvivalSessionState>,
    message_box: Option<Res<MessageBoxState>>,
    rewards: Option<Res<crate::ui::reward_panel::RewardShowMgr>>,
    gm: Option<Res<crate::ui::gm_panel::GmPanelState>>,
    mut close: MessageWriter<ClosePorted>,
) {
    if !keys.just_pressed(KeyCode::Escape) {
        return;
    }
    // These lie above and answer the key themselves.
    if survival.settings_blocks_input()
        || message_box.is_some_and(|message| message.open)
        || rewards.is_some_and(|rewards| rewards.is_open())
        || gm.is_some_and(|gm| gm.open)
    {
        return;
    }
    let Some((name, Modal::Dialog | Modal::Popup)) = modals.top() else {
        return;
    };
    keys.clear_just_pressed(KeyCode::Escape);
    modals.close(name);
    close.write(ClosePorted(name));
}

fn add_modal_systems(app: &mut App) {
    app.init_resource::<Modals>()
        .add_message::<ClosePorted>()
        .add_systems(
            PreUpdate,
            (
                close_modal_on_escape
                    .after(bevy::input::InputSystems)
                    .after(crate::smoke_scenario::ScenarioInput)
                    .before(crate::settings::sample_actions)
                    .before(PortedSystems),
                sync_modal_state.after(PortedSystems),
            )
                .run_if(in_state(AppState::InGame)),
        );
}

impl Plugin for InGamePlugin {
    fn build(&self, app: &mut App) {
        add_modal_systems(app);
        add_interact_key(app);
        app.add_message::<DemolishAsked>()
            .add_message::<ObjectMenuAsked>()
            .init_resource::<SurvivalSessionState>()
            .add_systems(PostUpdate, crate::actor_rig::anchor_battle_locomotion.after(bevy::app::AnimationSystems)
                .before(TransformSystems::Propagate).run_if(in_state(AppState::InGame)))
            .add_systems(OnEnter(AppState::LoadingScene), enter_ingame_arena)
            .add_systems(OnEnter(AppState::InGame), start_battle_play)
            .add_systems(OnExit(AppState::InGame), exit_ingame_arena)
            .add_systems(Update, autosave_on_timer.run_if(in_state(AppState::InGame)))
            .add_systems(Last, (autosave_on_app_exit, disconnect_on_app_exit).chain().run_if(on_message::<AppExit>))
            .add_systems(OnEnter(AppState::MainLobby), (
                crate::states::despawn_roots_with::<InGameRoot>, cleanup_arena_resources,
            ))
            .add_systems(OnEnter(AppState::LoginLobby), (
                crate::states::despawn_roots_with::<InGameRoot>, cleanup_arena_resources,
            ))
            .add_systems(Update, (
                sync_resource_nodes_system,
                sync_plant_visuals,
                sync_super_ore_visuals,
                hide_felled_scene_nodes,
                hide_node_helpers_system,
                dress_loot_sacks_system,
                sync_replicated_structures_system,
                sync_replicated_enemies_system,
                bind_and_drive_enemy_anims_system,
                sync_replicated_loot_drops_system,
                sync_replicated_vehicles_system,
                sync_ingame_weapon_socket.in_set(WeaponSocketSync),
                reconcile_local_avatar_system,
                bind_native_character_animations,
                retarget_native_character_parts,
                bind_rigid_character_hair,
                apply_character_skin_and_hair_tints,
            ).in_set(BattleLoadingSet::PrepareWorld)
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
                (swing_doors, drive_prop_clips).run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                (
                    handle_ingame_hotkeys_and_actions,
                    crate::weapons::sync_active_equipment.in_set(crate::weapons::ResolveEquipment),
                    sync_resource_nodes_system,
                    sync_plant_visuals,
                    sync_super_ore_visuals,
                    hide_felled_scene_nodes,
                    hide_node_helpers_system,
                dress_loot_sacks_system,
                    sync_replicated_structures_system,
                    sync_replicated_enemies_system,
                    bind_and_drive_enemy_anims_system,
                    sync_replicated_loot_drops_system,
                    sync_replicated_vehicles_system,
                    sync_ingame_weapon_socket.in_set(WeaponSocketSync),
                )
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
                    .in_set(InGameSimSet::Animation)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(
                Update,
                arena_camera_controller_system
                    .in_set(InGameSimSet::Camera)
                    .run_if(in_state(AppState::InGame)),
            )
            .add_systems(PostUpdate, replace_streamed_water.after(TransformSystems::Propagate).run_if(resource_exists::<TerrainColliderGrid>));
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
    images: ResMut<'w, Assets<Image>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    water_mats: ResMut<'w, Assets<bevy_atmos::water::WaterMaterial>>,
    server_opt: Option<ResMut<'w, NetServerHandle>>,
}

fn enter_ingame_arena(mut commands: Commands, mut ctx: ArenaEnterCtx) {
    *ctx.survival = SurvivalSessionState::default();
    let active_map_id = ctx
        .war_choice
        .selected_battle
        .as_ref()
        .map(|b| b.map_id)
        .or_else(|| ctx.server_opt.as_deref().map(|s| s.world.terrain.map_id))
        .unwrap_or(1);
    let map_spec = crate::world_physics::map_world_spec(active_map_id);
    if let Some(battle) = &ctx.war_choice.selected_battle {
        // The server forces the same on the base map.
        let on_base = map_spec.map_id == BASE_MAP_ID;
        ctx.survival.craft_mode = match battle.game_mode {
            _ if on_base => crate::crafting::CraftMode::Island,
            13 | 14 => crate::crafting::CraftMode::Civilization,
            15 | 16 => crate::crafting::CraftMode::Firepower,
            18 => crate::crafting::CraftMode::Nostalgia,
            _ => crate::crafting::CraftMode::Island,
        };
        ctx.survival.battle_mode = if on_base || battle.game_mode == 9 {
            9
        } else {
            0
        };
    }
    if let Some(ref mut srv) = ctx.server_opt {
        let mode_id = ctx
            .war_choice
            .selected_battle
            .as_ref()
            .map_or(1, |b| i32::from(b.game_mode));
        if srv.world.terrain.map_id != map_spec.map_id {
            srv.world.configure_battle_session(
                map_spec.map_id,
                crate::net::gs::BattleModeRules::from_mode(mode_id, Some(&ctx.configs)),
            );
        }
        let local_owner_id = ctx.client.local_player_id.unwrap_or(1);
        if let Some((line, secs)) =
            srv.world.restore_saved_base(&ctx.profile.account_name, local_owner_id)
        {
            ctx.survival.status_banner = line;
            ctx.survival.status_banner_secs = secs;
        }
    }
    let terrain = TerrainColliderGrid::load_for_map(map_spec.map_id);
    let mut base_nodes = generate_default_resource_nodes(&terrain);
    let mode_id = ctx.war_choice.selected_battle.as_ref().map_or(1, |battle| i32::from(battle.game_mode));
    remove_barred_nodes(&mut base_nodes, mode_id);
    let spawn_xz = terrain.spawn_xz;
    let sea_y = terrain.sea_level_y;
    let spawn_ground = terrain.ground_y(spawn_xz.x, spawn_xz.y);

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
        "Baked {} terrain triangles across map {} ({}) chunks for pure-Bevy physics",
        terrain.triangle_count(),
        terrain.map_id,
        map_spec.name_en,
    );

    commands.insert_resource(ArenaSharedAssets {
        harpoon_preview_mesh: ctx.meshes.add(Rectangle::new(0.85, 0.85)),
        harpoon_preview_material: ctx.materials.add(StandardMaterial {
            base_color_texture: Some(ctx.asset_server.load("ui/yuchaqiang.png")),
            alpha_mode: AlphaMode::Mask(0.4), cull_mode: None, double_sided: true, ..default()
        }),
        peer_mesh: ctx.meshes.add(Capsule3d::new(0.34, 1.05)),
        bag_mat: ctx.materials.add(part_material(&ctx.asset_server, "models/component_shuidai_10001_d.png")),
        bed_mat: ctx.materials.add(part_material(&ctx.asset_server, "models/component_danrenchuang_d.png")),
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
        tracer_mesh: ctx.meshes.add(build_crossed_tracer_ribbon_mesh(0.015)),
        tracer_mat: {
            let streak_tex = ctx.images.add(build_soft_tracer_streak_image([255, 224, 128]));
            ctx.materials.add(StandardMaterial {
                base_color: Color::srgba(1.0, 0.90, 0.48, 0.95),
                base_color_texture: Some(streak_tex),
                emissive: LinearRgba::rgb(2.6, 1.7, 0.45),
                alpha_mode: AlphaMode::Add,
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            })
        },
        tracer_rocket_mat: {
            let streak_tex = ctx.images.add(build_soft_tracer_streak_image([255, 168, 72]));
            ctx.materials.add(StandardMaterial {
                base_color: Color::srgba(1.0, 0.68, 0.24, 0.96),
                base_color_texture: Some(streak_tex),
                emissive: LinearRgba::rgb(3.2, 1.35, 0.25),
                alpha_mode: AlphaMode::Add,
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            })
        },
        tracer_electric_mat: {
            let streak_tex = ctx.images.add(build_soft_tracer_streak_image([96, 236, 255]));
            ctx.materials.add(StandardMaterial {
                base_color: Color::srgba(0.35, 0.94, 1.0, 0.95),
                base_color_texture: Some(streak_tex),
                emissive: LinearRgba::rgb(0.8, 3.0, 4.4),
                alpha_mode: AlphaMode::Add,
                unlit: true,
                cull_mode: None,
                double_sided: true,
                ..default()
            })
        },
        decal_mesh: ctx.meshes.add(Rectangle::new(1.0, 1.0)),
        decal_scorch_mat: {
            let tex = ctx.images.add(build_circular_impact_decal_image([72, 66, 58]));
            ctx.materials.add(StandardMaterial {
                base_color_texture: Some(tex),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 0.95,
                metallic: 0.0,
                cull_mode: None,
                double_sided: true,
                depth_bias: 18.0,
                ..default()
            })
        },
        decal_metal_mat: {
            let tex = ctx.images.add(build_circular_impact_decal_image([148, 156, 166]));
            ctx.materials.add(StandardMaterial {
                base_color_texture: Some(tex),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 0.42,
                metallic: 0.65,
                cull_mode: None,
                double_sided: true,
                depth_bias: 18.0,
                ..default()
            })
        },
        decal_wood_mat: {
            let tex = ctx.images.add(build_circular_impact_decal_image([128, 92, 54]));
            ctx.materials.add(StandardMaterial {
                base_color_texture: Some(tex),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 0.88,
                metallic: 0.0,
                cull_mode: None,
                double_sided: true,
                depth_bias: 18.0,
                ..default()
            })
        },
        particle_mesh: ctx.meshes.add(Sphere::new(0.030).mesh().uv(8, 6)),
        spark_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgba(1.0, 0.76, 0.28, 0.90),
            emissive: LinearRgba::rgb(2.6, 1.35, 0.22),
            alpha_mode: AlphaMode::Add,
            unlit: true,
            ..default()
        }),
        chip_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgba(0.58, 0.46, 0.34, 0.82),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.88,
            ..default()
        }),
        blood_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgba(0.82, 0.12, 0.12, 0.88),
            alpha_mode: AlphaMode::Blend,
            perceptual_roughness: 0.55,
            ..default()
        }),
        electric_mat: ctx.materials.add(StandardMaterial {
            base_color: Color::srgba(0.28, 0.92, 1.0, 0.90),
            emissive: LinearRgba::rgb(0.6, 2.8, 4.2),
            alpha_mode: AlphaMode::Add,
            unlit: true,
            ..default()
        }),
        scene_nodes: scene_node_ids(&MapSceneObjectsDb::load_for_map(map_spec.map_id), &base_nodes),
        base_nodes: base_nodes.into(),
        _pinned_node_scenes: crate::world_physics::RESOURCE_KINDS
            .iter()
            .map(|kind| kind.glb_asset_path())
            .chain(crate::world_physics::LOOT_BOXES.iter().map(|spec| spec.model))
            .map(|path| ctx.asset_server.load(format!("{path}#Scene0")))
            .collect(),
    });
    commands.insert_resource(terrain);

    let (sky_color, fog_color, sun_lux) = match map_spec.map_id {
        5 => (
            Color::srgb(0.50, 0.76, 0.96),
            Color::srgba(0.64, 0.84, 0.96, 1.0),
            5_600.0,
        ),
        3 => (
            Color::srgb(0.42, 0.67, 0.90),
            Color::srgba(0.58, 0.76, 0.92, 1.0),
            5_100.0,
        ),
        6 => (
            Color::srgb(0.38, 0.79, 0.96),
            Color::srgba(0.56, 0.86, 0.97, 1.0),
            5_800.0,
        ),
        _ => (
            Color::srgb(0.46, 0.72, 0.94),
            Color::srgba(0.62, 0.80, 0.95, 1.0),
            5_400.0,
        ),
    };

    let rig = ArenaFollowCamera::new(
        Vec3::new(
            spawn_xz.x + 0.42 * 0.15_f32.cos(),
            spawn_ground + 1.68,
            spawn_xz.y - 0.42 * 0.15_f32.sin(),
        ),
        0.15,
        0.22,
        4.8,
    );
    commands.insert_resource(crate::day_night::settings(ctx.client.server_tick, map_spec.map_id));
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        Camera3d::default(),
        bevy::camera::Hdr,
        bevy::core_pipeline::prepass::DepthPrepass,
        bevy::pbr::ContactShadows::default(),
        bevy_atmos::AtmosCamera,
        crate::day_night::OutdoorFog(fog_color),
        AmbientLight { brightness: 195.0, color: Color::srgb(0.80, 0.88, 1.0), ..default() },
        SpatialListener::new(1.8),
        Camera {
            order: -1,
            clear_color: ClearColorConfig::Custom(sky_color),
            ..default()
        },
        DistanceFog {
            color: fog_color,
            falloff: FogFalloff::Linear {
                start: 900.0,
                end: 3400.0,
            },
            ..default()
        },
        Tonemapping::TonyMcMapface,
        Transform::from_xyz(spawn_xz.x, spawn_ground + 4.0, spawn_xz.y + 6.0)
            .looking_at(rig.focus, Vec3::Y),
        rig,
    ));

    let sun_target = Vec3::new(spawn_xz.x, spawn_ground, spawn_xz.y);
    commands.spawn((
        bevy_atmos::AtmosSun,
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        DirectionalLight {
            illuminance: sun_lux,
            shadow_maps_enabled: true,
            contact_shadows_enabled: true,
            ..default()
        },
        Transform::from_xyz(spawn_xz.x + 42.0, spawn_ground + 26.0, spawn_xz.y + 24.0)
            .looking_at(sun_target, Vec3::Y),
    ));

    let ocean_mesh = ctx
        .meshes
        .add(Plane3d::default().mesh().size(16000.0, 16000.0));
    let ocean_mat = ctx
        .water_mats
        .add(bevy_atmos::water::water_material(Color::srgba(0.075, 0.34, 0.41, 0.72)));
    commands.spawn((
        InGameRoot,
        OceanWaterSurface,
        bevy::light::NotShadowCaster,
        DespawnOnExit(AppState::InGame),
        Name::new("IslandOceanPlane"),
        Mesh3d(ocean_mesh),
        MeshMaterial3d(ocean_mat),
        Transform::from_xyz(
            map_spec.map_center_xz.x,
            sea_y,
            map_spec.map_center_xz.y,
        ),
    ));

    // Real 3D GLB build hologram ghost root (populated dynamically per `BuildPieceKind`).
    let _ = ghost_mesh;
    commands.spawn((
        InGameRoot,
        DespawnOnExit(AppState::InGame),
        BuildGhostPreview::default(),
        Name::new("BuildGhostPreview"),
        Visibility::Hidden,
        Transform::from_xyz(spawn_xz.x, spawn_ground, spawn_xz.y),
    ));

    // Customized modular survivor avatar (`PlayerProfileSave`): body + head + gloves + shoes + hair.
    commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            LocalArenaAvatar,
            PoseBlend::default(),
            crate::player_controller::BasePlayerController::new_local(1),
            crate::player_controller::PlayerController::default(),
            CharacterAnimDriver {
                sex_male: ctx.profile.sex_male,
                ..default()
            },
            UsesBakedGltfAnim,
            Name::new("LocalPlayerAvatar"),
            Visibility::default(),
            Transform::from_xyz(spawn_xz.x, spawn_ground, spawn_xz.y),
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
    audio.play_music_bg("bgm_wenmingchongqi", 0.28);
}

/// How often a local session saves the player. [DESIGNED]
const AUTOSAVE_SECS: f32 = 60.0;

/// Saves the local player to the base file, when this game hosts the session. Remote players stay
/// in the server's memory.
fn autosave_local_session(server: Option<&NetServerHandle>, client: Option<&NetClientState>) {
    if let (Some(server), Some(owner)) = (server, client.and_then(|client| client.local_player_id)) {
        server.world.autosave(owner);
    }
}

fn autosave_on_timer(
    time: Res<Time<Real>>,
    mut since: Local<f32>,
    server: Option<Res<NetServerHandle>>,
    client: Res<NetClientState>,
) {
    *since += time.delta_secs();
    if *since >= AUTOSAVE_SECS {
        *since = 0.0;
        autosave_local_session(server.as_deref(), Some(&client));
    }
}

/// [`autosave_local_session`] for a player who is leaving.
fn save_on_leaving(server: Option<&mut NetServerHandle>, client: Option<&NetClientState>) {
    if let (Some(server), Some(owner)) = (server, client.and_then(|client| client.local_player_id)) {
        server.world.autosave_leaving(owner);
    }
}

fn autosave_on_app_exit(mut server: Option<ResMut<NetServerHandle>>, client: Option<Res<NetClientState>>) {
    save_on_leaving(server.as_deref_mut(), client.as_deref());
}

/// A closed window leaves the server like the exit to the lobby does, so that the character
/// is put away at once.
fn disconnect_on_app_exit(client: Option<ResMut<NetClientState>>) {
    if let Some(mut client) = client {
        client.disconnect();
    }
}

fn exit_ingame_arena(
    commands: Commands,
    mut server: Option<ResMut<NetServerHandle>>,
    mut client: ResMut<NetClientState>,
    mut session: ResMut<SurvivalSessionState>,
) {
    session.settings_open = false;
    session.settings_input_guard = false;
    // Before the server hears that the player left, which takes the player out of its world.
    save_on_leaving(server.as_deref_mut(), Some(&client));
    client.disconnect();
    cleanup_arena_resources(commands);
}

fn cleanup_arena_resources(mut commands: Commands) {
    commands.remove_resource::<bevy_atmos::AtmosSettings>();
    commands.remove_resource::<ArenaSharedAssets>();
    commands.remove_resource::<TerrainColliderGrid>();
}

#[derive(Component)]
struct OceanWaterSurface;

fn covered_by_ocean(bounds: &bevy::camera::primitives::Aabb, transform: &GlobalTransform, sea: f32) -> bool {
    let world = transform.affine();
    let axes = world.matrix3;
    let half_height = Vec3::new(axes.x_axis.y, axes.y_axis.y, axes.z_axis.y).abs().dot(bounds.half_extents.into());
    world.transform_point3a(bounds.center).y + half_height <= sea + 0.01
}

#[allow(clippy::type_complexity)]
fn replace_streamed_water(
    mut commands: Commands,
    terrain: Res<TerrainColliderGrid>,
    ocean: Query<&MeshMaterial3d<bevy_atmos::water::WaterMaterial>, With<OceanWaterSurface>>,
    meshes: Query<(Entity, Option<&bevy::gltf::GltfMaterialName>, &GlobalTransform, Option<&bevy::camera::primitives::Aabb>), Added<MeshMaterial3d<StandardMaterial>>>,
    parents: Query<&ChildOf>, names: Query<&Name>, chunks: Query<(), With<crate::large_scene::StreamedChunkEntity>>,
) {
    let Ok(material) = ocean.single() else { return; };
    for (entity, source, transform, bounds) in &meshes {
        let mut water = false;
        for ancestor in std::iter::once(entity).chain(parents.iter_ancestors(entity)) {
            water |= names.get(ancestor).is_ok_and(|name| crate::world_physics::map_water_node(name));
            if chunks.contains(ancestor) {
                if water {
                    if source.is_some_and(|name| name.0.eq_ignore_ascii_case("water_Back")) ||
                        bounds.is_some_and(|bounds| covered_by_ocean(bounds, transform, terrain.sea_level_y)) {
                        commands.entity(entity).try_insert(Visibility::Hidden);
                    } else {
                        commands.entity(entity).try_remove::<MeshMaterial3d<StandardMaterial>>().try_insert((material.clone(), bevy::light::NotShadowCaster));
                    }
                }
                break;
            }
        }
    }
}

#[derive(SystemParam)]
struct InGameInputCtx<'w> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    actions: Res<'w, crate::settings::GameActions>,
    configs: Res<'w, GameConfigs>,
    l10n: Res<'w, LocalizationDb>,
    profile: Res<'w, PlayerProfileSave>,
    audio: ResMut<'w, crate::audio_mgr::AudioManager>,
    fx: ResMut<'w, crate::effect_mgr::EffectMgr>,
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
    vehicle_combat_opt: Option<Res<'w, VehicleCombatTable>>,
    demolish: MessageWriter<'w, DemolishAsked>,
    object_menu: MessageWriter<'w, ObjectMenuAsked>,
    interact: ResMut<'w, InteractKey>,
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

/// The control line of a driven vehicle, naming each action's bound key. The skin
/// key K is read straight from the keyboard and has no cfg.PCKeyCodeCfg row.
pub(crate) fn driving_prompt(
    kind: VehicleKind,
    skinned: bool,
    name: &str,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
) -> String {
    let key = |id| crate::settings::action_label(configs, profile, id);
    let skins = skinned && matches!(kind, VehicleKind::HuracanSportsCar | VehicleKind::CustomShopTank | VehicleKind::OffroadJeep);
    let (verb, controls) = if kind.is_aircraft() {
        ("Flying", format!(
            "[{}/{}] Thrust [{}/{}] Yaw [{}/{}] Alt [{}] Cannon",
            key(1), key(2), key(3), key(4), key(900), key(901), key(21),
        ))
    } else if kind.is_watercraft() {
        ("Sailing", format!(
            "[{}/{}] Throttle [{}/{}] Rudder [{}] Boost [{}] Horn",
            key(1), key(2), key(3), key(4), key(508), key(501),
        ))
    } else {
        let drive = format!("[{}/{}] Drive [{}/{}] Steer", key(1), key(2), key(3), key(4));
        let rest = if kind.is_tank() {
            format!("[{}] Cannon [{}] MG", key(21), key(500))
        } else {
            let boost = if kind == VehicleKind::HuracanSportsCar && skinned { "Nitro" } else { "Boost" };
            format!("[{}] {boost} [{}] Horn", key(508), key(501))
        };
        ("Driving", format!("{drive} {rest}"))
    };
    let skin = match kind {
        VehicleKind::OffroadJeep if skins => " [K] Model",
        _ if skins => " [K] Skin",
        _ => "",
    };
    format!("{verb} {name} | {controls}{skin} [{}] Exit", key(11))
}

/// How long the interact key is held before it opens a menu. [DESIGNED]
const HOLD_SECS: f32 = 0.4;
/// [designed] How near a generator under the crosshair starts and stops from the interact key.
const GENERATOR_REACH: f32 = 6.5;

/// The message box tag of the demolish question, followed by the structure's id.
pub(crate) const DEMOLISH_TAG: &str = "demolish:";

/// A structure is to be demolished, once the player has said yes.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemolishAsked(pub u32);

/// The object menu of a structure is to be opened.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectMenuAsked(pub u32);

/// What a press of the interact key came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Tap,
    Hold,
}

/// The interact key between its press and what it did. The input system takes
/// it at the start of a frame, so a frame that does not read the key forgets it.
#[derive(Resource, Default)]
struct InteractKey(Option<f32>);

fn forget_interact_press(mut interact: ResMut<InteractKey>) {
    *interact = InteractKey::default();
}

/// The press of the interact key, which no battle takes into the next one.
fn add_interact_key(app: &mut App) {
    app.init_resource::<InteractKey>()
        .add_systems(OnEnter(AppState::InGame), forget_interact_press);
}

impl InteractKey {
    /// One frame of the key. A key that nothing can be held for stays a tap
    /// however long it is down.
    fn step(&mut self, down: bool, held: bool, dt: f32, has_hold: bool) -> Option<Press> {
        if down {
            self.0 = Some(0.0);
        } else if let Some(time) = &mut self.0 {
            *time += dt;
        }
        let time = self.0?;
        if !held {
            self.0 = None;
            return Some(Press::Tap);
        }
        if has_hold && time >= HOLD_SECS {
            self.0 = None;
            return Some(Press::Hold);
        }
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_ingame_hotkeys_and_actions(
    mut commands: Commands,
    mut ctx: InGameInputCtx,
    cam_q: Query<&Transform, With<ArenaFollowCamera>>,
    avatar_q: LocalAvatarQuery,
    ui_hovered_q: Query<&Hovered, With<Button>>,
    vehicle_visual_q: Query<(Entity, &SpawnedVehicleVisual)>,
    vehicle_children_q: Query<&Children>,
    vehicle_names_q: Query<&Name>,
    vehicle_global_q: Query<&GlobalTransform>,
) {
    let mut interact = std::mem::take(&mut *ctx.interact);
    let dt = ctx.time.delta_secs();
    ctx.survival.attack_cooldown = (ctx.survival.attack_cooldown - dt).max(0.0);
    ctx.survival.swing_secs = (ctx.survival.swing_secs - dt).max(0.0);
    ctx.survival.hit_marker_secs = (ctx.survival.hit_marker_secs - dt).max(0.0);
    if ctx.survival.status_banner_secs > 0.0 {
        ctx.survival.status_banner_secs = (ctx.survival.status_banner_secs - dt).max(0.0);
        if ctx.survival.status_banner_secs <= 0.0 {
            ctx.survival.status_banner.clear();
        }
    }
    ctx.survival.base_power_pct = ctx.client.base_power_pct;
    ctx.survival.aim_info = None;
    ctx.survival.hint_target = false;
    ctx.survival.action_prompt = false;
    ctx.survival.tap_structure_id = None;
    ctx.survival.gather_target = None;
    ctx.survival.hunger = f32::from(ctx.client.battle_status.hunger);
    ctx.survival.thirst = f32::from(ctx.client.battle_status.thirst);
    if let Some(progress) = &ctx.client.progress {
        ctx.survival.oxygen = f32::from(progress.lung);
        ctx.survival.heat = progress.heat;
        let (item, left, total) = (progress.use_item, f32::from(progress.use_left_ms) / 1000.0, f32::from(progress.use_total_ms) / 1000.0);
        ctx.survival.downed_secs = f32::from(progress.downed_left_ms) / 1000.0;
        ctx.survival.dead_secs = f32::from(progress.dead_left_ms) / 1000.0;
        ctx.survival.roll_cooldown = f32::from(progress.roll_cooldown_ms) / 1000.0;
        follow_item_use(&mut ctx, item, left, total);
        let (cooldown, ..) = crate::sim::roll::roll_numbers(&GameTables::shared());
        ctx.survival.rolling = ctx.survival.roll_cooldown > cooldown - crate::sim::roll::ROLL_SECS;
    }
    // cfg.MultiLanguageCfg "Server disconnected": the server has put this player away, or
    // refused him.
    if matches!(ctx.client.phase, crate::net::transport::ClientLinkPhase::Failed(_)) {
        ctx.survival.status_banner = ctx.l10n.tr("与服务器断开连接").to_string();
        ctx.survival.status_banner_secs = 3.5;
    }
    // The original warns once, when hunger starts to take HP [observed ARM64 `RoleMgr`].
    if ctx.survival.hunger >= 1.0 {
        ctx.survival.told_hungry = false;
    } else if ctx.client.hp < ctx.survival.hp_seen && !ctx.survival.told_hungry {
        ctx.survival.told_hungry = true;
        ctx.survival.status_banner = ctx.configs.get_string(&ctx.l10n, 383, &[]);
        ctx.survival.status_banner_secs = 3.5;
    }
    ctx.survival.hp_seen = ctx.client.hp;
    ctx.survival.drink_secs = (ctx.survival.drink_secs - dt).max(0.0);
    // Once per message, so that a drawing just asked for is not taken back before the answer.
    if std::mem::take(&mut ctx.client.progress_unread)
        && let Some(progress) = &ctx.client.progress
    {
        ctx.survival.learned_drawings = progress.learned_drawings.iter().filter_map(|&id| i32::try_from(id).ok()).collect();
    }
    if let Some((code, arg)) = ctx.client.notice.take() {
        use crate::net::protocol::{
            NOTICE_CANNOT_PLANT_HERE, NOTICE_CANNOT_PLANT_NOW, NOTICE_CRATE_LOCKED, NOTICE_NO_COLLECTOR, NOTICE_NO_FUEL,
            NOTICE_NO_ORE_FOR_DETECTOR, NOTICE_PLANT_GROWING, NOTICE_PLANT_LIMIT, NOTICE_PLANT_PLANTED,
            NOTICE_NOT_ENOUGH_MATERIALS, NOTICE_ROLL_NO_HUNGER, NOTICE_ROLL_UNDER_WATER, NOTICE_SKILL_COOLING, NOTICE_SEED_UNSUPPORTED, NOTICE_SUPER_ORE_MADE, NOTICE_BAG_FULL,
            NOTICE_SELF_RESCUING, NOTICE_NO_PACEMAKER, NOTICE_NO_DEFIBRILLATOR, NOTICE_CANNOT_PLACE,
            NOTICE_CANNOT_ROTATE, NOTICE_NO_PRIVILEGES, NOTICE_NO_WAY_OUT, NOTICE_DOORWAY_TAKEN, NOTICE_VEHICLE_LIMIT,
            NOTICE_BUILD_LIMIT,
        };
        let line = match code {
            // cfg.MultiLanguageCfg: "Unlock in: {0} minutes {1} seconds".
            NOTICE_CRATE_LOCKED => Some(ctx.l10n.tr("解锁倒计时 {0}分{1}秒")
                .replace("{0}", &(arg / 60).to_string())
                .replace("{1}", &(arg % 60).to_string())),
            NOTICE_NO_COLLECTOR => Some(ctx.configs.get_string(&ctx.l10n, 1534, &[])),
            NOTICE_NO_FUEL => Some(ctx.configs.get_string(&ctx.l10n, 1535, &[])),
            // cfg.MultiLanguageCfg: "Cannot plant in this area", "Cannot plant in this state", and
            // "The plant is not mature yet" with "Maturity time:".
            NOTICE_CANNOT_PLANT_HERE => Some(ctx.l10n.tr("当前区域不可进行种植").to_string()),
            NOTICE_CANNOT_PLANT_NOW => Some(ctx.l10n.tr("当前状态不能种植").to_string()),
            NOTICE_PLANT_GROWING => Some(format!(
                "{} ({} {}:{:02}:{:02})",
                ctx.l10n.tr("植物还未成熟，不能采集"),
                ctx.l10n.tr("成熟时间："),
                arg / 3600,
                arg / 60 % 60,
                arg % 60
            )),
            // [designed] The original's lines for these are not known.
            NOTICE_PLANT_PLANTED => Some("Seed planted".to_owned()),
            NOTICE_PLANT_LIMIT => Some(format!(
                "You already have {} plants",
                crate::sim::planting::MAX_PLANTS_PER_ACCOUNT
            )),
            NOTICE_SEED_UNSUPPORTED => Some("This seed cannot be planted yet".to_owned()),
            NOTICE_SUPER_ORE_MADE => Some("The ore became a super ore".to_owned()),
            NOTICE_NO_ORE_FOR_DETECTOR => Some("Use the detector next to an ore".to_owned()),
            // cfg.MultiLanguageCfg: "Not enough materials!". The prompt names what is asked.
            NOTICE_NOT_ENOUGH_MATERIALS => Some(ctx.l10n.tr("材料不足！").to_string()),
            // cfg.Strings 1786, 2681 and 2682.
            NOTICE_ROLL_UNDER_WATER => Some(ctx.configs.get_string(&ctx.l10n, 1786, &[])),
            NOTICE_SKILL_COOLING => Some(ctx.configs.get_string(&ctx.l10n, 2681, &[])),
            NOTICE_ROLL_NO_HUNGER => Some(ctx.configs.get_string(&ctx.l10n, 2682, &[&arg.to_string()])),
            // `cfg.Strings` 26, as the original's alert on a pick with a full bag.
            NOTICE_BAG_FULL => Some(ctx.configs.get_string(&ctx.l10n, 26, &[])),
            // `cfg.Strings` 2281, 284 and 2280.
            NOTICE_SELF_RESCUING => Some(ctx.configs.get_string(&ctx.l10n, 2281, &[])),
            NOTICE_NO_PACEMAKER => Some(ctx.configs.get_string(&ctx.l10n, 284, &[])),
            NOTICE_NO_DEFIBRILLATOR => Some(ctx.configs.get_string(&ctx.l10n, 2280, &[])),
            // cfg.MultiLanguageCfg: "Cannot place in this location" and "Unable to rotate".
            NOTICE_CANNOT_PLACE => Some(ctx.l10n.tr("无法放置到此位置").to_string()),
            NOTICE_CANNOT_ROTATE => Some(ctx.l10n.tr("无法旋转").to_string()),
            // `cfg.Strings` 848, "You do not have privileges to perform this action!".
            NOTICE_NO_PRIVILEGES => Some(ctx.configs.get_string(&ctx.l10n, 848, &[])),
            // [designed] The original's line for this is not known.
            NOTICE_NO_WAY_OUT => Some("No room to get out here".to_owned()),
            NOTICE_DOORWAY_TAKEN => Some("Somebody is in the doorway".to_owned()),
            // `cfg.Strings` 580, "At most {0} vehicles at once".
            NOTICE_VEHICLE_LIMIT => Some(ctx.configs.get_string(&ctx.l10n, 580, &[&arg.to_string()])),
            // `cfg.Strings` 239, the one line with every build limit.
            NOTICE_BUILD_LIMIT => Some(ctx.configs.get_string(&ctx.l10n, 239, &[])),
            _ => None,
        };
        if let Some(line) = line {
            ctx.survival.status_banner = line;
            ctx.survival.status_banner_secs = 3.5;
        }
    }
    ctx.survival.supply_cooldown = (ctx.survival.supply_cooldown - dt).max(0.);
    let any_ui_hovered = ui_hovered_q.iter().any(|h| h.get());

    if ctx.survival.settings_blocks_input() {
        let yaw = ctx.client.local_player_state().map_or(0.0, |state| state.yaw);
        ctx.client.send_input([0.; 2], yaw, 0, 0);
        if let Some(prediction) = ctx.veh_pred_opt.as_deref_mut() { prediction.input = default(); }
        return;
    }

    let k_save = KeybindProfile::keycode(&ctx.profile.keybinds.save_base_key);

    // A modal screen is not to be covered by the bag.
    if ctx.actions.down(601) && !ctx.survival.modal_cursor {
        if ctx.survival.craft_menu_open
            && ctx.survival.bag_build_tab != crate::survival::BagBuildTab::Craft
        {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Craft;
        } else {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Craft;
            ctx.survival.craft_menu_open = !ctx.survival.craft_menu_open;
        }
    }
    if ctx.actions.down(600) && !ctx.survival.modal_cursor {
        if ctx.survival.craft_menu_open
            && ctx.survival.bag_build_tab != crate::survival::BagBuildTab::Bag
        {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Bag;
        } else {
            ctx.survival.bag_build_tab = crate::survival::BagBuildTab::Bag;
            ctx.survival.craft_menu_open = !ctx.survival.craft_menu_open;
        }
    }
    let gm_open = ctx.gm_panel_opt.as_deref().is_some_and(|panel| panel.open);
    let modal_open = gm_open || ctx.survival.craft_menu_open || ctx.survival.map_open
        || ctx.survival.modal_blocks_input
        || ctx.battle_map_opt.as_deref().is_some_and(|map| map.open);
    // The demolish question stops the player like any box, but build mode stays
    // on under it for the next piece. [DESIGNED]
    let asking_only = ctx.survival.demolish_question
        && !gm_open
        && !ctx.survival.craft_menu_open
        && !ctx.survival.map_open
        && !ctx.battle_map_opt.as_deref().is_some_and(|map| map.open);
    let ends_build = modal_open && !asking_only;
    let snapshot = ctx.client.local_player_state().copied();
    ctx.survival.build_posture_blocked = gm_open || ctx.client.hp == 0
        || snapshot.is_some_and(|state| matches!(state.anim_state, crate::net::protocol::PLAYER_ANIM_JUMP | crate::net::protocol::PLAYER_ANIM_DEAD)
            || state.flags & crate::net::protocol::NetPlayerState::FLAG_PRONE != 0)
        || avatar_q.single().is_ok_and(|(_, player)| player.is_some_and(|player| player.prone_toggled));
    if ends_build || ctx.survival.build_posture_blocked { ctx.survival.exit_build_mode(); }
    if gm_open {
        ctx.client.send_input([0.0; 2], snapshot.map_or(0.0, |state| state.yaw), 0, 0);
        if let Some(pred) = ctx.veh_pred_opt.as_deref_mut() { pred.input = default(); }
        return;
    }
    if ctx.keys.just_pressed(KeyCode::Escape) {
        if ctx.survival.map_open
            || ctx.battle_map_opt.as_deref().is_some_and(|m| m.open)
        {
            // The settings panel over the map is the top screen and shuts first.
            if let Some(ref mut map_state) = ctx.battle_map_opt
                && map_state.settings_panel_open
            {
                map_state.settings_panel_open = false;
            } else {
                ctx.survival.map_open = false;
                if let Some(ref mut map_state) = ctx.battle_map_opt {
                    map_state.close();
                }
            }
        } else if ctx.survival.craft_menu_open {
            ctx.survival.craft_menu_open = false;
        } else if ctx.survival.build_mode {
            ctx.survival.exit_build_mode();
            if let Some(ref mut b) = ctx.builder_opt {
                b.build_bar_expanded = false;
            }
        }
        return;
    }
    if ctx.keys.just_pressed(k_save)
        && let Some(srv) = ctx.server_opt.as_deref()
    {
        let owner = ctx.client.local_player_id.unwrap_or(1);
        ctx.survival.status_banner = match srv.world.save_base(owner) {
            Ok(structures) => format!("Saved base ({structures} structures)"),
            Err(e) => format!("Base save failed: {e}"),
        };
        ctx.survival.status_banner_secs = 3.5;
    }

    // Dedicated Build-Mode toggle `[V]` + `[1..7]` quick-slots or `[1..4]` build categories.
    if !modal_open && ctx.actions.down(700) {
        ctx.survival.toggle_build_mode();
        if let Some(ref mut b) = ctx.builder_opt {
            b.build_bar_expanded = ctx.survival.build_mode;
        }
    }
    for idx in 0..HotbarItem::BUILD_CATEGORY_PIECES.len() {
        if modal_open { break; }
        if ctx.survival.build_mode {
            if ctx.actions.down(701 + idx as i32) {
                ctx.survival.press_category(idx);
            }
            // With the row closed there is no nth part to pick.
            if ctx.actions.down(708 + idx as i32) && !ctx.survival.category_closed {
                if ctx.survival.active_build_cat == HotbarItem::DEVICE_CATEGORY {
                    // The nth cell of the row.
                    let held = held_devices(&ctx.configs, &ctx.client.inventory);
                    if let Some((item, kind)) = held.get(idx).and_then(|&(item, _)| Some((item, device_part(item)?.0))) {
                        ctx.survival.pick_device(item, kind);
                    }
                } else if let Some(piece) = HotbarItem::BUILD_CATEGORY_PIECES[ctx.survival.active_build_cat].get(idx) {
                    ctx.survival.enter_build_mode(*piece);
                }
            }
        } else if ctx.actions.down(602 + idx as i32) {
            ctx.survival.active_slot = idx;
            use_device_slot(&mut ctx.survival, idx, &ctx.configs);
        }
    }
    // The preview goes with the last of the item.
    if let Some(item) = ctx.survival.device_item
        && ctx.client.inventory.get(&item).is_none_or(|&num| num <= 0)
    {
        ctx.survival.drop_device();
    }
    if !modal_open && ctx.actions.down(9) { ctx.survival.auto_forward = !ctx.survival.auto_forward; }
    if ctx.actions.held(2) || modal_open { ctx.survival.auto_forward = false; }
    if !modal_open && ctx.actions.down(805) { ctx.survival.auto_gather = !ctx.survival.auto_gather; }
    if ctx.survival.build_mode && ctx.actions.down(721) && let Some(builder) = ctx.builder_opt.as_deref_mut() {
        builder.free_build_mode = !builder.free_build_mode;
    }
    if ctx.survival.build_mode
        && ctx.actions.down(22)
    {
        ctx.survival.exit_build_mode();
        if let Some(ref mut b) = ctx.builder_opt {
            b.build_bar_expanded = false;
        }
    }
    if !modal_open && ctx.survival.build_mode && ctx.actions.down(719) {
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
            && part_ops(st, &ctx.client).rotate
        {
            ctx.client
                .send_world_op(OP_ROTATE_BUILD, sid, 0, 0, Vec3::ZERO);
        }
    }
    // The auto-use settings of the original work only while it plays for the player
    // (`TrusteeshipMgr`), which is not ported.
    let max_hp = ctx.client.max_hp();
    let use_food = ctx.actions.down(803);
    let use_water = ctx.actions.down(804);
    let use_supply = !modal_open && ctx.client.hp > 0 && ctx.survival.supply_cooldown <= 0.;
    // The skill button or, on a keyboard, X [designed: the original has the button alone].
    // Not while building [observed ARM64 `RollingState`].
    let roll = std::mem::take(&mut ctx.survival.roll_asked) || !modal_open && ctx.keys.just_pressed(KeyCode::KeyX);
    if roll && ctx.client.hp > 0 && !ctx.survival.build_mode && ctx.survival.driving_vehicle_id == 0 {
        ctx.client.send_world_op(OP_ROLL, 0, 0, 0, Vec3::ZERO);
        // cfg.ActiveSkillCfg 101000, sound 4190.
        if ctx.survival.roll_cooldown <= 0.0 && ctx.survival.hunger >= 3.0 && !ctx.survival.in_water {
            ctx.audio.play_2d("zhudongjineng_fangun_1", 1.0);
        }
    }
    // The Cancel button, or the aim key [observed ARM64 `UseTimePanel`].
    let cancel = std::mem::take(&mut ctx.survival.use_cancel_asked) || !modal_open && ctx.actions.down(22);
    if cancel && ctx.survival.using_item != 0 {
        ctx.client.send_world_op(OP_CANCEL_USE, 0, 0, 0, Vec3::ZERO);
    }
    if use_supply && ctx.client.bandages > 0 && ctx.client.hp < max_hp && ctx.actions.down(802) {
        ctx.survival.supply_cooldown = 1.5;
        ctx.client
            .send_world_op(OP_CONSUME_BANDAGE, 0, 0, 0, Vec3::ZERO);
    } else if use_supply && (use_food || use_water) {
        ctx.survival.supply_cooldown = 1.5;
        let supply = (use_water.then(|| crate::settings::quick_supply(&ctx.configs, &ctx.client.inventory, true)).flatten())
            .or_else(|| use_food.then(|| crate::settings::quick_supply(&ctx.configs, &ctx.client.inventory, false)).flatten());
        if let Some(item) = supply { ctx.client.send_bag_action(item, BagAction::Use, 1); }
    }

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

    let air = driving_v.as_ref().is_some_and(|vehicle| vehicle.kind.is_aircraft());
    let sprinting = !modal_open && ctx.actions.held(if air { 904 } else { 508 });
    let depth = ctx.client.local_player_state().map(|state| Vec3::from_array(state.pos)).or(av_pos_opt)
        .filter(|_| driving_v.is_none()).map_or(0.0, |pos| ctx.terrain_opt.as_deref().map_or_else(|| water_depth_at(pos), |terrain| terrain.water_depth(pos)));
    ctx.survival.water_depth = depth;
    ctx.survival.in_water = depth > WATER_SWIM_DEPTH;
    ctx.survival.underwater = depth > WATER_SWIM_DEPTH + 0.55;
    drink(&mut ctx, av_pos_opt, driving_v.is_some() || pc_prone, modal_open);
    if ctx.survival.in_water || driving_v.is_some() || ctx.survival.build_posture_blocked || ends_build {
        ctx.survival.exit_build_mode();
        if let Some(builder) = ctx.builder_opt.as_deref_mut() { builder.build_bar_expanded = false; }
    }
    let active_item = ctx.survival.active_item();
    let has_gun = matches!(active_item, HotbarItem::Firearm(_));
    let is_melee = !ctx.survival.in_water && driving_v.is_none() && matches!(active_item, HotbarItem::Hammer | HotbarItem::Knife | HotbarItem::Tool(_) | HotbarItem::Empty);
    let mut buttons = 0_u16;
    // A swing shows to others for as long as it lasts, not only while the button is down.
    let swinging = is_melee && ctx.survival.swing_secs > 0.0;
    if (has_gun || is_melee) && ctx.survival.using_item == 0 && ctx.actions.held(21) && !modal_open && !any_ui_hovered || swinging {
        buttons |= BTN_ATTACK;
    }
    if sprinting {
        buttons |= BTN_SPRINT;
    }
    if pc_crouch || ctx.survival.rolling || (ctx.survival.in_water && !modal_open && ctx.actions.held(7))
    {
        buttons |= BTN_CROUCH;
    }
    if pc_prone && !ctx.survival.rolling {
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
            if ctx.actions.held(1) {
                throttle += 1.0;
            }
            if ctx.actions.held(2) {
                throttle -= 1.0;
            }
            if ctx.actions.held(4) || (air && ctx.actions.held(903)) {
                steer += 1.0;
            }
            if ctx.actions.held(3) || (air && ctx.actions.held(902)) {
                steer -= 1.0;
            }
            if ctx.actions.held(if air { 900 } else { 500 }) {
                buttons |= BTN_JUMP;
                ascend = true;
            }
            if ctx.actions.held(if air { 901 } else { 7 }) {
                buttons |= BTN_CROUCH;
                descend = true;
            }
        }
        if let Some(ref mut pred) = ctx.veh_pred_opt {
            let turn_in_rate = if dv.kind.is_tank() || dv.kind == VehicleKind::CargoTruck {
                4.2
            } else if dv.kind.is_watercraft() || dv.kind.is_aircraft() {
                4.8
            } else {
                5.8
            };
            let steer_rate = if steer.abs() < 0.01 || steer * pred.smoothed_steer < 0.0 {
                8.8
            } else {
                turn_in_rate
            };
            let max_step = steer_rate * dt;
            pred.smoothed_steer += (steer - pred.smoothed_steer).clamp(-max_step, max_step);
            steer = pred.smoothed_steer.clamp(-1.0, 1.0);

            let boost_held = sprinting || pred.hud_boost_held;
            if pred.hud_boost_held {
                buttons |= BTN_SPRINT;
            }
            pred.input = crate::world_physics::VehicleDriveInput {
                throttle,
                steer,
                ascend,
                descend,
                boost: boost_held,
            };
            ctx.survival.active_vehicle_speed = pred
                .vehicle
                .as_ref()
                .filter(|pv| pv.id == dv.id)
                .map_or(dv.forward_speed().abs(), |pv| pv.forward_speed().abs());
        } else {
            ctx.survival.active_vehicle_speed = dv.forward_speed().abs();
        }
        (Vec2::new(steer, throttle), dv.yaw)
    } else {
        if let Some(ref mut pred) = ctx.veh_pred_opt {
            pred.input = crate::world_physics::VehicleDriveInput::default();
            pred.hud_boost_held = false;
            pred.smoothed_steer = 0.0;
        }
        let mut wish = Vec3::ZERO;
        if !modal_open {
            if ctx.actions.held(1) || ctx.survival.auto_forward {
                wish += cam_fwd;
            }
            if ctx.actions.held(2) {
                wish -= cam_fwd;
            }
            if ctx.actions.held(4) {
                wish += cam_right;
            }
            if ctx.actions.held(3) {
                wish -= cam_right;
            }
            if ctx.actions.down(6) || (ctx.survival.in_water && ctx.actions.held(6)) {
                buttons |= BTN_JUMP;
            }
        }
        if !crate::world_physics::within_sprint_arc(wish.dot(cam_right), wish.dot(cam_fwd)) {
            buttons &= !BTN_SPRINT;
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
    ctx.client.send_input([wish_xz.x, wish_xz.y], yaw, buttons, active_item.held_id());

    let player_pos = if let Some(av_pos) = av_pos_opt {
        ctx.survival.nearby_workbenches = ctx
            .client
            .structures
            .values()
            .filter_map(|s| s.craft_access(av_pos))
            .collect();
        av_pos
    } else {
        Vec3::ZERO
    };

    if driving_v.is_none() && wish_xz.length_squared() > 0.01 {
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
            buttons & BTN_SPRINT != 0,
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

    // Check proximity vehicles and loot drops (`[F]` Interact). What the server would not
    // hand over through a wall is not offered.
    let reaches = |at: Vec3| {
        let hand = crate::world_physics::hand_origin(player_pos, false, false);
        crate::world_physics::reach_is_clear(terrain, ctx.client.structures.values(), hand, at)
    };
    let mut drops: Vec<_> = ctx.client.loot_drops.values().filter(|d| d.pos.distance(player_pos) <= 4.6).collect();
    drops.sort_by(|a, b| a.pos.distance_squared(player_pos).total_cmp(&b.pos.distance_squared(player_pos)));
    let near_drop = drops.into_iter().find(|d| reaches(d.pos)).cloned();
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

    // [designed] A drop that is nearer than the vehicle takes the interact key, so that
    // what lies beside a parked vehicle can still be taken up.
    let near_vehicle = near_vehicle.filter(|vehicle| {
        near_drop
            .as_ref()
            .is_none_or(|drop| vehicle.pos.distance_squared(player_pos) <= drop.pos.distance_squared(player_pos))
    });

    ctx.survival.aimed_loot_drop_id = near_drop.as_ref().map(|d| d.id);
    ctx.survival.aimed_body_id = near_drop
        .is_none()
        .then(|| nearest_peer(&ctx.client, PLAYER_ANIM_SLEEPING, player_pos, 4.6))
        .flatten()
        .filter(|id| ctx.client.visible_peers.get(id).is_some_and(|peer| reaches(Vec3::from_array(peer.pos))));
    ctx.survival.near_vehicle_id = near_vehicle.as_ref().map(|v| v.id);
    // Raycast world from camera center for crosshair context, build snap, doors, vehicles, and combat!
    let Some(cam_tf) = cam_tf_opt else {
        ctx.survival.ghost_valid = false;
        return;
    };
    // A part that is being moved is neither aimed at nor in its own way.
    let moving_id = ctx.survival.moving;
    let structures: Vec<_> = ctx.client.structures.values().filter(|s| moving_id != Some(s.id)).cloned().collect();
    let enemies: Vec<ReplicatedEnemy> = ctx.client.enemies.values().cloned().collect();
    let ray_origin = cam_tf.translation + cam_tf.forward() * 0.12;
    let look_ray = Ray3d::new(ray_origin, cam_tf.forward());
    let nodes = ctx.client.nodes_as_served(shared.base_nodes.along(look_ray, 95.0));
    let local_id = ctx.client.local_player_id;
    let peers: Vec<_> = ctx
        .client
        .visible_peers
        .values()
        .filter(|p| Some(p.player_id) != local_id)
        .filter_map(|peer| peer.hitbox())
        .collect();
    let vehicles_vec: Vec<_> = ctx.client.vehicles.values().cloned().collect();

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
    let hit = crate::world_physics::resolve_world_or_vehicle_hit(hit_world, hit_veh, &vehicles_vec);
    let hit = crate::world_physics::doorway_aim(&structures, look_ray, hit, 95.0);

    if !modal_open && driving_v.is_none() && let Some(hit) = hit
        && hit.point.distance_squared(player_pos + Vec3::Y) <= 12.0 * 12.0
    {
        if let WorldHitTarget::ResourceNode(id) = hit.target && hit.point.distance_squared(player_pos + Vec3::Y) < 3.0 * 3.0 {
            ctx.survival.gather_target = nodes.iter().find(|node| node.id == id && node.hp > 0).map(|node| node.kind);
        }
        ctx.survival.hint_target = match hit.target {
            WorldHitTarget::ResourceNode(id) => nodes.iter().any(|node| node.id == id && node.hp > 0),
            WorldHitTarget::Structure(id) => ctx.client.structures.get(&id).is_some_and(|part| part.hp > 0),
            WorldHitTarget::Vehicle(id) => ctx.client.vehicles.get(&id).is_some_and(|vehicle| vehicle.hp > 0),
            WorldHitTarget::Enemy(id) => ctx.client.enemies.get(&id).is_some_and(|enemy| enemy.hp > 0),
            _ => false,
        };
    }
    // The panel over the crosshair; hidden while driving.
    if !modal_open && driving_v.is_none() {
        // A body nearer than what the ray met takes the panel.
        let reached = hit.map_or(AIM_CAMERA_REACH, |hit| hit.dist);
        let body = raycast_world(terrain, &[], [], &[], &dead_player_boxes(&ctx.client), look_ray, reached, local_id)
            .filter(|body| matches!(body.target, WorldHitTarget::Player(_)));
        if let Some(hit) = body.or(hit) {
            ctx.survival.aim_info = aim_info(&hit, player_pos, &ctx.client, &nodes, &ctx.configs, &ctx.l10n);
        }
    }

    ctx.survival.aimed_vehicle_id = match hit.map(|h| h.target) {
        Some(WorldHitTarget::Vehicle(vid)) if hit.is_some_and(|h| h.dist <= 16.0) => Some(vid),
        _ => None,
    };

    // The part that the hammer column, the object menu and the keys work on: the one the head
    // panel names.
    ctx.survival.aimed_structure_id = match hit.map(|h| h.target) {
        Some(WorldHitTarget::Structure(sid)) if ctx.survival.aim_info.is_some() => Some(sid),
        _ => None,
    };

    // [DESIGNED] A generator is worked like a door: only while it is under the crosshair, so
    // that standing by it does not take the interact key from anything else.
    let aimed_generator = ctx
        .survival
        .aimed_structure_id
        .and_then(|sid| ctx.client.structures.get(&sid))
        .filter(|s| {
            s.kind == BuildPieceKind::Generator && s.hp > 0 && s.pos.distance(player_pos) <= GENERATOR_REACH
        })
        .map(|s| (s.id, s.is_open));

    if ctx.survival.build_mode && !modal_open && ctx.survival.moving.is_some() && ctx.actions.down(717) {
        ctx.survival.drop_device();
    } else if ctx.survival.build_mode
        && !modal_open
        && ctx.survival.moving.is_none()
        && let Some(sid) = ctx.survival.aimed_structure_id
        && let Some(part) = ctx.client.structures.get(&sid).cloned()
    {
        let ops = part_ops(&part, &ctx.client);
        let mut short = None;
        if ctx.actions.down(717) && ops.relocate {
            ctx.survival.toggle_move(sid, part.kind, part.rot_steps);
        } else if ctx.actions.down(716) && ops.upgrade {
            short = part_shortage(BuilderOpKind::Upgrade, &part, &ctx.client.inventory, &ctx.configs, &ctx.l10n);
            if short.is_none() {
                ctx.client.send_world_op(OP_UPGRADE_BUILD, sid, 0, 0, Vec3::ZERO);
                ctx.audio.play_at_pos(487, part.pos, Some(&ctx.configs));
                ctx.fx.play_effect_at_world_pos(35, part.pos, 0.0, Some(&ctx.configs));
            }
        } else if ctx.actions.down(718) && ops.repair {
            short = part_shortage(BuilderOpKind::Repair, &part, &ctx.client.inventory, &ctx.configs, &ctx.l10n);
            if short.is_none() {
                ctx.client.send_world_op(crate::net::protocol::OP_REPAIR_BUILD, sid, 0, 0, part.pos);
            }
        } else if ctx.actions.down(720) && ops.demolish {
            ctx.demolish.write(DemolishAsked(sid));
        }
        if let Some(line) = short {
            ctx.survival.status_banner = line;
            ctx.survival.status_banner_secs = 3.5;
        }
    }

    // A downed player beside takes the interact key before anything else [DESIGNED]. A
    // press begins the rescue; moving or doing something else breaks it off.
    let downed = ctx.survival.downed_secs > 0.0;
    ctx.survival.rescue_target = (!downed && driving_v.is_none())
        .then(|| nearest_peer(&ctx.client, PLAYER_ANIM_DOWNED, player_pos, RESCUE_REACH))
        .flatten()
        .filter(|id| {
            let hand = crate::world_physics::hand_origin(player_pos, false, false);
            ctx.client.visible_peers.get(id).is_some_and(|peer| {
                let at = Vec3::from_array(peer.pos);
                crate::world_physics::reach_is_clear(terrain, ctx.client.structures.values(), hand, at)
            })
        });
    if let Some(target) = ctx.survival.rescue_target
        && !modal_open
        && ctx.actions.down(11)
    {
        ctx.client.send_world_op(OP_RESCUE, u32::from(target), 0, 0, Vec3::ZERO);
    }

    // The interact key: a tap acts when the key is let go, a hold opens the
    // aimed structure's menu. What comes first wins. [DESIGNED]
    if !modal_open && !ctx.survival.build_mode && !downed && ctx.survival.rescue_target.is_none() {
        let someone_first = driving_v.is_some() || near_vehicle.is_some() || near_drop.is_some();
        let menu = ctx.survival.aimed_structure_id.filter(|_| !someone_first);
        // What the drop holds is listed in `PickPanel`: a tap takes its marked row, a hold
        // all of it [DESIGNED].
        let listed = ctx.survival.pick.drop.filter(|&(kind, id)| {
            driving_v.is_none()
                && near_vehicle.is_none()
                && !ctx.survival.pick.rows.is_empty()
                && match kind {
                    ContainerKind::Body => ctx.survival.aimed_body_id == Some(id),
                    _ => ctx.survival.aimed_loot_drop_id == Some(id),
                }
        });
        let press = interact.step(
            ctx.actions.down(11),
            ctx.actions.held(11),
            dt,
            menu.is_some() || listed.is_some(),
        );
        *ctx.interact = interact;
        let door = ctx.survival.aimed_structure_id.filter(|id| {
            ctx.client.structures.get(id).is_some_and(|s| {
                matches!(s.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
            })
        });
        ctx.survival.tap_structure_id = door
            .or(aimed_generator.map(|(id, _)| id))
            .filter(|_| !someone_first);
        match press {
            Some(Press::Hold) => {
                if let Some(id) = listed {
                    ctx.client.send_take_all(id);
                    ctx.audio.play_2d("sheshi_chuwuxiang_kai", 0.85);
                } else if let Some(sid) = menu {
                    ctx.object_menu.write(ObjectMenuAsked(sid));
                }
            }
            Some(Press::Tap) if driving_v.is_some() => {
                ctx.client
                    .send_world_op(OP_ENTER_EXIT_VEHICLE, 0, 0, 0, Vec3::ZERO);
                ctx.audio.play_2d("vehicle_common_xia", 0.85);
            }
            Some(Press::Tap) => {
                if let Some(ref veh) = near_vehicle {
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
                    let pick = &mut ctx.survival.pick;
                    match listed.and_then(|_| pick.rows.get(pick.highlight).copied()) {
                        // The folded list opens first.
                        Some(_) if pick.collapsed => pick.collapsed = false,
                        Some((item_id, amount)) => ctx.client.send_take_row((ContainerKind::Drop, drop.id), item_id, amount),
                        None => ctx.client.send_take_all((ContainerKind::Drop, drop.id)),
                    }
                    ctx.audio.play_2d("sheshi_chuwuxiang_kai", 0.85);
                } else if let Some((item_id, amount)) =
                    listed.and_then(|_| ctx.survival.pick.rows.get(ctx.survival.pick.highlight).copied())
                    && let Some(from) = listed
                {
                    // Only a sleeper's bag is listed with no drop beside.
                    if ctx.survival.pick.collapsed {
                        ctx.survival.pick.collapsed = false;
                    } else {
                        ctx.client.send_take_row(from, item_id, amount);
                    }
                    ctx.audio.play_2d("sheshi_chuwuxiang_kai", 0.85);
                } else if let Some(sid) = door {
                    // Its sound plays when the door turns, for whoever turned it.
                    ctx.client
                        .send_world_op(OP_TOGGLE_DOOR, sid, 0, 0, Vec3::ZERO);
                } else if let Some((id, _)) = aimed_generator {
                    ctx.client
                        .send_world_op(OP_REFUEL_OR_TOGGLE_POWER, id, 0, 0, Vec3::ZERO);
                    ctx.audio.play_2d("sheshi_fadianji_yxz", 0.70);
                }
            }
            None => {}
        }
    }

    if let Some(ref dv) = driving_v {
        ctx.survival.ghost_valid = false;
        ctx.survival.hovered_prompt = driving_prompt(dv.kind, dv.is_chassis_row(), dv.kind.label(), &ctx.configs, &ctx.profile);
        if ctx.actions.down(if dv.kind.is_tank() || dv.kind.is_aircraft() { 21 } else { 501 })
            && !ctx.survival.craft_menu_open
            && !ctx.survival.modal_blocks_input
            && !any_ui_hovered
            && ctx.survival.attack_cooldown <= 0.0
        {
            if dv.kind == VehicleKind::HuracanSportsCar {
                ctx.survival.attack_cooldown = 0.55;
                ctx.audio.play_2d("vehicle_lanbojini_laba", 0.88);
            } else if dv.kind == VehicleKind::OffroadJeep {
                ctx.survival.attack_cooldown = 0.55;
                ctx.audio.play_2d("vehicle_hanma_laba", 0.85);
            } else if dv.kind.is_watercraft() {
                ctx.survival.attack_cooldown = 0.55;
                ctx.audio.play_2d("Vehicle_boat_qidong", 0.85);
            } else {
                let weapon = ctx
                    .vehicle_combat_opt
                    .as_deref()
                    .and_then(|table| table.vehicle(dv.cfg_id))
                    .and_then(|spec| spec.primary())
                    .cloned();
                let fire_dir = *cam_tf.forward();
                let fire_range = weapon.as_ref().map_or(95.0, |weapon| weapon.range_m());
                ctx.survival.attack_cooldown = weapon
                    .as_ref()
                    .map_or(0.55, |weapon| weapon.cooldown_secs());
                let fire_hit = if fire_range > 95.0 {
                    let world_hit = raycast_world(
                        terrain,
                        &structures,
                        &ctx.client.nodes_as_served(shared.base_nodes.along(look_ray, fire_range)),
                        &enemies,
                        &peers,
                        look_ray,
                        fire_range,
                        local_id,
                    );
                    let veh_hit = raycast_vehicles(look_ray, fire_range, &vehicles_vec);
                    crate::world_physics::resolve_world_or_vehicle_hit(
                        world_hit,
                        veh_hit,
                        &vehicles_vec,
                    )
                } else {
                    hit
                };
                let pivot_local = if dv.kind.is_aircraft() {
                    Vec3::new(0.0, 0.50, 2.80)
                } else {
                    Vec3::new(0.0, 1.80, -0.18)
                };
                let barrel_len = if dv.kind.is_aircraft() { 2.2 } else { 3.4 };
                let muzzle = crate::boss_vehicles::find_vehicle_muzzle_global(
                    dv.id,
                    dv.kind,
                    0,
                    &vehicle_visual_q,
                    &vehicle_children_q,
                    &vehicle_names_q,
                    &vehicle_global_q,
                )
                .map_or_else(
                    || dv.pos + dv.rotation() * pivot_local + fire_dir * barrel_len,
                    |gt| gt.translation(),
                );
                let end = fire_hit
                    .filter(|h| {
                        !matches!(h.target, WorldHitTarget::Vehicle(vid) if vid == dv.id)
                            && (h.point - muzzle).dot(fire_dir) > 1.2
                    })
                    .map(|h| h.point)
                    .unwrap_or(muzzle + fire_dir * fire_range);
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
                if let Some(h) = fire_hit {
                    match h.target {
                        WorldHitTarget::Enemy(eid) => {
                            ctx.client
                                .send_world_op(OP_HIT_ENEMY, u32::from(eid), 0, 0, h.point);
                        }
                        WorldHitTarget::Vehicle(vid) if vid != dv.id => {
                            ctx.client
                                .send_world_op(OP_HIT_VEHICLE, u32::from(vid), 0, 0, h.point);
                        }
                        _ => {}
                    }
                }
            }
        }
        return;
    }

    let active_item = ctx.survival.active_item();
    match active_item {
        // A closed row, or the Device category with no device chosen, has nothing to show or place.
        HotbarItem::Build(kind) if ctx.survival.nothing_in_hand() => {
            ctx.survival.ghost_valid = false;
            ctx.survival.ghost_pos = Vec3::ZERO;
            ctx.survival.ghost_kind = kind;
            ctx.survival.hovered_prompt.clear();
        }
        HotbarItem::Build(kind) => {
            // A part that was demolished or destroyed under way is no longer moved.
            if ctx.survival.moving.is_some_and(|id| !ctx.client.structures.contains_key(&id)) {
                ctx.survival.drop_device();
                return;
            }
            let moving = ctx.survival.moving.and_then(|id| ctx.client.structures.get(&id).cloned());
            // A device item may place a higher level of its shape.
            let tier = ctx.survival.device_item.and_then(device_part).map_or(1, |(_, tier)| tier);
            let stock = if moving.is_some() {
                PlacementStock::free()
            } else {
                PlacementStock::of_tier(kind, tier, &ctx.configs, &ctx.l10n, &ctx.client.inventory)
            };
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
                &stock,
            );
            // The server refuses a part that would stand into anybody.
            let part = crate::world_physics::ReplicatedStructure::shape(kind, eval.pos, eval.rot_steps);
            let somebody = eval.valid
                && ctx.client.visible_peers.values().any(|peer| part.pushes_player(Vec3::from_array(peer.pos)));
            let can_place = eval.valid && !somebody;
            let snap_pos = eval.pos;
            let snap_rot = eval.rot_steps;
            let reason = if somebody {
                "Cannot place in this location".to_owned()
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

            // Nothing is named while a piece is about to be placed.
            ctx.survival.aim_info = None;
            ctx.survival.ghost_valid = can_place;
            ctx.survival.ghost_pos = snap_pos;
            ctx.survival.ghost_rot_steps = snap_rot;
            ctx.survival.ghost_kind = kind;
            let key = |id| crate::settings::action_label(&ctx.configs, &ctx.profile, id);
            let mut prompt = if let Some(part) = &moving {
                let name = structure_name(part, &ctx.configs, &ctx.l10n);
                let line = if can_place { format!("[{}] Move {name}", key(715)) } else { reason };
                format!("{line} | [{}] Rotate | [{}] Cancel", key(719), key(717))
            } else if can_place {
                format!("[{}] {reason} | [{}] Rotate", key(715), key(719))
            } else {
                reason
            };
            if moving.is_none()
                && let Some(st) = ctx.survival.aimed_structure_id.and_then(|sid| ctx.client.structures.get(&sid))
            {
                let ops = part_ops(st, &ctx.client);
                let offers: Vec<String> = [
                    upgrade_offer(st.kind, st.tier, &ctx.configs, &ctx.l10n).map(|offer| format!("[{}] {offer}", key(716))),
                    ops.repair.then(|| format!("[{}] Repair", key(718))),
                    ops.demolish.then(|| format!("[{}] Demolish", key(720))),
                ]
                .into_iter()
                .flatten()
                .collect();
                if !offers.is_empty() {
                    prompt.push('\n');
                    prompt.push_str(&offers.join(" | "));
                }
            }
            ctx.survival.hovered_prompt = prompt;

            if can_place
                && ctx.actions.down(715)
                && !modal_open
                && !any_ui_hovered
            {
                if let Some(part) = &moving {
                    ctx.client.send_move_building(part.id, snap_rot, snap_pos);
                    // Nothing is left in hand, so that a second click places nothing.
                    ctx.survival.drop_device();
                } else {
                    ctx.client.send_place_part(part_id(kind, tier), snap_rot, snap_pos);
                }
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
        HotbarItem::Firearm(_)
        | HotbarItem::Hammer
        | HotbarItem::Knife
        | HotbarItem::Tool(_)
        | HotbarItem::QuickItem(_)
        | HotbarItem::Empty => {
            ctx.survival.ghost_valid = false;
            let key = |id| crate::settings::action_label(&ctx.configs, &ctx.profile, id);
            let interact = key(11);
            // Whether the line names something the interact key does right now.
            let mut action = true;
            ctx.survival.hovered_prompt = if let Some(ref veh) = near_vehicle {
                format!(
                    "[{interact}] Board {} (Fuel {}%)",
                    vehicle_name(veh, &ctx.l10n),
                    veh.fuel_pct()
                )
            } else if let Some(drop) = near_drop.as_ref() {
                format!("[{interact}] Loot {}", drop.kind.label())
            } else if let Some((ContainerKind::Body, id)) = ctx.survival.pick.drop.filter(|_| !ctx.survival.pick.rows.is_empty())
            {
                let name = ctx.client.peer_info.get(&id).map_or_else(|| format!("Player #{id}"), |peer| peer.name.clone());
                format!("[{interact}] Loot {name}")
            } else {
                // A plant under the crosshair, in front of whatever else the ray meets.
                let reached = hit.map_or(22.0, |hit| hit.dist.min(22.0));
                let plant_line = crate::sim::planting::nearest_plant(&ctx.client.plants, look_ray, reached)
                    .and_then(|(id, distance)| Some((ctx.client.plants.get(&id)?, distance)))
                    .map(|(plant, distance)| {
                        let name = GameTables::shared().cut_plants.iter().find(|row| row.id == plant.row)
                            .map_or_else(|| "Plant".to_owned(), |row| ctx.l10n.tr(&row.name).to_string());
                        let origin = crate::world_physics::hand_origin(player_pos, pc_prone, pc_crouch);
                        let reach = swing_reach(swing_tool(active_item, ctx.survival.in_water));
                        let meets = Dir3::new(look_ray.get_point(distance) - origin).is_ok_and(|aim| {
                            crate::sim::planting::nearest_plant(&ctx.client.plants, Ray3d::new(origin, aim), reach).is_some()
                        });
                        plant_prompt(&name, plant.grow_secs, active_item, meets, &key(21))
                    });
                // A plant has no HP line, so its line brings the pill up itself.
                action = plant_line.is_some();
                match plant_line.is_none().then(|| hit.map(|h| (h.dist, h.target))).flatten() {
                    Some((d, WorldHitTarget::Vehicle(vid))) if d <= 32.0 => {
                        let v_lbl = ctx
                            .client
                            .vehicles
                            .get(&vid)
                            .map_or_else(|| "Vehicle".to_owned(), |v| vehicle_name(v, &ctx.l10n));
                        format!("{v_lbl} ({d:.0}m) - Walk closer & press [{interact}] to board")
                    }
                    Some((d, WorldHitTarget::Enemy(eid))) if d <= 85.0 => {
                        // The HP stands on the head panel, within the original's reach.
                        let e_lbl = enemies
                            .iter()
                            .find(|e| e.id == eid)
                            .map_or_else(|| format!("Enemy #{eid}"), |e| monster_name(e.cfg, e.kind.label(), &ctx.l10n));
                        format!("[{}] Attack {e_lbl} ({d:.0}m)", key(21))
                    }
                    Some((d, WorldHitTarget::ResourceNode(nid))) if d <= 22.0 => {
                        let node = nodes.iter().find(|n| n.id == nid);
                        let kind_label = node
                            .map(|n| n.kind.label(&ctx.l10n))
                            .unwrap_or_else(|| "Node".to_owned());
                        // The swing as the client sends it: from the hand at what the camera meets.
                        let origin = crate::world_physics::hand_origin(player_pos, pc_prone, pc_crouch);
                        let aim = hit.and_then(|hit| Dir3::new(hit.point - origin).ok());
                        let meets = aim.is_some_and(|aim| {
                            let reach = swing_reach(swing_tool(active_item, ctx.survival.in_water));
                            raycast_world(terrain, &structures, &nodes, &enemies, &peers, Ray3d::new(origin, aim), reach, local_id)
                                .is_some_and(|hit| hit.target == WorldHitTarget::ResourceNode(nid))
                        });
                        let missing = node.and_then(|n| needed_tool(n.kind, NodeHit::of(active_item)))
                            .map(|tool| item_name(tool, &ctx.configs, &ctx.l10n));
                        node_prompt(&kind_label, missing, active_item, meets, &key(21))
                    }
                    Some((d, WorldHitTarget::Structure(sid)))
                        if d <= 12.0
                            && (ctx.survival.aimed_structure_id == Some(sid)
                                || ctx.client.structures.get(&sid).is_some_and(|s| s.kind == BuildPieceKind::Generator)) =>
                    {
                        let st = ctx.client.structures.get(&sid);
                        // Upgrading takes build mode.
                        let upgrade = st
                            .and_then(|s| upgrade_offer(s.kind, s.tier, &ctx.configs, &ctx.l10n))
                            .map(|offer| format!("[{}] Build Mode to {offer}", key(700)));
                        if st.is_some_and(|s| {
                            matches!(s.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
                        }) {
                            action = true;
                            let door = format!("[{interact}] Open/Close Door | Hold [{interact}] Menu");
                            upgrade.map_or_else(|| door.clone(), |upgrade| format!("{door} | {upgrade}"))
                        } else if let Some((_, running)) = aimed_generator {
                            action = true;
                            let row = if running { "Toggle/Refuel" } else { "Start/Refuel" };
                            format!(
                                "[{interact}] {row} Generator (Grid {}%) | Hold [{interact}] Menu",
                                ctx.client.base_power_pct
                            )
                        } else if st.is_some_and(|s| s.kind == BuildPieceKind::Generator) {
                            format!("Walk closer to the Generator | Grid Power {}%", ctx.client.base_power_pct)
                        } else {
                            // The line lights up: the key can be held on it.
                            action = st.is_some();
                            let menu = format!("Hold [{interact}] Menu");
                            st.map_or_else(
                                || "Aim Build Piece".to_owned(),
                                |_| upgrade.map_or_else(|| menu.clone(), |upgrade| format!("{menu} | {upgrade}")),
                            )
                        }
                    }
                    Some((d, WorldHitTarget::Player(pid))) if d <= 80.0 && crate::settings::setting_value(&ctx.profile, "OpenNameKey") > 0.5 => {
                        let name = ctx.client.peer_info.get(&pid).map_or_else(|| format!("Player #{pid}"), |peer| peer.name.clone());
                        format!("[{}] Fire at {name} ({d:.0}m)", key(21))
                    }
                    _ => plant_line.unwrap_or_default(),
                }
            };
            ctx.survival.action_prompt = action;
        }
    }
    if let Some(target) = ctx.survival.rescue_target
        && ctx.survival.using_item != USE_RESCUE
    {
        let name = ctx.client.peer_info.get(&target).map_or_else(|| format!("Player #{target}"), |peer| peer.name.clone());
        let key = crate::settings::action_label(&ctx.configs, &ctx.profile, 11);
        ctx.survival.hovered_prompt = format!("[{key}] Rescue {name}");
        ctx.survival.action_prompt = true;
    } else if downed || ctx.survival.rescue_target.is_some() {
        ctx.survival.hovered_prompt.clear();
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

    // The scene objects draw their own nodes, which stand at the end of the list.
    for node in shared.base_nodes.iter().take_while(|node| !node.kind.is_scene()) {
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
                untrimmed: node.kind.has_helper_meshes(),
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

/// A super ore of the server's list.
#[derive(Component)]
struct SuperOreVisual(u16);

/// Draws the super ores the server sent; their plain nodes are hidden as destroyed.
fn sync_super_ore_visuals(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    client: Res<NetClientState>,
    existing_q: Query<(Entity, &SuperOreVisual)>,
) {
    let mut present = HashSet::new();
    for (entity, visual) in &existing_q {
        if client.super_ores.contains_key(&visual.0) {
            present.insert(visual.0);
        } else {
            commands.entity(entity).try_despawn();
        }
    }
    for node in client.super_ores.values().filter(|node| !present.contains(&node.id)) {
        let scene: Handle<WorldAsset> = asset_server.load(format!("{}#Scene0", node.kind.glb_asset_path()));
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SuperOreVisual(node.id),
            Name::new(format!("SuperOre_{}", node.id)),
            WorldAssetRoot(scene),
            Visibility::default(),
            Transform::from_translation(node.pos).with_rotation(Quat::from_rotation_y(node.yaw)),
        ));
    }
}

/// A plant of the server's list, sown or grown.
#[derive(Component)]
struct PlantVisual {
    id: u32,
    grown: bool,
}

/// Draws the plants the server sent, with the sown model until a plant is grown.
fn sync_plant_visuals(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    client: Res<NetClientState>,
    existing_q: Query<(Entity, &PlantVisual)>,
) {
    let mut present = HashSet::new();
    for (entity, visual) in &existing_q {
        if client.plants.get(&visual.id).is_some_and(|plant| (plant.grow_secs == 0) == visual.grown) {
            present.insert(visual.id);
        } else {
            commands.entity(entity).try_despawn();
        }
    }
    for plant in client.plants.values().filter(|plant| !present.contains(&plant.id)) {
        let grown = plant.grow_secs == 0;
        let tables = crate::sim::tables::GameTables::shared();
        let Some(model) = crate::sim::planting::plant_model(&tables, plant.row, grown) else {
            continue;
        };
        let scene: Handle<WorldAsset> = asset_server.load(format!("{model}#Scene0"));
        // [designed] Each plant is turned its own way.
        let yaw = (plant.id % 16) as f32 * std::f32::consts::FRAC_PI_8;
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            PlantVisual { id: plant.id, grown },
            Name::new(format!("Plant_{}", plant.id)),
            WorldAssetRoot(scene),
            Visibility::default(),
            Transform::from_translation(plant.pos).with_rotation(Quat::from_rotation_y(yaw)),
        ));
    }
}

/// Hides the tree of the scene whose node is down, and shows it again when it stands.
fn hide_felled_scene_nodes(
    client: Res<NetClientState>,
    shared_opt: Option<Res<ArenaSharedAssets>>,
    mut objects: Query<(&StreamedSceneObject, &mut Visibility)>,
) {
    let Some(shared) = shared_opt else {
        return;
    };
    for (object, mut visibility) in &mut objects {
        let Some(id) = shared.scene_nodes.get(&object.instance_idx) else {
            continue;
        };
        let down = client.damaged_node_hps.get(id) == Some(&0);
        visibility.set_if_neq(if down { Visibility::Hidden } else { Visibility::Inherited });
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
    mut existing_q: Query<(Entity, &mut SpawnedStructureVisual, Option<&Children>, Option<&mut PropClips>)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut vis_q: Query<&mut Visibility>,
    mut tf_q: Query<&mut Transform>,
    mut leaf_q: Query<&mut DoorLeaf>,
    mesh_q: Query<(), With<MeshMaterial3d<StandardMaterial>>>,
) {
    let mut present = HashMap::new();
    for (entity, mut vis_meta, children_opt, mut clips) in &mut existing_q {
        let Some(rep) = ctx.client.structures.get(&vis_meta.id) else {
            commands.entity(entity).try_despawn();
            continue;
        };
        present.insert(vis_meta.id, entity);
        // A part is turned by the hammer and a device is moved, both under the same id.
        let rotation = Quat::from_rotation_y(rep.yaw_radians());
        if let Ok(mut place) = tf_q.get_mut(entity)
            && (place.translation != rep.pos || place.rotation != rotation)
        {
            place.translation = rep.pos;
            place.rotation = rotation;
        }
        let has_children = children_opt.is_some_and(|c| !c.is_empty());
        // `FaDianJi` sets the generator's Animator to open or to close it.
        if rep.kind == BuildPieceKind::Generator
            && let Some(clips) = clips.as_deref_mut()
        {
            let (clip, repeat) = generator_clip(rep.is_open);
            clips.show(clip, repeat);
        }

        // Trigger Phase 4 Auto-Turret & Phase 5 Tesla-Turret muzzle flash, tracer/lightning, and spatial SFX.
        if matches!(
            rep.kind,
            BuildPieceKind::Turret | BuildPieceKind::ElectricTurret
        ) && !vis_meta.is_open
            && rep.is_open
        {
            vis_meta.is_open = true;
            let is_tesla = rep.kind == BuildPieceKind::ElectricTurret;
            // One run of the clip for each shot; the original loops it while it fires.
            if !is_tesla && let Some(clips) = clips.as_deref_mut() {
                clips.restart("fire", false);
            }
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
                        shared.tracer_electric_mat.clone(),
                        1.4,
                        0.12,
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
            // A door seen to change turns there with its sound; one first seen open
            // stands open. [DoorInfo: cfg.SoundCfg 307 common_kaimen, 308 common_guanmen]
            let turns = matches!(rep.kind, BuildPieceKind::Door | BuildPieceKind::DoubleDoor)
                && vis_meta.synced
                && vis_meta.is_open != rep.is_open;
            if turns {
                ctx.audio.play_at_pos(if rep.is_open { 307 } else { 308 }, rep.pos, Some(&ctx.configs));
            }
            let quarter_secs = ctx
                .configs
                .native_consts_bs
                .get("TIME_DOOR_ACTION")
                .and_then(serde_json::Value::as_f64)
                .map_or(0.65, |secs| secs as f32);
            // The meshes of the bag and the bed come without a material.
            if let Some(shared) = ctx.shared_opt.as_deref()
                && let Some(material) = shared.bare_part_material(rep.kind)
            {
                for mesh in children_q.iter_descendants(entity).filter(|&child| mesh_q.contains(child)) {
                    commands.entity(mesh).try_insert(MeshMaterial3d(material.clone()));
                }
            }
            vis_meta.tier = rep.tier;
            vis_meta.is_open = rep.is_open;
            vis_meta.synced = true;
            apply_structure_tier_and_door_pose(
                &mut commands,
                entity,
                rep.tier,
                rep.is_open,
                turns.then_some(quarter_secs),
                &children_q,
                &names_q,
                &mut vis_q,
                &mut tf_q,
                &mut leaf_q,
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
        let mut spawned = commands.spawn((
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
                .with_rotation(Quat::from_rotation_y(rep.yaw_radians()))
                .with_scale(Vec3::splat(rep.kind.model_scale())),
        ));
        let first_clip = match rep.kind {
            BuildPieceKind::Generator => Some(generator_clip(rep.is_open)),
            BuildPieceKind::Turret => Some(("idle", false)),
            _ => None,
        };
        if let Some((clip, repeat)) = first_clip {
            spawned.insert(PropClips::new(ctx.asset_server.load(asset_path), clip, repeat));
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct ActiveVehicleSkinParams<'w> {
    terrain: Option<Res<'w, TerrainColliderGrid>>,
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
        let speed = rep.forward_speed().abs();
        let locally_predicted = pred_opt
            .as_deref()
            .and_then(|p| p.vehicle.as_ref())
            .is_some_and(|pv| pv.id == meta.id);
        if !locally_predicted {
            let target_rot = if !meta.kind.is_aircraft()
                && !meta.kind.is_watercraft()
                && let Some(terrain) = skins.terrain.as_deref()
            {
                crate::world_physics::ground_vehicle_rotation(terrain, client.structures.values(), rep)
            } else {
                rep.rotation()
            };
            tf.translation = tf.translation.lerp(rep.model_origin(), alpha);
            tf.rotation = tf.rotation.slerp(target_rot, alpha);
        }

        let is_driven = rep.driver_id != 0;
        meta.engine_sfx_cd = (meta.engine_sfx_cd - dt).max(0.0);
        if is_driven && speed > 2.2 && meta.engine_sfx_cd <= 0.0 {
            meta.engine_sfx_cd = 0.55;
            if meta.kind.is_watercraft() {
                fx.play_effect_at_world_pos(20, rep.pos + Vec3::Y * 0.2, 0.0, Some(&configs));
            } else if !meta.kind.is_aircraft() {
                fx.play_effect_at_world_pos(5, rep.pos + Vec3::Y * 0.3, 0.0, Some(&configs));
            }
        }
        let _ = &mut audio;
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
        let (mut stem, scale_f) = crate::boss_vehicles::resolve_active_vehicle_model(
            rep,
            skins.tanks.as_deref(),
            skins.huracans.as_deref(),
            skins.offroads.as_deref(),
        );
        // [DESIGNED] a row whose model is not installed is drawn as the row of its chassis.
        let stand_in;
        if !crate::config::resolve_assets_root().join(format!("models/{stem}.glb")).is_file() {
            stand_in = crate::world_physics::chassis_model_stem(rep.kind);
            stem = &stand_in;
        }
        let h: Handle<WorldAsset> = asset_server.load(format!("models/{stem}.glb#Scene0"));
        let scale = Vec3::splat(scale_f);
        let (spawn_pos, spawn_rot) = if !rep.kind.is_aircraft()
            && !rep.kind.is_watercraft()
            && let Some(terrain) = skins.terrain.as_deref()
        {
            (rep.model_origin(), crate::world_physics::ground_vehicle_rotation(terrain, client.structures.values(), rep))
        } else {
            (rep.model_origin(), rep.rotation())
        };
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedVehicleVisual {
                id,
                cfg_id: rep.cfg_id,
                kind: rep.kind,
                rotor_phase: 0.0,
                engine_sfx_cd: 0.0,
                was_driven: rep.driver_id != 0,
            },
            Name::new(format!("Vehicle_{stem}_{id}")),
            WorldAssetRoot(h),
            Visibility::default(),
            Transform::from_translation(spawn_pos)
                .with_rotation(spawn_rot)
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

/// How long the body of a dead monster lies: `disappearTime` of its `cfg.MonsterCfg` row. A
/// boss has no such row and its body goes at once.
fn corpse_secs(monster: crate::sim::ids::MonsterRef) -> f32 {
    if monster.table != crate::sim::ids::MONSTER_TABLE {
        return 0.0;
    }
    let tables = crate::sim::tables::GameTables::shared();
    tables.monsters.iter().find(|row| row.id == monster.id).map_or(0.0, |row| row.disappear_time)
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
        // One who comes back stands at home again, and is not slid there from where he fell.
        if meta.was_dead && !dead {
            (tf.translation, meta.dead_secs) = (rep.pos, 0.0);
        } else if dead && meta.was_dead {
            meta.dead_secs += dt;
        }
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

        *vis = if dead && !rep.crashed && meta.dead_secs >= corpse_secs(rep.cfg) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        tf.translation = tf.translation.lerp(rep.pos, alpha);
        tf.rotation = tf.rotation.slerp(Quat::from_rotation_y(rep.yaw), alpha);
        driver.has_weapon = false;
        driver.speed_norm = if rep.is_moving { 0.9 } else { 0.0 };
        driver.state = if dead {
            AnimState::Dead
        } else if rep.is_attacking {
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
        // The two vehicle bosses have no clips of their own.
        let gltf_h: Option<Handle<Gltf>> =
            (!matches!(rep.kind, EnemyKind::BossHelicopter | EnemyKind::BossTank))
                .then(|| asset_server.load(asset_path.clone()));
        let scale = match rep.kind {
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
                dead_secs: if rep.hp == 0 { f32::INFINITY } else { 0.0 },
                vfx_cd: 0.0,
                gltf_handle: gltf_h.clone(),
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
        ec.with_children(|p| match gltf_h {
            Some(gltf) => {
                p.spawn(SceneOfGltf(gltf));
            }
            None => {
                p.spawn(WorldAssetRoot(asset_server.load(format!("{asset_path}#Scene0"))));
            }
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
        let Some(gltf) = meta.gltf_handle.as_ref().and_then(|handle| gltfs.get(handle)) else {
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
                    && transitions.get_main_animation() != Some(clip_node)
                {
                    let active = transitions.play(&mut player, clip_node, std::time::Duration::from_millis(180));
                    // A swing and a death are played once, and the last pose of a death stays; the
                    // rest go round.
                    if matches!(driver.state, AnimState::Attack | AnimState::Dead) && !meta.kind.is_world_boss() {
                        active.replay();
                    } else {
                        active.repeat();
                    }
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
    mut existing_q: Query<(Entity, &SpawnedLootVisual, &mut Transform, Option<&mut PropClips>)>,
) {
    let t = time.elapsed_secs();
    let mut present = HashMap::new();
    for (entity, loot, mut tf, clips) in &mut existing_q {
        if let Some(rep) = client.loot_drops.get(&loot.id) {
            present.insert(loot.id, entity);
            if let Some(mut clips) = clips {
                let (clip, repeat) = crate_clip(rep.unlock_secs);
                clips.show(clip, repeat);
            }
            tf.translation.x = rep.pos.x;
            tf.translation.z = rep.pos.z;
            if loot.floats {
                tf.translation.y = loot.base_y + 0.14 + (t * 2.4 + f32::from(loot.id)).sin() * 0.08;
                tf.rotate_y(time.delta_secs() * 1.1);
            }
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
        let sack = matches!(rep.kind, LootDropKind::DropSack | LootDropKind::DeathBox);
        let mut spawned = commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            SpawnedLootVisual {
                id,
                base_y: rep.pos.y,
                floats: sack,
                undressed: sack,
            },
            Name::new(format!("LootDrop_{stem}_{id}")),
            WorldAssetRoot(h),
            Transform::from_translation(rep.pos + Vec3::Y * if sack { 0.14 } else { 0.0 }),
        ));
        if !sack {
            let (clip, repeat) = crate_clip(rep.unlock_secs);
            spawned.insert(PropClips::new(asset_server.load(asset_path), clip, repeat));
        }
    }
}

/// `animctrl/fadianji.controller` has two states: `CloseIdle` shows `close`, and `Open` loops
/// `open`, the running engine. The model's other clips are in neither.
fn generator_clip(running: bool) -> (&'static str, bool) {
    if running { ("open", true) } else { ("close", false) }
}

/// A locked crate idles; one that can be opened shows its lid up. `AirdropItem` plays
/// `open` once a crate that needed unlocking is unlocked; ours unlock by themselves [designed].
fn crate_clip(unlock_secs: f32) -> (&'static str, bool) {
    if unlock_secs > 0.0 { ("idle", true) } else { ("open", false) }
}

pub(crate) type AvatarWeaponQuery<'w, 's> =
    Query<'w, 's, (Entity, Option<&'static Children>), With<LocalArenaAvatar>>;

#[derive(SystemParam)]
pub(crate) struct HandModelAssets<'w> {
    manifest: Res<'w, AssetManifest>,
    catalog: Res<'w, crate::weapons::GunCatalog>,
    shared: Option<Res<'w, ArenaSharedAssets>>,
    asset_server: Res<'w, AssetServer>,
}

impl HandModelAssets<'_> {
    pub(crate) fn mount(&self, commands: &mut Commands, socket: Entity, id: u16) -> Option<Entity> {
        let prop = self.catalog.held_props.get(&id).and_then(|index| self.manifest.props.get(*index));
        if let Some(prop) = prop {
            return Some(commands.spawn((Name::new(format!("InGameWeapon_{}", prop.name)), ChildOf(socket), Transform::IDENTITY, Visibility::Inherited))
                .with_child((WorldAssetRoot(self.asset_server.load(format!("{}#Scene0", prop.asset_path))),
                    crate::actor_rig::weapon_hand_socket_transform(&prop.name))).id());
        }
        let shared = self.shared.as_deref()?;
        if i32::from(id) != crate::weapons::HARPOON_ID { return None; }
        let rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        Some(commands.spawn((Name::new("InGameWeapon_HarpoonIconPreview"), ChildOf(socket), Transform::IDENTITY, Visibility::Inherited))
            .with_child((Mesh3d(shared.harpoon_preview_mesh.clone()), MeshMaterial3d(shared.harpoon_preview_material.clone()),
                Transform::from_translation(-(rotation * Vec3::new(0.16, -0.15, 0.0))).with_rotation(rotation))).id())
    }
}

pub(crate) fn sync_ingame_weapon_socket(
    mut commands: Commands,
    assets: HandModelAssets,
    survival: Res<SurvivalSessionState>,
    avatar_q: AvatarWeaponQuery,
    mount_q: Query<(Entity, &LocalArenaWeaponMount)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
) {
    let held_id = if survival.driving_vehicle_id != 0 || survival.hands_busy() {
        0
    } else {
        survival.active_item().held_id()
    };
    if held_id == 0 {
        for (entity, _) in &mount_q { commands.entity(entity).try_despawn(); }
        return;
    }
    if let Ok((_, mount)) = mount_q.single()
        && mount.held_id == held_id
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

    if let Some(mount) = assets.mount(&mut commands, socket, held_id) {
        commands.entity(mount).insert(LocalArenaWeaponMount { held_id });
    }
}

/// The length of the drinking motion, `kongshou_zhan_heshui`.
const DRINK_SECS: f32 = 1.83;

/// The drink button shows where one can drink; it and its key take one drink.
/// Takes over what the server says about the item in use: its sound at the start and, for a
/// medicine used to the end, the healing on the body.
/// The nearest other player within `reach` of `at` in the state `anim`.
fn nearest_peer(client: &NetClientState, anim: u8, at: Vec3, reach: f32) -> Option<u16> {
    client
        .visible_peers
        .values()
        .filter(|peer| Some(peer.player_id) != client.local_player_id && peer.anim_state == anim)
        .map(|peer| (peer.player_id, Vec3::from_array(peer.pos).distance_squared(at)))
        .filter(|&(_, far)| far <= reach * reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

fn follow_item_use(ctx: &mut InGameInputCtx, item: i32, left: f32, total: f32) {
    let (was, left_before) = (ctx.survival.using_item, ctx.survival.use_left);
    (ctx.survival.using_item, ctx.survival.use_left, ctx.survival.use_total) = (item, left, total);
    if item == was {
        return;
    }
    let extra = |id: i32| ctx.configs.item_cfgs.iter().find(|row| row.id == id).map(|row| (row.item_type, row.extras.clone()));
    if was != 0 && item == 0 && left_before < 0.2 && extra(was).is_some_and(|(kind, _)| kind == 32) {
        let at = ctx.client.local_player_state().map_or(Vec3::ZERO, |p| Vec3::from_array(p.pos));
        ctx.fx.play_effect_at_world_pos(16, at + Vec3::Y, 0.0, Some(&ctx.configs));
    }
    // `cfg.ItemCfg.extras[6]` names the sound of the use.
    let sound = extra(item).and_then(|(_, extras)| extras.get(6).map(|&id| id as i32));
    if let Some(row) = sound.and_then(|id| ctx.configs.sound_cfg(id)) {
        ctx.audio.play_2d(&row.path.clone(), 1.0);
    }
}

fn drink(ctx: &mut InGameInputCtx, avatar: Option<Vec3>, barred: bool, modal_open: bool) {
    let asked = std::mem::take(&mut ctx.survival.drink_asked) || !modal_open && ctx.actions.down(20);
    let pos = ctx.client.local_player_state().map(|state| Vec3::from_array(state.pos)).or(avatar);
    ctx.survival.drink_water = ctx.terrain_opt.as_deref().zip(pos)
        .filter(|&(terrain, pos)| !barred && ctx.client.hp > 0 && near_water(terrain, pos))
        .map(|(terrain, pos)| fresh_water(&GameTables::shared(), terrain.map_id, pos));
    let Some(fresh) = ctx.survival.drink_water else {
        return;
    };
    // [designed] One drink at a time.
    if !asked || ctx.survival.drink_secs > 0.0 {
        return;
    }
    ctx.client.send_world_op(OP_DRINK, 0, 0, 0, Vec3::ZERO);
    ctx.survival.drink_secs = DRINK_SECS;
    // cfg.SoundCfg 715, and 716 or 717 by sex for the sea.
    let sound = match (fresh, ctx.profile.sex_male) {
        (true, _) => "item_heyinliao",
        (false, true) => "item_heyinliao_haishuinan",
        (false, false) => "item_heyinliao_haishuinv",
    };
    ctx.audio.play_2d(sound, 1.0);
    if !fresh {
        ctx.survival.status_banner = ctx.configs.get_string(&ctx.l10n, 1105, &[]);
        ctx.survival.status_banner_secs = 3.5;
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
    mut child_vis_q: Query<
        &mut Visibility,
        (Without<BuildGhostPreview>, Without<ParticleBurstFx>, Without<TracerFx>),
    >,
    mut tracer_q: Query<
        (Entity, &mut TracerFx, &mut Transform),
        (Without<BuildGhostPreview>, Without<ParticleBurstFx>),
    >,
    mut particle_q: Query<
        (Entity, &mut ParticleBurstFx, &mut Transform),
        (Without<BuildGhostPreview>, Without<TracerFx>),
    >,
) {
    let dt = time.delta_secs();
    for (e, mut fx, mut tf) in &mut tracer_q {
        fx.ttl -= dt;
        if fx.ttl <= 0.0 {
            commands.entity(e).try_despawn();
        } else {
            tf.translation += fx.vel * dt;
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
        tf.scale = Vec3::splat(survival.ghost_kind.model_scale());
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
                        .try_remove::<MeshMaterial3d<StandardMaterial>>()
                        .try_insert(MeshMaterial3d(want_holo.clone()));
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
    terrain_opt: Option<Res<TerrainColliderGrid>>,
    pred_opt: Option<Res<crate::vehicle_monitor::LocalVehiclePrediction>>,
    cam_q: Query<&Transform, (With<ArenaFollowCamera>, Without<LocalArenaAvatar>)>,
    mut local_q: Query<
        (
            &mut Transform,
            &mut Visibility,
            &mut PoseBlend,
            Option<&crate::player_controller::PlayerController>,
        ),
        With<LocalArenaAvatar>,
    >,
) {
    let Some(srv_local) = client.local_player_state() else {
        return;
    };
    let Ok((mut tf, mut vis, mut blend, pc_opt)) = local_q.single_mut() else {
        return;
    };
    let mut seated_vehicle_kind: Option<VehicleKind> = None;
    if let Some((pred_origin, pred_rot, kind)) = pred_opt.as_deref().and_then(|p| {
        p.active_full_pose(
            survival.driving_vehicle_id,
            terrain_opt.as_deref(),
            client.structures.values(),
        )
    }) {
        // Lock avatar & camera anchor directly to 60fps predicted vehicle seat pose (eliminates jitter).
        tf.translation = pred_origin + pred_rot * kind.seat_offset();
        tf.rotation = pred_rot;
        blend.tick = None;
        seated_vehicle_kind = Some(kind);
    } else if survival.driving_vehicle_id != 0
        && let Some(rep_v) = client.vehicles.get(&survival.driving_vehicle_id)
    {
        let (seat_pos, seat_rot) = rep_v.driver_seat_world_pose();
        tf.translation = seat_pos;
        tf.rotation = seat_rot;
        blend.tick = None;
        seated_vehicle_kind = Some(rep_v.kind);
    } else {
        let target = Vec3::new(srv_local.pos[0], srv_local.pos[1], srv_local.pos[2]);
        let alpha = (18.0 * time.delta_secs()).clamp(0.0, 1.0);
        tf.translation = blend.sample(client.pose_tick.unwrap_or(client.server_tick), tf.translation, target, time.delta_secs());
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
    let first_person_scoped = pc_opt.is_some_and(|pc| pc.sight.is_some());
    let hide_in_enclosed_hull = seated_vehicle_kind.is_some_and(|k| !k.exposes_driver_visual());
    let want_vis = if first_person_scoped || hide_in_enclosed_hull {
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
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, PlayerProfileSave>,
    actions: Res<'w, crate::settings::GameActions>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_btn: Res<'w, ButtonInput<MouseButton>>,
    motion: Res<'w, AccumulatedMouseMotion>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    survival: Res<'w, SurvivalSessionState>,
    client: ResMut<'w, NetClientState>,
    terrain_opt: Option<Res<'w, TerrainColliderGrid>>,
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
    mut freelook_grace: Local<f32>,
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
    let modal_open = ctx.survival.screen_blocks_input()
        || ctx.gm_panel_opt.as_deref().is_some_and(|g| g.open);
    // A screen that leaves the player moving still takes the cursor.
    let frees_cursor = modal_open || ctx.survival.modal_cursor;
    if frees_cursor || ctx.keys.just_pressed(KeyCode::Escape) {
        *cursor_locked = false;
    } else if ctx.actions.down(800) {
        *cursor_locked = !*cursor_locked;
    }
    for mut copts in &mut ctx.cursor_q {
        let want_grab = if *cursor_locked && !frees_cursor {
            bevy::window::CursorGrabMode::Locked
        } else {
            bevy::window::CursorGrabMode::None
        };
        if copts.grab_mode != want_grab {
            copts.grab_mode = want_grab;
        }
        let want_vis = !(*cursor_locked && !frees_cursor);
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
    let sight = avatar_q.single().ok().and_then(|(_, _, pc)| pc?.sight);
    let look_sens = ArenaFollowCamera::fov_scaled_look_sensitivity(0.0055, rig.current_state.fov_deg);
    if !modal_open {
        let orbit = ctx.actions.held(10) || ctx.mouse_btn.pressed(MouseButton::Middle);
        let free_look = *cursor_locked || ctx.actions.held(22) || orbit;
        if free_look {
            let slider = sight
                .filter(|_| rig.current_state_kind == CameraStateKind::Scope)
                .and_then(|sight| sight.sensitivity_key(&ctx.configs.item_cfgs));
            let gain = crate::settings::look_gain(&ctx.profile, orbit, slider);
            rig.yaw -= ctx.motion.delta.x * look_sens * gain.x;
            rig.pitch = (rig.pitch + ctx.motion.delta.y * look_sens * gain.y)
                .clamp(rig.current_state.y_min_limit, rig.current_state.y_max_limit);
        }
        let yaw_turn = f32::from(ctx.keys.pressed(KeyCode::ArrowLeft))
            - f32::from(ctx.keys.pressed(KeyCode::ArrowRight));
        let pitch_turn = f32::from(ctx.keys.pressed(KeyCode::ArrowDown))
            - f32::from(ctx.keys.pressed(KeyCode::ArrowUp));
        rig.yaw += yaw_turn * 2.1 * dt;
        if orbit || ctx.actions.held(22)
            || (free_look && ctx.motion.delta != Vec2::ZERO) || yaw_turn != 0.0 || pitch_turn != 0.0 {
            *freelook_grace = 0.85;
        } else { *freelook_grace = (*freelook_grace - dt).max(0.0); }
        if *freelook_grace == 0.0 && ctx.survival.active_vehicle_speed > 1.0
            && ctx.survival.active_vehicle_kind.is_some()
            && let Ok((avatar, _, _)) = avatar_q.single()
        {
            rig.follow_car_heading((avatar.rotation * Vec3::Z).with_y(0.0).normalize_or(Vec3::Z), dt);
        }
        rig.pitch = (rig.pitch + pitch_turn * 1.6 * dt).clamp(-0.65, 1.32);

        let scroll_y = match ctx.scroll.unit {
            MouseScrollUnit::Line => ctx.scroll.delta.y * 0.8,
            MouseScrollUnit::Pixel => ctx.scroll.delta.y * 0.02,
        };
        // A sight has one zoom, so the wheel does nothing in it.
        if rig.current_state_kind != CameraStateKind::Scope && !ctx.survival.pick.open() {
            // The wheel moves the mark of an open pick list instead.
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
            pc_opt.map_or(0.0, |p| p.ads_blend),
            pc_opt.map_or(0.0, |p| p.recoil_pitch),
            pc_opt.map_or(0.0, |p| p.recoil_yaw),
        ),
        Err(_) => (Vec3::ZERO, false, false, false, false, 0.0, 0.0, 0.0),
    };

    let optic_fov = sight.map_or(crate::optics::WORLD_FOV, |sight| sight.fov(&ctx.configs.item_cfgs));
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
    }
    rig.distance_scale = crate::settings::setting_value(&ctx.profile, "camera_distance");
    let next_state = if ctx.client.hp == 0 {
        CameraStateKind::Dead
    } else if let Some(vehicle) = ctx.client.vehicles.get(&ctx.survival.driving_vehicle_id) {
        let tables = crate::sim::tables::GameTables::shared();
        let state = tables.vehicles.iter().find(|row| row.id == vehicle.cfg_id)
            .map_or("", |row| row.main_camera_state_name.as_str());
        CameraStateKind::for_vehicle(vehicle.cfg_id, state)
    } else if ctx.survival.in_water {
        CameraStateKind::Swim
    } else if matches!(ctx.survival.active_item(), HotbarItem::Build(_)) {
        CameraStateKind::Build
    } else if sight.is_some() {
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

fn build_crossed_tracer_ribbon_mesh(half_width: f32) -> Mesh {
    // Local Z runs from -1.0 (tail) to 0.0 (leading bullet tip), crossed along X and Y so it has
    // zero box corners and remains visible from all camera angles.
    let w = half_width;
    let positions = vec![
        // Horizontal ribbon (X-Z)
        [-w, 0.0, -1.0],
        [w, 0.0, -1.0],
        [w, 0.0, 0.0],
        [-w, 0.0, 0.0],
        // Vertical ribbon (Y-Z)
        [0.0, -w, -1.0],
        [0.0, w, -1.0],
        [0.0, w, 0.0],
        [0.0, -w, 0.0],
    ];
    let normals = vec![
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
    ];
    let uvs = vec![
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [0.0, 0.0],
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
    ];
    let indices = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    let _ = mesh.try_insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn build_soft_tracer_streak_image(tint: [u8; 3]) -> Image {
    let w = 64u32;
    let h = 64u32;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        let long = smoothstep_f32(0.02, 0.76, v) * (1.0 - smoothstep_f32(0.80, 0.99, v));
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let dist = (u * 2.0 - 1.0).abs();
            let lat = (1.0 - smoothstep_f32(0.0, 0.92, dist)).powf(2.2);
            let intensity = (lat * long).clamp(0.0, 1.0);
            let hot = intensity.powi(3);
            let r = ((f32::from(tint[0]) * (1.0 - hot) + 255.0 * hot) * intensity).round() as u8;
            let g = ((f32::from(tint[1]) * (1.0 - hot) + 252.0 * hot) * intensity).round() as u8;
            let b = ((f32::from(tint[2]) * (1.0 - hot) + 235.0 * hot) * intensity).round() as u8;
            let a = (intensity * 255.0).round() as u8;
            data.extend_from_slice(&[r, g, b, a]);
        }
    }
    Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

fn build_circular_impact_decal_image(rim: [u8; 3]) -> Image {
    let w = 64u32;
    let h = 64u32;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let dy = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
        for x in 0..w {
            let dx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let r = (dx * dx + dy * dy).sqrt();
            if r >= 0.88 {
                data.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let ang = dy.atan2(dx);
            let wobble = 1.0 + 0.11 * (ang * 5.0).sin() + 0.07 * (ang * 9.0 + 1.4).cos();
            let rw = r * wobble;
            let core_mask = 1.0 - smoothstep_f32(0.16, 0.30, rw);
            let outer_fade = 1.0 - smoothstep_f32(0.32, 0.80, rw);
            let alpha = (core_mask * 0.92 + (1.0 - core_mask) * outer_fade * 0.72).clamp(0.0, 0.94);
            let r_ch = (18.0 * core_mask + f32::from(rim[0]) * (1.0 - core_mask)).round() as u8;
            let g_ch = (16.0 * core_mask + f32::from(rim[1]) * (1.0 - core_mask)).round() as u8;
            let b_ch = (15.0 * core_mask + f32::from(rim[2]) * (1.0 - core_mask)).round() as u8;
            data.extend_from_slice(&[r_ch, g_ch, b_ch, (alpha * 255.0).round() as u8]);
        }
    }
    Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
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
        0.18,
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
    let total_len = delta.length().max(0.25);
    let dir = delta / total_len;
    let rot = Quat::from_rotation_arc(Vec3::Z, dir);
    let is_electric = mat == shared.tracer_electric_mat || mat == shared.electric_mat;
    let beam_mat = if mat == shared.spark_mat {
        shared.tracer_rocket_mat.clone()
    } else if is_electric {
        shared.tracer_electric_mat.clone()
    } else {
        shared.tracer_mat.clone()
    };

    if is_electric {
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
            bevy::light::NotShadowReceiver,
            TracerFx {
                vel: Vec3::ZERO,
                ttl,
            },
            Mesh3d(shared.tracer_mesh.clone()),
            MeshMaterial3d(beam_mat),
            Transform::from_translation(end)
                .with_rotation(rot)
                .with_scale(Vec3::new(thickness * 0.85, thickness * 0.85, total_len)),
        ));
    } else {
        let streak_len = total_len.clamp(0.35, 2.35);
        let speed = 210.0_f32;
        let flight_ttl = ((total_len - streak_len).max(0.0) / speed).clamp(0.045, 0.34);
        commands.spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            bevy::light::NotShadowCaster,
            bevy::light::NotShadowReceiver,
            TracerFx {
                vel: dir * speed,
                ttl: flight_ttl,
            },
            Mesh3d(shared.tracer_mesh.clone()),
            MeshMaterial3d(beam_mat),
            Transform::from_translation(start + dir * streak_len)
                .with_rotation(rot)
                .with_scale(Vec3::new(thickness * 0.85, thickness * 0.85, streak_len)),
        ));
    }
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
            bevy::light::NotShadowCaster,
            bevy::light::NotShadowReceiver,
            ParticleBurstFx {
                vel,
                ttl: 0.30,
                max_ttl: 0.30,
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

/// The system that writes the action prompt, with what it reads: an avatar, a
/// camera behind it looking level, and no screen open.
#[cfg(test)]
pub(crate) fn add_prompt_system(app: &mut App, avatar: Vec3) {
    add_interact_key(app);
    app.insert_resource(crate::config::load_small_configs_for_tests())
        .init_resource::<Time>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<crate::settings::GameActions>()
        .init_resource::<LocalizationDb>()
        .init_resource::<PlayerProfileSave>()
        .init_resource::<crate::audio_mgr::AudioManager>()
        .init_resource::<crate::effect_mgr::EffectMgr>()
        .init_resource::<SurvivalSessionState>()
        .init_resource::<NetClientState>()
        .init_resource::<TerrainColliderGrid>()
        .add_message::<DemolishAsked>()
        .add_message::<ObjectMenuAsked>()
        .insert_resource(ArenaSharedAssets {
            harpoon_preview_mesh: default(),
            bag_mat: default(),
            bed_mat: default(),
            harpoon_preview_material: default(),
            peer_mesh: default(),
            bot_mat: default(),
            human_mat: default(),
            ghost_mat_ok: default(),
            ghost_mat_bad: default(),
            tracer_mesh: default(),
            tracer_mat: default(),
            tracer_rocket_mat: default(),
            tracer_electric_mat: default(),
            decal_mesh: default(),
            decal_scorch_mat: default(),
            decal_metal_mat: default(),
            decal_wood_mat: default(),
            particle_mesh: default(),
            spark_mat: default(),
            chip_mat: default(),
            blood_mat: default(),
            electric_mat: default(),
            base_nodes: default(),
            scene_nodes: default(),
            _pinned_node_scenes: default(),
        })
        .add_systems(Update, handle_ingame_hotkeys_and_actions);
    let camera = Transform::from_translation(avatar + Vec3::new(0.0, 2.0, 6.0));
    app.world_mut().spawn((LocalArenaAvatar, Transform::from_translation(avatar)));
    app.world_mut().spawn((ArenaFollowCamera::new(avatar, 0.0, 0.0, 6.0), camera));
}

/// What the prompt says of a planted seed: when it ripens, then how to take it. Only a swing
/// harvests; a bullet destroys a plant. The words are [designed].
fn plant_prompt(name: &str, grow_secs: u32, held: HotbarItem, meets: bool, fire_key: &str) -> String {
    if grow_secs > 0 {
        let (hours, minutes, seconds) = (grow_secs / 3600, grow_secs / 60 % 60, grow_secs % 60);
        return format!("{name} - ripe in {hours}:{minutes:02}:{seconds:02}");
    }
    if matches!(held, HotbarItem::Firearm(_) | HotbarItem::QuickItem(_)) {
        return format!("{name} - ripe, harvest it with a swing");
    }
    node_prompt(name, None, held, meets, fire_key)
}

/// What the prompt says of the resource node under the crosshair. `missing` is the tool the
/// node takes and `held` is not; `meets` is whether a swing from here reaches it. A bullet
/// gathers from afar, so a gun needs no step closer. The two refusals are [designed].
fn node_prompt(label: &str, missing: Option<String>, held: HotbarItem, meets: bool, fire_key: &str) -> String {
    match missing {
        Some(tool) => format!("{label} - needs {tool}"),
        // A held item that is used, not swung, gathers nothing.
        None if matches!(held, HotbarItem::QuickItem(_)) => label.to_owned(),
        None if !meets && !matches!(held, HotbarItem::Firearm(_)) => format!("{label} - walk closer to harvest"),
        None => format!("[{fire_key}] Harvest {label}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_prompt_offers_a_harvest_only_where_a_hit_gathers() {
        use HotbarItem::{Empty, Firearm, Hammer};
        let say = |missing: Option<&str>, held, meets| {
            node_prompt("Iron Mine", missing.map(str::to_owned), held, meets, "Mouse 1")
        };
        assert_eq!(say(None, Hammer, true), "[Mouse 1] Harvest Iron Mine");
        assert_eq!(say(None, Hammer, false), "Iron Mine - walk closer to harvest");
        assert_eq!(say(None, Empty, false), "Iron Mine - walk closer to harvest");
        assert_eq!(say(None, Firearm(52001), false), "[Mouse 1] Harvest Iron Mine");
        assert_eq!(say(Some("Refined Axe"), Firearm(52001), true), "Iron Mine - needs Refined Axe");
        use crate::world_physics::ResourceNodeKind::{IronOre, PineTree, StoneOre, TitaniumOre};
        // The tool named is the first the node's cfg list holds.
        assert_eq!(needed_tool(TitaniumOre, NodeHit::Gun), Some(55003));
        assert_eq!(needed_tool(StoneOre, NodeHit::Knife), Some(55001));
        assert_eq!(needed_tool(PineTree, NodeHit::Hammer), Some(55001));
        assert_eq!(needed_tool(IronOre, NodeHit::Hand), None);
        assert_eq!(needed_tool(IronOre, NodeHit::Gun), None);
    }

    #[test]
    fn a_dead_monster_lies_for_its_disappear_time_and_has_a_clip_to_die_by() {
        use crate::sim::ids::monster_ref;
        for kind in [EnemyKind::Infected, EnemyKind::ArmoredInfected] {
            assert_eq!(corpse_secs(monster_ref(kind)), 10.0, "{kind:?}");
            let path = crate::config::resolve_assets_root().join(format!("models/{}.glb", kind.glb_stem()));
            let glb = std::fs::read(path).unwrap();
            let size = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + size]).unwrap();
            let clips: Vec<_> = json["animations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|clip| (clip["name"].as_str().unwrap().to_owned(), AnimationNodeIndex::new(0)))
                .collect();
            for (state, clip) in [(AnimState::Dead, "_die01"), (AnimState::Attack, "_attack01")] {
                let picked = crate::actor_rig::pick_clip_for_state(state, &clips).unwrap().0;
                assert!(clips[picked].0.ends_with(clip), "{kind:?} {state:?}: {}", clips[picked].0);
            }
        }
        assert_eq!(corpse_secs(monster_ref(EnemyKind::PortBossMech)), 0.0);
    }

    #[test]
    fn a_plant_prompt_says_when_it_ripens_and_never_offers_a_shot() {
        use HotbarItem::{Firearm, Hammer};
        assert_eq!(plant_prompt("Wheat", 1798, Hammer, true, "Mouse 1"), "Wheat - ripe in 0:29:58");
        assert_eq!(plant_prompt("Wheat", 0, Hammer, true, "Mouse 1"), "[Mouse 1] Harvest Wheat");
        assert_eq!(plant_prompt("Wheat", 0, Hammer, false, "Mouse 1"), "Wheat - walk closer to harvest");
        assert_eq!(plant_prompt("Wheat", 0, Firearm(52001), true, "Mouse 1"), "Wheat - ripe, harvest it with a swing");
    }

    #[test]
    fn closing_the_window_leaves_the_server() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Window").unwrap();
        let mut client = NetClientState::default();
        client.connect(server.local_addr(), "3.14.0.0", "Account_A", 8).unwrap();
        let step = |server: &mut NetServerHandle| {
            std::thread::sleep(std::time::Duration::from_millis(1));
            server.poll_and_step(0.0);
        };
        assert!((0..200).any(|_| {
            step(&mut server);
            client.poll_receive("Account_A", "3.14.0.0", 8);
            client.local_player_id.is_some()
        }));
        let mut app = App::new();
        app.insert_resource(client).add_systems(Last, disconnect_on_app_exit.run_if(on_message::<AppExit>));
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert!((0..200).any(|_| {
            step(&mut server);
            server.world.players.is_empty()
        }));
        assert_eq!(server.world.bodies.len(), 1);
    }

    #[test]
    fn quitting_while_downed_saves_the_death() {
        use crate::sim::{DamageKind, DamageSource, WOOD_ITEM_ID};
        for closes_the_app in [true, false] {
            let dir = std::env::temp_dir().join(format!("bevy_zero_game_downed_exit_{}_{closes_the_app}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut server = NetServerHandle::bind("127.0.0.1:0", "Downed exit").unwrap();
            server.world.data_dir = dir.clone();
            let address = "127.0.0.1:31045".parse().unwrap();
            let pid = server.world.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
            let player = server.world.players.get_mut(&pid).unwrap();
            // A defibrillator to be saved by, so that he goes down and does not die at once.
            player.grant(&server.world.craft_catalog, &[(crate::sim::downed::DEFIBRILLATOR_ID, 1)]);
            server.world.damage_player(DamageSource::new(DamageKind::Gun, 0), pid, 10_000);
            assert!(server.world.players[&pid].downed.is_some());
            assert!(server.world.players[&pid].inventory.amount(WOOD_ITEM_ID) > 0);
            let path = server.world.saved_base_path(pid);
            let mut client = NetClientState::default();
            client.local_player_id = Some(pid);
            let mut app = App::new();
            app.insert_resource(server).insert_resource(client).init_resource::<SurvivalSessionState>();
            if closes_the_app {
                app.add_systems(Last, autosave_on_app_exit.run_if(on_message::<AppExit>));
                app.world_mut().write_message(AppExit::Success);
            } else {
                app.add_systems(PreUpdate, exit_ingame_arena);
            }
            app.update();
            assert!(path.exists());

            // The next session.
            let mut next = NetServerHandle::bind("127.0.0.1:0", "Downed exit").unwrap();
            next.world.data_dir = dir.clone();
            next.world.restore_saved_base("Account_A", 1);
            let pid = next.world.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
            let player = &next.world.players[&pid];
            assert_eq!(player.inventory.amount(WOOD_ITEM_ID), 0, "closes the app: {closes_the_app}");
            assert!(player.downed.is_none());
            let boxed = next.world.loot_drops.iter().filter(|drop| drop.owner.as_deref() == Some("Account_A"));
            assert!(boxed.flat_map(|drop| &drop.stacks).any(|&(item, _)| item == WOOD_ITEM_ID));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn leaving_the_game_and_closing_the_app_save_the_player() {
        let dir = std::env::temp_dir().join(format!("bevy_zero_game_autosave_exit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Autosave").unwrap();
        server.world.data_dir = dir.clone();
        let address = "127.0.0.1:31044".parse().unwrap();
        let pid = server.world.accept_or_reject_client(address, "Account_A".to_owned()).unwrap();
        let path = server.world.saved_base_path(pid);
        let mut client = NetClientState::default();
        client.local_player_id = Some(pid);
        let mut app = App::new();
        app.insert_resource(server)
            .insert_resource(client)
            .init_resource::<SurvivalSessionState>()
            .add_systems(Last, autosave_on_app_exit.run_if(on_message::<AppExit>));
        app.update();
        assert!(!path.exists(), "nothing closes the app yet");
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert!(path.exists(), "closing the app saves");

        std::fs::remove_file(&path).unwrap();
        app.add_systems(PreUpdate, exit_ingame_arena);
        app.update();
        assert!(path.exists(), "leaving the game saves");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_learned_drawings_the_server_names_reach_the_crafting_page() {
        let mut app = modal_app();
        app.update();
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.progress = Some(Box::new(crate::net::protocol::NetProgress {
            learned_drawings: vec![57008, 57048],
            ..default()
        }));
        client.progress_unread = true;
        app.update();
        let survival = app.world().resource::<SurvivalSessionState>();
        assert_eq!(survival.learned_drawings, [57008, 57048].into());
        assert!(!app.world().resource::<NetClientState>().progress_unread);
    }

    /// The action, camera and modal systems over a driven car, with a window
    /// whose cursor can be locked.
    fn modal_app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            bevy::state::app::StatesPlugin,
        ))
        .insert_state(AppState::InGame)
        .init_asset::<Image>()
        .init_asset::<Font>();
        add_prompt_system(&mut app, Vec3::new(0.0, 200.0, 0.0));
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<crate::vehicle_monitor::LocalVehiclePrediction>()
            .add_plugins(crate::ported::runtime::PortedRuntimePlugin)
            .add_systems(PreUpdate, crate::settings::sample_actions)
            .add_systems(
                Update,
                arena_camera_controller_system.after(handle_ingame_hotkeys_and_actions),
            );
        add_modal_systems(&mut app);
        for (name, kind) in [("MailPanel", Modal::Dialog), ("AnnouncePanel", Modal::Held)] {
            crate::ported::runtime::register_panel(
                &mut app,
                crate::ported::runtime::PortedEntry {
                    name,
                    asset: if name == "MailPanel" {
                        "ui_panels/MailPanel.json"
                    } else {
                        "ui_panels/AnnouncePanel.json"
                    },
                    slots: &[],
                    clicks: Vec::new(),
                },
            );
            crate::ported::runtime::declare_modal(&mut app, name, kind);
        }
        app.world_mut().spawn((
            Window::default(),
            bevy::window::PrimaryWindow,
            bevy::window::CursorOptions::default(),
        ));
        let car = crate::world_physics::ReplicatedVehicle::spawn(
            &crate::sim::tables::GameTables::shared(),
            1,
            VehicleKind::OffroadJeep.vehicle_cfg_id(),
            Vec3::new(0.0, 200.0, 0.0),
            0.0,
        )
        .unwrap();
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.local_player_id = Some(1);
        client
            .vehicles
            .insert(1, crate::world_physics::ReplicatedVehicle { driver_id: 1, ..car });
        app
    }

    /// One frame with `press` going down and `release` coming up.
    fn frame(app: &mut App, press: &[KeyCode], release: &[KeyCode]) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.clear();
        for &key in press {
            keys.press(key);
        }
        for &key in release {
            keys.release(key);
        }
        app.update();
    }

    fn throttle(app: &App) -> f32 {
        app.world()
            .resource::<crate::vehicle_monitor::LocalVehiclePrediction>()
            .input
            .throttle
    }

    fn cursor_is_locked(app: &mut App) -> bool {
        let mut cursors = app.world_mut().query::<&bevy::window::CursorOptions>();
        let cursor = cursors.single(app.world()).unwrap();
        cursor.grab_mode == bevy::window::CursorGrabMode::Locked
    }

    #[test]
    fn the_quick_medicine_works_up_to_the_players_maximum_hp() {
        let mut app = modal_app();
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        // Physique level 2: 110 HP.
        client.active_handoff = Some(crate::net::protocol::GsToBsHandoffDto {
            ticket_id: 1,
            bs_id: 1,
            game_mode: 1,
            map_id: 1,
            region_id: 1,
            account_name: "Test".into(),
            role_name: "Test".into(),
            sex_male: true,
            role_preset_id: 1,
            talent_physique_lv: 2,
            talent_mental_lv: 1,
            unlocked_talent_count: 0,
            blueprint_count: 0,
            bs_ip: "127.0.0.1".into(),
            bs_port: 1,
        });
        (client.hp, client.bandages) = (110, 1);
        // The quick medicine key, 8.
        frame(&mut app, &[KeyCode::Digit8], &[]);
        let used = |app: &App| app.world().resource::<SurvivalSessionState>().supply_cooldown > 0.0;
        assert!(!used(&app), "nothing to heal");
        app.world_mut().resource_mut::<NetClientState>().hp = 105;
        frame(&mut app, &[], &[KeyCode::Digit8]);
        frame(&mut app, &[KeyCode::Digit8], &[]);
        assert!(used(&app), "105 of 110 HP");
    }

    #[test]
    fn a_modal_panel_blocks_movement_and_frees_the_cursor() {
        let mut app = modal_app();
        frame(&mut app, &[KeyCode::KeyW, KeyCode::ControlLeft], &[]);
        frame(&mut app, &[], &[KeyCode::ControlLeft]);
        assert_eq!(throttle(&app), 1.0);
        assert!(cursor_is_locked(&mut app));

        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .craft_menu_open = true;
        app.world_mut()
            .write_message(crate::ported::runtime::OpenPorted("MailPanel"));
        frame(&mut app, &[], &[]);
        assert_eq!(throttle(&app), 0.0);
        assert!(!cursor_is_locked(&mut app));
        let survival = app.world().resource::<SurvivalSessionState>();
        assert!(!survival.craft_menu_open, "the bag would cover the panel");

        // Esc closes it and is not read by anything else.
        frame(&mut app, &[KeyCode::Escape], &[]);
        assert!(!app.world().resource::<Modals>().is_open("MailPanel"));
        let keys = app.world().resource::<ButtonInput<KeyCode>>();
        assert!(!keys.just_pressed(KeyCode::Escape));
        frame(&mut app, &[], &[KeyCode::Escape]);
        assert_eq!(throttle(&app), 1.0);
        let mut panels = app.world_mut().query::<&crate::ported::runtime::PortedPanel>();
        assert_eq!(panels.iter(app.world()).count(), 0);
    }

    #[test]
    fn a_popup_lies_over_the_bag_and_esc_leaves_the_bag_open() {
        let mut app = modal_app();
        crate::ported::runtime::declare_modal(&mut app, "popup", Modal::Popup);
        frame(&mut app, &[KeyCode::KeyW], &[]);
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .craft_menu_open = true;
        app.world_mut()
            .resource_mut::<Modals>()
            .open("popup", Modal::Popup);
        frame(&mut app, &[], &[]);
        assert_eq!(throttle(&app), 0.0);
        let survival = app.world().resource::<SurvivalSessionState>();
        assert!(survival.craft_menu_open && survival.modal_cursor);

        // A screen that opens over the popup still shuts the bag.
        app.world_mut()
            .write_message(crate::ported::runtime::OpenPorted("MailPanel"));
        frame(&mut app, &[], &[]);
        assert!(!app.world().resource::<SurvivalSessionState>().craft_menu_open);
        frame(&mut app, &[KeyCode::Escape], &[]);
        frame(&mut app, &[], &[KeyCode::Escape]);
        frame(&mut app, &[KeyCode::Escape], &[]);
        assert!(!app.world().resource::<Modals>().is_open("popup"));
        let keys = app.world().resource::<ButtonInput<KeyCode>>();
        assert!(!keys.just_pressed(KeyCode::Escape));
    }

    #[test]
    fn esc_leaves_a_held_screen_and_the_confirm_box_stops_the_player() {
        let mut app = modal_app();
        app.init_resource::<MessageBoxState>();
        frame(&mut app, &[KeyCode::KeyW], &[]);
        app.world_mut()
            .write_message(crate::ported::runtime::OpenPorted("AnnouncePanel"));
        frame(&mut app, &[], &[]);
        frame(&mut app, &[KeyCode::Escape], &[]);
        assert!(app.world().resource::<Modals>().is_open("AnnouncePanel"));
        assert_eq!(throttle(&app), 0.0);
        app.world_mut()
            .write_message(ClosePorted("AnnouncePanel"));
        frame(&mut app, &[], &[KeyCode::Escape]);
        assert_eq!(throttle(&app), 1.0);

        // A crawling player keeps moving but has the cursor.
        app.world_mut()
            .resource_mut::<Modals>()
            .open("downed", Modal::Crawl);
        frame(&mut app, &[], &[]);
        assert_eq!(throttle(&app), 1.0);
        assert!(app.world().resource::<SurvivalSessionState>().modal_cursor);
        app.world_mut().resource_mut::<Modals>().close("downed");

        app.world_mut()
            .resource_mut::<MessageBoxState>()
            .show_yes_no("", "", "");
        frame(&mut app, &[], &[]);
        assert_eq!(throttle(&app), 0.0);
    }

    #[test]
    fn a_generator_takes_the_interact_key_only_under_the_crosshair() {
        use crate::world_physics::ReplicatedStructure;
        let mut app = modal_app();
        let part = |id, kind, pos| ReplicatedStructure {
            id, owner_id: 1, kind, tier: 1, is_open: false, pos, rot_steps: 0, hp: 100, max_hp: 100,
        };
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.vehicles.clear();
        client.structures.insert(8, part(8, BuildPieceKind::Generator, Vec3::new(3.0, 200.0, 0.0)));
        frame(&mut app, &[], &[]);
        let survival = |app: &App| {
            let s = app.world().resource::<SurvivalSessionState>();
            (s.aimed_structure_id, s.tap_structure_id, s.hovered_prompt.clone())
        };
        assert_eq!(survival(&app), (None, None, String::new()), "standing by it offers nothing");

        // A door under the crosshair beside it keeps its own line and its own tap.
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.structures.insert(7, part(7, BuildPieceKind::Door, Vec3::new(0.0, 200.5, -2.0)));
        frame(&mut app, &[], &[]);
        let (aimed, tap, line) = survival(&app);
        assert_eq!((aimed, tap), (Some(7), Some(7)));
        assert!(line.contains("Open/Close Door") && !line.contains("Generator"), "{line}");

        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.structures.remove(&7);
        client.structures.get_mut(&8).unwrap().pos = Vec3::new(0.0, 201.3, -2.0);
        frame(&mut app, &[], &[]);
        let (aimed, tap, line) = survival(&app);
        assert_eq!((aimed, tap), (Some(8), Some(8)), "{line}");
        assert_eq!(line, "[F] Start/Refuel Generator (Grid 0%) | Hold [F] Menu");
    }

    /// A socket the client of `app` takes for its server, to read what it asks of it.
    fn wire(app: &mut App) -> std::net::UdpSocket {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.connect(server.local_addr().unwrap(), "test", "tester", 0).unwrap();
        client.phase = crate::net::transport::ClientLinkPhase::Connected;
        server
    }

    /// How many times the server has been asked to work a door since the last call.
    fn door_asks(server: &std::net::UdpSocket) -> usize {
        let mut bytes = [0; 2048];
        std::iter::from_fn(|| server.recv(&mut bytes).ok().map(|len| crate::net::protocol::decode_packet(&bytes[..len])))
            .filter(|packet| {
                matches!(packet, Ok(envelope)
                    if matches!(envelope.kind, crate::net::protocol::PacketKind::WorldOp { op: OP_TOGGLE_DOOR, .. }))
            })
            .count()
    }

    #[test]
    fn a_tap_and_a_hold_do_different_things() {
        let mut app = modal_app();
        let server = wire(&mut app);
        app.insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
            std::time::Duration::from_millis(100),
        ));
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.vehicles.clear();
        client.structures.insert(
            7,
            crate::world_physics::ReplicatedStructure {
                id: 7,
                owner_id: 1,
                kind: BuildPieceKind::Door,
                tier: 1,
                is_open: false,
                pos: Vec3::new(0.0, 200.5, -2.0),
                rot_steps: 0,
                hp: 100,
                max_hp: 100,
            },
        );
        frame(&mut app, &[], &[]);
        let aimed = app.world().resource::<SurvivalSessionState>().aimed_structure_id;
        assert_eq!(aimed, Some(7), "the door is in the sights");
        let taps = |app: &App| app.world().resource::<SurvivalSessionState>().tap_structure_id;
        assert_eq!(taps(&app), Some(7));

        // What the frames since the last call did: doors asked and sounds played, menus asked.
        let done = |app: &mut App| {
            let audio = &mut app.world_mut().resource_mut::<crate::audio_mgr::AudioManager>();
            let mut sounds: Vec<_> = audio
                .pending
                .drain(..)
                .filter_map(|command| match command {
                    crate::audio_mgr::AudioCommand::Play2d { clip_name, .. } => Some(clip_name),
                    _ => None,
                })
                .collect();
            sounds.extend(std::iter::repeat_n("toggle door".to_owned(), door_asks(&server)));
            let asked: Vec<_> = app
                .world_mut()
                .resource_mut::<Messages<ObjectMenuAsked>>()
                .drain()
                .collect();
            (sounds, asked)
        };
        done(&mut app);
        let toggled = vec!["toggle door".to_owned()];

        // The interact key is F. [cfg.PCKeyCodeCfg]
        frame(&mut app, &[KeyCode::KeyF], &[]);
        assert_eq!(done(&mut app), (vec![], vec![]), "nothing while it is down");
        frame(&mut app, &[], &[KeyCode::KeyF]);
        assert_eq!(done(&mut app), (toggled, vec![]));

        frame(&mut app, &[KeyCode::KeyF], &[]);
        let mut held = done(&mut app);
        // Six tenths of a second; a message lives two frames.
        for _ in 0..6 {
            frame(&mut app, &[], &[]);
            let (sounds, asked) = done(&mut app);
            held.0.extend(sounds);
            held.1.extend(asked);
        }
        assert_eq!(held, (vec![], vec![ObjectMenuAsked(7)]));
        frame(&mut app, &[], &[KeyCode::KeyF]);
        assert_eq!(done(&mut app), (vec![], vec![]), "a hold is not a tap as well");

        // A vehicle in reach comes first, and the door stays as it is.
        let car = crate::world_physics::ReplicatedVehicle::spawn(
            &crate::sim::tables::GameTables::shared(),
            1,
            VehicleKind::OffroadJeep.vehicle_cfg_id(),
            Vec3::new(1.5, 200.0, 0.0),
            0.0,
        )
        .unwrap();
        app.world_mut()
            .resource_mut::<NetClientState>()
            .vehicles
            .insert(1, car);
        frame(&mut app, &[], &[]);
        assert_eq!(taps(&app), None, "the car takes the tap");
        done(&mut app);
        frame(&mut app, &[KeyCode::KeyF], &[]);
        frame(&mut app, &[], &[KeyCode::KeyF]);
        let (sounds, _) = done(&mut app);
        assert!(sounds.contains(&"vehicle_common_shang".to_owned()), "{sounds:?}");
        assert!(
            !sounds.iter().any(|sound| sound == "toggle door"),
            "{sounds:?}"
        );
    }

    /// A sack beside a parked vehicle can still be taken up.
    #[test]
    fn a_drop_nearer_than_a_vehicle_takes_the_interact_key() {
        let mut app = modal_app();
        let car = crate::world_physics::ReplicatedVehicle::spawn(
            &crate::sim::tables::GameTables::shared(),
            1,
            VehicleKind::OffroadJeep.vehicle_cfg_id(),
            Vec3::new(3.0, 200.0, 0.0),
            0.0,
        )
        .unwrap();
        let sack = |x: f32| crate::world_physics::ReplicatedLootDrop {
            id: 9,
            kind: LootDropKind::DropSack,
            pos: Vec3::new(x, 200.0, 0.0),
            stacks: Vec::new(),
            table_id: 0,
            unlock_secs: 0.0,
            discarded: false,
            box_pile: false,
            ttl_secs: 0.0,
            owner: None,
        };
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.vehicles = [(1, car)].into();
        client.loot_drops = [(9, sack(1.0))].into();
        frame(&mut app, &[], &[]);
        let survival = app.world().resource::<SurvivalSessionState>();
        assert_eq!((survival.aimed_loot_drop_id, survival.near_vehicle_id), (Some(9), None));

        app.world_mut().resource_mut::<NetClientState>().loot_drops = [(9, sack(-4.0))].into();
        frame(&mut app, &[], &[]);
        let survival = app.world().resource::<SurvivalSessionState>();
        assert_eq!(survival.near_vehicle_id, Some(1), "the nearer vehicle keeps the key");
    }

    #[test]
    fn a_press_that_was_not_read_is_forgotten() {
        let mut app = modal_app();
        let server = wire(&mut app);
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.vehicles.clear();
        client.structures.insert(
            7,
            crate::world_physics::ReplicatedStructure {
                id: 7,
                owner_id: 1,
                kind: BuildPieceKind::Door,
                tier: 1,
                is_open: false,
                pos: Vec3::new(0.0, 200.5, -2.0),
                rot_steps: 0,
                hp: 100,
                max_hp: 100,
            },
        );
        frame(&mut app, &[], &[]);
        let toggled = |_: &mut App| door_asks(&server) > 0;
        let settings = |app: &mut App, open: bool| {
            app.world_mut()
                .resource_mut::<SurvivalSessionState>()
                .settings_open = open;
        };
        toggled(&mut app);

        // The key is let go over the settings menu.
        frame(&mut app, &[KeyCode::KeyF], &[]);
        settings(&mut app, true);
        frame(&mut app, &[], &[]);
        frame(&mut app, &[], &[KeyCode::KeyF]);
        settings(&mut app, false);
        frame(&mut app, &[], &[]);
        assert!(!toggled(&mut app));

        // The battle is left with the key down, and another one begins.
        frame(&mut app, &[KeyCode::KeyF], &[]);
        for (state, release) in [
            (AppState::MainLobby, &[][..]),
            (AppState::InGame, &[KeyCode::KeyF][..]),
        ] {
            app.world_mut()
                .resource_mut::<NextState<AppState>>()
                .set(state);
            frame(&mut app, &[], release);
        }
        assert!(!toggled(&mut app));

        // A press that is read still works.
        frame(&mut app, &[KeyCode::KeyF], &[]);
        frame(&mut app, &[], &[KeyCode::KeyF]);
        assert!(toggled(&mut app));
    }

    /// As over a demolish confirmation: the key that answers the box must not
    /// also close the panel under it or reach the settings menu.
    #[test]
    fn esc_on_a_confirm_box_over_a_modal_panel_only_closes_the_box() {
        use crate::ui::alert_box::{MessageBoxResult, add_message_box_key_system};

        let mut app = modal_app();
        app.init_resource::<MessageBoxState>();
        add_message_box_key_system(&mut app);
        app.world_mut()
            .write_message(crate::ported::runtime::OpenPorted("MailPanel"));
        frame(&mut app, &[], &[]);

        for (key, confirmed) in [(KeyCode::Escape, false), (KeyCode::Enter, true)] {
            app.world_mut()
                .resource_mut::<MessageBoxState>()
                .show_yes_no("", "", "demolish");
            frame(&mut app, &[], &[]);
            frame(&mut app, &[key], &[]);
            assert!(!app.world().resource::<MessageBoxState>().open);
            assert!(app.world().resource::<Modals>().is_open("MailPanel"));
            // Nothing after the box sees the key, the settings menu among it.
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(key));
            let results: Vec<_> = app
                .world_mut()
                .resource_mut::<Messages<MessageBoxResult>>()
                .drain()
                .collect();
            assert_eq!(results, [MessageBoxResult { tag: "demolish".to_owned(), confirmed }]);
            frame(&mut app, &[], &[key]);
        }

        // With the box gone the key is the panel's again.
        frame(&mut app, &[KeyCode::Escape], &[]);
        assert!(!app.world().resource::<Modals>().is_open("MailPanel"));
    }

    #[test]
    fn esc_shuts_the_map_settings_before_the_map() {
        use crate::ui::battle_map::BattleMapState;

        let mut app = modal_app();
        app.init_resource::<BattleMapState>();
        let open_both = |app: &mut App| {
            let mut map = app.world_mut().resource_mut::<BattleMapState>();
            map.open = true;
            map.settings_panel_open = true;
            app.world_mut()
                .resource_mut::<SurvivalSessionState>()
                .map_open = true;
        };
        let shown = |app: &App| {
            let map = app.world().resource::<BattleMapState>();
            (map.open, map.settings_panel_open)
        };
        let esc = |app: &mut App| {
            frame(app, &[KeyCode::Escape], &[]);
            frame(app, &[], &[KeyCode::Escape]);
        };
        open_both(&mut app);
        frame(&mut app, &[], &[]);
        esc(&mut app);
        assert_eq!(shown(&app), (true, false));
        esc(&mut app);
        assert_eq!(shown(&app), (false, false));

        // A modal screen shuts both.
        open_both(&mut app);
        frame(&mut app, &[], &[]);
        app.world_mut()
            .write_message(crate::ported::runtime::OpenPorted("MailPanel"));
        frame(&mut app, &[], &[]);
        assert_eq!(shown(&app), (false, false));
    }

    #[test]
    fn the_demolish_question_leaves_build_mode_on() {
        let mut app = modal_app();
        app.init_resource::<MessageBoxState>();
        let mut client = app.world_mut().resource_mut::<NetClientState>();
        client.vehicles.clear();
        client.structures.insert(
            7,
            crate::world_physics::ReplicatedStructure {
                id: 7,
                owner_id: 1,
                kind: BuildPieceKind::Door,
                tier: 1,
                is_open: false,
                pos: Vec3::new(0.0, 200.5, -2.0),
                rot_steps: 0,
                hp: 100,
                max_hp: 100,
            },
        );
        frame(&mut app, &[], &[]);
        app.world_mut()
            .resource_mut::<SurvivalSessionState>()
            .build_mode = true;
        let asked = |app: &mut App| {
            app.world_mut()
                .resource_mut::<Messages<DemolishAsked>>()
                .drain()
                .count()
        };
        let building = |app: &App| app.world().resource::<SurvivalSessionState>().build_mode;
        // The demolish key is J. [cfg.PCKeyCodeCfg]
        frame(&mut app, &[KeyCode::KeyJ], &[]);
        assert_eq!(asked(&mut app), 1);
        frame(&mut app, &[], &[KeyCode::KeyJ]);

        let mut message_box = app.world_mut().resource_mut::<MessageBoxState>();
        message_box.show_yes_no("", "", format!("{DEMOLISH_TAG}7"));
        frame(&mut app, &[], &[]);
        assert!(building(&app));
        // The keys of build mode wait for the answer.
        frame(&mut app, &[KeyCode::KeyJ], &[]);
        assert_eq!(asked(&mut app), 0);
        frame(&mut app, &[], &[KeyCode::KeyJ]);
        app.world_mut().resource_mut::<MessageBoxState>().close();
        frame(&mut app, &[], &[]);
        assert!(building(&app));

        // Any other question ends it.
        let mut message_box = app.world_mut().resource_mut::<MessageBoxState>();
        message_box.show_yes_no("", "", "leave_battle");
        frame(&mut app, &[], &[]);
        assert!(!building(&app));
    }

    // Two loads of one GLB replace its scene, and Bevy then respawns what was spawned from it. A
    // monster's animation is bound once, so it stayed on a despawned skeleton.
    #[test]
    fn a_monster_scene_is_loaded_only_once_and_its_animation_stays_bound() {
        const KINDS: [EnemyKind; 5] = [
            EnemyKind::Infected,
            EnemyKind::ArmoredInfected,
            EnemyKind::PortBossMech,
            EnemyKind::BossHelicopter,
            EnemyKind::BossTank,
        ];
        let tables = crate::sim::tables::GameTables::shared();
        let mut client = NetClientState::default();
        for (id, kind) in (1..).zip(KINDS) {
            let monster = crate::sim::ids::monster_ref(kind);
            let enemy = crate::world_physics::ReplicatedEnemy::spawn(&tables, id, monster, Vec3::ZERO, 0.0);
            client.enemies.insert(id, enemy.unwrap());
        }
        let manifest: AssetManifest =
            serde_json::from_str(include_str!("../assets/manifest.json")).unwrap();
        let mut app = App::new();
        app.add_plugins(crate::test_app::headless_plugins());
        app.insert_resource(client)
            .insert_resource(manifest)
            .init_resource::<GameConfigs>()
            .init_resource::<crate::audio_mgr::AudioManager>()
            .init_resource::<crate::effect_mgr::EffectMgr>()
            .add_plugins(crate::res_mgr::ResMgrPlugin)
            .add_systems(Update, (sync_replicated_enemies_system, bind_and_drive_enemy_anims_system).chain());
        app.finish();
        app.cleanup();

        let mut events = bevy::ecs::message::MessageCursor::<AssetEvent<WorldAsset>>::default();
        let mut roots = app.world_mut().query::<(Entity, &SpawnedEnemyVisual)>();
        let mut replaced = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        // A second read would be over well within this time after the last scene is there.
        let mut settle = None;
        while settle.is_none_or(|until| std::time::Instant::now() < until) {
            assert!(std::time::Instant::now() < deadline, "the monsters never loaded");
            app.update();
            std::thread::yield_now();
            let world = app.world();
            replaced += events
                .read(world.resource::<Messages<AssetEvent<WorldAsset>>>())
                .filter(|event| matches!(event, AssetEvent::Modified { .. }))
                .count();
            let spawned = roots
                .iter(world)
                .filter(|(root, _)| {
                    under(world, *root).iter().any(|&e| {
                        world.get::<WorldAssetRoot>(e).is_some() && world.get::<Children>(e).is_some()
                    })
                })
                .count();
            if settle.is_none() && spawned == KINDS.len() {
                settle = Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
            }
        }
        assert_eq!(replaced, 0, "a monster scene was replaced after it loaded");

        let world = app.world_mut();
        let monsters: Vec<_> = roots.iter(world).map(|(root, meta)| (root, meta.kind)).collect();
        for (root, kind) in monsters {
            // The two vehicle bosses have no clips of their own.
            if matches!(kind, EnemyKind::BossHelicopter | EnemyKind::BossTank) {
                continue;
            }
            assert!(
                under(world, root).iter().any(|&e| {
                    world.get::<BoundAnimationSet>(e).is_some()
                        && world.get::<AnimationPlayer>(e).is_some_and(|p| p.playing_animations().next().is_some())
                }),
                "{kind:?} has no playing animation"
            );
        }
    }

    fn under(world: &World, root: Entity) -> Vec<Entity> {
        let mut found = vec![root];
        let mut next = 0;
        while let Some(&entity) = found.get(next) {
            found.extend(world.get::<Children>(entity).into_iter().flat_map(|c| c.iter()));
            next += 1;
        }
        found
    }

    #[test]
    fn only_submerged_or_coplanar_map_water_is_covered_by_the_ocean() {
        use bevy::camera::primitives::Aabb;
        let bounds = Aabb::from_min_max(Vec3::new(-10.0, 0.0, -8.0), Vec3::new(10.0, 0.0, 8.0));
        let level = Transform::from_xyz(30.0, 5.0, -40.0);
        assert!(covered_by_ocean(&bounds, &level.into(), 5.0));
        assert!(!covered_by_ocean(&bounds, &level.into(), 4.0));
        assert!(!covered_by_ocean(&bounds, &level.with_rotation(Quat::from_rotation_x(0.27)).into(), 5.0));
    }

    #[test]
    fn streamed_water_uses_the_atmos_handle_without_replacing_land_or_duplicating_the_sea() {
        use bevy::camera::primitives::Aabb;
        use bevy_atmos::water::WaterMaterial;
        let mut app = App::new();
        app.init_resource::<TerrainColliderGrid>().add_systems(Update, replace_streamed_water);
        let level = app.world().resource::<TerrainColliderGrid>().sea_level_y;
        let world = app.world_mut();
        world.spawn((OceanWaterSurface, MeshMaterial3d::<WaterMaterial>::default()));
        let chunk = world.spawn(crate::large_scene::StreamedChunkEntity { name: "chunk".into() }).id();
        let water = world.spawn((Name::new("Water (1)"), ChildOf(chunk))).id();
        let mut spawn = |parent, height, material: &str| world.spawn((ChildOf(parent),
            GlobalTransform::from_translation(Vec3::Y * height), Aabb::default(),
            bevy::gltf::GltfMaterialName(material.into()), MeshMaterial3d::<StandardMaterial>::default())).id();
        let lake = spawn(water, level + 3.0, "lake");
        let back = spawn(water, level + 3.0, "Water_Back");
        let sea = spawn(water, level, "sea");
        let land = spawn(chunk, level + 3.0, "sand");
        app.update();
        let world = app.world();
        assert!(world.get::<MeshMaterial3d<WaterMaterial>>(lake).is_some());
        assert!(world.get::<MeshMaterial3d<StandardMaterial>>(lake).is_none());
        for entity in [back, sea] { assert_eq!(world.get::<Visibility>(entity), Some(&Visibility::Hidden)); }
        assert!(world.get::<MeshMaterial3d<StandardMaterial>>(land).is_some());
        assert!(world.get::<MeshMaterial3d<WaterMaterial>>(land).is_none());
    }

    #[test]
    fn unarmed_sprint_advances_monotonically_across_render_rates_and_tick_wrap() {
        for hz in [30, 60, 144] {
            let mut blend = PoseBlend::default();
            let mut render = Vec3::ZERO;
            let mut position = Vec3::Y * 20.0;
            let mut velocity = Vec3::ZERO;
            let mut grounded = true;
            let mut tick = 0;
            let terrain = TerrainColliderGrid::default();
            let floor: Vec<_> = (0..8).map(|tile| crate::world_physics::ReplicatedStructure {
                id: tile + 1, owner_id: 1, kind: BuildPieceKind::Foundation, tier: 1, pos: Vec3::new(0.0, 18.0, tile as f32 * 4.0),
                rot_steps: 0, hp: 100, max_hp: 100, is_open: false,
            }).collect();
            for frame in 0..hz * 3 {
                let next = frame * 30 / hz;
                while tick < next {
                    tick += 1;
                    crate::world_physics::step_player_kinematics(&terrain, &floor, &[], &mut position, Vec2::Y, &mut velocity, &mut grounded, false, false, 8.4, 1.0 / 30.0);
                }
                let previous = render;
                render = blend.sample(u32::MAX.wrapping_sub(12).wrapping_add(tick), render, position, 1.0 / hz as f32);
                assert!(render.z >= previous.z && render.z <= position.z + 0.001);
            }
            assert!(position.z > 23.0 && position.z - render.z < 0.4);
        }
    }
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

    #[test]
    fn ingame_update_schedule_initializes_without_ambiguous_system_type_order() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            bevy::state::app::StatesPlugin,
            crate::states::AppStatePlugin,
        ));
        app.add_plugins(InGamePlugin);
        app.update();
    }
}
