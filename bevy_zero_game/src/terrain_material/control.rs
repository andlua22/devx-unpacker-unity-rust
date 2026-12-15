use std::collections::HashMap;

use bevy::asset::LoadContext;
use bevy::gltf::extensions::{
    ErasedGltfExtensionHandler, GltfExtensionHandler, GltfExtensionHandlers,
};
use bevy::gltf::{GltfAssetLabel, gltf};
use bevy::image::{
    ImageAddressMode, ImageFilterMode, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor,
};
use bevy::mesh::MeshVertexAttribute;
use bevy::prelude::*;
use gltf::texture::{MagFilter, MinFilter, WrappingMode};

use super::{NativeTerrain, TerrainExtras};

#[derive(Component, Reflect, Clone)]
#[reflect(Component)]
pub(super) struct TerrainSource(pub Result<TerrainInputs, String>);

#[derive(Reflect, Clone)]
pub(super) struct TerrainInputs {
    pub control: Handle<Image>,
    pub layers: Vec<TerrainLayer>,
}

impl TerrainInputs {
    pub(super) fn images(&self) -> impl Iterator<Item = &Handle<Image>> {
        std::iter::once(&self.control).chain(self.layers.iter().map(|layer| &layer.image))
    }
}

#[derive(Reflect, Clone)]
pub(super) struct TerrainLayer {
    pub image: Handle<Image>,
    pub scale: f32,
    pub smoothness: f32,
}

pub(super) struct TerrainControlPlugin;

impl Plugin for TerrainControlPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<TerrainSource>();
        app.world()
            .resource::<GltfExtensionHandlers>()
            .0
            .try_write()
            .expect("register terrain controls before loading assets")
            .push(Box::new(TerrainControls::default()));
    }
}

#[derive(Default)]
struct TerrainControls {
    textures: HashMap<usize, Handle<Image>>,
    controls: HashMap<usize, Result<Handle<Image>, String>>,
    materials: HashMap<usize, TerrainSource>,
}

fn address_mode(mode: WrappingMode) -> ImageAddressMode {
    match mode {
        WrappingMode::ClampToEdge => ImageAddressMode::ClampToEdge,
        WrappingMode::MirroredRepeat => ImageAddressMode::MirrorRepeat,
        WrappingMode::Repeat => ImageAddressMode::Repeat,
    }
}

fn weight_settings(sampler: gltf::texture::Sampler<'_>) -> ImageLoaderSettings {
    let min = sampler.min_filter();
    ImageLoaderSettings {
        is_srgb: false,
        sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: address_mode(sampler.wrap_s()),
            address_mode_v: address_mode(sampler.wrap_t()),
            mag_filter: match sampler.mag_filter() {
                Some(MagFilter::Nearest) => ImageFilterMode::Nearest,
                _ => ImageFilterMode::Linear,
            },
            min_filter: match min {
                Some(
                    MinFilter::Nearest
                    | MinFilter::NearestMipmapLinear
                    | MinFilter::NearestMipmapNearest,
                ) => ImageFilterMode::Nearest,
                _ => ImageFilterMode::Linear,
            },
            mipmap_filter: match min {
                Some(
                    MinFilter::Nearest
                    | MinFilter::Linear
                    | MinFilter::NearestMipmapNearest
                    | MinFilter::LinearMipmapNearest,
                ) => ImageFilterMode::Nearest,
                _ => ImageFilterMode::Linear,
            },
            ..default()
        }),
        ..default()
    }
}

async fn load_control(
    context: &mut LoadContext<'_>,
    document: &gltf::Gltf,
    index: usize,
) -> Result<Handle<Image>, String> {
    let texture = document
        .textures()
        .nth(index)
        .ok_or_else(|| format!("No control texture {index} in {}", context.path()))?;
    if let gltf::image::Source::Uri { uri, .. } = texture.source().source()
        && !uri.starts_with("data:")
    {
        let path = context
            .path()
            .resolve_embed_str(uri)
            .map_err(|error| error.to_string())?;
        let settings = weight_settings(texture.sampler());
        let mut scope = context.begin_labeled_asset();
        let image = scope
            .load_builder()
            .with_settings(move |target: &mut ImageLoaderSettings| *target = settings.clone())
            .load_value::<Image>(path)
            .await
            .map_err(|error| error.to_string())?;
        Ok(context
            .add_loaded_labeled_asset(format!("TerrainControl{index}"), scope.finish(image.take())))
    } else {
        Ok(context.get_label_handle(GltfAssetLabel::Texture(index).to_string()))
    }
}

impl GltfExtensionHandler for TerrainControls {
    fn dyn_clone(&self) -> Box<dyn ErasedGltfExtensionHandler> {
        Box::new(Self::default())
    }

    fn on_texture(&mut self, texture: &gltf::Texture<'_>, image: Handle<Image>) {
        self.textures.insert(texture.index(), image);
    }

    async fn on_gltf_primitive(
        &mut self,
        context: &mut LoadContext<'_>,
        document: &gltf::Gltf,
        _: &gltf::Mesh<'_>,
        primitive: &gltf::Primitive<'_>,
        _: &[Vec<u8>],
        _: &bevy::platform::collections::HashMap<Box<str>, MeshVertexAttribute>,
        _: bool,
        _: bool,
        _: &mut Option<Mesh>,
    ) {
        let material = primitive.material();
        let (Some(material_index), Some(extras)) = (material.index(), material.extras()) else {
            return;
        };
        if self.materials.contains_key(&material_index) {
            return;
        }
        let Ok(TerrainExtras {
            devx_terrain: native,
        }) = serde_json::from_str(extras.get())
        else {
            return;
        };
        let inputs = self.bind(context, document, native).await;
        self.materials.insert(material_index, TerrainSource(inputs));
    }

    fn on_spawn_mesh_and_material(
        &mut self,
        scene: &mut LoadContext<'_>,
        _: &gltf::Primitive<'_>,
        _: &gltf::Mesh<'_>,
        material: &gltf::Material<'_>,
        entity: &mut EntityWorldMut,
        _: &str,
    ) {
        if let Some(source) = material
            .index()
            .and_then(|index| self.materials.get(&index))
        {
            if let Ok(inputs) = &source.0 {
                for path in inputs.images().filter_map(Handle::path) {
                    if let Some(label) = path.label() {
                        let _ = scene.get_label_handle::<Image>(label.to_owned());
                    } else {
                        let _ = scene.load::<Image>(path.clone());
                    }
                }
            }
            entity.insert(source.clone());
        }
    }
}

impl TerrainControls {
    async fn bind(
        &mut self,
        context: &mut LoadContext<'_>,
        document: &gltf::Gltf,
        native: NativeTerrain,
    ) -> Result<TerrainInputs, String> {
        let supported = matches!(
            native.shader.as_str(),
            "_URP/TerrainMeshBase/4 Textures"
                | "_URP/TerrainMeshBase/3 Textures"
                | "_URP/TerrainMeshBase/2 Textures"
                | "_URP/TerrainMeshBase/1 Textures"
                | "_URP/TerrainMeshBase/1 Texture"
        );
        if native.version != 1 || !supported || !(1..=4).contains(&native.layers.len()) {
            return Err(format!(
                "Unsupported terrain material {} (version {}, {} layers) in {}",
                native.shader,
                native.version,
                native.layers.len(),
                context.path()
            ));
        }
        let layers = native
            .layers
            .into_iter()
            .map(|layer| {
                let image = self.textures.get(&layer.texture).ok_or_else(|| {
                    format!(
                        "Missing layer texture {} in {}",
                        layer.texture,
                        context.path()
                    )
                })?;
                Ok(TerrainLayer {
                    image: image.clone(),
                    scale: layer.scale,
                    smoothness: layer.smoothness,
                })
            })
            .collect::<Result<_, String>>()?;
        let index = native.control_texture;
        let control = match self.controls.entry(index) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(load_control(context, document, index).await)
            }
        }
        .clone()?;
        Ok(TerrainInputs { control, layers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::LoadState;
    use bevy::gltf::GltfPlugin;
    use bevy::image::{CompressedImageFormats, ImageLoader};
    use std::time::{Duration, Instant};

    fn wait_loaded<A: Asset>(app: &mut App, server: &AssetServer, handle: &Handle<A>) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !server.is_loaded_with_dependencies(handle.id()) {
            app.update();
            if let Some(LoadState::Failed(error)) = server.get_load_state(handle.id()) {
                panic!("{error}");
            }
            assert!(Instant::now() < deadline, "Asset did not finish loading");
            std::thread::yield_now();
        }
    }

    #[test]
    fn imported_meshes_bind_linear_weights_with_the_native_sampler_even_if_png_is_already_loaded() {
        let root = crate::config::resolve_assets_root();
        let mut app = App::new();
        app.add_plugins((
            bevy::app::TaskPoolPlugin::default(),
            AssetPlugin {
                file_path: root.to_str().unwrap().into(),
                ..default()
            },
            bevy::mesh::MeshPlugin,
            GltfPlugin::default(),
            TerrainControlPlugin,
        ))
        .init_asset::<WorldAsset>()
        .init_asset::<Image>()
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::NONE));
        app.finish();
        app.cleanup();
        let server = app.world().resource::<AssetServer>().clone();

        for (name, expected) in [
            ("m-016", ImageAddressMode::MirrorRepeat),
            ("i-081", ImageAddressMode::MirrorRepeat),
            ("a-23", ImageAddressMode::ClampToEdge),
            ("d-03", ImageAddressMode::Repeat),
        ] {
            let path = format!("scenes/{name}.glb");
            let document = gltf::Gltf::open(root.join(&path)).unwrap();
            let primitive = document
                .meshes()
                .next()
                .unwrap()
                .primitives()
                .next()
                .unwrap();
            if expected == ImageAddressMode::MirrorRepeat {
                let reader = primitive.reader(|_| document.blob.as_deref());
                assert!(
                    reader
                        .read_tex_coords(0)
                        .unwrap()
                        .into_f32()
                        .any(|[u, v]| u < -0.01 && v > 1.01)
                );
            }
            let extras: TerrainExtras =
                serde_json::from_str(primitive.material().extras().as_ref().unwrap().get())
                    .unwrap();
            let texture = document
                .textures()
                .nth(extras.devx_terrain.control_texture)
                .unwrap();
            let gltf::image::Source::Uri { uri, .. } = texture.source().source() else {
                panic!("Expected external control in {name}")
            };
            let color: Handle<Image> = server
                .load_builder()
                .with_settings(|settings: &mut ImageLoaderSettings| {
                    settings.is_srgb = true;
                    settings.sampler = ImageSampler::linear();
                })
                .load(format!("scenes/{uri}"));
            wait_loaded(&mut app, &server, &color);
            let scene: Handle<WorldAsset> = server.load(GltfAssetLabel::Scene(0).from_asset(path));
            wait_loaded(&mut app, &server, &scene);
            let scenes = app.world().resource::<Assets<WorldAsset>>();
            let world = &scenes.get(&scene).unwrap().world;
            let inputs = world
                .try_query::<&TerrainSource>()
                .unwrap()
                .single(world)
                .unwrap()
                .0
                .as_ref()
                .unwrap();
            let control = &inputs.control;
            let images = app.world().resource::<Assets<Image>>();
            for layer in &inputs.layers {
                let image = images.get(&layer.image).unwrap();
                assert!(image.texture_descriptor.format.is_srgb());
                let ImageSampler::Descriptor(sampler) = &image.sampler else {
                    panic!("No tile sampler for {name}")
                };
                assert_eq!(sampler.address_mode_u, ImageAddressMode::Repeat);
                assert_eq!(sampler.address_mode_v, ImageAddressMode::Repeat);
            }
            let bound = images.get(control).unwrap();
            let color_image = images.get(&color).unwrap();
            assert_ne!(control.id(), color.id());
            assert!(color_image.texture_descriptor.format.is_srgb());
            assert!(!bound.texture_descriptor.format.is_srgb());
            assert_eq!(bound.data.as_deref(), color_image.data.as_deref());
            let ImageSampler::Descriptor(sampler) = &bound.sampler else {
                panic!("No native sampler for {name}")
            };
            assert_eq!(
                (sampler.address_mode_u, sampler.address_mode_v),
                (expected, expected),
                "{name}"
            );
            assert_eq!(sampler.mag_filter, ImageFilterMode::Linear);
        }
    }

    #[test]
    fn missing_sampler_repeats_and_explicit_axes_are_independent() {
        let document = gltf::Gltf::from_slice_without_validation(br#"{"asset":{"version":"2.0"},"images":[{"uri":"mask.png"}],"textures":[{"source":0},{"source":0,"sampler":0}],"samplers":[{"wrapS":33648,"wrapT":33071}]}"#).unwrap();
        for (texture, expected) in document.textures().zip([
            (ImageAddressMode::Repeat, ImageAddressMode::Repeat),
            (
                ImageAddressMode::MirrorRepeat,
                ImageAddressMode::ClampToEdge,
            ),
        ]) {
            let settings = weight_settings(texture.sampler());
            let ImageSampler::Descriptor(sampler) = settings.sampler else {
                panic!("Missing weight sampler")
            };
            assert_eq!((sampler.address_mode_u, sampler.address_mode_v), expected);
            assert!(!settings.is_srgb);
        }
    }
}
