// @live spul-daemon: starts a real Spul daemon, or uses the one that runs the suite.
// Runs the shop's suite against one stack's shop. The daemon serves the
// repository's root, so the root spul.toml says what world the stack's tests
// run in: which services are the shop, and the database it starts from.
//
// Without SPUL_BIN the suite is skipped. A tool error is reported as a TODO
// naming it, never as a pass or a fail of the shop.
import { AsyncLocalStorage } from "node:async_hooks";
import type { ChildProcess } from "node:child_process";
import { rmSync } from "node:fs";
import { after, before, test as nodeTest, type TestContext } from "node:test";
import { resolve } from "node:path";
import { Session, SpulClient, type Methods } from "../../../client/ts/src/index.ts";
import { onInputs, startDaemon, stopDaemon, suiteDaemon } from "../../../e2e/src/daemon.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "../../../e2e/src/outcome.ts";
import { copyWith, type Bug } from "./bug.ts";
import { Shop } from "./shop.ts";

/** One stack's shop. */
export interface Stack {
  /** The package its tests are in, as spul.toml's [world] names them. */
  package: string;
  /** Where the shop is in the world. */
  url: string;
}

const repo = resolve(import.meta.dirname, "../../..");
const skip = process.env["SPUL_BIN"] ? false : "set SPUL_BIN to run the shop's suite through Spul";
const running = new AsyncLocalStorage<string>();
let session: Session | undefined;

/** A suite test. A tool error marks it TODO with the tool error's detail. */
export function test(name: string, fn: (t: TestContext) => Promise<void>): void {
  nodeTest(name, { skip }, async (t) => {
    try {
      await running.run(name, () => fn(t));
      await finish();
    } catch (error) {
      const detail = toolErrorOf(error);
      if (detail === undefined) {
        const evidence = session && (await evidenceOf(session).catch(() => undefined));
        if (evidence) t.diagnostic(evidenceNote(evidence, repo));
        throw error;
      }
      t.diagnostic(`tool_error: ${detail}`);
      t.todo(`tool_error: ${detail}`);
    } finally {
      // What failed is known by now: this only makes way for the next test.
      await finish().catch((error: unknown) => t.diagnostic(`the session did not end: ${String(error)}`));
    }
  });
}

/** Ends the running test's session, if it has one. The shop's services have
 * fixed ports, so one test's make way for the next's. */
async function finish(): Promise<void> {
  const ending = session;
  session = undefined;
  await ending?.end();
}

/** A stack's shop, for the tests of one file. */
export interface Opener {
  /** Opens the shop, at `path`, for the running test. */
  (path?: string): Promise<Shop>;
  /** The same shop with a bug in it, in a repository of its own. */
  withBug(bug: Bug): Promise<Shop>;
  /** Ends the running session before the test does, and gives its run. */
  finish(): Promise<string>;
  /** Where two finished runs first differ, if they do. */
  compare(run: string, baseline: string): Promise<Methods["timeline.diverge"]["result"]>;
}

/** Registers the suite's setup and teardown, and returns how to open the
 * stack's shop. */
export function opener(stack: Stack): Opener {
  const children: ChildProcess[] = [];
  const clients: SpulClient[] = [];
  const copies: string[] = [];
  let client: SpulClient | undefined;

  before(async () => {
    if (!skip) client = await SpulClient.connect(await suiteDaemon(repo, children));
  });
  after(async () => {
    for (const each of [client, ...clients]) each?.close();
    // Windows keeps the directory a daemon runs in until it has ended.
    await Promise.all(children.map(stopDaemon));
    // What it started can hold it for a moment more.
    for (const dir of copies) rmSync(dir, { recursive: true, maxRetries: 10, retryDelay: 100 });
  });

  const open = async (caller: SpulClient, path: string) => {
    const title = running.getStore();
    if (title === undefined) throw new Error("open the shop inside a suite test");
    session = await Session.start(caller, onInputs({ test: `${stack.package}::${title}` }));
    const shop = new Shop(session, stack.url);
    await shop.visit(path);
    return shop;
  };
  return Object.assign((path = "/") => open(client!, path), {
    async withBug(bug: Bug) {
      const dir = copyWith(repo, bug);
      copies.push(dir);
      const other = await SpulClient.connect(await startDaemon(process.env["SPUL_BIN"]!, children, { cwd: dir }));
      clients.push(other);
      return open(other, "/");
    },
    async finish() {
      const { run } = session!;
      await finish();
      return run!;
    },
    compare: (run: string, baseline: string) => client!.call("timeline.diverge", { run, baseline }),
  });
}
