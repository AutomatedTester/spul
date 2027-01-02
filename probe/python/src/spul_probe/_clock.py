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
- A thread that sleeps (``time.sleep``) or waits to run a
  ``threading.Timer`` waits for ``clock.advance`` too, in due order with
  the loops' timers. ``advance`` wakes it with the clock at its due time and
  lets it go as far as it can before the next: until it sleeps again, ends,
  or waits for something other than the clock (``BLOCKED_S``), and the
  threads it handed work to as well. A loop whose thread sleeps, or waits
  for a thread that does, runs its timers late.
- What a web server times for itself (``SERVERS``) keeps real time, and so
  do the sleeps of ``LIBRARIES`` and of the standard library
  (``_REAL_SLEEPERS``).
- Under gevent's or eventlet's monkeypatching a sleep and a
  ``threading.Timer`` are theirs, and keep real time.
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
import _thread
import threading
import time as _time
import types
import uuid as _uuid
import weakref

from ._imports import after_import

if sys.platform == "win32":
    from . import _system_windows as _system
elif sys.platform == "linux":
    from . import _system_linux as _system
else:
    from . import _system_macos as _system

# The runtime's own, before the probe replaces them.
_real_module = types.ModuleType("time", _time.__doc__)
_real_module.__dict__.update(vars(_time))
_real_time = _time.time
_real_monotonic = _time.monotonic
_real_sleep = _time.sleep
_real_start_new_thread = _thread.start_new_thread
_allocate_lock = _thread.allocate_lock

#: What ``time.monotonic`` says when the clock starts. No machine has been up
#: for no time at all, and libraries take 0 for long ago: psycopg's pool does
#: not keep a connection made at 0.
UPTIME_S = 1000
_real_call_at = asyncio.base_events.BaseEventLoop.call_at

#: Libraries whose own timers (keep-alive, timeouts) the service does not
#: wait on: a timer set from their code is the library's, not the service's.
LIBRARIES = ("aiohttp", "aiohappyeyeballs", "aiomysql", "amqp", "asyncpg", "billiard", "celery", "gunicorn", "httpcore", "httpx", "kombu", "procrastinate", "psycopg", "psycopg_pool", "uvicorn", "websockets")

#: Modules that keep the real clock, since what they time is themselves and
#: other processes: whether a web server's worker is still alive, when to look
#: again for a signal to stop, how long a database takes
#: to answer, how old a pooled connection is.
SERVERS = (
    "aiohttp.worker",
    "aiomysql.connection",
    "aiomysql.pool",
    "asyncpg.compat",
    "asyncpg._asyncio_compat",
    "asyncpg.connect_utils",
    "asyncpg.connection",
    "asyncpg.cursor",
    "asyncpg.pool",
    "asyncpg.prepared_stmt",
    "asyncpg.protocol.protocol",
    "asyncpg.transaction",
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
    "waitress.wasyncore",
    "werkzeug._reloader",
)

#: The same for a Celery worker, its broker and the processes it runs tasks in:
#: these take the time by name, or as a default of their functions.
_WORKERS = (
    "amqp.connection",
    "billiard.common",
    "billiard.connection",
    "billiard.pool",
    "billiard.queues",
    "billiard.synchronize",
    "celery.backends.asynchronous",
    "celery.backends.base",
    "celery.backends.redis",
    "celery.concurrency.asynpool",
    "celery.concurrency.base",
    "celery.concurrency.prefork",
    "celery.utils.timer2",
    "celery.worker.autoscale",
    "celery.worker.request",
    "celery.worker.state",
    "kombu.asynchronous.hub",
    "kombu.asynchronous.timer",
    "kombu.pidbox",
    "kombu.transport.redis",
    "kombu.transport.virtual.base",
    "kombu.utils.functional",
    "kombu.utils.limits",
    "redis.client",
    "redis.connection",
    "redis.retry",
)

#: Where event loops time a TLS handshake and its end: how long the other side
#: takes to answer. Nobody's code is on the stack by then, so the timer is
#: told by what it calls.
_TLS = ("asyncio.sslproto", "uvloop.loop")

#: Standard library modules that sleep between looks at another process or
#: thread, which moves in real time.
_REAL_SLEEPERS = ("multiprocessing.pool", "multiprocessing.resource_tracker", "subprocess")

#: Whether a library runs something of its own that keeps real time, such as
#: a worker that looks for jobs: every timer set in it then does.
own_time = contextvars.ContextVar("spul_own_time", default=False)

#: What sets a timer on behalf of the code that called it: who that was
#: decides whose timer it is.
_BETWEEN = ("asyncio", "async_timeout", "anyio", "contextlib", "spul_probe")

#: How long ``clock.advance`` waits for a loop to run one of its timers.
RUN_TIMEOUT_S = 10.0

#: How long a thread that ``clock.advance`` woke has to stay at one place,
#: using less processor time than ``_IDLE_CPU_S``, before it counts as waiting
#: for something other than the clock (a lock, an answer), and in how many
#: looks at it at the least.
BLOCKED_S = 0.01
_BLOCKED_LOOKS = 2 if sys.platform == "win32" else 5  # Windows looks every 16 ms at best
_IDLE_CPU_S = 0.0002

#: How long ``clock.advance`` waits for threads that others handed work to.
_OTHERS_S = 1.0
_HANDED_LOOKS = 1 if sys.platform == "linux" else 3

#: How many times ``clock.advance`` lets a loop turn for what one timer woke,
#: and how many where the loop does not say what it has left (uvloop).
_TURNS = 100
_BLIND_TURNS = 10

#: How long ``clock.advance`` waits for the thread of a ``threading.Timer``
#: to begin its wait.
_BEGIN_S = 1.0

#: The shortest sleep: about what the system's takes. A shorter one could be
#: too small to move the clock at all.
_SHORTEST_MS = 0.05

#: Whether a wait for a lock ends when a signal arrives. On Windows it does
#: not, so a sleep there looks up now and then.
_LOOK_UP_S = 0.1 if sys.platform == "win32" else -1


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


class _Watch:
    """Tells whether a thread is waiting, by looking at it now and then."""

    def __init__(self, ident, native_id, used=None):
        self.ident = ident
        self.native_id = native_id
        self._moved(None, used)

    def _moved(self, place, used):
        self.place = place
        self.used = used
        self.looks = 0
        self.since = _real_monotonic()
        #: Whether it waits for sure, as the system says so or it has ended.
        self.sure = False
        #: Whether it did nothing only for want of a processor.
        self.starved = False

    def _rests(self, frames):
        """Whether it has ended, or done nothing for ``BLOCKED_S``."""
        frame = frames.get(self.ident)
        used = _system.processor_time(self.native_id)
        if frame is None or used is None:
            self.sure = True
            return True
        place = (id(frame), frame.f_lasti)
        if place != self.place or used - (self.used or 0.0) > _IDLE_CPU_S:
            self._moved(place, used)
        self.looks += 1
        self.seen = used
        return self.looks > _BLOCKED_LOOKS and _real_monotonic() - self.since >= BLOCKED_S

    def waits(self, frames):
        return bool(_waiting([self], frames))


def _waiting(watches, frames):
    """Those of these watches whose thread waits, or has ended. One that did
    nothing for a while may have had no processor in that time, on a busy
    machine: the system says which it is."""
    resting = [watch for watch in watches if watch._rests(frames)]
    unsure = [watch.native_id for watch in resting if not watch.sure]
    runnable = _system.runnable(unsure) if unsure else ()
    for watch in list(resting):
        if watch.sure:
            continue
        watch.starved = watch.native_id in runnable
        # It may have run, and begun to wait, while the system was asked.
        if watch.starved or _system.processor_time(watch.native_id) != watch.seen:
            watch.looks, watch.since = 0, _real_monotonic()
            resting.remove(watch)
        else:
            watch.sure = True
    return resting


class _Sleeper:
    """A thread's wait on the virtual clock, among the clock's timers."""

    internal = False

    def __init__(self, due, seq):
        self.due = due
        self.seq = seq
        #: The thread that waits, and the event loop it runs, once it does.
        self.ident = None
        self.native_id = None
        self.loop = None
        #: Woken: the clock got there, it was roused, or the clock was released.
        self.woken = False
        #: Back from its wait, or never to begin one.
        self.over = False
        self._wake = _allocate_lock()
        self._wake.acquire()

    def cancelled(self):
        return self.woken

    def wake(self):
        """With the clock's lock."""
        if not self.woken:
            self.woken = True
            self._wake.release()

    def wait(self):
        while not self._wake.acquire(timeout=_LOOK_UP_S):
            pass


class VirtualClock:
    def __init__(self, now_ms, seed, hooks):
        """``hooks`` has ``due(id) -> end``, ``changed()`` and ``escaped(api,
        detail)``."""
        self.start = now_ms
        self._now = now_ms
        self._released_at = None
        self._hooks = hooks
        self._lock = threading.RLock()
        #: Notified when a thread sleeps, wakes, or a loop has run a timer.
        self._turned = threading.Condition(self._lock)
        self._sleeping = {}  # by thread: the _Sleeper it waits in
        self._restless = set()  # threads that never stop, by native id
        #: Event loops that went on for too long after a timer.
        self._busy_loops = weakref.WeakSet()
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

    # -- threads -------------------------------------------------------------

    def sleep(self, seconds):
        """``time.sleep`` on the virtual clock, for a positive number."""
        sleeper = self.set_sleeper(seconds)
        if sleeper is not None:
            _begins_to_wait(sleeper)
        left = seconds if sleeper is None else self.wait(sleeper)
        if left > 0:
            _real_sleep(left)

    def set_sleeper(self, seconds):
        """A wait that ends ``seconds`` from now, pending from now on; ``None``
        once the clock is released."""
        with self._lock:
            if self.released:
                return None
            sleeper = _Sleeper(self._now + max(seconds * 1000.0, _SHORTEST_MS), next(self._seq))
            heapq.heappush(self._pending, (sleeper.due, sleeper.seq, sleeper))
        try:
            self._hooks.changed()
        except BaseException:  # A signal's handler can raise here.
            self.rouse(sleeper)
            raise
        return sleeper

    def wait(self, sleeper):
        """Waits, on the calling thread, until the clock gets to ``sleeper``
        or it is roused. Returns the seconds left when the clock was released
        meanwhile, else 0."""
        ident = _thread.get_ident()
        outer = None
        try:
            with self._lock:
                # A signal's handler can sleep while the thread it interrupts
                # does.
                outer = self._sleeping.get(ident)
                sleeper.native_id = _thread.get_native_id()
                sleeper.loop = asyncio._get_running_loop()
                sleeper.ident = ident
                self._sleeping[ident] = sleeper
                self._turned.notify_all()
            sleeper.wait()
        finally:
            with self._lock:
                stopped = not sleeper.woken  # by an exception
                sleeper.wake()
                sleeper.over = True
                if outer is None:
                    self._sleeping.pop(ident, None)
                else:
                    self._sleeping[ident] = outer
                self._turned.notify_all()
            if stopped:
                self._hooks.changed()
        return max(0.0, (sleeper.due - self.now) / 1000.0) if self.released else 0.0

    def rouse(self, sleeper):
        """Ends a wait early."""
        with self._lock:
            if sleeper.woken:
                return
            sleeper.wake()
            self._compact()
        self._hooks.changed()

    def begin_due(self, id):
        """Counts a thread's timer that is due now as work, until the function
        it returns is called."""
        end = self._hooks.due(id)
        with self._lock:
            self._queued += 1

        def ended():
            with self._lock:
                self._queued = max(0, self._queued - 1)
            end()

        return ended

    def _asleep(self, loop):
        """What the thread of ``loop`` sleeps in, if it does. With the lock."""
        return next((s for s in self._sleeping.values() if s.loop is loop and not s.woken), None)

    def _look(self):
        """What each other thread that does not sleep on the clock has used of
        the processor so far, by native id, with its ident."""
        me = _thread.get_ident()
        return {
            t.native_id: (t.ident, _system.processor_time(t.native_id))
            for t in threading.enumerate()
            if t.native_id and t.ident != me and t.ident not in self._sleeping
        }

    def _let_run(self, sleeper):
        """Waits until the thread just woken sleeps again, ends, or does
        nothing for ``BLOCKED_S``."""
        began = _real_monotonic()
        watch = None
        with self._lock:
            while not self.released:
                late = _real_monotonic() - began
                if sleeper.ident is None:
                    if late > _BEGIN_S:
                        return  # A Timer of the application's that did not wait.
                else:
                    current = self._sleeping.get(sleeper.ident)
                    if current is not None and not current.woken:
                        return
                    if sleeper.over:
                        watch = watch or _Watch(sleeper.ident, sleeper.native_id)
                        if watch.waits(sys._current_frames()):
                            return
                if late > RUN_TIMEOUT_S:
                    raise RuntimeError("a thread that slept until %r was still running after %ss" % (sleeper.due, RUN_TIMEOUT_S))
                self._turned.wait(0.001)

    def _let_others_run(self, before, seen):
        """Waits for the threads that the one just run handed work to: those
        that can run, or have since ``before``. ``seen`` are those already
        waited for."""
        began = _real_monotonic()
        watched = {}
        looks = 0
        with self._lock:
            while not self.released:
                others = {n: t for n, t in self._look().items() if t[0] not in seen and n not in self._restless}
                still = []
                for native_id, (ident, used) in others.items():
                    if native_id in watched or used is None:
                        continue
                    if native_id not in before or used != before[native_id][1]:
                        watched[native_id] = _Watch(ident, native_id, used)
                    else:
                        still.append(native_id)
                frames = sys._current_frames() if watched else {}
                awake = [watch for watch in watched.values() if watch.ident not in self._sleeping]
                waiting = _waiting(awake, frames)
                busy = [watch for watch in awake if watch not in waiting]
                looks += 1
                # One that was just handed something may not show it at once.
                done = not busy and (looks > _HANDED_LOOKS or not others)
                if still and (done or _system.QUICK):
                    # It may have had no processor since.
                    for native_id in _system.runnable(still):
                        ident, used = others[native_id]
                        watched[native_id] = _Watch(ident, native_id, used)
                        done = False
                if done:
                    return
                if _real_monotonic() - began > _OTHERS_S:
                    # They have work of their own, not what they were handed.
                    self._restless.update(watch.native_id for watch in busy if not watch.starved)
                    return
                self._turned.wait(0.001)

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
                    before = self._look()
                    self._now = max(self._now, timer.due)
                    if isinstance(timer, _Sleeper):
                        timer.wake()
                    else:
                        asleep = self._asleep(timer._loop)
                        if asleep is not None:
                            # Its loop's thread sleeps: it runs once that wakes.
                            timer.due, timer.seq = asleep.due, next(self._seq)
                            heap = self._library if timer.internal else self._pending
                            heapq.heappush(heap, (timer.due, timer.seq, timer))
                            continue
                if timer.internal:
                    # Not the service's: it runs if its loop can, and never
                    # holds the clock up.
                    if not self._run_internal(timer):
                        waiting.append(timer)
                    continue
                fired += 1
                if isinstance(timer, _Sleeper):
                    self._hooks.changed()
                    self._let_run(timer)
                    ran = timer.ident
                else:
                    ran = self._run_on_loop(timer)
                self._let_others_run(before, (ran,))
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
        """Runs a timer on its loop's thread, then lets that loop turn until
        nothing is left to run, so what the callback woke (tasks, futures, and
        what waits for those) runs at this time too. A library's timer gets
        one turn, and so does a loop that was seen never to rest. A loop whose
        thread sleeps on the clock meanwhile, or waits while another thread
        does, has gone as far as it can. Returns the thread."""
        loop = timer._loop
        if loop.is_closed():
            return  # Its timers will never run.
        if not loop.is_running():
            with self._lock:
                heapq.heappush(self._pending, (timer.due, timer.seq, timer))
            raise RuntimeError("the event loop of a timer due at %r is not running" % timer.due)
        done = []
        rested = []
        once = timer.internal or loop in self._busy_loops
        # uvloop does not say which thread it is on until it runs the timer.
        thread = [getattr(loop, "_thread_id", None), None]

        def turned():
            ready = getattr(loop, "_ready", None)
            with self._lock:
                done.append(True)
                more = not once and len(done) < (_BLIND_TURNS if ready is None else _TURNS if ready else 0)
                if not more:
                    if ready and not once:
                        self._busy_loops.add(loop)
                    rested.append(True)
                self._turned.notify_all()
            if more:
                loop.call_soon(turned)

        def run():
            thread[:] = _thread.get_ident(), _thread.get_native_id()
            try:
                if not timer.cancelled():
                    timer._run()
            finally:
                loop.call_soon(turned)

        try:
            loop.call_soon_threadsafe(run)
        except RuntimeError:
            return  # The loop has closed: its timers will never run.
        began = _real_monotonic()
        watch = None
        with self._lock:
            while not done and not self._asleep(loop):
                if _real_monotonic() - began > RUN_TIMEOUT_S:
                    break
                if self._sleeping and thread[0]:
                    native_id = thread[1] or next((t.native_id for t in threading.enumerate() if t.ident == thread[0]), None)
                    if native_id:
                        watch = watch or _Watch(thread[0], native_id)
                        if watch.waits(sys._current_frames()):
                            return thread[0]
                self._turned.wait(0.001)
            else:
                self._let_rest(loop, rested, thread)
                return thread[0]
        raise RuntimeError("the event loop did not run a timer due at %r within %ss" % (timer.due, RUN_TIMEOUT_S))

    def _let_rest(self, loop, rested, thread):
        """Waits until a loop has ``rested`` or can go no further: what it
        runs sleeps on the clock, or waits for something else, such as an
        answer. ``thread`` is the loop's, by ident and native id. With the
        lock."""
        began = _real_monotonic()
        watch = None
        while not rested and not self._asleep(loop):
            if _real_monotonic() - began > _OTHERS_S:
                self._busy_loops.add(loop)
                return
            if thread[0]:
                watch = watch or _Watch(*thread)
                if watch.waits(sys._current_frames()):
                    return
            self._turned.wait(0.001)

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
        on from its position, each waiting timer goes back to its loop, and
        each sleep goes on for what is left of it."""
        with self._lock:
            if self.released:
                return
            self._released_at = _real_monotonic()
            waiting, self._pending, self._library = self._pending + self._library, [], []
            for _, _, timer in waiting:
                if isinstance(timer, _Sleeper):
                    timer.wake()
            self._turned.notify_all()
        for _, _, timer in waiting:
            if timer.cancelled():
                continue
            try:
                timer._loop.call_soon_threadsafe(self._rearm, timer)
            except RuntimeError:
                pass
        for moved in list(self.moved):
            moved()
        self._hooks.changed()

    @staticmethod
    def _rearm(timer):
        # The runtime's handle runs the timer only if it is still not
        # cancelled when it falls due.
        if not timer.cancelled():
            _runtime_call_at(timer._loop, timer._when, lambda: timer.cancelled() or timer._run())

    def after_fork(self):
        """In a forked child: fresh locks (another thread may have held them
        at the fork), and no waiting timers, whose threads stayed in the
        parent."""
        self._lock = threading.RLock()
        self._turned = threading.Condition(self._lock)
        self._sleeping = {}
        self._restless = set()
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


def _green():
    """Whether gevent or eventlet has put its own threads in place of the
    runtime's: a wait on a lock of the runtime's would stop them all."""
    return _thread.start_new_thread is not _real_start_new_thread


def _sleeps_for_real(module):
    """Whether what ``module`` waits for moves in real time."""
    return own_time.get() or module in SERVERS or module in _REAL_SLEEPERS or module.split(".", 1)[0] in LIBRARIES


def _caller():
    """The module that called the function that asks."""
    try:
        return sys._getframe(2).f_globals.get("__name__") or ""
    except ValueError:
        return ""  # A thread that only sleeps has no Python code above it.


def _is_time(seconds):
    """Whether the runtime would wait for that long, rather than not at all
    or raise."""
    try:
        return 0 < seconds <= threading.TIMEOUT_MAX
    except TypeError:
        return False


def _is_past(seconds):
    try:
        return seconds <= 0
    except TypeError:
        return False


#: The work that a ``threading.Timer`` due at once is, on its thread, until it
#: has run or sleeps.
_due_now = threading.local()


def _end_due_now():
    end = _due_now.__dict__.pop("end", None)
    if end:
        end()


def _begins_to_wait(sleeper):
    """The calling thread is about to wait: a timer due at once has run as far
    as it does now, and the first wait of a ``threading.Timer``'s thread is
    the one begun when it was started, or that is not needed."""
    _end_due_now()
    finished = getattr(threading.current_thread(), "finished", None)
    if isinstance(finished, _Finished):
        finished.first_is(sleeper)


class _Finished(threading.Event):
    """What a ``threading.Timer`` waits for: its interval passes on the
    virtual clock, also in a subclass whose ``run`` waits for it over and
    over."""

    def __init__(self, clock, timer):
        super().__init__()
        self._clock = clock
        self._timer = timer
        self._interval = None
        self._real = False
        self._first = None  # the wait begun when the timer was started
        self._waits = set()

    def start(self, interval):
        """The timer starts: its first wait is from now, not from when its
        thread first runs."""
        self._interval = interval
        self._first = self._begin(interval)

    def _begin(self, seconds):
        sleeper = self._clock.set_sleeper(seconds)
        if sleeper is not None:
            self._waits.add(sleeper)
            if self.is_set():
                self._clock.rouse(sleeper)
        return sleeper

    def wait(self, timeout=None):
        if not _is_time(timeout) or self._real or self.is_set() or _green():
            return super().wait(timeout)
        sleeper = self._first
        if sleeper is None or timeout != self._interval or threading.current_thread() is not self._timer:
            sleeper = self._begin(timeout)
            if sleeper is None:
                return super().wait(timeout)
        _begins_to_wait(sleeper)
        try:
            left = self._clock.wait(sleeper)
        finally:
            self._waits.discard(sleeper)
        return super().wait(left)

    def first_is(self, sleeper):
        """The timer's thread begins its first wait."""
        first, self._first = self._first, None
        if first is not None and first is not sleeper:
            self._waits.discard(first)
            self._clock.rouse(first)

    def set(self):
        super().set()
        for sleeper in list(self._waits):
            self._clock.rouse(sleeper)


def _install_threads(clock, escaped):
    """Puts ``time.sleep`` and ``threading.Timer`` on the clock."""

    def sleep(seconds):
        if _green():
            escaped("time.sleep", "sleeps in real time under gevent or eventlet")
        # The runtime's own turns down what is no time to sleep.
        elif _is_time(seconds) and not _sleeps_for_real(_caller()):
            return clock.sleep(seconds)
        return _real_sleep(seconds)

    _time.sleep = sleep

    Timer = threading.Timer
    real_init, real_start, real_run = Timer.__init__, Timer.start, Timer.run

    def init(self, *args, **kwargs):
        real_init(self, *args, **kwargs)
        if not _green():
            self.finished = _Finished(clock, self)

    def start(self):
        finished = self.finished
        if not isinstance(finished, _Finished):
            escaped("threading.Timer", "runs on real time under gevent or eventlet")
            return real_start(self)
        if self.ident is not None or clock.released:
            return real_start(self)  # An error, if it was started before.
        if _sleeps_for_real(_caller()):
            finished._real = True
            return real_start(self)
        if _is_time(self.interval):
            finished.start(self.interval)
        elif _is_past(self.interval) and type(self).run is run:
            self._spul_end = clock.begin_due("threading.Timer#%d" % next(clock._seq))
        try:
            return real_start(self)
        except BaseException:
            finished.first_is(None)
            self.__dict__.pop("_spul_end", lambda: None)()
            raise

    def run(self):
        """The runtime's. Due at once, it is work as other such timers are."""
        _due_now.end = self.__dict__.pop("_spul_end", None)
        try:
            return real_run(self)
        finally:
            _end_due_now()

    Timer.__init__, Timer.start, Timer.run = init, start, run


def _install_loop(clock, Loop):
    """Puts an event loop's class on the clock."""

    def call_at(self, when, callback, *args, context=None):
        if when is None:
            raise TypeError("when cannot be None")
        if self.is_closed():
            raise RuntimeError("Event loop is closed")
        setter = _setter(self)
        real = own_time.get() or setter in SERVERS or getattr(callback, "__module__", None) in _TLS
        if real and not clock.released:
            return clock.real_timers.call_later(self, when - clock.monotonic(), callback, args, context)
        return clock.call_at(self, when, callback, args, context, setter.split(".", 1)[0] in LIBRARIES)

    def time(self):
        # asyncpg takes how long it waited from a query's timeout, which is in
        # real time. It sets no timer from what it reads here.
        if sys._getframe(1).f_globals.get("__name__", "").startswith("asyncpg."):
            return _real_monotonic()
        return clock.monotonic()

    Loop.time = time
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


def keep_real_time(module):
    """Gives a module that times itself all of the runtime's own clock: what it
    imported by name, and what its functions took as defaults, too."""
    _keep_real_time(module)
    own = {_time.time: _real_time, _time.monotonic: _real_monotonic, _time.sleep: _real_sleep}

    def real(value):
        return own.get(value, value) if callable(value) and _hashable(value) else value

    scopes = [module] + [v for v in vars(module).values() if isinstance(v, type) and v.__module__ == module.__name__]
    for scope in scopes:
        for name, value in list(vars(scope).items()):
            if scope is module and real(value) is not value:
                setattr(module, name, real(value))
            elif isinstance(value, types.FunctionType) and value.__module__ == module.__name__ and value.__defaults__:
                value.__defaults__ = tuple(real(default) for default in value.__defaults__)


def _hashable(value):
    try:
        hash(value)
        return True
    except TypeError:
        return False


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

    _install_threads(clock, escaped)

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

    # psycopg waits for its server in ``psycopg.waiting``, or in C.
    for name in SERVERS + ("psycopg_binary._psycopg", "psycopg_c._psycopg"):
        after_import(name, _keep_real_time)
    for name in _WORKERS:
        after_import(name, keep_real_time)
    # The time uvicorn answers with is the service's, not the server's own.
    after_import("uvicorn.server", lambda server: _keep_dates(server, clock))
    # A gunicorn worker seeds the random module from the system once it has
    # forked, where the probe has seeded it from the world's seed.
    after_import("gunicorn.util", lambda util: setattr(util, "seed", lambda: None))

    # The random module's functions are bound methods of one hidden
    # instance: seed it, and draw uuid4 from the clock's own generator.
    _random.seed(clock.seed)
    _uuid.uuid4 = lambda: _uuid.UUID(int=clock.random.getrandbits(128), version=4)
