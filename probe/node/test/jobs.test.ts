// Jobs the application reports: work while queued and running, recorded at
// each step in the trace they were queued in.

import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { parseTraceparent, type Trace } from "../src/http.ts";
import { jobs, jobSteps, type JobBody } from "../src/jobs.ts";
import { Work } from "../src/work.ts";

const TRACE = parseTraceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01")!;

function setup() {
  const records: Array<{ body: JobBody; trace: string | undefined }> = [];
  let changed = 0;
  // The ids of the work, each time that is sent before the turn is over.
  const sent: string[][] = [];
  const work: Work = new Work(new Set(), () => void changed++, () => void sent.push(work.items().map((it) => it.id)));
  const trace = new AsyncLocalStorage<Trace | undefined>();
  // A clock the test moves by hand, from 1000.
  const clock = { now: 1000, waiting: new Set<{ due: number; callback: () => void }>() };
  const at = (due: number, callback: () => void) => {
    const timer = { due, callback };
    clock.waiting.add(timer);
    return () => void clock.waiting.delete(timer);
  };
  const moveTo = (now: number) => {
    clock.now = now;
    for (const timer of clock.waiting) {
      if (timer.due > now) continue;
      clock.waiting.delete(timer);
      timer.callback();
    }
  };
  const record = (body: JobBody, t: Trace | undefined) => void records.push({ body, trace: t?.trace_id });
  const probe = { work, trace, record, date: () => clock.now, at };
  const steps = jobSteps(probe);
  const job = jobs(probe, steps);
  return { records, work, trace, job, steps, moveTo, sent, changes: () => changed };
}

const JOB = { kind: "job", queue: "jobs", job: "send-receipt", id: "7" } as const;

test("a queued job is work in its trace until it starts, then until it finishes", async () => {
  const { records, work, trace, job } = setup();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  const item = { kind: "job", id: "jobs 7", detail: "send-receipt", trace_id: TRACE.trace_id };
  assert.deepEqual(work.items(), [{ ...item, queued: true }]);
  let seen: unknown;
  const result = await job("jobs", "send-receipt", "7").run(async () => {
    seen = [work.items(), trace.getStore()?.trace_id];
    return 42;
  });
  assert.equal(result, 42);
  assert.deepEqual(seen, [[item], TRACE.trace_id], "running is work, in the trace it was queued in");
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records, [
    { body: { ...JOB, phase: "queued" }, trace: TRACE.trace_id },
    { body: { ...JOB, phase: "started" }, trace: TRACE.trace_id },
    { body: { ...JOB, phase: "finished" }, trace: TRACE.trace_id },
  ]);
});

test("a job that throws is recorded failed with its message, and the error reaches the caller", async () => {
  const { records, work, job } = setup();
  await assert.rejects(
    job("jobs", "send-receipt", "7").run(() => {
      throw new Error("boom");
    }),
    /boom/,
  );
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records.map((r) => r.body), [
    { ...JOB, phase: "started" },
    { ...JOB, phase: "failed", error: "boom" },
  ]);
});

test("a job queued elsewhere runs in the trace it runs in, or none", async () => {
  const { records, trace, job } = setup();
  await trace.run(TRACE, () => job("jobs", "send-receipt", "8").run(() => undefined));
  await job("jobs", "send-receipt", "9").run(() => undefined);
  assert.deepEqual(records.map((r) => r.trace), [TRACE.trace_id, TRACE.trace_id, undefined, undefined]);
});

test("a job queued again is listed twice for once, as it may have run elsewhere", () => {
  const { work, job, steps, sent } = setup();
  job("jobs", "send-receipt", "7").queued();
  assert.deepEqual(sent, [], "the first time says nothing by itself");
  const undo = steps("jobs", "send-receipt", "7").queuing();
  assert.deepEqual(sent, [["jobs 7", "jobs 7"]]);
  assert.deepEqual(work.items().map((it) => it.id), ["jobs 7"]);
  job("jobs", "send-receipt", "7").queued();
  undo();
  assert.equal(sent.length, 1, "it was being queued already");
  assert.deepEqual(work.items().map((it) => it.id), ["jobs 7"]);
});

test("a job that is not queued again waits as it did, if it still does", () => {
  const { work, trace, job, steps, moveTo } = setup();
  const waiting = [{ kind: "job", id: "jobs 7", detail: "send-receipt", queued: true, trace_id: TRACE.trace_id }];
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  const [first, second] = [0, 1].map(() => steps("jobs", "send-receipt", "7").queuing());
  first!(true);
  second!(true);
  assert.deepEqual(work.items(), waiting);
  assert.ok(steps("jobs", "send-receipt", "7").waits());

  job("jobs", "send-receipt", "7").cancelled();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued({ due: 2000 }));
  steps("jobs", "send-receipt", "7").queuing()(true);
  assert.deepEqual(work.items(), [], "not before it is due");
  moveTo(2000);
  assert.deepEqual(work.items(), waiting);
  steps("jobs", "send-receipt", "7").queuing()(true);
  assert.deepEqual(work.items(), waiting, "due by now");
  steps("jobs", "send-receipt", "7").queuing()();
  assert.deepEqual(work.items(), [], "it has run elsewhere");
});

test("a job queued twice is one piece of work", () => {
  const { records, work, job } = setup();
  job("jobs", "send-receipt", "7").queued();
  job("jobs", "send-receipt", "7").queued();
  assert.equal(work.items().length, 1);
  assert.equal(records.length, 2);
});

test("a job queued again while it runs here is recorded but is not work", async () => {
  const { records, work, job } = setup();
  let during: unknown;
  await job("jobs", "send-receipt", "7").run(() => {
    job("jobs", "send-receipt", "7").queued();
    during = work.items().length;
  });
  assert.equal(during, 1);
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records.map((r) => r.body.phase), ["started", "queued", "finished"]);
});

test("a job queued again after it failed, to be retried, is work again", async () => {
  const { work, job } = setup();
  await assert.rejects(
    job("jobs", "send-receipt", "7").run(() => {
      throw new Error("boom");
    }),
  );
  job("jobs", "send-receipt", "7").queued();
  assert.deepEqual(work.items(), [{ kind: "job", id: "jobs 7", detail: "send-receipt", queued: true }]);
  await job("jobs", "send-receipt", "7").run(() => undefined);
  assert.deepEqual(work.items(), []);
});

test("a job queued twice keeps the latest trace for its work, records and run", async () => {
  const { records, work, trace, job } = setup();
  job("jobs", "send-receipt", "7").queued();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  assert.deepEqual(work.items().map((i) => i.trace_id), [TRACE.trace_id]);
  await job("jobs", "send-receipt", "7").run(() => undefined);
  assert.deepEqual(records.map((r) => r.trace), [undefined, TRACE.trace_id, TRACE.trace_id, TRACE.trace_id]);
});

test("a job's queue, kind and id are checked with or without Spul", async () => {
  const { idleJob, checkJob } = await import("../src/jobs.ts");
  assert.equal(typeof checkJob, "function");
  assert.throws(() => checkJob("jobs", "", "7"), TypeError);
  assert.throws(() => checkJob("jobs", "x", Number.NaN as never), TypeError);
  assert.equal(typeof idleJob, "function");
});

test("a job queued for later is work only once it is due", async () => {
  const { records, work, trace, job, moveTo } = setup();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued({ due: new Date(5000) }));
  assert.deepEqual(records, [{ body: { ...JOB, phase: "queued", due_ms: 5000 }, trace: TRACE.trace_id }]);
  assert.deepEqual(work.items(), []);
  moveTo(4999);
  assert.deepEqual(work.items(), []);
  moveTo(5000);
  assert.deepEqual(work.items(), [{ kind: "job", id: "jobs 7", detail: "send-receipt", queued: true, trace_id: TRACE.trace_id }]);
  await job("jobs", "send-receipt", "7").run(() => assert.equal(trace.getStore()?.trace_id, TRACE.trace_id));
  assert.deepEqual(work.items(), []);
  // One whose time has passed is queued like any other.
  job("jobs", "send-receipt", "7").queued({ due: 4000 });
  assert.deepEqual(records.at(-1)!.body, { ...JOB, phase: "queued" });
  assert.equal(work.items().length, 1);
  assert.throws(() => job("jobs", "send-receipt", "7").queued({ due: new Date("never") }), TypeError);
});

test("a cancelled job is no longer work, whether or not it was due", () => {
  const { records, work, trace, job, moveTo } = setup();
  trace.run(TRACE, () => {
    job("jobs", "send-receipt", "7").queued();
    job("jobs", "send-receipt", "8").queued({ due: 5000 });
  });
  job("jobs", "send-receipt", "7").cancelled();
  job("jobs", "send-receipt", "8").cancelled();
  assert.deepEqual(work.items(), []);
  moveTo(6000);
  assert.deepEqual(work.items(), []);
  assert.deepEqual(records.slice(2), [
    { body: { ...JOB, phase: "cancelled" }, trace: TRACE.trace_id },
    { body: { ...JOB, id: "8", phase: "cancelled" }, trace: TRACE.trace_id },
  ]);
});

test("a job said to be queued once more is the same work", () => {
  const { trace, job, changes } = setup();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  const before = changes();
  trace.run(TRACE, () => job("jobs", "send-receipt", "7").queued());
  assert.equal(changes(), before);
});

test("a job that may be queued is work, until that is taken back or it is recorded", () => {
  const { work, records, steps } = setup();
  const maybe = steps("jobs", "send-receipt", "7").queuing();
  assert.equal(work.items().length, 1);
  assert.deepEqual(records, []);
  maybe();
  assert.equal(work.items().length, 0);
  const surely = steps("jobs", "send-receipt", "7").queuing();
  steps("jobs", "send-receipt", "7").queued();
  surely();
  assert.equal(work.items().length, 1);
});
