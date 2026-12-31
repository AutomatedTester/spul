// The semantic tree builder. Runs in the page.
//
// Roles, names, values and the ARIA states come from the Selenium atoms'
// accessibility snapshot, which follows WAI-ARIA 1.2, html-aam and accname
// 1.2: what is hidden in the accname sense (not rendered, aria-hidden,
// inert) is left out, generic wrappers are flattened away, and text that an
// ancestor's name already holds is not repeated. On top of that this module
// adds what the snapshot does not have: stable ids, bounds, real visibility
// (a node that is rendered but cannot really be seen, being zero-size,
// transparent with nothing drawn in its place, clipped, off the page or
// covered, is "hidden"), focusability and the actions a user can take, in the vocabulary documented in
// crates/spul-semantic, plus change notifications as versioned diffs.
//
// Deliberate departures from the snapshot: an editable root (contenteditable)
// is a textbox, a file input is a button, and date, time and colour inputs
// are textboxes. Chromium's own tree differs on the first and last (it calls
// an editable root generic and gives date inputs their own roles); the
// cross-check (crates/spul-semantic, web::cross_check) explains each
// difference through `explain` and `identify` below. Each browser's tree
// differs in its own places, and each reason is given only for the browser
// it was seen in, so no browser's quirk excuses a wrong tree in another.
//
// src/tree.ts and the atoms are bundled into generated/tree.js (npm run
// bundle -w probe/web), which the daemon injects over WebDriver BiDi.

import accessibilitySnapshot from "@selenium/atoms/accessibility-snapshot";
import type { AccessibilityNode } from "@selenium/atoms/accessibility-snapshot";

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** One node of the semantic tree; mirrors Node in spec/protocol.schema.json. */
export interface TreeNode {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: Bounds;
  owner?: string;
  children: TreeNode[];
}

export interface NodeFields {
  role?: string;
  name?: string;
  value?: string;
  states?: string[];
  actions?: string[];
  bounds?: Bounds;
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: TreeNode }
  | { op: "remove"; id: string }
  | { op: "change"; id: string; fields: NodeFields };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

export type ProbeMessage = { type: "tree.diff"; diff: TreeDiff };

/** What the cross-check learns about an element the browser reports. */
export interface Identified {
  /** The probe's node id for the element, or null when it has none. */
  id: string | null;
  /** A short label for messages: aria-label or text content. */
  label: string;
  /** Why the probe is known to leave the element out, if it does. */
  explained: string | null;
}

/** The keys that choose an option; mirrors ProbeChoice in spec/protocol.schema.json. */
export interface ProbeChoice {
  keys: string[];
  marks: number;
}

/** The browser whose accessibility tree the probe is compared with. */
export type Browser = "chrome" | "firefox";

/** Where a frame shows its page; mirrors ProbeFrame in spec/protocol.schema.json. */
export interface ProbeFrame {
  node: string;
  left: number;
  top: number;
  scale: number;
}

export interface TreeProbe {
  snapshot(): { version: number; root: TreeNode; frames?: ProbeFrame[] };
  /** The windows of the last snapshot's frames, in the same order. */
  windows(): (Window | null)[];
  /** The document whose tree this is. */
  doc: Document;
  /** What the probe that takes its place goes on from: a node keeps its id to itself. */
  reached(): Reached;
  hitTest(x: number, y: number): string | null;
  /**
   * Gets the `<select>` of the option with this id ready for the keys that
   * choose it, and gives those. `mark` is called as the browser says that it
   * is chosen, before the page hears of it. Null, with nothing done, if there
   * is no such option any more that a person could choose.
   */
  choose(id: string, mark?: () => void): ProbeChoice | null;
  /**
   * Ends what `choose` began, and closes the list. Says whether the browser
   * told the page of the choice, or the option was chosen before.
   */
  chosen(): boolean;
  /** The probe's ids for elements the browser's accessibility locator found. */
  identify(elements: Element[], browser: Browser): Identified[];
  /**
   * Why the probe's node is known to differ from the browser's tree:
   * `kind` "role" when the browser lacks it under its role, "name" when the
   * browser names it differently. `hidden` says whether the probe's node has
   * the hidden state, and `name` is the name it gives the node. Null when
   * there is no known reason for `browser`.
   */
  explain(
    id: string,
    role: string,
    kind: "role" | "name",
    hidden: boolean,
    browser: Browser,
    name: string,
  ): string | null;
  stop(): void;
}

/** The number the next node gets, and the version of the last tree. */
export interface Reached {
  n: number;
  version: number;
}

/** Input types Spul reports as textboxes although ARIA gives them no role. */
const TEXTLIKE_INPUTS = new Set(["date", "datetime-local", "month", "week", "time", "color"]);

/** Known reasons the probe's node differs from the browser's own tree. */
function departure(
  el: Element,
  role: string,
  kind: "role" | "name",
  hidden: boolean,
  browser: Browser,
  name: string,
): string | null {
  const t = tag(el);
  if (browser === "firefox") {
    const why = firefoxDeparture(el, role, kind, name);
    if (why) return why;
  }
  if (kind === "role") {
    if (role === "textbox" && isEditableRoot(el)) {
      return "Spul reports an editable region as a textbox; the browser calls it generic";
    }
    if (role === "textbox" && t === "input" && TEXTLIKE_INPUTS.has((el as HTMLInputElement).type)) {
      return "Spul reports date, time and colour inputs as textboxes; the browser has its own roles";
    }
    if (role === "button" && t === "summary") {
      return "the browser gives a summary its own disclosure role";
    }
    if (role === "iframe" && t === "iframe") {
      return "the browser's accessibility locator does not match iframes";
    }
    if (browser === "chrome" && TABLE_ROLES.has(role) && isLayoutTable(el.closest("table"))) {
      return "the browser treats a table without headers or a caption as a layout table";
    }
    const modal = el.ownerDocument.querySelector(":modal");
    if (hidden && modal && !contains(modal, el)) {
      return "the browser leaves content behind a modal dialog out of its tree; Spul marks it hidden";
    }
    return null;
  }
  if (role === "button" && isFileInput(el)) return "the browser names a file input itself";
  // Chromium's locator never finds a row by name, so row names go unchecked.
  if (role === "row") return "the browser does not name rows from their content";
  if (role === "figure" && el.querySelector(":scope > figcaption")) {
    return "the browser does not find a figure by its figcaption";
  }
  if ((el.getAttribute("aria-label") ?? el.textContent ?? "").includes("\u00a0")) {
    return "the atoms turn a non-breaking space into a space; the browser keeps it";
  }
  const label = el.getAttribute("aria-label");
  if (label !== null && label !== label.trim()) {
    return "the browser's locator does not match an aria-label with leading or trailing spaces";
  }
  return null;
}

/**
 * Where Firefox's own tree differs from the probe's, found by running the
 * fixtures in crates/spul-semantic against Firefox 162.
 */
function firefoxDeparture(el: Element, role: string, kind: "role" | "name", name: string): string | null {
  const t = tag(el);
  if (kind === "role") {
    if (role === "rowgroup" && ["tbody", "thead", "tfoot"].includes(t) && !el.hasAttribute("role")) {
      return "Firefox does not expose a table's row groups";
    }
    const select = el.closest("select");
    if (role === "option" && select && !select.multiple && select.size <= 1) {
      return "Firefox's locator does not reach the options of a closed select";
    }
    if (role === "textbox" && t === "input" && (el as HTMLInputElement).type === "password") {
      return "Firefox's locator does not report a password input as a textbox";
    }
    const img = el as HTMLImageElement;
    if (role === "img" && t === "img" && img.complete && img.naturalWidth === 0 && img.alt !== "") {
      return "Firefox does not expose an image that failed to load as an image";
    }
    return null;
  }
  if (role === "button" && t === "input" && (el as HTMLInputElement).type === "submit" && !el.hasAttribute("value")) {
    return 'Firefox names a submit input without a value "Submit Query"';
  }
  // Only the marker may differ: the item has a role of its own, takes its
  // name from its text, and the probe's name is that text.
  if (
    t === "li" &&
    el.hasAttribute("role") &&
    !el.hasAttribute("aria-label") &&
    !el.hasAttribute("aria-labelledby") &&
    getComputedStyle(el).display === "list-item" &&
    getComputedStyle(el).listStyleType !== "none" &&
    name === collapse(el.textContent ?? "")
  ) {
    return "Firefox puts a list item's marker in its name when the item has another role";
  }
  return null;
}

/** Known reasons Firefox has a node the probe leaves out. */
function firefoxOnly(el: Element): string | null {
  if (tag(el) === "figcaption") {
    return "Firefox gives a figcaption the caption role; ARIA gives it none";
  }
  return null;
}

const TABLE_ROLES = new Set(["table", "rowgroup", "row", "cell", "columnheader", "rowheader"]);

/** Chromium's layout-table heuristic, for the simplest case: no headers, caption or ARIA. */
function isLayoutTable(table: Element | null): boolean {
  if (!table || table.hasAttribute("role")) return false;
  return !table.querySelector("th, caption, thead, [role], [aria-label]") &&
    !table.hasAttribute("aria-label") && !table.hasAttribute("summary");
}

/** Known reasons the browser has a node the probe leaves out. */
function browserOnly(el: Element, browser: Browser): string | null {
  // A closed root's host does not hand it out. (Never read `mode` here: on
  // the browser's own shadow roots, such as a date input's, that hangs
  // Chromium's renderer.)
  const root = el.getRootNode();
  if (root instanceof ShadowRoot && root.host.shadowRoot !== root) {
    const host = root.host;
    if (tag(host) === "input" && TEXTLIKE_INPUTS.has((host as HTMLInputElement).type)) {
      return "the browser lists the parts of a date, time or colour input's own controls";
    }
    return "Spul cannot see into closed shadow roots";
  }
  if (tag(el) === "form" && !["aria-label", "aria-labelledby", "title"].some((a) => el.hasAttribute(a))) {
    return "ARIA gives a form without a name no role; the browser still calls it form";
  }
  for (let n: Node | null = el; n; n = flatParent(n)) {
    if (!isElement(n)) continue;
    if (browser === "chrome" && n.getAttribute("aria-hidden") === "true") {
      return "the browser's accessibility locator still matches aria-hidden content";
    }
    if (n === el) continue;
    const role = n.getAttribute("role")?.trim().split(/\s+/)[0];
    if (role ? PRESENTATIONAL_CHILDREN.has(role) : tag(n) === "button") {
      return "ARIA makes a button's or image's children presentational; the browser still lists them";
    }
  }
  return null;
}

/** Roles whose children ARIA makes presentational (WAI-ARIA 1.2). */
const PRESENTATIONAL_CHILDREN = new Set([
  "button", "checkbox", "img", "image", "meter", "menuitemcheckbox", "menuitemradio",
  "option", "progressbar", "radio", "scrollbar", "separator", "slider", "switch", "tab",
]);

const STATE_ORDER = [
  "hidden",
  "disabled",
  "focusable",
  "focused",
  "checked",
  "selected",
  "expanded",
  "modal",
  "readonly",
  "required",
  "invalid",
];

const PRESS = new Set([
  "button",
  "link",
  "checkbox",
  "radio",
  "switch",
  "option",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "tab",
  "treeitem",
]);
const TYPE = new Set(["textbox", "searchbox", "spinbutton"]);

function collapse(s: string): string {
  // As the atoms do, so that text pairs with their names (a non-breaking
  // space becomes a space too).
  return s.replace(/\s+/g, " ").trim();
}

function isElement(n: Node): n is Element {
  return n.nodeType === 1;
}

function isText(n: Node): n is Text {
  return n.nodeType === 3;
}

function tag(el: Element): string {
  return el.localName;
}

/**
 * Children in the flat tree: shadow roots replace light children, slots show
 * what is assigned, and a closed <details> shows only its summary.
 */
function flatChildren(n: Node): Node[] {
  if (isElement(n) && n.shadowRoot) return [...n.shadowRoot.childNodes];
  if (isElement(n) && tag(n) === "details" && !(n as HTMLDetailsElement).open) {
    const summary = [...n.children].find((c) => tag(c) === "summary");
    return summary ? [summary] : [];
  }
  if (isElement(n) && tag(n) === "slot") {
    const assigned = (n as HTMLSlotElement).assignedNodes();
    return assigned.length ? assigned : [...n.childNodes];
  }
  return [...n.childNodes];
}

/**
 * Whether a page may draw this control itself. A checkbox or radio cannot be
 * styled much, so a page draws its own and lays the real one over it, fully
 * transparent, to take the clicks.
 */
function mayBeDrawnByPage(el: Element): el is HTMLInputElement {
  return tag(el) === "input" && /^(checkbox|radio)$/.test((el as HTMLInputElement).type);
}

/** How much larger than the real control, either way, the one a page draws can be. */
const DRAWN_SCALE = 2;

const CLEAR = /^transparent$|^rgba\(.*, 0\)$|\/ 0\)$/;

/** Whether a style paints any of its box, if only a thin outline. */
function drawsAnything(st: CSSStyleDeclaration): boolean {
  if (!CLEAR.test(st.backgroundColor) || st.backgroundImage !== "none" || st.boxShadow !== "none") return true;
  return (["Top", "Right", "Bottom", "Left"] as const).some(
    (side) => parseFloat(st[`border${side}Width`]) > 0 && !CLEAR.test(st[`border${side}Color`]),
  );
}

/** The parent in the flat tree. */
function flatParent(n: Node): Node | null {
  const slot = (n as Element | Text).assignedSlot;
  if (slot) return slot;
  const p = n.parentNode;
  if (p && p.nodeType === 11) return (p as ShadowRoot).host;
  return p;
}

function contains(outer: Node, inner: Node | null): boolean {
  for (let n = inner; n; n = flatParent(n)) if (n === outer) return true;
  return false;
}

function isEditableRoot(el: Element): boolean {
  const h = el as HTMLElement;
  return h.isContentEditable === true && !(h.parentElement?.isContentEditable ?? false);
}

/** Roles of wrappers that carry no meaning of their own. */
const PLAIN = new Set(["generic", "none", "presentation"]);

/** Elements whose content is never rendered, whatever the snapshot says. */
function unrendered(el: Element): boolean {
  if (["head", "script", "style", "template", "noscript", "title"].includes(tag(el))) return true;
  if (el.getAttribute("aria-hidden") === "true" || el.hasAttribute("inert")) return true;
  const style = getComputedStyle(el);
  return style.display === "none" || style.contentVisibility === "hidden";
}

function isFileInput(el: Element): boolean {
  return tag(el) === "input" && (el as HTMLInputElement).type === "file";
}

function isFrame(el: Element): el is HTMLIFrameElement {
  return tag(el) === "iframe" || tag(el) === "frame";
}

/** Where a frame shows its page: inside its border and padding. */
function placeOf(el: HTMLIFrameElement): Omit<ProbeFrame, "node"> {
  const box = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  // offsetWidth is rounded.
  const scale = Math.abs(box.width - el.offsetWidth) < 1 ? 1 : box.width / el.offsetWidth || 1;
  return {
    left: box.left + (el.clientLeft + parseFloat(style.paddingLeft)) * scale,
    top: box.top + (el.clientTop + parseFloat(style.paddingTop)) * scale,
    scale,
  };
}

function deepActive(doc: Document): Element | null {
  let a = doc.activeElement;
  while (a?.shadowRoot?.activeElement) a = a.shadowRoot.activeElement;
  return a;
}

/** The states Spul reports: the snapshot's ARIA states plus its own. */
function statesOf(
  el: Element,
  role: string,
  aria: AccessibilityNode["states"],
  hidden: boolean,
  focused: Element | null,
): string[] {
  const s = new Set<string>();
  if (hidden) s.add("hidden");
  const disabled = aria["disabled"] === true || el.matches(":disabled");
  if (disabled) s.add("disabled");
  const h = el as HTMLElement;
  if (!disabled && (h.tabIndex >= 0 || el.hasAttribute("tabindex") || isEditableRoot(el))) s.add("focusable");
  if (el === focused || aria["focused"] === true) s.add("focused");
  if (aria["checked"] === true) s.add("checked");
  if (aria["selected"] === true) s.add("selected");
  if (aria["expanded"] === true) s.add("expanded");
  const ariaTrue = (attr: string) => el.getAttribute(attr) === "true";
  if ((role === "dialog" || role === "alertdialog") && (el.matches(":modal") || ariaTrue("aria-modal"))) {
    s.add("modal");
  }
  const t = tag(el);
  if (((t === "input" || t === "textarea") && (el as HTMLInputElement).readOnly) || ariaTrue("aria-readonly")) {
    s.add("readonly");
  }
  if ((el as HTMLInputElement).required === true || ariaTrue("aria-required")) s.add("required");
  if (ariaTrue("aria-invalid") || matchesSafe(el, ":user-invalid")) s.add("invalid");
  return STATE_ORDER.filter((x) => s.has(x));
}

function matchesSafe(el: Element, selector: string): boolean {
  try {
    return el.matches(selector);
  } catch {
    return false;
  }
}

function actionsOf(el: Element, role: string): string[] {
  if (role === "combobox") return tag(el) === "select" ? ["press"] : ["type"];
  if (PRESS.has(role)) return ["press"];
  if (TYPE.has(role)) return ["type"];
  return [];
}

/**
 * The viewport without its scrollbars, where the page can be seen and hit.
 * The scrolling element's client size is that viewport in quirks mode too,
 * where the root element's is the whole document. With no scrolling element
 * (quirks mode, html and body both scroll) the root element's box is not the
 * viewport either, so the window's size stands in.
 */
function viewportSize(doc: Document): { width: number; height: number } {
  const win = doc.defaultView!;
  const root = doc.scrollingElement ?? (doc.compatMode === "CSS1Compat" ? doc.documentElement : null);
  return { width: root?.clientWidth || win.innerWidth, height: root?.clientHeight || win.innerHeight };
}

type Edges = { left: number; top: number; right: number; bottom: number };

const EVERYWHERE: Edges = { left: -Infinity, top: -Infinity, right: Infinity, bottom: Infinity };

/** Where in a box the visibility check hit-tests: centre first, then inset corners. */
const SAMPLES: [number, number][] = [
  [0.5, 0.5],
  [0.25, 0.25],
  [0.75, 0.25],
  [0.25, 0.75],
  [0.75, 0.75],
];

function union(boxes: DOMRect[]): DOMRect {
  const left = Math.min(...boxes.map((b) => b.left));
  const top = Math.min(...boxes.map((b) => b.top));
  const right = Math.max(...boxes.map((b) => b.right));
  const bottom = Math.max(...boxes.map((b) => b.bottom));
  return new DOMRect(left, top, right - left, bottom - top);
}

function boundsOf(r: DOMRect): Bounds {
  return { x: r.x, y: r.y, width: r.width, height: r.height };
}

/**
 * What the page says after one text, up to the end of a later one beside it,
 * or nothing when an element, another slot or a line the page keeps comes
 * between. Comments do not count: a server writes them between the values of
 * a sentence, so that a framework can find each again.
 */
function textAfter(from: Text, to: Text): string | undefined {
  let said = "";
  for (let n = from.nextSibling; n; n = n.nextSibling) {
    if (isText(n)) {
      if (n.assignedSlot !== from.assignedSlot) return;
      said += n.data;
    } else if (n.nodeType !== 8) return;
    if (n === to) break;
  }
  const newline = /\n\s*$/.test(from.data) || /^\s*\n/.test(said);
  const keepsLines = newline && /^(pre|break)/.test(getComputedStyle(flatParent(from) as Element).whiteSpace);
  return keepsLines ? undefined : said;
}

/** The deepest element at a point, looking into open shadow roots. */
function deepElementFromPoint(doc: Document, x: number, y: number): Element | null {
  let e = doc.elementFromPoint(x, y);
  while (e?.shadowRoot) {
    const inner = e.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === e) break;
    e = inner;
  }
  return e;
}

const DRAWN = new Set([
  "img", "video", "canvas", "iframe", "embed", "object", "input", "textarea", "select", "progress", "meter",
]);

/**
 * What an element paints of its own over what is behind it, text aside, as
 * that leaves what is behind it readable: nothing, its `box` alone, so only
 * where its client rects are, or `all`, for what may lie outside them or
 * cannot be told. Hit-tests report a `::before` or `::after` as the element
 * and nothing says where its box is, so one that paints counts as `all`.
 */
type Paint = "nothing" | "box" | "all";

function paintOf(el: Element): Paint {
  const t = tag(el);
  if (DRAWN.has(t) || el instanceof el.ownerDocument.defaultView!.SVGElement) return "all";
  // A custom element may paint in a closed shadow root.
  if (t.includes("-") && !el.shadowRoot) return "all";
  for (const pseudo of ["::before", "::after"]) {
    const st = getComputedStyle(el, pseudo);
    if (st.content === "none" || st.content === "normal" || st.opacity === "0") continue;
    if (st.content.includes("url(") || drawsBox(st)) return "all";
  }
  return drawsBox(getComputedStyle(el)) ? "box" : "nothing";
}

function drawsBox(st: CSSStyleDeclaration): boolean {
  // Computed colours are rgb(r, g, b), rgba(r, g, b, a) or color(... / a).
  const clear = /^rgba\(.*, 0\)$|\/ 0\)$/.test(st.backgroundColor);
  if (!clear || st.backgroundImage !== "none" || (st.backdropFilter ?? "none") !== "none") return true;
  if (st.boxShadow.includes("inset")) return true;
  // A thin border is a card's outline; a thick one can fill the box.
  return [st.borderTopWidth, st.borderRightWidth, st.borderBottomWidth, st.borderLeftWidth].some((w) => parseFloat(w) > 4);
}

class Builder {
  private ids: WeakMap<Node, string>;
  private next: { n: number };
  private doc: Document;
  private focused: Element | null;
  private opacity = new Map<Element, boolean>();
  private paint = new Map<Element, Paint>();
  /** Elements that are nodes of the snapshot; text under any other element belongs to its nearest one. */
  private nodes = new Set<Element>();
  emitted = new Map<Node, string>();
  shadowRoots: ShadowRoot[] = [];
  /** The frames of the tree, in document order. */
  frames: HTMLIFrameElement[] = [];

  constructor(doc: Document, ids: WeakMap<Node, string>, next: { n: number }) {
    this.doc = doc;
    this.ids = ids;
    this.next = next;
    this.focused = deepActive(doc);
  }

  private id(n: Node): string {
    let id = this.ids.get(n);
    if (!id) {
      id = `n${this.next.n++}`;
      this.ids.set(n, id);
    }
    return id;
  }

  build(): TreeNode {
    const win = this.doc.defaultView!;
    const root: TreeNode = {
      id: "n0",
      role: "document",
      name: collapse(this.doc.title),
      states: [],
      actions: [],
      bounds: { x: 0, y: 0, ...viewportSize(this.doc) },
      owner: "page",
      children: [],
    };
    this.ids.set(this.doc, "n0");
    this.emitted.set(this.doc, "n0");
    const html = this.doc.documentElement;
    if (!html) return root;
    this.findShadowRoots(html);
    // Every rendered element, so Spul can keep unnamed controls the default
    // snapshot would prune; Spul prunes plain unnamed wrappers itself.
    const snapshot = accessibilitySnapshot(this.doc, { interestingOnly: false });
    this.collect(snapshot);
    root.children = this.children(snapshot, html, "n0", new Map());
    return root;
  }

  /** Every open shadow root, so the probe can watch them for changes. */
  private findShadowRoots(el: Element): void {
    if (el.shadowRoot) {
      this.shadowRoots.push(el.shadowRoot);
      for (const c of el.shadowRoot.children) this.findShadowRoots(c);
    }
    for (const c of el.children) this.findShadowRoots(c);
  }

  private collect(n: AccessibilityNode): void {
    if (n.element) this.nodes.add(n.element);
    n.children.forEach((c) => this.collect(c));
  }

  /**
   * The rendered text nodes an element holds in the flat tree, stopping at
   * elements that are nodes of their own and skipping what is not rendered.
   * These are the candidates for the snapshot's text leaves under it.
   */
  private texts(el: Element, out: Text[] = []): Text[] {
    for (const c of flatChildren(el)) {
      if (isText(c)) {
        if (collapse(c.data) && this.renderedText(c)) out.push(c);
      } else if (isElement(c) && !this.nodes.has(c) && !unrendered(c)) {
        this.texts(c, out);
      }
    }
    return out;
  }

  private renderedText(t: Text): boolean {
    const parent = t.parentElement;
    if (parent && getComputedStyle(parent).visibility !== "visible") return false;
    const range = this.doc.createRange();
    range.selectNodeContents(t);
    return range.getClientRects().length > 0;
  }

  /**
   * The tree nodes for a snapshot node's children. A plain unnamed wrapper
   * gives way to its own children, and texts side by side become one: a
   * framework keeps a text node for each value in a sentence. `fallbacks`
   * counts text leaves with no text node of their own per parent, to give
   * them ids that do not shift when a sibling comes or goes.
   */
  private children(
    n: AccessibilityNode,
    el: Element,
    parentId: string,
    fallbacks: Map<string, number>,
  ): TreeNode[] {
    const candidates = this.texts(el);
    const out: TreeNode[] = [];
    const rest = [...n.children];
    for (let c = rest.shift(); c; c = rest.shift()) {
      if (c.element) {
        const own = this.element(c, c.element);
        if (own) out.push(own);
        else out.push(...this.children(c, c.element, parentId, fallbacks));
        continue;
      }
      // A text leaf: pair it with the next text node that says the same.
      const at = candidates.findIndex((t) => collapse(t.data) === c.name);
      const text = at >= 0 ? candidates.splice(0, at + 1)[at] : undefined;
      const key = `${parentId}.t.${c.name}`;
      const k = fallbacks.get(key) ?? 0;
      if (!text) fallbacks.set(key, k + 1);
      let said = text?.data ?? c.name;
      let end = text;
      while (end) {
        const next = candidates[0];
        const more = next && textAfter(end, next);
        if (!more || rest[0]?.element || rest[0]?.name !== collapse(next.data)) break;
        said += more;
        end = next;
        candidates.shift();
        rest.shift();
      }
      out.push(this.text(collapse(said), text, end, el, `${key}.${k}`));
    }
    return out;
  }

  /** The tree node for an element, or null for a plain unnamed wrapper. */
  private element(n: AccessibilityNode, el: Element): TreeNode | null {
    let role = n.role;
    let value = n.value;
    let leaf = false;
    if (isFileInput(el)) {
      role = "button";
    } else if (isFrame(el)) {
      // What it shows needs a node to be in.
      if (PLAIN.has(role)) role = "iframe";
      this.frames.push(el);
      leaf = true;
    } else if (PLAIN.has(role)) {
      if (isEditableRoot(el)) {
        role = "textbox";
        value = collapse((el as HTMLElement).innerText);
        leaf = true;
      } else if (tag(el) === "input") {
        // Date, time and colour inputs have no ARIA role; Spul treats them
        // as text fields holding their value.
        role = "textbox";
        value = (el as HTMLInputElement).value;
        leaf = true;
      } else if (!n.name) {
        return null;
      }
    }
    // display: contents has no box of its own; use the box of what it holds.
    let boxes: DOMRect[];
    if (getComputedStyle(el).display === "contents") {
      const range = this.doc.createRange();
      range.selectNodeContents(el);
      boxes = [...range.getClientRects()];
    } else {
      boxes = [...el.getClientRects()];
    }
    const r = boxes.length ? union(boxes) : el.getBoundingClientRect();
    const node: TreeNode = {
      id: this.id(el),
      role,
      name: n.name,
      states: statesOf(el, role, n.states, this.hiddenAt(el, boxes, [el]), this.focused),
      actions: actionsOf(el, role),
      bounds: boundsOf(r),
      children: [],
    };
    if (value !== undefined) node.value = value;
    this.emitted.set(el, node.id);
    if (!leaf) node.children = this.children(n, el, node.id, new Map());
    return node;
  }

  /** The tree node for the text from `t` to `end`, which are side by side. */
  private text(
    name: string,
    t: Text | undefined,
    end: Text | undefined,
    holder: Element,
    fallbackId: string,
  ): TreeNode {
    let boxes: DOMRect[] = [];
    let r: DOMRect;
    let hidden = false;
    if (t && end) {
      const range = this.doc.createRange();
      range.setStart(t, 0);
      range.setEnd(end, end.length);
      boxes = [...range.getClientRects()];
      r = range.getBoundingClientRect();
      const parent = flatParent(t);
      const owner = parent && isElement(parent) ? parent : holder;
      // The hit-test lands on the light-DOM parent even when the text is slotted.
      const self = t.parentElement && t.parentElement !== owner ? [owner, t.parentElement] : [owner];
      hidden = this.hiddenAt(owner, boxes, self);
    } else {
      // Text the snapshot moved here (aria-owns) with no text node under
      // this holder: report it where, and as visible as, its holder is.
      const boxes = [...holder.getClientRects()];
      r = holder.getBoundingClientRect();
      hidden = this.hiddenAt(holder, boxes, [holder]);
    }
    const node: TreeNode = {
      id: t ? this.id(t) : fallbackId,
      role: "text",
      name,
      states: hidden ? ["hidden"] : [],
      actions: [],
      bounds: boundsOf(r),
      children: [],
    };
    if (t) this.emitted.set(t, node.id);
    return node;
  }

  /** Whether a flat-tree ancestor of the element is fully transparent. */
  private inTransparent(el: Element): boolean {
    const parent = flatParent(el);
    return parent !== null && isElement(parent) && this.transparent(parent);
  }

  /** Whether the element or a flat-tree ancestor is fully transparent. */
  private transparent(el: Element | null): boolean {
    if (!el) return false;
    const cached = this.opacity.get(el);
    if (cached !== undefined) return cached;
    const t = parseFloat(getComputedStyle(el).opacity) === 0 || this.inTransparent(el);
    this.opacity.set(el, t);
    return t;
  }

  /**
   * What a page draws in place of a transparent control at `r`: something
   * beside it of about its size and in the same place, or an element beside
   * or around it that draws such a thing in its `::before` or `::after`.
   */
  private drawnFor(el: HTMLInputElement, r: DOMRect): Element | undefined {
    const parent = el.parentElement;
    if (!parent) return undefined;
    const fits = (width: number, height: number) =>
      width > 0 && height > 0 && width <= r.width * DRAWN_SCALE && height <= r.height * DRAWN_SCALE;
    return [parent, ...parent.querySelectorAll("*")].find((e) => {
      if (e === el || this.transparent(e)) return false;
      const st = getComputedStyle(e);
      if (st.visibility !== "visible") return false;
      const box = e.getBoundingClientRect();
      const there = box.left < r.right && box.right > r.left && box.top < r.bottom && box.bottom > r.top;
      if (e !== parent && there && fits(box.width, box.height) && (/^(svg|img)$/.test(tag(e)) || drawsAnything(st))) {
        return true;
      }
      return ["::before", "::after"].some((pseudo) => {
        const drawn = getComputedStyle(e, pseudo);
        if (drawn.content === "none" || drawn.content === "normal" || drawn.opacity === "0") return false;
        return fits(parseFloat(drawn.width), parseFloat(drawn.height)) && drawsAnything(drawn);
      });
    });
  }

  /**
   * Rendered but not really visible: zero size, transparent, inert, placed
   * off the page, clipped away by an overflow container, or covered at every
   * sample point by something that paints. `boxes` are the element's client rects (several when
   * inline content wraps); `self` is what a hit-test must land in.
   */
  private hiddenAt(el: Element, boxes: DOMRect[], self: Node[]): boolean {
    const sized = boxes.filter((b) => b.width > 0 && b.height > 0);
    if (sized.length === 0) return true;
    if (this.transparent(el)) {
      // What a person sees of such a control is the one drawn in its place.
      const drawn = mayBeDrawnByPage(el) && !this.inTransparent(el) && this.drawnFor(el, union(sized));
      return !drawn || this.hiddenAt(drawn, [...drawn.getClientRects()], [drawn, el]);
    }
    if (el.closest("[inert]")) return true;
    const win = this.doc.defaultView!;
    const r = union(sized);
    if (r.right + win.scrollX <= 0 || r.bottom + win.scrollY <= 0) return true;
    if (this.clipped(el, r)) return true;
    if (getComputedStyle(el).pointerEvents === "none") return false;
    // A point on a scrollbar hits no element, so it says nothing about
    // what covers the box: sample only inside the viewport proper.
    const { width, height } = viewportSize(this.doc);
    let inView = false;
    for (const b of sized) {
      for (const [fx, fy] of SAMPLES) {
        const x = b.x + b.width * fx;
        const y = b.y + b.height * fy;
        if (x < 0 || y < 0 || x >= width || y >= height) continue;
        inView = true;
        if (this.seenAt(x, y, self)) return false;
      }
    }
    // Out of the viewport entirely: scrolling can bring it into view.
    if (!inView) return false;
    // Where an edge cuts the box, the points above can all be past it, or so
    // close that the browser rounds them to past it: look at the part that
    // shows. Less than a pixel, such as the next slide's where widths are
    // fractions, is not seen.
    const seen = this.uncut(el, { left: 0, top: 0, right: width, bottom: height });
    for (const b of sized) {
      const left = Math.max(b.left, seen.left);
      const top = Math.max(b.top, seen.top);
      const w = Math.min(b.right, seen.right) - left;
      const h = Math.min(b.bottom, seen.bottom) - top;
      if (w < 1 || h < 1 || (w === b.width && h === b.height)) continue;
      if (SAMPLES.some(([fx, fy]) => this.seenAt(left + w * fx, top + h * fy, self))) return false;
    }
    return true;
  }

  /** Whether `self` is what can be seen at a point of the viewport. */
  private seenAt(x: number, y: number, self: Node[]): boolean {
    const hit = deepElementFromPoint(this.doc, x, y);
    if (self.some((s) => contains(s, hit))) return true;
    // Most often the top layer paints, and looking no further is cheap.
    if (!hit || this.paintsAt(hit, x, y)) return false;
    return this.showsThrough(this.doc.elementsFromPoint(x, y), x, y, self) === true;
  }

  /**
   * Whether `self` can be seen at a point through what lies over it there,
   * such as a link stretched over its card, or an empty layer that catches
   * clicks. Undefined when `there`, topmost first, has nothing that settles it.
   */
  private showsThrough(there: Element[], x: number, y: number, self: Node[], within: ShadowRoot[] = []): boolean | undefined {
    // What each shadow root has at the point and has not been looked at.
    const inside = new Map<ShadowRoot, Element[]>();
    for (const [i, e] of there.entries()) {
      const shadow = e.shadowRoot;
      if (shadow && !within.includes(shadow)) {
        let left = inside.get(shadow);
        if (!left) inside.set(shadow, (left = shadow.elementsFromPoint(x, y)));
        // No standard says what a shadow root's list has (w3c/csswg-drafts
        // issue 556). In Chrome it is all there is at the point, what is
        // slotted and what is around the host too. In Firefox it is what is in
        // the root alone, and the host stands in the outer list for each run
        // of that between what is slotted. How long a run is cannot be told:
        // each is taken to be one element and the last the rest, since what a
        // card draws most often lies under what is slotted in it.
        const more = left.every((l) => l.getRootNode() === shadow) && there.includes(e, i + 1);
        const run = left.splice(0, more ? 1 : left.length);
        const inner = this.showsThrough(run, x, y, self, [...within, shadow]);
        if (inner !== undefined) return inner;
        // The host's own box is under all of them.
        if (more) continue;
      }
      if (self.some((s) => contains(s, e))) return true;
      if (this.paintsAt(e, x, y)) return false;
    }
    return undefined;
  }

  private paintsAt(el: Element, x: number, y: number): boolean {
    if (this.transparent(el)) return false;
    let paint = this.paint.get(el);
    if (paint === undefined) this.paint.set(el, (paint = paintOf(el)));
    if (paint !== "box") return paint === "all";
    return [...el.getClientRects()].some((b) => x >= b.left && x < b.right && y >= b.top && y < b.bottom);
  }

  /** Whether an overflow-clipping ancestor cuts the box away entirely. */
  private clipped(el: Element, r: DOMRect): boolean {
    const { left, top, right, bottom } = this.uncut(el, EVERYWHERE);
    return r.right <= left || r.left >= right || r.bottom <= top || r.top >= bottom;
  }

  /** What of `area` the overflow-clipping ancestors of an element leave. */
  private uncut(el: Element, area: Edges): Edges {
    let { left, top, right, bottom } = area;
    const scroller = this.doc.scrollingElement;
    for (let p = flatParent(el); p && isElement(p); p = flatParent(p)) {
      if (p === scroller || p === this.doc.body) continue;
      const st = getComputedStyle(p);
      if (st.overflowX === "visible" && st.overflowY === "visible") continue;
      const c = p.getBoundingClientRect();
      if (st.overflowX !== "visible") {
        left = Math.max(left, c.left);
        right = Math.min(right, c.right);
      }
      if (st.overflowY !== "visible") {
        top = Math.max(top, c.top);
        bottom = Math.min(bottom, c.bottom);
      }
    }
    return { left, top, right, bottom };
  }
}

/** Whether a person could choose `option` in `select`. */
function canChoose(option: HTMLOptionElement, select: HTMLSelectElement): boolean {
  const win = select.ownerDocument.defaultView!;
  const listed = (el: Element | null) => !el || win.getComputedStyle(el).display !== "none";
  return !select.matches(":disabled") && !option.matches(":disabled") && listed(option) && listed(option.closest("optgroup"));
}

const KEYS = { down: "\uE015", up: "\uE013", right: "\uE014", enter: "\uE007", home: "\uE011", end: "\uE010" };

/** An option on its way to being chosen. */
interface Begun {
  select: HTMLSelectElement;
  option: HTMLOptionElement;
  index: number;
  /** What was selected before. */
  before: number;
  done: boolean;
  /** Whether the list is shut, and one key goes on to the option from where `#stand` puts the `<select>`. */
  shut: boolean;
  mark: (() => void) | undefined;
}

/**
 * Choosing in the list that the browser draws for a `<select>`, with keys that
 * the daemon presses, so that the page hears the browser's own events.
 *
 * A click has opened the list. In Chrome the keys then go to it: arrows up to
 * the option, and Enter. In Firefox, and in Chrome on a Mac, where the system
 * draws the list, no key of WebDriver's reaches the open list. It is shut
 * there, and one key goes on to the option from right before it. The
 * `<select>` stands there only once the page has heard of that key, and a
 * script's change of what is selected tells the page nothing.
 */
class Choices {
  readonly #win: Window & typeof globalThis;
  readonly #firefox: boolean;
  readonly #mac: boolean;
  #begun: Begun | undefined;
  /** Whether the page is not to hear that the focus goes and comes back. */
  #unheard = false;

  constructor(win: Window & typeof globalThis) {
    this.#win = win;
    this.#firefox = "mozInnerScreenX" in win;
    this.#mac = win.navigator.platform.startsWith("Mac");
    // Before any listener of the page's.
    for (const type of ["blur", "focusout", "focus", "focusin"]) {
      win.addEventListener(type, (e) => this.#unheard && e.stopImmediatePropagation(), true);
    }
    win.addEventListener("input", (e) => {
      const begun = this.#begun;
      if (!e.isTrusted || !begun || begun.done || e.composedPath()[0] !== begun.select) return;
      if (begun.select.selectedOptions[0] !== begun.option) return;
      begun.done = true;
      begun.mark?.();
    }, true);
    // After what the page does with the key, which can fill the list again.
    win.addEventListener("keydown", (e) => {
      // From anywhere else the key would choose another option.
      if (e.isTrusted && e.composedPath()[0] === this.#begun?.select && !this.#stand()) e.preventDefault();
    });
  }

  begin(select: HTMLSelectElement, option: HTMLOptionElement, mark?: () => void): ProbeChoice {
    const already = option.selected;
    // The page can style the list too, and then hears the keys that go to it.
    const drawn = this.#win.getComputedStyle(select, "::picker(select)").getPropertyValue("appearance") === "base-select";
    const shut = !isOpen(select) || (!drawn && (this.#firefox || this.#mac));
    this.#begun = { select, option, index: option.index, before: select.selectedIndex, done: already, shut, mark };
    if (!shut) {
      const keys = [...(already ? [] : keysTo(select, option)), KEYS.enter];
      return { keys, marks: (drawn ? keys.length : 0) + (already ? 0 : 1) };
    }
    this.#shut(select);
    if (already) return { keys: [], marks: 0 };
    // In case the page lets the key go no further.
    select.addEventListener("keydown", () => this.#stand(), { once: true });
    return { keys: [this.#keyOn(option)], marks: 2 };
  }

  end(): boolean {
    const begun = this.#begun;
    if (!begun) return false;
    this.#begun = undefined;
    const { select, before, done } = begun;
    if (isOpen(select)) this.#shut(select);
    // The key did nothing: it is as it was.
    if (begun.shut && !done && select.selectedIndex === this.#standFor(begun)) select.selectedIndex = before;
    return done;
  }

  /**
   * The key that goes on to `option` with the list shut. Up and down open the
   * list on a Mac. In Chrome no arrow does anything else there, but a letter
   * goes on to the next option that starts with it.
   */
  #keyOn(option: HTMLOptionElement): string {
    if (this.#firefox) return KEYS.right;
    if (!this.#mac) return KEYS.down;
    const [first] = option.label.trim();
    // End does nothing there: an option with no name cannot be chosen.
    return first ?? KEYS.end;
  }

  /** Where that key goes on to `option` from. A letter goes from the last option on to the first. */
  #standFor({ select, index }: Begun): number {
    return index === 0 && this.#mac && !this.#firefox ? select.length - 1 : index - 1;
  }

  /** Has the `<select>` stand there. Says no if the option is not there any more. */
  #stand(): boolean {
    const begun = this.#begun;
    if (!begun?.shut || begun.done) return true;
    const { select, option, index } = begun;
    // The page can have filled the list again with the same.
    const now = select.options[index];
    if (now?.label !== option.label || !canChoose(now, select)) return false;
    begun.option = now;
    select.selectedIndex = this.#standFor(begun);
    return true;
  }

  /** Shuts the list, with the focus on the `<select>`. If it was there, the page hears nothing. */
  #shut(select: HTMLSelectElement): void {
    this.#unheard = (select.getRootNode() as Document | ShadowRoot).activeElement === select;
    try {
      if (this.#unheard) select.blur();
      select.focus({ preventScroll: true });
    } finally {
      this.#unheard = false;
    }
  }
}

/** The fewest keys that go to `option` in the open list of `select`. */
function keysTo(select: HTMLSelectElement, option: HTMLOptionElement): string[] {
  const others = [...select.options].filter((other) => canChoose(other, select));
  const to = others.indexOf(option);
  const last = others.length - 1;
  const ways = [
    [KEYS.home, ...Array<string>(to).fill(KEYS.down)],
    [KEYS.end, ...Array<string>(last - to).fill(KEYS.up)],
  ];
  // From one that cannot be chosen, browsers do not agree on where the list starts.
  const from = others.indexOf(select.options[select.selectedIndex]!);
  if (from >= 0) ways.unshift(Array<string>(Math.abs(to - from)).fill(to < from ? KEYS.up : KEYS.down));
  return ways.reduce((best, way) => (way.length < best.length ? way : best));
}

/** Whether the list of `select` is open. Browsers that cannot tell say no. */
function isOpen(select: HTMLSelectElement): boolean {
  try {
    return select.matches(":open");
  } catch {
    return false;
  }
}

/**
 * Starts the tree probe on a document: builds the tree (version 1), watches
 * for changes, and sends a versioned diff whenever what a user can perceive
 * changes. With no `send` it watches nothing, and builds the tree when it is
 * asked for it. `from` is where the probe of the window's last document got to.
 */
export function createTreeProbe(doc: Document, send?: (m: ProbeMessage) => void, from?: Reached): TreeProbe {
  const win = doc.defaultView!;
  const ids = new WeakMap<Node, string>();
  const counter = { n: from?.n ?? 1 };
  const observed = new WeakSet<Node>();
  const observer = new win.MutationObserver(schedule);
  const options: MutationObserverInit = { subtree: true, childList: true, attributes: true, characterData: true };

  let emitted = new Map<Node, string>();
  let byId = new Map<string, Node>();
  let frames: HTMLIFrameElement[] = [];
  let version = (from?.version ?? 0) + 1;
  let current = build();
  let pending: number | undefined;

  function build(): TreeNode {
    const b = new Builder(doc, ids, counter);
    const root = b.build();
    emitted = b.emitted;
    frames = b.frames;
    byId = new Map([...emitted].map(([n, id]) => [id, n]));
    for (const sr of send ? b.shadowRoots : []) {
      if (!observed.has(sr)) {
        observed.add(sr);
        observer.observe(sr, options);
        // Scroll does not cross shadow boundaries, so listen in each root.
        sr.addEventListener("scroll", schedule, true);
      }
    }
    return root;
  }

  function flush(): void {
    if (pending !== undefined) {
      win.clearTimeout(pending);
      pending = undefined;
    }
    const next = build();
    const diff = diffTrees(version, version + 1, current, next);
    current = next;
    if (diff.ops.length) {
      version += 1;
      send?.({ type: "tree.diff", diff });
    }
  }

  function schedule(): void {
    if (pending === undefined) pending = win.setTimeout(flush, 0);
  }

  const choices = new Choices(win);
  if (send) observer.observe(doc, options);
  // Changes that mutate nothing in the DOM. Property writes from script
  // (input.value = ...) and late custom-element upgrades raise no event at
  // all; snapshot() and hitTest() always rebuild, so they still see them.
  const docEvents = [
    "input",
    "change",
    "focusin",
    "focusout",
    "scroll",
    "toggle",
    "pointerover",
    "pointerout",
    "transitionstart",
    "transitionend",
    "animationstart",
    "animationend",
    "load",
  ];
  if (send) {
    for (const e of docEvents) doc.addEventListener(e, schedule, true);
    win.addEventListener("resize", schedule);
    doc.fonts?.addEventListener("loadingdone", schedule);
  }

  return {
    identify(elements, browser) {
      return elements.map((el) => ({
        id: emitted.get(el) ?? null,
        label: collapse(el.getAttribute("aria-label") ?? el.textContent ?? "").slice(0, 80),
        explained: emitted.has(el)
          ? null
          : (browser === "firefox" ? firefoxOnly(el) : null) ?? browserOnly(el, browser),
      }));
    },
    explain(id, role, kind, hidden, browser, name) {
      const n = byId.get(id);
      return n && isElement(n) ? departure(n, role, kind, hidden, browser, name) : null;
    },
    snapshot() {
      flush();
      const root = structuredClone(current);
      if (frames.length === 0) return { version, root };
      return { version, root, frames: frames.map((el) => ({ node: emitted.get(el)!, ...placeOf(el) })) };
    },
    windows: () => frames.map((el) => el.contentWindow),
    doc,
    reached: () => ({ n: counter.n, version }),
    hitTest(x, y) {
      flush();
      let n: Node | null = deepElementFromPoint(doc, x, y);
      if (!n) return null;
      for (; n; n = flatParent(n)) {
        const id = emitted.get(n);
        if (id) return id;
      }
      return current.id;
    },
    choose(id, mark) {
      const option = byId.get(id) as HTMLOptionElement | undefined;
      if (!option?.isConnected || !isElement(option) || tag(option) !== "option") return null;
      const select = option.closest("select");
      if (!select || !canChoose(option, select)) return null;
      return choices.begin(select, option, mark);
    },
    chosen: () => choices.end(),
    stop() {
      observer.disconnect();
      for (const e of docEvents) doc.removeEventListener(e, schedule, true);
      win.removeEventListener("resize", schedule);
      doc.fonts?.removeEventListener("loadingdone", schedule);
      if (pending !== undefined) win.clearTimeout(pending);
    },
  };
}

// ---------------------------------------------------------------------------
// Diffing: the same rules as crates/spul-semantic/src/diff.rs.

function walk(n: TreeNode, out: TreeNode[] = []): TreeNode[] {
  out.push(n);
  for (const c of n.children) walk(c, out);
  return out;
}

function uniqueIds(root: TreeNode): Set<string> {
  const ids = new Set<string>();
  for (const n of walk(root)) {
    if (ids.has(n.id)) throw new Error(`node id ${n.id} appears more than once in the tree`);
    ids.add(n.id);
  }
  return ids;
}

function parents(root: TreeNode): Map<string, string | null> {
  const out = new Map<string, string | null>();
  const go = (n: TreeNode, p: string | null) => {
    out.set(n.id, p);
    for (const c of n.children) go(c, n.id);
  };
  go(root, null);
  return out;
}

function sameBounds(a: Bounds, b: Bounds): boolean {
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

function sameList(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

/** The indices of one longest strictly increasing subsequence of xs. */
function longestIncreasing(xs: number[]): Set<number> {
  const tails: number[] = [];
  const prev: (number | undefined)[] = [];
  xs.forEach((x, i) => {
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (xs[tails[mid]!]! < x) lo = mid + 1;
      else hi = mid;
    }
    prev[i] = lo > 0 ? tails[lo - 1] : undefined;
    tails[lo] = i;
  });
  const keep = new Set<number>();
  for (let at = tails.at(-1); at !== undefined; at = prev[at]) keep.add(at);
  return keep;
}

function changed(o: TreeNode, n: TreeNode): NodeFields | undefined {
  const f: NodeFields = {};
  if (o.role !== n.role) f.role = n.role;
  if (o.name !== n.name) f.name = n.name;
  if (o.value !== n.value && n.value !== undefined) f.value = n.value;
  if (!sameList(o.states, n.states)) f.states = [...n.states];
  if (!sameList(o.actions, n.actions)) f.actions = [...n.actions];
  if (!sameBounds(o.bounds, n.bounds)) f.bounds = { ...n.bounds };
  return Object.keys(f).length ? f : undefined;
}

/**
 * The ops that turn `old` into `next`. Removes come first, then adds and
 * changes in document order of `next`, each add at its final index. Nodes
 * that changed parent, fell out of the longest run of siblings still in
 * order, lost their value or changed owner are removed and added again.
 */
export function diffTrees(from: number, to: number, old: TreeNode, next: TreeNode): TreeDiff {
  if (old.id !== next.id) throw new Error(`cannot diff trees with different roots (${old.id} and ${next.id})`);
  uniqueIds(old);
  uniqueIds(next);
  const oldParents = parents(old);
  const newParents = parents(next);
  const oldNodes = new Map(walk(old).map((n) => [n.id, n]));

  const replaced = new Set<string>();
  const mark = (n: TreeNode) => {
    const o = oldNodes.get(n.id);
    if (o) {
      if (
        (o.value !== undefined && n.value === undefined) ||
        o.owner !== n.owner ||
        oldParents.get(n.id) !== newParents.get(n.id)
      ) {
        replaced.add(n.id);
      }
      const kept = n.children.map((c) => c.id).filter((id) => oldParents.get(id) === n.id);
      const oldPos = new Map(o.children.map((c, i) => [c.id, i]));
      const stay = longestIncreasing(kept.map((id) => oldPos.get(id)!));
      kept.forEach((id, i) => {
        if (!stay.has(i)) replaced.add(id);
      });
    }
    n.children.forEach(mark);
  };
  mark(next);
  if (replaced.has(next.id)) throw new Error(`the root ${next.id} changed in a way a diff cannot say`);

  const ops: TreeOp[] = [];
  const removes = (o: TreeNode) => {
    for (const c of o.children) {
      if (!newParents.has(c.id) || replaced.has(c.id)) ops.push({ op: "remove", id: c.id });
      else removes(c);
    }
  };
  const addsAndChanges = (n: TreeNode) => {
    const o = oldNodes.get(n.id);
    const fields = o && changed(o, n);
    if (fields) ops.push({ op: "change", id: n.id, fields });
    n.children.forEach((c, index) => {
      if (!oldNodes.has(c.id) || replaced.has(c.id)) {
        ops.push({ op: "add", parent: n.id, index, node: structuredClone(c) });
      } else addsAndChanges(c);
    });
  };
  removes(old);
  addsAndChanges(next);
  return { from_version: from, to_version: to, ops };
}

function findIn(n: TreeNode, id: string): TreeNode | undefined {
  if (n.id === id) return n;
  for (const c of n.children) {
    const f = findIn(c, id);
    if (f) return f;
  }
  return undefined;
}

/** A copy of `root` with the diff's ops applied in order. Throws on a bad op. */
export function applyDiff(root: TreeNode, diff: TreeDiff): TreeNode {
  const r = structuredClone(root);
  const ids = uniqueIds(r);
  for (const op of diff.ops) {
    if (op.op === "add") {
      const p = findIn(r, op.parent);
      if (!p) throw new Error(`add: no parent ${op.parent}`);
      if (op.index > p.children.length) throw new Error(`add: index ${op.index} is past the end of ${op.parent}`);
      for (const n of walk(op.node)) {
        if (ids.has(n.id)) throw new Error(`add: node id ${n.id} is already in the tree`);
        ids.add(n.id);
      }
      p.children.splice(op.index, 0, structuredClone(op.node));
    } else if (op.op === "remove") {
      if (op.id === r.id) throw new Error("remove: the root cannot be removed");
      const take = (n: TreeNode): TreeNode | undefined => {
        const i = n.children.findIndex((c) => c.id === op.id);
        if (i >= 0) return n.children.splice(i, 1)[0];
        for (const c of n.children) {
          const t = take(c);
          if (t) return t;
        }
        return undefined;
      };
      const gone = take(r);
      if (!gone) throw new Error(`remove: no node ${op.id}`);
      for (const n of walk(gone)) ids.delete(n.id);
    } else {
      const n = findIn(r, op.id);
      if (!n) throw new Error(`change: no node ${op.id}`);
      Object.assign(n, structuredClone(op.fields));
    }
  }
  return r;
}
