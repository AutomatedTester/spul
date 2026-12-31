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
import type { Natives, VirtualClock } from "./clock.ts";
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

// A quoted text or name, which is kept as it is, or a run of whitespace. In
// text, a backslash takes the character after it with it.
const TOKENS = /'(?:[^'\\]|\\[^]|'')*'|"(?:[^"\\]|\\[^]|"")*"|`[^`]*`|[ \t\n\r\f\v]+/g;

/** A statement as the record keeps it: each run of whitespace outside quotes as one space, with none at either end. */
export function statementOf(text: string): string {
  return text.replace(TOKENS, (token) => (/^['"`]/.test(token) ? token : " ")).replace(/^ | $/g, "");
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
      else if (own(at, "getConnection", "releaseConnection", "query", "execute") || own(at, "getConnection", "_processNextPendingRequest")) instrumentPool(at as Proto);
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
  done(rows: number): void;
  failed(): void;
}

interface Follower {
  /** Counts a connection that is being opened as work, until what this returns is called. */
  opening(database: string): () => void;
  /** Counts a statement as work, and records it once it is done. */
  running(database: string, text: string): Running;
  /** Counts what `text` waits for, without a record. */
  waiting(database: string, text: string): () => void;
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
    waiting: (database, text) => add(`query ${database}: ${statementOf(text)}`),
    running(database, text) {
      const trace = probe.trace.getStore();
      const started = probe.now();
      const statement = statementOf(text);
      const end = add(`query ${database}: ${statement}`);
      let over = false;
      return {
        done(rows) {
          if (over) return;
          over = true;
          end();
          try {
            probe.record({ kind: "query", database, statement, rows, duration_ms: Math.max(0, probe.now() - started) }, trace);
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

// mysql2 --------------------------------------------------------------------

interface Command extends EventEmitter {
  sql?: string;
  statement?: { query?: string };
  onResult?: (error: unknown, ...rest: unknown[]) => unknown;
  _rows?: unknown[];
}

interface Connection extends EventEmitter {
  config: { database?: string; isServer?: boolean };
  stream: EventEmitter;
  constructor: { createQuery(sql: string, values: unknown[], callback: (error: unknown) => void, config: object): Command };
}

/**
 * Has whoever waits for one of a pool's connections go on where it asked, and
 * not where another gave one back. A pool's own `query` waits so too.
 */
function instrumentPool(proto: Proto): void {
  const getConnection = proto.getConnection!;
  proto.getConnection = function (...args) {
    return getConnection.apply(this, args.map(here));
  };
}

function instrumentMysql2(proto: Proto, follow: Follower): void {
  const { addCommand, query, execute, reset, changeUser } = proto as Record<"addCommand" | "query" | "execute" | "reset" | "changeUser", Any>;
  const databases = new WeakMap<object, string>();
  /** The statements each connection has yet to answer. */
  const open = new WeakMap<object, Set<() => void>>();
  /** The text a call was given, until its command is added. */
  let given: string | undefined;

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
    const running = follow.running(databases.get(connection) ?? (connection.config.database || NONE), text);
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
      for (const it of results) {
        const schema = (it as { stateChanges?: { schema?: unknown } } | undefined)?.stateChanges?.schema;
        if (typeof schema === "string") databases.set(connection, schema);
      }
      running.done(rowsOf(results) + streamed);
    });
  };

  proto.addCommand = function (this: Connection, command: Command, ...rest) {
    const text = given;
    given = undefined;
    if (!this.config?.isServer) {
      if (!open.has(this)) opens(this);
      else if ("_queryOptions" in command || "_executeOptions" in command) runs(this, command, text ?? command.sql ?? command.statement?.query ?? "");
      // The statement is prepared first, and then the same text is run.
      else given = text;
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
    return reset.apply(this, args);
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
  handleNewRows?: Any;
  _responseIndex?: number;
}

function instrumentMariadb(proto: Proto, probe: MysqlProbe, follow: Follower): void {
  const { connect, query } = proto as Record<"connect" | "query", Any>;
  /** The connections that are open: until then, the driver asks for things itself. */
  const open = new WeakSet<object>();
  /** The commands that have been seen: one can wait to be added again. */
  const seen = new WeakSet<object>();
  let ours = false;
  const databaseOf = (connection: { info?: { database?: string } }) => connection.info?.database || NONE;

  const runs = (connection: object, command: Parser) => {
    follow.tell(connection, (sql, failed) => {
      ours = true;
      try {
        query.call(connection, { sql, opts: {} }, () => {}, failed);
      } finally {
        ours = false;
      }
    });
    const running = follow.running(databaseOf(connection), command.sql!);
    let streamed = 0;
    if (command.inStream) {
      const { handleNewRows } = command;
      command.handleNewRows = function (row) {
        if (!isChanged(row)) streamed++;
        return handleNewRows!.call(this, row);
      };
    }
    const { resolve, reject } = command;
    const [resolved, rejected] = [here(resolve), here(reject)];
    command.resolve = function (value) {
      const its: unknown = command.opts?.metaAsArray && Array.isArray(value) ? value[0] : value;
      const results = command._responseIndex && Array.isArray(its) ? its : [its];
      running.done(rowsOf(results) + streamed);
      return resolved?.call(this, value);
    };
    command.reject = function (error) {
      running.failed();
      return rejected?.call(this, error);
    };
    // Those two are called in the next tick, if at all.
    command.once("end", () => process.nextTick(running.failed));
  };

  const add = (connection: object, command: Parser, waits: boolean) => {
    if (seen.has(command)) return;
    seen.add(command);
    if (ours || typeof command.sql !== "string" || !(waits || open.has(connection))) return;
    if ("conn" in command) {
      // It is only prepared. What runs it is added once that has been told.
      const end = follow.waiting(databaseOf(connection), command.sql);
      command.once("end", () => probe.own.setImmediate(end));
      command.resolve = here(command.resolve);
      command.reject = here(command.reject);
    } else {
      runs(connection, command);
    }
  };
  for (const name of ["addCommandQueue", "addCommandEnable", "addCommandEnablePipeline"]) {
    const method = proto[name]!;
    proto[name] = function (command: Parser, ...rest) {
      add(this, command, name === "addCommandQueue");
      return method.call(this, command, ...rest);
    };
  }
  proto.connect = function (...args) {
    const end = follow.opening(databaseOf(this));
    return connect.apply(this, args).then(
      (it: unknown) => {
        open.add(this);
        end();
        return it;
      },
      (e: unknown) => {
        end();
        throw e;
      },
    );
  };
  for (const name of ["reset", "changeUser"]) {
    const method = proto[name];
    if (!method) continue;
    proto[name] = function (...args) {
      follow.forget(this);
      return method.apply(this, args);
    };
  }
}
