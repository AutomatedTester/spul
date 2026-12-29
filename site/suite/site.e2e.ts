// @live spul-daemon: a real Spul daemon serves the website's built files and drives them in a browser.
import { expect } from "../../client/ts/src/index.ts";
import { open, test } from "./harness.ts";

test("the home page leads to the guides, and a guide leads home", async (session) => {
  const { app } = session;
  await open(session, "/");
  await expect(app.heading("When a test fails, see the first thing that changed")).toBeVisible();
  await app.navigation("Main").link("Guides").tap();
  await expect(app.heading("Adopting Spul")).toBeVisible();
  await app.navigation("Main").link("Supported frameworks").tap();
  await expect(app.heading("Supported frameworks")).toBeVisible();
  await app.link("spul").tap();
  await expect(app.heading("When a test fails, see the first thing that changed")).toBeVisible();
});

test("on a phone the guides are behind a menu", async (session) => {
  const { app } = session;
  await open(session, "/docs/adopting/");
  await expect(app.link("Supported frameworks")).toBeHidden();
  await app.button("Menu").tap();
  await app.link("Supported frameworks").tap();
  await expect(app.heading("Supported frameworks")).toBeVisible();
});

test("each page offers its Markdown", async (session) => {
  await open(session, "/");
  await expect(session.app.link("This page in Markdown")).toBeVisible();
  await expect(session.app.link("llms.txt")).toBeVisible();
  await open(session, "/docs/adopting/");
  await expect(session.app.link("This page in Markdown")).toBeVisible();
});

test("the numbers page is in the menu, and shows the earlier runs of a number", async (session) => {
  const { app } = session;
  await open(session, "/docs/adopting/");
  await app.navigation("Main").link("How fast Spul is").tap();
  await expect(app.heading("From saving a file to its test results")).toBeVisible();
  await app.button("Earlier runs of One tap in Chrome").tap();
  await expect(app.role("list", "Earlier runs of One tap in Chrome")).toBeVisible();
  await expect(app.link("This page in Markdown")).toBeVisible();
});
