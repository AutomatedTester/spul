import { type PgBoss, TestClock } from "pg-boss";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { getCustomer } from "@/data/customer";
import { getOrder, placeOrder } from "@/data/orders";
import { sendMail } from "@/lib/mail";
import { startJobs } from "@/test/server";
import { fill } from "@/test/shop";

import { RECEIPTS } from "./queue";
import { sendReceipt } from "./send-receipt";
import { work } from "./work";

vi.mock("@/lib/mail", () => ({ sendMail: vi.fn() }));

const MINUTE = 60_000;
const send = vi.mocked(sendMail);
let clock: TestClock;
let worker: PgBoss;

beforeEach(async () => {
  vi.spyOn(console, "log").mockImplementation(() => {});
  vi.spyOn(console, "error").mockImplementation(() => {});
  send.mockReset().mockResolvedValue();
  clock = new TestClock("2026-01-01T09:00:00Z");
  worker = await startJobs({ clock, __test__enableSpies: true });
});

afterEach(async () => {
  await worker.stop({ graceful: false });
  vi.restoreAllMocks();
});

async function order() {
  const [basketId, { cards }] = await Promise.all([
    fill({ "house-blend-beans": 1 }),
    getCustomer(),
  ]);
  await placeOrder({
    basketId,
    total: 1020,
    cardId: cards[0].id,
    delivery: {
      name: "Sam Taylor",
      address: "12 Candlemaker Row",
      town: "Edinburgh",
      postcode: "EH1 2QE",
    },
  });
}

/** Waits for the worker to be done with a job, however it went. */
function settled(state: "completed" | "failed" | "retry") {
  return vi.waitFor(async () => {
    const [job] = await worker.findJobs(RECEIPTS);
    expect(job.state).toBe(state);
  });
}

test("an order's receipt is emailed to the customer", async () => {
  await order();
  await work(worker);
  await settled("completed");

  expect(send).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({
      to: "sam@example.com",
      subject: "Your receipt for order 1001",
      idempotencyKey: "receipt-1001",
    }),
  );
  expect((await getOrder(1001))?.receiptSentAt).toBeInstanceOf(Date);
});

test("a receipt the mail provider fails is tried again ten minutes later", async () => {
  send.mockRejectedValueOnce(new Error("Resend: Down"));
  await order();
  await work(worker);
  await settled("retry");
  expect((await getOrder(1001))?.receiptSentAt).toBeNull();

  await clock.tick(9 * MINUTE);
  expect(send).toHaveBeenCalledTimes(1);

  await clock.tick(1.5 * MINUTE);
  await settled("completed");
  expect(send).toHaveBeenCalledTimes(2);
  expect((await getOrder(1001))?.receiptSentAt).toBeInstanceOf(Date);
});

test("a job that runs again sends nothing twice", async () => {
  await order();
  await sendReceipt({ orderNumber: 1001 });
  await sendReceipt({ orderNumber: 1001 });
  expect(send).toHaveBeenCalledTimes(1);
});
