import { readFileSync } from "node:fs";
import { join } from "node:path";
import { defineCollection } from "astro:content";
import { glob, type Loader } from "astro/loaders";
import { docsSchema } from "@astrojs/starlight/schema";
import { slugOf, summaryOf, titleOf } from "./lib/guides.ts";
import { ROOT } from "./lib/repository.ts";

/** The guides. */
const files = glob({
  base: join(ROOT, "docs"),
  pattern: ["**/*.md", "!errors/README.md"],
  generateId: ({ entry }) => slugOf(`docs/${entry}`)!,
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
