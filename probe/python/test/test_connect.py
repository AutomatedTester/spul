"""Opening a database connection is work, so a service that has started and
is on its way to its first query does not look idle. Each check runs in a
fresh interpreter, as in test_install, with the real driver and a server that
takes a connection and never answers: test_postgres opens real ones."""

import json
import os
import subprocess
import sys
import textwrap

import pytest

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import asyncio, json, socket, sys, threading, time
sys.path.insert(0, %r)
from spul_probe import _db, _http, _service

class Probe:
    work = _service.Work([], lambda: None)
    def record(self, body, t):
        raise AssertionError("a connection is not a query")
    def now(self):
        return 0.0

probe = Probe()
_db.instrument_asyncpg(probe)
_db.instrument_psycopg(probe)
items = probe.work.items

server = socket.create_server(("127.0.0.1", 0))
port = server.getsockname()[1]
url = "postgresql://postgres@127.0.0.1:%%d/shop?sslmode=disable" %% port
trace = _http.parse_traceparent("00-" + "a" * 32 + "-" + "b" * 16 + "-01")

async def during(connecting):
    # The work there is once the server has been asked, and once the
    # connection has been given up.
    _http.trace.set(trace)
    task = asyncio.ensure_future(connecting)
    taken = await asyncio.get_running_loop().run_in_executor(None, server.accept)
    seen = items()
    task.cancel()
    await asyncio.gather(task, return_exceptions=True)
    return [seen, items()]
""" % SRC

OPENING = {"kind": "message", "id": "connect shop", "trace_id": "a" * 32}


def run(*code, prelude=PRELUDE):
    script = prelude + "".join(textwrap.dedent(piece) for piece in code)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("SPUL_", "PG"))}
    out = subprocess.run([sys.executable, "-c", script], capture_output=True, text=True, timeout=30, env=env)
    assert out.returncode == 0, "the script failed:\n" + out.stderr
    return json.loads(out.stdout)


#: psycopg's async connections do not run on Windows' own event loop.
MAIN = """
loop = asyncio.SelectorEventLoop()
print(json.dumps(loop.run_until_complete(main())))
"""


@pytest.mark.parametrize(
    "connecting",
    [
        "asyncpg.connect(url)",
        "asyncpg.connect(host='127.0.0.1', port=port, user='postgres', database='shop', ssl=False)",
        "psycopg.AsyncConnection.connect(url)",
        "psycopg.AsyncConnection.connect('host=127.0.0.1 user=postgres dbname=other', dbname='shop', port=port)",
    ],
)
def test_opening_a_connection_is_work_until_it_is_given_up(connecting):
    pytest.importorskip(connecting.split(".")[0])
    seen, after = run("import asyncpg, psycopg\nasync def main():\n    return await during(%s)\n" % connecting, MAIN)
    assert seen == [OPENING]
    assert after == []


@pytest.mark.parametrize(
    "connecting",
    [
        "asyncpg.create_pool(url, min_size=1)",
        "opened(psycopg_pool.AsyncConnectionPool(url, min_size=1, open=False))",
    ],
)
def test_a_pool_that_opens_a_connection_is_at_work(connecting):
    code = """
    import asyncpg, psycopg_pool
    async def opened(pool):
        try:
            await pool.open(wait=True)
        finally:
            await pool.close()
    async def wait_for(pool):
        await pool
    async def main():
        return await during(wait_for(%s))
    """
    seen, _ = run(code % connecting, MAIN)
    assert [item["id"] for item in seen] == ["connect shop"]


def test_a_pool_s_connection_is_in_no_request_s_trace():
    # The request that opened the pool may be long over.
    seen, _ = run(
        """
        import psycopg_pool
        async def main():
            pool = psycopg_pool.AsyncConnectionPool(url, min_size=1, open=False)
            async def opened():
                try:
                    await pool.open(wait=True)
                finally:
                    await pool.close()
            return await during(opened())
        """,
        MAIN,
    )
    assert seen == [{"kind": "message", "id": "connect shop"}]


def test_a_connection_with_no_database_named_is_to_the_user_s():
    out = run(
        """
        import psycopg
        async def main():
            conninfo = "host=127.0.0.1 user=app sslmode=disable port=%d" % port
            return await during(psycopg.AsyncConnection.connect(conninfo))
        """,
        MAIN,
    )
    assert out[0] == [{**OPENING, "id": "connect app"}]


def test_a_connection_opened_by_a_thread_is_work_until_it_fails():
    out = run(
        """
        import psycopg
        failed = []
        def connect():
            try:
                psycopg.connect(url)
            except psycopg.OperationalError as e:
                failed.append(type(e).__name__)
        thread = threading.Thread(target=connect)
        thread.start()
        taken, _ = server.accept()
        seen = items()
        taken.close()
        thread.join()
        print(json.dumps([seen, items(), failed]))
        """
    )
    assert out == [[{"kind": "message", "id": "connect shop"}], [], ["OperationalError"]]


def test_a_connection_that_is_refused_is_no_longer_work_and_its_error_is_the_driver_s():
    out = run(
        """
        import asyncpg, psycopg
        server.close()
        async def main():
            errors = []
            for connecting in (asyncpg.connect(url), psycopg.AsyncConnection.connect(url)):
                try:
                    await connecting
                except (OSError, psycopg.OperationalError) as e:
                    errors.append(isinstance(e, (ConnectionRefusedError, psycopg.OperationalError)))
            return [errors, items()]
        """,
        MAIN,
    )
    assert out == [[True, True], []]


def test_a_library_s_own_connection_is_not_the_service_s_work():
    seen, _ = run(
        """
        import psycopg
        async def main():
            with _db.its_own():
                return await during(psycopg.AsyncConnection.connect(url))
        """,
        MAIN,
    )
    assert seen == []


def test_a_connection_that_django_opens_is_work_while_it_is_set_up():
    pytest.importorskip("django")
    seen, after = run(
        """
        import django
        from django.conf import settings
        shop = {"ENGINE": "django.db.backends.postgresql", "HOST": "127.0.0.1", "PORT": port, "USER": "postgres", "NAME": "shop"}
        settings.configure(DATABASES={"default": {**shop, "OPTIONS": {"sslmode": "disable"}}})
        django.setup()
        from django.db import OperationalError, connection
        def connect():
            try:
                connection.ensure_connection()
            except OperationalError:
                pass
        thread = threading.Thread(target=connect)
        thread.start()
        taken, _ = server.accept()
        seen = items()
        taken.close()
        thread.join()
        print(json.dumps([seen, items()]))
        """
    )
    assert seen == [{"kind": "message", "id": "connect shop"}]
    assert after == []


CLOCK = """
import asyncio, json, os, socket, sys, threading
sys.path.insert(0, %r)
from spul_probe import _clock

class Hooks:
    busy = staticmethod(lambda: False)
    begin = staticmethod(lambda id: lambda: None)
    changed = staticmethod(lambda: None)

# As in a service, where the clock is there before the driver is.
clock = _clock.VirtualClock(1000.0, 7, Hooks())
_clock.install(clock, lambda api, detail=None: None)
import asyncpg

server = socket.create_server(("127.0.0.1", 0))
port = server.getsockname()[1]
URL = "postgresql://postgres@127.0.0.1:%%d/shop?sslmode=disable" %% port

async def move():
    # From another thread, as the daemon's commands come.
    await asyncio.to_thread(clock.advance, clock.now + 600_000.0)
""" % SRC


CONNECTING = {
    "connect": "asyncpg.connect(URL, timeout=2)",
    "acquire": "from_pool()",
    # The server says yes to TLS, and then nothing.
    "handshake": "asyncpg.connect(URL.replace('disable', 'require'), timeout=2)",
}


@pytest.mark.parametrize("loop", ["asyncio", "uvloop"])
@pytest.mark.parametrize("kind", CONNECTING)
def test_the_wait_for_an_asyncpg_connection_outlives_a_move_of_the_clock(kind, loop):
    pytest.importorskip("asyncpg")
    pytest.importorskip(loop)
    # How long a server takes is real time: ten minutes that a test moves the
    # clock are no slow server.
    code = """
    async def from_pool():
        async with asyncpg.create_pool(URL, min_size=0, max_size=1, timeout=30) as pool:
            await pool.acquire(timeout=2)

    async def main():
        task = asyncio.ensure_future(CONNECTING)
        taken, _ = await asyncio.to_thread(server.accept)
        if TLS:
            await asyncio.to_thread(taken.recv, 8)
            taken.sendall(b"S")
            await asyncio.to_thread(taken.recv, 1)
        pending = clock.state()["pending"]
        await move()
        await asyncio.to_thread(threading.Event().wait, 0.5)
        moved = task.done()
        await asyncio.to_thread(threading.Event().wait, 2.5)
        timed_out = task.done() and isinstance(task.exception(), asyncio.TimeoutError)
        print(json.dumps([pending, moved, timed_out]), flush=True)
        os._exit(0)

    import LOOP
    LOOP.run(main())
    """
    for name, value in {"CONNECTING": CONNECTING[kind], "TLS": str(kind == "handshake"), "LOOP": loop}.items():
        code = code.replace(name, value)
    pending, moved, timed_out = run(code, prelude=CLOCK)
    assert pending == 0, "a timeout of the driver's is no work of the service's"
    assert not moved, "the move ended it"
    assert timed_out, "its own timeout still ends it"
