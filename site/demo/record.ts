// Records the two runs that the demo shows: one test of the checkout app that
// passes, and then fails once pricing's database holds a row that nobody meant
// to add. ../README.md says how to run it.
//
// The runs are kept as Spul wrote them, but for their names: each is called
// after what it shows, not `r-1a2bc4467fa-4`.
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { SpulFailure, expect } from "../../client/ts/src/index.ts";
import type { Checkout } from "../../examples/checkout/harness/checkout.ts";
import { apiSuite, tapelessTest } from "../../examples/checkout/harness/harness.ts";

const STORE = resolve(import.meta.dirname, "../../target/spul/timelines");
const KEPT = join(import.meta.dirname, "timelines");
const PASSED = "discount-passed";
const FAILED = "discount-failed";

/** A second tier for the code, so the discount query answers two rows. */
const ROW = "INSERT INTO discount_tiers (code, min_subtotal_cents, percent) VALUES ('WELCOME10', 2000, 5);";

const { open, openSeeded, finished, compare } = apiSuite();

tapelessTest("whole: a discount code takes 10% off", async () => {
  const body = async (checkout: Checkout): Promise<void> => {
    await checkout.add("Enamel mug").tap();
    await checkout.add("Enamel mug").tap();
    await checkout.code().type("welcome10");
    await checkout.applyCode().tap();
    await expect(checkout.pay("£25.92")).toBeVisible();
  };

  const good = await open();
  const passed = good.session.run!;
  await body(good);
  assert.equal((await finished()).outcome, "pass");

  const bad = await openSeeded(ROW);
  const failed = bad.session.run!;
  await assert.rejects(body(bad), SpulFailure);
  assert.equal((await finished()).outcome, "fail");

  const divergence = await compare(failed, passed);
  const named = (text: string): string => text.replaceAll(passed, PASSED).replaceAll(failed, FAILED);

  rmSync(KEPT, { recursive: true, force: true });
  mkdirSync(join(KEPT, "blobs"), { recursive: true });
  const write = (path: string, text: string): void => writeFileSync(join(KEPT, path), named(text));
  for (const [run, name] of [[passed, PASSED], [failed, FAILED]] as const) {
    mkdirSync(join(KEPT, name));
    for (const file of ["run.json", "events.jsonl"]) write(`${name}/${file}`, readFileSync(join(STORE, "runs", run, file), "utf8"));
  }
  write(`${FAILED}/diverge.json`, `${JSON.stringify(divergence, undefined, 2)}\n`);
  write("index.json", `${JSON.stringify({ runs: [FAILED, PASSED] }, undefined, 2)}\n`);

  // The pictures of the page that the runs and the comparison name.
  const all = [`${PASSED}/events.jsonl`, `${FAILED}/events.jsonl`, `${FAILED}/diverge.json`].map((path) => readFileSync(join(KEPT, path), "utf8")).join();
  for (const hash of new Set([...all.matchAll(/sha256:([0-9a-f]{64})/g)].map(([, hash]) => hash!))) {
    copyFileSync(join(STORE, "blobs/sha256", hash), join(KEPT, "blobs", hash));
  }
});
