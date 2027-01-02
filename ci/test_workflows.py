"""Workflow concurrency cancels superseded runs while preserving release evidence."""

import json
import os
import pathlib
import re
import runpy
import subprocess
import tempfile
import textwrap
import unittest

WORKFLOWS = sorted(pathlib.Path(__file__).resolve().parent.parent.joinpath(".github", "workflows").glob("*.yml"))
MAIN = "refs/heads/main"


def top_level(text, key):
    """The value of a top-level `key:` or of its indented lines, without a YAML parser."""
    match = re.search(rf"^{key}:[ \t]*(.*)\n((?:[ \t]+.*\n|[ \t]*\n)*)", text, re.MULTILINE)
    return match and (match.group(1), match.group(2))


def evaluate(expr, **github):
    """Evaluates the expression subset used by the workflow settings under test."""
    inputs = github.pop("inputs", {})
    variables = github.pop("variables", {})
    needs = github.pop("needs", {})
    matrix = github.pop("matrix", {})
    python = re.sub(r"github((?:\.\w+)+)",
                    lambda m: "g" + "".join(f"[{key!r}]" for key in m[1][1:].split('.')),
                    expr).replace("&&", " and ").replace("||", " or ")
    python = re.sub(r"needs\.plan\.outputs\.(\w+)", r"n.get('\1', '')", python)
    python = re.sub(r"matrix\.(\w+)", r"m.get('\1', '')", python)
    python = re.sub(r"vars\.(\w+)", r"v.get('\1', '')", python)
    python = re.sub(r"inputs\.(\w+)", r"i.get('\1', False)", python)
    python = re.sub(r"!(?!=)", " not ", python)
    context = {"workflow": "Hosted CI", "event_name": "push", "head_ref": "", "run_id": "1", **github}
    return eval(python, {"__builtins__": {}}, {
        "g": context,
        "i": inputs,
        "v": variables,
        "n": needs,
        "m": matrix,
        "contains": lambda values, item: item in values,
        "fromJSON": json.loads,
        "startsWith": lambda value, prefix: value.lower().startswith(prefix.lower()),
    })


def render(template, **github):
    """A setting's value with each `${{ ... }}` replaced by its result; booleans as GitHub prints them."""
    def value(match):
        result = evaluate(match.group(1).strip(), **github)
        return str(result).lower() if isinstance(result, bool) else str(result)

    return re.sub(r"\$\{\{(.*?)\}\}", value, template)


def settings(path):
    """The workflow's group and cancel-in-progress templates, and its text."""
    text = path.read_text()
    block = top_level(text, "concurrency")
    assert block, f"{path.name} has no concurrency group"
    fields = dict(re.findall(r"^[ \t]+([\w-]+):[ \t]*(.*)$", block[1], re.MULTILINE))
    return fields["group"], fields["cancel-in-progress"], text


class Concurrency(unittest.TestCase):
    def test_there_are_workflows(self):
        self.assertTrue(WORKFLOWS)

    def test_a_push_to_a_pull_request_branch_cancels_its_older_runs(self):
        for path in WORKFLOWS:
            group, cancel, _ = settings(path)
            first = dict(ref="refs/pull/7/merge", head_ref="feature", run_id="100")
            second = dict(first, run_id="101")
            self.assertEqual(render(group, **first), render(group, **second), path.name)
            self.assertEqual(render(cancel, **second), "true", path.name)

    def test_other_branches_do_not_share_a_group(self):
        for path in WORKFLOWS:
            group = settings(path)[0]
            one = render(group, ref="refs/pull/7/merge", head_ref="feature-one")
            two = render(group, ref="refs/pull/8/merge", head_ref="feature-two")
            self.assertNotEqual(one, two, path.name)

    def test_boat_benchmark_does_not_cancel_the_normal_qualification(self):
        path = next(p for p in WORKFLOWS if p.name == 'hosted.yml')
        group, _, text = settings(path)
        values = dict(ref='refs/heads/feature', event_name='workflow_dispatch')
        self.assertNotEqual(render(group, **values),
                            render(group, **values, inputs={'benchmark_boat': True}))
        boat = re.search(r"^          USE_BOAT: (.*)$", text, re.M)[1]
        for event in ('workflow_dispatch', 'schedule', 'push'):
            for requested, enabled in ((True, 'false'), (False, 'false'), (True, 'true'), (False, 'true')):
                with self.subTest(event=event, requested=requested, enabled=enabled):
                    self.assertEqual(evaluate(boat.removeprefix('${{ ').removesuffix(' }}'), event_name=event,
                                              inputs={'benchmark_boat': requested}, variables={'USE_BOAT': enabled}),
                                     event == 'workflow_dispatch' and (requested or enabled == 'true'))

    def test_a_manual_run_on_a_branch_is_grouped_by_the_branch(self):
        for path in WORKFLOWS:
            group, cancel, _ = settings(path)
            run = dict(ref="refs/heads/feature", run_id="5")
            self.assertEqual(render(group, **run), render(group, **dict(run, run_id="6")), path.name)
            self.assertEqual(render(cancel, **run), "true", path.name)

    def test_a_run_by_hand_for_one_thing_has_a_group_of_its_own(self):
        group = settings(next(p for p in WORKFLOWS if p.name == 'hosted.yml'))[0]
        values = dict(ref='refs/heads/feature', event_name='workflow_dispatch')
        asked = [{}, {'benchmark_boat': True}, {'benchmark_linux_only': True}, {'macos_tests': 'soliddraft-app'},
                 {'benchmark_boat': True, 'benchmark_linux_only': True}]
        self.assertEqual(len({render(group, **values, inputs=inputs) for inputs in asked}), len(asked))

    def test_main_runs_supersede_only_in_hosted_ci(self):
        for path in WORKFLOWS:
            group, cancel, _ = settings(path)
            pushes = [render(group, ref=MAIN, run_id=str(n)) for n in (200, 201, 202)]
            hosted = path.name == "hosted.yml"
            self.assertEqual(len(set(pushes)), 1 if hosted else 3, path.name)
            self.assertEqual(render(cancel, ref=MAIN, run_id="200"), str(hosted).lower(), path.name)

    def test_a_pull_request_from_a_branch_called_main_cannot_reach_main_runs(self):
        for path in WORKFLOWS:
            group = settings(path)[0]
            fork = render(group, ref="refs/pull/9/merge", head_ref="main", run_id="300")
            self.assertNotEqual(fork, render(group, ref=MAIN, run_id="300"), path.name)
            self.assertNotEqual(fork, render(group, ref=MAIN, run_id="301"), path.name)

    def test_release_branch_runs_keep_independent_evidence(self):
        for path in WORKFLOWS:
            group, cancel, _ = settings(path)
            run = dict(ref="refs/heads/release/0.1.0", run_id="350")
            self.assertNotEqual(render(group, **run), render(group, **dict(run, run_id="351")), path.name)
            self.assertEqual(render(cancel, **run), "false", path.name)
            fork = dict(ref="refs/pull/10/merge", head_ref="release/0.1.0", run_id="350")
            self.assertNotEqual(render(group, **run), render(group, **fork), path.name)
            self.assertEqual(render(cancel, **fork), "true", path.name)

    def test_tag_releases_cannot_cancel_or_replace_one_another(self):
        path = pathlib.Path(__file__).resolve().parent.parent / ".github/workflows/release.yml"
        group, cancel, _ = settings(path)
        first = dict(ref="refs/tags/v0.1.0", run_id="400")
        second = dict(first, run_id="401")
        self.assertNotEqual(render(group, **first), render(group, **second))
        self.assertEqual(render(cancel, **first), "false")
        self.assertEqual(render(cancel, **second), "false")

    def test_the_setting_is_not_overridden_per_job(self):
        for path in WORKFLOWS:
            text = settings(path)[2]
            self.assertEqual(len(re.findall(r"^\s*concurrency:", text, re.MULTILINE)), 1, path.name)


class Readable(unittest.TestCase):
    def test_no_unquoted_value_holds_a_colon_and_a_space(self):
        # YAML reads one as a key, and GitHub then does not start the workflow at all.
        for path in WORKFLOWS:
            block = None
            for number, line in enumerate(path.read_text().splitlines(), 1):
                indent = len(line) - len(line.lstrip())
                if block is not None and (not line.strip() or indent > block):
                    continue
                block = None
                value = re.match(r'\s*(?:- )?[\w-]+: +(.*)$', line)
                if value and re.fullmatch(r'[|>][+-]?\d*', value[1]):
                    block = indent
                elif value and value[1][:1] not in ('"', "'", '{', '[', '#'):
                    self.assertNotRegex(value[1].split(' #')[0], r': |:$', f'{path.name}:{number}')


class NamedGates(unittest.TestCase):
    def test_a_run_for_one_thing_is_not_called_the_full_test(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        name = re.search(r'^    name: (.*)$', text.split('\n  gate:\n', 1)[1], re.M)[1]
        for inputs, expected in (({}, 'Full test gate'), ({'refresh_catallax_views': True}, 'Baseline refresh gate'),
                                 ({'benchmark_linux_only': True}, 'Linux benchmark gate'),
                                 ({'macos_tests': 'soliddraft-app'}, 'Named macOS tests gate')):
            self.assertEqual(render(name, event_name='workflow_dispatch', inputs=inputs), expected)

    def test_a_refresh_of_the_views_skips_the_adapter_tests(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        kernel = text.split('\n  kernel:\n', 1)[1].split('\n  step-opencascade:', 1)[0]
        condition = re.search(r'^        if: (github.event_name.*)$', kernel, re.M)[1]
        for requested in (False, True):
            values = dict(event_name='workflow_dispatch', inputs={'refresh_catallax_views': requested})
            self.assertEqual(evaluate(condition, **values), not requested)


class Packages(unittest.TestCase):
    def test_what_is_built_is_what_is_counted(self):
        root = pathlib.Path(__file__).resolve().parent.parent
        text = (root / '.github/workflows/packages.yml').read_text()
        desktop = re.search(r'python3 packaging/release.py desktop (.*?)\)"', text)[1]
        checksums = re.search(r'python3 packaging/release.py checksums (.*)', text)[1]
        for windows in (False, True):
            options = render(desktop, inputs={'windows': windows}).split()
            self.assertEqual(options, ['--windows'] if windows else [])
            self.assertEqual(options, render(checksums, inputs={'windows': windows}).split())


class NightlyQualification(unittest.TestCase):
    def test_pushes_and_manual_runs_cannot_cancel_the_nightly_run(self):
        path = next(p for p in WORKFLOWS if p.name == 'hosted.yml')
        group, _, _ = settings(path)
        nightly = render(group, ref=MAIN, event_name='schedule')
        for event, inputs in [('push', {}), ('workflow_dispatch', {}), ('workflow_dispatch', {'macos_tests': 'p t'})]:
            with self.subTest(event=event, inputs=inputs):
                self.assertNotEqual(render(group, ref=MAIN, event_name=event, inputs=inputs), nightly)


class WindowsInstallerAssociations(unittest.TestCase):
    def test_the_windows_package_job_installs_the_msi_and_checks_both_associations(self):
        root = WORKFLOWS[0].parent.parent.parent
        packages = (root / ".github" / "workflows" / "packages.yml").read_text()
        step = re.search(r"      - name: Install the MSI[^\n]*\n((?:        .*\n)+)", packages)
        self.assertTrue(step, "the Windows package job does not install the MSI")
        self.assertIn("if: runner.os == 'Windows'", step.group(1))
        self.assertIn("./packaging/smoke-windows-associations.ps1", step.group(1))
        self.assertLess(packages.index("cargo packager --config"), step.start())
        script = (root / "packaging" / "smoke-windows-associations.ps1").read_text()
        self.assertIn("$extensions = 'dwprt', 'dwdrw'", script)
        self.assertIn("'/x'", script)


class BoatRunners(unittest.TestCase):
    def test_the_merge_test_sends_only_the_owners_own_code_to_boat(self):
        text = next(p for p in WORKFLOWS if p.name == 'merge.yml').read_text()
        jobs = dict(re.findall(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", text, re.M | re.S))
        repository, owner = 'ZIGRAWBOHNBAWERICK/soliddraft', 'BohnBawerick'

        def pull_request(author=owner, head=repository):
            return dict(event_name='pull_request',
                        event={'pull_request': {'user': {'login': author}, 'head': {'repo': {'full_name': head}}}})

        cases = [
            ('a push to main', {}, 'boat-large'),
            ("the owner's pull request", pull_request(), 'boat-large'),
            ('a fork', pull_request(head='fork/soliddraft'), 'ubuntu-latest'),
            ("another author's branch", pull_request(author='outsider'), 'ubuntu-latest'),
            ('another actor', {'actor': 'outsider'}, 'ubuntu-latest'),
            ('another user starting it again', {'triggering_actor': 'outsider'}, 'ubuntu-latest'),
            ('another repository', {'repository': 'fork/soliddraft'}, 'ubuntu-latest'),
        ]
        for job in ('lint', 'tests', 'browser'):
            expression = re.search(r'^    runs-on: \$\{\{ (.*) \}\}$', jobs[job], re.M)[1]
            for name, change, expected in cases:
                values = dict(dict(repository=repository, actor=owner, triggering_actor=owner,
                                   event_name='push'), **change)
                with self.subTest(job=job, run=name):
                    self.assertEqual(evaluate(expression, **values, variables={'USE_BOAT': 'true'}), expected)
                    self.assertEqual(evaluate(expression, **values, variables={'USE_BOAT': 'false'}),
                                     'ubuntu-latest')
        self.assertIn('    runs-on: ubuntu-latest\n', jobs['gate'])

    def test_no_pull_request_reaches_a_machine_of_the_owner(self):
        # The jobs trust who started the run. A pull request brings code of others under that name.
        for path in WORKFLOWS:
            text = path.read_text()
            if 'self-hosted' in text or 'select-runner.py' in text or '_runner' in text:
                self.assertNotIn('pull_request', '\n'.join(top_level(text, 'on')), path.name)

    def test_outside_runs_cannot_override_runner_selection(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        jobs = dict(re.findall(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", text, re.M | re.S))
        for job in ('lint', 'kernel', 'build-linux', 'step-opencascade', 'msrv'):
            expression = re.search(r'^    runs-on: \$\{\{ (.*) \}\}$', jobs[job], re.M)[1]
            for actor, starter, repository in (('BohnBawerick', 'BohnBawerick', 'ZIGRAWBOHNBAWERICK/soliddraft'),
                                               ('outsider', 'BohnBawerick', 'ZIGRAWBOHNBAWERICK/soliddraft'),
                                               ('BohnBawerick', 'outsider', 'ZIGRAWBOHNBAWERICK/soliddraft'),
                                               ('BohnBawerick', 'BohnBawerick', 'fork/soliddraft')):
                values = dict(repository=repository, actor=actor, triggering_actor=starter, event_name='schedule',
                              needs={k: '["boat-large"]' for k in ('plain_runner', 'archive_runner', 'blade_runner')},
                              matrix={'shard': 2, 'lane': 1})
                trusted = actor == starter == 'BohnBawerick' and repository == 'ZIGRAWBOHNBAWERICK/soliddraft'
                self.assertEqual(evaluate(expression, **values), ['boat-large'] if trusted else ['ubuntu-latest'])
        for job in ('plan', 'gate', 'partition-linux', 'test-linux', 'application-loop'):
            self.assertIn('    runs-on: ubuntu-latest\n', jobs[job])
            self.assertNotIn('    container:', jobs[job])
            self.assertNotIn('Blade', jobs[job])
        self.assertIn('ci/select-runner.py', jobs['plan'])
        self.assertIn('needs.plan.outputs.plain_runner', jobs['msrv'])
        for job in ('lint', 'kernel'):
            self.assertNotIn('needs.plan.outputs.plain_runner', jobs[job])
        self.assertIn('lane: [proof, 1, 2, 3]', jobs['application-loop'])
        self.assertIn("if: matrix.lane == 'proof'", jobs['application-loop'])
        self.assertIn('application-loop-${{ matrix.lane }}', jobs['application-loop'])


class BladeRouting(unittest.TestCase):
    def test_distribution_and_container_follow_the_selected_pool(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        jobs = dict(re.findall(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:|\Z)", text, re.M | re.S))
        values = dict(repository='ZIGRAWBOHNBAWERICK/soliddraft', actor='BohnBawerick',
                      triggering_actor='BohnBawerick', event_name='push',
                      needs={'blade_runner': '["self-hosted","blade-sd"]',
                             'archive_runner': '["boat-large"]',
                             'plain_runner': '["boat-large"]'})
        cases = [(job, {}, ['self-hosted', 'blade-sd'] if job == 'lint' else ['boat-large'])
                  for job in ('lint', 'kernel', 'build-linux', 'step-opencascade', 'msrv')]
        for job, matrix, expected in cases:
            runner = re.search(r'^    runs-on: \$\{\{ (.*) \}\}$', jobs[job], re.M)[1]
            image = re.search(r'^      image: \$\{\{ (.*) \}\}$', jobs[job], re.M)[1]
            with self.subTest(job=job, matrix=matrix):
                self.assertEqual(evaluate(runner, **values, matrix=matrix), expected)
                selected_image = evaluate(image, **values, matrix=matrix)
                if 'blade-sd' in expected:
                    self.assertRegex(selected_image, r'^ubuntu@sha256:[0-9a-f]{64}$')
                else:
                    self.assertEqual(selected_image, '')
                self.assertEqual(evaluate(image, **dict(values, actor='outsider'), matrix=matrix), '')
                self.assertIn('shell: bash', jobs[job])
                self.assertIn('Prepare Blade Ubuntu container', jobs[job])
                self.assertIn('Clean Blade build output', jobs[job])
                if job != 'lint':
                    pools = [['self-hosted', 'blade-sd'], ['ubuntu-latest']]
                    if job == 'msrv':
                        pools.append(['self-hosted', 'bohn-03'])
                    key = 'plain_runner' if job == 'msrv' else 'archive_runner'
                    for pool in pools:
                        fallback = dict(values, needs={**values['needs'], key: json.dumps(pool)})
                        self.assertEqual(evaluate(runner, **fallback, matrix=matrix), pool)
                        self.assertEqual(bool(evaluate(image, **fallback, matrix=matrix)), 'blade-sd' in pool)



class BladeOwnership(unittest.TestCase):
    def test_mounted_checkout_and_local_clone_work_with_different_owners(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        scripts = [textwrap.dedent(block.split('        run: |\n', 1)[1].split('      - ', 1)[0])
                   for block in text.split('      - name: Prepare Blade Ubuntu container\n')[1:]]
        self.assertEqual(len(set(scripts)), 1)
        git_setup = '\n'.join(line for line in scripts[0].splitlines()
                              if line.startswith('git config --system '))
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            source, target, unrelated = (root / name for name in ('checkout', 'clone', 'other'))
            for repo in (source, unrelated):
                subprocess.run(['git', 'init', '-q', str(repo)], check=True)
                (repo / 'fixture').write_text('source')
                subprocess.run(['git', '-C', str(repo), 'add', 'fixture'], check=True)
                subprocess.run(['git', '-C', str(repo), '-c', 'user.name=Fixture', '-c',
                                'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture'], check=True)
            config = root / 'system.gitconfig'
            config.touch()
            env = dict(os.environ, GIT_CONFIG_SYSTEM=str(config), GIT_CONFIG_GLOBAL='/dev/null',
                       GIT_TEST_ASSUME_DIFFERENT_OWNER='1', GITHUB_WORKSPACE=str(source),
                       LINUX_ARCHIVE_WORKSPACE=str(source))
            probe = ['git', '-C', str(source), 'rev-parse', '--show-toplevel']
            before = subprocess.run(probe, env=env, capture_output=True, text=True)
            self.assertNotEqual(before.returncode, 0)
            self.assertIn('dubious ownership', before.stderr)
            subprocess.run(['bash', '-e', '-c', git_setup], env=env, check=True)
            checked = subprocess.run(probe, env=env, capture_output=True, text=True)
            self.assertEqual(checked.returncode, 0, checked.stderr)
            cloned = subprocess.run(['git', 'clone', '--quiet', '--no-local', str(source), str(target)],
                                    env=env, capture_output=True, text=True)
            self.assertEqual(cloned.returncode, 0, cloned.stderr)
            self.assertEqual((target / 'fixture').read_text(), 'source')
            refused = subprocess.run(['git', '-C', str(unrelated), 'rev-parse', '--show-toplevel'],
                                     env=env, capture_output=True, text=True)
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn('dubious ownership', refused.stderr)


class BladeCleanup(unittest.TestCase):
    def test_cleanup_removes_only_this_jobs_build_output(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        blocks = text.split('      - name: Clean Blade build output\n')[1:]
        self.assertTrue(blocks)
        for block in blocks:
            condition = block.splitlines()[0]
            self.assertIn("always() && startsWith(runner.name, 'blade-sd-')", condition)
            script = textwrap.dedent(block.split('        run: |\n', 1)[1].split('      - ', 1)[0].split('\n\n', 1)[0])
            with tempfile.TemporaryDirectory() as directory:
                root = pathlib.Path(directory)
                (root / 'target').mkdir()
                (root / 'target/large-build').write_text('build output')
                (root / 'keep').write_text('source')
                marker = root / 'container-marker'
                marker.touch()
                (root / 'portable/target').mkdir(parents=True)
                binary = root / 'bin'
                binary.mkdir()
                (binary / 'curl').write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$PRUNE_LOG"\n')
                (binary / 'curl').chmod(0o755)
                self.assertIn('test -f /.dockerenv', script)
                subprocess.run(['bash', '-e', '-c', script.replace('/.dockerenv', str(marker))],
                               check=True, env=dict(os.environ, GITHUB_WORKSPACE=str(root),
                                   LINUX_ARCHIVE_WORKSPACE=str(root / 'portable'), RUNNER_TEMP=str(root),
                                   GITHUB_RUN_ID='123', GITHUB_JOB='fixture', PRUNE_LOG=str(root / 'prune.log'),
                                   PATH=f'{binary}:{os.environ["PATH"]}'))
                prune = (root / 'prune.log').read_text()
                self.assertIn('soliddraft.ci.job=123-fixture', prune)
                self.assertIn('"dangling":["true"]', prune)
                self.assertTrue((root / 'portable').exists())
                self.assertFalse((root / 'target').exists())
                self.assertEqual((root / 'keep').read_text(), 'source')
                (root / 'prune.log').unlink()
                unavailable = 'command() { if [[ "$1" == -v && "$2" == curl ]]; then return 1; fi; builtin command "$@"; };\n'
                subprocess.run(['bash', '-e', '-c', unavailable + script.replace('/.dockerenv', str(marker))],
                               check=True, env=dict(os.environ, GITHUB_WORKSPACE=str(root),
                                   LINUX_ARCHIVE_WORKSPACE=str(root / 'portable'), RUNNER_TEMP=str(root),
                                   GITHUB_RUN_ID='123', GITHUB_JOB='fixture', PRUNE_LOG=str(root / 'prune.log'),
                                   PATH=f'{binary}:{os.environ["PATH"]}'))
                self.assertFalse((root / 'prune.log').exists())


def browser_launches(text):
    """Read browser commands from the hosted web job's shell steps."""
    web = text.split('\n  web:\n', 1)[1].split('\n  msrv:\n', 1)[0]
    launches = []
    for run in re.finditer(r'^        run: (.*)\n((?:^          .*\n|^\n)*)', web, re.MULTILINE):
        inline, block = run.groups()
        for line in [inline, *block.splitlines()]:
            launch = re.match(
                r'^\s*(?:chrome-devtools-axi run\s*<\s*|node\s+)ci/(browser-[\w-]+\.(?:mjs|js))(?=\s|$)',
                line,
            )
            if launch:
                launches.append(launch[1])
    return launches


class BrowserStartup(unittest.TestCase):
    def test_each_browser_script_runs_once(self):
        hosted = next(p for p in WORKFLOWS if p.name == 'hosted.yml')
        root = hosted.parents[2]
        expected = [path.name for path in (root / 'ci').glob('browser-*.*js')]
        text = hosted.read_text()
        cases = json.loads(subprocess.check_output(
            ['python3', str(root / 'ci/run-browser-checks.py'), '--list']))
        fragment_scripts = [pathlib.PurePosixPath(case['script']).name for case in cases]
        self.assertCountEqual(browser_launches(text) + fragment_scripts, expected)

    def test_a_commented_out_browser_launch_does_not_count(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        for launch, name in [
            ('chrome-devtools-axi run < ci/browser-journal.js', 'browser-journal.js'),
            ('node ci/browser-assemblies.mjs', 'browser-assemblies.mjs'),
        ]:
            with self.subTest(name=name):
                self.assertIn(name, browser_launches(text))
                self.assertNotIn(name, browser_launches(text.replace(launch, '# ' + launch)))

    def test_duplicate_launches_count_twice(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        launch = 'chrome-devtools-axi run < ci/browser-journal.js'
        text = text.replace(launch, f'{launch}\n\n          {launch}')
        self.assertEqual(browser_launches(text).count('browser-journal.js'), 2)

    def test_only_a_lost_bridge_retries_open_once(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        start = text.index('          open_browser() {')
        end = text.index('          python3 -m http.server', start)
        script = textwrap.dedent(text[start:end]) + '\nopen_browser http://127.0.0.1:8766/\n'
        for mode, expected, calls in [
            ('bridge_once', 0, ['open', 'stop', 'open']),
            ('bridge_always', 7, ['open', 'stop', 'open']),
            ('other', 7, ['open']),
            ('stop_failed', 0, ['open', 'stop', 'open']),
        ]:
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as directory:
                root = pathlib.Path(directory)
                tool = root / 'chrome-devtools-axi'
                tool.write_text('#!/usr/bin/env python3\n'
                                'import os, pathlib, sys\n'
                                'log = pathlib.Path(os.environ["CALLS"])\n'
                                'previous = log.read_text().splitlines() if log.exists() else []\n'
                                'command = sys.argv[1]\n'
                                'log.write_text("\\n".join(previous + [command]) + "\\n")\n'
                                'mode = os.environ["MODE"]\n'
                                'if command == "stop": sys.exit(7 if mode == "stop_failed" else 0)\n'
                                'if mode != "other" and mode != "bridge_always" and "open" in previous: sys.exit(0)\n'
                                'print("code: " + ("OTHER_ERROR" if mode == "other" else "BRIDGE_NOT_READY"))\n'
                                'sys.exit(7)\n')
                tool.chmod(0o755)
                env = dict(os.environ, PATH=f'{root}:{os.environ["PATH"]}', MODE=mode,
                           CALLS=str(root / 'calls'), RUNNER_TEMP=str(root))
                result = subprocess.run(['bash', '-e', '-c', script], env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, expected, result.stderr)
                self.assertEqual((root / 'calls').read_text().splitlines(), calls)


class ArchiveWorkspace(unittest.TestCase):
    def test_blade_archive_binaries_launch_the_cli_without_the_container_path(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        linux = text.split('\n  build-linux:', 1)[1].split('\n  partition-linux:', 1)[0]
        target = next(line.strip() for line in linux.splitlines()
                      if line.strip().startswith('echo "CARGO_TARGET_DIR='))
        preparation = linux.split('      - name: Prepare the portable archive workspace\n', 1)[1]
        script = textwrap.dedent(preparation.split('        run: |\n', 1)[1].split('      - uses:', 1)[0])
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            canonical, producer = root / 'hosted/project', root / 'container-workspace'
            (canonical / 'src').mkdir(parents=True)
            (canonical / 'tests').mkdir()
            producer.symlink_to(canonical, target_is_directory=True)
            (canonical / 'Cargo.toml').write_text('[package]\nname="portable"\nversion="0.0.0"\n'
                                                'edition="2021"\n[[bin]]\nname="soliddraft"\npath="src/main.rs"\n')
            (canonical / 'src/main.rs').write_text('fn main() { println!("fixture"); }\n')
            (canonical / 'tests/launch.rs').write_text(
                '#[test] fn launches() { assert!(std::process::Command::new('
                'env!("CARGO_BIN_EXE_soliddraft")).status().unwrap().success()); }\n')
            subprocess.run(['git', 'init', '-q', canonical], check=True)
            subprocess.run(['git', '-C', canonical, 'add', '.'], check=True)
            subprocess.run(['git', '-C', canonical, '-c', 'user.name=Fixture', '-c',
                            'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture'], check=True)
            output = root / 'environment'
            output.touch()
            env = dict(os.environ, GITHUB_WORKSPACE=str(producer),
                       LINUX_ARCHIVE_WORKSPACE=str(canonical), GITHUB_ENV=str(output))
            initial = subprocess.check_output(['bash', '-e', '-c', target], env=env, text=True)
            env.update(line.split('=', 1) for line in initial.splitlines())
            subprocess.run(['bash', '-e', '-c', script], env=env, check=True, capture_output=True)
            env.update(line.split('=', 1) for line in output.read_text().splitlines())
            built = subprocess.run(['cargo', 'test', '--offline', '--test', 'launch', '--no-run',
                                    '--message-format=json'], cwd=canonical, env=env,
                                   capture_output=True, text=True, check=True)
            artifacts = [json.loads(line) for line in built.stdout.splitlines()]
            executable = next(pathlib.Path(item['executable']).resolve()
                              for item in artifacts if item.get('profile', {}).get('test')
                              and item.get('executable'))
            self.assertTrue((canonical / 'target/debug/soliddraft').is_file())
            producer.unlink()
            consumed = subprocess.run([executable], cwd=canonical, capture_output=True, text=True)
            self.assertEqual(consumed.returncode, 0, consumed.stdout + consumed.stderr)

    def test_archive_preparation_keeps_the_commit_without_copying_credentials(self):
        text = next(p for p in WORKFLOWS if p.name == 'hosted.yml').read_text()
        block = text.split('      - name: Prepare the portable archive workspace\n', 1)[1].split('      - uses:', 1)[0]
        script = textwrap.dedent(block.split('        run: |\n', 1)[1])
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            source = root / 'producer'
            destination = root / 'hosted/project'
            subprocess.run(['git', 'init', '-q', source], check=True)
            (source / 'fixture').write_text('source')
            subprocess.run(['git', '-C', source, 'add', 'fixture'], check=True)
            subprocess.run(['git', '-C', source, '-c', 'user.name=Fixture', '-c',
                            'user.email=fixture@example.invalid', 'commit', '-qm', 'fixture'], check=True)
            subprocess.run(['git', '-C', source, 'config', 'http.extraheader', 'auth-marker'], check=True)
            (source / 'untracked').write_text('runtime data')
            binaries = root / 'bin'
            binaries.mkdir()
            sudo = binaries / 'sudo'
            sudo.write_text('#!/bin/sh\necho called >> "$SUDO_LOG"\nexec "$@"\n')
            sudo.chmod(0o755)
            env = dict(os.environ, GITHUB_WORKSPACE=str(source),
                       LINUX_ARCHIVE_WORKSPACE=str(destination), SUDO_LOG=str(root / 'sudo.log'),
                       GITHUB_ENV=str(root / 'environment'),
                       PATH=f'{binaries}:{os.environ["PATH"]}')
            subprocess.run(['bash', '-e', '-c', script], env=env, check=True, capture_output=True)
            self.assertEqual((destination / 'fixture').read_text(), 'source')
            self.assertNotIn('auth-marker', (destination / '.git/config').read_text())
            self.assertFalse((destination / 'untracked').exists())
            self.assertEqual(subprocess.check_output(['git', '-C', source, 'rev-parse', 'HEAD']),
                             subprocess.check_output(['git', '-C', destination, 'rev-parse', 'HEAD']))
            env['GITHUB_WORKSPACE'] = str(destination)
            subprocess.run(['bash', '-e', '-c', script], env=env, check=True, capture_output=True)
            self.assertEqual((root / 'sudo.log').read_text().splitlines(), ['called'])
        linux = text.split('\n  build-linux:', 1)[1].split('\n  test-linux:', 1)[0]
        self.assertEqual(linux.count('working-directory: ${{ env.LINUX_ARCHIVE_WORKSPACE }}'), 3)
        self.assertIn('Prepare the archive consumer workspace', text)


class RustCache(unittest.TestCase):
    def test_compatible_jobs_share_caches_and_only_main_saves(self):
        keys = set()
        count = 0
        for path in WORKFLOWS:
            for block in re.findall(r"      - uses: Swatinem/rust-cache@v2\n(.*?)(?=      - |\Z)",
                                    path.read_text(), re.DOTALL):
                count += 1
                saves = "false" if path.name in ("lane.yml", "faults.yml") else "${{ github.ref == 'refs/heads/main' }}"
                self.assertIn(f"save-if: {saves}\n", block, path.name)
                key = re.search(r"shared-key: ([\w-]+)", block)
                self.assertIsNotNone(key, path.name)
                keys.add(key[1])
                self.assertNotRegex(block, r"(?m)^          key:")
        self.assertEqual(count, 25)
        self.assertEqual(keys, {'native-dev', 'native-test-opt2', 'merge-tests', 'wasm-dev',
                                'native-release', 'wasm-release'})


class NamedTests(unittest.TestCase):
    def test_every_test_a_workflow_or_script_names_is_there(self):
        # Cargo runs nothing, and passes, when a filter matches no test.
        root = pathlib.Path(__file__).resolve().parent.parent
        files = [*WORKFLOWS, *(root / 'ci/gpu-acceptance').glob('*.py')]
        suites = {path.parent.parent.name: path.parent for path in root.glob('crates/*/tests/suite.rs')}
        seen = 0
        for path in files:
            text = re.sub(r'\\\n\s*', '', path.read_text())
            for crate, program in re.findall(r'cargo (?:test|nextest)[^\n]*?-p (soliddraft-[\w-]+)[^\n]*?--test (\S+)', text):
                with self.subTest(file=path.name, crate=crate, program=program):
                    self.assertTrue(program == 'suite' if crate in suites
                                    else (root / f'crates/{crate}/tests/{program}.rs').is_file())
            named = re.findall(r"(?:--test suite|^ +fixture|'--exact',) '?(\w+)::(\w*)", text, re.M)
            bare = re.findall(r"'--exact', '(\w+)'", text) if path.suffix == '.py' else []
            self.assertEqual(bare, [], f'{path.name}: name the module too')
            for module, test in named:
                seen += 1
                with self.subTest(file=path.name, test=f'{module}::{test}'):
                    found = [folder / f'{module}.rs' for folder in suites.values() if (folder / f'{module}.rs').is_file()]
                    self.assertTrue(any(not test or re.search(rf'\bfn {test}\(', file.read_text()) for file in found))
        self.assertGreater(seen, 30)


class LaneCheck(unittest.TestCase):
    def test_inputs_reach_cargo_as_arguments_and_the_summary_names_the_failures(self):
        text = next(p for p in WORKFLOWS if p.name == "lane.yml").read_text()
        step = text.split("        shell: python\n", 1)[1].split("        run: |\n", 1)[1]
        script = textwrap.dedent(step.split("\n  web:\n", 1)[0])
        cargo = textwrap.dedent("""\
            #!/usr/bin/env python3
            import json, os, sys
            with open("calls", "a") as calls:
                calls.write(json.dumps([sys.argv[1:], os.environ.get("CARGO_PROFILE_TEST_OPT_LEVEL")]) + "\\n")
            if sys.argv[1] == "test":
                print("     \\x1b[32mRunning\\x1b[0m tests/sweep.rs (target/debug/deps/sweep-0123456789abcdef)")
                print("failures:\\n\\n---- turns stdout ----\\nboom\\n\\nfailures:\\n    turns\\n\\ntest result: FAILED.")
                sys.exit(101)
            """)
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / "cargo").write_text(cargo)
            (root / "cargo").chmod(0o755)
            env = dict(os.environ, PATH=f"{root}{os.pathsep}{os.environ['PATH']}",
                       CARGO_PROFILE_TEST_OPT_LEVEL="2", GITHUB_STEP_SUMMARY=str(root / "summary"),
                       PACKAGES="soliddraft-model soliddraft-app",
                       TESTS="-p a --test sweep -- --nocapture\n\n'$(touch owned)' ; touch owned\n")
            run = lambda **over: subprocess.run(["python3", "-c", script], cwd=root, env=dict(env, **over),
                                                capture_output=True, text=True)
            result = run()
            self.assertEqual(result.returncode, 1, result.stderr)
            calls = [json.loads(line) for line in (root / "calls").read_text().splitlines()]
            self.assertEqual(calls, [
                [["clippy", "--locked", "-p", "soliddraft-model", "-p", "soliddraft-app",
                  "--all-targets", "--all-features", "--", "-D", "warnings"], None],
                [["test", "-p", "a", "--test", "sweep", "--no-fail-fast", "--", "--nocapture"], "2"],
                [["test", "$(touch owned)", ";", "touch", "owned", "--no-fail-fast"], "2"]])
            self.assertFalse((root / "owned").exists())
            summary = (root / "summary").read_text()
            self.assertIn("passed: cargo clippy", summary)
            self.assertIn("FAILED (exit 101): cargo test -p a", summary)
            self.assertIn("    sweep: turns\n", summary)
            self.assertNotIn("boom", summary)
            (root / "calls").unlink()
            self.assertNotEqual(run(PACKAGES="--config=x", TESTS="").returncode, 0)
            self.assertFalse((root / "calls").exists())


class ShippedBuilds(unittest.TestCase):
    def test_no_release_build_turns_on_the_test_folders(self):
        # A program built with `test-folders` never finds the settings of the person running it.
        root = WORKFLOWS[0].parents[2]
        builds = [root / ".github/workflows/packages.yml", root / "ci/local-release.sh",
                  root / "deploy/web/Dockerfile", root / "packaging/Packager.json"]
        for path in builds:
            with self.subTest(path=path.name):
                self.assertNotRegex(path.read_text(), r"--all-features|test-folders|--all-targets")


class PagesPayload(unittest.TestCase):
    def test_package_preview_leaves_the_tag_deployment_artifact_to_pages(self):
        text = next(p for p in WORKFLOWS if p.name == "packages.yml").read_text()
        preview = text.split("\n  pages-preview:\n", 1)[1].split("\n  assemble:\n", 1)[0]
        condition = re.search(r"^    if: (.*)$", preview, re.M)[1]
        for event, ref, expected in [
            ("push", "refs/tags/v0.2.0", False),
            ("push", "refs/heads/release/0.2.0", True),
            ("workflow_dispatch", "refs/tags/v0.2.0", True),
            ("workflow_dispatch", "refs/heads/release/0.2.0", True),
            ("pull_request", "refs/pull/7/merge", True),
        ]:
            with self.subTest(event=event, ref=ref):
                self.assertEqual(evaluate(condition, event_name=event, ref=ref), expected)
        self.assertEqual(text.count("actions/upload-pages-artifact@"), 1)
        self.assertIn("path: site/app/dist/pages", preview)


if __name__ == "__main__":
    unittest.main()
