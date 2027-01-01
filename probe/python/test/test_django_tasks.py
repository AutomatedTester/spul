"""The Python probe with Django's tasks, queued in the web process and run
by ``manage.py db_worker`` (django-tasks-db) in another. Each check starts
both for real, on a SQLite database, with a daemon played by the test."""

import asyncio
import json
import os
import subprocess
import sys

import pytest

from .test_servers import HEADER, START, TRACE_ID, Daemon, Server, get, needs, until, write

pytestmark = needs("django_tasks_db")

MINUTES = 60_000

MANAGE = """
import json, os, sys
import django
from django.conf import settings

here = os.path.dirname(os.path.abspath(__file__))
settings.configure(
    SECRET_KEY="x",
    ALLOWED_HOSTS=["*"],
    ROOT_URLCONF="shop",
    USE_TZ=True,
    INSTALLED_APPS=["django_tasks_db"],
    DATABASES={"default": {"ENGINE": "django.db.backends.sqlite3", "NAME": os.path.join(here, "db.sqlite3"), "OPTIONS": {"timeout": 20}}},
    TASKS={"default": {"BACKEND": "django_tasks_db.DatabaseBackend"}},
)
if __name__ == "__main__":
    from django.core.management import execute_from_command_line
    execute_from_command_line(sys.argv)
"""

SHOP = """
import datetime, json, os, threading
from asgiref.sync import async_to_sync
from django.db import connection, transaction
from django.db.backends.signals import connection_created
from django.http import HttpResponse
from django.tasks import task
from django.urls import path
from django.utils import timezone

here = os.path.dirname(os.path.abspath(__file__))

def note(name, value):
    with open(os.path.join(here, name), "a") as f:
        f.write(json.dumps(value) + "\\n")

@task
def send_receipt(order, attempt=1):
    from spul_probe import _db, _http
    trace = _http.trace.get()
    note("ran", [order, attempt, trace.trace_id if trace else None, _db._internal.get()])
    if order == "retried" and attempt == 1:
        later = timezone.now() + datetime.timedelta(minutes=10)
        send_receipt.using(run_after=later).enqueue(order, attempt=2)
    if order == "unspeakable":
        raise Unspeakable()
    if order == "fails":
        raise RuntimeError("the mail provider is down")

class Unspeakable(Exception):
    def __str__(self):
        raise RuntimeError("it cannot say")

def held():
    while os.path.exists(os.path.join(here, "held")):
        threading.Event().wait(0.01)

def late_save(save):
    def save_(self, *args, **kwargs):
        save(self, *args, **kwargs)
        if transaction.get_autocommit() and not connection.in_atomic_block:
            held()
    return save_

def order(request, name):
    if name == "at-once":
        # A worker has it before the call is back.
        from django_tasks_db.models import DBTaskResult
        DBTaskResult.save_base = late_save(DBTaskResult.save_base)
        send_receipt.enqueue(name)
        return HttpResponse("ordered")
    if name == "at-once-in-block":
        with transaction.atomic():
            transaction.on_commit(held)
            send_receipt.enqueue(name)
        return HttpResponse("ordered")
    if name == "by-hand":
        # The application commits by itself.
        transaction.set_autocommit(False)
        send_receipt.enqueue(name)
        transaction.commit()
        transaction.set_autocommit(True)
        return HttpResponse("ordered")
    with transaction.atomic():
        if name == "rolled-back-async":
            async_to_sync(send_receipt.aenqueue)(name)
        else:
            result = send_receipt.enqueue(name)
        if name == "gone":
            # Not a task any more, by the time it is run.
            from django_tasks_db.models import DBTaskResult
            DBTaskResult.objects.filter(id=result.id).update(task_path="shop.order")
        if name.startswith("rolled-back"):
            transaction.set_rollback(True)
    return HttpResponse("ordered")

urlpatterns = [path("order/<name>", order)]

def wrap(execute, sql, params, many, context):
    from spul_probe import _db
    note("queries", [_db._internal.get(), sql])
    return execute(sql, params, many, context)

if os.environ.get("NOTE_QUERIES"):
    connection_created.connect(lambda connection, **kwargs: connection.execute_wrappers.append(wrap), weak=False)
"""

WEB = ["manage.py", "runserver", "127.0.0.1:PORT", "--noreload", "--skip-checks"]


class Shop:
    """The web process and its worker."""

    def __init__(self, dir):
        self.dir = dir
        write(dir, manage=MANAGE, shop=SHOP)
        subprocess.run([sys.executable, "manage.py", "migrate", "-v0"], cwd=dir, check=True, env=clean())

    async def __aenter__(self):
        self.daemon = await Daemon().__aenter__()
        self.web = await Server(self.daemon, self.dir, *WEB).__aenter__()
        env = clean(PYTHONPATH=self.web.probe_path, NOTE_QUERIES="1")
        env.update(SPUL_PROBE_URL=self.daemon.url, SPUL_PROBE_TOKEN="t", SPUL_SERVICE="shop")
        args = ["manage.py", "db_worker", "--interval", "0.05", "--no-startup-delay"]
        # With the web process's seed, it would draw the same ids for its tasks.
        self.daemon.seed = 8
        self.worker = subprocess.Popen([sys.executable, *args], cwd=self.dir, env=env)
        await until(lambda: len(self.daemon.processes) == 2, "the worker to connect")
        return self

    async def __aexit__(self, *exc):
        self.worker.kill()
        self.worker.wait()
        await self.web.__aexit__()
        await self.daemon.__aexit__()

    async def order(self, name):
        await get(self.web.url, "/order/" + name, traceparent=HEADER)

    def jobs(self):
        """The jobs' records, as (process, phase, job, error, trace), in each process's order."""
        return [
            (which, b["phase"], b["job"], b.get("error"), m["origin"].get("trace_id"))
            for which, p in zip(("web", "worker"), self.daemon.processes)
            for m in p.messages
            if m["type"] == "record" and (b := m["body"])["kind"] == "job"
        ]

    def noted(self, name):
        file = self.dir / name
        return [json.loads(line) for line in file.read_text().splitlines()] if file.exists() else []


def clean(**more):
    return {**{k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}, **more}


def test_a_task_is_a_job_in_the_trace_of_the_request_that_queued_it(tmp_path):
    async def main():
        async with Shop(tmp_path) as shop:
            await shop.order("sent")
            await until(lambda: len(shop.jobs()) == 3, "the job's records")
            assert shop.jobs() == [
                ("web", "queued", "send_receipt", None, TRACE_ID),
                ("worker", "started", "send_receipt", None, TRACE_ID),
                ("worker", "finished", "send_receipt", None, TRACE_ID),
            ]
            assert shop.noted("ran") == [["sent", 1, TRACE_ID, False]]
            web, worker = shop.daemon.processes
            queued = next(i for m in web.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            ran = next(i for m in worker.messages if m["type"] == "work" for i in m["items"] if i["kind"] == "job")
            assert queued == {**ran, "queued": True}
            id = next(m["body"]["id"] for m in worker.messages if m["type"] == "record" and m["body"]["kind"] == "job")
            assert ran == {"kind": "job", "id": "default " + id, "detail": "send_receipt", "trace_id": TRACE_ID}
            await until(lambda: worker.work() == [], "the worker to be idle")
            # Looking for tasks is the worker's own, on time of its own.
            queries = [q for q in shop.noted("queries") if "django_tasks_database" in q[1]]
            assert any("SELECT" in sql for _, sql in queries)
            assert [sql for own, sql in queries if not own] == []
            assert not [m for p in (web, worker) for m in p.messages if m["type"] == "escaped"]

    asyncio.run(main())


@pytest.mark.parametrize("name", ["at-once", "at-once-in-block"])
def test_a_task_is_work_before_a_worker_can_have_it(tmp_path, name):
    async def main():
        async with Shop(tmp_path) as shop:
            web, worker = shop.daemon.processes
            (tmp_path / "held").touch()
            ordering = asyncio.create_task(shop.order(name))
            try:
                await until(lambda: [j for j in shop.jobs() if j[1] == "started"], "the worker to start it")
                work = web.work()
                assert [j for j in shop.jobs() if j[0] == "web"] == [], "it is not said to be queued yet"
            finally:
                (tmp_path / "held").unlink()
            id = next(m["body"]["id"] for m in worker.messages if m["type"] == "record" and m["body"]["kind"] == "job")
            assert "default " + id in work
            await ordering
            await until(lambda: len(shop.jobs()) == 3, "the records")
            assert web.work().count("default " + id) == 1

    asyncio.run(main())


def test_a_task_for_later_says_when_it_is_due_and_is_not_work(tmp_path):
    async def main():
        async with Shop(tmp_path) as shop:
            await shop.order("retried")
            await until(lambda: len(shop.jobs()) == 4, "the first try's records")
            web, worker = shop.daemon.processes
            # Which process runs it is only for the daemon to know, so it is
            # the record that says when it falls due.
            records = [m["body"] for p in (web, worker) for m in p.messages if m["type"] == "record" and m["body"]["kind"] == "job"]
            due = [b.get("due_ms") for b in records if b["kind"] == "job" and b["phase"] == "queued"]
            assert due == [None, START + 10 * MINUTES]
            await until(lambda: worker.work() == [], "the worker to be idle")
            assert worker.due() is None
            await shop.daemon.advance(START + 10 * MINUTES)
            await until(lambda: len(shop.jobs()) == 6, "the second try's records")
            assert [j[1:] for j in shop.jobs()[-2:]] == [
                ("started", "send_receipt", None, TRACE_ID),
                ("finished", "send_receipt", None, TRACE_ID),
            ]
            await until(lambda: worker.work() == [] and worker.due() is None, "the worker to be idle")
            assert [r[:2] for r in shop.noted("ran")] == [["retried", 1], ["retried", 2]]

    asyncio.run(main())


def test_a_task_that_fails_says_why_and_one_rolled_back_was_never_queued(tmp_path):
    async def main():
        async with Shop(tmp_path) as shop:
            await shop.order("rolled-back")
            await shop.order("rolled-back-async")
            await shop.order("fails")
            await until(lambda: len(shop.jobs()) == 3, "the records")
            assert [j[:4] for j in shop.jobs()] == [
                ("web", "queued", "send_receipt", None),
                ("worker", "started", "send_receipt", None),
                ("worker", "failed", "send_receipt", "the mail provider is down"),
            ]

    asyncio.run(main())


def test_the_worker_goes_on_after_a_task_the_probe_cannot_name_or_quote(tmp_path):
    async def main():
        async with Shop(tmp_path) as shop:
            for count, name in enumerate(["gone", "unspeakable", "by-hand"], 1):
                await shop.order(name)
                await until(lambda: len(shop.jobs()) == 3 * count, "the records of " + name)
            assert [j[1:3] for j in shop.jobs() if j[0] == "worker"] == [
                ("started", "order"),
                ("failed", "order"),
                ("started", "send_receipt"),
                ("failed", "send_receipt"),
                ("started", "send_receipt"),
                ("finished", "send_receipt"),
            ]

    asyncio.run(main())
