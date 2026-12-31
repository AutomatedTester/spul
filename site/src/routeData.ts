// What the head of each guide's page says of its Markdown.
import { defineRouteMiddleware } from "@astrojs/starlight/route-data";
import { hasMarkdown } from "./lib/guides.ts";
import { markdownOf } from "./lib/markdown.ts";

export const onRequest = defineRouteMiddleware(({ locals }) => {
  const { entry, head } = locals.starlightRoute;
  head.push({ tag: "link", attrs: { rel: "describedby", type: "text/plain", href: "/llms.txt" } });
  if (hasMarkdown(entry.id)) {
    head.push({ tag: "link", attrs: { rel: "alternate", type: "text/markdown", href: markdownOf(`/${entry.id}/`) } });
  }
});
