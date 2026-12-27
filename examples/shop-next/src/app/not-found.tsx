import type { Metadata } from "next";

import { PageHeading, TextLink } from "@/components/page";

export const metadata: Metadata = { title: "Page not found" };

export default function NotFound() {
  return (
    <>
      <PageHeading>Page not found</PageHeading>
      <p className="mb-6">
        We have nothing at this address. It may have sold out, or moved.
      </p>
      <TextLink href="/">Go to the catalogue</TextLink>
    </>
  );
}
