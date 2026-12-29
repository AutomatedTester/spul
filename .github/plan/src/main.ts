/**
 * Prints which jobs a CI run needs, as the outputs of a GitHub Actions step.
 *
 *     node .github/plan/src/main.ts --everything
 *     SPUL_BIN=target/debug/spul node .github/plan/src/main.ts --base "$(git merge-base origin/trunk HEAD)"
 *
 * What each changed file affects goes to stderr, and to the job's summary.
 */
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { plan, reach, ruled, type Reach } from "./plan.ts";
import { Repository } from "./repository.ts";

/** Past this many files to ask the graph about, asking costs more than it saves. */
const MOST = 150;
/** As many at once as a runner has processors. */
const AT_ONCE = 4;

async function reaches(repository: Repository, base: string, shops: string[]): Promise<Map<string, Reach>> {
  const files = await repository.changed(base);
  const known = new Map<string, Reach>();
  for (const file of files) {
    const rule = ruled(file);
    if (rule) known.set(file, rule);
  }
  // One such file settles it.
  if ([...known.values()].includes("everything")) return known;
  const ask = files.filter((file) => !known.has(file));
  if (ask.length > MOST) throw new Error(`${ask.length} files are too many to ask the build graph about`);
  const worker = async () => {
    for (let file = ask.shift(); file !== undefined; file = ask.shift()) {
      known.set(file, reach(file, await repository.reached(file, base), shops));
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
  return known;
}

const { values } = parseArgs({
  options: {
    base: { type: "string" },
    everything: { type: "boolean", default: false },
    root: { type: "string", default: fileURLToPath(new URL("../../..", import.meta.url)) },
  },
});
if (!values.everything && !values.base) {
  console.error("usage: main.ts --everything | --base COMMIT [--root DIR]");
  process.exit(2);
}

const say = (line: string) => {
  console.error(line);
  const summary = process.env.GITHUB_STEP_SUMMARY;
  if (summary) appendFileSync(summary, `${line}\n`);
};

const root = resolve(values.root);
const repository = new Repository(root, resolve(process.env.SPUL_BIN ?? "target/release/spul"));
const shops = repository.shops();
let reached: Reach[] = ["everything"];
if (values.base) {
  try {
    const files = await reaches(repository, values.base, shops);
    reached = [...files.values()];
    for (const [file, what] of files) say(`- \`${file}\`: ${what === "everything" ? what : what.join(", ") || "nothing"}`);
  } catch (error) {
    // Not knowing what a change affects is a reason to test it all.
    say(`Everything runs, as what the change affects is not known: ${error instanceof Error ? error.message : error}`);
  }
}

const picked = plan(reached, shops);
const count = picked.linux.length + picked.windows.length + picked.shops.length * 3;
say(picked.everything ? "\nEvery job runs." : `\n${count} test jobs run.`);
console.log(`everything=${picked.everything}`);
console.log(`linux=${JSON.stringify(picked.linux)}`);
console.log(`windows=${JSON.stringify(picked.windows)}`);
console.log(`shops=${JSON.stringify(picked.shops)}`);
