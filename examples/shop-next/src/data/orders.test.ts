import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { RECEIPTS } from "@/jobs/queue";
import { getSender } from "@/jobs/sender";
import { fill } from "@/test/shop";

import { applyDiscount, getBasket } from "./basket";
import { getCustomer } from "./customer";
import { getOrder, getOrders, placeOrder } from "./orders";

const delivery = {
  name: "Sam Taylor",
  address: "12 Candlemaker Row",
  town: "Edinburgh",
  postcode: "EH1 2QE",
};

async function card(last4: string) {
  const { cards } = await getCustomer();
  return cards.find((card) => card.last4 === last4)!.id;
}

async function pay(basketId: string, total: number, last4 = "4242") {
  return placeOrder({ basketId, total, cardId: await card(last4), delivery });
}

async function receipts() {
  return (await getSender()).findJobs(RECEIPTS);
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date("2026-01-01T09:00:00Z") });
});
afterEach(() => {
  vi.useRealTimers();
});

test("paying places an order, ends the basket and queues its receipt", async () => {
  const basket = await fill({ "enamel-mug": 2, "house-blend-beans": 1 });
  await applyDiscount(basket, "WELCOME10");

  expect(await pay(basket, 3510)).toEqual({ status: "placed", number: 1001 });
  expect(await getOrder(1001)).toMatchObject({
    placedAt: new Date("2026-01-01T09:00:00Z"),
    lines: [
      { sku: "MUG", name: "Enamel mug", price: 1200, quantity: 2 },
      { sku: "BEANS-250", price: 850, quantity: 1 },
    ],
    subtotal: 3250,
    discountCode: "WELCOME10",
    discountPercent: 10,
    discount: 325,
    vat: 585,
    total: 3510,
    paidWith: "Visa ending 4242",
    deliveryPostcode: "EH1 2QE",
    receiptSentAt: null,
  });
  expect(await getBasket(basket)).toBeNull();
  expect(await receipts()).toMatchObject([{ data: { orderNumber: 1001 } }]);
});

test("paying twice for one basket places one order", async () => {
  const basket = await fill({ "enamel-mug": 1 });
  const first = await pay(basket, 1440);
  expect(await pay(basket, 1440)).toEqual(first);
  expect(await getOrders()).toHaveLength(1);
  expect(await receipts()).toHaveLength(1);
});

test("an expired card pays for nothing", async () => {
  const basket = await fill({ "enamel-mug": 1 });
  expect(await pay(basket, 1440, "0005")).toEqual({
    status: "expired",
    card: { name: "Visa ending 0005", expiry: "11/2025" },
  });
  expect(await getOrders()).toEqual([]);
  expect(await receipts()).toEqual([]);
  expect((await getBasket(basket))?.lines).toHaveLength(1);
});

test("a total that is not the basket's is not charged", async () => {
  const basket = await fill({ "enamel-mug": 2 });
  expect(await pay(basket, 1440)).toEqual({ status: "changed" });
  expect(await getOrders()).toEqual([]);
});

test("a card that is not the customer's is not charged", async () => {
  const basketId = await fill({ "enamel-mug": 1 });
  expect(
    await placeOrder({ basketId, total: 1440, cardId: 999, delivery }),
  ).toEqual({ status: "no-card" });
});

test("an order whose receipt cannot be queued is not placed", async () => {
  const basket = await fill({ "enamel-mug": 1 });
  const jobs = await getSender();
  const send = vi.spyOn(jobs, "send").mockRejectedValue(new Error("No queue"));
  await expect(pay(basket, 1440)).rejects.toThrow("No queue");
  send.mockRestore();
  expect(await getOrders()).toEqual([]);
  expect((await getBasket(basket))?.lines).toHaveLength(1);
});

test("orders are listed newest first", async () => {
  for (const total of [1440, 1440])
    await pay(await fill({ "enamel-mug": 1 }), total);
  expect((await getOrders()).map(({ number }) => number)).toEqual([1002, 1001]);
});
