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
    after_import("django_celery_beat.schedulers", lambda module: _instrument_django(probe, module))


#: Ends the work of starting.
_started = None


def starting(probe):
    """Called once the probe has connected, before it says what its work is."""
    global _started
    if probe.clock is not None and _is_beat(sys.orig_argv[1:]):
        _started = probe.work.add(dict(_WORK))


#: The options of ``celery`` itself, and of Python, whose value is the next
#: argument.
_VALUED = ("-A", "--app", "-b", "--broker", "--result-backend", "--loader", "--config", "--workdir")
_PYTHON_VALUED = ("-X", "-W")


def _is_beat(args):
    """Whether Python with these arguments runs ``celery beat``. A program
    that only starts one is not it: nothing would end its work."""
    while args and args[0].startswith("-") and args[0] != "-m":
        args = args[2:] if args[0] in _PYTHON_VALUED else args[1:]
    if args[:1] == ["-m"]:
        args = args[1:]
    if not args or os.path.basename(args[0]) != "celery":
        return False
    args = args[1:]
    while args and args[0].startswith("-"):
        args = args[2:] if args[0] in _VALUED else args[1:]
    return args[:1] == ["beat"]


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
        self.pid = os.getpid()
        self.lock = threading.Lock()
        self.woken = threading.Event()
        self.at = self.clock.now  # When it last woke.
        self.until = None  # While it sleeps.
        self.fresh = False  # Woken, and yet to look at the schedule.
        self.stopped = False
        self.end = lambda: None
        self.works()
        if _started is not None:
            _started()
        self.clock.moved.append(self.moved)

    def works(self):
        self.end = self.probe.work.add(dict(_WORK))

    def moved(self):
        if os.getpid() != self.pid:
            return  # A process forked from beat's.
        with self.lock:
            if self.until is not None and (self.clock.released or self.until <= self.clock.now):
                self.until = None
                self.works()
                self.woken.set()

    def __call__(self, seconds):
        with self.lock:
            real = self.clock.released
            if not real:
                now = self.clock.now
                if now != self.at:
                    # What it is to wait was worked out before the clock moved.
                    self.at = now
                    self.fresh = True
                    return
                self.until = now + seconds * 1000.0
                self.woken.clear()
            self.end()
        if real:
            _clock._real_sleep(seconds)
            return
        if not self.stopped:
            self.woken.wait()
        with self.lock:
            self.until = None
            self.at = self.clock.now
            self.fresh = True

    def stop(self):
        """Wakes it for good. Takes no lock, as a signal's handler may call it."""
        self.stopped = True
        self.woken.set()

    def over(self):
        self.clock.moved.remove(self.moved)
        self.end()


#: The sleep of the beat that this thread runs, as ``sleep``.
_beat = threading.local()


def _instrument_beat(probe, module):
    Service = module.Service
    start = Service.start
    stop = Service.stop
    adjust = module.Scheduler.adjust
    open_schedule = module.PersistentScheduler._open_schedule
    open_files = getattr(module, "iter_open_logger_fds", None)

    class Time:
        """The module's ``time``."""

        def __getattr__(self, name):
            return getattr(_clock._real_module, name)

        @staticmethod
        def sleep(seconds):
            (getattr(_beat, "sleep", None) or _clock._real_sleep)(seconds)

    def start_(self, *args, **kwargs):
        if probe.clock is None:
            with _db.its_own():
                return start(self, *args, **kwargs)
        _beat.sleep = self._spul_sleep = sleep = _Sleep(probe)
        try:
            with _db.its_own():
                return start(self, *args, **kwargs)
        finally:
            _beat.sleep = None
            sleep.over()

    def stop_(self, *args, **kwargs):
        sleep = getattr(self, "_spul_sleep", None)
        if sleep is not None:
            self._is_shutdown.set()
            sleep.stop()
        return stop(self, *args, **kwargs)

    def adjust_(self, n, drift=-0.010):
        # It wakes 10 ms early and looks over and over until the time has
        # come, which it never does while the clock stands still.
        if probe.clock is None or not n or n <= 0:
            return adjust(self, n, drift)
        return max(n - 0.0005, n / 2)

    def _open_schedule(self):
        return open_schedule(self) if probe.clock is None else _Kept()

    module.time = Time()
    Service.start = start_
    Service.stop = stop_
    module.Scheduler.adjust = adjust_
    module.PersistentScheduler._open_schedule = _open_schedule
    if open_files is not None:
        # In a worker, beat is a process that closes every file but these.
        module.iter_open_logger_fds = lambda: [*open_files(), *probe.files()]


def _instrument_django(probe, module):
    """django-celery-beat's schedule, in the application's database. It counts
    on a look every few seconds, and one can be hours after the last."""
    Scheduler = module.DatabaseScheduler
    schedule_changed = Scheduler.schedule_changed
    exclude = getattr(Scheduler, "_get_crontab_exclude_query", None)

    def schedule_changed_(self):
        # A change made at the time of the last one it knows looks like that one.
        changed = schedule_changed(self)
        sleep = getattr(_beat, "sleep", None)
        if sleep is None or not sleep.fresh:
            return changed
        sleep.fresh = False
        return True

    def _get_crontab_exclude_query(self):
        # It leaves out those more than two hours from now.
        return exclude(self) if probe.clock is None else module.Q(pk__in=[])

    Scheduler.schedule_changed = schedule_changed_
    if exclude is not None:
        Scheduler._get_crontab_exclude_query = _get_crontab_exclude_query
