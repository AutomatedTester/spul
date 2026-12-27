"""The Python probe installed in a process of its own: its virtual clock in
place of the runtime's, and its HTTP instrumentation, each checked in a
fresh interpreter so this one stays untouched."""

import os
import subprocess
import sys
import textwrap
import pytest

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src")

PRELUDE = """
import sys
sys.path.insert(0, %r)
from spul_probe import _clock
START = 946684800000
escaped = []
class Hooks:
    def due(self, id):
        return lambda: None
    def changed(self):
        pass
clock = _clock.VirtualClock(START, 7, Hooks())
def install():
    _clock.install(clock, lambda api, detail=None: escaped.append(api))
""" % SRC


def run(code, timeout=20):
    """Runs ``code`` after the prelude; returns its stdout, failing on error."""
    out = subprocess.run(
        [sys.executable, "-c", PRELUDE + textwrap.dedent(code)],
        capture_output=True,
        text=True,
        timeout=timeout,
        env={k: v for k, v in os.environ.items() if not k.startswith("SPUL_")},
    )
    if out.returncode != 0:
        raise AssertionError("the script failed:\n" + out.stderr)
    return out.stdout.strip()


class TestInstall:
    def test_datetime_and_date_keep_their_types(self):
        out = run(
            """
            install()
            import datetime
            now = datetime.datetime.now()
            print(now.timestamp() * 1000 == START)
            print(isinstance(now, datetime.date), isinstance(now, datetime.datetime))
            print(isinstance(now.date(), datetime.date), isinstance(datetime.date.today(), datetime.date))
            print(issubclass(datetime.datetime, datetime.date))
            import json
            print(json.dumps({"d": now.isoformat()}) != "")
            """
        )
        assert out.split("\n") == ["True", "True True", "True True", "True", "True"]

    def test_datetime_and_date_are_still_the_runtime_s_own_types(self):
        # Libraries subclass them with metaclasses of their own (pydantic.v1
        # does), look them up by type, and hold ones they imported earlier.
        out = run(
            """
            import datetime
            before = datetime.datetime, datetime.date
            install()
            print((datetime.datetime, datetime.date) == before, type(datetime.datetime.now()) is before[0])
            print(before[0].now(datetime.timezone.utc).timestamp() * 1000 == START)
            print(before[0].utcnow().isoformat(), before[1].today() == before[0].fromtimestamp(START / 1000).date())

            class Meta(type):
                pass

            class Stamp(datetime.datetime, metaclass=Meta):
                pass

            class Day(datetime.date, metaclass=Meta):
                pass

            print(type(Stamp.now()) is Stamp, type(Day.today()) is Day, Stamp.now().timestamp() * 1000 == START)
            """
        )
        assert out.split("\n") == ["True True", "True", "2000-01-01T00:00:00 True", "True True True"]

    def test_time_struct_functions_read_the_clock(self):
        out = run(
            """
            install()
            import time
            print(time.localtime() == time.localtime(START / 1000), time.gmtime() == time.gmtime(START / 1000))
            print(time.ctime() == time.ctime(START / 1000), time.strftime("%Y") == "2000")
            """
        )
        assert out.split("\n") == ["True True", "True True"]

    def test_waits_on_a_deadline_in_the_standard_library_keep_real_time(self):
        out = run(
            """
            install()
            import queue
            try:
                queue.Queue().get(timeout=0.05)
            except queue.Empty:
                print("empty")
            """,
            timeout=10,
        )
        assert out == "empty"

    def test_a_timer_cancelled_after_release_does_not_run(self):
        out = run(
            """
            install()
            import asyncio
            async def main():
                ran = []
                t = asyncio.get_running_loop().call_later(0.01, lambda: ran.append(1))
                clock.release()
                await asyncio.sleep(0)
                t.cancel()
                await asyncio.sleep(0.05)
                return ran
            print(asyncio.run(main()))
            """
        )
        assert out == "[]"

    def test_looking_for_an_event_loop_that_is_not_installed_escapes_nothing(self):
        # As uvicorn looks for one, to choose its loop.
        out = run(
            """
            install()
            sys.path[:] = [p for p in sys.path if "site-packages" not in p]
            for name in ("uvloop", "zuvloop"):
                try:
                    __import__(name)
                except ImportError:
                    print("no", name)
            print(escaped)
            """
        )
        assert out.split("\n") == ["no uvloop", "no zuvloop", "[]"]

    @pytest.mark.skipif(sys.platform == "win32", reason="uvloop does not run on Windows")
    @pytest.mark.parametrize("first", ["pass", "import uvloop"])
    def test_uvloop_s_timers_are_on_the_clock(self, first):
        out = run(
            """
            import asyncio, threading
            %s
            install()
            import uvloop
            ran = []
            moved = threading.Event()

            def move():
                clock.advance(START + 40_000)
                moved.set()

            async def main():
                loop = asyncio.get_running_loop()
                print(type(loop) is uvloop.Loop, loop.time())
                gone = loop.call_later(5, ran.append, "cancelled")
                gone.cancel()
                loop.call_at(loop.time() + 20, ran.append, "twenty")
                loop.call_later(10, ran.append, "ten")
                await asyncio.sleep(0)
                print(ran, clock.state()["pending"], clock.state()["next_due_ms"] == START + 10_000)
                sleeping = asyncio.create_task(asyncio.sleep(30))
                await asyncio.sleep(0)
                state = await loop.run_in_executor(None, clock.advance, START + 30_000)
                await sleeping
                print(ran, state["fired"], state["pending"], loop.time())
                # The clock moves once the wait below has set its timer.
                advanced = loop.create_task(asyncio.to_thread(moved.wait))
                loop.call_soon(lambda: loop.call_soon(loop.run_in_executor, None, move))
                try:
                    await asyncio.wait_for(asyncio.Event().wait(), 10)
                except asyncio.TimeoutError:
                    print("timed out")
                await advanced
                # The daemon goes away: what waits goes on in real time.
                waiting = asyncio.create_task(asyncio.sleep(0.05))
                await asyncio.sleep(0)
                clock.release()
                await waiting
                await asyncio.sleep(0.01)
                print("released")

            uvloop.run(main())
            print(escaped)
            """
            % first
        )
        assert out.split("\n") == [
            "True 1000.0",
            "[] 2 True",
            "['ten', 'twenty'] 3 0 1030.0",
            "timed out",
            "released",
            "[]",
        ]

    @pytest.mark.skipif(not hasattr(os, "fork"), reason="needs fork")
    def test_a_forked_child_draws_its_own_random_numbers(self):
        out = run(
            """
            install()
            import os, random, uuid
            from spul_probe import _service
            os.register_at_fork(after_in_child=_service._reseed_child, before=_service._count_fork)
            _service.current = type("P", (), {"clock": clock})()
            r, w = os.pipe()
            pid = os.fork()
            if pid == 0:
                os.write(w, ("%s %s" % (random.random(), uuid.uuid4())).encode())
                os._exit(0)
            os.waitpid(pid, 0)
            child = os.read(r, 200).decode()
            print(child != "%s %s" % (random.random(), uuid.uuid4()))
            """
        )
        assert out == "True"


class TestWsgiref:
    def test_a_wsgiref_request_is_answered_and_its_work_ends(self):
        out = run(
            """
            from spul_probe import _http
            from spul_probe._service import Work
            import threading, urllib.request
            records = []
            class P:
                work = Work([], lambda: None)
                def record(self, body, t):
                    records.append((body["phase"], body.get("status")))
                def now(self):
                    return 0.0
            p = P()
            _http.instrument_server(p)
            from wsgiref.simple_server import make_server, WSGIRequestHandler
            class Quiet(WSGIRequestHandler):
                def log_message(self, *a):
                    pass
            def app(environ, start):
                start("201 Created", [("content-type", "text/plain")])
                return [b"ok"]
            server = make_server("127.0.0.1", 0, app, handler_class=Quiet)
            serving = threading.Thread(target=server.handle_request, daemon=True)
            serving.start()
            urllib.request.urlopen("http://127.0.0.1:%d/x" % server.server_address[1]).read()
            serving.join(10)
            print(records, p.work.items())
            """
        )
        assert out == "[('received', None), ('answered', 201)] []"

