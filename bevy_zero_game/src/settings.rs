use std::collections::HashSet;

use bevy::{input::InputSystems, prelude::*};

use crate::config::{GameConfigs, PcKeyCodeEntry, PlayerProfileSave};

pub struct SettingsPlugin;

impl Plugin for SettingsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameActions>().add_systems(
            PreUpdate,
            sample_actions.after(InputSystems).run_if(in_state(crate::states::AppState::InGame)),
        );
    }
}

pub fn setting_value(profile: &PlayerProfileSave, key: &str) -> f32 {
    let preset = profile.quality_tier.min(2);
    let custom = profile.native_settings.get("QualityLevel") == Some(&4.0);
    match key {
        "music_vol" => profile.music_volume,
        "sfx_vol" => profile.sfx_volume,
        // [DESIGNED] Our own setting, a multiplier on the camera distance.
        "camera_distance" => profile.native_settings.get(key).copied().unwrap_or(1.0).clamp(0.5, 3.0),
        "FrameRateQuality" => f32::from(profile.fps_tier),
        "RenderQuality" if !custom => f32::from(1 + 2 * preset),
        "ShadowQuality" if !custom => f32::from(1 + preset),
        "SkyQuality" if !custom => f32::from(1 + preset),
        "WaterQuality" if !custom => f32::from(1 + preset),
        "ResolutionKey" if !custom => f32::from(preset),
        "CameraSMAAKey" if !custom => 0.,
        _ => profile.native_settings.get(key).copied().unwrap_or_else(|| match key {
            "QualityLevel" | "ResolutionKey" => f32::from(preset),
            "RenderQuality" => f32::from(1 + 2 * preset),
            "ShadowQuality" | "SkyQuality" | "WaterQuality" => f32::from(1 + preset),
            "LeftShootMode" | "OptionsKaijingMode" => 2.,
            "SensitivityLevel" | "AutoFood" | "AutoDrink" | "AutoMedicine" | "micValume" | "speakerVlume" | "OpenNameKey" | "PasswordLockKey" => 1.,
            key if key.starts_with("Gather_scp_") => 1.,
            key if key.starts_with("m_") => 0.5,
            _ => 0.,
        }),
    }
}

pub fn set_slider(profile: &mut PlayerProfileSave, key: &str, value: f32) {
    if !value.is_finite() { return; }
    let value = value.clamp(0., if matches!(key, "micValume" | "speakerVlume") { 2. } else { 1. });
    match key {
        "music_vol" => profile.music_volume = value,
        "sfx_vol" => profile.sfx_volume = value,
        _ => {
            if key.starts_with("m_sensitivity_") || key.starts_with("m_free_view_") || key.starts_with("m_gyro_") {
                profile.native_settings.insert("SensitivityLevel".into(), 3.);
            }
            profile.native_settings.insert(key.into(), value);
        }
    }
}

/// The player's multipliers on mouse look. In a sight its own slider `sight`
/// stands for both axes; a third-person aim changes nothing.
pub fn look_gain(profile: &PlayerProfileSave, free: bool, sight: Option<&str>) -> Vec2 {
    let gain = |key: &str| (2. * setting_value(profile, key)).clamp(0.05, 2.);
    if let Some(slider) = sight {
        return Vec2::splat(gain(slider));
    }
    let (horizontal, vertical) = if free { ("m_free_view_horizontal", "m_free_view_vertical") }
        else { ("m_sensitivity_horizontal", "m_sensitivity_vertical") };
    Vec2::new(gain(horizontal), gain(vertical))
}

#[derive(Debug, Default)]
pub struct AimGesture { latched: bool, held_secs: Option<f32> }

impl AimGesture {
    pub fn update(&mut self, mode: u8, held: bool, pressed: bool, delta: f32) -> bool {
        match mode {
            0 => if pressed { self.latched = !self.latched; },
            // Only a press opens it, so that what shut it keeps it shut.
            1 => self.latched = (self.latched || pressed) && held,
            // `HandlerKaijingType`: a press while aimed shuts at once; else it opens,
            // and a release 0.3 s or more later shuts.
            _ => {
                if pressed {
                    self.latched = !self.latched;
                    self.held_secs = self.latched.then_some(0.);
                }
                if let Some(time) = &mut self.held_secs {
                    if held {
                        *time += delta;
                    } else {
                        self.latched = *time < 0.3;
                        self.held_secs = None;
                    }
                }
            }
        }
        self.latched
    }
}

pub fn chord_for<'a>(profile: &'a PlayerProfileSave, cfg: &'a PcKeyCodeEntry, slot: usize) -> &'a [i32] {
    profile.native_keybinds.get(&cfg.id).and_then(|slots| slots.get(slot)).map(Vec::as_slice)
        .unwrap_or(if slot == 0 { &cfg.keycode } else { &[] })
}

fn key_label(code: i32) -> String {
    match code {
        0 => String::new(),
        8 => "Backspace".into(),
        9 => "Tab".into(),
        13 => "Enter".into(),
        27 => "Esc".into(),
        32 => "Space".into(),
        127 => "Delete".into(),
        273 => "Up".into(),
        274 => "Down".into(),
        275 => "Right".into(),
        276 => "Left".into(),
        277 => "Insert".into(),
        278 => "Home".into(),
        279 => "End".into(),
        280 => "Page Up".into(),
        281 => "Page Down".into(),
        282..=296 => format!("F{}", code - 281),
        303 | 304 => "Shift".into(),
        305 | 306 => "Ctrl".into(),
        307 | 308 => "Alt".into(),
        323 => "Mouse 1".into(),
        324 => "Mouse 2".into(),
        325..=327 => format!("Mouse {}", code - 322),
        33..=126 => char::from_u32(code as u32)
            .unwrap()
            .to_ascii_uppercase()
            .to_string(),
        _ => code.to_string(),
    }
}

/// A key combination as the screens show it; empty when nothing is bound.
pub fn chord_label(chord: &[i32]) -> String {
    chord.iter().map(|&code| key_label(code)).filter(|part| !part.is_empty()).collect::<Vec<_>>().join("+")
}

/// The key a prompt names for an action of cfg.PCKeyCodeCfg: its first binding,
/// else its second, else a dash [DESIGNED].
pub fn action_label(configs: &GameConfigs, profile: &PlayerProfileSave, id: i32) -> String {
    configs.pc_key_codes.iter().find(|row| row.id == id)
        .and_then(|row| (0..2).map(|slot| chord_label(chord_for(profile, row, slot))).find(|label| !label.is_empty()))
        .unwrap_or_else(|| "—".to_owned())
}

pub fn playable_action(id: i32) -> bool {
    matches!(id, 1..=4 | 6..=11 | 20..=24 | 305 | 500 | 501 | 508 | 600..=608 | 700..=721 | 800 | 802..=805 | 900..=904)
}

/// cfg.ItemCfg `type` of the medicines.
const MEDICINE_ITEM_TYPE: i32 = 32;

/// The HP a medicine gives to a player of `max_hp`: cfg.ItemCfg extras[0] plus
/// extras[3] per cent of the maximum. `None` for anything that heals nothing.
pub fn medicine_heal(item: &crate::config::ItemCfgEntry, max_hp: u16) -> Option<u16> {
    if !item.can_use || item.item_type != MEDICINE_ITEM_TYPE { return None; }
    let value = |index: usize| item.extras.get(index).copied().filter(|v| v.is_finite()).unwrap_or(0.);
    let heal = value(0) + value(3) * f32::from(max_hp) / 100.;
    (heal >= 1.).then_some(heal as u16)
}

/// What a food or drink changes: cfg.ItemCfg extras[0] HP, extras[1] hunger,
/// extras[7] water. Some dishes take away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nutrition {
    pub hp: f32,
    pub food: f32,
    pub water: f32,
}

pub fn nutrition(item: &crate::config::ItemCfgEntry) -> Option<Nutrition> {
    if !item.can_use || item.item_type != 124 { return None; }
    let value = |index: usize| item.extras.get(index).copied().filter(|v| v.is_finite()).unwrap_or(0.);
    let nutrition = Nutrition { hp: value(0), food: value(1), water: value(7) };
    [nutrition.hp, nutrition.food, nutrition.water].iter().any(|v| *v != 0.).then_some(nutrition)
}

pub fn quick_supply(configs: &GameConfigs, inventory: &std::collections::BTreeMap<i32, i32>, water: bool) -> Option<i32> {
    inventory.iter().filter(|(_, count)| **count > 0).filter_map(|(id, _)| {
        let supply = nutrition(configs.item_cfgs.iter().find(|item| item.id == *id)?)?;
        let gain = if water { supply.water } else { supply.food };
        (gain > 0.).then_some((*id, gain))
    }).max_by(|left, right| left.1.total_cmp(&right.1)).map(|(id, _)| id)
}

pub fn bind_chord(profile: &mut PlayerProfileSave, configs: &GameConfigs, id: i32, slot: usize, chord: Vec<i32>) -> Result<(), String> {
    let cfg = configs.pc_key_codes.iter().find(|row| row.id == id && playable_action(id) && slot < 2).ok_or("Unavailable action")?;
    let context = |row: &PcKeyCodeEntry| match row.key_type { 1 | 7 | 9 => 1, other => other };
    if !chord.is_empty() && let Some(conflict) = configs.pc_key_codes.iter().find(|other| {
        playable_action(other.id) && context(other) == context(cfg) && (0..2).any(|other_slot|
            (other.id != id || other_slot != slot) && chord_for(profile, other, other_slot) == chord)
    }) { return Err(conflict.func_name.clone()); }
    let slots = profile.native_keybinds.entry(id).or_insert_with(|| vec![cfg.keycode.clone(), Vec::new()]);
    slots.resize(2, Vec::new());
    slots[slot] = chord;
    Ok(())
}

pub fn unity_key(key: KeyCode) -> Option<i32> {
    use KeyCode::*;
    const LETTERS: [KeyCode; 26] = [KeyA,KeyB,KeyC,KeyD,KeyE,KeyF,KeyG,KeyH,KeyI,KeyJ,KeyK,KeyL,KeyM,KeyN,KeyO,KeyP,KeyQ,KeyR,KeyS,KeyT,KeyU,KeyV,KeyW,KeyX,KeyY,KeyZ];
    const DIGITS: [KeyCode; 10] = [Digit0,Digit1,Digit2,Digit3,Digit4,Digit5,Digit6,Digit7,Digit8,Digit9];
    const FUNCTION: [KeyCode; 15] = [F1,F2,F3,F4,F5,F6,F7,F8,F9,F10,F11,F12,F13,F14,F15];
    for (first, keys) in [(97, LETTERS.as_slice()), (48, DIGITS.as_slice()), (282, FUNCTION.as_slice())] {
        if let Some(index) = keys.iter().position(|code| *code == key) { return Some(first + index as i32); }
    }
    Some(match key {
        Backspace=>8, Tab=>9, Enter=>13, Space=>32, Quote=>39, Comma=>44, Minus=>45, Period=>46, Slash=>47,
        Semicolon=>59, Equal=>61, BracketLeft=>91, Backslash=>92, BracketRight=>93, Backquote=>96, Delete=>127,
        ArrowUp=>273, ArrowDown=>274, ArrowRight=>275, ArrowLeft=>276, Insert=>277, Home=>278, End=>279,
        PageUp=>280, PageDown=>281, ShiftLeft|ShiftRight=>304, ControlLeft|ControlRight=>306, AltLeft|AltRight=>308,
        _ => return None,
    })
}

pub fn unity_mouse(button: MouseButton) -> Option<i32> {
    Some(match button { MouseButton::Left=>323, MouseButton::Right=>324, MouseButton::Middle=>325, MouseButton::Back=>326, MouseButton::Forward=>327, _=>return None })
}

#[derive(Resource, Default)]
pub struct GameActions {
    held: HashSet<i32>,
    down: HashSet<i32>,
}

impl GameActions {
    pub fn held(&self, id: i32) -> bool { self.held.contains(&id) }
    pub fn down(&self, id: i32) -> bool { self.down.contains(&id) }

    fn sample(&mut self, configs: &GameConfigs, profile: &PlayerProfileSave, held: &[i32], down: &[i32]) {
        self.held.clear(); self.down.clear();
        for cfg in configs.pc_key_codes.iter().filter(|cfg| playable_action(cfg.id)) {
            for slot in 0..2 {
                let Some((&terminal, modifiers)) = chord_for(profile, cfg, slot).split_last() else { continue; };
                if terminal == 0 || !modifiers.iter().all(|code| held.contains(code)) { continue; }
                if !matches!(terminal, 304|306|308) && [306,308].iter().any(|code| held.contains(code) && !modifiers.contains(code)) { continue; }
                if held.contains(&terminal) { self.held.insert(cfg.id); }
                if down.contains(&terminal) { self.down.insert(cfg.id); }
            }
        }
    }
}

pub(crate) fn sample_actions(keys: Res<ButtonInput<KeyCode>>, mouse: Res<ButtonInput<MouseButton>>, configs: Res<GameConfigs>, profile: Res<PlayerProfileSave>, mut actions: ResMut<GameActions>) {
    let held: Vec<_> = keys.get_pressed().copied().filter_map(unity_key).chain(mouse.get_pressed().copied().filter_map(unity_mouse)).collect();
    let down: Vec<_> = keys.get_just_pressed().copied().filter_map(unity_key).chain(mouse.get_just_pressed().copied().filter_map(unity_mouse)).collect();
    actions.sample(&configs, &profile, &held, &down);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_binding_slots_drive_input_and_conflicts_leave_them_untouched() {
        let configs = crate::config::load_small_configs_for_tests();
        let mut profile = PlayerProfileSave::default();
        let cfg = configs.pc_key_codes.iter().find(|row| row.id == 24).unwrap();
        let chord = vec![306, unity_mouse(MouseButton::Back).unwrap()];
        bind_chord(&mut profile, &configs, 24, 1, chord.clone()).unwrap();
        assert!(bind_chord(&mut profile, &configs, 1, 0, chord.clone()).is_err());
        assert!(bind_chord(&mut profile, &configs, 24, 2, vec![90]).is_err());
        let mut actions = GameActions::default();
        actions.sample(&configs, &profile, &[326], &[326]);
        assert!(!actions.down(24));
        actions.sample(&configs, &profile, &chord, &[326]);
        assert!(actions.down(24) && actions.held(24));
        actions.sample(&configs, &profile, &[109], &[]);
        assert!(actions.held(24) && !actions.down(24));
        bind_chord(&mut profile, &configs, 24, 0, vec![]).unwrap();
        assert!(chord_for(&profile, cfg, 0).is_empty());
        assert_eq!(chord_for(&profile, cfg, 1), chord);
    }

    #[test]
    fn each_aiming_mode_opens_and_shuts_as_the_original() {
        let step = |gesture: &mut AimGesture, mode, held, pressed| gesture.update(mode, held, pressed, 0.1);
        // Click toggles.
        let mut gesture = AimGesture::default();
        assert!(step(&mut gesture, 0, true, true));
        assert!(step(&mut gesture, 0, false, false));
        assert!(!step(&mut gesture, 0, true, true));
        // Hold, and a key held since before the press was lost does not open.
        let mut gesture = AimGesture::default();
        assert!(!step(&mut gesture, 1, true, false));
        assert!(step(&mut gesture, 1, true, true));
        assert!(step(&mut gesture, 1, true, false));
        assert!(!step(&mut gesture, 1, false, false));
        // Mixed: a short press stays open and the next press shuts at once.
        let mut gesture = AimGesture::default();
        assert!(step(&mut gesture, 2, true, true));
        assert!(step(&mut gesture, 2, false, false));
        assert!(step(&mut gesture, 2, false, false));
        assert!(!step(&mut gesture, 2, true, true));
        assert!(!step(&mut gesture, 2, true, false));
        assert!(!step(&mut gesture, 2, false, false));
        // A long press shuts on release.
        assert!(step(&mut gesture, 2, true, true));
        assert!(step(&mut gesture, 2, true, false));
        assert!(step(&mut gesture, 2, true, false));
        assert!(!step(&mut gesture, 2, false, false));
    }

    #[test]
    fn sensitivity_is_per_axis_and_a_sight_slider_replaces_both() {
        let mut profile = PlayerProfileSave::default();
        set_slider(&mut profile, "m_sensitivity_horizontal", 0.8);
        set_slider(&mut profile, "m_sensitivity_4_aim", 0.25);
        let slider = Some("m_sensitivity_4_aim");
        assert_eq!(look_gain(&profile, false, slider), Vec2::splat(0.5));
        assert_eq!(look_gain(&profile, true, slider), Vec2::splat(0.5));
        assert_eq!(look_gain(&profile, false, None), Vec2::new(1.6, 1.0));
        assert_eq!(look_gain(&profile, true, None), Vec2::ONE);
        assert_eq!(setting_value(&profile, "SensitivityLevel"), 3.0);
    }
}
