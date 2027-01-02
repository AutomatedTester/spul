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
  /** Whether that was while the button was still down, as Chrome does in a frame of another site. */
  cut: boolean;
  /** Whether the page scrolled meanwhile, as browsers have it do near its edge. */
  scrolled: boolean;
}

/**
 * Follows the drags in a window. `letGo` ends the wait for the button that is
 * down, and `setTimeout` is the window's own. What it returns is to hear of each
 * press.
 */
export function trackDrags(
  win: Pick<Window, "addEventListener">,
  probe: ProbeGlobal,
  tracker: IdleTracker,
  letGo: () => void,
  setTimeout: (cb: () => void, ms: number) => unknown,
): () => void {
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

  win.addEventListener(
    "dragstart",
    (e) => {
      if (!e.isTrusted) return;
      const now: Carried = { start: e, dropped: false, ended: false, cut: false, scrolled: false };
      carried = now;
      const ended = () => {
        now.ended = true;
        if (carried === now) over();
      };
      // On the element, which may have left the document by then.
      e.composedPath()[0]?.addEventListener("dragend", ended, { once: true });
    },
    { capture: true },
  );
  win.addEventListener("scroll", () => { if (carried) carried.scrolled = true; }, { capture: true });
  win.addEventListener(
    "drop",
    (e) => {
      if (!e.isTrusted || !carried) return;
      carried.dropped = true;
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
    // Without a drop, where to drop it may have gone from under the mouse.
    const missed = carried?.scrolled && !carried.dropped && !carried.start.defaultPrevented;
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
