// What a page has asked its web workers.
//
// A page hands a worker its slow work, such as a search, and shows the result
// when the worker says it. The probe cannot see into a worker, but it sees
// what the page posts to one and what comes back. So the page is busy with
// `worker <url>` until the worker has answered as many times as it was asked.
//
// Some workers are told things that they do not answer. The page waits no
// longer once a worker has said nothing for WORKER_SILENCE_MS, and does not
// wait again for one that has never said anything until it does. A page and a
// worker that go on and on are waited for WORKER_LIMIT_MS, and then not until
// they have fallen quiet.
//
// These gaps remain. A worker that reports how far it is before it answers
// is taken to have answered. One that the page waits to hear from without
// having asked it anything is not waited for, and nor is one that is asked
// through a port of a MessageChannel. An answer that takes longer than those
// limits is missed: a worker's timers and work run on real time.

/** How long a worker may say nothing before the page stops waiting for it. */
export const WORKER_SILENCE_MS = 2000;

/** How long the page waits for a worker that it goes on talking to. */
export const WORKER_LIMIT_MS = 5000;

/** What a worker is spoken to through: itself, or a shared worker's port. */
type Speaker = Pick<EventTarget, "addEventListener"> & { postMessage: (...args: unknown[]) => void };

type Constructor = (new (...args: unknown[]) => Speaker & { port?: Speaker }) & {
  prototype: { postMessage: Speaker["postMessage"]; terminate?: () => void };
};

/** The parts of a window that make workers and speak to them. */
export interface WorkerWindow {
  Worker?: unknown;
  SharedWorker?: unknown;
  MessagePort?: unknown;
}

export interface WorkerTools {
  /** Adds a busy reason; call what it returns to end it. */
  begin: (reason: string) => () => void;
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
  /** Whether it says nothing, as far as anyone knows. */
  #mute = false;
  #spoke = false;
  /** Whether a wait is on, though the page may no longer be busy with it. */
  #waiting = false;
  /** Ends the busy reason, while there is one. */
  #end: (() => void) | undefined;
  /** Counts the waits, and what is said in them: a timer is for one of each. */
  #wait = 0;
  #said = 0;

  constructor(reason: string, tools: WorkerTools) {
    this.#reason = reason;
    this.#tools = tools;
  }

  asked(): void {
    if (this.#mute) return;
    this.#owed++;
    if (!this.#waiting) this.#begin();
    this.#listen();
  }

  answered(): void {
    this.#spoke = true;
    this.#mute = false;
    if (this.#owed === 0) return;
    this.#owed--;
    this.#listen();
    // The page's own handler runs after this, in the same task, and may ask
    // for more.
    if (this.#owed === 0) this.#tools.task(() => this.#owed === 0 && this.over());
  }

  /** Nothing more is waited for. */
  over(): void {
    this.#owed = 0;
    this.#waiting = false;
    this.#wait++;
    this.#letGo();
  }

  #begin(): void {
    this.#waiting = true;
    this.#end = this.#tools.begin(this.#reason);
    const wait = ++this.#wait;
    this.#tools.setTimeout(() => {
      if (wait === this.#wait) this.#letGo();
    }, WORKER_LIMIT_MS);
  }

  #letGo(): void {
    this.#end?.();
    this.#end = undefined;
  }

  #listen(): void {
    const said = ++this.#said;
    this.#tools.setTimeout(() => {
      if (said !== this.#said || !this.#waiting) return;
      this.#mute = !this.#spoke;
      this.over();
    }, WORKER_SILENCE_MS);
  }
}

/** Keeps the page busy while a worker owes it an answer. */
export function trackWorkers(win: WorkerWindow, tools: WorkerTools): void {
  const talks = new WeakMap<object, Talk>();
  for (const name of ["Worker", "SharedWorker"] as const) {
    const Native = win[name] as Constructor | undefined;
    if (typeof Native !== "function") continue;
    win[name] = new Proxy(Native, {
      construct(target, args, newTarget) {
        const worker = Reflect.construct(target, args, newTarget) as InstanceType<Constructor>;
        const speaker = worker.port ?? worker;
        const talk = new Talk(`worker ${shortened(String(args[0]))}`, tools);
        talks.set(speaker, talk);
        // Heard before the page's own handlers.
        for (const type of ["message", "messageerror"]) {
          speaker.addEventListener(type, () => talk.answered());
        }
        worker.addEventListener("error", (e) => {
          // Its script did not load, or something in it failed.
          if ((e as Partial<ErrorEvent>).message === undefined) talk.over();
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
      talks.get(self)?.over();
    },
  });
}

/** A worker made from a `data:` URL can have a huge one. */
function shortened(url: string): string {
  return url.length > 120 ? `${url.slice(0, 120)}…` : url;
}
