// @live spul-daemon: a real Spul daemon serves the website's built files and drives them in a browser.
import { expect } from "../../client/ts/src/index.ts";
import { steps } from "../src/lib/demo.ts";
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

test("the home page leads to how fast Spul is, and to moving a suite", async (session) => {
  const { app } = session;
  await open(session, "/");
  await app.navigation("Main").link("Numbers").tap();
  await expect(app.heading("How fast Spul is")).toBeVisible();
  await app.link("spul").tap();
  await app.link("Move a Playwright suite").tap();
  await expect(app.heading("Coming from Playwright")).toBeVisible();
  await app.link("spul").tap();
  await app.link("Move a WebdriverIO suite").tap();
  await expect(app.heading("Coming from WebdriverIO")).toBeVisible();
});

test("the list of frameworks leads to the guide of each", async (session) => {
  const { app } = session;
  await open(session, "/docs/frameworks/");
  await app.role("main").link("Rails").tap();
  await expect(app.heading("Rails")).toBeVisible();
  await app.navigation("Main").link("Django").tap();
  await expect(app.heading("Django")).toBeVisible();
});

test("the list of error codes leads to what to do about one", async (session) => {
  const { app } = session;
  await open(session, "/errors/");
  await app.role("main").link("no-browser").tap();
  await expect(app.heading("no-browser: Spul has no browser to run in")).toBeVisible();
  await expect(app.heading("Fix")).toBeVisible();
  await app.navigation("Main").link("no-daemon").tap();
  await expect(app.heading("no-daemon: nothing answers at the daemon's address")).toBeVisible();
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

test("a search finds the part of a guide that has the word", async (session) => {
  const { app } = session;
  await open(session, "/docs/frameworks/");
  await app.button("Search").tap();
  await app.dialog("Search").textbox("Search").type("slow");
  await app.dialog("Search").link("Finding out why a run is slow").tap();
  await expect(app.heading("Adopting Spul")).toBeVisible();
});

test("light or dark, once chosen, stays on the next page", async (session) => {
  const { app } = session;
  await open(session, "/docs/adopting/");
  await app.role("combobox", "Select theme").choose("Light");
  await app.navigation("Main").link("Supported frameworks").tap();
  await expect(app.heading("Supported frameworks")).toBeVisible();
  await expect(app.role("combobox", "Select theme")).toHaveValue("Light");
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

test("the home page leads to the demo, from its menu and from the failure it tells of", async (session) => {
  const { app } = session;
  await open(session, "/");
  await app.link("See this failure in the live view").tap();
  await expect(app.heading("One failed test, followed to its cause")).toBeVisible();
  await app.link("spul").tap();
  await app.navigation("Main").link("Demo").tap();
  await expect(app.heading("One failed test, followed to its cause")).toBeVisible();
});

test("the demo follows a failed test to its cause", async (session) => {
  const { app } = session;
  await open(session, "/demo/");
  await expect(app.heading("One failed test, followed to its cause")).toBeVisible();
  // Spul's tree does not go into frames, so this looks at the live view on a
  // page of its own.
  await expect(app.role("iframe", "Spul live view")).toBeVisible();
  await app.link("Open the live view on a page of its own").tap();
  await expect(app.role("note", "Run discount-failed")).toBeVisible();
  const { event } = steps.at(-1)!;
  await app.region("First divergence from discount-passed").button(`Show event ${event}`).tap();
  await expect(app.heading(`Event ${event}`)).toBeVisible();
});

test("the demo has the run that passed too", async (session) => {
  const { app } = session;
  await open(session, "/demo/live/view.html");
  // Its test failed last, and the run before that is listed once it is chosen.
  const name = "@spul/checkout::whole: a discount code takes 10% off";
  await app.navigation("Runs").list("Failed").button(name).tap();
  await expect(app.heading(name)).toBeVisible();
  await app.navigation("Runs").button("discount-passed").tap();
  await expect(app.role("note", "Run discount-passed")).toBeVisible();
});
