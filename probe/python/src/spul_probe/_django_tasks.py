"""Django's tasks, kept in the database and run by a worker of their own
(``django_tasks_db``, ``manage.py db_worker``).

A task is a job, queued once the transaction that queued it commits. Its
row carries the trace on to the worker, in the JSON that holds its
arguments, where the worker reads only those. The record of a task for
later says when it falls due.

The worker looks for tasks on real time. The queries it does that with, and
those that keep how a task went, are its own: they are neither work nor recorded.
"""

import contextlib
import contextvars
import functools

from . import _db, _http, _jobs
from ._imports import after_import

#: The key of the trace in a task's row.
_TRACE = "spul_traceparent"


def instrument(probe):
    after_import("django_tasks_db.backend", lambda module: _instrument_backend(probe, module.DatabaseBackend))
    after_import("django_tasks_db.models", lambda module: _instrument_model(probe, module.DBTaskResult))
    after_import("django_tasks_db.management.commands.db_worker", lambda module: _instrument_worker(probe, module.Worker))


def _instrument_backend(probe, Backend):
    enqueue = Backend.enqueue
    aenqueue = Backend.aenqueue

    def job(result):
        task = result.task
        due = task.run_after.timestamp() * 1000.0 if task.run_after is not None else None
        return _jobs.Job(probe, task.queue_name, task.name, str(result.id)), due

    def queued(result):
        it, due = job(result)
        it.queued(due)

    def announce(result, call):
        call.announce(*job(result))

    def once_committed(result):
        from django.db import router

        from django_tasks_db.models import DBTaskResult

        _db.once_committed(functools.partial(queued, result), django=router.db_for_write(DBTaskResult), announce=functools.partial(announce, result))

    def enqueue_(self, task, args, kwargs):
        with _enqueuing():
            result = enqueue(self, task, args, kwargs)
            once_committed(result)
        return result

    async def aenqueue_(self, task, args, kwargs):
        from asgiref.sync import sync_to_async

        with _enqueuing():
            result = await aenqueue(self, task, args, kwargs)
            # In the thread that queued it, which may have a transaction open.
            await sync_to_async(once_committed, thread_sensitive=True)(result)
        return result

    Backend.enqueue = enqueue_
    Backend.aenqueue = aenqueue_


#: The call that queues a task, whose row is its queue's.
_call = contextvars.ContextVar("spul_django_tasks_call", default=None)


@contextlib.contextmanager
def _enqueuing():
    with _jobs.queuing() as call:
        token = _call.set(call)
        try:
            yield
        finally:
            _call.reset(token)


def _announce(probe, result, using):
    """Outside a transaction a worker can have the task as soon as its row is
    there. In one, it is announced as that commits."""
    from django.db import router, transaction

    call = _call.get()
    connection = transaction.get_connection(using or router.db_for_write(type(result), instance=result))
    if call is not None and not connection.in_atomic_block:
        after = result.task.run_after  # Its row has a time even if it is for now.
        due = after.timestamp() * 1000.0 if after is not None else None
        call.announce(_jobs.Job(probe, result.queue_name, _name(result), str(result.id)), due)


def _instrument_model(probe, Result):
    save = Result.save
    set_failed = Result.set_failed
    set_successful = Result.set_successful

    def save_(self, *args, **kwargs):
        t = _http.trace.get()
        if self._state.adding:
            if t is not None:
                self.args_kwargs = {**self.args_kwargs, _TRACE: t.header}
            try:
                _announce(probe, self, kwargs.get("using"))
            except Exception:  # noqa: BLE001 - reporting a task never breaks the application
                pass
        return save(self, *args, **kwargs)

    def set_failed_(self, error):
        self._spul_error = error
        with _db.its_own():
            return set_failed(self, error)

    def set_successful_(self, value):
        with _db.its_own():
            return set_successful(self, value)

    Result.save = save_
    Result.set_successful = set_successful_
    Result.set_failed = set_failed_


def _name(result):
    """The task's name, or, of one that cannot be loaded, what its row calls
    it: the worker is to find that out for itself, and mark it failed."""
    try:
        return result.task_name
    except Exception:  # noqa: BLE001
        return result.task_path.rsplit(".", 1)[-1]


def _instrument_worker(probe, Worker):
    run = Worker.run
    run_task = Worker.run_task

    def run_(self):
        with _db.its_own():
            return run(self)

    def run_task_(self, result):
        t = _http.parse_traceparent(result.args_kwargs.get(_TRACE))
        token = _http.trace.set(t)
        try:
            with _db.its_own(False):
                running = _jobs.Job(probe, result.queue_name, _name(result), str(result.id)).run()
                running.__enter__()
                error = None
                try:
                    run_task(self, result)
                    # The worker catches what the task raises, and says so in its row.
                    error = getattr(result, "_spul_error", None)
                except BaseException as e:
                    error = e
                    raise
                finally:
                    running.__exit__(type(error) if error else None, error, None)
        finally:
            _http.trace.reset(token)

    Worker.run = run_
    Worker.run_task = run_task_
