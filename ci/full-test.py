#!/usr/bin/env python3
"""Says which parts of the full test run, and whether all of them passed.

The full test runs whole: every night on main, before a release, and by hand. A run by hand can
ask for one part of it instead.

    python3 ci/full-test.py plan PLAN.json   # reads EVENT, REF and the inputs from the environment
    python3 ci/full-test.py gate PLAN.json NEEDS.json
"""
import json
import os
import pathlib
import sys

# Each part, and the jobs of hosted.yml that do it.
PARTS = {
    'lint': ['lint'],
    'msrv': ['msrv'],
    'kernel': ['kernel'],
    'step-opencascade': ['step-opencascade', 'step-nist'],
    'test-linux': ['build-linux', 'partition-linux', 'test-linux'],
    'test-macos': ['build-macos', 'test-macos'],
    'test-windows': ['test-windows'],
    'web': ['web'],
    'interactive-linux': ['interactive-linux'],
    'interactive-macos': ['interactive-macos'],
    'application-loop': ['application-loop'],
    'package-linux': ['packaging'],
    'package-macos': ['packaging'],
    'package-web': ['packaging'],
    'package-windows': ['packaging'],
}
WINDOWS = {'test-windows', 'package-windows'}
NOT_LINUX = {'test-macos', 'interactive-macos'}


def plan(environment):
    """The parts to run, and the only macOS tests to run when some are named."""
    asked = {name: environment.get(name, '') not in ('', 'false')
             for name in ('REFRESH_CATALLAX_VIEWS', 'BENCHMARK_LINUX_ONLY', 'MACOS_TESTS')}
    windows = environment.get('WINDOWS') == 'true'
    if sum(asked.values()) + (windows and any(asked.values())) > 1:
        raise ValueError('A run by hand asks for one thing: ' + ', '.join(name for name in asked if asked[name]))
    if asked['REFRESH_CATALLAX_VIEWS']:
        return ['kernel'], None
    if asked['MACOS_TESTS']:
        package, *files = environment['MACOS_TESTS'].split()
        return ['test-macos'], {'package': package, 'files': sorted(set(files))}
    if asked['BENCHMARK_LINUX_ONLY']:
        return [part for part in PARTS if part not in WINDOWS | NOT_LINUX and not part.startswith('package-')], None
    release = environment.get('EVENT') == 'push' and environment.get('REF', '').startswith('refs/heads/release/')
    return [part for part in PARTS if windows or release or part not in WINDOWS], None


def problems(parts, needs):
    """What keeps the gate shut: a planned job that did not succeed, or another that failed."""
    wanted = {job for part in parts for job in PARTS[part]}
    found = [f'{job} is not one of the jobs the gate waits for' for job in sorted(wanted - set(needs))]
    for job, result in sorted((job, need['result']) for job, need in needs.items()):
        if result != 'success' and (job in wanted or job == 'plan' or result != 'skipped'):
            found.append(f'{job}: {result}')
    return found


def main():
    command, path = sys.argv[1], pathlib.Path(sys.argv[2])
    if command == 'plan':
        parts, tests = plan(os.environ)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps({'parts': parts, 'macos_tests': tests}, indent=2) + '\n')
        packages = str(any(part.startswith('package-') for part in parts)).lower()
        with open(os.environ['GITHUB_OUTPUT'], 'a') as output:
            output.write(f'parts={json.dumps(parts)}\npackaging={packages}\n')
        said = 'Parts: ' + ', '.join(parts) + (f'\n\nOnly these macOS tests: {tests}' if tests else '')
        code = 0
    else:
        parts = json.loads(path.read_text())['parts']
        found = problems(parts, json.loads(pathlib.Path(sys.argv[3]).read_text()))
        said = '\n'.join(found) or f'All {len(parts)} parts passed.'
        code = int(bool(found))
    print(said)
    if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(summary, 'a') as out:
            out.write(said + '\n')
    return code


if __name__ == '__main__':
    sys.exit(main())
