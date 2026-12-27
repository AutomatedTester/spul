import { expect, test } from "vitest";

import { date, money } from "./format";

test("money is read in pounds, with its thousands apart", () => {
  expect(money(850)).toBe("£8.50");
  expect(money(123_450)).toBe("£1,234.50");
  expect(money(0)).toBe("£0.00");
});

test("a date is the day in UTC", () => {
  expect(date(new Date("2026-01-01T23:59:59Z"))).toBe("1 January 2026");
});
