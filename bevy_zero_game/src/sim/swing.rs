//! The swing of a close weapon: the clip it plays, how long it takes and when the blow lands.
//! Which clip a weapon takes is `AttackState`'s choice [observed]; lengths are the clips' and
//! blows their `EnableNearWeapon` or `DoHandAttack` events [observed `animationbundle.ab`].
//! That one swing lasts its clip over the state's speed is inferred.

use crate::net::protocol::TICK_HZ;

/// The bare hand, as an item id.
pub(crate) const HAND: i32 = 0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Swing {
    pub clip: &'static str,
    /// The speed of the clip's state.
    pub speed: f32,
    /// Seconds from the start of this swing to the start of the next.
    pub secs: f32,
    /// Seconds from the start to the blow.
    pub hit_secs: f32,
    /// A machine tool works on while the button is held, and its clip goes round.
    pub repeats: bool,
}

/// How the one who swings stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Pose {
    pub crouched: bool,
    pub moving: bool,
    pub airborne: bool,
    pub swimming: bool,
}

/// A swing of a clip `length` seconds long at speed 1 whose blow is at `hit`.
const fn at(clip: &'static str, length: f32, hit: f32) -> Swing {
    Swing { clip, speed: 1.0, secs: length, hit_secs: hit, repeats: false }
}

/// The same, played at `speed`.
const fn fast(clip: &'static str, speed: f32, length: f32, hit: f32) -> Swing {
    Swing { clip, speed, secs: length / speed, hit_secs: hit / speed, repeats: false }
}

/// [observed `ConstsBs` `SAW_ATTACK_FQT`, the class inferred] The collector strikes this often.
const MACHINE_SECS: f32 = 0.333;

/// The collector, which `cfg.CloseWeaponCfg` marks as needing no click.
const fn machine(clip: &'static str) -> Swing {
    Swing { clip, speed: 1.0, secs: MACHINE_SECS, hit_secs: MACHINE_SECS, repeats: true }
}

const FIST: [Swing; 2] = [at("kongshou_zhan_attack01", 0.6, 0.314), at("kongshou_zhan_attack02", 0.533, 0.072)];
const FIST_JUMPING: [Swing; 1] = [at("kongshou_zhan_run_jump_attack01", 1.0, 0.356)];
const FIST_SWIMMING: [Swing; 2] = [
    at("tongyong@kongshou_shuixia_swim_attack01", 0.6, 0.333),
    at("tongyong@kongshou_shuixia_swim_attack02", 0.533, 0.3),
];
const AXE: [Swing; 1] = [at("fu_zhan_attack_01", 1.267, 0.628)];
const PICK: [Swing; 1] = [at("gao_zhan_attack01", 1.267, 0.587)];
const TOOL_CROUCHED: [Swing; 1] = [at("gao_dun_attack01", 1.267, 0.626)];
const BLADE: [Swing; 2] = [at("dao_zhan_attack01", 0.9, 0.481), at("dao_zhan_attack02", 0.9, 0.488)];
const BLADE_STILL: [Swing; 2] = [at("dao_zhan_attack01_1", 1.167, 0.335), at("dao_zhan_attack02_1", 1.3, 0.398)];
const HAMMER: [Swing; 2] = [
    at("shuangshouchui_zhan_attack01", 1.633, 0.578),
    at("shuangshouchui_zhan_attack02", 1.633, 0.622),
];
const HAMMER_CROUCHED: [Swing; 2] = [
    at("shuangshouchui_dun_attack01", 1.633, 0.577),
    at("shuangshouchui_dun_attack02", 1.633, 0.62),
];
const KNIFE: [Swing; 2] = [
    fast("tongyong@bishou_zhan_attack01", 1.5, 1.033, 0.5),
    fast("tongyong@bishou_zhan_attack02", 1.5, 1.0, 0.5),
];
const KNIFE_CROUCHED: [Swing; 2] = [
    fast("tongyong@bishou_dun_attack01", 1.5, 1.2, 0.5),
    fast("tongyong@bishou_dun_attack02", 1.5, 1.167, 0.5),
];
const COLLECTOR: [Swing; 1] = [machine("caijizhuangzhi_zhan_caiji01")];
const COLLECTOR_CROUCHED: [Swing; 1] = [machine("caijizhuangzhi_dun_caiji01")];

/// The swings that `item` takes turns through in `pose`.
fn swings(item: i32, pose: Pose) -> &'static [Swing] {
    match item {
        HAND if pose.swimming => &FIST_SWIMMING,
        HAND if pose.airborne => &FIST_JUMPING,
        HAND => &FIST,
        55107 if pose.crouched => &COLLECTOR_CROUCHED,
        55107 => &COLLECTOR,
        51015 if pose.crouched => &KNIFE_CROUCHED,
        51015 => &KNIFE,
        51011 | 51018 | 51019 if pose.crouched => &HAMMER_CROUCHED,
        51011 | 51018 | 51019 => &HAMMER,
        // On the move a one-hand tool is swung as any blade is.
        _ if pose.moving => &BLADE,
        55001..=55003 | 55006..=55009 if pose.crouched => &TOOL_CROUCHED,
        55001..=55003 | 55007..=55009 => &AXE,
        55006 => &PICK,
        _ if pose.crouched => &BLADE,
        _ => &BLADE_STILL,
    }
}

/// The swing number `turn` of `item` in `pose`. [designed] The original picks at random
/// between two; they take turns here.
pub(crate) fn swing(item: i32, pose: Pose, turn: u32) -> Swing {
    let all = swings(item, pose);
    all[turn as usize % all.len()]
}

/// Every swing `item` has, in whatever pose.
fn every_swing(item: i32) -> impl Iterator<Item = &'static Swing> {
    (0..16_u8).flat_map(move |bits| {
        let on = |bit: u8| bits & (1 << bit) != 0;
        swings(item, Pose { crouched: on(0), moving: on(1), airborne: on(2), swimming: on(3) })
    })
}

/// [designed] How long taking up another weapon takes, which ends what is left of a swing.
pub(crate) const SWITCH_SECS: f32 = 0.34;
/// [designed] The share of the client's timing that the server asks for, as two blows may
/// reach it closer together than they were struck.
const SERVER_SHARE: f32 = 0.9;

/// The fewest ticks from a blow of `last` to a blow of `item`.
pub(crate) fn min_ticks(last: i32, item: i32) -> u32 {
    let rest = every_swing(last).map(|swing| swing.secs - swing.hit_secs).fold(f32::MAX, f32::min);
    let rest = if last == item { rest } else { rest.min(SWITCH_SECS) };
    let wind_up = every_swing(item).map(|swing| swing.hit_secs).fold(f32::MAX, f32::min);
    ((rest + wind_up) * SERVER_SHARE * TICK_HZ as f32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The length of each clip of the installed `role_animations.glb`.
    fn clip_lengths() -> std::collections::HashMap<String, f32> {
        let glb = std::fs::read(crate::config::resolve_assets_root().join("models/role_animations.glb")).unwrap();
        let size = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let json: serde_json::Value = serde_json::from_slice(&glb[20..20 + size]).unwrap();
        let end = |sampler: &serde_json::Value| {
            json["accessors"][sampler["input"].as_u64().unwrap() as usize]["max"][0].as_f64().unwrap() as f32
        };
        json["animations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|clip| {
                let length = clip["samplers"].as_array().unwrap().iter().map(end).fold(0.0, f32::max);
                (clip["name"].as_str().unwrap().to_owned(), length)
            })
            .collect()
    }

    #[test]
    fn every_swing_has_its_clip_and_lasts_as_long_as_it() {
        let lengths = clip_lengths();
        for item in [HAND, 51001, 51011, 51015, 55001, 55002, 55003, 55006, 55007, 55107] {
            for swing in every_swing(item) {
                let length = lengths.get(swing.clip).unwrap_or_else(|| panic!("no clip {}", swing.clip));
                if !swing.repeats {
                    assert!((swing.secs * swing.speed - length).abs() < 0.01, "{} is {length} s", swing.clip);
                    assert!(swing.hit_secs < swing.secs, "{}", swing.clip);
                }
            }
        }
    }

    #[test]
    fn a_weapon_swings_its_own_clip_for_how_one_stands() {
        let still = Pose::default();
        let crouched = Pose { crouched: true, ..still };
        let moving = Pose { moving: true, ..still };
        let jumping = Pose { airborne: true, ..still };
        for (item, pose, clip) in [
            (HAND, still, "kongshou_zhan_attack01"),
            (HAND, jumping, "kongshou_zhan_run_jump_attack01"),
            (55001, still, "fu_zhan_attack_01"),
            (55001, jumping, "fu_zhan_attack_01"),
            (55001, crouched, "gao_dun_attack01"),
            (55001, moving, "dao_zhan_attack01"),
            (55006, still, "gao_zhan_attack01"),
            (51011, moving, "shuangshouchui_zhan_attack01"),
            (51011, crouched, "shuangshouchui_dun_attack01"),
            (51015, still, "tongyong@bishou_zhan_attack01"),
            (51015, crouched, "tongyong@bishou_dun_attack01"),
            (55107, still, "caijizhuangzhi_zhan_caiji01"),
        ] {
            assert_eq!(swing(item, pose, 0).clip, clip, "{item} {pose:?}");
        }
        // Knife 0.69 s with the blow at 0.33 s, stone axe 1.27 s and 0.63 s.
        let (knife, axe) = (swing(51015, still, 0), swing(55001, still, 0));
        assert!((knife.secs - 0.689).abs() < 0.001 && (knife.hit_secs - 0.333).abs() < 0.001);
        assert_eq!((axe.secs, axe.hit_secs), (1.267, 0.628));
        assert_eq!(swing(51015, still, 1).clip, "tongyong@bishou_zhan_attack02");
    }
}
