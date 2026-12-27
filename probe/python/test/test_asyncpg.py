"""The Python probe records the queries asyncpg runs. Each check runs in a
fresh interpreter, as in test_install, against a stand-in for
``asyncpg.connection`` that keeps asyncpg's own method names: the
conformance suite runs the real driver against a real Postgres."""

import json
import os
import subprocess
import sys
import textwrap

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import asyncio, collections, json, sys, types
sys.path.insert(0, %r)
from spul_probe import _db, _http, _service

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

probe = Probe()
Params = collections.namedtuple("Params", "user database")

class Connection:
    # asyncpg's Connection, as far as the probe uses it: __execute answers
    # every fetch and execute with arguments, and execute without them
    # runs a simple query and answers its status.
    def __init__(self, rows=(), status=b"SELECT 0", fail=None):
        self._params = Params("postgres", "shop")
        self.rows = list(rows)
        self.status = status
        self.fail = fail
    async def _execute(self, query, args, limit, timeout, *, return_status=False):
        result, _ = await self.__execute(query, args, limit, timeout, return_status=return_status)
        return result
    async def __execute(self, query, args, limit, timeout, *, return_status=False, ignore_custom_codec=False, record_class=None):
        probe.busy.append(probe.work.items())
        probe.clock += 3
        if self.fail:
            raise self.fail
        if return_status:
            return (self.rows, self.status, True), None
        return self.rows, None
    async def reset(self, *, timeout=None):
        await self.execute("RESET ALL")
    async def _introspect_types(self, typeoids, timeout):
        return await self.__execute("SELECT typname FROM pg_type WHERE oid = any($1)", [typeoids], 0, timeout)
    async def execute(self, query, *args, timeout=None):
        if not args:
            probe.busy.append(probe.work.items())
            probe.clock += 2
            return self.status.decode()
        _, status, _ = await self._execute(query, args, 0, timeout, return_status=True)
        return status.decode()

class PreparedStatement:
    def __init__(self, connection, query):
        self._connection = connection
        self._query = query
        self._last_status = None
    async def fetch(self, *args):
        return await self.__bind_execute(args, 0, None)
    async def __bind_execute(self, args, limit, timeout):
        probe.busy.append(probe.work.items())
        probe.clock += 4
        if self._connection.fail:
            raise self._connection.fail
        self._last_status = self._connection.status
        return self._connection.rows

connection = types.ModuleType("asyncpg.connection")
connection.Connection = Connection
_db.instrument_asyncpg_connection(probe, connection)
prepared_stmt = types.ModuleType("asyncpg.prepared_stmt")
prepared_stmt.PreparedStatement = PreparedStatement
_db.instrument_asyncpg_prepared(probe, prepared_stmt)
""" % SRC


def run(*code, timeout=30):
    """Runs the pieces of ``code`` after the prelude; returns its stdout,
    failing on error."""
    script = PRELUDE + "".join(textwrap.dedent(piece) for piece in code)
    out = subprocess.run(
        [sys.executable, "-c", script],
        capture_output=True,
        text=True,
        timeout=timeout,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return out.stdout.strip()


def test_a_fetch_is_recorded_with_its_statement_rows_and_duration():
    out = run(
        """
        async def main():
            conn = Connection(rows=[1, 2], status=b"SELECT 2")
            rows = await conn._execute("SELECT id\\n   FROM items\\tWHERE id > $1 ", [1], 0, None)
            print(json.dumps([rows, probe.records]))
        asyncio.run(main())
        """
    )
    rows, records = json.loads(out)
    assert rows == [1, 2], "the caller gets the rows, not the status"
    assert records == [
        [
            {"kind": "query", "database": "shop", "statement": "SELECT id FROM items WHERE id > $1", "rows": 2, "duration_ms": 3},
            None,
        ]
    ]


def test_rows_count_the_rows_a_statement_changed():
    out = run(
        """
        async def main():
            conn = Connection(status=b"UPDATE 2")
            status = await conn.execute("UPDATE items SET name = $1", "x")
            inserted = Connection(status=b"INSERT 0 3")
            await inserted._execute("INSERT INTO items SELECT * FROM old", [], 0, None)
            created = Connection(status=b"CREATE TABLE")
            await created.execute("CREATE TABLE t (id int)", 1)
            print(json.dumps([status, [b["rows"] for b, _ in probe.records]]))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == ["UPDATE 2", [2, 3, 0]]


def test_an_execute_without_arguments_is_recorded_once():
    out = run(
        """
        async def main():
            conn = Connection(status=b"DELETE 4")
            status = await conn.execute("DELETE FROM items")
            print(json.dumps([status, probe.records]))
        asyncio.run(main())
        """
    )
    status, records = json.loads(out)
    assert status == "DELETE 4"
    assert records == [
        [{"kind": "query", "database": "shop", "statement": "DELETE FROM items", "rows": 4, "duration_ms": 2}, None]
    ]


def test_a_query_is_recorded_in_the_trace_of_the_request_it_serves():
    out = run(
        """
        async def main():
            _http.trace.set(_http.parse_traceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"))
            await Connection(status=b"SELECT 0").execute("SELECT 1")
            print(json.dumps([t for _, t in probe.records]))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == ["a21624277586e6a45bcb144877366f07"]


def test_a_query_that_fails_is_not_recorded_and_its_error_reaches_the_caller():
    out = run(
        """
        async def main():
            conn = Connection(fail=ValueError("no such table"))
            try:
                await conn._execute("SELECT * FROM nothing", [], 0, None)
            except ValueError as e:
                print(json.dumps([str(e), probe.records]))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == ["no such table", []]


def test_a_query_is_work_while_it_runs_in_the_trace_it_serves():
    out = run(
        """
        async def main():
            _http.trace.set(_http.parse_traceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"))
            await Connection(status=b"SELECT 1")._execute("SELECT  1", [], 0, None)
            await Connection(status=b"SELECT 1").execute("SELECT 2")
            print(json.dumps([probe.busy, probe.work.items()]))
        asyncio.run(main())
        """
    )
    busy, after = json.loads(out)
    trace = "a21624277586e6a45bcb144877366f07"
    assert busy == [
        [{"kind": "message", "id": "query shop: SELECT 1", "trace_id": trace}],
        [{"kind": "message", "id": "query shop: SELECT 2", "trace_id": trace}],
    ]
    assert after == []


def test_a_query_that_fails_is_no_longer_work():
    out = run(
        """
        async def main():
            try:
                await Connection(fail=ValueError("gone"))._execute("SELECT 1", [], 0, None)
            except ValueError:
                pass
            print(json.dumps(probe.work.items()))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == []


def test_the_queries_asyncpg_runs_for_itself_are_neither_work_nor_recorded():
    out = run(
        """
        async def main():
            conn = Connection(status=b"RESET")
            await conn.reset()
            await conn._introspect_types([23], None)
            await conn.execute("SELECT 1")
            print(json.dumps([probe.busy, [b["statement"] for b, _ in probe.records]]))
        asyncio.run(main())
        """
    )
    busy, statements = json.loads(out)
    assert busy == [[], [], [{"kind": "message", "id": "query shop: SELECT 1"}]]
    assert statements == ["SELECT 1"]


def test_asyncpg_is_instrumented_when_it_is_imported():
    out = run(
        """
        sys.modules.pop("asyncpg.connection", None)
        _db.instrument_asyncpg(probe)
        import asyncpg
        print(asyncpg.connection.Connection._execute.__module__, getattr(asyncpg.connection.Connection, "_Connection__execute").__module__)
        """
    )
    assert out == "asyncpg.connection spul_probe._db"


def test_whitespace_inside_a_quoted_literal_or_name_stays_as_it_is():
    out = run(
        r"""
        async def main():
            await Connection(status=b"SELECT 0").execute("SELECT  \"a  b\" FROM t\n WHERE name = 'x  ''y''\tz'  AND n > 1")
            print(json.dumps(probe.records[0][0]["statement"]))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == "SELECT \"a  b\" FROM t WHERE name = 'x  ''y''\tz' AND n > 1"


def test_a_pool_reset_of_its_own_is_not_recorded():
    out = run(
        """
        async def _reset(self):
            await self.execute("ROLLBACK")
        Connection._reset = _reset
        _db.instrument_asyncpg_connection(probe, connection)
        async def main():
            await Connection(status=b"ROLLBACK")._reset()
            print(json.dumps(probe.records))
        asyncio.run(main())
        """
    )
    assert json.loads(out) == []


def test_a_prepared_statement_is_recorded_each_time_it_runs():
    # As SQLAlchemy runs every statement through asyncpg.
    out = run(
        """
        async def main():
            statement = PreparedStatement(Connection([1, 2], b"SELECT 2"), "SELECT  id FROM items WHERE id > $1")
            await statement.fetch(1)
            try:
                await PreparedStatement(Connection(fail=RuntimeError("gone")), "SELECT 1").fetch()
            except RuntimeError:
                pass

        asyncio.run(main())
        print(json.dumps([probe.records, probe.busy, probe.work.items()]))
        """
    )
    records, busy, left = json.loads(out)
    statement = "SELECT id FROM items WHERE id > $1"
    assert records == [[{"kind": "query", "database": "shop", "statement": statement, "rows": 2, "duration_ms": 4}, None]]
    assert busy[0] == [{"kind": "message", "id": "query shop: " + statement}]
    assert left == []
