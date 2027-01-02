/**
 * The jobs that `spul ci` is split into, each by its `--filter`.
 *
 * On each system and browser one part is the rest: it names only what the
 * others test (`!cargo:`), so a target added later is tested there, and the
 * parts leave nothing out between them. Only Firefox's leaves something out,
 * which needs no browser and Chrome's has. The Rust parts do the same with a rest
 * of their own. The shops have jobs of their own (shops.yml).
 */

export interface Part {
  part: string;
  filter: string;
  /** What Node.js is given, such as which of the test files to run. */
  node?: string;
  /** The test files it keeps to, as nextest's filter. */
  tests?: string;
}

export interface LinuxPart extends Part {
  browser: "chrome" | "firefox";
}

/**
 * Everything but the parts below, and the static checks. The website and its
 * suite have a job of their own in ci.yml.
 */
const REST = "!cargo:,!npm:@spul/skill-scenarios,!npm:@spul/checkout,!shop-,!npm:spul-site,!npm:@spul/site-suite";
/** The service probes' own tests. They use no browser, so on Linux only Chrome's rest has them. */
export const PROBES = "py:spul-probe,rb:ruby,npm:@spul/probe-node,npm:@spul/probe-conformance";
const CHECKOUT = "npm:@spul/checkout";
const SKILLS = "npm:@spul/skill-scenarios";
const BUILD = "cargo:spul-build,cargo:spul-gaps,cargo:spul-bench";
const ACT = "cargo:spul-act,cargo:spul-browser";
const without = (filter: string) => filter.split(",").map((term) => `!${term}`).join(",");

/** The test files of spul-engine that the first of two engine jobs runs. */
const ENGINE_1 = "binary(=slices) | binary(=components) | binary(=snapshots)";

export const linux: LinuxPart[] = [
  { browser: "chrome", part: "spul ci", filter: REST },
  { browser: "firefox", part: "spul ci", filter: `${REST},${without(PROBES)}` },
  { browser: "chrome", part: "checkout", filter: CHECKOUT },
  { browser: "firefox", part: "checkout", filter: CHECKOUT },
  // The scenarios play one at a time, so two machines share the files.
  { browser: "chrome", part: "skills 1", filter: SKILLS, node: "--test-shard=1/2" },
  { browser: "chrome", part: "skills 2", filter: SKILLS, node: "--test-shard=2/2" },
  { browser: "firefox", part: "skills 1", filter: SKILLS, node: "--test-shard=1/2" },
  { browser: "firefox", part: "skills 2", filter: SKILLS, node: "--test-shard=2/2" },
  { browser: "chrome", part: "Rust engine", filter: "cargo:spul-engine" },
  { browser: "chrome", part: "Rust build, gaps and bench", filter: BUILD },
  { browser: "chrome", part: "Rust rest", filter: `cargo:,!cargo:spul-engine,${without(BUILD)}` },
  // Firefox takes three times as long to start as Chrome, and most browser
  // tests start one. So spul-engine's tests are shared out by file, with the
  // second part the rest of them, and spul-act and spul-browser have a part of
  // their own.
  { browser: "firefox", part: "Rust engine 1", filter: "cargo:spul-engine", tests: ENGINE_1 },
  { browser: "firefox", part: "Rust engine 2", filter: "cargo:spul-engine", tests: `not (${ENGINE_1})` },
  { browser: "firefox", part: "Rust act and browser", filter: ACT },
  { browser: "firefox", part: "Rust build, gaps and bench", filter: BUILD },
  { browser: "firefox", part: "Rust rest", filter: `cargo:,!cargo:spul-engine,${without(ACT)},${without(BUILD)}` },
];

export const windows: Part[] = [
  // The probes' tests take seven minutes side by side: with the rest, up to 19
  // of the 20 minutes a job has.
  { part: "spul ci", filter: `${REST},${without(PROBES)}` },
  { part: "probes", filter: PROBES },
  { part: "checkout", filter: CHECKOUT },
  // The scenarios play one at a time, so three machines share the files.
  { part: "skills 1", filter: SKILLS, node: "--test-shard=1/3" },
  { part: "skills 2", filter: SKILLS, node: "--test-shard=2/3" },
  { part: "skills 3", filter: SKILLS, node: "--test-shard=3/3" },
  // One machine took up to 19 of the 20 minutes it has.
  { part: "Rust engine 1", filter: "cargo:spul-engine", tests: ENGINE_1 },
  { part: "Rust engine 2", filter: "cargo:spul-engine", tests: `not (${ENGINE_1})` },
  { part: "Rust act and browser", filter: ACT },
  { part: "Rust build, gaps and bench", filter: BUILD },
  { part: "Rust rest", filter: `cargo:,!cargo:spul-engine,${without(ACT)},${without(BUILD)}` },
];

/**
 * The small check of Spul's shared code on Windows. These parts test how
 * services and processes start and stop, paths, builds and the CLI. They build
 * Spul too, and have had most of the failures that were on Windows alone.
 */
export const SMALL_WINDOWS = ["Rust rest", "Rust build, gaps and bench"];

/** Whether `--filter` keeps a target, as `spul` reads it. */
export function keeps(filter: string, target: string): boolean {
  const terms = filter.split(",").map((term) => term.trim()).filter((term) => term);
  const drop = terms.filter((term) => term.startsWith("!")).map((term) => term.slice(1));
  const keep = terms.filter((term) => !term.startsWith("!"));
  return (!keep.length || keep.some((term) => target.includes(term))) && !drop.some((term) => target.includes(term));
}
