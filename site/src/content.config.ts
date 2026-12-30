import { readFileSync } from "node:fs";
import { defineCollection } from "astro:content";
import { glob, type Loader } from "astro/loaders";
import { docsSchema } from "@astrojs/starlight/schema";
import { summaryOf, titleOf } from "./lib/guides.ts";
import { ROOT } from "./lib/repository.ts";

/** The site's own pages, in site/content, and the guides, in docs/. */
const files = glob({
  base: ROOT,
  pattern: ["site/content/**/*.{md,mdx}", "docs/*.md"],
  generateId: ({ entry }) => entry.replace(/^site\/content\//, "").replace(/\.mdx?$/, ""),
});

/** Those files, where one that names no title has its first heading for one,
 * and its first sentence for a description. */
const pages: Loader = {
  name: "spul-pages",
  load: (context) =>
    files.load({
      ...context,
      parseData: (entry) => {
        const { data, filePath } = entry;
        if (filePath === undefined || "title" in data) return context.parseData(entry);
        const markdown = readFileSync(filePath, "utf8");
        const own = { title: titleOf(markdown, filePath), description: summaryOf(markdown, filePath) };
        return context.parseData({ ...entry, data: { ...own, ...data } });
      },
    }),
};

export const collections = {
  docs: defineCollection({ loader: pages, schema: docsSchema() }),
};
