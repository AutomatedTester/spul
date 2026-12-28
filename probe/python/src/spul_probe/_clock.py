"""The service's virtual clock. Under ``clock = "virtual"`` in ``welcome``,
the probe takes over ``time.time``, ``time.monotonic``,
``time.perf_counter`` and their ``_ns`` forms, ``datetime.datetime.now``,
``utcnow`` and ``today``, ``datetime.date.today``, the asyncio loop's clock
and timers (uvloop's too), and the ``random`` module's numbers (seeded), so that time
moves only when the daemon sends ``clock.advance``. See spec/probe.md,
"Service probes".

- An asyncio timer due at or before the clock's position runs as an
  ordinary callback (``call_soon``), and is the service's work until it
  has run.
- A timer due later waits for ``clock.advance``, which runs every timer due
  at or before ``to_ms`` in due order (ties in the order they were set),
  each on its own loop's thread with the clock at its due time, letting
  the loop turn after each, then leaves the clock at ``to_ms``.
- A timer a library sets for itself (aiohttp's keep-alive and timeouts,
  say: see ``LIBRARIES``) is on the virtual clock too, and runs when the
  clock passes it, but is never work or ``pending``. It counts in
  ``next_due_ms`` only while a call the service made is out
  (``hooks.busy()``), when it may be the timeout that ends it; otherwise
  the service is not waiting on the library's keep-alive.
- ``time.sleep`` and ``threading.Timer`` keep real time, and are reported
  as escaped.
- What a web server times for itself (``SERVERS``) keeps real time.
"""

import asyncio
import asyncio.base_events
import contextvars
import datetime as _datetime
import gc
import sys
import heapq
import itertools
import random as _random
import threading
import time as _time
import types
import uuid as _uuid

from ._imports import after_import

# The runtime's own, before the probe replaces them.
_real_module = types.ModuleType("time", _time.__doc__)
_real_module.__dict__.update(vars(_time))
_real_time = _time.time
_real_monotonic = _time.monotonic

#: What ``time.monotonic`` says when the clock starts. No machine has been up
#: for no time at all, and libraries take 0 for long ago: psycopg's pool does
#: not keep a connection made at 0.
UPTIME_S = 1000
_real_call_at = asyncio.base_events.BaseEventLoop.call_at

#: Libraries whose own timers (keep-alive, timeouts) the service does not
#: wait on: a timer set from their code is the library's, not the service's.
LIBRARIES = ("aiohttp", "aiohappyeyeballs", "asyncpg", "gunicorn", "httpcore", "httpx", "procrastinate", "psycopg", "psycopg_pool", "uvicorn", "websockets")

#: Modules that keep the real clock, since what they time is themselves and
#: other processes: whether a web server's worker is still alive, when to look
#: again for a signal to stop, how long a database takes
#: to answer, how old a pooled connection is.
SERVERS = (
    "aiohttp.worker",
    "django.utils.autoreload",
    "django_tasks_db.management.commands.db_worker",
    "gunicorn.arbiter",
    "gunicorn.workers.base",
    "gunicorn.workers.gasgi",
    "gunicorn.workers.gthread",
    "gunicorn.workers.workertmp",
    "psycopg.connection",
    "psycopg.connection_async",
    "psycopg.waiting",
    "psycopg_pool._acompat",
    "psycopg_pool.base",
    "psycopg_pool.null_pool_async",
    "psycopg_pool.pool",
    "psycopg_pool.pool_async",
    "psycopg_pool.sched",
    "psycopg_pool.sched_async",
    "uvicorn.server",
    "waitress.channel",
    "waitress.server",
)

#: Whether a library runs something of its own that keeps real time, such as
#: a worker that looks for jobs: every timer set in it then does.
own_time = contextvars.ContextVar("spul_own_time", default=False)

#: What sets a timer on behalf of the code that called it: who that was
#: decides whose timer it is.
_BETWEEN = ("asyncio", "anyio", "contextlib", "spul_probe")

#: How long ``clock.advance`` waits for a loop to run one of its timers.
RUN_TIMEOUT_S = 10.0


def _runtime_call_at(loop, when, callback, *args, context=None):
    """The event loop's own ``call_at``, for once the clock is released."""
    call_at = getattr(type(loop), "_spul_runtime_call_at", _real_call_at)
    return call_at(loop, when, callback, *args, context=context)


class _Timer(asyncio.TimerHandle):
    """An asyncio timer on the virtual clock. ``_when`` is in loop time
    (``time.monotonic``'s); ``due`` in ``Date.now`` milliseconds."""

    def __init__(self, clock, due, seq, when, callback, args, loop, context, internal=False):
        super().__init__(when, callback, args, loop, context)
        self.clock = clock
        self.due = due
        self.seq = seq
        self.end = None
        #: Set by a library for itself: runs on the clock, but is not work.
        self.internal = internal

    def cancel(self):
        was = self._cancelled
        # Not TimerHandle's, which tells the loop, whose timer it is not.
        asyncio.Handle.cancel(self)
        if not was:
            self.clock._cancelled(self)


class VirtualClock:
    def __init__(self, now_ms, seed, hooks):
        """``hooks`` has ``due(id) -> end``, ``changed()`` and ``escaped(api,
        detail)``."""
        self.start = now_ms
        self._now = now_ms
        self._released_at = None
        self._hooks = hooks
        self._lock = threading.RLock()
        self._pending = []  # heap of (due, seq, timer)
        self._library = []  # the same, for libraries' own timers
        self._cancels = 0  # timers cancelled since the heaps were compacted
        self._queued = 0
        self._seq = itertools.count()
        self.seed = seed
        #: For ``uuid.uuid4``, apart from the ``random`` module's own stream.
        self.random = _random.Random(seed)
        #: Called once ``clock.advance`` has moved the clock, before the
        #: daemon hears what is left to do.
        self.moved = []
        #: For the timers of ``SERVERS``.
        self.real_timers = _RealTimers()

    # -- reading ------------------------------------------------------------

    @property
    def now(self):
        """The clock's position, a ``Date.now`` value. Once released, it runs
        on from where it was at the runtime's own pace."""
        with self._lock:
            if self._released_at is None:
                return self._now
            return self._now + max(0.0, (_real_monotonic() - self._released_at) * 1000.0)

    @property
    def released(self):
        return self._released_at is not None

    def monotonic(self):
        """``time.monotonic`` and the loop's: ``UPTIME_S`` when the clock
        starts."""
        return (self.now - self.start) / 1000.0 + UPTIME_S

    def _busy(self):
        busy = getattr(self._hooks, "busy", None)
        return bool(busy and busy())

    def next_due(self):
        busy = self._busy()  # outside the lock: it takes the work's
        with self._lock:
            return self._next_due(busy)

    def _next_due(self, busy):
        self._drop_cancelled()
        dues = [heap[0][0] for heap in ((self._pending, self._library) if busy else (self._pending,)) if heap]
        return min(dues, default=None)

    def state(self, fired=0):
        busy = self._busy()
        with self._lock:
            next_due = self._next_due(busy)
            return {
                "now_ms": self.now,
                "fired": fired,
                "pending": len(self._pending) + self._queued,
                "next_due_ms": next_due,
            }

    def _compact(self):
        """Drops cancelled timers once they are most of those waiting, so a
        service that sets and cancels timeouts while the clock stands still
        does not keep them all."""
        self._cancels += 1
        size = len(self._pending) + len(self._library)
        if size > 64 and self._cancels * 2 > size:
            for name in ("_pending", "_library"):
                live = [entry for entry in getattr(self, name) if not entry[2].cancelled()]
                heapq.heapify(live)
                setattr(self, name, live)
            self._cancels = 0

    def _drop_cancelled(self):
        for heap in (self._pending, self._library):
            while heap and heap[0][2].cancelled():
                heapq.heappop(heap)

    def _earliest(self, to):
        """Takes the earliest live timer due at or before ``to``, from either
        heap, or returns ``None``."""
        self._drop_cancelled()
        heaps = [heap for heap in (self._pending, self._library) if heap and heap[0][0] <= to]
        if not heaps:
            return None
        return heapq.heappop(min(heaps, key=lambda heap: heap[0][:2]))[2]

    # -- asyncio -------------------------------------------------------------

    def call_at(self, loop, when, callback, args, context, internal=False):
        """``loop.call_at`` on the virtual clock. ``when`` is loop time.
        ``internal`` marks a library's own timer, which is not work."""
        if self.released:
            return _runtime_call_at(loop, when, callback, *args, context=context)
        with self._lock:
            due = self.start + (when - UPTIME_S) * 1000.0
            timer = _Timer(self, due, next(self._seq), when, callback, args, loop, context, internal)
            now = due <= self._now
            if not now:
                heapq.heappush(self._library if internal else self._pending, (due, timer.seq, timer))
        if internal:
            if now:
                loop.call_soon(lambda: timer.cancelled() or timer._run())
            else:
                self._hooks.changed()  # It may be next due, while busy.
            return timer
        # Hooks run outside the lock: they take the probe's own.
        if now:
            self._queue(timer)
        self._hooks.changed()
        return timer

    def _queue(self, timer):
        """A timer due now runs as an ordinary callback, and is work until it
        has."""
        end = self._hooks.due("call_at#%d" % timer.seq)
        with self._lock:
            self._queued += 1
            timer.end = end

        def run():
            with self._lock:
                if timer.end is None:
                    return
                self._queued -= 1
                end, timer.end = timer.end, None
            try:
                if not timer.cancelled():
                    timer._run()
            finally:
                end()

        timer._loop.call_soon(run)

    def _cancelled(self, timer):
        with self._lock:
            self._compact()
        if timer.internal:
            self._hooks.changed()
            return
        end = None
        with self._lock:
            if timer.end is not None:
                self._queued -= 1
                end, timer.end = timer.end, None
        if end:
            end()
        self._hooks.changed()

    def advance(self, to):
        """Runs every timer due at or before ``to``, in due order, then leaves
        the clock at ``to``. Raises ``ValueError`` when ``to`` is before the
        clock's position. Runs on the probe's reader thread."""
        if self.released:
            raise ValueError("the clock was released to real time")
        to = float(to)
        if to != to or to in (float("inf"), float("-inf")):
            raise ValueError("clock.advance needs a finite to_ms")
        with self._lock:
            if to < self._now:
                raise ValueError("clock.advance to %r is before the clock's position, %r" % (to, self._now))
        fired = 0
        waiting = []  # libraries' timers whose loops are not running
        try:
            while True:
                with self._lock:
                    timer = self._earliest(to)
                    if timer is None:
                        break
                    self._now = max(self._now, timer.due)
                if timer.internal:
                    # Not the service's: it runs if its loop can, and never
                    # holds the clock up.
                    if not self._run_internal(timer):
                        waiting.append(timer)
                    continue
                fired += 1
                self._run_on_loop(timer)
                self._hooks.changed()
            with self._lock:
                self._now = to
        finally:
            with self._lock:
                for timer in waiting:
                    heapq.heappush(self._library, (timer.due, timer.seq, timer))
        for moved in list(self.moved):
            moved()
        self._hooks.changed()
        return self.state(fired)

    def _run_on_loop(self, timer):
        """Runs a timer on its loop's thread, then lets that loop turn once,
        so what the callback woke (tasks, futures) runs at this time too."""
        loop = timer._loop
        if loop.is_closed():
            return  # Its timers will never run.
        if not loop.is_running():
            with self._lock:
                heapq.heappush(self._pending, (timer.due, timer.seq, timer))
            raise RuntimeError("the event loop of a timer due at %r is not running" % timer.due)
        done = threading.Event()

        def run():
            try:
                if not timer.cancelled():
                    timer._run()
            finally:
                loop.call_soon(done.set)

        try:
            loop.call_soon_threadsafe(run)
        except RuntimeError:
            return  # The loop has closed: its timers will never run.
        if not done.wait(RUN_TIMEOUT_S):
            raise RuntimeError("the event loop did not run a timer due at %r within %ss" % (timer.due, RUN_TIMEOUT_S))

    def _run_internal(self, timer):
        """Runs a library's timer. Returns ``False`` when its loop is not
        running, so it waits for the loop; a closed loop's never run."""
        loop = timer._loop
        if loop.is_closed():
            return True
        if not loop.is_running():
            return False
        try:
            self._run_on_loop(timer)
        except RuntimeError:
            pass
        return True

    def release(self):
        """Hands the clock to real time, for when the daemon has gone: it runs
        on from its position, and each waiting timer goes back to its loop."""
        with self._lock:
            if self.released:
                return
            self._released_at = _real_monotonic()
            waiting, self._pending, self._library = self._pending + self._library, [], []
        for _, _, timer in waiting:
            if timer.cancelled():
                continue
            try:
                timer._loop.call_soon_threadsafe(self._rearm, timer)
            except RuntimeError:
                pass
        self._hooks.changed()

    @staticmethod
    def _rearm(timer):
        # The runtime's handle runs the timer only if it is still not
        # cancelled when it falls due.
        if not timer.cancelled():
            _runtime_call_at(timer._loop, timer._when, lambda: timer.cancelled() or timer._run())

    def after_fork(self):
        """In a forked child: fresh locks (another thread may have held them
        at the fork), and no waiting timers, whose loops' threads stayed in
        the parent."""
        self._lock = threading.RLock()
        self._pending = []
        self._library = []
        self._queued = 0
        self.real_timers = _RealTimers()


#: Standard library modules that bind ``time.monotonic`` when imported, to
#: wait on deadlines with their threads: imported before the clock is
#: installed, they keep real time, so a timed wait still ends.
_REAL_TIME_MODULES = ("queue", "socketserver", "subprocess", "selectors", "concurrent.futures", "multiprocessing.connection")


def _set_class_method(cls, name, function):
    """Sets a class method on ``cls`` in place, a type written in C
    included, which does not let ``setattr``. The type stays the one every
    library already holds, subclasses and looks things up by."""
    method = classmethod(function)
    try:
        setattr(cls, name, method)
    except TypeError:
        import ctypes

        # The dictionary behind the read-only view that ``__dict__`` is.
        (namespace,) = (o for o in gc.get_referents(cls.__dict__) if type(o) is dict)
        namespace[name] = method
        ctypes.pythonapi.PyType_Modified(ctypes.py_object(cls))


def _install_datetime(clock, escaped):
    def now(cls, tz=None):
        return cls.fromtimestamp(clock.now / 1000.0, tz)

    def utcnow(cls):
        return cls.fromtimestamp(clock.now / 1000.0, _datetime.timezone.utc).replace(tzinfo=None)

    def today(cls):
        return cls.fromtimestamp(clock.now / 1000.0)

    try:
        _set_class_method(_datetime.datetime, "now", now)
        _set_class_method(_datetime.datetime, "utcnow", utcnow)
        _set_class_method(_datetime.date, "today", today)
    except Exception as e:  # noqa: BLE001 - an interpreter that does not allow it
        escaped("datetime.now", "this Python does not let it be replaced: %s" % e)


def _setter(loop):
    """The module whose code set a timer: the first frame outside asyncio,
    anyio and the probe. It is ``""``, for the service, when there is none in
    the task that set it: ``asyncio.gather(asyncio.sleep(1), ...)`` runs each
    sleep in a task of its own, below which is only what runs the loop."""
    task = asyncio.current_task(loop) if asyncio._get_running_loop() is loop else None
    root = getattr(task.get_coro(), "cr_frame", None) if task is not None else None
    frame = sys._getframe(2)
    while frame is not None:
        name = frame.f_globals.get("__name__") or ""
        if name in ("asyncio.events", "asyncio.runners"):
            break
        if name.split(".", 1)[0] not in _BETWEEN:
            return name
        if frame is root:
            break
        frame = frame.f_back
    return ""


class _RealTimer(asyncio.TimerHandle):
    """A timer of a server's own, which a ``threading`` lock's timeout waits
    out in real time: the loop's own timers follow its clock, which is the
    virtual one."""

    #: Those that hold it until it is due.
    timers = None

    def cancel(self):
        was = self._cancelled
        asyncio.Handle.cancel(self)
        if not was and self.timers is not None:
            self.timers._cancelled(self)


class _RealTimers:
    """One thread that runs ``_RealTimer``s on their loops as they fall due."""

    def __init__(self):
        self._changed = threading.Condition()
        self._heap = []
        #: How many of the heap's are cancelled.
        self._dead = 0
        self._seq = itertools.count()
        self._thread = None

    def _cancelled(self, timer):
        """Lets go of the cancelled once they are most of the heap: a database
        driver sets a timer of minutes for each query, and cancels it."""
        with self._changed:
            if timer.timers is None:
                return  # It fell due just now.
            timer.timers = None
            self._dead += 1
            if self._dead > 64 and self._dead * 2 > len(self._heap):
                self._heap = [entry for entry in self._heap if entry[2].timers is not None]
                heapq.heapify(self._heap)
                self._dead = 0

    def call_later(self, loop, delay, callback, args, context):
        timer = _RealTimer(loop.time() + delay, callback, args, loop, context)
        timer.timers = self
        with self._changed:
            heapq.heappush(self._heap, (_real_monotonic() + delay, next(self._seq), timer))
            if self._thread is None:
                self._thread = threading.Thread(target=self._run, name="spul-real-timers", daemon=True)
                self._thread.start()
            self._changed.notify()
        return timer

    def _run(self):
        while True:
            with self._changed:
                while not self._heap or self._heap[0][0] > _real_monotonic():
                    self._changed.wait(self._heap[0][0] - _real_monotonic() if self._heap else None)
                timer = heapq.heappop(self._heap)[2]
                if timer.timers is None:
                    self._dead -= 1
                    continue
                timer.timers = None
            try:
                timer._loop.call_soon_threadsafe(self._fire, timer)
            except RuntimeError:
                pass  # The loop has closed.

    @staticmethod
    def _fire(timer):
        if not timer.cancelled():
            timer._run()


def _install_loop(clock, Loop):
    """Puts an event loop's class on the clock."""

    def call_at(self, when, callback, *args, context=None):
        if when is None:
            raise TypeError("when cannot be None")
        if self.is_closed():
            raise RuntimeError("Event loop is closed")
        setter = _setter(self)
        if (own_time.get() or setter in SERVERS) and not clock.released:
            return clock.real_timers.call_later(self, when - clock.monotonic(), callback, args, context)
        return clock.call_at(self, when, callback, args, context, setter.split(".", 1)[0] in LIBRARIES)

    Loop.time = lambda self: clock.monotonic()
    Loop.call_at = call_at


def _install_uvloop(clock, Loop):
    """uvloop's class, whose ``call_later`` does not go through ``call_at``
    as asyncio's does, but the other way round."""
    real_call_later = Loop.call_later
    Loop._spul_runtime_call_at = lambda self, when, callback, *args, context=None: real_call_later(
        self, max(0.0, when - self.time()), callback, *args, context=context
    )

    def call_later(self, delay, callback, *args, context=None):
        if delay is None:
            raise TypeError("delay must not be None")
        return self.call_at(self.time() + delay, callback, *args, context=context)

    _install_loop(clock, Loop)
    Loop.call_later = call_later


def _keep_real_time(module):
    """Gives a server's module the runtime's own ``time``."""
    if getattr(module, "time", None) is _time:
        module.time = _real_module
    if getattr(module, "monotonic", None) is _time.monotonic:
        module.monotonic = _real_monotonic


def _keep_dates(server, clock):
    real_formatdate = server.formatdate
    server.formatdate = lambda timeval=None, **kwargs: real_formatdate(clock.now / 1000.0, **kwargs)


def install(clock, escaped):
    """Puts the clock in place of the runtime's."""
    for name in _REAL_TIME_MODULES:
        try:
            __import__(name)
        except ImportError:
            pass
    _time.time = lambda: clock.now / 1000.0
    _time.time_ns = lambda: int(round(clock.now * 1_000_000))
    _time.monotonic = clock.monotonic
    _time.monotonic_ns = lambda: int(round((clock.now - clock.start) * 1_000_000)) + UPTIME_S * 1_000_000_000
    _time.perf_counter = clock.monotonic
    _time.perf_counter_ns = _time.monotonic_ns

    real_sleep = _time.sleep

    def sleep(seconds):
        escaped("time.sleep", "sleeps in real time")
        return real_sleep(seconds)

    _time.sleep = sleep

    # Called with no time, these read the clock.
    def on_clock(real):
        def read(secs=None):
            return real(clock.now / 1000.0 if secs is None else secs)

        return read

    for name in ("localtime", "gmtime", "ctime"):
        setattr(_time, name, on_clock(getattr(_time, name)))
    real_strftime = _time.strftime
    _time.strftime = lambda format, t=None: real_strftime(format, _time.localtime() if t is None else t)

    _install_datetime(clock, escaped)

    _install_loop(clock, asyncio.base_events.BaseEventLoop)
    after_import("uvloop", lambda uvloop: _install_uvloop(clock, uvloop.Loop))
    after_import("zuvloop", lambda zuvloop: escaped("zuvloop", "its event loop keeps its own, real, clock"))

    real_timer_start = threading.Timer.start

    def timer_start(self):
        escaped("threading.Timer", "runs on real time")
        return real_timer_start(self)

    threading.Timer.start = timer_start

    # psycopg waits for its server in ``psycopg.waiting``, or in C.
    for name in SERVERS + ("psycopg_binary._psycopg", "psycopg_c._psycopg"):
        after_import(name, _keep_real_time)
    # The time uvicorn answers with is the service's, not the server's own.
    after_import("uvicorn.server", lambda server: _keep_dates(server, clock))
    # A gunicorn worker seeds the random module from the system once it has
    # forked, where the probe has seeded it from the world's seed.
    after_import("gunicorn.util", lambda util: setattr(util, "seed", lambda: None))

    # The random module's functions are bound methods of one hidden
    # instance: seed it, and draw uuid4 from the clock's own generator.
    _random.seed(clock.seed)
    _uuid.uuid4 = lambda: _uuid.UUID(int=clock.random.getrandbits(128), version=4)
