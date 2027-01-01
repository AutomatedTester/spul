// The statements a service runs on MySQL or MariaDB, through mysql2 or
// MariaDB's own driver: each one that succeeds is recorded, in the trace of
// the request it serves, as the app wrote it, before the driver puts values
// in. Each is work while it runs, and so is opening a connection.
//
// SQL reads the session's clock: before a statement, its connection is told
// the time, if that is another than the one it was told last.
//
// Both drivers hand all that a connection does to one method, `addCommand`.
// Their connections and pools are `EventEmitter`s, so each kind is found as
// the first is made, whether it was loaded by `require` or `import`, or is
// inside a bundle. A name can be cut short there, so what a command is shows
// in what it holds.
//
// The look at each emitter runs in constructors of the service's own classes
// too: nothing may be thrown there.

import { AsyncResource } from "node:async_hooks";
import { EventEmitter, errorMonitor } from "node:events";
import { onRealTime, type Natives, type VirtualClock } from "./clock.ts";
import type { QueryProbe } from "./pg.ts";

/** What the instrumentation needs from the rest of the probe. */
export interface MysqlProbe extends QueryProbe {
  clock: VirtualClock | undefined;
  own: Natives;
  escaped(api: string, detail?: string): void;
}

type Any = (this: any, ...args: any[]) => any;
type Proto = Record<string, Any>;

/** The last second a server's clock can be told, in January 2038. */
const LAST_SECOND = 2 ** 31 - 1;
/** The database of a connection that has none. */
const NONE = "(none)";

/** What is not copied as it is: the start of a quoted text or name, or a run of whitespace. */
const MARK = /['"`]|[ \t\n\r\f\v]+/g;
/** What matters inside quotes. In text, a backslash takes the character after it with it. */
const INSIDE: Record<string, RegExp> = { "'": /['\\]/g, '"': /["\\]/g, "`": /`/g };

/** Where what starts with the quote at `start` ends, or just after the quote if it never does. */
function quoted(text: string, start: number): number {
  const quote = text[start]!;
  const inside = INSIDE[quote]!;
  for (let at = start + 1; ; ) {
    inside.lastIndex = at;
    const found = inside.exec(text);
    if (!found) return start + 1;
    at = found.index + 1;
    if (found[0] === "\\" || text[at] === quote) at++;
    else return at;
  }
}

/**
 * A statement as the record keeps it: each run of whitespace outside quotes as
 * one space, with none at either end. One expression for all of it would run
 * out of stack on a quoted text of some megabytes.
 */
export function statementOf(text: string): string {
  let kept = "";
  let from = 0;
  for (let found; (MARK.lastIndex = from), (found = MARK.exec(text)); ) {
    const space = /\s/.test(found[0][0]!);
    const end = space ? MARK.lastIndex : quoted(text, found.index);
    kept += text.slice(from, space ? found.index : end) + (space ? " " : "");
    from = end;
  }
  return (kept + text.slice(from)).replace(/^ | $/g, "");
}

/** What a server says of a statement that returns no rows. */
interface Changed {
  affectedRows: number | bigint;
}
const isChanged = (it: unknown): it is Changed => typeof it === "object" && it !== null && !Array.isArray(it) && "affectedRows" in it && "insertId" in it;

/** How many rows came or changed, in all of a statement's results. */
function rowsOf(results: unknown[]): number {
  return results.reduce((n: number, it) => n + (Array.isArray(it) ? it.length : isChanged(it) ? Number(it.affectedRows) : 0), 0);
}

const own = (proto: object, ...names: string[]) => names.every((name) => typeof Object.getOwnPropertyDescriptor(proto, name)?.value === "function");

/** Instruments the connections of mysql2 and of MariaDB's driver, as the first of each is made. */
export function findMysql(probe: MysqlProbe): void {
  const follow = follower(probe);
  const emitter = EventEmitter as unknown as { init: (this: object, ...args: unknown[]) => void };
  const init = emitter.init;
  const seen = new WeakSet<object>();
  const look = (made: object) => {
    for (let at = Object.getPrototypeOf(made) as object | null; at && at !== EventEmitter.prototype && !seen.has(at); at = Object.getPrototypeOf(at) as object | null) {
      seen.add(at);
      if (own(at, "addCommand", "_addCommandClosedState", "query", "execute")) instrumentMysql2(at as Proto, follow);
      else if (own(at, "getConnection", "releaseConnection", "query", "execute") || own(at, "getConnection", "_processNextPendingRequest") || own(at, "getConnection", "_doAcquire")) instrumentPool(at as Proto, follow);
      else if (own(at, "addCommandQueue", "addCommandEnable", "addCommandEnablePipeline", "query")) instrumentMariadb(at as Proto, probe, follow);
    }
  };
  emitter.init = function (...args) {
    try {
      look(this);
    } catch (e) {
      process.emitWarning(`the Spul service probe could not instrument a MySQL driver: ${String(e)}`);
    }
    return init.apply(this, args);
  };
}

/** What becomes of one statement: whichever is called first counts. */
interface Running {
  /** `database` is the connection's as the statement ran, where that can be another than as it was asked for. */
  done(rows: number, database?: string): void;
  failed(): void;
}

interface Follower {
  /** Counts a connection that is being opened as work, until what this returns is called. */
  opening(database: string): () => void;
  /** Counts a statement as work, and records it once it is done. */
  running(database: string, text: string): Running;
  /** Counts as work what a statement waits for, without a record, until just after what this returns is called. */
  waiting(what: string): () => void;
  /** Tells a connection the time with `send`, if it has to be. */
  tell(connection: object, send: (sql: string, failed: () => void) => void): void;
  /** The connection's session starts anew: it knows no time. */
  forget(connection: object): void;
}

function follower(probe: MysqlProbe): Follower {
  const told = new WeakMap<object, number>();
  const add = (id: string) => {
    const trace = probe.trace.getStore();
    return probe.work.add(trace ? { kind: "message", id, trace_id: trace.trace_id } : { kind: "message", id });
  };
  return {
    opening: (database) => add(`connect ${database}`),
    waiting(what) {
      const end = add(what);
      // What waited has asked for its statement by then.
      return () => void probe.own.setImmediate(end);
    },
    running(database, text) {
      const trace = probe.trace.getStore();
      const started = probe.now();
      const statement = statementOf(text);
      const end = add(`query ${database}: ${statement}`);
      let over = false;
      return {
        done(rows, at = database) {
          if (over) return;
          over = true;
          end();
          try {
            probe.record({ kind: "query", database: at, statement, rows, duration_ms: Math.max(0, probe.now() - started) }, trace);
          } catch {
            // Recording never breaks the service.
          }
        },
        failed() {
          over = true;
          end();
        },
      };
    },
    tell(connection, send) {
      const { clock } = probe;
      if (!clock || clock.released) return;
      const wanted = clock.now / 1000;
      // To the server, 0 is the real time.
      const seconds = Number(Math.min(Math.max(wanted, 1), LAST_SECOND).toFixed(6));
      if (wanted < 1 || wanted > LAST_SECOND) probe.escaped("SET timestamp", "MySQL and MariaDB have no time before 1970 or after 19 January 2038");
      if (told.get(connection) === seconds) return;
      told.set(connection, seconds);
      send(`SET timestamp = ${seconds}`, () => told.delete(connection));
    },
    forget: (connection) => void told.delete(connection),
  };
}

/** Has a callback go on where it was given, and not where the connection was opened. */
const here = <T>(callback: T): T => (typeof callback === "function" ? (AsyncResource.bind(callback as () => void) as T) : callback);

/** Has the callbacks among `args` go on where they were given, and counts what they wait for as work. */
function until(follow: Follower, what: string, args: unknown[]): unknown[] {
  if (!args.some((it) => typeof it === "function")) return args;
  const end = follow.waiting(what);
  return args.map((it) => {
    if (typeof it !== "function") return it;
    return here(function (this: unknown, ...answer: unknown[]) {
      end();
      return it.apply(this, answer);
    });
  });
}

/** The timers that these methods set are the driver's own. Where it is bundled, no path of its files says so. */
function keepsRealTime(proto: Proto, ...names: string[]): void {
  for (const name of names) {
    const method = proto[name];
    if (method) proto[name] = function (...args) {
      return onRealTime(() => method.apply(this, args));
    };
  }
}

// mysql2 --------------------------------------------------------------------

interface Command extends EventEmitter {
  sql?: string;
  query?: string;
  statement?: { query?: string };
  onResult?: ((error: unknown, ...rest: unknown[]) => unknown) | undefined;
  _rows?: unknown[];
}

interface Connection extends EventEmitter {
  config: { database?: string; isServer?: boolean };
  stream: EventEmitter;
  constructor: { createQuery(sql: string, values: unknown[], callback: (error: unknown) => void, config: object): Command };
}

/**
 * Has whoever waits for one of a pool's connections go on where it asked, and
 * not where another gave one back. A pool's own `query` waits so too. The wait
 * is work: the pool may first ask whether the connection still answers.
 */
function instrumentPool(proto: Proto, follow: Follower): void {
  const getConnection = proto.getConnection!;
  proto.getConnection = function (...args) {
    if (args.some((it) => typeof it === "function")) return getConnection.apply(this, until(follow, "connect (pool)", args));
    // MariaDB's driver before 3.5 answers with a promise, whose waiters go on where they asked.
    const end = follow.waiting("connect (pool)");
    const given = getConnection.apply(this, args);
    Promise.resolve(given).then(end, end);
    return given;
  };
  keepsRealTime(proto, "_removeIdleTimeoutConnections", "_startConnectionReaping", "_startReaping", "_scheduleNextTimeoutCheck", "_scheduleRetryWithBackoff", "_handleConnectionCreationError", "_startLeakDetection", "_checkLeak");
}

function instrumentMysql2(proto: Proto, follow: Follower): void {
  const { addCommand, query, execute, reset, changeUser } = proto as Record<"addCommand" | "query" | "execute" | "reset" | "changeUser", Any>;
  const databases = new WeakMap<object, string>();
  /** The statements each connection has yet to answer. */
  const open = new WeakMap<object, Set<() => void>>();
  /** The text a call was given, until its command is added. */
  let given: string | undefined;

  const databaseOf = (connection: Connection) => databases.get(connection) ?? (connection.config.database || NONE);

  const opens = (connection: Connection) => {
    const waiting = new Set<() => void>();
    open.set(connection, waiting);
    const end = follow.opening(connection.config.database || NONE);
    connection.once("connect", end);
    connection.once(errorMonitor, end);
    // Nobody is told of a statement without a callback whose connection goes.
    connection.stream.once("close", () => {
      end();
      for (const failed of [...waiting]) failed();
    });
  };

  const runs = (connection: Connection, command: Command, text: string) => {
    follow.tell(connection, (sql, failed) => {
      const set = connection.constructor.createQuery(sql, [], (error) => error && failed(), connection.config);
      addCommand.call(connection, set);
    });
    const waiting = open.get(connection)!;
    const running = follow.running(databaseOf(connection), text);
    const failed = () => {
      waiting.delete(failed);
      running.failed();
    };
    waiting.add(failed);
    let streamed = 0;
    const callback = command.onResult;
    if (typeof callback === "function") {
      const bound = here(callback);
      command.onResult = function (this: unknown, error, ...rest) {
        if (error) failed();
        return bound.call(this, error, ...rest);
      };
    } else {
      command.once(errorMonitor, failed);
      command.on("result", (it: unknown) => {
        if (!isChanged(it)) streamed++;
      });
    }
    command.once("end", () => {
      waiting.delete(failed);
      const results = command._rows ?? [];
      // It has ended without an answer if it could not be prepared.
      if (results.length === 0) return running.failed();
      // Those before it have run by now, and one can have been a USE.
      const database = databaseOf(connection);
      for (const it of results) {
        const schema = (it as { stateChanges?: { schema?: unknown } } | undefined)?.stateChanges?.schema;
        if (typeof schema === "string") databases.set(connection, schema);
      }
      running.done(rowsOf(results) + streamed, database);
    });
  };

  /** It is only prepared. What runs it is asked for once that has been told. */
  const prepares = (connection: Connection, command: Command) => {
    const waiting = open.get(connection)!;
    const end = follow.waiting(`query ${databaseOf(connection)}: ${statementOf(command.query ?? "")}`);
    const over = () => {
      waiting.delete(over);
      end();
    };
    waiting.add(over);
    command.onResult = here(command.onResult);
    command.once("end", over);
    command.once(errorMonitor, over);
  };

  proto.addCommand = function (this: Connection, command: Command, ...rest) {
    const text = given;
    given = undefined;
    if (!this.config?.isServer) {
      if (!open.has(this)) opens(this);
      else if ("_queryOptions" in command || "_executeOptions" in command) runs(this, command, text ?? command.sql ?? command.statement?.query ?? "");
      // The statement is prepared first, and then the same text is run.
      else {
        given = text;
        if (text === undefined && "options" in command && "query" in command) prepares(this, command);
      }
    }
    return addCommand.call(this, command, ...rest);
  };
  const withText = (method: Any): Any =>
    function (sql, ...rest) {
      const text: unknown = typeof sql === "object" && sql !== null ? sql.sql : sql;
      given = typeof text === "string" ? text : undefined;
      try {
        return method.call(this, sql, ...rest.map(here));
      } finally {
        given = undefined;
      }
    };
  proto.query = withText(query);
  proto.execute = withText(execute);
  proto.reset = function (...args) {
    follow.forget(this);
    return reset.apply(this, until(follow, "reset", args));
  };
  proto.changeUser = function (...args) {
    follow.forget(this);
    databases.delete(this);
    return changeUser.apply(this, args);
  };
}

// MariaDB's own driver -------------------------------------------------------

interface Parser extends EventEmitter {
  sql?: string;
  resolve: Any | null;
  reject: Any | null;
  opts?: { metaAsArray?: boolean };
  inStream?: object;
  /** Of one that is only prepared, and of one that runs such a one. */
  placeHolderIndex?: object;
  prepare?: { _placeHolderIndex?: object } | null;
  handleNewRows?: Any;
  _responseIndex?: number;
}

interface MariadbConnection {
  addCommand: Any;
  info?: { database?: string };
}

function instrumentMariadb(proto: Proto, probe: MysqlProbe, follow: Follower): void {
  const { connect, query, destroy, clear, importFile } = proto as Record<"connect" | "query" | "destroy" | "clear" | "importFile", Any>;
  /** The connections that are open: until then, the driver asks for things itself. */
  const open = new WeakSet<object>();
  /** The connections that the driver makes for itself, to end a statement of another. */
  const its = new WeakSet<object>();
  /** The commands that have been seen: one can wait to be added again. */
  const seen = new WeakSet<object>();
  /** Has a command that waits for an import go on where it was asked for. */
  const asked = new WeakMap<object, (fn: () => void) => void>();
  /** What each connection has yet to answer. */
  const waiting = new WeakMap<object, Set<() => void>>();
  /** The text of a prepared statement with named placeholders, which the driver replaces, by where those are. */
  const texts = new WeakMap<object, string>();
  /** Whether the driver, or this, asks for something itself. */
  let ours = false;
  let destroying = false;
  const databaseOf = (connection: Pick<MariadbConnection, "info">) => connection.info?.database || NONE;
  const ask = <T>(fn: () => T): T => {
    const was = ours;
    ours = true;
    try {
      return fn();
    } finally {
      ours = was;
    }
  };

  /** Has `over` called, once, when the command ends, or the connection without an answer to it. */
  const waits = (connection: object, command: EventEmitter, over: () => void) => {
    const all = waiting.get(connection) ?? new Set();
    waiting.set(connection, all.add(over));
    command.once("end", () => all.delete(over));
  };
  /** The driver drops what a connection that ends has not answered, and tells nobody. */
  const ends = (connection: object) => {
    const all = waiting.get(connection);
    waiting.delete(connection);
    // An answer that it has can still be on its way.
    if (all?.size) probe.own.setImmediate(() => all.forEach((over) => over()));
  };

  const runs = (connection: MariadbConnection, command: Parser, method: Any) => {
    follow.tell(connection, (sql, failed) => {
      // The same way as the statement: during an import, others wait.
      const { addCommand } = connection;
      connection.addCommand = method;
      try {
        ask(() => query.call(connection, { sql, opts: {} }, () => {}, failed));
      } finally {
        connection.addCommand = addCommand;
      }
    });
    const named = command.prepare?._placeHolderIndex;
    const running = follow.running(databaseOf(connection), (named && texts.get(named)) ?? command.sql!);
    let streamed = 0;
    if (command.inStream) {
      const { handleNewRows } = command;
      command.handleNewRows = function (row) {
        if (!isChanged(row)) streamed++;
        return handleNewRows!.call(this, row);
      };
    }
    // Those before it have run when it ends, and one can have been a USE.
    let database: string | undefined;
    const { resolve, reject } = command;
    const [resolved, rejected] = [here(resolve), here(reject)];
    command.resolve = function (value) {
      const its: unknown = command.opts?.metaAsArray && Array.isArray(value) ? value[0] : value;
      const results = command._responseIndex && Array.isArray(its) ? its : [its];
      running.done(rowsOf(results) + streamed, database);
      return resolved?.call(this, value);
    };
    command.reject = function (error) {
      running.failed();
      return rejected?.call(this, error);
    };
    waits(connection, command, running.failed);
    command.once("end", () => {
      database = databaseOf(connection);
      // Those two are called in the next tick, if at all.
      process.nextTick(running.failed);
    });
  };

  const add = (connection: MariadbConnection, command: Parser, method: Any, queued: boolean) => {
    if (seen.has(command)) return;
    // It waits for an import to end, and is added again then.
    if (queued && open.has(connection)) return void asked.set(command, AsyncResource.bind((fn: () => void) => fn()));
    seen.add(command);
    if (ours || its.has(connection) || typeof command.sql !== "string" || !(queued || open.has(connection))) return;
    if ("conn" in command) {
      // It is only prepared. What runs it is added once that has been told.
      const { sql } = command;
      const end = follow.waiting(`query ${databaseOf(connection)}: ${statementOf(sql)}`);
      waits(connection, command, end);
      command.once("end", () => {
        if (command.placeHolderIndex) texts.set(command.placeHolderIndex, sql);
        end();
      });
      command.resolve = here(command.resolve);
      command.reject = here(command.reject);
    } else {
      (asked.get(command) ?? ((fn) => fn()))(() => runs(connection, command, method));
    }
  };
  for (const name of ["addCommandQueue", "addCommandEnable", "addCommandEnablePipeline"]) {
    const method = proto[name]!;
    proto[name] = function (command: Parser, ...rest) {
      add(this, command, method, name === "addCommandQueue");
      return method.call(this, command, ...rest);
    };
  }
  proto.connect = function (...args) {
    if (destroying) its.add(this);
    const end = follow.opening(databaseOf(this));
    return connect.apply(this, args).then(
      (it: unknown) => {
        open.add(this);
        end();
        return it;
      },
      (e: unknown) => {
        end();
        ends(this);
        throw e;
      },
    );
  };
  proto.destroy = function (...args) {
    destroying = true;
    try {
      return destroy.apply(this, args);
    } finally {
      destroying = false;
    }
  };
  proto.clear = function (...args) {
    ends(this);
    return clear.apply(this, args);
  };
  for (const name of ["reset", "changeUser"]) {
    const method = proto[name];
    if (!method) continue;
    proto[name] = function (...args) {
      follow.forget(this);
      return method.apply(this, until(follow, name, args));
    };
  }
  if (importFile) {
    proto.importFile = function (...args) {
      const given = until(follow, "import", args);
      return ask(() => importFile.apply(this, given));
    };
  }
  // What the driver sets for a new session, and again after a reset.
  for (const name of ["handleCharset", "handleTimezone", "_setSessionTimezone", "executeInitQuery", "executeSessionTimeout", "executeSessionVariableQuery"]) {
    const method = proto[name];
    if (method) proto[name] = function (...args) {
      return ask(() => method.apply(this, args));
    };
  }
  keepsRealTime(proto, "streamInitSocket", "ping");
}
