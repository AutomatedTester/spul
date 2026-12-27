/** What Spul has to answer about a project that a starter has just made. */

/** The parts of the answers of `build.run` and `test.run` that are checked. */
export interface Reply {
  outcome?: string;
  items?: { name: string; outcome: string; reason?: string }[];
}

const shown = (reply: Reply) => JSON.stringify(reply);
/** The items that are a project's own tests, and not checks such as its types. */
const testsOf = (reply: Reply) => (reply.items ?? []).filter((i) => !i.name.startsWith("check: "));

/** What is wrong with a first build, if anything: it built just this target. */
export function checkBuild(reply: Reply, target: string): string | undefined {
  const [item, ...more] = reply.items ?? [];
  if (reply.outcome === "pass" && item?.name === target && item.outcome === "pass" && more.length === 0) return undefined;
  return `spul build did not build ${target} and nothing else: ${shown(reply)}`;
}

/**
 * What is wrong with a second build. Spul skips a JavaScript package that is as
 * its last build left it, so one it builds again has output that Spul took
 * for the project's own files. It asks uv and Bundler every time.
 */
export function checkRebuild(reply: Reply, target: string): string | undefined {
  const outcome = target.startsWith("npm:") ? "skipped" : "pass";
  const item = reply.items?.find((i) => i.name === target);
  if (reply.outcome === "pass" && item?.outcome === outcome) return undefined;
  return `a second spul build, with nothing changed, was not ${outcome}: ${shown(reply)}`;
}

/** What is wrong with a test run, and what to say of one with nothing wrong. */
export function checkTests(reply: Reply, expected: readonly string[] | { none: string }): { problem?: string; says: string } {
  const tests = testsOf(reply);
  if ("none" in expected) {
    const says = `No tests: ${expected.none}`;
    if (tests.length > 0) return { problem: `it was said to have no tests (${expected.none}), and has: ${shown(reply)}`, says };
    // With no check either, Spul has nothing to go by and says so.
    const nothing = reply.outcome === "tool_error" && reply.items?.length === 0;
    if (nothing || reply.outcome === "pass") return { says };
    return { problem: `spul test failed with no tests: ${shown(reply)}`, says };
  }
  const names = tests.map((t) => t.name).sort();
  const says = `${names.length} of its own tests ${names.length === 1 ? "passes" : "pass"}`;
  const same = JSON.stringify(names) === JSON.stringify([...expected].sort());
  if (reply.outcome === "pass" && same && names.length > 0 && tests.every((t) => t.outcome === "pass")) return { says };
  return { problem: `spul test did not pass with just these tests, ${JSON.stringify(expected)}: ${shown(reply)}`, says };
}

/**
 * What tests there are in a project that is said to have none, by the names of
 * its files and scripts. Spul answers the same for a JavaScript project with no
 * tests and for one with tests and no script to run them.
 */
export function unseenTests(files: readonly string[], scripts: Record<string, string>): string | undefined {
  const found = [
    ...files.filter((f) => /\.(test|spec)\.\w+$|_test\.\w+$|(^|\/)test_(?!helper\.)\w+\.(py|rb)$/.test(f)),
    ...Object.keys(scripts).filter((s) => /^test\b/.test(s)).map((s) => `the script ${s}`),
  ];
  return found.length > 0 ? `it was said to have no tests, and has ${found.join(", ")}` : undefined;
}
