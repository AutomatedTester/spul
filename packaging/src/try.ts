/**
 * Tries the packages as someone who has none of this repository: installs
 * Spul by name in an app of its own, and builds, tests and views it.
 *
 *     node src/try.ts --packages DIR [--manager npm|pnpm]
 *
 * It says nothing of where a browser is, so on a machine that has no
 * chromedriver on its path this shows that Spul gets what it needs.
 */
import { spawn, spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { parseArgs } from "node:util";
import { serve } from "./registry.ts";

const windows = process.platform === "win32";

const managers = {
  npm: { add: ["npm", "install", "--save-dev"], run: ["npx", "--no-install"] },
  pnpm: { add: ["pnpm", "add", "--save-dev"], run: ["pnpm", "exec"] },
};

const { values } = parseArgs({ options: { packages: { type: "string" }, manager: { type: "string", default: "npm" } } });
const manager = managers[values.manager as keyof typeof managers];
if (values.packages === undefined || manager === undefined) {
  console.error("usage: node src/try.ts --packages DIR [--manager npm|pnpm]");
  process.exit(2);
}

const registry = await serve(resolve(values.packages));
// By its real path: GitHub's Windows machines give a short one.
const work = realpathSync.native(mkdtempSync(join(tmpdir(), "spul-try-")));
const app = join(work, "app");

// Nothing that this repository's own runs set, except how to start Chrome,
// which a container without a sandbox needs.
const env: NodeJS.ProcessEnv = Object.fromEntries(
  Object.entries(process.env).filter(([name]) => name === "SPUL_CHROME_ARGS" || !/^(SPUL|SE|npm)_/i.test(name)),
);
// A cache of its own, so that no earlier package with this version is used.
Object.assign(env, { CI: "1", npm_config_registry: registry.url, npm_config_cache: join(work, "cache"), npm_config_store_dir: join(work, "store") });

interface Ran {
  status: number | null;
  output: string;
}

/** Runs a command in the app. The registry answers in this process, so this
 * does not block it. */
async function run(...command: string[]): Promise<Ran> {
  console.log(`\n$ ${command.join(" ")}`);
  const started = Date.now();
  // On Windows npm and its like are scripts, which only a shell runs.
  const child = spawn(command[0]!, command.slice(1), { cwd: app, env, shell: windows, stdio: ["ignore", "pipe", "pipe"], timeout: 600_000 });
  let output = "";
  for (const stream of [child.stdout, child.stderr]) {
    stream.setEncoding("utf8").on("data", (text: string) => {
      output += text;
      process.stdout.write(text);
    });
  }
  const status = await new Promise<number | null>((ended, failed) => {
    child.on("error", failed);
    child.on("close", ended);
  });
  console.log(`(exit ${status}, ${((Date.now() - started) / 1000).toFixed(1)} s)`);
  return { status, output };
}

const spul = (...args: string[]) => run(...manager.run, "spul", ...args);

function check(what: string, holds: boolean): void {
  if (!holds) throw new Error(`not so: ${what}`);
  console.log(`ok: ${what}`);
}

/** The first page of the live view that the installed Spul serves. */
async function view(): Promise<{ status: number; body: string }> {
  console.log("\n$ spul view");
  // Without the package manager between, so that ending it ends Spul.
  const launcher = join(app, "node_modules/@spul/test/bin/spul.js");
  const child = spawn(process.execPath, [launcher, "view", "--listen", "127.0.0.1:0"], { cwd: app, env, stdio: ["ignore", "pipe", "inherit"] });
  const ended = new Promise((resolve) => child.on("exit", resolve));
  try {
    for await (const line of createInterface(child.stdout)) {
      const url = /^spul live view on (\S+)/.exec(line)?.[1];
      if (url === undefined) continue;
      const page = await fetch(url);
      return { status: page.status, body: await page.text() };
    }
    throw new Error("spul view ended before it said where it is");
  } finally {
    child.kill();
    await ended;
  }
}

try {
  cpSync(resolve(import.meta.dirname, "../app"), app, { recursive: true });
  spawnSync("git", ["init", "-q"], { cwd: app });

  const added = await run(...manager.add, "@spul/test", "typescript@7", "@types/node@22");
  check("Spul installs by name", added.status === 0);
  const version = await spul("--version");
  check("the command runs", version.status === 0 && /^spul \d/m.test(version.output));
  const typed = await run(...manager.run, "tsc", "-p", ".");
  check("a test's types are those of the client", typed.status === 0);

  const passing = await spul("test");
  check("a first test passes, in a browser that Spul found", passing.status === 0 && /\bpass\b/.test(passing.output));
  // A test that could not run is not one that passed.
  check("it was not left out", !/skipped|tool_error/.test(passing.output));

  const server = join(app, "server.js");
  writeFileSync(server, readFileSync(server, "utf8").replace("Hello from the server", "Goodbye from the server"));
  const failing = await spul("test");
  check("the test fails when the app is broken", failing.status === 1);

  const page = await view();
  check("the live view's pages came with Spul", page.status === 200 && page.body.includes("<script"));
  console.log("\nAll of it holds.");
} finally {
  registry.close();
  // A browser or a virus scanner may hold a file a moment longer.
  rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
}
