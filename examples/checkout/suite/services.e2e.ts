// @live spul-daemon: a real Spul daemon runs both services, on Postgres databases of their own.
// The checkout's HTTP API with no browser, and its web client in front of
// both services. They share this file because the services' ports are fixed
// and the files of a suite run side by side.
import assert from "node:assert/strict";
import { expect, type Event, type Session } from "../../../client/ts/src/index.ts";
import type { Checkout } from "../harness/checkout.ts";
import { apiSuite, tapelessTest, test } from "../harness/harness.ts";

const { start, startUnprobed, startTraced, open, openSeeded, finish, finished, compare } = apiSuite();

const receipt = { stream: "service", process: "service:cart", kind: "job", job: "order-email" } as const;

/** How a run declares that pricing's probe is off. */
const UNPROBED = "service:pricing has no probe";

/** What a request answered: its status and its JSON body. */
async function ask(session: Session, method: string, path: string, body?: unknown): Promise<{ seq: number; status: number; body: any }> {
  const reply = await session.send("cart", { method, path, ...(body === undefined ? {} : { body }) });
  assert.equal(reply.outcome, "answered");
  return reply as { seq: number; status: number; body: any };
}

/** A new cart holding two enamel mugs. */
async function cartOfMugs(session: Session): Promise<string> {
  const { body } = await ask(session, "POST", "/api/carts");
  const cart = `/api/carts/${body.cart.id}`;
  assert.equal((await ask(session, "PUT", `${cart}/items/MUG`, { quantity: 2 })).status, 200);
  return cart;
}

test("API: paying for a cart prices it once and queues its receipt", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const paid = await ask(session, "POST", `${cart}/checkout`, { card: saved.cards[0].id });
  assert.equal(paid.status, 201);
  assert.equal(paid.body.order.total_cents, 2880);
  assert.equal(paid.body.order.email.status, "queued", "the reply does not race the job");
  assert.equal(paid.body.order.placed_at, "2026-01-01T09:00:00.000Z");

  // From the payment on: filling the cart priced it too.
  const { events } = await session.timeline({ streams: ["service"], from_seq: paid.seq });
  const quotes = events.filter((e) => e.origin?.process === "service:pricing" && (e.body as { phase?: string }).phase === "received");
  assert.deepEqual(quotes.map((e) => (e.body as { path?: string }).path), ["/quote"]);

  await session.history.once({ ...receipt, phase: "queued" });
  await session.history.once({ ...receipt, phase: "finished" });
  const { body } = await ask(session, "GET", `/api/orders/${paid.body.order.number}`);
  assert.deepEqual(body.order.email, { to: "sam@example.com", status: "sent" });
});

test("API: an expired card is refused, and no receipt is queued", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const expired = saved.cards.find((card: { expired: boolean }) => card.expired);
  const refused = await ask(session, "POST", `${cart}/checkout`, { card: expired.id });
  assert.equal(refused.status, 402);
  assert.equal(refused.body.error, "card_expired");
  await session.history.never({ ...receipt });
});

test("API: a code pricing refuses leaves the cart as it was", async () => {
  const session = await start();
  const cart = await cartOfMugs(session);
  const refused = await ask(session, "PUT", `${cart}/code`, { code: "nope" });
  assert.equal(refused.status, 422);
  assert.equal(refused.body.error, "unknown_code");
  const { body } = await ask(session, "GET", cart);
  assert.equal(body.cart.code, null);
});

test("API: with pricing cut off, the cart says so, the same way every time", async () => {
  const runs: string[] = [];
  for (const _ of ["one run", "another"]) {
    const session = await start();
    const refused = await ask(session, "POST", "/api/carts");
    assert.equal(refused.status, 502);
    assert.equal(refused.body.error, "pricing_unavailable");
    // What needs no prices still works.
    assert.equal((await ask(session, "GET", "/api/cards")).status, 200);
    await session.history.never({ stream: "service", process: "service:pricing", kind: "request" });
    runs.push(session.run!);
    await finish();
  }
  assert.equal((await compare(runs[1]!, runs[0]!)).outcome, "same");
});

tapelessTest("API: with pricing's probe switched off, paying still works and the run says what it cannot see", async () => {
  const session = await startUnprobed();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const paid = await ask(session, "POST", `${cart}/checkout`, { card: saved.cards[0].id });
  assert.equal(paid.status, 201);
  assert.equal(paid.body.order.total_cents, 2880);
  await session.history.once({ ...receipt, phase: "finished" });

  // Spul still carries the call to pricing, in the trace of the payment.
  const { events } = await session.timeline({ from_seq: paid.seq });
  const trace = events.find((e) => e.seq === paid.seq)!.origin!.trace_id;
  const quote = events.filter((e) => (e.body as { url?: string }).url === "http://pricing/quote");
  assert.deepEqual(quote.map((e) => (e.body as { phase: string }).phase), ["request", "response"]);
  assert.deepEqual(quote.map((e) => [e.origin!.process, e.origin!.trace_id]), [["service:cart", trace], ["service:cart", trace]]);
  // What pricing does inside is not recorded, so Spul will not say that it
  // never happened.
  assert.deepEqual(events.filter((e) => e.origin?.process === "service:pricing"), []);
  await assert.rejects(session.history.never({ stream: "service", process: "service:pricing" }), /service pricing runs without a probe/);
  const { outcome, nondeterminism } = await finished();
  assert.equal(outcome, "pass");
  assert.deepEqual(nondeterminism, [UNPROBED]);
});

tapelessTest("API: with pricing's probe switched off, its own OpenTelemetry spans are under the call that led to them", async () => {
  const session = await startTraced();
  const cart = await cartOfMugs(session);
  const { body: saved } = await ask(session, "GET", "/api/cards");
  const paid = await ask(session, "POST", `${cart}/checkout`, { card: saved.cards[0].id });
  assert.equal(paid.status, 201);
  await session.history.once({ ...receipt, phase: "finished" });

  // pricing exports its spans in the background, and with no probe Spul
  // cannot wait for that. Reading after the receipt and one more request
  // gives the payment's spans time to come; nothing makes them.
  assert.equal((await ask(session, "GET", `/api/orders/${paid.body.order.number}`)).status, 200);

  const { events } = await session.timeline();
  const spans = events.filter((e) => e.stream === "span");
  assert.deepEqual([...new Set(spans.map((e) => e.origin!.process))], ["service:pricing"]);
  const named = (name: string) => spans.filter((e) => (e.body as { name: string }).name === name);
  /** Where `e` belongs: the event that led to it, its trace and its parent. */
  const place = (e: Event, parent = e.origin!.parent_span_id) => ({ cause: e.cause, trace: e.origin!.trace_id, parent });

  // Pricing's part in each call is under that call. Making the cart and
  // filling it ask pricing too; paying asks last, and once. The two calls
  // that filling it makes share a span, the one their request came with.
  const calls = events.filter((e) => {
    const { url, phase } = e.body as { url?: string; phase?: string };
    return url === "http://pricing/quote" && phase === "request";
  });
  const quotes = named("POST /quote");
  assert.deepEqual(quotes.map((e) => place(e)), calls.map((e) => place(e, e.origin!.span_id)));
  const payment = events.find((e) => e.seq === paid.seq)!.origin!.trace_id;
  assert.equal(quotes.filter((e) => e.origin!.trace_id === payment).length, 1);

  // And the query for the prices is under each quote.
  const queries = spans.filter((e) => {
    const { attributes } = e.body as { attributes?: Record<string, unknown> };
    return /FROM products/.test(String(attributes?.["db.query.text"] ?? attributes?.["db.statement"]));
  });
  assert.deepEqual(queries.map((e) => place(e)), quotes.map((e) => place(e, e.origin!.span_id)));

  const { outcome, nondeterminism } = await finished();
  assert.equal(outcome, "pass");
  assert.deepEqual(nondeterminism, [UNPROBED]);
});

tapelessTest("API: with pricing cut off and its probe switched off, the cart says so", async () => {
  const session = await startUnprobed();
  const refused = await ask(session, "POST", "/api/carts");
  assert.equal(refused.status, 502);
  assert.equal(refused.body.error, "pricing_unavailable");
  const { nondeterminism } = await finished();
  assert.deepEqual(nondeterminism, [UNPROBED]);
});

tapelessTest("whole: paying in the browser reaches both services, the same way every time", async () => {
  const runs: string[] = [];
  for (const _ of ["one run", "another"]) {
    const checkout = await open();
    await checkout.add("Enamel mug").tap();
    await checkout.card("Visa ending 4242, expires 12/2030").tap();
    await checkout.pay("£14.40").tap();
    await expect(checkout.confirmed(1001)).toBeVisible();

    const { history } = checkout.session;
    const paid = { stream: "service", process: "service:cart", kind: "request", phase: "answered", path: "/api/carts/*/checkout" } as const;
    await history.once(paid);
    await history.once({ ...receipt, phase: "finished" });
    runs.push(checkout.session.run!);
    await finish();
  }
  const diverged = await compare(runs[1]!, runs[0]!);
  assert.equal(diverged.outcome, "same", diverged.first?.line);
});

tapelessTest("whole: an expired card is declined, and no receipt is queued", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.card("Visa ending 0005, expired 11/2025").tap();
  await checkout.pay("£14.40").tap();
  await expect(checkout.problem("Your Visa ending 0005 expired in 11/2025. Choose another card.")).toBeVisible();
  await checkout.session.history.never({ ...receipt });
});

tapelessTest("whole: a code that is taken off no longer lowers the total", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.add("Enamel mug").tap();
  await checkout.code().type("welcome10");
  await checkout.applyCode().tap();
  await expect(checkout.total("Total £25.92")).toBeVisible();

  await checkout.removeCode("WELCOME10").tap();
  await expect(checkout.total("Total £28.80")).toBeVisible();
  await expect(checkout.total("Discount WELCOME10 (10%) −£2.40")).toBeHidden();
  await expect(checkout.code()).toBeVisible();
});

tapelessTest("whole: a new order starts with an empty cart and no card chosen", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.card("Visa ending 4242, expires 12/2030").tap();
  await checkout.pay("£14.40").tap();
  await expect(checkout.confirmed(1001)).toBeVisible();

  await checkout.newOrder().tap();
  await expect(checkout.confirmed(1001)).toBeHidden();
  await expect(checkout.empty()).toBeVisible();
  // Nothing can be paid with the card of the order before.
  await checkout.add("Enamel mug").tap();
  await expect(checkout.pay("£14.40")).toBeDisabled();
});

tapelessTest("whole: a wrong total is traced to pricing and the query behind it", async () => {
  const total = async (checkout: Checkout): Promise<string> => {
    await checkout.add("Enamel mug").tap();
    await checkout.add("Enamel mug").tap();
    await checkout.code().type("welcome10");
    await checkout.applyCode().tap();
    return checkout.session.run!;
  };
  const good = await open();
  const baseline = await total(good);
  await expect(good.pay("£25.92")).toBeVisible();
  await finish();

  // A second tier for the code, which nobody meant to add: the discount
  // query now has two rows, and pricing takes the higher tier's percentage.
  const bad = await openSeeded("INSERT INTO discount_tiers (code, min_subtotal_cents, percent) VALUES ('WELCOME10', 2000, 5);");
  const run = await total(bad);
  await expect(bad.pay("£27.36")).toBeVisible();
  await finish();

  const { outcome, first } = await compare(run, baseline);
  assert.equal(outcome, "diverged");
  assert.equal(first!.process, "browser");
  assert.match(first!.line, /^event \d+ \(tree\): .*because service:cart's POST http:\/\/pricing\/quote: .*because service:pricing's query SELECT .* FROM discount_tiers .*: rows is 2, was 1$/);
});
