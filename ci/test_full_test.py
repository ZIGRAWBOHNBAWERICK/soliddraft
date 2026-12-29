"""What the full test runs for each way it is started, and when its gate opens."""
import pathlib
import re
import runpy
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
FULL = runpy.run_path(str(ROOT / 'ci/full-test.py'))
PARTS, WINDOWS = FULL['PARTS'], FULL['WINDOWS']


def jobs():
    """Each job of hosted.yml with its text."""
    text = (ROOT / '.github/workflows/hosted.yml').read_text().split('\njobs:\n', 1)[1]
    return dict(re.findall(r'(?ms)^  ([a-z0-9-]+):\n(.*?)(?=^  [a-z0-9-]+:\n|\Z)', text))


class Plan(unittest.TestCase):
    def plan(self, **environment):
        return FULL['plan'](environment)

    def test_a_night_runs_everything_but_windows(self):
        self.assertEqual(set(self.plan(EVENT='schedule', REF='refs/heads/main')[0]), set(PARTS) - WINDOWS)
        self.assertEqual(set(self.plan(EVENT='workflow_dispatch', WINDOWS='false')[0]), set(PARTS) - WINDOWS)

    def test_a_release_runs_windows_too(self):
        self.assertEqual(self.plan(EVENT='push', REF='refs/heads/release/1.0')[0], list(PARTS))
        self.assertEqual(self.plan(EVENT='workflow_dispatch', REF='refs/heads/a', WINDOWS='true')[0], list(PARTS))

    def test_one_part_can_be_asked_for(self):
        self.assertEqual(self.plan(REFRESH_CATALLAX_VIEWS='true'), (['kernel'], None))
        self.assertEqual(self.plan(MACOS_TESTS='soliddraft-app sweep_app plastic plastic'),
                         (['test-macos'], {'package': 'soliddraft-app', 'files': ['plastic', 'sweep_app']}))
        linux = self.plan(BENCHMARK_LINUX_ONLY='true')[0]
        self.assertIn('test-linux', linux)
        self.assertFalse([part for part in linux if 'macos' in part or 'windows' in part or 'package' in part])

    def test_two_things_at_once_are_refused(self):
        for asked in ({'REFRESH_CATALLAX_VIEWS': 'true', 'MACOS_TESTS': 'a'}, {'BENCHMARK_LINUX_ONLY': 'true', 'WINDOWS': 'true'}):
            with self.assertRaises(ValueError):
                self.plan(**asked)


class Gate(unittest.TestCase):
    def needs(self, **results):
        needs = {job: {'result': 'success'} for part in PARTS.values() for job in part}
        return {**needs, 'plan': {'result': 'success'}, **{job: {'result': result} for job, result in results.items()}}

    def test_it_opens_when_every_planned_job_passed(self):
        self.assertEqual(FULL['problems'](list(PARTS), self.needs()), [])
        self.assertEqual(FULL['problems'](['kernel'], self.needs(web='skipped', lint='skipped')), [])

    def test_it_stays_shut_for_each_way_a_job_can_fail(self):
        for result in ('failure', 'cancelled', 'skipped'):
            self.assertEqual(FULL['problems'](['web'], self.needs(web=result)), [f'web: {result}'])
        self.assertEqual(FULL['problems'](['web'], self.needs(lint='failure')), ['lint: failure'])
        self.assertEqual(FULL['problems'](['web'], self.needs(plan='failure')), ['plan: failure'])
        self.assertIn('web is not one', FULL['problems'](['web'], {'plan': {'result': 'success'}})[0])

    def test_every_job_belongs_to_a_part_and_the_gate_waits_for_all(self):
        known = {job for part in PARTS.values() for job in part}
        there = jobs()
        self.assertEqual(set(there), known | {'plan', 'gate'})
        waits = set(re.search(r'needs: \[(.*?)\]', there['gate'])[1].split(', '))
        self.assertEqual(waits, known | {'plan'})
        for part, names in PARTS.items():
            if not part.startswith('package-'):
                self.assertTrue(any(f"needs.plan.outputs.parts), '{part}'" in there[name] for name in names), part)


if __name__ == '__main__':
    unittest.main()
