// Runs each test of the samples' suite in a session of its own, on the slice
// that spul.toml gives it. Without SPUL_BIN the suite is skipped. A tool error
// is reported as a TODO that names it, never as a pass or a fail of a sample.
import type { ChildProcess } from "node:child_process";
import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { after, afterEach, before, test as nodeTest } from "node:test";
import { Session, SpulClient, type Methods } from "../../../../client/ts/src/index.ts";
import { onInputs, startDaemon, stopDaemon, suiteDaemon } from "../../../../e2e/src/daemon.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "../../../../e2e/src/outcome.ts";
import { copyWith, type Bug } from "../../../../examples/shop/suite/bug.ts";

const repo = resolve(import.meta.dirname, "../../../..");
const skip = process.env["SPUL_BIN"] ? false : "set SPUL_BIN to run the samples' suite through Spul";

/** The runs of one test, for one that compares two. */
export interface Runs {
  /** Ends the running session before the test does, and gives its run. */
  finish(): Promise<string>;
  /** A session on a copy of the sample that has a bug. */
  withBug(bug: Bug): Promise<Session>;
  /** Where two finished runs first differ, if they do. */
  compare(run: string, baseline: string): Promise<Methods["timeline.diverge"]["result"]>;
}

export type Test = (name: string, fn: (session: Session, runs: Runs) => Promise<void>) => void;

/** Declares tests that each run in a new session with no browser. */
export function suite(): Test {
  const children: ChildProcess[] = [];
  const clients: SpulClient[] = [];
  const copies: string[] = [];
  let client: SpulClient | undefined;
  let session: Session | undefined;

  before(async () => {
    if (!skip) client = await SpulClient.connect(await suiteDaemon(repo, children));
  });
  const finish = async () => {
    const ending = session;
    session = undefined;
    await ending?.end();
  };
  afterEach(finish);
  after(async () => {
    for (const each of [client, ...clients]) each?.close();
    // Windows keeps the directory a daemon runs in until it has ended, and
    // what it started can hold it for a moment more.
    await Promise.all(children.map(stopDaemon));
    for (const dir of copies) rmSync(dir, { recursive: true, maxRetries: 10, retryDelay: 100 });
  });

  return (name, fn) =>
    nodeTest(name, { skip }, async (t) => {
      const start = (on: SpulClient) => Session.start(on, onInputs({ test: `@spul/samples::${name}`, client: "none" }));
      const runs: Runs = {
        async finish() {
          const { run } = session!;
          await finish();
          return run!;
        },
        async withBug(bug) {
          const dir = copyWith(repo, bug);
          copies.push(dir);
          const other = await SpulClient.connect(await startDaemon(process.env["SPUL_BIN"]!, children, { cwd: dir }));
          clients.push(other);
          return (session = await start(other));
        },
        compare: (run, baseline) => client!.call("timeline.diverge", { run, baseline }),
      };
      try {
        session = await start(client!);
        await fn(session, runs);
      } catch (error) {
        const detail = toolErrorOf(error);
        if (detail === undefined) {
          const evidence = session && (await evidenceOf(session).catch(() => undefined));
          if (evidence) t.diagnostic(evidenceNote(evidence, repo));
          throw error;
        }
        t.diagnostic(`tool_error: ${detail}`);
        t.todo(`tool_error: ${detail}`);
      }
    });
}
