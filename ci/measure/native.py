#!/usr/bin/env python3
"""Second run: each item under the merge filter, then, if that saw nothing, under nightly-only tests: native.py ARCHIVE OUT.json SHARD COUNT"""
import json, os, pathlib, subprocess, sys, time, xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parents[2]
JUNIT = ROOT / 'target/nextest/ci/junit.xml'
archive, out, shard, count = sys.argv[1], pathlib.Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
faults = json.loads((ROOT / 'ci/measure/faults.json').read_text())
items = [{'name': 'none'}] + faults
merge = subprocess.run(['python3', 'ci/merge-tests.py', 'quick'], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
times = json.loads((ROOT / 'ci/test-durations.json').read_text())['seconds']
slowest = sorted({key.split('\t')[1] for key, seconds in times.items() if seconds > 30})
broad = f"not ({merge}) & not ({' | '.join(f'test(={name})' for name in slowest)})"
subprocess.run(['cargo', 'nextest', 'list', '--archive-file', archive, '--workspace-remap', str(ROOT),
                '--extract-to', str(ROOT), '--extract-overwrite', '--message-format', 'json'],
               cwd=ROOT, stdout=subprocess.DEVNULL, check=True)
command = ['cargo', 'nextest', 'run', '--config-file', str(ROOT / 'ci/nextest.toml'), '--profile', 'ci',
           '--cargo-metadata', str(ROOT / 'target/nextest/cargo-metadata.json'),
           '--binaries-metadata', str(ROOT / 'target/nextest/binaries-metadata.json'),
           '--target-dir-remap', str(ROOT / 'target'), '--workspace-remap', str(ROOT),
           '--no-fail-fast', '--status-level', 'none', '--final-status-level', 'none', '--failure-output', 'never']


def run(name, chosen):
    JUNIT.unlink(missing_ok=True)
    environment = dict(os.environ)
    environment.pop('SD_MEASURE_FAULT', None)
    if name != 'none':
        environment['SD_MEASURE_FAULT'] = name
    started = time.monotonic()
    subprocess.run([*command, '-E', chosen], cwd=ROOT, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    failed, ran = {}, 0
    for case in ET.parse(JUNIT).getroot().iter('testcase'):
        ran += 1
        bad = case.find('failure')
        if bad is None:
            bad = case.find('error')
        if bad is not None:
            said = '\n'.join(e.text or '' for e in case if e.tag in ('failure', 'error', 'system-err', 'system-out'))
            at = said.find('panicked at')
            failed[case.attrib['classname'] + ' ' + case.attrib['name']] = said[at:at + 500] if at >= 0 else said[-500:]
    return {'failed': failed, 'ran': ran, 'seconds': round(time.monotonic() - started)}


found = {}
for item in items[shard - 1::count]:
    name = item['name']
    stages = [('merge', merge)]
    night = f"test(/^({item['mods']})::/) & not ({merge})" if item.get('probe') else broad
    found[name] = {}
    for stage, chosen in stages + [('night', night)]:
        if stage == 'night' and name != 'none' and found[name]['merge']['failed']:
            break
        found[name][stage] = run(name, chosen)
        out.write_text(json.dumps(found, indent=1) + '\n')
        result = found[name][stage]
        print(f"MEASURE {name} {stage}: {len(result['failed'])} of {result['ran']} failed in {result['seconds']} s: {sorted(result['failed'])}", flush=True)
