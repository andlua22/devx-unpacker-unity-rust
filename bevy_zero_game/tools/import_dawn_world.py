#!/usr/bin/env python3
"""Place the objects of Land of Dawn (map 2) from the revision its terrain comes from.

The Lite client does not ship map 2: its CDN has no I- terrain chunk. The trees and the harbour
table that it does list are leftovers of an older Dawn, whose trees stand up to hundreds of
metres off today's ground. The ground comes from the native CDN (import_native_map_terrain.py),
so the placements come from there too: one sceneinfo/I-nnn.oc per chunk, as on maps 1, 3 and 5.

    python3 -B import_dawn_world.py <new dir> --download

Downloads into <new dir>, exports the prefabs that assets/world_prefabs lacks (it never replaces
a model that is there) and writes
assets/sceneinfo/map2_objects.bin. devx_cli reads the bundles; this only fetches and arranges.
Without --download it reads what an earlier run left in <new dir>.
"""
import argparse
import concurrent.futures
import json
from pathlib import Path
import shutil
import subprocess

import import_sceneinfo_world as world


TOOLS = Path(__file__).resolve().parent
TABLES = [f'sceneinfo/I-{index:03}.oc' for index in range(1, 197)]


def download(dest, paths):
    command = [world.CLI, 'download-cdn', world.APK_PATH, dest, '--mode', 'full', '--jobs', '6',
               '--address-config', TOOLS / 'terrain_cdn.txt']
    for path in paths:
        command += ['--filter', path]
    subprocess.run(command, check=True)


def read_tables(directory):
    items = []
    for path in TABLES:
        items += world.parse_oc_file(directory / path)
    return items


def dependencies(manifest, roots):
    """The bundles that `roots` need, by the AssetBundleManifest that devx_cli dumps."""
    text = subprocess.run([world.CLI, 'inspect', manifest, '--dump', 'AssetBundleManifest', '--all-bundles'],
                          check=True, capture_output=True, text=True).stdout
    data = json.loads(text[text.index('\n{') + 1:text.rindex('\n}') + 2])
    names = dict(data['AssetBundleNames'])
    needs = {key: value['AssetBundleDependencies'] for key, value in data['AssetBundleInfos']}
    ids = {name: key for key, name in names.items()}
    found = set()
    stack = [ids[root] for root in roots if root in ids]
    while stack:
        key = stack.pop()
        if key not in found:
            found.add(key)
            stack += needs.get(key, [])
    wanted = ('sceneprefab/', 'scenetexture/', 'partinfo_mesh/', 'partinfo_material/', 'shader/')
    return sorted(names[key] for key in found if names[key].startswith(wanted))


def fetch(work, stems):
    """Puts the bundles of the prefabs `stems` and all they need into <work>/bundles."""
    bundles = work / 'bundles'
    download(bundles, ['StreamingAssets'])
    paths = dependencies(bundles / 'StreamingAssets', [f'sceneprefab/{stem}.ab' for stem in stems])
    download(bundles, paths)


def export(work, stems, bounds):
    """Exports each prefab of `stems` from <work>/bundles; returns those without a model."""
    failed = []
    jobs = [(str(world.CLI), str(work / 'bundles'), str(world.WORLD_PREFABS_DIR / f'{stem}.glb'), stem)
            for stem in stems]
    with concurrent.futures.ProcessPoolExecutor(max_workers=4) as pool:
        for stem, box, error in pool.map(world._export_one_worker, jobs):
            if box is None:
                failed.append((stem, error))
            else:
                bounds[stem] = box
    return failed


def measure(work, stem):
    """The bounds of an installed model, read from a copy: the file itself stays as it is."""
    copy = work / 'measure.glb'
    shutil.copyfile(world.WORLD_PREFABS_DIR / f'{stem}.glb', copy)
    box = world.postprocess_prefab_glb(copy, stem)
    copy.unlink(missing_ok=True)
    return box


def install(work, fetching):
    if fetching:
        download(work / 'tables', TABLES)
    items = read_tables(work / 'tables')
    bounds = json.loads(world.PREFAB_META_CACHE.read_bytes())
    stems = sorted({world.PREFAB_ALIASES.get(item[1], item[1]) for item in items} - bounds.keys())
    # The game loads loot boxes and plants by name too: a model that is already there is kept.
    present = [stem for stem in stems if (world.WORLD_PREFABS_DIR / f'{stem}.glb').is_file()]
    for stem in present:
        if box := measure(work, stem):
            bounds[stem] = box
    stems = [stem for stem in stems if stem not in present]
    if stems or present:
        if fetching:
            fetch(work, stems)
        for stem, error in export(work, stems, bounds):
            print(f'no model: {stem}: {error}')
        world.PREFAB_META_CACHE.write_text(json.dumps(bounds, indent=2, sort_keys=True))
    world.write_map_binary(2, items, bounds)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path, help='Directory for the downloads')
    parser.add_argument('--download', action='store_true', help='Fetch from the native CDN first')
    args = parser.parse_args()
    install(args.work.resolve(), args.download)
