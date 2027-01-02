// The idle signal.
//
// The probe tells the daemon when the page is busy and when it is idle, so
// the daemon settles on a signal instead of a sleep. The page is idle when
// nothing is pending: no fetch or XHR, no timer due, no frame requested, no
// finite animation running, no image loading (unless it is lazy and out of
// view), no message on its way between two ports of the page's own, no
// registered one-off work.
// Declared periodic work (setInterval, infinite animations,
// `register(work, true)`) never keeps it busy.
//
// Every committing input (pointerdown, keydown, wheel) is marked at once
// with a busy whose only reason is "input", before the page's own handlers
// run. The daemon counts the marks for the inputs it sent and only accepts
// the idle after the last one. A pressed button or key stays pending until
// it is released, so the click or keyup handlers run before idle.
//
// Only the top-level document reports: frames share the channel and their
// messages could not be told apart. A frame that was just added is pending,
// as "iframe <url>", until it has loaded, the daemon says that no page is
// coming for it, or FRAME_LOAD_MS have passed. A frame's probe tracks its own work the
// same way but posts to the top window instead: each committing input, which
// the top marks, and each change in what the frame has pending, which the
// top reports as its own, as "frame <reason>". Two gaps remain: work the
// top starts in a frame by posting to it is not waited for (the top can go
// idle before the frame's report arrives), and any frame can post an input
// mark it never follows with a report, which holds the page busy until the
// daemon's ceiling. Frames are matched to their iframe elements only in the
// top document: a frame inside a frame, or inside a shadow root, that shows
// a page the probe never reaches stays pending until the ceiling. While a
// frame is pending, a hidden page looks again on a timer Chrome may
// throttle to a second or more. Leaving a page, a frame's too, is busy from the moment it
// sets off until the next page's probe takes over, or the daemon says that
// no page is coming. A fetch stays pending until
// its body is read. A wheel stays pending until the scroll it starts ends.
// A body read as a stream is pending while the page waits for the next part
// of it, but one can go on for ever: a page is not held by a stream once it
// has been silent for STREAM_SILENCE_MS or has gone on for STREAM_MS, nor by
// the events it listens for (`text/event-stream`, asked for with GET). Of a
// stream piped through another, only what comes out is seen. Two gaps remain:
// what takes in a stream without a call the page makes, such as `new Response`
// of one, and what a clone of a response has read.
//
// Code the page loads on demand is pending until it has run or failed
// (`trackCode`). The daemon says when it is asked for and when it has come
// (`import.started`, `import.ended`), as a page cannot see its own `import()`.
//
// In a page that uses an IntersectionObserver, idle waits for the reports of
// a frame that shows the last change. Two gaps remain: what a frame's own
// observer starts once the top brings the frame into view, and what comes
// into view because an observer changed the layout, if it started nothing.
//
// What the page has asked a web worker is pending until the worker answers
// (src/workers.ts).
//
// A page that a server rendered is pending until its framework has made it
// live (src/hydration.ts).
//
// Work re-armed from its own callback (a polling setTimeout, an animation
// loop) counts as periodic, so it cannot keep the page busy forever. So do
// tasks that a page goes on posting itself on a MessageChannel, after
// TASK_HOPS of them or TASK_CHECKS looks. Timers further out than
// TIMER_HORIZON_MS are background work too.
//
// Under a virtual clock (src/clock.ts) the clock probe owns timers,
// animation frames and animations: the page is busy with "timer" only while
// a timer due now waits or runs, or clock.advance runs what fell due. When
// the next soon timer falls due goes with each report but the marks.

import { trackDrags } from "./drag.ts";
import { trackDialogs, trackFiles } from "./files.ts";
import { HYDRATION, trackHydration } from "./hydration.ts";
import { clockLink, probeGlobal, taskQueue, type ClockLink, type ProbeGlobal } from "./probe.ts";
import { Answers, registerAnswers, trackScripts, type Taking } from "./taken.ts";
import { giveWhole } from "./whole.ts";
import { trackWorkers } from "./workers.ts";

/** What the probe says that is no state of the page's. */
type Said =
  | { type: "log"; level: "warn"; text: string }
  | { type: "hydration.unknown"; framework: string; detail: string };

export type IdleMessage =
  | { type: "busy"; reasons: string[]; soon_due_ms?: number }
  | { type: "idle"; version: number; soon_due_ms?: number }
  | Said;

/** The busy reason the daemon waits on after an input. */
export const INPUT = "input";

/** The busy reason a fresh page starts with, until its load event. */
export const LOAD = "load";

/**
 * What a browser shows in place of a page or a frame that did not load. There
 * is nothing of the app's to wait for in it. Firefox's has no load event, and
 * Chrome's draws a game without end.
 */
const BROWSERS_OWN = /^(about:neterror|chrome-error:)/;

/** What `loading` reports, as the tracker compares it. */
const ONLY_LOADING = JSON.stringify([LOAD]);

/**
 * Timers further out than this are background work (a session timeout, a
 * poll), not something a user waits for, and do not keep the page busy.
 */
export const TIMER_HORIZON_MS = 5000;

/** Tracks pending work and reports each change of busy or idle. */
export class IdleTracker {
  readonly #send: (m: IdleMessage) => void;
  readonly #version: () => number;
  readonly #defer: (cb: () => void, begins: () => void) => void;
  readonly #work = new Map<number, string>();
  readonly #checks: Array<() => string[]> = [];
  readonly #soon: Array<() => number | undefined> = [];
  #nextId = 1;
  #scheduled = false;
  /** Whether the frame that the next check follows has begun. */
  #begun = false;
  /** Whether something has changed since. */
  #late = false;
  /** How many times in a row a check has waited for another frame. */
  #marks = 0;
  #waits = 0;
  /** Where the page has set off for, and what ends each wait. */
  readonly #leaving = new Set<{ url: string; reason: string; end: () => void }>();
  readonly #stayed: Array<(url: string) => void> = [];
  #ignoring = false;
  /** What was last reported: "idle", the busy reasons, or nothing yet. */
  #last: string | undefined = "idle";

  /**
   * @param send posts a message on the probe channel
   * @param version the current tree version, sent with idle
   * @param defer runs the re-check once the page has had a chance to start
   *   any work the last change caused. If it says when that chance begins,
   *   what changes later gets one of its own before the page is idle
   */
  constructor(
    send: (m: IdleMessage) => void,
    version: () => number,
    defer: (cb: () => void, begins: () => void) => void,
  ) {
    this.#send = send;
    this.#version = version;
    this.#defer = defer;
  }

  /** Whether nothing is pending right now. */
  get idle(): boolean {
    return this.#reasons().length === 0;
  }

  /** Whether any pending work's reason is one of these. */
  pending(which: (reason: string) => boolean): boolean {
    return this.#reasons().some(which);
  }

  /** Marks work as pending. Call the returned function when it ends. */
  begin(reason: string): () => void {
    const id = this.#nextId++;
    this.#work.set(id, reason);
    this.#schedule();
    return () => {
      if (this.#work.delete(id)) this.#schedule();
    };
  }

  /** Reports an input at once, then re-checks. */
  input(): void {
    this.mark(INPUT);
  }

  /** How many times the page has been marked. */
  get marks(): number {
    return this.#marks;
  }

  /**
   * Reports a busy with this single reason at once, then re-checks: an
   * input, or the virtual clock starting to run what fell due.
   */
  mark(reason: string): void {
    this.#marks++;
    this.#send({ type: "busy", reasons: [reason] });
    this.#last = JSON.stringify([reason]);
    this.#schedule();
  }

  /**
   * Marks the page as loading, reported at once: the daemon tells a new
   * page's signals from the last page's by this mark. Call the returned
   * function on the load event.
   */
  loading(): () => void {
    this.#send({ type: "busy", reasons: [LOAD] });
    this.#last = JSON.stringify([LOAD]);
    return this.begin(LOAD);
  }

  /**
   * Marks the page as on its way to `url`, or as waiting for a file from
   * there. Call the returned function if the page hears that it is over.
   */
  leaving(url: string, reason = "navigation"): () => void {
    const leaving = { url, reason, end: this.begin(reason) };
    this.#leaving.add(leaving);
    return () => {
      leaving.end();
      this.#leaving.delete(leaving);
    };
  }

  /** Calls `then` with each URL that turns out to bring no page. */
  onStaying(then: (url: string) => void): void {
    this.#stayed.push(then);
  }

  /**
   * A file from `url` is complete or given up: ends the first wait for it. A
   * redirect can have led there, so with none it ends the first for any file.
   */
  downloaded(url: string): void {
    const waits = [...this.#leaving];
    const wait = waits.find((w) => w.url === url) ?? waits.find((w) => w.reason === DOWNLOAD);
    this.#stayed.forEach((then) => then(url));
    if (!wait) return;
    wait.end();
    this.#leaving.delete(wait);
  }

  /** Ends the wait for `url`, or for every URL. */
  staying(url?: string): void {
    if (url !== undefined) this.#stayed.forEach((then) => then(url));
    for (const leaving of this.#leaving) {
      if (url !== undefined && leaving.url !== url) continue;
      leaving.end();
      this.#leaving.delete(leaving);
    }
  }

  /** Waits for nothing from now on, whatever is pending. */
  ignore(): void {
    this.#ignoring = true;
    this.#schedule();
  }

  /** Says something that is no state of the page's. */
  say(message: Said): void {
    this.#send(message);
  }

  /** App-declared work. Periodic work is ignored. */
  register(work: string, periodic: boolean): () => void {
    return periodic ? () => {} : this.begin(`work ${work}`);
  }

  /** Adds a source of reasons that is polled on every check. */
  addCheck(check: () => string[]): void {
    this.#checks.push(check);
  }

  /** Adds a source of when a soon timer falls due, read on every check. */
  addSoon(due: () => number | undefined): void {
    this.#soon.push(due);
  }

  /** Runs `then` once a re-check could have followed another so many times. */
  after(checks: number, then: () => void): void {
    if (checks === 0) then();
    else this.#defer(() => this.after(checks - 1, then), () => {});
  }

  /** Re-checks soon, for sources that cannot say when they change. */
  recheck(): void {
    this.#schedule();
  }

  /** Re-checks soon, though a check is on its way: the page it was asked in has gone, and took it along. */
  restart(): void {
    this.#scheduled = this.#begun = this.#late = false;
    this.#schedule();
  }

  /** Re-checks after a frame of its own, though one may have begun. */
  observes(): void {
    this.#schedule();
    this.#late = true;
  }

  /** Reports the current state now, even if unchanged. */
  report(): void {
    this.#last = undefined;
    this.#evaluate();
  }

  /** Checks now instead of later, for when there will be no later. */
  flush(): void {
    this.#evaluate();
  }

  /** Reports the current state on the next check even if unchanged. */
  announce(): void {
    this.#last = undefined;
    this.#schedule();
  }

  #reasons(): string[] {
    return this.#ignoring ? [] : [...this.#work.values(), ...this.#checks.flatMap((c) => c())];
  }

  #schedule(): void {
    if (this.#begun) this.#late = true;
    if (this.#scheduled) return;
    this.#scheduled = true;
    const begins = () => {
      this.#begun = true;
      this.#late = false;
    };
    this.#defer(() => {
      const late = this.#late && this.#waits < LATE_CHECKS && this.idle;
      this.#scheduled = this.#begun = this.#late = false;
      this.#waits = late ? this.#waits + 1 : 0;
      if (late) this.#schedule();
      else this.#evaluate();
    }, begins);
  }

  #evaluate(): void {
    const reasons = this.#reasons();
    const state = reasons.length > 0 ? JSON.stringify(reasons) : "idle";
    // A page that is only loading says so once, with its mark.
    const due = state === ONLY_LOADING ? Infinity : Math.min(...this.#soon.map((s) => s() ?? Infinity));
    const soon = due === Infinity ? {} : { soon_due_ms: due };
    const key = due === Infinity ? state : `${state} ${due}`;
    if (key === this.#last) return;
    this.#last = key;
    this.#send(
      reasons.length > 0
        ? { type: "busy", reasons, ...soon }
        : { type: "idle", version: this.#version(), ...soon },
    );
  }
}

/**
 * How many times in a row a page that observes what is in view can put off
 * being idle: one that observes something again at each report never stops.
 */
export const LATE_CHECKS = 10;

/** The parts of a window the instrumentation touches. */
interface IdleWindow {
  console?: { warn: (message: string) => void };
  fetch?: (input: unknown, init?: RequestInit) => Promise<unknown>;
  XMLHttpRequest?: { prototype: XMLHttpRequest };
  setTimeout: (cb: unknown, ms?: number, ...args: unknown[]) => number;
  clearTimeout: (id: number | undefined) => void;
  requestAnimationFrame: (cb: (t: number) => void) => number;
  cancelAnimationFrame: (id: number) => void;
  addEventListener: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
  MessageChannel?: typeof MessageChannel;
  Worker?: unknown;
  SharedWorker?: unknown;
  MessagePort?: unknown;
  IntersectionObserver?: typeof IntersectionObserver;
  top?: unknown;
  parent?: unknown;
  name?: string;
  open?: (...args: unknown[]) => unknown;
  closed?: boolean;
  postMessage?: (data: unknown, origin: string) => void;
  location?: { href: string };
  matchMedia?: (query: string) => { matches: boolean };
  performance?: { getEntriesByType?: (type: string) => Timing[] };
  MutationObserver?: new (
    cb: (
      changes: Array<{ addedNodes: ArrayLike<CodeElement>; removedNodes: ArrayLike<CodeElement> }>,
    ) => void,
  ) => {
    observe: (target: unknown, options: unknown) => void;
  };
  NavigateEvent?: { prototype: { intercept?: (...options: unknown[]) => void } };
  History?: { prototype: Moves };
  Navigation?: { prototype: Moves };
  navigation?: NavigationLike;
  CSS?: { supports?: (property: string, value: string) => boolean };
  getComputedStyle?: (el: never) => { overflowX: string; overflowY: string };
  document?: {
    scrollingElement?: unknown;
    documentElement?: unknown;
    body?: unknown;
    hidden?: boolean;
    querySelectorAll?: (selector: string) => ArrayLike<{ src?: unknown; href?: unknown }>;
    readyState?: string;
    querySelector?: (selector: string) => object | null;
    documentURI?: string;
    getElementsByTagName?: (name: "iframe") => ArrayLike<AddedFrame>;
    images?: ArrayLike<HTMLImageElement>;
    scripts?: ArrayLike<unknown>;
    addEventListener?: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
    baseURI?: string;
    getAnimations?: () => Array<{
      playState: string;
      effect: { getComputedTiming?: () => { iterations?: number | null } } | null;
    }>;
  };
}

/** An iframe element. */
interface AddedFrame {
  contentWindow?: object | null;
  src: string;
  loading?: string;
  sandbox?: { contains(token: string): boolean };
  hasAttribute?: (name: string) => boolean;
  addEventListener?: (type: "load", cb: () => void) => void;
}

/** The methods of a prototype that move in the history. */
type Moves = Partial<Record<string, (...args: unknown[]) => unknown>>;

/** The Navigation API. Its entries are the pages of this origin only. */
interface NavigationLike {
  addEventListener: (type: string, cb: (e: NavigateLike) => void) => void;
  canGoBack?: boolean;
  canGoForward?: boolean;
  currentEntry?: { index: number; key: string } | null;
  entries?: () => Array<{ key: string }>;
}

/** Whether a move in the history is known to have a page to move to. */
function hasPage(navigation: NavigationLike, move: string, to: unknown): boolean {
  switch (move) {
    case "back":
      return navigation.canGoBack === true;
    case "forward":
      return navigation.canGoForward === true;
    case "traverseTo":
      return (
        to !== navigation.currentEntry?.key &&
        navigation.entries?.().some((entry) => entry.key === to) === true
      );
    default: {
      // `go`. By no steps, it loads the page again.
      const steps = Math.trunc(Number(to ?? 0)) || 0;
      const index = navigation.currentEntry?.index;
      return steps === 0 || (index !== undefined && navigation.entries?.()[index + steps] !== undefined);
    }
  }
}

/** The Navigation API's `navigate` event. */
interface NavigateLike {
  destination: { url: string; sameDocument: boolean };
  hashChange?: boolean;
  navigationType?: string;
  timeStamp: number;
  /** The file name a download link asks for; null if it is not one. */
  downloadRequest?: string | null;
  defaultPrevented?: boolean;
  signal: { addEventListener: (type: string, cb: () => void) => void };
}

/** How much of a URL a busy reason keeps (a `data:` URL can be huge). */
const REASON_URL = 120;

function shortened(url: string): string {
  return url.length > REASON_URL ? `${url.slice(0, REASON_URL)}…` : url;
}

/**
 * An image in the document that is still loading keeps the page busy, so
 * a tree is never taken before its image has laid out. A lazy image is
 * waited for while some of it is in view, where the browser loads it: one out
 * of view may never load, and one near the view may be loading unseen. An
 * image whose response never ends holds the page until the daemon's ceiling,
 * as a fetch does.
 * Its load or error does not reach the window, so the document listens;
 * an image can also stop loading unheard (removed, or its src dropped),
 * so while any is pending the check looks again each frame, untracked.
 */
function trackImages(
  win: IdleWindow,
  tracker: IdleTracker,
  later: (cb: () => void) => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
): void {
  // A tab the page opens keeps its window as its first page comes.
  if (!win.document?.images) return;
  const loads = lazyLoads(win, tracker, setTimeout);
  tracker.addCheck(() => {
    const reasons: string[] = [];
    const images = win.document!.images!;
    for (let i = 0; i < images.length; i++) {
      const image = images[i]!;
      if (image.loading === "lazy" ? loads(image) : !image.complete) {
        reasons.push(`image ${shortened(image.currentSrc || image.src)}`);
      }
    }
    if (reasons.length > 0) later(() => tracker.recheck());
    return reasons;
  });
  const settled = () => tracker.recheck();
  onDocument(win, "load", settled);
  onDocument(win, "error", settled);
}

/**
 * Says whether a lazy image is on its way: it has not loaded, and is in view
 * or the browser has yet to say whether it is. The page's own observer is
 * asked, so that idle waits for what it says after each frame (see
 * `viewReports`): a scroll can bring an image into view.
 */
function lazyLoads(
  win: IdleWindow,
  tracker: IdleTracker,
  setTimeout: (cb: () => void, ms: number) => unknown,
): (image: HTMLImageElement) => boolean {
  const Observer = win.IntersectionObserver;
  if (!Observer) return () => false;
  /** Whether each image that has yet to load is in view, once that is known. */
  const inView = new WeakMap<Element, boolean | undefined>();
  const area = ({ width, height }: DOMRectReadOnly) => width * height;
  // The second threshold is for one that touched the view and now shows.
  const observer = new Observer(
    (entries) => {
      for (const { target, isIntersecting, intersectionRect, boundingClientRect } of entries) {
        if (!inView.has(target)) continue;
        // One with a size that only touches the view, or is clipped away, is
        // said to be in view too, and Chrome may not load it.
        const shows = area(intersectionRect) > 0 || area(boundingClientRect) === 0;
        inView.set(target, isIntersecting && shows);
      }
      tracker.recheck();
    },
    { threshold: [0, 1e-6] },
  );
  const forget = (image: Element) => {
    if (inView.delete(image)) observer.unobserve(image);
  };
  return (image) => {
    // A hidden page is not drawn, so it loads none and is told of nothing.
    if (image.complete || win.document?.hidden) {
      forget(image);
      return false;
    }
    if (!inView.has(image)) {
      inView.set(image, undefined);
      observer.observe(image);
      // A frame that is out of view may never be told.
      setTimeout(() => {
        if (!inView.has(image) || inView.get(image) !== undefined) return;
        inView.set(image, false);
        tracker.recheck();
      }, VIEW_REPORT_MS);
    }
    return inView.get(image) ?? true;
  };
}

/** How many frames code that is there has to run in, when nothing says that it has. */
export const RUN_FRAMES = 2;

/**
 * How many frames in a row a page waits for code that is there and has not
 * run, with nothing else pending: about half a second.
 */
export const AWAIT_FRAMES = 30;

/**
 * How many frames a page waits after its load event for the modules that its
 * HTML preloads, and how many for a link that Vite's build adds. Each link
 * says when its own has come or failed: this is for the few that never fetch
 * one, and so say nothing.
 */
export const PRELOAD_FRAMES = 300;

/** What the busy reason of code on demand starts with. */
const IMPORT = "import ";

/** What the browser says to a page of something it has fetched, whether that came or not. */
interface Timing {
  name: string;
  startTime: number;
  initiatorType?: string;
}

/** An element that asks for code. */
interface CodeElement {
  localName?: string;
  type?: string;
  rel?: string;
  as?: string;
  media?: string;
  crossOrigin?: string | null;
  textContent?: string | null;
  src?: unknown;
  href?: unknown;
}

/**
 * What Vite's build adds a link for just before its `import()` of a chunk:
 * the chunk and the code it needs ("code"), or a style sheet ("style"). It
 * imports the chunk once every sheet has loaded, and not if one fails. To the
 * browser the request for the chunk is the link's, and nothing says that the
 * page calls for it.
 *
 * A page that preloads a module with a link of this very shape, and does not
 * import it, has it run too soon.
 */
function addedByVite(e: CodeElement): "code" | "style" | undefined {
  if (e.localName !== "link" || e.crossOrigin !== "anonymous") return undefined;
  if (e.rel === "stylesheet") return "style";
  return e.rel === "modulepreload" && e.as === "script" ? "code" : undefined;
}

/** What `trackCode` is told, by the daemon. */
export interface Code {
  /** The page has asked for a URL. `called`: with an `import()`. */
  started: (url: string, called: boolean) => void;
  /** The request is over. `loaded`: it brought code. */
  ended: (url: string, loaded: boolean) => void;
}

/** One request for code, until it has run or failed. */
interface Asked {
  url: string;
  called: boolean;
  /** Whether its request is over. */
  there: boolean;
  /** Whether a request that was under way with it has failed. */
  broken: boolean;
  /** Whether it is being waited for beyond that. */
  finishing: boolean;
  end: () => void;
}

/**
 * Code the page loads on demand is pending until it has run or failed.
 *
 * The daemon says when the page asks for a script or a style sheet and when
 * that has come, because an `import()` is syntax that nothing in the page
 * sees. That it has run, a script element says itself. For an `import()` the
 * page's module map does: importing the URL again answers once the module has
 * run. It would fetch what has failed again, though, so that waits until
 * every request is over, and is left when any has failed. A busy daemon can
 * say so late, so it waits as well while the page has fetched scripts since
 * the code that the daemon has not told of. It would also run
 * what the page only had fetched, so it is only for what the page called
 * `import()` for, as far as the browser can tell, and never for the URL of
 * an element there has been or one an import map would change. The exception
 * is a link that Vite's build adds: it imports what that names, once the style
 * sheets it adds with it have loaded. The page is busy for those, and for the
 * link until the daemon tells of it.
 * After anything else the page has RUN_FRAMES to go on in.
 *
 * Code can await what no work here brings: a timer of the virtual clock, or
 * nothing at all. So it is let go after AWAIT_FRAMES of nothing else.
 */
function trackCode(
  win: IdleWindow,
  tracker: IdleTracker,
  later: (cb: () => void) => void,
  load: (url: string) => Promise<unknown>,
): Code {
  const doc = win.document;
  const asked = new Set<Asked>();
  /** The URLs imported again. Once is enough: from then on it can only fail. */
  const again = new Set<string>();
  /** The URLs the daemon has told of, and how many times. */
  const told = new Map<string, number>();
  // Taken before the page can put something else in its place.
  const timings = win.performance?.getEntriesByType?.bind(win.performance);
  /** The URLs that scripts and links have had: theirs, not an `import()`'s. */
  const named = new Set<string>();
  /** The URLs of code that Vite's build has added links for. */
  const bundled = new Set<string>();
  /** The style sheets it has added and waits for. */
  const sheets = new Map<CodeElement, () => void>();
  /**
   * Whether a script has added an inline module since the last code was over.
   * Gecko reports what one needs just as it does an `import()`.
   */
  let inline = false;
  /** The script elements that have run or failed. */
  const ran = new WeakSet<object>();

  // An SVG element's `href` is no string: its script has the frames that
  // other code has.
  const bare = (url: unknown) => (typeof url === "string" ? url.split("#", 1)[0] : undefined);
  const elements = (names: string, url: string): CodeElement[] => {
    const all = doc?.querySelectorAll?.(names) ?? [];
    return Array.from(all).filter((e) => bare(e.src ?? e.href) === url);
  };
  const isNaming = (e: CodeElement) => e.localName === "script" || e.localName === "link";
  const name = (element: CodeElement) => {
    const url = bare(element.src ?? element.href);
    if (url) named.add(url);
  };
  /** Whether the page called `import()` for some code, as far as can be told. */
  const isCalled = ({ url, called }: Asked) =>
    bundled.has(bare(url)!) || (called && !named.has(bare(url)!));
  const isOver = (code: Asked) => {
    if (asked.delete(code)) code.end();
    if (asked.size === 0) inline = false;
  };
  /** Whether an import map gives a URL another one. */
  const isMapped = (url: string) =>
    Array.from(doc?.querySelectorAll?.("script[type=importmap]") ?? []).some((map) => {
      try {
        const { imports, scopes } = JSON.parse((map as CodeElement).textContent ?? "");
        const maps = [imports, ...Object.values(scopes ?? {})] as object[];
        const names = maps.flatMap((names) => Object.keys(names ?? {}));
        return names.some((name) => {
          if (!/^(\.{0,2}\/|[a-z][a-z\d+.-]*:)/i.test(name)) return false;
          const from = new URL(name, doc?.baseURI).href;
          return from === url || (from.endsWith("/") && url.startsWith(from));
        });
      } catch {
        return false;
      }
    });
  const after = (frames: number, then: () => void) => {
    if (frames === 0) then();
    else later(() => after(frames - 1, then));
  };

  // Hydration may be waiting for the code, and gives up only without any.
  const other = (reason: string) => !reason.startsWith(IMPORT) && reason !== HYDRATION;

  /**
   * Whether the browser has fetched a script since some code came that the
   * daemon has yet to tell of: what the code needs, it may be, and failed.
   */
  const isBehind = () => {
    const fetched = (timings?.("resource") ?? [])
      .map((one) => ({ file: bare(one.name)!, at: one.startTime, by: one.initiatorType }))
      .filter((one) => one.by === "script" || (one.by === "link" && bundled.has(one.file)));
    return [...asked].some((code) => {
      const own = isCalled(code) && fetched.find((one) => one.file === bare(code.url));
      if (!own) return false;
      const since = new Set(fetched.filter((one) => one.at >= own.at).map((one) => one.file));
      return [...since].some(
        (file) =>
          fetched.filter((one) => one.file === file).length > (told.get(file) ?? 0) &&
          (bundled.has(file) ||
            (!named.has(file) && elements("script, link", file).length === 0)),
      );
    });
  };
  /** Lets go of code that is there, once it has had `frames` with nothing else going on. */
  const letGo = (code: Asked, frames: number) => {
    let quiet = 0;
    const look = () => {
      if (!asked.has(code)) return;
      const coming = [...asked].some((one) => !one.there);
      quiet = coming || tracker.pending(other) ? 0 : quiet + 1;
      if (quiet >= frames) isOver(code);
      else later(look);
    };
    later(look);
  };
  const finish = (code: Asked) => {
    if (code.finishing) return;
    code.finishing = true;
    const { url } = code;
    const file = bare(url)!;
    if (elements("script", file).some((script) => !ran.has(script))) {
      letGo(code, AWAIT_FRAMES);
      return;
    }
    elements("script, link", file).forEach(name);
    const mayRun = isCalled(code) && !isMapped(url);
    if (!mayRun || code.broken || again.has(url)) {
      letGo(code, RUN_FRAMES);
      return;
    }
    again.add(url);
    const over = () => isOver(code);
    load(url).then(over, over);
    letGo(code, AWAIT_FRAMES);
  };

  /** Once every request is over: what one brings can ask for more. */
  let settling = false;
  const settle = () => {
    if (settling) return;
    settling = true;
    let frames = AWAIT_FRAMES;
    const look = () => {
      const all = [...asked];
      const there = sheets.size === 0 && all.every((code) => code.there);
      // Some it is never told of, such as a worker's.
      if (there && frames-- > 0 && isBehind()) {
        later(look);
        return;
      }
      settling = false;
      if (there) for (const code of all) finish(code);
    };
    after(RUN_FRAMES, look);
  };

  // What the HTML preloads holds up no load event, and nothing is asked for
  // when the page imports it on its way: nothing would be pending.
  const heardOf = new WeakSet<object>();
  const preloads = new Map<CodeElement, () => void>();
  /** Vite's links whose file the daemon has not told of, and whether the page had that already. */
  const untold = new Map<CodeElement, { file: string; had: () => boolean }>();
  const isPreloaded = (link: CodeElement) => {
    heardOf.add(link);
    preloads.get(link)?.();
    preloads.delete(link);
    untold.delete(link);
  };
  /**
   * A busy browser can tell the daemon of a request long after the page has
   * gone quiet. So the page waits for a link that Vite's build adds itself,
   * until the daemon tells of its import.
   */
  const awaitBundled = (link: CodeElement) => {
    const file = bare(link.href)!;
    const fetches = () =>
      (timings?.("resource") ?? []).filter((one) => bare(one.name) === file).length;
    const before = fetches();
    untold.set(link, { file, had: () => before > 0 && fetches() === before });
    preloads.set(link, tracker.begin(`preload GET ${file}`));
    after(PRELOAD_FRAMES, () => isPreloaded(link));
  };
  /** A link has its file, or never will. */
  const isFetched = (link: CodeElement) => {
    let frames = AWAIT_FRAMES;
    const look = () => {
      const waits = untold.get(link);
      // One that the page had already was not asked for: nobody tells of it.
      if (waits && !waits.had() && frames-- > 0) later(look);
      else isPreloaded(link);
    };
    if (untold.has(link)) after(RUN_FRAMES, look);
    else isPreloaded(link);
  };
  const awaitPreloads = () => {
    const links = doc?.querySelectorAll?.(
      ":is(link[rel=modulepreload], link[rel=preload][as=script]):not([href=''])",
    );
    for (const link of Array.from(links ?? []) as CodeElement[]) {
      // One for other screens, or of a kind that is no script, fetches nothing.
      const applies =
        (!link.media || win.matchMedia?.(link.media).matches !== false) &&
        (!link.type || /(java|ecma)script/i.test(link.type));
      // One that Vite's build added is waited for already.
      const known = heardOf.has(link) || preloads.has(link);
      if (known || !bare(link.href) || !applies) continue;
      preloads.set(link, tracker.begin(`preload GET ${bare(link.href)}`));
      after(PRELOAD_FRAMES, () => isPreloaded(link));
    }
  };
  win.addEventListener(
    "load",
    (e) => {
      if (doc && (e as { target?: unknown } | undefined)?.target === doc) awaitPreloads();
    },
    { capture: true },
  );

  /** A style sheet has loaded, or never will. */
  const isStyled = (link: CodeElement, loaded: boolean) => {
    const end = sheets.get(link);
    if (!end) return;
    sheets.delete(link);
    if (!loaded) bundled.clear();
    // The page's import comes right after this event, and before this one's.
    settle();
    after(RUN_FRAMES, end);
  };

  // An element's own word, wherever it is by now. One in a shadow root is
  // not heard, and has the frames that other code has.
  const heard = (e?: unknown) => {
    const { target: script, type } = (e ?? {}) as { target?: CodeElement; type?: string };
    if (!script || !isNaming(script)) return;
    name(script);
    isFetched(script);
    isStyled(script, type === "load");
    if (script.localName !== "script") return;
    ran.add(script);
    for (const code of asked) if (code.there && bare(code.url) === bare(script.src)) isOver(code);
  };
  onDocument(win, "load", heard);
  onDocument(win, "error", heard);
  // One can be taken out before it loads.
  if (doc && win.MutationObserver) {
    const observer = new win.MutationObserver((changes) => {
      for (const { addedNodes, removedNodes } of changes) {
        for (const node of Array.from(removedNodes)) {
          isPreloaded(node);
          isStyled(node, false);
        }
        for (const node of Array.from(addedNodes)) {
          if (!isNaming(node)) continue;
          name(node);
          const added = win.document?.readyState !== "loading" ? addedByVite(node) : undefined;
          if (added === "code") {
            bundled.add(bare(node.href)!);
            awaitBundled(node);
          }
          if (added === "style") {
            sheets.set(node, tracker.begin(`style sheet ${bare(node.href)}`));
          }
          if (node.type === "module" && !node.src && win.document?.readyState !== "loading") inline = true;
        }
      }
    });
    const observe = () => observer.observe(win.document as unknown as Node, { childList: true, subtree: true });
    observe();
    onNextPage(win, observe);
  }

  return {
    started(url, called) {
      const file = bare(url)!;
      told.set(file, (told.get(file) ?? 0) + 1);
      called &&= !(inline && isGecko(win));
      const end = tracker.begin(`${IMPORT}GET ${bare(url)}`);
      asked.add({ url, called, there: false, broken: false, finishing: false, end });
      for (const [link, one] of [...untold]) if (one.file === file) isPreloaded(link);
      // Said before the daemon has its answer, so it never takes the page for
      // idle in between.
      tracker.flush();
    },
    ended(url, loaded) {
      const code = [...asked].find((one) => !one.there && one.url === url);
      if (!code) return;
      if (!loaded) for (const other of asked) other.broken = true;
      code.there = true;
      const element = elements("script", bare(url)!);
      if (element.length > 0 && element.every((script) => ran.has(script))) isOver(code);
      settle();
    },
  };
}

/** How many tasks, each posted by the one before, are background work. */
export const TASK_HOPS = 1000;

/** How often the messages on their way are looked at. */
export const TASK_CHECK_MS = 500;

/** How many looks tasks can go on for before they are background work. */
export const TASK_CHECKS = 8;

/** The messages posted on one port of a channel, for the other. */
interface Posts {
  onTheirWay: number;
  /** Whether any has arrived since the last look, and the one before it. */
  arrived: boolean;
  overdue: boolean;
  /** Whether what is posted arrives nowhere the probe can see. */
  lost: boolean;
}

/** The tasks of a page. */
interface PageTasks {
  /** Runs something in a task of the probe's own. */
  task: (then: () => void) => void;
  /** Whether the page has posted itself a task that is waited for. */
  isAtWork: () => boolean;
}

/**
 * A message on its way between the two ports of a MessageChannel is how a
 * page gives itself a task that is not a timer: React renders, and runs the
 * effects that fetch, in tasks it posts this way. The page is busy with
 * "task" from the first message until one has arrived and its handler has
 * posted no other, on any channel.
 *
 * Tasks that go on and on are background work, as a polling timer is: the
 * page stops waiting for them until they have all fallen quiet.
 *
 * A port that nothing here listens to has been sent to a worker or a frame,
 * or is not in use, and is not waited for. One sent away after it had a
 * listener delivers nothing either: it is let go at the second look, until
 * something does arrive. `setTimeout` must not be tracked work.
 */
function trackTasks(
  win: IdleWindow,
  tracker: IdleTracker,
  setTimeout: (cb: () => void, ms: number) => unknown,
): PageTasks {
  const Native = win.MessageChannel;
  if (!Native) return { task: (then) => void setTimeout(then, 0), isAtWork: () => false };
  const probe = probeGlobal(win);
  if (probe.MessageChannel) return { task: taskQueue(win), isAtWork: () => false };
  probe.MessageChannel = Native;
  const task = taskQueue(win);

  const waiting = new Set<Posts>();
  let end: (() => void) | undefined;
  let background = false;
  let hops = 0;
  let checks = 0;
  let arrivedSincePost = false;
  let looking = false;

  const letGo = () => {
    end?.();
    end = undefined;
  };
  const done = (posts: Posts) => {
    posts.onTheirWay = 0;
    if (!waiting.delete(posts) || waiting.size > 0) return;
    letGo();
    background = false;
    hops = 0;
    checks = 0;
  };
  const look = () => {
    looking = true;
    setTimeout(() => {
      looking = false;
      for (const posts of [...waiting]) {
        // Looked at twice: a page that was held up delivers in between.
        if (posts.overdue && !posts.arrived) {
          posts.lost = true;
          done(posts);
        }
        posts.overdue = !posts.arrived;
        posts.arrived = false;
      }
      if (waiting.size === 0) return;
      if (++checks >= TASK_CHECKS) background = true;
      if (background) letGo();
      look();
    }, TASK_CHECK_MS);
  };
  const posted = (posts: Posts) => {
    posts.onTheirWay++;
    if (!waiting.has(posts)) {
      waiting.add(posts);
      posts.arrived = posts.overdue = false;
    }
    if (arrivedSincePost && ++hops >= TASK_HOPS) background = true;
    arrivedSincePost = false;
    if (background) letGo();
    else end ??= tracker.begin("task");
    if (!looking) look();
  };
  const arrived = (posts: Posts) => {
    posts.lost = false;
    if (!waiting.has(posts)) return;
    posts.arrived = arrivedSincePost = true;
    // Never below none: what a restored page still delivers is not counted.
    if (--posts.onTheirWay > 0) return;
    posts.onTheirWay = 0;
    task(() => {
      if (posts.onTheirWay === 0) done(posts);
    });
  };

  // Firefox drops what is on its way when it puts a page aside.
  win.addEventListener("pageshow", (e) => {
    if ((e as PageTransitionEvent | undefined)?.persisted) [...waiting].forEach(done);
  });

  /** Replaces a method of one port, out of sight. */
  const replace = (port: MessagePort, name: "postMessage" | "start" | "close", then: () => void) => {
    const native = port[name] as (...args: unknown[]) => void;
    const value = {
      [name](...args: unknown[]) {
        native.apply(port, args);
        then();
      },
    }[name];
    Object.defineProperty(port, name, { value, configurable: true, writable: true });
  };
  win.MessageChannel = new Proxy(Native, {
    construct(target, args, newTarget) {
      const channel = Reflect.construct(target, args, newTarget) as MessageChannel;
      const { port1, port2 } = channel;
      let closed = false;
      for (const [from, to] of [[port1, port2], [port2, port1]] as const) {
        const posts: Posts = { onTheirWay: 0, arrived: false, overdue: false, lost: false };
        let started = false;
        replace(from, "postMessage", () => {
          if (!closed && !posts.lost && (started || to.onmessage)) posted(posts);
        });
        replace(to, "start", () => (started = true));
        for (const port of [from, to]) {
          replace(port, "close", () => {
            closed = true;
            done(posts);
          });
        }
        // Heard before the page's own handler, which runs in the same task.
        to.addEventListener("message", () => arrived(posts));
      }
      return channel;
    },
  });
  return { task, isAtWork: () => end !== undefined };
}

/**
 * How many checks after its load event a frame that said it was loading has
 * said how it stands since. A frame with no probe never does.
 */
const REPORT_CHECKS = 3;

/**
 * What a page posts to a frame it added once that has loaded, and what the
 * frame's probe answers after it has reported to the top window. Nothing
 * else orders the frame's tasks and those of the page it is in. A frame of
 * the page's own origin is asked by a call (`ProbeGlobal.ask`) instead: if
 * the page writes the frame's document itself, the probe's listeners go,
 * and the frame's own would hear the question.
 */
const ASK = { spulAsk: true } as const;
const ANSWER = { spulAnswer: true } as const;

/**
 * How many checks a frame makes before it answers, for work that begins
 * some tasks after it has loaded, such as an observer's.
 */
const ANSWER_CHECKS = 3;

/** How long a frame has to answer. One with no probe never does. */
export const FRAME_ANSWER_MS = 500;

/**
 * How long a frame that was just added has to load. Nothing says that some
 * never will: one that `window.stop` stopped, say, or whose page set off
 * for a download before it had loaded. What a page that is slower to come
 * does is not waited for.
 */
export const FRAME_LOAD_MS = 2000;

/** What a frame reports that may never end if it does not load. */
const LOADING: ReadonlySet<string> = new Set([LOAD, "navigation"]);

/** The URLs a frame loads a page from. The rest go to other programs. */
const BRINGS_A_FRAME = /^(https?|blob|data|about|javascript):/i;

/** Calls `loaded` with a frame's window once its iframe element has loaded. */
function onFrameLoad(win: IdleWindow, loaded: (frame: IdleWindow) => void): void {
  // Load events do not bubble, but they pass the document while capturing.
  // They never reach the window, whose own load event is another.
  onDocument(win, "load", (e?: unknown) => {
    const frame = (e as { target?: { contentWindow?: unknown } } | undefined)?.target
      ?.contentWindow as IdleWindow | null | undefined;
    if (frame) loaded(frame);
  });
}

/**
 * Calls `then` once another document has taken the place of the window's: a
 * tab that the page opens keeps its window, and with it this probe, as its
 * first page comes. What listens on the window stays, but observers do not see
 * the new document, and frames asked for never come. Chrome does not tell the
 * window that such a page is parsed, only that it has loaded.
 */
function onNextPage(win: IdleWindow, then: () => void): void {
  const first = win.document;
  let over = false;
  const look = () => {
    if (over || win.document === first) return;
    over = true;
    then();
  };
  for (const type of ["DOMContentLoaded", "load"]) win.addEventListener(type, look, { capture: true });
}

/** Listens on the window's document, and on the one that takes its place. */
function onDocument(win: IdleWindow, type: string, heard: (e?: unknown) => void): void {
  const listen = () => win.document?.addEventListener?.(type, heard, { capture: true });
  listen();
  onNextPage(win, listen);
}

/** The probe of a frame that is of the page's own origin. */
function ownProbe(frame: IdleWindow): ProbeGlobal | undefined {
  try {
    return (frame as { __spulProbe?: ProbeGlobal }).__spulProbe;
  } catch {
    return undefined;
  }
}

/** Calls `heard` with each message of this kind that another window posts here. */
function onMessage(
  win: IdleWindow,
  kind: "spulAsk" | "spulAnswer",
  heard: (from: IdleWindow) => void,
): void {
  win.addEventListener(
    "message",
    (e?: unknown) => {
      const event = e as
        | { data?: Record<string, unknown> | null; source?: unknown; stopImmediatePropagation?: () => void }
        | undefined;
      if (event?.data?.[kind] !== true) return;
      event.stopImmediatePropagation?.();
      if (event.source) heard(event.source as IdleWindow);
    },
    { capture: true },
  );
}

/**
 * Keeps the page busy from when an iframe is added until it has loaded and
 * said how it stands, or for FRAME_ANSWER_MS after its load event, or
 * until the daemon says that no page is coming for it, or for FRAME_LOAD_MS.
 * That it reports does not end the wait: Firefox shows a blank page in it
 * first, whose probe has nothing to wait for. A lazy one may never load. An
 * iframe put back after it was removed has a new window, and so is a new
 * frame.
 */
function trackAddedFrames(
  win: IdleWindow,
  tracker: IdleTracker,
  later: (cb: () => void) => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
  gaveUp: (frame: object) => void,
): void {
  /** Those waited for so far, and those no longer. */
  const seen = new WeakSet<object>();
  const started = new WeakSet<object>();
  const added = () => Array.from(win.document?.getElementsByTagName?.("iframe") ?? []);
  const start = (frame: object) => {
    started.add(frame);
    tracker.recheck();
  };
  const loaded = (frame: IdleWindow) => {
    if (started.has(frame)) return;
    const iframe = added().find((one) => one.contentWindow === frame);
    if (iframe?.hasAttribute?.("sandbox") && !iframe.sandbox?.contains("allow-scripts")) {
      tracker.after(REPORT_CHECKS, () => start(frame));
      return;
    }
    const ask = ownProbe(frame)?.ask;
    // What the frame has just posted to the top window comes first.
    if (ask) ask(() => tracker.after(1, () => start(frame)));
    else frame.postMessage?.(ASK, "*");
    setTimeout(() => start(frame), FRAME_ANSWER_MS);
  };
  onMessage(win, "spulAnswer", start);
  // The load events of those in a page that has loaded are past.
  if (win.document?.readyState === "complete") {
    for (const { contentWindow } of added()) if (contentWindow) started.add(contentWindow);
  }
  tracker.addCheck(() => {
    const reasons: string[] = [];
    for (const iframe of added()) {
      const { contentWindow: frame, loading, src } = iframe;
      if (!frame || started.has(frame) || loading === "lazy") continue;
      if (src && !BRINGS_A_FRAME.test(src)) continue;
      if (!seen.has(frame)) {
        seen.add(frame);
        setTimeout(() => {
          if (started.has(frame)) return;
          gaveUp(frame);
          start(frame);
        }, FRAME_LOAD_MS);
        // The document's own listener goes when the page writes it anew.
        iframe.addEventListener?.("load", () => loaded(frame as IdleWindow));
      }
      reasons.push(`iframe ${shortened(src || "about:blank")}`);
    }
    // Nothing is heard of one that is removed: look again next frame.
    if (reasons.length > 0) later(() => tracker.recheck());
    return reasons;
  });
  onFrameLoad(win, loaded);
  // A download, say, or an answer with nothing in it.
  tracker.onStaying((url) => {
    for (const { contentWindow, src } of added()) {
      if (contentWindow && src === url) start(contentWindow);
    }
  });
}

/** Inputs that commit something, as opposed to a bare pointer move. */
const COMMITTING_INPUTS = ["pointerdown", "keydown", "wheel"];

/**
 * How long a form that has gathered its data, a clicked link or a move in
 * the history has to set off.
 */
export const SETTING_OFF_MS = 64;

/**
 * How long a move in the history has if there is a page to move to. It
 * nearly always sets off, however long a busy browser takes. It may not if
 * the page asks to stay or moves again, or if the move is a frame's.
 */
export const MOVING_MS = 1000;

/**
 * The URLs a page can be left for. Browsers block the rest (`data:`), or
 * hand them to another program (`mailto:`).
 */
const BRINGS_A_PAGE = /^(https?|file|blob|about):/i;

/** How many quiet frames a wheel that has scrolled nothing stays pending. */
export const WHEEL_FRAMES = 2;

/** How long after a finger lifts its click may come, in real time. */
export const CLICK_AFTER_TOUCH_MS = 1000;

/**
 * How many frames a wheel that should scroll something stays pending
 * before its scroll starts. Under load Firefox can start the scroll
 * several frames after the wheel event.
 */
export const WHEEL_SCROLL_FRAMES = 60;

/** In Gecko, how many frames without a scroll event end a scroll. */
export const SCROLL_QUIET_FRAMES = 5;

/** The pending work of waiting for a file. */
const DOWNLOAD = "download";

/** Whether the page runs in Gecko (Firefox), which knows -moz- properties. */
function isGecko(win: IdleWindow): boolean {
  return win.CSS?.supports?.("-moz-appearance", "none") === true;
}

/** What a frame's probe posts to the top window for each committing input. */
const FORWARDED_INPUT = { spulInput: true } as const;

function isForwardedInput(data: unknown): boolean {
  return (
    typeof data === "object" &&
    data !== null &&
    (data as Record<string, unknown>)["spulInput"] === true
  );
}

/** What a frame has pending, and when its next soon timer falls due. */
interface FrameState {
  reasons: string[];
  due?: number | undefined;
}

/** A frame's state, as it posts it to the top window. */
function frameState(data: unknown): FrameState | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const { spulFrame: reasons, soon_due_ms: due } = data as Record<string, unknown>;
  if (!Array.isArray(reasons) || !reasons.every((r) => typeof r === "string")) return undefined;
  return { reasons: reasons as string[], due: typeof due === "number" ? due : undefined };
}

/** What a frame's probe says that is no work of the frame's. */
function frameSays(data: unknown): Said | undefined {
  if (typeof data !== "object" || data === null) return undefined;
  const said = (data as Record<string, unknown>)["spulSays"] as Partial<Said> | undefined;
  if (said?.type === "log" && typeof said.text === "string") {
    return { type: "log", level: "warn", text: said.text };
  }
  return said?.type === "hydration.unknown" && typeof said.framework === "string"
    ? { type: said.type, framework: said.framework, detail: String(said.detail) }
    : undefined;
}

/** In the top window: passes on what its frames say. */
function hearFrames(win: IdleWindow, tracker: IdleTracker): void {
  win.addEventListener(
    "message",
    (e?: unknown) => {
      const event = e as { data?: unknown; stopImmediatePropagation?: () => void } | undefined;
      const said = frameSays(event?.data);
      if (!said) return;
      event?.stopImmediatePropagation?.();
      tracker.say(said);
    },
    { capture: true },
  );
}

/** The top window, as a frame sees it: only postMessage is reachable. */
export interface TopWindow {
  postMessage(data: unknown, origin: string): void;
}

/**
 * The `send` for a tracker in a frame, which never uses the shared channel.
 * An input mark becomes `{spulInput: true}`, which the top marks as its
 * own input; every other report becomes `{spulFrame: reasons}`, the
 * frame's pending work, empty when it is quiet, with its `soon_due_ms`. Posting works across
 * origins. If the top's probe is not installed (mid-navigation), the post
 * is lost.
 */
export function frameSender(top: TopWindow): (m: IdleMessage) => void {
  return (m) => {
    if (m.type !== "busy" && m.type !== "idle") {
      top.postMessage({ spulSays: m }, "*");
      return;
    }
    const mark = m.type === "busy" && m.reasons.length === 1 && m.reasons[0] === INPUT;
    const soon = m.soon_due_ms === undefined ? {} : { soon_due_ms: m.soon_due_ms };
    top.postMessage(
      mark ? FORWARDED_INPUT : { spulFrame: m.type === "busy" ? m.reasons : [], ...soon },
      "*",
    );
  };
}

/**
 * In the top window: the work each frame has reported, by the frame's
 * window, which stays the same when the frame navigates. A frame is busy
 * with "input" from its input mark until it reports what that input
 * started, so the top cannot go idle in between. A removed frame's window
 * is closed and is forgotten. When an iframe element has loaded, its
 * frame's "load" and "navigation" end, as they do for one the returned
 * function gives up on: a frame that may not run scripts
 * (sandbox without allow-scripts), or that shows a page the probe never
 * reaches (an error page, a PDF), says nothing more. `later` must not be
 * tracked work, or looking again would itself be pending.
 */
function trackFrames(
  win: IdleWindow,
  tracker: IdleTracker,
  later: (cb: () => void) => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
): (frame: object) => void {
  const frames = new Map<IdleWindow, FrameState>();
  /** Those whose load is not waited for, as it may never end. */
  const unloaded = new WeakSet<object>();
  const note = (frame: IdleWindow, state: FrameState) => {
    const reasons = unloaded.has(frame) ? state.reasons.filter((r) => !LOADING.has(r)) : state.reasons;
    if (reasons.length > 0 || state.due !== undefined) frames.set(frame, { ...state, reasons });
    else frames.delete(frame);
  };
  const drop = (frame: object) => {
    unloaded.add(frame);
    const state = frames.get(frame as IdleWindow);
    if (state) note(frame as IdleWindow, state);
    tracker.recheck();
  };
  tracker.addCheck(() => {
    const reasons: string[] = [];
    for (const [frame, state] of frames) {
      if (frame.closed) frames.delete(frame);
      else reasons.push(...state.reasons.map((r) => `frame ${r}`));
    }
    // A frame says nothing when it is removed: look again next frame.
    if (reasons.length > 0) later(() => tracker.recheck());
    return reasons;
  });
  // The check above has just let go of the frames that were removed.
  tracker.addSoon(() => {
    const due = [...frames.values()].flatMap((state) => state.due ?? []);
    return due.length > 0 ? Math.min(...due) : undefined;
  });
  win.addEventListener(
    "message",
    (e?: unknown) => {
      const event = e as
        | { data?: unknown; source?: unknown; stopImmediatePropagation?: () => void }
        | undefined;
      const source = event?.source as IdleWindow | null | undefined;
      const fromFrame = typeof source === "object" && source !== null && source !== win;
      if (isForwardedInput(event?.data)) {
        event?.stopImmediatePropagation?.();
        if (fromFrame) frames.set(source, { reasons: [INPUT] });
        tracker.input();
        return;
      }
      const state = frameState(event?.data);
      if (state === undefined) return;
      event?.stopImmediatePropagation?.();
      if (!fromFrame) return;
      note(source, state);
      // A page leaves once the next one is there, which soon speaks up if
      // it has a probe and is not stopped.
      if (state.reasons.includes("navigation")) {
        setTimeout(() => {
          if (frames.get(source)?.reasons === state.reasons) drop(source);
        }, FRAME_LOAD_MS);
      }
      // Work is said at once: the daemon may have told the frame of it, and
      // now asks this page what is left.
      if (state.reasons.length > 0) tracker.flush();
      else tracker.recheck();
    },
    { capture: true },
  );
  onFrameLoad(win, (frame) => {
    unloaded.delete(frame);
    const state = frames.get(frame);
    if (!state) return;
    tracker.after(REPORT_CHECKS, () => {
      // It has said since how it stands.
      if (frames.get(frame) !== state) return;
      // After "navigation", everything pending was the old page's.
      const left: FrameState = state.reasons.includes("navigation")
        ? { reasons: [] }
        : { ...state, reasons: state.reasons.filter((r) => r !== LOAD) };
      note(frame, left);
      tracker.recheck();
    });
  });
  return drop;
}

/** How often a page waiting for a frame looks whether it was hidden. */
const HIDDEN_CHECK_MS = 50;

/**
 * Runs a callback at the next frame, or once the page turns out to be
 * hidden: Chrome then runs no more frames, and the one asked for would come
 * only when the page is shown again. A timer looks, because Chrome does not
 * always fire `visibilitychange` when it hides a page.
 */
export function nextFrame(
  win: Pick<IdleWindow, "document">,
  raf: (cb: (t: number) => void) => number,
  setTimeout: (cb: () => void, ms: number) => unknown,
): (cb: () => void) => void {
  return (cb) => {
    let waiting = true;
    const run = () => {
      if (!waiting) return;
      waiting = false;
      cb();
    };
    const look = () => {
      if (!waiting) return;
      if (win.document?.hidden) run();
      else setTimeout(look, HIDDEN_CHECK_MS);
    };
    raf(run);
    setTimeout(look, HIDDEN_CHECK_MS);
  };
}

/**
 * Instruments a window so the tracker sees its pending work. Run it before
 * any page script, from the preload script. `load` imports a module. Returns
 * what to tell of the code that the page asks for (see `trackCode`).
 */
export function installIdle(
  target: Window,
  tracker: IdleTracker,
  load: (url: string) => Promise<unknown> = (url) => import(url),
): Code {
  const win = target as unknown as IdleWindow;
  const isChild = win.top !== undefined && win.top !== target;
  probeGlobal(target).late = (win.document?.scripts?.length ?? 0) > 0;
  // Under a virtual clock the clock probe owns timers and frames: it
  // reports "timer" while one is due now, and the rest wait for the clock.
  // Its preload may run before or after this one (see ClockLink).
  const clock = clockLink(target);
  clock.changed = () => tracker.recheck();
  // Only the top document marks an advance (spec/probe.md, "clock"): a
  // frame reports only what the advance left pending.
  clock.mark = isChild ? () => tracker.recheck() : (reason) => tracker.mark(reason);
  clock.settled = isChild ? () => tracker.flush() : () => {};
  tracker.addCheck(() => clock.reasons());
  tracker.addSoon(() => clock.soonDue());
  const virtual = clock.virtual;
  const raf = clock.native?.requestAnimationFrame ?? win.requestAnimationFrame.bind(win);
  trackFiles(target, tracker);

  // Every fresh probe marks its page, even one that has already loaded:
  // the daemon waits for the mark after each navigation. A frame's load is
  // only pending work, reported from a task like the rest: a frame that may
  // not run scripts runs the probe but no tasks, and must post nothing.
  if (win.document?.readyState !== undefined) {
    const end = isChild ? tracker.begin(LOAD) : tracker.loading();
    // Between two pages Firefox can show a blank one for a moment, loaded
    // from the start and with no address yet. It stays busy: the page the
    // daemon waits for is still to come, and only a hidden one is quick
    // enough to say it is idle before it goes.
    const passing = !isChild && win.location?.href === "";
    const loaded = () => {
      end();
      // Said at once, as the page this frame is in soon stops waiting for it,
      // and even if there is nothing: the frame's last page may have said
      // that it was leaving.
      if (isChild) tracker.report();
    };
    if (BROWSERS_OWN.test(win.document.documentURI ?? "")) {
      const shown = () => {
        loaded();
        tracker.ignore();
      };
      if (win.document.readyState === "loading") win.addEventListener("DOMContentLoaded", shown, { once: true });
      else shown();
    } else if (win.document.readyState !== "complete") {
      win.addEventListener("load", loaded, { once: true });
      // A page that was stopped is complete, but no load event follows.
      if (isChild) {
        win.document.addEventListener?.("readystatechange", () => {
          if (win.document?.readyState === "complete") tracker.after(1, loaded);
        });
      }
    } else if (!passing) end();
  }

  // The frame that the next check waits for went with the old page.
  onNextPage(win, () => tracker.restart());

  const setTimeout = clock.native?.setTimeout ?? win.setTimeout.bind(win);
  const clearTimeout = clock.native?.clearTimeout ?? win.clearTimeout.bind(win);
  const { task, isAtWork: hasTasks } = trackTasks(win, tracker, setTimeout);
  trackDialogs(target, tracker, setTimeout);
  // Under a real clock nothing tells a timer due now from one due later.
  const isAtWork = () => hasTasks() || (clock.virtual && clock.reasons().length > 0);
  const answers = new Answers(() => win.document?.baseURI, task, isAtWork, setTimeout);
  registerAnswers(probeGlobal(target), answers);
  trackScripts(win, answers);

  const fetch = win.fetch;
  if (fetch) {
    win.fetch = function (input, init) {
      const { method, url } = requested(input, init);
      const what = `${method} ${url}`;
      const end = tracker.begin(`fetch ${what}`);
      const joinChain = clock.carry();
      const signal = init?.signal ?? (input as { signal?: AbortSignal } | null)?.signal;
      // The browser never tells of one that is given up on before it is made.
      const taking = signal?.aborted ? undefined : answers.asks(method, url);
      try {
        return fetch.call(win, input, init).then(
          (r) => {
            joinChain();
            trackBody(r, { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing: new Set() });
            taking?.answered();
            end();
            return r;
          },
          (e: unknown) => {
            if (signal?.aborted) taking?.dropped();
            else {
              joinChain();
              taking?.answered();
            }
            end();
            throw e;
          },
        );
      } catch (e) {
        taking?.dropped();
        end();
        throw e;
      }
    };
  }

  const xhr = win.XMLHttpRequest?.prototype;
  if (xhr) {
    const open = xhr.open;
    const send = xhr.send;
    const abort = xhr.abort;
    const what = new WeakMap<XMLHttpRequest, { method: string; url: string }>();
    /** Those on their way, and those listened to. */
    const joins = new WeakMap<XMLHttpRequest, () => void>();
    const takings = new WeakMap<XMLHttpRequest, Taking>();
    const heard = new WeakSet<XMLHttpRequest>();
    // The first event of the task that brings an answer.
    const answered = function (this: XMLHttpRequest) {
      if (this.readyState !== 4) return;
      joins.get(this)?.();
      joins.delete(this);
    };
    xhr.open = function (this: XMLHttpRequest, ...args: unknown[]) {
      what.set(this, { method: String(args[0]).toUpperCase(), url: String(args[1]) });
      joins.delete(this);
      // It gives up on the last one, if that is still under way.
      takings.get(this)?.dropped();
      // Listeners run in the order they came, so these come early.
      if (!heard.has(this)) {
        this.addEventListener("readystatechange", answered);
        this.addEventListener("loadend", () => takings.get(this)?.answered());
      }
      heard.add(this);
      return (open as (...a: unknown[]) => void).apply(this, args);
    } as typeof xhr.open;
    xhr.abort = function (this: XMLHttpRequest) {
      joins.delete(this);
      takings.get(this)?.dropped();
      return abort.call(this);
    };
    xhr.send = function (this: XMLHttpRequest, body?: Document | XMLHttpRequestBodyInit | null) {
      const { method, url } = what.get(this) ?? {};
      const end = tracker.begin(`xhr ${method ? `${method} ${url}` : "request"}`);
      this.addEventListener("loadend", end, { once: true });
      const before = takings.get(this);
      const taking = method ? answers.asks(method, url!) : undefined;
      if (taking) takings.set(this, taking);
      joins.set(this, clock.carry());
      try {
        return send.call(this, body);
      } catch (e) {
        // A synchronous one has failed, or one is still under way.
        taking?.answered();
        if (before) takings.set(this, before);
        end();
        throw e;
      }
    };
  }

  // Looks again after the next frame, untracked. Chrome runs no animation
  // frames in a hidden page, nor in a hidden cross-origin frame, so a frame
  // and a hidden page use a short timer instead.
  const frame = nextFrame(win, raf, setTimeout);
  const later = (cb: () => void) =>
    isChild || win.document?.hidden ? void setTimeout(cb, 16) : frame(cb);
  /** The inputs so far, while what the page starts is not waited for: up to the next. */
  let aside: number | undefined;
  if (!virtual) trackTimers(win, tracker, setTimeout, clearTimeout, raf, frame, () => aside === tracker.marks);

  trackWorkers(win, {
    begin: (reason) => tracker.begin(reason),
    inputs: () => tracker.marks,
    aside: () => {
      if (aside === undefined) task(() => (aside = undefined));
      aside = tracker.marks;
    },
    task,
    setTimeout,
  });
  trackImages(win, tracker, later, setTimeout);

  const getAnimations = win.document?.getAnimations;
  if (getAnimations) {
    tracker.addCheck(() => {
      // The virtual clock pauses animations and moves them itself, and a
      // hidden page draws none.
      if (clock.virtual || win.document?.hidden) return [];
      const running = (win.document?.getAnimations?.() ?? []).some(
        (a) =>
          a.playState === "running" &&
          Number.isFinite(a.effect?.getComputedTiming?.().iterations ?? 1),
      );
      // Animations say nothing when they end: look again next frame.
      if (running) later(() => tracker.recheck());
      return running ? ["animation"] : [];
    });
  }
  // A frame may show what is no HTML page.
  if (typeof target.document?.getElementById === "function") {
    trackHydration(target, {
      pending: (which) => tracker.pending(which),
      addCheck: (check) => tracker.addCheck(check),
      recheck: () => tracker.recheck(),
      later,
      warn: (text) => tracker.say({ type: "log", level: "warn", text }),
      unknown: (framework, detail) => tracker.say({ type: "hydration.unknown", framework, detail }),
      onNextPage: (then) => onNextPage(win, then),
    });
  }
  if (!isChild) hearFrames(win, tracker);
  const code = trackCode(win, tracker, later, load);
  installInputs(win, tracker, isChild, later, setTimeout);
  return code;
}

/**
 * Real-clock timers and animation frames: one due within TIMER_HORIZON_MS,
 * or a frame requested outside a frame, is pending until it runs.
 */
function trackTimers(
  win: IdleWindow,
  tracker: IdleTracker,
  setTimeout: (cb: () => void, ms?: number) => number,
  clearTimeout: (id: number | undefined) => void,
  raf: (cb: (t: number) => void) => number,
  frame: (cb: () => void) => void,
  aside: () => boolean,
): void {
  const timers = new Map<number, () => void>();
  let inTimer = false;
  // Whether what runs was asked for aside.
  let isAside = false;
  const asAside =
    <A extends unknown[]>(cb: (...args: A) => void) =>
    (...args: A) => {
      isAside = true;
      try {
        cb(...args);
      } finally {
        isAside = false;
      }
    };
  const nativeSetTimeout = setTimeout as (cb: unknown, ms?: number, ...args: unknown[]) => number;
  win.setTimeout = (cb: unknown, ms?: number, ...args: unknown[]) => {
    const delay = Number(ms ?? 0) || 0;
    if (typeof cb !== "function" || delay > TIMER_HORIZON_MS || inTimer) {
      return nativeSetTimeout(cb, ms, ...args);
    }
    if (isAside || aside()) {
      return nativeSetTimeout(asAside(cb as (...a: unknown[]) => void), ms, ...args);
    }
    const end = tracker.begin(`timer ${delay}ms`);
    const id = nativeSetTimeout(
      (...a: unknown[]) => {
        timers.delete(id);
        inTimer = true;
        try {
          (cb as (...a: unknown[]) => void)(...a);
        } finally {
          inTimer = false;
          end();
        }
      },
      ms,
      ...args,
    );
    timers.set(id, end);
    return id;
  };
  win.clearTimeout = (id) => {
    if (id !== undefined) {
      timers.get(id)?.();
      timers.delete(id);
    }
    clearTimeout(id);
  };

  const cancelAnimationFrame = win.cancelAnimationFrame.bind(win);
  const frames = new Map<number, () => void>();
  let inFrame = false;
  win.requestAnimationFrame = (cb) => {
    if (inFrame) return raf(cb);
    if (isAside || aside()) return raf(asAside(cb));
    const end = tracker.begin("render");
    const id = raf((t) => {
      frames.delete(id);
      inFrame = true;
      try {
        cb(t);
      } finally {
        inFrame = false;
        end();
      }
    });
    frames.set(id, end);
    // Asked for after the page's own, so in the same frame it comes later.
    frame(end);
    return id;
  };
  win.cancelAnimationFrame = (id) => {
    frames.get(id)?.();
    frames.delete(id);
    cancelAnimationFrame(id);
  };
}

/** How many downloads Chrome starts for a page before it looks at the time. */
const BURST = 10;

/**
 * Says of each file that a page downloads whether Chrome leaves it out, which
 * it tells nobody. It counts as `LocalFrame::ShouldThrottleDownload` does:
 * after ten, no more until a second has passed since the first.
 */
function downloadLimit(): (at: number) => boolean {
  let count = 0;
  let first = 0;
  return (at) => {
    if (count >= BURST) {
      if (at - first <= 1000) return true;
      count = 0;
    }
    if (count++ === 0) first = at;
    return false;
  };
}

/**
 * The page is busy from the moment it sets off for another one: it goes on
 * running until the server answers, with nothing else pending. It hears of
 * a navigation that was aborted or that it handles itself, but not of one
 * that brings no page (a download, a 204), which the daemon passes on, for
 * a download once the browser has the file.
 *
 * `setTimeout` must not be tracked work, and must run in a hidden page: a
 * form that opens a tab hides this one.
 *
 * A frame says "leaving" until it goes, and "navigation" from then on: the
 * page around it waits for the server as long as it takes, but only
 * FRAME_LOAD_MS for a page to speak up in the place of one that has gone.
 */
function trackLeaving(
  win: IdleWindow,
  tracker: IdleTracker,
  setTimeout: (cb: () => void, ms: number) => unknown,
  isChild: boolean,
): void {
  const navigation = win.navigation;
  if (!navigation) return;
  let settingOff: (() => void) | undefined;
  const leaving = new WeakMap<object, () => void>();
  const leftOut = isGecko(win) ? () => false : downloadLimit();
  navigation.addEventListener("navigate", (e) => {
    if (e.destination.sameDocument) {
      // A link to a fragment has arrived; a script's `pushState` says
      // nothing of where the link or form it runs for is going.
      if (e.hashChange) settingOff?.();
      // A page can cancel a move back, which then says no more.
      else if (e.navigationType === "traverse") {
        e.signal.addEventListener("abort", () => settingOff?.());
      }
      return;
    }
    settingOff?.();
    const downloads = typeof e.downloadRequest === "string";
    if (!downloads && !BRINGS_A_PAGE.test(e.destination.url)) return;
    if (downloads && leftOut(e.timeStamp)) {
      win.console?.warn(
        `Chrome saves at most ${BURST} files that a page downloads within a second. It left out ${e.destination.url}`,
      );
      return;
    }
    // One that this one replaces hears that it was aborted.
    const away = isChild ? "leaving" : "navigation";
    const over = tracker.leaving(e.destination.url, downloads ? DOWNLOAD : away);
    leaving.set(e, over);
    e.signal.addEventListener("abort", () => {
      // Firefox says so of every download, and saves it all the same.
      if (!downloads || e.defaultPrevented) over();
    });
  });
  // A page that takes the navigation over is not leaving. What its handler
  // starts is tracked like any other work.
  const event = win.NavigateEvent?.prototype;
  const intercept = event?.intercept;
  if (event && intercept) {
    event.intercept = function (this: object, ...options: unknown[]) {
      intercept.apply(this, options);
      leaving.get(this)?.();
    };
  }
  // From here on installInputs holds the page, until it is shown again.
  win.addEventListener(
    "pagehide",
    () => {
      settingOff?.();
      tracker.staying();
    },
    { capture: true, passive: true },
  );

  // A form gathers its data at once, and a link hears its click, but the
  // browser can set off in a later task, and the page go idle in between.
  // Neither has to lead anywhere, so the wait for that task is short.
  const mayLeave = (reason: string, ms = SETTING_OFF_MS) => {
    settingOff?.();
    const end = tracker.begin(reason);
    const mine = () => {
      end();
      if (settingOff === mine) settingOff = undefined;
    };
    settingOff = mine;
    // Counted from the next task: a handler can take its time.
    setTimeout(() => setTimeout(mine, ms), 0);
    return mine;
  };
  // A move in the history sets off in a later task, if there is a page
  // there. One of another origin is not known of.
  for (const [target, names] of [
    [win.History?.prototype, ["back", "forward", "go"]],
    [win.Navigation?.prototype, ["back", "forward", "traverseTo"]],
  ] as const) {
    for (const name of names) {
      const move = target?.[name];
      if (!target || !move) continue;
      target[name] = function (this: unknown, ...args: unknown[]) {
        mayLeave("history", hasPage(navigation, name, args[0]) ? MOVING_MS : SETTING_OFF_MS);
        return move.apply(this, args);
      };
    }
  }
  const capture = { capture: true, passive: true };
  // A move within the document has arrived.
  win.addEventListener("popstate", () => settingOff?.(), capture);
  win.addEventListener("formdata", () => void mayLeave("form"), capture);
  win.addEventListener(
    "click",
    (e?: unknown) => {
      const click = e as { composedPath: () => unknown[]; defaultPrevented: boolean } | undefined;
      if (!click?.composedPath().some(isLinkHere)) return;
      const stayHere = mayLeave("link");
      // Once every handler has run: most apps handle their links themselves.
      setTimeout(() => {
        if (click.defaultPrevented) stayHere();
      }, 0);
    },
    capture,
  );
}

/**
 * The page is busy from when it opens a tab until the daemon knows of the tab,
 * which the browser tells it a moment later. A frame's holds the page around
 * it. `setTimeout` must run in a hidden page: the new tab hides this one.
 */
function trackTabs(
  win: IdleWindow,
  tracker: IdleTracker,
  setTimeout: (cb: () => void, ms: number) => unknown,
): void {
  const holds: Array<() => void> = [];
  const opening = () => {
    const end = tracker.begin("tab");
    const mine = () => {
      const at = holds.indexOf(mine);
      if (at < 0) return;
      holds.splice(at, 1);
      end();
    };
    holds.push(mine);
    setTimeout(mine, OPENING_MS);
    return mine;
  };
  probeGlobal(win).handlers["tab.opened"] = () => {
    holds[0]?.();
    return null;
  };
  // Once every handler has run: an app can take a link or a form over.
  const unlessTakenOver = (event: { defaultPrevented: boolean }) => {
    const over = opening();
    setTimeout(() => {
      if (event.defaultPrevented) over();
    }, 0);
  };
  const capture = { capture: true, passive: true };
  win.addEventListener(
    "click",
    (e?: unknown) => {
      const click = e as { composedPath: () => unknown[]; defaultPrevented: boolean } | undefined;
      const link = click?.composedPath().find(isLink);
      if (click && link && !link.hasAttribute?.("download") && opensTab(win, link.target)) unlessTakenOver(click);
    },
    capture,
  );
  win.addEventListener(
    "submit",
    (e?: unknown) => {
      const submit = e as
        | { target?: { target?: unknown }; submitter?: { getAttribute?: (name: string) => string | null } | null; defaultPrevented: boolean }
        | undefined;
      const target = submit?.submitter?.getAttribute?.("formtarget") ?? submit?.target?.target;
      if (submit && opensTab(win, target)) unlessTakenOver(submit);
    },
    capture,
  );
  const open = win.open;
  if (!open) return;
  const known = new WeakSet<object>();
  win.open = function (this: unknown, ...args: unknown[]) {
    const opened = open.apply(this, args) as { parent?: unknown } | null;
    // One that is cut off from its opener is not said to be there.
    const isCutOff = !opened && /\b(noopener|noreferrer)\b/.test(String(args[2] ?? ""));
    const isNew = opened && !known.has(opened) && opened.parent === opened && opened !== (win.top as unknown);
    if (opened) known.add(opened);
    if (isCutOff || isNew) opening();
    return opened;
  };
}

/** How long a tab has to open: a browser can refuse, and the page is not told. */
export const OPENING_MS = 1000;

interface Link {
  localName?: string;
  target?: unknown;
  hasAttribute?: (name: string) => boolean;
}

function isLink(n: unknown): n is Link {
  const { localName, hasAttribute } = n as Link;
  return (localName === "a" || localName === "area") && !!hasAttribute?.call(n, "href");
}

/** Whether this target of a link or form is a window that is not there yet, as far as the page can tell. */
function opensTab(win: IdleWindow, target: unknown): boolean {
  const base = () => (win.document?.querySelector?.("base[target]") as { target?: string } | null | undefined)?.target;
  const name = (typeof target === "string" && target) || base() || "_self";
  if (/^_(self|top|parent)$/i.test(name)) return false;
  if (/^_blank$/i.test(name)) return true;
  // A window or frame of that name may be there already: this page or one
  // around it, or a frame in either. Those of another site do not say.
  for (let w: IdleWindow | undefined = win; w; w = w.parent === w ? undefined : (w.parent as IdleWindow | undefined)) {
    try {
      if (w.name === name) return false;
      const frames = Array.from(w.document?.querySelectorAll?.("iframe, frame") ?? []) as Array<{ name?: string }>;
      if (frames.some((frame) => frame.name === name)) return false;
    } catch {
      continue;
    }
  }
  return true;
}

/** Whether a node of a click's path is a link that opens, or downloads, in this window. */
function isLinkHere(n: unknown): boolean {
  const link = n as { localName?: string; target?: unknown; hasAttribute?: (name: string) => boolean };
  if (link.localName !== "a" && link.localName !== "area") return false;
  if (!link.hasAttribute?.("href")) return false;
  return typeof link.target !== "string" || /^(_self|_top|_parent)?$/i.test(link.target);
}

/** Whether a pointer event is of a person's finger. */
function byFinger(e: unknown): boolean {
  const pointer = e as { pointerType?: string; isTrusted?: boolean } | undefined;
  return pointer?.pointerType === "touch" && pointer.isTrusted !== false;
}

/**
 * Inputs, scrolling, frames and navigation: everything the idle probe
 * watches that is not a timer.
 */
function installInputs(
  win: IdleWindow,
  tracker: IdleTracker,
  isChild: boolean,
  later: (cb: () => void) => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
): void {
  const capture = { capture: true, passive: true };
  for (const type of COMMITTING_INPUTS) {
    win.addEventListener(
      type,
      (e?: unknown) => {
        // The daemon counts marks against the inputs it sent, and the
        // browser trusts those: an event the page dispatches is not one.
        if ((e as { isTrusted?: boolean } | undefined)?.isTrusted !== false) tracker.input();
      },
      capture,
    );
  }
  trackTabs(win, tracker, setTimeout);
  trackLeaving(win, tracker, setTimeout, isChild);
  // Frames post their inputs and their work here, to be counted as ours.
  if (!isChild) {
    trackAddedFrames(win, tracker, later, setTimeout, trackFrames(win, tracker, later, setTimeout));
  } else {
    const ask = (answered: () => void) =>
      tracker.after(ANSWER_CHECKS, () => {
        tracker.report();
        answered();
      });
    probeGlobal(win).ask = ask;
    onMessage(win, "spulAsk", (page) => ask(() => page.postMessage?.(ANSWER, "*")));
    // What those within it report goes to the top.
    trackAddedFrames(win, tracker, later, setTimeout, () => {});
  }
  // A pressed button or key is pending until released, so idle cannot
  // fall between pointerdown and the click, or keydown and keyup.
  // One released after the page has gone is released on the next page.
  const held = (press: string, releases: string[], reason: string, pressed = () => {}) => {
    let release: (() => void) | undefined;
    const released = () => {
      release?.();
      release = undefined;
    };
    win.addEventListener(
      press,
      () => {
        release ??= tracker.begin(reason);
        pressed();
      },
      capture,
    );
    for (const type of releases) win.addEventListener(type, released, capture);
    return released;
  };
  // The browser makes the click of a finger only once it has lifted, in tasks
  // of its own: it is pending until that click. A page that cancels the touch
  // gets none, and nor does one whose finger moved: hence the limit.
  let finger: { end: () => void; clicks: boolean } | undefined;
  const lift = () => {
    finger?.end();
    finger = undefined;
  };
  win.addEventListener(
    "pointerdown",
    (e?: unknown) => {
      if (byFinger(e)) finger ??= { end: tracker.begin("touch"), clicks: true };
    },
    capture,
  );
  for (const type of ["touchstart", "touchend"]) {
    win.addEventListener(
      type,
      (e?: unknown) => {
        const touched = finger;
        if (!touched) return;
        // Once every handler has run.
        setTimeout(() => {
          if (cancelled(e)) touched.clicks = false;
          if (type === "touchend" && !touched.clicks && finger === touched) lift();
        }, 0);
        if (type === "touchend") {
          setTimeout(() => {
            if (finger === touched) lift();
          }, CLICK_AFTER_TOUCH_MS);
        }
      },
      capture,
    );
  }
  win.addEventListener(
    "click",
    (e?: unknown) => {
      if ((e as { isTrusted?: boolean } | undefined)?.isTrusted !== false) lift();
    },
    capture,
  );
  for (const type of ["pointercancel", "pagehide"]) win.addEventListener(type, lift, capture);
  const newPress = trackDrags(win as unknown as Window, probeGlobal(win), tracker, () => letGo(), setTimeout);
  const letGo = held("pointerdown", ["pointerup", "pointercancel", "pagehide"], "pointer pressed", newPress);
  held("keydown", ["keyup", "pagehide"], "key pressed");
  // A scroll is pending until scrollend. Headless Firefox (no async
  // pan-zoom) sends none after a wheel scroll, so in Gecko a scroll also
  // ends once the page has gone SCROLL_QUIET_FRAMES frames without a scroll
  // event. Chrome always waits for scrollend: an app may act on it, and
  // scroll snapping starts after it. Each hold has its own watcher, so a
  // scroll that ends and starts again is not counted twice. Frames are
  // counted with `later`, so a hidden page or frame counts too.
  const quietEnds = isGecko(win);
  let scroll: { end: () => void; frames: number } | undefined;
  const endScroll = () => {
    scroll?.end();
    scroll = undefined;
  };
  const watchScroll = (held: NonNullable<typeof scroll>) => {
    if (scroll !== held) return;
    if (++held.frames >= SCROLL_QUIET_FRAMES) endScroll();
    else later(() => watchScroll(held));
  };
  win.addEventListener(
    "scroll",
    () => {
      if (scroll) {
        scroll.frames = 0;
        return;
      }
      const held = { end: tracker.begin("scroll"), frames: 0 };
      scroll = held;
      if (quietEnds) later(() => watchScroll(held));
    },
    capture,
  );
  win.addEventListener("scrollend", endScroll, capture);

  // A wheel is pending until the scroll it starts takes over: under load
  // the first scroll event can come frames after the wheel. Which boxes
  // the wheel can move is read while the wheel is dispatched, as its path
  // is gone afterwards. If any can move and the page has not cancelled
  // the wheel, it waits up to WHEEL_SCROLL_FRAMES frames for a scroll
  // event or for one of those boxes to move (a scroll inside a shadow
  // root sends no event out here); any other wheel is let go after
  // WHEEL_FRAMES quiet frames.
  let wheel:
    | { end: () => void; frames: number; event: unknown; boxes: Array<[ScrollBox, number, number]> }
    | undefined;
  const watchWheel = () => {
    if (!wheel) return;
    const waits = wheel.boxes.length > 0 && !cancelled(wheel.event);
    const moved = wheel.boxes.some(([b, top, left]) => b.scrollTop !== top || b.scrollLeft !== left);
    if (moved || ++wheel.frames >= (waits ? WHEEL_SCROLL_FRAMES : WHEEL_FRAMES)) {
      wheel.end();
      wheel = undefined;
    } else {
      later(watchWheel);
    }
  };
  win.addEventListener(
    "wheel",
    (event) => {
      const boxes = scrollableBy(win, event).map((b): [ScrollBox, number, number] => [b, b.scrollTop, b.scrollLeft]);
      if (wheel) {
        Object.assign(wheel, { frames: 0, event, boxes });
        return;
      }
      wheel = { end: tracker.begin("wheel"), frames: 0, event, boxes };
      later(watchWheel);
    },
    capture,
  );
  // Registered after the scroll hold, so "scroll" is pending before the
  // wheel lets go.
  win.addEventListener(
    "scroll",
    () => {
      wheel?.end();
      wheel = undefined;
    },
    capture,
  );

  // The next page's probe reports from its own load. A frame reports at
  // once: a page being hidden may run no more tasks. If this window shows
  // a page again (Firefox keeps a frame's window when its initial
  // about:blank gives way to its first page, and the back-forward cache
  // restores pages), the navigation is over here. pageshow comes after the
  // new page's load event, so the hold covers that load. A restored page
  // is marked as a new one is, and reports its state again, since nothing
  // else will.
  let navigating: (() => void) | undefined;
  win.addEventListener(
    "pagehide",
    () => {
      navigating ??= tracker.begin("navigation");
      if (isChild) tracker.flush();
    },
    capture,
  );
  win.addEventListener(
    "pageshow",
    (e?: unknown) => {
      if (!navigating) return;
      navigating();
      navigating = undefined;
      if (!isChild && (e as PageTransitionEvent | undefined)?.persisted) tracker.loading()();
      tracker.announce();
    },
    capture,
  );

  tracker.announce();
}

/** A box that can scroll, as a wheel event's path holds it. */
interface ScrollBox {
  scrollTop: number;
  scrollLeft: number;
  scrollHeight: number;
  scrollWidth: number;
  clientHeight: number;
  clientWidth: number;
}

/** The computed style a wheel's boxes are judged by. */
interface BoxStyle {
  overflowX: string;
  overflowY: string;
  overscrollBehaviorX?: string;
  overscrollBehaviorY?: string;
  direction?: string;
}

interface WheelLike {
  deltaX?: number;
  deltaY?: number;
  composedPath?: () => unknown[];
}

function isScrollBox(n: unknown): n is ScrollBox {
  return typeof n === "object" && n !== null && typeof (n as ScrollBox).scrollHeight === "number";
}

function cancelled(event: unknown): boolean {
  return (event as { defaultPrevented?: boolean } | undefined)?.defaultPrevented === true;
}

/**
 * Whether a box has room to move by this much on one axis. Positions can
 * be fractional, so within a pixel of either end is the end.
 */
function room(position: number, shown: number, content: number, delta: number): boolean {
  if (delta > 0) return position + shown < content - 1;
  if (delta < 0) return position >= 1;
  return false;
}

/** Whether a box can move on either axis by the wheel's deltas. */
function hasRoom(box: ScrollBox, s: BoxStyle, dx: number, dy: number, scrolls: (o: string) => boolean): boolean {
  // Right to left, scrollLeft runs from 0 at the start down to negative.
  const left = s.direction === "rtl" ? box.scrollLeft + box.scrollWidth - box.clientWidth : box.scrollLeft;
  return (
    (scrolls(s.overflowX) && room(left, box.clientWidth, box.scrollWidth, dx)) ||
    (scrolls(s.overflowY) && room(box.scrollTop, box.clientHeight, box.scrollHeight, dy))
  );
}

/** Whether a box at its end keeps the wheel from reaching the boxes outside it. */
function stopsChaining(s: BoxStyle, dx: number, dy: number): boolean {
  const stops = (o?: string) => o === "contain" || o === "none";
  return (dy !== 0 && stops(s.overscrollBehaviorY)) || (dx !== 0 && stops(s.overscrollBehaviorX));
}

const boxScrolls = (o: string) => o === "auto" || o === "scroll" || o === "overlay";
const pageScrolls = (o: string) => o !== "hidden" && o !== "clip";

/**
 * The boxes a wheel event can move, read while it is dispatched: the
 * nearest box on its path whose overflow is auto, scroll or overlay and
 * that has room to move the wheel's way, else the page's own scroller if
 * the wheel reaches it and it has room. The page scrolls unless its
 * viewport hides its overflow, which is the root's overflow, or the
 * body's when the root's is visible.
 */
function scrollableBy(win: IdleWindow, event: unknown): ScrollBox[] {
  const e = event as WheelLike | undefined;
  const style = win.getComputedStyle;
  if (!e || typeof e.composedPath !== "function" || !style) return [];
  const read = (n: unknown) => style.call(win, n as never) as BoxStyle;
  const dx = e.deltaX ?? 0;
  const dy = e.deltaY ?? 0;
  const doc = win.document;
  const page = doc?.scrollingElement;
  for (const n of e.composedPath()) {
    if (!isScrollBox(n) || n === page || n === doc?.documentElement) continue;
    const s = read(n);
    if (!boxScrolls(s.overflowX) && !boxScrolls(s.overflowY)) continue;
    if (hasRoom(n, s, dx, dy, boxScrolls)) return [n];
    if (stopsChaining(s, dx, dy)) return [];
  }
  if (!isScrollBox(page)) return [];
  const root = doc?.documentElement;
  let s = read(isScrollBox(root) ? root : page);
  if (s.overflowX === "visible" && s.overflowY === "visible" && isScrollBox(doc?.body)) {
    const body = read(doc.body);
    s = { ...s, overflowX: body.overflowX, overflowY: body.overflowY };
  }
  return hasRoom(page, s, dx, dy, pageScrolls) ? [page] : [];
}

const BODY_READERS = ["json", "text", "arrayBuffer", "blob", "formData", "bytes"];

/** How long a stream can send nothing before the page stops waiting for it. */
export const STREAM_SILENCE_MS = 2000;

/**
 * How long a stream can go on before the page stops waiting for it. Settling
 * itself gives up after ten seconds, unless told otherwise.
 */
export const STREAM_MS = 5000;

/** An answer whose body is followed. */
interface Answer {
  /** The method and URL of its request. */
  what: string;
  signal: AbortSignal | null | undefined;
  tracker: IdleTracker;
  clock: ClockLink;
  // Neither is tracked work.
  setTimeout: (cb: () => void, ms: number) => number;
  clearTimeout: (id: number | undefined) => void;
  taking: Taking | undefined;
  /** Told of each part that comes and is not given to the page yet. */
  hearing: Set<() => void>;
}

type Method = (...args: unknown[]) => unknown;

/** Puts another method in the place of one of an object's own or inherited. */
function replace(of: object, name: PropertyKey, by: (native: Method) => Method): void {
  const native = (of as Record<PropertyKey, unknown>)[name];
  if (typeof native !== "function") return;
  const value = by((...args) => Reflect.apply(native, of, args));
  Object.defineProperty(of, name, { value, configurable: true, writable: true });
}

/** Keeps a response pending while the app reads its body. */
function trackBody(response: unknown, answer: Answer): void {
  if (typeof response !== "object" || response === null) return;
  const { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing } = answer;
  const heard = () => hearing.forEach((hear) => hear());
  for (const name of BODY_READERS) {
    replace(response, name, (read) => (...args) => {
      const end = tracker.begin(`read ${what}`);
      const joinChain = clock.carry();
      const hasRead = taking?.reads();
      const isRead = () => {
        if (!signal?.aborted) joinChain();
        hasRead?.();
        end();
      };
      try {
        const reading = read(...args) as Promise<unknown>;
        reading.then(isRead, isRead);
        return reading;
      } catch (e) {
        hasRead?.();
        end();
        throw e;
      }
    });
  }
  const r = response as { headers?: Headers; body?: unknown };
  const events = /^text\/event-stream\b/i.test(r.headers?.get("content-type") ?? "");
  if (!("body" in r) || (events && what.startsWith("GET "))) return;
  // Asked for only when the page does, as that is what makes it a stream, and
  // each time, as a response that has been cloned has another.
  let stream: unknown;
  Object.defineProperty(r, "body", {
    get: () => {
      const now = Reflect.get(Object.getPrototypeOf(r), "body", r) as unknown;
      if (now !== stream) {
        if (now && taking?.isHeld()) {
          giveWhole(now as Parameters<typeof giveWhole>[0], setTimeout, clearTimeout, heard);
        }
        trackStream(now, answer);
      }
      return (stream = now);
    },
    configurable: true,
  });
}

/**
 * Keeps the page busy while it waits for the next part of a stream, in any
 * way that it reads one itself.
 */
function trackStream(stream: unknown, answer: Answer): void {
  if (typeof stream !== "object" || stream === null) return;
  const { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing } = answer;
  /** Ends what the page waits for: a part each, or the whole of it. */
  const waits = new Set<() => void>();
  let endless = false;
  let cancelled = false;
  let silence: number | undefined;
  let longest: number | undefined;
  const isEndless = () => {
    endless = true;
    for (const end of waits) end();
  };
  const isOver = () => {
    clearTimeout(silence);
    clearTimeout(longest);
    longest = undefined;
  };
  const listen = () => {
    clearTimeout(silence);
    silence = undefined;
    if (waits.size > 0 && !endless) silence = setTimeout(isEndless, STREAM_SILENCE_MS);
  };
  hearing.add(() => {
    // Of what is waited for whole, silence is not measured.
    if (silence !== undefined) listen();
  });
  /** Waits for what `asked` brings: the next part, unless it is `whole`. */
  const waited = (asked: Promise<unknown>, whole = false): Promise<unknown> => {
    if (endless) return asked;
    longest ??= setTimeout(isEndless, STREAM_MS);
    const joinChain = clock.carry();
    const work = tracker.begin(`read ${what}`);
    const hasRead = taking?.reads();
    const end = () => {
      if (!waits.delete(end)) return;
      hasRead?.();
      work();
    };
    waits.add(end);
    if (!whole && waits.size === 1) listen();
    const has = (more: boolean) => {
      // What the page cancels is no task of its own.
      if (!signal?.aborted && !cancelled) joinChain();
      end();
      if (more) listen();
      else isOver();
    };
    // The page is given what follows, so that a failure it does not handle
    // is still reported.
    return asked.then(
      (part) => {
        has(!whole && (part as { done?: boolean }).done === false);
        return part;
      },
      (e: unknown) => {
        has(false);
        throw e;
      },
    );
  };
  const each = (read: Method): Method => (...args) => waited(read(...args) as Promise<unknown>);
  replace(stream, "getReader", (native) => (...args) => {
    const reader = native(...args) as object;
    replace(reader, "read", each);
    replace(reader, "cancel", (cancel) => (...why) => {
      cancelled = true;
      return cancel(...why);
    });
    return reader;
  });
  for (const name of ["values", Symbol.asyncIterator]) {
    replace(stream, name, (native) => (...args) => {
      const parts = native(...args) as object;
      replace(parts, "next", each);
      return parts;
    });
  }
  // What comes of it is read in turn.
  replace(stream, "pipeThrough", (native) => (...args) => {
    const after = native(...args);
    trackStream(after, answer);
    return after;
  });
  replace(stream, "tee", (native) => () => {
    const both = native() as unknown[];
    for (const one of both) trackStream(one, answer);
    return both;
  });
  // The parts are not seen, only the end.
  replace(stream, "pipeTo", (native) => (...args) =>
    waited(native(...args) as Promise<unknown>, true),
  );
}

function requested(input: unknown, init?: { method?: string }): { method: string; url: string } {
  const req = typeof input === "object" && input !== null ? (input as { method?: unknown; url?: unknown }) : {};
  const method = String(init?.method ?? req.method ?? "GET").toUpperCase();
  const url = typeof input === "string" ? input : String(req.url ?? input);
  return { method, url };
}

/**
 * How long a page waits for the browser to say what is in view after it has
 * drawn a frame. It says so right after: this is for when it never does.
 */
export const VIEW_REPORT_MS = 500;

/**
 * A page prefetches what is behind a link, or loads more of a list, once an
 * IntersectionObserver says that it is in view. The browser says so in a
 * task after the frame, one that a task posted during that frame overtakes.
 *
 * Call what this returns in a frame, with what to run once every observer has
 * had its say of that frame: one of the probe's own, asked in the same frame,
 * then has too, or its report is in the same task. It runs `begins` first,
 * unless the page has never observed anything and so waits for none.
 * `observes` is run when the page does. `setTimeout` must not be tracked work.
 */
export function viewReports(
  win: IdleWindow,
  setTimeout: (cb: () => void, ms: number) => unknown,
  observes: () => void,
): (then: () => void, begins: () => void) => void {
  const Native = win.IntersectionObserver;
  if (!Native) return (then) => then();
  const { observe, disconnect } = Native.prototype;
  let used = false;
  Native.prototype.observe = new Proxy(observe, {
    apply(target, self, args) {
      used = true;
      observes();
      return Reflect.apply(target, self, args);
    },
  });
  return (then, begins) => {
    const { hidden, documentElement: root } = win.document ?? {};
    // A hidden page is not drawn, and is told of nothing.
    if (!used || !root || hidden) return then();
    begins();
    let reported = false;
    const report = () => {
      if (reported) return;
      reported = true;
      disconnect.call(own);
      then();
    };
    const own = new Native(report);
    observe.call(own, root as Element);
    setTimeout(report, VIEW_REPORT_MS);
  };
}

/**
 * The page's tracker, wired for a real browser: it re-checks after the next
 * frame and a task, so work started by event handlers or during rendering
 * is pending by the time it looks.
 */
export function startIdle(
  target: Window,
  send: (m: IdleMessage) => void,
  version: () => number,
): IdleTracker {
  // The window's own frames and timers, even under a virtual clock.
  const native = clockLink(target).native;
  const raf = native?.requestAnimationFrame ?? target.requestAnimationFrame.bind(target);
  const task = taskQueue(target as unknown as IdleWindow);
  const top = target.top;
  const inFrame = top !== null && top !== undefined && top !== target;
  // A hidden page gets no frames: fall back to a task. Neither does a
  // hidden cross-origin frame, which cannot tell it is hidden, so a frame
  // looks after the next frame or 50 ms, whichever comes first (work started
  // while rendering, or by an observer after it, is seen if the frame
  // renders by then). The timer is the page's own, not a tracked one.
  const setTimer = native?.setTimeout ?? target.setTimeout.bind(target);
  const frame = nextFrame(target as unknown as IdleWindow, raf, setTimer);
  let runsTasks = false;
  const observed = viewReports(target as unknown as IdleWindow, setTimer, () => tracker.observes());
  const afterFrame = (cb: () => void, begins: () => void) => {
    if (target.document.hidden) return task(cb);
    if (!inFrame) return frame(() => observed(() => task(cb), begins));
    let done = false;
    const go = () => {
      if (done) return;
      done = true;
      runsTasks = true;
      task(cb);
    };
    raf(() => observed(go, begins));
    setTimer(go, 50);
  };
  const tracker: IdleTracker = new IdleTracker(inFrame ? frameSender(top) : send, version, afterFrame);
  const code = installIdle(target, tracker);
  const probe = probeGlobal(target);
  // The daemon tells the document that asked, a frame's too.
  probe.handlers["import.started"] = (command) => {
    const { url, called } = command as { url: string; called: boolean };
    code.started(url, called);
    return null;
  };
  probe.handlers["import.ended"] = (command) => {
    const { url, loaded } = command as { url: string; loaded: boolean };
    code.ended(url, loaded);
    return null;
  };
  registerIdleHandlers(probe, tracker, (reason) => {
    tracker.mark(reason);
    // A frame that may not run scripts never takes its mark back.
    if (inFrame && !runsTasks) top.postMessage({ spulFrame: [] }, "*");
  });
  return tracker;
}

/** The part of `globalThis.__spulProbe` the idle probe adds to. */
export type ProbeHandlers = ProbeGlobal;

/**
 * Adds the idle probe's commands to the shared probe object: `mark` marks
 * an input the page may not have seen as one, such as a hover, or an event
 * it may have been told nothing of (`lifecycle`), and
 * `navigation.ended` says that no page is coming from a URL, for the page or
 * for a frame in it. Both reply null. A frame's mark holds the page around it
 * until the frame has looked at what it has pending. `mark` takes one in
 * the document.
 */
export function registerIdleHandlers(
  probe: ProbeHandlers,
  tracker: IdleTracker,
  mark: (reason: string) => void = (reason) => tracker.mark(reason),
): void {
  probe.handlers["mark"] = (command) => {
    mark((command as { reason?: string }).reason ?? INPUT);
    return null;
  };
  probe.handlers["navigation.ended"] = (command) => {
    const { url, download } = command as { url: string; download?: boolean };
    if (download) tracker.downloaded(url);
    else tracker.staying(url);
    return null;
  };
}
