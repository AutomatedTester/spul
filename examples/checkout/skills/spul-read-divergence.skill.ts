// @live spul-daemon: a real Spul daemon runs both of the checkout's services behind its web client.
// Three runs, each followed back to the cause: a wrong total on the
// screen, which a row in pricing's database put there, a request that the
// page no longer sends, and a run that passes but is not the same twice.
import assert from "node:assert/strict";
import { expect, Session, type Methods, type RunResult } from "../../../client/ts/src/index.ts";
import { Checkout } from "../harness/checkout.ts";
import type { Project } from "../harness/project.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

const RUN = { selection: "affected", filter: "npm:@spul/checkout" } as const;
const NAME = "@spul/checkout::whole: a code takes its percentage off the total";
const TIERS = "examples/checkout/db/pricing/migrations/002_products.sql";
const PAGE = "examples/checkout/web/src/main.ts";
const QUOTE = "examples/checkout/pricing/pricing/quote.py";

const SUITE = `// @live spul-daemon: a real Spul daemon runs both services behind the web client.
import { expect } from "../../../client/ts/src/index.ts";
import { apiSuite, tapelessTest } from "../harness/harness.ts";

const { open } = apiSuite();

tapelessTest("whole: a code takes its percentage off the total", async () => {
  const checkout = await open();
  await checkout.add("Enamel mug").tap();
  await checkout.code().type("welcome10");
  await checkout.applyCode().tap();
  await expect(checkout.pay("£12.96")).toBeVisible();
});
`;

/** The one test's item. Running all of a package checks it as well. */
function only(result: RunResult): RunResult["items"][number] {
  const tests = result.items.filter((i) => !i.name.startsWith("check: "));
  assert.deepEqual(tests.map((i) => i.name), [NAME]);
  return tests[0]!;
}

async function passes(project: Project, selection: "affected" | "all" = "affected"): Promise<void> {
  const item = only(await (await project.client()).call("test.run", { ...RUN, selection }));
  if (item.outcome !== "pass") throw new Error(`the test does not pass before the scenario: ${item.outcome} ${item.reason}`);
}

/** The run that the reason of an item that passed names. */
function runIn(reason: string | undefined): string | undefined {
  return /\brun (r-[\w-]+)/.exec(reason?.replace(/^.*first divergence from \S+ in /, "") ?? "")?.[1];
}

type Diverged = Methods["timeline.diverge"]["result"];
interface Cause {
  process?: string | undefined;
  line: string;
  seq?: number | undefined;
}

// These steps are the same in each scenario.

const compare = async (agent: Agent): Promise<void> => {
  agent.keep("divergence", await agent.call("timeline.diverge", { run: agent.kept("run") }));
};

const deepest = async (agent: Agent): Promise<void> => {
  const first = agent.kept<Diverged>("divergence").first!;
  const cause: Cause = first.causes?.at(-1) ?? { process: first.process, line: first.line, seq: first.event?.seq };
  agent.keep("cause", cause);
};

scenario("spul-read-divergence", "a wrong total on the screen is a row in pricing's database", {
  project: { suites: [] },
  seed: async (project) => {
    project.write("examples/checkout/suite/total.e2e.ts", SUITE);
    project.commit("Test the total");
    // Meant for a new code, and not committed yet.
    project.edit(TIERS, "  ('WELCOME10', 0, 10),\n", "  ('WELCOME10', 0, 10),\n  ('WELCOME10', 1000, 5),\n");
  },
  moves: (project) => ({
    "Find the run": async (agent) => {
      const item = only(await agent.call("test.run", RUN));
      assert.equal(item.outcome, "fail");
      agent.keep("details", item.details);
      agent.keep("run", item.details?.run);
    },
    "Find what to compare it with": async (agent) => {
      if (agent.kept<RunResult["items"][number]["details"]>("details")?.changed) return;
      project.git("stash");
      assert.equal(only(await agent.call("test.run", { ...RUN, selection: "all" })).outcome, "pass");
      project.git("stash", "pop");
      agent.keep("run", only(await agent.call("test.run", RUN)).details?.run);
    },
    "Ask where they part": compare,
    "Go to the deepest cause": deepest,
    "Look at what led to it": async (agent) => {
      const { seq } = agent.kept<Cause & { seq: number }>("cause");
      const { events } = await agent.call("timeline.query", { run: agent.kept("run"), from_seq: seq - 3, to_seq: seq });
      const received = events.find((e) => (e.body as { phase?: string }).phase === "received");
      agent.keep("request", (received?.body as { path?: string } | undefined)?.path);
    },
    "Fix the cause": async (agent) => {
      const { process, line } = agent.kept<Cause>("cause");
      if (process !== "service:pricing" || !line.includes("FROM discount_tiers")) return;
      project.edit(TIERS, "('WELCOME10', 1000, 5)", "('SPRING5', 1000, 5)");
    },
    "Try the fix from there": async (agent) => {
      const { first } = agent.kept<Diverged>("divergence");
      await agent.call("build.run", { targets: ["npm:@spul/checkout"] });
      const fork = await Session.fork(agent, { run: agent.kept("run"), seq: first!.event!.seq });
      const checkout = new Checkout(fork);
      await checkout.applyCode().tap();
      await expect(checkout.pay("£12.96")).toBeVisible();
      await fork.end();
      agent.keep("tried", true);
    },
    "Run the tests again": async (agent) => {
      agent.keep("last", only(await agent.call("test.run", RUN)));
    },
  }),
  reached: async (agent, project) => {
    const cause = agent.kept<Cause>("cause");
    assert.equal(agent.kept<Diverged>("divergence").same_inputs, false);
    assert.equal(cause.process, "service:pricing");
    assert.match(cause.line, /FROM discount_tiers .*: rows is 2, was 1$/);
    assert.equal(agent.kept("request"), "/quote");
    assert.equal(agent.kept("tried"), true);
    assert.equal(agent.kept<{ outcome: string }>("last").outcome, "pass");
    assert.equal(project.read("examples/checkout/suite/total.e2e.ts"), SUITE, "the test is as it was");
  },
  needed: ["Find what to compare it with", "Ask where they part", "Go to the deepest cause", "Fix the cause"],
});

scenario("spul-read-divergence", "a passing run that is not the same twice drew bytes nothing declared", {
  project: { suites: [] },
  seed: async (project) => {
    project.write("examples/checkout/suite/total.e2e.ts", SUITE);
    project.edit(QUOTE, "from dataclasses import dataclass\n", "import os\nfrom dataclasses import dataclass\n");
    project.edit(QUOTE, '        "currency": CURRENCY,\n', '        "currency": CURRENCY,\n        "reference": os.urandom(4).hex(),\n');
    project.commit("Give each quote a reference");
    await passes(project);
  },
  moves: (project) => ({
    "Find the run": async (agent) => {
      const item = only(await agent.call("test.run", { ...RUN, selection: "all" }));
      assert.equal(item.outcome, "pass");
      assert.match(item.reason ?? "", /^undeclared nondeterminism/);
      agent.keep("run", runIn(item.reason));
    },
    "Find what to compare it with": "the run was committed, and has a baseline",
    "Ask where they part": compare,
    "Go to the deepest cause": deepest,
    "Look at what led to it": "the line names the request and the field",
    "Fix the cause": async (agent) => {
      const { line } = agent.kept<Cause>("cause");
      if (!line.includes("http://pricing/quote: response_body.reference")) return;
      // Python's own random numbers, which Spul seeds.
      project.edit(QUOTE, "import os\n", "import random\n");
      project.edit(QUOTE, "os.urandom(4).hex()", 'f"{random.getrandbits(32):08x}"');
    },
    "Try the fix from there": "one good run shows nothing about the next",
    "Run the tests again": async (agent) => {
      if (project.git("status", "--porcelain")) project.commit("Draw the reference from Python's own random numbers");
      await agent.call("test.run", { ...RUN, selection: "all" });
      agent.keep("last", only(await agent.call("test.run", { ...RUN, selection: "all" })));
    },
  }),
  reached: async (agent) => {
    assert.equal(agent.kept<Diverged>("divergence").same_inputs, true);
    assert.deepEqual(agent.kept("last"), { name: NAME, outcome: "pass" });
  },
  needed: ["Fix the cause"],
});

scenario("spul-read-divergence", "a code that does nothing is a request the page does not send", {
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    const { outcome } = await (await project.client()).call("test.run", RUN);
    if (outcome !== "pass") throw new Error("the suite does not pass before the scenario");
    project.edit(PAGE, "    event.preventDefault();\n", "    event.preventDefault();\n    if (!/^[A-Z0-9]+$/.test(input.value)) return;\n");
    project.commit("Send only what can be a code");
  },
  moves: (project) => ({
    "Find the run": async (agent) => {
      const { items } = await agent.call("test.run", RUN);
      const failed = items.filter((i) => i.outcome === "fail");
      assert.deepEqual(failed.map((i) => i.name), ["@spul/checkout::client: a discount code takes its percentage off before VAT"]);
      agent.keep("run", failed[0]!.details?.run);
    },
    "Find what to compare it with": "the change was committed, and the suite passed before it",
    "Ask where they part": compare,
    "Go to the deepest cause": deepest,
    "Look at what led to it": async (agent) => {
      const { baseline, first } = agent.kept<Diverged>("divergence");
      // The page's next event stands where the request was.
      assert.deepEqual([first!.event?.stream, first!.counterpart?.stream], ["tree", "network"]);
      const seq = first!.causes?.at(-1)?.baseline_seq ?? first!.counterpart!.seq;
      const { events } = await agent.call("timeline.query", { run: baseline, from_seq: seq, to_seq: seq });
      agent.keep("missing", (events[0]!.body as { url?: string }).url);
    },
    "Fix the cause": async (agent) => {
      if (!agent.kept<string>("missing").endsWith("/code")) return;
      project.edit(PAGE, "    if (!/^[A-Z0-9]+$/.test(input.value)) return;\n", "");
    },
    "Try the fix from there": async (agent) => {
      await agent.call("build.run", { targets: ["npm:@spul/checkout"] });
      const { event, frames } = agent.kept<Diverged>("divergence").first!;
      const fork = await Session.fork(agent, { run: agent.kept("run"), seq: event?.seq ?? frames.before!.seq });
      const checkout = new Checkout(fork);
      await checkout.applyCode().tap();
      await expect(checkout.note("WELCOME10 applied.")).toBeVisible();
      await fork.end();
    },
    "Run the tests again": async (agent) => {
      agent.keep("last", await agent.call("test.run", RUN));
    },
  }),
  reached: async (agent) => {
    assert.equal(agent.kept<RunResult>("last").outcome, "pass");
  },
  // The first scenario shows which steps matter.
  needed: [],
});
