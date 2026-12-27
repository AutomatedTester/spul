// The pricing service against a real Postgres built from its migrations.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";
import { venvPython } from "../scripts/pricing.ts";
import { startPricing, type Running } from "../scripts/services.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

let pg: Postgres | undefined;
let pricing: Running | undefined;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  venvPython();
  pg = await startPostgres(found.bin);
  pg.createDatabase("pricing");
  pricing = await startPricing(pg.url("pricing"));
});

after(async () => {
  await pricing?.stop();
  pg?.stop();
});

async function post(path: string, body: unknown): Promise<{ status: number; body: unknown }> {
  const r = await fetch(new URL(path, pricing!.url), {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return { status: r.status, body: await r.json() };
}

test("the catalogue comes from the pricing database, in order", { skip }, async () => {
  const r = await fetch(new URL("/products", pricing!.url));
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), {
    products: [
      {
        sku: "BEANS-250",
        name: "House blend beans, 250 g",
        unit_cents: 850,
        slug: "house-blend-beans",
        description: "Chocolate and hazelnut, roasted in small batches every Tuesday.",
      },
      {
        sku: "MUG",
        name: "Enamel mug",
        unit_cents: 1200,
        slug: "enamel-mug",
        description: "Holds 350 ml, survives a campfire, and chips with character.",
      },
      {
        sku: "FILTERS-100",
        name: "Paper filters, pack of 100",
        unit_cents: 450,
        slug: "paper-filters",
        description: "Unbleached cones for one to four cups.",
      },
      {
        sku: "GRINDER",
        name: "Hand grinder",
        unit_cents: 3995,
        slug: "hand-grinder",
        description: "Steel burrs, eighteen settings, and no batteries.",
      },
    ],
  });
});

test("a quote applies the tier the subtotal reaches", { skip }, async () => {
  const small = await post("/quote", { lines: [{ sku: "GRINDER", quantity: 2 }], code: "BULK" });
  assert.equal(small.status, 200);
  assert.deepEqual((small.body as { discount: unknown }).discount, { code: "BULK", percent: 5, cents: 400 });
  const large = await post("/quote", { lines: [{ sku: "GRINDER", quantity: 3 }], code: "BULK" });
  assert.deepEqual((large.body as { discount: unknown }).discount, { code: "BULK", percent: 10, cents: 1199 });
});

test("a code the database does not know is refused", { skip }, async () => {
  const r = await post("/quote", { lines: [{ sku: "MUG", quantity: 1 }], code: "SAVE99" });
  assert.deepEqual(r, { status: 422, body: { error: "unknown_code", code: "SAVE99" } });
});

test("a code whose lowest tier the subtotal misses says how much more is needed", { skip }, async () => {
  const r = await post("/quote", { lines: [{ sku: "MUG", quantity: 1 }], code: "BULK" });
  assert.deepEqual(r, { status: 422, body: { error: "code_needs_more", code: "BULK", min_subtotal_cents: 5000 } });
});

test("healthz answers once the database is reachable", { skip }, async () => {
  const r = await fetch(new URL("/healthz", pricing!.url));
  assert.equal(r.status, 200);
});
