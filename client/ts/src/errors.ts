// Which errors are Spul's own, so that none is taken for the app's failure.
import { SpulError } from "./client.ts";
import type { ErrorKind } from "./protocol.ts";
import { SpulToolError } from "./session.ts";

/** Daemon error kinds that are not the app's failure. */
const TOOL_KINDS: ReadonlySet<ErrorKind> = new Set(["tool_error", "not_implemented", "not_idle", "capability_denied"]);

/** The detail of an error that is Spul's, not the app's, if it is one. */
export function toolErrorOf(error: unknown): string | undefined {
  if (error instanceof SpulToolError) return error.message;
  if (error instanceof SpulError && TOOL_KINDS.has(error.kind)) return `${error.kind}: ${error.message}`;
  return undefined;
}
