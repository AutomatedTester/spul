"""The queries a service runs through asyncpg.

Each query that succeeds is recorded, in the trace of the request it
serves, with its statement as the driver sends it (each run of whitespace
as one space), the rows it returned or changed, and how long it took.
asyncpg is instrumented when it is imported (it need not be installed).

``Connection.__execute`` runs ``fetch``, ``fetchrow``, ``fetchval`` and
every ``execute`` with arguments, so it is wrapped to also ask the server for the statement's
status (``UPDATE 2``), which counts the rows a statement changed. An
``execute`` without arguments runs a simple query, which answers its
status.

Each query is work, a message sent and not yet answered, while it runs.
Not yet seen: ``executemany``, prepared statements, cursors and
``copy_*``, which take other paths. The queries asyncpg makes for itself (resetting a connection its pool
takes back, reading a type's codec) are neither work nor recorded.
"""

import contextvars
import functools
import re

from . import _http
from ._imports import after_import

#: Whether asyncpg is running a query of its own.
_internal = contextvars.ContextVar("spul_asyncpg_internal", default=False)

#: The ``Connection`` methods that run asyncpg's own queries.
_INTERNAL = ("reset", "_reset", "_introspect_types", "_introspect_type")

#: A quoted literal or name, which is kept as it is, or a run of whitespace.
_TOKENS = re.compile(r"""'(?:[^']|'')*'|"(?:[^"]|"")*"|[ \t\n\r\f\v]+""")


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


def _start(probe, conn, query, t):
    item = {"kind": "message", "id": "query %s: %s" % (_database(conn), statement_of(query))}
    if t is not None:
        item["trace_id"] = t.trace_id
    return probe.work.add(item)


def _record(probe, conn, query, started, t, rows):
    try:
        probe.record(
            {
                "kind": "query",
                "database": _database(conn),
                "statement": statement_of(query),
                "rows": rows,
                "duration_ms": max(0.0, probe.now() - started),
            },
            t,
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
        t = _http.trace.get()
        started = probe.now()
        end = _start(probe, self, query, t)
        try:
            result, stmt = await execute_(self, query, args, limit, timeout, return_status=True, **kwargs)
        finally:
            end()
        rows, status, _ = result
        _record(probe, self, query, started, t, _rows_of(status, rows))
        return (result if return_status else rows), stmt

    async def execute_simple(self, query, *args, **kwargs):
        if args or _internal.get() or not isinstance(query, str):
            return await execute(self, query, *args, **kwargs)
        t = _http.trace.get()
        started = probe.now()
        end = _start(probe, self, query, t)
        try:
            status = await execute(self, query, **kwargs)
        finally:
            end()
        _record(probe, self, query, started, t, _rows_of(status))
        return status

    execute_simple.__doc__ = execute.__doc__
    Connection._Connection__execute = __execute
    Connection.execute = execute_simple
    for name in _INTERNAL:
        method = getattr(Connection, name, None)
        if method is not None:
            setattr(Connection, name, _its_own(method))


def _its_own(method):
    """``method``, with the queries it runs marked as asyncpg's own."""

    @functools.wraps(method)
    async def run(*args, **kwargs):
        token = _internal.set(True)
        try:
            return await method(*args, **kwargs)
        finally:
            _internal.reset(token)

    return run


def instrument_asyncpg(probe):
    """Instruments asyncpg once ``asyncpg.connection`` is imported."""
    after_import("asyncpg.connection", lambda module: instrument_asyncpg_connection(probe, module))
