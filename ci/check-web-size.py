#!/usr/bin/env python3
"""Build the browser application and hold its WebAssembly to what the runner can process.

usage: check-web-size.py <dist> -- <build command>

wasm-bindgen holds a whole module in memory, about 70 bytes for each byte it writes: 10.3 GB
for the 147 MB debug module of December 2026. A module that outgrows the runner's 16 GB shows
up as a runner that shuts down, with no error. This check reports every module's size and the
build's largest process, and fails while there is still room. LIMIT is about 13 GB of
wasm-bindgen; raise it only with the peak this check prints to show the room is there.
"""
import os
import pathlib
import resource
import subprocess
import sys

LIMIT = 185_000_000


def report(dist, peak_kib):
    """The summary of the modules under `dist`, and whether they are within the limit."""
    modules = sorted(dist.rglob('*.wasm'))
    total = sum(module.stat().st_size for module in modules)
    rows = [f'| {module.name} | {module.stat().st_size / 1e6:.1f} MB |' for module in modules]
    lines = ['## Browser build size', '', '| WebAssembly | size |', '| --- | ---: |', *rows,
             f'| total, limit {LIMIT / 1e6:.0f} MB | {total / 1e6:.1f} MB |', '',
             f'Largest build process: {peak_kib * 1024 / 1e9:.1f} GB at its peak.']
    return '\n'.join(lines) + '\n', bool(modules) and total <= LIMIT


def main(arguments):
    if len(arguments) < 3 or arguments[1] != '--':
        sys.exit(__doc__)
    subprocess.run(arguments[2:], check=True)
    # Linux counts KiB, for the largest of every process the build waited for.
    text, within = report(pathlib.Path(arguments[0]), resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
    print(text)
    if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(summary, 'a') as output:
            output.write(text)
    if not within:
        sys.exit(f'::error::The browser build holds no WebAssembly, or more than {LIMIT / 1e6:.0f} MB of it')


if __name__ == '__main__':
    main(sys.argv[1:])
