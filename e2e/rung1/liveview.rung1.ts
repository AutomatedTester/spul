// @live browser: Chrome or Firefox driven over WebDriver BiDi, directly or through Spul's endpoint; no probe, so declared nondeterministic.
// The live view, tested the way an existing suite would test it: CSS
// selectors and WebdriverIO's own waiting. Rung 2 (../suite) tests the same
// behaviour by role and name through Spul.
import { test } from "node:test";
import assert from "node:assert/strict";
import { rung1Suite } from "./harness.ts";

const { browser, url } = rung1Suite();

const runButton = (id: string) => `nav[aria-label="Runs"] button[data-key="run:${id}"]`;
const eventButton = (seq: number) => `table[aria-label="Events"] button[data-key="event:${seq}"]`;

/** Waits, WebdriverIO's way, until a selector's text is as expected. */
async function textOf(selector: string, expected: string): Promise<void> {
  const b = browser();
  await b.waitUntil(async () => (await b.$(selector).getText()) === expected, {
    timeoutMsg: `${selector} never read ${JSON.stringify(expected)}`,
  });
}

test("the live view lists every recorded run", async () => {
  const b = browser();
  await b.url(url());
  await b.$(runButton("search-running")).waitForExist();
  assert.equal(await b.$("h1").getText(), "Spul live view");
  const runs = await b.$$('nav[aria-label="Runs"] button').map((el) => el.getText());
  assert.deepEqual(runs, [
    "@spul/checkout::a discount code takes money off",
    ...["runs-from-snapshot", "runs-gated", "search-running", "login-tool-error", "checkout-fail", "checkout-pass"],
  ]);
});

test("choosing a failing run shows its outcome", async () => {
  const b = browser();
  await b.url(url());
  await b.$(runButton("checkout-fail")).click();
  await textOf("main h2", "Run checkout-fail");
  assert.equal(await b.$('[role="status"]').getText(), "Outcome: fail");
});

test("choosing an event shows its detail", async () => {
  const b = browser();
  await b.url(url("#run=checkout-pass"));
  await b.$(eventButton(5)).click();
  await textOf("#event-heading", "Event 5");
  assert.equal(await b.$(eventButton(5)).getAttribute("aria-current"), "true");
});

test("the tree at an event shows the dialog that event opened", async () => {
  const b = browser();
  await b.url(url("#run=checkout-pass&event=8"));
  await textOf("#event-heading", "Event 8");
  const nodes = await b.$$('ul[aria-label="Semantic tree"] .node').map((el) => el.getText());
  assert.ok(nodes.includes('dialog "Payment"'), nodes.join(", "));
  assert.ok(nodes.includes('button "Pay"'), nodes.join(", "));

  // One event earlier, before the tree diff that added it, there is no dialog.
  await b.$(eventButton(6)).click();
  await textOf("#event-heading", "Event 6");
  const before = await b.$$('ul[aria-label="Semantic tree"] .node').map((el) => el.getText());
  assert.ok(!before.includes('dialog "Payment"'), before.join(", "));
});

test("an event shows the frame recorded at or before it", async () => {
  const b = browser();
  await b.url(url("#run=checkout-pass&event=7"));
  await textOf("#event-heading", "Event 7");
  const frame = await b.$("img.frame");
  assert.equal(await frame.getAttribute("alt"), "Frame from event 4");
  // The image actually loaded from the blob store, not a broken-image box.
  await b.waitUntil(() => b.execute((img) => (img as HTMLImageElement).complete, frame), { timeoutMsg: "frame never finished loading" });
  assert.ok(await b.execute((img) => (img as HTMLImageElement).naturalWidth > 0, frame), "frame image failed to load");
});

test("hiding a stream removes its events from the list", async () => {
  const b = browser();
  await b.url(url("#run=checkout-pass"));
  await b.$(eventButton(2)).waitForExist();
  await b.$('input[data-key="stream:network"]').click();
  await b.$(eventButton(2)).waitForExist({ reverse: true });
  assert.ok(await b.$(eventButton(3)).isExisting());
});

test("the network log shows the failed payment request", async () => {
  const b = browser();
  await b.url(url("#run=checkout-fail"));
  await b.$('table[aria-label="Network log"] tr.failed').waitForExist();
  const failed = await b.$$('table[aria-label="Network log"] tr.failed td').map((el) => el.getText());
  assert.deepEqual(failed, ["Event 12", "POST", "/api/pay", "502", "31 ms", "the network"]);
});
