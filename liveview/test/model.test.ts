import { test } from "node:test";
import assert from "node:assert/strict";
import { applyDiff, clockAt, startingSnapshot, exchangesAt, frameAt, formatTime, lanesOf, parseEvents, summary, traceAt, treeAt, type SemanticNode, type TimelineEvent, type TraceStep } from "../src/model.ts";
import { fixture } from "./helpers.ts";

const names = (node: SemanticNode): string[] => [`${node.role} ${node.name}`, ...node.children.flatMap(names)];

test("parseEvents reads JSON lines and skips blank lines", () => {
  const events = parseEvents('{"seq":0,"t":0,"stream":"clock","run":"r","body":{}}\n\n');
  assert.equal(events.length, 1);
  assert.equal(events[0]?.stream, "clock");
});

test("treeAt is undefined before the first tree event", () => {
  const { events } = fixture("checkout-pass");
  assert.equal(treeAt(events, 2), undefined);
});

test("treeAt replays the snapshot and every diff up to the event", () => {
  const { events } = fixture("checkout-pass");
  const atDialog = treeAt(events, 8);
  assert.equal(atDialog?.version, 2);
  assert.ok(names(atDialog!.root).includes("button Pay"));

  const typed = treeAt(events, 10);
  const field = typed!.root.children[3]!.children[0]!;
  assert.equal(field.value, "4242 4242 4242 4242");

  const end = treeAt(events, events.length - 1);
  assert.equal(end?.version, 4);
  assert.ok(names(end!.root).includes("heading Order confirmed"));
  assert.ok(!names(end!.root).includes("dialog Payment"));
});

test("treeAt does not change the events it replays", () => {
  const { events } = fixture("checkout-pass");
  const before = JSON.stringify(events);
  treeAt(events, events.length - 1);
  assert.equal(JSON.stringify(events), before);
});

test("applyDiff refuses a diff from another version", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, 3)!;
  assert.throws(() => applyDiff(tree, { from_version: 7, to_version: 8, ops: [] }), /version 1.*from version 7/);
});

test("applyDiff refuses ops on nodes that do not exist", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, 3)!;
  assert.throws(() => applyDiff(tree, { from_version: 1, to_version: 2, ops: [{ op: "remove", id: "nope" }] }), /nope/);
});

test("frameAt finds the latest frame at or before the event", () => {
  const { events } = fixture("checkout-pass");
  assert.equal(frameAt(events, 3), undefined);
  assert.equal(frameAt(events, 4)?.seq, 4);
  assert.equal(frameAt(events, 7)?.seq, 4);
  assert.equal(frameAt(events, 8)?.seq, 8);
});

const acted = (body: Record<string, unknown>): string =>
  summary(parseEvents(JSON.stringify({ seq: 0, t: 0, stream: "action", run: "r", body }))[0]!);

test("summary says which key was pressed, and on what if the test named it", () => {
  const field = { role: "textbox", name: "Search" };
  assert.equal(acted({ intent: "press", key: "Shift+Tab", locator: field }), 'press Shift+Tab on textbox "Search"');
  assert.equal(acted({ intent: "press", key: "Escape", role: "document", name: "Shop" }), "press Escape");
});

test("summary says how something was tapped", () => {
  const locator = { role: "row", name: "Oak" };
  assert.equal(acted({ intent: "tap", locator, times: 2 }), 'tap row "Oak" twice');
  assert.equal(acted({ intent: "tap", locator, button: "right", holding: ["Alt", "Shift"] }), 'tap row "Oak" with the right button holding Alt+Shift');
});

test("summary says what a dialog was answered", () => {
  const locator = { role: "button", name: "Rename" };
  assert.equal(acted({ intent: "tap", locator, answers: ["Oak", true, false] }), 'tap button "Rename" answering "Oak", OK, Cancel');
});

test("summary names the files that were uploaded", () => {
  const files = [{ path: "photos/oak.png", bytes: 12, hash: "sha256:0" }, { path: "photos/ash.png", bytes: 9, hash: "sha256:1" }];
  const locator = { role: "button", name: "Add photos" };
  assert.equal(acted({ intent: "upload", locator, files }), 'upload photos/oak.png, photos/ash.png to button "Add photos"');
});

test("summary says where something was dragged", () => {
  const to = { locator: { role: "list", name: "Done" }, node: "n9", role: "list", name: "Done" };
  assert.equal(acted({ intent: "drag", locator: { role: "listitem", name: "Write" }, to }), 'drag listitem "Write" to list "Done"');
});

test("summary describes each stream in one line", () => {
  const { events } = fixture("checkout-fail");
  const lines = events.map(summary);
  assert.equal(lines[0], "wall-clock");
  assert.equal(lines[1], "open http://127.0.0.1:4100/checkout: pass");
  assert.equal(lines[2], "GET http://127.0.0.1:4100/checkout 200 (38 ms)");
  assert.equal(lines[3], "snapshot, version 1");
  assert.equal(lines[4], "frame image/svg+xml");
  assert.equal(lines[5], 'tap button "Checkout": pass');
  assert.equal(lines[7], "diff to version 2: 1 add");
  assert.equal(lines[9], 'type "4242 4242 4242 4242" into textbox "Card number" in dialog "Payment": pass');
  assert.equal(lines[13], "error from page: payment gateway unavailable");
  assert.equal(lines[16], 'assert heading "Order confirmed" visible: fail: no heading "Order confirmed" in tree version 4');
});

test("formatTime shows milliseconds since the run started", () => {
  assert.equal(formatTime(0), "0.0 ms");
  assert.equal(formatTime(1_500_000), "1.5 ms");
  assert.equal(formatTime(1_234_000_000), "1234.0 ms");
});

test("a root op replaces the whole tree, as a navigation does, even when the version starts again", () => {
  const { events } = fixture("checkout-pass");
  const tree = treeAt(events, events.length - 1)!;
  const page: SemanticNode = {
    id: "n0",
    role: "document",
    name: "Receipt",
    states: [],
    actions: [],
    bounds: { x: 0, y: 0, width: 800, height: 600 },
    children: [],
  };
  const next = applyDiff(tree, { from_version: tree.version, to_version: 1, ops: [{ op: "root", node: page }] });
  assert.equal(next.version, 1);
  assert.deepEqual(names(next.root), ["document Receipt"]);
  assert.ok(names(tree.root).includes("heading Order confirmed"), "the input tree is unchanged");
});

test("summary describes the clock events", () => {
  const clock = (body: Record<string, unknown>) => summary({ seq: 0, t: 0, stream: "clock", run: "r", body });
  assert.equal(clock({ kind: "start", mode: "real", wall: "2026-12-20T15:00:00Z" }), "wall-clock");
  assert.equal(
    clock({ kind: "start", mode: "virtual", wall: "2026-01-01T09:00:00Z", seed: 7 }),
    "virtual clock from 2026-01-01T09:00:00Z, seed 7",
  );
  assert.equal(clock({ kind: "advance", from: 0, to: 30_000_000_000, reason: "duration", fired: 2 }), "advance 30000 ms, 2 timers fired");
  assert.equal(clock({ kind: "escaped", api: "Worker setTimeout" }), "escaped the clock: Worker setTimeout");
});

test("exchangesAt pairs each request's steps and says what answered it", () => {
  const { events } = fixture("runs-gated");
  const [index, run, refused, poll] = exchangesAt(events, events.length - 1);
  assert.deepEqual(
    { seq: index?.seq, status: index?.status, answeredBy: index?.answeredBy },
    { seq: 2, status: 200, answeredBy: { kind: "tape", tape: "e2e/tapes/suite/runs.e2e/the-live-view-lists-every-recorded-run.json", entry: 0 } },
  );
  assert.deepEqual(run?.answeredBy, { kind: "fixture", name: "checkout-pass-run" });
  assert.equal(refused?.phase, "refused");
  assert.equal(refused?.seq, 6);
  assert.equal(poll?.periodic, true);
  assert.equal(poll?.phase, "response");
});

test("exchangesAt scrubs: a request answered later is pending, one not yet sent is absent", () => {
  const { events } = fixture("runs-gated");
  const at11 = exchangesAt(events, 11);
  assert.equal(at11.length, 4);
  assert.equal(at11[3]?.phase, "request");
  assert.equal(exchangesAt(events, 9).length, 3);
  assert.equal(exchangesAt(events, 1).length, 0);
});

test("exchangesAt reads bodies that have only a response step", () => {
  const { events } = fixture("checkout-fail");
  const pay = exchangesAt(events, 16).find((x) => x.url === "/api/pay");
  assert.deepEqual({ seq: pay?.seq, status: pay?.status, duration: pay?.duration_ms, answeredBy: pay?.answeredBy }, { seq: 12, status: 502, duration: 31, answeredBy: undefined });
});

test("clockAt gives the virtual clock's wall time at an event", () => {
  const { events } = fixture("runs-gated");
  assert.deepEqual(clockAt(events, 8), { mode: "virtual", start: "2026-01-01T09:00:00Z", seed: 42, position: 0, wall: "2026-01-01T09:00:00.000Z", escaped: [] });
  const later = clockAt(events, 13);
  assert.equal(later?.wall, "2026-01-01T09:00:30.000Z");
  assert.equal(later?.position, 30_000_000_000);
  assert.deepEqual(later?.escaped, [{ seq: 11, api: "Worker setTimeout", detail: "a timer in a dedicated worker runs on real time" }]);
});

test("clockAt reports a wall-clock run, and nothing before a clock is recorded", () => {
  const { events } = fixture("checkout-pass");
  assert.deepEqual(clockAt(events, 3), { mode: "real", start: "2026-12-19T22:00:00Z", escaped: [] });
  assert.equal(clockAt(events.slice(1).map((e, seq) => ({ ...e, seq })), 3), undefined);
});

test("summary describes each step of a request", () => {
  const net = (body: Record<string, unknown>) => summary({ seq: 0, t: 0, stream: "network", run: "r", body: { request: "1", method: "GET", url: "/a", ...body } });
  assert.equal(net({ phase: "request" }), "GET /a sent");
  assert.equal(net({ phase: "response", status: 200, duration_ms: 4 }), "GET /a 200 (4 ms)");
  assert.equal(net({ phase: "response", status: 200, duration_ms: 0, answered_by: { kind: "tape", tape: "e2e/tapes/t.json", entry: 3 } }), "GET /a 200 (0 ms) from tape e2e/tapes/t.json, entry 3");
  assert.equal(net({ phase: "response", status: 204, duration_ms: 0, answered_by: { kind: "fixture", name: "empty" } }), "GET /a 204 (0 ms) from fixture empty");
  assert.equal(net({ phase: "response", status: 200, duration_ms: 9, answered_by: { kind: "pass_through", host: "fonts.example" } }), "GET /a 200 (9 ms) from pass-through fonts.example");
  assert.equal(net({ phase: "response", status: 200 }), "GET /a 200");
  assert.equal(net({ phase: "error", error: "net::ERR_ABORTED", duration_ms: 2 }), "GET /a failed: net::ERR_ABORTED");
  assert.equal(net({ phase: "refused" }), "GET /a refused: no fixture, tape or pass-through answers it");
});

test("startingSnapshot finds the snapshot a run was restored from before the app opened", () => {
  const { events } = fixture("runs-from-snapshot");
  assert.deepEqual(startingSnapshot(events), {
    seq: 1,
    name: "two-runs-one-failed",
    id: "sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d",
    state: "sha256:26e407087548239f4326a8e8a00ec27a7ee668b0a5c3269d26858925c81dfd70",
    bytes: 151,
  });
  assert.equal(startingSnapshot(fixture("checkout-pass").events), undefined);
});

test("an answer that a fault gave is not told as the network's", () => {
  const net = (seq: number, body: Record<string, unknown>) =>
    ({ seq, t: seq, stream: "network" as const, run: "r", body: { request: "1", method: "PUT", url: "/a", status: 502, ...body } });
  const faults = (kind: string) => [{ kind, index: 0 }];
  const given = net(1, { phase: "response", faults: faults("answer") });
  assert.equal(summary(given), "PUT /a 502 from a fault");
  assert.equal(exchangesAt([given], 1)[0]!.byFault, true);
  const late = net(1, { phase: "response", faults: faults("latency") });
  assert.equal(summary(late), "PUT /a 502");
  assert.equal(exchangesAt([late], 1)[0]!.byFault, undefined);
});

test("summary describes Spul's own records on the action stream", () => {
  const { events } = fixture("runs-from-snapshot");
  assert.equal(summary(events[1]!), "restored snapshot two-runs-one-failed (151 bytes)");
  assert.equal(summary({ seq: 0, t: 0, stream: "action", run: "r", body: { source: "spul", event: "session.reaped", idle_ms: 5000 } }), "spul: session.reaped");
  assert.equal(
    summary({ seq: 0, t: 0, stream: "action", run: "r", body: { source: "spul", event: "http.sent", service: "cart", method: "PUT", path: "/api/carts/1/code" } }),
    "send PUT /api/carts/1/code to cart",
  );
});

test("summary describes the commands of a suite that Spul records as it is", () => {
  const action = (body: Record<string, unknown>) => summary({ seq: 0, t: 0, stream: "action", run: "r", body });
  const bidi = (command: string, params: unknown) => action({ source: "bidi", id: 7, command, params });
  assert.equal(bidi("browsingContext.navigate", { context: "C1", url: "http://shop.test/", wait: "complete" }), "browsingContext.navigate http://shop.test/");
  assert.equal(bidi("browsingContext.locateNodes", { locator: { type: "css", value: "#email" } }), "browsingContext.locateNodes css #email");
  assert.equal(bidi("browsingContext.locateNodes", { locator: { type: "accessibility", value: { role: "link" } } }), 'browsingContext.locateNodes accessibility {"role":"link"}');
  assert.equal(bidi("browsingContext.getTree", {}), "browsingContext.getTree");
  assert.equal(action({ source: "bidi", reply_to: 7, ok: true }), "browser answered command 7");
  assert.equal(action({ source: "bidi", reply_to: 7, ok: false, error: "no such node", message: "it went" }), "command 7 failed: no such node: it went");

  const http = (method: string, path: string, body: unknown = null) => action({ source: "webdriver", id: 3, method, path, body });
  assert.equal(http("POST", "/session", { capabilities: {} }), "POST /session");
  assert.equal(http("DELETE", "/session/0a38"), "DELETE /session/…");
  assert.equal(http("POST", "/session/0a38/url", { url: "http://shop.test/" }), "POST url http://shop.test/");
  assert.equal(http("POST", "/session/0a38/element", { using: "css selector", value: "#email" }), "POST element css selector #email");
  assert.equal(http("POST", "/session/0a38/element/f.25.d.18.e.3/click", {}), "POST element/…/click");
  assert.equal(http("POST", "/session/0a38/element/f.25.d.18.e.3/value", { text: "ada" }), 'POST element/…/value "ada"');
  assert.equal(action({ source: "webdriver", reply_to: 3, status: 200 }), "browser answered request 3");
  assert.equal(action({ source: "webdriver", reply_to: 3, status: 404 }), "request 3 failed: 404");
});

test("summary describes the commands of a Cypress suite", () => {
  const action = (body: Record<string, unknown>) => summary({ seq: 0, t: 0, stream: "action", run: "r", body: { source: "cypress", ...body } });
  assert.equal(action({ id: 1, command: "type", args: ["ada", { force: true }], test: "shop > signs in" }), 'cy.type("ada", {"force":true}) in shop > signs in');
  assert.equal(action({ id: 2, command: "click", args: [] }), "cy.click()");
  assert.equal(action({ id: 3, command: "then", args: ["function"] }), 'cy.then("function")');
  assert.equal(action({ reply_to: 1, ok: true }), "Cypress finished command 1");
  assert.equal(action({ reply_to: 1, ok: false, error: "never found it" }), "command 1 failed: never found it");
  assert.equal(action({ ok: false, error: "the app broke" }), "test failed: the app broke");
});

const span = (seq: number, id: string, parent?: string, attributes?: Record<string, unknown>): TimelineEvent => ({
  seq,
  t: 0,
  stream: "span",
  run: "r",
  origin: { process: "service:a", trace_id: "t1", span_id: id, ...(parent === undefined ? {} : { parent_span_id: parent }) },
  body: { name: id, kind: "server", start_unix_nano: "1", end_unix_nano: "2", ...(attributes ? { attributes } : {}) },
});
const sent = (seq: number, url: string): TimelineEvent => ({
  seq,
  t: 0,
  stream: "network",
  run: "r",
  origin: { process: "browser", trace_id: "t1", span_id: "s0" },
  body: { phase: "request", request: String(seq), method: "GET", url },
});
const shape = (steps: TraceStep[] | undefined): unknown => steps?.map((s) => (s.under.length ? [s.event.seq, shape(s.under)] : s.event.seq));

test("a span goes under its parent whichever arrives first, and a root one under the request it names", () => {
  const events = [sent(0, "http://a.test/one?x=1"), sent(1, "http://a.test/two"), span(2, "child", "root"), span(3, "root", "s0", { "url.path": "/one" })];
  assert.deepEqual(shape(traceAt(events, 0)), [[0, [[3, [2]]]], 1]);
});

/** A request from a service, whose trace header names the action's span. */
const call = (seq: number, method: string, url: string, process = "browser"): TimelineEvent => {
  const event = sent(seq, url);
  return { ...event, origin: { ...event.origin!, process }, body: { ...event.body, method } };
};

test("each of two calls to the same place gets its own span", () => {
  const events = [call(0, "POST", "http://a.test/quote"), call(1, "POST", "http://a.test/quote"), span(2, "x", "s0", { "url.path": "/quote" }), span(3, "y", "s0", { "url.path": "/quote" })];
  assert.deepEqual(shape(traceAt(events, 0)), [[0, [2]], [1, [3]]]);
});

test("a span goes under the call with its method and host too", () => {
  const events = [call(0, "GET", "http://a.test/cart"), call(1, "PUT", "http://b.test/cart"), call(2, "PUT", "http://a.test/cart")];
  const put = (attributes: Record<string, unknown>) => shape(traceAt([...events, span(3, "x", "s0", attributes)], 0));
  assert.deepEqual(put({ "http.request.method": "PUT", "url.path": "/cart", "server.address": "a.test" }), [0, 1, [2, [3]]]);
  assert.deepEqual(put({ "http.method": "PUT", "http.url": "http://a.test/cart?x=1" }), [0, 1, [2, [3]]]);
});

test("a call recorded with its trace alone takes its spans too", () => {
  const first = call(0, "POST", "http://a.test/quote", "service:b");
  const { span_id: _, ...origin } = first.origin!;
  const events = [{ ...first, origin }, span(1, "x", "s0", { "http.method": "POST", "http.target": "/quote" })];
  assert.deepEqual(shape(traceAt(events, 0)), [[0, [1]]]);
});

test("a span that names no call, or only one its own process sent, is under none", () => {
  const events = [call(0, "PUT", "http://a.test/cart"), call(1, "POST", "http://b.test/quote", "service:a")];
  assert.deepEqual(shape(traceAt([...events, span(2, "x", "s0")], 0)), [0, 1, 2]);
  assert.deepEqual(shape(traceAt([...events, span(2, "x", "s0", { "url.path": "/quote" })], 0)), [0, 1, 2]);
});

test("a browserless run's test is its client, not a service", () => {
  const run = (process: string): TimelineEvent => ({ ...sent(0, "/"), origin: { process } });
  assert.deepEqual(lanesOf([run("test"), run("spul")]), []);
  assert.deepEqual(lanesOf([run("spul"), run("service:a"), run("test")]).map((l) => l.process), ["test", "service:a", "spul"]);
});

test("a span whose parent never arrived, or that is its own, still shows", () => {
  assert.deepEqual(shape(traceAt([sent(0, "http://a.test/"), span(1, "x", "gone"), span(2, "y")], 0)), [0, 1, 2]);
  assert.deepEqual(shape(traceAt([span(0, "a", "b"), span(1, "b", "a"), span(2, "c", "c")], 0)), [0, 1, 2]);
  assert.equal(traceAt([{ ...sent(0, "/"), origin: { process: "browser" } }], 0), undefined);
});

test("a step on a part of a name, and a count, read as they were asked", () => {
  const step = (body: Record<string, unknown>): string => summary({ seq: 0, t: 0, stream: "action", run: "r", body });
  const row = { role: "row", contains: "ada@example.com" };
  assert.equal(step({ intent: "tap", locator: { role: "button", name: "Delete", within: row } }), 'tap button "Delete" in row containing "ada@example.com"');
  assert.equal(step({ intent: "assert", locator: row, expect: { count: 3 } }), 'assert row containing "ada@example.com" count 3');
  assert.equal(step({ intent: "assert", locator: row, expect: { selected: true, current: false } }), 'assert row containing "ada@example.com" selected, not current');
  assert.equal(step({ intent: "assert", expect: { url: "/cart?*" } }), 'assert url "/cart?*"');
});
