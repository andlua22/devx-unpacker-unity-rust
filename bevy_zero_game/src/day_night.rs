use bevy::{pbr::{DistanceFog, FogFalloff}, prelude::*};
use bevy_atmos::{AtmosCamera, AtmosSettings, Horizon, LookSet, time::TimeOfDay, weather::Weather};

use crate::{net::{protocol::TICK_HZ, transport::NetClientState},
    survival::SurvivalSessionState, world_physics::TerrainColliderGrid};

pub(super) struct DayNightPlugin;

impl Plugin for DayNightPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(bevy_atmos::AtmosPlugin)
            .add_systems(Update, clock.before(LookSet).run_if(resource_exists::<AtmosSettings>))
            .add_systems(Update, outdoor.after(bevy_atmos::SkyUpdate).run_if(resource_exists::<AtmosSettings>));
    }
}

fn hours(tick: u32) -> f32 {
    let seconds = 25200.0 + 24.0 * f64::from(tick) / TICK_HZ;
    (seconds.rem_euclid(86400.0) / 3600.0) as f32
}

pub fn is_night(hour: f32) -> bool { hour <= 5.0 || hour >= 21.0 }

fn solar_hour(hour: f32) -> f32 {
    if hour < 5.0 { 19.0 + (hour + 3.0) * 1.25 }
    else if hour <= 7.0 { hour }
    else if hour < 19.0 { 7.0 + (hour - 7.0) * (10.0 / 12.0) }
    else if hour <= 21.0 { 17.0 + (hour - 19.0) }
    else { 19.0 + (hour - 21.0) * 1.25 }
}

pub fn settings(tick: u32, map: i32) -> AtmosSettings {
    let hour = hours(tick);
    let elapsed = f64::from(tick) / TICK_HZ;
    let phase = ((elapsed + f64::from(map) * 17.0) / 720.0).fract() as f32;
    AtmosSettings {
        hour,
        solar_hour: solar_hour(hour).rem_euclid(24.0),
        // No rain: the original's files have no weather [inferred].
        rain: 0.0,
        snow: 0.0,
        wind_dir: 35.0 + 40.0 * (phase * std::f32::consts::TAU).sin(),
        sky_quality: 3,
        water_quality: 3,
    }
}

#[derive(Component)]
pub struct OutdoorFog(pub Color);

fn clock(client: Res<NetClientState>, terrain: Option<Res<TerrainColliderGrid>>, mut look: ResMut<AtmosSettings>, mut survival: ResMut<SurvivalSessionState>) {
    let tick = client.server_tick / 3 * 3;
    let mut sample = settings(tick, terrain.as_deref().map_or(1, |terrain| terrain.map_id));
    sample.sky_quality = look.sky_quality;
    sample.water_quality = look.water_quality;
    if look.is_added() || look.hour != sample.hour || look.wind_dir != sample.wind_dir {
        *look = sample;
        survival.game_time_hours = look.hour;
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct SkySample<'w> { sun: Res<'w, TimeOfDay>, horizon: Res<'w, Horizon>, weather: Res<'w, Weather> }

fn outdoor(look: Res<AtmosSettings>, sky: SkySample,
    survival: Res<SurvivalSessionState>, mut fogs: Query<(&OutdoorFog, &mut DistanceFog), With<AtmosCamera>>,
    mut last_underwater: Local<bool>) {
    if !look.is_changed() && *last_underwater == survival.underwater { return; }
    *last_underwater = survival.underwater;
    let SkySample { sun, horizon, weather } = sky;
    for (base, mut fog) in &mut fogs {
        let day = base.0.to_linear();
        let tint = Vec3::new(day.red, day.green, day.blue).lerp(horizon.0, 0.35 + 0.65 * sun.night);
        let (ocean_fog, distances) = if survival.underwater {
            (Vec3::new(0.018, 0.13, 0.16) * (1.0 - 0.7 * sun.night), Vec2::new(1.0, 42.0))
        } else {
            (tint * (1.0 - 0.55 * weather.rain), Vec2::new(900.0, 3400.0).lerp(Vec2::new(50.0, 930.0), weather.rain))
        };
        fog.color = Color::linear_rgb(ocean_fog.x, ocean_fog.y, ocean_fog.z);
        fog.falloff = FogFalloff::Linear { start: distances.x, end: distances.y };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_clock_and_weather_are_shared_by_late_joiners() {
        for (seconds, expected) in [(0, 7.0), (1800, 19.0), (2100, 21.0), (2550, 0.0), (3300, 5.0), (3600, 7.0)] {
            assert_eq!(settings(seconds * 30, 3).hour, expected);
        }
        for (hour, night) in [(5.0, true), (5.01, false), (19.0, false), (20.99, false), (21.0, true)] { assert_eq!(is_night(hour), night); }
        for hour in [5.0, 7.0, 19.0, 21.0, 24.0] {
            let delta = (solar_hour(hour) - solar_hour(hour - 0.001)).rem_euclid(24.0);
            assert!(delta < 0.01);
        }
        // Nor at the second where a storm of our own once fogged the view.
        for seconds in 0..3600 {
            assert_eq!(settings(seconds * 30, 1).rain, 0.0, "{seconds} s");
        }
    }
}
