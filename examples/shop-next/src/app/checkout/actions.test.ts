import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { getCustomer } from "@/data/customer";
import { getSender } from "@/jobs/sender";
import { cookies } from "@/test/server";
import { fill } from "@/test/shop";

import { pay } from "./actions";

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date("2026-01-01T09:00:00Z") });
  cookies.set("basket", await fill({ "house-blend-beans": 1 }));
});
afterEach(() => {
  vi.useRealTimers();
});

async function form(last4: string, change: Record<string, string> = {}) {
  const { cards } = await getCustomer();
  const data = new FormData();
  const fields = {
    name: "Sam Taylor",
    address: "12 Candlemaker Row",
    town: "Edinburgh",
    postcode: "EH1 2QE",
    card: String(cards.find((card) => card.last4 === last4)?.id),
    total: "1020",
    ...change,
  };
  for (const [name, value] of Object.entries(fields)) data.set(name, value);
  return data;
}

test("paying goes to the order, which thanks the customer", async () => {
  await expect(pay({}, await form("4242"))).rejects.toThrow(
    "redirect /orders/1001",
  );
  expect(cookies.has("basket")).toBe(false);
  expect(cookies.get("placed")).toBe("1001");
});

test("what was typed comes back with what is wrong", async () => {
  const state = await pay({}, await form("4242", { postcode: "EH1" }));
  expect(state).toMatchObject({
    values: { name: "Sam Taylor", postcode: "EH1" },
    errors: { postcode: ["Enter a full UK postcode, such as EH1 1YZ."] },
  });
});

test("an expired card is declined by name", async () => {
  expect(await pay({}, await form("0005"))).toMatchObject({
    problem: "Your Visa ending 0005 expired in 11/2025. Choose another card.",
  });
  expect(cookies.has("basket")).toBe(true);
});

test("a basket that changed in another tab is not paid for unseen", async () => {
  expect(await pay({}, await form("4242", { total: "900" }))).toMatchObject({
    problem: "Your basket has changed. Check the new total before you pay.",
  });
});

test("a basket paid for in another tab is not paid for again", async () => {
  const again = await form("4242");
  await expect(pay({}, again)).rejects.toThrow("redirect");
  expect(await pay({}, again)).toMatchObject({
    values: { name: "Sam Taylor" },
    problem: "Your basket is empty. It may have been paid for in another tab.",
  });
});

test("a shop that cannot take the order keeps what was typed", async () => {
  vi.spyOn(console, "error").mockImplementationOnce(() => {});
  const jobs = await getSender();
  vi.spyOn(jobs, "send").mockRejectedValueOnce(new Error("No database"));
  expect(await pay({}, await form("4242"))).toMatchObject({
    values: { name: "Sam Taylor" },
    problem: "Something went wrong. Try again in a moment.",
  });
  await expect(pay({}, await form("4242"))).rejects.toThrow("redirect");
});
