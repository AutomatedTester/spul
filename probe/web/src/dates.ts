// Typing into the fields that the browser gives parts of their own: date, time,
// month, week and date and time inputs (spec/probe.md, `fill`).
//
// Each part takes digits, and the arrows go from one to the next, so real keys
// can set them all. The parts stand in the order of the browser's own language.

/** What `fill` replies: see spec/probe.md. */
export interface Filling {
  keys?: string[];
  takes?: string;
}

const LEFT = "\uE012";
const RIGHT = "\uE014";
const UP = "\uE013";
const DOWN = "\uE015";
const BACKSPACE = "\uE003";

/** How a value of each type is written. */
const TAKES: Record<string, string> = {
  date: "2026-12-31",
  "datetime-local": "2026-12-31T14:30",
  month: "2026-12",
  week: "2026-W53",
  time: "14:30",
};

/** The parts in the order they are typed in: what a day can be depends on the rest. */
const TYPED = ["year", "month", "week", "day", "dayPeriod", "hour", "minute", "second", "fractionalSecond"];

const DAY: Intl.DateTimeFormatOptions = { year: "numeric", month: "2-digit", day: "2-digit" };

/** The parts of an input of this type, as this language orders them. */
export function partsOf(type: string, locale: string, seconds: boolean, millis: boolean): string[] {
  const time: Intl.DateTimeFormatOptions = {
    hour: "numeric",
    minute: "2-digit",
    ...(seconds || millis ? { second: "2-digit" } : {}),
    ...(millis ? { fractionalSecondDigits: 3 } : {}),
  };
  const options =
    type === "time" ? time
    : type === "date" ? DAY
    : type === "datetime-local" ? { ...DAY, ...time }
    : { year: "numeric", month: "long" } as const;
  const format = new Intl.DateTimeFormat(locale, { ...options, calendar: "gregory", numberingSystem: "latn" });
  return format
    .formatToParts(0)
    .map((p) => (type === "week" && p.type === "month" ? "week" : p.type))
    .filter((p) => TYPED.includes(p));
}

/** What goes into each part for a value as inputs have it, such as 2026-12-31T14:30. */
function digitsOf(value: string, firefox: boolean, halves: boolean): Record<string, string> {
  const [, year = "", week = "", month = "", day = "", hour = "", minute = "", second = "00", millis = ""] =
    /^(?:(\d{4,})-(?:W(\d\d)|(\d\d))(?:-(\d\d))?)?T?(?:(\d\d):(\d\d)(?::(\d\d)(?:\.(\d+))?)?)?$/.exec(value) ?? [];
  const digits = { year, week, month, day, minute, second, fractionalSecond: millis.padEnd(3, "0") };
  // Firefox takes hours to 23 in either half of the day, and sets the half.
  if (!halves || firefox) return { ...digits, hour, dayPeriod: "" };
  return { ...digits, hour: String(((Number(hour) + 11) % 12) + 1).padStart(2, "0"), dayPeriod: Number(hour) < 12 ? UP : DOWN };
}

/** The keys that empty the parts, and then set those that `value` has. */
export function keysFor(parts: string[], value: string, firefox: boolean): string[] {
  // Where the press put the focus is not known, and the arrow stops at the first.
  const first = parts.slice(1).map(() => LEFT);
  const keys = [...first, ...parts.flatMap(() => [BACKSPACE, RIGHT])];
  if (value === "") return keys;
  const digits = digitsOf(value, firefox, parts.includes("dayPeriod"));
  for (const part of TYPED) {
    const at = parts.indexOf(part);
    if (at < 0 || !digits[part]) continue;
    keys.push(...first, ...parts.slice(0, at).map(() => RIGHT), ...digits[part]!);
  }
  return keys;
}

/** Whether the browser shows seconds, or parts of one, in a time. */
function shown(input: HTMLInputElement, unit: number): boolean {
  const step = input.step === "" ? 60 : Number(input.step);
  const at = input.valueAsNumber;
  return (step > 0 && Math.round(step * 1000) % (unit * 1000) !== 0) || (at > 0 && at % (unit * 1000) !== 0);
}

/** The text as the value of an input of this type, or null if it is none. */
function valueOf(input: HTMLInputElement, text: string): HTMLInputElement | null {
  const value = input.ownerDocument.createElement("input");
  value.type = input.type;
  value.value = text;
  return value.value === "" && text !== "" ? null : value;
}

/** Fills one field at a time. */
export class Filler {
  #begun: { input: HTMLInputElement; want: number; has: number } | undefined;

  #win: Window & typeof globalThis;

  constructor(win: Window & typeof globalThis) {
    this.#win = win;
    // As the browser tells the page: what the page does then is its own.
    win.addEventListener("input", (e) => {
      const begun = this.#begun;
      if (e.isTrusted && begun && e.composedPath()[0] === begun.input) begun.has = begun.input.valueAsNumber;
    }, true);
  }

  begin(el: Element | null, text: string, locale?: string): Filling | null {
    this.#begun = undefined;
    if (el?.localName !== "input") return null;
    const input = el as HTMLInputElement;
    if (input.type === "color") return {};
    const takes = TAKES[input.type];
    if (!takes) return null;
    const seconds = shown(input, 60);
    const millis = shown(input, 1);
    const value = valueOf(input, text);
    const want = value?.valueAsNumber ?? NaN;
    // One with seconds has no place for them in a field that shows none.
    const least = millis ? 1 : seconds ? 1000 : 60_000;
    if (!value || (input.type.includes("time") && want % least > 0)) {
      return { takes: seconds ? `${takes}:15` : takes };
    }
    const parts = partsOf(input.type, locale || this.#win.navigator.language, seconds, millis);
    this.#begun = { input, want, has: input.valueAsNumber };
    return { keys: keysFor(parts, value.value, "mozInnerScreenX" in this.#win) };
  }

  end(): boolean {
    const begun = this.#begun;
    this.#begun = undefined;
    return begun !== undefined && Object.is(begun.has, begun.want);
  }
}
