// Setting a slider (`<input type=range>`) with the keys that move it
// (spec/probe.md, `fill`).

const KEYS = { home: "\uE011", end: "\uE010", up: "\uE013", down: "\uE015", pageUp: "\uE00E", pageDown: "\uE00F" };

/** More than this would take a while, and tell the page of each. */
const MOST = 1000;

/** The value that a slider like this one takes when it is given `value`. */
export type Rounds = (value: number) => number;

/** Whether two values are the same: a step such as 0.1 leaves one a hair off. */
const same = (a: number, b: number, step: number): boolean =>
  Math.abs(a - b) <= step * 1e-6 + Math.abs(b) * Number.EPSILON * 4;

/** A number as an input's value has it. `Number` takes more, such as `0x10` and a line's end. */
const PLAIN = /^-?(\d+(\.\d+)?|\.\d+)(e[-+]?\d+)?$/i;

/** What a slider's keys are told from. `step` is what an arrow moves it by. */
export interface Range {
  min: number;
  max: number;
  /** Where Home and End lead: the first and the last step in there. */
  first: number;
  last: number;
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
    [range.first, [KEYS.home]],
    [range.last, [KEYS.end]],
  ];
  let best: string[] | null = null;
  const consider = (at: number, keys: string[]) => {
    const steps = Math.round((want - at) / range.step) || 0;
    // One without steps takes values that no key leads to.
    if (!same(at + steps * range.step, want, range.step)) return;
    if (keys.length + Math.abs(steps) >= (best?.length ?? MOST + 1)) return;
    best = [...keys, ...Array<string>(Math.abs(steps)).fill(steps < 0 ? KEYS.down : KEYS.up)];
  };
  for (const [start, begin] of starts) {
    consider(start, begin);
    for (const [key, by] of [[KEYS.pageUp, page], [KEYS.pageDown, -page]] as const) {
      let at = start;
      for (let n = 1; n <= 11; n++) {
        at = rounds(at + by);
        consider(at, [...begin, ...Array<string>(n).fill(key)]);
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

/** The number that an attribute has, or `other`. */
const limit = (text: string, other: number): number => (PLAIN.test(text) ? Number(text) : other);

/**
 * The keys that set `input` to `text`, which gives it the value `want`; or a
 * value it takes instead; or neither, if no keys do.
 */
export function slide(input: HTMLInputElement, text: string, firefox: boolean): { keys?: string[]; want?: number; takes?: string } {
  const copy = like(input);
  const rounds: Rounds = (value) => {
    copy.value = String(value);
    return copy.valueAsNumber;
  };
  const min = limit(input.min, 0);
  const max = Math.max(min, limit(input.max, 100));
  // Without steps, Firefox moves by one and Chrome by a hundredth of the way.
  const any = input.step.toLowerCase() === "any";
  const each = limit(input.step, 1);
  const step = any && !firefox ? (max - min) / 100 : each > 0 ? each : 1;
  const asked = PLAIN.test(text) ? Number(text) : NaN;
  const want = rounds(Number.isNaN(asked) ? input.valueAsNumber : asked);
  if (!same(want, asked, any ? 0 : step)) return { takes: String(want) };
  const first = rounds(-Number.MAX_VALUE);
  const last = rounds(Number.MAX_VALUE);
  const keys = sliderKeys({ min, max, first, last, step, from: input.valueAsNumber }, want, rounds);
  return keys ? { keys, want } : {};
}
