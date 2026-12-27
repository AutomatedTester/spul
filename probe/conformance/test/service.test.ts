// What the suite itself starts has to end with it: a service may have started
// processes of its own, and one of those can outlive it (BullMQ's for a job
// does, and spins).

import { test, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { node } from "../src/probes.ts";
import { Service } from "../src/service.ts";

test("stopping a service ends what it started too", { timeout: 20_000 }, async (t) => {
  const server = createServer().listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const { port } = server.address() as AddressInfo;

  // Its child does nothing but hold a connection to this test.
  const child = `require("node:net").connect(${port}, "127.0.0.1").on("error", () => {})`;
  const service = `
    require("node:child_process").spawn(process.execPath, ["-e", ${JSON.stringify(child)}], { stdio: "ignore" });
    console.log("listening 1");
    setInterval(() => {}, 1000);`;
  const connected = once(server, "connection") as Promise<[Socket]>;
  const started = await Service.start(t, { ...node, start: [process.execPath, "-e", service] }, {}, { probe: false });
  const [held] = await connected;
  t.after(() => held.destroy());
  // Windows resets the connection of a process that is ended.
  held.on("error", () => {}).resume();

  const closed = new Promise((resolve) => held.once("close", resolve));
  await started.stop();
  await closed;
  assert.ok(held.destroyed);
});

test("a service that never listens is ended, and what it said is told", { timeout: 20_000 }, async (t) => {
  const server = createServer().listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const { port } = server.address() as AddressInfo;

  const service = `
    require("node:net").connect(${port}, "127.0.0.1", () => console.log("looking for the database")).on("error", () => {});`;
  const connected = once(server, "connection") as Promise<[Socket]>;
  const ended = once(server, "connection").then(([held]) => over(held));
  const starting = Service.start(t, { ...node, start: [process.execPath, "-e", service] }, {}, { probe: false, within_ms: 5000 });
  await assert.rejects(starting, /^Error: the service did not listen within 5000 ms:\nlooking for the database$/);
  await ended;
});

test("a service that has not started when its test is over is ended with it", { timeout: 20_000 }, async (t) => {
  const server = createServer().listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const { port } = server.address() as AddressInfo;

  const service = `require("node:net").connect(${port}, "127.0.0.1").on("error", () => {});`;
  const ended = once(server, "connection").then(([held]) => over(held));
  await t.test("one that only starts it", async (t) => {
    void Service.start(t, { ...node, start: [process.execPath, "-e", service] }, {}, { probe: false, within_ms: 60_000 });
    await once(server, "connection");
  });
  await ended;
});

test("a test that is over starts no more services", async (t) => {
  let over!: TestContext;
  await t.test("one that ends", async (t) => void (over = t));
  await assert.rejects(Service.start(over, { ...node, start: [process.execPath, "-e", ""] }, {}, { probe: false }), /the test is over/);
});

/** Waits until the other end of `held` is gone. */
function over(held: Socket): Promise<void> {
  // Windows resets the connection of a process that is ended.
  held.on("error", () => {}).resume();
  return new Promise((resolve) => held.once("close", () => resolve()));
}
