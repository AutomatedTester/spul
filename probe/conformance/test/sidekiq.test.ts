// Jobs that a Ruby service gives to Sidekiq itself, without Active Job. Its
// web server and its worker, Sidekiq's own program, know nothing of Spul:
// each job is recorded and is work as one the application reports would be.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage, type WorkMessage } from "../src/daemon.ts";
import { ruby, type ProbeUnderTest } from "../src/probes.ts";
import { findRedis, startRedis, type Redis } from "../src/redis.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
/** Within which a job that can start does, in ms of real time. By itself, Sidekiq first looks which are due after ten seconds. */
const SOON = 8_000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

const found = findRedis();
const noRedis = "missing" in found && process.env["SPUL_REQUIRE_REDIS"] !== "1" ? found.missing : false;
const skip = ruby.missing || noRedis;
let redis: Redis | undefined;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  redis = await startRedis(found.program);
});
after(() => redis?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 30_000, skip }, fn);

const fixture = (file: string) => fileURLToPath(new URL(`../fixtures/sidekiq/${file}`, import.meta.url));
const gemfile = fileURLToPath(new URL("../../ruby/Gemfile", import.meta.url));

interface Shop {
  web: Connection;
  /** Asks the web server for something, and gives the job it tells of. */
  post(path: string, body?: object): Promise<any>;
  /** Starts Sidekiq. */
  worker(): Promise<Connection>;
  /** Moves the clock of every process on, to this long after the start. */
  advance(ms: number): Promise<void>;
}

async function shop(t: TestContext, more: Record<string, string> = {}): Promise<Shop> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const env = { REDIS_URL: redis!.url(shops++), BUNDLE_GEMFILE: gemfile, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "shop", SPUL_SERVICE: "shop", ...more };
  const conns: Connection[] = [];
  let now = START;
  const start = async (...args: string[]) => {
    const probe: ProbeUnderTest = { ...ruby, start: [ruby.start[0]!, ...args] };
    const starting = Service.start(t, probe, env);
    const conn = await unlessFailed(starting, daemon.connection(conns.length));
    conns.push(conn);
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: now, seed: 7 });
    const service = await starting;
    t.after(() => {
      assert.deepEqual(conn.invalid, [], "every message matches the schema");
      assert.deepEqual(conn.messages.filter((m) => m.type === "escaped"), []);
      assert.deepEqual(service.output.filter((line) => /spul: |NoMethodError|NameError|ArgumentError/.test(line)), [], "nothing went wrong unseen");
    });
    return { conn, service };
  };
  const { conn: web, service } = await start(fixture("web.rb"));
  return {
    web,
    async post(path, body = {}) {
      const from = web.messages.length;
      const answer = await service.send("POST", path, { traceparent: TRACEPARENT }, JSON.stringify(body));
      // The answer can get here before what the probe said until then.
      const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
      await web.waitFor(answered, `the answer to ${path}`, from);
      assert.equal(answer.status, 200, answer.body);
      return JSON.parse(answer.body).job;
    },
    async worker() {
      const queues = ["mail", "default", "letters"].flatMap((it) => ["-q", it]);
      return (await start("-S", "bundle", "exec", "sidekiq", "-c", "2", "-t", "3", ...queues, "-r", fixture("jobs.rb"))).conn;
    },
    async advance(ms) {
      now = START + ms;
      for (const conn of conns) await conn.command({ type: "clock.advance", to_ms: now });
    },
  };
}

const steps = (conn: Connection) => conn.records().filter((r) => r.body.kind === "job");
const said = (conn: Connection) => steps(conn).map((r) => `${r.body.phase} ${r.body.job}`);
/** What was recorded of the job with this id. */
const phases = (conn: Connection, id: string) => steps(conn).filter((r) => r.body.id === id).map((r) => r.body.phase);
/** The `n`th time that a job of this class takes this step. */
const step = (conn: Connection, phase: string, job: string, n = 0) => {
  const wanted = (m: Message) => {
    const r = m as RecordMessage;
    return r.type === "record" && r.body.kind === "job" && r.body.phase === phase && r.body.job === job;
  };
  const arrives = conn.waitFor<RecordMessage>((m) => wanted(m) && conn.records().filter(wanted).indexOf(m as RecordMessage) === n, `${phase} ${job}`);
  let timer: NodeJS.Timeout;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`no ${phase} ${job} in time: ${said(conn).join(", ")}`)), SOON);
  });
  return Promise.race([arrives, late]).finally(() => clearTimeout(timer));
};
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.length && w === conn.lastWork(), "an idle probe");
const dueIn = (r: RecordMessage) => Number(r.body.due_ms) - START;

test("a job is queued in its request's trace, and runs in it", async (t) => {
  const { web, post, worker } = await shop(t);
  const job = await post("/orders", { email: "ada@example.com" });
  const queued = await step(web, "queued", "ReceiptJob");
  assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "mail", job: "ReceiptJob", id: job });
  assert.equal(queued.origin.trace_id, TRACE_ID);
  const { items } = await web.waitForWork((w) => w.items.length === 1 && w === web.lastWork(), "the job alone to wait");
  assert.deepEqual(items, [{ kind: "job", id: `mail ${job}`, detail: "ReceiptJob", queued: true, trace_id: TRACE_ID }]);

  const conn = await worker();
  const finished = await step(conn, "finished", "ReceiptJob");
  assert.deepEqual([finished.body.queue, finished.body.id, finished.origin.trace_id], ["mail", job, TRACE_ID]);
  assert.deepEqual(said(conn), ["started ReceiptJob", "finished ReceiptJob"]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null, "Sidekiq's own timers are not reported");
  assert.deepEqual(conn.records().filter((r) => r.body.kind !== "job"), [], "nor is what it asks for itself");
});

test("a job is work before Redis has it, so that no worker can be ahead of the record", async (t) => {
  const { web, post } = await shop(t);
  const [, job] = await post("/reminders/all", { emails: ["ada@example.com", "bo@example.com"] });
  const at = (wanted: (m: Message) => boolean) => web.messages.findIndex(wanted);
  const work = at((m) => m.type === "work" && (m as WorkMessage).items.some((it) => it.queued === true && it.id === `mail ${job}`));
  const queued = at((m) => m.type === "record" && (m as RecordMessage).body.phase === "queued");
  // The first record there is, which is the other job's.
  assert.ok(work >= 0 && work < queued, `${work} ${queued}`);
  // Once each, from then on.
  assert.deepEqual(web.lastWork()!.items.filter((it) => it.id === `mail ${job}`).length, 1);
});

test("a job that Redis does not take is no longer work", async (t) => {
  const { web, post } = await shop(t);
  await assert.rejects(post("/unreachable"));
  assert.ok(web.messages.some((m) => m.type === "work" && (m as WorkMessage).items.some((it) => it.queued === true)), "until then it was");
  await idle(web);
  assert.deepEqual(steps(web), []);
});

const waits = (m: Message, job: string) => m.type === "work" && (m as WorkMessage).items.some((it) => it.queued === true && it.id === `mail ${job}`);

test("a job queued again is work anew, as a worker may have run it since", async (t) => {
  const { web, post } = await shop(t);
  const job = await post("/orders", { email: "ada@example.com" });
  const from = web.messages.length;
  await post("/again", { job });
  const then = web.messages.slice(from);
  const told = then.findIndex((m) => m.type === "record" && (m as RecordMessage).body.phase === "queued");
  const work = then.slice(0, told).filter((m) => m.type === "work");
  assert.deepEqual(work.map((m) => waits(m, job)).slice(-2), [false, true]);
  assert.ok(work.every((m) => (m as WorkMessage).items.length > 0), "never idle");
  assert.equal(web.lastWork()!.items.filter((it) => it.id === `mail ${job}`).length, 1);
});

test("a job that waits goes on waiting when it cannot be queued again", async (t) => {
  const { web, post } = await shop(t);
  const job = await post("/orders", { email: "ada@example.com" });
  await assert.rejects(post("/unreachable", { job }));
  assert.ok(waits(web.lastWork()!, job));
  assert.deepEqual(phases(web, job), ["queued"]);
});

test("many jobs queued at once are one change of the work", async (t) => {
  const { web, post } = await shop(t);
  const from = web.messages.length;
  const jobs = await post("/reminders/all", { emails: Array.from({ length: 300 }, (_, at) => `${at}@example.com`) });
  const work = web.messages.slice(from).filter((m) => m.type === "work");
  assert.ok(work.length < 10, `${work.length} messages`);
  assert.equal(web.lastWork()!.items.filter((it) => it.queued === true).length, jobs.length);
});

test("a job that another one queues runs in the same trace", async (t) => {
  const { post, worker } = await shop(t);
  await post("/orders/slowly", { email: "ada@example.com" });
  const conn = await worker();
  await step(conn, "finished", "ReceiptJob");
  assert.ok(steps(conn).every((r) => r.origin.trace_id === TRACE_ID));
  await idle(conn);
});

test("jobs queued together are each queued", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const jobs = await post("/reminders/all", { emails: ["ada@example.com", "bo@example.com"] });
  const later = await post("/reminders/all", { emails: ["cy@example.com", "di@example.com"], hours: 2 });
  assert.deepEqual(steps(web).map((r) => [r.body.phase, r.body.id, r.body.due_ms]), [
    ...jobs.map((id: string) => ["queued", id, undefined]),
    ...later.map((id: string) => ["queued", id, START + 2 * HOUR]),
  ]);
  const conn = await worker();
  await step(conn, "finished", "ReminderJob", 1);
  await advance(2 * HOUR);
  await step(conn, "finished", "ReminderJob", 3);
  assert.equal(said(web).length, 4);
});

test("a job for later runs once the clock reaches it, and not before", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const job = await post("/reminders", { email: "ada@example.com", hours: 2 });
  await post("/reminders/at", { email: "bo@example.com", at: (START + 3 * HOUR) / 1000 });
  assert.equal(dueIn(await step(web, "queued", "ReminderJob")), 2 * HOUR);
  assert.equal(dueIn(await step(web, "queued", "ReminderJob", 1)), 3 * HOUR);
  await idle(web);
  assert.equal(web.lastWork()!.next_due_ms, null, "the daemon has its time from the record");
  const conn = await worker();
  await advance(HOUR);
  await post("/orders", { email: "ada@example.com" });
  await step(conn, "finished", "ReceiptJob");
  assert.deepEqual(said(conn), ["started ReceiptJob", "finished ReceiptJob"]);
  await advance(2 * HOUR);
  const finished = await step(conn, "finished", "ReminderJob");
  assert.deepEqual([finished.body.id, finished.origin.trace_id], [job, TRACE_ID]);
  assert.ok(web.lastWork()!.items.some((it) => it.id === `mail ${job}`), "from then on it was work");
  await advance(3 * HOUR);
  await step(conn, "finished", "ReminderJob", 1);
  // Moving it from the schedule to its queue did not queue it again.
  assert.equal(said(conn).filter((it) => it.startsWith("queued")).length, 0);
});

test("a job that came due before Sidekiq started runs at once", async (t) => {
  const { post, worker, advance } = await shop(t);
  await post("/reminders", { email: "ada@example.com", hours: 2 });
  await advance(2 * HOUR);
  const conn = await worker();
  await step(conn, "finished", "ReminderJob");
});

test("a failed job waits on the service's clock to be tried again, until it has failed for good", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const job = await post("/orders", { email: "bounces@example.com" });
  const conn = await worker();
  assert.equal((await step(conn, "failed", "ReceiptJob")).body.error, "the mailbox does not exist");
  const again = await step(conn, "queued", "ReceiptJob");
  assert.equal(again.body.queue, "mail");
  assert.equal(again.origin.trace_id, TRACE_ID);
  // A minute, and what Sidekiq adds at random.
  assert.ok(dueIn(again) >= MINUTE && dueIn(again) < MINUTE + 10_000, String(dueIn(again)));
  await idle(conn);

  await advance(dueIn(again));
  await step(conn, "failed", "ReceiptJob", 1);
  await idle(conn);
  assert.deepEqual(phases(conn, job), ["started", "failed", "queued", "started", "failed"]);

  // Its place is now among the dead, from where it can be tried again by hand.
  await post("/retry", { job });
  await step(web, "queued", "ReceiptJob", 1);
  await step(conn, "failed", "ReceiptJob", 2);
});

test("a job that is not to be tried again has failed", async (t) => {
  const { post, worker } = await shop(t);
  await post("/audits");
  const conn = await worker();
  assert.equal((await step(conn, "failed", "AuditJob")).body.error, "the auditor is away");
  await idle(conn);
  assert.deepEqual(said(conn), ["started AuditJob", "failed AuditJob"]);
});

test("a job taken off its queue, the schedule or the retries is cancelled", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const later = () => post("/reminders", { email: "ada@example.com", hours: 2 });
  const now = await post("/orders", { email: "ada@example.com" });
  const deleted = await later();
  const killed = await later();
  for (const job of [now, deleted]) await post("/delete", { job });
  await post("/kill", { job: killed });
  const together = [await later(), await later()];
  await post("/clear", { set: "scheduled" });
  const dead = [await later(), await later()];
  await post("/kill/all", { set: "scheduled" });
  const cleared = await post("/orders", { email: "bo@example.com" });
  await post("/clear", { queue: "mail" });
  for (const id of [now, deleted, killed, ...together, ...dead, cleared]) assert.deepEqual(phases(web, id), ["queued", "cancelled"], id);
  const cancelled = steps(web).find((r) => r.body.phase === "cancelled")!;
  assert.deepEqual(cancelled.body, { kind: "job", phase: "cancelled", queue: "mail", job: "ReceiptJob", id: now });
  await idle(web);

  const conn = await worker();
  await advance(2 * HOUR);
  const failing = await post("/orders", { email: "bounces@example.com" });
  await step(conn, "queued", "ReceiptJob");
  await post("/delete", { job: failing });
  await advance(3 * HOUR);
  await post("/orders", { email: "cy@example.com" });
  await step(conn, "finished", "ReceiptJob");
  assert.deepEqual(phases(web, failing), ["queued", "cancelled"]);
  // Those are no longer waiting for anything.
  await post("/clear", { set: "dead" });
  assert.equal(said(web).filter((it) => it.startsWith("cancelled")).length, 9);
  assert.deepEqual(phases(conn, failing), ["started", "failed", "queued"]);
  assert.equal(steps(conn).length, 5);
});

test("a job for later can be moved, or run at once", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const conn = await worker();
  const job = await post("/reminders", { email: "ada@example.com", hours: 2 });
  await post("/move", { job, at: (START + 5 * HOUR) / 1000 });
  const now = await post("/reminders", { email: "bo@example.com", hours: 6 });
  await post("/now", { job: now });
  assert.equal((await step(conn, "finished", "ReminderJob")).body.id, now);
  // It leaves where it waited, and is queued anew.
  assert.deepEqual(steps(web).map((r) => [r.body.phase, r.body.id === job ? "moved" : "now", r.body.due_ms && dueIn(r)]), [
    ["queued", "moved", 2 * HOUR],
    ["cancelled", "moved", undefined],
    ["queued", "moved", 5 * HOUR],
    ["queued", "now", 6 * HOUR],
    ["cancelled", "now", undefined],
    ["queued", "now", undefined],
  ]);
  await advance(2 * HOUR);
  assert.deepEqual(phases(conn, job), []);
  await advance(5 * HOUR);
  assert.equal((await step(conn, "finished", "ReminderJob", 1)).body.id, job);
});

test("a job the application's middleware stops is not queued, or is cancelled once due", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  assert.equal(await post("/held"), null);
  assert.deepEqual(said(web), []);
  const job = await post("/held", { hours: 1 });
  const conn = await worker();
  await advance(HOUR);
  assert.equal((await step(conn, "cancelled", "HeldJob")).body.id, job);
  assert.deepEqual(said(conn), ["cancelled HeldJob"]);
});

test("a job that gives way goes on later, and has not failed", async (t) => {
  const { post, worker } = await shop(t);
  const job = await post("/films", { films: ["Metropolis", "Nosferatu"] });
  const conn = await worker();
  await step(conn, "finished", "FilmsJob", 1);
  await idle(conn);
  assert.deepEqual([...phases(conn, job)].sort(), ["finished", "finished", "queued", "started", "started"]);
});

test("a job that Active Job gives to Sidekiq is recorded once", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const [job] = await post("/letters", { email: "bounces@example.com" });
  const queued = await step(web, "queued", "LetterJob");
  assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "letters", job: "LetterJob", id: job });
  const all = await post("/letters/all", { emails: ["ada@example.com", "bo@example.com"] });
  const [later, its] = await post("/letters", { email: "cy@example.com", hours: 2 });
  const [off, taken] = await post("/letters", { email: "di@example.com", hours: 2 });
  await post("/delete", { job: taken });
  assert.deepEqual(steps(web).map((r) => [r.body.phase, r.body.id]), [
    ...[job, ...all, later, off].map((id) => ["queued", id]),
    ["cancelled", off],
  ]);
  assert.notEqual(its, later);

  const conn = await worker();
  const again = await step(conn, "queued", "LetterJob");
  assert.equal(again.origin.trace_id, TRACE_ID);
  assert.ok(dueIn(again) >= MINUTE && dueIn(again) < MINUTE + 10_000);
  await step(conn, "finished", "LetterJob", 1);
  await idle(conn);
  await advance(2 * HOUR);
  await step(conn, "finished", "LetterJob", 2);
  await step(conn, "failed", "LetterJob", 1);
  assert.deepEqual(phases(conn, job), ["started", "failed", "queued", "started", "failed"]);
  assert.deepEqual(phases(conn, later), ["started", "finished"]);
  assert.deepEqual(new Set(steps(conn).map((r) => r.body.job)), new Set(["LetterJob"]));
});

test("a job of Active Job's that Sidekiq's middleware stops has run, or failed", async (t) => {
  const { post, worker } = await shop(t);
  const [moved] = await post("/letters", { email: "moved@example.com" });
  const [smudged] = await post("/letters", { email: "smudged@example.com" });
  const conn = await worker();
  await step(conn, "finished", "LetterJob");
  assert.equal((await step(conn, "failed", "LetterJob")).body.error, "the address is not readable");
  await step(conn, "queued", "LetterJob");
  assert.deepEqual(phases(conn, moved), ["started", "finished"]);
  assert.deepEqual(phases(conn, smudged), ["started", "failed", "queued"]);
  await idle(conn);
});

test("a job is recorded once with an adapter of the application's own", async (t) => {
  const { web, post, worker } = await shop(t);
  const job = await post("/cards", { email: "ada@example.com" });
  const conn = await worker();
  await step(conn, "finished", "CardJob");
  assert.deepEqual([phases(web, job), phases(conn, job)], [["queued"], ["started", "finished"]]);
});

test("a job that the application queues as another comes due is queued", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  await post("/parcels", { hours: 1 });
  const conn = await worker();
  await advance(HOUR);
  await step(conn, "finished", "ParcelJob");
  const { body } = await step(conn, "finished", "ReminderJob");
  assert.deepEqual([...phases(conn, String(body.id))], ["queued", "started", "finished"]);
  assert.deepEqual([said(web), phases(conn, String(steps(web)[0]!.body.id))], [["queued ParcelJob"], ["started", "finished"]]);
});

test("a job can be found at the very time its record gives", async (t) => {
  const { web, post, worker, advance } = await shop(t);
  const conn = await worker();
  // As floats of seconds, this time and a quarter come to a little more.
  await advance(60_003);
  await post("/reminders/soon", { seconds: 0.25 });
  const due = dueIn(await step(web, "queued", "ReminderJob"));
  assert.ok(due === 60_253 || due === 60_254, String(due));
  await advance(due);
  await step(conn, "finished", "ReminderJob");
});

test("a job that Sidekiq puts back as it stops is queued again", async (t) => {
  const { post, worker } = await shop(t);
  const job = await post("/inventories");
  const conn = await worker();
  await step(conn, "started", "InventoryJob");
  process.kill(Number(conn.messages.find((m) => m.type === "hello")!["pid" as never]), "SIGTERM");
  assert.match(String((await step(conn, "failed", "InventoryJob")).body.error), /Shutdown/);
  assert.deepEqual(phases(conn, job), ["started", "queued", "failed"]);
  await step(await worker(), "started", "InventoryJob");
});

test("a job run at once, off any queue, is the request's own doing", async (t) => {
  const { web, post } = await shop(t);
  assert.equal(await post("/inline", { email: "ada@example.com" }), true);
  assert.deepEqual(said(web), []);
});

test("a job that Sidekiq runs in the web server's process is queued before it starts", async (t) => {
  const { web, post } = await shop(t, { EMBEDDED: "1" });
  const jobs: string[] = [];
  for (let n = 0; n < 30; n++) jobs.push(await post("/orders", { email: "ada@example.com" }));
  await step(web, "finished", "ReceiptJob", jobs.length - 1);
  await idle(web);
  for (const id of jobs) assert.deepEqual(phases(web, id), ["queued", "started", "finished"]);
});
