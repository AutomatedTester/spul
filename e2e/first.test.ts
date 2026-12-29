import { expect, test } from "@spul/test";

test("the front page shows a heading", async (session) => {
  await session.open("http://app/");
  await expect(session.app.heading("Get started")).toBeVisible();
});
