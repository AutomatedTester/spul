// Each page is there in Markdown too, for agents and whoever would rather read
// it so, and llms.txt lists them. Where they are follows https://llmstxt.org:
// /docs/adopting/ has /docs/adopting/index.md.
import { parse, postprocess, preprocess } from "micromark";
import { gfm } from "micromark-extension-gfm";
import { decodeString } from "micromark-util-decode-string";
import * as demo from "./demo.ts";
import { LIST, byPart, errorCodes, linkFrom } from "./guides.ts";
import { DESCRIPTION, TITLE, caption, careful, compared, errors, frameworks, grid, install, license, moving, movingGuides, recorded, recording, showing, staying, steps, suite, suiteGuides, summary } from "./home.ts";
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

/** A guide as it was written, but for its links, which lead somewhere from
 * wherever it is read, and its comments, which are for whoever edits it. */
export function guideMarkdown(markdown: string, file: string): string {
  const edits: { from: number; to: number; text: string }[] = [];
  let images = 0;
  for (const [event, { type, start, end }] of postprocess(parse({ extensions: [gfm()] }).document().write(preprocess()(markdown, undefined, true)))) {
    if (type === "image") images += event === "enter" ? 1 : -1;
    if (event === "exit") continue;
    const written = markdown.slice(start.offset, end.offset);
    if (type === "resourceDestinationString" || type === "definitionDestinationString") {
      const url = decodeString(written);
      let text = whole(linkFrom(file, url));
      if (images > 0) text = text.replace(`${REPOSITORY}/blob/`, `${REPOSITORY}/raw/`);
      if (text !== url) edits.push({ from: start.offset, to: end.offset, text });
    }
    if (type === "htmlFlow" || type === "htmlText") {
      for (const { 0: comment, index } of written.matchAll(/<!--[\s\S]*?-->/g)) {
        const from = start.offset + index;
        // One that has lines to itself takes the empty line after it along.
        const alone = from === 0 || markdown[from - 1] === "\n";
        const after = from + comment.length;
        edits.push({ from, to: after + (alone ? /^\n*/.exec(markdown.slice(after))![0].length : 0), text: "" });
      }
    }
  }
  let text = markdown;
  for (const { from, to, text: put } of edits.sort((a, b) => b.from - a.from)) text = text.slice(0, from) + put + text.slice(to);
  return `${text.trim()}\n`;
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
    `[See this failure, event by event](${SITE}${markdownOf(demo.ADDRESS)}).`,
    `## ${install.says}`,
    block(install.commands.join("\n")),
    `${frameworks.says} See [each version](${SITE}${markdownOf("/docs/frameworks/")}), and [how fast Spul is](${SITE}${markdownOf("/numbers/")}).`,
    `## ${suite.says}`,
    block(suite.commands.join("\n")),
    `${recording.says} ${recorded.says} ${grid.says}`,
    suiteGuides.map(({ tool, address, part }) => `- [Record a ${tool} suite](${SITE}${markdownOf(address)}${part})`).join("\n"),
    `## ${moving.says}`,
    `${compared.says} ${staying.says}`,
    movingGuides.map(({ tool, address }) => `- [Move a ${tool} suite](${SITE}${markdownOf(address)})`).join("\n"),
    `## ${errors.says}`,
    block(errors.output),
    [
      ...careful.pages.map(({ says, address }) => `- [${says}](${SITE}${markdownOf(address)})`),
      ...careful.files.map(({ says, address }) => `- [${says}](${address})`),
    ].join("\n"),
    `${license.says}. [Its source is on GitHub](${REPOSITORY}).`,
  ].join("\n\n")}\n`;

/** What the list of error codes says before the codes. */
export const ABOUT_ERRORS =
  "Spul gives an error a code when there is something you can do about it, and prints it, as in `error[no-browser]`. " +
  "Each code has a page: what went wrong, why, and how to fix it. `spul explain no-browser` prints the same page in a terminal.";

/** That list. */
export const errorsMarkdown = (): string =>
  `# ${LIST.title}\n\n${ABOUT_ERRORS}\n\n${errorCodes()
    .map(({ code, says, address }) => `- [${code}](${SITE}${markdownOf(address)}): ${says}`)
    .join("\n")}\n`;

/** What llms.txt says of the demo. */
export const listedDemo = `- [${demo.TITLE}](${SITE}${markdownOf(demo.ADDRESS)}): ${demo.DESCRIPTION}`;

/** The demo, with the events that its live view shows as text. */
export const demoMarkdown = (): string =>
  `${[
    `# ${demo.TITLE}`,
    ...demo.INTRO.map((says) => says.replace("Below is its live view on those recordings", `[The live view shows those recordings](${SITE}${demo.viewOf(demo.FAILED, demo.PARTS)})`)),
    `## ${demo.HEADINGS.parts}`,
    demo.PARTING,
    demo.steps.map(({ who, says, event }, at) => `${at + 1}. ${who} ${says} Event ${event}.`).join("\n"),
    "Spul says so in one line:",
    block(demo.LINE),
    `## ${demo.HEADINGS.view}`,
    "What happened from the last tap to where the runs part, as the live view lists it:",
    block(demo.lastTap().join("\n")),
    `## ${demo.HEADINGS.test}`,
    block(demo.TEST),
  ].join("\n\n")}\n`;

export interface Listed {
  title: string;
  description: string;
  address: string;
}

/** The list of what there is to read, for agents. `more` is a line for each
 * page that is no guide. */
export const llms = (guides: Listed[], more: string[]): string =>
  `${[
    "# Spul",
    `> ${DESCRIPTION}`,
    `${summary.says.slice(DESCRIPTION.length).trim()} It does not test mobile apps yet.`,
    "Each page of this site is there in Markdown: add `index.md` to its address.",
    ...byPart(guides, ({ address }) => address.slice(1, -1)).flatMap(({ label, pages }) => [
      `## ${label}`,
      pages.map(({ title, description, address }) => `- [${title}](${SITE}${markdownOf(address)}): ${description}`).join("\n"),
    ]),
    "## More",
    more.join("\n"),
    "## Optional",
    `- [Home page](${SITE}/index.md): what Spul is for, in one failed test\n- [Source](${REPOSITORY}): the code, and the contracts in \`spec/\``,
  ].join("\n\n")}\n`;
