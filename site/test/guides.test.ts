import assert from "node:assert/strict";
import { join } from "node:path";
import { test } from "node:test";
import { byPart, fileOf, guideSlugs, isGuide, linkFrom, menu, summaryOf, titleOf, toPage, type Node } from "../src/lib/guides.ts";
import { BRANCH, REPOSITORY, ROOT } from "../src/lib/repository.ts";

const adopting = join(ROOT, "docs", "adopting.md");

test("a guide's title is its first heading, as plain text", () => {
  assert.equal(titleOf("# Adopting `spul`\n\n## More\n", "docs/a.md"), "Adopting spul");
  assert.equal(titleOf("# See [adopting](adopting.md)\n", "docs/a.md"), "See adopting");
  assert.throws(() => titleOf("## Only a part\n", "docs/a.md"), /docs\/a\.md has no "# " heading/);
});

test("a guide says what it is about in its first sentence", () => {
  const guide = "# Adopting Spul\n\nTake `spul` up\n[slowly](a.md). Then faster.\n\nMore.\n";
  assert.equal(summaryOf(guide, "docs/a.md"), "Take spul up slowly.");
  assert.equal(summaryOf("# Start\n\n```sh\n# first\n\nnpm install\n```\n\nThat is all.\n", "docs/a.md"), "That is all.");
  assert.throws(() => summaryOf("# Only a title\n", "docs/a.md"), /docs\/a\.md has no paragraph/);
});

test("a link to another guide leads to its page", () => {
  assert.equal(linkFrom(adopting, "frameworks.md"), "/docs/frameworks/");
  assert.equal(linkFrom(adopting, "../docs/frameworks.md#on-windows"), "/docs/frameworks/#on-windows");
  assert.equal(linkFrom(adopting, "frameworks/next.md"), "/docs/frameworks/next/");
  assert.equal(linkFrom(join(ROOT, "docs", "frameworks", "next.md"), "../frameworks.md"), "/docs/frameworks/");
});

test("a link to any other file leads to the repository", () => {
  assert.equal(linkFrom(adopting, "../CONTRIBUTING.md#test-first"), `${REPOSITORY}/blob/${BRANCH}/CONTRIBUTING.md#test-first`);
  assert.equal(linkFrom(adopting, "../examples/shop/"), `${REPOSITORY}/tree/${BRANCH}/examples/shop`);
});

test("a link that names no file stays as it is", () => {
  for (const url of ["#using-other-services", "https://example.com/a.md", "mailto:a@example.com", "/docs/adopting/"]) {
    assert.equal(linkFrom(adopting, url), url);
  }
});

test("a link to a file that is not there stops the build", () => {
  assert.throws(() => linkFrom(adopting, "gone.md"), /docs\/adopting\.md links to gone\.md, which is not in the repository/);
  assert.throws(() => linkFrom(adopting, "../../outside.md"), /not in the repository/);
});

test("a guide's page has its title once, and its links lead somewhere", () => {
  const link: Node = { type: "link", url: "frameworks.md", children: [] };
  const tree: Node = {
    type: "root",
    children: [
      { type: "heading", depth: 1, children: [] },
      { type: "paragraph", children: [link] },
      { type: "heading", depth: 2, children: [] },
    ],
  };
  toPage(tree, adopting);
  assert.deepEqual(tree.children?.map((node) => node.type), ["paragraph", "heading"]);
  assert.equal(link.url, "/docs/frameworks/");
});

test("the guides are the files in docs/ and its directories", () => {
  assert.ok(guideSlugs().includes("docs/adopting"));
  assert.ok(guideSlugs().includes("docs/frameworks/next"));
  for (const slug of guideSlugs()) assert.ok(isGuide(fileOf(slug)), slug);
  assert.ok(isGuide(adopting));
  assert.ok(!isGuide(join(ROOT, "README.md")));
});

test("the menu has each guide once, and the frameworks in a part of their own", () => {
  const parts = new Map(menu().map(({ label, items }) => [label, items.map(({ slug }) => slug)]));
  assert.deepEqual([...parts.values()].flat().sort(), guideSlugs().sort());
  assert.ok(parts.get("Guides")!.includes("docs/limits"));
  assert.ok(parts.get("Frameworks")!.includes("docs/frameworks/next"));
});

test("the guides for those who come from another tool are a part, once there is one", () => {
  const parts = (...slugs: string[]) => byPart(slugs, (slug) => slug).map(({ label, pages }) => [label, ...pages]);
  assert.deepEqual(parts("docs/adopting", "docs/coming-from-webdriverio"), [
    ["Guides", "docs/adopting"],
    ["Coming from another tool", "docs/coming-from-webdriverio"],
  ]);
  assert.deepEqual(parts("docs/adopting"), [["Guides", "docs/adopting"]]);
});
