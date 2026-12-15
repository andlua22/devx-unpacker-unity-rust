use std::time::Duration;

use bevy::{
    anti_alias::smaa::Smaa,
    light::DirectionalLightShadowMap,
    prelude::*,
    window::{Monitor, MonitorSelection, OnMonitor, PrimaryWindow, VideoModeSelection, WindowMode},
    winit::{UpdateMode, WinitSettings},
};

use crate::config::PlayerProfileSave;

pub struct GraphicsPlugin;

impl Plugin for GraphicsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GraphicsOptions>().add_systems(
            Update,
            (read_profile, (apply_views, apply_lights, apply_atmos, apply_display)).chain(),
        );
    }
}

#[derive(Resource, Default, Debug, PartialEq)]
struct GraphicsOptions {
    render: u8,
    shadows: u8,
    sky: u8,
    water: u8,
    resolution: u8,
    fps: u16,
    smaa: bool,
}

impl GraphicsOptions {
    fn from_profile(profile: &PlayerProfileSave) -> Self {
        let preset = profile.quality_tier.min(2);
        let custom = profile.native_settings.get("QualityLevel") == Some(&4.0);
        let choice = |name: &str, fallback: u8, max: u8| {
            if custom {
                profile
                    .native_settings
                    .get(name)
                    .map_or(fallback, |value| (*value as u8).min(max))
            } else {
                fallback
            }
        };
        Self {
            render: choice("RenderQuality", 1 + 2 * preset, 5),
            shadows: choice("ShadowQuality", 1 + preset, 5),
            sky: choice("SkyQuality", 1 + preset, 4).max(1),
            water: choice("WaterQuality", 1 + preset, 4).max(1),
            resolution: choice("ResolutionKey", preset, 2),
            fps: [30, 45, 60, 90][usize::from(profile.fps_tier.min(3))],
            smaa: choice("CameraSMAAKey", 0, 1) != 0,
        }
    }
}

fn read_profile(profile: Res<PlayerProfileSave>, mut options: ResMut<GraphicsOptions>) {
    if profile.is_changed() || options.is_added() {
        options.set_if_neq(GraphicsOptions::from_profile(&profile));
    }
}

type GraphicsCamera<'w, 's> = Query<'w, 's, (
    Entity, Ref<'static, Camera3d>, &'static mut Msaa, &'static mut Projection, Option<&'static Smaa>,
)>;

fn apply_views(
    mut commands: Commands,
    options: Res<GraphicsOptions>,
    mut cameras: GraphicsCamera,
) {
    for (entity, camera, mut msaa, mut projection, smaa) in &mut cameras {
        if !options.is_changed() && !camera.is_added() {
            continue;
        }
        let samples = if options.smaa || options.render <= 1 {
            Msaa::Off
        } else if options.render == 2 {
            Msaa::Sample2
        } else {
            Msaa::Sample4
        };
        msaa.set_if_neq(samples);
        if options.smaa && smaa.is_none() {
            commands.entity(entity).insert(Smaa::default());
        }
        if !options.smaa && smaa.is_some() {
            commands.entity(entity).remove::<Smaa>();
        }
        if let Projection::Perspective(lens) = projection.as_mut() {
            lens.far = [850.0, 1450.0, 2200.0, 3400.0, 6400.0]
                [usize::from(options.render.clamp(1, 5) - 1)];
        }
    }
}

fn apply_lights(
    options: Res<GraphicsOptions>,
    mut shadow_map: ResMut<DirectionalLightShadowMap>,
    mut lights: Query<&mut DirectionalLight>,
) {
    if options.is_changed() {
        shadow_map.size =
            [512, 1024, 2048, 2048, 4096][usize::from(options.shadows.clamp(1, 5) - 1)];
    }
    for mut light in &mut lights {
        if options.is_changed() || light.is_added() {
            light.shadow_maps_enabled = options.shadows > 1;
            light.contact_shadows_enabled = options.shadows > 1;
        }
    }
}

fn apply_atmos(
    options: Res<GraphicsOptions>,
    atmos: Option<ResMut<bevy_atmos::AtmosSettings>>,
) {
    let Some(mut atmos) = atmos else { return };
    if options.is_changed()
        || atmos.is_added()
        || atmos.sky_quality != options.sky
        || atmos.water_quality != options.water
    {
        atmos.sky_quality = options.sky.clamp(1, 4);
        atmos.water_quality = options.water.clamp(1, 4);
    }
}

fn apply_display(
    options: Res<GraphicsOptions>,
    mut pacing: ResMut<WinitSettings>,
    monitors: Query<&Monitor>,
    mut windows: Query<(&mut Window, Option<&OnMonitor>), With<PrimaryWindow>>,
    mut initial_size: Local<Option<UVec2>>,
    mut last_level: Local<Option<u8>>,
) {
    if options.is_changed() {
        pacing.focused_mode = UpdateMode::Reactive {
            wait: Duration::from_secs_f64(1.0 / f64::from(options.fps.max(1))),
            react_to_device_events: false,
            react_to_window_events: false,
            react_to_user_events: false,
        };
    }
    if *last_level == Some(options.resolution) {
        return;
    }
    let Ok((mut window, on_monitor)) = windows.single_mut() else {
        return;
    };
    let base = *initial_size.get_or_insert(window.physical_size());
    let scale = [0.67, 0.83, 1.0][usize::from(options.resolution)];
    match window.mode {
        WindowMode::Windowed => {
            if options.resolution != 2 || last_level.is_some() {
                let size = (base.as_vec2() * scale).round().as_uvec2().max(UVec2::ONE);
                window.resolution.set_physical_resolution(size.x, size.y);
            }
        }
        _ if options.resolution == 2 => {
            window.mode = WindowMode::BorderlessFullscreen(MonitorSelection::Current);
        }
        _ => {
            let Some(monitor) = on_monitor.and_then(|monitor| monitors.get(monitor.0).ok()) else {
                return;
            };
            let target = base.as_vec2() * scale;
            if let Some(mode) = monitor.video_modes.iter().min_by(|left, right| {
                left.physical_size
                    .as_vec2()
                    .distance_squared(target)
                    .total_cmp(&right.physical_size.as_vec2().distance_squared(target))
                    .then(
                        right
                            .refresh_rate_millihertz
                            .cmp(&left.refresh_rate_millihertz),
                    )
            }) {
                window.mode = WindowMode::Fullscreen(
                    MonitorSelection::Current,
                    VideoModeSelection::Specific(*mode),
                );
            }
        }
    }
    *last_level = Some(options.resolution);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_settings_updates_existing_camera_and_sun() {
        let mut app = App::new();
        app.insert_resource(GraphicsOptions { render: 1, shadows: 1, sky: 1, water: 1, resolution: 2, fps: 60, smaa: false });
        app.init_resource::<DirectionalLightShadowMap>().add_systems(Update, (apply_views, apply_lights, apply_atmos));
        let camera = app.world_mut().spawn((Camera3d::default(), Msaa::Sample4)).id();
        let sun = app.world_mut().spawn(DirectionalLight::default()).id();
        app.update();
        assert_eq!(app.world().get::<Msaa>(camera), Some(&Msaa::Off));
        assert!(!app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        app.world_mut().insert_resource(GraphicsOptions { render: 5, shadows: 5, sky: 4, water: 4, resolution: 2, fps: 60, smaa: true });
        app.update();
        assert!(app.world().get::<Smaa>(camera).is_some());
        assert!(matches!(app.world().get::<Projection>(camera), Some(Projection::Perspective(lens)) if lens.far == 6400.0));
        assert!(app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        assert_eq!(app.world().resource::<DirectionalLightShadowMap>().size, 4096);
    }

    #[test]
    fn switching_out_of_custom_restores_the_selected_preset() {
        let mut profile = PlayerProfileSave {
            quality_tier: 0,
            fps_tier: 3,
            ..default()
        };
        profile.native_settings.insert("QualityLevel".into(), 4.0);
        profile.native_settings.insert("ShadowQuality".into(), 5.0);
        profile.native_settings.insert("SkyQuality".into(), 4.0);
        profile.native_settings.insert("WaterQuality".into(), 3.0);
        let custom_opts = GraphicsOptions::from_profile(&profile);
        assert_eq!((custom_opts.shadows, custom_opts.sky, custom_opts.water), (5, 4, 3));
        profile.native_settings.insert("QualityLevel".into(), 0.0);
        let options = GraphicsOptions::from_profile(&profile);
        assert_eq!(
            (
                options.shadows,
                options.sky,
                options.water,
                options.render,
                options.resolution,
                options.fps
            ),
            (1, 1, 1, 1, 0, 90)
        );
    }
}
