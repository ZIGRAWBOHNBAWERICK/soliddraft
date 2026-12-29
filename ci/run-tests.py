#!/usr/bin/env python3
"""Builds the workspace tests, runs the documentation tests or runs a share of the scenarios.

A plan of ci/full-test.py can name the only macOS tests to build. Its words come from a person
who started the run, so they are checked and never reach a shell.
"""
import argparse
import json
import pathlib
import re
import shutil
import subprocess
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent


def named_tests(plan):
    """The package and files of the only tests to build, or None for all."""
    named = json.loads(plan.read_text())['macos_tests'] if plan else None
    if named is not None and not (re.fullmatch(r'soliddraft-[a-z0-9-]+', named['package'])
                                  and all(re.fullmatch(r'\w+', file) for file in named['files'])):
        raise ValueError(f'not a package and its test files: {named}')
    return named


def cargo_args(named, docs=False):
    args = ['-p', named['package']] if named else ['--workspace']
    if named and named['files'] and not docs:
        # A crate's integration tests are one program, with a module for each file.
        args += ['--test', 'suite', '-E', f"test(/^({'|'.join(named['files'])})::/)"]
    return args + ['--all-features', '--locked']


def doctest_packages(named, metadata):
    """The packages with a library: Cargo decides which of its documentation tests to run."""
    members = set(metadata['workspace_members'])
    packages = {p['name']: p for p in metadata['packages'] if p['id'] in members}
    if named and named['package'] not in packages:
        raise ValueError(f"no such package: {named['package']}")
    library = {'lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro'}
    return sorted(name for name in ([named['package']] if named else packages)
                  if any(library.intersection(target['kind']) for target in packages[name]['targets']))


def show_free(path, stage):
    """Says how much room is left, so that a build's growth is seen before it fails."""
    disk = shutil.disk_usage(path)
    print(f'Disk space {stage}: {disk.free / 1e9:.1f} GB free of {disk.total / 1e9:.1f} GB', flush=True)


def run(args):
    named = named_tests(getattr(args, 'plan', None))
    if args.command == 'test-build':
        # Listing compiles the same tests; archive reuses those build outputs.
        listing = ['cargo', 'nextest', 'list', *cargo_args(named), '--message-format', 'json']
        print(json.dumps(listing), flush=True)
        result = subprocess.run(listing, cwd=ROOT, capture_output=True, text=True)
        if result.returncode:
            print(result.stderr, file=sys.stderr)
            return result.returncode
        show_free(ROOT, 'after the build')
        live = json.loads(result.stdout)
        count = live['test-count']
        if type(count) is not int or count <= 0:
            raise ValueError('the archive has no test')
        print(f'The archive has {count} tests', flush=True)
        command = ['cargo', 'nextest', 'archive', *cargo_args(named), '--archive-file', args.archive]
        print(json.dumps(command), flush=True)
        return subprocess.run(command, cwd=ROOT).returncode
    if args.command == 'test-doc':
        command = ['cargo', 'metadata', '--format-version', '1', '--no-deps', '--locked']
        print(json.dumps(command), flush=True)
        result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
        if result.stderr:
            print(result.stderr, end='', file=sys.stderr)
        if result.returncode:
            return result.returncode
        eligible = doctest_packages(named, json.loads(result.stdout))
        if not eligible:
            print('This package has no library, so no documentation tests.', flush=True)
            return 0
        print('Libraries with documentation tests: ' + json.dumps(eligible), flush=True)
        command = ['cargo', 'test', *cargo_args(named, docs=True), '--doc', '--no-fail-fast']
        print(json.dumps(command), flush=True)
        return subprocess.run(command, cwd=ROOT).returncode
    paths = sorted(str(path.relative_to(ROOT)) for path in (ROOT / 'ci/scenarios').glob('*.json'))
    if not paths:
        raise ValueError('there are no scenarios')
    if args.shard:
        from balance import partition
        index, count = map(int, args.shard.split('/'))
        if not 1 <= index <= count:
            raise ValueError('shard must be K/N with 1 <= K <= N')
        timings = json.loads((ROOT / 'ci/scenario-durations.json').read_text())['seconds']
        shards, loads = partition(paths, timings, count)
        paths = shards[index - 1]
        print(f'Scenario shard {args.shard}: estimated seconds {loads}', flush=True)
    print(f'Running {len(paths)} application scenarios: {json.dumps(paths)}', flush=True)
    failed = False
    durations = {}
    args.out.mkdir(parents=True, exist_ok=True)
    for path in paths:
        command = [sys.executable, str(ROOT / 'ci/run-scenarios.py'), path,
                   '--soliddraft', 'target/release/soliddraft',
                   '--catallax-verify', 'target/release/catallax-verify',
                   '--out', str(args.out / pathlib.PurePosixPath(path).stem)]
        started = time.monotonic()
        if subprocess.run(command, cwd=ROOT).returncode:
            failed = True
        durations[path] = round(time.monotonic() - started, 3)
        (args.out / 'scenario-times.json').write_text(json.dumps({'seconds': durations}, indent=2) + '\n')
    return int(failed)


def main():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest='command', required=True)
    for name in ('test-build', 'test-doc', 'scenarios'):
        command = sub.add_parser(name)
        if name != 'scenarios':
            command.add_argument('--plan', type=pathlib.Path)
        if name == 'test-build':
            command.add_argument('archive')
        if name == 'scenarios':
            command.add_argument('--out', type=pathlib.Path, required=True)
            command.add_argument('--shard', help='duration-balanced K/N share of the scenarios')
    return run(parser.parse_args())


if __name__ == '__main__':
    sys.exit(main())
