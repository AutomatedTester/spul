// A drag that the daemon carries out: a press, moves with the button down, and
// a release (spec/probe.md, `drag.held`).
//
// The page moves the element itself, or leaves it to the browser
// (`draggable`). Then it hears `dragstart`, and nothing of the mouse until
// `drop` and `dragend`, which come some time after the button is up.

import { INPUT, type IdleTracker } from "./idle.ts";
import type { ProbeGlobal } from "./probe.ts";

/** How long the browser has to end its drag once the button is up. */
export const DRAG_END_MS = 1000;

/**
 * How long `dragend` has to follow a `drop`. None comes if the page took the
 * element out of the document as it was dropped.
 */
export const DROPPED_MS = 100;

/** What the browser carries. */
interface Carried {
  start: Event;
  dropped: boolean;
  ended: boolean;
  /** Whether it was over while the button was still down, as in Chrome in a frame of another site. */
  cut: boolean;
  /**
   * Whether the browser scrolled the page by itself, as it does while a drag is
   * near its edge: it sends no `scrollend` for that, as it does for a page's own.
   */
  scrolled: boolean;
  /** What the mouse was over before that. */
  over: EventTarget | null;
  /** Whether that is what heard the drop. */
  hit: boolean;
}

/**
 * Whether the browser begins a drag in this window that it never ends. For a tool
 * that drives it, Chrome on a Mac does in a sandboxed frame, and in one with
 * another site anywhere around it: no `dragend` comes, and the frame hears of no
 * input after it, not of a key either. What a page cannot tell to be another site
 * is taken for the same.
 */
export function neverEnds(win: Window): boolean {
  if (!win.navigator?.platform?.startsWith("Mac")) return false;
  // "null" is a document without an address of its own, such as one of a data:
  // URL. A sandbox has an address, and no origin.
  if (win.origin === "null" && win.location?.origin !== "null") return true;
  const origins = [win.location?.origin, ...Array.from(win.location?.ancestorOrigins ?? [])];
  return new Set(origins.filter((o) => o && o !== "null").map((o) => siteOf(o!))).size > 1;
}

/** The protocol, and the last two labels of the host or all of an address. */
function siteOf(origin: string): string {
  const [protocol, host = ""] = origin.replace(/:\d+$/, "").split("://");
  const labels = host.split(".");
  return `${protocol}://${/^\d+$/.test(labels.at(-1)!) ? host : labels.slice(-2).join(".")}`;
}

/**
 * Follows the drags in a window. `letGo` ends the wait for the button that is
 * down, `setTimeout` is the window's own, and `endless` asks `neverEnds`.
 * What it returns is to hear of each press.
 */
export function trackDrags(
  win: Pick<Window, "addEventListener">,
  probe: ProbeGlobal,
  tracker: IdleTracker,
  letGo: () => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
  endless: () => boolean = () => false,
): () => void {
  // The browser's own, before a page puts another in its place.
  const listen: EventTarget["addEventListener"] = win.addEventListener;
  let carried: Carried | undefined;
  let end: (() => void) | undefined;
  const over = () => {
    end?.();
    end = undefined;
  };
  // Of one drag, and not of the next.
  const overAfter = (ms: number) => {
    const now = carried;
    setTimeout(() => { if (carried === now) over(); }, ms);
  };
  // A page that cancels it does the dragging. It has yet to hear of it here.
  const carries = () => carried !== undefined && !carried.start.defaultPrevented && !carried.ended;

  // It fails either way, and this way what comes next is still heard. The page
  // goes first, as it may cancel the drag to carry it out by itself.
  const callOff = (now: Carried) => {
    const e = now.start;
    const heard = new AbortController();
    const cancel = () => {
      heard.abort();
      if (e.defaultPrevented) return;
      e.preventDefault();
      now.cut = true;
    };
    // Added now, so after the page's own on each element. The event ends at the
    // window, or where the page stops it, which `cancelBubble` then says.
    const last = () => {
      if (e.cancelBubble || (e.currentTarget === win && e.eventPhase !== Event.CAPTURING_PHASE)) cancel();
    };
    for (const node of e.composedPath()) {
      for (const capture of [true, false]) listen.call(node, "dragstart", last, { capture, signal: heard.signal });
    }
    // After this one the element has no more listeners. The microtask runs as the
    // page's own returns, when the event can still be cancelled.
    const stop = e.stopImmediatePropagation;
    Object.defineProperty(e, "stopImmediatePropagation", {
      configurable: true,
      value: () => {
        stop.call(e);
        queueMicrotask(cancel);
      },
    });
  };

  win.addEventListener(
    "dragstart",
    (e) => {
      if (!e.isTrusted) return;
      const now: Carried = { start: e, dropped: false, ended: false, cut: false, scrolled: false, over: null, hit: false };
      carried = now;
      const ended = () => {
        now.ended = true;
        if (carried === now) over();
      };
      // On the element, which may have left the document by then.
      e.composedPath()[0]?.addEventListener("dragend", ended, { once: true });
      if (endless()) callOff(now);
    },
    { capture: true },
  );
  win.addEventListener(
    "dragenter",
    (e) => {
      if (e.isTrusted && carried && !carried.scrolled) carried.over = e.target;
    },
    { capture: true },
  );
  win.addEventListener(
    "scroll",
    () => {
      if (carried && !carried.ended && !carried.dropped) carried.scrolled = true;
    },
    { capture: true },
  );
  win.addEventListener("scrollend", () => { if (carried) carried.scrolled = false; }, { capture: true });
  win.addEventListener(
    "drop",
    (e) => {
      if (!e.isTrusted || !carried) return;
      carried.dropped = true;
      carried.hit = e.target === carried.over;
      overAfter(DROPPED_MS);
    },
    { capture: true },
  );

  probe.handlers["drag.held"] = () => {
    if (carried?.ended && !carried.dropped && !carried.start.defaultPrevented) carried.cut = true;
    tracker.mark(INPUT);
    letGo();
    return null;
  };
  probe.handlers["drag.released"] = () => {
    tracker.mark(INPUT);
    letGo();
    if (carries()) {
      end ??= tracker.begin("drag");
      overAfter(carried?.dropped ? DROPPED_MS : DRAG_END_MS);
    }
    return null;
  };
  probe.handlers["drag.ended"] = () => {
    // Where to drop it may have gone from under the mouse.
    const missed = carried?.scrolled && !carried.hit && !carried.start.defaultPrevented;
    const ended = !carried?.cut && !missed && (!carries() || carried?.dropped === true);
    carried = undefined;
    return ended;
  };
  // A drag before it is over, though Firefox never said so.
  return () => {
    carried = undefined;
    over();
  };
}
