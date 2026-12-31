import assert from "node:assert/strict";
import { test } from "node:test";
import { VIEW } from "../src/lib/demo.ts";
import { guideSlugs } from "../src/lib/guides.ts";
import { attributes, fileAt, files, loads, loadsInCss, ORIGIN, pages, read } from "./pages.ts";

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
      // What the live view's addresses name is for test/demo.test.ts.
      else if (url.hash.length > 1 && file.endsWith(".html") && url.pathname !== VIEW) {
        const id = decodeURIComponent(url.hash.slice(1));
        if (!attributes(read(file), "\\w[\\w-]*", "id").includes(id)) dead.push(`${address} links to ${href}, and there is no such part`);
      }
    }
  }
  assert.deepEqual(dead, []);
});

test("whatever a page can load from is looked at", () => {
  const html = `<img src="a" srcset="b 1x, c 2x"><video poster="d"></video><object data="e"></object>
    <link rel="stylesheet" href="f"><link rel="canonical" href="no"><a href="no"></a>
    <style>@import "g"; p { background: url(h) }</style><p style="background: url('i')"></p>`;
  assert.deepEqual(loads(html).sort(), ["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
});

test("a page loads nothing from another site", () => {
  const loaded: string[] = [];
  for (const { address, html } of pages) {
    for (const source of loads(html)) {
      if (!source.startsWith("data:") && new URL(source, ORIGIN + address).origin !== ORIGIN) loaded.push(`${address} loads ${source}`);
    }
  }
  for (const path of files.filter((name) => name.endsWith(".css"))) {
    for (const url of loadsInCss(read(path))) {
      if (/^(https?:)?\/\//.test(url)) loaded.push(`${path} loads ${url}`);
    }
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
