/**
 * Times what the README promises: makes a new app with a framework's own
 * starter, runs the README's commands in it as they are written, then breaks
 * the app.
 *
 *     node src/first.ts --packages DIR --app vite|next|express
 *
 * It fails when the commands take over five minutes, when they do not end in a
 * passing test of something on the front page, when a second test file does
 * not run beside the first, or when the broken app's failure does not name what
 * changed. Making the app is not in the time.
 */
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { LIMIT_SECONDS, commands, explains, looksFor } from "./readme.ts";
import { serve } from "./registry.ts";

interface App {
  /** The commands that make it in `app`, and those it says to run there. */
  create: string;
  then?: string;
  /** The file that has the front page's first heading, and words in it that
   * are part of that heading. */
  page: string;
  words: string;
}

const apps: Record<string, App> = {
  vite: { create: "npm create --yes vite@9.4.2 -- app --template react-ts --no-interactive", then: "npm install", page: "src/App.tsx", words: "Get started" },
  next: { create: "npx --yes create-next-app@16.5.3 app --yes --use-npm --disable-git", page: "app/page.tsx", words: "To get started" },
  express: { create: "npx --yes express-generator@4.16.1 --view=pug app", then: "npm install", page: "routes/index.js", words: "Express" },
};

const { values } = parseArgs({ options: { packages: { type: "string" }, app: { type: "string", default: "vite" } } });
const chosen = apps[values.app];
if (values.packages === undefined || chosen === undefined) {
  console.error(`usage: node src/first.ts --packages DIR --app ${Object.keys(apps).join("|")}`);
  process.exit(2);
}

const registry = await serve(resolve(values.packages));
// By its real path: GitHub's Windows machines give a short one.
const work = realpathSync.native(mkdtempSync(join(tmpdir(), "spul-first-")));

// Nothing that this repository's own runs set, except how to start Chrome,
// which a container without a sandbox needs. The app is made from npm's own
// registry and cache, and then Spul comes from the packages alone.
const clean: NodeJS.ProcessEnv = Object.fromEntries(
  Object.entries(process.env).filter(([name]) => name === "SPUL_CHROME_ARGS" || !/^(SPUL|SE|npm)_/i.test(name)),
);
Object.assign(clean, { CI: "1", NEXT_TELEMETRY_DISABLED: "1" });
const env = { ...clean, npm_config_registry: registry.url, npm_config_cache: join(work, "cache") };

/** Runs a line in a shell, as a person does. The registry answers in this
 * process, so this does not block it. */
async function run(line: string, cwd: string, env: NodeJS.ProcessEnv): Promise<{ status: number | null; output: string; seconds: number }> {
  console.log(`\n$ ${line}`);
  const started = performance.now();
  const windows = process.platform === "win32";
  const child = spawn(line, { cwd, env, shell: true, stdio: ["ignore", "pipe", "pipe"], detached: !windows });
  // With all that it started: ending the shell alone leaves the rest running.
  const stop = setTimeout(() => {
    console.log("\nIt took ten minutes, so it is ended.");
    if (windows) spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"]);
    else process.kill(-child.pid!, "SIGKILL");
  }, 600_000);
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
  }).finally(() => clearTimeout(stop));
  const seconds = (performance.now() - started) / 1000;
  console.log(`(exit ${status}, ${seconds.toFixed(1)} s)`);
  return { status, output, seconds };
}

function check(what: string, holds: boolean): void {
  if (!holds) throw new Error(`not so: ${what}`);
  console.log(`ok: ${what}`);
}

/** Makes the app, up to three times: a starter downloads all it needs, and
 * Spul has not run yet. What Spul does is never tried again. */
async function made({ create, then }: App): Promise<string> {
  for (let attempt = 1; attempt <= 3; attempt++) {
    const place = join(work, String(attempt));
    mkdirSync(place);
    const app = join(place, "app");
    if ((await run(create, place, clean)).status !== 0) continue;
    if (then === undefined || (await run(then, app, clean)).status === 0) return app;
  }
  throw new Error("the starter failed three times, before Spul ran");
}

try {
  const app = await made(chosen);
  const rows: string[] = [];
  let total = 0;
  let last = "";
  for (const line of commands(readFileSync(resolve(import.meta.dirname, "../../README.md"), "utf8"))) {
    const { status, output, seconds } = await run(line, app, env);
    check(`"${line}" works`, status === 0);
    rows.push(`| \`${line}\` | ${seconds.toFixed(1)} s |`);
    total += seconds;
    last = output;
  }
  check("they end in a passing test, with none left out", /^pass\b/m.test(last) && !/skipped|tool_error/.test(last));
  check(`they take under ${LIMIT_SECONDS} s (${total.toFixed(1)} s)`, total < LIMIT_SECONDS);

  const [first] = readdirSync(join(app, "e2e"));
  const test = readFileSync(join(app, "e2e", first!), "utf8");
  const was = looksFor(test);
  writeFileSync(join(app, "e2e", first!.replace("first", "second")), test.replace('test("', 'test("again, '));
  const both = await run("npx spul test", app, env);
  check("a second test file runs too", both.status === 0 && both.output.includes("2 passed"));

  const page = join(app, chosen.page);
  const text = readFileSync(page, "utf8");
  check(`the test looks for "${chosen.words}", which is in ${chosen.page}`, was.includes(chosen.words) && text.includes(chosen.words));
  const other = "Something else";
  const now = was.replace(chosen.words, other);
  writeFileSync(page, text.replace(chosen.words, other));
  const broken = await run("npx spul test", app, env);
  check("the test fails when the app is broken", broken.status === 1);
  check(`it says that "${was}" became "${now}"`, explains(broken.output, was, now));

  const summary = process.env["GITHUB_STEP_SUMMARY"];
  if (summary) appendFileSync(summary, `| ${values.app} on ${process.platform} | |\n| --- | --- |\n${rows.join("\n")}\n| Together | ${total.toFixed(1)} s |\n\n`);
  console.log(`\nA passing test after ${total.toFixed(1)} s.`);
} finally {
  registry.close();
  // A browser or a virus scanner may hold a file a moment longer.
  try {
    rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
  } catch (e) {
    console.log(`left ${work} behind: ${String(e)}`);
  }
}
