import { within } from "@testing-library/dom";
import { expect, test } from "vitest";

import { applyDiscount, changeQuantity } from "@/data/basket";
import { renderPage, renderShell } from "@/test/render-page";
import { cookies } from "@/test/server";
import { fill, idOf } from "@/test/shop";

import BasketPage from "./page";

function summary(page: Awaited<ReturnType<typeof renderPage>>) {
  const table = page.getByRole("table", { name: "Order summary" });
  return within(table)
    .getAllByRole("row")
    .map((row) => [...row.children].map((cell) => cell.textContent).join(" "));
}

test("a basket with nothing in it says so", async () => {
  renderShell(<BasketPage />).getByText("Fetching your basket…");
  (await renderPage(<BasketPage />)).getByText("Your basket is empty.");
});

test("each line has its sum and its buttons, and the summary adds them up", async () => {
  const id = await fill({ "enamel-mug": 2, "house-blend-beans": 1 });
  cookies.set("basket", id);
  const page = await renderPage(<BasketPage />);

  const mug = within(page.getByRole("group", { name: "Enamel mug" }));
  mug.getByText("2 × £12.00");
  mug.getByText("£24.00");
  for (const name of ["One fewer", "One more", "Remove"]) {
    mug.getByRole("button", { name });
  }
  expect(summary(page)).toEqual([
    "Subtotal £32.50",
    "VAT £6.50",
    "Total £39.00",
  ]);
  page.getByRole("textbox", { name: "Discount code" });
  page.getByRole("link", { name: "Check out" });
});

test("a code that is applied has its own row, and a button to remove it", async () => {
  const id = await fill({ "enamel-mug": 2, "house-blend-beans": 1 });
  await applyDiscount(id, "WELCOME10");
  cookies.set("basket", id);
  const page = await renderPage(<BasketPage />);

  page.getByText("WELCOME10 applied.");
  page.getByRole("button", { name: "Remove WELCOME10" });
  expect(page.queryByRole("textbox", { name: "Discount code" })).toBeNull();
  expect(summary(page)).toContain("Discount WELCOME10 (10%) −£3.25");
});

test("a code the basket has fallen below says what it needs", async () => {
  const id = await fill({ "hand-grinder": 2 });
  await applyDiscount(id, "BULK");
  await changeQuantity(id, await idOf("hand-grinder"), -1);
  cookies.set("basket", id);
  const page = await renderPage(<BasketPage />);

  page.getByText("BULK needs a subtotal of £50.00 or more.");
  expect(summary(page)).toEqual([
    "Subtotal £39.95",
    "VAT £7.99",
    "Total £47.94",
  ]);
});
