import { afterEach, expect, test, vi } from "vitest";

import { cookieOptions, cookies } from "@/test/server";

import {
  getBasketId,
  hasJustPlaced,
  rememberBasket,
  rememberOrder,
} from "./session";

const id = "3f0b7a52-5a0e-4d57-9f5c-0c8f5a1f6a11";

afterEach(() => {
  vi.unstubAllEnvs();
});

test.each([
  [undefined, true],
  ["https://shop.example", true],
  ["http://shop.example", false],
])("at %s, cookies are for HTTPS only: %s", async (url, secure) => {
  vi.stubEnv("SITE_URL", url);
  await rememberBasket(id);
  await rememberOrder(1001);
  expect(cookieOptions.get("basket")).toMatchObject({ secure });
  expect(cookieOptions.get("placed")).toMatchObject({ secure });
});

test("a basket outlives the browser's window, out of reach of scripts", async () => {
  await rememberBasket(id);
  expect(await getBasketId()).toBe(id);
  expect(cookieOptions.get("basket")).toMatchObject({
    httpOnly: true,
    sameSite: "lax",
    maxAge: 365 * 24 * 60 * 60,
  });
});

test("an order that is placed ends the basket, and is thanked for by number", async () => {
  await rememberBasket(id);
  await rememberOrder(1001);
  expect(await getBasketId()).toBeUndefined();
  expect(await hasJustPlaced(1001)).toBe(true);
  expect(await hasJustPlaced(1002)).toBe(false);
  // The page clears it from a script.
  expect(cookieOptions.get("placed")).not.toHaveProperty("httpOnly");
});

test("a cookie that is not a basket's is no basket", async () => {
  cookies.set("basket", "'; drop table baskets");
  expect(await getBasketId()).toBeUndefined();
});
