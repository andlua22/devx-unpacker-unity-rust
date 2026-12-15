#![cfg(feature = "ui-presentation")]
mod common;
use bevy::{
    camera::RenderTarget,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    input_focus::FocusedInput,
    picking::pointer::{Location, PointerAction, PointerId, PointerInput},
    prelude::*,
    render::{
        RenderApp, RenderPlugin,
        render_resource::{PipelineCache, TextureFormat},
        renderer::RenderAdapterInfo,
        view::window::screenshot::{Screenshot, ScreenshotCaptured},
    },
    ui_widgets::{Activate, Button, ButtonPlugin},
    window::ExitCondition,
};
use devx_unity_runtime::{
    UnityRuntimePlugin, set_active,
    ui::{Canvas, CanvasPresentationPlugin, CanvasViewport, UiBindings},
};
use devx_unity_schema::ui::UiPanelDoc;

fn document() -> UiPanelDoc {
    serde_json::from_str(include_str!("../../../fixtures/reference/canvas.json")).unwrap()
}
fn button(world: &World, panel: Entity) -> Entity {
    let bindings = &world.get::<UiBindings>(panel).unwrap().0;
    assert_eq!(bindings.len(), 1);
    *bindings.values().next().unwrap()
}

#[derive(Resource, Default)]
struct Clicks(Vec<Entity>);
fn clicked(event: On<Activate>, mut clicks: ResMut<Clicks>) {
    clicks.0.push(event.entity);
}
fn enter(app: &mut App, entity: Entity, window: Entity) {
    app.world_mut().trigger(FocusedInput::new(
        entity,
        KeyboardInput {
            key_code: KeyCode::Enter,
            logical_key: Key::Enter,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
        },
        window,
    ));
    app.update();
}
#[test]
fn resizing_and_parent_activity_keep_the_binding_and_gate_input() {
    let mut app = App::new();
    app.add_plugins((UnityRuntimePlugin, CanvasPresentationPlugin, ButtonPlugin))
        .init_resource::<Clicks>()
        .add_observer(clicked);
    let window = app.world_mut().spawn_empty().id();
    let mut doc = document();
    doc.match_width_or_height = 1.;
    let panel = app
        .world_mut()
        .spawn((Canvas(doc), CanvasViewport(Vec2::new(1920., 1080.))))
        .id();
    app.update();
    let target = button(app.world(), panel);
    let parent = app.world().get::<ChildOf>(target).unwrap().parent();
    assert_eq!(app.world().get::<Node>(target).unwrap().left, px(720));
    enter(&mut app, target, window);
    assert_eq!(app.world().resource::<Clicks>().0, [target]);
    set_active(app.world_mut(), parent, false);
    app.world_mut()
        .entity_mut(panel)
        .insert(CanvasViewport(Vec2::new(2560., 1080.)));
    app.update();
    let node = app.world().get::<Node>(target).unwrap();
    assert_eq!(node.display, Display::None);
    assert_eq!(node.left, px(1040));
    assert!(app.world().get::<Button>(target).is_none());
    enter(&mut app, target, window);
    assert_eq!(app.world().resource::<Clicks>().0, [target]);
    set_active(app.world_mut(), parent, true);
    app.update();
    assert_eq!(button(app.world(), panel), target);
    assert_eq!(
        app.world().get::<Node>(target).unwrap().display,
        Display::Flex
    );
    enter(&mut app, target, window);
    assert_eq!(app.world().resource::<Clicks>().0, [target, target]);
}

#[test]
fn replacement_and_removal_only_clean_up_imported_nodes() {
    let mut app = App::new();
    app.add_plugins((UnityRuntimePlugin, CanvasPresentationPlugin));
    let panel = app
        .world_mut()
        .spawn((Canvas(document()), Node::default()))
        .id();
    let other = app
        .world_mut()
        .spawn((Node::default(), ChildOf(panel)))
        .id();
    app.update();
    let first = button(app.world(), panel);
    let mut doc = document();
    doc.root.go_ref = None;
    doc.root.active_self = false;
    app.world_mut().entity_mut(panel).insert(Canvas(doc));
    app.update();
    let next = button(app.world(), panel);
    assert_ne!(first, next);
    assert!(app.world().get_entity(first).is_err());
    assert_eq!(
        app.world().get::<Node>(next).unwrap().display,
        Display::None
    );
    app.world_mut().entity_mut(panel).remove::<Canvas>();
    app.update();
    assert!(app.world().get::<UiBindings>(panel).is_none());
    assert!(app.world().get_entity(next).is_err());
    assert!(app.world().get::<Node>(panel).is_some());
    assert_eq!(app.world().get::<Children>(panel).unwrap().len(), 1);
    assert_eq!(app.world().get::<ChildOf>(other).unwrap().parent(), panel);
}

#[test]
fn artwork_preserves_parent_bounds_and_text_when_resizing() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/../../fixtures/reference", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        UnityRuntimePlugin,
        CanvasPresentationPlugin,
    ));
    let doc: UiPanelDoc = serde_json::from_value(serde_json::json!({
        "name":"Art", "reference_width":1920, "reference_height":1080,
        "textures":[{"key":"panel", "asset_path":"canvas-1280.png", "width":1280, "height":720}],
        "root":{"name":"Root", "canvas_rect":[100,40,500,500], "clips_children":true, "show_mask_graphic":false,
            "graphic":{"kind":"image", "color":[1,0,0,1]}, "children":[
                {"name":"Art", "canvas_rect":[180,100,100,200], "canvas_rotation_z_deg":90, "flip_x":true,
                 "canvas_render_rect":[130,150,200,100], "effective_alpha":0.5,
                 "graphic":{"kind":"image", "texture_key":"panel", "color":[1,1,1,0.5],
                    "image_type":"sliced", "border":[4,5,6,7]},
                 "children":[{"name":"Label", "canvas_rect":[190,110,80,40], "canvas_rotation_z_deg":0,
                    "graphic":{"kind":"text", "text":"Action", "alignment":"lower_right", "font_size":24,"color":[1,1,1,1]}}]},
                {"name":"Crop", "canvas_rect":[320,240,160,90],
                 "graphic":{"kind":"raw_image", "texture_key":"panel", "color":[1,1,1,1],"uv_rect":[0.25,0,0.5,0.25]}},
                {"name":"Fit", "canvas_rect":[350,350,160,160],
                 "graphic":{"kind":"image", "texture_key":"panel", "color":[1,1,1,1], "preserve_aspect":true}},
                {"name":"Disabled", "canvas_rect":[200,240,160,90], "graphic_enabled":false,
                 "graphic":{"kind":"image", "texture_key":"panel", "color":[1,1,1,1]}}
            ]}
    })).unwrap();
    let panel = app
        .world_mut()
        .spawn((Canvas(doc), CanvasViewport(Vec2::new(1920., 1080.))))
        .id();
    app.update();
    let child = |id, i: usize| app.world().get::<Children>(id).unwrap()[i];
    let style = |id| app.world().get::<Node>(id).unwrap();
    let root = child(panel, 0);
    assert_eq!(style(root).overflow, Overflow::clip());
    let art = child(root, 0);
    assert_eq!((style(art).left, style(art).top), (px(80), px(60)));
    let frame = child(art, 0);
    let image = app.world().get::<ImageNode>(frame).unwrap();
    assert!(image.flip_x);
    assert_eq!(image.color.alpha(), 0.25);
    let NodeImageMode::Sliced(slice) = &image.image_mode else {
        panic!("missing sliced sprite")
    };
    assert_eq!(slice.border.min_inset, Vec2::new(4., 5.));
    assert_eq!(slice.border.max_inset, Vec2::new(6., 7.));
    assert_eq!(style(frame).left, px(-50));
    assert_eq!(
        app.world().get::<UiTransform>(frame).unwrap().rotation,
        Rot2::degrees(90.)
    );
    assert_eq!(
        app.world().get::<UiTransform>(art).unwrap().rotation,
        Rot2::IDENTITY
    );
    let text_frame = child(child(art, 1), 0);
    assert_eq!(style(text_frame).align_items, AlignItems::FlexEnd);
    let text = child(text_frame, 0);
    assert_eq!(
        app.world().get::<TextLayout>(text).unwrap().justify,
        Justify::Right
    );
    let crop = app
        .world()
        .get::<ImageNode>(child(child(root, 1), 0))
        .unwrap();
    assert_eq!(crop.rect, Some(Rect::new(320., 540., 960., 720.)));
    let fit = style(child(child(root, 2), 0));
    assert_eq!((fit.top, fit.height), (px(35), px(90)));
    assert!(app.world().get::<Children>(child(root, 3)).is_none());
    app.world_mut().get_mut::<Text>(text).unwrap().0 = "Edited".into();
    app.world_mut()
        .entity_mut(panel)
        .insert(CanvasViewport(Vec2::new(960., 540.)));
    app.update();
    assert_eq!(app.world().get::<Text>(text).unwrap().0, "Edited");
    assert_eq!(
        app.world().get::<TextFont>(text).unwrap().font_size,
        FontSize::Px(12.)
    );
    app.world_mut().despawn(panel);
    app.update();
    assert!(app.world().get_entity(text).is_err());
}

#[derive(Resource)]
struct Frame(Image);
fn capture(app: &mut App, panel: Entity, camera: Entity, width: u32) -> image::RgbaImage {
    let height = width * 9 / 16;
    let target = app
        .world_mut()
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            width,
            height,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    app.world_mut()
        .entity_mut(camera)
        .insert(RenderTarget::Image(target.clone().into()));
    let mut requested = false;
    for _ in 0..120 {
        app.update();
        if let Some(frame) = app.world_mut().remove_resource::<Frame>() {
            return frame.0.try_into_dynamic().unwrap().into_rgba8();
        }
        if requested {
            continue;
        }
        let viewport = app
            .world()
            .get::<ComputedUiRenderTargetInfo>(panel)
            .unwrap();
        let pipelines = app.sub_app(RenderApp).world().resource::<PipelineCache>();
        if viewport.physical_size() == UVec2::new(width, height)
            && pipelines.waiting_pipelines().next().is_none()
        {
            app.world_mut()
                .spawn(Screenshot::image(target.clone()))
                .observe(|event: On<ScreenshotCaptured>, mut commands: Commands| {
                    commands.insert_resource(Frame(event.image.clone()))
                });
            requested = true;
        }
    }
    panic!("Bevy capture timed out at {width}x{height}, requested={requested}");
}

#[test]
#[ignore = "needs a render adapter, including software Vulkan"]
fn offscreen_canvas_matches_reference() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            }),
    )
    .insert_resource(ClearColor(Color::NONE))
    .init_resource::<Clicks>()
    .add_observer(clicked)
    .add_plugins((UnityRuntimePlugin, CanvasPresentationPlugin));
    app.finish();
    app.cleanup();
    let adapter = app.world().resource::<RenderAdapterInfo>();
    eprintln!("Capturing with {} ({:?})", adapter.name, adapter.backend);
    let camera = app.world_mut().spawn((Camera2d, Msaa::Off)).id();
    let doc = match std::env::var_os("DEVX_EXPORTED_CANVAS") {
        Some(path) => serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap(),
        None => document(),
    };
    let panel = app
        .world_mut()
        .spawn((Canvas(doc), UiTargetCamera(camera)))
        .id();
    let mut failures = Vec::new();
    let mut original = None;
    for width in [1280, 1920, 2560] {
        let pixels = capture(&mut app, panel, camera, width);
        let target = app
            .world_mut()
            .query_filtered::<Entity, With<Button>>()
            .single(app.world())
            .unwrap();
        assert_eq!(*original.get_or_insert(target), target);
        if let Err(error) = common::compare("rendered", &format!("canvas-{width}.png"), |path| {
            pixels.save(path).unwrap()
        }) {
            failures.push(error);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let target = app
        .world()
        .get::<RenderTarget>(camera)
        .unwrap()
        .normalize(None)
        .unwrap();
    for (position, expected) in [(Vec2::new(100., 100.), 0), (Vec2::new(1280., 720.), 1)] {
        for action in [
            PointerAction::Move { delta: Vec2::ONE },
            PointerAction::Press(PointerButton::Primary),
            PointerAction::Release(PointerButton::Primary),
        ] {
            app.world_mut().write_message(PointerInput::new(
                PointerId::Mouse,
                Location {
                    target: target.clone(),
                    position,
                },
                action,
            ));
            app.update();
        }
        assert_eq!(app.world().resource::<Clicks>().0.len(), expected);
    }
    assert_eq!(app.world().resource::<Clicks>().0, [original.unwrap()]);
}
