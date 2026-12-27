import { within } from "@testing-library/dom";
import { JSDOM } from "jsdom";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { prerender } from "react-dom/static";

const read = (html: string) => within(new JSDOM(html).window.document.body);

/** What a person sees at first, while the page's data is on its way. */
export function renderShell(page: ReactNode) {
  return read(renderToStaticMarkup(page));
}

/** The whole page, once its data has come. Rejects with what it throws. */
export async function renderPage(page: ReactNode) {
  let failure: unknown;
  const { prelude } = await prerender(page, {
    onError: (error) => {
      failure ??= error;
    },
  });
  if (failure) throw failure;
  return read(await new Response(prelude).text());
}
