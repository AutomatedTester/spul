import { describe, expect, test } from "vitest";

import { percentOf, priceBasket, tierFor } from "./pricing";

const BULK = [
  { minimumSubtotal: 10_000, percent: 10 },
  { minimumSubtotal: 5_000, percent: 5 },
];

test("a percentage rounds half up", () => {
  expect(percentOf(250, 1)).toBe(3);
  expect(percentOf(249, 1)).toBe(2);
  expect(percentOf(3_995, 20)).toBe(799);
});

describe("tierFor", () => {
  test("is the highest tier the subtotal reaches", () => {
    expect(tierFor(BULK, 5_000)?.percent).toBe(5);
    expect(tierFor(BULK, 9_999)?.percent).toBe(5);
    expect(tierFor(BULK, 10_000)?.percent).toBe(10);
  });

  test("is none below the lowest", () => {
    expect(tierFor(BULK, 4_999)).toBeNull();
  });
});

describe("priceBasket", () => {
  const lines = [
    { price: 1_200, quantity: 2 },
    { price: 850, quantity: 1 },
  ];

  test("adds VAT to the subtotal", () => {
    expect(priceBasket(lines)).toEqual({
      subtotal: 3_250,
      discountPercent: null,
      discount: 0,
      vat: 650,
      total: 3_900,
    });
  });

  test("takes the discount off before VAT", () => {
    expect(priceBasket(lines, [{ minimumSubtotal: 0, percent: 10 }])).toEqual({
      subtotal: 3_250,
      discountPercent: 10,
      discount: 325,
      vat: 585,
      total: 3_510,
    });
  });
});
