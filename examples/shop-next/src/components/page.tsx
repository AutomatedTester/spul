import Link from "next/link";
import type { ComponentProps, ReactNode } from "react";

export function PageHeading({ children }: { children: ReactNode }) {
  return (
    <h1 className="mb-8 font-display text-4xl font-extrabold tracking-tight text-balance sm:text-5xl">
      {children}
    </h1>
  );
}

/** A white panel with an enamel rim. */
export function Panel({ className = "", ...props }: ComponentProps<"div">) {
  return (
    <div
      className={`rounded-b-3xl border-t-[6px] border-cobalt bg-white p-6 ${className}`}
      {...props}
    />
  );
}

/** Stands in for a page's content while it is on its way. */
export function Loading({ children }: { children: string }) {
  return (
    <div
      aria-busy="true"
      className="animate-pulse rounded-b-3xl border-t-[6px] border-cobalt/20 bg-white p-6 text-ink/60 motion-reduce:animate-none"
    >
      {children}
    </div>
  );
}

export function TextLink({
  className = "",
  ...props
}: ComponentProps<typeof Link>) {
  return (
    <Link
      className={`font-semibold text-cobalt underline decoration-cobalt/40 decoration-2 underline-offset-4 hover:decoration-cobalt ${className}`}
      {...props}
    />
  );
}
