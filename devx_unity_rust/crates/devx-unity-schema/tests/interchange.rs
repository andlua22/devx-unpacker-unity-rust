use devx_unity_schema::{
    AssetRef, BevyExportManifest, ObjectId, SCHEMA_VERSION, coordinates, scene::Scene,
    ui::UiPanelDoc,
};
use serde_json::{Value, json};

#[test]
fn legacy_documents_current_defaults_and_unknown_versions() {
    let mut manifest = json!({
        "project_name":"legacy", "unity_version":"2021.3.23f1", "scenes":[], "characters":[],
        "props":[], "audio":[], "fonts":[], "ui_sprites":[], "extra": {"revision":12}
    });
    let mut panel = json!({"name":"legacy", "reference_width":1280, "reference_height":720,
        "root":{"name":"Canvas"}, "extra": [7]});
    let mut scene = json!({"name":"legacy", "objects":[], "extra":true});
    let old: BevyExportManifest = serde_json::from_value(manifest.clone()).unwrap();
    let canvas: UiPanelDoc = serde_json::from_value(panel.clone()).unwrap();
    let hierarchy: Scene = serde_json::from_value(scene.clone()).unwrap();
    assert_eq!(
        [
            old.schema_version,
            canvas.schema_version,
            hierarchy.schema_version
        ],
        [1; 3]
    );
    assert!(old.ui_panels.is_empty() && old.world_props.is_empty());
    assert_eq!(
        serde_json::to_value(old).unwrap()["extra"],
        manifest["extra"]
    );
    assert_eq!(
        serde_json::to_value(canvas).unwrap()["extra"],
        panel["extra"]
    );
    assert_eq!(
        serde_json::to_value(hierarchy).unwrap()["extra"],
        scene["extra"]
    );
    let fresh = serde_json::to_value(UiPanelDoc::default()).unwrap();
    let roundtrip: UiPanelDoc = serde_json::from_value(fresh).unwrap();
    assert_eq!(roundtrip.schema_version, SCHEMA_VERSION);
    assert_eq!(roundtrip.match_width_or_height, 0.5);
    assert_eq!(BevyExportManifest::default().schema_version, SCHEMA_VERSION);
    for version in [0, SCHEMA_VERSION + 1] {
        for doc in [&mut manifest, &mut panel, &mut scene] {
            doc["schema_version"] = version.into();
        }
        assert!(serde_json::from_value::<BevyExportManifest>(manifest.clone()).is_err());
        assert!(serde_json::from_value::<UiPanelDoc>(panel.clone()).is_err());
        assert!(serde_json::from_value::<Scene>(scene.clone()).is_err());
    }
}

#[test]
fn path_ids_are_signed_file_scoped_and_independent_of_catalog_order() {
    let mut panel: UiPanelDoc =
        serde_json::from_str(include_str!("../../../fixtures/reference/canvas.json")).unwrap();
    let reference = |file_index| AssetRef {
        file_index,
        path_id: i64::MIN + 1,
    };
    panel
        .source_files
        .insert(1, r"Containers\Panel.assets".into());
    let id = panel.identity(reference(1)).unwrap();
    assert_ne!(panel.identity(reference(0)), Some(id.clone()));
    panel
        .source_files
        .insert(7, "Containers/Panel.assets".into());
    assert_eq!(panel.identity(reference(7)), Some(id.clone()));
    assert!(panel.identity(reference(2)).is_none());
    assert!(panel.identity(AssetRef::default()).is_none());
    let wire = json!({"source_file":r"Containers\Panel.assets", "path_id": i64::MIN + 1});
    assert_eq!(serde_json::from_value::<ObjectId>(wire).unwrap(), id);
    assert_eq!(serde_json::to_value(id).unwrap()["path_id"], i64::MIN + 1);
}

#[test]
fn scene_rejects_invalid_graphs_and_roundtrips_unknown_component_fields() {
    let mut doc: Value = serde_json::from_str(include_str!(
        "../../../fixtures/reference/hierarchy.unity.json"
    ))
    .unwrap();
    doc["objects"][1]["components"][0] = json!({
        "kind":"CustomProbe", "id":{"source_file":"Probe.unity", "path_id":-3},
        "fields":{"payload":[0,255],"reference":i64::MAX},"raw_bytes":[8,9],"extra":true
    });
    let scene: Scene = serde_json::from_value(doc.clone()).unwrap();
    scene.check().unwrap();
    let component = &serde_json::to_value(&scene).unwrap()["objects"][1]["components"][0];
    assert_eq!(
        component["fields"],
        doc["objects"][1]["components"][0]["fields"]
    );
    assert_eq!(component["raw_bytes"], json!([8, 9]));
    assert_eq!(component["extra"], true);
    let mut broken = scene.clone();
    broken.objects[0].parent = Some(scene.objects[1].id.clone());
    assert!(broken.check().unwrap_err().contains("cycle"));
    broken.objects[0].parent = Some(ObjectId::new("other.unity", 1));
    assert!(broken.check().unwrap_err().contains("missing parent"));
    for invalid in [
        scene.objects[0].id.clone(),
        ObjectId::new("", 1),
        ObjectId::new("Probe.unity", 0),
    ] {
        let mut broken = scene.clone();
        broken.objects[1].components[0].id = invalid;
        assert!(broken.check().is_err());
    }
}

#[test]
fn transforms_reflect_x_once_and_transpose_bindposes() {
    assert_eq!(coordinates::position([1., 2., 3.]), [-1., 2., 3.]);
    assert_eq!(
        coordinates::rotation([1., 1., 1., 1.]),
        [0.5, -0.5, -0.5, 0.5]
    );
    assert_eq!(coordinates::rotation([0.; 4]), [0., 0., 0., 1.]);
    let matrix = [
        1., 0., 0., 2., 0., 1., 0., 3., 0., 0., 1., 4., 0., 0., 0., 1.,
    ];
    let column = coordinates::unity_bindpose_row_major_to_gltf_col_major(&matrix);
    assert_eq!(&column[12..], &[-2., 3., 4., 1.]);
}
