//! Phase 3 in-game survival hotbar, crafting recipes, building placement/upgrade helpers,
//! and APK building-part upgrade tier visibility (`lv1..lv4`) + hinged door toggle logic.

use bevy::prelude::*;

use crate::crafting::{CraftContext, CraftMode};

use crate::world_physics::BuildPieceKind;

/// Action/item bound to each `[1..7]` quick-slot or dedicated build mode in `BattlePanel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotbarItem {
    Rifle,
    Hatchet,
    Knife,
    Build(BuildPieceKind),
    QuickItem(i32),
    Empty,
}

impl HotbarItem {
    pub const BUILD_CATEGORY_PIECES: [[BuildPieceKind; 2]; 4] = [
        [BuildPieceKind::Foundation, BuildPieceKind::TriangleFoundation],
        [BuildPieceKind::Wall, BuildPieceKind::DoorFrame],
        [BuildPieceKind::Roof, BuildPieceKind::TriangleRoof],
        [BuildPieceKind::Door, BuildPieceKind::Ramp],
    ];

    #[allow(dead_code)]
    pub fn key_hint(idx: usize) -> &'static str {
        match idx {
            0 => "1",
            1 => "2",
            2 => "3",
            3 => "4",
            4 => "5",
            5 => "6",
            _ => "7",
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Rifle => "Rifle",
            Self::Hatchet => "Axe",
            Self::Knife => "Knife",
            Self::Build(kind) => kind.label(),
            Self::QuickItem(_) => "Quick Supply",
            Self::Empty => "Empty",
        }
    }
}

/// Active sub-tab inside `BagAndBuildPanel` (`m_produce_page` vs `m_bag_page`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BagBuildTab {
    #[default]
    Craft,
    Bag,
}

/// Client-side survival HUD, crosshair ray target, build ghost, and cooldown state.
#[derive(Resource)]
pub struct SurvivalSessionState {
    pub craft_mode: CraftMode,
    pub battle_mode: i32,
    pub active_slot: usize,
    pub build_mode: bool,
    pub active_build_piece: BuildPieceKind,
    pub active_build_cat: usize,
    pub quick_slot_items: [Option<i32>; 7],
    pub custom_build_override: Option<BuildPieceKind>,
    pub build_rot_steps: u8,
    pub craft_menu_open: bool,
    pub bag_build_tab: BagBuildTab,
    pub learned_drawings: std::collections::BTreeSet<i32>,
    pub nearby_workbenches: Vec<crate::crafting::WorkbenchAccess>,
    pub craft_selected_drawing: Option<i32>,
    pub craft_quantity: i32,
    pub craft_primary_tab: i32,
    pub craft_secondary_tab: i32,
    pub craft_selected_queue: Option<usize>,
    pub hovered_prompt: String,
    pub active_chunk: String,
    pub attack_cooldown: f32,
    pub hit_marker_secs: f32,
    pub ghost_valid: bool,
    pub ghost_pos: Vec3,
    pub ghost_rot_steps: u8,
    pub ghost_kind: BuildPieceKind,
    pub aimed_structure_id: Option<u32>,
    pub aimed_loot_drop_id: Option<u16>,
    pub aimed_vehicle_id: Option<u16>,
    pub equipped_prop_override: Option<usize>,
    pub driving_vehicle_id: u16,
    pub active_vehicle_kind: Option<crate::world_physics::VehicleKind>,
    pub active_vehicle_speed: f32,
    pub active_vehicle_fuel_pct: u8,
    pub active_vehicle_hp: u16,
    pub active_vehicle_max_hp: u16,
    pub base_power_pct: u8,
    pub in_water: bool,
    pub underwater: bool,
    pub water_depth: f32,
    pub oxygen: f32,
    pub hunger: f32,
    pub thirst: f32,
    pub map_open: bool,
    pub game_time_hours: f32,
    pub status_banner: String,
    pub status_banner_secs: f32,
}

impl Default for SurvivalSessionState {
    fn default() -> Self {
        Self {
            craft_mode: CraftMode::Island,
            battle_mode: 0,
            active_slot: 0,
            build_mode: false,
            active_build_piece: BuildPieceKind::Foundation,
            active_build_cat: 0,
            quick_slot_items: [
                Some(52001),
                Some(51011),
                Some(51015),
                None,
                None,
                None,
                None,
            ],
            custom_build_override: None,
            build_rot_steps: 0,
            craft_menu_open: false,
            bag_build_tab: BagBuildTab::Craft,
            learned_drawings: std::collections::BTreeSet::new(),
            nearby_workbenches: Vec::new(),
            craft_selected_drawing: Some(57100),
            craft_quantity: 1,
            craft_primary_tab: 1,
            craft_secondary_tab: 1,
            craft_selected_queue: None,
            hovered_prompt:
                "LMB: Fire/Gather | [1-7] Slots | [V] Build Mode | [F] Board/Use | [M] Map | [Tab] Craft"
                    .to_owned(),
            active_chunk: "A-57".to_owned(),
            attack_cooldown: 0.0,
            hit_marker_secs: 0.0,
            ghost_valid: false,
            ghost_pos: Vec3::ZERO,
            ghost_rot_steps: 0,
            ghost_kind: BuildPieceKind::Foundation,
            aimed_structure_id: None,
            aimed_loot_drop_id: None,
            aimed_vehicle_id: None,
            equipped_prop_override: None,
            driving_vehicle_id: 0,
            active_vehicle_kind: None,
            active_vehicle_speed: 0.0,
            active_vehicle_fuel_pct: 0,
            active_vehicle_hp: 0,
            active_vehicle_max_hp: 0,
            base_power_pct: 0,
            in_water: false,
            underwater: false,
            water_depth: 0.0,
            oxygen: 100.0,
            hunger: 94.0,
            thirst: 92.0,
            map_open: false,
            game_time_hours: 12.5,
            status_banner: String::new(),
            status_banner_secs: 0.0,
        }
    }
}

impl SurvivalSessionState {
    pub fn craft_context(&self) -> CraftContext {
        CraftContext {
            mode: self.craft_mode,
            battle_mode: self.battle_mode,
            learned_drawings: self.learned_drawings.clone(),
            workbenches: self.nearby_workbenches.clone(),
            ..default()
        }
    }
}

impl SurvivalSessionState {
    pub fn enter_build_mode(&mut self, piece: BuildPieceKind) {
        self.build_mode = true;
        self.active_build_piece = piece;
        self.custom_build_override = None;
    }

    pub fn exit_build_mode(&mut self) {
        self.build_mode = false;
        self.custom_build_override = None;
    }

    pub fn toggle_build_mode(&mut self) {
        if self.build_mode || self.custom_build_override.is_some() {
            self.exit_build_mode();
        } else {
            self.build_mode = true;
        }
    }

    pub fn active_item(&self) -> HotbarItem {
        if let Some(kind) = self.custom_build_override {
            HotbarItem::Build(kind)
        } else if self.build_mode {
            HotbarItem::Build(self.active_build_piece)
        } else {
            let slot = self.active_slot.min(6);
            match self.quick_slot_items[slot] {
                Some(id) if (52000..53000).contains(&id) => HotbarItem::Rifle,
                Some(51011) => HotbarItem::Hatchet,
                Some(51015) => HotbarItem::Knife,
                Some(id) => HotbarItem::QuickItem(id),
                None => match slot {
                    0 => HotbarItem::Rifle,
                    1 => HotbarItem::Hatchet,
                    2 => HotbarItem::Knife,
                    _ => HotbarItem::Empty,
                },
            }
        }
    }
}

const PREFAB_ROOT_NAMES: &[&str] = &[
    "diji_lv1",
    "sanjiaodiji_lv1",
    "qiangbi_lv1",
    "banqiang_lv1",
    "chuanghuqiang_lv1",
    "menkuang_lv1",
    "danshanmen_lv1",
    "shuangshanmen_lv1",
    "tianhuaban_lv1",
    "sanjiaotianhuaban_lv1",
    "wuding_lv1",
    "lxinglouti_lv1",
    "weilan_lv1",
    "dijitaijie_lv1",
    "gongzuotai_lv1",
    "gongjugui01",
    "xiaoronglu_1",
    "fadianji",
    "xudianchizhu_01",
    "diancipao_01",
];

/// Applies the authoritative upgrade tier (`1..=4`) and open-door hinge state directly across
/// child meshes inside exported APK `assets/models/*_lv1.glb` building prefabs, keeping prefab
/// root nodes visible while hiding collider debug meshes (`Cube`, `collider_*`, `*_LOD2`).
pub fn apply_structure_tier_and_door_pose(
    root: Entity,
    tier: u8,
    is_open: bool,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    vis_q: &mut Query<&mut Visibility>,
    tf_q: &mut Query<&mut Transform>,
) {
    let want_t = tier.clamp(1, 4);
    let want_model = format!("model_{want_t}");
    let want_lv = format!("_lv{want_t}");
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        if e != root
            && let Ok(name) = names_q.get(e)
        {
            let low = name.as_str().to_ascii_lowercase();
            let is_prefab_root = PREFAB_ROOT_NAMES.contains(&low.as_str()) || low == "lvp";
            if !is_prefab_root {
                let is_helper = low.starts_with("cube")
                    || low.contains("collider")
                    || low == "boxinfo"
                    || low == "shield"
                    || low.contains("_lod");
                if is_helper {
                    if let Ok(mut vis) = vis_q.get_mut(e) {
                        *vis = Visibility::Hidden;
                    }
                } else if let Some(rest) = low.strip_prefix("model_")
                    && rest.chars().all(|c| c.is_ascii_digit())
                {
                    if let Ok(mut vis) = vis_q.get_mut(e) {
                        *vis = if low == want_model {
                            Visibility::Inherited
                        } else {
                            Visibility::Hidden
                        };
                    }
                } else {
                    let has_tier_suffix = low.contains("_lv1")
                        || low.contains("_lv2")
                        || low.contains("_lv3")
                        || low.contains("_lv4")
                        || low.contains("_lv5");
                    if has_tier_suffix {
                        let keep = low.contains(&want_lv);
                        if let Ok(mut vis) = vis_q.get_mut(e) {
                            *vis = if keep {
                                Visibility::Inherited
                            } else {
                                Visibility::Hidden
                            };
                        }
                        let is_door_leaf = low.contains("_men_lv")
                            || low.contains("zuomen")
                            || low.contains("youmen");
                        if is_door_leaf
                            && let Ok(mut tf) = tf_q.get_mut(e)
                        {
                            let swing = if low.contains("youmen") { -1.38 } else { 1.38 };
                            tf.rotation = Quat::from_rotation_y(if is_open { swing } else { 0.0 });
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
}
