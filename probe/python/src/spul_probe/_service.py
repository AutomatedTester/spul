"""The service probe for Python: connects to the daemon, says hello, and
once welcomed reports the service's work and records, carries the trace
and, under a virtual clock, runs the service's clock. See spec/probe.md,
"Service probes". ``sitecustomize`` calls ``start`` before the application
runs.
"""

import json
import math
import os
import platform
import random
import threading
import time
import warnings

from . import _celery, _celery_beat, _clock, _db, _django_tasks, _http, _jobs, _mongodb, _outside, _procrastinate, _servers, _ws

PROBE_NAME = "spul-probe-python"
PROBE_VERSION = "0.1.0"
#: How long the probe waits for the daemon before letting the service run without it.
CONNECT_TIMEOUT_S = 10.0


class Work:
    """The service's pending work (``ServiceWork``), safe from any thread."""

    def __init__(self, periodic, changed):
        self._items = {}
        self._next = 0
        self._periodic = frozenset(periodic)
        self._changed = changed
        self._lock = threading.Lock()

    def add(self, item):
        """Adds an item; the function it returns ends it, once."""
        with self._lock:
            key = self._next
            self._next += 1
            self._items[key] = dict(item)
        self._changed()

        def end():
            with self._lock:
                gone = self._items.pop(key, None) is not None
            if gone:
                self._changed()

        return end

    def declare(self, id, detail=None):
        """Work the application declares. Declared with the name of the
        service's periodic work, it is periodic."""
        name = str(id)
        if not name:
            raise ValueError("declare needs a non-empty id")
        item = {"kind": "other", "id": name}
        if detail is not None:
            item["detail"] = str(detail)
        if name in self._periodic:
            item["periodic"] = True
        return self.add(item)

    def waiting_on_calls(self):
        """Whether a call the service made is still out: what a library's
        own timer (a client's timeout) may be what ends."""
        with self._lock:
            return any(item["kind"] == "message" for item in self._items.values())

    def items(self):
        with self._lock:
            return [dict(i) for i in self._items.values()]


class Probe:
    """The connected probe."""

    def __init__(self, socket, welcome, service):
        self.socket = socket
        self.welcome = welcome
        self.service = service
        self.clock = None
        self._last = None
        self._send_lock = threading.Lock()
        self._escaped = set()
        self.work = Work([p["name"] for p in welcome["periodic"]], self.flush)

    @property
    def connected(self):
        return not self.socket.closed

    def send(self, message):
        if not self.socket.closed:
            self.socket.send(json.dumps(message, separators=(",", ":")))

    def flush(self):
        """Sends the work when it has changed since it was last sent."""
        with self._send_lock:
            message = {
                "type": "work",
                "items": self.work.items(),
                "next_due_ms": self.clock.next_due() if self.clock else None,
            }
            text = json.dumps(message, sort_keys=True)
            if text == self._last:
                return
            self._last = text
            self.send(message)

    def escaped(self, api, detail=None):
        with self._send_lock:
            if api in self._escaped:
                return
            self._escaped.add(api)
        message = {"type": "escaped", "api": api}
        if detail is not None:
            message["detail"] = detail
        self.send(message)

    def blocked(self, host, port):
        """A connection to another machine that was refused."""
        self.send({"type": "blocked", "host": host, "port": port})

    def record(self, body, t):
        origin = {"process": "service:%s" % self.service}
        if t is not None:
            origin["trace_id"] = t.trace_id
            origin["span_id"] = t.span_id
        self.send({"type": "record", "origin": origin, "body": body})

    def now(self):
        return self.clock.now if self.clock else time.perf_counter() * 1000.0

    # -- commands -------------------------------------------------------------

    def serve(self):
        """Answers the daemon's commands, one at a time, until it goes away.
        Runs on the probe's reader thread."""
        while True:
            try:
                text = self.socket.recv()
            except (_ws.Closed, OSError):
                break
            try:
                command = json.loads(text)
            except ValueError:
                continue
            id = command.get("id") if isinstance(command, dict) else None
            if not isinstance(id, int) or isinstance(id, bool):
                continue
            try:
                result = self.run(command)
            except Exception as e:  # noqa: BLE001 - every failure is a tool error
                self.send({"type": "reply", "id": id, "error": str(e) or type(e).__name__})
                continue
            # Let the work the clock's move changed reach the daemon first.
            self.flush()
            self.send({"type": "reply", "id": id, "result": result})
        # Without the daemon nothing would move the clock: the service runs
        # on in real time.
        if self.clock:
            self.clock.release()

    def run(self, command):
        kind = command.get("type")
        if kind == "clock.advance":
            if not self.clock:
                raise ValueError("the clock is real: there is nothing to advance")
            return self.clock.advance(command.get("to_ms"))
        if kind == "clock.now":
            if self.clock:
                return self.clock.state()
            return {"now_ms": time.time() * 1000.0, "fired": 0, "pending": 0, "next_due_ms": None}
        raise ValueError("the Python probe has no command %s" % kind)


def _check_welcome(m):
    if not isinstance(m, dict) or m.get("type") != "welcome":
        raise ValueError("expected welcome")
    if m.get("clock") not in ("virtual", "real"):
        raise ValueError("welcome has no clock mode")
    now = m.get("now_ms")
    if isinstance(now, bool) or not isinstance(now, (int, float)) or not math.isfinite(now):
        raise ValueError("welcome's now_ms is not a number")
    seed = m.get("seed")
    if isinstance(seed, bool) or not isinstance(seed, int) or not 0 <= seed <= 0xFFFFFFFF:
        raise ValueError("welcome's seed is not a u32")
    periodic = m.get("periodic")
    if not isinstance(periodic, list) or any(not isinstance(p, dict) or not isinstance(p.get("name"), str) for p in periodic):
        raise ValueError("welcome's periodic is not a list of named work")


class _Reader(threading.Thread):
    """The probe's reader thread. It starts before the service's own code, and
    so before gevent or eventlet puts its threads in place of the runtime's.
    From then on a thread has another id, and ``Thread`` would look for this
    one under that as it ends, and print the ``KeyError``."""

    def _delete(self):
        with threading._active_limbo_lock:
            threading._active.pop(self.ident, None)


#: The probe in this process, once connected.
current = None
_installed = False


def start(env=None):
    """Connects and installs the probe. Returns ``None``, leaving the service
    unchanged, when the variables are missing or the daemon does not welcome
    the probe."""
    global current, _installed
    env = os.environ if env is None else env
    url = env.get("SPUL_PROBE_URL")
    token = env.get("SPUL_PROBE_TOKEN")
    service = env.get("SPUL_SERVICE")
    if not (url and token and service):
        return None
    try:
        socket = _ws.connect(url, CONNECT_TIMEOUT_S)
        socket.settimeout(CONNECT_TIMEOUT_S)
        socket.send(
            json.dumps(
                {
                    "type": "hello",
                    "protocol": 1,
                    "service": service,
                    "runtime_version": "python %s" % platform.python_version(),
                    "pid": os.getpid(),
                    "token": token,
                    "probe": "%s %s" % (PROBE_NAME, PROBE_VERSION),
                }
            )
        )
        welcome = json.loads(socket.recv())
        _check_welcome(welcome)
        socket.settimeout(None)
    except Exception:  # noqa: BLE001 - any failure leaves the service unchanged
        try:
            socket.close()
        except Exception:  # noqa: BLE001
            pass
        return None
    probe = Probe(socket, welcome, service)
    try:
        if not _installed:
            _install(probe)
            _installed = True
            _celery_beat.starting(probe)
        else:
            _reconnect(probe)
    except Exception as e:  # noqa: BLE001 - the service runs on without the probe
        socket.close()
        warnings.warn("the Spul service probe could not install: %s" % e)
        return None
    current = probe
    probe.flush()
    _Reader(target=probe.serve, name="spul-probe", daemon=True).start()
    return probe


class _Delegate:
    """What the instrumentation holds: whichever probe is current, so a
    forked child's new connection takes over without instrumenting twice."""

    @property
    def work(self):
        return current.work

    def record(self, body, t):
        if current is not None:
            current.record(body, t)

    def blocked(self, host, port):
        if current is not None:
            current.blocked(host, port)

    def escaped(self, api, detail=None):
        if current is not None:
            current.escaped(api, detail)

    def files(self):
        """What a process that closes its files has to leave open."""
        return [current.socket] if current is not None else []

    @property
    def clock(self):
        return current.clock if current is not None else None

    def now(self):
        return current.now() if current is not None else time.perf_counter() * 1000.0


def _install(probe):
    if probe.welcome["clock"] == "virtual":
        probe.clock = _clock.VirtualClock(probe.welcome["now_ms"], probe.welcome["seed"], _ClockHooks())
        _clock.install(probe.clock, lambda api, detail=None: current and current.escaped(api, detail))
    delegate = _Delegate()
    # First, so that what it wraps is what the rest sees.
    _outside.instrument(delegate, os.environ)
    _http.instrument_server(delegate)
    _http.instrument_client(delegate)
    _http.instrument_aiohttp(delegate)
    _http.instrument_httpx(delegate)
    _servers.instrument(delegate)
    _db.instrument_asyncpg(delegate)
    _db.instrument_psycopg(delegate)
    _db.instrument_django(delegate)
    _mongodb.instrument(delegate, probe.clock is not None)
    _django_tasks.instrument(delegate)
    _procrastinate.instrument(delegate)
    _celery.instrument(delegate)
    _celery_beat.instrument(delegate)
    if hasattr(os, "register_at_fork"):
        os.register_at_fork(before=_count_fork, after_in_child=_after_fork)


def _reconnect(probe):
    """A forked child's probe keeps the clock the parent installed."""
    if current is not None:
        probe.clock = current.clock
        probe._escaped = set(current._escaped)


class _ClockHooks:
    def due(self, id):
        return current.work.add({"kind": "timer", "id": id}) if current else (lambda: None)

    def busy(self):
        return current is not None and current.work.waiting_on_calls()

    def changed(self):
        if current is not None:
            current.flush()


_forks = 0


def _count_fork():
    """Counts forks in the parent, so each child knows which it is."""
    global _forks
    _forks += 1


def _reseed_child():
    """A forked child draws its own random numbers: seeded from the world's
    seed and which fork it is, so they repeat from run to run and differ
    between workers."""
    clock = current.clock if current is not None else None
    if clock is None:
        return
    seed = "%d:%d" % (clock.seed, _forks)
    random.seed(seed)
    clock.random = random.Random(seed + ":uuid")


def _after_fork():
    """A process forked after its parent connected connects on its own."""
    parent = current
    if parent is not None and parent.clock is not None:
        parent.clock.after_fork()
    _reseed_child()
    _jobs.reset()
    if parent is not None:
        parent.socket.drop()
    if start() is None and parent is not None and parent.clock is not None:
        parent.clock.release()
