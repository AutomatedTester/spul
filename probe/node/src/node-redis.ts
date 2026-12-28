// The commands a service sends to Redis through node-redis (`redis`, whose
// client is `@redis/client`), followed as redis.ts says. What the client asks
// for itself is left out: it puts that in its queue without a caller.

import type { Trace } from "./http.ts";
import { Commands, HOUSEKEEPING, statementOf, untilEnded, waitOf, type Asked, type RedisProbe } from "./redis.ts";

type Args = unknown[];

type Scripts = Record<string, { SHA1: string; SCRIPT: string }>;

interface Options {
  socket?: { host?: string; port?: number; path?: string };
  scripts?: Scripts;
  pingInterval?: number;
}

interface Client {
  options?: Options;
  duplicate(options: object): Client;
  on(event: string, listener: () => void): void;
  connect(): Promise<unknown>;
  destroy(): void;
  sendCommand(args: Args, options?: object): Promise<unknown>;
}

interface Batched {
  args: Args;
}

/** What of node-redis is used: the classes of its files. */
export interface NodeRedisModules {
  Client: { prototype: object };
  Queue: { prototype: object };
  Parser: { prototype: object };
  Pool?: { prototype: object };
  Cluster?: { prototype: object };
  /** What Redis answers with where it refuses. */
  ErrorReply: new (...args: never[]) => Error;
}

/** Commands whose keys are known where the service gives nothing but their arguments. */
const ONE_KEY = new Set(
  (
    "GET SET SETEX PSETEX SETNX GETSET GETDEL GETEX INCR INCRBY INCRBYFLOAT DECR DECRBY APPEND STRLEN " +
    "EXPIRE PEXPIRE EXPIREAT PEXPIREAT PERSIST TTL PTTL TYPE " +
    "HGET HSET HSETNX HDEL HGETALL HINCRBY HMGET HMSET HEXISTS HKEYS HVALS HLEN " +
    "LPUSH RPUSH LPOP RPOP LLEN LRANGE LTRIM LREM LINDEX SADD SREM SMEMBERS SISMEMBER SCARD SPOP " +
    "ZADD ZREM ZRANGE ZRANGEBYSCORE ZREVRANGE ZSCORE ZCARD ZCOUNT ZINCRBY ZREMRANGEBYSCORE ZREMRANGEBYRANK XADD XLEN XRANGE XACK"
  ).split(" "),
);
const ALL_KEYS = new Set(["DEL", "UNLINK", "EXISTS", "TOUCH", "MGET", "WATCH"]);
const SCRIPT = /^EVAL(?:SHA)?(?:_RO)?$/;

/** Patches node-redis's client. Throws when this version has not got what is used. */
export function instrumentNodeRedis({ Client, Queue, Parser, Pool, Cluster, ErrorReply }: NodeRedisModules, probe: RedisProbe): void {
  type Method = (this: any, ...args: any[]) => any;
  const [client, queue, parser, pool, cluster] = [Client, Queue, Parser, Pool, Cluster].map((it) => it?.prototype as Record<string, Method> | undefined);
  const parsed = parser && Object.getOwnPropertyDescriptor(parser, "redisArgs");
  if (!client || !queue || !parser || !parsed?.get) throw new Error("this version sends its commands another way");
  for (const method of ["sendCommand", "_executePipeline", "_executeMulti"]) if (!client[method]) throw new Error(`this version has no ${method}`);
  const add = queue["addCommand"];
  if (!add) throw new Error("this version has no addCommand");

  // A command is parsed into its arguments, in which the keys are not told apart.
  const keysIn = new WeakMap<Args, unknown[]>();
  const args = parsed.get;
  Object.defineProperty(parser, "redisArgs", {
    ...parsed,
    get(this: { keys: unknown[] }) {
      const all = args.call(this) as Args;
      keysIn.set(all, this.keys);
      return all;
    },
  });
  const keysOf = (name: string, args: Args): string[] => {
    const known = keysIn.get(args);
    if (known) return known.map(String);
    if (SCRIPT.test(name)) return args.slice(3, 3 + Number(args[2])).map(String);
    if (ALL_KEYS.has(name)) return args.slice(1).map(String);
    return ONE_KEY.has(name) && args.length > 1 ? [String(args[1])] : [];
  };

  // The clients of a cluster know nothing of its scripts.
  const clustered: Scripts = {};
  const connect = cluster?.["connect"];
  if (cluster && connect) {
    cluster["connect"] = function (this: { _self?: { _options?: Options } }, ...args) {
      Object.assign(clustered, this._self?._options?.scripts);
      return connect.apply(this, args);
    };
  }

  const commands = new Commands(probe);
  const databaseOf = (client: Client) => {
    const { host = "localhost", port = 6379, path } = client.options?.socket ?? {};
    return path ?? `${host}:${port}`;
  };
  /** What the service asks for with a command, or nothing if it is not the service that asks. */
  const askedBy = (client: Client, args: Args): Asked | undefined => {
    const name = String(args[0]).toUpperCase();
    const trace = probe.trace.getStore();
    // The client asks PING itself now and then, if it is told to.
    if (HOUSEKEEPING.has(name) || (name === "PING" && client.options?.pingInterval)) return undefined;
    const keys = keysOf(name, args);
    if ((keys.length ? keys : args.slice(1)).some((it) => probe.quiet(String(it)))) return undefined;
    const [, first] = args;
    const script = SCRIPT.test(name) ? Object.entries({ ...clustered, ...client.options?.scripts }).find(([, it]) => it.SHA1 === first || it.SCRIPT === first) : undefined;
    return { statement: statementOf(name, args.slice(1), keys, script?.[0]), trace, started: probe.now() };
  };

  // A client can be another one with options of its own.
  const own = (client: Client & { _self?: Client }) => client._self ?? client;

  // Whatever is sent goes through the queue, at once: what comes there while
  // a client's method runs is what that client was asked for.
  let sending: Client | undefined;
  const during = <T>(client: Client | undefined, fn: () => T): T => {
    const before = sending;
    sending = client;
    try {
      return fn();
    } finally {
      sending = before;
    }
  };

  // Only a connection itself can say which it is, and not while a read waits
  // there: each is asked as soon as it is there.
  const ids = new WeakMap<Client, Promise<unknown>>();
  /** The commands of a transaction that the service opened with a MULTI of its own. */
  const open = new WeakMap<Client, Array<Asked | undefined>>();
  const askId = (client: Client, options: object) => during(undefined, () => client.sendCommand(["CLIENT", "ID"], options));
  const start = client["connect"];
  if (!start) throw new Error("this version has no connect");
  const met = new WeakSet<Client>();
  client["connect"] = function (...args: unknown[]) {
    const client = own(this);
    if (commands.clock && !met.has(client)) {
      met.add(client);
      client.on("ready", () => {
        open.delete(client);
        const id = askId(client, { asap: true });
        ids.set(client, id);
        // One that may not ask has its reads wait by Redis's own clock.
        id.catch(() => ids.get(client) === id && ids.delete(client));
      });
    }
    return start.apply(this, args);
  };

  /** Has Redis end a read of the connection with this id, as if its time was up. */
  const giveUp = async (client: Client, id: Promise<unknown>, waits: () => boolean) => {
    const helper = client.duplicate({
      disableOfflineQueue: false,
      pingInterval: undefined,
      clientSideCache: undefined,
      commandOptions: undefined,
      socket: { ...client.options?.socket, reconnectStrategy: false },
    });
    // What it is asked fails too, and says why.
    helper.on("error", () => {});
    try {
      await helper.connect();
      const its = String(await id);
      await untilEnded(probe, waits, async () => Number(await helper.sendCommand(["CLIENT", "UNBLOCK", its, "TIMEOUT"])) === 1);
    } finally {
      helper.destroy();
    }
  };

  /** Follows a transaction, of which nothing has happened before all of it has. */
  const together = async <T>(client: Client, all: Array<Asked | undefined>, answer: Promise<T>): Promise<T> => {
    const end = all.some(Boolean) ? commands.busy(client, { statement: "EXEC", trace: probe.trace.getStore(), started: probe.now() }) : () => {};
    try {
      const answers = await answer;
      if (Array.isArray(answers)) for (const [i, it] of all.entries()) if (it && !(answers[i] instanceof Error)) commands.record(it, databaseOf(client), answers[i]);
      return answers;
    } finally {
      end();
    }
  };

  /** Follows a command that goes into the queue: how it is to be sent, and what is to be done with its answer. */
  const follow = (client: Client, args: Args): { args: Args; answered<T>(answer: Promise<T>): Promise<T> } => {
    const name = String(args[0]).toUpperCase();
    const transaction = open.get(client);
    if (name === "MULTI") open.set(client, []);
    if (name === "EXEC" || name === "DISCARD") open.delete(client);
    if (name === "EXEC" && transaction?.some(Boolean)) {
      return { args, answered: (answer) => together(client, transaction, answer as Promise<unknown>) as typeof answer };
    }
    if (name === "MULTI" || name === "EXEC" || name === "DISCARD") return { args, answered: (answer) => answer };
    const asked = askedBy(client, args);
    transaction?.push(asked);
    if (!asked) return { args, answered: (answer) => answer };
    const wait = transaction ? undefined : waitOf(name, args.slice(1));
    let end: () => void;
    if (wait) {
      // What is no time is for Redis to refuse.
      const id = commands.clock && wait.ms > 0 ? ids.get(client) : undefined;
      if (id) args = args.map((it, i) => (i === wait.at + 1 ? "0" : it));
      end = commands.waits(client, asked, wait.ms, id && ((waits) => giveUp(client, id, waits))).done;
    } else end = commands.busy(client, asked);
    return {
      args,
      answered: (answer) =>
        answer.then(
          (values) => {
            end();
            if (!transaction) commands.record(asked, databaseOf(client), values);
            return values;
          },
          (error: unknown) => {
            // The service may have called a read off that Redis still waits
            // for: that is over once Redis gets to what comes next.
            if (wait && !(error instanceof ErrorReply)) void askId(client, {}).then(end, end);
            else end();
            throw error;
          },
        ),
    };
  };

  queue["addCommand"] = function (args: Args, options?: object) {
    const client = sending;
    if (!client) return add.call(this, args, options);
    const it = follow(client, args);
    return it.answered(add.call(this, it.args, options));
  };
  // A pipeline's, where it does not add one after the other.
  const addBatch = queue["addBatch"];
  if (addBatch) {
    queue["addBatch"] = function (batch: Batched[], options?: object) {
      const client = sending;
      if (!client) return addBatch.call(this, batch, options);
      const all = batch.map((it) => ({ ...it, ...follow(client, it.args) }));
      const answers = addBatch.call(this, all.map(({ answered, ...it }) => it), options) as Array<Promise<unknown>>;
      return answers.map((it, i) => all[i]!.answered(it));
    };
  }

  for (const method of ["sendCommand", "_executePipeline"]) {
    const send = client[method]!;
    client[method] = function (...args: unknown[]) {
      return during(own(this), () => send.apply(this, args));
    };
  }
  const executeMulti = client["_executeMulti"]!;
  client["_executeMulti"] = function (batch: Batched[], ...rest: unknown[]) {
    const client = own(this);
    const all = batch.map(({ args }) => askedBy(client, args));
    return together(client, all, during(undefined, () => executeMulti.call(this, batch, ...rest)) as Promise<unknown>);
  };

  // A pool may have to wait for a client that someone else is done with.
  const execute = pool?.["execute"];
  if (pool && execute) {
    pool["execute"] = function (fn: (client: unknown) => unknown) {
      const trace: Trace | undefined = probe.trace.getStore();
      return execute.call(this, (client: unknown) => probe.trace.run(trace, fn, client));
    };
  }
}
