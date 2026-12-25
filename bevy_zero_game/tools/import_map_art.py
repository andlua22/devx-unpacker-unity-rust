"""Archive original map PNGs and install only the bindings for the mounted worlds."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / 'test/cdn-2026-12-25/map_art'
CLI = ROOT / 'devx_unity_rust/target/release/devx_cli'
TABLES = ['cfg/cfg.MapCfg.oc', 'cfg/cfg.MultiTextureCfg.oc', 'cfg/cfg.MapIconCfg.oc']
MARKS = 'icon/mapmarks.ab'
LOCALE = 'cfg/cfg.MultiLanguageCfg.oc'
LOCALE_HASH = 'e91a87b8ba97493ca19bb1159e323024dede1ba39531751483ef756fa6ee57f1'
PANELS = ['ui/battlemappanel.ab', 'ui/battleminimap.ab', 'uiatlas/battlemappanel.ab']
ARCHIVES = {'lite': '34c2df2a7b87b3fa65abb6c9b74cb8f18fa7db1f707fa4425687b7ae3260974e',
            'full': '809b4c4a4ffbdf5eb0f56c266812f1353eb0591ff58dc6bb5d6c2854bb05e2b7'}
RELEASES = {
    'lite': ('3.18.0.104', 'ae3616ac976d9fb23a44639a7e0fba0ac52a1599c04115b2673c1d141ef9cd40'),
    'full': ('3.33.0.26', 'c20e6fadcfc0720b050daa7e12008235d49eabedccf783016a4f815eb0c546c1'),
}
BINDINGS = {
    1: ('lite', 836, 'Texture2D/map_map1.png'),
    2: ('full', 837, 'assets/ui/texture/haiwai/map/map_map2new.png'),
    3: ('lite', 290, 'Texture2D/Map_map_jd_yw.png'),
    4: ('full', 357, 'Texture2D/Map_map_hldj_zw.png'),
    5: ('lite', 839, 'Texture2D/map_map5.png'),
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write_json(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2, sort_keys=True) + '\n')


def complete_archive(dest, edition):
    paths = [*(dest / 'texture').glob('map_map*.ab'), *(dest / name for name in [*TABLES, *PANELS, 'markers/' + MARKS])]
    if edition == 'lite':
        paths.append(dest / 'locale' / LOCALE)
    if not all(path.is_file() for path in paths):
        return False
    snapshot = ''.join(f'{path.relative_to(dest).as_posix()}\t{digest(path.read_bytes())}\n' for path in sorted(paths))
    return digest(snapshot.encode()) == ARCHIVES[edition]


def download_archive(apk, cli, cache):
    for edition in RELEASES:
        dest = cache / edition
        if complete_archive(dest, edition):
            print(f'{edition}: verified complete DevX CDN cache')
            continue
        config = 'terrain_cdn.txt' if edition == 'full' else 'lite_map_cdn.txt'
        batches = [(dest, ['texture/map_map', *PANELS, *TABLES]), (dest / 'markers', [MARKS])]
        if edition == 'lite':
            batches.append((dest / 'locale', [LOCALE]))
        for folder, filters in batches:
            subprocess.run([cli, 'download-cdn', apk, folder, '--address-config', Path(__file__).with_name(config),
                            '--mode', 'full', '--jobs', '4',
                            '--filter', '|'.join(filters)], check=True)
            if json.loads((folder / 'cdn_manifest_summary.json').read_bytes())['report']['failed']:
                raise ValueError(f'Incomplete DevX download in {folder}')
        if not complete_archive(dest, edition):
            raise ValueError(f'{edition}: archive differs from the verified CDN release')


class TableReader(io.BytesIO):
    def values(self, fmt):
        return struct.unpack('<' + fmt, self.read(struct.calcsize('<' + fmt)))

    def string(self):
        length, = self.values('i')
        if length < 0 or length > self.getbuffer().nbytes - self.tell():
            raise ValueError('Invalid OC string length')
        return self.read(length).decode()

    def pair(self):
        return [float(value) for value in self.string().split('|')]


def texture_paths(data):
    stream = TableReader(data)
    result = {}
    while stream.tell() < len(data):
        pid, count = stream.values('ii')
        result[pid] = {stream.string() for _ in range(count)}
    return result


def map_bindings(data, edition):
    stream, result = TableReader(data), {}
    while stream.tell() < len(data):
        map_id, = stream.values('i')
        stream.string()
        length, = stream.values('i')
        if edition == 'full':
            stream.values('i')
        stream.string()
        size, offset = stream.values('ii')
        stream.string()
        cell = stream.string()
        stream.string()
        stream.values('iiii')
        stream.string()
        pid, = stream.values('i')
        stream.values('Biiii')
        stream.string()
        stream.string()
        if edition == 'full':
            stream.values('i')
        result[map_id] = (pid, cell, dict(length=length, mapSize=size, offset=offset))
    return result


def static_landmarks(data, edition, map_id):
    stream = TableReader(data)
    rows = []
    while stream.tell() < len(data):
        key, world = stream.values('ii')
        mode, variant = stream.values('ii') if edition == 'full' else (0, 0)
        kind, = stream.values('i')
        image, text = stream.string(), stream.string()
        font_size, style = stream.values('ii')
        color = stream.string()
        width, height = stream.values('ff')
        stream.values('ii' if edition == 'full' else 'i')
        primary, localized = stream.pair(), stream.pair()
        stream.values('i')
        visible = stream.pair()
        if edition == 'full':
            stream.values('ii')
        if world == map_id and (mode, variant) == (0, 0):
            rows.append(dict(id=key, mapId=world, type=kind, image=image, text=text, fontSize=font_size,
                             fontStyle=style, color=color, width=width, height=height, pos1=primary,
                             pos2=localized, visibleScale=visible))
    return rows


def add_map_translations(rows, path):
    if not path.is_file():
        raise FileNotFoundError(f'Missing {path}; run import_map_art.py --download')
    data = path.read_bytes()
    if digest(data) != LOCALE_HASH:
        raise ValueError(f'{path} does not match the pinned Lite localization revision')
    wanted = {row['text'] for row in rows if row['type'] == 2}
    stream, found = TableReader(data), {}
    while stream.tell() < len(data) and len(found) < len(wanted):
        key = stream.string()
        count, = stream.values('i')
        languages = [stream.string() for _ in range(count)]
        if key in wanted:
            found[key] = languages
    for row in rows:
        if row['type'] == 2:
            row['languages'] = found[row['text']]


def pinned_inputs(edition, cache, apk, cdn_dir, manifest):
    textures = [f'texture/{Path(obj).stem.lower()}.ab' for release, _, obj in BINDINGS.values() if release == edition]
    files, missing, hashes = {}, {}, {}
    for name in sorted([*textures, *TABLES, MARKS]):
        path = cache / edition / ('markers' if name == MARKS else '') / name
        if path.is_file():
            data = path.read_bytes()
        else:
            if edition == 'lite' and apk is not None and 'assets/' + name in apk.NameToInfo:
                data = apk.read('assets/' + name)
            elif name in manifest and (cdn_dir / name).is_file():
                data = (cdn_dir / name).read_bytes()
                record = manifest[name]
                if len(data) != record['size'] or hashlib.md5(data).hexdigest() != record['md5'].lower():
                    raise ValueError(f'{name} does not match FileList.txt')
            else:
                raise FileNotFoundError(f'Missing {path}; run import_map_art.py --download')
            missing[path] = data
        files[name], hashes[name] = path, digest(data)
    snapshot = ''.join(f'{name}\t{sha}\n' for name, sha in hashes.items())
    if digest(snapshot.encode()) != RELEASES[edition][1]:
        raise ValueError(f'{edition}: map configs, mapmarks and selected textures do not match the pinned edition')
    for path, data in missing.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    return files


def unpack(cli, bundle, output, kind):
    subprocess.run([cli, 'unpack', bundle, output, '--class', kind, '--tex', 'png'], check=True,
                   stdout=subprocess.DEVNULL)
    images = sorted(output.rglob('*.png'))
    if not images:
        raise ValueError(f'{bundle}: DevX exported no {kind} PNGs')
    return images


def import_map_art(apk_path, assets, cli, cdn_dir=None, cache=CACHE, download=False):
    if download:
        download_archive(apk_path, cli, cache)
    manifest = {} if cdn_dir is None else {row['path']: row for row in
                                           json.loads((cdn_dir / 'FileList.txt').read_bytes())['files']}
    mounted = {row['id']: row for row in json.loads((assets / 'config/cfg.MapCfg.json').read_bytes())['records']}
    lite_table = 'config/cfg.MapIconCfg.json'
    lite_rows = json.loads((assets / lite_table).read_bytes())['records']
    catalog, archive = {}, {}
    with tempfile.TemporaryDirectory(dir=assets) as temp:
        stage = Path(temp)
        install = stage / 'install'
        maps = install / 'ui/maps'
        maps.mkdir(parents=True)
        for edition, (revision, _) in RELEASES.items():
            folder = cache / edition
            if edition == 'lite' and apk_path.is_file():
                with zipfile.ZipFile(apk_path) as apk:
                    files = pinned_inputs(edition, cache, apk, cdn_dir, manifest)
            else:
                files = pinned_inputs(edition, cache, None, cdn_dir, manifest)
            bindings = map_bindings(files[TABLES[0]].read_bytes(), edition)
            textures = texture_paths(files[TABLES[1]].read_bytes())
            exported = {}
            sprites = {}
            for bundle in [*sorted((folder / 'texture').glob('map_map*.ab')), files[MARKS]]:
                markers = bundle == files[MARKS]
                dest = folder / ('markers/png' if markers else 'png')
                unpacked = stage / edition / bundle.stem
                for image in unpack(cli, bundle, unpacked, 'Sprite' if markers else 'Texture2D'):
                    relative = image.relative_to(unpacked)
                    archived = dest / relative
                    key = archived.relative_to(cache).as_posix()
                    if key in archive:
                        raise ValueError(f'Ambiguous DevX container path: {key}')
                    archived.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(image, archived)
                    archive[key] = dict(kind='Sprite' if markers else 'Texture2D', bundle=bundle.relative_to(cache).as_posix(),
                                        sha256=digest(image.read_bytes()))
                    if markers:
                        sprites[image.stem] = image
                    else:
                        exported[bundle.stem, relative.as_posix()] = image
            for map_id, (release, pid, obj) in BINDINGS.items():
                if release != edition:
                    continue
                stem = Path(obj).stem.lower()
                config_pid, scene_cell, projection = bindings[map_id]
                if ((config_pid, scene_cell) != (mounted[map_id]['smallMapPID'], mounted[map_id]['sceneCellListFile'])
                        or config_pid != pid or textures[pid] != {stem}):
                    raise ValueError(f'Map {map_id}: unexpected smallMapPID / MultiTextureCfg binding')
                image = exported[stem, obj]
                data = image.read_bytes()
                if data[:8] != b'\x89PNG\r\n\x1a\n' or data[12:16] != b'IHDR':
                    raise ValueError(f'{obj} is not a DevX PNG')
                width, height = struct.unpack_from('>II', data, 16)
                bundle = f'texture/{stem}.ab'
                entry = dict(pid=pid, texture=stem, object_name=image.stem, edition=edition, revision=revision,
                             source=bundle, export_path=obj, width=width, height=height, projection=projection,
                             bundle_sha256=digest(files[bundle].read_bytes()), png_sha256=digest(data))
                if map_id in (1, 2, 5):
                    rows = static_landmarks(files[TABLES[2]].read_bytes(), edition, map_id)
                    if edition == 'full':
                        add_map_translations(rows, cache / 'lite/locale' / LOCALE)
                        table, atlas = f'ui/maps/{stem}.pois.json', 'ui/maps/full-mapmarks'
                        write_json(install / table, dict(records=rows))
                    else:
                        installed_rows = {row['id']: row for row in lite_rows if row['mapId'] == map_id}
                        if len(installed_rows) != len(rows) or any(installed_rows.get(row['id'], {}).get(key) != value
                                                                   for row in rows for key, value in row.items()):
                            raise ValueError(f'Map {map_id}: {lite_table} differs from the native map icon table')
                        table, atlas = lite_table, 'ui/icons/mapmarks'
                    (install / atlas).mkdir(parents=True, exist_ok=True)
                    for name in {row['image'] for row in rows if row['type'] == 1}:
                        shutil.copyfile(sprites[name], install / atlas / (name + '.png'))
                    entry['landmarks'] = dict(table=table, atlas=atlas, count=len(rows),
                                              cfg_sha256=digest(files[TABLES[2]].read_bytes()),
                                              atlas_sha256=digest(files[MARKS].read_bytes()))
                    if edition == 'full':
                        entry['landmarks'].update(locale_source=f'lite/locale/{LOCALE}', locale_sha256=LOCALE_HASH)
                catalog[map_id] = entry
                archive[f'{edition}/png/{obj}']['playable_map_id'] = map_id
                shutil.copyfile(image, maps / (stem + '.png'))
        for src in install.rglob('*'):
            if src.is_file():
                dst = assets / src.relative_to(install)
                dst.parent.mkdir(parents=True, exist_ok=True)
                src.replace(dst)
        write_json(stage / 'sources.json', catalog)
        (stage / 'sources.json').replace(assets / 'ui/maps/sources.json')
        write_json(cache / 'index.json', archive)
    print(f'{len(archive)} original PNGs indexed in {cache}; installed maps {sorted(catalog)}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--apk', type=Path, default=ROOT / 'test/lite4.0.apk')
    parser.add_argument('--cdn-dir', type=Path, help='Local official distribution with FileList.txt')
    parser.add_argument('--cache', type=Path, default=CACHE)
    parser.add_argument('--download', action='store_true', help='Fetch both official editions via devx_cli download-cdn')
    args = parser.parse_args()
    import_map_art(args.apk, ROOT / 'bevy_zero_game/assets', CLI, args.cdn_dir, args.cache, args.download)
