// @live spul-daemon: opens the app in a real browser.
import { expect, promoted } from "@spul/test";

promoted("greets", async (session) => {
  await session.open("http://hello/");
  await session.app.button("Greet").tap();
  await expect(session.app.heading("Hello from the server")).toBeVisible();
}, { test: "hello::greets" });
