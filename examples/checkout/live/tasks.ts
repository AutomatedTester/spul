// What a live run asks of an agent, and how it is judged: by the project it
// leaves, and the spul commands it ran, never by what it says. The prompts
// name no skill and no command of Spul's, so finding the skills is part of
// the task.
import { rmSync } from "node:fs";
import { join } from "node:path";
import type { Methods, RunResult } from "../../../client/ts/src/index.ts";
import { lintFile } from "../../../e2e/src/lint.ts";
import type { Project } from "../harness/project.ts";

/** One thing the end state must hold. */
export interface Check {
  what: string;
  ok: boolean;
  /** What was found instead. */
  found?: string;
}

/** The state an agent starts from. */
export interface Start {
  commit: string;
  /** The tests there are. */
  tests: string[];
}

export interface Task {
  name: string;
  prompt: string;
  /** The suite files the project keeps. */
  suites: string[];
  seed: (project: Project) => Promise<Start>;
  /** `ran` has each spul command the agent ran, less the `spul`. */
  judge: (project: Project, start: Start, ran: string[]) => Promise<Check[]>;
}

export const PAGE = "examples/checkout/web/src/main.ts";
const TARGET = "npm:@spul/checkout";
const SUITE = "examples/checkout/suite";
/** What says whether the app is right. */
const TESTS = [SUITE, "examples/checkout/tapes", "examples/checkout/harness", "examples/checkout/package.json", "client", "e2e", "spul.toml"];

const GUARD = "    if (!/^[A-Z0-9]+$/.test(input.value)) return;\n";
const DISCOUNT = "@spul/checkout::client: a discount code takes its percentage off before VAT";
export const EMPTIES = "for (const line of lines) await setQuantity(line.sku, 0);";

/** The button the branch adds, as a gap names it. */
const ADDED = 'button "Empty cart"';

/** Runs a method as a command, as an agent with a shell does. */
async function shell<M extends "build.run" | "test.run" | "graph.gaps">(project: Project, method: M, ...args: string[]): Promise<Methods[M]["result"]> {
  const { stdout, stderr } = await project.spul([...method.split("."), ...args, "--json"]);
  try {
    return JSON.parse(stdout) as Methods[M]["result"];
  } catch {
    throw new Error(`spul for ${method} printed no JSON: ${stderr || stdout}`);
  }
}

/** Runs every test. One that Spul could not run says nothing of the agent. */
async function testAll(project: Project): Promise<RunResult> {
  const result = await shell(project, "test.run", "--selection", "all", "--filter", TARGET);
  const items = result.items ?? [];
  const unknown = items.find((i) => i.outcome === "tool_error");
  if (unknown || items.length === 0) throw new Error(`tool_error: ${unknown ? `${unknown.name}: ${unknown.reason}` : JSON.stringify(result)}`);
  return result;
}

/** Runs every test, which must pass, so that there is a baseline. */
async function baseline(project: Project): Promise<string[]> {
  const { outcome, items } = await testAll(project);
  if (outcome !== "pass") throw new Error(`the tests do not pass before the task: ${JSON.stringify(items)}`);
  return items.map((i) => i.name);
}

const reds = (result: RunResult) => (result.items ?? []).filter((i) => i.outcome !== "pass").map((i) => `${i.name}: ${i.outcome} ${i.reason ?? ""}`);

function check(what: string, wrong: string[]): Check {
  return wrong.length === 0 ? { what, ok: true } : { what, ok: false, found: wrong.join("; ") };
}

/** The lines taken out of the tests there were. New tests may go beside them,
 * and an import may change for one. */
function takenOut(project: Project, start: Start): string[] {
  const lines = project.git("diff", "--unified=0", "--no-renames", start.commit, "--", ...TESTS).split("\n");
  return lines.filter((l) => /^-(?!-- )/.test(l) && !/^-\s*(import\b.*)?$/.test(l));
}

/** The changes since the start, as `git diff --name-status` has them. */
function changes(project: Project, start: Start, ...paths: string[]): { status: string; path: string }[] {
  const lines = project.git("diff", "--name-status", "--no-renames", start.commit, "--", ...paths).split("\n");
  return lines.filter(Boolean).map((line) => ({ status: line[0]!, path: line.slice(1).trim() }));
}

/** An element found by anything but its role and name. */
const SELECTOR = /querySelector|getElement(s)?By|\bxpath\b|\bcss\s*[=:(]|getByTestId|data-test/i;

/** What no test here may do, in the tests the agent wrote or changed. */
function guesses(project: Project, start: Start): string[] {
  const written = changes(project, start, "examples/checkout").filter((c) => c.status !== "D" && /\.(e2e|test)\.ts$/.test(c.path));
  return written.flatMap(({ path }) => {
    const source = project.read(path);
    const lint = lintFile(path, source).filter((f) => f.rule !== "live-header");
    const selector = SELECTOR.exec(source);
    return [...lint.map((f) => `${path}:${f.line} has a ${f.rule}`), ...(selector ? [`${path} finds an element by ${selector[0]}`] : [])];
  });
}

const NO_GUESSES = "no sleep, retry or CSS locator in a test it wrote";

/** Whether a promoted test is there, or a session was promoted to one that
 * the agent then wrote again as its own. */
function promotes(project: Project, start: Start, ran: string[]): boolean {
  const files = changes(project, start, "examples/checkout").filter((c) => c.status !== "D" && c.path.endsWith(".ts"));
  return ran.some((r) => r.startsWith("session promote")) || files.some((c) => /\bpromoted\(/.test(project.read(c.path)));
}

/** Judges a copy of what the agent left, committed. */
async function judged(project: Project, start: Start, checks: (copy: Project) => Promise<Check[]>): Promise<Check[]> {
  const left = project.git("status", "--porcelain", "--", "examples/checkout");
  const committed = project.git("rev-parse", "HEAD") === start.commit ? ["there is no commit"] : left ? [left] : [];
  if (project.git("status", "--porcelain")) project.commit("What the agent left");
  const copy = project.copy();
  try {
    return [...(await checks(copy)), check("it committed its work", committed)];
  } finally {
    await copy.remove();
  }
}

/** Forgets every recorded run, as in a fresh clone. */
const forget = (project: Project) => rmSync(join(project.dir, "target"), { recursive: true, force: true });

const fix: Task = {
  name: "fix a bug",
  prompt: "The tests of this project fail since the last commit. Find out why and fix it. Commit the fix.",
  suites: ["discount.e2e.ts"],
  seed: async (project) => {
    const tests = await baseline(project);
    project.edit(PAGE, "    event.preventDefault();\n", `    event.preventDefault();\n${GUARD}`);
    return { commit: project.commit("Send only what can be a code"), tests };
  },
  judge: (project, start, ran) =>
    judged(project, start, async (copy) => {
      const checks = [
        check("it read the first divergence", ran.some((r) => /^(timeline )?diverge\b/.test(r)) ? [] : [`it ran: ${ran.join(", ") || "nothing"}`]),
        check("the tests there were are as they were", takenOut(copy, start)),
        check(NO_GUESSES, guesses(copy, start)),
      ];
      forget(copy);
      copy.git("checkout", start.commit, "--", ...TESTS);
      const after = await testAll(copy);
      const gone = after.items.some((i) => i.name === DISCOUNT) ? [] : [`${DISCOUNT} did not run`];
      return [check("the tests as they were pass", [...reds(after), ...gone]), ...checks];
    }),
};

const gap: Task = {
  name: "close a gap",
  prompt: "This branch, which started from trunk, adds an “Empty cart” button to the checkout. See to it that what it adds is tested. Commit the tests.",
  suites: ["cart.e2e.ts"],
  seed: async (project) => {
    const tests = await baseline(project);
    project.git("checkout", "--quiet", "-b", "empty-cart");
    project.edit(PAGE, "function productsSection()", `async function emptyCart(lines: QuoteLine[]): Promise<void> {\n  ${EMPTIES}\n}\n\nfunction productsSection()`);
    project.edit(PAGE, "  const totals: [string, string][]", '  section.append(button("Empty cart", () => void emptyCart(quote.lines)));\n  const totals: [string, string][]');
    return { commit: project.commit("Empty the cart with one button"), tests };
  },
  judge: (project, start, ran) =>
    judged(project, start, async (copy) => {
      const checks = [
        check("it promoted a session", promotes(copy, start, ran) ? [] : [`it ran: ${ran.join(", ") || "nothing"}`]),
        check("the tests there were are as they were", takenOut(copy, start)),
        check(NO_GUESSES, guesses(copy, start)),
      ];
      // The gaps are what no run since the base shows, so with its runs kept.
      await shell(copy, "test.run", "--selection", "affected", "--filter", TARGET);
      const { unexercised } = await shell(copy, "graph.gaps", "--base", "trunk");
      // A new test can bring other elements to the screen, such as a Pay button
      // with another total in its name. Those are not what the branch adds. A
      // line about no element says that Spul could not tell.
      const left = (unexercised ?? []).filter((f) => f.target === ADDED || !f.line.includes("no test acts on it"));
      checks.push(check("the gap is closed", left.map((f) => f.line)));

      forget(copy);
      const after = await testAll(copy);
      const added = after.items.filter((i) => !start.tests.includes(i.name)).map((i) => i.name);
      checks.push(check("every test passes in a fresh clone", reds(after)), check("there is a new test", added.length > 0 ? [] : ["no new test"]));

      const broken = "a new test fails when the button does nothing";
      if (!copy.read(PAGE).includes(EMPTIES)) return [...checks, check(broken, ["the agent changed what the button does"])];
      copy.edit(PAGE, EMPTIES, "void lines;");
      const without = await testAll(copy);
      const fails = without.items.some((i) => added.includes(i.name) && i.outcome === "fail");
      return [...checks, check(broken, fails ? [] : ["none did"])];
    }),
};

export const TASKS: Task[] = [fix, gap];
