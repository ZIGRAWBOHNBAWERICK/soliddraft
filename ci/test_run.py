"""The installed pre-push hook runs the hosted lint commands and rejects failures."""

import hashlib
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
import urllib.error
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parent.parent


class TestCommandWrapper(unittest.TestCase):
    def test_optional_arguments_and_failures_reach_the_python_runner(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            subprocess.run(['git', 'init', '-q', root], check=True)
            (root / 'ci').mkdir()
            shutil.copy2(ROOT / 'ci/run', root / 'ci/run')
            binaries = root / 'bin'
            binaries.mkdir()
            python = binaries / 'python3'
            python.write_text(f'#!{sys.executable}\n'
                              'import json, os, pathlib, sys\n'
                              'pathlib.Path(os.environ["WRAPPER_LOG"]).write_text(json.dumps(sys.argv[1:]))\n'
                              'sys.exit(int(os.environ["WRAPPER_EXIT"]))\n')
            python.chmod(0o755)
            log = root / 'arguments.json'
            cases = [
                (['test-build', 'test archive.tar.zst'],
                 ['ci/run-selected.py', 'test-build', 'test archive.tar.zst']),
                (['test-build', 'test archive.tar.zst', 'selected work.json'],
                 ['ci/run-selected.py', 'test-build', 'test archive.tar.zst', '--selection', 'selected work.json']),
                (['test-shard', 'test archive.tar.zst', '1/2', 'case report.json', 'full inventory.json'],
                 ['ci/balance.py', 'run', 'test archive.tar.zst', '1/2', '--metadata', 'case report.json', '--inventory', 'full inventory.json']),
                (['test-build-shards', 'archives dir', 'selected work.json'],
                 ['ci/run-selected.py', 'test-build-shards', 'archives dir', '--selection', 'selected work.json', '--partition-output', 'matrix output']),
                (['test-doc'], ['ci/run-selected.py', 'test-doc']),
                (['test-doc', 'selected work.json'],
                 ['ci/run-selected.py', 'test-doc', '--selection', 'selected work.json']),
                (['test-shard', 'test archive.tar.zst', '1/2'],
                 ['ci/balance.py', 'run', 'test archive.tar.zst', '1/2']),
                (['test-shard', 'test archive.tar.zst', '1/2', 'case report.json'],
                 ['ci/balance.py', 'run', 'test archive.tar.zst', '1/2', '--metadata', 'case report.json']),
            ]
            for arguments, expected in cases:
                for code in (0, 7):
                    with self.subTest(arguments=arguments, code=code):
                        log.unlink(missing_ok=True)
                        env = dict(os.environ, PATH=f'{binaries}:{os.environ["PATH"]}',
                                   WRAPPER_LOG=str(log), WRAPPER_EXIT=str(code), GITHUB_OUTPUT='matrix output')
                        result = subprocess.run([root / 'ci/run', *arguments], cwd=root / 'ci',
                                                env=env, capture_output=True, text=True)
                        self.assertEqual(result.returncode, code, result.stderr)
                        self.assertEqual(json.loads(log.read_text()), expected)


class LintHook(unittest.TestCase):
    def test_hook_runs_from_a_subdirectory_and_propagates_failures(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            subprocess.run(['git', 'init', '-q', root], check=True)
            for name in ('ci/run', 'ci/bootstrap', 'ci/hooks/pre-push'):
                target = root / name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / name, target)
            subprocess.run([root / 'ci/bootstrap'], cwd=root, check=True, capture_output=True)
            setting = subprocess.check_output(
                ['git', 'config', '--local', '--get', 'core.hooksPath'], cwd=root, text=True)
            self.assertEqual(setting.strip(), 'ci/hooks')
            binaries = root / 'bin'
            binaries.mkdir()
            for tool in ('cargo', 'python3'):
                path = binaries / tool
                path.write_text('#!/bin/sh\n'
                                f'echo "{tool} $*" >> "$COMMAND_LOG"\n'
                                '[ "$*" != "$FAIL_COMMAND" ] || exit 7\n')
                path.chmod(0o755)
            commands = ['cargo fmt --all --check',
                        'cargo clippy --workspace --all-targets --all-features -- -D warnings',
                        "python3 -m unittest discover -s ci -p test_*.py",
                        "python3 -m unittest discover -s ci/gpu-acceptance -p test_*.py"]
            log = root / 'commands'
            for failure, expected in (('', commands), ('fmt --all --check', commands[:1]),
                                      (commands[1].removeprefix('cargo '), commands[:2])):
                with self.subTest(failure=failure):
                    log.unlink(missing_ok=True)
                    env = dict(os.environ, PATH=f'{binaries}:{os.environ["PATH"]}',
                               COMMAND_LOG=str(log), FAIL_COMMAND=failure)
                    result = subprocess.run([root / 'ci/hooks/pre-push'], cwd=root / 'ci', env=env)
                    self.assertEqual(result.returncode, 7 if failure else 0)
                    self.assertEqual(log.read_text().splitlines(), expected)


def pinned_payload(binary):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode='w:gz') as archive:
        entry = tarfile.TarInfo('cargo-nextest')
        entry.size = len(binary)
        archive.addfile(entry, io.BytesIO(binary))
    return stream.getvalue()


def bootstrap_script():
    return (ROOT / 'ci/install-tool.py').read_text()


class PinnedTools(unittest.TestCase):
    def test_wasm_bindgen_cli_matches_the_locked_crate(self):
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
        versions = {p['version'] for p in lock['package'] if p['name'] == 'wasm-bindgen'}
        tools = json.loads((ROOT / 'ci/tools').read_text())
        self.assertEqual(versions, {tools['wasm-bindgen']['version']})

    def test_raw_packaging_helper_is_verified_and_installed_without_extraction(self):
        payload = b'#!/bin/sh\necho helper\n'
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory) / 'repo'
            (root / 'ci').mkdir(parents=True)
            prefix = pathlib.Path(directory) / 'tools'
            asset = {'target': 'x86_64', 'format': 'raw',
                     'url': 'https://api.github.com/repos/example/tools/releases/assets/1',
                     'sha256': hashlib.sha256(payload).hexdigest()}
            (root / 'ci/tools').write_text(json.dumps({'helper': {'version': 'asset-1',
                'binary': 'helper.AppImage', 'platforms': {'Linux-x86_64': asset}}}))
            with mock.patch.object(sys, 'argv', ['bootstrap', str(root), str(prefix), 'helper']), \
                 mock.patch('platform.system', return_value='Linux'), \
                 mock.patch('platform.machine', return_value='x86_64'), \
                 mock.patch('urllib.request.urlopen', return_value=io.BytesIO(payload)) as download:
                exec(compile(bootstrap_script(), 'bootstrap', 'exec'), {'__name__': '__main__'})
                self.assertEqual(download.call_args.args[0].full_url, asset['url'])
                self.assertEqual((prefix / 'bin/helper.AppImage').read_bytes(), payload)
                self.assertTrue(os.access(prefix / 'bin/helper.AppImage', os.X_OK))

    def test_verified_binary_survives_outage_and_corruption_triggers_repair(self):
        binary = b'#!/bin/sh\necho pinned-nextest\n'
        payload = pinned_payload(binary)
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory) / 'repo'
            (root / 'ci').mkdir(parents=True)
            prefix = pathlib.Path(directory) / 'tools'
            asset = {'target': 'x86_64-unknown-linux-gnu',
                     'sha256': hashlib.sha256(payload).hexdigest()}
            (root / 'ci/tools').write_text(json.dumps({'cargo-nextest': {
                'version': '0.9.148', 'platforms': {'Linux-x86_64': asset}}}))
            with mock.patch.object(sys, 'argv', ['bootstrap', str(root), str(prefix)]), \
                 mock.patch('platform.system', return_value='Linux'), \
                 mock.patch('platform.machine', return_value='x86_64'):
                with mock.patch('urllib.request.urlopen', return_value=io.BytesIO(payload)) as download:
                    exec(compile(bootstrap_script(), 'bootstrap', 'exec'), {'__name__': '__main__'})
                    download.assert_called_once()
                with mock.patch('urllib.request.urlopen', side_effect=AssertionError('network is down')) as download:
                    exec(compile(bootstrap_script(), 'bootstrap', 'exec'), {'__name__': '__main__'})
                    download.assert_not_called()
                (prefix / 'bin/cargo-nextest').write_bytes(b'corrupt')
                with mock.patch('urllib.request.urlopen', return_value=io.BytesIO(payload)) as download:
                    exec(compile(bootstrap_script(), 'bootstrap', 'exec'), {'__name__': '__main__'})
                    download.assert_called_once()
                self.assertEqual((prefix / 'bin/cargo-nextest').read_bytes(), binary)

    def test_installer_checks_hash_and_writes_only_the_given_prefix(self):
        script = bootstrap_script()
        binary = b'#!/bin/sh\necho pinned-nextest\n'
        payload = pinned_payload(binary)
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory) / 'repo'
            (root / 'ci').mkdir(parents=True)
            prefix = pathlib.Path(directory) / 'tools'
            asset = {'target': 'x86_64-unknown-linux-gnu',
                     'sha256': hashlib.sha256(payload).hexdigest()}
            tools = {'cargo-nextest': {'version': '0.9.148', 'platforms': {'Linux-x86_64': asset}}}
            for valid in (True, False):
                if not valid:
                    asset['sha256'] = '0' * 64
                (root / 'ci/tools').write_text(json.dumps(tools))
                with mock.patch.object(sys, 'argv', ['bootstrap', str(root), str(prefix)]), \
                     mock.patch('platform.system', return_value='Linux'), \
                     mock.patch('platform.machine', return_value='x86_64'), \
                     mock.patch('time.sleep'), mock.patch('sys.stderr', io.StringIO()), \
                     mock.patch('urllib.request.urlopen',
                                side_effect=lambda *_, **__: io.BytesIO(payload)):
                    if valid:
                        exec(compile(script, 'bootstrap', 'exec'), {'__name__': '__main__'})
                    else:
                        with self.assertRaisesRegex(SystemExit, 'does not have the pinned checksum'):
                            exec(compile(script, 'bootstrap', 'exec'), {'__name__': '__main__'})
                self.assertEqual((prefix / 'bin/cargo-nextest').read_bytes(), binary)
            self.assertEqual({str(p.relative_to(prefix)) for p in prefix.rglob('*')},
                             {'bin', 'bin/cargo-nextest', '.cargo-nextest.json'})
