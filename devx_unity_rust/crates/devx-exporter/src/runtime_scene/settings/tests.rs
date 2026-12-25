//! `scene_settings` of the documents of synthetic scene files.
use crate::bevy_export::{BevyExportOptions, BevyExportReport, export_bevy_project};
use crate::repack::{BundleFileEntry, build_unityfs_bundle};
use crate::runtime_scene::tests::{assets_file, assets_file_with_externals, renderer, triangle};
use devx_unity_io::{ContainerKind, UnityWorkspaceData, vfs::ingest_bytes};
use devx_unity_schema::{ObjectId, scene::Scene, settings::*};
use rabex::files::bundlefile::CompressionType;
use rabex::objects::ClassId;
use serde_json::{Value, json};
use std::{fs, path::Path};

const SOURCE: &str = "sample/scene.assets";

fn to(id: i64) -> Value {
    json!({"m_PathID": id})
}

fn color(r: f32, g: f32, b: f32) -> Value {
    json!({"r": r, "g": g, "b": b, "a": 1.0})
}

type Objects = Vec<(ClassId, i64, Value)>;

/// GameObject 1 with Transform 2 and Light 3.
fn sun() -> Objects {
    vec![
        (
            ClassId::GameObject,
            1,
            json!({"m_Component": [{"component": to(2)}, {"component": to(3)}],
                "m_Name": "Sun", "m_IsActive": true}),
        ),
        (
            ClassId::Transform,
            2,
            json!({"m_GameObject": to(1), "m_LocalRotation": {"w": 1.0},
                "m_LocalScale": {"x": 1.0, "y": 1.0, "z": 1.0}}),
        ),
        (ClassId::Light, 3, json!({"m_GameObject": to(1)})),
    ]
}

fn texture(id: i64, name: &str) -> (ClassId, i64, Value) {
    (
        ClassId::Texture2D,
        id,
        json!({"m_Name": name, "m_Width": 2, "m_Height": 2, "m_TextureFormat": 4,
            "m_MipCount": 1, "m_ImageCount": 1, "m_CompleteImageSize": 16,
            "image data": vec![200; 16]}),
    )
}

fn workspace(objects: Objects) -> UnityWorkspaceData {
    let mut workspace = UnityWorkspaceData::new("sample".into());
    let kind = ContainerKind::SerializedFile;
    ingest_bytes(SOURCE, assets_file(objects), kind, &mut workspace).unwrap();
    workspace.finalize_indices();
    workspace
}

fn export(workspace: &mut UnityWorkspaceData, out: &Path) -> BevyExportReport {
    let options = BevyExportOptions {
        assets_only: true,
        ..Default::default()
    };
    export_bevy_project(workspace, out, &options).unwrap()
}

fn document(out: &Path, path: &str) -> (Vec<u8>, Scene) {
    let bytes = fs::read(out.join("assets").join(path)).unwrap();
    let scene = serde_json::from_slice(&bytes).unwrap();
    (bytes, scene)
}

/// The records of a run as class, object and stage.
fn lost(report: &BevyExportReport) -> Vec<(&str, i64, &str)> {
    let mut found: Vec<_> = report
        .losses
        .iter()
        .map(|l| (l.class.as_str(), l.path_id, l.stage.as_str()))
        .collect();
    found.sort_unstable();
    found
}

fn lit_scene() -> Objects {
    let mut objects = sun();
    objects.extend([
        (
            ClassId::RenderSettings,
            4,
            json!({
                "m_Fog": true, "m_FogMode": 1, "m_FogColor": color(0.5, 0.25, 0.125),
                "m_FogDensity": 0.5, "m_LinearFogStart": 10.0, "m_LinearFogEnd": 300.0,
                "m_AmbientMode": 3, "m_AmbientSkyColor": color(1.0, 0.0, 0.0),
                "m_AmbientEquatorColor": color(0.0, 1.0, 0.0),
                "m_AmbientGroundColor": color(0.0, 0.0, 1.0), "m_AmbientIntensity": 0.75,
                "m_AmbientProbe": {"sh[ 0]": 0.5, "sh[26]": -0.25},
                "m_SkyboxMaterial": to(30), "m_Sun": to(3), "m_HaloStrength": 0.5,
            }),
        ),
        (
            ClassId::LightmapSettings,
            5,
            json!({"m_LightmapsMode": 1, "m_LightProbes": to(0),
                "m_Lightmaps": [{"m_Lightmap": to(41)}]}),
        ),
        (
            ClassId::Material,
            30,
            json!({"m_Name": "Sky", "m_SavedProperties": {"m_TexEnvs": [
                {"first": "_FrontTex", "second": {"m_Texture": to(40),
                    "m_Scale": {"x": 1.0, "y": 1.0}}},
                {"first": "_Tex", "second": {"m_Texture": to(50),
                    "m_Scale": {"x": 1.0, "y": 1.0}}},
            ]}}),
        ),
        texture(40, "Front"),
        texture(41, "Lightmap-0_comp_light"),
        (ClassId::Cubemap, 50, json!({"m_Name": "Clouds"})),
    ]);
    objects
}

fn check_lit(scene: &Scene, out: &Path) {
    let id = |path_id| ObjectId::new(SOURCE, path_id);
    let [settings] = scene.scene_settings.as_slice() else {
        panic!("{:?}", scene.scene_settings);
    };
    assert_eq!(settings.source, id(4));
    let fog = Fog {
        enabled: true,
        mode: Some(FogMode::Linear),
        color: [0.5, 0.25, 0.125, 1.0],
        density: 0.5,
        start: 10.0,
        end: 300.0,
    };
    assert_eq!(settings.fog, fog);
    let ambient = &settings.ambient;
    assert_eq!(ambient.mode, Some(AmbientMode::Flat));
    assert_eq!(ambient.sky_color, [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(ambient.equator_color, [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(ambient.ground_color, [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(ambient.intensity, 0.75);
    let probe = ambient.probe.as_ref().unwrap();
    assert_eq!((probe.len(), probe[0], probe[26]), (27, 0.5, -0.25));
    assert_eq!(settings.sun, Some(id(3)));
    // The sun is a component of the document.
    assert!(
        scene
            .objects
            .iter()
            .flat_map(|o| &o.components)
            .any(|c| c.id == id(3))
    );
    let sky = settings.skybox.as_ref().unwrap();
    assert_eq!(
        (&sky.material.id, sky.material.name.as_str()),
        (&id(30), "Sky")
    );
    let slot = &sky.material.devx_material["textures"]["_FrontTex"];
    assert_eq!(slot["texture"], json!(id(40)));
    let [front] = sky.textures.as_slice() else {
        panic!("{:?}", sky.textures);
    };
    assert_eq!(front.id, id(40));
    assert!(
        front.asset_path.starts_with("skybox/"),
        "{}",
        front.asset_path
    );
    assert!(out.join("assets").join(&front.asset_path).is_file());
    let lightmaps = settings.lightmaps.as_ref().unwrap();
    assert_eq!((lightmaps.source.clone(), lightmaps.mode), (id(5), Some(1)));
    assert_eq!(lightmaps.maps.len(), 1);
    assert_eq!(lightmaps.maps[0].color, Some(id(41)));
    assert_eq!(lightmaps.maps[0].directional, None);
    assert!(lightmaps.note.contains("not exported"));
    assert_eq!(settings.fields["m_HaloStrength"], 0.5);
}

#[test]
fn a_scene_document_says_what_the_scene_says_about_fog_light_and_sky() {
    let mut workspace = workspace(lit_scene());
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path();
    let report = export(&mut workspace, out);
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let (bytes, scene) = document(out, path);
    check_lit(&scene, out);
    assert_eq!(
        lost(&report),
        [
            // The cubemap of the sky, and the lightmap with what names it.
            ("Cubemap", 50, "scene_settings"),
            ("LightmapSettings", 5, "scene_settings"),
            ("Texture2D", 41, "sweep"),
        ]
    );
    let lightmap = report.losses.iter().find(|l| l.path_id == 41).unwrap();
    assert!(lightmap.reason.contains("lightmap"), "{}", lightmap.reason);
    for class in ["RenderSettings", "LightmapSettings"] {
        let count = &report.object_counts[class];
        assert_eq!(
            (count.discovered, count.written, count.lost),
            (1, 1, 0),
            "{class}"
        );
    }

    let again = export(&mut workspace, out);
    assert_eq!(again.losses, report.losses);
    assert_eq!(bytes, fs::read(out.join("assets").join(path)).unwrap());
    let audit = devx_validation::audit(&out.join("assets")).unwrap();
    assert!(!audit.failed(), "{audit:?}");
}

#[test]
fn the_sidecar_of_a_model_has_the_settings_of_its_scene() {
    let mut objects = lit_scene();
    objects.extend([(ClassId::Mesh, 20, triangle())]);
    objects.extend(renderer(60, 20, &[]));
    let mut workspace = workspace(objects);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    assert!(report.manifest.runtime_scenes.is_empty(), "{report:?}");
    let models = report.manifest.scenes.iter();
    let models = models
        .chain(&report.manifest.characters)
        .chain(&report.manifest.props);
    let path = models.filter_map(|e| e.hierarchy.clone()).next().unwrap();
    check_lit(&document(tmp.path(), &path).1, tmp.path());
    let count = &report.object_counts["RenderSettings"];
    assert_eq!((count.discovered, count.written), (1, 1));
}

#[test]
fn what_a_scene_names_and_is_not_there_is_recorded() {
    let mut objects = sun();
    objects.push((
        ClassId::RenderSettings,
        4,
        json!({"m_FogMode": 7, "m_AmbientMode": 2, "m_SkyboxMaterial": to(30), "m_Sun": to(99),
            "m_DefaultReflectionMode": 1, "m_CustomReflection": to(98)}),
    ));
    let mut workspace = workspace(objects);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let scene = document(tmp.path(), path).1;
    let settings = &scene.scene_settings[0];
    assert!(settings.skybox.is_none() && settings.sun.is_none());
    assert_eq!((settings.fog.mode, settings.ambient.mode), (None, None));
    assert!(settings.ambient.probe.is_none() && settings.lightmaps.is_none());
    let reasons: Vec<_> = report
        .losses
        .iter()
        .filter(|l| l.path_id == 4 && l.stage == "scene_settings")
        .map(|l| l.reason.as_str())
        .collect();
    for part in [
        "skybox material",
        "sun",
        "custom reflection",
        "m_FogMode",
        "m_AmbientMode",
    ] {
        assert!(
            reasons.iter().any(|r| r.contains(part)),
            "{part}: {reasons:?}"
        );
    }
}

/// The numbers of `UnityEngine.FogMode` and `UnityEngine.Rendering.AmbientMode`.
#[test]
fn each_fog_and_ambient_mode_number_has_its_name() {
    use AmbientMode::{Custom, Flat, Skybox, Trilight};
    use FogMode::{Exponential, ExponentialSquared, Linear};
    let table = [
        (0, None, Some(Skybox)),
        (1, Some(Linear), Some(Trilight)),
        (2, Some(Exponential), None),
        (3, Some(ExponentialSquared), Some(Flat)),
        (4, None, Some(Custom)),
        (5, None, None),
    ];
    for (number, fog, ambient) in table {
        let mut objects = sun();
        let settings = json!({"m_FogMode": number, "m_AmbientMode": number});
        objects.push((ClassId::RenderSettings, 4, settings));
        let mut workspace = workspace(objects);
        let tmp = tempfile::tempdir().unwrap();
        let report = export(&mut workspace, tmp.path());
        let path = &report.manifest.runtime_scenes[0].asset_path;
        let settings = &document(tmp.path(), path).1.scene_settings[0];
        assert_eq!(
            (settings.fog.mode, settings.ambient.mode),
            (fog, ambient),
            "{number}"
        );
    }
}

#[test]
fn each_texture_of_a_lightmap_keeps_its_place() {
    let mut objects = sun();
    objects.extend([
        (ClassId::RenderSettings, 4, json!({})),
        (
            ClassId::LightmapSettings,
            5,
            json!({"m_Lightmaps": [
                {"m_Lightmap": to(41), "m_DirLightmap": to(42), "m_ShadowMask": to(43)},
                {"m_ShadowMask": to(41)},
            ]}),
        ),
        texture(41, "Color"),
        texture(42, "Direction"),
        texture(43, "Mask"),
    ]);
    let mut workspace = workspace(objects);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut workspace, tmp.path());
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let scene = document(tmp.path(), path).1;
    let maps = &scene.scene_settings[0].lightmaps.as_ref().unwrap().maps;
    let id = |path_id| Some(ObjectId::new(SOURCE, path_id));
    let found: Vec<_> = maps
        .iter()
        .map(|m| [&m.color, &m.directional, &m.shadow_mask].map(Clone::clone))
        .collect();
    assert_eq!(found, [[id(41), id(42), id(43)], [None, None, id(41)]]);
}

/// Two bundles of one build may hold shared files of the same name, each with its own objects.
#[test]
fn a_scene_takes_the_sky_of_the_shared_file_of_its_own_bundle() {
    const SHARED: &str = "BuildPlayer-x.sharedAssets";
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("in");
    fs::create_dir_all(&input).unwrap();
    for name in ["a", "b"] {
        let mut scene = sun();
        let sky = json!({"m_FileID": 1, "m_PathID": 4});
        scene.push((ClassId::RenderSettings, 9, json!({"m_SkyboxMaterial": sky})));
        let external = format!("archive:/BuildPlayer-x/{SHARED}");
        let material = (
            ClassId::Material,
            4,
            json!({"m_Name": format!("Sky {name}")}),
        );
        let entry = |file: &str, bytes| BundleFileEntry {
            name: file.to_owned(),
            bytes,
            is_serialized_file: true,
        };
        let entries = [
            entry(
                "BuildPlayer-x",
                assets_file_with_externals(&[&external], scene),
            ),
            entry(SHARED, assets_file(vec![material])),
        ];
        let bundle = build_unityfs_bundle("2021.3.23f1", &entries, CompressionType::None);
        fs::write(input.join(format!("{name}.ab")), bundle.unwrap()).unwrap();
    }
    let mut workspace = devx_unity_io::load_path(input).unwrap();
    let out = tmp.path().join("out");
    let report = export(&mut workspace, &out);
    let mut skies: Vec<_> = report
        .manifest
        .runtime_scenes
        .iter()
        .flat_map(|entry| document(&out, &entry.asset_path).1.scene_settings)
        .map(|settings| {
            let sky = settings.skybox.unwrap().material;
            let bundle = |path: &str| path.rsplit('/').nth(1).unwrap().to_owned();
            let own = bundle(&settings.source.source_file);
            assert_eq!(bundle(&sky.id.source_file), own);
            (own, sky.name)
        })
        .collect();
    skies.sort();
    let expected = ["a", "b"].map(|name| (format!("{name}.ab"), format!("Sky {name}")));
    assert_eq!(skies, expected);
}

/// A prefab has no `RenderSettings`, and a scene without objects has no document.
#[test]
fn settings_without_a_document_are_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let mut prefab = workspace(sun());
    let report = export(&mut prefab, tmp.path());
    let path = &report.manifest.runtime_scenes[0].asset_path;
    let (bytes, scene) = document(tmp.path(), path);
    assert!(scene.scene_settings.is_empty());
    assert!(!String::from_utf8(bytes).unwrap().contains("scene_settings"));

    let mut alone = workspace(vec![(ClassId::RenderSettings, 4, json!({}))]);
    let tmp = tempfile::tempdir().unwrap();
    let report = export(&mut alone, tmp.path());
    assert_eq!(lost(&report), [("RenderSettings", 4, "sweep")]);
    assert!(report.losses[0].reason.starts_with("filter:"));
}
