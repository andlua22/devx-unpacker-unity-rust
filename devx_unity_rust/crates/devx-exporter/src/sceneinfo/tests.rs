use super::*;
use tempfile::TempDir;

fn int(v: i32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn text(t: &str) -> Vec<u8> {
    [int(t.len() as i32), t.as_bytes().to_vec()].concat()
}

fn list(items: &[Vec<u8>]) -> Vec<u8> {
    [int(items.len() as i32), items.concat()].concat()
}

fn record(index: i16, pos: [f32; 3], scale: [f32; 3], angles: [f32; 3], extra: usize) -> Vec<u8> {
    let mut out: Vec<u8> = [pos, scale, angles]
        .concat()
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    out.extend_from_slice(&index.to_le_bytes());
    out.resize(out.len() + extra, 0);
    out
}

const ONE: [f32; 3] = [1.0; 3];
const ZERO: [f32; 3] = [0.0; 3];

fn occlusion(index: i16, pos: [f32; 3], scale: [f32; 3], angles: [f32; 3], uv: usize) -> Vec<u8> {
    let mut out = record(index, pos, scale, angles, 21);
    out.extend(int(uv as i32));
    out.resize(out.len() + 2 * uv, 0);
    out
}

/// One cell, one big object and one occlusion group, with every kind of entry that is left out.
fn chunk() -> Vec<u8> {
    let cell = [
        vec![0; 8],
        list(&[text("tree_x"), text("rock_y"), text("no_bounds")]),
        list(&[vec![0; 40], vec![0; 40]]),
        list(&[record(0, [1.25, 2.0, 3.0], ONE, [10.0, 30.0, 20.0], 5)]),
        list(&[vec![0; 42]]),
        list(&[
            record(1, [10.0, 0.0, -5.0], [2.0; 3], [15.0, -40.0, 75.0], 0),
            record(1, [10.01, 0.0, -5.0], ONE, ZERO, 0),
            record(2, ZERO, ONE, ZERO, 0),
            record(9, ZERO, ONE, ZERO, 0),
        ]),
    ]
    .concat();
    let group = [
        vec![0; 60],
        list(&[occlusion(1, [-7.0, 1.0, 8.0], ONE, [0.0, 180.0, 0.0], 2)]),
        list(&[occlusion(2, ZERO, ONE, ZERO, 0)]),
        list(&[
            occlusion(0, [3.0; 3], [0.0, 1.0, 1.0], ZERO, 0),
            occlusion(1, [4.0, 1.0, 4.0], ONE, [359.0, 1.0, 2.0], 1),
        ]),
    ]
    .concat();
    [
        vec![0xff],
        list(&[
            text(" Building_A "),
            text("component_huojia_01"),
            text("plant_guanmu_x"),
        ]),
        list(&[cell]),
        list(&[record(
            0,
            [100.0, 5.0, 200.0],
            [-1.0, 1.0, 1.0],
            [0.0, 90.0, 0.0],
            0,
        )]),
        list(&[group]),
    ]
    .concat()
}

const BOUNDS: &str = r#"{
    "building_a": [-5, 0, -4, 5, 6, 4],
    "project_huojia_01": [-0.5, 0, -0.5, 0.5, 1, 0.5],
    "tree_x": [-1, 0, -1, 1, 4, 1],
    "rock_y": [-2, -0.5, -2, 2, 1.5, 2]
}"#;

/// What `import_sceneinfo_world.py` (`parse_oc_file`, `write_map_binary`) writes for [`chunk`].
const PYTHON_OUTPUT: &str = concat!(
    "425a534f010000000600000004000000050000000600747265655f78000080bf00000000000080bf0000803f",
    "000080400000803f0600726f636b5f79000000c0000000bf000000c0000000400000c03f000000400a006275",
    "696c64696e675f610000a0c000000000000080c00000a0400000c04000008040110070726f6a6563745f6875",
    "6f6a69615f3031000000bf00000000000000bf0000003f0000803f0000003f0000a0bf000000400000404000",
    "000000ee8384be00000080ea46773f0000803f0000803f0000803f00000200000020c1000000000000a0c0d0",
    "79dfbdfaf7af3e29421abf9842363f000000400000004000000040010001010000c8c20000a0400000484300",
    "000000f30435bf00000080f304353f000080bf0000803f0000803f020000030000e0400000803f0000004100",
    "000000000080bf0000008032318d240000803f0000803f0000803f03000100000080c00000803f0000804003",
    "740c3c8a71113c3e958f3cf1f07fbf0000803f0000803f0000803f03000300",
);

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

struct Fixture {
    dir: TempDir,
    options: SceneinfoOptions,
}

fn fixture(maps: &[i32]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["a", "b", "config"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    fs::write(root.join("bounds.json"), BOUNDS).unwrap();
    let options = SceneinfoOptions {
        inputs: vec![root.join("a"), root.join("b")],
        config: root.join("config"),
        bounds: root.join("bounds.json"),
        out_dir: root.join("out"),
        maps: maps.to_vec(),
    };
    Fixture { dir, options }
}

fn reasons(losses: &[Loss]) -> Vec<String> {
    losses
        .iter()
        .map(|l| format!("{}: {}", l.source_file, l.reason))
        .collect()
}

#[test]
fn a_chunk_is_written_as_the_python_importer_writes_it() {
    let f = fixture(&[6]);
    fs::write(f.dir.path().join("b/Z-01.oc"), chunk()).unwrap();
    let reports = decode_sceneinfo(&f.options).unwrap();
    let written = fs::read(f.options.out_dir.join("map6_objects.bin")).unwrap();
    assert_eq!(written, unhex(PYTHON_OUTPUT));

    let report = &reports[0];
    assert_eq!(
        (report.tables, report.placements, report.instances),
        (1, 8, 5)
    );
    assert_eq!(report.prefabs, 4);
    assert_eq!(report.tiers, [1, 2, 1, 1]);
    assert_eq!((report.solid_walls, report.walkable_decks), (2, 1));
    assert_eq!(
        reasons(&report.losses),
        [
            "map6: decode: `project_huojia_01` placed for `component_huojia_01`, a guess by name (2)",
            "map6: decode: no local bounds for prefab `no_bounds`, placements not written (1)",
            "map6: decode: tier and collision flags guessed from prefab name and size (5)",
            "map6: filter: same prefab within 5 cm of another (1)",
            "map6: filter: scale below 0.001 (1)",
            "z-01: decode: prefab index 9 is not in the name list (1)",
            "z-01: filter: grass instances are not written (2)",
            "z-01: filter: small shrub `plant_guanmu_x` (1)",
            "z-01: filter: stealth grass instances are not written (1)",
            "z-01: filter: tree pitch and roll set to 0 (1)",
        ]
    );
    let saved: Vec<Loss> =
        serde_json::from_slice(&fs::read(f.options.out_dir.join("map6_losses.json")).unwrap())
            .unwrap();
    assert_eq!(saved, report.losses);
}

#[test]
fn missing_tables_are_listed_together_and_nothing_is_written() {
    let f = fixture(&[2, 3, 6]);
    fs::write(
        f.options.config.join("scenecell_jidi.json"),
        r#"{"cells":[{"smallSceneList":["G-1","E-7_01"]},{"smallSceneList":["G-2","g-1"]},{}]}"#,
    )
    .unwrap();
    fs::write(f.dir.path().join("a/G-2.oc"), chunk()).unwrap();
    let error = decode_sceneinfo(&f.options).unwrap_err();
    let SceneinfoError::Missing(missing) = &error else {
        panic!("{error}");
    };
    assert_eq!(
        missing,
        &[
            "map 2: i-081matou.oc",
            "map 2: trees_map2.oc",
            "map 3: g-1.oc",
            "map 6: z-01.oc"
        ]
    );
    assert!(error.to_string().contains("map 3: g-1.oc"));
    assert!(!f.options.out_dir.exists());
}

#[test]
fn chunks_of_a_map_come_from_the_apk_form_of_its_cell_table() {
    let f = fixture(&[3]);
    fs::write(
        f.options.config.join("scenecell_jidi.obj"),
        r#"{"sceneList":[{"xPos":50.0,"zPos":50.0,"smallSceneList":["G-1","e-7_01"]}]}"#,
    )
    .unwrap();
    fs::write(f.dir.path().join("a/G-1.oc"), chunk()).unwrap();
    let report = decode_sceneinfo(&f.options).unwrap().remove(0);
    assert_eq!(report.instances, 5);
    assert!(
        reasons(&report.losses).contains(
            &"map3: filter: listed chunk `e-7_01` is left out of this map (1)".to_owned()
        )
    );
}

#[test]
fn two_files_of_one_name_have_to_be_equal() {
    let f = fixture(&[6]);
    fs::write(f.dir.path().join("a/Z-01.oc"), chunk()).unwrap();
    fs::write(f.dir.path().join("b/z-01.oc"), chunk()).unwrap();
    decode_sceneinfo(&f.options).unwrap();
    let mut other = chunk();
    other[0] = 0;
    fs::write(f.dir.path().join("b/z-01.oc"), other).unwrap();
    let error = decode_sceneinfo(&f.options).unwrap_err().to_string();
    assert!(error.contains("differs from"), "{error}");
}

fn parse(data: &[u8]) -> Parsed<Decoded> {
    let mut out = Decoded::default();
    parse_table(data, true, "t", &mut out).map(|()| out)
}

#[test]
fn damaged_tables_are_errors() {
    let good = chunk();
    parse(&good).unwrap();
    for len in 0..good.len() {
        assert!(parse(&good[..len]).is_err(), "cut at {len}");
    }
    assert!(parse(&[good.clone(), vec![0]].concat()).is_err());
    // A length that is negative or larger than the file, in the first list.
    for length in [-1, i32::MAX, 1000] {
        let data = [vec![0xff], int(length), vec![0; 64]].concat();
        let error = parse(&data).unwrap_err();
        assert!(error.contains("list length"), "{error}");
    }
    // Every byte turned into a large value: an error or a table, never a panic.
    for at in 0..good.len() {
        let mut data = good.clone();
        data[at] = 0xff;
        let _ = parse(&data);
    }
    let big = [
        vec![0xff],
        list(&[text("a")]),
        list(&[]),
        list(&[record(0, [f32::NAN, 0.0, 0.0], ONE, ZERO, 0)]),
        list(&[]),
    ]
    .concat();
    let error = parse(&big).unwrap_err();
    assert!(error.contains("out of range"), "{error}");
    assert!(parse(&[vec![0xff], list(&[int(1), vec![0xc0]]), vec![0; 12]].concat()).is_err());
}

#[test]
fn an_empty_chunk_has_no_placements() {
    let decoded = parse(&[vec![0xff], vec![0; 16]].concat()).unwrap();
    assert_eq!((decoded.tables, decoded.placements.len()), (1, 0));
}

fn tree(pos: [f32; 3], species: u8, instance: u32) -> Vec<u8> {
    let mut out: Vec<u8> = pos.iter().flat_map(|v| v.to_le_bytes()).collect();
    out.push(species);
    out.extend_from_slice(&instance.to_le_bytes());
    out
}

#[test]
fn heightfield_trees_stand_upright_and_stop_at_64_per_cell() {
    let f = fixture(&[2]);
    let buildings = [vec![0xff], vec![0; 16]].concat();
    let mut records: Vec<Vec<u8>> = (0..70u8)
        .map(|i| tree([-f32::from(i) - 1.0, 0.0, 1.0], 3, 360 + 90))
        .collect();
    records.push(tree([500.0, 0.0, 500.0], 99, 0));
    records.push(tree([500.0, 0.0, 500.0], 7, 0));
    let trees = list(&records);
    fs::write(f.options.inputs[0].join("buildings.oc"), &buildings).unwrap();
    fs::write(f.options.inputs[0].join("trees.oc"), &trees).unwrap();
    fs::write(
        f.options.config.join("cfg.TreeCfg.json"),
        r#"{"records":[{"id":3,"name":"榆树"},{"id":7,"name":"not a tree"}]}"#,
    )
    .unwrap();

    let digests = (md5_hex(&buildings), md5_hex(&trees));
    let map = Heightfield {
        trees: ("trees", &digests.1),
        buildings: ("buildings", &digests.0),
        stealth_list: true,
    };
    let mut tables = Tables::scan(&f.options.inputs).unwrap();
    let species = tree_species(&f.options.config).unwrap();
    let mut decoded = Decoded::default();
    decode_heightfield(&mut tables, &map, &species, &mut decoded).unwrap();
    assert_eq!(decoded.placements.len(), 70);
    let first = &decoded.placements[0];
    assert_eq!(&*first.stem, "tree_tongyongshu_01");
    assert_eq!((first.scale, first.angles), ([1.0; 3], [0.0, 90.0, 0.0]));

    let bounds = [(
        "tree_tongyongshu_01".to_owned(),
        [-1.0, 0.0, -1.0, 1.0, 4.0, 1.0],
    )]
    .into();
    let (bytes, report) = compile(2, decoded, &bounds).unwrap();
    assert_eq!((report.instances, report.tiers), (64, [0, 0, 64, 0]));
    assert_eq!(
        bytes.len(),
        20 + 2 + "tree_tongyongshu_01".len() + 24 + 64 * 44
    );
    let found = reasons(&report.losses);
    for reason in [
        "map2: cap: more than 64 trees in a 100 m cell (6)",
        "trees: decode: no model for tree species 7 (1)",
        "trees: decode: no model for tree species 99 (1)",
    ] {
        assert!(found.contains(&reason.to_owned()), "{found:?}");
    }

    // The real map 2 is pinned to one revision of each table.
    let error = decode_heightfield(
        &mut tables,
        &Heightfield {
            trees: MAP2.trees,
            buildings: ("buildings", MAP2.buildings.1),
            stealth_list: false,
        },
        &species,
        &mut Decoded::default(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("unexpected CDN revision"), "{error}");
}

#[test]
fn a_tree_count_that_does_not_fit_is_an_error() {
    for count in [1u32, u32::MAX] {
        let data = count.to_le_bytes();
        let result = parse_trees(&data, &BTreeMap::new(), "t", &mut Decoded::default());
        assert!(result.is_err());
    }
}

#[test]
fn placements_stacked_at_different_heights_are_both_written() {
    // One prefab three times at one x and z. Only the last is within 5 cm of the first.
    let table = [
        vec![0xff],
        list(&[text("rock_y")]),
        list(&[]),
        list(&[
            record(0, [1.0, 0.0, 2.0], ONE, ZERO, 0),
            record(0, [1.0, 3.0, 2.0], ONE, ZERO, 0),
            record(0, [1.0, 0.01, 2.0], ONE, ZERO, 0),
        ]),
        list(&[]),
    ]
    .concat();
    let bounds = serde_json::from_str(BOUNDS).unwrap();
    let (bytes, report) = compile(6, parse(&table).unwrap(), &bounds).unwrap();
    assert_eq!(report.instances, 2);
    let heights: Vec<f32> = bytes[bytes.len() - 2 * 44..]
        .chunks(44)
        .map(|i| f32::from_le_bytes(i[4..8].try_into().unwrap()))
        .collect();
    assert_eq!(heights, [0.0, 3.0]);
}

/// A buildings table with one cell that holds one object, with or without the list of stealth
/// grass.
fn buildings_table(stealth_list: bool) -> Vec<u8> {
    let mut cell = vec![vec![0; 8], list(&[text("rock_y")]), list(&[]), list(&[])];
    if stealth_list {
        cell.push(list(&[vec![0; 42]]));
    }
    cell.push(list(&[record(0, [10.0, 0.0, 5.0], ONE, ZERO, 0)]));
    [
        vec![0xff],
        list(&[]),
        list(&[cell.concat()]),
        list(&[]),
        list(&[]),
    ]
    .concat()
}

#[test]
fn heightfield_maps_are_decoded_in_their_own_record_layouts() {
    let f = fixture(&[2, 4]);
    // The table of map 2 has no list of stealth grass, the one of map 4 has.
    let (old, new) = (buildings_table(false), buildings_table(true));
    let trees = list(&[tree([500.0, 0.0, 500.0], 3, 0)]);
    fs::write(f.options.inputs[0].join("old.oc"), &old).unwrap();
    fs::write(f.options.inputs[0].join("new.oc"), &new).unwrap();
    fs::write(f.options.inputs[1].join("trees.oc"), &trees).unwrap();
    fs::write(
        f.options.config.join("cfg.TreeCfg.json"),
        r#"{"records":[{"id":3,"name":"榆树"}]}"#,
    )
    .unwrap();
    fs::write(
        &f.options.bounds,
        r#"{"rock_y":[-2,-0.5,-2,2,1.5,2],"tree_tongyongshu_01":[-1,0,-1,1,4,1]}"#,
    )
    .unwrap();

    let digests = [md5_hex(&old), md5_hex(&new), md5_hex(&trees)];
    let map2 = Heightfield {
        trees: ("trees", &digests[2]),
        buildings: ("old", &digests[0]),
        stealth_list: MAP2.stealth_list,
    };
    let map4 = Heightfield {
        trees: ("trees", &digests[2]),
        buildings: ("new", &digests[1]),
        stealth_list: MAP4.stealth_list,
    };
    let reports = decode_pinned(&f.options, &map2, &map4).unwrap();
    assert_eq!(reports.len(), 2);
    for report in &reports {
        assert_eq!((report.tables, report.instances), (2, 2));
        let written = f
            .options
            .out_dir
            .join(format!("map{}_objects.bin", report.map_id));
        assert_eq!(&fs::read(written).unwrap()[..4], b"BZSO");
    }
}

#[test]
fn a_name_over_256_bytes_is_an_error() {
    let table = |len: usize| {
        let name = "a".repeat(len);
        [
            vec![0xff],
            list(&[text(&name)]),
            list(&[]),
            list(&[]),
            list(&[]),
        ]
        .concat()
    };
    parse(&table(256)).unwrap();
    let error = parse(&table(257)).unwrap_err();
    assert!(error.contains("257 bytes"), "{error}");
}
