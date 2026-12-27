import { describe, expect, test } from "vitest";

import { fill, idOf } from "@/test/shop";

import {
  addItem,
  applyDiscount,
  changeQuantity,
  countItems,
  getBasket,
  removeDiscount,
  removeItem,
} from "./basket";

async function lines(id: string) {
  const basket = await getBasket(id);
  return basket?.lines.map(({ slug, quantity }) => [slug, quantity]);
}

describe("what is in it", () => {
  test("a product that is there already joins its line, which keeps its place", async () => {
    const id = await fill({ "hand-grinder": 1, "enamel-mug": 2 });
    await addItem(id, await idOf("hand-grinder"), 3);
    expect(await lines(id)).toEqual([
      ["hand-grinder", 4],
      ["enamel-mug", 2],
    ]);
    expect(await countItems(id)).toBe(6);
  });

  test("a line holds 99 at most", async () => {
    const id = await fill({ "enamel-mug": 98 });
    expect(await addItem(id, await idOf("enamel-mug"), 5)).toMatchObject({
      added: 1,
    });
    expect(await addItem(id, await idOf("enamel-mug"), 1)).toMatchObject({
      added: 0,
    });
    await changeQuantity(id, await idOf("enamel-mug"), 1);
    expect(await lines(id)).toEqual([["enamel-mug", 99]]);
  });

  test("one fewer than one takes the line away", async () => {
    const id = await fill({ "enamel-mug": 2, "hand-grinder": 1 });
    await changeQuantity(id, await idOf("enamel-mug"), -1);
    await changeQuantity(id, await idOf("hand-grinder"), -1);
    expect(await lines(id)).toEqual([["enamel-mug", 1]]);
  });

  test("removing a line leaves the others", async () => {
    const id = await fill({ "enamel-mug": 3, "hand-grinder": 1 });
    await removeItem(id, await idOf("enamel-mug"));
    expect(await lines(id)).toEqual([["hand-grinder", 1]]);
  });

  test("adding to a basket that has gone starts another", async () => {
    const gone = "3f0b7a52-5a0e-4d57-9f5c-0c8f5a1f6a11";
    const { basketId } = await addItem(gone, await idOf("enamel-mug"), 1);
    expect(basketId).not.toBe(gone);
    expect(await lines(basketId)).toEqual([["enamel-mug", 1]]);
  });

  test("a browser with no basket has none", async () => {
    expect(await getBasket(undefined)).toBeNull();
    expect(await countItems(undefined)).toBe(0);
  });
});

describe("its discount", () => {
  test("a code comes off the total until it is removed", async () => {
    const id = await fill({ "enamel-mug": 2, "house-blend-beans": 1 });
    expect(await applyDiscount(id, "WELCOME10")).toEqual({ status: "applied" });
    expect(await getBasket(id)).toMatchObject({
      discountCode: "WELCOME10",
      totals: { discount: 325, total: 3510 },
    });
    await removeDiscount(id);
    expect(await getBasket(id)).toMatchObject({
      discountCode: null,
      totals: { discount: 0, total: 3900 },
    });
  });

  test("a code nobody knows is refused", async () => {
    const id = await fill({ "enamel-mug": 1 });
    expect(await applyDiscount(id, "NOPE")).toEqual({ status: "unknown" });
  });

  test("a basket that has been paid for takes no code", async () => {
    const gone = "3f0b7a52-5a0e-4d57-9f5c-0c8f5a1f6a11";
    expect(await applyDiscount(gone, "WELCOME10")).toEqual({
      status: "no-basket",
    });
  });

  test("a code below its lowest tier says what it needs, and is not kept", async () => {
    const id = await fill({ "enamel-mug": 1 });
    expect(await applyDiscount(id, "BULK")).toEqual({
      status: "needs",
      minimumSubtotal: 5000,
    });
    expect((await getBasket(id))?.discountCode).toBeNull();
  });

  test("a code moves between its tiers with the basket", async () => {
    const id = await fill({ "hand-grinder": 2 });
    await applyDiscount(id, "BULK");
    expect((await getBasket(id))?.totals.discountPercent).toBe(5);
    await changeQuantity(id, await idOf("hand-grinder"), 1);
    expect((await getBasket(id))?.totals.discountPercent).toBe(10);
  });

  test("a basket that falls below its code's lowest tier pays in full", async () => {
    const id = await fill({ "hand-grinder": 2 });
    await applyDiscount(id, "BULK");
    await changeQuantity(id, await idOf("hand-grinder"), -1);
    expect(await getBasket(id)).toMatchObject({
      discountCode: "BULK",
      discountNeeds: 5000,
      totals: { discountPercent: null, total: 4794 },
    });
  });
});
