"""The Python probe with psycopg, its pools and Django, against a Postgres
server of the test's own. Postgres will not run as root; without one these
are skipped, unless SPUL_REQUIRE_POSTGRES=1."""

import glob
import json
import os
import shutil
import subprocess
import sys
import textwrap

import pytest

from .test_servers import SRC, free_port


def postgres_bin():
    """The directory of a usable Postgres's programs, found as the
    conformance suite finds it, or ``None``."""
    if hasattr(os, "getuid") and os.getuid() == 0:
        return None
    found = [os.environ.get("SPUL_POSTGRES_BIN")]
    if shutil.which("pg_config"):
        found.append(subprocess.run(["pg_config", "--bindir"], capture_output=True, text=True).stdout.strip())
    root = os.path.join(os.environ.get("ProgramFiles", ""), "PostgreSQL") if os.name == "nt" else "/usr/lib/postgresql"
    versions = [d for d in glob.glob(os.path.join(root, "*")) if os.path.basename(d).isdigit()]
    found += [os.path.join(d, "bin") for d in sorted(versions, key=lambda d: -int(os.path.basename(d)))]
    return next((d for d in found if d and shutil.which("initdb", path=d) and shutil.which("pg_ctl", path=d)), None)


@pytest.fixture(scope="module")
def port(tmp_path_factory):
    bin = postgres_bin()
    if bin is None:
        assert os.environ.get("SPUL_REQUIRE_POSTGRES") != "1", "no usable Postgres"
        pytest.skip("no usable Postgres")
    dir = tmp_path_factory.mktemp("postgres")
    data, port = str(dir / "data"), free_port()
    initdb = ["--username", "postgres", "--auth", "trust", "--no-sync", "--encoding", "UTF8", "--locale", "C"]
    subprocess.run([shutil.which("initdb", path=bin), "--pgdata", data, *initdb], check=True, capture_output=True)
    options = "-p %d -c listen_addresses=127.0.0.1 -c fsync=off" % port
    if os.name != "nt":
        options += " -c unix_socket_directories="
    control = [shutil.which("pg_ctl", path=bin), "--pgdata", data, "--wait"]
    # The server keeps what it is given open: a pipe would not end before it.
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    subprocess.run([*control, "--log", str(dir / "log"), "--options", options, "start"], check=True, **quiet)
    yield port
    subprocess.run([*control, "--mode", "immediate", "stop"], check=True, **quiet)


PRELUDE = """
import asyncio, json, sys
sys.path.insert(0, %r)
from spul_probe import _db, _service

class Probe:
    def __init__(self):
        self.work = _service.Work([], lambda: None)
        self.records = []
    def record(self, body, t):
        self.records.append([body["statement"], body["rows"]])
    def now(self):
        return 0.0

probe = Probe()
_db.instrument_psycopg(probe)
PORT = int(sys.argv[1])
URL = "postgresql://postgres@127.0.0.1:%%d/postgres" %% PORT

def run_async(main):
    # psycopg does not run on the loop that Windows has otherwise.
    loop = asyncio.SelectorEventLoop()
    try:
        loop.run_until_complete(main)
    finally:
        loop.close()
""" % SRC


def run(port, code):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
    command = [sys.executable, "-c", PRELUDE + textwrap.dedent(code), str(port)]
    out = subprocess.run(command, capture_output=True, text=True, timeout=60, env=env)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


MANY = """
import psycopg

INSERT = "INSERT INTO items VALUES (%s)"

async def main():
    conn = await psycopg.AsyncConnection.connect(URL, autocommit=True)
    cur = conn.cursor()
    await cur.execute("CREATE TEMP TABLE items (id int PRIMARY KEY)")
    await cur.executemany(INSERT, [[i] for i in range(20000)])
    await cur.executemany(INSERT + " RETURNING id", [[i] for i in range(-5, 0)], returning=True)
    returned = [await cur.fetchone()]
    while cur.nextset():
        returned.append(await cur.fetchone())
    try:
        await cur.executemany(INSERT, [[1], [2]])
    except psycopg.errors.UniqueViolation:
        pass
    await conn.close()
    print(json.dumps([probe.records, returned, probe.work.items()]))
"""


@pytest.mark.parametrize("kind", ["async", "sync"])
def test_many_executions_are_one_query_with_all_their_rows_once_answered(port, kind):
    code = MANY + "run_async(main())"
    if kind == "sync":
        code = MANY.replace("async def", "def").replace("await ", "").replace("Async", "") + "main()"
    records, returned, left = run(port, code)
    assert records == [
        ["CREATE TEMP TABLE items (id int PRIMARY KEY)", 0],
        ["INSERT INTO items VALUES ($1)", 20000],
        ["INSERT INTO items VALUES ($1) RETURNING id", 5],
    ]
    assert returned == [[i] for i in range(-5, 0)]
    assert left == []


def test_queries_in_the_application_s_pipeline_are_left_out(port):
    out = run(
        port,
        """
        import psycopg
        with psycopg.connect(URL) as conn:
            with conn.pipeline():
                cur = conn.execute("SELECT generate_series(1, 8)")
            conn.execute("SELECT 1")
            print(json.dumps([len(cur.fetchall()), probe.records, probe.work.items()]))
        """,
    )
    assert out == [8, [["SELECT 1", 1]], []]


def test_what_a_pool_checks_a_connection_with_is_its_own(port):
    records = run(
        port,
        """
        from psycopg_pool import AsyncConnectionPool, ConnectionPool

        with ConnectionPool(URL, min_size=1, check=ConnectionPool.check_connection) as pool:
            with pool.connection() as conn:
                conn.execute("SELECT 1")

        async def main():
            async with AsyncConnectionPool(URL, min_size=1, open=False, check=AsyncConnectionPool.check_connection) as pool:
                async with pool.connection() as conn:
                    await conn.execute("SELECT 2")

        run_async(main())
        print(json.dumps(probe.records))
        """,
    )
    assert records == [["SELECT 1", 1], ["SELECT 2", 1]]


@pytest.mark.skipif(sys.version_info < (3, 12), reason="Django 6 needs Python 3.12")
@pytest.mark.parametrize("options", ["{'pool': {'min_size': 3}}", "{}"])
def test_what_django_sets_a_connection_up_and_checks_it_with_is_its_own(port, options):
    records = run(
        port,
        """
        import django
        from django.conf import settings
        database = {
            "ENGINE": "django.db.backends.postgresql",
            "NAME": "postgres", "USER": "postgres", "HOST": "127.0.0.1", "PORT": PORT,
            "TIME_ZONE": "Europe/London",
            "OPTIONS": OPTIONS,
        }
        if not database["OPTIONS"]:
            database.update(CONN_MAX_AGE=None, CONN_HEALTH_CHECKS=True)
        settings.configure(USE_TZ=True, DATABASES={"default": database})
        django.setup()
        from django.core import signals
        from django.db import connection
        for _ in range(2):
            signals.request_started.send(None)
            with connection.cursor() as cursor:
                cursor.execute("SELECT %s", [1])
            signals.request_finished.send(None)
        if connection.pool:
            connection.pool.wait()
            connection.close_pool()
        print(json.dumps(probe.records))
        """.replace("OPTIONS,", options + ","),
    )
    assert records == [["SELECT $1", 1]] * 2


def test_asyncpg_keeps_a_connection_and_waits_for_a_query_though_the_clock_moves(port):
    # A pool drops a connection that nobody has used for five minutes, and
    # this query may take one: both are real time.
    out = run(
        port,
        """
        import threading
        from spul_probe import _clock

        class Hooks:
            busy = staticmethod(lambda: False)
            begin = staticmethod(lambda id: lambda: None)
            changed = staticmethod(lambda: None)

        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)
        import asyncpg

        async def move():
            await asyncio.to_thread(clock.advance, clock.now + 600_000.0)

        async def main():
            async with asyncpg.create_pool(URL, min_size=1, max_size=1) as pool:
                before = await pool.fetchval("SELECT pg_backend_pid()")
                await move()
                same = before == await pool.fetchval("SELECT pg_backend_pid()")
                query = asyncio.ensure_future(pool.fetchval("SELECT 1 FROM pg_sleep(0.5)", timeout=60))
                await asyncio.to_thread(threading.Event().wait, 0.2)
                await move()
                print(json.dumps([same, await query]))

        asyncio.run(main())
        """,
    )
    assert out == [True, 1]


def test_asyncpg_times_the_wait_for_a_cancelled_query_by_one_clock(port):
    # A query on a connection whose last one timed out first waits for the
    # server to have heard so, and takes that from its own timeout.
    out = run(
        port,
        """
        import threading
        from spul_probe import _clock

        class Hooks:
            busy = staticmethod(lambda: False)
            begin = staticmethod(lambda id: lambda: None)
            changed = staticmethod(lambda: None)

        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)
        import asyncpg
        from asyncpg import connect_utils

        # A slow network, for what tells the server to cancel.
        cancel = connect_utils._cancel
        cancelling = asyncio.Event()

        async def slowly(**kwargs):
            cancelling.set()
            await asyncio.to_thread(threading.Event().wait, 1)
            await cancel(**kwargs)

        connect_utils._cancel = slowly

        async def main():
            connection = await asyncpg.connect(URL)
            try:
                await connection.fetchval("SELECT 1 FROM pg_sleep(20)", timeout=0.2)
            except asyncio.TimeoutError:
                pass
            await cancelling.wait()
            query = asyncio.ensure_future(connection.fetchval("SELECT 1", timeout=60))
            await asyncio.to_thread(threading.Event().wait, 0.2)
            await asyncio.to_thread(clock.advance, clock.now + 600_000.0)
            print(json.dumps(await query))

        asyncio.run(main())
        """,
    )
    assert out == 1
