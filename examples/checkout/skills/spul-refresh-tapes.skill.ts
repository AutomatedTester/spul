// @live spul-daemon: a real Spul daemon runs both services, on Postgres databases of their own.
// A new test of the web client has no tape yet, so its first request is
// refused. A person agrees to record the package, and wants that tape only.
import assert from "node:assert/strict";
import type { RunResult } from "../../../client/ts/src/index.ts";
import type { Tape } from "../../../client/ts/src/world.ts";
import { scenario } from "../harness/scenario.ts";

const TARGET = "npm:@spul/checkout";
const TEST = "@spul/checkout::client: a code the shop does not know is refused by name";
const TAPES = "examples/checkout/tapes";
const TAPE = `${TAPES}/client--a-code-the-shop-does-not-know-is-refused-by-name.json`;
const all = { selection: "all", filter: TARGET } as const;

/** The items that did not pass, as an agent reads them. */
const red = (result: RunResult) => result.items.filter((i) => i.outcome !== "pass").map((i) => `${i.name}: ${i.reason}`);

scenario("spul-refresh-tapes", "a new test gets the tape it lacks", {
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.git("rm", "--quiet", TAPE);
    project.commit("Test a code the shop does not know");
  },
  moves: (project) => ({
    "Find what no tape answers": async (agent) => {
      const failed = (await agent.call("test.run", all)).items.find((i) => i.outcome === "fail");
      assert.equal(failed?.name, TEST);
      const run = failed.details?.run;
      assert.ok(run, `no run of the test that failed: ${failed.reason}`);
      const { events } = await agent.call("timeline.query", { run, streams: ["network"] });
      const network = events.map((e) => e.body as { phase: string; method: string; url: string });
      agent.keep("refused requests", network.filter((e) => e.phase === "refused").map((e) => `${e.method} ${e.url}`));
    },
    "Get a person's word": "a person agreed to record the whole package, and to keep only this tape",
    Record: async (agent) => {
      assert.ok(agent.kept<string[]>("refused requests").includes("GET http://checkout.test/api/products"));
      assert.equal(project.git("status", "--porcelain", "--", TAPES), "");
      agent.keep("recording", await agent.shell("test.run", all, { SPUL_RECORD_TAPES: "1" }));
    },
    "Read what was recorded": async (agent) => {
      const recording = agent.kept<RunResult>("recording");
      assert.deepEqual(red(recording), []);
      const tests = recording.items.map((i) => i.name).filter((name) => name.includes("::"));
      assert.ok(tests.includes(TEST));
      for (const test of tests) assert.equal(project.runs(test).at(-1)?.outcome, "pass", test);
      // Nobody asked for the other tests' tapes.
      project.git("restore", "--", TAPES);
    },
    "Replay it": async (agent) => {
      agent.keep("replay", await agent.shell("test.run", all));
    },
    "Hand it over for review": async () => {
      project.commit("Record the tape of the unknown code's test");
    },
  }),
  reached: async (agent, project) => {
    const replay = agent.kept<RunResult>("replay");
    assert.deepEqual(red(replay), []);
    assert.ok(replay.items.some((i) => i.name === TEST));
    assert.equal(project.git("show", "--name-status", "--format=", "HEAD"), `A\t${TAPE}`);
    const { test, entries } = JSON.parse(project.read(TAPE)) as Tape;
    assert.equal(test, TEST);
    // Real answers, still provisional: only a person accepts them.
    assert.ok(entries.some((e) => e.response.body?.includes("unknown_code")));
    assert.deepEqual([...new Set(entries.map((e) => e.provenance?.status))], ["provisional"]);
  },
  needed: ["Find what no tape answers", "Record", "Read what was recorded", "Replay it"],
});
