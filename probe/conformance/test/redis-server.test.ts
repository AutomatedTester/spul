// The Redis server that the queue checks start: a port is free when it is
// chosen, and something else may have it by the time Redis asks for it.

import { test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { createServer, type AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { remove } from "../src/postgres.ts";
import { findRedis, freePort, startRedis } from "../src/redis.ts";

const found = findRedis();
const skip = "missing" in found && process.env["SPUL_REQUIRE_REDIS"] !== "1" ? found.missing : false;
const program = "program" in found ? found.program : "redis-server";

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000, skip }, fn);

/** A port that another program has. */
async function taken(t: TestContext): Promise<number> {
  const server = createServer((socket) => socket.destroy());
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  return (server.address() as AddressInfo).port;
}

/** Gives `ports` first, and free ones after that. */
const first = (...ports: number[]) => async () => ports.shift() ?? freePort();

const portOf = (redis: { url(database: number): string }) => Number(new URL(redis.url(0)).port);

test("Redis starts on another port when its own is taken", async (t) => {
  const port = await taken(t);
  const redis = await startRedis(program, { port: first(port) });
  t.after(() => redis.stop());
  assert.notEqual(portOf(redis), port);
});

test("Redis starts again when the port it was to hear its cluster on is taken", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "spul-cluster-"));
  const port = first(await freePort(), await taken(t));
  const redis = await startRedis(program, {
    port,
    more: async () => ["--cluster-enabled", "yes", "--databases", "1", "--cluster-config-file", join(dir, "nodes.conf"), "--cluster-port", String(await port())],
  });
  t.after(() => {
    redis.stop();
    remove(dir);
  });
});

test("another Redis on the port is not taken for the one that was started", async (t) => {
  const other = await startRedis(program);
  t.after(() => other.stop());
  const redis = await startRedis(program, { port: first(portOf(other)) });
  t.after(() => redis.stop());
  assert.notEqual(portOf(redis), portOf(other));
});

test("a Redis that does not start for another reason says why", async () => {
  await assert.rejects(startRedis(program, { more: async () => ["--no-such-setting", "1"] }), /Redis did not start:[^]*no-such-setting/);
});
