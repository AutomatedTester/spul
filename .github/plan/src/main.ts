/**
 * Prints which jobs a CI run needs, as the outputs of a GitHub Actions step.
 *
 *     node .github/plan/src/main.ts --everything [--no-windows]
 *     SPUL_BIN=target/debug/spul node .github/plan/src/main.ts --base "$(git merge-base origin/trunk HEAD)"
 *
 * What each changed file affects goes to stderr, and to the job's summary.
 */
import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { plan, reach, ruled, type Effect, type Reach } from "./plan.ts";
import { Repository } from "./repository.ts";
import { needed } from "./windows.ts";

/** Past this many files to ask the graph about, asking costs more than it saves. */
const MOST = 150;
/** As many at once as a runner has processors. */
const AT_ONCE = 4;

/** Runs `work` for each of `items`, a few at once. */
async function each<T>(items: T[], work: (item: T) => Promise<void>): Promise<void> {
  const left = [...items];
  const worker = async () => {
    for (let item = left.shift(); item !== undefined; item = left.shift()) await work(item);
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
}

async function reaches(repository: Repository, base: string, files: string[], shops: string[]): Promise<Map<string, Reach>> {
  const known = new Map<string, Reach>();
  for (const file of files) {
    const rule = ruled(file);
    if (rule) known.set(file, rule);
  }
  // One such file settles it.
  if ([...known.values()].includes("everything")) return known;
  const ask = files.filter((file) => !known.has(file));
  if (ask.length > MOST) throw new Error(`${ask.length} files are too many to ask the build graph about`);
  await each(ask, async (file) => {
    known.set(file, reach(file, await repository.reached(file, base), shops));
  });
  return known;
}

const { values } = parseArgs({
  options: {
    base: { type: "string" },
    everything: { type: "boolean", default: false },
    "no-windows": { type: "boolean", default: false },
    root: { type: "string", default: fileURLToPath(new URL("../../..", import.meta.url)) },
  },
});
if (!values.everything && !values.base) {
  console.error("usage: main.ts --everything | --base COMMIT [--no-windows] [--root DIR]");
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
let effects: Effect[] = [{ reach: "everything", windows: "all" }];
if (values.base) {
  try {
    const base = values.base;
    const files = await repository.changed(base);
    const known = await reaches(repository, base, files, shops);
    const found = new Map<string, Effect>();
    await each(files, async (file) => {
      // Once one file settles that everything runs, the graph is not asked
      // about the others: each is taken to affect everything too.
      const what = known.get(file) ?? "everything";
      found.set(file, { reach: what, windows: needed(file, what, await repository.texts(file, [base, "HEAD"])) });
    });
    effects = [...found.values()];
    for (const file of files) {
      const { reach: what, windows } = found.get(file)!;
      const affects = what === "everything" ? what : what.join(", ") || "nothing";
      say(`- \`${file}\`: ${known.has(file) ? affects : "not asked"}; on Windows ${windows}`);
    }
  } catch (error) {
    // Not knowing what a change affects is a reason to test it all.
    say(`Everything runs, as what the change affects is not known: ${error instanceof Error ? error.message : error}`);
  }
}

const all = plan(effects, shops);
const picked = values["no-windows"] ? { ...all, everything: false, windows: [], windowsShops: [] } : all;
const count = picked.linux.length + picked.windows.length + picked.shops.length * 2 + picked.windowsShops.length;
if (values["no-windows"]) say("Nothing runs on Windows, as it was not asked for.");
say(picked.everything ? "\nEvery job runs." : `\n${count} test jobs run.`);
console.log(`everything=${picked.everything}`);
console.log(`linux=${JSON.stringify(picked.linux)}`);
console.log(`windows=${JSON.stringify(picked.windows)}`);
console.log(`shops=${JSON.stringify(picked.shops)}`);
console.log(`windows-shops=${JSON.stringify(picked.windowsShops)}`);
