// The cart service's job queue: jobs live in Postgres, are enqueued in the
// transaction that makes them due, and run once each.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import pg from "pg";
import type { Job } from "../../../probe/node/src/index.ts";
import { Queue } from "../cart/src/queue.ts";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

let server: Postgres | undefined;
let pool: pg.Pool;

before(() => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  return startPostgres(found.bin).then((started) => {
    server = started;
    server.createDatabase("cart");
    pool = new pg.Pool({ connectionString: server.url("cart") });
  });
});

after(async () => {
  await pool?.end();
  server?.stop();
});

beforeEach(async () => {
  if (!skip) await pool.query("TRUNCATE jobs");
});

const NOW = new Date("2026-01-01T09:00:00Z");

/** A queue whose one kind of job records what it ran, and fails while
 * `failing` holds. `reported` lists what it told the service probe about
 * its jobs, as `<step> <queue> <kind> <id>`, with the handler's own steps
 * in between. */
function queue(failing: () => boolean = () => false): { queue: Queue; ran: unknown[]; reported: string[] } {
  const ran: unknown[] = [];
  const reported: string[] = [];
  const report = (name: string, kind: string, id: string): Job => ({
    queued() {
      reported.push(`queued ${name} ${kind} ${id}`);
    },
    cancelled() {
      reported.push(`cancelled ${name} ${kind} ${id}`);
    },
    async run<T>(fn: () => T | Promise<T>): Promise<T> {
      reported.push(`started ${name} ${kind} ${id}`);
      try {
        const result = await fn();
        reported.push(`finished ${name} ${kind} ${id}`);
        return result;
      } catch (error) {
        reported.push(`failed ${name} ${kind} ${id}: ${(error as Error).message}`);
        throw error;
      }
    },
  });
  const q = new Queue(pool, {
    "say-hello": async (payload) => {
      reported.push("handler");
      if (failing()) throw new Error("the mail provider said 503");
      ran.push(payload);
    },
  }, () => NOW, report);
  return { queue: q, ran, reported };
}

async function ids(): Promise<string[]> {
  const { rows } = await pool.query("SELECT id FROM jobs ORDER BY id");
  return rows.map((r: { id: unknown }) => String(r.id));
}

async function statuses(): Promise<{ status: string; attempts: number; last_error: string | null }[]> {
  const { rows } = await pool.query("SELECT status, attempts, last_error FROM jobs ORDER BY id");
  return rows;
}

test("a job enqueued in a committed transaction runs once", { skip }, async () => {
  const { queue: q, ran } = queue();
  const client = await pool.connect();
  await client.query("BEGIN");
  await q.enqueue(client, "say-hello", { to: "sam" });
  await client.query("COMMIT");
  client.release();
  await q.drain();
  await q.drain();
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 1, last_error: null }]);
});

test("a job enqueued in a rolled-back transaction never runs", { skip }, async () => {
  const { queue: q, ran } = queue();
  const client = await pool.connect();
  await client.query("BEGIN");
  await q.enqueue(client, "say-hello", { to: "sam" });
  await client.query("ROLLBACK");
  client.release();
  await q.drain();
  assert.deepEqual(ran, []);
  assert.deepEqual(await statuses(), []);
});

test("a failed job waits for the retry, then runs", { skip }, async () => {
  let failing = true;
  const { queue: q, ran } = queue(() => failing);
  await q.enqueue(pool, "say-hello", { to: "sam" });
  await q.drain();
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: 1, last_error: "the mail provider said 503" }]);
  await q.drain();
  assert.deepEqual(ran, [], "a failed job is not retried until the retry runs");
  failing = false;
  assert.equal(await q.retryFailed(), 1);
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 2, last_error: null }]);
});

test("a job that has failed its last attempt stays failed", { skip }, async () => {
  const { queue: q } = queue(() => true);
  await q.enqueue(pool, "say-hello", { to: "sam" });
  await q.drain();
  for (let i = 1; i < Queue.MAX_ATTEMPTS; i++) await q.retryFailed();
  assert.equal(await q.retryFailed(), 0);
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: Queue.MAX_ATTEMPTS, last_error: "the mail provider said 503" }]);
});

test("a job of a kind nothing handles fails with that reason", { skip }, async () => {
  const { queue: q } = queue();
  await q.enqueue(pool, "say-goodbye", {});
  await q.drain();
  assert.deepEqual(await statuses(), [{ status: "failed", attempts: 1, last_error: "no handler for say-goodbye jobs" }]);
});

test("jobs left running by a crash are queued again on start", { skip }, async () => {
  await pool.query(
    "INSERT INTO jobs (kind, payload, status, attempts, created_at, updated_at) VALUES ('say-hello', '{\"to\":\"sam\"}', 'running', 1, $1, $1)",
    [NOW],
  );
  const { queue: q, ran } = queue();
  await q.recover();
  await q.kick();
  assert.deepEqual(ran, [{ to: "sam" }]);
  assert.deepEqual(await statuses(), [{ status: "done", attempts: 2, last_error: null }]);
});

test("kicks while a drain runs are folded into it", { skip }, async () => {
  const { queue: q, ran } = queue();
  await q.enqueue(pool, "say-hello", { n: 1 });
  const first = q.kick();
  await q.enqueue(pool, "say-hello", { n: 2 });
  const second = q.kick();
  await Promise.all([first, second]);
  assert.deepEqual(ran, [{ n: 1 }, { n: 2 }]);
});

test("a job is reported to the service probe once its transaction commits, and runs as that job", { skip }, async () => {
  const { queue: q, reported } = queue();
  const client = await pool.connect();
  await client.query("BEGIN");
  const job = await q.enqueue(client, "say-hello", { to: "sam" });
  assert.deepEqual(reported, [], "nothing is queued until the transaction commits");
  await client.query("COMMIT");
  client.release();
  const [id] = await ids();
  assert.deepEqual(job, { kind: "say-hello", id });
  q.queued(job);
  await q.drain();
  assert.deepEqual(reported, [
    `queued jobs say-hello ${id}`,
    `started jobs say-hello ${id}`,
    "handler",
    `finished jobs say-hello ${id}`,
  ]);
});

test("a failed job is reported failed, and queued again by the retry", { skip }, async () => {
  let failing = true;
  const { queue: q, reported } = queue(() => failing);
  await q.enqueue(pool, "say-hello", { to: "sam" });
  const [id] = await ids();
  await q.drain();
  assert.deepEqual(reported, [
    `started jobs say-hello ${id}`,
    "handler",
    `failed jobs say-hello ${id}: the mail provider said 503`,
  ]);
  failing = false;
  reported.length = 0;
  await q.retryFailed();
  assert.deepEqual(reported, [
    `queued jobs say-hello ${id}`,
    `started jobs say-hello ${id}`,
    "handler",
    `finished jobs say-hello ${id}`,
  ]);
});

test("a job of a kind nothing handles is reported failed", { skip }, async () => {
  const { queue: q, reported } = queue();
  await q.enqueue(pool, "say-goodbye", {});
  const [id] = await ids();
  await q.drain();
  assert.deepEqual(reported, [`started jobs say-goodbye ${id}`, `failed jobs say-goodbye ${id}: no handler for say-goodbye jobs`]);
});

test("jobs a crash left running are reported queued again on start", { skip }, async () => {
  await pool.query(
    "INSERT INTO jobs (kind, payload, status, attempts, created_at, updated_at) VALUES ('say-hello', '{}', 'running', 1, $1, $1)",
    [NOW],
  );
  const [id] = await ids();
  const { queue: q, reported } = queue();
  await q.recover();
  await q.kick();
  assert.deepEqual(reported.slice(0, 2), [`queued jobs say-hello ${id}`, `started jobs say-hello ${id}`]);
});

test("jobs still queued at start, as a crash after their commit leaves them, are reported queued", { skip }, async () => {
  await pool.query(
    "INSERT INTO jobs (kind, payload, status, attempts, created_at, updated_at) VALUES ('say-hello', '{}', 'queued', 0, $1, $1)",
    [NOW],
  );
  const [id] = await ids();
  const { queue: q, reported } = queue();
  await q.recover();
  await q.kick();
  assert.deepEqual(reported.slice(0, 2), [`queued jobs say-hello ${id}`, `started jobs say-hello ${id}`]);
});
