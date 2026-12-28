// @live spul-daemon: a real Spul daemon runs the Rails shop's production build with its job worker, and moves their clock.
// Rails' own part: a receipt that Postmark did not take is sent by the retry
// that ReceiptJob schedules. spul.toml resets this test's first call to
// Postmark, and answers the second.
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";

const open = opener({ package: "@spul/shop-rails", url: "http://shop-rails/" });
const TEN_MINUTES_MS = 10 * 60 * 1000;

test("a receipt that could not be sent is sent ten minutes later", async (t) => {
  const shop = await open();
  await shop.buy("Enamel mug");
  await shop.menu("Basket").tap();
  await shop.checkOut().tap();
  await shop.deliverTo({ name: "Sam Taylor", address: "12 Candlemaker Row", town: "Edinburgh", postcode: "EH1 2QE" });
  await shop.card("Visa ending 4242, expires 12/2030").tap();
  await shop.pay("£14.40").tap();
  await expect(shop.heading("Order 1001")).toBeVisible();
  // Read again: the job has had its first try by now, and this page may be older.
  await shop.visit("/orders/1001");
  await expect(shop.says("A receipt is on its way to sam@example.com.")).toBeVisible();

  const { session } = shop;
  const began = performance.now();
  await session.caller.call("clock.advance", { session: session.id, ms: TEN_MINUTES_MS });
  // Said, not checked: a slow machine is no fault of the shop's.
  t.diagnostic(`ten minutes on Spul's clock took ${Math.round(performance.now() - began)} ms`);

  await shop.visit("/orders/1001");
  await expect(shop.says("A receipt was sent to sam@example.com.")).toBeVisible();
});
