"""The Python probe with httpx, the client most ASGI services call others
with: its calls are message work in the trace they are made in, and its
timeouts are not the service's timers. Each check runs in a fresh
interpreter, as in test_install, with httpx installed as pyproject.toml's
``test`` extra."""

import json
import os
import subprocess
import sys
import textwrap

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import asyncio, json, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
sys.path.insert(0, %r)
from spul_probe import _clock, _http, _service
HEADER = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
OWN = "00-11111111111111111111111111111111-2222222222222222-01"

class Probe:
    def __init__(self):
        self.work = _service.Work([], lambda: None)
    def record(self, body, t):
        pass
    def now(self):
        return 0.0

probe = Probe()
seen = []

class Echo(BaseHTTPRequestHandler):
    def do_GET(self):
        seen.append([self.headers.get("traceparent"), probe.work.items()])
        self.send_response(200)
        self.send_header("content-length", "4")
        self.end_headers()
        self.wfile.write(b"echo")
    def log_message(self, *args):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Echo)
threading.Thread(target=server.serve_forever, daemon=True).start()
URL = "http://127.0.0.1:%%d/echo" %% server.server_address[1]
""" % SRC


def run(code, timeout=30):
    """Runs ``code`` after the prelude; returns the JSON it prints."""
    out = subprocess.run(
        [sys.executable, "-c", PRELUDE + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=timeout,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return json.loads(out.stdout)


HEADER = "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
OWN = "00-11111111111111111111111111111111-2222222222222222-01"
TRACE_ID = "a21624277586e6a45bcb144877366f07"


def check(out):
    url = out["url"]
    assert out["seen"] == [
        [HEADER, [{"kind": "message", "id": "GET %s" % url, "trace_id": TRACE_ID}]],
        [OWN, [{"kind": "message", "id": "GET %s" % url, "trace_id": TRACE_ID}]],
        # Outside a request: no trace is invented.
        [None, [{"kind": "message", "id": "GET %s" % url}]],
    ]
    assert out["left"] == []


def test_a_call_of_an_async_client_carries_the_trace_and_is_message_work_until_answered():
    check(
        run(
            """
            _http.instrument_httpx(probe)
            import httpx

            async def main():
                async with httpx.AsyncClient() as client:
                    token = _http.trace.set(_http.parse_traceparent(HEADER))
                    await client.get(URL)
                    await client.get(URL, headers={"TraceParent": OWN})
                    _http.trace.reset(token)
                    await client.get(URL)

            asyncio.run(main())
            print(json.dumps({"url": URL, "seen": seen, "left": probe.work.items()}))
            """
        )
    )


def test_a_call_of_a_sync_client_does_too():
    check(
        run(
            """
            import httpx
            _http.instrument_httpx(probe)

            with httpx.Client() as client:
                token = _http.trace.set(_http.parse_traceparent(HEADER))
                client.get(URL)
                client.get(URL, headers={"TraceParent": OWN})
                _http.trace.reset(token)
                client.get(URL)
            print(json.dumps({"url": URL, "seen": seen, "left": probe.work.items()}))
            """
        )
    )


def test_a_call_that_cannot_be_made_is_not_left_as_work():
    out = run(
        """
        _http.instrument_httpx(probe)
        import httpx, socket
        taken = socket.socket()
        taken.bind(("127.0.0.1", 0))  # Bound and not listening: refused.

        async def main():
            async with httpx.AsyncClient() as client:
                try:
                    await client.get("http://127.0.0.1:%d/" % taken.getsockname()[1])
                except httpx.ConnectError:
                    return "refused"

        print(json.dumps([asyncio.run(main()), probe.work.items()]))
        """
    )
    assert out == ["refused", []]


def test_httpx_s_timeouts_are_its_own_and_an_application_s_anyio_timers_are_the_service_s():
    out = run(
        """
        class Hooks:
            def due(self, id):
                return lambda: None
            def busy(self):
                return False
            def changed(self):
                pass

        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)
        import anyio, httpx
        pending = []

        class Slow(BaseHTTPRequestHandler):
            def do_GET(self):
                # The client is waiting for this answer, with its timeout set.
                pending.append(clock.state()["pending"])
                self.send_response(204)
                self.end_headers()
            def log_message(self, *args):
                pass

        slow = ThreadingHTTPServer(("127.0.0.1", 0), Slow)
        threading.Thread(target=slow.serve_forever, daemon=True).start()

        async def main():
            async with httpx.AsyncClient() as client:
                await client.get("http://127.0.0.1:%d/" % slow.server_address[1])
            async def wait():
                with anyio.move_on_after(60):
                    await asyncio.Event().wait()
            task = asyncio.create_task(wait())
            for _ in range(5):
                await asyncio.sleep(0)
            pending.append(clock.state()["pending"])
            task.cancel()

        asyncio.run(main())
        print(json.dumps(pending))
        """
    )
    assert out == [0, 1]


def test_a_library_s_keep_alive_is_not_work_whichever_way_it_sets_it():
    out = run(
        """
        class Hooks:
            def due(self, id):
                return lambda: None
            def busy(self):
                return False
            def changed(self):
                pass

        clock = _clock.VirtualClock(1000.0, 7, Hooks())
        _clock.install(clock, lambda api, detail=None: None)

        async def main():
            loop = asyncio.get_running_loop()
            for name in ("asyncpg.pool", "httpcore._async", "shop.views"):
                space = {"__name__": name}
                exec("def keep_alive(loop):\\n    loop.call_later(300, print)", space)
                space["keep_alive"](loop)
            return clock.state()["pending"]

        print(json.dumps(asyncio.run(main())))
        """
    )
    assert out == 1
