# The Python service probe

Spul loads this probe into each Python service it starts with a probe
(`runtime = "python"` in `[services]`, see `spec/services.md`) by putting
`src/` first on the service's `PYTHONPATH`. Its `sitecustomize.py` starts
the probe and then imports the `sitecustomize` the interpreter would
otherwise have found. It needs no change to the application and only the
standard library. What it does is fixed by `spec/probe.md`, "Service
probes"; `probe/conformance` checks it.

- **Connecting.** With `SPUL_PROBE_URL`, `SPUL_PROBE_TOKEN` and
  `SPUL_SERVICE` set, it opens a WebSocket to the daemon, says `hello` and
  waits for `welcome` before the application runs. Without them, or if the
  daemon cannot be reached or refuses it, the service runs unchanged. A
  process forked after it connected (gunicorn's workers, say) connects on
  its own (`os.register_at_fork`).
- **Work.** Each request an `http.server` handler (and so `wsgiref` and
  Django's development server), an aiohttp server, or an application behind
  uvicorn, gunicorn or waitress is serving, with the background tasks that
  run after its response, each `http.client` call (`urllib.request`,
  `urllib3`, `requests`), httpx or aiohttp `ClientSession` call not yet
  answered, each asyncio timer due now and each piece
  of declared work, sent as `work` whenever it changes.
- **Records.** Each request, when received and when answered. An aiohttp
  response the handler sends itself (a WebSocket, a stream) is answered,
  and no longer work, once its headers have gone; so are a stream of
  server-sent events over ASGI or WSGI, and a WebSocket over ASGI. (One that an
  application takes over from a WSGI server is work until it closes.) Each query
  asyncpg runs (`fetch`, `fetchrow`, `fetchval`, `execute`, also through a
  pool or a prepared statement, as SQLAlchemy does) or psycopg 3 runs
  (`execute`, `executemany`, sync and async, so Django's too), once answered,
  with its statement, database, rows and duration; a query is work while it
  runs.
- **The trace.** A request's `traceparent` is kept in a `ContextVar` while
  it is served and added to every `http.client`, httpx or aiohttp call made
  meanwhile that has none of its own. aiohttp is instrumented when it is
  imported, before or after the probe starts.
- **The clock.** Under a virtual clock: `time.time`, `time.monotonic`,
  `time.perf_counter` and their `_ns` forms, `datetime.datetime.now`,
  `utcnow` and `today`, `datetime.date.today`, the asyncio loop's clock and
  timers (`asyncio.sleep`, `call_later`, `call_at`, timeouts), uvloop's too, and the
  `random` module and `uuid.uuid4`, seeded (a forked worker reseeds from
  the seed and which fork it is). `time.localtime`, `gmtime`, `ctime` and
  `strftime` read it when given no time. Timers aiohttp, httpx
  and asyncpg set for themselves (keep-alive, timeouts) run on the virtual clock but are not work and
  not counted as pending, so the service is never waiting on them. What
  uvicorn, gunicorn and waitress time for themselves (whether a worker is
  alive, when to look for a signal to stop) keeps real time, and so do psycopg's
  waits for its server and its pools. `time.sleep`,
  `threading.Timer` and zuvloop keep real time and are reported as `escaped`. The standard
  library's timed waits (`queue`, `subprocess`, `selectors`,
  `socketserver`, `concurrent.futures`) keep real time, so they still end;
  an application's own loop that waits for `time.monotonic()` to pass a
  deadline does not, as nothing moves the clock but the daemon. If the
  daemon goes away, the clock is handed to real time.

An application declares work the probe cannot see with `declare`:

```python
try:
    from spul_probe import declare
except ImportError:  # running without Spul
    def declare(id, detail=None):
        return lambda: None

done = declare("order-email-retry")
...
done()
```

It reports the jobs it queues and runs with `job(queue, kind, id)`: a job
is work from when it is queued until it starts, and while it runs, and is
recorded queued, started, and finished or failed (with the exception's
message), in the trace it was queued in, which it also runs in:

```python
from spul_probe import job

job("jobs", "order-email", str(id)).queued()   # once it is committed
async with job("jobs", "order-email", str(id)).run():   # or with
    await send_email(payload)
```

Without Spul, `job` only runs the job. A job can be queued in one process of
the service and run in another, such as one of its `workers`: give both the
same queue, kind and id. It then runs in the worker's own trace, since nothing
carries the first one's to it.

Not yet: other ASGI and WSGI servers (hypercorn, daphne, uWSGI), asyncpg's
`executemany`, cursors and `copy_*`, psycopg's server-side cursors,
pipelines the application opens, `stream` and `copy`, and psycopg 2.

It is a standard Python package (`pyproject.toml`), built and tested the
way a Python project is. The probe itself needs only the standard
library; the `test` extra adds pytest and the libraries it instruments
(aiohttp, asyncpg, httpx, psycopg, and the web servers), which its
tests use (those of `test_postgres.py` also need a Postgres server's programs,
and a user other than root):

```sh
python3 -m venv .venv
.venv/bin/python -m pip install -e '.[test]'
.venv/bin/python -m pytest
```

`spul ci` builds and tests it the same way, as the Python project
`py:spul-probe`. The conformance suite, which checks this probe and the
Node.js one against the same fake daemon (and serves its aiohttp,
FastAPI and Django services from `.venv`), is TypeScript:

```sh
npm test -w probe/conformance
```
