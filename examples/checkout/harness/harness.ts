// Runs the checkout's suite through a real Spul daemon: the one that runs
// the suite, or else `$SPUL_BIN up` (e2e/src/daemon.ts). It serves the
// repository's root, so the root spul.toml's [world] applies: the network
// is gated, the web client's page and script come from fixtures over
// dist/web, and everything it asks the cart service for comes from the
// test's tape in tapes/. No service runs, except for the
// tests of apiSuite, which run both: with no browser, or behind the page.
// Its openSeeded, startUnprobed and startTraced start another daemon, on a
// copy of the repository made of links: with a bug in a database, without
// pricing's probe, or with OpenTelemetry in its place.
//
// SPUL_RECORD_TAPES=1 (npm run record) records the tapes instead. A daemon
// that records sets it for the scripts its test.run runs, so those record
// too. The suite's daemon records when it finds it: it starts the services
// of the slice each test's world names behind it, and writes the test's
// tape when its session ends.
// A slice cannot hold a snapshot's databases yet, so for the test that
// starts from one the harness runs the services itself.
//
// Without SPUL_BIN the suite is skipped. A tool error is reported as a
// TODO naming it, never as a pass or a fail of the checkout.
import { AsyncLocalStorage } from "node:async_hooks";
import { after, afterEach, before, test as nodeTest, type TestContext } from "node:test";
import type { ChildProcess } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { SpulClient, Session, type Caller, type Methods, type SessionSnapshot } from "../../../client/ts/src/index.ts";
import { onInputs, startDaemon, stopDaemon, suiteDaemon } from "../../../e2e/src/daemon.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "../../../e2e/src/outcome.ts";
import { Checkout } from "./checkout.ts";
import { startApp, type App } from "./app.ts";
import { link } from "./project.ts";

const bin = process.env["SPUL_BIN"];
const recording = process.env["SPUL_RECORD_TAPES"] === "1";
/** Where the client opens when tapes answer it: an origin nothing serves. */
const TAPED = "http://checkout.test/";
/** Where it opens when the cart serves it, running behind the page. */
const SERVED = "http://cart/";
/** The repository whose spul.toml declares the world. */
const repo = resolve(import.meta.dirname, "../../..");
const skip = bin ? false : "set SPUL_BIN to run the checkout's suite through Spul";
const skipTapeless = skip || (recording && "it has no tape to record");

const running = new AsyncLocalStorage<string>();
let opened: Session | undefined;

/** A suite test. A tool error marks it TODO with the tool error's detail. */
export function test(name: string, fn: (t: TestContext) => Promise<void>): void {
  suiteTest(skip, name, fn);
}

/** The same, of what needs no tape, so that none is recorded: a browser in
 * front of all the services, a service's contracts, and an agent following a
 * skill in a project of its own. */
export function tapelessTest(name: string, fn: (t: TestContext) => Promise<void>): void {
  suiteTest(skipTapeless, name, fn);
}

function suiteTest(skip: string | false, name: string, fn: (t: TestContext) => Promise<void>): void {
  nodeTest(name, { skip }, async (t) => {
    opened = undefined;
    try {
      await running.run(name, () => fn(t));
    } catch (error) {
      const detail = toolErrorOf(error);
      if (detail === undefined) {
        const evidence = opened && (await evidenceOf(opened).catch(() => undefined));
        if (evidence) t.diagnostic(evidenceNote(evidence, repo));
        throw error;
      }
      t.diagnostic(`tool_error: ${detail}`);
      t.todo(`tool_error: ${detail}`);
    }
  });
}

/** What a finished run says of itself. */
export interface RunInfo {
  outcome: string;
  nondeterminism?: string[];
}

function runInfo(run: string): RunInfo {
  return JSON.parse(readFileSync(resolve(repo, "target/spul/timelines/runs", run, "run.json"), "utf8")) as RunInfo;
}

/** Ends a session that records, and fails its test if its tape could not be
 * written: only the session's run says so. */
async function recorded(session: Session): Promise<void> {
  await session.end();
  if (runInfo(session.run!).outcome === "tool_error") throw new Error(`run ${session.run} did not record its tape: see its log with spul query`);
}

const daemonAt = (cwd: string, children: ChildProcess[]): Promise<string> => startDaemon(bin!, children, { cwd });

/** The migration `openSeeded` adds: last, as they apply in name order. */
const SEEDED = "999_seeded.sql";

/** Makes the empty directory `dir` a repository like this one, but for
 * `now` in place of `was` in its spul.toml: everything else is a link to
 * the real thing, its recorded runs included. */
function linkRepo(dir: string, was: string, now: string): void {
  for (const entry of readdirSync(repo)) {
    if (entry !== "spul.toml") link(join(repo, entry), join(dir, entry));
  }
  const config = readFileSync(join(repo, "spul.toml"), "utf8");
  if (!config.includes(was)) throw new Error(`spul.toml does not say ${was}`);
  writeFileSync(join(dir, "spul.toml"), config.replace(was, () => now));
}

/** The same with `sql` as pricing's last migration. */
function seedRepo(dir: string, sql: string): void {
  const migrations = "examples/checkout/db/pricing/migrations";
  cpSync(join(repo, migrations), join(dir, "seeded-migrations"), { recursive: true });
  writeFileSync(join(dir, "seeded-migrations", SEEDED), sql);
  linkRepo(dir, `"${migrations}"`, '"seeded-migrations"');
}

/** A caller that remembers the snapshot each new session reports. */
class Watching implements Caller {
  readonly #inner: Caller;
  snapshot: SessionSnapshot | undefined;
  constructor(inner: Caller) {
    this.#inner = inner;
  }
  async call(method: string, params: unknown): Promise<any> {
    const result = await (this.#inner.call as (m: string, p: unknown) => Promise<any>)(method, params);
    if (method === "session.new") this.snapshot = result.snapshot;
    return result;
  }
}

/** A snapshot's setup function: builds its browser state in `session`,
 * with the checkout at `base`. */
export type Setup = (checkout: Checkout, base: string) => Promise<void>;

/** Registers the suite's setup and teardown, and returns how to open the
 * checkout for the running test. */
export function checkoutSuite(): () => Promise<Checkout> {
  const children: ChildProcess[] = [];
  const sessions: Session[] = [];
  /** The services the harness runs for the running test, when recording. */
  let app: App | undefined;
  const stopApp = async () => {
    const stopping = app;
    app = undefined;
    await stopping?.stop().catch((error: unknown) => console.error("the checkout did not stop:", error));
  };
  let client: SpulClient | undefined;
  let caller: Watching | undefined;

  before(async () => {
    if (skip) return;
    client = await SpulClient.connect(await suiteDaemon(repo, children));
    caller = new Watching(client);
  });

  // Each recorded test gets fresh services, stopped when it ends.
  afterEach(async () => {
    try {
      if (recording && opened) await recorded(opened);
    } finally {
      await stopApp();
    }
  });

  after(async () => {
    try {
      for (const session of sessions) await session.end().catch(() => undefined);
      client?.close();
      await stopApp();
    } finally {
      await Promise.all(children.map(stopDaemon));
    }
  });

  return async () => {
    const title = running.getStore();
    if (title === undefined) throw new Error("open the checkout inside a suite test");
    const options = onInputs({ test: `@spul/checkout::${title}` });
    let base = TAPED;
    if (recording && title.startsWith("client: ")) {
      base = SERVED;
    } else if (recording) {
      app = await startApp();
      base = app.url;
    }
    let session = await Session.start(caller!, options);
    sessions.push(session);
    opened = session;
    const snapshot = caller!.snapshot;
    if (snapshot && !snapshot.restored) {
      // This session only builds the snapshot the test starts from: build
      // it, save it, and start the test's own session restored from it.
      await (await setupOf(snapshot.setup))(new Checkout(session), base);
      await caller!.call("snapshot.save", { session: session.id, name: snapshot.name, setup: snapshot.setup, inputs: snapshot.inputs });
      await session.end();
      session = await Session.start(caller!, options);
      sessions.push(session);
      opened = session;
    }
    await session.open(base);
    return new Checkout(session);
  };
}

export interface ApiSuite {
  /** Starts the running test's session: no browser, the slice its world
   * names in the root spul.toml, and databases of its own. The services
   * listen on their declared ports, so a test that starts a second one
   * finishes the first. */
  start(): Promise<Session>;
  /** Starts the running test's session in a browser, with the services its
   * world names behind the page, and opens the client the cart serves. */
  open(): Promise<Checkout>;
  /** The same, with `sql` applied to pricing's database after its
   * migrations: a bug the test puts there on purpose. */
  openSeeded(sql: string): Promise<Checkout>;
  /** `start`, with pricing run without its probe (`probe = false`). */
  startUnprobed(): Promise<Session>;
  /** The same, with pricing run under OpenTelemetry's own launcher, as a
   * service that uses it already would be. */
  startTraced(): Promise<Session>;
  /** Whether what `service` answers (receiver), or asks other services
   * (sender), still has the shape the tapes hold. */
  contract(service: string, direction: Methods["contract.check"]["params"]["direction"]): Promise<Methods["contract.check"]["result"]>;
  /** Ends the running session, before the test does. */
  finish(): Promise<void>;
  /** The same, and gives what its run says. */
  finished(): Promise<RunInfo>;
  /** Where two finished runs first differ, if they do. */
  compare(run: string, baseline: string): Promise<Methods["timeline.diverge"]["result"]>;
}

/** Pricing under OpenTelemetry, in spul.toml. Its launcher starts the service
 * in its own place, which on Windows means that it ends and leaves a new
 * process that Spul knows nothing of. There pricing turns on what the
 * launcher would have. */
const TRACED_PRICING = [
  "[services.pricing]",
  "probe = false",
  process.platform === "win32"
    ? `start = [".venv/bin/python", "-c", "import opentelemetry.instrumentation.auto_instrumentation as auto, runpy; auto.initialize(); runpy.run_module('pricing', run_name='__main__')"]`
    : 'start = [".venv/bin/opentelemetry-instrument", ".venv/bin/python", "-m", "pricing"]',
].join("\n");

/** Registers setup and teardown for tests of the services' API. */
export function apiSuite(): ApiSuite {
  const children: ChildProcess[] = [];
  /** The repositories made of links, and clients of their daemons. */
  const dirs: string[] = [];
  const clients: SpulClient[] = [];
  let client: SpulClient | undefined;
  let session: Session | undefined;

  before(async () => {
    if (!skip) client = await SpulClient.connect(await suiteDaemon(repo, children));
  });
  const finish = async () => {
    const ending = session;
    session = undefined;
    if (ending) await (recording ? recorded(ending) : ending.end());
  };
  afterEach(finish);
  after(async () => {
    client?.close();
    for (const client of clients) client.close();
    // Windows keeps the directory a daemon runs in until it has ended.
    await Promise.all(children.map(stopDaemon));
    // What it started can hold it for a moment more.
    for (const dir of dirs) rmSync(dir, { recursive: true, maxRetries: 10, retryDelay: 100 });
  });

  const begin = async (browserless: boolean, caller = client!) => {
    const title = running.getStore();
    if (title === undefined) throw new Error("start the session inside a suite test");
    const options = onInputs({ test: `@spul/checkout::${title}`, ...(browserless ? { client: "none" as const } : {}) });
    session = await Session.start(caller, options);
    opened = session;
    return session;
  };
  const inBrowser = async (caller?: SpulClient) => {
    const session = await begin(false, caller);
    await session.open(SERVED);
    return new Checkout(session);
  };
  /** A client of a new daemon, on a repository that `make` fills. */
  const elsewhere = async (make: (dir: string) => void) => {
    const dir = mkdtempSync(join(tmpdir(), "checkout-linked-"));
    dirs.push(dir);
    make(dir);
    const client = await SpulClient.connect(await daemonAt(dir, children));
    clients.push(client);
    return client;
  };
  const pricing = '[services.pricing]\nstart = [".venv/bin/python", "-m", "pricing"]';
  let unprobed: Promise<SpulClient> | undefined;
  let traced: Promise<SpulClient> | undefined;
  return {
    start: () => begin(true),
    async startUnprobed() {
      unprobed ??= elsewhere((dir) => linkRepo(dir, "[services.pricing]\n", "[services.pricing]\nprobe = false\n"));
      return begin(true, await unprobed);
    },
    async startTraced() {
      traced ??= elsewhere((dir) => linkRepo(dir, pricing, TRACED_PRICING));
      return begin(true, await traced).catch((error: unknown) => {
        // OpenTelemetry comes with pricing's test extra. Without it pricing
        // does not start: as a tool error that would only be a TODO, and
        // nobody would notice that no span is checked any more.
        const detail = toolErrorOf(error);
        if (detail && /cannot start service pricing|service pricing exited/.test(detail)) throw new Error(`pricing did not start under OpenTelemetry (spul build py:checkout-pricing installs it): ${detail}`);
        throw error;
      });
    },
    open: () => inBrowser(),
    async openSeeded(sql) {
      return inBrowser(await elsewhere((dir) => seedRepo(dir, sql))).catch((error: unknown) => {
        // The test's own SQL is wrong, so the test fails: as a tool error it
        // would only be a TODO, and stop checking anything unnoticed.
        const detail = toolErrorOf(error);
        if (detail?.includes(SEEDED)) throw new Error(`the seeded SQL did not apply: ${detail}`);
        throw error;
      });
    },
    contract: (service, direction) => client!.call("contract.check", { service, direction }),
    finish,
    async finished() {
      const { run } = session!;
      await finish();
      return runInfo(run!);
    },
    compare: (run, baseline) => client!.call("timeline.diverge", { run, baseline }),
  };
}

/** The setup function a snapshot names: a module relative to the
 * repository's spul.toml, then `#` and its export. */
async function setupOf(setup: string): Promise<Setup> {
  const [path, name = "default"] = setup.split("#") as [string, string?];
  const module = (await import(pathToFileURL(resolve(repo, path)).href)) as Record<string, unknown>;
  const fn = module[name];
  if (typeof fn !== "function") throw new Error(`${setup} is not a setup function`);
  return fn as Setup;
}
