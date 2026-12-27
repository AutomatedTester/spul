// The Node.js service probe's virtual clock, without installing it: timers
// due later wait for advance, which runs them in due order; timers due now
// run as ordinary tasks and are work until they have.

import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import { inBackground, natives, seededFloat, VirtualClock, virtualDate, type VirtualTimer } from "../src/clock.ts";

const START = 946684800000;
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function clock(seed = 0) {
  const work: string[] = [];
  const errors: unknown[] = [];
  const alive: boolean[] = [];
  const c = new VirtualClock(START, seed, natives(), {
    due(id) {
      work.push(id);
      return () => {
        const at = work.indexOf(id);
        if (at >= 0) work.splice(at, 1);
      };
    },
    changed() {},
    keepAlive: (on) => alive.push(on),
    error: (e) => errors.push(e),
  });
  return { c, work, errors, alive };
}

test("a timer due later waits for advance, which runs timers in due order, ties in the order set", async () => {
  const { c } = clock();
  const ran: string[] = [];
  c.setTimeout(() => ran.push(`b@${c.now}`), 200);
  c.setTimeout(() => ran.push(`a@${c.now}`), 100);
  c.setTimeout(() => ran.push(`c@${c.now}`), 200);
  await tick();
  assert.deepEqual(ran, []);
  assert.equal(c.nextDue(), START + 100);
  const state = await c.advance(START + 250);
  assert.deepEqual(ran, [`a@${START + 100}`, `b@${START + 200}`, `c@${START + 200}`]);
  assert.deepEqual(state, { now_ms: START + 250, fired: 3, pending: 0, next_due_ms: null });
});

test("an interval runs at each period it passes, until it is cleared", async () => {
  const { c } = clock();
  const ran: number[] = [];
  const handle = c.setInterval(() => ran.push(c.now - START), 100);
  await c.advance(START + 350);
  assert.deepEqual(ran, [100, 200, 300]);
  assert.equal(c.nextDue(), START + 400);
  c.clear(handle);
  assert.equal(c.nextDue(), null);
});

test("a timer due now runs as a task, and is work until it has run", async () => {
  const { c, work } = clock();
  let ran = false;
  const timeout = c.setTimeout(() => (ran = true), 0) as VirtualTimer;
  const immediate = c.setImmediate(() => {});
  assert.deepEqual(work, [`setTimeout#${timeout.id}`, `setImmediate#${immediate.id}`]);
  assert.equal(c.state().pending, 2);
  await tick();
  assert.equal(ran, true);
  assert.deepEqual(work, []);
  assert.equal(c.state().pending, 0);
});

test("clearing a timer due now ends its work without running it", async () => {
  const { c, work } = clock();
  let ran = false;
  const t = c.setTimeout(() => (ran = true));
  c.clear(Number(t));
  assert.deepEqual(work, []);
  await tick();
  assert.equal(ran, false);
});

test("advance to before the clock's position throws", async () => {
  const { c } = clock();
  await assert.rejects(c.advance(START - 1), /before the clock's position/);
});

test("refresh starts the delay again, even after the timer ran", async () => {
  const { c } = clock();
  const ran: number[] = [];
  const t = c.setTimeout(() => ran.push(c.now - START), 100);
  await c.advance(START + 50);
  t.refresh();
  await c.advance(START + 120);
  assert.deepEqual(ran, []);
  await c.advance(START + 150);
  assert.deepEqual(ran, [150]);
  t.refresh();
  await c.advance(START + 250);
  assert.deepEqual(ran, [150, 250]);
});

test("a waiting timer keeps the process alive unless it is unref'd", () => {
  const { c, alive } = clock();
  const t = c.setTimeout(() => {}, 100);
  assert.deepEqual(alive, [true]);
  t.unref();
  assert.deepEqual(alive, [true, false]);
  assert.equal(t.hasRef(), false);
  t.ref();
  c.clear(t);
  assert.deepEqual(alive, [true, false, true, false]);
});

test("a timer that has run, or an interval cleared after running, no longer keeps the process alive", async () => {
  const { c, alive } = clock();
  c.setTimeout(() => {}, 10);
  await c.advance(START + 10);
  assert.deepEqual(alive, [true, false]);
  const i = c.setInterval(() => {}, 10);
  await c.advance(START + 35);
  c.clear(i);
  assert.deepEqual(alive, [true, false, true, false]);
});

test("clearing the runtime's own timers still works, by handle or by number", async () => {
  const { c } = clock();
  const ran: string[] = [];
  const own = natives();
  const immediate = own.setImmediate(() => ran.push("immediate"));
  const timeout = own.setTimeout(() => ran.push("timeout"), 0);
  const byNumber = own.setTimeout(() => ran.push("by number"), 0);
  c.setTimeout(() => ran.push("virtual"), 0);
  c.clearImmediate(immediate);
  c.clear(timeout);
  c.clear(Number(byNumber));
  // Waits past the cleared timers' turn, then for an immediate queued after
  // the virtual timer's: on a loaded machine the 5 ms timer can fire in the
  // same loop turn, before the check phase that runs the virtual timer.
  await new Promise<void>((resolve) => own.setTimeout(() => own.setImmediate(resolve), 5));
  assert.deepEqual(ran, ["virtual"]);
});

test("released, the clock hands its waiting timers to real time and runs new ones there", async () => {
  const { c, alive } = clock();
  const ran: string[] = [];
  c.setTimeout(() => ran.push("waiting"), 5);
  await c.advance(START + 1);
  c.release();
  assert.deepEqual(alive, [true, false], "real timers keep the process alive themselves");
  assert.ok(c.now >= START + 1);
  c.setTimeout(() => ran.push("new"), 1);
  await new Promise<void>((resolve) => natives().setTimeout(resolve, 30));
  assert.deepEqual(ran.sort(), ["new", "waiting"]);
});

test("released as it moves, the clock leaves a library's polling no further off than its delay", async () => {
  const { c } = clock();
  const own = natives();
  let ran = 0;
  const twice = new Promise<string>((resolve) => {
    const poll = () => {
      if (++ran === 2) resolve("polled again");
      else inBackground(() => c.setTimeout(poll, 10));
    };
    inBackground(() => c.setTimeout(poll, 10));
  });
  c.setTimeout(() => c.release(), 15);
  await c.advance(START + 3_600_000);
  const late = new Promise<string>((resolve) => own.setTimeout(() => resolve("an hour off"), 2000).unref());
  assert.equal(await Promise.race([twice, late]), "polled again");
});

test("a callback that throws is reported, and later timers still run", async () => {
  const { c, errors } = clock();
  let ran = false;
  c.setTimeout(() => {
    throw new Error("boom");
  }, 10);
  c.setTimeout(() => (ran = true), 20);
  await c.advance(START + 20);
  assert.equal((errors[0] as Error).message, "boom");
  assert.equal(ran, true);
});

test("timers pass their arguments, and a non-function callback throws", () => {
  const { c } = clock();
  let got: unknown[] = [];
  c.setTimeout((...args: unknown[]) => (got = args), 0, 1, "two");
  assert.throws(() => c.setTimeout("code" as unknown as () => void, 0), TypeError);
  return tick().then(() => assert.deepEqual(got, [1, "two"]));
});

test("the virtual Date reads the clock, and keeps Date's behaviour otherwise", () => {
  let now = START;
  const D = virtualDate(Date, () => now);
  assert.equal(D.now(), START);
  assert.equal(new D().getTime(), START);
  assert.equal(new D(0).getTime(), 0);
  assert.equal(new D(2001, 0, 1).getFullYear(), 2001);
  assert.ok(new D() instanceof Date);
  assert.equal(D.UTC(2000, 0, 1), START);
  assert.equal(typeof (D as unknown as () => string)(), "string");
  now += 5;
  assert.equal(new D().getTime(), START + 5);
});

test("a copy of the virtual Date, as Next.js makes one, has all that Date has", () => {
  const D = virtualDate(Date, () => START);
  // Next.js puts a function in Date's place, with the properties Date itself has.
  const copy = Object.defineProperties(function () {}, Object.getOwnPropertyDescriptors(D)) as unknown as DateConstructor;
  assert.equal(copy.UTC(2000, 0, 1), START);
  assert.equal(copy.parse("2000-01-01T00:00:00Z"), START);
  assert.equal(copy.now(), START);
  assert.equal(copy.now.name, "now");
  assert.equal(copy.name, "Date");
  assert.equal(copy.length, 7);
});

test("a timer says when it was started, as Node.js's own do", async () => {
  const { c } = clock();
  const first = c.setTimeout(() => {}, 0) as VirtualTimer;
  assert.equal(typeof first._idleStart, "number");
  // Next.js gives timers that have to run together the same start.
  const second = c.setTimeout(() => {}, 0) as VirtualTimer;
  second._idleStart = first._idleStart!;
  assert.equal(second._idleStart, first._idleStart);
  c.clear(first);
  c.clear(second);
  const later = c.setTimeout(() => {}, 1000) as VirtualTimer;
  await c.advance(START + 500);
  assert.equal(later.refresh()._idleStart, 500);
  assert.ok(!("_idleStart" in c.setImmediate(() => {})));
});

test("random numbers are the page's for the same seed", () => {
  // probe/web's seededRandom(1234), drawn as its Math.random draws.
  assert.equal(seededFloat(1234)(), 0.44881061946429535);
  const a = seededFloat(1234);
  const b = seededFloat(1234);
  const xs = [a(), a(), a()];
  assert.deepEqual([b(), b(), b()], xs);
  for (const x of xs) assert.ok(x >= 0 && x < 1);
  assert.notEqual(seededFloat(1235)(), xs[0]);
});

test("a quiet timer runs as the clock passes it, and nothing else tells of it", async () => {
  const { c, work } = clock();
  const ran: string[] = [];
  c.quiet("setInterval", () => ran.push(`quiet@${c.now - START}`), 100);
  c.quiet("setTimeout", () => ran.push("now"), 0);
  assert.deepEqual(work, []);
  await tick();
  c.setTimeout(() => ran.push(`timer@${c.now - START}`), 150);
  assert.deepEqual(c.state(), { now_ms: START, fired: 0, pending: 1, next_due_ms: START + 150 });
  const state = await c.advance(START + 200);
  assert.deepEqual(ran, ["now", "quiet@100", "timer@150", "quiet@200"]);
  assert.deepEqual(state, { now_ms: START + 200, fired: 1, pending: 0, next_due_ms: null });
});

test("a timeout that a library sets again each time runs at the first and the last of its times, as an interval does", async () => {
  const { c } = clock();
  const ran: number[] = [];
  const again = () => inBackground(() => c.setTimeout(poll, 100));
  // It asks its database something before it sets the next one.
  const poll = async () => {
    ran.push(c.now - START);
    await null;
    again();
  };
  again();
  const intervals: number[] = [];
  inBackground(() => c.setInterval(() => intervals.push(c.now - START), 100));
  await c.advance(START + 1000);
  assert.deepEqual(ran, [100, 1000]);
  assert.deepEqual(intervals, [100, 1000]);
  await c.advance(START + 1250);
  assert.deepEqual(ran, [100, 1000, 1100, 1200]);
});

test("a timeout set by none of a library's own, and one of the service's, is on time however far the clock moves", async () => {
  const { c } = clock();
  const ran: string[] = [];
  const at = (what: string) => () => ran.push(`${what}@${c.now - START}`);
  c.setTimeout(() => {
    inBackground(() => c.setTimeout(at("a handler's limit"), 100));
    c.setTimeout(at("the handler"), 300);
  }, 100);
  const poll = () => {
    ran.push(`poll@${c.now - START}`);
    c.setTimeout(at("the service"), 50);
    c.quiet("setTimeout", at("a job"), 60);
  };
  inBackground(() => c.setTimeout(poll, 10));
  await c.advance(START + 1000);
  assert.deepEqual(ran, ["poll@10", "the service@60", "a job@70", "a handler's limit@200", "the handler@400"]);
});

test("a timer runs in the async context it was set in", async () => {
  const { c } = clock();
  const context = new AsyncLocalStorage<string>();
  const ran: Array<string | undefined> = [];
  context.run("a request", () => {
    c.setTimeout(() => ran.push(context.getStore()), 100);
    c.setInterval(() => ran.push(context.getStore()), 150);
    c.setTimeout(() => ran.push(context.getStore()), 0);
  });
  await context.run("the daemon", () => c.advance(START + 300));
  assert.deepEqual(ran, ["a request", "a request", "a request", "a request"]);
});
