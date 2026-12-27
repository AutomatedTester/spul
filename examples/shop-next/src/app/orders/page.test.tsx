import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { getCustomer } from "@/data/customer";
import { placeOrder } from "@/data/orders";
import { sendReceipt } from "@/jobs/send-receipt";
import { renderPage, renderShell } from "@/test/render-page";
import { cookies } from "@/test/server";
import { fill } from "@/test/shop";

import OrderPage, { generateMetadata } from "./[number]/page";
import OrdersPage from "./page";

vi.mock("@/lib/mail", () => ({ sendMail: vi.fn() }));

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date("2026-01-01T09:00:00Z") });
});
afterEach(() => {
  vi.useRealTimers();
});

async function buyBeans() {
  await placeOrder({
    basketId: await fill({ "house-blend-beans": 1 }),
    total: 1020,
    cardId: (await getCustomer()).cards[0].id,
    delivery: {
      name: "Sam Taylor",
      address: "12 Candlemaker Row",
      town: "Edinburgh",
      postcode: "EH1 2QE",
    },
  });
}

const order = (number: string) => (
  <OrderPage
    params={Promise.resolve({ number })}
    searchParams={Promise.resolve({})}
  />
);

test("a customer with no orders is told so", async () => {
  renderShell(<OrdersPage />).getByText("Fetching your orders…");
  (await renderPage(<OrdersPage />)).getByText(
    "You have not ordered anything yet.",
  );
});

test("each order is listed with its date and total", async () => {
  await buyBeans();
  const page = await renderPage(<OrdersPage />);
  page.getByRole("link", { name: "Order 1001" });
  page.getByText("1 January 2026");
  page.getByText("£10.20");
});

test("an order says how it was paid, and where its receipt is", async () => {
  await buyBeans();
  let page = await renderPage(order("1001"));
  page.getByRole("heading", { name: "Order 1001" });
  page.getByText("Placed on 1 January 2026.");
  page.getByText("Paid £10.20 with Visa ending 4242.");
  page.getByText("A receipt is on its way to sam@example.com.");

  await sendReceipt({ orderNumber: 1001 });
  page = await renderPage(order("1001"));
  page.getByText("A receipt was sent to sam@example.com.");
});

test("only the order just placed says thank you", async () => {
  await buyBeans();
  await buyBeans();
  cookies.set("placed", "1002");
  expect(
    (await renderPage(order("1002"))).getByRole("status").textContent,
  ).toBe("Thank you. Your order is confirmed.");
  expect((await renderPage(order("1001"))).queryByRole("status")).toBeNull();
});

test.each(["1001", "0", "abc", "1e3", "99999999999"])(
  "an order %s that was never placed is not found",
  async (number) => {
    await expect(renderPage(order(number))).rejects.toThrow("not found");
    const metadata = await generateMetadata({
      params: Promise.resolve({ number }),
      searchParams: Promise.resolve({}),
    });
    expect(metadata.title).toBe("Page not found");
  },
);
