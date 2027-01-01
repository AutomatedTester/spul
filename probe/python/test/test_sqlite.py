"""What the Python probe leaves as it was of ``sqlite3``, and what it records
at the edges. The conformance suite has the rest, through each library. Each
check runs in a fresh interpreter, as in test_install."""

import json
import os
import subprocess
import sys
import textwrap

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import gc, json, os, sys, tempfile, threading
sys.path.insert(0, %r)
from spul_probe import _service, _sqlite, _ws

class Clock:
    now = 946684800000.0

class Probe:
    clock = Clock()
    def __init__(self):
        self.records = []
        self.work = _service.Work([], lambda: None)
    def record(self, body, t):
        self.records.append([body["statement"], body["rows"]])
    def escaped(self, *a):
        raise AssertionError(a)
    def now(self):
        return self.clock.now

probe = Probe()
_sqlite.instrument(probe)
import sqlite3
""" % SRC


def run(code):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    out = subprocess.run(
        [sys.executable, "-c", PRELUDE + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=30,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return json.loads(out.stdout)


def test_a_class_of_the_services_own_is_what_connect_makes():
    kinds = run(
        """
        class Mine(sqlite3.Connection):
            def cursor(self, factory=None):
                return super().cursor(factory or Rows)
        class Rows(sqlite3.Cursor):
            pass
        named = sqlite3.connect(":memory:", factory=Mine)
        placed = sqlite3.connect(":memory:", 5.0, 0, None, True)
        print(json.dumps([
            type(named).__name__, type(named.execute("SELECT 1")).__name__, probe.records,
            type(placed) is sqlite3.Connection, placed.isolation_level,
            isinstance(placed.cursor(), sqlite3.Cursor), repr(sqlite3.Connection),
        ]))
        named.close(), placed.close()
        """
    )
    assert kinds == ["Mine", "Rows", [["SELECT 1", 0]], True, None, True, "<class 'sqlite3.Connection'>"]


def test_a_query_is_recorded_once_the_service_is_done_with_it():
    records = run(
        """
        db = sqlite3.connect(":memory:")
        read = "SELECT value FROM json_each('[1, 2]')"
        db.execute(read + " -- all").fetchall()
        db.execute(read + " -- one").fetchone()
        for row in db.execute(read + " -- loop"):
            db.execute("SELECT 1").fetchone()
        closed = db.execute(read + " -- closed")
        closed.close()
        failed = db.execute("SELECT json(value) FROM json_each('[\\"1\\", \\"{\\"]')")
        try:
            list(failed)
        except sqlite3.OperationalError:
            pass
        failed.close()
        db.execute("CREATE TABLE a (b)")
        db.executemany("INSERT INTO a VALUES (?)", [(1,), (2,)])
        print(json.dumps(probe.records))
        db.close()
        """
    )
    read = "SELECT value FROM json_each('[1, 2]')"
    assert records == [
        [read + " -- all", 2],
        [read + " -- one", 1],
        ["SELECT 1", 1],
        ["SELECT 1", 1],
        [read + " -- loop", 2],
        [read + " -- closed", 0],
        ["CREATE TABLE a (b)", 0],
        ["INSERT INTO a VALUES (?)", 2],
    ]


def test_each_thread_has_the_time():
    assert run(
        """
        db = sqlite3.connect(":memory:", check_same_thread=False)
        told = []
        ask = lambda: told.append(db.execute("SELECT datetime('now')").fetchone()[0])
        for _ in range(2):
            thread = threading.Thread(target=ask)
            thread.start()
            thread.join()
        print(json.dumps(told))
        db.close()
        """
    ) == ["2000-01-01 00:00:00"] * 2


def test_a_file_is_named_by_its_path():
    assert run(
        """
        dir = os.path.realpath(tempfile.mkdtemp())
        path = os.path.join(dir, "a b.sqlite3")
        os.chdir(dir)
        names = []
        for given, uri in [("a b.sqlite3", False), (path.encode(), False), ("file:a%20b.sqlite3?mode=rwc", True)]:
            db = sqlite3.connect(given, uri=uri)
            names.append(db._spul_file == path)
            db.close()
        print(json.dumps(names))
        """
    ) == [True] * 3


def test_a_query_that_the_collector_ends_is_sent_after_what_is_being_sent():
    sent = run(
        """
        class Pipe:
            sent = []
            def sendall(self, data):
                self.sent.append(data)
                if len(self.sent) == 1:
                    socket.send("within")
                    self.sent.append(b"the end of the first")
        socket = _ws.Socket(Pipe())
        frame, _ws._frame = _ws._frame, lambda opcode, payload: payload
        socket.send("first")
        print(json.dumps([data.decode() for data in Pipe.sent]))
        """
    )
    assert sent == ["first", "the end of the first", "within"]


def test_rows_read_in_blocks_are_counted_to_the_last():
    """As aiosqlite, Django's ``iterator`` and SQLAlchemy's streams read them."""
    records = run(
        """
        db = sqlite3.connect(":memory:")
        rows = db.execute("SELECT value FROM json_each('[1, 2, 3, 4, 5]')")
        while rows.fetchmany(2):
            db.execute("SELECT 1").fetchall()
        print(json.dumps(probe.records[-2]))
        """
    )
    assert records == ["SELECT value FROM json_each('[1, 2, 3, 4, 5]')", 5]


def test_the_time_is_told_whatever_turns_trust_in_the_schema_off():
    times = run(
        """
        from spul_probe import _db
        db = sqlite3.connect(":memory:", isolation_level=None)
        db.execute("CREATE TABLE t (at DEFAULT CURRENT_TIMESTAMP, n)")
        add = "INSERT INTO t (n) VALUES (1)"
        # As Django's own, on opening one.
        token = _db._internal.set("django")
        db.executescript("PRAGMA journal_mode = WAL; PRAGMA trusted_schema=OFF;")
        _db._internal.reset(token)
        db.execute(add)
        db.executescript("PRAGMA main.trusted_schema(0); " + add)
        db.executescript("SELECT 1; pragma trusted_schema = 'no'; " + add)
        if hasattr(db, "setconfig"):
            db.setconfig(sqlite3.SQLITE_DBCONFIG_TRUSTED_SCHEMA, False)
        db.execute(add)
        print(json.dumps([list(r) for r in db.execute("SELECT DISTINCT at FROM t")]))
        """
    )
    assert times == [["2000-01-01 00:00:00"]]


def test_a_thread_that_ends_leaves_no_connection_open():
    seen = run(
        """
        import warnings
        warnings.simplefilter("always")
        seen = []
        sys.unraisablehook = lambda it: seen.append(str(it.exc_value))
        warnings.showwarning = lambda message, *a, **k: seen.append(str(message))
        def ask():
            db = sqlite3.connect(":memory:")
            seen.append(db.execute("SELECT date(x'6e6f77')").fetchone()[0])
            db.close()
        thread = threading.Thread(target=ask)
        thread.start(), thread.join()
        del thread
        gc.collect()
        print(json.dumps(seen))
        """
    )
    assert seen == ["2000-01-01"]


def test_a_call_to_aiosqlite_that_is_given_up_is_work_until_it_is_over():
    seen = run(
        """
        import asyncio, aiosqlite
        started, go = threading.Event(), threading.Event()
        def slow():
            started.set()
            go.wait(10)
        def work():
            return [item["id"] for item in probe.work.items()]
        async def main():
            async with aiosqlite.connect(":memory:") as db:
                await db.create_function("slow", 0, slow)
                asked = asyncio.ensure_future(db.execute("SELECT slow()"))
                while not started.is_set():
                    await asyncio.sleep(0)
                queued = asyncio.ensure_future(db.execute("SELECT 2"))
                await asyncio.sleep(0)
                for call in (asked, queued):
                    call.cancel()
                await asyncio.gather(asked, queued, return_exceptions=True)
                during = len(work())
                go.set()
                await db.execute("SELECT 3")
                return [during, len(work())]
        print(json.dumps(asyncio.run(main())))
        """
    )
    assert seen == [2, 0]


def test_text_that_speaks_of_trust_in_the_schema_stays_as_it_is():
    texts = run(
        """
        db = sqlite3.connect(":memory:")
        db.execute("CREATE TABLE t (a)")
        said = "INSERT INTO t VALUES ('it''s PRAGMA trusted_schema = OFF')"
        db.execute(said)
        db.executescript(said + "; /* ' */ PRAGMA trusted_schema = OFF;")
        print(json.dumps([r[0] for r in db.execute("SELECT a FROM t")] + [db.execute("PRAGMA trusted_schema").fetchone()[0]]))
        """
    )
    assert texts == ["it's PRAGMA trusted_schema = OFF"] * 2 + [1]
