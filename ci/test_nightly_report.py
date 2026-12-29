"""The nightly report names what failed and the merges since the last night without it."""
import pathlib
import runpy
import unittest

REPORT = runpy.run_path(str(pathlib.Path(__file__).with_name('nightly-report.py')))


class Nights(REPORT['GitHub']):
    """Nights 1 to 4: a test breaks on night 3, in another part of the same job."""

    def __init__(self):
        super().__init__('owner/name')
        broken = {'crate::file a_test': {'how': 'failed', 'job': 'Execute Linux partition 5/8', 'url': 'u'}}
        self.nights = {1: ({}, {'Execute Linux partition 5/8'}), 2: ({}, {'Execute Linux partition 2/8'}),
                       3: (broken, set()), 4: (broken, set())}

    def read(self, path):
        assert path.startswith('compare/c2...c3'), path
        return {'commits': [{'sha': 'abcdefabcdef', 'parents': [{}], 'commit': {'message': 'Batch 7\n\nmore'}}]}


def night(number):
    return {'id': number, 'head_sha': f'c{number}', 'html_url': 'r', 'conclusion': 'failure',
            'created_at': f'2026-12-0{number}T00:00:00Z'}


class NightlyReport(unittest.TestCase):
    def test_the_merges_named_are_those_before_the_first_red_night(self):
        text, _ = REPORT['report'](Nights(), night(4), [night(3), night(2), night(1)])
        self.assertIn('`crate::file a_test` failed', text)
        self.assertIn('red since 2026-12-03', text)
        self.assertIn('The night of 2026-12-02 did not have it', text)
        self.assertIn('- abcdefabc Batch 7', text)

    def test_each_run_that_is_read_has_its_own_issue(self):
        titles = {watched[1] for watched in REPORT['WATCHED'].values()}
        self.assertEqual(len(titles), len(REPORT['WATCHED']))
        for name, (workflow, _, what) in REPORT['WATCHED'].items():
            text = pathlib.Path(__file__).parent.parent.joinpath('.github/workflows', workflow).read_text()
            self.assertTrue(text.startswith(f'name: {name}\n'))
            report, _ = REPORT['report'](Nights(), {**night(4), 'name': name}, [night(3), night(2), night(1)])
            self.assertIn(f'The nightly {what} of 2026-12-04', report)

    def test_each_kind_of_log_names_its_failures(self):
        log = '\n'.join([
            '2026-12-28T04:00:00.0Z \x1b[31m        FAIL\x1b[0m [ 123.646s] ( 293/1887) app::ai_settings a_window_test',
            '     TIMEOUT [ 600.033s] (351/351) model::plastic a_slow_test',
            'test tests::a_unit_test ... FAILED',
            'FAIL: test_a_script (test_run.Run.test_a_script)',
            '{"bundle": "/tmp/loop/bracket", "pass": false}',
            '{"bundle": "/tmp/loop/collar", "pass": true}'])
        self.assertEqual(REPORT['failures'](log, 'A job', 'A step'), {
            'app::ai_settings a_window_test': 'failed', 'model::plastic a_slow_test': 'ran out of time',
            'tests::a_unit_test': 'failed', 'test_a_script': 'failed', 'scenario bracket': 'failed'})
        # A slower edit keeps its name from night to night, whatever its times are.
        self.assertEqual(REPORT['failures']('slower: Bracket value, 120 to 310 ms', 'Paired edit timing', 'Pair'),
                         {'Bracket value': 'went from 120 to 310 ms'})
        self.assertEqual(REPORT['failures']('nothing', 'A job', 'A step'), {'A job: A step': 'failed'})


if __name__ == '__main__':
    unittest.main()
