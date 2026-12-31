//! Pure-Bevy 100-player networking & spatial replication plugin.

pub mod gs;
pub mod wallet;
pub mod interest;
mod inventory;
pub mod protocol;
mod structure_pages;
pub mod transport;

use bevy::prelude::*;

use self::gs::{
    Client2Gs, ServerMgr, poll_client_gs_system, step_global_server_system,
    sync_server_mgr_system,
};
use self::protocol::TICK_HZ;
use self::transport::{NetClientState, step_embedded_server_system};
use crate::config::{GameConfigs, LocalizationDb, PlayerSessionPrefs};

/// Registers `FixedUpdate` GlobalServer/BattleServer stepping and client UDP polling.
pub struct BevyNetPlugin;

impl Plugin for BevyNetPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .init_resource::<ServerMgr>()
            .init_resource::<Client2Gs>()
            .init_resource::<NetClientState>()
            .add_systems(Update, sync_server_mgr_system)
            .add_systems(
                FixedUpdate,
                (
                    step_global_server_system,
                    poll_client_gs_system,
                    step_embedded_server_system,
                    poll_client_transport_system,
                )
                    .chain(),
            );
    }
}

fn poll_client_transport_system(
    mut client: ResMut<NetClientState>,
    prefs: Res<PlayerSessionPrefs>,
    configs: Res<GameConfigs>,
    l10n: Res<LocalizationDb>,
) {
    let ver = if configs.version.str_v.is_empty() {
        "3.14.0.0"
    } else {
        configs.version.str_v.as_str()
    };
    client.poll_receive(&prefs.account_name, ver, l10n.selected_lang_index);
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use bevy::time::{TimePlugin, TimeUpdateStrategy};

    use super::protocol::MAX_PLAYERS;
    use super::transport::{ClientLinkPhase, NetClientState, NetServerHandle};
    use super::*;

    /// Stands node 1 as a tree within a swing of `pid` along +Z.
    fn tree_ahead(world: &mut transport::ServerWorld, pid: u16) {
        let kind = crate::world_physics::ResourceNodeKind::PineTree;
        let pos = world.players[&pid].pos + Vec3::Z * 1.5;
        let node = world.nodes.iter_mut().find(|node| node.id == 1).unwrap();
        (node.kind, node.pos, node.hp, node.max_hp) = (kind, pos, kind.max_hp(), kind.max_hp());
        world.nodes.reindex();
    }

    /// A tree of the map has an id past the first page of destroyed nodes.
    #[test]
    fn a_felled_map_tree_and_its_return_reach_the_client() {
        let server = NetServerHandle::bind("127.0.0.1:0", "Trees").expect("loopback server must bind");
        let addr = server.local_addr();
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(FixedUpdate, (step_embedded_server_system, poll_client_transport_system).chain());
        app.world_mut().resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "Woodcutter", 0)
            .expect("client must connect");
        for _ in 0..16 {
            app.update();
        }
        let id = app.world().resource::<NetServerHandle>().world.nodes.iter().rev()
            .find(|node| node.kind.is_scene())
            .expect("the map has trees of its own")
            .id;
        assert!(id > 2040, "{id}");
        let set_hp = |app: &mut App, hp: u16| {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            let node = world.nodes.iter_mut().find(|node| node.id == id).unwrap();
            (node.hp, node.respawn_secs) = (hp, if hp == 0 { 600.0 } else { 0.0 });
            for _ in 0..10 {
                app.update();
            }
        };
        let known = |app: &App| app.world().resource::<NetClientState>().damaged_node_hps.get(&id).copied();
        set_hp(&mut app, 0);
        assert_eq!(known(&app), Some(0));
        set_hp(&mut app, crate::world_physics::ResourceNodeKind::PineTree.max_hp());
        assert_eq!(known(&app), None);
    }

    /// A base of several hundred pieces reaches the client whole, and the far ones can be
    /// upgraded and demolished like the near ones.
    #[test]
    fn a_far_piece_of_a_big_base_is_known_upgraded_and_demolished() {
        use crate::world_physics::{BuildPieceKind, ReplicatedStructure};
        let server = NetServerHandle::bind("127.0.0.1:0", "Big base").expect("loopback server must bind");
        let addr = server.local_addr();
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(FixedUpdate, (step_embedded_server_system, poll_client_transport_system).chain());
        app.world_mut().resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "Mason", 0)
            .expect("client must connect");
        let run = |app: &mut App| {
            for _ in 0..10 {
                app.update();
            }
        };
        run(&mut app);
        let pid = app.world().resource::<NetClientState>().local_player_id.expect("joined");
        let at = {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            let at = world.players[&pid].pos;
            // 600 pieces in rows of 30, so the last is over 100 m away.
            world.structures = (0..600)
                .map(|i| ReplicatedStructure {
                    id: 1000 + i,
                    owner_id: pid,
                    kind: BuildPieceKind::Foundation,
                    tier: 1,
                    pos: at + Vec3::new((i % 30) as f32 * 4.0, -2.0, (i / 30) as f32 * 4.0),
                    rot_steps: 0,
                    hp: 100,
                    max_hp: 100,
                    is_open: false,
                })
                .collect();
            let player = world.players.get_mut(&pid).unwrap();
            for item in [crate::sim::WOOD_ITEM_ID, crate::sim::STONE_ITEM_ID] {
                player.inventory.add(&world.craft_catalog, item, 5000).unwrap();
            }
            world.world_rev = world.world_rev.wrapping_add(1);
            at
        };
        run(&mut app);
        let far = 1000 + 599;
        let client = app.world().resource::<NetClientState>();
        assert_eq!(client.structures.len(), 600);
        assert!(client.structures[&far].pos.distance(at) > 100.0);
        // Its owner walks there and works on it, as on any other piece.
        let there = client.structures[&far].pos + Vec3::Y * 2.0;
        let rev = client.structures_rev;
        for op in [crate::net::protocol::OP_UPGRADE_BUILD, crate::net::protocol::OP_DEMOLISH_BUILD] {
            app.world_mut().resource_mut::<NetServerHandle>().world.players.get_mut(&pid).unwrap().pos = there;
            app.world_mut().resource_mut::<NetClientState>().send_world_op(op, far, 0, 0, there);
            run(&mut app);
            let client = app.world().resource::<NetClientState>();
            match op {
                crate::net::protocol::OP_UPGRADE_BUILD => assert_eq!(client.structures[&far].tier, 2),
                _ => assert!(!client.structures.contains_key(&far) && client.structures.len() == 599),
            }
        }
        assert!(app.world().resource::<NetClientState>().structures_rev > rev);
    }

    /// Plants travel in pages of their own, so no number of buildings crowds them out.
    #[test]
    fn a_full_garden_and_its_growth_reach_the_client_past_a_full_base() {
        let server = NetServerHandle::bind("127.0.0.1:0", "Gardens").expect("loopback server must bind");
        let addr = server.local_addr();
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(FixedUpdate, (step_embedded_server_system, poll_client_transport_system).chain());
        app.world_mut().resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "Gardener", 0)
            .expect("client must connect");
        for _ in 0..16 {
            app.update();
        }
        let pid = app.world().resource::<NetClientState>().local_player_id.expect("joined");
        {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            let pos = world.players[&pid].pos;
            world.structures = (0..40)
                .map(|i| crate::world_physics::ReplicatedStructure {
                    id: 1000 + i,
                    owner_id: pid,
                    kind: crate::world_physics::BuildPieceKind::Foundation,
                    tier: 1,
                    pos: pos + Vec3::X * (i as f32 * 4.0),
                    rot_steps: 0,
                    hp: 100,
                    max_hp: 100,
                    is_open: false,
                })
                .collect();
            world.plants = (0..crate::sim::planting::MAX_PLANTS_PER_ACCOUNT as u32)
                .map(|i| crate::sim::planting::ServerPlant {
                    id: 5000 + i,
                    account: "Gardener".to_owned(),
                    row: 102,
                    pos: pos + Vec3::new(i as f32, 0.0, 30.0),
                    grow_secs: 600.0,
                })
                .collect();
            world.world_rev = world.world_rev.wrapping_add(1);
        }
        let mut seen = |grow: Option<f32>| {
            if let Some(grow) = grow {
                app.world_mut().resource_mut::<NetServerHandle>().world.plants[0].grow_secs = grow;
            }
            for _ in 0..10 {
                app.update();
            }
            let client = app.world().resource::<NetClientState>();
            (client.structures.len(), client.plants.values().map(|p| (p.row, p.owner_id, p.grow_secs)).collect::<Vec<_>>())
        };
        let (pieces, plants) = seen(None);
        assert_eq!((pieces, plants.len()), (40, 50));
        assert!(plants.iter().all(|&(row, owner, grow)| (row, owner) == (102, pid) && (598..=600).contains(&grow)));
        // One of them ripens: more than a page, so all the pages of the change arrive.
        let ripe = seen(Some(0.0)).1;
        assert_eq!((ripe.len(), ripe.iter().filter(|plant| plant.2 == 0).count()), (50, 1));
        app.world_mut().resource_mut::<NetServerHandle>().world.plants.clear();
        for _ in 0..10 {
            app.update();
        }
        assert!(app.world().resource::<NetClientState>().plants.is_empty());
    }

    /// The client keeps the plain node down and draws the super ore in its place.
    #[test]
    fn a_super_ore_reaches_the_client_in_place_of_its_node() {
        use crate::world_physics::ResourceNodeKind;
        let server = NetServerHandle::bind("127.0.0.1:0", "Ores").expect("loopback server must bind");
        let addr = server.local_addr();
        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(FixedUpdate, (step_embedded_server_system, poll_client_transport_system).chain());
        app.world_mut().resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "Prospector", 0)
            .expect("client must connect");
        for _ in 0..16 {
            app.update();
        }
        let (id, kind) = app.world().resource::<NetServerHandle>().world.nodes.iter()
            .find_map(|node| Some((node.id, node.kind.super_ore()?)))
            .expect("the map has ore");
        let set = |app: &mut App, kind: ResourceNodeKind, hp: u16| {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            let node = world.nodes.iter_mut().find(|node| node.id == id).unwrap();
            (node.kind, node.max_hp, node.hp) = (kind, kind.max_hp(), hp);
            world.world_rev = world.world_rev.wrapping_add(1);
            for _ in 0..10 {
                app.update();
            }
            let client = app.world().resource::<NetClientState>();
            (client.damaged_node_hps.get(&id).copied(), client.super_ores.get(&id).map(|node| (node.kind, node.hp)))
        };
        // Every one of more than a page of them is drawn.
        {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            for node in world.nodes.iter_mut().filter(|node| node.kind.super_ore().is_some()).take(40) {
                let kind = node.kind.super_ore().unwrap();
                (node.kind, node.max_hp, node.hp) = (kind, kind.max_hp(), kind.max_hp());
            }
            world.world_rev = world.world_rev.wrapping_add(1);
        }
        for _ in 0..10 {
            app.update();
        }
        assert_eq!(app.world().resource::<NetClientState>().super_ores.len(), 40);
        // Damaged, so that its HP does not stand it up again.
        assert_eq!(set(&mut app, kind, kind.max_hp() - 1), (Some(0), Some((kind, kind.max_hp() - 1))));
        // One node answers to the id, for the aimed node's name and HP bar.
        let nodes = app.world().resource::<NetServerHandle>().world.nodes.iter();
        let served = app.world().resource::<NetClientState>().nodes_as_served(nodes);
        let under_id: Vec<_> = served.iter().filter(|node| node.id == id).map(|node| (node.kind, node.hp)).collect();
        assert_eq!(under_id, [(kind, kind.max_hp() - 1)]);
        assert_eq!(set(&mut app, kind, 0), (Some(0), None));
        assert_eq!(set(&mut app, kind.base_ore(), kind.base_ore().max_hp()), (None, None));
    }

    #[test]
    fn enforces_100_player_server_capacity_and_loopback_handshake() {
        let server = NetServerHandle::bind("127.0.0.1:0", "LoopbackTest100")
            .expect("loopback server must bind cleanly");
        let addr = server.local_addr();

        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(
                FixedUpdate,
                (step_embedded_server_system, poll_client_transport_system).chain(),
            );

        // Initiate real UDP connection from client -> local loopback server.
        app.world_mut()
            .resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "Andlua", 8)
            .expect("client connect socket must bind cleanly");

        // Step deterministically (no sleep!) until Welcome & first WorldSnapshot arrive.
        for _ in 0..16 {
            app.update();
            if app.world().resource::<NetClientState>().phase == ClientLinkPhase::Connected
                && app
                    .world()
                    .resource::<NetClientState>()
                    .local_player_state()
                    .is_some()
            {
                break;
            }
        }

        {
            let client = app.world().resource::<NetClientState>();
            assert_eq!(client.phase, ClientLinkPhase::Connected);
            assert_eq!(client.local_player_id, Some(1));
            assert!(client.local_player_state().is_some());
        }

        // Fill remaining 99 slots on ServerWorld and verify 101st real human client is rejected.
        let mut world = app.world_mut().resource_mut::<NetServerHandle>();
        for i in 2..=MAX_PLAYERS {
            let fake_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 30000 + i as u16);
            assert!(
                world
                    .world
                    .accept_or_reject_client(fake_peer, format!("Peer_{i}"))
                    .is_ok(),
                "slot {i} within MAX_PLAYERS=100 must succeed"
            );
        }
        assert_eq!(world.world.active_count(), MAX_PLAYERS);

        let overflow_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41001);
        assert_eq!(
            world
                .world
                .accept_or_reject_client(overflow_peer, "Overflow".to_owned()),
            Err("server_full_100")
        );
    }

    #[test]
    fn replicates_100_player_stress_bots_via_interest_grid_over_udp() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Stress100")
            .expect("stress test server must bind");
        server.world.set_stress_bots_enabled(true);
        assert_eq!(server.world.active_count(), MAX_PLAYERS);
        let addr = server.local_addr();

        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(
                FixedUpdate,
                (step_embedded_server_system, poll_client_transport_system).chain(),
            );

        app.world_mut()
            .resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "StressViewer", 0)
            .expect("client connect must bind");

        for _ in 0..16 {
            app.update();
            let client = app.world().resource::<NetClientState>();
            if client.phase == ClientLinkPhase::Connected && client.visible_peers.len() > 1 {
                break;
            }
        }

        let client = app.world().resource::<NetClientState>();
        assert_eq!(client.phase, ClientLinkPhase::Connected);
        assert_eq!(client.total_online, MAX_PLAYERS as u8);
        assert!(
            client.visible_peers.len() > 1
                && client.visible_peers.len() <= super::protocol::MAX_SNAPSHOT_PEERS,
            "expected MTU-bounded AOI peers (1..={}), got {}",
            super::protocol::MAX_SNAPSHOT_PEERS,
            client.visible_peers.len()
        );
    }

    #[test]
    fn replicates_building_upgrade_door_and_harvest_over_udp() {
        let server = NetServerHandle::bind("127.0.0.1:0", "Phase3Loopback")
            .expect("phase3 test server must bind");
        let addr = server.local_addr();

        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(
                FixedUpdate,
                (step_embedded_server_system, poll_client_transport_system).chain(),
            );

        app.world_mut()
            .resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "BuilderOne", 0)
            .expect("client must connect");

        for _ in 0..16 {
            app.update();
            if app.world().resource::<NetClientState>().phase == ClientLinkPhase::Connected {
                break;
            }
        }
        assert_eq!(
            app.world().resource::<NetClientState>().phase,
            ClientLinkPhase::Connected
        );

        // Place Foundation -> wait for WorldStateSync -> Upgrade Lv.2 -> Place Door -> Toggle Door!
        let at = app.world().resource::<NetServerHandle>().world.players.values().next().unwrap().pos;
        // The door needs a doorframe to stand in.
        {
            let world = &mut app.world_mut().resource_mut::<NetServerHandle>().world;
            let owner = *world.players.keys().next().unwrap();
            let kind = crate::world_physics::BuildPieceKind::DoorFrame;
            world.structures.push(crate::world_physics::ReplicatedStructure {
                id: 9000,
                owner_id: owner,
                ..crate::world_physics::ReplicatedStructure::shape(kind, at + Vec3::Z * 3.0, 0)
            });
        }
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_place_build(crate::world_physics::BuildPieceKind::Foundation, 1, at + Vec3::new(5.0, -1.25, 0.0));
            client.send_place_build(crate::world_physics::BuildPieceKind::Door, 0, at + Vec3::Z * 3.0);
        }
        for _ in 0..10 {
            app.update();
        }

        let (found_id, door_id) = {
            let client = app.world().resource::<NetClientState>();
            assert_eq!(client.structures.len(), 3);
            assert!(client.wood < 120, "wood cost must be deducted server-side");
            let found = client
                .structures
                .values()
                .find(|s| s.kind == crate::world_physics::BuildPieceKind::Foundation)
                .unwrap()
                .id;
            let door = client
                .structures
                .values()
                .find(|s| s.kind == crate::world_physics::BuildPieceKind::Door)
                .unwrap()
                .id;
            (found, door)
        };

        // A lv2 foundation takes 300 stone (cfg.BuildPart 24001); the starter inventory has 60.
        app.world_mut().resource_mut::<NetServerHandle>().world.gm_grant_local_item(50006, 300);
        let pid = app.world().resource::<NetClientState>().local_player_id.unwrap();
        tree_ahead(&mut app.world_mut().resource_mut::<NetServerHandle>().world, pid);
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_world_op(protocol::OP_UPGRADE_BUILD, found_id, 0, 0, Vec3::ZERO);
            client.send_world_op(protocol::OP_TOGGLE_DOOR, door_id, 0, 0, Vec3::ZERO);
            client.send_world_op(protocol::OP_MELEE_SWING, 0, 0, 0, Vec3::Z);
        }
        for _ in 0..10 {
            app.update();
        }

        let client = app.world().resource::<NetClientState>();
        assert_eq!(client.structures.get(&found_id).unwrap().tier, 2);
        assert!(client.structures.get(&door_id).unwrap().is_open);
        assert!(client.damaged_node_hps.contains_key(&1));
        assert!(
            !client.enemies.is_empty(),
            "Phase 4 enemies must replicate in WorldStateSync"
        );
        assert!(client.loot_drops.is_empty(), "no supplies lie at the spawn");

        // Place Auto Turret! It takes its item (cfg.BuildPart 504101).
        app.world_mut().resource_mut::<NetServerHandle>().world.gm_grant_local_item(26038, 1);
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_place_build(
                crate::world_physics::BuildPieceKind::Turret,
                0,
                at - Vec3::X * 4.0,
            );
        }
        for _ in 0..10 {
            app.update();
        }
        let client = app.world().resource::<NetClientState>();
        assert!(
            client
                .structures
                .values()
                .any(|s| s.kind == crate::world_physics::BuildPieceKind::Turret),
            "Placed Auto Turret must replicate cleanly"
        );
    }

    #[test]
    fn replicates_phase5_power_grid_and_vehicle_driving_over_udp() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "Phase5Loopback")
            .expect("phase5 test server must bind");
        server.world.park_test_vehicles();
        let addr = server.local_addr();

        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(
                FixedUpdate,
                (step_embedded_server_system, poll_client_transport_system).chain(),
            );

        app.world_mut()
            .resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "EngineerOne", 0)
            .expect("client must connect");

        for _ in 0..16 {
            app.update();
            let c = app.world().resource::<NetClientState>();
            if c.phase == ClientLinkPhase::Connected && c.local_player_state().is_some() {
                break;
            }
        }

        // Place Generator + ElectricTurret near spawn -> verify grid power > 0 and structures replicate.
        let v_pos = {
            let client = app.world().resource::<NetClientState>();
            let jeep = client
                .vehicles
                .values()
                .find(|v| v.kind == crate::world_physics::VehicleKind::OffroadJeep)
                .expect("the parked jeep must replicate in WorldStateSync");
            jeep.pos
        };
        let at = app.world().resource::<NetServerHandle>().world.players.values().next().unwrap().pos;
        // Each takes its item (cfg.BuildPart 26040 and 27650).
        for item_id in [26040, 27650] {
            app.world_mut().resource_mut::<NetServerHandle>().world.gm_grant_local_item(item_id, 1);
        }
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_place_build(
                crate::world_physics::BuildPieceKind::Generator,
                0,
                at + Vec3::X * 5.0,
            );
            client.send_place_build(
                crate::world_physics::BuildPieceKind::ElectricTurret,
                0,
                at + Vec3::X * 8.0,
            );
        }
        for _ in 0..12 {
            app.update();
        }
        {
            let client = app.world().resource::<NetClientState>();
            assert!(
                client.base_power_pct > 0,
                "Active Generator must report base_power_pct > 0"
            );
            assert!(
                client
                    .structures
                    .values()
                    .any(|s| s.kind == crate::world_physics::BuildPieceKind::ElectricTurret),
                "ElectricTurret must replicate over UDP"
            );
        }

        // Move server player next to jeep and board via OP_ENTER_EXIT_VEHICLE + drive forward.
        let jeep_id = {
            let mut srv = app.world_mut().resource_mut::<NetServerHandle>();
            let j_id = srv
                .world
                .vehicles
                .iter()
                .find(|v| v.kind == crate::world_physics::VehicleKind::OffroadJeep)
                .unwrap()
                .id;
            let start_p = srv.world.players.get_mut(&1).expect("player 1 must exist");
            start_p.pos = v_pos + Vec3::new(1.5, 0.0, 0.0);
            j_id
        };
        let pos_before = {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_world_op(
                protocol::OP_ENTER_EXIT_VEHICLE,
                u32::from(jeep_id),
                0,
                0,
                Vec3::ZERO,
            );
            v_pos
        };
        for _ in 0..8 {
            app.update();
        }
        for _ in 0..24 {
            app.world_mut()
                .resource_mut::<NetClientState>()
                .send_input([0.0, 1.0], 0.55, 0, 0);
            app.update();
        }

        let client = app.world().resource::<NetClientState>();
        let rep_jeep = client.vehicles.get(&jeep_id).expect("jeep replicated");
        assert_eq!(rep_jeep.driver_id, 1, "local player must own driver seat");
        assert!(rep_jeep.forward_speed() > 0.5, "moving jeep must replicate its velocity");
        assert!(
            rep_jeep.pos.distance(pos_before) > 2.5,
            "jeep must drive forward over UDP, moved {}",
            rep_jeep.pos.distance(pos_before)
        );

        // Save/restore roundtrip verification on ServerWorld
        let srv = app.world().resource::<NetServerHandle>();
        let snapshot = srv.world.export_saved_base(1);
        assert_eq!(snapshot.structures.len(), 2);
        let mut fresh = super::transport::ServerWorld::new("Fresh");
        fresh
            .import_saved_base(&snapshot)
            .expect("restore saved base");
        assert_eq!(fresh.structures.len(), 2);
    }

    #[test]
    fn e2e_100_player_udp_combat_vehicles_chat_and_lobby_services() {
        let mut server = NetServerHandle::bind("127.0.0.1:0", "MasterE2E100")
            .expect("master e2e server must bind");
        server.world.set_stress_bots_enabled(true);
        server.world.park_test_vehicles();
        assert_eq!(server.world.active_count(), MAX_PLAYERS);
        let addr = server.local_addr();

        let gs = super::gs::GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Lite_review".to_owned(),
            &GameConfigs::default(),
            addr.port(),
        )
        .expect("gs bind");
        let gs_addr = gs.local_addr;

        let mut app = App::new();
        app.add_plugins(TimePlugin)
            .insert_resource(Time::<Fixed>::from_hz(TICK_HZ))
            .insert_resource(TimeUpdateStrategy::FixedTimesteps(1))
            .insert_resource(server)
            .insert_resource(gs)
            .init_resource::<Client2Gs>()
            .init_resource::<NetClientState>()
            .init_resource::<PlayerSessionPrefs>()
            .init_resource::<GameConfigs>()
            .init_resource::<LocalizationDb>()
            .add_systems(
                FixedUpdate,
                (
                    step_global_server_system,
                    poll_client_gs_system,
                    step_embedded_server_system,
                    poll_client_transport_system,
                )
                    .chain(),
            );

        app.world_mut()
            .resource_mut::<Client2Gs>()
            .connect_direct_addr(
                gs_addr,
                167,
                "Lite_review".to_owned(),
                "3.14.0.0",
                "CommanderUA",
                8,
            )
            .expect("gs client connect must bind");

        app.world_mut()
            .resource_mut::<NetClientState>()
            .connect(addr, "3.14.0.0", "CommanderUA", 8)
            .expect("client connect must bind");

        for _ in 0..16 {
            app.update();
            let c = app.world().resource::<NetClientState>();
            let gs_c = app.world().resource::<Client2Gs>();
            if c.phase == ClientLinkPhase::Connected
                && gs_c.connected
                && c.local_player_state().is_some()
                && !c.vehicles.is_empty()
                && !c.enemies.is_empty()
            {
                break;
            }
        }

        // Verify 100/100 capacity + 101st rejection once a human takes the 100th slot.
        {
            let mut srv = app.world_mut().resource_mut::<NetServerHandle>();
            for bot_id in srv
                .world
                .players
                .iter()
                .filter(|(_, p)| p.is_bot)
                .map(|(&id, _)| id)
                .collect::<Vec<_>>()
            {
                let bot = srv.world.players.get_mut(&bot_id).unwrap();
                bot.is_bot = false;
            }
            assert_eq!(srv.world.active_count(), MAX_PLAYERS);
            let overflow = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 42999);
            assert_eq!(
                srv.world.accept_or_reject_client(overflow, "Extra".into()),
                Err("server_full_100")
            );
        }

        // Phase 1 & 2: Building + rotate + upgrade + repair + Bosses/Vehicles over UDP.
        let at = {
            let id = app.world().resource::<NetClientState>().local_player_id.unwrap();
            app.world().resource::<NetServerHandle>().world.players[&id].pos
        };
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            client.send_place_build(
                crate::world_physics::BuildPieceKind::Foundation,
                0,
                at + Vec3::new(0.0, -2.0, -5.0),
            );
            // Phase 3: Crouch + Aim + Gun flags + Reload + SpendAmmo + HitEnemy.
            client.send_input(
                [0.0, 0.5],
                0.75,
                protocol::BTN_CROUCH | protocol::BTN_AIM | protocol::BTN_HAS_GUN,
                52001,
            );
            client.send_world_op(protocol::OP_RELOAD_WEAPON, 0, 0, 0, Vec3::ZERO);
            client.send_world_op(protocol::OP_SPEND_AMMO, 0, 0, 0, Vec3::ZERO);
            let enemy_id = client.enemies.keys().next().copied().unwrap_or(1);
            client.send_world_op(protocol::OP_HIT_ENEMY, u32::from(enemy_id), 0, 24, Vec3::ZERO);
            // Phase 4: Real UDP Chat (BS) + LobbySync operations (GS).
            client.send_chat(0, "100P Squad Ready!");
        }
        {
            let mut client_gs = app.world_mut().resource_mut::<Client2Gs>();
            client_gs.send_lobby_op(protocol::LOBBY_OP_SHOP_BUY, 5, 100, "BuyItem");
        }
        for _ in 0..8 {
            app.update();
        }
        // The lv2 foundation upgrade below takes 300 stone.
        app.world_mut().resource_mut::<NetServerHandle>().world.gm_grant_local_item(50006, 300);
        {
            let mut client = app.world_mut().resource_mut::<NetClientState>();
            assert!(
                client.structures.len() == 1,
                "placed foundation must replicate"
            );
            let bid = *client.structures.keys().next().unwrap();
            client.send_world_op(protocol::OP_ROTATE_BUILD, bid, 0, 0, Vec3::ZERO);
            client.send_world_op(protocol::OP_UPGRADE_BUILD, bid, 0, 0, Vec3::ZERO);
            client.send_world_op(protocol::OP_REPAIR_BUILD, bid, 0, 0, Vec3::ZERO);
        }
        {
            let mut client_gs = app.world_mut().resource_mut::<Client2Gs>();
            client_gs.send_lobby_op(protocol::LOBBY_OP_CLAIM_ACHIEVEMENT, 1, 0, "");
            client_gs.send_lobby_op(protocol::LOBBY_OP_UPGRADE_TALENT, 101, 2, "");
            client_gs.send_lobby_op(protocol::LOBBY_OP_CREATE_OR_JOIN_LEGION, 1, 0, "Vanguard");
            client_gs.send_lobby_op(protocol::LOBBY_OP_QUERY_LEADERBOARD, 0, 0, "");
        }
        for _ in 0..8 {
            app.update();
        }

        let client = app.world().resource::<NetClientState>();
        let client_gs = app.world().resource::<Client2Gs>();
        assert_eq!(client.total_online, MAX_PLAYERS as u8);
        assert!(client.structures.values().any(|s| s.tier >= 2));
        assert!(client.vehicles.len() <= protocol::MAX_SYNC_VEHICLES && !client.vehicles.is_empty());
        assert!(client.enemies.len() <= protocol::MAX_SYNC_ENEMIES && !client.enemies.is_empty());
        let local_st = client.local_player_state().unwrap();
        assert_ne!(
            local_st.flags & protocol::NetPlayerState::FLAG_CROUCH,
            0,
            "crouch wire flag must replicate"
        );
        assert_ne!(
            local_st.flags & protocol::NetPlayerState::FLAG_AIMING,
            0,
            "aim wire flag must replicate"
        );
        assert_ne!(
            local_st.flags & protocol::NetPlayerState::FLAG_HAS_GUN,
            0,
            "gun wire flag must replicate"
        );
        assert!(
            client
                .chat_messages
                .iter()
                .any(|(_, _, s, t)| s == "CommanderUA" && t == "100P Squad Ready!"),
            "chat broadcast over UDP failed: {:?}",
            client.chat_messages
        );
        assert!(
            client_gs
                .last_lobby_response
                .as_ref()
                .is_some_and(|(op, _, ok, msg)| {
                    *op == protocol::LOBBY_OP_QUERY_LEADERBOARD
                        && *ok
                        && msg.contains("CommanderUA")
                }),
            "GS last_lobby_response unexpected: {:?}",
            client_gs.last_lobby_response
        );
    }

    #[test]
    fn both_servers_answer_a_version_8_datagram_with_a_version_8_reject() {
        let mut bs = NetServerHandle::bind("127.0.0.1:0", "BS version").expect("bs bind");
        let mut gs = gs::GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Version test".to_owned(),
            &GameConfigs::default(),
            bs.local_addr().port(),
        )
        .expect("gs bind");
        let mut hello = protocol::encode_packet(&protocol::PacketEnvelope {
            seq: 1,
            kind: protocol::PacketKind::Hello {
                client_version: "3.14.0.0".to_owned(),
                account_name: "Old".to_owned(),
                desired_lang: 0,
            },
        });
        hello[4..6].copy_from_slice(&8_u16.to_le_bytes());
        for server in [bs.local_addr(), gs.local_addr] {
            let old = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            old.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
            old.send_to(&hello, server).unwrap();
            bs.poll_and_step(1.0 / 30.0);
            gs.poll_and_step();
            let mut reply = [0_u8; 512];
            let (length, _) = old.recv_from(&mut reply).expect("a reply");
            assert_eq!(reply[4..6], 8_u16.to_le_bytes());
            assert_eq!(reply[10], 3, "Reject");
            assert!(String::from_utf8_lossy(&reply[..length]).contains("protocol_version_mismatch"));
        }
        assert_eq!(bs.world.active_count(), 0);
    }

    #[test]
    fn e2e_gs_to_bs_handoff_realm_filter_and_mode_rules() {
        let cfg_dir = crate::config::resolve_assets_root().join("config");
        let bundle = crate::config::load_small_configs_from_dir(&cfg_dir);
        let mut configs = GameConfigs::default();
        crate::config::apply_small_config_bundle(&mut configs, None, bundle);

        let mut pve_bs =
            NetServerHandle::bind("127.0.0.1:0", "BS PVE Test").expect("pve bs bind");
        pve_bs
            .world
            .configure_battle_rules(gs::BattleModeRules::from_mode(2, Some(&configs)));
        let pve_addr = pve_bs.local_addr();

        let mut frenzy_bs =
            NetServerHandle::bind("127.0.0.1:0", "BS Frenzy Test").expect("frenzy bs bind");
        frenzy_bs
            .world
            .configure_battle_rules(gs::BattleModeRules::from_mode(6, Some(&configs)));
        let frenzy_addr = frenzy_bs.local_addr();

        let mut gs = gs::GlobalServerHandle::bind(
            "127.0.0.1:0",
            167,
            "Lite_review".to_owned(),
            &configs,
            pve_addr.port(),
        )
        .expect("gs bind");
        for bs_entry in &mut gs.bs_catalog {
            if bs_entry.mode == 2 {
                bs_entry.port = pve_addr.port();
            } else if bs_entry.mode == 6 {
                bs_entry.port = frenzy_addr.port();
            }
        }
        let gs_addr = gs.local_addr;

        // 1. Cross-realm packets must be rejected by both GS and BS.
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        probe.set_nonblocking(true).unwrap();
        let bad_for_gs = protocol::encode_packet(&protocol::PacketEnvelope {
            seq: 1,
            kind: protocol::PacketKind::InputCmd {
                tick: 1,
                move_xz: [0.0, 1.0],
                yaw: 0.0,
                buttons: 0,
                held_item_id: 0,
            },
        });
        probe.send_to(&bad_for_gs, gs_addr).unwrap();
        gs.poll_and_step();
        assert_eq!(gs.rejected_realm_packets, 1);

        let bad_for_bs = protocol::encode_packet(&protocol::PacketEnvelope {
            seq: 2,
            kind: protocol::PacketKind::RequestBsDirectory {
                region_id: 0,
                mode: 0,
                war_type: 1,
                competition: false,
                page: 1,
                page_size: 6,
                search: String::new(),
            },
        });
        probe.send_to(&bad_for_bs, pve_addr).unwrap();
        pve_bs.poll_and_step(1.0 / 30.0);
        assert_eq!(pve_bs.world.rejected_realm_packets, 1);

        // Drain both rejection responses on probe socket.
        let mut buf = [0u8; 512];
        let mut reasons = Vec::new();
        while let Ok((n, _)) = probe.recv_from(&mut buf) {
            if let Ok(env) = protocol::decode_packet(&buf[..n])
                && let protocol::PacketKind::Reject { reason } = env.kind
            {
                reasons.push(reason);
            }
        }
        assert!(reasons.contains(&"realm_filter_gs_only".to_owned()));
        assert!(reasons.contains(&"realm_filter_bs_only".to_owned()));

        // 2. Client2Gs directory + RequestBsHandoff -> PVE BS BsSessionLogin & rules check.
        let mut client_gs = Client2Gs::default();
        client_gs
            .connect_direct_addr(
                gs_addr,
                167,
                "Lite_review".to_owned(),
                "3.14.0.0",
                "Commander_UA",
                0,
            )
            .unwrap();
        for _ in 0..4 {
            gs.poll_and_step();
            client_gs.poll_receive();
        }
        client_gs.request_bs_directory(0, 2, 1, false, 1, "");
        for _ in 0..4 {
            gs.poll_and_step();
            client_gs.poll_receive();
        }
        let pve_bs_id = client_gs
            .bs_directory_page
            .iter()
            .find(|b| b.mode == 2)
            .expect("PVE BS row")
            .bs_id;
        let mut profile = crate::config::PlayerProfileSave {
            role_name: "Commander_UA".to_owned(),
            ..Default::default()
        };
        profile.lobby_meta.talent_physique_lv = 4;
        client_gs.request_bs_handoff(pve_bs_id, &profile);
        for _ in 0..4 {
            gs.poll_and_step();
            client_gs.poll_receive();
        }
        let ticket = client_gs.take_pending_bs_handoff().expect("PVE handoff ticket");
        assert_eq!(ticket.game_mode, 2);
        assert_eq!(ticket.role_name, "Commander_UA");

        // Join PVE BattleServer and verify handoff metadata + PvP block + 2x harvest!
        let mut client_bs = NetClientState::default();
        client_bs.active_rules = gs::BattleModeRules::from_mode(2, Some(&configs));
        client_bs
            .connect(pve_addr, "3.14.0.0", &ticket.account_name, 0)
            .unwrap();
        let mut victim_sock = NetClientState::default();
        victim_sock.connect(pve_addr, "3.14.0.0", "Victim", 0).unwrap();
        for _ in 0..6 {
            pve_bs.poll_and_step(1.0 / 30.0);
            client_bs.poll_receive(&ticket.account_name, "3.14.0.0", 0);
            victim_sock.poll_receive("Victim", "3.14.0.0", 0);
        }
        // Deliver real BsSessionLogin(ticket) over UDP socket from client_bs -> pve_bs!
        client_bs.send_kind(protocol::PacketKind::BsSessionLogin(ticket));
        let victim_id = victim_sock.local_player_id.unwrap();
        client_bs.send_world_op(protocol::OP_HIT_PLAYER, u32::from(victim_id), 0, 50, Vec3::ZERO);
        for _ in 0..6 {
            pve_bs.poll_and_step(1.0 / 30.0);
            client_bs.poll_receive("Commander_UA", "3.14.0.0", 0);
            victim_sock.poll_receive("Victim", "3.14.0.0", 0);
        }
        // Verify PVE mode blocks PvP damage AND UDP BsSessionLogin scaled max_hp to 130!
        assert_eq!(
            pve_bs.world.players[&victim_id].hp, 100,
            "PVE mode must block PvP player damage"
        );
        let p = pve_bs
            .world
            .players
            .values()
            .find(|p| p.role_name == "Commander_UA")
            .expect("UDP BsSessionLogin must populate role_name on BattleServer player");
        assert_eq!(p.max_hp, 130, "physique lv 4 must scale BS max HP to 130");

        // Compare Frenzy (mode 6): 3x harvest + PvP damage enabled!
        let f1: SocketAddr = "127.0.0.1:41201".parse().unwrap();
        let f2: SocketAddr = "127.0.0.1:41202".parse().unwrap();
        let f1_id = frenzy_bs
            .world
            .accept_or_reject_client(f1, "Attacker".into())
            .unwrap();
        let f2_id = frenzy_bs
            .world
            .accept_or_reject_client(f2, "Target".into())
            .unwrap();
        let wood_before = frenzy_bs.world.players[&f1_id].wood();
        tree_ahead(&mut frenzy_bs.world, f1_id);
        frenzy_bs
            .world
            .apply_world_op(&f1, protocol::OP_MELEE_SWING, 0, 0, 0, Vec3::Z.into());
        let wood_after = frenzy_bs.world.players[&f1_id].wood();
        let frenzy_gain = wood_after - wood_before;
        assert_eq!(frenzy_gain, 40 * 3, "Frenzy mode must yield 3x wood per swing");

        let victim_pos = frenzy_bs.world.players[&f2_id].pos;
        {
            let attacker = frenzy_bs.world.players.get_mut(&f1_id).unwrap();
            attacker.has_gun = true;
            attacker.held_item_id = 52211;
        }
        frenzy_bs.world.apply_world_op(
            &f1,
            protocol::OP_SPEND_AMMO,
            52211,
            0,
            0,
            victim_pos.into(),
        );
        let cfg_dir = crate::config::resolve_assets_root().join("config");
        let gun_stats = crate::gun_stats::GunStatsTable::load_from_config_dir(&cfg_dir).unwrap();
        let consts = crate::combat_consts::CombatConsts::load_from_config_dir(&cfg_dir).unwrap();
        let akm = gun_stats.get(52211).unwrap();
        let expected_damage = crate::gun_stats::scaled_damage(
            akm.base_damage,
            akm.role_damage_factor,
            consts.bullet_body_damage_factor,
        );
        frenzy_bs.world.apply_world_op(
            &f1,
            protocol::OP_HIT_PLAYER,
            u32::from(f2_id),
            0,
            40,
            (victim_pos + Vec3::Y).into(),
        );
        assert_eq!(
            frenzy_bs.world.players[&f2_id].hp,
            100_u16.saturating_sub(expected_damage),
            "Frenzy mode must permit config-driven PvP player damage"
        );
    }
}
