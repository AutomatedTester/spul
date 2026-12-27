import Link from "next/link";
import { Suspense } from "react";

import { countItems } from "@/data/basket";
import { getBasketId } from "@/data/session";

import { NavLink, PlainNavLink } from "./nav-link";

export function SiteHeader() {
  return (
    <header className="border-b-[6px] border-cobalt bg-white">
      <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-x-8 gap-y-2 px-5 py-4">
        <Link
          href="/"
          className="font-display text-xl font-extrabold tracking-tight text-cobalt"
        >
          Candlemaker Coffee
        </Link>
        <nav aria-label="Shop" className="flex gap-6">
          <Suspense
            fallback={
              <>
                <PlainNavLink href="/">Catalogue</PlainNavLink>
                <PlainNavLink href="/basket">Basket</PlainNavLink>
                <PlainNavLink href="/orders">Orders</PlainNavLink>
              </>
            }
          >
            <NavLink href="/">Catalogue</NavLink>
            <NavLink
              href="/basket"
              badge={
                <Suspense>
                  <BasketCount />
                </Suspense>
              }
            >
              Basket
            </NavLink>
            <NavLink href="/orders">Orders</NavLink>
          </Suspense>
        </nav>
      </div>
    </header>
  );
}

async function BasketCount() {
  const id = await getBasketId();
  // The header is on every page, so it does without the count rather than fail.
  const items = await countItems(id).catch((error) => {
    console.error("The basket could not be counted:", error);
    return 0;
  });
  if (items === 0) return null;
  return (
    <span
      aria-hidden="true"
      className="min-w-6 rounded-full bg-mustard px-1.5 text-center text-sm font-bold text-ink tabular-nums"
    >
      {items}
    </span>
  );
}
