#!/usr/bin/env python3
"""Runs the merge test's own filter once per fault from a planted nextest archive: native.py ARCHIVE OUT.json SHARD COUNT"""
import json, os, pathlib, subprocess, sys, time, xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parents[2]
JUNIT = ROOT / 'target/nextest/ci/junit.xml'
archive, out, shard, count = sys.argv[1], pathlib.Path(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
faults = json.loads((ROOT / 'ci/measure/faults.json').read_text())
names = ['none'] + [f['name'] for f in faults if not f.get('web_only')]
chosen = subprocess.run(['python3', 'ci/merge-tests.py', 'quick'], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
subprocess.run(['cargo', 'nextest', 'list', '--archive-file', archive, '--workspace-remap', str(ROOT),
                '--extract-to', str(ROOT), '--extract-overwrite', '--message-format', 'json'],
               cwd=ROOT, stdout=subprocess.DEVNULL, check=True)
command = ['cargo', 'nextest', 'run', '--config-file', str(ROOT / 'ci/nextest.toml'), '--profile', 'ci',
           '--cargo-metadata', str(ROOT / 'target/nextest/cargo-metadata.json'),
           '--binaries-metadata', str(ROOT / 'target/nextest/binaries-metadata.json'),
           '--target-dir-remap', str(ROOT / 'target'), '--workspace-remap', str(ROOT),
           '--no-fail-fast', '--status-level', 'none', '--final-status-level', 'none',
           '--failure-output', 'never', '-E', chosen]
found = {}
for name in names[shard - 1::count]:
    JUNIT.unlink(missing_ok=True)
    environment = dict(os.environ)
    environment.pop('SD_MEASURE_FAULT', None)
    if name != 'none':
        environment['SD_MEASURE_FAULT'] = name
    started = time.monotonic()
    code = subprocess.run(command, cwd=ROOT, env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
    failed, ran = {}, 0
    for case in ET.parse(JUNIT).getroot().iter('testcase'):
        ran += 1
        bad = case.find('failure')
        if bad is None:
            bad = case.find('error')
        if bad is not None:
            said = '\n'.join(e.text or '' for e in case if e.tag in ('failure', 'error', 'system-err', 'system-out'))
            at = said.find('panicked at')
            failed[case.attrib['classname'] + ' ' + case.attrib['name']] = said[at:at + 700] if at >= 0 else said[-700:]
    found[name] = {'failed': failed, 'ran': ran, 'code': code, 'seconds': round(time.monotonic() - started)}
    out.write_text(json.dumps(found, indent=1) + '\n')
    print(f'MEASURE {name}: {len(failed)} of {ran} failed in {found[name]["seconds"]} s: {sorted(failed)}', flush=True)
