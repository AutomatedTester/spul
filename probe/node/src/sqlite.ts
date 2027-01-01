// What a service asks SQLite, which runs in its own process. Each statement
// that ran is recorded, in the trace of the request it serves. One that the
// service's own thread runs is no work: nothing else happens meanwhile.
//
// SQLite reads the machine's clock for `datetime('now')`, `CURRENT_TIMESTAMP`
// and the like. Under a virtual clock each connection is given functions of
// the same names, which SQLite then calls wherever one is: in a query, a
// column's default, a trigger or a view. They ask SQLite's own, on a database
// in memory, with the session's time in the place of `now`.
//
// Followed are `node:sqlite`, `better-sqlite3` and what has its interface
// (`libsql`, under `@libsql/client`), and `sqlite3`. The last two take no
// functions: that their time is real is reported once a service uses it.

import { AsyncResource } from "node:async_hooks";
import { realpathSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Trace } from "./http.ts";
import { statementOf, type QueryProbe } from "./pg.ts";

export interface SqliteProbe extends QueryProbe {
  /** The time in ms since 1970, under a virtual clock. */
  virtual?: () => number;
  /** Reports, once, that `api` keeps the real clock. */
  escaped(api: string, detail: string): void;
}

/** SQLite's functions for the time, and the argument that says which. */
const TIMES = { date: 0, time: 0, datetime: 0, julianday: 0, unixepoch: 0, strftime: 1, timediff: 0 } as const;
/** What SQL's keywords for the time call, and what gives the same. */
const KEYWORDS = { current_timestamp: "datetime", current_date: "date", current_time: "time" } as const;

/** What may be before a statement's first word. */
const COMMENTS = String.raw`(?:\s|--[^\n]*(?:\n|$)|/\*(?:[^*]|\*(?!/))*\*/)*`;
const LEADING = `^${COMMENTS}`;
/** Statements that change rows. Others leave SQLite's count as it was. */
const CHANGES = new RegExp(String.raw`${LEADING}(?:insert|update|delete|replace|with)\b`, "i");
/** Text of which each statement is a PRAGMA. */
const PRAGMA = new RegExp(String.raw`^(?:${COMMENTS}pragma\b[^;]*(?:;|$))+${COMMENTS}$`, "i");
/** What a library asks as it opens a connection, of which its pool may have any number. */
const OPENING = /^SELECT 1 AS checkThatTheDatabaseCanBeOpened$/;
const TRUSTED = /\btrusted_schema\b/i;
/** SQL that asks for the time that it is. */
const READS_TIME = new RegExp(
  [
    String.raw`\bcurrent_(?:timestamp|date|time)\b`,
    String.raw`'now'`,
    String.raw`\b(?:date|time|datetime|julianday|unixepoch)\s*\(\s*(?:\)|'subsec(?:ond)?')`,
    String.raw`\bstrftime\s*\(\s*'[^']*'\s*(?:\)|,\s*'subsec(?:ond)?')`,
  ].join("|"),
  "i",
);

const isWord = (value: unknown, ...words: string[]) => typeof value === "string" && words.includes(value.toLowerCase());

/** The time as SQLite reads it, to the ms. */
const timeOf = (ms: number) => new Date(Math.floor(ms)).toISOString().replace("T", " ").replace("Z", "");

/** The path of the file that a connection names, with its links followed. */
export function databaseOf(name: unknown): string {
  let path = String(name ?? "");
  if (path.startsWith("file:")) {
    if (/[?&]mode=memory\b/.test(path)) return ":memory:";
    const bare = path.replace(/[?#].*$/, "");
    try {
      // Without a slash or a drive it is relative, as no other URL is.
      path = /^file:(?:\/|[a-z]:)/i.test(bare) ? fileURLToPath(bare) : decodeURIComponent(bare.slice("file:".length));
    } catch {
      path = bare.slice("file:".length);
    }
  }
  if (path === "" || path === ":memory:" || path.startsWith("fd:")) return path || ":memory:";
  path = resolve(path);
  try {
    return realpathSync.native(path);
  } catch {
    // Not made yet, or gone.
  }
  try {
    return join(realpathSync.native(dirname(path)), basename(path));
  } catch {
    return path;
  }
}

/** A statement that runs, and is recorded once it has. */
class Asked {
  #probe: SqliteProbe;
  #database: string;
  #sql: string;
  #trace: Trace | undefined;
  #started: number;
  #over = false;

  constructor(probe: SqliteProbe, database: string, sql: string) {
    this.#probe = probe;
    this.#database = database;
    this.#sql = sql;
    this.#trace = probe.trace.getStore();
    this.#started = probe.now();
  }

  ran(rows: number): void {
    if (this.#over || PRAGMA.test(this.#sql) || OPENING.test(this.#sql)) return;
    this.#over = true;
    const statement = statementOf(this.#sql);
    if (!statement) return;
    try {
      const duration_ms = Math.max(0, this.#probe.now() - this.#started);
      this.#probe.record({ kind: "query", database: this.#database, statement, rows, duration_ms }, this.#trace);
    } catch {
      // Recording never breaks the service.
    }
  }
}

const changed = (sql: string, changes: unknown) => (CHANGES.test(sql) ? Number(changes ?? 0) : 0);

// -- libraries that answer at once -------------------------------------------

interface Statement {
  run(...args: unknown[]): { changes: number | bigint };
  get(...args: unknown[]): unknown;
  all(...args: unknown[]): unknown[];
  iterate(...args: unknown[]): Iterator<unknown>;
  /** better-sqlite3's. */
  source?: string;
  database?: Database;
  safeIntegers?(on: boolean): Statement;
  setReadBigInts?(on: boolean): void;
}

interface Database {
  prepare(sql: string, ...rest: unknown[]): Statement;
  exec(sql: string): unknown;
  function?(name: string, options: object, fn: (...args: unknown[]) => unknown): unknown;
  /** The path it was opened by: better-sqlite3's name, node:sqlite's location. */
  name?: string;
  location?(): string | null;
  /** node:sqlite's, which opens it again once it was closed. */
  open?(): void;
}

type Constructor = { new (path: string, ...rest: unknown[]): Database; prototype: Database };

/** Has SQLite's functions for the time read the probe's clock on `db`. */
function giveTime(db: Database, prepare: (sql: string) => Statement, now: () => number, define: NonNullable<Database["function"]>): void {
  const statements = new Map<string, Statement>();
  const ask = (name: string, args: unknown[]) => {
    const key = `${name} ${args.length}`;
    let statement = statements.get(key);
    if (!statement) {
      statement = prepare(`SELECT ${name}(${args.map(() => "?").join(", ")}) AS answer`);
      // As a BigInt, or the answer would go back as a fraction.
      if (statement.safeIntegers) statement = statement.safeIntegers(true);
      else statement.setReadBigInts?.(true);
      statements.set(key, statement);
    }
    return (statement.get(...args) as { answer: unknown }).answer;
  };
  // Whole numbers as BigInts, by either library's name for that: SQLite's are
  // larger than JavaScript's.
  const its = { deterministic: true, varargs: true, safeIntegers: true, useBigIntArguments: true };
  for (const [name, at] of Object.entries(TIMES)) {
    define.call(db, name, its, (...args: unknown[]) => {
      if (args.length === at && name !== "timediff") args.push("now");
      const time = timeOf(now());
      const last = name === "timediff" ? 1 : at;
      for (let i = at; i <= last; i++) if (isWord(args[i], "now")) args[i] = time;
      // In the time's place, these are the time that it is, to the ms.
      for (let i = at; i <= last; i++) {
        if (isWord(args[i], "subsec", "subsecond")) args.splice(i, 1, time, ...(name === "timediff" ? [] : [args[i]]));
      }
      return ask(name, args);
    });
  }
  for (const [name, does] of Object.entries(KEYWORDS)) {
    define.call(db, name, { deterministic: true }, () => ask(does, [timeOf(now())]));
  }
}

/** What is known of a connection. */
interface Known {
  database: string;
  /** Whether its functions for the time give the machine's, under a virtual clock. */
  real: boolean;
  /** Whether its schema was looked at for them. */
  looked: boolean;
}

/**
 * Follows a library whose statements answer at once. `takes` is whether it
 * takes functions; `pathOf` gives the path a connection was opened by.
 */
function instrumentSync(
  Class: Constructor,
  probe: SqliteProbe,
  { name, takes, pathOf }: { name: string; takes: boolean; pathOf: (db: Database, prepare: Database["prepare"]) => unknown },
): void {
  const proto = Class.prototype;
  const { prepare, exec, function: define } = proto;
  const known = new WeakMap<Database, Known>();
  const texts = new WeakMap<Statement, { db: Database; sql: string }>();

  /** What is known of a connection, which is first given its clock; nothing, if it is not open. */
  const meet = (db: Database): Known | undefined => {
    let its = known.get(db);
    if (its) return its;
    try {
      its = { database: databaseOf(pathOf(db, prepare)), real: false, looked: false };
      // Its statements' class is only to be had from one of them.
      followStatements(prepare.call(db, "SELECT 1"));
    } catch {
      return undefined; // The library says why itself.
    }
    known.set(db, its);
    if (!probe.virtual) return its;
    its.real = true;
    if (!takes || !define) return its;
    try {
      // Not the service's own class, which may do more than open it.
      const reference = new Class(":memory:");
      giveTime(db, (sql) => prepare.call(reference, sql), probe.virtual, define);
      its.real = false;
    } catch {
      return its;
    }
    trust(db);
    return its;
  };

  /** SQLite refuses the probe's functions in a schema that it does not trust. */
  const trust = (db: Database) => {
    try {
      exec.call(db, "PRAGMA trusted_schema = ON");
    } catch {
      // The service allows no such statement. It is on unless turned off.
    }
  };

  /** Tells of a time that stays real, where the statement or what it writes to reads it. */
  const check = (db: Database, sql: string, its: Known) => {
    if (!its.real) return;
    let reads = READS_TIME.test(sql);
    if (!reads && !its.looked && CHANGES.test(sql)) {
      its.looked = true;
      try {
        const schema = prepare.call(db, "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL").all() as Array<{ sql: string }>;
        reads = schema.some((row) => READS_TIME.test(row.sql));
      } catch {
        // Then what is asked for fails too, or tells.
      }
    }
    if (reads) probe.escaped(name, "SQLite's functions for the time give the real time");
  };

  const settle = (db: Database, sql: string, its: Known) => {
    if (probe.virtual && !its.real && TRUSTED.test(sql)) trust(db);
  };

  const textOf = (statement: Statement) =>
    texts.get(statement) ?? (statement.source !== undefined && statement.database ? { db: statement.database, sql: statement.source } : undefined);

  /** The statement that runs, of which the library may call other methods to run it. */
  let running: Statement | undefined;
  const followed = new WeakSet<object>();
  function followStatements(one: Statement): void {
    const its = Object.getPrototypeOf(one) as Statement;
    if (followed.has(its)) return;
    followed.add(its);
    const wrap = <K extends "run" | "get" | "all">(method: K, rows: (answer: ReturnType<Statement[K]>, sql: string) => number) => {
      const original = its[method] as (...args: unknown[]) => ReturnType<Statement[K]>;
      (its as unknown as Record<string, unknown>)[method] = function (this: Statement, ...args: unknown[]) {
        const text = textOf(this);
        const known_ = text && known.get(text.db);
        if (running === this || !text || !known_) return original.apply(this, args);
        check(text.db, text.sql, known_);
        const asked = new Asked(probe, known_.database, text.sql);
        const before = running;
        running = this;
        let answer: ReturnType<Statement[K]>;
        try {
          answer = original.apply(this, args);
        } finally {
          running = before;
        }
        asked.ran(rows(answer, text.sql));
        settle(text.db, text.sql, known_);
        return answer;
      };
    };
    wrap("run", (answer, sql) => changed(sql, answer.changes));
    wrap("get", (answer) => (answer === undefined ? 0 : 1));
    wrap("all", (answer) => answer.length);
    const iterate = its.iterate;
    if (typeof iterate !== "function") return;
    its.iterate = function (this: Statement, ...args: unknown[]) {
      const text = textOf(this);
      const known_ = text && known.get(text.db);
      if (running === this || !text || !known_) return iterate.apply(this, args);
      check(text.db, text.sql, known_);
      const rows = iterate.apply(this, args);
      const asked = new Asked(probe, known_.database, text.sql);
      let count = 0;
      const next = rows.next;
      const end = rows.return;
      // On the iterator itself, which stays what the library made.
      return Object.assign(rows, {
        next(this: Iterator<unknown>) {
          const step = next.call(rows);
          if (step.done) asked.ran(count);
          else count++;
          return step;
        },
        ...(end && {
          return(value?: unknown) {
            const step = end.call(rows, value);
            asked.ran(count);
            return step;
          },
        }),
      });
    };
  }

  proto.prepare = function (this: Database, sql: string, ...rest: unknown[]) {
    meet(this);
    const statement = prepare.call(this, sql, ...rest);
    if (statement && typeof sql === "string") {
      followStatements(statement);
      texts.set(statement, { db: this, sql });
    }
    return statement;
  };
  proto.exec = function (this: Database, sql: string) {
    const its = meet(this);
    if (!its || typeof sql !== "string") return exec.call(this, sql);
    check(this, sql, its);
    const asked = new Asked(probe, its.database, sql);
    const answer = exec.call(this, sql);
    asked.ran(0);
    settle(this, sql, its);
    return answer;
  };
  if (define) {
    // The service's own function of a name comes after the probe's.
    proto.function = function (this: Database, ...args: Parameters<typeof define>) {
      meet(this);
      return define.apply(this, args);
    } as typeof define;
  }
  const { open } = proto;
  if (open) {
    // Another connection, which has none of the functions the last was given.
    proto.open = function (this: Database) {
      open.call(this);
      known.delete(this);
    };
  }
}

function mainFile(db: Database, prepare: Database["prepare"]): string {
  const row = prepare.call(db, "SELECT file FROM pragma_database_list WHERE name = 'main'").get() as { file?: string } | undefined;
  return row?.file || ":memory:";
}

/** Follows better-sqlite3. */
export function instrumentBetterSqlite(Class: Constructor, probe: SqliteProbe): void {
  instrumentSync(Class, probe, { name: "better-sqlite3", takes: true, pathOf: (db) => db.name });
}

/** Follows Node.js's own `node:sqlite`. */
export function instrumentNodeSqlite(sqlite: { DatabaseSync: Constructor }, probe: SqliteProbe): void {
  const pathOf = (db: Database, prepare: Database["prepare"]) => {
    if (typeof db.location === "function") return db.location() ?? ":memory:";
    // Before Node.js 22.16 there was no `location`.
    return mainFile(db, prepare);
  };
  instrumentSync(sqlite.DatabaseSync, probe, { name: "node:sqlite", takes: true, pathOf });
}

/** Follows libsql, which is what `@libsql/client` opens a file with. It does not say which. */
export function instrumentLibsql(Class: Constructor, probe: SqliteProbe): void {
  instrumentSync(Class, probe, { name: "libsql", takes: false, pathOf: mainFile });
}

// -- sqlite3, which answers from another thread -------------------------------

type Callback = (this: unknown, err: Error | null, answer?: unknown) => unknown;
type Method = (this: object, ...args: unknown[]) => unknown;

interface Emitter {
  emit(event: string, ...rest: unknown[]): unknown;
}

interface Sqlite3 {
  Database: { new (...args: unknown[]): object; prototype: Record<string, Method> };
  Statement: { prototype: Record<string, Method> };
}

/** A statement as it is made. */
interface Making {
  db: object;
  /** Whether it could not be made: then nothing asked of it is answered. */
  failed: boolean;
  /** What to call once each of the things asked of it is over. */
  asked: Set<() => void>;
}

/** Follows `sqlite3`. What a statement is asked is work until it is answered. */
export function instrumentSqlite3(sqlite3: Sqlite3, probe: SqliteProbe): void {
  const databases = sqlite3.Database.prototype;
  const statements = sqlite3.Statement.prototype;
  const all = databases.all!;
  const names = new WeakMap<object, string>();
  const looked = new WeakSet<object>();
  const madeBy = new WeakMap<object, Making>();
  /** The call of a connection's method that runs, which makes its statement. */
  let making: Making | undefined;

  const nameOf = (db: object) => {
    let name = names.get(db);
    if (name === undefined) names.set(db, (name = databaseOf((db as { filename?: string }).filename)));
    return name;
  };
  const real = () => probe.escaped("sqlite3", "SQLite's functions for the time give the real time");
  const check = (db: object, sql: string) => {
    if (!probe.virtual) return;
    if (READS_TIME.test(sql)) real();
    else if (CHANGES.test(sql) && !looked.has(db)) {
      looked.add(db);
      quietly(() =>
        all.call(db, "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL", (_: unknown, rows?: Array<{ sql: string }>) => {
          if (rows?.some((row) => READS_TIME.test(row.sql))) real();
        }),
      );
    }
  };
  let quiet = false;
  const quietly = (run: () => void) => {
    quiet = true;
    try {
      run();
    } finally {
      quiet = false;
    }
  };

  const unanswered = (its: Making) => {
    its.failed = true;
    for (const failed of its.asked) failed();
    its.asked.clear();
  };
  /** What is asked of each connection. One that is closed answers none of it, and tells of the first at most. */
  const outstanding = new WeakMap<object, Set<Making>>();
  const closed = (db: object) => {
    if ((db as { open?: boolean }).open) return;
    if (making?.db === db) making.failed = true;
    for (const its of outstanding.get(db) ?? []) unanswered(its);
    outstanding.delete(db);
  };
  const watched = new WeakSet<object>();
  /** With nobody to tell, what goes wrong is told of as an event. */
  const watch = (emitter: Emitter, wrong: () => void) => {
    if (watched.has(emitter)) return;
    watched.add(emitter);
    const emit = emitter.emit;
    emitter.emit = function (this: unknown, event: string, ...rest: unknown[]) {
      if (event === "error") wrong();
      return emit.call(this, event, ...rest);
    };
  };

  /** Begins what is asked, and gives what to call once it is answered. */
  const begin = (db: object, sql: string) => {
    const database = nameOf(db);
    const asked = new Asked(probe, database, sql);
    const trace = probe.trace.getStore();
    const id = `query ${database}: ${statementOf(sql)}`;
    const end = probe.work.add(trace ? { kind: "message", id, trace_id: trace.trace_id } : { kind: "message", id });
    return (err: Error | null | undefined, rows: number) => {
      if (!err) asked.ran(rows);
      end();
    };
  };

  /** `args` with the callback at `at`, or a new last one, told of by `tell` first. */
  const answered = (args: unknown[], tell: Callback) => {
    const at = args.length > 0 && typeof args[args.length - 1] === "function" ? args.length - 1 : -1;
    // sqlite3 calls back from nowhere, not from where it was asked.
    const theirs = at >= 0 ? AsyncResource.bind(args[at] as Callback) : undefined;
    const callback: Callback = function (err, answer) {
      tell.call(this, err, answer);
      if (theirs) return theirs.call(this, err, ...(answer === undefined ? [] : [answer]));
      // As it does itself with nobody to tell.
      if (err) (this as { emit?: (event: string, err: Error) => void }).emit?.("error", err);
      return undefined;
    };
    return [...(at >= 0 ? args.slice(0, at) : args), callback];
  };

  for (const method of ["run", "get", "all", "each"]) {
    const original = statements[method]!;
    const rowsOf = function (this: unknown, sql: string, answer: unknown): number {
      if (method === "run") return changed(sql, (this as { changes?: number }).changes);
      if (method === "get") return answer === undefined ? 0 : 1;
      return Array.isArray(answer) ? answer.length : Number(answer ?? 0);
    };
    statements[method] = function (...args) {
      const its = madeBy.get(this) ?? making;
      const sql = (this as { sql?: string }).sql;
      if (quiet || !its || its.failed || typeof sql !== "string") return original.apply(this, args);
      const once = !madeBy.has(this);
      if (once) madeBy.set(this, its);
      watch(this as Emitter, () => unanswered(its));
      check(its.db, sql);
      const done = begin(its.db, sql);
      const failed = () => done(new Error(), 0);
      its.asked.add(failed);
      let all = outstanding.get(its.db);
      if (!all) outstanding.set(its.db, (all = new Set()));
      all.add(its);
      let wrong: Error | null = null;
      const tell: Callback = function (err, answer) {
        its.asked.delete(failed);
        if (its.asked.size === 0) all.delete(its);
        done(err ?? wrong, err ? 0 : rowsOf.call(this, sql, answer));
        if (err) closed(its.db);
      };
      const ask = (given: unknown[]) => orOver(() => original.apply(this, given), () => tell.call(this, new Error()));
      if (method !== "each") return ask(answered(args, tell));
      // One callback for each row, and then one for the end.
      const functions = args.filter((arg) => typeof arg === "function") as Callback[];
      const values = args.filter((arg) => typeof arg !== "function");
      const theirs = functions[0] && AsyncResource.bind(functions[0]);
      const row: Callback = function (err, ...rest) {
        // The end is then told of as if nothing had.
        if (err) wrong = err;
        return theirs?.call(this, err, ...rest);
      };
      const end = answered(functions.slice(1), tell)[0] as Callback;
      // A statement that is asked again keeps what a reset would change.
      if (!once) return ask([...values, row, end]);
      // The library can tell of the end before it tells that the statement
      // failed. By the time it is reset, it has told of both.
      let reset = false;
      let ended: (() => void) | undefined;
      const answer = ask([
        ...values,
        row,
        function (this: unknown, ...told: Parameters<Callback>) {
          if (reset) end.apply(this, told);
          else ended = () => void end.apply(this, told);
        },
      ]);
      statements.reset!.call(this, () => {
        reset = true;
        ended?.();
      });
      return answer;
    };
  }
  for (const method of ["run", "get", "all", "each", "map", "prepare"]) {
    const original = databases[method];
    if (!original) continue;
    databases[method] = function (...args) {
      if (quiet) return original.apply(this, args);
      const its: Making = { db: this, failed: false, asked: new Set() };
      watch(this as Emitter, () => closed(this));
      // This one hears that the statement is no SQL. What was asked of it
      // meanwhile is then never answered.
      const last = args[args.length - 1];
      if (typeof last === "function") {
        args[args.length - 1] = AsyncResource.bind(function (this: unknown, err: Error | null, ...rest: unknown[]) {
          if (err) unanswered(its);
          if (err) closed(its.db);
          return (last as Callback).call(this, err, ...(rest as [unknown?]));
        });
      }
      const before = making;
      making = its;
      try {
        const answer = original.apply(this, args);
        if (method === "prepare" && answer && typeof answer === "object") {
          madeBy.set(answer, its);
          watch(answer as Emitter, () => unanswered(its));
        }
        return answer;
      } finally {
        making = before;
      }
    };
  }
  const exec = databases.exec!;
  databases.exec = function (...args) {
    const sql = args[0];
    if (quiet || typeof sql !== "string") return exec.apply(this, args);
    check(this, sql);
    const done = begin(this, sql);
    return orOver(() => exec.apply(this, answered(args, (err) => done(err, 0))), () => done(new Error(), 0));
  };
  // Opening one is work too.
  const Database = sqlite3.Database;
  sqlite3.Database = new Proxy(Database, {
    construct(_, args, target) {
      const trace = probe.trace.getStore();
      const id = `connect ${databaseOf(args[0])}`;
      const end = probe.work.add(trace ? { kind: "message", id, trace_id: trace.trace_id } : { kind: "message", id });
      const last = args.length - 1;
      const theirs = args[last];
      const given = [...args];
      if (typeof theirs === "function") {
        given[last] = AsyncResource.bind(function (this: unknown, ...answer: unknown[]) {
          end();
          return (theirs as (...args: unknown[]) => unknown).apply(this, answer);
        });
      }
      const db = orOver(() => Reflect.construct(Database, given, target) as object & Emitter, end);
      if (typeof theirs !== "function") {
        const emit = db.emit;
        db.emit = function (this: unknown, event: string, ...rest: unknown[]) {
          if (event === "open" || event === "error") end();
          return emit.call(this, event, ...rest);
        };
      }
      return db;
    },
  });
}

/** What `run` gives; if it throws, `over` is called first. */
function orOver<T>(run: () => T, over: () => void): T {
  try {
    return run();
  } catch (error) {
    over();
    throw error;
  }
}
