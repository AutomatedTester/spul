import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";
import { commands } from "../src/readme.ts";
import { steps, workflow } from "../src/workflow.ts";

const page = readFileSync(resolve(import.meta.dirname, "../../docs/ci.md"), "utf8");

test("the page's workflow has the whole history and keeps a failed run", () => {
  const all = steps(workflow(page));
  const using = (name: string) => all.find((step) => step.uses === name);
  // Without it the earlier commits are missing, and a failure has no baseline.
  assert.equal(using("actions/checkout")?.given["fetch-depth"], "0");
  assert.equal(using("actions/upload-artifact")?.if, "failure() || cancelled()");
  assert.deepEqual(using("actions/upload-artifact")?.given["path"]?.split("\n"), ["target/spul/timelines", "target/spul/logs"]);
  assert.ok(all.some((step) => step.run === "npx spul ci"));
  // Saved snapshots are not kept: a restored one would hide that a change broke
  // the setup it is made with. Both have to name the same paths, or GitHub
  // finds no cache.
  assert.deepEqual(using("actions/cache/restore")?.given["path"]?.split("\n"), ["target/spul/timelines/runs", "target/spul/timelines/blobs"]);
  assert.equal(using("actions/cache/save")?.given["path"], using("actions/cache/restore")?.given["path"]);
});

test("the skill that sets CI up has the page's workflow, and its commands to open a recording", () => {
  const skill = readFileSync(resolve(import.meta.dirname, "../../.agents/skills/spul-set-up-ci/SKILL.md"), "utf8");
  assert.equal(workflow(skill), workflow(page));
  assert.deepEqual(commands(skill).flatMap((line) => line.split(" && ")), commands(page).slice(0, -1));
});

test("a workflow is read from an indented block too, and what cannot be played is refused", () => {
  const yaml = "jobs:\n  a:\n    steps:\n      - run: one # why\n";
  const indented = `Text\n\n   \`\`\`yaml\n${yaml.replace(/^(?=.)/gm, "   ")}   \`\`\`\n`;
  assert.equal(workflow(indented), yaml);
  assert.deepEqual(steps(yaml), [{ run: "one", given: {} }]);
  assert.throws(() => workflow("```yaml\na: b\n```\n"), /no workflow/);
  assert.throws(() => steps(`${yaml}        shell: bash\n`), /nothing here plays/);
});
