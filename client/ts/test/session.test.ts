// The fluent API is sugar over the protocol: every call below must make
// exactly one schema-valid protocol request, and turn its verdict into a
// return (pass) or a typed error (fail or tool_error), and nothing more.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  Session,
  expect,
  SpulFailure,
  SpulToolError,
  type Caller,
} from "../src/index.ts";
import { FakeDaemon } from "./fake.ts";

const pass = { outcome: "pass", detail: "ok" };
const actPass = { outcome: "pass", received_by: "n2", diff: { from_version: 1, to_version: 2, ops: [] } };

async function started(): Promise<{ daemon: FakeDaemon; session: Session }> {
  const daemon = new FakeDaemon();
  daemon.answers.push({ session: "s1", run: "r1" });
  const session = await Session.start(daemon);
  daemon.calls.length = 0;
  return { daemon, session };
}

test("Session.start makes one session.new call and keeps its session and run", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ session: "s1", run: "r1" });
  const session = await Session.start(daemon, { capabilities: ["promote"] });
  assert.equal(session.id, "s1");
  assert.equal(session.run, "r1");
  assert.deepEqual(daemon.calls, [{ method: "session.new", params: { capabilities: ["promote"] } }]);
});

test("Session.start keeps the snapshot its test starts from, and saveSnapshot saves under its key", async () => {
  const daemon = new FakeDaemon();
  const key = { name: "chosen-run", setup: "e2e/snapshots/runs.ts#chosenRun", inputs: "sha256:" + "a".repeat(64) };
  const snapshot = { ...key, id: "sha256:" + "b".repeat(64), restored: false };
  const saved = { id: snapshot.id, name: key.name, blob: "sha256:" + "c".repeat(64), bytes: 10 };
  daemon.answers.push({ session: "s1", run: "r1", snapshot }, saved);
  const session = await Session.start(daemon, { test: "@spul/e2e::x" });
  assert.deepEqual(session.snapshot, snapshot);
  assert.deepEqual(await session.saveSnapshot(), saved);
  assert.deepEqual(daemon.calls[1], { method: "snapshot.save", params: { session: "s1", ...key } });
});

test("saveSnapshot refuses a session whose test names no snapshot, without a call", async () => {
  const { daemon, session } = await started();
  assert.equal(session.snapshot, undefined);
  await assert.rejects(session.saveSnapshot(), /names no snapshot/);
  assert.deepEqual(daemon.calls, []);
});

test("open and end are one call each", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ version: 1 }, {});
  assert.deepEqual(await session.open("http://localhost/"), { version: 1 });
  await session.end();
  assert.deepEqual(daemon.calls, [
    { method: "app.open", params: { session: "s1", url: "http://localhost/" } },
    { method: "session.end", params: { session: "s1" } },
  ]);
});

test("app.button(name).tap() is one act.perform with a role-and-name locator", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass);
  const result = await session.app.button("Checkout").tap();
  assert.equal(result.received_by, "n2");
  assert.deepEqual(daemon.calls, [
    { method: "act.perform", params: { session: "s1", intent: "tap", locator: { role: "button", name: "Checkout" } } },
  ]);
});

test("nesting a locator inside another sends a within chain", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass);
  await session.app.region("Event 3").dialog("Payment").button("Pay").tap();
  assert.deepEqual(daemon.calls[0]?.params, {
    session: "s1",
    intent: "tap",
    locator: {
      role: "button",
      name: "Pay",
      within: { role: "dialog", name: "Payment", within: { role: "region", name: "Event 3" } },
    },
  });
});

test("every intent maps to act.perform, with text where it takes one", async () => {
  const { daemon, session } = await started();
  const box = session.app.textbox("Card number");
  daemon.answers.push(actPass, actPass, actPass, actPass, actPass, actPass);
  await box.type("4242");
  await session.app.role("combobox", "Country").choose("Wales");
  await box.scroll();
  await box.hover();
  await session.app.checkbox("Gift wrap").check();
  await session.app.checkbox("Gift wrap").uncheck();
  assert.deepEqual(
    daemon.calls.map((c) => {
      const p = c.params as { intent: string; text?: string };
      return [p.intent, p.text];
    }),
    [["type", "4242"], ["choose", "Wales"], ["scroll", undefined], ["hover", undefined], ["check", undefined], ["uncheck", undefined]],
  );
});

test("a tap is once with the left button, unless it says how", async () => {
  const { daemon, session } = await started();
  const row = session.app.role("row", "Oak");
  daemon.answers.push(actPass, actPass);
  await row.tap();
  await row.tap({ times: 2, button: "right", holding: ["Shift"] });
  const tap = { session: session.id, intent: "tap", locator: { role: "row", name: "Oak" } };
  assert.deepEqual(daemon.calls.map((c) => c.params), [tap, { ...tap, times: 2, button: "right", holding: ["Shift"] }]);
});

test("an action says what the person answers the browser's dialogs", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, actPass, actPass);
  const oak = session.app.button("Oak");
  await oak.answering("Oak table", true).tap({ button: "right" });
  await session.answering(false).press("Delete");
  await oak.tap();
  const tap = { session: session.id, intent: "tap", locator: { role: "button", name: "Oak" } };
  assert.deepEqual(daemon.calls.map((c) => c.params), [
    { ...tap, button: "right", answers: ["Oak table", true] },
    { session: session.id, intent: "press", key: "Delete", answers: [false] },
    tap,
  ]);
});

test("a key goes to an element, or wherever the focus is", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, actPass);
  await session.app.textbox("Search").press("Enter");
  await session.press("Shift+Tab");
  assert.deepEqual(
    daemon.calls.map((c) => c.params),
    [
      { session: session.id, intent: "press", locator: { role: "textbox", name: "Search" }, key: "Enter" },
      { session: session.id, intent: "press", key: "Shift+Tab" },
    ],
  );
});

test("an upload names each file", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass);
  await session.app.button("Add photos").upload("photos/oak.png", "photos/ash.png");
  assert.deepEqual(daemon.calls.map((c) => c.params), [
    { session: session.id, intent: "upload", locator: { role: "button", name: "Add photos" }, files: ["photos/oak.png", "photos/ash.png"] },
  ]);
});

test("a drag names both elements", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, { ...actPass, outcome: "fail" });
  const card = session.app.role("listitem", "Write");
  const done = session.app.list("Done");
  await card.dragTo(done);
  assert.deepEqual(daemon.calls.map((c) => c.params), [
    { session: session.id, intent: "drag", locator: card.locator, to: done.locator },
  ]);
  await assert.rejects(card.dragTo(done), /drag on listitem "Write" to list "Done": fail/);
});

test("a role without a name and a test handle are valid locators", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, actPass);
  await session.app.role("main").tap();
  await session.app.handle("canvas-1").tap();
  assert.deepEqual(
    daemon.calls.map((c) => (c.params as { locator: unknown }).locator),
    [{ role: "main" }, { handle: "canvas-1" }],
  );
});

test("a locator can name a part of a name", async () => {
  const { daemon, session } = await started();
  daemon.answers.push(actPass, actPass, pass);
  await session.app.button({ contains: "Pay" }).tap();
  await session.app.role("row", { contains: "ada@example.com" }).button("Delete").tap();
  await expect(session.app.role("text", { contains: "documents" })).toHaveCount(3);
  assert.deepEqual(
    daemon.calls.map((c) => (c.params as { locator: unknown }).locator),
    [
      { role: "button", contains: "Pay" },
      { role: "button", name: "Delete", within: { role: "row", contains: "ada@example.com" } },
      { role: "text", contains: "documents" },
    ],
  );
  assert.deepEqual((daemon.calls[2]!.params as { expect: unknown }).expect, { count: 3 });
});

test("what is checked, selected or current is asked for either way", async () => {
  const { daemon, session } = await started();
  const it = expect(session.app.role("switch", "Dark"));
  daemon.answers.push(pass, pass, pass, pass, pass, pass);
  await it.toBeChecked();
  await it.toBeChecked(false);
  await it.toBeSelected();
  await it.toBeSelected(false);
  await it.toBeCurrent();
  await it.toBeCurrent(false);
  assert.deepEqual(
    daemon.calls.map((c) => (c.params as { expect: unknown }).expect),
    [{ checked: true }, { checked: false }, { selected: true }, { selected: false }, { current: true }, { current: false }],
  );
});

test("the page is loaded again, and its address checked, without a locator", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ version: 3, seq: 9 }, pass, { outcome: "fail", detail: "the page is at /login" });
  await session.reload();
  await expect(session).toHaveURL("/cart?*");
  await assert.rejects(expect(session).toHaveURL("/cart"), /the page is at \/login/);
  assert.deepEqual(daemon.calls.slice(0, 2), [
    { method: "app.lifecycle", params: { session: "s1", event: "reload" } },
    { method: "assert.state", params: { session: "s1", expect: { url: "/cart?*" } } },
  ]);
});

test("a failed action on a part of a name says so", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ ...actPass, outcome: "fail" });
  await assert.rejects(session.app.button({ contains: "Pay" }).tap(), /tap on button containing "Pay": fail/);
});

test("expect(...) matchers are one assert.state call each", async () => {
  const { daemon, session } = await started();
  const pay = session.app.button("Pay");
  daemon.answers.push(pass, pass, pass, pass, pass, pass);
  await expect(pay).toBeVisible();
  await expect(pay).toBeHidden();
  await expect(pay).toBeEnabled();
  await expect(pay).toBeDisabled();
  await expect(pay).toHaveValue("42");
  await session.expect(pay).toHaveName("Pay now");
  assert.deepEqual(
    daemon.calls.map((c) => [c.method, (c.params as { expect: unknown }).expect]),
    [
      ["assert.state", { visible: true }],
      ["assert.state", { visible: false }],
      ["assert.state", { enabled: true }],
      ["assert.state", { enabled: false }],
      ["assert.state", { value: "42" }],
      ["assert.state", { name: "Pay now" }],
    ],
  );
});

test("history predicates are one assert.history call each", async () => {
  const { daemon, session } = await started();
  const pay = session.app.button("Pay");
  const post = { stream: "network", method: "POST", url: "/api/pay" } as const;
  daemon.answers.push(pass, pass, pass);
  await session.history.once(pay);
  await session.history.never({ stream: "log", url: "/api/error" });
  await session.history.before(pay, post);
  assert.deepEqual(
    daemon.calls.map((c) => c.params),
    [
      { session: "s1", predicate: "once", subject: { stream: "action", locator: { role: "button", name: "Pay" } } },
      { session: "s1", predicate: "never", subject: { stream: "log", url: "/api/error" } },
      {
        session: "s1",
        predicate: "before",
        subject: { stream: "action", locator: { role: "button", name: "Pay" } },
        other: post,
      },
    ],
  );
});

test("a fail verdict throws SpulFailure with the daemon's detail", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "fail", detail: 'no heading "Done"', events: [4] });
  await assert.rejects(expect(session.app.heading("Done")).toBeVisible(), (e: unknown) => {
    assert.ok(e instanceof SpulFailure);
    assert.equal(e.message, 'no heading "Done"');
    assert.deepEqual(e.events, [4]);
    return true;
  });
});

test("a tool_error verdict throws SpulToolError, never SpulFailure", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "tool_error", detail: "browser gone" });
  daemon.answers.push({ outcome: "tool_error", received_by: "", diff: { from_version: 1, to_version: 1, ops: [] } });
  await assert.rejects(session.history.once(session.app.button("Pay")), (e: unknown) => {
    assert.ok(e instanceof SpulToolError);
    assert.ok(!(e instanceof SpulFailure));
    return true;
  });
  await assert.rejects(session.app.button("Pay").tap(), SpulToolError);
});

test("a failed action throws SpulFailure", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ outcome: "fail", received_by: "n9", diff: { from_version: 1, to_version: 1, ops: [] } });
  await assert.rejects(session.app.button("Pay").tap(), SpulFailure);
});

test("requests() lists what the app sent, with the rest behind a long list's handles", async () => {
  const { daemon, session } = await started();
  const sent = (seq: number) => ({ seq, method: "POST", url: "https://mail.test/send", phase: "response", json: { to: `ada${seq}@example.com` } });
  daemon.answers.push(
    { requests: [sent(1)], bytes: 90, handles: ["h:s.1.2.0"] },
    { value: [sent(4)], bytes: 90, handles: [] },
    { requests: [], bytes: 40, handles: [] },
  );
  const all = await session.requests({ url: "https://mail.test/*", method: "POST" });
  assert.deepEqual(all, [sent(1), sent(4)]);
  assert.deepEqual(await session.requests(), []);
  assert.deepEqual(daemon.calls, [
    { method: "request.list", params: { run: "r1", url: "https://mail.test/*", method: "POST" } },
    { method: "handle.read", params: { handle: "h:s.1.2.0" } },
    { method: "request.list", params: { run: "r1" } },
  ]);
});

test("tree() and timeline() are one call each, timeline on the session's run", async () => {
  const { daemon, session } = await started();
  daemon.answers.push({ version: 1, root: {}, bytes: 2, handles: [] }, { events: [], bytes: 0 });
  await session.tree({ depth: 2 });
  await session.timeline({ streams: ["action"] });
  assert.deepEqual(daemon.calls, [
    { method: "tree.get", params: { session: "s1", depth: 2 } },
    { method: "timeline.query", params: { run: "r1", streams: ["action"] } },
  ]);
});

test("a session reads its platform, web when the daemon does not say", async () => {
  const daemon: Caller = { call: async () => ({ session: "s1", run: "r1" }) } as unknown as Caller;
  assert.deepEqual((await Session.start(daemon)).platform, { name: "web" });
  const android: Caller = {
    call: async () => ({ session: "s2", platform: { name: "android", version: "16", form: "phone" } }),
  } as unknown as Caller;
  assert.equal((await Session.start(android)).platform.name, "android");
});

test("lifecycle sends app.lifecycle for the session", async () => {
  const calls: [string, unknown][] = [];
  const daemon = {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      return method === "session.new" ? { session: "s1" } : { version: 3, seq: 9 };
    },
  } as unknown as Caller;
  const session = await Session.start(daemon);
  assert.deepEqual(await session.lifecycle({ event: "open_link", url: "checkout://cart" }), { version: 3, seq: 9 });
  assert.deepEqual(calls[1], ["app.lifecycle", { session: "s1", event: "open_link", url: "checkout://cart" }]);
});

test("a session keeps the capabilities the daemon granted it", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({ session: "s1", run: "r1", capabilities: ["promote", "fork"] });
  const session = await Session.start(daemon, { capabilities: ["promote", "fork", "record"] });
  assert.deepEqual(session.capabilities, ["promote", "fork"]);
  assert.equal(session.from, undefined);
});

test("Session.fork is one session.fork call, and the session knows where it came from", async () => {
  const daemon = new FakeDaemon();
  daemon.answers.push({
    session: "s2",
    run: "r2",
    from: { run: "r1", seq: 12 },
    snapshot: `sha256:${"a".repeat(64)}`,
    replayed: 3,
    capabilities: ["promote"],
  });
  const session = await Session.fork(daemon, { run: "r1", seq: 12, capabilities: ["promote"] });
  assert.equal(session.id, "s2");
  assert.equal(session.run, "r2");
  assert.deepEqual(session.from, { run: "r1", seq: 12 });
  assert.deepEqual(session.capabilities, ["promote"]);
  assert.deepEqual(daemon.calls, [{ method: "session.fork", params: { run: "r1", seq: 12, capabilities: ["promote"] } }]);
});

test("promote is one session.promote call for the session, in TypeScript", async () => {
  const { daemon, session } = await started();
  const promoted = { path: "app/promoted/pays.test.ts", test: "@x/app::pays", run: "r1", code: "// code\n" };
  daemon.answers.push(promoted);
  assert.deepEqual(await session.promote("pays"), promoted);
  daemon.answers.push(promoted);
  await session.promote("pays", { path: "app/pays.test.ts" });
  daemon.answers.push(promoted);
  await session.promote("pays", { path: undefined });
  assert.deepEqual(daemon.calls, [
    { method: "session.promote", params: { session: "s1", name: "pays", language: "typescript" } },
    { method: "session.promote", params: { session: "s1", name: "pays", language: "typescript", path: "app/pays.test.ts" } },
    { method: "session.promote", params: { session: "s1", name: "pays", language: "typescript" } },
  ]);
});

test("send and mount call http.send and component.mount for the session", async () => {
  const calls: [string, unknown][] = [];
  const daemon = {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      if (method === "session.new") return { session: "s1", client: "none" };
      if (method === "http.send") return { outcome: "answered", status: 201, headers: {}, seq: 2, bytes: 0, handles: [] };
      return { version: 1, url: "http://spul.test/components/badge", seq: 3 };
    },
  } as unknown as Caller;
  const session = await Session.start(daemon, { client: "none" });
  assert.equal(session.client, "none");
  const sent = await session.send("cart", { method: "POST", path: "/orders", body: { cart: "c-17" } });
  assert.equal(sent.outcome === "answered" && sent.status, 201);
  assert.deepEqual(calls[1], ["http.send", { session: "s1", service: "cart", method: "POST", path: "/orders", body: { cart: "c-17" } }]);
  await session.mount("badge", { outcome: "fail" });
  assert.deepEqual(calls[2], ["component.mount", { session: "s1", component: "badge", props: { outcome: "fail" } }]);
});

test("send throws when the service refused or reset the connection", async () => {
  const daemon = {
    call: async (method: string) => {
      if (method === "session.new") return { session: "s1", client: "none" };
      return { outcome: "failed", failure: "refused", seq: 2, bytes: 0, handles: [] };
    },
  } as unknown as Caller;
  const session = await Session.start(daemon, { client: "none" });
  await assert.rejects(session.send("cart", { method: "GET", path: "/" }), (error: Error) => {
    assert.ok(error instanceof SpulFailure);
    assert.deepEqual(error.events, [2]);
    assert.match(error.message, /GET \/ to cart: refused/);
    return true;
  });
});

test("an action gives the files it saved, and reads them from the run", async () => {
  const { daemon, session } = await started();
  const text = "böard,3\n";
  const value = Buffer.from(text).toString("base64");
  const file = { name: "stock.csv", bytes: 9, handle: "h:d.7231.12" };
  daemon.answers.push({ ...actPass, downloads: [file] }, { value, bytes: 80, handles: [] }, actPass);
  const { downloads } = await session.app.link("Export").tap();
  assert.deepEqual(downloads.map((d) => [d.name, d.bytes]), [["stock.csv", 9]]);
  assert.equal(await downloads[0]?.text(), text);
  const { method, params } = daemon.calls.at(-1)!;
  assert.deepEqual([method, params], ["handle.read", { handle: "h:d.7231.12", max_bytes: 1036 }]);
  assert.deepEqual((await session.app.link("Export").tap()).downloads, []);
});
