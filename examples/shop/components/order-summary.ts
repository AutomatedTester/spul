// What an order comes to, mounted alone in a real browser from each shop's own
// component. Vite or Angular builds it as in the shop itself; Next.js's own
// bundler can't build a component alone, so Vite does, as for that shop's own
// component tests. The shops give theirs other props, so each says how it takes
// the totals; what a person reads is the same.
import assert from "node:assert/strict";
import type { Node, Session } from "../../../client/ts/src/index.ts";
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

/** What is in the tree at or below `node` with the role of a row, by name. */
function rows(node: Node): string[] {
  const below = node.children.flatMap(rows);
  return node.role === "row" ? [node.name, ...below] : below;
}

/** The tests of component `name` in spul.toml, which takes `props(totals)`. */
export function orderSummaryTests(name: string, props: (totals: Totals) => Record<string, unknown>): void {
  const test = componentTests(name);
  // Every row it shows, so that one too many fails as well.
  const shown = async (session: Session) => rows((await session.tree()).root);

  test("the summary adds up what an order comes to", async (session) => {
    await session.mount(name, props(FULL));
    assert.deepEqual(await shown(session), ["Subtotal £32.50", "VAT £6.50", "Total £39.00"]);
  });

  test("a discount has a line only when there is one", async (session) => {
    await session.mount(name, props(REDUCED));
    assert.deepEqual(await shown(session), [
      "Subtotal £32.50", "Discount WELCOME10 (10%) −£3.25", "VAT £5.85", "Total £35.10",
    ]);
    await session.mount(name, props(FULL));
    assert.deepEqual(await shown(session), ["Subtotal £32.50", "VAT £6.50", "Total £39.00"]);
  });
}
