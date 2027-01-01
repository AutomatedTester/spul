// What the probe sees of the service's HTTP traffic. Each request a
// `http` or `https` server receives is work until its response closes, and
// is recorded when received and when answered. The request's `traceparent`
// is kept in an `AsyncLocalStorage` while it is served, and added to every
// call the service makes meanwhile (`http.request`, `http.get`, their
// `https` forms and `fetch`), each of which is work until it is answered.

import { AsyncLocalStorage } from "node:async_hooks";
import { errorMonitor } from "node:events";
import type { IncomingMessage, ServerResponse, ClientRequest } from "node:http";
import type { Work } from "./work.ts";

/** A request's W3C trace context, from its `traceparent` header. */
export interface Trace {
  /** The header, as received: the probe passes it on unchanged. */
  header: string;
  trace_id: string;
  /** The caller's span: the span the service's events belong to. */
  span_id: string;
}

const TRACEPARENT = /^([0-9a-f]{2})-([0-9a-f]{32})-([0-9a-f]{16})-([0-9a-f]{2})(-.*)?$/;

/** Reads a `traceparent` header, or `undefined` when it is not a valid one. */
export function parseTraceparent(value: unknown): Trace | undefined {
  const header = Array.isArray(value) ? value[0] : value;
  if (typeof header !== "string") return undefined;
  const m = TRACEPARENT.exec(header.trim().toLowerCase());
  if (!m) return undefined;
  const [, version, traceId, spanId] = m as unknown as [string, string, string, string];
  if (version === "ff" || (version === "00" && m[5])) return undefined;
  if (/^0+$/.test(traceId) || /^0+$/.test(spanId)) return undefined;
  return { header: header.trim(), trace_id: traceId, span_id: spanId };
}

/** The body of a `request` record (`ServiceBody`). */
export type RequestBody =
  | { kind: "request"; phase: "received"; method: string; path: string }
  | { kind: "request"; phase: "answered"; method: string; path: string; status: number; duration_ms: number };

/** What the instrumentation needs from the rest of the probe. */
export interface HttpProbe {
  work: Work;
  trace: AsyncLocalStorage<Trace | undefined>;
  record(body: RequestBody, trace: Trace | undefined): void;
  /** Milliseconds on the service's clock, for durations. */
  now(): number;
}

/** A request's path as `ServiceBody` takes it: starting with `/`. */
function pathOf(url: string | undefined): string {
  if (!url) return "/";
  if (url.startsWith("/")) return url;
  try {
    const u = new URL(url);
    return `${u.pathname}${u.search}`;
  } catch {
    return `/${url}`;
  }
}

type Emit = (this: unknown, event: string | symbol, ...args: unknown[]) => boolean;

/** Wraps a server class's `emit` so each `request` is served in its trace. */
export function instrumentServer(Server: { prototype: { emit: Emit } }, probe: HttpProbe): void {
  const emit = Server.prototype.emit;
  Server.prototype.emit = function (this: unknown, event: string | symbol, ...args: unknown[]): boolean {
    if (event !== "request") return emit.call(this, event, ...args);
    const req = args[0] as IncomingMessage;
    const res = args[1] as ServerResponse;
    const trace = parseTraceparent(req.headers.traceparent);
    const method = req.method ?? "GET";
    const path = pathOf(req.url);
    const started = probe.now();
    const item: Parameters<Work["add"]>[0] = { kind: "request", id: `${method} ${path}` };
    if (trace) item.trace_id = trace.trace_id;
    const end = probe.work.add(item);
    probe.record({ kind: "request", phase: "received", method, path }, trace);
    res.once("finish", () => {
      const duration = Math.max(0, probe.now() - started);
      // Node.js allows codes up to 999; the record's are HTTP's, 100 to 599.
      const status = Math.min(599, Math.max(100, res.statusCode));
      probe.record({ kind: "request", phase: "answered", method, path, status, duration_ms: duration }, trace);
    });
    res.once("close", end);
    if (trace) {
      // The body's `data` and `end`, and the response's events, come later
      // from the socket: serve their listeners in the trace too.
      inTrace(req, probe, trace);
      inTrace(res, probe, trace);
    }
    return probe.trace.run(trace, () => emit.call(this, event, ...args));
  };
}

/** Runs every listener of `emitter`'s events in `trace`. */
function inTrace(emitter: { emit: Emit }, probe: HttpProbe, trace: Trace): void {
  const emit = emitter.emit;
  emitter.emit = function (this: unknown, ...args: Parameters<Emit>) {
    return probe.trace.run(trace, () => emit.apply(this, args));
  } as Emit;
}

type RequestFn = (...args: unknown[]) => ClientRequest;

/**
 * Wraps a module's `request` and `get`: adds the trace's `traceparent` to
 * each call made while serving a request (unless the call has its own),
 * and makes each call work until it is answered.
 */
export function instrumentClient(mod: { request: RequestFn; get: RequestFn }, scheme: string, probe: HttpProbe): void {
  const request = mod.request;
  const wrap = (req: ClientRequest): ClientRequest => {
    const trace = probe.trace.getStore();
    try {
      if (trace && !req.hasHeader("traceparent")) req.setHeader("traceparent", trace.header);
    } catch {
      // Headers already sent: nothing to add them to.
    }
    const item: Parameters<Work["add"]>[0] = {
      kind: "message",
      id: `${req.method} ${scheme}://${String(req.getHeader("host") ?? req.host)}${req.path}`,
    };
    if (trace) item.trace_id = trace.trace_id;
    const end = probe.work.add(item);
    req.once("response", end);
    req.once("close", end);
    // An agent can fail it before it has a connection to close. The monitor leaves an error that nobody hears uncaught.
    req.on(errorMonitor, () => {
      if (!req.socket) end();
    });
    return req;
  };
  mod.request = function (this: unknown, ...args: unknown[]) {
    return wrap(request.apply(this, args));
  };
  mod.get = function (this: unknown, ...args: unknown[]) {
    const req = wrap(request.apply(this, args));
    req.end();
    return req;
  };
}

/** Wraps `fetch` as `instrumentClient` wraps `request`. */
export function instrumentFetch(g: { fetch?: typeof fetch }, probe: HttpProbe): void {
  const original = g.fetch;
  if (typeof original !== "function") return;
  g.fetch = function (this: unknown, input: string | URL | Request, init?: RequestInit) {
    const trace = probe.trace.getStore();
    let next = init;
    if (trace) {
      const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
      if (!headers.has("traceparent")) {
        headers.set("traceparent", trace.header);
        next = { ...init, headers };
      }
    }
    const method = (init?.method ?? (input instanceof Request ? input.method : "GET")).toUpperCase();
    const url = input instanceof Request ? input.url : String(input);
    const item: Parameters<Work["add"]>[0] = { kind: "message", id: `${method} ${url}` };
    if (trace) item.trace_id = trace.trace_id;
    const end = probe.work.add(item);
    let answer: Promise<Response>;
    try {
      answer = original.call(this, input, next);
    } catch (e) {
      end();
      throw e;
    }
    answer.then(end, end);
    return answer;
  } as typeof fetch;
}
