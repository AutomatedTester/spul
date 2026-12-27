"use client";

import { useRouter } from "next/navigation";
import { Fragment, type ReactNode } from "react";

/**
 * Next.js keeps a page's state when a person leaves it and follows a link back.
 * What a form answered last time would be stale by then, so its content starts
 * again. The browser's back button still brings it back as it was.
 */
export function FreshOnVisit({ children }: { children: ReactNode }) {
  return <Fragment key={useRouter().bfcacheId}>{children}</Fragment>;
}
