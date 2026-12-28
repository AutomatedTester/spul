import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";

import { addToBasket } from "@/app/basket/actions";

import { AddToBasket } from "./add-to-basket";

vi.mock("@/app/basket/actions", () => ({ addToBasket: vi.fn() }));

test("adding sends the quantity, waits, and reports what was added", async () => {
  const answer = Promise.withResolvers<{ added: string }>();
  vi.mocked(addToBasket).mockReturnValue(answer.promise);
  const user = userEvent.setup();
  render(<AddToBasket slug="enamel-mug" />);

  const quantity = screen.getByRole("spinbutton", { name: "Quantity" });
  await user.clear(quantity);
  await user.type(quantity, "2");
  await user.click(screen.getByRole("button", { name: "Add to basket" }));

  const button = screen.getByRole("button", { name: "Adding…" });
  expect(button).toHaveFocus();
  await user.click(button);
  expect(addToBasket).toHaveBeenCalledOnce();
  const sent = vi.mocked(addToBasket).mock.calls[0][1];
  expect(Object.fromEntries(sent)).toEqual({
    slug: "enamel-mug",
    quantity: "2",
  });

  answer.resolve({ added: "Added 2 × Enamel mug to your basket." });
  expect(
    await screen.findByText("Added 2 × Enamel mug to your basket."),
  ).toHaveRole("status");
  expect(quantity).toHaveValue(1);
});

test("a quantity that is refused stays, with the shop's own words", async () => {
  const problem = "Choose a quantity from 1 to 99.";
  vi.mocked(addToBasket).mockResolvedValue({ quantity: "100", problem });
  const user = userEvent.setup();
  render(<AddToBasket slug="enamel-mug" />);
  const quantity = screen.getByRole("spinbutton", { name: "Quantity" });
  await user.clear(quantity);
  await user.type(quantity, "100");
  await user.click(screen.getByRole("button", { name: "Add to basket" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(problem);
  expect(quantity).toHaveValue(100);
});
