// What a person writes a test with. It runs in a session of its own, named
// as Spul names the test's result, so that a failure has a first divergence.
import { test as nodeTest } from "node:test";
import { inSession, type PromotedOptions } from "./promoted.ts";
import type { Session } from "./session.ts";

export interface TestOptions {
  /** What drives the test's app: a browser unless this says "none", for a
   * test of services alone. */
  client?: PromotedOptions["client"] | undefined;
  /** Leaves the test out, with the reason if this is one. */
  skip?: boolean | string | undefined;
}

export type TestBody = (session: Session) => Promise<unknown>;

/** A test of an app: `npx spul test` runs it, in a session that is ended
 * whatever happens. An error of Spul's own is never a pass, nor a failure of
 * the app. */
export function test(name: string, body: TestBody): void;
export function test(name: string, options: TestOptions, body: TestBody): void;
export function test(name: string, ...rest: [TestBody] | [TestOptions, TestBody]): void {
  const [options, body] = rest.length === 1 ? [{}, rest[0]] : rest;
  nodeTest(name, { skip: options.skip ?? false }, async (t) => {
    const of = process.env["SPUL_PACKAGE"] ?? process.env["npm_package_name"];
    const about: PromotedOptions = {};
    if (of) about.test = `${of}::${t.fullName}`;
    else t.diagnostic("this run has no name to compare it by: npx spul test gives it one");
    if (options.client !== undefined) about.client = options.client;
    await inSession(t, name, about, body, (why) => {
      // Spul names its daemon to the tests it runs. With none named, nobody
      // would see a TODO for what it is.
      if (process.env["SPUL_URL"] === undefined) {
        throw new Error(`Spul is not running (${why}). Run this test with: npx spul test`);
      }
    });
  });
}
