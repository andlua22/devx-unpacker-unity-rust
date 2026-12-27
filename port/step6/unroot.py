# python3 -I unroot.py STAGED_models name...
# Drops the +-90 degree X rotation that the export keeps on the root node of some wq_ prefabs.
# The game mounts a weapon on the hand socket with no rotation of its own for new names, and a
# gun with that root rotation is held rolled by 90 degrees (seen in the lobby with
# wq_m762_10001). Refuses any other root rotation: what it should be is not known.
import json, os, struct, sys
bad = 0
for name in sys.argv[2:]:
    path = os.path.join(sys.argv[1], name + '.glb')
    b = open(path, 'rb').read()
    n = struct.unpack_from('<I', b, 12)[0]
    j, rest = json.loads(b[20:20 + n]), b[20 + n:]
    root = j['nodes'][j['scenes'][j.get('scene', 0)]['nodes'][0]]
    q = root.get('rotation')
    if q is None:
        print('kept  ', name)
        continue
    x, y, z, w = q
    if abs(y) > 1e-3 or abs(z) > 1e-3 or abs(abs(x) - abs(w)) > 1e-3:
        print('REFUSE', name, q)
        bad += 1
        continue
    del root['rotation']
    s = json.dumps(j, ensure_ascii=False, separators=(',', ':')).encode()
    s += b' ' * (-len(s) % 4)
    head = struct.pack('<4sII', b'glTF', 2, 20 + len(s) + len(rest)) + struct.pack('<I4s', len(s), b'JSON')
    with open(path, 'wb') as out:
        out.write(head + s + rest)
    print('unroot', name, q)
sys.exit(1 if bad else 0)
