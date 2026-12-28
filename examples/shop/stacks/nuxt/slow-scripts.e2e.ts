// @live spul-daemon: a real Spul daemon runs the Nuxt shop and drives it in a browser.
// The server sends the page whole, so its button can be tapped long before the
// scripts that make it work have come (../../slow-scripts holds them). A tap
// that early sends the bare form, which loads the page again and puts nothing
// in the basket. Spul waits by itself, so there is no wait here.
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";

const open = opener({ package: "@spul/shop-nuxt", url: "http://shop-nuxt-slow/" });

test("the first tap on a page whose scripts are slow works", async () => {
  const shop = await open("/products/enamel-mug");
  await shop.addToBasket().tap();
  await expect(shop.done("Added 1 × Enamel mug to your basket.")).toBeVisible();
});
