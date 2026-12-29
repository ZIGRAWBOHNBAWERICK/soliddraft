"""How the jobs of the workflows hang together."""
import importlib.util
import json
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent


def jobs(text):
    starts = list(re.finditer(r'^  ([\w-]+):\n', text[text.index('jobs:\n') + 6:], re.M))
    body = text[text.index('jobs:\n') + 6:]
    return {m[1]: body[m.end():starts[i + 1].start() if i + 1 < len(starts) else len(body)]
            for i, m in enumerate(starts)}


class Wiring(unittest.TestCase):
    def test_gate_always_needs_every_job(self):
        workflow = (ROOT / '.github/workflows/hosted.yml').read_text()
        parsed = jobs(workflow)
        self.assertRegex(parsed['gate'], r'(?m)^    if: (?:\$\{\{ )?always\(\)')
        needs = re.search(r'^    needs: \[(.*?)\]', parsed['gate'], re.M)[1]
        self.assertEqual({n.strip() for n in needs.split(',')}, set(parsed) - {'gate'})

    def test_workspace_shards_reuse_archives_and_keep_documentation_tests(self):
        parsed = jobs((ROOT / '.github/workflows/hosted.yml').read_text())
        for platform, count in (('linux', 4), ('macos', 2)):
            with self.subTest(platform=platform):
                build, shards = parsed[f'build-{platform}'], parsed[f'test-{platform}']
                execution = parsed['partition-linux'] if platform == 'linux' else shards
                self.assertIn(f'name: workspace-tests-{platform}\n', build)
                self.assertIn(f'name: workspace-tests-{platform}\n', execution)
                self.assertIn('ci/run test-build', build)
                self.assertIn('ci/run test-doc', build)
                self.assertIn(f'needs: [plan, build-{platform}]', execution)
                self.assertIn('fail-fast: false', shards)
                matrix = re.search(r'shard: \[(.*?)\]', shards)[1]
                self.assertEqual([int(n) for n in matrix.split(',')], list(range(1, count + 1)))
                self.assertIn('ci/run test-shard', execution)
                self.assertIn('SOLIDDRAFT_REQUIRE_GPU: "1"', execution)
                self.assertIn('LP_NUM_THREADS: "1"', execution)
                self.assertNotIn('ci/run test-build', execution)
                self.assertNotIn('cargo test', execution)
                self.assertNotIn('Swatinem/rust-cache', execution)
        self.assertIn('fail-fast: false', parsed['partition-linux'])
        self.assertIn('ci/merge-shards.py', parsed['test-linux'])
        self.assertIn('partition-linux', parsed['test-linux'])
        self.assertIn('inventory.json', parsed['partition-linux'])
        self.assertIn('partition-linux', parsed['gate'])

    def test_the_builds_read_the_plan(self):
        parsed = jobs((ROOT / '.github/workflows/hosted.yml').read_text())
        for name in ('build-linux', 'build-macos'):
            with self.subTest(job=name):
                self.assertIn('name: full-test-plan', parsed[name])
                self.assertIn('workspace-tests.tar.zst" "$RUNNER_TEMP/full-test-plan/plan.json"', parsed[name])
                self.assertIn('ci/run test-doc "$RUNNER_TEMP/full-test-plan/plan.json"', parsed[name])
        self.assertIn('ci/run-tests.py scenarios --out', parsed['application-loop'])
        self.assertIn('python3 -m unittest discover -s ci', (ROOT / 'ci/run').read_text())
        self.assertIn('ci/run lint', parsed['lint'])

    def test_a_package_run_builds_windows_only_when_asked(self):
        packages = (ROOT / '.github/workflows/packages.yml').read_text()
        self.assertRegex(packages, r'      windows:\n        description: .*\n        type: boolean\n'
                                   r'        default: false\n')
        parsed = jobs(packages)
        self.assertIn('include: ${{ fromJSON(needs.plan.outputs.desktop) }}', parsed['desktop'])
        self.assertNotIn('windows-2022', packages)
        self.assertRegex(parsed['assemble'], r'Require the portable Windows executable.*\n        if: inputs\.windows\n')
        flag = "${{ inputs.windows && '--windows' || '' }}"
        for command in (f'python3 packaging/release.py desktop {flag}', f'note_args=({flag})',
                        f'python3 packaging/release.py checksums {flag}'):
            self.assertIn(command, packages)
        # A tag or a release dry run always builds Windows.
        self.assertRegex(jobs((ROOT / '.github/workflows/release.yml').read_text())['assemble'],
                         r'\n    with:\n      windows: true\n')

    def test_no_silent_failure(self):
        self.assertNotIn('continue-on-error', (ROOT / '.github/workflows/hosted.yml').read_text())

    def test_release_requires_exact_successful_hosted_run(self):
        parsed = jobs((ROOT / '.github/workflows/release.yml').read_text())
        self.assertRegex(parsed['publish'], r'needs: \[plan, assemble\]')
        self.assertIn('needs: plan', parsed['assemble'])
        self.assertIn('uses: ./.github/workflows/packages.yml', parsed['assemble'])
        plan = parsed['plan']
        self.assertIn('branch=$(python3 packaging/release.py check-source "$GITHUB_REF_NAME")', plan)
        self.assertIn('actions/workflows/hosted.yml/runs?head_sha=$GITHUB_SHA&event=push&branch=$branch', plan)
        self.assertIn("any(.conclusion == \"success\")' | grep -x true", plan)
        self.assertIn('"$GITHUB_REF" == refs/tags/v*', plan)


class ReleaseNotes(unittest.TestCase):
    def test_known_gaps_render_release_notes(self):
        spec = importlib.util.spec_from_file_location('release', ROOT / 'packaging/release.py')
        release = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(release)
        gaps = json.loads((ROOT / 'ci/known-over-budget.json').read_text())
        lines = release.known_gap_notes()
        self.assertEqual(lines[0], '## Known limitations')
        self.assertIn(gaps['follow_up'], lines[2])
        legacy = "\n".join(lines).split("\n### ", 1)[0].splitlines()
        self.assertEqual(sum(line.startswith('- ') for line in legacy),
                         len({step['scenario'] for step in gaps['steps']}))


if __name__ == '__main__':
    unittest.main()
