#!/usr/bin/env python3
"""Open exported .glb files in the Khronos glTF validator and in Blender without a window.

check-blender.py TOOLS PROOF

PROOF holds <name>.glb files, each with the <name>.json that says what Blender has to show
(see crates/soliddraft-scene/tests/animation.rs). The pinned validator and Blender are
downloaded into TOOLS once, checked against their sha256, and kept there.
"""
import hashlib
import json
import pathlib
import subprocess
import sys
import tarfile
import urllib.request

BLENDER = '5.2.6'
TOOLS = {
    'blender': (
        f'https://download.blender.org/release/Blender5.2/blender-{BLENDER}-linux-x64.tar.xz',
        'cb46b4a3f2cb033e4a1813d024ca5b184bd8738194e5aca8e6d313cd8a4cde4e',
        f'blender-{BLENDER}-linux-x64/blender',
    ),
    'validator': (
        'https://github.com/KhronosGroup/glTF-Validator/releases/download/2.0.0-dev.3.10/'
        'gltf_validator-2.0.0-dev.3.10-linux64.tar.xz',
        '168eba887964125abe17ae97899b38d0b3cfd73c266c78424c194929ddcbc522',
        'gltf_validator',
    ),
}


def install(folder, name):
    url, sha256, program = TOOLS[name]
    home = folder / name
    if (home / program).is_file():
        return home / program
    home.mkdir(parents=True, exist_ok=True)
    archive = home / 'download.tar.xz'
    request = urllib.request.Request(url, headers={'User-Agent': 'soliddraft-ci-tools'})
    with urllib.request.urlopen(request, timeout=600) as response:
        archive.write_bytes(response.read())
    found = hashlib.sha256(archive.read_bytes()).hexdigest()
    if found != sha256:
        sys.exit(f'{name} checksum mismatch: {found}')
    with tarfile.open(archive) as opened:
        opened.extractall(home, filter='data')
    archive.unlink()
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
