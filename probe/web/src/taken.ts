// The answers that the page takes in.
//
// The network gate gives a page one answer at a time (spec/world.md, "Holding
// responses"). The browser says when an answer has arrived, which can be
// before the page has seen it, and what the page does with one can decide
// what becomes of the next: it may give up on a request that is still under
// way. So the gate asks here whether the page has taken the answer, and gives
// it the next one then (`answer.taken`). That also tells it of a request that
// the page gave up on while its answer was held: Firefox says nothing of one.
//
// One gap remains: Chrome can tell of a request that the page gave up on at
// once only after the next one like it, and the two are taken for each other.

import type { ProbeGlobal } from "./probe.ts";

/**
 * How many tasks an answer has to set off others in. A library puts its
 * own off by a few: React draws in one and runs the effects in the next.
 */
export const TAKEN_TASKS = 20;

/**
 * How long a request that is over waits for the gate to ask about it. The gate
 * asks as soon as the browser tells of the request. The browser never tells of
 * some, and the next one like them must not be taken for them.
 */
export const UNASKED_MS = 2000;

/** One request of the page's, until it has taken the answer. */
export interface Taking {
  /** The page has begun to read the body. Call what it returns when it has. */
  reads: () => () => void;
  /** The page has its answer, or knows that none will come. */
  answered: () => void;
  /** The page has given up on it. */
  dropped: () => void;
  /** Whether the gate has asked about it: it has the answer whole, unless it passes on one from outside. */
  isHeld: () => boolean;
}

/** What has become of a request. */
interface Asked {
  /** Whether the page has taken the answer, or given up on it. */
  taken?: boolean;
  /** Tells the gate. */
  tell?: (taken: boolean) => void;
}

/** The requests that the page has made, of the kinds it can tell of. */
export class Answers {
  /** Those the gate has not asked about, by method and URL, oldest first. */
  readonly #asked = new Map<string, Asked[]>();
  readonly #base: () => string | undefined;
  readonly #task: (then: () => void) => void;
  readonly #isAtWork: () => boolean;
  readonly #setTimeout: (then: () => void, ms: number) => unknown;

  /**
   * @param base what the page's own URLs are relative to
   * @param task runs something in a task of its own, which is no work of the
   *   page's
   * @param isAtWork whether tasks that the page has set off are to come
   * @param setTimeout the browser's own, which is no work of the page's
   */
  constructor(
    base: () => string | undefined,
    task: (then: () => void) => void,
    isAtWork: () => boolean,
    setTimeout: (then: () => void, ms: number) => unknown,
  ) {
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
  asks(method: string, url: string, onlyMay = false): Taking {
    const key = this.#key(method, url);
    const asked: Asked = {};
    const alike = this.#asked.get(key);
    if (alike) alike.push(asked);
    else this.#asked.set(key, [asked]);
    if (onlyMay) this.#setTimeout(() => this.#forget(key, asked), UNASKED_MS);
    let reading = 0;
    /** Which of the page's steps came last: it goes on after each. */
    let step = 0;
    const over = (taken: boolean) => {
      if (asked.taken !== undefined) return;
      asked.taken = taken;
      if (asked.tell) asked.tell(taken);
      else this.#setTimeout(() => this.#forget(key, asked), UNASKED_MS);
    };
    const goesOn = () => {
      const its = ++step;
      const look = (tasks: number) => {
        if (asked.taken !== undefined || its !== step || reading > 0) return;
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
      isHeld: () => asked.tell !== undefined,
    };
  }

  /**
   * The gate asks, once for each request that the browser tells it of, in the
   * order they were made. Resolves to true once the page has taken the answer, to false if the
   * page has given up on the request, and to null if it made none.
   */
  async taken(method: string, url: string): Promise<boolean | null> {
    const key = this.#key(method, url);
    const asked = this.#asked.get(key)?.[0];
    if (!asked) return null;
    this.#forget(key, asked);
    return asked.taken ?? new Promise((tell) => (asked.tell = tell));
  }

  #forget(key: string, asked: Asked): void {
    const left = this.#asked.get(key)?.filter((one) => one !== asked) ?? [];
    if (left.length > 0) this.#asked.set(key, left);
    else this.#asked.delete(key);
  }

  #key(method: string, url: string): string {
    let whole = url;
    try {
      whole = new URL(url, this.#base()).href;
    } catch {
      // The request fails, and the gate never hears of it.
    }
    return `${method.toUpperCase()} ${whole.split("#", 1)[0]}`;
  }
}

/** A script element, as far as this looks at one. */
interface Script {
  localName?: string;
  src?: unknown;
  type?: string;
  async?: boolean;
  noModule?: boolean;
  addEventListener?: (type: "load" | "error", cb: () => void) => void;
}

/** Whether a script runs as soon as it has come. */
const runsAlone = ({ type, async, noModule }: Script) =>
  async === true && !noModule && (!type || /^(text|application)\/(java|ecma)script$/i.test(type));

/**
 * A page has the answer to a script that it adds once the script has run.
 *
 * That is so for one that runs as soon as it comes, which is what a bundler
 * adds for the code of another page. Any other can wait for an answer that the
 * gate gives only after its own: a module for what it imports, and one in the
 * page's own text for the scripts and style sheets before it. For those the
 * browser's word is enough. One inside another element that is added, or in a
 * shadow root, is not seen.
 *
 * One made by `innerHTML`, or a copy of one that ran, never runs, and nothing
 * tells it from the others. The gate may take the request of the next one with
 * its URL for its own, so it is over when that one is.
 */
export function trackScripts(win: object, answers: Answers): void {
  const { document: doc, MutationObserver: Observer } = win as {
    document?: object;
    MutationObserver?: new (
      cb: (changes: Array<{ addedNodes: ArrayLike<Script> }>) => void,
    ) => { observe: (target: object, options: object) => void };
  };
  if (!doc || !Observer) return;
  // One that is moved is not asked for again.
  const known = new WeakSet<Script>();
  /** Those that have not run, by URL, in the order they were added. */
  const waiting = new Map<string, Taking[]>();
  const over = (url: string, taking: Taking) => {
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
        waiting.set(url, [...(waiting.get(url) ?? []), taking]);
        for (const type of ["load", "error"] as const) {
          script.addEventListener?.(type, () => over(url, taking));
        }
      }
    }
  });
  observer.observe(doc, { childList: true, subtree: true });
}

/** Adds the gate's question to the shared probe object. */
export function registerAnswers(probe: ProbeGlobal, answers: Answers): void {
  probe.handlers["answer.taken"] = (command) => {
    const { method, url } = command as { method: string; url: string };
    return answers.taken(method, url);
  };
}

