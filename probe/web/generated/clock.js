// Generated from probe/web/src/clock.ts by `npm run bundle -w probe/web`. Do not edit.
"use strict";
var __spulClock = (() => {
  var __defProp = Object.defineProperty;
  var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
  var __getOwnPropNames = Object.getOwnPropertyNames;
  var __hasOwnProp = Object.prototype.hasOwnProperty;
  var __export = (target, all) => {
    for (var name in all)
      __defProp(target, name, { get: all[name], enumerable: true });
  };
  var __copyProps = (to, from, except, desc) => {
    if (from && typeof from === "object" || typeof from === "function") {
      for (let key of __getOwnPropNames(from))
        if (!__hasOwnProp.call(to, key) && key !== except)
          __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
    }
    return to;
  };
  var __toCommonJS = (mod) => __copyProps(__defProp({}, "__esModule", { value: true }), mod);

  // src/clock.ts
  var clock_exports = {};
  __export(clock_exports, {
    CHAIN_MS: () => CHAIN_MS,
    CLOCK: () => CLOCK,
    FRAME_MS: () => FRAME_MS,
    TIMER: () => TIMER,
    VirtualClock: () => VirtualClock,
    installClock: () => installClock,
    installClockOn: () => installClockOn,
    seededRandom: () => seededRandom
  });

  // src/probe.ts
  function probeGlobal(win) {
    const g = win;
    return g.__spulProbe ??= {
      handlers: {},
      call(command) {
        const handle = this.handlers[command.type];
        if (!handle) throw new Error(`the probe has no handler for ${command.type}`);
        return handle(command);
      }
    };
  }
  function taskQueue(win) {
    const { __spulProbe: probe } = win;
    const Channel = probe?.MessageChannel ?? win.MessageChannel ?? globalThis.MessageChannel;
    const channel = new Channel();
    const queue = [];
    channel.port1.onmessage = () => queue.shift()?.();
    win.addEventListener?.(
      "pageshow",
      (e) => {
        if (e?.persisted) {
          queue.forEach(() => channel.port2.postMessage(null));
        }
      },
      { capture: true, passive: true }
    );
    return (cb) => {
      queue.push(cb);
      channel.port2.postMessage(null);
    };
  }
  function clockLink(win) {
    return probeGlobal(win).clock ??= {
      virtual: false,
      reasons: () => [],
      soonDue: () => void 0,
      carry: () => () => {
      },
      changed: () => {
      },
      mark: () => {
      },
      settled: () => {
      }
    };
  }

  // src/refresh.ts
  var LATEST_MS = 2 ** 31 - 1;
  function parseRefresh(content) {
    const found = /^\s*(\d*)([\d.]*)(?:$|(?=[;,\s])\s*[;,]?\s*(.*)$)/s.exec(content);
    if (!found || !(found[1] || found[2])) return void 0;
    const ms = Number(found[1]) * 1e3;
    if (ms > LATEST_MS) return void 0;
    let url = found[3] ?? "";
    url = /^url\s*=\s*(.*)$/is.exec(url)?.[1] ?? url;
    const quote = url[0];
    if (quote === '"' || quote === "'") url = url.slice(1).split(quote)[0];
    return { ms, url: url.trim() };
  }
  var EARLY_MS = 50;
  function scripted() {
    const stack = new Error().stack;
    const frames = typeof stack === "string" ? stack.split("\n").filter((l) => l && !/^\w*Error/.test(l)) : [];
    return frames.length > 2;
  }
  function holdRefresh(win, setTimer, realNow) {
    const { navigation, location } = win;
    if (!navigation || !location || !win.addEventListener) return;
    let held;
    const hold = () => {
      const all = [...win.document?.querySelectorAll?.('meta[http-equiv="refresh" i]') ?? []];
      const read = all.map((meta) => parseRefresh(meta.content ?? ""));
      const first = read.filter((r) => r !== void 0).sort((a, b) => a.ms - b.ms)[0];
      if (!first) return;
      let target = location.href;
      try {
        if (first.url) target = new URL(first.url, win.document?.baseURI ?? location.href).href;
      } catch {
        return;
      }
      if (/^javascript:/i.test(target)) return;
      held = { target, from: realNow() + first.ms - EARLY_MS };
      setTimer(() => target === location.href ? location.reload() : location.replace(target), first.ms);
    };
    navigation.addEventListener("navigate", (e) => {
      if (!held || !e.cancelable || e.userInitiated || scripted()) return;
      if (e.destination.url !== held.target || realNow() < held.from) return;
      held = void 0;
      e.preventDefault();
    });
    win.addEventListener("load", hold, { once: true });
  }

  // src/clock.ts
  var TIMER = "timer";
  var CLOCK = "clock";
  var FRAME_MS = 1e3 / 60;
  var NESTING_LIMIT = 5;
  var CLAMP_MS = 4;
  var CHAIN_MS = 1e3;
  var IDLE_MS = 50;
  var MAX_DELAY_MS = 2 ** 31 - 1;
  var VirtualClock = class {
    #start;
    #hooks;
    #soonMs;
    #now;
    #timers = /* @__PURE__ */ new Map();
    #frame;
    #nextId = 1;
    #seq = 0;
    /** The nesting level of the timer running now, 0 outside timers. */
    #nesting = 0;
    /** The chain of the timer or frame running now, which what it sets joins. */
    #chain;
    #running = false;
    #advancing = false;
    #kicked = false;
    /** Bumped by each timer run, so a stale nesting reset does nothing. */
    #runs = 0;
    /** The periods of the intervals that were cleared in this task after they had run. */
    #stopped = [];
    /** The frame whose callbacks are running, so they can cancel each other. */
    #runningFrame;
    constructor(nowMs, hooks, soonMs = 0) {
      this.#soonMs = soonMs;
      this.#start = nowMs;
      this.#now = nowMs;
      this.#hooks = hooks;
    }
    /** The clock's position, a `Date.now` value (may have a fraction). */
    get now() {
      return this.#now;
    }
    /** Milliseconds since the document's start: `performance.now()`. */
    get sinceStart() {
      return this.#now - this.#start;
    }
    /** Sets a timer; `period` makes it an interval. Returns its id. */
    setTimer(run, ms, period, idle = false) {
      const nesting = this.#nesting + 1;
      const delay = clampDelay(ms, nesting);
      const id = this.#nextId++;
      const chain = { start: this.#chain?.start ?? this.#now };
      const again = period ? this.#stopped.indexOf(delay) : -1;
      if (again >= 0) this.#stopped.splice(again, 1);
      const short = delay <= this.#soonMs && again < 0;
      const timer = { id, due: this.#now + delay, seq: this.#seq++, nesting, chain, short, idle, run };
      if (period) timer.period = delay;
      if (again >= 0) timer.ran = true;
      this.#timers.set(id, timer);
      if (timer.due <= this.#now) this.#kick();
      else if (isSoon(timer)) this.#hooks.changed();
      return id;
    }
    /** Clears a timer or interval (`idle` for an idle callback). */
    clearTimer(id, idle = false) {
      const timer = this.#timers.get(Number(id));
      if (!timer || timer.idle !== idle) return;
      this.#timers.delete(timer.id);
      if (timer.ran && timer.period !== void 0) {
        this.#stopped.push(timer.period);
        if (this.#stopped.length === 1) this.#hooks.task(() => this.#stopped = []);
      }
      if (timer.due <= this.#now || isSoon(timer)) this.#hooks.changed();
    }
    /** Asks for the next animation frame. Returns the request's id. */
    requestFrame(cb) {
      const id = this.#nextId++;
      if (!this.#frame) {
        let index = Math.floor(this.sinceStart / FRAME_MS) + 1;
        if (this.#start + index * FRAME_MS <= this.#now) index++;
        this.#frame = { index, seq: this.#seq++, callbacks: /* @__PURE__ */ new Map() };
      }
      const { start, frames = this.#now } = this.#chain ?? { start: this.#now };
      const end = Math.min(frames + this.#soonMs, start + CHAIN_MS);
      this.#frame.callbacks.set(id, { run: cb, chain: { start, frames }, end });
      if (this.#frameDue(this.#frame) <= end) this.#hooks.changed();
      return id;
    }
    cancelFrame(id) {
      this.#runningFrame?.delete(Number(id));
      const frame = this.#frame;
      if (!frame) return;
      const cb = frame.callbacks.get(Number(id));
      if (!cb) return;
      frame.callbacks.delete(Number(id));
      if (frame.callbacks.size === 0) this.#frame = void 0;
      if (this.#frameDue(frame) <= cb.end) this.#hooks.changed();
    }
    #frameDue(frame) {
      return this.#start + frame.index * FRAME_MS;
    }
    /** `timer` while a timer due now waits or runs, or an advance runs. */
    reasons() {
      const due = this.#running || this.#advancing || [...this.#timers.values()].some((t) => t.due <= this.#now);
      return due ? [TIMER] : [];
    }
    /** When the earliest soon timer or frame falls due, if any waits. */
    soonDue() {
      let first = Infinity;
      for (const t of this.#timers.values()) {
        if (t.due > this.#now && t.due < first && isSoon(t)) first = t.due;
      }
      const frame = this.#frame;
      if (frame) {
        const due = this.#frameDue(frame);
        if (due < first && [...frame.callbacks.values()].some((cb) => due <= cb.end)) first = due;
      }
      return first === Infinity ? void 0 : first;
    }
    /** The clock as `clock.now` reports it; `fired` is what the command ran. */
    state(fired = 0) {
      const next = this.#next();
      return {
        now_ms: this.#now,
        fired,
        pending: this.#timers.size + (this.#frame ? 1 : 0),
        next_due_ms: next ? next.due : null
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
    async advance(to) {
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
    #yield() {
      return new Promise((resolve) => this.#hooks.task(resolve));
    }
    /** The earliest timer or frame, and how to run it. */
    #next() {
      let first;
      for (const t of this.#timers.values()) {
        if (!first || t.due < first.due || t.due === first.due && t.seq < first.seq) first = t;
      }
      const frame = this.#frame;
      const frameDue = frame ? this.#frameDue(frame) : Infinity;
      if (frame && (!first || frameDue < first.due || frameDue === first.due && frame.seq < first.seq)) {
        return { due: frameDue, run: () => this.#runFrame(frame) };
      }
      return first && { due: first.due, run: () => this.#runTimer(first) };
    }
    #runTimer(timer) {
      if (timer.period === void 0) {
        this.#timers.delete(timer.id);
      } else {
        const nesting = timer.nesting + 1;
        timer.period = clampDelay(timer.period, nesting);
        timer.nesting = nesting;
        timer.due += timer.period;
        timer.seq = this.#seq++;
      }
      const chained = timer.short || timer.period !== void 0;
      if (timer.period !== void 0) {
        timer.short = false;
        timer.ran = true;
      }
      this.#call(timer.nesting, chained ? timer.chain : void 0, timer.run);
    }
    /**
     * Runs a frame's callbacks in the order they were asked for, a task
     * apart so each one's microtasks run before the next. One cancelled by
     * an earlier one does not run.
     */
    async #runFrame(frame) {
      this.#frame = void 0;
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
        this.#runningFrame = void 0;
      }
    }
    /**
     * Runs a callback at a timer nesting level, in its chain. Both hold until
     * the next task, as the level does in a browser for the whole task: a
     * timer set from a promise continuation
     * (`await new Promise(r => setTimeout(r, 0))`) is nested too.
     */
    #call(nesting, chain, run) {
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
    #join(chain) {
      this.#chain = chain;
      const runs = ++this.#runs;
      this.#hooks.task(() => {
        if (this.#runs !== runs) return;
        this.#nesting = 0;
        this.#chain = void 0;
      });
    }
    /** The chain of what runs now, to join again when a request is answered. */
    carry() {
      const chain = this.#chain;
      return () => this.#join(chain);
    }
    /** Runs what is due now, one timer per task, unless an advance is. */
    #kick() {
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
  };
  function isSoon(timer) {
    return timer.short && timer.due <= timer.chain.start + CHAIN_MS;
  }
  function clampDelay(ms, nesting) {
    let delay = Math.trunc(Number(ms));
    if (!(delay > 0) || delay > MAX_DELAY_MS) delay = 0;
    if (nesting > NESTING_LIMIT && delay < CLAMP_MS) delay = CLAMP_MS;
    return delay;
  }
  function seededRandom(seed) {
    let x = seed >>> 0;
    const split = () => {
      x = x + 2654435769 >>> 0;
      let z = x;
      z = Math.imul(z ^ z >>> 16, 2246822507) >>> 0;
      z = Math.imul(z ^ z >>> 13, 3266489909) >>> 0;
      return (z ^ z >>> 16) >>> 0;
    };
    const s = [split(), split(), split(), split()];
    const rotl = (v, k) => (v << k | v >>> 32 - k) >>> 0;
    return () => {
      const result = Math.imul(rotl(Math.imul(s[1], 5) >>> 0, 7), 9) >>> 0;
      const t = s[1] << 9 >>> 0;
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
  function installClockOn(win, send, config, task) {
    const link = clockLink(win);
    link.native ??= {
      setTimeout: win.setTimeout.bind(win),
      clearTimeout: win.clearTimeout.bind(win),
      requestAnimationFrame: win.requestAnimationFrame.bind(win)
    };
    const report = (e) => {
      if (win.reportError) win.reportError(e);
      else queueMicrotask(() => {
        throw e;
      });
    };
    const drive = driveAnimations(win, () => clock.now);
    const animations = () => {
      try {
        drive();
      } catch (e) {
        report(e);
      }
    };
    const realNow = win.performance ? win.performance.now.bind(win.performance) : () => win.Date.now();
    const clock = new VirtualClock(config.now_ms, {
      task: task ?? taskQueue(win),
      report,
      changed: () => link.changed(),
      mark: (reason) => link.mark(reason),
      settled: () => link.settled(),
      moved: animations
    }, config.soon_ms);
    link.virtual = true;
    link.soonDue = () => clock.soonDue();
    link.carry = () => clock.carry();
    link.reasons = () => {
      animations();
      return clock.reasons();
    };
    const realDate = win.Date;
    installDate(win, () => Math.floor(clock.now));
    installCookies(win, () => clock.now, () => realDate.now());
    if (win.performance) {
      Object.defineProperty(win.performance, "now", {
        value: () => clock.sinceStart,
        configurable: true,
        writable: true
      });
    }
    const handler = (cb, args) => typeof cb === "function" ? () => void cb.apply(win, args) : () => void (0, eval)(String(cb));
    win.setTimeout = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, false);
    win.setInterval = (cb, ms, ...args) => clock.setTimer(handler(cb, args), ms, true);
    win.clearTimeout = (id) => clock.clearTimer(id);
    win.clearInterval = (id) => clock.clearTimer(id);
    win.requestAnimationFrame = (cb) => clock.requestFrame(cb);
    win.cancelAnimationFrame = (id) => clock.cancelFrame(id);
    win.requestIdleCallback = (cb) => clock.setTimer(
      () => {
        const end = realNow() + IDLE_MS;
        cb({ didTimeout: false, timeRemaining: () => Math.max(0, end - realNow()) });
      },
      0,
      false,
      true
    );
    win.cancelIdleCallback = (id) => clock.clearTimer(id, true);
    installRandom(win, seededRandom(config.seed));
    installEscapes(win, send);
    holdRefresh(win, (cb, ms) => clock.setTimer(cb, ms, false), realNow);
    const probe = probeGlobal(win);
    probe.handlers["clock.advance"] = (command) => clock.advance(Number(command.to_ms));
    probe.handlers["clock.now"] = () => clock.state();
    return clock;
  }
  function installClock(send, config) {
    return installClockOn(globalThis, send, config);
  }
  function installCookies(win, now, realNow) {
    const proto = win.Document?.prototype;
    const own = proto && Object.getOwnPropertyDescriptor(proto, "cookie");
    const write = own?.set;
    if (own && write) {
      Object.defineProperty(proto, "cookie", {
        ...own,
        set(value) {
          write.call(this, lasting(String(value), now()));
        }
      });
    }
    const store = win.CookieStore?.prototype;
    const set = store?.set;
    if (store && set) {
      store.set = function(...args) {
        const given = args[0];
        if (typeof given === "object" && typeof given?.expires === "number") {
          args = [{ ...given, expires: realNow() + given.expires - now() }];
        }
        return set.apply(this, args);
      };
    }
  }
  function lasting(cookie, now) {
    let at = NaN;
    for (const attribute of cookie.split(";").slice(1)) {
      const [name = "", ...value] = attribute.split("=");
      const called = name.trim().toLowerCase();
      if (called === "max-age") return cookie;
      if (called === "expires") at = Date.parse(value.join("="));
    }
    return Number.isNaN(at) ? cookie : `${cookie}; max-age=${Math.max(0, Math.ceil((at - now) / 1e3))}`;
  }
  function installDate(win, now) {
    const NativeDate = win.Date;
    function VirtualDate(...args) {
      if (!new.target) return new NativeDate(now()).toString();
      return Reflect.construct(NativeDate, args.length === 0 ? [now()] : args, new.target);
    }
    Object.setPrototypeOf(VirtualDate, NativeDate);
    VirtualDate.prototype = NativeDate.prototype;
    Object.defineProperty(NativeDate.prototype, "constructor", {
      value: VirtualDate,
      configurable: true,
      writable: true,
      enumerable: false
    });
    Object.defineProperty(VirtualDate, "name", { value: "Date" });
    Object.defineProperty(VirtualDate, "length", { value: 7 });
    Object.defineProperty(VirtualDate, "now", { value: now, configurable: true, writable: true });
    win.Date = VirtualDate;
    const proto = win.Intl?.DateTimeFormat?.prototype;
    if (!proto) return;
    const format = Object.getOwnPropertyDescriptor(proto, "format");
    const get = format?.get;
    if (get) {
      const bound = /* @__PURE__ */ new WeakMap();
      Object.defineProperty(proto, "format", {
        ...format,
        get() {
          let wrapped = bound.get(this);
          if (!wrapped) {
            const f = get.call(this);
            wrapped = (d) => f(d === void 0 ? now() : d);
            bound.set(this, wrapped);
          }
          return wrapped;
        }
      });
    }
    const toParts = proto.formatToParts;
    proto.formatToParts = function(d) {
      return toParts.call(this, d === void 0 ? now() : d);
    };
  }
  function installRandom(win, next) {
    win.Math.random = () => ((next() >>> 5) * 67108864 + (next() >>> 6)) / 9007199254740992;
    const crypto = win.crypto;
    if (!crypto) return;
    const fill = (bytes) => {
      for (let i = 0; i < bytes.length; i += 4) {
        const word = next();
        for (let j = 0; j < 4 && i + j < bytes.length; j++) bytes[i + j] = word >>> 8 * j & 255;
      }
    };
    const getRandomValues = crypto.getRandomValues;
    Object.defineProperty(crypto, "getRandomValues", {
      configurable: true,
      writable: true,
      value(array) {
        getRandomValues.call(crypto, array);
        if (array) fill(new Uint8Array(array.buffer, array.byteOffset, array.byteLength));
        return array;
      }
    });
    if (typeof crypto.randomUUID !== "function") return;
    Object.defineProperty(crypto, "randomUUID", {
      configurable: true,
      writable: true,
      value() {
        const b = new Uint8Array(16);
        fill(b);
        b[6] = b[6] & 15 | 64;
        b[8] = b[8] & 63 | 128;
        const hex = Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
        return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
      }
    });
  }
  function installEscapes(win, send) {
    const seen = /* @__PURE__ */ new Set();
    const escaped = (api, detail) => {
      if (seen.has(api)) return;
      seen.add(api);
      send({ type: "clock.escaped", api, detail: String(detail) });
    };
    const w = win;
    for (const api of ["Worker", "SharedWorker"]) {
      const Native = w[api];
      if (typeof Native !== "function") continue;
      const Escaping = function(...args) {
        if (!new.target) throw new TypeError(`Failed to construct '${api}': Please use the 'new' operator`);
        escaped(api, args[0]);
        return Reflect.construct(Native, args, new.target);
      };
      Escaping.prototype = Native.prototype;
      Object.defineProperty(Escaping, "name", { value: api });
      w[api] = Escaping;
    }
    const container = win.navigator?.serviceWorker;
    const register = container?.register;
    if (container && typeof register === "function") {
      container.register = function(...args) {
        escaped("ServiceWorker", args[0]);
        return register.apply(this, args);
      };
    }
  }
  function driveAnimations(win, now) {
    const driven = /* @__PURE__ */ new Map();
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
        if (a.playbackRate >= 0 && t >= end || a.playbackRate < 0 && t <= 0) {
          driven.delete(a);
          a.finish();
        } else {
          a.currentTime = t;
        }
      }
    };
  }
  return __toCommonJS(clock_exports);
})();
