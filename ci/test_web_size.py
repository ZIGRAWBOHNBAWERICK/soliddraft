import contextlib
import importlib.util
import io
import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location('web_size', pathlib.Path(__file__).with_name('check-web-size.py'))
web_size = importlib.util.module_from_spec(spec)
spec.loader.exec_module(web_size)


class WebSize(unittest.TestCase):
    def test_the_modules_together_are_held_to_the_limit(self):
        with tempfile.TemporaryDirectory() as directory:
            dist = pathlib.Path(directory)
            self.assertFalse(web_size.report(dist, 0)[1], 'a build with no module passed')
            (dist / 'page.wasm').touch()
            with open(dist / 'page.wasm', 'r+b') as module:
                module.truncate(web_size.LIMIT)
            self.assertTrue(web_size.report(dist, 0)[1])
            (dist / 'worker.wasm').write_bytes(b'\0')
            text, within = web_size.report(dist, 10_000_000)
            self.assertFalse(within, 'a second module went uncounted')
            self.assertIn('Largest build process: 10.2 GB', text)

    def test_a_linked_module_over_its_limit_stops_the_build_before_it_starts(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ, {'GITHUB_STEP_SUMMARY': ''}):
            dist = pathlib.Path(directory, 'dist')
            linked, ran = pathlib.Path(directory, 'linked.wasm'), pathlib.Path(directory, 'ran')
            build = [sys.executable, '-c',
                     'import pathlib, sys; pathlib.Path(sys.argv[1]).mkdir(); '
                     'pathlib.Path(sys.argv[1], "page.wasm").write_bytes(b"1"); pathlib.Path(sys.argv[2]).touch()',
                     str(dist), str(ran)]
            linked.touch()
            os.truncate(linked, web_size.LINKED_LIMIT + 1)
            with contextlib.redirect_stdout(io.StringIO()), self.assertRaisesRegex(SystemExit, 'linked'):
                web_size.main([str(dist), str(linked), '--', *build])
            self.assertFalse(ran.exists(), 'the build ran on a module over the limit')
            os.truncate(linked, web_size.LINKED_LIMIT)
            with contextlib.redirect_stdout(io.StringIO()):
                web_size.main([str(dist), str(linked), '--', *build])
            self.assertTrue(ran.exists())
