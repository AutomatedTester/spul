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
import { keeps, linux, PROBES, SMALL_WINDOWS, windows, type LinuxPart, type Part } from "./parts.ts";
import type { Need } from "./windows.ts";

/** What a file can affect: every job, or those that test these targets. */
export type Reach = "everything" | string[];

/**
 * Not a target: stands for the checks that are of no one target, such as
 * `cargo fmt` and that Spul's files for agents are up to date. They run in the
 * parts named `spul ci`, whose filters only leave targets out.
 */
export const CHECKS = "repo:checks";

/** The workflows that no pull request runs. */
const NOT_FOR_PULL_REQUESTS = /^\.github\/workflows\/(mac-nightly|release|shops-newest|site-publish|skills-live|skills-replays|speed-nightly|speed-noise|starters|tapes-drift)\.yml$/;

/**
 * Spul itself, what builds it, and what decides or sets up the jobs. The graph
 * knows which targets a table of spul.toml is for, but several suites and
 * scripts also read that file as text.
 */
const SPUL = [
  /^(crates|spec|probe\/web|\.github)\//,
  /^(spul\.toml|Cargo\.(toml|lock)|rust-toolchain\.toml|package(-lock)?\.json|tsconfig\.base\.json|\.gitignore|\.gitattributes)$/,
];

/**
 * What reads the skills in skills/. Spul ships them compiled in, so the graph
 * says that they feed all that runs Spul. But they are only text there: the
 * command line writes them out, the MCP server hands them on, and no other
 * test reads them.
 */
const READ_SKILLS = ["cargo:spul-skills", "cargo:spul-mcp", "cargo:spul", "npm:@spul/skill-scenarios"];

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
  if (file.startsWith("skills/")) return [...READ_SKILLS, CHECKS];
  // The website has a job of its own, which ci.yml picks. The tests of
  // spul-build read this repository's build graph, and packages make that.
  if (file.startsWith("site/")) return /\/package(-lock)?\.json$/.test(file) ? ["cargo:spul-build", CHECKS] : [];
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

/** What one changed file can affect, and how much of that Windows needs. */
export interface Effect {
  reach: Reach;
  windows: Need;
}

export interface Plan {
  /** Whether nothing is left out. */
  everything: boolean;
  linux: LinuxPart[];
  windows: Part[];
  /** The stacks of examples/shop-<stack> to test. */
  shops: string[];
  /** Those of them to test on Windows too. */
  windowsShops: string[];
}

/** The parts of `picked` that a file runs on Windows. */
function onWindows(picked: Part[], { reach, windows: need }: Effect): Part[] {
  if (need === "all") return picked;
  if (need === "none") return [];
  if (reach === "everything") return picked.filter(({ part }) => SMALL_WINDOWS.includes(part));
  // Skills need both: the crates that ship them, and the check of what the
  // command line writes.
  if (reach.includes("cargo:spul-skills")) return picked.filter(({ filter }) => keeps(filter, CHECKS) || keeps(filter, "cargo:spul-skills"));
  // A crate's own test file needs its crate's part. The tests of any other
  // package are in the rest or the probes' part, whatever else loads it.
  const rust = reach.every((target) => target.startsWith("cargo:") || target === CHECKS);
  return picked.filter(({ filter }) => (keeps(filter, CHECKS) || filter === PROBES) !== rust);
}

/** The jobs that a change with these effects, one for each file, can affect. */
export function plan(effects: Effect[], shops: string[]): Plan {
  const affects = (reach: Reach) => (filter: string) => reach === "everything" || reach.some((target) => keeps(filter, target));
  const all = effects.map((effect) => {
    const { reach, windows: need } = effect;
    const runs = affects(reach);
    const tested = shops.filter((shop) => runs(`shop-${shop}`));
    return {
      linux: linux.filter((part) => runs(part.filter)),
      windows: onWindows(windows.filter((part) => runs(part.filter)), effect),
      shops: tested,
      windowsShops: need === "all" ? tested : [],
    };
  });
  // In the order of the lists they come from.
  const union = <T>(from: T[], of: (one: (typeof all)[number]) => T[]) => from.filter((item) => all.some((one) => of(one).includes(item)));
  const picked = {
    linux: union(linux, (one) => one.linux),
    windows: union(windows, (one) => one.windows),
    shops: union(shops, (one) => one.shops),
    windowsShops: union(shops, (one) => one.windowsShops),
  };
  const everything = picked.linux.length === linux.length && picked.windows.length === windows.length && picked.windowsShops.length === shops.length;
  return { everything, ...picked };
}
