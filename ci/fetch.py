#!/usr/bin/env python3
"""The files the checks take from a server.

usage: fetch.py get SET                  download a set's files into the cache
       fetch.py pip SET PYTHON           install a set's wheels with PYTHON's pip
       fetch.py npm SET DIRECTORY        install the lockfile ci/npm/SET into DIRECTORY
       fetch.py key SET                  name what the set's cache directory holds
       fetch.py latest URL FILE          download a file that has no pin

A set is an entry of ci/downloads.json, which pins each file by SHA-256, or a lockfile
directory under ci/npm, which pins each package by its integrity hash. A file is kept in the
cache under its pinned hash, so a server is asked only for a file the cache does not hold.
The hash is checked every time the file is used. CI keeps the cache between runs
(.github/actions/download), and pip and npm install from it without a network.

A pinned file may name "mirrors" beside its "url". The sources are asked in that order, and
the pinned hash judges what each one sends. A source that refuses is not asked again. A
source that fails is asked again, for a few minutes in all, once the others have been tried.
When that does not help the message says "could not download": the server or the network
failed, not the product.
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


def host(url):
    return urllib.parse.urlsplit(url).hostname


def refuse(name, failures):
    """Stops with what each source, a (url, reason) of `failures`, answered."""
    answers = '; '.join(f'from {host(url)}: {reason}' for url, reason in failures)
    message = f'could not download {name} {answers}'
    if os.environ.get('GITHUB_ACTIONS'):
        print(f'::error title=Could not download::{message}', flush=True)
    sys.exit(message)


class Failed(Exception):
    """A source gave no file: why, whether asking again can help, and the wait it asked for."""

    def __init__(self, reason, final=False, wait=None):
        super().__init__(reason)
        self.final, self.wait = final, wait


def ask(url, digest):
    """One request for the bytes at `url`."""
    try:
        request = urllib.request.Request(url, headers={
            'Accept': 'application/octet-stream', 'User-Agent': 'soliddraft-ci'})
        if host(url) == 'api.github.com' and url.startswith('https://') and os.environ.get('GH_TOKEN'):
            # The signed asset redirect must not inherit the API credential.
            request.add_unredirected_header('Authorization', 'Bearer ' + os.environ['GH_TOKEN'])
        with urllib.request.urlopen(request, timeout=300) as response:
            data = response.read()
    except urllib.error.HTTPError as error:
        headers = error.headers or {}
        asked = str(headers.get('Retry-After'))
        limited = error.code == 403 and (headers.get('X-RateLimit-Remaining') == '0'
                                         or 'Retry-After' in headers)
        final = error.code < 500 and error.code not in (408, 429) and not limited
        raise Failed(f'HTTP {error.code}', final, int(asked) if asked.isdigit() else None)
    except (OSError, http.client.HTTPException) as error:
        raise Failed(type(error).__name__)
    if digest is not None and not matches(data, digest):
        raise Failed('the file does not have the pinned checksum')
    return data


def download(url, name, digest=None, mirrors=()):
    """The bytes at `url` or else at one of `mirrors`, tried in that order; with `digest`
    ("algorithm:hex"), only bytes that have it."""
    sources, refused = [url, *mirrors], []
    for attempt in range(len(DELAYS) + 1):
        busy, waits = [], []
        for index, source in enumerate(sources):
            try:
                return ask(source, digest)
            except Failed as failed:
                if failed.final:
                    refused.append((source, str(failed)))
                else:
                    busy.append((source, str(failed)))
                    waits += [] if failed.wait is None else [failed.wait]
                if index + 1 < len(sources):
                    print(f'{name}: {host(source)} failed ({failed}); trying {host(sources[index + 1])}',
                          file=sys.stderr, flush=True)
        if not busy:
            refuse(name, refused)
        if attempt == len(DELAYS):
            *earlier, (last, reason) = busy
            refuse(name, [*refused, *earlier, (last, f'{reason}, after {attempt + 1} attempts')])
        sources = [source for source, _ in busy]
        delay = min(max(waits), LONGEST_DELAY) if waits else DELAYS[attempt]
        reasons = ', '.join(reason for _, reason in busy)
        print(f'{name}: download attempt {attempt + 1} failed ({reasons}); retrying in {delay} s',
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


def kept(url, digest):
    """Where a set's directory keeps the file that has `digest`, under its name in `url`."""
    name = urllib.parse.unquote(urllib.parse.urlsplit(url).path.rsplit('/', 1)[-1])
    return pathlib.PurePosixPath(digest.replace(':', '-')[:40], name)


def fetch(url, digest, directory, mirrors=()):
    """The cached file that has `digest`; downloaded from `url` or `mirrors` when missing."""
    path = pathlib.Path(directory) / kept(url, digest)
    if path.is_file() and matches(path.read_bytes(), digest):
        return path
    data = download(url, path.name, digest, mirrors)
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


def pinned(name):
    """A set's files, each as (url, digest, mirrors)."""
    pins = json.loads((ROOT / 'downloads.json').read_text(encoding='utf-8'))
    if name in pins:
        return [(pin['url'], 'sha256:' + pin['sha256'], pin.get('mirrors', ())) for pin in pins[name]]
    if lockfile(name).is_file():
        packages = json.loads(lockfile(name).read_text(encoding='utf-8'))['packages']
        return [(package['resolved'], locked(package), ()) for path, package in packages.items() if path]
    sys.exit(f'no set {name} in ci/downloads.json or ci/npm')


def get(name):
    """The files of a set, downloaded when missing."""
    return [fetch(url, digest, cache() / name, mirrors) for url, digest, mirrors in pinned(name)]


def key(name):
    """Changes exactly when the set's directory would hold something else: not with another
    set's pins, nor with where a file is taken from."""
    files = sorted(str(kept(url, digest)) for url, digest, _ in pinned(name))
    return hashlib.sha256('\n'.join(files).encode()).hexdigest()


def pip(name, python):
    wheels = [str(path) for path in get(name)]
    subprocess.run([python, '-m', 'pip', 'install', '--no-index', *wheels], check=True)


def npm(name, directory):
    """`npm ci` of a lockfile whose every package is read from the cache."""
    get(name)
    lock = json.loads(lockfile(name).read_text(encoding='utf-8'))
    for path, package in lock['packages'].items():
        if path:
            file = fetch(package['resolved'], locked(package), cache() / name)
            package['resolved'] = 'file:' + str(file.resolve())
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
    elif command == 'key' and len(rest) == 1:
        print(key(*rest))
    elif command == 'latest' and len(rest) == 2:
        url, path = rest
        pathlib.Path(path).write_bytes(download(url, pathlib.Path(path).name))
    else:
        sys.exit(__doc__)


if __name__ == '__main__':
    main(sys.argv[1:])
