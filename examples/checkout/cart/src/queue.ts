// A job queue in Postgres. A job is enqueued inside the transaction that
// makes it due, so it exists exactly when that transaction commits, and is
// claimed with FOR UPDATE SKIP LOCKED, so one worker runs it at a time. It
// runs at least once: a crash after its work but before it is marked done
// runs it again when the service restarts, so handlers are idempotent. The
// service has one worker, and recover() assumes so: it queues again every
// job left running. A failed job waits for retryFailed, which the service
// runs on a schedule (its periodic work), up to MAX_ATTEMPTS attempts.
//
// Each job is reported to Spul's service probe with job("jobs", kind, id):
// queued once it is due, then run through it, so a job is work while it
// waits and while it runs, and runs in the trace it was queued in. Without
// Spul the report only runs the job.
import type pg from "pg";
import { job, type Job } from "../../../../probe/node/src/index.ts";

export type Handler = (payload: unknown) => Promise<void>;

/** How a job is reported: the service probe's `job`. */
export type Report = (queue: string, kind: string, id: string) => Job;

/** A job that has been enqueued: its kind and the id of its row. */
export interface Enqueued {
  kind: string;
  id: string;
}

/** The queue's name in reports: its table. */
const NAME = "jobs";

/** Anything that runs a query: the pool, or a client inside a transaction. */
export interface Queryable {
  query(text: string, values?: unknown[]): Promise<pg.QueryResult>;
}

export class Queue {
  static readonly MAX_ATTEMPTS = 5;

  readonly #pool: pg.Pool;
  readonly #handlers: Record<string, Handler>;
  readonly #now: () => Date;
  readonly #report: Report;
  #draining: Promise<void> | undefined;
  #again = false;

  constructor(pool: pg.Pool, handlers: Record<string, Handler>, now: () => Date = () => new Date(), report: Report = job) {
    this.#pool = pool;
    this.#handlers = handlers;
    this.#now = now;
    this.#report = report;
  }

  /** Adds a job; it is due once `db`'s transaction commits. Pass what it
   * gives back to `queued` after the commit. */
  async enqueue(db: Queryable, kind: string, payload: unknown): Promise<Enqueued> {
    const now = this.#now();
    const { rows } = await db.query(
      "INSERT INTO jobs (kind, payload, created_at, updated_at) VALUES ($1, $2, $3, $3) RETURNING id",
      [kind, JSON.stringify(payload), now],
    );
    return { kind, id: String(rows[0].id) };
  }

  /** Reports jobs as queued: call it once the transaction that enqueued
   * them has committed. */
  queued(...jobs: Enqueued[]): void {
    for (const { kind, id } of jobs) this.#report(NAME, kind, id).queued();
  }

  /** Queues again the jobs a crash left running, and reports every queued
   * job: call it before anything else can queue or run one, since it takes
   * every job it finds for an earlier run's. */
  async recover(): Promise<void> {
    await this.#pool.query("UPDATE jobs SET status = 'queued', updated_at = $1 WHERE status = 'running'", [this.#now()]);
    const { rows } = await this.#pool.query("SELECT id, kind FROM jobs WHERE status = 'queued' ORDER BY id");
    this.queued(...rows.map(enqueued));
  }

  /** Runs every due job. A kick while a drain runs makes it look again
   * before it finishes, and both resolve together. */
  kick(): Promise<void> {
    if (this.#draining) {
      this.#again = true;
      return this.#draining;
    }
    this.#draining = (async () => {
      try {
        do {
          this.#again = false;
          await this.drain();
        } while (this.#again);
      } finally {
        this.#draining = undefined;
      }
    })();
    return this.#draining;
  }

  /** Runs due jobs one at a time until none is left. */
  async drain(): Promise<void> {
    for (let job = await this.#claim(); job; job = await this.#claim()) await this.#run(job);
  }

  /** Queues again each failed job with attempts left, runs them, and says
   * how many it queued. */
  async retryFailed(): Promise<number> {
    const { rows } = await this.#pool.query(
      "UPDATE jobs SET status = 'queued', updated_at = $2 WHERE status = 'failed' AND attempts < $1 RETURNING id, kind",
      [Queue.MAX_ATTEMPTS, this.#now()],
    );
    this.queued(...rows.map(enqueued));
    await this.kick();
    return rows.length;
  }

  async #claim(): Promise<{ id: string; kind: string; payload: unknown } | undefined> {
    const { rows } = await this.#pool.query(
      `UPDATE jobs SET status = 'running', attempts = attempts + 1, updated_at = $1
       WHERE id = (SELECT id FROM jobs WHERE status = 'queued' ORDER BY id FOR UPDATE SKIP LOCKED LIMIT 1)
       RETURNING id, kind, payload`,
      [this.#now()],
    );
    return rows[0];
  }

  async #run(job: { id: string; kind: string; payload: unknown }): Promise<void> {
    const handler = this.#handlers[job.kind];
    // The row is marked inside the run, so the job is work until it says
    // done or failed, and a service that looks idle has no job half-way.
    let marked = false;
    try {
      await this.#report(NAME, job.kind, String(job.id)).run(async () => {
        try {
          if (!handler) throw new Error(`no handler for ${job.kind} jobs`);
          await handler(job.payload);
          await this.#pool.query("UPDATE jobs SET status = 'done', last_error = NULL, updated_at = $2 WHERE id = $1", [job.id, this.#now()]);
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          await this.#pool.query("UPDATE jobs SET status = 'failed', last_error = $2, updated_at = $3 WHERE id = $1", [job.id, message, this.#now()]);
          marked = true;
          throw error;
        }
      });
    } catch (error) {
      // A failure the row records is the job's; one marking it failed is
      // the queue's, and stops the drain.
      if (!marked) {
        console.error(`job ${job.id} (${job.kind}) could not be marked:`, error);
        throw error;
      }
    }
  }
}

function enqueued(row: { id: unknown; kind: string }): Enqueued {
  return { kind: row.kind, id: String(row.id) };
}
