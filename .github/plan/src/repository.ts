/** What the plan asks of git and of Spul. */
import { execFile } from "node:child_process";
import { readdirSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);

export class Repository {
  readonly root: string;
  readonly spul: string;

  constructor(root: string, spul: string) {
    this.root = root;
    this.spul = spul;
  }

  async #git(args: string[], env: NodeJS.ProcessEnv = {}): Promise<string> {
    const { stdout } = await run("git", args, { cwd: this.root, env: { ...process.env, ...env }, maxBuffer: 1 << 28 });
    return stdout;
  }

  /** The stacks of examples/shop-<stack>. */
  shops(): string[] {
    return readdirSync(join(this.root, "examples"), { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && entry.name.startsWith("shop-"))
      .map((entry) => entry.name.slice("shop-".length))
      .sort();
  }

  /** The files that HEAD has in another way than `base`. One that moved counts in both places. */
  async changed(base: string): Promise<string[]> {
    const out = await this.#git(["diff", "--name-only", "--no-renames", "-z", base, "HEAD", "--"]);
    return out.split("\0").filter((name) => name);
  }

  /** The text of `file` at each of `commits` that has it. */
  async texts(file: string, commits: string[]): Promise<string[]> {
    const texts = commits.map(async (commit) => {
      if (!(await this.#git(["ls-tree", "-z", commit, "--", file]))) return [];
      return [await this.#git(["cat-file", "blob", `${commit}:${file}`])];
    });
    return (await Promise.all(texts)).flat();
  }

  /**
   * The targets whose tests a change to `file` alone reaches, from
   * `spul graph gaps`. It compares what is checked out with a commit, so it is
   * given one that is HEAD but for this file, which is as `base` has it.
   */
  async reached(file: string, base: string): Promise<string[]> {
    const dir = await mkdtemp(join(tmpdir(), "spul-plan-"));
    try {
      const env = { GIT_INDEX_FILE: join(dir, "index") };
      await this.#git(["read-tree", "HEAD"], env);
      const before = await this.#git(["ls-tree", "-z", base, "--", file]);
      const [, mode, object] = /^(\d+) \w+ ([0-9a-f]+)\t/.exec(before) ?? [];
      await this.#git(mode ? ["update-index", "--add", "--cacheinfo", `${mode},${object},${file}`] : ["update-index", "--force-remove", "--", file], env);
      const tree = (await this.#git(["write-tree"], env)).trim();
      // The commit is only ever compared with, so who made it says nothing.
      const who = { GIT_AUTHOR_NAME: "plan", GIT_AUTHOR_EMAIL: "plan@localhost", GIT_COMMITTER_NAME: "plan", GIT_COMMITTER_EMAIL: "plan@localhost" };
      const commit = (await this.#git(["commit-tree", tree, "-m", `HEAD without the change to ${file}`], who)).trim();
      const { stdout } = await run(this.spul, ["graph", "gaps", "--base", commit, "--lists", '["run"]', "--json"], { cwd: this.root, maxBuffer: 1 << 28 });
      const found = JSON.parse(stdout) as { run?: { target: string }[]; handles?: unknown[] };
      if (!found.run || found.handles?.length) throw new Error(`spul did not list all that ${file} reaches`);
      return found.run.map((node) => node.target);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  }
}
