// The cart service end to end over HTTP: a real Postgres, the real pricing
// service it calls, and a mail provider that records what it is sent.
import assert from "node:assert/strict";
import { createServer, type Server } from "node:http";
import { after, before, test } from "node:test";
import { findPostgres, startPostgres, type Postgres } from "../scripts/postgres.ts";
import { venvPython } from "../scripts/pricing.ts";
import { startCart, startPricing, type Running } from "../scripts/services.ts";

const found = findPostgres();
const skip = "missing" in found && process.env["SPUL_REQUIRE_POSTGRES"] !== "1" ? found.missing : false;

let pg: Postgres | undefined;
let pricing: Running | undefined;
let cart: Running | undefined;
let mail: Server | undefined;

/** What the mail provider was sent, in order, and how it answers next. */
const sent: unknown[] = [];
const mailStatus = { next: 202 };
let delivered: () => void = () => undefined;

before(async () => {
  if (skip) return;
  if ("missing" in found) throw new Error(found.missing);
  venvPython();
  pg = await startPostgres(found.bin);
  pg.createDatabase("pricing");
  pg.createDatabase("cart");
  mail = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk: Buffer) => (body += chunk.toString()));
    req.on("end", () => {
      sent.push(JSON.parse(body));
      res.writeHead(mailStatus.next).end();
      delivered();
    });
  });
  await new Promise<void>((resolve) => mail!.listen(0, "127.0.0.1", resolve));
  const address = mail.address();
  if (typeof address !== "object" || !address) throw new Error("the mail provider has no address");
  pricing = await startPricing(pg.url("pricing"));
  cart = await startCart(pg.url("cart"), pricing.url, `http://127.0.0.1:${address.port}/send`);
});

after(async () => {
  await cart?.stop();
  await pricing?.stop();
  await new Promise((resolve) => (mail ? mail.close(resolve) : resolve(undefined)));
  pg?.stop();
});

/** The receipt for an order, once the mail provider has received it. */
async function receiptFor(number: number): Promise<unknown> {
  const subject = `Order ${number} confirmed`;
  for (;;) {
    const found = sent.find((e) => (e as { subject: string }).subject === subject);
    if (found) return found;
    await new Promise<void>((resolve) => (delivered = resolve));
  }
}

async function call(method: string, path: string, body?: unknown): Promise<{ status: number; body: any }> {
  const init: RequestInit = { method };
  if (body !== undefined) {
    init.headers = { "content-type": "application/json" };
    init.body = JSON.stringify(body);
  }
  const r = await fetch(new URL(path, cart!.url), init);
  return { status: r.status, body: await r.json() };
}

async function newCart(): Promise<number> {
  const r = await call("POST", "/api/carts");
  assert.equal(r.status, 201);
  return r.body.cart.id;
}

test("the catalogue comes from the pricing service", { skip }, async () => {
  const r = await call("GET", "/api/products");
  assert.equal(r.status, 200);
  assert.deepEqual(
    r.body.products.map((p: { name: string }) => p.name),
    ["House blend beans, 250 g", "Enamel mug", "Paper filters, pack of 100", "Hand grinder"],
  );
});

test("a search narrows the catalogue to products with every word in it", { skip }, async () => {
  const names = async (q: string) =>
    (await call("GET", `/api/products?q=${encodeURIComponent(q)}`)).body.products.map((p: { name: string }) => p.name);
  assert.deepEqual(await names("campfire MUG"), ["Enamel mug"]);
  assert.deepEqual(await names("no batteries & filters"), []);
  assert.equal((await names("")).length, 4);
  // Longer than pricing's server reads in one request line.
  assert.deepEqual(await names("mug".repeat(3000)), []);
});

test("a product is found by its slug, and an unknown one is 404", { skip }, async () => {
  assert.deepEqual(await call("GET", "/api/products/enamel-mug"), {
    status: 200,
    body: {
      product: {
        sku: "MUG",
        name: "Enamel mug",
        unit_cents: 1200,
        slug: "enamel-mug",
        description: "Holds 350 ml, survives a campfire, and chips with character.",
      },
    },
  });
  // A slug is one step of pricing's path, whatever is in it.
  for (const slug of ["teapot", "../healthz", "teapot/../enamel-mug", "?q=mug", "mug".repeat(3000)]) {
    const r = await call("GET", `/api/products/${encodeURIComponent(slug)}`);
    assert.deepEqual(r, { status: 404, body: { error: "unknown_product", slug } });
  }
});

test("a new cart is empty and costs nothing", { skip }, async () => {
  const r = await call("POST", "/api/carts");
  assert.equal(r.status, 201);
  assert.deepEqual(r.body.cart.quote.lines, []);
  assert.equal(r.body.cart.quote.total_cents, 0);
  assert.equal(r.body.cart.code, null);
});

test("items are added, changed and removed, and the cart is priced each time", { skip }, async () => {
  const id = await newCart();
  let r = await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 2 });
  assert.equal(r.status, 200);
  r = await call("PUT", `/api/carts/${id}/items/BEANS-250`, { quantity: 1 });
  assert.deepEqual(
    r.body.cart.quote.lines.map((l: { sku: string; quantity: number }) => [l.sku, l.quantity]),
    [["MUG", 2], ["BEANS-250", 1]],
    "lines keep the order they were first added in",
  );
  assert.equal(r.body.cart.quote.subtotal_cents, 3250);
  r = await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  assert.equal(r.body.cart.quote.subtotal_cents, 2050);
  r = await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 0 });
  assert.deepEqual(r.body.cart.quote.lines.map((l: { sku: string }) => l.sku), ["BEANS-250"]);
  r = await call("GET", `/api/carts/${id}`);
  assert.equal(r.body.cart.quote.subtotal_cents, 850);
});

test("a product the pricing service does not know is refused, and the cart is unchanged", { skip }, async () => {
  const id = await newCart();
  const r = await call("PUT", `/api/carts/${id}/items/TEAPOT`, { quantity: 1 });
  assert.deepEqual(r, { status: 422, body: { error: "unknown_sku", sku: "TEAPOT" } });
  assert.deepEqual((await call("GET", `/api/carts/${id}`)).body.cart.quote.lines, []);
});

test("a quantity outside 0 to 99 is refused", { skip }, async () => {
  const id = await newCart();
  for (const quantity of [-1, 100, 1.5, "1"]) {
    const r = await call("PUT", `/api/carts/${id}/items/MUG`, { quantity });
    assert.equal(r.status, 422, `quantity ${JSON.stringify(quantity)}`);
    assert.equal(r.body.error, "bad_quantity");
  }
});

test("adding a product adds to the line it has, which keeps its place", { skip }, async () => {
  const id = await newCart();
  const add = (sku: string, quantity: unknown) => call("POST", `/api/carts/${id}/items`, { sku, quantity });
  const quantities = (r: { body: any }) => r.body.cart.quote.lines.map((l: { sku: string; quantity: number }) => [l.sku, l.quantity]);
  assert.equal((await add("MUG", 1)).status, 200);
  await add("BEANS-250", 1);
  assert.deepEqual(quantities(await add("MUG", 2)), [["MUG", 3], ["BEANS-250", 1]]);
  for (const quantity of [0, -1, 100, 1.5, "1", undefined]) {
    const r = await add("MUG", quantity);
    assert.deepEqual([r.status, r.body.error], [422, "bad_quantity"], `quantity ${JSON.stringify(quantity)}`);
  }
  // A line holds 99 at most, however it gets there.
  const over = await add("MUG", 97);
  assert.deepEqual([over.status, over.body.error], [422, "bad_quantity"]);
  assert.deepEqual(quantities(await add("MUG", 96)), [["MUG", 99], ["BEANS-250", 1]]);
  assert.deepEqual(await add("TEAPOT", 1), { status: 422, body: { error: "unknown_sku", sku: "TEAPOT" } });
  assert.deepEqual((await call("POST", `/api/carts/${id}/items`, { quantity: 1 })).body.error, "unknown_sku");
  assert.equal((await call("POST", "/api/carts/999999/items", { sku: "MUG", quantity: 1 })).status, 404);
});

test("a product added several times at once is added each time", { skip }, async () => {
  const id = await newCart();
  await Promise.all([1, 2, 3, 4].map((quantity) => call("POST", `/api/carts/${id}/items`, { sku: "MUG", quantity })));
  assert.equal((await call("GET", `/api/carts/${id}`)).body.cart.quote.lines[0].quantity, 10);
});

test("a discount code is applied, refused or removed", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  let r = await call("PUT", `/api/carts/${id}/code`, { code: "SAVE99" });
  assert.deepEqual(r, { status: 422, body: { error: "unknown_code", code: "SAVE99" } });
  r = await call("PUT", `/api/carts/${id}/code`, { code: "WELCOME10" });
  assert.equal(r.status, 200);
  assert.equal(r.body.cart.code, "WELCOME10");
  assert.deepEqual(r.body.cart.quote.discount, { code: "WELCOME10", percent: 10, cents: 120 });
  r = await call("DELETE", `/api/carts/${id}/code`);
  assert.equal(r.body.cart.code, null);
  assert.equal(r.body.cart.quote.discount, null);
});

test("an unknown cart is 404", { skip }, async () => {
  assert.deepEqual(await call("GET", "/api/carts/999999"), { status: 404, body: { error: "unknown_cart" } });
});

test("the saved cards say which have expired", { skip }, async () => {
  const r = await call("GET", "/api/cards");
  assert.equal(r.status, 200);
  assert.deepEqual(r.body.cards, [
    { id: 1, brand: "Visa", last4: "4242", expiry: "12/2030", expired: false },
    { id: 2, brand: "Mastercard", last4: "4444", expiry: "08/2028", expired: false },
    { id: 3, brand: "Visa", last4: "0005", expiry: "11/2025", expired: true },
  ]);
});

test("paying places the order, closes the cart and emails a receipt", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/BEANS-250`, { quantity: 2 });
  await call("PUT", `/api/carts/${id}/code`, { code: "WELCOME10" });
  const r = await call("POST", `/api/carts/${id}/checkout`, { card: 1 });
  assert.equal(r.status, 201);
  const order = r.body.order;
  assert.equal(typeof order.number, "number");
  assert.equal(order.total_cents, 1836);
  assert.deepEqual(order.card, { brand: "Visa", last4: "4242" });
  assert.equal(order.email.to, "sam@example.com");
  assert.deepEqual(await receiptFor(order.number), {
    to: "sam@example.com",
    subject: `Order ${order.number} confirmed`,
    text: `Thank you for your order. You paid £18.36 with your Visa ending 4242.`,
  });
  assert.deepEqual((await call("GET", `/api/orders/${order.number}`)).body.order.total_cents, 1836);
  const again = await call("POST", `/api/carts/${id}/checkout`, { card: 1 });
  assert.deepEqual(again, { status: 409, body: { error: "cart_closed", order: order.number } });
  const changed = await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  assert.equal(changed.status, 409);
});

const HOME = { name: "Sam Taylor", address: "12 Candlemaker Row", town: "Edinburgh", postcode: "EH1 2QE" };

test("an order keeps where it is delivered to", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const r = await call("POST", `/api/carts/${id}/checkout`, { card: 1, delivery: { ...HOME, name: " Sam Taylor ", postcode: "eh12qe" } });
  assert.equal(r.status, 201);
  assert.deepEqual(r.body.order.delivery, HOME);
  assert.deepEqual((await call("GET", `/api/orders/${r.body.order.number}`)).body.order.delivery, HOME);
});

test("a delivery that cannot be made is refused, with each field that is wrong", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const pay = (delivery: unknown) => call("POST", `/api/carts/${id}/checkout`, { card: 1, delivery });
  assert.deepEqual(await pay({ name: " ", address: "12 Candlemaker Row", postcode: "EH1" }), {
    status: 422,
    body: { error: "bad_delivery", fields: ["name", "town", "postcode"] },
  });
  for (const delivery of [{}, null, "home", { name: 1, address: [], town: {}, postcode: false }]) {
    assert.deepEqual(await pay(delivery), {
      status: 422,
      body: { error: "bad_delivery", fields: ["name", "address", "town", "postcode"] },
    });
  }
  // Neither is text that Postgres can keep.
  for (const name of ["Sam\0", "Sam\ud800"]) assert.deepEqual((await pay({ ...HOME, name })).body, { error: "bad_delivery", fields: ["name"] });
  const paid = await pay(HOME);
  assert.equal(paid.status, 201, "the cart stayed open");
  assert.deepEqual((await pay({})).body, { error: "cart_closed", order: paid.body.order.number }, "a paid cart says so first");
});

test("the orders are listed, newest first", { skip }, async () => {
  const placed: { number: number; placed_at: string; total_cents: number }[] = [];
  for (const sku of ["MUG", "GRINDER"]) {
    const id = await newCart();
    await call("PUT", `/api/carts/${id}/items/${sku}`, { quantity: 1 });
    const { number, placed_at, total_cents } = (await call("POST", `/api/carts/${id}/checkout`, { card: 1, delivery: HOME })).body.order;
    placed.unshift({ number, placed_at, total_cents });
  }
  const r = await call("GET", "/api/orders");
  assert.equal(r.status, 200);
  assert.deepEqual(r.body.orders.slice(0, 2), placed);
  assert.deepEqual(placed.map((o) => o.total_cents), [4794, 1440]);
});

test("an empty cart cannot be paid for", { skip }, async () => {
  const id = await newCart();
  assert.deepEqual(await call("POST", `/api/carts/${id}/checkout`, { card: 1 }), { status: 409, body: { error: "cart_empty" } });
});

test("an expired card is declined and the cart stays open", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const r = await call("POST", `/api/carts/${id}/checkout`, { card: 3 });
  assert.deepEqual(r, { status: 402, body: { error: "card_expired", card: { brand: "Visa", last4: "0005", expiry: "11/2025" } } });
  assert.equal((await call("POST", `/api/carts/${id}/checkout`, { card: 2 })).status, 201);
});

test("an unknown card is refused", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  assert.deepEqual(await call("POST", `/api/carts/${id}/checkout`, { card: 42 }), { status: 422, body: { error: "unknown_card" } });
});

test("an order is placed even when the mail provider fails", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/FILTERS-100`, { quantity: 1 });
  mailStatus.next = 503;
  const r = await call("POST", `/api/carts/${id}/checkout`, { card: 1 });
  assert.equal(r.status, 201);
  await receiptFor(r.body.order.number);
  mailStatus.next = 202;
});

test("paying for one cart several times at once places one order", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const replies = await Promise.all([1, 2, 3, 4].map(() => call("POST", `/api/carts/${id}/checkout`, { card: 1 })));
  const statuses = replies.map((r) => r.status).sort();
  assert.deepEqual(statuses, [201, 409, 409, 409]);
});

test("a change racing a payment lands before the order or is refused", { skip }, async () => {
  const id = await newCart();
  await call("PUT", `/api/carts/${id}/items/MUG`, { quantity: 1 });
  const [paid, changed] = await Promise.all([
    call("POST", `/api/carts/${id}/checkout`, { card: 1 }),
    call("PUT", `/api/carts/${id}/items/BEANS-250`, { quantity: 1 }),
  ]);
  assert.equal(paid.status, 201);
  const skus = paid.body.order.lines.map((l: { sku: string }) => l.sku);
  if (changed.status === 200) assert.deepEqual(skus, ["MUG", "BEANS-250"]);
  else assert.deepEqual([changed.status, skus], [409, ["MUG"]]);
});

test("a path with a malformed escape is 404", { skip }, async () => {
  assert.deepEqual(await call("GET", "/api/carts/%E0"), { status: 404, body: { error: "not_found" } });
});

test("an unknown route is 404", { skip }, async () => {
  assert.deepEqual(await call("GET", "/api/nothing"), { status: 404, body: { error: "not_found" } });
});
