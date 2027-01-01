// What an element says, with all that is in it, as a person reads it.
//
// The browser's innerText is close to it, but does not look into shadow roots,
// leaves out what is far down the page under `content-visibility: auto`, and
// has the options of a closed <select> in Chrome alone.

/** Displays that put no line or cell of their own around what they hold. */
const INLINE = /^(inline|contents|ruby)/;

/** What holds words that are not its text: code, what a person fills in, and what stands in for a thing the browser cannot show. */
const NOT_TEXT = new Set([
  "script", "style", "template", "noscript", "title", "desc", "metadata", "defs",
  "select", "textarea", "progress", "meter", "video", "audio", "canvas", "iframe",
]);

const isElement = (n: Node): n is Element => n.nodeType === 1;

/** Everything that `n` says. White space is as the page has it, so for the reader to collapse. */
export function said(n: Node): string {
  if (n.nodeType === 9) return said((n as Document).body ?? (n as Document).documentElement);
  if (!isElement(n)) return n.nodeValue ?? "";
  for (let el: Node | null = n; el; el = (el as Element).assignedSlot ?? el.parentNode ?? (el as ShadowRoot).host ?? null) {
    if (isElement(el) && getComputedStyle(el).opacity === "0") return "";
  }
  return NOT_TEXT.has(n.localName) ? "" : inside(n);
}

/** What `el` says as a name: in the case that the page wrote it in, with what an image stands for and without what screen readers are not to read. */
function named(el: Element): string {
  if (getComputedStyle(el).display === "none" || el.getAttribute("aria-hidden") === "true") return "";
  return el.getAttribute("aria-label") ?? (el.localName === "img" ? el.getAttribute("alt") ?? "" : inside(el, named, (text) => text));
}

/** What the children of `el` say, those that are drawn, each block on a line of its own. */
function inside(el: Element, say: (el: Element) => string = inside, written = inCase): string {
  const st = getComputedStyle(el);
  if (st.contentVisibility === "hidden") return "";
  let text = "";
  for (const child of childrenOf(el)) {
    if (!isElement(child)) {
      if (child.nodeType === 3 && st.visibility === "visible") text += written(child.nodeValue ?? "", st.textTransform);
      continue;
    }
    const { display, opacity } = getComputedStyle(child);
    if (display === "none" || opacity === "0" || NOT_TEXT.has(child.localName)) continue;
    if (child.localName === "br") text += "\n";
    else text += INLINE.test(display) ? say(child) : `\n${say(child)}\n`;
  }
  return text;
}

function childrenOf(el: Element): Node[] {
  if (el.shadowRoot) return [...el.shadowRoot.childNodes];
  if (el.localName === "details" && !(el as HTMLDetailsElement).open) {
    return [...el.children].filter((c) => c.localName === "summary").slice(0, 1);
  }
  const assigned = el.localName === "slot" ? (el as HTMLSlotElement).assignedNodes() : [];
  return assigned.length ? assigned : [...el.childNodes];
}

function inCase(text: string, transform: string): string {
  if (transform === "uppercase") return text.toUpperCase();
  if (transform === "lowercase") return text.toLowerCase();
  return transform === "capitalize" ? text.replace(/(?<![\p{L}\p{N}\p{M}_'’])\p{L}/gu, (c) => c.toUpperCase()) : text;
}

const CONTROLS = "a, button, input, select, textarea, [role=button], [role=link]";

/** Whether `dd` holds controls and says nothing beside them, such as a "Change" link. */
function isControls(dd: Element): boolean {
  if (!dd.querySelector(CONTROLS)) return false;
  const texts = dd.ownerDocument.createTreeWalker(dd, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const text = texts.currentNode as Text;
    const parent = text.parentElement;
    if (text.data.trim() && parent && !parent.closest(CONTROLS) && parent.getClientRects().length > 0) return false;
  }
  return true;
}

/**
 * The terms that a `<dd>` says something about, as its name. ARIA leaves it to
 * the page to tie the two together, and pages leave it to the `<dl>`. A last
 * one that only holds controls, after another for the same terms, is there to
 * change that one, as in GOV.UK's summary list, and is not about them.
 */
export function termsOf(dd: Element): string {
  const terms: string[] = [];
  let isFirst = true;
  for (let el = dd.previousElementSibling; el; el = el.previousElementSibling) {
    if (el.localName === "dt") terms.unshift(named(el));
    else if (el.localName === "dd") {
      if (terms.length > 0) break;
      isFirst = false;
    } else if (!/^(script|template)$/.test(el.localName)) break;
  }
  let next = dd.nextElementSibling;
  while (next && /^(script|template)$/.test(next.localName)) next = next.nextElementSibling;
  if (!isFirst && next?.localName !== "dd" && isControls(dd)) return "";
  return terms.join(" ");
}
