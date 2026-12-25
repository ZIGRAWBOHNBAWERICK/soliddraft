#!/usr/bin/env python3
"""Open exported .glb files in the Khronos glTF validator and in Blender without a window.

check-blender.py TOOLS PROOF

PROOF holds <name>.glb files, each with the <name>.json that says what Blender has to show
(see crates/soliddraft-scene/tests/animation.rs). The validator and Blender are the pinned
files of ci/downloads.json, taken through ci/fetch.py and unpacked into TOOLS.
"""
import json
import pathlib
import subprocess
import sys
import tarfile

import fetch

# Each tool's set in ci/downloads.json and its program in the unpacked archive.
TOOLS = {
    'blender': ('blender-5.2', 'blender-5.2.6-linux-x64/blender'),
    'validator': ('gltf-validator', 'gltf_validator'),
}


def install(folder, name):
    pinned, program = TOOLS[name]
    home = folder / name
    if not (home / program).is_file():
        archive, = fetch.get(pinned)
        with tarfile.open(archive) as opened:
            opened.extractall(home, filter='data')
    return home / program


def validate(validator, file):
    run = subprocess.run([str(validator), '-o', str(file)], capture_output=True, text=True)
    try:
        issues = json.loads(run.stdout)['issues']
    except (ValueError, KeyError):
        sys.exit(f'{file.name}: the validator gave no report: {run.stdout}{run.stderr}')
    for message in issues['messages']:
        if message['severity'] <= 1:
            print(f"{file.name}: {message['code']} at {message.get('pointer', '')}: {message['message']}")
    print(f"{file.name}: validator: {issues['numErrors']} errors, {issues['numWarnings']} warnings")
    return issues['numErrors'] == 0


def main():
    tools, proof = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2]).resolve()
    files = sorted(proof.glob('*.glb'))
    if not files:
        sys.exit(f'no .glb file in {proof}')
    validator, blender = install(tools, 'validator'), install(tools, 'blender')
    reads = pathlib.Path(__file__).resolve().with_name('blender-reads.py')
    failed = []
    for file in files:
        if not validate(validator, file):
            failed.append(f'{file.name}: validator')
        run = subprocess.run([str(blender), '--background', '--factory-startup', '--python-exit-code', '1',
                              '--python', str(reads), '--', str(file), str(file.with_suffix('.json'))])
        if run.returncode != 0:
            failed.append(f'{file.name}: Blender')
    if failed:
        sys.exit('failed: ' + ', '.join(failed))


if __name__ == '__main__':
    main()
