/**
 * Checks that Spul's gap list tells a change that no test checks from one
 * that the tests do check, on a shop.
 *
 *     node scripts/gaps.ts django
 *
 * `untested/<stack>.patch` is a change to the shop as a person makes one:
 * how many more of a product a basket takes, in a function called `left`
 * that comes with no test, and beside it a line or two of what was there,
 * said in another way. The shop is copied to a repository of its own, where
 * the change is made and its tests run. Then `left` has to be the only thing
 * in the unverified list.
 */
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { Methods } from "../../../client/ts/src/index.ts";

export const patches = fileURLToPath(new URL("../untested/", import.meta.url));

/** The stacks that have such a change. */
export function withUntested(): string[] {
  return readdirSync(patches)
    .filter((f) => f.endsWith(".patch"))
    .map((f) => f.slice(0, -".patch".length))
    .toSorted();
}

/** What spul.toml says of building the shop, and not of the services that
 * the shared suite runs. */
export function buildTables(toml: string, stack: string): string {
  const tables = toml.split(/^(?=\[)/m);
  const own = tables.filter((t) => /^\[build\.targets\."(\w+):shop-([\w-]+)"/.exec(t)?.[2] === stack);
  return own.map((t) => t.replace(/^\s*(#.*)?$/gm, "").trimEnd() + "\n").join("\n");
}

/** What is wrong with the unverified list, if anything is. */
export function wrong(unverified: { line: string }[]): string | undefined {
  const lines = unverified.map((f) => f.line);
  const isLeft = (line: string) => /^when (\w+[.#])?left \(/.test(line);
  if (lines.length === 1 && isLeft(lines[0]!)) return undefined;
  if (lines.length === 0) return "nothing is in the list, and no test checks `left`";
  return `only \`left\` belongs in the list, which has:\n${lines.join("\n")}`;
}

/** What was installed, which is large and the same in the copy. */
const LINKED = new Set(["node_modules", ".venv"]);
/** What running it wrote. */
const LEFT_OUT = new Set(["tmp", "log", "dist", "__pycache__", ".git"]);

/** Makes `to`, a repository with the shop alone, as `root` has it. */
function copy(root: string, stack: string, to: string): void {
  const shop = join("examples", `shop-${stack}`);
  mkdirSync(join(to, "examples"));
  cpSync(join(root, shop), join(to, shop), {
    recursive: true,
    filter: (from) => from === join(root, shop) || (!LINKED.has(basename(from)) && !LEFT_OUT.has(basename(from))),
  });
  for (const name of LINKED) {
    const from = join(root, shop, name);
    if (existsSync(from)) symlinkSync(from, join(to, shop, name), "junction");
  }
  writeFileSync(join(to, "spul.toml"), buildTables(readFileSync(join(root, "spul.toml"), "utf8"), stack));
  // Without its slash: a link is no directory to git.
  writeFileSync(join(to, ".gitignore"), "/target\nnode_modules\n.venv\n__pycache__/\n");
}

function run(dir: string, command: string, ...args: string[]): string {
  console.log(`$ ${basename(command)} ${args.join(" ")}`);
  const { status, error, stdout } = spawnSync(command, args, {
    cwd: dir,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    maxBuffer: 1 << 28,
  });
  if (error) throw error;
  if (status !== 0) throw new Error(`it exited with ${status}:\n${stdout}`);
  return stdout;
}

if (import.meta.main) {
  const [stack] = process.argv.slice(2);
  const spul = process.env["SPUL_BIN"];
  if (!stack || !spul) {
    console.error("usage: SPUL_BIN=path/to/spul gaps.ts STACK");
    process.exit(2);
  }
  const root = dirname(dirname(dirname(patches.replace(/[\\/]$/, ""))));
  // On Windows the temporary directory can come by its short name, as in
  // `RUNNER~1`, which Rails and Vite take for another place than its full one.
  const dir = realpathSync.native(mkdtempSync(join(tmpdir(), "shop-gaps-")));
  try {
    copy(root, stack, dir);
    const as = ["-c", "user.name=shop", "-c", "user.email=shop@example.com", "-c", "core.autocrlf=false"];
    run(dir, "git", "init", "-q");
    run(dir, "git", ...as, "add", "-A");
    run(dir, "git", ...as, "commit", "-q", "-m", "The shop");
    run(dir, "git", "apply", "--ignore-whitespace", join(patches, `${stack}.patch`));
    run(dir, spul, "test", "run", "--selection", "affected", "--filter", `shop-${stack}`);
    const reply = run(dir, spul, "graph", "gaps", "--base", "HEAD", "--lists", '["unverified"]', "--json");
    const { unverified } = JSON.parse(reply) as Methods["graph.gaps"]["result"];
    const problem = wrong(unverified ?? []);
    if (problem) throw new Error(problem);
    console.log(unverified![0]!.line);
  } finally {
    rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}
