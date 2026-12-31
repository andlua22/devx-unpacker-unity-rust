//! `m_headInfo` of `BattlePanel`: the name and HP bar of what stands under the crosshair, and the
//! rules of what can be aimed at.

use bevy::prelude::*;

use crate::config::{GameConfigs, LocalizationDb, resolve_ui_icon_path};
use crate::net::protocol::PLAYER_ANIM_DEAD;
use crate::net::transport::NetClientState;
use crate::sim::ids::{
    HELICOPTER_MONSTER_TABLE, MONSTER_TABLE, MonsterRef, PORT_BOSS_MONSTER_TABLE, TANK_MONSTER_TABLE, part_id,
};
use crate::sim::tables::GameTables;
use crate::ui::panel_loader::{BoundUiPanel, fit_text_font_px};
use crate::ui::widgets::UiFilledBar;
use crate::world_physics::{
    PlayerHitbox, ReplicatedResourceNode, ReplicatedStructure, ReplicatedVehicle, WorldHitTarget, WorldRayHit,
};

/// How far from the camera the original's sphere cast looks. [observed ARM64
/// `BuilderBehaviour.UpdateCurAimPart`] Its radius is 0.1; our ray is thin. [designed]
pub(crate) const AIM_CAMERA_REACH: f32 = 14.0;
/// A built part is aimed at while its pivot is this near the player. [observed ARM64]
pub(crate) const PART_REACH: f32 = 6.0;
/// A tree, ore, box, vehicle or player: this far level with the ground and this far up or down
/// from the player to the point the ray met. [observed ARM64 `InPlaneOutCircle`]
const OBJECT_REACH: (f32, f32) = (2.5, 2.5);
/// A monster of habitat 0 or 3. [observed ARM64]
const MONSTER_REACH: (f32, f32) = (5.0, 5.0);
/// Any other monster. The bosses, whose tables have no habitat, count as these. [designed]
const FAR_MONSTER_REACH: (f32, f32) = (10.0, 10.0);

/// What the panel shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AimInfo {
    pub name: String,
    pub hp: u32,
    pub max_hp: u32,
    /// The sex of an aimed player, which picks the portrait; `None` for anything else.
    pub player_male: Option<bool>,
}

fn cfg_text(name: Option<&str>, fallback: &str, l10n: &LocalizationDb) -> String {
    name.filter(|name| !name.is_empty())
        .map_or_else(|| fallback.to_owned(), |name| l10n.tr(name).to_owned())
}

/// The name of a built part: that of its item, which carries the tier ("WallⅢ"). The original
/// writes the aimed part's own name [ARM64 0x14BDB04]; that both are the same is [inferred].
pub(crate) fn structure_name(part: &ReplicatedStructure, configs: &GameConfigs, l10n: &LocalizationDb) -> String {
    let id = part_id(part.kind, part.tier);
    let item = configs.item_cfgs.iter().find(|item| item.id == id);
    cfg_text(item.map(|item| item.name.as_str()), part.kind.label(), l10n)
}

pub(crate) fn monster_name(monster: MonsterRef, fallback: &str, l10n: &LocalizationDb) -> String {
    let tables = GameTables::shared();
    let id = monster.id;
    let name = match monster.table {
        MONSTER_TABLE => tables.monsters.iter().find(|row| row.id == id).map(|row| &row.name),
        HELICOPTER_MONSTER_TABLE => tables.helicopter_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
        TANK_MONSTER_TABLE => tables.tank_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
        PORT_BOSS_MONSTER_TABLE => tables.port_boss_monsters.iter().find(|row| row.id == id).map(|row| &row.name),
        _ => None,
    };
    cfg_text(name.map(String::as_str), fallback, l10n)
}

/// The name of a vehicle's `cfg.VehicleCfg` row.
pub(crate) fn vehicle_name(vehicle: &ReplicatedVehicle, l10n: &LocalizationDb) -> String {
    let row = GameTables::shared().vehicles.iter().find(|row| row.id == vehicle.cfg_id).map(|row| row.name.clone());
    cfg_text(row.as_deref(), vehicle.kind.label(), l10n)
}

fn monster_reach(monster: MonsterRef) -> (f32, f32) {
    let tables = GameTables::shared();
    let habitat = (monster.table == MONSTER_TABLE)
        .then(|| tables.monsters.iter().find(|row| row.id == monster.id))
        .flatten()
        .map(|row| row.habitat);
    if matches!(habitat, Some(0 | 3)) { MONSTER_REACH } else { FAR_MONSTER_REACH }
}

fn within((level, up): (f32, f32), player: Vec3, point: Vec3) -> bool {
    (point.y - player.y).abs() <= up && point.xz().distance_squared(player.xz()) <= level * level
}

/// The bodies of the dead players. Shots pass through them, so the ray of the game leaves them
/// out; the panel still names them. Their box is that of a player lying down. [designed]
pub(crate) fn dead_player_boxes(client: &NetClientState) -> Vec<PlayerHitbox> {
    client
        .visible_peers
        .values()
        .filter(|peer| peer.anim_state == PLAYER_ANIM_DEAD)
        .map(|peer| PlayerHitbox::new(peer.player_id, peer.pos.into(), peer.yaw, true, false, false))
        .collect()
}

/// What the crosshair rests on, if the player at `player` can aim at it: nothing for terrain,
/// plants and what is out of reach. Dropped bags and death boxes are not met by the ray.
pub(crate) fn aim_info(
    hit: &WorldRayHit,
    player: Vec3,
    client: &NetClientState,
    nodes: &[ReplicatedResourceNode],
    configs: &GameConfigs,
    l10n: &LocalizationDb,
) -> Option<AimInfo> {
    if hit.dist > AIM_CAMERA_REACH {
        return None;
    }
    let other = |name, hp, max_hp| Some(AimInfo { name, hp, max_hp, player_male: None });
    match hit.target {
        WorldHitTarget::Structure(id) => {
            let part = client.structures.get(&id).filter(|part| part.pos.distance(player) <= PART_REACH)?;
            other(structure_name(part, configs, l10n), u32::from(part.hp), u32::from(part.max_hp))
        }
        WorldHitTarget::ResourceNode(id) if within(OBJECT_REACH, player, hit.point) => {
            let node = nodes.iter().find(|node| node.id == id && node.hp > 0 && node.kind.plant_id().is_none())?;
            other(node.kind.label(l10n), u32::from(node.hp), u32::from(node.max_hp))
        }
        WorldHitTarget::Vehicle(id) if within(OBJECT_REACH, player, hit.point) => {
            let vehicle = client.vehicles.get(&id)?;
            other(vehicle_name(vehicle, l10n), vehicle.hp, vehicle.max_hp)
        }
        WorldHitTarget::Player(id) if within(OBJECT_REACH, player, hit.point) => {
            let peer = client.peer_info.get(&id)?;
            let male = client.peer_sex_male.get(&id).copied().unwrap_or(true);
            // A dead player keeps the panel, with an empty bar.
            let dead = client.visible_peers.get(&id)?.anim_state == PLAYER_ANIM_DEAD;
            Some(AimInfo {
                name: peer.name.clone(),
                hp: if dead { 0 } else { u32::from(peer.hp) },
                max_hp: u32::from(peer.max_hp),
                player_male: Some(male),
            })
        }
        WorldHitTarget::Enemy(id) => {
            let enemy = client.enemies.get(&id).filter(|enemy| within(monster_reach(enemy.cfg), player, hit.point))?;
            other(monster_name(enemy.cfg, enemy.kind.label(), l10n), enemy.hp, enemy.max_hp)
        }
        _ => None,
    }
}

/// The nodes of the panel.
#[derive(Component)]
pub(crate) struct AimPanel {
    root: Entity,
    name: Entity,
    fill: Entity,
    /// Drawn for a player only.
    head: Vec<Entity>,
    head_bg: Option<Entity>,
    head_icon: Option<Entity>,
    /// The canvas the panel is laid out on, and its units in logical pixels.
    canvas: Vec2,
    scale: f32,
}

/// Where the root stands, in canvas units from the top: 325 over the middle of the screen for
/// anything but a player, 70 under the top for a player. [observed ARM64
/// `SetHeadInfoShowScreenNotPlayer`, `SetHeadInfoShowZero`]
const OVER_MIDDLE: f32 = 325.0;
const PLAYER_TOP: f32 = 70.0;
/// Where `BattlePanel` puts the root, from the top and from the middle.
const AUTHORED_TOP: f32 = 264.0;
const AUTHORED_RIGHT: f32 = 21.0;
const NAME_PX: f32 = 25.0;
const NAME_BOX: Vec2 = Vec2::new(282.7, 40.0);

impl AimPanel {
    pub(crate) fn bind(panel: &BoundUiPanel, canvas: Vec2, scale: f32) -> Option<Self> {
        let root = panel.first("m_headInfo")?;
        let nodes = panel.subtree_entities(root);
        let own = |name| nodes.iter().copied().find(|node| panel.all(name).contains(node));
        let name = own("txt_player_name")?;
        Some(Self {
            root,
            name: panel.node_text_child.get(&name).copied().unwrap_or(name),
            fill: own("m_BloodFill2")?,
            head: own("head").into_iter().collect(),
            head_bg: own("m_player_head_bg"),
            head_icon: own("m_player_head_icon"),
            canvas,
            scale,
        })
    }
}

/// The bar's colour by the share of HP left. [observed: pixels of the reference video;
/// `SetAimColor` turns at 0.9 and 0.4]
fn bar_color(share: f32) -> Color {
    if share >= 0.9 {
        Color::WHITE
    } else if share >= 0.4 {
        Color::srgb_u8(252, 221, 153)
    } else {
        Color::srgb_u8(228, 50, 50)
    }
}

/// Shows the panel for what is aimed at. The name stays white: the original colours it only
/// for a player, by his red-name score [ARM64 `UpdateAimInfo`: white, red, purple], which the
/// port does not keep, so whatever is aimed at after such a player keeps that colour there.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_aim_panel(
    panel_q: Query<&AimPanel>,
    survival: Res<crate::survival::SurvivalSessionState>,
    asset_server: Res<AssetServer>,
    mut commands: Commands,
    mut texts: Query<&mut Text>,
    mut fonts: Query<&mut TextFont>,
    mut images: Query<&mut ImageNode>,
    mut bars: Query<&mut UiFilledBar>,
    mut visibility: Query<&mut Visibility>,
    mut layout: Query<&mut Node>,
) {
    let Ok(panel) = panel_q.single() else {
        return;
    };
    let info = survival.aim_info.as_ref().filter(|_| !survival.screen_blocks_input());
    BoundUiPanel::set_entity_active(panel.root, info.is_some(), &mut visibility, &mut layout);
    let Some(info) = info else {
        return;
    };
    let player = info.player_male.is_some();
    let top = if player { PLAYER_TOP } else { panel.canvas.y * 0.5 - OVER_MIDDLE };
    let (left, top) = (Val::Px(-AUTHORED_RIGHT * panel.scale), Val::Px((top - AUTHORED_TOP) * panel.scale));
    if let Ok(mut node) = layout.get_mut(panel.root)
        && (node.left, node.top) != (left, top)
    {
        (node.left, node.top) = (left, top);
    }
    if let Ok(mut text) = texts.get_mut(panel.name)
        && text.0 != info.name
    {
        text.0.clone_from(&info.name);
        // The original cuts off what does not fit; a long name is made smaller here. [designed]
        if let Ok(mut font) = fonts.get_mut(panel.name) {
            let px = fit_text_font_px(&info.name, NAME_PX, NAME_BOX.x, NAME_BOX.y);
            font.font_size = bevy::text::FontSize::Px(px * panel.scale);
        }
    }
    let share = info.hp as f32 / info.max_hp.max(1) as f32;
    BoundUiPanel::set_slider_fill(panel.fill, share, &mut layout, &mut bars);
    if let Ok(mut image) = images.get_mut(panel.fill) {
        image.color = bar_color(share);
    }
    for &node in &panel.head {
        BoundUiPanel::set_entity_active(node, player, &mut visibility, &mut layout);
    }
    if let Some(male) = info.player_male {
        // The portrait a player picked is not sent to a battle server: the default of the sex.
        // [designed]
        for (node, icon) in [
            (panel.head_bg, "head/head_ren_di_zd"),
            (panel.head_icon, if male { "head/head_1" } else { "head/head_2" }),
        ] {
            let Some((node, path)) = node.zip(resolve_ui_icon_path(icon)) else {
                continue;
            };
            let handle = asset_server.load(path);
            match images.get_mut(node) {
                Ok(mut image) if image.image != handle => image.image = handle,
                Ok(_) => {}
                // The prefab gives these no sprite, so the panel spawned them bare.
                Err(_) => {
                    commands.entity(node).insert(ImageNode::new(handle).with_mode(NodeImageMode::Stretch));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_physics::{BuildPieceKind, ReplicatedEnemy, ResourceNodeKind};

    fn met(target: WorldHitTarget, dist: f32, point: Vec3) -> WorldRayHit {
        WorldRayHit { dist, point, normal: Vec3::Y, target }
    }

    #[test]
    fn a_part_is_named_with_its_tier_within_six_metres_of_its_pivot() {
        let configs = crate::config::load_item_configs_for_tests();
        let l10n = LocalizationDb::default();
        let mut client = NetClientState::default();
        client.structures.insert(1, ReplicatedStructure {
            id: 1, owner_id: 1, kind: BuildPieceKind::Wall, tier: 3, is_open: false,
            pos: Vec3::new(5.9, 0.0, 0.0), rot_steps: 0, hp: 40, max_hp: 100,
        });
        // The ray meets the far end of the wall, beyond the reach of its pivot.
        let hit = met(WorldHitTarget::Structure(1), 9.0, Vec3::new(7.4, 1.0, 0.0));
        let info = aim_info(&hit, Vec3::ZERO, &client, &[], &configs, &l10n).expect("in reach");
        let row = configs.item_cfgs.iter().find(|item| item.id == part_id(BuildPieceKind::Wall, 3)).unwrap();
        assert_eq!(info.name, l10n.tr(&row.name));
        assert_eq!((info.hp, info.max_hp, info.player_male), (40, 100, None));
        assert!(aim_info(&hit, Vec3::new(-0.2, 0.0, 0.0), &client, &[], &configs, &l10n).is_none());
        let far = met(WorldHitTarget::Structure(1), AIM_CAMERA_REACH + 0.1, hit.point);
        assert!(aim_info(&far, Vec3::ZERO, &client, &[], &configs, &l10n).is_none(), "beyond the camera's reach");
    }

    #[test]
    fn trees_and_monsters_are_named_within_their_own_reach() {
        let configs = GameConfigs::default();
        let l10n = LocalizationDb::default();
        let mut client = NetClientState::default();
        let tree = ReplicatedResourceNode {
            id: 3, kind: ResourceNodeKind::MapTree(3, 40), pos: Vec3::ZERO, yaw: 0.0, hp: 50, max_hp: 100, respawn_secs: 0.0,
        };
        let look = |point: Vec3, target| met(target, 5.0, point);
        let at = |point, client: &NetClientState, target| {
            aim_info(&look(point, target), Vec3::ZERO, client, std::slice::from_ref(&tree), &configs, &l10n)
        };
        let node = WorldHitTarget::ResourceNode(3);
        assert_eq!(at(Vec3::new(2.4, 2.4, 0.0), &client, node).map(|info| info.name), Some("Tree".to_owned()));
        assert!(at(Vec3::new(2.6, 0.0, 0.0), &client, node).is_none(), "too far");
        assert!(at(Vec3::new(1.0, 2.6, 0.0), &client, node).is_none(), "too high");

        let tables = GameTables::shared();
        let near = tables.monsters.iter().find(|row| row.id == 1000).unwrap();
        let far = tables.monsters.iter().find(|row| !matches!(row.habitat, 0 | 3)).expect("a monster of another habitat");
        for (id, row, reach) in [(1, near, 5.0_f32), (2, far, 10.0)] {
            let cfg = MonsterRef { table: MONSTER_TABLE, id: row.id };
            let enemy = ReplicatedEnemy::spawn(&tables, id, cfg, Vec3::ZERO, 0.0).unwrap();
            client.enemies.insert(id, enemy);
            let target = WorldHitTarget::Enemy(id);
            let info = at(Vec3::new(reach - 0.1, 1.0, 0.0), &client, target).expect("in reach");
            assert_eq!(info.name, row.name);
            assert!(at(Vec3::new(reach + 0.1, 1.0, 0.0), &client, target).is_none(), "{}", row.id);
        }
    }

    #[test]
    fn the_bar_turns_at_ninety_and_forty_percent() {
        assert_eq!(bar_color(0.9), Color::WHITE);
        assert_eq!(bar_color(0.89), bar_color(0.4));
        assert_ne!(bar_color(0.39), bar_color(0.4));
    }
}
