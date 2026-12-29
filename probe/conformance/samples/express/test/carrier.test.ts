import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import { json } from "node:stream/consumers";
import { describe, type TestContext, test } from "node:test";
import { ParcelsApi } from "../src/carrier.ts";
import { createLogger } from "../src/logger.ts";
import type { Return } from "../src/returns/schema.ts";

const booked = { id: 7, email: "sam@example.com", items: [{ sku: "MUG", quantity: 2 }, { sku: "TEE", quantity: 1 }] } as Return;

/** A carrier that gives these answers, one after another, and what it was asked. */
async function carrier(t: TestContext, ...answers: [status: number, body: object][]) {
  const asked: { headers: IncomingHttpHeaders; body: unknown }[] = [];
  const server = createServer(async (req, res) => {
    asked.push({ headers: req.headers, body: await json(req) });
    const [status, body] = answers.shift()!;
    res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(body));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  return { asked, api: new ParcelsApi(`http://127.0.0.1:${(server.address() as AddressInfo).port}`, "a-secret") };
}

describe("the carrier's API", () => {
  test("a label is booked again under the same key when the carrier fails once", async (t) => {
    const { asked, api } = await carrier(t, [503, {}], [201, { label_url: "https://labels.example/7.pdf" }]);
    assert.equal(await api.bookLabel(booked), "https://labels.example/7.pdf");
    assert.deepEqual(asked.map(({ headers }) => headers["idempotency-key"]), ["return-7", "return-7"]);
    assert.equal(asked[0]!.headers.authorization, "Bearer a-secret");
    assert.deepEqual(asked[0]!.body, { reference: "return-7", email: "sam@example.com", pieces: 3 });
  });

  test("a refusal is not asked again, nor is an answer without a label taken", async (t) => {
    const { asked, api } = await carrier(t, [422, {}], [200, {}]);
    await assert.rejects(api.bookLabel(booked));
    await assert.rejects(api.bookLabel(booked));
    assert.equal(asked.length, 2);
  });

  test("a failure is logged without the key or the customer's address", async (t) => {
    const { api } = await carrier(t, [422, {}]);
    let line = "";
    const logger = createLogger("info", { write: (text) => void (line += text) });
    await assert.rejects(api.bookLabel(booked), (error) => (logger.warn(error, "no label"), true));
    assert.match(line, /422/);
    assert.doesNotMatch(line, /a-secret|sam@example/);
  });
});
