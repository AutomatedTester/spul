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
  runs, and so is opening a connection. Each that mysqlclient, PyMySQL or aiomysql
  sends to MySQL or MariaDB is too (see below).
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
  and Procrastinate set for themselves (keep-alive,
  timeouts, the next periodic job) run on the virtual clock but are not work and
  not counted as pending, so the service is never waiting on them. What
  uvicorn, gunicorn and waitress time for themselves (whether a worker is
  alive, when to look for a signal to stop) keeps real time. So do
  asyncpg's and psycopg's waits for their server and their pools, a TLS
  handshake, and zuvloop, reported as `escaped`. A thread that sleeps (`time.sleep`) or waits to run a
  `threading.Timer` waits for the clock as well. The clock wakes them and the
  loops' timers one at a time, in due order, and lets each go as far as it
  can: a thread until it sleeps again, ends, or has waited 10 ms for
  something else, such as a query, and so for the threads it hands work to. An
  event loop whose thread sleeps runs its timers once it wakes. A service that
  sleeps while it starts, or at its exit joins a thread that sleeps, waits for
  the clock there too. The sleeps of the standard library, of the servers
  and of the libraries above keep real time, and so do those of a
  service patched by gevent or eventlet, which are theirs. The standard
  library's timed waits (`queue`, `threading.Event`, `subprocess`,
  `selectors`, `socketserver`, `concurrent.futures`) keep real time, so they still end;
  an application's own loop that waits for `time.monotonic()` to pass a
  deadline does not, as nothing moves the clock but the daemon. If the
  daemon goes away, the clock is handed to real time.
- **Other machines.** Where Spul's proxy answers for them (`HTTPS_PROXY`,
  without `SPUL_OUTSIDE=open`), it is asked by clients that do not follow the
  variables too: `http.client`, urllib3 and so requests, httpx, and aiohttp,
  also with proxy settings of their own (httpx from 0.24). A client that uses
  Python's `ssl` with certificates of its own, as Stripe's library does,
  trusts the proxy's as well. Any other TCP
  connection from Python code to another machine, such as mail by SMTP, fails
  as one that nobody answers (`ConnectionRefusedError`), and is sent as
  `blocked`, also on gevent and eventlet. So is looking up a name with a port
  to connect to, before a name server is asked. A name looked up by itself is
  asked for, and reported as `escaped`. This machine is left alone: loopback, its own addresses, and the
  names its hosts file gives those. A connection that a C library makes
  itself is not seen, as gRPC's, pycurl's, and libpq's to an address or from
  psycopg 2, and nor is a UDP message.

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

A job for later, such as one tried again in ten minutes, is
`queued(due)`, with when it falls due in milliseconds since 1970. Call
`cancelled()` for one taken off its queue before it ran, or Spul waits for it
to start.

Without Spul, `job` only runs the job. A job can be queued in one process of
the service and run in another, such as one of its `workers`: give both the
same queue, kind and id. It then runs in the worker's own trace, since nothing
carries the first one's to it.

Tasks of Django's own (`django.tasks`), kept in the database by
django-tasks-db, are reported without a call: queued once the transaction
that enqueues them commits, and run by `manage.py db_worker` in the trace
they were queued in, which the probe keeps in the task's row beside its
arguments. A task with a `run_after` is recorded with when it falls due, and
is not work until then. The worker's own queries are not recorded.

Jobs of Procrastinate's are reported without a call too: queued once the
transaction that defers them commits, also on the application's own psycopg
connection or Django's, and run by `procrastinate worker` in the trace they
were queued in, which the probe keeps in the job's row beside its arguments. One
that `cancel_job_by_id` takes off its queue is recorded as `cancelled`.
Procrastinate asks the database which jobs are due, and a database keeps real
time. Under the virtual clock each of the worker's connections therefore asks
with a temporary copy of Procrastinate's function that reads the probe's
clock, so a job tried again in ten minutes runs once the clock has moved ten
minutes. That needs `PsycopgConnector` and a role that may make temporary
functions; otherwise the database's clock decides, which is reported as
`escaped`, as is a Procrastinate before 3.2. The worker's own queries, and
its look for new jobs every few seconds, are neither work nor recorded. A job
deferred in a savepoint that is rolled back, in a transaction that commits,
is recorded as queued though it never runs, and one cancelled so as cancelled
though it does. A worker that runs without the
probe hands the trace to the job as one more argument, `spul_traceparent`,
which it does not know: give the probe to both sides.

Celery's tasks are reported without a call as well, from Celery 5.4 on: queued
once the broker has the message, and run by `celery worker` in the trace they
were queued in, which the probe keeps among the message's headers and takes out
before the task sees them. The worker holds a task with an `eta` or a `countdown`,
or one that is tried again, until the clock gets there. One that is revoked,
expires or is not known to the worker is recorded as `cancelled` when the
worker drops it, which for a task that is not due yet is once it is. A task
that ends with its process, as that crashed, ran too long or was revoked with
`terminate`, has `failed`. What the worker does by
itself (its look for messages, its heartbeats, time and rate limits, and Redis's own
visibility timeout and expiry of results) keeps real time and is neither work nor
recorded.

`celery beat`, which is a worker of its own in `spul.toml`, sleeps until the clock gets to
the next task of its schedule, and is work from then until it has sent what is due. A
schedule is no reason to move the clock. After a move past several times of a task, beat sends it
once, as it does after a computer has slept. It keeps its schedule in memory in place of its
file, which would hold the times of an earlier run. A scheduler that keeps it in the
application's database, as django-celery-beat's does (2.9 was tried, by hand), starts from what is
there. It hears of changes at a move of the clock by 5 seconds or more.

- Tested with Redis as the broker and the store of results, and the `prefork`, `solo` and
  `threads` pools. Celery does not support Windows, so none of it is tested there.
- `celery beat` counts from when it first looks, so Spul waits for it to start. It knows it by that
  command. Started another way, such as by `celery worker --beat` or a script, beat misses
  what falls due in a move of the clock before it is ready.
- With RabbitMQ's quorum queues the broker itself holds a task for later, in real time.
- Under the `gevent` and `eventlet` pools, sleeps keep real time, as elsewhere.
- Spul waits for tasks that `control.purge()` deletes, as Celery does not say which they were.
- A chord whose results are kept elsewhere than in Redis can have to look again each
  second whether its parts are done, which takes a move of the clock each time.
- Messages of Celery's first protocol (`task_protocol = 1`) are reported as `escaped`.

A quick worker in another process can start one of these jobs before the call
that queued it is back. So that the job is never recorded as started before it is
recorded as queued, Spul is told that it waits before the message goes out or the
transaction commits, and that it does not if that fails. Outside a transaction,
Procrastinate's connector for Django queues jobs in one for this, so Django logs a
`BEGIN` and a `COMMIT` around the insert. Not covered yet:

- Jobs you report with `job(...).queued()`.
- Connections and pools for Procrastinate that you open with `autocommit`, a
  transaction you commit with a `COMMIT` statement of your own, and manual commits
  in Django.
- A job of Procrastinate's that is tried again by its id, from Django or in the
  process that queued it first.
- A message of Celery's that a task puts back with `reject(requeue=True)`.

The statements a service runs on MySQL or MariaDB with
[mysqlclient](https://github.com/PyMySQL/mysqlclient) (which Django uses, tested
with 2.2 and 2.3), [PyMySQL](https://github.com/PyMySQL/PyMySQL) (1.1 and 1.2) or
[aiomysql](https://github.com/aio-libs/aiomysql) (0.2 and 0.3), through
SQLAlchemy too, are recorded as the service wrote them, with their placeholders
and without the values given for them.

- SQL reads the session's clock: `NOW()`, a column's `DEFAULT CURRENT_TIMESTAMP`
  and the like. The probe tells a connection the time, with `SET timestamp`,
  before its next statement once the clock has moved. MySQL and MariaDB have no
  time before 1970 or after 19 January 2038, so there it is the nearest that
  they have, and the run says so.
- `executemany` is one statement, and so is `callproc`: `CALL restock(%s)`.
- `commit()`, `rollback()` and `begin()` are work, and not recorded. Nor is a
  statement that fails, or what the driver or Django asks to set up its
  connection.
- A cursor that reads its rows one by one (`SSCursor`) is recorded with no rows,
  as nobody knows yet how many there are.
- What SQLAlchemy asks a server when it first connects (`SELECT VERSION()` and
  the like) is recorded with the request that needed the connection.
- Not seen: MySQL's own driver (`mysql-connector-python`), asyncmy, and the
  `_mysql` module of mysqlclient used alone.

What a service asks SQLite through Python's own `sqlite3` is recorded too, also by
Django, SQLAlchemy (2.1 is tested) and aiosqlite (0.22):

- A statement that answers rows is recorded once it has given the last, once its
  cursor is closed or dropped, or once the service asks something else after it
  took single rows. `executescript` is one record, and a `PRAGMA` is none.
- Only what aiosqlite asks is work, as it asks on a thread of its own.
- Under the virtual clock, `CURRENT_TIMESTAMP`, `datetime('now')`, `unixepoch()` and
  SQLite's other functions for the time give the session's time, in a column's default, a
  trigger and a view too. The probe keeps `PRAGMA trusted_schema` on for this.
  SQLite refuses `date('now')` in an index, but not under this clock.
- `sqlite3.Connection` and `sqlite3.Cursor` are subclasses of Python's own.
- Not recorded: the `BEGIN` and `COMMIT` that `sqlite3` sends by itself, or for `commit()`.
- Not followed: a second copy of SQLite, such as `pysqlite3` or `sqlcipher3`.

Not yet: other ASGI and WSGI servers (hypercorn, daphne, uWSGI), asyncpg's
`executemany`, cursors and `copy_*`, psycopg's server-side cursors,
pipelines the application opens, `stream` and `copy`, and psycopg 2.

It is a standard Python package (`pyproject.toml`), built and tested the
way a Python project is. The probe itself needs only the standard
library; the `test` extra adds pytest and the libraries it instruments
(aiohttp, aiosqlite, asyncpg, celery, django-tasks-db, httpx, procrastinate, psycopg, requests, SQLAlchemy, stripe, gevent, eventlet, and the web servers),
which its tests use (those of `test_postgres.py` also need a Postgres server's programs,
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
