// The queries a service runs through the pg driver: each one that
// succeeds is recorded, in the trace of the request it serves, with its
// statement as the driver sends it (each run of whitespace as one space),
// the rows it returned or changed, and how long it took. Each query is
// work, a message sent and not yet answered, while it runs.

import type { AsyncLocalStorage } from "node:async_hooks";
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
  /** Whether the statement about to run on `client` is a library's own, which is left out. */
  quiet?(client: object): boolean;
}

interface Result {
  rowCount?: number | null;
  rows?: unknown[];
}

type Query = (this: PgClient, ...args: unknown[]) => unknown;

interface PgClient {
  database?: string;
  connectionParameters?: { database?: string };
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

/** Wraps `Client.prototype.query`, which pg's `Pool` uses too. */
export function instrumentPg(pg: { Client: { prototype: object } }, probe: QueryProbe): void {
  const proto = pg.Client.prototype as { query: Query };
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
    const database = this.database || this.connectionParameters?.database || "postgres";
    const item: Parameters<Work["add"]>[0] = { kind: "message", id: `query ${database}: ${statementOf(text)}` };
    if (trace) item.trace_id = trace.trace_id;
    const end = probe.work.add(item);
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
      const callback = (config as { callback: (this: unknown, err: unknown, res?: unknown) => unknown }).callback;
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
      const callback = args[at] as (this: unknown, err: unknown, res?: unknown) => unknown;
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
