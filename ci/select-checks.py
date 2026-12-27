#!/usr/bin/env python3
"""Select conservative crate consumers and platform checks from both sides of a diff."""
import argparse
from collections import Counter
import json
import pathlib
import re
import subprocess
import sys
import tempfile
import tomllib

from registries import RegistryError, check_consumers, scenario_inventory

ROOT = pathlib.Path(__file__).resolve().parent.parent
LINUX = {'lint', 'kernel', 'step-opencascade', 'test-linux', 'web', 'msrv', 'interactive-linux', 'application-loop'}
PLATFORM = {'test-macos', 'test-windows', 'interactive-macos'}
PACKAGES = {'package-linux', 'package-windows', 'package-macos', 'package-web'}
UNITS = LINUX | PLATFORM
# Paid hosted minutes: only release branches and a manual catch-up run these. Every rule below
# still names them; select() drops them unless windows_selected() allows them.
WINDOWS = {'test-windows', 'package-windows'}
CATALLAX_GIT = 'https://github.com/BohnBawerick/catallax'
CATALLAX_SOURCE = re.compile(r'git\+https://github\.com/BohnBawerick/catallax\?rev=([0-9a-f]{40})#\1')
OWNERS = {
    'kernel': {'soliddraft-kernel-catallax', 'soliddraft-recipe'},
    'step-opencascade': {'soliddraft-cli', 'soliddraft-exchange'},
    'web': {'soliddraft-web'},
    'msrv': {'soliddraft-kernel-api', 'soliddraft-recipe', 'soliddraft-drawing', 'soliddraft-sketch',
             'soliddraft-assistant', 'soliddraft-materials', 'soliddraft-assembly', 'soliddraft-form'},
    'interactive-linux': {'soliddraft-app'},
    'application-loop': {'soliddraft-cli'},
}
# The virtual map name is also the on-disk path in accepted pre-fragment revisions.
POLICY = 'ci/check-consumers.json'
# Reviewed viewport UI and math with no device, adapter, surface or OS API. The rest of viewport/ is platform.
SHARED_VIEWPORT = {f'crates/soliddraft-app/src/viewport/{name}.rs'
                   for name in ('camera', 'dimensions', 'environment', 'mod', 'pick')}
# Native window, GPU setup and dialogs that depend on the platform without a desktop cfg.
NATIVE_SETUP = {'crates/soliddraft-app/src/main.rs', 'crates/soliddraft-app/src/app/workspace.rs',
                'crates/soliddraft-app/src/platform.rs', 'crates/soliddraft-cli/src/screenshot.rs'}


class PolicyError(Exception):
    """The consumer map cannot judge a path, so no selection may be published."""


def git(root, *args):
    return subprocess.check_output(['git', '-C', str(root), *args], stderr=subprocess.DEVNULL)


def content(root, path, revision=None):
    if revision and set(revision) == {'0'}:
        # A push that creates a branch names no previous commit, so there is no accepted tree to read.
        return ''
    if path == POLICY:
        try:
            return json.dumps(check_consumers(root, revision))
        except RegistryError as error:
            if str(error) != 'ci/check-consumers: no JSON policy fragments':
                raise
    if revision:
        try:
            return git(root, 'show', f'{revision}:{path}').decode(errors='replace')
        except subprocess.CalledProcessError:
            return ''
    file = root / path
    return file.read_text(errors='replace') if file.is_file() else ''


def unique_keys(pairs):
    repeated = [key for key, count in Counter(key for key, _ in pairs).items() if count > 1]
    if repeated:
        raise PolicyError(f'{POLICY}: duplicate key {repeated[0]}')
    return dict(pairs)


def consumer_units(key, value):
    if value == 'all':
        return UNITS | PACKAGES
    if isinstance(value, list) and all(isinstance(u, str) and u in UNITS | PACKAGES for u in value):
        return set(value)
    raise PolicyError(f'{POLICY}: {key}: invalid units {value!r}')


def parse_consumers(text):
    try:
        policy = json.loads(text, object_pairs_hook=unique_keys)
    except ValueError as error:
        raise PolicyError(f'{POLICY}: missing or invalid JSON: {error}') from error
    if (not isinstance(policy, dict) or set(policy) != {'format', 'files', 'patterns'}
            or policy['format'] != 'soliddraft-check-consumers/1'
            or not isinstance(policy['files'], dict) or not isinstance(policy['patterns'], dict)):
        raise PolicyError(f'{POLICY}: invalid schema')
    files = {path: consumer_units(path, value) for path, value in policy['files'].items()}
    patterns = []
    for pattern, value in policy['patterns'].items():
        try:
            patterns.append((re.compile(pattern), consumer_units(pattern, value)))
        except re.error as error:
            raise PolicyError(f'{POLICY}: {pattern}: {error}') from error
    for path in files:
        mapped_units(path, (files, patterns))
    return files, patterns


def mapped_units(path, consumers):
    files, patterns = consumers
    matches = [units for pattern, units in patterns if pattern.fullmatch(path)]
    if path in files:
        matches.append(files[path])
    if len(matches) > 1:
        raise PolicyError(f'{POLICY}: {path}: more than one entry matches')
    return matches[0] if matches else None


def ci_consumers(path, removed, consumers, base_map):
    units = mapped_units(path, consumers)
    if units is None and removed and base_map:
        units = mapped_units(path, parse_consumers(base_map))
    if units is None:
        raise PolicyError(f'{path}: no entry in {POLICY}')
    return units


def check_inventory(root, revision, consumers):
    # The whole tree counts: a diff must not hide an unmapped file, and neither must a full selection.
    tracked = git(root, 'ls-tree', '-r', '-z', '--name-only', revision, '--', 'ci/').decode().split('\0')
    unmapped = [path for path in tracked if path and mapped_units(path, consumers) is None]
    if unmapped:
        raise PolicyError(f'no entry in {POLICY} for {", ".join(unmapped)}')


def desktop_cfg(text):
    # Include multiline and nested cfg expressions; wasm-only code does not add desktop legs.
    return bool(re.search(r'\bcfg(?:_attr)?!?\s*\([^;{}]*?\b(target_os|target_family|target_vendor|target_env|windows|unix)\b',
                          text, re.S))


def native_api(text):
    # Comments may overselect. The egui_wgpu callback hand-off alone is not device setup.
    return desktop_cfg(text) or bool(re.search(
        r'\b(?:wgpu|winit|rfd|raw_window_handle)\s*::|\bstd\s*::\s*os\s*::|\.wgsl\b'
        r'|\b(?:NativeOptions|WgpuConfiguration|SurfaceConfig)\b|\brun_native\s*\(', text))


def platform_path(path, sources):
    if pathlib.PurePosixPath(path).name in {'Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml'}:
        return True
    if path.startswith(('packaging/', '.github/')) or path in NATIVE_SETUP:
        return True
    if path in SHARED_VIEWPORT:
        return any(native_api(s) for s in sources)
    # Backend files, shaders and any viewport path not reviewed as shared.
    if path.startswith('crates/soliddraft-app/src/viewport/'):
        return True
    return path.endswith('.rs') and any(desktop_cfg(s) for s in sources)


def graph(root, base=None):
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--format-version', '1', '--locked', '--no-deps'], cwd=root))
    packages = {p['name']: set(d['name'] for d in p['dependencies']) for p in metadata['packages']}
    # Cargo metadata includes optional, target and dev dependencies. Keep removed base edges too.
    if base:
        for path in git(root, 'ls-tree', '-r', '--name-only', base).decode().splitlines():
            if path.startswith('crates/') and path.endswith('/Cargo.toml'):
                manifest = tomllib.loads(content(root, path, base))
                tables = [manifest, *manifest.get('target', {}).values()]
                deps = packages.setdefault(manifest['package']['name'], set())
                for table in tables:
                    for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                        for name, spec in table.get(kind, {}).items():
                            deps.add(spec.get('package', name) if isinstance(spec, dict) else name)
    return packages


def catallax_lock_move(sources):
    base, head = [tomllib.loads(text) for text in sources]
    if {k: v for k, v in base.items() if k != 'package'} != {
            k: v for k, v in head.items() if k != 'package'}:
        return False
    grouped = []
    for manifest in (base, head):
        names, revisions, other = set(), set(), []
        for package in manifest['package']:
            source = CATALLAX_SOURCE.fullmatch(package.get('source', ''))
            if source:
                if package['name'] in names:
                    return False
                names.add(package['name'])
                revisions.add(source[1])
            else:
                other.append(json.dumps(package, sort_keys=True))
        grouped.append((revisions, Counter(other)))
    (old, old_other), (new, new_other) = grouped
    # Package source decides ownership: Catallax tables may change freely, nothing else may.
    return bool(old and new) and old != new and old_other == new_other


def catallax_manifest_move(sources):
    manifests = [tomllib.loads(text) for text in sources]
    revisions = []
    for manifest in manifests:
        pins = {}
        tables = [('', manifest), ('workspace', manifest.get('workspace', {}))]
        tables.extend((f'target.{key}', table) for key, table in manifest.get('target', {}).items())
        for prefix, table in tables:
            for kind in ('dependencies', 'dev-dependencies', 'build-dependencies'):
                for name, dependency in table.get(kind, {}).items():
                    if isinstance(dependency, dict) and dependency.get('git') == CATALLAX_GIT:
                        pins[prefix, kind, name] = dependency.pop('rev', None)
        revisions.append(pins)
    return manifests[0] == manifests[1] and revisions[0] != revisions[1]


def workflow_jobs(text):
    lines = text.splitlines(keepends=True)
    markers = [i for i, line in enumerate(lines) if line.rstrip('\r\n') == 'jobs:']
    if len(markers) != 1:
        return None
    index = markers[0]
    jobs = {}
    current = None
    for line in lines[index + 1:]:
        if not line.strip() or line.lstrip().startswith('#'):
            if current is not None:
                jobs[current] += line
            continue
        if not line.startswith((' ', '\t')):
            return None
        match = re.fullmatch(r'  ([A-Za-z0-9_-]+):[ \t]*\r?\n?', line)
        if match:
            current = match[1]
            if current in jobs:
                return None
            jobs[current] = line
        elif current is None or re.match(r'^  \S', line):
            return None
        else:
            jobs[current] += line
    return ''.join(lines[:index]), jobs


def shared_yaml_node(body):
    scalar_column = None
    for line in body.splitlines():
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        indent = len(line) - len(line.lstrip())
        if scalar_column is not None and indent > scalar_column:
            continue
        scalar_column = None
        value = line.lstrip()
        column = indent
        while value.startswith('- '):
            value = value[2:].lstrip()
            column = len(line) - len(value)
        key = re.match(r'([^:]+):(?:[ \t]+|$)(.*)', value)
        if key:
            if key[1].strip(' \t\'"') == '<<':
                return True
            value = key[2].lstrip()
            if re.fullmatch(r'[|>][+\-1-9]*(?:\s+#.*)?\s*', value):
                scalar_column = column
                continue
        if value.startswith(('&', '*', '!')):
            return True
        if value.startswith(('[', '{')) and re.search(r'(?:[\[{,]\s*|:\s+)[&*]', value):
            return True
    return False


def one_linux_job(sources):
    parsed = [workflow_jobs(text) for text in sources]
    if any(part is None for part in parsed):
        return None
    (old_preamble, old), (new_preamble, new) = parsed
    if old_preamble != new_preamble or list(old) != list(new):
        return None
    changed = [name for name in old if old[name] != new[name]]
    if len(changed) != 1 or changed[0] not in LINUX:
        return None
    name = changed[0]
    runners = []
    for body in (old[name], new[name]):
        lines = body.splitlines()
        runner_lines = [i for i, line in enumerate(lines) if line.startswith('    runs-on:')]
        if len(runner_lines) != 1:
            return None
        index = runner_lines[0]
        runner = lines[index]
        # Only single-line labels and expressions have an unambiguous runner value here.
        if not re.fullmatch(r'    runs-on: (?:[A-Za-z0-9_-]+|\$\{\{.*\}\})[ \t]*(?:#.*)?', runner):
            return None
        following = next((line for line in lines[index + 1:]
                          if line.strip() and not line.lstrip().startswith('#')), '')
        if following and len(following) - len(following.lstrip()) > 4:
            return None
        runners.append(runner)
        if ('matrix' in body
                or re.search(r'^\s*strategy:', body, re.M) or shared_yaml_node(body)):
            return None
    return name if runners[0] == runners[1] else None


def narrow_units(path, sources):
    try:
        name = pathlib.PurePosixPath(path).name
        if ((name == 'Cargo.lock' and catallax_lock_move(sources))
                or (name == 'Cargo.toml' and catallax_manifest_move(sources))):
            return LINUX
        if path == '.github/workflows/hosted.yml':
            job = one_linux_job(sources)
            if job:
                return {job}
    except (ValueError, KeyError, TypeError, AttributeError):
        # Malformed or unfamiliar data keeps the broad rules.
        pass
    return None


def route(changes, event, ref, packages, read_sources):
    reasons = {'lint': ['always: formatting, lint and CI unit tests']}

    def add(units, reason):
        for unit in sorted(units):
            reasons.setdefault(unit, []).append(reason)

    base_map, head_map = read_sources(POLICY)
    mapped = parse_consumers(head_map)
    if changes is None or event in {'workflow_dispatch', 'schedule'} or ref.startswith('refs/heads/release/'):
        add(UNITS | PACKAGES, 'full qualification or unavailable diff')
        return reasons
    if event == 'push' and ref == 'refs/heads/main':
        add(LINUX, 'main Linux selection audit')
    for change in changes:
        for path in change[1:]:
            if path.startswith('ci/'):
                removed = change[0][0] in 'DR' and path == change[1]
                add(ci_consumers(path, removed, mapped, base_map), f'CI consumers: {path}')
            sources = read_sources(path)
            narrow = narrow_units(path, sources) if change[0] == 'M' else None
            if narrow:
                add(narrow, f'revision-only Catallax move or one Linux job: {path}')
                continue
            if platform_path(path, sources):
                add(PLATFORM | {'interactive-linux', 'test-linux'}, f'platform: {path}')
            if path.startswith('packaging/') or path in {'.github/workflows/release.yml', 'docs/RELEASING.md'}:
                add(PACKAGES, f'packaging: {path}')
            if path.startswith('.github/'):
                add(UNITS | PACKAGES, f'check policy: {path}')
            elif pathlib.PurePosixPath(path).name in {'Cargo.toml', 'Cargo.lock', 'rust-toolchain', 'rust-toolchain.toml', 'build.rs'}:
                add(UNITS, f'compiler/dependencies/build: {path}')
            elif path.startswith('crates/') and len(path.split('/')) > 2 and path.split('/')[1] in packages:
                affected = {path.split('/')[1]}
                while True:
                    consumers = {p for p, deps in packages.items() if deps & affected}
                    if consumers <= affected:
                        break
                    affected |= consumers
                add({'test-linux'}, f'workspace: {path}')
                for unit, owners in OWNERS.items():
                    if owners & affected:
                        add({unit}, f'crate consumers of {path}: {", ".join(sorted(owners & affected))}')
            elif path.startswith('recipes/'):
                add(LINUX, f'compiled recipe fixture: {path}')
            elif (path.startswith('ci/') or (path.startswith('docs/') and path.endswith('.md'))
                  or path in {'README.md', 'LICENSE', 'NOTICE'}):
                pass
            else:
                add(UNITS | PACKAGES, f'unknown path: {path}')
    return reasons



def ci_only_selection(changes, event, ref, read_sources):
    if not changes or event in {'workflow_dispatch', 'schedule'} or ref.startswith('refs/heads/release/'):
        return None
    paths = {path for change in changes for path in change[1:]}
    if not all(path.startswith(('ci/', '.github/workflows/')) or path == 'docs/ci.md' for path in paths):
        return None
    # Inventory validation still runs before selection in main().
    base_map, head_map = read_sources(POLICY)
    mapped = parse_consumers(head_map)
    reasons = {'lint': ['CI-only change: formatting, lint and CI tooling tests']}
    for change in changes:
        for path in change[1:]:
            if path.startswith('ci/fixtures/'):
                removed = change[0][0] in 'DR' and path == change[1]
                for unit in sorted(ci_consumers(path, removed, mapped, base_map) - {'lint'}):
                    reasons.setdefault(unit, []).append(f'CI consumers: {path}')
            elif path.startswith('ci/browser-checks/') or path == 'ci/run-browser-checks.py':
                reasons.setdefault('web', []).append(f'web check definition: {path}')
    registries = [json.loads(text)['jobs'] for text in read_sources('ci/check-registry.json') if text]
    for path in sorted(paths):
        if re.fullmatch(r'ci/scenarios/[^/]+\.json', path):
            reasons.setdefault('application-loop', []).append(f'changed scenario: {path}')
        if not path.startswith('.github/workflows/'):
            continue
        sources = read_sources(path)
        if any(shared_yaml_node(text) for text in sources):
            return None
        parsed = [workflow_jobs(text) if text else ('', {}) for text in sources]
        if any(part is None for part in parsed):
            # Unreadable workflow structure cannot prove which definitions changed.
            return None
        (old_settings, old), (new_settings, new) = parsed
        changed = {name for name in old.keys() | new.keys() if old.get(name) != new.get(name)}
        settings = lambda text: re.findall(r'^(?:env|defaults):[^\n]*\n(?:[ \t]+.*\n|\n)*', text, re.M)
        if settings(old_settings) != settings(new_settings):
            changed |= old.keys() | new.keys()
        if path == '.github/workflows/hosted.yml':
            units = set()
            for registry in registries:
                for unit, jobs in registry.items():
                    if changed.intersection([jobs] if isinstance(jobs, str) else jobs):
                        units.add(unit)
            units -= {'select'}
        elif path == '.github/workflows/packages.yml':
            units = set()
            if changed & {'plan', 'assemble'}:
                units |= PACKAGES
            if 'desktop' in changed:
                units |= PACKAGES - {'package-web'}
            if 'web' in changed:
                units.add('package-web')
        else:
            units = set()
        for unit in units:
            reasons.setdefault(unit, []).append(f'own job definition changed: {path}')
    return reasons


def windows_selected(event, ref, requested):
    """Release branches always build and test Windows; elsewhere only a manual catch-up asks for it."""
    return ref.startswith('refs/heads/release/') or (requested and event == 'workflow_dispatch')


def select(changes, event, ref, packages, read_sources, windows=False):
    # The accepted selector runs through this too, with no windows argument, so it never removes Windows;
    # the union with the candidate keeps what windows_selected() allowed.
    reasons = ci_only_selection(changes, event, ref, read_sources)
    if reasons is None:
        reasons = route(changes, event, ref, packages, read_sources)
    if changes and any(re.fullmatch(r'ci/scenarios/[^/]+\.json', path)
                       for change in changes for path in change[1:]):
        # App regression binaries also include and replay scenario JSON as fixtures.
        reasons.setdefault('test-linux', []).append('scenario fixtures consumed by Rust regressions')
    return reasons if windows else {unit: why for unit, why in reasons.items() if unit not in WINDOWS}


def changes_between(root, base, head):
    if not base or set(base) == {'0'}:
        return None
    try:
        fields = git(root, 'diff', '--name-status', '-z', '-M', base, head).decode().split('\0')
        changes = []
        index = 0
        while fields[index]:
            status = fields[index]
            count = 2 if status.startswith(('R', 'C')) else 1
            changes.append([status, *fields[index + 1:index + 1 + count]])
            index += count + 1
        return changes
    except subprocess.CalledProcessError:
        return None


def with_base_rules(result, base_script, changes, event, ref, packages, sources):
    # Execute the accepted selector as well. A change cannot narrow its own obligations.
    if base_script:
        namespace = {'__name__': 'base_selector', '__file__': str(ROOT / 'ci/select-checks.py')}
        exec(compile(base_script, '<base selector>', 'exec'), namespace)
        # The accepted selector reads its own map, so a candidate map edit cannot erase a consumer.
        accepted = sources(POLICY)[0]
        bound = lambda path: [accepted, accepted] if path == POLICY else sources(path)
        try:
            selected = namespace['select'](changes, event, ref, packages, bound)
        except namespace.get('PolicyError', ()) as error:
            # A path new to the accepted map arrives with a map edit, which selects everything anyway.
            selected = {unit: [f'accepted map cannot judge this change: {error}']
                        for unit in (UNITS | PACKAGES) - WINDOWS}
        for unit, reasons in selected.items():
            result.setdefault(unit, []).extend(f'base: {reason}' for reason in reasons)
    return result


# None means full coverage. Empty lists are never valid archive or scenario plans.
FULL_WORK = {'packages': None, 'test_targets': None, 'scenarios': None}
KERNEL_PARTS = 'ci/kernel-parts.json'
INVENTORY = 'ci/scenario-inventory.json'
# Every narrowed pin move still runs this scenario as a smoke test.
SMOKE_SCENARIO = 'ci/scenarios/bracket.json'
# Tests point this at a local repository; the selector always reads the official one.
CATALLAX_FETCH = CATALLAX_GIT
CATALLAX_MANIFEST = re.compile(r'Cargo\.toml|Cargo\.lock|crates/[^/]+/Cargo\.toml')


def parse_kernel_parts(text):
    """Patterns that sort a changed Catallax path into ignored, shared core or named parts."""
    data = json.loads(text)
    if (not isinstance(data, dict) or data.get('format') != 'soliddraft-kernel-parts/1'
            or not isinstance(data.get('parts'), dict) or not data['parts']):
        raise ValueError(f'{KERNEL_PARTS}: invalid schema')
    compiled = lambda patterns: [re.compile(p) for p in patterns]
    parts = {name: compiled(part['paths']) for name, part in data['parts'].items()}
    return compiled(data['ignored']), compiled(data['core']), parts


def kernel_part_of(path, kernel_map):
    """None for shared core, else the set of parts the path changes (empty when ignored)."""
    ignored, core, parts = kernel_map
    if any(p.fullmatch(path) for p in ignored):
        return set()
    if any(p.fullmatch(path) for p in core):
        return None
    named = {name for name, patterns in parts.items() if any(p.fullmatch(path) for p in patterns)}
    # A path no entry knows counts as shared core.
    return named or None


def catallax_pin(lock_text):
    revisions = {source[1] for package in tomllib.loads(lock_text).get('package', [])
                 if (source := CATALLAX_SOURCE.fullmatch(package.get('source', '')))}
    return revisions.pop() if len(revisions) == 1 else None


def without_versions(path, text):
    """Catallax's own release numbers; any other manifest or lockfile difference is shared core."""
    data = tomllib.loads(text)
    if path == 'Cargo.lock':
        for package in data.get('package', []):
            if 'source' not in package:
                package.pop('version', None)
    else:
        data.get('package', {}).pop('version', None)
        data.get('workspace', {}).get('package', {}).pop('version', None)
    return data


def catallax_changes(old, new):
    """Changed Catallax paths between two pins, reading manifests whose only change is a version."""
    with tempfile.TemporaryDirectory() as directory:
        run = lambda *args: subprocess.run(['git', '-C', directory, *args], check=True,
                                           capture_output=True, timeout=300).stdout
        run('init', '-q')
        run('remote', 'add', 'origin', CATALLAX_FETCH)
        run('fetch', '-q', '--filter=blob:none', '--depth=1', 'origin', old, new)
        paths = [p for p in run('diff', '--no-renames', '--name-only', '-z', old, new).decode().split('\0') if p]
        changed = []
        for path in paths:
            if CATALLAX_MANIFEST.fullmatch(path):
                try:
                    texts = [run('show', f'{revision}:{path}').decode() for revision in (old, new)]
                    if without_versions(path, texts[0]) == without_versions(path, texts[1]):
                        continue
                except (subprocess.CalledProcessError, ValueError):
                    pass
            changed.append(path)
        return changed


def scenario_parts(root, revision):
    """Scenario file -> listed kernel parts, or None for a scenario with no list."""
    legacy = content(root, INVENTORY, revision)
    inventory = json.loads(legacy) if legacy else scenario_inventory(root, revision)
    return {entry['file']: set(entry['kernel_parts']) if 'kernel_parts' in entry else None
            for entry in inventory['scenarios']}


def pin_move_scenarios(root, base, head):
    """Scenarios a Catallax pin move needs: those using a changed part, plus the smoke test.

    None means every scenario: shared core changed, a scenario has no list, or the kernel
    diff could not be read. Both trees' part maps and lists apply, so neither can narrow alone.
    """
    old = new = None
    try:
        old, new = (catallax_pin(content(root, 'Cargo.lock', revision)) for revision in (base, head))
        if not old or not new or old == new:
            return None
        maps = [parse_kernel_parts(content(root, KERNEL_PARTS, revision)) for revision in (base, head)]
        listed = [scenario_parts(root, revision) for revision in (base, head)]
        changed_paths = catallax_changes(old, new)
    except (ValueError, KeyError, TypeError, AttributeError, re.error, OSError,
            subprocess.SubprocessError) as error:
        print(f'kernel parts: reading Catallax {old}..{new} failed, all scenarios run: {error}', file=sys.stderr)
        return None
    changed = set()
    for path in changed_paths:
        for kernel_map in maps:
            parts = kernel_part_of(path, kernel_map)
            if parts is None:
                print(f'kernel parts: shared core changed ({path}), all scenarios run', file=sys.stderr)
                return None
            changed |= parts
    files = sorted(p for p in git(root, 'ls-tree', '-r', '--name-only', head, '--', 'ci/scenarios/').decode().splitlines()
                   if re.fullmatch(r'ci/scenarios/[^/]+\.json', p))
    selected = {SMOKE_SCENARIO}
    for path in files:
        lists = [side.get(path) for side in listed]
        if any(parts is None for parts in lists):
            print(f'kernel parts: {path} lists no kernel parts, all scenarios run', file=sys.stderr)
            return None
        if changed & set().union(*lists):
            selected.add(path)
    print(f'kernel parts changed by Catallax {old[:12]}..{new[:12]}: {", ".join(sorted(changed)) or "none"}; '
          f'{len(selected)} of {len(files)} scenarios run', file=sys.stderr)
    return sorted(selected)


def work_plan(root, base, head, changes, event, packages):
    """Only understood PR source/test/scenario edits may reduce work inside selected jobs."""
    full = dict(FULL_WORK)
    if event != 'pull_request' or not changes:
        return full
    paths = {path for change in changes for path in change[1:]}
    rust = {}
    scenarios = set()
    pin = set()
    for path in paths:
        if ((path.startswith('docs/') and path.endswith('.md') and path != 'docs/RELEASING.md')
                or path in {'README.md', 'LICENSE', 'NOTICE'}):
            continue
        status = next(change[0] for change in changes if path in change[1:])
        name = pathlib.PurePosixPath(path).name
        if status == 'M' and name in {'Cargo.lock', 'Cargo.toml'}:
            sources = [content(root, path, base), content(root, path, head)]
            try:
                moved = catallax_lock_move(sources) if name == 'Cargo.lock' else catallax_manifest_move(sources)
            except (ValueError, KeyError, TypeError, AttributeError):
                moved = False
            if moved:
                pin.add(path)
                continue
            return full
        match = re.fullmatch(r'crates/(soliddraft-[a-z0-9-]+)/(src|tests)/(.+\.rs)', path)
        if match and match[1] in packages:
            rust[path] = match
        elif re.fullmatch(r'ci/scenarios/[a-z0-9-]+\.json', path) and content(root, path, head):
            scenarios.add(path)
        else:
            # Policy, manifests, dependencies, helpers, fixtures, removed scenarios and unknown data.
            return full
    if pin:
        # A revision-only Catallax move narrows scenarios alone; anything else beside it keeps full work.
        if rust or scenarios or 'Cargo.lock' not in pin:
            return full
        full['scenarios'] = pin_move_scenarios(root, base, head)
        return full
    if scenarios:
        if rust:
            # Scenario fixtures also feed Rust regressions outside the changed crate's consumers.
            # Adding a Rust edit must not narrow the archive required by a scenario-only diff.
            return full
        full['scenarios'] = sorted(scenarios)
    if not rust:
        return full
    affected = {match[1] for match in rust.values()}
    while True:
        consumers = {package for package, deps in packages.items() if deps & affected}
        if consumers <= affected:
            break
        affected |= consumers
    full['packages'] = sorted(affected)
    # A single crate's independent, existing integration targets can build only those binaries.
    # Add/delete/rename, nested helpers and imports from any other Rust file keep package coverage.
    owners = {match[1] for match in rust.values()}
    if (len(owners) != 1 or any(change[0] != 'M' for change in changes)
            or any(match[2] != 'tests' or '/' in match[3] for match in rust.values())):
        return full
    owner = next(iter(owners))
    manifest = tomllib.loads(content(root, f'crates/{owner}/Cargo.toml', head))
    if manifest.get('package', {}).get('autotests') is False or manifest.get('test'):
        return full
    targets = {pathlib.PurePosixPath(path).stem for path in rust}
    # Scan both trees: a former import must also prevent an unsafe binary-only selection.
    for revision in (base, head):
        tracked = git(root, 'ls-tree', '-r', '--name-only', revision).decode().splitlines()
        for path in tracked:
            if path.endswith('.rs') and path not in rust:
                source = content(root, path, revision)
                if any(re.search(r'\b' + re.escape(name) + r'\b', source) for name in targets):
                    return full
    full['packages'] = [owner]
    full['test_targets'] = sorted(targets)
    return full


def union_work(candidate, accepted):
    """Full coverage wins; target filters are safe only for the same one-package selection."""
    result = {}
    for key in ('packages', 'scenarios'):
        left, right = candidate[key], accepted[key]
        result[key] = None if left is None or right is None else sorted(set(left) | set(right))
    left, right = candidate['test_targets'], accepted['test_targets']
    result['test_targets'] = (sorted(set(left) | set(right)) if left is not None and right is not None
                              and candidate['packages'] == accepted['packages'] else None)
    return result


def accepted_work(root, base, head, changes, event, packages, base_script):
    candidate = work_plan(root, base, head, changes, event, packages)
    namespace = {'__name__': 'base_work_selector', '__file__': str(root / 'ci/select-checks.py')}
    if base_script:
        exec(compile(base_script, '<base work selector>', 'exec'), namespace)
    if 'work_plan' not in namespace:
        # A policy that predates sub-job selection required the complete selected job.
        return dict(FULL_WORK)
    return union_work(candidate, namespace['work_plan'](root, base, head, changes, event, packages))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--root', type=pathlib.Path, default=ROOT)
    parser.add_argument('--base', required=True)
    parser.add_argument('--head', default='HEAD')
    parser.add_argument('--event', required=True)
    parser.add_argument('--ref', default='')
    parser.add_argument('--windows', choices=('true', 'false', ''), default='',
                        help="the windows_catch_up input; a manual run may ask for the Windows jobs, which release branches always run")
    parser.add_argument('--output', type=pathlib.Path, required=True)
    args = parser.parse_args()
    # The running checkout supplies the candidate fragments; --head names the tree they judge.
    try:
        policy = json.dumps(check_consumers(args.root))
        base_script = content(args.root, 'ci/select-checks.py', args.base)
        base_policy = content(args.root, POLICY, args.base)
        if base_script and not base_policy:
            try:
                base_policy = json.dumps(check_consumers(args.root, args.base))
            except RegistryError as error:
                # If it used a map, the accepted selector will reject the empty input.
                print(f'select-checks: cannot assemble accepted check consumers: {error}', file=sys.stderr)
        sources = lambda path: ([base_policy, policy] if path == POLICY else
                                [content(args.root, path, args.base), content(args.root, path, args.head)])
        check_inventory(args.root, args.head, parse_consumers(policy))
        changes = changes_between(args.root, args.base, args.head)
        packages = graph(args.root, args.base if changes is not None else None)
        windows = windows_selected(args.event, args.ref, args.windows == 'true')
        result = select(changes, args.event, args.ref, packages, sources, windows)
        result = with_base_rules(result, base_script, changes, args.event, args.ref, packages, sources)
    except (PolicyError, RegistryError) as error:
        sys.exit(f'select-checks: {error}')
    work = accepted_work(args.root, args.base, args.head, changes, args.event, packages, base_script)
    args.output.write_text(json.dumps({'selected': sorted(result), 'reasons': result, 'work': work}, indent=2) + '\n')


if __name__ == '__main__':
    main()
