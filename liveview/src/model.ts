// Timeline data as the live view reads it, and the pure functions that turn
// a run's events into what the view shows: the tree at an event, the frame
// at an event and a one-line summary of each event. Types mirror
// spec/timeline.schema.json and the protocol's Node and TreeDiff.
import type { Stream } from "./vnode.ts";

export type { Stream } from "./vnode.ts";

export const STREAMS: readonly Stream[] = ["action", "tree", "network", "log", "clock", "frame", "service", "span"];

export interface Run {
  id: string;
  started_at: string;
  outcome: "pass" | "fail" | "tool_error" | "running";
  nondeterminism: string[];
  dep_hash?: string;
}

export interface TimelineEvent {
  seq: number;
  t: number;
  stream: Stream;
  run: string;
  cause?: string;
  origin?: Origin;
  body: Record<string, unknown>;
}

/** Where an event happened and which trace it belongs to (timeline Origin). */
export interface Origin {
  process: string;
  trace_id?: string;
  span_id?: string;
  parent_span_id?: string;
}

/** An earlier event behind a divergence (protocol Cause). */
export interface Cause {
  process: string;
  line: string;
  seq?: number;
  baseline_seq?: number;
}

/** A frame near a divergence (protocol FrameRef). */
export interface FrameRef {
  run: string;
  seq: number;
  blob: string;
}

/** The reply of timeline.diverge (protocol DivergeResult), as the live view
 * reads it from <run>/diverge.json. */
export interface DivergeResult {
  run: string;
  baseline: string;
  outcome: "same" | "diverged";
  aligned: number;
  same_inputs: boolean;
  first?: {
    kind: "changed" | "missing" | "extra";
    line: string;
    event?: TimelineEvent;
    counterpart?: TimelineEvent;
    frames: { before?: FrameRef; after?: FrameRef; baseline_before?: FrameRef; baseline_after?: FrameRef };
    /** The process the event happened in. */
    process?: string;
    /** The differing events behind it, from the nearest to the deepest. */
    causes?: Cause[];
  };
  nondeterminism?: { escaped?: string };
  bytes: number;
}

export interface SemanticNode {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: { x: number; y: number; width: number; height: number };
  owner?: string;
  children: SemanticNode[];
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: SemanticNode }
  | { op: "remove"; id: string }
  /** The root itself was replaced, as by a navigation; the only op in its diff. */
  | { op: "root"; node: SemanticNode }
  | { op: "change"; id: string; fields: Partial<Omit<SemanticNode, "id" | "children" | "owner">> };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

export interface Tree {
  version: number;
  root: SemanticNode;
}

export function parseEvents(text: string): TimelineEvent[] {
  return text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => JSON.parse(line) as TimelineEvent);
}

function findNode(node: SemanticNode, id: string): SemanticNode | undefined {
  if (node.id === id) return node;
  for (const child of node.children) {
    const found = findNode(child, id);
    if (found) return found;
  }
  return undefined;
}

function findParent(node: SemanticNode, id: string): SemanticNode | undefined {
  for (const child of node.children) {
    if (child.id === id) return node;
    const found = findParent(child, id);
    if (found) return found;
  }
  return undefined;
}

/** Applies a diff to a tree, returning a new tree. The input is not changed. */
export function applyDiff(tree: Tree, diff: TreeDiff): Tree {
  if (diff.from_version !== tree.version) {
    throw new Error(`tree is at version ${tree.version}, diff is from version ${diff.from_version}`);
  }
  let root = structuredClone(tree.root);
  for (const op of diff.ops) {
    if (op.op === "root") {
      // A new page: its probe numbers versions afresh, so to_version may be
      // lower than from_version.
      root = structuredClone(op.node);
    } else if (op.op === "add") {
      const parent = findNode(root, op.parent);
      if (!parent) throw new Error(`add: no parent node ${op.parent}`);
      parent.children.splice(op.index, 0, structuredClone(op.node));
    } else if (op.op === "remove") {
      const parent = findParent(root, op.id);
      if (!parent) throw new Error(`remove: no node ${op.id}`);
      parent.children = parent.children.filter((c) => c.id !== op.id);
    } else {
      const node = findNode(root, op.id);
      if (!node) throw new Error(`change: no node ${op.id}`);
      Object.assign(node, op.fields);
    }
  }
  return { version: diff.to_version, root };
}

/** The semantic tree as it stood after the given event, or undefined if no
 * tree had been recorded yet. */
export function treeAt(events: readonly TimelineEvent[], seq: number): Tree | undefined {
  let tree: Tree | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "tree") continue;
    if ("root" in event.body) {
      tree = { version: event.body["version"] as number, root: structuredClone(event.body["root"] as SemanticNode) };
    } else if (tree && "diff" in event.body) {
      // A tree body stored as a blob reference cannot be replayed here; it is
      // skipped, and the next snapshot brings the tree back.
      tree = applyDiff(tree, event.body["diff"] as TreeDiff);
    }
  }
  return tree;
}

/** The latest frame recorded at or before the given event. */
export function frameAt(events: readonly TimelineEvent[], seq: number): TimelineEvent | undefined {
  let frame: TimelineEvent | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream === "frame") frame = event;
  }
  return frame;
}

/** Processes that are not services: the client (a browser, or the test
 * itself in a browserless run), and Spul. */
const CLIENT = new Set(["browser", "test", "spul"]);

/** The process an event happened in. Events recorded before they had an
 * origin are the browser's, but for the clock and frames, which are Spul's
 * own records. */
export function processOf(event: TimelineEvent): string {
  return event.origin?.process ?? (event.stream === "clock" || event.stream === "frame" ? "spul" : "browser");
}

/** One process's events, in order. */
export interface Lane {
  process: string;
  events: TimelineEvent[];
}

/** A lane per process, the client's first and then in the order they first
 * did something, with Spul's own last; none for a run with no services,
 * whose one client is all there is. */
export function lanesOf(events: readonly TimelineEvent[]): Lane[] {
  const lanes = new Map<string, Lane>();
  for (const event of events) {
    const process = processOf(event);
    const lane = lanes.get(process);
    if (lane) lane.events.push(event);
    else lanes.set(process, { process, events: [event] });
  }
  if ([...lanes.keys()].every((p) => CLIENT.has(p))) return [];
  const rank = (lane: Lane): number => (lane.process === "spul" ? 2 : CLIENT.has(lane.process) ? 0 : 1);
  return [...lanes.values()].sort((a, b) => rank(a) - rank(b));
}

/** An event of a trace and the spans under it. */
export interface TraceStep {
  event: TimelineEvent;
  under: TraceStep[];
}

/** What a span says of the request it served, in OpenTelemetry's current
 * attribute names or its older ones. */
interface Served {
  path: string | undefined;
  method: string | undefined;
  host: string | undefined;
}

/** The host and path of a URL, or of a bare path. */
function urlParts(url: string): { host: string | undefined; path: string } {
  const [, host, rest] = /^(?:[a-z]+:\/\/([^/?#]*))?([^?#]*)/i.exec(url) ?? [];
  return { host, path: rest || "/" };
}

function servedBy(span: TimelineEvent): Served {
  const attributes = (span.body["attributes"] as Record<string, unknown> | undefined) ?? {};
  const text = (...names: string[]): string | undefined => names.map((n) => attributes[n]).find((v): v is string => typeof v === "string");
  const url = text("url.full", "http.url", "url.path", "http.target");
  const parts = url === undefined ? undefined : urlParts(url);
  return {
    path: parts?.path,
    method: text("http.request.method", "http.method")?.toUpperCase(),
    host: parts?.host ?? text("server.address", "http.host", "net.host.name"),
  };
}

/** Everything the selected event's action led to, in order: the events of
 * its trace, with each span under its parent span, and a span with no parent
 * here under the request that caused it. Spans can arrive in any order, and
 * after the events they describe. Undefined when the event has no trace. */
export function traceAt(events: readonly TimelineEvent[], seq: number): TraceStep[] | undefined {
  const id = events.find((e) => e.seq === seq)?.origin?.trace_id;
  if (id === undefined) return undefined;
  const steps = events.filter((e) => e.origin?.trace_id === id).map((event): TraceStep => ({ event, under: [] }));
  const spans = new Map<string, TraceStep>();
  for (const s of steps) if (s.event.stream === "span" && s.event.origin?.span_id) spans.set(s.event.origin.span_id, s);
  const requests = requestsOf(steps);
  const roots: TraceStep[] = [];
  for (const step of steps) {
    if (step.event.stream !== "span") {
      roots.push(step);
      continue;
    }
    const parent = spans.get(step.event.origin?.parent_span_id ?? "");
    const under = parent && !leadsTo(step, parent, spans) ? parent : requests.get(step);
    (under ? under.under : roots).push(step);
  }
  return roots;
}

/** The request each root span answers: one its parent span sent, from another
 * process, that the span's own attributes name. Calls to the same place go
 * to their spans in the order the spans started. A span that names none has
 * none: every request of an action has the action's span, so a guess would
 * often be wrong. */
function requestsOf(steps: readonly TraceStep[]): Map<TraceStep, TraceStep> {
  const found = new Map<TraceStep, TraceStep>();
  const answered = new Set<TraceStep>();
  const started = (s: TraceStep): bigint => BigInt(String(s.event.body["start_unix_nano"] ?? "0"));
  const spans = steps.filter((s) => s.event.stream === "span").sort((a, b) => (started(a) < started(b) ? -1 : started(a) > started(b) ? 1 : 0));
  const sent = steps.filter((s) => s.event.stream === "network" && s.event.body["phase"] === "request");
  for (const span of spans) {
    const { path, method, host } = servedBy(span.event);
    if (path === undefined) continue;
    const named = sent.filter(
      ({ event }) =>
        span.event.origin?.parent_span_id !== undefined &&
        // The world may know a service's call by its trace alone.
        [undefined, span.event.origin.parent_span_id].includes(event.origin?.span_id) &&
        event.origin?.process !== span.event.origin.process &&
        urlParts(String(event.body["url"] ?? "")).path === path &&
        (method === undefined || String(event.body["method"]).toUpperCase() === method),
    );
    // A service may know itself by another host than its callers do, so the
    // host only chooses between calls that fit.
    const sameHost = named.filter((s) => host !== undefined && urlParts(String(s.event.body["url"])).host === host);
    const fit = sameHost.length > 0 ? sameHost : named;
    const request = fit.find((s) => !answered.has(s)) ?? fit.at(-1);
    if (!request) continue;
    answered.add(request);
    found.set(span, request);
  }
  return found;
}

/** Whether `from` is `to` or above it, so putting `from` under `to` would
 * make a loop: exported spans are another program's data. */
function leadsTo(from: TraceStep, to: TraceStep, spans: Map<string, TraceStep>): boolean {
  const seen = new Set<TraceStep>();
  for (let at: TraceStep | undefined = to; at && !seen.has(at); at = spans.get(at.event.origin?.parent_span_id ?? "")) {
    if (at === from) return true;
    seen.add(at);
  }
  return false;
}

interface LocatorLike {
  role?: string;
  name?: string;
  contains?: string;
  handle?: string;
  within?: LocatorLike;
}

function named({ name, contains }: LocatorLike): string {
  if (contains !== undefined) return ` containing "${contains}"`;
  return name === undefined ? "" : ` "${name}"`;
}

export function describeLocator(locator: LocatorLike): string {
  const self = locator.handle !== undefined ? `handle "${locator.handle}"` : `${locator.role}${named(locator)}`;
  return locator.within ? `${self} in ${describeLocator(locator.within)}` : self;
}

function describeExpect(expect: Record<string, unknown>): string {
  return Object.entries(expect)
    .map(([key, value]) => {
      if (key === "visible") return value ? "visible" : "hidden";
      if (key === "enabled") return value ? "enabled" : "disabled";
      return typeof value === "boolean" ? `${value ? "" : "not "}${key}` : `${key} ${JSON.stringify(value)}`;
    })
    .join(", ");
}

/** The snapshot a run's browser state was restored from before the app
 * opened: Spul's snapshot.restored record (timeline SnapshotRestoredBody). */
export interface StartingSnapshot {
  /** The record's seq. */
  seq: number;
  name: string;
  id: string;
  /** The blob holding the snapshot's browser state. */
  state: string;
  bytes: number;
}

const isRestore = (e: TimelineEvent): boolean => e.stream === "action" && e.body["source"] === "spul" && e.body["event"] === "snapshot.restored";

/** The snapshot the run started from, if it was restored before any of the
 * test's own actions. */
export function startingSnapshot(events: readonly TimelineEvent[]): StartingSnapshot | undefined {
  for (const event of events) {
    if (isRestore(event)) {
      const b = event.body;
      return { seq: event.seq, name: String(b["name"]), id: String(b["id"]), state: String(b["state"]), bytes: Number(b["bytes"]) };
    }
    // The test's first action means the app has opened without one.
    if (event.stream === "action" && event.body["source"] !== "spul") return undefined;
  }
  return undefined;
}

function summarizeAction(body: Record<string, unknown>): string {
  if (body["source"] === "spul") {
    return body["event"] === "snapshot.restored"
      ? `restored snapshot ${String(body["name"])} (${String(body["bytes"])} bytes)`
      : body["event"] === "http.sent"
        ? `send ${String(body["method"])} ${String(body["path"])} to ${String(body["service"])}`
        : `spul: ${String(body["event"])}`;
  }
  if (body["source"] === "bidi") return summarizeBidi(body);
  if (body["source"] === "webdriver") return summarizeWebDriver(body);
  if (body["source"] === "cypress") return summarizeCypress(body);
  const intent = String(body["intent"]);
  const locator = body["locator"] ? describeLocator(body["locator"] as LocatorLike) : "";
  let what: string;
  if (intent === "open") what = `open ${String(body["url"])}`;
  else if (intent === "type") what = `type ${JSON.stringify(body["text"])} into ${locator}`;
  else if (intent === "press") what = `press ${String(body["key"])}${locator ? ` on ${locator}` : ""}`;
  else if (intent === "upload") what = `upload ${(body["files"] as { path: string }[]).map((f) => f.path).join(", ")} to ${locator}`;
  else if (intent === "drag") what = `drag ${locator} to ${describeLocator((body["to"] as { locator: LocatorLike }).locator)}`;
  else if (intent === "choose") what = `choose ${JSON.stringify(body["text"])} in ${locator}`;
  else if (intent === "assert") what = `assert ${locator}${locator && " "}${describeExpect((body["expect"] as Record<string, unknown>) ?? {})}`;
  else what = `${intent} ${locator}${how(body)}`;
  const outcome = body["outcome"] === undefined ? "" : `: ${String(body["outcome"])}`;
  const detail = body["detail"] === undefined ? "" : `: ${String(body["detail"])}`;
  return `${what}${answering(body["answers"])}${outcome}${detail}`;
}

/** A command that a suite Spul records as it is sent over WebDriver BiDi, or
 * the browser's answer to one. */
function summarizeBidi(body: Record<string, unknown>): string {
  if (body["reply_to"] !== undefined) {
    const command = `command ${String(body["reply_to"])}`;
    return body["ok"] === true ? `browser answered ${command}` : `${command} failed: ${String(body["error"])}: ${String(body["message"])}`;
  }
  const params = (body["params"] ?? {}) as { url?: unknown; locator?: { type: string; value: unknown } };
  const command = String(body["command"]);
  if (params.locator) {
    const { type, value } = params.locator;
    return `${command} ${type} ${typeof value === "string" ? value : JSON.stringify(value)}`;
  }
  return typeof params.url === "string" ? `${command} ${params.url}` : command;
}

/** The same for a request over classic WebDriver. The ids in its path say
 * nothing to a reader. */
function summarizeWebDriver(body: Record<string, unknown>): string {
  if (body["reply_to"] !== undefined) {
    const request = `request ${String(body["reply_to"])}`;
    return body["status"] === 200 ? `browser answered ${request}` : `${request} failed: ${String(body["status"])}`;
  }
  const path = String(body["path"])
    .replace(/^\/session\/[^/]+\//, "")
    .replace(/^\/session\/[^/]+$/, "/session/…")
    .replace(/^(element|shadow)\/[^/]{8,}/, "$1/…");
  const sent = (body["body"] ?? {}) as { url?: unknown; using?: unknown; value?: unknown; text?: unknown };
  let what = "";
  if (typeof sent.using === "string") what = ` ${sent.using} ${String(sent.value)}`;
  else if (typeof sent.url === "string") what = ` ${sent.url}`;
  else if (typeof sent.text === "string") what = ` ${JSON.stringify(sent.text)}`;
  return `${String(body["method"])} ${path}${what}`;
}

/** A command of a Cypress suite, as the suite writes it, or how it ended. */
function summarizeCypress(body: Record<string, unknown>): string {
  if (body["command"] === undefined && body["reply_to"] === undefined) return `test failed: ${String(body["error"])}`;
  if (body["reply_to"] !== undefined) {
    const command = `command ${String(body["reply_to"])}`;
    return body["ok"] === true ? `Cypress finished ${command}` : `${command} failed: ${String(body["error"])}`;
  }
  const args = Array.isArray(body["args"]) ? body["args"].map((arg) => JSON.stringify(arg)).join(", ") : "";
  const test = typeof body["test"] === "string" ? ` in ${body["test"]}` : "";
  return `cy.${String(body["command"])}(${args})${test}`;
}

/** How a tap was more than one press of the left button. */
function how(body: Record<string, unknown>): string {
  const twice = body["times"] === 2 ? " twice" : "";
  const button = body["button"] === undefined ? "" : ` with the ${String(body["button"])} button`;
  const holding = Array.isArray(body["holding"]) ? ` holding ${body["holding"].join("+")}` : "";
  return twice + button + holding;
}

/** What the person answers the browser's own dialogs, as their buttons say it. */
function answering(answers: unknown): string {
  if (!Array.isArray(answers)) return "";
  return ` answering ${answers.map((a) => (a === true ? "OK" : a === false ? "Cancel" : JSON.stringify(a))).join(", ")}`;
}

function countOps(diff: TreeDiff): string {
  const counts = new Map<string, number>();
  for (const op of diff.ops) counts.set(op.op, (counts.get(op.op) ?? 0) + 1);
  return [...counts].map(([op, n]) => `${n} ${op}`).join(", ") || "no changes";
}

/** One line describing an event, for the event list. */
export function summary(event: TimelineEvent): string {
  const b = event.body;
  if (typeof b["blob"] === "string") {
    return `${event.stream === "frame" ? "frame" : "stored body"} ${String(b["media_type"] ?? "")}`.trim();
  }
  switch (event.stream) {
    case "action":
      return summarizeAction(b);
    case "network":
      return summarizeNetwork(b);
    case "log":
      return `${String(b["level"])} from ${String(b["source"])}: ${String(b["text"])}`;
    case "tree":
      if ("root" in b) return `snapshot, version ${String(b["version"])}`;
      return `diff to version ${(b["diff"] as TreeDiff).to_version}: ${countOps(b["diff"] as TreeDiff)}`;
    case "frame":
      return `frame ${String(b["media_type"] ?? "")}`.trim();
    case "clock":
      return summarizeClock(b);
    case "service":
      return summarizeService(b);
    case "span":
      return `span ${String(b["name"])} (${spanMs(b)} ms)${(b["status"] as { code?: string } | undefined)?.code === "error" ? " failed" : ""}`;
  }
}

/** A span's length by its service's own clock, in milliseconds. */
function spanMs(b: Record<string, unknown>): number {
  return Number(BigInt(String(b["end_unix_nano"])) - BigInt(String(b["start_unix_nano"]))) / 1_000_000;
}

function summarizeService(b: Record<string, unknown>): string {
  switch (b["kind"]) {
    case "query":
      return `query ${String(b["statement"])}: ${String(b["rows"])} ${b["rows"] === 1 ? "row" : "rows"}`;
    case "job":
      return `job ${String(b["job"])} ${String(b["phase"])}${b["error"] === undefined ? "" : `: ${String(b["error"])}`}`;
    default:
      return `${String(b["method"])} ${String(b["path"])} ${String(b["phase"])}${b["status"] === undefined ? "" : ` ${String(b["status"])}`}`;
  }
}

function summarizeNetwork(b: Record<string, unknown>): string {
  const what = `${String(b["method"])} ${String(b["url"])}`;
  switch (b["phase"]) {
    case "request":
      return `${what} sent`;
    case "error":
      return `${what} failed: ${String(b["error"])}`;
    case "refused":
      return `${what} refused: no fixture, tape or pass-through answers it`;
    default: {
      const by = b["answered_by"] as AnsweredBy | undefined;
      return `${what} ${String(b["status"])}${b["duration_ms"] === undefined ? "" : ` (${String(b["duration_ms"])} ms)`}${by ? ` from ${describeAnswer(by)}` : answeredByFault(b) ? " from a fault" : ""}`;
    }
  }
}

/** What answered a request in a gated world (timeline AnsweredBy). */
export type AnsweredBy =
  | { kind: "fixture"; name: string }
  | { kind: "tape"; tape: string; entry: number }
  | { kind: "pass_through"; host: string };

/** Whether one of the world's faults gave this response: it names no
 * answered_by, as no fixture, tape or host did. */
function answeredByFault(b: Record<string, unknown>): boolean {
  const faults = (b["faults"] ?? []) as { kind: string }[];
  return b["phase"] === "response" && faults.some((f) => f.kind === "answer");
}

export function describeAnswer(by: AnsweredBy): string {
  switch (by.kind) {
    case "fixture":
      return `fixture ${by.name}`;
    case "tape":
      return `tape ${by.tape}, entry ${by.entry}`;
    case "pass_through":
      return `pass-through ${by.host}`;
  }
}

/** One request as it stood at an event: its latest step at or before it. */
export interface Exchange {
  /** The request's id on the network stream. */
  request: string;
  /** The seq of the request's first step, which names it in the log. */
  seq: number;
  method: string;
  url: string;
  phase: "request" | "response" | "error" | "refused";
  status?: number;
  duration_ms?: number;
  error?: string;
  answeredBy?: AnsweredBy;
  /** One of the world's faults answered it. */
  byFault?: boolean;
  periodic: boolean;
  /** The service that sent it; absent when the client did. */
  sentBy?: string;
}

/** The requests seen up to and including the given event, in the order they
 * were first seen, each at its latest step by then. */
export function exchangesAt(events: readonly TimelineEvent[], seq: number): Exchange[] {
  const byId = new Map<string, Exchange>();
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "network") continue;
    const b = event.body;
    const id = String(b["request"]);
    const step: Exchange = {
      request: id,
      seq: byId.get(id)?.seq ?? event.seq,
      method: String(b["method"]),
      url: String(b["url"]),
      phase: (b["phase"] as Exchange["phase"] | undefined) ?? "response",
      periodic: b["periodic"] === true || byId.get(id)?.periodic === true,
    };
    if (event.origin && !CLIENT.has(event.origin.process)) step.sentBy = event.origin.process;
    if (typeof b["status"] === "number") step.status = b["status"];
    if (typeof b["duration_ms"] === "number") step.duration_ms = b["duration_ms"];
    if (typeof b["error"] === "string") step.error = b["error"];
    if (b["answered_by"] !== undefined) step.answeredBy = b["answered_by"] as AnsweredBy;
    if (answeredByFault(b)) step.byFault = true;
    // Map.set on an existing key keeps its first-seen position.
    byId.set(id, step);
  }
  return [...byId.values()];
}

export interface Escape {
  seq: number;
  api: string;
  detail?: string;
}

/** The run clock as it stood at an event. */
export interface ClockAt {
  mode: "virtual" | "real";
  /** The wall time the clock started at. */
  start: string;
  seed?: number;
  /** Virtual runs: nanoseconds on the run clock, as of the last advance. */
  position?: number;
  /** Virtual runs: the wall time the app saw at that position. */
  wall?: string;
  /** Timers and time sources that escaped the clock by then. */
  escaped: Escape[];
}

/** The clock at the given event, or undefined before the run's clock starts. */
export function clockAt(events: readonly TimelineEvent[], seq: number): ClockAt | undefined {
  let clock: ClockAt | undefined;
  for (const event of events) {
    if (event.seq > seq) break;
    if (event.stream !== "clock") continue;
    const b = event.body;
    if (b["kind"] === "start") {
      clock = { mode: b["mode"] === "virtual" ? "virtual" : "real", start: String(b["wall"]), escaped: [] };
      if (typeof b["seed"] === "number") clock.seed = b["seed"];
    } else if (clock && b["kind"] === "advance") {
      clock.position = Number(b["to"]);
    } else if (clock && b["kind"] === "escaped") {
      const escape: Escape = { seq: event.seq, api: String(b["api"]) };
      if (typeof b["detail"] === "string") escape.detail = b["detail"];
      clock.escaped.push(escape);
    }
  }
  if (clock?.mode === "virtual") {
    // The virtual clock moves only on advance, so it starts at 0.
    clock.position ??= 0;
    clock.wall = new Date(Date.parse(clock.start) + clock.position / 1_000_000).toISOString();
  }
  return clock;
}

function summarizeClock(b: Record<string, unknown>): string {
  switch (b["kind"]) {
    case "start":
      return b["mode"] === "real"
        ? "wall-clock"
        : `virtual clock from ${String(b["wall"])}${b["seed"] === undefined ? "" : `, seed ${String(b["seed"])}`}`;
    case "advance":
      return `advance ${(Number(b["to"]) - Number(b["from"])) / 1_000_000} ms, ${String(b["fired"])} timers fired`;
    case "escaped":
      return `escaped the clock: ${String(b["api"])}`;
    default:
      return "clock";
  }
}

/** Run-clock nanoseconds as milliseconds since the run started. */
export function formatTime(t: number): string {
  return `${(t / 1_000_000).toFixed(1)} ms`;
}
