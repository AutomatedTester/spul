// What the probes share inside a page: the hook object the daemon calls
// (`globalThis.__spulProbe`, see spec/probe.md) and the link between the
// clock probe and the idle probe. Each probe is bundled on its own, so
// they meet only through globals.

/** `globalThis.__spulProbe`, as spec/probe.md fixes it. */
export interface ProbeGlobal {
  handlers: Record<string, (command: unknown) => unknown>;
  call?(command: { type: string }): unknown;
  version?: number;
  /**
   * Not part of the contract: whether the page had scripts when the probe
   * came, which then cannot know what they set off.
   */
  late?: boolean;
  /** Not part of the contract: how the clock and idle probes meet. */
  clock?: ClockLink;
  /**
   * Not part of the contract: how a page asks a frame of its own origin to
   * report how it stands. The frame calls `answered` when it has.
   */
  ask?: (answered: () => void) => void;
  /** Not part of the contract: the window's own, before the idle probe
   * tracked the page's. The probes' tasks are not the page's work. */
  MessageChannel?: typeof MessageChannel;
}

/** The window's own timers, before the clock probe replaced them. */
export interface NativeTimers {
  setTimeout: (cb: () => void, ms?: number) => number;
  clearTimeout: (id: number | undefined) => void;
  requestAnimationFrame: (cb: (t: number) => void) => number;
}

/**
 * How the clock probe and the idle probe reach each other, whichever is
 * installed first: the daemon replaces the clock's preload script each
 * time the clock moves, so on a later page it runs after the idle probe's.
 * The clock fills in `virtual`, `reasons`, `soonDue`, `carry` and `native`; the
 * idle probe fills in `changed` and `mark`.
 */
export interface ClockLink {
  /** Whether a virtual clock runs in this document. */
  virtual: boolean;
  /** The clock's busy reasons: `timer` while a timer due now waits or runs. */
  reasons(): string[];
  /** When the document's next soon timer falls due, if one waits. */
  soonDue(): number | undefined;
  /**
   * For a request sent now. Call what it returns in the task that brings the
   * answer, before the page hears of it: the timers set there are then in the
   * chain of the timer that sent the request, if one did. Do not call it
   * when the page cancels the request: that is no task of its own.
   */
  carry(): () => void;
  /** Tells the idle probe the clock's reasons, or that, may have changed. */
  changed(): void;
  /** Reports a busy with this single reason at once. */
  mark(reason: string): void;
  /**
   * An advance has run what fell due. In a frame, the idle probe reports
   * what is pending at once, so the top-level document hears of it before
   * the daemon advances that document and its idle can count.
   */
  settled(): void;
  /** The window's own timers, when the clock was installed first. */
  native?: NativeTimers;
}

/**
 * The page's `__spulProbe`, created if missing. It is never replaced, and
 * nothing here replaces another probe's handlers.
 */
export function probeGlobal(win: object): ProbeGlobal {
  const g = win as { __spulProbe?: ProbeGlobal };
  return (g.__spulProbe ??= {
    handlers: {},
    call(command: { type: string }) {
      const handle = this.handlers[command.type];
      if (!handle) throw new Error(`the probe has no handler for ${command.type}`);
      return handle(command);
    },
  });
}

/** What a task queue needs of its window. */
interface TaskWindow {
  MessageChannel?: typeof MessageChannel;
  addEventListener?: (type: string, cb: (e?: unknown) => void, options?: unknown) => void;
}

/**
 * A task queue on a MessageChannel: unthrottled, and not a timer. Firefox
 * drops the messages still on their way when it puts a page aside in its
 * back-forward cache, so they are posted again when the page is shown.
 */
export function taskQueue(win: TaskWindow): (cb: () => void) => void {
  const { __spulProbe: probe } = win as { __spulProbe?: ProbeGlobal };
  const Channel = probe?.MessageChannel ?? win.MessageChannel ?? globalThis.MessageChannel;
  const channel = new Channel();
  const queue: Array<() => void> = [];
  channel.port1.onmessage = () => queue.shift()?.();
  win.addEventListener?.(
    "pageshow",
    (e) => {
      if ((e as PageTransitionEvent | undefined)?.persisted) {
        queue.forEach(() => channel.port2.postMessage(null));
      }
    },
    { capture: true, passive: true },
  );
  return (cb) => {
    queue.push(cb);
    channel.port2.postMessage(null);
  };
}

/** The page's clock link, created (as a real clock's) if missing. */
export function clockLink(win: object): ClockLink {
  return (probeGlobal(win).clock ??= {
    virtual: false,
    reasons: () => [],
    soonDue: () => undefined,
    carry: () => () => {},
    changed: () => {},
    mark: () => {},
    settled: () => {},
  });
}
