// The commands a service sends to Redis itself, through either of the two
// clients there are for Node.js, ioredis and node-redis: each is
// recorded in its request's trace and is work until it is answered, and a
// read that waits for something does so by the session's clock.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage, type WorkMessage } from "../src/daemon.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { remove } from "../src/postgres.ts";
import { command, findRedis, freePort, startRedis, type Redis } from "../src/redis.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const OTHER_ID = "0af7651916cd43dd8448eb211c80319c";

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

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000, skip }, fn);

interface Shop {
  conn: Connection;
  /** Asks for something, and waits for the answer. */
  post(path: string, body?: object): Promise<any>;
  /** Asks for it without waiting. */
  ask(path: string, body?: object, trace?: string): Promise<any>;
}

type File = "ioredis" | "node-redis";
/** A test of the shop on each client. */
const both = (name: string, fn: (t: TestContext, file: File) => Promise<void>) => {
  for (const file of ["ioredis", "node-redis"] as const) test(`${file}: ${name}`, (t) => fn(t, file));
};

async function shop(t: TestContext, file: File = "ioredis", clock: "virtual" | "real" = "virtual", more: Record<string, string> = {}): Promise<Shop> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const path = fileURLToPath(new URL(`../fixtures/redis/${file}.mjs`, import.meta.url));
  const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
  const env = { REDIS_URL: redis!.url(shops++), SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "shop", SPUL_SERVICE: "shop", ...more };
  const starting = Service.start(t, probe, env);
  const conn = await unlessFailed(starting, daemon.connection(0));
  await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome({ now_ms: START, seed: 7, clock });
  const service = await starting;
  t.after(() => {
    assert.deepEqual(conn.invalid, [], "every message matches the schema");
    assert.deepEqual(service.output.filter((line) => /Spul service probe|Error\b/.test(line)), [], "nothing went wrong unseen");
  });
  const ask = async (route: string, body: object = {}, trace = TRACE_ID) => {
    const answer = await service.send("POST", route, { traceparent: `00-${trace}-fa0a615d3301a694-01` }, JSON.stringify(body));
    return JSON.parse(answer.body);
  };
  let asked = 0;
  const post = async (route: string, body: object = {}) => {
    const nth = asked++;
    const answer = await ask(route, body);
    const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
    await conn.waitFor((m) => answered(m) && conn.messages.filter(answered).indexOf(m) === nth, `the answer to ${route}`);
    return answer;
  };
  return { conn, post, ask };
}

const queries = (conn: Connection) => conn.records().filter((r) => r.body.kind === "query");
const said = (conn: Connection) => queries(conn).map((r) => [r.body.statement, r.body.rows]);
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.some((it) => it.kind !== "timer") && w === conn.lastWork(), "an idle probe");

both("a command is recorded with its keys and never a value, in its request's trace", async (t, file) => {
  const { conn, post } = await shop(t, file);
  assert.deepEqual(await post("/carts", { cart: 1, items: { cup: 2, card: "4111" } }), { cup: "2", card: "4111" });
  const [set, all] = queries(conn);
  assert.deepEqual(set!.body, {
    kind: "query",
    database: new URL(redis!.url(0)).host,
    statement: "HSET cart:1",
    rows: 1,
    duration_ms: 0,
  });
  assert.equal(set!.origin.trace_id, TRACE_ID);
  assert.deepEqual([all!.body.statement, all!.body.rows], ["HGETALL cart:1", 4]);
  assert.equal(queries(conn).length, 2, "what the client asks for itself is not recorded");
  await idle(conn);
});

both("an answer of nothing has no values", async (t, file) => {
  const { conn, post } = await shop(t, file);
  for (let i = 0; i < 2; i++) assert.deepEqual(await post("/products", { product: "cup" }), { product: "cup", price: 7 });
  assert.deepEqual(said(conn), [["GET product:cup", 0], ["SET product:cup", 1], ["GET product:cup", 1]]);
});

both("a script goes by its name, however it is sent", async (t, file) => {
  const { conn, post } = await shop(t, file);
  const answers = [];
  for (let i = 0; i < 3; i++) answers.push(await post("/admit", { visitor: "ada" }));
  assert.deepEqual(answers, [1, 1, 0]);
  assert.deepEqual(said(conn), Array(3).fill(["EVALSHA admit visits:ada", 1]));
});

test("each command of a pipeline is recorded, but for one that fails", async (t) => {
  const { conn, post } = await shop(t);
  const [views, missing, error] = await post("/pipeline");
  assert.deepEqual([views, missing], [1, null]);
  assert.match(error, /WRONGTYPE/);
  assert.deepEqual(said(conn), [["INCR views", 1], ["GET missing", 0]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
  assert.match(await post("/wrong"), /not an integer/);
  assert.deepEqual(said(conn).slice(2), [["SET name", 1]]);
  await idle(conn);
});

test("each command of a transaction is recorded once it has happened", async (t) => {
  const { conn, post } = await shop(t);
  await post("/carts", { cart: 1, items: { cup: 2 } });
  assert.equal(await post("/checkout", { cart: 1 }), 1);
  assert.deepEqual(said(conn).slice(2), [["WATCH cart:1", 1], ["RPUSH orders", 1], ["DEL cart:1", 1]]);
  assert.equal(await post("/checkout/late", { cart: 1 }), null);
  assert.deepEqual(said(conn).slice(5), [["WATCH cart:1", 1], ["SET search:x", 1], ["HSET cart:1", 1]]);
  assert.deepEqual(await post("/buffers"), ["1"]);
  assert.deepEqual(said(conn).slice(8), [["LRANGE orders", 1]]);
  await idle(conn);
});

test("commands that ioredis gathers or prefixes are recorded as they are sent", async (t) => {
  const { conn, post } = await shop(t);
  assert.deepEqual(await post("/batched"), [null, null]);
  assert.deepEqual(await post("/search", { words: ["cup", "tea"] }), [null, null]);
  assert.equal(await post("/groups"), "OK");
  assert.deepEqual(said(conn), [["GET a", 0], ["GET b", 0], ["MGET search:cup search:tea", 2], ["XGROUP CREATE stream", 1]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
});

test("what BullMQ asks on the same connection is its own", async (t) => {
  const { conn, post } = await shop(t);
  await post("/mail");
  await post("/products", { product: "cup" });
  assert.deepEqual(said(conn), [["GET product:cup", 0], ["SET product:cup", 1]]);
  assert.deepEqual(conn.records().filter((r) => r.body.kind === "job").map((r) => r.body.phase), ["queued"]);
});

/** Has Redis answer nothing for a while. */
const pause = (ms: number) => command(Number(new URL(redis!.url(0)).port), `CLIENT PAUSE ${ms} ALL`);
const busyWith = (conn: Connection, statement: string) => conn.waitForWork((w) => w.items.some((it) => it.id === `Redis: ${statement}` && it.trace_id === TRACE_ID), statement);

both("a command is work until it is answered, and so is a transaction", async (t, file) => {
  const { conn, ask } = await shop(t, file);
  await pause(300);
  const cart = ask("/products", { product: "cup" });
  await busyWith(conn, "GET product:cup");
  await cart;
  await idle(conn);
  await ask("/carts", { cart: 1, items: { cup: 1 } });
  await pause(300);
  const left = ask("/checkout/now", { cart: 1 });
  await busyWith(conn, "EXEC");
  assert.equal(await left, 1);
  await idle(conn);
});

both("a time that is none is for Redis to refuse", async (t, file) => {
  const { conn, post } = await shop(t, file);
  assert.match(String(await post("/parcels/never")), /negative.*not a float/);
  assert.deepEqual(said(conn), []);
  await idle(conn);
});

both("a read that waits is not work, and gives up when the clock says so", async (t, file) => {
  const { conn, post, ask } = await shop(t, file);
  await post("/parcels/wait", { seconds: 5 });
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 5000 && !w.items.some((it) => it.kind !== "timer"), "a timer alone");
  await conn.command({ type: "clock.advance", to_ms: START + 4000 });
  assert.deepEqual(await post("/parcels/seen"), []);
  await conn.command({ type: "clock.advance", to_ms: START + 5000 });
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.statement === "BLPOP parcels", "the end of the read");
  assert.deepEqual(await post("/parcels/seen"), ["none"]);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0]]);

  const next = ask("/parcels/stream", { ms: 1500 });
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 6500, "the read's timer");
  await conn.command({ type: "clock.advance", to_ms: START + 6500 });
  assert.equal(await next, null);
  assert.deepEqual(said(conn).slice(1), [["XREAD scans", 0]]);
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
});

both("a read that waits ends with what comes, and its timer with it", async (t, file) => {
  const { conn, post, ask } = await shop(t, file);
  const next = ask("/parcels/next", { seconds: 5 });
  await conn.waitForWork((w) => w.next_due_ms === START + 5000, "the read's timer");
  assert.equal(await post("/parcels", { parcel: "p1" }), 1);
  assert.equal(await next, "p1");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === null && !w.items.length, "nothing more to wait for");
  assert.deepEqual(said(conn).sort(), [["BLPOP parcels", 2], ["RPUSH parcels", 1]]);
});

/** Moves the clock on, and waits for so many reads to be recorded in all. */
const until = async (conn: Connection, ms: number, reads: number) => {
  await conn.command({ type: "clock.advance", to_ms: START + ms });
  const read = (m: Message) => m.type === "record" && /^(X|B)/.test(String((m as RecordMessage).body.statement));
  if (reads) await conn.waitFor((m) => read(m) && conn.messages.filter(read).indexOf(m) === reads - 1, `${reads} reads`);
};

both("reads that wait on one connection wait one after the other", async (t, file) => {
  const { conn, post } = await shop(t, file);
  await post("/parcels/both");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 5000 && !w.items.some((it) => it.kind !== "timer"), "the first read's timer alone");
  await until(conn, 5000, 1);
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 8000 && !w.items.some((it) => it.kind !== "timer"), "the second's");
  await until(conn, 8000, 2);
  await idle(conn);
  assert.deepEqual(await post("/parcels/seen"), ["none", "none", 1]);
  assert.deepEqual(said(conn), [["BLPOP express", 0], ["BLPOP parcels", 0], ["INCR rounds", 1]]);

  await post("/parcels/batch");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 10_000, "the batch's first read");
  await until(conn, 10_000, 3);
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 11_000, "the batch's second read");
  await until(conn, 11_000, 4);
  await idle(conn);
  assert.deepEqual((await post("/parcels/seen")).slice(3), ["none", "OK", "none"]);
});

both("each command that waits has its time on the clock, but not in a transaction", async (t, file) => {
  const { conn, ask, post } = await shop(t, file);
  const all = ask("/parcels/each");
  for (let i = 1; i <= 5; i++) {
    await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + i * 1000, `read ${i}`);
    await until(conn, i * 1000, i + 1);
  }
  await all;
  assert.deepEqual(await post("/parcels/seen"), Array(5).fill("none"));
  assert.deepEqual(said(conn), [
    ["XGROUP CREATE scans", 1],
    ["BLPOP parcels", 0],
    ["XREADGROUP scans", 0],
    ["BZPOPMIN ranks", 0],
    ["BRPOP a b", 0],
    ["BLMOVE a b", 0],
    ["BLMPOP a b", 0],
  ]);
});

test("a client's own timeout is on the clock too", async (t) => {
  const { conn, ask, post } = await shop(t);
  const next = ask("/parcels/hasty", { seconds: 1 });
  await conn.waitForWork((w) => w.next_due_ms === START + 1000, "the read's timer");
  // Longer than the client gives a command.
  await new Promise((resolve) => setTimeout(resolve, 1700));
  await until(conn, 1000, 1);
  assert.equal(await next, null);

  const late = ask("/parcels/hasty", { seconds: 5 });
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 2500, "the client's timer");
  await until(conn, 2500, 0);
  assert.equal(await late, "Command timed out");
  // Redis is still at it, and gets to nothing else before that is over.
  const count = ask("/parcels/hasty/count");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 6000, "the read's own timer");
  await until(conn, 6000, 0);
  assert.equal(await count, 0);
  await idle(conn);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0], ["LLEN parcels", 1]]);
  assert.equal(await post("/parcels", { parcel: "p1" }), 1);
});

test("a transaction that was cut off is forgotten", async (t) => {
  const { conn, post } = await shop(t);
  assert.equal(await post("/checkout/cut"), null);
  assert.deepEqual(said(conn), [["GET cut", 0]]);
  await idle(conn);
});

both("a cluster's commands are recorded, and not how it finds its nodes", async (t, file) => {
  if ("missing" in found) return;
  const dir = mkdtempSync(join(tmpdir(), "spul-cluster-"));
  const cluster = await startRedis(found.program, {
    more: async () => ["--cluster-enabled", "yes", "--databases", "1", "--cluster-port", String(await freePort()), "--cluster-announce-ip", "127.0.0.1", "--cluster-config-file", join(dir, "nodes.conf")],
  });
  t.after(() => {
    cluster.stop();
    remove(dir);
  });
  const { port } = new URL(cluster.url(0));
  await command(Number(port), "CLUSTER ADDSLOTSRANGE 0 16383");
  while (!(await command(Number(port), "CLUSTER INFO")).includes("cluster_state:ok")) await new Promise((resolve) => setTimeout(resolve, 20));
  const { conn, post } = await shop(t, file, "virtual", { CLUSTER_URL: `redis://127.0.0.1:${port}` });
  assert.deepEqual(await post("/cluster"), [4, 2, "2"]);
  assert.deepEqual(said(conn), [["EVALSHA twice n", 1], ["GET n", 1], ["EVALSHA twice n", 1]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
});

both("on real time a read gives up by itself", async (t, file) => {
  const { conn, post } = await shop(t, file, "real");
  assert.equal(await post("/parcels/next", { seconds: 0.05 }), null);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0]]);
});

test("a subscription is not work", async (t) => {
  const { conn, post } = await shop(t);
  await post("/subscribe");
  assert.deepEqual(said(conn), [["SUBSCRIBE", 1]]);
  await idle(conn);
});

test("node-redis: each command sent together is recorded, but for one that fails", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  const [views, missing, error] = await post("/pipeline");
  assert.deepEqual([views, missing], [1, null]);
  assert.match(error, /WRONGTYPE/);
  assert.deepEqual(await post("/pipeline/one"), [2, null]);
  assert.match(await post("/pipeline/fails"), /WRONGTYPE/);
  assert.match(await post("/wrong"), /not an integer/);
  const once = [["INCR views", 1], ["GET missing", 0]];
  assert.deepEqual(said(conn), [...once, ...once, ["INCR views", 1], ["SET name", 1]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
  await idle(conn);
});

test("node-redis: each command of a transaction is recorded once it has happened", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  await post("/carts", { cart: 1, items: { cup: 2 } });
  assert.equal(await post("/checkout", { cart: 1 }), 1);
  assert.deepEqual(said(conn).slice(2), [["WATCH cart:1", 1], ["RPUSH orders", 1], ["DEL cart:1", 1]]);
  assert.equal(await post("/checkout/late", { cart: 1 }), "WatchError");
  assert.deepEqual(said(conn).slice(5), [["WATCH cart:1", 1], ["HSET cart:1", 1]]);
  assert.deepEqual(await post("/admit/two", { visitor: "bo" }), [1, 1]);
  assert.deepEqual(said(conn).slice(7), Array(2).fill(["EVALSHA admit visits:bo", 1]));
  await idle(conn);
});

test("node-redis: a command given as it is, or to a pool, is recorded without a value", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  assert.deepEqual(await post("/raw"), ["OK", 0]);
  assert.deepEqual(await post("/pool", { keys: ["a", "b"] }), [null, null]);
  assert.equal(await post("/groups"), "OK");
  assert.deepEqual(said(conn), [["SET k", 1], ["LCS", 1], ["GET a", 0], ["GET b", 0], ["XGROUP CREATE stream", 1]]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
});

test("node-redis: a subscription is not work", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  await post("/subscribe");
  assert.deepEqual(said(conn), []);
  await idle(conn);
});

test("node-redis: a client that tries again and again to connect is not work", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  await post("/cache");
  await idle(conn);
  const before = conn.messages.length;
  await new Promise((resolve) => setTimeout(resolve, 500));
  const since = conn.messages.slice(before).filter((m) => m.type === "work") as WorkMessage[];
  assert.deepEqual(since.flatMap((w) => w.items.filter((it) => it.kind !== "timer")), []);
  assert.ok((await post("/tries")) > 1);
});

test("node-redis: a client in a hurry waits by the clock as well", async (t) => {
  const { conn, ask } = await shop(t, "node-redis");
  const next = ask("/parcels/first", { seconds: 1 });
  await conn.waitForWork((w) => w.next_due_ms === START + 1000, "the read's timer");
  await until(conn, 1000, 1);
  assert.equal(await next, null);
  assert.deepEqual(said(conn), [["BLPOP parcels", 0]]);
});

test("node-redis: a read that is called off still holds its connection until its time", async (t) => {
  const { conn, ask, post } = await shop(t, "node-redis");
  assert.match(await post("/parcels/off", { seconds: 2 }), /^Abort/);
  const count = ask("/parcels/count");
  await conn.waitForWork((w) => w === conn.lastWork() && w.next_due_ms === START + 2000 && !w.items.some((it) => it.kind !== "timer" && it.kind !== "request"), "the read's timer");
  await until(conn, 2000, 0);
  assert.equal(await count, 0);
  await idle(conn);
  assert.deepEqual(said(conn), [["LLEN parcels", 1]]);
  assert.equal(conn.lastWork()!.next_due_ms, null);
});

test("node-redis: who may not end a read waits by Redis's own clock", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  assert.equal(await post("/parcels/guest", { seconds: 0.05 }), null);
  assert.deepEqual(said(conn), [["ACL SETUSER", 1], ["GET a", 0], ["BLPOP parcels", 0]]);
});

test("node-redis: only what a transaction did is recorded, whoever puts it together", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  assert.equal(await post("/mixed"), 2);
  assert.deepEqual(await post("/by-hand"), ["OK", null]);
  assert.deepEqual(said(conn), [["SET name", 1], ["SET a", 1], ["BLPOP", 0]]);
  await idle(conn);
});

test("node-redis: what the client and BullMQ ask for themselves is left out", async (t) => {
  const { conn, post } = await shop(t, "node-redis");
  await post("/pings");
  assert.equal(await post("/mail/last"), null);
  assert.deepEqual(said(conn), []);
});

test("node-redis: who waits for a pool's client is recorded in a trace of their own", async (t) => {
  const { conn, ask } = await shop(t, "node-redis");
  await pause(200);
  const first = ask("/pool", { keys: ["a"] });
  await busyWith(conn, "GET a");
  await Promise.all([first, ask("/pool", { keys: ["b"] }, OTHER_ID)]);
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.statement === "GET b", "the second's");
  assert.deepEqual(queries(conn).map((r) => [r.body.statement, r.origin.trace_id]), [["GET a", TRACE_ID], ["GET b", OTHER_ID]]);
});
