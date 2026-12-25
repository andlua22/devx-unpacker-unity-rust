"""Install exact native hand props and optic sprites without re-exporting the game."""
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import zipfile

GAME = Path(__file__).resolve().parents[1]
ROOT = GAME.parent
CLI = ROOT / 'devx_unity_rust/target/release/devx_cli'
ASSETS = GAME / 'assets'


def main():
    manifest_path = ASSETS / 'manifest.json'
    manifest = json.loads(manifest_path.read_text())
    scopes = ASSETS / 'ui/scopes'
    scopes.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch, zipfile.ZipFile(ROOT / 'test/lite4.0.apk') as apk:
        work = Path(scratch)
        for stem in ('wq_tiechui_10001', 'wq_tuzhishouqiang_1', 'wq_vss_1_10001'):
            member = f'assets/model/{stem}.ab'
            bundle = work / f'{stem}.ab'
            bundle.write_bytes(apk.read(member))
            relative = f'models/{stem}.glb'
            exported = work / f'{stem}.glb'
            subprocess.run([CLI, 'export-glb', bundle, exported, '--zero-root', '--skip-secondary-lods', '--max-tex', '512',
                            '--profile', Path(__file__).with_name('pipeline.yaml')], check=True)
            with exported.open('rb') as source:
                header = source.read(20)
                doc = json.loads(source.read(struct.unpack_from('<I', header, 12)[0]))
            meshes = doc['meshes']
            triangles = sum(doc['accessors'][prim['indices']]['count'] // 3 for mesh in meshes for prim in mesh['primitives'])
            if not triangles:
                raise ValueError(f'Empty mesh for {stem}')
            entry = dict(name=stem, asset_path=relative, source_bundle=member, triangle_count=triangles,
                         animation_names=[anim['name'] for anim in doc.get('animations', [])])
            for field, key in [('node', 'nodes'), ('mesh', 'meshes'), ('skin', 'skins'), ('material', 'materials'),
                               ('texture', 'textures'), ('animation', 'animations')]:
                entry[f'{field}_count'] = len(doc.get(key, []))
            props = manifest['props']
            index = next((idx for idx, prop in enumerate(props) if prop['name'] == stem), len(props))
            props[index:index + 1] = [entry]
            shutil.copyfile(exported, ASSETS / relative)

        stadia = work / 'jing_zhunxing.ab'
        stadia.write_bytes(apk.read('assets/icon/jing_zhunxing.ab'))
        for bundle, names in [(stadia, ['sibei_720', 'babei_720']),
                              (ROOT / 'test/cdn-2026-12-25/lite/uiatlas/gun_sight.ab', ['sight_vss'])]:
            output = work / bundle.stem
            subprocess.run([CLI, 'unpack', bundle, output, '--class', 'Sprite', '--tex', 'png'], check=True)
            for name in names:
                sprite, = output.rglob(f'{name}.png')
                shutil.copyfile(sprite, scopes / sprite.name)
    temporary = manifest_path.with_suffix('.json.tmp')
    temporary.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + '\n')
    temporary.replace(manifest_path)


if __name__ == '__main__':
    main()
