// Jobs sent and run through Celery, with Redis as its broker, by a web server
// and a worker of one service that know nothing of Spul: each is recorded and
// is work as a job the application reports would be.
//
// Celery does not support Windows, so none of this runs there.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { pythonAiohttp, type ProbeUnderTest } from "../src/probes.ts";
import { command, findRedis, startRedis, type Redis } from "../src/redis.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const TRACEPARENT = `00-${TRACE_ID}-fa0a615d3301a694-01`;

const found = findRedis();
const missing = "missing" in found && process.env["SPUL_REQUIRE_REDIS"] !== "1" ? found.missing : false;
const skip = process.platform === "win32" ? "Celery does not support Windows" : missing;
let redis: Redis | undefined;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  redis = await startRedis(found.program);
});
after(() => redis?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 30_000, skip }, fn);

/** A worker's own process, and the one it runs tasks in, which is the same for some of its pools. */
interface Worker {
  main: Connection;
  child: Connection;
  /** Moves the clock of both, the worker's own first unless told otherwise. */
  advance(ms: number, first?: "main" | "child"): Promise<void>;
  /** Welcomes the next process that it runs tasks in. */
  join(): Promise<Connection>;
}

interface Shop {
  web: Connection;
  post(path: string, body?: object, trace?: boolean): Promise<any>;
  worker(options?: string): Promise<Worker>;
  /** Starts `celery beat`, which keeps its schedule in this file. */
  beat(file: string): Promise<Connection>;
}

async function shop(t: TestContext): Promise<Shop> {
  const url = redis!.url(shops++);
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  let parts = 0;
  const connected = async (): Promise<Connection> => {
    const conn = await daemon.connection(parts++);
    await conn.waitFor((m) => m.type === "hello", "hello");
    conn.welcome({ now_ms: START, seed: 7 });
    t.after(() => assert.deepEqual(conn.invalid, [], "every message matches the schema"));
    return conn;
  };
  const fixtures = fileURLToPath(new URL("../fixtures/celery/", import.meta.url));
  const start = (file: string, env: Record<string, string> = {}, args = [join(fixtures, file)]) => {
    const probe: ProbeUnderTest = { ...pythonAiohttp, start: [pythonAiohttp.start[0]!, ...args] };
    const starting = Service.start(t, probe, { REDIS_URL: url, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: file, SPUL_SERVICE: "shop", ...env });
    t.after(async () => {
      const { output } = await starting;
      assert.deepEqual(output.filter((line) => /Spul service probe|Error in timer/.test(line)), [], "nothing went wrong unseen");
    });
    return starting;
  };
  const starting = start("web.py");
  const web = await unlessFailed(starting, connected());
  const service = await starting;
  return {
    web,
    async post(path, body = {}, trace = true) {
      const answer = await service.post(path, JSON.stringify(body), trace ? { traceparent: TRACEPARENT } : {});
      assert.equal(answer.status, 200, answer.body);
      return JSON.parse(answer.body);
    },
    async beat(file) {
      const starting = start("beat", {}, ["-m", "celery", "--workdir", fixtures, "-A", "shop", "beat", "--loglevel=WARNING", "--pidfile=", `--schedule=${file}`]);
      const conn = await unlessFailed(starting, connected());
      await starting;
      return conn;
    },
    async worker(options = "--concurrency=1") {
      const starting = start("worker.py", { WORKER_OPTIONS: options });
      const main = await unlessFailed(starting, connected());
      const child = /solo|threads/.test(options) ? main : await unlessFailed(starting, connected());
      await starting;
      return {
        main,
        child,
        join: connected,
        async advance(ms, first = "main") {
          const both = first === "main" ? [main, child] : [child, main];
          for (const conn of new Set(both)) await conn.command({ type: "clock.advance", to_ms: START + ms });
        },
      };
    },
  };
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
/** Beat sleeps. What it sent waits for a worker, as far as its own process knows. */
const asleep = (conn: Connection) => conn.waitForWork((w) => !w.items.some((i) => i.id === "celery beat") && w === conn.lastWork(), "beat to sleep");
const dueIn = (r: RecordMessage) => Number(r.body.due_ms) - START;

for (const pool of ["prefork", "solo", "threads"]) {
  test(`a task is queued in its request's trace, and runs in it (${pool})`, async (t) => {
    const { web, post, worker } = await shop(t);
    const { job } = await post("/orders", { email: "ada@example.com" });
    const queued = await step(web, "queued", "mail.receipt");
    assert.deepEqual(queued.body, { kind: "job", phase: "queued", queue: "mail", job: "mail.receipt", id: job });
    assert.equal(queued.origin.trace_id, TRACE_ID);
    const { items } = await web.waitForWork((w) => w.items.length === 1 && w === web.lastWork(), "the job alone to wait");
    assert.deepEqual(items, [{ kind: "job", id: `mail ${job}`, detail: "mail.receipt", queued: true, trace_id: TRACE_ID }]);

    const { main, child } = await worker(`--pool=${pool} --concurrency=1`);
    const finished = await step(child, "finished", "mail.receipt");
    assert.deepEqual([finished.body.queue, finished.body.id, finished.origin.trace_id], ["mail", job, TRACE_ID]);
    assert.deepEqual(said(child), ["started mail.receipt", "finished mail.receipt"]);
    for (const conn of [main, child]) {
      await idle(conn);
      assert.equal(conn.lastWork()!.next_due_ms, null, "Celery's own timers are not reported");
      assert.deepEqual(conn.records().filter((r) => r.body.kind !== "job"), [], "nor is what it does to find tasks");
      assert.deepEqual(conn.messages.filter((m) => m.type === "escaped"), []);
    }
    const result = await post("/result", { job });
    assert.deepEqual(result, { sent: "ada@example.com", at: START / 1000, headers: [] }, "the task sees nothing of the probe's");
  });

  test(`a task for later runs once the clock reaches it, and not before (${pool})`, async (t) => {
    const { web, post, worker } = await shop(t);
    const { job } = await post("/reminders", { email: "ada@example.com", hours: 2 });
    assert.equal(dueIn(await step(web, "queued", "mail.receipt")), 2 * HOUR);
    await idle(web);
    const { main, child, advance } = await worker(`--pool=${pool} --concurrency=1`);
    await post("/chain");
    await step(child, "finished", "orders.pick", 1);
    await advance(2 * HOUR - 1);
    assert.deepEqual(said(child).filter((it) => /receipt/.test(it)), []);
    await idle(main);
    assert.equal(main.lastWork()!.next_due_ms, null);
    const before = Date.now();
    await advance(2 * HOUR);
    assert.equal((await step(child, "finished", "mail.receipt")).origin.trace_id, TRACE_ID);
    assert.ok(Date.now() - before < 1_000, "at once");
    await web.command({ type: "clock.advance", to_ms: START + 2 * HOUR });
    assert.equal((await post("/result", { job })).at, START / 1000 + 7200, "and its own process has the time");
  });
}

test("a task is work before a worker can have it, however late it is said to be queued", async (t) => {
  const { web, post, worker } = await shop(t);
  const { child } = await worker();
  const answer = post("/orders", { email: "audited@example.com" });
  const started = await step(child, "started", "mail.receipt");
  const waits = web.lastWork()!.items.find((i) => i.kind === "job");
  assert.deepEqual([waits?.id, waits?.queued, waits?.trace_id], [`mail ${started.body.id}`, true, TRACE_ID]);
  assert.deepEqual(said(web), []);
  await post("/noted");
  await answer;
  assert.deepEqual(said(web), ["queued mail.receipt"]);
  assert.equal(web.lastWork()!.items.filter((i) => i.kind === "job").length, 1, "it waits once");
});

test("a task that the broker does not take is not waited for", async (t) => {
  const { web, post } = await shop(t);
  assert.deepEqual(await post("/orders/lost"), { lost: true });
  await idle(web);
  assert.deepEqual(said(web), []);
});

test("a task that fails says why, and one tried again is queued for when it is due", async (t) => {
  const { post, worker } = await shop(t);
  const { child, main, advance } = await worker();
  await post("/orders", { email: "bounces@example.com" });
  assert.equal((await step(child, "failed", "mail.receipt")).body.error, "the mailbox does not exist");

  const { job } = await post("/orders", { email: "full@example.com" });
  const failed = await step(child, "failed", "mail.receipt", 1);
  const again = await step(child, "queued", "mail.receipt");
  assert.deepEqual([failed.body.error, failed.body.id], ["the mailbox is full", job]);
  assert.deepEqual([again.body.id, again.body.queue, dueIn(again), again.origin.trace_id], [job, "mail", 10 * MINUTE, TRACE_ID]);
  assert.ok(child.records().indexOf(failed) < child.records().indexOf(again), "the run is over before the next is queued");
  for (const conn of [main, child]) await idle(conn);
  assert.equal(said(child).filter((it) => /started/.test(it)).length, 2);
  await advance(10 * MINUTE);
  await step(child, "failed", "mail.receipt", 2);
  await idle(child);
  assert.deepEqual(said(child).slice(-2), ["started mail.receipt", "failed mail.receipt"], "it has no more tries");
});

test("retries that back off fall due one after the other, whichever process hears of the time first", async (t) => {
  const { post, worker } = await shop(t);
  const { child, advance } = await worker();
  await post("/flaky");
  let at = 0;
  for (const [n, wait] of [1, 2].entries()) {
    const again = await step(child, "queued", "mail.flaky", n);
    // From when the last try ran, so its own process had the time by then.
    assert.equal(dueIn(again), at + wait * MINUTE);
    at = dueIn(again);
    await idle(child);
    await advance(at, n ? "child" : "main");
  }
  await step(child, "failed", "mail.flaky", 2);
});

test("a task that is revoked or expires before it starts is cancelled", async (t) => {
  const { web, post, worker } = await shop(t);
  const { main, child, advance } = await worker();
  const { job } = await post("/reminders", { email: "ada@example.com", hours: 2 });
  const expired = await post("/orders/until", { email: "bo@example.com", hours: 2 });
  const runs = await post("/reminders", { email: "cy@example.com", hours: 2 });
  await step(web, "queued", "mail.receipt", 2);
  // The clock moves as soon as the web server has asked for it.
  await post("/revoke", { job });
  await advance(2 * HOUR);
  const cancelled = [await step(main, "cancelled", "mail.receipt"), await step(main, "cancelled", "mail.receipt", 1)];
  assert.deepEqual(cancelled.map((r) => [r.body.id, r.body.queue, r.origin.trace_id]).sort(), [job, expired.job].map((id) => [id, "mail", TRACE_ID]).sort());
  assert.equal((await step(child, "finished", "mail.receipt")).body.id, runs.job);
  assert.deepEqual(said(child), ["started mail.receipt", "finished mail.receipt"]);
});

test("the tasks of a group, a chain and a task that hands over run in the same trace", async (t) => {
  const { post, worker } = await shop(t);
  const { child } = await worker();
  await post("/packages", { parts: ["one", "two"] });
  await step(child, "finished", "orders.pack");
  await post("/chain");
  await step(child, "finished", "orders.pick", 3);
  await post("/nested");
  await step(child, "finished", "mail.receipt");
  const { job } = await post("/handed");
  await step(child, "finished", "orders.pick", 4);
  await idle(child);
  assert.deepEqual([...new Set(steps(child).map((r) => r.origin.trace_id))], [TRACE_ID]);
  // It hands its own id on, so its record ends before that is queued again.
  assert.deepEqual(steps(child).filter((r) => r.body.id === job).map((r) => `${r.body.phase} ${r.body.job}`), [
    "started orders.handed", "finished orders.handed", "queued orders.pick", "started orders.pick", "finished orders.pick",
  ]);
});

test("a task whose process is ended has failed", async (t) => {
  const { post, worker } = await shop(t);
  const { main, child } = await worker();
  const { job } = await post("/films", { seconds: 30 });
  await step(child, "started", "orders.film");
  await post("/revoke", { job, terminate: true });
  const failed = await step(main, "failed", "orders.film");
  assert.deepEqual([failed.body.id, failed.body.error, failed.origin.trace_id], [job, "terminated", TRACE_ID]);
  assert.deepEqual([...said(main), ...said(child)], ["failed orders.film", "started orders.film"], "once");
});

test("a task that runs longer than it may has failed", async (t) => {
  const { post, worker } = await shop(t);
  const { main, child } = await worker();
  await post("/films", { seconds: 30, options: { time_limit: 1 } });
  await step(child, "started", "orders.film");
  assert.equal((await step(main, "failed", "orders.film")).body.error, "TimeLimitExceeded(1)");
  assert.deepEqual([...said(main), ...said(child)], ["failed orders.film", "started orders.film"], "once");
});

test("a task that takes its process with it has failed, and is queued again if it is to be", async (t) => {
  const { post, worker } = await shop(t);
  const { main, child, join } = await worker();
  const { job } = await post("/crash", { times: 1 });
  const second = await join();
  await step(second, "finished", "orders.crash");
  assert.deepEqual([said(child), said(main), said(second)], [
    ["started orders.crash"],
    ["failed orders.crash", "queued orders.crash"],
    ["started orders.crash", "finished orders.crash"],
  ]);
  const failed = await step(main, "failed", "orders.crash");
  assert.match(String(failed.body.error), /SIGKILL/);
  assert.equal(failed.body.id, job);
});

test("a task held for later runs once, though the worker lost its broker meanwhile", async (t) => {
  const { web, post, worker } = await shop(t);
  const { child, advance } = await worker();
  const { job } = await post("/reminders", { email: "ada@example.com", hours: 2 });
  await step(web, "queued", "mail.receipt");
  for (let times = 0; times < 2; times++) {
    while (!(await post("/scheduled")).includes(job));
    await command(Number(new URL(redis!.url(0)).port), "CLIENT KILL TYPE normal");
  }
  while (!(await post("/scheduled")).includes(job));
  assert.deepEqual(await post("/scheduled"), [job], "held once");
  await advance(2 * HOUR);
  await step(child, "finished", "mail.receipt");
  await post("/orders", { email: "bo@example.com" });
  await step(child, "finished", "mail.receipt", 1);
  assert.equal(said(child).length, 4);
});

test("a wait for a lock in Redis is one for the clock", async (t) => {
  const { web, post } = await shop(t);
  const answer = post("/reports");
  await web.waitForWork((w) => w.next_due_ms === START + 1_000, "the next look at the lock");
  await web.command({ type: "clock.advance", to_ms: START + MINUTE });
  assert.equal(await answer, false);
});

test("a task that the worker does not know is cancelled", async (t) => {
  const { post, worker } = await shop(t);
  const { main } = await worker();
  const { job } = await post("/unknown");
  assert.equal((await step(main, "cancelled", "orders.nobody")).body.id, job);
});

/** The clock starts at midnight UTC, which is one in the morning at the shop. */
test("a task of beat's schedule is sent when the clock gets to its time, whatever an earlier run left", async (t) => {
  const dir = await mkdtemp(join(tmpdir(), "spul-beat-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (let run = 0; run < 2; run++) {
    const { worker, beat } = await shop(t);
    const { child } = await worker();
    const conn = await beat(join(dir, "schedule"));
    const move = (ms: number) => conn.command({ type: "clock.advance", to_ms: START + ms });
    const first = conn.messages.find((m) => m.type === "work") as any;
    assert.deepEqual(first.items, [{ kind: "other", id: "celery beat" }], "it is work from the start");
    await asleep(conn);
    assert.equal(conn.lastWork()!.next_due_ms, null, "it is no reason to move the clock");
    for (const early of [1, 0.3]) {
      await move(15 * MINUTE - early);
      await asleep(conn);
    }
    assert.deepEqual(said(conn), []);
    for (let n = 0; n < 2; n++) {
      const at = conn.messages.length;
      await move((n + 1) * 15 * MINUTE);
      const reply = conn.messages.findIndex((m, i) => i >= at && m.type === "reply");
      const told = conn.messages.slice(at, reply).filter((m) => m.type === "work");
      const items: { id: string }[] = (told.at(0) as any)?.items ?? [];
      assert.ok(items.some((i) => i.id === "celery beat"), "it is work before the move is over");
      const queued = await step(conn, "queued", "orders.pack", n);
      assert.equal(queued.origin.trace_id, undefined, "nobody asked for it");
      await asleep(conn);
    }
    await step(child, "finished", "orders.pack", 1);
    assert.deepEqual(said(conn), ["queued orders.pack", "queued orders.pack"]);
    // Past four at night at the shop, and many quarters of an hour: each is sent once.
    await move(3 * HOUR);
    await step(conn, "queued", "orders.pick");
    await step(conn, "queued", "orders.pack", 2);
    await asleep(conn);
    await move(26 * HOUR);
    await asleep(conn);
    await move(27 * HOUR);
    await step(conn, "queued", "orders.pick", 1);
    await asleep(conn);
    assert.deepEqual(said(conn).filter((it) => /pick/.test(it)).length, 2);
    assert.deepEqual(conn.records().filter((r) => r.body.kind !== "job"), []);
  }
});

test("a worker can run beat itself", async (t) => {
  const { worker } = await shop(t);
  const dir = await mkdtemp(join(tmpdir(), "spul-beat-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const { child, join: next } = await worker(`--concurrency=1 --beat --schedule=${join(dir, "schedule")}`);
  const other = await next();
  const conns = [child, other];
  const works = (conn: Connection) => conn.waitForWork((w) => w.items.some((i) => i.id === "celery beat"), "beat to start");
  await asleep(await Promise.any(conns.map((conn) => works(conn).then(() => conn))));
  for (const conn of conns) await conn.command({ type: "clock.advance", to_ms: START + 15 * MINUTE });
  const beat = await Promise.any(conns.map((conn) => step(conn, "queued", "orders.pack").then(() => conn)));
  const tasks = conns.find((conn) => conn !== beat)!;
  await step(tasks, "finished", "orders.pack");
  await asleep(beat);
});

test("a task that is run where it is called is no job", async (t) => {
  const { web, post } = await shop(t);
  await post("/now");
  await idle(web);
  assert.deepEqual(said(web), []);
});
