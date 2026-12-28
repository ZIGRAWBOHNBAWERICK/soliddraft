#!/usr/bin/env python3
"""Keeps each crate's integration tests in one program, tests/suite.rs.

Every file in a crate's tests folder is a module of that program. A file it does not name would
never run, so lint runs this check. The lines above the first module are written by hand.

    python3 ci/test-suites.py          # is every file named?
    python3 ci/test-suites.py --write  # name them
"""
import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
HEAD = '''//! Every integration test of this crate in one program: each file is a module.
//! `python3 ci/test-suites.py --write` writes the list.

// Several files share a helper by its path.
#![allow(clippy::duplicate_mod)]

'''
MODULE = '#[path = "'


def suites(root):
    """Each crate with integration tests: its folder and the files' names."""
    for tests in sorted(root.glob('crates/*/tests')):
        files = sorted(path.stem for path in tests.glob('*.rs') if path.stem != 'suite')
        if len(files) > 1 or files and (tests / 'suite.rs').exists():
            yield tests.parent, files


def written(old, files):
    head = old.split(MODULE, 1)[0] if old else HEAD
    return head + '\n'.join(f'{MODULE}{name}.rs"]\nmod {name};' for name in files) + '\n'


def declared(manifest):
    """The manifest with one test program declared in place of one for each file."""
    if '\nautotests = false\n' not in manifest:
        manifest = re.sub(r'(?m)^\[package\]\n(?:.+\n)+', lambda m: m[0] + 'autotests = false\n', manifest, count=1)
    if '\n[[test]]\nname = "suite"\n' not in manifest:
        entry = '[[test]]\nname = "suite"\n'
        manifest = (manifest.replace('\n[lints]\n', f'\n{entry}\n[lints]\n', 1) if '\n[lints]\n' in manifest
                    else f'{manifest.rstrip()}\n\n{entry}')
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--write', action='store_true')
    args = parser.parse_args()
    stale = []
    for crate, files in suites(ROOT):
        suite, manifest = crate / 'tests/suite.rs', crate / 'Cargo.toml'
        for path, change in ((suite, lambda old: written(old, files)), (manifest, declared)):
            old = path.read_text() if path.exists() else ''
            new = change(old)
            if new == old:
                continue
            if args.write:
                path.write_text(new)
            named = set(re.findall(r'^mod (\w+);', old, re.MULTILINE))
            missing = sorted(set(files) - named) if path == suite and old else []
            stale.append(f'{path.relative_to(ROOT)}' + (f": does not name {', '.join(missing)}" if missing else ''))
    if stale and not args.write:
        print('A test file that no suite names never runs. Run python3 ci/test-suites.py --write:', file=sys.stderr)
        print('\n'.join(stale), file=sys.stderr)
        return 1
    print('\n'.join(f'wrote {name}' for name in stale) or 'every test file is in its suite')
    return 0


if __name__ == '__main__':
    sys.exit(main())
