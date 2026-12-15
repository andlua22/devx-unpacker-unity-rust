"""Restore SceneInfo placements only; import_native_map_terrain.py owns the ground meshes."""

import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile

import import_sceneinfo_world as world


MAPS = {
    2: (('trees_Map2.oc', '1419c972c4f6d3282def5d5e7e39b649'), ('I-081matou.oc', 'b33a756dc1ec498308f18badeda11da7')),
    4: (('trees_MobaMap.oc', '79865dc5d0b7af03b72cd80f72cc6e84'), ('M-016matou.oc', '223a65991cd8a2b632a904a652191c63')),
}
TREE_MODELS = {'榆树': 'tongyongshu_01', '白桦树': 'baihuashu_01', '高杉树': 'gaoshanshu_01',
               '松树': 'songshu_01', '枯树': 'kushu_01', '铁树': 'redaishu_01', '棕榈树': 'zonglvshu_01',
               '竹子': 'zhuzi_01', '白杨树': 'tongyongshu_02', '仙人掌': 'plant_xianrenzhang_01'}


def source(directory, name, digest):
    path = directory / name
    if hashlib.md5(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f'Unexpected CDN revision: {name}')
    return path


def install_placements(directory):
    bounds = json.loads(world.PREFAB_META_CACHE.read_bytes())
    tree_cfg = json.loads((world.ASSETS_DIR / 'config/cfg.TreeCfg.json').read_bytes())['records']
    species = {row['id']: TREE_MODELS.get(row['name']) for row in tree_cfg}
    for map_id, (trees, monument) in MAPS.items():
        objects = world.parse_oc_file(source(directory, *monument), has_stealth_list=map_id != 2)
        data = source(directory, *trees).read_bytes()
        count, = struct.unpack_from('<I', data)
        if len(data) != 4 + count * struct.calcsize('<fffBI'):
            raise ValueError(f'Invalid tree records: {trees[0]}')
        for east, ground, north, tree_id, instance in struct.iter_unpack('<fffBI', data[4:]):
            if stem := species.get(tree_id):
                stem = stem if stem.startswith('plant_') else 'tree_' + stem
                objects.append(('tree', stem, (east, ground, north), (1, 1, 1), (0, instance % 360, 0)))
        world.write_map_binary(map_id, objects, bounds)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sources', nargs='?', type=Path, help='Offline DevX sceneinfo directory')
    args = parser.parse_args()
    if args.sources:
        install_placements(args.sources)
    else:
        with tempfile.TemporaryDirectory() as temp:
            paths = [f'sceneinfo/{name}' for pair in MAPS.values() for name, _ in pair]
            subprocess.run([world.CLI, 'download-cdn', world.ROOT / 'test/lite4.0.apk', temp,
                            '--mode', 'full', '--filter', '|'.join(paths)], check=True)
            install_placements(Path(temp) / 'sceneinfo')
