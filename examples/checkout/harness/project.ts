// A throwaway git repository for a scenario to change, build and test: the
// checkout, the client its tests use and the service probes, with a
// spul.toml that names only those. None of Spul's own crates are in it, so
// it is what a project that uses Spul looks like. It takes its files from
// this repository as they are now, committed or not, with what is built or
// installed. Nothing a build or a test writes there reaches this repository.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { SpulClient } from "../../../client/ts/src/index.ts";
import { startDaemon, stopDaemon } from "../../../e2e/src/daemon.ts";
import type { Ran } from "./skill.ts";

const repo = resolve(import.meta.dirname, "../../..");

/** What is copied, less what tools write. */
const PARTS = ["package.json", "tsconfig.base.json", "client/ts", "e2e/src", "examples/checkout", "probe/node", "probe/python", "spec"];
const WORKSPACES = ["client/ts", "probe/node", "examples/checkout"];
const WRITTEN = new Set(["node_modules", "dist", "target", ".venv", "__pycache__", ".pytest_cache"]);
/** What tools wrote that a project needs, copied as it is where it is there:
 * a project's own build writes to it. */
const BUILT = ["probe/node/dist", "probe/python/.venv", "examples/checkout/pricing/.venv"];
/** The tables of spul.toml that are about the parts left out. */
const LEFT_OUT = /^\[(build\.targets\."(?!npm:@spul\/checkout")|components\.|(services|slices|databases)\.(?!(cart|pricing|checkout)[.\]])|world\.snapshots\.chose-checkout-fail\])/;

const CHECKOUT = "examples/checkout/package.json";
const SUITE_SCRIPT = 'node --test --test-timeout=300000 --test-force-exit "suite/**/*.e2e.ts"';

export interface ProjectOptions {
  /** The suite files it keeps, such as `discount.e2e.ts`; all when absent.
   * Its test script runs the suite only, and not the checkout's other tests,
   * so that a test run in a project never makes another project. */
  suites?: string[];
}

/** A recorded run, as the timeline store describes it. */
export interface RunInfo {
  id: string;
  outcome: string;
  test?: string;
  commit?: string;
  dep_hash?: string;
}

/** The projects there are, for when the process ends without `remove`: a
 * test that ran out of time, or Ctrl-C. */
const standing = new Set<Project>();

function clearUp(): void {
  for (const project of standing) {
    try {
      project.drop();
    } catch (error) {
      console.error(`${project.dir} is left behind:`, error);
    }
  }
}

/** Makes the directory of a project, and sees that it goes. */
function directory(): string {
  if (process.listenerCount("exit", clearUp) === 0) {
    process.on("exit", clearUp);
    for (const signal of ["SIGINT", "SIGTERM"] as const) process.once(signal, () => process.exit(1));
  }
  return mkdtempSync(join(tmpdir(), "checkout-project-"));
}

export class Project {
  readonly dir: string;
  readonly #children: ChildProcess[] = [];
  readonly #installed = new Set<string>();
  #client: SpulClient | undefined;
  #url: string | undefined;

  private constructor(dir: string) {
    this.dir = dir;
    standing.add(this);
  }

  /** A new project that `fill` fills, or none if it throws. */
  static #filled(fill: (project: Project) => void): Project {
    const project = new Project(directory());
    try {
      fill(project);
    } catch (error) {
      project.drop();
      throw error;
    }
    return project;
  }

  static make(options: ProjectOptions = {}): Project {
    return Project.#filled((project) => project.#fill(options));
  }

  #fill(options: ProjectOptions): void {
    for (const part of PARTS) {
      this.#place(part, (to) => cpSync(join(repo, part), to, { recursive: true, filter: (from) => !WRITTEN.has(basename(from)) }));
    }
    for (const built of BUILT) {
      if (existsSync(join(repo, built))) this.#place(built, (to) => cpSync(join(repo, built), to, { recursive: true, verbatimSymlinks: true }));
    }
    this.#modules();
    this.write("spul.toml", config(readFileSync(join(repo, "spul.toml"), "utf8")));
    this.write("package.json", json({ ...JSON.parse(this.read("package.json")), workspaces: WORKSPACES }));
    const checkout = JSON.parse(this.read(CHECKOUT));
    // Not the checkout's own script, which names suite files a project may
    // leave out. A promoted test goes where the glob looks.
    this.write(CHECKOUT, json({ ...checkout, scripts: { ...checkout.scripts, test: SUITE_SCRIPT } }));
    if (options.suites) this.#keep(options.suites);

    this.git("init", "--quiet", "--initial-branch=trunk");
    for (const file of [".gitignore", ".gitattributes"]) this.write(file, readFileSync(join(repo, file), "utf8"));
    this.commit("The checkout");
  }

  /** The packages installed here, linked one by one, with the workspace's
   * own packages the project's. */
  #modules(): void {
    const from = join(repo, "node_modules");
    if (!existsSync(from)) return;
    for (const entry of readdirSync(from)) {
      if (entry !== "@spul") this.#place(`node_modules/${entry}`, (to) => link(join(from, entry), to));
    }
    for (const workspace of WORKSPACES) {
      const { name } = JSON.parse(this.read(`${workspace}/package.json`)) as { name: string };
      this.#place(`node_modules/${name}`, (to) => link(join(this.dir, workspace), to));
    }
  }

  /** Puts copies of installed packages in place of their links, as the
   * project's own bundler is to read them: a page is built only from what is
   * in its repository. */
  install(...names: string[]): void {
    for (const name of names) {
      this.#installed.add(name);
      this.#place(`node_modules/${name}`, (to) => {
        rmSync(to, { recursive: true, force: true });
        cpSync(join(repo, "node_modules", name), to, { recursive: true, dereference: true });
      });
    }
  }

  #place(path: string, put: (to: string) => void): void {
    const to = join(this.dir, path);
    mkdirSync(dirname(to), { recursive: true });
    put(to);
  }

  /** Removes every suite file but these. */
  #keep(suites: string[]): void {
    const dir = join(this.dir, "examples/checkout/suite");
    const all = readdirSync(dir);
    const unknown = suites.find((s) => !all.includes(s));
    if (unknown) throw new Error(`the checkout has no suite file ${unknown}`);
    for (const file of all) if (!suites.includes(file)) rmSync(join(dir, file));
  }

  read(path: string): string {
    return readFileSync(join(this.dir, path), "utf8");
  }

  write(path: string, text: string): void {
    this.#place(path, (to) => writeFileSync(to, text));
  }

  /** Replaces `from`, which the file holds exactly once. */
  edit(path: string, from: string, to: string): void {
    const parts = this.read(path).split(from);
    if (parts.length !== 2) throw new Error(`${path} holds "${from}" ${parts.length - 1} times`);
    this.write(path, parts.join(to));
  }

  git(...args: string[]): string {
    const settings = ["-c", "user.name=Checkout", "-c", "user.email=checkout@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath="];
    return execFileSync("git", [...settings, ...args], { cwd: this.dir, env: ownRepository(process.env), encoding: "utf8", maxBuffer: 1 << 28 }).trim();
  }

  /** Commits everything, and gives the commit. */
  commit(message: string): string {
    this.git("add", "--all");
    this.git("commit", "--quiet", "--message", message);
    return this.git("rev-parse", "HEAD");
  }

  /** A client of the project's daemon, which starts when first asked for.
   * `args` are options of `spul up`; other ones start another daemon. */
  async client(...args: string[]): Promise<SpulClient> {
    if (this.#client && args.length > 0) await this.stop();
    if (!this.#client) {
      this.#url = await startDaemon(spul(), this.#children, { cwd: this.dir, args, env: environment() });
      this.#client = await SpulClient.connect(this.#url);
    }
    return this.#client;
  }

  /** Runs `spul <args>` in the project, with some more variables, and waits
   * for it to end. */
  spul(args: string[], env: Record<string, string> = {}): Promise<Ran> {
    const child = spawn(spul(), args, { cwd: this.dir, env: { ...environment(), ...env }, stdio: ["ignore", "pipe", "pipe"] });
    this.#children.push(child);
    const ran: Ran = { code: -1, stdout: "", stderr: "" };
    child.stdout.setEncoding("utf8").on("data", (text: string) => (ran.stdout += text));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (ran.stderr += text));
    return new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", (code) => resolve({ ...ran, code: code ?? -1 }));
    });
  }

  /** The runs recorded for a test, oldest first. */
  runs(test: string): RunInfo[] {
    const dir = join(this.dir, "target/spul/timelines/runs");
    const all = existsSync(dir) ? readdirSync(dir).map((id) => JSON.parse(readFileSync(join(dir, id, "run.json"), "utf8"))) : [];
    // Runs are timed to the second; a daemon numbers its own in order.
    const number = (r: RunInfo) => Number(r.id.slice(r.id.lastIndexOf("-") + 1));
    return all.filter((r) => r.test === test).sort((a, b) => a.started_at.localeCompare(b.started_at) || number(a) - number(b));
  }

  /** Stops the project's daemon, if it has one. */
  async stop(): Promise<void> {
    this.#client?.close();
    this.#client = undefined;
    await Promise.all(this.#children.splice(0).map(stopDaemon));
  }

  /** Another repository in the same state, recorded runs included. Stop this
   * one's daemon first: a copy of a store being written is no store. */
  copy(): Project {
    if (this.#client) throw new Error("stop the project before copying it");
    return Project.#filled((copy) => {
      // Its packages are its own, not this one's.
      const modules = join(this.dir, "node_modules");
      cpSync(this.dir, copy.dir, { recursive: true, verbatimSymlinks: true, filter: (from) => from !== modules });
      copy.#modules();
      copy.install(...this.#installed);
    });
  }

  /** A new clone, as on a CI machine: only what is committed, with the
   * packages installed. What a build writes into a service's own environment
   * is there already, so that nothing is downloaded. */
  clone(): Project {
    return Project.#filled((clone) => {
      clone.git("clone", "--quiet", this.dir, ".");
      for (const built of BUILT) {
        if (existsSync(join(this.dir, built))) clone.#place(built, (to) => cpSync(join(this.dir, built), to, { recursive: true, verbatimSymlinks: true }));
      }
      clone.#modules();
      clone.install(...this.#installed);
    });
  }

  async remove(): Promise<void> {
    await this.stop();
    this.drop();
  }

  /** The same, without waiting for what it started to end. */
  drop(): void {
    for (const child of this.#children.splice(0)) child.kill();
    // On Windows what was just stopped can hold it for a moment more.
    rmSync(this.dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    standing.delete(this);
  }
}

export function spul(): string {
  const bin = process.env["SPUL_BIN"];
  if (!bin) throw new Error("set SPUL_BIN to the spul to use");
  return resolve(bin);
}

function json(value: unknown): string {
  return `${JSON.stringify(value, undefined, 2)}\n`;
}

/** Makes `to` a link to `from`. On Windows it is a junction, which everyone
 * can make but leads only to a directory, and a file is copied: a link to one
 * takes an administrator or Developer Mode. */
export function link(from: string, to: string): void {
  if (process.platform === "win32" && !statSync(from).isDirectory()) copyFileSync(from, to);
  else symlinkSync(from, to, "junction");
}

/** This repository's spul.toml, less its comments and what is about the
 * parts left out. */
export function config(text: string): string {
  const tables = text.replace(/^#.*\n/gm, "").split(/^(?=\[)/m);
  let skipping = false;
  const kept = tables.filter((table) => {
    if (table.startsWith("[world.overrides.")) return !skipping;
    skipping = table.startsWith("[[world.overrides]]") && !table.includes('"@spul/checkout::');
    return !skipping && !LEFT_OUT.test(table);
  });
  return kept.join("").replace('"cargo:spul", ', "");
}

/** `env` without what names another repository, as in a git hook. */
function ownRepository(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const { GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE, ...rest } = env;
  return rest;
}

/** The environment without what the test run around this one put there: its
 * daemon, its hash, its logs, its reporters, which would report a project's
 * tests as its own, and its share of the files, when several machines share
 * them. Recording is for the suite's own tapes, not a project's. */
export function environment(): NodeJS.ProcessEnv {
  const { SPUL_URL, SPUL_DAEMON_BUILD, SPUL_DEP_HASH, SPUL_LOG_DIR, SPUL_TIMINGS, SPUL_RECORD_TAPES, NODE_TEST_CONTEXT, NODE_OPTIONS, ...env } =
    ownRepository(process.env);
  const options = NODE_OPTIONS?.replace(/"?--test-(reporter|reporter-destination|shard)=[^\s"]*"?/g, "").trim();
  return { ...env, ...(options ? { NODE_OPTIONS: options } : {}), SPUL_BIN: spul() };
}
