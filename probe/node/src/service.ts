// The service probe for Node.js: connects to the daemon, says hello, and
// once welcomed reports the service's work and records, carries the trace
// and, under a virtual clock, runs the service's clock. See spec/probe.md,
// "Service probes". `probe.ts` runs `start` when Node.js loads it with
// `--import`, before the application.

import { AsyncLocalStorage } from "node:async_hooks";
import http from "node:http";
import https from "node:https";
import { syncBuiltinESMExports } from "node:module";
import timers from "node:timers";
import timersPromises from "node:timers/promises";
import workerThreads from "node:worker_threads";
import nodeCrypto from "node:crypto";
import { bytesRandom, installClock, installRandom, installRandomBytes, isMongodbs, natives, seededRandom, uuidFrom, VirtualClock, whose, type ClockState, type Natives } from "./clock.ts";
import { instrumentClient, instrumentFetch, instrumentServer, type HttpProbe, type RequestBody, type Trace } from "./http.ts";
import { onModule } from "./modules.ts";
import { instrumentMongodb, instrumentMongoose, type Mongoose } from "./mongodb.ts";
import { idleJob, jobs, jobSteps, type Job, type JobBody, type JobProbe } from "./jobs.ts";
import { hearWorkers, installOutside, outsideOf, tellMain, type Blocked, type Outside } from "./outside.ts";
import { instrumentPg, type QueryBody, type QueryProbe } from "./pg.ts";
import { followQueueKeys, followSandbox, instrumentBullmq, type BullModules } from "./bullmq.ts";
import { instrumentIoredis, type RedisModules } from "./ioredis.ts";
import { instrumentNodeRedis, type NodeRedisModules } from "./node-redis.ts";
import { findMysql } from "./mysql.ts";
import { findPgBoss } from "./pgboss-bundled.ts";
import { instrumentPgBoss, type Asking, type PgBossModules } from "./pgboss.ts";
import { connect as wsConnect, type Socket } from "./ws.ts";
import { instrumentBetterSqlite, instrumentLibsql, instrumentNodeSqlite, instrumentSqlite3 } from "./sqlite.ts";
import { Work, type WorkItem } from "./work.ts";

export const PROBE_NAME = "@spul/probe-node";
export const PROBE_VERSION = "0.1.0";
/** How long the probe waits for the daemon before letting the service run without it. */
export const CONNECT_TIMEOUT_MS = 10_000;

/** `welcome`, as the daemon sends it. */
export interface Welcome {
  type: "welcome";
  session: string;
  clock: "virtual" | "real";
  now_ms: number;
  seed: number;
  periodic: Array<{ name: string; every_ms: number }>;
}

/** What the application can call: `globalThis.__spulService`. */
export interface ServiceApi {
  /**
   * Declares work the probe cannot see for itself. The function it returns
   * ends it. Work declared with the name of one of the service's periodic
   * work is periodic.
   */
  declare(id: string, detail?: string): () => void;
  /**
   * A job on a queue, which the application reports as it queues and runs
   * it: work while queued and while running, recorded at each step.
   */
  job(queue: string, kind: string, id: string): Job;
  /** Whether the probe is connected to the daemon. */
  readonly connected: boolean;
}

/** What sets pg-boss's job ids apart from the other seeded numbers. */
const PG_BOSS_SEED = 0x626f7373;

const API_KEY = "__spulService";

/** The API with no daemon: declaring work does nothing. */
function idleApi(): ServiceApi {
  return { declare: () => () => {}, job: (queue, kind, id) => idleJob(queue, kind, id), connected: false };
}

export interface StartOptions {
  env: NodeJS.ProcessEnv;
  connect?: typeof wsConnect;
  natives?: Natives;
}

/** The connected probe. */
export interface Probe {
  api: ServiceApi;
  welcome: Welcome;
  clock: VirtualClock | undefined;
  socket: Socket;
}

/**
 * Connects and installs the probe. Resolves to `undefined`, leaving the
 * service unchanged, when the variables are missing or the daemon does not
 * welcome the probe.
 */
export async function start(options: StartOptions): Promise<Probe | undefined> {
  const g = globalThis as Record<string, unknown>;
  g[API_KEY] = idleApi();
  const url = options.env.SPUL_PROBE_URL;
  const token = options.env.SPUL_PROBE_TOKEN;
  const service = options.env.SPUL_SERVICE;
  if (!url || !token || !service) return undefined;
  // A worker thread shares its process's pid, and Node.js runs --import in
  // it too; the main thread's probe is the process's, and covers its
  // workers (their clocks are reported as escaped). What a worker asks of
  // other machines goes the way the main thread's does.
  const outside = outsideOf(options.env);
  if (!workerThreads.isMainThread) {
    if (outside) {
      installOutside(outside, tellMain());
      syncBuiltinESMExports();
    }
    return undefined;
  }
  const own = options.natives ?? natives();
  // Node.js loads fetch's HTTP client on first use; load it now, so the
  // timers it keeps for itself are the runtime's, not the virtual clock's.
  try {
    await (await fetch("data:,")).arrayBuffer();
  } catch {
    // No fetch: nothing to load.
  }
  let socket: Socket;
  let welcome: Welcome;
  try {
    socket = await (options.connect ?? wsConnect)(url, CONNECT_TIMEOUT_MS, own.setTimeout, own.clearTimeout as (t: unknown) => void);
    welcome = await handshake(socket, own, {
      type: "hello",
      protocol: 1,
      service,
      runtime_version: `node ${process.versions.node}`,
      pid: process.pid,
      token,
      probe: `${PROBE_NAME} ${PROBE_VERSION}`,
    });
  } catch {
    return undefined;
  }
  try {
    return install(socket, welcome, service, own, outside);
  } catch (e) {
    // The service runs on without the probe rather than fail to start.
    socket.close();
    process.emitWarning(`the Spul service probe could not install: ${e instanceof Error ? e.message : String(e)}`);
    return undefined;
  }
}

/** Throws unless `m` is a `welcome` the probe can use. */
function checkWelcome(m: Partial<Welcome> | undefined): asserts m is Welcome {
  if (m?.type !== "welcome") throw new Error("expected welcome");
  if (m.clock !== "virtual" && m.clock !== "real") throw new Error(`welcome has no clock mode: ${String(m.clock)}`);
  if (typeof m.now_ms !== "number" || !Number.isFinite(m.now_ms)) throw new Error("welcome's now_ms is not a number");
  if (!Number.isInteger(m.seed) || m.seed! < 0 || m.seed! > 0xffffffff) throw new Error("welcome's seed is not a u32");
  if (!Array.isArray(m.periodic) || m.periodic.some((p) => typeof p?.name !== "string")) {
    throw new Error("welcome's periodic is not a list of named work");
  }
}

/**
 * Sends `hello` and waits for `welcome`. Whatever the daemon sends after
 * `welcome` waits on the socket for the probe's command handler.
 */
function handshake(socket: Socket, own: Natives, hello: object): Promise<Welcome> {
  return new Promise((resolve, reject) => {
    let done = false;
    const timer = own.setTimeout(() => {
      done = true;
      socket.close();
      reject(new Error("no welcome from the daemon"));
    }, CONNECT_TIMEOUT_MS);
    socket.onClose((reason) => {
      if (done) return;
      done = true;
      own.clearTimeout(timer);
      reject(new Error(`the daemon closed the connection: ${reason}`));
    });
    socket.handle((text) => {
      socket.handle(null);
      done = true;
      own.clearTimeout(timer);
      try {
        const message = JSON.parse(text) as Partial<Welcome>;
        checkWelcome(message);
        resolve(message);
      } catch (e) {
        socket.close();
        reject(e instanceof Error ? e : new Error(String(e)));
      }
    });
    socket.send(JSON.stringify(hello));
  });
}

function install(socket: Socket, welcome: Welcome, service: string, own: Natives, outside: Outside | undefined): Probe {
  let open = !socket.closed;
  const send = (message: object) => {
    if (open) socket.send(JSON.stringify(message));
  };

  // Work, sent whenever it changes, once per turn of the event loop.
  let last = "";
  let flushing = false;
  let clock: VirtualClock | undefined;
  const flush = () => {
    flushing = false;
    const message = { type: "work", items: work.items(), next_due_ms: clock ? clock.nextDue() : null };
    const text = JSON.stringify(message);
    if (text === last) return;
    last = text;
    send(message);
  };
  const changed = () => {
    if (flushing) return;
    flushing = true;
    queueMicrotask(flush);
  };
  const work = new Work(new Set(welcome.periodic.map((p) => p.name)), changed);

  const escapedSeen = new Set<string>();
  const escaped = (api: string, detail?: string) => {
    if (escapedSeen.has(api)) return;
    escapedSeen.add(api);
    send(detail === undefined ? { type: "escaped", api } : { type: "escaped", api, detail });
  };

  /**
   * The wait of MongoDB's driver before it tries again is work, as what it
   * tries is. It gives up at some point, unlike a client of Redis that waits
   * for its server to come back.
   */
  const busyWaiting = <T>(waited: Promise<T>): Promise<T> => {
    const trace = httpProbe.trace.getStore();
    const end = work.add({ kind: "message", id: "MongoDB: trying again", ...(trace && { trace_id: trace.trace_id }) });
    return waited.finally(() => own.setImmediate(end));
  };
  const unseeded = nodeCrypto.randomUUID;
  if (welcome.clock === "virtual") {
    clock = new VirtualClock(welcome.now_ms, welcome.seed, own, {
      due: (id) => work.add({ kind: "timer", id }),
      changed,
      keepAlive: (on) => socket.ref(on),
      error: (e) =>
        process.nextTick(() => {
          throw e;
        }),
    });
    installClock(clock, own.Date, timers as unknown as Record<string, unknown>);
    installRandom(clock.next, globalThis.crypto, nodeCrypto as unknown as Record<string, unknown>);
    installRandomBytes(bytesRandom(welcome.seed), nodeCrypto as unknown as Record<string, unknown>);
    installTimerPromises(clock, escaped, busyWaiting);
    installEscapes(escaped);
    syncBuiltinESMExports();
  }

  if (outside) {
    const blocked: Blocked = (host, port) => send({ type: "blocked", host, port });
    installOutside(outside, blocked);
    hearWorkers(blocked);
  }

  const process_ = `service:${service}`;
  const now = clock ? () => clock.now : () => performance.now();
  const httpProbe: HttpProbe & QueryProbe & Pick<JobProbe, "record"> = {
    work,
    trace: new AsyncLocalStorage<Trace | undefined>(),
    now,
    record(body: RequestBody | QueryBody | JobBody, trace: Trace | undefined) {
      // The daemon stops counting a job that waits once its start is
      // recorded, so the one that runs has to be work there by then.
      if (body.kind === "job" && flushing) flush();
      const origin = trace ? { process: process_, trace_id: trace.trace_id, span_id: trace.span_id } : { process: process_ };
      send({ type: "record", origin, body });
    },
  };
  const at = later(clock, own);
  const jobProbe: JobProbe = { ...httpProbe, date: () => (clock ? clock.now : own.Date.now()), at };
  instrumentServer(http.Server as never, httpProbe);
  instrumentServer(https.Server as never, httpProbe);
  instrumentClient(http as never, "http", httpProbe);
  instrumentClient(https as never, "https", httpProbe);
  instrumentFetch(globalThis as { fetch?: typeof fetch }, httpProbe);
  syncBuiltinESMExports();
  const asking = new AsyncLocalStorage<Asking | undefined>();
  // pg-boss names the connections it opens for itself, also a version that is
  // not followed.
  const pgBossOwn = (client: { connectionParameters?: { application_name?: unknown } }) =>
    /^pgboss(:|$)/.test(String(client.connectionParameters?.application_name));
  const quiet = (client: object) => (asking.getStore() ?? (pgBossOwn(client) ? "pg-boss" : "application")) === "pg-boss";
  const unasked = <T>(open: () => T) => asking.run(undefined, open);
  onModule("pg", (pg: Parameters<typeof instrumentPg>[0]) => instrumentPg(pg, { ...httpProbe, quiet, unasked }));
  findMysql({ ...httpProbe, clock, own, escaped });
  const sqliteProbe = { ...httpProbe, escaped, ...(clock && { virtual: now }) };
  onModule("better-sqlite3", (Database: Parameters<typeof instrumentBetterSqlite>[0]) => instrumentBetterSqlite(Database, sqliteProbe));
  onModule("node:sqlite", (sqlite: Parameters<typeof instrumentNodeSqlite>[0]) => instrumentNodeSqlite(sqlite, sqliteProbe));
  onModule("libsql", (Database: Parameters<typeof instrumentLibsql>[0]) => instrumentLibsql(Database, sqliteProbe));
  onModule("sqlite3", (sqlite3: Parameters<typeof instrumentSqlite3>[0]) => instrumentSqlite3(sqlite3, sqliteProbe));
  const steps = jobSteps(jobProbe);
  // A generator of its own, so that a job sent does not change what the
  // application draws next.
  const ids = clock && seededRandom((welcome.seed ^ PG_BOSS_SEED) >>> 0);
  const uuid = () => (ids ? uuidFrom(ids) : nodeCrypto.randomUUID());
  const bossProbe = { ...jobProbe, steps, asking, clock, own, uuid, connected: () => open };
  const managers = new WeakSet<object>();
  onModule("pg-boss", (pgBoss: { systemClock?: object }, load) => {
    const { default: Manager } = load<{ default: PgBossModules["Manager"] }>("./manager.js");
    managers.add(Manager.prototype);
    if (!pgBoss.systemClock) throw new Error("this version is too old");
    const { default: Telemetry } = load<{ default: NonNullable<PgBossModules["Telemetry"]> }>("./telemetry.js");
    const { systemClock } = pgBoss;
    const modules = { Manager, Telemetry, isOwnClock: (clock: object) => clock === systemClock };
    instrumentPgBoss(modules, bossProbe);
  });
  findPgBoss(bossProbe, managers);
  // The start of every key of a queue that this process has opened.
  const queues = new Set<string>();
  onModule("bullmq", (bullmq: BullModules) => {
    instrumentBullmq(bullmq, { ...jobProbe, steps, clock, own });
    followQueueKeys(bullmq, queues);
  });
  const quietKey = (key: string) => queues.size > 0 && [...queues].some((start) => key.startsWith(start));
  const redisProbe = { ...httpProbe, clock, own, quiet: quietKey };
  onModule("ioredis", (ioredis: RedisModules) => instrumentIoredis(ioredis, redisProbe));
  onModule("@redis/client", (_: object, load) => {
    const file = <T>(name: string) => load<T>(`./lib/client/${name}.js`);
    const { default: Client } = file<{ default: NodeRedisModules["Client"] }>("index");
    const { default: Queue } = file<{ default: NodeRedisModules["Queue"] }>("commands-queue");
    const { BasicCommandParser: Parser } = file<{ BasicCommandParser: NodeRedisModules["Parser"] }>("parser");
    const { RedisClientPool: Pool } = file<{ RedisClientPool?: { prototype: object } }>("pool");
    const { default: Cluster } = load<{ default: { prototype: object } }>("./lib/cluster/index.js");
    const { ErrorReply } = load<{ ErrorReply: NodeRedisModules["ErrorReply"] }>("./lib/errors.js");
    instrumentNodeRedis({ Client, Queue, Parser, Cluster, ErrorReply, ...(Pool && { Pool }) }, redisProbe);
  });
  onModule("mongodb", (mongodb: Parameters<typeof instrumentMongodb>[0], load) => {
    instrumentMongodb(mongodb, { utils: load("./utils.js"), pool: load("./cmap/connection_pool.js") }, { ...httpProbe, own, uuid: unseeded });
    if (clock) return;
    const target = timersPromises as unknown as Record<string, unknown>;
    const wait = target.setTimeout as <T>(...args: unknown[]) => Promise<T>;
    target.setTimeout = (...args: unknown[]) => (isMongodbs() ? busyWaiting(wait(...args)) : wait(...args));
  });
  if (clock) onModule("mongoose", (mongoose: Mongoose) => instrumentMongoose(mongoose));
  followSandbox(httpProbe.trace);

  // Commands, one at a time, in the order they came.
  let queue = Promise.resolve();
  const reply = (id: number, run: () => Promise<ClockState> | ClockState) => {
    queue = queue.then(async () => {
      try {
        const result = await run();
        // Let the work the clock's move changed reach the daemon first.
        flush();
        send({ type: "reply", id, result });
      } catch (e) {
        const text = e instanceof Error ? e.message : String(e);
        send({ type: "reply", id, error: text || "the command failed" });
      }
    });
  };
  socket.handle((text) => {
    let command: { type?: unknown; id?: unknown; to_ms?: unknown };
    try {
      command = JSON.parse(text) as typeof command;
    } catch {
      return;
    }
    const id = typeof command.id === "number" ? command.id : undefined;
    if (id === undefined) return;
    switch (command.type) {
      case "clock.advance":
        reply(id, () => {
          if (!clock) throw new Error("the clock is real: there is nothing to advance");
          return clock.advance(Number(command.to_ms));
        });
        break;
      case "clock.now":
        reply(id, () => (clock ? clock.state() : { now_ms: own.Date.now(), fired: 0, pending: 0, next_due_ms: null }));
        break;
      default:
        reply(id, () => {
          throw new Error(`the Node.js probe has no command ${String(command.type)}`);
        });
    }
  });
  // Without the daemon nothing would move the clock: the service runs on
  // in real time.
  socket.onClose(() => {
    open = false;
    clock?.release();
  });
  // The connection does not keep the service running; a waiting virtual
  // timer refs it again.
  socket.ref(false);

  const api: ServiceApi = {
    declare: (id, detail) => work.declare(id, detail),
    job: jobs(jobProbe, steps),
    get connected() {
      return open;
    },
  };
  (globalThis as Record<string, unknown>)[API_KEY] = api;
  flush();
  return { api, welcome, clock, socket };
}

/** The longest a runtime's timer waits. */
const LONGEST_MS = 2 ** 31 - 1;

/**
 * Calls something back once the service's clock reaches a time, without the
 * daemon hearing of a timer or the process staying alive for it.
 */
function later(clock: VirtualClock | undefined, own: Natives): JobProbe["at"] {
  return (due, callback) => {
    let off = () => {};
    const wait = () => {
      const left = Math.max(0, due - (clock ? clock.now : own.Date.now()));
      const next = left > LONGEST_MS ? wait : callback;
      const ms = Math.min(left, LONGEST_MS);
      const timer = clock ? clock.quiet("setTimeout", next, ms) : own.setTimeout(next, ms);
      timer.unref();
      off = () => (clock ? clock.clear(timer) : own.clearTimeout(timer as NodeJS.Timeout));
    };
    wait();
    return () => off();
  };
}

type Options = { signal?: AbortSignal; ref?: boolean };

/**
 * `timers/promises`'s `setTimeout`, `setImmediate` and `scheduler.wait` on
 * the virtual clock. Its `setInterval` reports itself as escaped. `busy` is
 * told of each wait of MongoDB's driver.
 */
function installTimerPromises(clock: VirtualClock, escaped: (api: string, detail?: string) => void, busy: <T>(waited: Promise<T>) => Promise<T>): void {
  const target = timersPromises as unknown as Record<string, unknown>;
  const later = <T>(set: (cb: () => void) => { close(): unknown; unref(): unknown }, value: T, options?: Options) =>
    new Promise<T>((resolve, reject) => {
      const signal = options?.signal;
      if (signal?.aborted) {
        reject(signal.reason);
        return;
      }
      const abort = () => {
        timer.close();
        reject(signal?.reason);
      };
      const timer = set(() => {
        signal?.removeEventListener("abort", abort);
        resolve(value);
      });
      if (options?.ref === false) timer.unref();
      signal?.addEventListener("abort", abort, { once: true });
    });
  const wait = target.setTimeout as <T>(ms?: number, value?: T, options?: Options) => Promise<T>;
  // A library waits so for something under way, such as a statement it has
  // sent, which takes real time.
  target.setTimeout = <T>(ms?: number, value?: T, options?: Options) => {
    const setBy = whose();
    if (setBy === "service") return later((cb) => clock.setTimeout(cb, ms), value, options);
    return isMongodbs() ? busy(wait(ms, value, options)) : wait(ms, value, options);
  };
  target.setImmediate = <T>(value?: T, options?: Options) => later((cb) => clock.setImmediate(cb), value, options);
  const scheduler = target.scheduler as { wait?: unknown } | undefined;
  if (scheduler) {
    scheduler.wait = (ms: number, options?: Options) => later((cb) => clock.setTimeout(cb, ms), undefined, options);
  }
  const interval = target.setInterval as (...args: unknown[]) => unknown;
  target.setInterval = (...args: unknown[]) => {
    escaped("timers/promises.setInterval", "runs on real time");
    return interval(...args);
  };
}

/** What keeps its own, real, clock: worker threads and `AbortSignal.timeout`. */
function installEscapes(escaped: (api: string, detail?: string) => void): void {
  const target = workerThreads as unknown as Record<string, unknown>;
  const Worker = target.Worker as new (...args: unknown[]) => object;
  target.Worker = class extends Worker {
    constructor(...args: unknown[]) {
      escaped("worker_threads.Worker", "a worker's timers run on real time");
      super(...args);
    }
  };
  const timeout = AbortSignal.timeout.bind(AbortSignal);
  AbortSignal.timeout = (ms: number) => {
    escaped("AbortSignal.timeout", "aborts on real time");
    return timeout(ms);
  };
}

export type { WorkItem };
