"""The builder of the test archive, the documentation tests and the shares of the scenarios."""
import argparse
import contextlib
import importlib.util
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location('run_tests', ROOT / 'ci/run-tests.py')
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)


def plan(folder, tests):
    path = pathlib.Path(folder) / 'plan.json'
    path.write_text(json.dumps({'parts': ['test-macos'], 'macos_tests': tests}))
    return path


class Runner(unittest.TestCase):
    def test_the_whole_workspace_or_the_named_files_are_built(self):
        self.assertEqual(runner.cargo_args(None), ['--workspace', '--all-features', '--locked'])
        named = {'package': 'soliddraft-app', 'files': ['plastic', 'sweep_app']}
        self.assertEqual(runner.cargo_args(named), ['-p', 'soliddraft-app', '--test', 'suite', '-E',
                                                    'test(/^(plastic|sweep_app)::/)', '--all-features', '--locked'])
        self.assertEqual(runner.cargo_args(named, docs=True), ['-p', 'soliddraft-app', '--all-features', '--locked'])

    def test_only_names_reach_cargo(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertIsNone(runner.named_tests(None))
            self.assertIsNone(runner.named_tests(plan(folder, None)))
            for package, files in (('--workspace', []), ('../outside', []), ('soliddraft-app', ['a b']),
                                   ('soliddraft-app', ['--all']), ('soliddraft-app', ['.*'])):
                with self.subTest(package=package, files=files), self.assertRaises(ValueError):
                    runner.named_tests(plan(folder, {'package': package, 'files': files}))

    def test_a_failed_scenario_does_not_stop_the_others(self):
        with tempfile.TemporaryDirectory() as folder:
            args = argparse.Namespace(command='scenarios', out=pathlib.Path(folder), shard=None)
            ran = [subprocess.CompletedProcess([], 7)] + [subprocess.CompletedProcess([], 0)] * 500
            with mock.patch.object(runner.subprocess, 'run', side_effect=ran) as invoke, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(runner.run(args), 1)
            self.assertEqual(invoke.call_count, len(list((ROOT / 'ci/scenarios').glob('*.json'))))

    def test_the_shares_hold_every_scenario_once(self):
        expected = sorted(f'ci/scenarios/{path.name}' for path in (ROOT / 'ci/scenarios').glob('*.json'))
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        seen = []
        for index in range(1, 4):
            args = argparse.Namespace(command='scenarios',
                                      out=pathlib.Path(temporary.name) / str(index),
                                      shard=f'{index}/3')
            with mock.patch.object(runner.subprocess, 'run',
                    return_value=subprocess.CompletedProcess([], 0)) as invoke, \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(runner.run(args), 0)
                seen.extend(call.args[0][2] for call in invoke.call_args_list)
        self.assertEqual(sorted(seen), expected)
        self.assertEqual(len(set(seen)), len(seen))

    def test_build_and_doc_failures_propagate(self):
        for command in ('test-build', 'test-doc'):
            with mock.patch.object(runner.subprocess, 'run', return_value=subprocess.CompletedProcess([], 7)) as invoke, \
                    contextlib.redirect_stdout(io.StringIO()):
                args = argparse.Namespace(command=command, plan=None, archive='archive.tar.zst')
                self.assertEqual(runner.run(args), 7)
                if command == 'test-build':
                    self.assertIn('--workspace', invoke.call_args.args[0])
                else:
                    self.assertEqual(invoke.call_args.args[0][0:2], ['cargo', 'metadata'])

    def test_archive_cannot_succeed_with_no_tests(self):
        args = argparse.Namespace(command='test-build', plan=None, archive='archive.tar.zst')
        for count in (0, -1, '1', None, True):
            with self.subTest(count=count), mock.patch.object(runner.subprocess, 'run',
                    return_value=subprocess.CompletedProcess([], 0, json.dumps({'test-count': count}))) as invoke, \
                    contextlib.redirect_stdout(io.StringIO()):
                with self.assertRaises(ValueError):
                    runner.run(args)
                self.assertEqual(invoke.call_count, 1)
        with mock.patch.object(runner.subprocess, 'run', side_effect=[
                subprocess.CompletedProcess([], 0, '{"test-count": 1}'),
                subprocess.CompletedProcess([], 0)]) as invoke, contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(runner.run(args), 0)
            self.assertEqual(invoke.call_args.args[0][1:3], ['nextest', 'archive'])


class DocumentationTests(unittest.TestCase):
    """The runner and Cargo on tiny workspaces of a library and a program."""

    def fixture(self, members, selected, library_doc='assert_eq!(2 + 2, 4);'):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = pathlib.Path(temporary.name)
        (root / 'ci').mkdir()
        shutil.copy2(ROOT / 'ci/run-tests.py', root / 'ci/run-tests.py')
        (root / 'Cargo.toml').write_text('[workspace]\nresolver = "2"\nmembers = ' + json.dumps(members) + '\n')
        for kind in members:
            package = root / kind
            (package / 'src').mkdir(parents=True)
            (package / 'Cargo.toml').write_text(
                f'[package]\nname = "soliddraft-doc-{kind}"\nversion = "0.1.0"\nedition = "2021"\n')
            source = ('/// ```\n/// ' + library_doc + '\n/// ```\npub fn answer() {}\n'
                      if kind == 'lib' else 'fn main() {}\n')
            (package / 'src' / ('lib.rs' if kind == 'lib' else 'main.rs')).write_text(source)
        env = dict(os.environ, CARGO_BUILD_JOBS='1', CARGO_NET_OFFLINE='true',
                   CARGO_TARGET_DIR=str(root / 'target'))
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env,
                       capture_output=True, text=True, check=True, timeout=30)
        named = None if selected is None else {'package': f'soliddraft-doc-{selected}', 'files': []}
        return subprocess.run([sys.executable, str(root / 'ci/run-tests.py'), 'test-doc',
                               '--plan', str(plan(root, named))], cwd=root, env=env,
                              capture_output=True, text=True, timeout=60)

    def test_a_program_has_none(self):
        for members, selected in ((['bin'], None), (['lib', 'bin'], 'bin')):
            with self.subTest(members=members, selected=selected):
                result = self.fixture(members, selected)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('no documentation tests', result.stdout)
                self.assertNotIn('Doc-tests', result.stdout + result.stderr)

    def test_a_library_runs_its_own(self):
        for members, selected in ((['lib', 'bin'], None), (['lib', 'bin'], 'lib')):
            with self.subTest(members=members, selected=selected):
                result = self.fixture(members, selected)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('1 passed', result.stdout + result.stderr)

    def test_a_failure_and_an_unknown_package_are_seen(self):
        self.assertIn('doctest failed', self.fixture(['lib'], None, 'assert_eq!(2 + 2, 5);').stderr)
        result = self.fixture(['lib'], 'missing')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('no such package', result.stderr)


if __name__ == '__main__':
    unittest.main()
