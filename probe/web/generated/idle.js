// Generated from probe/web/src/idle.ts by `npm run bundle -w probe/web`. Do not edit.
"use strict";
var __spulIdle = (() => {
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

  // src/idle.ts
  var idle_exports = {};
  __export(idle_exports, {
    AWAIT_FRAMES: () => AWAIT_FRAMES,
    INPUT: () => INPUT,
    IdleTracker: () => IdleTracker,
    LOAD: () => LOAD,
    MOVING_MS: () => MOVING_MS,
    PRELOAD_FRAMES: () => PRELOAD_FRAMES,
    RUN_FRAMES: () => RUN_FRAMES,
    SCROLL_QUIET_FRAMES: () => SCROLL_QUIET_FRAMES,
    SETTING_OFF_MS: () => SETTING_OFF_MS,
    TASK_CHECKS: () => TASK_CHECKS,
    TASK_CHECK_MS: () => TASK_CHECK_MS,
    TASK_HOPS: () => TASK_HOPS,
    TIMER_HORIZON_MS: () => TIMER_HORIZON_MS,
    WHEEL_FRAMES: () => WHEEL_FRAMES,
    WHEEL_SCROLL_FRAMES: () => WHEEL_SCROLL_FRAMES,
    frameSender: () => frameSender,
    installIdle: () => installIdle,
    nextFrame: () => nextFrame,
    registerIdleHandlers: () => registerIdleHandlers,
    startIdle: () => startIdle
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
      changed: () => {
      },
      mark: () => {
      },
      settled: () => {
      }
    };
  }

  // src/idle.ts
  var INPUT = "input";
  var LOAD = "load";
  var TIMER_HORIZON_MS = 5e3;
  var IdleTracker = class {
    #send;
    #version;
    #defer;
    #work = /* @__PURE__ */ new Map();
    #checks = [];
    #nextId = 1;
    #scheduled = false;
    /** Where the page has set off for, and what ends each wait. */
    #leaving = /* @__PURE__ */ new Set();
    /** What was last reported: "idle", the busy reasons, or nothing yet. */
    #last = "idle";
    /**
     * @param send posts a message on the probe channel
     * @param version the current tree version, sent with idle
     * @param defer runs the re-check once the page has had a chance to start
     *   any work the last change caused
     */
    constructor(send, version, defer) {
      this.#send = send;
      this.#version = version;
      this.#defer = defer;
    }
    /** Whether nothing is pending right now. */
    get idle() {
      return this.#reasons().length === 0;
    }
    /** Whether any pending work's reason is one of these. */
    pending(which) {
      return this.#reasons().some(which);
    }
    /** Marks work as pending. Call the returned function when it ends. */
    begin(reason) {
      const id = this.#nextId++;
      this.#work.set(id, reason);
      this.#schedule();
      return () => {
        if (this.#work.delete(id)) this.#schedule();
      };
    }
    /** Reports an input at once, then re-checks. */
    input() {
      this.mark(INPUT);
    }
    /**
     * Reports a busy with this single reason at once, then re-checks: an
     * input, or the virtual clock starting to run what fell due.
     */
    mark(reason) {
      this.#send({ type: "busy", reasons: [reason] });
      this.#last = JSON.stringify([reason]);
      this.#schedule();
    }
    /**
     * Marks the page as loading, reported at once: the daemon tells a new
     * page's signals from the last page's by this mark. Call the returned
     * function on the load event.
     */
    loading() {
      this.#send({ type: "busy", reasons: [LOAD] });
      this.#last = JSON.stringify([LOAD]);
      return this.begin(LOAD);
    }
    /**
     * Marks the page as on its way to `url`. Call the returned function if
     * the page hears that this navigation is over.
     */
    leaving(url) {
      const leaving = { url, end: this.begin("navigation") };
      this.#leaving.add(leaving);
      return () => {
        leaving.end();
        this.#leaving.delete(leaving);
      };
    }
    /** Ends the wait for `url`, or for every URL. */
    staying(url) {
      for (const leaving of this.#leaving) {
        if (url !== void 0 && leaving.url !== url) continue;
        leaving.end();
        this.#leaving.delete(leaving);
      }
    }
    /** App-declared work. Periodic work is ignored. */
    register(work, periodic) {
      return periodic ? () => {
      } : this.begin(`work ${work}`);
    }
    /** Adds a source of reasons that is polled on every check. */
    addCheck(check) {
      this.#checks.push(check);
    }
    /** Re-checks soon, for sources that cannot say when they change. */
    recheck() {
      this.#schedule();
    }
    /** Checks now instead of later, for when there will be no later. */
    flush() {
      this.#evaluate();
    }
    /** Reports the current state on the next check even if unchanged. */
    announce() {
      this.#last = void 0;
      this.#schedule();
    }
    #reasons() {
      return [...this.#work.values(), ...this.#checks.flatMap((c) => c())];
    }
    #schedule() {
      if (this.#scheduled) return;
      this.#scheduled = true;
      this.#defer(() => {
        this.#scheduled = false;
        this.#evaluate();
      });
    }
    #evaluate() {
      const reasons = this.#reasons();
      const key = reasons.length > 0 ? JSON.stringify(reasons) : "idle";
      if (key === this.#last) return;
      this.#last = key;
      this.#send(
        reasons.length > 0 ? { type: "busy", reasons } : { type: "idle", version: this.#version() }
      );
    }
  };
  function hasPage(navigation, move, to) {
    switch (move) {
      case "back":
        return navigation.canGoBack === true;
      case "forward":
        return navigation.canGoForward === true;
      case "traverseTo":
        return to !== navigation.currentEntry?.key && navigation.entries?.().some((entry) => entry.key === to) === true;
      default: {
        const steps = Math.trunc(Number(to ?? 0)) || 0;
        const index = navigation.currentEntry?.index;
        return steps === 0 || index !== void 0 && navigation.entries?.()[index + steps] !== void 0;
      }
    }
  }
  var IMAGE_REASON_URL = 120;
  function trackImages(win, tracker, later) {
    const doc = win.document;
    if (!doc?.images) return;
    tracker.addCheck(() => {
      const reasons = [];
      const images = doc.images;
      for (let i = 0; i < images.length; i++) {
        const image = images[i];
        if (!image.complete && image.loading !== "lazy") {
          const url = image.currentSrc || image.src;
          reasons.push(
            `image ${url.length > IMAGE_REASON_URL ? `${url.slice(0, IMAGE_REASON_URL)}…` : url}`
          );
        }
      }
      if (reasons.length > 0) later(() => tracker.recheck());
      return reasons;
    });
    const settled = () => tracker.recheck();
    doc.addEventListener?.("load", settled, { capture: true });
    doc.addEventListener?.("error", settled, { capture: true });
  }
  var RUN_FRAMES = 2;
  var AWAIT_FRAMES = 30;
  var PRELOAD_FRAMES = 300;
  var IMPORT = "import ";
  function addedByVite(e) {
    if (e.localName !== "link" || e.crossOrigin !== "anonymous") return void 0;
    if (e.rel === "stylesheet") return "style";
    return e.rel === "modulepreload" && e.as === "script" ? "code" : void 0;
  }
  function trackCode(win, tracker, later, load) {
    const doc = win.document;
    const asked = /* @__PURE__ */ new Set();
    const again = /* @__PURE__ */ new Set();
    const told = /* @__PURE__ */ new Map();
    const timings = win.performance?.getEntriesByType?.bind(win.performance);
    const named = /* @__PURE__ */ new Set();
    const bundled = /* @__PURE__ */ new Set();
    const sheets = /* @__PURE__ */ new Map();
    let inline = false;
    const ran = /* @__PURE__ */ new WeakSet();
    const bare = (url) => typeof url === "string" ? url.split("#", 1)[0] : void 0;
    const elements = (names, url) => {
      const all = doc?.querySelectorAll?.(names) ?? [];
      return Array.from(all).filter((e) => bare(e.src ?? e.href) === url);
    };
    const isNaming = (e) => e.localName === "script" || e.localName === "link";
    const name = (element) => {
      const url = bare(element.src ?? element.href);
      if (url) named.add(url);
    };
    const isCalled = ({ url, called }) => bundled.has(bare(url)) || called && !named.has(bare(url));
    const isOver = (code) => {
      if (asked.delete(code)) code.end();
      if (asked.size === 0) inline = false;
    };
    const isMapped = (url) => Array.from(doc?.querySelectorAll?.("script[type=importmap]") ?? []).some((map) => {
      try {
        const { imports, scopes } = JSON.parse(map.textContent ?? "");
        const maps = [imports, ...Object.values(scopes ?? {})];
        const names = maps.flatMap((names2) => Object.keys(names2 ?? {}));
        return names.some((name2) => {
          if (!/^(\.{0,2}\/|[a-z][a-z\d+.-]*:)/i.test(name2)) return false;
          const from = new URL(name2, doc?.baseURI).href;
          return from === url || from.endsWith("/") && url.startsWith(from);
        });
      } catch {
        return false;
      }
    });
    const after = (frames, then) => {
      if (frames === 0) then();
      else later(() => after(frames - 1, then));
    };
    const isBehind = () => {
      const fetched = (timings?.("resource") ?? []).map((one) => ({ file: bare(one.name), at: one.startTime, by: one.initiatorType })).filter((one) => one.by === "script" || one.by === "link" && bundled.has(one.file));
      return [...asked].some((code) => {
        const own = isCalled(code) && fetched.find((one) => one.file === bare(code.url));
        if (!own) return false;
        const since = new Set(fetched.filter((one) => one.at >= own.at).map((one) => one.file));
        return [...since].some(
          (file) => fetched.filter((one) => one.file === file).length > (told.get(file) ?? 0) && (bundled.has(file) || !named.has(file) && elements("script, link", file).length === 0)
        );
      });
    };
    const letGo = (code, frames) => {
      let quiet = 0;
      const look = () => {
        if (!asked.has(code)) return;
        const coming = [...asked].some((other) => !other.there);
        quiet = coming || tracker.pending((reason) => !reason.startsWith(IMPORT)) ? 0 : quiet + 1;
        if (quiet >= frames) isOver(code);
        else later(look);
      };
      later(look);
    };
    const finish = (code) => {
      if (code.finishing) return;
      code.finishing = true;
      const { url } = code;
      const file = bare(url);
      if (elements("script", file).some((script) => !ran.has(script))) {
        letGo(code, AWAIT_FRAMES);
        return;
      }
      elements("script, link", file).forEach(name);
      const mayRun = isCalled(code) && !isMapped(url);
      if (!mayRun || code.broken || again.has(url)) {
        letGo(code, RUN_FRAMES);
        return;
      }
      again.add(url);
      const over = () => isOver(code);
      load(url).then(over, over);
      letGo(code, AWAIT_FRAMES);
    };
    let settling = false;
    const settle = () => {
      if (settling) return;
      settling = true;
      let frames = AWAIT_FRAMES;
      const look = () => {
        const all = [...asked];
        const there = sheets.size === 0 && all.every((code) => code.there);
        if (there && frames-- > 0 && isBehind()) {
          later(look);
          return;
        }
        settling = false;
        if (there) for (const code of all) finish(code);
      };
      after(RUN_FRAMES, look);
    };
    const heardOf = /* @__PURE__ */ new WeakSet();
    const preloads = /* @__PURE__ */ new Map();
    const isPreloaded = (link) => {
      heardOf.add(link);
      preloads.get(link)?.();
      preloads.delete(link);
    };
    const awaitPreloads = () => {
      const links = doc?.querySelectorAll?.(
        ":is(link[rel=modulepreload], link[rel=preload][as=script]):not([href=''])"
      );
      for (const link of Array.from(links ?? [])) {
        const applies = (!link.media || win.matchMedia?.(link.media).matches !== false) && (!link.type || /(java|ecma)script/i.test(link.type));
        if (heardOf.has(link) || !bare(link.href) || !applies) continue;
        preloads.set(link, tracker.begin(`preload GET ${bare(link.href)}`));
        after(PRELOAD_FRAMES, () => isPreloaded(link));
      }
    };
    win.addEventListener(
      "load",
      (e) => {
        if (doc && e?.target === doc) awaitPreloads();
      },
      { capture: true }
    );
    const isStyled = (link, loaded) => {
      const end = sheets.get(link);
      if (!end) return;
      sheets.delete(link);
      if (!loaded) bundled.clear();
      settle();
      after(RUN_FRAMES, end);
    };
    const heard = (e) => {
      const { target: script, type } = e ?? {};
      if (!script || !isNaming(script)) return;
      name(script);
      isPreloaded(script);
      isStyled(script, type === "load");
      if (script.localName !== "script") return;
      ran.add(script);
      for (const code of asked) if (code.there && bare(code.url) === bare(script.src)) isOver(code);
    };
    doc?.addEventListener?.("load", heard, { capture: true });
    doc?.addEventListener?.("error", heard, { capture: true });
    if (doc && win.MutationObserver) {
      const observer = new win.MutationObserver((changes) => {
        for (const { addedNodes, removedNodes } of changes) {
          for (const node of Array.from(removedNodes)) {
            isPreloaded(node);
            isStyled(node, false);
          }
          for (const node of Array.from(addedNodes)) {
            if (!isNaming(node)) continue;
            name(node);
            const added = doc.readyState !== "loading" ? addedByVite(node) : void 0;
            if (added === "code") bundled.add(bare(node.href));
            if (added === "style") {
              sheets.set(node, tracker.begin(`style sheet ${bare(node.href)}`));
            }
            if (node.type === "module" && !node.src && doc.readyState !== "loading") inline = true;
          }
        }
      });
      observer.observe(doc, { childList: true, subtree: true });
    }
    return {
      started(url, called) {
        const file = bare(url);
        told.set(file, (told.get(file) ?? 0) + 1);
        called &&= !(inline && isGecko(win));
        const end = tracker.begin(`${IMPORT}GET ${bare(url)}`);
        asked.add({ url, called, there: false, broken: false, finishing: false, end });
        tracker.flush();
      },
      ended(url, loaded) {
        const code = [...asked].find((one) => !one.there && one.url === url);
        if (!code) return;
        if (!loaded) for (const other of asked) other.broken = true;
        code.there = true;
        const element = elements("script", bare(url));
        if (element.length > 0 && element.every((script) => ran.has(script))) isOver(code);
        settle();
      }
    };
  }
  var TASK_HOPS = 1e3;
  var TASK_CHECK_MS = 500;
  var TASK_CHECKS = 8;
  function trackTasks(win, tracker, setTimeout) {
    const Native = win.MessageChannel;
    if (!Native) return;
    const probe = probeGlobal(win);
    if (probe.MessageChannel) return;
    probe.MessageChannel = Native;
    const task = taskQueue(win);
    const waiting = /* @__PURE__ */ new Set();
    let end;
    let background = false;
    let hops = 0;
    let checks = 0;
    let arrivedSincePost = false;
    let looking = false;
    const letGo = () => {
      end?.();
      end = void 0;
    };
    const done = (posts) => {
      posts.onTheirWay = 0;
      if (!waiting.delete(posts) || waiting.size > 0) return;
      letGo();
      background = false;
      hops = 0;
      checks = 0;
    };
    const look = () => {
      looking = true;
      setTimeout(() => {
        looking = false;
        for (const posts of [...waiting]) {
          if (posts.overdue && !posts.arrived) {
            posts.lost = true;
            done(posts);
          }
          posts.overdue = !posts.arrived;
          posts.arrived = false;
        }
        if (waiting.size === 0) return;
        if (++checks >= TASK_CHECKS) background = true;
        if (background) letGo();
        look();
      }, TASK_CHECK_MS);
    };
    const posted = (posts) => {
      posts.onTheirWay++;
      if (!waiting.has(posts)) {
        waiting.add(posts);
        posts.arrived = posts.overdue = false;
      }
      if (arrivedSincePost && ++hops >= TASK_HOPS) background = true;
      arrivedSincePost = false;
      if (background) letGo();
      else end ??= tracker.begin("task");
      if (!looking) look();
    };
    const arrived = (posts) => {
      posts.lost = false;
      if (!waiting.has(posts)) return;
      posts.arrived = arrivedSincePost = true;
      if (--posts.onTheirWay > 0) return;
      posts.onTheirWay = 0;
      task(() => {
        if (posts.onTheirWay === 0) done(posts);
      });
    };
    win.addEventListener("pageshow", (e) => {
      if (e?.persisted) [...waiting].forEach(done);
    });
    const replace = (port, name, then) => {
      const native = port[name];
      const value = {
        [name](...args) {
          native.apply(port, args);
          then();
        }
      }[name];
      Object.defineProperty(port, name, { value, configurable: true, writable: true });
    };
    win.MessageChannel = new Proxy(Native, {
      construct(target, args, newTarget) {
        const channel = Reflect.construct(target, args, newTarget);
        const { port1, port2 } = channel;
        let closed = false;
        for (const [from, to] of [[port1, port2], [port2, port1]]) {
          const posts = { onTheirWay: 0, arrived: false, overdue: false, lost: false };
          let started = false;
          replace(from, "postMessage", () => {
            if (!closed && !posts.lost && (started || to.onmessage)) posted(posts);
          });
          replace(to, "start", () => started = true);
          for (const port of [from, to]) {
            replace(port, "close", () => {
              closed = true;
              done(posts);
            });
          }
          to.addEventListener("message", () => arrived(posts));
        }
        return channel;
      }
    });
  }
  var COMMITTING_INPUTS = ["pointerdown", "keydown", "wheel"];
  var SETTING_OFF_MS = 64;
  var MOVING_MS = 1e3;
  var BRINGS_A_PAGE = /^(https?|file|blob|about):/i;
  var WHEEL_FRAMES = 2;
  var WHEEL_SCROLL_FRAMES = 60;
  var SCROLL_QUIET_FRAMES = 5;
  function isGecko(win) {
    return win.CSS?.supports?.("-moz-appearance", "none") === true;
  }
  var FORWARDED_INPUT = { spulInput: true };
  function isForwardedInput(data) {
    return typeof data === "object" && data !== null && data["spulInput"] === true;
  }
  function frameState(data) {
    if (typeof data !== "object" || data === null) return void 0;
    const reasons = data["spulFrame"];
    return Array.isArray(reasons) && reasons.every((r) => typeof r === "string") ? reasons : void 0;
  }
  function frameSender(top) {
    return (m) => {
      const mark = m.type === "busy" && m.reasons.length === 1 && m.reasons[0] === INPUT;
      top.postMessage(
        mark ? FORWARDED_INPUT : { spulFrame: m.type === "busy" ? m.reasons : [] },
        "*"
      );
    };
  }
  function trackFrames(win, tracker, later) {
    const frames = /* @__PURE__ */ new Map();
    tracker.addCheck(() => {
      const reasons = [];
      for (const [frame, pending] of frames) {
        if (frame.closed) frames.delete(frame);
        else reasons.push(...pending.map((r) => `frame ${r}`));
      }
      if (reasons.length > 0) later(() => tracker.recheck());
      return reasons;
    });
    win.addEventListener(
      "message",
      (e) => {
        const event = e;
        const source = event?.source;
        const fromFrame = typeof source === "object" && source !== null && source !== win;
        if (isForwardedInput(event?.data)) {
          event?.stopImmediatePropagation?.();
          if (fromFrame) frames.set(source, [INPUT]);
          tracker.input();
          return;
        }
        const state = frameState(event?.data);
        if (state === void 0) return;
        event?.stopImmediatePropagation?.();
        if (!fromFrame) return;
        if (state.length === 0) {
          frames.delete(source);
          tracker.recheck();
          return;
        }
        frames.set(source, state);
        tracker.flush();
      },
      { capture: true }
    );
    win.addEventListener(
      "load",
      (e) => {
        const frame = e?.target?.contentWindow;
        const pending = frame ? frames.get(frame) : void 0;
        if (!frame || !pending) return;
        const left = pending.includes("navigation") ? [] : pending.filter((r) => r !== LOAD);
        if (left.length > 0) frames.set(frame, left);
        else frames.delete(frame);
        tracker.recheck();
      },
      { capture: true }
    );
  }
  var HIDDEN_CHECK_MS = 50;
  function nextFrame(win, raf, setTimeout) {
    return (cb) => {
      let waiting = true;
      const run = () => {
        if (!waiting) return;
        waiting = false;
        cb();
      };
      const look = () => {
        if (!waiting) return;
        if (win.document?.hidden) run();
        else setTimeout(look, HIDDEN_CHECK_MS);
      };
      raf(run);
      setTimeout(look, HIDDEN_CHECK_MS);
    };
  }
  function installIdle(target, tracker, load = (url) => import(url)) {
    const win = target;
    const isChild = win.top !== void 0 && win.top !== target;
    const clock = clockLink(target);
    clock.changed = () => tracker.recheck();
    clock.mark = isChild ? () => tracker.recheck() : (reason) => tracker.mark(reason);
    clock.settled = isChild ? () => tracker.flush() : () => {
    };
    tracker.addCheck(() => clock.reasons());
    const virtual = clock.virtual;
    const raf = clock.native?.requestAnimationFrame ?? win.requestAnimationFrame.bind(win);
    if (win.document?.readyState !== void 0) {
      const end = isChild ? tracker.begin(LOAD) : tracker.loading();
      const passing = !isChild && win.location?.href === "";
      if (win.document.readyState !== "complete") win.addEventListener("load", end, { once: true });
      else if (!passing) end();
    }
    const fetch = win.fetch;
    if (fetch) {
      win.fetch = function(input, init) {
        const what = describeRequest(input, init);
        const end = tracker.begin(`fetch ${what}`);
        try {
          return fetch.call(win, input, init).then(
            (r) => {
              trackBody(r, what, tracker);
              end();
              return r;
            },
            (e) => {
              end();
              throw e;
            }
          );
        } catch (e) {
          end();
          throw e;
        }
      };
    }
    const xhr = win.XMLHttpRequest?.prototype;
    if (xhr) {
      const open = xhr.open;
      const send = xhr.send;
      const what = /* @__PURE__ */ new WeakMap();
      xhr.open = function(...args) {
        what.set(this, `${String(args[0]).toUpperCase()} ${String(args[1])}`);
        return open.apply(this, args);
      };
      xhr.send = function(body) {
        const end = tracker.begin(`xhr ${what.get(this) ?? "request"}`);
        this.addEventListener("loadend", end, { once: true });
        try {
          return send.call(this, body);
        } catch (e) {
          end();
          throw e;
        }
      };
    }
    const setTimeout = clock.native?.setTimeout ?? win.setTimeout.bind(win);
    const clearTimeout = win.clearTimeout.bind(win);
    const frame = nextFrame(win, raf, setTimeout);
    const later = (cb) => isChild || win.document?.hidden ? void setTimeout(cb, 16) : frame(cb);
    if (!virtual) trackTimers(win, tracker, setTimeout, clearTimeout, raf, frame);
    trackTasks(win, tracker, setTimeout);
    trackImages(win, tracker, later);
    const getAnimations = win.document?.getAnimations;
    if (getAnimations) {
      tracker.addCheck(() => {
        if (clock.virtual || win.document?.hidden) return [];
        const running = (win.document?.getAnimations?.() ?? []).some(
          (a) => a.playState === "running" && Number.isFinite(a.effect?.getComputedTiming?.().iterations ?? 1)
        );
        if (running) later(() => tracker.recheck());
        return running ? ["animation"] : [];
      });
    }
    const code = trackCode(win, tracker, later, load);
    installInputs(win, tracker, isChild, later, setTimeout);
    return code;
  }
  function trackTimers(win, tracker, setTimeout, clearTimeout, raf, frame) {
    const timers = /* @__PURE__ */ new Map();
    let inTimer = false;
    const nativeSetTimeout = setTimeout;
    win.setTimeout = (cb, ms, ...args) => {
      const delay = Number(ms ?? 0) || 0;
      if (typeof cb !== "function" || delay > TIMER_HORIZON_MS || inTimer) {
        return nativeSetTimeout(cb, ms, ...args);
      }
      const end = tracker.begin(`timer ${delay}ms`);
      const id = nativeSetTimeout(
        (...a) => {
          timers.delete(id);
          inTimer = true;
          try {
            cb(...a);
          } finally {
            inTimer = false;
            end();
          }
        },
        ms,
        ...args
      );
      timers.set(id, end);
      return id;
    };
    win.clearTimeout = (id) => {
      if (id !== void 0) {
        timers.get(id)?.();
        timers.delete(id);
      }
      clearTimeout(id);
    };
    const cancelAnimationFrame = win.cancelAnimationFrame.bind(win);
    const frames = /* @__PURE__ */ new Map();
    let inFrame = false;
    win.requestAnimationFrame = (cb) => {
      if (inFrame) return raf(cb);
      const end = tracker.begin("render");
      const id = raf((t) => {
        frames.delete(id);
        inFrame = true;
        try {
          cb(t);
        } finally {
          inFrame = false;
          end();
        }
      });
      frames.set(id, end);
      frame(end);
      return id;
    };
    win.cancelAnimationFrame = (id) => {
      frames.get(id)?.();
      frames.delete(id);
      cancelAnimationFrame(id);
    };
  }
  function trackLeaving(win, tracker, setTimeout) {
    const navigation = win.navigation;
    if (!navigation) return;
    let settingOff;
    const leaving = /* @__PURE__ */ new WeakMap();
    navigation.addEventListener("navigate", (e) => {
      if (e.destination.sameDocument) {
        if (e.hashChange) settingOff?.();
        else if (e.navigationType === "traverse") {
          e.signal.addEventListener("abort", () => settingOff?.());
        }
        return;
      }
      settingOff?.();
      if (typeof e.downloadRequest === "string" || !BRINGS_A_PAGE.test(e.destination.url)) return;
      const over = tracker.leaving(e.destination.url);
      leaving.set(e, over);
      e.signal.addEventListener("abort", over);
    });
    const event = win.NavigateEvent?.prototype;
    const intercept = event?.intercept;
    if (event && intercept) {
      event.intercept = function(...options) {
        intercept.apply(this, options);
        leaving.get(this)?.();
      };
    }
    win.addEventListener(
      "pagehide",
      () => {
        settingOff?.();
        tracker.staying();
      },
      { capture: true, passive: true }
    );
    const mayLeave = (reason, ms = SETTING_OFF_MS) => {
      settingOff?.();
      const end = tracker.begin(reason);
      const mine = () => {
        end();
        if (settingOff === mine) settingOff = void 0;
      };
      settingOff = mine;
      setTimeout(() => setTimeout(mine, ms), 0);
      return mine;
    };
    for (const [target, names] of [
      [win.History?.prototype, ["back", "forward", "go"]],
      [win.Navigation?.prototype, ["back", "forward", "traverseTo"]]
    ]) {
      for (const name of names) {
        const move = target?.[name];
        if (!target || !move) continue;
        target[name] = function(...args) {
          mayLeave("history", hasPage(navigation, name, args[0]) ? MOVING_MS : SETTING_OFF_MS);
          return move.apply(this, args);
        };
      }
    }
    const capture = { capture: true, passive: true };
    win.addEventListener("popstate", () => settingOff?.(), capture);
    win.addEventListener("formdata", () => void mayLeave("form"), capture);
    win.addEventListener(
      "click",
      (e) => {
        const click = e;
        if (!click?.composedPath().some(isLinkHere)) return;
        const stayHere = mayLeave("link");
        setTimeout(() => {
          if (click.defaultPrevented) stayHere();
        }, 0);
      },
      capture
    );
  }
  function isLinkHere(n) {
    const link = n;
    if (link.localName !== "a" && link.localName !== "area") return false;
    if (!link.hasAttribute?.("href") || link.hasAttribute("download")) return false;
    return typeof link.target !== "string" || /^(_self|_top|_parent)?$/i.test(link.target);
  }
  function installInputs(win, tracker, isChild, later, setTimeout) {
    const capture = { capture: true, passive: true };
    for (const type of COMMITTING_INPUTS) {
      win.addEventListener(
        type,
        (e) => {
          if (e?.isTrusted !== false) tracker.input();
        },
        capture
      );
    }
    if (!isChild) {
      trackFrames(win, tracker, later);
      trackLeaving(win, tracker, setTimeout);
    }
    const held = (press, releases, reason) => {
      let release;
      win.addEventListener(
        press,
        () => {
          release ??= tracker.begin(reason);
        },
        capture
      );
      for (const type of releases) {
        win.addEventListener(
          type,
          () => {
            release?.();
            release = void 0;
          },
          capture
        );
      }
    };
    held("pointerdown", ["pointerup", "pointercancel", "pagehide"], "pointer pressed");
    held("keydown", ["keyup", "pagehide"], "key pressed");
    const quietEnds = isGecko(win);
    let scroll;
    const endScroll = () => {
      scroll?.end();
      scroll = void 0;
    };
    const watchScroll = (held2) => {
      if (scroll !== held2) return;
      if (++held2.frames >= SCROLL_QUIET_FRAMES) endScroll();
      else later(() => watchScroll(held2));
    };
    win.addEventListener(
      "scroll",
      () => {
        if (scroll) {
          scroll.frames = 0;
          return;
        }
        const held2 = { end: tracker.begin("scroll"), frames: 0 };
        scroll = held2;
        if (quietEnds) later(() => watchScroll(held2));
      },
      capture
    );
    win.addEventListener("scrollend", endScroll, capture);
    let wheel;
    const watchWheel = () => {
      if (!wheel) return;
      const waits = wheel.boxes.length > 0 && !cancelled(wheel.event);
      const moved = wheel.boxes.some(([b, top, left]) => b.scrollTop !== top || b.scrollLeft !== left);
      if (moved || ++wheel.frames >= (waits ? WHEEL_SCROLL_FRAMES : WHEEL_FRAMES)) {
        wheel.end();
        wheel = void 0;
      } else {
        later(watchWheel);
      }
    };
    win.addEventListener(
      "wheel",
      (event) => {
        const boxes = scrollableBy(win, event).map((b) => [b, b.scrollTop, b.scrollLeft]);
        if (wheel) {
          Object.assign(wheel, { frames: 0, event, boxes });
          return;
        }
        wheel = { end: tracker.begin("wheel"), frames: 0, event, boxes };
        later(watchWheel);
      },
      capture
    );
    win.addEventListener(
      "scroll",
      () => {
        wheel?.end();
        wheel = void 0;
      },
      capture
    );
    let navigating;
    win.addEventListener(
      "pagehide",
      () => {
        navigating ??= tracker.begin("navigation");
        if (isChild) tracker.flush();
      },
      capture
    );
    win.addEventListener(
      "pageshow",
      (e) => {
        if (!navigating) return;
        navigating();
        navigating = void 0;
        if (!isChild && e?.persisted) tracker.loading()();
        tracker.announce();
      },
      capture
    );
    tracker.announce();
  }
  function isScrollBox(n) {
    return typeof n === "object" && n !== null && typeof n.scrollHeight === "number";
  }
  function cancelled(event) {
    return event?.defaultPrevented === true;
  }
  function room(position, shown, content, delta) {
    if (delta > 0) return position + shown < content - 1;
    if (delta < 0) return position >= 1;
    return false;
  }
  function hasRoom(box, s, dx, dy, scrolls) {
    const left = s.direction === "rtl" ? box.scrollLeft + box.scrollWidth - box.clientWidth : box.scrollLeft;
    return scrolls(s.overflowX) && room(left, box.clientWidth, box.scrollWidth, dx) || scrolls(s.overflowY) && room(box.scrollTop, box.clientHeight, box.scrollHeight, dy);
  }
  function stopsChaining(s, dx, dy) {
    const stops = (o) => o === "contain" || o === "none";
    return dy !== 0 && stops(s.overscrollBehaviorY) || dx !== 0 && stops(s.overscrollBehaviorX);
  }
  var boxScrolls = (o) => o === "auto" || o === "scroll" || o === "overlay";
  var pageScrolls = (o) => o !== "hidden" && o !== "clip";
  function scrollableBy(win, event) {
    const e = event;
    const style = win.getComputedStyle;
    if (!e || typeof e.composedPath !== "function" || !style) return [];
    const read = (n) => style.call(win, n);
    const dx = e.deltaX ?? 0;
    const dy = e.deltaY ?? 0;
    const doc = win.document;
    const page = doc?.scrollingElement;
    for (const n of e.composedPath()) {
      if (!isScrollBox(n) || n === page || n === doc?.documentElement) continue;
      const s2 = read(n);
      if (!boxScrolls(s2.overflowX) && !boxScrolls(s2.overflowY)) continue;
      if (hasRoom(n, s2, dx, dy, boxScrolls)) return [n];
      if (stopsChaining(s2, dx, dy)) return [];
    }
    if (!isScrollBox(page)) return [];
    const root = doc?.documentElement;
    let s = read(isScrollBox(root) ? root : page);
    if (s.overflowX === "visible" && s.overflowY === "visible" && isScrollBox(doc?.body)) {
      const body = read(doc.body);
      s = { ...s, overflowX: body.overflowX, overflowY: body.overflowY };
    }
    return hasRoom(page, s, dx, dy, pageScrolls) ? [page] : [];
  }
  var BODY_READERS = ["json", "text", "arrayBuffer", "blob", "formData", "bytes"];
  function trackBody(response, what, tracker) {
    if (typeof response !== "object" || response === null) return;
    const r = response;
    for (const name of BODY_READERS) {
      const read = r[name];
      if (typeof read !== "function") continue;
      r[name] = (...args) => {
        const end = tracker.begin(`read ${what}`);
        try {
          const reading = read.apply(response, args);
          reading.then(end, end);
          return reading;
        } catch (e) {
          end();
          throw e;
        }
      };
    }
  }
  function describeRequest(input, init) {
    const req = typeof input === "object" && input !== null ? input : {};
    const method = String(init?.method ?? req.method ?? "GET").toUpperCase();
    const url = typeof input === "string" ? input : String(req.url ?? input);
    return `${method} ${url}`;
  }
  function startIdle(target, send, version) {
    const native = clockLink(target).native;
    const raf = native?.requestAnimationFrame ?? target.requestAnimationFrame.bind(target);
    const task = taskQueue(target);
    const top = target.top;
    const inFrame = top !== null && top !== void 0 && top !== target;
    const setTimer = native?.setTimeout ?? target.setTimeout.bind(target);
    const frame = nextFrame(target, raf, setTimer);
    const afterFrame = (cb) => {
      if (target.document.hidden) return task(cb);
      if (!inFrame) return frame(() => task(cb));
      let done = false;
      const go = () => {
        if (done) return;
        done = true;
        task(cb);
      };
      raf(go);
      setTimer(go, 50);
    };
    const tracker = new IdleTracker(inFrame ? frameSender(top) : send, version, afterFrame);
    const code = installIdle(target, tracker);
    const probe = probeGlobal(target);
    probe.handlers["import.started"] = (command) => {
      const { url, called } = command;
      code.started(url, called);
      return null;
    };
    probe.handlers["import.ended"] = (command) => {
      const { url, loaded } = command;
      code.ended(url, loaded);
      return null;
    };
    if (!inFrame) registerIdleHandlers(probe, tracker);
    return tracker;
  }
  function registerIdleHandlers(probe, tracker) {
    probe.handlers["mark"] = () => {
      tracker.input();
      return null;
    };
    probe.handlers["navigation.ended"] = (command) => {
      tracker.staying(command.url);
      return null;
    };
  }
  return __toCommonJS(idle_exports);
})();
