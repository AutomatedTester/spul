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

    def test_sleep_and_thread_timers_wait_for_the_clock(self):
        out = run(
            """
            install()
            import threading, time
            ran = []
            def note(name):
                ran.append((name, int(clock.now - START)))
            def nap():
                time.sleep(2)
                note("slept")
            threading.Thread(target=nap, daemon=True).start()
            while clock.state()["pending"] != 1:
                time.sleep(0)
            threading.Timer(1, note, ["timer"]).start()
            # It waits from when it was started, not once its thread runs.
            print(clock.state())
            gone = threading.Timer(0.5, note, ["cancelled"])
            gone.start()
            gone.cancel()
            print(clock.state()["pending"])

            class Every(threading.Timer):
                def run(self):
                    while not self.finished.wait(self.interval):
                        self.function(*self.args, **self.kwargs)
            every = Every(3, note, ["every"])
            every.start()
            # A step at a time: a busy machine can keep a thread from its next
            # wait, or from what it notes, until the clock has moved on.
            for due in 1_000, 2_000, 3_000, 6_000, 9_000:
                while clock.next_due() != START + due:
                    _clock._real_sleep(0.001)
                seen = len(ran)
                print(clock.advance(START + due)["fired"], end=" ")
                while len(ran) == seen:
                    _clock._real_sleep(0.001)
            while clock.next_due() != START + 12_000:
                _clock._real_sleep(0.001)
            print(clock.advance(START + 9_500))
            every.cancel()
            every.join()
            print(ran, clock.state()["pending"], escaped)
            """
        )
        assert out.split("\n") == [
            "{'now_ms': 946684800000, 'fired': 0, 'pending': 2, 'next_due_ms': 946684801000.0}",
            "2",
            "1 1 1 1 1 {'now_ms': 946684809500.0, 'fired': 0, 'pending': 1, 'next_due_ms': 946684812000.0}",
            "[('timer', 1000), ('slept', 2000), ('every', 3000), ('every', 6000), ('every', 9000)] 0 []",
        ]

    def test_a_thread_timer_due_now_is_work_until_it_has_run_or_sleeps(self):
        out = run(
            """
            import threading, time
            work = []
            def due(id):
                work.append(id.split("#")[0])
                return work.pop
            Hooks.due = staticmethod(due)
            install()
            gate = threading.Event()
            timer = threading.Timer(0, gate.wait)
            timer.start()
            print(work, clock.state()["pending"])
            gate.set()
            timer.join()
            print(work, clock.state()["pending"])
            # A loop that goes on in the background is not.
            def background():
                while True:
                    time.sleep(5)
            timer = threading.Timer(0, background)
            timer.daemon = True
            timer.start()
            # Its wait is there a moment before its work ends.
            while work or clock.next_due() is None:
                time.sleep(0)
            print(work, clock.state()["pending"])
            """
        )
        assert out.split("\n") == ["['threading.Timer'] 1", "[] 0", "[] 1"]

    def test_a_thread_timer_s_own_waits_are_as_the_runtime_s(self):
        out = run(
            """
            install()
            import threading, time
            ran = []
            class RunsFirst(threading.Timer):
                def run(self):
                    while len(ran) < 3:
                        ran.append(int(clock.now - START))
                        time.sleep(2)
                        self.finished.wait(self.interval)
            timer = RunsFirst(5, None)
            timer.start()
            # A step at a time: a busy machine can keep the thread from its next
            # wait until the clock is past the time that wait begins.
            for due in 2_000, 7_000, 9_000, 14_000, 16_000:
                while clock.next_due() != START + due:
                    _clock._real_sleep(0.001)
                if due < 16_000:
                    clock.advance(START + due)
            print(ran)
            timer.finished.set()
            clock.advance(START + 16_000)
            timer.join()
            print(clock.state()["pending"])

            class Waits(threading.Timer):
                def run(self):
                    print(self.finished.wait())
            timer = Waits(1, None)
            timer.start()
            clock.advance(START + 20_000)
            timer.cancel()
            timer.join()

            threading.excepthook = lambda args: print(args.exc_type.__name__)
            for never in (float("inf"), "1"):
                timer = threading.Timer(never, None)
                timer.start()
                timer.join()
                print(clock.state()["pending"], clock.next_due())
            """
        )
        assert out.split("\n") == ["[0, 7000, 14000]", "0", "True", "OverflowError", "0 None", "TypeError", "0 None"]

    def test_a_thread_can_do_nothing_but_sleep(self):
        out = run(
            """
            install()
            import _thread, time
            _thread.start_new_thread(time.sleep, (1,))
            while clock.state()["pending"] != 1:
                time.sleep(0)
            print(clock.advance(START + 1000)["fired"])
            """
        )
        assert out == "1"

    def test_sleep_checks_what_it_is_given(self):
        out = run(
            """
            install()
            import time
            time.sleep(0)
            for bad in (-1, "1", None, float("nan"), float("inf")):
                try:
                    time.sleep(bad)
                except Exception as e:
                    print(type(e).__name__)
            """
        )
        assert out.split() == ["ValueError", "TypeError", "TypeError", "ValueError", "OverflowError"]

    def test_the_standard_library_and_servers_sleep_in_real_time(self):
        out = run(
            """
            install()
            import subprocess, sys, time
            child = subprocess.Popen([sys.executable, "-c", "input()"], stdin=subprocess.PIPE)
            try:
                child.wait(0.2)
            except subprocess.TimeoutExpired:
                print("timed out")
            child.communicate(b"\\n")
            for name in ("gunicorn.sock", "psycopg_pool.pool", "waitress.wasyncore"):
                exec("from time import sleep; sleep(0.001)", {"__name__": name})
            print(clock.state()["pending"], escaped)
            """
        )
        assert out.split("\n") == ["timed out", "0 []"]

    @pytest.mark.skipif(not hasattr(os, "fork"), reason="needs signals that interrupt a wait")
    def test_a_signal_can_end_a_sleep(self):
        out = run(
            """
            import signal, time
            def stop(*_):
                raise SystemExit
            signal.signal(signal.SIGALRM, stop)
            install()
            signal.setitimer(signal.ITIMER_REAL, 0.1)
            try:
                time.sleep(60)
            except SystemExit:
                print(clock.state()["pending"])
            # As it tells the daemon that it sleeps.
            Hooks.changed = stop
            try:
                time.sleep(60)
            except SystemExit:
                Hooks.changed = lambda self: None
                print(clock.state()["pending"])
            """
        )
        assert out.split() == ["0", "0"]

    @pytest.mark.skipif(not hasattr(os, "fork"), reason="needs signals that interrupt a wait")
    def test_a_signal_s_handler_can_sleep_for_longer_than_what_it_interrupts(self):
        out = run(
            """
            import signal, threading, time
            signal.signal(signal.SIGALRM, lambda *_: time.sleep(5))
            install()
            def move():
                while clock.state()["pending"] != 2:
                    time.sleep(0)
                clock.advance(START + 2000)
                print(clock.state()["pending"])
                clock.advance(START + 6000)
            threading.Thread(target=move, daemon=True).start()
            signal.setitimer(signal.ITIMER_REAL, 0.1)
            time.sleep(1)
            print("woke")
            """
        )
        assert out.split() == ["1", "woke"]

    @pytest.mark.skipif(not hasattr(os, "fork"), reason="needs fork")
    def test_a_forked_child_sleeps_on_the_clock(self):
        out = run(
            """
            import os, threading, time
            install()
            threading.Thread(target=lambda: time.sleep(5), daemon=True).start()
            while clock.state()["pending"] != 1:
                time.sleep(0)
            if os.fork() == 0:
                clock.after_fork()
                print(clock.state()["pending"], flush=True)
                threading.Timer(1, lambda: print("ran", clock.now - START, flush=True)).start()
                clock.advance(START + 1000)
                os._exit(0)
            os.wait()
            print(clock.state()["pending"])
            """
        )
        assert out.split("\n") == ["0", "ran 1000.0", "1"]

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

