"""Every way a browser check can end must end its browser (`chrome.mjs`), run under Node."""

import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

LAUNCHER = (pathlib.Path(__file__).resolve().parent / "chrome.mjs").as_uri()
# Stands for Chrome: it starts a helper, records both processes and stays, or ends on request.
BROWSER = f"""#!{sys.executable}
import os, subprocess, sys, time
helper = subprocess.Popen(["sleep", "60"])
with open(sys.argv[1] + ".part", "w") as record:
    record.write(f"{{os.getpid()}} {{helper.pid}}")
os.replace(sys.argv[1] + ".part", sys.argv[1])
time.sleep(0 if sys.argv[2] == "ends" else 60)
"""
CHECK = """
const [launcher, browser, record, how, lifetime] = process.argv.slice(1);
const fs = await import('node:fs');
const { startChrome } = await import(launcher);
startChrome(browser, [record, how], Number(lifetime));
while (!fs.existsSync(record)) await new Promise(done => setTimeout(done, 20));
if (how === 'throws') throw new Error('the check failed');
if (how === 'returns') process.exit(0);
"""


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


@unittest.skipIf(os.name == "nt" or shutil.which("node") is None, "needs Node and process groups")
class BrowserEndsWithItsCheck(unittest.TestCase):
    def end_of_check(self, how, stop=None, lifetime=60_000):
        """Runs a check that ends in the way `how` names; answers its exit status."""
        with tempfile.TemporaryDirectory() as directory:
            browser = pathlib.Path(directory, "browser")
            browser.write_text(BROWSER)
            browser.chmod(0o755)
            record = pathlib.Path(directory, "processes")
            check = subprocess.Popen(
                ["node", "--input-type=module", "-e", CHECK, LAUNCHER, str(browser), str(record), how, str(lifetime)],
                start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            deadline = time.monotonic() + 30
            while not record.exists():
                self.assertLess(time.monotonic(), deadline, "the browser did not start")
                time.sleep(0.02)
            processes = [int(pid) for pid in record.read_text().split()]
            if stop:
                # To the check's whole process group, as a terminal and `timeout` send it.
                os.killpg(check.pid, stop)
            status = check.wait(30)
            while any(map(alive, processes)):
                self.assertLess(time.monotonic(), deadline, f"{how}: the browser outlived its check")
                time.sleep(0.02)
            return status

    def test_a_signal_ends_the_browser(self):
        for stop in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGKILL):
            with self.subTest(stop.name):
                self.end_of_check("waits", stop)

    def test_a_crash_and_a_return_without_closing_end_the_browser(self):
        self.assertNotEqual(self.end_of_check("throws"), 0)
        self.assertEqual(self.end_of_check("returns"), 0)

    def test_a_hung_check_and_a_browser_that_ends_by_itself_fail_the_check(self):
        self.assertEqual(self.end_of_check("waits", lifetime=2000), 1)
        self.assertEqual(self.end_of_check("ends"), 1)


if __name__ == "__main__":
    unittest.main()
