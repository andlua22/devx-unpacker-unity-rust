//! Phase 3 in-game survival hotbar, crafting recipes, building placement/upgrade helpers,
//! and APK building-part upgrade tier visibility (`lv1..lv5`) + hinged door toggle logic.

use std::f32::consts::FRAC_PI_2;

use bevy::prelude::*;

use crate::crafting::{CraftContext, CraftMode};

use crate::world_physics::BuildPieceKind;

/// The gathering tools that can be held and swung: the stone, iron and refined axe, the
/// copper pick and the energy ore collector.
pub const GATHER_TOOL_IDS: [i32; 5] = [55001, 55002, 55003, 55006, 55107];

/// Action/item bound to each `[1..7]` quick-slot or dedicated build mode in `BattlePanel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotbarItem {
    Firearm(i32),
    Hammer,
    Knife,
    /// One of [`GATHER_TOOL_IDS`].
    Tool(i32),
    Build(BuildPieceKind),
    QuickItem(i32),
    Empty,
}

impl HotbarItem {
    pub const BUILD_TOOL: u16 = u16::MAX;

    pub fn held_id(self) -> u16 {
        match self {
            Self::Firearm(id) | Self::Tool(id) => u16::try_from(id).unwrap_or_default(),
            Self::Hammer => 51011,
            Self::Knife => 51015,
            Self::Build(_) => Self::BUILD_TOOL,
            _ => 0,
        }
    }

    /// The category whose pieces are placed from held items: key 7, `btn_null` "Device".
    pub const DEVICE_CATEGORY: usize = 6;

    pub const BUILD_CATEGORY_PIECES: [&[BuildPieceKind]; 7] = [
        // The foundation row holds the steps in the original [observed screenshot].
        &[BuildPieceKind::Foundation, BuildPieceKind::TriangleFoundation, BuildPieceKind::Ramp],
        &[BuildPieceKind::Wall, BuildPieceKind::HalfWall],
        &[BuildPieceKind::DoorFrame, BuildPieceKind::Door, BuildPieceKind::DoubleDoor, BuildPieceKind::WindowWall],
        &[BuildPieceKind::LStairs],
        &[BuildPieceKind::Roof, BuildPieceKind::TriangleRoof, BuildPieceKind::SlopedRoof],
        &[BuildPieceKind::Fence],
        &[BuildPieceKind::Turret, BuildPieceKind::ElectricTurret, BuildPieceKind::Workbench, BuildPieceKind::TerritoryCabinet, BuildPieceKind::Furnace, BuildPieceKind::RefiningDevice, BuildPieceKind::Generator, BuildPieceKind::Battery, BuildPieceKind::SleepingBag, BuildPieceKind::Bed],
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
            Self::Firearm(_) => "Firearm",
            Self::Hammer => "Hammer",
            Self::Knife => "Knife",
            Self::Tool(_) => "Tool",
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
    /// The lit category button was pressed again: no row is open and nothing is previewed
    /// (`BattlePanel.CheckBuildChildsClose`).
    pub category_closed: bool,
    /// The row of held devices over the build bar is open.
    pub device_row: bool,
    /// The held item that is being placed; without one the Device category has no preview.
    pub device_item: Option<i32>,
    /// The placed part that is being moved, previewed like a piece in hand.
    pub moving: Option<u32>,
    pub quick_slot_items: [Option<i32>; 7],
    pub firearm_ids: std::collections::HashSet<i32>,
    pub build_posture_blocked: bool,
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
    /// The item whose uses the crafting page lists, and whether that filter is
    /// ticked (`BagProducePage.produceInfo` and `IsSearch`).
    pub craft_use_item: Option<(i32, bool)>,
    pub hovered_prompt: String,
    /// `hovered_prompt` names something the interact key does now, so the pill shows it.
    pub action_prompt: bool,
    /// The structure a tap of the interact key acts on now. A vehicle or a drop
    /// in reach, or the car being driven, takes the tap first.
    pub tap_structure_id: Option<u32>,
    /// What the head panel shows; `None` while it is hidden.
    pub aim_info: Option<crate::ui::aim_info::AimInfo>,
    /// The crosshair rests on something that the prompt pill has a line for.
    pub hint_target: bool,
    pub active_chunk: String,
    pub attack_cooldown: f32,
    /// What is left of a close weapon's swing.
    pub swing_secs: f32,
    pub hit_marker_secs: f32,
    pub ghost_valid: bool,
    pub ghost_pos: Vec3,
    pub ghost_rot_steps: u8,
    pub ghost_kind: BuildPieceKind,
    pub aimed_structure_id: Option<u32>,
    pub aimed_loot_drop_id: Option<u16>,
    /// The sleeping player in reach, when no drop is.
    pub aimed_body_id: Option<u16>,
    pub pick: PickList,
    pub aimed_vehicle_id: Option<u16>,
    pub near_vehicle_id: Option<u16>,
    pub driving_vehicle_id: u16,
    pub active_vehicle_kind: Option<crate::world_physics::VehicleKind>,
    pub active_vehicle_speed: f32,
    pub active_vehicle_fuel_pct: u8,
    pub active_vehicle_hp: u32,
    pub active_vehicle_max_hp: u32,
    pub base_power_pct: u8,
    pub in_water: bool,
    pub underwater: bool,
    pub water_depth: f32,
    /// Air left of 100, as the server says.
    pub oxygen: f32,
    /// The warmth the player stands in, as the server says.
    pub heat: u8,
    /// Set while the player stands where it can drink: whether that water is fresh.
    pub drink_water: Option<bool>,
    /// The drink button was pressed.
    pub drink_asked: bool,
    /// What is left of the drinking motion.
    pub drink_secs: f32,
    /// The item in use (0 for none), with the seconds left of it and of the whole, as the
    /// server says.
    pub using_item: i32,
    pub use_left: f32,
    pub use_total: f32,
    /// The Cancel button was pressed.
    pub use_cancel_asked: bool,
    /// Seconds until the next dodge roll, as the server says, and whether one is under way.
    pub roll_cooldown: f32,
    pub rolling: bool,
    /// While downed, the seconds left.
    pub downed_secs: f32,
    /// While dead, the seconds until the server brings him back at random.
    pub dead_secs: f32,
    /// The downed player in reach, whom the interact key stands up.
    pub rescue_target: Option<u16>,
    /// The skill button was pressed.
    pub roll_asked: bool,
    /// The hunger warning was given and the player has not eaten since.
    pub told_hungry: bool,
    pub hp_seen: u16,
    pub hunger: f32,
    pub thirst: f32,
    pub map_open: bool,
    pub settings_open: bool,
    pub settings_input_guard: bool,
    /// A modal screen frees the cursor, and one that also stops the player;
    /// mirrored from `ported::runtime::Modals` and the confirm box.
    pub modal_cursor: bool,
    pub modal_blocks_input: bool,
    /// All that stops the player is the question whether to demolish.
    pub demolish_question: bool,
    pub auto_forward: bool,
    pub auto_gather: bool,
    pub gather_target: Option<crate::world_physics::ResourceNodeKind>,
    pub supply_cooldown: f32,
    pub game_time_hours: f32,
    pub status_banner: String,
    pub status_banner_secs: f32,
}

/// The list of `PickPanel`: what the drop beside the player holds.
#[derive(Debug, Default)]
pub struct PickList {
    /// The drop or the sleeping body that is listed.
    pub drop: Option<(crate::net::protocol::ContainerKind, u16)>,
    /// (item id, count), one for each stack.
    pub rows: Vec<(i32, i32)>,
    /// The row the interact key takes.
    pub highlight: usize,
    /// Folded into its button by the X.
    pub collapsed: bool,
}

impl PickList {
    pub fn open(&self) -> bool {
        !self.collapsed && !self.rows.is_empty()
    }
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
            category_closed: false,
            device_row: false,
            device_item: None,
            moving: None,
            quick_slot_items: [None; 7],
            firearm_ids: std::collections::HashSet::new(),
            build_posture_blocked: false,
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
            craft_use_item: None,
            hovered_prompt: String::new(),
            action_prompt: false,
            tap_structure_id: None,
            active_chunk: "A-57".to_owned(),
            aim_info: None,
            hint_target: false,
            attack_cooldown: 0.0,
            swing_secs: 0.0,
            hit_marker_secs: 0.0,
            ghost_valid: false,
            ghost_pos: Vec3::ZERO,
            ghost_rot_steps: 0,
            ghost_kind: BuildPieceKind::Foundation,
            aimed_structure_id: None,
            aimed_loot_drop_id: None,
            aimed_body_id: None,
            pick: PickList::default(),
            downed_secs: 0.0,
            dead_secs: 0.0,
            rescue_target: None,
            aimed_vehicle_id: None,
            near_vehicle_id: None,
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
            heat: 0,
            drink_water: None,
            drink_asked: false,
            drink_secs: 0.0,
            using_item: 0,
            use_left: 0.0,
            use_total: 0.0,
            use_cancel_asked: false,
            roll_cooldown: 0.0,
            rolling: false,
            roll_asked: false,
            told_hungry: false,
            hp_seen: 0,
            hunger: 100.0,
            thirst: 100.0,
            map_open: false,
            settings_open: false,
            settings_input_guard: false,
            modal_cursor: false,
            modal_blocks_input: false,
            demolish_question: false,
            auto_forward: false,
            auto_gather: false,
            gather_target: None,
            supply_cooldown: 0.,
            game_time_hours: 7.0,
            status_banner: String::new(),
            status_banner_secs: 0.0,
        }
    }
}

impl SurvivalSessionState {
    pub fn settings_blocks_input(&self) -> bool {
        self.settings_open || self.settings_input_guard
    }

    /// The hands are taken up, so nothing is held in them.
    pub fn hands_busy(&self) -> bool {
        self.drink_secs > 0.0 || self.using_item != 0 || self.rolling
    }

    /// A screen is up that stops the player from moving, firing and building.
    pub fn screen_blocks_input(&self) -> bool {
        self.settings_blocks_input()
            || self.craft_menu_open
            || self.map_open
            || self.modal_blocks_input
    }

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
        if self.build_posture_blocked || self.screen_blocks_input() || self.in_water || self.driving_vehicle_id != 0 { return; }
        (self.moving, self.category_closed) = (None, false);
        if !self.build_mode || self.active_build_piece != piece {
            self.ghost_valid = false;
            self.ghost_pos = Vec3::ZERO;
        }
        self.build_mode = true;
        self.active_build_piece = piece;
        self.active_build_cat = HotbarItem::BUILD_CATEGORY_PIECES.iter().position(|category| category.contains(&piece)).unwrap_or(0);
        if self.active_build_cat != HotbarItem::DEVICE_CATEGORY {
            (self.device_row, self.device_item) = (false, None);
        }
    }

    /// A category button or its key: opens that row with its first part, and on the lit button
    /// closes the row again, with nothing left in preview (`BattlePanel.CheckBuildChildsClose`).
    pub fn press_category(&mut self, category: usize) {
        if category == HotbarItem::DEVICE_CATEGORY {
            self.toggle_device_row();
        } else if self.build_mode && !self.category_closed && self.active_build_cat == category && self.moving.is_none() {
            self.close_category();
        } else {
            self.enter_build_mode(HotbarItem::BUILD_CATEGORY_PIECES[category][0]);
        }
    }

    fn close_category(&mut self) {
        (self.category_closed, self.device_row) = (true, false);
        self.drop_device();
    }

    /// The Device key: opens the row of held devices, and closes it again like any category.
    pub fn toggle_device_row(&mut self) {
        if !self.build_mode || self.category_closed || self.active_build_cat != HotbarItem::DEVICE_CATEGORY {
            self.enter_build_mode(HotbarItem::BUILD_CATEGORY_PIECES[HotbarItem::DEVICE_CATEGORY][0]);
            self.device_row = self.build_mode;
        } else if self.moving.is_some() {
            // [designed] A part under way is let go, and the row of held devices shows.
            self.device_row = true;
            self.drop_device();
        } else if self.device_row {
            self.close_category();
        } else {
            // A device from a quick slot lights the button without the row.
            self.device_row = true;
        }
    }

    /// A cell of the row, or a device in a quick slot: previews its part. The same cell again
    /// cancels.
    pub fn pick_device(&mut self, item_id: i32, piece: BuildPieceKind) {
        if self.build_mode && self.device_item == Some(item_id) {
            self.drop_device();
            return;
        }
        self.enter_build_mode(piece);
        if self.build_mode {
            self.device_item = Some(item_id);
        }
    }

    pub fn drop_device(&mut self) {
        (self.device_item, self.moving) = (None, None);
        self.ghost_valid = false;
        self.ghost_pos = Vec3::ZERO;
    }

    /// No category open, or the Device category with no device chosen: nothing to preview or
    /// place.
    pub fn nothing_in_hand(&self) -> bool {
        self.build_mode
            && (self.category_closed
                || self.active_build_cat == HotbarItem::DEVICE_CATEGORY
                    && self.device_item.is_none()
                    && self.moving.is_none())
    }

    /// The Move button and key: previews the placed part `id` as a piece in hand, turned as it
    /// stands. While a part is being moved they cancel instead [designed].
    pub fn toggle_move(&mut self, id: u32, piece: BuildPieceKind, rot_steps: u8) {
        if self.moving.is_some() {
            self.drop_device();
            return;
        }
        self.enter_build_mode(piece);
        if self.build_mode {
            (self.device_row, self.device_item, self.moving) = (false, None, Some(id));
            self.build_rot_steps = rot_steps;
            self.ghost_valid = false;
            self.ghost_pos = Vec3::ZERO;
        }
    }

    pub fn exit_build_mode(&mut self) {
        self.build_mode = false;
        (self.device_row, self.device_item, self.moving) = (false, None, None);
        self.ghost_valid = false;
        self.ghost_pos = Vec3::ZERO;
    }

    pub fn toggle_build_mode(&mut self) {
        if self.build_mode {
            self.exit_build_mode();
        } else {
            self.enter_build_mode(self.active_build_piece);
        }
    }

    pub fn active_item(&self) -> HotbarItem {
        if self.driving_vehicle_id != 0 || self.downed_secs > 0.0 || self.dead_secs > 0.0 { return HotbarItem::Empty; }
        if self.in_water {
            return match self.quick_slot_items.get(self.active_slot).copied().flatten() {
                Some(crate::weapons::HARPOON_ID) => HotbarItem::Firearm(crate::weapons::HARPOON_ID),
                _ => HotbarItem::Empty,
            };
        }
        if self.build_mode {
            HotbarItem::Build(self.active_build_piece)
        } else {
            let slot = self.active_slot.min(6);
            match self.quick_slot_items[slot] {
                Some(id)
                    if self.firearm_ids.contains(&id) || crate::weapons::supported_gun(id) =>
                {
                    HotbarItem::Firearm(id)
                }
                Some(51011) => HotbarItem::Hammer,
                Some(51015) => HotbarItem::Knife,
                Some(id) if GATHER_TOOL_IDS.contains(&id) => HotbarItem::Tool(id),
                Some(id) => HotbarItem::QuickItem(id),
                None => HotbarItem::Empty,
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
    "jinlianzhuangzhi_01",
    "fadianji",
    "xudianchizhu_01",
    "diancipao_01",
];

/// A door leaf and how far it is turned on its hinge. `rest` is the pose the model gives it,
/// which stands its mesh upright, so the hinge turns on top of it.
///
/// `DoorInfo.OpenRealityDoorAnim` turns it with a DOTween `DOLocalRotate` of
/// `TIME_DOOR_ACTION` seconds for a quarter turn, at DOTween's default ease (OutQuad; the
/// app's own DOTween settings were not read).
#[derive(Component, Clone, Copy)]
pub struct DoorLeaf {
    rest: Quat,
    from: f32,
    to: f32,
    secs: f32,
    elapsed: f32,
}

impl DoorLeaf {
    fn standing(rest: Quat, yaw: f32) -> Self {
        Self { rest, from: yaw, to: yaw, secs: 0.0, elapsed: 0.0 }
    }

    /// How far it is turned now.
    fn yaw(&self) -> f32 {
        let t = if self.secs > 0.0 { (self.elapsed / self.secs).clamp(0.0, 1.0) } else { 1.0 };
        self.from + (self.to - self.from) * t * (2.0 - t)
    }

    /// Sets off for `yaw`: over `quarter_secs` a quarter turn, or there at once without.
    fn turn(&mut self, yaw: f32, quarter_secs: Option<f32>) {
        let from = if quarter_secs.is_some() { self.yaw() } else { yaw };
        let secs = quarter_secs.map_or(0.0, |quarter| quarter * (yaw - from).abs() / FRAC_PI_2);
        *self = Self { rest: self.rest, from, to: yaw, secs, elapsed: 0.0 };
    }

    fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw()) * self.rest
    }
}

pub fn swing_doors(time: Res<Time>, mut leaves: Query<(&mut DoorLeaf, &mut Transform)>) {
    for (mut leaf, mut tf) in &mut leaves {
        if leaf.elapsed < leaf.secs {
            leaf.elapsed += time.delta_secs();
            tf.rotation = leaf.rotation();
        }
    }
}

/// Applies the authoritative upgrade tier (`1..=5`) and open-door hinge state directly across
/// child meshes inside exported APK `assets/models/*_lv1.glb` building prefabs, keeping prefab
/// root nodes visible while hiding collider debug meshes (`Cube`, `collider_*`, `*_LOD2`).
/// With `swing` the door leaves turn there over that many seconds a quarter turn; without it
/// they stand there at once.
#[allow(clippy::too_many_arguments)]
pub fn apply_structure_tier_and_door_pose(
    commands: &mut Commands,
    root: Entity,
    tier: u8,
    is_open: bool,
    swing: Option<f32>,
    children_q: &Query<&Children>,
    names_q: &Query<&Name>,
    vis_q: &mut Query<&mut Visibility>,
    tf_q: &mut Query<&mut Transform>,
    leaf_q: &mut Query<&mut DoorLeaf>,
) {
    let want_t = tier.clamp(1, 5);
    let want_model = format!("model_{want_t}");
    let want_lv = format!("_lv{want_t}");
    // What hangs on a leaf turns with it: a mesh under it bears the leaf's name too.
    let mut stack = vec![(root, false)];
    while let Some((e, on_leaf)) = stack.pop() {
        let mut leaf_here = false;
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
                        leaf_here = is_door_leaf && !on_leaf;
                        if leaf_here
                            && let Ok(mut tf) = tf_q.get_mut(e)
                        {
                            // A quarter turn, as `DoorInfo`. The original takes its side
                            // from the server's state; ours is fixed by the leaf [designed].
                            let open = if low.contains("youmen") { -FRAC_PI_2 } else { FRAC_PI_2 };
                            let yaw = if is_open { open } else { 0.0 };
                            if let Ok(mut leaf) = leaf_q.get_mut(e) {
                                leaf.turn(yaw, swing);
                                tf.rotation = leaf.rotation();
                            } else {
                                // Seen for the first time: the model's own pose is its rest.
                                let leaf = DoorLeaf::standing(tf.rotation, yaw);
                                tf.rotation = leaf.rotation();
                                commands.entity(e).try_insert(leaf);
                            }
                        }
                    }
                }
            }
        }
        if let Ok(children) = children_q.get(e) {
            for child in children.iter() {
                stack.push((child, on_leaf || leaf_here));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::time::TimeUpdateStrategy;

    #[test]
    fn a_door_leaf_keeps_its_rest_pose_and_takes_its_time_over_a_quarter_turn() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(std::time::Duration::from_millis(65)))
            .add_systems(Update, swing_doors);
        app.update();
        let root = app.world_mut().spawn(Visibility::default()).id();
        // The exported leaves lie on their backs and are stood up by their node.
        let rest = Quat::from_rotation_x(-FRAC_PI_2);
        let leaf = app
            .world_mut()
            .spawn((
                Name::new("component_danshanmen_men_lv1"),
                Transform::from_rotation(rest),
                Visibility::default(),
                ChildOf(root),
            ))
            .id();
        // As the loader hangs the mesh under its node, named for the node and the material.
        let mesh = app
            .world_mut()
            .spawn((
                Name::new("component_danshanmen_men_lv1.component_qiangbi_lv1"),
                Transform::default(),
                Visibility::default(),
                ChildOf(leaf),
            ))
            .id();
        let pose = |app: &mut App, open: bool, swing: Option<f32>| {
            app.world_mut()
                .run_system_once(
                    move |mut commands: Commands,
                          children: Query<&Children>,
                          names: Query<&Name>,
                          mut vis: Query<&mut Visibility>,
                          mut tf: Query<&mut Transform>,
                          mut leaves: Query<&mut DoorLeaf>| {
                        apply_structure_tier_and_door_pose(
                            &mut commands, root, 1, open, swing, &children, &names, &mut vis, &mut tf,
                            &mut leaves,
                        );
                    },
                )
                .unwrap();
        };
        let turned = |app: &App, yaw: f32| {
            let shown = app.world().get::<Transform>(leaf).unwrap().rotation;
            assert!(shown.angle_between(Quat::from_rotation_y(yaw) * rest) < 2e-3, "{shown} is not at {yaw}");
            // The mesh only follows: turned by itself as well, the leaf would tip over.
            assert_eq!(app.world().get::<Transform>(mesh).unwrap().rotation, Quat::IDENTITY);
        };

        pose(&mut app, false, None);
        turned(&app, 0.0);
        pose(&mut app, true, None);
        turned(&app, FRAC_PI_2);

        pose(&mut app, false, Some(0.65));
        turned(&app, FRAC_PI_2);
        for _ in 0..5 {
            app.update();
        }
        // Half the time, three quarters of the way.
        turned(&app, FRAC_PI_2 * 0.25);
        for _ in 0..6 {
            app.update();
        }
        turned(&app, 0.0);
    }
}
