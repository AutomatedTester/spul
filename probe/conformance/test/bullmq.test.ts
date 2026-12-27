// Jobs sent and run through BullMQ, by a web server and a worker of one
// service that know nothing of Spul: each is recorded and is work as a job
// the application reports would be.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { findRedis, startRedis, type Redis } from "../src/redis.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

const found = findRedis();
const skip = "missing" in found && process.env["SPUL_REQUIRE_REDIS"] !== "1" ? found.missing : false;
let redis: Redis | undefined;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  redis = await startRedis(found.program);
});
after(() => redis?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 15_000, skip }, fn);

interface Part {
  conn: Connection;
  post(path: string, body?: object): Promise<any>;
  /** Welcomes the process that is the `n`th to connect, from 0. */
  join(n: number): Promise<Connection>;
}

/** Starts the shop's web server (or the whole shop, `alone.mjs`), on a database of its own; its worker starts when asked. */
async function shop(t: TestContext, file = "web.mjs"): Promise<{ web: Part; worker(file?: string): Promise<Part> }> {
  const url = redis!.url(shops++);
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  let parts = 0;
  const join = async (n: number): Promise<Connection> => {
    const conn = await daemon.connection(n);
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: START, seed: 7 });
    return conn;
  };
  const start = async (file: string): Promise<Part> => {
    const path = fileURLToPath(new URL(`../fixtures/bullmq/${file}`, import.meta.url));
    const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
    const env = { REDIS_URL: url, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: file, SPUL_SERVICE: "shop" };
    const starting = Service.start(probe, env);
    starting.then((s) => t.after(() => s.stop())).catch(() => {});
    const conn = await unlessFailed(starting, join(parts++));
    const service = await starting;
    t.after(() => {
      assert.deepEqual(conn.invalid, [], "every message matches the schema");
      assert.deepEqual(service.output.filter((line) => /Spul service probe|Error\b/.test(line)), [], "nothing went wrong unseen");
    });
    let asked = 0;
    const post = async (route: string, body: object = {}) => {
      const nth = asked++;
      const answer = await service.send("POST", route, { traceparent: TRACEPARENT }, JSON.stringify(body));
      // The answer can get here before what the probe said until then.
      const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
      await conn.waitFor((m) => answered(m) && conn.messages.filter(answered).indexOf(m) === nth, `the answer to ${route}`);
      return JSON.parse(answer.body);
    };
    return { conn, post, join };
  };
  return { web: await start(file), worker: (file = "worker.mjs") => start(file) };
}

const steps = (conn: Connection) => conn.records().filter((r) => r.body.kind === "job");
const said = (conn: Connection) => steps(conn).map((r) => `${r.body.phase} ${r.body.job}`);
/** The `n`th time that a job with this name takes this step. */
const step = (conn: Connection, phase: string, job: string, n = 0) => {
  const wanted = (m: Message) => {
    const r = m as RecordMessage;
    return r.type === "record" && r.body.kind === "job" && r.body.phase === phase && r.body.job === job;
  };
  return conn.waitFor<RecordMessage>((m) => wanted(m) && conn.records().filter(wanted).indexOf(m as RecordMessage) === n, `${phase} ${job}`);
};
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.length && w === conn.lastWork(), "an idle probe");
const dueIn = (r: RecordMessage) => Number(r.body.due_ms) - START;

test("a job is queued in its request's trace, and runs in it", async (t) => {
  const { web, worker } = await shop(t);
  const { job } = await web.post("/orders", { email: "ada@example.com" });
  const queued = await step(web.conn, "queued", "receipt");
  assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "mail", job: "receipt", id: job });
  assert.equal(queued.origin.trace_id, TRACE_ID);
  const { items } = await web.conn.waitForWork((w) => w.items.length === 1 && w === web.conn.lastWork(), "the job alone to wait");
  assert.deepEqual(items, [{ kind: "job", id: `mail ${job}`, detail: "receipt", queued: true, trace_id: TRACE_ID }]);

  const { conn } = await worker();
  const finished = await step(conn, "finished", "receipt");
  assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null, "BullMQ's own timers are not reported");
});

test("jobs added together are each queued", async (t) => {
  const { web, worker } = await shop(t);
  const { jobs } = await web.post("/newsletters", { emails: ["ada@example.com", "bo@example.com", "cy@example.com"] });
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), jobs.map((id: string) => ["queued", id]));
  const { conn } = await worker();
  await step(conn, "finished", "newsletter", 2);
  assert.deepEqual(steps(conn).filter((r) => r.body.phase === "finished").map((r) => r.body.id), jobs);
});

test("a delayed job runs once the clock reaches it, and not before", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  assert.equal(dueIn(await step(web.conn, "queued", "reminder")), 2 * HOUR);
  await idle(web.conn);
  const { conn } = await worker();
  await web.post("/orders", { email: "ada@example.com" });
  await step(conn, "finished", "receipt");
  for (const at of [HOUR, 2 * HOUR]) {
    assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
    for (const it of [web.conn, conn]) await it.command({ type: "clock.advance", to_ms: START + at });
  }
  assert.equal((await step(conn, "finished", "reminder")).origin.trace_id, TRACE_ID);
});

test("a job that is there already is not queued again", async (t) => {
  const { web } = await shop(t);
  const first = await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  assert.deepEqual(await web.post("/reminders", { email: "ada@example.com", hours: 3 }), first);
  assert.deepEqual(said(web.conn), ["queued reminder"]);
});

test("a job that makes way for a later one is cancelled", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/prices", { price: 1 });
  const { job: later } = await web.post("/prices", { price: 2 });
  assert.notEqual(job, later);
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), [["queued", job], ["cancelled", job], ["queued", later]]);
});

test("a delayed job can be moved, run at once, or cancelled", async (t) => {
  const { web, worker } = await shop(t);
  const { job } = await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  await web.post("/reminders/move", { job, hours: 5 });
  assert.equal(dueIn(await step(web.conn, "queued", "reminder", 1)), 5 * HOUR);
  await web.post("/reminders/now", { job });
  assert.equal((await step(web.conn, "queued", "reminder", 2)).body.due_ms, undefined);
  const { conn } = await worker();
  await step(conn, "finished", "reminder");

  await web.post("/reminders/cancel", await web.post("/reminders", { email: "bo@example.com", hours: 2 }));
  await web.post("/reminders", { email: "cy@example.com", hours: 2 });
  await web.post("/drain");
  assert.deepEqual(said(web.conn).slice(-4), ["queued reminder", "cancelled reminder", "queued reminder", "cancelled reminder"]);
});

test("a failed job is queued again, at once or after its delay on the service's clock", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/orders", { email: "bounces@example.com" });
  const { conn } = await worker();
  const failed = await step(conn, "failed", "receipt", 1);
  assert.equal(failed.body.error, "the mailbox does not exist");
  assert.deepEqual(said(conn), ["started receipt", "failed receipt", "queued receipt", "started receipt", "failed receipt"]);
  assert.ok(steps(conn).every((r) => r.origin.trace_id === TRACE_ID));
  await idle(conn);

  await web.post("/failures", { email: "bounces@example.com", delay: MINUTE });
  assert.equal(dueIn(await step(conn, "queued", "receipt", 1)), MINUTE);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + MINUTE });
  await step(conn, "failed", "receipt", 3);
  await idle(conn);
});

test("a job that failed for good can be retried by hand", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  const order = await web.post("/orders", { email: "bounces@example.com" });
  await step(conn, "failed", "receipt", 1);
  await idle(conn);
  await web.post("/failures/retry", order);
  await step(web.conn, "queued", "receipt", 1);
  await step(conn, "failed", "receipt", 2);
  await idle(conn);
});

test("a handler can put its own job off", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/orders", { email: "full@example.com" });
  assert.equal(dueIn(await step(conn, "queued", "receipt")), MINUTE);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + MINUTE });
  await step(conn, "finished", "receipt", 1);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt", "queued receipt", "started receipt", "finished receipt"]);
});

test("a flow's last job is queued once those before it are done", async (t) => {
  const { web, worker } = await shop(t);
  const { job, children } = await web.post("/packages", { parts: ["cup", "saucer"] });
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), children.map((id: string) => ["queued", id]));
  const { conn } = await worker();
  const finished = await step(conn, "finished", "pack");
  assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
  const order = said(conn);
  assert.equal(order.filter((it) => it === "queued pack").length, 1);
  assert.ok(order.indexOf("queued pack") < order.indexOf("started pack"));
  await idle(conn);
});

test("a job taken and completed in a request is that request's work", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/exports");
  assert.deepEqual(await web.post("/exports/run"), { job });
  assert.deepEqual(said(web.conn), ["queued export", "started export", "finished export"]);
  await idle(web.conn);
});

test("each run of a schedule queues the next", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/digest");
  await step(web.conn, "queued", "digest");
  const { conn } = await worker();
  await step(conn, "finished", "digest");
  const next = await step(conn, "queued", "digest");
  assert.equal(dueIn(next), HOUR);
  await idle(conn);
  await conn.command({ type: "clock.advance", to_ms: START + HOUR });
  await step(conn, "finished", "digest", 1);
});

test("a job that cannot be added does not hold up another", async (t) => {
  const { web } = await shop(t, "alone.mjs");
  await web.post("/audit");
  await web.post("/orders", { email: "ada@example.com" });
  await step(web.conn, "finished", "receipt");
});

test("a job that takes long keeps its worker while the clock stands still", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/films");
  await step(conn, "finished", "film");
  assert.deepEqual(said(conn), ["started film", "finished film"]);
});

test("a schedule set again is queued once, and one changed or removed is cancelled", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/weekly", { day: 1 });
  assert.deepEqual(await web.post("/weekly", { day: 1 }), { job });
  const { job: changed } = await web.post("/weekly", { day: 2 });
  await web.post("/weekly/stop");
  assert.deepEqual(
    steps(web.conn).map((r) => [r.body.phase, r.body.id]),
    [["queued", job], ["cancelled", job], ["queued", changed], ["cancelled", changed]],
  );
});

test("jobs cleaned off a queue are cancelled", async (t) => {
  const { web } = await shop(t);
  await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  await web.post("/reminders/clean");
  assert.deepEqual(said(web.conn), ["queued reminder", "cancelled reminder"]);
});

test("jobs added together with one that is there already are queued once", async (t) => {
  const { web } = await shop(t);
  const { jobs } = await web.post("/reminders/all", { emails: ["ada@example.com", "bo@example.com", "ada@example.com"] });
  assert.deepEqual(jobs, ["reminder-ada@example.com", "reminder-bo@example.com", "reminder-ada@example.com"]);
  assert.deepEqual(steps(web.conn).map((r) => [r.body.phase, r.body.id]), jobs.slice(0, 2).map((id: string) => ["queued", id]));
});

/** The ids of the jobs that were queued and neither ran nor were cancelled. */
const left = (...conns: Connection[]) => {
  const count = new Map<unknown, number>();
  for (const { body } of conns.flatMap(steps)) {
    const by = { queued: 1, started: -1, cancelled: -1 }[String(body.phase)] ?? 0;
    count.set(body.id, (count.get(body.id) ?? 0) + by);
  }
  for (const [id, n] of count) assert.ok(n >= 0, `${id} was queued once for each time it left the queue`);
  return [...count].flatMap(([id, n]) => Array(n).fill(id));
};

test("jobs added together take the place of those before them", async (t) => {
  const { web } = await shop(t);
  await web.post("/prices/all", { prices: [1] });
  assert.equal(left(web.conn).length, 1);
  await web.post("/prices/all", { prices: [2, 3] });
  assert.deepEqual(said(web.conn).slice(-1), ["queued price"]);
  assert.equal(left(web.conn).length, 1);
});

test("of jobs added at the same moment, one is kept", async (t) => {
  const { web } = await shop(t);
  await Promise.all([1, 2, 3, 4].map((price) => web.post("/prices", { price })));
  assert.equal(left(web.conn).length, 1);
  await Promise.all([1, 2, 3].map(() => web.post("/weekly", { day: 1 })));
  assert.equal(left(web.conn).length, 2);
});

test("a schedule that two processes set as they start is queued once", async (t) => {
  const { web, worker } = await shop(t);
  const other = await worker("web.mjs");
  await Promise.all([web, other].flatMap((it) => [it.post("/weekly", { day: 1 }), it.post("/weekly", { day: 1 })]));
  assert.equal(left(web.conn, other.conn).length, 1);
});

test("a job asked for twice that is gone once it has run is queued once", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  const orders = Array.from({ length: 30 }, (_, order) => order);
  for (const order of orders) await Promise.all([1, 2].map(() => web.post("/payments", { order })));
  const last = await web.post("/orders", { email: "ada@example.com" });
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.phase === "finished" && (m as RecordMessage).body.id === last.job, "the last");
  assert.deepEqual(left(web.conn, conn), []);
});

test("a scheduled job can wait for others it adds", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/gifts/daily");
  await step(conn, "finished", "gift", 1);
  const [now] = steps(web.conn);
  const its = steps(conn).filter((r) => r.body.id === now!.body.id).map((r) => r.body.phase);
  assert.deepEqual(its, ["started", "finished", "queued", "started", "finished"]);
});

test("a job below one that is not there is not queued", async (t) => {
  const { web } = await shop(t);
  await web.post("/packages/lost");
  assert.deepEqual(said(web.conn), []);
});

test("a flow added again queues nothing", async (t) => {
  const { web, worker } = await shop(t);
  for (const _ of [1, 2]) await web.post("/packages/again", { order: 7 });
  assert.deepEqual(said(web.conn), ["queued pick"]);
  const { conn } = await worker();
  await step(conn, "finished", "pack");
  await idle(conn);
});

test("a flow that is removed takes the jobs below it along", async (t) => {
  const { web } = await shop(t);
  await web.post("/packages/cancel", await web.post("/packages", { parts: ["cup", "saucer"] }));
  assert.deepEqual(said(web.conn), ["queued pick", "queued pick", "cancelled pick", "cancelled pick"]);
});

test("a flow's last job is queued when nothing is left below it", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/packages/as-is", await web.post("/packages", { parts: ["cup"] }));
  assert.deepEqual(said(web.conn), ["queued pick", "cancelled pick", "queued pack"]);
  const { conn } = await worker();
  await step(conn, "finished", "pack");
});

test("a job that waits for others it adds as it runs is queued once they are done", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/gifts");
  await step(conn, "finished", "gift", 1);
  await idle(conn);
  const gift = [...said(web.conn), ...said(conn)].filter((it) => it.endsWith(" gift"));
  assert.deepEqual(gift, ["queued gift", "started gift", "finished gift", "queued gift", "started gift", "finished gift"]);
});

test("the last of the jobs left out while one ran is queued as it ends", async (t) => {
  const { web, worker } = await shop(t);
  const { conn } = await worker();
  await web.post("/stock", { changes: [1] });
  await step(conn, "started", "count");
  await web.post("/stock", { changes: [2, 3] });
  assert.deepEqual(said(web.conn), ["queued count"]);
  const again = await step(conn, "finished", "count", 1);
  assert.equal(again.origin.trace_id, TRACE_ID);
  assert.deepEqual(said(conn), ["started count", "finished count", "queued count", "started count", "finished count"]);
  await idle(conn);
});

test("a job taken by hand can be put off, or completed by another request", async (t) => {
  const { web } = await shop(t);
  await web.post("/exports");
  await web.post("/exports/later");
  assert.deepEqual(said(web.conn), ["queued export", "started export", "finished export", "queued export"]);
  assert.equal(dueIn(steps(web.conn).at(-1)!), MINUTE);
  await web.conn.command({ type: "clock.advance", to_ms: START + MINUTE });
  await web.post("/exports/done", await web.post("/exports/take"));
  assert.deepEqual(said(web.conn).slice(4), ["started export", "finished export"]);
  await idle(web.conn);
});

test("a processor in a process of its own is in the job's trace", async (t) => {
  const { web, worker } = await shop(t);
  await worker();
  await web.post("/tell");
  const processor = await web.join(2);
  const told = await web.conn.waitFor<RecordMessage>(
    (m) => m.type === "record" && (m as RecordMessage).body.phase === "received" && (m as RecordMessage).body.path === "/told",
    "the processor's request",
  );
  assert.equal(told.origin.trace_id, TRACE_ID);
  assert.deepEqual(processor.invalid, []);
});

test("a flow that carries OpenTelemetry's context runs in its trace", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/packages/followed");
  assert.deepEqual(said(web.conn), ["queued pick"]);
  const { conn } = await worker();
  const finished = await step(conn, "finished", "pack");
  assert.equal(finished.origin.trace_id, TRACE_ID);
  assert.ok(said(conn).includes("queued pack"));
});
