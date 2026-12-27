import { expect, test } from "vitest";

import { expiry, hasExpired } from "./cards";

const november = { expiryMonth: 11, expiryYear: 2025 };
const december = { expiryMonth: 12, expiryYear: 2030 };

test("a card works until the end of its month", () => {
  expect(hasExpired(november, new Date("2025-11-30T23:59:59.999Z"))).toBe(
    false,
  );
  expect(hasExpired(november, new Date("2025-12-01T00:00:00Z"))).toBe(true);
  expect(hasExpired(december, new Date("2030-12-31T23:59:59Z"))).toBe(false);
  expect(hasExpired(december, new Date("2031-01-01T00:00:00Z"))).toBe(true);
});

test("an expiry is read as it is printed on the card", () => {
  expect(expiry({ expiryMonth: 8, expiryYear: 2028 })).toBe("08/2028");
});
