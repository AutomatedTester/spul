// @live spul-daemon: a real Spul daemon runs both services, on Postgres databases of their own.
// The pricing service is declared as one Spul has no probe for, so nothing
// records what it does. The agent gives it its probe.
import assert from "node:assert/strict";
import { SpulError, type RunResult } from "../../../client/ts/src/index.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

/** A test whose world runs both services. */
const TEST = "@spul/checkout::API: paying for a cart prices it once and queues its receipt";
const PROBED = 'runtime = "python"';
const UNPROBED = 'runtime = "other"';

/** Runs `use` in a session of TEST with no browser, and gives its run. */
async function inSession(agent: Agent, use: (session: string) => Promise<void>): Promise<string> {
  const { session, run } = await agent.call("session.new", { test: TEST, client: "none" });
  await use(session);
  await agent.call("session.end", { session });
  return run!;
}

/** Whether pricing was asked for a quote once, or why Spul cannot say. */
async function quoted(agent: Agent, session: string): Promise<{ outcome: string; detail: string }> {
  const subject = { stream: "service", process: "service:pricing", kind: "request", phase: "received", path: "/quote" } as const;
  try {
    return await agent.call("assert.history", { session, predicate: "once", subject });
  } catch (error) {
    if (error instanceof SpulError && error.kind === "invalid_params") return { outcome: "refused", detail: error.message };
    throw error;
  }
}

scenario("spul-probe-service", "pricing gets the probe it was declared without", {
  project: { suites: ["services.e2e.ts"] },
  seed: async (project) => {
    project.edit("spul.toml", PROBED, UNPROBED);
    project.commit("Run pricing without a probe");
  },
  moves: (project) => ({
    "See what is missing": async (agent) => {
      await inSession(agent, async (session) => {
        const { outcome, detail } = await quoted(agent, session);
        assert.equal(outcome, "refused", detail);
        assert.match(detail, /service pricing runs without a probe/);
      });
    },
    "Turn the probe on": async () => {
      project.edit("spul.toml", UNPROBED, PROBED);
    },
    "Prove that it records": async (agent) => {
      const run = await inSession(agent, async (session) => {
        const created = await agent.call("http.send", { session, service: "cart", method: "POST", path: "/api/carts" });
        assert.equal(created.outcome, "answered");
        const { outcome, detail } = await quoted(agent, session);
        assert.equal(outcome, "pass", detail);
      });
      agent.keep("probed run", run);
    },
    "Look for what the probe cannot see": async (agent) => {
      const { events } = await agent.call("timeline.query", { run: agent.kept<string>("probed run"), streams: ["service", "clock"] });
      const bodies = events.map((e) => ({ process: e.origin?.process, ...(e.body as { kind?: string; api?: string }) }));
      // The clock stream always starts so: without it, no escape would show.
      assert.ok(bodies.some((b) => b.kind === "start"));
      agent.keep("escaped", bodies.filter((b) => b.kind === "escaped").map((b) => b.api));
      agent.keep("queries", bodies.filter((b) => b.kind === "query" && b.process === "service:pricing").length);
    },
    "Check that its answers are the same": async (agent) => {
      // `reached` needs it too: here a play without it ends before the minute
      // the tests take.
      agent.kept("escaped");
      agent.keep("contract", await agent.call("contract.check", { service: "pricing", direction: "receiver" }));
    },
    "Run the tests it reaches": async (agent) => {
      // As above.
      agent.kept("contract");
      // Nothing has run here yet, so this selects every test: that a changed
      // [services] table does is for the build graph's own tests. Only the
      // checkout's and pricing's: the probe's own take minutes, and say
      // nothing of a service that is given one.
      agent.keep("tests", await agent.call("test.run", { selection: "affected", filter: "checkout" }));
    },
  }),
  reached: async (agent, project) => {
    assert.equal(project.git("diff", "--numstat"), "1\t1\tspul.toml");
    assert.equal(project.runs(TEST).at(-1)?.outcome, "pass");
    assert.deepEqual(agent.kept("escaped"), []);
    assert.ok(agent.kept<number>("queries") > 0, "pricing's queries are recorded");
    const contract = agent.kept<{ outcome: string; checked: number; findings: unknown[] }>("contract");
    assert.deepEqual([contract.outcome, contract.findings], ["pass", []]);
    assert.ok(contract.checked > 0);
    const { outcome, items } = agent.kept<RunResult>("tests");
    assert.equal(outcome, "pass", JSON.stringify(items.filter((i) => i.outcome !== "pass")));
    assert.ok(items.some((i) => i.name === TEST && i.outcome === "pass"));
  },
  needed: [
    "Turn the probe on",
    "Prove that it records",
    "Look for what the probe cannot see",
    "Check that its answers are the same",
    "Run the tests it reaches",
  ],
});
