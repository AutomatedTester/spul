// Starts what the e2e suite talks to, picked by SPUL_E2E_DAEMON:
//
//   unset or "sim"   the simulated daemon over testdata/timelines (default)
//   "mock"           the Rust mock protocol server (needs SPUL_BIN); its
//                    canned answers check that every call is well formed
//   "spul"          a real daemon in this repository: the one that
//                    runs the suite, or else `$SPUL_BIN up`
//                    (daemon.ts). It runs each test in the [world] the
//                    repository's spul.toml declares and records into its
//                    target/spul/timelines; it drives Chrome over BiDi with
//                    SPUL_CHROMEDRIVER (or chromedriver on PATH), like
//                    Spul's own browser tests
//   ws://host:port   a running daemon; the live view URL
//                    comes from SPUL_LIVEVIEW_URL, or a local server is started
//
// With "spul", the live view's data comes from the tapes in e2e/tapes: no
// live view server runs, and the view is opened at an origin nothing
// serves. SPUL_RECORD_TAPES=1, which a daemon started with --record-tapes
// sets for the scripts its test.run runs, records them instead: the suite's
// daemon records when it finds it, and a local live view server answers.
//
// Each test gets its own session, named after the test, and opens the live
// view at a deep link. The session ends when the test does, so its browser
// is gone before the next test starts one. A test whose world names a
// snapshot starts from it: when nothing has saved it yet, its first session
// builds it with the snapshot's setup function (in e2e/snapshots), saves it
// and ends, and the test runs in a second session that Spul restores from it.
// Tests come from this module's test(): a tool error is reported as a TODO
// naming the tool error, never as a pass or a fail of the live view.
import { AsyncLocalStorage } from "node:async_hooks";
import { after, before, test as nodeTest, type TestContext } from "node:test";
import type { ChildProcess } from "node:child_process";
import { join, resolve } from "node:path";
import { SpulClient, Session, startReady, type Caller } from "../../client/ts/src/index.ts";
import { startServer, type RunningServer } from "../../liveview/src/server.ts";
import { onInputs, startDaemon, stopDaemon, suiteDaemon } from "./daemon.ts";
import { LiveView } from "./liveview.ts";
import { SimDaemon, TIMELINES } from "./sim.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "./outcome.ts";

const target = process.env["SPUL_E2E_DAEMON"] ?? "sim";
const bin = process.env["SPUL_BIN"];
const recording = target === "spul" && process.env["SPUL_RECORD_TAPES"] === "1";
/** Where the view opens when tapes answer it: an origin nothing serves. */
const TAPED_VIEW = "http://liveview.test/";

const skip =
  (target === "mock" || target === "spul") && !bin ? `set SPUL_BIN to run the suite against ${target}` : false;

/** A suite test. Skipped when the chosen daemon is unavailable; a tool error
 * marks it TODO with the tool error's detail instead of failing it. */
export function test(name: string, fn: (t: TestContext) => Promise<void>): void {
  nodeTest(name, { skip }, async (t) => {
    current = undefined;
    const mine: Session[] = [];
    try {
      await running.run({ title: name, sessions: mine }, () => fn(t));
    } catch (error) {
      const detail = toolErrorOf(error);
      if (detail === undefined) {
        // The app's failure: say where its frame and tree are.
        const last = openedNow();
        const evidence = last && (await evidenceOf(last.session).catch(() => undefined));
        if (evidence) t.diagnostic(evidenceNote(evidence, last?.dir));
        throw error;
      }
      t.diagnostic(`tool_error: ${detail}`);
      t.todo(`tool_error: ${detail}`);
    } finally {
      // After the evidence is read: ending the session finishes its run.
      await endSessions(mine);
    }
  });
}

/** Every session opened and not yet ended, whichever test opened it. */
const live = new Set<Session>();

/** Ends those of `sessions` not yet ended. The run records how it ended;
 * the test's result is its checks'. */
async function endSessions(sessions: Iterable<Session>): Promise<void> {
  for (const session of [...sessions]) {
    if (!live.delete(session)) continue;
    await session.end().catch(() => undefined);
  }
}

/** The suite test whose code is running: its title, and the sessions it
 * opened, which end when it does. A test that timed out ends its own when
 * its code settles, never another test's. */
const running = new AsyncLocalStorage<{ title: string; sessions: Session[] }>();

/** What session.new is told about the running test: its name as Spul
 * records the test's result (`@spul/e2e::<title>`), so the session's run
 * is the run of that test. Outside a suite test, nothing. */
export function sessionOptions(): { test?: string } {
  const title = running.getStore()?.title;
  return title === undefined ? {} : { test: `@spul/e2e::${title}` };
}

/** The session the running test opened, and the repository its daemon
 * records in, when the suite started that daemon. */
let current: { session: Session; dir: string | undefined } | undefined;
const openedNow = () => current;

/** The repository a real daemon runs in: its spul.toml declares the
 * world, and its timelines are where `spul ci` and `spul view` look. */
const repo = resolve(import.meta.dirname, "../..");

export interface Opened {
  view: LiveView;
  session: Session;
}

/** Registers the suite's setup and teardown, and returns how to open the view. */
export function liveViewSuite(): (link?: { run?: string; event?: number }) => Promise<Opened> {
  const children: ChildProcess[] = [];
  let caller: Caller | undefined;
  let client: SpulClient | undefined;
  let server: RunningServer | undefined;
  let base = "http://liveview.sim/";

  before(async () => {
    if (skip) return;
    if (target === "sim") {
      caller = new SimDaemon();
      return;
    }
    const url =
      target === "mock" ? await startDaemon(bin!, children, { command: "mock-server" })
      : target === "spul" ? await suiteDaemon(repo, children)
      : target;
    client = await SpulClient.connect(url);
    caller = client;
    const given = process.env["SPUL_LIVEVIEW_URL"];
    if (given) base = given;
    else if (target === "spul" && !recording) base = TAPED_VIEW;
    else {
      const assets = join(import.meta.dirname, "../../liveview/dist");
      server = await startServer({ timelines: TIMELINES, assets, host: "127.0.0.1", port: 0 });
      base = server.url;
    }
  });

  after(async () => {
    try {
      // Sessions opened outside a test, or by a test that never settled.
      await endSessions(live);
      client?.close();
      await server?.close();
    } finally {
      await Promise.all(children.map(stopDaemon));
    }
  });

  return async (link = {}) => {
    const dir = target === "spul" ? repo : undefined;
    let failing = false;
    const started = async (): Promise<Session> => {
      const session = await Session.start(caller!, onInputs(sessionOptions()));
      live.add(session);
      running.getStore()?.sessions.push(session);
      current = { session, dir };
      return session;
    };
    const session = await startReady(started, {
      root: repo,
      given: (session) => [session, base],
      // One that failed is left to end with the test, after its evidence is
      // read.
      end: async (ending) => {
        if (!failing) await endSessions([ending]);
      },
      note: () => { failing = true; },
    });
    const params = new URLSearchParams();
    if (link.run) params.set("run", link.run);
    if (link.event !== undefined) params.set("event", String(link.event));
    const hash = params.size > 0 ? `#${params.toString()}` : "";
    await session.open(base + hash);
    return { view: new LiveView(session), session };
  };
}
