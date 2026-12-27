import { createElement } from "react";
import { render } from "react-email";
import { expect, test } from "vitest";

import { Receipt } from "./receipt";

test("a receipt says what was bought and what it cost", async () => {
  const order = {
    number: 1001,
    placedAt: new Date("2026-01-01T09:00:00Z"),
    lines: [{ sku: "MUG", name: "Enamel mug", price: 1200, quantity: 2 }],
    subtotal: 2400,
    discountCode: "WELCOME10",
    discount: 240,
    vat: 432,
    total: 2592,
    paidWith: "Visa ending 4242",
    deliveryName: "Sam Taylor",
    deliveryAddress: "12 Candlemaker Row",
    deliveryTown: "Edinburgh",
    deliveryPostcode: "EH1 2QE",
  };
  const text = await render(createElement(Receipt, { order }), {
    plainText: true,
  });
  for (const words of [
    "Order 1001, placed on 1 January 2026.",
    "2 × Enamel mug",
    "£24.00",
    "−£2.40",
    "£25.92",
    "Paid with Visa ending 4242.",
  ]) {
    expect(text).toContain(words);
  }
});
