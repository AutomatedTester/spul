// The commands a service sends to Redis through ioredis: each one that
// Redis answers is recorded, in the trace of the request it serves, with its
// keys but never a value, and how many values the answer holds. Each is work
// until it is answered, but for a read that waits for something to come.
//
// Such a read waits by the session's clock: Redis is told to wait without
// end, and when the clock gets there, another connection has it give up.
//
// What the client and a queue library (BullMQ) ask for themselves is neither.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { VirtualClock } from "./clock.ts";
import type { Trace } from "./http.ts";
import type { QueryBody } from "./pg.ts";
import type { Work } from "./work.ts";

/** What the instrumentation needs from the rest of the probe. */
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

interface Command {
  name: string;
  args: unknown[];
  promise: Promise<unknown>;
  resolve(value: unknown): void;
  reject(error: Error): void;
  getKeys(): unknown[];
  setTimeout?(ms: number): void;
  setBlockingTimeout?(ms: number): void;
  extendTimeout?(ms: number): void;
  extractBlockingTimeout?(): unknown;
}

type Scripts = Record<string, { sha: string; lua: string }>;

interface Client {
  options: { host?: string; port?: number; path?: string | null };
  stream?: { localPort?: number };
  scriptsSet?: Scripts;
  sendCommand(command: Command, stream?: unknown, node?: unknown): unknown;
  on(event: string, listener: () => void): void;
  duplicate(options: object): Client & { call(...args: string[]): Promise<unknown>; disconnect(): void };
}

/** What of ioredis is used. Before version 5 the client is all that it exports, with the rest on it. */
export interface RedisModules {
  Redis?: { prototype: object };
  prototype?: object;
  Pipeline: { prototype: object };
  Cluster?: { prototype: object };
}

/** A command of the service's own. */
interface Asked {
  statement: string;
  trace: Trace | undefined;
  started: number;
}

/** A read that waits, on a connection where nothing behind it is answered until it ends. */
interface Waiting {
  /** What is to be done once Redis gets to what comes behind it. */
  after: Array<() => void>;
}

/** What a transaction has asked for so far, and whether Redis knows of it. */
interface Transaction {
  asked: Array<Asked | undefined>;
  begun: boolean;
}

/** What a client sends to set up its connection, or to find a cluster's nodes, whoever uses it. */
const HOUSEKEEPING = new Set(["AUTH", "CLUSTER", "HELLO", "SELECT", "CLIENT", "INFO", "READONLY", "READWRITE", "ASKING", "QUIT", "RESET", "MONITOR"]);
const SUBSCRIPTION = /^[PS]?(?:UN)?SUBSCRIBE$/;
/** Commands whose first argument is a part of their name. */
const CONTAINERS = new Set(["ACL", "COMMAND", "CONFIG", "FUNCTION", "LATENCY", "MEMORY", "MODULE", "OBJECT", "PUBSUB", "SCRIPT", "SLOWLOG", "XGROUP", "XINFO"]);

/** Where a command has the time that it waits at most, and how many ms its unit is. */
const LAST = new Set(["BLPOP", "BRPOP", "BRPOPLPUSH", "BLMOVE", "BZPOPMIN", "BZPOPMAX"]);
const FIRST = new Set(["BLMPOP", "BZMPOP"]);
function waitOf(name: string, args: unknown[]): { at: number; ms: number } | undefined {
  const found = (at: number, unit: number) => ({ at, ms: Number(args[at]) * unit });
  if (LAST.has(name)) return found(args.length - 1, 1000);
  if (FIRST.has(name)) return found(0, 1000);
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
  return 1;
}

/** The options of the connection that ends reads, over those of the client whose reads they are. */
const HELPER = {
  keyPrefix: "",
  lazyConnect: false,
  enableOfflineQueue: true,
  enableReadyCheck: false,
  enableAutoPipelining: false,
  maxRetriesPerRequest: 0,
  retryStrategy: () => null,
  commandTimeout: undefined,
  blockingTimeout: undefined,
  socketTimeout: undefined,
};
/** How long a read is asked to give up, in ms of real time, and how often. */
const PATIENCE = 5_000;
const ASK_EVERY = 10;

/** Patches ioredis's client. Throws when this version has not got what is used. */
export function instrumentIoredis({ Redis, prototype, Pipeline, Cluster }: RedisModules, probe: RedisProbe): void {
  const proto = (Redis?.prototype ?? prototype) as { sendCommand?: Client["sendCommand"] } | undefined;
  const pipeline = Pipeline?.prototype as { sendCommand?: (command: Command) => unknown } | undefined;
  const { sendCommand } = proto ?? {};
  const add = pipeline?.sendCommand;
  if (!proto || !pipeline || !sendCommand || !add) throw new Error("this version sends its commands another way");

  // A pipeline and a cluster send their commands later, maybe for others as
  // well, and a cluster by clients that know nothing of its scripts.
  const askedIn = new WeakMap<Command, { trace: Trace | undefined; scripts: Scripts | undefined }>();
  const note = (command: Command, scripts: Scripts | undefined) => {
    if (!askedIn.has(command)) askedIn.set(command, { trace: probe.trace.getStore(), scripts });
  };
  pipeline.sendCommand = function (this: { redis?: Client }, command) {
    note(command, this.redis?.scriptsSet);
    return add.call(this, command);
  };
  const cluster = Cluster?.prototype as { sendCommand?: Client["sendCommand"] } | undefined;
  const route = cluster?.sendCommand;
  if (cluster && route) {
    cluster.sendCommand = function (this: Client, command, ...rest) {
      note(command, this.scriptsSet);
      return route.call(this, command, ...rest);
    };
  }

  /** Those under way: a client sends a command again after it had to connect again. */
  const underWay = new WeakSet<Command>();
  /** The transaction that a client has open. */
  const open = new WeakMap<Client, Transaction>();
  const watched = new WeakSet<Client>();
  /** The reads that wait on each connection, in the order Redis gets to them. */
  const lines = new WeakMap<Client, Waiting[]>();
  /** The connections that are the probe's. */
  const helpers = new WeakSet<Client>();

  const record = (client: Client, { statement, trace, started }: Asked, answer: unknown) => {
    try {
      const { host = "localhost", port = 6379, path } = client.options;
      const database = path || `${host}:${port}`;
      probe.record({ kind: "query", database, statement, rows: valuesOf(answer), duration_ms: Math.max(0, probe.now() - started) }, trace);
    } catch {
      // Recording never breaks the service.
    }
  };

  /** Calls one of these once the command is answered, before the service hears of it. */
  const answered = (command: Command, done: (answer: unknown) => void, failed: () => void) => {
    underWay.add(command);
    const { resolve, reject } = command;
    const settle = () => {
      underWay.delete(command);
      Object.assign(command, { resolve, reject });
    };
    command.resolve = (answer) => {
      settle();
      done(answer);
      resolve.call(command, answer);
    };
    command.reject = (error) => {
      settle();
      failed();
      reject.call(command, error);
    };
  };

  const sent = (command: Command) => {
    const noted = askedIn.get(command);
    return { trace: noted ? noted.trace : probe.trace.getStore(), started: probe.now() };
  };

  /** What the service asks for with a command, or nothing if it is not the service that asks. */
  const askedBy = (client: Client, command: Command, name: string): Asked | undefined => {
    if (HOUSEKEEPING.has(name) || helpers.has(client)) return undefined;
    let keys: string[] = [];
    try {
      keys = command.getKeys().map(String);
    } catch {
      // Not a command that Redis will take, or one that ioredis does not know.
    }
    if (keys.some((key) => probe.quiet(key))) return undefined;
    const words = [name];
    const [first] = command.args;
    if (CONTAINERS.has(name) && first !== undefined) words.push(String(first).toUpperCase());
    if (name === "EVALSHA" || name === "EVAL") {
      const script = Object.entries(askedIn.get(command)?.scripts ?? client.scriptsSet ?? {}).find(([, it]) => it.sha === first || it.lua === first);
      // ioredis sends the text itself where Redis may not have it yet.
      if (script) words.splice(0, 1, "EVALSHA", script[0]);
    }
    return { statement: [...words, ...keys].join(" "), ...sent(command) };
  };

  /** Has Redis end a read of `client`'s that waits, as if its time was up. */
  const giveUp = async (client: Client, waits: () => boolean) => {
    const helper = client.duplicate(HELPER);
    helpers.add(helper);
    // What it is asked fails too, and says why.
    helper.on("error", () => {});
    try {
      for (let left = PATIENCE; waits(); left -= ASK_EVERY) {
        if (left <= 0) throw new Error("Redis does not list its connection");
        // The one that comes from where the client's connection does.
        const clients = String(await helper.call("CLIENT", "LIST")).split("\n");
        const mine = clients.find((it) => / addr=\S*:(\d+) /.exec(it)?.[1] === String(client.stream?.localPort));
        const id = mine && /^id=(\d+) /.exec(mine)?.[1];
        // It may not have got there yet.
        if (id && waits() && Number(await helper.call("CLIENT", "UNBLOCK", id, "TIMEOUT")) === 1) return;
        await new Promise((resolve) => probe.own.setTimeout(resolve, ASK_EVERY));
      }
    } finally {
      helper.disconnect();
    }
  };

  const workOf = ({ statement, trace }: Asked) => probe.work.add({ kind: "message", id: `Redis: ${statement}`, ...(trace && { trace_id: trace.trace_id }) });

  /** Calls `fn` once Redis gets to what is sent now: at once, unless a read waits before it. */
  const reached = (client: Client, fn: () => void) => {
    const before = lines.get(client)?.at(-1);
    if (before) before.after.push(fn);
    else fn();
  };

  /** Follows a command that is work until it is answered. What it returns ends that. */
  const busy = (client: Client, asked: Asked): (() => void) => {
    let over = false;
    let end = () => {};
    reached(client, () => {
      if (!over) end = workOf(asked);
    });
    return () => {
      over = true;
      end();
    };
  };

  /** Follows a read that waits, by the clock if there is one. */
  const waiting = (client: Client, command: Command, wait: { at: number; ms: number }, asked: Asked) => {
    const { clock } = probe;
    // A connection by a file's path has no port to know it by.
    const byClock = clock && !clock.released && !client.options.path ? clock : undefined;
    const line = lines.get(client) ?? [];
    lines.set(client, line);
    const mine: Waiting = { after: [] };
    let over = false;
    let timer: object | undefined;
    let end = () => {};
    const start = () => {
      if (over || !byClock || !(wait.ms > 0)) return;
      timer = byClock.setTimeout(() => {
        end = workOf(asked);
        giveUp(client, () => !over).catch((e: unknown) => {
          end();
          process.emitWarning(`the Spul service probe could not end ${asked.statement} in time: ${String(e)}`);
        });
      }, wait.ms);
    };
    reached(client, start);
    line.push(mine);

    // ioredis has timeouts of its own, which count on the clock too. They
    // settle the command for the service, while Redis still waits.
    let expired = false;
    const { resolve, reject } = command;
    const timeouts: object[] = [];
    if (byClock) {
      const seconds = command.args[wait.at];
      command.args[wait.at] = "0";
      const expire = (ms: number, settle: () => void) => {
        if (!(ms > 0) || expired || over) return;
        const expires = byClock.setTimeout(() => {
          expired = true;
          settle();
        }, ms);
        timeouts.push(expires);
      };
      const once = (settle: () => void) => {
        let set = false;
        return (ms: number) => {
          if (!set) expire(ms, settle);
          set = true;
        };
      };
      const extract = command.extractBlockingTimeout;
      Object.assign(command, {
        setTimeout: once(() => reject.call(command, new Error("Command timed out"))),
        setBlockingTimeout: once(() => resolve.call(command, null)),
        extendTimeout: () => {},
        extractBlockingTimeout: () => {
          const { args } = command;
          command.args = args.map((it, i) => (i === wait.at ? seconds : it));
          try {
            return extract?.call(command);
          } finally {
            command.args = args;
          }
        },
      });
    }
    /** Redis is done with it, or the connection is. */
    const done = () => {
      over = true;
      underWay.delete(command);
      Object.assign(command, { resolve, reject });
      for (const it of [timer, ...timeouts]) if (it) byClock?.clear(it);
      const at = line.indexOf(mine);
      if (at >= 0) line.splice(at, 1);
      const before = at > 0 ? line[at - 1] : undefined;
      if (before) before.after.push(...mine.after);
      else for (const fn of mine.after) fn();
      end();
    };
    underWay.add(command);
    command.resolve = (answer) => {
      done();
      if (!expired) record(client, asked, answer);
      resolve.call(command, answer);
    };
    command.reject = (error) => {
      done();
      reject.call(command, error);
    };
  };

  const follow = (client: Client, command: Command) => {
    const name = String(command.name).toUpperCase();
    const transaction = open.get(client);
    if (name === "MULTI") {
      const begins: Transaction = { asked: [], begun: false };
      open.set(client, begins);
      answered(command, () => (begins.begun = true), () => {});
      // Redis forgets it with the connection, and no one may end it.
      if (!watched.has(client)) client.on("close", () => void (open.get(client)?.begun && open.delete(client)));
      watched.add(client);
      return;
    }
    if (name === "EXEC" || name === "DISCARD") {
      open.delete(client);
      if (name === "DISCARD" || !transaction?.asked.some(Boolean)) return;
      const end = busy(client, { statement: name, ...sent(command) });
      answered(
        command,
        (answers) => {
          end();
          // None of them happened if there are no answers.
          if (!Array.isArray(answers)) return;
          for (const [i, it] of transaction.asked.entries()) if (it && !(answers[i] instanceof Error)) record(client, it, answers[i]);
        },
        end,
      );
      return;
    }
    const asked = askedBy(client, command, name);
    // Its answer comes with the others', once they have all happened. No read waits there.
    transaction?.asked.push(asked);
    if (!asked) return;
    const wait = transaction ? undefined : waitOf(name, command.args);
    if (wait) return waiting(client, command, wait, asked);
    const end = SUBSCRIPTION.test(name) ? () => {} : busy(client, asked);
    answered(
      command,
      (answer) => {
        end();
        if (!transaction) record(client, asked, answer);
      },
      end,
    );
  };

  proto.sendCommand = function (this: Client, command, ...rest) {
    if (!underWay.has(command)) {
      try {
        follow(this, command);
      } catch (e) {
        process.emitWarning(`the Spul service probe could not follow a command to Redis: ${String(e)}`);
      }
    }
    return sendCommand.call(this, command, ...rest);
  };
}
