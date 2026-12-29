"""Jobs on a queue, as the application reports them: the probe cannot tell
a job queue from any other table or list. A job is work from when it is
queued until it starts, here or in another process of the service (the
daemon sees that it did), or is cancelled, and while it runs; each step is
recorded in the trace the job was queued in, which the job also runs in, so
the calls it makes carry that trace on."""

import concurrent.futures
import contextlib
import threading
import time

from . import _http

_lock = threading.Lock()
#: Jobs queued in this process and not started: (queue, id) -> _Waiting.
_queued = {}
#: How many runs of each job are going here: ``queued()`` for one of them
#: (the worker claimed it before the application said it was queued) adds
#: no work. Once its runs end, ``queued()`` is new work: a failed job
#: queued again for a retry.
_running = {}
#: The calls under way that queue jobs and have yet to report them.
_queuing = set()


def reset():
    """Forgets the jobs queued so far: a forked child's are not its own.
    Called in the child after a fork, where the lock may have been held by
    a thread that is not there, so it is made anew rather than taken."""
    global _lock, _queued, _running, _queuing
    _lock = threading.Lock()
    _queued = {}
    _running = {}
    _queuing = set()


@contextlib.contextmanager
def queuing():
    """Around a call that queues jobs and then reports them. A worker can be
    handed one in between. One in this process waits for the call. For one in
    another the daemon does, if the call says with ``announce`` what it is
    about to queue."""
    done = concurrent.futures.Future()
    done.set_running_or_notify_cancel()  # Not for who waits for it to cancel.
    with _lock:
        _queuing.add(done)
    call = Announced()
    try:
        yield call
    finally:
        call.withdraw()
        with _lock:
            _queuing.discard(done)
        done.set_result(None)


class Announced:
    """Jobs that are work already, as they are about to be queued."""

    def __init__(self):
        self._jobs = []

    def announce(self, job, due=None):
        self._jobs.append((job, job._announce(due)))

    def withdraw(self):
        """Those that were not said to be queued since never were."""
        while self._jobs:
            job, waiting = self._jobs.pop()
            job._withdraw(waiting)


class _Waiting:
    """A job that waits to run: what ends its work, its trace, and whether it
    was said to be queued. Until it was, it keeps what waited ``before`` it."""

    def __init__(self, end, trace, told=True):
        self._end = end
        self.trace = trace
        self.told = told
        self.before = None

    def end(self):
        before, self.before = self.before, None
        self._end()
        if before:
            before.end()


def queuing_now():
    with _lock:
        return list(_queuing)


def forget_queuing(calls):
    with _lock:
        _queuing.difference_update(calls)


#: How long a job waits for the calls that may have queued it, in real seconds.
_QUEUING_S = 5.0


def queued_ones_reported():
    """Waits for the calls under way that queue jobs, in a thread that is
    about to start one: it is not to be recorded before it is said to be
    queued, as it would then seem to be queued once more, for ever."""
    waiting = queuing_now()
    if waiting:
        _, late = concurrent.futures.wait(waiting, timeout=_QUEUING_S)
        # Perhaps they wait for something else. No job waits for them again.
        forget_queuing(late)


def check(queue, job, id):
    """A job's queue, kind and id as strings, checked the same with or
    without Spul."""
    return _text("queue", queue), _text("kind", job), _text("id", id)


def _text(name, value):
    if isinstance(value, bool) or not isinstance(value, (str, int)):
        raise TypeError("a job's %s must be a string" % name)
    text = str(value)
    if not text:
        raise ValueError("a job's %s must not be empty" % name)
    return text


def _why(error):
    try:
        return str(error) or type(error).__name__
    except Exception:  # noqa: BLE001 - an error that cannot say what it is
        return type(error).__name__


def _is_later(due):
    return due is not None and due > time.time() * 1000.0


class Job:
    """One job: ``queued()`` once it is queued, ``with job.run():`` (or
    ``async with``) around running it, and ``cancelled()`` once it is taken
    off its queue instead."""

    def __init__(self, probe, queue, job, id):
        self._probe = probe
        self.queue, self.job, self.id = check(queue, job, id)

    def _body(self, phase, **extra):
        return dict({"kind": "job", "phase": phase, "queue": self.queue, "job": self.job, "id": self.id}, **extra)

    def _item(self, t, queued=False):
        item = {"kind": "job", "id": "%s %s" % (self.queue, self.id), "detail": self.job}
        if queued:
            item["queued"] = True
        if t is not None:
            item["trace_id"] = t.trace_id
        return item

    def _announce(self, due):
        """It is about to be queued: work from before a worker can have it.
        One for later is not work yet, and no worker has it at once."""
        if _is_later(due):
            return None
        t = _http.trace.get()
        waiting = _Waiting(self._probe.work.add(self._item(t, queued=True)), t, told=False)
        with _lock:
            waiting.before = _queued.get((self.queue, self.id))
            _queued[self.queue, self.id] = waiting
        return waiting

    def _withdraw(self, waiting):
        with _lock:
            if waiting is None or waiting.told:
                return
            # Not queued again, the job waits as it did before.
            before, waiting.before = waiting.before, None
            latest = _queued.get((self.queue, self.id))
            if latest is waiting:
                del _queued[self.queue, self.id]
                if before:
                    _queued[self.queue, self.id] = before
            else:
                while latest and latest.before is not waiting:
                    latest = latest.before
                if latest:
                    latest.before = before
        waiting.end()

    def _wait(self, waiting):
        with _lock:
            before = _queued.get((self.queue, self.id))
            _queued[self.queue, self.id] = waiting
        if before:
            before.end()

    def queued(self, due=None):
        """``due``, a ``Date.now`` value, is when the queue is to run it, if
        not at once. The daemon counts it from the record then: until it is
        due it is not work, and another process may be the one to run it."""
        t = _http.trace.get()
        key = (self.queue, self.id)
        later = _is_later(due)
        with _lock:
            waiting = _queued.get(key)
            announced = waiting is not None and not waiting.told and not later
            before = None
            if announced:
                waiting.told = True
                before, waiting.before = waiting.before, None
            running = key in _running
        if before:
            before.end()
        if not announced and not running:
            # Added outside the lock: adding work sends it to the daemon.
            # Queued again, the latest trace is the one it runs in.
            self._wait(_Waiting((lambda: None) if later else self._probe.work.add(self._item(t, queued=True)), t))
        self._probe.record(self._body("queued", **({"due_ms": due} if later else {})), t)

    def cancelled(self):
        """It was taken off its queue before it started, here or in the
        process that queued it: no run follows."""
        with _lock:
            waiting = _queued.pop((self.queue, self.id), None)
        self._probe.record(self._body("cancelled"), (waiting and waiting.trace) or _http.trace.get())
        if waiting:
            waiting.end()

    def died(self, why):
        """The process it ran in is gone, and could not say how it went."""
        self._probe.record(self._body("failed", error=why), _http.trace.get())

    def run(self):
        return _Running(self)


class _Running:
    """A job running: work, in the trace it was queued in."""

    def __init__(self, job):
        self._job = job
        self._end = None
        self._token = None
        self._trace = None

    def __enter__(self):
        job = self._job
        key = (job.queue, job.id)
        with _lock:
            waiting = _queued.pop(key, None)
            _running[key] = _running.get(key, 0) + 1
        self._trace = waiting.trace if waiting else _http.trace.get()
        # The running job is work before the queued one ends, so the
        # service is never idle in between.
        self._end = job._probe.work.add(job._item(self._trace))
        if waiting:
            waiting.end()
        job._probe.record(job._body("started"), self._trace)
        self._token = _http.trace.set(self._trace)
        return self

    def __exit__(self, kind, error, tb):
        job = self._job
        try:
            _http.trace.reset(self._token)
        except ValueError:
            pass
        key = (job.queue, job.id)
        with _lock:
            left = _running.get(key, 1) - 1
            if left > 0:
                _running[key] = left
            else:
                _running.pop(key, None)
        if error is None:
            job._probe.record(job._body("finished"), self._trace)
        else:
            job._probe.record(job._body("failed", error=_why(error)), self._trace)
        self._end()
        return False

    async def __aenter__(self):
        return self.__enter__()

    async def __aexit__(self, kind, error, tb):
        return self.__exit__(kind, error, tb)


class IdleJob:
    """The job API with no daemon: it only runs the job."""

    def queued(self, due=None):
        pass

    def cancelled(self):
        pass

    def run(self):
        return _Idle()


class _Idle:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return False
