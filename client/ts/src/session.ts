// The fluent API: app.button("Pay").tap(), expect(el).toBeVisible(),
// history.once(el). Each method is exactly one protocol call. The client
// resolves nothing, waits for nothing and retries nothing: the daemon does
// all of that, so every language behaves the same.
import type {
  AppLifecycleParams,
  AssertResult,
  Capability,
  Download,
  EventMatcher,
  HttpSendParams,
  Locator,
  Method,
  Methods,
  Outcome,
  Platform,
  SessionClient,
  SessionForkParams,
  SessionPromoteResult,
  SentRequest,
  SessionSnapshot,
  SnapshotInfo,
  StateExpectation,
  Stream,
} from "./protocol.ts";
import { readAll } from "./handles.ts";

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;

/** Anything that can make a protocol call: a SpulClient, or a fake in tests. */
export interface Caller {
  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]>;
}

/** An error's message, after its code if it has one. A test runner reports
 * only the message, so this is how the code reaches Spul's result for the test. */
export function coded(message: string, code: string | undefined): string {
  return code === undefined ? message : `error[${code}]: ${message}`;
}

/** The daemon judged the app wrong: an action or assertion failed. */
export class SpulFailure extends Error {
  readonly events: number[];
  /** The problem, in words, when it has a code. */
  readonly errorCode: string | undefined;
  constructor(detail: string, events: number[] = [], errorCode?: string) {
    super(coded(detail, errorCode));
    this.name = "SpulFailure";
    this.events = events;
    this.errorCode = errorCode;
  }
}

/** Spul itself failed. This is neither a pass nor a fail of the app. */
export class SpulToolError extends Error {
  readonly events: number[];
  /** The problem, in words, such as no-browser, when it has a code. */
  readonly errorCode: string | undefined;
  constructor(detail: string, events: number[] = [], errorCode?: string) {
    super(coded(detail, errorCode));
    this.name = "SpulToolError";
    this.events = events;
    this.errorCode = errorCode;
  }
}

function verdict(outcome: Outcome, detail: string, events?: number[], code?: string): void {
  if (outcome === "fail") throw new SpulFailure(detail, events, code);
  if (outcome === "tool_error") throw new SpulToolError(detail, events, code);
}

function assertion(result: AssertResult): AssertResult {
  verdict(result.outcome, result.detail, result.events, result.error_code);
  return result;
}

/** What an action did. downloads are the files the browser saved because of it. */
type ActResult = Omit<Methods["act.perform"]["result"], "downloads"> & { downloads: SavedFile[] };

/** A file the app let the person download. Spul keeps it with the run. */
export class SavedFile {
  readonly #caller: Caller;
  readonly #handle: string;
  /** The name the browser suggested. */
  readonly name: string;
  /** How many bytes it has. */
  readonly bytes: number;

  constructor(caller: Caller, { name, bytes, handle }: Download) {
    this.#caller = caller;
    this.#handle = handle;
    this.name = name;
    this.bytes = bytes;
  }

  async content(): Promise<Uint8Array> {
    // In base64, with room for the rest of the reply.
    const max_bytes = Math.ceil(this.bytes / 3) * 4 + 1024;
    const { value } = await this.#caller.call("handle.read", { handle: this.#handle, max_bytes });
    return Uint8Array.from(atob(value as string), (c) => c.charCodeAt(0));
  }

  /** What is in it, as UTF-8 text. */
  async text(): Promise<string> { return new TextDecoder().decode(await this.content()); }
}

/** An accessible name in full, or a part of one. Upper and lower case differ. */
export type Name = string | { contains: string };

/** A place to look for elements: the whole app, or inside another element. */
export class Scope {
  readonly session: Session;
  readonly #within: Locator | undefined;

  constructor(session: Session, within?: Locator) {
    this.session = session;
    this.#within = within;
  }

  /** Any element by its role and, optionally, its accessible name or a part
   * of it: role("row", { contains: "ada@example.com" }). */
  role(role: string, name?: Name): Element {
    const locator: Locator =
      name === undefined ? { role } : typeof name === "string" ? { role, name } : { role, contains: name.contains };
    if (this.#within) locator.within = this.#within;
    return new Element(this.session, locator);
  }

  /** The escape hatch: an element with a declared test handle. */
  handle(handle: string): Element {
    const locator: Locator = { handle };
    if (this.#within) locator.within = this.#within;
    return new Element(this.session, locator);
  }

  alert(name?: Name): Element { return this.role("alert", name); }
  button(name?: Name): Element { return this.role("button", name); }
  checkbox(name?: Name): Element { return this.role("checkbox", name); }
  dialog(name?: Name): Element { return this.role("dialog", name); }
  heading(name?: Name): Element { return this.role("heading", name); }
  img(name?: Name): Element { return this.role("img", name); }
  link(name?: Name): Element { return this.role("link", name); }
  list(name?: Name): Element { return this.role("list", name); }
  navigation(name?: Name): Element { return this.role("navigation", name); }
  region(name?: Name): Element { return this.role("region", name); }
  row(name?: Name): Element { return this.role("row", name); }
  searchbox(name?: Name): Element { return this.role("searchbox", name); }
  status(name?: Name): Element { return this.role("status", name); }
  table(name?: Name): Element { return this.role("table", name); }
  textbox(name?: Name): Element { return this.role("textbox", name); }
  tree(name?: Name): Element { return this.role("tree", name); }
  treeitem(name?: Name): Element { return this.role("treeitem", name); }
}

/** One element, found by meaning. Look inside it with the Scope methods. */
export class Element extends Scope {
  readonly locator: Locator;
  readonly #answers: Answers;

  constructor(session: Session, locator: Locator, answers: Answers = []) {
    super(session, locator);
    this.locator = locator;
    this.#answers = answers;
  }

  /** The same element, where the person answers the browser's own dialogs that
   * an action on it opens, confirm and prompt, in order: true is OK, false
   * Cancel, and a text is typed into a prompt before OK. For example
   * button("Delete").answering(true).tap(). One with no answer is cancelled. */
  answering(...answers: Answers): Element { return new Element(this.session, this.locator, answers); }

  /** Taps this: once with the left mouse button, unless `how` says otherwise.
   * { times: 2 } is a double click, { button: "right" } opens a menu, and
   * { holding: ["Shift"] } keeps a key down meanwhile. */
  tap(how: Pick<ActParams, "times" | "button" | "holding"> = {}): Promise<ActResult> {
    return this.#do({ intent: "tap", ...how });
  }
  type(text: string): Promise<ActResult> { return this.#act("type", text); }
  choose(option: string): Promise<ActResult> { return this.#act("choose", option); }
  /** Presses it if it is not checked, and fails if it still is not. */
  check(): Promise<ActResult> { return this.#act("check"); }
  /** Presses it if it is checked, and fails if it still is. One that is partly
   * checked fails: a press would check it. */
  uncheck(): Promise<ActResult> { return this.#act("uncheck"); }
  scroll(): Promise<ActResult> { return this.#act("scroll"); }
  hover(): Promise<ActResult> { return this.#act("hover"); }
  /** Presses a key, such as "Enter", "a" or "Shift+Tab", on this element: one
   * that has the focus, or that text is typed into. */
  press(key: string): Promise<ActResult> { return this.#do({ intent: "press", key }); }
  /** Presses this, picks these files in the dialog that opens, by their paths
   * from the root of the repository. */
  upload(...files: string[]): Promise<ActResult> { return this.#do({ intent: "upload", files }); }
  /** Drags this with the mouse, and lets go of it over the middle of `to`. */
  dragTo(to: Element): Promise<ActResult> { return this.#do({ intent: "drag", to: to.locator }); }

  #act(intent: Intent, text?: string): Promise<ActResult> {
    return this.#do({ intent, ...(text === undefined ? {} : { text }) });
  }

  #do(params: Omit<ActParams, "session" | "locator" | "answers">): Promise<ActResult> {
    return act(this.session, { ...params, locator: this.locator, ...answered(this.#answers) });
  }
}

function named(locator: Locator): string {
  if ("handle" in locator) return "";
  if (locator.contains !== undefined) return ` containing "${locator.contains}"`;
  return locator.name === undefined ? "" : ` "${locator.name}"`;
}

type ActParams = Methods["act.perform"]["params"];
type Intent = ActParams["intent"];
type Answers = NonNullable<ActParams["answers"]>;

const answered = (answers: Answers): Pick<ActParams, "answers"> => (answers.length > 0 ? { answers } : {});

async function act(session: Session, params: Omit<ActParams, "session">): Promise<ActResult> {
  const result = await session.caller.call("act.perform", { session: session.id, ...params });
  const on = params.locator ? ` on ${describe(params.locator)}${params.to ? ` to ${describe(params.to)}` : ""}` : "";
  verdict(result.outcome, `${params.intent}${on}: ${result.outcome}`);
  const { caller } = session;
  return { ...result, downloads: (result.downloads ?? []).map((file) => new SavedFile(caller, file)) };
}

function describe(locator: Locator): string {
  const self = "handle" in locator ? `handle "${locator.handle}"` : `${locator.role}${named(locator)}`;
  return locator.within ? `${self} in ${describe(locator.within)}` : self;
}

/** State assertions on one element, each read once from the settled tree. */
export class Expectation {
  readonly #element: Element;
  constructor(element: Element) {
    this.#element = element;
  }
  toBeVisible(): Promise<AssertResult> { return this.#check({ visible: true }); }
  toBeHidden(): Promise<AssertResult> { return this.#check({ visible: false }); }
  toBeEnabled(): Promise<AssertResult> { return this.#check({ enabled: true }); }
  toBeDisabled(): Promise<AssertResult> { return this.#check({ enabled: false }); }
  /** Checked, or with false, not. A box that is partly checked is neither. */
  toBeChecked(checked = true): Promise<AssertResult> { return this.#check({ checked }); }
  toBeSelected(selected = true): Promise<AssertResult> { return this.#check({ selected }); }
  /** Whether it says it is the current one, such as the link to the open page. */
  toBeCurrent(current = true): Promise<AssertResult> { return this.#check({ current }); }
  toHaveValue(value: string): Promise<AssertResult> { return this.#check({ value }); }
  toHaveName(name: string): Promise<AssertResult> { return this.#check({ name }); }
  /** How many elements match, of those a person can see. */
  async toHaveCount(count: number): Promise<AssertResult> {
    const { session, locator } = this.#element;
    return assertion(await session.caller.call("assert.state", { session: session.id, locator, expect: { count } }));
  }

  async #check(expected: StateExpectation): Promise<AssertResult> {
    const { session, locator } = this.#element;
    return assertion(await session.caller.call("assert.state", { session: session.id, locator, expect: expected }));
  }
}

/** Assertions on the page there is, each read once when the app is settled. */
export class SessionExpectation {
  readonly #session: Session;
  constructor(session: Session) {
    this.#session = session;
  }
  /** The page's address, where * matches any run of characters. One that
   * starts with / is compared with what comes after the origin. */
  async toHaveURL(url: string): Promise<AssertResult> {
    const { caller, id } = this.#session;
    return assertion(await caller.call("assert.state", { session: id, expect: { url } }));
  }
}

/** Assert on the element's settled state, or on the session's page. */
export function expect(element: Element): Expectation;
export function expect(session: Session): SessionExpectation;
export function expect(subject: Element | Session): Expectation | SessionExpectation {
  return subject instanceof Session ? new SessionExpectation(subject) : new Expectation(subject);
}

/** An event to look for: an element means "an action on it". */
export type Subject = Element | EventMatcher;

function matcher(subject: Subject): EventMatcher {
  return subject instanceof Element ? { stream: "action", locator: subject.locator } : subject;
}

/** History assertions, answered from the run's timeline. */
export class History {
  readonly #session: Session;
  constructor(session: Session) {
    this.#session = session;
  }
  once(subject: Subject): Promise<AssertResult> { return this.#check("once", subject); }
  never(subject: Subject): Promise<AssertResult> { return this.#check("never", subject); }
  before(subject: Subject, other: Subject): Promise<AssertResult> { return this.#check("before", subject, other); }

  async #check(predicate: "once" | "never" | "before", subject: Subject, other?: Subject): Promise<AssertResult> {
    const params: Methods["assert.history"]["params"] = { session: this.#session.id, predicate, subject: matcher(subject) };
    if (other !== undefined) params.other = matcher(other);
    return assertion(await this.#session.caller.call("assert.history", params));
  }
}

/** One session with the daemon: one app, one run. */
export class Session {
  readonly caller: Caller;
  readonly id: string;
  readonly run: string | undefined;
  /** Where the app runs; web when the daemon does not say. */
  readonly platform: Platform;
  /** What drives the app: none for a browserless session. */
  readonly client: SessionClient;
  /** What the daemon granted the session; undefined when it does not say. */
  readonly capabilities: Capability[] | undefined;
  /** The run and step a forked session started from. */
  readonly from: { run: string; seq: number } | undefined;
  /** The snapshot the session's test starts from, when its world names
   * one. Not restored means this session only builds it: see saveSnapshot. */
  readonly snapshot: SessionSnapshot | undefined;
  readonly app: Scope;
  readonly history: History;

  private constructor(
    caller: Caller,
    id: string,
    run: string | undefined,
    platform: Platform,
    client: SessionClient,
    capabilities: Capability[] | undefined,
    from: { run: string; seq: number } | undefined,
    snapshot: SessionSnapshot | undefined,
  ) {
    this.caller = caller;
    this.id = id;
    this.run = run;
    this.platform = platform;
    this.client = client;
    this.capabilities = capabilities;
    this.from = from;
    this.snapshot = snapshot;
    this.app = new Scope(this);
    this.history = new History(this);
  }

  static async start(caller: Caller, options: Methods["session.new"]["params"] = {}): Promise<Session> {
    const { session, run, platform, client, capabilities, snapshot } = await caller.call("session.new", options);
    return new Session(caller, session, run, platform ?? { name: "web" }, client ?? "browser", capabilities, undefined, snapshot);
  }

  /** A new session that replays a finished run up to one of its events,
   * from the nearest snapshot before it. Needs the fork capability.
   * SessionForkResult names neither platform nor client, so the session
   * says it is web, in a browser, though a browserless run's fork is
   * browserless too. */
  static async fork(caller: Caller, params: SessionForkParams): Promise<Session> {
    const { session, run, from, capabilities } = await caller.call("session.fork", params);
    return new Session(caller, session, run, { name: "web" }, "browser", capabilities, from, undefined);
  }

  /** Writes the session's steps as a test, before the session ends.
   * Needs the promote capability. */
  promote(name: string, options: { path?: string | undefined } = {}): Promise<SessionPromoteResult> {
    const params: Methods["session.promote"]["params"] = { session: this.id, name, language: "typescript" };
    if (options.path !== undefined) params.path = options.path;
    return this.caller.call("session.promote", params);
  }

  /** Saves the browser's state as the snapshot this session's test starts
   * from, under the key session.new gave. */
  saveSnapshot(): Promise<SnapshotInfo> {
    if (this.snapshot === undefined) {
      return Promise.reject(new Error("this session's test names no snapshot to save"));
    }
    const { name, setup, inputs } = this.snapshot;
    return this.caller.call("snapshot.save", { session: this.id, name, setup, inputs });
  }

  /** Presses a key, such as "Escape", "a" or "Shift+Tab", wherever the focus
   * is. */
  press(key: string): Promise<ActResult> { return act(this, { intent: "press", key }); }

  /** Answers the browser's own dialogs that a key pressed next opens. See
   * {@link Element.answering}. */
  answering(...answers: Answers): { press(key: string): Promise<ActResult> } {
    return { press: (key) => act(this, { intent: "press", key, ...answered(answers) }) };
  }

  open(url: string): Promise<Methods["app.open"]["result"]> {
    return this.caller.call("app.open", { session: this.id, url });
  }

  /** Sends one request in at the edge of the session's slice, through the
   * world, and resolves once the whole slice has settled. A connection the
   * service refused or reset is its failure, and throws SpulFailure. See
   * spec/services.md. */
  async send(
    service: string,
    request: DistributiveOmit<HttpSendParams, "session" | "service">,
  ): Promise<Exclude<Methods["http.send"]["result"], { outcome: "failed" }>> {
    const params: HttpSendParams = { session: this.id, service, ...request };
    const result = await this.caller.call("http.send", params);
    if (result.outcome === "failed") {
      throw new SpulFailure(`${request.method} ${request.path} to ${service}: ${result.failure}`, [result.seq]);
    }
    return result;
  }

  /** Mounts one component from the [components] table alone, with props,
   * and resolves once it has settled. See spec/components.md. */
  mount(component: string, props?: Record<string, unknown>): Promise<Methods["component.mount"]["result"]> {
    return this.caller.call("component.mount", props === undefined ? { session: this.id, component } : { session: this.id, component, props });
  }

  /** Loads the page again, as the browser's own button does, and resolves
   * once it has settled. */
  reload(): Promise<Methods["app.lifecycle"]["result"]> {
    return this.lifecycle({ event: "reload" });
  }

  /** Sends the app a lifecycle event (backgrounding, a deep link, a push,
   * the browser's back button) and resolves once it has settled. See
   * spec/platforms.md. */
  lifecycle(event: DistributiveOmit<AppLifecycleParams, "session">): Promise<Methods["app.lifecycle"]["result"]> {
    return this.caller.call("app.lifecycle", { session: this.id, ...event } as AppLifecycleParams);
  }

  expect(element: Element): Expectation {
    return expect(element);
  }

  tree(options: Omit<Methods["tree.get"]["params"], "session"> = {}): Promise<Methods["tree.get"]["result"]> {
    return this.caller.call("tree.get", { session: this.id, ...options });
  }

  timeline(options: { streams?: Stream[]; from_seq?: number; to_seq?: number; max_bytes?: number } = {}): Promise<
    Methods["timeline.query"]["result"]
  > {
    if (this.run === undefined) return Promise.reject(new Error("this session has no run to query"));
    return this.caller.call("timeline.query", { run: this.run, ...options });
  }

  /** What the app's page and services sent so far, such as the email a service
   * handed to its mail provider: each request once, in order, with its body
   * in json or text. url may have * in it. See spec/agents.md. */
  async requests(which: { url?: string; method?: string } = {}): Promise<SentRequest[]> {
    if (this.run === undefined) throw new Error("this session has no run to read");
    const { requests, handles } = await this.caller.call("request.list", { run: this.run, ...which });
    return [...requests, ...(await readAll<SentRequest>(this.caller, handles))];
  }

  async end(): Promise<void> {
    await this.caller.call("session.end", { session: this.id });
  }
}
