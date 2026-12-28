#!/usr/bin/env python3
"""Works in the built browser app as a user does, two journeys at a time.

    python3 ci/browser-journeys.py DIST OUT
"""
import concurrent.futures
import functools
import http.server
import os
import pathlib
import subprocess
import sys
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
# A runner has no graphics card: Chrome draws WebGL in software.
CHROME = '--no-sandbox --enable-unsafe-swiftshader --use-angle=swiftshader'
# The longest first: two run at a time.
JOURNEYS = {
    'Make, mate, save and reopen an assembly': [
        'browser-assemblies.mjs', 'site/parts/tray.dwprt', 'site/parts/collar.dwprt',
        *(f'ci/fixtures/universal-joint/{name}' for name in ('rig.dwasm', 'block.dwprt', 'shaft.dwprt', 'bearing.dwasm'))],
    'Extrude in the panel, save, reopen and edit': ['browser-feature-panel.mjs'],
    'Keep documents and recover them after a kill': ['browser-documents.mjs'],
    'Ask before an unsaved tab closes': ['browser-document-tabs.mjs'],
    'Import a STEP file, save and reopen it': [
        'browser-manufacturing-information.mjs', 'ci/fixtures/pmi/p1-bracket-pmi.step'],
}


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass


def journey(name, script, dist, out):
    # An address of its own keeps each journey's stored documents apart.
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=str(dist)))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    folder = out / script[0].removesuffix('.mjs')
    folder.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    try:
        done = subprocess.run(['node', f'ci/{script[0]}', '/usr/bin/google-chrome',
                               f'http://127.0.0.1:{server.server_port}/', str(folder), *script[1:]],
                              cwd=ROOT, env={'CHROME_ARGS': CHROME, **os.environ}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=900)
        code, said = done.returncode, done.stdout.decode(errors='replace')
    except subprocess.TimeoutExpired as late:
        code, said = 1, (late.stdout or b'').decode(errors='replace') + '\nstopped after 15 minutes'
    finally:
        server.shutdown()
    return name, code, said, time.monotonic() - started


def main():
    dist, out = (pathlib.Path(path).resolve() for path in sys.argv[1:3])
    # Reads Chrome from the disk once, before two journeys start it at the same moment.
    subprocess.run(['/usr/bin/google-chrome', '--headless=new', *CHROME.split(), '--dump-dom', 'about:blank'],
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=300)
    failed = []
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        runs = [pool.submit(journey, name, script, dist, out) for name, script in JOURNEYS.items()]
        for run in concurrent.futures.as_completed(runs):
            name, code, said, seconds = run.result()
            print(f"{'FAILED' if code else 'passed'} in {seconds:.0f} s: {name}", flush=True)
            if code:
                failed.append(name)
                print(said[-6000:], flush=True)
    print(f'{len(failed)} of {len(JOURNEYS)} journeys failed' if failed else 'every journey holds')
    return int(bool(failed))


if __name__ == '__main__':
    sys.exit(main())
