//! `BasePlayerController` (shared base component), `PlayerController` (local hero posture/ADS/recoil
//! controller), and `OtherPlayerController` (AOI-scaled modular 3D remote peer & bot animator)
//! mirroring the original APK hierarchy in pure Bevy `0.20.1`.

use std::collections::HashMap;

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use crate::actor_rig::{
    AnimState, CharacterAnimDriver, UsesBakedGltfAnim, find_hand_socket_entity,
    spawn_modular_character,
};
use crate::config::{AssetManifest, CloseWeaponEntry, GameConfigs, GunCfgEntry};
use crate::ingame::{ArenaSharedAssets, LocalArenaAvatar};
use crate::net::protocol::{
    NetPlayerState, PLAYER_ANIM_AIM_IDLE, PLAYER_ANIM_CROUCH_IDLE, PLAYER_ANIM_CROUCH_MOVE,
    PLAYER_ANIM_DEAD, PLAYER_ANIM_DOWNED, PLAYER_ANIM_IDLE, PLAYER_ANIM_SLEEPING, PLAYER_ANIM_JUMP, PLAYER_ANIM_MELEE_ATTACK,
    PLAYER_ANIM_PRONE_IDLE, PLAYER_ANIM_PRONE_MOVE, PLAYER_ANIM_RELOAD, PLAYER_ANIM_RUN,
    PLAYER_ANIM_SHOOT, PLAYER_ANIM_SWIM_IDLE, PLAYER_ANIM_SWIM_MOVE, PLAYER_ANIM_UNDERWATER_SWIM,
    PLAYER_ANIM_WALK,
};
use crate::net::transport::NetClientState;
use crate::optics::Optic;
use crate::sim::swing::{Pose, Swing};
use crate::states::{AppState, InGameRoot};
use crate::survival::{HotbarItem, SurvivalSessionState};
use crate::weapons::{ActiveGunController, BulletMgr, WeaponState};

const FULL_RIG_RADIUS: f32 = 72.0;
const MAX_FULL_RIG_PEERS: usize = 16;

/// Registers `PlayerController` input/posture driving and modular `OtherPlayerController` sync.
pub struct PlayerControllerPlugin;

impl Plugin for PlayerControllerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<crate::actor_rig::RoleAnimationBank>()
            .add_systems(Startup, preload_role_animation_bank_system)
            // Wherever a gun is shown, in a hand or a preview.
            .add_systems(Update, crate::optics::hide_aim_meshes)
            .add_systems(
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

fn preload_role_animation_bank_system(
    asset_server: Option<Res<AssetServer>>,
    mut bank: ResMut<crate::actor_rig::RoleAnimationBank>,
) {
    if bank.gltf.is_none()
        && let Some(server) = asset_server.as_deref()
        && crate::config::resolve_assets_root()
            .join(crate::actor_rig::ROLE_ANIMATION_BANK_PATH)
            .is_file()
    {
        bank.gltf = Some(server.load(crate::actor_rig::ROLE_ANIMATION_BANK_PATH));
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

/// Shared base state component attached to both the local [`PlayerController`] and every
/// replicated [`OtherPlayerController`] entity.
#[allow(dead_code)]
#[derive(Component, Debug, Clone)]
pub struct BasePlayerController {
    pub player_id: u16,
    pub posture: PlayerPosture,
    /// Lying, waiting for help.
    pub downed: bool,
    pub stance: WeaponStance,
    pub move_xz: Vec2,
    pub sprinting: bool,
    pub grounded: bool,
    pub aiming: bool,
    pub firing: bool,
    pub reloading: bool,
    pub melee_attacking: bool,
    /// The local player's swing while `melee_attacking`; a peer's is read from what he holds.
    pub swing: Option<Swing>,
    pub in_vehicle: bool,
    pub hp: u16,
    pub max_hp: u16,
    pub shield: i32,
    pub ep: i32,
    pub hit_flash_secs: f32,
    pub jump_up_secs: f32,
    pub landing_secs: f32,
    pub consumable_secs: f32,
    /// A motion of the hands that stands in for the supply clip.
    pub hand_clip: Option<&'static str>,
    pub inspect_secs: f32,
    pub equip_secs: f32,
    pub emote_secs: f32,
    pub active_emote_clip: Option<String>,
    pub driving_vehicle_clip: Option<&'static str>,
    pub parachute_open: bool,
    pub glider_open: bool,
}

impl Default for BasePlayerController {
    fn default() -> Self {
        Self {
            player_id: 0,
            posture: PlayerPosture::Stand,
            downed: false,
            stance: WeaponStance::Unarmed,
            move_xz: Vec2::ZERO,
            sprinting: false,
            grounded: true,
            aiming: false,
            firing: false,
            reloading: false,
            melee_attacking: false,
            swing: None,
            in_vehicle: false,
            hp: 100,
            max_hp: 100,
            shield: 0,
            ep: 100,
            hit_flash_secs: 0.0,
            jump_up_secs: 0.0,
            landing_secs: 0.0,
            consumable_secs: 0.0,
            hand_clip: None,
            inspect_secs: 0.0,
            equip_secs: 0.0,
            emote_secs: 0.0,
            active_emote_clip: None,
            driving_vehicle_clip: None,
            parachute_open: false,
            glider_open: false,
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

    /// Encodes the canonical wire animation byte matching `PLAYER_ANIM_*`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_net_anim_state(&self) -> u8 {
        let moving = self.move_xz.length_squared() > 0.04;
        if self.hp == 0 {
            PLAYER_ANIM_DEAD
        } else if self.downed {
            PLAYER_ANIM_DOWNED
        } else if self.posture == PlayerPosture::Underwater { PLAYER_ANIM_UNDERWATER_SWIM
        } else if self.posture == PlayerPosture::Swim { if moving { PLAYER_ANIM_SWIM_MOVE } else { PLAYER_ANIM_SWIM_IDLE }
        } else if self.melee_attacking {
            PLAYER_ANIM_MELEE_ATTACK
        } else if self.firing {
            PLAYER_ANIM_SHOOT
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
        self.firing = net.anim_state == PLAYER_ANIM_SHOOT;
        self.melee_attacking = net.anim_state == PLAYER_ANIM_MELEE_ATTACK;
        self.grounded = net.anim_state != PLAYER_ANIM_JUMP;
        self.downed = net.anim_state == PLAYER_ANIM_DOWNED;
        // A sleeper lies as the dead do [designed].
        self.hp = if matches!(net.anim_state, PLAYER_ANIM_DEAD | PLAYER_ANIM_SLEEPING) {
            0
        } else {
            100
        };
        self.posture = if self.downed {
            PlayerPosture::Prone
        } else if net.anim_state == PLAYER_ANIM_UNDERWATER_SWIM {
            PlayerPosture::Underwater
        } else if matches!(net.anim_state, PLAYER_ANIM_SWIM_IDLE | PLAYER_ANIM_SWIM_MOVE) {
            PlayerPosture::Swim
        } else if (net.flags & NetPlayerState::FLAG_PRONE) != 0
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
        } else {
            PlayerPosture::Stand
        };
    }

    /// The swing that shows with `close_opt` in hand.
    pub(crate) fn shown_swing(&self, close_opt: Option<&CloseWeaponEntry>) -> Swing {
        self.swing.unwrap_or_else(|| {
            let pose = Pose {
                crouched: self.posture == PlayerPosture::Crouch,
                moving: self.move_xz.length_squared() > 0.04,
                airborne: !self.grounded,
                swimming: matches!(self.posture, PlayerPosture::Swim | PlayerPosture::Underwater),
            };
            crate::sim::swing::swing(close_opt.map_or(crate::sim::swing::HAND, |close| close.id), pose, 0)
        })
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

    /// Sex-aware clip selection covering all 1,142 Male & Female animations across combat, 8-dir
    /// locomotion, crouch/prone, swimming/underwater, vehicles, parachute/glider, consumables,
    /// weapon draw/inspect, and `ActionCfg` emotes/dances.
    pub fn resolve_preferred_clip_for_sex(
        &self,
        sex_male: bool,
        gun_opt: Option<&GunCfgEntry>,
        close_opt: Option<&CloseWeaponEntry>,
    ) -> (AnimState, Option<String>, bool) {
        let moving = self.move_xz.length_squared() > 0.04;
        if self.hp == 0 {
            return (AnimState::Dead, Some("kongshou_lie_idle".to_owned()), false);
        }
        if self.in_vehicle {
            let vclip = self.driving_vehicle_clip.unwrap_or("zaiju_jiashi03");
            return (AnimState::DriveVehicle, Some(vclip.to_owned()), true);
        }
        if self.parachute_open && !self.grounded {
            let pclip = if self.move_xz.y > 0.35 {
                "tongyong@jiangluosan_idle_front"
            } else if self.move_xz.x < -0.35 {
                "tongyong@jiangluosan_idle_left"
            } else if self.move_xz.x > 0.35 {
                "tongyong@jiangluosan_idle_right"
            } else {
                "tongyong@jiangluosan_idle"
            };
            return (AnimState::Parachute, Some(pclip.to_owned()), true);
        }
        if self.glider_open && !self.grounded {
            let gclip = if sex_male {
                if self.move_xz.x < -0.35 {
                    "man@huaxiangyi_dunhuangfeitian_idle_left"
                } else {
                    "man@huaxiangyi_shenchuguimo_idle_front"
                }
            } else {
                "woman@huaxiangyi_dunhuangfeitian_idle_front"
            };
            return (AnimState::Glider, Some(gclip.to_owned()), true);
        }

        let swimming = matches!(self.posture, PlayerPosture::Swim | PlayerPosture::Underwater);
        if let Some(clip) = self.hand_clip.filter(|_| !swimming) {
            return (AnimState::Consumable, Some(clip.to_owned()), !clip.ends_with("heshui"));
        }
        if self.consumable_secs > 0.0 && !swimming {
            let cclip = if self.posture == PlayerPosture::Prone {
                "kongshou_pa_dabengdai01"
            } else {
                "kongshou_zhan_dabengdai01"
            };
            return (AnimState::Consumable, Some(cclip.to_owned()), true);
        }
        if self.reloading {
            if self.posture == PlayerPosture::Underwater {
                let uclip = resolve_underwater_reload_clip(gun_opt, self.stance);
                return (AnimState::Reload, Some(uclip.to_owned()), true);
            }
            if !swimming {
                let clip = gun_opt
                    .and_then(|g| {
                        let s = if self.posture == PlayerPosture::Prone {
                            if !g.change_bullet_pa.is_empty() {
                                g.change_bullet_pa.as_str()
                            } else {
                                g.zhuangtian_pa01.as_str()
                            }
                        } else if !g.change_bullet_zhan.is_empty() {
                            g.change_bullet_zhan.as_str()
                        } else {
                            g.zhuangtian_zhan01.as_str()
                        };
                        (!s.is_empty()).then(|| s.to_owned())
                    })
                    .or_else(|| Some("AKM_hengwo_zhan_huandan01".to_owned()));
                return (AnimState::Reload, clip, true);
            }
        }
        // [designed] No clip swings from the ground, so one who lies stays lying.
        if self.melee_attacking && self.posture != PlayerPosture::Prone {
            let swing = self.shown_swing(close_opt);
            // A peer's swings are not told apart, so his clip goes round while he attacks.
            return (AnimState::MeleeAttack, Some(swing.clip.to_owned()), self.swing.is_none() || swing.repeats);
        }
        // Only a gun fires: a swing has ended when `melee_attacking` does.
        if self.firing && self.stance != WeaponStance::Melee {
            if self.posture == PlayerPosture::Underwater {
                let uclip = resolve_underwater_shoot_clip(gun_opt, self.stance);
                return (AnimState::Attack, Some(uclip.to_owned()), true);
            }
            if !swimming {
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
        }
        if self.equip_secs > 0.0 && !moving && !swimming {
            let eq_clip = if let Some(c) = close_opt {
                if self.posture == PlayerPosture::Prone && !c.pa_nawuqi_aim.is_empty() {
                    c.pa_nawuqi_aim.clone()
                } else if !c.zhan_nawuqi_aim.is_empty() {
                    c.zhan_nawuqi_aim.clone()
                } else {
                    "dao_zhan_nawuqi01".to_owned()
                }
            } else {
                match self.stance {
                    WeaponStance::Pistol => "shouqiang_zhan_nawuqi01".to_owned(),
                    WeaponStance::Smg => "chongfengqiang_hengwo_zhan_right_nawuqi01".to_owned(),
                    WeaponStance::Melee => "shuangshouchui_zhan_nawuqi01".to_owned(),
                    _ => "shouqiang_zhan_nawuqi01".to_owned(),
                }
            };
            return (AnimState::EquipWeapon, Some(eq_clip), false);
        }
        if self.inspect_secs > 0.0 && !moving && !swimming && self.stance.is_gun() {
            let iclip = resolve_weapon_inspect_clip(gun_opt, self.stance);
            return (AnimState::InspectWeapon, Some(iclip.to_owned()), false);
        }
        if self.emote_secs > 0.0
            && !moving
            && !swimming
            && self.grounded
            && let Some(ref em_clip) = self.active_emote_clip
        {
            return (AnimState::Emote, Some(em_clip.clone()), false);
        }

        match self.posture {
            PlayerPosture::Underwater => {
                let uclip = if gun_opt.is_some() && self.stance.is_gun() {
                    resolve_underwater_swim_clip(gun_opt, self.stance, moving, self.move_xz.y < -0.3)
                } else if !moving {
                    "tongyong@kongshou_shuixia_swim_front01"
                } else if self.move_xz.y < -0.45 {
                    "tongyong@kongshou_shuixia_swim_back01"
                } else if self.sprinting {
                    "tongyong@kongshou_shuixia_swim_front01_rush"
                } else {
                    "tongyong@kongshou_shuixia_swim_front01"
                };
                (AnimState::UnderwaterSwim, Some(uclip.to_owned()), true)
            }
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
                if self.downed {
                    let clip = if moving {
                        "kongshou_pa_shoushang_walk01"
                    } else {
                        "kongshou_pa_shoushang_idle01"
                    };
                    return (AnimState::Downed, Some(clip.to_owned()), true);
                }
                if moving {
                    let pclip = resolve_prone_4dir_clip(self.move_xz);
                    (AnimState::ProneMove, Some(pclip.to_owned()), true)
                } else if self.aiming && self.stance.is_gun() {
                    let clip = gun_opt
                        .and_then(|g| (!g.aim_pa.is_empty()).then(|| g.aim_pa.clone()))
                        .or_else(|| {
                            Some(
                                match self.stance {
                                    WeaponStance::Pistol => "shouqiang_pa_miaozhun_stand01",
                                    WeaponStance::Shotgun => "sandanqiang_pa_miaozhun_stand01",
                                    WeaponStance::Smg => "chongfengqiang_hengwo_pa_miaozhun_stand01",
                                    WeaponStance::Launcher => "huojiantong_pa_miaozhun_stand01",
                                    _ => "jujiqiang_pa_miaozhun_stand01",
                                }
                                .to_owned(),
                            )
                        });
                    (AnimState::Aim, clip, true)
                } else {
                    (
                        AnimState::ProneIdle,
                        Some("jujiqiang_pa_miaozhun_stand01".to_owned()),
                        true,
                    )
                }
            }
            PlayerPosture::Crouch => {
                if moving {
                    if self.aiming
                        && self.stance.is_gun()
                        && let Some(g) = gun_opt
                        && !g.aim_dun_rush.is_empty()
                    {
                        return (AnimState::Aim, Some(g.aim_dun_rush.clone()), true);
                    }
                    if self.sprinting && self.move_xz.y >= -0.1 {
                        let rush = match self.stance {
                            WeaponStance::Smg => "chongfengqiang_hengwo_dun_rush_front01",
                            WeaponStance::Shotgun => "sandanqiang_dun_rush_front01",
                            WeaponStance::Launcher => "huojiantong_dun_rush_front01",
                            WeaponStance::Melee => {
                                if close_opt.is_some_and(|c| c.id == 51015) {
                                    "tongyong@bishou_dun_rush_front01"
                                } else {
                                    "dao_dun_rush_front01"
                                }
                            }
                            _ => "dun_rush_front01",
                        };
                        return (AnimState::CrouchSprint, Some(rush.to_owned()), true);
                    }
                    let cclip = resolve_crouch_8dir_clip(self.move_xz);
                    (AnimState::CrouchMove, Some(cclip.to_owned()), true)
                } else if self.aiming && self.stance.is_gun() {
                    let clip = gun_opt
                        .and_then(|g| (!g.aim_dun.is_empty()).then(|| g.aim_dun.clone()))
                        .or_else(|| {
                            Some(
                                match self.stance {
                                    WeaponStance::Shotgun => "sandanqiang_dun_miaozhun_stand01",
                                    WeaponStance::Smg => "chongfengqiang_hengwo_dun_miaozhun_stand01",
                                    _ => "jujiqiang_dun_miaozhun_stand01",
                                }
                                .to_owned(),
                            )
                        });
                    (AnimState::Aim, clip, true)
                } else {
                    let cidle = if close_opt.is_some_and(|c| c.id == 51015) {
                        "tongyong@bishou_dun_stand01"
                    } else {
                        "kongshou_dun_stand01"
                    };
                    (AnimState::CrouchIdle, Some(cidle.to_owned()), true)
                }
            }
            PlayerPosture::Stand => {
                if !self.grounded {
                    let back = self.move_xz.y < -0.35;
                    if self.jump_up_secs > 0.0 {
                        let up_clip = if back {
                            "kongshou_zhan_jumpback_up02"
                        } else {
                            match self.stance {
                                WeaponStance::Smg => "chongfengqiang_zhan_jump_up02",
                                WeaponStance::Launcher => "huojiantong_zhan_jump_up02",
                                _ => "kongshou_zhan_jump_up02",
                            }
                        };
                        return (AnimState::JumpStart, Some(up_clip.to_owned()), false);
                    }
                    let air_clip = if back {
                        "kongshou_zhan_jumpback_idle02"
                    } else {
                        match self.stance {
                            WeaponStance::Rifle | WeaponStance::Sniper | WeaponStance::MachineGun => {
                                "jujiqiang_zhan_jump_idle02"
                            }
                            WeaponStance::Smg => "chongfengqiang_zhan_jump_idle02",
                            WeaponStance::Launcher => "huojiantong_zhan_jump_idle02",
                            _ => "kongshou_zhan_jump_idle02",
                        }
                    };
                    return (AnimState::Jump, Some(air_clip.to_owned()), true);
                }
                if self.landing_secs > 0.0 && !moving {
                    return (
                        AnimState::JumpLand,
                        Some("kongshou_zhan_jump_down02".to_owned()),
                        false,
                    );
                }
                if moving {
                    if self.aiming && self.stance.is_gun() {
                        let walk_aim = gun_opt
                            .and_then(|g| (!g.aim_zhan_rush.is_empty()).then(|| g.aim_zhan_rush.clone()))
                            .or_else(|| self.resolve_stand_aim_clip(gun_opt));
                        return (AnimState::Aim, walk_aim, true);
                    }
                    if self.sprinting && self.move_xz.y >= -0.15 {
                        let clip = match self.stance {
                            WeaponStance::Pistol => "shouqiang_zhan_rush_front01",
                            WeaponStance::Smg => "chongfengqiang_hengwo_zhan_rush_front01",
                            WeaponStance::Launcher => "huojiantong_zhan_rush_front01",
                            s if s.is_gun() => "jujiqiang_zhan_rush_front01",
                            WeaponStance::Melee => {
                                if !sex_male && close_opt.is_some_and(|c| c.id == 51015) {
                                    "woman@bishou_zhan_run_rush_front01"
                                } else {
                                    "dao_zhan_rush_front01"
                                }
                            }
                            WeaponStance::Unarmed => {
                                if sex_male {
                                    "zhan_rush_front01"
                                } else {
                                    "kongshou_zhan_rush_front01"
                                }
                            }
                            _ => "jujiqiang_zhan_rush_front01",
                        };
                        return (AnimState::Run, Some(clip.to_owned()), true);
                    }
                    let clip = resolve_stand_8dir_clip(sex_male, self.stance, close_opt, self.move_xz);
                    return (AnimState::Walk, Some(clip.to_owned()), true);
                }
                if self.stance.is_gun() && self.aiming {
                    (AnimState::Aim, self.resolve_stand_aim_clip(gun_opt), true)
                } else if close_opt.is_some_and(|c| c.id == 51015) {
                    if !sex_male && !close_opt.unwrap().woman_stand_aim.is_empty() {
                        (
                            AnimState::Idle,
                            Some(close_opt.unwrap().woman_stand_aim.clone()),
                            true,
                        )
                    } else {
                        (
                            AnimState::Idle,
                            Some("tongyong@bishou_zhan_stand01".to_owned()),
                            true,
                        )
                    }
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
            WeaponStance::Smg => "chongfengqiang_hengwo_zhan_miaozhun_stand01",
            WeaponStance::MachineGun => "MG4_zhan_miaozhun_stand01",
            WeaponStance::Launcher => "huojiantong_zhan_miaozhun_stand01",
            WeaponStance::Sniper => "QBU97_zhan_miaozhun_stand01",
            _ => "wq_m4_1_zhan_miaozhun_stand01",
        };
        let chosen = gun_opt
            .map(|g| g.aim_zhan.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        Some(chosen.to_owned())
    }
}

fn resolve_stand_8dir_clip(
    sex_male: bool,
    stance: WeaponStance,
    close_opt: Option<&CloseWeaponEntry>,
    mv: Vec2,
) -> &'static str {
    let x = mv.x;
    let y = mv.y;
    if !sex_male && close_opt.is_some_and(|c| c.id == 51015) && y < -0.45 && x.abs() < 0.45 {
        return "woman@bishou_zhan_run_back01";
    }
    if stance == WeaponStance::Smg {
        if y > 0.45 && x < -0.35 {
            return "chongfengqiang_zhan_run_front02_leftfront";
        } else if y < -0.45 && x < -0.35 {
            return "chongfengqiang_zhan_run_back02_left";
        } else if y < -0.45 && x.abs() <= 0.45 {
            return "chongfengqiang_zhan_run_back02";
        }
    }
    if sex_male {
        if y > 0.42 {
            if x < -0.38 {
                "zhan_run_leftfront01"
            } else if x > 0.38 {
                "zhan_run_rightfront01"
            } else {
                "zhan_run_front01"
            }
        } else if y < -0.42 {
            if x < -0.38 {
                "zhan_run_leftback01"
            } else if x > 0.38 {
                "zhan_run_rightback01"
            } else {
                "zhan_run_back02"
            }
        } else if x < 0.0 {
            "zhan_run_left01"
        } else {
            "zhan_run_right01"
        }
    } else if y > 0.42 {
        if x < -0.38 {
            "zhan_run_leftfront01"
        } else if x > 0.38 {
            "kongshou_zhan_run_rightfront01"
        } else {
            "kongshou_zhan_run_front01"
        }
    } else if y < -0.42 {
        if x < -0.38 {
            "zhan_run_leftback01"
        } else if x > 0.38 {
            "kongshou_zhan_run_rightback01"
        } else {
            "kongshou_zhan_run_back02"
        }
    } else if x < 0.0 {
        "kongshou_zhan_run_left01"
    } else {
        "kongshou_zhan_run_right01"
    }
}

fn resolve_crouch_8dir_clip(mv: Vec2) -> &'static str {
    let x = mv.x;
    let y = mv.y;
    if y > 0.42 {
        if x < -0.38 {
            "dun_run_leftfront01"
        } else if x > 0.38 {
            "dun_run_rightfront01"
        } else {
            "dun_run_front01"
        }
    } else if y < -0.42 {
        if x < -0.38 {
            "dun_run_leftback01"
        } else if x > 0.38 {
            "dun_run_rightback01"
        } else {
            "dun_run_back01"
        }
    } else if x < 0.0 {
        "dun_run_left01"
    } else {
        "dun_run_right01"
    }
}

fn resolve_prone_4dir_clip(mv: Vec2) -> &'static str {
    if mv.y < -0.45 && mv.y.abs() >= mv.x.abs() {
        "pa_walk_back01"
    } else if mv.x.abs() > mv.y.abs() {
        if mv.x < 0.0 {
            "pa_walk_left01"
        } else {
            "pa_walk_right01"
        }
    } else {
        "pa_walk_front01"
    }
}

fn resolve_weapon_inspect_clip(gun_opt: Option<&GunCfgEntry>, stance: WeaponStance) -> &'static str {
    if let Some(g) = gun_opt {
        let low = g.aim_zhan.to_ascii_lowercase();
        if low.contains("qbz97") {
            return "qbz97_zhan_miaozhun_jianshi01";
        } else if low.contains("famas") || low.contains("wq_cfq_1") {
            return "famas_zhan_miaozhun_jianshi01";
        } else if low.contains("akm") {
            return "AKM_zhan_miaozhun_jianshi01";
        } else if low.contains("lewis") {
            return "wq_lewis_10001_zhan_miaozhun_jianshi01";
        } else if low.contains("mg4") {
            return "MG4_zhan_miaozhun_jianshi01";
        } else if low.contains("m32") {
            return "M32_1_zhan_miaozhun_jianshi01";
        } else if low.contains("wq_zjq_2") {
            return "wq_zjq_2_zhan_miaozhun_jianshi01";
        } else if low.contains("zjq") || low.contains("qbu97") || low.contains("vss") {
            return "zjq_1_zhan_miaozhun_jianshi01";
        } else if low.contains("uts") {
            return "uts_zhan_miaozhun_jianshi01";
        } else if low.contains("uzi") {
            return "uzi_zhan_miaozhun_jianshi01";
        } else if low.contains("wq_sdq_1") {
            return "wq_sdq_1_zhan_miaozhun_jianshi01";
        } else if low.contains("wq_sdq_2") || low.contains("sandan") {
            return "wq_sdq_2_zhan_miaozhun_jianshi01";
        } else if low.contains("tuzhibuqiang") || low.contains("wq_bq_1") {
            return "wq_tuzhibuqiang_zhan_miaozhun_jianshi01";
        }
    }
    match stance {
        WeaponStance::Pistol => "shouqiang_zhan_miaozhun_jianshi01",
        WeaponStance::Shotgun => "wq_sdq_2_zhan_miaozhun_jianshi01",
        WeaponStance::Smg => "smg_hengwo_zhan_miaozhun_jianshi01",
        WeaponStance::MachineGun => "MG4_zhan_miaozhun_jianshi01",
        WeaponStance::Launcher => "huojiantong_zhan_miaozhun_jianshi01",
        WeaponStance::Sniper => "zjq_1_zhan_miaozhun_jianshi01",
        _ => "wq_m4_1_zhan_miaozhun_jianshi01",
    }
}

fn resolve_underwater_swim_clip(
    gun_opt: Option<&GunCfgEntry>,
    stance: WeaponStance,
    moving: bool,
    back: bool,
) -> &'static str {
    if back {
        return match stance {
            WeaponStance::Shotgun => "tongyong@sandanqiang_shuixia_swim_back01",
            WeaponStance::Smg => "chongfengqiang_shuixia_swim_back01",
            _ => "tongyong@jujiqiang_shuixia_swim_back01",
        };
    }
    let tag = gun_opt
        .map(|g| g.anim_swim_aim.to_ascii_lowercase())
        .unwrap_or_default();
    if !moving {
        if tag.contains("qbz97") {
            return "tongyong@QBZ97_shuixia_swim_stand01_jimiao";
        } else if tag.contains("m24") {
            return "tongyong@M24_shuixia_swim_stand01_jimiao";
        } else if tag.contains("mg4") {
            return "tongyong@MG4_shuixia_swim_stand01_jimiao";
        }
        return match stance {
            WeaponStance::Pistol => "tongyong@shouqiang_shuixia_swim_stand01_jimiao",
            WeaponStance::Shotgun => "tongyong@wq_sdq_2_shuixia_swim_stand01_jimiao",
            WeaponStance::Smg => "tongyong@wq_cfq_1_shuixia_swim_stand01_jimiao",
            _ => "tongyong@m4_shuixia_swim_stand01_jimiao",
        };
    }
    if tag.contains("qbz97") {
        "tongyong@QBZ97_shuixia_swim_front01_jimiao"
    } else if tag.contains("nu") {
        "tongyong@nu_shuixia_swim_front01"
    } else {
        match stance {
            WeaponStance::Pistol => "tongyong@shouqiang_shuixia_swim_front01_jimiao",
            WeaponStance::Shotgun => "tongyong@wq_sdq_2_shuixia_swim_front01_jimiao",
            WeaponStance::Smg => "tongyong@wq_cfq_1_shuixia_swim_front01_jimiao",
            WeaponStance::MachineGun => "tongyong@MG4_shuixia_swim_front01_jimiao",
            _ => "tongyong@m4_shuixia_swim_front01_jimiao",
        }
    }
}

fn resolve_underwater_shoot_clip(gun_opt: Option<&GunCfgEntry>, stance: WeaponStance) -> &'static str {
    let tag = gun_opt
        .map(|g| g.anim_swim_shoot.to_ascii_lowercase())
        .unwrap_or_default();
    if tag.contains("qbz97") {
        "tongyong@QBZ97_shuixia_swim_attack_jimiao"
    } else if tag.contains("lewis") {
        "tongyong@wq_lewis_10001_shuixia_swim_attack_jimiao"
    } else if tag.contains("m24") {
        "tongyong@M24_shuixia_swim_attack_jimiao"
    } else {
        match stance {
            WeaponStance::Pistol => "tongyong@shouqiang_shuixia_swim_attack_jimiao",
            WeaponStance::Shotgun => "tongyong@wq_sdq_2_shuixia_swim_attack_jimiao",
            WeaponStance::Smg => "tongyong@wq_cfq_1_shuixia_swim_attack_jimiao",
            WeaponStance::MachineGun => "tongyong@MG4_shuixia_swim_attack_jimiao",
            _ => "tongyong@m4_shuixia_swim_attack_jimiao",
        }
    }
}

fn resolve_underwater_reload_clip(gun_opt: Option<&GunCfgEntry>, stance: WeaponStance) -> &'static str {
    if gun_opt.is_some_and(|g| g.id == crate::weapons::HARPOON_ID) {
        return "tongyong@yuchaqiang_zhan_huandan01";
    }
    let tag = gun_opt
        .map(|g| g.anim_swim_reload.to_ascii_lowercase())
        .unwrap_or_default();
    if tag.contains("qbz97") {
        "tongyong@QBZ97_shuixia_swim_back_huandan02"
    } else if tag.contains("mg4") {
        "tongyong@MG4_shuixia_swim_front_huandan02"
    } else if tag.contains("lewis") {
        "tongyong@wq_lewis_10001_shuixia_swim_front_huandan02"
    } else {
        match stance {
            WeaponStance::Shotgun => "tongyong@SPAS12_shuixia_swim_front_huandan01",
            WeaponStance::Smg => "chongfengqiang_shuixia_swim_front01_huandan02",
            _ => "tongyong@jujiqiang_shuixia_swim_back_huandan02",
        }
    }
}

/// Local hero controller attached to [`LocalArenaAvatar`] (`PlayerController.cs` parity).
#[derive(Component, Debug, Default)]
pub struct PlayerController {
    pub crouch_toggled: bool,
    pub prone_toggled: bool,
    pub aiming: bool,
    /// The sight looked through: a gun with one is aimed through it and in no other way.
    pub sight: Option<Optic>,
    /// `btn_kaijing` is held down, or has been clicked since the last frame.
    pub(crate) aim_button: bool,
    pub(crate) aim_button_clicked: bool,
    aim_button_was: bool,
    aim_gesture: crate::settings::AimGesture,
    /// The slot and item the aim was last decided for.
    aimed_with: Option<(usize, HotbarItem)>,
    pub reloading: bool,
    pub ads_blend: f32,
    pub recoil_pitch: f32,
    pub recoil_yaw: f32,
    pub melee_flash_secs: f32,
    /// The latest swing, and how many there have been.
    pub(crate) swing: Option<Swing>,
    pub(crate) swings: u32,
    pub firing_hold_secs: f32,
    pub last_active_slot: usize,
    pub emote_cursor: usize,
    pub was_grounded: bool,
    pub smoke_aim_override: Option<bool>,
}

impl PlayerController {
    /// Decides the aim from its one control, right mouse or `btn_kaijing`, and
    /// the sight it looks through. A reload, a roll or other use of the hands,
    /// another slot, water, a vehicle and a screen shut it.
    #[allow(clippy::too_many_arguments)]
    fn update_aim(
        &mut self,
        survival: &SurvivalSessionState,
        attached: Option<i32>,
        cannot: bool,
        mode: u8,
        key_held: bool,
        key_pressed: bool,
        dt: f32,
    ) {
        let in_hand = (survival.active_slot, survival.active_item());
        // [DESIGNED] every reload shuts it; the original keeps it through a bolt or shell reload.
        let may = matches!(in_hand.1, HotbarItem::Firearm(_))
            && !cannot
            && !survival.hands_busy()
            && !survival.in_water
            && survival.downed_secs <= 0.0
            && survival.driving_vehicle_id == 0
            && !survival.screen_blocks_input()
            && !survival.modal_cursor;
        if !may || self.aimed_with != Some(in_hand) {
            self.aim_gesture = default();
        }
        self.aimed_with = Some(in_hand);
        let button_pressed = !self.aim_button_was && (self.aim_button || self.aim_button_clicked);
        self.aim_button_was = self.aim_button;
        self.aim_button_clicked = false;
        self.aiming = may
            && self.aim_gesture.update(mode, key_held || self.aim_button, key_pressed || button_pressed, dt);
        self.sight = self.aiming.then(|| Optic::equipped(in_hand.1, attached)).flatten();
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
pub(crate) struct OtherPlayerWeaponMount {
    player_id: u16,
    held_id: u16,
}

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
    bag: Res<'w, crate::bag_mgr::BagMgr>,
    client: Res<'w, NetClientState>,
    time: Res<'w, Time>,
    keys: Res<'w, ButtonInput<KeyCode>>,
    actions: Res<'w, crate::settings::GameActions>,
    configs: Res<'w, GameConfigs>,
    profile: Res<'w, crate::config::PlayerProfileSave>,
    survival: ResMut<'w, SurvivalSessionState>,
    gun_opt: Option<Res<'w, ActiveGunController>>,
    audio_opt: Option<ResMut<'w, crate::audio_mgr::AudioManager>>,
}

fn update_local_player_controller_system(
    mut ctx: LocalPlayerCtrlCtx,
    mut q: Query<
        (
            &mut BasePlayerController,
            &mut PlayerController,
            &mut CharacterAnimDriver,
        ),
        With<LocalArenaAvatar>,
    >,
) {
    let dt = ctx.time.delta_secs();
    let modal_open = ctx.survival.screen_blocks_input();
    let driving = ctx.survival.driving_vehicle_id != 0;

    for (mut base, mut pc, mut driver) in &mut q {
        pc.melee_flash_secs = (pc.melee_flash_secs - dt).max(0.0);

        if driving || ctx.survival.in_water {
            pc.crouch_toggled = false;
            pc.prone_toggled = false;
        } else if !modal_open && pc.smoke_aim_override.is_none() {
            if ctx.actions.down(7) {
                pc.crouch_toggled = !pc.crouch_toggled;
                if pc.crouch_toggled {
                    pc.prone_toggled = false;
                }
            }
            if ctx.actions.down(8) {
                pc.prone_toggled = !pc.prone_toggled;
                if pc.prone_toggled {
                    pc.crouch_toggled = false;
                }
            }
        }
        let reloading = ctx.gun_opt.as_deref().is_some_and(|g| g.reloading_secs > 0.0);
        let (was_aiming, was_sighted) = (pc.aiming, pc.sight.is_some());
        if let Some(aim) = pc.smoke_aim_override {
            let item = ctx.survival.active_item();
            pc.aiming = aim && matches!(item, HotbarItem::Firearm(_));
            pc.sight = pc.aiming.then(|| Optic::equipped(item, ctx.bag.equipped_optic_id)).flatten();
        } else {
            let dead = ctx.client.local_player_state().is_some() && ctx.client.hp == 0;
            pc.update_aim(
                &ctx.survival,
                ctx.bag.equipped_optic_id,
                reloading || dead,
                crate::settings::setting_value(&ctx.profile, "OptionsKaijingMode") as u8,
                ctx.actions.held(22),
                ctx.actions.down(22),
                dt,
            );
            // `Gun.OpenJiMiao` and its closing, cfg.SoundCfg 155 and 154.
            if pc.aiming != was_aiming
                && let Some(ref mut au) = ctx.audio_opt
            {
                au.play_2d(if pc.aiming { "8bei_kai" } else { "8bei_guan" }, 0.6);
            }
        }

        let target_ads = if pc.aiming { 1.0 } else { 0.0 };
        // The sight opens and shuts at once, as the original's camera does.
        if pc.smoke_aim_override.is_some() || pc.sight.is_some() || was_sighted {
            pc.ads_blend = target_ads;
        } else {
            pc.ads_blend += (target_ads - pc.ads_blend) * (dt * 14.0).clamp(0.0, 1.0);
        }

        base.in_vehicle = driving;
        base.driving_vehicle_clip = if driving {
            ctx.client
                .vehicles
                .get(&ctx.survival.driving_vehicle_id)
                .map(|v| v.kind.driver_anim_clip())
        } else {
            None
        };
        if let Some(local) = ctx.client.local_player_state() {
            base.hp = ctx.client.hp;
            let now_grounded = local.anim_state != PLAYER_ANIM_JUMP;
            if !now_grounded && pc.was_grounded {
                base.jump_up_secs = 0.24;
            } else if now_grounded && !pc.was_grounded {
                base.landing_secs = 0.22;
            }
            pc.was_grounded = now_grounded;
            base.grounded = now_grounded;
        }
        base.jump_up_secs = (base.jump_up_secs - dt).max(0.0);
        base.landing_secs = (base.landing_secs - dt).max(0.0);
        base.consumable_secs = (base.consumable_secs - dt).max(0.0);
        base.hand_clip = if ctx.survival.downed_secs > 0.0 {
            // The crawl stays on one who works his own defibrillator.
            None
        } else if ctx.survival.drink_secs > 0.0 {
            Some("kongshou_zhan_heshui")
        } else {
            (ctx.survival.using_item != 0).then_some(if pc.prone_toggled {
                "kongshou_pa_dabengdai01"
            } else {
                "kongshou_zhan_dabengdai01"
            })
        };
        base.inspect_secs = (base.inspect_secs - dt).max(0.0);
        base.equip_secs = (base.equip_secs - dt).max(0.0);
        base.emote_secs = (base.emote_secs - dt).max(0.0);
        if pc.last_active_slot != ctx.survival.active_slot {
            pc.last_active_slot = ctx.survival.active_slot;
            base.equip_secs = 0.34;
            base.inspect_secs = 0.0;
            base.emote_secs = 0.0;
        }
        if !modal_open && !driving && !ctx.survival.in_water {
            if ctx.keys.just_pressed(KeyCode::KeyJ) {
                base.inspect_secs = 2.45;
                base.emote_secs = 0.0;
            }
            if ctx.keys.just_pressed(KeyCode::KeyY) && !ctx.configs.action_cfgs.is_empty() {
                let idx = pc.emote_cursor % ctx.configs.action_cfgs.len();
                pc.emote_cursor = pc.emote_cursor.wrapping_add(1);
                let act = &ctx.configs.action_cfgs[idx];
                base.active_emote_clip = Some(act.path.clone());
                base.emote_secs = act.time.clamp(2.5, 14.5);
                base.inspect_secs = 0.0;
                let short = act.path.rsplit('.').next().unwrap_or(&act.path);
                let missing = if crate::actor_rig::EMOTES_WITHOUT_CLIP.contains(&act.id) { " - no animation of its own" } else { "" };
                ctx.survival.status_banner =
                    format!("Emote [{}/{}]: {short}{missing} ([Y] Next)", idx + 1, ctx.configs.action_cfgs.len());
                ctx.survival.status_banner_secs = 2.2;
            }
        }
        base.aiming = pc.aiming;
        base.reloading = reloading;
        pc.reloading = base.reloading;
        base.melee_attacking = pc.melee_flash_secs > 0.0;
        base.swing = pc.swing.filter(|_| base.melee_attacking);
        // A roll is shown as a crouch until its clip is exported [designed].
        if ctx.survival.rolling {
            pc.prone_toggled = false;
        }
        base.downed = ctx.survival.downed_secs > 0.0;
        base.posture = if base.downed {
            PlayerPosture::Prone
        } else if ctx.survival.underwater {
            PlayerPosture::Underwater
        } else if ctx.survival.in_water {
            PlayerPosture::Swim
        } else if pc.prone_toggled {
            PlayerPosture::Prone
        } else if pc.crouch_toggled || ctx.survival.rolling {
            PlayerPosture::Crouch
        } else {
            PlayerPosture::Stand
        };

        let mut fwd = 0.0_f32;
        let mut strafe = 0.0_f32;
        if !modal_open && !driving {
            if ctx.actions.held(1) || ctx.survival.auto_forward {
                fwd += 1.0;
            }
            if ctx.actions.held(2) {
                fwd -= 1.0;
            }
            if ctx.actions.held(4) {
                strafe += 1.0;
            }
            if ctx.actions.held(3) {
                strafe -= 1.0;
            }
        }
        base.move_xz = Vec2::new(strafe, fwd);
        if base.move_xz.length_squared() > 0.01 || pc.aiming || base.reloading || base.melee_attacking {
            base.emote_secs = 0.0;
            base.inspect_secs = 0.0;
        }
        base.sprinting = !modal_open
            && ctx.actions.held(508)
            && crate::world_physics::within_sprint_arc(strafe, fwd);

        let active_item = ctx.survival.active_item();
        let active_gun_cfg = match active_item {
            HotbarItem::Firearm(id) => ctx.configs.guns.iter().find(|gun| gun.id == id),
            _ => None,
        };
        base.stance = match active_item {
            HotbarItem::Firearm(_) => active_gun_cfg
                .map(WeaponStance::from_gun_cfg)
                .unwrap_or(WeaponStance::Rifle),
            HotbarItem::Hammer | HotbarItem::Knife | HotbarItem::Tool(_) => WeaponStance::Melee,
            HotbarItem::Build(_) | HotbarItem::QuickItem(_) | HotbarItem::Empty => {
                WeaponStance::Unarmed
            }
        };
        let firing_now = matches!(active_item, HotbarItem::Firearm(_))
            && ctx.actions.held(21)
            && !modal_open
            && !base.reloading
            && !driving;
        if firing_now {
            pc.firing_hold_secs = 0.20;
        } else {
            pc.firing_hold_secs = (pc.firing_hold_secs - dt).max(0.0);
        }
        base.firing = pc.firing_hold_secs > 0.0;
        // As on the server, aiming and shooting stop a sprint.
        if pc.aiming || base.firing && matches!(active_item, HotbarItem::Firearm(_)) {
            base.sprinting = false;
        }

        let close_cfg = match active_item {
            HotbarItem::Hammer => ctx.configs.close_weapons.iter().find(|c| c.id == 51011),
            HotbarItem::Knife => ctx.configs.close_weapons.iter().find(|c| c.id == 51015),
            HotbarItem::Tool(id) => ctx.configs.close_weapons.iter().find(|c| c.id == id),
            _ => None,
        };
        let (anim_state, pref_clip, loop_clip) =
            base.resolve_preferred_clip_for_sex(ctx.profile.sex_male, active_gun_cfg, close_cfg);
        driver.state = anim_state;
        driver.preferred_clip = pref_clip;
        driver.loop_clip = loop_clip;
        driver.sex_male = ctx.profile.sex_male;
        driver.clip_speed = base.swing.map_or(1.0, |swing| swing.speed);
        driver.restart = pc.swings;
        driver.has_weapon = !driving
            && matches!(
                active_item,
                HotbarItem::Firearm(_) | HotbarItem::Hammer | HotbarItem::Knife | HotbarItem::Tool(_)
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
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    globs_q: Query<&GlobalTransform>,
    weapon_mounts_q: Query<(Entity, &OtherPlayerWeaponMount)>,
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
        let in_vehicle = (net.flags & NetPlayerState::FLAG_IN_VEHICLE) != 0;
        let peer_vehicle = in_vehicle
            .then(|| {
                ctx.client
                    .vehicles
                    .values()
                    .find(|v| v.driver_id == peer.player_id)
            })
            .flatten();

        if let Some(veh) = peer_vehicle {
            let (seat_pos, seat_rot) = veh.driver_seat_world_pose();
            tf.translation = tf.translation.lerp(seat_pos + Vec3::Y * y_off, alpha);
            tf.rotation = tf.rotation.slerp(seat_rot, alpha);
        } else {
            let target = Vec3::new(net.pos[0], net.pos[1] + y_off, net.pos[2]);
            tf.translation = tf.translation.lerp(target, alpha);
            tf.rotation = Quat::from_rotation_y(net.yaw);
        }

        let want_vis = if peer_vehicle.is_some_and(|veh| !veh.kind.exposes_driver_visual()) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *vis != want_vis {
            *vis = want_vis;
        }

        apply_remote_snapshot_motion(&mut peer, &mut base, net, dt);
        base.driving_vehicle_clip = if in_vehicle {
            Some(peer_vehicle.map_or("zaiju_jiashi01", |v| v.kind.driver_anim_clip()))
        } else {
            None
        };

        let close = ctx.configs.close_weapons.iter().find(|close| close.id == i32::from(net.held_item_id));
        let (state, pref, loop_clip) = base.resolve_preferred_clip_for_sex(peer_sex_male, None, close);
        driver.state = state;
        driver.preferred_clip = pref;
        driver.loop_clip = loop_clip;
        driver.clip_speed = base.shown_swing(close).speed;
        driver.sex_male = peer_sex_male;
        driver.has_weapon = !in_vehicle && base.stance.is_gun();
        driver.speed_norm = if base.sprinting { 1.3 } else { 0.85 };

        if peer.lod == OtherPlayerLod::FullRig
            && net.anim_state == PLAYER_ANIM_SHOOT
            && peer.shoot_vfx_cd <= 0.0
        {
            peer.shoot_vfx_cd = 0.35;
            if let Some(ref mut bmgr) = ctx.bullet_mgr_opt {
                let chest_fallback = tf.translation + Vec3::new(0.0, 1.42, 0.0);
                let muzzle = weapon_mounts_q
                    .iter()
                    .find(|(_, mount)| mount.player_id == peer.player_id)
                    .map(|(mount_e, _)| {
                        WeaponState::resolve_equipped_gun_muzzle_pos(
                            entity,
                            &*tf,
                            [mount_e],
                            &children_q,
                            &names_q,
                            &globs_q,
                        )
                    })
                    .or_else(|| {
                        find_hand_socket_entity(entity, &children_q, &names_q)
                            .and_then(|socket| globs_q.get(socket).ok())
                            .map(|gt| gt.transform_point(Vec3::new(0.088, 0.0, -0.44)))
                    })
                    .unwrap_or(chest_fallback);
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
            ..default()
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
    assets: crate::ingame::HandModelAssets,
    client: Res<NetClientState>,
    peers_q: Query<(Entity, &OtherPlayerController, &BasePlayerController, Option<&Children>)>,
    children_q: Query<&Children>,
    names_q: Query<&Name>,
    mounts_q: Query<(Entity, &ChildOf, &OtherPlayerWeaponMount)>,
) {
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
        let swimming = matches!(base.posture, PlayerPosture::Swim | PlayerPosture::Underwater);
        let held_id = client.visible_peers.get(&peer.player_id).map_or(0, |state| state.held_item_id);
        let wanted = if base.in_vehicle || (swimming && i32::from(held_id) != crate::weapons::HARPOON_ID) { 0 } else { held_id };
        if let Some((entity, _, mount)) = mounts_q.iter().find(|(_, parent, _)| parent.parent() == socket) {
            if mount.held_id == wanted { continue; }
            commands.entity(entity).try_despawn();
        }
        if wanted != 0 && let Some(entity) = assets.mount(&mut commands, socket, wanted) {
            commands.entity(entity).insert(OtherPlayerWeaponMount {
                player_id: peer.player_id,
                held_id: wanted,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::protocol::{PLAYER_ANIM_CROUCH_MOVE, PLAYER_ANIM_PRONE_IDLE};

    #[test]
    fn one_aim_goes_into_the_sight_and_what_takes_the_hands_shuts_it() {
        let mut survival = SurvivalSessionState {
            quick_slot_items: [Some(52001), Some(52321), None, None, None, None, None],
            active_slot: 0,
            ..default()
        };
        let mut pc = PlayerController::default();
        // One frame with right mouse pressed (`press`) or nothing, in the click mode.
        let step = |pc: &mut PlayerController, survival: &SurvivalSessionState, attached, cannot, press| {
            pc.update_aim(survival, attached, cannot, 0, press, press, 0.1);
            (pc.aiming, pc.sight)
        };
        assert_eq!(survival.active_item(), HotbarItem::Firearm(52001));
        assert_eq!(step(&mut pc, &survival, Some(53602), false, true), (true, Some(Optic::Four)));
        // A reload shuts it, and it stays shut after the reload.
        assert_eq!(step(&mut pc, &survival, Some(53602), true, false), (false, None));
        assert_eq!(step(&mut pc, &survival, Some(53602), false, false), (false, None));
        // So does a roll.
        assert!(step(&mut pc, &survival, Some(53602), false, true).0);
        survival.rolling = true;
        assert_eq!(step(&mut pc, &survival, Some(53602), false, false), (false, None));
        survival.rolling = false;
        // And another gun in the hand; a new press then goes into its own sight.
        assert!(step(&mut pc, &survival, None, false, true).0);
        survival.active_slot = 1;
        assert_eq!(step(&mut pc, &survival, None, false, false), (false, None));
        assert_eq!(step(&mut pc, &survival, None, false, true), (true, Some(Optic::Vss)));
        // The button aims a gun with no sight, which has no sight view.
        survival.active_slot = 0;
        step(&mut pc, &survival, None, false, false);
        pc.aim_button_clicked = true;
        assert_eq!(step(&mut pc, &survival, None, false, false), (true, None));
    }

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
            held_item_id: 52221,
            flags: NetPlayerState::FLAG_PRONE | NetPlayerState::FLAG_HAS_GUN,
        };
        let mut remote = BasePlayerController::default();
        remote.apply_from_net_state(&net, Vec3::new(10.0, 18.0, -5.0), 0.05);
        assert_eq!(remote.posture, PlayerPosture::Prone);
        assert!(remote.stance.is_gun());
        let (rst, rclip, _) = remote.resolve_preferred_clip(None, None);
        assert_eq!(rst, AnimState::ProneIdle);
        assert_eq!(rclip.as_deref(), Some("jujiqiang_pa_miaozhun_stand01"));

        let net_aim_prone = NetPlayerState {
            flags: NetPlayerState::FLAG_PRONE | NetPlayerState::FLAG_HAS_GUN | NetPlayerState::FLAG_AIMING,
            ..net
        };
        remote.apply_from_net_state(&net_aim_prone, Vec3::new(10.0, 18.0, -5.0), 0.05);
        let (ast, aclip, _) = remote.resolve_preferred_clip(None, None);
        assert_eq!(ast, AnimState::Aim);
        assert_eq!(aclip.as_deref(), Some("jujiqiang_pa_miaozhun_stand01"));
    }

    #[test]
    fn a_held_weapon_shows_no_swing_once_its_swing_has_ended() {
        // The fire button is still down, or was a moment ago with a gun in hand.
        let base = BasePlayerController { stance: WeaponStance::Melee, firing: true, grounded: true, hp: 100, ..default() };
        assert_eq!(base.resolve_preferred_clip(None, None).0, AnimState::Idle);
    }

    #[test]
    fn local_and_remote_prone_transition_uses_both_exported_rigs() {
        let manifest = crate::config::load_manifest_from_disk(&crate::config::resolve_assets_root()).unwrap();
        for male in [true, false] {
            let body = crate::actor_rig::select_character_body(&manifest, male, 0).unwrap();
            let mut base = BasePlayerController { posture: PlayerPosture::Prone, ..default() };
            let mut remote = base.clone();
            let mut peer = OtherPlayerController { player_id: 2, sex_male: male, lod: OtherPlayerLod::FullRig,
                last_pos: Vec3::ZERO, prev_net_pos: Vec3::ZERO, move_hold_secs: 0.0, shoot_vfx_cd: 0.0 };
            for (moving, state, name) in [(true, AnimState::ProneMove, "pa_walk_front01"), (false, AnimState::ProneIdle, "jujiqiang_pa_miaozhun_stand01"), (true, AnimState::ProneMove, "pa_walk_front01")] {
                base.move_xz = if moving { Vec2::Y } else { Vec2::ZERO };
                let net = NetPlayerState { player_id: 2, pos: [0.0; 3], yaw: 0.0, flags: NetPlayerState::FLAG_PRONE, anim_state: base.to_net_anim_state(), held_item_id: 0 };
                apply_remote_snapshot_motion(&mut peer, &mut remote, &net, 0.25);
                for actor in [&base, &remote] {
                    let (animation, preferred, looping) = actor.resolve_preferred_clip_for_sex(male, None, None);
                    assert_eq!((animation, preferred.as_deref(), looping), (state, Some(name), true));
                    assert!(body.animation_names.iter().any(|clip| clip == name));
                }
            }
        }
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
                held_item_id: 0,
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

        // SMG (FAMAS wq_cfq_1) now resolves its authentic native clip in role_animations.glb!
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
        assert_eq!(smg_clip.as_deref(), Some("wq_cfq_1_zhan_miaozhun_stand01"));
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
            held_item_id: 0,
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
