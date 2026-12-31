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
  const st = getComputedStyle(n);
  let text = "";
  for (const child of childrenOf(n)) {
    if (!isElement(child)) {
      if (child.nodeType === 3 && st.visibility === "visible") text += inCase(child.nodeValue ?? "", st.textTransform);
      continue;
    }
    const { display } = getComputedStyle(child);
    if (display === "none") continue;
    text += INLINE.test(display) ? said(child) : `\n${said(child)}\n`;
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
