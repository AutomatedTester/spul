// Runs each test of the samples' suite in a session of its own, on the slice
// that spul.toml gives it. Without SPUL_BIN the suite is skipped. A tool error
// is reported as a TODO that names it, never as a pass or a fail of a sample.
import type { ChildProcess } from "node:child_process";
import { resolve } from "node:path";
import { after, afterEach, before, test as nodeTest } from "node:test";
import { Session, SpulClient } from "../../../../client/ts/src/index.ts";
import { onInputs, stopDaemon, suiteDaemon } from "../../../../e2e/src/daemon.ts";
import { evidenceNote, evidenceOf, toolErrorOf } from "../../../../e2e/src/outcome.ts";

const repo = resolve(import.meta.dirname, "../../../..");
const skip = process.env["SPUL_BIN"] ? false : "set SPUL_BIN to run the samples' suite through Spul";

export type Test = (name: string, fn: (session: Session) => Promise<void>) => void;

/** Declares tests that each run in a new session with no browser. */
export function suite(): Test {
  const children: ChildProcess[] = [];
  let client: SpulClient | undefined;
  let session: Session | undefined;

  before(async () => {
    if (!skip) client = await SpulClient.connect(await suiteDaemon(repo, children));
  });
  afterEach(async () => {
    const ending = session;
    session = undefined;
    await ending?.end();
  });
  after(async () => {
    client?.close();
    await Promise.all(children.map(stopDaemon));
  });

  return (name, fn) =>
    nodeTest(name, { skip }, async (t) => {
      try {
        session = await Session.start(client!, onInputs({ test: `@spul/samples::${name}`, client: "none" }));
        await fn(session);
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
