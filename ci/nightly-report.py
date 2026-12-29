#!/usr/bin/env python3
"""Says in a GitHub issue what failed in the nightly full test of main, and since which merge.

It reads the run's jobs and their logs, then walks back through earlier nights until each
failure was last seen to pass. One issue stays open while main is red: every red night
rewrites it and adds a comment, and the first green night closes it.

    python3 ci/nightly-report.py RUN_ID            # print the report
    python3 ci/nightly-report.py RUN_ID --publish  # and open, update or close the issue
"""
import argparse
import json
import os
import re
import subprocess
import sys

# Each run that is read has an issue of its own.
WATCHED = {
    'Hosted CI': ('hosted.yml', 'The full test fails on main', 'full test'),
    'Edit speed': ('edit-speed.yml', 'An edit is slower on main', 'speed check'),
}
NIGHTS = 14
# These jobs only repeat what another one found.
ECHOES = re.compile(r'^Workspace \(Linux, shard|gate$')
STAMP = re.compile(r'^\ufeff?\d{4}-\d\d-\d\dT[\d:.]+Z ')
COLOUR = re.compile(r'\x1b\[[0-9;]*m')
NEXTEST = re.compile(r'\s*(?:TRY \d+ )?(FAIL|TIMEOUT|SIG[A-Z]+|ABORT)\s+\[[^\]]*\]\s+(?:\([^)]*\)\s+)?(\S+)\s+(\S.*?)\s*$')
LIBTEST = re.compile(r'test (\S+)(?: - should panic)? \.\.\. FAILED$')
UNITTEST = re.compile(r'(?:FAIL|ERROR): (test_\S+) \(')
SLOWER = re.compile(r'slower: (.+), (\d+ to \d+ ms)$')


def failures(log, job, step):
    """The failed tests a job's log names, each with a word on how; else the job's failed step."""
    found = {}
    for line in log.splitlines():
        line = COLOUR.sub('', STAMP.sub('', line))
        if match := NEXTEST.match(line):
            how = {'FAIL': 'failed', 'TIMEOUT': 'ran out of time'}.get(match[1], 'crashed')
            found[f'{match[2]} {match[3]}'] = how
        elif match := LIBTEST.match(line) or UNITTEST.match(line):
            found[match[1]] = 'failed'
        elif match := SLOWER.match(line):
            found[match[1]] = f'went from {match[2]}'
        elif line.startswith('{"bundle"'):
            try:
                bundle = json.loads(line)
            except ValueError:
                continue
            if bundle.get('pass') is False:
                found[f"scenario {bundle['bundle'].rsplit('/', 1)[-1]}"] = 'failed'
    return found or {f'{job}: {step}': 'failed'}


class GitHub:
    def __init__(self, repository):
        self.root = f'repos/{repository}'
        self.nights = {}

    def call(self, path, *flags):
        result = subprocess.run(['gh', 'api', f'{self.root}/{path}', *flags], capture_output=True)
        if result.returncode:
            raise RuntimeError(f'{path}: {result.stderr.decode(errors="replace").strip()}')
        return result.stdout.decode(errors='replace')

    def read(self, path):
        return json.loads(self.call(path))

    def night(self, run):
        """What failed in a run, by job, and the jobs that passed."""
        if run not in self.nights:
            jobs = self.read(f'actions/runs/{run}/jobs?per_page=100')['jobs']
            failed, passed = {}, set()
            for job in jobs:
                name = job['name']
                if ECHOES.search(name):
                    continue
                if job['conclusion'] == 'success':
                    passed.add(name)
                elif job['conclusion'] in ('failure', 'timed_out'):
                    step = next((s['name'] for s in job['steps'] or [] if s['conclusion'] == 'failure'),
                                'ran out of time' if job['conclusion'] == 'timed_out' else 'did not start')
                    try:
                        log = self.call(f"actions/jobs/{job['id']}/logs", '--allow-escape-sequences')
                    except RuntimeError as error:
                        log = ''
                        print(f'{name}: no log ({error})', file=sys.stderr)
                    for test, how in failures(log, name, step).items():
                        failed[test] = {'how': how, 'job': name, 'url': job['html_url']}
            self.nights[run] = failed, passed
        return self.nights[run]


def family(job):
    """A job without its part number: a test may move between the parts of one job."""
    return re.sub(r'\s*\(\w+\)$|[\s(,]*(?:shard|partition)?\s*\d+/\d+\)?$', '', job)


def last_pass(github, test, job, earlier):
    """The newest earlier night that ran the test and passed it, and the first red one after it."""
    first = None
    for run in earlier:
        failed, passed = github.night(run['id'])
        if test in failed:
            first = run
        elif any(family(name) == family(job) for name in passed) and not any(
                family(found['job']) == family(job) and found['how'] == 'did not start' for found in failed.values()):
            return run, first
    return None, first


def merges(github, good, bad):
    commits = github.read(f'compare/{good}...{bad}?per_page=100')['commits']
    return [(c['sha'][:9], c['commit']['message'].splitlines()[0]) for c in commits if len(c['parents']) == 1]


def watched(run):
    return WATCHED[run.get('name', 'Hosted CI')]


def day(run):
    return run['created_at'][:10]


def report(github, run, earlier):
    failed, _ = github.night(run['id'])
    lines = [f"The nightly {watched(run)[2]} of {day(run)} on [`{run['head_sha'][:9]}`]"
             f"({run['html_url']}) {'was stopped before its end' if run['conclusion'] == 'cancelled' else 'failed'}."]
    if not failed:
        return '\n'.join([*lines, '', 'No job names a failure. Read the run.']), failed
    groups = {}
    for test, found in sorted(failed.items()):
        good, first = last_pass(github, test, found['job'], earlier)
        groups.setdefault((good['id'] if good else None), []).append((test, found, good, first or run))
    for entries in groups.values():
        good, first = entries[0][2], min((entry[3] for entry in entries), key=lambda r: r['created_at'])
        lines.append('')
        for test, found, _, since in entries:
            lines.append(f"- `{test}` {found['how']} in [{found['job']}]({found['url']}), red since {day(since)}")
        lines.append('')
        if good is None:
            lines.append(f'Every one of the last {NIGHTS} nights has it, or did not get that far.')
            continue
        between = merges(github, good['head_sha'], first['head_sha'])
        if between:
            lines.append(f'The night of {day(good)} did not have it. Merged after that, up to the first red night:')
            lines += [''] + [f'- {sha} {title}' for sha, title in between]
        else:
            lines.append(f'The night of {day(good)} ran the same commit without it, so it does not fail every time.')
    return '\n'.join(lines), failed


def publish(github, run, text, green):
    title = watched(run)[1]
    issues = [i for i in github.read('issues?state=open&per_page=100') if i['title'] == title and 'pull_request' not in i]
    if green:
        for issue in issues:
            github.call(f"issues/{issue['number']}/comments", '-f', f"body=The nightly {watched(run)[2]} of {day(run)} passed.")
            github.call(f"issues/{issue['number']}", '-X', 'PATCH', '-f', 'state=closed')
        return
    if not issues:
        github.call('issues', '-f', f'title={title}', '-f', f'body={text}')
        return
    number = issues[0]['number']
    github.call(f'issues/{number}', '-X', 'PATCH', '-f', f'body={text}')
    github.call(f'issues/{number}/comments', '-f', f"body=Red again on {day(run)}. The text above is up to date.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run', type=int)
    parser.add_argument('--publish', action='store_true')
    args = parser.parse_args()
    github = GitHub(os.environ.get('GITHUB_REPOSITORY', 'ZIGRAWBOHNBAWERICK/soliddraft'))
    run = github.read(f'actions/runs/{args.run}')
    nights = github.read(f'actions/workflows/{watched(run)[0]}/runs?event=schedule&branch=main&per_page={2 * NIGHTS}')
    earlier = [n for n in nights['workflow_runs'] if n['created_at'] < run['created_at']
               and n['status'] == 'completed'][:NIGHTS]
    green = run['conclusion'] == 'success'
    text = f"The nightly {watched(run)[2]} of {day(run)} passed." if green else report(github, run, earlier)[0]
    print(text)
    if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(summary, 'a') as out:
            out.write(text + '\n')
    if args.publish:
        publish(github, run, text, green)
    return 0


if __name__ == '__main__':
    sys.exit(main())
