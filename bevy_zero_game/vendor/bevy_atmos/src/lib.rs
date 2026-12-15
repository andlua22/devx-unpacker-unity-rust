use bevy::prelude::*;

pub mod time;
mod sky;
pub mod weather;
pub mod water;

#[derive(Component)]
pub struct AtmosCamera;

#[derive(Component)]
pub struct AtmosSun;

#[derive(Resource, Default)]
pub struct Horizon(pub Vec3);

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LookSet;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SkyUpdate;

#[derive(Resource, Clone, Copy, Debug)]
pub struct AtmosSettings {
    pub hour: f32,
    pub solar_hour: f32,
    pub rain: f32,
    pub snow: f32,
    pub wind_dir: f32,
    pub sky_quality: u8,
    pub water_quality: u8,
}

impl AtmosSettings {
    fn get(&self, name: &str, default: f32) -> f32 {
        match name {
            "time.hour" => self.hour,
            "weather.rain" => self.rain,
            "weather.snow" => self.snow,
            "weather.wind_dir" => self.wind_dir,
            "sky.quality" => f32::from(self.sky_quality.clamp(1, 4)),
            "water.quality" => f32::from(self.water_quality.clamp(1, 4)),
            "fog.distance" => 1.0,
            _ => default,
        }
    }
}

pub struct AtmosPlugin;

impl Plugin for AtmosPlugin {
    fn build(&self, app: &mut App) {
        app.configure_sets(Update, LookSet.run_if(resource_exists::<AtmosSettings>))
            .add_plugins((time::TimePlugin, sky::SkyPlugin, weather::WeatherPlugin, water::WaterPlugin));
    }
}
