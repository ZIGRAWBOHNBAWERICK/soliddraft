#!/usr/bin/env python3
"""Check the renderer main-thread budget for the bracket edits, Undo and Redo.

usage: check-edit-off-thread-trace.py record <switches.gz> <stop>    (until <stop> exists)
       check-edit-off-thread-trace.py <trace.json.gz> <switches.gz>

The page is judged by its own time in its longest task: the time its thread ran, plus the
time it was blocked (a lock, a worker, the graphics card). Elapsed time also holds the time
the thread was ready to run while another had the processor. That is the machine's doing, a
busy runner moves it at will, and so it is taken out.

The browser trace does not tell the two apart. Linux does: each time a thread leaves a
processor it says whether the thread was preempted, still ready to run, or gave it up to
wait (off-CPU analysis, after Brendan Gregg). `record` keeps those context switches for
every Chrome renderer's main thread, on the monotonic clock the trace uses, through
perf_event_open. It needs root, or kernel.perf_event_paranoid at most 2 for processes of
the same user.
"""
import bisect
import ctypes
import gzip
import json
import math
import mmap
import os
import pathlib
import platform
import struct
import sys
import time

EDITS = (
    'Changing the base depth to 12 mm',
    'Undo',
    'Redo',
    'Changing the base depth to 16 mm after the cancel',
)
# The page's CPU budget is the calibrated bound. Its own time gets 15% headroom over that
# for waits on the graphics card, which software rendering makes long.
WAIT_HEADROOM = 1.15

# From linux/perf_event.h.
PERF_EVENT_OPEN = {'x86_64': 298, 'aarch64': 241}
PERF_TYPE_SOFTWARE, PERF_COUNT_SW_DUMMY = 1, 9
PERF_SAMPLE_TID, PERF_SAMPLE_TIME = 1 << 1, 1 << 2
EXCLUDE_KERNEL, EXCLUDE_HV, SAMPLE_ID_ALL, USE_CLOCKID, CONTEXT_SWITCH = (
    1 << 5, 1 << 6, 1 << 18, 1 << 25, 1 << 26)
PERF_RECORD_LOST, PERF_RECORD_SWITCH = 2, 14
SWITCH_OUT, SWITCH_OUT_PREEMPT = 1 << 13, 1 << 14
RING_PAGES = 64
# Offsets of data_head and data_tail in the ring's first page.
DATA_HEAD, DATA_TAIL = 1024, 1032


class Switches:
    """The kernel's ring of one thread's context switches."""

    def __init__(self, thread):
        attr = bytearray(128)
        struct.pack_into('II', attr, 0, PERF_TYPE_SOFTWARE, len(attr))
        struct.pack_into('Q', attr, 8, PERF_COUNT_SW_DUMMY)
        struct.pack_into('Q', attr, 24, PERF_SAMPLE_TID | PERF_SAMPLE_TIME)
        struct.pack_into('Q', attr, 40,
                         EXCLUDE_KERNEL | EXCLUDE_HV | SAMPLE_ID_ALL | USE_CLOCKID | CONTEXT_SWITCH)
        struct.pack_into('i', attr, 92, time.CLOCK_MONOTONIC)
        libc = ctypes.CDLL(None, use_errno=True)
        buffer = (ctypes.c_char * len(attr)).from_buffer(attr)
        self.descriptor = libc.syscall(PERF_EVENT_OPEN[platform.machine()], buffer, thread, -1, -1, 0)
        if self.descriptor < 0:
            error = ctypes.get_errno()
            raise OSError(error, f'perf_event_open for thread {thread}: {os.strerror(error)}')
        self.ring = mmap.mmap(self.descriptor, (1 + RING_PAGES) * mmap.PAGESIZE)

    def read(self):
        """The records since the last read, as "time kind" lines, times in nanoseconds."""
        head, = struct.unpack_from('Q', self.ring, DATA_HEAD)
        tail, = struct.unpack_from('Q', self.ring, DATA_TAIL)
        size = RING_PAGES * mmap.PAGESIZE

        def data(at, length):
            start = mmap.PAGESIZE + at % size
            first = self.ring[start:min(start + length, mmap.PAGESIZE + size)]
            return first + self.ring[mmap.PAGESIZE:mmap.PAGESIZE + length - len(first)]

        lines = []
        while tail < head:
            kind, misc, length = struct.unpack('IHH', data(tail, 8))
            if kind == PERF_RECORD_SWITCH:
                _, _, at = struct.unpack('IIQ', data(tail + 8, 16))
                what = 'in' if not misc & SWITCH_OUT else 'preempted' if misc & SWITCH_OUT_PREEMPT else 'blocked'
                lines.append(f'{at} {what}')
            elif kind == PERF_RECORD_LOST:
                lines.append('0 lost')
            tail += length
        struct.pack_into('Q', self.ring, DATA_TAIL, tail)
        return lines

    def close(self):
        self.ring.close()
        os.close(self.descriptor)


def renderers():
    """The process ids of Chrome's renderers; each one's main thread has the same id."""
    found = set()
    for entry in pathlib.Path('/proc').iterdir():
        if entry.name.isdigit():
            try:
                if b'--type=renderer' in (entry / 'cmdline').read_bytes():
                    found.add(int(entry.name))
            except OSError:
                pass
    return found


def record(path, stop, threads=renderers):
    """Writes "thread time kind" lines to `path`, gzipped, until the file `stop` exists."""
    open_rings = {}
    with gzip.open(path, 'wt', compresslevel=1, encoding='ascii') as out:
        while True:
            stopping = os.path.exists(stop)
            found = threads()
            for thread in found - open_rings.keys():
                try:
                    open_rings[thread] = Switches(thread)
                except ProcessLookupError:
                    continue
                out.write(f'{thread} {time.clock_gettime_ns(time.CLOCK_MONOTONIC)} opened\n')
            for thread, ring in list(open_rings.items()):
                out.writelines(f'{thread} {line}\n' for line in ring.read())
                if thread not in found:
                    ring.close()
                    del open_rings[thread]
            if stopping:
                break
            time.sleep(0.05)


def runnable_waits(lines, thread):
    """When the thread's recording began, and when it was preempted and waited for a
    processor, as (from, to); all in microseconds."""
    opened, preempted, waits = None, None, []
    for line in lines:
        of, at, kind = line.split()
        if int(of) != thread:
            continue
        at = int(at) / 1000
        if kind == 'opened':
            opened = at if opened is None else opened
        elif kind == 'lost':
            raise ValueError('the record of context switches is incomplete')
        elif kind == 'preempted':
            preempted = at
        elif kind == 'in' and preempted is not None:
            waits.append((preempted, at))
            preempted = None
    if opened is None:
        raise ValueError('the record of context switches does not hold the page thread')
    return opened, waits


def waited(waits, begin, end):
    """How much of [begin, end] the thread waited for a processor."""
    total = 0
    for start, stop in waits[bisect.bisect_right(waits, begin, key=lambda wait: wait[1]):]:
        if start >= end:
            break
        total += min(stop, end) - max(start, begin)
    return total


def check_edit(events, switches, edit):
    """The edit's longest page task in CPU, own and elapsed ms, and the calibrated bound."""

    def mark(edge):
        name = f'{edit}: {edge}'
        (event,) = (event for event in events if event.get('cat') == 'blink.user_timing'
                    and event.get('ph') == 'I' and event['name'] == name)
        return event

    start, end = mark('start'), mark('end')
    thread = start['pid'], start['tid']
    if thread != (end['pid'], end['tid']) or start['ts'] >= end['ts']:
        raise ValueError(f'invalid window for {edit}')
    bound = float(start['args']['data']['detail'])
    if not math.isfinite(bound) or bound <= 0:
        raise ValueError(f'invalid calibrated budget for {edit}')
    # The page's thread is its renderer's main thread, which Linux knows by the process id:
    # a sandboxed renderer numbers its own threads from 1 in the trace.
    opened, waits = switches(thread[0])
    if opened > start['ts']:
        raise ValueError(f'the context switches of the page thread were not recorded from the start of {edit}')

    # Marks come from the page, so only its renderer thread is measured. Work on
    # the kernel worker is expected; a synchronous wait for it is the page's own time.
    longest_cpu = longest_own = longest_wall = 0
    for event in events:
        if (event.get('name') == 'RunTask' and event.get('ph') == 'X'
                and (event['pid'], event['tid']) == thread
                and start['ts'] <= event['ts'] < end['ts']):
            wall = event['dur']
            # Missing thread time must not let a slow task evade the check.
            cpu = event.get('tdur', wall)
            longest_cpu = max(longest_cpu, cpu)
            longest_own = max(longest_own, wall - waited(waits, event['ts'], event['ts'] + wall))
            longest_wall = max(longest_wall, wall)
    if not longest_wall:
        raise ValueError(f'no renderer tasks in the window for {edit}')
    return longest_cpu / 1000, longest_own / 1000, longest_wall / 1000, bound


def check_trace(path, record_path):
    with gzip.open(path, 'rt', encoding='utf-8') as trace:
        events = json.load(trace)['traceEvents']
    read = {}

    def switches(thread):
        if thread not in read:
            with gzip.open(record_path, 'rt', encoding='ascii') as lines:
                read[thread] = runnable_waits(lines, thread)
        return read[thread]

    regressions = []
    for edit in EDITS:
        cpu, own, wall, bound = check_edit(events, switches, edit)
        own_bound = bound * WAIT_HEADROOM
        print(f'{edit}: longest page task {cpu:.1f} ms CPU (bound {bound:.1f}), '
              f'{own:.1f} ms of its own (bound {own_bound:.1f}), {wall:.1f} ms elapsed')
        if cpu >= bound or own >= own_bound:
            regressions.append(f'Regression: {edit} held the page for {own:.1f} ms of its own '
                               f'(bound {own_bound:.1f} ms) and used {cpu:.1f} ms of '
                               f'page-thread CPU time (bound {bound:.1f} ms)')
    if regressions:
        sys.exit('\n'.join(regressions))


if __name__ == '__main__':
    try:
        if len(sys.argv) == 4 and sys.argv[1] == 'record':
            record(*sys.argv[2:])
        elif len(sys.argv) == 3:
            check_trace(*sys.argv[1:])
        else:
            sys.exit(__doc__)
    except (OSError, EOFError, KeyError, TypeError, ValueError) as error:
        sys.exit(f'Cannot check the bracket edits: {error}')
