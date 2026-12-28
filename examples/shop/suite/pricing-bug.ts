// @live spul-daemon: a real Spul daemon runs the shop and drives it in a browser.
// A pricing bug on a server, seen in the browser: Spul says which query is
// behind the wrong total, or where that query first went wrong. The bug is
// each stack's own (../README.md).
import assert from "node:assert/strict";
import { expect } from "../../../client/ts/src/index.ts";
import type { Bug } from "./bug.ts";
import { opener, test, type Stack } from "./harness.ts";
import type { Shop } from "./shop.ts";

/** Registers the test. With `bug`, BULK takes 5% off a basket of £119.85
 * where it should take 10%. `query` is what
 * the first divergence has to say: the query that `bug` changes, and the
 * request it was for. */
export function pricingBug(stack: Stack, bug: Bug, query: RegExp): void {
  const open = opener(stack);

  test("a wrong discount is traced to the query behind it", async () => {
    const discounted = async (shop: Shop) => {
      await shop.buy("Hand grinder", 3);
      await shop.menu("Basket").tap();
      await shop.code().type("BULK");
      await shop.applyCode().tap();
    };
    const good = await open();
    await discounted(good);
    await expect(good.total("Total £129.43")).toBeVisible();
    const baseline = await open.finish();

    const bad = await open.withBug(bug);
    await discounted(bad);
    await expect(bad.total("Total £136.63")).toBeVisible();
    const run = await open.finish();

    const { outcome, first } = await open.compare(run, baseline);
    assert.equal(outcome, "diverged");
    assert.match(first!.line, query);
  });
}
