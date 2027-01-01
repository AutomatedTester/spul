// The calls a service makes, as work.

import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import http from "node:http";
import { test } from "node:test";
import { instrumentClient, type Trace } from "../src/http.ts";
import { Work } from "../src/work.ts";

test("a call whose agent fails it without a connection is work no longer", async () => {
  // As the `global-agent` package's does when its proxy refuses: no socket, so no `close`.
  const agent = Object.assign(new http.Agent(), {
    addRequest: (req: http.ClientRequest) => setImmediate(() => req.emit("error", new Error("no proxy"))),
  });
  const work = new Work(new Set(), () => {});
  const client = { request: http.request, get: http.get } as unknown as Parameters<typeof instrumentClient>[0];
  instrumentClient(client, "http", { work, trace: new AsyncLocalStorage<Trace | undefined>(), record: () => {}, now: () => 0 });
  const asked = client.get("http://api.mail.invalid/email", { agent });
  assert.equal(work.items().length, 1);
  const error = await new Promise<Error>((resolve) => asked.on("error", resolve));
  assert.equal(error.message, "no proxy");
  assert.deepEqual(work.items(), []);
});
