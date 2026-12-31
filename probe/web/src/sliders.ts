// Setting a slider (`<input type=range>`) with the keys that move it
// (spec/probe.md, `fill`).

const KEYS = { home: "\uE011", end: "\uE010", up: "\uE013", down: "\uE015", pageUp: "\uE00E", pageDown: "\uE00F" };

/** More than this would take a while, and tell the page of each. */
const MOST = 1000;

/** The value that a slider like this one takes when it is given `value`. */
export type Rounds = (value: number) => number;

/** Whether two values are the same: a step such as 0.1 leaves one a hair off. */
export const same = (a: number, b: number): boolean => Math.abs(a - b) < 1e-9 * Math.max(1, Math.abs(b));

/** What a slider's keys are told from. `step` is what an arrow moves it by. */
export interface Range {
  min: number;
  max: number;
  step: number;
  from: number;
}

/**
 * The fewest keys that set it to `want`, or null if that is too many or
 * none do. Home and
 * End go to its ends, a page is a tenth of the way, and an arrow a step.
 */
export function sliderKeys(range: Range, want: number, rounds: Rounds): string[] | null {
  const page = Math.max((range.max - range.min) / 10, range.step);
  const starts: [number, string[]][] = [
    [range.from, []],
    [rounds(range.min), [KEYS.home]],
    [rounds(range.max), [KEYS.end]],
  ];
  let best: string[] | null = null;
  const consider = (at: number, keys: string[]) => {
    const steps = Math.round((want - at) / range.step) || 0;
    // One without steps takes values that no key leads to.
    if (!same(at + steps * range.step, want)) return;
    if (keys.length + Math.abs(steps) >= (best?.length ?? MOST + 1)) return;
    best = [...keys, ...Array<string>(Math.abs(steps)).fill(steps < 0 ? KEYS.down : KEYS.up)];
  };
  for (const [start, first] of starts) {
    consider(start, first);
    for (const [key, by] of [[KEYS.pageUp, page], [KEYS.pageDown, -page]] as const) {
      let at = start;
      for (let n = 1; n <= 11; n++) {
        at = rounds(at + by);
        consider(at, [...first, ...Array<string>(n).fill(key)]);
      }
    }
  }
  return best;
}

/** A slider with the limits of `input`, to ask what it would take. */
function like(input: HTMLInputElement): HTMLInputElement {
  const copy = input.ownerDocument.createElement("input");
  copy.type = "range";
  copy.min = input.min;
  copy.max = input.max;
  copy.step = input.step;
  // What it starts from counts the steps, if it has no `min`.
  copy.defaultValue = input.defaultValue;
  return copy;
}

/** The keys that set `input` to `text`, a value it takes instead, or neither. */
export function slide(input: HTMLInputElement, text: string, firefox: boolean): { keys?: string[]; takes?: string } {
  const copy = like(input);
  const rounds: Rounds = (value) => {
    copy.value = String(value);
    return copy.valueAsNumber;
  };
  const want = text.trim() === "" ? NaN : Number(text);
  const nearest = rounds(Number.isFinite(want) ? want : input.valueAsNumber);
  if (!same(nearest, want)) return { takes: String(nearest) };
  const min = rounds(-Number.MAX_VALUE);
  const most = input.max === "" ? NaN : Number(input.max);
  const max = Math.max(min, Number.isNaN(most) ? 100 : most);
  // Without steps, Firefox moves by one and Chrome by a hundredth of the way.
  const free = input.step.toLowerCase() === "any" && !firefox;
  const step = free ? (max - min) / 100 : Number(input.step) > 0 ? Number(input.step) : 1;
  const keys = sliderKeys({ min, max, step, from: input.valueAsNumber }, nearest, rounds);
  return keys ? { keys } : {};
}
