import assert from "node:assert/strict";
import { test } from "node:test";
import { trackWorkers, WORKER_LIMIT_MS, WORKER_LOOK_MS, WORKER_SILENCE_MS } from "../src/workers.ts";

/** A page with workers that say what the test has them say. */
function page(observes = false) {
  class Port extends EventTarget {
    posted: unknown[] = [];
    postMessage(data: unknown) {
      if (typeof data === "function") throw new Error("cannot be cloned");
      this.posted.push(data);
    }
    says() {
      this.dispatchEvent(new Event("message"));
    }
  }
  class FakeWorker extends Port {
    readonly url: string;
    constructor(url: string) {
      super();
      this.url = url;
    }
    terminate() {}
  }
  class FakeShared extends EventTarget {
    #port = new Port();
    get port() {
      return this.#port;
    }
  }
  const loads: Array<(names: string[]) => void> = [];
  class Observer {
    constructor(heard: (list: { getEntries: () => Array<{ name: string }> }) => void) {
      loads.push((names) => heard({ getEntries: () => names.map((name) => ({ name })) }));
    }
    observe() {}
  }
  const win = {
    Worker: FakeWorker,
    SharedWorker: FakeShared,
    MessagePort: Port,
    PerformanceObserver: (observes ? Observer : undefined) as unknown,
    document: { baseURI: "http://app.test/docs/" },
  };
  const busy: string[] = [];
  const tasks: Array<() => void> = [];
  let now = 0;
  let inputs = 0;
  let asides = 0;
  const timers: Array<{ at: number; cb: () => void }> = [];
  trackWorkers(win, {
    begin: (reason) => {
      busy.push(reason);
      return () => busy.splice(busy.indexOf(reason), 1);
    },
    inputs: () => inputs,
    aside: () => asides++,
    task: (then) => tasks.push(then),
    setTimeout: (cb, ms) => timers.push({ at: now + ms, cb }),
  });
  return {
    win,
    busy,
    load: (...names: string[]) => loads.forEach((tell) => tell(names)),
    runTasks: () => tasks.splice(0).forEach((then) => then()),
    input: () => inputs++,
    asides: () => asides,
    timers,
    pass: (ms: number) => {
      for (const until = now + ms; now < until; ) {
        now += Math.min(WORKER_LOOK_MS, until - now);
        timers.splice(0).forEach((t) => (t.at <= now ? t.cb() : timers.push(t)));
      }
    },
  };
}

test("a page is busy until a worker has answered each thing it was asked", () => {
  const p = page();
  const w = new p.win.Worker("/search.js");
  assert.deepEqual(p.busy, []);
  w.postMessage(1);
  w.postMessage(2);
  assert.deepEqual([p.busy, w.posted], [["worker /search.js"], [1, 2]]);
  w.says();
  p.runTasks();
  assert.equal(p.busy.length, 1);
  w.says();
  // The page's handler asks for more before the task ends.
  w.postMessage(3);
  p.runTasks();
  assert.equal(p.busy.length, 1);
  w.says();
  p.runTasks();
  assert.deepEqual(p.busy, []);
});

test("a shared worker is asked through its port", () => {
  const p = page();
  const { port } = new p.win.SharedWorker();
  port.postMessage(1);
  assert.equal(p.busy.length, 1);
  port.says();
  p.runTasks();
  assert.deepEqual(p.busy, []);
  // Another port is no worker's.
  new p.win.MessagePort().postMessage(1);
  assert.deepEqual(p.busy, []);
});

test("a worker that says nothing is waited for once, until it speaks", () => {
  const p = page();
  const w = new p.win.Worker("/log.js");
  w.postMessage(1);
  p.pass(WORKER_SILENCE_MS - 1);
  assert.equal(p.busy.length, 1);
  p.pass(1);
  assert.deepEqual(p.busy, []);
  w.postMessage(2);
  assert.deepEqual(p.busy, []);
  w.says();
  w.postMessage(3);
  assert.equal(p.busy.length, 1);
});

for (const [how, between] of [
  ["in its handler", 0],
  ["from a timer", 100],
] as const) {
  test(`a page that goes on asking a worker, ${how}, is not waited for until it stops`, () => {
    const p = page();
    const w = new p.win.Worker("/game.js");
    let busy = 0;
    const goOn = (ms: number) => {
      busy = 0;
      for (let at = 0; at < ms; at += 100 + between) {
        w.postMessage(at);
        p.pass(100);
        if (p.busy.length > 0) busy++;
        w.says();
        if (between > 0) p.runTasks();
        p.pass(between);
      }
    };
    goOn(WORKER_LIMIT_MS - WORKER_LOOK_MS);
    assert.ok(busy > 0);
    goOn(WORKER_LOOK_MS);
    goOn(5000);
    assert.equal(busy, 0);
    assert.equal(p.timers.length, 1);
    // What an input asks for is waited for.
    p.input();
    goOn(1000);
    assert.ok(busy > 0);
    goOn(WORKER_LIMIT_MS);
    p.pass(WORKER_SILENCE_MS);
    assert.equal(p.timers.length, 0);
    w.postMessage(1);
    assert.equal(p.busy.length, 1);
  });
}

test("a page's own kind of worker is made as it would be", () => {
  const p = page();
  class Mine extends p.win.Worker {
    #heard: string[] = [];
    override addEventListener(type: string, cb: () => void) {
      this.#heard.push(type);
      super.addEventListener(type, cb);
    }
    get port() {
      return this.#heard;
    }
  }
  const w = new Mine("/a.js");
  assert.deepEqual(w.port, []);
  w.postMessage(1);
  assert.equal(p.busy.length, 1);
  w.says();
  p.runTasks();
  assert.deepEqual(p.busy, []);
});

test("a worker that is stopped or fails to load answers nothing more", () => {
  const p = page();
  const stopped = new p.win.Worker("/a.js");
  stopped.postMessage(1);
  stopped.terminate();
  assert.deepEqual(p.busy, []);
  stopped.postMessage(2);
  assert.deepEqual(p.busy, []);
  const missing = new p.win.Worker("/b.js");
  missing.postMessage(1);
  missing.dispatchEvent(new Event("error"));
  assert.deepEqual(p.busy, []);
});

test("a handler that fails in the worker is its answer to one message", () => {
  const p = page();
  const w = new p.win.Worker("/a.js");
  w.postMessage(1);
  w.postMessage(2);
  const error = Object.assign(new Event("error"), { message: "no" });
  w.dispatchEvent(error);
  p.runTasks();
  assert.equal(p.busy.length, 1);
  w.dispatchEvent(error);
  p.runTasks();
  assert.deepEqual(p.busy, []);
});

test("a message that cannot be sent asks nothing", () => {
  const p = page();
  const w = new p.win.Worker("/a.js");
  assert.throws(() => w.postMessage(() => {}));
  assert.deepEqual(p.busy, []);
});

test("a worker has its silence from when its script has loaded", () => {
  const p = page(true);
  // The page's own does not count.
  p.win.PerformanceObserver = () => {};
  const w = new p.win.Worker("search.js#one");
  w.postMessage(1);
  p.pass(WORKER_SILENCE_MS + WORKER_LOOK_MS);
  assert.equal(p.busy.length, 1);
  p.load("http://app.test/other.js", "http://app.test/docs/search.js");
  p.pass(WORKER_SILENCE_MS - WORKER_LOOK_MS);
  assert.equal(p.busy.length, 1);
  p.pass(WORKER_LOOK_MS);
  assert.deepEqual(p.busy, []);
  // Nothing tells when one that the page made itself has loaded.
  new p.win.Worker("blob:http://app.test/1").postMessage(1);
  p.pass(WORKER_SILENCE_MS);
  assert.deepEqual(p.busy, []);
});

test("a worker whose script is never said to load is waited for once, for as long as any", () => {
  const p = page(true);
  const w = new p.win.Worker("/never.js");
  w.postMessage(1);
  p.pass(WORKER_LIMIT_MS - WORKER_LOOK_MS);
  assert.equal(p.busy.length, 1);
  p.pass(WORKER_LOOK_MS);
  assert.deepEqual([p.busy, p.timers], [[], []]);
  p.input();
  w.postMessage(2);
  assert.deepEqual(p.busy, []);
});

test("a browser that cannot tell what loads makes workers all the same", () => {
  class Broken {
    observe() {
      throw new Error("not here");
    }
  }
  const p = page(true);
  p.win.PerformanceObserver = Broken;
  trackWorkers(p.win, { begin: () => () => {}, inputs: () => 0, aside: () => {}, task: () => {}, setTimeout: () => 0 });
  new p.win.Worker("/search.js").postMessage(1);
});

test("what a page starts as it hears a worker is set aside once the two go on for too long", () => {
  const p = page();
  const w = new p.win.Worker("/poll.js");
  const talk = (ms: number) => {
    for (let at = 0; at < ms; at += WORKER_LOOK_MS) {
      w.postMessage(1);
      w.says();
      p.runTasks();
      p.pass(WORKER_LOOK_MS);
    }
  };
  talk(WORKER_LIMIT_MS);
  assert.equal(p.asides(), 0);
  talk(WORKER_LOOK_MS);
  assert.equal(p.asides(), 1);
  // It may be for the input that the page starts something as it hears this.
  w.postMessage(1);
  p.input();
  w.says();
  assert.equal(p.asides(), 1);
});

test("a page is let go of long before Spul gives up on it, after ten seconds", () => {
  assert.ok(WORKER_SILENCE_MS + WORKER_LIMIT_MS <= 7000);
});
