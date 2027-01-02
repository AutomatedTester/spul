// The run list: each test once, by the name its result has in the terminal,
// with failures first, then the runs that name no test.
import type { Run } from "./model.ts";
import { h, idPart, type VNode } from "./vnode.ts";

/** One test on one platform, as its newest run. Chrome's run of a test says
 * nothing of Firefox's. */
interface TestRuns {
  name: string;
  platform: string;
  newest: Run;
  /** The others, newest first. */
  earlier: Run[];
}

/** The tests' parts of the list, in order: what a person opens it for comes
 * first. */
const SECTIONS: readonly (readonly [Run["outcome"], string])[] = [
  ["fail", "Failed"],
  ["tool_error", "Spul could not tell"],
  ["running", "Running"],
  ["pass", "Passed"],
];

const platformOf = (run: Run): string => run.platform?.browser ?? run.platform?.name ?? "web";

const BY_NUMBER = new Intl.Collator("en", { numeric: true });

/** RFC 3339 UTC times sort as text, but are of whole seconds. An id ends in
 * a count, so r-1-10 is newer than r-1-9. */
function newerFirst(a: Run, b: Run): number {
  if (a.started_at !== b.started_at) return a.started_at < b.started_at ? 1 : -1;
  return BY_NUMBER.compare(b.id, a.id);
}

/** Each test once, the one that ran last first, and the runs that name no
 * test: a build, a whole suite, or a session no test started. A test that
 * failed and has passed since is not a failure any more, so its newest run
 * stands for it. */
function sorted(runs: readonly Run[]): { tests: TestRuns[]; others: Run[] } {
  const tests = new Map<string, TestRuns>();
  const others: Run[] = [];
  const newestFirst = [...runs].sort(newerFirst);
  for (const run of newestFirst) {
    if (run.test === undefined) {
      others.push(run);
      continue;
    }
    const platform = platformOf(run);
    const key = `${platform} ${run.test}`;
    const known = tests.get(key);
    if (known) known.earlier.push(run);
    else tests.set(key, { name: run.test, platform, newest: run, earlier: [] });
  }
  return { tests: [...tests.values()], others };
}

const CLOCK = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });

/** When a run started, on the clock of the person reading. */
function started(run: Run): VNode {
  const at = new Date(run.started_at);
  return h("time", { datetime: run.started_at }, Number.isNaN(at.getTime()) ? run.started_at : CLOCK.format(at));
}

function runItem(run: Run, name: string, open: string | undefined, ...more: VNode[]): VNode {
  const outcome = `run-outcome-${idPart(run.id)}`;
  return h(
    "li",
    {},
    h(
      "button",
      {
        type: "button",
        "data-key": `run:${run.id}`,
        "aria-current": run.id === open ? "true" : undefined,
        "aria-describedby": outcome,
        onClick: { type: "run", id: run.id },
      },
      name,
    ),
    " ",
    h("span", { id: outcome, class: `badge ${run.outcome}` }, run.outcome),
    " ",
    started(run),
    ...more,
  );
}

function section(id: string, title: string, items: VNode[]): VNode[] {
  if (items.length === 0) return [];
  return [h("h3", { id }, title), h("ul", { "aria-labelledby": id }, items)];
}

/** `open` is the id of the run on screen. Its test's earlier runs are listed
 * too. */
export function runList(runs: readonly Run[], open: string | undefined): VNode {
  const { tests, others } = sorted(runs);
  const platforms = new Map<string, number>();
  for (const { name } of tests) platforms.set(name, (platforms.get(name) ?? 0) + 1);

  const testItem = ({ name, platform, newest, earlier }: TestRuns): VNode => {
    const shown = platforms.get(name) === 1 ? name : `${name} (${platform})`;
    if (earlier.length === 0 || ![newest, ...earlier].some((run) => run.id === open)) return runItem(newest, shown, open);
    const before = h("ul", { "aria-label": `Earlier runs of ${shown}` }, earlier.map((run) => runItem(run, run.id, open)));
    return runItem(newest, shown, open, h("div", { class: "earlier" }, "Earlier runs", before));
  };

  return h(
    "nav",
    { "aria-label": "Runs", class: "runs" },
    h("h2", {}, "Runs"),
    SECTIONS.map(([outcome, title]) => section(`runs-${outcome}`, title, tests.filter((t) => t.newest.outcome === outcome).map(testItem))),
    section("runs-other", "Runs that name no test", others.map((run) => runItem(run, run.id, open))),
  );
}
