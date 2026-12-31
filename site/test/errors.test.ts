import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { titleOf } from "../src/lib/guides.ts";
import { ROOT } from "../src/lib/repository.ts";
import { attributes, decoded, fileAt, read } from "./pages.ts";

const DIRECTORY = join(ROOT, "docs", "errors");

/** Each code, and what its page's heading says of it. */
const codes = readdirSync(DIRECTORY)
  .filter((name) => name !== "README.md")
  .map((name) => name.replace(/\.md$/, ""))
  .sort()
  .map((code) => {
    const title = titleOf(readFileSync(join(DIRECTORY, `${code}.md`), "utf8"), code);
    assert.ok(title.startsWith(`${code}: `), `the heading of ${code}.md has to be "# ${code}: " and what is wrong`);
    return { code, says: title.slice(code.length + 2) };
  });

test("each code has a page at an address made from it", () => {
  assert.ok(codes.length > 0);
  for (const { code } of codes) assert.equal(fileAt(`/errors/${code}/`), `errors/${code}/index.html`);
});

test("the list of codes has each one, and what it means", () => {
  const html = read("errors/index.html");
  const main = html.slice(html.indexOf("<main"), html.indexOf("</main>"));
  const list = /<ul>[\s\S]*?<\/ul>/.exec(main)?.[0] ?? "";
  const links = attributes(list, "a", "href");
  assert.deepEqual(links, codes.map(({ code }) => `/errors/${code}/`));
  const text = decoded(list.replace(/<[^>]+>/g, ""));
  const markdown = read("errors/index.md");
  for (const { code, says } of codes) {
    assert.ok(text.includes(`${code}: ${says}`), `the list does not say what ${code} means`);
    assert.ok(markdown.includes(`- [${code}](https://spul.dev/errors/${code}/index.md): ${says}\n`), `the Markdown list does not have ${code}`);
  }
});

test("an example says which file each part of it is", () => {
  const html = read("errors/missing-fixture/index.html");
  const captions = [...html.matchAll(/<figcaption[^>]*>([\s\S]*?)<\/figcaption>/g)].map(([, inside]) => inside!.replace(/<[^>]+>/g, ""));
  assert.ok(captions.includes("spul.toml"), captions.join());
  assert.ok(captions.includes("package.json"), captions.join());
});

test("the list of codes is for whoever met one, not for whoever adds one", () => {
  assert.doesNotMatch(read("errors/index.md"), /To add a code|codes\.rs/);
  assert.ok(fileAt("/errors/README/") === undefined);
});
