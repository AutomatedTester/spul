// What a page has asked its web workers.
//
// A page hands a worker its slow work, such as a search, and shows the result
// when the worker says it. The probe cannot see into a worker, but it sees
// what the page posts to one and what comes back. So the page is busy with
// `worker <url>` until the worker has answered as many times as it was asked.
//
// Some workers are told things that they do not answer. The page waits no
// longer once a worker has said nothing for WORKER_SILENCE_MS, and does not
// wait again for one that has never said anything until it does. That time
// starts once its script has loaded, where the browser tells. A page and a
// worker that go on and on are waited for WORKER_LIMIT_MS from the last input,
// and then not until they have fallen quiet. Nor are the timers and frames that
// the page then asks for as it hears the worker.
//
// Nothing says which question an answer is for, so they are only counted. A
// worker that says that it is ready, or how far it is, before it answers is
// taken to have answered, and an answer that comes too late to be waited for
// is taken for that to the next question. Nor is a worker waited for that the
// page listens to without having asked it anything, or that is asked through
// a port of a MessageChannel. What a worker does runs on real time.

/** How often a talk between the page and a worker is looked at. */
export const WORKER_LOOK_MS = 500;

/** How long a worker may say nothing before the page stops waiting for it. */
export const WORKER_SILENCE_MS = 2000;

/** How long the page waits for a worker that it goes on talking to. */
export const WORKER_LIMIT_MS = 5000;

/** What a worker is spoken to through: itself, or a shared worker's port. */
type Speaker = Pick<EventTarget, "addEventListener"> & { postMessage: (...args: unknown[]) => void };

type Constructor = (new (...args: unknown[]) => Speaker) & {
  prototype: Speaker & { terminate?: () => void };
};

/** The parts of a window that make workers and speak to them. */
export interface WorkerWindow {
  Worker?: unknown;
  SharedWorker?: unknown;
  MessagePort?: unknown;
  PerformanceObserver?: unknown;
  document?: { baseURI?: string };
}

export interface WorkerTools {
  /** Adds a busy reason; call what it returns to end it. */
  begin: (reason: string) => () => void;
  /** How many inputs the page has been given. */
  inputs: () => number;
  /**
   * Has the page not wait for the timers and frames asked for in this task, nor
   * for those that they ask for.
   */
  aside: () => void;
  /** Runs something in a task of the probe's own. */
  task: (then: () => void) => void;
  /** Must not be tracked work. */
  setTimeout: (cb: () => void, ms: number) => unknown;
}

/** The page's side of what it says to one worker. */
class Talk {
  readonly #reason: string;
  readonly #tools: WorkerTools;
  /** How many answers the worker owes the page. */
  #owed = 0;
  /** Ends the busy reason, while there is one. */
  #end: (() => void) | undefined;
  /** Whether the worker has ever said anything, and whether it is taken to say nothing. */
  #spoke = false;
  #mute = false;
  /** Whether nothing will ever answer. */
  #stopped = false;
  /** Whether its script is still on the way. */
  #loading: boolean;
  /** Whether either has said something in the last while, so that this is looked at. */
  #going = false;
  /** How many looks it has gone on for, and for how many nothing was said. */
  #looks = 0;
  #quiet = 0;
  #inputs = 0;

  constructor(reason: string, loading: boolean, tools: WorkerTools) {
    this.#reason = reason;
    this.#loading = loading;
    this.#tools = tools;
  }

  asked(): void {
    if (this.#mute || this.#stopped) return;
    this.#owed++;
    this.#quiet = 0;
    if (!this.#going) this.#looks = 0;
    this.#sinceInput();
    if (!this.#going) this.#look();
    if (!this.#isBackground()) this.#end ??= this.#tools.begin(this.#reason);
  }

  loaded(): void {
    if (!this.#loading) return;
    this.#loading = false;
    this.#quiet = 0;
  }

  answered(): void {
    this.loaded();
    this.#spoke = true;
    this.#mute = false;
    this.#quiet = 0;
    this.#sinceInput();
    // Or the page's next question, put from a timer, would hold the page in
    // turns with the answer.
    if (this.#going && this.#isBackground()) this.#tools.aside();
    if (this.#owed === 0 || --this.#owed > 0) return;
    // The page's own handler runs after this, in the same task, and may ask
    // for more.
    this.#tools.task(() => {
      if (this.#owed === 0) this.#letGo();
    });
  }

  /** The worker was stopped, or never started. */
  stopped(): void {
    this.#stopped = true;
    this.#letGo();
  }

  /** Starts the time that the two may go on for again, if there was an input. */
  #sinceInput(): void {
    const inputs = this.#tools.inputs();
    if (inputs !== this.#inputs) this.#looks = 0;
    this.#inputs = inputs;
  }

  /** Whether the two have gone on for too long to be waited for. */
  #isBackground(): boolean {
    return this.#looks * WORKER_LOOK_MS >= WORKER_LIMIT_MS;
  }

  #letGo(): void {
    this.#end?.();
    this.#end = undefined;
  }

  #look(): void {
    this.#going = true;
    this.#tools.setTimeout(() => {
      this.#looks++;
      if (!this.#loading) this.#quiet++;
      // The browser can name a script in words of its own, so one that has
      // not loaded by the limit may never be said to.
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
}

type Observer = new (heard: Loaded) => { observe: (what: { type: string }) => void };
type Loaded = (list: { getEntries: () => Array<{ name: string }> }) => void;

/** The workers' scripts that are on the way. */
class Loads {
  readonly #win: WorkerWindow;
  /** The browser's own, whatever the page puts in its place. */
  readonly #Observer: Observer | undefined;
  readonly #waiting = new Map<string, Array<() => void>>();
  #observing = false;

  constructor(win: WorkerWindow) {
    this.#win = win;
    this.#Observer = win.PerformanceObserver as Observer | undefined;
  }

  /**
   * Calls `then` once the script at `url` has loaded, which the browser says
   * before the worker's first word. Gives whether it will.
   */
  expect(url: string, then: () => void): boolean {
    let script: URL;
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

  #observe(): boolean {
    if (this.#observing) return true;
    if (!this.#Observer) return false;
    try {
      new this.#Observer((list) => {
        for (const { name } of list.getEntries()) {
          const script = name.split("#", 1)[0] as string;
          const waiting = this.#waiting.get(script);
          this.#waiting.delete(script);
          waiting?.forEach((then) => then());
        }
      }).observe({ type: "resource" });
    } catch {
      // The page makes its worker all the same.
      return false;
    }
    this.#observing = true;
    return true;
  }
}

/** Keeps the page busy while a worker owes it an answer. */
export function trackWorkers(win: WorkerWindow, tools: WorkerTools): void {
  const talks = new WeakMap<object, Talk>();
  const loads = new Loads(win);
  for (const name of ["Worker", "SharedWorker"] as const) {
    const Native = win[name] as Constructor | undefined;
    if (typeof Native !== "function") continue;
    // The browser's own: a subclass of the page's may have others, which must
    // not run before it is made.
    const { addEventListener } = Native.prototype;
    const port = Object.getOwnPropertyDescriptor(Native.prototype, "port")?.get;
    const hear = (on: Speaker, type: string, heard: (e: Event) => void) =>
      Reflect.apply(addEventListener, on, [type, heard]);
    win[name] = new Proxy(Native, {
      construct(target, args, newTarget) {
        const worker = Reflect.construct(target, args, newTarget) as Speaker;
        const speaker = port ? (Reflect.apply(port, worker, []) as Speaker) : worker;
        const url = String(args[0]);
        // Nothing tells of a shared worker's: another page may have loaded it.
        const loading = !port && loads.expect(url, () => talk.loaded());
        const talk: Talk = new Talk(`worker ${shortened(url)}`, loading, tools);
        talks.set(speaker, talk);
        // Heard before the page's own handlers.
        for (const type of ["message", "messageerror"]) {
          hear(speaker, type, () => talk.answered());
        }
        hear(worker, "error", (e) => {
          // Its script did not load, or something in it failed.
          if ((e as Partial<ErrorEvent>).message === undefined) talk.stopped();
          else talk.answered();
        });
        return worker;
      },
    });
  }
  for (const Speaks of [win.Worker, win.MessagePort] as Array<Constructor | undefined>) {
    const postMessage = Speaks?.prototype.postMessage;
    if (!Speaks || !postMessage) continue;
    Speaks.prototype.postMessage = new Proxy(postMessage, {
      apply(target, self: object, args) {
        // It throws for what cannot be sent.
        Reflect.apply(target, self, args);
        talks.get(self)?.asked();
      },
    });
  }
  const made = (win.Worker as Constructor | undefined)?.prototype;
  if (!made?.terminate) return;
  made.terminate = new Proxy(made.terminate, {
    apply(target, self: object, args) {
      Reflect.apply(target, self, args);
      talks.get(self)?.stopped();
    },
  });
}

/** A worker made from a `data:` URL can have a huge one. */
function shortened(url: string): string {
  return url.length > 120 ? `${url.slice(0, 120)}…` : url;
}
