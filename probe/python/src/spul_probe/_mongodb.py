"""The commands a service sends to MongoDB through PyMongo, by its async
client too: each one that MongoDB answers is recorded, with the collection
and the fields that its filter names but never a value, and how many
documents it was about.

PyMongo tells of its commands itself (``pymongo.monitoring``), in the thread
or the task of whoever asked for them. Each is work until it is answered, and
so is all that an operation does around it: choosing a server, waiting for a
connection, and waiting before it tries again. A read that waits for
something new to come is not.

What it does on its own account, such as watching its server, keeps real time
(``_clock.SERVERS``). See spec/probe.md, "MongoDB".
"""

import asyncio
import contextlib
import contextvars
import datetime
import functools
import inspect
import multiprocessing
import os
import random
import threading
import types
import uuid
from collections.abc import Mapping

from . import _clock, _http
from ._imports import after_import

#: What the driver asks for itself, and what shows a server is there.
_HOUSEKEEPING = frozenset("hello ismaster saslstart saslcontinue authenticate getnonce logout ping endsessions killcursors".split())

#: The commands whose own value is the collection they are on. Another's may
#: be anything, such as a user's name.
_ON_A_COLLECTION = frozenset(
    "aggregate collMod collStats compact convertToCapped count create createIndexes createSearchIndexes delete distinct "
    "drop dropIndexes dropSearchIndex find findAndModify findandmodify insert listIndexes mapReduce planCacheClear "
    "reIndex update updateSearchIndex validate".split()
)

_WRITTEN = ("nInserted", "nMatched", "nDeleted", "nUpserted")

#: The commands that the operation under way has sent and that are not over.
_under = contextvars.ContextVar("spul_mongodb_operation", default=None)

#: Whether the operation under way waits for something new, and so is no work.
_waiting = contextvars.ContextVar("spul_mongodb_waiting", default=False)


def _list(it):
    return it if isinstance(it, (list, tuple)) else ()


def _fields(filter, path=""):
    """The fields that a filter names, in its order. One that it looks into
    with ``$elemMatch`` goes by what it looks at there."""
    if not isinstance(filter, Mapping):
        return
    for key, value in filter.items():
        if key in ("$and", "$or", "$nor"):
            for one in _list(value):
                yield from _fields(one, path)
        if key.startswith("$"):
            continue
        field = path + key
        inside = list(_inside(value, field + "."))
        yield from inside or [field]


def _inside(condition, path):
    """The fields that the ``$elemMatch``es of a field's condition name."""
    if not isinstance(condition, Mapping):
        return
    for key, value in condition.items():
        if key == "$elemMatch":
            yield from _fields(value, path)
        elif key == "$not":
            yield from _inside(value, path)
        elif key == "$all":
            for one in _list(value):
                yield from _inside(one, path)


def _braces(filters):
    fields = dict.fromkeys(field for filter in filters for field in _fields(filter))
    return " {%s}" % ", ".join(fields) if fields else ""


def _stage(stage):
    name, value = next(iter(stage.items()), ("", None)) if isinstance(stage, Mapping) else ("", None)
    return name + _braces([value]) if name == "$match" else name


def statement_of(name, command):
    """How a command goes, with no value in it."""
    if name == "bulkWrite":
        names = dict.fromkeys(str(it["ns"]).partition(".")[2] for it in _list(command.get("nsInfo")))
        return "%s %s" % (name, ", ".join(names)) if names else name
    collection = command.get("collection") if name == "getMore" else command.get(name) if name in _ON_A_COLLECTION else None
    words = "%s %s" % (name, collection) if isinstance(collection, str) else name
    if name == "aggregate":
        return "%s [%s]" % (words, ", ".join(_stage(it) for it in _list(command.get("pipeline"))))
    several = [it.get("q") for key in ("updates", "deletes") for it in _list(command.get(key)) if isinstance(it, Mapping)]
    return words + _braces([command.get("filter"), command.get("query"), *several])


def _count(it):
    return max(0, int(it)) if isinstance(it, (int, float)) else 0


def _documents(it):
    """How many documents an item of a batch is: a raw batch has all of them
    in one, each after its own length."""
    if not isinstance(it, bytes):
        return 1
    n = at = 0
    while at + 4 < len(it):
        at += max(5, int.from_bytes(it[at : at + 4], "little"))
        n += 1
    return n


def rows_of(name, reply):
    """How many documents, or values, an answer is about."""
    if name == "count":
        return 1
    if name == "distinct":
        return len(_list(reply.get("values")))
    if name.lower() == "findandmodify":
        n = (reply.get("lastErrorObject") or {}).get("n")
        return min(1, _count(n) if n is not None else int(bool(reply.get("value"))))
    if name == "bulkWrite":  # Its cursor holds what went wrong.
        return sum(_count(reply.get(key)) for key in _WRITTEN)
    cursor = reply.get("cursor")
    if isinstance(cursor, Mapping):
        batch = cursor.get("firstBatch")
        return sum(_documents(it) for it in _list(cursor.get("nextBatch") if batch is None else batch))
    return _count(reply.get("n"))


def _failed(reply):
    return bool(_list(reply.get("writeErrors"))) or _count(reply.get("nErrors")) > 0


def _waits(command):
    """Whether a command opens a cursor whose later batches wait for
    something new."""
    pipeline = _list(command.get("pipeline"))
    return command.get("tailable") is True or bool(pipeline and isinstance(pipeline[0], Mapping) and "$changeStream" in pipeline[0])


def _busy(probe, what):
    """Work until the function this returns is called; in a task, until the
    task has gone on, so that there is work from one command to the next."""
    if _waiting.get():
        return lambda: None
    item = {"kind": "message", "id": "MongoDB: %s" % what}
    trace = _http.trace.get()
    if trace is not None:
        item["trace_id"] = trace.trace_id
    end = probe.work.add(item)

    def over():
        try:
            asyncio.get_running_loop().call_soon(end)
        except RuntimeError:  # A thread has no loop, and one may be closed.
            end()

    return over


class _Commands:
    """Follows the commands of every client."""

    def __init__(self, probe):
        self._probe = probe
        self._forked()
        if hasattr(os, "register_at_fork"):
            os.register_at_fork(after_in_child=self._forked)

    def _forked(self):
        # Another thread can have held the lock as the process forked.
        self._lock = threading.Lock()
        self._sent = {}
        #: The cursors, by server, whose next batch waits for something new.
        self._tails = set()

    def waits(self, server, cursor):
        """Whether the cursor's next batch waits for something new."""
        with self._lock:
            return (server, cursor) in self._tails

    @staticmethod
    def _key(event):
        return event.connection_id, getattr(event, "server_connection_id", None), event.request_id

    def started(self, event):
        name, command = event.command_name, event.command
        if name.lower() in _HOUSEKEEPING:
            if name == "killCursors":
                with self._lock:
                    self._tails.difference_update((event.connection_id, id) for id in _list(command.get("cursors")))
            return
        probe = self._probe
        statement = statement_of(name, command)
        tail = name == "getMore" and self.waits(event.connection_id, command.get("getMore"))
        key = self._key(event)
        end = (lambda: None) if tail else _busy(probe, statement)
        its = (end, statement, tail, _waits(command), command.get("getMore"), _http.trace.get(), probe.now())
        with self._lock:
            self._sent[key] = its
        under = _under.get()
        if under is not None:
            under.append(key)

    def succeeded(self, event):
        its = self._over(event)
        if its is None:
            return
        _, statement, tail, waits, cursor, trace, started = its
        reply, server = event.reply, event.connection_id
        id = (reply.get("cursor") or {}).get("id") or 0
        with self._lock:
            if waits and id:
                self._tails.add((server, id))
            if tail and not id:
                self._tails.discard((server, cursor))
        rows = rows_of(event.command_name, reply)
        if rows == 0 and (tail or _failed(reply)):
            return
        now = self._probe.now()
        body = {"kind": "query", "database": "%s:%s" % server, "statement": statement, "rows": rows, "duration_ms": max(0.0, now - started)}
        self._probe.record(body, trace)

    def failed(self, event):
        self._over(event)

    def _over(self, event):
        return self.forget(self._key(event))

    def forget(self, key):
        with self._lock:
            its = self._sent.pop(key, None)
        if its is not None:
            its[0]()
        return its


def _listen(probe, commands, monitoring):
    def quiet(hear):
        @functools.wraps(hear)
        def heard(_, event):
            try:
                hear(event)
            except Exception:  # noqa: BLE001 - recording never breaks the service
                pass

        return heard

    names = ("started", "succeeded", "failed")
    Listener = type("SpulListener", (monitoring.CommandListener,), {name: quiet(getattr(commands, name)) for name in names})
    # Each client takes those that are there when it is made.
    monitoring.register(Listener())


class _Operation:
    """What goes on until it is over, with the commands that it sends."""

    def __init__(self, commands, end):
        self._commands = commands
        self._end = end

    def __enter__(self):
        self._keys = []
        self._token = _under.set(self._keys)

    def __exit__(self, *_):
        try:
            # Some versions say nothing of a command whose task is cancelled.
            for key in self._keys:
                self._commands.forget(key)
        finally:
            self._end()
        try:
            _under.reset(self._token)
        except ValueError:  # A task that its loop left behind ends elsewhere.
            pass


class _Waiting:
    """A wait for something new, if it is one."""

    def __init__(self, it):
        self._it = it

    def __enter__(self):
        self._token = _waiting.set(self._it)

    def __exit__(self, *_):
        try:
            _waiting.reset(self._token)
        except ValueError:
            pass


def _wrap(owner, name, around):
    """Has all calls of a method, a coroutine's too, run in the context that
    ``around`` gives for its arguments by name."""
    method = getattr(owner, name, None)
    if method is None:
        return
    signature = inspect.signature(method)

    def context(args, kwargs):
        try:
            return around(signature.bind(*args, **kwargs).arguments)
        except TypeError:  # The call is wrong, and the method says so itself.
            return contextlib.nullcontext()

    if asyncio.iscoroutinefunction(method):

        @functools.wraps(method)
        async def wrapped(*args, **kwargs):
            with context(args, kwargs):
                return await method(*args, **kwargs)

    else:

        @functools.wraps(method)
        def wrapped(*args, **kwargs):
            with context(args, kwargs):
                return method(*args, **kwargs)

    setattr(owner, name, wrapped)


def _instrument_client(probe, commands, Client):
    def operation(call):
        what = call.get("operation", "operation")
        return _Operation(commands, _busy(probe, str(getattr(what, "value", what))))

    def run(call):
        cursor = getattr(call.get("operation"), "cursor_id", None)
        return _Waiting(bool(cursor) and commands.waits(call.get("address"), cursor))

    _wrap(Client, "_run_operation", run)
    _wrap(Client, "_retry_internal", operation)
    # Before 4.20 some commands, such as createIndexes, are not tried again.
    _wrap(Client, "_select_server", operation)


def _instrument_pool(probe, commands, module, prefix):
    def connection(call):
        pool = call["self"]
        # One for watching the server; before 4.10 it makes no handshake.
        watches = getattr(pool, "is_sdam", not getattr(pool, "handshake", True))
        return contextlib.nullcontext() if watches else _Operation(commands, _busy(probe, "a connection"))

    _wrap(module.Pool, "_get_conn", connection)
    _wrap(getattr(module, prefix + "Connection", None), "command", lambda call: _Operation(commands, lambda: None))


def _copy(module, **changes):
    own = types.ModuleType(module.__name__, module.__doc__)
    own.__dict__.update(vars(module))
    own.__dict__.update(changes)
    return own


def _instrument_session(probe, session):
    """A transaction that failed is tried again a little later, which is work
    as what it tries is."""

    def sleep(seconds):
        end = _busy(probe, "trying again")
        try:
            return _clock._real_module.sleep(seconds)
        finally:
            end()

    async def sleep_async(seconds, *args):
        end = _busy(probe, "trying again")
        try:
            return await asyncio.sleep(seconds, *args)
        finally:
            end()

    if getattr(session, "asyncio", None) is asyncio:
        session.asyncio = _copy(asyncio, sleep=sleep_async)
    if isinstance(getattr(session, "time", None), types.ModuleType):
        session.time = _copy(session.time, sleep=sleep)


#: The modules that draw random numbers: for how long to wait, which server to
#: ask, and the number of each message, those that watch the server included.
#: How many they draw depends on real time, so they take none of the service's.
_RANDOM = (
    "pymongo.message",
    "pymongo.helpers_shared",
    "pymongo.topology",
    "pymongo.client_session",
    "pymongo.synchronous.topology",
    "pymongo.synchronous.client_session",
    "pymongo.asynchronous.topology",
    "pymongo.asynchronous.client_session",
)

#: The modules that make the ids of the driver's sessions. MongoDB refuses a
#: write from a session that seems to go back, as one of another process or
#: run with the same seed does, so these ids are not seeded.
_SESSION_IDS = ("pymongo.client_session_shared", "pymongo.client_session", "pymongo.synchronous.client_session", "pymongo.asynchronous.client_session")


def _own_random(module):
    if getattr(module, "random", None) is random:
        module.random = random.Random(os.urandom(16))


def _own_uuid(module):
    if getattr(module, "uuid", None) is uuid:
        module.uuid = _copy(uuid, uuid4=_clock._real_uuid4)


class _RealDatetime(datetime.datetime):
    @classmethod
    def now(cls, tz=None):
        return datetime.datetime.fromtimestamp(_clock._real_time(), tz)


def _real_dates(module):
    """Whether a certificate's answer is of today is for the real clock."""
    if getattr(module, "_datetime", None) is datetime.datetime:
        module._datetime = _RealDatetime


def _seed_ids(probe, objectid):
    """An ``ObjectId`` has the clock's time, a number of this process's and a
    count, which bson draws from the system. A process that multiprocessing
    starts has the seed of the one that started it, and a name of its own: two
    with the same ids could not both write."""
    ObjectId = objectid.ObjectId

    def _random_bytes():
        # A forked process draws its own, from a clock seeded anew.
        drawn = probe.clock.random.getrandbits(40)
        name = multiprocessing.current_process().name
        return random.Random("%d %s" % (drawn, name)).randbytes(5)

    objectid._random_bytes = _random_bytes
    ObjectId._inc = probe.clock.random.getrandbits(24)
    ObjectId._ObjectId__random = _random_bytes()


def instrument(probe, virtual):
    """Instruments PyMongo once the service imports it. ``virtual`` says
    whether the service's clock is."""
    commands = _Commands(probe)
    after_import("pymongo.monitoring", functools.partial(_listen, probe, commands))
    if virtual:
        after_import("bson.objectid", functools.partial(_seed_ids, probe))
        for name in _RANDOM:
            after_import(name, _own_random)
        for name in _SESSION_IDS:
            after_import(name, _own_uuid)
        for name in ("pymongo.ocsp_cache", "pymongo.ocsp_support"):
            after_import(name, _real_dates)
    for half in ("synchronous", "asynchronous"):
        prefix = "" if half == "synchronous" else "Async"
        after_import("pymongo.%s.mongo_client" % half, lambda module, p=prefix: _instrument_client(probe, commands, getattr(module, p + "MongoClient")))
        after_import("pymongo.%s.pool" % half, lambda module, p=prefix: _instrument_pool(probe, commands, module, p))
        after_import("pymongo.%s.client_session" % half, functools.partial(_instrument_session, probe))
