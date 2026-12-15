use super::*;
use crate::navigation::NavMesh;
use bevy::asset::{AssetLoader, LoadContext, LoadState, io::Reader};
use schema::{coordinates, scene::Scene};
use std::collections::{BTreeMap, VecDeque};

#[derive(Asset, TypePath, Clone)]
pub struct Prefab(pub Scene);
#[derive(Default, TypePath)]
struct PrefabLoader;
impl AssetLoader for PrefabLoader {
    type Asset = Prefab;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<Prefab, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;
        let scene: Scene = serde_json::from_slice(&bytes)?;
        scene.check().map_err(std::io::Error::other)?;
        Ok(Prefab(scene))
    }
    fn extensions(&self) -> &[&str] {
        &["unity.json"]
    }
}
#[derive(Default, TypePath)]
struct ScriptableLoader;
impl AssetLoader for ScriptableLoader {
    type Asset = ScriptableObject;
    type Settings = ();
    type Error = std::io::Error;
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> Result<ScriptableObject, Self::Error> {
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    fn extensions(&self) -> &[&str] {
        &["scriptable.json"]
    }
}
#[derive(Debug, Clone)]
pub struct Instance {
    pub name: String,
    pub nav_mesh: Option<NavMesh>,
    pub entities: BTreeMap<ObjectId, Entity>,
    pub roots: Vec<Entity>,
}
#[derive(Default, Resource)]
pub struct SceneManager {
    next: u64,
    pub loaded: BTreeMap<u64, Instance>,
    pending: VecDeque<(Handle<Prefab>, LoadMode)>,
    pub errors: Vec<String>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoadMode {
    Single,
    Additive,
}
impl SceneManager {
    pub fn stream(&mut self, asset: Handle<Prefab>, mode: LoadMode) {
        if mode == LoadMode::Single {
            self.pending.clear()
        }
        self.pending.push_back((asset, mode))
    }
}
pub struct ScenesPlugin;
impl Plugin for ScenesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneManager>();
        if app.world().contains_resource::<AssetServer>() {
            app.init_asset::<Prefab>()
                .init_asset::<ScriptableObject>()
                .init_asset_loader::<PrefabLoader>()
                .init_asset_loader::<ScriptableLoader>()
                .add_systems(Update, poll.in_set(UnitySet::Load));
        }
    }
}
fn poll(world: &mut World) {
    let Some((handle, mode)) = world.resource::<SceneManager>().pending.front().cloned() else {
        return;
    };
    let result = if let Some(asset) = world.resource::<Assets<Prefab>>().get(&handle).cloned() {
        instantiate(world, &asset.0, mode)
    } else if let LoadState::Failed(err) = world.resource::<AssetServer>().load_state(handle.id()) {
        Err(err.to_string())
    } else {
        return;
    };
    let mut mgr = world.resource_mut::<SceneManager>();
    mgr.pending.pop_front();
    if let Err(e) = result {
        mgr.errors.push(e)
    }
}
pub fn instantiate(world: &mut World, scene: &Scene, mode: LoadMode) -> Result<u64, String> {
    scene.check_hierarchy()?;
    let nav_mesh = scene
        .nav_mesh
        .as_ref()
        .map(NavMesh::from_data)
        .transpose()?;
    if mode == LoadMode::Single {
        let ids: Vec<_> = world
            .resource::<SceneManager>()
            .loaded
            .keys()
            .copied()
            .collect();
        for id in ids {
            unload(world, id);
        }
    }
    let mut instance = Instance {
        name: scene.name.clone(),
        nav_mesh,
        entities: BTreeMap::new(),
        roots: vec![],
    };
    for o in &scene.objects {
        let local = &o.transform;
        let e = world
            .spawn((
                GameObject {
                    id: o.id.clone(),
                    active_self: o.active_self,
                    active_in_hierarchy: false,
                },
                Name::new(o.name.clone()),
                Transform {
                    translation: coordinates::position(local.position).into(),
                    rotation: Quat::from_array(coordinates::rotation(local.rotation)),
                    scale: local.scale.into(),
                },
            ))
            .id();
        instance.entities.insert(o.id.clone(), e);
        if o.parent.is_none() {
            instance.roots.push(e)
        }
    }
    for o in &scene.objects {
        let owner = instance.entities[&o.id];
        if let Some(p) = &o.parent {
            world
                .entity_mut(owner)
                .insert(ChildOf(instance.entities[p]));
        }
        for c in &o.components {
            let mut entity = world.spawn((
                UnityComponent {
                    owner,
                    data: c.clone(),
                },
                ChildOf(owner),
            ));
            if c.kind == "MonoBehaviour"
                || c.extensions.get("mono_behaviour").and_then(|v| v.as_bool()) == Some(true)
            {
                entity.insert(MonoBehaviour {
                    enabled: c.enabled,
                    ..default()
                });
            }
            let id = entity.id();
            instance.entities.insert(c.id.clone(), id);
        }
    }
    for &id in instance.entities.values() {
        let Some(c) = world.get::<UnityComponent>(id) else {
            continue;
        };
        if let Some(value) = c.data.extensions.get("lod_renderers")
            && let Ok(levels) = serde_json::from_value::<Vec<Vec<ObjectId>>>(value.clone())
        {
            let members = levels
                .into_iter()
                .map(|row| {
                    row.iter()
                        .filter_map(|key| {
                            world
                                .get::<UnityComponent>(*instance.entities.get(key)?)
                                .map(|c| c.owner)
                        })
                        .collect()
                })
                .collect();
            world
                .entity_mut(id)
                .insert(environment::LodMembers(members));
        }
    }
    let mut mgr = world.resource_mut::<SceneManager>();
    mgr.next += 1;
    let id = mgr.next;
    mgr.loaded.insert(id, instance);
    Ok(id)
}
pub fn unload(world: &mut World, id: u64) -> bool {
    let Some(instance) = world.resource_mut::<SceneManager>().loaded.remove(&id) else {
        return false;
    };
    for phase in [Phase::OnDisable, Phase::OnDestroy] {
        for &entity in instance.entities.values() {
            if let Some(b) = world.get::<MonoBehaviour>(entity)
                && (if phase == Phase::OnDisable {
                    b.active
                } else {
                    b.awake
                })
                && let Some(c) = world.get::<UnityComponent>(entity)
            {
                send(world, entity, c.owner, phase)
            }
        }
    }
    for e in instance.entities.into_values() {
        if world.get_entity(e).is_ok() {
            world.despawn(e);
        }
    }
    true
}
