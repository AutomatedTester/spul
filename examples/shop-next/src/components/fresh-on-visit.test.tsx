import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useRouter } from "next/navigation";
import { expect, test, vi } from "vitest";

import { FreshOnVisit } from "./fresh-on-visit";

vi.mock("next/navigation", () => ({ useRouter: vi.fn() }));

const visit = (bfcacheId: string) =>
  vi
    .mocked(useRouter)
    .mockReturnValue({ bfcacheId } as ReturnType<typeof useRouter>);
const page = () => (
  <FreshOnVisit>
    <input aria-label="Code" />
  </FreshOnVisit>
);

test("what a form holds lasts through a refresh, and not a new visit", async () => {
  visit("1");
  const { rerender } = render(page());
  await userEvent.type(screen.getByRole("textbox"), "NOPE");
  rerender(page());
  expect(screen.getByRole("textbox")).toHaveValue("NOPE");

  visit("2");
  rerender(page());
  expect(screen.getByRole("textbox")).toHaveValue("");
});
