// The queries a service runs through the pg driver: each one that
// succeeds is recorded, in the trace of the request it serves, with its
// statement as the driver sends it (each run of whitespace as one space),
// the rows it returned or changed, and how long it took. Each query is
// work, a message sent and not yet answered, while it runs, and so is
// opening a connection, which a query made through a `Pool` may wait for.

import { AsyncResource, type AsyncLocalStorage } from "node:async_hooks";
import type { Trace } from "./http.ts";
import type { Work } from "./work.ts";

export interface QueryBody {
  kind: "query";
  database: string;
  statement: string;
  rows: number;
  duration_ms: number;
}

/** What the instrumentation needs from the rest of the probe. */
export interface QueryProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: QueryBody, trace: Trace | undefined): void;
  now(): number;
  /** Whether what `client` is about to do, connect or run a statement, is a library's own, which is left out. */
  quiet?(client: object): boolean;
  /** Runs `open` as if nobody asked for it. */
  unasked?<T>(open: () => T): T;
}

interface Result {
  rowCount?: number | null;
  rows?: unknown[];
}

type Connect = (this: PgClient, callback?: (this: unknown, err: unknown, ...rest: unknown[]) => unknown) => unknown;
type Query = (this: PgClient, ...args: unknown[]) => unknown;

interface PgClient {
  database?: string;
  connectionParameters?: { database?: string };
  once?(event: "end", listener: () => void): unknown;
  off?(event: "end", listener: () => void): unknown;
}

// A quoted literal or name, which is kept as it is, or a run of whitespace.
const TOKENS = /'(?:[^']|'')*'|"(?:[^"]|"")*"|[ \t\n\r\f\v]+/g;

/**
 * A statement as the record keeps it: each run of whitespace outside
 * quotes as one space, with none at either end.
 */
export function statementOf(text: string): string {
  return text.replace(TOKENS, (token) => (token[0] === "'" || token[0] === '"' ? token : " ")).replace(/^ | $/g, "");
}

function rowsOf(res: unknown): number {
  if (Array.isArray(res)) return res.reduce((n: number, r) => n + rowsOf(r), 0);
  const r = res as Result | undefined;
  return r?.rowCount ?? r?.rows?.length ?? 0;
}

/**
 * Has whoever waits for one of a pool's connections go on where it asked for
 * it, and not where another gave one back. `Pool.query` waits so too. The
 * method is that of pg-pool, which pg's own `Pool` extends.
 */
function instrumentPool(pool: { prototype: object }): void {
  let proto: object | null = pool.prototype;
  while (proto && !Object.hasOwn(proto, "connect")) proto = Object.getPrototypeOf(proto) as object | null;
  if (!proto) return;
  const its = proto as { connect: (...args: unknown[]) => unknown };
  const connect = its.connect;
  its.connect = function (callback, ...rest) {
    return connect.call(this, typeof callback === "function" ? AsyncResource.bind(callback as () => void) : callback, ...rest);
  };
}

function databaseOf(client: PgClient): string {
  return client.database || client.connectionParameters?.database || "postgres";
}

function itemOf(id: string, trace: Trace | undefined): Parameters<Work["add"]>[0] {
  return trace ? { kind: "message", id, trace_id: trace.trace_id } : { kind: "message", id };
}

/** Wraps `Client.prototype.connect` and `query`, which pg's `Pool` uses too. */
export function instrumentPg(pg: { Client: { prototype: object }; Pool?: { prototype: object } }, probe: QueryProbe): void {
  if (pg.Pool) instrumentPool(pg.Pool);
  const proto = pg.Client.prototype as { connect: Connect; query: Query };
  const connect = proto.connect;
  proto.connect = function (this: PgClient, callback) {
    if (probe.quiet?.(this)) {
      // What a connection tells later comes where it was opened, and another
      // may use it by then: only whoever waits for it goes on as the library.
      const waiting = typeof callback === "function" ? AsyncResource.bind(callback) : callback;
      const open = () => connect.call(this, waiting);
      return probe.unasked ? probe.unasked(open) : open();
    }
    const ended = probe.work.add(itemOf(`connect ${databaseOf(this)}`, probe.trace.getStore()));
    // pg says no more of a connection whose client is ended meanwhile.
    this.once?.("end", ended);
    const end = () => {
      this.off?.("end", ended);
      ended();
    };
    let opened: unknown;
    try {
      if (typeof callback === "function") {
        return connect.call(this, function (this: unknown, ...answer) {
          // Pool sends its query from here: end after it, so the two overlap.
          try {
            return callback.apply(this, answer);
          } finally {
            end();
          }
        });
      }
      opened = connect.call(this);
    } catch (e) {
      end();
      throw e;
    }
    if (typeof (opened as Promise<unknown> | undefined)?.then !== "function") {
      end();
      return opened;
    }
    return (opened as Promise<unknown>).then(
      (client) => {
        end();
        return client;
      },
      (e: unknown) => {
        end();
        throw e;
      },
    );
  };
  const query = proto.query;
  proto.query = function (this: PgClient, ...args: unknown[]) {
    const config = args[0] as { text?: unknown; submit?: unknown } | string | null | undefined;
    // A submittable (a cursor, a stream) answers through its own events.
    if (config === null || config === undefined || (typeof config === "object" && typeof config.submit === "function")) {
      return query.apply(this, args);
    }
    const text = typeof config === "string" ? config : config.text;
    if (typeof text !== "string" || probe.quiet?.(this)) return query.apply(this, args);
    const trace = probe.trace.getStore();
    const started = probe.now();
    const database = databaseOf(this);
    const end = probe.work.add(itemOf(`query ${database}: ${statementOf(text)}`, trace));
    const done = (res: unknown) => {
      end();
      try {
        const duration = Math.max(0, probe.now() - started);
        probe.record({ kind: "query", database, statement: statementOf(text), rows: rowsOf(res), duration_ms: duration }, trace);
      } catch {
        // Recording never breaks the service.
      }
    };
    if (typeof config === "object" && typeof (config as { callback?: unknown }).callback === "function") {
      // The callback in the config: pg answers through it, and returns nothing.
      const callback = AsyncResource.bind((config as { callback: (this: unknown, err: unknown, res?: unknown) => unknown }).callback);
      args[0] = {
        ...config,
        callback(this: unknown, err: unknown, res?: unknown) {
          if (err) end();
          else done(res);
          return callback.call(this, err, res);
        },
      };
    }
    const at = typeof args[1] === "function" ? 1 : typeof args[2] === "function" ? 2 : -1;
    if (at >= 0) {
      // The answer comes where the connection was opened.
      const callback = AsyncResource.bind(args[at] as (this: unknown, err: unknown, res?: unknown) => unknown);
      args[at] = function (this: unknown, err: unknown, res?: unknown) {
        if (err) end();
        else done(res);
        return callback.call(this, err, res);
      };
      try {
        return query.apply(this, args);
      } catch (e) {
        end();
        throw e;
      }
    }
    let result: unknown;
    try {
      result = query.apply(this, args);
    } catch (e) {
      end();
      throw e;
    }
    if (args[0] !== config) return result;
    if (result && typeof (result as Promise<unknown>).then === "function") {
      return (result as Promise<unknown>).then(
        (res) => {
          done(res);
          return res;
        },
        (e: unknown) => {
          end();
          throw e;
        },
      );
    }
    end();
    return result;
  };
}
