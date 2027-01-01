//! Shared 3D character rig selection, glTF animation binding, and right-hand weapon socket
//! helpers shared across [`crate::lobby`], [`crate::ingame`], and [`crate::sandbox`].

use std::collections::HashMap;
use std::time::Duration;

use bevy::animation::{AnimatedBy, AnimationTargetId};

use bevy::gltf::Gltf;
use bevy::prelude::*;

use crate::config::{AssetManifest, EquipCfgEntry, GameConfigs, GlbAssetEntry, PlayerProfileSave};

/// Path to the shared 1,142-clip male & female `Bip001` animation library exported from `lite4.0.apk`.
pub const ROLE_ANIMATION_BANK_PATH: &str = "models/role_animations.glb";

/// Emotes of the newer cfg.ActionCfg that the bank has no clip for: their clips are in a
/// newer animation bundle than the APK's.
pub const EMOTES_WITHOUT_CLIP: [i32; 5] = [120060, 120063, 120065, 120066, 120069];
/// Canonical root node name baked into [`ROLE_ANIMATION_BANK_PATH`] for `AnimationTargetId` matching.
pub const ROLE_ANIMATION_ROOT_NAME: &str = "RoleAnimRoot";

/// Shared resource caching the 1,142-clip `AnimationGraph` across all male and female characters.
#[derive(Resource, Default)]
pub struct RoleAnimationBank {
    pub gltf: Option<Handle<Gltf>>,
    pub shared_graph: Option<AnimationGraphHandle>,
    pub shared_nodes: Vec<(String, AnimationNodeIndex)>,
}

/// High-level locomotion/posture/combat state driving character clip selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimState {
    Idle,
    Walk,
    Run,
    Jump,
    JumpStart,
    JumpLand,
    Attack,
    Swim,
    SwimIdle,
    UnderwaterSwim,
    CrouchIdle,
    CrouchMove,
    CrouchSprint,
    ProneIdle,
    ProneMove,
    Aim,
    Reload,
    MeleeAttack,
    Consumable,
    InspectWeapon,
    EquipWeapon,
    DriveVehicle,
    Parachute,
    Glider,
    Downed,
    Emote,
    Dead,
}

impl AnimState {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Walk => "Walk",
            Self::Run => "Run",
            Self::Jump => "Jump",
            Self::JumpStart => "JumpStart",
            Self::JumpLand => "JumpLand",
            Self::Attack => "Attack",
            Self::Swim => "Swim",
            Self::SwimIdle => "SwimIdle",
            Self::UnderwaterSwim => "UnderwaterSwim",
            Self::CrouchIdle => "CrouchIdle",
            Self::CrouchMove => "CrouchMove",
            Self::CrouchSprint => "CrouchSprint",
            Self::ProneIdle => "ProneIdle",
            Self::ProneMove => "ProneMove",
            Self::Aim => "Aim",
            Self::Reload => "Reload",
            Self::MeleeAttack => "MeleeAttack",
            Self::Consumable => "Consumable",
            Self::InspectWeapon => "InspectWeapon",
            Self::EquipWeapon => "EquipWeapon",
            Self::DriveVehicle => "DriveVehicle",
            Self::Parachute => "Parachute",
            Self::Glider => "Glider",
            Self::Downed => "Downed",
            Self::Emote => "Emote",
            Self::Dead => "Dead",
        }
    }
}

/// Identifies whether an attached [`BoundAnimationSet`] drives the player rig or an ambient prop/NPC.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum BoundActorRole {
    Player,
    Other,
}

/// Built `AnimationGraph` clip index list attached to an entity once its glTF scene finishes spawning.
#[derive(Component)]
pub struct BoundAnimationSet {
    #[allow(dead_code)]
    pub role: BoundActorRole,
    #[allow(dead_code)]
    pub sex_male: bool,
    pub nodes: Vec<(String, AnimationNodeIndex)>,
    pub last_played: Option<AnimationNodeIndex>,
    /// The driver's `restart` as last played.
    pub restart: u32,
}

/// Maps Unity `AnimatorController` state paths (including `cfg.ActionCfg.json` aliases) to clip names.
pub fn resolve_animator_clip_alias(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed {
        "MainPanel.gexing_cike" | "gexing_cike" => "cike_free01",
        "MainPanel.gexing_nvxuesheng" | "gexing_nvxuesheng" => "nvxuesheng_free01",
        "MainPanel.jiang_free01" => "man_jiang_01@jiang_free01",
        "MainPanel.qi_free01" => "woman_qi_01@qi_free01",
        "MainPanel.shenglinvshen_free01" => "woman_shenglinvshen_02@shenglinvshen_free01",
        "MainPanel.tianewuzhe_free01" => "tianewuzhe_idle01",
        "MainPanel.gexingdongzuo_dance62" | "gexingdongzuo_dance62" => {
            "MainPanel.gexingdongzuo_dance60"
        }
        _ => trimmed,
    }
}

/// Finds a clip in `nodes` matching a Unity `AnimatorController` state/clip path (`MainPanel.foo`, `woman@bar`, etc.).
pub fn find_clip_by_name_or_path(
    raw_query: &str,
    nodes: &[(String, AnimationNodeIndex)],
) -> Option<(usize, AnimationNodeIndex)> {
    if raw_query.is_empty() || nodes.is_empty() {
        return None;
    }
    let resolved = resolve_animator_clip_alias(raw_query);
    if let Some((idx, (_, node))) = nodes
        .iter()
        .enumerate()
        .find(|(_, (n, _))| n.eq_ignore_ascii_case(resolved))
    {
        return Some((idx, *node));
    }
    let pref_low = resolved.to_ascii_lowercase();
    let exact_tail = pref_low.rsplit('.').next().unwrap_or(pref_low.as_str());
    if let Some((idx, (_, node))) = nodes
        .iter()
        .enumerate()
        .find(|(_, (n, _))| {
            n.eq_ignore_ascii_case(exact_tail)
                || n.rsplit('@')
                    .next()
                    .is_some_and(|after_at| after_at.eq_ignore_ascii_case(exact_tail))
                || n.rsplit('.')
                    .next()
                    .is_some_and(|after_dot| after_dot.eq_ignore_ascii_case(exact_tail))
        })
    {
        return Some((idx, *node));
    }
    nodes
        .iter()
        .enumerate()
        .find(|(_, (n, _))| n.to_ascii_lowercase().contains(exact_tail))
        .map(|(idx, (_, node))| (idx, *node))
}

/// Matches a driver (`preferred_clip` override first, then `state` + `sex_male`) to the best clip in `nodes`.
pub fn pick_clip_for_driver(
    driver: &CharacterAnimDriver,
    nodes: &[(String, AnimationNodeIndex)],
) -> Option<(usize, AnimationNodeIndex)> {
    if nodes.is_empty() {
        return None;
    }
    if let Some(pref) = driver.preferred_clip.as_deref()
        && let Some(hit) = find_clip_by_name_or_path(pref, nodes)
    {
        return Some(hit);
    }
    pick_clip_for_state_for_sex(driver.state, driver.sex_male, nodes)
}

/// Matches an animation state to the best clip in `nodes`, defaulting to male-compatible search order.
pub fn pick_clip_for_state(
    anim_state: AnimState,
    nodes: &[(String, AnimationNodeIndex)],
) -> Option<(usize, AnimationNodeIndex)> {
    pick_clip_for_state_for_sex(anim_state, true, nodes)
}

/// Matches an animation state and character gender (`sex_male`) to the best clip in `nodes`.
pub fn pick_clip_for_state_for_sex(
    anim_state: AnimState,
    sex_male: bool,
    nodes: &[(String, AnimationNodeIndex)],
) -> Option<(usize, AnimationNodeIndex)> {
    if nodes.is_empty() {
        return None;
    }
    let patterns: &[&str] = match anim_state {
        AnimState::UnderwaterSwim => &[
            "tongyong@kongshou_shuixia_swim_front01",
            "shuixia_swim",
            "shuixia",
            "swim_rush",
            "swim",
        ],
        AnimState::Swim => &["kongshou_swim_rush", "swim_rush", "shuixia", "swim"],
        AnimState::SwimIdle => &["kongshou_swim_idle", "swim_idle", "swim"],
        AnimState::CrouchIdle => &[
            "kongshou_dun_stand",
            "dun_stand",
            "dun_run_front",
            "jujiqiang_dun_miaozhun",
            "dun",
        ],
        AnimState::CrouchMove => &["dun_run_front", "dao_dun_rush", "dun_run", "dun"],
        AnimState::CrouchSprint => &["dun_rush_front01", "dao_dun_rush_front01", "dun_run_front"],
        AnimState::ProneIdle => &[
            "jujiqiang_pa_miaozhun_stand01",
            "pa_stand01",
            "pa_miaozhun_stand",
            "pa_walk_front",
        ],
        AnimState::ProneMove => &["pa_walk_front", "pa_walk", "pa_"],
        AnimState::Downed => &[
            "kongshou_pa_shoushang_walk01",
            "kongshou_pa_shoushang_idle01",
            "pa_walk_front",
        ],
        AnimState::Aim => &[
            "wq_m4_1_zhan_miaozhun_stand",
            "wq_bq_1_zhan_miaozhun_stand",
            "miaozhun_stand",
            "idle",
        ],
        AnimState::Reload => &[
            "akm_hengwo_zhan_huandan",
            "m4a1_hengwo_zhan_huandan",
            "shouqiang_zhan_huandan",
            "huandan",
            "reload",
        ],
        AnimState::Consumable => &[
            "kongshou_zhan_dabengdai01",
            "kongshou_zhan_chiyao01",
            "kongshou_zhan_heshui",
            "kongshou_zhan_dazhen01",
        ],
        AnimState::InspectWeapon => &[
            "wq_m4_1_zhan_miaozhun_jianshi01",
            "qbz97_zhan_miaozhun_jianshi01",
            "akm_zhan_miaozhun_jianshi01",
            "jianshi",
        ],
        AnimState::EquipWeapon => &[
            "shouqiang_zhan_nawuqi01",
            "dao_zhan_nawuqi01",
            "shuangshouchui_zhan_nawuqi01",
            "nawuqi",
        ],
        AnimState::DriveVehicle => &[
            "zaiju_jiashi03",
            "zaiju_jiashi01",
            "zuocang_jiashi01",
            "zaiju_chengzuo01",
        ],
        AnimState::Parachute => &[
            "jiangluosan_open_idle",
            "tongyong@jiangluosan_idle",
            "jiangluosan_idle",
        ],
        AnimState::Glider => &[
            "kongshou_huaxiangyi_idle_front01",
            "kongshou_huaxiangyi_idle_front",
            "huaxiangyi",
        ],
        AnimState::Emote => &[
            "gexingdongzuo_dance01",
            "gexingdongzuo_bishi",
            "dance",
            "free01",
        ],
        AnimState::MeleeAttack => &[
            "shuangshouchui_zhan_attack",
            "fu_zhan_attack",
            "gao_zhan_attack",
            "dao_zhan_attack",
            "tongyong@bishou_zhan_attack",
            "kongshou_zhan_attack",
            "attack",
        ],
        AnimState::Dead => &[
            "kongshou_lie_idle",
            "kongshou_pa_shoushang_idle01",
            "siwang",
            "daodi",
            "die",
            "pa_walk_front",
        ],
        AnimState::Attack => &[
            "wq_bq_1_zhan_miaozhun_attack",
            "wq_m4_1_zhan_miaozhun_attack",
            "kongshou_zhan_attack",
            "attack",
            "fire",
            "shoot",
            "slash",
            "strike",
            "gj",
            "hit",
            "skill",
        ],
        AnimState::JumpStart => &[
            "kongshou_zhan_jump_up02",
            "kongshou_zhan_jump_idle",
            "jump_up",
            "jump",
        ],
        AnimState::JumpLand => &[
            "kongshou_zhan_jump_down02",
            "kongshou_zhan_jump_idle",
            "jump_down",
            "jump",
        ],
        AnimState::Jump => &["kongshou_zhan_jump_idle", "jump", "tiao", "leap", "air"],
        AnimState::Run => {
            if sex_male {
                &[
                    "zhan_rush_front01",
                    "zhan_rush_front",
                    "kongshou_zhan_rush_front",
                    "jujiqiang_zhan_rush_front",
                    "run",
                    "sprint",
                    "dash",
                    "pao",
                    "jog",
                ]
            } else {
                &[
                    "kongshou_zhan_rush_front01",
                    "woman@bishou_zhan_run_rush_front01",
                    "kongshou_zhan_rush_front",
                    "zhan_rush_front01",
                    "jujiqiang_zhan_rush_front",
                    "run",
                    "sprint",
                    "dash",
                    "pao",
                    "jog",
                ]
            }
        }
        AnimState::Walk => {
            if sex_male {
                &[
                    "zhan_run_front01",
                    "zhan_run_front02",
                    "kongshou_zhan_run_front",
                    "walk",
                    "move",
                    "zou",
                ]
            } else {
                &[
                    "kongshou_zhan_run_front01",
                    "kongshou_zhan_run_front02",
                    "kongshou_zhan_run_front",
                    "zhan_run_front01",
                    "walk",
                    "move",
                    "zou",
                ]
            }
        }
        AnimState::Idle => {
            if sex_male {
                &[
                    "kongshou_zhan_idle01",
                    "kongshou_zhan_idle02",
                    "zhan_stand01",
                    "idle",
                    "stand",
                    "daiji",
                    "wait",
                    "breath",
                ]
            } else {
                &[
                    "womankongshou_zhan_idle01",
                    "kongshou_zhan_idle01",
                    "zhan_stand01",
                    "idle",
                    "stand",
                    "daiji",
                    "wait",
                    "breath",
                ]
            }
        }
    };
    for pat in patterns {
        if let Some((idx, (_, node))) = nodes
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name.to_ascii_lowercase().contains(pat))
        {
            return Some((idx, *node));
        }
    }
    if matches!(anim_state, AnimState::Run | AnimState::CrouchMove)
        && let Some(hit) = pick_clip_for_state_for_sex(AnimState::Walk, sex_male, nodes)
    {
        return Some(hit);
    }
    if !matches!(anim_state, AnimState::Idle)
        && let Some(hit) = pick_clip_for_state_for_sex(AnimState::Idle, sex_male, nodes)
    {
        return Some(hit);
    }
    Some((0, nodes[0].1))
}

/// Constructs an [`AnimationGraphHandle`], [`AnimationTransitions`], and [`BoundAnimationSet`]
/// from a loaded [`Gltf`] asset and starts playing the selected clip.
#[allow(clippy::too_many_arguments)]
pub fn build_gltf_animation_set(
    gltf: &Gltf,
    label_prefix: &str,
    role: BoundActorRole,
    start_state: AnimState,
    fallback_clip_idx: usize,
    phase_offset_secs: f32,
    paused: bool,
    player: &mut AnimationPlayer,
    graphs: &mut Assets<AnimationGraph>,
) -> Option<(
    AnimationGraphHandle,
    AnimationTransitions,
    BoundAnimationSet,
)> {
    build_gltf_animation_set_with_sex(
        gltf,
        label_prefix,
        role,
        true,
        start_state,
        fallback_clip_idx,
        phase_offset_secs,
        paused,
        player,
        graphs,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_gltf_animation_set_with_sex(
    gltf: &Gltf,
    label_prefix: &str,
    role: BoundActorRole,
    sex_male: bool,
    start_state: AnimState,
    fallback_clip_idx: usize,
    phase_offset_secs: f32,
    paused: bool,
    player: &mut AnimationPlayer,
    graphs: &mut Assets<AnimationGraph>,
) -> Option<(
    AnimationGraphHandle,
    AnimationTransitions,
    BoundAnimationSet,
)> {
    if gltf.animations.is_empty() {
        return None;
    }

    let mut graph = AnimationGraph::new();
    let mut nodes = Vec::with_capacity(gltf.animations.len());
    for (idx, clip) in gltf.animations.iter().enumerate() {
        let clip_name = gltf
            .named_animations
            .iter()
            .find(|(_, h)| *h == clip)
            .map(|(k, _)| k.to_string())
            .unwrap_or_else(|| format!("{label_prefix}_Clip{idx}"));
        let node_idx = graph.add_clip(clip.clone(), 1.0, graph.root);
        nodes.push((clip_name, node_idx));
    }

    let start_node = if role == BoundActorRole::Player {
        pick_clip_for_state_for_sex(start_state, sex_male, &nodes)
            .map(|(_, n)| n)
            .unwrap_or(nodes[0].1)
    } else if let Some((_, idle_n)) = pick_clip_for_state_for_sex(AnimState::Idle, sex_male, &nodes)
    {
        idle_n
    } else {
        nodes[fallback_clip_idx % nodes.len()].1
    };

    let mut transitions = AnimationTransitions::new();
    let active = transitions
        .play(player, start_node, Duration::ZERO)
        .repeat();
    active.seek_to(phase_offset_secs);
    if paused {
        active.pause();
    }

    Some((
        AnimationGraphHandle(graphs.add(graph)),
        transitions,
        BoundAnimationSet {
            role,
            sex_male,
            nodes,
            last_played: Some(start_node),
            restart: 0,
        },
    ))
}

/// Walks the spawned skeletal hierarchy below `root` to find the highest-priority right-hand /
/// weapon mount bone entity (`Bip001 R Hand`, `RightHand`, `weapon`, etc.), checking
/// `CharPart_Body` first so held weapons track the body player's skeleton directly.
pub fn find_hand_socket_entity(
    root: Entity,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
) -> Option<Entity> {
    if let Ok(children) = children_q.get(root)
        && let Some(body_e) = children.iter().find(|&c| {
            names_q
                .get(c)
                .is_ok_and(|n| n.as_str().eq_ignore_ascii_case("CharPart_Body"))
        })
    {
        return find_hand_socket_entity_inner(body_e, children_q, names_q);
    }
    find_hand_socket_entity_inner(root, children_q, names_q)
}

fn find_hand_socket_entity_inner(
    root: Entity,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
) -> Option<Entity> {
    const SOCKET_PATTERNS: &[&str] = &[
        "wuqi_guadian",
        "bip001 r hand",
        "bip001_r_hand",
        "righthand",
        "hand_r",
        "r_hand",
        "mixamorig:righthand",
        "wrist_r",
        "r_wrist",
        "hand.r",
        "grip",
        "socket",
        "weapon",
    ];
    let mut stack = vec![root];
    let mut best: Option<(usize, Entity)> = None;
    while let Some(e) = stack.pop() {
        if let Ok(name) = names_q.get(e) {
            let low = name.as_str().to_ascii_lowercase();
            // Never mount a new weapon onto an already-spawned weapon mesh subtree or rigid hair.
            if low.starts_with("otherweapon_")
                || low.starts_with("ingameweapon_")
                || low.starts_with("lobbyweapon_")
                || low == "charpart_hair"
            {
                continue;
            }
            let is_holster = low == "wuqi_guadian002"
                || low.starts_with("wuqi_guadian_l_")
                || low.starts_with("wuqi_guadian_r_")
                || low == "shouqiang_guadian"
                || low == "jinzhan_guadian";
            if !is_holster {
                if low == "wuqi_guadian" {
                    best = Some((0, e));
                } else {
                    for (rank, pat) in SOCKET_PATTERNS.iter().enumerate().skip(1) {
                        if low.contains(pat) {
                            if best.is_none_or(|(best_rank, _)| rank < best_rank) {
                                best = Some((rank, e));
                            }
                            break;
                        }
                    }
                }
            }
        }
        if let Ok(children) = children_q.get(e) {
            for child in children.iter() {
                stack.push(child);
            }
        }
    }
    best.map(|(_, e)| e)
}

/// Selects a playable male or female character body GLB from `manifest.characters`,
/// excluding modular head/glove/shoes/hair subparts and boss/monster rigs.
pub fn select_character_body(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    let prefix = if sex_male { "man_" } else { "woman_" };
    let mut matching: Vec<&GlbAssetEntry> = manifest
        .characters
        .iter()
        .filter(|c| {
            let low = c.name.to_ascii_lowercase();
            low.starts_with(prefix)
                && !low.contains("head")
                && !low.contains("glove")
                && !low.contains("shoes")
                && !low.contains("hair")
                && !low.contains("trousers")
                && !low.contains("monster")
                && !low.contains("boss")
        })
        .collect();
    matching.sort_by_key(|c| (!c.name.contains("clothes"), c.name.as_str()));
    if !matching.is_empty() {
        return Some(matching[variant % matching.len()]);
    }
    manifest.characters.first()
}

/// Selects a modular character part (`"_head"`, `"_glove"`, `"_shoes"`, `"_hair"`) matching `sex_male`.
fn select_character_part<'a>(
    manifest: &'a AssetManifest,
    sex_male: bool,
    part_tag: &str,
    variant: usize,
) -> Option<&'a GlbAssetEntry> {
    let prefix = if sex_male { "man_" } else { "woman_" };
    let mut parts: Vec<&GlbAssetEntry> = manifest
        .characters
        .iter()
        .filter(|c| {
            let low = c.name.to_ascii_lowercase();
            low.starts_with(prefix) && low.contains(part_tag)
        })
        .collect();
    if parts.is_empty() {
        parts = manifest
            .characters
            .iter()
            .filter(|c| c.name.to_ascii_lowercase().contains(part_tag))
            .collect();
    }
    parts.sort_by(|a, b| a.name.cmp(&b.name));
    if parts.is_empty() {
        None
    } else {
        Some(parts[variant % parts.len()])
    }
}

/// Selects a modular head GLB matching `sex_male` from `manifest.characters`.
pub fn select_character_head(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    select_character_part(manifest, sex_male, "_head", variant)
}

/// Selects modular gloves (`*_glove_*`) for `sex_male`.
pub fn select_character_gloves(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    select_character_part(manifest, sex_male, "_glove", variant)
}

/// Selects modular footwear (`*_shoes_*`) for `sex_male`.
pub fn select_character_shoes(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    select_character_part(manifest, sex_male, "_shoes", variant)
}

/// Selects modular hairstyle (`*_hair_*`) for `sex_male`.
pub fn select_character_hair(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    select_character_part(manifest, sex_male, "_hair", variant)
}

/// Selects modular trousers (`*_trousers_*`) for `sex_male` when wearing a shirt-only `*_clothes_*` GLB.
pub fn select_character_trousers(
    manifest: &AssetManifest,
    sex_male: bool,
    variant: usize,
) -> Option<&GlbAssetEntry> {
    select_character_part(manifest, sex_male, "_trousers", variant)
}

/// Returns the hand-socket (`wuqi_guadian`) mounting transform that zeroes out any leftover Unity
/// prefab root scene-placement offset on exported `wq_*` weapon GLBs so the weapon grip sits at
/// `[0, 0, 0]` inside `Bip001 R Hand -> wuqi_guadian`. A skinned gun exported without a root
/// rotation is already in the socket's frame (barrel +X, sight +Z) and needs none. The guns
/// of the newer CDN tables carry a root rotation that leaves them upright, so they are laid
/// back into that frame.
pub fn weapon_hand_socket_transform(weapon_name: &str) -> Transform {
    match weapon_name.to_ascii_lowercase().as_str() {
        "wq_ntw_1_10001" | "wq_yeniu_1_10001" | "wq_diancibuqiang_1_10001" | "wq_zhuanhuanbuqiang_1_10001"
        | "wq_aug_1_10001" => Transform::from_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
        "wq_mg4_1" => Transform::from_xyz(-0.255, 0.0, -0.343),
        "wq_qbu97_1" => Transform::from_xyz(-0.150_647_34, 0.0, -0.054_567_203),
        "wq_c4" => Transform::from_xyz(-1.421_822_3, -1.314_408_4, -0.412_792_12),
        _ => Transform::IDENTITY,
    }
}

/// Turns a gun from the hand socket's frame (barrel +X, sight +Z) upright for a model showcase,
/// whose up is +Y. Listed: the guns whose model was moved into that frame and checked in the
/// showcase. Any other model keeps the orientation it has.
pub fn weapon_showcase_rotation(glb_path: &str) -> Quat {
    match glb_path.strip_prefix("models/").and_then(|p| p.strip_suffix(".glb")) {
        Some("wq_m4_1" | "wq_bq_1" | "wq_cfq_1" | "wq_sdq_2" | "wq_vss_1_10001") => {
            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
        }
        _ => Quat::IDENTITY,
    }
}

/// Returns `true` when `entry` is a handheld weapon/tool (`wq_*`) rather than a crate/turret/bag.
pub fn is_equippable_weapon(entry: &GlbAssetEntry) -> bool {
    entry.name.to_ascii_lowercase().starts_with("wq_")
}

/// Returns indices in `manifest.props` belonging to handheld weapons (`wq_*`).
pub fn selectable_weapon_prop_indices(manifest: &AssetManifest) -> Vec<usize> {
    let mut indices: Vec<usize> = manifest
        .props
        .iter()
        .enumerate()
        .filter(|(_, p)| is_equippable_weapon(p))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() && !manifest.props.is_empty() {
        indices.extend(0..manifest.props.len());
    }
    indices
}

/// Selects the equipped handheld weapon/tool GLB from `manifest.props`.
pub fn select_weapon_prop(manifest: &AssetManifest, prop_idx: usize) -> Option<&GlbAssetEntry> {
    if let Some(direct) = manifest.props.get(prop_idx)
        && is_equippable_weapon(direct)
    {
        return Some(direct);
    }
    let indices = selectable_weapon_prop_indices(manifest);
    if indices.is_empty() {
        None
    } else {
        manifest.props.get(indices[prop_idx % indices.len()])
    }
}

/// Identifies which `SkinColorCfg` tint channel (`HeroSkin.SetSkin` / `CharacterSetSkin.SetColor`)
/// applies to a spawned modular character part subtree.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterPartTintKind {
    Skin,
    Hair,
    Cloth,
}

#[derive(Component, Clone, Copy)]
pub struct OriginalMaterialBaseColor(pub Color);

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub struct AppliedTintSignature(pub i32);

/// Parses a `#RRGGBB` / `#RRGGBBAA` (or 5-digit `#1292F`) hex color string from `SkinColorCfg.json`.
pub fn parse_skin_hex_color(hex: &str) -> Color {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() >= 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&trimmed[0..2], 16),
            u8::from_str_radix(&trimmed[2..4], 16),
            u8::from_str_radix(&trimmed[4..6], 16),
        )
    {
        return Color::srgb_u8(r, g, b);
    }
    if trimmed.len() == 5 {
        let padded = format!("0{trimmed}");
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&padded[0..2], 16),
            u8::from_str_radix(&padded[2..4], 16),
            u8::from_str_radix(&padded[4..6], 16),
        ) {
            return Color::srgb_u8(r, g, b);
        }
    }
    Color::srgb(0.95, 0.72, 0.58)
}

/// Resolves an `EquipCfg.id` (`20500..=23750`) to its exported GLB entry in `manifest.characters`.
pub fn select_character_part_by_equip_id<'a>(
    manifest: &'a AssetManifest,
    equip_cfgs: &[EquipCfgEntry],
    sex_male: bool,
    equip_id: i32,
) -> Option<&'a GlbAssetEntry> {
    let cfg = equip_cfgs.iter().find(|e| e.id == equip_id)?;
    let raw_path = if !sex_male && !cfg.woman_model_path.is_empty() {
        cfg.woman_model_path.as_str()
    } else {
        cfg.model_path.as_str()
    };
    let stem = raw_path
        .trim()
        .rsplit('/')
        .next()?
        .trim_end_matches(".ab")
        .trim_end_matches(".glb");
    if stem.is_empty() {
        return None;
    }
    manifest
        .characters
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(stem))
}

/// Gets the `#Scene0` of its glTF once that has loaded. For a GLB whose clips are wanted too:
/// asking for the GLB and for its `#Scene0` reads the file twice, the second read replaces the
/// scene, and Bevy respawns the skeleton the animation was bound to.
#[derive(Component)]
pub struct SceneOfGltf(pub Handle<Gltf>);

pub fn spawn_gltf_scenes(
    mut commands: Commands,
    gltfs: Res<Assets<Gltf>>,
    waiting: Query<(Entity, &SceneOfGltf), Without<WorldAssetRoot>>,
) {
    for (entity, source) in &waiting {
        if let Some(scene) = gltfs.get(&source.0).and_then(|gltf| gltf.scenes.first()) {
            commands.entity(entity).try_insert(WorldAssetRoot(scene.clone()));
        }
    }
}

/// Loaded body source used to bind the native clips and locate the authoritative skeleton.
#[derive(Component)]
pub struct CharacterBodyGltf {
    /// The body's own glTF, for its clips: only without the shared bank. The part then has
    /// [`SceneOfGltf`] for its scene.
    pub gltf: Option<Handle<Gltf>>,
    pub anim_bank: Option<Handle<Gltf>>,
    pub label: String,
}

/// A rigid hair scene retains its exported head bind transform instead of receiving skin animation.
#[derive(Component)]
pub struct RigidCharacterHair;

#[derive(Component)]
pub struct BoundRigidCharacterHair;

fn spawn_character_parts(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    parts: [(&'static str, CharacterPartTintKind, Option<&GlbAssetEntry>); 6],
    has_bank: bool,
) {
    for (label, tint_kind, entry) in parts {
        let Some(entry) = entry else {
            continue;
        };
        let mut part = parent.spawn((Name::new(label), tint_kind));
        let body_gltf = (label == "CharPart_Body" && !has_bank)
            .then(|| asset_server.load::<Gltf>(entry.asset_path.clone()));
        match &body_gltf {
            Some(gltf) => part.insert(SceneOfGltf(gltf.clone())),
            None => part.insert(WorldAssetRoot(asset_server.load(format!("{}#Scene0", entry.asset_path)))),
        };
        if label == "CharPart_Body" {
            part.insert(CharacterBodyGltf {
                gltf: body_gltf,
                anim_bank: has_bank.then(|| asset_server.load(ROLE_ANIMATION_BANK_PATH)),
                label: entry.name.clone(),
            });
        } else if label == "CharPart_Hair" && entry.skin_count == 0 {
            part.insert(RigidCharacterHair);
        }
    }
}

fn role_bank_installed() -> bool {
    crate::config::resolve_assets_root().join(ROLE_ANIMATION_BANK_PATH).is_file()
}

/// Resolves starter clothes from the selected native preset before falling back to showcase variants.
pub fn select_character_body_from_profile<'a>(
    manifest: &'a AssetManifest,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
) -> Option<&'a GlbAssetEntry> {
    select_preset_equipment(manifest, configs, profile, |role| &role.clothes)
        .or_else(|| select_character_body(manifest, profile.sex_male, profile.body_variant_idx))
}

fn select_preset_equipment<'a>(
    manifest: &'a AssetManifest,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
    equipment_ids: impl Fn(&crate::config::EstablishRoleEntry) -> &[i32],
) -> Option<&'a GlbAssetEntry> {
    let role = configs
        .establish_roles
        .iter()
        .find(|role| role.id == profile.role_preset_id && role.sex == profile.sex_male)
        .or_else(|| {
            configs
                .establish_roles
                .iter()
                .find(|role| role.sex == profile.sex_male)
        })?;
    equipment_ids(role).iter().find_map(|&id| {
        select_character_part_by_equip_id(manifest, &configs.equip_cfgs, profile.sex_male, id)
    })
}

/// Spawns all 5 modular character GLBs (`body`, `head`, `gloves`, `shoes`, `hair`) under `parent`
/// so all `Bip001` parts align on the same skeleton root cleanly.
#[allow(dead_code)]
pub fn spawn_modular_character(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    manifest: &AssetManifest,
    sex_male: bool,
    body_variant: usize,
    head_variant: usize,
    hair_variant: usize,
) {
    let body = select_character_body(manifest, sex_male, body_variant);
    let head = select_character_head(manifest, sex_male, head_variant);
    let gloves = select_character_gloves(manifest, sex_male, body_variant);
    let shoes = select_character_shoes(manifest, sex_male, body_variant);
    let hair = select_character_hair(manifest, sex_male, hair_variant);
    let need_trousers = body.is_some_and(|b| !b.name.to_ascii_lowercase().contains("liantifu"));
    let trousers = if need_trousers {
        select_character_trousers(manifest, sex_male, body_variant)
    } else {
        None
    };

    spawn_character_parts(
        parent,
        asset_server,
        [
            ("CharPart_Body", CharacterPartTintKind::Cloth, body),
            ("CharPart_Trousers", CharacterPartTintKind::Cloth, trousers),
            ("CharPart_Head", CharacterPartTintKind::Skin, head),
            ("CharPart_Gloves", CharacterPartTintKind::Skin, gloves),
            ("CharPart_Shoes", CharacterPartTintKind::Cloth, shoes),
            ("CharPart_Hair", CharacterPartTintKind::Hair, hair),
        ],
        role_bank_installed(),
    );
}

/// Spawns modular character parts resolving `EstablishRole` + `EquipCfg` IDs from `profile`,
/// falling back gracefully to variant index selection if an asset bundle is absent.
pub fn spawn_modular_character_from_profile(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    manifest: &AssetManifest,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
) {
    spawn_modular_character_from_profile_with_preview(
        parent,
        asset_server,
        manifest,
        configs,
        profile,
        &crate::store_mgr::CharacterEquipPreview::default(),
    );
}

/// Spawns modular character parts with an optional `StorePanel` / `ShopOutBattlePanel`
/// outfit & armor preview (`body_is_suit`, `head_hat_variant`, `trousers_variant`, `shoes_variant`, `gloves_variant`).
pub fn spawn_modular_character_from_profile_with_preview(
    parent: &mut ChildSpawnerCommands,
    asset_server: &AssetServer,
    manifest: &AssetManifest,
    configs: &GameConfigs,
    profile: &PlayerProfileSave,
    preview: &crate::store_mgr::CharacterEquipPreview,
) {
    let sex_male = profile.sex_male;
    let mut hero_skin = crate::hero_skin::HeroSkin::init_from_profile(profile, configs);
    hero_skin.apply_preview(preview, configs);
    let has_skin_override = preview.fashion_item_id.is_some()
        || preview.role_suit_id.is_some()
        || preview.equip_suit_id.is_some()
        || preview.swim_skin_id.is_some();
    let resolve_hero_part = |part: i32| -> Option<&GlbAssetEntry> {
        hero_skin
            .resolve_part_model_stem(part, configs)
            .and_then(|stem| {
                manifest
                    .characters
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&stem))
            })
    };

    let default_body = (has_skin_override
        .then(|| {
            resolve_hero_part(crate::hero_skin::PART_FULL_DRESS)
                .or_else(|| resolve_hero_part(crate::hero_skin::PART_ARMOR_BODY))
                .or_else(|| resolve_hero_part(crate::hero_skin::PART_BODY))
                .or_else(|| resolve_hero_part(crate::hero_skin::PART_SWIM_SUIT))
                .or_else(|| resolve_hero_part(crate::hero_skin::PART_SWIM))
        })
        .flatten())
    .or_else(|| resolve_hero_part(crate::hero_skin::PART_BODY))
    .or_else(|| select_character_body_from_profile(manifest, configs, profile));
    let default_is_suit = default_body
        .is_some_and(|b| b.name.to_ascii_lowercase().contains("liantifu"));
    let body = if let Some(want_suit) = preview.body_is_suit {
        let prefix = if sex_male { "man_" } else { "woman_" };
        // If the profile's default starter body is already `liantifu` (e.g. female preset),
        // flip the target tag when `want_suit` is requested so equipping an Armor Set or Suit
        // always visibly swaps the 3D outfit mesh for both Male and Female characters.
        let effective_suit = if default_is_suit { !want_suit } else { want_suit };
        let tag = if effective_suit { "liantifu" } else { "clothes" };
        manifest
            .characters
            .iter()
            .find(|c| {
                let low = c.name.to_ascii_lowercase();
                low.starts_with(prefix) && low.contains(tag)
            })
            .or(default_body)
    } else {
        default_body
    };
    let head = resolve_hero_part(crate::hero_skin::PART_HEAD)
        .or_else(|| resolve_hero_part(crate::hero_skin::PART_HAT))
        .or_else(|| {
            select_character_part_by_equip_id(
                manifest,
                &configs.equip_cfgs,
                sex_male,
                profile.face_item_id,
            )
        })
        .or_else(|| select_character_head(manifest, sex_male, profile.head_variant_idx));
    let hair = if let Some(hat_idx) = preview.head_hat_variant {
        select_character_hair(manifest, sex_male, profile.hair_variant_idx.wrapping_add(hat_idx).max(1))
    } else {
        resolve_hero_part(crate::hero_skin::PART_HAIR)
            .or_else(|| {
                select_character_part_by_equip_id(
                    manifest,
                    &configs.equip_cfgs,
                    sex_male,
                    profile.head_item_id,
                )
            })
            .or_else(|| select_character_hair(manifest, sex_male, profile.hair_variant_idx))
    };
    let gloves = if let Some(gv) = preview.gloves_variant {
        select_character_gloves(manifest, sex_male, gv)
    } else {
        resolve_hero_part(crate::hero_skin::PART_GLOVE)
            .or_else(|| select_preset_equipment(manifest, configs, profile, |role| &role.glove))
            .or_else(|| select_character_gloves(manifest, sex_male, profile.body_variant_idx))
    };
    let shoes = if let Some(sv) = preview.shoes_variant {
        select_character_shoes(manifest, sex_male, sv)
    } else {
        resolve_hero_part(crate::hero_skin::PART_SHOES)
            .or_else(|| select_preset_equipment(manifest, configs, profile, |role| &role.shoes))
            .or_else(|| select_character_shoes(manifest, sex_male, profile.body_variant_idx))
    };
    let need_trousers = body.is_some_and(|b| !b.name.to_ascii_lowercase().contains("liantifu"));
    let trousers = if need_trousers {
        if let Some(tv) = preview.trousers_variant {
            select_character_trousers(manifest, sex_male, tv)
        } else {
            resolve_hero_part(crate::hero_skin::PART_ARMOR_TROUSERS)
                .or_else(|| resolve_hero_part(crate::hero_skin::PART_TROUSERS))
                .or_else(|| select_preset_equipment(manifest, configs, profile, |role| &role.pants))
                .or_else(|| {
                    select_character_trousers(manifest, sex_male, profile.body_variant_idx)
                })
        }
    } else {
        None
    };

    let bag = resolve_hero_part(crate::hero_skin::PART_BAG);
    spawn_character_parts(
        parent,
        asset_server,
        [
            ("CharPart_Body", CharacterPartTintKind::Cloth, body),
            ("CharPart_Trousers", CharacterPartTintKind::Cloth, trousers),
            ("CharPart_Head", CharacterPartTintKind::Skin, head),
            ("CharPart_Gloves", CharacterPartTintKind::Skin, gloves),
            ("CharPart_Shoes", CharacterPartTintKind::Cloth, shoes),
            ("CharPart_Hair", CharacterPartTintKind::Hair, hair),
        ],
        role_bank_installed(),
    );
    if let Some(bag_entry) = bag {
        parent.spawn((
            WorldAssetRoot(asset_server.load(format!("{}#Scene0", bag_entry.asset_path))),
            Name::new("CharPart_Bag"),
            CharacterPartTintKind::Cloth,
        ));
    }
}

/// Mounts unskinned hair on the body head while preserving its source bind-space geometry.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn bind_rigid_character_hair(
    mut commands: Commands,
    hair_parts: Query<
        (Entity, &ChildOf),
        (With<RigidCharacterHair>, Without<BoundRigidCharacterHair>),
    >,
    bodies: Query<(), With<CharacterBodyGltf>>,
    children: Query<&Children>,
    names: Query<&Name>,
    transforms: Query<&Transform>,
    parents: Query<&ChildOf>,
) {
    for (hair, parent) in &hair_parts {
        let Ok(actor_parts) = children.get(parent.parent()) else {
            continue;
        };
        let Some(body) = actor_parts.iter().find(|&entity| bodies.contains(entity)) else {
            continue;
        };
        let Some(body_head) = find_named_descendant(body, "Bip001 Head", &children, &names) else {
            continue;
        };
        let Some(hair_head) = find_named_descendant(hair, "Bip001 Head", &children, &names) else {
            continue;
        };
        let Some(bind) = transform_relative_to_root(hair_head, hair, &transforms, &parents) else {
            continue;
        };
        commands.entity(hair).insert((
            ChildOf(body_head),
            Transform::from_matrix(bind.inverse()),
            BoundRigidCharacterHair,
        ));
    }
}

pub fn is_mounted_attachment_or_rigid_hair_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("otherweapon_")
        || low.starts_with("ingameweapon_")
        || low.starts_with("lobbyweapon_")
        || low == "charpart_hair"
}

pub fn find_named_descendant(
    root: Entity,
    name: &str,
    children: &Query<&Children>,
    names: &Query<&Name>,
) -> Option<Entity> {
    let mut stack = vec![root];
    while let Some(entity) = stack.pop() {
        if entity != root
            && names
                .get(entity)
                .is_ok_and(|found| is_mounted_attachment_or_rigid_hair_name(found.as_str()))
        {
            continue;
        }
        if names.get(entity).is_ok_and(|found| found.as_str() == name) {
            return Some(entity);
        }
        if let Ok(children) = children.get(entity) {
            stack.extend(children.iter());
        }
    }
    None
}

fn transform_relative_to_root(
    mut entity: Entity,
    root: Entity,
    transforms: &Query<&Transform>,
    parents: &Query<&ChildOf>,
) -> Option<Mat4> {
    let mut relative = Mat4::IDENTITY;
    loop {
        if entity == root {
            return Some(relative);
        }
        relative = transforms.get(entity).ok()?.to_matrix() * relative;
        entity = parents.get(entity).ok()?.parent();
    }
}

/// One native body player and its target IDs, shared by the matching modular skeletons.
#[derive(Component)]
pub struct CharacterBodyAnimation {
    pub player: Entity,
    pub targets: std::collections::HashMap<String, bevy::animation::AnimationTargetId>,
    pub bones: std::collections::HashMap<String, Entity>,
}

pub fn anchor_battle_locomotion(
    bodies: Query<(&ChildOf, &CharacterBodyAnimation)>,
    actors: Query<&CharacterAnimDriver>,
    mut bones: Query<&mut Transform, Without<CharacterPartTintKind>>,
    mut parts: Query<(&ChildOf, &mut Transform), With<CharacterPartTintKind>>,
) {
    for (parent, mut transform) in &mut parts {
        if let Ok(driver) = actors.get(parent.parent()) {
            let height = if matches!(driver.state, AnimState::Swim | AnimState::SwimIdle | AnimState::UnderwaterSwim) {
                crate::world_physics::SWIM_FLOAT_DEPTH
            } else { 0.0 };
            if transform.translation.y != height { transform.translation.y = height; }
        }
    }
    for (parent, binding) in &bodies {
        let Ok(driver) = actors.get(parent.parent()) else { continue; };
        if matches!(
            driver.state,
            AnimState::Walk
                | AnimState::Run
                | AnimState::Aim
                | AnimState::CrouchMove
                | AnimState::CrouchSprint
                | AnimState::ProneMove
                | AnimState::Downed
                | AnimState::Swim
                | AnimState::SwimIdle
                | AnimState::UnderwaterSwim
                | AnimState::Jump
                | AnimState::JumpStart
                | AnimState::JumpLand
                | AnimState::DriveVehicle
                | AnimState::Parachute
                | AnimState::Glider
        ) && let Some(&root) = binding.bones.get("Bip001")
            && let Ok(mut pose) = bones.get_mut(root)
        {
            pose.translation.x = 0.0;
            pose.translation.z = 0.0;
        }
    }
}

fn collect_role_bank_bone_targets(
    player_entity: Entity,
    children: &Query<&Children>,
    targets: &Query<(&Name, Option<&AnimationTargetId>)>,
    commands: &mut Commands,
    bone_targets: &mut HashMap<String, AnimationTargetId>,
    body_bones: &mut HashMap<String, Entity>,
) {
    let mut stack = vec![(player_entity, true, Vec::<Name>::new())];
    while let Some((entity, is_player_root, mut next_path)) = stack.pop() {
        if !is_player_root
            && targets
                .get(entity)
                .is_ok_and(|(name, _)| is_mounted_attachment_or_rigid_hair_name(name.as_str()))
        {
            continue;
        }
        if is_player_root {
            next_path.push(Name::new(ROLE_ANIMATION_ROOT_NAME));
            let root_id = AnimationTargetId::from_names(next_path.iter());
            commands
                .entity(entity)
                .insert((root_id, AnimatedBy(player_entity)));
        } else if let Ok((name, _)) = targets.get(entity) {
            let bname = name.as_str();
            next_path.push(name.clone());
            let target_id = AnimationTargetId::from_names(next_path.iter());
            commands
                .entity(entity)
                .insert((target_id, AnimatedBy(player_entity)));
            if bname.starts_with("Bip001")
                || matches!(
                    bname,
                    "wuqi_guadian"
                        | "wuqi_guadian002"
                        | "shouqiang_guadian"
                        | "jinzhan_guadian"
                        | "tongyong_helmet"
                        | "tongyong_bag"
                )
            {
                bone_targets.entry(bname.to_owned()).or_insert(target_id);
                body_bones.entry(bname.to_owned()).or_insert(entity);
            }
        }
        if let Ok(ch) = children.get(entity) {
            for child in ch.iter().rev() {
                stack.push((child, false, next_path.clone()));
            }
        }
    }
}

fn find_scene_skeleton_root(
    body_entity: Entity,
    parents: &Query<&ChildOf>,
    children: &Query<&Children>,
    targets: &Query<(&Name, Option<&AnimationTargetId>)>,
) -> Option<Entity> {
    let mut stack = vec![body_entity];
    while let Some(e) = stack.pop() {
        if e != body_entity
            && targets
                .get(e)
                .is_ok_and(|(n, _)| is_mounted_attachment_or_rigid_hair_name(n.as_str()))
        {
            continue;
        }
        if targets.get(e).is_ok_and(|(n, _)| n.as_str() == "Bip001") {
            let skel_root = parents.get(e).ok()?.parent();
            return (skel_root != body_entity).then_some(skel_root);
        }
        if let Ok(ch) = children.get(e) {
            stack.extend(ch.iter());
        }
    }
    None
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn bind_native_character_animations(
    mut commands: Commands,
    parents: Query<&ChildOf>,
    bodies: Query<(Entity, &CharacterBodyGltf, &ChildOf), Without<CharacterBodyAnimation>>,
    actors: Query<&CharacterAnimDriver>,
    children: Query<&Children>,
    targets: Query<(&Name, Option<&AnimationTargetId>)>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut bank_res: Option<ResMut<RoleAnimationBank>>,
    mut local_bank: Local<RoleAnimationBank>,
    mut players: Query<&mut AnimationPlayer, Without<AnimationGraphHandle>>,
) {
    let bank: &mut RoleAnimationBank = match bank_res.as_deref_mut() {
        Some(r) => r,
        None => &mut local_bank,
    };

    for (body_entity, source, body_parent) in &bodies {
        let Ok(driver) = actors.get(body_parent.parent()) else {
            continue;
        };
        let sex_male = driver.sex_male;
        let body_gltf = source.gltf.as_ref().and_then(|handle| gltfs.get(handle));
        if source.gltf.is_some() && body_gltf.is_none() {
            continue;
        }
        let bank_gltf_opt = match source.anim_bank {
            Some(ref bank_h) => {
                let Some(g) = gltfs.get(bank_h) else {
                    continue;
                };
                if bank.gltf.is_none() {
                    bank.gltf = Some(bank_h.clone());
                }
                Some(g)
            }
            None => None,
        };

        let Some(player_entity) =
            find_scene_skeleton_root(body_entity, &parents, &children, &targets)
        else {
            continue;
        };

        if let Some(bank_gltf) = bank_gltf_opt {
            if bank.shared_graph.is_none() && !bank_gltf.animations.is_empty() {
                let mut graph = AnimationGraph::new();
                let mut nodes = Vec::with_capacity(bank_gltf.animations.len());
                let mut by_handle_id: HashMap<bevy::asset::AssetId<AnimationClip>, String> =
                    HashMap::with_capacity(bank_gltf.named_animations.len());
                for (name, h) in &bank_gltf.named_animations {
                    by_handle_id.insert(h.id(), name.to_string());
                }
                for (idx, clip) in bank_gltf.animations.iter().enumerate() {
                    let clip_name = by_handle_id
                        .get(&clip.id())
                        .cloned()
                        .unwrap_or_else(|| format!("role_Clip{idx}"));
                    let node_idx = graph.add_clip(clip.clone(), 1.0, graph.root);
                    nodes.push((clip_name, node_idx));
                }
                bank.shared_graph = Some(AnimationGraphHandle(graphs.add(graph)));
                bank.shared_nodes = nodes;
            }
            let Some(ref graph_h) = bank.shared_graph else {
                continue;
            };
            if bank.shared_nodes.is_empty() {
                continue;
            }
            let start_node = pick_clip_for_driver(driver, &bank.shared_nodes)
                .map(|(_, n)| n)
                .unwrap_or(bank.shared_nodes[0].1);
            let mut transitions = AnimationTransitions::new();
            if let Ok(mut existing_player) = players.get_mut(player_entity) {
                transitions
                    .play(&mut existing_player, start_node, Duration::ZERO)
                    .repeat();
                commands.entity(player_entity).insert((
                    graph_h.clone(),
                    transitions,
                    BoundAnimationSet {
                        role: BoundActorRole::Player,
                        sex_male,
                        nodes: bank.shared_nodes.clone(),
                        last_played: Some(start_node),
                        restart: 0,
                    },
                ));
            } else {
                let mut fresh_player = AnimationPlayer::default();
                transitions
                    .play(&mut fresh_player, start_node, Duration::ZERO)
                    .repeat();
                commands.entity(player_entity).insert((
                    fresh_player,
                    graph_h.clone(),
                    transitions,
                    BoundAnimationSet {
                        role: BoundActorRole::Player,
                        sex_male,
                        nodes: bank.shared_nodes.clone(),
                        last_played: Some(start_node),
                        restart: 0,
                    },
                ));
            }
            commands.entity(body_parent.parent()).insert(UsesBakedGltfAnim);

            let mut bone_targets = HashMap::new();
            let mut body_bones = HashMap::new();
            collect_role_bank_bone_targets(
                player_entity,
                &children,
                &targets,
                &mut commands,
                &mut bone_targets,
                &mut body_bones,
            );
            commands.entity(body_entity).insert(CharacterBodyAnimation {
                player: player_entity,
                targets: bone_targets,
                bones: body_bones,
            });
            continue;
        }

        let Some(body_gltf) = body_gltf else {
            continue;
        };
        let Ok(mut player) = players.get_mut(player_entity) else {
            continue;
        };
        let Some(bundle) = build_gltf_animation_set_with_sex(
            body_gltf,
            &source.label,
            BoundActorRole::Player,
            sex_male,
            AnimState::Idle,
            0,
            0.0,
            false,
            &mut player,
            &mut graphs,
        ) else {
            continue;
        };
        commands.entity(player_entity).insert(bundle);
        if let Ok(parent) = parents.get(body_entity) {
            commands.entity(parent.parent()).insert(UsesBakedGltfAnim);
        }
        let mut bone_targets = HashMap::new();
        let mut body_bones = HashMap::new();
        let mut stack = vec![body_entity];
        while let Some(entity) = stack.pop() {
            if entity != body_entity
                && targets
                    .get(entity)
                    .is_ok_and(|(name, _)| is_mounted_attachment_or_rigid_hair_name(name.as_str()))
            {
                continue;
            }
            if let Ok((name, id_opt)) = targets.get(entity) {
                let bname = name.as_str();
                if bname.starts_with("Bip001") {
                    if let Some(id) = id_opt {
                        bone_targets.entry(bname.to_owned()).or_insert(*id);
                    }
                    body_bones.entry(bname.to_owned()).or_insert(entity);
                } else if matches!(bname, "wuqi_guadian" | "tongyong_helmet" | "tongyong_bag") {
                    body_bones.entry(bname.to_owned()).or_insert(entity);
                }
            }
            if let Ok(children) = children.get(entity) {
                stack.extend(children.iter());
            }
        }
        commands.entity(body_entity).insert(CharacterBodyAnimation {
            player: player_entity,
            targets: bone_targets,
            bones: body_bones,
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub fn retarget_native_character_parts(
    mut commands: Commands,
    bodies: Query<(Entity, &ChildOf, &CharacterBodyAnimation)>,
    children: Query<&Children>,
    names: Query<&Name>,
    rigid_hair: Query<(), With<RigidCharacterHair>>,
    animated: Query<(&AnimationTargetId, &AnimatedBy)>,
    mut skinned_meshes: Query<&mut bevy::mesh::skinning::SkinnedMesh>,
    no_cull: Query<(), With<bevy::camera::visibility::NoFrustumCulling>>,
) {
    for (body, parent, binding) in &bodies {
        let mut body_stack = vec![body];
        while let Some(entity) = body_stack.pop() {
            if rigid_hair.contains(entity) {
                continue;
            }
            if skinned_meshes.contains(entity) && !no_cull.contains(entity) {
                commands
                    .entity(entity)
                    .insert(bevy::camera::visibility::NoFrustumCulling);
            }
            if let Ok(ch) = children.get(entity) {
                body_stack.extend(ch.iter());
            }
        }
        let Ok(parts) = children.get(parent.parent()) else {
            continue;
        };
        let mut stack: Vec<Entity> = parts.iter().filter(|&entity| entity != body).collect();
        while let Some(entity) = stack.pop() {
            if rigid_hair.contains(entity) {
                continue;
            }
            if let Ok(mut skinned) = skinned_meshes.get_mut(entity) {
                for index in 0..skinned.joints.len() {
                    let joint = skinned.joints[index];
                    if let Ok(jname) = names.get(joint)
                        && let Some(&body_bone) = binding.bones.get(jname.as_str())
                        && joint != body_bone
                    {
                        skinned.joints[index] = body_bone;
                    }
                }
                if !skinned.joints.is_empty() && !no_cull.contains(entity) {
                    commands
                        .entity(entity)
                        .insert(bevy::camera::visibility::NoFrustumCulling);
                }
            }
            if let Ok(name) = names.get(entity)
                && let Some(&id) = binding.targets.get(name.as_str())
                && animated
                    .get(entity)
                    .ok()
                    .is_none_or(|(old_id, player)| *old_id != id || player.0 != binding.player)
            {
                commands
                    .entity(entity)
                    .insert((id, AnimatedBy(binding.player)));
            }
            if let Ok(children) = children.get(entity) {
                stack.extend(children.iter());
            }
        }
    }
}

/// Drives native clip transitions for any modular actor, including preloaded battle avatars.
pub fn drive_native_character_animations(
    actors: Query<&CharacterAnimDriver>,
    bodies: Query<(&ChildOf, &CharacterBodyAnimation)>,
    mut players: Query<(
        &mut AnimationPlayer,
        &mut AnimationTransitions,
        &mut BoundAnimationSet,
    )>,
) {
    for (parent, binding) in &bodies {
        let Ok(driver) = actors.get(parent.parent()) else {
            continue;
        };
        let Ok((mut player, mut transitions, mut set)) = players.get_mut(binding.player) else {
            continue;
        };
        let Some((_, clip)) = pick_clip_for_driver(driver, &set.nodes) else {
            continue;
        };
        let playback_speed = match driver.state {
            AnimState::Run | AnimState::CrouchSprint => driver.speed_norm.max(1.05),
            AnimState::Aim if driver.speed_norm > 0.1 => 0.92,
            AnimState::MeleeAttack => driver.clip_speed,
            _ => 1.0,
        };
        let restart = set.restart != driver.restart;
        set.restart = driver.restart;
        if restart && driver.state == AnimState::MeleeAttack
            || set.last_played != Some(clip)
            || transitions.get_main_animation() != Some(clip)
            || (driver.loop_clip && !player.is_playing_animation(clip))
        {
            set.last_played = Some(clip);
            let fade_ms = match driver.state {
                AnimState::Attack
                | AnimState::MeleeAttack
                | AnimState::Reload
                | AnimState::Aim
                | AnimState::EquipWeapon
                | AnimState::JumpStart
                | AnimState::JumpLand => 85,
                _ => 145,
            };
            let active = transitions.play(&mut player, clip, Duration::from_millis(fade_ms));
            active.set_speed(playback_speed);
            if driver.loop_clip {
                active.repeat();
            }
        } else if let Some(active) = player.animation_mut(clip) {
            active.set_speed(playback_speed);
        }
    }
}

/// Applies `SkinColorCfg` `_ChangeColor` tinting (`HeroSkin.SetSkin` + `CharacterSetSkin.SetColor`)
/// to spawned `CharPart_Head`, `CharPart_Gloves`, and `CharPart_Hair` mesh materials.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn apply_character_skin_and_hair_tints(
    mut commands: Commands,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    app_state: Option<Res<State<crate::states::AppState>>>,
    stage_opt: Option<Res<crate::lobby::MainLobbyStageState>>,
    part_roots: Query<(Entity, &CharacterPartTintKind)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mut mesh_mats: Query<(
        Entity,
        &mut MeshMaterial3d<StandardMaterial>,
        Option<&OriginalMaterialBaseColor>,
        Option<&AppliedTintSignature>,
    )>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let in_lobby = app_state
        .as_deref()
        .is_some_and(|s| *s.get() == crate::states::AppState::MainLobby);
    let mut hero_skin = crate::hero_skin::HeroSkin::init_from_profile(&profile, &configs);
    if in_lobby && let Some(ref st) = stage_opt {
        hero_skin.apply_preview(&st.active_char_preview, &configs);
    }
    let skin_tint = if let Some((c1, _, _)) = crate::hero_skin::CharacterSetSkin::resolve_change_color_channels(
        &configs,
        hero_skin.skin_color,
    ) {
        c1
    } else {
        hero_skin.resolve_skin_color(&configs)
    };
    let hair_tint = hero_skin.resolve_hair_color(&configs);
    let cloth_rgb = if in_lobby {
        stage_opt
            .as_deref()
            .and_then(|s| s.active_char_preview.cloth_tint)
    } else {
        None
    };
    let (cloth_sig, cloth_tint) = if let Some([r, g, b]) = cloth_rgb {
        let sig = ((r * 255.0) as i32) << 16 | ((g * 255.0) as i32) << 8 | ((b * 255.0) as i32);
        (sig.max(1), Color::srgb(r, g, b))
    } else {
        (0, Color::WHITE)
    };

    for (root_e, &kind) in &part_roots {
        let mut stack = vec![(root_e, false)];
        while let Some((e, inherited_is_skin)) = stack.pop() {
            if let Ok(n) = names_q.get(e)
                && hero_skin.character_set_skin.is_submesh_hidden(n.as_str())
            {
                commands.entity(e).insert(Visibility::Hidden);
            }
            let is_skin_submesh = inherited_is_skin
                || names_q
                    .get(e)
                    .is_ok_and(|n| n.as_str().to_ascii_lowercase().contains("_skin"));
            let effective_kind = if kind == CharacterPartTintKind::Cloth && is_skin_submesh {
                CharacterPartTintKind::Skin
            } else {
                kind
            };
            let (target_id, tint_col) = match effective_kind {
                CharacterPartTintKind::Skin => (profile.skin_color_id, skin_tint),
                CharacterPartTintKind::Hair => (profile.hair_color_id, hair_tint),
                CharacterPartTintKind::Cloth => (cloth_sig, cloth_tint),
            };
            if let Ok((mesh_e, mut mat_h, orig_opt, sig_opt)) = mesh_mats.get_mut(e)
                && sig_opt.is_none_or(|sig| sig.0 != target_id)
                && let Some(existing_mat) = materials.get(&mat_h.0).cloned()
            {
                let base = orig_opt.map(|o| o.0).unwrap_or(existing_mat.base_color);
                let mut cloned = existing_mat;
                let mixed = if effective_kind == CharacterPartTintKind::Cloth && target_id == 0 {
                    cloned.metallic = 0.05;
                    cloned.perceptual_roughness = 0.65;
                    base
                } else {
                    let b_srgba = base.to_srgba();
                    let t_srgba = tint_col.to_srgba();
                    let weight = if effective_kind == CharacterPartTintKind::Cloth {
                        cloned.metallic = 0.36;
                        cloned.perceptual_roughness = 0.38;
                        0.78
                    } else {
                        0.40
                    };
                    Color::srgba(
                        (b_srgba.red * (1.0 - weight) + t_srgba.red * weight).clamp(0.0, 1.0),
                        (b_srgba.green * (1.0 - weight) + t_srgba.green * weight).clamp(0.0, 1.0),
                        (b_srgba.blue * (1.0 - weight) + t_srgba.blue * weight).clamp(0.0, 1.0),
                        b_srgba.alpha,
                    )
                };
                cloned.base_color = mixed;
                mat_h.0 = materials.add(cloned);
                if orig_opt.is_none() {
                    commands.entity(mesh_e).insert((
                        OriginalMaterialBaseColor(base),
                        AppliedTintSignature(target_id),
                    ));
                } else {
                    commands
                        .entity(mesh_e)
                        .insert(AppliedTintSignature(target_id));
                }
            }
            if let Ok(ch) = children_q.get(e) {
                for child in ch.iter() {
                    stack.push((child, is_skin_submesh));
                }
            }
        }
    }
}

/// Procedural skeletal locomotion & relaxed-stance state attached to modular `Bip001` actor roots.
#[derive(Component, Clone, Debug)]
pub struct CharacterAnimDriver {
    pub state: AnimState,
    pub phase: f32,
    pub speed_norm: f32,
    pub has_weapon: bool,
    pub sex_male: bool,
    pub preferred_clip: Option<String>,
    pub loop_clip: bool,
    /// The speed of a swing's clip.
    pub clip_speed: f32,
    /// A change starts the clip anew, as one swing after another does.
    pub restart: u32,
}

impl Default for CharacterAnimDriver {
    fn default() -> Self {
        Self {
            state: AnimState::Idle,
            phase: 0.0,
            speed_norm: 0.0,
            has_weapon: true,
            sex_male: true,
            preferred_clip: None,
            loop_clip: true,
            clip_speed: 1.0,
            restart: 0,
        }
    }
}

#[derive(Clone, Copy)]
enum BipBoneRole {
    LUpperArm,
    LForearm,
    RUpperArm,
    RForearm,
    LThigh,
    LCalf,
    RThigh,
    RCalf,
    Spine1,
}

fn classify_bip001_bone(name: &str) -> Option<BipBoneRole> {
    match name {
        "Bip001 L UpperArm" => Some(BipBoneRole::LUpperArm),
        "Bip001 L Forearm" | "Bip001 L ForeTwist" => Some(BipBoneRole::LForearm),
        "Bip001 R UpperArm" => Some(BipBoneRole::RUpperArm),
        "Bip001 R Forearm" | "Bip001 R ForeTwist" => Some(BipBoneRole::RForearm),
        "Bip001 L Thigh" => Some(BipBoneRole::LThigh),
        "Bip001 L Calf" => Some(BipBoneRole::LCalf),
        "Bip001 R Thigh" => Some(BipBoneRole::RThigh),
        "Bip001 R Calf" => Some(BipBoneRole::RCalf),
        "Bip001 Spine1" => Some(BipBoneRole::Spine1),
        _ => None,
    }
}

/// Cached rest-pose orientation and geometrically derived swing/tuck axes for one `Bip001` limb bone.
#[derive(Component)]
pub struct Bip001RestPose {
    rest_local: Quat,
    swing_axis_local: Vec3,
    tuck_axis_local: Vec3,
    role: BipBoneRole,
    actor_root: Entity,
}

/// Marker inserted on actor roots driven by baked glTF clip players (e.g., Port Boss) so
/// [`animate_bip001_rigs`] leaves their authored animations untouched.
#[derive(Component)]
pub struct UsesBakedGltfAnim;

/// Procedural bone solver keeping all modular character parts (`clothes`, `gloves`, `shoes`, `hair`)
/// relaxed out of A-pose and animated in lockstep during Idle, Walk, Run, Jump, and Attack.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn animate_bip001_rigs(
    mut commands: Commands,
    time: Res<Time>,
    mut actors_q: Query<
        (Entity, &GlobalTransform, &mut CharacterAnimDriver),
        Without<UsesBakedGltfAnim>,
    >,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    globs_q: Query<&GlobalTransform>,
    unbound_bones_q: Query<
        (&Name, &Transform, &GlobalTransform),
        (Without<Bip001RestPose>, Without<CharacterAnimDriver>),
    >,
    mut driven_bones_q: Query<(&mut Transform, &Bip001RestPose)>,
) {
    let dt = time.delta_secs().min(0.05);

    for (actor_entity, root_gt, mut driver) in &mut actors_q {
        let rate = match driver.state {
            AnimState::Idle
            | AnimState::CrouchIdle
            | AnimState::ProneIdle
            | AnimState::Aim
            | AnimState::InspectWeapon
            | AnimState::DriveVehicle
            | AnimState::Parachute
            | AnimState::Glider => 1.8,
            AnimState::Walk | AnimState::CrouchMove | AnimState::ProneMove | AnimState::Downed => {
                6.8 * driver.speed_norm.max(0.55)
            }
            AnimState::Run | AnimState::CrouchSprint => 10.2 * driver.speed_norm.max(0.75),
            AnimState::Jump
            | AnimState::JumpStart
            | AnimState::JumpLand
            | AnimState::Reload
            | AnimState::Consumable
            | AnimState::EquipWeapon
            | AnimState::Emote => 3.5,
            AnimState::Attack | AnimState::MeleeAttack => 12.0,
            AnimState::Swim | AnimState::SwimIdle | AnimState::UnderwaterSwim => {
                4.8 * driver.speed_norm.max(0.55)
            }
            AnimState::Dead => 0.0,
        };
        driver.phase = (driver.phase + dt * rate) % std::f32::consts::TAU;

        let mut stack = vec![actor_entity];
        let mut descendants = Vec::new();
        let mut has_unbound = false;
        while let Some(e) = stack.pop() {
            descendants.push(e);
            if e != actor_entity
                && let Ok((name, _, _)) = unbound_bones_q.get(e)
                && classify_bip001_bone(name.as_str()).is_some()
            {
                has_unbound = true;
            }
            if let Ok(ch) = children_q.get(e) {
                for c in ch.iter() {
                    stack.push(c);
                }
            }
        }
        if !has_unbound {
            continue;
        }

        let root_rot_inv = root_gt.rotation().inverse();
        let to_root = |pos: Vec3| root_rot_inv * (pos - root_gt.translation());

        let (mut l_thigh, mut r_thigh, mut l_foot, mut l_toe) = (None, None, None, None);
        let (mut l_upper, mut r_upper) = (None, None);

        for &e in &descendants {
            let (Ok(name), Ok(gt)) = (names_q.get(e), globs_q.get(e)) else {
                continue;
            };
            let pos = to_root(gt.translation());
            match name.as_str() {
                "Bip001 L Thigh" if l_thigh.is_none() && (0.30..=1.85).contains(&pos.y) => {
                    l_thigh = Some(pos);
                }
                "Bip001 R Thigh" if r_thigh.is_none() && (0.30..=1.85).contains(&pos.y) => {
                    r_thigh = Some(pos);
                }
                "Bip001 L Foot" if l_foot.is_none() && pos.y.abs() < 0.45 => l_foot = Some(pos),
                "Bip001 L Toe0" if l_toe.is_none() && pos.y.abs() < 0.45 => l_toe = Some(pos),
                "Bip001 L UpperArm" if l_upper.is_none() && (0.30..=1.85).contains(&pos.y) => {
                    l_upper = Some(pos);
                }
                "Bip001 R UpperArm" if r_upper.is_none() && (0.30..=1.85).contains(&pos.y) => {
                    r_upper = Some(pos);
                }
                _ => {}
            }
        }

        // Wait until at least one thigh pair has been propagated into GlobalTransform.
        let Some((lt, rt)) = l_thigh.zip(r_thigh) else {
            continue;
        };
        if (rt - lt).length_squared() < 0.001 {
            continue;
        }

        let right_root = (rt - lt).with_y(0.0).normalize_or(Vec3::X);
        let fwd_root = l_foot
            .zip(l_toe)
            .map(|(f, t)| (t - f).with_y(0.0).normalize_or(Vec3::Z))
            .unwrap_or_else(|| Vec3::Y.cross(right_root).normalize_or(Vec3::Z));
        let swing_axis_root = fwd_root.cross(Vec3::Y).normalize_or(right_root);

        // Shoulder-to-shoulder outward direction never changes when arms rotate, making late-loaded
        // modular glove/shoe GLBs compute the identical tuck axis as the body rig.
        let (l_tuck_axis_root, r_tuck_axis_root) = if let (Some(lu), Some(ru)) = (l_upper, r_upper)
        {
            let left_out = (lu - ru).with_y(0.0).normalize_or(-right_root);
            let lt_ax = left_out.cross(Vec3::NEG_Y).normalize_or(fwd_root);
            let rt_ax = (-left_out).cross(Vec3::NEG_Y).normalize_or(-fwd_root);
            (lt_ax, rt_ax)
        } else {
            (fwd_root, -fwd_root)
        };

        for &e in &descendants {
            if e == actor_entity {
                continue;
            }
            let Ok((name, tf, gt)) = unbound_bones_q.get(e) else {
                continue;
            };
            let Some(role) = classify_bip001_bone(name.as_str()) else {
                continue;
            };
            // Ensure this specific modular part has already propagated its first GlobalTransform!
            let pos = to_root(gt.translation());
            if !(0.25..=1.85).contains(&pos.y) {
                continue;
            }
            let b2r_inv = (root_rot_inv * gt.rotation()).inverse();
            let tuck_root = match role {
                BipBoneRole::LUpperArm => l_tuck_axis_root,
                BipBoneRole::RUpperArm => r_tuck_axis_root,
                _ => fwd_root,
            };
            commands.entity(e).insert(Bip001RestPose {
                rest_local: tf.rotation,
                swing_axis_local: (b2r_inv * swing_axis_root).normalize_or(Vec3::X),
                tuck_axis_local: (b2r_inv * tuck_root).normalize_or(Vec3::Z),
                role,
                actor_root: actor_entity,
            });
        }
    }

    for (mut tf, pose) in &mut driven_bones_q {
        let Ok((_, _, driver)) = actors_q.get(pose.actor_root) else {
            continue;
        };
        let (swing, tuck) = sample_bip_angles(driver, pose.role);
        let swing_q = Quat::from_axis_angle(pose.swing_axis_local, swing);
        let tuck_q = Quat::from_axis_angle(pose.tuck_axis_local, tuck);
        tf.rotation = pose.rest_local * swing_q * tuck_q;
    }
}

fn sample_bip_angles(driver: &CharacterAnimDriver, role: BipBoneRole) -> (f32, f32) {
    let s = driver.phase.sin();
    match driver.state {
        AnimState::Idle
        | AnimState::Aim
        | AnimState::Reload
        | AnimState::Consumable
        | AnimState::InspectWeapon
        | AnimState::EquipWeapon
        | AnimState::DriveVehicle
        | AnimState::Emote => match role {
            BipBoneRole::LUpperArm => (
                if driver.has_weapon {
                    0.34
                } else {
                    0.05 + 0.025 * s
                },
                0.84,
            ),
            BipBoneRole::LForearm => (if driver.has_weapon { 0.62 } else { 0.30 }, 0.0),
            BipBoneRole::RUpperArm => (
                if driver.has_weapon {
                    0.52 + 0.02 * s
                } else {
                    0.05 - 0.025 * s
                },
                0.80,
            ),
            BipBoneRole::RForearm => (if driver.has_weapon { 0.72 } else { 0.28 }, 0.0),
            BipBoneRole::LThigh => (0.04, 0.0),
            BipBoneRole::RThigh => (-0.04, 0.0),
            BipBoneRole::LCalf | BipBoneRole::RCalf => (-0.06, 0.0),
            BipBoneRole::Spine1 => (-0.04 - 0.02 * s, 0.0),
        },
        AnimState::CrouchIdle | AnimState::CrouchMove | AnimState::CrouchSprint => {
            let walk_s = if matches!(driver.state, AnimState::CrouchMove | AnimState::CrouchSprint) {
                0.30 * s
            } else {
                0.0
            };
            match role {
                BipBoneRole::LThigh => (0.65 + walk_s, 0.0),
                BipBoneRole::RThigh => (0.65 - walk_s, 0.0),
                BipBoneRole::LCalf | BipBoneRole::RCalf => (-1.15, 0.0),
                BipBoneRole::LUpperArm => (0.34, 0.72),
                BipBoneRole::RUpperArm => (0.48, 0.72),
                BipBoneRole::LForearm | BipBoneRole::RForearm => (0.62, 0.0),
                BipBoneRole::Spine1 => (-0.28, 0.0),
            }
        }
        AnimState::ProneIdle | AnimState::ProneMove | AnimState::Downed | AnimState::Dead => {
            let crawl_s = if matches!(driver.state, AnimState::ProneMove | AnimState::Downed) {
                0.28 * s
            } else {
                0.0
            };
            match role {
                BipBoneRole::Spine1 => (-0.85, 0.0),
                BipBoneRole::LUpperArm => (0.95 + crawl_s, 0.45),
                BipBoneRole::RUpperArm => (0.95 - crawl_s, 0.45),
                BipBoneRole::LForearm | BipBoneRole::RForearm => (0.55, 0.0),
                BipBoneRole::LThigh => (-0.15 + crawl_s, 0.0),
                BipBoneRole::RThigh => (-0.15 - crawl_s, 0.0),
                BipBoneRole::LCalf | BipBoneRole::RCalf => (-0.18, 0.0),
            }
        }
        AnimState::Walk | AnimState::Run => {
            let amp = if driver.state == AnimState::Run {
                0.56
            } else {
                0.34
            };
            let leg_l = amp * s;
            let leg_r = -amp * s;
            match role {
                BipBoneRole::LThigh => (leg_l, 0.0),
                BipBoneRole::LCalf => (
                    -(leg_l.max(0.0) * 0.55 + (-leg_l).max(0.0) * 0.85) - 0.08,
                    0.0,
                ),
                BipBoneRole::RThigh => (leg_r, 0.0),
                BipBoneRole::RCalf => (
                    -(leg_r.max(0.0) * 0.55 + (-leg_r).max(0.0) * 0.85) - 0.08,
                    0.0,
                ),
                BipBoneRole::LUpperArm => (
                    if driver.has_weapon {
                        0.30 - 0.14 * s
                    } else {
                        -amp * 0.72 * s + 0.06
                    },
                    0.66,
                ),
                BipBoneRole::LForearm => (
                    if driver.has_weapon {
                        0.60
                    } else {
                        0.36 + 0.15 * (-s).max(0.0)
                    },
                    0.0,
                ),
                BipBoneRole::RUpperArm => (
                    if driver.has_weapon {
                        0.48 + 0.06 * s
                    } else {
                        amp * 0.72 * s + 0.06
                    },
                    0.64,
                ),
                BipBoneRole::RForearm => (
                    if driver.has_weapon {
                        0.72
                    } else {
                        0.36 + 0.15 * s.max(0.0)
                    },
                    0.0,
                ),
                BipBoneRole::Spine1 => (
                    if driver.state == AnimState::Run {
                        -0.14
                    } else {
                        -0.06
                    },
                    0.0,
                ),
            }
        }
        AnimState::Jump
        | AnimState::JumpStart
        | AnimState::JumpLand
        | AnimState::Parachute
        | AnimState::Glider => match role {
            BipBoneRole::LUpperArm | BipBoneRole::RUpperArm => (0.42, 0.48),
            BipBoneRole::LForearm | BipBoneRole::RForearm => (0.45, 0.0),
            BipBoneRole::LThigh => (0.36, 0.0),
            BipBoneRole::LCalf => (-0.68, 0.0),
            BipBoneRole::RThigh => (-0.22, 0.0),
            BipBoneRole::RCalf => (-0.36, 0.0),
            BipBoneRole::Spine1 => (-0.10, 0.0),
        },
        AnimState::Attack | AnimState::MeleeAttack => match role {
            BipBoneRole::LUpperArm => (0.32 - 0.15 * s, 0.64),
            BipBoneRole::LForearm => (0.58, 0.0),
            BipBoneRole::RUpperArm => (
                if driver.has_weapon {
                    0.56 + 0.16 * s
                } else {
                    0.84 + 0.52 * s
                },
                0.56,
            ),
            BipBoneRole::RForearm => (
                if driver.has_weapon {
                    0.78 - 0.10 * s
                } else {
                    0.45 + 0.25 * s
                },
                0.0,
            ),
            BipBoneRole::LThigh => (0.14, 0.0),
            BipBoneRole::RThigh => (-0.18, 0.0),
            BipBoneRole::LCalf | BipBoneRole::RCalf => (-0.12, 0.0),
            BipBoneRole::Spine1 => (-0.12 - 0.05 * s, 0.0),
        },
        AnimState::Swim | AnimState::SwimIdle | AnimState::UnderwaterSwim => match role {
            BipBoneRole::LUpperArm => (0.55 + 0.45 * s, 0.42),
            BipBoneRole::RUpperArm => (0.55 - 0.45 * s, 0.42),
            BipBoneRole::LForearm | BipBoneRole::RForearm => (0.48, 0.0),
            BipBoneRole::LThigh => (0.28 * s, 0.0),
            BipBoneRole::RThigh => (-0.28 * s, 0.0),
            BipBoneRole::LCalf | BipBoneRole::RCalf => (-0.24 - 0.14 * s, 0.0),
            BipBoneRole::Spine1 => (0.22, 0.0),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DecodedOcFile, EstablishRoleEntry};

    #[test]
    fn native_presets_resolve_their_starter_clothing_equipment() {
        let manifest: AssetManifest =
            serde_json::from_str(include_str!("../assets/manifest.json")).unwrap();
        let roles: DecodedOcFile<EstablishRoleEntry> =
            serde_json::from_str(include_str!("../assets/config/cfg.EstablishRole.json")).unwrap();
        let equipment: DecodedOcFile<EquipCfgEntry> =
            serde_json::from_str(include_str!("../assets/config/cfg.EquipCfg.json")).unwrap();
        let configs = GameConfigs {
            establish_roles: roles.records,
            equip_cfgs: equipment.records,
            ..default()
        };
        assert_eq!(configs.establish_roles.len(), 16);
        for role in &configs.establish_roles {
            let profile = PlayerProfileSave {
                role_preset_id: role.id,
                sex_male: role.sex,
                body_variant_idx: 7,
                ..default()
            };
            let (prefix, suffix) = if role.sex {
                ("man", "01")
            } else {
                ("woman", "02")
            };
            for (part, selected) in [
                (
                    "clothes",
                    select_character_body_from_profile(&manifest, &configs, &profile),
                ),
                (
                    "trousers",
                    select_preset_equipment(&manifest, &configs, &profile, |r| &r.pants),
                ),
                (
                    "shoes",
                    select_preset_equipment(&manifest, &configs, &profile, |r| &r.shoes),
                ),
                (
                    "glove",
                    select_preset_equipment(&manifest, &configs, &profile, |r| &r.glove),
                ),
            ] {
                assert_eq!(
                    selected.map(|entry| entry.name.as_str()),
                    Some(format!("{prefix}_{part}_chushijuese_{suffix}").as_str()),
                    "preset {} {part}",
                    role.id,
                );
            }
        }
    }

    #[test]
    fn rigid_hair_keeps_bind_alignment_and_follows_the_body_head() {
        let mut app = App::new();
        app.add_systems(Update, bind_rigid_character_hair);
        let actor = app.world_mut().spawn(Transform::IDENTITY).id();
        let body = app
            .world_mut()
            .spawn((
                CharacterBodyGltf {
                    gltf: None,
                    anim_bank: None,
                    label: "body".into(),
                },
                Transform::IDENTITY,
                ChildOf(actor),
            ))
            .id();
        let head_bind =
            Transform::from_xyz(0.03, 1.66, -0.04).with_rotation(Quat::from_rotation_z(0.13));
        let body_head = app
            .world_mut()
            .spawn((Name::new("Bip001 Head"), head_bind, ChildOf(body)))
            .id();
        let hair = app
            .world_mut()
            .spawn((RigidCharacterHair, Transform::IDENTITY, ChildOf(actor)))
            .id();
        app.world_mut()
            .spawn((Name::new("Bip001 Head"), head_bind, ChildOf(hair)));
        let renderer_bind =
            Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
        app.world_mut().spawn((renderer_bind, ChildOf(hair)));
        app.update();
        assert_eq!(
            app.world().get::<ChildOf>(hair).unwrap().parent(),
            body_head
        );
        assert!(app.world().get::<BoundRigidCharacterHair>(hair).is_some());
        let attached = *app.world().get::<Transform>(hair).unwrap();
        let actual = head_bind.to_matrix() * attached.to_matrix() * renderer_bind.to_matrix();
        for (actual, expected) in actual
            .to_cols_array()
            .into_iter()
            .zip(renderer_bind.to_matrix().to_cols_array())
        {
            assert!((actual - expected).abs() < 0.00001);
        }
        let animated_head =
            head_bind.with_translation(head_bind.translation + Vec3::new(0.1, 0.0, 0.2));
        let vertex = Vec3::new(0.02, 0.08, 1.75);
        let before = renderer_bind.to_matrix().transform_point3(vertex);
        let after = (animated_head.to_matrix() * attached.to_matrix() * renderer_bind.to_matrix())
            .transform_point3(vertex);
        assert!(after.abs_diff_eq(before + Vec3::new(0.1, 0.0, 0.2), 0.00001));
        app.update();
        assert_eq!(
            app.world().get::<ChildOf>(hair).unwrap().parent(),
            body_head
        );
    }

    #[test]
    fn male_and_female_pick_distinct_stand_walk_and_run_clips() {
        let dummy = AnimationNodeIndex::new(1);
        let male_nodes: Vec<(String, AnimationNodeIndex)> = [
            "kongshou_zhan_idle01",
            "zhan_run_front01",
            "zhan_rush_front01",
        ]
        .into_iter()
        .map(|s| (s.to_owned(), dummy))
        .collect();
        let female_nodes: Vec<(String, AnimationNodeIndex)> = [
            "kongshou_zhan_idle01",
            "kongshou_zhan_run_front01",
            "kongshou_zhan_rush_front01",
        ]
        .into_iter()
        .map(|s| (s.to_owned(), dummy))
        .collect();

        let (m_walk_idx, _) = pick_clip_for_state_for_sex(AnimState::Walk, true, &male_nodes).unwrap();
        let (m_run_idx, _) = pick_clip_for_state_for_sex(AnimState::Run, true, &male_nodes).unwrap();
        let (f_walk_idx, _) = pick_clip_for_state_for_sex(AnimState::Walk, false, &female_nodes).unwrap();
        let (f_run_idx, _) = pick_clip_for_state_for_sex(AnimState::Run, false, &female_nodes).unwrap();

        assert_eq!(male_nodes[m_walk_idx].0, "zhan_run_front01");
        assert_eq!(male_nodes[m_run_idx].0, "zhan_rush_front01");
        assert_eq!(female_nodes[f_walk_idx].0, "kongshou_zhan_run_front01");
        assert_eq!(female_nodes[f_run_idx].0, "kongshou_zhan_rush_front01");
    }

    // Two loads of one GLB replace its scene, and Bevy then respawns what was spawned from it. The
    // body's animation is bound once, so its player ended up on a despawned skeleton.
    #[test]
    fn a_character_body_scene_is_loaded_only_once() {
        let manifest: AssetManifest =
            serde_json::from_str(include_str!("../assets/manifest.json")).unwrap();
        let body = select_character_body(&manifest, true, 0).unwrap();
        let mut app = App::new();
        app.add_plugins(crate::test_app::headless_plugins());
        app.init_resource::<crate::res_mgr::PinnedCharacterAssets>()
            .add_systems(Update, crate::res_mgr::pin_spawned_character_part_assets);
        app.finish();
        app.cleanup();
        let server = app.world().resource::<AssetServer>().clone();
        // Already loaded, as on the way from the lobby to a battle: a request for the GLB itself
        // made now reads the file again.
        let scene: Handle<WorldAsset> = server.load(format!("{}#Scene0", body.asset_path));
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !server.is_loaded_with_dependencies(scene.id()) {
            assert!(std::time::Instant::now() < deadline, "the body never loaded");
            app.update();
            std::thread::yield_now();
        }
        let mut events = bevy::ecs::message::MessageCursor::<AssetEvent<WorldAsset>>::default();
        events.clear(app.world().resource::<Messages<AssetEvent<WorldAsset>>>());
        let actor = app.world_mut().spawn_empty().id();
        let parts = [
            ("CharPart_Body", CharacterPartTintKind::Cloth, Some(body)),
            ("CharPart_Trousers", CharacterPartTintKind::Cloth, None),
            ("CharPart_Head", CharacterPartTintKind::Skin, None),
            ("CharPart_Gloves", CharacterPartTintKind::Skin, None),
            ("CharPart_Shoes", CharacterPartTintKind::Cloth, None),
            ("CharPart_Hair", CharacterPartTintKind::Hair, None),
        ];
        app.world_mut()
            .commands()
            .entity(actor)
            .with_children(|parent| spawn_character_parts(parent, &server, parts, true));

        // A second read would be over well within this time.
        let settle = std::time::Instant::now() + Duration::from_secs(3);
        let mut replaced = 0;
        while std::time::Instant::now() < settle {
            app.update();
            replaced += events
                .read(app.world().resource::<Messages<AssetEvent<WorldAsset>>>())
                .filter(|event| matches!(event, AssetEvent::Modified { .. }))
                .count();
            std::thread::yield_now();
        }
        assert_eq!(replaced, 0, "the body scene was replaced after it loaded");
    }

    // Without the shared bank the body's own clips are wanted, so its scene comes from that request.
    #[test]
    fn without_the_bank_a_body_is_loaded_only_once_and_stays_bound() {
        let manifest: AssetManifest =
            serde_json::from_str(include_str!("../assets/manifest.json")).unwrap();
        let body = select_character_body(&manifest, true, 0).unwrap();
        let mut app = App::new();
        app.add_plugins(crate::test_app::headless_plugins());
        app.init_resource::<GameConfigs>()
            .add_plugins(crate::res_mgr::ResMgrPlugin)
            .add_systems(Update, bind_native_character_animations);
        app.finish();
        app.cleanup();
        let server = app.world().resource::<AssetServer>().clone();
        let mut events = bevy::ecs::message::MessageCursor::<AssetEvent<WorldAsset>>::default();
        // Twice, as from one battle to the next: the second actor comes after the first is gone.
        for round in 0..2 {
            let actor = app.world_mut().spawn(CharacterAnimDriver::default()).id();
            let parts = [
                ("CharPart_Body", CharacterPartTintKind::Cloth, Some(body)),
                ("CharPart_Trousers", CharacterPartTintKind::Cloth, None),
                ("CharPart_Head", CharacterPartTintKind::Skin, None),
                ("CharPart_Gloves", CharacterPartTintKind::Skin, None),
                ("CharPart_Shoes", CharacterPartTintKind::Cloth, None),
                ("CharPart_Hair", CharacterPartTintKind::Hair, None),
            ];
            app.world_mut()
                .commands()
                .entity(actor)
                .with_children(|parent| spawn_character_parts(parent, &server, parts, false));

            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            let mut bound = app.world_mut().query::<&CharacterBodyAnimation>();
            // A second read would be over well within this time after the body is bound.
            let mut settle = None;
            let mut replaced = 0;
            while settle.is_none_or(|until| std::time::Instant::now() < until) {
                assert!(std::time::Instant::now() < deadline, "round {round}: the body was never bound");
                app.update();
                std::thread::yield_now();
                replaced += events
                    .read(app.world().resource::<Messages<AssetEvent<WorldAsset>>>())
                    .filter(|event| matches!(event, AssetEvent::Modified { .. }))
                    .count();
                if settle.is_none() && bound.iter(app.world()).next().is_some() {
                    settle = Some(std::time::Instant::now() + Duration::from_secs(3));
                }
            }
            assert_eq!(replaced, 0, "round {round}: the body scene was replaced after it loaded");
            let player = bound.single(app.world()).unwrap().player;
            assert!(
                app.world().get::<BoundAnimationSet>(player).is_some(),
                "round {round}: the bound skeleton is gone"
            );
            let pinned = app.world().resource::<crate::res_mgr::PinnedCharacterAssets>();
            assert!(
                pinned.handles.contains_key(body.asset_path.as_str()),
                "round {round}: the body scene is not pinned"
            );
            app.world_mut().despawn(actor);
            for _ in 0..10 {
                app.update();
            }
        }
    }

    #[test]
    fn showcase_stands_a_socket_framed_gun_up_and_leaves_other_models_alone() {
        let turn = weapon_showcase_rotation("models/wq_m4_1.glb");
        assert!((turn * Vec3::Z).abs_diff_eq(Vec3::Y, 1e-6), "the sight points up");
        assert!((turn * Vec3::X).abs_diff_eq(Vec3::X, 1e-6), "the barrel stays");
        assert_eq!(weapon_showcase_rotation("models/hanma.glb"), Quat::IDENTITY);
        assert_eq!(weapon_showcase_rotation("models/wq_mg4_1.glb"), Quat::IDENTITY);
    }

    // A profile keeps its weapon as an index into `manifest.props`, so a new entry goes at the end:
    // one put in the middle moves every later weapon under the saved indices.
    #[test]
    fn saved_weapon_indices_keep_their_props() {
        let manifest: AssetManifest =
            serde_json::from_str(include_str!("../assets/manifest.json")).unwrap();
        for (index, name) in [
            (4, "wq_m4_1"),
            (18, "component_fadianji"),
            (26, "wq_jianzaochui"),
            (28, "wq_tiechui_10001"),
            (53, "wq_aug_1_10001"),
            (54, "component_danrenchuang"),
            (55, "component_shuidai_10001"),
        ] {
            assert_eq!(manifest.props[index].name, name, "props[{index}]");
        }
    }

    // What the code that places the bag and the bed has to know of their GLBs: the node already
    // lays the mesh on its base, and the bed's node carries a scale its metre vertices do not want.
    #[test]
    fn bag_and_bed_nodes_turn_their_meshes_and_only_the_bed_node_is_scaled() {
        for (glb, scale, height) in [
            (&include_bytes!("../assets/models/component_shuidai_10001.glb")[..], 1.0_f32, 0.283_f32),
            (&include_bytes!("../assets/models/component_danrenchuang.glb")[..], 100.0, 1.012),
        ] {
            let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + length]).unwrap();
            let read = |value: &serde_json::Value| -> Vec<f32> {
                let values = value.as_array().unwrap().iter();
                values.map(|v| v.as_f64().unwrap() as f32).collect()
            };
            let node = &json["nodes"][0];
            assert_eq!(read(&node["scale"]), [scale; 3]);
            let turn = Quat::from_slice(&read(&node["rotation"]));
            let position = &json["meshes"][0]["primitives"][0]["attributes"]["POSITION"];
            let accessor = &json["accessors"][position.as_u64().unwrap() as usize];
            let a = turn * Vec3::from_slice(&read(&accessor["min"]));
            let b = turn * Vec3::from_slice(&read(&accessor["max"]));
            let (low, high) = (a.min(b), a.max(b));
            assert!(low.y.abs() < 0.01 && (high.y - height).abs() < 0.01, "{low} {high}");
            assert!((2.0..3.0).contains(&(high.x - low.x)), "the vertices are metres");
        }
    }

    #[test]
    fn find_hand_socket_prefers_wuqi_guadian_and_waits_for_charpart_body() {
        let mut world = World::default();
        let root = world.spawn(Name::new("ActorRoot")).id();
        let head_part = world.spawn((Name::new("CharPart_Head"), ChildOf(root))).id();
        let head_bone = world.spawn((Name::new("Bip001 R Hand"), ChildOf(head_part))).id();
        let body_part = world.spawn((Name::new("CharPart_Body"), ChildOf(root))).id();

        let mut sys = IntoSystem::into_system(
            move |ch: Query<&Children>, nm: Query<&Name>| -> Option<Entity> {
                find_hand_socket_entity(root, &ch, &nm)
            },
        );
        sys.initialize(&mut world);
        // Body exists with no skeleton yet: must wait instead of latching onto CharPart_Head!
        assert_eq!(sys.run((), &mut world).unwrap(), None);
        let _ = head_bone;

        let spine = world.spawn((Name::new("Bip001 Spine2"), ChildOf(body_part))).id();
        let holster = world.spawn((Name::new("wuqi_guadian002"), ChildOf(spine))).id();
        let r_hand = world.spawn((Name::new("Bip001 R Hand"), ChildOf(spine))).id();
        let hand_socket = world.spawn((Name::new("wuqi_guadian"), ChildOf(r_hand))).id();
        let mounted = world
            .spawn((Name::new("OtherWeapon_wq_m4_1"), ChildOf(hand_socket)))
            .id();
        let _nested = world.spawn((Name::new("wuqi_guadian"), ChildOf(mounted))).id();
        let _ = holster;

        assert_eq!(sys.run((), &mut world).unwrap(), Some(hand_socket));
    }

    #[test]
    fn retarget_rebinds_sibling_skinned_mesh_joints_to_body_skeleton() {
        let mut app = App::new();
        let player_e = app.world_mut().spawn_empty().id();
        let actor = app.world_mut().spawn(Name::new("ActorRoot")).id();
        let body = app.world_mut().spawn((Name::new("CharPart_Body"), ChildOf(actor))).id();
        let body_pelvis = app.world_mut().spawn((Name::new("Bip001 Pelvis"), ChildOf(body))).id();
        let body_head = app.world_mut().spawn((Name::new("Bip001 Head"), ChildOf(body))).id();

        let head_part = app.world_mut().spawn((Name::new("CharPart_Head"), ChildOf(actor))).id();
        let head_pelvis = app.world_mut().spawn((Name::new("Bip001 Pelvis"), ChildOf(head_part))).id();
        let head_head = app.world_mut().spawn((Name::new("Bip001 Head"), ChildOf(head_part))).id();
        let head_mesh = app
            .world_mut()
            .spawn((
                Name::new("HeadMesh"),
                bevy::mesh::skinning::SkinnedMesh {
                    inverse_bindposes: Handle::default(),
                    joints: vec![head_pelvis, head_head],
                },
                ChildOf(head_part),
            ))
            .id();

        let mut targets = HashMap::new();
        targets.insert(
            "Bip001 Pelvis".to_owned(),
            bevy::animation::AnimationTargetId::from_name(&Name::new("Bip001 Pelvis")),
        );
        targets.insert(
            "Bip001 Head".to_owned(),
            bevy::animation::AnimationTargetId::from_name(&Name::new("Bip001 Head")),
        );
        let mut bones = HashMap::new();
        bones.insert("Bip001 Pelvis".to_owned(), body_pelvis);
        bones.insert("Bip001 Head".to_owned(), body_head);
        app.world_mut().entity_mut(body).insert(CharacterBodyAnimation {
            player: player_e,
            targets,
            bones,
        });

        app.add_systems(Update, retarget_native_character_parts);
        app.update();

        let rebound = app
            .world()
            .get::<bevy::mesh::skinning::SkinnedMesh>(head_mesh)
            .unwrap();
        assert_eq!(rebound.joints, vec![body_pelvis, body_head]);
        app.world_mut().clear_trackers();
        app.update();
        assert!(!app.world().entity(head_mesh).get_ref::<bevy::mesh::skinning::SkinnedMesh>().unwrap().is_changed());
        assert!(
            app.world()
                .get::<bevy::camera::visibility::NoFrustumCulling>(head_mesh)
                .is_some()
        );
    }

    #[test]
    fn find_named_descendant_skips_mounted_weapons_and_reparented_rigid_hair() {
        use bevy::ecs::system::RunSystemOnce;
        let mut app = App::new();
        let body = app.world_mut().spawn(Name::new("CharPart_Body")).id();
        let body_head = app
            .world_mut()
            .spawn((Name::new("Bip001 Head"), ChildOf(body)))
            .id();
        let body_socket = app
            .world_mut()
            .spawn((Name::new("wuqi_guadian"), ChildOf(body)))
            .id();
        let hair = app
            .world_mut()
            .spawn((Name::new("CharPart_Hair"), ChildOf(body_head)))
            .id();
        let _hair_pelvis = app
            .world_mut()
            .spawn((Name::new("Bip001 Pelvis"), ChildOf(hair)))
            .id();
        let weapon = app
            .world_mut()
            .spawn((Name::new("InGameWeapon_wq_m4_1"), ChildOf(body_socket)))
            .id();
        let _weapon_bone = app
            .world_mut()
            .spawn((Name::new("Bone001"), ChildOf(weapon)))
            .id();

        let found = app
            .world_mut()
            .run_system_once(
                move |children: Query<&Children>,
                      names: Query<&Name>|
                      -> (Option<Entity>, Option<Entity>, Option<Entity>) {
                    (
                        find_named_descendant(body, "Bip001 Head", &children, &names),
                        find_named_descendant(body, "Bip001 Pelvis", &children, &names),
                        find_named_descendant(body, "Bone001", &children, &names),
                    )
                },
            )
            .unwrap();
        assert_eq!(found.0, Some(body_head));
        assert_eq!(found.1, None);
        assert_eq!(found.2, None);
    }

    #[test]
    fn role_animation_bank_covers_all_male_female_weapons_vehicles_and_59_emotes() {
        let root = crate::config::resolve_assets_root();
        let glb_path = root.join(ROLE_ANIMATION_BANK_PATH);
        let bytes = std::fs::read(&glb_path).expect("models/role_animations.glb must exist");
        let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let gltf: serde_json::Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();

        let root_idx = gltf["scenes"][0]["nodes"][0].as_u64().unwrap() as usize;
        assert_eq!(gltf["nodes"][root_idx]["name"].as_str(), Some(ROLE_ANIMATION_ROOT_NAME));

        let dummy = AnimationNodeIndex::new(1);
        let nodes: Vec<(String, AnimationNodeIndex)> = gltf["animations"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["name"].as_str().map(|s| (s.to_owned(), dummy)))
            .collect();
        assert!(
            nodes.len() >= 1140,
            "expected >= 1140 clips in role_animations.glb, got {}",
            nodes.len()
        );

        let actions: DecodedOcFile<crate::config::ActionCfgEntry> = serde_json::from_str(
            &std::fs::read_to_string(root.join("config/cfg.ActionCfg.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(actions.records.len(), 64);
        for act in &actions.records {
            assert_eq!(
                find_clip_by_name_or_path(&act.path, &nodes).is_none(),
                EMOTES_WITHOUT_CLIP.contains(&act.id),
                "ActionCfg {} (`{}`) in role_animations.glb",
                act.id,
                act.path
            );
        }

        for sex_male in [true, false] {
            for state in [
                AnimState::Idle,
                AnimState::Walk,
                AnimState::Run,
                AnimState::Jump,
                AnimState::JumpStart,
                AnimState::JumpLand,
                AnimState::Attack,
                AnimState::Swim,
                AnimState::SwimIdle,
                AnimState::UnderwaterSwim,
                AnimState::CrouchIdle,
                AnimState::CrouchMove,
                AnimState::CrouchSprint,
                AnimState::ProneIdle,
                AnimState::ProneMove,
                AnimState::Aim,
                AnimState::Reload,
                AnimState::MeleeAttack,
                AnimState::Consumable,
                AnimState::InspectWeapon,
                AnimState::EquipWeapon,
                AnimState::DriveVehicle,
                AnimState::Parachute,
                AnimState::Glider,
                AnimState::Downed,
                AnimState::Emote,
                AnimState::Dead,
            ] {
                assert!(
                    pick_clip_for_state_for_sex(state, sex_male, &nodes).is_some(),
                    "missing state {:?} for sex_male={sex_male}",
                    state
                );
            }
        }
    }
}
