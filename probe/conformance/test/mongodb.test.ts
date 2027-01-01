// The commands a service sends to MongoDB through its driver, or through
// Mongoose: each is recorded in its request's trace and is work until it is
// answered, and the driver's own timers are none of the session's clock.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { findMongodb, startMongodb, type Mongodb } from "../src/mongodb.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = 946684800000;
const HOUR = 3_600_000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const OTHER_ID = "0af7651916cd43dd8448eb211c80319c";

const found = findMongodb();
const skip = "missing" in found && process.env["SPUL_REQUIRE_MONGODB"] !== "1" ? found.missing : false;
let mongodb: Mongodb;
let shops = 0;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  mongodb = await startMongodb(found.program);
});
after(() => mongodb?.stop());

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 30_000, skip }, fn);

interface Shop {
  conn: Connection;
  /** Asks for something, and waits until the probe has said all about it. */
  post(path: string, body?: object): Promise<any>;
  /** Asks for it without waiting. */
  ask(path: string, body?: object, trace?: string): Promise<any>;
}

async function shop(t: TestContext, more: Record<string, string> = {}, seed = 7): Promise<Shop> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const path = fileURLToPath(new URL("../fixtures/mongodb/shop.mjs", import.meta.url));
  const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
  const env = { MONGODB_URI: mongodb.url(`shop${shops++}`), SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "shop", SPUL_SERVICE: "shop", ...more };
  const starting = Service.start(t, probe, env);
  const conn = await unlessFailed(starting, daemon.connection(0));
  await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome({ now_ms: START, seed, clock: "virtual" });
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
const idle = (conn: Connection) => conn.waitForWork((w) => w === conn.lastWork() && !w.items.some((it) => it.kind !== "timer"), "an idle probe");

test("a command is recorded with its collection and its filter's fields, in its request's trace", async (t) => {
  const { conn, post } = await shop(t);
  await post("/orders", { customer: "ada" });
  assert.equal(await post("/find", { filter: { customer: "ada", total: { $gt: 1 } } }), 1);
  const [insert, find, ...more] = queries(conn);
  assert.deepEqual(insert!.body, { kind: "query", database: mongodb.address, statement: "insert orders", rows: 1, duration_ms: 0 });
  assert.equal(insert!.origin.trace_id, TRACE_ID);
  assert.deepEqual([find!.body.statement, find!.body.rows], ["find orders {customer, total}", 1]);
  assert.deepEqual(more, [], "what the driver asks for itself is not recorded");
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
});

test("a filter goes by the fields it names, however deep", async (t) => {
  const { conn, post } = await shop(t);
  const filters: Array<[object, string]> = [
    [{}, ""],
    [{ $or: [{ a: 1 }, { "b.c": 2, a: 3 }], d: 1 }, " {a, b.c, d}"],
    [{ $and: [{ $nor: [{ a: 1 }] }], $expr: { $eq: ["$x", 1] } }, " {a}"],
    [{ lines: { $elemMatch: { sku: "cup", $or: [{ n: 1 }] } } }, " {lines.sku, lines.n}"],
    [{ lines: { $not: { $elemMatch: { sku: "cup" } } }, tags: { $elemMatch: { $gt: 1 } } }, " {lines.sku, tags}"],
    [{ lines: { $all: [{ $elemMatch: { sku: "cup" } }, { $elemMatch: { n: 1 } }] } }, " {lines.sku, lines.n}"],
    [{ address: { city: "Bath" } }, " {address}"],
  ];
  for (const [filter] of filters) await post("/find", { filter });
  assert.deepEqual(said(conn), filters.map(([, fields]) => [`find orders${fields}`, 0]));
});

test("reads have as many rows as came", async (t) => {
  const { conn, post } = await shop(t);
  for (const customer of ["ada", "bo", "ada"]) await post("/orders", { customer });
  assert.deepEqual(await post("/reads"), [3, 3, ["ada", "bo"], 1]);
  assert.equal(await post("/find", { filter: {}, options: { batchSize: 2 } }), 3);
  assert.deepEqual(said(conn).slice(3), [
    ["aggregate orders [$match {total}, $group]", 1],
    ["count orders", 1],
    ["distinct orders {total}", 2],
    ["aggregate orders [$match {customer}, $group, $sort]", 1],
    ["find orders", 2],
    ["getMore orders", 1],
  ]);
});

test("writes have as many rows as they were about", async (t) => {
  const { conn, post } = await shop(t);
  await post("/writes");
  assert.deepEqual(said(conn), [
    ["insert orders", 2],
    ["update orders {_id}", 2],
    ["update orders {_id}", 1],
    ["findAndModify orders {_id}", 0],
    ["findAndModify orders {_id}", 1],
    ["update orders {_id, status}", 2],
    ["delete orders {_id}", 2],
  ]);
  await post("/unheard");
  assert.deepEqual(said(conn).at(-1), ["insert orders", 0]);
  await idle(conn);
});

test("a write on several collections names each once", async (t) => {
  const { version } = await mongodb.admin({ buildInfo: 1 });
  if (Number(String(version).split(".")[0]) < 8) return t.skip("MongoDB has it from version 8");
  const { conn, post } = await shop(t);
  await post("/bulk");
  assert.deepEqual(said(conn), [["bulkWrite orders, lines", 3]]);
});

test("what MongoDB refuses is not recorded, but for what it did of it", async (t) => {
  const { conn, post } = await shop(t);
  assert.deepEqual(await post("/fails"), [11000, 2, 11000]);
  assert.deepEqual(said(conn), [["insert orders", 1], ["insert orders", 1]]);
  await idle(conn);
});

test("a transaction's end is a command of its own", async (t) => {
  const { conn, post } = await shop(t);
  assert.equal(await post("/pay", { stop: true }), 0);
  assert.equal(await post("/pay"), 1);
  const paid = (end: string) => [["insert orders", 1], ["insert lines", 1], [end, 0], ["aggregate orders [$match, $group]", end === "commitTransaction" ? 1 : 0]];
  assert.deepEqual(said(conn), [...paid("abortTransaction"), ...paid("commitTransaction")]);
  await idle(conn);
});

/** Has MongoDB take so long to answer each `find`. */
const slow = (t: TestContext, ms: number) => {
  t.after(() => mongodb.admin({ configureFailPoint: "failCommand", mode: "off" }));
  return mongodb.admin({ configureFailPoint: "failCommand", mode: "alwaysOn", data: { failCommands: ["find"], blockConnection: true, blockTimeMS: ms } });
};
const busyWith = (conn: Connection, id: string, trace = TRACE_ID) => conn.waitForWork((w) => w.items.some((it) => it.id === `MongoDB: ${id}` && it.trace_id === trace), id);

test("a command is work until it is answered, and so is waiting for a connection", async (t) => {
  const { conn, ask } = await shop(t);
  await slow(t, 300);
  const first = ask("/narrow", { n: 1 });
  await busyWith(conn, "find c1 {n}");
  const second = ask("/narrow", { n: 2 }, OTHER_ID);
  await busyWith(conn, "a connection", OTHER_ID);
  await busyWith(conn, "find c2 {n}", OTHER_ID);
  await Promise.all([first, second]);
  await idle(conn);
  assert.deepEqual(queries(conn).map((r) => [r.body.statement, r.origin.trace_id]), [["find c1 {n}", TRACE_ID], ["find c2 {n}", OTHER_ID]]);
});

test("who gives up, or closes the client, leaves no work behind", async (t) => {
  const { conn, post } = await shop(t);
  await slow(t, 200);
  assert.equal(await post("/gives-up"), "AbortError");
  await idle(conn);
  await post("/closes");
  await idle(conn);
});

test("a client that cannot connect fails as unheard as ever", async (t) => {
  const { conn, post } = await shop(t);
  await post("/nowhere");
  await idle(conn);
  assert.deepEqual(await post("/unhandled"), ["MongoServerSelectionError"]);
});

test("a transaction that is tried again is work in between", async (t) => {
  const { conn, post } = await shop(t);
  t.after(() => mongodb.admin({ configureFailPoint: "failCommand", mode: "off" }));
  const data = { failCommands: ["insert"], errorCode: 112, errorLabels: ["TransientTransactionError"] };
  await mongodb.admin({ configureFailPoint: "failCommand", mode: { times: 6 }, data });
  await post("/pays-later");
  await busyWith(conn, "insert orders");
  const committed = (m: Message) => m.type === "record" && (m as RecordMessage).body.statement === "commitTransaction";
  const began = conn.messages.findIndex((m) => JSON.stringify(m).includes("MongoDB: insert orders"));
  await conn.waitFor(committed, "the commit");
  const meanwhile = conn.messages.slice(began, conn.messages.findIndex(committed));
  const work = meanwhile.filter((m) => m.type === "work") as Array<Message & { items: unknown[] }>;
  assert.ok(work.length > 6);
  assert.deepEqual(work.filter((m) => m.items.length === 0), []);
  await idle(conn);
});

test("a command that is on no collection is its name alone", async (t) => {
  const { conn, post } = await shop(t);
  await mongodb.admin({ createUser: "ada", pwd: "x", roles: [] }, "shop" + (shops - 1));
  assert.equal((await post("/user")).ok, 1);
  assert.deepEqual(said(conn), [["dropUser", 0]]);
});

test("a change stream that waits is not work", async (t) => {
  const { conn, post } = await shop(t);
  await post("/watch");
  await idle(conn);
  // It asks MongoDB again and again meanwhile.
  await new Promise((resolve) => setTimeout(resolve, 350));
  assert.deepEqual(said(conn), [["aggregate orders [$changeStream]", 0]]);
  await idle(conn);
  await post("/orders", { customer: "ada" });
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.statement === "getMore orders", "the change");
  assert.deepEqual(said(conn).slice(1).sort(), [["getMore orders", 1], ["insert orders", 1]]);
  assert.deepEqual(await post("/seen"), ["insert"]);
});

test("a day goes by at once, and the driver works on", async (t) => {
  const { conn, post } = await shop(t);
  await post("/orders", { customer: "ada" });
  const began = performance.now();
  await conn.command({ type: "clock.advance", to_ms: START + 24 * HOUR });
  assert.ok(performance.now() - began < 1000, "within a second");
  const { made } = await post("/orders", { customer: "bo" });
  assert.equal(made, new Date(START + 24 * HOUR).toISOString());
  await idle(conn);
  assert.equal(conn.lastWork()!.next_due_ms, null);
});

test("what nobody waits for is work from its first command to its last", async (t) => {
  const { conn, post } = await shop(t);
  await post("/later");
  await conn.command({ type: "clock.advance", to_ms: START + 1000 });
  await idle(conn);
  assert.deepEqual(said(conn), Array(5).fill(["insert lines", 1]));
});

test("the ids it makes are the same in each run with one seed", async (t) => {
  const ids = await Promise.all([7, 7, 8].map(async (seed) => (await shop(t, {}, seed)).post("/id")));
  assert.equal(ids[0], ids[1]);
  assert.notEqual(ids[0], ids[2]);
});

test("Mongoose's commands are recorded too", async (t) => {
  const { conn, post } = await shop(t, { MONGOOSE: "1" });
  assert.deepEqual(await post("/mongoose"), { placed: new Date(START).toISOString(), found: "ada" });
  const its = said(conn).filter(([statement]) => /^(insert|find)/.test(String(statement)));
  assert.deepEqual(its, [["insert orders", 1], ["find orders {customer}", 1]]);
  // The driver hears from MongoDB twice a second.
  await new Promise((resolve) => setTimeout(resolve, 1500));
  await conn.command({ type: "clock.advance", to_ms: START + 24 * HOUR });
  await idle(conn);
  assert.deepEqual(await post("/mongoose/pay"), { readyState: 1, orders: 2 });
});
