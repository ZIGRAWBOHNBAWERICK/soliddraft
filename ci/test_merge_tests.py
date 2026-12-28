import importlib.util
import pathlib
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('merge_tests', pathlib.Path(__file__).with_name('merge-tests.py'))
merge_tests = importlib.util.module_from_spec(spec)
spec.loader.exec_module(merge_tests)

ITEMS = [{'item': 'Holes', 'proof': 'A block', 'truth': 'A formula',
          'tests': ['soliddraft-app must_hold::holes', 'soliddraft-model document::undo']}]


class MergeTests(unittest.TestCase):
    def test_a_failed_test_breaks_its_item(self):
        self.assertEqual(merge_tests.verdict(ITEMS, {test: True for test in ITEMS[0]['tests']}), [])
        broken = '\n'.join(merge_tests.verdict(ITEMS, {'soliddraft-app must_hold::holes': False}))
        self.assertIn('Holes', broken)
        self.assertIn('must_hold::holes failed', broken)
        self.assertNotIn('document::undo', broken)

    def test_quick_and_new_tests_run_and_slow_ones_only_when_listed(self):
        times = {'soliddraft-app::suite\tmust_hold::holes': 9.0, 'soliddraft-app::suite\tother::slow': 9.0,
                 'soliddraft-app::suite\tother::fast': 0.1}
        quick = merge_tests.quick(ITEMS, times)
        self.assertIn('not (test(=must_hold::holes) | test(=other::slow))', quick)
        self.assertTrue(quick.startswith(f'({merge_tests.chosen(ITEMS)}) | '))
        self.assertNotIn('other::fast', quick)

    def test_the_report_names_a_test_as_the_list_does(self):
        report = '''<testsuites><testsuite name="soliddraft-app::suite">
            <testcase name="must_hold::holes" classname="soliddraft-app::suite"/>
            <testcase name="must_hold::edges" classname="soliddraft-app::suite"><failure/></testcase>
            </testsuite></testsuites>'''
        with tempfile.TemporaryDirectory() as folder:
            path = pathlib.Path(folder) / 'junit.xml'
            path.write_text(report)
            ran = merge_tests.outcomes(path)
        self.assertEqual(ran, {'soliddraft-app must_hold::holes': True, 'soliddraft-app must_hold::edges': False})

    def test_the_filter_keeps_each_crates_tests_apart(self):
        self.assertEqual(merge_tests.chosen(ITEMS), '(package(soliddraft-app) & (test(=must_hold::holes)))'
                         ' | (package(soliddraft-model) & (test(=document::undo)))')

    def test_the_list_and_the_page_agree(self):
        self.assertEqual(merge_tests.problems(merge_tests.items()), [])

    def test_a_unit_test_and_a_repeat_are_refused(self):
        self.assertIn('is not there', '\n'.join(merge_tests.problems(ITEMS)))
        odd = [{**ITEMS[0], 'tests': ['soliddraft-app units::tests::inch', *ITEMS[0]['tests'], ITEMS[0]['tests'][0]]}]
        found = '\n'.join(merge_tests.problems(odd))
        self.assertIn('units::tests::inch', found)
        self.assertIn('listed twice', found)


if __name__ == '__main__':
    unittest.main()
