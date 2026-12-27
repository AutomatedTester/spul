// @live spul-daemon: a real Spul daemon runs the Next.js shop behind a slow line and drives it in a browser.
// The server has drawn the page long before its scripts arrive
// (../../slow-scripts/proxy.ts). The test does not mention it: Spul has to know when a
// tap does what it does on a live page.
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";

const SHOP = "http://shop-next-slow/";
const open = opener({ package: "@spul/shop-next", url: SHOP });

test("slow scripts: the first tap on a product shows it without loading a page", async () => {
  const shop = await open();
  await shop.product("Enamel mug").tap();
  await expect(shop.heading("Enamel mug")).toBeVisible();
  // Until React has taken the page over, its links are plain ones: the browser
  // leaves the page and asks for the product's address as it is. A live link
  // asks for the product's part alone, at the same path with a query.
  await shop.session.history.never({ stream: "network", method: "GET", url: `${SHOP}products/enamel-mug` });
});
