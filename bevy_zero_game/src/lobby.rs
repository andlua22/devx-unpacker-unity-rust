//! Phase 2 `MainLobby` 3D showcase stage: desert/outpost diorama, customized character body +
//! modular head + right-hand weapon socket attachment, turntable drag-orbit, and looping lobby BGM.

use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::ecs::system::SystemParam;
use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};

use crate::actor_rig::{
    BoundAnimationSet, CharacterAnimDriver, CharacterBodyAnimation, CharacterBodyGltf,
    UsesBakedGltfAnim, apply_character_skin_and_hair_tints,
    bind_native_character_animations, bind_rigid_character_hair, find_clip_by_name_or_path,
    find_hand_socket_entity, pick_clip_for_state_for_sex, retarget_native_character_parts,
    spawn_modular_character_from_profile_with_preview, weapon_hand_socket_transform,
};
use crate::audio_mgr::AudioManager;
use crate::config::{AssetManifest, GameConfigs, GlbAssetEntry, PlayerProfileSave};
use crate::states::AppState;
use crate::store_mgr::{CharacterEquipPreview, StoreCategory, StoreMgr};

/// Root marker for non-rebuilt 3D lobby lighting, camera, pedestal, and BGM.
#[derive(Component)]
pub struct LobbyStageRoot;

/// Marker on backdrop entities excluded from the off-screen hero portrait `RenderTarget`.
#[derive(Component)]
struct LobbyBackdropLayer;

/// Marker on the turntable hero root holding body + modular head GLBs.
#[derive(Component)]
struct LobbyHeroRoot;

/// Visible hero kept in place while a replacement scene is instantiated.
#[derive(Component)]
struct LobbyHeroActive;

/// Replacement hero becomes visible after all selected modular scenes have spawned.
#[derive(Component)]
struct LobbyHeroPending;

/// Marker on the currently equipped weapon GLB mounted to the hero's hand socket.
#[derive(Component)]
struct LobbyAttachedWeapon;

/// Turntable root for 3D Vehicle / 3D Weapon / 3D Building / Facility models (`StorePanel.SetRoleTextureActive(false)`).
#[derive(Component)]
struct LobbyItemShowcaseRoot;

/// Child holding the loaded `WorldAssetRoot` inside [`LobbyItemShowcaseRoot`], auto-fitted via [`Aabb`].
#[derive(Component)]
struct LobbyItemShowcaseModel {
    fitted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LobbyStageTarget {
    #[default]
    Character,
    Model3d(String),
}

/// Off-screen studio render target image piped into `EstablishPanel`'s `m_hero_tex` (`RawImage`).
#[derive(Resource, Clone)]
pub struct LobbyHeroPortraitRt(pub Handle<Image>);

/// Shared state synchronizing lobby 3D stage rebuilds and interactive turntable controls.
#[derive(Resource)]
pub struct MainLobbyStageState {
    pub hero_dirty: bool,
    pub turntable_yaw: f32,
    pub auto_rotate: bool,
    pub socket_synced: bool,
    pub stage_target: LobbyStageTarget,
    pub spawned_model_glb: Option<String>,
    pub active_char_preview: CharacterEquipPreview,
    pub active_weapon_glb_override: Option<String>,
}

impl Default for MainLobbyStageState {
    fn default() -> Self {
        Self {
            hero_dirty: true,
            turntable_yaw: -0.16,
            auto_rotate: false,
            socket_synced: false,
            stage_target: LobbyStageTarget::Character,
            spawned_model_glb: None,
            active_char_preview: CharacterEquipPreview::default(),
            active_weapon_glb_override: None,
        }
    }
}

/// Registers the 3D Main Lobby pedestal stage and audio ambience under [`AppState::MainLobby`].
pub struct LobbyPlugin;

impl Plugin for LobbyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MainLobbyStageState>()
            .add_systems(OnEnter(AppState::MainLobby), enter_lobby_stage)
            .add_systems(
                Update,
                (
                    sync_lobby_stage_target,
                    rebuild_lobby_hero_if_dirty,
                    fit_lobby_item_showcase_model,
                    propagate_backdrop_render_layers,
                    bind_rigid_character_hair,
                    bind_native_character_animations,
                    retarget_native_character_parts,
                    activate_lobby_hero_when_ready,
                    sync_lobby_weapon_socket,
                    apply_character_skin_and_hair_tints,
                    update_lobby_turntable_and_bgm,
                    sync_lobby_native_animation,
                )
                    .chain()
                    .run_if(in_state(AppState::MainLobby)),
            );
    }
}

fn propagate_backdrop_render_layers(
    mut commands: Commands,
    backdrops: Query<Entity, With<LobbyBackdropLayer>>,
    children_q: Query<&Children>,
    layers_q: Query<&RenderLayers>,
    names_q: Query<&Name>,
) {
    let target = RenderLayers::layer(2);
    let mut stack: Vec<Entity> = backdrops.iter().collect();
    while let Some(e) = stack.pop() {
        if let Ok(name) = names_q.get(e)
            && name.as_str().starts_with("zhujiemianBG_01 (1)")
        {
            commands.entity(e).insert(Visibility::Hidden);
        }
        if layers_q.get(e).ok().is_none_or(|rl| rl != &target) {
            commands.entity(e).insert(target.clone());
        }
        if let Ok(ch) = children_q.get(e) {
            stack.extend(ch.iter());
        }
    }
}

#[derive(SystemParam)]
struct LobbyEnterCtx<'w> {
    asset_server: Res<'w, AssetServer>,
    stage_state: ResMut<'w, MainLobbyStageState>,
    images: ResMut<'w, Assets<Image>>,
    audio: ResMut<'w, AudioManager>,
}

fn enter_lobby_stage(mut commands: Commands, mut ctx: LobbyEnterCtx) {
    ctx.stage_state.hero_dirty = true;
    ctx.stage_state.socket_synced = false;

    // Keep the authored diorama alive when customization replaces only the modular hero.
    commands.spawn((
        LobbyStageRoot,
        LobbyBackdropLayer,
        DespawnOnExit(AppState::MainLobby),
        Name::new("LobbyScene_zhujiemian_01"),
        WorldAssetRoot(ctx.asset_server.load("scenes/zhujiemian_01.glb#Scene0")),
        RenderLayers::layer(2),
        Transform::from_xyz(3.128, 26.95, -2.7871)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::PI)),
    ));

    commands.spawn((
        LobbyStageRoot,
        DespawnOnExit(AppState::MainLobby),
        IsDefaultUiCamera,
        Camera3d::default(),
        RenderLayers::from_layers(&[0, 2]),
        Tonemapping::TonyMcMapface,
        Transform::from_xyz(-0.033, 1.456, 3.595).looking_at(Vec3::new(0.0, 0.96, 0.0), Vec3::Y),
    ));

    // Dedicated offscreen studio camera feeding `EstablishPanel`'s `m_hero_tex` (1080x1080) slot.
    let rt_size = Extent3d {
        width: 1024,
        height: 1024,
        depth_or_array_layers: 1,
    };
    let mut rt_img = Image::new_fill(
        rt_size,
        TextureDimension::D2,
        &[0; 4],
        TextureFormat::Bgra8UnormSrgb,
        RenderAssetUsages::default(),
    );
    rt_img.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    let rt_handle = ctx.images.add(rt_img);
    commands.insert_resource(LobbyHeroPortraitRt(rt_handle.clone()));
    commands.spawn((
        LobbyStageRoot,
        DespawnOnExit(AppState::MainLobby),
        Camera3d::default(),
        Camera {
            order: -1,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        Projection::Perspective(PerspectiveProjection {
            fov: 0.62,
            near: 0.1,
            far: 8.0,
            ..default()
        }),
        RenderTarget::Image(rt_handle.into()),
        Tonemapping::TonyMcMapface,
        Transform::from_xyz(0.0, 1.05, 3.35).looking_at(Vec3::new(0.0, 0.92, 0.0), Vec3::Y),
    ));

    commands.spawn((
        LobbyStageRoot,
        DespawnOnExit(AppState::MainLobby),
        RenderLayers::from_layers(&[0, 2]),
        DirectionalLight {
            illuminance: 16_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(8.0, 14.0, 9.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.spawn((
        LobbyStageRoot,
        DespawnOnExit(AppState::MainLobby),
        RenderLayers::from_layers(&[0, 2]),
        PointLight {
            color: Color::srgb(0.42, 0.72, 1.0),
            intensity: 190_000.0,
            range: 22.0,
            ..default()
        },
        Transform::from_xyz(-3.2, 2.8, -2.5),
    ));

    // Warm studio front fill light so the character, armor, weapons, and vehicles are evenly lit.
    commands.spawn((
        LobbyStageRoot,
        DespawnOnExit(AppState::MainLobby),
        RenderLayers::from_layers(&[0, 2]),
        PointLight {
            color: Color::srgb(1.0, 0.96, 0.90),
            intensity: 85_000.0,
            range: 16.0,
            ..default()
        },
        Transform::from_xyz(1.4, 1.65, 2.8),
    ));

    ctx.audio.play_music_bg("bgm_wenmingchongqi", 0.55);
}

#[allow(clippy::too_many_arguments)]
fn sync_lobby_stage_target(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    ui_state_opt: Option<Res<crate::ui::main_lobby::MainLobbyUiState>>,
    store_mgr_opt: Option<Res<StoreMgr>>,
    mut stage_state: ResMut<MainLobbyStageState>,
    showcase_q: Query<Entity, With<LobbyItemShowcaseRoot>>,
    mut hero_vis_q: Query<&mut Visibility, (With<LobbyHeroActive>, Without<LobbyItemShowcaseRoot>)>,
) {
    let fallback_mgr = StoreMgr::default();
    let sm = store_mgr_opt.as_deref().unwrap_or(&fallback_mgr);
    let mut desired_target = LobbyStageTarget::Character;
    let mut desired_preview = sm.resolved_character_equip_preview(&configs, &profile, None);
    let mut desired_weapon_glb: Option<String> = None;

    if let Some(ref ui_state) = ui_state_opt {
        match ui_state.active_tab {
            crate::ui::main_lobby::LobbyTab::Establish => {
                // In EstablishPanel character creation/remodel, show base preset body/head/hair.
                desired_preview = CharacterEquipPreview::default();
            }
            crate::ui::main_lobby::LobbyTab::Native(panel) => {
                if panel.name() == "StorePanel" {
                    let cat = StoreCategory::from_page(ui_state.native_panel_page);
                    let items =
                        sm.store_items_for_category_filtered(cat, sm.store_sub_tab, &configs, &profile);
                    let sel = ui_state
                        .store_selected_instance
                        .and_then(|id| items.iter().find(|it| it.instance_id == id))
                        .or_else(|| items.first());
                    desired_preview = sm.resolved_character_equip_preview(&configs, &profile, sel);
                    if let Some(item) = sel
                        && let Some(ref glb) = item.model_glb
                    {
                        let show_on_hero_hand =
                            matches!(cat, StoreCategory::Guns | StoreCategory::Melee)
                                && sm.show_gun_in_hand;
                        if show_on_hero_hand {
                            desired_weapon_glb = Some(glb.clone());
                        } else {
                            desired_target = LobbyStageTarget::Model3d(glb.clone());
                        }
                    }
                } else if panel.name() == "ShopOutBattlePanel" {
                    let offers = sm.shop_offers(&configs, &profile);
                    let sel_idx = (ui_state.native_secondary_idx.max(0) as usize)
                        .min(offers.len().saturating_sub(1));
                    if let Some(offer) = offers.get(sel_idx) {
                        if let Some(ref glb) = offer.model_glb {
                            desired_target = LobbyStageTarget::Model3d(glb.clone());
                        } else if let Some(ref cp) = offer.char_preview {
                            desired_preview.merge_from(cp);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let mesh_parts_changed = stage_state.active_char_preview.body_is_suit
        != desired_preview.body_is_suit
        || stage_state.active_char_preview.head_hat_variant != desired_preview.head_hat_variant
        || stage_state.active_char_preview.trousers_variant != desired_preview.trousers_variant
        || stage_state.active_char_preview.shoes_variant != desired_preview.shoes_variant
        || stage_state.active_char_preview.gloves_variant != desired_preview.gloves_variant;
    if stage_state.active_char_preview != desired_preview {
        stage_state.active_char_preview = desired_preview;
        if mesh_parts_changed {
            stage_state.hero_dirty = true;
        }
    }
    if stage_state.active_weapon_glb_override != desired_weapon_glb {
        stage_state.active_weapon_glb_override = desired_weapon_glb;
        stage_state.socket_synced = false;
    }

    match &desired_target {
        LobbyStageTarget::Character => {
            if stage_state.stage_target != LobbyStageTarget::Character {
                stage_state.stage_target = LobbyStageTarget::Character;
                stage_state.spawned_model_glb = None;
                stage_state.auto_rotate = false;
                stage_state.turntable_yaw = -0.16;
                for e in &showcase_q {
                    commands.entity(e).try_despawn();
                }
            }
            for mut vis in &mut hero_vis_q {
                *vis = Visibility::Visible;
            }
        }
        LobbyStageTarget::Model3d(glb_path) => {
            if !crate::config::resolve_assets_root().join(glb_path).exists() {
                for mut vis in &mut hero_vis_q {
                    *vis = Visibility::Visible;
                }
                return;
            }
            for mut vis in &mut hero_vis_q {
                *vis = Visibility::Hidden;
            }
            if stage_state.spawned_model_glb.as_deref() != Some(glb_path.as_str()) {
                stage_state.stage_target = desired_target.clone();
                stage_state.spawned_model_glb = Some(glb_path.clone());
                stage_state.turntable_yaw = 0.55;
                stage_state.auto_rotate = true;
                for e in &showcase_q {
                    commands.entity(e).try_despawn();
                }
                let scene_handle: Handle<WorldAsset> =
                    asset_server.load(format!("{glb_path}#Scene0"));
                commands
                    .spawn((
                        LobbyStageRoot,
                        LobbyItemShowcaseRoot,
                        DespawnOnExit(AppState::MainLobby),
                        Name::new("LobbyItemShowcaseTurntable"),
                        Visibility::Visible,
                        Transform::from_xyz(0.0, 0.0, 0.0)
                            .with_rotation(Quat::from_rotation_y(stage_state.turntable_yaw)),
                    ))
                    .with_children(|parent| {
                        let scene_rot = if glb_path.contains("project_tanke_01") {
                            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
                        } else {
                            crate::actor_rig::weapon_showcase_rotation(glb_path)
                        };
                        parent
                            .spawn((
                                LobbyItemShowcaseModel { fitted: false },
                                Visibility::Hidden,
                                Transform::IDENTITY,
                            ))
                            .with_children(|model_root| {
                                model_root.spawn((
                                    WorldAssetRoot(scene_handle),
                                    Transform::from_rotation(scene_rot),
                                ));
                            });
                    });
            }
        }
    }
}

#[allow(clippy::type_complexity)]
fn fit_lobby_item_showcase_model(
    mut commands: Commands,
    roots_q: Query<(&GlobalTransform, &Children), With<LobbyItemShowcaseRoot>>,
    mut models_q: Query<
        (
            Entity,
            &mut LobbyItemShowcaseModel,
            &mut Transform,
            &mut Visibility,
            Option<&Children>,
        ),
        Without<LobbyItemShowcaseRoot>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    aabbs_q: Query<(&Aabb, &GlobalTransform)>,
) {
    for (root_gtf, root_children) in &roots_q {
        let root_inv = root_gtf.affine().inverse();
        for child in root_children.iter() {
            let Ok((_, mut model_state, mut tf, mut vis, Some(scene_children))) =
                models_q.get_mut(child)
            else {
                continue;
            };
            if model_state.fitted || scene_children.is_empty() {
                continue;
            }
            let mut min_pt = Vec3::splat(f32::INFINITY);
            let mut max_pt = Vec3::splat(f32::NEG_INFINITY);
            let mut mesh_count = 0usize;
            let mut stack: Vec<Entity> = scene_children.iter().collect();
            while let Some(e) = stack.pop() {
                if let Ok(nm) = names_q.get(e) {
                    let low = nm.as_str().to_ascii_lowercase();
                    if low.contains("_lod1")
                        || low.contains("_lod2")
                        || low.contains("_lod3")
                        || low.ends_with("_box")
                        || low.contains("collid")
                        || low == "ship_low"
                        || low == "wharf_effect"
                    {
                        commands.entity(e).insert(Visibility::Hidden);
                        continue;
                    }
                }
                if let Ok((aabb, gtf)) = aabbs_q.get(e) {
                    let rel = root_inv * gtf.affine();
                    let c = Vec3::from(aabb.center);
                    let h = Vec3::from(aabb.half_extents);
                    if h.max_element() > 1e-4 && h.max_element() < 500.0 {
                        for sx in [-1.0_f32, 1.0] {
                            for sy in [-1.0_f32, 1.0] {
                                for sz in [-1.0_f32, 1.0] {
                                    let corner = c + Vec3::new(h.x * sx, h.y * sy, h.z * sz);
                                    let p = rel.transform_point3(corner);
                                    min_pt = min_pt.min(p);
                                    max_pt = max_pt.max(p);
                                }
                            }
                        }
                        mesh_count += 1;
                    }
                }
                if let Ok(ch) = children_q.get(e) {
                    stack.extend(ch.iter());
                }
            }
            if mesh_count == 0 {
                continue;
            }
            let extent = max_pt - min_pt;
            let max_dim = extent.x.max(extent.y).max(extent.z).max(0.05);
            let target_span = 1.48;
            let scale = (target_span / max_dim).clamp(0.08, 4.5);
            let local_center = (min_pt + max_pt) * 0.5;
            let target_center = Vec3::new(0.0, 0.94, 0.0);
            *tf = Transform {
                translation: target_center - local_center * scale,
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(scale),
            };
            *vis = Visibility::Visible;
            model_state.fitted = true;
        }
    }
}

#[derive(SystemParam)]
struct LobbyRebuildCtx<'w> {
    manifest: Res<'w, AssetManifest>,
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, PlayerProfileSave>,
    asset_server: Res<'w, AssetServer>,
    stage_state: ResMut<'w, MainLobbyStageState>,
}

fn rebuild_lobby_hero_if_dirty(
    mut commands: Commands,
    mut ctx: LobbyRebuildCtx,
    pending_hero_q: Query<Entity, With<LobbyHeroPending>>,
) {
    if !ctx.stage_state.hero_dirty {
        return;
    }
    ctx.stage_state.hero_dirty = false;
    ctx.stage_state.socket_synced = false;

    for e in &pending_hero_q {
        commands.entity(e).try_despawn();
    }

    // Keep the current hero visible until all new modular GLB scenes have spawned.
    commands
        .spawn((
            LobbyStageRoot,
            LobbyHeroRoot,
            LobbyHeroPending,
            CharacterAnimDriver {
            sex_male: ctx.profile.sex_male,
            ..default()
        },
            UsesBakedGltfAnim,
            DespawnOnExit(AppState::MainLobby),
            Name::new("LobbyHeroTurntable"),
            Visibility::Hidden,
            Transform::from_xyz(0.0, 0.0, 0.0)
                .with_rotation(Quat::from_rotation_y(ctx.stage_state.turntable_yaw)),
        ))
        .with_children(|parent| {
            spawn_modular_character_from_profile_with_preview(
                parent,
                &ctx.asset_server,
                &ctx.manifest,
                &ctx.configs,
                &ctx.profile,
                &ctx.stage_state.active_char_preview,
            );
        });
}

fn activate_lobby_hero_when_ready(
    mut commands: Commands,
    mut stage_state: ResMut<MainLobbyStageState>,
    pending: Query<(Entity, &Children), With<LobbyHeroPending>>,
    active: Query<Entity, With<LobbyHeroActive>>,
    parts: Query<Option<&Children>, With<WorldAssetRoot>>,
) {
    for (hero, selected_parts) in &pending {
        // A loaded WorldAssetRoot gets descendants when its scene is instantiated. Waiting
        // for every selected part prevents a transient body without a head or hair.
        if selected_parts.is_empty()
            || !selected_parts.iter().all(|part| {
                parts
                    .get(part)
                    .ok()
                    .flatten()
                    .is_some_and(|scene| !scene.is_empty())
            })
        {
            continue;
        }
        for old in &active {
            commands.entity(old).try_despawn();
        }
        let vis = if stage_state.stage_target == LobbyStageTarget::Character {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        commands
            .entity(hero)
            .try_remove::<LobbyHeroPending>()
            .try_insert((LobbyHeroActive, vis));
        stage_state.socket_synced = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_lobby_native_animation(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    mut role_mgr_opt: Option<ResMut<crate::role_mgr::RoleMgr>>,
    mut lobby_dance_cursor: Local<usize>,
    heroes: Query<&CharacterAnimDriver, With<LobbyHeroRoot>>,
    bodies: Query<(&ChildOf, &CharacterBodyAnimation)>,
    mut players: Query<(
        &mut AnimationPlayer,
        &mut AnimationTransitions,
        &BoundAnimationSet,
    )>,
) {
    if keys.just_pressed(KeyCode::KeyY)
        && !configs.action_cfgs.is_empty()
        && let Some(ref mut rm) = role_mgr_opt
    {
        let idx = *lobby_dance_cursor % configs.action_cfgs.len();
        *lobby_dance_cursor = lobby_dance_cursor.wrapping_add(1);
        rm.active_emote_id = Some(configs.action_cfgs[idx].id);
    }

    let elapsed = time.elapsed_secs();
    let play_showcase_free = (elapsed % 14.0) > 10.2;

    for (parent, binding) in &bodies {
        let Ok(driver) = heroes.get(parent.parent()) else {
            continue;
        };
        let Ok((mut player, mut transitions, set)) = players.get_mut(binding.player) else {
            continue;
        };
        let emote_clip = role_mgr_opt
            .as_deref()
            .and_then(|rm| rm.active_emote_id)
            .and_then(|act_id| {
                configs
                    .action_cfgs
                    .iter()
                    .find(|a| a.id == act_id)
                    .and_then(|act| find_clip_by_name_or_path(&act.path, &set.nodes))
                    .map(|(_, c)| c)
            });
        let weapon_aim_clip = if driver.has_weapon {
            lobby_owned_item_id(&profile)
                .and_then(|id| configs.guns.iter().find(|gun| gun.id == id))
                .map(|gun| gun.main_panel_aim.as_str())
                .filter(|aim| !aim.is_empty())
                .and_then(|aim| find_clip_by_name_or_path(aim, &set.nodes))
                .map(|(_, c)| c)
        } else {
            None
        };
        let sex_showcase_clip = {
            let preset_idx = usize::try_from(profile.role_preset_id.max(0)).unwrap_or(0);
            let candidate = if driver.sex_male {
                if play_showcase_free {
                    if preset_idx.is_multiple_of(2) {
                        "nan1_free01"
                    } else {
                        "nan2_free01"
                    }
                } else if preset_idx.is_multiple_of(2) {
                    "nan1_idle01"
                } else {
                    "nan2_idle01"
                }
            } else if play_showcase_free {
                match preset_idx % 4 {
                    0 => "nvjing_free01",
                    1 => "minjienv_free01",
                    2 => "nvxuesheng_free01",
                    _ => "nvpu_free01",
                }
            } else {
                match preset_idx % 4 {
                    0 => "nvjing_idle01",
                    1 => "minjienv_idle01",
                    2 => "nvxuesheng_idle01",
                    _ => "kongshou_zhan_idle01",
                }
            };
            find_clip_by_name_or_path(candidate, &set.nodes).map(|(_, c)| c)
        };
        let clip = emote_clip
            .or(weapon_aim_clip)
            .or(sex_showcase_clip)
            .or_else(|| {
                pick_clip_for_state_for_sex(driver.state, driver.sex_male, &set.nodes)
                    .map(|(_, clip)| clip)
            });
        let Some(clip) = clip else {
            continue;
        };
        if transitions.get_main_animation() != Some(clip) || !player.is_playing_animation(clip) {
            transitions
                .play(&mut player, clip, std::time::Duration::from_millis(180))
                .repeat();
        }
    }
}

#[derive(SystemParam)]
struct LobbySocketCtx<'w> {
    manifest: Res<'w, AssetManifest>,
    profile: Res<'w, PlayerProfileSave>,
    configs: Res<'w, GameConfigs>,
    asset_server: Res<'w, AssetServer>,
    stage_state: ResMut<'w, MainLobbyStageState>,
}

#[allow(clippy::too_many_arguments)]
fn sync_lobby_weapon_socket(
    mut commands: Commands,
    mut ctx: LobbySocketCtx,
    old_weapons: Query<Entity, With<LobbyAttachedWeapon>>,
    pending: Query<Entity, With<LobbyHeroPending>>,
    hero_q: Query<(Entity, Option<&Children>), With<LobbyHeroActive>>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    bodies: Query<(), With<CharacterBodyGltf>>,
) {
    if ctx.profile.is_changed() {
        ctx.stage_state.socket_synced = false;
    }
    if ctx.stage_state.socket_synced || !pending.is_empty() {
        return;
    }
    let Ok((_, root_children)) = hero_q.single() else {
        return;
    };
    let Some(children) = root_children else {
        return;
    };
    if children.is_empty() {
        return;
    }
    // Wait until the body skeleton nodes are instantiated before searching for Bip001 R Hand.
    let Some(body) = children.iter().find(|&entity| bodies.contains(entity)) else {
        return;
    };
    let Some(socket) = find_hand_socket_entity(body, &children_q, &names_q) else {
        return;
    };
    ctx.stage_state.socket_synced = true;

    for e in &old_weapons {
        commands.entity(e).try_despawn();
    }

    let resolved_weapon: Option<(&str, &str)> = if let Some(ref glb_override) =
        ctx.stage_state.active_weapon_glb_override
    {
        let stem = glb_override
            .rsplit('/')
            .next()
            .unwrap_or(glb_override.as_str())
            .trim_end_matches(".glb");
        Some((stem, glb_override.as_str()))
    } else {
        lobby_owned_weapon(&ctx.manifest, &ctx.configs, &ctx.profile)
            .map(|p| (p.name.as_str(), p.asset_path.as_str()))
    };

    if let Some((w_name, w_path)) = resolved_weapon
        && crate::config::resolve_assets_root().join(w_path).exists()
    {
        let h: Handle<WorldAsset> = ctx.asset_server.load(format!("{w_path}#Scene0"));
        commands.spawn((
            LobbyStageRoot,
            LobbyAttachedWeapon,
            DespawnOnExit(AppState::MainLobby),
            Name::new(format!("LobbyWeapon_{w_name}")),
            WorldAssetRoot(h),
            RenderLayers::from_layers(&[0, 2]),
            ChildOf(socket),
            weapon_hand_socket_transform(w_name),
        ));
    }
}

fn lobby_owned_item_id(profile: &PlayerProfileSave) -> Option<i32> {
    let instance = profile.lobby_equipped_instance_id?;
    profile
        .lobby_store_items
        .iter()
        .find(|item| item.instance_id == instance && item.count > 0)
        .map(|item| item.item_id)
}

fn lobby_owned_weapon<'a>(
    manifest: &'a AssetManifest,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
) -> Option<&'a GlbAssetEntry> {
    let item_id = lobby_owned_item_id(profile)?;
    let item = configs.item_cfgs.iter().find(|item| item.id == item_id)?;
    let stem = item
        .model_path
        .rsplit('/')
        .next()?
        .trim_end_matches(".ab")
        .trim_end_matches(".glb");
    manifest
        .props
        .iter()
        .find(|prop| prop.name.eq_ignore_ascii_case(stem))
}

#[allow(clippy::too_many_arguments)]
fn update_lobby_turntable_and_bgm(
    time: Res<Time>,
    mouse_btn: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    windows: Query<&Window>,
    profile: Res<PlayerProfileSave>,
    lobby_ui: Option<Res<crate::ui::main_lobby::MainLobbyUiState>>,
    mut stage_state: ResMut<MainLobbyStageState>,
    mut hero_q: Query<(&mut Transform, &mut CharacterAnimDriver), With<LobbyHeroRoot>>,
    mut showcase_q: Query<&mut Transform, (With<LobbyItemShowcaseRoot>, Without<LobbyHeroRoot>)>,
) {
    let in_establish = lobby_ui
        .as_deref()
        .is_some_and(|u| u.active_tab == crate::ui::main_lobby::LobbyTab::Establish);
    let left_in_hero_viewport = mouse_btn.pressed(MouseButton::Left)
        && windows
            .iter()
            .next()
            .and_then(|w| {
                let pos = w.cursor_position()?;
                let nx = pos.x / w.width().max(1.0);
                let ny = pos.y / w.height().max(1.0);
                Some((0.28..=0.78).contains(&nx) && (0.08..=0.88).contains(&ny))
            })
            .unwrap_or(false);

    if mouse_btn.pressed(MouseButton::Right)
        || mouse_btn.pressed(MouseButton::Middle)
        || left_in_hero_viewport
    {
        stage_state.turntable_yaw += motion.delta.x * 0.012;
        stage_state.auto_rotate = false;
    } else if stage_state.auto_rotate {
        stage_state.turntable_yaw += time.delta_secs() * 0.45;
    }

    for (mut tf, mut driver) in &mut hero_q {
        tf.rotation = Quat::from_rotation_y(stage_state.turntable_yaw);
        driver.has_weapon = !in_establish
            && (stage_state.active_weapon_glb_override.is_some()
                || lobby_owned_item_id(&profile).is_some());
        driver.sex_male = profile.sex_male;
    }
    for mut tf in &mut showcase_q {
        tf.rotation = Quat::from_rotation_y(stage_state.turntable_yaw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::animation::{AnimatedBy, AnimationTargetId};
    use crate::actor_rig::RigidCharacterHair;
    use std::collections::HashMap;

    #[test]
    fn late_loaded_modular_bones_share_body_targets_and_rigid_hair_stays_bound() {
        let mut app = App::new();
        app.add_systems(Update, retarget_native_character_parts);
        let actor = app.world_mut().spawn_empty().id();
        let player = app.world_mut().spawn(AnimationPlayer::default()).id();
        let target = AnimationTargetId::from_name(&Name::new("native-body-head"));
        app.world_mut().spawn((
            CharacterBodyAnimation {
                player,
                targets: HashMap::from([("Bip001 Head".into(), target)]),
                bones: HashMap::new(),
            },
            ChildOf(actor),
        ));
        let skinned_part = app.world_mut().spawn(ChildOf(actor)).id();
        let rigid_part = app
            .world_mut()
            .spawn((RigidCharacterHair, ChildOf(actor)))
            .id();
        let rigid_head = app
            .world_mut()
            .spawn((Name::new("Bip001 Head"), ChildOf(rigid_part)))
            .id();
        app.update();
        let late_head = app
            .world_mut()
            .spawn((Name::new("Bip001 Head"), ChildOf(skinned_part)))
            .id();
        app.update();
        assert_eq!(
            *app.world().get::<AnimationTargetId>(late_head).unwrap(),
            target
        );
        assert_eq!(app.world().get::<AnimatedBy>(late_head).unwrap().0, player);
        assert!(app.world().get::<AnimatedBy>(rigid_head).is_none());
    }

    #[test]
    fn customization_rebuild_preserves_the_loaded_backdrop_entity() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_resource::<AssetManifest>()
            .init_resource::<GameConfigs>()
            .init_resource::<PlayerProfileSave>()
            .init_resource::<MainLobbyStageState>()
            .add_systems(Update, rebuild_lobby_hero_if_dirty);
        let backdrop = app
            .world_mut()
            .spawn((
                LobbyStageRoot,
                LobbyBackdropLayer,
                Transform::from_xyz(3.128, 26.95, -2.7871),
            ))
            .id();
        let old_hero = app
            .world_mut()
            .spawn((LobbyHeroRoot, LobbyHeroActive, Visibility::Visible))
            .id();
        app.update();
        assert!(app.world().get_entity(old_hero).is_ok());
        assert!(app.world().get::<LobbyBackdropLayer>(backdrop).is_some());
        let first_pending = app
            .world_mut()
            .query_filtered::<Entity, With<LobbyHeroPending>>()
            .single(app.world())
            .unwrap();
        app.world_mut()
            .resource_mut::<MainLobbyStageState>()
            .hero_dirty = true;
        app.update();
        assert!(app.world().get_entity(old_hero).is_ok());
        assert!(app.world().get_entity(first_pending).is_err());
        assert!(app.world().get::<LobbyBackdropLayer>(backdrop).is_some());
        assert_eq!(
            app.world_mut()
                .query_filtered::<Entity, With<LobbyHeroPending>>()
                .iter(app.world())
                .count(),
            1
        );
    }

    #[test]
    fn replacement_hero_becomes_visible_only_after_selected_scenes_spawn() {
        let mut app = App::new();
        app.init_resource::<MainLobbyStageState>()
            .add_systems(Update, activate_lobby_hero_when_ready);
        let old = app
            .world_mut()
            .spawn((LobbyHeroActive, Visibility::Visible))
            .id();
        let pending = app
            .world_mut()
            .spawn((LobbyHeroPending, Visibility::Hidden))
            .id();
        let body = app
            .world_mut()
            .spawn((WorldAssetRoot(Handle::default()), ChildOf(pending)))
            .id();
        app.update();
        assert!(app.world().get_entity(old).is_ok());
        assert_eq!(app.world().get::<Visibility>(pending), Some(&Visibility::Hidden));

        app.world_mut().spawn(ChildOf(body));
        app.update();
        assert!(app.world().get_entity(old).is_err());
        assert!(app.world().get::<LobbyHeroActive>(pending).is_some());
        assert_eq!(app.world().get::<Visibility>(pending), Some(&Visibility::Visible));
    }
}
