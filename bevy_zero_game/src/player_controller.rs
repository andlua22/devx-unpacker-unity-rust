//! `BasePlayerController` (shared base component), `PlayerController` (local hero posture/ADS/recoil
//! controller), and `OtherPlayerController` (AOI-scaled modular 3D remote peer & bot animator)
//! mirroring the original APK hierarchy in pure Bevy `0.20.1`.

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::actor_rig::{
    AnimState, CharacterAnimDriver, UsesBakedGltfAnim, find_hand_socket_entity, select_weapon_prop,
    spawn_modular_character,
};
use crate::config::{AssetManifest, CloseWeaponEntry, GameConfigs, GunCfgEntry};
use crate::ingame::{ArenaSharedAssets, LocalArenaAvatar};
use crate::net::protocol::{
    NetPlayerState, PLAYER_ANIM_AIM_IDLE, PLAYER_ANIM_CROUCH_IDLE, PLAYER_ANIM_CROUCH_MOVE,
    PLAYER_ANIM_DEAD, PLAYER_ANIM_IDLE, PLAYER_ANIM_JUMP, PLAYER_ANIM_MELEE_ATTACK,
    PLAYER_ANIM_PRONE_IDLE, PLAYER_ANIM_PRONE_MOVE, PLAYER_ANIM_RELOAD, PLAYER_ANIM_RUN,
    PLAYER_ANIM_SHOOT, PLAYER_ANIM_SWIM_IDLE, PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM,
    PLAYER_ANIM_WALK,
};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::{HotbarItem, SurvivalSessionState};
use crate::weapons::{ActiveGunController, BulletMgr};
use crate::world_physics::{WATER_SWIM_DEPTH, water_depth_at};

const FULL_RIG_RADIUS: f32 = 72.0;
const MAX_FULL_RIG_PEERS: usize = 16;

/// Registers `PlayerController` input/posture driving and modular `OtherPlayerController` sync.
pub struct PlayerControllerPlugin;

impl Plugin for PlayerControllerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                update_local_player_controller_system,
                sync_other_player_controllers_system,
                ApplyDeferred,
                sync_other_player_weapons_system,
            )
                .chain()
                .in_set(crate::ingame::InGameSimSet::PlayerControl)
                .run_if(in_state(AppState::InGame)),
        );
    }
}

/// Locomotion/posture layer matching `BasePlayerController` stances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerPosture {
    #[default]
    Stand,
    Crouch,
    Prone,
    Swim,
    Underwater,
}

/// Active held weapon category driving clip & spread selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeaponStance {
    #[default]
    Unarmed,
    Rifle,
    Shotgun,
    Smg,
    MachineGun,
    Sniper,
    Launcher,
    Pistol,
    Melee,
}

impl WeaponStance {
    pub fn from_gun_cfg(cfg: &GunCfgEntry) -> Self {
        match cfg.gun_type {
            1 => Self::Pistol,
            2 | 11 => Self::Smg,
            3 => Self::Sniper,
            4 => Self::Shotgun,
            6 => Self::MachineGun,
            8 => Self::Launcher,
            _ => Self::Rifle,
        }
    }

    pub fn is_gun(self) -> bool {
        !matches!(self, Self::Unarmed | Self::Melee)
    }
}

/// Body-part hit zone matching `BasePlayerController.InitBodyColliderRadius` damage scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyPart {
    Head,
    Torso,
    Limb,
}

impl BodyPart {
    pub fn damage_multiplier(self) -> f32 {
        match self {
            Self::Head => 2.0,
            Self::Torso => 1.0,
            Self::Limb => 0.75,
        }
    }
}

/// Shared base state component attached to both the local [`PlayerController`] and every
/// replicated [`OtherPlayerController`] entity.
#[allow(dead_code)]
#[derive(Component, Debug, Clone)]
pub struct BasePlayerController {
    pub player_id: u16,
    pub posture: PlayerPosture,
    pub stance: WeaponStance,
    pub move_xz: Vec2,
    pub sprinting: bool,
    pub grounded: bool,
    pub aiming: bool,
    pub firing: bool,
    pub reloading: bool,
    pub melee_attacking: bool,
    pub in_vehicle: bool,
    pub hp: u16,
    pub max_hp: u16,
    pub shield: i32,
    pub ep: i32,
    pub hit_flash_secs: f32,
}

impl Default for BasePlayerController {
    fn default() -> Self {
        Self {
            player_id: 0,
            posture: PlayerPosture::Stand,
            stance: WeaponStance::Unarmed,
            move_xz: Vec2::ZERO,
            sprinting: false,
            grounded: true,
            aiming: false,
            firing: false,
            reloading: false,
            melee_attacking: false,
            in_vehicle: false,
            hp: 100,
            max_hp: 100,
            shield: 0,
            ep: 100,
            hit_flash_secs: 0.0,
        }
    }
}

impl BasePlayerController {
    pub fn new_local(player_id: u16) -> Self {
        Self {
            player_id,
            stance: WeaponStance::Rifle,
            ..default()
        }
    }

    /// Evaluates hitbox zone (`Head` 2.0x, `Torso` 1.0x, `Limb` 0.75x) from hit height relative
    /// to target base `pos.y` and standing collider height.
    pub fn body_part_damage_multiplier(hit_y_rel: f32, target_height: f32) -> (BodyPart, f32) {
        let h = target_height.max(1.0);
        let frac = hit_y_rel / h;
        let part = if frac >= 0.74 {
            BodyPart::Head
        } else if frac >= 0.36 {
            BodyPart::Torso
        } else {
            BodyPart::Limb
        };
        (part, part.damage_multiplier())
    }

    /// Encodes the canonical wire animation byte matching `PLAYER_ANIM_*`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_net_anim_state(&self) -> u8 {
        let moving = self.move_xz.length_squared() > 0.04;
        if self.hp == 0 {
            PLAYER_ANIM_DEAD
        } else if self.firing {
            if self.melee_attacking || self.stance == WeaponStance::Melee {
                PLAYER_ANIM_MELEE_ATTACK
            } else {
                PLAYER_ANIM_SHOOT
            }
        } else if self.reloading {
            PLAYER_ANIM_RELOAD
        } else {
            match self.posture {
                PlayerPosture::Underwater => PLAYER_ANIM_UNDERWATER_SWIM,
                PlayerPosture::Swim => {
                    if moving {
                        PLAYER_ANIM_SWIM_MOVE
                    } else {
                        PLAYER_ANIM_SWIM_IDLE
                    }
                }
                PlayerPosture::Prone => {
                    if moving {
                        PLAYER_ANIM_PRONE_MOVE
                    } else {
                        PLAYER_ANIM_PRONE_IDLE
                    }
                }
                PlayerPosture::Crouch => {
                    if moving {
                        PLAYER_ANIM_CROUCH_MOVE
                    } else {
                        PLAYER_ANIM_CROUCH_IDLE
                    }
                }
                PlayerPosture::Stand => {
                    if !self.grounded {
                        PLAYER_ANIM_JUMP
                    } else if self.aiming && !moving {
                        PLAYER_ANIM_AIM_IDLE
                    } else if moving {
                        if self.sprinting {
                            PLAYER_ANIM_RUN
                        } else {
                            PLAYER_ANIM_WALK
                        }
                    } else {
                        PLAYER_ANIM_IDLE
                    }
                }
            }
        }
    }

    /// Decodes a replicated [`NetPlayerState`] packet into `BasePlayerController` fields for remote peers.
    pub fn apply_from_net_state(&mut self, net: &NetPlayerState, prev_pos: Vec3, dt: f32) {
        let next_pos = Vec3::from_array(net.pos);
        let vel_xz = Vec2::new(next_pos.x - prev_pos.x, next_pos.z - prev_pos.z) / dt.max(0.01);
        let speed = vel_xz.length();
        self.move_xz = if speed > 0.25 {
            vel_xz.normalize_or_zero()
        } else {
            Vec2::ZERO
        };
        self.sprinting = speed > 6.5 || net.anim_state == PLAYER_ANIM_RUN;
        self.in_vehicle = (net.flags & NetPlayerState::FLAG_IN_VEHICLE) != 0;
        self.aiming = (net.flags & NetPlayerState::FLAG_AIMING) != 0
            || matches!(
                net.anim_state,
                PLAYER_ANIM_AIM_IDLE | PLAYER_ANIM_SHOOT
            );
        self.reloading = (net.flags & NetPlayerState::FLAG_RELOADING) != 0
            || net.anim_state == PLAYER_ANIM_RELOAD;
        let has_gun = (net.flags & NetPlayerState::FLAG_HAS_GUN) != 0;
        if has_gun {
            if !self.stance.is_gun() {
                self.stance = WeaponStance::Rifle;
            }
        } else if self.stance.is_gun() {
            self.stance = WeaponStance::Unarmed;
        }
        self.firing = matches!(
            net.anim_state,
            PLAYER_ANIM_SHOOT | PLAYER_ANIM_MELEE_ATTACK
        );
        self.melee_attacking = net.anim_state == PLAYER_ANIM_MELEE_ATTACK;
        self.grounded = net.anim_state != PLAYER_ANIM_JUMP;
        self.hp = if net.anim_state == PLAYER_ANIM_DEAD {
            0
        } else {
            100
        };
        self.posture = if (net.flags & NetPlayerState::FLAG_PRONE) != 0
            || matches!(net.anim_state, PLAYER_ANIM_PRONE_IDLE | PLAYER_ANIM_PRONE_MOVE)
        {
            PlayerPosture::Prone
        } else if (net.flags & NetPlayerState::FLAG_CROUCH) != 0
            || matches!(
                net.anim_state,
                PLAYER_ANIM_CROUCH_IDLE | PLAYER_ANIM_CROUCH_MOVE
            )
        {
            PlayerPosture::Crouch
        } else if net.anim_state == PLAYER_ANIM_UNDERWATER_SWIM {
            PlayerPosture::Underwater
        } else if matches!(
            net.anim_state,
            PLAYER_ANIM_SWIM_IDLE | PLAYER_ANIM_SWIM_MOVE
        ) || water_depth_at(next_pos) > WATER_SWIM_DEPTH
        {
            PlayerPosture::Swim
        } else {
            PlayerPosture::Stand
        };
    }

    /// Maps current posture, weapon stance, and active config entries into `(AnimState, preferred_clip, loop)`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn resolve_preferred_clip(
        &self,
        gun_opt: Option<&GunCfgEntry>,
        close_opt: Option<&CloseWeaponEntry>,
    ) -> (AnimState, Option<String>, bool) {
        self.resolve_preferred_clip_for_sex(true, gun_opt, close_opt)
    }

    /// Sex-aware clip selection separating Male (`zhan_run_*`/`zhan_rush_*`) vs Female
    /// (`kongshou_zhan_run_*`/`kongshou_zhan_rush_*`) Stand locomotion clips.
    pub fn resolve_preferred_clip_for_sex(
        &self,
        sex_male: bool,
        gun_opt: Option<&GunCfgEntry>,
        close_opt: Option<&CloseWeaponEntry>,
    ) -> (AnimState, Option<String>, bool) {
        let moving = self.move_xz.length_squared() > 0.04;
        if self.hp == 0 {
            return (AnimState::Dead, None, false);
        }
        if self.reloading {
            let clip = gun_opt
                .and_then(|g| {
                    let s = if self.posture == PlayerPosture::Prone {
                        g.change_bullet_pa.as_str()
                    } else {
                        g.change_bullet_zhan.as_str()
                    };
                    (!s.is_empty()).then(|| s.to_owned())
                })
                .or_else(|| Some("AKM_hengwo_zhan_huandan01".to_owned()));
            return (AnimState::Reload, clip, true);
        }
        if self.melee_attacking {
            let clip = close_opt
                .and_then(|c| (!c.stand_attack_aim.is_empty()).then(|| c.stand_attack_aim.clone()))
                .or_else(|| Some("shuangshouchui_zhan_attack01".to_owned()));
            return (AnimState::MeleeAttack, clip, true);
        }
        if self.firing {
            if self.stance == WeaponStance::Melee {
                return (
                    AnimState::MeleeAttack,
                    Some("shuangshouchui_zhan_attack01".to_owned()),
                    true,
                );
            }
            let clip = gun_opt
                .and_then(|g| {
                    let s = match self.posture {
                        PlayerPosture::Prone => g.shoot_pa.as_str(),
                        PlayerPosture::Crouch => g.shoot_dun.as_str(),
                        _ => g.shoot_zhan.as_str(),
                    };
                    (!s.is_empty()).then(|| s.to_owned())
                })
                .or_else(|| Some("wq_bq_1_zhan_miaozhun_attack01".to_owned()));
            return (AnimState::Attack, clip, true);
        }

        match self.posture {
            PlayerPosture::Underwater => (
                AnimState::UnderwaterSwim,
                Some("tongyong@kongshou_shuixia_swim_front01".to_owned()),
                true,
            ),
            PlayerPosture::Swim => {
                if moving {
                    (AnimState::Swim, Some("kongshou_swim_rush01".to_owned()), true)
                } else {
                    (
                        AnimState::SwimIdle,
                        Some("kongshou_swim_idle01".to_owned()),
                        true,
                    )
                }
            }
            PlayerPosture::Prone => {
                if moving {
                    (
                        AnimState::ProneMove,
                        Some("pa_walk_front01".to_owned()),
                        true,
                    )
                } else if self.aiming && self.stance.is_gun() {
                    let clip = gun_opt
                        .and_then(|g| (!g.aim_pa.is_empty()).then(|| g.aim_pa.clone()))
                        .or_else(|| Some("jujiqiang_pa_miaozhun_stand01".to_owned()));
                    (AnimState::Aim, clip, true)
                } else {
                    (AnimState::ProneIdle, Some("kongshou_lie_idle".to_owned()), true)
                }
            }
            PlayerPosture::Crouch => {
                if moving {
                    (
                        AnimState::CrouchMove,
                        Some("dun_run_front01".to_owned()),
                        true,
                    )
                } else if self.aiming && self.stance.is_gun() {
                    let clip = gun_opt
                        .and_then(|g| (!g.aim_dun.is_empty()).then(|| g.aim_dun.clone()))
                        .or_else(|| Some("jujiqiang_dun_miaozhun_stand01".to_owned()));
                    (AnimState::Aim, clip, true)
                } else {
                    (
                        AnimState::CrouchIdle,
                        Some("kongshou_dun_stand01".to_owned()),
                        true,
                    )
                }
            }
            PlayerPosture::Stand => {
                if !self.grounded {
                    return (
                        AnimState::Jump,
                        Some("kongshou_zhan_jump_idle02".to_owned()),
                        true,
                    );
                }
                if moving {
                    if self.aiming && self.stance.is_gun() {
                        // Keep upper-body shouldered aiming clip active while strafing/walking in ADS
                        // so aiming never reverts to lowered-weapon sprint!
                        return (AnimState::Aim, self.resolve_stand_aim_clip(gun_opt), true);
                    }
                    if self.sprinting {
                        let clip = if self.stance.is_gun() {
                            Some("jujiqiang_zhan_rush_front01".to_owned())
                        } else if self.stance == WeaponStance::Melee {
                            Some("dao_zhan_rush_front01".to_owned())
                        } else if sex_male {
                            Some("zhan_rush_front01".to_owned())
                        } else {
                            Some("kongshou_zhan_rush_front01".to_owned())
                        };
                        return (AnimState::Run, clip, true);
                    }
                    let clip = if sex_male {
                        if self.move_xz.y < -0.5 {
                            Some("zhan_run_back02".to_owned())
                        } else if self.move_xz.x.abs() > 0.65 && self.move_xz.y.abs() < 0.45 {
                            if self.move_xz.x < 0.0 {
                                Some("zhan_run_left01".to_owned())
                            } else {
                                Some("zhan_run_right01".to_owned())
                            }
                        } else {
                            Some("zhan_run_front01".to_owned())
                        }
                    } else if self.move_xz.y < -0.5 {
                        Some("kongshou_zhan_run_back02".to_owned())
                    } else if self.move_xz.x.abs() > 0.65 && self.move_xz.y.abs() < 0.45 {
                        if self.move_xz.x < 0.0 {
                            Some("kongshou_zhan_run_left01".to_owned())
                        } else {
                            Some("kongshou_zhan_run_right01".to_owned())
                        }
                    } else {
                        Some("kongshou_zhan_run_front01".to_owned())
                    };
                    return (AnimState::Walk, clip, true);
                }
                if self.stance.is_gun() && self.aiming {
                    (AnimState::Aim, self.resolve_stand_aim_clip(gun_opt), true)
                } else {
                    let relaxed = if sex_male {
                        "zhan_stand01"
                    } else {
                        "kongshou_zhan_idle01"
                    };
                    (AnimState::Idle, Some(relaxed.to_owned()), true)
                }
            }
        }
    }

    fn resolve_stand_aim_clip(&self, gun_opt: Option<&GunCfgEntry>) -> Option<String> {
        let fallback = match self.stance {
            WeaponStance::Pistol => "shouqiang_zhan_miaozhun_stand01",
            WeaponStance::Shotgun => "wq_sdq_2_zhan_miaozhun_stand01",
            WeaponStance::MachineGun => "MG4_zhan_miaozhun_stand01",
            WeaponStance::Launcher => "huojiantong_zhan_miaozhun_stand01",
            _ => "wq_m4_1_zhan_miaozhun_stand01",
        };
        let chosen = gun_opt
            .map(|g| g.aim_zhan.as_str())
            .filter(|s| {
                !s.is_empty()
                    && !s.contains("wq_cfq_1")
                    && !s.contains("QBZ97")
                    && !s.contains("wq_zjq_")
            })
            .unwrap_or(fallback);
        Some(chosen.to_owned())
    }
}

/// Local hero controller attached to [`LocalArenaAvatar`] (`PlayerController.cs` parity).
#[derive(Component, Debug, Default)]
pub struct PlayerController {
    pub crouch_toggled: bool,
    pub prone_toggled: bool,
    pub aiming: bool,
    pub scope_toggled: bool,
    pub prev_aiming: bool,
    pub reloading: bool,
    pub ads_blend: f32,
    pub recoil_pitch: f32,
    pub recoil_yaw: f32,
    pub melee_flash_secs: f32,
    pub firing_hold_secs: f32,
    pub smoke_aim_override: Option<(bool, bool)>,
}

impl PlayerController {
    pub fn apply_recoil_impulse(&mut self, up_deg: f32, horiz_deg: f32) {
        self.recoil_pitch = (self.recoil_pitch + up_deg.to_radians()).min(0.24);
        self.recoil_yaw = (self.recoil_yaw + horiz_deg.to_radians()).clamp(-0.18, 0.18);
    }

    #[allow(dead_code)]
    pub fn posture_label(&self, base: &BasePlayerController) -> &'static str {
        if base.reloading {
            "RELOAD"
        } else if self.aiming {
            "AIM"
        } else {
            match base.posture {
                PlayerPosture::Stand => "STAND",
                PlayerPosture::Crouch => "CROUCH",
                PlayerPosture::Prone => "PRONE",
                PlayerPosture::Swim => "SWIM",
                PlayerPosture::Underwater => "DIVE",
            }
        }
    }
}

/// Replication LOD for remote [`OtherPlayerController`] entities (`16` modular rigs within `72m`,
/// low-cost capsule proxies beyond).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtherPlayerLod {
    FullRig,
    LowProxy,
}

/// Remote peer / bot controller attached to every visible peer entity (`OtherPlayerController.cs` parity).
#[derive(Component, Debug, Clone)]
pub struct OtherPlayerController {
    pub player_id: u16,
    pub lod: OtherPlayerLod,
    pub sex_male: bool,
    pub last_pos: Vec3,
    pub prev_net_pos: Vec3,
    pub move_hold_secs: f32,
    pub shoot_vfx_cd: f32,
}

#[derive(Component)]
pub(crate) struct OtherPlayerWeaponMount;

/// Selects [`OtherPlayerLod::FullRig`] for the closest `max_full` peers within `radius_m`,
/// assigning [`OtherPlayerLod::LowProxy`] to everyone farther or beyond the cap.
pub fn select_other_player_lods(
    peers: &[&NetPlayerState],
    local_pos: Vec3,
    radius_m: f32,
    max_full: usize,
) -> HashMap<u16, OtherPlayerLod> {
    let r_sq = radius_m * radius_m;
    let mut within: Vec<(f32, u16)> = peers
        .iter()
        .filter_map(|p| {
            let pos = Vec3::from_array(p.pos);
            let d_sq = pos.distance_squared(local_pos);
            (d_sq <= r_sq).then_some((d_sq, p.player_id))
        })
        .collect();
    within.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut out = HashMap::with_capacity(peers.len());
    for (rank, &(_, id)) in within.iter().enumerate() {
        out.insert(
            id,
            if rank < max_full {
                OtherPlayerLod::FullRig
            } else {
                OtherPlayerLod::LowProxy
            },
        );
    }
    for p in peers {
        out.entry(p.player_id).or_insert(OtherPlayerLod::LowProxy);
    }
    out
}

#[derive(SystemParam)]
struct LocalPlayerCtrlCtx<'w> {
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    mouse_btn: Res<'w, ButtonInput<MouseButton>>,
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, crate::config::PlayerProfileSave>,
    survival: Res<'w, SurvivalSessionState>,
    gun_opt: Option<Res<'w, ActiveGunController>>,
    audio_opt: Option<ResMut<'w, crate::audio_mgr::AudioManager>>,
}

fn update_local_player_controller_system(
    mut ctx: LocalPlayerCtrlCtx,
    mut q: Query<
        (
            &Transform,
            &mut BasePlayerController,
            &mut PlayerController,
            &mut CharacterAnimDriver,
        ),
        With<LocalArenaAvatar>,
    >,
) {
    let dt = ctx.time.delta_secs();
    let modal_open = ctx.survival.craft_menu_open || ctx.survival.map_open;
    let driving = ctx.survival.driving_vehicle_id != 0;

    for (tf, mut base, mut pc, mut driver) in &mut q {
        pc.recoil_pitch = (pc.recoil_pitch - pc.recoil_pitch * (dt * 9.0).min(1.0)).max(0.0);
        pc.recoil_yaw -= pc.recoil_yaw * (dt * 9.0).min(1.0);
        pc.melee_flash_secs = (pc.melee_flash_secs - dt).max(0.0);

        if driving || ctx.survival.in_water {
            pc.crouch_toggled = false;
            pc.prone_toggled = false;
            pc.aiming = false;
            pc.scope_toggled = false;
        } else if let Some((ovr_aim, ovr_scope)) = pc.smoke_aim_override {
            pc.aiming = ovr_aim;
            pc.scope_toggled = ovr_scope;
        } else if !modal_open {
            if ctx.keys.just_pressed(KeyCode::KeyC) {
                pc.crouch_toggled = !pc.crouch_toggled;
                if pc.crouch_toggled {
                    pc.prone_toggled = false;
                }
            }
            if ctx.keys.just_pressed(KeyCode::KeyZ) {
                pc.prone_toggled = !pc.prone_toggled;
                if pc.prone_toggled {
                    pc.crouch_toggled = false;
                }
            }
            let has_rifle = matches!(ctx.survival.active_item(), HotbarItem::Rifle);
            if !has_rifle {
                pc.scope_toggled = false;
                pc.aiming = false;
            } else {
                // `V` or Middle Mouse toggles 1st-Person Scope (`OpenMirror`/`CloseMirror`).
                if ctx.keys.just_pressed(KeyCode::KeyV)
                    || ctx.mouse_btn.just_pressed(MouseButton::Middle)
                {
                    pc.scope_toggled = !pc.scope_toggled;
                    if let Some(ref mut au) = ctx.audio_opt {
                        au.play_2d("GunLoad_akm_lataotong", 0.42);
                    }
                }
                let rmb_held = ctx.mouse_btn.pressed(MouseButton::Right);
                if pc.scope_toggled {
                    pc.aiming = true;
                } else {
                    pc.aiming = rmb_held;
                    if pc.aiming
                        && !pc.prev_aiming
                        && let Some(ref mut au) = ctx.audio_opt
                    {
                        au.play_2d("GunLoad_akm_lataotong", 0.35);
                    }
                }
            }
        } else {
            pc.aiming = false;
            pc.scope_toggled = false;
        }
        pc.prev_aiming = pc.aiming;

        let target_ads = if (pc.aiming || pc.scope_toggled)
            && matches!(ctx.survival.active_item(), HotbarItem::Rifle)
        {
            1.0
        } else {
            0.0
        };
        if pc.smoke_aim_override.is_some() {
            pc.ads_blend = target_ads;
        } else {
            pc.ads_blend += (target_ads - pc.ads_blend) * (dt * 14.0).clamp(0.0, 1.0);
        }

        let depth = water_depth_at(tf.translation);
        base.in_vehicle = driving;
        base.aiming = pc.aiming;
        base.reloading = ctx
            .gun_opt
            .as_deref()
            .is_some_and(|g| g.reloading_secs > 0.0);
        pc.reloading = base.reloading;
        base.melee_attacking = pc.melee_flash_secs > 0.0;
        base.posture = if depth > WATER_SWIM_DEPTH + 0.55 {
            PlayerPosture::Underwater
        } else if depth > WATER_SWIM_DEPTH {
            PlayerPosture::Swim
        } else if pc.prone_toggled {
            PlayerPosture::Prone
        } else if pc.crouch_toggled {
            PlayerPosture::Crouch
        } else {
            PlayerPosture::Stand
        };

        let mut fwd = 0.0_f32;
        let mut strafe = 0.0_f32;
        if !modal_open && !driving {
            if ctx.keys.pressed(KeyCode::KeyW) {
                fwd += 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyS) {
                fwd -= 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyD) {
                strafe += 1.0;
            }
            if ctx.keys.pressed(KeyCode::KeyA) {
                strafe -= 1.0;
            }
        }
        base.move_xz = Vec2::new(strafe, fwd);
        base.sprinting =
            ctx.keys.pressed(KeyCode::ShiftLeft) || ctx.keys.pressed(KeyCode::ShiftRight);

        let active_item = ctx.survival.active_item();
        let active_gun_cfg = if active_item == HotbarItem::Rifle {
            ctx.gun_opt.as_deref().and_then(|gc| {
                gc.current_preset()
                    .and_then(|p| ctx.configs.guns.iter().find(|g| g.id == p.id))
            })
        } else {
            None
        };
        base.stance = match active_item {
            HotbarItem::Rifle => active_gun_cfg
                .map(WeaponStance::from_gun_cfg)
                .unwrap_or(WeaponStance::Rifle),
            HotbarItem::Hatchet | HotbarItem::Knife => WeaponStance::Melee,
            HotbarItem::Build(_) | HotbarItem::QuickItem(_) | HotbarItem::Empty => {
                WeaponStance::Unarmed
            }
        };
        let firing_now = ctx.survival.attack_cooldown > 0.06
            || (active_item == HotbarItem::Rifle
                && ctx.mouse_btn.pressed(MouseButton::Left)
                && !modal_open
                && !base.reloading
                && !driving);
        if firing_now {
            pc.firing_hold_secs = 0.20;
        } else {
            pc.firing_hold_secs = (pc.firing_hold_secs - dt).max(0.0);
        }
        base.firing = pc.firing_hold_secs > 0.0;

        let close_cfg = match active_item {
            HotbarItem::Hatchet => ctx.configs.close_weapons.iter().find(|c| c.id == 51011),
            HotbarItem::Knife => ctx.configs.close_weapons.iter().find(|c| c.id == 51015),
            _ => None,
        };
        let (anim_state, pref_clip, loop_clip) =
            base.resolve_preferred_clip_for_sex(ctx.profile.sex_male, active_gun_cfg, close_cfg);
        driver.state = anim_state;
        driver.preferred_clip = pref_clip;
        driver.loop_clip = loop_clip;
        driver.sex_male = ctx.profile.sex_male;
        driver.has_weapon = matches!(
            active_item,
            HotbarItem::Rifle | HotbarItem::Hatchet | HotbarItem::Knife | HotbarItem::QuickItem(_)
        );
        driver.speed_norm = if base.move_xz.length_squared() > 0.01 {
            if base.sprinting { 1.35 } else { 0.85 }
        } else {
            0.0
        };
    }
}

#[derive(SystemParam)]
struct OtherPeerSyncCtx<'w> {
    time: Res<'w, Time>,
    manifest: Res<'w, AssetManifest>,
    configs: Res<'w, GameConfigs>,
    asset_server: Res<'w, AssetServer>,
    client: Res<'w, NetClientState>,
    shared_opt: Option<Res<'w, ArenaSharedAssets>>,
    bullet_mgr_opt: Option<ResMut<'w, BulletMgr>>,
}

pub(crate) fn apply_remote_snapshot_motion(
    peer: &mut OtherPlayerController,
    base: &mut BasePlayerController,
    net: &NetPlayerState,
    dt: f32,
) {
    let prev_move = base.move_xz;
    let next_pos = Vec3::from_array(net.pos);
    let moved = Vec2::new(
        next_pos.x - peer.prev_net_pos.x,
        next_pos.z - peer.prev_net_pos.z,
    )
    .length();
    let anim_moving = matches!(
        net.anim_state,
        PLAYER_ANIM_WALK
            | PLAYER_ANIM_RUN
            | PLAYER_ANIM_CROUCH_MOVE
            | PLAYER_ANIM_PRONE_MOVE
            | PLAYER_ANIM_SWIM_MOVE
    );
    if moved > 0.005 {
        peer.move_hold_secs = 0.22;
        peer.prev_net_pos = next_pos;
        base.apply_from_net_state(net, peer.last_pos, dt.max(0.05));
    } else if anim_moving {
        peer.move_hold_secs = 0.22;
        base.apply_from_net_state(net, peer.last_pos, dt.max(0.05));
        if base.move_xz.length_squared() < 0.04 {
            base.move_xz = if prev_move.length_squared() > 0.04 {
                prev_move
            } else {
                Vec2::new(net.yaw.sin(), net.yaw.cos()).normalize_or(Vec2::Y)
            };
        }
    } else {
        peer.move_hold_secs = (peer.move_hold_secs - dt).max(0.0);
        base.apply_from_net_state(net, peer.last_pos, dt.max(0.05));
        if peer.move_hold_secs > 0.0 && prev_move.length_squared() > 0.04 {
            base.move_xz = prev_move;
        }
    }
    peer.last_pos = next_pos;
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_other_player_controllers_system(
    mut commands: Commands,
    mut ctx: OtherPeerSyncCtx,
    mut existing_q: Query<(
        Entity,
        &mut OtherPlayerController,
        &mut BasePlayerController,
        &mut Transform,
        &mut Visibility,
        &mut CharacterAnimDriver,
    )>,
) {
    let Some(shared) = ctx.shared_opt.as_deref() else {
        return;
    };
    let dt = ctx.time.delta_secs();
    let alpha = (14.0 * dt).clamp(0.0, 1.0);
    let local_id = ctx.client.local_player_id;
    let local_pos = ctx
        .client
        .local_player_state()
        .map(|s| Vec3::from_array(s.pos))
        .unwrap_or(Vec3::ZERO);

    let active_peers: Vec<&NetPlayerState> = ctx
        .client
        .visible_peers
        .iter()
        .filter(|&(id, _)| local_id != Some(*id))
        .map(|(_, st)| st)
        .collect();
    let desired_lods = select_other_player_lods(&active_peers, local_pos, FULL_RIG_RADIUS, MAX_FULL_RIG_PEERS);
    let active_map: HashMap<u16, &NetPlayerState> = active_peers
        .iter()
        .map(|st| (st.player_id, *st))
        .collect();

    let mut present = HashMap::new();
    for (entity, mut peer, mut base, mut tf, mut vis, mut driver) in &mut existing_q {
        let Some(&net) = active_map.get(&peer.player_id) else {
            commands.entity(entity).try_despawn();
            continue;
        };
        let want_lod = desired_lods
            .get(&peer.player_id)
            .copied()
            .unwrap_or(OtherPlayerLod::LowProxy);
        let peer_sex_male = ctx
            .client
            .peer_sex_male
            .get(&peer.player_id)
            .copied()
            .unwrap_or(peer.player_id % 2 == 1);
        if want_lod != peer.lod || (want_lod == OtherPlayerLod::FullRig && peer.sex_male != peer_sex_male) {
            // Re-spawn cleanly on LOD or replicated gender switch.
            commands.entity(entity).try_despawn();
            continue;
        }
        present.insert(peer.player_id, entity);
        peer.shoot_vfx_cd = (peer.shoot_vfx_cd - dt).max(0.0);

        let y_off = if peer.lod == OtherPlayerLod::LowProxy {
            0.85
        } else {
            0.0
        };
        let target = Vec3::new(net.pos[0], net.pos[1] + y_off, net.pos[2]);
        tf.translation = tf.translation.lerp(target, alpha);
        tf.rotation = Quat::from_rotation_y(net.yaw);

        let want_vis = if (net.flags & NetPlayerState::FLAG_IN_VEHICLE) != 0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *vis != want_vis {
            *vis = want_vis;
        }

        apply_remote_snapshot_motion(&mut peer, &mut base, net, dt);

        let (state, pref, loop_clip) = base.resolve_preferred_clip_for_sex(peer_sex_male, None, None);
        driver.state = state;
        driver.preferred_clip = pref;
        driver.loop_clip = loop_clip;
        driver.sex_male = peer_sex_male;
        driver.has_weapon = base.stance.is_gun();
        driver.speed_norm = if base.sprinting { 1.3 } else { 0.85 };

        if peer.lod == OtherPlayerLod::FullRig
            && net.anim_state == PLAYER_ANIM_SHOOT
            && peer.shoot_vfx_cd <= 0.0
        {
            peer.shoot_vfx_cd = 0.35;
            if let Some(ref mut bmgr) = ctx.bullet_mgr_opt {
                let muzzle = tf.translation + Vec3::new(0.0, 1.42, 0.0);
                let dir = Vec3::new(net.yaw.sin(), 0.02, net.yaw.cos()).normalize_or(Vec3::Z);
                bmgr.shoot_3rd_bullet(&mut commands, shared, muzzle, dir);
            }
        }
    }

    let mut spawned_this_frame = 0_usize;
    for &net in &active_peers {
        if present.contains_key(&net.player_id) || spawned_this_frame >= 6 {
            continue;
        }
        spawned_this_frame += 1;
        let lod = desired_lods
            .get(&net.player_id)
            .copied()
            .unwrap_or(OtherPlayerLod::LowProxy);
        let peer_sex_male = ctx
            .client
            .peer_sex_male
            .get(&net.player_id)
            .copied()
            .unwrap_or(net.player_id % 2 == 1);
        let mut base = BasePlayerController {
            player_id: net.player_id,
            ..default()
        };
        base.apply_from_net_state(net, Vec3::from_array(net.pos), 0.05);
        let (state, pref, loop_clip) = base.resolve_preferred_clip_for_sex(peer_sex_male, None, None);
        let driver = CharacterAnimDriver {
            state,
            phase: f32::from(net.player_id) * 0.41,
            speed_norm: 0.85,
            has_weapon: base.stance.is_gun(),
            sex_male: peer_sex_male,
            preferred_clip: pref,
            loop_clip,
        };
        let peer_comp = OtherPlayerController {
            player_id: net.player_id,
            lod,
            sex_male: peer_sex_male,
            last_pos: Vec3::from_array(net.pos),
            prev_net_pos: Vec3::from_array(net.pos),
            move_hold_secs: 0.0,
            shoot_vfx_cd: 0.15 * f32::from(net.player_id % 5),
        };

        if lod == OtherPlayerLod::FullRig {
            let sex_male = peer_sex_male;
            let body_var = usize::from(net.player_id % 3);
            let head_var = usize::from(net.player_id % 4);
            let hair_var = usize::from(net.player_id % 3);
            commands
                .spawn((
                    InGameRoot,
                    DespawnOnExit(AppState::InGame),
                    peer_comp,
                    base,
                    driver,
                    UsesBakedGltfAnim,
                    Name::new(format!("OtherPlayer_{}", net.player_id)),
                    Visibility::default(),
                    Transform::from_xyz(net.pos[0], net.pos[1], net.pos[2])
                        .with_rotation(Quat::from_rotation_y(net.yaw)),
                ))
                .with_children(|p| {
                    spawn_modular_character(
                        p,
                        &ctx.asset_server,
                        &ctx.manifest,
                        sex_male,
                        body_var,
                        head_var,
                        hair_var,
                    );
                });
        } else {
            let mat = if (net.flags & NetPlayerState::FLAG_BOT) != 0 {
                shared.bot_mat.clone()
            } else {
                shared.human_mat.clone()
            };
            commands.spawn((
                InGameRoot,
                DespawnOnExit(AppState::InGame),
                peer_comp,
                base,
                driver,
                Name::new(format!("RemotePeerProxy_{}", net.player_id)),
                Mesh3d(shared.peer_mesh.clone()),
                MeshMaterial3d(mat),
                Visibility::default(),
                Transform::from_xyz(net.pos[0], net.pos[1] + 0.85, net.pos[2])
                    .with_rotation(Quat::from_rotation_y(net.yaw)),
            ));
        }
    }
    let _ = &ctx.configs;
}

fn sync_other_player_weapons_system(
    mut commands: Commands,
    manifest: Res<AssetManifest>,
    asset_server: Res<AssetServer>,
    peers_q: Query<(Entity, &OtherPlayerController, &BasePlayerController, Option<&Children>)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mounts_q: Query<(Entity, &ChildOf), With<OtherPlayerWeaponMount>>,
) {
    const PEER_GUN_STEMS: &[&str] = &["wq_m4_1", "wq_bq_1", "wq_sdq_2", "wq_qbu97_1", "wq_mg4_1"];
    for (root, peer, base, ch_opt) in &peers_q {
        if peer.lod != OtherPlayerLod::FullRig {
            continue;
        }
        let Some(children) = ch_opt else {
            continue;
        };
        if children.is_empty() {
            continue;
        }
        let Some(socket) = find_hand_socket_entity(root, &children_q, &names_q) else {
            continue;
        };
        if !base.stance.is_gun() {
            for (mount_e, parent) in &mounts_q {
                if parent.parent() == socket {
                    commands.entity(mount_e).try_despawn();
                }
            }
            continue;
        }
        if mounts_q.iter().any(|(_, c)| c.parent() == socket) {
            continue;
        }
        let stem = PEER_GUN_STEMS[usize::from(peer.player_id) % PEER_GUN_STEMS.len()];
        let weapon = manifest
            .props
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(stem))
            .or_else(|| select_weapon_prop(&manifest, usize::from(peer.player_id)));
        if let Some(weapon) = weapon {
            let h: Handle<WorldAsset> =
                asset_server.load(format!("{}#Scene0", weapon.asset_path));
            commands.spawn((
                OtherPlayerWeaponMount,
                Name::new(format!("OtherWeapon_{}", weapon.name)),
                WorldAssetRoot(h),
                ChildOf(socket),
                crate::actor_rig::weapon_hand_socket_transform(&weapon.name),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{PLAYER_ANIM_CROUCH_MOVE, PLAYER_ANIM_PRONE_IDLE};

    #[test]
    fn base_player_controller_selects_posture_strafe_and_weapon_clips() {
        let mut base = BasePlayerController::new_local(7);
        base.posture = PlayerPosture::Crouch;
        base.move_xz = Vec2::new(0.0, 1.0);
        let (st, clip, looped) = base.resolve_preferred_clip(None, None);
        assert_eq!(st, AnimState::CrouchMove);
        assert_eq!(clip.as_deref(), Some("dun_run_front01"));
        assert!(looped);
        assert_eq!(base.to_net_anim_state(), PLAYER_ANIM_CROUCH_MOVE);

        let net = NetPlayerState {
            player_id: 7,
            pos: [10.0, 18.0, -5.0],
            yaw: 0.4,
            anim_state: PLAYER_ANIM_PRONE_IDLE,
            flags: NetPlayerState::FLAG_PRONE | NetPlayerState::FLAG_HAS_GUN,
        };
        let mut remote = BasePlayerController::default();
        remote.apply_from_net_state(&net, Vec3::new(10.0, 18.0, -5.0), 0.05);
        assert_eq!(remote.posture, PlayerPosture::Prone);
        assert!(remote.stance.is_gun());
        let (rst, rclip, _) = remote.resolve_preferred_clip(None, None);
        assert_eq!(rst, AnimState::ProneIdle);
        assert_eq!(rclip.as_deref(), Some("kongshou_lie_idle"));

        let net_aim_prone = NetPlayerState {
            flags: NetPlayerState::FLAG_PRONE | NetPlayerState::FLAG_HAS_GUN | NetPlayerState::FLAG_AIMING,
            ..net
        };
        remote.apply_from_net_state(&net_aim_prone, Vec3::new(10.0, 18.0, -5.0), 0.05);
        let (ast, aclip, _) = remote.resolve_preferred_clip(None, None);
        assert_eq!(ast, AnimState::Aim);
        assert_eq!(aclip.as_deref(), Some("jujiqiang_pa_miaozhun_stand01"));

        // Body-part multipliers: Head 2.0x, Torso 1.0x, Limb 0.75x
        assert_eq!(
            BasePlayerController::body_part_damage_multiplier(1.65, 1.8),
            (BodyPart::Head, 2.0)
        );
        assert_eq!(
            BasePlayerController::body_part_damage_multiplier(1.0, 1.8),
            (BodyPart::Torso, 1.0)
        );
        assert_eq!(
            BasePlayerController::body_part_damage_multiplier(0.25, 1.8),
            (BodyPart::Limb, 0.75)
        );
    }

    #[test]
    fn other_player_controller_lod_switches_between_full_rig_and_low_proxy() {
        let mut states = Vec::new();
        for i in 1..=24_u16 {
            let dist = if i <= 20 { f32::from(i) * 2.5 } else { 110.0 };
            states.push(NetPlayerState {
                player_id: i,
                pos: [dist, 18.0, 0.0],
                yaw: 0.0,
                anim_state: PLAYER_ANIM_IDLE,
                flags: NetPlayerState::FLAG_BOT,
            });
        }
        let refs: Vec<&NetPlayerState> = states.iter().collect();
        let lods = select_other_player_lods(&refs, Vec3::new(0.0, 18.0, 0.0), 72.0, 16);
        assert_eq!(
            lods.values()
                .filter(|&&l| l == OtherPlayerLod::FullRig)
                .count(),
            16
        );
        assert_eq!(lods[&1], OtherPlayerLod::FullRig);
        assert_eq!(lods[&16], OtherPlayerLod::FullRig);
        assert_eq!(lods[&17], OtherPlayerLod::LowProxy);
        assert_eq!(lods[&22], OtherPlayerLod::LowProxy);
    }

    #[test]
    fn sex_aware_controller_picks_distinct_male_vs_female_locomotion_clips() {
        let mut base = BasePlayerController::new_local(3);
        base.posture = PlayerPosture::Stand;
        base.stance = WeaponStance::Unarmed;
        base.move_xz = Vec2::new(0.0, 1.0);

        base.sprinting = false;
        let (m_w_st, m_w_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        let (f_w_st, f_w_clip, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!((m_w_st, f_w_st), (AnimState::Walk, AnimState::Walk));
        assert_eq!(m_w_clip.as_deref(), Some("zhan_run_front01"));
        assert_eq!(f_w_clip.as_deref(), Some("kongshou_zhan_run_front01"));

        base.sprinting = true;
        let (m_r_st, m_r_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        let (f_r_st, f_r_clip, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!((m_r_st, f_r_st), (AnimState::Run, AnimState::Run));
        assert_eq!(m_r_clip.as_deref(), Some("zhan_rush_front01"));
        assert_eq!(f_r_clip.as_deref(), Some("kongshou_zhan_rush_front01"));
    }

    #[test]
    fn ads_aiming_uses_distinct_clips_from_hip_idle_across_postures() {
        let mut base = BasePlayerController::new_local(1);
        base.stance = WeaponStance::Rifle;

        // Stand: relaxed idle vs shouldered ADS
        base.posture = PlayerPosture::Stand;
        base.aiming = false;
        let (hip_st, hip_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        base.aiming = true;
        let (ads_st, ads_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        assert_eq!(hip_st, AnimState::Idle);
        assert_eq!(ads_st, AnimState::Aim);
        assert_ne!(hip_clip, ads_clip);

        // Moving while aiming keeps shouldered aiming pose instead of dropping weapon to sprint
        base.move_xz = Vec2::new(0.0, 1.0);
        base.sprinting = true;
        let (mv_st, mv_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        assert_eq!(mv_st, AnimState::Aim);
        assert_eq!(mv_clip.as_deref(), Some("wq_m4_1_zhan_miaozhun_stand01"));

        // SMG (FAMAS wq_cfq_1 not present in starter body GLB) falls back to real GLB aim clip
        base.move_xz = Vec2::ZERO;
        base.stance = WeaponStance::Smg;
        let smg_cfg = GunCfgEntry {
            id: 52111,
            aim_zhan: "wq_cfq_1_zhan_miaozhun_stand01".to_owned(),
            ..default()
        };
        let (smg_st, smg_clip, _) =
            base.resolve_preferred_clip_for_sex(false, Some(&smg_cfg), None);
        assert_eq!(smg_st, AnimState::Aim);
        assert_eq!(smg_clip.as_deref(), Some("wq_m4_1_zhan_miaozhun_stand01"));
        base.stance = WeaponStance::Rifle;

        // Crouch idle vs Crouch ADS
        base.move_xz = Vec2::ZERO;
        base.posture = PlayerPosture::Crouch;
        base.aiming = false;
        let (c_hip, c_hip_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        base.aiming = true;
        let (c_ads, c_ads_clip, _) = base.resolve_preferred_clip_for_sex(true, None, None);
        assert_eq!(c_hip, AnimState::CrouchIdle);
        assert_eq!(c_ads, AnimState::Aim);
        assert_ne!(c_hip_clip, c_ads_clip);
    }

    #[test]
    fn other_player_animation_does_not_flicker_between_20hz_snapshots() {
        let mut peer = OtherPlayerController {
            player_id: 2,
            lod: OtherPlayerLod::FullRig,
            sex_male: false,
            last_pos: Vec3::new(0.0, 12.0, 0.0),
            prev_net_pos: Vec3::new(0.0, 12.0, 0.0),
            move_hold_secs: 0.0,
            shoot_vfx_cd: 0.0,
        };
        let mut base = BasePlayerController {
            player_id: 2,
            ..default()
        };
        let mut snap = NetPlayerState {
            player_id: 2,
            pos: [0.0, 12.0, 0.25],
            yaw: 0.0,
            anim_state: PLAYER_ANIM_WALK,
            flags: 0,
        };
        // First 20Hz packet arrives after 16ms frame
        apply_remote_snapshot_motion(&mut peer, &mut base, &snap, 0.016);
        let (st1, _, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!(st1, AnimState::Walk);

        // Next two 16ms frames repeat the exact same pos before the next 20Hz UDP tick
        snap.anim_state = 0; // even if byte isn't explicitly move, hold window prevents flicker
        apply_remote_snapshot_motion(&mut peer, &mut base, &snap, 0.016);
        let (st2, _, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!(st2, AnimState::Walk);

        apply_remote_snapshot_motion(&mut peer, &mut base, &snap, 0.016);
        let (st3, _, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!(st3, AnimState::Walk);

        // Once the peer actually remains stationary past the 0.22s hold window, transition cleanly to Idle
        apply_remote_snapshot_motion(&mut peer, &mut base, &snap, 0.25);
        let (st4, _, _) = base.resolve_preferred_clip_for_sex(false, None, None);
        assert_eq!(st4, AnimState::Idle);
    }
}
