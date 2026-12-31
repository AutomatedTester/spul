import { readFileSync } from "node:fs";
import { fileOf, guideSlugs } from "../../lib/guides.ts";
import { guideMarkdown } from "../../lib/markdown.ts";

export const getStaticPaths = () => guideSlugs().map((guide) => ({ params: { guide } }));

export function GET({ params }: { params: { guide: string } }) {
  const file = fileOf(params.guide);
  return new Response(guideMarkdown(readFileSync(file, "utf8"), file));
}
