// The live view is Spul's own app under test, so every control must be
// findable by role and name. These tests render the view for every fixture
// and look at it the way Spul will: through its semantic outline.
import { test } from "node:test";
import assert from "node:assert/strict";
import { find, outline, type AxNode } from "../src/outline.ts";
import type { Locator } from "../src/outline.ts";
import { REMEMBERED_RUN, compared, formatHash, initial, loaded, parseHash, render, startingRun, update, type State } from "../src/view.ts";
import type { DivergeResult, Run } from "../src/model.ts";
import { fixture, fixtureIds } from "./helpers.ts";

const blobUrl = (hash: string) => `timelines/blobs/${hash.slice(7)}`;

function withRuns(): State {
  return { ...initial(), runs: fixtureIds().map((id) => fixture(id).run) };
}

function open(id: string, seq?: number): State {
  const { run, events, divergence } = fixture(id);
  let state = loaded(withRuns(), run, events, divergence);
  if (seq !== undefined) state = update(state, { type: "event", seq });
  return state;
}

function one(ax: AxNode, locator: Locator): AxNode {
  const found = find(ax, locator);
  assert.equal(found.length, 1, `expected one ${JSON.stringify(locator)}, found ${found.length}`);
  return found[0]!;
}

const view = (state: State): AxNode => outline(render(state, blobUrl));

test("before any run is chosen the view says what to do", () => {
  const ax = view(withRuns());
  one(ax, { role: "heading", name: "Spul live view" });
  one(ax, { role: "navigation", name: "Runs" });
  for (const name of new Set(fixtureIds().map((id) => fixture(id).run.test ?? id))) one(ax, { role: "button", name, within: { role: "navigation", name: "Runs" } });
  one(ax, { role: "note", name: "Choose a run to see its timeline." });
  assert.equal(find(ax, { role: "table", name: "Events" }).length, 0);
});

/** A run of a test, as Spul records it. */
const ran = (id: string, at: string, outcome: Run["outcome"], name?: string): Run => ({
  id,
  started_at: `2027-01-02T${at}Z`,
  outcome,
  nondeterminism: [],
  ...(name === undefined ? {} : { test: name }),
});
const PAYS = "@acme/shop::pays for a mug";
const ADDS = "@acme/shop::adds a mug";

/** The run list, top to bottom: its headings and buttons. */
function listed(state: State): string[] {
  const out: string[] = [];
  const walk = (node: AxNode): void => {
    if (node.role === "heading" || node.role === "button") out.push(`${node.role} ${node.name}`);
    node.children.forEach(walk);
  };
  walk(one(view(state), { role: "navigation", name: "Runs" }));
  return out;
}

test("the run list names each test once, by its newest run, with failures first", () => {
  const runs = [
    ran("r-1", "10:00:00", "fail", ADDS),
    ran("r-2", "10:00:01", "pass", PAYS),
    ran("r-4", "11:00:01", "fail", PAYS),
    ran("r-3", "11:00:00", "pass", ADDS),
    ran("r-5", "11:00:02", "tool_error", "@acme/shop::logs in"),
    ran("r-6", "11:00:03", "running", "@acme/shop::searches"),
    ran("r-7", "11:00:04", "fail", "@acme/admin::logs in"),
  ];
  // ADDS failed once and passes now, so it is not among the failures.
  assert.deepEqual(listed({ ...initial(), runs }), [
    "heading Runs",
    "heading Failed",
    "button @acme/admin::logs in",
    `button ${PAYS}`,
    "heading Spul could not tell",
    "button @acme/shop::logs in",
    "heading Running",
    "button @acme/shop::searches",
    "heading Passed",
    `button ${ADDS}`,
  ]);
});

test("of a test's runs in one second, the one with the higher count is its newest", () => {
  const runs = [ran("r-1-9", "10:00:00", "pass", PAYS), ran("r-1-10", "10:00:00", "fail", PAYS)];
  assert.deepEqual(one(view({ ...initial(), runs }), { role: "button", name: PAYS }).el!.onClick, { type: "run", id: "r-1-10" });
  assert.deepEqual(listed({ ...initial(), runs: runs.reverse() }), ["heading Runs", "heading Failed", `button ${PAYS}`]);
});

test("runs that name no test, such as builds, are listed by id after the tests", () => {
  const runs = [ran("r-1", "10:00:00", "fail"), ran("r-2", "10:00:01", "pass"), ran("r-3", "09:00:00", "pass", PAYS)];
  assert.deepEqual(listed({ ...initial(), runs }), [
    "heading Runs",
    "heading Passed",
    `button ${PAYS}`,
    "heading Runs that name no test",
    "button r-2",
    "button r-1",
  ]);
});

test("a test that fails in one browser is not hidden by its pass in another", () => {
  const on = (run: Run, browser: string): Run => ({ ...run, platform: { name: "web", browser } });
  const runs = [on(ran("r-1", "10:00:00", "fail", PAYS), "chrome"), on(ran("r-2", "10:00:01", "pass", PAYS), "firefox"), on(ran("r-3", "10:00:02", "pass", ADDS), "firefox")];
  assert.deepEqual(listed({ ...initial(), runs }), [
    "heading Runs",
    "heading Failed",
    `button ${PAYS} (chrome)`,
    "heading Passed",
    `button ${ADDS}`,
    `button ${PAYS} (firefox)`,
  ]);
});

test("a test's button opens its newest run, and its earlier runs are listed while one of its runs is open", () => {
  const runs = [ran("r-1", "10:00:00", "pass", PAYS), ran("r-2", "11:00:00", "fail", PAYS), ran("r-3", "11:00:01", "pass", ADDS)];
  const state = { ...initial(), runs };
  const button = one(view(state), { role: "button", name: PAYS });
  assert.deepEqual(button.el!.onClick, { type: "run", id: "r-2" });
  assert.deepEqual(button.states, []);
  assert.equal(find(view(state), { role: "button", name: "r-1" }).length, 0);

  const newest = view(loaded(state, runs[1]!, []));
  assert.deepEqual(one(newest, { role: "button", name: PAYS }).states, ["current"]);
  const earlier = { role: "list", name: `Earlier runs of ${PAYS}` };
  const old = one(newest, { role: "button", name: "r-1", within: earlier });
  assert.deepEqual(old.el!.onClick, { type: "run", id: "r-1" });
  assert.equal(old.el!.attrs["aria-describedby"], "run-outcome-r-1");

  const older = view(loaded(state, runs[0]!, []));
  assert.deepEqual(one(older, { role: "button", name: PAYS }).states, []);
  assert.deepEqual(one(older, { role: "button", name: "r-1", within: earlier }).states, ["current"]);
});

test("a run of a test is headed by the test's name, and says which run it is", () => {
  const run = ran("r-1", "10:00:00", "pass", PAYS);
  const ax = view(loaded({ ...initial(), runs: [run] }, run, []));
  one(ax, { role: "heading", name: PAYS });
  one(ax, { role: "note", name: "Run r-1" });
  assert.equal(find(ax, { role: "heading", name: "Run r-1" }).length, 0);
});

test("a load error is shown as an alert", () => {
  const ax = view({ ...initial(), error: "Could not load runs: 404" });
  one(ax, { role: "alert", name: "Could not load runs: 404" });
});

test("loading a run selects it, shows its outcome and selects its last event", () => {
  const state = open("checkout-fail");
  assert.equal(state.seq, 16);
  const ax = view(state);
  assert.deepEqual(one(ax, { role: "button", name: "checkout-fail" }).states, ["current"]);
  assert.deepEqual(one(ax, { role: "button", name: "checkout-pass" }).states, []);
  one(ax, { role: "heading", name: "Run checkout-fail" });
  // Each run's outcome is part of its description, not hidden from assistive tech.
  const badge = one(ax, { role: "button", name: "checkout-fail" }).el!;
  assert.equal(badge.attrs["aria-describedby"], "run-outcome-checkout-fail");
  one(ax, { role: "status", name: "Outcome: fail" });
  one(ax, { role: "listitem", name: "live:checkout-app", within: { role: "list", name: "Declared nondeterminism" } });
  one(ax, { role: "region", name: "Event 16" });
});

for (const id of fixtureIds()) {
  test(`the live view renders every event of ${id}`, () => {
    const { events } = fixture(id);
    for (const event of events) {
      const ax = view(open(id, event.seq));
      one(ax, { role: "button", name: `Event ${event.seq}`, within: { role: "table", name: "Events" } });
      const detail = one(ax, { role: "region", name: `Event ${event.seq}` });
      one(detail, { role: "heading", name: `Event ${event.seq}` });
      assert.equal(find(detail, { role: "list", name: "Semantic tree" }).length + find(detail, { role: "note", name: "No tree recorded yet." }).length, 1);
      assert.equal(find(detail, { role: "img" }).length + find(detail, { role: "note", name: "No frame recorded yet." }).length, 1);
    }
  });
}

test("the tree at an event shows each node by role and name", () => {
  const ax = view(open("checkout-pass", 8));
  const tree = one(ax, { role: "list", name: "Semantic tree" });
  one(tree, { role: "listitem", name: 'button "Pay"', within: { role: "listitem", name: 'dialog "Payment"' } });
  one(ax, { role: "heading", name: "Semantic tree (version 2)" });
});

test("tree nodes show their value", () => {
  const ax = view(open("checkout-pass", 10));
  one(ax, { role: "listitem", name: 'textbox "Card number" = "4242 4242 4242 4242"' });
});

test("the frame at an event names the event it was recorded at", () => {
  const ax = view(open("checkout-pass", 7));
  one(ax, { role: "img", name: "Frame from event 4" });
  const node = find(outline(render(open("checkout-pass", 7), blobUrl)), { role: "img" });
  assert.equal(node.length, 1);
});

test("the network log lists every exchange with its status", () => {
  const ax = view(open("checkout-fail"));
  const log = one(ax, { role: "table", name: "Network log" });
  assert.equal(find(log, { role: "row" }).length, 4); // header and three exchanges
  // Chromium does not name rows from their content, so each row says what it is.
  one(log, { role: "row", name: "Event 12 POST /api/pay 502 31 ms, answered by the network" });
  one(log, { role: "cell", name: "502", within: { role: "row", name: "Event 12 POST /api/pay 502 31 ms, answered by the network" } });
});

const BASE = "http://127.0.0.1:7778/timelines";
const TAPE = "e2e/tapes/suite/runs.e2e/the-live-view-lists-every-recorded-run.json";

test("the network log says what answered each request in a gated world", () => {
  const log = one(view(open("runs-gated")), { role: "table", name: "Network log" });
  assert.equal(find(log, { role: "row" }).length, 5); // header and four requests, one row each
  one(log, { role: "row", name: `Event 2 GET ${BASE}/index.json 200 0 ms, answered by tape ${TAPE}, entry 0` });
  one(log, { role: "row", name: `Event 4 GET ${BASE}/checkout-pass/run.json 200 0 ms, answered by fixture checkout-pass-run` });
  one(log, { role: "row", name: `Event 10 GET ${BASE}/index.json 200 0 ms, answered by tape ${TAPE}, entry 1, a poll` });
});

test("a refused request is named in an alert and in the network log", () => {
  const ax = view(open("runs-gated"));
  one(ax, { role: "alert", name: `Refused at event 6: GET ${BASE}/search-running/run.json: no fixture, tape or pass-through answers it` });
  one(ax, { role: "row", name: `Event 6 GET ${BASE}/search-running/run.json refused`, within: { role: "table", name: "Network log" } });
});

test("the network log is scrubbed with the timeline", () => {
  let ax = view(open("runs-gated", 11));
  one(ax, { role: "heading", name: "Network at event 11" });
  one(ax, { role: "row", name: `Event 10 GET ${BASE}/index.json pending, a poll` });
  ax = view(open("runs-gated", 5));
  assert.equal(find(ax, { role: "row", name: `Event 6 GET ${BASE}/search-running/run.json refused` }).length, 0);
  assert.equal(find(ax, { role: "alert" }).length, 0, "nothing is refused yet");
  one(ax, { role: "row", name: `Event 4 GET ${BASE}/checkout-pass/run.json 200 0 ms, answered by fixture checkout-pass-run` });
  ax = view(open("runs-gated", 1));
  one(ax, { role: "note", name: "No network exchanges by event 1." });
});

test("the clock shows a virtual run's wall time at the chosen event", () => {
  let clock = one(view(open("runs-gated", 8)), { role: "region", name: "Clock" });
  one(clock, { role: "note", name: "Virtual clock from 2026-01-01T09:00:00Z, seed 42" });
  one(clock, { role: "note", name: "At event 8: 2026-01-01T09:00:00.000Z, 0 ms after the start" });
  one(clock, { role: "note", name: "Nothing has escaped the clock by event 8." });
  clock = one(view(open("runs-gated", 13)), { role: "region", name: "Clock" });
  one(clock, { role: "note", name: "At event 13: 2026-01-01T09:00:30.000Z, 30000 ms after the start" });
  const escaped = one(clock, { role: "list", name: "Escaped the clock" });
  one(escaped, { role: "listitem", name: "Event 11: Worker setTimeout, a timer in a dedicated worker runs on real time" });
});

test("a wall-clock run says its time was not controlled", () => {
  const clock = one(view(open("checkout-pass")), { role: "region", name: "Clock" });
  one(clock, { role: "note", name: "Wall clock from 2026-12-19T22:00:00Z: this run's time was not controlled." });
});

test("a run with no network exchanges says so", () => {
  const { run, events } = fixture("checkout-pass");
  const quiet = events.filter((e) => e.stream !== "network").map((e, seq) => ({ ...e, seq }));
  const ax = view(loaded(withRuns(), run, quiet));
  one(ax, { role: "note", name: `No network exchanges by event ${quiet.length - 1}.` });
});

test("stream checkboxes hide and show events", () => {
  let state = open("checkout-pass");
  let ax = view(state);
  assert.deepEqual(one(ax, { role: "checkbox", name: "network", within: { role: "group", name: "Streams" } }).states, ["checked"]);
  assert.equal(find(ax, { role: "button", name: "Event 2" }).length, 1);

  state = update(state, { type: "stream", stream: "network" });
  ax = view(state);
  assert.deepEqual(one(ax, { role: "checkbox", name: "network" }).states, []);
  assert.equal(find(ax, { role: "button", name: "Event 2", within: { role: "table", name: "Events" } }).length, 0);
  assert.equal(find(ax, { role: "button", name: "Event 3", within: { role: "table", name: "Events" } }).length, 1);

  state = update(state, { type: "stream", stream: "network" });
  assert.equal(find(view(state), { role: "button", name: "Event 2" }).length, 1);
});

test("selecting an event moves the detail to it and marks it current", () => {
  const ax = view(open("checkout-pass", 5));
  assert.deepEqual(one(ax, { role: "button", name: "Event 5" }).states, ["current"]);
  assert.deepEqual(one(ax, { role: "button", name: "Event 6" }).states, []);
  one(ax, { role: "region", name: "Event 5" });
});

test("an event that does not exist is ignored", () => {
  const state = open("checkout-pass");
  assert.equal(update(state, { type: "event", seq: 999 }).seq, state.seq);
});

test("a tool_error run says it is neither a pass nor a fail", () => {
  const ax = view(open("login-tool-error"));
  one(ax, { role: "status", name: "Outcome: tool_error" });
  one(ax, { role: "note", name: "Spul itself failed during this run: this is neither a pass nor a fail." });
});

test("the location hash round-trips the selected run and event", () => {
  assert.equal(formatHash(open("checkout-fail", 3)), "#run=checkout-fail&event=3");
  assert.equal(formatHash(withRuns()), "");
  assert.deepEqual(parseHash("#run=checkout-fail&event=3"), { run: "checkout-fail", event: 3 });
  assert.deepEqual(parseHash("#run=a%20b"), { run: "a b" });
  assert.deepEqual(parseHash(""), {});
  assert.deepEqual(parseHash("#event=x"), {});
});

test("a tree event whose body is a blob reference does not break the view", () => {
  const { run, events } = fixture("checkout-pass");
  const odd = [...events, { seq: events.length, t: events.at(-1)!.t + 1, stream: "tree" as const, run: run.id, body: { blob: "sha256:" + "0".repeat(64) } }];
  const ax = view(loaded(withRuns(), run, odd));
  one(ax, { role: "region", name: `Event ${events.length}` });
  one(ax, { role: "heading", name: "Semantic tree (version 4)" });
});

test("node ids with spaces still give valid description ids", () => {
  const { run, events } = fixture("search-running");
  const renamed = events.map((e) => ({ ...e, body: JSON.parse(JSON.stringify(e.body).replaceAll('"n1"', '"n 1"')) as typeof e.body }));
  const ax = view(loaded(withRuns(), run, renamed));
  const item = one(ax, { role: "listitem", name: 'searchbox "Search parts" = "valve"' }).el!;
  assert.doesNotMatch(String(item.attrs["aria-describedby"]), /\s/);
});

test("a run that started from a snapshot names it", () => {
  const ax = view(open("runs-from-snapshot", 7));
  one(ax, { role: "heading", name: "Starting state" });
  one(ax, { role: "note", name: "Snapshot two-runs-one-failed, restored at event 1 before the app opened" });
  one(ax, { role: "note", name: "Snapshot id sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d, 151 bytes of browser state" });
});

test("a run with no snapshot says it started from an empty browser", () => {
  one(view(open("checkout-pass")), { role: "note", name: "An empty browser: this run did not start from a snapshot." });
});

test("a running run whose app has not opened does not yet say how it started", () => {
  const { run, events } = fixture("runs-from-snapshot");
  const ax = view(loaded(withRuns(), { ...run, outcome: "running" }, events.slice(0, 1)));
  one(ax, { role: "note", name: "Not known yet: the app has not opened." });
  assert.equal(find(ax, { role: "note", name: "An empty browser: this run did not start from a snapshot." }).length, 0);
});

test("a run that diverged from its baseline leads with the first difference", () => {
  const ax = view(open("checkout-fail"));
  const region = one(ax, { role: "region", name: "First divergence from checkout-pass" });
  one(region, { role: "note", name: "event 12 (network): POST /api/pay: status is 502; the baseline checkout-pass had 200 at event 12" });
  one(region, { role: "note", name: "This run, event 12: POST /api/pay 502 (31 ms)" });
  one(region, { role: "note", name: "Baseline checkout-pass, event 12: POST /api/pay 200 (27 ms)" });
  one(region, { role: "note", name: "10 events matched before it." });
  for (const name of ["This run before, event 8", "This run after, event 15", "Baseline before, event 8", "Baseline after, event 15"]) {
    one(region, { role: "img", name });
  }
  // It comes before the event list, so it is the first thing read.
  const main = one(ax, { role: "main" });
  const order = main.children.map((c) => `${c.role} ${c.name}`);
  assert.ok(order.indexOf("region First divergence from checkout-pass") < order.indexOf("table Events"), order.join(" | "));
});

test("the divergence's button selects the differing event", () => {
  const state = open("checkout-fail");
  const button = one(view(state), { role: "button", name: "Show event 12", within: { role: "region", name: "First divergence from checkout-pass" } });
  const msg = button.el!.onClick!;
  assert.deepEqual(msg, { type: "event", seq: 12 });
  one(view(update(state, msg)), { role: "region", name: "Event 12" });
});

test("a divergence that arrives after its run joins it, and no other run", () => {
  const { run, events, divergence } = fixture("checkout-fail");
  const chosen = update(loaded(withRuns(), run, events), { type: "event", seq: 3 });
  const joined = compared(chosen, run.id, divergence!);
  one(view(joined), { role: "region", name: "First divergence from checkout-pass" });
  assert.equal(joined.seq, 3);
  assert.equal(compared(chosen, "checkout-pass", divergence!), chosen);
});

test("a run with no recorded divergence shows none", () => {
  const ax = view(open("checkout-pass"));
  assert.equal(find(ax, { role: "region", name: "First divergence from checkout-fail" }).length, 0);
  assert.equal(find(ax, { role: "region" }).filter((r) => r.name.startsWith("First divergence")).length, 0);
});

test("a run that matches its baseline says so", () => {
  const { run, events } = fixture("checkout-pass");
  const same: DivergeResult = { run: run.id, baseline: "checkout-pass-earlier", outcome: "same", aligned: 17, same_inputs: true, bytes: 120 };
  const region = one(view(loaded(withRuns(), run, events, same)), { role: "region", name: "First divergence from checkout-pass-earlier" });
  one(region, { role: "note", name: "None: all 17 events match the baseline." });
});

test("a missing or extra event says which run lacks it", () => {
  const { run, events, divergence } = fixture("checkout-fail");
  const { event, ...rest } = divergence!.first!;
  const missing: DivergeResult = { ...divergence!, first: { ...rest, kind: "missing" } };
  let region = one(view(loaded(withRuns(), run, events, missing)), { role: "region", name: "First divergence from checkout-pass" });
  one(region, { role: "note", name: "This run has no event here." });
  assert.equal(find(region, { role: "button" }).length, 0, "there is no event of this run to show");
  const { counterpart, ...rest2 } = divergence!.first!;
  const extra: DivergeResult = { ...divergence!, first: { ...rest2, kind: "extra", event: event! } };
  void counterpart;
  region = one(view(loaded(withRuns(), run, events, extra)), { role: "region", name: "First divergence from checkout-pass" });
  one(region, { role: "note", name: "Baseline checkout-pass has no event here." });
});

test("the same inputs with a different result is called undeclared nondeterminism", () => {
  const { run, events, divergence } = fixture("checkout-fail");
  const flaky: DivergeResult = { ...divergence!, same_inputs: true, nondeterminism: { escaped: "network POST /api/pay" } };
  const region = one(view(loaded(withRuns(), run, events, flaky)), { role: "region", name: "First divergence from checkout-pass" });
  one(region, { role: "alert", name: "Undeclared nondeterminism: the same inputs as checkout-pass gave a different result. Escaped: network POST /api/pay" });
});

test("a divergence that could not be read says so and still shows the run", () => {
  const { run, events } = fixture("checkout-fail");
  const ax = view(loaded(withRuns(), run, events, { error: "diverge.json: 500 Internal Server Error" }));
  const region = one(ax, { role: "region", name: "First divergence" });
  one(region, { role: "note", name: "The divergence could not be read: diverge.json: 500 Internal Server Error" });
  one(ax, { role: "table", name: "Events" });
});

test("the view opens the deep link's run, else the run chosen last if it is still there", () => {
  const runs = withRuns().runs;
  assert.equal(REMEMBERED_RUN, "spul.view.selected");
  assert.deepEqual(startingRun({ run: "checkout-fail", event: 3 }, "checkout-pass", runs), { run: "checkout-fail", event: 3 });
  assert.deepEqual(startingRun({}, "checkout-pass", runs), { run: "checkout-pass" });
  assert.deepEqual(startingRun({}, "a run since removed", runs), {});
  assert.deepEqual(startingRun({}, null, runs), {});
});

const QUERY = "query SELECT percent FROM discount_tiers WHERE code = $1 AND min_cents <= $2: 2 rows";

test("each process has a lane, the client's first and Spul's own last", () => {
  const ax = view(open("discount-fail", 8));
  const processes = one(ax, { role: "region", name: "Processes" });
  const lanes = find(processes, { role: "list" }).map((l) => l.name);
  assert.deepEqual(lanes, ["Lane of browser", "Lane of service:cart", "Lane of service:pricing", "Lane of spul"]);
  const { events } = fixture("discount-fail");
  assert.equal(find(processes, { role: "button" }).length, events.length, "every event is in one lane");
  const pricing = one(processes, { role: "list", name: "Lane of service:pricing" });
  assert.deepEqual(one(pricing, { role: "button", name: `8: ${QUERY}` }).states, ["current"]);
});

test("the lanes move together: each says what its process had last done by the chosen event", () => {
  const notes = (seq: number) => find(one(view(open("discount-fail", seq)), { role: "region", name: "Processes" }), { role: "note" }).map((n) => n.name);
  const at8 = notes(8);
  assert.ok(at8.includes("service:cart, by event 8: POST http://pricing.spul.test/quote sent (event 6)"), at8.join("\n"));
  assert.ok(at8.includes(`service:pricing, by event 8: ${QUERY} (event 8)`));
  assert.ok(notes(3).includes("service:pricing had done nothing by event 3"));
});

test("choosing an event in a lane selects it", () => {
  const state = open("discount-fail", 3);
  const button = one(view(state), { role: "button", name: `8: ${QUERY}` }).el!;
  assert.deepEqual(button.onClick, { type: "event", seq: 8 });
  one(view(update(state, button.onClick!)), { role: "region", name: "Event 8" });
});

test("a run with one client has no lanes and no trace", () => {
  for (const id of ["checkout-pass", "runs-gated"]) {
    const ax = view(open(id));
    assert.equal(find(ax, { role: "region", name: "Processes" }).length, 0);
    assert.equal(find(ax, { role: "list", name: "Trace" }).length, 0);
  }
});

test("the trace of an event shows spans under the call that caused them", () => {
  const ax = view(open("discount-fail", 14));
  const trace = one(one(ax, { role: "region", name: "Trace of event 14" }), { role: "list", name: "Trace" });
  one(trace, { role: "listitem", name: '3: browser: tap button "Apply": pass' });
  const call = { role: "listitem", name: "6: service:cart: POST http://pricing.spul.test/quote sent" };
  const served = { role: "listitem", name: "16: service:pricing: span POST /quote (1.1 ms)", within: call };
  one(trace, served);
  one(trace, { role: "listitem", name: "15: service:pricing: span SELECT discount_tiers (0.5 ms)", within: served });
  assert.deepEqual(one(trace, { role: "listitem", name: "14: browser: diff to version 2: 1 change" }).states, ["current"]);
  // Nothing from before the action.
  assert.equal(find(trace, { role: "listitem", name: "1: browser: open http://checkout.test/: pass" }).length, 0);
  one(view(open("discount-fail", 0)), { role: "note", name: "Event 0 has no trace." });
});

test("the divergence lists the causes behind it, each a way to its event", () => {
  const ax = view(open("discount-fail"));
  const because = one(one(ax, { role: "region", name: "First divergence from discount-pass" }), { role: "list", name: "Because" });
  const query = {
    role: "listitem",
    name: "service:pricing's query SELECT percent FROM discount_tiers WHERE code = $1 AND min_cents <= $2: rows is 2, was 1",
  };
  assert.deepEqual(one(because, { role: "button", name: "Show event 8", within: query }).el!.onClick, { type: "event", seq: 8 });
  assert.equal(find(because, { role: "listitem" }).length, 3);
});

test("the network log says which service sent a call", () => {
  const log = one(view(open("discount-fail")), { role: "table", name: "Network log" });
  one(log, { role: "row", name: "Event 6 POST http://pricing.spul.test/quote from service:cart 200 0 ms, answered by the network" });
  one(log, { role: "row", name: "Event 4 PUT http://checkout.test/api/carts/1/code 200 0 ms, answered by the network" });
});

test("the network log says that a fault gave an answer", () => {
  const { run, events, divergence } = fixture("discount-fail");
  const faults = [{ kind: "answer", index: 0 }];
  const given = events.map((e) => (e.stream === "network" ? { ...e, body: { ...e.body, faults } } : e));
  const log = one(view(loaded(withRuns(), run, given, divergence)), { role: "table", name: "Network log" });
  one(log, { role: "row", name: "Event 4 PUT http://checkout.test/api/carts/1/code 200 0 ms, answered by a fault" });
});
