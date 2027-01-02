import { test } from "node:test";
import assert from "node:assert/strict";
import { trackHydration } from "../src/hydration.ts";
import {
  CLICK_AFTER_TOUCH_MS,
  IdleTracker,
  FRAME_LOAD_MS,
  frameSender,
  WHEEL_SCROLL_FRAMES,
  LATE_CHECKS,
  installIdle,
  startIdle,
  viewReports,
  MOVING_MS,
  nextFrame,
  AWAIT_FRAMES,
  PRELOAD_FRAMES,
  RUN_FRAMES,
  registerIdleHandlers,
  OPENING_MS,
  SETTING_OFF_MS,
  STREAM_MS,
  STREAM_SILENCE_MS,
  TASK_CHECK_MS,
  TASK_CHECKS,
  TASK_HOPS,
  type ProbeHandlers,
  type IdleMessage,
} from "../src/idle.ts";
import { probeGlobal, taskQueue } from "../src/probe.ts";

/** Lets queued microtasks (the tracker's re-check) run. */
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function tracker(version = 1) {
  const sent: IdleMessage[] = [];
  const t = new IdleTracker((m) => sent.push(m), () => version, queueMicrotask);
  return { t, sent };
}

test("work that starts and ends reports busy then idle with the tree version", async () => {
  const { t, sent } = tracker(7);
  const end = t.begin("fetch GET /api/orders");
  await tick();
  end();
  await tick();
  assert.deepEqual(sent, [
    { type: "busy", reasons: ["fetch GET /api/orders"] },
    { type: "idle", version: 7 },
  ]);
});

test("every input reports busy with reason input at once, then idle", async () => {
  const { t, sent } = tracker();
  t.input();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["input"] }]);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("an input that starts work stays busy until the work ends", async () => {
  const { t, sent } = tracker();
  t.input();
  const end = t.begin("fetch POST /api/pay");
  await tick();
  assert.deepEqual(sent, [
    { type: "busy", reasons: ["input"] },
    { type: "busy", reasons: ["fetch POST /api/pay"] },
  ]);
  end();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("all pending reasons are named together", async () => {
  const { t, sent } = tracker();
  t.begin("fetch GET /a");
  t.begin("timer 300ms");
  await tick();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["fetch GET /a", "timer 300ms"] }]);
});

test("ending the same work twice is harmless", async () => {
  const { t, sent } = tracker();
  const end = t.begin("x");
  end();
  end();
  await tick();
  assert.deepEqual(sent, []);
  assert.equal(t.idle, true);
});

test("declared periodic work is ignored, one-off registered work is not", async () => {
  const { t, sent } = tracker();
  t.register("analytics-flush", true);
  await tick();
  assert.deepEqual(sent, []);
  const done = t.register("checkout-sync", false);
  await tick();
  assert.deepEqual(sent, [{ type: "busy", reasons: ["work checkout-sync"] }]);
  done();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

/** Just enough of a window for the instrumentation. */
function fakeWindow() {
  const listeners = new Map<string, Array<(e?: unknown) => void>>();
  const timers = new Map<number, () => void>();
  const delays = new Map<number, number | undefined>();
  const frames = new Map<number, () => void>();
  let nextId = 1;
  let resolveFetch: (r: unknown) => void = () => {};
  let resolveBody: (v: unknown) => void = () => {};
  const win: Record<string, unknown> & {
    fetch: (input: unknown, init?: unknown) => Promise<unknown>;
    setTimeout: (cb: () => void, ms?: number) => number;
    clearTimeout: (id: number) => void;
    requestAnimationFrame: (cb: () => void) => number;
    cancelAnimationFrame: (id: number) => void;
    addEventListener: (type: string, cb: (e?: unknown) => void) => void;
    document: { getAnimations: () => Array<{ playState: string; effect: unknown }> };
  } = {
    fetch: (_input: unknown, _init?: unknown) =>
      new Promise((resolve) => {
        resolveFetch = resolve;
      }),
    setTimeout: (cb: () => void, ms?: number) => {
      const id = nextId++;
      timers.set(id, cb);
      delays.set(id, ms);
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
    requestAnimationFrame: (cb: () => void) => {
      const id = nextId++;
      frames.set(id, cb);
      return id;
    },
    cancelAnimationFrame: (id: number) => {
      frames.delete(id);
    },
    addEventListener: (type: string, cb: (e?: unknown) => void) => {
      listeners.set(type, [...(listeners.get(type) ?? []), cb]);
    },
    document: { getAnimations: () => [] as Array<{ playState: string; effect: unknown }> },
  };
  return {
    win,
    fire: (type: string, event?: unknown) => (listeners.get(type) ?? []).forEach((cb) => cb(event)),
    runTimer: (id: number) => {
      const cb = timers.get(id);
      timers.delete(id);
      cb?.();
    },
    /** Runs the timers set for so long that still wait. */
    runTimersOf: (ms: number) => {
      for (const [id, cb] of [...timers]) {
        if (delays.get(id) === ms && timers.delete(id)) cb();
      }
    },
    /** How many timers set for so long still wait. */
    timersOf: (ms: number) => [...timers.keys()].filter((id) => delays.get(id) === ms).length,
    lastTimer: () => Math.max(...timers.keys()),
    runFrames: () => {
      const due = [...frames.values()];
      frames.clear();
      due.forEach((cb) => cb());
    },
    resolveFetch: () =>
      resolveFetch({
        ok: true,
        json: () =>
          new Promise((resolve) => {
            resolveBody = resolve;
          }),
      }),
    resolveBody: () => resolveBody({ total: 42 }),
  };
}

function installed() {
  const w = fakeWindow();
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  return { ...w, t, sent };
}

test("a probe that comes after the page's scripts says that it was late", () => {
  for (const [scripts, late] of [
    [undefined, false],
    [[], false],
    [[{}], true],
  ] as const) {
    const { win } = fakeWindow();
    Object.assign(win, { document: { readyState: "loading", scripts } });
    installIdle(win as never, tracker().t);
    assert.equal(probeGlobal(win).late, late);
  }
});

test("a pending fetch is busy until it settles, named by method and URL", async () => {
  const p = installed();
  const pending = p.win.fetch("/api/orders", { method: "POST" });
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["fetch POST /api/orders"] }]);
  p.resolveFetch();
  await pending;
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a timer that is due is busy until it fires or is cleared", async () => {
  const p = installed();
  const a = p.win.setTimeout(() => {}, 300);
  const b = p.win.setTimeout(() => {}, 10);
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["timer 300ms", "timer 10ms"] }]);
  p.runTimer(a);
  p.win.clearTimeout(b);
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a pending animation frame is a pending render", async () => {
  const p = installed();
  p.win.requestAnimationFrame(() => {});
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["render"] }]);
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a committing input is seen before the page's own handlers", async () => {
  const p = installed();
  for (const type of ["pointerdown", "keydown", "wheel"]) {
    p.fire(type);
  }
  assert.equal(p.sent.filter((m) => m.type === "busy").length, 3);
  p.fire("pointermove");
  assert.equal(p.sent.filter((m) => m.type === "busy").length, 3);
});

test("an event the page dispatches itself is not marked as an input", async () => {
  const p = installed();
  p.fire("wheel", { isTrusted: true });
  p.fire("wheel", { isTrusted: false });
  const marks = p.sent.filter((m) => m.type === "busy" && m.reasons.join() === "input");
  assert.equal(marks.length, 1);
});

/** A window with the Navigation API, and what fires its events. */
function navigable(isFrame = false) {
  const w = fakeWindow();
  const said: unknown[] = [];
  if (isFrame) w.win["top"] = { postMessage: (data: unknown) => said.push(data) };
  const navigates: Array<(e?: unknown) => void> = [];
  class NavigateEvent {
    intercept(_options?: unknown) {}
  }
  w.win.NavigateEvent = NavigateEvent;
  w.win.History = {
    prototype: {
      back(this: unknown) {
        return `${this} went back`;
      },
      forward() {},
      go() {},
    },
  };
  w.win.Navigation = { prototype: { back() {}, traverseTo() {} } };
  w.win.navigation = {
    addEventListener: (_: string, cb: (e?: unknown) => void) => navigates.push(cb),
  };
  const timers: Array<{ cb: () => void; ms: number }> = [];
  w.win.setTimeout = (cb, ms = 0) => timers.push({ cb, ms });
  const { t: own, sent } = tracker();
  const t = isFrame ? new IdleTracker(frameSender(w.win["top"] as never), () => 1, queueMicrotask) : own;
  installIdle(w.win as never, t);
  return {
    ...w,
    t,
    sent,
    /** What a frame posts to the page around it. */
    said,
    /** Runs the timers set for this long. */
    after: (ms: number) => timers.filter((timer) => timer.ms === ms).forEach((timer) => timer.cb()),
    /** Sets off for a URL; the event returned aborts it or takes it over. */
    navigate: (url: string, more: { sameDocument?: boolean; hashChange?: boolean; navigationType?: string; downloadRequest?: string; timeStamp?: number } = {}) => {
      const event = Object.assign(new NavigateEvent(), {
        hashChange: more.hashChange ?? false,
        navigationType: more.navigationType ?? "push",
        destination: { url, sameDocument: more.sameDocument ?? false },
        downloadRequest: more.downloadRequest ?? null,
        timeStamp: more.timeStamp ?? 0,
        abort: () => {},
        signal: { addEventListener: (_: string, cb: () => void) => (event.abort = cb) },
      });
      navigates.forEach((cb) => cb(event));
      return event;
    },
    /** Clicks a link. */
    click: (more: { target?: string; defaultPrevented?: boolean } = {}) =>
      w.fire("click", {
        defaultPrevented: more.defaultPrevented ?? false,
        composedPath: () => [
          { localName: "span" },
          { localName: "a", target: more.target ?? "", hasAttribute: (n: string) => n === "href" },
        ],
      }),
  };
}

const LEAVING = { type: "busy", reasons: ["navigation"] };
const IDLE = { type: "idle", version: 1 };

test("a page is busy with a download until the browser has the file", async () => {
  const p = navigable();
  const urls = ["http://a.test/file", "data:text/plain,x", "blob:http://a.test/1"];
  for (const url of urls) p.navigate(url, { downloadRequest: "" });
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["download", "download", "download"] }]);
  for (const url of urls) p.t.downloaded(url);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("each finished file ends one wait, its own if there is one", async () => {
  const p = navigable();
  for (const url of ["/a", "/b", "/b"]) p.navigate(url, { downloadRequest: "" });
  const pending = async () => {
    await tick();
    return (p.sent.at(-1) as { reasons?: string[] }).reasons?.length ?? 0;
  };
  assert.equal(await pending(), 3);
  p.t.downloaded("/b");
  assert.equal(await pending(), 2);
  // Where a redirect led.
  p.t.downloaded("/elsewhere");
  assert.equal(await pending(), 1);
  p.t.downloaded("/b");
  assert.equal(await pending(), 0);
  // The page's own way elsewhere is no file.
  p.navigate("http://a.test/page");
  p.t.downloaded("/elsewhere");
  assert.equal(await pending(), 1);
});

test("a page does not wait for a file that Chrome leaves out", async () => {
  const p = navigable();
  const at = (timeStamp: number, n: number) => {
    for (let i = 0; i < n; i++) p.navigate("/f", { downloadRequest: "", timeStamp });
  };
  const files = async (n: number) => {
    await tick();
    assert.equal((p.sent.at(-1) as { reasons?: string[] }).reasons?.length ?? 0, n);
  };
  at(0, 8);
  at(900, 4);
  await files(10);
  at(1001, 10);
  await files(20);
  at(1500, 1);
  await files(20);
});

test("a page on its way to another is busy until it hears it is staying", async () => {
  const p = navigable();
  const event = p.navigate("http://a.test/x");
  await tick();
  assert.deepEqual(p.sent, [LEAVING]);
  event.abort();
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a page that takes a navigation over is not leaving", async () => {
  const p = navigable();
  p.navigate("http://a.test/x").intercept({ handler: () => new Promise(() => {}) });
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a page the back-forward cache restores is no longer leaving", async () => {
  const p = navigable();
  p.navigate("http://a.test/x");
  await tick();
  p.fire("pagehide");
  p.fire("pageshow");
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a restored page is marked as a new one, with no key or button held", async () => {
  const p = navigable();
  p.fire("keydown");
  p.fire("pointerdown");
  p.fire("pagehide", { persisted: true });
  await tick();
  p.sent.length = 0;
  p.fire("pageshow", { persisted: true });
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["load"] }, IDLE]);
});

test("a move in the history is busy until it sets off, or a while if it cannot", async () => {
  const p = navigable();
  const history = (p.win.History as { prototype: Record<string, () => unknown> }).prototype;
  assert.equal(history["back"]!.call("history"), "history went back");
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["history"] }]);
  p.after(0); // Counted from the task after the handlers.
  p.after(SETTING_OFF_MS);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
  history["back"]!.call("history");
  p.navigate("http://a.test/", { sameDocument: true, navigationType: "traverse" });
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["history"] });
  p.fire("popstate");
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
  history["back"]!.call("history");
  p.navigate("http://a.test/x", { navigationType: "traverse" });
  await tick();
  assert.deepEqual(p.sent.at(-1), LEAVING);
});

test("a move to a page the history has waits longer for the browser to set off", async () => {
  const entries = [{ key: "a" }, { key: "b" }, { key: "c" }];
  const at = (index: number) => ({
    canGoBack: index > 0,
    canGoForward: index < 2,
    currentEntry: { index, key: entries[index]!.key },
    entries: () => entries,
  });
  const moves: Array<[at: number, target: string, name: string, args: unknown[], there: boolean]> = [
    [1, "History", "back", [], true],
    [0, "History", "back", [], false],
    [1, "History", "forward", [], true],
    [2, "History", "forward", [], false],
    [2, "History", "go", [-2], true],
    [1, "History", "go", [-2], false],
    [1, "History", "go", [], true], // Loads the page again.
    [1, "Navigation", "back", [], true],
    [0, "Navigation", "traverseTo", ["c"], true],
    [0, "Navigation", "traverseTo", ["x"], false],
    [0, "Navigation", "traverseTo", ["a"], false], // It is there already.
  ];
  for (const [index, target, name, args, there] of moves) {
    const p = navigable();
    Object.assign(p.win.navigation as object, at(index));
    const move = (p.win[target] as { prototype: Record<string, (...a: unknown[]) => void> }).prototype[name]!;
    move.apply(target, args);
    p.after(0);
    p.after(SETTING_OFF_MS);
    await tick();
    const what = `${target}.${name}(${args}) at ${index}`;
    assert.deepEqual(p.sent.at(-1), there ? { type: "busy", reasons: ["history"] } : IDLE, what);
    // It may not set off after all, if the page asks to stay.
    p.after(MOVING_MS);
    await tick();
    assert.deepEqual(p.sent.at(-1), IDLE, what);
  }
});

test("a move within the document that the page cancels is not waited for", async () => {
  const p = navigable();
  Object.assign(p.win.navigation as object, { canGoBack: true });
  (p.win.History as { prototype: Record<string, () => unknown> }).prototype["back"]!();
  const event = p.navigate("http://a.test/", { sameDocument: true, navigationType: "traverse" });
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["history"] });
  event.abort();
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a page put aside on its way back is not held when it is shown again", async () => {
  const p = navigable();
  Object.assign(p.win.navigation as object, { canGoBack: true });
  (p.win.History as { prototype: Record<string, () => unknown> }).prototype["back"]!();
  p.fire("pagehide", { persisted: true });
  p.fire("pageshow", { persisted: true });
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a form is busy from gathering its data until it sets off", async () => {
  const p = navigable();
  p.fire("formdata");
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["form"] }]);
  p.navigate("http://a.test/x");
  await tick();
  assert.deepEqual(p.sent.at(-1), LEAVING);
});

test("a script's pushState does not end a form's wait, a link's fragment does", async () => {
  const p = navigable();
  p.fire("formdata");
  p.navigate("http://a.test/step", { sameDocument: true });
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["form"] });
  p.click();
  p.navigate("http://a.test/#x", { sameDocument: true, hashChange: true });
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a navigation in flight outlasts one the page takes over", async () => {
  const p = navigable();
  p.navigate("http://a.test/x");
  p.navigate("http://a.test/y").intercept();
  await tick();
  assert.deepEqual(p.sent.at(-1), LEAVING);
});

test("form data that sends the page nowhere is let go after a while", async () => {
  const p = navigable();
  p.fire("formdata");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["form"] });
  p.after(0); // Counted from the task after the handlers.
  p.after(SETTING_OFF_MS);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a clicked link is busy until it sets off, or the page cancels it", async () => {
  const p = navigable();
  p.click();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["link"] });
  p.navigate("http://a.test/x");
  await tick();
  assert.deepEqual(p.sent.at(-1), LEAVING);

  const q = navigable();
  q.click({ defaultPrevented: true });
  q.after(0);
  await tick();
  assert.deepEqual(q.sent.at(-1), IDLE);
  // This page goes nowhere.
  q.click({ target: "_blank" });
  await tick();
  assert.deepEqual(q.sent.at(-1), OPENING);
});

test("navigation.ended ends the wait for its own URL only", async () => {
  const p = navigable();
  const probe = { handlers: {} } as ProbeHandlers;
  registerIdleHandlers(probe, p.t);
  const ended = (url: string) => probe.handlers["navigation.ended"]!({ type: "navigation.ended", url });
  p.navigate("http://a.test/x");
  await tick();
  assert.equal(ended("http://a.test/other"), null);
  await tick();
  assert.deepEqual(p.sent.at(-1), LEAVING);
  assert.equal(ended("http://a.test/x"), null);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
  ended("http://a.test/x");
});

test("a navigation that another replaces does not end the wait for that one", async () => {
  const p = navigable();
  const first = p.navigate("http://a.test/x");
  p.navigate("http://a.test/y");
  first.abort();
  await tick();
  assert.deepEqual(p.sent, [LEAVING]);
});

test("a change within the document and another program are not leaving", async () => {
  const p = navigable();
  p.navigate("http://a.test/#x", { sameDocument: true });
  p.navigate("mailto:a@b.test");
  p.navigate("data:text/html,x");
  await tick();
  assert.deepEqual(p.sent.filter((m) => m.type === "busy"), []);
});

test("a running finite animation is busy; an infinite one is periodic and ignored", async () => {
  const w = fakeWindow();
  let animations = [
    { playState: "running", effect: { getComputedTiming: () => ({ iterations: 1 }) } },
    { playState: "running", effect: { getComputedTiming: () => ({ iterations: Infinity }) } },
  ];
  w.win.document.getAnimations = () => animations;
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  t.input();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "busy", reasons: ["animation"] });
  animations = [];
  w.runFrames();
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("a press stays busy until the button is released", async () => {
  const p = installed();
  p.fire("pointerdown");
  await tick();
  assert.notDeepEqual(p.sent.at(-1), { type: "idle", version: 1 });
  p.fire("pointerup");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a finger's tap stays busy until its click, unless the page takes the touch", async () => {
  const p = installed();
  const idle = { type: "idle", version: 1 };
  const finger = { pointerType: "touch", isTrusted: true };
  const lifts = async (touch: object) => {
    p.fire("pointerdown", finger);
    p.fire("touchstart", { isTrusted: true });
    p.fire("pointerup", finger);
    p.fire("touchend", touch);
    p.runTimersOf(0);
    await tick();
  };
  await lifts({ isTrusted: true });
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["touch"] });
  // One that a script sends is not the browser's.
  p.fire("click", { isTrusted: false, composedPath: () => [] });
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["touch"] });
  p.fire("click", { isTrusted: true, composedPath: () => [] });
  await tick();
  assert.deepEqual(p.sent.at(-1), idle);

  await lifts({ isTrusted: true, defaultPrevented: true });
  assert.deepEqual(p.sent.at(-1), idle);

  await lifts({ isTrusted: true });
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["touch"] });
  p.runTimersOf(CLICK_AFTER_TOUCH_MS);
  await tick();
  assert.deepEqual(p.sent.at(-1), idle);
});

test("a key stays busy until it is released", async () => {
  const p = installed();
  p.fire("keydown");
  await tick();
  assert.notDeepEqual(p.sent.at(-1), { type: "idle", version: 1 });
  p.fire("keyup");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("only the input mark is exactly [input]; pending input has its own reason", async () => {
  const p = installed();
  p.fire("pointerdown");
  await tick();
  const marks = p.sent.filter((m) => m.type === "busy" && m.reasons.join() === "input");
  assert.equal(marks.length, 1);
});

test("a timer re-armed from its own callback is a poll, not pending work", async () => {
  const p = installed();
  let rearmed = 0;
  const id = p.win.setTimeout(() => {
    rearmed = p.win.setTimeout(() => {}, 1000);
  }, 1000);
  p.runTimer(id);
  await tick();
  assert.ok(rearmed > 0);
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("an animation loop is not a pending render", async () => {
  const p = installed();
  const loop = () => {
    p.win.requestAnimationFrame(loop);
  };
  p.win.requestAnimationFrame(loop);
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("leaving the page is busy until the next page's probe takes over", async () => {
  const p = installed();
  p.fire("pagehide");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["navigation"] });
});

test("a page shown again in the same window ends its navigation", async () => {
  // Firefox keeps a frame's window, and the probe in it, when the frame's
  // initial about:blank gives way to its first page: it fires pagehide,
  // then pageshow for the new page in the same window.
  const p = installed();
  p.fire("pagehide");
  p.fire("pageshow");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame shown again in the same window reports nothing pending", async () => {
  const frame = installedFrame();
  await tick();
  frame.fire("pagehide");
  frame.fire("pageshow");
  await tick();
  assert.deepEqual(frame.data().at(-1), { spulFrame: [] });
});

test("a fetch is busy until its body has been read", async () => {
  const p = installed();
  const r = (await (async () => {
    const pending = p.win.fetch("/api/total");
    p.resolveFetch();
    return pending;
  })()) as { json: () => Promise<unknown> };
  const body = r.json();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["read GET /api/total"] });
  p.resolveBody();
  await body;
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

/** A page that has just been answered with a stream. `send` gives its next part, or its end. */
async function streaming(init?: { method: string }, type = "text/x-component") {
  const w = fakeWindow();
  let parts: ReadableStreamDefaultController<string>;
  const stream = new ReadableStream<string>({ start: (controller) => void (parts = controller) });
  w.win.fetch = async () => new Response(stream as never, { headers: { "content-type": type } });
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  const response = (await w.win.fetch("/late", init)) as Response;
  const last = async () => {
    await tick();
    return sent.at(-1);
  };
  const send = (part?: string) => (part === undefined ? parts.close() : parts.enqueue(part));
  return { ...w, response, last, send };
}

const SETTLED = { type: "idle", version: 1 };
const READING = { type: "busy", reasons: ["read GET /late"] };

test("a page is busy while it waits for the next part of a stream", async () => {
  const p = await streaming();
  assert.deepEqual(await p.last(), SETTLED);
  const reader = p.response.body!.getReader();
  assert.deepEqual(await p.last(), SETTLED);
  for (const part of ["one", undefined]) {
    const reading = reader.read();
    assert.deepEqual(await p.last(), READING);
    p.send(part);
    assert.equal(((await reading) as { value: unknown }).value, part);
    assert.deepEqual(await p.last(), SETTLED);
  }
});

test("a stream that a page lets go of holds it no longer", async () => {
  const p = await streaming();
  const reader = p.response.body!.getReader();
  void reader.read();
  assert.deepEqual(await p.last(), READING);
  await reader.cancel();
  assert.deepEqual(await p.last(), SETTLED);
});

test("a stream that falls silent, or goes on and on, holds the page no longer", async () => {
  for (const ms of [STREAM_SILENCE_MS, STREAM_MS]) {
    const p = await streaming();
    const reader = p.response.body!.getReader();
    p.send("one");
    await reader.read();
    const reading = reader.read();
    assert.deepEqual(await p.last(), READING);
    p.runTimersOf(ms);
    assert.deepEqual(await p.last(), SETTLED);
    p.send("two");
    await reading;
    void reader.read();
    assert.deepEqual(await p.last(), SETTLED);
  }
});

test("each part starts a stream's silence anew", async () => {
  const p = await streaming();
  const reader = p.response.body!.getReader();
  const reading = reader.read();
  p.send("one");
  await reading;
  // Nothing is left to say that the first part never came.
  p.runTimersOf(STREAM_SILENCE_MS);
  void reader.read();
  assert.deepEqual(await p.last(), READING);
});

test("any part starts the silence anew for all that the page waits for", async () => {
  const p = await streaming();
  const reader = p.response.body!.getReader();
  const silent = p.timersOf(STREAM_SILENCE_MS);
  const [first] = [reader.read(), reader.read()];
  assert.equal(p.timersOf(STREAM_SILENCE_MS), silent + 1);
  const before = p.lastTimer();
  p.send("one");
  await first;
  assert.equal(p.timersOf(STREAM_SILENCE_MS), silent + 1);
  assert.notEqual(p.lastTimer(), before);
  assert.deepEqual(await p.last(), READING);
});

test("a response has the stream that is its own, also once it has been cloned", async () => {
  const p = await streaming();
  const { response } = p;
  assert.equal(response.body, response.body);
  const copy = response.clone();
  const reader = response.body!.getReader();
  const reading = reader.read();
  assert.equal((await p.last())?.type, "busy");
  p.send("one");
  assert.equal(((await reading) as { value: unknown }).value, "one");
  assert.equal(copy.bodyUsed, false);
});

test("events that a page listens for do not hold it, and those that answer a POST do", async () => {
  const listens = await streaming(undefined, "text/event-stream; charset=utf-8");
  void listens.response.body!.getReader().read();
  assert.deepEqual(await listens.last(), SETTLED);
  const asks = await streaming({ method: "POST" }, "text/event-stream");
  void asks.response.body!.getReader().read();
  assert.deepEqual(await asks.last(), { type: "busy", reasons: ["read POST /late"] });
});

test("scrolling is busy until it ends", async () => {
  const p = installed();
  p.fire("scroll");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
  p.fire("scrollend");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

/** Installs on a window that looks like Gecko's, as Firefox's does. */
function installedInFirefox() {
  const w = fakeWindow();
  w.win["CSS"] = { supports: (property: string) => property === "-moz-appearance" };
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  return { ...w, t, sent };
}

test("in Firefox, a scroll that sends no scrollend settles once scrolling stops", async () => {
  // Headless Firefox fires no scrollend after a wheel scroll.
  const p = installedInFirefox();
  p.fire("scroll");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
  p.runFrames();
  p.fire("scroll"); // Still moving: the count starts again.
  for (let i = 1; i < 5; i++) p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("elsewhere, a scroll waits for scrollend however long it takes", async () => {
  // Chrome sends scrollend, and the app may act on it, or snap, after it.
  const p = installed();
  p.fire("scroll");
  for (let i = 0; i < 20; i++) p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
  p.fire("scrollend");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a scroll that ends and starts again is counted once", async () => {
  const p = installedInFirefox();
  p.fire("scroll");
  p.fire("scrollend");
  p.fire("scroll"); // The first watcher's frame is still queued.
  for (let i = 1; i < 5; i++) p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
});

test("a fresh page reports busy with reason load at once, then idle after its load event", async () => {
  // The daemon tells a new page's signals from the last page's by this
  // mark, so it cannot wait for the first re-check: a quick page may have
  // loaded by then.
  const w = fakeWindow();
  (w.win.document as Record<string, unknown>)["readyState"] = "loading";
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  assert.deepEqual(sent, [{ type: "busy", reasons: ["load"] }]);
  w.fire("load");
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("a page that has already loaded still sends its load mark, then idle", async () => {
  // The daemon waits for the mark after every navigation, so a probe that
  // starts late must not leave it waiting.
  const w = fakeWindow();
  (w.win.document as Record<string, unknown>)["readyState"] = "complete";
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  assert.deepEqual(sent, [{ type: "busy", reasons: ["load"] }]);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("what a browser shows for a page that did not load is not waited for", async () => {
  for (const documentURI of ["about:neterror?e=netOffline", "chrome-error://chromewebdata/"]) {
    const w = fakeWindow();
    Object.assign(w.win.document as object, { readyState: "loading", documentURI });
    const { t, sent } = tracker();
    installIdle(w.win as never, t);
    t.begin("render");
    await tick();
    assert.deepEqual(sent.at(-1), { type: "busy", reasons: ["load", "render"] });
    w.fire("DOMContentLoaded");
    await tick();
    assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
    // It says what it hears of, as any page does.
    t.mark("input");
    await tick();
    assert.deepEqual(sent.slice(-2), [{ type: "busy", reasons: ["input"] }, { type: "idle", version: 1 }]);
  }
});

test("the blank page Firefox shows between two pages never says it is idle", async () => {
  const w = fakeWindow();
  (w.win.document as Record<string, unknown>)["readyState"] = "complete";
  w.win["location"] = { href: "" };
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "busy", reasons: ["load"] });
});

test("a blank page with an address is a page like any other", async () => {
  const w = fakeWindow();
  (w.win.document as Record<string, unknown>)["readyState"] = "complete";
  w.win["location"] = { href: "about:blank" };
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

test("a wheel is busy until the scroll it starts has ended", async () => {
  // Under load, the first scroll event can come frames after the wheel,
  // after the re-check that would otherwise report idle.
  const p = installed();
  p.fire("wheel");
  await tick();
  p.runFrames();
  await tick();
  assert.notDeepEqual(p.sent.at(-1), { type: "idle", version: 1 });
  p.fire("scroll");
  p.runFrames();
  p.runFrames();
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["scroll"] });
  p.fire("scrollend");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a wheel that scrolls nothing is busy for two quiet frames at most", async () => {
  const p = installed();
  p.fire("wheel");
  await tick();
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["wheel"] });
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

/** A box that scrolls: `top` of `height` shown out of `content`. */
function scroller(top: number, height = 600, content = 2000, overflow = "auto", extra: Record<string, string> = {}) {
  return {
    scrollTop: top,
    scrollLeft: 0,
    clientHeight: height,
    clientWidth: 800,
    scrollHeight: content,
    scrollWidth: 800,
    style: { overflowX: overflow, overflowY: overflow, ...extra },
  };
}

type Box = { style: Record<string, string> };

/** A plain box that does not scroll. */
const plain = (): Box => ({ style: { overflowX: "visible", overflowY: "visible" } });

/** A window whose page is the given root scroller, with an optional body. */
function installedPage(root: ReturnType<typeof scroller>, body?: Box) {
  const p = installed();
  const doc = p.win.document as Record<string, unknown>;
  doc["scrollingElement"] = root;
  doc["documentElement"] = root;
  doc["body"] = body;
  p.win["getComputedStyle"] = (el: Box) => el.style;
  /**
   * Turns the wheel over `path`, innermost first. As in a browser, the
   * event's path is there only while it is dispatched.
   */
  const turn = (path: unknown[], deltaY: number, deltaX = 0) => {
    let during = path;
    const event = { deltaX, deltaY, defaultPrevented: false, composedPath: () => during };
    p.fire("wheel", event);
    during = [];
    return event;
  };
  return { ...p, turn };
}

/** Runs `n` frames, then lets the re-check report. */
async function frames(p: { runFrames: () => void }, n: number) {
  for (let i = 0; i < n; i++) p.runFrames();
  await tick();
}

test("a wheel over a page that can scroll its way waits for the scroll to start", async () => {
  // Under load, Firefox can start the scroll more than two frames after
  // the wheel event. Reporting idle before it starts lets the next tree
  // show the page where it was, and a second wheel overshoots.
  const root = scroller(0, 600, 2000, "visible");
  const p = installedPage(root, plain());
  p.turn([plain(), root], 400);
  await frames(p, 5);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["wheel"] });
  p.fire("scroll");
  p.fire("scrollend");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a wheel that should scroll but never does is let go after a while", async () => {
  const root = scroller(0, 600, 2000, "visible");
  const p = installedPage(root, plain());
  p.turn([root], 400);
  await frames(p, WHEEL_SCROLL_FRAMES - 1);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["wheel"] });
  await frames(p, 1);
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a wheel with nothing left to scroll its way is let go after two frames", async () => {
  const cases: Array<[string, ReturnType<typeof scroller>, Box, unknown[], number]> = [
    ["the page is at its bottom", scroller(1400, 600, 2000, "visible"), plain(), [plain()], 400],
    ["the page is at its top", scroller(0, 600, 2000, "visible"), plain(), [plain()], -400],
    ["the root hides its overflow", scroller(0, 600, 2000, "hidden"), plain(), [scroller(0, 300, 300)], 400],
    ["the body hides the page's overflow", scroller(0, 600, 2000, "visible"), scroller(0, 2000, 2000, "hidden"), [], 400],
    [
      "an inner box at its end keeps the wheel from the page",
      scroller(0, 600, 2000, "visible"),
      plain(),
      [scroller(600, 300, 900, "auto", { overscrollBehaviorY: "contain" })],
      400,
    ],
  ];
  for (const [why, root, body, inner, deltaY] of cases) {
    const p = installedPage(root, body);
    p.turn([...inner, root], deltaY);
    await frames(p, 2);
    assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 }, why);
  }
});

test("a wheel over an inner box that can scroll waits, even when the page cannot", async () => {
  const p = installedPage(scroller(0, 600, 600, "visible"), plain());
  const list = scroller(0, 300, 900);
  p.turn([plain(), list], 100);
  await frames(p, 5);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["wheel"] });
});

test("a wheel whose box moves without a scroll event out here is let go", async () => {
  // A scroll inside a shadow root sends no scroll event to the window.
  const p = installedPage(scroller(0, 600, 600, "visible"), plain());
  const list = scroller(0, 300, 900);
  p.turn([plain(), list], 100);
  await frames(p, 1);
  list.scrollTop = 100;
  await frames(p, 1);
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a wheel right to left is judged by how far the box is from its start", async () => {
  const p = installedPage(scroller(0, 600, 600, "visible"), plain());
  // At its start: scrollLeft 0. Turning right goes past the start.
  const rtl = { ...scroller(0, 300, 300), scrollWidth: 1600, style: { overflowX: "auto", overflowY: "auto", direction: "rtl" } };
  p.turn([rtl], 0, 100);
  await frames(p, 2);
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
  p.turn([rtl], 0, -100);
  await frames(p, 2);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["wheel"] });
});

test("a wheel the page cancels is let go after two frames", async () => {
  const root = scroller(0, 600, 2000, "visible");
  const p = installedPage(root, plain());
  const wheel = p.turn([root], 400);
  wheel.defaultPrevented = true; // the app's own handler, after the probe's
  await frames(p, 2);
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

/** A frame whose probe posts to a fake top window, and what it posted. */
function installedFrame() {
  const w = fakeWindow();
  const posted: Array<[unknown, string]> = [];
  w.win["top"] = { postMessage: (data: unknown, origin: string) => posted.push([data, origin]) };
  const t = new IdleTracker(frameSender(w.win["top"] as never), () => 1, queueMicrotask);
  installIdle(w.win as never, t);
  return { ...w, t, posted, data: () => posted.map(([d]) => d) };
}

test("an input inside a frame is forwarded to the top-level probe as a mark", async () => {
  const top = installed();
  const frame = installedFrame();

  frame.fire("pointerdown");
  frame.fire("pointermove");
  assert.deepEqual(frame.posted, [[{ spulInput: true }, "*"]]);

  let stopped = false;
  const before = top.sent.length;
  top.fire("message", {
    data: { spulInput: true },
    source: { closed: false },
    stopImmediatePropagation: () => (stopped = true),
  });
  assert.deepEqual(top.sent.slice(before), [{ type: "busy", reasons: ["input"] }]);
  assert.ok(stopped, "the page's own message listeners do not see the mark");

  // Other messages are the page's own.
  top.fire("message", { data: { spulInput: "yes" }, stopImmediatePropagation: () => assert.fail() });
  top.fire("message", { data: { spulFrame: "busy" }, stopImmediatePropagation: () => assert.fail() });
  top.fire("message", { data: "hello", stopImmediatePropagation: () => assert.fail() });
  assert.equal(top.sent.length, before + 1);
});

test("a frame reports its pending work to the top-level probe, never on the channel", async () => {
  const frame = installedFrame();
  await tick();
  frame.posted.length = 0;
  const id = frame.win.setTimeout(() => {}, 10);
  await tick();
  assert.deepEqual(frame.data(), [{ spulFrame: ["timer 10ms"] }]);
  frame.runTimer(id);
  await tick();
  assert.deepEqual(frame.data(), [{ spulFrame: ["timer 10ms"] }, { spulFrame: [] }]);
  assert.ok(frame.posted.every(([, origin]) => origin === "*"));
});

test("what a frame's probe says goes on by way of the top-level probe", () => {
  const top = installed();
  const frame = installedFrame();
  const said = { type: "hydration.unknown", framework: "solid", detail: "no sign" } as const;
  const warning = { type: "log", level: "warn", text: "dead controls" } as const;
  const before = top.sent.length;
  for (const message of [said, warning]) {
    frame.posted.length = 0;
    frame.t.say(message);
    let stopped = false;
    top.fire("message", { data: frame.data()[0], stopImmediatePropagation: () => (stopped = true) });
    assert.ok(stopped, "the page's own message listeners do not see it");
  }
  assert.deepEqual(top.sent.slice(before), [said, warning]);
  top.fire("message", { data: { spulSays: 1 }, stopImmediatePropagation: () => assert.fail() });
});

test("an input in a frame reports the frame's state after the mark, even when quiet", async () => {
  const frame = installedFrame();
  await tick();
  frame.posted.length = 0;
  frame.fire("keydown");
  frame.fire("keyup");
  await tick();
  assert.deepEqual(frame.data(), [{ spulInput: true }, { spulFrame: [] }]);
});

test("the top-level page is busy while a frame has pending work", async () => {
  const top = installed();
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["fetch GET /cart"] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame fetch GET /cart"] });
  top.fire("message", { data: { spulFrame: [] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("an input in a frame stays busy until that frame reports what it started", async () => {
  const top = installed();
  const source = { closed: false };
  top.fire("message", { data: { spulInput: true }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame input"] });
  top.fire("message", { data: { spulFrame: ["timer 0ms"] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame timer 0ms"] });
  top.fire("message", { data: { spulFrame: [] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("each frame's work is its own: one frame going quiet does not clear another", async () => {
  const top = installed();
  const a = { closed: false };
  const b = { closed: false };
  top.fire("message", { data: { spulFrame: ["render"] }, source: a });
  top.fire("message", { data: { spulFrame: ["timer 5ms"] }, source: b });
  top.fire("message", { data: { spulFrame: [] }, source: a });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame timer 5ms"] });
});

test("a frame that is removed while busy no longer keeps the page busy", async () => {
  const top = installed();
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["timer 100ms"] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame timer 100ms"] });
  source.closed = true;
  top.runFrames();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame posts when its next soon timer is due with its reasons, and the top reports the earliest", async () => {
  const posted: unknown[] = [];
  const send = frameSender({ postMessage: (d) => void posted.push(d) });
  send({ type: "busy", reasons: ["fetch GET /a"], soon_due_ms: 120 });
  send({ type: "idle", version: 1, soon_due_ms: 120 });
  send({ type: "idle", version: 1 });
  assert.deepEqual(posted, [
    { spulFrame: ["fetch GET /a"], soon_due_ms: 120 },
    { spulFrame: [], soon_due_ms: 120 },
    { spulFrame: [] },
  ]);

  const top = installed();
  const a = { closed: false };
  const b = { closed: false };
  top.fire("message", { data: { spulFrame: ["fetch GET /a"], soon_due_ms: 120 }, source: a });
  top.fire("message", { data: { spulFrame: [], soon_due_ms: 110 }, source: b });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame fetch GET /a"], soon_due_ms: 110 });
  top.fire("message", { data: { spulFrame: [], soon_due_ms: 120 }, source: a });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1, soon_due_ms: 110 });
  // A frame that is removed takes its timers with it.
  b.closed = true;
  top.fire("message", { data: { spulFrame: [] }, source: a });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame's load and navigation end when its iframe element has loaded", async () => {
  // A frame whose own scripts cannot run (sandbox without allow-scripts), or
  // that navigated to a page the probe never reaches, says nothing more.
  const top = withFrames([]);
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["load", "timer 5ms"] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame load", "frame timer 5ms"] });
  top.loaded({ contentWindow: source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame timer 5ms"] });
  top.fire("message", { data: { spulFrame: ["navigation"] }, source });
  top.loaded({ contentWindow: source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame that left its page for one the probe never reaches holds nothing of the old page", async () => {
  // Leaving the page reports what the old page still had pending; an error
  // page or a PDF never reports again.
  const top = withFrames([]);
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["timer 1000ms", "navigation"] }, source });
  top.loaded({ contentWindow: source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

interface FakeFrame {
  contentWindow: { closed: boolean } | null;
  src?: string;
  loading?: string;
  sandbox?: { contains: (token: string) => boolean };
  hasAttribute?: (name: string) => boolean;
}

/** A top window whose document holds these iframe elements. */
function withFrames(iframes: FakeFrame[], readyState?: string) {
  const w = fakeWindow();
  const loads: Array<(e?: unknown) => void> = [];
  Object.assign(w.win.document, {
    readyState,
    getElementsByTagName: () => iframes.map((f) => ({ src: "", ...f })),
    addEventListener: (type: string, cb: (e?: unknown) => void) => {
      if (type === "load") loads.push(cb);
    },
  });
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  return { ...w, t, sent, loaded: (target: unknown) => loads.forEach((cb) => cb({ target })) };
}

test("a frame that was just added is busy until it has loaded, named by its URL", async () => {
  const frame = { contentWindow: { closed: false }, src: "http://app.test/pay" };
  const iframes: FakeFrame[] = [];
  const top = withFrames(iframes);
  iframes.push(frame);
  top.t.input();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe http://app.test/pay"] });
  // Firefox shows a blank page in it first, which has nothing to wait for.
  top.fire("message", { data: { spulFrame: [] }, source: frame.contentWindow });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe http://app.test/pay"] });
  top.loaded(frame);
  top.fire("message", { data: { spulAnswer: true }, source: frame.contentWindow });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame that has loaded is asked how it stands, however long its answer takes", async () => {
  const asked: unknown[] = [];
  const contentWindow = { closed: false, postMessage: (data: unknown) => void asked.push(data) };
  const top = withFrames([{ contentWindow }]);
  top.t.recheck();
  await tick();
  top.loaded({ contentWindow });
  assert.deepEqual(asked, [{ spulAsk: true }]);
  for (let i = 0; i < 20; i++) await frames(top, 1);
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe about:blank"] });
  const says = (data: unknown) => top.fire("message", { data, source: contentWindow });
  says({ spulFrame: [], soon_due_ms: 20 });
  says({ spulAnswer: true });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1, soon_due_ms: 20 });
});

test("a frame with no probe, which cannot answer, is waited for only so long", async () => {
  const frame = { contentWindow: { closed: false } };
  const top = withFrames([frame]);
  top.t.recheck();
  await tick();
  top.loaded(frame);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe about:blank"] });
  top.runTimersOf(500);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame that is asked looks a few times, says how it stands, then answers", async () => {
  const frame = installedFrame();
  await tick();
  frame.posted.length = 0;
  const answers: unknown[] = [];
  let stopped = false;
  frame.fire("message", {
    data: { spulAsk: true },
    source: {
      postMessage: (data: unknown) => {
        assert.deepEqual(frame.data().at(-1), { spulFrame: ["timer 10ms"] });
        answers.push(data);
      },
    },
    stopImmediatePropagation: () => (stopped = true),
  });
  assert.ok(stopped, "the page's own message listeners do not see the question");
  // An observer's work, say, which begins tasks after the frame has loaded.
  frame.win.setTimeout(() => {}, 10);
  await tick();
  assert.deepEqual(answers, [{ spulAnswer: true }]);
});

test("a frame of the page's own origin is asked without a message, which it could hear", async () => {
  let answer: (() => void) | undefined;
  const contentWindow = {
    closed: false,
    postMessage: () => assert.fail(),
    __spulProbe: { handlers: {}, ask: (answered: () => void) => void (answer = answered) },
  };
  const top = withFrames([{ contentWindow }]);
  top.t.recheck();
  await tick();
  top.loaded({ contentWindow });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe about:blank"] });
  answer!();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame that may run no scripts is not asked", async () => {
  const contentWindow = { closed: false, postMessage: () => assert.fail() };
  const top = withFrames([{ contentWindow, sandbox: { contains: () => false }, hasAttribute: () => true }]);
  top.t.recheck();
  await tick();
  top.loaded({ contentWindow });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("what a frame reports as it loads is heard before the page is idle", async () => {
  const frame = { contentWindow: { closed: false } };
  const top = withFrames([frame]);
  top.fire("message", { data: { spulFrame: ["load"] }, source: frame.contentWindow });
  await tick();
  const before = top.sent.length;
  top.loaded(frame);
  // The frame looks a task later, and its post is a task of its own.
  queueMicrotask(() =>
    top.fire("message", {
      data: { spulFrame: [], soon_due_ms: 20 },
      source: frame.contentWindow,
    }),
  );
  queueMicrotask(() =>
    top.fire("message", { data: { spulAnswer: true }, source: frame.contentWindow }),
  );
  await tick();
  const idle = top.sent.slice(before).filter((m) => m.type === "idle");
  assert.deepEqual(idle, [{ type: "idle", version: 1, soon_due_ms: 20 }]);
});

test("a frame that no page is coming for is not waited for", async () => {
  const file = { contentWindow: { closed: false }, src: "http://app.test/receipt.csv" };
  const page = { contentWindow: { closed: false }, src: "http://app.test/pay" };
  const top = withFrames([file, page]);
  top.t.staying("http://app.test/receipt.csv");
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe http://app.test/pay"] });
});

test("a frame that never loads is waited for only so long, and one for another program not at all", async () => {
  const stopped = { contentWindow: { closed: false }, src: "http://app.test/pay" };
  const launch = { contentWindow: { closed: false }, src: "myapp://open" };
  const top = withFrames([stopped, launch]);
  top.t.recheck();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe http://app.test/pay"] });
  const says = (reasons: string[]) =>
    top.fire("message", { data: { spulFrame: reasons }, source: stopped.contentWindow });
  says(["load"]);
  top.runTimer(1);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
  // Its work still counts, and so does its next page once one has loaded.
  says(["load", "fetch GET /a"]);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame fetch GET /a"] });
  top.loaded(stopped);
  says(["load"]);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame load"] });
});

test("a frame that left its page for one that never speaks up is waited for only so long", async () => {
  const top = withFrames([]);
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["navigation"] }, source });
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame navigation"] });
  top.runTimer(1);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame that is removed before it loads, or that may never load, is not waited for", async () => {
  const lazy = { contentWindow: { closed: false }, loading: "lazy" };
  const removed = { contentWindow: { closed: false } };
  const iframes = [lazy, removed];
  const top = withFrames(iframes);
  top.t.recheck();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["iframe about:blank"] });
  iframes.pop();
  top.runFrames();
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("the frames of a page that had loaded before the probe came are not waited for", async () => {
  const top = withFrames([{ contentWindow: { closed: false } }], "complete");
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame on its way to another page says so until it goes", async () => {
  const p = navigable(true);
  const event = p.navigate("http://a.test/x");
  await tick();
  assert.deepEqual(p.said.at(-1), { spulFrame: ["leaving"] });
  event.abort();
  await tick();
  assert.deepEqual(p.said.at(-1), { spulFrame: [] });
  p.navigate("http://a.test/x");
  await tick();
  p.fire("pagehide");
  assert.deepEqual(p.said.at(-1), { spulFrame: ["navigation"] });
});

test("a page waits longer for a frame on its way than for one that has gone", async () => {
  const top = withFrames([{ contentWindow: { closed: false } }], "complete");
  const source = { closed: false };
  top.fire("message", { data: { spulFrame: ["leaving"] }, source });
  await tick();
  top.runTimersOf(FRAME_LOAD_MS);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "busy", reasons: ["frame leaving"] });
  top.fire("message", { data: { spulFrame: ["navigation"] }, source });
  top.runTimersOf(FRAME_LOAD_MS);
  await tick();
  assert.deepEqual(top.sent.at(-1), { type: "idle", version: 1 });
});

test("a frame leaving its page reports navigation at once", async () => {
  const frame = installedFrame();
  await tick();
  frame.posted.length = 0;
  frame.fire("pagehide");
  assert.deepEqual(frame.data(), [{ spulFrame: ["navigation"] }]);
});

test("the mark command marks an input the page may not have seen, and replies null", async () => {
  const { t, sent } = tracker();
  const probe = { handlers: {} as Record<string, (c: unknown) => unknown> };
  registerIdleHandlers(probe, t);
  assert.equal(probe.handlers["mark"]!({ type: "mark", reason: "lifecycle" }), null);
  assert.deepEqual(sent.splice(0), [{ type: "busy", reasons: ["lifecycle"] }]);
  assert.equal(probe.handlers["mark"]!({ type: "mark" }), null);
  assert.deepEqual(sent, [{ type: "busy", reasons: ["input"] }]);
  await tick();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

/** A window whose document holds these images and takes load listeners. */
function withImages(images: Array<{ complete: boolean; src: string; loading?: string }>) {
  const w = fakeWindow();
  const listeners = new Map<string, Array<(e?: unknown) => void>>();
  Object.assign(w.win.document, {
    images,
    addEventListener: (type: string, cb: (e?: unknown) => void) => {
      listeners.set(type, [...(listeners.get(type) ?? []), cb]);
    },
  });
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  const fireDocument = (type: string) => (listeners.get(type) ?? []).forEach((cb) => cb({}));
  return { ...w, t, sent, fireDocument };
}

test("an image still loading is busy until it has loaded, named by its URL", async () => {
  const image = { complete: false, src: "http://app.test/blobs/abc" };
  const p = withImages([image]);
  p.t.recheck();
  await tick();
  assert.deepEqual(p.sent, [{ type: "busy", reasons: ["image http://app.test/blobs/abc"] }]);
  image.complete = true;
  p.fireDocument("load");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("an image that fails to load is no longer busy", async () => {
  const image = { complete: false, src: "http://app.test/missing.png" };
  const p = withImages([image]);
  p.t.recheck();
  await tick();
  image.complete = true;
  p.fireDocument("error");
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a lazy image is not waited for where nothing says what is in view", async () => {
  const p = withImages([{ complete: false, src: "http://app.test/below.png", loading: "lazy" }]);
  p.t.recheck();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a lazy image is waited for while it is in view, or may be", async () => {
  const image = { complete: false, src: "http://app.test/a.png", loading: "lazy" };
  const w = fakeWindow();
  const seen = new Set<unknown>();
  let report: (entries: unknown[]) => void = () => {};
  class Observer {
    constructor(cb: typeof report) {
      report = cb;
    }
    observe(target: unknown) {
      seen.add(target);
    }
    unobserve(target: unknown) {
      seen.delete(target);
    }
  }
  Object.assign(w.win, { IntersectionObserver: Observer });
  Object.assign(w.win.document, { images: [image] });
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  const boundingClientRect = { width: 9, height: 9 };
  const now = async (isIntersecting?: boolean, width = 9) => {
    const intersectionRect = { width, height: 9 };
    if (isIntersecting === undefined) t.recheck();
    else report([{ target: image, isIntersecting, intersectionRect, boundingClientRect }]);
    await tick();
    return sent.at(-1)!.type;
  };
  assert.equal(await now(), "busy");
  assert.ok(seen.has(image));
  assert.equal(await now(false), "idle");
  assert.equal(await now(true), "busy");
  // It only touches the view.
  assert.equal(await now(true, 0), "idle");
  // It has no size until it loads.
  boundingClientRect.width = 0;
  assert.equal(await now(true, 0), "busy");
  image.complete = true;
  assert.equal(await now(), "idle");
  assert.equal(seen.size, 0);
});

test("an image that stops loading without an event is looked at again", async () => {
  // Removed from the document mid-load, its load fires where the document
  // cannot hear it.
  const images = [{ complete: false, src: "http://app.test/gone.png" }];
  const p = withImages(images);
  p.t.recheck();
  await tick();
  images.pop();
  p.runFrames();
  await tick();
  assert.deepEqual(p.sent.at(-1), { type: "idle", version: 1 });
});

test("a long image URL is cut short in its reason", async () => {
  const p = withImages([{ complete: false, src: `data:image/png;base64,${"A".repeat(5000)}` }]);
  p.t.recheck();
  await tick();
  const reason = (p.sent.at(-1) as { reasons: string[] }).reasons[0]!;
  assert.ok(reason.length < 200, reason.length.toString());
  assert.ok(reason.startsWith("image data:image/png;base64,AAA"));
});

test("a page hidden before its next frame looks again all the same", () => {
  const document = { hidden: false };
  const frames: Array<() => void> = [];
  const timers: Array<() => void> = [];
  const later = nextFrame(
    { document } as never,
    (cb) => frames.push(() => cb(0)),
    (cb) => timers.push(cb),
  );
  let ran = 0;
  later(() => ran++);
  timers.shift()!(); // Still shown: the frame is coming.
  assert.equal(ran, 0);
  document.hidden = true;
  timers.shift()!();
  assert.equal(ran, 1);
  frames.shift()!(); // Once the page is shown again.
  assert.equal(ran, 1);
  assert.equal(timers.length, 0);
});

test("a hidden page waits for no frame or animation of its own", async () => {
  const w = fakeWindow();
  const document = Object.assign(w.win.document, {
    hidden: false,
    getAnimations: () => [{ playState: "running", effect: null }],
  });
  const looks: Array<() => void> = [];
  w.win.setTimeout = (cb) => looks.push(cb);
  const { t } = tracker();
  installIdle(w.win as never, t);
  w.win.requestAnimationFrame(() => {});
  looks.splice(0).forEach((look) => look());
  assert.equal(t.idle, false);
  document.hidden = true;
  looks.splice(0).forEach((look) => look());
  assert.equal(t.idle, true);
});

/**
 * A page that has loaded, what imports its modules again, and what the
 * browser says to it of the scripts it fetched, in this order.
 */
function withCode(...fetched: string[]) {
  const w = fakeWindow();
  const entries = () =>
    fetched.map((name, at) => ({ name, startTime: at, initiatorType: "script" }));
  Object.assign(w.win, { performance: { getEntriesByType: entries } });
  let added: (changes: unknown[]) => void = () => {};
  const MutationObserver = class {
    constructor(tell: typeof added) {
      added = tell;
    }
    observe() {}
  };
  Object.assign(w.win, { MutationObserver });
  /** Adds an element to the page. */
  const add = (element: object) => added([{ addedNodes: [element], removedNodes: [] }]);
  const remove = (element: object) => added([{ addedNodes: [], removedNodes: [element] }]);
  const heard = new Map<string, (e: unknown) => void>();
  Object.assign(w.win.document, {
    addEventListener: (type: string, cb: (e: unknown) => void) => {
      const before = heard.get(type);
      heard.set(type, (e) => (before?.(e), cb(e)));
    },
  });
  const say = (type: string, target: object) => heard.get(type)!({ type, target });

  Object.assign(w.win.document, { readyState: "complete" });
  const { t, sent } = tracker();
  const imported: string[] = [];
  const runs = new Map<string, () => void>();
  const code = installIdle(w.win as never, t, (url) => {
    imported.push(url);
    return new Promise((run) => runs.set(url, () => run(null)));
  });
  const frames = async (n: number) => {
    for (; n > 0; n--) {
      w.runFrames();
      await tick();
    }
  };
  return { win: w.win, fire: w.fire, add, remove, say, fetched, sent, code, imported, runs, frames };
}

const QUIET = { type: "idle", version: 1 };

test("an import is busy from when the daemon tells of it, at once, until it has run", async () => {
  const p = withCode();
  await tick();
  p.code.started("http://app.test/page.js", true);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["import GET http://app.test/page.js"] });
  p.code.ended("http://app.test/page.js", true);
  await p.frames(RUN_FRAMES + 2);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  p.runs.get("http://app.test/page.js")!();
  await p.frames(1);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("a module is imported again only once all that was asked for has come", async () => {
  const p = withCode();
  p.code.started("/page.js", true);
  p.code.ended("/page.js", true);
  p.code.started("/part.js", false);
  await p.frames(10);
  assert.deepEqual(p.imported, []);
  p.code.ended("/part.js", true);
  await p.frames(RUN_FRAMES);
  assert.deepEqual(p.imported, ["/page.js"]);
});

test("nothing is imported again when something it may need has failed", async () => {
  const p = withCode();
  p.code.started("/page.js", true);
  p.code.started("/part.js", false);
  p.code.ended("/page.js", true);
  p.code.ended("/part.js", false);
  await p.frames(10);
  assert.deepEqual(p.imported, []);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("nothing is imported again before the daemon tells of all that was fetched", async () => {
  const p = withCode("/before.js", "/page.js#1", "/part.js#2");
  // What a page puts in its place is not asked.
  Object.assign(p.win, { performance: {} });
  p.code.started("/page.js#1", true);
  p.code.ended("/page.js#1", true);
  await p.frames(10);
  assert.deepEqual(p.imported, []);
  p.code.started("/part.js#2", false);
  p.code.ended("/part.js#2", false);
  await p.frames(10);
  assert.deepEqual(p.imported, []);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("what failed for one import and is fetched for the next is waited for again", async () => {
  const p = withCode("/one.js", "/part.js");
  for (const url of ["/one.js", "/part.js"]) p.code.started(url, url === "/one.js");
  p.code.ended("/one.js", true);
  p.code.ended("/part.js", false);
  await p.frames(10);
  p.fetched.push("/two.js", "/part.js");
  p.code.started("/two.js", true);
  p.code.ended("/two.js", true);
  await p.frames(10);
  assert.deepEqual(p.imported, []);
  p.code.started("/part.js", false);
  p.code.ended("/part.js", true);
  await p.frames(10);
  assert.deepEqual(p.imported, ["/two.js"]);
});

test("a script the daemon never tells of holds an import up only for a while", async () => {
  const p = withCode("/page.js", "/worker.js");
  p.code.started("/page.js", true);
  p.code.ended("/page.js", true);
  await p.frames(AWAIT_FRAMES + RUN_FRAMES);
  assert.deepEqual(p.imported, ["/page.js"]);
});

/** The link with which Vite's build preloads a chunk that it then imports. */
const viteLink = (href: string) => ({
  localName: "link",
  rel: "modulepreload",
  as: "script",
  crossOrigin: "anonymous",
  href,
});

test("a chunk that Vite's build preloads is imported again, as it imports it", async () => {
  const p = withCode();
  const link = viteLink("/page.js");
  p.add(link);
  p.code.started("/page.js", false);
  p.code.ended("/page.js", true);
  p.say("load", link);
  await p.frames(RUN_FRAMES + 2);
  assert.deepEqual(p.imported, ["/page.js"]);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  p.runs.get("/page.js")!();
  await p.frames(1);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("such a chunk is pending from when its link is added, however late the daemon says so", async () => {
  const p = withCode();
  const link = viteLink("/page.js");
  p.add(link);
  await p.frames(10);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["preload GET /page.js"] });
  // It has come, and the daemon has yet to say that it was asked for. The
  // browser may have no room left to list what it fetched.
  p.say("load", link);
  await p.frames(10);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  p.code.started("/page.js", false);
  await p.frames(10);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["import GET /page.js"] });
  p.code.ended("/page.js", true);
  await p.frames(RUN_FRAMES);
  assert.deepEqual(p.imported, ["/page.js"]);
  p.runs.get("/page.js")!();
  await p.frames(1);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("such a chunk is only an import once the daemon has told of it", async () => {
  // One whose answer waits for the clock must not hold the page up.
  const p = withCode();
  p.add(viteLink("/page.js"));
  await p.frames(2);
  p.code.started("/page.js", false);
  await p.frames(1);
  assert.deepEqual(p.sent.at(-1), { type: "busy", reasons: ["import GET /page.js"] });
});

test("a link for such a chunk is let go once it is there, taken out or silent", async () => {
  // The HTML named this one: nothing is asked for, so the daemon says nothing.
  const p = withCode("/entry.js");
  const there = viteLink("/entry.js");
  p.add(there);
  p.say("load", there);
  await p.frames(RUN_FRAMES + 2);
  assert.deepEqual(p.sent.at(-1), QUIET);
  const gone = viteLink("/gone.js");
  p.add(gone);
  await p.frames(2);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  p.remove(gone);
  await p.frames(RUN_FRAMES + 2);
  assert.deepEqual(p.sent.at(-1), QUIET);
  // Told of nothing by either.
  p.add(viteLink("/silent.js"));
  await p.frames(PRELOAD_FRAMES - 1);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  await p.frames(RUN_FRAMES + 3);
  assert.deepEqual(p.sent.at(-1), QUIET);
  // The daemon never says that this one was asked for.
  const untold = viteLink("/untold.js");
  p.add(untold);
  p.fetched.push("/untold.js");
  p.say("load", untold);
  await p.frames(AWAIT_FRAMES - 1);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  await p.frames(RUN_FRAMES + 3);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("such a chunk waits for the style sheets added with it, as Vite does", async () => {
  for (const ends of ["load", "error", "removed"]) {
    const p = withCode();
    const sheet = { ...viteLink("/page.css"), rel: "stylesheet", as: "" };
    const link = viteLink("/page.js");
    p.add(link);
    p.add(sheet);
    p.code.started("/page.js", false);
    p.code.ended("/page.js", true);
    p.say("load", link);
    // It can wait for more sheets, that the daemon does not tell of.
    await p.frames(AWAIT_FRAMES * 2);
    assert.deepEqual(p.imported, []);
    assert.notDeepEqual(p.sent.at(-1), QUIET);
    if (ends === "removed") p.remove(sheet);
    else p.say(ends, sheet);
    await p.frames(RUN_FRAMES + 2);
    // Without its sheet the page never imports it.
    assert.deepEqual(p.imported, ends === "load" ? ["/page.js"] : [], ends);
    await p.frames(RUN_FRAMES + 2);
    if (ends !== "load") assert.deepEqual(p.sent.at(-1), QUIET, ends);
  }
});

test("a chunk of the first page, whose link is there before the load event, is waited for once", async () => {
  for (const heard of [true, false]) {
    const p = withCode();
    const document = p.win.document as object;
    const link = viteLink("/page.js");
    const all = (names: string) => (/link/.test(names) ? [link] : []);
    Object.assign(document, { querySelectorAll: all });
    p.add(link);
    if (heard) p.code.started("/page.js", false);
    p.fire("load", { target: document });
    await p.frames(2);
    assert.notDeepEqual(p.sent.at(-1), QUIET);
    if (!heard) p.code.started("/page.js", false);
    p.say("load", link);
    p.code.ended("/page.js", true);
    await p.frames(AWAIT_FRAMES + RUN_FRAMES);
    assert.deepEqual(p.imported, ["/page.js"]);
    p.runs.get("/page.js")!();
    await p.frames(2);
    assert.deepEqual(p.sent.at(-1), QUIET, `heard before the load event: ${heard}`);
  }
});

test("what the HTML preloads is waited for once the page has loaded", async () => {
  const link = (more: object = {}) => ({
    localName: "link",
    rel: "modulepreload",
    href: "/page.js",
    ...more,
  });
  const page = async (links: object[]) => {
    const p = withCode();
    const document = p.win.document as object;
    Object.assign(document, { querySelectorAll: () => links });
    Object.assign(p.win, { matchMedia: (query: string) => ({ matches: query !== "print" }) });
    await p.frames(2);
    return { ...p, load: () => p.fire("load", { target: document }) };
  };
  for (const ends of ["load", "error", "removed", undefined]) {
    const [late, there] = [link(), link()];
    const p = await page([late, there, link({ media: "print" }), link({ type: "text/x" })]);
    p.say("load", there);
    p.load();
    await p.frames(AWAIT_FRAMES);
    const busy = { type: "busy", reasons: ["preload GET /page.js"] };
    assert.deepEqual(p.sent.at(-1), busy);
    if (ends === "removed") p.remove(late);
    else if (ends) p.say(ends, late);
    else await p.frames(PRELOAD_FRAMES);
    await p.frames(2);
    assert.deepEqual(p.sent.at(-1), QUIET, ends);
  }
  const p = await page([]);
  p.load();
  await p.frames(2);
  assert.notEqual(p.sent.at(-1)?.type, "busy");
});

test("a module that a page only preloads is not imported", async () => {
  const p = withCode();
  p.add({ ...viteLink("/next.js"), as: "", crossOrigin: null });
  p.code.started("/next.js", false);
  p.code.ended("/next.js", true);
  await p.frames(AWAIT_FRAMES);
  assert.deepEqual(p.imported, []);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

test("one that failed does not end the wait for the others", async () => {
  const p = withCode();
  p.code.started("/gone.js", true);
  p.code.started("/page.js", true);
  p.code.ended("/gone.js", false);
  await p.frames(AWAIT_FRAMES * 2);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
});

test("code that awaits what never comes is let go", async () => {
  const p = withCode();
  p.code.started("/page.js", true);
  p.code.ended("/page.js", true);
  await p.frames(AWAIT_FRAMES - 1);
  assert.notDeepEqual(p.sent.at(-1), QUIET);
  await p.frames(RUN_FRAMES + 3);
  assert.deepEqual(p.sent.at(-1), QUIET);
});

/** A window whose MessageChannels deliver when told to. */
function withChannels() {
  const queue: Array<() => void> = [];
  class Port {
    peer!: Port;
    onmessage: ((e: unknown) => void) | null = null;
    #started = false;
    readonly #listeners: Array<(e: unknown) => void> = [];
    addEventListener(_type: string, cb: (e: unknown) => void): void {
      this.#listeners.push(cb);
    }
    start(): void {
      this.#started = true;
    }
    close(): void {}
    postMessage(data: unknown): void {
      queue.push(() => this.peer.#receive({ data }));
    }
    #receive(e: unknown): void {
      if (!this.#started && !this.onmessage) return;
      for (const cb of [...this.#listeners, ...(this.onmessage ? [this.onmessage] : [])]) cb(e);
    }
  }
  class Channel {
    port1 = new Port();
    port2 = new Port();
    constructor() {
      this.port1.peer = this.port2;
      this.port2.peer = this.port1;
    }
  }
  const w = fakeWindow();
  w.win["MessageChannel"] = Channel;
  const looks: Array<() => void> = [];
  const { setTimeout } = w.win;
  w.win.setTimeout = (cb, ms) => {
    if (ms === TASK_CHECK_MS) looks.push(cb);
    return setTimeout(cb, ms);
  };
  const listening: string[] = [];
  const { addEventListener } = w.win;
  w.win.addEventListener = (type, cb) => {
    listening.push(type);
    addEventListener(type, cb);
  };
  const { t, sent } = tracker();
  installIdle(w.win as never, t);
  const settle = async (state: () => string) => {
    await tick();
    return state();
  };
  return {
    fire: w.fire,
    listening,
    Channel: w.win["MessageChannel"] as typeof Channel,
    Native: Channel,
    /** Delivers this many messages, or all there are: the probe's own count. */
    deliver: async (count = Infinity) => {
      for (let i = 0; i < count && queue.length > 0; i++) queue.shift()!();
      await tick();
    },
    /** Loses what is on its way, as a port that was sent away does. */
    lose: () => queue.splice(0),
    look: async () => {
      looks.splice(0).forEach((cb) => cb());
      await tick();
    },
    /** What the page is waiting for, as last reported. */
    state: () =>
      settle(() => {
        const last = sent.at(-1);
        return last?.type === "busy" ? last.reasons.join() : "idle";
      }),
    sent,
  };
}

test("a task a page posts itself on a MessageChannel is busy until it has run and posted no other", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  let more = 2;
  // As React's scheduler does: each task posts the next while work is left.
  port1.onmessage = () => {
    if (--more > 0) port2.postMessage(null);
  };
  port2.postMessage(null);
  assert.equal(await p.state(), "task");
  await p.deliver(1);
  assert.equal(p.sent.length, 1, "the first task posted a second");
  await p.deliver();
  assert.deepEqual(p.sent, [
    { type: "busy", reasons: ["task"] },
    { type: "idle", version: 1 },
  ]);
});

test("a port that was started is waited for as one with a handler is", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  port1.addEventListener("message", () => {});
  port1.start();
  port2.postMessage(null);
  assert.equal(await p.state(), "task");
  await p.deliver();
  assert.equal(await p.state(), "idle");
});

test("a port that nothing here listens to, as one sent to a worker, is not waited for", async () => {
  const p = withChannels();
  const { port2 } = new p.Channel();
  port2.postMessage("to a worker");
  await p.state();
  assert.ok(!p.sent.some((m) => m.type === "busy"));
});

test("closing either port ends the wait", async () => {
  for (const port of ["port1", "port2"] as const) {
    const p = withChannels();
    const channel = new p.Channel();
    channel.port1.onmessage = () => {};
    channel.port2.postMessage(null);
    assert.equal(await p.state(), "task");
    channel[port].close();
    assert.equal(await p.state(), "idle", port);
  }
});

test("messages that do not arrive are let go at the second look, until one does", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  port1.onmessage = () => {};
  port2.postMessage(null);
  p.lose();
  await p.look();
  assert.equal(await p.state(), "task");
  await p.look();
  assert.equal(await p.state(), "idle");
  port2.postMessage(null);
  assert.equal(await p.state(), "idle");
  await p.deliver();
  port2.postMessage(null);
  assert.equal(await p.state(), "task");
});

test("tasks that go on and on are background work until they fall quiet", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  let more = true;
  port1.onmessage = () => {
    if (more) port2.postMessage(null);
  };
  port2.postMessage(null);
  // After each message the probe posts a task of its own, to look again.
  await p.deliver(2 * TASK_HOPS + 1);
  assert.equal(await p.state(), "idle");
  await p.deliver(10);
  assert.equal(await p.state(), "idle");
  more = false;
  await p.deliver();
  port2.postMessage(null);
  assert.equal(await p.state(), "task");
});

test("a new channel for each task makes no difference to when they are background work", async () => {
  const p = withChannels();
  const again = () => {
    const { port1, port2 } = new p.Channel();
    port1.onmessage = again;
    port2.postMessage(null);
  };
  again();
  assert.equal(await p.state(), "task");
  await p.deliver(2 * TASK_HOPS + 1);
  assert.equal(await p.state(), "idle");
});

test("slow tasks that go on and on are background work after a few looks", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  port1.onmessage = () => port2.postMessage(null);
  port2.postMessage(null);
  for (let i = 0; i < TASK_CHECKS; i++) {
    assert.equal(await p.state(), "task");
    await p.deliver(2);
    await p.look();
  }
  assert.equal(await p.state(), "idle");
});

test("many messages posted at once are waited for to the last", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  port1.onmessage = () => {};
  const many = 2 * TASK_HOPS;
  for (let i = 0; i < many; i++) port2.postMessage(null);
  await p.deliver(many - 1);
  assert.equal(await p.state(), "task");
  await p.deliver();
  assert.equal(await p.state(), "idle");
});

test("a page shown again from the back-forward cache waits only for what it posts from then on", async () => {
  const p = withChannels();
  const { port1, port2 } = new p.Channel();
  port1.onmessage = () => {};
  port2.postMessage("before");
  p.fire("pageshow", { persisted: true });
  assert.equal(await p.state(), "idle");
  // A browser that kept the old message delivers it after all.
  port2.postMessage("after");
  assert.equal(await p.state(), "task");
  await p.deliver();
  assert.equal(await p.state(), "idle");
});

test("a channel leaves nothing behind on the window, and looks like the page's own", () => {
  const p = withChannels();
  const before = p.listening.length;
  const channel = new p.Channel();
  assert.equal(p.listening.length, before);
  assert.ok(channel instanceof p.Channel);
  assert.ok(channel instanceof p.Native);
  assert.ok(!Object.keys(channel.port1).includes("postMessage"));
  assert.equal(channel.port1.postMessage.name, "postMessage");
});

test("the clock probe's tasks are not the page's, whichever probe came first", async () => {
  const p = withChannels();
  const win = { MessageChannel: p.Channel, __spulProbe: { handlers: {}, MessageChannel: p.Native } };
  let ran = false;
  taskQueue(win as never)(() => (ran = true));
  await p.state();
  assert.ok(!p.sent.some((m) => m.type === "busy"));
  await p.deliver();
  assert.ok(ran);
});

test("a page that observes what is in view waits for the reports of a frame", () => {
  const observers: Array<{ report: () => void; of: unknown[] }> = [];
  class Observer {
    #own: { report: () => void; of: unknown[] };
    constructor(report: () => void) {
      this.#own = { report, of: [] };
      observers.push(this.#own);
    }
    observe(element: unknown) {
      this.#own.of.push(element);
    }
    disconnect() {
      this.#own.of = [];
    }
  }
  const root = {};
  const timers: Array<() => void> = [];
  const win = { IntersectionObserver: Observer, document: { documentElement: root } };
  const observed = viewReports(win as never, (cb) => timers.push(cb), () => told++);
  let [told, begun] = [0, 0];
  const see = (then: () => void) => observed(then, () => begun++);
  const ran: string[] = [];

  // Nothing is observed yet, so there is nothing to wait for.
  see(() => ran.push("unused"));
  assert.deepEqual([ran.splice(0), observers.length], [["unused"], 0]);

  const link = {};
  new Observer(() => {}).observe(link);
  assert.deepEqual([observers[0]!.of, told], [[link], 1]);
  see(() => ran.push("seen"));
  assert.equal(ran.length, 0);
  assert.deepEqual(observers[1]!.of, [root]);
  observers[1]!.report();
  assert.deepEqual([ran.splice(0), observers[1]!.of], [["seen"], []]);
  timers.splice(0).forEach((cb) => cb());
  assert.equal(ran.length, 0);

  // One that is never told anything, and a page that is hidden.
  see(() => ran.push("never"));
  assert.equal(ran.length, 0);
  timers.splice(0).forEach((cb) => cb());
  assert.deepEqual([ran.splice(0), observers[2]!.of], [["never"], []]);
  Object.assign(win.document, { hidden: true });
  see(() => ran.push("hidden"));
  assert.deepEqual([ran, observers.length], [["hidden"], 3]);
  assert.equal(begun, 2);
});

test("a check asks what is in view in its own frame, not before", async (t) => {
  const w = fakeWindow();
  const asked: Array<() => void> = [];
  class Observer {
    #report: () => void;
    constructor(report: () => void) {
      this.#report = report;
    }
    observe() {
      asked.push(this.#report);
    }
    disconnect() {}
  }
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
  Object.assign(w.win, { IntersectionObserver: Observer });
  Object.assign(w.win.document, { documentElement: {}, readyState: "complete" });
  const sent: IdleMessage[] = [];
  startIdle(w.win as never, (m) => sent.push(m), () => 1);
  // The page's first link is there only after the check was asked for.
  new Observer(() => {}).observe();
  w.runFrames();
  await tick();
  assert.equal(asked.length, 2);
  assert.notEqual(sent.at(-1)?.type, "idle");
  asked[1]!();
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(sent.at(-1)?.type, "idle");
});

test("what changes after the frame of a check has a frame of its own before idle", () => {
  const checks: Array<{ look: () => void; begins: () => void }> = [];
  const sent: IdleMessage[] = [];
  const t = new IdleTracker(
    (m) => sent.push(m),
    () => 1,
    (look, begins) => checks.push({ look, begins }),
  );
  const next = () => checks.shift()!;
  t.input();
  const pressed = t.begin("pointer pressed");
  const check = next();
  check.begins();
  // Released, and clicked, between the frame and the look after it.
  pressed();
  check.look();
  assert.equal(sent.length, 1);
  // Before a frame is soon enough, and what is pending is said at once.
  t.recheck();
  const second = next();
  second.begins();
  second.look();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
  t.recheck();
  const third = next();
  third.begins();
  t.begin("fetch");
  third.look();
  assert.deepEqual(sent.at(-1), { type: "busy", reasons: ["fetch"] });
  assert.equal(checks.length, 0);
});

test("a page that observes again at each report is idle all the same", () => {
  const checks: Array<() => void> = [];
  const sent: IdleMessage[] = [];
  const t: IdleTracker = new IdleTracker(
    (m) => sent.push(m),
    () => 1,
    (look, begins) => checks.push(() => (begins(), t.observes(), look())),
  );
  t.input();
  for (let i = 0; i < LATE_CHECKS; i++) checks.shift()!();
  assert.equal(sent.length, 1);
  checks.shift()!();
  assert.deepEqual([sent.at(-1), checks.length], [{ type: "idle", version: 1 }, 0]);
});

test("a check whose frame begins nothing waits for no other", () => {
  const checks: Array<() => void> = [];
  const sent: IdleMessage[] = [];
  const t = new IdleTracker((m) => sent.push(m), () => 1, (look) => checks.push(look));
  t.input();
  const render = t.begin("render");
  render();
  checks.shift()!();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
  // The first thing the page ever observes, after the frame.
  t.input();
  t.observes();
  checks.shift()!();
  assert.equal(sent.at(-1)!.type, "busy");
  checks.shift()!();
  assert.deepEqual(sent.at(-1), { type: "idle", version: 1 });
});

const OPENING = { type: "busy", reasons: ["tab"] };

/** Whether what this does keeps the page busy with a tab. */
async function opens(act: (p: ReturnType<typeof navigable>) => void, p = navigable()): Promise<boolean> {
  await tick();
  p.sent.length = 0;
  act(p);
  // What was done has been handled.
  p.after(0);
  await tick();
  return p.sent.some((m) => m.type === "busy" && m.reasons.includes("tab"));
}

test("a page that opens a tab is busy until the daemon knows of it", async () => {
  const p = navigable();
  p.click({ target: "_blank" });
  await tick();
  assert.deepEqual(p.sent.at(-1), OPENING);
  (p.win as unknown as { __spulProbe: { handlers: Record<string, (c: unknown) => unknown> } }).__spulProbe.handlers[
    "tab.opened"
  ]!({ type: "tab.opened" });
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("a tab that never opens is not waited for for ever", async () => {
  const p = navigable();
  p.click({ target: "_blank" });
  await tick();
  p.after(OPENING_MS);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("only what may open a tab waits for one", async () => {
  const submit = (more: object) => (p: ReturnType<typeof navigable>) =>
    p.fire("submit", { defaultPrevented: false, target: { target: "" }, submitter: null, ...more });
  assert.equal(await opens((p) => p.click({ target: "help" })), true);
  assert.equal(await opens((p) => p.click()), false);
  assert.equal(await opens((p) => p.click({ target: "_top" })), false);
  assert.equal(await opens(submit({ target: { target: "_blank" } })), true);
  assert.equal(await opens(submit({ submitter: { getAttribute: () => "_blank" } })), true);
  assert.equal(await opens(submit({})), false);
});

test("a link that the app takes over opens no tab", async () => {
  const p = navigable();
  p.click({ target: "_blank", defaultPrevented: true });
  await tick();
  assert.deepEqual(p.sent.at(-1), OPENING);
  p.after(0);
  await tick();
  assert.deepEqual(p.sent.at(-1), IDLE);
});

test("window.open is waited for if it opens a tab", async () => {
  const opened = (answer: (self: object) => unknown, ...args: unknown[]) => {
    const tab: Record<string, unknown> = {};
    tab["parent"] = tab;
    const w = fakeWindow();
    w.win.open = () => answer(tab);
    const { t, sent } = tracker();
    installIdle(w.win as never, t);
    (w.win.open as (...args: unknown[]) => unknown)(...args);
    return { w, sent };
  };
  const busy = async (p: ReturnType<typeof opened>) => {
    await tick();
    return p.sent.some((m) => m.type === "busy" && m.reasons.includes("tab"));
  };
  assert.equal(await busy(opened((tab) => tab)), true);
  assert.equal(await busy(opened(() => null)), false, "refused");
  assert.equal(await busy(opened(() => null, "/x", "_blank", "noopener")), true);
  assert.equal(await busy(opened(() => ({ parent: {} }))), false, "a frame");
});

test("a tab that keeps its window as its first page comes still settles", async () => {
  for (const heard of ["DOMContentLoaded", "load"]) {
    const w = fakeWindow();
    const lost: Array<() => void> = [];
    const checks: Array<() => void> = [];
    const sent: IdleMessage[] = [];
    const t = new IdleTracker((m) => sent.push(m), () => 1, (cb) => checks.push(cb));
    installIdle(w.win as never, t);
    t.input();
    // The blank page goes, with the frame that the check waits for.
    lost.push(...checks.splice(0));
    w.win.document = { getAnimations: () => [] };
    w.fire(heard);
    for (const check of checks.splice(0)) check();
    assert.equal(lost.length, 1);
    assert.deepEqual(sent.at(-1), { type: "idle", version: 1 }, heard);
  }
});

test("a page that comes into a window whose blank page was checked is waited for as it hydrates", async () => {
  const checks: Array<() => string[]> = [];
  let next = () => {};
  const page = (nuxt: object | null) => ({
    readyState: "complete",
    getElementById: (id: string) => (id === "__NUXT_DATA__" ? nuxt : null),
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  const win = { document: page(null), addEventListener: () => {} };
  trackHydration(win as never, {
    pending: () => false,
    addCheck: (check) => checks.push(check),
    recheck: () => {},
    later: () => {},
    warn: () => {},
    unknown: () => {},
    onNextPage: (then) => (next = then),
  });
  assert.deepEqual(checks[0]!(), []);
  win.document = page({ dataset: { ssr: "true" } });
  next();
  assert.deepEqual(checks[0]!(), ["hydration"]);
});
