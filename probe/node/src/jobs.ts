// Jobs on a queue, as the application reports them: the probe cannot tell
// a job queue from any other table or list. A job is work from when it is
// queued until it starts, here or in another process of the service (the
// daemon sees that it did), and while it runs. One queued for later is work
// only once it is due, and one cancelled no longer is. Each step is recorded in the
// trace the job was queued in, which the job also runs in, so the calls it
// makes carry that trace on.

import type { AsyncLocalStorage } from "node:async_hooks";
import type { Trace } from "./http.ts";
import type { Work } from "./work.ts";

interface JobName {
  kind: "job";
  queue: string;
  job: string;
  id: string;
}

export type JobBody =
  | (JobName & { phase: "queued"; due_ms?: number })
  | (JobName & { phase: "started" | "finished" | "cancelled" })
  | (JobName & { phase: "failed"; error: string });

/** What the job API needs from the rest of the probe. */
export interface JobProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: JobBody, trace: Trace | undefined): void;
  /** The service's `Date.now()`. */
  date(): number;
  /** Calls `callback` once the service's clock reaches `due`; what it returns calls that off. */
  at(due: number, callback: () => void): () => void;
}

/** One job, as the application reports it. */
export interface Job {
  /**
   * The job is queued: work until it starts, in any process of the service.
   * Queued to run later, at `due`, it is work only from then on.
   */
  queued(options?: { due?: number | Date }): void;
  /** The job was taken off the queue, and will not run. */
  cancelled(): void;
  /** Runs the job: recorded started, then finished, or failed with what `fn` threw, which is thrown on. */
  run<T>(fn: () => T | Promise<T>): Promise<T>;
}

/** A job that is running. */
export interface Run {
  /** The trace it was queued in, if that is known. */
  trace: Trace | undefined;
  finished(): void;
  failed(error: unknown): void;
  /** The job is no longer work. */
  end(): void;
}

/** A job and its steps, each reported as it happens. */
export interface Steps {
  /** Whether this process queued it, and has not seen it start. */
  waits(): boolean;
  /**
   * The job is queued, though perhaps not for good (in a transaction still
   * open): work, but not recorded. What it returns takes that back,
   * unless it has been recorded since. Queued before by the same id, the job
   * then waits as it did if it `still` does, which the caller has to know: it
   * may have run in another process.
   */
  queuing(): (still?: boolean) => void;
  queued(due?: number): void;
  cancelled(): void;
  started(trace?: Trace): Run;
}

function text(name: string, value: unknown): string {
  const ok = typeof value === "string" || (typeof value === "number" && Number.isFinite(value));
  if (!ok) throw new TypeError(`a job's ${name} must be a string`);
  const s = String(value);
  if (!s) throw new TypeError(`a job's ${name} must not be empty`);
  return s;
}

/** A job's queue, kind and id as strings, checked the same with or without Spul. */
export function checkJob(queue: unknown, kind: unknown, id: unknown): [string, string, string] {
  return [text("queue", queue), text("kind", kind), text("id", id)];
}

/** When a job is due, as a `Date.now` value, checked the same with or without Spul. */
function checkDue(options: { due?: number | Date } | undefined): number | undefined {
  if (options?.due === undefined) return undefined;
  const due = Number(options.due);
  if (!Number.isFinite(due)) throw new TypeError("a job's due must be a time");
  return due;
}

function why(error: unknown): string {
  if (error instanceof Error) return error.message || error.name;
  return String(error) || "failed";
}

/** A job that waits, as far as this process knows. */
interface Waiting {
  /** Ends its work, or calls off its timer. */
  end: () => void;
  trace: Trace | undefined;
  /** When it is to run, if that is later. */
  due: number | undefined;
  /** Whether it was said to be queued. */
  recorded: boolean;
  /** Until it is recorded: the one it took the place of, that was. */
  before: Waiting | undefined;
}

/** The steps of each job the service queues or runs: `(queue, kind, id)` names one. */
export function jobSteps(probe: JobProbe): (queue: string, job: string, id: string) => Steps {
  // One that starts in another process stays: the daemon, which hears of
  // both, stops counting it.
  const queued = new Map<string, Waiting>();
  // Jobs running here: queued() for one of them (the worker claimed it
  // before the application said it was queued) adds no work. Once a run
  // ends, queued() is new work: a failed job queued again for a retry.
  const running = new Map<string, number>();
  return (queue, job, id) => {
    const key = `${queue}\0${id}`;
    const body = { kind: "job", queue, job, id } as const;
    const work = (trace: Trace | undefined, waits: boolean): (() => void) => {
      const it: Parameters<Work["add"]>[0] = { kind: "job", id: `${queue} ${id}`, detail: job };
      if (waits) it.queued = true;
      if (trace) it.trace_id = trace.trace_id;
      return probe.work.add(it);
    };
    const wait = (trace: Trace | undefined, due?: number, queuing = false) => {
      // Queued again: the latest trace is the one it runs in.
      const before = queued.get(key);
      // As it is already: many jobs queued at once are not each a change of
      // the work, which is sent whole.
      if (before && !(queuing && before.recorded) && before.trace === trace && before.due === undefined && due === undefined) return before;
      const told = before?.recorded ? before : before?.before;
      const it: Waiting = { end: () => {}, trace, due, recorded: false, before: told };
      if (due === undefined) it.end = work(trace, true);
      else {
        it.end = probe.at(due, () => {
          it.end = work(trace, true);
        });
      }
      queued.set(key, it);
      // One that was said to be queued may have run in another process since.
      // Until this one is recorded, only that it is listed beside the other
      // says that it waits again.
      if (queuing && before?.recorded) probe.work.tell();
      before?.end();
      return it;
    };
    const said = (it: Waiting) => {
      it.recorded = true;
      it.before = undefined;
    };
    return {
      waits: () => queued.has(key),
      queuing() {
        const it = wait(probe.trace.getStore(), undefined, true);
        return (still = false) => {
          if (it.recorded) return;
          if (queued.get(key) === it) {
            queued.delete(key);
            const { before } = it;
            if (still && before) said(wait(before.trace, before.due !== undefined && before.due > probe.date() ? before.due : undefined));
          }
          it.end();
        };
      },
      queued(due) {
        const trace = probe.trace.getStore();
        const later = due !== undefined && due > probe.date() ? due : undefined;
        if (!running.has(key) || later !== undefined) said(wait(trace, later));
        probe.record(later === undefined ? { ...body, phase: "queued" } : { ...body, phase: "queued", due_ms: later }, trace);
      },
      cancelled() {
        const waiting = queued.get(key);
        queued.delete(key);
        probe.record({ ...body, phase: "cancelled" }, waiting?.trace ?? probe.trace.getStore());
        waiting?.end();
      },
      started(from) {
        const waiting = queued.get(key);
        queued.delete(key);
        running.set(key, (running.get(key) ?? 0) + 1);
        const trace = waiting?.trace ?? from;
        // The running job is work before the queued one ends, so the
        // service is never idle in between.
        const end = work(trace, false);
        waiting?.end();
        probe.record({ ...body, phase: "started" }, trace);
        let done = false;
        let ended = false;
        const settle = (body: JobBody) => {
          if (done) return;
          done = true;
          probe.record(body, trace);
        };
        return {
          trace,
          finished: () => settle({ ...body, phase: "finished" }),
          failed: (error) => settle({ ...body, phase: "failed", error: why(error) }),
          end() {
            if (ended) return;
            ended = true;
            const left = (running.get(key) ?? 1) - 1;
            if (left > 0) running.set(key, left);
            else running.delete(key);
            end();
          },
        };
      },
    };
  };
}

/** The `job(queue, kind, id)` call the probe offers the application. */
export function jobs(probe: JobProbe, steps = jobSteps(probe)): (queue: string, job: string, id: string) => Job {
  return (q, k, i) => {
    const job = steps(...checkJob(q, k, i));
    return {
      queued: (options) => job.queued(checkDue(options)),
      cancelled: () => job.cancelled(),
      async run<T>(fn: () => T | Promise<T>): Promise<T> {
        const run = job.started(probe.trace.getStore());
        try {
          const result = await probe.trace.run(run.trace, fn);
          run.finished();
          return result;
        } catch (error) {
          run.failed(error);
          throw error;
        } finally {
          run.end();
        }
      },
    };
  };
}

/** The job API with no daemon: it checks its arguments and only runs the job. */
export function idleJob(queue?: unknown, kind?: unknown, id?: unknown): Job {
  if (arguments.length) checkJob(queue, kind, id);
  return { queued: (options) => void checkDue(options), cancelled() {}, run: async (fn) => fn() };
}
