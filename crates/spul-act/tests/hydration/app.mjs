// An app rendered on a server and hydrated in the page, by React itself. Its
// parts are the kinds a page can have: some take long to hydrate, some arrive
// after the rest, some have code of their own.
import { createElement as h, Suspense, lazy, use, useState } from "react";

function Counter({ label }) {
  const [count, setCount] = useState(0);
  return h("button", { onClick: () => setCount(count + 1) }, `${label} ${count}`);
}

/** Work for the browser, that React does a slice at a time. */
function Slow() {
  if (typeof window !== "undefined") {
    const end = performance.now() + 4;
    while (performance.now() < end);
  }
  return h("li");
}

function Arriving({ data, label }) {
  return h(Counter, { label: `${label} ${use(data)}` });
}

const waiting = (label, child) =>
  h(Suspense, { key: label, fallback: h("p", null, `${label}…`) }, child);

/**
 * `reviews` is what the server waits for, and the page has with the answer.
 * `never` is a part that waits for what never comes, in the page only, and
 * `rows` how much there is to do.
 */
export function App({ reviews, never, rows = 60, Part }) {
  return h(
    "html",
    { lang: "en" },
    h("head", null, h("title", null, "Shop")),
    h(
      "body",
      { "data-rows": rows },
      h(Counter, { label: "Basket" }),
      waiting("Reviews", h(Arriving, { data: reviews, label: "Reviews" })),
      waiting("Related", h(Part ?? lazyPart)),
      waiting(
        "List",
        h(
          "ul",
          null,
          Array.from({ length: rows }, (_, key) => h(Slow, { key })),
        ),
      ),
      waiting("Last", h(Counter, { label: "Last" })),
      never && waiting("Never", h(Arriving, { data: never, label: "Never" })),
    ),
  );
}

export const Related = () => h(Counter, { label: "Related" });
const lazyPart = lazy(() => import("./related.mjs"));
