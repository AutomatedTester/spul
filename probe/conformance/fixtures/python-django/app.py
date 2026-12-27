"""The conformance suite's service in Python on Django: the same paths as
every fixture (see fixtures/README.md), served through WSGI by waitress,
which runs on Windows too, with calls made by ``requests`` and, for
``via=http``, by ``http.client``, and queries made through Django's
database connection, which is ``psycopg``. It knows nothing of Spul beyond
the optional ``spul_probe`` module.
"""

import asyncio
import contextlib
import http.client
import os
import random
import threading
import time
from urllib.parse import unquote, urlsplit

import requests
import waitress
from django.conf import settings
from django.core.wsgi import get_wsgi_application
from django.db import connection
from django.http import HttpResponse, JsonResponse
from django.urls import path
from django.views.decorators.csrf import csrf_exempt

try:
    from spul_probe import declare, job
except ImportError:

    def declare(id, detail=None):
        return lambda: None

    class job:
        def __init__(self, queue, job, id):
            pass

        def queued(self):
            pass

        def run(self):
            return contextlib.nullcontext()


def databases():
    if "DATABASE_URL" not in os.environ:
        return {}
    url = urlsplit(os.environ["DATABASE_URL"])
    default = {
        "ENGINE": "django.db.backends.postgresql",
        "NAME": url.path[1:],
        "USER": unquote(url.username or ""),
        "PASSWORD": unquote(url.password or ""),
        "HOST": url.hostname,
        "PORT": url.port,
        "CONN_MAX_AGE": 60,
    }
    return {"default": default}


settings.configure(
    SECRET_KEY="not a secret",
    ALLOWED_HOSTS=["127.0.0.1"],
    ROOT_URLCONF=__name__,
    DATABASES=databases(),
    TIME_ZONE="UTC",
)

# What waits, waits in a loop of its own, as in a service that mixes threads
# and asyncio.
loop = asyncio.new_event_loop()
threading.Thread(target=loop.run_forever, daemon=True).start()
declared = {}


def text(body, status=200):
    return HttpResponse(body, status=status, content_type="text/plain")


def call(target, via):
    if via != "http":
        return requests.get(target, timeout=30).content
    parts = urlsplit(target)
    conn = http.client.HTTPConnection(parts.hostname, parts.port)
    conn.request("GET", parts.path or "/")
    body = conn.getresponse().read()
    conn.close()
    return body


def hello(request):
    return text("hello")


def pid(request):
    return text(str(os.getpid()))


def status(request):
    return text("status", status=int(request.GET["code"]))


def later(request):
    ms = request.GET.get("ms", "0")
    asyncio.run_coroutine_threadsafe(asyncio.sleep(int(ms) / 1000), loop).result()
    return text(f"later {ms}")


def now(request):
    return JsonResponse({"now": time.time() * 1000, "monotonic": time.monotonic() * 1000})


def rand(request):
    return JsonResponse({"random": random.random()})


@csrf_exempt
def call_view(request):
    # The URL can come in the body, so the call starts after the body is read.
    target = request.body.decode() if request.method == "POST" else request.GET.get("url", "")
    return text(call(target, request.GET.get("via")))


async def run_job(j, ms, fail):
    await asyncio.sleep(ms / 1000)
    with contextlib.suppress(RuntimeError), j.run():
        if fail:
            raise RuntimeError("boom")


def queue_job(request):
    j = job("jobs", "send-receipt", request.GET["id"])
    j.queued()
    asyncio.run_coroutine_threadsafe(run_job(j, int(request.GET.get("ms", "0")), request.GET.get("fail")), loop)
    return text("queued", status=202)


def declare_work(request):
    declared[request.GET["id"]] = declare(request.GET["id"])
    return text("declared")


def end_work(request):
    declared.pop(request.GET["id"], lambda: None)()
    return text("ended")


def query(request):
    with connection.cursor() as cursor:
        cursor.execute(
            """SELECT id, name
                 FROM items
                WHERE id > %s""",
            [1],
        )
        selected = len(cursor.fetchall())
        cursor.execute(
            """UPDATE items
                  SET name = name
                WHERE id <= %s""",
            [2],
        )
        return JsonResponse({"selected": selected, "updated": cursor.rowcount})


def sleep(request):
    with connection.cursor() as cursor:
        cursor.execute("SELECT pg_sleep(%s)", [float(request.GET["s"])])
    return text("slept")


urlpatterns = [
    path("hello", hello),
    path("pid", pid),
    path("status", status),
    path("later", later),
    path("now", now),
    path("random", rand),
    path("call", call_view),
    path("job", queue_job),
    path("declare", declare_work),
    path("end", end_work),
    path("query", query),
    path("sleep", sleep),
]

if __name__ == "__main__":
    server = waitress.create_server(
        get_wsgi_application(), host="127.0.0.1", port=int(os.environ.get("PORT", "0")), threads=8
    )
    print("listening %s" % server.effective_port, flush=True)
    server.run()
