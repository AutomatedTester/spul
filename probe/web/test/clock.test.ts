// The virtual clock: under `clock.mode = "virtual"` the
// clock probe takes over Date, performance.now, timers, animation frames
// and random numbers, so time moves only when the daemon moves it. See
// spec/probe.md, "The clock probe".

import { test } from "node:test";
import assert from "node:assert/strict";
import {
  FRAME_MS,
  installClockOn,
  seededRandom,
  type ClockConfig,
  type ClockMessage,
  type ClockWindow,
} from "../src/clock.ts";
import { taskQueue } from "../src/probe.ts";
import { IdleTracker, installIdle, startIdle, type IdleMessage } from "../src/idle.ts";
import { clockLink, probeGlobal } from "../src/probe.ts";

/** Lets queued tasks and microtasks run. */
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
const ticks = async (n = 20) => {
  for (let i = 0; i < n; i++) await tick();
};

const START = Date.UTC(2000, 0, 1);

/** Just enough of a window for the clock and the idle probe. */
function fakeWindow() {
  const errors: unknown[] = [];
  const escaped: string[] = [];
  const realFrames: Array<() => void> = [];
  const win = {
    Date: class extends Date {} as DateConstructor,
    performance: { now: () => performance.now() } as { now(): number },
    Math: Object.create(Math) as Math,
    crypto: {
      getRandomValues<T extends ArrayBufferView | null>(array: T): T {
        if (array && array.byteLength > 65536) throw new Error("QuotaExceededError");
        return array;
      },
      randomUUID: () => "real-uuid",
    } as { getRandomValues<T extends ArrayBufferView | null>(a: T): T; randomUUID(): string },
    setTimeout: ((cb: () => void) => {
      realFrames.push(cb);
      return 0;
    }) as unknown as ClockWindow["setTimeout"],
    clearTimeout: (() => {}) as ClockWindow["clearTimeout"],
    setInterval: (() => 0) as unknown as ClockWindow["setInterval"],
    clearInterval: (() => {}) as ClockWindow["clearInterval"],
    requestAnimationFrame: ((cb: () => void) => {
      realFrames.push(cb);
      return 0;
    }) as ClockWindow["requestAnimationFrame"],
    cancelAnimationFrame: (() => {}) as ClockWindow["cancelAnimationFrame"],
    reportError: (e: unknown) => errors.push(e),
    addEventListener: () => {},
    Worker: class {
      constructor(url: string) {
        escaped.push(url);
      }
    },
  } as unknown as ClockWindow & Record<string, unknown>;
  return { win, errors, escaped, realFrames };
}

function installed(config: ClockConfig = { now_ms: START, seed: 0 }) {
  const w = fakeWindow();
  const sent: ClockMessage[] = [];
  const clock = installClockOn(w.win, (m) => sent.push(m), config, (cb) => void setImmediate(cb));
  return { ...w, sent, clock };
}

test("Date reads the virtual clock and still builds the dates it is given", async () => {
  const p = installed();
  const D = p.win.Date;
  assert.equal(D.now(), START);
  assert.equal(new D().getTime(), START);
  assert.equal(new D(5).getTime(), 5);
  assert.equal(new D(2026, 0, 2).getFullYear(), 2026);
  assert.equal(D.UTC(2000, 0, 1), START);
  assert.equal(D.parse("2000-01-01T00:00:00Z"), START);
  assert.ok(new D() instanceof Date);
  assert.equal(typeof D(), "string");
  assert.equal(D(), new Date(START).toString());
  await p.clock.advance(START + 1500);
  assert.equal(D.now(), START + 1500);
  assert.equal(new D().getTime(), START + 1500);
});

test("performance.now is 0 at the document's start and moves with the clock", async () => {
  const p = installed();
  assert.equal(p.win.performance!.now(), 0);
  await p.clock.advance(START + 250);
  assert.equal(p.win.performance!.now(), 250);
});

test("a timer due later waits for clock.advance, which runs timers in due order", async () => {
  const p = installed();
  const seen: Array<[string, number]> = [];
  p.win.setTimeout(() => seen.push(["b", p.win.Date.now()]), 200);
  p.win.setTimeout(() => seen.push(["a", p.win.Date.now()]), 100);
  p.win.setTimeout(() => seen.push(["c", p.win.Date.now()]), 200);
  p.win.setTimeout(() => seen.push(["late", p.win.Date.now()]), 5000);
  await ticks();
  assert.deepEqual(seen, []);
  assert.deepEqual(p.clock.state(), { now_ms: START, fired: 0, pending: 4, next_due_ms: START + 100 });

  const state = await p.clock.advance(START + 1000);
  assert.deepEqual(seen, [
    ["a", START + 100],
    ["b", START + 200],
    ["c", START + 200],
  ]);
  assert.deepEqual(state, { now_ms: START + 1000, fired: 3, pending: 1, next_due_ms: START + 5000 });
});

test("a timer set from a timer during an advance runs in the same advance when it falls due", async () => {
  const p = installed();
  const seen: number[] = [];
  p.win.setTimeout(() => {
    seen.push(p.win.Date.now());
    p.win.setTimeout(() => seen.push(p.win.Date.now()), 300);
  }, 100);
  const state = await p.clock.advance(START + 500);
  assert.deepEqual(seen, [START + 100, START + 400]);
  assert.equal(state.fired, 2);
});

test("microtasks a timer queues run before the next timer", async () => {
  const p = installed();
  const seen: string[] = [];
  p.win.setTimeout(() => {
    seen.push("a");
    void Promise.resolve().then(() => seen.push("a then"));
  }, 10);
  p.win.setTimeout(() => seen.push("b"), 10);
  await p.clock.advance(START + 10);
  assert.deepEqual(seen, ["a", "a then", "b"]);
});

test("a timer due now runs as a task without the clock moving, busy with timer until it has run", async () => {
  const p = installed();
  const link = clockLink(p.win);
  let changed = 0;
  link.changed = () => changed++;
  let ran = false;
  p.win.setTimeout(() => (ran = true), 0);
  assert.deepEqual(link.reasons(), ["timer"]);
  await ticks();
  assert.equal(ran, true);
  assert.equal(p.win.Date.now(), START);
  assert.deepEqual(link.reasons(), []);
  assert.ok(changed > 0, "the idle probe hears that the timer ended");
});

test("a zero-delay timer loop is clamped to 4ms after five levels, as in a browser", async () => {
  const p = installed();
  let runs = 0;
  const again = () => {
    runs++;
    p.win.setTimeout(again, 0);
  };
  p.win.setTimeout(again, 0);
  await ticks(50);
  assert.equal(runs, 5);
  assert.deepEqual(p.clock.state(), { now_ms: START, fired: 0, pending: 1, next_due_ms: START + 4 });
  assert.deepEqual(clockLink(p.win).reasons(), []);
});

test("an interval repeats on each advance until it is cleared", async () => {
  const p = installed();
  const seen: number[] = [];
  const id = p.win.setInterval(() => seen.push(p.win.Date.now() - START), 1000);
  await p.clock.advance(START + 3500);
  assert.deepEqual(seen, [1000, 2000, 3000]);
  p.win.clearInterval(id);
  const state = await p.clock.advance(START + 10_000);
  assert.deepEqual(seen, [1000, 2000, 3000]);
  assert.deepEqual(state, { now_ms: START + 10_000, fired: 0, pending: 0, next_due_ms: null });
});

test("a cleared timer never runs, and arguments reach the callback", async () => {
  const p = installed();
  const seen: unknown[] = [];
  const id = p.win.setTimeout(() => seen.push("cleared"), 10);
  p.win.clearTimeout(id);
  p.win.setTimeout((a: unknown, b: unknown) => seen.push([a, b]), 20, 1, "two");
  await p.clock.advance(START + 100);
  assert.deepEqual(seen, [[1, "two"]]);
});

test("animation frames fall due every 1000/60 ms and only on clock.advance", async () => {
  const p = installed();
  const seen: number[] = [];
  p.win.requestAnimationFrame((t) => seen.push(t));
  p.win.requestAnimationFrame((t) => seen.push(t));
  const cancelled = p.win.requestAnimationFrame(() => seen.push(-1));
  p.win.cancelAnimationFrame(cancelled);
  await ticks();
  assert.deepEqual(seen, []);
  assert.deepEqual(p.clock.state(), { now_ms: START, fired: 0, pending: 1, next_due_ms: START + FRAME_MS });

  // A loop: each frame asks for the next.
  let frames = 0;
  const loop = () => {
    if (++frames < 3) p.win.requestAnimationFrame(loop);
  };
  p.win.requestAnimationFrame(loop);
  const state = await p.clock.advance(START + 100);
  assert.deepEqual(seen, [FRAME_MS, FRAME_MS]);
  assert.equal(frames, 3);
  assert.equal(state.fired, 3, "each frame counts once");
  assert.equal(state.pending, 0);
});

test("requestIdleCallback runs now, with a deadline", async () => {
  const p = installed();
  let deadline: { didTimeout: boolean; timeRemaining(): number } | undefined;
  p.win.requestIdleCallback!((d) => (deadline = d));
  const cancelled = p.win.requestIdleCallback!(() => assert.fail("cancelled"));
  p.win.cancelIdleCallback!(cancelled);
  await ticks();
  assert.equal(deadline?.didTimeout, false);
  assert.ok((deadline?.timeRemaining() ?? 0) > 0);
});

const SOON = { now_ms: START, seed: 0, soon_ms: 50 };

test("a timer due at most soon_ms after it was set is soon, until it runs or is cleared", async () => {
  const { win, clock } = installed(SOON);
  assert.equal(clock.soonDue(), undefined);
  const id = win.setTimeout(() => {}, 5);
  win.setTimeout(() => {}, 50);
  win.setTimeout(() => {}, 51);
  assert.equal(clock.soonDue(), START + 5);
  win.clearTimeout(id);
  assert.equal(clock.soonDue(), START + 50);
  await clock.advance(START + 50);
  // The one due at 51 did not become soon as the clock came near it.
  assert.equal(clock.soonDue(), undefined);
  assert.equal(clock.state().next_due_ms, START + 51);
});

test("a timer due now is not soon", () => {
  const { win, clock } = installed(SOON);
  win.setTimeout(() => {}, 0);
  assert.equal(clock.soonDue(), undefined);
});

test("an interval is soon until it has run once, unless it is long", async () => {
  const { win, clock } = installed(SOON);
  win.setInterval(() => {}, 51);
  assert.equal(clock.soonDue(), undefined);
  // RxJS waits once in this way.
  let waited = 0;
  const id = win.setInterval(() => {
    waited++;
    win.clearInterval(id);
  }, 30);
  win.setInterval(() => {}, 20);
  assert.equal(clock.soonDue(), START + 20);
  await clock.advance(START + 20);
  assert.equal(clock.soonDue(), START + 30);
  await clock.advance(START + 30);
  assert.equal(waited, 1);
  assert.equal(clock.soonDue(), undefined);
});

test("an interval that a page sets again for each run is soon only the first time", async () => {
  const { win, clock } = installed(SOON);
  // React does this for an effect whose value the interval changes. It runs
  // the effect in a task after the interval's, which ends the chain.
  let id = win.setInterval(() => {}, 30);
  await clock.advance(clock.soonDue()!);
  for (let runs = 0; runs < 3; runs++) {
    await ticks();
    win.clearInterval(id);
    id = win.setInterval(() => {}, 30);
    assert.equal(clock.soonDue(), undefined);
    await clock.advance(START + 30 * (runs + 2));
  }
  // One that is set some time after that is new, and so is one that never ran.
  win.clearInterval(id);
  await ticks();
  id = win.setInterval(() => {}, 30);
  assert.equal(clock.soonDue(), START + 150);
  win.clearInterval(id);
  win.setInterval(() => {}, 30);
  assert.equal(clock.soonDue(), START + 150);
});

test("without soon_ms, or with 0, no timer is soon", () => {
  for (const soon_ms of [undefined, 0]) {
    const { win, clock } = installed(soon_ms === undefined ? undefined : { ...SOON, soon_ms });
    win.setTimeout(() => {}, 1);
    win.requestAnimationFrame(() => {});
    assert.equal(clock.soonDue(), undefined);
  }
});

test("a chain of timers ends a second after its first was set, also through promises", async () => {
  const { win, clock } = installed(SOON);
  const ran: number[] = [];
  const step = async () => {
    await new Promise<void>((resolve) => void win.setTimeout(resolve, 20));
    ran.push(clock.now - START);
    void step();
  };
  void step();
  for (let due; (due = clock.soonDue()) !== undefined; ) await clock.advance(due);
  assert.deepEqual([ran.length, ran[0], ran.at(-1)], [50, 20, 1000]);
  // It goes on when the clock moves, and is still the same chain.
  await clock.advance(START + 1020);
  assert.equal(clock.soonDue(), undefined);
  // One set outside any timer begins a chain of its own.
  win.setTimeout(() => {}, 50);
  assert.equal(clock.soonDue(), START + 1070);
});

test("each timer in a chain must itself fall due soon after it was set", async () => {
  const { win, clock } = installed(SOON);
  win.setTimeout(() => {
    win.setTimeout(() => {}, 51);
    win.setTimeout(() => {}, 50);
  }, 40);
  await clock.advance(START + 40);
  assert.equal(clock.soonDue(), START + 90);
  await clock.advance(START + 90);
  assert.equal(clock.soonDue(), undefined);
});

test("what a timer that was not soon sets begins a chain of its own", async () => {
  const { win, clock } = installed(SOON);
  win.setTimeout(() => void win.setTimeout(() => {}, 5), 2000);
  await clock.advance(START + 2000);
  assert.equal(clock.soonDue(), START + 2005);
});

test("what an answer sets joins the chain its request was sent in, or none", async () => {
  const { win, clock } = installed(SOON);
  const answers: Array<() => void> = [clock.carry()];
  win.setTimeout(() => answers.push(clock.carry()), 40);
  await clock.advance(START + 40);
  await clock.advance(START + 1030);
  const [asked, chained] = answers;
  // Two answers come one after the other, before the clock's own task.
  chained!();
  win.setTimeout(() => {}, 20);
  assert.equal(clock.soonDue(), undefined);
  asked!();
  win.setTimeout(() => {}, 30);
  assert.equal(clock.soonDue(), START + 1060);
});

test("frames that a timer's callback asks for end soon_ms after the first of them", async () => {
  const { win, clock } = installed(SOON);
  let frames = 0;
  const loop = () => {
    frames++;
    win.requestAnimationFrame(loop);
  };
  win.setTimeout(() => void win.requestAnimationFrame(loop), 40);
  for (let due; (due = clock.soonDue()) !== undefined; ) await clock.advance(due);
  // Asked for at 40, and due from 50 to 83; the next is at 100.
  assert.equal(frames, 3);
});

test("a frame that a timer asks for is no chain with frames before the timer, but ends with the timers", async () => {
  const { win, clock } = installed(SOON);
  const drawn: number[] = [];
  const step = () => {
    drawn.push(Math.round(clock.now - START));
    win.setTimeout(() => void win.requestAnimationFrame(step), 45);
  };
  win.requestAnimationFrame(step);
  for (let due; (due = clock.soonDue()) !== undefined; ) await clock.advance(due);
  assert.deepEqual([drawn[0], drawn[1], drawn.length, drawn.at(-1)], [17, 67, 20, 967]);
});

test("an animation that never ends is soon for soon_ms, and a frame asked for later is again", async () => {
  const { win, clock } = installed(SOON);
  let frames = 0;
  const loop = () => {
    frames++;
    win.requestAnimationFrame(loop);
  };
  win.requestAnimationFrame(loop);
  for (let due; (due = clock.soonDue()) !== undefined; ) await clock.advance(due);
  assert.equal(frames, 3);
  // The loop waits on the same frame, but this one was asked for just now.
  let drawn = false;
  const id = win.requestAnimationFrame(() => (drawn = true));
  assert.equal(clock.soonDue(), START + 4 * FRAME_MS);
  win.cancelAnimationFrame(id);
  assert.equal(clock.soonDue(), undefined);
  win.requestAnimationFrame(() => (drawn = true));
  await clock.advance(clock.soonDue()!);
  assert.equal(drawn, true);
  assert.equal(clock.soonDue(), undefined);
});

test("what an interval's callbacks set is one chain with the interval", async () => {
  const { win, clock } = installed(SOON);
  // One of its timers is always waiting: without an end each wait would
  // follow them for as long as it may.
  win.setInterval(() => void win.setTimeout(() => {}, 45), 40);
  await clock.advance(START + 40);
  assert.equal(clock.soonDue(), START + 85);
  await clock.advance(START + 1000);
  assert.equal(clock.soonDue(), undefined);
});

test("moving the clock backwards is a tool error", async () => {
  const p = installed();
  await p.clock.advance(START + 100);
  await assert.rejects(p.clock.advance(START + 50), /before/);
  await assert.rejects(p.clock.advance(Number.NaN), /before/);
  assert.equal(p.win.Date.now(), START + 100);
});

test("a timer that throws is reported and the advance goes on", async () => {
  const p = installed();
  let after = false;
  p.win.setTimeout(() => {
    throw new Error("boom");
  }, 10);
  p.win.setTimeout(() => (after = true), 20);
  const state = await p.clock.advance(START + 30);
  assert.equal(after, true);
  assert.equal(state.fired, 2);
  assert.equal((p.errors[0] as Error).message, "boom");
});

test("the probe answers clock.advance and clock.now on __spulProbe", async () => {
  const p = installed();
  p.win.setTimeout(() => {}, 100);
  const probe = probeGlobal(p.win);
  assert.deepEqual(await probe.call!({ type: "clock.now" }), {
    now_ms: START,
    fired: 0,
    pending: 1,
    next_due_ms: START + 100,
  });
  assert.deepEqual(await probe.call!({ type: "clock.advance", to_ms: START + 100 } as never), {
    now_ms: START + 100,
    fired: 1,
    pending: 0,
    next_due_ms: null,
  });
});

test("every advance marks the page busy with clock first, so the daemon can settle after it", async () => {
  const p = installed();
  const marks: string[] = [];
  clockLink(p.win).mark = (r) => marks.push(r);
  await p.clock.advance(START + 10);
  p.win.setTimeout(() => {}, 10);
  await p.clock.advance(START + 100);
  assert.deepEqual(marks, ["clock", "clock"]);
});

test("an advance that fails marks nothing", async () => {
  const p = installed();
  const marks: string[] = [];
  clockLink(p.win).mark = (r) => marks.push(r);
  await assert.rejects(p.clock.advance(START - 1), /before its position/);
  p.win.setTimeout(() => {}, 10);
  const first = p.clock.advance(START + 10);
  await assert.rejects(p.clock.advance(START + 20), /already moving/);
  await first;
  assert.deepEqual(marks, ["clock"]);
});

test("a zero-delay timer awaited in a loop is clamped after five levels too", async () => {
  const p = installed();
  let runs = 0;
  void (async () => {
    for (;;) {
      await new Promise((r) => p.win.setTimeout(r, 0));
      runs++;
    }
  })();
  await ticks(50);
  assert.equal(runs, 5);
  assert.deepEqual(clockLink(p.win).reasons(), []);
  assert.equal(p.clock.state().next_due_ms, START + 4);
});

test("fractional delays are truncated, as WebIDL does", async () => {
  const p = installed();
  let ran = false;
  p.win.setTimeout(() => (ran = true), 1.9);
  await p.clock.advance(START + 1);
  assert.equal(ran, true);
});

test("a frame callback can cancel a later one in the same frame, and microtasks run between them", async () => {
  const p = installed();
  const seen: string[] = [];
  let b = 0;
  p.win.requestAnimationFrame(() => {
    seen.push("a");
    void Promise.resolve().then(() => seen.push("a micro"));
    p.win.cancelAnimationFrame(b);
  });
  b = p.win.requestAnimationFrame(() => seen.push("b"));
  p.win.requestAnimationFrame(() => seen.push("c"));
  await p.clock.advance(START + 20);
  assert.deepEqual(seen, ["a", "a micro", "c"]);
});

test("an idle callback's time runs out", async () => {
  const p = installed();
  let steps = 0;
  p.win.requestIdleCallback!((d) => {
    while (d.timeRemaining() > 0 && steps < 1e9) steps++;
  });
  await ticks();
  assert.ok(steps < 1e9, "timeRemaining never reached 0");
});

test("a cookie the page sets lasts until the virtual clock says it is over", async () => {
  const w = fakeWindow();
  const set: unknown[] = [];
  class FakeDocument {
    get cookie() {
      return "all=1";
    }
    set cookie(value: string) {
      set.push(value);
    }
  }
  class FakeStore {
    async set(...args: unknown[]) {
      set.push(args);
    }
  }
  Object.assign(w.win, { Document: FakeDocument, CookieStore: FakeStore });
  const clock = installClockOn(w.win, () => {}, { now_ms: START, seed: 0 }, (cb) => void setImmediate(cb));
  const document = new FakeDocument();
  const write = (cookie: string) => {
    document.cookie = cookie;
    return set.pop();
  };
  const hour = "expires=Sat, 01 Jan 2000 01:00:00 GMT";
  assert.equal(write(`a=1; ${hour}; path=/`), `a=1; ${hour}; path=/; max-age=3600`);
  assert.equal(write("a=; Expires=Thu, 01 Jan 1970 00:00:00 GMT"), "a=; Expires=Thu, 01 Jan 1970 00:00:00 GMT; max-age=0");
  // The browser makes what it will of the rest.
  for (const cookie of ["a=1; path=/", `a=1; Max-Age=5; ${hour}`, "a=1; expires=never", hour]) {
    assert.equal(write(cookie), cookie);
  }
  assert.equal(document.cookie, "all=1");

  await clock.advance(START + 3_600_000);
  assert.equal(write(`a=1; ${hour}`), `a=1; ${hour}; max-age=0`);

  const store = new FakeStore();
  await store.set("a", "1");
  assert.deepEqual(set.pop(), ["a", "1"]);
  const before = Date.now();
  await store.set({ name: "a", value: "1", expires: START + 2 * 3_600_000 } as unknown);
  const [[given]] = [set.pop()] as [[{ name: string; expires: number }]];
  assert.equal(given.name, "a");
  const left = given.expires - before;
  assert.ok(left >= 3_600_000 && left < 3_660_000, `${left}`);
});

test("Date's prototype points back at the virtual Date", () => {
  const p = installed();
  const d = new p.win.Date();
  assert.equal(d.constructor, p.win.Date);
});

/** A fake animation, enough for the clock to drive it. */
function animation(opts: { currentTime: number; startTime: number; end: number; scroll?: boolean }) {
  const a = {
    playState: "running",
    startTime: opts.startTime,
    playbackRate: 1,
    timeline: opts.scroll ? {} : undefined,
    effect: { getComputedTiming: () => ({ endTime: opts.end }) },
    finished: false,
    _currentTime: opts.currentTime,
    get currentTime(): number {
      return a._currentTime;
    },
    set currentTime(t: number) {
      if (opts.scroll) throw new TypeError("progress based animations");
      a._currentTime = t;
    },
    pause() {
      a.playState = "paused";
    },
    finish() {
      a.playState = "finished";
      a.finished = true;
    },
  };
  return a;
}

function withAnimations(list: Array<ReturnType<typeof animation>>, timelineNow: () => number) {
  const p = installed();
  const timeline = { get currentTime() { return timelineNow(); } };
  for (const a of list) if (a.timeline === undefined) a.timeline = timeline as never;
  (p.win as Record<string, unknown>)["document"] = { timeline, getAnimations: () => list };
  // The idle probe looks on every check; the clock adopts animations then.
  return p;
}

test("an animation that started since the last look starts from 0, however late the probe sees it", () => {
  let real = 1000;
  // The page seeked this one, so it looks older than the document.
  const old = animation({ currentTime: 400, startTime: -400, end: 10_000 });
  const p = withAnimations([old], () => real);
  clockLink(p.win).reasons(); // a seeked animation keeps its time
  assert.equal(old.currentTime, 400);
  real = 1017;
  const fresh = animation({ currentTime: 12, startTime: 1005, end: 10_000 });
  fresh.timeline = old.timeline;
  // The same page: look again with the new animation in it.
  (p.win as unknown as { document: { getAnimations: () => unknown[] } }).document.getAnimations = () => [old, fresh];
  clockLink(p.win).reasons();
  assert.equal(fresh.playState, "paused");
  assert.equal(fresh.currentTime, 0);
});

test("a scroll-driven animation is left alone and cannot break settling", async () => {
  const scroll = animation({ currentTime: 50, startTime: 0, end: 100, scroll: true });
  const p = withAnimations([scroll], () => 0);
  assert.deepEqual(clockLink(p.win).reasons(), []);
  assert.equal(scroll.playState, "running");
  p.win.setTimeout(() => {}, 10);
  const state = await p.clock.advance(START + 10);
  assert.equal(state.fired, 1);
  assert.deepEqual(clockLink(p.win).reasons(), []);
});

test("random numbers come from a generator seeded per document", () => {
  const values = (seed: number) => {
    const p = installed({ now_ms: START, seed });
    return [p.win.Math.random(), p.win.Math.random(), p.win.Math.random()];
  };
  assert.deepEqual(values(0), values(0));
  assert.notDeepEqual(values(0), values(1));
  for (const v of values(1234)) assert.ok(v >= 0 && v < 1, `${v}`);
  // The real Math is untouched.
  assert.notEqual(Math.random, installed().win.Math.random);
});

test("seededRandom is a fixed generator", () => {
  const a = seededRandom(42);
  const b = seededRandom(42);
  const xs = [a(), a(), a()];
  assert.deepEqual(xs, [b(), b(), b()]);
  for (const x of xs) assert.ok(Number.isInteger(x) && x >= 0 && x < 2 ** 32);
});

test("crypto.getRandomValues and randomUUID are seeded too", () => {
  const draw = () => {
    const p = installed({ now_ms: START, seed: 7 });
    const bytes = new Uint8Array(8);
    const same = p.win.crypto!.getRandomValues(bytes);
    assert.equal(same, bytes);
    const words = p.win.crypto!.getRandomValues(new Uint32Array(2));
    return [Array.from(bytes), Array.from(words), p.win.crypto!.randomUUID!()];
  };
  const [bytes, words, uuid] = draw();
  assert.deepEqual(draw(), [bytes, words, uuid]);
  assert.notDeepEqual(bytes, [0, 0, 0, 0, 0, 0, 0, 0]);
  assert.match(uuid as string, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  // The browser's own checks still apply.
  const p = installed();
  assert.throws(() => p.win.crypto!.getRandomValues(new Uint8Array(65537)), /Quota/);
});

test("a worker's timers escape the clock and are reported once", () => {
  const p = installed();
  const W = p.win.Worker as unknown as new (url: string) => unknown;
  new W("a.js");
  new W("b.js");
  assert.deepEqual(p.escaped, ["a.js", "b.js"], "workers still start");
  assert.deepEqual(p.sent, [{ type: "clock.escaped", api: "Worker", detail: "a.js" }]);
});

/** The idle probe and the clock probe in one fake page, in either order. */
function page(clockFirst: boolean, frame = false, w = fakeWindow()) {
  // A frame's window is not its top's.
  if (frame) (w.win as unknown as { top: object }).top = {};
  const sent: IdleMessage[] = [];
  // A frame's tracker looks again only on a real frame or after 50 ms:
  // here, never, so only what it reports at once is seen.
  const defer = frame ? () => {} : queueMicrotask;
  const tracker = new IdleTracker((m) => sent.push(m), () => 1, defer);
  const clock = () =>
    installClockOn(w.win, () => {}, { now_ms: START, seed: 0 }, (cb) => void setImmediate(cb));
  let c;
  if (clockFirst) {
    c = clock();
    installIdle(w.win as never, tracker);
  } else {
    installIdle(w.win as never, tracker);
    c = clock();
  }
  return { ...w, sent, tracker, clock: c };
}

for (const clockFirst of [true, false]) {
  const order = clockFirst ? "clock first" : "idle first";

  test(`under a virtual clock a timer due later does not keep the page busy (${order})`, async () => {
    const p = page(clockFirst);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => {}, 300);
    p.win.requestAnimationFrame(() => {});
    await ticks();
    assert.deepEqual(p.sent, []);
    assert.equal(p.tracker.idle, true);
  });

  test(`under a virtual clock a timer due now is busy with timer until it runs (${order})`, async () => {
    const p = page(clockFirst);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => {}, 0);
    await tick();
    assert.deepEqual(p.sent[0], { type: "busy", reasons: ["timer"] });
    await ticks();
    assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
  });

  test(`a page that reads a stream keeps its own timers (${order})`, async () => {
    const w = fakeWindow();
    // Numbered from one, as the clock's own are.
    let timers = 0;
    w.win.setTimeout = (() => ++timers) as unknown as ClockWindow["setTimeout"];
    const stream = new ReadableStream({ start: (parts) => parts.close() });
    (w.win as unknown as { fetch: unknown }).fetch = async () => new Response(stream);
    const p = page(clockFirst, false, w);
    let ran = 0;
    for (let i = 0; i < 10; i++) p.win.setTimeout(() => ran++, 300);
    const { fetch } = p.win as unknown as { fetch: (url: string) => Promise<Response> };
    await (await fetch("/late")).body!.getReader().read();
    await p.clock.advance(START + 300);
    assert.equal(ran, 10);
  });

  test(`an advance marks busy with clock, then the page goes idle (${order})`, async () => {
    const p = page(clockFirst);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => {}, 1000);
    await p.clock.advance(START + 1000);
    await ticks();
    assert.deepEqual(p.sent[0], { type: "busy", reasons: ["clock"] });
    assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
    // The mark is the advance's alone: what it runs is busy with timer.
    const clockMarks = p.sent.filter((m) => m.type === "busy" && m.reasons.includes("clock"));
    assert.equal(clockMarks.length, 1, JSON.stringify(p.sent));
  });

  test(`a frame's advance sends no clock mark, only what it has pending (${order})`, async () => {
    const p = page(clockFirst, true);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => {}, 1000);
    await p.clock.advance(START + 1000);
    await ticks();
    const clockMarks = p.sent.filter((m) => m.type === "busy" && m.reasons.includes("clock"));
    assert.deepEqual(clockMarks, [], JSON.stringify(p.sent));
  });

  test(`a frame reports what its advance left pending before the advance replies (${order})`, async () => {
    const p = page(clockFirst, true);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => void p.tracker.begin("fetch GET /slow"), 1000);
    await p.clock.advance(START + 1000);
    // No ticks: the report must already be out when the daemon moves on
    // to the top document's advance.
    assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["fetch GET /slow"] });
  });

  test(`a due-now timer never sends the clock mark (${order})`, async () => {
    const p = page(clockFirst);
    await ticks();
    p.sent.length = 0;
    p.win.setTimeout(() => {}, 0);
    await ticks();
    const clockMarks = p.sent.filter((m) => m.type === "busy" && m.reasons.includes("clock"));
    assert.deepEqual(clockMarks, []);
  });
}

/** A page on a clock with soon timers, whose reports are kept. */
function soonPage() {
  const w = installed(SOON);
  const sent: IdleMessage[] = [];
  const tracker = new IdleTracker((m) => sent.push(m), () => 1, (cb) => void setImmediate(cb));
  installIdle(w.win as never, tracker);
  return { ...w, sent, tracker };
}

test("idle and busy say when the next soon timer is due, and say so again when it changes", async () => {
  const p = soonPage();
  await ticks();
  p.sent.length = 0;
  p.win.setTimeout(() => {}, 30);
  await ticks();
  const id = p.win.setTimeout(() => {}, 10);
  await ticks();
  // Due after the next one, and too far out: nothing new to say.
  p.win.setTimeout(() => {}, 40);
  p.win.setTimeout(() => {}, 300);
  await ticks();
  const end = p.tracker.begin("fetch GET /a");
  await ticks();
  p.win.clearTimeout(id);
  await ticks();
  end();
  await ticks();
  assert.deepEqual(p.sent, [
    { type: "idle", version: 1, soon_due_ms: START + 30 },
    { type: "idle", version: 1, soon_due_ms: START + 10 },
    { type: "busy", reasons: ["fetch GET /a"], soon_due_ms: START + 10 },
    { type: "busy", reasons: ["fetch GET /a"], soon_due_ms: START + 30 },
    { type: "idle", version: 1, soon_due_ms: START + 30 },
  ]);
  await p.clock.advance(START + 40);
  await ticks();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a mark never says when a soon timer is due, and is not repeated for one", async () => {
  const p = soonPage();
  await ticks();
  p.sent.length = 0;
  p.win.setTimeout(() => {}, 30);
  p.tracker.input();
  await p.clock.advance(START + 1);
  const loaded = p.tracker.loading();
  await ticks();
  p.win.setTimeout(() => {}, 10);
  await ticks();
  const marks = p.sent.filter((m) => m.type === "busy");
  assert.deepEqual(marks.filter((m) => m.reasons.join() !== "timer"), [
    { type: "busy", reasons: ["input"] },
    { type: "busy", reasons: ["clock"] },
    { type: "busy", reasons: ["load"] },
  ]);
  loaded();
  await ticks();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1, soon_due_ms: START + 11 });
});

test("with the clock first, the idle probe still looks again on real frames", async (t) => {
  const w = fakeWindow();
  installClockOn(w.win, () => {}, { now_ms: START, seed: 0 }, (cb) => void setImmediate(cb));
  const sent: IdleMessage[] = [];
  (w.win as Record<string, unknown>)["document"] = { hidden: false, readyState: "complete" };
  // startIdle's task queue is a MessageChannel: close it afterwards, or
  // its open port keeps the test running.
  const channels: MessageChannel[] = [];
  const Native = globalThis.MessageChannel;
  globalThis.MessageChannel = class extends Native {
    constructor() {
      super();
      channels.push(this);
    }
  };
  t.after(() => {
    globalThis.MessageChannel = Native;
    channels.forEach((c) => c.port1.close());
  });
  startIdle(w.win as never, (m) => sent.push(m), () => 1);
  // The idle probe's own "look again" goes to the browser's real frames,
  // not to the virtual clock, which would never run it.
  assert.ok(w.realFrames.length > 0);
  w.realFrames.splice(0).forEach((cb) => cb());
  await ticks();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("a task whose message the browser dropped runs once the page is shown again", () => {
  const listeners: Array<(e?: unknown) => void> = [];
  const posted: number[] = [];
  const port1: { onmessage?: () => void } = {};
  class Channel {
    port1 = port1;
    port2 = { postMessage: () => posted.push(1) };
  }
  const task = taskQueue({
    MessageChannel: Channel as never,
    addEventListener: (_, cb) => listeners.push(cb),
  });
  const ran: string[] = [];
  task(() => ran.push("a"));
  task(() => ran.push("b"));
  posted.length = 0; // Dropped.
  listeners.forEach((cb) => cb({ persisted: true }));
  posted.forEach(() => port1.onmessage!());
  assert.deepEqual(ran, ["a", "b"]);
  // One that was not dropped after all does no harm.
  port1.onmessage!();
  assert.deepEqual(ran, ["a", "b"]);
});
