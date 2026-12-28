# python3 -I unswitch.py ASSETS BACKUP_FOLDER [--apply]
# Rolls back one switch and keeps what later switches wrote into the manifest. The plan's roll back
# lines copy the whole manifest from the backup, so they are right only newest first.
# Restores the files the backup holds, deletes the files in BACKUP_FOLDER.added and puts back the
# manifest entries of the restored files, each where it is. Refuses when a later switch touched one
# of those files, or when this switch appended manifest entries: roll back newest first then.
# Code committed for a switch is not reverted here (guns: git revert f4367f2).
import glob, json, os, shutil, sys
args = [a for a in sys.argv[1:] if a != '--apply']
if len(args) != 2:
    sys.exit('usage: unswitch.py ASSETS BACKUP_FOLDER [--apply]')
assets, backup = args[0], os.path.normpath(args[1])
arrays = ['characters', 'props', 'build_parts', 'world_props', 'audio', 'ui_panels']
def files(b):
    kept = {os.path.relpath(os.path.join(d, f), b) for d, _, fs in os.walk(b) for f in fs}
    return kept - {'manifest.json'}, set(open(b + '.added', encoding='utf-8').read().splitlines())
def stamp(b):
    return b.rsplit('-', 2)[-2:]  # category-MMDD-HHMMSS
restore, delete = files(backup)
mine = restore | delete
for other in glob.glob(os.path.join(os.path.dirname(backup) or '.', '*.added')):
    later = other[:-len('.added')]
    if stamp(later) > stamp(backup):
        both = mine & set().union(*files(later))
        if both:
            sys.exit('%s also wrote %s: roll back newest first' % (later, sorted(both)[:5]))
path = os.path.join(assets, 'manifest.json')
live = json.load(open(path, encoding='utf-8'))
old = json.load(open(os.path.join(backup, 'manifest.json'), encoding='utf-8'))
changed = []
for k in arrays:
    was = {e['asset_path']: e for e in old.get(k, [])}
    for i, e in enumerate(live.get(k, [])):
        p = e['asset_path']
        if p in delete and p not in was:
            sys.exit('this switch appended %s %s: roll back newest first' % (k, p))
        if p in restore and p in was and was[p] != e:
            live[k][i] = was[p]
            changed.append('%s %s' % (k, e['name']))
print('restore', len(restore), 'delete', len(delete), 'manifest entries', len(changed), changed)
if '--apply' not in sys.argv:
    sys.exit(print('dry run, nothing written'))
for f in sorted(delete):
    if os.path.exists(os.path.join(assets, f)):
        os.remove(os.path.join(assets, f))
for f in sorted(restore):
    shutil.copy2(os.path.join(backup, f), os.path.join(assets, f))
if changed:
    with open(path, 'w', encoding='utf-8') as out:
        json.dump(live, out, ensure_ascii=False, indent=2)
