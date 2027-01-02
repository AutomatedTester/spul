// Spul protocol types, mirroring spec/protocol.schema.json.
// The schema is the source of truth; test/spec.test.ts keeps the two in step.

export const METHODS = [
  "session.new",
  "session.end",
  "app.open",
  "act.perform",
  "tree.get",
  "assert.state",
  "assert.history",
  "timeline.query",
  "build.run",
  "test.run",
  "clock.advance",
  "clock.now",
  "snapshot.save",
  "snapshot.restore",
  "snapshot.report",
  "timeline.diverge",
  "contract.check",
  "handle.read",
  "session.fork",
  "session.promote",
  "graph.gaps",
  "app.lifecycle",
  "http.send",
  "component.mount",
  "request.list",
] as const;

export type Method = (typeof METHODS)[number];

/** The MCP tool that serves a method: its name with each . read as _. See spec/agents.md. */
export function mcpToolName(method: Method): string {
  return method.replaceAll(".", "_");
}

/** The method an MCP tool serves, if any. */
export function methodOfMcpTool(tool: string): Method | undefined {
  return METHODS.find((m) => mcpToolName(m) === tool);
}

/** The CLI command for a method, after spul: its name split at the dot. */
export function cliCommand(method: Method): [string, string] {
  const [noun, verb] = method.split(".") as [string, string];
  return [noun, verb];
}

/** Methods whose replies can grow: they take max_bytes and report bytes and handles. */
export const BOUNDED_METHODS = [
  "act.perform",
  "http.send",
  "tree.get",
  "timeline.query",
  "timeline.diverge",
  "contract.check",
  "build.run",
  "test.run",
  "handle.read",
  "graph.gaps",
  "request.list",
] as const satisfies readonly Method[];

/** What a session may do beyond driving its app in its world. See spec/agents.md. */
export const CAPABILITIES = ["pass_through", "record", "real_clock", "promote", "fork"] as const;

export type Capability = (typeof CAPABILITIES)[number];

export type Outcome = "pass" | "fail" | "tool_error";

export type ErrorKind =
  | "parse_error"
  | "invalid_request"
  | "method_not_found"
  | "invalid_params"
  | "not_found"
  | "ambiguous"
  | "not_actionable"
  | "not_idle"
  | "not_implemented"
  | "tool_error"
  | "capability_denied";

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Find an element by meaning: a role and its accessible name, or a part of
 * that (contains), or a declared test handle.
 * When several elements match and exactly one of them is not hidden, it is
 * that one; otherwise several matches are ambiguous. */
export type Locator =
  | { role: string; name?: string; contains?: never; within?: Locator }
  | { role: string; contains: string; name?: never; within?: Locator }
  | { handle: string; within?: Locator };

export interface Node {
  id: string;
  role: string;
  name: string;
  value?: string;
  states: string[];
  actions: string[];
  bounds: Bounds;
  /** Which layer drew this subtree; absent means its parent's. */
  owner?: Owner;
  children: Node[];
}

/** Which layer drew a subtree. See spec/platforms.md. */
export const OWNERS = ["page", "app", "web_view", "system", "host"] as const;

export type Owner = (typeof OWNERS)[number];

export const PLATFORM_NAMES = ["web", "android", "ios"] as const;

export type PlatformName = (typeof PLATFORM_NAMES)[number];

/** A device's form; on web it follows the viewport's width. */
export const FORMS = ["desktop", "tablet", "phone"] as const;

export type Form = (typeof FORMS)[number];

/** Where a session's app runs, as a fact; absent means web. version is the
 * browser's for web and the operating system's otherwise. See spec/platforms.md. */
export type Platform =
  | { name: "web"; browser?: string; version?: string; form?: Form }
  | { name: "android" | "ios"; version?: string; form?: Form };

/** Something the platform does to the app. See spec/platforms.md. */
export const LIFECYCLE_EVENTS = ["background", "foreground", "terminate", "open_link", "push", "install_over", "back", "forward", "reload", "close_tab", "offline", "online"] as const;

export type Lifecycle = (typeof LIFECYCLE_EVENTS)[number];

/** app.lifecycle: url goes with open_link and payload with push, and only there. */
export type AppLifecycleParams =
  | { session: string; event: "open_link"; url: string }
  | { session: string; event: "push"; payload: Record<string, unknown> }
  | { session: string; event: Exclude<Lifecycle, "open_link" | "push"> };

export interface AppLifecycleResult {
  version: number;
  seq: number;
}

/** Spul's record, on the action stream, of a lifecycle event it sent the app. */
export interface LifecycleBody {
  source: "spul";
  event: "lifecycle";
  kind: Lifecycle;
  url?: string;
  payload?: Record<string, unknown>;
}

export type TreeOp =
  | { op: "add"; parent: string; index: number; node: Node }
  | { op: "remove"; id: string }
  /** The root itself was replaced, as by a navigation; the only op in its diff. */
  | { op: "root"; node: Node }
  | { op: "change"; id: string; fields: Partial<Omit<Node, "id" | "children" | "owner">> };

export interface TreeDiff {
  from_version: number;
  to_version: number;
  ops: TreeOp[];
}

/** The BiDi channel the in-page probe sends ProbeMessages on. See spec/probe.md. */
export const PROBE_CHANNEL = "spul.probe";

/** The property of globalThis that holds the probe hook. */
export const PROBE_GLOBAL = "__spulProbe";

/**
 * Busy reasons with a fixed meaning: a fresh page before its load event,
 * unhandled input, a timer due at or before the clock's position, the
 * virtual clock's move (one per `clock.advance`), a lifecycle event, and a
 * server's markup that no framework has made live yet.
 */
export const BUSY_REASONS = ["load", "input", "timer", "clock", "lifecycle", "hydration"] as const;

export type ProbeBusyReason = (typeof BUSY_REASONS)[number];

/** Sent by the in-page probe to the daemon on PROBE_CHANNEL. */
export type ProbeMessage =
  | { type: "tree.diff"; diff: TreeDiff }
  | { type: "idle"; version: number; soon_due_ms?: number }
  | { type: "busy"; reasons: string[]; soon_due_ms?: number }
  | { type: "version"; version: number }
  | { type: "log"; level: "debug" | "info" | "warn" | "error"; text: string }
  /** A timer or time source the clock probe could not take over. */
  | { type: "clock.escaped"; api: string; detail?: string }
  /** Markup this framework will hydrate, where the probe cannot tell when it has. */
  | { type: "hydration.unknown"; framework: string; detail?: string };

/** Sent by the daemon to the in-page probe through globalThis.__spulProbe.call. */
export type ProbeCommand =
  | { type: "snapshot" }
  | { type: "hitTest"; x: number; y: number }
  /** How to scroll this node into view if a panel, not the page, cuts it off. */
  | { type: "wheel"; node: string; bounds?: Bounds }
  /** Gets the <select> of the option of this node id ready for the keys that choose it. Null if there is none, or it is disabled or hidden. */
  | { type: "choose"; node: string }
  /** Ends the last choose, and closes the list. Says whether the option was chosen. */
  | { type: "chosen" }
  /** How to type this text into this field, which has the focus, if the browser gives it parts of its own, as a date input has. locale: the browser's own language, which orders them. */
  | { type: "fill"; node: string; text: string; locale?: string }
  /** Ends the last fill. Says whether the field took the text. */
  | { type: "filled" }
  /** The mouse button is held down for a drag: marks an input, and is no work. */
  | { type: "drag.held" }
  /** The button is released: marks an input, and waits for a drag of the browser's own to end. */
  | { type: "drag.released" }
  /** Whether that drag ended. */
  | { type: "drag.ended" }
  | { type: "register"; work: string; periodic: boolean }
  /** Marks what the page may not have been told of: an input, such as a hover
   * (the default), or a step in the tab's history. */
  | { type: "mark"; reason?: "input" | "lifecycle" }
  /** Moves the page's virtual clock to to_ms (a Date.now value), running what falls due. */
  | { type: "clock.advance"; to_ms: number }
  /** Puts the clock of a page that began too early at to_ms. Its timers have as long to go as before. */
  | { type: "clock.set"; to_ms: number }
  | { type: "clock.now" }
  /** The navigation to url ended and brought no new page: stop waiting for one. */
  | { type: "navigation.ended"; url: string; download?: boolean }
  /** The daemon knows of the tab that the page has opened: stop waiting for it. */
  | { type: "tab.opened" }
  /** The document asked for code that its HTML did not name; called: with import(), as far as the browser can tell. */
  | { type: "import.started"; url: string; called: boolean }
  /** That request is over; loaded: it brought the code. */
  | { type: "import.ended"; url: string; loaded: boolean }
  /** What becomes of a fetch, an XMLHttpRequest or a script element that runs as soon as it comes, of the document's: replies once it has taken the answer, or given up. */
  | { type: "answer.taken"; method: string; url: string };

/** The reply to a snapshot command. */
export interface ProbeSnapshot {
  version: number;
  root: Node;
  /** The frames in this document's tree, in document order; absent if there are none. */
  frames?: ProbeFrame[];
}

/** Where a frame shows its page: a point x, y of the frame's viewport is at left + x * scale, top + y * scale of its parent's. */
export interface ProbeFrame {
  /** The id of the frame's own node in its parent's tree. */
  node: string;
  left: number;
  top: number;
  scale: number;
}

/** The reply to a hitTest command: the node id at the point, or null. */
export type ProbeHitTest = string | null;

/** The reply to a wheel command: turn the wheel at x and y, viewport CSS pixels, by dx and dy, CSS pixels to the right and down. */
export interface ProbeWheel {
  x: number;
  y: number;
  dx: number;
  dy: number;
}

/** The reply to a choose command: what chooses the option. */
export interface ProbeChoice {
  /** The keys to press and release one after the other, each as WebDriver writes it. */
  keys: string[];
  /** How many inputs the probe marks as they are pressed: each key that the page hears, and the choice. */
  marks: number;
}

/** The reply to a fill command. Without keys, nothing was done. */
export interface ProbeFilling {
  /** The keys to press and release one after the other, each as WebDriver writes it. */
  keys?: string[];
  /** How a text for the field is written, as this one is not. Without it and keys, no keys can set it: none do, or it does not have the focus. */
  takes?: string;
}

/** The clock probe's reply to clock.advance and clock.now. Times are Date.now values. */
export interface ProbeClockState {
  now_ms: number;
  /** Timers and animation frames this command ran (0 for clock.now). */
  fired: number;
  pending: number;
  /** When the earliest pending timer is due, or null. */
  next_due_ms: number | null;
}

/** What the clock probe starts from in a new document, written into its preload function. */
export interface ProbeClockConfig {
  now_ms: number;
  seed: number;
  /** The world's clock.soon_ms. */
  soon_ms?: number;
}

/** The reply each command type gets. */
export interface ProbeReplies {
  snapshot: ProbeSnapshot;
  hitTest: ProbeHitTest;
  /** Null if no panel cuts the node off, or none can be reached. */
  wheel: ProbeWheel | null;
  choose: ProbeChoice | null;
  chosen: boolean;
  /** Null for a field that takes a text as it is. */
  fill: ProbeFilling | null;
  filled: boolean;
  "drag.held": null;
  "drag.released": null;
  "drag.ended": boolean;
  register: null;
  mark: null;
  "navigation.ended": null;
  "tab.opened": null;
  "import.started": null;
  "import.ended": null;
  "answer.taken": boolean | null;
  "clock.advance": ProbeClockState;
  "clock.set": ProbeClockState;
  "clock.now": ProbeClockState;
}

/** globalThis.__spulProbe: shared by every probe in a page. */
export interface ProbeHook {
  /** By command type. A handler answers with ProbeReplies[type], or a promise of it. */
  handlers: {
    [T in ProbeCommand["type"]]?: (
      command: Extract<ProbeCommand, { type: T }>,
    ) => ProbeReplies[T] | Promise<ProbeReplies[T]>;
  };
  /** Runs the handler for command.type, and throws when there is none. */
  call(command: ProbeCommand): unknown;
  /** The latest tree version, while the tree probe is installed. */
  version?: number;
  /** The windows of the last snapshot's `frames`, in the same order. */
  frames?: (Window | null)[];
}

export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame" | "service" | "span";

/**
 * Where an event happened and which trace it belongs to: browser, spul or
 * service:<name>, and W3C Trace Context ids in lowercase hex. Divergence
 * compares process and leaves the ids out.
 */
export interface Origin {
  process: string;
  trace_id?: string;
  /** Requires trace_id. */
  span_id?: string;
  /** Requires span_id. */
  parent_span_id?: string;
}

export interface Event {
  seq: number;
  t: number;
  stream: Stream;
  run: string;
  cause?: string;
  origin?: Origin;
  body: Record<string, unknown>;
}

/** The trace ids of one user action. */
export interface TraceContext {
  trace_id: string;
  span_id: string;
}

/**
 * The trace ids of the action cause in a world seeded with seed: the first
 * 32 and 16 hex digits of the SHA-256 of spul.trace.v1, the seed and the
 * cause, and of spul.span.v1, the seed and the cause, joined by newlines.
 * See spec/services.md.
 */
export async function traceContext(seed: number, cause: string): Promise<TraceContext> {
  const hex = async (tag: string, length: number): Promise<string> => {
    const text = [tag, String(seed), cause].join("\n");
    const digest = await globalThis.crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
    return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("").slice(0, length);
  };
  return { trace_id: await hex("spul.trace.v1", 32), span_id: await hex("spul.span.v1", 16) };
}

/** The traceparent header the world adds to an action's requests. */
export function traceparent(context: TraceContext): string {
  return `00-${context.trace_id}-${context.span_id}-01`;
}

/**
 * The body of an event on the service stream: one thing a service did, as
 * its probe records it. status is present exactly when a request was
 * answered, error exactly when a job failed.
 */
export type ServiceBody =
  | { kind: "request"; phase: "received"; method: string; path: string; status?: never; duration_ms?: number }
  | { kind: "request"; phase: "answered"; method: string; path: string; status: number; duration_ms?: number }
  | { kind: "query"; database: string; statement: string; rows: number; result?: string; duration_ms?: number }
  | { kind: "job"; phase: "queued"; queue: string; job: string; id: string; error?: never; due_ms?: number }
  | { kind: "job"; phase: "started" | "finished" | "cancelled"; queue: string; job: string; id: string; error?: never; due_ms?: never }
  | { kind: "job"; phase: "failed"; queue: string; job: string; id: string; error: string; due_ms?: never };

/**
 * The variables Spul sets in a service that carries a probe: the daemon's
 * WebSocket URL for service probes, the token that admits this one, and the
 * service's name. See spec/probe.md.
 */
export const SERVICE_PROBE_ENV = ["SPUL_PROBE_URL", "SPUL_PROBE_TOKEN", "SPUL_SERVICE"] as const;

/** One piece of a service's pending work. */
export interface ServiceWork {
  kind: "request" | "job" | "timer" | "message" | "other";
  id: string;
  detail?: string;
  /** Declared periodic work, which settling never waits for. */
  periodic?: boolean;
  /** A job that waits to run, here or in another process of the service, or a message that queues jobs which have no id yet and is named after the queue. */
  queued?: boolean;
  trace_id?: string;
}

/** Sent by a service probe to the daemon, one per WebSocket text frame. The first is hello. */
export type ServiceProbeMessage =
  | { type: "hello"; protocol: 1; service: string; runtime_version: string; pid: number; token: string; probe: string }
  /** Idle when items has nothing but periodic work. */
  | { type: "work"; items: ServiceWork[]; next_due_ms: number | null }
  | { type: "escaped"; api: string; detail?: string }
  | { type: "blocked"; host: string; port: number }
  | { type: "log"; level: "debug" | "info" | "warn" | "error"; text: string }
  | { type: "record"; origin: Origin; body: ServiceBody }
  /** The answer to the command with the same id. */
  | { type: "reply"; id: number; result: unknown; error?: never }
  | { type: "reply"; id: number; error: string; result?: never };

/**
 * Sent by the daemon to a service probe. welcome answers hello; the others
 * are answered by a reply with their id (a ProbeClockState for both clock
 * commands).
 */
export type ServiceProbeCommand =
  | { type: "welcome"; session: string; clock: "virtual" | "real"; now_ms: number; seed: number; periodic: { name: string; every_ms: number }[] }
  | { type: "clock.advance"; id: number; to_ms: number }
  | { type: "clock.now"; id: number };

export type FaultKind = "latency" | "drop" | "reorder" | "partition" | "answer";

/** A declared fault, by its kind and its index in the test's faults list. */
export interface FaultRef {
  kind: FaultKind;
  index: number;
}

/** What answered a request in a gated world. */
export type AnsweredBy =
  | { kind: "fixture"; name: string }
  | { kind: "tape"; tape: string; entry: number }
  | { kind: "pass_through"; host: string };

/** The body of an event on the network stream: one step of one request. */
export interface NetworkBody {
  phase: "request" | "response" | "error" | "refused";
  /** The request's id, the same on each of its steps. */
  request: string;
  method: string;
  url: string;
  redirect_count?: number;
  /** Required for a response. */
  status?: number;
  mime_type?: string;
  from_cache?: boolean;
  /** Required for an error. */
  error?: string;
  duration_ms?: number;
  /** Never on a refused request. */
  answered_by?: AnsweredBy;
  periodic?: boolean;
  /** The declared faults the world applied, in list order. */
  faults?: FaultRef[];
  /** The first way the request differs from the taped one that answered
   * it. Only on the last step of a request a tape answered. */
  differs?: string;
  request_body?: string;
  response_body?: string;
}

/** The body of an event on the clock stream. from and to are nanoseconds on the run clock. */
export type ClockBody =
  | { kind: "start"; mode: "virtual" | "real"; wall: string; seed?: number }
  | { kind: "advance"; from: number; to: number; reason: "duration" | "next_timer" | "settle"; fired: number }
  | { kind: "escaped"; api: string; detail?: string };

/** Spul's record, on the action stream, that a run's browser state was
 * restored from a snapshot before the app opened. state is the blob holding
 * the SnapshotState (not blob: a body with a blob field is a BlobRef). */
export interface SnapshotRestoredBody {
  source: "spul";
  event: "snapshot.restored";
  name: string;
  id: string;
  state: string;
  bytes: number;
  /** The names of the databases the session started with from it. */
  databases?: string[];
}

/** A run's record. test and commit let divergence find the accepted baseline. */
export interface Run {
  id: string;
  started_at: string;
  outcome: Outcome | "running";
  nondeterminism: string[];
  dep_hash?: string;
  /** The test this run checked, as RunResult item names give it. */
  test?: string;
  /** The full git commit the run was built from. */
  commit?: string;
  /**
   * The full git commit checked out when the run started, where tracked files
   * differed from it. Never beside commit.
   */
  changed_from?: string;
  /** What drove the run's app; absent means browser. */
  client?: SessionClient;
  /** Where the run's app ran; absent means web. */
  platform?: Platform;
}

/** A frame event of a run, fetchable from the blob store by its hash. */
export interface FrameRef {
  run: string;
  seq: number;
  blob: string;
  /** Reads the image through handle.read, where the daemon gives one. */
  handle?: string;
}

/**
 * One link in a divergence's chain of causes: an earlier event in the same
 * trace that differs. At least one of seq (this run's) and baseline_seq.
 */
export type Cause = { process: string; line: string } & (
  | { seq: number; baseline_seq?: number }
  | { seq?: number; baseline_seq: number }
);

/**
 * The first difference: event is this run's, counterpart the baseline's.
 * process is where it happened, causes the earlier differing events in its
 * trace, nearest first.
 */
export type Divergence = {
  line: string;
  /** The value that differs, in this run and in the baseline. */
  now?: string;
  was?: string;
  process?: string;
  causes?: Cause[];
  frames: { before?: FrameRef; after?: FrameRef; baseline_before?: FrameRef; baseline_after?: FrameRef };
} & (
  | { kind: "changed"; event: Event; counterpart: Event }
  | { kind: "missing"; counterpart: Event; event?: never }
  | { kind: "extra"; event: Event; counterpart?: never }
);

/** The reply to timeline.diverge. first is present exactly when the outcome is diverged. */
export type DivergeResult = {
  run: string;
  baseline: string;
  aligned: number;
  same_inputs: boolean;
  bytes: number;
  handles?: string[];
} & (
  | { outcome: "same"; first?: never; nondeterminism?: never }
  | { outcome: "diverged"; first: Divergence; nondeterminism?: { escaped?: string } }
);

/** Which events a history assertion counts: those on stream matching every
 * field given. url and path take * as a wildcard. A network request counts
 * once, at its first step, and each hop of a redirect is one of its own. */
export interface EventMatcher {
  stream: Stream;
  locator?: Locator;
  method?: string;
  url?: string;
  /** The event's origin process, such as service:pricing. */
  process?: string;
  kind?: "request" | "query" | "job";
  phase?: "received" | "answered" | "queued" | "started" | "finished" | "failed" | "cancelled";
  path?: string;
  job?: string;
  database?: string;
}

/** What drives a session's app: a browser, or none for a browserless session. */
export type SessionClient = "browser" | "none";

/** http.send: one request in at the edge of the session's slice; at most one of body and text. */
export type HttpSendParams = {
  session: string;
  service: string;
  method: string;
  /** The path and query, from /. */
  path: string;
  headers?: Record<string, string>;
  max_bytes?: number;
} & ({ body?: unknown; text?: never } | { text?: string; body?: never });

/** How an http.send request ended, once the slice settled. pending: the
 * service waits on the virtual clock; failed: the connection was refused or reset. */
export type HttpSendResult = { seq: number; bytes: number; handles: string[] } & (
  | { outcome: "answered"; status: number; headers: Record<string, string>; body?: unknown; text?: string }
  | { outcome: "pending" }
  | { outcome: "failed"; failure: "refused" | "reset" }
);

export interface ComponentMountParams {
  session: string;
  /** A key of the [components] table. */
  component: string;
  props?: Record<string, unknown>;
}

export interface ComponentMountResult {
  version: number;
  url: string;
  seq: number;
}

/** An OpenTelemetry span a service exported over OTLP: shown, never compared. */
export interface SpanBody {
  name: string;
  kind: "internal" | "server" | "client" | "producer" | "consumer";
  start_unix_nano: string;
  end_unix_nano: string;
  status?: { code: "unset" | "ok" | "error"; message?: string };
  attributes?: Record<string, string | number | boolean>;
}

/** Spul's record of a request it sent in at a slice's edge. */
export interface HttpSentBody {
  source: "spul";
  event: "http.sent";
  service: string;
  method: string;
  path: string;
  headers?: Record<string, string>;
  body?: unknown;
  text?: string;
}

/** Spul's record of a component it mounted. */
export interface ComponentMountedBody {
  source: "spul";
  event: "component.mounted";
  component: string;
  props: Record<string, unknown>;
}

export interface Candidate {
  node: string;
  locator: Locator;
}

export interface NextCall {
  method: Method;
  params?: Record<string, unknown>;
  /** What the call would do about the error, in one line. */
  why?: string;
}

/** A value that would have named something, with what it names. */
export interface Choice {
  value: string;
  detail?: string;
}

export interface ProtocolError {
  code: number;
  message: string;
  /** error_code: the problem, in words, such as no-browser, when it has a code.
   * choices: for a value that named nothing, the values that would have, closest first. */
  data: { kind: ErrorKind; error_code?: string; candidates: Candidate[]; choices?: Choice[]; next: NextCall[] };
}

/** What is known of a test that did not pass, in parts, beside the one line
 * of its reason. */
export interface ItemDetails {
  /** What the test's own error said, with its line breaks. */
  message?: string;
  /** The line of the test that failed. */
  at?: Place;
  /** The locator that did not find one element. */
  looked_for?: Locator;
  /** How many it matched: 0, or 2 and up. */
  matched?: number;
  /** What the test can look for instead, closest first. */
  candidates?: { locator: Locator; code?: string }[];
  /** The run the test's own session recorded. */
  run?: string;
  /** The first difference from the last run that passed. */
  changed?: { baseline: string; line: string; now?: string; was?: string };
  /** What the test printed. */
  output?: string;
}

/** A line of the project's own code; file is from the repository's root. */
export interface Place {
  file: string;
  line: number;
  source?: string;
}

export interface RunResult {
  outcome: Outcome;
  run: string;
  items: { name: string; outcome: Outcome | "skipped"; reason?: string; error_code?: string; details?: ItemDetails }[];
  /** Why the run came out as it did, when no item says so. */
  reason?: string;
  /** The code of the problem reason describes. */
  error_code?: string;
  bytes?: number;
  /** When items were cut to fit max_bytes: handles for the rest. */
  handles?: string[];
}

export type GapList = "run" | "unexercised" | "unverified" | "blocked";

/** One finding of graph.gaps: what it is about, a one-line report, the tests involved and the calls that act on it. */
export interface GapFinding {
  id: string;
  target: string;
  line: string;
  tests?: string[];
  next: NextCall[];
}

export interface GraphGapsResult {
  base: string;
  run?: GapFinding[];
  unexercised?: GapFinding[];
  unverified?: GapFinding[];
  blocked?: GapFinding[];
  bytes: number;
  handles: string[];
}

export interface SessionForkResult {
  session: string;
  run: string;
  from: { run: string; seq: number };
  /** The snapshot it was restored from; absent when it started empty. */
  snapshot?: string;
  replayed: number;
  capabilities: Capability[];
}

export interface SessionPromoteResult {
  path: string;
  test: string;
  run: string;
  code: string;
  tape?: string;
  snapshot?: string;
}

/** The session's clock. t and next_due are nanoseconds on the run clock; wall_ms is Date.now's value. */
export interface ClockState {
  mode: "virtual" | "real";
  t: number;
  wall_ms: number;
  pending: number;
  next_due?: number;
}

export interface ClockAdvanceResult {
  from: number;
  to: number;
  fired: number;
  wall_ms: number;
  pending: number;
  next_due?: number;
}

/** What a snapshot is built from: its name, its setup function and the dependency hash of both with the device. */
export interface SnapshotKey {
  name: string;
  setup: string;
  inputs: string;
}

/**
 * The snapshot a session's test starts from: its key, its id, and whether
 * the session was restored from it before session.new answered. When
 * restored is false nothing has saved that id yet, and this session only
 * builds it (its run is not recorded as a run of the test): build the state
 * with the setup function in this session, save it with snapshot.save and
 * this key, end this session, and start a new session for the test, which
 * is restored from it. When check is given, this session is restored only
 * to run that function: call it, say how it went with snapshot.report, end
 * this session, and start a new one for the test.
 */
export interface SessionSnapshot extends SnapshotKey {
  id: string;
  restored: boolean;
  /** A module path relative to spul.toml, optionally #export. */
  check?: string;
}

/** A snapshot's id: sha256 of "spul.snapshot.v1", name, setup and inputs, joined by newlines. */
export async function snapshotId(key: SnapshotKey): Promise<string> {
  const text = ["spul.snapshot.v1", key.name, key.setup, key.inputs].join("\n");
  const digest = await globalThis.crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  return `sha256:${hex}`;
}

/** A saved snapshot, the blob holding its SnapshotState, and the names of the databases saved with it. */
export interface SnapshotInfo {
  id: string;
  name: string;
  blob: string;
  bytes: number;
  databases?: string[];
}

/** One exchange that broke its contract: recorded and actual are blob hashes of the bodies. */
export interface ContractFinding {
  tape: string;
  entry: number;
  side: "request" | "response";
  line: string;
  recorded?: string;
  actual?: string;
}

export interface ContractCheckParams {
  service: string;
  direction: "receiver" | "sender";
  /** Narrows the tapes checked, by path from the repository root. */
  tapes?: string[];
  max_bytes?: number;
}

export interface ContractCheckResult {
  outcome: Outcome;
  run: string;
  checked: number;
  findings: ContractFinding[];
  bytes: number;
  handles?: string[];
}

/** An IndexedDB key path: one path, several, or null for out-of-line keys. */
export type KeyPath = string | string[] | null;

/** The browser state a snapshot holds. */
export interface SnapshotState {
  cookies: {
    name: string;
    value: string;
    domain: string;
    path: string;
    http_only: boolean;
    secure: boolean;
    same_site: "strict" | "lax" | "none" | "default";
    /** How value is written: UTF-8 text when absent, or base64 bytes. */
    encoding?: "utf8" | "base64";
    /**
     * Seconds from when the snapshot was saved until the cookie expires, so
     * a snapshot restored later still has the cookie for that long; absent
     * for a session cookie.
     */
    expires_in?: number;
  }[];
  origins: {
    origin: string;
    local_storage: Record<string, string>;
    session_storage: Record<string, string>;
    indexed_db: {
      name: string;
      version: number;
      stores: {
        name: string;
        key_path: KeyPath;
        auto_increment: boolean;
        indexes: { name: string; key_path: KeyPath; unique: boolean; multi_entry: boolean }[];
        records: { key: unknown; value: unknown }[];
      }[];
    }[];
  }[];
}

export interface AssertResult {
  outcome: Outcome;
  detail: string;
  events?: number[];
  /** The problem, in words, when it has a code. */
  error_code?: string;
  /** When nothing matches the locator: what is closest to it. */
  candidates?: Candidate[];
}

/** What assert.state checks of one element. */
export interface StateExpectation {
  visible?: boolean;
  enabled?: boolean;
  value?: string;
  name?: string;
  /** Whether it is ticked; one partly ticked is neither. */
  checked?: boolean;
  selected?: boolean;
  /** Whether it says it is the current one of its set (aria-current). */
  current?: boolean;
}

/** What assert.state checks of the page. */
export interface PageExpectation {
  /** Its address, where * matches any run of characters. One that starts with
   * / is compared with what comes after the origin. */
  url: string;
}

/** Params and result for each method. */
export interface Methods {
  "session.new": {
    /** capabilities: those to grant; all of them when absent. dep_hash:
     * the dependency hash of the code the session's test runs on
     * (SPUL_DEP_HASH in a test script test.run starts). */
    params: { capabilities?: Capability[]; test?: string; client?: SessionClient; dep_hash?: string };
    result: {
      session: string;
      run?: string;
      platform?: Platform;
      client?: SessionClient;
      /** For a browserless session: where a test runner's process loads the service probe. */
      probe?: { url: string; token: string };
      capabilities?: Capability[];
      snapshot?: SessionSnapshot;
    };
  };
  "session.end": { params: { session: string }; result: Record<string, never> };
  "app.open": { params: { session: string; url: string }; result: { version: number } };
  "act.perform": {
    params: {
      session: string;
      intent: "tap" | "type" | "choose" | "scroll" | "hover" | "press" | "upload" | "drag" | "check" | "uncheck";
      /** What to act on. Only press goes without: its key goes to whatever has the focus. */
      locator?: Locator;
      /** What to type, or the accessible name of the option to choose in the <select> or the listbox. */
      text?: string;
      /** What press presses, such as "a", "Escape" or "Shift+Tab". */
      key?: string;
      /** The files that upload picks, by their paths from the root of the repository. */
      files?: string[];
      /** Where drag lets go of what locator finds. */
      to?: Locator;
      max_bytes?: number;
    };
    result: ActPerformResult;
  };
  "tree.get": {
    params: { session: string; handle?: string; depth?: number; max_bytes?: number };
    result: { version: number; root: Node; bytes: number; handles: string[] };
  };
  "assert.state": {
    params:
      | { session: string; locator: Locator; expect: StateExpectation }
      /** How many the locator finds that are not hidden. */
      | { session: string; locator: Locator; expect: { count: number } }
      /** The page's address; see PageExpectation. */
      | { session: string; locator?: never; expect: PageExpectation };
    result: AssertResult;
  };
  "assert.history": {
    params: {
      session: string;
      predicate: "once" | "never" | "before";
      subject: EventMatcher;
      other?: EventMatcher;
    };
    result: AssertResult;
  };
  "timeline.query": {
    params: { run: string; streams?: Stream[]; from_seq?: number; to_seq?: number; max_bytes?: number };
    result: { events: Event[]; bytes: number; next_seq?: number; handles?: string[] };
  };
  "build.run": { params: { targets?: string[]; filter?: string; max_bytes?: number }; result: RunResult };
  "test.run": { params: { selection: "all" | "affected"; filter?: string; max_bytes?: number }; result: RunResult };
  "clock.advance": {
    /** Exactly one of ms and to. */
    params: { session: string; ms: number; to?: never } | { session: string; to: "next_timer"; ms?: never };
    result: ClockAdvanceResult;
  };
  "clock.now": { params: { session: string }; result: ClockState };
  "snapshot.save": { params: SnapshotKey & { session: string }; result: SnapshotInfo };
  "snapshot.restore": { params: { session: string; id: string }; result: SnapshotInfo };
  /** failed: why the check, or the setup function, failed, in one line. Absent when the check passed. */
  "snapshot.report": { params: { session: string; failed?: string }; result: Record<string, never> };
  "timeline.diverge": { params: { run: string; baseline?: string; max_bytes?: number }; result: DivergeResult };
  "contract.check": {
    params: ContractCheckParams;
    result: ContractCheckResult;
  };
  "handle.read": { params: HandleReadParams; result: HandleReadResult };
  "session.fork": { params: SessionForkParams; result: SessionForkResult };
  "session.promote": { params: SessionPromoteParams; result: SessionPromoteResult };
  "graph.gaps": { params: GraphGapsParams; result: GraphGapsResult };
  "app.lifecycle": { params: AppLifecycleParams; result: AppLifecycleResult };
  "http.send": { params: HttpSendParams; result: HttpSendResult };
  "component.mount": { params: ComponentMountParams; result: ComponentMountResult };
  "request.list": { params: RequestListParams; result: RequestListResult };
}

/** Which of a run's HTTP requests to list: those that match both url and method, where given. */
export interface RequestListParams {
  run: string;
  /** The whole URL, where * matches any run of characters. */
  url?: string;
  /** Compared without regard to case. */
  method?: string;
  max_bytes?: number;
}

export interface RequestListResult {
  requests: SentRequest[];
  bytes: number;
  handles: string[];
}

/** One request the app sent, and how it ended. At most one of json, text and
 * handle is there; with none, it sent no body, unless it is unread. */
export interface SentRequest {
  /** The seq of its first event. */
  seq: number;
  /** Where it came from, such as service:orders or browser. */
  process?: string;
  method: string;
  url: string;
  /** The last step the run has of it: request when nothing has answered it yet. */
  phase: "request" | "response" | "error" | "refused";
  status?: number;
  answered_by?: AnsweredBy;
  /** What it sent, when that is a JSON object or array. */
  json?: unknown;
  /** What it sent, when that is other text. */
  text?: string;
  /** Reads what it sent (handle.read, in base64), when that is not text or is too long to be here. */
  handle?: string;
  /** It may have sent a body that the run does not have. */
  unread?: true;
}

/** A file the browser saved for the person. handle reads what is in it (handle.read), in base64. */
export interface Download {
  /** The name the browser suggested. */
  name: string;
  bytes: number;
  handle: string;
}

export interface ActPerformResult {
  outcome: Outcome;
  received_by: string;
  /** Cut like tree.get when it would pass max_bytes. */
  diff: TreeDiff;
  bytes?: number;
  /** When the diff was cut to fit max_bytes: handles for the rest. */
  handles?: string[];
  /** The files the browser saved because of the action. */
  downloads?: Download[];
}

export interface HandleReadParams {
  handle: string;
  max_bytes?: number;
}

/** The part a bounded reply cut, in the shape it would have had in place. */
export interface HandleReadResult {
  /** The part; for stored bytes (a frame's image), the bytes in base64. */
  value: unknown;
  /** The format of stored bytes the handle read, such as image/png. */
  media_type?: string;
  bytes: number;
  handles: string[];
}

export interface SessionForkParams {
  run: string;
  seq: number;
  capabilities?: Capability[];
}

export interface SessionPromoteParams {
  session: string;
  name: string;
  language: "typescript";
  path?: string;
}

export interface GraphGapsParams {
  /** A full or short hash, a branch or a tag; the reply gives the full hash. */
  base?: string;
  lists?: GapList[];
  max_bytes?: number;
}

export interface Request<M extends Method = Method> {
  jsonrpc: "2.0";
  id: number;
  method: M;
  params: Methods[M]["params"];
}

export type Response =
  | { jsonrpc: "2.0"; id: number; result: unknown }
  | { jsonrpc: "2.0"; id: number | null; error: ProtocolError };

export function request<M extends Method>(id: number, method: M, params: Methods[M]["params"]): Request<M> {
  return { jsonrpc: "2.0", id, method, params };
}
