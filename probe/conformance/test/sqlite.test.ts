// What a service asks SQLite, through each library that a probe follows: each
// statement is recorded in its request's trace, and SQLite's own functions for
// the time give the session's.

import { test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection, type Message, type RecordMessage } from "../src/daemon.ts";
import { node, pythonAiohttp, ruby, type ProbeUnderTest } from "../src/probes.ts";
import { remove } from "../src/postgres.ts";
import { Service, unlessFailed } from "../src/service.ts";

const START = Date.UTC(2000, 0, 31, 12, 30, 15, 250);
const windows = process.platform === "win32";
const TRACE_ID = "a21624277586e6a45bcb144877366f07";

interface Library {
  name: string;
  probe: ProbeUnderTest;
  /** Whether SQLite takes functions through it. */
  clock: boolean;
  /** Whether it is SQLite's own interface, and not something on top of one. */
  plain?: boolean;
}

const app = [process.execPath, fileURLToPath(new URL("../fixtures/sqlite/app.mjs", import.meta.url))];
const [python] = pythonAiohttp.start;
const pythonApp = [python!, fileURLToPath(new URL("../fixtures/sqlite/app.py", import.meta.url))];
const rubyApp = [ruby.start[0]!, fileURLToPath(new URL("../fixtures/sqlite/app.rb", import.meta.url))];
const libraries: Library[] = [
  { name: "better-sqlite3", probe: { ...node, start: app }, clock: true, plain: true },
  { name: "node:sqlite", probe: { ...node, start: app }, clock: true, plain: true },
  { name: "@libsql/client", probe: { ...node, start: app }, clock: false },
  { name: "sqlite3", probe: { ...node, start: app }, clock: false },
  { name: "Python's sqlite3", probe: { ...pythonAiohttp, start: pythonApp }, clock: true, plain: true },
  { name: "aiosqlite", probe: { ...pythonAiohttp, start: pythonApp }, clock: true },
  { name: "Django", probe: { ...pythonAiohttp, start: pythonApp }, clock: true },
  { name: "SQLAlchemy", probe: { ...pythonAiohttp, start: pythonApp }, clock: true },
  { name: "Ruby's sqlite3", probe: { ...ruby, start: rubyApp }, clock: true, plain: true },
  { name: "Active Record", probe: { ...ruby, start: rubyApp }, clock: true },
];

const each = (name: string, fn: (t: TestContext, library: Library) => Promise<void>, which = (_: Library) => true) => {
  for (const library of libraries.filter(which)) nodeTest(`${library.name}: ${name}`, { timeout: 30_000, skip: library.probe.missing ?? false }, (t) => fn(t, library));
};
const clocked = (library: Library) => library.clock;
const plain = (library: Library) => library.plain === true;

async function notes(t: TestContext, { name, probe }: Library, clock: "virtual" | "real" = "virtual") {
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const dir = mkdtempSync(join(tmpdir(), "spul-sqlite-"));
  const path = join(dir, "notes.sqlite3");
  const env = { STORE: name, DATABASE_URL: path, SPUL_PROBE_URL: daemon.url, SPUL_PROBE_TOKEN: "notes", SPUL_SERVICE: "notes" };
  const starting = Service.start(t, probe, env);
  // After the service has ended: Windows deletes no file that is open.
  t.after(() => remove(dir));
  const conn = await unlessFailed(starting, daemon.connection(0));
  await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome({ now_ms: START, seed: 7, clock });
  const service = await starting;
  t.after(() => {
    assert.deepEqual(conn.invalid, [], "every message matches the schema");
    assert.deepEqual(service.output.filter((line) => /Spul service probe/.test(line)), [], "nothing went wrong unseen");
  });
  let asked = 0;
  /** Asks for something, and waits until its answer is recorded. */
  const post = async (route: string, body: object = {}) => {
    const nth = asked++;
    const answer = await service.send("POST", route, { traceparent: `00-${TRACE_ID}-fa0a615d3301a694-01` }, JSON.stringify(body));
    const answered = (m: Message) => m.type === "record" && (m as RecordMessage).body.phase === "answered";
    await conn.waitFor((m) => answered(m) && conn.messages.filter(answered).indexOf(m) === nth, `the answer to ${route}`);
    assert.equal(answer.status, 200, answer.body);
    return JSON.parse(answer.body);
  };
  /** The statements asked for by a request. */
  const said = () => queries(conn).filter((r) => r.origin.trace_id === TRACE_ID).map((r) => [r.body.statement, r.body.rows]);
  return { conn, post, said, database: realpathSync.native(path) };
}

const queries = (conn: Connection) => conn.records().filter((r) => r.body.kind === "query");
const idle = (conn: Connection) => conn.waitForWork((w) => w.items.length === 0 && w === conn.lastWork(), "an idle probe");
const escapes = (conn: Connection) => conn.messages.filter((m) => m.type === "escaped").map((m) => (m as unknown as { api: string }).api);

each("each statement is recorded once, in its request's trace", async (t, library) => {
  const { conn, post, said, database } = await notes(t, library);
  const [script, ...early] = queries(conn);
  assert.match(script!.body.statement as string, /^CREATE TABLE IF NOT EXISTS notes .* END;$/);
  assert.equal(script!.body.rows, 0);
  assert.equal(script!.origin.trace_id, undefined);
  await post("/notes", { text: "milk" });
  await post("/notes", { text: "tea" });
  const read = "SELECT n.text, n.at, l.at AS logged FROM notes n JOIN log l ON l.note = n.id";
  const write = "INSERT INTO notes (text) VALUES (?)";
  assert.deepEqual(said(), [[write, 1], [read, 1], [write, 1], [read, 2]]);
  // On Windows, Ruby leaves a short name such as RUNNER~1 as it is, with `/`.
  const named = (name: unknown) => (windows && library.probe.runtime === "ruby" ? realpathSync.native(String(name)) : name);
  for (const r of queries(conn)) assert.equal(named(r.body.database), database, "each names the file");
  assert.ok(early.every((r) => !/PRAGMA/i.test(r.body.statement as string)));
  await idle(conn);
});

each("a statement that fails is over and not recorded", async (t, library) => {
  const { conn, post, said } = await notes(t, library);
  assert.match(await post("/wrong"), /no such column: nope/);
  assert.deepEqual(said(), []);
  await idle(conn);
});

each(
  "SQLite's functions for the time give the session's",
  async (t, library) => {
    const { conn, post } = await notes(t, library);
    const times = {
      now: "2000-01-31 12:30:15",
      stamp: "2000-01-31 12:30:15",
      day: "2000-01-31",
      time: "12:30:15",
      tomorrow: "2000-02-01",
      seconds: String(Math.floor(START / 1000)),
      kind: "integer",
      ms: START / 1000,
      given: "1970-01-02 00:00:00",
      none: null,
    };
    assert.deepEqual(await post("/times"), [times]);
    // In a column's default and in a trigger.
    const [note] = await post("/notes", { text: "milk" });
    assert.deepEqual(note, { text: "milk", at: times.now, logged: Math.floor(START / 1000) });
    await conn.command({ type: "clock.advance", to_ms: START + 86_400_000 });
    assert.equal((await post("/times"))[0].stamp, "2000-02-01 12:30:15");
    assert.deepEqual(escapes(conn), []);
  },
  clocked,
);

each("on a real clock the time is the machine's", async (t, library) => {
  const { conn, post } = await notes(t, library, "real");
  const [{ now }] = await post("/times");
  assert.ok(Math.abs(Date.parse(`${now.replace(" ", "T")}Z`) - Date.now()) < 60_000, now);
  assert.deepEqual(escapes(conn), []);
});

each(
  "a schema that is not trusted has the session's time too",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    assert.deepEqual(await post("/strict"), [{ at: "2000-01-31 12:30:15" }]);
    // A script that begins with a PRAGMA is still one.
    assert.deepEqual(said()[0], ["PRAGMA foreign_keys = ON; DROP TABLE IF EXISTS gone; PRAGMA trusted_schema = OFF", 0]);
  },
  clocked,
);

each(
  "that the time stays real is told once something reads it",
  async (t, library) => {
    const { conn, post } = await notes(t, library);
    await post("/wrong");
    assert.deepEqual(escapes(conn).length <= 1, true);
    await post("/notes", { text: "milk" });
    await conn.waitFor((m) => m.type === "escaped", "the time that escaped");
    assert.equal(escapes(conn).length, 1);
  },
  (library) => !library.clock,
);

each(
  "rows taken one at a time are counted as far as they were taken",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    assert.deepEqual(await post("/some", { count: 2 }), [1, 2]);
    assert.deepEqual(await post("/some", { count: 9 }), [1, 2, 3]);
    const statement = "SELECT value FROM json_each('[1, 2, 3]')";
    assert.deepEqual(said(), [[statement, 2], [statement, 3]]);
  },
  plain,
);

each(
  "a transaction is recorded as it is sent",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    assert.deepEqual(await post("/together"), [{ notes: 2 }]);
    const inside = [["INSERT INTO notes (text) VALUES ('a'), ('b')", 2], ["UPDATE notes SET text = 'c'", 2]];
    assert.deepEqual(said(), [["BEGIN", 0], ...inside, ["COMMIT", 0], ["SELECT count(*) AS notes FROM notes", 1]]);
  },
  plain,
);

const sqlite3 = (library: Library) => library.name === "sqlite3";

each(
  "a prepared statement, and one that calls back for each row",
  async (t, library) => {
    const { conn, post, said } = await notes(t, library);
    assert.deepEqual(await post("/each"), [{ text: "a" }, { text: "b" }]);
    const write = "INSERT INTO notes (text) VALUES (?)";
    assert.deepEqual(said(), [[write, 1], [write, 1], ["SELECT text FROM notes ORDER BY id", 2]]);
    await idle(conn);
  },
  sqlite3,
);

each(
  "a statement that is no SQL is over, though nobody asked to be told",
  async (t, library) => {
    const { conn, post, said } = await notes(t, library);
    assert.match(await post("/unheard"), /no such column/);
    assert.deepEqual(said(), []);
    await idle(conn);
  },
  sqlite3,
);

each(
  "of a closed connection nothing is left as work",
  async (t, library) => {
    const { conn, post, said } = await notes(t, library);
    assert.equal(await post("/closed"), 3);
    assert.deepEqual(said(), []);
    await idle(conn);
  },
  sqlite3,
);

each(
  "one that calls back for each row, and fails midway, is not recorded",
  async (t, library) => {
    const { conn, post, said } = await notes(t, library);
    assert.equal((await post("/each-wrong")).length, 2);
    assert.deepEqual(said(), []);
    await idle(conn);
  },
  sqlite3,
);

each(
  "each way to ask for the time that it is",
  async (t, library) => {
    const { post } = await notes(t, library);
    assert.deepEqual(await post("/subsec"), [{ seconds: START / 1000, tomorrow: "2000-02-01 12:30:15.250", none: null }]);
    assert.deepEqual(await post("/large"), [{ none: null }]);
  },
  clocked,
);

each(
  "a class of the service's own is made as often as the service makes it",
  async (t, library) => {
    const { post } = await notes(t, library);
    assert.deepEqual(await post("/another"), [{ text: "opened", at: "2000-01-31 12:30:15" }]);
  },
  plain,
);

each(
  "a connection that is opened again has the session's time",
  async (t, library) => {
    const { post } = await notes(t, library);
    assert.deepEqual(await post("/reopen"), [{ now: "2000-01-31 12:30:15" }]);
  },
  (library) => library.name === "node:sqlite",
);

each(
  "what a function of the service's own asks is recorded",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    assert.deepEqual(await post("/nested"), [{ notes: 0 }]);
    assert.deepEqual(said(), [["SELECT count(*) FROM notes", 1], ["SELECT notes_now() AS notes", 1]]);
  },
  // better-sqlite3 lets a function ask nothing of its own connection.
  (library) => plain(library) && library.name !== "better-sqlite3",
);

each(
  "a row that is NULL is a row",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    assert.equal(await post("/null"), null);
    assert.deepEqual(said(), [["SELECT NULL", 1]]);
  },
  plain,
);

each("a statement after a comment counts what it changed", async (t, library) => {
  const { conn, post } = await notes(t, library);
  await post("/commented");
  assert.equal(queries(conn).at(-1)!.body.rows, 1);
});

each(
  "rows taken by hand are recorded before what is asked next",
  async (t, library) => {
    const { post, said } = await notes(t, library);
    await post("/taken");
    const read = "SELECT value FROM json_each('[1, 2, 3]')";
    assert.deepEqual(said(), [[read, 1], ["SELECT 1", 1], [read, 2], [read, 3]]);
  },
  (library) => library.name === "Python's sqlite3",
);

each(
  "a statement on another thread is work until it is answered",
  async (t, library) => {
    const { conn, post } = await notes(t, library);
    await post("/notes", { text: "milk" });
    const asked = conn.messages.flatMap((m) => (m.type === "work" ? (m as unknown as { items: Array<{ id: string; trace_id?: string }> }).items : []));
    assert.ok(asked.some((item) => /: INSERT INTO notes/.test(item.id) && item.trace_id === TRACE_ID));
    await idle(conn);
  },
  (library) => library.name === "aiosqlite" || library.name === "sqlite3",
);
