// The guides in docs/ are written to be read on GitHub too, so they have a
// heading for a title and links to files. These turn one into a page.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { BRANCH, REPOSITORY, ROOT } from "./repository.ts";

/** The part of a Markdown tree that this file reads. */
export interface Node {
  type: string;
  depth?: number;
  url?: string;
  value?: string;
  /** What a code block says after its language. */
  meta?: string | null | undefined;
  children?: Node[];
}

const TITLE = /^#\s+(.+?)\s*$/m;
const FENCE = /^(```|~~~)[\s\S]*?^\1.*$/gm;

/** Text without its links, code marks and stars. */
const plain = (text: string): string => text.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/[`*]/g, "");

/** A guide's title: its first heading. */
export function titleOf(markdown: string, file: string): string {
  const title = TITLE.exec(markdown)?.[1];
  if (title === undefined) throw new Error(`${file} has no "# " heading to be its page's title`);
  return plain(title);
}

/** What a guide is about: the first sentence of its first paragraph. */
export function summaryOf(markdown: string, file: string): string {
  const paragraph = markdown
    .replace(TITLE, "")
    .replace(FENCE, "")
    .split(/\n\s*\n/)
    .map((block) => block.trim())
    .find((block) => /^[\w"`*[]/.test(block));
  if (paragraph === undefined) throw new Error(`${file} has no paragraph to say what it is about`);
  const text = plain(paragraph.replace(/\s+/g, " "));
  return /^.*?[.!?](?= |$)/.exec(text)?.[0] ?? text;
}

/** The pages of the error codes, one file for each. Their addresses are short and
 * stay as they are, so that Spul can print them. */
const ERRORS = "docs/errors";

/** The name of the page made from `path`, a file named from the repository's
 * root, or nothing when it is no guide: `docs/adopting` for `docs/adopting.md`,
 * and `errors/no-browser` for `docs/errors/no-browser.md`. The README there is
 * for whoever adds a code: the site has a list of its own in its place. */
export function slugOf(path: string): string | undefined {
  if (path === `${ERRORS}/README.md`) return undefined;
  return /^(docs\/.+)\.md$/.exec(path)?.[1]?.replace(/^docs\/errors\//, "errors/");
}

/** The address on the site of that page, or nothing when there is none. */
export function pageOf(path: string): string | undefined {
  if (path === ERRORS || path === `${ERRORS}/README.md`) return LIST.address;
  const slug = slugOf(path);
  return slug === undefined ? undefined : `/${slug}/`;
}

/** Where a link in `file` leads from the site: to the page made from the file
 * it names, or else to that file in the repository. */
export function linkFrom(file: string, url: string): string {
  if (/^([a-z][a-z+.-]*:|#|\/)/i.test(url)) return url;
  const [target = "", hash] = url.split("#", 2);
  const full = resolve(dirname(file), decodeURIComponent(target));
  const path = relative(ROOT, full).split(sep).join("/");
  const name = relative(ROOT, file).split(sep).join("/");
  if (path.startsWith("..") || isAbsolute(path) || !existsSync(full)) {
    throw new Error(`${name} links to ${url}, which is not in the repository`);
  }
  const kind = statSync(full).isDirectory() ? "tree" : "blob";
  const address = pageOf(path) ?? `${REPOSITORY}/${kind}/${BRANCH}/${path}`;
  return hash === undefined ? address : `${address}#${hash}`;
}

/** Makes a guide's tree the body of a page: the title goes, as the page shows
 * it itself, each link leads somewhere from the site, and a code block that
 * names a file shows the name. */
export function toPage(tree: Node, file: string): void {
  const title = tree.children?.findIndex((node) => node.type === "heading" && node.depth === 1) ?? -1;
  if (title !== -1) tree.children!.splice(title, 1);
  const visit = (node: Node) => {
    if (node.url !== undefined && node.type !== "image") node.url = linkFrom(file, node.url);
    // ```toml spul.toml: the name of the file goes above the code.
    if (node.type === "code" && /^[\w./-]+$/.test(node.meta ?? "")) node.meta = `title="${node.meta}"`;
    node.children?.forEach(visit);
  };
  visit(tree);
}

/** The guides there are, by the names of their pages. */
export const guideSlugs = (): string[] =>
  readdirSync(join(ROOT, "docs"), { recursive: true, encoding: "utf8" })
    .map((name) => slugOf(`docs/${name.split(sep).join("/")}`))
    .filter((slug) => slug !== undefined)
    .sort();

/** The file that a guide's page is made from. */
export const fileOf = (slug: string): string => join(ROOT, `${slug.replace(/^errors\//, `${ERRORS}/`)}.md`);

/** The page that lists the error codes. */
export const LIST = {
  title: "Error codes",
  description: "What each error code of Spul means, with a page on why it happens and how to fix it.",
  address: "/errors/",
};

/** Each error code, and what its page's title says of it. */
export const errorCodes = (): { code: string; says: string; address: string }[] =>
  guideSlugs()
    .filter((slug) => slug.startsWith("errors/"))
    .map((slug) => {
      const code = slug.slice("errors/".length);
      const title = titleOf(readFileSync(fileOf(slug), "utf8"), fileOf(slug));
      if (!title.startsWith(`${code}: `)) throw new Error(`the heading of ${ERRORS}/${code}.md has to start with "${code}: "`);
      return { code, says: title.slice(code.length + 2), address: `/${slug}/` };
    });

/** Whether the page with this name has its Markdown beside it: all but the one
 * for an address with nothing at it. */
export const hasMarkdown = (slug: string): boolean => /^(docs\/|errors(\/|$))/.test(slug);

/** A part of the menu, and of llms.txt: the guides of one kind. */
interface Part {
  label: string;
  has: (slug: string) => boolean;
}

const PARTS: Part[] = [
  { label: "Guides", has: (slug) => /^docs\/(?!coming-from-)[^/]+$/.test(slug) },
  { label: "Coming from another tool", has: (slug) => slug.startsWith("docs/coming-from-") },
  { label: "Frameworks", has: (slug) => slug.startsWith("docs/frameworks/") },
  { label: "Error codes", has: (slug) => /^errors(\/|$)/.test(slug) },
];

/** `pages` by the part each belongs in, by its name. One that belongs in none
 * is an error, as nobody would find it. A part with no pages is left out. */
export function byPart<T>(pages: T[], slug: (page: T) => string): { label: string; pages: T[] }[] {
  const lost = pages.map(slug).find((name) => !PARTS.some(({ has }) => has(name)));
  if (lost !== undefined) throw new Error(`the menu has no part for ${lost}: add one to PARTS in guides.ts`);
  return PARTS.map(({ label, has }) => ({ label, pages: pages.filter((page) => has(slug(page))) })).filter(({ pages }) => pages.length > 0);
}

type Item = { slug: string; label?: string } | { link: string; label: string };

/** The menu beside each guide. A guide goes by its title there, and an error by
 * its code alone. */
export const menu = (): { label: string; items: Item[] }[] =>
  byPart(["errors", ...guideSlugs()], (slug) => slug).map(({ label, pages }) => ({
    label,
    items: pages.map((slug): Item => {
      if (slug === "errors") return { label: "All codes", link: LIST.address };
      return slug.startsWith("errors/") ? { slug, label: slug.slice("errors/".length) } : { slug };
    }),
  }));

/** Whether `file` is one of the guides. */
export const isGuide = (file: string): boolean => !relative(join(ROOT, "docs"), file).startsWith("..");

/** The Markdown plugin that does so for the guides, and leaves the site's own
 * pages as they are. */
export function guides() {
  return (tree: Node, file: { path?: string }) => {
    if (file.path !== undefined && isGuide(file.path)) toPage(tree, file.path);
  };
}
