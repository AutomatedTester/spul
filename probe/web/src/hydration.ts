// When a page that a server rendered has become live. Until a framework has
// attached its handlers to the server's markup (hydrated it), a tap there
// does nothing, or what the bare HTML says. No event says when that is over,
// so this reads what each framework itself leaves in the page and sets.

/** The busy reason while the server's markup is not live yet. */
export const HYDRATION = "hydration";

/**
 * How many frames of nothing else going on, and no progress, end the wait: a
 * second. By then the framework is not coming, or waits for what is not.
 */
export const STALLED_FRAMES = 60;

/** A page's state, for one framework. */
type State =
  /** Its server rendered the page, and it has yet to start in it. */
  | "marked"
  /** How many parts have yet to become live, and whether it is at it now. */
  | { parts: number; working?: boolean }
  /** It is there, and says nothing this knows how to read. */
  | { unknown: string }
  /** Nothing of its own is in the page. */
  | undefined;

interface Framework {
  /** As its people write it. */
  name: string;
  state: (win: Page) => State;
  /** Sees to what the page would not show later, before any of its scripts. */
  prepare?: (win: Page) => void;
  /** Whether parts can still come once all there were are live. */
  grows?: (win: Page) => boolean;
  /** The parts it puts off until something an input does not bring about. */
  late?: (win: Page) => string[];
}

type Fields = Record<string, unknown>;
type Page = Window & typeof globalThis & Fields;

const field = (of: unknown, ...names: string[]): unknown =>
  names.reduce<unknown>((at, name) => (at as Fields | null | undefined)?.[name], of);

/** Where an app can be in a page: a container of its own, or all of it. */
function places(win: Page): object[] {
  const doc = win.document;
  const body = doc.body ? [doc.body, ...Array.from(doc.body.children)] : [];
  return [doc, ...body, ...Array.from(doc.querySelectorAll("astro-island"))];
}

/**
 * A fiber, React's record of an element. A root's first is in
 * `container.__reactContainer$<random>`, and one of a boundary whose markup is
 * the server's still has `memoizedState.dehydrated`.
 */
interface Fiber {
  tag: number;
  memoizedState: { isDehydrated?: unknown; dehydrated?: unknown } | null;
  child: Fiber | null;
  sibling: Fiber | null;
}

/** What React keeps of a whole root. */
interface Root {
  current?: Fiber;
  /** Its next task, while it has work that it can do. */
  callbackNode?: unknown;
}

/** The tags of the fibers that hydrate on their own: Suspense and Activity. */
const BOUNDARIES = [13, 31];

function dehydrated(root: Fiber): number {
  let count = 0;
  // Not by way of `return`: that can lead to a parent as it was before.
  const todo: Array<Fiber | null> = [root];
  while (todo.length > 0) {
    const at = todo.pop();
    if (!at) continue;
    if (BOUNDARIES.includes(at.tag) && at.memoizedState?.dehydrated) count++;
    todo.push(at.sibling, at.child);
  }
  return count;
}

/** Whether the root that this page's framework itself hydrates has yet to be one. */
function isUnstarted(win: Page, started: object[]): boolean {
  const doc = win.document;
  // Next.js: its app is the whole page, its pages are in an element.
  if (win["__next_f"]) return !started.includes(doc);
  if (doc.getElementById("__NEXT_DATA__")) {
    const root = doc.getElementById("__next");
    return root !== null && !started.includes(root);
  }
  return Boolean(win["__reactRouterContext"] ?? win["__remixContext"]) && started.length === 0;
}

const REACT: Framework = {
  name: "React",
  state(win) {
    const started: object[] = [];
    let parts = 0;
    let working = false;
    for (const place of places(win)) {
      const key = Object.keys(place).find((key) => key.startsWith("__reactContainer$"));
      // Before React 18 a page was live once `hydrate` returned.
      const old = "_reactRootContainer" in place;
      const root = field(place, key ?? "", "stateNode") as Root | undefined;
      if (!old && !root?.current) continue;
      started.push(place);
      if (old || !root?.current) continue;
      const whole = root.current.memoizedState?.isDehydrated;
      if (typeof whole !== "boolean") return { unknown: "a version of React it does not know" };
      // An island that only the page renders is empty at first.
      const empty = (place as Element).localName === "astro-island" && !root.current.child;
      const left = whole || empty ? 1 : dehydrated(root.current);
      parts += left;
      working ||= left > 0 && Boolean(root.callbackNode);
    }
    if (isUnstarted(win, started)) return "marked";
    return started.length > 0 ? { parts, working } : undefined;
  },
};

const NUXT: Framework = {
  name: "Nuxt",
  state(win) {
    const data = win.document.getElementById("__NUXT_DATA__");
    if (data?.dataset["ssr"] !== "true") return undefined;
    const own = win.document.getElementById("__nuxt");
    const apps = [own, ...places(win)].map((place) => field(place, "__vue_app__"));
    const app = apps.find((app) => field(app, "$nuxt"));
    if (!app && !apps[0]) return "marked";
    const hydrating = field(app, "$nuxt", "isHydrating");
    if (typeof hydrating !== "boolean") return { unknown: "a version of Nuxt it does not know" };
    return { parts: hydrating ? 1 : 0 };
  },
};

/** The pages whose SvelteKit has started its router. */
const routing = new WeakSet<object>();

const SVELTEKIT: Framework = {
  name: "SvelteKit",
  // It sets nothing in the page once it is live. But then it starts its
  // router, the first to listen to both of these.
  prepare(win) {
    const listen = win.addEventListener;
    const needed = new Set(["popstate", "hashchange"]);
    const heard = function (this: unknown, ...args: Parameters<typeof listen>) {
      if (isSvelteKit(win) && needed.delete(args[0]) && needed.size === 0) {
        routing.add(win);
        if (win.addEventListener === heard) win.addEventListener = listen;
      }
      return listen.apply((this ?? win) as Window, args);
    } as typeof listen;
    win.addEventListener = heard;
    listen.call(win, "load", () => {
      if (!isSvelteKit(win) && win.addEventListener === heard) win.addEventListener = listen;
    });
  },
  state(win) {
    if (!isSvelteKit(win)) return undefined;
    return routing.has(win) ? { parts: 0 } : "marked";
  },
};

const isSvelteKit = (win: Page) => Object.keys(win).some((key) => key.startsWith("__sveltekit_"));

/** Whether each island that waits to be seen has been, once that is known. */
const seen = new WeakMap<Element, boolean>();

/** Whether an island is on the screen, as far as a scroll or a parent lets it. */
function isSeen(win: Page, island: Element, options: unknown): boolean {
  const known = seen.get(island);
  if (known !== undefined) return known;
  // The browser says so after the next frame. Until then it may be.
  seen.set(island, true);
  const rootMargin = field(options, "rootMargin");
  const observer = new win.IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) seen.set(island, true);
      else if (entries.length === island.children.length) seen.set(island, false);
    },
    typeof rootMargin === "string" ? { rootMargin } : {},
  );
  // The island has no box of its own.
  for (const part of Array.from(island.children)) observer.observe(part);
  return true;
}

/** An island of Astro's: a part with a framework of its own, or none. */
const islands = (win: Page) =>
  Array.from(win.document.querySelectorAll("astro-island[ssr]")).map((island) => {
    const when = island.getAttribute("client");
    let value: unknown;
    try {
      value = field(JSON.parse(island.getAttribute("opts") ?? ""), "value");
    } catch {
      // Not a way of Astro's own to say when.
    }
    const why = typeof value === "string" ? `client:${when}="${value}"` : `client:${when}`;
    // One inside another waits for it.
    if (island.parentElement?.closest("astro-island[ssr]")) return { now: false, late: false, why };
    if (when === "visible") return { now: isSeen(win, island, value), late: false, why };
    const now =
      when === "load" ||
      when === "idle" ||
      when === "only" ||
      (when === "media" && win.matchMedia(String(value)).matches);
    return { now, late: !now, why };
  });

const ASTRO: Framework = {
  name: "Astro",
  state(win) {
    if (!win.document.querySelector("astro-island")) return undefined;
    return { parts: islands(win).filter((island) => island.now).length };
  },
  // From the server, one by one, or with the next page of its own router.
  grows: (win) => Boolean(win["Astro"]),
  late: (win) => islands(win).flatMap((island) => (island.late ? [island.why] : [])),
};

const ANGULAR: Framework = {
  name: "Angular",
  state(win) {
    const roots = Array.from(win.document.querySelectorAll("[ng-server-context]"));
    if (roots.length === 0) return undefined;
    // An element has `ngh` until it is hydrated. One in a deferred block
    // keeps it, and has the taps on it replayed once it is live. A root that
    // never had it is drawn afresh.
    const dead = roots.filter((root) => root.hasAttribute("ngh") || !("__ngContext__" in root));
    return dead.length > 0 ? "marked" : { parts: 0 };
  },
};

const SOLID: Framework = {
  name: "Solid",
  state: (win) => (win["_$HY"] ? { unknown: "Solid leaves nothing that says so" } : undefined),
};

const FRAMEWORKS = [REACT, NUXT, SVELTEKIT, ASTRO, ANGULAR, SOLID];

/** What `trackHydration` needs of the idle probe. */
export interface Watch {
  /** Whether any pending work's reason is one of these. */
  pending: (which: (reason: string) => boolean) => boolean;
  addCheck: (check: () => string[]) => void;
  recheck: () => void;
  /** Runs this after the next frame, as no work of the page. */
  later: (cb: () => void) => void;
  warn: (text: string) => void;
  unknown: (framework: string, detail: string) => void;
  /** Calls this once another page has taken the place of the window's. */
  onNextPage: (then: () => void) => void;
}

/**
 * Keeps the page busy with HYDRATION from its load event until each framework
 * in it has hydrated what the server sent. A page that no framework will
 * hydrate is not looked at again.
 */
export function trackHydration(target: Window, watch: Watch): void {
  const win = target as Page;
  for (const framework of FRAMEWORKS) framework.prepare?.(win);
  /** Unset until the page has loaded: that keeps it busy, and it may still grow. */
  let waiting: boolean | undefined;
  let over = false;
  let last = "";
  let still = 0;
  const said = new Set<string>();
  const once = (what: string, say: () => void) => {
    if (!said.has(what)) say();
    said.add(what);
  };

  const look = () => {
    // `pending` runs the check below.
    waiting = true;
    const states = FRAMEWORKS.map((framework) => ({ framework, state: framework.state(win) }));
    let working = false;
    const open: Array<{ framework: Framework; parts: number | undefined }> = [];
    for (const { framework, state } of states) {
      if (state === "marked") open.push({ framework, parts: undefined });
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
          parts === undefined
            ? `${framework.name} has not started in a page its server rendered: its controls may be dead`
            : `${framework.name} has yet to hydrate ${parts} part${parts === 1 ? "" : "s"} of the page and nothing is left to wait for: controls there may be dead`,
        );
      }
      over = true;
    }
    waiting = open.length > 0 && !over;
    if (waiting) {
      // Hydrating says nothing as it goes on: look again after a frame.
      watch.later(look);
      return;
    }
    for (const framework of FRAMEWORKS) {
      for (const why of framework.late?.(win) ?? []) {
        once(why, () =>
          watch.warn(
            `${framework.name} hydrates a part of the page later (${why}): a tap there does nothing until then`,
          ),
        );
      }
    }
    over ||= !FRAMEWORKS.some((framework) => framework.grows?.(win));
    watch.recheck();
  };

  // What was found in the last page says nothing of this one.
  watch.onNextPage(() => {
    waiting = undefined;
    over = false;
    last = "";
    still = 0;
  });
  watch.addCheck(() => {
    if (!waiting && !over && win.document.readyState === "complete") {
      if (waiting === undefined || FRAMEWORKS.some((f) => f.grows?.(win) && isOpen(f.state(win)))) {
        look();
      }
    }
    return waiting ? [HYDRATION] : [];
  });
}

const isOpen = (state: State) =>
  state === "marked" || (state !== undefined && "parts" in state && state.parts > 0);
