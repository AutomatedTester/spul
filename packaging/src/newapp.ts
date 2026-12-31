/** A new web app made with a framework's own starter, and commands run in it as
 * a person does, with Spul installed from the packages alone. */
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { serve } from "./registry.ts";

export interface App {
  /** The commands that make it in `app`, and those it says to run there. */
  create: string;
  then?: string;
  /** The file that has the front page's first heading, and words in it that
   * are part of that heading. */
  page: string;
  words: string;
}

export const apps: Record<string, App> = {
  vite: { create: "npm create --yes vite@9.4.2 -- app --template react-ts --no-interactive", then: "npm install", page: "src/App.tsx", words: "Get started" },
  next: { create: "npx --yes create-next-app@16.5.3 app --yes --use-npm --disable-git", page: "app/page.tsx", words: "To get started" },
  express: { create: "npx --yes express-generator@4.16.1 --view=pug app", then: "npm install", page: "routes/index.js", words: "Express" },
};

export function check(what: string, holds: boolean): void {
  if (!holds) throw new Error(`not so: ${what}`);
  console.log(`ok: ${what}`);
}

/** Runs a line in a shell, as a person does. The registry answers in this
 * process, so this does not block it. */
export async function run(line: string, cwd: string, env: NodeJS.ProcessEnv): Promise<{ status: number | null; output: string; seconds: number }> {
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

/** Where to make apps, with a registry that has `packages`. */
export async function workshop(packages: string) {
  const registry = await serve(resolve(packages));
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

  return {
    work,
    env,
    made,
    /** Ends the registry, and removes all that was made. */
    close(): void {
      registry.close();
      // A browser or a virus scanner may hold a file a moment longer.
      try {
        rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 500 });
      } catch (e) {
        console.log(`left ${work} behind: ${String(e)}`);
      }
    },
  };
}
