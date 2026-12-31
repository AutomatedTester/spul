// The site as it was built, for the tests that read it.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";

export const DIST = join(import.meta.dirname, "..", "dist");
export const ORIGIN = "https://spul.dev";

if (!existsSync(join(DIST, "index.html"))) {
  throw new Error("the site is not built: run `npm run build` in site/ first");
}

/** Every file of the site, by its address without the first `/`. */
export const files: string[] = readdirSync(DIST, { recursive: true, encoding: "utf8" })
  .filter((path) => statSync(join(DIST, path)).isFile())
  .map((path) => path.split(sep).join("/"));

export const read = (path: string): string => readFileSync(join(DIST, path), "utf8");

export interface Page {
  /** Its address, such as `/docs/adopting/`. */
  address: string;
  html: string;
}

/** A page without the code that its copy buttons hold: a tag in there is text,
 * not a part of the page. */
const withoutCopies = (html: string): string => html.replace(/ data-code="[^"]*"/g, "");

/** Every page, less the one that says there is none at an address. */
export const pages: Page[] = files
  .filter((path) => path.endsWith("index.html"))
  .map((path) => ({ address: `/${path.slice(0, -"index.html".length)}`, html: withoutCopies(read(path)) }));

/** The file that answers at `address` on a static host. */
export function fileAt(address: string): string | undefined {
  const path = decodeURIComponent(address).replace(/^\//, "");
  return [path, `${path}index.html`].find((name) => files.includes(relative(".", name).split(sep).join("/")));
}

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };

/** Text as a reader sees it, from text in HTML. */
export const decoded = (text: string): string =>
  text.replace(/&(?:#x([0-9a-f]+)|#(\d+)|(\w+));/gi, (all, hex?: string, dec?: string, name?: string) =>
    hex ? String.fromCodePoint(parseInt(hex, 16))
    : dec ? String.fromCodePoint(Number(dec))
    : (ENTITIES[name!] ?? all));

/** The values of an attribute on every element of the kinds named. */
export function attributes(html: string, tags: string, name: string): string[] {
  const found: string[] = [];
  for (const [element] of html.matchAll(new RegExp(`<(?:${tags})\\b[^>]*>`, "g"))) {
    const value = new RegExp(`\\s${name}="([^"]*)"`).exec(element)?.[1];
    if (value !== undefined) found.push(decoded(value));
  }
  return found;
}

/** What a style sheet, or a style, loads. */
export const loadsInCss = (css: string): string[] => [
  ...[...css.matchAll(/url\(\s*["']?([^"')]+)/g)].map(([, url]) => url!),
  ...[...css.matchAll(/@import\s*["']([^"']+)/g)].map(([, url]) => url!),
];

/** What a page loads as it opens, less what its scripts and style sheets do. */
export function loads(html: string): string[] {
  const found = [
    ...attributes(html, "script|img|iframe|embed|source|track|video|audio|input", "src"),
    ...attributes(html, "video", "poster"),
    ...attributes(html, "object", "data"),
    ...attributes(html, "img|source", "srcset").flatMap((set) => set.split(/,\s+/).map((one) => one.trim().split(/\s/)[0]!)),
    ...attributes(html, "\\w[\\w-]*", "style").flatMap(loadsInCss),
  ];
  for (const [link] of html.matchAll(/<link\b[^>]*>/g)) {
    if (/rel="(stylesheet|icon|shortcut icon|apple-touch-icon|manifest|preload|modulepreload|preconnect)"/.test(link)) {
      found.push(...attributes(link, "link", "href"));
    }
  }
  for (const [, css] of html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/g)) found.push(...loadsInCss(css!));
  return found;
}
