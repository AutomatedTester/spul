// @live spul-daemon: a real Spul daemon serves the shop's help page and drives it in a browser.
// An Angular app of before version 21 goes by zone.js, which puts its own
// functions in place of the browser's timers and promises, as Spul's clock
// does with the timers. This page (zone/) shows that the two get on.
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";

const open = opener({ package: "@spul/shop-angular", url: "http://shop-angular-help/" });

test("help page: a search has been done once typing has", async () => {
  const help = await open();
  const { app } = help.session;
  await expect(app.button("How do I send something back?")).toBeVisible();
  // The page waits for a pause in the typing, and then for the answers.
  await app.searchbox("Search the answers").type("photo");
  await expect(app.button("How do I send something back?")).toBeHidden();
  await app.button("What if something arrives broken?").tap();
  await expect(help.says("Send us a photo, and a new one is on its way.")).toBeVisible();
});

test("help page: a thank-you stays for five seconds of the test's time", async () => {
  const help = await open();
  const { app, caller, id } = help.session;
  await app.button("When will my order arrive?").tap();
  await app.button("This helped").tap();
  await expect(help.done("Thank you for telling us.")).toBeVisible();
  await caller.call("clock.advance", { session: id, ms: 4_000 });
  await expect(help.done("Thank you for telling us.")).toBeVisible();
  await caller.call("clock.advance", { session: id, ms: 1_000 });
  await expect(help.done("Thank you for telling us.")).toBeHidden();
});
