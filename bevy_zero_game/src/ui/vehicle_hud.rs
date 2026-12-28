//! Native 1:1 `BattleCarPanel` HUD (`assets/ui_panels/BattleCarPanel.json`) extracted from
//! `lite4.0.apk`: proximity interaction buttons (`m_NearCar`) and live driving dashboard (`m_car`:
//! `KM/H` speedometer, fuel gauge + needle, chassis HP bar, car/ship/tank/helicopter seat diagram,
//! horn, nitro boost, refuel/repair, and exit controls).

use std::collections::HashSet;

use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::text::FontSource;
use bevy::ui::Pressed;

use crate::audio_mgr::{AudioManager, SoundEffectMgr};
use crate::config::{GameConfigs, LocalizationDb, PlayerProfileSave};
use crate::net::protocol::{OP_ENTER_EXIT_VEHICLE, OP_REPAIR_VEHICLE, OP_RESET_VEHICLE};
use crate::net::transport::NetClientState;
use crate::states::{AppState, InGameRoot};
use crate::survival::SurvivalSessionState;
use crate::ui::panel_loader::{
    BoundUiClick, BoundUiPanel, UiPanelDoc, UiRetainedOptions, compute_panel_canvas_metrics,
    load_ui_panel_doc, spawn_retained_panel_stage,
};
use crate::ui::widgets::UiFilledBar;
use crate::vehicle_monitor::LocalVehiclePrediction;
use crate::world_physics::VehicleKind;

/// Retained entity bindings for the live in-game `BattleCarPanel`.
#[derive(Component)]
pub struct BattleCarPanelHolder {
    pub doc: UiPanelDoc,
    pub bound: BoundUiPanel,
    pub near_car_root: Option<Entity>,
    pub btn_add_fuel: Option<Entity>,
    pub btn_repair_car: Option<Entity>,
    pub car_root: Option<Entity>,
    pub zaiju_info_root: Option<Entity>,
    pub car_info: Option<Entity>,
    pub car_chassis: Option<Entity>,
    pub ship_info: Option<Entity>,
    pub ship_chassis: Option<Entity>,
    pub tank_info: Option<Entity>,
    pub tank_chassis: Option<Entity>,
    pub heli_controller: Option<Entity>,
    pub heli_chassis: Option<Entity>,
    pub car_controller: Option<Entity>,
    pub car_btns: Option<Entity>,
    pub speed_text: Option<Entity>,
    pub fuel_fill: Option<Entity>,
    pub fuel_needle: Option<Entity>,
    pub hp_fill: Option<Entity>,
    pub boost_buttons: Vec<Entity>,
}

pub struct VehicleHudPlugin;

impl Plugin for VehicleHudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(OnEnter(AppState::InGame), spawn_battle_car_panel)
            .add_systems(
                Update,
                (
                    handle_battle_car_panel_clicks_system,
                    update_battle_car_panel_system,
                )
                    .chain()
                    .run_if(in_state(AppState::InGame)),
            );
    }
}

/// Configures static PC visibility rules on a freshly spawned `BattleCarPanel`.
pub fn configure_battle_car_panel_initial_nodes(
    bound: &BoundUiPanel,
    all_vis: &mut Query<&mut Visibility>,
    all_nodes: &mut Query<&mut Node>,
    all_texts: &mut Query<&mut Text>,
) -> Vec<Entity> {
    // Hide mobile touch joysticks, steering wheels, touch pedals, and unused sub-controllers.
    for path in [
        "m_carPanel",
        "m_InLand/m_NearCar",
        "m_InLand/m_car",
        "m_InLand/m_NearCar/btn_NearCarUpCar",
        "m_InLand/m_NearCar/btn_operate_vehicle",
        "m_InLand/m_NearCar/btn_Permit_vehicle",
        "m_InLand/m_NearCar/btn_ChangePassword",
        "m_InLand/m_NearCar/btn_SetPassword",
        "m_InLand/m_NearCar/btn_InputPassword",
        "m_InLand/m_NearCar/btn_RetrieveBike",
        "m_InLand/m_NearCar/btn_remoteControl",
        "m_InLand/m_NearCar/btn_NearCarDrive/Image",
        "m_InLand/m_NearCar/btn_AddFuel/Image (2)",
        "m_InLand/m_NearCar/btn_ResetCarPos/Image (7)",
        "m_InLand/m_NearCar/btn_RepairCar/Image (4)",
        "m_InLand/m_car/m_zaijiuInfo/m_moto2",
        "m_InLand/m_car/m_zaijiuInfo/m_moto3",
        "m_InLand/m_car/m_zaijiuInfo/m_bike",
        "m_InLand/m_car/m_zaijiuInfo/m_craft",
        "m_InLand/m_car/m_carController/m_carButtons",
        "m_InLand/m_car/m_craftController",
        "m_InLand/m_car/m_bikeController",
        "m_InLand/m_car/m_carWeapon",
        "m_InLand/m_car/m_CarBtns/btn_downCar/Image (1)",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_tanshen",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_InCarDrive",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_huanzuo",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_MachineGun",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_Shell",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_fire",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_changeBullet",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_kaijing",
        "m_InLand/m_car/m_CarBtns/GameObject/btn_getOff",
        "m_InLand/m_car/m_helicopterController/m_weapon",
        "m_InLand/m_car/m_helicopterController/m_tanshen",
        "m_InLand/m_car/m_helicopterController/m_yuzhouInfo",
        "m_InLand/m_car/m_helicopterController/btn_magnifier",
        "m_InLand/m_car/m_helicopterController/btn_changeSeat",
        "m_InLand/m_car/m_helicopterController/m_driver/m_JoystackType3",
        "m_InLand/m_car/m_helicopterController/m_driver/m_JoystackType4",
        // Unoccupied passenger seat highlights (driver occupies `seat1`).
        "m_InLand/m_car/m_zaijiuInfo/m_carInfo/m_carSeats/seat2",
        "m_InLand/m_car/m_zaijiuInfo/m_carInfo/m_carSeats/seat3",
        "m_InLand/m_car/m_zaijiuInfo/m_carInfo/m_carSeats/seat5",
        "m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipSeats/seat2",
        "m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipSeats/seat3",
        "m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipSeats/seat4",
        "m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipSeats/seat5",
        "m_InLand/m_car/m_zaijiuInfo/m_tankInfo/m_tankSeats/seat2",
        "m_InLand/m_car/m_zaijiuInfo/m_tankInfo/m_tankSeats/seat3",
        "m_InLand/m_car/m_zaijiuInfo/m_tankInfo/m_tankSeats/seat4",
        "m_InLand/m_car/m_zaijiuInfo/m_tankInfo/m_tankSeats/seat5",
        "m_InLand/m_car/m_helicopterController/m_normalInfo/m_normalSeats/seat2",
        "m_InLand/m_car/m_helicopterController/m_normalInfo/m_normalSeats/seat3",
        "m_InLand/m_car/m_helicopterController/m_normalInfo/m_normalSeats/seat4",
    ] {
        if let Some(e) = bound.by_canvas_path(path) {
            BoundUiPanel::set_entity_active(e, false, all_vis, all_nodes);
        }
    }

    // Ensure PC prompt variants (`PcSwitchChildGo.Pc`) are visible.
    for pc_path in [
        "m_InLand/m_NearCar/btn_NearCarDrive/pc",
        "m_InLand/m_NearCar/btn_AddFuel/pc",
        "m_InLand/m_NearCar/btn_ResetCarPos/pc (2)",
        "m_InLand/m_NearCar/btn_RepairCar/pc (1)",
        "m_InLand/m_car/m_CarBtns/btn_downCar/pc (1)",
    ] {
        if let Some(e) = bound.by_canvas_path(pc_path) {
            BoundUiPanel::set_entity_active(e, true, all_vis, all_nodes);
        }
    }

    // The Drive and Exit prompts hold a placeholder 'G' keycap. The caller writes
    // the interact key (action 11) into the ones returned.
    let mut keycaps = Vec::new();
    for parent_path in [
        "m_InLand/m_NearCar/btn_NearCarDrive/pc",
        "m_InLand/m_car/m_CarBtns/btn_downCar/pc (1)",
    ] {
        if let Some(root_e) = bound.by_canvas_path(parent_path) {
            for e in bound.subtree_entities(root_e) {
                let text_e = bound.node_text_child.get(&e).copied().unwrap_or(e);
                if let Ok(txt) = all_texts.get_mut(text_e)
                    && txt.0.trim() == "G"
                {
                    keycaps.push(text_e);
                }
            }
        }
    }
    keycaps
}

fn spawn_battle_car_panel(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    windows: Query<&Window>,
) {
    let Ok(doc) = load_ui_panel_doc("ui_panels/BattleCarPanel.json") else {
        warn!("Failed to load ui_panels/BattleCarPanel.json");
        return;
    };
    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width(), w.height()));
    let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
    let whitelist = HashSet::from([
        "btn_NearCarDrive".to_owned(),
        "btn_NearCarUpCar".to_owned(),
        "btn_AddFuel".to_owned(),
        "btn_ResetCarPos".to_owned(),
        "btn_RepairCar".to_owned(),
        "btn_horn".to_owned(),
        "btn_addSpeed".to_owned(),
        "btn_downCar".to_owned(),
        "btn_addoil".to_owned(),
        "btn_getOff".to_owned(),
    ]);
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: metrics.scale,
        localize_text: true,
        preview_mode: false,
        hide_offscreen_nodes: false,
        interactive_whitelist: Some(whitelist),
        ..default()
    };
    let font_source = FontSource::sans_serif();

    let mut holder_opt: Option<BattleCarPanelHolder> = None;
    let outer_e = commands
        .spawn((
            InGameRoot,
            DespawnOnExit(AppState::InGame),
            Pickable::IGNORE,
            ZIndex(4),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|outer| {
            let (_stage_e, bound) = spawn_retained_panel_stage(
                outer,
                &doc,
                &asset_server,
                Some(&l10n),
                &font_source,
                metrics.scale,
                &opts,
            );
            let mut boost_buttons = Vec::new();
            for p in [
                "m_InLand/m_car/m_carController/btn_addSpeed",
                "m_InLand/m_car/m_helicopterController/m_driver/btn_addSpeed",
            ] {
                if let Some(e) = bound.by_canvas_path(p) {
                    boost_buttons.push(e);
                }
            }
            let speed_node = bound.by_canvas_path("m_InLand/m_car/vehicleBasicInfo/speed/txt_car_speed");
            let speed_text = speed_node
                .and_then(|e| bound.node_text_child.get(&e).copied())
                .or(speed_node)
                .or_else(|| bound.first_text("txt_car_speed"));

            holder_opt = Some(BattleCarPanelHolder {
                doc: doc.clone(),
                near_car_root: bound.by_canvas_path("m_InLand/m_NearCar"),
                btn_add_fuel: bound.by_canvas_path("m_InLand/m_NearCar/btn_AddFuel"),
                btn_repair_car: bound.by_canvas_path("m_InLand/m_NearCar/btn_RepairCar"),
                car_root: bound.by_canvas_path("m_InLand/m_car"),
                zaiju_info_root: bound.by_canvas_path("m_InLand/m_car/m_zaijiuInfo"),
                car_info: bound.by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_carInfo"),
                car_chassis: bound.by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_carInfo/m_carcheti"),
                ship_info: bound.by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_shipInfo"),
                ship_chassis: bound
                    .by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipcheti"),
                tank_info: bound.by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_tankInfo"),
                tank_chassis: bound
                    .by_canvas_path("m_InLand/m_car/m_zaijiuInfo/m_tankInfo/m_tankcheti"),
                heli_controller: bound.by_canvas_path("m_InLand/m_car/m_helicopterController"),
                heli_chassis: bound.by_canvas_path(
                    "m_InLand/m_car/m_helicopterController/m_normalInfo/m_normalBody",
                ),
                car_controller: bound.by_canvas_path("m_InLand/m_car/m_carController"),
                car_btns: bound.by_canvas_path("m_InLand/m_car/m_CarBtns"),
                speed_text,
                fuel_fill: bound.by_canvas_path(
                    "m_InLand/m_car/vehicleBasicInfo/m_car_you/m_car_you_slider/Fill Area/m_car_you_Fill",
                ),
                fuel_needle: bound.by_canvas_path(
                    "m_InLand/m_car/vehicleBasicInfo/m_car_you/m_car_you_slider/m_car_you_jiaobiao",
                ),
                hp_fill: bound.by_canvas_path(
                    "m_InLand/m_car/vehicleBasicInfo/m_car_blood/m_car_blood_slider/Fill Area/m_car_blood_Fill",
                ),
                boost_buttons,
                bound,
            });
        })
        .id();

    if let Some(holder) = holder_opt {
        commands.entity(outer_e).insert(holder);
    }
}

fn handle_battle_car_panel_clicks_system(
    mut clicks: MessageReader<BoundUiClick>,
    survival: Res<SurvivalSessionState>,
    mut client: ResMut<NetClientState>,
    mut audio: ResMut<AudioManager>,
    mut pred_opt: Option<ResMut<LocalVehiclePrediction>>,
) {
    for ev in clicks.read() {
        if ev.panel_name != "BattleCarPanel" {
            continue;
        }
        match ev.node_name.as_str() {
            "btn_NearCarDrive" | "btn_NearCarUpCar" => {
                if survival.driving_vehicle_id == 0
                    && let Some(vid) = survival.near_vehicle_id
                {
                    let kind = client.vehicles.get(&vid).map(|v| v.kind);
                    client.send_world_op(OP_ENTER_EXIT_VEHICLE, u32::from(vid), 0, 0, Vec3::ZERO);
                    audio.play_2d("vehicle_common_shang", 0.85);
                    if let Some(k) = kind {
                        let start_sfx = match k {
                            VehicleKind::GunshipHeli => "vehicle_zhishengji_qidong",
                            VehicleKind::HuracanSportsCar => "vehicle_lanbojini_qidong",
                            w if w.is_watercraft() => "Vehicle_boat_qidong",
                            t if t.is_tank() => "vehicle_kuanglongtk_qidong",
                            _ => "vehicle_hanma_qidong",
                        };
                        audio.play_2d(start_sfx, 0.65);
                    }
                }
            }
            "btn_downCar" | "btn_getOff" => {
                if survival.driving_vehicle_id != 0 {
                    client.send_world_op(OP_ENTER_EXIT_VEHICLE, 0, 0, 0, Vec3::ZERO);
                    audio.play_2d("vehicle_common_xia", 0.85);
                }
            }
            "btn_horn" => {
                if let Some(ref mut pred) = pred_opt {
                    pred.horn_requested = true;
                }
            }
            "btn_addSpeed" => {
                SoundEffectMgr::play_common_btn(&mut audio);
            }
            "btn_AddFuel" | "btn_RepairCar" | "btn_addoil" => {
                let target_vid = if survival.driving_vehicle_id != 0 {
                    Some(survival.driving_vehicle_id)
                } else {
                    survival.near_vehicle_id
                };
                if let Some(vid) = target_vid {
                    SoundEffectMgr::play_common_btn(&mut audio);
                    client.send_world_op(OP_REPAIR_VEHICLE, u32::from(vid), 0, 0, Vec3::ZERO);
                }
            }
            "btn_ResetCarPos" => {
                if let Some(vid) = survival.near_vehicle_id {
                    SoundEffectMgr::play_common_btn(&mut audio);
                    client.send_world_op(OP_RESET_VEHICLE, u32::from(vid), 0, 0, Vec3::ZERO);
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update_battle_car_panel_system(
    mut initialized: Local<bool>,
    mut interact_keycaps: Local<Vec<Entity>>,
    configs: Res<GameConfigs>,
    profile: Res<PlayerProfileSave>,
    windows: Query<&Window>,
    survival: Res<SurvivalSessionState>,
    client: Res<NetClientState>,
    mut pred_opt: Option<ResMut<LocalVehiclePrediction>>,
    holder_q: Query<&BattleCarPanelHolder>,
    pressed_q: Query<(), With<Pressed>>,
    mut all_vis: Query<&mut Visibility>,
    mut all_nodes: Query<&mut Node>,
    mut all_bars: Query<&mut UiFilledBar>,
    mut all_imgs: Query<&mut ImageNode>,
    mut all_texts: Query<&mut Text>,
) {
    let Ok(h) = holder_q.single() else {
        *initialized = false;
        return;
    };
    if !*initialized {
        *interact_keycaps = configure_battle_car_panel_initial_nodes(
            &h.bound,
            &mut all_vis,
            &mut all_nodes,
            &mut all_texts,
        );
        *initialized = true;
    }
    let interact = crate::settings::action_label(&configs, &profile, 11);
    for &entity in interact_keycaps.iter() {
        if let Ok(mut txt) = all_texts.get_mut(entity)
            && txt.0 != interact
        {
            txt.0.clone_from(&interact);
        }
    }

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width(), w.height()));
    let s = compute_panel_canvas_metrics(&h.doc, win_size, true).scale;

    let modal_open =
        survival.craft_menu_open || survival.map_open || survival.settings_open;
    let driving_id = survival.driving_vehicle_id;

    // Sync HUD Nitro/Boost hold state into LocalVehiclePrediction.
    if let Some(ref mut pred) = pred_opt {
        pred.hud_boost_held = driving_id != 0
            && !modal_open
            && h.boost_buttons.iter().any(|&e| pressed_q.contains(e));
    }

    if modal_open {
        if let Some(e) = h.near_car_root {
            BoundUiPanel::set_entity_active(e, false, &mut all_vis, &mut all_nodes);
        }
        if let Some(e) = h.car_root {
            BoundUiPanel::set_entity_active(e, false, &mut all_vis, &mut all_nodes);
        }
        return;
    }

    if driving_id == 0 {
        if let Some(e) = h.car_root {
            BoundUiPanel::set_entity_active(e, false, &mut all_vis, &mut all_nodes);
        }
        let near_veh = survival
            .near_vehicle_id
            .and_then(|vid| client.vehicles.get(&vid));
        if let Some(near_root) = h.near_car_root {
            BoundUiPanel::set_entity_active(near_root, near_veh.is_some(), &mut all_vis, &mut all_nodes);
        }
        if let Some(veh) = near_veh {
            if let Some(e) = h.btn_add_fuel {
                BoundUiPanel::set_entity_active(
                    e,
                    veh.fuel < veh.max_fuel - 5.0,
                    &mut all_vis,
                    &mut all_nodes,
                );
            }
            if let Some(e) = h.btn_repair_car {
                BoundUiPanel::set_entity_active(
                    e,
                    veh.hp < veh.max_hp,
                    &mut all_vis,
                    &mut all_nodes,
                );
            }
        }
        return;
    }

    // Actively driving a vehicle: hide `m_NearCar`, display `m_car` dashboard!
    if let Some(e) = h.near_car_root {
        BoundUiPanel::set_entity_active(e, false, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.car_root {
        BoundUiPanel::set_entity_active(e, true, &mut all_vis, &mut all_nodes);
    }

    let kind = survival
        .active_vehicle_kind
        .or_else(|| client.vehicles.get(&driving_id).map(|v| v.kind))
        .unwrap_or(VehicleKind::OffroadJeep);

    // 1. Live Speedometer (`KM/H`)
    let kmh = (survival.active_vehicle_speed * 3.6).round().max(0.0);
    if let Some(e) = h.speed_text
        && let Ok(mut txt) = all_texts.get_mut(e)
    {
        txt.0 = format!("{kmh:.0}KM/H");
    }

    // 2. Live Fuel Bar & Fuel Gauge Needle (`m_car_you_Fill` + `m_car_you_jiaobiao`)
    let fuel_frac = (f32::from(survival.active_vehicle_fuel_pct) / 100.0).clamp(0.0, 1.0);
    if let Some(e) = h.fuel_fill {
        BoundUiPanel::set_slider_fill(e, fuel_frac, &mut all_nodes, &mut all_bars);
    }
    if let Some(e) = h.fuel_needle
        && let Ok(mut n) = all_nodes.get_mut(e)
    {
        n.left = Val::Px((-9.0 + 84.0 * fuel_frac) * s);
    }

    // 3. Live Vehicle HP Bar & Chassis Damage Tint (`m_car_blood_Fill` + `*cheti`)
    let max_hp = survival.active_vehicle_max_hp.max(1) as f32;
    let hp_frac = (survival.active_vehicle_hp as f32 / max_hp).clamp(0.0, 1.0);
    let hp_tint = if hp_frac > 0.50 {
        Color::WHITE
    } else if hp_frac > 0.25 {
        Color::srgb(0.96, 0.66, 0.20)
    } else {
        Color::srgb(0.95, 0.24, 0.22)
    };
    if let Some(e) = h.hp_fill {
        BoundUiPanel::set_slider_fill(e, hp_frac, &mut all_nodes, &mut all_bars);
        if let Ok(mut img) = all_imgs.get_mut(e) {
            img.color = if hp_frac > 0.50 {
                Color::srgb(0.24, 0.88, 0.46)
            } else {
                hp_tint
            };
        }
    }

    // 4. Toggle archetype-specific silhouette & control cluster (`Car` / `Ship` / `Tank` / `Heli`)
    let is_heli = kind.is_aircraft();
    let is_ship = kind.is_watercraft();
    let is_tank = kind.is_tank();
    let is_car = !is_heli && !is_ship && !is_tank;

    if let Some(e) = h.heli_controller {
        BoundUiPanel::set_entity_active(e, is_heli, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.zaiju_info_root {
        BoundUiPanel::set_entity_active(e, !is_heli, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.car_controller {
        BoundUiPanel::set_entity_active(e, !is_heli, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.car_btns {
        BoundUiPanel::set_entity_active(e, !is_heli, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.car_info {
        BoundUiPanel::set_entity_active(e, is_car, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.ship_info {
        BoundUiPanel::set_entity_active(e, is_ship, &mut all_vis, &mut all_nodes);
    }
    if let Some(e) = h.tank_info {
        BoundUiPanel::set_entity_active(e, is_tank, &mut all_vis, &mut all_nodes);
    }

    for chassis_opt in [h.car_chassis, h.ship_chassis, h.tank_chassis, h.heli_chassis] {
        if let Some(e) = chassis_opt
            && let Ok(mut img) = all_imgs.get_mut(e)
        {
            img.color = hp_tint;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolve_assets_root;

    #[test]
    fn battle_car_panel_json_loads_with_zero_missing_textures_and_required_bindings() {
        let doc = load_ui_panel_doc("ui_panels/BattleCarPanel.json")
            .expect("BattleCarPanel.json should parse");
        assert_eq!(doc.name, "BattleCarPanel");
        let root = resolve_assets_root();
        for tex in &doc.textures {
            if let Some(rel) = &tex.asset_path {
                assert!(
                    root.join(rel).is_file(),
                    "missing BattleCarPanel texture: {rel}"
                );
            }
        }
        for required in [
            "m_InLand/m_NearCar",
            "m_InLand/m_NearCar/btn_NearCarDrive",
            "m_InLand/m_car/vehicleBasicInfo/speed/txt_car_speed",
            "m_InLand/m_car/vehicleBasicInfo/m_car_you/m_car_you_slider/Fill Area/m_car_you_Fill",
            "m_InLand/m_car/vehicleBasicInfo/m_car_blood/m_car_blood_slider/Fill Area/m_car_blood_Fill",
            "m_InLand/m_car/m_zaijiuInfo/m_shipInfo/m_shipcheti",
            "m_InLand/m_car/m_carController/btn_horn",
            "m_InLand/m_car/m_CarBtns/btn_downCar",
        ] {
            assert!(
                doc.script_bindings
                    .iter()
                    .any(|b| b.target_path.as_deref() == Some(required)),
                "missing script binding for {required}"
            );
        }
    }
}

