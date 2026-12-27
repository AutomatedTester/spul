import { expect, test } from "vitest";

import { renderPage, renderShell } from "@/test/render-page";

import ProductPage, { generateMetadata } from "./page";

const props = (slug: string) => ({
  params: Promise.resolve({ slug }),
  searchParams: Promise.resolve({}),
});

test("a product is described and priced", async () => {
  renderShell(<ProductPage {...props("enamel-mug")} />).getByText(
    "Fetching the product…",
  );
  const page = await renderPage(<ProductPage {...props("enamel-mug")} />);
  page.getByRole("heading", { name: "Enamel mug" });
  page.getByText(
    "Holds 350 ml, survives a campfire, and chips with character.",
  );
  page.getByText("£12.00");
  expect(await generateMetadata(props("enamel-mug"))).toMatchObject({
    title: "Enamel mug",
  });
});

test("a product the shop does not sell is not found", async () => {
  await expect(
    renderPage(<ProductPage {...props("teapot")} />),
  ).rejects.toThrow("not found");
});
