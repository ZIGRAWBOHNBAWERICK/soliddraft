#!/usr/bin/env python3
"""Runs tests under each planted fault and says which of them saw it.

The archive must come from a checkout that ci/plant-faults.py --write planted. Each fault is a
run of the same programs with SOLIDDRAFT_FAULT set to its name; the first run plants none, and
a test that fails there says nothing about a fault.

    python3 ci/run-faults.py ARCHIVE OUT.json --shard 1/8 --filter 'all()'
"""
import argparse
import json
import os
import pathlib
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
JUNIT = ROOT / 'target/nextest/faults/junit.xml'


def failed_in(report):
    """The names of the failed tests, and how many ran."""
    failed, ran = [], 0
    for case in ET.parse(report).getroot().iter('testcase'):
        ran += 1
        if case.find('failure') is not None or case.find('error') is not None:
            failed.append(case.attrib['classname'] + ' ' + case.attrib['name'])
    return sorted(failed), ran


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive')
    parser.add_argument('out', type=pathlib.Path)
    parser.add_argument('--shard', default='1/1')
    parser.add_argument('--filter', default='all()')
    parser.add_argument('--then', default='', help='run these as well when the first tests see nothing')
    parser.add_argument('--only', default='', help='fault names, separated by spaces')
    args = parser.parse_args()
    # Faults of the browser's own code are planted and run by ci/browser-faults.py.
    faults = [f['name'] for f in json.loads((ROOT / 'ci/faults.json').read_text())['faults'] if f.get('seen_in') != 'browser']
    if args.only:
        faults = [name for name in faults if name in args.only.split()]
    index, count = map(int, args.shard.split('/'))
    reuse = ['--archive-file', args.archive, '--workspace-remap', str(ROOT),
             '--extract-to', str(ROOT), '--extract-overwrite']
    subprocess.run(['cargo', 'nextest', 'list', *reuse, '--message-format', 'json'],
                   cwd=ROOT, stdout=subprocess.DEVNULL, check=True)
    command = ['cargo', 'nextest', 'run', '--config-file', str(ROOT / 'ci/nextest.toml'), '--profile', 'faults',
               '--cargo-metadata', str(ROOT / 'target/nextest/cargo-metadata.json'),
               '--binaries-metadata', str(ROOT / 'target/nextest/binaries-metadata.json'),
               '--target-dir-remap', str(ROOT / 'target'), '--workspace-remap', str(ROOT),
               '--no-fail-fast', '--status-level', 'none',
               '--final-status-level', 'none', '--failure-output', 'never']

    def run(name, chosen):
        JUNIT.unlink(missing_ok=True)
        started = time.monotonic()
        environment = dict(os.environ)
        environment.pop('SOLIDDRAFT_FAULT', None)
        if name != 'none':
            environment['SOLIDDRAFT_FAULT'] = name
        subprocess.run([*command, '--filter-expr', chosen], cwd=ROOT, env=environment,
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        failed, ran = failed_in(JUNIT)
        print(f'{name}: {len(failed)} of {ran} failed in {time.monotonic() - started:.0f} s', flush=True)
        return {'failed': failed, 'ran': ran, 'seconds': round(time.monotonic() - started)}

    # A test that fails without a fault says nothing about one.
    found = {'none': run('none', f'({args.filter}) | ({args.then})' if args.then else args.filter)}
    for name in faults[index - 1::count]:
        found[name] = run(name, args.filter)
        if args.then and not set(found[name]['failed']) - set(found['none']['failed']):
            found[name] = run(name, args.then)
        args.out.write_text(json.dumps(found, indent=1) + '\n')
    missed = [name for name, result in found.items()
              if name != 'none' and not set(result['failed']) - set(found['none']['failed'])]
    for name in missed:
        print(f'::error::No test saw the planted fault {name}')
    return int(bool(missed))


if __name__ == '__main__':
    sys.exit(main())
