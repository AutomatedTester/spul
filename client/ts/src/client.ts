// A deliberately thin client: one protocol call per method, no logic of its
// own. Resolution, settling and assertions all live in the daemon, so every
// language behaves the same.
import { SpulToolError, coded, type Caller } from "./session.ts";
import { request, type Method, type Methods, type ProtocolError, type Response } from "./protocol.ts";

/** A protocol error, with its candidates and valid next calls. */
export class SpulError extends Error {
  readonly code: number;
  readonly kind: ProtocolError["data"]["kind"];
  /** The problem, in words, such as no-browser, when it has a code. */
  readonly errorCode: string | undefined;
  readonly candidates: ProtocolError["data"]["candidates"];
  readonly next: ProtocolError["data"]["next"];

  constructor(error: ProtocolError) {
    super(coded(error.message, error.data.error_code));
    this.name = "SpulError";
    this.code = error.code;
    this.kind = error.data.kind;
    this.errorCode = error.data.error_code;
    this.candidates = error.data.candidates;
    this.next = error.data.next;
  }
}

/** `error`, as if thrown where `site` was. */
function from(site: { stack?: string }, error: Error): Error {
  const frames = site.stack?.split("\n").filter((line) => /^\s+at /.test(line)) ?? [];
  if (frames.length > 0) error.stack = [`${error.name}: ${error.message}`, ...frames].join("\n");
  return error;
}

interface Pending {
  /** Where the call was made. */
  site: { stack?: string };
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

export class SpulClient implements Caller {
  readonly #socket: WebSocket;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;

  private constructor(socket: WebSocket) {
    this.#socket = socket;
    socket.addEventListener("message", (event) => this.#receive(String(event.data)));
    socket.addEventListener("close", () => this.#failAll(new Error("connection to spul closed")));
  }

  /** Opens a connection to a daemon, such as `ws://127.0.0.1:7777`. */
  static connect(url: string): Promise<SpulClient> {
    const socket = new WebSocket(url);
    return new Promise((resolve, reject) => {
      socket.addEventListener("open", () => resolve(new SpulClient(socket)), { once: true });
      socket.addEventListener("error", () => reject(new SpulToolError(`cannot connect to ${url}`, [], "no-daemon")), { once: true });
    });
  }

  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    const id = this.#nextId++;
    // The reply's own stack has nothing of the test that asked.
    const site: Pending["site"] = {};
    Error.captureStackTrace(site, this.call);
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { site, resolve: resolve as (v: unknown) => void, reject });
      this.#socket.send(JSON.stringify(request(id, method, params)));
    });
  }

  close(): void {
    this.#socket.close();
  }

  #receive(text: string): void {
    const reply = JSON.parse(text) as Response;
    if (reply.id === null) {
      this.#failAll("error" in reply ? new SpulError(reply.error) : new Error("reply without id"));
      return;
    }
    const pending = this.#pending.get(reply.id);
    if (!pending) return;
    this.#pending.delete(reply.id);
    if ("error" in reply) pending.reject(from(pending.site, new SpulError(reply.error)));
    else pending.resolve(reply.result);
  }

  #failAll(error: Error): void {
    for (const pending of this.#pending.values()) pending.reject(error);
    this.#pending.clear();
  }
}
