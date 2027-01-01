# The shop: one small shop, in every web framework Spul supports

Each directory `examples/shop-<stack>` is the same small coffee shop, written
as a team that uses that framework every day would write it. One end-to-end
suite, in `suite/`, runs unchanged against all of them: that is the proof that
a Spul test does not depend on the framework behind the page.

This page fixes what a person can see and do, and nothing else.

## What is the shop's, and what is the framework's

The suite finds things by role and accessible name, so those are fixed below,
and so are the addresses, the words and the money. Everything else belongs to
the stack, and should look at home there:

- the project's layout, package manager and lockfile, as the framework's own
  starter makes them;
- how data is loaded, cached and changed, how forms are submitted and checked,
  and which of the ecosystem's usual libraries do it;
- the design. These are not copies of one stylesheet;
- its own tests, with its own runner, in its own places.

An app is never bent to suit Spul. No test ids, no hooks, no flags that only a
test sets. Where a shop written the normal way shows a gap in Spul, Spul is
what changes.

A shop runs on its production build in the suite, over plain HTTP, as it would
behind a proxy that ends TLS. Settings that need HTTPS at the application
itself (a redirect to it, `Secure` cookies) come from the environment, as a
team that deploys to more than one place has them.

## Its pages

Every page has a `navigation` named `Shop` with the links `Catalogue`,
`Basket` and `Orders`. While something other than the basket is on screen the
link may show how many things are in it, but not in its accessible name.
The one customer is Sam Taylor, sam@example.com, who is always signed in.

| Address | Heading | What is on it |
| --- | --- | --- |
| `/` | `Catalogue` | A `list` named `Products`, with a link for each product, by its name, and its price. A `searchbox` named `Search products` with a `Search` button. `/?q=mug` is the same page, searched. |
| `/products/<slug>` | the product's name | Its description and price, a `spinbutton` named `Quantity` (from 1 to 99), and `Add to basket`. |
| `/basket` | `Basket` | A `group` for each product, named after it. A `table` named `Order summary`. The discount code. A link, `Check out`. |
| `/checkout` | `Checkout` | The delivery form and the saved cards, with `Pay £10.20` for whatever the total is. |
| `/orders` | `Orders` | A link for each order, newest first, named `Order 1001`, with its date and total. |
| `/orders/<number>` | `Order 1001` | What was bought, when, what it cost, how it was paid, and where its receipt is. |
| anything else | `Page not found` | A link back, `Go to the catalogue`. |

Every address works when it is opened directly, and when the page is loaded
again. Back and forward go where a person expects.

### The words

| When | A person reads |
| --- | --- |
| A search finds nothing | `No products match “teapot”.` |
| Something is added | `Added 2 × Enamel mug to your basket.`, in a `status` |
| The basket is empty | `Your basket is empty.` |
| A line of the basket | `2 × £12.00` and `£24.00`, with the buttons `One fewer`, `One more` and `Remove` |
| The order summary | a `row` each for `Subtotal £32.50`, `Discount WELCOME10 (10%) −£3.25` when there is one, `VAT £5.85` and `Total £35.10` |
| The code form | a `textbox` named `Discount code` and `Apply` |
| A code is applied | `WELCOME10 applied.`, with a button `Remove WELCOME10` in place of the form |
| A code is unknown | `NOPE is not a discount code.` |
| A code needs more | `BULK needs a subtotal of £50.00 or more.` |
| Delivery | `textbox`es named `Full name`, `Address`, `Town or city` and `Postcode` |
| One is left out | `Enter your full name.`, `Enter your address.`, `Enter your town or city.`, `Enter your postcode.`, each with its field, which is `invalid` |
| A postcode is not one | `Enter a full UK postcode, such as EH1 1YZ.` |
| Saved cards | `radio`s named `Visa ending 4242, expires 12/2030`, or `Visa ending 0005, expired 11/2025` |
| None is chosen | `Choose a card.` |
| A card has expired | `Your Visa ending 0005 expired in 11/2025. Choose another card.`, in an `alert` |
| An order has been paid | `/orders/1001`, with `Thank you. Your order is confirmed.` in a `status`, the first time it is shown |
| When it was placed | `Placed on 1 January 2026.` |
| How it was paid | `Paid £10.20 with Visa ending 4242.` |
| The receipt is waiting | `A receipt is on its way to sam@example.com.` |
| The receipt has gone | `A receipt was sent to sam@example.com.` |
| No orders yet | `You have not ordered anything yet.` |
| The shop cannot be reached | `Something went wrong. Try again in a moment.`, in an `alert`, with a button `Try again` where the page can load again by itself |

Each of these is a sentence of its own, and is on the page once: not both
beside a field and in a list of what is wrong.

Dates are read as `1 January 2026`, in UTC. Money is read as `£1,234.50`.

A page that is waiting for its data says so in the way usual for its stack.
The suite never sees it, since Spul acts once the page has settled, and each
shop's own tests check it.

### What it does

- The basket belongs to the browser: closing the page and opening it again
  keeps it, which each shop's own tests check. It ends when it is paid for.
- Adding a product that is in the basket adds to its line. Lines keep the
  order they were first added in. `One fewer` than one removes the line.
- A quantity is from 1 to 99.
- The shop says what is wrong with a form, and the browser does not: `Pay` can
  be pressed on an empty form, and brings back every sentence that applies.
- A form that is refused, or a card that is declined, keeps what was typed.
- An order's receipt is an email, sent by a background job once the order is
  placed, and tried again ten minutes later when the mail provider fails.
- Paying twice for one basket places one order.

## Its data

| Slug | SKU | Name | Price | Description |
| --- | --- | --- | --- | --- |
| `house-blend-beans` | `BEANS-250` | House blend beans, 250 g | £8.50 | Chocolate and hazelnut, roasted in small batches every Tuesday. |
| `enamel-mug` | `MUG` | Enamel mug | £12.00 | Holds 350 ml, survives a campfire, and chips with character. |
| `paper-filters` | `FILTERS-100` | Paper filters, pack of 100 | £4.50 | Unbleached cones for one to four cups. |
| `hand-grinder` | `GRINDER` | Hand grinder | £39.95 | Steel burrs, eighteen settings, and no batteries. |

| Code | From a subtotal of | Discount |
| --- | --- | --- |
| `WELCOME10` | £0.00 | 10% |
| `BULK` | £50.00 | 5% |
| `BULK` | £100.00 | 10% |

Codes are read without regard to case. Sam's cards are a Visa ending 4242
(12/2030), a Mastercard ending 4444 (08/2028) and a Visa ending 0005 that
expired in 11/2025. A card works until the end of its month.

Amounts are kept as whole pence. A discount comes off the subtotal, then 20%
VAT is added to what is left, and every percentage rounds half up. Orders are
numbered from 1001. Times come from the application's clock and never from the
database's.

The search finds a product when each word typed is somewhere in its name or
description, without regard to case.

## What is behind the page

A stack that has a server (Next.js, Nuxt, Rails, Django) is the whole shop: it
has a Postgres database of its own, migrated by the framework's own tool, and
sends receipts with the job runner usual there.
Each night Rails and Django are also tested on MySQL. What a team on MySQL
writes in another way is in `mysql/<stack>.patch`, and this puts the shop on it:

```sh
node examples/shop/scripts/versions.ts mysql rails
```

Its own tests then find their server by `DATABASE_URL`.

A stack that has none (React, Vue and Angular single-page apps) stands in
front of the services of [`examples/checkout`](../checkout/README.md), at
`/api` on its own origin. FastAPI is the other half of that pair: it answers
the same `/api` itself, and serves the React shop's build. The checkout's
README lists that API. The shop needs these of it too:

```
GET    /api/products?q=mug        the catalogue, searched; each with its slug and description
GET    /api/products/:slug        {product}; 404 unknown_product
POST   /api/carts/:id/items       {sku, quantity}: adds to what is there
GET    /api/orders                {orders}, newest first: number, placed_at, total_cents
POST   /api/carts/:id/checkout    takes {card, delivery}: {name, address, town, postcode}; 422 bad_delivery, with the fields that are wrong
```

## The suite

`suite/shop.ts` describes the pages by meaning, and `suite/suite.ts` holds the
tests. A stack runs them from a package of its own in `stacks/<stack>`,
`@spul/shop-<stack>`, whose one shared test file is:

```ts
// @live spul-daemon: a real Spul daemon runs the Rails shop and drives it in a browser.
import { shopSuite } from "../../suite/suite.ts";

shopSuite({ package: "@spul/shop-rails", url: "http://shop-rails/" });
```

`url` is where the shop is in Spul's world: its service in `spul.toml`, whose
`[world]` gives that package's tests the slice they run on. A single-page shop
is files with no service of its own: its `url` is the cart's, `http://cart/`,
and a fixture answers with the build for every address but `/api/*`. Tests of
what is special to a stack go in a second file beside it.

`suite/pricing-bug.ts` is for a shop with a database of its own. It runs the
shop as it is and once more with one line of it wrong, in a copy of the
repository, and expects Spul to say which query is behind the wrong discount,
and which request asked it. The stack's `bug.e2e.ts` says which line. Where the
shop makes that query before a code is given, as the Rails one does, Spul names
it there: that is where the two runs first differ.

`slow-scripts/proxy.ts` holds back a shop's scripts, as a slow line does. It
runs as a service in front of the shop, so a stack whose server draws the
pages can test the first tap on one that is not live yet.

`stacks/angular/zone` is an app of its own: the shop's help page in an Angular
app that goes by zone.js, as those from before version 21 do.

`stacks/next/pages-router` is an app of its own: the shop's help pages on
Next.js's older router, which many teams still have beside the newer one.

`components/order-summary.ts` tests one component of a shop alone: what an
order comes to, mounted in a real browser. The shop's own bundler builds it, or
Vite for Next.js, as for that shop's own component tests.
Each of the React, Vue, Angular and Next.js shops says in
`stacks/<stack>/order-summary.component.ts` how its component takes the totals.

The rules are the e2e suite's (`AGENTS.md`). No test here asks which stack it
is on, and none may be skipped for one.

## Changes that no test checks

`scripts/gaps.ts` makes the change in `untested/<stack>.patch` to a copy of a
shop: a function that no test checks, beside a change that the shop's own
tests do check. It expects Spul's gap list to name the first and nothing else.
CI runs it after a shop's tests. When a change to a shop moves the lines that
the patch is on, `npm test -w examples/shop` fails: make the patch again.
