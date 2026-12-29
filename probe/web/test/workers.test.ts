import assert from "node:assert/strict";
import { test } from "node:test";
import { trackWorkers, WORKER_LIMIT_MS, WORKER_SILENCE_MS } from "../src/workers.ts";

/** A page with workers that say what the test has them say. */
function page() {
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
    port = new Port();
  }
  const win = { Worker: FakeWorker, SharedWorker: FakeShared, MessagePort: Port };
  const busy: string[] = [];
  const tasks: Array<() => void> = [];
  let now = 0;
  const timers: Array<{ at: number; cb: () => void }> = [];
  trackWorkers(win, {
    begin: (reason) => {
      busy.push(reason);
      return () => busy.splice(busy.indexOf(reason), 1);
    },
    task: (then) => tasks.push(then),
    setTimeout: (cb, ms) => timers.push({ at: now + ms, cb }),
  });
  return {
    win,
    busy,
    runTasks: () => tasks.splice(0).forEach((then) => then()),
    pass: (ms: number) => {
      now += ms;
      timers.splice(0).forEach((t) => (t.at <= now ? t.cb() : timers.push(t)));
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

test("a page and a worker that go on and on are background work until they fall quiet", () => {
  const p = page();
  const w = new p.win.Worker("/game.js");
  w.postMessage(0);
  const goOn = (ms: number) => {
    for (let at = 0; at < ms; at += 500) {
      p.pass(500);
      w.says();
      w.postMessage(at);
      p.runTasks();
    }
  };
  goOn(WORKER_LIMIT_MS - 500);
  assert.equal(p.busy.length, 1);
  goOn(5000);
  assert.deepEqual(p.busy, []);
  p.pass(WORKER_SILENCE_MS);
  w.postMessage(1);
  assert.equal(p.busy.length, 1);
});

test("a worker that is stopped or fails to load answers nothing more", () => {
  const p = page();
  const stopped = new p.win.Worker("/a.js");
  stopped.postMessage(1);
  stopped.terminate();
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
