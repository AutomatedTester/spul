// The service's virtual clock. Under `clock = "virtual"` in `welcome`, the
// probe takes over `Date`, `performance.now`, `process.hrtime` (and
// `hrtime.bigint`), `setTimeout`, `setInterval`, `setImmediate` and
// `Math.random`, so that time moves only when the daemon sends
// `clock.advance`. See spec/probe.md, "Service probes".
//
// - A timer due at or before the clock's position, such as
//   `setTimeout(f, 0)` or `setImmediate(f)`, runs as an ordinary task on the
//   runtime's own `setImmediate`, and is the service's work until it has
//   run.
// - A timer due later waits for `clock.advance`, which runs every timer due
//   at or before `to_ms` in due order (ties in the order they were set),
//   with the clock at each one's due time, letting the event loop turn
//   after each, then leaves the clock at `to_ms`.
// - While a timer that keeps the process alive (one not `unref`ed) waits,
//   the probe keeps its connection to the daemon referenced, so a process
//   with nothing but timers left does not exit before the daemon moves the
//   clock.

import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";

/** The reply to `clock.advance` and `clock.now` (`ProbeClockState`). */
export interface ClockState {
  now_ms: number;
  fired: number;
  pending: number;
  next_due_ms: number | null;
}

/** The runtime's own time and timers, taken before the probe replaces them. */
export interface Natives {
  Date: DateConstructor;
  setImmediate: typeof setImmediate;
  clearImmediate: typeof clearImmediate;
  setTimeout: typeof setTimeout;
  clearTimeout: typeof clearTimeout;
  setInterval: typeof setInterval;
  clearInterval: typeof clearInterval;
  random: () => number;
}

/** Takes the runtime's own time and timers. Call it before installing. */
export function natives(): Natives {
  return {
    Date: globalThis.Date,
    setImmediate: globalThis.setImmediate,
    clearImmediate: globalThis.clearImmediate,
    setTimeout: globalThis.setTimeout,
    clearTimeout: globalThis.clearTimeout,
    setInterval: globalThis.setInterval,
    clearInterval: globalThis.clearInterval,
    random: Math.random,
  };
}

/** What the clock tells the rest of the probe. */
export interface ClockHooks {
  /** A due timer is waiting to run: it is work until `end` is called. */
  due(id: string): () => void;
  /** The pending timers changed, so `nextDue` may have. */
  changed(): void;
  /** Whether a waiting timer should keep the process alive. */
  keepAlive(on: boolean): void;
  /** A callback threw: report it as the runtime would. */
  error(e: unknown): void;
}

type Kind = "setTimeout" | "setInterval" | "setImmediate";

interface Timer {
  id: number;
  kind: Kind;
  due: number;
  /** For an interval, its period; for a timeout, its delay. */
  delay: number;
  callback: (...args: unknown[]) => unknown;
  args: unknown[];
  ref: boolean;
  /** Runs when the clock passes it, but is neither reported nor work. */
  quiet: boolean;
  /** Waiting for `clock.advance` (in `pending`), queued to run now, or done. */
  state: "pending" | "queued" | "done";
  /** While queued: the runtime's immediate that runs it, and its work's end. */
  immediate?: NodeJS.Immediate | undefined;
  end?: (() => void) | undefined;
  /** Once the clock is released: the runtime's timer that runs it. */
  native?: NodeJS.Timeout | undefined;
  handle: VirtualTimer;
}

const MAX_DELAY_MS = 2 ** 31 - 1;
/**
 * Virtual timers' ids start here, far above the runtime's own (its async
 * ids), so a number passed to `clearTimeout` names one or the other.
 */
const FIRST_ID = 2 ** 40;

/**
 * What `setTimeout`, `setInterval` and `setImmediate` return under the
 * virtual clock: the methods of Node.js's own `Timeout` and `Immediate`.
 */
export class VirtualTimer {
  #clock: VirtualClock;
  #timer: Timer;
  /**
   * When a timeout or an interval was started, as Node.js's own say. Nothing
   * here reads it, since timers due now run together. Next.js looks for it,
   * and sets it, to be sure that they do.
   */
  declare _idleStart?: number;
  constructor(clock: VirtualClock, timer: Timer) {
    this.#clock = clock;
    this.#timer = timer;
    if (timer.kind !== "setImmediate") this.#start();
  }
  #start(): void {
    this._idleStart = Math.trunc(this.#clock.now - this.#clock.start);
  }
  ref(): this {
    this.#clock.setRef(this.#timer, true);
    return this;
  }
  unref(): this {
    this.#clock.setRef(this.#timer, false);
    return this;
  }
  hasRef(): boolean {
    return this.#timer.ref;
  }
  refresh(): this {
    this.#start();
    this.#clock.refresh(this.#timer);
    return this;
  }
  close(): this {
    this.#clock.clear(this);
    return this;
  }
  [Symbol.toPrimitive](): number {
    return this.#timer.id;
  }
  /** Not Node.js's: the timer's id, for `clearTimeout` with a number. */
  get id(): number {
    return this.#timer.id;
  }
  /** Not Node.js's: the timer itself, for the clock. */
  get timer(): Timer {
    return this.#timer;
  }
}
if (typeof Symbol.dispose === "symbol") {
  Object.defineProperty(VirtualTimer.prototype, Symbol.dispose, {
    configurable: true,
    writable: true,
    value(this: VirtualTimer) {
      this.close();
    },
  });
}

export class VirtualClock {
  /** Where the clock started: `performance.now()` is `now - start`. */
  readonly start: number;
  /** The seeded generator: `Math.random` and the `crypto` random numbers draw from it. */
  readonly next: () => number;
  readonly random: () => number;
  #now: number;
  /** Once released: the runtime's `Date.now()` when it was. */
  #releasedAt: number | undefined;
  /** While it moves: where to. */
  #to: number | undefined;
  /** Whether what runs was started by a timeout that a library set in the background. */
  #polling = new AsyncLocalStorage<true>();
  #natives: Natives;
  #hooks: ClockHooks;
  #pending: Timer[] = [];
  #queued = 0;
  #byId = new Map<number, Timer>();
  #nextId = FIRST_ID;
  #refs = 0;

  constructor(nowMs: number, seed: number, natives: Natives, hooks: ClockHooks) {
    this.#now = nowMs;
    this.start = nowMs;
    this.next = seededRandom(seed);
    this.random = floatFrom(this.next);
    this.#natives = natives;
    this.#hooks = hooks;
  }

  /**
   * The clock's position, a `Date.now` value. Once released, it runs on
   * from where it was at the runtime's own pace.
   */
  get now(): number {
    if (this.#releasedAt === undefined) return this.#now;
    return this.#now + Math.max(0, this.#natives.Date.now() - this.#releasedAt);
  }

  /** Whether the clock has been released to real time. */
  get released(): boolean {
    return this.#releasedAt !== undefined;
  }

  setTimeout = (callback: unknown, ms?: unknown, ...args: unknown[]): VirtualTimer | NodeJS.Timeout => {
    const setBy = whose();
    if (setBy === "runtime") return this.#natives.setTimeout(callback as () => void, ms as number, ...args) as unknown as NodeJS.Timeout;
    const delay = clampDelay(ms, 0);
    if (setBy !== "background" || typeof callback !== "function") return this.#add("setTimeout", callback, delay, args);
    // One of its timeouts led to this one, so the library most likely does
    // something again and again, and nobody counts how often. As the clock
    // moves far, that is done at the first and the last of its times (as
    // #skip has it for an interval), or hours are thousands of questions to
    // a database. What it does once from there, such as a retry, is as late.
    const again = delay > 0 && this.#to !== undefined && this.#polling.getStore();
    const times = again ? Math.max(1, Math.floor((this.#to! - this.now) / delay)) : 1;
    const polling = this.#polling;
    const run = function (this: unknown, ...its: unknown[]) {
      return polling.run(true, () => callback.apply(this, its));
    };
    return this.#add("setTimeout", run, delay, args, true, this.now + times * delay);
  };

  setInterval = (callback: unknown, ms?: unknown, ...args: unknown[]): VirtualTimer | NodeJS.Timeout => {
    const setBy = whose();
    if (setBy === "runtime") return this.#natives.setInterval(callback as () => void, ms as number, ...args) as unknown as NodeJS.Timeout;
    return this.#add("setInterval", callback, clampDelay(ms, 1), args, setBy === "background");
  };

  setImmediate = (callback: unknown, ...args: unknown[]): VirtualTimer =>
    this.#add("setImmediate", callback, 0, args);

  /**
   * A timer that runs once the clock has reached it, but that the daemon
   * hears nothing of: it is no reason to stop the clock, and no work.
   */
  quiet = (kind: "setTimeout" | "setInterval", callback: () => void, ms: number): VirtualTimer =>
    this.#add(kind, callback, clampDelay(ms, kind === "setInterval" ? 1 : 0), [], true);

  /** `clearTimeout` and `clearInterval`, for virtual timers or the runtime's own. */
  clear = (handle: unknown): void => {
    const timer = this.#find(handle);
    if (timer) this.#finish(timer);
    else if (handle != null) this.#natives.clearTimeout(handle as Parameters<typeof clearTimeout>[0]);
  };

  /** `clearImmediate`, for virtual timers or the runtime's own. */
  clearImmediate = (handle: unknown): void => {
    const timer = this.#find(handle);
    if (timer) this.#finish(timer);
    else if (handle != null) this.#natives.clearImmediate(handle as NodeJS.Immediate);
  };

  /** When the earliest timer that is not due yet falls due, or `null`; quiet ones apart. */
  nextDue(): number | null {
    return this.#pending.find((t) => !t.quiet)?.due ?? null;
  }

  /** The clock's state, counting `fired` timers. */
  state(fired = 0): ClockState {
    const waiting = this.#pending.reduce((n, t) => (t.quiet ? n : n + 1), 0);
    return { now_ms: this.now, fired, pending: waiting + this.#queued, next_due_ms: this.nextDue() };
  }

  /**
   * Runs every timer due at or before `to`, in due order, then leaves the
   * clock at `to`. Throws when `to` is before the clock's position.
   */
  async advance(to: number): Promise<ClockState> {
    if (this.released) throw new Error("the clock was released to real time");
    if (!Number.isFinite(to)) throw new Error(`clock.advance needs a finite to_ms, not ${to}`);
    if (to < this.#now) throw new Error(`clock.advance to ${to} is before the clock's position, ${this.#now}`);
    let fired = 0;
    this.#to = to;
    try {
      for (;;) {
        const timer = this.#pending[0];
        if (!timer || timer.due > to) break;
        // It stops keeping the process alive only after it has run, so an
        // interval that sets itself again does not let go in between.
        const held = timer.ref;
        this.#remove(timer, false);
        if (timer.due > this.#now) this.#now = timer.due;
        if (!timer.quiet) fired++;
        if (timer.quiet) this.#skip(timer, to);
        this.#run(timer);
        if (held) this.#countRef(-1);
        this.#hooks.changed();
        // Let the event loop turn, so what the callback started (promises,
        // due-now timers, I/O already waiting) runs at this time too.
        await new Promise<void>((resolve) => this.#natives.setImmediate(resolve));
      }
    } finally {
      this.#to = undefined;
    }
    this.#now = to;
    this.#hooks.changed();
    return this.state(fired);
  }

  /**
   * Hands the clock to real time, for when the daemon has gone: it runs on
   * from its position, each waiting timer runs on the runtime's own timer
   * after what was left of its delay, and new timers are the runtime's.
   */
  release(): void {
    if (this.released) return;
    this.#releasedAt = this.#natives.Date.now();
    this.#to = undefined;
    const waiting = this.#pending;
    this.#pending = [];
    for (const timer of waiting) {
      if (timer.ref) this.#countRef(-1);
      // One put off to the last of its times is due after its delay again.
      timer.due = Math.min(timer.due, this.#now + timer.delay);
      this.#arm(timer);
    }
    this.#hooks.changed();
  }

  setRef(timer: Timer, on: boolean): void {
    if (timer.ref === on) return;
    timer.ref = on;
    if (timer.state === "pending") this.#countRef(on ? 1 : -1);
    const native = timer.native ?? timer.immediate;
    if (native) {
      if (on) native.ref();
      else native.unref();
    }
  }

  /** Node.js's `refresh()`: starts the delay again, even after it ran. */
  refresh(timer: Timer): void {
    if (timer.state === "queued") return;
    if (timer.state === "pending") this.#remove(timer);
    if (timer.native) this.#natives.clearTimeout(timer.native);
    this.#byId.set(timer.id, timer);
    this.#schedule(timer, this.now + timer.delay);
  }

  #find(handle: unknown): Timer | undefined {
    if (handle instanceof VirtualTimer) return handle.timer;
    if (typeof handle === "number" || typeof handle === "string") return this.#byId.get(Number(handle));
    return undefined;
  }

  #add(kind: Kind, callback: unknown, delay: number, args: unknown[], quiet = false, due = this.now + delay): VirtualTimer {
    if (typeof callback !== "function") {
      throw new TypeError(`The "callback" argument must be of type function. Received ${typeof callback}`);
    }
    const timer = {
      id: this.#nextId++,
      kind,
      due: 0,
      delay,
      // As the runtime's own timers do, it runs in the context it is set in.
      callback: AsyncResource.bind(callback as Timer["callback"]),
      args,
      ref: true,
      quiet,
      state: "done",
    } as Timer;
    timer.handle = new VirtualTimer(this, timer);
    this.#byId.set(timer.id, timer);
    this.#schedule(timer, due);
    return timer.handle;
  }

  #schedule(timer: Timer, due: number): void {
    timer.due = due;
    if (due <= this.now) {
      this.#queue(timer);
      return;
    }
    if (this.released) {
      this.#arm(timer);
      return;
    }
    timer.state = "pending";
    // After every timer due at the same time or earlier: ties run in the
    // order they were set.
    const at = this.#pending.findIndex((t) => t.due > due);
    if (at < 0) this.#pending.push(timer);
    else this.#pending.splice(at, 0, timer);
    if (timer.ref) this.#countRef(1);
    this.#hooks.changed();
  }

  /** Once released: runs a waiting timer on the runtime's own timer. */
  #arm(timer: Timer): void {
    timer.state = "pending";
    timer.native = this.#natives.setTimeout(() => {
      timer.native = undefined;
      if (timer.state !== "pending") return;
      timer.state = "done";
      this.#run(timer);
    }, Math.max(0, timer.due - this.now));
    if (!timer.ref) timer.native.unref();
  }

  /** A timer due now runs as an ordinary task, and is work until it has. */
  #queue(timer: Timer): void {
    timer.state = "queued";
    if (!timer.quiet) {
      this.#queued++;
      timer.end = this.#hooks.due(`${timer.kind}#${timer.id}`);
    }
    timer.immediate = this.#natives.setImmediate(() => {
      if (timer.state !== "queued") return;
      if (!timer.quiet) this.#queued--;
      const end = timer.end;
      timer.immediate = undefined;
      timer.end = undefined;
      try {
        this.#run(timer);
      } finally {
        end?.();
      }
    });
    if (!timer.ref) timer.immediate.unref();
  }

  #run(timer: Timer): void {
    timer.state = "done";
    if (timer.kind === "setInterval") this.#schedule(timer, timer.due + timer.delay);
    else this.#byId.delete(timer.id);
    try {
      timer.callback.apply(timer.handle, timer.args);
    } catch (e) {
      this.#hooks.error(e);
    }
  }

  /** A quiet interval runs at the first and the last of the times it is due by `to`: nobody counts them. */
  #skip(timer: Timer, to: number): void {
    if (timer.kind !== "setInterval") return;
    const last = timer.due + Math.floor((to - timer.due) / timer.delay) * timer.delay;
    timer.due = Math.max(timer.due, last - timer.delay);
  }

  #finish(timer: Timer): void {
    if (timer.native) {
      this.#natives.clearTimeout(timer.native);
      timer.native = undefined;
    } else if (timer.state === "pending") {
      this.#remove(timer);
      this.#hooks.changed();
    }
    if (timer.state === "queued") {
      if (!timer.quiet) this.#queued--;
      if (timer.immediate) this.#natives.clearImmediate(timer.immediate);
      timer.immediate = undefined;
      timer.end?.();
      timer.end = undefined;
    }
    timer.state = "done";
    this.#byId.delete(timer.id);
  }

  /** Takes a waiting timer out of `pending`. */
  #remove(timer: Timer, count = true): void {
    const at = this.#pending.indexOf(timer);
    if (at >= 0) {
      this.#pending.splice(at, 1);
      if (count && timer.ref) this.#countRef(-1);
    }
    timer.state = "done";
  }

  #countRef(delta: number): void {
    const before = this.#refs > 0;
    this.#refs += delta;
    const after = this.#refs > 0;
    if (before !== after) this.#hooks.keepAlive(after);
  }
}

// A library that waits so for a server to answer, or to close a connection.
// BullMQ keeps its hold on a job so too, which Redis lets go of on real time,
// and pg-boss gives its listening connection a time to answer in.
const DATABASE_DRIVER = /[\\/]node_modules[\\/](?:(?:pg|pg-pool|mysql2|mariadb|ioredis|@redis[\\/]client|bullmq|mongodb)[\\/]|pg-boss[\\/]dist[\\/]db\.js:)/;
const MONGODB_DRIVER = /[\\/]node_modules[\\/]mongodb[\\/]/;
// A library that does things in the background: maintenance, heartbeats.
const IN_THE_BACKGROUND = /[\\/]node_modules[\\/]pg-boss[\\/]/;

let by: "runtime" | "background" | undefined;

function setBy<T>(whom: NonNullable<typeof by>, fn: () => T): T {
  const was = by;
  by = whom;
  try {
    return fn();
  } finally {
    by = was;
  }
}

/** Calls `fn`, whose timers a library sets on its own account, wherever its files are. */
export const inBackground = <T>(fn: () => T): T => setBy("background", fn);

/** Calls `fn`, whose timers wait for what takes real time, as a database driver's do. */
export const onRealTime = <T>(fn: () => T): T => setBy("runtime", fn);

/**
 * Who sets the timer that the function calling this was called to set.
 *
 * - `runtime`: a library bundled in Node.js itself, such as fetch's HTTP
 *   client (undici), which reads the global `setTimeout` when it runs, or a
 *   database driver. What they wait for takes real time, so they keep the
 *   runtime's own timers: moved on by an hour, a connection being made would
 *   be given up.
 * - `background`: a library, for what it does on its own account. The
 *   service waits for none of it.
 * - `service`: the service, or a library on its behalf.
 */
export function whose(): "runtime" | "background" | "service" {
  const { stack, caller } = asking();
  if (stack.includes("node:internal/deps/")) return "runtime";
  if (DATABASE_DRIVER.test(caller)) return "runtime";
  return by ?? (IN_THE_BACKGROUND.test(caller) ? "background" : "service");
}

/** Whether MongoDB's driver asked for the timer that the function calling this was called to set. */
export const isMongodbs = (): boolean => MONGODB_DRIVER.test(asking().caller);

/** Who asked the function that called the one calling this. */
function asking(): { stack: string; caller: string } {
  const limit = Error.stackTraceLimit;
  Error.stackTraceLimit = 5;
  const stack = new Error().stack ?? "";
  Error.stackTraceLimit = limit;
  // The error's own line, this function, the one that calls it, the one that
  // sets the timer, and then the one that asked for it. A library further up
  // only called the service's code.
  return { stack, caller: stack.split("\n")[4] ?? "" };
}

/** Node.js's delays: whole milliseconds, out-of-range ones read as `min`. */
function clampDelay(ms: unknown, min: number): number {
  const delay = Math.trunc(Number(ms));
  if (!(delay > 0) || delay > MAX_DELAY_MS) return min;
  return Math.max(delay, min);
}

/**
 * The page's generator (probe/web's `seededRandom`): xoshiro128** seeded
 * through splitmix32, so one seed gives the same numbers in the page and
 * in a Node.js service.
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

/** `Math.random` from `seededRandom`, as the page's clock probe makes it. */
export function seededFloat(seed: number): () => number {
  return floatFrom(seededRandom(seed));
}

function floatFrom(next: () => number): () => number {
  return () => ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992;
}

/** A `Date` whose `now()` and argument-less constructor read `now`. */
export function virtualDate(RealDate: DateConstructor, now: () => number): DateConstructor {
  function VirtualDate(this: unknown, ...args: unknown[]): unknown {
    if (!new.target) return new RealDate(now()).toString();
    return Reflect.construct(RealDate, args.length ? args : [now()], new.target);
  }
  Object.setPrototypeOf(VirtualDate, RealDate);
  // Its own properties too, and not only by inheritance: Next.js copies them
  // to a Date of its own.
  const own = Object.getOwnPropertyDescriptors(RealDate) as PropertyDescriptorMap;
  own.now = { ...own.now, value: { now: () => now() }.now };
  delete own.prototype;
  Object.defineProperties(VirtualDate, own);
  VirtualDate.prototype = RealDate.prototype;
  return VirtualDate as unknown as DateConstructor;
}

/**
 * Puts the clock in place of the runtime's: globals, and the `timers`
 * module, which the caller passes so the clock stays testable.
 */
export function installClock(clock: VirtualClock, RealDate: DateConstructor, timers: Record<string, unknown>): void {
  const g = globalThis as Record<string, unknown>;
  g.Date = virtualDate(RealDate, () => clock.now);
  const perf = globalThis.performance as { now: () => number };
  perf.now = () => clock.now - clock.start;
  const hrtime = ((prev?: [number, number]) => {
    const ns = BigInt(Math.round((clock.now - clock.start) * 1e6));
    let s = Number(ns / 1_000_000_000n);
    let n = Number(ns % 1_000_000_000n);
    if (prev) {
      s -= prev[0];
      n -= prev[1];
      if (n < 0) {
        s--;
        n += 1e9;
      }
    }
    return [s, n];
  }) as NodeJS.HRTime;
  hrtime.bigint = () => BigInt(Math.round((clock.now - clock.start) * 1e6));
  process.hrtime = hrtime;
  process.uptime = () => (clock.now - clock.start) / 1000;
  Math.random = clock.random;
  for (const target of [g, timers]) {
    target.setTimeout = clock.setTimeout;
    target.setInterval = clock.setInterval;
    target.setImmediate = clock.setImmediate;
    target.clearTimeout = clock.clear;
    target.clearInterval = clock.clear;
    target.clearImmediate = clock.clearImmediate;
  }
}

function fill(bytes: Uint8Array, next: () => number): void {
  for (let i = 0; i < bytes.length; i += 4) {
    const word = next();
    for (let j = 0; j < 4 && i + j < bytes.length; j++) bytes[i + j] = (word >>> (8 * j)) & 0xff;
  }
}

/** A version 4 UUID drawn from `next`. */
export function uuidFrom(next: () => number): `${string}-${string}-${string}-${string}-${string}` {
  const b = new Uint8Array(16);
  fill(b, next);
  b[6] = (b[6]! & 0x0f) | 0x40;
  b[8] = (b[8]! & 0x3f) | 0x80;
  const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/**
 * `crypto.getRandomValues` and `crypto.randomUUID`, in the global `crypto`
 * and in `node:crypto`, drawn from `next` as the page's are. The runtime's
 * own checks on `getRandomValues` still apply.
 */
export function installRandom(next: () => number, webcrypto: Crypto, nodeCrypto: Record<string, unknown>): void {
  const getRandomValues = webcrypto.getRandomValues.bind(webcrypto);
  const seededValues = <T extends ArrayBufferView | null>(array: T): T => {
    getRandomValues(array as never);
    if (array) fill(new Uint8Array(array.buffer, array.byteOffset, array.byteLength), next);
    return array;
  };
  const randomUUID = () => uuidFrom(next);
  for (const [name, value] of [
    ["getRandomValues", seededValues],
    ["randomUUID", randomUUID],
  ] as const) {
    Object.defineProperty(webcrypto, name, { configurable: true, writable: true, value });
  }
  for (const [name, value] of [
    ["getRandomValues", seededValues],
    ["randomUUID", randomUUID],
  ] as const) {
    try {
      Object.defineProperty(nodeCrypto, name, { configurable: true, enumerable: true, writable: true, value });
    } catch {
      // Not replaceable in this Node.js: it stays the runtime's.
    }
  }
}

/** Sets the random bytes' generator apart from the application's. */
const BYTES_SEED = 0x62797465;

/** The generator `installRandomBytes` draws from in a world with this seed. */
export const bytesRandom = (seed: number): (() => number) => seededRandom((seed ^ BYTES_SEED) >>> 0);

/**
 * `randomBytes`, `randomFill`, `randomFillSync` and `randomInt` of
 * `node:crypto`, which libraries make ids and tokens with, drawn from `next`.
 * Give it a generator of its own: a library that draws an id then does not
 * change what the application draws. The runtime's own functions still do the
 * checks and call back. The probe's connection keeps the real ones (ws.ts).
 */
export function installRandomBytes(next: () => number, nodeCrypto: Record<string, unknown>): void {
  type Callback = (error: Error | null, value?: unknown) => void;
  type Native = (...args: unknown[]) => unknown;
  const { randomBytes, randomFill, randomFillSync, randomInt } = nodeCrypto as Record<string, Native>;
  if (!randomBytes || !randomFill || !randomFillSync || !randomInt) return;

  const float = floatFrom(next);
  const draw = (length: number) => {
    const bytes = new Uint8Array(length);
    fill(bytes, next);
    return bytes;
  };
  /** The bytes that `randomFill(target, offset, size)` fills: both count the target's elements. */
  const part = (target: ArrayBuffer | ArrayBufferView, offset?: unknown, size?: unknown) => {
    const width = (target as { BYTES_PER_ELEMENT?: number }).BYTES_PER_ELEMENT ?? 1;
    const from = ((offset as number | undefined) ?? 0) * width;
    const length = size === undefined ? target.byteLength - from : (size as number) * width;
    return ArrayBuffer.isView(target)
      ? new Uint8Array(target.buffer, target.byteOffset + from, length)
      : new Uint8Array(target, from, length);
  };

  const seeded: Record<string, Native> = {
    randomBytes(size, callback) {
      if (callback === undefined) {
        const bytes = randomBytes(size) as Buffer;
        bytes.set(draw(bytes.length));
        return bytes;
      }
      // Drawn when asked, not when answered: answers come in any order.
      let drawn = new Uint8Array(0);
      const answer: Callback = (error, bytes) => {
        if (!error) (bytes as Buffer).set(drawn);
        (callback as Callback)(error, bytes);
      };
      randomBytes(size, typeof callback === "function" ? answer : callback);
      drawn = draw(size as number);
      return undefined;
    },
    randomFillSync(target, offset, size) {
      randomFillSync(target, offset, size);
      const bytes = part(target as ArrayBufferView, offset, size);
      bytes.set(draw(bytes.length));
      return target;
    },
    randomFill(target, ...rest) {
      const at = rest.findIndex((one) => typeof one === "function");
      if (at < 0) return randomFill(target, ...rest);
      const callback = rest[at];
      rest.length = at;
      let drawn = new Uint8Array(0);
      const answer: Callback = (error, filled) => {
        if (!error) part(target as ArrayBufferView, ...rest).set(drawn);
        (callback as Callback)(error, filled);
      };
      randomFill(target, ...rest, answer);
      drawn = draw(part(target as ArrayBufferView, ...rest).length);
      return undefined;
    },
    randomInt(...args) {
      const callback = typeof args.at(-1) === "function" ? (args.pop() as Callback) : undefined;
      const [min, max] = args[1] === undefined ? [0, args[0]] : args;
      let drawn = 0;
      if (callback) randomInt(...args, (error: Error | null) => callback(error, drawn));
      else randomInt(...args);
      drawn = (min as number) + Math.floor(float() * ((max as number) - (min as number)));
      return callback ? undefined : drawn;
    },
  };
  for (const [name, value] of Object.entries(seeded)) {
    Object.defineProperty(nodeCrypto, name, { configurable: true, enumerable: true, writable: true, value });
  }
}
