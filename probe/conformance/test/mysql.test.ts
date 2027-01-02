// The statements a service runs on MySQL and MariaDB, through either of the
// two drivers there are for Node.js, mysql2 and MariaDB's own: each is
// recorded as the app wrote it, in its request's trace, is work until it is
// answered, and reads the session's clock.

import { after, before, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { createConnection } from "mysql2/promise";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { findMysql, startMysql, type Engine, type Mysql } from "../src/mysql.ts";
import { remove } from "../src/postgres.ts";
import { node, type ProbeUnderTest } from "../src/probes.ts";
import { Service, unlessFailed } from "../src/service.ts";

/** Midnight on 1 January 2000. */
const START = 946684800000;
const TRACE_ID = "a21624277586e6a45bcb144877366f07";
const OTHER_ID = "0af7651916cd43dd8448eb211c80319c";

const engines = (["mysql", "mariadb"] as const).map((engine) => {
  const found = findMysql(engine);
  const required = process.env[`SPUL_REQUIRE_${engine.toUpperCase()}`] === "1";
  return { engine, found, skip: "missing" in found && !required ? found.missing : false };
});
const servers = new Map<Engine, Mysql>();
let shops = 0;

before(async () => {
  for (const { engine, found, skip } of engines) {
    if (skip) continue;
    if ("missing" in found) throw new Error(found.missing);
    servers.set(engine, await startMysql(engine, found.program));
  }
});
after(async () => {
  for (const server of servers.values()) await server.stop();
});

interface Shop {
  conn: Connection;
  database: string;
  /** Asks for something, and waits until its answer is recorded. */
  post(path: string, body?: object): Promise<any>;
  /** Asks for it without waiting. */
  ask(path: string, body?: object, trace?: string): Promise<any>;
}

type Driver = "mysql2" | "mariadb";
type Start = { clock?: "virtual" | "real"; now_ms?: number; bundled?: boolean };

/** A test of the shop on these drivers, with each server. */
const on = (drivers: Driver[], name: string, fn: (t: TestContext, start: (options?: Start) => Promise<Shop>) => Promise<void>) => {
  for (const { engine, skip } of engines)
    for (const driver of drivers) nodeTest(`${driver} on ${engine}: ${name}`, { timeout: 20_000, skip }, (t) => fn(t, (options) => shop(t, engine, driver, options)));
};
const both = on.bind(undefined, ["mysql2", "mariadb"]);

async function shop(t: TestContext, engine: Engine, driver: Driver, { clock = "virtual", now_ms = START, bundled }: Start = {}): Promise<Shop> {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const { port } = servers.get(engine)!;
  const database = `shop_${shops++}`;
  const admin = await createConnection({ host: "127.0.0.1", port, user: "spul", multipleStatements: true });
  const at = "at datetime(3) DEFAULT CURRENT_TIMESTAMP(3)";
  await admin.query(`CREATE DATABASE ${database}; CREATE TABLE ${database}.orders (id int PRIMARY KEY AUTO_INCREMENT, item text, card text, ${at})`);
  await admin.end();
  const source = fileURLToPath(new URL(`../fixtures/mysql/${driver}.mjs`, import.meta.url));
  const path = bundled ? await inOneFile(t, source) : source;
  const probe: ProbeUnderTest = { ...node, start: [process.execPath, path] };
  const env = { DATABASE_URL: `mysql://spul@127.0.0.1:${port}/${database}`, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "shop", SPUL_SERVICE: "shop" };
  const starting = Service.start(t, probe, env);
  const conn = await unlessFailed(starting, daemon.connection(0));
  await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome({ now_ms, seed: 7, clock });
  const service = await starting;
  t.after(() => {
    assert.deepEqual(conn.invalid, [], "every message matches the schema");
    assert.deepEqual(service.output.filter((line) => /Spul service probe|Error\b/.test(line)), [], "nothing went wrong unseen");
  });
  const ask = async (route: string, body: object = {}, trace = TRACE_ID) => {
    const answer = await service.send("POST", route, { traceparent: `00-${trace}-fa0a615d3301a694-01` }, JSON.stringify(body));
    assert.equal(answer.status, 200, answer.body);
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
  return { conn, database, post, ask };
}

/** The service and its driver in one file, all names cut short, as a build of a web framework has them. */
async function inOneFile(t: TestContext, source: string): Promise<string> {
  const dir = mkdtempSync(join(tmpdir(), "bundled-"));
  t.after(() => remove(dir));
  const outfile = join(dir, "server.mjs");
  const banner = { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' };
  await build({ entryPoints: [source], outfile, bundle: true, minify: true, platform: "node", format: "esm", banner, logLevel: "error" });
  return outfile;
}

const queries = (conn: Connection) => conn.records().filter((r) => r.body.kind === "query");
const said = (conn: Connection) => queries(conn).map((r) => [r.body.statement, r.body.rows]);
const idle = (conn: Connection) => conn.waitForWork((w) => !w.items.some((it) => it.kind !== "timer") && w === conn.lastWork(), "an idle probe");
const escaped = (conn: Connection) => conn.messages.filter((m) => m.type === "escaped");

both("a statement is recorded as the app wrote it, in its request's trace", async (_, start) => {
  const { conn, database, post } = await start();
  assert.deepEqual(await post("/orders", { item: "cup", card: "4111" }), { affectedRows: 1, rows: [{ item: "cup" }] });
  const [insert, select] = queries(conn);
  assert.deepEqual(insert!.body, { kind: "query", database, statement: "INSERT INTO orders (item, card) VALUES (?, ?)", rows: 1, duration_ms: 0 });
  assert.equal(insert!.origin.trace_id, TRACE_ID);
  assert.deepEqual([select!.body.statement, select!.body.rows], [`SELECT item FROM orders WHERE item = ? AND 'a  b' <> "c  \\"  d"`, 1]);
  assert.equal(select!.origin.trace_id, TRACE_ID);
  assert.equal(queries(conn).length, 2, "what the driver and the probe ask for themselves is not recorded");
  assert.deepEqual(escaped(conn), []);
  await idle(conn);
});

both("a statement that changes nothing has no rows, and one that fails no record", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/none"), 0);
  assert.equal(await post("/wrong"), "ER_NO_SUCH_TABLE");
  assert.deepEqual(said(conn), [["UPDATE orders SET item = 'x' WHERE item = 'nobody'", 0]]);
  await idle(conn);
});

both("SQL reads the session's clock, and again once that has moved", async (_, start) => {
  const { conn, post } = await start();
  assert.deepEqual(await post("/now"), Array(3).fill("2000-01-01 00:00:00.000000"));
  await conn.command({ type: "clock.advance", to_ms: START + 86_400_250 });
  assert.deepEqual(await post("/now"), Array(3).fill("2000-01-02 00:00:00.250000"));
  assert.deepEqual(escaped(conn), []);
});

both("a statement can ask about the one before it", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/counted"), 3);
  await conn.command({ type: "clock.advance", to_ms: START + 1000 });
  assert.equal(await post("/counted"), 3);
});

both("a timer's statement reads the time that the timer is due", async (_, start) => {
  const { conn, post } = await start();
  await post("/later", { ms: 5000 });
  await conn.command({ type: "clock.advance", to_ms: START + 5000 });
  await conn.waitFor((m) => m.type === "record" && (m as RecordMessage).body.kind === "query", "the timer's statement");
  assert.deepEqual(await post("/ats"), [{ item: "later", at: "2000-01-01 00:00:05.000000" }]);
});

both("a time that the server cannot have is the nearest that it can", async (_, start) => {
  const { conn, post } = await start({ now_ms: Date.UTC(2040, 0, 1) });
  const last = "2038-01-19 03:14:07.000000";
  assert.deepEqual(await post("/now"), Array(3).fill(last));
  assert.deepEqual(escaped(conn).map((m) => m.api), ["SET timestamp"]);
});

both("on a real clock, SQL is left alone", async (_, start) => {
  const { conn, post } = await start({ clock: "real", now_ms: Date.now() });
  const [now] = await post("/now");
  assert.ok(Math.abs(Date.parse(`${now.replace(" ", "T")}Z`) - Date.now()) < 60_000, now);
  assert.equal(queries(conn).length, 4);
});

both("requests that wait for the same connections keep their traces", async (_, start) => {
  const { conn, ask } = await start();
  await Promise.all([ask("/many", { n: 8 }, TRACE_ID), ask("/many", { n: 8 }, OTHER_ID)]);
  await idle(conn);
  const traces = queries(conn).map((r) => r.origin.trace_id);
  assert.equal(traces.length, 16);
  for (const id of [TRACE_ID, OTHER_ID]) assert.equal(traces.filter((it) => it === id).length, 8);
});

both("a statement is work while it runs", async (_, start) => {
  const { conn, database, ask } = await start();
  const slow = ask("/slow");
  const work = await conn.waitForWork((w) => w.items.some((it) => it.id === `query ${database}: SELECT SLEEP(0.3)`), "the statement");
  assert.ok(work.items.some((it) => it.trace_id === TRACE_ID));
  await slow;
  await idle(conn);
});

both("a connection that changes its database is recorded by that", async (_, start) => {
  const { conn, database, post } = await start();
  await post("/database", { to: "information_schema" });
  const names = queries(conn).map((r) => [r.body.statement, r.body.database]);
  assert.deepEqual(names.slice(1), [["SELECT 1", "information_schema"], ["SELECT 2", "information_schema"]]);
  assert.match(names[0]!.join(), new RegExp(`^USE information_schema,(${database}|information_schema)$`));
});

both("a statement whose connection ends is work no longer", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/killed"), "gone");
  await idle(conn);
  assert.ok(!said(conn).some(([statement]) => statement === "SELECT SLEEP(20)"));
});

both("a connection that is refused is work no longer", async (_, start) => {
  const { conn, post } = await start();
  assert.match(await post("/refused"), /ECONNREFUSED|ER_CONNECTION_TIMEOUT/);
  await idle(conn);
  assert.deepEqual(said(conn), []);
});

both("named placeholders stay as they are, and a prepared statement is recorded each time it runs", async (_, start) => {
  const { conn, post } = await start();
  assert.deepEqual(await post("/named"), [{ n: 5 }]);
  assert.deepEqual(await post("/prepared"), [1, 2]);
  assert.deepEqual(said(conn), [["SELECT :n AS n", 1], ["SELECT ? AS n", 1], ["SELECT ? AS n", 1]]);
  await idle(conn);
});

both("a statement of some megabytes runs as it would", async (_, start) => {
  const { conn, ask } = await start();
  assert.equal(await ask("/long", { length: 9 << 20 }), 9 << 20);
  await idle(conn);
});

both("a statement behind a USE is recorded by the database it ran in", async (_, start) => {
  const { conn, post } = await start();
  await post("/behind");
  assert.deepEqual(queries(conn).map((r) => [r.body.statement, r.body.database])[1], ["SELECT 1", "information_schema"]);
});

both("a session that starts anew is told the time again", async (_, start) => {
  const { conn, post } = await start();
  const counted = await post("/anew", { how: "reset" });
  assert.equal(counted, "2000-01-01 00:00:00.000000");
  assert.equal(queries(conn).length, 2, "what the driver asks for then is not recorded");
  await idle(conn);
});

engines.forEach(({ engine, skip }) => {
  // MariaDB's driver cannot do this on MySQL.
  for (const driver of engine === "mysql" ? (["mysql2"] as const) : (["mysql2", "mariadb"] as const))
    nodeTest(`${driver} on ${engine}: so is one whose user changes`, { timeout: 20_000, skip }, async (t) => {
      const { post } = await shop(t, engine, driver);
      assert.equal(await post("/anew", { how: "changeUser" }), "2000-01-01 00:00:00.000000");
    });
});

both("a statement that is dropped with its connection is work no longer", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/dropped"), "dropped");
  await idle(conn);
});

both("a timer's statement is work from when the timer fires", async (_, start) => {
  const { conn, post } = await start();
  await post("/now");
  await post("/later", { ms: 5000 });
  const before = conn.messages.length;
  await conn.command({ type: "clock.advance", to_ms: START + 5000 });
  const record = await conn.waitFor((m) => m.type === "record" && /later/.test(String((m as RecordMessage).body.statement)), "the timer's statement");
  const since = conn.messages.slice(before, conn.messages.indexOf(record));
  // A pool opens connections of its own accord too: those are in no trace.
  const busy = since.map((m) => m.type !== "work" || (m as unknown as { items: { kind: string; trace_id?: string }[] }).items.some((it) => it.kind !== "timer" && it.trace_id));
  assert.ok(busy.every((it, i) => it || !busy.slice(0, i).includes(true)), JSON.stringify(since));
  const replied = since.findIndex((m) => m.type === "reply");
  assert.ok(since.slice(0, replied).some((m, i) => m.type === "work" && busy[i]), "it is, by the time the clock has moved");
});

both("the timers of a bundled driver are not the session's", async (_, start) => {
  const { conn, post } = await start({ bundled: true });
  await post("/now");
  await idle(conn);
  const { result } = (await conn.command({ type: "clock.now" })) as unknown as { result: { pending: number } };
  assert.equal(result.pending, 0);
});

both("a driver that is bundled into the service is followed too", async (_, start) => {
  const { conn, post } = await start({ bundled: true });
  assert.deepEqual(await post("/now"), Array(3).fill("2000-01-01 00:00:00.000000"));
  assert.equal(queries(conn).length, 4);
  assert.deepEqual(new Set(queries(conn).map((r) => r.origin.trace_id)), new Set([TRACE_ID]));
  await idle(conn);
});

on(["mysql2"], "callbacks and events are followed", async (_, start) => {
  const { conn, post } = await start();
  assert.deepEqual(await post("/callbacks"), [1, 2, 3]);
  assert.deepEqual(said(conn), [["SELECT 1 AS n", 1], ["SELECT ? AS n UNION SELECT 3", 2]]);
  assert.deepEqual(queries(conn).map((r) => r.origin.trace_id), [TRACE_ID, TRACE_ID]);
  await idle(conn);
});

on(["mariadb"], "a batch and a stream are followed", async (_, start) => {
  const { conn, post } = await start();
  await post("/batch");
  assert.deepEqual(await post("/stream"), [1, 2]);
  const rows = new Map<unknown, number>();
  for (const [statement, n] of said(conn)) rows.set(statement, (rows.get(statement) ?? 0) + Number(n));
  assert.deepEqual([...rows], [["INSERT INTO orders (item) VALUES (?)", 2], ["SELECT 1 AS n UNION SELECT 2", 2]]);
  await idle(conn);
});

on(["mariadb"], "a prepared statement keeps its named placeholders", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/preparedNamed"), 1);
  assert.deepEqual(said(conn), [["SELECT :n AS n", 1]]);
});

on(["mariadb"], "what the driver asks for to end a statement is not recorded", async (_, start) => {
  const { conn, post } = await start();
  assert.equal(await post("/destroyed"), "gone");
  await idle(conn);
  assert.deepEqual(said(conn), []);
});

on(["mariadb"], "an imported file reads the session's clock", async (t, start) => {
  const { conn, post } = await start();
  const dir = mkdtempSync(join(tmpdir(), "import-"));
  t.after(() => remove(dir));
  await post("/import", { file: join(dir, "orders.sql") });
  const at = "2000-01-01 00:00:00.000000";
  assert.deepEqual(await post("/ats"), [{ item: "imported", at }, { item: "after", at }]);
  assert.deepEqual(said(conn).slice(0, 2).map(([statement]) => statement), ["INSERT INTO orders (item) VALUES ('imported')", "INSERT INTO orders (item) VALUES ('after')"]);
  assert.ok(queries(conn).every((r) => r.origin.trace_id === TRACE_ID));
  await idle(conn);
});
