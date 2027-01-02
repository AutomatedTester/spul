# The Node.js service probe

Spul loads this probe into each Node.js service it starts with a probe
(`runtime = "node"` in `[services]`, see `spec/services.md`), by adding
`--import=<dist/probe.js>` to the service's `NODE_OPTIONS`. It needs no
change to the application and runs on Node.js 20.6 or later. What it does
is fixed by `spec/probe.md`, "Service probes"; `probe/conformance` checks it.

- **Connecting.** With `SPUL_PROBE_URL`, `SPUL_PROBE_TOKEN` and
  `SPUL_SERVICE` set, it opens a WebSocket to the daemon, says `hello` and
  holds the application back (a top-level `await`) until the daemon answers
  `welcome`. Without them, or if the daemon cannot be reached or refuses it,
  the service runs unchanged.
- **Work.** Each request an `http` or `https` server is handling, each call
  the service has made with `http`, `https` or `fetch` and not had answered,
  each timer due now and each piece of declared work, sent as `work`
  whenever it changes.
- **Records.** Each request, when received and when answered, and each
  query run through `pg` (`Client` and `Pool`), once answered, with its
  statement, database, rows and duration. A query is work while it runs, and
  so is opening a connection.
  `pg` is patched when the service loads it, by `require` or by `import`
  (an `import` only from Node.js 22.15, which has `module.registerHooks`).
- **The trace.** A request's `traceparent` is kept in an
  `AsyncLocalStorage` while it is served and added to every call made
  meanwhile that has none of its own.
- **Other machines.** Where Spul's proxy answers for them (`HTTPS_PROXY`,
  without `SPUL_OUTSIDE=open`), it is asked by clients that do not heed the
  variables too: one with an agent, a dispatcher or a list of trusted
  certificates of its own, and any on a Node.js before 22.21. A TCP connection
  that is neither TLS nor made by an `http` agent is refused with
  `ECONNREFUSED` and sent as `blocked`, and so is TLS to the ports of mail and
  FTP. The name of another machine has an address of its own that is nobody's
  (`dns.lookup`, `resolve4`), so a client that looks it up first is refused by
  name, whatever the machine can look up. Connections to this machine are left
  alone, but for one that asks a proxy other than Spul's for another machine, as
  the `global-agent` package can: that is refused too, by what its HTTP request
  says. One through a SOCKS proxy on this machine is not seen. Worker threads do the
  same, but for one made from text (`eval: true`) before Node.js 22.12. A UDP
  message is not seen.
- **The clock.** Under a virtual clock: `Date`, `performance.now`,
  `process.hrtime`, `process.uptime`, `setTimeout`, `setInterval`,
  `setImmediate` (also in `node:timers` and `timers/promises`), and
  `Math.random`, `crypto.getRandomValues` and `crypto.randomUUID`, seeded
  with the page's generator. `randomBytes`, `randomFill`, `randomFillSync`
  and `randomInt` of `node:crypto` are seeded too, from a generator of
  their own. Timers that Node.js's bundled libraries set
  for themselves, such as fetch's, stay on real time, as do those of `pg`. A worker thread's
  clock, `AbortSignal.timeout` and `timers/promises`' `setInterval` are
  reported as `escaped`. If the daemon goes away, the clock is handed to
  real time: it runs on from where it was, and waiting timers run after
  what is left of their delay.

An application declares work the probe cannot see, such as a message it
waits on, with `declare`:

```js
import { declare } from "@spul/probe-node";
const done = declare("order-email-retry");
// ...
done();
```

or, without the package, through `globalThis.__spulService?.declare(id)`.

It reports the jobs it queues and runs with `job(queue, kind, id)`: a job
is work from when it is queued until it starts, and while it runs, and is
recorded queued, started, and finished or failed, in the trace it was
queued in, which it also runs in:

```js
import { job } from "@spul/probe-node";
// After the transaction that queued it commits:
job("jobs", "order-email", String(id)).queued();
// In the worker:
await job("jobs", "order-email", String(id)).run(() => sendEmail(payload));
```

A job queued to run later, such as a retry in ten minutes, is
`queued({ due })`, with a `Date` or a `Date.now()` value: it is work only once
the session's clock is there, and `clock.advance` stops at that time. A job
taken off its queue before it ran is `cancelled()`.

`run` gives back what its function does, and throws on what it throws
(recorded as failed, with the error's message). Without the package it is
`globalThis.__spulService?.job`. All of these do nothing, or only run
the job, when the service runs without Spul. A job can be queued in one
process of the service and run in another, such as one of its `workers`: give
both the same queue, kind and id. It then runs in the worker's own trace, since
nothing carries the first one's to it.

Jobs that go through [pg-boss](https://github.com/timgit/pg-boss) (12.43 and
12.44 are what it is tested with) need none of this. The probe reports each
job sent with `send` and its kin, `insert`, `update` or `upsert`, and
cancelled, deleted, resumed or retried:

- A job is queued once it can be seen: when the transaction it was sent in
  (`{ db }`) commits, or not at all. One that `send` answers `null` for was
  never sent.
- One with a `startAfter`, or tried again after a `retryDelay`, waits for the
  session's clock, which `clock.advance` stops at that time. With the
  database on that clock too, it then runs. (`retryBackoff` draws its delay in
  the database, so it differs between runs.)
- A worker's handler runs in the trace of the request that sent the job, and
  jobs it handles together in one only if they share it. A job that has failed
  for good is followed to its dead letter queue.
- Workers look for jobs every 50 ms of real time, whatever `pollingInterval`
  says. pg-boss's maintenance and heartbeats run as the clock passes them, but
  no session waits for them, and a move of hours runs each at the first and
  the last of its times only. With a database of the application's own (`db`),
  12.44 may skip one of them, and with it a schedule's jobs. What it asks of
  the database for itself is not recorded, through a pool of its own or the
  application's.
- Job ids are seeded, except those `upsert`, `flow` and schedules make.

pg-boss bundled into the application's own files, as a build of Next.js or
Nuxt has it, is followed too. Not yet followed: `schedule` (cron), and the
jobs of a `flow` until they start. A dead letter's job that another
process works may be recorded started before it is recorded queued.

Jobs that go through [BullMQ](https://bullmq.io) (tested with 5.81 and 6.9,
on `ioredis`) need none of it either:

- A job is queued as `add`, `addBulk`, a `FlowProducer` or a job scheduler
  adds it, and by a retry; one that was there already is not queued again.
  Removed, drained, cleaned or replaced, it is cancelled. A job that others
  have to be done before is queued once the last of them is.
- BullMQ asks the application's clock for the time, so a delayed job, a
  retry's backoff and a schedule wait for the session's clock. A worker that
  knows of one looks every 50 ms of real time whether it is due.
- A worker's handler runs in the trace of the request that added the job. The
  trace is in the job's options, where BullMQ keeps OpenTelemetry's context.
- A worker keeps its hold on a job that takes long, though the clock it asks
  may stand still.

Not yet followed: a queue that is paused (its jobs stay work), a processor in
a worker thread (`useWorkerThreads`), and flows over a client other than
`ioredis`.

The commands a service sends to Redis with
[ioredis](https://github.com/redis/ioredis) (tested with 5.11 and 6.2) or
[node-redis](https://github.com/redis/node-redis) (`redis`, with 5.12 and 6.4)
are recorded as queries: `HSET cart:1`, with the keys and never a value.

- Each command of a pipeline is one, and of a transaction once it has happened.
  A script made with `defineCommand`, or given as one of `scripts`, goes by its
  name: `EVALSHA admit visits:ada`. What Redis answers with an error is not
  recorded.
- A read that waits (`BLPOP`, `XREAD` with `BLOCK` and the like) is not work,
  and its timeout is on the session's clock, as are those that `ioredis` itself
  puts on such a read (`commandTimeout`, `blockingTimeout`). So nothing tells
  Spul that another process is about to take what was pushed to a list or
  published: if those are your jobs, report them with `job`.
- To end a read, the probe opens a connection for a moment, with the client's
  own options, and asks `CLIENT LIST` or `ID`, and `CLIENT UNBLOCK`: a user of
  Redis that may not ask that waits on, with a warning.
- What BullMQ asks, also on a connection that it shares with the service, is
  left out, as is what the client asks to set up its connection.
- A command given to node-redis's `sendCommand` as it is has its keys recorded
  if it is a common one, or a script. node-redis's subscriptions are not
  recorded.

The commands a service sends to MongoDB with its
[driver](https://github.com/mongodb/node-mongodb-native) (`mongodb`, tested
with 4.17, 5.9, 6.22, 7.10 and 8.0), or through
[Mongoose](https://mongoosejs.com) (6 to 9), are recorded as queries:
`find orders {customer}`, with the fields of the filter and never a value.

- A command is work until it is answered, and so are waiting for a connection
  and the driver's wait before it tries again.
  A read that waits for something new, as a change stream does, is not.
- The driver's own timers keep to real time, so a day goes by at once. An
  `ObjectId` comes from the session's clock and seed.
- The ids by which MongoDB knows the driver's sessions are not seeded: it
  refuses a write from a session it has seen before.
- Mongoose from version 8 on calls itself disconnected once it has not heard
  from MongoDB for a while. It goes by the driver alone here, as the session's
  clock can go on by a day at once.

The statements a service runs on MySQL or MariaDB with
[mysql2](https://github.com/sidorares/node-mysql2) (tested with 3.9 and 3.27) or
[MariaDB's own driver](https://github.com/mariadb-corporation/mariadb-connector-nodejs)
(`mariadb`, with 3.4 and 3.5) are recorded as the service wrote them, with
their placeholders and without the values given for them.

- SQL reads the session's clock: `NOW()`, a column's `DEFAULT CURRENT_TIMESTAMP`
  and the like. The probe tells a connection the time, with `SET timestamp`,
  before its next statement once the clock has moved. MySQL and MariaDB have no
  time before 1970 or after 19 January 2038, so there it is the nearest that
  they have, and the run says so.
- A batch is one statement where the driver sends it as one, and one for each
  row where it does not.
- A statement that fails is not recorded, nor is what the driver asks to set up
  its connection.
- Either driver may be bundled into the service's own files.

What a service asks SQLite is recorded too, through
[better-sqlite3](https://github.com/WiseLibs/better-sqlite3) (tested with 13.2),
Node.js's own `node:sqlite`, [`@libsql/client`](https://github.com/tursodatabase/libsql-client-ts)
on a file (with 0.18) and [sqlite3](https://github.com/TryGhost/node-sqlite3)
(with 6.0):

- A statement is recorded once it has run, or, with `iterate`, once its rows
  are taken or no more of them are. A script given to `exec` is one record. A
  `PRAGMA` is not recorded.
- Only `sqlite3` answers later, so only its statements are work.
- Under a virtual clock, `CURRENT_TIMESTAMP`, `datetime('now')`, `unixepoch()`
  and SQLite's other functions for the time give the session's time, in a
  column's default, a trigger and a view too. `sqlite3` and libSQL take no
  functions, so theirs give the real time, which is reported as `escaped` once
  a statement, or the schema it writes to, reads it.
  So does the time of a `better-sqlite3` that is opened with `nativeBinding`
  and has no addon where it looks for its own.
- The probe keeps `PRAGMA trusted_schema` on, which its functions need. That
  statement shows in better-sqlite3's `verbose` and to an authorizer.
- Under a virtual clock a function for a date or time takes about 2 µs a call,
  where SQLite's own takes a tenth of that. It counts in a query that calls it
  for each of many rows.

Not yet: `node:sqlite`'s tagged statements (`createTagStore`), an iterator that
is dropped before its end, Prisma's own
engine, `pg` cursors and streams, older clients for Redis (`redis` before 5),
either client for Redis, or the one for MongoDB, bundled into the application's
own files, and `http2` servers.

```sh
npm run build -w probe/node     # dist/probe.js, what Spul loads
npm test -w probe/node          # unit tests
npm test -w probe/conformance   # the shared contract suite
```
