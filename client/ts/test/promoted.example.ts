// @live spul-daemon: the daemon that runs this test's app in its world.
// Promoted by session.promote from run r-example: `spul query r-example`, or the live view at #run=r-example.
import { expect, promoted } from "../src/index.ts";

promoted(
  "pays by card",
  async (session) => {
    await session.app.role("combobox", "Saved card").choose("Visa \\ 4242");
    await session.app.role("textbox", "CVC").press("Enter");
    await session.press("Shift+Tab");
    await session.answering(false).press("Delete");
    await session.app.role("listitem", "Visa").answering("My \"card\"", true).tap();
    await session.app.role("listitem", "Visa").tap({ times: 2 });
    await session.app.role("listitem", "Visa").tap({ button: "right", holding: ["Alt", "Shift"] });
    await session.app.role("button", "Scan card").upload("cards/front.png", "cards/back.png");
    await session.app.role("listitem", "Visa").dragTo(session.app.role("list", "Used first"));
    await session.lifecycle({ event: "push", payload: { ["__proto__"]: { x: true }, "a-b": [1, null], title: "Paid" } });
    await session.lifecycle({ event: "background" });
    await session.caller.call("clock.advance", { session: session.id, to: "next_timer" });
    await session.send("cart", { body: { qty: 3, sku: "tea" }, headers: { "x-shop": "tea" }, method: "POST", path: "/items" });
    await session.mount("CardForm", { saved: ["Visa"] });
    await session.mount("Receipt");
    await session.open("http://localhost:8080/checkout");
    await session.app.role("textbox", "Card \"number\"").type("4242 4242");
    await session.app.role("dialog", "Payment").role("button", "Pay").tap();
    await session.caller.call("clock.advance", { session: session.id, ms: 600000 });
    await expect(session.app.role("status")).toBeVisible();
    await expect(session.app.role("status")).toHaveName("Paid");
    await expect(session.app.role("list", { contains: "Paid \"today\"" }).role("listitem")).toHaveCount(2);
    await session.app.role("checkbox", "Gift").check();
    await expect(session.app.role("checkbox", "Gift")).toBeChecked();
    await expect(session.app.role("tab", "Card")).toBeSelected(false);
    await expect(session.app.role("link", "Checkout")).toBeCurrent();
    await session.reload();
    await expect(session).toHaveURL("/checkout?step=*");
    await session.history.once({ method: "POST", stream: "network", url: "/api/pay" });
    await session.history.before(session.app.role("dialog", "Payment").role("button", "Pay"), { stream: "network", url: "/api/pay" });
  },
  { test: "@app/suite::pays by card" },
);
