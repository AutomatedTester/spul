// The service's pending work (`ServiceWork`), as the probe reports it in
// `work` messages: requests it is handling, timers due now, calls it has
// sent and not had answered, and work the application declared.

export type WorkKind = "request" | "job" | "timer" | "message" | "other";

/** One piece of pending work (`ServiceWork`). */
export interface WorkItem {
  kind: WorkKind;
  id: string;
  detail?: string;
  periodic?: boolean;
  /** A job that waits to run, here or in another process of the service. */
  queued?: boolean;
  trace_id?: string;
}

export class Work {
  #items = new Map<number, WorkItem>();
  #next = 0;
  #periodic: ReadonlySet<string>;
  #changed: () => void;
  readonly tell: () => void;

  /**
   * `periodic` is the service's declared periodic work (`welcome`'s
   * `periodic` names); `changed` is told each time the items change. `tell`
   * sends them as they are now, and not only as they are once this turn of
   * the event loop is over.
   */
  constructor(periodic: ReadonlySet<string>, changed: () => void, tell: () => void = () => {}) {
    this.#periodic = periodic;
    this.#changed = changed;
    this.tell = tell;
  }

  /** Adds an item; the function it returns ends it, once. */
  add(item: WorkItem): () => void {
    const key = this.#next++;
    this.#items.set(key, item);
    this.#changed();
    return () => {
      if (this.#items.delete(key)) this.#changed();
    };
  }

  /**
   * Work the application declares (`declare(id)`). Declared with the name
   * of the service's periodic work, it is periodic, and its id is that
   * name.
   */
  declare(id: string, detail?: string): () => void {
    const name = String(id);
    if (!name) throw new TypeError("declare needs a non-empty id");
    const item: WorkItem = { kind: "other", id: name };
    if (detail !== undefined) item.detail = String(detail);
    if (this.#periodic.has(name)) item.periodic = true;
    return this.add(item);
  }

  /** The items, in the order they started. */
  items(): WorkItem[] {
    return [...this.#items.values()];
  }

  /** Whether nothing but periodic work is pending. */
  idle(): boolean {
    for (const item of this.#items.values()) if (!item.periodic) return false;
    return true;
  }
}
