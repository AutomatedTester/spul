import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test, vi } from "vitest";

import { pay } from "./actions";
import { CheckoutForm } from "./checkout-form";

vi.mock("./actions", () => ({ pay: vi.fn() }));

const cards = [
  { id: 1, label: "Visa ending 4242, expires 12/2030" },
  { id: 3, label: "Visa ending 0005, expired 11/2025" },
];

beforeEach(() => {
  render(<CheckoutForm cards={cards} total={1020} />);
});

test("what is wrong is said beside its field, and the first is in hand", async () => {
  vi.mocked(pay).mockResolvedValue({
    values: { name: "Sam Taylor", postcode: "EH1", card: "" },
    errors: {
      postcode: ["Enter a full UK postcode, such as EH1 1YZ."],
      card: ["Choose a card."],
    },
  });
  await userEvent.click(screen.getByRole("button", { name: "Pay £10.20" }));

  const postcode = await screen.findByRole("textbox", { name: "Postcode" });
  expect(postcode).toBeInvalid();
  expect(postcode).toHaveFocus();
  expect(postcode).toHaveAccessibleDescription(
    "Enter a full UK postcode, such as EH1 1YZ.",
  );
  expect(
    screen.getByRole("group", { name: "Which card?" }),
  ).toHaveAccessibleDescription("Choose a card.");
  expect(screen.getByRole("textbox", { name: "Full name" })).toBeValid();
  expect(screen.getByRole("textbox", { name: "Full name" })).toHaveValue(
    "Sam Taylor",
  );
});

test("a card that is declined stays chosen, with the reason in an alert", async () => {
  const problem =
    "Your Visa ending 0005 expired in 11/2025. Choose another card.";
  vi.mocked(pay).mockResolvedValue({ values: { card: "3" }, problem });
  await userEvent.click(screen.getByRole("radio", { name: cards[1].label }));
  await userEvent.click(screen.getByRole("button", { name: "Pay £10.20" }));

  expect(await screen.findByRole("alert")).toHaveTextContent(problem);
  expect(screen.getByRole("radio", { name: cards[1].label })).toBeChecked();
  const sent = Object.fromEntries(vi.mocked(pay).mock.lastCall![1]);
  expect(sent).toMatchObject({ card: "3", total: "1020" });
});

test("when only the card is missing, the cards are in hand", async () => {
  vi.mocked(pay).mockResolvedValue({ errors: { card: ["Choose a card."] } });
  await userEvent.click(screen.getByRole("button", { name: "Pay £10.20" }));
  await screen.findByText("Choose a card.");
  expect(screen.getByRole("radio", { name: cards[0].label })).toHaveFocus();
});
