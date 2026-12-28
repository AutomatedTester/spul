"""The Python probe records the queries psycopg runs, for sync and async
cursors, whichever way they bind their parameters. Each check runs in a
fresh interpreter, as in test_install, with psycopg's own cursors and
nothing behind them: test_postgres runs them against a real server."""

import json
import os
import subprocess
import sys
import textwrap

import pytest

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import json, sys
sys.path.insert(0, %r)
from spul_probe import _db, _http, _service
import psycopg
from psycopg import sql
from psycopg.cursor import BaseCursor

class Probe:
    def __init__(self):
        self.records = []
        self.clock = 0.0
        self.work = _service.Work([], lambda: None)
        self.busy = []
    def record(self, body, t):
        self.records.append((body, t.trace_id if t else None))
    def now(self):
        return self.clock

class Info:
    dbname = "shop"
    encoding = "utf-8"

class Connection:
    info = Info()
    adapters = psycopg.adapters
    # A real one, as psycopg's compiled part takes no other: with it, names
    # are quoted, though it connects to nothing.
    pgconn = psycopg.pq.PGconn.connect_start(b"host=127.0.0.1 port=1")

# What the server would do: the cursors' own steps, less the network.
def _execute_gen(self, query, params=None, *, prepare=None, binary=None):
    probe.busy.append(probe.work.items())
    probe.clock += 3
    yield "waiting for the server"
    if query == "fails":
        raise psycopg.OperationalError("gone")
    self._rowcount = 2

BaseCursor._execute_gen = _execute_gen
probe = Probe()
_db.instrument_psycopg(probe)

def cursor(kind):
    c = kind.__new__(kind)
    c._conn = Connection()
    c._rowcount = -1
    c._adapters = psycopg.adapters
    return c

def execute(kind, *args, **kwargs):
    list(cursor(kind)._execute_gen(*args, **kwargs))
    return probe.records[-1][0]["statement"]
""" % SRC


def run(code, prelude=PRELUDE):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    out = subprocess.run(
        [sys.executable, "-c", prelude + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=30,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return json.loads(out.stdout)


def test_a_query_is_work_in_its_trace_until_answered_and_then_recorded():
    records, busy, left = run(
        """
        _http.trace.set(_http.parse_traceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"))
        execute(psycopg.AsyncCursor, "SELECT 1")
        print(json.dumps([probe.records, probe.busy, probe.work.items()]))
        """
    )
    trace_id = "a21624277586e6a45bcb144877366f07"
    assert records == [[{"kind": "query", "database": "shop", "statement": "SELECT 1", "rows": 2, "duration_ms": 3}, trace_id]]
    assert busy == [[{"kind": "message", "id": "query shop: SELECT 1", "trace_id": trace_id}]]
    assert left == []


def test_a_statement_has_the_server_s_placeholders_however_it_binds_its_parameters():
    statements = run(
        """
        q = "SELECT  '%%', name FROM items WHERE id > %s AND id < %s"
        named = "SELECT %(a)s, %(b)s, %(a)s"
        print(json.dumps([
            execute(psycopg.Cursor, q, [1, 9]),
            # As Django binds: written into the text it sends, which would
            # make each value another statement.
            execute(psycopg.ClientCursor, q, [1, 9]),
            execute(psycopg.Cursor, named, {"a": 1, "b": 2}),
            execute(psycopg.ClientCursor, named, {"a": 1, "b": 2}),
            execute(psycopg.Cursor, b"SELECT %s", (1,)),
            execute(psycopg.RawCursor, "SELECT $1 %% 2", (1,)),
            # Without parameters nothing is a placeholder.
            execute(psycopg.Cursor, "SELECT 5 % 2"),
            execute(psycopg.Cursor, sql.SQL("SELECT {} FROM items").format(sql.Placeholder()), [1]),
        ]))
        """
    )
    assert statements == [
        "SELECT '%', name FROM items WHERE id > $1 AND id < $2",
        "SELECT '%', name FROM items WHERE id > $1 AND id < $2",
        "SELECT $1, $2, $1",
        "SELECT $1, $2, $1",
        "SELECT $1",
        "SELECT $1 %% 2",
        "SELECT 5 % 2",
        "SELECT $1 FROM items",
    ]


@pytest.mark.skipif(sys.version_info < (3, 14), reason="template strings came with Python 3.14")
def test_a_template_string_s_values_are_its_parameters_and_its_names_are_not():
    statements = run(
        """
        table, id, more = "items", 7, t"name = {'mug'}"
        print(json.dumps([
            execute(psycopg.Cursor, t"SELECT * FROM {table:i} WHERE id = {id} AND {more:q}"),
            execute(psycopg.Cursor, t"SELECT * FROM items WHERE name LIKE 'a%' AND id = {id}"),
        ]))
        """
    )
    assert statements == [
        'SELECT * FROM "items" WHERE id = $1 AND name = $2',
        "SELECT * FROM items WHERE name LIKE 'a%' AND id = $1",
    ]


def test_django_s_savepoints_are_the_same_in_every_run():
    statements = run(
        """
        print(json.dumps([
            execute(psycopg.Cursor, 'SAVEPOINT "s139761488897856_x1"'),
            execute(psycopg.Cursor, 'RELEASE SAVEPOINT "s139761488897856_x12"'),
            execute(psycopg.Cursor, 'ROLLBACK TO SAVEPOINT "s139761488897856_x3"'),
            execute(psycopg.Cursor, 'SAVEPOINT "mine"'),
        ]))
        """
    )
    assert statements == ['SAVEPOINT "s_x"', 'RELEASE SAVEPOINT "s_x"', 'ROLLBACK TO SAVEPOINT "s_x"', 'SAVEPOINT "mine"']


def test_a_query_that_fails_is_not_recorded_nor_left_as_work():
    out = run(
        """
        try:
            execute(psycopg.Cursor, "fails")
        except psycopg.OperationalError as e:
            print(json.dumps([str(e), probe.records, probe.work.items()]))
        """
    )
    assert out == ["gone", [], []]


CONNECT = {
    "Connection": "psycopg.Connection.connect(conninfo)",
    # Without its compiled part, which never had the virtual clock.
    "Connection in Python": "psycopg.Connection.connect(conninfo)",
    "AsyncConnection": "run(psycopg.AsyncConnection.connect(conninfo))",
    # Until one of a pool's connections is free.
    "ConnectionPool": "psycopg_pool.ConnectionPool(conninfo, open=True).getconn(timeout=2)",
    "AsyncConnectionPool": "run(from_pool())",
    "AsyncNullConnectionPool": "run(from_null_pool())",
}


@pytest.mark.parametrize("kind", CONNECT)
def test_the_wait_for_a_connection_outlives_a_move_of_the_clock(kind):
    # The server answers in real time, so how long to wait for it is real
    # time too: a minute that a test moves the clock is no slow server.
    moved, error, took = run(
        """
        import asyncio, json, os, socket, sys, threading
        IMPL
        sys.path.insert(0, SRC)
        from spul_probe import _clock

        class Hooks:
            busy = staticmethod(lambda: False)
            begin = staticmethod(lambda id: lambda: None)
            changed = staticmethod(lambda: None)

        # As in a service, where the clock is there before psycopg is.
        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)
        import psycopg, psycopg_pool

        server = socket.create_server(("127.0.0.1", 0))
        conninfo = "host=127.0.0.1 port=%d user=postgres sslmode=disable connect_timeout=2" % server.getsockname()[1]
        ended = []

        def run(connecting):
            asyncio.SelectorEventLoop().run_until_complete(connecting)

        async def from_pool():
            pool = psycopg_pool.AsyncConnectionPool(conninfo, open=False)
            await pool.open()
            await pool.getconn(timeout=2)

        async def from_null_pool():
            pool = psycopg_pool.AsyncNullConnectionPool(conninfo, open=False)
            await pool.open(wait=True, timeout=2)

        def connect():
            began = _clock._real_monotonic()
            try:
                CONNECT
            except psycopg.OperationalError as e:
                ended.append(type(e).__name__)
            ended.append(_clock._real_monotonic() - began)

        thread = threading.Thread(target=connect, daemon=True)
        thread.start()
        taken = server.accept()
        clock.advance(61_000.0)
        thread.join(0.5)
        moved = list(ended)
        thread.join(10)
        print(json.dumps([moved, *(ended or ["still connecting", 0])]), flush=True)
        os._exit(0)  # Without waiting for the pool's own threads.
        """.replace("CONNECT", CONNECT[kind])
        .replace("SRC", repr(SRC))
        .replace("IMPL", "os.environ['PSYCOPG_IMPL'] = 'python'" if "Python" in kind else ""),
        prelude="",
    )
    assert moved == [], "the move ended it"
    assert error == ("PoolTimeout" if "Pool" in kind else "ConnectionTimeout")
    assert 1.5 < took < 9


def test_listening_for_a_while_is_timed_by_one_clock():
    # psycopg works out what is left of the time in one module and waits in
    # another: on two clocks, each notification would start the time again.
    heard, less_each_time = run(
        """
        import asyncio, json, sys, threading
        sys.path.insert(0, SRC)
        from spul_probe import _clock

        class Hooks:
            busy = staticmethod(lambda: False)
            begin = staticmethod(lambda id: lambda: None)
            changed = staticmethod(lambda: None)

        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)
        import psycopg

        class Listening:
            # A connection to a server that has a notification every 0.3 s.
            _notify_handlers = _notifies_backlog = None
            lock = asyncio.Lock()
            class pgconn:
                _encoding = "utf-8"
            async def wait(self, generator, timeout):
                waits.append(timeout)
                await asyncio.to_thread(threading.Event().wait, 0.3)
                if len(waits) == 2:
                    await asyncio.to_thread(clock.advance, clock.now + 61_000.0)
                return [note]

        class note:
            relname = extra = b"job"
            be_pid = 1

        waits = []

        async def listen():
            return [n async for n in psycopg.AsyncConnection.notifies(Listening(), timeout=2, stop_after=20)]

        heard = asyncio.run(listen())
        print(json.dumps([len(heard), waits[-1] < 1.5]))
        """.replace("SRC", repr(SRC)),
        prelude="",
    )
    assert 3 <= heard < 20, "two seconds' worth"
    assert less_each_time
