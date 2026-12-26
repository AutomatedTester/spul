// Jobs sent and run through pg-boss, by a web server and a worker of one
// service that know nothing of Spul: each is recorded and is work as a job
// the application reports would be.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import pg from "pg";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { findPostgres, startPostgres, type Postgres } from "../src/postgres.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { Service } from "../src/service.ts";

const START = 946684800000;
const HOUR = 3_600_000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

let last = performance.now();
const took = (what: string) => {
  const now = performance.now();
  if (now - last > 150) console.log(`TIME ${what} ${Math.round(now - last)}`);
  last = now;
};
const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;
let postgres: Postgres | undefined;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  postgres = await startPostgres(found.bin);
});
after(() => postgres?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 120_000, skip }, fn);

interface Part {
  conn: Connection;
  service: Service;
  post(path: string, body: object): Promise<any>;
}

interface Shop {
  database: string;
  web: Part;
  worker(): Promise<Part>;
  rows(sql: string): Promise<unknown[]>;
}

/** Starts the shop's web server, on a database of its own or of `other`; its worker starts when asked. `flags` are for the node that runs them. */
async function shop(t: TestContext, seed = 7, other?: Shop, flags: string[] = []): Promise<Shop> {
  const name = other?.database ?? `shop${++shops}`;
  took("before");
  if (!other) postgres!.createDatabase(
    name,
    "CREATE TABLE orders (id serial PRIMARY KEY, email text NOT NULL, receipt_sent boolean NOT NULL DEFAULT false); CREATE TABLE undelivered (email text);",
  );
  took("database");
  const url = postgres!.url(name);
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  let parts = 0;
  const start = async (file: string): Promise<Part> => {
    const path = fileURLToPath(new URL(`../fixtures/pg-boss/${file}`, import.meta.url));
    const probe: ProbeUnderTest = { ...node, start: [process.execPath, ...flags, path] };
    const env = { DATABASE_URL: url, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: file, SPUL_SERVICE: "shop" };
    const starting = Service.start(probe, env);
    starting.then((s) => t.after(() => s.stop())).catch(() => {});
    const conn = await daemon.connection(parts++);
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: START, seed });
    took(`hello ${file}`);
    const service = await starting;
    took(`started ${file}`);
    t.after(() => {
      assert.deepEqual(conn.invalid, [], "every message matches the schema");
      assert.deepEqual(service.output.filter((line) => /Spul service probe|\bError\b/.test(line)), [], "nothing went wrong unseen");
    });
    const post = async (route: string, body: object) => {
      const from = conn.messages.length;
      const answer = await service.send("POST", route, { traceparent: TRACEPARENT }, JSON.stringify(body));
      // The answer can get here before what the probe said until then.
      const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
      await conn.waitFor(answered, `the answer to ${route}`, from);
      took(`post ${route}`);
      return JSON.parse(answer.body);
    };
    return { conn, service, post };
  };
  const rows = async (sql: string) => {
    const client = new pg.Client({ connectionString: url });
    await client.connect();
    try {
      return (await client.query(sql)).rows;
    } finally {
      await client.end();
    }
  };
  return { database: name, web: await start("web.mjs"), worker: () => start("worker.mjs"), rows };
}

const steps = (conn: Connection) => conn.records().filter((r) => r.body.kind === "job");
const said = (conn: Connection) => steps(conn).map((r) => `${r.body.phase} ${r.body.queue}`);
const statements = (conn: Connection) => conn.records().filter((r) => r.body.kind === "query").map((r) => r.body.statement);
const step = (conn: Connection, phase: string, queue: string, n = 0) => {
  const wanted = (m: Message) => {
    const r = m as RecordMessage;
    return r.type === "record" && r.body.kind === "job" && r.body.phase === phase && r.body.queue === queue;
  };
  return conn.waitFor<RecordMessage>((m) => wanted(m) && conn.records().filter(wanted).indexOf(m as RecordMessage) === n, `${phase} ${queue}`);
};
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.length && w === conn.lastWork(), "an idle probe");

test("a job sent in a transaction is queued once that commits, and runs in its request's trace", async (t) => {
  const { web, worker, rows } = await shop(t);
  const { order, job } = await web.post("/orders", { email: "ada@example.com" });
  const queued = await step(web.conn, "queued", "receipt");
  assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "receipt", job: "receipt", id: job });
  assert.equal(queued.origin.trace_id, TRACE_ID);
  const { items } = await web.conn.waitForWork((w) => w.items.length === 1 && w === web.conn.lastWork(), "the job alone to wait");
  assert.deepEqual(items, [{ kind: "job", id: `receipt ${job}`, detail: "receipt", queued: true, trace_id: TRACE_ID }]);
  assert.equal(web.conn.lastWork()!.next_due_ms, null, "pg-boss's own timers are not reported");

  const { conn } = await worker();
  const finished = await step(conn, "finished", "receipt");
  assert.equal(finished.body.id, job);
  assert.equal(finished.origin.trace_id, TRACE_ID);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
  assert.deepEqual(await rows("SELECT id, receipt_sent FROM orders"), [{ id: order, receipt_sent: true }]);
  // Only what the application asked of the database is recorded.
  assert.deepEqual(statements(conn), ["UPDATE orders SET receipt_sent = true WHERE id = $1"]);
  assert.deepEqual(statements(web.conn), ["BEGIN", "INSERT INTO orders (email) VALUES ($1) RETURNING id", "COMMIT"]);
});

// tsx takes over how require runs a file, and gives it another copy of
// pg-boss than an import gets.
test("the jobs of a service run by tsx are seen too", async (t) => {
  const { web, worker } = await shop(t, 7, undefined, ["--import", "tsx"]);
  await web.post("/orders", { email: "ada@example.com" });
  await step(web.conn, "queued", "receipt");
  const { conn } = await worker();
  await step(conn, "finished", "receipt");
  assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
});

test("a job whose transaction is rolled back was never queued", async (t) => {
  const { web } = await shop(t);
  assert.deepEqual(await web.post("/orders", { email: "ada@example.com", declined: true }), { error: "the card was declined" });
  await idle(web.conn);
  assert.deepEqual(said(web.conn), []);
});

test("a failed job is queued again at once, and then goes where failed ones go", async (t) => {
  const { web, worker, rows } = await shop(t);
  await web.post("/orders", { email: "bounces@example.com" });
  const { conn } = await worker();
  await step(conn, "finished", "undelivered");
  await idle(conn);
  assert.deepEqual(said(conn).filter((it) => it.endsWith("receipt")), ["started receipt", "failed receipt", "queued receipt", "started receipt", "failed receipt"]);
  assert.deepEqual(said(conn).filter((it) => it.endsWith("undelivered")), ["queued undelivered", "started undelivered", "finished undelivered"]);
  assert.equal(steps(conn).find((r) => r.body.phase === "failed")!.body.error, "the mailbox does not exist");
  assert.ok(steps(conn).every((r) => r.origin.trace_id === TRACE_ID), "in the request's trace throughout");
  assert.deepEqual(await rows("SELECT email FROM undelivered"), [{ email: "bounces@example.com" }]);
});

test("a job for later is due then, and can be moved or cancelled", async (t) => {
  const { web } = await shop(t);
  const { job } = await web.post("/reminders", { email: "ada@example.com", hours: 2 });
  await web.post("/reminders/move", { email: "ada@example.com", hours: 5 });
  const [queued, cancelled, moved] = steps(web.conn);
  const due = (r: RecordMessage | undefined) => Math.round((Number(r?.body.due_ms) - START) / HOUR);
  assert.equal(due(queued), 2);
  assert.equal(cancelled?.body.phase, "cancelled");
  assert.equal(due(moved), 5);
  await idle(web.conn);
  await web.post("/reminders/cancel", { job });
  assert.deepEqual(said(web.conn), ["queued reminder", "cancelled reminder", "queued reminder", "cancelled reminder"]);
  await web.conn.command({ type: "clock.advance", to_ms: START + 6 * HOUR });
  await idle(web.conn);
});

test("a retry waits for its delay on the service's clock", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/reminders", { email: "ada@example.com", hours: 0 });
  const { conn } = await worker();
  const again = await step(conn, "queued", "reminder");
  assert.equal(Math.round((Number(again.body.due_ms) - START) / 1000), 600);
  await idle(conn);
  assert.deepEqual(said(conn), ["started reminder", "failed reminder", "queued reminder"]);
});

test("jobs sent together are each queued, and a duplicate is not", async (t) => {
  const { web } = await shop(t);
  assert.deepEqual(await web.post("/newsletters", { emails: ["a@example.com", "b@example.com"] }), { result: null });
  assert.deepEqual(said(web.conn), ["queued receipt", "queued receipt"]);
  const first = await web.post("/exports", {});
  assert.deepEqual(await web.post("/exports/run", {}), { ran: 1 });
  assert.deepEqual(said(web.conn).slice(2), ["queued export", "started export", "finished export"]);
  assert.equal(steps(web.conn).at(-1)!.body.id, first.job);
  assert.deepEqual(web.conn.lastWork()!.items.filter((it) => it.detail === "export"), []);
});

test("a job's id is the same for the same seed", async (t) => {
  const [one, two, other] = await Promise.all([shop(t), shop(t), shop(t, 8)]);
  const send = async ({ web }: Shop) => (await web.post("/exports", {})).job;
  const ids = [await send(one), await send(two), await send(other)];
  assert.equal(ids[0], ids[1]);
  assert.notEqual(ids[0], ids[2]);
});

test("a job that leaves its queue without running is waited for no more", async (t) => {
  const { web } = await shop(t);
  await web.post("/reminders/regret", { email: "ada@example.com" });
  await idle(web.conn);
  assert.deepEqual(said(web.conn), []);
  const { job } = await web.post("/reminders", { email: "ada@example.com", hours: 0 });
  await web.post("/reminders/skip", { job });
  await idle(web.conn);
  assert.deepEqual(said(web.conn), ["queued reminder", "cancelled reminder"]);
});

test("a job that failed for good and is retried by hand leaves one more letter", async (t) => {
  const { web, worker } = await shop(t);
  const { job } = await web.post("/orders", { email: "bounces@example.com" });
  const { conn } = await worker();
  await step(conn, "finished", "undelivered");
  await web.post("/receipts/retry", { job });
  await step(conn, "finished", "undelivered", 1);
  await idle(conn);
  assert.equal(said(conn).filter((it) => it === "queued undelivered").length, 2);
});

test("a handler can fail its own job, and wait for another", async (t) => {
  const { web, worker } = await shop(t);
  await web.post("/invoices", { email: "ada@example.com" });
  const { conn } = await worker();
  await step(conn, "finished", "apology");
  await idle(conn);
  assert.deepEqual(said(conn), ["started invoice", "failed invoice", "queued apology", "started apology", "finished apology"]);
});

test("a fetched job that fails in a transaction is queued again once that commits", async (t) => {
  const { web } = await shop(t);
  await web.post("/exports", {});
  await web.post("/exports/abandon", {});
  const again = await step(web.conn, "queued", "export", 1);
  assert.equal(Math.round((Number(again.body.due_ms) - START) / 1000), 60);
  assert.deepEqual(said(web.conn), ["queued export", "started export", "failed export", "queued export"]);
  await idle(web.conn);
});

test("a service started again with the same seed loses no jobs", async (t) => {
  const first = await shop(t);
  const emails = ["a@example.com", "b@example.com"];
  for (const _ of [1, 2]) await first.web.post("/newsletters", { emails });
  const again = await shop(t, 7, first);
  await again.web.post("/newsletters", { emails });
  await again.web.post("/exports", {});
  assert.deepEqual(await first.rows("SELECT name, count(*)::int FROM pgboss.job WHERE name IN ('receipt', 'export') GROUP BY 1 ORDER BY 1"), [
    { name: "export", count: 1 },
    { name: "receipt", count: 6 },
  ]);
  assert.equal(new Set(steps(again.web.conn).map((r) => r.body.id)).size, 3);
});

test("many jobs sent together cost one report of the work", async (t) => {
  const { web } = await shop(t);
  const before = web.conn.messages.filter((m) => m.type === "work").length;
  await web.post("/newsletters", { emails: Array.from({ length: 1000 }, (_, i) => `reader${i}@example.com`) });
  assert.equal(said(web.conn).length, 1000);
  assert.ok(web.conn.messages.filter((m) => m.type === "work").length - before < 20);
});
