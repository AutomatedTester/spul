// A simulated daemon, the e2e suite's default target.
// It plays the daemon, the browser and the live view in one process:
// app.open renders the live view for the URL's #run=&event= deep link over
// testdata/timelines, and locators resolve against the view's semantic
// outline by role and name, as the real daemon will against Chromium. Taps
// dispatch the element's own click message, so the suite exercises the live
// view's real behaviour.
//
// It is a test double, not a second implementation: no settling, no frames,
// no timeline. Each session has its own browser storage, which only the
// view's remembered run uses, and the snapshots the root spul.toml's
// [world] names for each test are saved and restored as that storage.
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import {
  SpulError,
  type AssertResult,
  type Candidate,
  type Caller,
  type ErrorKind,
  type EventMatcher,
  type Locator,
  type Method,
  type Methods,
  type SessionSnapshot,
  type SnapshotKey,
} from "../../client/ts/src/index.ts";
import { find, outline, type AxNode } from "../../liveview/src/outline.ts";
import { REMEMBERED_RUN, initial, loaded, parseHash, render, startingRun, update, type State } from "../../liveview/src/view.ts";
import { parseEvents, type DivergeResult, type Run } from "../../liveview/src/model.ts";

export const TIMELINES = join(import.meta.dirname, "../../testdata/timelines");
const SPUL_TOML = join(import.meta.dirname, "../../spul.toml");

/** Which snapshot each test starts from, read from a spul.toml's [world]:
 * only `[world.snapshots.<name>]` with its `setup`, and `snapshot` in
 * `[world]` and its `[[world.overrides]]`, are read. Later overrides win. */
export function snapshotsOf(toml: string): (test: string) => Omit<SnapshotKey, "inputs"> | undefined {
  const setups = new Map<string, string>();
  const rules: { tests: RegExp; name: string }[] = [];
  let table = "";
  let tests: RegExp | undefined;
  for (const line of toml.split("\n").map((l) => l.trim())) {
    const header = /^\[\[?([^\]]+)\]\]?$/.exec(line);
    if (header) {
      table = header[1]!;
      if (line.startsWith("[[world.overrides]]")) tests = undefined;
      continue;
    }
    const pair = /^(\w+)\s*=\s*"([^"]*)"$/.exec(line);
    if (!pair) continue;
    const [, key, value] = pair as unknown as [string, string, string];
    const named = /^world\.snapshots\.([\w-]+)$/.exec(table);
    if (named && key === "setup") setups.set(named[1]!, value);
    if (table === "world" && key === "snapshot") rules.push({ tests: /^/, name: value });
    if (table === "world.overrides" && key === "tests") tests = glob(value);
    if (table === "world.overrides" && key === "snapshot" && tests) rules.push({ tests, name: value });
  }
  return (test) => {
    const name = rules.filter((r) => r.tests.test(test)).at(-1)?.name;
    const setup = name === undefined ? undefined : setups.get(name);
    return name === undefined || setup === undefined ? undefined : { name, setup };
  };
}

/** A `tests` pattern: `*` matches any run of characters. */
function glob(pattern: string): RegExp {
  const parts = pattern.split("*").map((p) => p.replace(/[.+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`^${parts.join(".*")}$`);
}

const sha256 = (text: string): string => `sha256:${createHash("sha256").update(text).digest("hex")}`;

const CODES: Record<ErrorKind, number> = {
  parse_error: -32700,
  invalid_request: -32600,
  method_not_found: -32601,
  invalid_params: -32602,
  tool_error: -32000,
  not_implemented: -32001,
  ambiguous: -32010,
  not_found: -32011,
  not_actionable: -32012,
  not_idle: -32013,
  capability_denied: -32014,
};

function fail(kind: ErrorKind, message: string, candidates: Candidate[] = []): never {
  throw new SpulError({ code: CODES[kind], message, data: { kind, candidates, next: [{ method: "tree.get" }] } });
}

function named(locator: Locator): string {
  if ("handle" in locator) return "";
  if (locator.contains !== undefined) return ` containing "${locator.contains}"`;
  return locator.name === undefined ? "" : ` "${locator.name}"`;
}

function describe(locator: Locator): string {
  const self = "handle" in locator ? `handle "${locator.handle}"` : `${locator.role}${named(locator)}`;
  return locator.within ? `${self} in ${describe(locator.within)}` : self;
}

const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

export class SimDaemon implements Caller {
  readonly #timelines: string;
  #state: State = initial();
  #version = 1;
  #session = 0;
  /** Sessions that have ended. */
  #ended = new Set<string>();
  readonly #actions: Locator[] = [];
  readonly #snapshotOf: (test: string) => Omit<SnapshotKey, "inputs"> | undefined;
  /** The session's browser storage. */
  #storage = new Map<string, string>();
  #snapshot: SessionSnapshot | undefined;
  /** Saved snapshots' storage, by id. */
  readonly #saved = new Map<string, Map<string, string>>();

  constructor(timelines: string = TIMELINES, world: string = readFileSync(SPUL_TOML, "utf8")) {
    this.#timelines = timelines;
    this.#snapshotOf = snapshotsOf(world);
  }

  #read(path: string): string {
    return readFileSync(join(this.#timelines, path), "utf8");
  }

  #runs(): Run[] {
    const index = JSON.parse(this.#read("index.json")) as { runs: string[] };
    return index.runs.map((id) => JSON.parse(this.#read(join(id, "run.json"))) as Run);
  }

  #load(id: string): void {
    const run = this.#state.runs.find((r) => r.id === id);
    if (!run) {
      this.#state = { ...this.#state, error: `No run named ${id}` };
      return;
    }
    const diverge = join(this.#timelines, id, "diverge.json");
    const divergence = existsSync(diverge) ? (JSON.parse(this.#read(join(id, "diverge.json"))) as DivergeResult) : undefined;
    this.#state = loaded(this.#state, run, parseEvents(this.#read(join(id, "events.jsonl"))), divergence);
    // As the view does: a run it could show is the one to reopen.
    this.#storage.set(REMEMBERED_RUN, id);
  }

  #tree(): AxNode {
    return outline(render(this.#state, (hash) => `timelines/blobs/${hash.slice(7)}`));
  }

  #candidates(nodes: AxNode[]): Candidate[] {
    return nodes.map((n, i) => ({ node: `ax${i}`, locator: { role: n.role, name: n.name } }));
  }

  /** Exactly one node, or the daemon's not_found / ambiguous errors. */
  #one(locator: Locator): AxNode {
    const found = find(this.#tree(), locator);
    if (found.length === 0) fail("not_found", `no ${describe(locator)}`);
    if (found.length > 1) fail("ambiguous", `${found.length} elements match ${describe(locator)}`, this.#candidates(found));
    return found[0]!;
  }

  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    try {
      return Promise.resolve(this.#dispatch(method, params) as Methods[M]["result"]);
    } catch (e) {
      return Promise.reject(e as Error);
    }
  }

  #dispatch(method: Method, params: unknown): unknown {
    // Like the daemon, a session that has ended is unknown.
    const session = (params as { session?: unknown } | undefined)?.session;
    if (typeof session === "string" && this.#ended.has(session)) {
      fail("not_found", `no session ${JSON.stringify(session)}`);
    }
    switch (method) {
      case "session.new":
        return this.#start(params as Methods["session.new"]["params"]);
      case "snapshot.save":
        return this.#save(params as Methods["snapshot.save"]["params"]);
      case "session.end":
        this.#ended.add(session as string);
        return {};
      case "app.open":
        return this.#open((params as Methods["app.open"]["params"]).url);
      case "act.perform":
        return this.#act(params as Methods["act.perform"]["params"]);
      case "assert.state":
        return this.#assertState(params as Methods["assert.state"]["params"]);
      case "assert.history":
        return this.#assertHistory(params as Methods["assert.history"]["params"]);
      default:
        return fail("not_implemented", `${method} is not simulated`);
    }
  }

  /** One session at a time: a new session starts with no history, and
   * with empty storage unless its test's snapshot has been saved. */
  #start({ test }: Methods["session.new"]["params"]): Methods["session.new"]["result"] {
    this.#session++;
    this.#actions.length = 0;
    const named = test === undefined ? undefined : this.#snapshotOf(test);
    // No build graph here: every setup's inputs are the same.
    const key = named && { ...named, inputs: sha256("sim") };
    const id = key && sha256(["spul.snapshot.v1", key.name, key.setup, key.inputs].join("\n"));
    const saved = id === undefined ? undefined : this.#saved.get(id);
    this.#storage = new Map(saved);
    this.#snapshot = key && { ...key, id: id!, restored: saved !== undefined };
    const result: Methods["session.new"]["result"] = { session: `sim-session-${this.#session}`, run: `sim-run-${this.#session}` };
    if (this.#snapshot) result.snapshot = this.#snapshot;
    return result;
  }

  #save({ name, setup, inputs }: Methods["snapshot.save"]["params"]): Methods["snapshot.save"]["result"] {
    const id = sha256(["spul.snapshot.v1", name, setup, inputs].join("\n"));
    const state = JSON.stringify([...this.#storage]);
    this.#saved.set(id, new Map(this.#storage));
    return { id, name, blob: sha256(state), bytes: state.length };
  }

  #open(url: string): Methods["app.open"]["result"] {
    this.#state = { ...initial(), runs: this.#runs() };
    const remembered = this.#storage.get(REMEMBERED_RUN) ?? null;
    const { run, event } = startingRun(parseHash(new URL(url).hash), remembered, this.#state.runs);
    if (run) this.#load(run);
    if (event !== undefined) this.#state = update(this.#state, { type: "event", seq: event });
    this.#version++;
    return { version: this.#version };
  }

  #act(params: Methods["act.perform"]["params"]): Methods["act.perform"]["result"] {
    const ticks = params.intent === "check" || params.intent === "uncheck";
    if (params.intent !== "tap" && !ticks) fail("not_implemented", `${params.intent} is not simulated; the live view only needs tap, check and uncheck`);
    if (!params.locator) fail("invalid_params", `${params.intent} needs a locator`);
    const node = this.#one(params.locator);
    if (ticks && node.role !== "checkbox") fail("not_actionable", `a ${node.role} is never checked`);
    if (ticks && node.states.includes("checked") === (params.intent === "check")) {
      this.#actions.push(params.locator);
      return { outcome: "pass", received_by: "sim", diff: { from_version: this.#version, to_version: this.#version, ops: [] } };
    }
    const msg = node.el?.onClick;
    if (!msg) fail("not_actionable", `${describe(params.locator)} has no tap action`);
    this.#actions.push(params.locator);
    if (msg.type === "run") this.#load(msg.id);
    else this.#state = update(this.#state, msg);
    const from = this.#version++;
    return { outcome: "pass", received_by: "sim", diff: { from_version: from, to_version: this.#version, ops: [] } };
  }

  #assertState({ locator, expect }: Methods["assert.state"]["params"]): AssertResult {
    if (locator === undefined || "url" in expect || "texts" in expect) return fail("not_implemented", "only an element's state is simulated");
    const found = find(this.#tree(), locator);
    if ("count" in expect) {
      return found.length === expect.count
        ? { outcome: "pass", detail: `found ${expect.count} of ${describe(locator)}` }
        : { outcome: "fail", detail: `expected ${expect.count} of ${describe(locator)}, found ${found.length}` };
    }
    if (expect.visible === false) {
      return found.length === 0
        ? { outcome: "pass", detail: `no ${describe(locator)}` }
        : { outcome: "fail", detail: `${describe(locator)} is visible` };
    }
    if (found.length === 0) return { outcome: "fail", detail: `no ${describe(locator)}` };
    const node = this.#one(locator);
    const problems: string[] = [];
    if (expect.enabled !== undefined && expect.enabled === node.states.includes("disabled")) {
      problems.push(expect.enabled ? "is disabled" : "is enabled");
    }
    if (expect.checked !== undefined && node.role !== "checkbox") problems.push(`is a ${node.role}, which is never checked`);
    else if (expect.checked !== undefined && expect.checked !== node.states.includes("checked")) problems.push(expect.checked ? "is not checked" : "is checked");
    if (expect.selected !== undefined) problems.push("is never selected in the live view");
    if (expect.current !== undefined && expect.current !== node.states.includes("current")) problems.push(expect.current ? "is not current" : "is current");
    if (expect.attributes !== undefined) fail("not_implemented", "attributes are not simulated");
    if (expect.text !== undefined || expect.before !== undefined) fail("not_implemented", "texts and their order are not simulated");
    if (expect.name !== undefined && node.name !== expect.name) problems.push(`is named ${JSON.stringify(node.name)}`);
    if (expect.value !== undefined) problems.push("has no value in the live view");
    return problems.length === 0
      ? { outcome: "pass", detail: `${describe(locator)} as expected` }
      : { outcome: "fail", detail: `${describe(locator)} ${problems.join(", ")}` };
  }

  #indexes(matcher: EventMatcher): number[] {
    if (matcher.stream !== "action" || !matcher.locator) return [];
    return this.#actions.flatMap((l, i) => (same(l, matcher.locator) ? [i] : []));
  }

  #assertHistory({ predicate, subject, other }: Methods["assert.history"]["params"]): AssertResult {
    const hits = this.#indexes(subject);
    if (predicate === "once") {
      return hits.length === 1
        ? { outcome: "pass", detail: "happened once", events: hits }
        : { outcome: "fail", detail: `happened ${hits.length} times`, events: hits };
    }
    if (predicate === "never") {
      return hits.length === 0 ? { outcome: "pass", detail: "never happened" } : { outcome: "fail", detail: `happened ${hits.length} times`, events: hits };
    }
    if (!other) fail("invalid_params", "before needs other");
    const later = this.#indexes(other);
    const ok = hits.length > 0 && later.length > 0 && hits[0]! < later[0]!;
    return { outcome: ok ? "pass" : "fail", detail: ok ? "happened before" : "did not happen before", events: [...hits, ...later] };
  }
}
