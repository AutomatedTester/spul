// The cart service's HTTP API. Every reply is JSON.
//
//   GET    /healthz                  200 once its database answers
//   GET    /api/products?q=          the catalogue, from pricing, searched
//   GET    /api/products/:slug       {product}
//   POST   /api/carts                201 {cart}: a new, empty cart
//   GET    /api/carts/:id            {cart}: its lines priced by pricing
//   POST   /api/carts/:id/items      {sku, quantity}: adds to the line it has
//   PUT    /api/carts/:id/items/:sku {quantity}: 0 removes the line
//   PUT    /api/carts/:id/code       {code}: applies a discount code
//   DELETE /api/carts/:id/code       removes it
//   GET    /api/cards                the customer's saved cards
//   POST   /api/carts/:id/checkout   {card, delivery?}: 201 {order}, and the receipt is queued
//   GET    /api/orders               {orders}: number, placed_at and total_cents, newest first
//   GET    /api/orders/:number       {order}
//   GET    /, /<file>.js             the web client, from Deps.web (dist/web)
//
// A cart is {id, code, code_refused, quote}. When the cart's code no longer
// applies (the subtotal fell below its tier), the quote leaves it out and
// code_refused says why.
import { readFile } from "node:fs/promises";
import type { IncomingMessage, ServerResponse } from "node:http";
import { join } from "node:path";
import type pg from "pg";
import { pounds } from "./money.ts";
import { Pricing, PricingUnavailable, type Line, type Quote, type Refusal } from "./pricing.ts";
import type { Queue, Queryable } from "./queue.ts";

/** The largest request body the service reads, in characters. */
const MAX_BODY = 64 * 1024;

/** The demo has one customer. */
const CUSTOMER = 1;

export interface Deps {
  /** The built web client's directory. */
  web: string;
  pool: pg.Pool;
  pricing: Pricing;
  queue: Queue;
  now: () => Date;
}

class Reply {
  readonly status: number;
  readonly body: unknown;
  /** A file's bytes and type, sent as they are instead of JSON. */
  readonly file: { bytes: Buffer; type: string } | undefined;
  constructor(status: number, body: unknown, file?: { bytes: Buffer; type: string }) {
    this.status = status;
    this.body = body;
    this.file = file;
  }
}

const TYPES: Record<string, string> = { html: "text/html; charset=utf-8", js: "text/javascript; charset=utf-8" };

/** A file of the web client: only plain names directly in its directory. */
async function webFile(deps: Deps, name: string): Promise<Reply> {
  const match = /^[A-Za-z0-9_-]+\.(html|js)$/.exec(name);
  if (!match) return json(404, { error: "not_found" });
  try {
    return new Reply(200, undefined, { bytes: await readFile(join(deps.web, name)), type: TYPES[match[1]!]! });
  } catch {
    return json(404, { error: "not_found" });
  }
}

const json = (status: number, body: unknown) => new Reply(status, body);
const refuse = (refusal: Refusal) => new Reply(refusal.status, refusal.body);

async function readJson(req: IncomingMessage): Promise<unknown> {
  let text = "";
  for await (const chunk of req) {
    text += chunk;
    if (text.length > MAX_BODY) throw json(413, { error: "too_large" });
  }
  if (text === "") return undefined;
  try {
    return JSON.parse(text);
  } catch {
    throw json(400, { error: "bad_json" });
  }
}

interface CartRow {
  id: string;
  code: string | null;
  order_number: string | null;
}

async function loadCart(db: Queryable, id: string): Promise<CartRow> {
  if (!/^\d{1,18}$/.test(id)) throw json(404, { error: "unknown_cart" });
  const { rows } = await db.query(
    "SELECT c.id, c.code, o.id AS order_number FROM carts c LEFT JOIN orders o ON o.cart_id = c.id WHERE c.id = $1",
    [id],
  );
  if (!rows[0]) throw json(404, { error: "unknown_cart" });
  return rows[0];
}

/** Runs `change` in a transaction holding the cart's row lock, once the
 * cart is known to have no order. Every change to a cart and every payment
 * goes through here, so a change lands before the order or is refused. */
async function withOpenCart<T>(deps: Deps, id: string, change: (db: pg.PoolClient, cart: CartRow) => Promise<T>): Promise<T> {
  if (!/^\d{1,18}$/.test(id)) throw json(404, { error: "unknown_cart" });
  const client = await deps.pool.connect();
  try {
    await client.query("BEGIN");
    const { rows } = await client.query("SELECT id, code FROM carts WHERE id = $1 FOR UPDATE", [id]);
    if (!rows[0]) throw json(404, { error: "unknown_cart" });
    // A statement of its own, after the lock, so it sees an order that a
    // payment holding the lock before us committed.
    const placed = await client.query("SELECT id FROM orders WHERE cart_id = $1", [id]);
    if (placed.rows[0]) throw json(409, { error: "cart_closed", order: Number(placed.rows[0].id) });
    const result = await change(client, { ...rows[0], order_number: null });
    await client.query("COMMIT");
    return result;
  } catch (error) {
    await client.query("ROLLBACK");
    throw error;
  } finally {
    client.release();
  }
}

async function lines(db: Queryable, cartId: string): Promise<Line[]> {
  const { rows } = await db.query("SELECT sku, quantity FROM cart_items WHERE cart_id = $1 ORDER BY position, sku", [cartId]);
  return rows;
}

/** Prices a cart with its code, or without it when pricing refuses the code. */
async function price(deps: Deps, items: Line[], code: string | null): Promise<{ quote: Quote; code_refused: Refusal["body"] | null }> {
  const first = await deps.pricing.quote(items, code);
  if ("quote" in first) return { quote: first.quote, code_refused: null };
  if (code === null || !["unknown_code", "code_needs_more"].includes(first.refused.body.error)) throw refuse(first.refused);
  const plain = await deps.pricing.quote(items, null);
  if ("refused" in plain) throw refuse(plain.refused);
  return { quote: plain.quote, code_refused: first.refused.body };
}

async function cartView(deps: Deps, id: string): Promise<Reply> {
  const cart = await loadCart(deps.pool, id);
  const priced = await price(deps, await lines(deps.pool, cart.id), cart.code);
  return json(200, { cart: { id: Number(cart.id), code: cart.code, ...priced } });
}

function expired(card: { expiry_month: number; expiry_year: number }, now: Date): boolean {
  // A card works to the end of its expiry month.
  const end = Date.UTC(card.expiry_year, card.expiry_month, 1);
  return now.getTime() >= end;
}

const expiry = (card: { expiry_month: number; expiry_year: number }) =>
  `${String(card.expiry_month).padStart(2, "0")}/${card.expiry_year}`;

async function setQuantity(deps: Deps, id: string, sku: string, body: unknown): Promise<Reply> {
  const quantity = (body as { quantity?: unknown } | undefined)?.quantity;
  if (typeof quantity !== "number" || !Number.isInteger(quantity) || quantity < 0 || quantity > 99) {
    return json(422, { error: "bad_quantity", detail: "quantity is a whole number from 0 to 99" });
  }
  if (quantity > 0) {
    // Pricing knows the catalogue: a sku it cannot price is not added.
    const check = await deps.pricing.quote([{ sku, quantity }], null);
    if ("refused" in check) return refuse(check.refused);
  }
  await withOpenCart(deps, id, async (db, cart) => {
    if (quantity === 0) {
      await db.query("DELETE FROM cart_items WHERE cart_id = $1 AND sku = $2", [cart.id, sku]);
      return;
    }
    await db.query(
      `INSERT INTO cart_items (cart_id, sku, quantity, position)
       VALUES ($1, $2, $3, (SELECT coalesce(max(position), 0) + 1 FROM cart_items WHERE cart_id = $1))
       ON CONFLICT (cart_id, sku) DO UPDATE SET quantity = excluded.quantity`,
      [cart.id, sku, quantity],
    );
  });
  return cartView(deps, id);
}

async function addItem(deps: Deps, id: string, body: unknown): Promise<Reply> {
  const { sku, quantity } = (body ?? {}) as { sku?: unknown; quantity?: unknown };
  const tooMany = { error: "bad_quantity", detail: "a line holds a whole number from 1 to 99" };
  if (typeof quantity !== "number" || !Number.isInteger(quantity) || quantity < 1 || quantity > 99) return json(422, tooMany);
  if (typeof sku !== "string") return json(422, { error: "unknown_sku", sku: null });
  const check = await deps.pricing.quote([{ sku, quantity }], null);
  if ("refused" in check) return refuse(check.refused);
  await withOpenCart(deps, id, async (db, cart) => {
    const { rowCount } = await db.query(
      `INSERT INTO cart_items (cart_id, sku, quantity, position)
       VALUES ($1, $2, $3, (SELECT coalesce(max(position), 0) + 1 FROM cart_items WHERE cart_id = $1))
       ON CONFLICT (cart_id, sku) DO UPDATE SET quantity = cart_items.quantity + excluded.quantity
       WHERE cart_items.quantity + excluded.quantity <= 99`,
      [cart.id, sku, quantity],
    );
    if (rowCount === 0) throw json(422, tooMany);
  });
  return cartView(deps, id);
}

async function setCode(deps: Deps, id: string, body: unknown): Promise<Reply> {
  const code = (body as { code?: unknown } | undefined)?.code;
  if (typeof code !== "string" || code.trim() === "") return json(422, { error: "bad_code" });
  const normal = code.trim().toUpperCase();
  await withOpenCart(deps, id, async (db, cart) => {
    const check = await deps.pricing.quote(await lines(db, cart.id), normal);
    if ("refused" in check) throw refuse(check.refused);
    await db.query("UPDATE carts SET code = $2 WHERE id = $1", [cart.id, normal]);
  });
  return cartView(deps, id);
}

async function removeCode(deps: Deps, id: string): Promise<Reply> {
  await withOpenCart(deps, id, (db, cart) => db.query("UPDATE carts SET code = NULL WHERE id = $1", [cart.id]));
  return cartView(deps, id);
}

async function cards(deps: Deps): Promise<Reply> {
  const { rows } = await deps.pool.query(
    "SELECT id, brand, last4, expiry_month, expiry_year FROM cards WHERE customer_id = $1 ORDER BY id",
    [CUSTOMER],
  );
  const now = deps.now();
  return json(200, {
    cards: rows.map((c) => ({ id: c.id, brand: c.brand, last4: c.last4, expiry: expiry(c), expired: expired(c, now) })),
  });
}

interface Delivery {
  name: string;
  address: string;
  town: string;
  postcode: string;
}

/** Where an order goes, tidied, or a refusal that names each field that is
 * left out and a postcode that is not a full UK one. */
function readDelivery(given: unknown): Delivery {
  const of = (typeof given === "object" && given !== null ? given : {}) as Record<string, unknown>;
  // Postgres keeps no NUL and no half of a surrogate pair, and no address has one.
  const text = (field: string) => {
    const value = of[field];
    return typeof value === "string" && !/[\0\p{Surrogate}]/u.test(value) ? value.trim() : "";
  };
  const delivery: Delivery = { name: text("name"), address: text("address"), town: text("town"), postcode: text("postcode").toUpperCase() };
  const postcode = /^([A-Z]{1,2}[0-9][A-Z0-9]?)\s*([0-9][A-Z]{2})$/.exec(delivery.postcode);
  if (postcode) delivery.postcode = `${postcode[1]} ${postcode[2]}`;
  const fields = Object.entries(delivery).flatMap(([field, value]) => (value === "" || (field === "postcode" && !postcode) ? [field] : []));
  if (fields.length > 0) throw json(422, { error: "bad_delivery", fields });
  return delivery;
}

async function checkout(deps: Deps, id: string, body: unknown): Promise<Reply> {
  const { card: cardId, delivery: given } = (body ?? {}) as { card?: unknown; delivery?: unknown };
  const placed = await withOpenCart(deps, id, async (db, cart) => {
    // The checkout's own web client does not ask where an order goes.
    const delivery = given === undefined ? null : readDelivery(given);
    // The items are read under the lock, so the order holds exactly the
    // lines the cart had when it was paid for.
    const items = await lines(db, cart.id);
    if (items.length === 0) throw json(409, { error: "cart_empty" });
    const { rows: found } = Number.isInteger(cardId)
      ? await db.query("SELECT id, brand, last4, expiry_month, expiry_year FROM cards WHERE id = $1 AND customer_id = $2", [cardId, CUSTOMER])
      : { rows: [] };
    const card = found[0];
    if (!card) throw json(422, { error: "unknown_card" });
    if (expired(card, deps.now())) {
      throw json(402, { error: "card_expired", card: { brand: card.brand, last4: card.last4, expiry: expiry(card) } });
    }
    const { quote } = await price(deps, items, cart.code);
    const { rows } = await db.query(
      "INSERT INTO orders (cart_id, card_id, quote, total_cents, placed_at, delivery) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
      [cart.id, card.id, JSON.stringify(quote), quote.total_cents, deps.now(), delivery && JSON.stringify(delivery)],
    );
    const number = Number(rows[0].id);
    const email = await deps.queue.enqueue(db, "order-email", { order: number });
    return { number, email };
  });
  // The order and its email are committed: the email is due.
  deps.queue.queued(placed.email);
  try {
    // Read before this payment runs the queue, so one payment on its own
    // replies the same every time.
    return json(201, { order: await orderView(deps, placed.number) });
  } finally {
    deps.queue.kick().catch((error: unknown) => console.error("the queue failed:", error));
  }
}

async function orderView(deps: Deps, number: number): Promise<unknown> {
  const { rows } = await deps.pool.query(
    `SELECT o.id, o.quote, o.total_cents, o.placed_at, o.delivery, k.brand, k.last4, cu.email,
            (SELECT status FROM jobs WHERE kind = 'order-email' AND payload ->> 'order' = o.id::text ORDER BY id DESC LIMIT 1) AS email_status
     FROM orders o JOIN cards k ON k.id = o.card_id JOIN customers cu ON cu.id = k.customer_id WHERE o.id = $1`,
    [number],
  );
  const o = rows[0];
  if (!o) return undefined;
  const email = o.email_status === "done" ? "sent" : o.email_status === "failed" ? "failed" : "queued";
  return {
    number: Number(o.id),
    placed_at: o.placed_at.toISOString(),
    ...o.quote,
    card: { brand: o.brand, last4: o.last4 },
    delivery: o.delivery,
    email: { to: o.email, status: email },
  };
}

async function orders(deps: Deps): Promise<Reply> {
  const { rows } = await deps.pool.query(
    "SELECT o.id, o.placed_at, o.total_cents FROM orders o JOIN carts c ON c.id = o.cart_id WHERE c.customer_id = $1 ORDER BY o.id DESC",
    [CUSTOMER],
  );
  return json(200, { orders: rows.map((o) => ({ number: Number(o.id), placed_at: o.placed_at.toISOString(), total_cents: o.total_cents })) });
}

async function order(deps: Deps, number: string): Promise<Reply> {
  const view = /^\d{1,18}$/.test(number) ? await orderView(deps, Number(number)) : undefined;
  return view === undefined ? json(404, { error: "unknown_order" }) : json(200, { order: view });
}

/** The receipt for an order: sent to the mail provider when there is one,
 * and recorded either way. A failure leaves the job for the retry. */
export function orderEmail(deps: Pick<Deps, "pool" | "now">, mailUrl: string | undefined) {
  return async (payload: unknown): Promise<void> => {
    const number = (payload as { order: number }).order;
    const { rows } = await deps.pool.query(
      `SELECT o.total_cents, k.brand, k.last4, cu.email FROM orders o JOIN cards k ON k.id = o.card_id
       JOIN customers cu ON cu.id = k.customer_id WHERE o.id = $1`,
      [number],
    );
    const o = rows[0];
    if (!o) throw new Error(`order ${number} does not exist`);
    // A job runs at least once: a receipt already recorded is not sent again.
    const { rows: already } = await deps.pool.query("SELECT 1 FROM emails WHERE order_id = $1", [number]);
    if (already[0]) return;
    const email = {
      to: o.email as string,
      subject: `Order ${number} confirmed`,
      text: `Thank you for your order. You paid ${pounds(o.total_cents)} with your ${o.brand} ending ${o.last4}.`,
    };
    if (mailUrl !== undefined) {
      const response = await fetch(mailUrl, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(email),
      });
      await response.arrayBuffer();
      if (!response.ok) throw new Error(`the mail provider answered ${response.status}`);
    }
    await deps.pool.query("INSERT INTO emails (order_id, recipient, subject, body, sent_at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (order_id) DO NOTHING", [
      number,
      email.to,
      email.subject,
      email.text,
      deps.now(),
    ]);
  };
}

async function route(deps: Deps, req: IncomingMessage): Promise<Reply> {
  const url = new URL(req.url ?? "/", "http://cart");
  let parts: string[];
  try {
    parts = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
  } catch {
    return json(404, { error: "not_found" });
  }
  const method = req.method ?? "GET";
  const is = (m: string, ...shape: (string | null)[]) =>
    method === m && parts.length === shape.length && shape.every((s, i) => s === null || s === parts[i]);

  if (is("GET", "healthz")) {
    await deps.pool.query("SELECT 1");
    return json(200, { ok: true });
  }
  if (is("GET", "api", "products")) return json(200, await deps.pricing.products(url.searchParams.get("q")?.trim() ?? ""));
  if (is("GET", "api", "products", null)) {
    const product = await deps.pricing.product(parts[2]!);
    return "refused" in product ? refuse(product.refused) : json(200, product.found);
  }
  if (is("POST", "api", "carts")) {
    const { rows } = await deps.pool.query("INSERT INTO carts (customer_id, created_at) VALUES ($1, $2) RETURNING id", [CUSTOMER, deps.now()]);
    const view = await cartView(deps, String(rows[0].id));
    return json(201, view.body);
  }
  if (is("GET", "api", "carts", null)) return cartView(deps, parts[2]!);
  if (is("POST", "api", "carts", null, "items")) return addItem(deps, parts[2]!, await readJson(req));
  if (is("PUT", "api", "carts", null, "items", null)) return setQuantity(deps, parts[2]!, parts[4]!, await readJson(req));
  if (is("PUT", "api", "carts", null, "code")) return setCode(deps, parts[2]!, await readJson(req));
  if (is("DELETE", "api", "carts", null, "code")) return removeCode(deps, parts[2]!);
  if (is("POST", "api", "carts", null, "checkout")) return checkout(deps, parts[2]!, await readJson(req));
  if (is("GET", "api", "cards")) return cards(deps);
  if (is("GET", "api", "orders")) return orders(deps);
  if (is("GET", "api", "orders", null)) return order(deps, parts[2]!);
  if (is("GET") || is("HEAD")) return webFile(deps, "index.html");
  if ((method === "GET" || method === "HEAD") && parts.length === 1 && parts[0] !== "api") return webFile(deps, parts[0]!);
  return json(404, { error: "not_found" });
}

/** The request handler for node:http. */
export function handler(deps: Deps) {
  return (req: IncomingMessage, res: ServerResponse): void => {
    route(deps, req)
      .catch((error: unknown) => {
        if (error instanceof Reply) return error;
        if (error instanceof PricingUnavailable) return json(502, { error: "pricing_unavailable", detail: error.message });
        console.error(error);
        return json(500, { error: "internal" });
      })
      .then((reply) => {
        if (reply.file) {
          res.writeHead(reply.status, { "content-type": reply.file.type, "content-length": reply.file.bytes.length });
          res.end(req.method === "HEAD" ? undefined : reply.file.bytes);
          return;
        }
        res.writeHead(reply.status, { "content-type": "application/json; charset=utf-8" });
        res.end(JSON.stringify(reply.body));
      });
  };
}
