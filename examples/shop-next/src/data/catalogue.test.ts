import { expect, test } from "vitest";

import { getProduct, searchProducts } from "./catalogue";

async function names(query: string) {
  return (await searchProducts(query)).map(({ name }) => name);
}

test("no search is the whole catalogue, in its own order", async () => {
  expect(await names("")).toEqual([
    "House blend beans, 250 g",
    "Enamel mug",
    "Paper filters, pack of 100",
    "Hand grinder",
  ]);
});

test("a search finds each word in the name or the description", async () => {
  expect(await names("campfire MUG")).toEqual(["Enamel mug"]);
  expect(await names("  cones   filters ")).toEqual([
    "Paper filters, pack of 100",
  ]);
  expect(await names("mug grinder")).toEqual([]);
});

test("a search takes signs that mean something to SQL as they are", async () => {
  expect(await names("%")).toEqual([]);
});

test("a product is found by its slug", async () => {
  expect(await getProduct("hand-grinder")).toMatchObject({ price: 3995 });
  expect(await getProduct("teapot")).toBeUndefined();
});
