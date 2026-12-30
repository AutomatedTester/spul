import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileOf, guideSlugs } from "../src/lib/guides.ts";
import { guideMarkdown } from "../src/lib/markdown.ts";
import { ROOT } from "../src/lib/repository.ts";
import { attributes, decoded, fileAt, files, ORIGIN, pages, read } from "./pages.ts";

const adopting = join(ROOT, "docs", "adopting.md");

test("a guide's Markdown is as it was written, with links that lead somewhere", () => {
  const written = [
    "# A `guide`",
    "",
    "<!-- Do not edit. -->",
    "",
    "See [frameworks.md](frameworks.md#on-windows), [spec](../spec/) and [below](#more).",
    "",
    "| a | b |",
    "| --- | --- |",
    "| [x][one] | `[not](a-link.md)` |",
    "",
    "[one]: ../LICENSE",
    "",
  ].join("\n");
  const made = guideMarkdown(written, adopting);
  assert.match(made, /^# A `guide`\n\nSee \[frameworks\.md\]\(https:\/\/spul\.dev\/docs\/frameworks\/index\.md#on-windows\), \[spec\]\(https:\/\/github\.com\/[^)]+\/tree\/trunk\/spec\) and \[below\]\(#more\)\.\n/);
  assert.match(made, /\| \[x\]\[one\] \| `\[not\]\(a-link\.md\)` \|/);
  assert.match(made, /\[one\]: https:\/\/github\.com\/\S+\/blob\/trunk\/LICENSE\n$/);
});

test("only where a link leads changes, and nothing else goes", () => {
  const made = (written: string) => guideMarkdown(written, adopting).trimEnd();
  const frameworks = "https://spul.dev/docs/frameworks/index.md";
  assert.equal(made('[t](frameworks.md "see frameworks.md")'), `[t](${frameworks} "see frameworks.md")`);
  assert.match(made("See [this directory](.)."), /^See \[this directory\]\(https:[^)]+\/tree\/trunk\/docs\)\.$/);
  assert.equal(made("[frameworks.md](<frameworks.md#a&amp;b>)"), `[frameworks.md](<${frameworks}#a&b>)`);
  assert.equal(made("<!-- n --> Kept [w](x) paragraph."), "Kept [w](x) paragraph.");
  assert.equal(made("Kept <!-- n -->too."), "Kept too.");
  assert.equal(made("```\n<!-- code -->\n\n\n\n[a](frameworks.md)\n```"), "```\n<!-- code -->\n\n\n\n[a](frameworks.md)\n```");
  assert.match(made("![mark](../site/src/assets/mark.svg)"), /^!\[mark\]\(https:[^)]+\/raw\/trunk\/site\/src\/assets\/mark\.svg\)$/);
});

test("the site serves each guide's Markdown whole", () => {
  for (const slug of guideSlugs()) {
    const file = fileOf(slug);
    assert.equal(read(`${slug}/index.md`), guideMarkdown(readFileSync(file, "utf8"), file));
  }
});

test("the page for an address with nothing at it names no Markdown", () => {
  assert.doesNotMatch(read("404.html"), /text\/markdown/);
});

test("every page says where its Markdown is, in its head and to its reader", () => {
  for (const { address, html } of pages) {
    const heads = [...html.matchAll(/<link\b[^>]*>/g)].map(([link]) => link);
    const own = heads.filter((link) => link.includes('type="text/markdown"')).flatMap((link) => attributes(link, "link", "href"));
    assert.deepEqual(own, [`${address}index.md`]);
    assert.ok(heads.some((link) => link.includes('rel="describedby"') && link.includes('href="/llms.txt"')), `${address} does not name llms.txt`);
    assert.ok(attributes(html, "a", "href").includes(`${address}index.md`), `${address} has no link to its Markdown`);
  }
});

test("a page and its Markdown have the same headings", () => {
  for (const { address, html } of pages) {
    const main = html.slice(html.indexOf("<main"), html.indexOf("</main>"));
    const shown = [...main.matchAll(/<h[1-6]\b[^>]*>([\s\S]*?)<\/h[1-6]>/g)]
      .map(([, inside]) => decoded(inside!.replace(/<[^>]+>/g, "")).trim())
      .filter((text) => text !== "On this page");
    const markdown = read(`${address.slice(1)}index.md`).replace(/^```[\s\S]*?^```$/gm, "");
    const written = [...markdown.matchAll(/^#{1,6} (.+)$/gm)].map(([, text]) => text!.replace(/`/g, "").replace(/\[([^\]]+)\]\([^)]*\)/g, "$1"));
    // The home page's picture has a caption in place of a heading.
    assert.deepEqual(shown, written.filter((text) => text !== "One failed test"), address);
  }
});

test("llms.txt lists every page, in the form of the proposal", () => {
  const list = read("llms.txt");
  assert.match(list, /^# Spul\n\n> .+\n\n[\s\S]*?\n## Guides\n\n- \[/);
  assert.match(list, /\n## Frameworks\n\n- \[Angular\]/);
  assert.match(list, /\n## Error codes\n\n- \[Error codes\]\(https:\/\/spul\.dev\/errors\/index\.md\)/);
  for (const { address } of pages) assert.ok(list.includes(`](${ORIGIN}${address}index.md): `), `llms.txt does not list ${address}`);
  const items = list.split("\n").filter((line) => line.startsWith("- "));
  for (const item of items) assert.match(item, /^- \[[^\]]+\]\(https:\/\/[^)]+\): \S/);
});

test("every link in Markdown to the site leads to something on it", () => {
  const dead: string[] = [];
  for (const path of files.filter((name) => name.endsWith(".md") || name === "llms.txt")) {
    for (const [, href] of read(path).matchAll(/\]\((\/[^)\s]*|https:\/\/spul\.dev[^)\s]*)\)/g)) {
      const { pathname } = new URL(href!, ORIGIN);
      if (href!.startsWith("/") || !files.includes(pathname.slice(1)) || fileAt(pathname) === undefined) dead.push(`${path} links to ${href}`);
    }
  }
  assert.deepEqual(dead, []);
});
