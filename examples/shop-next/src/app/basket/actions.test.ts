import { refresh } from "next/cache";
import { expect, test, vi } from "vitest";

import { getBasket } from "@/data/basket";
import { cookies } from "@/test/server";
import { idOf } from "@/test/shop";

import {
  addToBasket,
  applyDiscount,
  changeQuantity,
  removeItem,
} from "./actions";

function form(fields: Record<string, string>) {
  const data = new FormData();
  for (const [name, value] of Object.entries(fields)) data.set(name, value);
  return data;
}

async function add(quantity: string, slug = "enamel-mug") {
  return addToBasket({}, form({ slug, quantity }));
}

test("adding says what was added, and the browser keeps the basket", async () => {
  expect(await add("2")).toEqual({
    added: "Added 2 × Enamel mug to your basket.",
  });
  const id = cookies.get("basket");
  await add("1", "hand-grinder");
  expect(cookies.get("basket")).toBe(id);
  expect((await getBasket(id))?.lines).toMatchObject([
    { slug: "enamel-mug", quantity: 2 },
    { slug: "hand-grinder", quantity: 1 },
  ]);
  expect(vi.mocked(refresh)).toHaveBeenCalled();
});

test.each(["0", "100", "1.5", "many", ""])(
  "a quantity of “%s” is refused",
  async (quantity) => {
    expect(await add(quantity)).toEqual({
      quantity,
      problem: "Choose a quantity from 1 to 99.",
    });
    expect(cookies.has("basket")).toBe(false);
  },
);

test("a basket that fills up says how many went in", async () => {
  await add("98");
  expect(await add("5")).toEqual({
    added: "Added 1 × Enamel mug to your basket. It holds 99 at most.",
  });
  expect(await add("1")).toEqual({
    quantity: "1",
    problem:
      "Your basket has 99 × Enamel mug, which is as many as it can hold.",
  });
});

test("a cookie that is not a basket's is no basket", async () => {
  cookies.set("basket", "'; drop table baskets");
  await changeQuantity(await idOf("enamel-mug"), 1);
  await add("1");
  expect(cookies.get("basket")).toMatch(/^[0-9a-f-]{36}$/);
});

test("a change nobody can make from the page is refused", async () => {
  await add("1");
  await expect(changeQuantity(1, 50 as 1)).rejects.toThrow();
  await expect(removeItem("1 or 1=1" as never)).rejects.toThrow();
});

test("a code is read without regard to case, and says why it does not apply", async () => {
  await add("1");
  expect(await applyDiscount({}, form({ code: "nope" }))).toEqual({
    code: "NOPE",
    problem: "NOPE is not a discount code.",
  });
  expect(await applyDiscount({}, form({ code: "bulk" }))).toEqual({
    code: "BULK",
    problem: "BULK needs a subtotal of £50.00 or more.",
  });
  expect(await applyDiscount({}, form({ code: " " }))).toEqual({
    problem: "Enter a discount code.",
  });
  expect(await applyDiscount({}, form({ code: "welcome10" }))).toEqual({});
});
