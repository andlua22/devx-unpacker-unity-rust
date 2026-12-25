"""Install the original Land of Dawn and Firepower terrain using DevX CLI only."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / 'devx_unity_rust/target/release/devx_cli'
ASSETS = ROOT / 'bevy_zero_game/assets'
MAPS = {'i': (196, 'scenecell_map3'), 'm': (36, 'scenecell_mapmoba')}
SNAPSHOT = '5ca0bdd7c4f8ac8a5944e0bc5ec4acaf9bbf04f84ed05b9fcc44fc0c3c91d415'
LAYERS = {'building_yuanyoujidi_dizhuan', 'terrain_shuinidi_03'}
for surface in ('gancao', 'grass', 'rock canyon', 'rock rough', 'sand', 'snow', 'soil', 'tudi'):
    LAYERS.update((surface + '_b', surface + '_n'))
for surface in ('terrain_rock_08', 'terrain_sulphur_01', 'terrain_sulphur_02'):
    LAYERS.update((surface, surface + '_n'))


def inspect_chunk(path):
    with path.open('rb') as glb:
        magic, version, _, size, kind = struct.unpack('<4sIIII', glb.read(20))
        if (magic, version, kind) != (b'glTF', 2, 0x4e4f534a):
            raise ValueError(f'Invalid DevX GLB: {path}')
        doc = json.loads(glb.read(size))
    images = set()

    def image_uri(index):
        uri = doc['images'][doc['textures'][index]['source']]['uri']
        if not re.fullmatch(r'textures/[\w-]+\.png', uri) or not (path.parent / uri).is_file():
            raise ValueError(f'{path.name}: missing external texture {uri}')
        images.add(uri)
        return uri

    for mesh in doc['meshes']:
        for primitive in mesh['primitives']:
            if 'TEXCOORD_0' not in primitive['attributes']:
                raise ValueError(f'{path.name}: ground has no UVs')
            profile = doc['materials'][primitive['material']]['extras']['devx_terrain']
            layers = profile['layers']
            if len(layers) not in (3, 4) or profile['shader'] != f'_URP/TerrainMeshBase/{len(layers)} Textures':
                raise ValueError(f'{path.name}: incomplete terrain material')
            if image_uri(profile['control_texture']) != profile['control_uri']:
                raise ValueError(f'{path.name}: control mask mismatch')
            for index, layer in enumerate(layers):
                if (layer['source_property'] != f'_Splat{index}' or layer['scale'] <= 0 or
                        image_uri(layer['texture']) != layer['uri']):
                    raise ValueError(f'{path.name}: invalid splat layer {index}')
                if layer['normal_texture'] is not None:
                    image_uri(layer['normal_texture'])
    if not images:
        raise ValueError(f'{path.name}: no native ground material')
    return images


def install(cache, download=False):
    chunks = {f'{prefix}-{index:03}' for prefix, (count, _) in MAPS.items() for index in range(1, count + 1)}
    bindings = {f'gameconfig/{grid}.obj' for _, grid in MAPS.values()}
    sources = sorted({f'scene/{name}.ab' for name in chunks} | {f'scenetexture/{layer}.ab' for layer in LAYERS}
                     | {'shader/shaders.ab'} | bindings)
    if download:
        cache.mkdir(parents=True, exist_ok=True)
        subprocess.run([CLI, 'download-cdn', cache, cache, '--address-config', Path(__file__).with_name('terrain_cdn.txt'),
                        '--mode', 'full', '--jobs', '6', '--filter', '|'.join(sources)], check=True)
    manifest_path = ASSETS / 'manifest.json'
    manifest = json.loads(manifest_path.read_bytes())
    with tempfile.TemporaryDirectory(dir=ASSETS) as temp:
        stage = Path(temp)
        bundle_dir = stage / 'bundles'
        snapshot = hashlib.sha256()
        for name in sources:
            data = (cache / name).read_bytes()
            snapshot.update(f'{name}\t{hashlib.sha256(data).hexdigest()}\n'.encode())
            dest = bundle_dir / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_bytes(data)
        if snapshot.hexdigest() != SNAPSHOT:
            raise ValueError('Terrain bundles, shader, texture layers and scene cells must match the same pinned CDN revision')

        export = stage / 'export'
        subprocess.run([CLI, 'export-bevy', bundle_dir, export, '--assets-only', '--scene', 'scene/i-', '--scene', 'scene/m-',
                        '--max-scenes', str(len(chunks)), '--max-chars', '0', '--max-props', '0', '--max-audio', '0',
                        '--max-fonts', '0', '--max-ui-sprites', '0', '--max-ui-panels', '0',
                        '--profile', Path(__file__).with_name('pipeline.yaml')], check=True)
        output = export / 'assets'
        entries = json.loads((output / 'manifest.json').read_bytes())['scenes']
        if len(entries) != len(chunks) or {entry['name'] for entry in entries} != chunks:
            raise ValueError('DevX did not export every original terrain chunk')
        files = set()
        for entry in entries:
            name = entry['name']
            path = f'scenes/{name}.glb'
            if entry['asset_path'] != path or not entry['source_bundle'].startswith(f'scene/{name}.ab/'):
                raise ValueError(f'{name}: incorrect source bundle or path')
            files.add(path)
            files.update('scenes/' + uri for uri in inspect_chunk(output / path))
        for prefix, (_, grid) in MAPS.items():
            cells = json.loads((bundle_dir / f'gameconfig/{grid}.obj').read_bytes())['sceneList']
            if {name.lower() for cell in cells for name in cell['smallSceneList']} != {name for name in chunks if name.startswith(prefix)}:
                raise ValueError(f'{grid}: scene cell bindings do not match exported chunks')
            path = f'config/{grid}.json'
            (output / path).parent.mkdir(exist_ok=True)
            (output / path).write_text(json.dumps({'cells': cells}, separators=(',', ':')) + '\n')
            files.add(path)
        manifest['scenes'] = [entry for entry in manifest['scenes'] if entry['name'] not in chunks] + sorted(entries, key=lambda entry: entry['name'])
        (output / 'manifest.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n')
        for path in sorted(files):
            (ASSETS / path).parent.mkdir(parents=True, exist_ok=True)
            (output / path).replace(ASSETS / path)
        (output / 'manifest.json').replace(manifest_path)
    print(f'Installed {len(entries)} verified native chunks ({sum(entry["triangle_count"] for entry in entries):,} triangles).')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('cache', type=Path, help='Directory for the DevX CDN bundle cache')
    parser.add_argument('--download', action='store_true', help='Fetch missing original bundles with devx_cli download-cdn')
    args = parser.parse_args()
    install(args.cache, args.download)
