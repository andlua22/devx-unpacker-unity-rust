use bevy::{
    light::Skybox,
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

use crate::{AtmosCamera, AtmosSettings, SkyUpdate, weather::Weather};

pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "water.wesl");
        app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
            .add_systems(
                Update,
                sync_sky_and_rain
                    .after(SkyUpdate)
                    .run_if(resource_exists::<AtmosSettings>),
            );
    }
}

pub type WaterMaterial = ExtendedMaterial<StandardMaterial, Water>;

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct Water {
    #[uniform(100)]
    pub params: Vec4,
    #[texture(101, dimension = "cube")]
    #[sampler(102)]
    pub sky: Option<Handle<Image>>,
    #[uniform(103)]
    pub quality: Vec4,
}

pub fn water_material(colour: Color) -> WaterMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: colour,
            perceptual_roughness: 0.06,
            reflectance: 0.3,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            ..default()
        },
        extension: Water {
            params: Vec4::new(1.0, 1.0, 0.0, 0.0),
            sky: None,
            quality: Vec4::new(6.0, 1.0, 1.0, 0.06),
        },
    }
}

impl MaterialExtension for Water {
    fn fragment_shader() -> ShaderRef {
        "embedded://bevy_atmos/water.wesl".into()
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }
}

fn water_tier_profile(tier: u8) -> (Vec4, f32) {
    match tier.clamp(1, 4) {
        1 => (Vec4::new(2.0, 0.0, 0.0, 0.0), 0.16),
        2 => (Vec4::new(4.0, 0.0, 0.72, 0.02), 0.09),
        3 => (Vec4::new(6.0, 1.0, 1.0, 0.06), 0.055),
        _ => (Vec4::new(8.0, 2.0, 1.12, 0.14), 0.032),
    }
}

fn sync_sky_and_rain(
    mut materials: ResMut<Assets<WaterMaterial>>,
    settings: Res<AtmosSettings>,
    weather: Res<Weather>,
    cameras: Query<&Skybox, With<AtmosCamera>>,
) {
    let skybox = cameras.iter().find(|skybox| skybox.image.is_some());
    let sky = skybox.and_then(|skybox| skybox.image.as_ref());
    let rain = (weather.rain.clamp(0.0, 1.0) * 50.0).round() / 50.0;
    let (quality, roughness) = water_tier_profile(settings.water_quality);
    let params = Vec4::new(
        1.0 + rain * 0.5,
        1.0,
        rain,
        skybox.map_or(0.0, |skybox| skybox.brightness),
    );
    let changed: Vec<_> = materials
        .iter()
        .filter_map(|(id, mat)| {
            (mat.extension.params != params
                || mat.extension.quality != quality
                || (mat.base.perceptual_roughness - roughness).abs() > 1e-4
                || mat.extension.sky.as_ref() != sky)
                .then_some(id)
        })
        .collect();
    for id in changed {
        if let Some(mut mat) = materials.get_mut(id) {
            mat.base.perceptual_roughness = roughness;
            mat.extension.params = params;
            mat.extension.quality = quality;
            mat.extension.sky = sky.cloned();
        }
    }
}
