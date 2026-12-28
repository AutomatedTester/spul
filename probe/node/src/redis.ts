// What the probe does with the commands a service sends to Redis, by whichever
// client: each one that Redis answers is recorded, with its keys but never a
// value, and how many values the answer holds. Each is work until it is
// answered, but for a read that waits for something to come.
//
// Such a read waits by the session's clock: Redis is told to wait without
// end, and when the clock gets there, another connection has it give up.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { VirtualClock } from "./clock.ts";
import type { Trace } from "./http.ts";
import type { QueryBody } from "./pg.ts";
import type { Work } from "./work.ts";

/** What the instrumentation of a client needs from the rest of the probe. */
export interface RedisProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: QueryBody, trace: Trace | undefined): void;
  now(): number;
  clock: VirtualClock | undefined;
  own: { setTimeout: typeof setTimeout };
  /** Whether a key is a library's, which keeps what it does with it to itself. */
  quiet(key: string): boolean;
}

/** A command of the service's own. */
export interface Asked {
  statement: string;
  trace: Trace | undefined;
  started: number;
}

/** A read that waits, on a connection where nothing behind it is answered until it ends. */
interface Waiting {
  /** What is to be done once Redis gets to what comes behind it. */
  after: Array<() => void>;
}

/** What a client sends to set up its connection, or to find the servers of a cluster, whoever uses it. */
export const HOUSEKEEPING = new Set(["AUTH", "CLUSTER", "HELLO", "SELECT", "CLIENT", "INFO", "READONLY", "READWRITE", "ASKING", "QUIT", "RESET", "MONITOR", "SENTINEL"]);
/** Commands whose first argument is a part of their name. */
const CONTAINERS = new Set(["ACL", "COMMAND", "CONFIG", "FUNCTION", "LATENCY", "MEMORY", "MODULE", "OBJECT", "PUBSUB", "SCRIPT", "SLOWLOG", "XGROUP", "XINFO"]);

/** Where a command has the time that it waits at most, and how many ms its unit is. */
const LAST = new Set(["BLPOP", "BRPOP", "BRPOPLPUSH", "BLMOVE", "BZPOPMIN", "BZPOPMAX"]);
const FIRST = new Set(["BLMPOP", "BZMPOP"]);
/** The newer ones, which can have options after it. */
const AT = new Map([["BLMOVEM", 4], ["BZMOVE", 3]]);
export function waitOf(name: string, args: unknown[]): { at: number; ms: number } | undefined {
  const found = (at: number, unit: number) => ({ at, ms: Number(args[at]) * unit });
  if (LAST.has(name)) return found(args.length - 1, 1000);
  if (FIRST.has(name)) return found(0, 1000);
  const place = AT.get(name);
  if (place !== undefined) return found(place, 1000);
  if (name !== "XREAD" && name !== "XREADGROUP") return undefined;
  // Its options come before the streams, whose names can be anything. A
  // group's name can be too, and comes first.
  for (let at = name === "XREADGROUP" ? 3 : 0; at < args.length; at++) {
    const option = String(args[at]).toUpperCase();
    if (option === "STREAMS") return undefined;
    if (option === "BLOCK") return found(at + 1, 1);
    if (option === "COUNT") at++;
  }
  return undefined;
}

/** How many values an answer holds. */
function valuesOf(answer: unknown): number {
  if (answer === null || answer === undefined) return 0;
  if (Array.isArray(answer)) return answer.length;
  if (answer instanceof Map) return answer.size * 2;
  if (answer instanceof Set) return answer.size;
  if (typeof answer === "object" && !Buffer.isBuffer(answer) && !(answer instanceof String)) return Object.keys(answer).length * 2;
  return 1;
}

/**
 * How a statement goes: the command, with what belongs to its name, and the
 * keys. A script goes by the name that the client has for it, however it is sent.
 */
export function statementOf(name: string, args: unknown[], keys: string[], script: string | undefined): string {
  const words = script === undefined ? [name] : ["EVALSHA", script];
  if (CONTAINERS.has(name) && args[0] !== undefined) words.push(String(args[0]).toUpperCase());
  return [...words, ...keys].join(" ");
}

/** How long a read is asked to give up, in ms of real time, and how often. */
const PATIENCE = 5_000;
const ASK_EVERY = 10;


/**
 * Asks Redis to end a read, again and again until it has: the read may not
 * have got there yet. `ask` says whether Redis did.
 */
export async function untilEnded(probe: RedisProbe, waits: () => boolean, ask: () => Promise<boolean>): Promise<void> {
  for (let left = PATIENCE; waits(); left -= ASK_EVERY) {
    if (left <= 0) throw new Error("Redis does not know its connection");
    if (await ask()) return;
    await new Promise((resolve) => probe.own.setTimeout(resolve, ASK_EVERY));
  }
}

/** A read that waits, as `Commands.waits` follows it. */
export interface Read {
  /** Calls `fn` once the clock has moved on by `ms`, unless Redis is done with the read before that. */
  later(ms: number, fn: () => void): void;
  /** Redis is done with it, or the connection is. */
  done(): void;
}

/** Follows commands, on connections that the client tells apart by any object. */
export class Commands {
  /** The reads that wait on each connection, in the order Redis gets to them. */
  #lines = new WeakMap<object, Waiting[]>();
  #probe: RedisProbe;

  constructor(probe: RedisProbe) {
    this.#probe = probe;
  }

  record({ statement, trace, started }: Asked, database: string, answer: unknown): void {
    try {
      this.#probe.record({ kind: "query", database, statement, rows: valuesOf(answer), duration_ms: Math.max(0, this.#probe.now() - started) }, trace);
    } catch {
      // Recording never breaks the service.
    }
  }

  #work({ statement, trace }: Asked): () => void {
    return this.#probe.work.add({ kind: "message", id: `Redis: ${statement}`, ...(trace && { trace_id: trace.trace_id }) });
  }

  /** Calls `fn` once Redis gets to what is sent now: at once, unless a read waits before it. */
  #reached(connection: object, fn: () => void): void {
    const before = this.#lines.get(connection)?.at(-1);
    if (before) before.after.push(fn);
    else fn();
  }

  /** Follows a command that is work until it is answered. What it returns ends that. */
  busy(connection: object, asked: Asked): () => void {
    let over = false;
    let end = () => {};
    this.#reached(connection, () => {
      if (!over) end = this.#work(asked);
    });
    return () => {
      over = true;
      end();
    };
  }

  /** The clock that reads wait by, if there is one. */
  get clock(): VirtualClock | undefined {
    const { clock } = this.#probe;
    return clock?.released ? undefined : clock;
  }

  /**
   * Follows a read that waits for `ms` at most, or for good if that is 0. With
   * `giveUp`, Redis does not count the time itself: that has it end the read.
   */
  waits(connection: object, asked: Asked, ms: number, giveUp: ((waits: () => boolean) => Promise<void>) | undefined): Read {
    const { clock } = this;
    const line = this.#lines.get(connection) ?? [];
    this.#lines.set(connection, line);
    const mine: Waiting = { after: [] };
    const timers: object[] = [];
    let over = false;
    let end = () => {};
    const later = (ms: number, fn: () => void) => {
      if (clock && !over && ms > 0) timers.push(clock.setTimeout(fn, ms));
    };
    this.#reached(connection, () => {
      if (!giveUp) return;
      later(ms, () => {
        end = this.#work(asked);
        giveUp(() => !over).catch((e: unknown) => {
          end();
          process.emitWarning(`the Spul service probe could not end ${asked.statement} in time: ${String(e)}`);
        });
      });
    });
    line.push(mine);
    const done = () => {
      over = true;
      for (const it of timers) clock?.clear(it);
      const at = line.indexOf(mine);
      if (at >= 0) line.splice(at, 1);
      const before = at > 0 ? line[at - 1] : undefined;
      if (before) before.after.push(...mine.after);
      else for (const fn of mine.after) fn();
      end();
    };
    return { later, done };
  }
}
