# python3 -I glbcmp.py OLD_models_dir NEW_models_dir   (exit 1 on a regression)
import collections, json, os, struct, sys
def load(p):
    b = open(p, 'rb').read()
    assert b[:4] == b'glTF', p
    n = struct.unpack_from('<I', b, 12)[0]
    return json.loads(b[20:20 + n]), b[28 + n:]
def tris(j):
    return sum(j['accessors'][p['indices']]['count'] // 3
               for m in j.get('meshes', []) for p in m['primitives'] if 'indices' in p)
def names(j, key):
    return collections.Counter(x.get('name', '') for x in j.get(key, []))
def dark_colours(j, blob):
    # RGB darkens every material; alpha counts where the material is not OPAQUE.
    fmt = {5126: ('f', 4, 1.0), 5121: ('B', 1, 255.0), 5123: ('H', 2, 65535.0)}
    out = 0
    for m in j.get('meshes', []):
        for p in m['primitives']:
            i = p['attributes'].get('COLOR_0')
            if i is None:
                continue
            a = j['accessors'][i]; v = j['bufferViews'][a['bufferView']]
            c, size, top = fmt[a['componentType']]
            k = {'VEC3': 3, 'VEC4': 4}[a['type']]
            at = v.get('byteOffset', 0) + a.get('byteOffset', 0)
            step = v.get('byteStride', k * size)
            mat = j['materials'][p['material']] if 'material' in p else {}
            used = 4 if k == 4 and mat.get('alphaMode', 'OPAQUE') != 'OPAQUE' else 3
            out += any(min(struct.unpack_from('<%d%s' % (used, c), blob, at + n * step)) / top < 0.99
                       for n in range(a['count']))
    return out
def spins(j):
    return sum('devx_auto_rotation' in (n.get('extras') or {}) for n in j.get('nodes', []))
def bbox(j):
    # Bounds of the mesh nodes in the scene, from the accessor min/max.
    def mul(a, b):
        return [[sum(a[r][i] * b[i][c] for i in range(4)) for c in range(4)] for r in range(4)]
    def local(n):
        if 'matrix' in n:
            return [[n['matrix'][c * 4 + r] for c in range(4)] for r in range(4)]
        x, y, z, w = n.get('rotation', [0, 0, 0, 1])
        s, t = n.get('scale', [1, 1, 1]), n.get('translation', [0, 0, 0])
        rot = [[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
               [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
               [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]]
        return [[rot[r][c] * s[c] for c in range(3)] + [t[r]] for r in range(3)] + [[0, 0, 0, 1]]
    lo, hi = [float('inf')] * 3, [float('-inf')] * 3
    stack = [(i, [[int(r == c) for c in range(4)] for r in range(4)])
             for i in j['scenes'][j.get('scene', 0)]['nodes']]
    while stack:
        i, up = stack.pop()
        n = j['nodes'][i]
        m = mul(up, local(n))
        stack += [(c, m) for c in n.get('children', [])]
        for p in j['meshes'][n['mesh']]['primitives'] if 'mesh' in n else []:
            a = j['accessors'][p['attributes']['POSITION']]
            for k in range(8):
                v = [(a['max'] if k >> d & 1 else a['min'])[d] for d in range(3)] + [1]
                for r in range(3):
                    q = sum(m[r][c] * v[c] for c in range(4))
                    lo[r], hi[r] = min(lo[r], q), max(hi[r], q)
    return lo + hi
def roots(j):
    top = j['nodes'][j['scenes'][j.get('scene', 0)]['nodes'][0]]
    kids = [j['nodes'][i] for i in top.get('children', [])]
    return [(n.get('name'), n.get('translation'), n.get('rotation'), n.get('scale')) for n in kids]
old, new = sys.argv[1], sys.argv[2]
bad = 0
for f in sorted(os.listdir(new)):
    if not f.endswith('.glb'):
        continue
    if not os.path.isfile(os.path.join(old, f)):
        print('NEW ', f); continue
    (a, _), (b, blob) = load(os.path.join(old, f)), load(os.path.join(new, f))
    fail = {}
    for key in ('nodes', 'animations', 'materials'):
        lost = names(a, key) - names(b, key)
        if lost: fail['lost_' + key] = list(lost)[:8]
    if tris(b) < tris(a): fail['triangles'] = (tris(a), tris(b))
    if len(b.get('skins', [])) < len(a.get('skins', [])): fail['skins'] = 'fewer'
    if len(b.get('images', [])) < len(a.get('images', [])): fail['images'] = (len(a['images']), len(b.get('images', [])))
    if spins(b) < spins(a): fail['auto_rotation'] = (spins(a), spins(b))
    if roots(a) != roots(b): fail['root_transform'] = (roots(a)[:2], roots(b)[:2])
    p, q = bbox(a), bbox(b)
    size = max(p[d + 3] - p[d] for d in range(3))
    if any(abs(x - y) > 0.01 * size for x, y in zip(p, q)): fail['bounds'] = (p, q)
    if dark_colours(b, blob): fail['non_white_COLOR_0_primitives'] = dark_colours(b, blob)
    bad += bool(fail)
    print('FAIL' if fail else 'ok  ', f, fail or '')
sys.exit(1 if bad else 0)
