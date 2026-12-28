// The commands a service sends to Redis through ioredis, followed as redis.ts
// says. What the client and a queue library (BullMQ) ask for themselves is
// left out.

import type { Trace } from "./http.ts";
import { Commands, HOUSEKEEPING, statementOf, untilEnded, waitOf, type Asked, type RedisProbe } from "./redis.ts";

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

/** What a transaction has asked for so far, and whether Redis knows of it. */
interface Transaction {
  asked: Array<Asked | undefined>;
  begun: boolean;
}

const SUBSCRIPTION = /^[PS]?(?:UN)?SUBSCRIBE$/;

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
  const commands = new Commands(probe);
  /** The connections that are the probe's. */
  const helpers = new WeakSet<Client>();

  const record = (client: Client, asked: Asked, answer: unknown) => {
    const { host = "localhost", port = 6379, path } = client.options;
    commands.record(asked, path || `${host}:${port}`, answer);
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
    const [first] = command.args;
    const scripts = name === "EVALSHA" || name === "EVAL" ? (askedIn.get(command)?.scripts ?? client.scriptsSet ?? {}) : {};
    // ioredis sends the text itself where Redis may not have it yet.
    const script = Object.entries(scripts).find(([, it]) => it.sha === first || it.lua === first);
    return { statement: statementOf(name, command.args, keys, script?.[0]), ...sent(command) };
  };

  /** Has Redis end a read of `client`'s that waits, as if its time was up. */
  const giveUp = async (client: Client, waits: () => boolean) => {
    const helper = client.duplicate(HELPER);
    helpers.add(helper);
    // What it is asked fails too, and says why.
    helper.on("error", () => {});
    try {
      await untilEnded(probe, waits, async () => {
        // The one that comes from where the client's connection does.
        const clients = String(await helper.call("CLIENT", "LIST")).split("\n");
        const mine = clients.find((it) => / addr=\S*:(\d+) /.exec(it)?.[1] === String(client.stream?.localPort));
        const id = mine && /^id=(\d+) /.exec(mine)?.[1];
        return id !== undefined && waits() && Number(await helper.call("CLIENT", "UNBLOCK", id, "TIMEOUT")) === 1;
      });
    } finally {
      helper.disconnect();
    }
  };

  /** Follows a read that waits, by the clock if there is one. */
  const waiting = (client: Client, command: Command, wait: { at: number; ms: number }, asked: Asked) => {
    // A connection by a file's path has no port to know it by.
    // What is no time is for Redis to refuse.
    const byClock = commands.clock !== undefined && !client.options.path && wait.ms > 0;
    const read = commands.waits(client, asked, wait.ms, byClock ? (waits) => giveUp(client, waits) : undefined);

    // ioredis has timeouts of its own, which count on the clock too. They
    // settle the command for the service, while Redis still waits.
    let expired = false;
    const { resolve, reject } = command;
    if (byClock) {
      const seconds = command.args[wait.at];
      command.args[wait.at] = "0";
      const once = (settle: () => void) => {
        let set = false;
        return (ms: number) => {
          if (!set) read.later(ms, () => expired || ((expired = true), settle()));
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
      underWay.delete(command);
      Object.assign(command, { resolve, reject });
      read.done();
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
      const end = commands.busy(client, { statement: name, ...sent(command) });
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
    const end = SUBSCRIPTION.test(name) ? () => {} : commands.busy(client, asked);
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
