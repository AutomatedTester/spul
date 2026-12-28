// @live spul-daemon: a real Spul daemon serves the React shop's build and drives it in a browser, in front of the checkout's services.
import { readdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";
import type { Shop } from "../../suite/shop.ts";

// What only a single-page app does. The root spul.toml holds back the answers
// that these tests let go, by the test's name.
const ORIGIN = "http://cart";
const open = opener({ package: "@spul/shop-react", url: `${ORIGIN}/` });

const get = (path: string) => ({ stream: "network", method: "GET", url: `${ORIGIN}${path}` }) as const;

/** The address of the code of one page, which the build names after it. */
function codeOf(page: string): string {
  const assets = resolve(import.meta.dirname, "../../../shop-react/dist/assets");
  const file = readdirSync(assets).find((name) => name.startsWith(`${page}-`) && name.endsWith(".js"));
  if (file === undefined) throw new Error(`the build has no code of its own for ${page}`);
  return `/assets/${file}`;
}

/** Moves the test's clock, and with it the answers that are held back. */
const pass = (shop: Shop, ms: number) => shop.session.caller.call("clock.advance", { session: shop.session.id, ms });

test("moving between screens never loads a second page", async () => {
  const shop = await open();
  await shop.product("Enamel mug").tap();
  await shop.addToBasket().tap();
  await shop.menu("Basket").tap();
  await shop.checkOut().tap();
  await shop.deliverTo({ name: "Sam Taylor", address: "1 High Street", town: "Edinburgh", postcode: "EH1 1YZ" });
  await shop.card("Visa ending 4242, expires 12/2030").tap();
  await shop.pay("£14.40").tap();
  await expect(shop.heading("Order 1001")).toBeVisible();
  await shop.menu("Orders").tap();
  await shop.order(1001).tap();
  await expect(shop.heading("Order 1001")).toBeVisible();
  await shop.session.history.once(get("/"));
  for (const path of ["/products/enamel-mug", "/basket", "/checkout", "/orders", "/orders/1001"]) {
    await shop.session.history.never(get(path));
  }
});

test("back and forward move between screens on the one page", async () => {
  const shop = await open();
  await shop.product("Enamel mug").tap();
  await shop.addToBasket().tap();
  await shop.menu("Basket").tap();
  await expect(shop.heading("Basket")).toBeVisible();
  await shop.session.lifecycle({ event: "back" });
  await expect(shop.heading("Enamel mug")).toBeVisible();
  await shop.session.lifecycle({ event: "back" });
  await expect(shop.product("Hand grinder")).toBeVisible();
  await shop.session.lifecycle({ event: "forward" });
  await expect(shop.heading("Enamel mug")).toBeVisible();
  await shop.session.lifecycle({ event: "forward" });
  await expect(shop.heading("Basket")).toBeVisible();
  await expect(shop.line("Enamel mug")).toBeVisible();
  await shop.session.history.once(get("/"));
  for (const path of ["/products/enamel-mug", "/basket"]) {
    await shop.session.history.never(get(path));
  }
});

test("back returns to the search that was made, and to what it found", async () => {
  const shop = await open();
  await shop.search().type("grinder");
  await shop.startSearch().tap();
  await shop.product("Hand grinder").tap();
  await expect(shop.heading("Hand grinder")).toBeVisible();
  await shop.session.lifecycle({ event: "back" });
  await expect(shop.product("Hand grinder")).toBeVisible();
  await expect(shop.product("Enamel mug")).toBeHidden();
  await expect(shop.search()).toHaveValue("grinder");
  await shop.session.lifecycle({ event: "back" });
  await expect(shop.product("Enamel mug")).toBeVisible();
  await expect(shop.search()).toHaveValue("");
  await shop.session.history.once(get("/"));
  await shop.session.history.never(get("/?q=grinder"));
});

test("a screen opened directly is the one page that is loaded", async () => {
  const shop = await open("/products/hand-grinder");
  await expect(shop.heading("Hand grinder")).toBeVisible();
  await shop.menu("Catalogue").tap();
  await expect(shop.product("Enamel mug")).toBeVisible();
  await shop.session.history.once(get("/products/hand-grinder"));
  await shop.session.history.never(get("/"));
});

test("a screen's code is loaded on the first visit, and only then", async () => {
  const shop = await open();
  const code = get(codeOf("BasketPage"));
  await shop.session.history.never(code);
  await shop.menu("Basket").tap();
  await expect(shop.says("Your basket is empty.")).toBeVisible();
  await shop.session.history.once(code);
  await shop.menu("Catalogue").tap();
  await shop.menu("Basket").tap();
  await expect(shop.says("Your basket is empty.")).toBeVisible();
  await shop.session.history.once(code);
});

test("a new quantity is shown at once, and undone when it is refused", async () => {
  const shop = await open();
  await shop.buy("Enamel mug", 2);
  await shop.menu("Basket").tap();
  await shop.oneMore("Enamel mug").tap();
  await expect(shop.line("Enamel mug").role("text", "3 × £12.00")).toBeVisible();
  await expect(shop.problem("Something went wrong. Try again in a moment.")).toBeHidden();
  await pass(shop, 2000);
  await expect(shop.problem("Something went wrong. Try again in a moment.")).toBeVisible();
  await expect(shop.line("Enamel mug").role("text", "2 × £12.00")).toBeVisible();
  await expect(shop.total("Total £28.80")).toBeVisible();
});

test("the answer to an earlier search does not replace a later one's", async () => {
  const shop = await open();
  await shop.search().type("mug");
  await shop.startSearch().tap();
  // The answer is held back, so what was there before still is.
  await expect(shop.product("Hand grinder")).toBeVisible();
  await shop.search().type("grinder");
  await shop.startSearch().tap();
  await expect(shop.product("Hand grinder")).toBeVisible();
  await expect(shop.product("Enamel mug")).toBeHidden();
  await pass(shop, 2000);
  await expect(shop.product("Hand grinder")).toBeVisible();
  await expect(shop.product("Enamel mug")).toBeHidden();
});
