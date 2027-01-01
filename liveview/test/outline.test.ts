import { test } from "node:test";
import assert from "node:assert/strict";
import { h } from "../src/vnode.ts";
import { find, outline } from "../src/outline.ts";

const page = h(
  "div",
  {},
  h("h1", {}, "Title"),
  h(
    "nav",
    { "aria-label": "Runs" },
    h("ul", {}, h("li", {}, h("button", { "aria-current": "true" }, "one")), h("li", {}, h("button", {}, "two"))),
  ),
  h("section", { "aria-labelledby": "s-h" }, h("h2", { id: "s-h" }, "Details"), h("button", {}, "one")),
  h("section", {}, h("p", {}, "no label, no region")),
  h("p", { role: "note", "aria-label": "A note" }, "A note"),
  h("img", { alt: "Frame from event 4", src: "x" }),
  h("img", { alt: "", src: "decorative" }),
  h("fieldset", {}, h("legend", {}, "Streams"), h("label", {}, h("input", { type: "checkbox", checked: true }), " action")),
  h("p", { role: "status", "aria-label": "Outcome: pass" }, "pass"),
  h("div", { hidden: true }, h("button", {}, "hidden")),
  h("table", { "aria-label": "Events" }, h("tr", {}, h("td", {}, h("button", {}, "Event 0")))),
);

test("implicit roles and names follow the HTML mappings", () => {
  const ax = outline(page);
  const flat = (n: typeof ax): string[] => [`${n.role}:${n.name}`, ...n.children.flatMap(flat)];
  assert.deepEqual(flat(ax), [
    "document:",
    "heading:Title",
    "navigation:Runs",
    "list:",
    "listitem:",
    "button:one",
    "listitem:",
    "button:two",
    "region:Details",
    "heading:Details",
    "button:one",
    "paragraph:",
    "note:A note",
    "img:Frame from event 4",
    "group:Streams",
    "checkbox:action",
    "status:Outcome: pass",
    "table:Events",
    "row:",
    "cell:Event 0",
    "button:Event 0",
  ]);
});

test("states come from aria-pressed and checked", () => {
  const ax = outline(page);
  assert.deepEqual(find(ax, { role: "button", name: "one", within: { role: "navigation", name: "Runs" } })[0]?.states, [
    "current",
  ]);
  assert.deepEqual(find(ax, { role: "checkbox", name: "action" })[0]?.states, ["checked"]);
});

test("find matches role, exact name and within, and reports every candidate", () => {
  const ax = outline(page);
  assert.equal(find(ax, { role: "button", name: "one" }).length, 2);
  assert.equal(find(ax, { role: "button", name: "one", within: { role: "region", name: "Details" } }).length, 1);
  assert.equal(find(ax, { role: "button" }).length, 4);
  assert.equal(find(ax, { role: "button", contains: "o", within: { role: "navigation", contains: "un" } }).length, 2);
  assert.equal(find(ax, { role: "button", contains: "One" }).length, 0);
  assert.equal(find(ax, { role: "button", name: "hidden" }).length, 0);
  assert.equal(find(ax, { handle: "anything" }).length, 0);
});

test("rows and paragraphs are not named from their content, as in Chromium", () => {
  const ax = outline(h("table", {}, h("tr", {}, h("td", {}, "a")), h("tr", { "aria-label": "Row b" }, h("td", {}, "b"))));
  assert.deepEqual(find(ax, { role: "row" }).map((r) => r.name), ["", "Row b"]);
  assert.equal(outline(h("p", {}, "text")).children[0]?.name, "");
});
