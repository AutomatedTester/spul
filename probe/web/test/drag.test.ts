import assert from "node:assert/strict";
import { test } from "node:test";
import { DRAG_END_MS, DROPPED_MS, trackDrags } from "../src/drag.ts";
import { IdleTracker, type IdleMessage } from "../src/idle.ts";
import type { ProbeGlobal } from "../src/probe.ts";

/** A page whose browser says what the test has it say. */
function page() {
  const heard: Record<string, (e: unknown) => void> = {};
  const win = { addEventListener: (type: string, cb: (e: unknown) => void) => { heard[type] = cb; } };
  const probe: ProbeGlobal = { handlers: {} };
  const sent: IdleMessage[] = [];
  const tracker = new IdleTracker((m) => sent.push(m), () => 1, queueMicrotask);
  const timers: Array<{ cb: () => void; ms: number }> = [];
  const button = { down: true };
  const newPress = trackDrags(win as unknown as Window, probe, tracker, () => { button.down = false; }, (cb, ms) => timers.push({ cb, ms }));
  const item = new EventTarget();
  const starts = (cancelled = false, isTrusted = true) =>
    heard["dragstart"]!({ isTrusted, defaultPrevented: cancelled, composedPath: () => [item] });
  return {
    sent,
    timers,
    button,
    starts,
    drops: () => heard["drop"]!({ isTrusted: true }),
    scrolls: () => heard["scroll"]!({}),
    presses: () => newPress(),
    ends: () => item.dispatchEvent(new Event("dragend")),
    busy: () => tracker.pending((reason) => reason === "drag"),
    ask: (type: string) => probe.handlers[type]!({ type }),
  };
}

test("a button held for a drag is an input, and no work", () => {
  const { sent, button, ask } = page();
  assert.equal(ask("drag.held"), null);
  assert.deepEqual(sent, [{ type: "busy", reasons: ["input"] }]);
  assert.equal(button.down, false);
});

test("a drag that the page carries is over as the button is released", () => {
  const { starts, busy, ask } = page();
  ask("drag.released");
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), true);
  // It cancels the browser's own, or makes up one.
  starts(true);
  ask("drag.released");
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), true);
  starts(false, false);
  assert.equal(ask("drag.ended"), true);
});

test("one that the browser carries keeps the page busy until it ends", () => {
  const { starts, drops, ends, busy, ask } = page();
  starts();
  ask("drag.released");
  assert.equal(busy(), true);
  drops();
  assert.equal(busy(), true, "dragend is still to come");
  ends();
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), true);
});

test("a drop is an end, though the element left the page and hears of none", () => {
  const { starts, drops, timers, busy, ask } = page();
  starts();
  ask("drag.released");
  drops();
  const [limit, dropped] = timers;
  assert.deepEqual([limit!.ms, dropped!.ms], [DRAG_END_MS, DROPPED_MS]);
  dropped!.cb();
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), true);
});

test("one that the browser never ends is said to go on", () => {
  const { starts, timers, busy, ask } = page();
  starts();
  ask("drag.released");
  timers[0]!.cb();
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), false);
  assert.equal(ask("drag.ended"), true, "that was the last drag");
});

test("one that the browser ends with the button down was not dropped", () => {
  const { starts, ends, ask } = page();
  starts();
  ends();
  ask("drag.held");
  ask("drag.released");
  assert.equal(ask("drag.ended"), false);
  // One that the page carries itself is its own affair.
  starts(true);
  ends();
  ask("drag.held");
  assert.equal(ask("drag.ended"), true);
});

test("one that the browser never ends is forgotten at the next press", () => {
  const { starts, presses, timers, busy, ask } = page();
  starts();
  ask("drag.released");
  presses();
  assert.equal(busy(), false);
  // The next is not over as the time of the one before is.
  starts();
  ask("drag.released");
  timers[0]!.cb();
  assert.equal(busy(), true);
  presses();
  ask("drag.released");
  assert.equal(busy(), false);
  assert.equal(ask("drag.ended"), true);
});

test("a drag that the page scrolled under and that came to no drop is not over", () => {
  const { starts, scrolls, drops, ends, presses, ask } = page();
  starts();
  scrolls();
  ends();
  ask("drag.released");
  assert.equal(ask("drag.ended"), false);
  presses();
  starts();
  scrolls();
  drops();
  ends();
  assert.equal(ask("drag.ended"), true);
  // The page carries it by itself.
  starts(true);
  scrolls();
  assert.equal(ask("drag.ended"), true);
});
