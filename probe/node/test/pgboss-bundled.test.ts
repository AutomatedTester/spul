import { AsyncLocalStorage } from "node:async_hooks";
import { EventEmitter } from "node:events";
import test from "node:test";
import assert from "node:assert/strict";
import { findPgBoss } from "../src/pgboss-bundled.ts";
import { natives, whose } from "../src/clock.ts";
import type { BossProbe } from "../src/pgboss.ts";

const probe = { trace: new AsyncLocalStorage(), asking: new AsyncLocalStorage(), own: natives() } as unknown as BossProbe;
const none = async () => {};
const methods = ["createJob", "insert", "upsert", "update", "work", "addWorker", "fetch", "complete", "fail", "cancel", "deleteJob", "resume", "retry", "deleteQueuedJobs", "deleteAllJobs", "deleteQueue"];

/** What pg-boss's `Manager` looks like. */
function manager(some = methods) {
  class M extends EventEmitter {}
  for (const name of some) Object.defineProperty(M.prototype, name, { value: none, writable: true, configurable: true });
  return M as unknown as new () => EventEmitter & { work: (...args: unknown[]) => unknown; config?: object };
}

/** The warnings while `fn` runs. */
async function warnings(fn: () => unknown): Promise<string[]> {
  const said: string[] = [];
  const hear = (warning: Error) => said.push(warning.message);
  process.on("warning", hear);
  await fn();
  await new Promise((resolve) => setImmediate(resolve));
  process.off("warning", hear);
  return said;
}

test.before(() => findPgBoss(probe, new WeakSet()));

test("a pg-boss from before it had a clock is left as it is, with one warning", async () => {
  const Manager = manager();
  const said = await warnings(async () => {
    const it = Object.assign(new Manager(), { config: { schema: "pgboss" } });
    await it.work("receipt", none);
    await it.work("receipt", none);
  });
  assert.deepEqual(said, ["the Spul service probe could not instrument pg-boss: this version is too old"]);
});

test("one without what is needed is left as it is, with a warning", async () => {
  const Manager = manager(methods.filter((name) => name !== "addWorker"));
  const said = await warnings(() => void new Manager());
  assert.deepEqual(said, ["the Spul service probe could not instrument pg-boss: Error: this version has no addWorker"]);
  assert.deepEqual(await warnings(() => void new Manager()), []);
});

test("what pg-boss's own connection sets a timer for, when one of its timers runs, is on real time", async () => {
  class Db extends EventEmitter {
    clock = {
      now: () => Date.now(),
      setTimeout: (fn: () => void, ms: number) => setTimeout(fn, ms),
      clearTimeout: (handle: NodeJS.Timeout) => clearTimeout(handle),
      setInterval: (fn: () => void, ms: number) => setInterval(fn, ms),
      clearInterval: (handle: NodeJS.Timeout) => clearInterval(handle),
    };
    async executeSql() {}
    async listen() {}
    async withTransaction() {}
  }
  class Boss extends manager([...methods, "schedule"]) {
    db: Db;
    constructor() {
      super();
      this.db = new Db();
    }
  }
  const { db } = new Boss();
  await new Promise((resolve) => setImmediate(resolve));
  // As it asks whether the connection is alive, and limits how long that may take.
  const limit = () => whose();
  assert.equal(await new Promise((resolve) => db.clock.setTimeout(() => resolve(limit()), 1)), "runtime");
  assert.equal(limit(), "service");
});

test("an emitter of the service's own is made as ever, whatever its class does when asked", async () => {
  class Till extends EventEmitter {
    get insert(): never {
      throw new Error("closed");
    }
    get start(): never {
      throw new Error("closed");
    }
  }
  assert.deepEqual(await warnings(() => assert.equal(new Till().listenerCount("open"), 0)), []);
  // A stream that is not made with `new`, and an emitter with no class.
  assert.deepEqual(await warnings(() => EventEmitter.call(Object.create(null) as EventEmitter)), []);
});
