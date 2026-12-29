// @live spul-daemon: a real Spul daemon runs the shop's help pages behind a slow line and drives them in a browser.
// Many teams still have pages on Next.js's older router. These (pages-router/)
// are drawn on the server for each request, and their scripts are held
// (../../slow-scripts/proxy.ts), so what a tap does shows whether Spul knows
// when such a page is live. No test mentions it.
import { expect } from "../../../../client/ts/src/index.ts";
import { opener, test } from "../../suite/harness.ts";

const HELP = "http://shop-next-help-slow/";
const open = opener({ package: "@spul/shop-next", url: HELP });

test("help pages: the first tap on a question shows its answer", async () => {
  const help = await open();
  await help.session.app.button("How do I send something back?").tap();
  await expect(help.says("Write to us within 30 days, and we send a label.")).toBeVisible();
});

test("help pages: a search and a link change the page without loading one", async () => {
  const help = await open();
  const { app, history } = help.session;
  const returns = app.button("How do I send something back?");
  await app.searchbox("Search the answers").type("photo");
  await app.button("Search").tap();
  await expect(returns).toBeHidden();
  await app.button("What if something arrives broken?").tap();
  await app.link("Link to this answer").tap();
  await expect(help.heading("What if something arrives broken?")).toBeVisible();
  // The browser asks for the new page's data, at an address of Next.js's own,
  // and never for the page.
  await history.never({ stream: "network", method: "GET", url: `${HELP}answers/breakage` });
  await app.link("All questions").tap();
  await expect(returns).toBeVisible();
});
