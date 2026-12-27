"""The Python probe in the servers Python web applications run behind:
uvicorn, gunicorn, waitress and Django's development server. Each check
starts the real server, installed as pyproject.toml's ``test`` extra, with
the probe loaded as Spul loads it, and a daemon played by the test."""

import asyncio
import importlib.util
import itertools
import json
import os
import signal
import socket
import subprocess
import sys
import textwrap
import time

import aiohttp
import pytest
from aiohttp import web

SRC = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))
START = 946684800000
TRACE_ID = "a21624277586e6a45bcb144877366f07"
HEADER = "00-%s-fa0a615d3301a694-01" % TRACE_ID

unix = pytest.mark.skipif(sys.platform == "win32", reason="gunicorn does not run on Windows")


def needs(module):
    """Skips where pyproject.toml does not install a library: on a Python it has left behind."""
    return pytest.mark.skipif(importlib.util.find_spec(module) is None, reason=module + " is not installed")

ASGI_APP = """
import asyncio, os, random, time

async def app(scope, receive, send):
    if scope["type"] == "lifespan":
        while True:
            message = await receive()
            await send({"type": message["type"] + ".complete"})
            if message["type"] == "lifespan.shutdown":
                return
    if scope["type"] == "websocket":
        await receive()
        if scope["path"] == "/refused":
            await send({"type": "websocket.close"})
            return
        await send({"type": "websocket.accept"})
        while (await receive())["type"] != "websocket.disconnect":
            pass
        return
    path = scope["path"]
    if path == "/fails":
        raise RuntimeError("boom")
    if path == "/nothing":
        return
    if path == "/together":
        await asyncio.gather(asyncio.sleep(2), asyncio.sleep(1))
    type = b"text/event-stream" if path == "/events" else b"text/plain"
    status = 201 if path == "/made" else 200
    await send({"type": "http.response.start", "status": status, "headers": [(b"content-type", type)]})
    if path == "/events":
        await send({"type": "http.response.body", "body": b"data: 1\\n\\n", "more_body": True})
        await receive()
        while (await receive())["type"] != "http.disconnect":
            pass
        return
    body = "%s %s" % (os.getpid(), random.random())
    await send({"type": "http.response.body", "body": body.encode()})
    if path == "/background":
        await asyncio.sleep(60)
"""

WSGI_APP = """
import os, random

def app(environ, start_response):
    path = environ["PATH_INFO"]
    if path == "/fails":
        raise RuntimeError("boom")
    if path == "/file":
        start_response("200 OK", [("content-type", "text/plain"), ("content-length", "4")])
        return environ["wsgi.file_wrapper"](open(os.path.join(os.path.dirname(__file__), "file.txt"), "rb"))
    start_response("201 Created" if path == "/made" else "200 OK", [("content-type", "text/plain")])
    if path == "/late":
        start_response("200 OK", [("content-type", "text/plain")], exc_info=None)
        return (1 / 0 for _ in [1])
    if path == "/stream":
        return (part for part in [b"one ", b"two"])
    return [("%s %s" % (os.getpid(), random.random())).encode()]
"""


class Process:
    """One connection of a probe to the daemon the test plays."""

    def __init__(self, socket, hello):
        self.socket = socket
        self.pid = hello["pid"]
        self.messages = []

    def bodies(self):
        """The records it sent, as (phase, path, status, trace)."""
        return [
            (m["body"]["phase"], m["body"]["path"], m["body"].get("status"), m["origin"].get("trace_id"))
            for m in self.messages
            if m["type"] == "record"
        ]

    def work(self):
        """The ids of the work it last reported."""
        work = [m for m in self.messages if m["type"] == "work"]
        return [i["id"] for i in work[-1]["items"]] if work else None


    def due(self):
        """When it last said its earliest timer falls due."""
        return next((m["next_due_ms"] for m in reversed(self.messages) if m["type"] == "work"), None)


class Daemon:
    """A daemon that welcomes every process of a server."""

    def __init__(self):
        self.processes = []
        self.seed = 7

    async def __aenter__(self):
        app = web.Application()
        app.router.add_get("/", self.serve)
        self.runner = web.AppRunner(app, shutdown_timeout=0.1)
        await self.runner.setup()
        await web.TCPSite(self.runner, "127.0.0.1", 0).start()
        self.url = "ws://127.0.0.1:%d/" % self.runner.addresses[0][1]
        return self

    async def __aexit__(self, *exc):
        await self.runner.cleanup()

    async def serve(self, request):
        socket = web.WebSocketResponse()
        await socket.prepare(request)
        process = Process(socket, json.loads((await socket.receive()).data))
        welcome = {"type": "welcome", "session": "s1", "clock": "virtual", "now_ms": START, "seed": self.seed, "periodic": []}
        await socket.send_json(welcome)
        self.processes.append(process)
        async for message in socket:
            process.messages.append(json.loads(message.data))
        return socket

    def bodies(self):
        return [b for p in self.processes for b in p.bodies()]

    async def advance(self, to):
        """Moves every process's clock, as the daemon does."""
        for id, process in enumerate(self.processes):
            await process.socket.send_json({"id": 1000 + id, "type": "clock.advance", "to_ms": to})
        for id, process in enumerate(self.processes):
            await until(lambda: any(m.get("id") == 1000 + id for m in process.messages), "the clock to move")


async def until(met, what, timeout=15):
    deadline = time.monotonic() + timeout
    while not met():
        assert time.monotonic() < deadline, "timed out waiting for " + what
        await asyncio.sleep(0.01)


_ports = itertools.count()
_held = []


def free_port():
    """A port nothing listens on, from below the range the system hands out,
    so no other test's connection or listener takes it before the server does.
    Nor does another test looking for one, which may be in a process of its
    own: this process holds the port 20,000 above it until it ends, as
    spul-engine's tests do for theirs."""
    base = os.getpid() % 1000 * 20
    while True:
        port = 10_000 + (base + next(_ports)) % 20_000
        held = socket.socket()
        try:
            held.bind(("127.0.0.1", port + 20_000))
            held.listen()
            with socket.socket() as s:
                s.bind(("127.0.0.1", port))
        except OSError:
            held.close()
            continue
        _held.append(held)
        return port


def test_a_server_s_port_is_given_to_nothing_else(monkeypatch):
    # A server whose port is taken for a moment tries again, and until it has
    # it, whoever took the port answers for it.
    port = free_port()
    assert port < 32768, "the system may give it to any connection"
    # Another process that starts looking at the same place, before the server listens.
    monkeypatch.setattr(sys.modules[__name__], "_ports", itertools.count())
    assert port not in [free_port() for _ in range(3)]


class Server:
    """A server's program, with the probe loaded in it."""

    probe_path = SRC

    def __init__(self, daemon, dir, *args):
        self.port = free_port()
        self.url = "http://127.0.0.1:%d" % self.port
        env = {k: v for k, v in os.environ.items() if not k.startswith("SPUL_")}
        env.update(HOME=str(dir), PYTHONPATH=SRC, SPUL_PROBE_URL=daemon.url, SPUL_PROBE_TOKEN="t", SPUL_SERVICE="shop")
        self.log = open(os.path.join(dir, "log.txt"), "w+")
        self.child = subprocess.Popen(
            [sys.executable, *[a.replace("PORT", str(self.port)) for a in args]],
            cwd=dir,
            env=env,
            stdout=self.log,
            stderr=subprocess.STDOUT,
        )

    async def __aenter__(self):
        try:
            await until(self.listening, "the server to listen")
        except AssertionError:
            self.child.kill()
            raise AssertionError("the server did not start:\n" + self.output())
        return self

    def listening(self):
        assert self.child.poll() is None, "the server ended:\n" + self.output()
        with socket.socket() as s:
            return s.connect_ex(("127.0.0.1", self.port)) == 0

    def output(self):
        self.log.seek(0)
        return self.log.read()

    async def __aexit__(self, *exc):
        if self.child.poll() is None:
            self.child.kill()
        self.child.wait()
        self.log.close()


def write(dir, **files):
    for name, text in files.items():
        (dir / (name + ".py")).write_text(textwrap.dedent(text))


# On its own choice of event loop: uvloop, where it is installed.
UVICORN = ["-m", "uvicorn", "app:app", "--port", "PORT"]


async def get(url, path, **headers):
    async with aiohttp.ClientSession() as session:
        async with session.get(url + path, headers=headers) as res:
            return res.status, await res.text()


@needs("uvicorn")
class TestUvicorn:
    def test_a_request_is_recorded_in_its_trace_with_the_path_it_was_sent_to(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                await get(server.url, "/made", traceparent=HEADER)
                await get(server.url, "/a%2Fb?q=caf%C3%A9")
                assert (await get(server.url, "/fails"))[0] == 500
                assert (await get(server.url, "/nothing"))[0] == 500
                await until(lambda: len(daemon.bodies()) == 8, "the records")
                assert daemon.bodies() == [
                    ("received", "/made", None, TRACE_ID),
                    ("answered", "/made", 201, TRACE_ID),
                    ("received", "/a%2Fb?q=caf%C3%A9", None, None),
                    ("answered", "/a%2Fb?q=caf%C3%A9", 200, None),
                    ("received", "/fails", None, None),
                    ("answered", "/fails", 500, None),
                    ("received", "/nothing", None, None),
                    ("answered", "/nothing", 500, None),
                ]
                await until(lambda: daemon.processes[0].work() == [], "the service to be idle")

        asyncio.run(main())

    def test_the_path_is_the_one_sent_when_the_application_is_mounted_below_a_root_path(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN, "--root-path", "/api") as server:
                await get(server.url, "/made")
                await until(lambda: len(daemon.bodies()) == 2, "the records")
                assert {b[1] for b in daemon.bodies()} == {"/made"}

        asyncio.run(main())

    def test_a_timer_that_is_a_task_of_its_own_is_the_service_s(self, tmp_path):
        # No code of the application is running when such a task sets its timer.
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                answer = asyncio.create_task(get(server.url, "/together"))
                await until(lambda: daemon.processes and daemon.processes[0].due() == START + 1000, "the first timer")
                await daemon.advance(START + 2000)
                assert (await answer)[0] == 200

        asyncio.run(main())

    def test_the_date_of_an_answer_is_the_clock_s(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                async with aiohttp.ClientSession() as session:
                    async with session.get(server.url + "/") as res:
                        assert res.headers["date"] == "Sat, 01 Jan 2000 00:00:00 GMT"

        asyncio.run(main())

    def test_what_runs_after_the_response_is_work_until_it_is_done(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                await get(server.url, "/background")
                await until(lambda: len(daemon.bodies()) == 2, "the answer's record")
                process = daemon.processes[0]
                await until(lambda: process.due() == START + 60_000, "the background task's timer")
                assert process.work() == ["GET /background"]
                await daemon.advance(START + 60_000)
                await until(lambda: process.work() == [], "the background task to end")

        asyncio.run(main())

    def test_a_stream_of_events_and_a_websocket_are_answered_while_they_stay_open(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                async with aiohttp.ClientSession() as session:
                    async with session.get(server.url + "/events") as events, session.ws_connect(server.url + "/ws"):
                        await events.content.readline()
                        await until(lambda: len(daemon.bodies()) == 4, "both answers")
                        assert sorted(b[:3] for b in daemon.bodies() if b[0] == "answered") == [
                            ("answered", "/events", 200),
                            ("answered", "/ws", 101),
                        ]
                        await until(lambda: daemon.processes[0].work() == [], "the service to be idle")
                    with pytest.raises(aiohttp.WSServerHandshakeError):
                        await session.ws_connect(server.url + "/refused")
                await until(lambda: len(daemon.bodies()) == 6, "the refusal")
                assert daemon.bodies()[-1][:3] == ("answered", "/refused", 403)

        asyncio.run(main())

    @unix
    def test_uvicorn_stops_when_told_to_though_its_clock_stands_still(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *UVICORN) as server:
                await get(server.url, "/")
                # Nothing uvicorn waits for itself is the service's.
                await until(lambda: daemon.processes[0].work() == [], "the service to be idle")
                assert all(m["next_due_ms"] is None for m in daemon.processes[0].messages if m["type"] == "work")
                server.child.send_signal(signal.SIGTERM)
                await until(lambda: server.child.poll() is not None, "uvicorn to stop")
                assert not [m for m in daemon.processes[0].messages if m["type"] == "escaped"]

        asyncio.run(main())


GUNICORN = ["-m", "gunicorn", "app:app", "--bind", "127.0.0.1:PORT"]


@unix
class TestGunicorn:
    @pytest.mark.parametrize("worker", ["sync", "gthread"])
    def test_requests_are_recorded_by_the_worker_that_serves_them(self, tmp_path, worker):
        write(tmp_path, app=WSGI_APP)
        (tmp_path / "file.txt").write_text("file")

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *GUNICORN, "-k", worker) as server:
                assert (await get(server.url, "/made?x=1", traceparent=HEADER))[0] == 201
                assert await get(server.url, "/stream") == (200, "one two")
                assert await get(server.url, "/file") == (200, "file")
                assert (await get(server.url, "/fails"))[0] == 500
                assert (await get(server.url, "/late"))[0] == 500
                await until(lambda: len(daemon.bodies()) == 10, "the records")
                assert daemon.bodies() == [
                    ("received", "/made?x=1", None, TRACE_ID),
                    ("answered", "/made?x=1", 201, TRACE_ID),
                    ("received", "/stream", None, None),
                    ("answered", "/stream", 200, None),
                    ("received", "/file", None, None),
                    ("answered", "/file", 200, None),
                    ("received", "/fails", None, None),
                    ("answered", "/fails", 500, None),
                    ("received", "/late", None, None),
                    ("answered", "/late", 500, None),
                ]
                assert len(daemon.processes) == 2, "the arbiter and its worker"
                await until(lambda: all(p.work() == [] for p in daemon.processes), "both to be idle")
                assert not [m for p in daemon.processes for m in p.messages if m["type"] == "escaped"]

        asyncio.run(main())

    def test_a_worker_outlives_a_move_of_the_clock_past_its_timeout(self, tmp_path):
        write(tmp_path, app=WSGI_APP)

        async def main():
            async with Daemon() as daemon, Server(daemon, tmp_path, *GUNICORN, "--timeout", "2") as server:
                before = (await get(server.url, "/"))[1].split()[0]
                await daemon.advance(START + 3_600_000)
                # Longer than gunicorn takes to look for dead workers, twice.
                await asyncio.sleep(2.5)
                assert (await get(server.url, "/"))[1].split()[0] == before

        asyncio.run(main())

    def test_aiohttp_s_worker_keeps_telling_gunicorn_it_is_alive(self, tmp_path):
        app = """
        import os
        from aiohttp import web

        async def pid(request):
            return web.Response(text=str(os.getpid()))

        app = web.Application()
        app.router.add_get("/", pid)
        """
        write(tmp_path, app=app)

        async def main():
            args = [*GUNICORN, "-k", "aiohttp.GunicornWebWorker", "--timeout", "2"]
            async with Daemon() as daemon, Server(daemon, tmp_path, *args) as server:
                before = await get(server.url, "/")
                await asyncio.sleep(3.5)
                assert await get(server.url, "/") == before

        asyncio.run(main())

    def test_random_numbers_in_a_worker_follow_the_seed(self, tmp_path):
        write(tmp_path, app=WSGI_APP)

        async def draw():
            async with Daemon() as daemon, Server(daemon, tmp_path, *GUNICORN) as server:
                return (await get(server.url, "/"))[1].split()[1]

        assert asyncio.run(draw()) == asyncio.run(draw())

    def test_its_asgi_worker_is_seen_too(self, tmp_path):
        write(tmp_path, app=ASGI_APP)

        async def main():
            args = [*GUNICORN, "-k", "asgi"]
            async with Daemon() as daemon, Server(daemon, tmp_path, *args) as server:
                await get(server.url, "/made", traceparent=HEADER)
                await until(lambda: len(daemon.bodies()) == 2, "the records")
                assert daemon.bodies() == [("received", "/made", None, TRACE_ID), ("answered", "/made", 201, TRACE_ID)]
                await until(lambda: all(p.work() == [] for p in daemon.processes), "both to be idle")

        asyncio.run(main())


def test_waitress_is_seen(tmp_path):
    write(tmp_path, app=WSGI_APP)
    (tmp_path / "file.txt").write_text("file")

    async def main():
        args = ["-m", "waitress", "--listen", "127.0.0.1:PORT", "app:app"]
        async with Daemon() as daemon, Server(daemon, tmp_path, *args) as server:
            await get(server.url, "/made?x=1", traceparent=HEADER)
            # waitress can send an answer before the thread that made it is done.
            await until(lambda: len(daemon.bodies()) == 2, "the first answer's record")
            assert await get(server.url, "/file") == (200, "file")
            await until(lambda: len(daemon.bodies()) == 4, "the records")
            assert daemon.bodies() == [
                ("received", "/made?x=1", None, TRACE_ID),
                ("answered", "/made?x=1", 201, TRACE_ID),
                ("received", "/file", None, None),
                ("answered", "/file", 200, None),
            ]
            await until(lambda: daemon.processes[0].work() == [], "the service to be idle")

    asyncio.run(main())


@needs("django")
def test_django_s_development_server_ends_each_request_of_a_kept_connection_and_answers_a_stream(tmp_path):
    write(
        tmp_path,
        manage="""
        import sys, time
        from django.conf import settings
        from django.core.management import execute_from_command_line
        from django.http import HttpResponse, StreamingHttpResponse
        from django.urls import path

        settings.configure(DEBUG=True, SECRET_KEY="x", ALLOWED_HOSTS=["*"], ROOT_URLCONF=__name__)

        def events(request):
            def forever():
                yield "data: 1\\n\\n"
                time.sleep(60)
            return StreamingHttpResponse(forever(), content_type="text/event-stream")

        urlpatterns = [path("made", lambda request: HttpResponse("made", status=201)), path("events", events)]
        execute_from_command_line(sys.argv)
        """,
    )

    async def main():
        args = ["manage.py", "runserver", "127.0.0.1:PORT", "--noreload", "--skip-checks"]
        async with Daemon() as daemon, Server(daemon, tmp_path, *args) as server:
            async with aiohttp.ClientSession() as session:
                for _ in range(2):
                    async with session.get(server.url + "/made", headers={"traceparent": HEADER}) as res:
                        await res.read()
                await until(lambda: len(daemon.bodies()) == 4, "the records")
                assert daemon.bodies() == 2 * [
                    ("received", "/made", None, TRACE_ID),
                    ("answered", "/made", 201, TRACE_ID),
                ]
                await until(lambda: daemon.processes[0].work() == [], "the service to be idle")
                async with session.get(server.url + "/events") as events:
                    await events.content.readline()
                    await until(lambda: len(daemon.bodies()) == 6, "the stream's answer")
                    assert daemon.bodies()[-1] == ("answered", "/events", 200, None)
                    await until(lambda: daemon.processes[0].work() == [], "the service to be idle")

    asyncio.run(main())
