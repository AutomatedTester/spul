"""What a service asks SQLite through Python's ``sqlite3``, and the time that
SQLite tells it.

``sqlite3`` is what Django, SQLAlchemy and aiosqlite use too. Its connections
and cursors are written in C and take no patches, so the module is given
subclasses of them, which ``sqlite3.connect`` then makes.

Each statement that ran is recorded in the trace of the request it serves. One
that answers rows gives them one at a time: it is recorded once it has given
the last, once its cursor is closed, dropped or asked something else, or once
another statement runs after single rows of it were taken. A statement runs on
the thread that asks for it, so it is no work, unless aiosqlite asks for it,
which does so on a thread of its own.

SQLite reads the machine's clock for ``datetime('now')``,
``CURRENT_TIMESTAMP`` and the like. Under a virtual clock each connection is
given functions of the same names, which SQLite then calls wherever one is: in
a query, a column's default, a trigger or a view. They ask SQLite's own, on a
database in memory, with the session's time in the place of ``now``.
"""

import asyncio
import contextvars
import datetime
import functools
import os
import re
import threading
import weakref

from . import _db, _http
from ._imports import after_import

#: SQLite's functions for the time, and the argument that says which.
_TIMES = {"date": 0, "time": 0, "datetime": 0, "julianday": 0, "unixepoch": 0, "strftime": 1}
#: What SQL's keywords for the time call, and what gives the same.
_KEYWORDS = {"current_timestamp": "datetime", "current_date": "date", "current_time": "time"}

_COMMENTS = r"(?:\s|--[^\n]*(?:\n|\Z)|/\*(?:[^*]|\*(?!/))*\*/)*"
#: Text of which each statement is a PRAGMA.
_PRAGMA = re.compile(r"(?:%spragma\b[^;]*(?:;|\Z))+%s\Z" % (_COMMENTS, _COMMENTS), re.I)
#: What turns trust in the schema on or off, up to which; or a text or comment, which does not.
_TRUSTED = re.compile(
    r"""'(?:[^']|'')*'|"(?:[^"]|"")*"|--[^\n]*|/\*.*?\*/"""
    r"""|(\bpragma\s+(?:\w+\s*\.\s*)?trusted_schema\s*[=(]\s*)(?:'[^']*'|"[^"]*"|\w+)""",
    re.I | re.S,
)

_EPOCH = datetime.datetime(1970, 1, 1)
_timedelta = datetime.timedelta


def _is_word(value, *words):
    if isinstance(value, bytes):
        value = value.decode("latin-1")
    return isinstance(value, str) and value.lower() in words


def _time_of(ms):
    """The time as SQLite reads it, to the ms."""
    return (_EPOCH + _timedelta(milliseconds=int(ms // 1))).isoformat(" ", "milliseconds")


class _Asked:
    """A statement that ran, and is recorded once the service is done with it."""

    def __init__(self, probe, database, statement):
        self.probe = probe
        self.database = database
        self.statement = statement
        self.trace = _http.trace.get()
        self.started = probe.now()
        self.rows = 0
        #: Whether single rows were taken, and not in a loop.
        self.taken = False

    def done(self):
        try:
            self.probe.record(
                {
                    "kind": "query",
                    "database": self.database,
                    "statement": self.statement,
                    "rows": self.rows,
                    "duration_ms": max(0.0, self.probe.now() - self.started),
                },
                self.trace,
            )
        except Exception:  # noqa: BLE001 - recording never breaks the service
            pass


class _Reference:
    """A thread's database in memory, closed as the thread ends."""

    def __init__(self, connection):
        self.connection = connection

    def __del__(self):
        self.connection.close()


class _Clock:
    """SQLite's functions for the time, as of the probe's clock."""

    def __init__(self, probe, Connection, Cursor):
        self._probe = probe
        self._Cursor = Cursor
        self._Connection = Connection
        #: A database in memory for each thread, whose functions are SQLite's own.
        self._local = threading.local()

    def _ask(self, name, args):
        reference = getattr(self._local, "reference", None)
        if reference is None:
            reference = self._local.reference = _Reference(self._Connection(":memory:", check_same_thread=False))
        return reference.connection.execute("SELECT %s(%s)" % (name, ", ".join("?" * len(args))), args).fetchone()[0]

    def _function(self, name, at):
        def function(*args):
            args = list(args)
            if len(args) == at:
                args.append("now")
            if len(args) > at:
                if _is_word(args[at], "now"):
                    args[at] = _time_of(self._probe.clock.now)
                elif _is_word(args[at], "subsec", "subsecond"):
                    # In the time's place, these are the time that it is, to the ms.
                    args.insert(at, _time_of(self._probe.clock.now))
            return self._ask(name, args)

        return function

    def _timediff(self, *args):
        now = _time_of(self._probe.clock.now)
        return self._ask("timediff", [now if _is_word(a, "now", "subsec", "subsecond") else a for a in args])

    def give(self, connection):
        """Has ``connection`` tell the clock's time."""
        define = functools.partial(self._Connection.create_function, connection, deterministic=True)
        for name, at in _TIMES.items():
            define(name, -1, self._function(name, at))
        define("timediff", -1, self._timediff)
        for name, does in _KEYWORDS.items():
            define(name, 0, lambda does=does: self._ask(does, [_time_of(self._probe.clock.now)]))
        self.trust(connection)

    def trust(self, connection):
        """SQLite refuses the probe's functions in a schema that it does not trust."""
        try:
            self._Cursor.execute(self._Cursor(connection), "PRAGMA trusted_schema = ON").close()
        except Exception:  # noqa: BLE001 - it is on unless turned off
            pass


def _classes(probe, sqlite3):
    """The connection and the cursor to give ``sqlite3``, the module ``sqlite3.dbapi2``."""
    CConnection, CCursor, Error = sqlite3.Connection, sqlite3.Cursor, sqlite3.Error
    clock = _Clock(probe, CConnection, CCursor) if probe.clock is not None else None

    def file_of(connection):
        """The absolute path of a connection's file, with its links followed."""
        try:
            cursor = CCursor(connection)
            cursor.row_factory = None
            rows = CCursor.execute(cursor, "PRAGMA database_list")
            path = next((row[2] for row in CCursor.fetchall(rows) if row[1] == "main"), None)
        except Exception:  # noqa: BLE001 - what is wrong is told when it is used
            path = None
        return os.path.realpath(path) if path else ":memory:"

    class Cursor(CCursor):
        _spul = None

        def _spul_done(self):
            """The service is done with what it asked last."""
            asked, self._spul = self._spul, None
            if asked is not None:
                asked.done()

        def _spul_run(self, run, sql, *args, script=False):
            self._spul_done()
            connection = self.connection
            asks = sql
            if clock and isinstance(sql, str) and "trusted_schema" in sql.lower():
                # SQLite refuses the probe's functions in a schema that it does not trust.
                sql = _TRUSTED.sub(lambda found: found[1] + "ON" if found[1] else found[0], sql)
            if not isinstance(sql, str) or _db._internal.get() or not isinstance(connection, Connection):
                return run(self, sql, *args)
            before = connection._spul_taken
            before = before and before()
            if before is not None and before is not self:
                before._spul_done()
            connection._spul_taken = None
            asked = None
            if not _PRAGMA.match(asks):
                statement = _db.statement_of(asks)
                asked = statement and _Asked(probe, connection._spul_file, statement)
            result = run(self, sql, *args)
            if asked:
                if script:
                    asked.done()
                elif self.description is None:
                    asked.rows = max(0, self.rowcount)
                    asked.done()
                else:
                    self._spul = asked
            return result

        def execute(self, sql, *args):
            return self._spul_run(CCursor.execute, sql, *args)

        def executemany(self, sql, *args):
            return self._spul_run(CCursor.executemany, sql, *args)

        def executescript(self, sql, *args):
            return self._spul_run(CCursor.executescript, sql, *args, script=True)

        def _spul_fetch(self, fetch, *args, **kwargs):
            """What ``fetch`` gives. After a statement fails it is not recorded."""
            try:
                return fetch(self, *args, **kwargs)
            except Error:
                self._spul = None
                raise

        def __next__(self):
            asked = self._spul
            if asked is None:
                return CCursor.__next__(self)
            try:
                row = CCursor.__next__(self)
            except StopIteration:
                self._spul_done()
                raise
            except Error:
                self._spul = None
                raise
            asked.rows += 1
            return row

        def _spul_took(self, rows, all, single=False):
            asked = self._spul
            if asked is None:
                return
            asked.rows += rows
            if all:
                self._spul_done()
            elif single and not asked.taken:
                asked.taken = True
                self.connection._spul_taken = weakref.ref(self)

        def fetchone(self):
            row = self._spul_fetch(CCursor.fetchone)
            self._spul_took(int(row is not None), row is None, single=True)
            return row

        def fetchmany(self, *args, **kwargs):
            rows = self._spul_fetch(CCursor.fetchmany, *args, **kwargs)
            size = args[0] if args else kwargs.get("size", self.arraysize)
            self._spul_took(len(rows), size < 0 or len(rows) < size)
            return rows

        def fetchall(self):
            rows = self._spul_fetch(CCursor.fetchall)
            self._spul_took(len(rows), True)
            return rows

        def close(self):
            CCursor.close(self)
            self._spul_done()

        def __del__(self):
            self._spul_done()

    class Connection(CConnection):
        _spul_file = ":memory:"
        #: The cursor that single rows were last taken from.
        _spul_taken = None

        def __init__(self, *args, **kwargs):
            CConnection.__init__(self, *args, **kwargs)
            self._spul_file = file_of(self)
            if clock:
                try:
                    clock.give(self)
                except Exception:  # noqa: BLE001 - the service runs on, on real time
                    probe.escaped("sqlite3", "SQLite's functions for the time give the real time")

        def cursor(self, factory=Cursor):
            return CConnection.cursor(self, factory)

        def _spul_setconfig(self, *args):
            CConnection.setconfig(self, *args)
            if clock:
                clock.trust(self)

        if hasattr(CConnection, "setconfig"):  # Python 3.12 has it.
            setconfig = _spul_setconfig

        # Those written in C ask a cursor of their own, in some builds.
        def execute(self, *args):
            return self.cursor().execute(*args)

        def executemany(self, *args):
            return self.cursor().executemany(*args)

        def executescript(self, *args):
            return self.cursor().executescript(*args)

    for ours, theirs in ((Cursor, CCursor), (Connection, CConnection)):
        ours.__module__, ours.__qualname__, ours.__doc__ = theirs.__module__, theirs.__qualname__, theirs.__doc__
        for name, method in vars(ours).items():
            if callable(method) and getattr(theirs, name, None) is not None and not name.startswith("_"):
                method.__doc__ = getattr(theirs, name).__doc__
    return Connection, Cursor


#: Which argument of ``connect`` the class to make is.
_FACTORY = 5


def _instrument_sqlite3(probe, dbapi2):
    """``sqlite3`` has what it offers from ``sqlite3.dbapi2``, which has it
    from a module in C."""
    connect = dbapi2.connect
    Connection, Cursor = _classes(probe, dbapi2)

    @functools.wraps(connect)
    def connect_(*args, **kwargs):
        if len(args) <= _FACTORY:
            kwargs.setdefault("factory", Connection)
        return connect(*args, **kwargs)

    dbapi2.Connection, dbapi2.Cursor, dbapi2.connect = Connection, Cursor, connect_


def _instrument_aiosqlite(probe, core):
    """Each call runs on the connection's own thread. It is work until it is
    answered, and what it asks belongs to the request that made it."""
    Connection = core.Connection
    execute, connect = Connection._execute, Connection._connect

    def begin(name, detail=""):
        return probe.work.add(_db._item("sqlite %s%s" % (name, detail), _http.trace.get()))

    @functools.wraps(execute)
    async def _execute(self, fn, *args, **kwargs):
        sql = args[0] if args and isinstance(args[0], str) else None
        end = begin(getattr(fn, "__name__", "call"), ": " + _db.statement_of(sql) if sql else "")
        context = contextvars.copy_context()
        left = 2
        lock = threading.Lock()

        def over():
            """Either the thread or who asked is done with it."""
            nonlocal left
            with lock:
                left -= 1
                last = left == 0
            if last:
                end()

        def run(*args, **kwargs):
            try:
                return context.run(fn, *args, **kwargs)
            finally:
                over()

        try:
            return await execute(self, run, *args, **kwargs)
        except asyncio.CancelledError:
            raise  # The thread runs it nevertheless.
        except BaseException:
            end()  # It may not have got to the thread.
            raise
        finally:
            over()

    @functools.wraps(connect)
    async def _connect(self):
        end = begin("connect")
        try:
            return await connect(self)
        finally:
            end()

    Connection._execute, Connection._connect = _execute, _connect


def instrument(probe):
    after_import("sqlite3.dbapi2", functools.partial(_instrument_sqlite3, probe))
    after_import("aiosqlite.core", functools.partial(_instrument_aiosqlite, probe))
