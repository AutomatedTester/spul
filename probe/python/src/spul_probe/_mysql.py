"""The statements a service runs on MySQL or MariaDB through mysqlclient
(``MySQLdb``), PyMySQL or aiomysql.

Each that succeeds is recorded, in the trace of the request it serves, as the
application wrote it: these drivers put a statement's values into its text
before they send it, so the text is taken before that. Each is work until it
is answered, and so are opening a connection and ending a transaction.

SQL reads the session's clock: before a statement, its connection is told the
time, if that is another than the one it was told last.

What the driver or Django asks for to set a connection up, and ``commit()``,
``rollback()`` and ``begin()``, are not recorded. Of a cursor that reads its
rows from the server one by one (``SSCursor``), nobody knows how many there
are when its statement is done: it is recorded with none.
"""

import contextlib
import functools
import re

from . import _db, _http
from ._imports import after_import

#: The last second a server's clock can be told, in January 2038.
LAST_SECOND = 2**31 - 1
#: The database of a connection that has none.
NONE = "(none)"

#: A quoted text or name, which is kept as it is, or a run of whitespace. In
#: text, a backslash takes the character after it with it. One that never ends,
#: as of an apostrophe in a comment, goes to the end: to look on from each quote
#: in turn would take for ever.
_TOKENS = re.compile(
    r"""'[^'\\]*(?:(?:\\.|'')[^'\\]*)*(?:'|\\?\Z)|"[^"\\]*(?:(?:\\.|"")[^"\\]*)*(?:"|\\?\Z)|`[^`]*(?:`|\Z)|[ \t\n\r\f\v]+""",
    re.DOTALL,
)
_USE = re.compile(r"USE (?:`((?:[^`]|``)+)`|([^\s;`]+)) ?;?$", re.IGNORECASE)
#: Django's own savepoints, named after the thread and how many the connection
#: has made: neither is the same from run to run.
_SAVEPOINT = re.compile(r"^((?:RELEASE |ROLLBACK TO )?SAVEPOINT) `s\d+_x\d+`$")


def statement_of(text):
    """A statement as the record keeps it: each run of whitespace outside
    quotes as one space, with none at either end."""
    if isinstance(text, (bytes, bytearray)):
        text = bytes(text).decode("utf-8", "replace")
    text = _TOKENS.sub(lambda m: m.group() if m.group()[0] in "'\"`" else " ", str(text)).strip(" ")
    return _SAVEPOINT.sub(r"\1 `s_x`", text)


class _Session:
    """What the probe knows of a connection's session with its server."""

    def __init__(self, database=None):
        #: The time it was told last.
        self.told = None
        #: The database it has changed to, or was opened with: "" for none,
        #: and ``None`` where its driver is to be asked.
        self.database = database
        #: Whether it is asked for the warnings of the statement before, which
        #: another statement would clear.
        self.warnings = False


def _session(conn):
    return conn.__dict__.setdefault("_spul_session", _Session())


def _database(conn):
    name = _session(conn).database
    if name is None:
        name = getattr(conn, "db", None)
    if isinstance(name, bytes):
        name = name.decode("utf-8", "replace")
    return name if isinstance(name, str) and name else NONE


def _to_tell(probe, conn):
    """What tells ``conn`` the time, or ``None`` if it knows."""
    clock = probe.clock
    session = _session(conn)
    if clock is None or clock.released or session.warnings:
        return None
    wanted = clock.now / 1000.0
    # To the server, 0 is the real time.
    time = "%.6f" % min(max(wanted, 1), LAST_SECOND)
    if not 1 <= wanted <= LAST_SECOND:
        probe.escaped("SET timestamp", "MySQL and MariaDB have no time before 1970 or after 19 January 2038")
    if session.told == time:
        return None
    session.told = time
    return "SET timestamp = %s" % time


@contextlib.contextmanager
def _telling(conn):
    """What goes wrong is the application's to hear: its statement would have
    met the same, a connection that was lost above all, and after this it would
    meet another."""
    try:
        yield
    except BaseException:
        _session(conn).told = None
        raise


@contextlib.contextmanager
def _asking(probe, conn, text, rows):
    """A statement of the application's: work meanwhile, and then recorded
    with what ``rows`` answers. What the driver sends for it is its own."""
    sent = _db._Query(probe, _database(conn), statement_of(text))
    try:
        with _db.its_own():
            yield
    finally:
        sent.end()
    changed = _USE.match(sent.statement)
    if changed:
        _session(conn).database = (changed[1] or changed[2]).replace("``", "`")
    try:
        count = rows()
    except Exception:  # noqa: BLE001 - recording never breaks the service
        count = 0
    # Not known yet, a count is -1, which C has as the largest that there is.
    sent.answered(count if isinstance(count, int) and 0 <= count < 2**63 else 0)


@contextlib.contextmanager
def _ending(probe, conn, what):
    """The start or the end of a transaction, which is work and no more."""
    end = (lambda: None) if _db._internal.get() else probe.work.add(_db._item("%s %s" % (what, _database(conn)), _http.trace.get()))
    try:
        with _db.its_own():
            yield
    finally:
        end()


@contextlib.contextmanager
def _warnings(conn):
    session = _session(conn)
    session.warnings = True
    try:
        with _db.its_own():
            yield
    finally:
        session.warnings = False


@contextlib.contextmanager
def _opening(probe, conn, database, ask=None):
    """A session that starts anew: it knows no time, and is in the database
    the connection is opened with, or which ``ask`` answers once it is."""
    conn.__dict__["_spul_session"] = _Session(database)
    end = _db._opening(probe, _database(conn))
    try:
        with _db.its_own():
            yield
            if ask is not None:
                _session(conn).database = ask(conn)
    finally:
        end()


def _around(method, wrap, is_async):
    """``method`` run inside ``wrap(self, *args, **kwargs)``, a context
    manager, or as it is where that is ``None``."""
    if is_async:

        @functools.wraps(method)
        async def run(self, *args, **kwargs):
            around = wrap(self, *args, **kwargs)
            if around is None:
                return await method(self, *args, **kwargs)
            with around:
                return await method(self, *args, **kwargs)

    else:

        @functools.wraps(method)
        def run(self, *args, **kwargs):
            around = wrap(self, *args, **kwargs)
            if around is None:
                return method(self, *args, **kwargs)
            with around:
                return method(self, *args, **kwargs)

    return run


def _instrument(owner, is_async, **wraps):
    for name, wrap in wraps.items():
        method = getattr(owner, name, None)
        if method is not None:
            setattr(owner, name, _around(method, wrap, is_async))


def _instrument_connection(probe, Connection, is_async, answered=lambda conn: None):
    """What the three drivers' connections have in common. ``answered`` takes
    the answer to a statement that the probe sends."""
    query = Connection.query

    def asking(self, *args, **kwargs):
        # mysqlclient calls it ``query``, and the others ``sql``.
        text = args[0] if args else kwargs.get("sql", kwargs.get("query"))
        return None if _db._internal.get() or text is None else _asking(probe, self, text, self.affected_rows)

    if is_async:

        @functools.wraps(query)
        async def told(self, *args, **kwargs):
            tell = _to_tell(probe, self)
            if tell:
                with _telling(self):
                    await query(self, tell)
            return await query(self, *args, **kwargs)

    else:

        @functools.wraps(query)
        def told(self, *args, **kwargs):
            tell = _to_tell(probe, self)
            if tell:
                with _telling(self):
                    query(self, tell)
                    answered(self)
            return query(self, *args, **kwargs)

    # To tell it is a part of the statement's work.
    Connection.query = _around(told, asking, is_async)

    @contextlib.contextmanager
    def select_db(self, db):
        yield
        _session(self).database = db.decode("utf-8", "replace") if isinstance(db, bytes) else db

    _instrument(
        Connection,
        is_async,
        select_db=select_db,
        show_warnings=_warnings,
        kill=lambda self, thread_id: _db.its_own(),
        begin=lambda self: _ending(probe, self, "begin"),
        commit=lambda self: _ending(probe, self, "commit"),
        rollback=lambda self: _ending(probe, self, "rollback"),
    )


def _instrument_cursor(probe, Cursor, is_async):
    def asks(text_of):
        def wrap(self, *args, **kwargs):
            # A closed cursor has none, and says so itself.
            conn = getattr(self, "connection", None)
            if conn is None or _db._internal.get():
                return None
            text = text_of(*args, **kwargs)
            return None if text is None else _asking(probe, conn, text, lambda: self.rowcount)

        return wrap

    _instrument(
        Cursor,
        is_async,
        execute=asks(lambda query, args=None: query),
        # With nothing to run it for, it is not run.
        executemany=asks(lambda query, args: query if args else None),
        callproc=asks(lambda procname, args=(): "CALL %s(%s)" % (procname, ", ".join(["%s"] * len(args)))),
    )


def instrument(probe):
    """Instruments each driver once it is imported."""

    def mysqlclient(module):
        Connection = module.Connection

        def asked(conn):
            conn.query("SELECT DATABASE()")
            name = conn.store_result().fetch_row()[0][0]
            return name.decode("utf-8", "replace") if isinstance(name, bytes) else name or ""

        def opening(self, host=None, user=None, password=None, database=None, *args, **kwargs):
            named = kwargs.get("db") or database or ""
            # An option file can name it, which the C library alone reads.
            files = not named and any(name in kwargs for name in ("read_default_file", "read_default_group"))
            return _opening(probe, self, named, ask=asked if files else None)

        def change_user(self, user=None, password=None, database=None, *args, **kwargs):
            return _opening(probe, self, database or "")

        @contextlib.contextmanager
        def ping(self, *args, **kwargs):
            """It may open the connection again, inside the C library."""
            before = self.thread_id()
            yield
            if self.thread_id() != before:
                _session(self).told = None

        _instrument(Connection, False, __init__=opening, change_user=change_user, ping=ping)
        _instrument_connection(probe, Connection, False, answered=lambda conn: conn.store_result())

    def pymysql(module):
        _instrument(module.Connection, False, connect=lambda self, sock=None: _opening(probe, self, None))
        _instrument_connection(probe, module.Connection, False)

    def aiomysql(module):
        _instrument(module.Connection, True, _connect=lambda self: _opening(probe, self, None))
        _instrument_connection(probe, module.Connection, True)

    after_import("MySQLdb.connections", mysqlclient)
    after_import("MySQLdb.cursors", lambda module: _instrument_cursor(probe, module.BaseCursor, False))
    after_import("pymysql.connections", pymysql)
    after_import("pymysql.cursors", lambda module: _instrument_cursor(probe, module.Cursor, False))
    after_import("aiomysql.connection", aiomysql)
    after_import("aiomysql.cursors", lambda module: _instrument_cursor(probe, module.Cursor, True))
    after_import("django.db.backends.mysql.base", _instrument_django)


def _instrument_django(module):
    """What Django asks a server about itself, whenever it first needs to."""
    Wrapper = module.DatabaseWrapper
    _db._own_methods(Wrapper, "is_usable")
    data = Wrapper.__dict__.get("mysql_server_data")
    if getattr(data, "func", None) is not None:
        data.func = _db._its_own_sync(data.func)
