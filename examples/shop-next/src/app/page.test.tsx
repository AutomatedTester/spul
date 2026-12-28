import { expect, test } from "vitest";

import { renderPage, renderShell } from "@/test/render-page";

import CataloguePage from "./page";

const catalogue = (q?: string | string[]) => (
  <CataloguePage
    params={Promise.resolve({})}
    searchParams={Promise.resolve({ q })}
  />
);

function products(page: Awaited<ReturnType<typeof renderPage>>) {
  return page.getAllByRole("listitem").map((item) => item.textContent);
}

test("the heading is there before the products are", () => {
  const page = renderShell(catalogue());
  page.getByRole("heading", { name: "Catalogue" });
  page.getByText("Fetching the catalogue…");
});

test("each product is a link by its name, beside its price", async () => {
  const page = await renderPage(catalogue());
  page.getByRole("list", { name: "Products" });
  expect(products(page)).toEqual([
    "House blend beans, 250 g£8.50",
    "Enamel mug£12.00",
    "Paper filters, pack of 100£4.50",
    "Hand grinder£39.95",
  ]);
  const link = page.getByRole("link", { name: "Enamel mug" });
  expect(link.getAttribute("href")).toBe("/products/enamel-mug");
});

test("a search from the address is in the box and narrows the list", async () => {
  const page = await renderPage(catalogue(["grinder", "mug"]));
  const box = page.getByRole<HTMLInputElement>("searchbox", {
    name: "Search products",
  });
  expect(box.value).toBe("grinder");
  expect(products(page)).toEqual(["Hand grinder£39.95"]);
});

test("a search that finds nothing says so", async () => {
  const page = await renderPage(catalogue("teapot"));
  page.getByText("No products match “teapot”.");
});
