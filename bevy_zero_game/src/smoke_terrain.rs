use bevy::camera::{Hdr, RenderTarget, ScalingMode};
use bevy::pbr::{MaterialExtractionSystems, PreparedMaterial, RenderMaterialInstances};
use bevy::prelude::*;
use bevy::render::erased_render_asset::ErasedRenderAssets;
use bevy::render::render_resource::{PipelineCache, TextureFormat, TextureUsages};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::window::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk};
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use std::sync::{Arc, Mutex};

use crate::SmokeCaptureConfig;
use crate::ingame::ArenaFollowCamera;
use crate::terrain_material::TerrainMaterial;
use crate::world_physics::TerrainColliderGrid;

#[derive(Resource, Default)]
pub(super) struct OverviewCapture {
    gpu: GpuStatus,
    targets: Vec<(&'static str, Handle<Image>)>,
    warmup: u8,
    pending: usize,
    requested: bool,
}

#[derive(Clone, Copy, Default, Debug)]
struct TerrainDraws {
    meshes: usize,
    prepared: usize,
    visible: usize,
    bound: usize,
    pipelines_waiting: usize,
}

impl TerrainDraws {
    fn ready(self) -> bool {
        self.meshes > 0
            && self.prepared == self.meshes
            && self.visible > 0
            && self.visible == self.bound
            && self.pipelines_waiting == 0
    }
}

#[derive(Resource, Clone, Default)]
struct GpuStatus(Arc<Mutex<TerrainDraws>>);

pub(super) fn install(app: &mut App) {
    let probe = OverviewCapture::default();
    let status = probe.gpu.clone();
    app.insert_resource(probe);
    app.sub_app_mut(RenderApp)
        .insert_resource(status)
        .add_systems(
            ExtractSchedule,
            check_draws.after(MaterialExtractionSystems),
        );
}

fn check_draws(
    terrain: Extract<Query<(Entity, &MeshMaterial3d<TerrainMaterial>, &ViewVisibility)>>,
    prepared: Res<ErasedRenderAssets<PreparedMaterial>>,
    instances: Res<RenderMaterialInstances>,
    pipelines: Res<PipelineCache>,
    status: Res<GpuStatus>,
) {
    let mut draws = TerrainDraws {
        pipelines_waiting: pipelines.waiting_pipelines().count(),
        ..default()
    };
    for (entity, material, visibility) in &terrain {
        let id = material.id().untyped();
        draws.meshes += 1;
        draws.prepared += usize::from(prepared.get(id).is_some());
        if visibility.get() {
            draws.visible += 1;
            draws.bound += usize::from(
                instances
                    .instances
                    .get(&MainEntity::from(entity))
                    .is_some_and(|instance| instance.asset_id == id),
            );
        }
    }
    *status.0.lock().unwrap() = draws;
}

pub(super) fn capture(
    mut commands: Commands,
    cfg: Res<SmokeCaptureConfig>,
    mut probe: ResMut<OverviewCapture>,
    terrain: Res<TerrainColliderGrid>,
    mut images: ResMut<Assets<Image>>,
    ambient: Query<&AmbientLight, With<ArenaFollowCamera>>,
    mut exit: MessageWriter<AppExit>,
) {
    if cfg.wait_frames > 600 {
        error!(map = terrain.map_id, draws = ?*probe.gpu.0.lock().unwrap(), "Terrain overview timed out");
        exit.write(AppExit::error());
        return;
    }
    if cfg.render_ready_frames < 12 || probe.requested {
        return;
    }
    if probe.targets.is_empty() {
        let span = (terrain.max_xz - terrain.min_xz).max_element();
        let center = (terrain.min_xz + terrain.max_xz) * 0.5;
        for (name, point, width, resolution) in [
            ("terrain-overview.png", center, span * 1.025, 1536),
            ("terrain-spawn.png", terrain.spawn_xz, span.min(240.0), 768),
        ] {
            let mut image = Image::new_target_texture(
                resolution,
                resolution,
                TextureFormat::Rgba8UnormSrgb,
                None,
            );
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            let target = images.add(image);
            let focus = Vec3::new(point.x, terrain.sea_level_y, point.y);
            commands.spawn((
                Camera3d::default(),
                Hdr,
                Msaa::Off,
                RenderTarget::Image(target.clone().into()),
                Camera {
                    clear_color: Color::srgb(0.12, 0.16, 0.19).into(),
                    ..default()
                },
                ambient.single().cloned().unwrap_or_default(),
                Projection::Orthographic(OrthographicProjection {
                    scaling_mode: ScalingMode::Fixed {
                        width,
                        height: width,
                    },
                    far: 5000.0,
                    ..OrthographicProjection::default_3d()
                }),
                Transform::from_translation(focus + Vec3::Y * 2000.0).looking_at(focus, Vec3::Z),
            ));
            probe.targets.push((name, target));
        }
        info!(
            map = terrain.map_id,
            chunks = terrain.chunk_bounds.len(),
            ?center,
            span,
            "Framed live terrain for overhead capture"
        );
        return;
    }
    let draws = *probe.gpu.0.lock().unwrap();
    if !draws.ready() {
        probe.warmup = 0;
        return;
    }
    probe.warmup += 1;
    if probe.warmup < 16 {
        return;
    }
    probe.requested = true;
    info!(?draws, "Capturing prepared terrain draws");
    probe.pending = probe.targets.len();
    for (name, target) in &probe.targets {
        commands
            .spawn(Screenshot::image(target.clone()))
            .observe(save_to_disk(cfg.out_dir.join(name)))
            .observe(
                |_: On<ScreenshotCaptured>,
                 mut probe: ResMut<OverviewCapture>,
                 mut exit: MessageWriter<AppExit>| {
                    probe.pending -= 1;
                    if probe.pending == 0 {
                        exit.write(AppExit::Success);
                    }
                },
            );
    }
}
