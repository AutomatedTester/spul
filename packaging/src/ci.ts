/**
 * Plays the workflow of docs/ci.md on a new app: a push to main that passes,
 * then a pull request that breaks the app. Each is a new clone, with what the
 * steps of the actions it uses would do done here.
 *
 *     node src/ci.ts --packages DIR --app vite|next|express
 *
 * The pull request has to fail, and say what changed since the run on main.
 * Then the page's own commands put the recording in the project, and Spul reads
 * the run there.
 */
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { apps, check, run, workshop } from "./newapp.ts";
import { commands, explains, looksFor } from "./readme.ts";
import { type Step, steps, workflow } from "./workflow.ts";

const { values } = parseArgs({ options: { packages: { type: "string" }, app: { type: "string", default: "vite" } } });
const chosen = apps[values.app];
if (values.packages === undefined || chosen === undefined) {
  console.error(`usage: node src/ci.ts --packages DIR --app ${Object.keys(apps).join("|")}`);
  process.exit(2);
}
const page = readFileSync(resolve(import.meta.dirname, "../../docs/ci.md"), "utf8");
const all = steps(workflow(page));
const { work, env, made, close } = await workshop(values.packages);
const cache = join(work, "github-cache");
const artifact = join(work, "github-artifact");

/** Runs a line that has to work. */
async function must(line: string, cwd: string): Promise<string> {
  const { status, output } = await run(line, cwd, env);
  if (status !== 0) throw new Error(`"${line}" exited with ${status}`);
  return output;
}

function runsAt(step: Step, event: string, failed: boolean): boolean {
  if (step.if === undefined) return !failed;
  if (step.if === "failure() || cancelled()") return failed;
  const [, wanted] = /^github\.event_name == '(\w+)'$/.exec(step.if) ?? [];
  if (wanted === undefined) throw new Error(`nothing here can tell "if: ${step.if}"`);
  return !failed && wanted === event;
}

const RUNS = "target/spul/timelines/runs";
const paths = (step: Step): string[] => step.given["path"]!.split("\n");

/** Copies a directory with its times, as the cache does. `cpSync` keeps those of
 * files alone. */
function copy(from: string, to: string): void {
  mkdirSync(dirname(to), { recursive: true });
  execFileSync("cp", ["-a", from, to]);
}

/** What each action the workflow uses does, in `clone`. */
const actions: Record<string, (step: Step, clone: string) => void> = {
  "actions/checkout": () => {}, // By `play`, as there is no clone before it.
  "actions/setup-node": () => {}, // This machine's.
  "actions/cache/restore": (step, clone) => {
    for (const path of paths(step)) {
      if (existsSync(join(cache, path))) copy(join(cache, path), join(clone, path));
    }
  },
  "actions/cache/save": (step, clone) => {
    rmSync(cache, { recursive: true, force: true });
    for (const path of paths(step)) copy(join(clone, path), join(cache, path));
  },
  "actions/upload-artifact": (step, clone) => {
    // By the nearest directory above them all, as the action does.
    if (new Set(paths(step).map((path) => dirname(path))).size !== 1) throw new Error(`these are not side by side: ${step.given["path"]}`);
    for (const path of paths(step)) if (existsSync(join(clone, path))) cpSync(join(clone, path), join(artifact, basename(path)), { recursive: true });
  },
};

/** The workflow at `branch` of `app`, and the output of its last command. */
async function play(app: string, branch: string, event: string): Promise<{ failed: boolean; output: string }> {
  const clone = join(work, event);
  const depth = all.find((step) => step.uses === "actions/checkout")?.given["fetch-depth"] === "0" ? "" : "--depth 1 ";
  await must(`git clone --quiet ${depth}--branch ${branch} "file://${app.replaceAll("\\", "/").replace(/^(?=\w:)/, "/")}" ${event}`, work);
  let failed = false;
  let output = "";
  for (const step of all) {
    if (!runsAt(step, event, failed)) continue;
    if (step.uses !== undefined) {
      const action = actions[step.uses];
      if (action === undefined) throw new Error(`nothing here plays ${step.uses}`);
      action(step, clone);
    } else {
      const logs = step.given["SPUL_LOG_DIR"]?.replace("${{ github.workspace }}", clone);
      const ran = await run(step.run!, clone, logs === undefined ? env : { ...env, SPUL_LOG_DIR: logs });
      failed = ran.status !== 0;
      output = ran.output;
    }
  }
  return { failed, output };
}

try {
  const app = await made(chosen);
  for (const line of commands(readFileSync(resolve(import.meta.dirname, "../../README.md"), "utf8"))) await must(line, app);
  // Some starters make a repository, and some leave out what git is to ignore.
  if (!existsSync(join(app, ".git"))) await must("git init --quiet", app);
  const ignored = existsSync(join(app, ".gitignore")) ? readFileSync(join(app, ".gitignore"), "utf8") : "";
  const missing = ["node_modules", "target/spul/"].filter((path) => !ignored.includes(path));
  if (missing.length > 0) writeFileSync(join(app, ".gitignore"), `${ignored}\n${missing.join("\n")}\n`);
  const git = "git -c user.name=App -c user.email=app@example.com";
  const commit = `git add --all && ${git} commit --quiet --allow-empty --message "A change"`;
  await must(`git checkout --quiet -B main && ${commit}`, app);

  // A run of a month ago, which the workflow is to drop.
  const old = join(cache, RUNS, "old");
  mkdirSync(old, { recursive: true });
  const then = new Date(Date.now() - 30 * 24 * 3600 * 1000);
  utimesSync(old, then, then);
  const push = await play(app, "main", "push");
  check("a push to main passes", !push.failed);
  check("its runs are kept, and an old one is not", readdirSync(join(cache, RUNS)).length > 0 && !existsSync(old));

  const [first] = readdirSync(join(app, "e2e"));
  const was = looksFor(readFileSync(join(app, "e2e", first!), "utf8"));
  const file = join(app, chosen.page);
  writeFileSync(file, readFileSync(file, "utf8").replace(chosen.words, "Something else"));
  await must(`git checkout --quiet -b change && ${commit}`, app);
  // GitHub tests a pull request as merged into main, which has moved on.
  await must(`git checkout --quiet main && ${commit} && git checkout --quiet -b merged && ${git} merge --quiet --no-edit change`, app);
  const pull = await play(app, "merged", "pull_request");
  check("a pull request that breaks the app fails", pull.failed);
  check("it says what changed since the run on main", explains(pull.output, was, was.replace(chosen.words, "Something else")));
  const baseline = /First divergence from (r-[\w-]+)/.exec(pull.output)?.[1];
  check("it was compared with that run", baseline !== undefined && existsSync(join(cache, RUNS, baseline)) && !existsSync(join(app, RUNS, baseline)));

  // The page's own commands, with the download done here.
  const [download, ...open] = commands(page);
  const to = /--dir (\S+)$/.exec(download!)?.[1];
  const view = open.pop();
  check("the page downloads the recording, and ends with the live view", to !== undefined && view === "npx spul view");
  mkdirSync(join(app, to!));
  cpSync(artifact, join(app, to!), { recursive: true });
  for (const line of open) await must(line, app);
  const failing = / in run (r-[\w-]+)/.exec(pull.output)?.[1];
  const events = await must(`npx spul query ${failing} --stream tree`, app);
  check("the recording opens in the project", events.includes("Something else"));
  console.log("\nAll of it holds.");
} finally {
  close();
}
