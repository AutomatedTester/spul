"""The Python probe with Procrastinate's jobs, queued in a web process and run
by ``procrastinate worker`` in another. Each check starts both for real,
against a Postgres server of the test's own, whose clock is the real one,
with a daemon played by the test."""

import asyncio
import json
import os
import subprocess
import sys
import textwrap

from .test_postgres import port  # noqa: F401 - a fixture
from .test_servers import HEADER, SRC, START, TRACE_ID, UVICORN, Daemon, Server, get, needs, until, write

pytestmark = needs("procrastinate")

MINUTES = 60_000

#: psycopg's async connections do not run on the loop uvicorn picks on Windows.
WEB = [*UVICORN, *(["--loop", "asyncio:SelectorEventLoop"] if sys.platform == "win32" else [])]

APP = """
import json, os, sys
import psycopg
from procrastinate import App, PsycopgConnector, RetryStrategy, SyncPsycopgConnector
from procrastinate.utils import utcnow

URL = os.environ["DATABASE_URL"]

async def discard(connection):
    await connection.set_autocommit(True)
    await connection.execute("DISCARD ALL")
    await connection.set_autocommit(False)

pool = {"reset": discard} if os.path.exists("discard") else {}
jobs = App(connector=PsycopgConnector(conninfo=URL, **pool))

def note(name, value):
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), name), "a") as f:
        f.write(json.dumps(value) + "\\n")

@jobs.task(retry=RetryStrategy(max_attempts=1, wait=600))
def send_receipt(order):
    from spul_probe import _clock, _db, _http
    trace = _http.trace.get()
    note("ran", [order, trace.trace_id if trace else None, _db._internal.get(), _clock.own_time.get()])
    if order.startswith("fails"):
        raise RuntimeError("the mail provider is down")

@jobs.task
async def give_up(order):
    note("ran", [order])
    raise RuntimeError("no")

@jobs.task
async def slow(order):
    import asyncio
    await asyncio.sleep(60)

@jobs.task
async def call_off(order):
    await jobs.job_manager.cancel_job_by_id_async(order)

@jobs.periodic(cron="*/30 * * * *")
@jobs.task
async def tidy(timestamp):
    note("ran", ["tidy", timestamp])

async def app(scope, receive, send):
    if scope["type"] == "lifespan":
        async with jobs.open_async():
            await receive()
            await send({"type": "lifespan.startup.complete"})
            await receive()
            await send({"type": "lifespan.shutdown.complete"})
            return
    name = scope["path"][1:]
    if name.startswith("pool-"):
        await send_receipt.defer_async(order=name)
    elif name == "slow":
        await slow.defer_async(order=name)
    elif name.startswith("locked-"):
        await send_receipt.configure(lock="till").batch_defer_async(*[{"order": name + str(i)} for i in range(6)])
    elif name == "give-up":
        await give_up.defer_async(order=name)
    elif name.startswith("again-"):
        await jobs.job_manager.retry_job_by_id_async(int(name[6:]), utcnow())
    elif name == "kept":
        # For a queue that no worker looks at.
        await send_receipt.configure(queue="kept").defer_async(order=name)
    elif name.startswith("call-off-"):
        await call_off.defer_async(order=int(name[9:]))
    elif name.startswith("cancel-"):
        how, id = name[7:].split("-")
        cancel = jobs.job_manager.cancel_job_by_id_async
        if how in ("sync", "undone"):
            with psycopg.connect(URL) as connection:
                jobs.job_manager.cancel_job_by_id(int(id), connection=connection)
                if how == "undone":
                    connection.rollback()
        elif how == "async":
            async with await psycopg.AsyncConnection.connect(URL) as connection:
                await cancel(int(id), abort=True, connection=connection)
        elif how == "blind":
            # The probe cannot read the row, in a transaction that goes on.
            with psycopg.connect(URL) as connection:
                connection.execute("ALTER TABLE procrastinate_jobs RENAME COLUMN lock_mode TO mode")
                assert jobs.job_manager.cancel_job_by_id(int(id), connection=connection)
                connection.execute("ALTER TABLE procrastinate_jobs RENAME COLUMN mode TO lock_mode")
        elif how == "own":
            with jobs.with_connector(SyncPsycopgConnector(conninfo=URL)).open() as own:
                own.job_manager.cancel_job_by_id(int(id))
        elif how == "both":
            await cancel(int(id), abort=True, delete_job=True)
        else:
            await cancel(int(id), abort=how == "abort", delete_job=how == "delete")
    elif name == "changed-mind":
        with psycopg.connect(URL) as connection:
            id = send_receipt.configure(queue="kept", connection=connection).defer(order=name)
            jobs.job_manager.cancel_job_by_id(id, connection=connection)
    elif name == "many":
        await send_receipt.batch_defer_async({"order": "one"}, {"order": "two"})
    else:
        with psycopg.connect(URL) as connection:
            send_receipt.configure(connection=connection).defer(order=name)
            if name == "refused":
                try:
                    connection.execute("INSERT INTO paid VALUES (1), (1)")
                    connection.commit()
                except psycopg.errors.UniqueViolation:
                    pass
            if name == "by-hand":
                connection.execute("ROLLBACK")
                send_receipt.configure(connection=connection).defer(order="by-statement")
                connection.execute("COMMIT")
            if name == "rolled-back":
                connection.rollback()
        if name == "by-block":
            with psycopg.connect(URL, autocommit=True) as connection, connection.transaction():
                send_receipt.configure(connection=connection).defer(order="in-block")
    await send({"type": "http.response.start", "status": 200, "headers": []})
    await send({"type": "http.response.body", "body": b"ordered"})
"""


def clean(**more):
    return {**{k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}, **more}


class Shop:
    """The web process and its worker, on a database of their own."""

    def __init__(self, dir, port, *worker, user="postgres", app=APP):
        self.dir = dir
        self.options = worker
        self.user = user
        server = "postgresql://postgres@127.0.0.1:%d/" % port
        self.name = "shop_%d" % os.getpid()
        self.server = server + "postgres"
        self.url = server + self.name
        write(dir, app=app)
        self.sql(self.server, "DROP DATABASE IF EXISTS " + self.name)
        self.sql(self.server, "CREATE DATABASE " + self.name)
        self.sql(self.url, "CREATE TABLE paid (id int UNIQUE DEFERRABLE INITIALLY DEFERRED)")
        schema = [sys.executable, "-m", "procrastinate", "--app", "app.jobs", "schema", "--apply"]
        subprocess.run(schema, cwd=dir, check=True, env=clean(DATABASE_URL=self.url), capture_output=True)

    def sql(self, url, statement):
        import psycopg

        with psycopg.connect(url, autocommit=True) as connection:
            cursor = connection.execute(statement)
            return cursor.fetchall() if cursor.description else None

    async def tidied(self, times, timeout=15):
        """Waits until the periodic job has run ``times`` times."""
        try:
            await until(lambda: len(self.jobs("app.tidy")) == 3 * times, "the periodic job", timeout)
        except AssertionError as e:
            seen = [self.jobs("app.tidy"), self.ran(), self.daemon.processes[1].work(), (self.dir / "worker.txt").read_text()]
            raise AssertionError("%s: jobs %s, ran %s, work %s, log:\n%s" % (e, *seen)) from None

    async def __aenter__(self):
        os.environ["DATABASE_URL"] = self.url
        self.daemon = await Daemon().__aenter__()
        self.web = await Server(self.daemon, self.dir, *WEB).__aenter__()
        env = clean(PYTHONPATH=SRC, SPUL_PROBE_URL=self.daemon.url, SPUL_PROBE_TOKEN="t", SPUL_SERVICE="shop")
        self.log = open(self.dir / "worker.txt", "w")
        if self.user != "postgres":
            env["DATABASE_URL"] = self.url.replace("postgres@", self.user + "@")
        args = [sys.executable, "-m", "procrastinate", "--app", "app.jobs", "worker", *self.options]
        self.worker = subprocess.Popen(args, cwd=self.dir, env=env, stdout=self.log, stderr=self.log)
        await until(lambda: len(self.daemon.processes) == 2, "the worker to connect")
        return self

    async def __aexit__(self, *exc):
        self.worker.kill()
        self.worker.wait()
        self.log.close()
        await self.web.__aexit__()
        await self.daemon.__aexit__()
        self.sql(self.server, "DROP DATABASE %s WITH (FORCE)" % self.name)
        del os.environ["DATABASE_URL"]

    async def order(self, name, traceparent=HEADER):
        headers = {"traceparent": traceparent} if traceparent else {}
        assert (await get(self.web.url, "/" + name, **headers))[0] == 200, self.web.output()

    def records(self, which=(0, 1)):
        return [m for i in which for m in self.daemon.processes[i].messages if m["type"] == "record"]

    def jobs(self, job="app.send_receipt"):
        """The jobs' records, as (process, phase, error, trace), in each process's order."""
        return [
            (which, m["body"]["phase"], m["body"].get("error"), m["origin"].get("trace_id"))
            for i, which in enumerate(("web", "worker"))
            for m in self.records([i])
            if m["body"]["kind"] == "job" and m["body"]["job"] == job
        ]

    def ran(self):
        file = self.dir / "ran"
        return [json.loads(line) for line in file.read_text().splitlines()] if file.exists() else []


def test_a_job_runs_in_the_trace_of_the_request_that_queued_it(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            for count, name in enumerate(["sent", "pool-sent"], 1):
                await shop.order(name)
                await until(lambda: len(shop.jobs()) == 3 * count, "the records of " + name)
            assert sorted(shop.jobs()) == [
                *[("web", "queued", None, TRACE_ID)] * 2,
                *[("worker", "finished", None, TRACE_ID)] * 2,
                *[("worker", "started", None, TRACE_ID)] * 2,
            ]
            assert shop.ran() == [["sent", TRACE_ID, False, False], ["pool-sent", TRACE_ID, False, False]]
            web, worker = shop.daemon.processes
            queued = next(i for m in web.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            ran = next(i for m in worker.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            assert queued == {**ran, "queued": True}
            assert ran == {"kind": "job", "id": "default 1", "detail": "app.send_receipt", "trace_id": TRACE_ID}
            await until(lambda: worker.work() == [], "the worker to be idle")
            # It looks for jobs, and says it is alive, by itself.
            assert worker.due() is None
            assert [m["body"]["statement"] for m in shop.records([1]) if m["body"]["kind"] == "query"] == []
            assert not [m for p in (web, worker) for m in p.messages if m["type"] == "escaped"]
            # What carries the trace is the probe's own.
            await shop.order("many")
            await until(lambda: len(shop.ran()) == 4, "both jobs")
            assert [run[:2] for run in shop.ran()[2:]] == [["one", TRACE_ID], ["two", TRACE_ID]]

    asyncio.run(main())


def test_a_job_that_fails_is_tried_again_when_the_clock_says_so(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("fails")
            await until(lambda: len(shop.jobs()) == 4, "the first try's records")
            down = "the mail provider is down"
            assert shop.jobs()[1:] == [
                ("worker", "started", None, TRACE_ID),
                ("worker", "failed", down, TRACE_ID),
                ("worker", "queued", None, TRACE_ID),
            ]
            dues = [m["body"].get("due_ms") for m in shop.records() if m["body"].get("phase") == "queued"]
            assert dues == [None, START + 10 * MINUTES]
            await until(lambda: worker.work() == [], "the worker to be idle")
            # The database's own clock is long past it.
            await shop.order("sent")
            await until(lambda: ["sent"] in [run[:1] for run in shop.ran()], "a job that is due")
            await shop.daemon.advance(START + 10 * MINUTES - 1)
            await asyncio.sleep(0.5)
            assert len(shop.ran()) == 2
            await shop.daemon.advance(START + 10 * MINUTES)
            await until(lambda: len(shop.ran()) == 3, "the second try", timeout=3)
            await until(lambda: shop.jobs()[-1][:3] == ("worker", "failed", down), "its record")
            await until(lambda: worker.work() == [], "the worker to be idle")
            assert shop.sql(shop.url, "SELECT status::text FROM procrastinate_jobs ORDER BY id") == [("failed",), ("succeeded",)]

    asyncio.run(main())


def test_a_job_is_queued_once_its_transaction_commits(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            await shop.order("rolled-back")
            await shop.order("by-block")
            await until(lambda: len(shop.jobs()) == 6, "the records")
            assert sorted(run[0] for run in shop.ran()) == ["by-block", "in-block"]
            # The daemon sees that the worker ran them.
            assert len(shop.daemon.processes[0].work()) == 2
            # A commit that the database refuses, and the application's own
            # ROLLBACK and COMMIT statements.
            await shop.order("refused")
            await shop.order("by-hand")
            await until(lambda: len(shop.jobs()) == 9, "the records")
            assert [run[0] for run in shop.ran()[2:]] == ["by-statement"]

    asyncio.run(main())


def test_a_job_that_is_cancelled_is_no_longer_work(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port, "--queues", "default") as shop:
            web = shop.daemon.processes[0]
            queued, cancelled = [("web", phase, None, TRACE_ID) for phase in ("queued", "cancelled")]
            for id, how in enumerate(["plain", "delete", "abort", "both", "sync", "async", "own"], 1):
                await shop.order("kept")
                await until(lambda: shop.jobs()[-1:] == [queued], "the record of a queued job")
                await until(lambda: web.work() == ["kept %d" % id], "only the job to be work")
                # By a request of its own, in no trace: the job's is the record's.
                await shop.order("cancel-%s-%d" % (how, id), traceparent=None)
                await until(lambda: shop.jobs()[-1:] == [cancelled], "the record of a job cancelled by " + how)
                assert shop.jobs() == [queued, cancelled] * id, how
                await until(lambda: web.work() == [], "the web process to be idle")
            # Cancelled already, and one that never was.
            await shop.order("cancel-plain-1")
            await shop.order("cancel-plain-99")
            # Queued and cancelled in one transaction.
            await shop.order("changed-mind")
            await until(lambda: len(shop.jobs()) == 16, "both records")
            assert shop.jobs() == [queued, cancelled] * 8
            # What was rolled back did not happen.
            await shop.order("kept")
            await shop.order("cancel-undone-9")
            await until(lambda: web.work() == ["kept 9"], "only the job to be work")
            # The worker cancels what the web process queued, in the trace it was queued in.
            await shop.order("call-off-9", traceparent=None)
            await until(lambda: len(shop.jobs()) == 18, "the worker's record")
            assert shop.jobs()[16:] == [queued, ("worker", "cancelled", None, TRACE_ID)]
            # A job in no trace is not given that of the request that cancels it.
            await shop.order("kept", traceparent=None)
            await shop.order("cancel-plain-11")
            await until(lambda: len(shop.jobs()) == 20, "both records")
            assert shop.jobs()[17:19] == [("web", "queued", None, None), ("web", "cancelled", None, None)]
            # The probe's own look at the row does not break the application.
            await shop.order("kept")
            await shop.order("cancel-blind-12")
            # What cancelling asks of the database for the probe is not the application's.
            asked = [m["body"]["statement"] for m in shop.records() if m["body"]["kind"] == "query"]
            assert not [statement for statement in asked if "scheduled_at" in statement and "SELECT id" in statement]

    asyncio.run(main())


DJANGO = """
import os
import django
from django.conf import settings
from django.db.backends.postgresql.psycopg_any import is_psycopg3
from psycopg.conninfo import conninfo_to_dict

assert is_psycopg3
url = conninfo_to_dict(os.environ["DATABASE_URL"])
database = {"ENGINE": "django.db.backends.postgresql", "NAME": url["dbname"], "USER": url["user"], "HOST": url["host"], "PORT": url["port"]}
settings.configure(DATABASES={"default": database}, INSTALLED_APPS=["procrastinate.contrib.django"], USE_TZ=True)
django.setup()

from asgiref.sync import sync_to_async
from django.db import connection, transaction
from procrastinate.contrib.django import app as shop

jobs = shop.with_connector(shop.connector.get_worker_connector())

@shop.task(queue="kept", name="app.send_receipt")
def send_receipt(order):
    pass

send_now = send_receipt.configure(queue="default")

def order_from_a_database_that_is_down():
    from django.db import connections
    from procrastinate.contrib.django import django_connector
    from procrastinate.exceptions import ConnectorException
    connections.databases["down"] = {**connections.databases["default"], "HOST": "127.0.0.1", "PORT": 1}
    down = shop.with_connector(django_connector.DjangoConnector(alias="down"))
    try:
        down.configure_task("app.other").defer(order="down")
    except ConnectorException:
        return
    raise AssertionError("it did not fail")

def held():
    while os.path.exists("hooked"):
        threading.Event().wait(0.01)

def order_now(how):
    if how == "manual":
        transaction.set_autocommit(False)
        with transaction.atomic():
            send_receipt.defer(order=how)
        transaction.commit()
        connection.close()
        return
    if how == "hook":
        # The first hook queues a job itself, before the other job is told of.
        with transaction.atomic():
            transaction.on_commit(lambda: send_receipt.defer(order="from the hook"))
            transaction.on_commit(held)
            send_now.defer(order=how)
        return
    if how == "sync":
        send_now.defer(order=how)
        return
    with transaction.atomic():
        if how == "faulty":
            transaction.on_commit(lambda: 1 / 0)
        if how == "undone":
            with transaction.atomic():
                send_now.defer(order=how)
                transaction.set_rollback(True)
        else:
            send_now.defer(order=how)

def cancel(how, id):
    if how == "sync":
        shop.job_manager.cancel_job_by_id(id, delete_job=True)
        return
    with transaction.atomic():
        if how == "blind":
            connection.cursor().execute("ALTER TABLE procrastinate_jobs RENAME COLUMN lock_mode TO mode")
        assert shop.job_manager.cancel_job_by_id(id)
        if how == "blind":
            connection.cursor().execute("ALTER TABLE procrastinate_jobs RENAME COLUMN mode TO lock_mode")
        if how == "undone":
            transaction.set_rollback(True)

async def app(scope, receive, send):
    if scope["type"] == "lifespan":
        await receive()
        await send({"type": "lifespan.startup.complete"})
        await receive()
        await send({"type": "lifespan.shutdown.complete"})
        return
    name = scope["path"][1:]
    if name == "kept":
        await send_receipt.defer_async(order=name)
    elif name == "down":
        await sync_to_async(order_from_a_database_that_is_down)()
    elif name == "now-async":
        await send_now.defer_async(order=name)
    elif name.startswith("now-"):
        try:
            await sync_to_async(order_now)(name[4:])
        except ZeroDivisionError:
            pass
    else:
        how, id = name.split("-")
        if how == "async":
            await shop.job_manager.cancel_job_by_id_async(int(id), abort=True)
        else:
            await sync_to_async(cancel)(how, int(id))
    await send({"type": "http.response.start", "status": 200, "headers": []})
    await send({"type": "http.response.body", "body": b"ordered"})
"""


@needs("django")
def test_a_job_cancelled_on_djangos_connection_is_no_longer_work(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port, "--queues", "default", app=DJANGO) as shop:
            web = shop.daemon.processes[0]
            queued, cancelled = [("web", phase, None, TRACE_ID) for phase in ("queued", "cancelled")]
            for id, how in enumerate(["sync", "async", "block"], 1):
                await shop.order("kept")
                await shop.order("%s-%d" % (how, id))
                await until(lambda: len(shop.jobs()) == 2 * id, "the record of a job cancelled by " + how)
                assert shop.jobs() == [queued, cancelled] * id, how
            await until(lambda: web.work() == [], "the web process to be idle")
            await shop.order("kept")
            await shop.order("undone-4")
            await shop.order("blind-4")
            assert shop.jobs()[6:] == [queued]
            assert shop.sql(shop.url, "SELECT status::text FROM procrastinate_jobs WHERE id = 4") == [("cancelled",)]

    asyncio.run(main())


def test_a_job_that_is_to_be_aborted_is_not_cancelled(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            await shop.order("slow")
            await until(lambda: len(shop.jobs("app.slow")) == 2, "the job to start")
            await shop.order("cancel-both-1")
            await until(lambda: len(shop.jobs("app.slow")) == 3, "the job to end")
            assert [job[:2] for job in shop.jobs("app.slow")] == [("web", "queued"), ("worker", "started"), ("worker", "failed")]

    asyncio.run(main())


def test_a_periodic_job_runs_when_the_clock_passes_its_time(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the worker to run")
            assert worker.due() is None
            assert shop.jobs("app.tidy") == []
            await shop.daemon.advance(START + 31 * MINUTES)
            await shop.tidied(1, timeout=3)
            assert [run for run in shop.ran() if run[0] == "tidy"] == [["tidy", START // 1000 + 30 * 60]]
            # However far the clock moves, each of its times has a job.
            await shop.daemon.advance(START + 61 * MINUTES)
            await shop.daemon.advance(START + 241 * MINUTES)
            await shop.tidied(8, timeout=5)
            assert [run[1] - START // 1000 for run in shop.ran() if run[0] == "tidy"] == [n * 1800 for n in range(1, 9)]
            await until(lambda: worker.work() == [], "the worker to be idle")
            # A timer of the job's own is the service's.
            await shop.order("slow")
            await until(lambda: worker.due() == START + 242 * MINUTES, "the job's timer")

    asyncio.run(main())


#: The answer to the web process's commits is held back while there is a file "late", so
#: that a worker has a job before the call that queued it is back.
LATE = """
import sys, threading
from psycopg import generators
execute = generators.execute

def late_commit(pgconn):
    results = yield from execute(pgconn)
    if results[-1].command_status == b"COMMIT" and "worker" not in sys.argv:
        while os.path.exists("late"):
            threading.Event().wait(0.01)
    return results

generators.execute = late_commit
"""


def waiting(process):
    """The jobs among its work, without the requests that are just ending."""
    return [item for item in process.work() if not item.startswith("GET ")]


async def waits_first(shop, order, count=1, held="late"):
    """Checks that the web process says a job waits before a worker has it."""
    web, worker = shop.daemon.processes

    def steps(process):
        bodies = [m["body"] for m in process.messages if m["type"] == "record" and m["body"]["kind"] == "job"]
        return [(body["phase"], body["id"]) for body in bodies]

    seen, told = len(steps(worker)), len(steps(web))
    (shop.dir / held).touch()
    ordering = asyncio.create_task(shop.order(order))
    try:
        await until(lambda: len(steps(worker)) > seen, "the worker to start it")
        phase, id = steps(worker)[seen]
        assert phase == "started"
        assert ("queued", id) not in steps(web), "it is not said to be queued yet: " + order
        assert "default " + id in web.work(), order
    finally:
        (shop.dir / held).unlink()
    await ordering
    await until(lambda: len(steps(worker)) == seen + 2 * count, "the worker to run " + order)
    await until(lambda: len(steps(web)) >= told + count, "the web process to tell of " + order)
    assert ("queued", id) in steps(web)
    assert web.work().count("default " + id) == 1, "it waits once: " + order


def test_a_job_is_work_before_a_worker_can_have_it(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port, app=APP + LATE) as shop:
            await waits_first(shop, "pool-1")  # On Procrastinate's own connection.
            await waits_first(shop, "by-transaction")  # On the application's.
            await waits_first(shop, "many", 2)
            web = shop.daemon.processes[0]
            work, before = waiting(web), len(shop.jobs())
            await shop.order("refused")  # Its commit fails.
            assert (waiting(web), len(shop.jobs())) == (work, before)

    asyncio.run(main())


@needs("django")
def test_a_job_is_work_before_a_worker_can_have_it_from_django(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port, app=DJANGO + LATE) as shop:
            web = shop.daemon.processes[0]
            await waits_first(shop, "now-block")
            await waits_first(shop, "now-async")
            await waits_first(shop, "now-sync")
            await waits_first(shop, "now-hook", 2, held="hooked")
            await until(lambda: [step[1] for step in shop.jobs()].count("queued") == 5, "the hook's job")
            await shop.order("down")
            # When this one is told of, if ever, is up to the application.
            work, before = waiting(web), len(shop.jobs())
            await shop.order("now-manual")
            await until(lambda: len(shop.jobs()) == before + 2, "the worker to run it")
            assert waiting(web) == work
            # What a savepoint takes back was never queued.
            work, before = waiting(web), len(shop.jobs())
            await shop.order("now-undone")
            assert (waiting(web), len(shop.jobs())) == (work, before)
            # The application's own fault keeps Django from telling of it.
            await shop.order("now-faulty")
            await until(lambda: len(shop.jobs()) == before + 2, "the worker's records")
            assert waiting(web) == work

    asyncio.run(main())


def test_a_job_that_the_worker_queues_and_runs_at_once_is_queued_first(tmp_path, port):  # noqa: F811
    # The worker may have run a job before the call that queued it is back.
    slow_answers = """
    import asyncio, re, threading

    class SlowAnswers(PsycopgConnector):
        async def _late(self, ask, query, arguments):
            answer = await ask(query, **arguments)
            if re.search("procrastinate_defer|procrastinate_retry", query):
                await asyncio.to_thread(threading.Event().wait, 0.7)
            return answer

        async def execute_query_one_async(self, query, **arguments):
            return await self._late(super().execute_query_one_async, query, arguments)

        async def execute_query_all_async(self, query, **arguments):
            return await self._late(super().execute_query_all_async, query, arguments)

        async def execute_query_async(self, query, **arguments):
            return await self._late(super().execute_query_async, query, arguments)

    jobs.connector = jobs.job_manager.connector = SlowAnswers(conninfo=URL)

    @jobs.task(name="app.again", retry=RetryStrategy(max_attempts=1, wait=0))
    async def give_up(order):
        await tidy.defer_async(timestamp=1)
        raise RuntimeError("no")

    @jobs.task(name="app.pays")
    def slow_commit(order):
        with psycopg.connect(URL) as connection:
            tidy.configure(connection=connection).defer(timestamp=2)

    slow.defer_async = slow_commit.defer_async

    from psycopg import generators
    execute = generators.execute

    def late_commit(pgconn):
        results = yield from execute(pgconn)
        if results[-1].command_status == b"COMMIT" and threading.current_thread() is not threading.main_thread():
            threading.Event().wait(0.7)
        return results

    generators.execute = late_commit
    """

    async def main():
        async with Shop(tmp_path, port, "--concurrency=4", app=APP + textwrap.dedent(slow_answers)) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the worker to run")
            await shop.daemon.advance(START + 31 * MINUTES)
            await shop.tidied(1)
            await until(lambda: worker.work() == [], "the worker to be idle")
            assert [phase for _, phase, _, _ in shop.jobs("app.tidy")] == ["queued", "started", "finished"]
            # Nor may its next try start before it is queued. A new job has the
            # worker look for others at that moment.
            await shop.order("give-up")
            for _ in range(10):
                await shop.order("sent")
                await asyncio.sleep(0.2)
            await until(lambda: len(shop.jobs("app.again")) == 6, "both tries")
            await shop.tidied(3)
            await until(lambda: worker.work() == [], "the worker to be idle")
            tries = [phase for who, phase, _, _ in shop.jobs("app.again") if who == "worker"]
            assert tries == ["started", "failed", "queued", "started", "failed"]
            # Or what a job queues on a connection of its own.
            await shop.order("slow")
            await shop.tidied(4)
            await until(lambda: worker.work() == [], "the worker to be idle")
            steps = {}
            for m in shop.records([1]):
                if m["body"].get("job") == "app.tidy":
                    steps.setdefault(m["body"]["id"], []).append(m["body"]["phase"])
            assert list(steps.values()) == [["queued", "started", "finished"]] * 4

    asyncio.run(main())


def test_a_clock_that_moves_as_the_worker_begins_to_wait_is_not_missed(tmp_path, port):  # noqa: F811
    # It has worked out how long to wait, and the clock moves before it does:
    # a log handler that takes its time keeps it there.
    slow_log = """
    import logging, threading

    def slowly(record):
        while "waiting for next" in record.getMessage() and os.path.exists("hold"):
            open("held", "w").close()
            threading.Event().wait(0.01)
        return True

    log = logging.getLogger("procrastinate.periodic")
    log.setLevel(logging.DEBUG)
    log.addFilter(slowly)
    """

    async def main():
        async with Shop(tmp_path, port, app=APP + textwrap.dedent(slow_log)) as shop:
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the worker to run")
            (tmp_path / "hold").touch()
            await shop.daemon.advance(START + 31 * MINUTES)
            await until((tmp_path / "held").exists, "the worker to begin to wait")
            await shop.daemon.advance(START + 61 * MINUTES)
            (tmp_path / "hold").unlink()
            await shop.tidied(2)
            worker = shop.daemon.processes[1]
            await until(lambda: worker.work() == [], "the worker to be idle")

    asyncio.run(main())


def test_a_worker_that_hears_of_no_new_jobs_runs_a_periodic_one_at_once(tmp_path, port):  # noqa: F811
    # It would look again after 5 s. A worker that has just started is one too,
    # until its connection that listens for jobs is there.
    async def main():
        async with Shop(tmp_path, port, "--no-listen-notify") as shop:
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the worker to run")
            await shop.daemon.advance(START + 31 * MINUTES)
            await shop.tidied(1, timeout=3)

    asyncio.run(main())


def test_what_the_clock_passes_is_work_at_once(tmp_path, port):  # noqa: F811
    async def main():
        async with Shop(tmp_path, port) as shop:
            worker = shop.daemon.processes[1]
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3 and worker.work() == [], "the worker to be idle")
            before = len(worker.messages)
            await shop.daemon.advance(START + 31 * MINUTES)
            await until(lambda: len(shop.jobs("app.tidy")) == 3 and worker.work() == [], "the periodic job")
            seen = [m for m in worker.messages[before:] if m["type"] in ("work", "record")]
            queued = next(i for i, m in enumerate(seen) if m["type"] == "record")
            assert [i for m in seen[:queued] for i in m["items"]], "nothing said that a job was to come"

    asyncio.run(main())


def test_the_worker_keeps_going_whatever_becomes_of_its_connections(tmp_path, port):  # noqa: F811
    async def main():
        # Its pool takes everything off a connection it is given back.
        (tmp_path / "discard").touch()
        async with Shop(tmp_path, port, "--concurrency", "3") as shop:
            await shop.daemon.advance(START + MINUTES)
            for name in ("one", "two", "three"):
                await shop.order("pool-" + name)
            # Looking for one of these while another runs is refused, and
            # rolled back.
            await shop.order("locked-")
            await until(lambda: len(shop.jobs()) == 27, "the jobs")
            assert shop.worker.poll() is None
            assert [run[0] for run in shop.ran() if run[0].startswith("locked-")] == ["locked-%d" % i for i in range(6)]
            # Tried again by its id.
            await shop.order("give-up")
            await until(lambda: len(shop.jobs("app.give_up")) == 3, "a job that fails for good")
            [(id,)] = shop.sql(shop.url, "SELECT id FROM procrastinate_jobs WHERE task_name = 'app.give_up'")
            await until(lambda: shop.sql(shop.url, "SELECT status::text FROM procrastinate_jobs WHERE id = %d" % id) == [("failed",)], "its row")
            await shop.order("again-%d" % id)
            await until(lambda: len(shop.jobs("app.give_up")) == 6, "the job tried again")
            assert [run[0] for run in shop.ran()].count("give-up") == 2

    asyncio.run(main())


def test_a_role_that_may_not_make_temporary_functions_still_works(tmp_path, port):  # noqa: F811
    async def main():
        shop = Shop(tmp_path, port, user="clerk_%d" % os.getpid())
        shop.sql(shop.url, "CREATE ROLE %s LOGIN" % shop.user)
        shop.sql(shop.url, "REVOKE TEMP ON DATABASE %s FROM PUBLIC" % shop.name)
        for what in ("TABLES", "SEQUENCES", "FUNCTIONS"):
            shop.sql(shop.url, "GRANT ALL ON ALL %s IN SCHEMA public TO %s" % (what, shop.user))
        async with shop:
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the records")
            escaped = [m["api"] for m in shop.daemon.processes[1].messages if m["type"] == "escaped"]
            assert escaped == ["procrastinate"]

    asyncio.run(main())
