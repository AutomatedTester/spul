"""The Python probe in an aiohttp service: requests its server answers and
calls its client makes, and aiohttp's own timers kept off the virtual
clock's work. Each check runs in a fresh interpreter, as in test_install,
with aiohttp installed as pyproject.toml's ``test`` extra."""

import os
import subprocess
import sys
import textwrap

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import asyncio, json, sys
sys.path.insert(0, %r)
from spul_probe import _http, _service
HEADER = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
TRACE_ID = "a21624277586e6a45bcb144877366f07"

class Probe:
    def __init__(self):
        self.work = _service.Work([], lambda: None)
        self.records = []
    def record(self, body, t):
        self.records.append((body, t.trace_id if t else None))
    def now(self):
        return 0.0

probe = Probe()
""" % SRC

SERVE = """
from aiohttp import web, ClientSession

async def serve(app):
    runner = web.AppRunner(app)
    await runner.setup()
    site = web.TCPSite(runner, "127.0.0.1", 0)
    await site.start()
    return runner, "http://127.0.0.1:%d" % runner.addresses[0][1]
"""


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


class TestServer:
    def test_a_request_is_work_in_its_trace_and_recorded_received_and_answered(self):
        out = run(
            """
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            seen = []
            async def hello(request):
                seen.append([i for i in probe.work.items() if i["kind"] == "request"])
                seen.append(_http.trace.get().trace_id)
                return web.Response(text="hello")
            async def missing(request):
                raise web.HTTPNotFound()

            async def main():
                app = web.Application()
                app.router.add_get("/hello", hello)
                app.router.add_get("/missing", missing)
                runner, url = await serve(app)
                async with ClientSession() as s:
                    async with s.get(url + "/hello?x=1", headers={"traceparent": HEADER}) as r:
                        print(r.status, await r.text())
                    async with s.get(url + "/missing") as r:
                        print(r.status)
                await runner.cleanup()

            asyncio.run(main())
            print(json.dumps(seen))
            print(json.dumps(probe.work.items()))
            for body, trace_id in probe.records:
                body.pop("duration_ms", None)
                print(json.dumps([body, trace_id], sort_keys=True))
            """
        )
        lines = out.split("\n")
        assert lines[0] == "200 hello"
        assert lines[1] == "404"
        assert (
            lines[2] == '[[{"kind": "request", "id": "GET /hello?x=1", "trace_id": "a21624277586e6a45bcb144877366f07"}],'
            ' "a21624277586e6a45bcb144877366f07"]'
        )
        assert lines[3] == "[]"
        requests = [line for line in lines[4:] if '"request"' in line]
        assert (
            requests == [
                '[{"kind": "request", "method": "GET", "path": "/hello?x=1", "phase": "received"}, "a21624277586e6a45bcb144877366f07"]',
                '[{"kind": "request", "method": "GET", "path": "/hello?x=1", "phase": "answered", "status": 200}, "a21624277586e6a45bcb144877366f07"]',
                '[{"kind": "request", "method": "GET", "path": "/missing", "phase": "received"}, null]',
                '[{"kind": "request", "method": "GET", "path": "/missing", "phase": "answered", "status": 404}, null]',
            ]
        )

    def test_aiohttp_imported_after_the_probe_installs_is_instrumented(self):
        out = run(
            """
            print("aiohttp" in sys.modules)
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            async def hello(request):
                return web.Response(text=str(len([i for i in probe.work.items() if i["kind"] == "request"])))

            async def main():
                app = web.Application()
                app.router.add_get("/hello", hello)
                runner, url = await serve(app)
                async with ClientSession() as s:
                    async with s.get(url + "/hello") as r:
                        print(await r.text())
                await runner.cleanup()

            asyncio.run(main())
            """
        )
        assert out.split("\n") == ["False", "1"]


class TestWebSocket:
    def test_an_open_websocket_is_answered_and_not_work(self):
        out = run(
            """
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            async def ws(request):
                socket = web.WebSocketResponse()
                await socket.prepare(request)
                async for message in socket:
                    await socket.send_str("work: %d" % len([i for i in probe.work.items() if i["kind"] == "request"]))
                return socket

            async def main():
                app = web.Application()
                app.router.add_get("/ws", ws)
                runner, url = await serve(app)
                async with ClientSession() as s:
                    async with s.ws_connect(url + "/ws") as socket:
                        await socket.send_str("hi")
                        print((await socket.receive()).data)
                        print(json.dumps([b for b, _ in probe.records if b["phase"] == "answered"][0]["status"]))
                await runner.cleanup()

            asyncio.run(main())
            """,
        )
        assert out.split("\n") == ["work: 0", "101"]


class TestImport:
    def test_looking_for_aiohttp_without_importing_it_leaves_the_hook(self):
        out = run(
            """
            import importlib.util
            _http.instrument_aiohttp(probe)
            importlib.util.find_spec("aiohttp.web_protocol")
            import aiohttp.web_protocol
            print(aiohttp.web_protocol.RequestHandler._handle_request.__qualname__)
            """
        )
        assert "RequestHandler" not in out

    def test_instrumenting_that_fails_never_breaks_the_import_even_when_warnings_are_errors(self):
        out = run(
            """
            import warnings
            warnings.simplefilter("error")
            def boom(module):
                raise RuntimeError("no")
            _http.after_import("csv", boom)
            import csv
            print(csv.__name__)
            """
        )
        assert out == "csv"


class TestClient:
    def test_headers_given_as_an_iterator_are_all_sent(self):
        out = run(
            """
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            async def echo(request):
                return web.Response(text="%s %s" % (request.headers.get("x-key"), request.headers.get("traceparent")))

            async def call(request):
                async with ClientSession() as s:
                    async with s.get(request.app["echo"] + "/echo", headers=(p for p in [("X-Key", "k")])) as r:
                        return web.Response(text=await r.text())

            async def main():
                echo_app = web.Application()
                echo_app.router.add_get("/echo", echo)
                echo_runner, echo_url = await serve(echo_app)
                app = web.Application()
                app["echo"] = echo_url
                app.router.add_get("/call", call)
                runner, url = await serve(app)
                async with ClientSession() as s:
                    async with s.get(url + "/call", headers={"traceparent": HEADER}) as r:
                        print(await r.text())
                await runner.cleanup()
                await echo_runner.cleanup()

            asyncio.run(main())
            """,
        )
        assert out == "k 00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"


    def test_a_call_made_while_serving_carries_the_trace_and_is_message_work(self):
        out = run(
            """
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            echoed = []
            during = []
            async def echo(request):
                echoed.append(request.headers.get("traceparent"))
                # The test's own call to /call is work too: only the calls to /echo.
                during.append([i for i in probe.work.items() if i["kind"] == "message" and i["id"].endswith("/echo")])
                return web.Response(text="echo")

            async def call(request):
                async with ClientSession() as s:
                    async with s.get(request.app["echo"] + "/echo") as r:
                        body = await r.text()
                    # A call with a traceparent of its own keeps it.
                    own = "00-11111111111111111111111111111111-2222222222222222-01"
                    async with s.get(request.app["echo"] + "/echo", headers={"TraceParent": own}) as r:
                        await r.text()
                return web.Response(text=body)

            async def main():
                echo_app = web.Application()
                echo_app.router.add_get("/echo", echo)
                echo_runner, echo_url = await serve(echo_app)
                app = web.Application()
                app["echo"] = echo_url
                app.router.add_get("/call", call)
                runner, url = await serve(app)
                async with ClientSession() as s:
                    async with s.get(url + "/call", headers={"traceparent": HEADER}) as r:
                        print(await r.text())
                    # Outside a request: no trace is invented.
                    async with s.get(echo_url + "/echo") as r:
                        await r.text()
                await runner.cleanup()
                await echo_runner.cleanup()
                print(echo_url)

            asyncio.run(main())
            print(json.dumps(echoed))
            print(json.dumps(during))
            print(json.dumps(probe.work.items()))
            """
        )
        lines = out.split("\n")
        assert lines[0] == "echo"
        echo_url = lines[1]
        own = "00-11111111111111111111111111111111-2222222222222222-01"
        header = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
        # The last call is the test's own, made outside the probe's trace.
        assert lines[2] == '["%s", "%s", null]' % (header, own)
        trace_id = "a21624277586e6a45bcb144877366f07"
        message = {"kind": "message", "id": "GET %s/echo" % echo_url}
        import json

        during = json.loads(lines[3])
        assert during[0] == [dict(message, trace_id=trace_id)]
        assert during[1] == [dict(message, trace_id=trace_id)]
        # The test's own call from outside any request is work with no trace.
        assert during[2] == [message]
        assert lines[4] == "[]"


class TestClock:
    def test_aiohttp_own_timers_are_not_work_or_due_but_the_handler_timers_are(self):
        out = run(
            """
            from spul_probe import _clock
            START = 946684800000
            class Hooks:
                def due(self, id):
                    return probe.work.add({"kind": "timer", "id": id})
                def changed(self):
                    pass
            clock = _clock.VirtualClock(START, 7, Hooks())
            _clock.install(clock, lambda api, detail=None: None)
            _http.instrument_aiohttp(probe)
            """,
            SERVE,
            """
            import threading
            states = []
            async def hello(request):
                return web.Response(text="hello")
            async def later(request):
                await asyncio.sleep(1)
                return web.Response(text="later")

            loop = asyncio.new_event_loop()
            threading.Thread(target=loop.run_forever, daemon=True).start()

            async def setup():
                app = web.Application()
                app.router.add_get("/hello", hello)
                app.router.add_get("/later", later)
                return await serve(app)

            runner, url = asyncio.run_coroutine_threadsafe(setup(), loop).result(10)

            async def get(path):
                # A client with a timeout and a kept-alive connection, both
                # of which aiohttp keeps with timers of its own.
                async with ClientSession(timeout=__import__("aiohttp").ClientTimeout(total=60)) as s:
                    async with s.get(url + path) as r:
                        return await r.text()

            print(asyncio.run_coroutine_threadsafe(get("/hello"), loop).result(10))
            states.append(clock.state())
            pending = asyncio.run_coroutine_threadsafe(get("/later"), loop)
            import time
            deadline = _clock._real_monotonic() + 10
            while clock.state()["next_due_ms"] is None and _clock._real_monotonic() < deadline:
                time.sleep(0.01)
            states.append(clock.state())
            clock.advance(START + 1000)
            print(pending.result(10))
            states.append(clock.state())
            print(json.dumps(states))
            """
        )
        lines = out.split("\n")
        assert lines[:2] == ["hello", "later"]
        import json

        states = json.loads(lines[2])
        start = 946684800000
        assert states[0] == {"now_ms": start, "fired": 0, "pending": 0, "next_due_ms": None}
        assert states[1] == {"now_ms": start, "fired": 0, "pending": 1, "next_due_ms": start + 1000}
        assert states[2] == {"now_ms": start + 1000, "fired": 0, "pending": 0, "next_due_ms": None}



def test_every_hook_on_one_module_runs():
    out = run(
        """
        _http.after_import("csv", lambda module: print("one"))
        _http.after_import("csv", lambda module: print("two"))
        import csv
        """
    )
    assert out.split("\n") == ["one", "two"]
