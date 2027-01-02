// The semantic outline of a VNode tree: roles, accessible names and states,
// following the HTML-AAM mappings and the accessible name rules for the
// elements the live view uses. It lets unit tests (and the e2e suite's
// locator check) find the live view's controls the way Spul will, by role
// and name, before the daemon's real tree source is wired in.
import type { Child, VNode } from "./vnode.ts";

export interface AxNode {
  role: string;
  name: string;
  states: string[];
  children: AxNode[];
  /** The element this node came from, so a test double can act on it. */
  el?: VNode;
}

export type Locator =
  | { role: string; name?: string; contains?: never; within?: Locator }
  | { role: string; contains: string; name?: never; within?: Locator }
  | { handle: string; within?: Locator };

const HEADINGS = new Set(["h1", "h2", "h3", "h4", "h5", "h6"]);
/** Roles whose name comes from their content when no label is given. */
/** Rows and paragraphs are left out on purpose: Chromium does not name them
 * from content (and ARIA forbids naming a paragraph at all). */
const NAME_FROM_CONTENT = new Set([
  "button", "cell", "checkbox", "columnheader", "heading", "link", "rowheader", "tab", "treeitem",
]);

function implicitRole(node: VNode): string | undefined {
  const { tag, attrs } = node;
  if (HEADINGS.has(tag)) return "heading";
  switch (tag) {
    case "button": return "button";
    case "a": return attrs["href"] === undefined ? undefined : "link";
    case "nav": return "navigation";
    case "main": return "main";
    case "header": return "banner";
    case "ul":
    case "ol": return "list";
    case "li": return "listitem";
    case "table": return "table";
    case "tr": return "row";
    case "th": return "columnheader";
    case "td": return "cell";
    case "p": return "paragraph";
    case "fieldset": return "group";
    case "section": return attrs["aria-label"] !== undefined || attrs["aria-labelledby"] !== undefined ? "region" : undefined;
    case "img": return attrs["alt"] === "" ? undefined : "img";
    case "input": return attrs["type"] === "checkbox" ? "checkbox" : "textbox";
    default: return undefined;
  }
}

const collapse = (text: string): string => text.replace(/\s+/g, " ").trim();

function hidden(node: VNode): boolean {
  return node.attrs["hidden"] === true || node.attrs["aria-hidden"] === "true";
}

/** Elements whose text is separated from its neighbours' when names are
 * computed from content, as browsers do for block and table-cell boxes. */
const SEPARATED = new Set(["td", "th", "tr", "li", "p", "div", "section", "ul", "ol", "table", "tbody", "thead"]);

function text(child: Child): string {
  if (typeof child === "string") return child;
  if (hidden(child)) return "";
  let inner: string;
  if (child.tag === "img") inner = String(child.attrs["alt"] ?? "");
  else if (child.attrs["aria-label"] !== undefined) inner = String(child.attrs["aria-label"]);
  else inner = child.children.map(text).join("");
  return SEPARATED.has(child.tag) ? ` ${inner} ` : inner;
}

function byId(root: VNode, id: string): VNode | undefined {
  if (root.attrs["id"] === id) return root;
  for (const child of root.children) {
    if (typeof child === "string") continue;
    const found = byId(child, id);
    if (found) return found;
  }
  return undefined;
}

function nameOf(node: VNode, role: string, root: VNode, labelText: string | undefined): string {
  const label = node.attrs["aria-label"];
  if (label !== undefined) return collapse(String(label));
  const by = node.attrs["aria-labelledby"];
  if (by !== undefined) {
    return collapse(String(by).split(" ").map((id) => { const el = byId(root, id); return el ? text(el) : ""; }).join(" "));
  }
  if (node.tag === "img") return collapse(String(node.attrs["alt"] ?? ""));
  if (labelText !== undefined) return collapse(labelText);
  if (node.tag === "fieldset") {
    const legend = node.children.find((c): c is VNode => typeof c !== "string" && c.tag === "legend");
    return legend ? collapse(text(legend)) : "";
  }
  if (NAME_FROM_CONTENT.has(role)) return collapse(node.children.map(text).join(""));
  return "";
}

function statesOf(node: VNode): string[] {
  const states: string[] = [];
  if (node.attrs["aria-pressed"] === "true") states.push("pressed");
  if (node.attrs["checked"] === true) states.push("checked");
  if (node.attrs["disabled"] === true) states.push("disabled");
  if (node.attrs["aria-current"] !== undefined && node.attrs["aria-current"] !== "false") states.push("current");
  return states;
}

function walk(node: VNode, root: VNode, labelText: string | undefined): AxNode[] {
  if (hidden(node)) return [];
  // A <label> names the control inside it with all of its text.
  const ownLabel = node.tag === "label" ? text(node) : labelText;
  const children = node.children.flatMap((c) => (typeof c === "string" ? [] : walk(c, root, ownLabel)));
  const role = typeof node.attrs["role"] === "string" ? node.attrs["role"] : implicitRole(node);
  if (role === undefined || role === "presentation" || role === "none") return children;
  const isControl = role === "checkbox" || role === "textbox";
  return [{ role, name: nameOf(node, role, root, isControl ? labelText : undefined), states: statesOf(node), children, el: node }];
}

/** The semantic outline of a rendered view, rooted at a document node. */
export function outline(root: VNode): AxNode {
  return { role: "document", name: "", states: [], children: walk(root, root, undefined) };
}

function matches(node: AxNode, locator: Locator): boolean {
  if ("handle" in locator) return false;
  if (node.role !== locator.role) return false;
  if (locator.contains !== undefined) return node.name.includes(locator.contains.trim().replace(/\s+/g, " "));
  return locator.name === undefined || node.name === locator.name;
}

function descendants(node: AxNode): AxNode[] {
  return node.children.flatMap((c) => [c, ...descendants(c)]);
}

/** Every node a locator matches, as the daemon would resolve it: exact role
 * and name, or a part of the name, inside any match of its `within` locator. */
export function find(root: AxNode, locator: Locator): AxNode[] {
  const scopes = locator.within ? find(root, locator.within) : [root];
  const found = new Set<AxNode>();
  for (const scope of scopes) for (const node of descendants(scope)) if (matches(node, locator)) found.add(node);
  return [...found];
}
