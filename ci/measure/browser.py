#!/usr/bin/env python3
"""Builds the web app with one fault awake and runs the five journeys, per fault: browser.py OUT SHARD COUNT"""
import json, pathlib, subprocess, sys, time

ROOT = pathlib.Path(__file__).resolve().parents[2]
out, shard, count = pathlib.Path(sys.argv[1]).resolve(), int(sys.argv[2]), int(sys.argv[3])
out.mkdir(parents=True, exist_ok=True)
faults = json.loads((ROOT / 'ci/measure/faults.json').read_text())
names = ['none'] + [f['name'] for f in faults]
found = {}
for name in names[shard - 1::count]:
    subprocess.run(['git', 'checkout', '--', 'crates'], cwd=ROOT, check=True)
    if name != 'none':
        subprocess.run(['python3', 'ci/measure/plant.py', name], cwd=ROOT, check=True)
    started = time.monotonic()
    build = subprocess.run(['trunk', 'build', '--locked', '--dist', '../../target/web-dist'], cwd=ROOT / 'crates/soliddraft-web',
                           env={**__import__('os').environ, 'CARGO_PROFILE_DEV_STRIP': 'symbols'},
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace')
    if build.returncode:
        found[name] = {'build_failed': build.stdout[-3000:]}
    else:
        run = subprocess.run(['python3', 'ci/browser-journeys.py', 'target/web-dist', str(out / name)], cwd=ROOT,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace')
        found[name] = {'code': run.returncode,
                       'failed': [line.split(': ', 1)[1] for line in run.stdout.splitlines() if line.startswith('FAILED in')],
                       'said': run.stdout[-5000:] if run.returncode else ''}
    found[name]['seconds'] = round(time.monotonic() - started)
    (out / 'found.json').write_text(json.dumps(found, indent=1) + '\n')
    print(f"MEASURE {name}: {found[name].get('failed', 'build failed')} in {found[name]['seconds']} s", flush=True)
    if found[name].get('code') or found[name].get('build_failed'):
        print(found[name].get('said') or found[name].get('build_failed'), flush=True)
