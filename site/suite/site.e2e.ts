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

test("the demo follows a failed test to its cause", async (session) => {
  const { app } = session;
  await open(session, "/demo/");
  await expect(app.heading("One failed test, followed to its cause")).toBeVisible();
  // Spul's tree does not go into frames, so this looks at the live view on a
  // page of its own.
  await expect(app.role("iframe", "Spul live view")).toBeVisible();
  await app.link("Open the live view on a page of its own").tap();
  await expect(app.heading("Run discount-failed")).toBeVisible();
  const { event } = steps.at(-1)!;
  await app.region("First divergence from discount-passed").button(`Show event ${event}`).tap();
  await expect(app.heading(`Event ${event}`)).toBeVisible();
});

test("the demo has the run that passed too", async (session) => {
  const { app } = session;
  await open(session, "/demo/live/view.html");
  await app.navigation("Runs").button("discount-passed").tap();
  await expect(app.heading("Run discount-passed")).toBeVisible();
});
