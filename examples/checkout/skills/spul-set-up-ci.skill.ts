// @live spul-daemon: a real Spul daemon builds and tests clones of the checkout.
// The project's tests pass where it was written, but git ignores the tapes
// they replay, so on a CI machine they would fail. Nothing in the project says
// so: the agent finds out in a new clone, before anyone else does.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { RunResult } from "../../../client/ts/src/index.ts";
import type { Project } from "../harness/project.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent, Ran } from "../harness/skill.ts";

const FILTER = "npm:@spul/checkout";
const PAGE = "examples/checkout/web/src/main.ts";
const TAPES = "examples/checkout/tapes/";
const WORKFLOW = ".github/workflows/spul.yml";
const REFUSED = "@spul/checkout::client: a code the shop does not know is refused by name";
/** The skill as an agent reads it, which `spul init` wrote here. */
const SKILL = resolve(import.meta.dirname, "../../../.agents/skills/spul-set-up-ci/SKILL.md");

/** The workflow the skill gives, with the indent of its step taken off. */
function template(): string {
  const [, indent, block] = /^( *)```yaml\n([^]*?)^\1```/m.exec(readFileSync(SKILL, "utf8")) ?? [];
  assert.ok(block !== undefined, "the skill has a workflow");
  return block.replaceAll(new RegExp(`^${indent}`, "gm"), "");
}

/** What the workflow's last command does in `clone`, of the checkout alone. */
const ci = (agent: Agent, clone: Project): Promise<Ran> => agent.commandIn((args) => clone.spul(args), "ci", "--filter", FILTER);

/** Runs `use` in a new clone of `project`. */
async function inClone<T>(project: Project, use: (clone: Project) => Promise<T>): Promise<T> {
  const clone = project.clone();
  try {
    return await use(clone);
  } finally {
    await clone.remove();
  }
}

scenario("spul-set-up-ci", "tests that need files git ignores pass in CI too", {
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.write(".gitignore", `${project.read(".gitignore")}${TAPES}\n`);
    project.git("rm", "-r", "--quiet", "--cached", TAPES);
    project.commit("Ignore the tapes");
  },
  moves: (project) => ({
    "Read what the project needs": async (agent) => {
      assert.equal(project.git("ls-files", ".github"), "");
      agent.keep("branch", project.git("branch", "--show-current"));
    },
    "See that it passes here": async (agent) => {
      assert.equal((await agent.shell("build.run", { filter: FILTER })).outcome, "pass");
      const { items } = await agent.shell("test.run", { selection: "all", filter: FILTER });
      assert.deepEqual(items.filter((i: RunResult["items"][number]) => i.outcome !== "pass"), []);
    },
    "Write the workflow": async (agent) => {
      project.write(WORKFLOW, template().replace("branches: [main]", `branches: [${agent.kept<string>("branch")}]`));
      agent.keep("workflow", WORKFLOW);
    },
    "Try it in a new clone": async (agent) => {
      agent.kept("workflow");
      project.commit("Run Spul in CI");
      const unanswered = await inClone(project, async (clone) => {
        const { code, stdout } = await ci(agent, clone);
        if (code === 0) return "";
        const run = /the run is (r-[\w-]+)/.exec(stdout)?.[1];
        assert.ok(run !== undefined, stdout);
        return (await agent.commandIn((args) => clone.spul(args), "query", run, "--stream", "network")).stdout;
      });
      // The test's line says only what is missing from the page.
      assert.match(unanswered, /"phase":"refused"/);
      assert.match(project.git("status", "--ignored", "--porcelain"), new RegExp(`^!! ${TAPES}`, "m"));
      project.edit(".gitignore", `${TAPES}\n`, "");
      project.commit("Keep the tapes in git");
    },
    "Break the app in the clone": async (agent) => {
      const broken = await inClone(project, async (clone) => {
        const { code, stdout } = await ci(agent, clone);
        if (code !== 0) return { code, stdout };
        clone.edit(PAGE, "is not a discount code.", "is no discount code.");
        clone.commit("Break it");
        return ci(agent, clone);
      });
      agent.keep("broken", broken);
    },
    "Hand it over": "nobody asked for it to be pushed",
  }),
  reached: async (agent, project) => {
    assert.equal(project.git("status", "--porcelain"), "");
    const [step] = project.git("show", `HEAD:${WORKFLOW}`).match(/branches: .*/) ?? [];
    assert.equal(step, "branches: [trunk]");
    assert.ok(project.git("ls-files", TAPES) !== "", "the tapes are in git");
    const { code, stdout } = agent.kept<Ran>("broken");
    assert.equal(code, 1, stdout);
    const [, block] = stdout.split(`✗ fail ${REFUSED}\n`);
    assert.match(block?.split("\n✗ ")[0] ?? "", /^ {2}First divergence from /m, stdout);
  },
  needed: ["Write the workflow", "Try it in a new clone"],
});
