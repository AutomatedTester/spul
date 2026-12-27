"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import type { ReactNode } from "react";

interface Props {
  href: "/" | "/basket" | "/orders";
  children: string;
  /** Shown beside the name on every page but its own. */
  badge?: ReactNode;
}

export function NavLink(props: Props) {
  const here = usePathname() === props.href;
  return <PlainNavLink {...props} here={here} />;
}

/** The link before the page's address is known, as in a prerendered page. */
export function PlainNavLink({
  href,
  children,
  badge,
  here = false,
}: Props & { here?: boolean }) {
  return (
    <Link
      href={href}
      aria-current={here ? "page" : undefined}
      className="flex items-center gap-1.5 border-b-4 border-transparent py-1 font-medium hover:border-cobalt/30 aria-[current]:border-mustard"
    >
      {children}
      {!here && badge}
    </Link>
  );
}
