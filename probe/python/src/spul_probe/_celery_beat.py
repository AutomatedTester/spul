"""``celery beat``, which sends the tasks of a schedule when they are due.

It sleeps until the next is due, or for a few minutes at the most, and then
sends what is. The probe has it sleep on the virtual clock: it wakes once
``clock.advance`` has passed that time, and is work from then until it sleeps
again. While it sleeps it is neither work nor a reason to move the clock.
After a longer move it sends each task that fell due once, as it does after a
computer has slept.

It counts from the time at which it first looks. So starting is work too:
the clock must not move before then.
"""

import os
import sys
import threading

from . import _clock, _db
from ._imports import after_import


_WORK = {"kind": "other", "id": "celery beat"}


def instrument(probe):
    after_import("celery.beat", lambda module: _instrument_beat(probe, module))


#: Ends the work of starting.
_started = None


def starting(probe):
    """Called once the probe has connected, before it says what its work is."""
    global _started
    if probe.clock is not None and _is_beat(sys.orig_argv[1:]):
        _started = probe.work.add(dict(_WORK))


def _is_beat(args):
    """Whether these are the arguments of ``celery beat``, or of
    ``python -m celery beat``."""
    names = [os.path.basename(arg) for arg in args]
    return "celery" in names and "beat" in names[names.index("celery") :]


class _Kept(dict):
    """The schedule file of a world: what an earlier one sent, at times on a
    clock of its own, says nothing of this one."""

    def sync(self):
        pass

    def close(self):
        pass


class _Sleep:
    """The sleep of one beat, between its looks at the schedule."""

    def __init__(self, probe):
        self.probe = probe
        self.clock = probe.clock
        self.lock = threading.Lock()
        self.woken = threading.Event()
        self.moves = 0
        self.seen = 0  # The moves there had been when it last woke.
        self.until = None  # While it sleeps.
        self.end = lambda: None
        self.works()
        if _started is not None:
            _started()
        self.clock.moved.append(self.moved)

    def works(self):
        self.end = self.probe.work.add(dict(_WORK))

    def moved(self):
        with self.lock:
            self.moves += 1
            if self.until is not None and (self.clock.released or self.until <= self.clock.now):
                self.until = None
                self.works()
                self.woken.set()

    def __call__(self, seconds):
        with self.lock:
            # What it is to wait was worked out before the clock moved.
            stale = self.seen != self.moves
            self.seen = self.moves
            if stale:
                return
            real = self.clock.released
            if not real:
                self.until = self.clock.now + seconds * 1000.0
                self.woken.clear()
            self.end()
        if real:
            _clock._real_sleep(seconds)
            return
        self.woken.wait()
        with self.lock:
            self.seen = self.moves

    def stop(self):
        self.clock.moved.remove(self.moved)
        self.end()


def _instrument_beat(probe, module):
    Service = module.Service
    start = Service.start
    adjust = module.Scheduler.adjust
    open_schedule = module.PersistentScheduler._open_schedule
    open_files = getattr(module, "iter_open_logger_fds", None)
    sleeping = threading.local()

    class Time:
        """The module's ``time``."""

        def __getattr__(self, name):
            return getattr(_clock._real_module, name)

        @staticmethod
        def sleep(seconds):
            (getattr(sleeping, "sleep", None) or _clock._real_sleep)(seconds)

    def start_(self, *args, **kwargs):
        if probe.clock is None:
            with _db.its_own():
                return start(self, *args, **kwargs)
        sleeping.sleep = sleep = _Sleep(probe)
        try:
            with _db.its_own():
                return start(self, *args, **kwargs)
        finally:
            sleeping.sleep = None
            sleep.stop()

    def adjust_(self, n, drift=-0.010):
        # It wakes 10 ms early and looks over and over until the time has
        # come, which it never does while the clock stands still.
        return adjust(self, n, drift if probe.clock is None else -0.0005)

    def _open_schedule(self):
        return open_schedule(self) if probe.clock is None else _Kept()

    module.time = Time()
    Service.start = start_
    module.Scheduler.adjust = adjust_
    module.PersistentScheduler._open_schedule = _open_schedule
    if open_files is not None:
        # In a worker, beat is a process that closes every file but these.
        module.iter_open_logger_fds = lambda: [*open_files(), *probe.files()]
