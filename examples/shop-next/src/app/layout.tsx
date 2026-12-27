import "@fontsource-variable/bricolage-grotesque";
import "@fontsource-variable/instrument-sans";
import "./globals.css";

import type { Metadata } from "next";

import { SiteHeader } from "@/components/site-header";

export const metadata: Metadata = {
  title: {
    default: "Candlemaker Coffee",
    template: "%s · Candlemaker Coffee",
  },
  description:
    "Small-batch coffee, and the few things you need to make it well.",
};

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html lang="en-GB">
      <body className="flex min-h-dvh flex-col">
        <SiteHeader />
        <main className="mx-auto w-full max-w-5xl flex-1 px-5 py-10">
          {children}
        </main>
        <footer className="mx-auto w-full max-w-5xl px-5 py-8 text-sm text-ink/70">
          Roasted on Candlemaker Row, Edinburgh. Prices are before VAT.
        </footer>
      </body>
    </html>
  );
}
