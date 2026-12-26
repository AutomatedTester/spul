// @live spul-daemon: a real Spul daemon runs the shop and drives it in a browser.
// The shop's end-to-end tests. They run unchanged against the shop in every
// stack: nothing here asks which one it is on (../README.md).
import { expect } from "../../../client/ts/src/index.ts";
import { opener, test, type Stack } from "./harness.ts";
import type { Delivery } from "./shop.ts";

const HOME: Delivery = { name: "Sam Taylor", address: "12 Candlemaker Row", town: "Edinburgh", postcode: "EH1 2QE" };

/** Registers the shop's tests against one stack's shop. */
export function shopSuite(stack: Stack): void {
  const open = opener(stack);

  test("the catalogue lists every product, and a search narrows it", async () => {
    const shop = await open();
    await expect(shop.heading("Catalogue")).toBeVisible();
    for (const name of ["House blend beans, 250 g", "Enamel mug", "Paper filters, pack of 100", "Hand grinder"]) {
      await expect(shop.product(name)).toBeVisible();
    }
    await shop.search().type("campfire MUG");
    await shop.startSearch().tap();
    await expect(shop.product("Enamel mug")).toBeVisible();
    await expect(shop.product("Hand grinder")).toBeHidden();
    await shop.search().type("teapot");
    await shop.startSearch().tap();
    await expect(shop.says("No products match “teapot”.")).toBeVisible();
  });

  test("a search can be opened from its address", async () => {
    const shop = await open("/?q=grinder");
    await expect(shop.search()).toHaveValue("grinder");
    await expect(shop.product("Hand grinder")).toBeVisible();
    await expect(shop.product("Enamel mug")).toBeHidden();
  });

  test("a product's page describes it and puts it in the basket", async () => {
    const shop = await open();
    await shop.product("Enamel mug").tap();
    await expect(shop.heading("Enamel mug")).toBeVisible();
    await expect(shop.says("Holds 350 ml, survives a campfire, and chips with character.")).toBeVisible();
    await expect(shop.quantity()).toHaveValue("1");
    await shop.quantity().type("2");
    await shop.addToBasket().tap();
    await expect(shop.done("Added 2 × Enamel mug to your basket.")).toBeVisible();
    await shop.menu("Basket").tap();
    await expect(shop.line("Enamel mug").role("text", "2 × £12.00")).toBeVisible();
    await expect(shop.line("Enamel mug").role("text", "£24.00")).toBeVisible();
  });

  test("the basket adds VAT, and follows each change to a quantity", async () => {
    const shop = await open();
    await shop.buy("Enamel mug", 2);
    await shop.buy("House blend beans, 250 g");
    await shop.menu("Basket").tap();
    await expect(shop.total("Subtotal £32.50")).toBeVisible();
    await expect(shop.total("VAT £6.50")).toBeVisible();
    await expect(shop.total("Total £39.00")).toBeVisible();
    await shop.oneMore("House blend beans, 250 g").tap();
    await expect(shop.total("Total £49.20")).toBeVisible();
    await shop.oneFewer("Enamel mug").tap();
    await expect(shop.line("Enamel mug").role("text", "1 × £12.00")).toBeVisible();
    await expect(shop.total("Total £34.80")).toBeVisible();
  });

  test("one fewer than one, or Remove, takes a line away", async () => {
    const shop = await open();
    await shop.buy("Hand grinder");
    await shop.buy("Enamel mug", 3);
    await shop.menu("Basket").tap();
    await shop.oneFewer("Hand grinder").tap();
    await expect(shop.line("Hand grinder")).toBeHidden();
    await shop.remove("Enamel mug").tap();
    await expect(shop.says("Your basket is empty.")).toBeVisible();
  });

  test("a basket is still there when its address is opened directly", async () => {
    const shop = await open();
    await shop.buy("Paper filters, pack of 100", 2);
    await shop.visit("/basket");
    await expect(shop.line("Paper filters, pack of 100").role("text", "2 × £4.50")).toBeVisible();
  });

  test("a discount code takes its percentage off before VAT, until it is removed", async () => {
    const shop = await open();
    await shop.buy("Enamel mug", 2);
    await shop.buy("House blend beans, 250 g");
    await shop.menu("Basket").tap();
    await shop.code().type("welcome10");
    await shop.applyCode().tap();
    await expect(shop.says("WELCOME10 applied.")).toBeVisible();
    await expect(shop.total("Discount WELCOME10 (10%) −£3.25")).toBeVisible();
    await expect(shop.total("VAT £5.85")).toBeVisible();
    await expect(shop.total("Total £35.10")).toBeVisible();
    await shop.removeCode("WELCOME10").tap();
    await expect(shop.total("Total £39.00")).toBeVisible();
    await expect(shop.code()).toBeVisible();
  });

  test("a code that does not apply says why", async () => {
    const shop = await open();
    await shop.buy("Enamel mug");
    await shop.menu("Basket").tap();
    await shop.code().type("NOPE");
    await shop.applyCode().tap();
    await expect(shop.says("NOPE is not a discount code.")).toBeVisible();
    await shop.code().type("BULK");
    await shop.applyCode().tap();
    await expect(shop.says("BULK needs a subtotal of £50.00 or more.")).toBeVisible();
    await expect(shop.total("Total £14.40")).toBeVisible();
  });

  test("checking out names each thing that is missing", async () => {
    const shop = await open();
    await shop.buy("House blend beans, 250 g");
    await shop.menu("Basket").tap();
    await shop.checkOut().tap();
    await shop.pay("£10.20").tap();
    await expect(shop.says("Enter your full name.")).toBeVisible();
    await expect(shop.says("Enter your address.")).toBeVisible();
    await expect(shop.says("Enter your town or city.")).toBeVisible();
    await expect(shop.says("Enter your postcode.")).toBeVisible();
    await expect(shop.says("Choose a card.")).toBeVisible();
    await shop.deliverTo({ ...HOME, postcode: "EH1" });
    await shop.card("Visa ending 4242, expires 12/2030").tap();
    await shop.pay("£10.20").tap();
    await expect(shop.says("Enter a full UK postcode, such as EH1 1YZ.")).toBeVisible();
    await expect(shop.says("Enter your full name.")).toBeHidden();
    await expect(shop.field("Full name")).toHaveValue("Sam Taylor");
  });

  test("paying confirms the order, empties the basket and sends a receipt", async () => {
    const shop = await open();
    await shop.buy("House blend beans, 250 g");
    await shop.menu("Basket").tap();
    await shop.checkOut().tap();
    await shop.deliverTo(HOME);
    await shop.card("Visa ending 4242, expires 12/2030").tap();
    await shop.pay("£10.20").tap();
    await expect(shop.heading("Order 1001")).toBeVisible();
    await expect(shop.done("Thank you. Your order is confirmed.")).toBeVisible();
    await expect(shop.says("Paid £10.20 with Visa ending 4242.")).toBeVisible();
    await shop.menu("Basket").tap();
    await expect(shop.says("Your basket is empty.")).toBeVisible();
    await shop.menu("Orders").tap();
    // The receipt is sent by a background job, and paying was not over until
    // that was: the page says so the next time it is read.
    await shop.order(1001).tap();
    await expect(shop.says("Placed on 1 January 2026.")).toBeVisible();
    await expect(shop.says("A receipt was sent to sam@example.com.")).toBeVisible();
  });

  test("an expired card is declined, and another can be chosen", async () => {
    const shop = await open();
    await shop.buy("Enamel mug");
    await shop.menu("Basket").tap();
    await shop.checkOut().tap();
    await shop.deliverTo(HOME);
    await shop.card("Visa ending 0005, expired 11/2025").tap();
    await shop.pay("£14.40").tap();
    await expect(shop.problem("Your Visa ending 0005 expired in 11/2025. Choose another card.")).toBeVisible();
    await shop.card("Mastercard ending 4444, expires 08/2028").tap();
    await shop.pay("£14.40").tap();
    await expect(shop.says("Paid £14.40 with Mastercard ending 4444.")).toBeVisible();
  });

  test("an order can be opened from its address, and an unknown page says so", async () => {
    const shop = await open("/orders");
    await expect(shop.says("You have not ordered anything yet.")).toBeVisible();
    await shop.buy("Hand grinder");
    await shop.menu("Basket").tap();
    await shop.checkOut().tap();
    await shop.deliverTo(HOME);
    await shop.card("Mastercard ending 4444, expires 08/2028").tap();
    await shop.pay("£47.94").tap();
    await shop.visit("/orders/1001");
    await expect(shop.heading("Order 1001")).toBeVisible();
    await expect(shop.done("Thank you. Your order is confirmed.")).toBeHidden();
    await shop.visit("/no-such-page");
    await expect(shop.heading("Page not found")).toBeVisible();
  });
}
