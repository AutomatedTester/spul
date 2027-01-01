"""The queries a service runs through asyncpg and psycopg.

Each query that succeeds is recorded, in the trace of the request it
serves, with its statement as the driver sends it (each run of whitespace
as one space), the rows it returned or changed, and how long it took.
Each driver is instrumented when it is imported (it need not be installed).

``Connection.__execute`` runs ``fetch``, ``fetchrow``, ``fetchval`` and
every ``execute`` with arguments, so it is wrapped to also ask the server for the statement's
status (``UPDATE 2``), which counts the rows a statement changed. An
``execute`` without arguments runs a simple query, which answers its
status.

Each query is work, a message sent and not yet answered, while it runs, and
so is opening a connection, which a first query waits for.
Not yet seen, of asyncpg: ``executemany``, cursors and ``copy_*``, which take
other paths, and of psycopg: server-side cursors, pipelines the application
opens, ``stream`` and ``copy``.
The queries asyncpg makes for itself (resetting a connection its pool takes
back, reading a type's codec), and those Django and psycopg's pools make to
set a connection up or check that it works, are neither work nor recorded.
"""

import contextlib
import contextvars
import functools
import os
import re
import sys

from . import _http, _jobs
from ._imports import after_import

#: Whether a library is running a query of its own.
_internal = contextvars.ContextVar("spul_internal_query", default=False)

#: Called with the rows that a statement answers, if they are ids of jobs just
#: queued, before a commit lets a worker see them.
new_ids = contextvars.ContextVar("spul_new_ids", default=None)

#: The ``Connection`` methods that run asyncpg's own queries.
_INTERNAL = ("reset", "_reset", "_introspect_types", "_introspect_type")

#: A quoted literal or name, which is kept as it is, or a run of whitespace.
_TOKENS = re.compile(r"""'(?:[^']|'')*'|"(?:[^"]|"")*"|[ \t\n\r\f\v]+""")


@contextlib.contextmanager
def its_own(own=True):
    """Marks the queries run meanwhile as a library's own, or, inside such,
    as the application's again."""
    token = _internal.set(own)
    try:
        yield
    finally:
        _internal.reset(token)


def statement_of(text):
    """A statement as the record keeps it: each run of whitespace outside
    quotes as one space, with none at either end."""
    return _TOKENS.sub(lambda m: m.group() if m.group()[0] in "'\"" else " ", text).strip(" ")


def _rows_of(status, rows=None):
    if isinstance(status, bytes):
        status = status.decode("ascii", "replace")
    last = (status or "").rsplit(" ", 1)[-1]
    if last.isdigit():
        return int(last)
    return len(rows) if isinstance(rows, list) else 0


def _database(conn):
    params = getattr(conn, "_params", None)
    return getattr(params, "database", None) or "postgres"


def _item(id, t):
    item = {"kind": "message", "id": id}
    if t is not None:
        item["trace_id"] = t.trace_id
    return item


def _opening(probe, database):
    """Opening a connection is work until the function this returns is
    called, unless it is a library's own."""
    if _internal.get():
        return lambda: None
    return probe.work.add(_item("connect %s" % (database or "postgres"), _http.trace.get()))


class _Query:
    """A query sent: work until it is answered, and then recorded."""

    def __init__(self, probe, database, statement):
        self.probe = probe
        self.database = database
        self.statement = statement
        self.trace = _http.trace.get()
        self.started = probe.now()
        self.end = probe.work.add(_item("query %s: %s" % (database, statement), self.trace))

    def answered(self, rows):
        try:
            self.probe.record(
                {
                    "kind": "query",
                    "database": self.database,
                    "statement": self.statement,
                    "rows": rows,
                    "duration_ms": max(0.0, self.probe.now() - self.started),
                },
                self.trace,
            )
        except Exception:  # noqa: BLE001 - recording never breaks the service
            pass


def instrument_asyncpg_connection(probe, connection):
    """Wraps the query methods of ``connection.Connection``, the module
    ``asyncpg.connection``."""
    Connection = connection.Connection
    execute_ = Connection._Connection__execute
    execute = Connection.execute

    async def __execute(self, query, args, limit, timeout, *, return_status=False, **kwargs):
        if _internal.get() or not isinstance(query, str):
            return await execute_(self, query, args, limit, timeout, return_status=return_status, **kwargs)
        sent = _Query(probe, _database(self), statement_of(query))
        try:
            result, stmt = await execute_(self, query, args, limit, timeout, return_status=True, **kwargs)
        finally:
            sent.end()
        rows, status, _ = result
        sent.answered(_rows_of(status, rows))
        return (result if return_status else rows), stmt

    async def execute_simple(self, query, *args, **kwargs):
        if args or _internal.get() or not isinstance(query, str):
            return await execute(self, query, *args, **kwargs)
        sent = _Query(probe, _database(self), statement_of(query))
        try:
            status = await execute(self, query, **kwargs)
        finally:
            sent.end()
        sent.answered(_rows_of(status))
        return status

    execute_simple.__doc__ = execute.__doc__
    Connection._Connection__execute = __execute
    Connection.execute = execute_simple
    for name in _INTERNAL:
        method = getattr(Connection, name, None)
        if method is not None:
            setattr(Connection, name, _its_own(method))


def _instrument_asyncpg_connect(probe, connect_utils):
    """Wraps what connects to one of the servers it was given, once the
    options, the URL and the environment have said which database."""
    connect_addr = connect_utils._connect_addr

    @functools.wraps(connect_addr)
    async def _connect_addr(**kwargs):
        end = _opening(probe, getattr(kwargs.get("params"), "database", None))
        try:
            return await connect_addr(**kwargs)
        finally:
            end()

    connect_utils._connect_addr = _connect_addr


def instrument_asyncpg_prepared(probe, prepared_stmt):
    """Wraps what runs a prepared statement, which is how SQLAlchemy runs
    every statement."""
    Statement = prepared_stmt.PreparedStatement
    bind_execute = Statement._PreparedStatement__bind_execute

    async def __bind_execute(self, args, limit, timeout):
        if _internal.get():
            return await bind_execute(self, args, limit, timeout)
        sent = _Query(probe, _database(self._connection), statement_of(self._query))
        try:
            rows = await bind_execute(self, args, limit, timeout)
        finally:
            sent.end()
        sent.answered(_rows_of(self._last_status, rows))
        return rows

    Statement._PreparedStatement__bind_execute = __bind_execute


def _its_own(method):
    """``method``, with the queries it runs marked as asyncpg's own."""

    @functools.wraps(method)
    async def run(*args, **kwargs):
        with its_own():
            return await method(*args, **kwargs)

    return run


def instrument_asyncpg(probe):
    """Instruments asyncpg once it is imported."""
    after_import("asyncpg.connect_utils", lambda module: _instrument_asyncpg_connect(probe, module))
    after_import("asyncpg.connection", lambda module: instrument_asyncpg_connection(probe, module))
    after_import("asyncpg.prepared_stmt", lambda module: instrument_asyncpg_prepared(probe, module))


# -- psycopg -------------------------------------------------------------------


def instrument_psycopg(probe):
    """Instruments psycopg (version 3) once it is imported."""
    after_import("psycopg.connection", _instrument_psycopg_connection)
    after_import("psycopg.connection", lambda module: _instrument_psycopg_connect(probe, module.Connection))
    after_import("psycopg.connection_async", lambda module: _instrument_psycopg_connect_async(probe, module.AsyncConnection))
    after_import("psycopg.cursor", lambda module: _instrument_psycopg_cursors(probe, module))
    after_import("psycopg.cursor_async", lambda module: _instrument_psycopg_many_async(probe, module.AsyncCursor))
    # What its pools check a connection with.
    after_import("psycopg_pool.pool", lambda module: _own_check(module.ConnectionPool, _its_own_sync))
    after_import("psycopg_pool.pool_async", lambda module: _own_check(module.AsyncConnectionPool, _its_own))
    after_import("psycopg_pool.pool_async", lambda module: _in_no_trace(module.AsyncConnectionPool))
    after_import("django.db.backends.base.base", lambda module: _instrument_django_connect(probe, module.BaseDatabaseWrapper))
    # What it shows of a query in its log it has SQLite quote.
    after_import("django.db.backends.sqlite3.operations", lambda module: _own_methods(module.DatabaseOperations, "last_executed_query"))
    after_import(
        "django.db.backends.postgresql.base",
        lambda module: _own_methods(module.DatabaseWrapper, "_configure_connection", "is_usable"),
    )


def _instrument_django_connect(probe, Wrapper):
    """Opening one of Django's connections is work, and the queries it sets
    the connection up with are its own."""
    connect = _its_own_sync(Wrapper.connect)

    @functools.wraps(connect)
    def connect_(self, *args, **kwargs):
        end = _opening(probe, str(self.settings_dict.get("NAME") or ""))
        try:
            return connect(self, *args, **kwargs)
        finally:
            end()

    Wrapper.connect = connect_


def _psycopg_database(conninfo, kwargs):
    """The database a connection is to be to, as libpq works it out: one that
    is not named is the user's."""
    try:
        from psycopg.conninfo import conninfo_to_dict

        params = {**conninfo_to_dict(conninfo), **{k: v for k, v in kwargs.items() if v is not None}}
        env = os.environ.get
        return str(params.get("dbname") or env("PGDATABASE") or params.get("user") or env("PGUSER") or "")
    except Exception:  # noqa: BLE001 - psycopg itself reports what it cannot read
        return None


def _instrument_psycopg_connect(probe, Connection):
    connect = Connection.connect.__func__

    @functools.wraps(connect)
    def connect_(cls, conninfo="", **kwargs):
        end = _opening(probe, _psycopg_database(conninfo, kwargs))
        try:
            return connect(cls, conninfo, **kwargs)
        finally:
            end()

    Connection.connect = classmethod(connect_)


def _instrument_psycopg_connect_async(probe, AsyncConnection):
    connect = AsyncConnection.connect.__func__

    @functools.wraps(connect)
    async def connect_(cls, conninfo="", **kwargs):
        end = _opening(probe, _psycopg_database(conninfo, kwargs))
        try:
            return await connect(cls, conninfo, **kwargs)
        finally:
            end()

    AsyncConnection.connect = classmethod(connect_)


def _own_methods(Wrapper, *names):
    """Marks the queries Django makes to set a connection up, or to see
    whether it still works, as its own: which request finds no connection
    open is up to its server's threads."""
    for name in names:
        method = getattr(Wrapper, name, None)
        if method is not None:
            setattr(Wrapper, name, _its_own_sync(method))


def _own_check(Pool, mark):
    check = getattr(Pool, "check_connection", None)
    if check is not None:
        Pool.check_connection = staticmethod(mark(check))


def _in_no_trace(Pool):
    """The tasks a pool opens its connections in keep the trace of whatever
    opened the pool, perhaps a request that is long over."""
    connect = getattr(Pool, "_connect", None)
    if connect is None:
        return

    @functools.wraps(connect)
    async def _connect(self, *args, **kwargs):
        token = _http.trace.set(None)
        try:
            return await connect(self, *args, **kwargs)
        finally:
            _http.trace.reset(token)

    Pool._connect = _connect


def _its_own_sync(method):
    @functools.wraps(method)
    def run(*args, **kwargs):
        with its_own():
            return method(*args, **kwargs)

    return run


def _unseen(cursor):
    """Whether a cursor's query is not recorded: a library's own, or one in
    the application's pipeline, which is answered some time after the call
    that sends it returns."""
    return _internal.get() or getattr(cursor._conn, "_pipeline", None) is not None


def _sent(probe, cursor, query, bound):
    return _Query(probe, cursor._conn.info.dbname or "postgres", _psycopg_statement(cursor, query, bound))


def once_committed(report, connection=None, django=None, announce=None):
    """Calls ``report`` once what was just done on a connection is committed,
    and never if it is rolled back: psycopg's ``connection``, or Django's of
    the alias ``django``. With neither, it is committed already. ``announce``,
    given an ``_jobs.Announced``, tells of the jobs that the commit queues:
    it is called just before, if the commit is yet to come."""
    # In the trace it was done in, whatever commits it.
    report = _Report(report, announce)
    if django is not None:
        from django.db import transaction

        try:
            transaction.on_commit(report, using=django, robust=True)
        except transaction.TransactionManagementError:
            # The application commits by hand, which nothing tells of.
            report()
    elif getattr(connection, "pgconn", None) is None or _is_idle(connection):
        report()
    elif getattr(connection, "_pipeline", None) is not None:
        # Its commit is answered some time later, with other statements.
        report()
    else:
        connection.__dict__.setdefault("_spul_committed", []).append(report)


class _Report:
    """What is to be told once a transaction has committed."""

    def __init__(self, report, announce):
        self._run = contextvars.copy_context().run
        self._report = report
        self._announce = announce

    def __call__(self):
        self._run(self._report)

    def announce(self, call):
        """Reporting never breaks the application, which goes on to commit."""
        try:
            if self._announce is not None:
                self._run(self._announce, call)
        except Exception:  # noqa: BLE001
            pass


def instrument_django(probe):
    after_import("django.db.backends.base.base", lambda module: _instrument_django_commit(module.BaseDatabaseWrapper))


def _instrument_django_commit(Wrapper):
    """Django keeps what is to be done once a transaction has committed, and
    leaves out what a savepoint took back."""
    commit = Wrapper._commit
    run_hooks = Wrapper.run_and_clear_commit_hooks
    close = Wrapper.close

    def told(calls):
        for call in calls:
            call.__exit__(None, None, None)

    @functools.wraps(commit)
    def _commit(self):
        reports = [entry[1] for entry in self.run_on_commit if isinstance(entry[1], _Report)]
        # In a transaction that the application commits by hand, nobody knows
        # when they are told, if ever.
        if not reports or not self.commit_on_exit:
            return commit(self)
        queuing = _jobs.queuing()
        call = queuing.__enter__()
        try:
            for report in reports:
                report.announce(call)
            commit(self)
        except BaseException:
            told([queuing])
            raise
        self.__dict__.setdefault("_spul_queuing", []).append(queuing)

    @functools.wraps(run_hooks)
    def run_and_clear_commit_hooks(self):
        # Taken first, as one of the hooks may commit a transaction of its own.
        calls = self.__dict__.pop("_spul_queuing", ())
        try:
            return run_hooks(self)
        finally:
            # One of the application's that fails keeps the rest from running.
            told(calls)

    @functools.wraps(close)
    def close_(self):
        try:
            return close(self)
        finally:
            told(self.__dict__.pop("_spul_queuing", ()))

    Wrapper.close = close_
    Wrapper._commit = _commit
    Wrapper.run_and_clear_commit_hooks = run_and_clear_commit_hooks


def _is_idle(connection):
    return connection.pgconn.transaction_status == 0  # PQTRANS_IDLE


def _instrument_psycopg_connection(module):
    BaseConnection = module.BaseConnection
    exec_command = BaseConnection._exec_command

    # Commits and rolls back, for sync and async connections alike.
    @functools.wraps(exec_command)
    def _exec_command(self, *args, **kwargs):
        result = None
        # This may be what commits the jobs that wait for it.
        waits = "_spul_committed" in self.__dict__
        with _jobs.queuing() if waits else contextlib.nullcontext() as call:
            if waits and _is_commit(args[0] if args else kwargs.get("command")):
                for report in self._spul_committed:
                    report.announce(call)
            try:
                result = yield from exec_command(self, *args, **kwargs)
                return result
            finally:
                _ended(self, result)

    BaseConnection._exec_command = _exec_command


def _is_commit(command):
    if isinstance(command, str):
        command = command.encode()
    return isinstance(command, bytes) and command.startswith(b"COMMIT")


def _ended(connection, result):
    """What was waiting for ``connection`` to commit is reported if
    ``result``, of the statement it just ran, says that it has, and dropped if
    the transaction ended in any other way."""
    if "_spul_committed" not in connection.__dict__:
        return
    # What failed is rolled back when it is told to commit.
    status = getattr(result, "command_status", None) or b""
    # A transaction prepared for a two-phase commit has yet to end.
    if status.startswith(b"PREPARE TRANSACTION"):
        return
    if not (status.startswith((b"COMMIT", b"BEGIN")) or _is_idle(connection)):
        return
    reports = connection.__dict__.pop("_spul_committed")
    if status.startswith(b"COMMIT"):
        for report in reports:
            report()


def _instrument_psycopg_cursors(probe, module):
    BaseCursor = module.BaseCursor
    Cursor = module.Cursor
    execute_gen_ = BaseCursor._execute_gen
    executemany = Cursor.executemany

    def execute_gen(self, *args, **kwargs):
        done = False
        try:
            result = yield from execute_gen_(self, *args, **kwargs)
            done = True
            told = new_ids.get()
            if told is not None:
                try:
                    told(self.pgresult)
                except Exception:  # noqa: BLE001 - the application goes on
                    pass
            return result
        finally:
            # The application may commit with a statement of its own.
            _ended(self._conn, getattr(self, "pgresult", None) if done else None)

    # Runs a query for sync and async cursors alike: each step of it waits
    # for the server.
    @functools.wraps(execute_gen_)
    def _execute_gen(self, query, params=None, **kwargs):
        if _unseen(self):
            return (yield from execute_gen(self, query, params, **kwargs))
        sent = _sent(probe, self, query, params is not None)
        try:
            result = yield from execute_gen(self, query, params, **kwargs)
        finally:
            sent.end()
        sent.answered(max(0, self._rowcount))
        return result

    @functools.wraps(executemany)
    def executemany_(self, query, *args, **kwargs):
        if _unseen(self):
            return executemany(self, query, *args, **kwargs)
        sent = _sent(probe, self, query, True)
        try:
            result = executemany(self, query, *args, **kwargs)
        finally:
            sent.end()
        sent.answered(_rows_of_many(self))
        return result

    BaseCursor._execute_gen = _execute_gen
    Cursor.executemany = executemany_


def _instrument_psycopg_many_async(probe, AsyncCursor):
    executemany = AsyncCursor.executemany

    @functools.wraps(executemany)
    async def executemany_(self, query, *args, **kwargs):
        if _unseen(self):
            return await executemany(self, query, *args, **kwargs)
        sent = _sent(probe, self, query, True)
        try:
            result = await executemany(self, query, *args, **kwargs)
        finally:
            sent.end()
        sent.answered(_rows_of_many(self))
        return result

    AsyncCursor.executemany = executemany_


def _rows_of_many(cursor):
    """The rows of every execution: a cursor that returns them keeps one
    result for each, and counts those of the first."""
    try:
        if len(cursor._results) > 1:
            return sum(result.command_tuples or 0 for result in cursor._results)
        return max(0, cursor._rowcount)
    except Exception:  # noqa: BLE001 - recording never breaks the service
        return 0


#: Django's own savepoints, named after the thread and how many the
#: connection has made: neither is the same from run to run.
_SAVEPOINT = re.compile(r'^((?:RELEASE |ROLLBACK TO )?SAVEPOINT) "s\d+_x\d+"$')


def _psycopg_statement(cursor, query, bound):
    """A query's statement with the server's placeholders (``$1``) for its
    parameters, when it is ``bound`` to some, though a client-side cursor,
    which Django uses, writes their values into the text it sends."""
    try:
        text = _psycopg_text(cursor, query, bound)
    except Exception:  # noqa: BLE001 - psycopg itself reports a query it cannot read
        text = query.decode("utf-8", "replace") if isinstance(query, bytes) else str(query)
    return _SAVEPOINT.sub(r'\1 "s_x"', statement_of(text))


def _psycopg_text(cursor, query, bound):
    from psycopg import _queries

    encoding = cursor._conn.info.encoding
    if hasattr(query, "as_string"):
        query = query.as_string(cursor)
    elif not isinstance(query, (str, bytes)):
        # A template string: its values are its parameters, or parts of it.
        from psycopg.adapt import Transformer

        template = _queries.PostgresQuery(Transformer(cursor))
        template.convert(query, None)
        return template.query.decode(encoding, "replace")
    if isinstance(query, str):
        query = query.encode(encoding)
    raw = getattr(sys.modules.get("psycopg.raw_cursor"), "PostgresRawQuery", None)
    if bound and not (raw is not None and issubclass(cursor._query_cls, raw)):
        query = _queries._query2pg_nocache(query, encoding)[0]
    return query.decode(encoding, "replace")
