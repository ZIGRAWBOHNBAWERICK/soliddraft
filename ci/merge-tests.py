#!/usr/bin/env python3
"""The merge test: every quick test, and the journeys and the tests of ci/merge-tests.json whatever
they take.

    python3 ci/merge-tests.py run          # build and run them; says which item a failure breaks
    python3 ci/merge-tests.py run 1/2      # one of two machines' share
    python3 ci/merge-tests.py check        # does each listed test exist, and docs/testing.md agree?
    python3 ci/merge-tests.py write        # write the table in docs/testing.md
    python3 ci/merge-tests.py listed       # the listed tests as a filter for nextest
    python3 ci/merge-tests.py quick        # the whole merge test as one

The list names what must never break and the tests that guard it. Hand-picked tests see the faults
their author thought of; the quick ones see many others, and cost seconds. A test is quick when
ci/test-durations.json has it at QUICK seconds or less, or does not have it yet. The list's left_out
names the few that cannot run here, each with its reason.
"""
import argparse
import json
import pathlib
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
LIST = ROOT / 'ci/merge-tests.json'
DOCS = ROOT / 'docs/testing.md'
QUICK = 2.0
TIMES = ROOT / 'ci/test-durations.json'
JUNIT = ROOT / 'target/nextest/ci/junit.xml'
TABLE = re.compile(r'(?<=<!-- merge-tests -->\n).*?(?=<!-- /merge-tests -->)', re.DOTALL)


def items():
    return json.loads(LIST.read_text())['items']


def everything_quick(listed):
    return quick(listed, json.loads(TIMES.read_text())['seconds'], json.loads(LIST.read_text())['left_out'])


def table(listed):
    rows = ['| What must never break | How it is proved | Expected value from | Tests |', '| --- | --- | --- | --- |']
    for item in listed:
        tests = '<br>'.join(f'`{test.split(" ", 1)[1]}`' for test in item['tests'])
        rows.append(f"| {item['item']} | {item['proof']} | {item['truth']} | {tests} |")
    return '\n'.join(rows) + '\n'


def problems(listed):
    """What is wrong with the list, without building anything."""
    found, seen = [], set()
    for item in listed:
        if not item['tests']:
            found.append(f"{item['item']}: no test guards it")
        for test in item['tests']:
            if not re.fullmatch(r'soliddraft-[a-z-]+ [a-z0-9_]+::[a-z0-9_]+', test):
                found.append(f'{test}: write "package file::the_test", a test of the crate\'s tests folder')
            else:
                package, name = test.split(' ')
                module, function = name.split('::')
                path = ROOT / 'crates' / package / 'tests' / f'{module}.rs'
                if not path.exists() or not re.search(rf'\n#\[test\]\nfn {function}\(', path.read_text()):
                    found.append(f'{test}: is not there. Renamed or gone? Its item needs a guard')
            if test in seen:
                found.append(f'{test}: listed twice')
            seen.add(test)
    match = TABLE.search(DOCS.read_text())
    if not match or match[0] != table(listed):
        found.append('docs/testing.md: the table differs from the list. Run python3 ci/merge-tests.py write')
    return found


def outcomes(junit):
    """Each test that ran, as "package path::of::the_test", and whether it passed."""
    ran = {}
    for case in ET.parse(junit).getroot().iter('testcase'):
        package = case.attrib['classname'].split('::')[0]
        ran[f"{package} {case.attrib['name']}"] = case.find('failure') is None and case.find('error') is None
    return ran


def verdict(listed, ran):
    """The items whose guard failed, in words."""
    broken = []
    for item in listed:
        bad = [f'  {test} failed' for test in item['tests'] if ran.get(test) is False]
        if bad:
            broken += [f"{item['item']}:", *bad]
    return broken


def quick(listed, times, left_out=()):
    """The whole merge test as nextest's filter."""
    slow = sorted({key.split('\t')[1] for key, seconds in times.items() if seconds > QUICK} | set(left_out))
    return f'({chosen(listed)}) | test(/^journeys/) | not (' + (' | '.join(f'test(={name})' for name in slow) or 'none()') + ')'


def chosen(listed):
    """The listed tests as nextest's filter."""
    tests = [test.split(' ', 1) for item in listed for test in item['tests']]
    return ' | '.join(f'(package({package}) & (' + ' | '.join(
        f'test(={name})' for owner, name in tests if owner == package) + '))' for package in sorted({package for package, _ in tests}))


def command(listed, share):
    share = ['--partition', f'hash:{share}'] if share else []
    return ['cargo', 'nextest', 'run', '--locked', '--workspace', '--all-features', '--config-file', 'ci/nextest.toml',
            '--profile', 'ci', '--no-fail-fast', *share, '-E', everything_quick(listed)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['run', 'check', 'write', 'listed', 'quick'])
    parser.add_argument('share', nargs='?', default='', help='for run: K/N')
    args = parser.parse_args()
    listed = items()
    if args.action == 'write':
        DOCS.write_text(TABLE.sub(lambda _: table(listed), DOCS.read_text()))
        return 0
    if args.action == 'listed':
        print(chosen(listed))
        return 0
    if args.action == 'quick':
        print(everything_quick(listed))
        return 0
    if args.action == 'check':
        found = problems(listed)
        print('\n'.join(found) or f"{sum(len(i['tests']) for i in listed)} tests guard {len(listed)} items",
              file=sys.stderr if found else sys.stdout)
        return int(bool(found))
    JUNIT.unlink(missing_ok=True)
    code = subprocess.run(command(listed, args.share), cwd=ROOT).returncode
    if not JUNIT.exists():
        return code or 1
    ran = outcomes(JUNIT)
    broken = verdict(listed, ran)
    failed = sorted(test for test, passed in ran.items() if not passed)
    print('\n' + '\n'.join([f'{len(failed)} of {len(ran)} tests failed', *failed]))
    if broken:
        print('\n' + '\n'.join(['What must never break, broken:', *broken]))
    return int(bool(failed) or code != 0)


if __name__ == '__main__':
    sys.exit(main())
