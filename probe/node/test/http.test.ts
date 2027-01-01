// The calls a service makes, as work.

import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import http from "node:http";
import type { AddressInfo } from "node:net";
import { test } from "node:test";
import { instrumentClient, type Trace } from "../src/http.ts";
import { Work } from "../src/work.ts";

function instrumented() {
  const work = new Work(new Set(), () => {});
  const client = { request: http.request, get: http.get } as unknown as Parameters<typeof instrumentClient>[0];
  instrumentClient(client, "http", { work, trace: new AsyncLocalStorage<Trace | undefined>(), record: () => {}, now: () => 0 });
  return { client, work };
}

test("a call whose agent fails it without a connection is work no longer", async () => {
  // As the `global-agent` package's does when its proxy refuses: no socket, so no `close`.
  const agent = Object.assign(new http.Agent(), {
    addRequest: (req: http.ClientRequest) => setImmediate(() => req.emit("error", new Error("no proxy"))),
  });
  const { client, work } = instrumented();
  const asked = client.get("http://api.mail.invalid/email", { agent });
  assert.equal(work.items().length, 1);
  const error = await new Promise<Error>((resolve) => asked.on("error", resolve));
  assert.equal(error.message, "no proxy");
  assert.deepEqual(work.items(), []);
});

test("a call with an error that does not end it is work until it is answered", { timeout: 10_000 }, async (t) => {
  let answer = () => {};
  const server = http.createServer((_req, res) => (answer = () => void res.end("late")));
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => void server.close().closeAllConnections());
  const { client, work } = instrumented();
  const asked = client.request(`http://127.0.0.1:${(server.address() as AddressInfo).port}/`, { method: "POST", agent: false });
  const heard = new Promise<NodeJS.ErrnoException>((resolve) => asked.on("error", resolve));
  const received = new Promise<void>((resolve) => server.once("request", () => resolve()));
  asked.end("all");
  await received;
  asked.write("more");
  assert.equal((await heard).code, "ERR_STREAM_WRITE_AFTER_END");
  assert.equal(work.items().length, 1);
  const answered = new Promise<http.IncomingMessage>((resolve) => asked.once("response", resolve));
  answer();
  (await answered).resume();
  assert.deepEqual(work.items(), []);
});
