import { readFileSync } from "node:fs";
import { join } from "node:path";
import { guideSlugs } from "../../../lib/guides.ts";
import { guideMarkdown } from "../../../lib/markdown.ts";
import { ROOT } from "../../../lib/repository.ts";

export const getStaticPaths = () => guideSlugs().map((slug) => ({ params: { guide: slug.slice("docs/".length) } }));

export function GET({ params }: { params: { guide: string } }) {
  const file = join(ROOT, "docs", `${params.guide}.md`);
  return new Response(guideMarkdown(readFileSync(file, "utf8"), file));
}
