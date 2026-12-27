// What the suite itself starts has to end with it: a service may have started
// processes of its own, and one of those can outlive it (BullMQ's for a job
// does, and spins).

import { test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer, type AddressInfo, type Socket } from "node:net";
import { node } from "../src/probes.ts";
import { Service } from "../src/service.ts";

test("stopping a service ends what it started too", { timeout: 15_000 }, async (t) => {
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
  const started = await Service.start({ ...node, start: [process.execPath, "-e", service] }, {}, { probe: false });
  const [held] = await connected;
  t.after(() => held.destroy());
  // Windows resets the connection of a process that is ended.
  held.on("error", () => {}).resume();

  const closed = new Promise((resolve) => held.once("close", resolve));
  await started.stop();
  await closed;
  assert.ok(held.destroyed);
});

test("a service that never listens is ended, and what it said is told", { timeout: 15_000 }, async (t) => {
  const server = createServer().listen(0, "127.0.0.1");
  t.after(() => server.close());
  await once(server, "listening");
  const { port } = server.address() as AddressInfo;

  const service = `
    require("node:net").connect(${port}, "127.0.0.1", () => console.log("looking for the database")).on("error", () => {});`;
  const connected = once(server, "connection") as Promise<[Socket]>;
  const starting = Service.start({ ...node, start: [process.execPath, "-e", service] }, {}, { probe: false, within_ms: 2000 });
  const failed = assert.rejects(starting, /^Error: the service did not listen within 2000 ms:\nlooking for the database$/);
  const [held] = await connected;
  t.after(() => held.destroy());
  const closed = new Promise((resolve) => held.once("close", resolve));
  held.on("error", () => {}).resume();
  await failed;
  await closed;
});
