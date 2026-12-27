"""The one way the checks take files from a server (`fetch.py`)."""
import base64
import hashlib
import http.server
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
import zipfile
from unittest import mock

import fetch

ROOT = pathlib.Path(__file__).resolve().parents[1]


class Server(http.server.BaseHTTPRequestHandler):
    """Answers each request with the next status of `answers`, then with 200 and `body`."""
    body, answers, asked = b'the pinned bytes', [], 0

    def do_GET(self):
        Server.asked += 1
        status = Server.answers.pop(0) if Server.answers else 200
        self.send_response(status)
        self.end_headers()
        if status == 200:
            self.wfile.write(Server.body)

    def log_message(self, *_):
        pass


class Downloads(unittest.TestCase):
    def setUp(self):
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Server)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f'http://127.0.0.1:{server.server_port}/tool.zip'
        self.digest = 'sha256:' + hashlib.sha256(Server.body).hexdigest()
        Server.answers, Server.asked = [], 0
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = pathlib.Path(directory.name)
        for patch in (mock.patch('time.sleep'), mock.patch('sys.stderr', io.StringIO())):
            patch.start()
            self.addCleanup(patch.stop)

    def test_a_busy_server_is_asked_again_and_a_cached_file_never(self):
        Server.answers = [503, 503, 429]
        first = fetch.fetch(self.url, self.digest, self.directory)
        self.assertEqual((first.name, first.read_bytes(), Server.asked), ('tool.zip', Server.body, 4))
        self.assertEqual(fetch.fetch(self.url, self.digest, self.directory), first)
        self.assertEqual(Server.asked, 4)
        first.write_bytes(b'damaged in the cache')
        self.assertEqual(fetch.fetch(self.url, self.digest, self.directory).read_bytes(), Server.body)
        self.assertEqual(Server.asked, 5)

    def test_a_source_that_refuses_or_fails_gives_way_to_the_next_at_once(self):
        mirror = self.url.replace('127.0.0.1', 'localhost')
        for answer in (403, 503):
            Server.answers, Server.asked = [answer], 0
            self.assertEqual(fetch.download(self.url, 'tool', self.digest, [mirror]), Server.body)
            self.assertEqual(Server.asked, 2)
        fetch.time.sleep.assert_not_called()
        # The refusing source is not asked again; the busy one is, until the attempts run out.
        Server.answers, Server.asked = [403] + [503] * 9, 0
        with self.assertRaisesRegex(SystemExit, 'could not download tool from 127.0.0.1: HTTP 403; '
                                    'from localhost: HTTP 503, after 7 attempts'):
            fetch.download(self.url, 'tool', self.digest, [mirror])
        self.assertEqual(Server.asked, 8)

    def test_an_api_rate_limit_is_waited_out_for_as_long_as_it_says(self):
        limited = urllib.error.HTTPError(self.url, 403, 'rate limit', {'Retry-After': '7'}, None)
        with mock.patch('urllib.request.urlopen', side_effect=[limited, io.BytesIO(Server.body)]):
            self.assertEqual(fetch.download(self.url, 'tool', self.digest), Server.body)
        fetch.time.sleep.assert_called_once_with(7)

    def test_a_failure_says_could_not_download(self):
        for answers, digest, reason, asked in (
                ([503] * 9, self.digest, 'HTTP 503, after 7 attempts', 7),
                ([404], self.digest, 'HTTP 404', 1),
                ([], 'sha256:' + '0' * 64, 'does not have the pinned checksum, after 7 attempts', 7)):
            Server.answers, Server.asked = list(answers), 0
            with self.assertRaisesRegex(SystemExit, f'could not download tool.zip from 127.0.0.1: .*{reason}'):
                fetch.fetch(self.url, digest, self.directory)
            self.assertEqual(Server.asked, asked)
        self.assertEqual(list(self.directory.rglob('tool.zip')), [])

    def test_the_github_token_goes_to_the_api_only_and_not_to_a_redirect(self):
        with mock.patch.dict(os.environ, GH_TOKEN='test-only-token'), \
                mock.patch('urllib.request.urlopen', side_effect=lambda *_, **__: io.BytesIO(b'')) as asked:
            fetch.download('https://api.github.com/repos/example/tools/releases/assets/1', 'tool')
            request = asked.call_args.args[0]
            self.assertEqual(request.get_header('Authorization'), 'Bearer test-only-token')
            redirect = urllib.request.HTTPRedirectHandler().redirect_request(
                request, None, 302, 'Found', {}, 'https://release-assets.githubusercontent.com/asset')
            self.assertIsNone(redirect.get_header('Authorization'))
            fetch.download('https://example.invalid/asset', 'tool')
            self.assertIsNone(asked.call_args.args[0].get_header('Authorization'))


def wheel(path):
    """The smallest wheel pip installs: a module `pinned`."""
    with zipfile.ZipFile(path, 'w') as out:
        out.writestr('pinned.py', 'value = 7\n')
        out.writestr('pinned-1.0.dist-info/METADATA', 'Metadata-Version: 2.1\nName: pinned\nVersion: 1.0\n')
        out.writestr('pinned-1.0.dist-info/WHEEL',
                     'Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n')
        out.writestr('pinned-1.0.dist-info/RECORD', '')


def tarball(path):
    """The smallest npm package: a module `pinned`."""
    with tarfile.open(path, 'w:gz') as out:
        for name, text in (('package/package.json', '{"name": "pinned", "version": "1.0.0"}'),
                           ('package/index.js', 'module.exports = 7;\n')):
            entry = tarfile.TarInfo(name)
            entry.size = len(text)
            out.addfile(entry, io.BytesIO(text.encode()))


class Installs(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = pathlib.Path(directory.name)
        for patch in (mock.patch.object(fetch, 'ROOT', self.directory),
                      mock.patch.dict(os.environ, SOLIDDRAFT_DOWNLOADS=str(self.directory / 'cache'))):
            patch.start()
            self.addCleanup(patch.stop)

    def test_a_cached_set_is_named_by_its_own_files_alone(self):
        def pins(own, other, **more):
            return json.dumps({'set': [{'url': 'https://one.invalid/a.zip', 'sha256': own * 64, **more}],
                               'other': [{'url': 'https://one.invalid/b.zip', 'sha256': other * 64}]})
        keys = []
        for text in (pins('1', '2'), pins('1', '3', mirrors=['https://two.invalid/a.zip']), pins('4', '2')):
            (self.directory / 'downloads.json').write_text(text)
            keys.append(fetch.key('set'))
        self.assertEqual(keys[0], keys[1])
        self.assertNotEqual(keys[0], keys[2])

    @unittest.skipIf(shutil.which('npm') is None, 'npm is not installed')
    def test_npm_installs_a_lockfile_from_the_cache_without_its_registry(self):
        package = self.directory / 'pinned-1.0.0.tgz'
        tarball(package)
        integrity = 'sha512-' + base64.b64encode(hashlib.sha512(package.read_bytes()).digest()).decode()
        project = self.directory / 'npm/set'
        project.mkdir(parents=True)
        manifest = {'name': 'set', 'version': '1.0.0', 'dependencies': {'pinned': '1.0.0'}}
        (project / 'package.json').write_text(json.dumps(manifest))
        (project / 'package-lock.json').write_text(json.dumps({
            'name': 'set', 'version': '1.0.0', 'lockfileVersion': 3, 'requires': True, 'packages': {
                '': manifest, 'node_modules/pinned': {
                    'version': '1.0.0', 'resolved': package.as_uri(), 'integrity': integrity}}}))
        (self.directory / 'downloads.json').write_text('{}')
        fetch.get('set')
        package.unlink()  # The registry is gone.
        fetch.npm('set', self.directory / 'installed')
        self.assertEqual((self.directory / 'installed/node_modules/pinned/index.js').read_text(),
                         'module.exports = 7;\n')

    def test_pip_installs_a_set_of_wheels_from_the_cache_without_its_index(self):
        package = self.directory / 'pinned-1.0-py3-none-any.whl'
        wheel(package)
        (self.directory / 'downloads.json').write_text(json.dumps({'set': [
            {'url': package.as_uri(), 'sha256': hashlib.sha256(package.read_bytes()).hexdigest()}]}))
        fetch.get('set')
        package.unlink()
        subprocess.run([sys.executable, '-m', 'venv', self.directory / 'venv'], check=True)
        python = self.directory / 'venv' / ('Scripts/python.exe' if os.name == 'nt' else 'bin/python')
        with mock.patch.object(fetch.subprocess, 'run', wraps=subprocess.run) as ran:
            fetch.pip('set', str(python))
        self.assertIn('--no-index', ran.call_args.args[0])
        value = subprocess.run([python, '-c', 'import pinned; print(pinned.value)'],
                               capture_output=True, text=True, check=True).stdout
        self.assertEqual(value, '7\n')


class Checks(unittest.TestCase):
    def test_no_workflow_downloads_beside_fetch(self):
        beside = re.compile(r'pip3? install|npm (install|i|ci) |playwright\S* install|\bwget\b|curl [^\n]*https?://(?!localhost)')
        found = [f'{path.name}: {line.strip()}'
                 for path in sorted((ROOT / '.github').rglob('*.yml'))
                 for line in path.read_text(encoding='utf-8').splitlines() if beside.search(line)]
        self.assertEqual(found, [], 'take these through ci/fetch.py')


if __name__ == '__main__':
    unittest.main()
