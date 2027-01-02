// The simulated daemon resolves locators against the live view's semantic
// outline, the way the real daemon will against the browser. Its answers must
// be schema-valid and its errors actionable, or the suite proves nothing.
import { test } from "node:test";
import assert from "node:assert/strict";
import { SpulError, Session, expect, SpulFailure } from "../../client/ts/src/index.ts";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Ajv2020 } from "ajv/dist/2020.js";
import addFormatsModule from "ajv-formats";
import { SimDaemon, snapshotsOf } from "../src/sim.ts";

async function start(url = "http://liveview.test/"): Promise<Session> {
  const session = await Session.start(new SimDaemon());
  await session.open(url);
  return session;
}

test("app.open loads the run named in the URL's hash", async () => {
  const s = await start("http://liveview.test/#run=checkout-fail&event=3");
  await expect(s.app.region("Event 3")).toBeVisible();
  await expect(s.app.status("Outcome: fail")).toBeVisible();
});

test("tapping a button dispatches its message and re-renders", async () => {
  const s = await start();
  await expect(s.app.status("Outcome: pass")).toBeHidden();
  await s.app.navigation("Runs").button("checkout-pass").tap();
  await expect(s.app.status("Outcome: pass")).toBeVisible();
});

test("a locator that matches nothing is a not_found error", async () => {
  const s = await start();
  await assert.rejects(s.app.button("Nope").tap(), (e: unknown) => e instanceof SpulError && e.kind === "not_found");
});

test("an ambiguous locator lists every candidate", async () => {
  const s = await start("http://liveview.test/#run=checkout-pass");
  await assert.rejects(s.app.button().tap(), (e: unknown) => {
    assert.ok(e instanceof SpulError);
    assert.equal(e.kind, "ambiguous");
    assert.ok(e.candidates.length > 5);
    return true;
  });
});

test("tapping something with no action is not_actionable", async () => {
  const s = await start("http://liveview.test/#run=checkout-pass");
  await assert.rejects(s.app.heading("Run checkout-pass").tap(), (e: unknown) => e instanceof SpulError && e.kind === "not_actionable");
});

test("state assertions check name and fail with a reason", async () => {
  const s = await start();
  await expect(s.app.heading("Spul live view")).toHaveName("Spul live view");
  await assert.rejects(expect(s.app.heading("Spul live view")).toBeHidden(), SpulFailure);
  await assert.rejects(expect(s.app.heading("Missing")).toBeVisible(), /no heading "Missing"/);
});

test("a count is of every match, found by a part of its name", async () => {
  const s = await start();
  const runs = s.app.navigation("Runs").button({ contains: "checkout-" });
  await expect(s.app.button("Nope")).toHaveCount(0);
  await assert.rejects(expect(runs).toHaveCount(0), /expected 0 of button containing "checkout-" in navigation "Runs", found \d+/);
});

test("a stream's box is ticked, and the run that is open is current", async () => {
  const s = await start("http://liveview.test/#run=checkout-pass");
  const network = s.app.checkbox("network");
  await expect(network).toBeChecked();
  await assert.rejects(expect(network).toBeChecked(false), SpulFailure);
  await network.check();
  await expect(network).toBeChecked();
  await network.uncheck();
  await expect(network).toBeChecked(false);
  const run = s.app.navigation("Runs").button("checkout-pass");
  await expect(run).toBeCurrent();
  await assert.rejects(expect(run).toBeChecked(false), /never checked/);
});

test("history assertions see the session's actions", async () => {
  const s = await start();
  const run = s.app.navigation("Runs").button("checkout-fail");
  await s.history.never(run);
  await run.tap();
  await s.history.once(run);
  const event = s.app.table("Events").button("Event 3");
  await event.tap();
  await s.history.before(run, event);
  await assert.rejects(s.history.never(run), SpulFailure);
});

test("intents the live view has no use for are not_implemented", async () => {
  const s = await start();
  await assert.rejects(s.app.button("checkout-pass").hover(), (e: unknown) => e instanceof SpulError && e.kind === "not_implemented");
});

test("every answer and error is schema-valid", async () => {
  const spec = join(import.meta.dirname, "../../spec");
  const read = (f: string): object => JSON.parse(readFileSync(join(spec, f), "utf8")) as object;
  const ajv = new Ajv2020({ strict: false });
  (addFormatsModule as unknown as (a: Ajv2020) => void)(ajv);
  ajv.addSchema(read("protocol.schema.json"));
  ajv.addSchema(read("timeline.schema.json"));
  const valid = (def: string, value: unknown) => {
    const fn = ajv.getSchema(`https://spul.dev/spec/protocol.schema.json#/$defs/${def}`)!;
    assert.ok(fn(value), `${def}: ${JSON.stringify(fn.errors)}`);
  };
  const sim = new SimDaemon();
  valid("SessionNewResult", await sim.call("session.new", {}));
  valid("AppOpenResult", await sim.call("app.open", { session: "s", url: "http://x/#run=checkout-pass" }));
  valid("ActPerformResult", await sim.call("act.perform", { session: "s", intent: "tap", locator: { role: "button", name: "Event 1" } }));
  valid("AssertResult", await sim.call("assert.state", { session: "s", locator: { role: "button", name: "Event 1" }, expect: { visible: true } }));
  valid(
    "AssertResult",
    await sim.call("assert.history", { session: "s", predicate: "once", subject: { stream: "action", locator: { role: "button", name: "Event 1" } } }),
  );
  await assert.rejects(sim.call("act.perform", { session: "s", intent: "tap", locator: { role: "button" } }), (e: unknown) => {
    assert.ok(e instanceof SpulError);
    valid("Error", { code: e.code, message: e.message, data: { kind: e.kind, candidates: e.candidates, next: e.next } });
    return true;
  });
});

test("snapshotsOf reads which snapshot each test starts from, later overrides winning", () => {
  const of = snapshotsOf(`
[world]
snapshot = "base"

[world.snapshots.base]
setup = "s.ts#base"

[world.snapshots.other]
setup = "s.ts#other"

[[world.overrides]]
tests = "@spul/e2e::themed *"
snapshot = "other"

[[world.overrides]]
tests = "@spul/e2e::plain"
`);
  assert.deepEqual(of("@spul/e2e::themed page"), { name: "other", setup: "s.ts#other" });
  assert.deepEqual(of("@spul/e2e::plain"), { name: "base", setup: "s.ts#base" });
});

test("a session keeps the run chosen last only through a saved snapshot", async () => {
  const world = `[world.snapshots.chose]\nsetup = "s.ts#chose"\n[[world.overrides]]\ntests = "@spul/e2e::t"\nsnapshot = "chose"\n`;
  const sim = new SimDaemon(undefined, world);
  const build = await Session.start(sim, { test: "@spul/e2e::t" });
  assert.equal(build.snapshot?.restored, false);
  await build.open("http://liveview.test/#run=checkout-fail");
  await build.saveSnapshot();
  await build.end();

  const plain = await Session.start(sim, { test: "@spul/e2e::other" });
  assert.equal(plain.snapshot, undefined);
  await plain.open("http://liveview.test/");
  await expect(plain.app.heading("Run checkout-fail")).toBeHidden();

  const restored = await Session.start(sim, { test: "@spul/e2e::t" });
  assert.equal(restored.snapshot?.restored, true);
  await restored.open("http://liveview.test/");
  await expect(restored.app.heading("Run checkout-fail")).toBeVisible();
});
