// The service probe contract (spec/probe.md, "Service probes"), checked
// the same way for every probe: a fake daemon welcomes the probe in a
// fixture service, the test drives the service over HTTP, and every
// message the probe sends must match spec/protocol.schema.json.

import { after, before, test as nodeTest, describe, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders } from "node:http";
import { Connection, FakeDaemon, type Message, type RecordMessage, type Welcome, type WorkMessage } from "../src/daemon.ts";
import { findPostgres, startPostgres, type Postgres } from "../src/postgres.ts";
import { probes, type ProbeUnderTest } from "../src/probes.ts";
import { Service, unlessFailed } from "../src/service.ts";

/** Each check fails on its own when it hangs, rather than holding up the rest. */
const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000 }, fn);

const START = 946684800000;
// The trace of cause a1 with seed 0 (spec/services.md).
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const SPAN_ID = "fa0a615d3301a694";
const TRACEPARENT = `00-${TRACE_ID}-${SPAN_ID}-01`;

// One Postgres server for the query checks, when there is one to start.
// Without it they are skipped, unless SPUL_REQUIRE_POSTGRES=1.
const found = probes.some((p) => p.queries) ? findPostgres() : { missing: "no probe records queries" };
const noPostgres = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;
let postgres: Postgres | undefined;

before(async () => {
  if (noPostgres || !probes.some((p) => p.queries)) return;
  if ("missing" in found) throw new Error(found.missing);
  postgres = await startPostgres(found.bin);
  postgres.createDatabase(
    "shop",
    "CREATE TABLE items (id integer PRIMARY KEY, name text NOT NULL); INSERT INTO items VALUES (1, 'pen'), (2, 'ink'), (3, 'nib');",
  );
});
after(() => postgres?.stop());

interface Launched {
  daemon: FakeDaemon;
  conn: Connection;
  hello: Message;
  service: Service;
}

/** Starts the fixture with its probe, welcomes the probe and waits for the service to listen. */
async function launch(t: TestContext, probe: ProbeUnderTest, welcome: Welcome = {}, env: Record<string, string> = {}): Promise<Launched> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const starting = Service.start(t, probe, {
    ...env,
    SPUL_PROBE_URL: daemon.url,
    SPUL_PROBE_TOKEN: "token-1",
    SPUL_SERVICE: "cart",
  });
  const conn = await unlessFailed(starting, daemon.connection());
  const hello = await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome(welcome);
  const service = await starting;
  t.after(() => assert.deepEqual(conn.invalid, [], "every message matches the schema"));
  return { daemon, conn, hello, service };
}

interface Echo {
  url: string;
  seen: IncomingHttpHeaders[];
  /** Answers the requests held so far. */
  release(): void;
}

/**
 * An HTTP server that answers `echo` and keeps each request's headers.
 * With `hold`, it answers only once `release` is called.
 */
async function echoServer(t: TestContext, hold = false): Promise<Echo> {
  const seen: IncomingHttpHeaders[] = [];
  let held: Array<() => void> = [];
  let released = !hold;
  const server = createServer((req, res) => {
    seen.push(req.headers);
    if (released) res.end("echo");
    else held.push(() => res.end("echo"));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise<void>((resolve) => server.close(() => resolve())));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("no address");
  return {
    url: `http://127.0.0.1:${address.port}/echo`,
    seen,
    release() {
      released = true;
      for (const answer of held) answer();
      held = [];
    },
  };
}

for (const probe of probes) {
  describe(`the ${probe.name} service probe`, { skip: probe.missing ?? false }, () => {
    describe("connecting", () => {
      test("says hello first, with protocol 1, the token, the service and its process", async (t) => {
        const { conn, hello, service } = await launch(t, probe);
        assert.equal(conn.messages[0], hello, "hello is the first message");
        assert.equal(hello.protocol, 1);
        assert.equal(hello.token, "token-1");
        assert.equal(hello.service, "cart");
        // Not always the process that was started: on Windows a Python
        // environment's python.exe runs the interpreter as its child.
        assert.equal(String(hello.pid), (await service.get("/pid")).body);
        assert.match(String(hello.runtime_version), new RegExp(`^${probe.runtime} \\d`));
        assert.ok(String(hello.probe).length > 0);
      });

      test("reports its work at once after welcome", async (t) => {
        const { conn } = await launch(t, probe);
        const work = await conn.waitForWork(() => true, "the first work", 1);
        assert.equal(conn.messages.indexOf(work), 1, "work is the first message after hello");
        assert.deepEqual(
          work.items.filter((i) => !i.periodic),
          [],
          "a service that has started and is serving nothing is idle",
        );
      });

      test("answers a command the daemon sends right after welcome", async (t) => {
        const daemon = await FakeDaemon.start();
        t.after(() => daemon.stop());
        const starting = Service.start(t, probe, { SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "t", SPUL_SERVICE: "cart" });
        const conn = await unlessFailed(starting, daemon.connection());
        await conn.waitFor((m) => m.type === "hello", "hello");
        conn.welcome({ now_ms: START });
        const reply = await conn.command({ type: "clock.now" });
        assert.deepEqual(reply.result, { now_ms: START, fired: 0, pending: 0, next_due_ms: null });
        const service = await starting;
        await service.get("/hello");
        await conn.waitFor((m) => m.type === "record", "a record: the connection still works");
        assert.deepEqual(conn.invalid, []);
      });

      test("leaves the service running unchanged without its variables", async (t) => {
        const service = await Service.start(t, probe, {});
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
      });

      test("leaves the service running unchanged when the daemon cannot be reached", async (t) => {
        const daemon = await FakeDaemon.start();
        const url = daemon.url;
        await daemon.stop();
        const service = await Service.start(t, probe, { SPUL_PROBE_URL: url, SPUL_PROBE_TOKEN: "t", SPUL_SERVICE: "cart" });
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
      });

      test("leaves the service running unchanged when the daemon refuses it", async (t) => {
        const daemon = await FakeDaemon.start();
        t.after(() => daemon.stop());
        const starting = Service.start(t, probe, { SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "wrong", SPUL_SERVICE: "cart" });
        const conn = await unlessFailed(starting, daemon.connection());
        await conn.waitFor((m) => m.type === "hello", "hello");
        conn.close("the token is wrong");
        const service = await starting;
        assert.deepEqual(await service.get("/hello"), { status: 200, body: "hello" });
        assert.equal(conn.messages.length, 1, "nothing after hello");
      });
    });

    describe("requests", () => {
      test("records each request received and answered, in its trace", async (t) => {
        const { conn, service } = await launch(t, probe);
        const res = await service.get("/status?code=201", { traceparent: TRACEPARENT });
        assert.equal(res.status, 201);
        const answered = await conn.waitFor<RecordMessage>(
          (m) => m.type === "record" && (m as RecordMessage).body.phase === "answered",
          "the answered record",
        );
        const records = conn.records();
        assert.equal(records.length, 2);
        const origin = { process: "service:cart", trace_id: TRACE_ID, span_id: SPAN_ID };
        assert.deepEqual(records[0], {
          type: "record",
          origin,
          body: { kind: "request", phase: "received", method: "GET", path: "/status?code=201" },
        });
        assert.deepEqual(answered.origin, origin);
        assert.equal(answered.body.status, 201);
        assert.equal(answered.body.path, "/status?code=201");
        assert.equal(typeof answered.body.duration_ms, "number");
      });

      test("records a request with no traceparent with no trace", async (t) => {
        const { conn, service } = await launch(t, probe);
        await service.get("/hello");
        await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === "answered", "answered");
        for (const r of conn.records()) assert.deepEqual(r.origin, { process: "service:cart" });
      });

      test("a request is work, in its trace, until it is answered", async (t) => {
        const { conn, service } = await launch(t, probe);
        const answer = service.get("/later?ms=1000", { traceparent: TRACEPARENT });
        // Waits for the handler's timer too: the request is work as soon as
        // it arrives, before the handler has set the timer it waits on.
        const busy = await conn.waitForWork(
          (w) => w.items.some((i) => i.kind === "request") && w.next_due_ms === START + 1000,
          "the request as work, waiting on its timer",
        );
        const item = busy.items.find((i) => i.kind === "request")!;
        assert.equal(item.trace_id, TRACE_ID);
        assert.match(item.id, /^GET \/later/);
        const reply = await conn.command({ type: "clock.advance", to_ms: START + 1000 });
        assert.ok(reply.result, `advance: ${JSON.stringify(reply)}`);
        assert.equal((await answer).body, "later 1000");
        await conn.waitForWork((w) => w.items.filter((i) => !i.periodic).length === 0, "idle again");
      });
    });

    describe("jobs", () => {
      for (const fail of [false, true]) {
        test(`a job is work while queued and running, and recorded queued, started and ${fail ? "failed" : "finished"} in the trace it was queued in`, async (t) => {
          const { conn, service } = await launch(t, probe, { now_ms: START });
          const res = await service.get(`/job?id=7&ms=100${fail ? "&fail=1" : ""}`, { traceparent: TRACEPARENT });
          assert.deepEqual(res, { status: 202, body: "queued" });
          const queued = await conn.waitForWork(
            (w) => w.items.some((i) => i.kind === "job") && !w.items.some((i) => i.kind === "request") && w.next_due_ms === START + 100,
            "the job queued, waiting on its timer",
          );
          assert.deepEqual(
            queued.items.filter((i) => i.kind === "job"),
            [{ kind: "job", id: "jobs 7", detail: "send-receipt", queued: true, trace_id: TRACE_ID }],
          );
          const reply = await conn.command({ type: "clock.advance", to_ms: START + 100 });
          assert.ok(reply.result, `advance: ${JSON.stringify(reply)}`);
          const last = fail ? "failed" : "finished";
          await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === last, `the ${last} record`);
          const ended = conn.messages.findIndex((m) => m.type === "record" && (m as RecordMessage).body.phase === last);
          await conn.waitForWork((w) => w.items.filter((i) => !i.periodic).length === 0, "idle again", ended);
          // Said to run before its start is recorded: from then on the daemon
          // stops counting the one that waits, wherever that was queued.
          const started = conn.messages.findIndex((m) => m.type === "record" && (m as RecordMessage).body.phase === "started");
          const before = conn.messages.slice(0, started).filter((m) => m.type === "work").at(-1) as WorkMessage;
          assert.ok(before.items.some((i) => i.kind === "job" && !i.queued), `before the start: ${JSON.stringify(before)}`);
          const origin = { process: "service:cart", trace_id: TRACE_ID, span_id: SPAN_ID };
          const records = conn.records();
          assert.deepEqual(
            records.map((r) => (r.body.kind === "job" ? `job ${String(r.body.phase)}` : r.body.phase)),
            ["received", "job queued", "answered", "job started", `job ${last}`],
          );
          const job = { kind: "job", queue: "jobs", job: "send-receipt", id: "7" };
          assert.deepEqual(
            records.filter((r) => r.body.kind === "job"),
            [
              { type: "record", origin, body: { ...job, phase: "queued" } },
              { type: "record", origin, body: { ...job, phase: "started" } },
              { type: "record", origin, body: fail ? { ...job, phase: "failed", error: "boom" } : { ...job, phase: "finished" } },
            ],
          );
        });
      }

      test("a job taken off its queue is work until then, and recorded cancelled in the trace it was queued in", async (t) => {
        const { conn, service } = await launch(t, probe, { now_ms: START });
        await service.get("/job?id=7&ms=100&cancel=1", { traceparent: TRACEPARENT });
        await conn.waitForWork((w) => w.items.some((i) => i.kind === "job" && i.queued) && w.next_due_ms === START + 100, "the job queued");
        const reply = await conn.command({ type: "clock.advance", to_ms: START + 100 });
        assert.ok(reply.result, `advance: ${JSON.stringify(reply)}`);
        await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === "cancelled", "the cancelled record");
        const cancelled = conn.messages.findIndex((m) => m.type === "record" && (m as RecordMessage).body.phase === "cancelled");
        await conn.waitForWork((w) => w.items.filter((i) => !i.periodic).length === 0, "idle again", cancelled);
        const origin = { process: "service:cart", trace_id: TRACE_ID, span_id: SPAN_ID };
        const job = { kind: "job", queue: "jobs", job: "send-receipt", id: "7" };
        assert.deepEqual(
          conn.records().filter((r) => r.body.kind === "job"),
          [
            { type: "record", origin, body: { ...job, phase: "queued" } },
            { type: "record", origin, body: { ...job, phase: "cancelled" } },
          ],
        );
      });
    });

    describe("database queries", { skip: !probe.queries ? `the ${probe.name} fixture has no Postgres driver` : noPostgres }, () => {
      test("records each query a request makes, in its trace, before the answer", async (t) => {
        const { conn, service } = await launch(t, probe, {}, { DATABASE_URL: postgres!.url("shop") });
        const res = await service.get("/query", { traceparent: TRACEPARENT });
        assert.deepEqual([res.status, JSON.parse(res.body)], [200, { selected: 2, updated: 2 }], res.body);
        await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === "answered", "the answered record");
        // A library may ask the database about itself as the service starts.
        const records = conn.records();
        records.splice(0, records.findIndex((r) => r.body.phase === "received"));
        assert.deepEqual(
          records.map((r) => r.body.kind === "query" ? "query" : r.body.phase),
          ["received", "query", "query", "answered"],
          JSON.stringify(records),
        );
        const origin = { process: "service:cart", trace_id: TRACE_ID, span_id: SPAN_ID };
        const queries = records.filter((r) => r.body.kind === "query");
        for (const q of queries) {
          assert.deepEqual(q.origin, origin);
          assert.equal(typeof q.body.duration_ms, "number");
        }
        assert.deepEqual(
          queries.map(({ body: { duration_ms, ...rest } }) => rest),
          [
            { kind: "query", database: "shop", statement: "SELECT id, name FROM items WHERE id > $1", rows: 2 },
            { kind: "query", database: "shop", statement: "UPDATE items SET name = name WHERE id <= $1", rows: 2 },
          ],
        );
      });

      test("a query is work, in its trace, until it is answered", async (t) => {
        const { conn, service } = await launch(t, probe, {}, { DATABASE_URL: postgres!.url("shop") });
        const answer = service.get("/sleep?s=1", { traceparent: TRACEPARENT });
        // Opening the connection for it can be work first, and a library can
        // ask for the server's version then, in no request's trace.
        const query = (i: { kind: string; id: string; trace_id?: string }) =>
          i.kind === "message" && i.id.startsWith("query ") && i.trace_id === TRACE_ID;
        const busy = await conn.waitForWork((w) => w.items.some(query), "the query as work");
        assert.deepEqual(
          busy.items.filter(query),
          [{ kind: "message", id: "query shop: SELECT pg_sleep($1)", trace_id: TRACE_ID }],
        );
        assert.deepEqual(await answer, { status: 200, body: "slept" });
        await conn.waitForWork((w) => w.items.filter((i) => !i.periodic).length === 0, "idle again");
      });
    });

    describe("calls the service makes", () => {
      for (const via of ["", "&via=http"]) {
        const client = via ? "the lower-level client" : "the usual client";
        test(`are message work, in their trace, until answered (${client})`, async (t) => {
          const { conn, service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t, true);
          const answer = service.get(`/call?url=${encodeURIComponent(echo.url)}${via}`, { traceparent: TRACEPARENT });
          const busy = await conn.waitForWork((w) => w.items.some((i) => i.kind === "message"), "the call as work");
          const item = busy.items.find((i) => i.kind === "message")!;
          assert.equal(item.trace_id, TRACE_ID);
          assert.match(item.id, /^GET .*127\.0\.0\.1:\d+\/echo/);
          echo.release();
          assert.equal((await answer).body, "echo");
          await conn.waitForWork((w) => w.items.length === 0, "idle again");
        });
      }

      test("leave no timers of the runtime's own on the virtual clock", async (t) => {
        const { conn, service } = await launch(t, probe);
        const echo = await echoServer(t);
        assert.equal((await service.get(`/call?url=${encodeURIComponent(echo.url)}`)).body, "echo");
        const reply = await conn.command({ type: "clock.now" });
        assert.deepEqual(reply.result, { now_ms: START, fired: 0, pending: 0, next_due_ms: null });
        assert.equal(conn.lastWork()?.next_due_ms, null);
      });
    });

    describe("the trace", () => {
      for (const via of ["", "&via=http"]) {
        const client = via ? "the lower-level client" : "the usual client";
        test(`is kept while the service reads the request's body (${client})`, async (t) => {
          const { service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t);
          const res = await service.post(`/call?x=1${via}`, echo.url, { traceparent: TRACEPARENT });
          assert.deepEqual(res, { status: 200, body: "echo" });
          assert.equal(echo.seen[0]?.traceparent, TRACEPARENT);
        });
      }

      for (const via of ["", "&via=http"]) {
        const client = via ? "the lower-level client" : "the usual client";
        test(`is added to calls the service makes while serving a request (${client})`, async (t) => {
          const { service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t);
          const res = await service.get(`/call?url=${encodeURIComponent(echo.url)}${via}`, { traceparent: TRACEPARENT });
          assert.deepEqual(res, { status: 200, body: "echo" });
          assert.equal(echo.seen[0]?.traceparent, TRACEPARENT);
        });

        test(`is not invented for a request that has none (${client})`, async (t) => {
          const { service } = await launch(t, probe, { clock: "real" });
          const echo = await echoServer(t);
          await service.get(`/call?url=${encodeURIComponent(echo.url)}${via}`);
          assert.equal(echo.seen[0]?.traceparent, undefined);
        });
      }
    });

    describe("the virtual clock", () => {
      test("starts at welcome's now_ms", async (t) => {
        const { conn, service } = await launch(t, probe, { now_ms: START });
        const { now, monotonic } = JSON.parse((await service.get("/now")).body) as { now: number; monotonic: number };
        assert.equal(now, START);
        assert.equal(typeof monotonic, "number");
        const reply = await conn.command({ type: "clock.now" });
        assert.deepEqual(reply.result, { now_ms: START, fired: 0, pending: 0, next_due_ms: null });
      });

      test("a timer due later waits for clock.advance, which runs what fell due in order", async (t) => {
        const { conn, service } = await launch(t, probe);
        // The later timer is set first and seen set before the earlier one is
        // asked for, so both are on the clock before it moves: a request is
        // work before its handler has set the timer it waits on.
        const second = service.get("/later?ms=1500");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "request").length === 1 && w.next_due_ms === START + 1500,
          "one request waiting, due at +1500",
        );
        const first = service.get("/later?ms=500");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "request").length === 2 && w.next_due_ms === START + 500,
          "two requests waiting, the first due at +500",
        );
        const done: string[] = [];
        void first.then((r) => done.push(r.body));
        void second.then((r) => done.push(r.body));

        const a = await conn.command({ type: "clock.advance", to_ms: START + 1000 });
        assert.deepEqual(a.result, { now_ms: START + 1000, fired: 1, pending: 1, next_due_ms: START + 1500 });
        assert.equal((await first).body, "later 500");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "request").length === 1 && w.next_due_ms === START + 1500,
          "one request left, due at +1500",
        );
        const now = JSON.parse((await service.get("/now")).body) as { now: number };
        assert.equal(now.now, START + 1000, "the clock stays where clock.advance left it");

        const b = await conn.command({ type: "clock.advance", to_ms: START + 2000 });
        assert.deepEqual(b.result, { now_ms: START + 2000, fired: 1, pending: 0, next_due_ms: null });
        assert.equal((await second).body, "later 1500");
        assert.deepEqual(done, ["later 500", "later 1500"]);
      });

      test("a timer due now runs without the clock moving", async (t) => {
        const { conn, service } = await launch(t, probe);
        assert.equal((await service.get("/later?ms=0")).body, "later 0");
        const reply = await conn.command({ type: "clock.now" });
        assert.deepEqual(reply.result, { now_ms: START, fired: 0, pending: 0, next_due_ms: null });
      });

      test("hands its timers to real time when the daemon goes away", async (t) => {
        const { conn, service } = await launch(t, probe);
        const answer = service.get("/later?ms=20");
        await conn.waitForWork((w) => w.next_due_ms === START + 20, "the timer waiting");
        conn.close("the daemon stopped");
        assert.equal((await answer).body, "later 20");
        assert.equal((await service.get("/later?ms=10")).body, "later 10", "new timers run on real time too");
      });

      test("clock.advance to before the clock's position is an error", async (t) => {
        const { conn } = await launch(t, probe);
        const reply = await conn.command({ type: "clock.advance", to_ms: START - 1 });
        assert.equal(typeof reply.error, "string");
        assert.equal("result" in reply, false);
      });

      test("random numbers follow the seed", async (t) => {
        const draw = async (seed: number) => {
          const { service } = await launch(t, probe, { seed });
          return JSON.parse((await service.get("/random")).body) as Record<string, unknown>;
        };
        const a = await draw(7);
        assert.deepEqual(await draw(7), a);
        // Each way the runtime has to draw one, where the fixture has several.
        const other = await draw(8);
        for (const [how, value] of Object.entries(a)) assert.notEqual(other[how], value, how);
      });
    });

    describe("a real clock", () => {
      test("cannot be advanced", async (t) => {
        const { conn } = await launch(t, probe, { clock: "real" });
        const reply = await conn.command({ type: "clock.advance", to_ms: Date.now() + 1000 });
        assert.equal(typeof reply.error, "string");
      });

      test("is not taken over", async (t) => {
        const before = Date.now();
        const { service } = await launch(t, probe, { clock: "real", now_ms: START });
        const { now } = JSON.parse((await service.get("/now")).body) as { now: number };
        assert.ok(now >= before - 1000 && now <= Date.now() + 1000, `${now} is the real time`);
      });
    });

    describe("declared work", () => {
      test("is work until it ends; work named as periodic is periodic", async (t) => {
        const { conn, service } = await launch(t, probe, { periodic: [{ name: "sweep", every_ms: 60000 }] });
        await service.get("/declare?id=sweep");
        await service.get("/declare?id=email");
        const both = await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "other").length === 2,
          "both declared items",
        );
        const others = both.items.filter((i) => i.kind === "other");
        assert.deepEqual(others.find((i) => i.id === "sweep"), { kind: "other", id: "sweep", periodic: true });
        assert.deepEqual(others.find((i) => i.id === "email"), { kind: "other", id: "email" });
        await service.get("/end?id=email");
        await conn.waitForWork(
          (w) => w.items.filter((i) => i.kind === "other").map((i) => i.id).join() === "sweep",
          "only the periodic work left",
        );
      });
    });
  });
}
