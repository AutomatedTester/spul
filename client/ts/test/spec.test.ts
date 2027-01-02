// The spec's examples must also hold under an independent JSON Schema
// implementation, and the TypeScript protocol constants must match the spec.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import { BLOCK_MARKERS, BOUNDED_METHODS, BUDGET_UNITS, BUDGET_GATES, BUSY_REASONS, CAPABILITIES, FORMS, LIFECYCLE_EVENTS, OWNERS, PLATFORM_NAMES, METHODS, cliCommand, mcpToolName, methodOfMcpTool, databaseInputs, foldDatabases, engineInputs, redisInputs, PROBE_CHANNEL, PROBE_GLOBAL, SERVICE_PROBE_ENV, request, snapshotId, snapshotInputs, traceContext } from "../src/index.ts";
import type { Subagent } from "../src/index.ts";
import type { BudgetResult, BudgetsConfig } from "../src/index.ts";
import type { DivergeResult, Locator, Methods, Run, SnapshotKey, SnapshotState } from "../src/index.ts";
import type { ProbeClockConfig, ProbeClockState } from "../src/index.ts";
import type { ClockBody, NetworkBody, SnapshotRestoredBody, Tape, World } from "../src/index.ts";
import type { ProbeChoice, ProbeCommand, ProbeFilling, ProbeFrame, ProbeHitTest, ProbeHook, ProbeMessage, ProbeSnapshot, ProbeWheel } from "../src/index.ts";
import type { Event, ServiceBody, ServiceProbeCommand, ServiceProbeMessage, ServicesConfig } from "../src/index.ts";
import type { Device } from "../src/index.ts";

const spec = join(import.meta.dirname, "../../../spec");
const read = (path: string): unknown => JSON.parse(readFileSync(path, "utf8"));

const addFormats = addFormatsModule as unknown as (ajv: Ajv2020) => void;
const ajv = new Ajv2020({ strict: false, allErrors: true });
addFormats(ajv);
ajv.addSchema(read(join(spec, "protocol.schema.json")) as object);
ajv.addSchema(read(join(spec, "timeline.schema.json")) as object);
ajv.addSchema(read(join(spec, "world.schema.json")) as object);
ajv.addSchema(read(join(spec, "services.schema.json")) as object);
ajv.addSchema(read(join(spec, "components.schema.json")) as object);
ajv.addSchema(read(join(spec, "skills.schema.json")) as object);
ajv.addSchema(read(join(spec, "performance.schema.json")) as object);

function validate(schema: string, def: string, value: unknown): boolean {
  const fn = ajv.getSchema(`https://spul.dev/spec/${schema}.schema.json#/$defs/${def}`);
  assert.ok(fn, `no definition ${schema}#${def}`);
  return fn(value) as boolean;
}

for (const schema of ["protocol", "timeline", "world", "services", "components", "skills", "performance"]) {
  for (const file of readdirSync(join(spec, "examples", schema)).filter((f) => f.endsWith(".json"))) {
    test(`${schema}/${file} is valid`, () => {
      const def = file.split(".")[0]!;
      assert.ok(validate(schema, def, read(join(spec, "examples", schema, file))));
    });
  }
}

for (const file of readdirSync(join(spec, "examples", "invalid"))) {
  test(`invalid/${file} is rejected`, () => {
    const [schema, def] = file.split(".") as [string, string];
    assert.equal(validate(schema, def, read(join(spec, "examples", "invalid", file))), false);
  });
}

test("METHODS matches the schema's Method enum in order", () => {
  const schema = read(join(spec, "protocol.schema.json")) as { $defs: { Method: { enum: string[] } } };
  assert.deepEqual([...METHODS], schema.$defs.Method.enum);
});

test("request() builds schema-valid requests", () => {
  const msg = request(3, "act.perform", {
    session: "s1",
    intent: "tap",
    locator: { role: "button", name: "Pay", within: { role: "dialog", name: "Payment" } },
  });
  assert.ok(validate("protocol", "Request", msg));
  assert.ok(validate("protocol", "ActPerformParams", msg.params));

  const others: Methods["act.perform"]["params"][] = [
    { session: "s1", intent: "press", key: "Shift+Tab" },
    { session: "s1", intent: "upload", locator: { role: "button", name: "Add photos" }, files: ["fixtures/oak.png"] },
    { session: "s1", intent: "drag", locator: { role: "listitem", name: "Oak" }, to: { role: "list", name: "Basket" } },
  ];
  for (const params of others) assert.ok(validate("protocol", "ActPerformParams", params), JSON.stringify(params));
});

test("the probe channel and global match the schema", () => {
  const schema = read(join(spec, "protocol.schema.json")) as {
    $defs: { ProbeChannel: { const: string }; ProbeGlobal: { const: string }; ProbeBusyReason: { enum: string[] } };
  };
  assert.equal(PROBE_CHANNEL, schema.$defs.ProbeChannel.const);
  assert.equal(PROBE_GLOBAL, schema.$defs.ProbeGlobal.const);
  assert.deepEqual([...BUSY_REASONS], schema.$defs.ProbeBusyReason.enum);
});

test("the probe types describe schema-valid messages, commands and replies", () => {
  const messages: ProbeMessage[] = [
    { type: "idle", version: 3 },
    { type: "busy", reasons: ["fetch /api"] },
    { type: "log", level: "warn", text: "slow" },
    { type: "version", version: 4 },
    { type: "hydration.unknown", framework: "astro" },
    { type: "tree.diff", diff: { from_version: 3, to_version: 4, ops: [{ op: "remove", id: "n2" }] } },
  ];
  for (const m of messages) assert.ok(validate("protocol", "ProbeMessage", m), JSON.stringify(m));
  const commands: ProbeCommand[] = [
    { type: "snapshot" },
    { type: "hitTest", x: 1, y: 2 },
    { type: "register", work: "upload", periodic: false },
    { type: "drag.held" },
    { type: "drag.released" },
    { type: "drag.ended" },
  ];
  for (const c of commands) assert.ok(validate("protocol", "ProbeCommand", c), JSON.stringify(c));
  const snapshot: ProbeSnapshot = {
    version: 1,
    root: { id: "n1", role: "document", name: "", states: [], actions: [], bounds: { x: 0, y: 0, width: 1, height: 1 }, children: [] },
  };
  assert.ok(validate("protocol", "ProbeSnapshot", snapshot));
  const frame: ProbeFrame = { node: "n4", left: 24, top: 180.5, scale: 1 };
  assert.ok(validate("protocol", "ProbeFrame", frame));
  assert.ok(validate("protocol", "ProbeSnapshot", { ...snapshot, frames: [frame] } satisfies ProbeSnapshot));
  const hits: ProbeHitTest[] = ["n1", null];
  for (const h of hits) assert.ok(validate("protocol", "ProbeHitTest", h));
  const wheel: ProbeCommand = { type: "wheel", node: "n1" };
  assert.ok(validate("protocol", "ProbeCommand", wheel));
  const part: ProbeCommand = { ...wheel, bounds: { x: 10, y: 450, width: 80, height: 20 } };
  assert.ok(validate("protocol", "ProbeCommand", part));
  const turn: ProbeWheel = { x: 10, y: 20, dx: 0, dy: 120 };
  assert.ok(validate("protocol", "ProbeWheel", turn));
  const choice: ProbeChoice = { keys: ["\uE015", "\uE007"], marks: 1 };
  assert.ok(validate("protocol", "ProbeChoice", choice));
  const fill: ProbeCommand = { type: "fill", node: "n1", text: "14:30", locale: "en-GB" };
  assert.ok(validate("protocol", "ProbeCommand", fill));
  const fillings: ProbeFilling[] = [{ keys: ["1", "4"] }, { takes: "14:30" }, {}];
  for (const f of fillings) assert.ok(validate("protocol", "ProbeFilling", f));
});

test("the locators, actions and checks describe schema-valid calls", () => {
  const row: Locator = { role: "row", contains: "ada@example.com" };
  const acts: Methods["act.perform"]["params"][] = [
    { session: "s1", intent: "check", locator: { role: "checkbox", contains: "terms" } },
    { session: "s1", intent: "uncheck", locator: { role: "checkbox", within: row } },
  ];
  for (const params of acts) assert.ok(validate("protocol", "ActPerformParams", params), JSON.stringify(params));
  const checks: Methods["assert.state"]["params"][] = [
    { session: "s1", locator: row, expect: { visible: true, checked: false, selected: true, current: false } },
    { session: "s1", locator: row, expect: { count: 2 } },
    { session: "s1", expect: { url: "/users?page=*" } },
  ];
  for (const params of checks) assert.ok(validate("protocol", "AssertStateParams", params), JSON.stringify(params));
  // @ts-expect-error a name is whole or in part, not both
  const both: Locator = { role: "row", name: "Ada", contains: "Ada" };
  assert.ok(!validate("protocol", "Locator", both));
});

test("ProbeHook types each handler by its command and reply", () => {
  // A compile-time check: a handler gets its own command type and must
  // answer with its reply type. The real dispatcher lives in the probes.
  const hook: ProbeHook = {
    version: 1,
    handlers: { hitTest: (c) => (c.x > 0 ? "n1" : null), register: () => null },
    call: () => null,
  };
  // @ts-expect-error snapshot must answer with a ProbeSnapshot
  hook.handlers.snapshot = () => "n1";
  assert.equal(hook.handlers.hitTest?.({ type: "hitTest", x: 1, y: 1 }), "n1");
});

test("the world types describe schema-valid declarations and tapes", () => {
  const world: World = {
    network: "gated",
    fixtures: {
      index: { match: { method: "GET", url: "http://127.0.0.1:*/timelines/index.json" }, response: { json: { runs: [] } } },
    },
    tapes: { dir: "tapes" },
    pass_through: ["localhost:*"],
    polls: [{ url: "http://127.0.0.1:*/poll" }],
    clock: { mode: "virtual", start: "2026-01-01T00:00:00Z" },
    seed: 7,
    device: { locale: "fr-FR", timezone: "Europe/Paris", viewport: { width: 800, height: 600 } },
    snapshots: { empty: { setup: "e2e/snapshots/empty.ts" } },
    snapshot: "empty",
    overrides: [{ tests: "npm:@spul/e2e::*", clock: { mode: "real" } }],
  };
  assert.ok(validate("world", "World", world));
  const tape: Tape = {
    version: 1,
    test: "t",
    recorded_at: "2026-12-20T15:00:00Z",
    entries: [{ request: { method: "GET", url: "https://x.test/" }, response: { status: 200, body: "ok" } }],
  };
  assert.ok(validate("world", "Tape", tape));
});

test("the network and clock body types describe schema-valid bodies", () => {
  const network: NetworkBody[] = [
    { phase: "request", request: "1", method: "GET", url: "https://x.test/" },
    {
      phase: "response",
      request: "1",
      method: "GET",
      url: "https://x.test/",
      status: 200,
      answered_by: { kind: "tape", tape: "e2e/tapes/a/b.json", entry: 0 },
    },
    { phase: "refused", request: "2", method: "GET", url: "https://y.test/" },
  ];
  for (const b of network) assert.ok(validate("timeline", "NetworkBody", b), JSON.stringify(b));
  const clock: ClockBody[] = [
    { kind: "start", mode: "virtual", wall: "2000-01-01T00:00:00Z", seed: 0 },
    { kind: "advance", from: 0, to: 5, reason: "next_timer", fired: 1 },
    { kind: "advance", from: 5, to: 9, reason: "settle", fired: 1 },
    { kind: "escaped", api: "Worker setTimeout" },
  ];
  for (const b of clock) assert.ok(validate("timeline", "ClockBody", b), JSON.stringify(b));
  const restored: SnapshotRestoredBody = {
    source: "spul",
    event: "snapshot.restored",
    name: "two-runs-one-failed",
    id: `sha256:${"ab".repeat(32)}`,
    state: `sha256:${"cd".repeat(32)}`,
    bytes: 1234,
  };
  assert.ok(validate("timeline", "SnapshotRestoredBody", restored));
  assert.ok(validate("timeline", "Event", { seq: 1, t: 0, stream: "action", run: "r1", body: restored }));
});

test("a session's end can say that its test failed", () => {
  for (const params of [{ session: "s1" }, { session: "s1", failed: true }]) {
    const end = request(4, "session.end", params);
    assert.ok(validate("protocol", "Request", end));
    assert.ok(validate("protocol", "SessionEndParams", end.params));
  }
});

test("clock requests and probe clock hooks are schema-valid", () => {
  const advance = request(4, "clock.advance", { session: "s1", to: "next_timer" });
  assert.ok(validate("protocol", "Request", advance));
  assert.ok(validate("protocol", "ClockAdvanceParams", advance.params));
  assert.ok(validate("protocol", "ClockAdvanceParams", request(5, "clock.advance", { session: "s1", ms: 250 }).params));
  assert.ok(validate("protocol", "SessionRef", request(6, "clock.now", { session: "s1" }).params));
  const commands: ProbeCommand[] = [{ type: "clock.advance", to_ms: 1000 }, { type: "clock.now" }];
  for (const c of commands) assert.ok(validate("protocol", "ProbeCommand", c), JSON.stringify(c));
  const state: ProbeClockState = { now_ms: 1000, fired: 1, pending: 0, next_due_ms: null };
  assert.ok(validate("protocol", "ProbeClockState", state));
  const config: ProbeClockConfig = { now_ms: 0, seed: 9 };
  assert.ok(validate("protocol", "ProbeClockConfig", config));
  const escaped: ProbeMessage = { type: "clock.escaped", api: "Worker setTimeout" };
  assert.ok(validate("protocol", "ProbeMessage", escaped));
});

test("a snapshot id is the hash of its key, as in Rust", async () => {
  const key = read(join(spec, "examples/protocol/SnapshotKey.two-runs.json")) as SnapshotKey;
  assert.equal(await snapshotId(key), "sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d");
  assert.notEqual(await snapshotId({ ...key, name: "other" }), await snapshotId(key));
});

test("snapshot requests and state are schema-valid", () => {
  const inputs = `sha256:${"ab".repeat(32)}`;
  const save = request(1, "snapshot.save", { session: "s1", name: "empty", setup: "e2e/snapshots/empty.ts", inputs });
  assert.ok(validate("protocol", "Request", save));
  assert.ok(validate("protocol", "SnapshotSaveParams", save.params));
  assert.ok(validate("protocol", "SnapshotRestoreParams", request(2, "snapshot.restore", { session: "s1", id: inputs }).params));
  const state: SnapshotState = {
    cookies: [{ name: "a", value: "b", domain: "x.test", path: "/", http_only: true, secure: true, same_site: "strict" }],
    origins: [{ origin: "https://x.test", local_storage: { k: "v" }, session_storage: {}, indexed_db: [] }],
  };
  assert.ok(validate("protocol", "SnapshotState", state));
});

test("timeline.diverge requests and replies are schema-valid", () => {
  const msg = request(9, "timeline.diverge", { run: "r9", baseline: "r7", max_bytes: 4096 });
  assert.ok(validate("protocol", "Request", msg));
  assert.ok(validate("protocol", "DivergeParams", msg.params));
  const replies: DivergeResult[] = [
    { run: "r9", baseline: "r7", outcome: "same", aligned: 4, same_inputs: true, bytes: 80 },
    {
      run: "r9",
      baseline: "r7",
      outcome: "diverged",
      aligned: 4,
      same_inputs: true,
      bytes: 300,
      first: {
        kind: "missing",
        line: "event 4 (log): the baseline logged a warning this run did not",
        counterpart: { seq: 4, t: 0, stream: "log", run: "r7", body: { level: "warn", text: "slow" } },
        frames: { baseline_after: { run: "r7", seq: 5, blob: `sha256:${"ab".repeat(32)}` } },
      },
      nondeterminism: {},
    },
  ];
  for (const r of replies) assert.ok(validate("protocol", "DivergeResult", r), JSON.stringify(r));
  const run: Run = {
    id: "r1",
    started_at: "2026-12-20T15:00:00Z",
    outcome: "pass",
    nondeterminism: [],
    test: "npm:@spul/e2e::t",
    commit: "5eeb30a0f1c3d6e2b9a4c7d8e1f2a3b4c5d6e7f8",
  };
  assert.ok(validate("timeline", "Run", run));
});

test("snapshot inputs fold in the device, clock and seed, as in Rust", async () => {
  const setup = `sha256:${"ab".repeat(32)}`;
  assert.equal(await snapshotInputs(setup, {}), "sha256:24001651b8ec4f10c819a99a2b48932c0e6c89ade65b2341287845bb57db7115");
  assert.equal(
    await snapshotInputs(setup, {
      device: { locale: "en-GB", timezone: "Europe/London", viewport: { width: 1280, height: 720, device_pixel_ratio: 1.5 } },
      clock: { mode: "virtual", start: "2026-01-01T09:00:00Z" },
      seed: 1234,
    }),
    "sha256:707ce5bedc6907ccf5bcbf2e33050c5205547b6e5a50716107111ef5c98038a2",
  );
  const start = "2026-01-01T09:00:00Z";
  assert.equal(await snapshotInputs(setup, { clock: { start, soon_ms: 300 } }), await snapshotInputs(setup, { clock: { start } }));
  const device = { locale: "en-GB", timezone: "Europe/London", viewport: { width: 1280, height: 720, device_pixel_ratio: 1.5 } };
  assert.equal(await snapshotInputs(setup, { device, clock: { start, soon_ms: 0 }, seed: 1234 }), "sha256:a62e133b3164162923a61aaa0d1004eed17ef20c343ed397d7f0274533614e30");
  const person: Device = {
    color_scheme: "dark",
    reduced_motion: true,
    user_agent: "Spul/1.0",
    touch: true,
    location: { latitude: 51.5, longitude: -0.12 },
    permissions: { geolocation: "granted", camera: "denied" },
  };
  assert.ok(validate("world", "Device", person));
  assert.equal(await snapshotInputs(setup, { device: person, headers: { "X-Tenant": "acme" } }), "sha256:d9753b7bd9dea50be6b91bf1932259ea882085551e06162f1e393549be54210c");
  assert.equal(await snapshotInputs(setup, { cookies: { consent: "all", Flag: "a=1, b" } }), "sha256:c0e5ed61000357c9f9087f0129c9b4b4aa5190d2275030676223fe94d93b3068");
});

test("trace ids derive from the seed and the cause, as in Rust", async () => {
  const a1 = await traceContext(0, "a1");
  assert.deepEqual(a1, { trace_id: "a21624277586e6a45bcb144877366f07", span_id: "fa0a615d3301a694" });
  assert.deepEqual(await traceContext(1234, "a7"), { trace_id: "b3d66dbcbdd898e39f0d0fa524616fef", span_id: "2ac45da375abd8c8" });
});

test("the service probe variables match the schema", () => {
  const schema = read(join(spec, "protocol.schema.json")) as { $defs: { ServiceProbeEnv: { const: string[] } } };
  assert.deepEqual([...SERVICE_PROBE_ENV], schema.$defs.ServiceProbeEnv.const);
});

test("the services types describe schema-valid tables, probe messages and events", () => {
  const config: ServicesConfig = {
    services: {
      cart: { start: ["node", "src/server.js"], runtime: "node", port: 4001, database: "checkout", periodic: [{ name: "retry", every_ms: 1000 }] },
      inventory: { start: ["./bin/inventory"], runtime: "other", port: 4003, ready: "/status" },
      shop: { start: ["bin/rails", "server"], runtime: "ruby", port: 3000, database: ["shop", "jobs", "cache"], workers: [["bin/jobs"]] },
    },
    slices: { checkout: { services: ["cart", "inventory"] } },
    databases: {
      checkout: { engine: "postgres", migrations: "db/migrations" },
      shop: { engine: "postgres", migrate: { command: ["bin/rails", "db:prepare"], inputs: ["db"] } },
      jobs: { engine: "redis" },
      cache: { engine: "redis", variable: "CACHE_URL" },
      orders: { engine: "mongodb", migrate: { command: ["npm", "run", "seed"], inputs: ["scripts/seed.js"] } },
      sessions: { engine: "mongodb", variable: "SESSIONS_URL" },
      notes: { engine: "sqlite", variable: "NOTES_DB", url: "{path}" },
      drafts: { engine: "sqlite", variable: "DRAFTS_URL", migrations: "db", also: { QUEUE_URL: "queue" } },
      stock: { engine: "mysql", url: "mysql+pymysql://{user}@{host}:{port}/{database}", migrations: "stock/migrations" },
      billing: { engine: "mariadb", migrate: { command: ["bin/rails", "db:prepare"], inputs: ["db"] } },
    },
  };
  assert.ok(validate("services", "ServicesConfig", config));
  const trace_id = "a21624277586e6a45bcb144877366f07";
  const messages: ServiceProbeMessage[] = [
    { type: "hello", protocol: 1, service: "cart", runtime_version: "node 22.4.0", pid: 10, token: "t", probe: "spul-probe-node 0.1.0" },
    { type: "work", items: [{ kind: "request", id: "POST /cart", trace_id }], next_due_ms: null },
    { type: "escaped", api: "worker_threads" },
    { type: "log", level: "info", text: "up" },
    { type: "record", origin: { process: "service:cart", trace_id }, body: { kind: "job", phase: "queued", queue: "emails", job: "send", id: "1" } },
    { type: "reply", id: 1, result: { now_ms: 0, fired: 0, pending: 0, next_due_ms: null } },
    { type: "reply", id: 2, error: "no" },
  ];
  for (const m of messages) assert.ok(validate("protocol", "ServiceProbeMessage", m), JSON.stringify(m));
  const commands: ServiceProbeCommand[] = [
    { type: "welcome", session: "s1", clock: "virtual", now_ms: 0, seed: 0, periodic: [] },
    { type: "clock.advance", id: 1, to_ms: 10 },
    { type: "clock.now", id: 2 },
  ];
  for (const c of commands) assert.ok(validate("protocol", "ServiceProbeCommand", c), JSON.stringify(c));
  const body: ServiceBody = { kind: "request", phase: "answered", method: "GET", path: "/cart", status: 200 };
  const event: Event = { seq: 0, t: 0, stream: "service", run: "r1", cause: "a1", origin: { process: "service:cart", trace_id }, body };
  assert.ok(validate("timeline", "Event", event));
  const diverged: DivergeResult = {
    run: "r9",
    baseline: "r7",
    outcome: "diverged",
    aligned: 3,
    same_inputs: false,
    bytes: 400,
    first: {
      kind: "changed",
      line: "the total differed",
      process: "browser",
      event,
      counterpart: { ...event, run: "r7" },
      causes: [{ process: "service:pricing", line: "a query returned 2 rows where it returned 1", seq: 2, baseline_seq: 2 }],
      frames: {},
    },
  };
  assert.ok(validate("protocol", "DivergeResult", diverged));
});

test("database inputs fold into a snapshot's inputs, as in Rust", async () => {
  const migrations = `sha256:${"ab".repeat(32)}`;
  const checkout = await databaseInputs(migrations, `sha256:${"cd".repeat(32)}`);
  assert.equal(checkout, "sha256:18d25bd7bf4b74c8bd703eb0f286c6269d7e58992e3c0472dd3181e9d6496713");
  assert.equal(await redisInputs(), "sha256:76425d09b2fce9a97e08c994d36b3b15c6d20db73a6476ebec80d20992683956");
  assert.equal(await engineInputs("mongodb", migrations), "sha256:39d2324d568155bc02031232f89f5c6ae6ccfa5814672ad3042d5311412f4b1c");
  assert.equal(await engineInputs("mongodb"), "sha256:737db473c43f44440f830b726e5554c2a83ea3e5e735c75ea31cc5c9d14e73b4");
  assert.equal(await engineInputs("mysql", migrations), "sha256:cd6c9a91e916e79edfa5e36c6d9b734d4bf4c58bea50b29be75f40f21e0541d8");
  assert.equal(await engineInputs("mariadb", migrations), "sha256:f5f5a6f8df477cb289f421f5ef5889c89cd0bfcbfd3d64b0c2f474d9cf661203");
  assert.equal(await engineInputs("sqlite", migrations), "sha256:4c4df4daba67da3fabf648dd11cd4167d88a44f76fd2247c09b00693734fb0bf");
  const audit = await databaseInputs(migrations);
  assert.equal(audit, "sha256:8ed8a1c34f4fa10522370a6e99a8b114ae888c34c6da5b7105e32f18cc227f0b");
  const inputs = "sha256:24001651b8ec4f10c819a99a2b48932c0e6c89ade65b2341287845bb57db7115";
  assert.equal(await foldDatabases(inputs, { checkout }), "sha256:0dcfde8d1b25ce45fda31855d775c5cd61554e414a8c6ffa712e4d01366682ba");
  assert.equal(await foldDatabases(inputs, { checkout, audit }), "sha256:24e8a63e3a3e004b943893868ff08c7833068aafc8f666dc75cf2b8ce18281c2");
});

test("contract.check and the world for services are schema-valid", () => {
  const check = request(12, "contract.check", { service: "pricing", direction: "receiver" });
  assert.ok(validate("protocol", "Request", check));
  assert.ok(validate("protocol", "ContractCheckParams", check.params));
  const world: World = {
    slice: "checkout",
    faults: [
      { kind: "latency", match: { url: "http://pricing/*", from: "cart" }, ms: 10 },
      { kind: "partition", between: ["browser", "cart"] },
      { kind: "answer", match: { url: "http://cart/*", from: "browser" }, status: 503, json: null, times: 1 },
    ],
    redact: { headers: ["authorization"], query: ["token"], fields: ["card.number"], fill: { authorization: "TOKEN" } },
    snapshots: { cart: { setup: "s.ts", databases: ["checkout"] } },
  };
  assert.ok(validate("world", "World", world));
});

test("every method has one MCP tool and one CLI command, as in Rust", () => {
  const schema = read(join(spec, "protocol.schema.json")) as {
    $defs: { BoundedMethods: { const: string[] }; Capability: { enum: string[] } };
  };
  const tools = new Set<string>();
  const commands = new Set<string>();
  for (const m of METHODS) {
    const tool = mcpToolName(m);
    assert.ok(validate("protocol", "McpToolName", tool), tool);
    assert.equal(methodOfMcpTool(tool), m);
    tools.add(tool);
    commands.add(cliCommand(m).join(" "));
  }
  assert.equal(tools.size, METHODS.length);
  assert.equal(commands.size, METHODS.length);
  assert.deepEqual(cliCommand("session.new"), ["session", "new"]);
  assert.equal(methodOfMcpTool("no_such_tool"), undefined);
  assert.deepEqual([...BOUNDED_METHODS], schema.$defs.BoundedMethods.const);
  assert.deepEqual([...CAPABILITIES], schema.$defs.Capability.enum);
});

test("agent methods are schema-valid", () => {
  const fork = request(13, "session.fork", { run: "r20", seq: 41, capabilities: ["promote"] });
  assert.ok(validate("protocol", "Request", fork));
  assert.ok(validate("protocol", "SessionForkParams", fork.params));
  assert.ok(validate("protocol", "SessionPromoteParams", request(14, "session.promote", { session: "s5", name: "t", language: "typescript" }).params));
  assert.ok(validate("protocol", "HandleReadParams", request(15, "handle.read", { handle: "h:r1.items" }).params));
  assert.ok(validate("protocol", "GraphGapsParams", request(16, "graph.gaps", { lists: ["unexercised"] }).params));
  assert.ok(validate("protocol", "SessionNewParams", request(17, "session.new", { capabilities: ["fork"] }).params));
});

test("platform, owner and lifecycle names match the schema", () => {
  const schema = read(join(spec, "protocol.schema.json")) as { $defs: Record<string, any> };
  assert.deepEqual([...OWNERS], schema.$defs.Owner.enum);
  assert.deepEqual([...LIFECYCLE_EVENTS], schema.$defs.Lifecycle.enum);
  assert.deepEqual([...PLATFORM_NAMES], schema.$defs.Platform.properties.name.enum);
  assert.deepEqual([...FORMS], schema.$defs.Platform.properties.form.enum);
  const open = request(18, "app.lifecycle", { session: "s2", event: "open_link", url: "checkout://cart" });
  assert.ok(validate("protocol", "Request", open));
  assert.ok(validate("protocol", "AppLifecycleParams", open.params));
});

test("the AGENTS.md block markers match the schema", () => {
  const schema = read(join(spec, "skills.schema.json")) as { $defs: { BlockMarkers: { const: string[] } } };
  assert.deepEqual([...BLOCK_MARKERS], schema.$defs.BlockMarkers.const);
});

test("a typed subagent is schema-valid", () => {
  const subagent: Subagent = {
    name: "spul-gap-closer",
    description: "Closes gaps.",
    prompt: "Close one gap.",
    skills: ["spul-close-gap"],
    methods: ["graph.gaps", "session.fork", "session.promote"],
    capabilities: ["fork", "promote"],
    started_by: "agent",
  };
  assert.ok(validate("skills", "Subagent", subagent));
});

test("budget units and gates match the schema", () => {
  const schema = read(join(spec, "performance.schema.json")) as { $defs: Record<string, { enum: string[] }> };
  assert.deepEqual([...BUDGET_UNITS], schema.$defs.Unit!.enum);
  assert.deepEqual([...BUDGET_GATES], schema.$defs.Gate!.enum);
});

test("typed budgets and results are schema-valid", () => {
  const config: BudgetsConfig = {
    budgets: {
      "session-start": { measures: "New session on a warm browser", on: ["chrome"], unit: "ms", gate: "compared", limit: 150, blocks: false },
      "browser-starts": { measures: "Browser starts per test", sample: "checkout", on: ["chrome", "firefox"], unit: "count", gate: "exact", limit: { chrome: 1, firefox: 1 } },
    },
  };
  assert.ok(validate("performance", "BudgetsConfig", config));
  const result: BudgetResult = {
    budget: "session-start",
    value: 139,
    unit: "ms",
    samples: 20,
    spread: { p25: 136, p75: 144 },
    commit: "ab".repeat(20),
    measured_at: "2026-12-24T03:00:00Z",
    machine: { runner: "local", processor: "Example CPU", cores: 4, memory_bytes: 16e9, os: "Ubuntu 24.04", arch: "x86_64" },
    platform: { name: "web", browser: "chrome", version: "159.0" },
  };
  assert.ok(validate("performance", "Result", result));
});
