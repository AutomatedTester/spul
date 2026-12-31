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
import { isAbsolute, relative, sep } from "node:path";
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

/** Statements that change rows. Others leave SQLite's count as it was. */
const CHANGES = /^\s*(?:insert|update|delete|replace|with)\b/i;
const PRAGMA = /^\s*pragma\b/i;
/** What a library asks as it opens a connection, of which its pool may have any number. */
const OPENING = /^SELECT 1 AS checkThatTheDatabaseCanBeOpened$/;
const TRUSTED = /\btrusted_schema\b/i;
/** SQL that asks for the time that it is. */
const READS_TIME = /\bcurrent_(?:timestamp|date|time)\b|'\s*now\s*'|\b(?:date|time|datetime|julianday|unixepoch)\s*\(\s*\)|\bstrftime\s*\(\s*'[^']*'\s*\)/i;

const isNow = (value: unknown) => typeof value === "string" && value.trim().toLowerCase() === "now";

/** The time as SQLite reads it, to the ms. */
const timeOf = (ms: number) => new Date(Math.floor(ms)).toISOString().replace("T", " ").replace("Z", "");

/** The file a connection names, as its records do. */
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
  try {
    path = realpathSync.native(path);
    const within = relative(realpathSync.native(process.cwd()), path);
    if (within && within !== ".." && !within.startsWith(`..${sep}`) && !isAbsolute(within)) return within.split(sep).join("/");
  } catch {
    // Gone, or not a file: as the service named it.
  }
  return path;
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
  const its = { deterministic: true, varargs: true };
  for (const [name, at] of Object.entries(TIMES)) {
    define.call(db, name, its, (...args: unknown[]) => {
      if (args.length === at && name !== "timediff") args.push("now");
      const time = timeOf(now());
      const last = name === "timediff" ? 1 : at;
      for (let i = at; i <= last; i++) if (isNow(args[i])) args[i] = time;
      return ask(name, args);
    });
  }
  for (const [name, does] of Object.entries(KEYWORDS)) {
    define.call(db, name, { deterministic: true }, () => ask(does, [timeOf(now())]));
  }
}

/**
 * Follows a library whose statements answer at once. `api` names it where it
 * takes no functions; `opened` gives the path a connection was opened by.
 */
function instrumentSync(Class: Constructor, probe: SqliteProbe, name: string, pathOf: (db: Database, prepare: Database["prepare"]) => unknown): void {
  const proto = Class.prototype;
  const { prepare, exec, function: define } = proto;
  const known = new WeakMap<Database, { database: string; looked: boolean }>();
  const texts = new WeakMap<Statement, { db: Database; sql: string }>();
  let takesFunctions = true;
  let making = false;

  /** What is known of a connection, which is first given its clock. */
  const meet = (db: Database) => {
    let its = known.get(db);
    if (its) return its;
    its = { database: databaseOf(pathOf(db, prepare)), looked: false };
    known.set(db, its);
    // Its statements' class is only to be had from one of them.
    followStatements(prepare.call(db, "SELECT 1"));
    if (!probe.virtual || !takesFunctions || !define) return its;
    making = true;
    try {
      const reference = new (db.constructor as Constructor)(":memory:");
      giveTime(db, (sql) => prepare.call(reference, sql), probe.virtual, define);
      exec.call(db, "PRAGMA trusted_schema = ON");
    } catch {
      takesFunctions = false;
    } finally {
      making = false;
    }
    return its;
  };

  /** Tells of a time that stays real, where the statement or what it writes to reads it. */
  const check = (db: Database, sql: string, its: { looked: boolean }) => {
    if (takesFunctions || !probe.virtual) return;
    let reads = READS_TIME.test(sql);
    if (!reads && !its.looked && CHANGES.test(sql)) {
      its.looked = true;
      const schema = prepare.call(db, "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL").all() as Array<{ sql: string }>;
      reads = schema.some((row) => READS_TIME.test(row.sql));
    }
    if (reads) probe.escaped(name, "SQLite's functions for the time give the real time");
  };

  const settle = (db: Database, sql: string) => {
    if (PRAGMA.test(sql) && TRUSTED.test(sql) && takesFunctions && probe.virtual) exec.call(db, "PRAGMA trusted_schema = ON");
  };

  const textOf = (statement: Statement) =>
    texts.get(statement) ?? (statement.source !== undefined && statement.database ? { db: statement.database, sql: statement.source } : undefined);

  /** Whether a statement runs: what the library calls of its own to run it is the same one. */
  let running = false;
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
        if (running || !text || !known_) return original.apply(this, args);
        check(text.db, text.sql, known_);
        const asked = new Asked(probe, known_.database, text.sql);
        running = true;
        let answer: ReturnType<Statement[K]>;
        try {
          answer = original.apply(this, args);
        } finally {
          running = false;
        }
        asked.ran(rows(answer, text.sql));
        settle(text.db, text.sql);
        return answer;
      };
    };
    wrap("run", (answer, sql) => changed(sql, answer.changes));
    wrap("get", (answer) => (answer === undefined || answer === null ? 0 : 1));
    wrap("all", (answer) => answer.length);
    const iterate = its.iterate;
    if (typeof iterate !== "function") return;
    its.iterate = function (this: Statement, ...args: unknown[]) {
      const rows = iterate.apply(this, args);
      const text = textOf(this);
      const known_ = text && known.get(text.db);
      if (running || !text || !known_) return rows;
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
    if (making) return prepare.call(this, sql, ...rest);
    // Not open, or not to be asked: the library says so itself.
    try {
      meet(this);
    } catch {
      known.delete(this);
    }
    const statement = prepare.call(this, sql, ...rest);
    if (statement && typeof sql === "string") {
      followStatements(statement);
      texts.set(statement, { db: this, sql });
    }
    return statement;
  };
  proto.exec = function (this: Database, sql: string) {
    if (making) return exec.call(this, sql);
    let its: { database: string; looked: boolean } | undefined;
    try {
      its = meet(this);
    } catch {
      known.delete(this);
    }
    if (!its || typeof sql !== "string") return exec.call(this, sql);
    check(this, sql, its);
    const asked = new Asked(probe, its.database, sql);
    const answer = exec.call(this, sql);
    asked.ran(0);
    settle(this, sql);
    return answer;
  };
  if (!define) return;
  // The service's own function of a name comes after the probe's.
  proto.function = function (this: Database, ...args: Parameters<typeof define>) {
    if (!making) {
      try {
        meet(this);
      } catch {
        known.delete(this);
      }
    }
    return define.apply(this, args);
  } as typeof define;
}

function mainFile(db: Database, prepare: Database["prepare"]): string {
  const row = prepare.call(db, "SELECT file FROM pragma_database_list WHERE name = 'main'").get() as { file?: string } | undefined;
  return row?.file || ":memory:";
}

/** Follows better-sqlite3. */
export function instrumentBetterSqlite(Class: Constructor, probe: SqliteProbe): void {
  instrumentSync(Class, probe, "better-sqlite3", (db) => db.name);
}

/** Follows Node.js's own `node:sqlite`. */
export function instrumentNodeSqlite(sqlite: { DatabaseSync: Constructor }, probe: SqliteProbe): void {
  const at = (db: Database, prepare: Database["prepare"]) => {
    if (typeof db.location === "function") return db.location() ?? ":memory:";
    // Before Node.js 22.16 there was no `location`.
    return mainFile(db, prepare);
  };
  instrumentSync(sqlite.DatabaseSync, probe, "node:sqlite", at);
}

/** Follows libsql, which is what `@libsql/client` opens a file with. It does not say which. */
export function instrumentLibsql(Class: Constructor, probe: SqliteProbe): void {
  instrumentSync(Class, probe, "libsql", mainFile);
}

// -- sqlite3, which answers from another thread -------------------------------

type Callback = (this: unknown, err: Error | null, answer?: unknown) => unknown;
type Method = (this: object, ...args: unknown[]) => unknown;

interface Emitter {
  emit(event: string, ...rest: unknown[]): unknown;
}

interface Sqlite3 {
  Database: { prototype: Record<string, Method> };
  Statement: { prototype: Record<string, Method> };
}

/** A statement as it is made. */
interface Making {
  db: object;
  /** What to call once each of the things asked of it is answered. */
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
    for (const failed of its.asked) failed();
    its.asked.clear();
  };
  const watched = new WeakSet<object>();
  /** With no callback, a statement that is no SQL is told of as an event. */
  const watch = (statement: Emitter, its: Making) => {
    if (watched.has(statement)) return;
    watched.add(statement);
    const emit = statement.emit;
    statement.emit = function (this: unknown, event: string, ...rest: unknown[]) {
      if (event === "error") unanswered(its);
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
      if (quiet || !its || typeof sql !== "string") return original.apply(this, args);
      if (!madeBy.has(this)) madeBy.set(this, its);
      watch(this as Emitter, its);
      check(its.db, sql);
      const done = begin(its.db, sql);
      const failed = () => done(new Error(), 0);
      its.asked.add(failed);
      const tell: Callback = function (err, answer) {
        its.asked.delete(failed);
        done(err, err ? 0 : rowsOf.call(this, sql, answer));
      };
      if (method !== "each") return original.apply(this, answered(args, tell));
      // One callback for each row, and then one for the end.
      const functions = args.filter((arg) => typeof arg === "function") as Callback[];
      const values = args.filter((arg) => typeof arg !== "function");
      const row = functions[0] ? AsyncResource.bind(functions[0]) : () => {};
      return original.apply(this, [...values, row, answered(functions.slice(1), tell)[0]]);
    };
  }
  for (const method of ["run", "get", "all", "each", "map", "prepare"]) {
    const original = databases[method];
    if (!original) continue;
    databases[method] = function (...args) {
      if (quiet) return original.apply(this, args);
      const its: Making = { db: this, asked: new Set() };
      // This one hears that the statement is no SQL. What was asked of it
      // meanwhile is then never answered.
      const last = args[args.length - 1];
      if (typeof last === "function") {
        args[args.length - 1] = AsyncResource.bind(function (this: unknown, err: Error | null, ...rest: unknown[]) {
          if (err) unanswered(its);
          return (last as Callback).call(this, err, ...(rest as [unknown?]));
        });
      }
      const before = making;
      making = its;
      try {
        const answer = original.apply(this, args);
        if (method === "prepare" && answer && typeof answer === "object") {
          madeBy.set(answer, its);
          watch(answer as Emitter, its);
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
    return exec.apply(this, answered(args, (err) => done(err, 0)));
  };
}
