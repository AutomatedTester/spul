import assert from "node:assert/strict";
import { test } from "node:test";
import { guideSlugs } from "../src/lib/guides.ts";
import { attributes, fileAt, files, ORIGIN, pages, read } from "./pages.ts";

test("there is a page for each guide", () => {
  const addresses = pages.map((page) => page.address);
  for (const slug of guideSlugs()) assert.ok(addresses.includes(`/${slug}/`), `no page for ${slug}`);
});

test("every link to the site itself leads to something on it", () => {
  const dead: string[] = [];
  for (const { address, html } of pages) {
    for (const href of attributes(html, "a|link", "href")) {
      const url = new URL(href, ORIGIN + address);
      if (url.origin !== ORIGIN) continue;
      const file = fileAt(url.pathname);
      if (file === undefined) dead.push(`${address} links to ${href}`);
      else if (url.hash.length > 1 && file.endsWith(".html")) {
        const id = decodeURIComponent(url.hash.slice(1));
        if (!attributes(read(file), "\\w[\\w-]*", "id").includes(id)) dead.push(`${address} links to ${href}, and there is no such part`);
      }
    }
  }
  assert.deepEqual(dead, []);
});

test("a page loads nothing from another site", () => {
  const loaded: string[] = [];
  for (const { address, html } of pages) {
    const sources = [...attributes(html, "script|img|iframe|source|video|audio", "src")];
    for (const [link] of html.matchAll(/<link\b[^>]*>/g)) {
      if (/rel="(stylesheet|icon|shortcut icon|preload|modulepreload|preconnect)"/.test(link)) sources.push(...attributes(link, "link", "href"));
    }
    for (const source of sources) {
      if (!source.startsWith("data:") && new URL(source, ORIGIN + address).origin !== ORIGIN) loaded.push(`${address} loads ${source}`);
    }
  }
  for (const path of files.filter((name) => name.endsWith(".css"))) {
    for (const [, url] of read(path).matchAll(/url\(\s*["']?((?:https?:)?\/\/[^"')]+)/g)) loaded.push(`${path} loads ${url}`);
  }
  assert.deepEqual(loaded, []);
});

test("every page has a title of its own, one main heading and a description", () => {
  const titles = new Map<string, string>();
  for (const { address, html } of pages) {
    const title = /<title>([^<]+)<\/title>/.exec(html)?.[1] ?? "";
    assert.notEqual(title, "", `${address} has no title`);
    assert.equal(titles.get(title), undefined, `${address} has the title of ${titles.get(title)}`);
    titles.set(title, address);
    assert.equal(html.match(/<h1\b/g)?.length, 1, `${address} has to have one main heading`);
    assert.match(html, /<meta[^>]*name="description"[^>]*content="[^"]+"/, `${address} has no description`);
  }
});
