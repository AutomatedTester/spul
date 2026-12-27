import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";

import ErrorPage from "./error";

test("a page that fails says so, and can be tried again", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const retry = vi.fn();
  render(<ErrorPage error={new Error("No database")} retry={retry} />);
  expect(screen.getByRole("alert")).toHaveTextContent(
    "Something went wrong. Try again in a moment.",
  );
  await userEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(retry).toHaveBeenCalledOnce();
});
