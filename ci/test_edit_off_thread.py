"""The bracket edit check must leave out waits for a processor, and nothing else."""
import gzip
import importlib.util
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location(
    'edit_trace', pathlib.Path(__file__).resolve().parent / 'check-edit-off-thread-trace.py')
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


def events_allowed():
    """Whether the kernel lets this process record itself. Only a try tells: a container can
    refuse the call to root, whatever kernel.perf_event_paranoid says."""
    try:
        check.Switches(os.getpid()).close()
    except PermissionError:
        return False
    return True


class Verdict(unittest.TestCase):
    def verdict(self, leaves, opened=0):
        """The check of four edits whose longest task has the failed run's figures: 435.7 ms
        elapsed, 257.4 ms of CPU, a bound of 360.8 ms. The other 178.3 ms the thread was
        off its processor, having left it as `leaves` says."""
        events, lines = [], [f'7 {opened} opened']
        for index, edit in enumerate(check.EDITS):
            at = 1_000_000 * (index + 1)
            events += [{'cat': 'blink.user_timing', 'ph': 'I', 'name': f'{edit}: {edge}', 'pid': 7, 'tid': 1,
                        'ts': ts, 'args': {'data': {'detail': 360.8}}}
                       for edge, ts in (('start', at), ('end', at + 900_000))]
            events.append({'name': 'RunTask', 'ph': 'X', 'pid': 7, 'tid': 1, 'ts': at + 1000,
                           'dur': 435_700, 'tdur': 257_400})
            lines += [f'7 {(at + 2000) * 1000} {leaves}', f'7 {(at + 180_300) * 1000} in']
        with tempfile.TemporaryDirectory() as directory:
            trace, switches = pathlib.Path(directory, 'trace.gz'), pathlib.Path(directory, 'switches.gz')
            with gzip.open(trace, 'wt') as out:
                json.dump({'traceEvents': events}, out)
            with gzip.open(switches, 'wt') as out:
                out.write('\n'.join(lines) + '\n')
            with mock.patch('builtins.print'):
                check.check_trace(trace, switches)

    def test_a_thread_that_waited_for_a_processor_passes(self):
        self.verdict('preempted')

    def test_a_thread_that_was_blocked_fails(self):
        with self.assertRaisesRegex(SystemExit, '435.7 ms of its own'):
            self.verdict('blocked')

    def test_a_record_that_began_late_or_lost_events_is_refused(self):
        with self.assertRaisesRegex(ValueError, 'not recorded from the start'):
            self.verdict('preempted', opened=1_500_000_000)
        with self.assertRaisesRegex(ValueError, 'incomplete'):
            check.runnable_waits(['7 0 opened', '7 0 lost'], 7)


@unittest.skipUnless(sys.platform == 'linux' and events_allowed(), 'needs Linux perf events')
class Kernel(unittest.TestCase):
    def test_the_record_tells_a_preempted_thread_from_a_sleeping_one(self):
        # One processor, shared with a busy loop: 200 ms of work must wait for it, then a sleep.
        cpu = min(os.sched_getaffinity(0))
        child = textwrap.dedent(f"""
            import os, time
            os.sched_setaffinity(0, {{{cpu}}})
            time.sleep(0.3)
            for work in ('work', 'sleep'):
                began = time.monotonic_ns()
                end = time.thread_time_ns() + 200_000_000
                while work == 'work' and time.thread_time_ns() < end:
                    pass
                if work == 'sleep':
                    time.sleep(0.2)
                print(began / 1000, time.monotonic_ns() / 1000, flush=True)
            """)
        hog = subprocess.Popen([sys.executable, '-c',
                                f'import os\nos.sched_setaffinity(0, {{{cpu}}})\nwhile True: pass'])
        try:
            with tempfile.TemporaryDirectory() as directory:
                switches, stop = pathlib.Path(directory, 'switches.gz'), pathlib.Path(directory, 'stop')
                victim = subprocess.Popen([sys.executable, '-c', child], stdout=subprocess.PIPE, text=True)

                def threads():
                    if victim.poll() is None:
                        return {victim.pid}
                    stop.touch()
                    return set()

                check.record(switches, stop, threads)
                spans = [[float(at) for at in line.split()] for line in victim.communicate()[0].splitlines()]
                with gzip.open(switches, 'rt') as lines:
                    _, waits = check.runnable_waits(lines, victim.pid)
        finally:
            hog.kill()
            hog.wait()
        work, sleep = (check.waited(waits, *span) / (span[1] - span[0]) for span in spans)
        self.assertGreater(work, 0.25, 'the busy loop took the processor in turns')
        self.assertLess(sleep, 0.25, 'a sleep is not a wait for a processor')


if __name__ == '__main__':
    unittest.main()
