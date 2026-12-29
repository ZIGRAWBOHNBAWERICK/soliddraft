#!/usr/bin/env python3
"""Plants the faults of ci/faults.json in a checkout, each asleep until SOLIDDRAFT_FAULT names it.

One build then serves every fault. Run it on a checkout that is thrown away, never on main:

    python3 ci/plant-faults.py            # check that every fault still has its place
    python3 ci/plant-faults.py --write    # plant them
    SOLIDDRAFT_FAULT=<name> cargo nextest run ...
"""
import argparse
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Asked once in each place: some lie in the busiest loops.
ASKED = ('({ static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); '
         '*ASKED.get_or_init(|| std::env::var("SOLIDDRAFT_FAULT").as_deref() == Ok("NAME")) })')


def plan(root, faults, awake=False):
    """The new text of every file, and what is wrong with the list."""
    texts, wrong, names = {}, [], set()
    for fault in faults:
        name = fault['name']
        if not re.fullmatch(r'[a-z0-9-]+', name) or name in names:
            wrong.append(f'{name}: the name is malformed or used twice')
        names.add(name)
        if not any('FAULT' in change['put'] for change in fault['changes']):
            wrong.append(f'{name}: the fault is always awake')
            continue
        for change in fault['changes']:
            path = root / change['file']
            text = texts.get(path) or path.read_text()
            count = text.count(change['find'])
            if count != 1:
                wrong.append(f"{name}: its place is found {count} times in {change['file']}")
                continue
            put = change['put'].replace('FAULT', 'true' if awake else ASKED.replace('NAME', name))
            texts[path] = text.replace(change['find'], put)
    return texts, wrong


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write', action='store_true')
    parser.add_argument('--awake', metavar='NAME', help='plant this one alone, always on: a browser page has no environment')
    parser.add_argument('--names', action='store_true', help='print the names of the faults and stop')
    args = parser.parse_args()
    faults = json.loads((ROOT / 'ci/faults.json').read_text())['faults']
    if args.names:
        print(json.dumps([fault['name'] for fault in faults]))
        return 0
    if args.awake:
        faults = [fault for fault in faults if fault['name'] == args.awake]
    texts, wrong = plan(ROOT, faults, awake=bool(args.awake))
    if wrong or not texts:
        print('\n'.join(wrong), file=sys.stderr)
        return 1
    if args.write or args.awake:
        for path, text in texts.items():
            path.write_text(text)
    print(f"{len(faults)} faults {'planted' if args.write or args.awake else 'have their place'}")
    return 0


if __name__ == '__main__':
    sys.exit(main())
