import importlib.util
import pathlib
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('test_suites', pathlib.Path(__file__).with_name('test-suites.py'))
test_suites = importlib.util.module_from_spec(spec)
spec.loader.exec_module(test_suites)


class TestSuites(unittest.TestCase):
    def test_every_file_is_named_and_the_head_is_kept(self):
        first = test_suites.written('', ['a', 'b'])
        self.assertIn('#[path = "a.rs"]\nmod a;\n#[path = "b.rs"]\nmod b;\n', first)
        edited = first.replace(test_suites.MODULE, 'use kept::Head;\n' + test_suites.MODULE, 1)
        again = test_suites.written(edited, ['b', 'c'])
        self.assertIn('use kept::Head;', again)
        self.assertNotIn('mod a;', again)
        self.assertIn('mod c;', again)

    def test_a_manifest_gets_one_program_once(self):
        manifest = '[package]\nname = "x"\n\n[dependencies]\n\n[lints]\nworkspace = true\n'
        once = test_suites.declared(manifest)
        self.assertIn('autotests = false', once)
        self.assertEqual(once.count('[[test]]'), 1)
        self.assertEqual(test_suites.declared(once), once)

    def test_a_crate_with_one_file_stays_as_it_is(self):
        with tempfile.TemporaryDirectory() as folder:
            root = pathlib.Path(folder)
            for crate, files in {'one': ['a'], 'two': ['a', 'b']}.items():
                tests = root / 'crates' / crate / 'tests'
                tests.mkdir(parents=True)
                for name in files:
                    (tests / f'{name}.rs').write_text('')
            self.assertEqual([(path.name, files) for path, files in test_suites.suites(root)], [('two', ['a', 'b'])])


if __name__ == '__main__':
    unittest.main()
