// @live spul-daemon: the daemon this suite talks to (simulated, the Rust mock server, or a read-only daemon serving testdata/timelines).
// Runs: the list of recorded runs and each run's outcome.
import { expect } from "../../client/ts/src/index.ts";
import { liveViewSuite, test } from "../src/harness.ts";

const open = liveViewSuite();

test("the live view lists every recorded run", async () => {
  const { view } = await open();
  await expect(view.title()).toBeVisible();
  for (const id of ["checkout-pass", "checkout-fail", "login-tool-error", "search-running"]) {
    await expect(view.run(id)).toBeVisible();
  }
});

test("choosing a passing run shows its outcome", async () => {
  const { view } = await open();
  await view.run("checkout-pass").tap();
  await expect(view.runHeading("checkout-pass")).toBeVisible();
  await expect(view.outcome("pass")).toBeVisible();
});

test("a failing run shows the failed assertion as its last event", async () => {
  const { view } = await open();
  await view.run("checkout-fail").tap();
  await expect(view.outcome("fail")).toBeVisible();
  await expect(view.detail(16)).toBeVisible();
});

test("a tool error is shown as its own outcome, not a fail", async () => {
  const { view } = await open();
  await view.run("login-tool-error").tap();
  await expect(view.outcome("tool_error")).toBeVisible();
  await expect(view.outcome("fail")).toBeHidden();
});

test("a run still in progress says so", async () => {
  const { view } = await open();
  await view.run("search-running").tap();
  await expect(view.outcome("running")).toBeVisible();
});

test("switching runs replaces the run on screen", async () => {
  const { view } = await open({ run: "checkout-pass" });
  await view.run("checkout-fail").tap();
  await expect(view.runHeading("checkout-fail")).toBeVisible();
  await expect(view.runHeading("checkout-pass")).toBeHidden();
});

const DISCOUNT = "@spul/checkout::a discount code takes money off";

test("a failed test is found by its name", async () => {
  const { view } = await open();
  await view.test(DISCOUNT, "Failed").tap();
  await expect(view.testHeading(DISCOUNT)).toBeVisible();
  await expect(view.runNote("discount-fail")).toBeVisible();
  await expect(view.detail(17)).toBeVisible();
});

test("a test's earlier run is one step from its newest", async () => {
  const { view } = await open({ run: "discount-fail" });
  await view.earlierRun(DISCOUNT, "discount-pass").tap();
  await expect(view.runNote("discount-pass")).toBeVisible();
  await expect(view.outcome("pass")).toBeVisible();
});

// Starts from the chose-checkout-fail snapshot (spul.toml): the run was
// chosen in an earlier visit.
test("the view reopens the run chosen last", async () => {
  const { view } = await open();
  await expect(view.runHeading("checkout-fail")).toBeVisible();
  await expect(view.outcome("fail")).toBeVisible();
});
