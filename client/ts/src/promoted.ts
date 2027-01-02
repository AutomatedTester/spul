// What a test written by session.promote (spec/agents.md) runs in: a
// session of its own on the daemon at SPUL_URL, named after the test,
// ended whatever happens. A tool error, including capability_denied, is a
// TODO, never a pass or a fail of the app.
import { test as nodeTest } from "node:test";
import { SpulClient, SpulError } from "./client.ts";
import type { ErrorKind, Methods, SessionClient } from "./protocol.ts";
import { SpulToolError, Session, type Caller } from "./session.ts";

/** Daemon error kinds that are not the app's failure. */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle", "capability_denied"]);

/** The detail of an error that is Spul's, not the app's, if it is one. */
export function toolErrorOf(error: unknown): string | undefined {
  if (error instanceof SpulToolError) return error.message;
  if (error instanceof SpulError && TOOL_KINDS.has(error.kind)) return `${error.kind}: ${error.message}`;
  return undefined;
}

/** The parts of a test context a promoted test reports through. */
export interface Reporter {
  todo(why: string): void;
  diagnostic(message: string): void;
}

export interface PromotedOptions {
  /** The test's name as Spul records its result (RunItem.name). */
  test?: string;
  /** What drives the test's app; a browser when absent. */
  client?: SessionClient;
  /** The dependency hash of the code the test runs on, recorded as its
   * run's: SPUL_DEP_HASH, which test.run sets for the script. */
  depHash?: string;
}

/** Runs one promoted test's body in its own session on `caller`. */
export async function runPromoted(
  t: Reporter,
  caller: Caller,
  name: string,
  options: PromotedOptions,
  body: (session: Session) => Promise<unknown>,
): Promise<void> {
  try {
    const params: Methods["session.new"]["params"] = {};
    if (options.test !== undefined) params.test = options.test;
    if (options.client !== undefined) params.client = options.client;
    if (options.depHash !== undefined) params.dep_hash = options.depHash;
    const session = await Session.start(caller, params);
    let failed: { error: unknown } | undefined;
    try {
      await body(session);
    } catch (error) {
      failed = { error };
    }
    // The body's own error wins over one from ending the session.
    try {
      await session.end({ failed: failed !== undefined && toolErrorOf(failed.error) === undefined });
    } catch (error) {
      if (!failed) throw error;
    }
    if (failed) throw failed.error;
  } catch (error) {
    const detail = toolErrorOf(error);
    if (detail === undefined) throw error;
    t.diagnostic(`${name}: ${detail}`);
    t.todo(`tool_error: ${detail}`);
  }
}

/** Runs a test's body in a session of its own on the daemon at SPUL_URL, or
 * ws://127.0.0.1:7777. With no daemon to run on, `alone` can throw before that
 * becomes a TODO. */
export async function inSession(
  t: Reporter,
  name: string,
  options: PromotedOptions,
  body: (session: Session) => Promise<unknown>,
  alone: (why: string) => void = () => {},
): Promise<void> {
  const url = process.env["SPUL_URL"] ?? "ws://127.0.0.1:7777";
  let client: SpulClient;
  try {
    client = await SpulClient.connect(url);
  } catch (error) {
    const why = error instanceof Error ? error.message : String(error);
    alone(why);
    // Spul's failure, not the app's.
    t.todo(`tool_error: ${why}`);
    return;
  }
  try {
    const depHash = process.env["SPUL_DEP_HASH"];
    await runPromoted(t, client, name, depHash ? { depHash, ...options } : options, body);
  } finally {
    client.close();
  }
}

/** A test written by session.promote. */
export function promoted(name: string, body: (session: Session) => Promise<void>, options: PromotedOptions = {}): void {
  nodeTest(name, (t) => inSession(t, name, options, body));
}
