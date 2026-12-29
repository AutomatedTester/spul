// The jobs a service queues and runs through BullMQ, without a word from the
// application: each is reported as `job(queue, kind, id)` reports one, with
// the job's name as its kind. The trace of the request that queued a job goes
// with it, in the job's own options, where BullMQ keeps what OpenTelemetry
// gives it, so a worker in another process runs it in that trace.
//
// BullMQ asks the application's clock for the time and tells Redis of it, so
// a delayed job is due when that clock says so. But a worker sleeps until
// then in Redis, on real time: once it knows of one, it looks often instead.
//
// What is patched, `Job`, `Queue`, `Worker`, `FlowProducer`, `JobScheduler`
// and `LockManager`, is there in the versions this is tested with, 5.81 and
// 6.9. A version without some of it is left as it is, with a warning.

import type { VirtualClock } from "./clock.ts";
import { parseTraceparent, type Trace } from "./http.ts";
import type { JobProbe, Run, Steps } from "./jobs.ts";

/** How often a worker that knows of a delayed job looks whether it is due, in seconds of real time. */
const LOOK_EVERY = 0.05;
/** Where a job's trace is kept, beside what OpenTelemetry keeps there. */
const CARRIER_KEY = "spul-traceparent";
/** Which call to BullMQ a job was added by. */
const ADDED_KEY = "spul-added";
/** Marks a flow's job that has others below it, for which it waits from the start. */
const CHILDREN_KEY = "spul-children";
/** How long a job that starts waits, at most, for what this process has yet to say of it, in ms of real time. */
const PATIENCE = 1_000;

/** What the instrumentation needs from the rest of the probe. */
export interface BullProbe extends JobProbe {
  steps: (queue: string, job: string, id: string) => Steps;
  clock: VirtualClock | undefined;
  /** The runtime's own timers. */
  own: { setTimeout: typeof setTimeout; clearTimeout: typeof clearTimeout };
}

type Method = (this: never, ...args: never[]) => unknown;

interface Options {
  jobId?: string;
  delay?: number;
  deduplication?: { id: string; replace?: boolean; keepLastIfActive?: boolean };
  debounce?: { id: string };
  telemetry?: { metadata?: string; omitContext?: boolean };
}

interface Job {
  id?: string;
  name: string;
  delay?: number;
  opts: Options;
  parent?: { id: string; queueKey: string };
  finishedOn?: number | null;
  attemptsMade: number;
  queueName: string;
  getState(): Promise<string>;
}

interface Client {
  eval(script: string, keys: number, ...args: string[]): Promise<unknown>;
  set(key: string, value: string, ...options: Array<string | number>): Promise<string | null>;
  del(key: string): Promise<number>;
  get(key: string): Promise<string | null>;
  zscore(key: string, member: string): Promise<string | null>;
}

interface QueueLike {
  name: string;
  toKey(name: string): string;
  /** In BullMQ 5. Its connection is a part of its own from 6 on. */
  client?: Promise<Client>;
  backend?: { client?: Promise<Client>; connection?: { client: Promise<Client> } };
}

const clientOf = async ({ client, backend }: QueueLike): Promise<Client> => {
  const found = await (client ?? backend?.client ?? backend?.connection?.client);
  if (!found) throw new Error("its connection to Redis was not found");
  return found;
};

interface Queue extends QueueLike {
  getJobs(types: string[], start?: number, end?: number): Promise<Array<Job | undefined>>;
  getDeduplicationJobId?(id: string): Promise<string | null>;
}

interface Node {
  name: string;
  queueName: string;
  opts?: Options;
  children?: Node[];
}

interface Tree {
  job: Job;
  children?: Tree[];
}

/** What of BullMQ is used. */
export interface BullModules {
  Job: { prototype: object; fromId(queue: QueueLike, id: string): Promise<Job | undefined> };
  Queue: { prototype: object };
  Worker: { prototype: object };
  FlowProducer: { prototype: object };
  JobScheduler?: { prototype: object };
  LockManager?: { prototype: object };
  QueueKeys?: { prototype: object };
}

/** A job that runs, or ran, in this process. */
interface Attempt {
  run: Run;
  /** What its handler, or whoever took it, has done with it. */
  over: boolean;
  /** Whether a worker runs it, which says when it is over. One that was taken by hand is over once it is settled. */
  handled: boolean;
  /** Where its handler put it, to be run again. */
  moved?: () => void | Promise<void>;
  /** Whether it is tried again after it failed, and after how long. */
  retry?: [again: boolean, delay: number | undefined];
}

/** A call that this process has not done yet, and has still to tell what it did to the jobs it is about. */
interface Pending {
  done: Promise<unknown>;
  about: (job: Job) => boolean;
}

/** A job that waits below another one. */
type Below = [key: string, name: string];

/** Whether a job waits for the last of its children to be done, which queues it: "1", or "0" once that was reported. */
const WAITS_KEY = "spul-waits";
/** Marks the id of a job that has been reported queued, where two could do so, for as long as they may. */
const QUEUED_KEY = "spul-queued";
const QUEUED_FOR = 3_600_000;
/** The last of a queue's events so far. */
const LAST_EVENT = `
local last = redis.call("XREVRANGE", KEYS[1], "+", "-", "COUNT", 1)[1]
return last and last[1] or "0-0"`;
/**
 * What adding some jobs did, by the events since: for each of their ids, how
 * often one was added, and the ids of those it took the place of.
 */
const SINCE = `
local added, replaced, places, removed = {}, {}, {}, {}
for i = 2, #ARGV do added[i - 1] = 0; replaced[i - 1] = {}; places[ARGV[i]] = i - 1 end
for _, entry in ipairs(redis.call("XRANGE", KEYS[1], "(" .. ARGV[1], "+")) do
  local fields = {}
  for i = 1, #entry[2], 2 do fields[entry[2][i]] = entry[2][i + 1] end
  local place = places[fields.jobId]
  if place and fields.event == "added" then added[place] = added[place] + 1 end
  if fields.event == "removed" then removed[fields.jobId] = true end
  -- One that was itself left out is named the other way round, and never was a job.
  if place and fields.event == "deduplicated" and removed[fields.deduplicatedJobId] then
    table.insert(replaced[place], fields.deduplicatedJobId)
  end
end
return { added, replaced }`;
/** Gives a job that no longer waits for its children, to the first that asks. ARGV[2] is "1" to say that it did wait. */
const RELEASED = `
if redis.call("EXISTS", KEYS[1]) == 0 then return false end
if ARGV[2] == "1" then redis.call("HSET", KEYS[1], "${WAITS_KEY}", 1) end
if redis.call("ZSCORE", KEYS[2], ARGV[1]) then return false end
local waits, opts = unpack(redis.call("HMGET", KEYS[1], "${WAITS_KEY}", "opts"))
if not waits and opts then
  -- One of a flow's, as it was added. OpenTelemetry's context leaves no place
  -- for the marks, and a schedule's jobs have none.
  local marked = string.find(opts, "${ADDED_KEY}", 1, true) or string.sub(ARGV[1], 1, 7) == "repeat:"
  if not marked or string.find(opts, "${CHILDREN_KEY}", 1, true) then waits = "1" end
end
if waits ~= "1" then return false end
redis.call("HSET", KEYS[1], "${WAITS_KEY}", 0)
return redis.call("HMGET", KEYS[1], "name", "opts", "delay")`;
/** The jobs that wait to run below one, however far down. */
const BELOW = `
local found = {}
local function below(key)
  for _, child in ipairs(redis.call("SMEMBERS", key .. ":dependencies")) do
    local queue, id = string.match(child, "^(.*):([^:]*)$")
    if redis.call("ZSCORE", queue .. ":waiting-children", id) then below(child)
    elseif redis.call("EXISTS", child) == 1 and redis.call("EXISTS", child .. ":lock") == 0 then
      table.insert(found, { child, redis.call("HGET", child, "name") })
    end
  end
end
below(KEYS[1])
return found`;
/** Which of these keys are no more. */
const GONE = `
local gone = {}
for i, key in ipairs(KEYS) do gone[i] = 1 - redis.call("EXISTS", key) end
return gone`;

const WAITING = ["waiting", "prioritized", "delayed", "paused"];
const NEEDED: Record<"Job" | "Queue" | "Worker" | "FlowProducer", string[]> = {
  Job: ["moveToCompleted", "moveToFailed", "moveToDelayed", "promote", "retry", "changeDelay", "remove", "getState", "shouldRetryJob"],
  Queue: ["drain", "obliterate", "remove", "getJobs"],
  Worker: ["callProcessJob", "processJob", "getNextJob", "getBlockTimeout"],
  FlowProducer: ["add", "addBulk"],
};

/** A key of a job's, as its queue's name and its id. */
function named(key: string): [queue: string, id: string] {
  const at = key.lastIndexOf(":");
  return [key.slice(key.lastIndexOf(":", at - 1) + 1, at), key.slice(at + 1)];
}

function carrierOf(options: Options | undefined): Record<string, unknown> {
  try {
    const carrier = JSON.parse(options?.telemetry?.metadata ?? "{}") as unknown;
    return typeof carrier === "object" && carrier !== null && !Array.isArray(carrier) ? { ...carrier } : {};
  } catch {
    return {};
  }
}

/** Adds the start of each queue's keys to `starts`, once something is to use them. */
export function followQueueKeys({ QueueKeys }: BullModules, starts: Set<string>): void {
  const proto = QueueKeys?.prototype as { getQueueQualifiedName?: (name: string) => string } | undefined;
  const named = proto?.getQueueQualifiedName;
  if (!proto || !named) throw new Error("this version names its keys another way");
  proto.getQueueQualifiedName = function (name) {
    const key = named.call(this, name);
    starts.add(`${key}:`);
    return key;
  };
}

/** Patches BullMQ's classes. Throws when this version has not got them. */
export function instrumentBullmq(modules: BullModules, probe: BullProbe): void {
  const classes = Object.entries(NEEDED) as Array<[keyof typeof NEEDED, string[]]>;
  const has = (of: object | undefined, name: string) => typeof (of as Record<string, unknown> | undefined)?.[name] === "function";
  const missing = classes.flatMap(([name, methods]) => methods.filter((it) => !has(modules[name]?.prototype, it)).map((it) => `${name}.${it}`));
  for (const name of ["create", "createBulk", "fromId"]) if (!has(modules.Job, name)) missing.push(`Job.${name}`);
  if (missing.length) throw new Error(`this version has no ${missing.join(", ")}`);

  const patch = (of: object, name: string, make: (original: (self: any, ...args: any[]) => any) => (self: any, ...args: any[]) => unknown) => {
    const proto = of as Record<string, Method>;
    const original = proto[name] as (...args: unknown[]) => unknown;
    const patched = make((self, ...args) => original.apply(self, args));
    proto[name] = function (this: unknown, ...args: unknown[]) {
      return patched(this, ...args);
    } as Method;
  };
  const steps = (job: Job) => probe.steps(job.queueName, job.name, String(job.id));
  /** BullMQ has done what it was asked by the time this looks at what came of it, so a look that fails must not fail the call. */
  const look = async <T>(fn: () => Promise<T>): Promise<T | undefined> => {
    try {
      return await fn();
    } catch (e) {
      process.emitWarning(`the Spul service probe could not follow a BullMQ job: ${String(e)}`);
      return undefined;
    }
  };

  // A job that starts here waits for the calls that have still to say what
  // they did to it, so that it is always recorded queued before it is started.
  // It waits for no other: one may be stuck, on a server that does not answer.
  // For a job that another process starts, the daemon sees to that: it is told
  // which queues (`onto`) get jobs, as Redis is still to number the jobs.
  const pending = new Set<Pending>();
  const changing = async <T>(id: string, about: Pending["about"], fn: () => Promise<T>, onto: Iterable<string> = []): Promise<T> => {
    const ends = [probe.work.add({ kind: "message", id }), ...[...onto].map((queue) => probe.work.add({ kind: "message", id: queue, queued: true }))];
    const it = fn();
    const mine = { about, done: it.catch(() => {}) };
    pending.add(mine);
    try {
      return await it;
    } finally {
      pending.delete(mine);
      for (const end of ends) end();
    }
  };
  /**
   * Has a start of these jobs in another process wait until this has said
   * what it did to them: `fn` may queue each.
   */
  const queuing = async <T>(jobs: Steps[], fn: () => Promise<T>): Promise<T> => {
    const ends = jobs.map((it) => it.queuing());
    try {
      return await fn();
    } finally {
      for (const end of ends) end();
    }
  };
  /** Those of the jobs to be added to a queue that the application has named. */
  const namedIn = (queue: string, jobs: Array<{ name: string; opts?: Options | undefined }>) =>
    jobs.flatMap(({ name, opts }) => (opts?.jobId ? [probe.steps(queue, name, String(opts.jobId))] : []));
  const told = async (job: Job) => {
    const about = [...pending].filter((it) => it.about(job)).map((it) => it.done);
    if (!about.length) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    await Promise.race([Promise.all(about), new Promise((resolve) => (timer = probe.own.setTimeout(resolve, PATIENCE)))]);
    probe.own.clearTimeout(timer);
  };
  const ofQueue = (name: string) => (job: Job) => job.queueName === name;
  const callOf = (job: Pick<Job, "opts">) => carrierOf(job.opts)[ADDED_KEY];
  /** A job itself, and the one above it, which is queued if this one goes. */
  const ofFamily = (it: Pick<Job, "id" | "queueName" | "parent">) => (job: Job) =>
    (job.queueName === it.queueName && job.id === it.id) ||
    (it.parent !== undefined && job.id === it.parent.id && it.parent.queueKey.endsWith(`:${job.queueName}`));

  let calls = 0;
  /** The options of a job, with the trace it is added in, and which call that was. */
  const carrying = <T extends Options>(options: T | undefined, call: string, children = false): T => {
    const trace = probe.trace.getStore();
    const metadata = JSON.stringify({ ...carrierOf(options), ...(trace && { [CARRIER_KEY]: trace.header }), [ADDED_KEY]: call, ...(children && { [CHILDREN_KEY]: 1 }) });
    return { ...options, telemetry: { ...options?.telemetry, metadata } } as T;
  };
  const newCall = () => `${process.pid}-${++calls}`;

  const due = (delay: unknown) => (Number(delay) > 0 ? probe.date() + Number(delay) : undefined);
  // Calls about one job, or one group of which a single job is kept, take turns:
  // what each did can then be told from what is there before and after.
  const turns = new Map<string, Promise<unknown>>();
  const inTurn = async <T>(keys: string[], fn: () => Promise<T>): Promise<T> => {
    if (!keys.length) return fn();
    const before = keys.map((key) => turns.get(key));
    const run = Promise.all(before).then(fn);
    const done = run.catch(() => {});
    for (const key of keys) turns.set(key, done);
    void done.then(() => {
      for (const key of keys) if (turns.get(key) === done) turns.delete(key);
    });
    return run;
  };
  const groupOf = (options: Options | undefined) => options?.deduplication?.id ?? options?.debounce?.id;
  const keysOf = (queue: QueueLike, all: Array<Options | undefined>) => [
    ...new Set(
      all.flatMap((it) => {
        const group = groupOf(it);
        return [...(it?.jobId === undefined ? [] : [`${queue.name}\0job\0${it.jobId}`]), ...(group === undefined ? [] : [`${queue.name}\0group\0${group}`])];
      }),
    ),
  ];
  /** Whether this is the first to say that a job is queued. */
  const first = async (queue: QueueLike, id: string) =>
    (await look(async () => (await clientOf(queue)).set(queue.toKey(`${QUEUED_KEY}:${id}`), "1", "PX", QUEUED_FOR, "NX"))) !== null;
  const forget = (queue: QueueLike, id: string) => look(async () => (await clientOf(queue)).del(queue.toKey(`${QUEUED_KEY}:${id}`)));
  /**
   * Adds jobs, and says which are queued: not one that was there before, nor
   * one that was never added. Those they took the place of are cancelled.
   */
  const adding = (queue: Queue, given: Array<{ name: string; opts?: Options | undefined }>, run: () => Promise<Job[]>) => {
    const keys = keysOf(queue, given.map((it) => it.opts));
    const add = async () => {
      const last = keys.length ? await look(async () => (await clientOf(queue)).eval(LAST_EVENT, 1, queue.toKey("events")) as Promise<string>) : undefined;
      const jobs = await run();
      const ids = [...new Set(jobs.map((it) => String(it.id)))];
      const since =
        last === undefined
          ? undefined
          : await look(async () => (await clientOf(queue)).eval(SINCE, 1, queue.toKey("events"), last, ...ids) as Promise<[number[], string[][]]>);
      for (const job of jobs) {
        if (job.id === undefined) continue;
        const at = ids.indexOf(String(job.id));
        for (const id of since?.[1][at]?.splice(0) ?? []) probe.steps(queue.name, job.name, id).cancelled();
        const { jobId, deduplication } = job.opts;
        // BullMQ gives a job it could not add the error's number.
        if (/^-\d+$/.test(String(job.id))) continue;
        if (jobId !== undefined || groupOf(job.opts) !== undefined) {
          const there = await look(() => modules.Job.fromId(queue, String(job.id)));
          // One that ran and was removed by now has left its events.
          if (there ? callOf(there) !== callOf(job) : since && since[0][at]!-- <= 0) continue;
          if (deduplication?.keepLastIfActive && !(await first(queue, String(job.id)))) continue;
        }
        steps(job).queued(due(job.delay));
      }
      return jobs;
    };
    return inTurn(keys, () => queuing(namedIn(queue.name, given), add));
  };

  // Queuing.

  patch(modules.Job, "create", (create) => async (self, queue: Queue, name: string, data: unknown, options?: Options) => {
    const call = newCall();
    const run = async () => [(await create(self, queue, name, data, carrying(options, call))) as Job];
    const [job] = await changing(`a BullMQ job for ${queue.name}`, (job) => callOf(job) === call, () => adding(queue, [{ name, opts: options }], run), [queue.name]);
    return job;
  });
  patch(modules.Job, "createBulk", (create) => (self, queue: Queue, jobs: Array<{ name: string; opts?: Options }>, ...rest: unknown[]) => {
    const calls = new Set<unknown>();
    const each = jobs.map((it) => {
      const call = newCall();
      calls.add(call);
      return { ...it, opts: carrying(it.opts, call) };
    });
    const run = async () => (await create(self, queue, each, ...rest)) as Job[];
    return changing(`BullMQ jobs for ${queue.name}`, (job) => calls.has(callOf(job)), () => adding(queue, jobs, run), [queue.name]);
  });

  // A flow's jobs run once those below them have: only the lowest are queued.
  const withTraces = (producer: { telemetry?: unknown }, node: Node): Node =>
    // One that gives its jobs OpenTelemetry's context gives them no other.
    producer.telemetry
      ? node
      : {
          ...node,
          opts: carrying(node.opts, newCall(), Boolean(node.children?.length)),
          ...(node.children && { children: node.children.map((it) => withTraces(producer, it)) }),
        };
  const lowest = (tree: Tree): Job[] => (tree.children?.length ? tree.children.flatMap(lowest) : [tree.job]);
  const queueBehind = (job: Job) => (job as unknown as { queue: QueueLike }).queue;
  const addFlows = (producer: { telemetry?: unknown }, flows: Node[], run: (flows: Node[]) => Promise<Tree[]>) => {
    const traced = flows.map((it) => withTraces(producer, it));
    const all = (node: Node): Node[] => [node, ...(node.children ?? []).flatMap(all)];
    const nodes = traced.flatMap(all);
    const calls = new Set(nodes.map((it) => callOf({ opts: it.opts ?? {} })));
    const queues = new Set(nodes.map((it) => it.queueName));
    const named = nodes.filter((it) => !it.children?.length).flatMap((it) => namedIn(it.queueName, [it]));
    const add = async () => {
      const trees = await run(traced);
      for (const job of trees.flatMap(lowest)) {
        const there = job.opts.jobId === undefined ? undefined : await look(() => modules.Job.fromId(queueBehind(job), String(job.id)));
        if (!there || callOf(there) === callOf(job)) steps(job).queued(due(job.delay));
      }
      return trees;
    };
    return changing(`a BullMQ flow for ${flows[0]?.queueName}`, (job) => calls.has(callOf(job)) && queues.has(job.queueName), () => queuing(named, add), queues);
  };
  patch(modules.FlowProducer.prototype, "add", (add) => async (producer, flow: Node, ...rest: unknown[]) => {
    // What is not a flow is BullMQ's to refuse.
    if (!flow) return add(producer, flow, ...rest);
    const [tree] = await addFlows(producer, [flow], async ([traced]) => {
      const tree = (await add(producer, traced, ...rest)) as Tree | undefined;
      return tree ? [tree] : [];
    });
    return tree;
  });
  patch(modules.FlowProducer.prototype, "addBulk", (addBulk) => async (producer, flows: Node[]) => {
    if (!Array.isArray(flows) || !flows.every(Boolean)) return addBulk(producer, flows);
    return addFlows(producer, flows, async (traced) => ((await addBulk(producer, traced)) as Tree[] | undefined) ?? []);
  });

  // Changing.

  const attempts = new WeakMap<object, Attempt>();
  const isScheduled = (job: Job) => String(job.id).startsWith("repeat:");
  const isWaiting = async (job: Job) => WAITING.includes((await look(() => job.getState())) ?? "");
  /**
   * Runs what may take jobs off the queue, and says which it took. `list`
   * gives those that wait, and the ones to look below too.
   */
  const change = <T>(id: string, about: Pending["about"], list: () => Promise<{ waiting: Job[]; above?: Job[] }>, run: () => Promise<T>) =>
    changing(id, about, async () => {
      const { waiting, above = [] } = (await look(list)) ?? { waiting: [] };
      const below: Array<{ job: Job; found: Below[] }> = [];
      for (const job of above) {
        const found = await look(async () => (await clientOf(queueBehind(job))).eval(BELOW, 1, queueBehind(job).toKey(String(job.id))) as Promise<Below[]>);
        if (found?.length) below.push({ job, found });
      }
      const result = await run();
      for (const job of waiting) {
        if ((await look(() => job.getState())) !== "unknown") continue;
        steps(job).cancelled();
        if (isScheduled(job)) await forget(queueBehind(job), String(job.id));
        await parentOf(queueBehind(job), job);
      }
      for (const { job, found } of below) {
        const gone = await look(async () => (await clientOf(queueBehind(job))).eval(GONE, found.length, ...found.map(([key]) => key)) as Promise<number[]>);
        for (const [i, [key, name]] of found.entries()) if (gone?.[i]) probe.steps(named(key)[0], name, named(key)[1]).cancelled();
        // With nothing left below it, it is queued itself, unless it is gone too.
        await release(queueBehind(job), ownKey(job));
      }
      return result;
    });

  // Each run of a scheduler's job queues the next.
  const scheduler = modules.JobScheduler?.prototype;
  /** A scheduler's next job, while it waits. */
  const nextOf = async (queue: QueueLike, id: string): Promise<Job | undefined> =>
    look(async () => {
      const next = await (await clientOf(queue)).zscore(queue.toKey("repeat"), id);
      const job = next === null ? undefined : await modules.Job.fromId(queue, `repeat:${id}:${Number(next)}`);
      return job && (await isWaiting(job)) ? job : undefined;
    });
  const ofSchedules = (name: string) => (job: Job) => job.queueName === name && isScheduled(job);
  if (has(scheduler, "upsertJobScheduler")) {
    patch(scheduler!, "upsertJobScheduler", (upsert) => (queue: QueueLike, id: string, ...args: unknown[]) =>
      changing(`a BullMQ schedule for ${queue.name}`, ofSchedules(queue.name), () => inTurn([`${queue.name}\0schedule\0${id}`], async () => {
        const before = await nextOf(queue, id);
        const job = (await upsert(queue, id, ...args)) as Job | undefined;
        // An application sets its schedules each time it starts: the next job may be the one that was there.
        if (before && before.id === job?.id) return job;
        if (before && !(await look(() => modules.Job.fromId(queue, String(before.id))))) {
          steps(before).cancelled();
          await forget(queue, String(before.id));
        }
        // Redis works out when the next is due.
        const next = job?.id === undefined ? undefined : await look(() => modules.Job.fromId(queue, String(job.id)));
        // Another process may have set it at the same time.
        if (next && (await first(queue, String(next.id)))) probe.trace.run(undefined, () => steps(next).queued(due(next.delay)));
        return job;
      }), [queue.name]),
    );
  }
  if (has(scheduler, "removeJobScheduler")) {
    patch(scheduler!, "removeJobScheduler", (remove) => (queue: QueueLike, id: string, ...args: unknown[]) => {
      const list = async () => {
        const next = await nextOf(queue, id);
        return { waiting: next ? [next] : [] };
      };
      return change(`a BullMQ schedule for ${queue.name}`, ofSchedules(queue.name), list, () => remove(queue, id, ...args));
    });
  }

  const queueProto = modules.Queue.prototype;
  const jobs = modules.Job.prototype;
  const family = async (job: Job | undefined) => (job ? { waiting: (await isWaiting(job)) ? [job] : [], above: [job] } : { waiting: [] });
  patch(jobs, "remove", (remove) => (job: Job, ...args: unknown[]) =>
    change(`a BullMQ job of ${job.queueName}`, ofFamily(job), () => family(job), () => remove(job, ...args)),
  );
  if (has(jobs, "removeUnprocessedChildren")) {
    patch(jobs, "removeUnprocessedChildren", (remove) => (job: Job, ...args: unknown[]) =>
      change(`BullMQ jobs below one of ${job.queueName}`, ofFamily(job), async () => ({ waiting: [], above: [job] }), () => remove(job, ...args)),
    );
  }
  // Only one that is over can be, and by now it may be again.
  patch(jobs, "retry", (retry) => (job: Job, ...args: unknown[]) =>
    changing(`a BullMQ job of ${job.queueName}`, ofFamily(job), () => queuing([steps(job)], async () => {
      const result = await retry(job, ...args);
      steps(job).queued();
      return result;
    })),
  );
  // It waits before and after, but for another time.
  for (const method of ["promote", "changeDelay"]) {
    patch(jobs, method, (run) => (job: Job, ...args: unknown[]) =>
      changing(`a BullMQ job of ${job.queueName}`, ofFamily(job), () => queuing([steps(job)], async () => {
        const result = await run(job, ...args);
        const [name, delay] = [steps(job), method === "promote" ? 0 : args[0]];
        name.cancelled();
        name.queued(due(delay));
        return result;
      })),
    );
  }
  patch(queueProto, "remove", (remove) => (queue: Queue, id: string, ...rest: unknown[]) =>
    change(
      `a BullMQ job of ${queue.name}`,
      ofQueue(queue.name),
      async () => family(await modules.Job.fromId(queue, id)),
      () => remove(queue, id, ...rest),
    ),
  );
  const waitingIn = async (queue: Queue, types: string[]) => ({ waiting: (await queue.getJobs(types)).filter((it) => it !== undefined) });
  for (const method of ["drain", "obliterate"]) {
    patch(queueProto, method, (run) => (queue: Queue, ...args: unknown[]) =>
      change(`the BullMQ queue ${queue.name}`, ofQueue(queue.name), () => waitingIn(queue, WAITING), () => run(queue, ...args)),
    );
  }
  if (has(queueProto, "clean")) {
    patch(queueProto, "clean", (clean) => (queue: Queue, grace: unknown, limit: unknown, type?: string, ...rest: unknown[]) => {
      const state = type === "wait" ? "waiting" : type;
      const run = () => clean(queue, grace, limit, type, ...rest);
      if (!state || !WAITING.includes(state)) return run();
      return change(`the BullMQ queue ${queue.name}`, ofQueue(queue.name), () => waitingIn(queue, [state]), run);
    });
  }
  for (const [method, from] of [["promoteJobs", ["delayed"]], ["retryJobs", ["failed", "completed"]]] as const) {
    if (!has(queueProto, method)) continue;
    patch(queueProto, method, (run) => (queue: Queue, ...args: unknown[]) =>
      changing(`the BullMQ queue ${queue.name}`, ofQueue(queue.name), async () => {
        const before = (await look(() => queue.getJobs([...from]))) ?? [];
        const jobs = before.flatMap((it) => (it ? [steps(it)] : []));
        return queuing(jobs, async () => {
          const result = await run(queue, ...args);
          for (const job of before) {
            const now = job && (await look(() => modules.Job.fromId(queue, String(job.id))));
            const state = now && (await look(() => now.getState()));
            // One that has run again by now may be as it was.
            if (!job || !now || (now.attemptsMade === job.attemptsMade && (from as readonly unknown[]).includes(state))) continue;
            if (method === "promoteJobs") steps(job).cancelled();
            steps(job).queued();
          }
          return result;
        });
      }),
    );
  }

  // Running.

  const traceOf = (job: Pick<Job, "opts">): Trace | undefined => {
    const carrier = carrierOf(job.opts);
    // OpenTelemetry's own is in the request's trace as well, if the application follows requests.
    const header = carrier[CARRIER_KEY] ?? carrier["traceparent"];
    return typeof header === "string" ? parseTraceparent(header) : undefined;
  };
  // Those that were taken by hand: whoever settles one may have it from Redis again, as another object.
  const taken = new Map<string, Attempt>();
  const nameOf = (job: Job) => `${job.queueName}\0${job.id}`;
  const start = (job: Job) => {
    const attempt: Attempt = { run: steps(job).started(traceOf(job)), over: false, handled: false };
    attempts.set(job, attempt);
    // Set again later, the schedule can give another job the same id.
    if (isScheduled(job)) void forget(queueBehind(job), String(job.id));
    return attempt;
  };
  const nameIn = (queueKey: string) => queueKey.slice(queueKey.lastIndexOf(":") + 1);
  const attemptOf = (job: Job) => attempts.get(job) ?? taken.get(nameOf(job)) ?? start(job);
  /** Says that a job is queued, if it waited for its children and Redis has queued it since. */
  const release = async (queue: QueueLike, { id, queueKey }: NonNullable<Job["parent"]>, waits = false) => {
    await look(async () => {
      const name = nameIn(queueKey);
      const found = (await (await clientOf(queue)).eval(RELEASED, 2, `${queueKey}:${id}`, `${queueKey}:waiting-children`, id, waits ? "1" : "0")) as string[] | null;
      if (!found) return;
      const [job, options, delay] = found as [string, string, string];
      const its = { telemetry: { metadata: (JSON.parse(options) as { tm?: string }).tm ?? "{}" } };
      probe.trace.run(traceOf({ opts: its }), () => probe.steps(name, job, id).queued(due(delay)));
    });
  };
  const parentOf = async (queue: QueueLike, { parent }: Job) => {
    if (parent) await release(queue, parent);
  };
  const ownKey = (job: Job) => ({ id: String(job.id), queueKey: queueBehind(job).toKey("").slice(0, -1) });
  /** The last of the jobs that were not added while this one ran is queued as it ends. */
  const lastOf = async (queue: QueueLike, { id, opts: { deduplication } }: Job) => {
    if (!deduplication?.keepLastIfActive) return;
    await look(async () => {
      const last = await (await clientOf(queue)).get(queue.toKey(`de:${deduplication.id}`));
      const job = last && last !== id ? await modules.Job.fromId(queue, last) : undefined;
      if (job && (await first(queue, String(last)))) probe.trace.run(traceOf(job), () => steps(job).queued(due(job.delay)));
    });
  };

  patch(modules.Worker.prototype, "callProcessJob", (call) => async (worker, job: Job, ...rest: unknown[]) => {
    await told(job);
    const attempt = attempts.get(job) ?? start(job);
    attempt.handled = true;
    return probe.trace.run(attempt.run.trace, () => call(worker, job, ...rest));
  });
  /** The job is over here, for now or for good. */
  const leave = async (job: Job, attempt: Attempt) => {
    const { moved } = attempt;
    delete attempt.moved;
    attempt.over = true;
    taken.delete(nameOf(job));
    const end = moved && probe.work.add({ kind: "message", id: `a BullMQ job of ${job.queueName}` });
    attempt.run.end();
    await moved?.();
    end?.();
  };
  patch(modules.Worker.prototype, "processJob", (process) => async (worker, job: Job, ...rest: unknown[]) => {
    try {
      return await process(worker, job, ...rest);
    } finally {
      const attempt = attempts.get(job);
      if (attempt) {
        // One that puts itself back has done what it could for now.
        if (!attempt.over) attempt.run.finished();
        await leave(job, attempt);
      }
    }
  });
  // An application that takes jobs off a queue itself settles them itself
  // too: what it does meanwhile is its own work.
  patch(modules.Worker.prototype, "getNextJob", (next) => async (worker, ...args: unknown[]) => {
    const job = (await next(worker, ...args)) as Job | undefined;
    if (job && !attempts.has(job)) {
      const attempt = start(job);
      attempt.run.end();
      taken.set(nameOf(job), attempt);
    }
    return job;
  });
  if (probe.clock) {
    patch(modules.Worker.prototype, "getBlockTimeout", (timeout) => (worker, until: unknown) => {
      const seconds = timeout(worker, until) as number;
      return until && seconds > LOOK_EVERY ? LOOK_EVERY : seconds;
    });
  }

  // Redis lets go of a job whose worker has not renewed its hold in time, by
  // its own clock. BullMQ renews by the application's, which may stand still.
  if (probe.clock && has(modules.LockManager?.prototype, "trackJob")) {
    const always = new WeakSet<object>();
    patch(modules.LockManager!.prototype, "trackJob", (track) => (manager: { trackedJobs?: Map<string, object> }, ...args: unknown[]) => {
      const held = manager.trackedJobs;
      if (held && !always.has(held)) {
        always.add(held);
        held.set = (id, job) => Map.prototype.set.call(held, id, { ...job, ts: -Infinity }) as typeof held;
      }
      return track(manager, ...args);
    });
  }

  /** Queues a job again, once what it does now is over. False for one that is not known to run here. */
  const again = async (job: Job, moved: () => void | Promise<void>) => {
    const attempt = attempts.get(job) ?? taken.get(nameOf(job));
    if (!attempt) return false;
    attempt.moved = () => probe.trace.run(attempt.run.trace, moved);
    if (attempt.handled) return true;
    attempt.run.finished();
    await leave(job, attempt);
    return true;
  };
  const later = (job: Job, delay: unknown) => () => steps(job).queued(due(delay));
  /** Settles a job, which can queue another: that one is to start only once this has been said. */
  const settling = <T>(job: Job, fn: () => Promise<T>) => {
    if (!job.parent && !job.opts.deduplication?.keepLastIfActive) return fn();
    const about = job.parent ? ofFamily(job) : ofQueue(job.queueName);
    const onto = job.parent ? nameIn(job.parent.queueKey) : job.queueName;
    return changing(`a BullMQ job of ${job.queueName}`, about, fn, [onto]);
  };
  const settled = async (job: Job) => {
    await parentOf(queueBehind(job), job);
    await lastOf(queueBehind(job), job);
  };
  patch(jobs, "moveToCompleted", (complete) => (job: Job, ...args: unknown[]) => {
    const attempt = attemptOf(job);
    return settling(job, async () => {
      const result = await complete(job, ...args);
      attempt.run.finished();
      await settled(job);
      await leave(job, attempt);
      return result;
    });
  });
  patch(jobs, "shouldRetryJob", (should) => async (job: Job, ...args: unknown[]) => {
    const retry = (await should(job, ...args)) as [boolean, number | undefined];
    const attempt = attempts.get(job);
    if (attempt) attempt.retry = retry;
    return retry;
  });
  patch(jobs, "moveToFailed", (fail) => (job: Job, error: unknown, ...args: unknown[]) => {
    // One refused before its handler was called never started.
    const attempt = attemptOf(job);
    attempts.set(job, attempt);
    delete attempt.retry;
    return settling(job, async () => {
      let done = false;
      try {
        const result = await fail(job, error, ...args);
        done = true;
        return result;
      } finally {
        attempt.run.failed(error);
        const [retried, delay] = attempt.retry ?? [false, undefined];
        if (done && retried) attempt.moved = () => probe.trace.run(attempt.run.trace, later(job, delay));
        else if (done) await settled(job);
        await leave(job, attempt);
      }
    });
  });
  patch(jobs, "moveToDelayed", (move) => async (job: Job, timestamp: number, ...args: unknown[]) => {
    const result = await move(job, timestamp, ...args);
    await again(job, later(job, timestamp - probe.date()));
    return result;
  });
  if (has(jobs, "moveToWaitingChildren")) {
    patch(jobs, "moveToWaitingChildren", (move) => async (job: Job, ...args: unknown[]) => {
      // It may start again here before this has said that it is queued.
      let tell = () => {};
      const mine = { about: ofFamily(job), done: new Promise<void>((resolve) => (tell = resolve)) };
      pending.add(mine);
      const said = () => {
        pending.delete(mine);
        tell();
      };
      let waits: unknown;
      try {
        waits = await move(job, ...args);
      } finally {
        if (!waits) said();
      }
      // The last of them may be done by now, and has left it to this to say so.
      if (waits) {
        const there = await again(job, () => release(queueBehind(job), ownKey(job), true).finally(said));
        if (!there) said();
      }
      return waits;
    });
  }
  if (has(jobs, "moveToWait")) {
    patch(jobs, "moveToWait", (move) => async (job: Job, ...args: unknown[]) => {
      const result = await move(job, ...args);
      await again(job, later(job, 0));
      return result;
    });
  }
}

/**
 * Runs each job in its trace in a process that BullMQ starts for a processor
 * in a file of its own, where it is given no more than the job.
 */
export function followSandbox(trace: BullProbe["trace"], main = process.argv[1] ?? ""): void {
  if (!process.send || !/[\\/]bullmq[\\/]dist[\\/].*[\\/]main\.js$/.test(main)) return;
  const emit = process.emit as (...args: unknown[]) => boolean;
  process.emit = function (this: unknown, ...args: unknown[]) {
    const { opts } = (args[0] === "message" && (args[1] as { job?: { opts?: Options & { tm?: string } } } | null)?.job) || {};
    const metadata = opts?.telemetry?.metadata ?? opts?.tm;
    const header = metadata && carrierOf({ telemetry: { metadata } })[CARRIER_KEY];
    const its = typeof header === "string" ? parseTraceparent(header) : undefined;
    return its ? trace.run(its, () => emit.apply(this, args)) : emit.apply(this, args);
  } as typeof process.emit;
}
