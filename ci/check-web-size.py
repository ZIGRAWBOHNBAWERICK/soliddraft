#!/usr/bin/env python3
"""Build the browser application and hold its WebAssembly to what the runner can process.

usage: check-web-size.py <dist> <linked module> -- <build command>

wasm-bindgen holds a whole module in memory, about 70 bytes for each byte it writes: 10.3 GB
for the 147 MB debug module of December 2026. A module that outgrows the runner's 16 GB shows
up as a runner that shuts down, with no error. So this check first holds the module cargo
linked, before the build command starts wasm-bindgen on it, and then every module the build
wrote, and reports their sizes and the build's largest process. LIMIT is about 13 GB of
wasm-bindgen. LINKED_LIMIT is the same room, as cargo's module is about 7% larger than the
one written from it. Raise them only with the peak this check prints to show the room is there.
"""
import os
import pathlib
import resource
import subprocess
import sys

LIMIT = 185_000_000
LINKED_LIMIT = 198_000_000


def report(dist, peak_kib):
    """The summary of the modules under `dist`, and whether they are within the limit."""
    modules = sorted(dist.rglob('*.wasm'))
    total = sum(module.stat().st_size for module in modules)
    rows = [f'| {module.name} | {module.stat().st_size / 1e6:.1f} MB |' for module in modules]
    lines = ['## Browser build size', '', '| WebAssembly | size |', '| --- | ---: |', *rows,
             f'| total, limit {LIMIT / 1e6:.0f} MB | {total / 1e6:.1f} MB |', '',
             f'Largest build process: {peak_kib * 1024 / 1e9:.1f} GB at its peak.']
    return '\n'.join(lines) + '\n', bool(modules) and total <= LIMIT


def publish(text):
    print(text, flush=True)
    if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(summary, 'a') as output:
            output.write(text)


def main(arguments):
    if len(arguments) < 4 or arguments[2] != '--':
        sys.exit(__doc__)
    dist, linked = map(pathlib.Path, arguments[:2])
    size = linked.stat().st_size
    publish(f'Linked WebAssembly: {size / 1e6:.1f} MB, limit {LINKED_LIMIT / 1e6:.0f} MB.\n\n')
    if size > LINKED_LIMIT:
        sys.exit(f'::error::The linked WebAssembly is over {LINKED_LIMIT / 1e6:.0f} MB, '
                 'more than the runner has room to process')
    subprocess.run(arguments[3:], check=True)
    # Linux counts KiB, for the largest of every process the build waited for.
    text, within = report(dist, resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
    publish(text)
    if not within:
        sys.exit(f'::error::The browser build holds no WebAssembly, or more than {LIMIT / 1e6:.0f} MB of it')


if __name__ == '__main__':
    main(sys.argv[1:])
