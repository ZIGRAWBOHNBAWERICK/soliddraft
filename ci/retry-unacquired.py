#!/usr/bin/env python3
"""Ask GitHub again for the jobs of a run that it never started.

A hosted job that no runner takes within 15 minutes is cancelled with the annotation
below; macOS jobs often are. GitHub can only ask again for all of a run's failed jobs, and
keeps every attempt. The nightly run gates nothing, so any job no runner took is reason
enough. A release tag reads a release branch's run, so that one is never run again past a
job that did run and fail."""
import json
import os
import subprocess
import sys

UNACQUIRED = 'was not acquired by Runner'
# Fails because something before it did not succeed.
GATE = 'Merge gate'


def gh(*args):
    return subprocess.check_output(['gh', 'api', *args], text=True).splitlines()


def ask_again(event, jobs, annotations):
    """The names of the jobs no runner took, when the run is to be asked for again."""
    lost, failed = [], []
    for job in jobs:
        if job['conclusion'] in ('success', 'skipped') or job['name'] == GATE:
            continue
        never_ran = any(UNACQUIRED in message for message in annotations(job['id']))
        (lost if never_ran else failed).append(job['name'])
    return lost if event == 'schedule' or not failed else []


def main():
    event, run, attempt = sys.argv[1:]
    repository = os.environ['GITHUB_REPOSITORY']
    jobs = [json.loads(line) for line in gh(f'repos/{repository}/actions/runs/{run}/attempts/{attempt}/jobs',
                                            '--paginate', '--jq', '.jobs[] | {id, name, conclusion}')]
    lost = ask_again(event, jobs, lambda job: gh(f'repos/{repository}/check-runs/{job}/annotations',
                                                 '--jq', '.[].message'))
    if not lost:
        print('Nothing to ask for again.')
        return
    print('No runner took: ' + ', '.join(lost))
    gh('--method', 'POST', f'repos/{repository}/actions/runs/{run}/rerun-failed-jobs')


if __name__ == '__main__':
    main()
