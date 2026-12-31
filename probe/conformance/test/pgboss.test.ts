// Jobs sent and run through pg-boss, by a web server and a worker of one
// service that know nothing of Spul: each is recorded and is work as a job
// the application reports would be.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";
import pg from "pg";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { findPostgres, startPostgres, type Postgres } from "../src/postgres.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const HOUR = 3_600_000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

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

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000, skip }, fn);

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

const fixture = new URL("../fixtures/pg-boss/", import.meta.url);

/** Starts the shop's web server, on a database of its own or of `other`; its worker starts when asked. `flags` are for the node that runs them. */
async function shop(t: TestContext, seed = 7, other?: Shop, flags: string[] = [], dir = fixture): Promise<Shop> {
  const name = other?.database ?? `shop${++shops}`;
  if (!other) postgres!.createDatabase(
    name,
    "CREATE TABLE orders (id serial PRIMARY KEY, email text NOT NULL, receipt_sent boolean NOT NULL DEFAULT false); CREATE TABLE undelivered (email text);",
  );
  const url = postgres!.url(name);
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  let parts = 0;
  const start = async (file: string): Promise<Part> => {
    const path = fileURLToPath(new URL(file, dir));
    const probe: ProbeUnderTest = { ...node, start: [process.execPath, ...flags, path] };
    const env = { DATABASE_URL: url, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: file, SPUL_SERVICE: "shop" };
    const starting = Service.start(t, probe, env);
    const conn = await unlessFailed(starting, daemon.connection(parts++));
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: START, seed });
    const service = await starting;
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
  // pg-boss looks after its tables meanwhile.
  for (const it of [web.conn, conn]) await it.command({ type: "clock.advance", to_ms: START + HOUR });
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

/** Where a build of a fixture's `files` is that has pg-boss in it, with only the database driver outside, as that of a Next.js or Nuxt server does. */
async function bundled(t: TestContext, files: Record<string, string>): Promise<URL> {
  // Where the driver is found, and nothing is part of the sources.
  const modules = fileURLToPath(new URL("../node_modules/", import.meta.url));
  mkdirSync(modules, { recursive: true });
  const outdir = mkdtempSync(`${modules}.pg-boss-`);
  t.after(() => rmSync(outdir, { recursive: true }));
  await build({
    entryPoints: Object.fromEntries(Object.entries(files).map(([name, file]) => [name, fileURLToPath(new URL(file, fixture))])),
    outdir,
    outExtension: { ".js": ".mjs" },
    bundle: true,
    minify: true,
    format: "esm",
    platform: "node",
    external: ["pg"],
    banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
  });
  return pathToFileURL(`${outdir}/`);
}

// No hook on modules sees pg-boss there, and its names are gone.
test("the jobs of a service that has pg-boss in its own files are seen too", async (t) => {
  const dir = await bundled(t, { web: "web.mjs", worker: "worker.mjs" });
  const { web, worker } = await shop(t, 7, undefined, [], dir);
  const { job } = await web.post("/orders", { email: "ada@example.com" });
  assert.equal((await step(web.conn, "queued", "receipt")).body.id, job);
  const { conn } = await worker();
  const finished = await step(conn, "finished", "receipt");
  assert.equal(finished.origin.trace_id, TRACE_ID);
  assert.deepEqual(said(conn), ["started receipt", "finished receipt"]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
  assert.deepEqual(statements(conn), ["UPDATE orders SET receipt_sent = true WHERE id = $1"]);
  assert.deepEqual(statements(web.conn), ["BEGIN", "INSERT INTO orders (email) VALUES ($1) RETURNING id", "COMMIT"]);
});

test("pg-boss in a service's own files can be extended, and given a clock and a database that cannot be changed", async (t) => {
  const { web } = await shop(t, 7, undefined, [], await bundled(t, { web: "own.mjs" }));
  await web.post("/orders", {});
  // It looks for jobs by the clock it was given, which asks the service's.
  await web.conn.command({ type: "clock.advance", to_ms: START + 1000 });
  const finished = await step(web.conn, "finished", "receipt");
  assert.equal(finished.origin.trace_id, TRACE_ID);
  assert.deepEqual(said(web.conn), ["queued receipt", "started receipt", "finished receipt"]);
  // The shop's own, through the database it shares with pg-boss.
  assert.deepEqual(statements(web.conn), ["UPDATE orders SET receipt_sent = true", "SELECT count(*) FROM orders"]);
});

for (const where of ["installed", "in the service's own files"]) {
  const parts = async (t: TestContext) =>
    shop(t, 7, undefined, [], where === "installed" ? fixture : await bundled(t, { web: "web.mjs", worker: "worker.mjs" }));

  test(`the first jobs of flows run in its request's trace, with pg-boss ${where}`, async (t) => {
    const { web, worker } = await parts(t);
    const flows = [await web.post("/parcels", { email: "ada@example.com" }), await web.post("/parcels/saved", { email: "bo@example.com" })];
    const { conn } = await worker();
    const finished = [];
    for (const n of [0, 1]) finished.push(await step(conn, "finished", "receipt", n));
    assert.deepEqual(finished.map((it) => it.body.id).sort(), flows.map((it) => it.first).sort());
    assert.deepEqual(finished.map((it) => it.origin.trace_id), [TRACE_ID, TRACE_ID]);
    // What pg-boss asks in the application's transaction is not its asking.
    assert.deepEqual(statements(web.conn), ["BEGIN", "COMMIT"]);
  });

  test(`a handler can complete its job in the transaction it is given, with pg-boss ${where}`, async (t) => {
    const { web, worker, rows } = await parts(t);
    const { job } = await web.post("/payouts", { email: "ada@example.com" });
    const { conn } = await worker();
    const finished = await step(conn, "finished", "payout");
    assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
    assert.deepEqual(await rows("SELECT email FROM orders"), [{ email: "ada@example.com" }]);
    // pg-boss began the transaction, and ends it.
    assert.deepEqual(statements(conn), ["INSERT INTO orders (email, receipt_sent) VALUES ($1, true)"]);
  });
}

test("what a service does when pg-boss tells it of an error is its own", async (t) => {
  const { web } = await shop(t, 7, undefined, [], await bundled(t, { web: "own.mjs" }));
  await web.post("/outages", {});
  await web.conn.command({ type: "clock.advance", to_ms: START + 1000 });
  await web.conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.kind === "query", "what it wrote down");
  assert.deepEqual(statements(web.conn), ["INSERT INTO undelivered (email) VALUES ($1)"]);
});

test("what a service does on a connection that pg-boss opened is its own", async (t) => {
  const { web } = await shop(t, 7, undefined, [], await bundled(t, { web: "own.mjs" }));
  await web.post("/tills", {});
  assert.deepEqual(statements(web.conn), ["LISTEN tills", "NOTIFY tills, 'open'", "SELECT $1 AS till"]);
});

test("what an older pg-boss, which is not followed, asks of the database is still its own", async (t) => {
  const { web } = await shop(t, 7, undefined, [], await bundled(t, { web: "own.mjs" }));
  await web.post("/older", {});
  assert.deepEqual(statements(web.conn), []);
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

// Each part of pg-boss that does something now and then locks the same row to
// say that it does. All of them are due at once when the clock moves, and one
// that gave up on the row would wait for a time that does not come. Another
// process of the service can be first, more than once: that is no error.
for (const own of [false, true]) {
  test(`a scheduled job is sent when the clock passes its time, though pg-boss's own row is locked just then, with pg-boss ${own ? "in the service's own files" : "installed"}`, async (t) => {
    const { database, web, rows } = await shop(t, 7, undefined, [], own ? await bundled(t, { web: "web.mjs", worker: "worker.mjs" }) : fixture);
    await web.post("/takings", {});
    const other = new pg.Client({ connectionString: postgres!.url(database) });
    await other.connect();
    t.after(() => other.end());
    const until = async (sql: string) => {
      while (!(await rows(sql)).length) await new Promise((resolve) => setTimeout(resolve, 20));
    };
    /** Moves the clock to `minute` while the row is locked, and lets go of it once pg-boss waits. */
    const pass = async (minute: number, first: string) => {
      // The database is on real time here, where no minute has passed since.
      await other.query("UPDATE pgboss.version SET cron_on = NULL");
      await other.query("BEGIN");
      await other.query(first);
      await web.conn.command({ type: "clock.advance", to_ms: START + minute * 60_000 });
      await until("SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query LIKE '%cron_on%'");
      await other.query("COMMIT");
      // It sets its next timer by the answer, so the clock moves on once it has that.
      await until("SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND state = 'active')");
      await web.conn.command({ type: "clock.now" });
    };
    for (const minute of [1, 2, 3]) await pass(minute, "UPDATE pgboss.version SET cron_on = now()");
    assert.deepEqual(await rows("SELECT 1 FROM pgboss.job WHERE name = 'takings'"), [], "the other process sends those");
    await pass(4, "SELECT 1 FROM pgboss.version FOR UPDATE");
    await until("SELECT 1 FROM pgboss.job WHERE name = 'takings'");
  });
}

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
