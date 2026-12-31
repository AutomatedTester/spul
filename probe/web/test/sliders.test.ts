import assert from "node:assert/strict";
import { test } from "node:test";
import { sliderKeys } from "../src/sliders.ts";

const NAMES: Record<string, string> = {
  "\uE011": "home ", "\uE010": "end ", "\uE013": "+", "\uE015": "-", "\uE00E": "pgup ", "\uE00F": "pgdn ",
};

/** The keys from `from` to `want`, on a slider that rounds as browsers do. */
function keys(min: number, max: number, step: number, from: number, want: number): string | undefined {
  const last = Math.floor((max - min) / step);
  const rounds = (v: number) => min + step * Math.min(last, Math.max(0, Math.round((v - min) / step)));
  return sliderKeys({ min, max, first: min, last: min + step * last, step, from }, want, rounds)?.map((k) => NAMES[k]).join("");
}

test("a slider is set with the fewest keys", () => {
  assert.equal(keys(0, 100, 1, 20, 20), "");
  assert.equal(keys(0, 100, 1, 20, 22), "++");
  assert.equal(keys(0, 100, 1, 50, 0), "home ");
  assert.equal(keys(0, 100, 1, 50, 99), "end -");
  assert.equal(keys(0, 100, 1, 50, 71), "pgup pgup +");
  // A tenth of the way is no whole step here.
  assert.equal(keys(3, 50, 4, 7, 47), "end ");
  assert.equal(keys(0, 10, 0.1, 2, 5.1), "pgup pgup pgup +");
});

test("a slider that keys do not lead to is left alone", () => {
  assert.equal(keys(0, 1_000_000, 1, 0, 455_000), undefined);
  assert.equal(sliderKeys({ min: 0, max: 1, first: 0, last: 1, step: 0.01, from: 0.5 }, 0.333, (v) => v), null);
});
