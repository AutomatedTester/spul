import { render, screen, waitFor } from "@testing-library/react";
import { Activity, StrictMode } from "react";
import { expect, test } from "vitest";

import { ThankYou } from "./thank-you";

test("an order is thanked for once, and not when a person comes back", async () => {
  document.cookie = "placed=1001; path=/";
  const page = (mode: "visible" | "hidden") => (
    <StrictMode>
      <Activity mode={mode}>
        <ThankYou />
      </Activity>
    </StrictMode>
  );
  const { rerender } = render(page("visible"));
  await new Promise((resolve) => setTimeout(resolve));
  expect(screen.getByRole("status")).toHaveTextContent(
    "Thank you. Your order is confirmed.",
  );
  expect(document.cookie).toBe("");

  // As Next.js does with a page a person has left.
  rerender(page("hidden"));
  await waitFor(() => expect(screen.queryByText(/Thank you/)).toBeNull());
  rerender(page("visible"));
  expect(screen.queryByRole("status")).toBeNull();
});
