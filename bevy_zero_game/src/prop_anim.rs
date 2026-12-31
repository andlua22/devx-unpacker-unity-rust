//! The clips of the models that stand in the world: the generator, the gun turret and the
//! crates. The models carry them as their original `Animator` states.

use std::collections::HashMap;

use bevy::gltf::Gltf;
use bevy::prelude::*;

/// Which clip the model under this entity shows.
#[derive(Component)]
pub struct PropClips {
    gltf: Handle<Gltf>,
    clip: &'static str,
    repeat: bool,
    /// Grows each time `clip` is to start over.
    starts: u32,
    player: Option<Entity>,
    nodes: HashMap<String, (AnimationNodeIndex, Handle<AnimationClip>)>,
    played: Option<u32>,
}

impl PropClips {
    pub fn new(gltf: Handle<Gltf>, clip: &'static str, repeat: bool) -> Self {
        Self { gltf, clip, repeat, starts: 0, player: None, nodes: HashMap::new(), played: None }
    }

    /// Goes over to `clip`; one already shown is left as it is.
    pub fn show(&mut self, clip: &'static str, repeat: bool) {
        if self.clip != clip {
            self.restart(clip, repeat);
        }
    }

    /// Plays `clip` from its start, whether it is shown already or not.
    pub fn restart(&mut self, clip: &'static str, repeat: bool) {
        self.clip = clip;
        self.repeat = repeat;
        self.starts = self.starts.wrapping_add(1);
    }

    /// The clip asked for.
    pub fn clip(&self) -> &'static str {
        self.clip
    }
}

/// Starts what each [`PropClips`] asks for, once its model is in the world. A clip that does
/// not repeat and is the first to be shown stands at its end: the thing was seen already so.
pub fn drive_prop_clips(
    mut commands: Commands,
    gltfs: Res<Assets<Gltf>>,
    clips: Res<Assets<AnimationClip>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    children: Query<&Children>,
    mut props: Query<(Entity, &mut PropClips)>,
    mut players: Query<&mut AnimationPlayer>,
) {
    for (root, mut prop) in &mut props {
        if prop.player.is_none() {
            let Some(gltf) = gltfs.get(&prop.gltf) else { continue };
            let Some(player) = children.iter_descendants(root).find(|e| players.contains(*e)) else { continue };
            let mut graph = AnimationGraph::new();
            let nodes = gltf
                .named_animations
                .iter()
                .map(|(name, clip)| {
                    let node = graph.add_clip(clip.clone(), 1.0, graph.root);
                    (name.to_string(), (node, clip.clone()))
                })
                .collect();
            commands.entity(player).insert(AnimationGraphHandle(graphs.add(graph)));
            prop.nodes = nodes;
            prop.player = Some(player);
        }
        if prop.played == Some(prop.starts) {
            continue;
        }
        let Some(mut player) = prop.player.and_then(|e| players.get_mut(e).ok()) else { continue };
        let first = prop.played.is_none();
        if let Some((node, clip)) = prop.nodes.get(prop.clip) {
            let seconds = clips.get(clip).map_or(0.0, AnimationClip::duration);
            player.stop_all();
            let shown = player.start(*node);
            // A clip without length cannot wrap round.
            if prop.repeat && seconds > 0.0 {
                shown.repeat();
            } else if first {
                shown.seek_to(seconds);
            }
        }
        prop.played = Some(prop.starts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// The names the game asks for are in the exported models.
    #[test]
    fn the_models_carry_the_clips_asked_of_them() {
        let models = crate::config::resolve_assets_root().join("models");
        for (model, names) in [
            ("fadianji", &["idle", "open", "open_idle", "close"][..]),
            ("jiqiangpaotai_10001", &["idle", "fire"]),
            ("project_wuzixiang_xiao", &["idle", "open"]),
        ] {
            let bytes = std::fs::read(models.join(format!("{model}.glb"))).unwrap();
            let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let json: serde_json::Value = serde_json::from_slice(&bytes[20..20 + length]).unwrap();
            let clips: Vec<_> = json["animations"].as_array().unwrap().iter().filter_map(|a| a["name"].as_str()).collect();
            assert!(names.iter().all(|name| clips.contains(name)), "{model}: {clips:?}");
        }
    }

    #[test]
    fn a_clip_first_shown_stands_at_its_end_and_a_later_one_starts_over() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_asset::<AnimationClip>()
            .init_asset::<AnimationGraph>();
        let mut clip = AnimationClip::default();
        clip.set_duration(0.3);
        let clip = app.world_mut().resource_mut::<Assets<AnimationClip>>().add(clip);
        let player = app.world_mut().spawn(AnimationPlayer::default()).id();
        let [open, close] = [1, 2].map(AnimationNodeIndex::new);
        let mut prop = PropClips::new(Handle::default(), "open", false);
        prop.player = Some(player);
        prop.nodes = [("open".to_owned(), (open, clip.clone())), ("close".to_owned(), (close, clip))].into();
        let root = app.world_mut().spawn(prop).id();
        let shown = |app: &mut App, node| {
            app.world_mut().run_system_once(drive_prop_clips).unwrap();
            let player = app.world().get::<AnimationPlayer>(player).unwrap();
            player.animation(node).map(|a| (a.seek_time(), player.playing_animations().count()))
        };
        assert_eq!(shown(&mut app, open), Some((0.3, 1)));
        app.world_mut().get_mut::<PropClips>(root).unwrap().show("close", false);
        assert_eq!(shown(&mut app, close), Some((0.0, 1)));
        // Asked for again, it goes on where it is; restarted, it begins anew.
        app.world_mut().get_mut::<AnimationPlayer>(player).unwrap().animation_mut(close).unwrap().seek_to(0.2);
        app.world_mut().get_mut::<PropClips>(root).unwrap().show("close", false);
        assert_eq!(shown(&mut app, close), Some((0.2, 1)));
        app.world_mut().get_mut::<PropClips>(root).unwrap().restart("close", false);
        assert_eq!(shown(&mut app, close), Some((0.0, 1)));
    }
}
