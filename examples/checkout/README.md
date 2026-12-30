# The checkout: Spul's reference app

A small checkout built to be tested, not to be clever. Spul climbs its
adoption ladder on it, as it did on its own live view, with services
behind the client written in more than one language.

| Part | Here | What it is |
| --- | --- | --- |
| Web client | `web/` | TypeScript, no framework. Add items, apply a discount code, choose a saved card, pay, see the confirmation. Built into `dist/web`, which the cart service serves. |
| Android app | `android/` | Kotlin: Jetpack Compose, a screen of Views and a web page for the receipt. The same checkout as the web client's, with tests of its own ([android/README.md](android/README.md)). |
| Suite | `suite/`, `harness/`, `tapes/` | The web client's tests, through Spul, by role and name only, with both services answered from tapes. `suite/services.e2e.ts` runs both services instead. |
| Cart service | `cart/` | Node.js (`node:http`, `pg`). Carts, saved cards, orders, and a job queue in Postgres that emails each order's receipt. Calls pricing for every price. |
| Pricing service | `pricing/` | Python (asyncio, aiohttp, asyncpg). Quotes a cart's lines: the catalogue, discount codes with tiers, VAT. |
| Databases | `db/<name>/migrations` | One Postgres database per service, built by applying its `.sql` files in name order. |

Amounts are whole pence. A discount comes off the subtotal, then 20% VAT
is added to what is left; every percentage rounds half up.

## The suite

The suite drives the web client through a real Spul daemon at the
repository's root (the one that runs the suite, or else `$SPUL_BIN up`), so the root
`spul.toml`'s `[world]` applies: the network is gated, the page and its
script come from fixtures over `dist/web`, and every call to `/api` is
answered from the test's tape, `tapes/<test>.json`. No service and no
Postgres run, and the client opens at `http://checkout.test/`, which
nothing serves. A request no fixture or tape answers fails the test with
its name.

The rules are the e2e suite's (`AGENTS.md`): elements are found by role
and accessible name only (`harness/checkout.ts`), with no sleeps, waits,
retries or polling, which `npm run lint -w @spul/checkout` checks with
the e2e suite's lint (over the snapshots' setup functions too); each file names its one live dependency; tests take
`test` from `harness/harness.ts`, which reports a tool error as a TODO.

`a cart with three items opens as it was left` starts from the
`cart-with-3-items` snapshot. Its setup function,
`snapshots/carts.ts#cartWith3Items`, builds it through the client in a
session of its own, which the harness saves before the test's session
restores it.

```sh
SPUL_BIN=$PWD/target/debug/spul npm run e2e -w @spul/checkout                            # from tapes (needs a browser, as the browser tests do)
SPUL_BIN=$PWD/target/debug/spul npm run record -w @spul/checkout                         # re-record tapes/
```

Recording runs the pricing service from `pricing/.venv`, so build it first
with `spul build py:checkout-pricing`.

That sets `SPUL_RECORD_TAPES=1`, with which the suite's daemon records, and
its files run one at a time, since the services have fixed ports. A daemon
started with `--record-tapes` sets it too, so
`spul mcp --record-tapes` and its `test_run` re-record these tapes as well.
For the `client: ...` and
`API: ...` tests Spul starts both services itself, each on a fresh
database, and writes down what they answered: the page, and each other. The
root `spul.toml` says where a `client: ...` test's tape comes from
(`tapes = { slice = "checkout" }`), since the test itself runs no service.
The page and its script are not taped: the world's fixtures answer them from
`dist/web`. The test that starts from a snapshot is the exception: the
harness runs the services for it, as a slice cannot keep a snapshot's
databases yet. Recording needs Postgres, so not as root.

Each taped answer holds the hash of the code that gave it. It is
`provisional` until someone who has read it says `"status": "accepted"` and
who they are (`accepted_by`) in the tape. A test that replays such an answer
still passes or fails as usual, and its run says `tape <path> is
provisional`. Once a service's code has changed the run says `tape <path> is
stale`: record again, and review what changed on the tapes with the change
that caused it. Record when the client asks for something new, too.

Those answers are also the services' contracts: pricing's with the cart, and
the cart's with the page. `npm run e2e` checks them first
(`suite/contracts.e2e.ts`) and runs no client test if one is broken. Check
one by itself with:

```sh
$SPUL_BIN contract check --service pricing --direction receiver
$SPUL_BIN contract check --service cart --direction sender
```

The first starts pricing alone, asks it each recorded request again and
compares the shapes of its answers. Rename a key of its quote and it fails,
naming the key, while the browser tests still pass from their tapes. The
second does the same with the cart, and compares what the cart asks pricing.

## The tests across both services

`suite/services.e2e.ts` tests the two services together. Each `API: ...`
test starts a browserless session: Spul starts the cart with its Node.js
probe and pricing with its Python one, each on a Postgres database built
from its migrations, on the world's virtual clock. A request goes in with
`session.send`, which resolves once both services have settled, the
receipt's job included, and `session.history` checks what each of them did.
The `whole: ...` tests open the web client the cart serves in a browser
instead, in front of the same two services: a tap settles once the page and
both services have, and the run holds what each did, in one trace. One of
them puts a wrong discount tier in pricing's database and checks that the
run's first divergence names the call to pricing and the query behind the
wrong total. Two run the same slice with pricing's probe switched off
(`probe = false`): the call to pricing still goes through Spul, in the
payment's trace and subject to the world's faults, and the run declares
`service:pricing has no probe` instead of failing. A third starts that
pricing with OpenTelemetry's `opentelemetry-instrument`, and checks that the
spans it exports are under the cart's calls that led to them. The root
`spul.toml` declares the services (`[services]`, `[databases]`) and gives
both sets of tests the `checkout` slice.

They need `pricing/.venv` and the Node.js probe
(`spul build py:checkout-pricing npm:@spul/probe-node`) and Postgres, so
not root, and ports 4001 and 4002 free. The `whole: ...` tests also need
`dist/web` and a browser.

## Scenarios for Spul's skills

`skills/` holds a scenario for each skill Spul ships for agents: a scripted
agent follows the skill in a copy of the checkout with a seeded bug, and must
reach the end state. [skills/README.md](skills/README.md) says how to write
one. They are a package of their own: `npm test -w @spul/skill-scenarios`.

## The cart service

```
GET    /healthz                   200 once its database answers
GET    /api/products?q=mug        the catalogue, from pricing: every product, or those with each word of q
GET    /api/products/:slug        {product}: {sku, name, unit_cents, slug, description}; 404 unknown_product
POST   /api/carts                 201 {cart}: a new, empty cart
GET    /api/carts/:id             {cart}: {id, code, code_refused, quote}
POST   /api/carts/:id/items       {sku, quantity}: adds to the line it has; 422 bad_quantity past 99
PUT    /api/carts/:id/items/:sku  {quantity}: 0 removes the line
PUT    /api/carts/:id/code        {code}: applies a discount code
DELETE /api/carts/:id/code        removes it
GET    /api/cards                 the customer's saved cards, and which have expired
POST   /api/carts/:id/checkout    {card, delivery?}: 201 {order}; 402 card_expired, 409 cart_empty or cart_closed, 422 bad_delivery
GET    /api/orders                {orders}, newest first: {number, placed_at, total_cents}
GET    /api/orders/:number        {order}, with its receipt's status: queued, sent or failed
```

An order's `delivery` is `{name, address, town, postcode}`. A `bad_delivery`
lists in `fields` each one that is left out, and `postcode` when it is not a
full UK one. The client here does not ask for a
delivery, so an order without one is placed too.

It also serves the built web client (`/` and its script) from `WEB_DIR`,
`dist/web` by default, so the client calls `/api` on its own origin.
It reads `PORT`, `DATABASE_URL` and `SPUL_SERVICE_PRICING_URL`, the only
way it reaches pricing, so every call between the two passes through
Spul's world. `MAIL_URL`, when set, is a mail provider it POSTs each
receipt to (`{to, subject, text}`); either way the receipt is recorded in
the `emails` table. It finds the jobs an earlier run left before it takes
a request, then prints `cart listening on <url>`.

Paying places the order and enqueues its receipt in one transaction, and
every change to a cart takes the cart's row lock, so a change lands
before the order or is refused with 409 `cart_closed`. The
queue (`cart/src/queue.ts`) is a Postgres table: a job is claimed with
`FOR UPDATE SKIP LOCKED` and runs at least once (a receipt already
recorded is not sent again), and a failed job waits for the service's
periodic work, `order-email-retry`, every 10 minutes
(`ORDER_EMAIL_RETRY_MS`), up to 5 attempts. The retry is still a plain
`setInterval`, which the cart does not yet tell the Node.js service probe is
its periodic work, so advancing the clock to the next timer can stop at it.

The queue reports each job to that probe with `job("jobs", kind, id)`
(`probe/node`): queued once the transaction that made it due commits, or the
retry or a restart queues it again, and run through it, up to marking its
row done or failed. So under Spul a receipt is work from the order until it
is sent, in the checkout's trace, and settling waits for it, though it runs
after the response. Without Spul the report only runs the job. Times come from the service's
own clock, never Postgres's `now()`, so a virtual clock decides them, as
it decides which cards have expired. The one customer, Sam Taylor, has
three saved cards: a Visa ending 4242, a Mastercard ending 4444 and a Visa
ending 0005 that expired in November 2025.

```toml
[services.cart]
start = ["node", "src/server.ts"]
dir = "examples/checkout/cart"
runtime = "node"
port = 4001
database = "cart"
ready = "/healthz"
periodic = [{ name = "order-email-retry", every_ms = 600000 }]

[databases.cart]
engine = "postgres"
migrations = "examples/checkout/db/cart/migrations"
```

## The pricing service

```
GET  /healthz   200 once its database answers
GET  /products  {products: [{sku, name, unit_cents, slug, description}]}, in display order;
                ?q= keeps those with each of its words in their name or description
GET  /products/{slug}  {product}, or 404 unknown_product
POST /quote     {lines: [{sku, quantity}], code?}
                -> {lines, subtotal_cents, discount, tax_cents, total_cents, currency}
                -> 422 {error, ...}: unknown_sku, unknown_code, code_needs_more, bad_lines, bad_code
                -> 400 {error: "bad_json"}: the body is not a JSON object
```

It reads `PORT` (`0` picks a free one) and `DATABASE_URL`, as Spul sets
them (`spec/services.md`), and prints `pricing listening on <url>` once it
accepts connections. It is a Python project of its own,
`pricing/pyproject.toml`, which Spul builds and tests as one
(`py:checkout-pricing`): its environment is `pricing/.venv`, holding its
dependencies and the test extra's, and its unit tests run with pytest. In
`spul.toml` it is declared with that environment's interpreter:

```toml
[services.pricing]
start = [".venv/bin/python", "-m", "pricing"]
dir = "examples/checkout/pricing"
runtime = "python"
port = 4002
database = "pricing"
ready = "/healthz"

[databases.pricing]
engine = "postgres"
migrations = "examples/checkout/db/pricing/migrations"
```

Each service has its own database, so migrations live under
`db/<database>/migrations`.

## Building and testing

```sh
spul build py:checkout-pricing npm:@spul/checkout    # pricing/.venv for the pricing service, dist/web for the web client
spul test --filter checkout-pricing                  # the pricing service's unit tests, with pytest
npm test -w @spul/checkout                           # the lint, both services against a real Postgres, then the suite
```

The pricing service is its own target, `py:checkout-pricing`.
`npm:@spul/checkout` depends on it, so its hash follows the pricing
service's, but a build that names targets builds only those: name both,
or run `spul build` with no targets or `spul ci`, which build every
target. Spul's Python adapter makes `pricing/.venv` with `SPUL_PYTHON`,
or `python3` (`python` on Windows), which must be 3.11 or later, and, since
the project has no build system, installs only what
`pricing/pyproject.toml` lists: the service runs from its source
directory. Without that environment the checkout's own tests stop at once
and say to run `spul build py:checkout-pricing`.

The tests against Postgres start a throwaway server of their own (see
`scripts/postgres.ts`): Postgres from `SPUL_POSTGRES_BIN`, `pg_config` or
`/usr/lib/postgresql/<version>/bin`. Postgres will not run as root. Without
a usable Postgres those tests skip, unless `SPUL_REQUIRE_POSTGRES=1`.

`test/probe.test.ts` runs the cart with the Node.js service probe loaded
(`probe/node/dist/probe.js`, from `npm run build -w @spul/probe-node`)
against a small fake daemon, and checks that a paid order's receipt is
work, in the checkout's trace, until its job is marked done.
