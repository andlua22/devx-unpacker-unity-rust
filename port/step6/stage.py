# python3 -I stage.py STAGED_assets NEW_assets (--new | name...) [--into=build_parts]
# Copies the picked entries' files (GLB, WAV or panel JSON with its images, hierarchy sidecar,
# clips.json) from an export into the staged tree and updates its manifest. --new picks every entry whose file the tree has not.
# Updates entries where they are and appends new ones at the end. Never reorders: the profile
# saves positions in manifest.props (equipped_prop_idx, bag_prop_indices).
import filecmp, json, os, shutil, sys
dst, src, args = sys.argv[1], sys.argv[2], sys.argv[3:]
into = next((a[7:] for a in args if a.startswith('--into=')), None)
new_only = '--new' in args
want = {a for a in args if not a.startswith('--')}
a = json.load(open(os.path.join(dst, 'manifest.json')))
b = json.load(open(os.path.join(src, 'manifest.json')))
arrays = ['characters', 'props', 'build_parts', 'world_props', 'audio', 'ui_panels']
# Audio is matched by file (two clips can share a name), panels and models by name.
def key(k, e):
    if k == 'audio':
        return (k, e['asset_path'])
    return (k if k == 'ui_panels' else 'model', e['name'])
where = {key(k, e): (k, i) for k in arrays for i, e in enumerate(a.get(k, []))}
seen, count, clash = set(), 0, []
def copy(f):
    global count
    os.makedirs(os.path.dirname(os.path.join(dst, f)), exist_ok=True)
    shutil.copy2(os.path.join(src, f), os.path.join(dst, f))
    count += 1
for k in arrays:
    for e in b.get(k, []):
        path = e['asset_path']
        if new_only:
            if os.path.exists(os.path.join(dst, path)):
                continue
        elif e['name'] not in want:
            continue
        seen.add(e['name'])
        for f in (path, e.get('hierarchy'), os.path.splitext(path)[0] + '.clips.json'):
            if f and os.path.isfile(os.path.join(src, f)):
                copy(f)
        if k == 'ui_panels':
            doc = json.load(open(os.path.join(src, path)))
            for f in sorted({t['asset_path'] for t in doc.get('textures', []) if t.get('asset_path')}):
                if not os.path.exists(os.path.join(dst, f)):
                    copy(f)
                elif not filecmp.cmp(os.path.join(src, f), os.path.join(dst, f), False):
                    clash.append(f)  # never overwrite another image: stage again and use port install
        at = where.get(key(k, e))
        if at:
            a[at[0]][at[1]] = e
        else:
            to = into if into and k not in ('audio', 'ui_panels') else k
            a.setdefault(to, []).append(e)
            where[key(k, e)] = (to, len(a[to]) - 1)
json.dump(a, open(os.path.join(dst, 'manifest.json'), 'w'), ensure_ascii=False, indent=2)
print('entries', len(seen), 'files', count, 'not in the export', sorted(want - seen), 'image clash', clash[:20])
sys.exit(1 if want - seen or clash or (new_only and not seen) else 0)
