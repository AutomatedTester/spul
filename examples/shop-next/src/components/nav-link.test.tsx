import { render, screen } from "@testing-library/react";
import { usePathname } from "next/navigation";
import { expect, test, vi } from "vitest";

import { NavLink } from "./nav-link";

vi.mock("next/navigation", () => ({ usePathname: vi.fn() }));

const basket = (
  <NavLink href="/basket" badge={<span aria-hidden="true">3</span>}>
    Basket
  </NavLink>
);

test("away from the basket, its link shows the count but is not named by it", () => {
  vi.mocked(usePathname).mockReturnValue("/orders");
  render(basket);
  expect(screen.getByRole("link", { name: "Basket" })).toHaveTextContent("3");
});

test("on the basket's page, its link is the current one and has no count", () => {
  vi.mocked(usePathname).mockReturnValue("/basket");
  render(basket);
  const link = screen.getByRole("link", { name: "Basket", current: "page" });
  expect(link).toHaveTextContent(/^Basket$/);
});
