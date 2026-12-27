// What an order comes to, mounted alone in a real browser from each shop's own
// component, as its own bundler builds it. The shops give theirs other props,
// so each says how it takes the totals; what a person reads is the same.
import { expect } from "../../../client/ts/src/index.ts";
import { componentTests } from "../../../liveview/test/component.ts";

/** What a basket comes to, in pence. */
export interface Totals {
  subtotal: number;
  discount: { code: string; percent: number; amount: number } | null;
  vat: number;
  total: number;
}

const FULL: Totals = { subtotal: 3250, discount: null, vat: 650, total: 3900 };
const REDUCED: Totals = { subtotal: 3250, discount: { code: "WELCOME10", percent: 10, amount: 325 }, vat: 585, total: 3510 };

/** The tests of component `name` in spul.toml, which takes `props(totals)`. */
export function orderSummaryTests(name: string, props: (totals: Totals) => Record<string, unknown>): void {
  const test = componentTests(name);

  test("the summary adds up what an order comes to", async (session) => {
    await session.mount(name, props(FULL));
    const row = (text: string) => session.app.role("row", text);
    await expect(row("Subtotal £32.50")).toBeVisible();
    await expect(row("VAT £6.50")).toBeVisible();
    await expect(row("Total £39.00")).toBeVisible();
  });

  test("a discount has a line only when there is one", async (session) => {
    const discount = session.app.role("row", "Discount WELCOME10 (10%) −£3.25");
    await session.mount(name, props(REDUCED));
    await expect(discount).toBeVisible();
    await session.mount(name, props(FULL));
    await expect(discount).toBeHidden();
  });
}
