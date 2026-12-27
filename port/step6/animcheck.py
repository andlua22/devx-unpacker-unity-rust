# python3 -I animcheck.py DIR   (the exported dw_/npc_ models; clip counts read from the bundles)
import json, os, struct, sys
# The clips of a bundle that its own model plays. npc_js_10 holds 6, but EF_npc_js_10_attack01_feidan
# belongs to the Animator of an inactive effect object. Each npc_yu_yuqun bundle holds the clips of
# all 8 fish through a shared controller, and only its own fish has the bones they name.
CLIPS = {'dw_lang_monster': 8, 'dw_tuzi_2': 6, 'npc_ma_tietishou_01': 0,
         **{'npc_yu_yuqun_%02d' % i: 1 for i in range(1, 9)},
         'dw_huoji_01': 6, 'dw_lang': 8, 'dw_ma': 14, 'dw_milu': 8, 'dw_milu_shengdan': 8,
         'dw_tuzi': 6, 'dw_xiong': 8, 'dw_xuebao': 8, 'dw_yeji': 6, 'dw_yezhu': 8,
         'npc_js_1': 8, 'npc_js_10': 5, 'npc_js_11': 5, 'npc_js_12': 6, 'npc_js_13': 10,
         'npc_js_14': 8, 'npc_js_2': 8, 'npc_js_3': 8, 'npc_js_4': 7, 'npc_js_5': 7,
         'npc_js_6': 8, 'npc_js_7': 8, 'npc_js_8': 8, 'npc_js_9': 8, 'npc_nianshou_1': 8,
         'npc_yaoqianshu_01': 0, 'npc_yu_haitun_01': 4, 'npc_yu_haitun_01_01': 4}
bad = 0
for name, n in CLIPS.items():
    try:
        b = open(os.path.join(sys.argv[1], name + '.glb'), 'rb').read()
        j = json.loads(b[20:20 + struct.unpack_from('<I', b, 12)[0]])
        need = ['meshes', 'images'] + (['skins', 'animations'] if n else [])
        fail = [k for k in need if not j.get(k)]
        if n:
            got = len(json.load(open(os.path.join(sys.argv[1], name + '.clips.json')))['clips'])
            if got != n:
                fail.append('clips %d of %d' % (got, n))
    except OSError as e:
        fail = [str(e)]
    bad += bool(fail)
    if fail:
        print(name, fail)
sys.exit(1 if bad else 0)
