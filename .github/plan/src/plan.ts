/**
 * Which CI jobs a change can affect, from the files it touches.
 *
 * Spul's build graph knows which tests each file feeds. The rules here come
 * before it, for what the graph cannot know: Spul itself, which runs every
 * job, and files that tests or jobs read without the graph being told.
 *
 * A file that neither the rules nor the graph knows means everything runs. So
 * does anything that goes wrong on the way.
 */
import { keeps, linux, windows, type LinuxPart, type Part } from "./parts.ts";

/** What a file can affect: every job, or those that test these targets. */
export type Reach = "everything" | string[];

/**
 * Not a target: stands for the checks that are of no one target, such as
 * `cargo fmt` and that Spul's files for agents are up to date. They run in the
 * parts named `spul ci`, whose filters only leave targets out.
 */
export const CHECKS = "repo:checks";

/** The workflows that no pull request runs. */
const NOT_FOR_PULL_REQUESTS = /^\.github\/workflows\/(mac-nightly|skills-live|speed-nightly|speed-noise|starters|tapes-drift)\.yml$/;

/**
 * Spul itself, what builds it, and what decides or sets up the jobs. The graph
 * knows which targets a table of spul.toml is for, but several suites and
 * scripts also read that file as text.
 */
const SPUL = [
  /^(crates|skills|spec|probe\/web|\.github)\//,
  /^(spul\.toml|Cargo\.(toml|lock)|rust-toolchain\.toml|package(-lock)?\.json|tsconfig\.base\.json|\.gitignore|\.gitattributes)$/,
];

/** What the rules alone say of `file`; undefined when it is the graph's to say. */
export function ruled(file: string): Reach | undefined {
  if (NOT_FOR_PULL_REQUESTS.test(file)) return [];
  // No other crate builds a crate's test files. Those in directories may be
  // samples that another crate's tests use.
  const [, crate] = /^crates\/([^/]+)\/tests\/[^/]+\.rs$/.exec(file) ?? [];
  if (crate) return [`cargo:${crate}`, CHECKS];
  // Nor do the services that a probe is loaded into load its tests, though the
  // graph takes a package whole.
  const [, language] = /^probe\/(node|python)\/test\/[^/]+\.(?:ts|py)$/.exec(file) ?? [];
  if (language) return [language === "node" ? "npm:@spul/probe-node" : "py:spul-probe", CHECKS];
  if (SPUL.some((rule) => rule.test(file))) return "everything";
  // CI writes these afresh and compares them.
  if (/^(\.agents|\.claude)\/|^(AGENTS|CLAUDE)\.md$/.test(file)) return [CHECKS];
  return undefined;
}

/** What tests or jobs read without the graph knowing, beside what it says. */
export function undeclared(file: string, shops: string[]): string[] {
  const found: string[] = [];
  // Its tests look up the guides that Spul names.
  if (file.startsWith("docs/")) found.push("cargo:spul");
  // Its tests read the client's example of a promoted test.
  if (file.startsWith("client/ts/")) found.push("cargo:spul-daemon");
  // Its tests run services with the Python probe's environment and the Ruby
  // probe's gems.
  if (/^probe\/(python|ruby)\/[^/]+$/.test(file)) found.push("cargo:spul-engine");
  // Its tests read this repository's own build graph.
  if (/(^|\/)(package\.json|pyproject\.toml|Gemfile)$/.test(file)) found.push("cargo:spul-build");
  // Each shop's job runs these scripts, on a change kept here, and only those
  // jobs together can say that the table of frameworks is right.
  if (/^examples\/shop\/(scripts|untested)\/|^docs\/frameworks\.md$/.test(file)) found.push(...shops.map((shop) => `npm:@spul/shop-${shop}`));
  return found;
}

/** Whether a file that no test reads is one that nothing else reads either. */
const isProse = (file: string) => /^(docs\/.*|[^/]+)\.md$|^LICENSE$/.test(file);

/** What `file` can affect, where the graph says it feeds `targets`. */
export function reach(file: string, targets: string[], shops: string[]): Reach {
  const rule = ruled(file);
  if (rule) return rule;
  const all = [...new Set([...targets, ...undeclared(file, shops)])];
  if (!targets.length && !isProse(file)) return "everything";
  // The checks come with any test, as a net under the rules and the graph.
  return all.length ? [...all, CHECKS] : [];
}

export interface Plan {
  everything: boolean;
  linux: LinuxPart[];
  windows: Part[];
  /** The stacks of examples/shop-<stack> to test. */
  shops: string[];
}

export function plan(reached: Reach[], shops: string[]): Plan {
  if (reached.includes("everything")) return { everything: true, linux, windows, shops };
  const targets = reached.flat();
  const runs = ({ filter }: Pick<Part, "filter">) => targets.some((target) => keeps(filter, target));
  return {
    everything: false,
    linux: linux.filter(runs),
    windows: windows.filter(runs),
    shops: shops.filter((shop) => runs({ filter: `shop-${shop}` })),
  };
}
