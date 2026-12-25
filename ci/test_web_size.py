import importlib.util
import pathlib
import tempfile
import unittest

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
