"""Celery's tasks, kept on a broker and run by a worker of their own
(``celery worker``).

A task is a job, queued once the broker has its message. The message carries
the trace on to the worker, and the name of its queue, in headers that the
probe takes out again before the task sees them. The record of a task with an
``eta`` or a ``countdown``, or of one to be tried again, says when it falls
due.

The worker takes such a task from the broker at once and holds it in a timer
until then. That timer is the worker's own: its heartbeats, its look for
messages and its time limits are on it too, so it keeps real time. The probe
holds the tasks instead, and hands them back when the clock gets there.

Celery runs tasks in processes that the worker forks, each with a clock of its
own that ``clock.advance`` may reach a moment later. So the worker sends along
what its clock said, and the task waits for that.
"""

import collections
import contextvars
import functools
import heapq
import itertools
import os
import sys
import threading
from datetime import datetime

from . import _clock, _http, _jobs
from ._imports import after_import

#: The trace in a message's headers.
_TRACE = "spul_traceparent"
#: The name of its queue there, which a worker cannot always tell.
_QUEUE = "spul_queue"
#: What the worker's clock said when it handed the task on.
_NOW = "spul_now"

#: The run of the task that this thread is in.
_run = contextvars.ContextVar("spul_celery_run", default=None)

#: Why ``Task.retry`` tries a task again, while it does.
_retrying = contextvars.ContextVar("spul_celery_retrying", default=None)

#: The process of the worker, whose forks run its tasks.
_worker_pid = None

#: What a task ends with when the process it ran in does.
_DIED = ("SystemExit", "Terminated", "TimeLimitExceeded", "WorkerLostError")


def instrument(probe):
    after_import("celery.app.amqp", lambda module: _instrument_sender(probe, module.AMQP))
    after_import("celery.app.task", lambda module: _instrument_retry(module.Task))
    after_import("celery.app.trace", lambda module: _instrument_tracer(probe, module))
    after_import("celery.worker.request", lambda module: _instrument_request(probe, module))
    after_import("celery.worker.strategy", _instrument_strategy)
    after_import("celery.worker.consumer.consumer", lambda module: _instrument_consumer(probe, module.Consumer))


def _job(probe, headers, queue=None):
    """The job that a message with these headers is, or ``None`` for one the
    probe cannot tell."""
    id, name = headers.get("id"), headers.get("task")
    if not id or not name:
        return None
    if queue is None:
        queue = headers.get(_QUEUE) or (headers.get("delivery_info") or {}).get("routing_key") or "celery"
    return _jobs.Job(probe, str(queue), str(name), str(id))


def _report(probe, step, headers):
    """Records that a job was queued again or cancelled, in the trace it was
    queued in. Reporting a job never breaks the worker."""
    try:
        job = _job(probe, headers)
        if job is None:
            return
        token = _http.trace.set(_http.parse_traceparent(headers.get(_TRACE)))
        try:
            step(job)
        finally:
            _http.trace.reset(token)
    except Exception:  # noqa: BLE001
        pass


# -- queueing ---------------------------------------------------------------


def _due(app, eta):
    if not eta:
        return None
    at = datetime.fromisoformat(eta) if isinstance(eta, str) else eta
    if at.tzinfo is None:
        at = at.replace(tzinfo=app.timezone)
    return at.timestamp() * 1000.0


def _instrument_sender(probe, AMQP):
    create_task_sender = AMQP._create_task_sender

    def _create_task_sender(self):
        send_task_message = create_task_sender(self)

        @functools.wraps(send_task_message)
        def send(producer, name, message, exchange=None, routing_key=None, queue=None, **kwargs):
            headers = message[0]
            if "id" not in headers:
                probe.escaped("celery", "messages of its first protocol, which the probe does not follow")
                return send_task_message(producer, name, message, exchange, routing_key, queue, **kwargs)
            if queue is not None:
                named = queue if isinstance(queue, str) else queue.name
            elif exchange is None:
                named = self.default_queue.name
            else:
                named = routing_key or exchange if isinstance(exchange, str) else exchange.name
            t = _http.trace.get()
            # One tried again was given those of its last run.
            more = {k: v for k, v in (kwargs.pop("headers", None) or {}).items() if k not in (_TRACE, _QUEUE, _NOW)}
            more[_QUEUE] = named
            if t is not None:
                more[_TRACE] = t.header
            with _jobs.queuing() as call:
                try:
                    job, due = _job(probe, headers, named), _due(self.app, headers.get("eta"))
                    call.announce(job, due)
                except Exception:  # noqa: BLE001 - a job the probe cannot tell of is queued all the same
                    job = None
                sent = send_task_message(producer, name, message, exchange, routing_key, queue, headers=more, **kwargs)
                try:
                    run = _run.get()
                    if run is not None and run.id == headers["id"]:
                        # It is over, before the same task is queued again.
                        run.over(_retrying.get())
                    if job is not None:
                        job.queued(due)
                except Exception:  # noqa: BLE001 - it is queued, whatever becomes of the report
                    pass
            return sent

        return send

    AMQP._create_task_sender = _create_task_sender


def _instrument_retry(Task):
    retry = Task.retry

    @functools.wraps(retry)
    def retry_(self, args=None, kwargs=None, exc=None, *more, **options):
        token = _retrying.set(exc or sys.exc_info()[1] or RuntimeError("the task asked to be tried again"))
        try:
            return retry(self, args, kwargs, exc, *more, **options)
        finally:
            _retrying.reset(token)

    Task.retry = retry_


# -- running ----------------------------------------------------------------


class _Run:
    """One run of a task."""

    def __init__(self, probe, job):
        self.id = job.id
        self._probe = probe
        self._rest = None
        self._running = job.run()
        self._running.__enter__()

    def over(self, error):
        """Its record ends here, but what it does until it returns is work."""
        if self._running is not None:
            self._rest = self._probe.work.add({"kind": "other", "id": "celery task " + self.id})
            self._finish(error)

    def _finish(self, error):
        running, self._running = self._running, None
        if running is not None:
            running.__exit__(type(error) if error is not None else None, error, None)

    def end(self, error):
        self._finish(error)
        rest, self._rest = self._rest, None
        if rest is not None:
            rest()


def _instrument_tracer(probe, module):
    build_tracer = module.build_tracer

    @functools.wraps(build_tracer)
    def build_tracer_(name, task, *args, **kwargs):
        trace = build_tracer(name, task, *args, **kwargs)
        if kwargs.get("eager"):
            return trace  # Called where it is, not queued.

        @functools.wraps(trace)
        def trace_(uuid, args, kwargs, request=None):
            if not isinstance(request, dict):
                return trace(uuid, args, kwargs, request)
            _jobs.queued_ones_reported()
            _reach(probe.clock, request.get(_NOW))
            job = None
            try:
                job = _job(probe, {**request, "id": uuid, "task": name})
            except Exception:  # noqa: BLE001 - reporting a job never stops it
                pass
            traced = _http.trace.set(_http.parse_traceparent(request.get(_TRACE)))
            request = {k: v for k, v in request.items() if k not in (_TRACE, _QUEUE, _NOW)}
            if job is None:
                try:
                    return trace(uuid, args, kwargs, request)
                finally:
                    _http.trace.reset(traced)
            run = _Run(probe, job)
            running = _run.set(run)
            error = None
            try:
                result = trace(uuid, args, kwargs, request)
                error = _error(result)
                return result
            except BaseException as e:
                error = e
                raise
            finally:
                _run.reset(running)
                # The worker says how a process went that it, or the task, ends.
                if not (isinstance(error, SystemExit) and _worker_pid not in (None, os.getpid())):
                    run.end(error)
                _http.trace.reset(traced)

        return trace_

    module.build_tracer = build_tracer_


def _error(result):
    """What a run failed with, by what Celery says of it."""
    info = getattr(result, "info", None)
    if info is None or info.state == "IGNORED":
        return None
    error = info.retval
    if info.state == "RETRY":
        error = getattr(error, "exc", None) or error
    return error if isinstance(error, BaseException) else RuntimeError(str(error))


#: How long a task waits for its own process's clock, in real seconds.
_REACH_S = 5.0


def _reach(clock, now):
    """Waits until the clock is where the worker's was."""
    if clock is None or now is None:
        return
    end = _clock._real_monotonic() + _REACH_S
    while clock.now < now and _clock._real_monotonic() < end:
        _clock._real_sleep(0.001)


# -- the worker -------------------------------------------------------------


def _instrument_request(probe, module):
    Request = module.Request
    create_request_cls = module.create_request_cls
    announce_revoked = Request._announce_revoked
    reject = Request.reject
    on_timeout = Request.on_timeout
    on_failure = Request.on_failure

    def create_request_cls_(*args, **kwargs):
        cls = create_request_cls(*args, **kwargs)
        execute_using_pool = cls.execute_using_pool

        def execute_using_pool_(self, *args, **kwargs):
            if probe.clock is not None:
                self._request_dict[_NOW] = probe.clock.now
            return execute_using_pool(self, *args, **kwargs)

        cls.execute_using_pool = execute_using_pool_
        return cls

    def died(self, error):
        """The process that ran it is gone, and could not say so."""
        if not self.__dict__.get("_spul_died"):
            self.__dict__["_spul_died"] = True
            _report(probe, lambda job: job.died(error), self._request_dict)

    def _announce_revoked(self, reason, terminated, signum, expired):
        announce_revoked(self, reason, terminated, signum, expired)
        if not terminated:
            _report(probe, lambda job: job.cancelled(), self._request_dict)

    def reject_(self, requeue=False):
        rejects = not self.acknowledged
        reject(self, requeue)
        if rejects and requeue:
            _report(probe, lambda job: job.queued(), self._request_dict)
        elif rejects and self.time_start is None:
            _report(probe, lambda job: job.cancelled(), self._request_dict)

    def on_timeout_(self, soft, timeout):
        if not soft:
            died(self, "TimeLimitExceeded(%s)" % (timeout,))
        return on_timeout(self, soft, timeout)

    def on_failure_(self, exc_info, *args, **kwargs):
        error = exc_info.exception
        error = getattr(error, "exc", error)  # In billiard's wrapping.
        name = type(error).__name__
        if name in _DIED:
            died(self, "terminated" if self._already_revoked or name == "Terminated" else _why(error))
        return on_failure(self, exc_info, *args, **kwargs)

    module.create_request_cls = create_request_cls_
    Request._announce_revoked = _announce_revoked
    Request.reject = reject_
    Request.on_timeout = on_timeout_
    Request.on_failure = on_failure_


def _why(error):
    if type(error).__name__ == "TimeLimitExceeded":
        return "TimeLimitExceeded(%s)" % (error.args[0] if error.args else "",)
    return str(error) or type(error).__name__


def _instrument_strategy(module):
    to_timestamp = module.to_timestamp

    def to_timestamp_(*args, **kwargs):
        """When a task is due on the worker's own timer. That is 0 for one that
        the real clock has passed, which the worker takes for no time at all."""
        return to_timestamp(*args, **kwargs) or 1e-9

    module.to_timestamp = to_timestamp_


def _instrument_consumer(probe, Consumer):
    init = Consumer.__init__
    on_unknown_task = Consumer.on_unknown_task
    on_invalid_task = Consumer.on_invalid_task
    on_decode_error = Consumer.on_decode_error

    @functools.wraps(init)
    def init_(self, *args, **kwargs):
        global _worker_pid
        _worker_pid = os.getpid()
        init(self, *args, **kwargs)
        if probe.clock is not None and self.timer is not None:
            self.timer = _OnClock(probe.clock, self)

    def dropped(self, message):
        # The worker cannot run it, and it is not left for another.
        _report(probe, lambda job: job.cancelled(), message.headers or {})

    def on_unknown_task_(self, body, message, exc):
        on_unknown_task(self, body, message, exc)
        dropped(self, message)

    def on_invalid_task_(self, body, message, exc):
        on_invalid_task(self, body, message, exc)
        dropped(self, message)

    def on_decode_error_(self, message, exc):
        on_decode_error(self, message, exc)
        dropped(self, message)

    Consumer.__init__ = init_
    Consumer.on_decode_error = on_decode_error_
    Consumer.on_unknown_task = on_unknown_task_
    Consumer.on_invalid_task = on_invalid_task_


_Held = collections.namedtuple("_Held", ("eta", "priority", "entry"))


class _OnClock:
    """The worker's timer, but for the tasks it holds until they are due,
    which are due by the virtual clock."""

    def __init__(self, clock, consumer):
        self._spul_clock = clock
        self._spul_hub = getattr(consumer, "hub", None)
        self._spul_timer = consumer.timer
        self._spul_held = []  # heap of (due, seq, entry, priority)
        self._spul_seq = itertools.count()
        self._spul_lock = threading.Lock()
        self._spul_pid = os.getpid()
        self._spul_turns = 0
        if self._spul_hub is not None:
            # Wakes the hub, which only later versions can do by themselves.
            self._spul_reader, self._spul_writer = os.pipe()
        clock.moved.append(self._spul_moved)

    def __getattr__(self, name):
        return getattr(self._spul_timer, name)

    def __len__(self):
        return len(self._spul_timer)

    def __bool__(self):
        return True

    def call_at(self, eta, fun, args=(), kwargs=None, priority=0):
        request = args[0] if args else None
        at = getattr(request, "eta", None)
        if at is None or self._spul_clock.released:
            return self._spul_timer.call_at(eta, fun, args, kwargs, priority)
        due = at.timestamp() * 1000.0
        entry = self._spul_timer.Entry(fun, args, kwargs)
        if self._spul_hub is not None and self._spul_reader not in self._spul_hub.readers:
            # Not yet, or not since the worker lost its broker.
            self._spul_hub.add_reader(self._spul_reader, self._spul_turned)
        with self._spul_lock:
            heapq.heappush(self._spul_held, (due, next(self._spul_seq), entry, priority))
        self._spul_give_back()  # It may be due, by now if not before.
        return entry

    def clear(self):
        """The worker lost its broker, which will give it the tasks again."""
        with self._spul_lock:
            self._spul_held.clear()
        self._spul_timer.clear()

    @property
    def schedule(self):
        return self

    @property
    def queue(self):
        """What it holds, which Celery tells who asks for the tasks scheduled."""
        with self._spul_lock:
            held = sorted(one for one in self._spul_held if not one[2].canceled)
        return self._spul_timer.queue + [_Held(due / 1000.0, priority, entry) for due, _, entry, priority in held]

    def _spul_moved(self):
        """The clock has moved: tasks may have fallen due. Called in the
        probe's own thread, while the timer is for the hub's."""
        if os.getpid() != self._spul_pid:
            return  # A process forked from the worker, which holds none.
        with self._spul_lock:
            if not self._spul_due():
                return
            self._spul_turns = 2
        if self._spul_hub is None:
            self._spul_give_back()
        else:
            os.write(self._spul_writer, b".")

    def _spul_turned(self):
        """The hub has read what was there for it. A task revoked before the
        clock moved is not to run, so the tasks are given back only once the
        hub has looked at its broker again."""
        os.read(self._spul_reader, 1)
        with self._spul_lock:
            self._spul_turns -= 1
            again = self._spul_turns > 0
        if again:
            os.write(self._spul_writer, b".")
        else:
            self._spul_give_back()

    def _spul_due(self):
        """Whether it holds one that is due. Once the clock runs on by itself
        the worker's timer can have them all."""
        return bool(self._spul_held) and (self._spul_clock.released or self._spul_held[0][0] <= self._spul_clock.now)

    def _spul_give_back(self):
        while True:
            with self._spul_lock:
                if not self._spul_due():
                    return
                due, _, entry, priority = heapq.heappop(self._spul_held)
            if not entry.canceled:
                self._spul_timer.enter_after(max(0.0, (due - self._spul_clock.now) / 1000.0), entry, priority)
