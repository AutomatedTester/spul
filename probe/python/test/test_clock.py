"""The Python service probe's virtual clock, without installing it: asyncio
timers due later wait for advance, which runs them in due order on their
loop; timers due now run as callbacks and are work until they have."""

import asyncio
import contextvars
import os
import queue
import sys
import threading
import time

import pytest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "src"))

from spul_probe import _clock  # noqa: E402
from spul_probe._clock import VirtualClock, _RealTimers  # noqa: E402

START = 946684800000
#: What a loop's clock says at ``START``.
UP = VirtualClock(START, 1, None).monotonic()


class Hooks:
    def __init__(self):
        self.work = []
        self.changes = 0

    def due(self, id):
        self.work.append(id)
        return lambda: self.work.remove(id)

    def changed(self):
        self.changes += 1


class LoopThread:
    def __init__(self):
        self.loop = asyncio.new_event_loop()
        self.thread = threading.Thread(target=self.loop.run_forever, daemon=True)
        self.thread.start()

    def call(self, fn):
        """Runs ``fn`` on the loop's thread and returns what it returns."""
        done = threading.Event()
        out = []
        self.loop.call_soon_threadsafe(lambda: (out.append(fn()), done.set()))
        done.wait(5)
        return out[0]

    def turn(self):
        self.call(lambda: None)
        self.call(lambda: None)

    def close(self):
        self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join(5)
        self.loop.close()


class BusyHooks(Hooks):
    """Hooks whose service says whether it has work of its own."""

    def __init__(self):
        super().__init__()
        self.is_busy = False

    def busy(self):
        return self.is_busy


class TestLibraryTimer:
    """Timers a library sets for itself (keep-alive, timeouts)."""

    def setup_method(self):
        self.hooks = BusyHooks()
        self.clock = VirtualClock(START, 7, self.hooks)
        self.lt = LoopThread()

    def teardown_method(self):
        self.lt.close()

    def test_are_due_only_while_the_service_has_work(self):
        ran = []
        self.lt.call(lambda: self.clock.call_at(self.lt.loop, UP + 2.0, lambda: ran.append(1), (), None, True))
        assert self.clock.state() == {"now_ms": START, "fired": 0, "pending": 0, "next_due_ms": None}
        assert self.clock.next_due() is None
        # A held call's timeout is what ends it: advancing to the next due
        # timer must reach it.
        self.hooks.is_busy = True
        assert self.clock.state() == {"now_ms": START, "fired": 0, "pending": 0, "next_due_ms": START + 2000}
        assert self.clock.next_due() == START + 2000
        self.clock.advance(START + 2000)
        self.lt.turn()
        assert ran == [1]
        assert self.hooks.work == []
        assert self.clock.next_due() is None

    def test_wait_for_their_loop_when_it_is_not_running(self):
        stopped = asyncio.new_event_loop()
        try:
            self.clock.call_at(stopped, UP + 1.0, lambda: None, (), None, True)
            self.clock.advance(START + 5000)
            self.hooks.is_busy = True
            assert self.clock.next_due() == START + 1000
        finally:
            stopped.close()

    def test_cancelled_ones_do_not_pile_up(self):
        timers = [self.clock.call_at(self.lt.loop, UP + 10.0 + i, lambda: None, (), None, True) for i in range(1000)]
        for timer in timers:
            timer.cancel()
        assert len(self.clock._pending) + len(getattr(self.clock, "_library", [])) < 200


def test_the_machine_has_been_up_for_a_while():
    # Libraries take 0 for long ago, as psycopg's pool does.
    assert UP >= 600


class TestVirtualClock:
    def setup_method(self):
        self.hooks = Hooks()
        self.clock = VirtualClock(START, 7, self.hooks)
        self.lt = LoopThread()

    def teardown_method(self):
        self.lt.close()

    def at(self, ms, fn):
        """Sets a timer ``ms`` after the clock's start, on the loop."""
        return self.lt.call(lambda: self.clock.call_at(self.lt.loop, UP + ms / 1000.0, fn, (), contextvars.copy_context()))

    def test_due_later_waits_for_advance_which_runs_in_due_order(self):
        ran = []
        self.at(200, lambda: ran.append(("b", self.clock.now)))
        self.at(100, lambda: ran.append(("a", self.clock.now)))
        self.at(200, lambda: ran.append(("c", self.clock.now)))
        self.lt.turn()
        assert ran == []
        assert self.clock.next_due() == START + 100
        state = self.clock.advance(START + 250)
        assert ran == [("a", START + 100), ("b", START + 200), ("c", START + 200)]
        assert state == {"now_ms": START + 250, "fired": 3, "pending": 0, "next_due_ms": None}

    def test_due_now_runs_as_a_callback_and_is_work_until_it_has(self):
        ran = threading.Event()
        gate = threading.Event()

        def callback():
            gate.wait(5)
            ran.set()

        self.at(0, callback)
        assert self.hooks.work == ["call_at#0"], "work while it runs"
        gate.set()
        assert ran.wait(5)
        self.lt.turn()
        assert self.hooks.work == []
        assert self.clock.state()["pending"] == 0

    def test_a_cancelled_timer_neither_runs_nor_counts(self):
        ran = []
        t = self.at(100, lambda: ran.append(1))
        self.lt.call(t.cancel)
        assert self.clock.next_due() is None
        assert self.clock.advance(START + 200)["fired"] == 0
        assert ran == []
        # Set and cancelled before the loop turns, as a callback would.
        self.lt.call(
            lambda: self.clock.call_at(self.lt.loop, UP, lambda: ran.append(2), (), contextvars.copy_context()).cancel()
        )
        self.lt.turn()
        assert ran == []
        assert self.hooks.work == []

    def test_advance_before_the_clock_s_position_is_an_error(self):
        with pytest.raises(ValueError):
            self.clock.advance(START - 1)

    def test_asyncio_sleep_follows_the_clock(self):
        loop = self.lt.loop
        loop.time = self.clock.monotonic  # what install does for every loop

        async def nap():
            await asyncio.sleep(1)
            return self.clock.now

        # Through the clock's call_at, as install's loop patch makes it.
        loop.call_at = lambda when, cb, *args, context=None: self.clock.call_at(loop, when, cb, args, context)
        future = asyncio.run_coroutine_threadsafe(nap(), loop)
        self.lt.turn()
        assert self.clock.next_due() == START + 1000
        self.clock.advance(START + 1000)
        assert future.result(5) == START + 1000

    def test_what_waits_for_a_task_that_slept_runs_at_that_time_too(self):
        loop = self.lt.loop
        sleeps = threading.Event()
        ran = []

        async def later(tasks):
            if tasks:
                await asyncio.create_task(later(tasks - 1))
                # At work for longer than advance takes to go on.
                until = time.monotonic() + 0.02
                while time.monotonic() < until:
                    pass
            else:
                slept = loop.create_future()
                self.clock.call_at(loop, UP + 1, slept.set_result, (None,), contextvars.copy_context())
                sleeps.set()
                await slept

        async def work():
            await later(3)
            ran.append(self.clock.now)

        future = asyncio.run_coroutine_threadsafe(work(), loop)
        assert sleeps.wait(5)
        self.clock.advance(START + 2000)
        assert ran == [START + 1000]
        future.result(5)

    def test_a_loop_that_never_rests_does_not_hold_the_clock_up(self):
        loop = self.lt.loop
        ran = []

        def again():
            until = time.monotonic() + 0.01
            while time.monotonic() < until:
                pass
            loop.call_soon(again)

        for ms in range(1000, 1020):
            self.at(ms, lambda: ran.append(self.clock.now))
        self.lt.call(again)
        began = time.monotonic()
        self.clock.advance(START + 2000)
        assert ran == [START + ms for ms in range(1000, 1020)]
        # A second for each of them, were the loop not known by then. Windows,
        # whose clock ticks each 16 ms, takes about 6 in all.
        assert time.monotonic() - began < 15

    def test_released_the_clock_runs_on_and_waiting_timers_go_back_to_their_loop(self):
        self.lt.loop.time = self.clock.monotonic  # what install does for every loop
        ran = threading.Event()
        self.at(5, ran.set)
        self.clock.release()
        assert self.clock.released
        assert ran.wait(5)
        assert self.clock.now >= START
        with pytest.raises(ValueError):
            self.clock.advance(START + 10)


class TestSleep:
    """Threads that sleep on the clock, and ``threading.Timer``."""

    def setup_method(self):
        self.hooks = Hooks()
        self.clock = VirtualClock(START, 7, self.hooks)
        self.ran = []

    def thread(self, fn, count=1):
        """Starts a thread and waits until ``count`` timers are pending."""
        thread = threading.Thread(target=fn, daemon=True)
        thread.start()
        self.pending(count)
        return thread

    def pending(self, count):
        until = time.monotonic() + 5
        while self.clock.state()["pending"] != count:
            assert time.monotonic() < until, self.clock.state()
            time.sleep(0.001)

    def note(self, name):
        self.ran.append((name, self.clock.now - START))

    def test_a_sleep_waits_for_advance_in_due_order(self):
        def nap(name, seconds):
            self.clock.sleep(seconds)
            self.note(name)

        threads = [
            self.thread(lambda: nap("b", 2), 1),
            self.thread(lambda: nap("a", 1), 2),
            self.thread(lambda: nap("c", 2), 3),
            self.thread(lambda: nap("d", 9), 4),
        ]
        assert self.clock.next_due() == START + 1000
        state = self.clock.advance(START + 2500)
        assert self.ran == [("a", 1000), ("b", 2000), ("c", 2000)]
        assert state == {"now_ms": START + 2500, "fired": 3, "pending": 1, "next_due_ms": START + 9000}
        self.clock.advance(START + 9000)
        for thread in threads:
            thread.join(5)
            assert not thread.is_alive()

    def test_a_loop_of_sleeps_turns_once_for_each(self):
        def loop():
            for _ in range(100):
                self.clock.sleep(0.5)
                self.note("turn")

        self.thread(loop)
        assert self.clock.advance(START + 20_000)["fired"] == 40
        assert self.ran == [("turn", 500 * (i + 1)) for i in range(40)]

    def test_the_clock_goes_on_without_a_thread_that_waits_for_something_else(self):
        gate = threading.Event()

        def nap():
            self.clock.sleep(1)
            gate.wait(5)
            self.note("gate")

        thread = self.thread(nap)
        self.clock.advance(START + 3000)
        assert self.ran == []
        gate.set()
        thread.join(5)
        assert self.ran == [("gate", 3000)]

    @pytest.mark.skipif(sys.platform == "darwin", reason="macOS does not say how much a thread has run")
    def test_a_thread_that_is_still_running_holds_the_clock_up(self):
        def nap():
            self.clock.sleep(1)
            until = time.monotonic() + 0.1
            while time.monotonic() < until:
                sum(range(100))
            self.note("worked")

        self.thread(nap)
        self.clock.advance(START + 3000)
        assert self.ran == [("worked", 1000)]

    @pytest.mark.parametrize("to", ["thread", "loop"])
    def test_what_a_woken_thread_hands_on_is_done_before_the_clock_moves_on(self, to):
        items = queue.Queue()
        lt = LoopThread()

        def produce():
            for i in range(1, 31):
                self.clock.sleep(1)
                if to == "thread":
                    items.put(i)
                else:
                    lt.loop.call_soon_threadsafe(self.note, i)

        def consume():
            while True:
                self.note(items.get())

        try:
            threading.Thread(target=consume, daemon=True).start()
            self.thread(produce)
            self.clock.advance(START + 40_000)
            assert self.ran == [(i, i * 1000) for i in range(1, 31)]
        finally:
            lt.close()

    def test_a_loop_that_waits_for_a_sleeping_thread_does_not_hold_the_clock(self):
        lt = LoopThread()
        lock = threading.Lock()

        def hold():
            with lock:
                self.clock.sleep(5)

        def take():
            with lock:
                self.note("took")

        try:
            self.thread(hold)
            lt.call(lambda: self.clock.call_at(lt.loop, UP + 1, take, (), contextvars.copy_context()))
            self.clock.advance(START + 6000)
            assert self.ran == [("took", 5000)]
        finally:
            lt.close()

    def test_a_loop_s_timers_wait_while_its_thread_sleeps(self):
        lt = LoopThread()
        try:

            def at(ms, fn):
                self.clock.call_at(lt.loop, UP + ms / 1000.0, fn, (), contextvars.copy_context())

            def block():
                self.note("blocks")
                self.clock.sleep(3)
                self.note("woke")

            lt.call(lambda: (at(1000, block), at(2000, lambda: self.note("late")), at(5000, lambda: self.note("last"))))
            self.clock.advance(START + 1500)
            assert self.ran == [("blocks", 1000)]
            assert self.clock.next_due() == START + 2000
            self.clock.advance(START + 3500)
            assert self.clock.next_due() == START + 4000
            self.clock.advance(START + 6000)
            assert self.ran == [("blocks", 1000), ("woke", 4000), ("late", 4000), ("last", 5000)]
        finally:
            lt.close()

    def test_released_a_sleep_ends_in_real_time(self):
        thread = self.thread(lambda: (self.clock.sleep(0.05), self.note("woke")))
        self.clock.release()
        thread.join(5)
        assert not thread.is_alive()
        # The system's own timer, which on Windows can be some milliseconds early.
        assert self.ran[0][1] >= 30
        self.clock.sleep(0.001)
        assert self.clock.state()["pending"] == 0



def test_a_real_timer_that_is_cancelled_is_let_go():
    # A database driver sets one or more for each query, with a timeout of
    # minutes: kept until then, they would pile up.
    timers = _RealTimers()
    loop = asyncio.new_event_loop()
    try:
        kept = timers.call_later(loop, 60, lambda: None, (), None)
        for _ in range(5000):
            timers.call_later(loop, 60, lambda: None, (), None).cancel()
        assert len(timers._heap) < 200
        assert kept in [timer for _, _, timer in timers._heap]
        ran = []
        timers.call_later(loop, 0.01, lambda: (ran.append(True), loop.stop()), (), None)
        loop.run_forever()
        assert ran == [True]
    finally:
        loop.close()


@pytest.mark.skipif(sys.platform not in ("linux", "win32"), reason="this system does not say which threads can run")
def test_a_thread_that_gets_no_processor_does_not_count_as_waiting(monkeypatch):
    # Its time stands still, as on a busy machine, though it could run on.
    monkeypatch.setattr(_clock._system, "processor_time", lambda native_id: 1.0)
    over = []

    def run():
        while not over:
            pass

    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    watch = _clock._Watch(thread.ident, thread.native_id)
    until = time.monotonic() + 0.3
    while time.monotonic() < until:
        assert not watch.waits(sys._current_frames())
        time.sleep(0.001)
    over.append(True)
    thread.join()


def test_a_thread_that_moved_while_the_system_was_asked_does_not_count_as_waiting(monkeypatch):
    done = threading.Event()
    thread = threading.Thread(target=done.wait, daemon=True)
    thread.start()
    used = [1.0]
    asked = []

    def runnable(native_ids):
        asked.append(native_ids)
        used[0] += 0.00001
        return set()

    monkeypatch.setattr(_clock._system, "processor_time", lambda native_id: used[0])
    monkeypatch.setattr(_clock._system, "runnable", runnable)
    watch = _clock._Watch(thread.ident, thread.native_id)
    until = time.monotonic() + 0.1
    while time.monotonic() < until or not asked:
        assert not watch.waits(sys._current_frames())
        time.sleep(0.001)
    done.set()
    thread.join()


def test_a_thread_that_waits_counts_as_waiting():
    done = threading.Event()
    thread = threading.Thread(target=done.wait, daemon=True)
    thread.start()
    watch = _clock._Watch(thread.ident, thread.native_id)
    until = time.monotonic() + 5
    while not watch.waits(sys._current_frames()):
        assert time.monotonic() < until
        time.sleep(0.001)
    done.set()
    thread.join()
