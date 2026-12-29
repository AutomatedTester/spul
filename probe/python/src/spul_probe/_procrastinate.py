"""Procrastinate's jobs, kept in Postgres and run by a worker of their own
(``procrastinate worker``).

A job is queued once the transaction that defers it commits. Its row carries
the trace on to the worker, among its arguments, where a worker with the
probe does not see it. The record of a job for later, or of one that failed and is to be
tried again, says when it falls due.

The worker looks for jobs on real time, and its queries for that are its own:
they are neither work nor recorded. Whether a job is due is up to the
database, whose clock is always the real one, so under the virtual clock the
worker asks it with the clock's time in place of ``now()``. A periodic job is
deferred when the clock passes its time.
"""

import asyncio
import contextlib
import contextvars
import copy
import functools
import re
import threading
import time

from . import _clock, _db, _http, _jobs
from ._imports import after_import

#: The key of the trace in a job's row.
_TRACE = "spul_traceparent"

#: The run of the job that a task of the worker's is for.
_run = contextvars.ContextVar("spul_procrastinate_run", default=None)

#: Has the worker look for jobs at once, in the task that queues its periodic
#: ones.
_look = contextvars.ContextVar("spul_procrastinate_look", default=None)

#: Whether ``JobManager.retry_job`` is what tries a job again.
_retrying = contextvars.ContextVar("spul_procrastinate_retrying", default=False)


async def _queued_ones_reported():
    """The worker can be given a job that this process queued before the call
    that queued it is back. Its start is not to be recorded before it is said
    to be queued, as it would then seem to be queued once more, for ever."""
    waiting = _jobs.queuing_now()
    if not waiting:
        return
    # In real time, as all of the worker's own is.
    _, late = await asyncio.wait([asyncio.wrap_future(done) for done in waiting], timeout=_QUEUING_S)
    if late:
        # Perhaps it waits for another transaction. No job waits for it again.
        _jobs.forget_queuing(waiting)


#: How long that may take, in real seconds.
_QUEUING_S = 5.0


def instrument(probe):
    after_import("procrastinate.periodic", lambda module: _instrument_periodic(probe, module))
    after_import("procrastinate.jobs", lambda module: _instrument_job(module.Job))
    after_import("procrastinate.manager", lambda module: _instrument_manager(probe, module.JobManager))
    after_import("procrastinate.contrib.django.django_connector", _instrument_django_connector)
    after_import("procrastinate.worker", lambda module: _instrument_worker(probe, module.Worker))


def _instrument_job(Job):
    from_row = Job.from_row.__func__

    def from_row_(cls, row):
        args = row.get("args")
        if not isinstance(args, dict) or _TRACE not in args:
            return from_row(cls, row)
        args = dict(args)
        t = _http.parse_traceparent(args.pop(_TRACE))
        job = from_row(cls, {**row, "args": args})
        # Not one of the job's fields, which do not change.
        object.__setattr__(job, "_spul_trace", t)
        return job

    Job.from_row = classmethod(from_row_)


def _ms(due):
    return due.timestamp() * 1000.0 if due is not None else None


def _queued(probe, queue, task_name, id, due):
    """Reporting a job never breaks the application, which has queued it."""
    try:
        _jobs.Job(probe, queue, task_name, str(id)).queued(_ms(due))
    except Exception:  # noqa: BLE001
        pass


def _announce(probe, call, queue, task_name, id, due):
    """The same, of one that is about to be queued."""
    try:
        call.announce(_jobs.Job(probe, queue, task_name, str(id)), _ms(due))
    except Exception:  # noqa: BLE001
        pass


#: While jobs are being queued on a connection of Procrastinate's own, or of
#: Django's outside a transaction: their commit is part of the call.
_own_commit = contextvars.ContextVar("spul_procrastinate_own_commit", default=None)


@contextlib.contextmanager
def _announced(probe, call, jobs, own):
    """Around the statement that queues ``jobs``, whose ids are known once it
    is answered. ``own`` is whether its commit comes before the call ends."""

    def told(result):
        ids = {result.fname(i): i for i in range(result.nfields)}
        if _own_commit.get() and b"id" in ids and result.ntuples == len(jobs):
            for row, job in enumerate(jobs):
                id = result.get_value(row, ids[b"id"])
                if id is not None:
                    _announce(probe, call, job.queue, job.task_name, int(id), job.scheduled_at)

    token, committing = _db.new_ids.set(told), _own_commit.set(own)
    try:
        yield
    finally:
        _db.new_ids.reset(token)
        _own_commit.reset(committing)


def _instrument_django_connector(module):
    """Outside a transaction a worker can have a job before its id is known
    here, so it is queued in one."""
    Connector = module.DjangoConnector
    #: Makes the database's errors the ones Procrastinate raises.
    wrap_exceptions = getattr(module, "wrap_exceptions", contextlib.nullcontext)

    def in_transaction(name):
        execute = getattr(Connector, name)

        @functools.wraps(execute)
        def execute_(self, *args, **kwargs):
            if _db.new_ids.get() is None:
                return execute(self, *args, **kwargs)
            from django.db import transaction

            with wrap_exceptions():
                connection = self.connection
                if connection.in_atomic_block or not connection.get_autocommit():
                    return execute(self, *args, **kwargs)
                token = _own_commit.set(True)
                try:
                    with transaction.atomic(using=connection.alias):
                        return execute(self, *args, **kwargs)
                finally:
                    _own_commit.reset(token)

        setattr(Connector, name, execute_)

    in_transaction("execute_query_one")
    in_transaction("execute_query_all")


def _instrument_manager(probe, Manager):
    if not hasattr(Manager, "batch_defer_jobs"):
        probe.escaped("procrastinate", "a version before 3.2, whose jobs the probe does not see")
        return
    batch_defer_jobs = Manager.batch_defer_jobs
    batch_defer_jobs_async = Manager.batch_defer_jobs_async
    defer_jobs_query_kwargs = Manager._defer_jobs_query_kwargs
    defer_periodic_job = Manager.defer_periodic_job
    fetch_job = Manager.fetch_job
    retry_job = Manager.retry_job
    retry_job_by_id = Manager.retry_job_by_id
    retry_job_by_id_async = Manager.retry_job_by_id_async
    cancel_job_by_id = Manager.cancel_job_by_id
    cancel_job_by_id_async = Manager.cancel_job_by_id_async

    def report(jobs):
        for job in jobs:
            _queued(probe, job.queue, job.task_name, job.id, job.scheduled_at)

    def connection(jobs, connection=None):
        """The application's own, which 3.8 and later queue jobs on."""
        return connection

    def announce(jobs, call):
        for job in jobs:
            _announce(probe, call, job.queue, job.task_name, job.id, job.scheduled_at)

    def announce_again(call, job, retry_at, priority=None, queue=None, *args, **kwargs):
        """``job`` is about to be tried again, perhaps from another queue."""
        _announce(probe, call, queue or job.queue, job.task_name, job.id, retry_at)

    def own_commit(self, connection):
        return connection is None and _django(self) is None

    async def once_committed_async(self, report, connection=None, announce=None):
        django = _django(self)
        done = functools.partial(_db.once_committed, report, connection, django, announce)
        if django is None:
            done()
        else:
            from asgiref.sync import sync_to_async

            # In the thread that queued it, which may have a transaction open.
            await sync_to_async(done, thread_sensitive=True)()

    @functools.wraps(batch_defer_jobs)
    def batch_defer_jobs_(self, jobs, *args, **kwargs):
        on = connection(jobs, *args, **kwargs)
        with _jobs.queuing() as call:
            with _announced(probe, call, jobs, own_commit(self, on)):
                queued = batch_defer_jobs(self, jobs, *args, **kwargs)
            _db.once_committed(functools.partial(report, queued), on, _django(self), functools.partial(announce, queued))
        return queued

    @functools.wraps(batch_defer_jobs_async)
    async def batch_defer_jobs_async_(self, jobs, *args, **kwargs):
        on = connection(jobs, *args, **kwargs)
        with _jobs.queuing() as call:
            with _announced(probe, call, jobs, own_commit(self, on)):
                queued = await batch_defer_jobs_async(self, jobs, *args, **kwargs)
            await once_committed_async(self, functools.partial(report, queued), on, functools.partial(announce, queued))
        return queued

    def _defer_jobs_query_kwargs(self, jobs):
        t = _http.trace.get()
        if t is not None:
            jobs = [job.evolve(task_kwargs={**job.task_kwargs, _TRACE: t.header}) for job in jobs]
        return defer_jobs_query_kwargs(self, jobs)

    @functools.wraps(defer_periodic_job)
    async def defer_periodic_job_(self, job, *args, **kwargs):
        with _jobs.queuing() as call:
            with _announced(probe, call, [job], own_commit(self, None)):
                id = await defer_periodic_job(self, job, *args, **kwargs)
            if id is not None:  # Not another worker's already.
                report([job.evolve(id=id)])
        look = _look.get()
        if id is not None and look is not None and probe.clock is not None:
            # The database tells the worker only once it listens, and a
            # worker may be told not to: it would look seconds from now.
            look()
        return id

    @functools.wraps(fetch_job)
    async def fetch_job_(self, *args, **kwargs):
        if probe.clock is not None:
            self = copy.copy(self)
            self.connector = _OnClock(probe, self.connector)
        job = await fetch_job(self, *args, **kwargs)
        if job is not None:
            # Here, as a job that is given out can be aborted.
            await _queued_ones_reported()
        return job

    @functools.wraps(retry_job)
    async def retry_job_(self, job, retry_at=None, *args, **kwargs):
        run = _run.get()
        with _jobs.queuing() as call:
            if own_commit(self, None):
                announce_again(call, job, retry_at, *args, **kwargs)
            with _db.its_own(run is not None):
                token = _retrying.set(True)
                try:
                    await retry_job(self, job, retry_at, *args, **kwargs)
                finally:
                    _retrying.reset(token)
            if run is not None and run.job.id == job.id:
                # This try is over, before the next one is queued.
                run.end()
            await again_async(self, job.id, retry_at)

    def again(jobs, retry_at):
        """A job tried again is queued, unless it was to be aborted or another
        with its lock is queued already: then it has failed for good."""
        for job in jobs:
            if job.status != "failed":
                _queued(probe, job.queue, job.task_name, job.id, retry_at)

    async def again_async(self, id, retry_at):
        with _db.its_own():
            jobs = list(await self.list_jobs_async(id=id))
        await once_committed_async(self, functools.partial(again, jobs, retry_at))

    @functools.wraps(retry_job_by_id)
    def retry_job_by_id_(self, job_id, retry_at, *args, **kwargs):
        with _jobs.queuing() as call:
            for job in (find(self, job_id, None) or []) if own_commit(self, None) else []:
                announce_again(call, job, retry_at, *args, **kwargs)
            retry_job_by_id(self, job_id, retry_at, *args, **kwargs)
            with _db.its_own():
                jobs = list(self.list_jobs(id=job_id))
            _db.once_committed(functools.partial(again, jobs, retry_at), django=_django(self))

    @functools.wraps(retry_job_by_id_async)
    async def retry_job_by_id_async_(self, job_id, retry_at, *args, **kwargs):
        with _jobs.queuing() as call:
            if own_commit(self, None) and not _retrying.get():
                for job in await find_async(self, job_id, None) or []:
                    announce_again(call, job, retry_at, *args, **kwargs)
            await retry_job_by_id_async(self, job_id, retry_at, *args, **kwargs)
            if not _retrying.get():
                await again_async(self, job_id, retry_at)

    def is_cancelled(before, after, delete_job):
        """Whether a job was taken off its queue: one that runs, or has run
        since, was only asked to stop. Not if the database would not say."""
        if after is None:
            return False
        if not after:
            return delete_job and before.status == "todo"
        return after[0].status == "cancelled"

    def cancelled(job):
        """In the trace it was queued in, if any, whoever cancels it."""
        token = _http.trace.set(getattr(job, "_spul_trace", None))
        try:
            _jobs.Job(probe, job.queue, job.task_name, str(job.id)).cancelled()
        except Exception:  # noqa: BLE001 - reporting a job never breaks the application
            pass
        finally:
            _http.trace.reset(token)

    def find(self, id, connection):
        """The job, if there is one, as its row has it, or None if that
        cannot be told. Asked where the application cancels it, which may be
        in its transaction: in a savepoint, so as not to break that."""
        django = _django(self)
        try:
            with _db.its_own():
                if django is not None:
                    from django.db import transaction

                    with transaction.atomic(using=django):
                        return list(self.list_jobs(id=id))
                if connection is None:
                    return list(self.list_jobs(id=id))
                if getattr(connection, "_pipeline", None) is not None:
                    return None  # It would be told of the application's errors.
                with getattr(connection, "transaction", contextlib.nullcontext)():
                    return list(_on(self, connection).list_jobs(id=id))
        except Exception:  # noqa: BLE001
            return None

    async def find_async(self, id, connection):
        if _django(self) is not None:
            from asgiref.sync import sync_to_async

            return await sync_to_async(find, thread_sensitive=True)(self, id, connection)
        try:
            with _db.its_own():
                if connection is None:
                    return list(await self.list_jobs_async(id=id))
                if getattr(connection, "_pipeline", None) is not None:
                    return None
                async with getattr(connection, "transaction", contextlib.nullcontext)():
                    return list(await _on(self, connection).list_jobs_async(id=id))
        except Exception:  # noqa: BLE001
            return None

    @functools.wraps(cancel_job_by_id)
    def cancel_job_by_id_(self, job_id, abort=False, delete_job=False, *own, **kwargs):
        # The application's own, which 3.10 and later cancel jobs on.
        on = own[0] if own else kwargs.get("connection")
        before = find(self, job_id, on)  # Before, as it may be deleted.
        done = cancel_job_by_id(self, job_id, abort, delete_job, *own, **kwargs)
        if done and before and (not abort or is_cancelled(before[0], find(self, job_id, on), delete_job)):
            _db.once_committed(functools.partial(cancelled, before[0]), on, _django(self))
        return done

    @functools.wraps(cancel_job_by_id_async)
    async def cancel_job_by_id_async_(self, job_id, abort=False, delete_job=False, *own, **kwargs):
        # The application's own, which 3.10 and later cancel jobs on.
        on = own[0] if own else kwargs.get("connection")
        before = await find_async(self, job_id, on)
        done = await cancel_job_by_id_async(self, job_id, abort, delete_job, *own, **kwargs)
        if done and before and (not abort or is_cancelled(before[0], await find_async(self, job_id, on), delete_job)):
            await once_committed_async(self, functools.partial(cancelled, before[0]), on)
        return done

    Manager.cancel_job_by_id = cancel_job_by_id_
    Manager.cancel_job_by_id_async = cancel_job_by_id_async_
    Manager.batch_defer_jobs = batch_defer_jobs_
    Manager.batch_defer_jobs_async = batch_defer_jobs_async_
    Manager._defer_jobs_query_kwargs = _defer_jobs_query_kwargs
    Manager.defer_periodic_job = defer_periodic_job_
    Manager.fetch_job = fetch_job_
    Manager.retry_job = retry_job_
    Manager.retry_job_by_id = retry_job_by_id_
    Manager.retry_job_by_id_async = retry_job_by_id_async_


def _django(manager):
    """The alias of the Django connection that ``manager`` queues jobs on, if
    it does: the application's own, and perhaps in a transaction."""
    connector = manager.connector
    if type(connector).__module__.startswith("procrastinate.contrib.django."):
        return getattr(connector, "alias", "default")
    return None


def _on(manager, connection):
    """``manager``, asking on ``connection`` if the application gave one."""
    if connection is None:
        return manager
    manager = copy.copy(manager)
    manager.connector = _OnConnection(manager.connector, connection)
    return manager


class _OnConnection:
    """A connector that asks on the application's own connection."""

    def __init__(self, connector, connection):
        self._connector = connector
        self._connection = connection

    def get_sync_connector(self):
        return self

    def execute_query_all(self, query, **arguments):
        connector = self._connector.get_sync_connector()
        return connector.execute_query_all_with_connection(self._connection, query, **arguments)

    async def execute_query_all_async(self, query, **arguments):
        return await self._connector.execute_query_all_async_with_connection(self._connection, query, **arguments)


#: The function that finds a job that is due.
_FETCH = re.compile(r"\b(procrastinate_fetch_job\w*)\(")


class _OnClock:
    """A connector that finds the jobs that are due by the virtual clock. The
    function that finds them reads the database's clock, so each connection
    has a copy of it for itself, which reads the time it is told."""

    def __init__(self, probe, connector):
        self._probe = probe
        self._connector = connector

    async def execute_query_one_async(self, query, **arguments):
        name = _FETCH.search(query)
        if name is None or not hasattr(self._connector, "_get_cursor"):
            self._probe.escaped("procrastinate", "finds the jobs that are due by the database's clock")
            return await self._connector.execute_query_one_async(query, **arguments)
        import psycopg
        from procrastinate.psycopg_connector import wrap_exceptions

        name = name.group(1)
        now = str(self._probe.clock.now / 1000.0)
        arguments = self._connector._wrap_json(arguments)
        async with wrap_exceptions(), self._connector._get_cursor() as cursor:
            connection = cursor.connection
            async with connection.transaction():
                await cursor.execute(
                    "SELECT set_config('spul.now', to_timestamp(%s::float8)::text, true), to_regproc(%s) AS copy",
                    (now, "pg_temp." + name),
                )
                # Asked each time: a pool may reset its connections, or put
                # another server's behind them.
                if (await cursor.fetchone())["copy"] is None:
                    try:
                        async with getattr(connection, "transaction", contextlib.nullcontext)():
                            await self._copy(cursor, name)
                    except psycopg.Error:
                        # A role may not be allowed temporary objects.
                        self._probe.escaped("procrastinate", "may not make a temporary function to find jobs with")
                        name = None
                if name is not None:
                    query = _FETCH.sub(r"pg_temp.\1(", query)
                await cursor.execute(query, arguments)
                return await cursor.fetchone()

    async def _copy(self, cursor, name):
        await cursor.execute("SELECT pg_get_functiondef(to_regproc(%s)::oid) AS source", (name,))
        source = (await cursor.fetchone())["source"]
        source = re.sub(r"^(CREATE OR REPLACE FUNCTION )[^(]+", r"\1pg_temp." + name, source, count=1)
        await cursor.execute(re.sub(r"(?i)\bnow\(\)", "current_setting('spul.now')::timestamptz", source))


class _Run:
    """One try of a job."""

    def __init__(self, probe, job):
        self.job = job
        self.error = None
        self._running = None
        try:
            running = _jobs.Job(probe, job.queue, job.task_name, str(job.id)).run()
            running.__enter__()
            self._running = running
        except Exception:  # noqa: BLE001 - reporting a job never stops it
            pass

    def end(self):
        running, self._running = self._running, None
        if running is not None:
            error = self.error
            running.__exit__(type(error) if error else None, error, None)


def _instrument_periodic(probe, module):
    Deferrer = module.PeriodicDeferrer
    margin = getattr(module, "MARGIN", 0.5)  # How long after its time it queues a job.
    get_next_tick = Deferrer.get_next_tick
    wait = Deferrer.wait
    worker = Deferrer.worker

    def get_next_tick_(self, at):
        next_tick = get_next_tick(self, at)
        self._spul_next = at + next_tick
        return next_tick

    async def wait_(self, next_tick):
        # It worked that out before it queued jobs, and the clock may have
        # moved since: then the next time is nearer, or past.
        next_tick = self._spul_next - time.time()
        if probe.clock is None:
            return await wait(self, next_tick)
        loop = asyncio.get_running_loop()
        # The clock can also move between that and the start of the wait,
        # which would then end as much too late: what the clock passed ends it.
        waiting = asyncio.ensure_future(wait(self, next_tick))
        with self._spul_lock:
            if self._spul_next + margin <= time.time():
                self._spul_to_come()
                waiting.cancel()
            else:
                self._spul_end()
                self._spul_wake = lambda: loop.call_soon_threadsafe(waiting.cancel)
        try:
            await asyncio.wait({waiting})
        finally:
            with self._spul_lock:
                self._spul_wake = None
            waiting.cancel()
        if not waiting.cancelled():
            waiting.result()

    async def worker_(self):
        self._spul_lock = threading.Lock()
        self._spul_end = lambda: None
        self._spul_wake = None  # While it waits, what ends that.
        clock = probe.clock

        def to_come():
            """What the clock passed is work until it is queued."""
            self._spul_end()
            self._spul_end = probe.work.add({"kind": "other", "id": "procrastinate periodic jobs"})

        self._spul_to_come = to_come

        def passed():
            """The clock has moved."""
            with self._spul_lock:
                if self._spul_wake is None or self._spul_next + margin > time.time():
                    return
                to_come()
                try:
                    self._spul_wake()
                except RuntimeError:
                    pass  # The loop has closed.

        if clock is not None:
            clock.moved.append(passed)
        try:
            return await worker(self)
        finally:
            if clock is not None:
                clock.moved.remove(passed)
            self._spul_end()

    Deferrer.get_next_tick = get_next_tick_
    Deferrer.wait = wait_
    Deferrer.worker = worker_


def _instrument_worker(probe, Worker):
    run = Worker.run
    log_job_outcome = Worker._log_job_outcome
    periodic_deferrer = Worker._periodic_deferrer
    persist_job_status = Worker._persist_job_status
    process_job = Worker._process_job

    async def run_(self):
        loop = asyncio.get_running_loop()

        def look():
            """The clock has moved: a job may have fallen due."""
            try:
                loop.call_soon_threadsafe(self._new_job_event.set)
            except RuntimeError:
                pass  # The loop has closed.

        clock = probe.clock
        if clock is not None:
            clock.moved.append(look)
        token = _clock.own_time.set(True)
        try:
            with _db.its_own():
                return await run(self)
        finally:
            _clock.own_time.reset(token)
            if clock is not None:
                clock.moved.remove(look)

    async def _periodic_deferrer(self):
        _clock.own_time.set(False)
        _look.set(self._new_job_event.set)
        with _db.its_own(False):
            return await periodic_deferrer(self)

    async def _process_job(self, context):
        job = context.job
        # In a task of its own, so nothing here is to be put back.
        _http.trace.set(getattr(job, "_spul_trace", None))
        _clock.own_time.set(False)
        this = _Run(probe, job)
        _run.set(this)
        try:
            with _db.its_own(False):
                return await process_job(self, context)
        except BaseException as e:
            this.error = this.error or e
            raise
        finally:
            this.end()

    def _log_job_outcome(self, *args, **kwargs):
        this, error = _run.get(), kwargs.get("exc_info")
        if this is not None and isinstance(error, BaseException):
            this.error = error
        return log_job_outcome(self, *args, **kwargs)

    async def _persist_job_status(self, *args, **kwargs):
        with _db.its_own():
            return await persist_job_status(self, *args, **kwargs)

    Worker.run = run_
    Worker._periodic_deferrer = _periodic_deferrer
    Worker._process_job = _process_job
    Worker._log_job_outcome = _log_job_outcome
    Worker._persist_job_status = _persist_job_status
