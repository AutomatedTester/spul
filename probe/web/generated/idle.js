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
    CLICK_AFTER_TOUCH_MS: () => CLICK_AFTER_TOUCH_MS,
    FRAME_ANSWER_MS: () => FRAME_ANSWER_MS,
    FRAME_LOAD_MS: () => FRAME_LOAD_MS,
    INPUT: () => INPUT,
    IdleTracker: () => IdleTracker,
    LATE_CHECKS: () => LATE_CHECKS,
    LOAD: () => LOAD,
    MOVING_MS: () => MOVING_MS,
    OPENING_MS: () => OPENING_MS,
    PRELOAD_FRAMES: () => PRELOAD_FRAMES,
    RUN_FRAMES: () => RUN_FRAMES,
    SCROLL_QUIET_FRAMES: () => SCROLL_QUIET_FRAMES,
    SETTING_OFF_MS: () => SETTING_OFF_MS,
    STREAM_MS: () => STREAM_MS,
    STREAM_SILENCE_MS: () => STREAM_SILENCE_MS,
    TASK_CHECKS: () => TASK_CHECKS,
    TASK_CHECK_MS: () => TASK_CHECK_MS,
    TASK_HOPS: () => TASK_HOPS,
    TIMER_HORIZON_MS: () => TIMER_HORIZON_MS,
    VIEW_REPORT_MS: () => VIEW_REPORT_MS,
    WHEEL_FRAMES: () => WHEEL_FRAMES,
    WHEEL_SCROLL_FRAMES: () => WHEEL_SCROLL_FRAMES,
    frameSender: () => frameSender,
    installIdle: () => installIdle,
    nextFrame: () => nextFrame,
    registerIdleHandlers: () => registerIdleHandlers,
    startIdle: () => startIdle,
    viewReports: () => viewReports
  });

  // src/drag.ts
  var DRAG_END_MS = 1e3;
  var DROPPED_MS = 100;
  function trackDrags(win, probe, tracker, letGo, setTimeout) {
    let carried;
    let end;
    const over = () => {
      end?.();
      end = void 0;
    };
    const overAfter = (ms) => {
      const now = carried;
      setTimeout(() => {
        if (carried === now) over();
      }, ms);
    };
    const carries = () => carried !== void 0 && !carried.start.defaultPrevented && !carried.ended;
    win.addEventListener(
      "dragstart",
      (e) => {
        if (!e.isTrusted) return;
        const now = { start: e, dropped: false, ended: false, cut: false };
        carried = now;
        const ended = () => {
          now.ended = true;
          if (carried === now) over();
        };
        e.composedPath()[0]?.addEventListener("dragend", ended, { once: true });
      },
      { capture: true }
    );
    win.addEventListener(
      "drop",
      (e) => {
        if (!e.isTrusted || !carried) return;
        carried.dropped = true;
        overAfter(DROPPED_MS);
      },
      { capture: true }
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
      const ended = !carried?.cut && (!carries() || carried?.dropped === true);
      carried = void 0;
      return ended;
    };
    return () => {
      carried = void 0;
      over();
    };
  }

  // src/files.ts
  var READERS = ["readAsArrayBuffer", "readAsBinaryString", "readAsDataURL", "readAsText"];
  var BLOB_READERS = ["arrayBuffer", "bytes", "text"];
  var CLOSED_MS = 2e3;
  function wrap(of, name, by) {
    const native = of[name];
    if (typeof native !== "function") return;
    const value = by(native);
    Object.defineProperty(of, name, { value, configurable: true, writable: true });
  }
  function until(tracker, native) {
    return function(...args) {
      const reading = Reflect.apply(native, this, args);
      const end = tracker.begin("read file");
      reading.then(end, end);
      return reading;
    };
  }
  function trackFiles(win, tracker) {
    const { FileReader, Blob, createImageBitmap } = win;
    for (const name of READERS) {
      if (!FileReader) break;
      wrap(FileReader.prototype, name, (native) => function(...args) {
        Reflect.apply(native, this, args);
        const end = tracker.begin("read file");
        this.addEventListener("loadend", end, { once: true });
      });
    }
    for (const name of BLOB_READERS) if (Blob) wrap(Blob.prototype, name, (native) => until(tracker, native));
    if (createImageBitmap) wrap(win, "createImageBitmap", (native) => until(tracker, native));
  }
  var takesFiles = (el) => el?.localName === "input" && el.type === "file";
  function trackDialogs(win, tracker, setTimeout) {
    const opens = (input) => {
      if (win.navigator?.userActivation?.isActive === false) return void 0;
      const end = tracker.begin("pick file");
      for (const type of ["cancel", "change"]) input.addEventListener(type, end, { once: true });
      setTimeout(end, CLOSED_MS);
      return end;
    };
    win.addEventListener?.("click", (e) => {
      const input = e.composedPath()[0];
      if (!takesFiles(input)) return;
      const end = opens(input);
      setTimeout(() => e.defaultPrevented && end?.(), 0);
    }, true);
    const { HTMLElement, HTMLInputElement } = win;
    if (HTMLElement) wrap(HTMLElement.prototype, "click", (native) => function(...args) {
      if (takesFiles(this) && !this.isConnected) opens(this);
      return Reflect.apply(native, this, args);
    });
    if (HTMLInputElement) wrap(HTMLInputElement.prototype, "showPicker", (native) => function(...args) {
      const result = Reflect.apply(native, this, args);
      if (takesFiles(this)) opens(this);
      return result;
    });
  }

  // src/hydration.ts
  var HYDRATION = "hydration";
  var STALLED_FRAMES = 60;
  var field = (of, ...names) => names.reduce((at, name) => at?.[name], of);
  function places(win) {
    const doc = win.document;
    const body = doc.body ? [doc.body, ...Array.from(doc.body.children)] : [];
    return [doc, ...body, ...Array.from(doc.querySelectorAll("astro-island"))];
  }
  var BOUNDARIES = [13, 31];
  function dehydrated(root) {
    let count = 0;
    const todo = [root];
    while (todo.length > 0) {
      const at = todo.pop();
      if (!at) continue;
      if (BOUNDARIES.includes(at.tag) && at.memoizedState?.dehydrated) count++;
      todo.push(at.sibling, at.child);
    }
    return count;
  }
  function isUnstarted(win, started) {
    const doc = win.document;
    if (win["__next_f"]) return !started.includes(doc);
    if (doc.getElementById("__NEXT_DATA__")) {
      const root = doc.getElementById("__next");
      return root !== null && !started.includes(root);
    }
    return Boolean(win["__reactRouterContext"] ?? win["__remixContext"]) && started.length === 0;
  }
  var REACT = {
    name: "React",
    state(win) {
      const started = [];
      let parts = 0;
      let working = false;
      for (const place of places(win)) {
        const key = Object.keys(place).find((key2) => key2.startsWith("__reactContainer$"));
        const old = "_reactRootContainer" in place;
        const root = field(place, key ?? "", "stateNode");
        if (!old && !root?.current) continue;
        started.push(place);
        if (old || !root?.current) continue;
        const whole = root.current.memoizedState?.isDehydrated;
        if (typeof whole !== "boolean") return { unknown: "a version of React it does not know" };
        const empty = place.localName === "astro-island" && !root.current.child;
        const left = whole || empty ? 1 : dehydrated(root.current);
        parts += left;
        working ||= left > 0 && Boolean(root.callbackNode);
      }
      if (isUnstarted(win, started)) return "marked";
      return started.length > 0 ? { parts, working } : void 0;
    }
  };
  var NUXT = {
    name: "Nuxt",
    state(win) {
      const data = win.document.getElementById("__NUXT_DATA__");
      if (data?.dataset["ssr"] !== "true") return void 0;
      const own = win.document.getElementById("__nuxt");
      const apps = [own, ...places(win)].map((place) => field(place, "__vue_app__"));
      const app = apps.find((app2) => field(app2, "$nuxt"));
      if (!app && !apps[0]) return "marked";
      const hydrating = field(app, "$nuxt", "isHydrating");
      if (typeof hydrating !== "boolean") return { unknown: "a version of Nuxt it does not know" };
      return { parts: hydrating ? 1 : 0 };
    }
  };
  var routing = /* @__PURE__ */ new WeakSet();
  var SVELTEKIT = {
    name: "SvelteKit",
    // It sets nothing in the page once it is live. But then it starts its
    // router, the first to listen to both of these.
    prepare(win) {
      const listen = win.addEventListener;
      const needed = /* @__PURE__ */ new Set(["popstate", "hashchange"]);
      const heard = function(...args) {
        if (isSvelteKit(win) && needed.delete(args[0]) && needed.size === 0) {
          routing.add(win);
          if (win.addEventListener === heard) win.addEventListener = listen;
        }
        return listen.apply(this ?? win, args);
      };
      win.addEventListener = heard;
      listen.call(win, "load", () => {
        if (!isSvelteKit(win) && win.addEventListener === heard) win.addEventListener = listen;
      });
    },
    state(win) {
      if (!isSvelteKit(win)) return void 0;
      return routing.has(win) ? { parts: 0 } : "marked";
    }
  };
  var isSvelteKit = (win) => Object.keys(win).some((key) => key.startsWith("__sveltekit_"));
  var seen = /* @__PURE__ */ new WeakMap();
  function isSeen(win, island, options) {
    const known = seen.get(island);
    if (known !== void 0) return known;
    seen.set(island, true);
    const rootMargin = field(options, "rootMargin");
    const observer = new win.IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) seen.set(island, true);
        else if (entries.length === island.children.length) seen.set(island, false);
      },
      typeof rootMargin === "string" ? { rootMargin } : {}
    );
    for (const part of Array.from(island.children)) observer.observe(part);
    return true;
  }
  var islands = (win) => Array.from(win.document.querySelectorAll("astro-island[ssr]")).map((island) => {
    const when = island.getAttribute("client");
    let value;
    try {
      value = field(JSON.parse(island.getAttribute("opts") ?? ""), "value");
    } catch {
    }
    const why = typeof value === "string" ? `client:${when}="${value}"` : `client:${when}`;
    if (island.parentElement?.closest("astro-island[ssr]")) return { now: false, late: false, why };
    if (when === "visible") return { now: isSeen(win, island, value), late: false, why };
    const now = when === "load" || when === "idle" || when === "only" || when === "media" && win.matchMedia(String(value)).matches;
    return { now, late: !now, why };
  });
  var ASTRO = {
    name: "Astro",
    state(win) {
      if (!win.document.querySelector("astro-island")) return void 0;
      return { parts: islands(win).filter((island) => island.now).length };
    },
    // From the server, one by one, or with the next page of its own router.
    grows: (win) => Boolean(win["Astro"]),
    late: (win) => islands(win).flatMap((island) => island.late ? [island.why] : [])
  };
  var ANGULAR = {
    name: "Angular",
    state(win) {
      const roots = Array.from(win.document.querySelectorAll("[ng-server-context]"));
      if (roots.length === 0) return void 0;
      const dead = roots.filter((root) => root.hasAttribute("ngh") || !("__ngContext__" in root));
      return dead.length > 0 ? "marked" : { parts: 0 };
    }
  };
  var SOLID = {
    name: "Solid",
    state: (win) => win["_$HY"] ? { unknown: "Solid leaves nothing that says so" } : void 0
  };
  var FRAMEWORKS = [REACT, NUXT, SVELTEKIT, ASTRO, ANGULAR, SOLID];
  function trackHydration(target, watch) {
    const win = target;
    for (const framework of FRAMEWORKS) framework.prepare?.(win);
    let waiting;
    let over = false;
    let last = "";
    let still = 0;
    const said = /* @__PURE__ */ new Set();
    const once = (what, say) => {
      if (!said.has(what)) say();
      said.add(what);
    };
    const look = () => {
      waiting = true;
      const states = FRAMEWORKS.map((framework) => ({ framework, state: framework.state(win) }));
      let working = false;
      const open = [];
      for (const { framework, state } of states) {
        if (state === "marked") open.push({ framework, parts: void 0 });
        else if (state && "unknown" in state) {
          once(framework.name, () => watch.unknown(framework.name.toLowerCase(), state.unknown));
        } else if (state && state.parts > 0) {
          open.push({ framework, parts: state.parts });
          working ||= state.working === true;
        }
      }
      const now = JSON.stringify(open.map(({ framework, parts }) => [framework.name, parts]));
      const stuck = now === last && !working && !watch.pending((reason) => reason !== HYDRATION);
      still = stuck ? still + 1 : 0;
      last = now;
      if (still >= STALLED_FRAMES) {
        for (const { framework, parts } of open) {
          watch.warn(
            parts === void 0 ? `${framework.name} has not started in a page its server rendered: its controls may be dead` : `${framework.name} has yet to hydrate ${parts} part${parts === 1 ? "" : "s"} of the page and nothing is left to wait for: controls there may be dead`
          );
        }
        over = true;
      }
      waiting = open.length > 0 && !over;
      if (waiting) {
        watch.later(look);
        return;
      }
      for (const framework of FRAMEWORKS) {
        for (const why of framework.late?.(win) ?? []) {
          once(
            why,
            () => watch.warn(
              `${framework.name} hydrates a part of the page later (${why}): a tap there does nothing until then`
            )
          );
        }
      }
      over ||= !FRAMEWORKS.some((framework) => framework.grows?.(win));
      watch.recheck();
    };
    watch.onNextPage(() => {
      waiting = void 0;
      over = false;
      last = "";
      still = 0;
    });
    watch.addCheck(() => {
      if (!waiting && !over && win.document.readyState === "complete") {
        if (waiting === void 0 || FRAMEWORKS.some((f) => f.grows?.(win) && isOpen(f.state(win)))) {
          look();
        }
      }
      return waiting ? [HYDRATION] : [];
    });
  }
  var isOpen = (state) => state === "marked" || state !== void 0 && "parts" in state && state.parts > 0;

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

  // src/taken.ts
  var TAKEN_TASKS = 20;
  var UNASKED_MS = 2e3;
  var Answers = class {
    /** Those the gate has not asked about, by method and URL, oldest first. */
    #asked = /* @__PURE__ */ new Map();
    #base;
    #task;
    #isAtWork;
    #setTimeout;
    /**
     * @param base what the page's own URLs are relative to
     * @param task runs something in a task of its own, which is no work of the
     *   page's
     * @param isAtWork whether tasks that the page has set off are to come
     * @param setTimeout the browser's own, which is no work of the page's
     */
    constructor(base, task, isAtWork, setTimeout) {
      this.#base = base;
      this.#task = task;
      this.#isAtWork = isAtWork;
      this.#setTimeout = setTimeout;
    }
    /**
     * The page asks for something. If it only may, as nobody can tell whether a
     * script element will run, the gate has a while to ask about it: it does so
     * at once if there is a request.
     */
    asks(method, url, onlyMay = false) {
      const key = this.#key(method, url);
      const asked = {};
      const alike = this.#asked.get(key);
      if (alike) alike.push(asked);
      else this.#asked.set(key, [asked]);
      if (onlyMay) this.#setTimeout(() => this.#forget(key, asked), UNASKED_MS);
      let reading = 0;
      let step = 0;
      const over = (taken) => {
        if (asked.taken !== void 0) return;
        asked.taken = taken;
        if (asked.tell) asked.tell(taken);
        else this.#setTimeout(() => this.#forget(key, asked), UNASKED_MS);
      };
      const goesOn = () => {
        const its = ++step;
        const look = (tasks) => {
          if (asked.taken !== void 0 || its !== step || reading > 0) return;
          if (tasks > 0 && this.#isAtWork()) this.#task(() => look(tasks - 1));
          else over(true);
        };
        this.#task(() => look(TAKEN_TASKS));
      };
      return {
        reads: () => {
          reading++;
          let ended = false;
          return () => {
            if (ended) return;
            ended = true;
            reading--;
            goesOn();
          };
        },
        answered: goesOn,
        dropped: () => over(false),
        isHeld: () => asked.tell !== void 0
      };
    }
    /**
     * The gate asks, once for each request that the browser tells it of, in the
     * order they were made. Resolves to true once the page has taken the answer, to false if the
     * page has given up on the request, and to null if it made none.
     */
    async taken(method, url) {
      const key = this.#key(method, url);
      const asked = this.#asked.get(key)?.[0];
      if (!asked) return null;
      this.#forget(key, asked);
      return asked.taken ?? new Promise((tell) => asked.tell = tell);
    }
    #forget(key, asked) {
      const left = this.#asked.get(key)?.filter((one) => one !== asked) ?? [];
      if (left.length > 0) this.#asked.set(key, left);
      else this.#asked.delete(key);
    }
    #key(method, url) {
      let whole = url;
      try {
        whole = new URL(url, this.#base()).href;
      } catch {
      }
      return `${method.toUpperCase()} ${whole.split("#", 1)[0]}`;
    }
  };
  var runsAlone = ({ type, async, noModule }) => async === true && !noModule && (!type || /^(text|application)\/(java|ecma)script$/i.test(type));
  function trackScripts(win, answers) {
    const { document: doc, MutationObserver: Observer } = win;
    if (!doc || !Observer) return;
    const known = /* @__PURE__ */ new WeakSet();
    const waiting = /* @__PURE__ */ new Map();
    const over = (url, taking) => {
      const all = waiting.get(url) ?? [];
      for (const one of all.splice(0, all.indexOf(taking) + 1)) one.answered();
      if (all.length === 0) waiting.delete(url);
    };
    const observer = new Observer((changes) => {
      for (const { addedNodes } of changes) {
        for (const script of Array.from(addedNodes)) {
          if (script.localName !== "script" || known.has(script)) continue;
          if (typeof script.src !== "string" || !script.src || !runsAlone(script)) continue;
          known.add(script);
          const url = script.src;
          const taking = answers.asks("GET", url, true);
          waiting.set(url, [...waiting.get(url) ?? [], taking]);
          for (const type of ["load", "error"]) {
            script.addEventListener?.(type, () => over(url, taking));
          }
        }
      }
    });
    observer.observe(doc, { childList: true, subtree: true });
  }
  function registerAnswers(probe, answers) {
    probe.handlers["answer.taken"] = (command) => {
      const { method, url } = command;
      return answers.taken(method, url);
    };
  }

  // src/whole.ts
  var SILENCE_MS = 250;
  var WAIT_MS = 1e3;
  var Stream = globalThis.ReadableStream;
  var READERS2 = ["getReader", "pipeThrough", "pipeTo", "tee", "cancel", "values", Symbol.asyncIterator];
  function giveWhole(stream, setTimeout, clearTimeout, heard) {
    const native = Object.getPrototypeOf(stream);
    const isLocked = () => Reflect.get(native, "locked", stream);
    const getReader = stream.getReader.bind(stream);
    let whole;
    for (const name of READERS2) {
      const method = Reflect.get(native, name);
      if (!method) continue;
      const value = (...args) => {
        if (!whole && isLocked()) return Reflect.apply(method, stream, args);
        whole ??= gathered(getReader, setTimeout, clearTimeout, heard);
        return Reflect.apply(method, whole, args);
      };
      Object.defineProperty(stream, name, { value, configurable: true, writable: true });
    }
    Object.defineProperty(stream, "locked", {
      get: () => whole?.locked || !whole && isLocked(),
      configurable: true
    });
  }
  function gathered(getReader, setTimeout, clearTimeout, heard) {
    let reader;
    let asked;
    const after = (ms) => {
      let timer;
      const isOver = new Promise((then) => timer = setTimeout(() => then(true), ms));
      return { isOver, end: () => clearTimeout(timer) };
    };
    const isLater = async (next, waited) => {
      const silence = after(SILENCE_MS);
      const failed = next.then(
        () => false,
        () => true
      );
      const said = await Promise.race([failed, silence.isOver, waited]);
      silence.end();
      return said;
    };
    return new Stream(
      {
        type: "bytes",
        async pull(controller) {
          reader ??= getReader();
          const parts = [];
          let wait;
          let isDone = false;
          for (; ; ) {
            asked ??= reader.read();
            if (wait && await isLater(asked, wait.isOver)) break;
            const { done, value } = await asked;
            isDone = done;
            if (done) break;
            asked = void 0;
            parts.push(value);
            heard();
            wait ??= after(WAIT_MS);
          }
          wait?.end();
          if (parts.length > 0) controller.enqueue(joined(parts));
          if (!isDone) return;
          controller.close();
          controller.byobRequest?.respond(0);
        },
        cancel: (why) => (reader ??= getReader()).cancel(why)
      },
      // Nothing is read that the page has not asked for.
      { highWaterMark: 0 }
    );
  }
  function joined(parts) {
    if (parts.length === 1) return parts[0];
    const whole = new Uint8Array(parts.reduce((length, part) => length + part.length, 0));
    let at = 0;
    for (const part of parts) {
      whole.set(part, at);
      at += part.length;
    }
    return whole;
  }

  // src/workers.ts
  var WORKER_LOOK_MS = 500;
  var WORKER_SILENCE_MS = 2e3;
  var WORKER_LIMIT_MS = 5e3;
  var Talk = class {
    #reason;
    #tools;
    /** How many answers the worker owes the page. */
    #owed = 0;
    /** Ends the busy reason, while there is one. */
    #end;
    /** Whether the worker has ever said anything, and whether it is taken to say nothing. */
    #spoke = false;
    #mute = false;
    /** Whether nothing will ever answer. */
    #stopped = false;
    /** Whether its script is still on the way. */
    #loading;
    /** Whether either has said something in the last while, so that this is looked at. */
    #going = false;
    /** How many looks it has gone on for, and for how many nothing was said. */
    #looks = 0;
    #quiet = 0;
    #inputs = 0;
    constructor(reason, loading, tools) {
      this.#reason = reason;
      this.#loading = loading;
      this.#tools = tools;
    }
    asked() {
      if (this.#mute || this.#stopped) return;
      this.#owed++;
      this.#quiet = 0;
      if (!this.#going) this.#looks = 0;
      this.#sinceInput();
      if (!this.#going) this.#look();
      if (!this.#isBackground()) this.#end ??= this.#tools.begin(this.#reason);
    }
    loaded() {
      if (!this.#loading) return;
      this.#loading = false;
      this.#quiet = 0;
    }
    answered() {
      this.loaded();
      this.#spoke = true;
      this.#mute = false;
      this.#quiet = 0;
      this.#sinceInput();
      if (this.#going && this.#isBackground()) this.#tools.aside();
      if (this.#owed === 0 || --this.#owed > 0) return;
      this.#tools.task(() => {
        if (this.#owed === 0) this.#letGo();
      });
    }
    /** The worker was stopped, or never started. */
    stopped() {
      this.#stopped = true;
      this.#letGo();
    }
    /** Starts the time that the two may go on for again, if there was an input. */
    #sinceInput() {
      const inputs = this.#tools.inputs();
      if (inputs !== this.#inputs) this.#looks = 0;
      this.#inputs = inputs;
    }
    /** Whether the two have gone on for too long to be waited for. */
    #isBackground() {
      return this.#looks * WORKER_LOOK_MS >= WORKER_LIMIT_MS;
    }
    #letGo() {
      this.#end?.();
      this.#end = void 0;
    }
    #look() {
      this.#going = true;
      this.#tools.setTimeout(() => {
        this.#looks++;
        if (!this.#loading) this.#quiet++;
        const never = this.#loading && this.#isBackground();
        if (never || this.#quiet * WORKER_LOOK_MS >= WORKER_SILENCE_MS || this.#stopped) {
          this.#loading = false;
          this.#mute = !this.#spoke;
          this.#owed = 0;
          this.#going = false;
          this.#letGo();
          return;
        }
        if (this.#isBackground()) this.#letGo();
        this.#look();
      }, WORKER_LOOK_MS);
    }
  };
  var Loads = class {
    #win;
    /** The browser's own, whatever the page puts in its place. */
    #Observer;
    #waiting = /* @__PURE__ */ new Map();
    #observing = false;
    constructor(win) {
      this.#win = win;
      this.#Observer = win.PerformanceObserver;
    }
    /**
     * Calls `then` once the script at `url` has loaded, which the browser says
     * before the worker's first word. Gives whether it will.
     */
    expect(url, then) {
      let script;
      try {
        script = new URL(url, this.#win.document?.baseURI);
      } catch {
        return false;
      }
      if (!/^https?:$/.test(script.protocol) || !this.#observe()) return false;
      script.hash = "";
      const waiting = this.#waiting.get(script.href);
      if (waiting) waiting.push(then);
      else this.#waiting.set(script.href, [then]);
      return true;
    }
    #observe() {
      if (this.#observing) return true;
      if (!this.#Observer) return false;
      try {
        new this.#Observer((list) => {
          for (const { name } of list.getEntries()) {
            const script = name.split("#", 1)[0];
            const waiting = this.#waiting.get(script);
            this.#waiting.delete(script);
            waiting?.forEach((then) => then());
          }
        }).observe({ type: "resource" });
      } catch {
        return false;
      }
      this.#observing = true;
      return true;
    }
  };
  function trackWorkers(win, tools) {
    const talks = /* @__PURE__ */ new WeakMap();
    const loads = new Loads(win);
    for (const name of ["Worker", "SharedWorker"]) {
      const Native = win[name];
      if (typeof Native !== "function") continue;
      const { addEventListener } = Native.prototype;
      const port = Object.getOwnPropertyDescriptor(Native.prototype, "port")?.get;
      const hear = (on, type, heard) => Reflect.apply(addEventListener, on, [type, heard]);
      win[name] = new Proxy(Native, {
        construct(target, args, newTarget) {
          const worker = Reflect.construct(target, args, newTarget);
          const speaker = port ? Reflect.apply(port, worker, []) : worker;
          const url = String(args[0]);
          const loading = !port && loads.expect(url, () => talk.loaded());
          const talk = new Talk(`worker ${shortened(url)}`, loading, tools);
          talks.set(speaker, talk);
          for (const type of ["message", "messageerror"]) {
            hear(speaker, type, () => talk.answered());
          }
          hear(worker, "error", (e) => {
            if (e.message === void 0) talk.stopped();
            else talk.answered();
          });
          return worker;
        }
      });
    }
    for (const Speaks of [win.Worker, win.MessagePort]) {
      const postMessage = Speaks?.prototype.postMessage;
      if (!Speaks || !postMessage) continue;
      Speaks.prototype.postMessage = new Proxy(postMessage, {
        apply(target, self, args) {
          Reflect.apply(target, self, args);
          talks.get(self)?.asked();
        }
      });
    }
    const made = win.Worker?.prototype;
    if (!made?.terminate) return;
    made.terminate = new Proxy(made.terminate, {
      apply(target, self, args) {
        Reflect.apply(target, self, args);
        talks.get(self)?.stopped();
      }
    });
  }
  function shortened(url) {
    return url.length > 120 ? `${url.slice(0, 120)}…` : url;
  }

  // src/idle.ts
  var INPUT = "input";
  var LOAD = "load";
  var BROWSERS_OWN = /^(about:neterror|chrome-error:)/;
  var ONLY_LOADING = JSON.stringify([LOAD]);
  var TIMER_HORIZON_MS = 5e3;
  var IdleTracker = class {
    #send;
    #version;
    #defer;
    #work = /* @__PURE__ */ new Map();
    #checks = [];
    #soon = [];
    #nextId = 1;
    #scheduled = false;
    /** Whether the frame that the next check follows has begun. */
    #begun = false;
    /** Whether something has changed since. */
    #late = false;
    /** How many times in a row a check has waited for another frame. */
    #marks = 0;
    #waits = 0;
    /** Where the page has set off for, and what ends each wait. */
    #leaving = /* @__PURE__ */ new Set();
    #stayed = [];
    #ignoring = false;
    /** What was last reported: "idle", the busy reasons, or nothing yet. */
    #last = "idle";
    /**
     * @param send posts a message on the probe channel
     * @param version the current tree version, sent with idle
     * @param defer runs the re-check once the page has had a chance to start
     *   any work the last change caused. If it says when that chance begins,
     *   what changes later gets one of its own before the page is idle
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
    /** How many times the page has been marked. */
    get marks() {
      return this.#marks;
    }
    /**
     * Reports a busy with this single reason at once, then re-checks: an
     * input, or the virtual clock starting to run what fell due.
     */
    mark(reason) {
      this.#marks++;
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
     * Marks the page as on its way to `url`, or as waiting for a file from
     * there. Call the returned function if the page hears that it is over.
     */
    leaving(url, reason = "navigation") {
      const leaving = { url, reason, end: this.begin(reason) };
      this.#leaving.add(leaving);
      return () => {
        leaving.end();
        this.#leaving.delete(leaving);
      };
    }
    /** Calls `then` with each URL that turns out to bring no page. */
    onStaying(then) {
      this.#stayed.push(then);
    }
    /**
     * A file from `url` is complete or given up: ends the first wait for it. A
     * redirect can have led there, so with none it ends the first for any file.
     */
    downloaded(url) {
      const waits = [...this.#leaving];
      const wait = waits.find((w) => w.url === url) ?? waits.find((w) => w.reason === DOWNLOAD);
      this.#stayed.forEach((then) => then(url));
      if (!wait) return;
      wait.end();
      this.#leaving.delete(wait);
    }
    /** Ends the wait for `url`, or for every URL. */
    staying(url) {
      if (url !== void 0) this.#stayed.forEach((then) => then(url));
      for (const leaving of this.#leaving) {
        if (url !== void 0 && leaving.url !== url) continue;
        leaving.end();
        this.#leaving.delete(leaving);
      }
    }
    /** Waits for nothing from now on, whatever is pending. */
    ignore() {
      this.#ignoring = true;
      this.#schedule();
    }
    /** Says something that is no state of the page's. */
    say(message) {
      this.#send(message);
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
    /** Adds a source of when a soon timer falls due, read on every check. */
    addSoon(due) {
      this.#soon.push(due);
    }
    /** Runs `then` once a re-check could have followed another so many times. */
    after(checks, then) {
      if (checks === 0) then();
      else this.#defer(() => this.after(checks - 1, then), () => {
      });
    }
    /** Re-checks soon, for sources that cannot say when they change. */
    recheck() {
      this.#schedule();
    }
    /** Re-checks soon, though a check is on its way: the page it was asked in has gone, and took it along. */
    restart() {
      this.#scheduled = this.#begun = this.#late = false;
      this.#schedule();
    }
    /** Re-checks after a frame of its own, though one may have begun. */
    observes() {
      this.#schedule();
      this.#late = true;
    }
    /** Reports the current state now, even if unchanged. */
    report() {
      this.#last = void 0;
      this.#evaluate();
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
      return this.#ignoring ? [] : [...this.#work.values(), ...this.#checks.flatMap((c) => c())];
    }
    #schedule() {
      if (this.#begun) this.#late = true;
      if (this.#scheduled) return;
      this.#scheduled = true;
      const begins = () => {
        this.#begun = true;
        this.#late = false;
      };
      this.#defer(() => {
        const late = this.#late && this.#waits < LATE_CHECKS && this.idle;
        this.#scheduled = this.#begun = this.#late = false;
        this.#waits = late ? this.#waits + 1 : 0;
        if (late) this.#schedule();
        else this.#evaluate();
      }, begins);
    }
    #evaluate() {
      const reasons = this.#reasons();
      const state = reasons.length > 0 ? JSON.stringify(reasons) : "idle";
      const due = state === ONLY_LOADING ? Infinity : Math.min(...this.#soon.map((s) => s() ?? Infinity));
      const soon = due === Infinity ? {} : { soon_due_ms: due };
      const key = due === Infinity ? state : `${state} ${due}`;
      if (key === this.#last) return;
      this.#last = key;
      this.#send(
        reasons.length > 0 ? { type: "busy", reasons, ...soon } : { type: "idle", version: this.#version(), ...soon }
      );
    }
  };
  var LATE_CHECKS = 10;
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
  var REASON_URL = 120;
  function shortened2(url) {
    return url.length > REASON_URL ? `${url.slice(0, REASON_URL)}…` : url;
  }
  function trackImages(win, tracker, later, setTimeout) {
    if (!win.document?.images) return;
    const loads = lazyLoads(win, tracker, setTimeout);
    tracker.addCheck(() => {
      const reasons = [];
      const images = win.document.images;
      for (let i = 0; i < images.length; i++) {
        const image = images[i];
        if (image.loading === "lazy" ? loads(image) : !image.complete) {
          reasons.push(`image ${shortened2(image.currentSrc || image.src)}`);
        }
      }
      if (reasons.length > 0) later(() => tracker.recheck());
      return reasons;
    });
    const settled = () => tracker.recheck();
    onDocument(win, "load", settled);
    onDocument(win, "error", settled);
  }
  function lazyLoads(win, tracker, setTimeout) {
    const Observer = win.IntersectionObserver;
    if (!Observer) return () => false;
    const inView = /* @__PURE__ */ new WeakMap();
    const area = ({ width, height }) => width * height;
    const observer = new Observer(
      (entries) => {
        for (const { target, isIntersecting, intersectionRect, boundingClientRect } of entries) {
          if (!inView.has(target)) continue;
          const shows = area(intersectionRect) > 0 || area(boundingClientRect) === 0;
          inView.set(target, isIntersecting && shows);
        }
        tracker.recheck();
      },
      { threshold: [0, 1e-6] }
    );
    const forget = (image) => {
      if (inView.delete(image)) observer.unobserve(image);
    };
    return (image) => {
      if (image.complete || win.document?.hidden) {
        forget(image);
        return false;
      }
      if (!inView.has(image)) {
        inView.set(image, void 0);
        observer.observe(image);
        setTimeout(() => {
          if (!inView.has(image) || inView.get(image) !== void 0) return;
          inView.set(image, false);
          tracker.recheck();
        }, VIEW_REPORT_MS);
      }
      return inView.get(image) ?? true;
    };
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
    const other = (reason) => !reason.startsWith(IMPORT) && reason !== HYDRATION;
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
        const coming = [...asked].some((one) => !one.there);
        quiet = coming || tracker.pending(other) ? 0 : quiet + 1;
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
    const untold = /* @__PURE__ */ new Map();
    const isPreloaded = (link) => {
      heardOf.add(link);
      preloads.get(link)?.();
      preloads.delete(link);
      untold.delete(link);
    };
    const awaitBundled = (link) => {
      const file = bare(link.href);
      const fetches = () => (timings?.("resource") ?? []).filter((one) => bare(one.name) === file).length;
      const before = fetches();
      untold.set(link, { file, had: () => before > 0 && fetches() === before });
      preloads.set(link, tracker.begin(`preload GET ${file}`));
      after(PRELOAD_FRAMES, () => isPreloaded(link));
    };
    const isFetched = (link) => {
      let frames = AWAIT_FRAMES;
      const look = () => {
        const waits = untold.get(link);
        if (waits && !waits.had() && frames-- > 0) later(look);
        else isPreloaded(link);
      };
      if (untold.has(link)) after(RUN_FRAMES, look);
      else isPreloaded(link);
    };
    const awaitPreloads = () => {
      const links = doc?.querySelectorAll?.(
        ":is(link[rel=modulepreload], link[rel=preload][as=script]):not([href=''])"
      );
      for (const link of Array.from(links ?? [])) {
        const applies = (!link.media || win.matchMedia?.(link.media).matches !== false) && (!link.type || /(java|ecma)script/i.test(link.type));
        const known = heardOf.has(link) || preloads.has(link);
        if (known || !bare(link.href) || !applies) continue;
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
      isFetched(script);
      isStyled(script, type === "load");
      if (script.localName !== "script") return;
      ran.add(script);
      for (const code of asked) if (code.there && bare(code.url) === bare(script.src)) isOver(code);
    };
    onDocument(win, "load", heard);
    onDocument(win, "error", heard);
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
            const added = win.document?.readyState !== "loading" ? addedByVite(node) : void 0;
            if (added === "code") {
              bundled.add(bare(node.href));
              awaitBundled(node);
            }
            if (added === "style") {
              sheets.set(node, tracker.begin(`style sheet ${bare(node.href)}`));
            }
            if (node.type === "module" && !node.src && win.document?.readyState !== "loading") inline = true;
          }
        }
      });
      const observe = () => observer.observe(win.document, { childList: true, subtree: true });
      observe();
      onNextPage(win, observe);
    }
    return {
      started(url, called) {
        const file = bare(url);
        told.set(file, (told.get(file) ?? 0) + 1);
        called &&= !(inline && isGecko(win));
        const end = tracker.begin(`${IMPORT}GET ${bare(url)}`);
        asked.add({ url, called, there: false, broken: false, finishing: false, end });
        for (const [link, one] of [...untold]) if (one.file === file) isPreloaded(link);
        tracker.flush();
      },
      ended(url, loaded) {
        const code = [...asked].find((one) => !one.there && one.url === url);
        if (!code) return;
        if (!loaded) for (const other2 of asked) other2.broken = true;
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
    if (!Native) return { task: (then) => void setTimeout(then, 0), isAtWork: () => false };
    const probe = probeGlobal(win);
    if (probe.MessageChannel) return { task: taskQueue(win), isAtWork: () => false };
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
    const replace2 = (port, name, then) => {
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
          replace2(from, "postMessage", () => {
            if (!closed && !posts.lost && (started || to.onmessage)) posted(posts);
          });
          replace2(to, "start", () => started = true);
          for (const port of [from, to]) {
            replace2(port, "close", () => {
              closed = true;
              done(posts);
            });
          }
          to.addEventListener("message", () => arrived(posts));
        }
        return channel;
      }
    });
    return { task, isAtWork: () => end !== void 0 };
  }
  var REPORT_CHECKS = 3;
  var ASK = { spulAsk: true };
  var ANSWER = { spulAnswer: true };
  var ANSWER_CHECKS = 3;
  var FRAME_ANSWER_MS = 500;
  var FRAME_LOAD_MS = 2e3;
  var LOADING = /* @__PURE__ */ new Set([LOAD, "navigation"]);
  var BRINGS_A_FRAME = /^(https?|blob|data|about|javascript):/i;
  function onFrameLoad(win, loaded) {
    onDocument(win, "load", (e) => {
      const frame = e?.target?.contentWindow;
      if (frame) loaded(frame);
    });
  }
  function onNextPage(win, then) {
    const first = win.document;
    let over = false;
    const look = () => {
      if (over || win.document === first) return;
      over = true;
      then();
    };
    for (const type of ["DOMContentLoaded", "load"]) win.addEventListener(type, look, { capture: true });
  }
  function onDocument(win, type, heard) {
    const listen = () => win.document?.addEventListener?.(type, heard, { capture: true });
    listen();
    onNextPage(win, listen);
  }
  function ownProbe(frame) {
    try {
      return frame.__spulProbe;
    } catch {
      return void 0;
    }
  }
  function onMessage(win, kind, heard) {
    win.addEventListener(
      "message",
      (e) => {
        const event = e;
        if (event?.data?.[kind] !== true) return;
        event.stopImmediatePropagation?.();
        if (event.source) heard(event.source);
      },
      { capture: true }
    );
  }
  function trackAddedFrames(win, tracker, later, setTimeout, gaveUp) {
    const seen2 = /* @__PURE__ */ new WeakSet();
    const started = /* @__PURE__ */ new WeakSet();
    const added = () => Array.from(win.document?.getElementsByTagName?.("iframe") ?? []);
    const start = (frame) => {
      started.add(frame);
      tracker.recheck();
    };
    const loaded = (frame) => {
      if (started.has(frame)) return;
      const iframe = added().find((one) => one.contentWindow === frame);
      if (iframe?.hasAttribute?.("sandbox") && !iframe.sandbox?.contains("allow-scripts")) {
        tracker.after(REPORT_CHECKS, () => start(frame));
        return;
      }
      const ask = ownProbe(frame)?.ask;
      if (ask) ask(() => tracker.after(1, () => start(frame)));
      else frame.postMessage?.(ASK, "*");
      setTimeout(() => start(frame), FRAME_ANSWER_MS);
    };
    onMessage(win, "spulAnswer", start);
    if (win.document?.readyState === "complete") {
      for (const { contentWindow } of added()) if (contentWindow) started.add(contentWindow);
    }
    tracker.addCheck(() => {
      const reasons = [];
      for (const iframe of added()) {
        const { contentWindow: frame, loading, src } = iframe;
        if (!frame || started.has(frame) || loading === "lazy") continue;
        if (src && !BRINGS_A_FRAME.test(src)) continue;
        if (!seen2.has(frame)) {
          seen2.add(frame);
          setTimeout(() => {
            if (started.has(frame)) return;
            gaveUp(frame);
            start(frame);
          }, FRAME_LOAD_MS);
          iframe.addEventListener?.("load", () => loaded(frame));
        }
        reasons.push(`iframe ${shortened2(src || "about:blank")}`);
      }
      if (reasons.length > 0) later(() => tracker.recheck());
      return reasons;
    });
    onFrameLoad(win, loaded);
    tracker.onStaying((url) => {
      for (const { contentWindow, src } of added()) {
        if (contentWindow && src === url) start(contentWindow);
      }
    });
  }
  var COMMITTING_INPUTS = ["pointerdown", "keydown", "wheel"];
  var SETTING_OFF_MS = 64;
  var MOVING_MS = 1e3;
  var BRINGS_A_PAGE = /^(https?|file|blob|about):/i;
  var WHEEL_FRAMES = 2;
  var CLICK_AFTER_TOUCH_MS = 1e3;
  var WHEEL_SCROLL_FRAMES = 60;
  var SCROLL_QUIET_FRAMES = 5;
  var DOWNLOAD = "download";
  function isGecko(win) {
    return win.CSS?.supports?.("-moz-appearance", "none") === true;
  }
  var FORWARDED_INPUT = { spulInput: true };
  function isForwardedInput(data) {
    return typeof data === "object" && data !== null && data["spulInput"] === true;
  }
  function frameState(data) {
    if (typeof data !== "object" || data === null) return void 0;
    const { spulFrame: reasons, soon_due_ms: due } = data;
    if (!Array.isArray(reasons) || !reasons.every((r) => typeof r === "string")) return void 0;
    return { reasons, due: typeof due === "number" ? due : void 0 };
  }
  function frameSays(data) {
    if (typeof data !== "object" || data === null) return void 0;
    const said = data["spulSays"];
    if (said?.type === "log" && typeof said.text === "string") {
      return { type: "log", level: "warn", text: said.text };
    }
    return said?.type === "hydration.unknown" && typeof said.framework === "string" ? { type: said.type, framework: said.framework, detail: String(said.detail) } : void 0;
  }
  function hearFrames(win, tracker) {
    win.addEventListener(
      "message",
      (e) => {
        const event = e;
        const said = frameSays(event?.data);
        if (!said) return;
        event?.stopImmediatePropagation?.();
        tracker.say(said);
      },
      { capture: true }
    );
  }
  function frameSender(top) {
    return (m) => {
      if (m.type !== "busy" && m.type !== "idle") {
        top.postMessage({ spulSays: m }, "*");
        return;
      }
      const mark = m.type === "busy" && m.reasons.length === 1 && m.reasons[0] === INPUT;
      const soon = m.soon_due_ms === void 0 ? {} : { soon_due_ms: m.soon_due_ms };
      top.postMessage(
        mark ? FORWARDED_INPUT : { spulFrame: m.type === "busy" ? m.reasons : [], ...soon },
        "*"
      );
    };
  }
  function trackFrames(win, tracker, later, setTimeout) {
    const frames = /* @__PURE__ */ new Map();
    const unloaded = /* @__PURE__ */ new WeakSet();
    const note = (frame, state) => {
      const reasons = unloaded.has(frame) ? state.reasons.filter((r) => !LOADING.has(r)) : state.reasons;
      if (reasons.length > 0 || state.due !== void 0) frames.set(frame, { ...state, reasons });
      else frames.delete(frame);
    };
    const drop = (frame) => {
      unloaded.add(frame);
      const state = frames.get(frame);
      if (state) note(frame, state);
      tracker.recheck();
    };
    tracker.addCheck(() => {
      const reasons = [];
      for (const [frame, state] of frames) {
        if (frame.closed) frames.delete(frame);
        else reasons.push(...state.reasons.map((r) => `frame ${r}`));
      }
      if (reasons.length > 0) later(() => tracker.recheck());
      return reasons;
    });
    tracker.addSoon(() => {
      const due = [...frames.values()].flatMap((state) => state.due ?? []);
      return due.length > 0 ? Math.min(...due) : void 0;
    });
    win.addEventListener(
      "message",
      (e) => {
        const event = e;
        const source = event?.source;
        const fromFrame = typeof source === "object" && source !== null && source !== win;
        if (isForwardedInput(event?.data)) {
          event?.stopImmediatePropagation?.();
          if (fromFrame) frames.set(source, { reasons: [INPUT] });
          tracker.input();
          return;
        }
        const state = frameState(event?.data);
        if (state === void 0) return;
        event?.stopImmediatePropagation?.();
        if (!fromFrame) return;
        note(source, state);
        if (state.reasons.includes("navigation")) {
          setTimeout(() => {
            if (frames.get(source)?.reasons === state.reasons) drop(source);
          }, FRAME_LOAD_MS);
        }
        if (state.reasons.length > 0) tracker.flush();
        else tracker.recheck();
      },
      { capture: true }
    );
    onFrameLoad(win, (frame) => {
      unloaded.delete(frame);
      const state = frames.get(frame);
      if (!state) return;
      tracker.after(REPORT_CHECKS, () => {
        if (frames.get(frame) !== state) return;
        const left = state.reasons.includes("navigation") ? { reasons: [] } : { ...state, reasons: state.reasons.filter((r) => r !== LOAD) };
        note(frame, left);
        tracker.recheck();
      });
    });
    return drop;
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
    probeGlobal(target).late = (win.document?.scripts?.length ?? 0) > 0;
    const clock = clockLink(target);
    clock.changed = () => tracker.recheck();
    clock.mark = isChild ? () => tracker.recheck() : (reason) => tracker.mark(reason);
    clock.settled = isChild ? () => tracker.flush() : () => {
    };
    tracker.addCheck(() => clock.reasons());
    tracker.addSoon(() => clock.soonDue());
    const virtual = clock.virtual;
    const raf = clock.native?.requestAnimationFrame ?? win.requestAnimationFrame.bind(win);
    trackFiles(target, tracker);
    if (win.document?.readyState !== void 0) {
      const end = isChild ? tracker.begin(LOAD) : tracker.loading();
      const passing = !isChild && win.location?.href === "";
      const loaded = () => {
        end();
        if (isChild) tracker.report();
      };
      if (BROWSERS_OWN.test(win.document.documentURI ?? "")) {
        const shown = () => {
          loaded();
          tracker.ignore();
        };
        if (win.document.readyState === "loading") win.addEventListener("DOMContentLoaded", shown, { once: true });
        else shown();
      } else if (win.document.readyState !== "complete") {
        win.addEventListener("load", loaded, { once: true });
        if (isChild) {
          win.document.addEventListener?.("readystatechange", () => {
            if (win.document?.readyState === "complete") tracker.after(1, loaded);
          });
        }
      } else if (!passing) end();
    }
    onNextPage(win, () => tracker.restart());
    const setTimeout = clock.native?.setTimeout ?? win.setTimeout.bind(win);
    const clearTimeout = clock.native?.clearTimeout ?? win.clearTimeout.bind(win);
    const { task, isAtWork: hasTasks } = trackTasks(win, tracker, setTimeout);
    trackDialogs(target, tracker, setTimeout);
    const isAtWork = () => hasTasks() || clock.virtual && clock.reasons().length > 0;
    const answers = new Answers(() => win.document?.baseURI, task, isAtWork, setTimeout);
    registerAnswers(probeGlobal(target), answers);
    trackScripts(win, answers);
    const fetch = win.fetch;
    if (fetch) {
      win.fetch = function(input, init) {
        const { method, url } = requested(input, init);
        const what = `${method} ${url}`;
        const end = tracker.begin(`fetch ${what}`);
        const joinChain = clock.carry();
        const signal = init?.signal ?? input?.signal;
        const taking = signal?.aborted ? void 0 : answers.asks(method, url);
        try {
          return fetch.call(win, input, init).then(
            (r) => {
              joinChain();
              trackBody(r, { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing: /* @__PURE__ */ new Set() });
              taking?.answered();
              end();
              return r;
            },
            (e) => {
              if (signal?.aborted) taking?.dropped();
              else {
                joinChain();
                taking?.answered();
              }
              end();
              throw e;
            }
          );
        } catch (e) {
          taking?.dropped();
          end();
          throw e;
        }
      };
    }
    const xhr = win.XMLHttpRequest?.prototype;
    if (xhr) {
      const open = xhr.open;
      const send = xhr.send;
      const abort = xhr.abort;
      const what = /* @__PURE__ */ new WeakMap();
      const joins = /* @__PURE__ */ new WeakMap();
      const takings = /* @__PURE__ */ new WeakMap();
      const heard = /* @__PURE__ */ new WeakSet();
      const answered = function() {
        if (this.readyState !== 4) return;
        joins.get(this)?.();
        joins.delete(this);
      };
      xhr.open = function(...args) {
        what.set(this, { method: String(args[0]).toUpperCase(), url: String(args[1]) });
        joins.delete(this);
        takings.get(this)?.dropped();
        if (!heard.has(this)) {
          this.addEventListener("readystatechange", answered);
          this.addEventListener("loadend", () => takings.get(this)?.answered());
        }
        heard.add(this);
        return open.apply(this, args);
      };
      xhr.abort = function() {
        joins.delete(this);
        takings.get(this)?.dropped();
        return abort.call(this);
      };
      xhr.send = function(body) {
        const { method, url } = what.get(this) ?? {};
        const end = tracker.begin(`xhr ${method ? `${method} ${url}` : "request"}`);
        this.addEventListener("loadend", end, { once: true });
        const before = takings.get(this);
        const taking = method ? answers.asks(method, url) : void 0;
        if (taking) takings.set(this, taking);
        joins.set(this, clock.carry());
        try {
          return send.call(this, body);
        } catch (e) {
          taking?.answered();
          if (before) takings.set(this, before);
          end();
          throw e;
        }
      };
    }
    const frame = nextFrame(win, raf, setTimeout);
    const later = (cb) => isChild || win.document?.hidden ? void setTimeout(cb, 16) : frame(cb);
    let aside;
    if (!virtual) trackTimers(win, tracker, setTimeout, clearTimeout, raf, frame, () => aside === tracker.marks);
    trackWorkers(win, {
      begin: (reason) => tracker.begin(reason),
      inputs: () => tracker.marks,
      aside: () => {
        if (aside === void 0) task(() => aside = void 0);
        aside = tracker.marks;
      },
      task,
      setTimeout
    });
    trackImages(win, tracker, later, setTimeout);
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
    if (typeof target.document?.getElementById === "function") {
      trackHydration(target, {
        pending: (which) => tracker.pending(which),
        addCheck: (check) => tracker.addCheck(check),
        recheck: () => tracker.recheck(),
        later,
        warn: (text) => tracker.say({ type: "log", level: "warn", text }),
        unknown: (framework, detail) => tracker.say({ type: "hydration.unknown", framework, detail }),
        onNextPage: (then) => onNextPage(win, then)
      });
    }
    if (!isChild) hearFrames(win, tracker);
    const code = trackCode(win, tracker, later, load);
    installInputs(win, tracker, isChild, later, setTimeout);
    return code;
  }
  function trackTimers(win, tracker, setTimeout, clearTimeout, raf, frame, aside) {
    const timers = /* @__PURE__ */ new Map();
    let inTimer = false;
    let isAside = false;
    const asAside = (cb) => (...args) => {
      isAside = true;
      try {
        cb(...args);
      } finally {
        isAside = false;
      }
    };
    const nativeSetTimeout = setTimeout;
    win.setTimeout = (cb, ms, ...args) => {
      const delay = Number(ms ?? 0) || 0;
      if (typeof cb !== "function" || delay > TIMER_HORIZON_MS || inTimer) {
        return nativeSetTimeout(cb, ms, ...args);
      }
      if (isAside || aside()) {
        return nativeSetTimeout(asAside(cb), ms, ...args);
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
      if (isAside || aside()) return raf(asAside(cb));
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
  var BURST = 10;
  function downloadLimit() {
    let count = 0;
    let first = 0;
    return (at) => {
      if (count >= BURST) {
        if (at - first <= 1e3) return true;
        count = 0;
      }
      if (count++ === 0) first = at;
      return false;
    };
  }
  function trackLeaving(win, tracker, setTimeout, isChild) {
    const navigation = win.navigation;
    if (!navigation) return;
    let settingOff;
    const leaving = /* @__PURE__ */ new WeakMap();
    const leftOut = isGecko(win) ? () => false : downloadLimit();
    navigation.addEventListener("navigate", (e) => {
      if (e.destination.sameDocument) {
        if (e.hashChange) settingOff?.();
        else if (e.navigationType === "traverse") {
          e.signal.addEventListener("abort", () => settingOff?.());
        }
        return;
      }
      settingOff?.();
      const downloads = typeof e.downloadRequest === "string";
      if (!downloads && !BRINGS_A_PAGE.test(e.destination.url)) return;
      if (downloads && leftOut(e.timeStamp)) {
        win.console?.warn(
          `Chrome saves at most ${BURST} files that a page downloads within a second. It left out ${e.destination.url}`
        );
        return;
      }
      const away = isChild ? "leaving" : "navigation";
      const over = tracker.leaving(e.destination.url, downloads ? DOWNLOAD : away);
      leaving.set(e, over);
      e.signal.addEventListener("abort", () => {
        if (!downloads || e.defaultPrevented) over();
      });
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
  function trackTabs(win, tracker, setTimeout) {
    const holds = [];
    const opening = () => {
      const end = tracker.begin("tab");
      const mine = () => {
        const at = holds.indexOf(mine);
        if (at < 0) return;
        holds.splice(at, 1);
        end();
      };
      holds.push(mine);
      setTimeout(mine, OPENING_MS);
      return mine;
    };
    probeGlobal(win).handlers["tab.opened"] = () => {
      holds[0]?.();
      return null;
    };
    const unlessTakenOver = (event) => {
      const over = opening();
      setTimeout(() => {
        if (event.defaultPrevented) over();
      }, 0);
    };
    const capture = { capture: true, passive: true };
    win.addEventListener(
      "click",
      (e) => {
        const click = e;
        const link = click?.composedPath().find(isLink);
        if (click && link && !link.hasAttribute?.("download") && opensTab(win, link.target)) unlessTakenOver(click);
      },
      capture
    );
    win.addEventListener(
      "submit",
      (e) => {
        const submit = e;
        const target = submit?.submitter?.getAttribute?.("formtarget") ?? submit?.target?.target;
        if (submit && opensTab(win, target)) unlessTakenOver(submit);
      },
      capture
    );
    const open = win.open;
    if (!open) return;
    const known = /* @__PURE__ */ new WeakSet();
    win.open = function(...args) {
      const opened = open.apply(this, args);
      const isCutOff = !opened && /\b(noopener|noreferrer)\b/.test(String(args[2] ?? ""));
      const isNew = opened && !known.has(opened) && opened.parent === opened && opened !== win.top;
      if (opened) known.add(opened);
      if (isCutOff || isNew) opening();
      return opened;
    };
  }
  var OPENING_MS = 1e3;
  function isLink(n) {
    const { localName, hasAttribute } = n;
    return (localName === "a" || localName === "area") && !!hasAttribute?.call(n, "href");
  }
  function opensTab(win, target) {
    const base = () => win.document?.querySelector?.("base[target]")?.target;
    const name = typeof target === "string" && target || base() || "_self";
    if (/^_(self|top|parent)$/i.test(name)) return false;
    if (/^_blank$/i.test(name)) return true;
    for (let w = win; w; w = w.parent === w ? void 0 : w.parent) {
      try {
        if (w.name === name) return false;
        const frames = Array.from(w.document?.querySelectorAll?.("iframe, frame") ?? []);
        if (frames.some((frame) => frame.name === name)) return false;
      } catch {
        continue;
      }
    }
    return true;
  }
  function isLinkHere(n) {
    const link = n;
    if (link.localName !== "a" && link.localName !== "area") return false;
    if (!link.hasAttribute?.("href")) return false;
    return typeof link.target !== "string" || /^(_self|_top|_parent)?$/i.test(link.target);
  }
  function byFinger(e) {
    const pointer = e;
    return pointer?.pointerType === "touch" && pointer.isTrusted !== false;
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
    trackTabs(win, tracker, setTimeout);
    trackLeaving(win, tracker, setTimeout, isChild);
    if (!isChild) {
      trackAddedFrames(win, tracker, later, setTimeout, trackFrames(win, tracker, later, setTimeout));
    } else {
      const ask = (answered) => tracker.after(ANSWER_CHECKS, () => {
        tracker.report();
        answered();
      });
      probeGlobal(win).ask = ask;
      onMessage(win, "spulAsk", (page) => ask(() => page.postMessage?.(ANSWER, "*")));
      trackAddedFrames(win, tracker, later, setTimeout, () => {
      });
    }
    const held = (press, releases, reason, pressed = () => {
    }) => {
      let release;
      const released = () => {
        release?.();
        release = void 0;
      };
      win.addEventListener(
        press,
        () => {
          release ??= tracker.begin(reason);
          pressed();
        },
        capture
      );
      for (const type of releases) win.addEventListener(type, released, capture);
      return released;
    };
    let finger;
    const lift = () => {
      finger?.end();
      finger = void 0;
    };
    win.addEventListener(
      "pointerdown",
      (e) => {
        if (byFinger(e)) finger ??= { end: tracker.begin("touch"), clicks: true };
      },
      capture
    );
    for (const type of ["touchstart", "touchend"]) {
      win.addEventListener(
        type,
        (e) => {
          const touched = finger;
          if (!touched) return;
          setTimeout(() => {
            if (cancelled(e)) touched.clicks = false;
            if (type === "touchend" && !touched.clicks && finger === touched) lift();
          }, 0);
          if (type === "touchend") {
            setTimeout(() => {
              if (finger === touched) lift();
            }, CLICK_AFTER_TOUCH_MS);
          }
        },
        capture
      );
    }
    win.addEventListener(
      "click",
      (e) => {
        if (e?.isTrusted !== false) lift();
      },
      capture
    );
    for (const type of ["pointercancel", "pagehide"]) win.addEventListener(type, lift, capture);
    const newPress = trackDrags(win, probeGlobal(win), tracker, () => letGo(), setTimeout);
    const letGo = held("pointerdown", ["pointerup", "pointercancel", "pagehide"], "pointer pressed", newPress);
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
  var STREAM_SILENCE_MS = 2e3;
  var STREAM_MS = 5e3;
  function replace(of, name, by) {
    const native = of[name];
    if (typeof native !== "function") return;
    const value = by((...args) => Reflect.apply(native, of, args));
    Object.defineProperty(of, name, { value, configurable: true, writable: true });
  }
  function trackBody(response, answer) {
    if (typeof response !== "object" || response === null) return;
    const { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing } = answer;
    const heard = () => hearing.forEach((hear) => hear());
    for (const name of BODY_READERS) {
      replace(response, name, (read) => (...args) => {
        const end = tracker.begin(`read ${what}`);
        const joinChain = clock.carry();
        const hasRead = taking?.reads();
        const isRead = () => {
          if (!signal?.aborted) joinChain();
          hasRead?.();
          end();
        };
        try {
          const reading = read(...args);
          reading.then(isRead, isRead);
          return reading;
        } catch (e) {
          hasRead?.();
          end();
          throw e;
        }
      });
    }
    const r = response;
    const events = /^text\/event-stream\b/i.test(r.headers?.get("content-type") ?? "");
    if (!("body" in r) || events && what.startsWith("GET ")) return;
    let stream;
    Object.defineProperty(r, "body", {
      get: () => {
        const now = Reflect.get(Object.getPrototypeOf(r), "body", r);
        if (now !== stream) {
          if (now && taking?.isHeld()) {
            giveWhole(now, setTimeout, clearTimeout, heard);
          }
          trackStream(now, answer);
        }
        return stream = now;
      },
      configurable: true
    });
  }
  function trackStream(stream, answer) {
    if (typeof stream !== "object" || stream === null) return;
    const { what, signal, tracker, clock, setTimeout, clearTimeout, taking, hearing } = answer;
    const waits = /* @__PURE__ */ new Set();
    let endless = false;
    let cancelled2 = false;
    let silence;
    let longest;
    const isEndless = () => {
      endless = true;
      for (const end of waits) end();
    };
    const isOver = () => {
      clearTimeout(silence);
      clearTimeout(longest);
      longest = void 0;
    };
    const listen = () => {
      clearTimeout(silence);
      silence = void 0;
      if (waits.size > 0 && !endless) silence = setTimeout(isEndless, STREAM_SILENCE_MS);
    };
    hearing.add(() => {
      if (silence !== void 0) listen();
    });
    const waited = (asked, whole = false) => {
      if (endless) return asked;
      longest ??= setTimeout(isEndless, STREAM_MS);
      const joinChain = clock.carry();
      const work = tracker.begin(`read ${what}`);
      const hasRead = taking?.reads();
      const end = () => {
        if (!waits.delete(end)) return;
        hasRead?.();
        work();
      };
      waits.add(end);
      if (!whole && waits.size === 1) listen();
      const has = (more) => {
        if (!signal?.aborted && !cancelled2) joinChain();
        end();
        if (more) listen();
        else isOver();
      };
      return asked.then(
        (part) => {
          has(!whole && part.done === false);
          return part;
        },
        (e) => {
          has(false);
          throw e;
        }
      );
    };
    const each = (read) => (...args) => waited(read(...args));
    replace(stream, "getReader", (native) => (...args) => {
      const reader = native(...args);
      replace(reader, "read", each);
      replace(reader, "cancel", (cancel) => (...why) => {
        cancelled2 = true;
        return cancel(...why);
      });
      return reader;
    });
    for (const name of ["values", Symbol.asyncIterator]) {
      replace(stream, name, (native) => (...args) => {
        const parts = native(...args);
        replace(parts, "next", each);
        return parts;
      });
    }
    replace(stream, "pipeThrough", (native) => (...args) => {
      const after = native(...args);
      trackStream(after, answer);
      return after;
    });
    replace(stream, "tee", (native) => () => {
      const both = native();
      for (const one of both) trackStream(one, answer);
      return both;
    });
    replace(
      stream,
      "pipeTo",
      (native) => (...args) => waited(native(...args), true)
    );
  }
  function requested(input, init) {
    const req = typeof input === "object" && input !== null ? input : {};
    const method = String(init?.method ?? req.method ?? "GET").toUpperCase();
    const url = typeof input === "string" ? input : String(req.url ?? input);
    return { method, url };
  }
  var VIEW_REPORT_MS = 500;
  function viewReports(win, setTimeout, observes) {
    const Native = win.IntersectionObserver;
    if (!Native) return (then) => then();
    const { observe, disconnect } = Native.prototype;
    let used = false;
    Native.prototype.observe = new Proxy(observe, {
      apply(target, self, args) {
        used = true;
        observes();
        return Reflect.apply(target, self, args);
      }
    });
    return (then, begins) => {
      const { hidden, documentElement: root } = win.document ?? {};
      if (!used || !root || hidden) return then();
      begins();
      let reported = false;
      const report = () => {
        if (reported) return;
        reported = true;
        disconnect.call(own);
        then();
      };
      const own = new Native(report);
      observe.call(own, root);
      setTimeout(report, VIEW_REPORT_MS);
    };
  }
  function startIdle(target, send, version) {
    const native = clockLink(target).native;
    const raf = native?.requestAnimationFrame ?? target.requestAnimationFrame.bind(target);
    const task = taskQueue(target);
    const top = target.top;
    const inFrame = top !== null && top !== void 0 && top !== target;
    const setTimer = native?.setTimeout ?? target.setTimeout.bind(target);
    const frame = nextFrame(target, raf, setTimer);
    let runsTasks = false;
    const observed = viewReports(target, setTimer, () => tracker.observes());
    const afterFrame = (cb, begins) => {
      if (target.document.hidden) return task(cb);
      if (!inFrame) return frame(() => observed(() => task(cb), begins));
      let done = false;
      const go = () => {
        if (done) return;
        done = true;
        runsTasks = true;
        task(cb);
      };
      raf(() => observed(go, begins));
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
    registerIdleHandlers(probe, tracker, (reason) => {
      tracker.mark(reason);
      if (inFrame && !runsTasks) top.postMessage({ spulFrame: [] }, "*");
    });
    return tracker;
  }
  function registerIdleHandlers(probe, tracker, mark = (reason) => tracker.mark(reason)) {
    probe.handlers["mark"] = (command) => {
      mark(command.reason ?? INPUT);
      return null;
    };
    probe.handlers["navigation.ended"] = (command) => {
      const { url, download } = command;
      if (download) tracker.downloaded(url);
      else tracker.staying(url);
      return null;
    };
  }
  return __toCommonJS(idle_exports);
})();
