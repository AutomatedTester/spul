// The clock probe.
//
// Under a virtual clock (`clock.mode = "virtual"` in `[world]`) the probe
// takes over every source of time and chance a page script can reach, so
// that time moves only when the daemon moves it and a run can be repeated
// event for event: `Date`, `performance.now`, `setTimeout`, `setInterval`,
// `requestAnimationFrame`, `requestIdleCallback`, the animations the page
// drives, `Math.random`, `crypto.getRandomValues` and `crypto.randomUUID`.
// spec/probe.md ("The clock probe") is the contract.
//
// - A timer due at or before the clock's position (`setTimeout(f, 0)`, an
//   idle callback) runs as an ordinary task without the clock moving. While
//   one waits or runs the page is busy with `timer`. Zero-delay timers that
//   re-arm themselves are clamped to 4ms after five levels, as browsers do,
//   so a loop of them waits for the clock instead of keeping the page busy.
// - A timer due later, and every animation frame, waits for `clock.advance`,
//   which runs each one due on the way in due order (ties in the order they
//   were set), one task each so the microtasks a callback queues run before
//   the next, with the clock at the callback's due time. Animation frames
//   fall due every 1000/60 ms from the document's start.
// - One of those due at most `soon_ms` after it was set is soon: the probe
//   says when, and the daemon moves the clock there before it takes the page
//   for settled. What such a timer's callback sets makes a chain with it, in
//   which timers are soon for a second in all and frames for `soon_ms`. So
//   does what is set by the answer to a request that the callback sent. An
//   interval is soon until it has run once. One that is cleared after that and
//   set again at once goes on as the same: React does so for each change.
// - Web animations and CSS animations and transitions are paused as soon as
//   the probe sees them running, then moved with the clock. An animation
//   the page pauses itself is still moved: a known gap.
// - Random numbers come from one generator per document, seeded with the
//   world's seed.
// - What the probe cannot take over runs on real time and is reported once
//   per document as `clock.escaped`: a worker's (or shared or service
//   worker's) timers. Event timestamps, `document.timeline` and the
//   compositor's own animations also run on real time and are not reported.

import { clockLink, probeGlobal, type NativeTimers, taskQueue } from "./probe.ts";
import { holdRefresh, type RefreshWindow } from "./refresh.ts";

/** What the daemon writes into the preload function: `ProbeClockConfig`. */
export interface ClockConfig {
  /** The clock's position, a `Date.now` value. */
  now_ms: number;
  /** The seed for random numbers, a u32. */
  seed: number;
  /** How soon after it was set a timer must fall due to be soon. Without it none is. */
  soon_ms?: number;
}

/** The reply to `clock.advance` and `clock.now`: `ProbeClockState`. */
export interface ProbeClockState {
  now_ms: number;
  fired: number;
  pending: number;
  next_due_ms: number | null;
}

export type ClockMessage = { type: "clock.escaped"; api: string; detail?: string };

/** The busy reason for a timer due now that has not finished running. */
export const TIMER = "timer";

/** The busy reason that marks an advance, and nothing else. */
export const CLOCK = "clock";

/** How far apart animation frames fall due. */
export const FRAME_MS = 1000 / 60;

/** Timers nested deeper than this are clamped to CLAMP_MS, as in HTML. */
const NESTING_LIMIT = 5;
const CLAMP_MS = 4;
/** How long after its first timer was set a chain of soon timers ends. */
export const CHAIN_MS = 1000;
/** How long an idle callback may run, in real time, as in browsers. */
const IDLE_MS = 50;
/** Browsers run a timer with a longer delay than this at once. */
const MAX_DELAY_MS = 2 ** 31 - 1;

type TimerHandler = ((...args: any[]) => unknown) | string;

interface IdleDeadlineLike {
  readonly didTimeout: boolean;
  timeRemaining(): number;
}

/** An animation, as `document.getAnimations()` returns it. */
interface ClockAnimation {
  readonly playState: string;
  currentTime: unknown;
  readonly startTime: unknown;
  readonly timeline: unknown;
  readonly playbackRate: number;
  readonly effect: { getComputedTiming?: () => { endTime?: unknown } } | null;
  pause(): void;
  finish(): void;
}

/** The parts of a window the clock probe takes over. */
export interface ClockWindow {
  Date: DateConstructor;
  performance?: { now(): number };
  Math: Math;
  crypto?: {
    getRandomValues<T extends ArrayBufferView | null>(array: T): T;
    randomUUID?(): string;
  };
  setTimeout(cb: TimerHandler, ms?: number, ...args: unknown[]): number;
  clearTimeout(id?: number): void;
  setInterval(cb: TimerHandler, ms?: number, ...args: unknown[]): number;
  clearInterval(id?: number): void;
  requestAnimationFrame(cb: (t: number) => void): number;
  cancelAnimationFrame(id: number): void;
  requestIdleCallback?(cb: (deadline: IdleDeadlineLike) => void, options?: unknown): number;
  cancelIdleCallback?(id: number): void;
  reportError?(error: unknown): void;
  MessageChannel?: typeof MessageChannel;
  addEventListener?: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
  Intl?: typeof Intl;
  navigator?: { serviceWorker?: { register?: (...args: unknown[]) => unknown } };
  document?: { getAnimations?: () => ClockAnimation[]; timeline?: { currentTime: unknown } };
  Document?: { prototype: object };
  CookieStore?: { prototype: { set?: (...args: unknown[]) => Promise<void> } };
  Worker?: unknown;
  SharedWorker?: unknown;
}

/** Soon timers and frames, each but the first set by one before it. */
interface Chain {
  /** When the first was set. */
  start: number;
  /** When the first frame in it was asked for, if one was. */
  frames?: number;
}

interface Timer {
  id: number;
  due: number;
  seq: number;
  /** HTML's timer nesting level. */
  nesting: number;
  chain: Chain;
  /** Whether it falls due so soon after it was set that it can be soon. An interval that has run is not. */
  short: boolean;
  /** Set for an interval: its period. */
  period?: number;
  /** Whether an interval has run. */
  ran?: boolean;
  idle: boolean;
  run: () => void;
}

interface Frame {
  /** Frames since the document's start: the frame is due at start + index * FRAME_MS. */
  index: number;
  seq: number;
  callbacks: Map<number, FrameCallback>;
}

interface FrameCallback {
  run: (t: number) => void;
  chain: Chain;
  /** It is soon if it falls due by then. */
  end: number;
}

/** What the clock calls back into: the page's error reporting and the idle probe. */
export interface ClockHooks {
  /** Runs a callback as a task of its own. */
  task(cb: () => void): void;
  /** Reports an error a callback threw, as the browser would. */
  report(error: unknown): void;
  /** The clock's busy reasons may have changed. */
  changed(): void;
  /** The page is busy with this reason from now: report it at once. */
  mark(reason: string): void;
  /** The clock moved (animations follow it). */
  moved(): void;
  /**
   * An advance has run what fell due: report what it left pending now,
   * before the advance replies.
   */
  settled(): void;
}

/**
 * The clock itself: a position, the timers and the animation frame waiting
 * on it. It knows nothing of windows; `installClockOn` wires it in.
 */
export class VirtualClock {
  readonly #start: number;
  readonly #hooks: ClockHooks;
  readonly #soonMs: number;
  #now: number;
  readonly #timers = new Map<number, Timer>();
  #frame: Frame | undefined;
  #nextId = 1;
  #seq = 0;
  /** The nesting level of the timer running now, 0 outside timers. */
  #nesting = 0;
  /** The chain of the timer or frame running now, which what it sets joins. */
  #chain: Chain | undefined;
  #running = false;
  #advancing = false;
  #kicked = false;
  /** Bumped by each timer run, so a stale nesting reset does nothing. */
  #runs = 0;
  /** The periods of the intervals that were cleared in this task after they had run. */
  #stopped: number[] = [];
  /** The frame whose callbacks are running, so they can cancel each other. */
  #runningFrame: Map<number, FrameCallback> | undefined;

  constructor(nowMs: number, hooks: ClockHooks, soonMs = 0) {
    this.#soonMs = soonMs;
    this.#start = nowMs;
    this.#now = nowMs;
    this.#hooks = hooks;
  }

  /** The clock's position, a `Date.now` value (may have a fraction). */
  get now(): number {
    return this.#now;
  }

  /** Milliseconds since the document's start: `performance.now()`. */
  get sinceStart(): number {
    return this.#now - this.#start;
  }

  /** Sets a timer; `period` makes it an interval. Returns its id. */
  setTimer(run: () => void, ms: unknown, period: boolean, idle = false): number {
    const nesting = this.#nesting + 1;
    const delay = clampDelay(ms, nesting);
    const id = this.#nextId++;
    // Frames that a timer asks for are no chain with those before it.
    const chain = { start: this.#chain?.start ?? this.#now };
    // An interval set again as it was goes on as the same one.
    const again = period ? this.#stopped.indexOf(delay) : -1;
    if (again >= 0) this.#stopped.splice(again, 1);
    const short = delay <= this.#soonMs && again < 0;
    const timer: Timer = { id, due: this.#now + delay, seq: this.#seq++, nesting, chain, short, idle, run };
    if (period) timer.period = delay;
    if (again >= 0) timer.ran = true;
    this.#timers.set(id, timer);
    if (timer.due <= this.#now) this.#kick();
    else if (isSoon(timer)) this.#hooks.changed();
    return id;
  }

  /** Clears a timer or interval (`idle` for an idle callback). */
  clearTimer(id: unknown, idle = false): void {
    const timer = this.#timers.get(Number(id));
    if (!timer || timer.idle !== idle) return;
    this.#timers.delete(timer.id);
    if (timer.ran && timer.period !== undefined) {
      this.#stopped.push(timer.period);
      if (this.#stopped.length === 1) this.#hooks.task(() => (this.#stopped = []));
    }
    if (timer.due <= this.#now || isSoon(timer)) this.#hooks.changed();
  }

  /** Asks for the next animation frame. Returns the request's id. */
  requestFrame(cb: (t: number) => void): number {
    const id = this.#nextId++;
    if (!this.#frame) {
      let index = Math.floor(this.sinceStart / FRAME_MS) + 1;
      if (this.#start + index * FRAME_MS <= this.#now) index++;
      this.#frame = { index, seq: this.#seq++, callbacks: new Map() };
    }
    const { start, frames = this.#now } = this.#chain ?? { start: this.#now };
    const end = Math.min(frames + this.#soonMs, start + CHAIN_MS);
    this.#frame.callbacks.set(id, { run: cb, chain: { start, frames }, end });
    if (this.#frameDue(this.#frame) <= end) this.#hooks.changed();
    return id;
  }

  cancelFrame(id: unknown): void {
    this.#runningFrame?.delete(Number(id));
    const frame = this.#frame;
    if (!frame) return;
    const cb = frame.callbacks.get(Number(id));
    if (!cb) return;
    frame.callbacks.delete(Number(id));
    if (frame.callbacks.size === 0) this.#frame = undefined;
    if (this.#frameDue(frame) <= cb.end) this.#hooks.changed();
  }

  #frameDue(frame: Frame): number {
    return this.#start + frame.index * FRAME_MS;
  }

  /** `timer` while a timer due now waits or runs, or an advance runs. */
  reasons(): string[] {
    const due = this.#running || this.#advancing || [...this.#timers.values()].some((t) => t.due <= this.#now);
    return due ? [TIMER] : [];
  }

  /** When the earliest soon timer or frame falls due, if any waits. */
  soonDue(): number | undefined {
    let first = Infinity;
    for (const t of this.#timers.values()) {
      if (t.due > this.#now && t.due < first && isSoon(t)) first = t.due;
    }
    const frame = this.#frame;
    if (frame) {
      const due = this.#frameDue(frame);
      if (due < first && [...frame.callbacks.values()].some((cb) => due <= cb.end)) first = due;
    }
    return first === Infinity ? undefined : first;
  }

  /** The clock as `clock.now` reports it; `fired` is what the command ran. */
  state(fired = 0): ProbeClockState {
    const next = this.#next();
    return {
      now_ms: this.#now,
      fired,
      pending: this.#timers.size + (this.#frame ? 1 : 0),
      next_due_ms: next ? next.due : null,
    };
  }

  /**
   * Moves the clock to `to` (a `Date.now` value), running every timer and
   * animation frame due on the way, in due order, each as a task of its
   * own with the clock at its due time. Throws for a `to` before the
   * clock's position.
   *
   * Every advance marks the page busy with `clock` first, even one that
   * runs nothing: moving the clock can still finish an animation, whose
   * end events the page handles afterwards. The daemon settles on the
   * idle that follows the mark. Nothing else marks with `clock`, so a
   * due-now timer's `timer` busy cannot be taken for it.
   */
  async advance(to: number): Promise<ProbeClockState> {
    if (!(to >= this.#now)) {
      throw new Error(`cannot move the clock to ${to}: that is before its position, ${this.#now}`);
    }
    if (this.#advancing) throw new Error("the clock is already moving");
    let fired = 0;
    this.#advancing = true;
    this.#hooks.mark(CLOCK);
    try {
      let next = this.#next();
      while (next && next.due <= to) {
        if (next.due > this.#now) {
          this.#now = next.due;
          this.#hooks.moved();
        }
        await next.run();
        fired++;
        await this.#yield();
        next = this.#next();
      }
      this.#now = to;
      this.#hooks.moved();
    } finally {
      this.#advancing = false;
      this.#hooks.changed();
      this.#hooks.settled();
    }
    return this.state(fired);
  }

  /** Waits a task, so the microtasks queued so far run first. */
  #yield(): Promise<void> {
    return new Promise<void>((resolve) => this.#hooks.task(resolve));
  }

  /** The earliest timer or frame, and how to run it. */
  #next(): { due: number; run: () => void | Promise<void> } | undefined {
    let first: Timer | undefined;
    for (const t of this.#timers.values()) {
      if (!first || t.due < first.due || (t.due === first.due && t.seq < first.seq)) first = t;
    }
    const frame = this.#frame;
    const frameDue = frame ? this.#frameDue(frame) : Infinity;
    if (frame && (!first || frameDue < first.due || (frameDue === first.due && frame.seq < first.seq))) {
      return { due: frameDue, run: () => this.#runFrame(frame) };
    }
    return first && { due: first.due, run: () => this.#runTimer(first) };
  }

  #runTimer(timer: Timer): void {
    if (timer.period === undefined) {
      this.#timers.delete(timer.id);
    } else {
      const nesting = timer.nesting + 1;
      timer.period = clampDelay(timer.period, nesting);
      timer.nesting = nesting;
      timer.due += timer.period;
      timer.seq = this.#seq++;
    }
    // Past its end a chain goes on, as an interval's does: one that never
    // stops is not sought out again. A timer too long to be soon was in none.
    const chained = timer.short || timer.period !== undefined;
    // A library that waits once with an interval clears it as it runs.
    if (timer.period !== undefined) {
      timer.short = false;
      timer.ran = true;
    }
    this.#call(timer.nesting, chained ? timer.chain : undefined, timer.run);
  }

  /**
   * Runs a frame's callbacks in the order they were asked for, a task
   * apart so each one's microtasks run before the next. One cancelled by
   * an earlier one does not run.
   */
  async #runFrame(frame: Frame): Promise<void> {
    this.#frame = undefined;
    const t = frame.index * FRAME_MS;
    const callbacks = frame.callbacks;
    this.#runningFrame = callbacks;
    try {
      let first = true;
      for (const id of [...callbacks.keys()]) {
        if (!first) await this.#yield();
        first = false;
        const cb = callbacks.get(id);
        if (!cb) continue;
        callbacks.delete(id);
        this.#call(0, cb.chain, () => cb.run(t));
      }
    } finally {
      this.#runningFrame = undefined;
    }
  }

  /**
   * Runs a callback at a timer nesting level, in its chain. Both hold until
   * the next task, as the level does in a browser for the whole task: a
   * timer set from a promise continuation
   * (`await new Promise(r => setTimeout(r, 0))`) is nested too.
   */
  #call(nesting: number, chain: Chain | undefined, run: () => void): void {
    this.#nesting = nesting;
    this.#join(chain);
    this.#running = true;
    try {
      run();
    } catch (e) {
      this.#hooks.report(e);
    } finally {
      this.#running = false;
    }
  }

  /** What is set from here until the next task joins this chain. */
  #join(chain: Chain | undefined): void {
    this.#chain = chain;
    const runs = ++this.#runs;
    this.#hooks.task(() => {
      if (this.#runs !== runs) return;
      this.#nesting = 0;
      this.#chain = undefined;
    });
  }

  /** The chain of what runs now, to join again when a request is answered. */
  carry(): () => void {
    const chain = this.#chain;
    // Without one too: the task before this may have left its own.
    return () => this.#join(chain);
  }

  /** Runs what is due now, one timer per task, unless an advance is. */
  #kick(): void {
    this.#hooks.changed();
    if (this.#kicked) return;
    this.#kicked = true;
    this.#hooks.task(() => {
      this.#kicked = false;
      if (this.#advancing) return;
      const next = this.#next();
      if (next && next.due <= this.#now) {
        next.run();
        const after = this.#next();
        if (after && after.due <= this.#now) {
          this.#kick();
          return;
        }
      }
      this.#hooks.changed();
    });
  }
}

/** Whether a timer is due soon after it was set, and before its chain ends. */
function isSoon(timer: Timer): boolean {
  return timer.short && timer.due <= timer.chain.start + CHAIN_MS;
}

/** A timer's delay, clamped as HTML clamps nested timers. */
function clampDelay(ms: unknown, nesting: number): number {
  let delay = Math.trunc(Number(ms));
  if (!(delay > 0) || delay > MAX_DELAY_MS) delay = 0;
  if (nesting > NESTING_LIMIT && delay < CLAMP_MS) delay = CLAMP_MS;
  return delay;
}

/**
 * A fixed generator of u32s: xoshiro128** seeded through splitmix32, so
 * any u32 seed (0 included) gives a good stream.
 */
export function seededRandom(seed: number): () => number {
  let x = seed >>> 0;
  const split = () => {
    x = (x + 0x9e3779b9) >>> 0;
    let z = x;
    z = Math.imul(z ^ (z >>> 16), 0x85ebca6b) >>> 0;
    z = Math.imul(z ^ (z >>> 13), 0xc2b2ae35) >>> 0;
    return (z ^ (z >>> 16)) >>> 0;
  };
  const s = [split(), split(), split(), split()] as [number, number, number, number];
  const rotl = (v: number, k: number) => ((v << k) | (v >>> (32 - k))) >>> 0;
  return () => {
    const result = Math.imul(rotl(Math.imul(s[1], 5) >>> 0, 7), 9) >>> 0;
    const t = (s[1] << 9) >>> 0;
    s[2] ^= s[0];
    s[3] ^= s[1];
    s[1] ^= s[2];
    s[0] ^= s[3];
    s[2] ^= t;
    s[3] = rotl(s[3], 11);
    s[0] >>>= 0;
    s[1] >>>= 0;
    s[2] >>>= 0;
    return result;
  };
}

/**
 * Takes over a window's time and random numbers. Run it before any page
 * script, from the preload script. `task` runs a callback as a task of its
 * own; by default a MessageChannel's.
 */
export function installClockOn(
  win: ClockWindow,
  send: (m: ClockMessage) => void,
  config: ClockConfig,
  task?: (cb: () => void) => void,
): VirtualClock {
  const link = clockLink(win);
  // The idle probe, if it comes later, looks again on real frames.
  link.native ??= {
    setTimeout: win.setTimeout.bind(win) as NativeTimers["setTimeout"],
    clearTimeout: win.clearTimeout.bind(win) as NativeTimers["clearTimeout"],
    requestAnimationFrame: win.requestAnimationFrame.bind(win),
  };
  const report = (e: unknown) => {
    if (win.reportError) win.reportError(e);
    else queueMicrotask(() => {
      throw e;
    });
  };
  const drive = driveAnimations(win, () => clock.now);
  // A page's animations must never break settling or the clock.
  const animations = () => {
    try {
      drive();
    } catch (e) {
      report(e);
    }
  };
  // The window's own time, for how long an idle callback has run.
  const realNow = win.performance ? win.performance.now.bind(win.performance) : () => win.Date.now();
  const clock: VirtualClock = new VirtualClock(config.now_ms, {
    task: task ?? taskQueue(win),
    report,
    changed: () => link.changed(),
    mark: (reason) => link.mark(reason),
    settled: () => link.settled(),
    moved: animations,
  }, config.soon_ms);
  link.virtual = true;
  link.soonDue = () => clock.soonDue();
  link.carry = () => clock.carry();
  link.reasons = () => {
    animations();
    return clock.reasons();
  };

  // The browser's own clock, for what it keeps by that.
  const realDate = win.Date;
  installDate(win, () => Math.floor(clock.now));
  installCookies(win, () => clock.now, () => realDate.now());
  if (win.performance) {
    Object.defineProperty(win.performance, "now", {
      value: () => clock.sinceStart,
      configurable: true,
      writable: true,
    });
  }

  const handler = (cb: TimerHandler, args: unknown[]) =>
    typeof cb === "function"
      ? () => void cb.apply(win, args)
      : () => void (0, eval)(String(cb));
  win.setTimeout = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, false);
  win.setInterval = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, true);
  win.clearTimeout = (id) => clock.clearTimer(id);
  win.clearInterval = (id) => clock.clearTimer(id);
  win.requestAnimationFrame = (cb) => clock.requestFrame(cb);
  win.cancelAnimationFrame = (id) => clock.cancelFrame(id);
  win.requestIdleCallback = (cb) =>
    clock.setTimer(
      () => {
        const end = realNow() + IDLE_MS;
        cb({ didTimeout: false, timeRemaining: () => Math.max(0, end - realNow()) });
      },
      0,
      false,
      true,
    );
  win.cancelIdleCallback = (id) => clock.clearTimer(id, true);

  installRandom(win, seededRandom(config.seed));
  installEscapes(win, send);
  holdRefresh(win as RefreshWindow, (cb, ms) => clock.setTimer(cb, ms, false), realNow);

  const probe = probeGlobal(win);
  probe.handlers["clock.advance"] = (command) => clock.advance(Number((command as { to_ms?: unknown }).to_ms));
  probe.handlers["clock.now"] = () => clock.state();
  return clock;
}

/** Takes over this window's clock: the clock probe's preload calls it. */
export function installClock(send: (m: ClockMessage) => void, config: ClockConfig): VirtualClock {
  return installClockOn(globalThis as unknown as ClockWindow, send, config);
}

/** Cookies that last as long as the page meant. The browser keeps real time,
 * so one that expires by the page's clock would be over at once, or last for
 * years: it is told how long that is from now. */
function installCookies(win: ClockWindow, now: () => number, realNow: () => number): void {
  const proto = win.Document?.prototype;
  const own = proto && Object.getOwnPropertyDescriptor(proto, "cookie");
  const write = own?.set;
  if (own && write) {
    Object.defineProperty(proto, "cookie", {
      ...own,
      set(this: unknown, value: unknown) {
        write.call(this, lasting(String(value), now()));
      },
    });
  }
  const store = win.CookieStore?.prototype;
  const set = store?.set;
  if (store && set) {
    store.set = function (this: unknown, ...args: unknown[]) {
      const given = args[0] as { expires?: unknown } | undefined;
      if (typeof given === "object" && typeof given?.expires === "number") {
        args = [{ ...given, expires: realNow() + given.expires - now() }];
      }
      return set.apply(this, args);
    };
  }
}

/** `cookie`, as `document.cookie` is given it, with a `max-age` in place of
 * what its `expires` says at `now`. Browsers go by `max-age` over `expires`. */
function lasting(cookie: string, now: number): string {
  let at = NaN;
  for (const attribute of cookie.split(";").slice(1)) {
    const [name = "", ...value] = attribute.split("=");
    const called = name.trim().toLowerCase();
    if (called === "max-age") return cookie;
    if (called === "expires") at = Date.parse(value.join("="));
  }
  return Number.isNaN(at) ? cookie : `${cookie}; max-age=${Math.max(0, Math.ceil((at - now) / 1000))}`;
}

/** `Date` reading the clock: `new Date()`, `Date()` and `Date.now()`. */
function installDate(win: ClockWindow, now: () => number): void {
  const NativeDate = win.Date;
  function VirtualDate(this: unknown, ...args: unknown[]): unknown {
    if (!new.target) return new NativeDate(now()).toString();
    return Reflect.construct(NativeDate, args.length === 0 ? [now()] : args, new.target);
  }
  Object.setPrototypeOf(VirtualDate, NativeDate);
  VirtualDate.prototype = NativeDate.prototype;
  Object.defineProperty(NativeDate.prototype, "constructor", {
    value: VirtualDate,
    configurable: true,
    writable: true,
    enumerable: false,
  });
  Object.defineProperty(VirtualDate, "name", { value: "Date" });
  Object.defineProperty(VirtualDate, "length", { value: 7 });
  Object.defineProperty(VirtualDate, "now", { value: now, configurable: true, writable: true });
  win.Date = VirtualDate as unknown as DateConstructor;

  // Formatting without a date formats now.
  const proto = win.Intl?.DateTimeFormat?.prototype;
  if (!proto) return;
  const format = Object.getOwnPropertyDescriptor(proto, "format");
  const get = format?.get;
  if (get) {
    // The same function on every read, as the browser's.
    const bound = new WeakMap<object, (d?: Date | number) => string>();
    Object.defineProperty(proto, "format", {
      ...format,
      get(this: Intl.DateTimeFormat) {
        let wrapped = bound.get(this);
        if (!wrapped) {
          const f = get.call(this) as (d?: Date | number) => string;
          wrapped = (d?: Date | number) => f(d === undefined ? now() : d);
          bound.set(this, wrapped);
        }
        return wrapped;
      },
    });
  }
  const toParts = proto.formatToParts;
  proto.formatToParts = function (this: Intl.DateTimeFormat, d?: Date | number) {
    return toParts.call(this, d === undefined ? now() : d);
  };
}

/** `Math.random`, `crypto.getRandomValues` and `crypto.randomUUID`, seeded. */
function installRandom(win: ClockWindow, next: () => number): void {
  win.Math.random = () => ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992;
  const crypto = win.crypto;
  if (!crypto) return;
  const fill = (bytes: Uint8Array) => {
    for (let i = 0; i < bytes.length; i += 4) {
      const word = next();
      for (let j = 0; j < 4 && i + j < bytes.length; j++) bytes[i + j] = (word >>> (8 * j)) & 0xff;
    }
  };
  const getRandomValues = crypto.getRandomValues;
  Object.defineProperty(crypto, "getRandomValues", {
    configurable: true,
    writable: true,
    value<T extends ArrayBufferView | null>(array: T): T {
      // The browser's own checks (type, quota) still apply.
      getRandomValues.call(crypto, array);
      if (array) fill(new Uint8Array(array.buffer, array.byteOffset, array.byteLength));
      return array;
    },
  });
  if (typeof crypto.randomUUID !== "function") return;
  Object.defineProperty(crypto, "randomUUID", {
    configurable: true,
    writable: true,
    value(): string {
      const b = new Uint8Array(16);
      fill(b);
      b[6] = (b[6]! & 0x0f) | 0x40;
      b[8] = (b[8]! & 0x3f) | 0x80;
      const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
      return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
    },
  });
}

/** Reports, once per kind, the time sources that stay on real time. */
function installEscapes(win: ClockWindow, send: (m: ClockMessage) => void): void {
  const seen = new Set<string>();
  const escaped = (api: string, detail: unknown) => {
    if (seen.has(api)) return;
    seen.add(api);
    send({ type: "clock.escaped", api, detail: String(detail) });
  };
  const w = win as unknown as Record<string, unknown>;
  for (const api of ["Worker", "SharedWorker"]) {
    const Native = w[api];
    if (typeof Native !== "function") continue;
    const Escaping = function (this: unknown, ...args: unknown[]) {
      if (!new.target) throw new TypeError(`Failed to construct '${api}': Please use the 'new' operator`);
      escaped(api, args[0]);
      return Reflect.construct(Native, args, new.target);
    };
    Escaping.prototype = (Native as { prototype: unknown }).prototype;
    Object.defineProperty(Escaping, "name", { value: api });
    w[api] = Escaping;
  }
  const container = win.navigator?.serviceWorker;
  const register = container?.register;
  if (container && typeof register === "function") {
    container.register = function (this: unknown, ...args: unknown[]) {
      escaped("ServiceWorker", args[0]);
      return register.apply(this, args);
    };
  }
}

/**
 * Pauses each running animation the page has on the document's timeline,
 * then moves the ones it paused with the clock. Returns the function that
 * does both; the clock calls it whenever it moves and the idle probe on
 * every look. Virtual time does not move between looks, so an animation
 * that started since the last look started at the clock's position: it
 * starts from 0, whatever real time passed before the probe saw it. One
 * that seems older (the page seeked it) keeps its time. Scroll-driven
 * animations, on other timelines, are left alone.
 */
function driveAnimations(win: ClockWindow, now: () => number): () => void {
  const driven = new Map<ClockAnimation, { t0: number; c0: number }>();
  let lastLook = 0;
  return () => {
    const doc = win.document;
    const all = doc?.getAnimations?.();
    if (!doc || !all) return;
    const timeline = doc.timeline;
    const look = Number(timeline?.currentTime);
    for (const a of all) {
      if (a.playState !== "running" || a.timeline !== timeline || driven.has(a)) continue;
      const current = a.currentTime;
      if (typeof current !== "number") continue;
      const started = a.startTime;
      const c0 = typeof started === "number" && started >= lastLook ? 0 : current;
      a.pause();
      driven.set(a, { t0: now(), c0 });
    }
    if (Number.isFinite(look)) lastLook = look;
    for (const [a, { t0, c0 }] of driven) {
      if (a.playState !== "paused") {
        driven.delete(a);
        continue;
      }
      const t = c0 + (now() - t0) * a.playbackRate;
      const end = Number(a.effect?.getComputedTiming?.().endTime ?? Infinity);
      if ((a.playbackRate >= 0 && t >= end) || (a.playbackRate < 0 && t <= 0)) {
        driven.delete(a);
        a.finish();
      } else {
        a.currentTime = t;
      }
    }
  };
}
