/**
 * Makes a project with a framework's own starter in an empty directory, then
 * has Spul build and test it, with no file of it changed.
 *
 *     node src/main.ts list
 *     node src/main.ts run vite-react [--manager npm|pnpm|yarn]
 *
 * `SPUL_BIN` names the `spul` that runs, or else it is the one on the path.
 */
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { parseArgs } from "node:util";
import { type Reply, checkBuild, checkRebuild, checkTests, unseenTests } from "./checks.ts";
import { made } from "./made.ts";
import { type Manager, type Starter, managers, starters } from "./starters.ts";

const windows = process.platform === "win32";
/** How long any one command may take, so that one that hangs is named. */
const timeout = 8 * 60_000;

/** A step that failed. Its message says whether Spul or the starter did. */
class Failed extends Error {}

const env: NodeJS.ProcessEnv = {
  ...process.env,
  CI: "1",
  NG_CLI_ANALYTICS: "false",
  NEXT_TELEMETRY_DISABLED: "1",
  NUXT_TELEMETRY_DISABLED: "1",
};

/** Runs a command with its output shown, and says whether it passed. */
function runs(dir: string, [program, ...args]: string[]): boolean {
  console.log(`\n$ ${[program, ...args].join(" ")}`);
  // On Windows npm and its like are scripts, which only a shell runs. No
  // argument of a starter has a character that means something to it.
  const { status, error } = spawnSync(program!, args, { cwd: dir, env, stdio: ["ignore", "inherit", "inherit"], shell: windows, timeout });
  if (error) console.log(String(error));
  return status === 0;
}

function must(dir: string, command: string[]): void {
  if (!runs(dir, command)) throw new Failed(`the starter's own step failed, before Spul ran: ${command.join(" ")}`);
}

/** Runs `spul`, which answers in JSON whether it passed or not. */
function spul(dir: string, ...args: string[]): Reply {
  console.log(`\n$ spul ${args.join(" ")}`);
  const { stdout, error } = spawnSync(process.env["SPUL_BIN"] ?? "spul", [...args, "--json"], {
    cwd: dir,
    env,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    maxBuffer: 1 << 28,
    timeout,
  });
  if (error) throw new Failed(`spul ${args.join(" ")} did not run to its end: ${error.message}`);
  console.log(stdout.trim());
  try {
    return JSON.parse(stdout) as Reply;
  } catch {
    throw new Failed(`spul ${args.join(" ")} did not answer in JSON`);
  }
}

/** Ends the run when Spul's answer is not what it should be. */
function expect(dir: string, problem: string | undefined, own?: string[]): void {
  if (!problem) return;
  if (!own) throw new Failed(problem);
  console.log("\nWithout Spul:");
  throw new Failed(`${problem}. Without Spul, \`${own.join(" ")}\` ${runs(dir, own) ? "passes" : "fails too"}`);
}

const pnpmLock = (app: string) => {
  const file = join(app, "pnpm-lock.yaml");
  return existsSync(file) ? readFileSync(file, "utf8") : undefined;
};

/** The project's own files, and not what was installed or built. */
function filesOf(app: string, below = ""): string[] {
  return readdirSync(join(app, below), { withFileTypes: true }).flatMap((e) => {
    if (e.name.startsWith(".") || e.name === "node_modules") return [];
    const path = `${below}${e.name}`;
    return e.isDirectory() ? filesOf(app, `${path}/`) : [path];
  });
}

function scriptsOf(app: string): Record<string, string> {
  const file = join(app, "package.json");
  return existsSync(file) ? ((JSON.parse(readFileSync(file, "utf8")) as { scripts?: Record<string, string> }).scripts ?? {}) : {};
}

/** Runs one starter with one package manager, and says what came of it. */
function run(starter: Starter, manager: Manager): string {
  // By its real name: GitHub's Windows machines spell theirs C:\Users\RUNNER~1,
  // which nobody works in, and where SvelteKit and Rails fail by themselves.
  const dir = mkdtempSync(join(realpathSync.native(tmpdir()), "spul-starter-"));
  try {
    const app = made((attempt) => {
      const place = join(dir, String(attempt));
      const [tools, work] = [join(place, "tools"), join(place, "work")];
      mkdirSync(tools, { recursive: true });
      mkdirSync(work);
      const version = managers[manager];
      if (version) {
        must(tools, ["npm", "install", "--prefix", ".", `${manager}@${version}`]);
        env["PATH"] = [join(tools, "node_modules", ".bin"), process.env["PATH"]].join(delimiter);
      }
      for (const command of starter.create(manager)) must(work, command);
      const app = join(work, "app");
      for (const command of starter.then?.(manager) ?? []) must(app, command);
      return app;
    });
    if ("none" in starter.tests) expect(app, unseenTests(filesOf(app), scriptsOf(app)));

    const own = starter.own(manager);
    const before = pnpmLock(app);
    expect(app, checkBuild(spul(app, "build", "run"), starter.target), own.build);
    // The first script pnpm runs in a project that asks for a version of pnpm
    // has it write that version to the lockfile, which is an input.
    if (pnpmLock(app) !== before) {
      console.log("\nThe build changed pnpm-lock.yaml, so another has to run before one can be skipped.");
      spul(app, "build", "run");
    }
    expect(app, checkRebuild(spul(app, "build", "run"), starter.target));
    const { problem, says } = checkTests(spul(app, "test", "run", "--selection", "all"), starter.tests);
    expect(app, problem, own.test);
    return says;
  } finally {
    // A program that is still ending can hold a file open on Windows. What is
    // left behind is no reason to lose the result.
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    } catch (e) {
      console.log(`could not remove ${dir}: ${String(e)}`);
    }
  }
}

const { positionals, values } = parseArgs({ allowPositionals: true, options: { manager: { type: "string" } } });
const [command, name] = positionals;
if (command === "list") {
  console.log(JSON.stringify(Object.keys(starters)));
} else {
  const starter = name === undefined ? undefined : starters[name];
  const its: readonly Manager[] = starter?.managers ?? ["npm"];
  const chosen = its.filter((m) => !values.manager || m === values.manager);
  if (command !== "run" || !starter || chosen.length === 0) {
    console.error(`usage: node src/main.ts list | run <starter> [--manager ${Object.keys(managers).join("|")}]\nstarters: ${Object.keys(starters).join(", ")}`);
    process.exit(2);
  }
  const lines: string[] = [];
  for (const manager of chosen) {
    const what = starter.managers ? `${starter.framework}, with ${manager}` : starter.framework;
    console.log(`\n### ${what}`);
    try {
      lines.push(`- passed: ${what}. ${run(starter, manager)}`);
    } catch (e) {
      if (!(e instanceof Failed)) throw e;
      lines.push(`- **failed**: ${what}. ${e.message}`);
      process.exitCode = 1;
    }
  }
  console.log(`\n${lines.join("\n")}`);
  const summary = process.env["GITHUB_STEP_SUMMARY"];
  if (summary) appendFileSync(summary, `${lines.join("\n")}\n`);
}
