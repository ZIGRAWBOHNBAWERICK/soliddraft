"""What the static site ships: the app page's script policy, and no API key."""

import base64
import hashlib
import pathlib
import shutil
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
HEADERS = ROOT / "site/app/public/_headers"
INLINE = "\nimport init from './app.js';\nawait init();\n"
PAGE = f"""<!doctype html><head><script type="module" src="client/app.mjs"></script>
<style>#status {{ color: red }}</style><script type="module">{INLINE}</script></head><body></body>"""


class AppPolicyTest(unittest.TestCase):
    def policy(self, page):
        with tempfile.TemporaryDirectory() as folder:
            index = pathlib.Path(folder) / "index.html"
            index.write_text(page, encoding="utf-8", newline="")
            return subprocess.run(["node", str(ROOT / "packaging/app-csp.mjs"), str(HEADERS), str(index)],
                                  capture_output=True, text=True, timeout=60)

    @unittest.skipIf(shutil.which("node") is None, "Node is not installed")
    def test_only_the_scripts_the_build_wrote_run_in_the_app(self):
        result = self.policy(PAGE)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertEqual(lines[:3], ["", "/app/*", "  ! Content-Security-Policy"])
        rules = {name: sources for name, *sources in
                 (rule.split() for rule in lines[3].partition(": ")[2].split(";"))}
        own = base64.b64encode(hashlib.sha256(INLINE.encode()).digest()).decode()
        self.assertNotIn("'unsafe-inline'", rules["script-src"])
        self.assertNotIn("'unsafe-eval'", rules["script-src"])
        self.assertEqual([s for s in rules["script-src"] if s.startswith("'sha256-")], [f"'sha256-{own}'"])
        self.assertIn("'wasm-unsafe-eval'", rules["script-src"])
        self.assertTrue({"'self'", "https:", "http://localhost:*"} <= set(rules["connect-src"]))
        self.assertEqual(rules["worker-src"], ["'self'", "blob:"])
        self.assertEqual(rules["object-src"], ["'none'"], "the rest is the site's")

    @unittest.skipIf(shutil.which("node") is None, "Node is not installed")
    def test_a_script_in_an_attribute_is_an_error(self):
        result = self.policy(PAGE.replace("<body>", '<body onload="start()">'))
        self.assertNotEqual(result.returncode, 0)


@unittest.skipIf(shutil.which("bash") is None, "bash is not installed")
class NoKeysTest(unittest.TestCase):
    def scan(self, text):
        with tempfile.TemporaryDirectory() as folder:
            (pathlib.Path(folder) / "app.wasm").write_bytes(b"\0\xff" + text.encode() + b"\0")
            return subprocess.run(["bash", str(ROOT / "packaging/no-keys.sh"), folder],
                                  capture_output=True, text=True, timeout=60)

    def test_a_key_of_every_service_is_found_and_not_printed(self):
        # Made up here, in pieces, so no key-like text is in this file.
        letters = "aB3" * 60
        openai = "T3Blbk" + "FJ"
        for start, rest in [
            ("sk-ant-", "api03-" + letters[:90]), ("sk-or-", "v1-" + letters[:64]),
            ("sk-", letters[:20] + openai + letters[:20]),
            ("sk-proj-", "a_-B" + letters[:70] + openai + letters[:70] + "_-A"),
            ("sk-svcacct-", letters[:70] + openai + letters[:70]), ("sk-", letters[:64]),
            ("AIza", "Sy" + letters[:33]),
        ]:
            result = self.scan("x" + start + rest + ".")
            self.assertEqual(result.returncode, 1, start)
            self.assertNotIn(rest, result.stdout + result.stderr)

    def test_the_way_keys_start_is_not_a_key(self):
        self.assertEqual(self.scan("sk-ant-sk-or-sk-proj-AIzalocalhost.lan sk-ant-api03-x").returncode, 0)


if __name__ == "__main__":
    unittest.main()
