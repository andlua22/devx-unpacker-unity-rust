# python3 -I sndcmp.py LIVE_assets NEW_audio_dir
import hashlib, json, os, sys, wave
live, new = sys.argv[1], sys.argv[2]
def pcm(p):
    with wave.open(p) as w:
        return w.getframerate(), w.getnchannels(), hashlib.sha256(w.readframes(w.getnframes())).hexdigest()
def index(d):
    return {f[:-4].strip().lower(): os.path.join(d, f) for f in os.listdir(d) if f.endswith('.wav')}
a, b = index(os.path.join(live, 'audio')), index(new)
other = [f for f in os.listdir(new) if not f.endswith('.wav')]
differ = sorted(k for k in a.keys() & b.keys() if pcm(a[k]) != pcm(b[k]))
case = sorted(k for k in a.keys() & b.keys() if os.path.basename(a[k]) != os.path.basename(b[k]))
cfg = json.load(open(os.path.join(live, 'config', 'cfg.SoundCfg.json')))
rows = cfg if isinstance(cfg, list) else cfg['records']
want = {r['path'].rsplit('/', 1)[-1].strip().lower() for r in rows if r.get('path')}
print('old', len(a), 'new', len(b), 'added', len(b.keys() - a.keys()), 'only_in_old', len(a.keys() - b.keys()))
print('non_wav', other[:10]); print('same_name_other_sound', differ[:30], len(differ)); print('case_differs', case)
print('SoundCfg with a file: before', len(want & a.keys()), 'after', len(want & (a.keys() | b.keys())))
sys.exit(1 if other or differ else 0)
