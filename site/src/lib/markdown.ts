// Each page is there in Markdown too, for agents and whoever would rather read
// it so, and llms.txt lists them. Where they are follows https://llmstxt.org:
// /docs/adopting/ has /docs/adopting/index.md.
import { fromMarkdown } from "mdast-util-from-markdown";
import { gfmFromMarkdown } from "mdast-util-gfm";
import { gfm } from "micromark-extension-gfm";
import { linkFrom, type Node } from "./guides.ts";
import { DESCRIPTION, TITLE, caption, errors, frameworks, install, license, showing, steps, summary } from "./home.ts";
import { REPOSITORY } from "./repository.ts";

export const SITE = "https://spul.dev";

/** The address of the Markdown of the page at `address`, such as `/docs/adopting/`. */
export const markdownOf = (address: string): string => `${address}index.md`;

/** Where a link in a page leads from its Markdown: to the whole address, as
 * the file may be read anywhere, and to a page's Markdown rather than the page. */
function whole(url: string): string {
  if (!url.startsWith("/")) return url;
  const [path = "", hash] = url.split("#", 2);
  return SITE + (path.endsWith("/") ? markdownOf(path) : path) + (hash === undefined ? "" : `#${hash}`);
}

/** A guide as it was written, but for its links, which lead somewhere from the
 * site, and its comments, which are for whoever edits it. */
export function guideMarkdown(markdown: string, file: string): string {
  const edits: { from: number; to: number; text: string }[] = [];
  const visit = (node: Node & { position?: { start: { offset?: number }; end: { offset?: number } } }) => {
    const from = node.position?.start.offset ?? 0;
    const to = node.position?.end.offset ?? 0;
    if (node.type === "html" && node.value!.startsWith("<!--")) edits.push({ from, to, text: "" });
    if ((node.type === "link" || node.type === "definition") && node.url !== undefined) {
      const url = whole(linkFrom(file, node.url));
      const at = markdown.lastIndexOf(node.url, to);
      if (url !== node.url) {
        if (at < from) throw new Error(`${file} writes the link ${node.url} in a way that its Markdown cannot follow`);
        edits.push({ from: at, to: at + node.url.length, text: url });
      }
    }
    node.children?.forEach(visit);
  };
  visit(fromMarkdown(markdown, { extensions: [gfm()], mdastExtensions: [gfmFromMarkdown()] }) as Node);
  let text = markdown;
  for (const { from, to, text: put } of edits.sort((a, b) => b.from - a.from)) text = text.slice(0, from) + put + text.slice(to);
  return `${text.replace(/\n{3,}/g, "\n\n").trim()}\n`;
}

const block = (code: string): string => `\`\`\`\n${code}\n\`\`\``;

/** The home page. */
export const homeMarkdown = (): string =>
  `${[
    `# ${TITLE}`,
    summary.says,
    showing.says,
    "## One failed test",
    // The picture's colours are not here to be read.
    caption.says.replace(/^.*? They match/, "Two runs, the last that passed and one that failed. They match"),
    steps.map(({ who, says, differs }, at) => `${at + 1}. ${who}: ${says}. ${differs ?? "Same in both runs"}.`).join("\n"),
    `## ${install.says}`,
    block(install.commands.join("\n")),
    `${frameworks.says} See [each version](${SITE}${markdownOf("/docs/frameworks/")}).`,
    `## ${errors.says}`,
    block(errors.output),
    `${license.says}. [Its source is on GitHub](${REPOSITORY}).`,
  ].join("\n\n")}\n`;

export interface Listed {
  title: string;
  description: string;
  address: string;
}

/** The list of what there is to read, for agents. */
export const llms = (guides: Listed[]): string =>
  `${[
    "# Spul",
    `> ${DESCRIPTION}`,
    `${summary.says.slice(DESCRIPTION.length).trim()} It does not test mobile apps yet.`,
    "Each page of this site is there in Markdown: add `index.md` to its address.",
    "## Guides",
    guides.map(({ title, description, address }) => `- [${title}](${SITE}${markdownOf(address)}): ${description}`).join("\n"),
    "## Optional",
    `- [Home page](${SITE}/index.md): what Spul is for, in one failed test\n- [Source](${REPOSITORY}): the code, and the contracts in \`spec/\``,
  ].join("\n\n")}\n`;
