// A page's own refresh (`<meta http-equiv="refresh">`) on the virtual clock.
//
// The browser times it itself, on real time, so the page would change on its
// own while a test looks at it, and never as the clock moves. Nothing takes a
// refresh back once its element is there. But the browser announces the
// navigation it leads to, which a page may cancel: this cancels that one, and
// navigates when the clock gets there.
//
// A `Refresh` header is the browser's alone: no script can read it.

/** When a refresh is due after the page has loaded, and where it goes: "" for the page itself. */
export interface Refresh {
  ms: number;
  url: string;
}

/** Browsers take no notice of a refresh that is due later than this, which some pages use for "never". */
const LATEST_MS = 2 ** 31 - 1;

/** Reads a refresh as HTML has it ("shared declarative refresh steps"). */
export function parseRefresh(content: string): Refresh | undefined {
  const found = /^\s*(\d*)([\d.]*)(?:$|(?=[;,\s])\s*[;,]?\s*(.*)$)/s.exec(content);
  if (!found || !(found[1] || found[2])) return undefined;
  const ms = Number(found[1]) * 1000;
  if (ms > LATEST_MS) return undefined;
  let url = found[3] ?? "";
  url = /^url\s*=\s*(.*)$/is.exec(url)?.[1] ?? url;
  const quote = url[0];
  if (quote === '"' || quote === "'") url = url.slice(1).split(quote)[0]!;
  return { ms, url: url.trim() };
}

interface NavigateEvent {
  readonly cancelable: boolean;
  readonly userInitiated?: boolean;
  readonly destination: { readonly url: string };
  /** The link or form it began at, also when a script clicked or sent that. */
  readonly sourceElement?: unknown;
  preventDefault(): void;
}

/** The parts of a window this needs. */
export interface RefreshWindow {
  addEventListener?: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
  navigation?: { addEventListener(type: "navigate", cb: (e: NavigateEvent) => void): void };
  location?: { readonly href: string; replace(url: string): void; reload(): void };
  document?: { baseURI?: string; querySelectorAll?: (selector: string) => Iterable<{ content?: string }> };
}

/** How much sooner than it says a refresh may come. */
const EARLY_MS = 50;

/** Whether a script's call led to what this is called from, rather than the browser. */
function scripted(): boolean {
  const { stack } = new Error();
  return typeof stack === "string" && calledByScript(stack);
}

/** Whether `scripted` and the listener that asks it were called by a script, by the `stack` of an error in it. */
export function calledByScript(stack: string): boolean {
  // Chrome begins with a line that says what the error is.
  const frames = stack.split("\n").filter((l) => l && !/^\w*Error/.test(l));
  // While Firefox is being driven, what set the listener comes after what called
  // it. The first line of that says how: "EventListener.handleEvent*install@...".
  const earlier = frames.findIndex((l) => /^[^@]*\*/.test(l));
  return (earlier < 0 ? frames.length : earlier) > 2;
}

/**
 * Puts the page's refresh on the clock. `setTimer` sets a timer on it and
 * `realNow` reads the browser's own.
 */
export function holdRefresh(
  win: RefreshWindow,
  setTimer: (cb: () => void, ms: number) => unknown,
  realNow: () => number,
): void {
  const { navigation, location } = win;
  // Without this the browser cannot be kept from it.
  if (!navigation || !location || !win.addEventListener) return;
  let held: { target: string; from: number } | undefined;
  const hold = () => {
    const all = [...(win.document?.querySelectorAll?.('meta[http-equiv="refresh" i]') ?? [])];
    const read = all.map((meta) => parseRefresh(meta.content ?? ""));
    // The soonest is the one that happens.
    const first = read.filter((r) => r !== undefined).sort((a, b) => a.ms - b.ms)[0];
    if (!first) return;
    let target = location.href;
    try {
      if (first.url) target = new URL(first.url, win.document?.baseURI ?? location.href).href;
    } catch {
      return;
    }
    // Browsers go to none of these by themselves.
    if (/^javascript:/i.test(target)) return;
    held = { target, from: realNow() + first.ms - EARLY_MS };
    setTimer(() => (target === location.href ? location.reload() : location.replace(target)), first.ms);
  };
  navigation.addEventListener("navigate", (e) => {
    // Firefox's stack does not show the script that sends a form or clicks a link.
    if (!held || !e.cancelable || e.userInitiated || e.sourceElement || scripted()) return;
    if (e.destination.url !== held.target || realNow() < held.from) return;
    held = undefined;
    e.preventDefault();
  });
  // The browser counts from here too.
  win.addEventListener("load", hold, { once: true });
}
