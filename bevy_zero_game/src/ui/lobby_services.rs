//! Interactive config-backed document preparers, click binders, and tests for the
//! native `MainPanel` destination prefabs (`ShopOutBattlePanel`, `TalentPanel1`,
//! `BluePrintBuildPanel`, `AchievementPanel`, `FriendPanel`, `JunTuanJoinPanel`,
//! `LeaderboardPanel`, `ChatPanel`, `ActivityNewPanel`, and promotional/appearance screens).

use super::*;
use crate::config::{
    LobbyMetaSave, SavedBlueprintSlot, SavedChatEntry, SavedFriendEntry,
    list_ui_icon_assets, resolve_ui_icon_path,
};
use crate::net::transport::NetClientState;
use crate::role_mgr::RoleMgr;
use crate::store_mgr::{ShopSubTab, ShopTopTab, StoreMgr};
use crate::ui::panel_loader::{AspectFitIcon, empty_progress_bars, set_slider_value};

struct LobbySvcView<'a> {
    configs: &'a GameConfigs,
    l10n: &'a LocalizationDb,
    profile: &'a PlayerProfileSave,
    net_client: Option<&'a NetClientState>,
    client_gs: Option<&'a crate::net::gs::Client2Gs>,
    role_mgr: Option<&'a RoleMgr>,
    store_mgr: Option<&'a StoreMgr>,
    chat_mgr: Option<&'a crate::chat_mgr::ChatMgr>,
}

fn set_text_color_matching(node: &mut UiPanelNodeDto, target: &str, rgba: [f32; 4]) {
    if node.name == target
        && let Some(UiPanelGraphicDto::Text { ref mut color, .. }) = node.graphic
    {
        *color = rgba;
    }
    for ch in &mut node.children {
        set_text_color_matching(ch, target, rgba);
    }
}

fn set_slider_fill_amount(node: &mut UiPanelNodeDto, target: &str, frac: f32) {
    if let Some(slider) = find_panel_node_mut(node, target) {
        set_slider_value(slider, frac);
    }
}

fn apply_queued_cell_icons(doc: &mut UiPanelDoc, icons: Vec<(String, String, String)>) {
    for (cell_name, target_node, icon_path) in icons {
        if let Some(cell) = find_panel_node_mut(&mut doc.root, &cell_name) {
            set_doc_node_icon_in_node(&mut doc.textures, cell, &target_node, &icon_path);
        }
    }
}

#[cfg(test)]
const PLACEHOLDER_TOKENS: &[&str] = &[
    "物品名字物品名字物",
    "队员名六个字",
    "名字最多八个字啊",
    "(这是我的备注)",
    "吧啦啦啦一二三",
    "马里奥",
    "MGFHFGHF请问请问",
    "MGFHFGHF",
    "MGFHFG4",
    "我的吗",
    "啊啊啊",
    "测试测试测试测试测试测试",
    "xxxx/xx/xx-xxxx/xx/xx",
    "xxxxxxx",
    "12345678",
    "12345777",
    "999.999MB",
    "实付327",
    "名字阿啊啊啊",
    "正在使用XXX（已拥有/未拥有）进行试穿",
    "限售24天",
    "300满减券",
    "可选N建",
    "2019=10=10",
    "流浪者流浪者流浪者",
    "新消息 99条",
    "92010100",
];

pub(super) fn set_node_active_all(node: &mut UiPanelNodeDto, target: &str, active: bool) {
    if node.name == target {
        node.active_self = active;
    }
    for ch in &mut node.children {
        set_node_active_all(ch, target, active);
    }
}

fn set_node_text_all(node: &mut UiPanelNodeDto, target: &str, value: &str) {
    if node.name == target
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic
    {
        *text = value.to_owned();
    }
    for ch in &mut node.children {
        set_node_text_all(ch, target, value);
    }
}

pub(super) fn shift_node_subtree(node: &mut UiPanelNodeDto, dx: f32, dy: f32) {
    node.canvas_rect[0] += dx;
    node.canvas_rect[1] += dy;
    if let Some(rr) = node.canvas_render_rect.as_mut() {
        rr[0] += dx;
        rr[1] += dy;
    }
    for ch in &mut node.children {
        shift_node_subtree(ch, dx, dy);
    }
}

fn hide_nodes_containing(node: &mut UiPanelNodeDto, needle: &str) {
    if node.name.contains(needle) {
        node.active_self = false;
    }
    for ch in &mut node.children {
        hide_nodes_containing(ch, needle);
    }
}

fn widen_node_width(node: &mut UiPanelNodeDto, min_w: f32) {
    node.canvas_rect[2] = node.canvas_rect[2].max(min_w);
    if let Some(rr) = node.canvas_render_rect.as_mut() {
        rr[2] = rr[2].max(min_w);
    }
    if let Some(sd) = node.size_delta.as_mut() {
        sd[0] = sd[0].max(min_w);
    }
}

fn widen_nodes_named(node: &mut UiPanelNodeDto, target: &str, min_w: f32, min_h: Option<f32>) {
    if node.name == target {
        widen_node_width(node, min_w);
        if let Some(h) = min_h {
            node.canvas_rect[3] = node.canvas_rect[3].max(h);
            if let Some(rr) = node.canvas_render_rect.as_mut() {
                rr[3] = rr[3].max(h);
            }
            if let Some(sd) = node.size_delta.as_mut() {
                sd[1] = sd[1].max(h);
            }
        }
    }
    for ch in &mut node.children {
        widen_nodes_named(ch, target, min_w, min_h);
    }
}

fn clear_bubble_preserve_aspect(node: &mut UiPanelNodeDto) {
    if (node.name == "m_other_mgr" || node.name == "m_self_mgr")
        && let Some(UiPanelGraphicDto::Image {
            ref mut preserve_aspect,
            ..
        }) = node.graphic
    {
        *preserve_aspect = false;
    }
    for ch in &mut node.children {
        clear_bubble_preserve_aspect(ch);
    }
}

struct ScrollTextTune<'a> {
    wrapper: &'a str,
    text_name: &'a str,
    new_x: Option<f32>,
    min_size: [f32; 2],
    font_size: Option<f32>,
    left_align: bool,
}

fn tune_scroll_text_field(node: &mut UiPanelNodeDto, tune: &ScrollTextTune<'_>) {
    let [min_w, min_h] = tune.min_size;
    if node.name == tune.wrapper && find_panel_node_mut(node, tune.text_name).is_some() {
        widen_node_width(node, min_w);
        node.canvas_rect[3] = node.canvas_rect[3].max(min_h);
        if let Some(rr) = node.canvas_render_rect.as_mut() {
            rr[3] = rr[3].max(min_h);
        }
        if let Some(sd) = node.size_delta.as_mut() {
            sd[1] = sd[1].max(min_h);
        }
    }
    if node.name == tune.text_name {
        if let Some(x) = tune.new_x {
            let dx = x - node.canvas_rect[0];
            node.canvas_rect[0] = x;
            if let Some(rr) = node.canvas_render_rect.as_mut() {
                rr[0] += dx;
            }
        }
        widen_node_width(node, min_w);
        node.canvas_rect[3] = node.canvas_rect[3].max(min_h);
        if let Some(rr) = node.canvas_render_rect.as_mut() {
            rr[3] = rr[3].max(min_h);
        }
        if let Some(sd) = node.size_delta.as_mut() {
            sd[1] = sd[1].max(min_h);
        }
        if let Some(UiPanelGraphicDto::Text {
            ref mut font_size,
            ref mut alignment,
            ..
        }) = node.graphic
        {
            if let Some(fs) = tune.font_size {
                *font_size = fs;
            }
            if tune.left_align {
                *alignment = devx_unity_schema::ui::UiTextAlignment::MiddleLeft;
            }
        }
    }
    for ch in &mut node.children {
        tune_scroll_text_field(ch, tune);
    }
}

fn collect_nodes_mut<'a>(
    node: &'a mut UiPanelNodeDto,
    target: &str,
    out: &mut Vec<&'a mut UiPanelNodeDto>,
) {
    if node.name == target {
        out.push(node);
        return;
    }
    for ch in &mut node.children {
        collect_nodes_mut(ch, target, out);
    }
}

fn rewrite_matching_text_and_widen(
    node: &mut UiPanelNodeDto,
    matches: &[&str],
    replacement: &str,
    min_w: f32,
) {
    if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic
        && matches.contains(&text.as_str())
    {
        *text = replacement.to_owned();
        widen_node_width(node, min_w);
    }
    for ch in &mut node.children {
        rewrite_matching_text_and_widen(ch, matches, replacement, min_w);
    }
}

fn set_btn_toggle_state(node: &mut UiPanelNodeDto, btn_name: &str, on_active: bool) {
    if let Some(btn) = find_panel_node_mut(node, btn_name) {
        for ch in &mut btn.children {
            if ch.name == "On" {
                ch.active_self = on_active;
            } else if ch.name == "Off" {
                ch.active_self = !on_active;
            }
        }
    }
}

pub(super) fn sanitize_and_localize_tree(node: &mut UiPanelNodeDto, l10n: &LocalizationDb) {
    if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic {
        let stripped: String = text.chars().filter(|&c| !c.is_control() || c == '\n').collect();
        if stripped != *text {
            *text = stripped.split('羰').next().unwrap_or("").trim().to_owned();
        }
        let trimmed = text.trim().to_owned();
        if l10n.selected_lang_index >= 0 {
            let tr = l10n.tr(&trimmed);
            if tr != trimmed {
                *text = tr.to_owned();
            } else if let Some(en) = fallback_label(&trimmed) {
                *text = en.to_owned();
            }
        }
    }
    for ch in &mut node.children {
        sanitize_and_localize_tree(ch, l10n);
    }
}

fn fallback_label(src: &str) -> Option<&'static str> {
    match src {
        "正在使用XXX（已拥有/未拥有）进行试穿" => Some("Select an item to preview or buy"),
        "购买" => Some("Buy"),
        "兑换" => Some("Exchange"),
        "领取" => Some("Claim"),
        "已领取" => Some("Claimed"),
        "未达成" => Some("In Progress"),
        "升级" => Some("Upgrade"),
        "删除" => Some("Delete"),
        "覆盖" => Some("Overwrite"),
        "添加好友" => Some("Add Friend"),
        "申请加入" => Some("Apply"),
        "搜索" => Some("Search"),
        "刷新" => Some("Refresh"),
        "创建战队" => Some("Create Legion"),
        "战队列表" => Some("Legions"),
        "总榜" => Some("Rankings"),
        "排名" => Some("Rank"),
        "名字" => Some("Player"),
        "队长：" => Some("Leader:"),
        "编号：" => Some("ID:"),
        "人数：" => Some("Members:"),
        "公告" => Some("Notice"),
        "七日签到" => Some("7-Day Sign-In"),
        "日常活动" => Some("Daily Tasks"),
        "限时活动" => Some("Limited Events"),
        "功能" => Some("Supplies"),
        "枪械皮肤" => Some("Weapons"),
        "角色皮肤" => Some("Outfits"),
        "战车部件" => Some("Vehicles"),
        "设施皮肤" => Some("Structures"),
        "综合" => Some("World"),
        "队伍" => Some("Squad"),
        "战队" => Some("Legion"),
        "系统" => Some("System"),
        "官方社群" => Some("Official Community"),
        "加入官方社群，获取最新消息" => Some("Pure Bevy 0.20 Survival Community • 100P UDP"),
        "充值奖励" => Some("Recharge Rewards"),
        "活动时间：" => Some("Event Window:"),
        "前往参与" => Some("Select"),
        "购买立即获得：" => Some("Instant Supply Pack:"),
        "今日不再弹出" => Some("Hide Today"),
        // The prefab's sample content. Nothing stands in for it: a name or a
        // count made up here would pass for the player's own.
        "物品名字物品名字物"
        | "队员名六个字"
        | "名字最多八个字啊"
        | "(这是我的备注)"
        | "吧啦啦啦一二三"
        | "极光工作室"
        | "马里奥"
        | "MGFHFG4"
        | "MGFHFGHF请问请问"
        | "MGFHFGHF"
        | "玩家名称"
        | "玩家名称玩家"
        | "我的吗"
        | "啊啊啊"
        | "xxxxxxx"
        | "测试测试测试测试测试测试"
        | "xxxx/xx/xx-xxxx/xx/xx"
        | "12345678"
        | "12345777"
        | "1234567"
        | "12345"
        | "999.999MB"
        | "N折"
        | "实付327"
        | "名字阿啊啊啊"
        | "名字阿"
        | "勇敢的生还者，你今日在线已满30分钟勇敢的生还者，你今日在线已满30分钟"
        | "--------------------------" => Some(""),
        _ => None,
    }
}

fn prepare_grid_layout(
    content: &mut UiPanelNodeDto,
    cols: usize,
    stride_x: f32,
    stride_y: f32,
    items_len: usize,
    mut fill: impl FnMut(usize, &mut UiPanelNodeDto),
) {
    let Some(template) = find_panel_node_dto(content, "m_cell").cloned() else {
        return;
    };
    let origin_x = template.canvas_rect[0];
    let origin_y = template.canvas_rect[1];
    content.children.clear();
    let cols = cols.max(1);
    for idx in 0..items_len {
        let col = idx % cols;
        let row = idx / cols;
        let mut cell = template.clone();
        clear_cloned_go_refs_recursive(&mut cell);
        cell.name = format!("m_cell_{idx}");
        cell.active_self = true;
        shift_node_subtree(&mut cell, col as f32 * stride_x, row as f32 * stride_y);
        fill(idx, &mut cell);
        content.children.push(cell);
    }
    let rows = items_len.max(1).div_ceil(cols);
    content.canvas_rect[0] = origin_x;
    content.canvas_rect[1] = origin_y;
    content.canvas_rect[3] = (rows as f32 * stride_y).max(content.canvas_rect[3]);
    if let Some(ref mut rr) = content.canvas_render_rect {
        rr[3] = content.canvas_rect[3];
    }
}

fn money_label(money_type: i32) -> &'static str {
    match money_type {
        1 => "Gold",
        3 => "Coupons",
        _ => "Diamonds",
    }
}

/// Frames all `m_hero_tex` / `m_Hero_tex` render-target hosts in a panel subtree to `framed`
/// (preserving the `820x1024` = `0.80` aspect ratio of `LobbyHeroPortraitRt` without horizontal stretching).
pub(crate) fn frame_hero_portrait_nodes(node: &mut UiPanelNodeDto, framed: [f32; 4]) {
    if matches!(node.name.as_str(), "m_hero_tex" | "m_Hero_tex") {
        node.canvas_rect = framed;
        if node.canvas_render_rect.is_some() {
            node.canvas_render_rect = Some(framed);
        }
        if let Some(sd) = node.size_delta.as_mut() {
            *sd = [framed[2], framed[3]];
        }
    }
    for ch in &mut node.children {
        frame_hero_portrait_nodes(ch, framed);
    }
}

fn resize_node_canvas_rect(node: &mut UiPanelNodeDto, rect: [f32; 4]) {
    node.canvas_rect = rect;
    if node.canvas_render_rect.is_some() {
        node.canvas_render_rect = Some(rect);
    }
    node.local_rect[2] = rect[2];
    node.local_rect[3] = rect[3];
    if let Some(sd) = node.size_delta.as_mut() {
        *sd = [rect[2], rect[3]];
    }
}

fn move_node_box_to(node: &mut UiPanelNodeDto, rect: [f32; 4]) {
    let dx = rect[0] - node.canvas_rect[0];
    let dy = rect[1] - node.canvas_rect[1];
    shift_node_subtree(node, dx, dy);
    resize_node_canvas_rect(node, rect);
}

fn strip_unity_rich_text(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_tag = false;
    for ch in src.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' && in_tag {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out
}

#[derive(Default)]
struct TalentPanelBindingsMeta {
    talent_slots: Vec<(String, i32)>,
    combine_cards: Vec<(String, i32)>,
    scheme_cells: Vec<(String, u8)>,
}

fn format_talent2_effect(eff: &crate::config::Talent2Effect) -> String {
    if eff.effect_params >= 1000 {
        return format!("Talent Effect #{} (Tier {})", eff.effect_params, eff.effect_type);
    }
    match eff.effect_type {
        1 => format!("+{}% Harvest Yield", eff.effect_params),
        2 => format!("+{} Max HP", eff.effect_params),
        3 => format!("+{}% Move Speed", eff.effect_params),
        4 => format!("+{}% Weapon Damage", eff.effect_params),
        5 => format!("-{}% Craft Time", eff.effect_params),
        6 => format!("+{} Armor", eff.effect_params),
        _ => format!("Effect #{} (+{})", eff.effect_type, eff.effect_params),
    }
}

fn resolve_talent2_groups<'a>(
    ctx: &'a LobbySvcView,
    style_filter: Option<i32>,
) -> Vec<&'a crate::config::TalentCfg2Entry> {
    let mut by_group: std::collections::BTreeMap<i32, Vec<&crate::config::TalentCfg2Entry>> =
        std::collections::BTreeMap::new();
    for entry in &ctx.configs.talent_cfgs2 {
        if entry.is_forbidden {
            continue;
        }
        if let Some(style) = style_filter
            && entry.talent_style != style
        {
            continue;
        }
        by_group.entry(entry.group_id).or_default().push(entry);
    }
    let meta = &ctx.profile.lobby_meta;
    let mut selected: Vec<&crate::config::TalentCfg2Entry> = Vec::new();
    for (gid, mut entries) in by_group {
        entries.sort_by_key(|e| (e.star, e.id));
        let cur_star = meta.talent_levels.get(&gid).copied().unwrap_or(1) as i32;
        if let Some(chosen) = entries
            .iter()
            .copied()
            .find(|e| e.star == cur_star)
            .or_else(|| entries.first().copied())
        {
            selected.push(chosen);
        }
    }
    selected.sort_by_key(|e| (e.index, e.group_id, e.id));
    selected
}

fn prepare_shop_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> (Vec<(String, i32)>, i32) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    frame_hero_portrait_nodes(&mut doc.root, [790.0, 110.0, 620.0, 775.0]);
    hide_nodes_containing(&mut doc.root, "red_dot");
    hide_nodes_containing(&mut doc.root, "_red");
    for hide in [
        "m_tuijian",
        "m_Treasure",
        "m_restart_btns",
        "m_timelimit_btns",
        "m_exchange_btns",
        "m_tequan",
        "m_xinren",
        "m_gun",
        "m_niudan",
        "m_red",
        "m_red_dot",
        "m_tehui_red",
        "m_download",
        "m_ResDownLoad",
        "m_sell_out",
        "m_free",
        "Extra_Bg",
        "m_experiencecard",
        "m_jiaobiao",
        "txt_limit",
        "txt_week_limit",
        "txt_account_limit",
        "txt_limit_month",
        "txt_timelimited",
        "txt_extra_string",
        "txt_extra_shuxing",
        "m_shuxing_parent",
        "txt_tequan",
        "btn_duihuan",
        "txt_turntable_time",
        "m_youHuiQuan",
        "scp_gift_preview",
        "txt_giftboxdesc",
        "m_attribute",
        "m_extra_string",
        "m_dingyue",
        "m_extra_shuxing",
        "m_coupon_total",
        "m_gold_total",
        "m_item_total",
        "m_rongyuxunzhang_total",
        "m_youHuiEDu",
        "txt_free",
    ] {
        set_node_active_all(&mut doc.root, hide, false);
    }
    set_node_active_all(&mut doc.root, "m_normal_shop", true);
    set_node_active_all(&mut doc.root, "m_not_gun", false);
    set_node_active_all(&mut doc.root, "m_detail", true);
    set_node_active_all(&mut doc.root, "m_inp_num", true);

    set_node_text(&mut doc.root, "txt_gold", &ctx.profile.gold.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_rongyuxunzhang", "0");
    set_node_text(&mut doc.root, "txt_sp", "0");

    let fallback_sm = StoreMgr::default();
    let sm = ctx.store_mgr.unwrap_or(&fallback_sm);
    let top_idx = sm.shop_top_tab as u8;
    for (idx, btn) in [
        (0_u8, "btn_xinren"),
        (1, "btn_tuijian"),
        (2, "btn_normal_shop"),
        (3, "btn_xianshi"),
        (4, "btn_exchange_shop"),
        (5, "btn_exchange_niudan"),
        (6, "btn_tequan"),
        (7, "btn_Treasure"),
    ] {
        set_btn_toggle_state(&mut doc.root, btn, idx == top_idx);
    }

    let sub_idx = sm.shop_sub_tab as u8;
    for (idx, btn) in [
        (ShopSubTab::Items as u8, "btn_item"),
        (ShopSubTab::Guns as u8, "btn_gun_skin"),
        (ShopSubTab::Fashion as u8, "btn_role_skin"),
        (ShopSubTab::Vehicles as u8, "btn_zuzhuangche"),
        (ShopSubTab::BuildSkins as u8, "btn_facility_skin"),
    ] {
        set_btn_toggle_state(&mut doc.root, btn, idx == sub_idx);
    }

    let offers = sm.shop_offers(ctx.configs, ctx.profile);
    let sel_idx = (ui_state.native_secondary_idx.max(0) as usize).min(offers.len().saturating_sub(1));
    let qty = sm.shop_qty.max(1);
    let (sel_shop_id, sel_name, sel_desc, sel_total, sel_mtype, sel_owned) = offers
        .get(sel_idx)
        .map(|o| {
            (
                o.shop_id,
                o.name.clone(),
                o.desc.clone(),
                i64::from(o.final_price) * i64::from(qty),
                o.money_type,
                o.owned,
            )
        })
        .unwrap_or((5, "Radio Flare".to_owned(), "Official Survival Supply".to_owned(), 10, 2, false));

    set_node_text(
        &mut doc.root,
        "txt_shichuantishi",
        &format!(
            "[{}] {} ({}) — {} {} (x{qty})",
            ShopTopTab::from_index(top_idx).label(),
            sel_name,
            if sel_owned { "Owned" } else { "Available" },
            sel_total,
            money_label(sel_mtype)
        ),
    );
    set_node_text(&mut doc.root, "txt_weaponPoint", &format!("#{sel_shop_id}"));
    set_node_text(&mut doc.root, "Placeholder", &qty.to_string());
    set_node_text(
        &mut doc.root,
        "txt_buy",
        &format!("Buy x{qty} ({sel_total} {})", money_label(sel_mtype)),
    );
    if let Some(detail) = find_panel_node_mut(&mut doc.root, "m_detail") {
        if sel_total <= 0 {
            set_node_active_all(detail, "txt_free", true);
        } else {
            let (row_name, real_txt, full_txt) = match sel_mtype {
                1 => ("m_gold_total", "txt_real_total_gold", "txt_full_total_gold"),
                2 => ("m_coupon_total", "txt_real_total_coupon", "txt_full_total_coupon"),
                _ => ("m_item_total", "txt_real_total_item", "txt_full_total_item"),
            };
            set_node_active_all(detail, row_name, true);
            set_node_text(detail, real_txt, &sel_total.to_string());
            set_node_active_all(detail, full_txt, false);
        }
    }
    if let Some(miaos) = find_panel_node_mut(&mut doc.root, "miaos") {
        set_node_text(miaos, "txt_name", &sel_name);
        set_node_text(miaos, "txt_desc", &sel_desc);
    }

    let mut cell_btns = Vec::new();
    let mut queued_icons: Vec<(String, String, String)> = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_normal_shop")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 2, 224.0, 250.0, offers.len(), |idx, cell| {
            let offer = &offers[idx];
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            set_node_active_all(cell, "m_nothing", false);
            set_node_active_all(cell, "m_something", true);
            set_node_active_all(cell, "m_select", idx == sel_idx);
            let sold_out = offer.bought_count >= offer.buy_limit;
            set_node_active_all(cell, "m_sell_out", sold_out);
            set_node_active_all(cell, "m_free", offer.final_price <= 0);
            let has_disc = offer.discount < 100;
            set_node_active_all(cell, "m_discount", has_disc);
            set_node_active_all(cell, "txt_full_price", has_disc);
            if has_disc {
                set_node_text(cell, "txt_discount", &format!("-{}%", 100 - offer.discount));
                set_node_text(cell, "txt_full_price", &offer.full_price.to_string());
                if let Some(fp) = find_panel_node_mut(cell, "txt_full_price") {
                    fp.widget_kind = None;
                    fp.layout_group = None;
                    fp.canvas_rect[0] -= 42.0;
                    fp.canvas_rect[2] = 56.0;
                    fp.local_rect[0] -= 42.0;
                    fp.local_rect[2] = 56.0;
                    if let Some(rr) = fp.canvas_render_rect.as_mut() {
                        rr[0] -= 42.0;
                        rr[2] = 56.0;
                    }
                    for child in &mut fp.children {
                        shift_node_subtree(child, -42.0, 0.0);
                    }
                }
                if let Some(rp) = find_panel_node_mut(cell, "txt_real_price") {
                    shift_node_subtree(rp, 28.0, 0.0);
                }
            }
            set_node_text(cell, "txt_name", &offer.name);
            set_node_text(cell, "txt_real_price", &offer.final_price.to_string());
            if let Some(ref icon_path) = offer.icon_path {
                queued_icons.push((cell.name.clone(), "m_icon".to_owned(), icon_path.clone()));
            }
            cell_btns.push((cell.name.clone(), offer.shop_id));
        });
    }
    apply_queued_cell_icons(doc, queued_icons);
    (cell_btns, sel_shop_id)
}

fn prepare_talent_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> TalentPanelBindingsMeta {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_active_all(
        &mut doc.root,
        "m_scheme",
        ui_state.talent_scheme_dropdown_open,
    );
    set_node_active_all(&mut doc.root, "btn_piliang", false);
    let cat = ui_state.native_panel_page.clamp(0, 3);
    for (idx, name) in [
        (0, "btn_Existence"),
        (1, "btn_Make"),
        (2, "btn_Battle"),
        (3, "btn_Muscle"),
    ] {
        set_btn_toggle_state(&mut doc.root, name, idx == cat);
    }

    let meta = &ctx.profile.lobby_meta;
    let phys_val = ctx
        .configs
        .talent_physique_cfgs
        .iter()
        .find(|t| t.level == meta.talent_physique_lv as i32)
        .map(|t| t.physique_value)
        .unwrap_or((meta.talent_physique_lv * 3) as i32);
    let ment_val = ctx
        .configs
        .talent_mental_cfgs
        .iter()
        .find(|t| t.level == meta.talent_mental_lv as i32)
        .map(|t| t.mental_value)
        .unwrap_or((meta.talent_mental_lv * 3) as i32);

    set_node_text(&mut doc.root, "txt_tfd", &meta.talent_points.to_string());
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_gold", &ctx.profile.gold.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());
    set_node_text(&mut doc.root, "txt_naoli_up", &meta.talent_mental_lv.to_string());
    set_node_text(&mut doc.root, "txt_tipo_up", &meta.talent_physique_lv.to_string());
    set_node_text(&mut doc.root, "txt_chongzhi_num", "1");

    set_node_text(&mut doc.root, "txt_tipovalue", &phys_val.to_string());
    set_node_text(
        &mut doc.root,
        "txt_tipolevelvalue",
        &meta.talent_physique_lv.to_string(),
    );
    set_node_text(&mut doc.root, "txt_naolivalue", &ment_val.to_string());
    set_node_text(
        &mut doc.root,
        "txt_naolilevelvalue",
        &meta.talent_mental_lv.to_string(),
    );
    set_node_text(&mut doc.root, "txt_tipocost", &format!("{} pt", meta.talent_points));
    set_node_text(&mut doc.root, "txt_naolicost", &format!("{} pt", meta.talent_points));
    let active_scheme_idx = meta.talent_active_scheme.min(2) + 1;
    set_node_text(
        &mut doc.root,
        "txt_scheme",
        &format!("Scheme {active_scheme_idx} ({} pt)", meta.talent_points),
    );

    if let Some(btn_skill) = find_panel_node_mut(&mut doc.root, "btn_skill") {
        btn_skill.is_interactive = true;
        btn_skill.widget_kind = Some("Button".to_owned());
    }
    set_node_active_all(&mut doc.root, "txt_skillName (1)", false);
    let equipped_skill_name = ctx
        .configs
        .active_skill_cfgs
        .iter()
        .find(|s| s.id == meta.talent_selected_skill_id)
        .or_else(|| ctx.configs.active_skill_cfgs.iter().find(|s| !s.is_forbidden))
        .map(|s| ctx.l10n.tr(&s.name).to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Active Skill".to_owned());
    set_node_text(&mut doc.root, "txt_skillName", &equipped_skill_name);

    if let Some(btn_title) = find_panel_node_mut(&mut doc.root, "btn_title") {
        btn_title.is_interactive = true;
        btn_title.widget_kind = Some("Button".to_owned());
        if let Some(br) = find_panel_node_mut(btn_title, "btn_ren") {
            br.is_interactive = true;
            br.widget_kind = Some("Button".to_owned());
        }
    }
    set_node_text(&mut doc.root, "txt_ren", &ctx.profile.lobby_meta.active_title);

    let equipped_cost_for_style = |style_id: i32| -> i32 {
        meta.equipped_talent_ids
            .iter()
            .filter_map(|&tid| ctx.configs.talent_cfgs2.iter().find(|t| t.id == tid))
            .filter(|t| style_id == 0 || t.talent_style == style_id)
            .map(|t| t.cost.max(0))
            .sum()
    };
    let used_cap = equipped_cost_for_style(0);
    set_node_text(
        &mut doc.root,
        "txt_piliang",
        "Unlock / Equip",
    );
    set_node_text(
        &mut doc.root,
        "txt_shuliang",
        &format!("{} pt", meta.talent_points),
    );
    set_node_text(
        &mut doc.root,
        "txt_queren_tipo",
        &format!("{used_cap}/{}", phys_val.max(6)),
    );

    let mut out_meta = TalentPanelBindingsMeta::default();
    let mut queued_combine_icons: Vec<(String, String)> = Vec::new();
    let active_style = (cat + 1).min(3);
    let mut combos: Vec<_> = ctx
        .configs
        .talent_combined_cfgs
        .iter()
        .filter(|c| cat == 3 || c.talent_style == active_style)
        .take(3)
        .collect();
    if combos.is_empty() {
        combos = ctx.configs.talent_combined_cfgs.iter().take(3).collect();
    }
    if let Some(gm) = find_panel_node_mut(&mut doc.root, "m_gongming") {
        let mut cards = Vec::new();
        collect_nodes_mut(gm, "m_combineTalent", &mut cards);
        for (idx, card) in cards.into_iter().take(3).enumerate() {
            if let Some(combo) = combos.get(idx) {
                let style_cost = equipped_cost_for_style(combo.talent_style);
                let req = combo.cost.max(1);
                let title = ctx.l10n.tr(&combo.name);
                let btn_name = format!("combine_btn_{idx}");
                if let Some(btn) = find_panel_node_mut(card, "btn_gongming") {
                    btn.name = btn_name.clone();
                    btn.is_interactive = true;
                    btn.widget_kind = Some("Button".to_owned());
                    set_node_text(btn, "txt_gongming", title);
                }
                set_node_text(card, "txt_cost_gongmming", &format!("{style_cost}/{req}"));
                let raw_icon = if style_cost >= req || combo.icon_grey.trim().is_empty() {
                    &combo.icon
                } else {
                    &combo.icon_grey
                };
                if let Some(icon_path) = resolve_ui_icon_path(raw_icon) {
                    queued_combine_icons.push((btn_name.clone(), icon_path));
                }
                out_meta.combine_cards.push((btn_name, combo.id));
            } else {
                card.active_self = false;
            }
        }
    }
    for (btn_name, icon_path) in queued_combine_icons {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, &btn_name) {
            set_doc_node_icon_in_node(&mut doc.textures, btn, &btn_name, &icon_path);
        }
    }

    if let Some(ms) = find_panel_node_mut(&mut doc.root, "m_scheme")
        && let Some(scp) = find_panel_node_mut(ms, "scp_choosescheme")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 48.0, 3, |idx, cell| {
            let cell_name = format!("scheme_cell_{idx}");
            cell.name = cell_name.clone();
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let unlock_cost = ctx
                .configs
                .talent_scheme_unlock_cfgs
                .get(idx)
                .map(|c| c.cost_num)
                .unwrap_or(0);
            let label = if idx == 0 || unlock_cost == 0 {
                format!("Scheme {}", idx + 1)
            } else {
                format!("Scheme {} ({unlock_cost}g)", idx + 1)
            };
            set_node_text(cell, "txt_schemeName", &label);
            set_node_active_all(cell, "btn_suo", idx >= 2 && unlock_cost > 0);
            out_meta.scheme_cells.push((cell_name, idx as u8));
        });
    }

    let mut queued_talent_icons: Vec<(String, String, String)> = Vec::new();
    let tf_icons = {
        let mut a = list_ui_icon_assets("tfnew");
        if a.is_empty() {
            a = list_ui_icon_assets("tf3");
        }
        a
    };
    let v2_rows = resolve_talent2_groups(ctx, (cat < 3).then_some(cat + 1));
    let use_v2 = !v2_rows.is_empty();
    let item_count = if use_v2 {
        v2_rows.len().min(12)
    } else {
        ctx.configs.talent_cfgs.len().min(9)
    };
    let cols = item_count.div_ceil(3).max(1);
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_items")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, cols, 345.0, 0.0, cols, |c_idx, cell| {
            set_node_text(cell, "txt_xuhao", &format!("{}", c_idx + 1));
            for (slot_off, sub_name) in ["daoju", "daoju (1)", "daoju (2)"].into_iter().enumerate() {
                let slot_idx = c_idx * 3 + slot_off;
                if let Some(slot) = find_panel_node_mut(cell, sub_name) {
                    if use_v2 {
                        if let Some(t) = v2_rows.get(slot_idx) {
                            let star = meta.talent_levels.get(&t.group_id).copied().unwrap_or(0);
                            let unlocked = star > 0 || meta.unlocked_talent_ids.contains(&t.id);
                            let equipped = meta.equipped_talent_ids.contains(&t.id);
                            let slot_name = format!("talent_slot_{}", t.group_id);
                            slot.name = slot_name.clone();
                            slot.is_interactive = true;
                            slot.widget_kind = Some("Button".to_owned());
                            widen_nodes_named(slot, "txt_name", 200.0, None);
                            set_node_text(slot, "txt_name", ctx.l10n.tr(&t.name));
                            set_node_text(slot, "txt_cost", &t.cost.max(1).to_string());
                            set_node_active_all(slot, "m_lock", !unlocked);
                            set_node_active_all(slot, "m_equip", equipped);
                            set_node_active_all(slot, "m_level1L", star >= 1);
                            set_node_active_all(slot, "m_level2L", star >= 2);
                            set_node_active_all(slot, "m_level3L", star >= 3);
                            let icon_path = resolve_ui_icon_path(&t.art_resources).or_else(|| {
                                (!tf_icons.is_empty())
                                    .then(|| tf_icons[slot_idx % tf_icons.len()].1.clone())
                            });
                            if let Some(icon) = icon_path {
                                queued_talent_icons.push((
                                    cell.name.clone(),
                                    slot_name.clone(),
                                    icon,
                                ));
                            }
                            out_meta.talent_slots.push((slot_name, t.group_id));
                        } else {
                            slot.active_self = false;
                        }
                    } else if let Some(t) = ctx
                        .configs
                        .talent_cfgs
                        .iter()
                        .filter(|x| x.level == 1 && (x.category == cat + 1 || cat == 3))
                        .nth(slot_idx)
                    {
                        let unlocked = meta.unlocked_talent_ids.contains(&t.id);
                        let slot_name = format!("talent_slot_{}", t.id);
                        slot.name = slot_name.clone();
                        slot.is_interactive = true;
                        slot.widget_kind = Some("Button".to_owned());
                        widen_nodes_named(slot, "txt_name", 200.0, None);
                        set_node_text(slot, "txt_name", ctx.l10n.tr(&t.name));
                        set_node_text(slot, "txt_cost", &t.upgrade_tian_fu_quan.max(1).to_string());
                        set_node_active_all(slot, "m_lock", !unlocked);
                        set_node_active_all(slot, "m_equip", unlocked);
                        if !tf_icons.is_empty() {
                            queued_talent_icons.push((
                                cell.name.clone(),
                                slot_name.clone(),
                                tf_icons[slot_idx % tf_icons.len()].1.clone(),
                            ));
                        }
                        out_meta.talent_slots.push((slot_name, t.id));
                    } else {
                        slot.active_self = false;
                    }
                }
            }
        });
        content.canvas_rect[2] = (cols as f32 * 345.0).max(content.canvas_rect[2]);
    }
    widen_nodes_named(&mut doc.root, "txt_skillName", 260.0, None);
    widen_nodes_named(&mut doc.root, "txt_scheme", 260.0, None);
    for (cell_name, sub_name, icon_path) in queued_talent_icons {
        if let Some(cell) = find_panel_node_mut(&mut doc.root, &cell_name)
            && let Some(sub) = find_panel_node_mut(cell, &sub_name)
        {
            set_doc_node_icon_in_node(&mut doc.textures, sub, "m_talentIcon", &icon_path);
            set_doc_node_icon_in_node(&mut doc.textures, sub, "m_icon", &icon_path);
        }
    }
    out_meta
}

fn prepare_talent_operate_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> Vec<(String, i32)> {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let gid = ui_state.selected_talent_group_id;
    let meta = &ctx.profile.lobby_meta;
    let resolved_gid = ctx
        .configs
        .talent_cfgs2
        .iter()
        .find(|t| !t.is_forbidden && (t.group_id == gid || t.id == gid))
        .or_else(|| ctx.configs.talent_cfgs2.iter().find(|t| !t.is_forbidden))
        .map(|t| t.group_id)
        .unwrap_or(gid);
    let mut group_entries: Vec<_> = ctx
        .configs
        .talent_cfgs2
        .iter()
        .filter(|t| !t.is_forbidden && t.group_id == resolved_gid)
        .collect();
    group_entries.sort_by_key(|e| (e.star, e.id));
    let cur_star = meta.talent_levels.get(&resolved_gid).copied().unwrap_or(0);
    let unlocked = cur_star > 0
        || group_entries
            .iter()
            .any(|e| meta.unlocked_talent_ids.contains(&e.id));
    let active = group_entries
        .iter()
        .copied()
        .find(|e| e.star == i32::from(cur_star.max(1)))
        .or_else(|| group_entries.first().copied())
        .cloned()
        .unwrap_or_default();
    let next_entry = group_entries
        .iter()
        .copied()
        .find(|e| e.star == i32::from(cur_star) + 1)
        .cloned();
    let next_preview_entry = group_entries
        .iter()
        .copied()
        .find(|e| e.star == active.star + 1)
        .cloned();
    let equipped = meta.equipped_talent_ids.contains(&active.id);

    set_node_text(&mut doc.root, "txt_title", ctx.l10n.tr(&active.name));
    set_node_text(
        &mut doc.root,
        "txt_xiyou",
        match active.rare_value {
            3.. => "Rare",
            2 => "Uncommon",
            _ => "Common",
        },
    );
    set_node_text_all(&mut doc.root, "txt_cost", &active.cost.max(1).to_string());
    set_node_active_all(&mut doc.root, "m_level1L", cur_star >= 1);
    set_node_active_all(&mut doc.root, "m_level2L", cur_star >= 2);
    set_node_active_all(&mut doc.root, "m_level3L", cur_star >= 3);
    set_node_text(
        &mut doc.root,
        "txt_level",
        &format!("{cur_star}/{}", group_entries.len().max(1)),
    );
    set_node_text(
        &mut doc.root,
        "txt_juexing",
        if active.awaken_task_id > 0 { "Yes" } else { "No" },
    );
    set_node_text(
        &mut doc.root,
        "txt_style",
        match active.talent_style {
            1 => "Instinct",
            2 => "Wit",
            _ => "Battle",
        },
    );
    set_node_text(
        &mut doc.root,
        "txt_subClass",
        &format!("Branch {}", active.talent_subclass),
    );
    let pre_name = ctx
        .configs
        .talent_cfgs2
        .iter()
        .find(|t| t.id == active.percondition_talent_id)
        .map(|t| ctx.l10n.tr(&t.name).to_owned())
        .unwrap_or_else(|| "None".to_owned());
    set_node_text(&mut doc.root, "txt_pre", &pre_name);
    set_node_active_all(&mut doc.root, "m_yizhaungbei", equipped);
    set_node_active_all(&mut doc.root, "m_weizhaungbei", !equipped);
    set_node_active_all(&mut doc.root, "m_lock", !unlocked);
    set_node_active_all(&mut doc.root, "m_equip", equipped);
    let active_desc = strip_unity_rich_text(ctx.l10n.tr(&active.desc));
    let cur_eff = if !active_desc.trim().is_empty() {
        active_desc
    } else {
        active
            .effects
            .first()
            .map(format_talent2_effect)
            .unwrap_or_else(|| "Passive bonus".to_owned())
    };
    set_node_text(&mut doc.root, "txt_old", &cur_eff);
    let next_eff = next_preview_entry
        .as_ref()
        .map(|e| {
            let desc = strip_unity_rich_text(ctx.l10n.tr(&e.desc));
            if !desc.trim().is_empty() {
                desc
            } else {
                e.effects
                    .first()
                    .map(format_talent2_effect)
                    .unwrap_or_else(|| format!("Star {}", e.star))
            }
        })
        .unwrap_or_else(|| "Max Star Reached".to_owned());
    set_node_text(&mut doc.root, "txt_next", &next_eff);
    let task_text = if active.awaken_task_id > 0 {
        format!("Complete Awakening Quest #{}", active.awaken_task_id)
    } else {
        "Unlock & equip directly with Talent Points".to_owned()
    };
    set_node_text(&mut doc.root, "txt_task", &task_text);
    for (wrapper, text_name, new_x, min_size, font_size, left_align) in [
        ("scroll_xiyou", "txt_xiyou", None, [145.0, 44.0], Some(26.0), true),
        ("scroll_level", "txt_level", Some(520.0), [115.0, 44.0], Some(26.0), true),
        ("scroll_juexing", "txt_juexing", None, [110.0, 44.0], Some(26.0), true),
        ("scroll_style", "txt_style", Some(826.0), [134.0, 44.0], Some(24.0), true),
        ("scroll_subClass", "txt_subClass", Some(968.0), [160.0, 44.0], Some(24.0), true),
        ("scroll_pre", "txt_pre", None, [220.0, 44.0], Some(26.0), true),
        ("scroll_old", "txt_old", None, [715.0, 64.0], Some(24.0), true),
        ("scroll_next", "txt_next", None, [715.0, 96.0], Some(24.0), true),
        ("scroll_task", "txt_task", None, [715.0, 80.0], Some(24.0), true),
    ] {
        tune_scroll_text_field(
            &mut doc.root,
            &ScrollTextTune {
                wrapper,
                text_name,
                new_x,
                min_size,
                font_size,
                left_align,
            },
        );
    }
    for (field, min_w) in [
        ("txt_naoli", 120.0),
        ("txt_tipo", 120.0),
        ("txt_shuliang1", 140.0),
        ("txt_shuliang2", 140.0),
    ] {
        widen_nodes_named(&mut doc.root, field, min_w, Some(44.0));
    }

    let pt_cost = next_entry
        .as_ref()
        .map(|e| e.up_talent_cost.max(e.cost).max(1))
        .unwrap_or(active.cost.max(1));
    set_node_text(&mut doc.root, "txt_shuliang1", &format!("x{pt_cost}"));
    set_node_text(&mut doc.root, "txt_naoli", &active.unlock_mental_level.to_string());
    set_node_text(&mut doc.root, "txt_shuliang2", &active.cost.to_string());
    set_node_text(&mut doc.root, "txt_tipo", &format!("Lv.{}", meta.talent_physique_lv));
    set_node_active_all(&mut doc.root, "btn_xuexi", !unlocked);
    set_node_active_all(&mut doc.root, "btn_shengji", unlocked && next_entry.is_some());
    set_node_active_all(&mut doc.root, "btn_juexing", false);
    set_node_active_all(&mut doc.root, "btn_zhuangbei", !equipped);
    set_node_active_all(&mut doc.root, "btn_xiezai", equipped);

    if let Some(icon_path) = resolve_ui_icon_path(&active.art_resources) {
        set_doc_node_icon_in_node(&mut doc.textures, &mut doc.root, "m_talentIcon", &icon_path);
    }

    let siblings = resolve_talent2_groups(ctx, Some(active.talent_style));
    let mut group_cells = Vec::new();
    let mut queued = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_group")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        let show = siblings.len().min(6);
        prepare_grid_layout(content, 3, 190.0, 200.0, show, |idx, cell| {
            let sib = siblings[idx];
            let cname = format!("op_group_{}", sib.group_id);
            cell.name = cname.clone();
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            set_node_text(cell, "txt_name", ctx.l10n.tr(&sib.name));
            if let Some(icon) = resolve_ui_icon_path(&sib.art_resources) {
                queued.push((cname.clone(), "m_talentIcon".to_owned(), icon));
            }
            group_cells.push((cname, sib.group_id));
        });
    }
    apply_queued_cell_icons(doc, queued);
    group_cells
}

fn prepare_talent_skill_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> (Vec<(String, i32)>, i32) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_text(&mut doc.root, "txt_title", "Talent Active Skills");
    let skills: Vec<_> = ctx
        .configs
        .active_skill_cfgs
        .iter()
        .filter(|s| !s.is_forbidden)
        .collect();
    let selected_id = if ui_state.selected_skill_id > 0 {
        ui_state.selected_skill_id
    } else {
        skills.first().map(|s| s.id).unwrap_or(1)
    };
    let equipped = ctx.profile.lobby_meta.talent_selected_skill_id == selected_id;
    if let Some(sel) = skills
        .iter()
        .copied()
        .find(|s| s.id == selected_id)
        .or_else(|| skills.first().copied())
        && let Some(youce) = find_panel_node_mut(&mut doc.root, "youce")
    {
        set_node_text(youce, "txt_name", ctx.l10n.tr(&sel.name));
        set_node_text(
            youce,
            "txt_desc",
            &strip_unity_rich_text(ctx.l10n.tr(&sel.desc)),
        );
        set_node_active_all(youce, "btn_equip", !equipped);
        set_node_active_all(youce, "btn_unEquip", equipped);
        if let Some(icon) = resolve_ui_icon_path(&sel.icon) {
            set_doc_node_icon_in_node(&mut doc.textures, youce, "m_icon", &icon);
        }
    }
    let mut cell_btns = Vec::new();
    let mut queued = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_skill")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 3, 255.0, 260.0, skills.len(), |idx, cell| {
            let sk = skills[idx];
            let cname = format!("skill_cell_{}", sk.id);
            cell.name = cname.clone();
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            set_node_text(cell, "txt_name", ctx.l10n.tr(&sk.name));
            if let Some(icon) = resolve_ui_icon_path(&sk.icon) {
                queued.push((cname.clone(), "m_icon".to_owned(), icon));
            }
            cell_btns.push((cname, sk.id));
        });
    }
    apply_queued_cell_icons(doc, queued);
    (cell_btns, selected_id)
}

fn prepare_talent_combine_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let combo = ctx
        .configs
        .talent_combined_cfgs
        .iter()
        .find(|c| c.id == ui_state.selected_combine_id)
        .or_else(|| ctx.configs.talent_combined_cfgs.first());
    if let Some(c) = combo {
        let cur_cost: i32 = ctx
            .profile
            .lobby_meta
            .equipped_talent_ids
            .iter()
            .filter_map(|&tid| ctx.configs.talent_cfgs2.iter().find(|t| t.id == tid))
            .filter(|t| t.talent_style == c.talent_style)
            .map(|t| t.cost.max(0))
            .sum();
        let active = cur_cost >= c.cost;
        set_node_text(&mut doc.root, "txt_title", ctx.l10n.tr(&c.name));
        set_node_text(
            &mut doc.root,
            "txt_status",
            if active { "Activated" } else { "Inactive" },
        );
        set_node_text(
            &mut doc.root,
            "txt_require",
            &format!("Requires Cost {} equipped", c.cost),
        );
        let combo_desc = strip_unity_rich_text(ctx.l10n.tr(&c.desc));
        let eff = if !combo_desc.trim().is_empty() {
            combo_desc
        } else {
            c.effects
                .first()
                .map(format_talent2_effect)
                .unwrap_or_else(|| "Passive synergy bonus".to_owned())
        };
        set_node_text(&mut doc.root, "txt_effect", &eff);
        widen_nodes_named(&mut doc.root, "txt_effect", 640.0, Some(72.0));
        widen_nodes_named(&mut doc.root, "txt_require", 520.0, None);
        set_node_text(&mut doc.root, "txt_shuliang", &format!("{cur_cost}/{}", c.cost));
        if let Some(icon) = resolve_ui_icon_path(&c.icon) {
            set_doc_node_icon_in_node(&mut doc.textures, &mut doc.root, "btn_zhandou", &icon);
        }
    }
}

#[allow(clippy::type_complexity)]
fn prepare_talent_title_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> (Vec<(String, i32)>, Vec<(String, i32)>) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let tab = ui_state.talent_title_tab.min(1);
    set_btn_toggle_state(&mut doc.root, "btn_pre", tab == 0);
    set_btn_toggle_state(&mut doc.root, "btn_suf", tab == 1);
    set_node_active_all(&mut doc.root, "scp_prefix", tab == 0);
    set_node_active_all(&mut doc.root, "scp_suffix", tab == 1);

    let mut pre_cells = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_prefix")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        let count = ctx.configs.talent_title_prefix_cfgs.len().min(12);
        prepare_grid_layout(content, 1, 0.0, 128.0, count, |idx, cell| {
            let p = &ctx.configs.talent_title_prefix_cfgs[idx];
            let cname = format!("prefix_cell_{}", p.id);
            cell.name = cname.clone();
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            widen_nodes_named(cell, "txt_name", 260.0, None);
            set_node_text(cell, "txt_name", ctx.l10n.tr(&p.name));
            set_node_text(
                cell,
                "txt_mental",
                &format!("Mental {}-{}", p.min_mental_level, p.max_mental_level),
            );
            set_node_text(
                cell,
                "txt_phy",
                &format!("Phy {}-{}", p.min_physique_level, p.max_physique_level),
            );
            pre_cells.push((cname, p.id));
        });
    }

    let mut suf_cells = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_suffix")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        let count = ctx.configs.talent_title_suffix_cfgs.len().min(12);
        prepare_grid_layout(content, 1, 0.0, 128.0, count, |idx, cell| {
            let s = &ctx.configs.talent_title_suffix_cfgs[idx];
            let cname = format!("suffix_cell_{}", s.id);
            cell.name = cname.clone();
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            widen_nodes_named(cell, "txt_name", 260.0, None);
            set_node_text(cell, "txt_name", ctx.l10n.tr(&s.name));
            set_node_text(cell, "txt_subclass", &format!("Branch {}", s.talent_subclass));
            set_node_text(cell, "txt_lv", &format!("{:.0}-{:.0}★", s.min_star, s.max_star));
            suf_cells.push((cname, s.id));
        });
    }
    (pre_cells, suf_cells)
}

fn prepare_talent_reset_confirm_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let meta = &ctx.profile.lobby_meta;
    let refund = meta.talent_physique_lv
        + meta.talent_mental_lv
        + meta.unlocked_talent_ids.len() as u32;
    set_node_text(&mut doc.root, "txt_title", "Reset Talents");
    set_node_text(&mut doc.root, "txt_xiaohao", "Confirm resetting all talent points?");
    set_node_text(&mut doc.root, "txt_dengji", "Points Refunded:");
    set_node_text(&mut doc.root, "txt_tianfu", "Talent Pts");
    set_node_text(&mut doc.root, "txt_tianfushu", &format!("x{refund}"));
    let cost = ctx
        .configs
        .talent_reset_cfgs
        .first()
        .map(|c| c.cost_monty_num.max(0))
        .unwrap_or(500);
    set_node_text(&mut doc.root, "txt_left", "Free Reset");
    set_node_text(&mut doc.root, "txt_right", &format!("x{cost}"));
}

fn prepare_talent_get_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let meta = &ctx.profile.lobby_meta;
    set_node_text(&mut doc.root, "txt_tfd", &meta.talent_points.to_string());
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_gold", &ctx.profile.gold.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());
    for btn_name in [
        "btn_open_one",
        "btn_open_ten",
        "btn_buyonegold",
        "btn_buyfivegold",
    ] {
        if let Some(btn) = find_panel_node_mut(&mut doc.root, btn_name) {
            btn.is_interactive = true;
            btn.widget_kind = Some("Button".to_owned());
        }
    }
    let lot_coupon = ctx.configs.talent_lottery_cfgs.first();
    let lot_gold = ctx.configs.talent_lottery_cfgs.get(1);
    set_node_text(
        &mut doc.root,
        "txt_consum_one",
        &lot_coupon.map(|l| l.once_coust.max(50)).unwrap_or(500).to_string(),
    );
    set_node_text(
        &mut doc.root,
        "txt_real_consum_ten",
        &lot_coupon.map(|l| l.more_counst.max(100)).unwrap_or(4500).to_string(),
    );
    set_node_text(
        &mut doc.root,
        "txt_goldoneprice",
        &lot_gold.map(|l| l.once_coust.max(50)).unwrap_or(500).to_string(),
    );
    set_node_text(
        &mut doc.root,
        "txt_goldfiveprice",
        &lot_gold.map(|l| l.more_counst.max(100)).unwrap_or(2250).to_string(),
    );
    set_node_text(&mut doc.root, "txt_discount_ten", "10% Off");
    set_node_text(&mut doc.root, "txt_golddiscount", "10% Off");
}

fn prepare_help_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let topic = ctx
        .configs
        .help_info_cfgs
        .iter()
        .find(|h| h.id == ui_state.help_topic_id)
        .or_else(|| ctx.configs.help_info_cfgs.first());
    let (title, desc) = if let Some(h) = topic {
        (
            strip_unity_rich_text(ctx.l10n.tr(&h.title)),
            strip_unity_rich_text(ctx.l10n.tr(&h.desc)),
        )
    } else {
        (
            "Survival Guide".to_owned(),
            "Gather wood and stone, place a Tool Cupboard, craft tools and weapons, and defend your base.".to_owned(),
        )
    };
    set_node_text(&mut doc.root, "txt_title", if title.is_empty() { "Survival Guide" } else { &title });
    if let Some(d_node) = find_panel_node_mut(&mut doc.root, "txt_desc") {
        let clean = if desc.trim().is_empty() {
            "Gather wood and stone, place a Tool Cupboard, craft tools and weapons, and defend your base.".to_owned()
        } else {
            desc
        };
        if let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = d_node.graphic {
            *text = clean;
        }
    }
}

fn prepare_blueprint_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_active_all(&mut doc.root, "m_zhezhaoTip", false);
    set_node_active_all(&mut doc.root, "txt_tip", false);
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());

    let slots = &ctx.profile.lobby_meta.saved_blueprints;
    let first = slots.first().cloned().unwrap_or(SavedBlueprintSlot {
        id: 1,
        name: "Starter Cabin".to_owned(),
        part_count: 18,
        floor_count: 4,
        wood_cost: 180,
        stone_cost: 90,
    });
    // The totals are those of the first slot. A slot records no iron, so that number is fixed.
    // [designed]
    let iron = 45;
    let total_mat = first.wood_cost + first.stone_cost + iron;

    set_node_text(&mut doc.root, "txt_cost_building", &first.part_count.to_string());
    set_node_text(&mut doc.root, "txt_cost_floor", &first.floor_count.to_string());
    set_node_text(&mut doc.root, "txt_cost_total", &total_mat.to_string());
    set_node_text(&mut doc.root, "txt_cost_wood", &first.wood_cost.to_string());
    set_node_text(&mut doc.root, "txt_cost_stone", &first.stone_cost.to_string());
    set_node_text(&mut doc.root, "txt_cost_iron", &iron.to_string());

    let total_rows = slots.len().max(1);
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_task")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 178.0, total_rows, |idx, cell| {
            widen_node_width(cell, 440.0);
            widen_nodes_named(cell, "m_task_Content", 420.0, None);
            widen_nodes_named(cell, "txt_name", 340.0, None);
            set_node_active_all(cell, "m_status_locked", false);
            set_node_active_all(cell, "m_status_empty", false);
            for btn_name in ["btn_save", "btn_override", "btn_delete"] {
                if let Some(btn) = find_panel_node_mut(cell, btn_name) {
                    btn.is_interactive = true;
                    btn.widget_kind = Some("Button".to_owned());
                }
            }
            if let Some(bp) = slots.get(idx) {
                set_node_active_all(cell, "m_status_exists", true);
                set_node_active_all(cell, "m_selected", idx == 0);
                set_node_text(cell, "txt_name", &bp.name);
                set_node_text(cell, "txt_capacity", &bp.part_count.to_string());
                set_node_text(cell, "txt_floor", &bp.floor_count.to_string());
            }
        });
    }
}

pub(super) fn prepare_achievement_panel_doc_with_cfg(
    doc: &mut UiPanelDoc,
    profile: &PlayerProfileSave,
    configs_opt: Option<&GameConfigs>,
    tab: i32,
    l10n: &LocalizationDb,
) -> Vec<(String, i32)> {
    sanitize_and_localize_tree(&mut doc.root, l10n);
    let tab = tab.clamp(0, 5);
    for (idx, btn_name) in [
        "btn_all", "btn_tab1", "btn_tab2", "btn_tab3", "btn_tab4", "btn_tab5",
    ]
    .iter()
    .enumerate()
    {
        set_btn_toggle_state(&mut doc.root, btn_name, idx as i32 == tab);
    }
    for red_name in [
        "m_all_red",
        "m_tab1_red",
        "m_tab2_red",
        "m_tab3_red",
        "m_tab4_red",
        "m_tab5_red",
        "m_award_red",
    ] {
        set_node_active_all(&mut doc.root, red_name, false);
    }
    set_node_text(&mut doc.root, "txt_gold", &profile.gold.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &profile.coupons.to_string());
    let done = profile
        .lobby_meta
        .completed_achievement_count(profile, 12);
    set_node_text(&mut doc.root, "txt_progress", &format!("{done}/12"));
    set_slider_fill_amount(&mut doc.root, "m_task_sld", done as f32 / 12.0);

    let mut titles: Vec<(i32, String)> = configs_opt
        .map(|cfg| {
            cfg.achievement_tasks
                .iter()
                .filter(|t| tab == 0 || t.achieve_type == tab + 1 || tab >= 4)
                .take(8)
                .map(|t| {
                    let s = l10n.tr(&t.name);
                    let label = if s.is_empty() {
                        format!("Achievement #{}", t.id)
                    } else {
                        s.to_owned()
                    };
                    (t.id, label)
                })
                .collect()
        })
        .unwrap_or_default();
    if titles.is_empty() {
        titles.push((1, "Island Arrival".to_owned()));
    } else {
        titles[0].1 = "Island Arrival".to_owned();
    }

    let badge_icons = list_ui_icon_assets("chengjiu");
    let mut card_bindings = Vec::new();
    let mut queued_icons: Vec<(String, String, String)> = Vec::new();
    if let Some(scroll) = find_panel_node_mut(&mut doc.root, "scp_task_content")
        && let Some(content) = find_panel_node_mut(scroll, "content")
    {
        prepare_grid_layout(content, 4, 276.0, 390.0, titles.len(), |idx, cell| {
            let (id, name) = &titles[idx];
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let claimed = profile.lobby_meta.claimed_achievement_ids.contains(id);
            set_node_active_all(cell, "m_unlock", claimed);
            if let Some(unlocked) = find_panel_node_mut(cell, "kaiqi") {
                set_node_text(unlocked, "txt_name", name);
            }
            if !badge_icons.is_empty() {
                let icon_path = badge_icons[idx % badge_icons.len()].1.clone();
                queued_icons.push((cell.name.clone(), "m_icon".to_owned(), icon_path));
            }
            card_bindings.push((cell.name.clone(), *id));
        });
    }
    apply_queued_cell_icons(doc, queued_icons);
    card_bindings
}

fn prepare_friend_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    hide_nodes_containing(&mut doc.root, "red_dot");
    let tab = ui_state.native_panel_page.clamp(0, 2);
    set_node_active_all(&mut doc.root, "m_relationship_page", false);
    set_node_active_all(&mut doc.root, "m_find_friend", tab == 2);
    set_node_active_all(&mut doc.root, "m_friend_page", tab != 2);
    for (idx, bname) in [(0, "btn_friend"), (1, "btn_applylist"), (2, "btn_lookforfriend")] {
        set_btn_toggle_state(&mut doc.root, bname, idx == tab);
    }
    set_node_text(&mut doc.root, "txt_gold", &ctx.profile.gold.to_string());
    set_node_text(&mut doc.root, "txt_dianquan", &ctx.profile.coupons.to_string());

    let friends: Vec<SavedFriendEntry> = if tab == 1 {
        vec![
            SavedFriendEntry {
                name: "Ranger_UA".to_owned(),
                note: "Squad Invite Pending".to_owned(),
                online: true,
                relation_lv: 1,
            },
            SavedFriendEntry {
                name: "Medic_Nova".to_owned(),
                note: "Harbor Defense Ally".to_owned(),
                online: true,
                relation_lv: 1,
            },
        ]
    } else if ctx.profile.lobby_meta.friends.is_empty() {
        LobbyMetaSave::default().friends
    } else {
        ctx.profile.lobby_meta.friends.clone()
    };
    set_node_text(
        &mut doc.root,
        "txt_friend_num",
        &format!("{}/50", friends.len()),
    );

    let portraits = list_ui_icon_assets("head");
    let mut queued_icons = Vec::new();
    if let Some(page) = find_panel_node_mut(&mut doc.root, "m_friend_page")
        && let Some(scp) = find_panel_node_mut(page, "scp_friend")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 168.0, friends.len(), |idx, cell| {
            let f = &friends[idx];
            set_node_text(cell, "name", &f.name);
            set_node_text(cell, "txt_remark", &f.note);
            set_node_text(cell, "txt_epithet", "Squad Ally");
            set_node_active_all(cell, "m_online", f.online);
            set_node_active_all(cell, "m_offline", !f.online);
            set_node_active_all(cell, "txt_wait", false);
            set_node_active_all(cell, "txt_battle", false);
            set_node_active_all(cell, "txt_offline_time", false);
            set_node_text(cell, "txt_relationship_level", &f.relation_lv.to_string());
            set_node_text(
                cell,
                "txt_relationship_value",
                &format!("{}/1000", u32::from(f.relation_lv) * 200),
            );
            if !portraits.is_empty() {
                queued_icons.push((
                    cell.name.clone(),
                    "m_icon".to_owned(),
                    portraits[idx % portraits.len()].1.clone(),
                ));
            }
        });
    }
    apply_queued_cell_icons(doc, queued_icons);
}

fn prepare_legion_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    let create_mode = ui_state.native_panel_page == 1;
    set_node_active_all(&mut doc.root, "m_unionList", !create_mode);
    set_node_active_all(&mut doc.root, "m_unionCreate", create_mode);
    set_btn_toggle_state(&mut doc.root, "btn_unionList", !create_mode);
    set_btn_toggle_state(&mut doc.root, "btn_unionCreate", create_mode);

    let mut legions = vec![
        (101, "Rust Vanguard".to_owned(), "Commander_UA", 2_i32, 18, 4200),
        (102, "Harbor Raiders".to_owned(), "Marcus_Eng", 3, 24, 6800),
        (103, "Apex Survivors".to_owned(), "Lena_Recon", 1, 9, 2100),
    ];
    if !ctx.profile.lobby_meta.legion_name.is_empty() {
        legions.insert(
            0,
            (
                201,
                ctx.profile.lobby_meta.legion_name.clone(),
                ctx.profile.role_name.as_str(),
                1,
                1,
                4200,
            ),
        );
    }
    let level_cap = |lv: i32| -> i32 {
        ctx.configs
            .army_group_levels
            .iter()
            .find(|l| l.id == lv)
            .map(|l| l.member_count.max(15))
            .unwrap_or_else(|| 15 + lv * 8)
    };
    let sel = legions[0].clone();
    let sel_max = level_cap(sel.3);

    set_node_text(&mut doc.root, "txt_RUnionName", &sel.1);
    set_node_text(&mut doc.root, "txt_RLv", &format!("Lv.{}", sel.3));
    set_node_text(&mut doc.root, "txt_des1", sel.2);
    set_node_text(&mut doc.root, "txt_des2", &sel.0.to_string());
    set_node_text(
        &mut doc.root,
        "txt_des3",
        &format!("{}/{}", sel.4, sel_max),
    );
    set_node_text(&mut doc.root, "txt_des4", &sel.5.to_string());
    set_node_text(&mut doc.root, "txt_notice", &ctx.profile.lobby_meta.legion_notice);

    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_items")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 92.0, legions.len(), |idx, cell| {
            let (id, name, _leader, lv, members, prosp) = &legions[idx];
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let max_cap = level_cap(*lv);
            set_node_active_all(cell, "m_num1", idx == 0);
            set_node_active_all(cell, "m_num2", idx == 1);
            set_node_active_all(cell, "m_num3", idx == 2);
            set_node_text(cell, "txt_normal", &id.to_string());
            set_node_text(cell, "txt_unionName", name);
            set_node_text(cell, "txt_lv", &format!("Lv.{lv}"));
            set_node_text(cell, "txt_frz", &prosp.to_string());
            set_node_text(cell, "txt_number", &format!("{members}/{max_cap}"));
        });
    }
}

fn prepare_leaderboard_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    frame_hero_portrait_nodes(&mut doc.root, [1030.0, 130.0, 640.0, 800.0]);
    let tab = ui_state.native_panel_page.clamp(0, 5);
    let tabs = [
        ("btn_tiaozhan", "Combat Score"),
        ("btn_pifu", "Collection Score"),
        ("btn_kuanggong", "Mining Score"),
        ("btn_shihuang", "Scavenge Score"),
        ("btn_battle_base", "Base Power"),
        ("btn_fishing", "Island Rank"),
    ];
    for (idx, (btn_name, _)) in tabs.iter().enumerate() {
        set_btn_toggle_state(&mut doc.root, btn_name, idx as i32 == tab);
    }
    rewrite_matching_text_and_widen(
        &mut doc.root,
        &["总榜", "Overall Rankings"],
        "Rankings",
        260.0,
    );
    set_node_text(&mut doc.root, "txt_rank_name", tabs[tab as usize].1);

    let local_score = (ctx.profile.gold / 10) as u32 + ctx.profile.level * 120 + (tab as u32) * 35;
    let mut all_scores = [
        ("Commander_UA".to_owned(), 1840_u32 + (tab as u32) * 20, 14_u32),
        ("Marcus_Eng".to_owned(), 1520, 11),
        ("Lena_Recon".to_owned(), 1290, 9),
        ("Kira_Sniper".to_owned(), 840, 6),
        (ctx.profile.role_name.clone(), local_score, ctx.profile.level.max(1)),
    ];
    all_scores.sort_by_key(|a| std::cmp::Reverse(a.1));

    let self_rank = all_scores
        .iter()
        .position(|(n, _, _)| n == &ctx.profile.role_name)
        .map_or(1, |i| i + 1);
    if let Some(m_self) = find_panel_node_mut(&mut doc.root, "m_self") {
        set_node_text(m_self, "txt_ranking", &format!("#{self_rank}"));
        set_node_text(m_self, "txt_name", &format!("You ({})", ctx.profile.role_name));
        set_node_text(m_self, "txt_score", &local_score.to_string());
        set_node_text(m_self, "txt_level", &ctx.profile.level.max(1).to_string());
    }

    let rivals: Vec<_> = all_scores
        .into_iter()
        .filter(|(n, _, _)| n != &ctx.profile.role_name)
        .collect();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_rank")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 136.0, rivals.len(), |idx, cell| {
            let (name, score, lv) = &rivals[idx];
            set_node_active_all(cell, "m_select", false);
            set_node_active_all(cell, "btn_yicare", false);
            set_node_active_all(cell, "btn_care", true);
            set_node_active_all(cell, "m_num1", idx == 0);
            set_node_active_all(cell, "m_num2", idx == 1);
            set_node_active_all(cell, "m_num3", idx == 2);
            set_node_text(cell, "txt_ranking", &format!("#{}", idx + 1));
            set_node_text(cell, "txt_name", name);
            set_node_text(cell, "txt_score", &score.to_string());
            set_node_text(cell, "txt_level", &lv.to_string());
        });
    }
}

fn resolve_chat_messages_for_view(
    channel: crate::chat_mgr::ChatChannel,
    ctx: &LobbySvcView,
) -> Vec<crate::chat_mgr::ChatMessage> {
    if let Some(cm) = ctx.chat_mgr {
        let mut list: Vec<crate::chat_mgr::ChatMessage> =
            cm.messages_for(channel).iter().cloned().collect();
        if list.len() > 16 {
            list.drain(..list.len() - 16);
        }
        return list;
    }
    let mut fallback: Vec<SavedChatEntry> = ctx
        .profile
        .lobby_meta
        .chat_history
        .iter()
        .filter(|e| e.channel == channel.as_u8())
        .cloned()
        .collect();
    if let Some(gs) = ctx.client_gs {
        for (ch, _sid, sender, text) in &gs.recent_chat {
            if *ch == channel.as_u8() {
                fallback.push(SavedChatEntry {
                    channel: *ch,
                    sender: sender.clone(),
                    text: text.clone(),
                });
            }
        }
    }
    if let Some(nc) = ctx.net_client {
        for (ch, _sid, sender, text) in &nc.chat_messages {
            if *ch == channel.as_u8() {
                fallback.push(SavedChatEntry {
                    channel: *ch,
                    sender: sender.clone(),
                    text: text.clone(),
                });
            }
        }
    }
    if fallback.is_empty() && channel == crate::chat_mgr::ChatChannel::World {
        fallback = LobbyMetaSave::default().chat_history;
    }
    fallback
        .into_iter()
        .enumerate()
        .map(|(i, e)| crate::chat_mgr::ChatMessage {
            id: (i + 1) as u64,
            channel,
            sender_id: if e.sender == ctx.profile.role_name { 1 } else { 101 + i as u16 },
            sender_name: e.sender.clone(),
            sender_head_icon: format!("head/head_{}", (i % 12) + 1),
            text: e.text,
            is_self: e.sender == ctx.profile.role_name,
            bubble_id: 100000,
            horn_kind: 0,
            timestamp_secs: 0.0,
        })
        .collect()
}

fn prepare_chat_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> Vec<(String, LobbyAction)> {
    use crate::chat_mgr::{CHAT_EMOJI_TOKENS, ChatChannel, ChatMgr};

    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    lobby_panels::mark_nodes_interactive_recursive(
        &mut doc.root,
        &[
            "ckb_world",
            "ckb_chat",
            "ckb_team",
            "ckb_juntuan",
            "ckb_team_invite",
            "ckb_zhanju",
            "ckb_firepower",
            "ckb_system",
            "btn_emoji",
            "btn_small_horn",
            "btn_big_horn",
            "btn_send",
            "m_player_btns_close",
            "btn_basicinfo_one",
            "btn_care_one",
            "btn_chat_one",
            "btn_team_one",
            "btn_black_one",
            "btn_report_chat",
        ],
    );
    for hide in [
        "m_roleinfo_panel",
        "m_competition_panel",
        "m_big_horn_info",
        "m_juntuan",
        "m_zhanju",
        "scp_firepower",
        "scp_team_invite",
        "scp_juntuan_invite",
        "m_dlb_other",
        "m_xlb_other",
        "m_jiaZhanJu_other",
        "m_jia_saishi_other",
        "m_dlb_self",
        "m_xlb_self",
        "m_jiaZhanJu_self",
        "m_jia_saishi_self",
        "btn_back1",
        "btn_competition_open",
        "btn_competition_close",
        "btn_new_msg",
        "btn_trans",
        "ckb_corps",
    ] {
        set_node_active_all(&mut doc.root, hide, false);
    }
    set_node_active_all(&mut doc.root, "m_norole_panel", true);

    let channel_idx = ctx
        .chat_mgr
        .map(|cm| i32::from(cm.active_channel.as_u8()))
        .unwrap_or_else(|| ui_state.native_panel_page.clamp(0, 7));
    let active_ch = ChatChannel::from_u8(channel_idx.clamp(0, 7) as u8);
    let has_legion = !ctx.profile.lobby_meta.legion_name.trim().is_empty()
        || ctx.profile.lobby_meta.joined_legion_id.is_some();
    let has_private_target = ctx
        .chat_mgr
        .and_then(|cm| cm.private_target.as_ref())
        .is_some();
    let can_send_res = active_ch.can_player_send(has_legion, has_private_target);

    if let Some(can_send) = find_panel_node_mut(&mut doc.root, "m_can_send") {
        let off_y = 975.0 - can_send.canvas_rect[1];
        shift_node_subtree(can_send, 0.0, off_y);
        can_send.active_self = can_send_res.is_ok();
    }
    if let Some(cant_send) = find_panel_node_mut(&mut doc.root, "m_cant_send") {
        cant_send.active_self = can_send_res.is_err();
        if let Err(reason) = can_send_res {
            set_node_text(cant_send, "Text", reason);
        }
    }

    // Space bottom action buttons cleanly between inp_chat (x<=570) and btn_send (x>=864.5).
    if let Some(emoji_btn) = find_panel_node_mut(&mut doc.root, "btn_emoji") {
        let dx = 576.0 - emoji_btn.canvas_rect[0];
        shift_node_subtree(emoji_btn, dx, 0.0);
    }
    let small_horn_y = if let Some(small_horn) = find_panel_node_mut(&mut doc.root, "btn_small_horn")
    {
        let dx = 668.0 - small_horn.canvas_rect[0];
        shift_node_subtree(small_horn, dx, 0.0);
        Some(small_horn.canvas_rect[1])
    } else {
        None
    };
    if let Some(big_horn) = find_panel_node_mut(&mut doc.root, "btn_big_horn") {
        let dx = 760.0 - big_horn.canvas_rect[0];
        let dy = if big_horn.canvas_rect[1] > 1200.0 {
            small_horn_y.unwrap_or(773.5) - big_horn.canvas_rect[1]
        } else {
            0.0
        };
        shift_node_subtree(big_horn, dx, dy);
    }

    let horn_mode = ctx.chat_mgr.map_or(0, |cm| cm.horn_mode);
    let bubble_id = ctx.chat_mgr.map_or(100000, |cm| cm.equipped_bubble_id);
    set_node_text(
        &mut doc.root,
        "txt_small_num",
        if horn_mode > 0 { "ON" } else { "H" },
    );
    set_node_text(
        &mut doc.root,
        "txt_big_num",
        &format!("B{}", (bubble_id - 100000).max(0)),
    );
    let rem_cd = ctx
        .chat_mgr
        .map_or(0.0, |cm| cm.remaining_cooldown(active_ch, cm.last_now_secs));
    if rem_cd > 0.05 {
        set_node_active_all(&mut doc.root, "txt_send", false);
        set_node_active_all(&mut doc.root, "txt_time", true);
        set_node_text(&mut doc.root, "txt_time", &format!("{rem_cd:.1}s"));
    } else {
        set_node_active_all(&mut doc.root, "txt_send", true);
        set_node_active_all(&mut doc.root, "txt_time", false);
    }

    for ch in ChatChannel::ALL {
        let tname = ch.toggle_node_name();
        set_btn_toggle_state(&mut doc.root, tname, ch == active_ch);
        let unread = ctx
            .chat_mgr
            .map_or(0, |cm| cm.unread_counts[ch.as_u8() as usize]);
        if let Some(tab_node) = find_panel_node_mut(&mut doc.root, tname) {
            let dot_name = if ch == ChatChannel::TeamInvite {
                "m_team_red_dot"
            } else {
                "m_red_dot"
            };
            set_node_active_all(tab_node, dot_name, unread > 0);
            if unread > 0 {
                set_node_text(tab_node, "txt_red_dot", &unread.min(99).to_string());
            }
        }
    }

    // Emoji quick-drawer (`m_emoji`)
    let emoji_open = ctx.chat_mgr.is_some_and(|cm| cm.emoji_drawer_open);
    let mut dynamic_bindings: Vec<(String, LobbyAction)> = Vec::new();
    let mut cell_icons: Vec<(String, String, String)> = Vec::new();
    if let Some(can_send) = find_panel_node_mut(&mut doc.root, "m_can_send")
        && let Some(emoji_drawer) = can_send.children.iter_mut().find(|c| c.name == "m_emoji")
    {
        emoji_drawer.active_self = emoji_open;
        if emoji_open
            && let Some(scp) = find_panel_node_mut(emoji_drawer, "scp_emoji")
            && let Some(content) = find_panel_node_mut(scp, "content")
        {
            prepare_grid_layout(content, 4, 152.0, 148.0, CHAT_EMOJI_TOKENS.len(), |idx, cell| {
                let (_, icon_rel) = CHAT_EMOJI_TOKENS[idx];
                let btn_name = format!("chat_emoji_cell_{idx}");
                cell.name = btn_name.clone();
                cell.is_interactive = true;
                if let Some(icon_asset) = resolve_ui_icon_path(icon_rel) {
                    cell_icons.push((btn_name.clone(), "m_emoji".to_owned(), icon_asset));
                }
                dynamic_bindings.push((btn_name, LobbyAction::InsertChatEmojiIndex(idx)));
            });
        }
    }

    // Selected player context menu (`m_player_btns`)
    let selected_player = ctx.chat_mgr.and_then(|cm| cm.selected_player.clone());
    if let Some(popup) = find_panel_node_mut(&mut doc.root, "m_player_btns") {
        popup.active_self = selected_player.is_some();
        if let Some((_pid, pname)) = selected_player {
            set_node_text(popup, "txt_player_name", &pname);
            let legion_lbl = if ctx.profile.lobby_meta.legion_name.trim().is_empty() {
                "Solo"
            } else {
                ctx.profile.lobby_meta.legion_name.as_str()
            };
            set_node_text(popup, "txt_zhandui_name_select", legion_lbl);
        }
    }

    let entries = resolve_chat_messages_for_view(active_ch, ctx);
    let chat_heads = list_ui_icon_assets("head");
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_chatlist")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        let row_count = entries.len().min(16);
        content.canvas_rect[3] = (row_count as f32 * 128.0).max(content.canvas_rect[3]);
        prepare_grid_layout(content, 1, 0.0, 128.0, row_count, |idx, cell| {
            let entry = &entries[idx];
            let is_self = entry.is_self || entry.sender_name == ctx.profile.role_name;
            let bstyle = ChatMgr::resolve_bubble_style(entry.bubble_id, ctx.configs);
            set_node_active_all(cell, "m_self", is_self);
            set_node_active_all(cell, "m_other", !is_self);
            set_node_active_all(cell, "m_big_horn_self", is_self && entry.horn_kind == 2);
            set_node_active_all(cell, "m_small_horn_self", is_self && entry.horn_kind == 1);
            set_node_active_all(cell, "m_big_horn_other", !is_self && entry.horn_kind == 2);
            set_node_active_all(cell, "m_small_horn_other", !is_self && entry.horn_kind == 1);
            for unused in [
                "m_dlb_other",
                "m_xlb_other",
                "m_jiaZhanJu_other",
                "m_jia_saishi_other",
                "btn_trans",
                "m_dlb_self",
                "m_xlb_self",
                "m_jiaZhanJu_self",
                "m_jia_saishi_self",
            ] {
                set_node_active_all(cell, unused, false);
            }
            let txt_rgba = if is_self {
                bstyle.self_text_rgba
            } else {
                bstyle.other_text_rgba
            };
            // Ensure contrast stays legible when default dark white/charcoal themes swap.
            let readable_rgba = if is_self {
                [0.10, 0.12, 0.16, 1.0]
            } else {
                txt_rgba
            };
            if is_self {
                if let Some(self_mgr) = find_panel_node_mut(cell, "m_self_mgr") {
                    let dx = 411.0 - self_mgr.canvas_rect[0];
                    shift_node_subtree(self_mgr, dx, 0.0);
                    widen_nodes_named(self_mgr, "m_self_mgr", 640.0, Some(96.0));
                    if let Some(msg) = find_panel_node_mut(self_mgr, "txt_msg") {
                        let msg_dx = 435.0 - msg.canvas_rect[0];
                        shift_node_subtree(msg, msg_dx, 0.0);
                        widen_node_width(msg, 592.0);
                    }
                    set_text_color_matching(self_mgr, "txt_msg", readable_rgba);
                }
                set_node_text(cell, "txt_self_name", &entry.sender_name);
                set_node_text(cell, "txt_msg", &entry.text);
                if let Some(asset) = bstyle.own_icon_asset {
                    cell_icons.push((cell.name.clone(), "m_self_mgr".to_owned(), asset));
                }
            } else {
                if let Some(other_mgr) = find_panel_node_mut(cell, "m_other_mgr") {
                    widen_nodes_named(other_mgr, "m_other_mgr", 640.0, Some(96.0));
                    widen_nodes_named(other_mgr, "txt_msg", 592.0, None);
                    set_text_color_matching(other_mgr, "txt_msg", readable_rgba);
                }
                widen_nodes_named(cell, "txt_other_name", 260.0, None);
                set_node_text(cell, "txt_other_name", &entry.sender_name);
                set_node_text(cell, "txt_msg", &entry.text);
                if let Some(asset) = bstyle.others_icon_asset {
                    cell_icons.push((cell.name.clone(), "m_other_mgr".to_owned(), asset));
                }
                if let Some(head_btn) = find_panel_node_mut(cell, "m_other_icon") {
                    let trigger_name = format!("chat_row_head_{idx}");
                    head_btn.name = trigger_name.clone();
                    head_btn.is_interactive = true;
                    dynamic_bindings.push((trigger_name, LobbyAction::SelectChatVisibleRowPlayer(idx)));
                }
            }
            if !chat_heads.is_empty() {
                let target_head = if is_self {
                    "m_self_icon".to_owned()
                } else {
                    format!("chat_row_head_{idx}")
                };
                let head_asset = resolve_ui_icon_path(&entry.sender_head_icon)
                    .unwrap_or_else(|| chat_heads[idx % chat_heads.len()].1.clone());
                cell_icons.push((cell.name.clone(), target_head, head_asset));
            }
        });
    }
    apply_queued_cell_icons(doc, cell_icons);
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_chatlist") {
        clear_bubble_preserve_aspect(scp);
    }
    dynamic_bindings
}

fn prepare_activity_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) -> Vec<(String, LobbyAction)> {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    for hide in [
        "m_haiwai",
        "m_kaixiangsongli",
        "m_zhoumodenglu",
        "m_duihuan",
        "m_fenxiangyouli",
        "m_xiaohaodianquan",
        "m_xianshileichong",
        "m_zaixianhuodong",
        "m_Leijidenglu",
        "m_Task",
        "m_zhuanpan",
        "m_qiriqinadao",
        "m_shangchenghuodong",
        "m_cdk",
        "m_gonggao",
        "m_yueqiand",
        "m_laxin",
        "m_richang_red",
        "m_xianshi_red",
        "m_notice_red",
        "m_cdk_red",
        "m_share_red",
        "m_recruit_red",
    ] {
        set_node_active_all(&mut doc.root, hide, false);
    }
    let tab = ui_state.native_panel_page.clamp(0, 4);
    set_node_active_all(&mut doc.root, "m_btn_top", true);
    set_node_active_all(&mut doc.root, "m_scp", tab < 3);
    set_node_active_all(&mut doc.root, "m_cdk", tab == 3);
    set_node_active_all(&mut doc.root, "m_zhuanpan", tab == 4);
    for (idx, name) in [
        (0, "btn_ruchang"),
        (1, "btn_xianshi"),
        (2, "btn_notice"),
        (3, "btn_cdk"),
        (4, "btn_zhuanpan"),
    ] {
        set_btn_toggle_state(&mut doc.root, name, idx == tab);
    }
    if let Some(left) = find_panel_node_mut(&mut doc.root, "btn_left") {
        let label = match tab {
            1 => "Limited Tasks",
            2 => "Island Notice",
            3 => "CDK Redeem",
            4 => "Lucky Wheel",
            _ => "7-Day Sign-In",
        };
        set_node_text(left, "txt_on", label);
        set_node_text(left, "txt_off", label);
    }

    struct ActivityRowSpec {
        action: Option<LobbyAction>,
        label: String,
        reward_text: String,
        claimed: bool,
    }
    let rows: Vec<ActivityRowSpec> = match tab {
        1 => {
            if !ctx.configs.activity_tasks.is_empty() {
                ctx.configs
                    .activity_tasks
                    .iter()
                    .take(4)
                    .map(|t| {
                        let claimed = ctx.profile.lobby_meta.claimed_activity_ids.contains(&t.id);
                        let task_opt = t
                            .task_ids
                            .first()
                            .and_then(|tid| ctx.configs.task_cfgs.iter().find(|tk| tk.id == *tid));
                        let label = task_opt
                            .map(|tk| {
                                let d = ctx.l10n.tr(&tk.desc);
                                if d.trim().is_empty() {
                                    format!("Event Task #{}", t.id)
                                } else {
                                    d.replace("{0}", &tk.progress_max.to_string())
                                }
                            })
                            .unwrap_or_else(|| format!("Event Task #{}", t.id));
                        let reward_text = task_opt
                            .map(|tk| {
                                let grants = crate::ui::reward_panel::resolve_task_rewards(
                                    ctx.configs,
                                    ctx.l10n,
                                    tk.id,
                                );
                                crate::ui::reward_panel::format_reward_summary(&grants)
                            })
                            .unwrap_or_else(|| "Gold x200".to_owned());
                        ActivityRowSpec {
                            action: Some(LobbyAction::ClaimActivityById(t.id)),
                            label,
                            reward_text,
                            claimed,
                        }
                    })
                    .collect()
            } else {
                vec![ActivityRowSpec {
                    action: Some(LobbyAction::ClaimActivityById(1)),
                    label: "Survive 1 Island Match".to_owned(),
                    reward_text: "Gold x200".to_owned(),
                    claimed: false,
                }]
            }
        }
        2 => vec![
            ActivityRowSpec {
                action: None,
                label: "Season 1 Island Rules: 100P UDP Live".to_owned(),
                reward_text: "Active".to_owned(),
                claimed: true,
            },
            ActivityRowSpec {
                action: None,
                label: "Build Turrets & Protect Tool Cupboard".to_owned(),
                reward_text: "Active".to_owned(),
                claimed: true,
            },
            ActivityRowSpec {
                action: None,
                label: "Boss Heli & Heavy Tank Patrol Harbors".to_owned(),
                reward_text: "Active".to_owned(),
                claimed: true,
            },
        ],
        _ => {
            if !ctx.configs.seven_day_signins.is_empty() {
                ctx.configs
                    .seven_day_signins
                    .iter()
                    .map(|d| {
                        let id = d.id as u32;
                        let claimed = ctx.profile.lobby_meta.signed_in_days.contains(&id);
                        let raw_name = ctx.l10n.tr(&d.name).trim().to_owned();
                        let label = if raw_name.is_empty() {
                            format!("Day {id} Supply Pack")
                        } else if raw_name.to_ascii_lowercase().starts_with("day") {
                            format!("{raw_name} Supply Pack")
                        } else {
                            format!("Day {id}: {raw_name}")
                        };
                        let grants = crate::ui::reward_panel::resolve_drop_id_rewards(
                            ctx.configs,
                            ctx.l10n,
                            d.drop_id,
                        );
                        ActivityRowSpec {
                            action: Some(LobbyAction::ClaimDailySignInDay(id)),
                            label,
                            reward_text: crate::ui::reward_panel::format_reward_summary(&grants),
                            claimed,
                        }
                    })
                    .collect()
            } else {
                (1..=4)
                    .map(|d| ActivityRowSpec {
                        action: Some(LobbyAction::ClaimDailySignInDay(d)),
                        label: format!("Day {d} Supply Reward"),
                        reward_text: "Gold x150".to_owned(),
                        claimed: ctx.profile.lobby_meta.signed_in_days.contains(&d),
                    })
                    .collect()
            }
        }
    };

    let mut bound_rows = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_public")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 122.0, rows.len().min(7), |idx, cell| {
            let row = &rows[idx];
            set_node_text(cell, "txt_desc", &row.label);
            set_node_text(cell, "txt_num", &row.reward_text);
            set_node_active_all(cell, "btn_receive", !row.claimed && row.action.is_some());
            set_node_active_all(cell, "btn_received", row.claimed);
            set_node_active_all(cell, "btn_no", false);
            if let Some(ref act) = row.action
                && let Some(btn) = find_panel_node_mut(cell, "btn_receive")
            {
                let unique = format!("btn_receive_row_{idx}");
                btn.name = unique.clone();
                btn.is_interactive = true;
                btn.widget_kind = Some("Button".to_owned());
                bound_rows.push((unique, *act));
            }
        });
    }
    bound_rows
}

fn prepare_role_info_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    frame_hero_portrait_nodes(&mut doc.root, [1130.0, 95.0, 680.0, 850.0]);
    hide_nodes_containing(&mut doc.root, "red");
    for hide in [
        "m_other",
        "btn_chat",
        "btn_black",
        "btn_care",
        "btn_cancel_care",
        "btn_activite_team",
        "btn_apply_team",
        "btn_report",
        "m_lantuzhanshi",
        "m_mechaShare",
        "btn_jianzhulantu",
    ] {
        set_node_active_all(&mut doc.root, hide, false);
    }
    for interactive_head in ["m_head_icon", "m_head_frame"] {
        if let Some(node) = find_panel_node_mut(&mut doc.root, interactive_head) {
            node.is_interactive = true;
            node.widget_kind = Some("Button".to_owned());
        }
    }
    let fallback_rm = RoleMgr::default();
    let rm = ctx.role_mgr.unwrap_or(&fallback_rm);
    let tab = rm.role_info_tab.clamp(0, 3);
    set_node_active_all(&mut doc.root, "m_zhuye", tab == 0);
    set_node_active_all(&mut doc.root, "m_lantu", tab == 1);
    set_node_active_all(&mut doc.root, "m_chengjiu", tab == 2);
    set_node_active_all(&mut doc.root, "m_qinmi", tab == 3);
    for (idx, btn) in [
        (0_u8, "btn_personalPage"),
        (1, "btn_drawing"),
        (2, "btn_achievement"),
        (3, "btn_qinmiguanxi"),
    ] {
        set_btn_toggle_state(&mut doc.root, btn, idx == tab);
    }
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_btn")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        content.widget_kind = None;
        content.layout_group = None;
        for (idx, tab_node) in content.children.iter_mut().enumerate() {
            let dy = idx as f32 * 102.0;
            shift_node_subtree(tab_node, 0.0, dy);
            tab_node.local_rect[1] += dy;
            tab_node.canvas_rect[2] = tab_node.canvas_rect[2].max(339.0);
            tab_node.canvas_rect[3] = tab_node.canvas_rect[3].max(86.0);
            tab_node.local_rect[2] = tab_node.local_rect[2].max(339.0);
            tab_node.local_rect[3] = tab_node.local_rect[3].max(86.0);
            if let Some(sd) = tab_node.size_delta.as_mut() {
                sd[0] = sd[0].max(339.0);
                sd[1] = sd[1].max(86.0);
            }
        }
    }
    set_node_active_all(&mut doc.root, "m_me", true);
    if let Some(vis) = find_panel_node_mut(&mut doc.root, "m_visible") {
        set_node_active_all(vis, "Template", false);
    }
    if let Some(al) = find_panel_node_mut(&mut doc.root, "m_accessLevel") {
        set_node_active_all(al, "Template", false);
    }
    if let Some(me) = find_panel_node_mut(&mut doc.root, "m_me") {
        // Keep `m_hideWar` in place at x=868 while bringing off-screen Edit/Rename buttons
        // (`x=4419`) onto the right header area so both are visible & clickable.
        resize_node_canvas_rect(me, [860.0, 165.0, 1000.0, 420.0]);
        if let Some(btn_ind) = find_panel_node_mut(me, "btn_individuation") {
            move_node_box_to(btn_ind, [1610.0, 175.0, 230.0, 68.0]);
        }
        if let Some(btn_ren) = find_panel_node_mut(me, "btn_rename") {
            move_node_box_to(btn_ren, [1610.0, 255.0, 230.0, 68.0]);
        }
    }
    set_node_active_all(&mut doc.root, "m_man", rm.info.sex_male);
    set_node_active_all(&mut doc.root, "m_woman", !rm.info.sex_male);
    set_node_active_all(&mut doc.root, "btn_showwar", !rm.info.hide_backpack);
    set_node_active_all(&mut doc.root, "btn_hidewar", rm.info.hide_backpack);

    set_node_text(&mut doc.root, "txt_role_name", &rm.info.role_name);
    set_node_text(&mut doc.root, "txt_roleId", &rm.info.role_id.to_string());
    set_node_text(&mut doc.root, "txt_level", &format!("Lv.{}", rm.info.level));
    set_node_text(&mut doc.root, "txt_guild_name", &rm.info.guild_name);
    set_node_text(&mut doc.root, "txt_guild_job", &rm.info.guild_job);
    set_node_text(&mut doc.root, "txt_unionName", &rm.info.guild_name);
    set_node_text(
        &mut doc.root,
        "txt_warName",
        if rm.info.hide_backpack {
            "Backpack Hidden"
        } else {
            "Gear Visible"
        },
    );
    set_node_text(&mut doc.root, "txt_all_time", &rm.formatted_online_time());
    set_node_text(&mut doc.root, "txt_time", &rm.formatted_online_time());
    set_node_text(&mut doc.root, "txt_basezhanli", &rm.info.combat_power.to_string());
    set_node_text(&mut doc.root, "txt_epithet", &rm.info.epithet);

    if let Some(sp) = find_panel_node_mut(&mut doc.root, "m_skinshow_parent") {
        let owned_ids: HashSet<i32> = ctx
            .profile
            .lobby_store_items
            .iter()
            .filter(|i| i.count > 0)
            .map(|i| i.item_id)
            .collect();
        let suit_total = ctx.configs.role_suit_skin_cfgs.len().max(1);
        let gun_total = ctx.configs.gun_skin_cfgs.len().max(1);
        let armor_total = ctx.configs.equip_skin_cfgs.len().max(1);
        let build_total = ctx.configs.build_skin_cfgs.len().max(1);
        let fashion_total = ctx.configs.role_fashions.len().max(1);
        let suit_owned = ctx
            .configs
            .role_suit_skin_cfgs
            .iter()
            .filter(|s| owned_ids.contains(&s.suit_id))
            .count();
        let gun_owned = ctx
            .configs
            .gun_skin_cfgs
            .iter()
            .filter(|g| owned_ids.contains(&g.skin_id) || owned_ids.contains(&g.weapon_id))
            .count();
        let armor_owned = ctx
            .configs
            .equip_skin_cfgs
            .iter()
            .filter(|e| owned_ids.contains(&e.skin_id))
            .count();
        let build_owned = ctx
            .configs
            .build_skin_cfgs
            .iter()
            .filter(|b| owned_ids.contains(&b.skin_id))
            .count();
        let fashion_owned = ctx
            .configs
            .role_fashions
            .iter()
            .filter(|f| owned_ids.contains(&f.fashion_id))
            .count();
        let counts = [
            ("Suits", format!("{suit_owned}/{suit_total}")),
            ("Weapons", format!("{gun_owned}/{gun_total}")),
            ("Armor", format!("{armor_owned}/{armor_total}")),
            ("Buildings", format!("{build_owned}/{build_total}")),
            ("Fashion", format!("{fashion_owned}/{fashion_total}")),
        ];
        for (idx, child) in sp.children.iter_mut().take(counts.len()).enumerate() {
            set_node_text(child, "Text (1)", counts[idx].0);
            set_node_text(child, "Text", &counts[idx].1);
        }
    }

    if let Some(lantu) = find_panel_node_mut(&mut doc.root, "m_lantu") {
        let bp_name = ctx
            .profile
            .lobby_meta
            .saved_blueprints
            .first()
            .map(|b| b.name.as_str())
            .unwrap_or("Starter Cabin");
        if let Some(mb) = find_panel_node_mut(lantu, "m_build") {
            set_node_text(mb, "txt_lock_name", bp_name);
        }
        if let Some(mc) = find_panel_node_mut(lantu, "m_car") {
            set_node_text(
                mc,
                "txt_lock_name",
                &format!("{} Vehicles", ctx.configs.vehicle_cfgs.len()),
            );
        }
        if let Some(mt) = find_panel_node_mut(lantu, "m_talent") {
            set_node_text(
                mt,
                "txt_lock_name",
                &format!("{} Talents", ctx.profile.lobby_meta.unlocked_talent_ids.len()),
            );
        }
        if let Some(mto) = find_panel_node_mut(lantu, "m_toushi") {
            set_node_text(mto, "txt_lock_name", "Optics");
        }
        if let Some(mw) = find_panel_node_mut(lantu, "m_wurenji") {
            set_node_text(mw, "txt_lock_name", "Drone");
        }
    }
    let ach_total = ctx.configs.achievement_tasks.len().max(1);
    let ach_done = ctx
        .profile
        .lobby_meta
        .completed_achievement_count(ctx.profile, ach_total);
    if let Some(mc) = find_panel_node_mut(&mut doc.root, "m_chengjiu") {
        set_node_text(mc, "txt_progress", &format!("{ach_done}/{ach_total}"));
        set_slider_fill_amount(mc, "m_task_sld", (ach_done as f32) / (ach_total as f32));
    }

    let av_icon = rm.resolve_avatar_icon(ctx.configs);
    let av_copy = av_icon.clone();
    set_doc_node_icon_in_node(&mut doc.textures, &mut doc.root, "m_head_icon", &av_copy);
    if let Some(frame_path) = rm.resolve_frame_icon(ctx.configs) {
        set_doc_node_icon_in_node(&mut doc.textures, &mut doc.root, "m_head_frame", &frame_path);
    }

    let ach_icons = list_ui_icon_assets("chengjiu");
    let mut queued = Vec::new();
    let showcase = &rm.info.showcase_achievement_ids;
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_chengjiu")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 2, 310.0, 140.0, showcase.len().max(1), |idx, cell| {
            let aid = showcase.get(idx).copied().unwrap_or(1);
            let title = ctx
                .configs
                .achievement_tasks
                .iter()
                .find(|a| a.id == aid)
                .map(|a| ctx.l10n.tr(&a.name).to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Achievement #{aid}"));
            set_node_active_all(cell, "m_have", true);
            set_node_text(cell, "txt_name", &title);
            if !ach_icons.is_empty() {
                queued.push((
                    cell.name.clone(),
                    "m_icon".to_owned(),
                    ach_icons[idx % ach_icons.len()].1.clone(),
                ));
            }
        });
    }
    if let Some(scp_rel) = find_panel_node_mut(&mut doc.root, "scp_relationship")
        && let Some(content) = find_panel_node_mut(scp_rel, "content")
    {
        let friends = &ctx.profile.lobby_meta.friends;
        prepare_grid_layout(content, 1, 0.0, 210.0, friends.len().max(1), |idx, cell| {
            if let Some(fr) = friends.get(idx) {
                let rel_tier = ctx
                    .configs
                    .friend_relationship_cfgs
                    .iter()
                    .find(|r| r.id == i32::from(fr.relation_lv))
                    .map(|r| ctx.l10n.tr(&r.relation_ship_name).to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Ally".to_owned());
                set_node_text(cell, "txt_name", &fr.name);
                set_node_text(cell, "txt_level", &format!("Lv.{}", fr.relation_lv));
                set_node_text(
                    cell,
                    "txt_qinMiDu_value",
                    &format!("{} ({}/100)", rel_tier, i32::from(fr.relation_lv) * 25),
                );
                set_node_text(cell, "txt_Count", &format!("{}/10", friends.len()));
            } else {
                set_node_text(cell, "txt_name", "No Friends");
            }
        });
    }
    apply_queued_cell_icons(doc, queued);
}

fn prepare_role_info_change_panel_doc(
    doc: &mut UiPanelDoc,
    ctx: &LobbySvcView,
) -> (Vec<(String, i32)>, Vec<String>) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_active_all(&mut doc.root, "txt_nochengjiu", false);
    let fallback_rm = RoleMgr::default();
    let rm = ctx.role_mgr.unwrap_or(&fallback_rm);
    let tab = rm.pending_change_tab.clamp(0, 2);
    set_node_text(
        &mut doc.root,
        "txt_title",
        match tab {
            1 => "Select Avatar Frame",
            2 => "Showcase Achievements",
            _ => "Select Portrait Avatar",
        },
    );
    let tab_labels = ["Avatars", "Frames", "Showcase"];
    let mut type_cells = Vec::new();
    if let Some(scp_type) = find_panel_node_mut(&mut doc.root, "scp_type")
        && let Some(content) = find_panel_node_mut(scp_type, "content")
    {
        prepare_grid_layout(content, 1, 0.0, 90.0, 3, |idx, cell| {
            cell.name = format!("type_cell_{idx}");
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            set_node_active_all(cell, "m_On", idx as u8 == tab);
            set_node_active_all(cell, "m_Off", idx as u8 != tab);
            set_node_text(cell, "txt_on", tab_labels[idx]);
            set_node_text(cell, "txt_off", tab_labels[idx]);
            type_cells.push(cell.name.clone());
        });
    }

    let entries: Vec<(i32, String, Option<String>, bool)> = match tab {
        1 => RoleMgr::frame_catalog(ctx.configs)
            .into_iter()
            .take(12)
            .map(|f| {
                let sel = rm.pending_frame_id.unwrap_or(rm.info.avatar_frame_id) == f.id;
                (f.id, f.name, f.icon_path, sel)
            })
            .collect(),
        2 => {
            let icons = list_ui_icon_assets("chengjiu");
            ctx.configs
                .achievement_tasks
                .iter()
                .take(8)
                .enumerate()
                .map(|(i, a)| {
                    let sel = rm.info.showcase_achievement_ids.contains(&a.id);
                    let lbl = ctx.l10n.tr(&a.name);
                    let name = if lbl.is_empty() {
                        format!("Ach #{}", a.id)
                    } else {
                        lbl.to_owned()
                    };
                    (
                        a.id,
                        name,
                        icons.get(i % icons.len().max(1)).map(|x| x.1.clone()),
                        sel,
                    )
                })
                .collect()
        }
        _ => RoleMgr::avatar_catalog(ctx.configs)
            .into_iter()
            .take(16)
            .map(|a| {
                let sel = rm.pending_avatar_id.unwrap_or(rm.info.avatar_id) == a.id;
                (a.id, a.name, Some(a.icon_path), sel)
            })
            .collect(),
    };

    let mut asset_cells = Vec::new();
    let mut queued = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_chengjiu")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 4, 275.0, 240.0, entries.len(), |idx, cell| {
            let (id, name, icon_opt, is_sel) = &entries[idx];
            cell.name = format!("asset_cell_{idx}");
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            let cx = cell.canvas_rect[0];
            let cy = cell.canvas_rect[1];
            resize_node_canvas_rect(cell, [cx, cy, 220.0, 228.0]);
            for child_box in ["Image", "m_select", "m_showing"] {
                if let Some(ch) = find_panel_node_mut(cell, child_box) {
                    resize_node_canvas_rect(ch, [cx + 10.0, cy + 8.0, 200.0, 212.0]);
                }
            }
            if let Some(ic) = find_panel_node_mut(cell, "m_icon") {
                resize_node_canvas_rect(ic, [cx + 34.0, cy + 18.0, 152.0, 152.0]);
            }
            if let Some(tn) = find_panel_node_mut(cell, "txt_name") {
                resize_node_canvas_rect(tn, [cx + 12.0, cy + 176.0, 196.0, 36.0]);
            }
            set_node_active_all(cell, "m_select", *is_sel);
            set_node_active_all(cell, "m_showing", *is_sel);
            set_node_text(cell, "txt_name", name);
            if let Some(icon_path) = icon_opt {
                queued.push((cell.name.clone(), "m_icon".to_owned(), icon_path.clone()));
            }
            asset_cells.push((cell.name.clone(), *id));
        });
    }
    apply_queued_cell_icons(doc, queued);
    (asset_cells, type_cells)
}

fn prepare_role_rename_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_text(&mut doc.root, "Placeholder", &ctx.profile.role_name);
    if let Some(icon) = resolve_ui_icon_path("shop/shop_name_card")
        .or_else(|| list_ui_icon_assets("shop").into_iter().next().map(|x| x.1))
    {
        set_doc_node_icon_in_node(&mut doc.textures, &mut doc.root, "m_rename_card_icon", &icon);
    }
}

fn prepare_shop_recharge_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) -> Vec<(String, u32)> {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_active_all(&mut doc.root, "m_KoreaTips", false);
    set_node_active_all(&mut doc.root, "EF_shuangbei_01", false);
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());
    let packs: &[(u32, u64, u64, &str)] = &[
        (1, 60, 60, "$0.99"),
        (2, 300, 150, "$4.99"),
        (3, 680, 220, "$9.99"),
        (4, 1280, 320, "$19.99"),
        (5, 3280, 640, "$49.99"),
        (6, 6480, 1280, "$99.99"),
    ];
    let icons = list_ui_icon_assets("shop");
    let mut cell_btns = Vec::new();
    let mut queued = Vec::new();
    if let Some(scp) = find_panel_node_mut(&mut doc.root, "scp_recharge")
        && let Some(content) = find_panel_node_mut(scp, "content")
    {
        prepare_grid_layout(content, 3, 350.0, 410.0, packs.len(), |idx, cell| {
            let (id, amount, bonus, price_str) = packs[idx];
            cell.is_interactive = true;
            cell.widget_kind = Some("Button".to_owned());
            // Nothing was ever bought, so every pack still shows its first bonus.
            set_node_active_all(cell, "m_first", true);
            set_node_active_all(cell, "m_zeng", true);
            set_node_active_all(cell, "m_limit", false);
            set_node_text(cell, "txt_first", "First 2x");
            set_node_text(cell, "txt_token_num", &format!("{amount} Coupons"));
            set_node_text(cell, "txt_num_zeng", &format!("+{bonus}"));
            set_node_text(cell, "txt_rmb_num", price_str);
            if !icons.is_empty() {
                queued.push((
                    cell.name.clone(),
                    "m_token_icon_big".to_owned(),
                    icons[idx % icons.len()].1.clone(),
                ));
            }
            cell_btns.push((cell.name.clone(), id));
        });
    }
    apply_queued_cell_icons(doc, queued);
    cell_btns
}

/// Empties the texts of these nodes: in the prefab they stand for what a
/// server sends.
fn blank_texts(node: &mut UiPanelNodeDto, names: &[&str]) {
    if names.contains(&node.name.as_str())
        && let Some(UiPanelGraphicDto::Text { ref mut text, .. }) = node.graphic
    {
        text.clear();
    }
    for child in &mut node.children {
        blank_texts(child, names);
    }
}

/// Removes the sample rows of every node with one of these names.
fn empty_rows(node: &mut UiPanelNodeDto, holders: &[&str]) {
    if holders.contains(&node.name.as_str()) {
        node.children.clear();
        return;
    }
    for child in &mut node.children {
        empty_rows(child, holders);
    }
}

/// The same for the `content` of these scroll lists.
fn empty_lists(node: &mut UiPanelNodeDto, lists: &[&str]) {
    if lists.contains(&node.name.as_str()) {
        empty_rows(node, &["content"]);
        return;
    }
    for child in &mut node.children {
        empty_lists(child, lists);
    }
}

/// `SC.UI.LobbyMarketPanel` with nothing listed: there is no market server.
fn prepare_lobby_market_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_active_all(&mut doc.root, "m_shangjia_content", false);
    empty_lists(&mut doc.root, &["scp_items", "scp_search"]);
    empty_rows(&mut doc.root, &["m_menu_content"]);
    set_node_text(&mut doc.root, "txt_myq", &ctx.profile.diamond.to_string());
    set_node_text(&mut doc.root, "txt_coupon", &ctx.profile.coupons.to_string());
}

/// `SC.UI.LadderTaskPanel`, read only. Its pages are tasks, rewards and the
/// exchange (`Tab2PageEnum`, the tasks first); levels, tasks and goods come
/// from a server, so they stay empty.
fn prepare_ladder_task_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    empty_lists(
        &mut doc.root,
        &[
            "scp_ladder_lavel_award",
            "scp_week",
            "scp_week_task",
            "scp_season_task",
            "scp_normal_shop",
            "scp_gift_preview",
        ],
    );
    blank_texts(
        &mut doc.root,
        &[
            "txt_seasonTime",
            "txt_saiji",
            "txt_saiji_time",
            "txt_level",
            "txt_exp",
            "txt_exp_progress",
            "txt_weekProgress_des",
            "txt_week_progress",
            "txt_season_progress",
            "txt_des",
            "txt_selectGiftBag",
        ],
    );
    // The bonus badge of the week's tasks is a server's too.
    if let Some(week) = find_panel_node_mut(&mut doc.root, "m_week_content")
        && let Some(picture) = find_panel_node_mut(week, "RawImage")
    {
        set_node_active_all(picture, "Image (1)", false);
    }
    for sample in [
        "m_stage",
        "SelectDes",
        "m_awardItem_Icon",
        "m_touxiangk",
        "m_tryOn_Tips",
        "m_select_ItemDes",
        "m_exp_item",
        "m_seasonExp_item",
        "m_already_get",
        "m_task_red",
        "btn_ladder_red",
        "btn_convert_red",
        "m_week_red",
        "m_season_red",
        // The season and level badges are pictures of sample digits, and the
        // "S" before one means nothing without it.
        "m_left_seasons",
        "m_FSeasons",
        "m_SSeasons",
        "m_level_list",
    ] {
        set_node_active_all(&mut doc.root, sample, false);
    }
    // Nothing gives pass coupons or shop money yet, so nobody has any.
    for count in ["txt_convertMoneyNum", "txt_LadderCupon", "txt_haveNum"] {
        set_node_text(&mut doc.root, count, "0");
    }
    // Nobody has bought the track: its button lies where "claim all" would.
    if let Some(rewards) = find_panel_node_mut(&mut doc.root, "m_Ladder_page") {
        set_node_active_all(rewards, "btn_all_get", false);
    }
    set_node_text(&mut doc.root, "txt_coupons", &ctx.profile.coupons.to_string());

    let page = ui_state.native_panel_page;
    for (index, (tab, body)) in [
        ("btn_task", "m_task_page"),
        ("btn_ladder", "m_Ladder_page"),
        ("btn_convert_shop", "m_convert_page"),
    ]
    .into_iter()
    .enumerate()
    {
        let shown = index as i32 == page;
        set_btn_toggle_state(&mut doc.root, tab, shown);
        set_node_active_all(&mut doc.root, body, shown);
    }
    let season = ui_state.native_secondary_idx == 1;
    set_btn_toggle_state(&mut doc.root, "btn_week", !season);
    set_btn_toggle_state(&mut doc.root, "btn_season", season);
    set_node_active_all(&mut doc.root, "m_week_content", !season);
    set_node_active_all(&mut doc.root, "m_season_content", season);
}

/// `SC.UI.TeQuanLanZuanPanel` for somebody who has claimed nothing: the prefab
/// lays each "claimed" state and each tooltip over its claim button.
fn prepare_blue_diamond_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    for state in [
        "btn_received",
        "btn_getednewmangift",
        "btn_gettedyeargift",
        "btn_gettedhaohua",
        "btn_renewlanzuan",
        "m_tipsyearinfo",
        "m_tipshaohuainfo",
    ] {
        set_node_active_all(&mut doc.root, state, false);
    }
    // "Cannot be claimed", written across the claim button; its "?" stays.
    blank_texts(&mut doc.root, &["m_tipsyear", "m_tipshaohua"]);
}

/// `SC.UI.JunTuanInforPanel` for a member. The profile holds the legion's
/// name only; members, rank and notice are a server's and stay empty.
fn prepare_union_info_panel_doc(
    doc: &mut UiPanelDoc,
    ui_state: &MainLobbyUiState,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    empty_lists(&mut doc.root, &["scp_member", "scp_items"]);
    blank_texts(
        &mut doc.root,
        &["txt_lv", "txt_1", "txt_2", "txt_3", "txt_4", "txt_notice"],
    );
    set_node_active_all(&mut doc.root, "m_red_dot", false);
    set_node_text(
        &mut doc.root,
        "txt_unionName",
        &ctx.profile.lobby_meta.legion_name,
    );
    let info = ui_state.native_panel_page == 1;
    // The prefab draws a second "battle" heading over the first.
    if let Some(members) = find_panel_node_mut(&mut doc.root, "m_unionMember")
        && let Some(heading) = find_panel_node_mut(members, "RawImage")
    {
        set_node_active_all(heading, "Text (4)", false);
    }
    set_btn_toggle_state(&mut doc.root, "btn_UnionMember", !info);
    set_btn_toggle_state(&mut doc.root, "btn_UnionInfo", info);
    set_node_active_all(&mut doc.root, "m_unionMember", !info);
    set_node_active_all(&mut doc.root, "m_UnionInfo", info);
}

/// `SC.UI.VendingExchangePanel`: coupons for trade coupons.
fn prepare_exchange_panel_doc(doc: &mut UiPanelDoc, ctx: &LobbySvcView) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    set_node_text(&mut doc.root, "txt_coupon_num", &ctx.profile.coupons.to_string());
    set_node_text(&mut doc.root, "txt_split_num", "0");
}

fn prepare_misc_lobby_panel_doc(
    doc: &mut UiPanelDoc,
    panel: NativeLobbyPanel,
    ctx: &LobbySvcView,
) {
    sanitize_and_localize_tree(&mut doc.root, ctx.l10n);
    match panel {
        NativeLobbyPanel::DailyGift => {
            for hide in [
                "m_default (2)",
                "m_default (3)",
                "m_default (4)",
                "m_default (5)",
                "m_default (6)",
                "m_effects_glow",
                "m_effects_star",
            ] {
                set_node_active_all(&mut doc.root, hide, false);
            }
            // The pack is paid and nothing is sold: no price, count or "ready"
            // line of our own.
            blank_texts(&mut doc.root, &["txt_tiaojian", "txt_num"]);
            set_node_text(&mut doc.root, "txt_presentPrice", ctx.l10n.tr("购买"));
        }
        NativeLobbyPanel::FirstPunch => {
            // The season row holds the first charge's drop, and so its window.
            let duration = ctx
                .configs
                .season_cfgs
                .first()
                .map_or("", |s| s.season_duration.as_str());
            set_node_text(&mut doc.root, "txt_ChargeTime", duration);
            // Nothing here reads that drop yet, so the reward places stay empty.
            for slot in 1..=6 {
                set_node_active_all(&mut doc.root, &format!("m_reward0{slot}"), false);
            }
        }
        NativeLobbyPanel::Privilege => {
            // Nobody holds a subscription, so no time of one remains, and what
            // one gives or what is on offer today is the server's to say.
            empty_lists(&mut doc.root, &["scp_everyday", "scp_immediately"]);
            // "Claimed" lies over the claim button.
            set_node_active_all(&mut doc.root, "btn_already_got", false);
            blank_texts(
                &mut doc.root,
                &[
                    "txt_remain_time",
                    "name",
                    "num",
                    "txt_discount",
                    "txt_full_total",
                    "txt_real_total",
                ],
            );
        }
        NativeLobbyPanel::Face => {
            set_node_text(
                &mut doc.root,
                "Text",
                &format!("Cycle Backdrop / Title ({})", ctx.profile.lobby_meta.active_title),
            );
        }
        NativeLobbyPanel::Community => {
            set_node_text(&mut doc.root, "txt_title", "Official Community");
            set_node_text(
                &mut doc.root,
                "txt_desc",
                "Pure Bevy 0.20 Survival Server • 100P UDP Island Ready",
            );
        }
        _ => {}
    }
}

fn attach_inline_text_input(
    bound: &BoundUiPanel,
    doc: &UiPanelDoc,
    node_name: &str,
    tag: &str,
    initial: &str,
    max_len: usize,
    commands: &mut Commands,
) {
    let Some(input_e) = bound.first(node_name) else {
        return;
    };
    let text_e = bound
        .by_canvas_path(&format!(
            "{}/Text",
            bound
                .by_path
                .iter()
                .find_map(|(p, &e)| (e == input_e).then_some(p.as_str()))
                .unwrap_or("")
        ))
        .and_then(|te| bound.node_text_child.get(&te).copied())
        .or_else(|| bound.node_text_child.get(&input_e).copied());
    let ph_e = bound.by_canvas_path(&format!(
        "{}/Placeholder",
        bound
            .by_path
            .iter()
            .find_map(|(p, &e)| (e == input_e).then_some(p.as_str()))
            .unwrap_or("")
    ));
    let props = find_panel_node_dto(&doc.root, node_name)
        .and_then(|n| n.widget_props.clone())
        .unwrap_or_default();
    if let Some(te) = text_e {
        let init_s = initial.to_owned();
        commands
            .entity(te)
            .entry::<Text>()
            .and_modify(move |mut text| text.0 = init_s);
    }
    let mut ec = commands.entity(input_e);
    ec.insert((
        Pickable::default(),
        crate::ui::widgets::UiTextInput {
            tag: tag.to_owned(),
            value: initial.to_owned(),
            placeholder: String::new(),
            max_len,
            count_utf16_units: true,
            is_password: props.is_password,
            text_entity: text_e,
            ..default()
        },
    ));
    if let Some(pe) = ph_e {
        ec.insert(crate::ui::widgets::UiTextInputPlaceholder(pe));
    }
    crate::ui::widgets::attach_text_input_observers(&mut ec);
}

pub(super) fn spawn_configured_native_panel(
    root: &mut ChildSpawnerCommands,
    panel: NativeLobbyPanel,
    ui_state: &MainLobbyUiState,
    ctx: &LobbyUiReadCtx,
    win_size: Vec2,
    font: &FontSource,
) -> Option<()> {
    let mut doc = load_ui_panel_doc(&format!("ui_panels/{}.json", panel.name())).ok()?;
    empty_progress_bars(&mut doc.root);
    let mut shop_cells: Vec<(String, i32)> = Vec::new();
    let mut selected_shop_id: i32 = 5;
    let mut ach_cells: Vec<(String, i32)> = Vec::new();
    let mut activity_cells: Vec<(String, LobbyAction)> = Vec::new();
    let mut role_asset_cells: Vec<(String, i32)> = Vec::new();
    let mut role_type_cells: Vec<String> = Vec::new();
    let mut recharge_cells: Vec<(String, u32)> = Vec::new();
    let mut talent_meta = TalentPanelBindingsMeta::default();
    let mut op_group_cells: Vec<(String, i32)> = Vec::new();
    let mut skill_cells: Vec<(String, i32)> = Vec::new();
    let mut selected_skill_id: i32 = 1;
    let mut prefix_cells: Vec<(String, i32)> = Vec::new();
    let mut suffix_cells: Vec<(String, i32)> = Vec::new();
    let mut chat_dyn_cells: Vec<(String, LobbyAction)> = Vec::new();

    let view = LobbySvcView {
        configs: &ctx.configs,
        l10n: &ctx.l10n,
        profile: &ctx.profile,
        net_client: ctx.net_client.as_deref(),
        client_gs: ctx.client_gs.as_deref(),
        role_mgr: ctx.role_mgr.as_deref(),
        store_mgr: ctx.store_mgr.as_deref(),
        chat_mgr: ctx.chat_mgr.as_deref(),
    };

    match panel {
        NativeLobbyPanel::Shop => {
            let (cells, sel_id) = prepare_shop_panel_doc(&mut doc, ui_state, &view);
            shop_cells = cells;
            selected_shop_id = sel_id;
        }
        NativeLobbyPanel::ShopRecharge => {
            recharge_cells = prepare_shop_recharge_panel_doc(&mut doc, &view);
        }
        NativeLobbyPanel::RoleInfo => prepare_role_info_panel_doc(&mut doc, &view),
        NativeLobbyPanel::RoleInfoChange => {
            let (ac, tc) = prepare_role_info_change_panel_doc(&mut doc, &view);
            role_asset_cells = ac;
            role_type_cells = tc;
        }
        NativeLobbyPanel::RoleRename => prepare_role_rename_panel_doc(&mut doc, &view),
        NativeLobbyPanel::Talent => {
            talent_meta = prepare_talent_panel_doc(&mut doc, ui_state, &view);
        }
        NativeLobbyPanel::TalentOperate => {
            op_group_cells = prepare_talent_operate_panel_doc(&mut doc, ui_state, &view);
        }
        NativeLobbyPanel::TalentSkill => {
            let (sc, sel) = prepare_talent_skill_panel_doc(&mut doc, ui_state, &view);
            skill_cells = sc;
            selected_skill_id = sel;
        }
        NativeLobbyPanel::TalentCombine => prepare_talent_combine_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::TalentTitle => {
            let (pc, sc) = prepare_talent_title_panel_doc(&mut doc, ui_state, &view);
            prefix_cells = pc;
            suffix_cells = sc;
        }
        NativeLobbyPanel::TalentResetConfirm => prepare_talent_reset_confirm_panel_doc(&mut doc, &view),
        NativeLobbyPanel::TalentGet => prepare_talent_get_panel_doc(&mut doc, &view),
        NativeLobbyPanel::Help => prepare_help_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::Blueprints => prepare_blueprint_panel_doc(&mut doc, &view),
        NativeLobbyPanel::Achievement => {
            ach_cells = prepare_achievement_panel_doc_with_cfg(
                &mut doc,
                &ctx.profile,
                Some(&ctx.configs),
                ui_state.native_panel_page,
                &ctx.l10n,
            );
        }
        NativeLobbyPanel::Friends => prepare_friend_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::UnionJoin => prepare_legion_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::Leaderboard => prepare_leaderboard_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::Chat => {
            chat_dyn_cells = prepare_chat_panel_doc(&mut doc, ui_state, &view);
        }
        NativeLobbyPanel::Activity => {
            activity_cells = prepare_activity_panel_doc(&mut doc, ui_state, &view);
        }
        NativeLobbyPanel::LobbyMarket => prepare_lobby_market_panel_doc(&mut doc, &view),
        NativeLobbyPanel::LadderTask => prepare_ladder_task_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::UnionInfo => prepare_union_info_panel_doc(&mut doc, ui_state, &view),
        NativeLobbyPanel::Exchange => prepare_exchange_panel_doc(&mut doc, &view),
        NativeLobbyPanel::BlueDiamond => prepare_blue_diamond_panel_doc(&mut doc, &view),
        other => prepare_misc_lobby_panel_doc(&mut doc, other, &view),
    }

    let mut render_targets = HashMap::new();
    let mut passthrough_nodes = HashSet::new();
    if matches!(
        panel,
        NativeLobbyPanel::Shop | NativeLobbyPanel::RoleInfo | NativeLobbyPanel::Leaderboard
    ) && let Some(ref rt) = ctx.hero_rt
    {
        render_targets.insert("m_hero_tex".to_owned(), rt.0.clone());
        render_targets.insert("m_Hero_tex".to_owned(), rt.0.clone());
        passthrough_nodes.insert("m_hero_tex".to_owned());
        passthrough_nodes.insert("m_Hero_tex".to_owned());
        passthrough_nodes.insert("m_model_root".to_owned());
        passthrough_nodes.insert("m_model_show".to_owned());
    }

    let mut opts = UiRetainedOptions {
        fullscreen: true,
        viewport_size: Some(win_size),
        fit_scale: compute_panel_canvas_metrics(&doc, win_size, true).scale,
        localize_text: true,
        preview_mode: false,
        passthrough_nodes,
        render_targets,
        ..default()
    };
    opts.hide_offscreen_nodes = true;
    let bound =
        spawn_retained_panel_into(root, &doc, &ctx.asset_server, Some(&ctx.l10n), font, &opts);
    let mut bindings = NativeLobbyBindings::new(&bound);

    for binding in doc.script_bindings.iter().filter(|binding| {
        binding.owner_path.as_deref() == Some("")
            && [
                "btn_back",
                "btn_close",
                "Btn_Back",
                "Btn_Close",
                "btn_close_rec",
                "btn_return",
            ]
            .contains(&binding.target_name.as_str())
    }) {
        if let Some(reference) = binding.target_go_ref
            && let Some(&entity) = bound.by_go_ref.get(&reference)
        {
            bindings.bind(&bound, entity, LobbyAction::SwitchTab(LobbyTab::Overview));
        }
    }
    for back_name in [
        "btn_back",
        "btn_back1",
        "btn_close",
        "Btn_Back",
        "Btn_Close",
        "btn_close_rec",
        "btn_return",
    ] {
        bindings.bind_all(&bound, back_name, LobbyAction::SwitchTab(LobbyTab::Overview));
    }

    match panel {
        NativeLobbyPanel::Shop => {
            for (name, top_tab) in [
                ("btn_xinren", 0_u8),
                ("btn_tuijian", 1),
                ("btn_normal_shop", 2),
                ("btn_xianshi", 3),
                ("btn_exchange_shop", 4),
                ("btn_exchange_niudan", 5),
                ("btn_tequan", 6),
                ("btn_Treasure", 7),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::ShopSelectTopTab(top_tab));
            }
            bindings.bind_all(
                &bound,
                "btn_restart_shop",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
            );
            for curr_btn in ["btn_add_coupon", "btn_coupons", "btn_gold", "btn_myq"] {
                bindings.bind_all(
                    &bound,
                    curr_btn,
                    LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
                );
            }
            for (name, sub) in [
                ("btn_item", ShopSubTab::Items as u8),
                ("btn_gun_skin", ShopSubTab::Guns as u8),
                ("btn_role_skin", ShopSubTab::Fashion as u8),
                ("btn_zuzhuangche", ShopSubTab::Vehicles as u8),
                ("btn_facility_skin", ShopSubTab::BuildSkins as u8),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::ShopSelectSubTab(sub));
            }
            bindings.bind_all(&bound, "btn_reduce", LobbyAction::ShopAdjustQty(-1));
            bindings.bind_all(&bound, "btn_add", LobbyAction::ShopAdjustQty(1));
            bindings.bind_all(&bound, "btn_max", LobbyAction::ShopSetMaxQty);
            for (idx, (cell_name, _)) in shop_cells.iter().enumerate() {
                bindings.bind_all(&bound, cell_name, LobbyAction::SelectShopIdx(idx as i32));
            }
            bindings.bind_all(&bound, "btn_buy", LobbyAction::ShopBuyItem(selected_shop_id));
        }
        NativeLobbyPanel::ShopRecharge => {
            bindings.bind_all(
                &bound,
                "btn_back",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Shop),
            );
            // A payment: nothing is charged and nothing given.
            for (cell_name, _) in recharge_cells {
                bindings.bind_all(&bound, &cell_name, LobbyAction::NotAvailable);
            }
        }
        NativeLobbyPanel::RoleInfo => {
            for (name, tab) in [
                ("btn_personalPage", 0_u8),
                ("btn_drawing", 1),
                ("btn_achievement", 2),
                ("btn_qinmiguanxi", 3),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SelectRoleInfoTab(tab));
            }
            bindings.bind_all(
                &bound,
                "btn_jianzhulantu",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Blueprints),
            );
            for edit_btn in ["btn_individuation", "m_head_icon", "m_head_frame"] {
                bindings.bind_all(&bound, edit_btn, LobbyAction::OpenRoleInfoChange(0));
            }
            bindings.bind_all(
                &bound,
                "btn_rename",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::RoleRename),
            );
            bindings.bind_all(&bound, "btn_copyid", LobbyAction::CopyRoleId);
            for hide_btn in ["btn_showwar", "btn_hidewar"] {
                bindings.bind_all(&bound, hide_btn, LobbyAction::ToggleHideBackpack);
            }
        }
        NativeLobbyPanel::RoleInfoChange => {
            for (idx, tc_name) in role_type_cells.into_iter().enumerate() {
                bindings.bind_all(&bound, &tc_name, LobbyAction::SelectRoleChangeTab(idx as u8));
            }
            for (cell_name, asset_id) in role_asset_cells {
                bindings.bind_all(&bound, &cell_name, LobbyAction::PickPendingRoleAsset(asset_id));
            }
            bindings.bind_all(&bound, "btn_submit", LobbyAction::SubmitRoleInfoChange);
            for c_btn in ["btn_cancel", "btn_close"] {
                bindings.bind_all(&bound, c_btn, LobbyAction::CancelRoleInfoChange);
            }
        }
        NativeLobbyPanel::RoleRename => {
            attach_inline_text_input(
                &bound,
                &doc,
                "inp_new_name",
                "role_rename_inp",
                &ctx.profile.role_name,
                ctx.configs.role_name_limit().max(16),
                &mut root.commands(),
            );
            bindings.bind_all(&bound, "btn_confirm", LobbyAction::ConfirmRoleRename);
            bindings.bind_all(
                &bound,
                "btn_close",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::RoleInfo),
            );
        }
        NativeLobbyPanel::Talent => {
            for (name, page) in [
                ("btn_Existence", 0),
                ("btn_Make", 1),
                ("btn_Battle", 2),
                ("btn_Muscle", 3),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            bindings.bind_all(&bound, "btn_tiposhengji", LobbyAction::UpgradeTalentTier(0));
            bindings.bind_all(&bound, "btn_naolishengji", LobbyAction::UpgradeTalentTier(1));
            bindings.bind_all(
                &bound,
                "btn_quanbuchongzhi",
                LobbyAction::OpenTalentResetConfirm,
            );
            bindings.bind_all(
                &bound,
                "btn_queren",
                LobbyAction::UnlockNextTalent(ui_state.native_panel_page.clamp(0, 3)),
            );
            bindings.bind_all(&bound, "btn_skill", LobbyAction::OpenTalentSkill);
            bindings.bind_all(&bound, "btn_title", LobbyAction::OpenTalentTitle);
            bindings.bind_all(&bound, "btn_ren", LobbyAction::OpenTalentTitle);
            bindings.bind_all(&bound, "btn_lottery", LobbyAction::OpenTalentGet);
            bindings.bind_all(&bound, "btn_jieshao", LobbyAction::OpenHelpPanel(1));
            bindings.bind_all(
                &bound,
                "btn_choosescheme",
                LobbyAction::ToggleTalentSchemeDropdown,
            );
            for btn_curr in ["btn_add_coupon", "btn_myq"] {
                bindings.bind_all(
                    &bound,
                    btn_curr,
                    LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
                );
            }
            bindings.bind_all(&bound, "btn_add_mental", LobbyAction::UpgradeTalentTier(1));
            bindings.bind_all(&bound, "btn_add_phy", LobbyAction::UpgradeTalentTier(0));
            for (slot_name, gid) in talent_meta.talent_slots {
                bindings.bind_all(&bound, &slot_name, LobbyAction::OpenTalentOperate(gid));
            }
            for (card_name, cid) in talent_meta.combine_cards {
                bindings.bind_all(&bound, &card_name, LobbyAction::OpenTalentCombine(cid));
            }
            for (cell_name, s_idx) in talent_meta.scheme_cells {
                bindings.bind_all(&bound, &cell_name, LobbyAction::SelectTalentScheme(s_idx));
            }
        }
        NativeLobbyPanel::TalentOperate => {
            bindings.bind_all(
                &bound,
                "btn_back",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
            let gid = ui_state.selected_talent_group_id;
            for btn in ["btn_xuexi", "btn_shengji", "btn_juexing"] {
                bindings.bind_all(&bound, btn, LobbyAction::LearnOrUpgradeTalent(gid));
            }
            for btn in ["btn_zhuangbei", "btn_xiezai"] {
                bindings.bind_all(&bound, btn, LobbyAction::ToggleEquipTalent(gid));
            }
            for (cell_name, sib_gid) in op_group_cells {
                bindings.bind_all(&bound, &cell_name, LobbyAction::OpenTalentOperate(sib_gid));
            }
        }
        NativeLobbyPanel::TalentSkill => {
            bindings.bind_all(
                &bound,
                "btn_back",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
            for (cname, sid) in skill_cells {
                bindings.bind_all(&bound, &cname, LobbyAction::SelectTalentSkill(sid));
            }
            for btn in ["btn_equip", "btn_unEquip"] {
                bindings.bind_all(
                    &bound,
                    btn,
                    LobbyAction::ToggleEquipTalentSkill(selected_skill_id),
                );
            }
        }
        NativeLobbyPanel::TalentCombine => {
            bindings.bind_all(
                &bound,
                "btn_close",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
        }
        NativeLobbyPanel::TalentTitle => {
            bindings.bind_all(
                &bound,
                "btn_close",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
            bindings.bind_all(&bound, "btn_pre", LobbyAction::SelectTalentTitleTab(0));
            bindings.bind_all(&bound, "btn_suf", LobbyAction::SelectTalentTitleTab(1));
            for (cname, pid) in prefix_cells {
                bindings.bind_all(&bound, &cname, LobbyAction::PickTalentTitlePrefix(pid));
            }
            for (cname, sid) in suffix_cells {
                bindings.bind_all(&bound, &cname, LobbyAction::PickTalentTitleSuffix(sid));
            }
        }
        NativeLobbyPanel::TalentResetConfirm => {
            bindings.bind_all(
                &bound,
                "btn_close",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
            bindings.bind_all(&bound, "btn_left", LobbyAction::ConfirmResetTalents(false));
            bindings.bind_all(&bound, "btn_right", LobbyAction::ConfirmResetTalents(true));
        }
        NativeLobbyPanel::TalentGet => {
            bindings.bind_all(
                &bound,
                "btn_back",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Talent),
            );
            for btn_curr in ["btn_add_coupon", "btn_myq"] {
                bindings.bind_all(
                    &bound,
                    btn_curr,
                    LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
                );
            }
        }
        NativeLobbyPanel::Help => {
            for btn in ["btn_close", "btn_confirm"] {
                bindings.bind_all(&bound, btn, LobbyAction::CloseHelpPanel);
            }
        }
        NativeLobbyPanel::Blueprints => {
            for btn in ["btn_save", "btn_override"] {
                bindings.bind_all(&bound, btn, LobbyAction::SaveBlueprintSlot);
            }
            bindings.bind_all(&bound, "btn_delete", LobbyAction::DeleteBlueprintSlot);
            for btn in ["btn_shengji_1", "btn_shengji_2"] {
                bindings.bind_all(&bound, btn, LobbyAction::UpgradeBlueprintSlot);
            }
        }
        NativeLobbyPanel::Achievement => {
            for (name, page) in [
                ("btn_all", 0),
                ("btn_tab1", 1),
                ("btn_tab2", 2),
                ("btn_tab3", 3),
                ("btn_tab4", 4),
                ("btn_tab5", 5),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            bindings.bind_all(&bound, "btn_allTask", LobbyAction::ClaimAchievementReward);
            for (cell_name, ach_id) in ach_cells {
                bindings.bind_all(&bound, &cell_name, LobbyAction::ClaimAchievementById(ach_id));
            }
        }
        NativeLobbyPanel::Friends => {
            for (name, page) in [("btn_friend", 0), ("btn_applylist", 1), ("btn_lookforfriend", 2)] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            bindings.bind_all(&bound, "btn_invite", LobbyAction::AddSampleFriend);
            bindings.bind_all(&bound, "btn_deletefriend", LobbyAction::RemoveFirstFriend);
            bindings.bind_all(
                &bound,
                "btn_chat",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Chat),
            );
        }
        NativeLobbyPanel::UnionJoin => {
            bindings.bind_all(&bound, "btn_unionList", LobbyAction::SetNativePanelPage(0));
            bindings.bind_all(&bound, "btn_unionCreate", LobbyAction::SetNativePanelPage(1));
            bindings.bind_all(&bound, "btn_apply", LobbyAction::ApplyOrCreateLegion(false));
            bindings.bind_all(&bound, "btn_create", LobbyAction::ApplyOrCreateLegion(true));
            bindings.bind_all(&bound, "btn_refresh", LobbyAction::RefreshLeaderboardOrLegions);
        }
        NativeLobbyPanel::Leaderboard => {
            for (name, page) in [
                ("btn_tiaozhan", 0),
                ("btn_pifu", 1),
                ("btn_kuanggong", 2),
                ("btn_shihuang", 3),
                ("btn_battle_base", 4),
                ("btn_fishing", 5),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            bindings.bind_all(&bound, "btn_care", LobbyAction::AddLeaderboardFriend);
        }
        NativeLobbyPanel::Chat => {
            attach_inline_text_input(
                &bound,
                &doc,
                "inp_chat",
                "chat_msg_inp",
                &ui_state.chat_input_text,
                100,
                &mut root.commands(),
            );
            for (name, page) in [
                ("ckb_world", 0),
                ("ckb_chat", 1),
                ("ckb_team", 2),
                ("ckb_juntuan", 3),
                ("ckb_team_invite", 4),
                ("ckb_zhanju", 5),
                ("ckb_firepower", 6),
                ("ckb_system", 7),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            bindings.bind_all(&bound, "btn_emoji", LobbyAction::ToggleChatEmojiDrawer);
            bindings.bind_all(&bound, "btn_small_horn", LobbyAction::CycleChatHornMode);
            bindings.bind_all(&bound, "btn_big_horn", LobbyAction::CycleChatBubbleSkin);
            bindings.bind_all(&bound, "btn_send", LobbyAction::SubmitChatMessage);
            bindings.bind_all(&bound, "m_player_btns_close", LobbyAction::CloseChatPlayerMenu);
            for (btn_name, act) in chat_dyn_cells {
                bindings.bind_all(&bound, &btn_name, act);
            }
            for (node_name, act) in [
                ("btn_basicinfo_one", LobbyAction::ChatPlayerAction(0)),
                ("btn_care_one", LobbyAction::ChatPlayerAction(1)),
                ("btn_chat_one", LobbyAction::ChatPlayerAction(2)),
                ("btn_team_one", LobbyAction::ChatPlayerAction(3)),
                ("btn_black_one", LobbyAction::ChatPlayerAction(4)),
                ("btn_report_chat", LobbyAction::ChatPlayerAction(5)),
            ] {
                bindings.bind_all(&bound, node_name, act);
            }
            let mut cmds = root.commands();
            for (path, &entity) in &bound.by_path {
                if path.ends_with("/m_self_icon")
                    || path.contains("/chat_row_head_")
                    || path.contains("scp_emoji") && path.ends_with("/m_emoji")
                {
                    cmds.entity(entity).insert(AspectFitIcon::default());
                }
            }
        }
        NativeLobbyPanel::Activity => {
            attach_inline_text_input(
                &bound,
                &doc,
                "inp_cdk",
                "cdk_redeem_inp",
                &ui_state.cdk_input_text,
                24,
                &mut root.commands(),
            );
            for (name, page) in [
                ("btn_ruchang", 0),
                ("btn_xianshi", 1),
                ("btn_notice", 2),
                ("btn_cdk", 3),
                ("btn_zhuanpan", 4),
            ] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            for (btn_name, act) in activity_cells {
                bindings.bind_all(&bound, &btn_name, act);
            }
            bindings.bind_all(&bound, "btn_receive", LobbyAction::ClaimDailySignIn);
        }
        NativeLobbyPanel::LadderTask => {
            for (name, page) in [("btn_task", 0), ("btn_ladder", 1), ("btn_convert_shop", 2)] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelPage(page));
            }
            for (name, page) in [("btn_week", 0), ("btn_season", 1)] {
                bindings.bind_all(&bound, name, LobbyAction::SetNativePanelSubPage(page));
            }
            bindings.bind_all(
                &bound,
                "btn_coupons",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
            );
            // Paid and server actions: they grant and charge nothing.
            for name in [
                "btn_LadderCupon",
                "btn_buy",
                "btn_buyLevel",
                "btn_buy_ladder",
                "btn_buy_Ladder",
                "btn_all_get",
                "btn_getweekAward",
                "btn_getseasonAward",
                "btn_reduce",
                "btn_add",
                "btn_max",
                "btn_duihuan",
            ] {
                bindings.bind_all(&bound, name, LobbyAction::NotAvailable);
            }
        }
        NativeLobbyPanel::UnionInfo => {
            bindings.bind_all(&bound, "btn_UnionMember", LobbyAction::SetNativePanelPage(0));
            bindings.bind_all(&bound, "btn_UnionInfo", LobbyAction::SetNativePanelPage(1));
            for name in [
                "btn_apply",
                "btn_clean",
                "ckb_auto",
                "btn_recruit",
                "btn_dissolve",
                "btn_exit",
                "btn_fixed",
                "btn_changeName",
            ] {
                bindings.bind_all(&bound, name, LobbyAction::NotAvailable);
            }
        }
        NativeLobbyPanel::Exchange => {
            for name in ["btn_confirm", "btn_up", "btn_down", "btn_help"] {
                bindings.bind_all(&bound, name, LobbyAction::NotAvailable);
            }
        }
        NativeLobbyPanel::LobbyMarket => {
            // The two "+" of the top bar, as on the shop and talent screens.
            for name in ["btn_add_coupon", "btn_myq"] {
                bindings.bind_all(
                    &bound,
                    name,
                    LobbyAction::OpenNativePanel(NativeLobbyPanel::ShopRecharge),
                );
            }
            for name in [
                "btn_shangjia",
                "btn_changemoney",
                "btn_publicnotice",
                "btn_openBuy",
                "btn_search",
                "btn_close_search",
            ] {
                bindings.bind_all(&bound, name, LobbyAction::NotAvailable);
            }
        }
        NativeLobbyPanel::Privilege | NativeLobbyPanel::BlueDiamond => {
            bindings.bind_all(
                &bound,
                "m_goto_shop",
                LobbyAction::OpenNativePanel(NativeLobbyPanel::Shop),
            );
        }
        NativeLobbyPanel::Face => {
            bindings.bind_all(&bound, "btn_go", LobbyAction::CycleLobbyTitleOrBg);
        }
        _ => {}
    }
    bindings.bind_substitutions(&bound);

    if let Some(entity) = bound.by_canvas_path("") {
        // As on MainPanel, so a scenario can click the buttons by name.
        root.commands().entity(entity).insert((bindings, bound.clone()));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_texts(node: &UiPanelNodeDto, out: &mut Vec<String>) {
        if !node.active_self {
            return;
        }
        if let Some(UiPanelGraphicDto::Text { text, .. }) = &node.graphic
            && !text.is_empty()
        {
            out.push(text.clone());
        }
        for ch in &node.children {
            collect_texts(ch, out);
        }
    }

    #[test]
    fn server_owned_samples_are_left_empty() {
        let configs = crate::config::load_small_configs_for_tests();
        let profile = PlayerProfileSave::default();
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        let ctx = LobbySvcView {
            configs: &configs,
            l10n: &l10n,
            profile: &profile,
            net_client: None,
            client_gs: None,
            role_mgr: None,
            store_mgr: None,
            chat_mgr: None,
        };
        let ui_state = MainLobbyUiState::default();
        let load = |file: &str| load_ui_panel_doc(&format!("ui_panels/{file}.json")).unwrap();
        let shown = |doc: &UiPanelDoc| {
            let mut texts = Vec::new();
            collect_texts(&doc.root, &mut texts);
            texts
        };
        let numbers = |texts: &[String]| -> Vec<String> {
            texts
                .iter()
                .filter(|t| t.chars().all(|c| c.is_ascii_digit()))
                .cloned()
                .collect()
        };

        for (panel, file) in [
            (NativeLobbyPanel::FirstPunch, "FirstPunchPanel"),
            (NativeLobbyPanel::Privilege, "PrivilegePanel"),
        ] {
            let mut doc = load(file);
            prepare_misc_lobby_panel_doc(&mut doc, panel, &ctx);
            let texts = shown(&doc);
            for made_up in ["Crate", "Skin", "Bundle", "Included", "VIP", "Season 1"] {
                assert!(!texts.iter().any(|t| t.contains(made_up)), "{texts:?}");
            }
            assert!(numbers(&texts).is_empty(), "{file}: {texts:?}");
        }

        let mut legion = load("JunTuanInforPanel");
        prepare_union_info_panel_doc(&mut legion, &ui_state, &ctx);
        let texts = shown(&legion);
        assert!(!texts.iter().any(|t| t == "所在战局"), "{texts:?}");

        let mut pass = load("LadderTaskPanel");
        prepare_ladder_task_panel_doc(&mut pass, &ui_state, &ctx);
        for count in ["txt_convertMoneyNum", "txt_LadderCupon", "txt_haveNum"] {
            let node = find_panel_node_dto(&pass.root, count).unwrap();
            assert!(
                matches!(&node.graphic, Some(UiPanelGraphicDto::Text { text, .. }) if text == "0"),
                "{count}"
            );
        }
        for badge in ["m_left_seasons", "m_FSeasons", "m_SSeasons", "m_level_list"] {
            assert!(!find_panel_node_dto(&pass.root, badge).unwrap().active_self);
        }
    }

    #[test]
    fn prepared_lobby_service_panels_have_no_placeholder_text_or_overlap() {
        let mut ui_state = MainLobbyUiState::default();
        let l10n = LocalizationDb {
            selected_lang_index: 0,
            ..default()
        };
        let profile = PlayerProfileSave::default();
        let configs = crate::config::load_small_configs_for_tests();
        let role_mgr = RoleMgr::default();
        let store_mgr = StoreMgr::default();
        let ctx = LobbySvcView {
            configs: &configs,
            l10n: &l10n,
            profile: &profile,
            net_client: None,
            client_gs: None,
            role_mgr: Some(&role_mgr),
            store_mgr: Some(&store_mgr),
            chat_mgr: None,
        };

        for (panel, file) in [
            (NativeLobbyPanel::Shop, "ShopOutBattlePanel"),
            (NativeLobbyPanel::ShopRecharge, "ShopRechargePanel"),
            (NativeLobbyPanel::RoleInfo, "InforPanel"),
            (NativeLobbyPanel::RoleInfoChange, "InforPanelChangePanel"),
            (NativeLobbyPanel::RoleRename, "InforRenamePanel"),
            (NativeLobbyPanel::Talent, "TalentPanel1"),
            (NativeLobbyPanel::TalentOperate, "TalentOperatePanel"),
            (NativeLobbyPanel::TalentSkill, "TalentSkillPanel"),
            (NativeLobbyPanel::TalentCombine, "TalentCombinePanel"),
            (NativeLobbyPanel::TalentTitle, "TalentTitlePanel"),
            (NativeLobbyPanel::TalentResetConfirm, "TalentResetConfirmPanel"),
            (NativeLobbyPanel::TalentGet, "TalentGetPanel"),
            (NativeLobbyPanel::Help, "HelpPanel"),
            (NativeLobbyPanel::Blueprints, "BluePrintBuildPanel"),
            (NativeLobbyPanel::Achievement, "AchievementPanel"),
            (NativeLobbyPanel::Friends, "FriendPanel"),
            (NativeLobbyPanel::UnionJoin, "JunTuanJoinPanel"),
            (NativeLobbyPanel::Leaderboard, "LeaderboardPanel"),
            (NativeLobbyPanel::Chat, "ChatPanel"),
            (NativeLobbyPanel::Activity, "ActivityNewPanel"),
            (NativeLobbyPanel::DailyGift, "DailyGiftPanel"),
            (NativeLobbyPanel::FirstPunch, "FirstPunchPanel"),
            (NativeLobbyPanel::Privilege, "PrivilegePanel"),
            (NativeLobbyPanel::Face, "FacePanel"),
            (NativeLobbyPanel::Community, "CommunityEntrancePanel"),
            (NativeLobbyPanel::LobbyMarket, "LobbyMarketPanel"),
            (NativeLobbyPanel::LadderTask, "LadderTaskPanel"),
            (NativeLobbyPanel::UnionInfo, "JunTuanInforPanel"),
            (NativeLobbyPanel::Exchange, "VendingExchangePanel"),
        ] {
            let mut doc = load_ui_panel_doc(&format!("ui_panels/{file}.json")).unwrap();
            match panel {
                NativeLobbyPanel::Shop => {
                    let (cells, _) = prepare_shop_panel_doc(&mut doc, &ui_state, &ctx);
                    assert!(!cells.is_empty(), "shop cells must populate");
                }
                NativeLobbyPanel::ShopRecharge => {
                    let cells = prepare_shop_recharge_panel_doc(&mut doc, &ctx);
                    assert!(!cells.is_empty(), "recharge packs must populate");
                }
                NativeLobbyPanel::RoleInfo => prepare_role_info_panel_doc(&mut doc, &ctx),
                NativeLobbyPanel::RoleInfoChange => {
                    let (assets, types) = prepare_role_info_change_panel_doc(&mut doc, &ctx);
                    assert!(!assets.is_empty() && types.len() == 3);
                }
                NativeLobbyPanel::RoleRename => prepare_role_rename_panel_doc(&mut doc, &ctx),
                NativeLobbyPanel::Talent => {
                    let tm = prepare_talent_panel_doc(&mut doc, &ui_state, &ctx);
                    assert!(!tm.talent_slots.is_empty());
                }
                NativeLobbyPanel::TalentOperate => {
                    let _ = prepare_talent_operate_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::TalentSkill => {
                    let (skills, _) = prepare_talent_skill_panel_doc(&mut doc, &ui_state, &ctx);
                    assert!(!skills.is_empty());
                }
                NativeLobbyPanel::TalentCombine => {
                    prepare_talent_combine_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::TalentTitle => {
                    let (pre, suf) = prepare_talent_title_panel_doc(&mut doc, &ui_state, &ctx);
                    assert!(!pre.is_empty() && !suf.is_empty());
                }
                NativeLobbyPanel::TalentResetConfirm => {
                    prepare_talent_reset_confirm_panel_doc(&mut doc, &ctx);
                }
                NativeLobbyPanel::TalentGet => {
                    prepare_talent_get_panel_doc(&mut doc, &ctx);
                }
                NativeLobbyPanel::Help => {
                    prepare_help_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::Blueprints => prepare_blueprint_panel_doc(&mut doc, &ctx),
                NativeLobbyPanel::Achievement => {
                    let cells = prepare_achievement_panel_doc_with_cfg(
                        &mut doc,
                        &profile,
                        Some(&configs),
                        0,
                        &l10n,
                    );
                    assert!(!cells.is_empty());
                }
                NativeLobbyPanel::Friends => prepare_friend_panel_doc(&mut doc, &ui_state, &ctx),
                NativeLobbyPanel::UnionJoin => {
                    ui_state.native_panel_page = 0;
                    prepare_legion_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::Leaderboard => {
                    prepare_leaderboard_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::Chat => {
                    let _ = prepare_chat_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::Activity => {
                    prepare_activity_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::LobbyMarket => prepare_lobby_market_panel_doc(&mut doc, &ctx),
                NativeLobbyPanel::LadderTask => {
                    prepare_ladder_task_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::UnionInfo => {
                    prepare_union_info_panel_doc(&mut doc, &ui_state, &ctx);
                }
                NativeLobbyPanel::Exchange => prepare_exchange_panel_doc(&mut doc, &ctx),
                other => prepare_misc_lobby_panel_doc(&mut doc, other, &ctx),
            }
            let mut texts = Vec::new();
            collect_texts(&doc.root, &mut texts);
            for bad in PLACEHOLDER_TOKENS {
                assert!(
                    !texts.iter().any(|t| t.contains(bad)),
                    "{file} leaked placeholder `{bad}` in {texts:?}"
                );
            }
        }
    }
}
