#!/usr/bin/env python3
"""Works in the browser app under each fault that only a browser can show, and says which were seen.

A page cannot be told at its start which fault to have, so each fault takes a build of its own.
Run it on a checkout that is thrown away:

    python3 ci/browser-faults.py OUT
"""
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent


def main():
    out = pathlib.Path(sys.argv[1]).resolve()
    faults = json.loads((ROOT / 'ci/faults.json').read_text())['faults']
    missed = []
    for name in [fault['name'] for fault in faults if fault.get('seen_in') == 'browser']:
        subprocess.run(['git', 'checkout', '--', 'crates'], cwd=ROOT, check=True)
        subprocess.run([sys.executable, 'ci/plant-faults.py', '--awake', name], cwd=ROOT, check=True)
        subprocess.run(['trunk', 'build', '--locked', '--dist', '../../target/web-dist'],
                       cwd=ROOT / 'crates/soliddraft-web', check=True)
        seen = subprocess.run([sys.executable, 'ci/browser-journeys.py', 'target/web-dist', str(out / name)],
                              cwd=ROOT).returncode
        print(f"{name}: {'seen' if seen else 'missed'}", flush=True)
        if not seen:
            missed.append(name)
            print(f'::error::No browser journey saw the planted fault {name}')
    subprocess.run(['git', 'checkout', '--', 'crates'], cwd=ROOT, check=True)
    return int(bool(missed))


if __name__ == '__main__':
    sys.exit(main())
