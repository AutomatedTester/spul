// The jobs a service queues and runs through pg-boss, without a word from
// the application: each is reported as `job(queue, kind, id)` reports one,
// with its queue's name as its kind. The trace of the request that queued a
// job goes with it, in the row pg-boss keeps, so a worker in another process
// runs it in that trace.
//
// - A worker polls on real time, and often, so a job starts as soon as it is
//   there rather than once the clock has moved by a polling interval. A poll
//   that finds nothing is not work.
// - What pg-boss asks of the database for itself is neither work nor
//   recorded. What a handler asks of it is.
//
// pg-boss is an ES module of classes, and its `Manager` is what every call
// goes through; it is patched there. A version without what is needed is
// left as it is, with a warning.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { Natives, VirtualClock } from "./clock.ts";
import { parseTraceparent, type Trace } from "./http.ts";
import type { JobProbe, Run, Steps } from "./jobs.ts";
import type { Work } from "./work.ts";

/** How often an idle worker looks for jobs, on real time. */
const POLL_MS = 50;
/** How often the probe looks whether an application's transaction has ended. */
const COMMIT_POLL_MS = 10;
/** How long a job waits for the service's clock to be where the database's is. */
const CATCH_UP_MS = 5000;
/** Where a job's trace is kept, beside what OpenTelemetry keeps there. */
export const CARRIER_KEY = "spul-traceparent";

/** Whose statements are running: pg-boss's own, or the application's. */
export type Asking = "pg-boss" | "application";

/** What the instrumentation needs from the rest of the probe. */
export interface BossProbe extends JobProbe {
  work: Work;
  steps: (queue: string, job: string, id: string) => Steps;
  /** Who runs the statements in this call, where it is known. */
  asking: AsyncLocalStorage<Asking | undefined>;
  clock: VirtualClock | undefined;
  own: Natives;
  /** An id for a job: seeded, under a virtual clock. */
  uuid(): string;
  /** Whether the daemon is there. */
  connected(): boolean;
}

type Method = (this: never, ...args: never[]) => unknown;

export interface Database {
  executeSql(text: string, values?: unknown[], ...rest: unknown[]): Promise<{ rows: Array<Record<string, unknown>> }>;
  withTransaction?(fn: (tx: Database) => unknown, ...rest: unknown[]): Promise<unknown>;
}

export interface PgBossClock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(handle: unknown): void;
}

interface PgBossJob {
  id: string;
  retryCount?: number;
}

interface PgBossWorker {
  name: string;
  clock: object;
  fetch(): Promise<PgBossJob[] | undefined>;
  onFetch(jobs: PgBossJob[]): Promise<void>;
  notify(): void;
}

export interface Manager {
  db: Database;
  config: { schema: string; clock?: PgBossClock; __test__enableSpies?: boolean };
  workers: Map<string, PgBossWorker>;
}

type Options = Record<string, unknown> & { db?: Database };
export type Carrier = Record<string, string> | null;

/** What of pg-boss's modules is used. */
export interface PgBossModules {
  Manager: { prototype: object };
  /** Whether a worker's clock is pg-boss's own, and not one the application drives. */
  isOwnClock(clock: object): boolean;
  /** Where the trace is kept with a job. Without it, `carried` and `traceOf` do that. */
  Telemetry?: { prototype: object };
  /** The arguments of a call that adds jobs or takes some, as the manager is to have them. */
  carried?(args: unknown[]): unknown[];
  traceOf?(job: object): Trace | undefined;
  /** Whether a manager can be followed at all. */
  follows?(manager: Manager): boolean;
}

const MANAGER = ["createJob", "insert", "upsert", "update", "work", "addWorker", "fetch", "complete", "fail"] as const;
/** The calls that a trace goes with. The rest know a handler's transaction by the very object it was given. */
const CARRYING: ReadonlySet<string> = new Set(["createJob", "insert", "upsert", "fetch", "flow"]);
const CHANGES = ["cancel", "deleteJob", "resume", "retry"] as const;
const CLEARS = ["deleteQueuedJobs", "deleteAllJobs", "deleteQueue"] as const;

/** A job that runs, or ran, in this process. */
interface Attempt {
  id: string;
  run: Run;
  retries: number;
  /** Why the handler failed, if it did. */
  error?: unknown;
  /** Taken by the application itself, with `fetch`. */
  fetched: boolean;
  /** Whether what became of it has been reported. */
  over: boolean;
}

/** A job as its row in the database has it. */
interface Row {
  id: string;
  name: string;
  state: string;
  retries: number;
  /** When it may start, in milliseconds, by the database's clock. */
  start: number;
  /** How long that is from now: 0 or less when it may start at once. */
  wait: number;
  /** Whether it has ever been claimed. */
  ran: boolean;
  output: unknown;
  /** The job it was made from when that failed for good, and how often that had been tried again. */
  source: string;
  sourceRetries: number;
}

const waiting = (row: Row) => row.state === "created" || row.state === "retry";
const internal = (queue: unknown) => typeof queue !== "string" || queue.startsWith("__pgboss__");
const keyOf = (queue: string, id: string) => `${queue}\0${id}`;

function idsOf(arg: unknown): string[] {
  const all = Array.isArray(arg) ? arg : [arg];
  return all.map((it: unknown) => (typeof it === "string" ? it : (it as PgBossJob)?.id)).filter((id) => typeof id === "string");
}

/** What a failed job's row says went wrong. */
function errorOf(output: unknown): unknown {
  const message = (output as { message?: unknown } | null)?.message;
  return typeof message === "string" ? new Error(message) : (JSON.stringify(output) ?? "failed");
}

/** Reads jobs from their rows, blocked ones (which wait for others to finish) apart. */
async function read(manager: Manager, where: string, values: unknown[], db = manager.db): Promise<Row[]> {
  // Rounded up: at a time a fraction earlier, the job may not start yet.
  const { rows } = await db.executeSql(
    `SELECT id, name, state::text AS state, retry_count AS retries, output, source_id AS source, source_retry_count AS "sourceRetries",
        started_on IS NOT NULL AS ran,
        ceil(extract(epoch FROM start_after) * 1000)::float8 AS start,
        ceil(extract(epoch FROM start_after - now()) * 1000)::float8 AS wait
      FROM ${manager.config.schema}.job WHERE NOT blocked AND ${where} ORDER BY created_on, id`,
    values,
  );
  return rows.map((row) => ({ ...row, retries: Number(row.retries), sourceRetries: Number(row.sourceRetries), start: Number(row.start), wait: Number(row.wait) }) as Row);
}

const byId = (manager: Manager, queue: string, ids: string[], db?: Database) =>
  read(manager, "name = $1 AND id = ANY($2::uuid[])", [queue, ids], db);

/** Patches pg-boss's classes. Throws when this version has not got them. */
export function instrumentPgBoss(modules: PgBossModules, probe: BossProbe): void {
  const proto = modules.Manager.prototype as Record<string, Method>;
  const telemetry = modules.Telemetry?.prototype as Record<string, Method> | undefined;
  const missing = [
    ...[...MANAGER, ...CHANGES, ...CLEARS].filter((name) => typeof proto[name] !== "function"),
    ...["send", "process"].filter((name) => telemetry && typeof telemetry[name] !== "function"),
  ];
  if (missing.length) throw new Error(`this version has no ${missing.join(", ")}`);

  const { clock, own } = probe;
  const quietly = <T>(fn: () => T): T => probe.asking.run("pg-boss", fn);
  const job = (queue: string, id: string) => probe.steps(queue, queue, id);
  const wake = (manager: Manager, queue: string) => {
    for (const worker of manager.workers.values()) if (worker.name === queue) worker.notify();
  };
  const queued = (manager: Manager, row: Row) => {
    // One that waits no more was claimed before this looked, so it was due.
    job(row.name, row.id).queued(waiting(row) && row.wait > 0 ? probe.date() + row.wait : undefined);
    wake(manager, row.name);
  };
  // pg-boss has done what it was asked by the time this looks at what came
  // of it, so a look that fails must not fail the call.
  const look = async (fn: () => Promise<void>) => {
    try {
      await quietly(fn);
    } catch (e) {
      process.emitWarning(`the Spul service probe could not follow a pg-boss job: ${String(e)}`);
    }
  };

  // The jobs sent, or failed and perhaps queued again, that are still to be
  // reported so. A job that starts here waits for its own report, and for
  // those of failed ones, as it may be what one of them left. A job is then
  // always recorded queued before it is started. (The daemon sees to that
  // for a job another process starts.)
  const reporting = new Map<Promise<void>, { failed: boolean; jobs: ReadonlySet<string> }>();
  const toReport = (jobs: string[], failed = false) => {
    let done = () => {};
    const it = new Promise<void>((resolve) => (done = resolve));
    reporting.set(it, { failed, jobs: new Set(jobs) });
    return () => {
      reporting.delete(it);
      done();
    };
  };
  // One sent in a transaction still open is reported as that leaves it.
  const unreported = (queue: string, id: string) => [...reporting.values()].some((it) => !it.failed && it.jobs.has(keyOf(queue, id)));
  const reported = async (jobs: string[]) => {
    const theirs = [...reporting].filter(([, it]) => it.failed || jobs.some((id) => it.jobs.has(id)));
    await Promise.all(theirs.map(([it]) => it));
  };

  /**
   * Calls `then` once what was done through `db` can be seen by others: at
   * once without a `db`, and when the application's transaction has ended
   * with one, which this does not wait for. That is work until then.
   */
  const onceSeen = async (manager: Manager, db: Database | undefined, then: () => Promise<void>, lost = () => {}) => {
    if (!db) return look(then);
    let xid: unknown;
    try {
      const { rows } = await quietly(() => db.executeSql("SELECT pg_current_xact_id()::text AS xid"));
      xid = rows[0]?.xid;
    } catch {
      // The transaction has failed, and nothing done in it will be seen.
      return lost();
    }
    const end = probe.work.add({ kind: "message", id: "a transaction with pg-boss" });
    const ended = async () => {
      while (probe.connected()) {
        const { rows } = await manager.db.executeSql("SELECT pg_xact_status($1::xid8) AS status", [xid]);
        if (rows[0]?.status !== "in progress") return then();
        await new Promise<void>((resolve) => own.setTimeout(resolve, COMMIT_POLL_MS));
      }
      lost();
    };
    void look(() =>
      ended()
        .catch((e) => {
          lost();
          throw e;
        })
        .finally(end),
    );
  };

  /** Reports the jobs in `sending` that are there once they can be seen, and takes back the rest. */
  const report = (manager: Manager, queue: string, sending: Map<string, () => void>, db: Database | undefined) => {
    const done = toReport([...sending.keys()].map((id) => keyOf(queue, id)));
    const takeBack = () => {
      for (const undo of sending.values()) undo();
      done();
    };
    const then = async () => {
      try {
        for (const row of await byId(manager, queue, [...sending.keys()])) {
          // Taken back, or settled by the application, before it could run.
          if (!waiting(row) && !row.ran) continue;
          sending.delete(row.id);
          // Claimed, failed and waiting to be tried again: whoever ran it says
          // that, and this only that it was sent.
          if (row.state === "retry") job(queue, row.id).queued();
          else queued(manager, row);
        }
      } finally {
        takeBack();
      }
    };
    return onceSeen(manager, db, then, takeBack);
  };

  /** Makes work of a job about to be sent. What it returns takes that back, if it was not. */
  const sendingJob = (manager: Manager, queue: string, id: string): (() => void) => {
    const steps = job(queue, id);
    const before = steps.waits();
    const undo = steps.queuing();
    if (!before) return () => undo();
    // One of that id was sent before, and only its row says whether it waits
    // still: another process may have run it.
    return () => {
      const end = probe.work.add({ kind: "message", id: "a job sent again" });
      let still = false;
      void look(async () => {
        still = (await byId(manager, queue, [id])).some(waiting);
      }).finally(() => {
        undo(still);
        end();
      });
    };
  };

  /** Runs something that changes jobs that wait, and reports what became of them. */
  const change = async <T>(manager: Manager, look: () => Promise<Row[]>, db: Database | undefined, run: () => T | Promise<T>) => {
    const end = probe.work.add({ kind: "message", id: "a change to pg-boss jobs" });
    try {
      return await changing(manager, look, db, run);
    } finally {
      end();
    }
  };
  const changing = async <T>(manager: Manager, look: () => Promise<Row[]>, db: Database | undefined, run: () => T | Promise<T>) => {
    const before = (await quietly(look).catch(() => [] as Row[])).filter((row) => !unreported(row.name, row.id));
    const result = await quietly(run);
    const queues = new Set(before.map((row) => row.name).filter((name) => !internal(name)));
    await onceSeen(manager, db, async () => {
      for (const queue of queues) {
        const rows = before.filter((row) => row.name === queue);
        const after = new Map((await byId(manager, queue, rows.map((row) => row.id))).map((row) => [row.id, row]));
        for (const row of rows) {
          const now = after.get(row.id);
          const gone = !now || now.state === "cancelled" || (!waiting(now) && !now.ran);
          const moved = now && waiting(now) && now.start !== row.start;
          if (waiting(row) && (gone || moved)) job(queue, row.id).cancelled();
          if (now && waiting(now) && (!waiting(row) || moved)) queued(manager, now);
        }
      }
    });
    return result;
  };

  /** Replaces a method of `Manager`, except for pg-boss's own queues. */
  const patch = (name: string, make: (original: (manager: Manager, ...args: any[]) => any) => (manager: Manager, ...args: any[]) => unknown) => {
    const original = proto[name] as (...args: unknown[]) => unknown;
    const patched = make((manager, ...args) => original.apply(manager, args));
    proto[name] = function (this: Manager, ...args: unknown[]) {
      if (modules.follows?.(this) === false) return original.apply(this, args);
      return patched(this, ...((CARRYING.has(name) && modules.carried?.(args)) || args));
    } as Method;
  };

  // Queuing.

  patch("createJob", (create) => async (manager, request: { name: string; options?: Options }) => {
    const { name, options = {} } = request;
    if (internal(name)) return create(manager, request);
    for (;;) {
      const id = (options.id as string | undefined) ?? probe.uuid();
      // Work from now on, so that a send nobody waits for is waited for.
      const sending = new Map([[id, sendingJob(manager, name, id)]]);
      let sent: string | null;
      try {
        sent = (await quietly(() => create(manager, { ...request, options: { ...options, id } }))) as string | null;
      } catch (e) {
        sending.get(id)!();
        throw e;
      }
      if (sent !== null) {
        await report(manager, name, sending, options.db);
        return sent;
      }
      // Not sent: there is one like it already, or a run of the service
      // before this one drew the same id.
      sending.get(id)!();
      if (options.id || !(await quietly(() => byId(manager, name, [id], options.db))).length) return null;
    }
  });

  patch("insert", (insert) => async (manager, name: string, jobs: Options[], options: Options = {}, ...rest: unknown[]) => {
    if (internal(name) || !Array.isArray(jobs)) return insert(manager, name, jobs, options, ...rest);
    const sending = new Map<string, () => void>();
    const sent: string[] = [];
    const taken = (ids: string[]) => quietly(() => byId(manager, name, ids, options.db)).then((rows) => new Set(rows.map((row) => row.id)));
    try {
      for (let left = jobs; ; ) {
        const named = left.map((it) => ({ ...it, id: (it.id as string | undefined) ?? probe.uuid() }));
        for (const { id } of named) sending.set(id, sendingJob(manager, name, id));
        const ids = (await quietly(() => insert(manager, name, named, { ...options, returnId: true }, ...rest))) as string[] | null;
        const there = new Set(ids);
        sent.push(...there);
        const missing = named.flatMap(({ id }, at) => (there.has(id) ? [] : [{ id, job: left[at]! }]));
        for (const { id } of missing) {
          sending.get(id)!();
          sending.delete(id);
        }
        // There is one like it already, or a run of the service before this
        // one drew the same id.
        const drawn = missing.filter((it) => !it.job.id);
        const others = drawn.length ? await taken(drawn.map((it) => it.id)) : new Set<string>();
        left = drawn.filter((it) => others.has(it.id)).map((it) => it.job);
        if (!left.length) break;
      }
    } catch (e) {
      // What went before is there, unless it was sent in the transaction
      // that has now failed.
      for (const undo of sending.values()) undo();
      throw e;
    }
    if (sending.size) await report(manager, name, sending, options.db);
    return sent.length && (options.returnId || manager.config.__test__enableSpies) ? sent : null;
  });

  // `update` and `upsert` say which jobs they changed only once they have.
  for (const method of ["update", "upsert"] as const) {
    patch(method, (run) => async (manager, ...args: unknown[]) => {
      const [first, , third] = args as [{ name: string; options?: Options } | string, unknown, Options | undefined];
      const name = typeof first === "string" ? first : first?.name;
      const options = (typeof first === "string" ? third : first?.options) ?? {};
      if (internal(name)) return run(manager, ...args);
      const end = probe.work.add({ kind: "message", id: `pg-boss ${method} ${name}` });
      try {
        const result = (await quietly(() => run(manager, ...args))) as { jobs: string[]; inserted?: number };
        // Changing anything but when it starts leaves it as it was.
        const jobs = result.jobs.filter((id) => !unreported(name, id));
        if (jobs.length && (result.inserted || options.startAfter !== undefined)) {
          await onceSeen(manager, options.db, async () => {
            for (const row of await byId(manager, name, jobs)) {
              if (!waiting(row)) continue;
              if (!result.inserted) job(name, row.id).cancelled();
              queued(manager, row);
            }
          });
        }
        return result;
      } finally {
        end();
      }
    });
  }

  for (const method of CHANGES) {
    patch(method, (run) => (manager, name: string, id: unknown, ...rest: unknown[]) => {
      const ids = idsOf(id);
      if (internal(name) || !ids.length) return run(manager, name, id, ...rest);
      const db = (rest.at(-1) as Options | undefined)?.db;
      return change(manager, () => byId(manager, name, ids, db), db, () => run(manager, name, id, ...rest));
    });
  }
  for (const method of CLEARS) {
    patch(method, (run) => (manager, name?: string, ...rest: unknown[]) => {
      const all = () => read(manager, "state < 'active' AND name = coalesce($1::text, name)", [name ?? null]);
      return change(manager, all, undefined, () => run(manager, name, ...rest));
    });
  }

  // The jobs of a flow are not followed until they start.
  if (typeof proto["flow"] === "function") patch("flow", (flow) => flow);

  // Running.

  // The latest attempt at each job, and each by the job pg-boss gave its
  // worker: one tried again at once can be claimed again before the worker
  // that had it is done with it.
  const latest = new Map<string, Attempt>();
  const attempts = new WeakMap<object, Attempt>();
  const traces = new Map<string, Trace | undefined>();
  const start = (queue: string, it: PgBossJob, fetched = false) => {
    const key = keyOf(queue, it.id);
    const run = job(queue, it.id).started(traces.get(key) ?? modules.traceOf?.(it));
    traces.delete(key);
    const attempt: Attempt = { id: it.id, run, retries: it.retryCount ?? 0, fetched, over: false };
    latest.set(key, attempt);
    attempts.set(it, attempt);
    return attempt;
  };
  /** The attempts that a call to pg-boss names, by their jobs or ids. */
  const attemptsOf = (queue: string, arg: unknown) =>
    (Array.isArray(arg) ? arg : [arg]).flatMap((it: unknown) => {
      const id = typeof it === "string" ? it : (it as PgBossJob)?.id;
      const attempt = (typeof it === "object" && it ? attempts.get(it) : undefined) ?? latest.get(keyOf(queue, id));
      return attempt && !attempt.over ? [attempt] : [];
    });

  /**
   * Says what became of some attempts, as their jobs' rows have it, and what
   * is queued since. One still active is left as it is. Whoever calls this is
   * work until it is done.
   */
  const settled = async (manager: Manager, queue: string, all: Attempt[]) => {
    const its = new Map(all.filter((it) => !it.over).map((it) => [it.id, it]));
    if (!its.size) return;
    const rows = new Map((await byId(manager, queue, [...its.keys()])).map((row) => [row.id, row]));
    const failed: Row[] = [];
    for (const it of its.values()) {
      const row = rows.get(it.id);
      if (it.over || (row?.state === "active" && row.retries === it.retries)) continue;
      it.over = true;
      if (latest.get(keyOf(queue, it.id)) === it) latest.delete(keyOf(queue, it.id));
      const again = row && (row.retries > it.retries || waiting(row));
      if (row?.state === "failed" && !again) failed.push(row);
      if (row?.state === "completed" && !again) it.run.finished();
      else if (again || row?.state === "failed") it.run.failed(it.error ?? errorOf(row.output));
      // Deleted or cancelled as it ran: it is as its handler left it.
      else if (it.error !== undefined) it.run.failed(it.error);
      else it.run.finished();
      // Queued again only once it no longer runs. Another worker may have it
      // by now.
      it.run.end();
      if (again) probe.trace.run(it.run.trace, () => queued(manager, row));
    }
    if (!failed.length) return;
    // Where a job goes that has failed for good, if its queue says so. One
    // retried by hand can fail for good, and leave a letter, more than once.
    const letters = await read(manager, "source_name = $1 AND source_id = ANY($2::uuid[])", [queue, failed.map((row) => row.id)]);
    for (const row of failed) {
      const letter = letters.find((letter) => letter.source === row.id && letter.sourceRetries === row.retries);
      if (letter) probe.trace.run(its.get(row.id)!.run.trace, () => queued(manager, letter));
    }
  };

  patch("work", (work) => (manager, name: string, ...args: unknown[]) => {
    const at = args.length === 1 ? 0 : 1;
    const handler = args[at];
    if (internal(name) || typeof handler !== "function") return work(manager, name, ...args);
    args[at] = async (jobs: PgBossJob[], ...rest: unknown[]) => {
      await reported(jobs.map((it) => keyOf(name, it.id)));
      const its = jobs.map((it) => start(name, it));
      const found = its.map((it) => it.run.trace);
      // Jobs handled together belong to one trace only if all of them do.
      const trace = found.every((it) => it?.trace_id === found[0]?.trace_id) ? found[0] : undefined;
      try {
        return await probe.trace.run(trace, () => handler(jobs, ...rest));
      } catch (e) {
        for (const it of its) it.error = e;
        throw e;
      }
    };
    return work(manager, name, ...args);
  });

  /**
   * Waits until the service's clock is where the database's is. Spul moves
   * the database's first, so a worker can be given a job that is due at a
   * time its own process has yet to reach.
   */
  const caughtUp = async (manager: Manager) => {
    if (!clock) return;
    const { rows } = await manager.db.executeSql("SELECT floor(extract(epoch FROM now()) * 1000)::float8 AS now");
    const now = Number(rows[0]?.now);
    // One on real time is not the session's to move.
    const until = own.Date.now() + CATCH_UP_MS;
    if (Math.abs(now - own.Date.now()) < 60_000) return;
    while (clock.now < now && own.Date.now() < until) await new Promise<void>((resolve) => own.setTimeout(resolve, 1));
  };

  const polls = {
    now: () => (clock ? clock.now : own.Date.now()),
    setTimeout: (fn: () => void, ms: number) => own.setTimeout(fn, Math.min(ms, POLL_MS)),
    clearTimeout: (handle: NodeJS.Timeout) => own.clearTimeout(handle),
    setInterval: (fn: () => void, ms: number) => own.setInterval(fn, ms),
    clearInterval: (handle: NodeJS.Timeout) => own.clearInterval(handle),
  };
  patch("addWorker", (add) => (manager, worker: PgBossWorker) => {
    if (!internal(worker.name)) {
      // One the application drives with a clock of its own polls by that.
      if (modules.isOwnClock(worker.clock)) worker.clock = polls;
      const { fetch, onFetch, name } = worker;
      let end = () => {};
      worker.fetch = async () => {
        const jobs = await quietly(() => fetch.call(worker));
        if (jobs?.length) end = probe.work.add({ kind: "job", id: `${name} ${jobs.map((it) => it.id).join(" ")}`, detail: name });
        return jobs;
      };
      worker.onFetch = async (jobs) => {
        try {
          if (jobs.length) await look(() => caughtUp(manager));
          await onFetch.call(worker, jobs);
        } finally {
          const its = jobs.flatMap((it) => attempts.get(it) ?? []);
          await look(() => settled(manager, name, its));
          // One whose claim pg-boss could not settle is over here all the same.
          for (const it of its) {
            it.over = true;
            it.run.end();
          }
          end();
        }
      };
    }
    return add(manager, worker);
  });

  // An application that takes jobs off a queue itself, in a request say,
  // settles them itself too: what it does meanwhile is its own work.
  patch("fetch", (fetch) => async (manager, name: string, ...rest: unknown[]) => {
    const jobs = (await quietly(() => fetch(manager, name, ...rest))) as PgBossJob[] | null;
    if (internal(name) || !jobs?.length) return jobs;
    await reported(jobs.map((it) => keyOf(name, it.id)));
    for (const it of jobs) start(name, it, true).run.end();
    return jobs;
  });
  for (const method of ["complete", "fail"] as const) {
    patch(method, (settle) => async (manager, name: string, id: unknown, data: unknown, ...rest: unknown[]) => {
      const run = () => settle(manager, name, id, data, ...rest);
      if (internal(name)) return run();
      const db = (rest.at(-1) as Options | undefined)?.db;
      const its = attemptsOf(name, id);
      const mine = new Set(its.map((it) => it.id));
      const others = idsOf(id).filter((id) => !mine.has(id));
      // A job can be settled without having run, too.
      if (others.length) return change(manager, () => byId(manager, name, others, db), db, () => settling(manager, name, its, db, method, data, run));
      return settling(manager, name, its, db, method, data, run);
    });
  }
  const settling = async (manager: Manager, name: string, its: Attempt[], db: Database | undefined, method: string, data: unknown, run: () => unknown) => {
    const failing = method === "fail" && its.length > 0;
    // It may be queued again, and claimed, before this has looked. One that
    // has failed in a transaction is that only once it ends, which can be
    // after a handler that waits for another job.
    const done = failing ? toReport(its.map((it) => keyOf(name, it.id)), !db) : () => {};
    const undo = failing ? its.map((it) => probe.trace.run(it.run.trace, () => job(name, it.id).queuing())) : [];
    const over = () => {
      for (const back of undo) back();
      done();
    };
    try {
      if (failing) for (const it of its) it.error ??= data instanceof Error ? data : errorOf(data);
      const result = await quietly(run);
      // A worker's own completions are looked at together, once it is done.
      if (failing || its.some((it) => it.fetched)) {
        const then = () => settled(manager, name, its).finally(over);
        await onceSeen(manager, db, then, over);
      }
      return result;
    } catch (e) {
      over();
      throw e;
    }
  };

  if (!telemetry) return;
  // The trace, kept with the job as OpenTelemetry's context is.
  type Send = (operation: string, queue: string | null, count: unknown, fn: (carrier: Carrier) => unknown, ids: unknown) => unknown;
  const send = telemetry.send as unknown as Send;
  telemetry.send = function (this: unknown, operation, queue, count, fn, ids) {
    const trace = probe.trace.getStore();
    const carried = (carrier: Carrier) => fn(trace ? { ...carrier, [CARRIER_KEY]: trace.header } : carrier);
    return send.call(this, operation, queue, count, carried, ids);
  } as Send as unknown as Method;
  type Process = (queue: string, jobs: PgBossJob[], carrierOf: (job: PgBossJob) => Carrier | undefined, fn: unknown) => unknown;
  const processJobs = telemetry.process as unknown as Process;
  telemetry.process = function (this: unknown, queue, jobs, carrierOf, fn) {
    for (const it of jobs) {
      const trace = parseTraceparent(carrierOf(it)?.[CARRIER_KEY]);
      if (trace) traces.set(keyOf(queue, it.id), trace);
    }
    return processJobs.call(this, queue, jobs, carrierOf, fn);
  } as Process as unknown as Method;
}
