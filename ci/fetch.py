#!/usr/bin/env python3
"""The files the checks take from a server.

usage: fetch.py get SET                  download a set's files into the cache
       fetch.py pip SET PYTHON           install a set's wheels with PYTHON's pip
       fetch.py npm SET DIRECTORY        install the lockfile ci/npm/SET into DIRECTORY
       fetch.py latest URL FILE          download a file that has no pin

A set is an entry of ci/downloads.json, which pins each file by SHA-256, or a lockfile
directory under ci/npm, which pins each package by its integrity hash. A file is kept in the
cache under its pinned hash, so a server is asked only for a file the cache does not hold.
The hash is checked every time the file is used. CI keeps the cache between runs
(.github/actions/download), and pip and npm install from it without a network.

A server that fails is asked again, for a few minutes in all. When that does not help the
message says "could not download": the server or the network failed, not the product.
"""
import base64
import hashlib
import http.client
import json
import os
import pathlib
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent
# Seconds before each further attempt; a server that says Retry-After is given that long.
DELAYS = (5, 10, 20, 40, 60, 60)
LONGEST_DELAY = 120


def refuse(name, url, reason):
    host = urllib.parse.urlsplit(url).hostname
    message = f'could not download {name} from {host}: {reason}'
    if os.environ.get('GITHUB_ACTIONS'):
        print(f'::error title=Could not download::{message}', flush=True)
    sys.exit(message)


def download(url, name, digest=None):
    """The bytes at `url`; with `digest` ("algorithm:hex"), only bytes that have it."""
    for attempt in range(len(DELAYS) + 1):
        asked = None
        try:
            request = urllib.request.Request(url, headers={
                'Accept': 'application/octet-stream', 'User-Agent': 'soliddraft-ci'})
            if (urllib.parse.urlsplit(url).hostname == 'api.github.com'
                    and url.startswith('https://') and os.environ.get('GH_TOKEN')):
                # The signed asset redirect must not inherit the API credential.
                request.add_unredirected_header('Authorization', 'Bearer ' + os.environ['GH_TOKEN'])
            with urllib.request.urlopen(request, timeout=300) as response:
                data = response.read()
            if digest is None or matches(data, digest):
                return data
            reason = 'the file does not have the pinned checksum'
        except urllib.error.HTTPError as error:
            headers = error.headers or {}
            asked = headers.get('Retry-After')
            limited = error.code == 403 and (headers.get('X-RateLimit-Remaining') == '0' or asked)
            if error.code < 500 and error.code not in (408, 429) and not limited:
                refuse(name, url, f'HTTP {error.code}')
            reason = f'HTTP {error.code}'
        except (OSError, http.client.HTTPException) as error:
            reason = type(error).__name__
        if attempt == len(DELAYS):
            refuse(name, url, f'{reason}, after {attempt + 1} attempts')
        delay = min(int(asked), LONGEST_DELAY) if str(asked).isdigit() else DELAYS[attempt]
        print(f'{name}: download attempt {attempt + 1} failed ({reason}); retrying in {delay} s',
              file=sys.stderr, flush=True)
        time.sleep(delay)


def matches(data, digest):
    algorithm, wanted = digest.split(':')
    return hashlib.new(algorithm, data).hexdigest() == wanted


def cache():
    if chosen := os.environ.get('SOLIDDRAFT_DOWNLOADS'):
        return ROOT.parent / chosen  # A relative choice is inside the repository.
    if tools := os.environ.get('RUNNER_TOOL_CACHE'):
        return pathlib.Path(tools) / 'soliddraft-downloads'
    return pathlib.Path.home() / '.cache/soliddraft-downloads'


def fetch(url, digest, directory):
    """The cached file that has `digest`, under its name in `url`; downloaded when missing."""
    name = urllib.parse.unquote(urllib.parse.urlsplit(url).path.rsplit('/', 1)[-1])
    path = pathlib.Path(directory) / digest.replace(':', '-')[:40] / name
    if path.is_file() and matches(path.read_bytes(), digest):
        return path
    data = download(url, name, digest)
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(path.name + '.partial')
    partial.write_bytes(data)
    partial.replace(path)
    return path


def lockfile(name):
    return ROOT / 'npm' / name / 'package-lock.json'


def locked(package):
    """A lockfile package's "sha512-<base64>" integrity as "sha512:<hex>"."""
    algorithm, value = package['integrity'].split('-', 1)
    return f'{algorithm}:{base64.b64decode(value).hex()}'


def get(name):
    """The files of a set, downloaded when missing."""
    pins = json.loads((ROOT / 'downloads.json').read_text(encoding='utf-8'))
    if name in pins:
        files = [(pin['url'], 'sha256:' + pin['sha256']) for pin in pins[name]]
    elif lockfile(name).is_file():
        packages = json.loads(lockfile(name).read_text(encoding='utf-8'))['packages']
        files = [(package['resolved'], locked(package)) for path, package in packages.items() if path]
    else:
        sys.exit(f'no set {name} in ci/downloads.json or ci/npm')
    return [fetch(url, digest, cache() / name) for url, digest in files]


def pip(name, python):
    wheels = [str(path) for path in get(name)]
    subprocess.run([python, '-m', 'pip', 'install', '--no-index', *wheels], check=True)


def npm(name, directory):
    """`npm ci` of a lockfile whose every package is read from the cache."""
    get(name)
    lock = json.loads(lockfile(name).read_text(encoding='utf-8'))
    for path, package in lock['packages'].items():
        if path:
            kept = fetch(package['resolved'], locked(package), cache() / name)
            package['resolved'] = 'file:' + str(kept.resolve())
    directory = pathlib.Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(lockfile(name).with_name('package.json'), directory / 'package.json')
    (directory / 'package-lock.json').write_text(json.dumps(lock), encoding='utf-8')
    subprocess.run([shutil.which('npm'), 'ci', '--offline', '--no-audit', '--no-fund'],
                   cwd=directory, check=True)


def main(arguments):
    command, rest = (arguments[0], arguments[1:]) if arguments else (None, [])
    if command == 'get' and len(rest) == 1:
        for path in get(*rest):
            print(path)
    elif command == 'pip' and len(rest) == 2:
        pip(*rest)
    elif command == 'npm' and len(rest) == 2:
        npm(*rest)
    elif command == 'latest' and len(rest) == 2:
        url, path = rest
        pathlib.Path(path).write_bytes(download(url, pathlib.Path(path).name))
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
