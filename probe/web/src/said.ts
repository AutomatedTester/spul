// What an element says, with all that is in it, as a person reads it.

/** Displays that put no line or cell of their own around what they hold. */
const INLINE = /^(inline|contents|ruby)/;

const isElement = (n: Node): n is Element => n.nodeType === 1;

/** Whether what the browser says that `el` reads as leaves something out: it does not look into shadow roots, or at what a slot is given. */
function isComposed(el: Element): boolean {
  return [el, ...el.querySelectorAll("*")].some((e) => e.shadowRoot || e.localName === "slot");
}

/** Everything that `n` says. White space is as the browser puts it, so for the reader to collapse. */
export function said(n: Node): string {
  if (n.nodeType === 9) return said((n as Document).body ?? (n as Document).documentElement);
  if (!isElement(n)) return n.nodeValue ?? "";
  if (!isComposed(n)) return (n as HTMLElement).innerText ?? n.textContent ?? "";
  return joined(n, said, (text, st) => inCase(text, st.textTransform));
}

/** What `n` says as a name: as the page wrote it, whatever case CSS draws it in, with what images stand for and without what is not for screen readers. */
export function named(n: Node): string {
  if (!isElement(n)) return n.nodeValue ?? "";
  if (n.getAttribute("aria-hidden") === "true") return "";
  return n.getAttribute("aria-label") ?? (n.localName === "img" ? n.getAttribute("alt") ?? "" : joined(n, named, (text) => text));
}

/** What the children of `el` say, those that are drawn, each block on a line of its own. */
function joined(el: Element, say: (n: Node) => string, textOf: (text: string, st: CSSStyleDeclaration) => string): string {
  const st = getComputedStyle(el);
  let text = "";
  for (const child of childrenOf(el)) {
    if (!isElement(child)) {
      if (child.nodeType === 3 && st.visibility === "visible") text += textOf(child.nodeValue ?? "", st);
      continue;
    }
    const { display } = getComputedStyle(child);
    if (display === "none") continue;
    if (child.localName === "br") text += "\n";
    text += INLINE.test(display) ? say(child) : `\n${say(child)}\n`;
  }
  return text;
}

function childrenOf(el: Element): Node[] {
  if (el.shadowRoot) return [...el.shadowRoot.childNodes];
  const assigned = el.localName === "slot" ? (el as HTMLSlotElement).assignedNodes() : [];
  return assigned.length ? assigned : [...el.childNodes];
}

function inCase(text: string, transform: string): string {
  if (transform === "uppercase") return text.toUpperCase();
  return transform === "lowercase" ? text.toLowerCase() : text;
}

const CONTROLS = "a, button, input, select, textarea, [role=button], [role=link]";

/** Whether `dd` holds controls and says nothing beside them, such as a "Change" link. */
function isControls(dd: Element): boolean {
  if (!dd.querySelector(CONTROLS)) return false;
  const texts = dd.ownerDocument.createTreeWalker(dd, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const text = texts.currentNode as Text;
    if (text.data.trim() && !text.parentElement?.closest(CONTROLS)) return false;
  }
  return true;
}

/**
 * The terms that a `<dd>` says something about, as its name. ARIA leaves it to
 * the page to tie the two together, and pages leave it to the `<dl>`. What only
 * holds controls beside another `<dd>` for the same terms is not about them.
 */
export function termsOf(dd: Element): string {
  const beside = (from: Element, to: "previousElementSibling" | "nextElementSibling", name: string) => {
    const found: Element[] = [];
    for (let el = from[to]; el && /^(dt|dd|script|template)$/.test(el.localName); el = el[to]) {
      if (el.localName === name) found.push(el);
      else if (/^d[td]$/.test(el.localName)) break;
    }
    return found;
  };
  const before = beside(dd, "previousElementSibling", "dd");
  const terms = beside(before.at(-1) ?? dd, "previousElementSibling", "dt").reverse();
  const others = [...before, ...beside(dd, "nextElementSibling", "dd")];
  if (isControls(dd) && others.some((other) => !isControls(other))) return "";
  return terms.map(named).join(" ");
}
