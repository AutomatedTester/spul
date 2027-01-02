// Starting a test from the snapshot its world names (spec/world.md,
// "Starting a test from a snapshot"). Spul says what each new session is for:
// building the snapshot, checking it, or the test. The functions for the
// first two are the project's, named in its spul.toml.
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { toolErrorOf } from "./errors.ts";
import { SpulToolError, type Session } from "./session.ts";

export interface SnapshotOptions {
  /** The directory with the project's spul.toml, which its functions' paths
   * start from. The nearest one above this process when absent. */
  root?: string;
  /** What a setup or check function is called with: the session, unless this
   * says otherwise. */
  given?: (session: Session) => unknown[];
  /** Ends a session that was not the test's own. `failed` says that one of
   * the project's functions failed in it, and not for an error of Spul's. */
  end?: (session: Session, failed: boolean) => Promise<unknown>;
}

/** The session to run a test in, from `start`, which starts one for it. When
 * its snapshot is not there yet, or nothing has checked it, this calls the
 * project's functions for that first, each in a session of its own. What they
 * throw is thrown here, once Spul has been told. */
export async function startReady(start: () => Promise<Session>, options: SnapshotOptions = {}): Promise<Session> {
  const done = new Set<string>();
  for (;;) {
    const session = await start();
    const snapshot = session.snapshot;
    const work = snapshot?.restored === false ? "setup" : snapshot?.check !== undefined ? "check" : undefined;
    if (snapshot === undefined || work === undefined) return session;
    const end = options.end ?? ((session: Session) => session.end());
    const named = work === "setup" ? snapshot.setup : snapshot.check!;
    let failed = false;
    try {
      // An edit meanwhile makes it another snapshot, with work of its own.
      const what = `${work} ${snapshot.id}`;
      if (done.has(what)) {
        throw new SpulToolError(`snapshot ${snapshot.name}: its ${work} ${named} ran, but the test's session did not start from it`);
      }
      done.add(what);
      const run = await load(snapshot.name, named, options.root);
      try {
        await run(...(options.given?.(session) ?? [session]));
      } catch (error) {
        // An error of Spul's says nothing about the app: the next session
        // that wants the snapshot tries again.
        if (toolErrorOf(error) === undefined) {
          failed = true;
          await session.reportSnapshot(oneLine(error)).catch(() => undefined);
          // The test did not run, so its failure has to say what did.
          if (error instanceof Error) {
            error.message = `snapshot ${snapshot.name}: its ${work} ${named} failed: ${error.message}`;
            if (work === "check") error.message += " (a snapshot has what the databases and the browser hold, not what a service keeps in its memory)";
          }
        }
        throw error;
      }
      if (work === "setup") await session.saveSnapshot();
      else await session.reportSnapshot();
    } catch (error) {
      // The first error wins over one from ending the session.
      await end(session, failed).catch(() => undefined);
      throw error;
    }
    await end(session, false);
  }
}

/** The function that `named` names: `file#export`, or its default export. */
async function load(snapshot: string, named: string, root = projectRoot()): Promise<(...given: unknown[]) => unknown> {
  const [file = "", exported = "default"] = named.split("#");
  let module: Record<string, unknown>;
  try {
    module = (await import(pathToFileURL(join(root, file)).href)) as Record<string, unknown>;
  } catch (error) {
    throw new SpulToolError(`snapshot ${snapshot}: cannot load ${file}: ${oneLine(error)}`);
  }
  const found = module[exported];
  if (typeof found !== "function") throw new SpulToolError(`snapshot ${snapshot}: ${file} exports no function ${exported}`);
  return found as (...given: unknown[]) => unknown;
}

/** The nearest directory with a spul.toml: a package's tests run in the
 * package's own. */
function projectRoot(): string {
  for (let dir = process.cwd(); ; dir = dirname(dir)) {
    if (existsSync(join(dir, "spul.toml"))) return dir;
    if (dir === dirname(dir)) return process.cwd();
  }
}

/** The first line of an error's message that says anything. */
function oneLine(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return message.split("\n").map((line) => line.trim()).find((line) => line !== "") ?? "it threw an error with no message";
}
