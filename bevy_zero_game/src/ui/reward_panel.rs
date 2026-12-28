//! Native Unity reward popup overlay (`SC.UI.RewardPanel` + `RewardShowMgr`) driven by
//! `cfg.DropItemCfg`, `cfg.DropItemDetailCfg`, `cfg.TaskCfg`, `cfg.SevenDaysSignInCfg`,
//! `cfg.DaylyGiftCfg`, and `cfg.BlueDiamondGiftCfg`.

use std::collections::{HashSet, VecDeque};

use bevy::prelude::*;
use bevy::text::FontSource;

use crate::audio_mgr::AudioManager;
use crate::config::{
    GameConfigs, LobbyStoreItemSave, LocalizationDb, PlayerProfileSave, resolve_ui_icon_path,
};
use crate::net::wallet::Balance;
use crate::states::AppState;
use crate::store_mgr::StoreMgr;
use crate::ui::panel_loader::{
    AspectFitIcon, BoundUiClick, UiPanelDoc, UiPanelGraphicDto, UiPanelNodeDto, UiRetainedOptions,
    UiTextureDto, compute_panel_canvas_metrics, find_panel_node_mut, load_ui_panel_doc,
    probe_png_dimensions,
    spawn_retained_panel_into, strip_rich_text_tags,
};

const MAX_REWARD_CELLS: usize = 8;

/// Single resolved grant row displayed inside `SC.UI.RewardPanel` (`DropMgr.DropDesInfo`).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewardItemGrant {
    pub drop_type: i32,
    pub item_id: i32,
    pub count: u64,
    pub is_binding: bool,
    pub name: String,
    pub icon_path: Option<String>,
    pub quality: i32,
}

#[derive(Debug, Clone)]
pub struct RewardShowEntry {
    pub title: String,
    pub items: Vec<RewardItemGrant>,
}

/// Global queue mirroring APK `RewardShowMgr` (`SC.UI.RewardPanel`).
#[derive(Resource, Default, Debug)]
pub struct RewardShowMgr {
    queue: VecDeque<RewardShowEntry>,
    pub active: Option<RewardShowEntry>,
    dirty: bool,
}

impl RewardShowMgr {
    pub fn show_rewards(&mut self, title: impl Into<String>, items: Vec<RewardItemGrant>) {
        if items.is_empty() {
            return;
        }
        self.queue.push_back(RewardShowEntry {
            title: title.into(),
            items,
        });
        if self.active.is_none() {
            self.active = self.queue.pop_front();
            self.dirty = true;
        }
    }

    pub fn dismiss_current(&mut self) {
        self.active = self.queue.pop_front();
        self.dirty = true;
    }

    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }
}

#[derive(Component)]
struct RewardPanelOverlayRoot {
    confirm_entity: Option<Entity>,
}

/// Resolves one `(drop_type, id_or_item, qty)` tuple using `cfg.DropType` & `cfg.ItemCfg`.
pub fn grant_from_drop_fields(
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    drop_type: i32,
    raw_id: i32,
    raw_val: i32,
) -> Option<RewardItemGrant> {
    match drop_type {
        0 => Some(RewardItemGrant {
            drop_type: 0,
            item_id: 1,
            count: u64::from(raw_val.max(raw_id).max(1) as u32),
            is_binding: false,
            name: "Gold".to_owned(),
            icon_path: resolve_ui_icon_path("tubiao/tb_jb")
                .or_else(|| resolve_ui_icon_path("shop/jinbi_1")),
            quality: 3,
        }),
        2 => Some(RewardItemGrant {
            drop_type: 2,
            item_id: 2,
            count: u64::from(raw_val.max(raw_id).max(1) as u32),
            is_binding: false,
            name: "Diamonds".to_owned(),
            icon_path: resolve_ui_icon_path("shop/shop_xz_dzs_1")
                .or_else(|| resolve_ui_icon_path("tubiao/tb_zs")),
            quality: 4,
        }),
        19 | 21 | 26 => Some(RewardItemGrant {
            drop_type,
            item_id: 4,
            count: u64::from(raw_val.max(raw_id).max(1) as u32),
            is_binding: false,
            name: "Coupons".to_owned(),
            icon_path: resolve_ui_icon_path("tubiao/tb_hz_cq")
                .or_else(|| resolve_ui_icon_path("shop/shop_xz_djb_1")),
            quality: 4,
        }),
        20 => Some(RewardItemGrant {
            drop_type: 20,
            item_id: 20,
            count: u64::from(raw_val.max(raw_id).max(1) as u32),
            is_binding: false,
            name: "Talent Vouchers".to_owned(),
            icon_path: resolve_ui_icon_path("tubiao/tb_fl")
                .or_else(|| resolve_ui_icon_path("common/common_huoyue")),
            quality: 4,
        }),
        8 | 16 | 22 | 25 => Some(RewardItemGrant {
            drop_type,
            item_id: 10,
            count: u64::from(raw_val.max(raw_id).max(1) as u32),
            is_binding: false,
            name: if drop_type == 16 {
                "Battle EXP"
            } else {
                "Activity Points"
            }
            .to_owned(),
            icon_path: resolve_ui_icon_path("common/common_huoyue")
                .or_else(|| resolve_ui_icon_path("task/task_ty")),
            quality: 3,
        }),
        3 | 18 => {
            let (item_id, qty) = if raw_id > 0 {
                (raw_id, raw_val.max(1))
            } else {
                (raw_val, 1)
            };
            if item_id <= 0 {
                return None;
            }
            let item = configs.item_cfgs.iter().find(|it| it.id == item_id);
            let name = item
                .map(|it| strip_rich_text_tags(l10n.tr(&it.name)).trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Supply #{item_id}"));
            let icon_path = StoreMgr::resolve_item_icon(item_id, "", None, configs)
                .or_else(|| resolve_ui_icon_path("tubiao/tb_fl"));
            Some(RewardItemGrant {
                drop_type,
                item_id,
                count: u64::from(qty as u32),
                is_binding: drop_type == 18,
                name,
                icon_path,
                quality: item.map_or(3, |it| it.quality.max(1)),
            })
        }
        _ => {
            if raw_id > 0 {
                let item = configs.item_cfgs.iter().find(|it| it.id == raw_id);
                let name = item
                    .map(|it| strip_rich_text_tags(l10n.tr(&it.name)).trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Reward #{raw_id}"));
                let icon_path = StoreMgr::resolve_item_icon(raw_id, "", None, configs);
                Some(RewardItemGrant {
                    drop_type,
                    item_id: raw_id,
                    count: u64::from(raw_val.max(1) as u32),
                    is_binding: false,
                    name,
                    icon_path,
                    quality: item.map_or(3, |it| it.quality.max(1)),
                })
            } else {
                None
            }
        }
    }
}

/// Resolves all rewards granted by `cfg.DropItemCfg[drop_id]` (`fixDrops` + `detailIds` -> `cfg.DropItemDetailCfg`).
pub fn resolve_drop_id_rewards(
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    drop_id: i32,
) -> Vec<RewardItemGrant> {
    let mut grants: Vec<RewardItemGrant> = Vec::new();
    let Some(drop) = configs.drop_item_cfgs.iter().find(|d| d.id == drop_id) else {
        return grants;
    };
    for fix in &drop.fix_drops {
        if let Some(grant) =
            grant_from_drop_fields(configs, l10n, fix.drop_type, fix.id, fix.value)
        {
            merge_grant(&mut grants, grant);
        }
    }
    let roll_budget = drop.drop_num.max(1) as usize;
    let mut rolled = 0usize;
    for dref in &drop.detail_ids {
        if dref.probability <= 0 || rolled >= roll_budget {
            continue;
        }
        let Some(detail) = configs
            .drop_item_detail_cfgs
            .iter()
            .find(|dt| dt.id == dref.drop_detail_id)
        else {
            continue;
        };
        if let Some(best) = detail
            .sub_items
            .iter()
            .filter(|sub| sub.value > 0)
            .max_by_key(|sub| sub.probability)
            && let Some(grant) = grant_from_drop_fields(
                configs,
                l10n,
                best.drop_type,
                best.value,
                best.num.max(1),
            )
        {
            merge_grant(&mut grants, grant);
            rolled += 1;
        }
    }
    grants
}

fn merge_grant(grants: &mut Vec<RewardItemGrant>, grant: RewardItemGrant) {
    if let Some(existing) = grants.iter_mut().find(|g| {
        g.drop_type == grant.drop_type
            && g.item_id == grant.item_id
            && g.is_binding == grant.is_binding
    }) {
        existing.count = existing.count.saturating_add(grant.count);
    } else {
        grants.push(grant);
    }
}

/// Resolves rewards for a `TaskCfg` ID via `first_drop_id` or `normal_drop_id`.
pub fn resolve_task_rewards(
    configs: &GameConfigs,
    l10n: &LocalizationDb,
    task_id: i32,
) -> Vec<RewardItemGrant> {
    let Some(task) = configs.task_cfgs.iter().find(|t| t.id == task_id) else {
        return Vec::new();
    };
    let did = if task.first_drop_id > 0 {
        task.first_drop_id
    } else {
        task.normal_drop_id
    };
    resolve_drop_id_rewards(configs, l10n, did)
}

/// Formats a compact human summary string (e.g. `"Gold x500, Supply #70000 x1"`).
pub fn format_reward_summary(grants: &[RewardItemGrant]) -> String {
    if grants.is_empty() {
        return "None".to_owned();
    }
    grants
        .iter()
        .take(3)
        .map(|g| format!("{} x{}", g.name, g.count))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Gold alone, for a reward whose cfg drop resolves to nothing. [designed]
pub fn gold_grant(count: u64) -> Vec<RewardItemGrant> {
    vec![RewardItemGrant {
        drop_type: 0,
        item_id: 1,
        count,
        is_binding: false,
        name: "Gold".to_owned(),
        icon_path: resolve_ui_icon_path("tubiao/tb_jb"),
        quality: 3,
    }]
}

pub fn achievement_grants(configs: &GameConfigs, l10n: &LocalizationDb, id: i32) -> Vec<RewardItemGrant> {
    let grants = configs
        .achievement_tasks
        .iter()
        .find(|a| a.id == id)
        .and_then(|a| a.task_ids.first().copied())
        .map(|task| resolve_task_rewards(configs, l10n, task))
        .unwrap_or_default();
    if grants.is_empty() { gold_grant(250) } else { grants }
}

pub fn sign_in_grants(configs: &GameConfigs, l10n: &LocalizationDb, day: u32) -> Vec<RewardItemGrant> {
    let grants = configs
        .seven_day_signins
        .iter()
        .find(|d| d.id as u32 == day)
        .map(|d| resolve_drop_id_rewards(configs, l10n, d.drop_id))
        .unwrap_or_default();
    if grants.is_empty() { gold_grant(150) } else { grants }
}

pub fn activity_grants(configs: &GameConfigs, l10n: &LocalizationDb, id: i32) -> Vec<RewardItemGrant> {
    let grants = configs
        .activity_tasks
        .iter()
        .find(|a| a.id == id)
        .and_then(|a| a.task_ids.first().copied())
        .map(|task| resolve_task_rewards(configs, l10n, task))
        .unwrap_or_default();
    if grants.is_empty() { gold_grant(200) } else { grants }
}

/// The money among `grants`, which only the server may add to a wallet.
pub fn currency_of(grants: &[RewardItemGrant]) -> Balance {
    let sum = |types: &[i32]| {
        grants
            .iter()
            .filter(|g| types.contains(&g.drop_type))
            .fold(0_u32, |total, g| total.saturating_add(u32::try_from(g.count).unwrap_or(u32::MAX)))
    };
    Balance {
        gold: sum(&[0]),
        coupons: sum(&[19, 21, 26]),
        diamond: sum(&[2]),
    }
}

/// Applies resolved [`RewardItemGrant`] entries cleanly to the player's persistent profile.
/// Money is left out: the server's answer carries the new balance (`ui::wallet`).
pub fn apply_grants_to_profile(profile: &mut PlayerProfileSave, grants: &[RewardItemGrant], configs: &GameConfigs) {
    let mut next_inst = profile
        .lobby_store_items
        .iter()
        .map(|i| i.instance_id)
        .max()
        .unwrap_or(1000)
        + 1;

    for grant in grants {
        match grant.drop_type {
            0 | 2 | 19 | 21 | 26 => {}
            20 => {
                profile.lobby_meta.talent_points = profile
                    .lobby_meta
                    .talent_points
                    .saturating_add(grant.count.min(u64::from(u32::MAX)) as u32);
            }
            8 | 16 | 22 | 25 => {
                profile.exp = profile
                    .exp
                    .saturating_add(grant.count.min(u64::from(u32::MAX)) as u32);
                while profile.exp >= 200 {
                    profile.exp -= 200;
                    profile.level = profile.level.saturating_add(1);
                }
            }
            _ => {
                let qty = grant.count.min(i32::MAX as u64).max(1) as i32;
                if !crate::store_mgr::StoreMgr::is_depot_item(grant.item_id, configs) { continue; }
                if let Some(existing) = profile
                    .lobby_store_items
                    .iter_mut()
                    .find(|s| s.item_id == grant.item_id)
                {
                    existing.count = existing.count.saturating_add(qty);
                } else {
                    profile.lobby_store_items.push(LobbyStoreItemSave {
                        instance_id: next_inst,
                        item_id: grant.item_id,
                        count: qty,
                    });
                    next_inst += 1;
                }
            }
        }
    }
}

/// Plugin rendering `SC.UI.RewardPanel` globally whenever [`RewardShowMgr`] has an active entry.
pub struct RewardPanelPlugin;

impl Plugin for RewardPanelPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RewardShowMgr>()
            .add_systems(OnExit(AppState::MainLobby), clear_reward_panel_on_exit)
            .add_systems(
                Update,
                (
                    handle_reward_panel_clicks,
                    handle_reward_panel_keys,
                    sync_reward_panel_overlay,
                )
                    .chain(),
            );
    }
}

fn clear_reward_panel_on_exit(
    mut mgr: ResMut<RewardShowMgr>,
    roots: Query<Entity, With<RewardPanelOverlayRoot>>,
    mut commands: Commands,
) {
    mgr.queue.clear();
    mgr.active = None;
    mgr.dirty = false;
    for e in &roots {
        commands.entity(e).try_despawn();
    }
}

fn handle_reward_panel_clicks(
    mut clicks: MessageReader<BoundUiClick>,
    roots: Query<&RewardPanelOverlayRoot>,
    mut mgr: ResMut<RewardShowMgr>,
    mut audio: Option<ResMut<AudioManager>>,
) {
    let Ok(root) = roots.single() else {
        clicks.read().count();
        return;
    };
    if !mgr.is_open() {
        return;
    }
    for ev in clicks.read() {
        let hit = ev.panel_name == "RewardPanel"
            && (Some(ev.entity) == root.confirm_entity || ev.node_name == "btn_confirm");
        if hit {
            if let Some(ref mut au) = audio {
                crate::audio_mgr::SoundEffectMgr::play_common_btn(au);
            }
            mgr.dismiss_current();
            break;
        }
    }
}

fn handle_reward_panel_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut mgr: ResMut<RewardShowMgr>,
) {
    if !mgr.is_open() {
        return;
    }
    if keys.just_pressed(KeyCode::Escape)
        || keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::Space)
    {
        mgr.dismiss_current();
    }
}

fn ensure_tex_key(textures: &mut Vec<UiTextureDto>, rel_path: &str) -> String {
    let key = format!("reward_dyn_{rel_path}");
    if !textures.iter().any(|t| t.key == key) {
        textures.push(UiTextureDto {
            key: key.clone(),
            asset_path: Some(rel_path.to_owned()),
            width: 0,
            height: 0,
            ..Default::default()
        });
    }
    key
}

/// [`set_node_image_path`] for art that fills its rectangle. The loader keeps
/// the proportions of a texture it was given no size for, as item icons need,
/// so this one is registered with its size.
fn set_node_image_stretched(
    node: &mut UiPanelNodeDto,
    textures: &mut Vec<UiTextureDto>,
    rel_path: &str,
    color_rgba: [f32; 4],
) {
    set_node_image_path(node, textures, rel_path, color_rgba, false);
    let key = ensure_tex_key(textures, rel_path);
    if let Some([width, height]) = probe_png_dimensions(rel_path)
        && let Some(texture) = textures.iter_mut().find(|t| t.key == key)
    {
        texture.width = width;
        texture.height = height;
    }
}

fn set_node_image_path(
    node: &mut UiPanelNodeDto,
    textures: &mut Vec<UiTextureDto>,
    rel_path: &str,
    color_rgba: [f32; 4],
    preserve_aspect: bool,
) {
    let key = ensure_tex_key(textures, rel_path);
    node.graphic = Some(UiPanelGraphicDto::Image {
        color: color_rgba,
        texture_key: Some(key),
        missing_texture: false,
        image_type: Default::default(),
        preserve_aspect,
        fill_amount: 1.0,
        fill_method: None,
        fill_origin: None,
        border: [0.0; 4],
        raw_name: None,
    });
}

pub(crate) fn prepare_reward_panel_doc(doc: &mut UiPanelDoc, entry: &RewardShowEntry) {
    if let Some(bg) = find_panel_node_mut(&mut doc.root, "m_bg") {
        bg.graphic = Some(UiPanelGraphicDto::Image {
            color: [0.02, 0.04, 0.08, 0.78],
            texture_key: None,
            missing_texture: false,
            image_type: Default::default(),
            preserve_aspect: false,
            fill_amount: 1.0,
            fill_method: None,
            fill_origin: None,
            border: [0.0; 4],
            raw_name: None,
        });
    }

    if let Some(rec) = find_panel_node_mut(&mut doc.root, "m_recording") {
        // Card body (`RawImage`) & title ribbon (`RawImage (1)`).
        if let Some(card) = rec.children.iter_mut().find(|c| c.name == "RawImage") {
            set_node_image_stretched(
                card,
                &mut doc.textures,
                "ui/BagAndBuildPanel_bg_1.png",
                [0.94, 0.96, 1.0, 0.97],
            );
            if let Some(title_n) = find_panel_node_mut(card, "txt_task_name")
                && let Some(UiPanelGraphicDto::Text {
                    ref mut text,
                    ref mut color,
                    ..
                }) = title_n.graphic
            {
                *text = entry.title.clone();
                *color = [0.96, 0.86, 0.42, 1.0];
            }
            if let Some(sub_bar) = card.children.iter_mut().find(|c| c.name == "Image")
                && let Some(lbl) = find_panel_node_mut(sub_bar, "Text")
                && let Some(UiPanelGraphicDto::Text {
                    ref mut text,
                    ref mut color,
                    ..
                }) = lbl.graphic
            {
                *text = "Obtained Rewards:".to_owned();
                *color = [0.88, 0.94, 1.0, 1.0];
            }
            if let Some(btn) = find_panel_node_mut(card, "btn_confirm") {
                btn.is_interactive = true;
                btn.widget_kind = Some("Button".to_owned());
                set_node_image_path(
                    btn,
                    &mut doc.textures,
                    "ui/icons/common/com_anniu_1.png",
                    [1.0, 1.0, 1.0, 1.0],
                    false,
                );
                if let Some(t) = find_panel_node_mut(btn, "Text")
                    && let Some(UiPanelGraphicDto::Text {
                        ref mut text,
                        ref mut color,
                        ..
                    }) = t.graphic
                {
                    *text = "Confirm".to_owned();
                    *color = [0.12, 0.14, 0.18, 1.0];
                }
            }

            let center_x = card.canvas_rect[0] + card.canvas_rect[2] * 0.5;
            if let Some(items_row) = find_panel_node_mut(card, "m_items")
                && let Some(template) = items_row.children.first().cloned()
            {
                let count = entry.items.len().clamp(1, MAX_REWARD_CELLS);
                let cell_w = 132.0_f32;
                let gap = 18.0_f32;
                let total_w = count as f32 * cell_w + (count.saturating_sub(1) as f32) * gap;
                let start_x = center_x - total_w * 0.5;
                let base_x = template.canvas_rect[0];
                let base_y = template.canvas_rect[1];

                items_row.canvas_rect[0] = start_x;
                items_row.canvas_rect[2] = total_w;
                if let Some(ref mut rr) = items_row.canvas_render_rect {
                    rr[0] = start_x;
                    rr[2] = total_w;
                }

                let mut built = Vec::with_capacity(count);
                for i in 0..count {
                    let grant = &entry.items[i];
                    let mut cell = template.clone();
                    let target_x = start_x + i as f32 * (cell_w + gap);
                    shift_reward_subtree(&mut cell, target_x - base_x, 0.0);
                    let _ = base_y;
                    cell.name = format!("reward_cell_{i}");
                    cell.go_ref = None;
                    cell.active_self = true;
                    set_node_image_path(
                        &mut cell,
                        &mut doc.textures,
                        "ui/icons/common/com_bs_wupingdi.png",
                        [0.95, 0.97, 1.0, 0.96],
                        false,
                    );
                    if let Some(bar) = find_panel_node_mut(&mut cell, "Image (1)") {
                        bar.go_ref = None;
                        let qcol = match grant.quality {
                            5 => [0.96, 0.42, 0.24, 1.0],
                            4 => [0.88, 0.64, 0.22, 1.0],
                            3 => [0.28, 0.68, 0.96, 1.0],
                            _ => [0.46, 0.78, 0.48, 1.0],
                        };
                        bar.graphic = Some(UiPanelGraphicDto::Image {
                            color: qcol,
                            texture_key: None,
                            missing_texture: false,
                            image_type: Default::default(),
                            preserve_aspect: false,
                            fill_amount: 1.0,
                            fill_method: None,
                            fill_origin: None,
                            border: [0.0; 4],
                            raw_name: None,
                        });
                    }
                    if let Some(ic) = find_panel_node_mut(&mut cell, "m_icon") {
                        ic.go_ref = None;
                        let icon_rel = grant
                            .icon_path
                            .as_deref()
                            .unwrap_or("ui/icons/common/common_huoyue.png");
                        set_node_image_path(
                            ic,
                            &mut doc.textures,
                            icon_rel,
                            [1.0, 1.0, 1.0, 1.0],
                            true,
                        );
                    }
                    if let Some(num_n) = find_panel_node_mut(&mut cell, "txt_num") {
                        num_n.go_ref = None;
                        if let Some(UiPanelGraphicDto::Text {
                            ref mut text,
                            ref mut color,
                            ..
                        }) = num_n.graphic
                        {
                            *text = format!("x{}", grant.count);
                            *color = [1.0, 0.96, 0.84, 1.0];
                        }
                    }
                    if let Some(bind_n) = find_panel_node_mut(&mut cell, "m_bind") {
                        bind_n.go_ref = None;
                        bind_n.active_self = grant.is_binding;
                        for ch in &mut bind_n.children {
                            ch.go_ref = None;
                            set_node_image_path(
                                ch,
                                &mut doc.textures,
                                "ui/icons/common/com_baohusuo.png",
                                [1.0, 1.0, 1.0, 1.0],
                                true,
                            );
                        }
                    }
                    built.push(cell);
                }
                items_row.children = built;
            }
        }
        if let Some(ribbon) = rec.children.iter_mut().find(|c| c.name == "RawImage (1)") {
            set_node_image_stretched(
                ribbon,
                &mut doc.textures,
                "ui/new_rewardpanel_4.png",
                [1.0, 1.0, 1.0, 1.0],
            );
            if let Some(t) = find_panel_node_mut(ribbon, "Text")
                && let Some(UiPanelGraphicDto::Text {
                    ref mut text,
                    ref mut color,
                    ..
                }) = t.graphic
            {
                *text = "Rewards Claimed".to_owned();
                *color = [1.0, 0.96, 0.85, 1.0];
            }
        }
    }
}

fn shift_reward_subtree(node: &mut UiPanelNodeDto, dx: f32, dy: f32) {
    node.canvas_rect[0] += dx;
    node.canvas_rect[1] += dy;
    if let Some(ref mut rr) = node.canvas_render_rect {
        rr[0] += dx;
        rr[1] += dy;
    }
    for ch in &mut node.children {
        shift_reward_subtree(ch, dx, dy);
    }
}

#[allow(clippy::too_many_arguments)]
fn sync_reward_panel_overlay(
    mut commands: Commands,
    mut mgr: ResMut<RewardShowMgr>,
    configs: Res<GameConfigs>,
    mut audio: Option<ResMut<AudioManager>>,
    asset_server: Res<AssetServer>,
    l10n: Res<LocalizationDb>,
    windows: Query<&Window>,
    existing: Query<Entity, With<RewardPanelOverlayRoot>>,
) {
    if !mgr.dirty {
        return;
    }
    mgr.dirty = false;
    for e in &existing {
        commands.entity(e).try_despawn();
    }
    let Some(ref active) = mgr.active else {
        return;
    };
    let Ok(mut doc) = load_ui_panel_doc("ui_panels/RewardPanel.json") else {
        mgr.dismiss_current();
        return;
    };
    prepare_reward_panel_doc(&mut doc, active);
    if let Some(ref mut au) = audio {
        au.play_id(352, Some(&configs));
    }

    let win_size = windows
        .iter()
        .next()
        .map_or(Vec2::new(1280.0, 720.0), |w| Vec2::new(w.width(), w.height()));
    let metrics = compute_panel_canvas_metrics(&doc, win_size, true);
    let font = FontSource::Handle(asset_server.load("fonts/Arial.ttf"));
    let opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: metrics.scale,
        localize_text: false,
        preview_mode: false,
        interactive_whitelist: Some(HashSet::from(["btn_confirm".to_owned()])),
        ..default()
    };

    let overlay_e = commands
        .spawn((
            Name::new("RewardPanel_Overlay"),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            GlobalZIndex(945),
        ))
        .id();

    let mut confirm_entity = None;
    commands.entity(overlay_e).with_children(|root| {
        let bound = spawn_retained_panel_into(root, &doc, &asset_server, Some(&l10n), &font, &opts);
        confirm_entity = bound.first("btn_confirm");
        for i in 0..MAX_REWARD_CELLS {
            if let Some(icon_e) =
                bound.by_canvas_path(&format!("m_recording/RawImage/m_items/reward_cell_{i}/m_icon"))
            {
                root.commands()
                    .entity(icon_e)
                    .insert_if_new(AspectFitIcon::default());
            }
        }
    });
    commands.entity(overlay_e).insert(RewardPanelOverlayRoot { confirm_entity });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_and_the_ribbon_fill_their_rectangles() {
        let mut app = App::new();
        app.add_plugins((bevy::app::TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Font>()
            .add_systems(
                Startup,
                |mut commands: Commands, assets: Res<AssetServer>| {
                    let mut doc = load_ui_panel_doc("ui_panels/RewardPanel.json").unwrap();
                    let entry = RewardShowEntry {
                        title: String::new(),
                        items: vec![RewardItemGrant {
                            drop_type: 0,
                            item_id: 1,
                            count: 1,
                            is_binding: false,
                            name: "Gold".to_owned(),
                            icon_path: None,
                            quality: 3,
                        }],
                    };
                    prepare_reward_panel_doc(&mut doc, &entry);
                    let mut bound = None;
                    commands.spawn(Node::default()).with_children(|root| {
                        bound = Some(spawn_retained_panel_into(
                            root,
                            &doc,
                            &assets,
                            None,
                            &FontSource::default(),
                            &UiRetainedOptions::default(),
                        ));
                    });
                    commands.insert_resource(Spawned(bound.unwrap()));
                },
            );
        app.update();

        #[derive(Resource)]
        struct Spawned(crate::ui::panel_loader::BoundUiPanel);
        for path in ["m_recording/RawImage", "m_recording/RawImage (1)"] {
            let node = app.world().resource::<Spawned>().0.by_canvas_path(path);
            // Art that keeps its proportions goes on a smaller child instead.
            assert!(app.world().get::<ImageNode>(node.unwrap()).is_some(), "{path}");
        }
    }

    #[test]
    fn resolves_seven_day_signin_and_task_drops_into_real_items() {
        let configs = crate::config::load_small_configs_for_tests();
        let l10n = LocalizationDb::default();

        assert!(!configs.drop_item_cfgs.is_empty());
        assert!(!configs.seven_day_signins.is_empty());

        for day in &configs.seven_day_signins {
            let grants = resolve_drop_id_rewards(&configs, &l10n, day.drop_id);
            assert!(
                !grants.is_empty(),
                "Day {} dropId={} must resolve config rewards",
                day.id,
                day.drop_id
            );
        }

        let mut profile = PlayerProfileSave::default();
        let day1 = resolve_drop_id_rewards(&configs, &l10n, configs.seven_day_signins[0].drop_id);
        let before_items = profile.lobby_store_items.len();
        apply_grants_to_profile(&mut profile, &day1, &configs);
        assert!(profile.lobby_store_items.len() >= before_items);

        let mut mgr = RewardShowMgr::default();
        mgr.show_rewards("Day 1 Sign-In", day1.clone());
        assert!(mgr.is_open());
        mgr.dismiss_current();
        assert!(!mgr.is_open());

        let mut doc = load_ui_panel_doc("ui_panels/RewardPanel.json").unwrap();
        prepare_reward_panel_doc(
            &mut doc,
            &RewardShowEntry {
                title: "Day 1".to_owned(),
                items: day1,
            },
        );
    }
}
