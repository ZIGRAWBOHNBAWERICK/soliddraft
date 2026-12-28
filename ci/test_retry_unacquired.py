"""Only a run with a job no runner took is asked for again."""

import pathlib
import runpy
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
ask_again = runpy.run_path(str(ROOT / 'ci/retry-unacquired.py'))['ask_again']
NEVER_STARTED = 'The job was not acquired by Runner of type hosted even after multiple attempts'


def jobs(**conclusions):
    return [dict(id=name, name='Full test gate' if name == 'gate' else name, conclusion=conclusion)
            for name, conclusion in conclusions.items()]


class Unacquired(unittest.TestCase):
    def test_what_is_asked_for_again(self):
        said = {'shard': [NEVER_STARTED], 'broken': ['Process completed with exit code 100.'], 'stopped': []}
        ran = dict(build='success', packaging='skipped', gate='failure')
        lost, broken, stopped = dict(shard='cancelled'), dict(broken='failure'), dict(stopped='cancelled')
        for event, failures, expected in [
            ('push', lost, ['shard']),
            ('push', {**lost, **broken}, []),
            ('schedule', {**lost, **broken}, ['shard']),
            ('schedule', stopped, []),
        ]:
            with self.subTest(event=event, failures=failures):
                self.assertEqual(ask_again(event, jobs(**ran, **failures), said.__getitem__), expected)


if __name__ == '__main__':
    unittest.main()
