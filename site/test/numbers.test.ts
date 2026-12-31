import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { ROOT } from "../src/lib/repository.ts";
import { against, earlier, GROUPS, groups, NOT_YET, notes, processor, shown, shownLimit } from "../src/numbers/numbers.ts";
import { budgets, COPY, lastRuns, results, type Budget, type Result } from "../src/numbers/records.ts";
import { attributes, decoded, read } from "./pages.ts";

const result = (more: Partial<Result> = {}): Result => ({
  budget: "a",
  value: 100,
  unit: "ms",
  samples: 16,
  spread: { p25: 95, p75: 105 },
  commit: "ab".repeat(20),
  measured_at: "2026-12-24T03:00:00Z",
  machine: { runner: "github-hosted", processor: "AMD EPYC 7763 64-Core Processor", cores: 4, memory_bytes: 16.8e9, os: "Ubuntu", arch: "x86_64" },
  ...more,
});
const chrome = { name: "web", browser: "chrome", version: "159.0.1.2" };
const budget: Budget = { measures: "What a new one measures", unit: "ms", gate: "compared", limit: 200 };
const only = (limits: Record<string, Budget>, found: Result[]) => groups(limits, found).flatMap(({ numbers }) => numbers);

test("a number is shown to three figures, in a unit that suits it", () => {
  const cases: [number, Result["unit"], string][] = [
    [8.4978, "ms", "8.50 ms"],
    [99.97, "ms", "100 ms"],
    [106.7, "ms", "107 ms"],
    [999.7, "ms", "1.00 s"],
    [1400.04, "ms", "1.40 s"],
    [59_960, "ms", "1 min"],
    [651_000, "ms", "10 min 51 s"],
    [73, "count", "73"],
    [512, "bytes", "512 bytes"],
    [168_197, "bytes", "168 kB"],
    [999_900, "bytes", "1.00 MB"],
    [718_585_856, "bytes", "719 MB"],
  ];
  for (const [value, unit, text] of cases) assert.equal(shown(value, unit), text);
  assert.equal(shownLimit(2000, "ms"), "2 s");
  assert.equal(shownLimit(50, "ms"), "50 ms");
  assert.equal(shownLimit(600_000, "ms"), "10 min");
});

test("a processor is named without its marks", () => {
  assert.equal(processor("AMD EPYC 9V45 96-Core Processor"), "AMD EPYC 9V45");
  assert.equal(processor("INTEL(R) XEON(R) PLATINUM 8573C"), "Intel Xeon Platinum 8573C");
  assert.equal(processor("Intel(R) Xeon(R) 6975P-C"), "Intel Xeon 6975P-C");
});

test("a number is judged by its limit, and noise near it is unclear", () => {
  const at = (value: number, off: number) => against(result({ value, spread: { p25: value - off, p75: value + off } }), 100, "nightly");
  assert.equal(at(90, 5), "within");
  assert.equal(at(100, 0), "within");
  assert.equal(at(110, 5), "over");
  assert.equal(at(99, 5), "unclear");
  assert.equal(at(101, 5), "unclear");
  assert.equal(against(result({ value: 101 }), 100, "exact"), "over");
});

test("a record that is not whole is refused", () => {
  const { commit: _, ...without } = result();
  assert.throws(() => results(`${JSON.stringify(result())}\n${JSON.stringify(without)}\n`), /line 2 is not a whole result/);
  assert.equal(results(`${JSON.stringify(result())}\n\n`).length, 1);
});

test("the last runs are kept, whole and oldest first", () => {
  const all = ["27", "25", "26"].flatMap((day) => ["a", "b"].map((id) => result({ budget: id, measured_at: `2026-12-${day}T03:00:00Z` })));
  assert.deepEqual(lastRuns(all, 2).map(({ measured_at, budget }) => measured_at.slice(8, 10) + budget), ["26a", "26b", "27a", "27b"]);
});

test("a number is the newest run's, with its own commit, date and machine", () => {
  const earlier = result({ value: 50, commit: "cd".repeat(20), measured_at: "2026-12-23T03:00:00Z" });
  const [found] = only({ a: budget }, [earlier, result()]);
  const [measured] = found!.measured;
  assert.equal(measured!.value, "100 ms");
  assert.equal(measured!.commit.short, "abababa");
  assert.equal(measured!.taken, "24 December 2026, AMD EPYC 7763, 4 cores, 16.8 GB, Ubuntu, median of 16");
  assert.equal(measured!.range, "50.0 ms to 100 ms in the last 2 runs. Limit 200 ms.");
  assert.equal(measured!.missed, undefined);
});

test("each place has its own number and its own limit", () => {
  const firefox = { ...chrome, browser: "firefox" };
  const limits = { a: { ...budget, on: ["chrome", "firefox"], limit: { chrome: 200, firefox: 50 } } };
  const [found] = only(limits, [result({ platform: chrome }), result({ platform: firefox })]);
  assert.deepEqual(found!.measured.map(({ place, missed }) => [place, missed]), [["Chrome", undefined], ["Firefox", "Over its limit"]]);
});

test("a budget without words here is shown in its own, and one without a result says so", () => {
  const [found] = only({ fresh: budget }, []);
  assert.equal(found!.name, "What a new one measures");
  assert.deepEqual(found!.measured, []);
});

test("every budget is on the page, and nothing here is about one that is gone", () => {
  const limits = budgets();
  const page = read("numbers/index.html");
  for (const id of Object.keys(limits)) assert.ok(attributes(page, "h3", "id").includes(id), `the page does not have ${id}`);
  for (const id of GROUPS.flatMap(({ numbers }) => Object.keys(numbers))) assert.ok(id in limits, `budgets.toml no longer has ${id}`);
});

const flat = (text: string) => decoded(text.replace(/<[^>]+>/g, " ")).replace(/\s+/g, " ").replace(/ (?=[.,])/g, "");

test("the page and its Markdown have the same numbers, each with its commit", () => {
  const html = read("numbers/index.html");
  const page = flat(html);
  const markdown = read("numbers/index.md");
  const lines = markdown.split("\n").filter((line) => line.startsWith("- "));
  const all = groups().flatMap(({ numbers }) => numbers.flatMap(({ measured }) => measured));
  assert.ok(all.length > 0);
  assert.equal(lines.length, all.length);
  assert.equal(html.match(/class="measured"/g)?.length, all.length);
  all.forEach(({ place, value, missed, range, commit, taken }, at) => {
    const said = `${missed === undefined ? "" : `${missed}. `}${range} Commit ${commit.short}, ${taken}`;
    assert.ok(page.includes(`${place === undefined ? "" : `${place} `}${value} ${said}`), `the page does not say "${value} ${said}"`);
    for (const word of [value, said.replace(commit.short, `[${commit.short}](${commit.url})`)]) assert.ok(lines[at]!.includes(word), `${lines[at]} lacks "${word}"`);
    assert.ok(attributes(html, "a", "href").includes(commit.url));
  });
  for (const run of all.flatMap(({ runs }) => earlier(runs))) {
    assert.ok(page.includes(`${run.value}, commit ${run.commit.short}, ${run.taken}`));
    assert.ok(markdown.includes(`\n  - ${run.value}, commit [${run.commit.short}](${run.commit.url}), ${run.taken}\n`));
  }
  const words = groups().flatMap(({ title, about = "", numbers }) => [title, about, ...numbers.flatMap(({ name, how }) => [name, how])]);
  for (const text of [...words, ...notes.map(({ says }) => says)]) {
    assert.ok(page.includes(text), `the page does not say "${text}"`);
    assert.ok(markdown.includes(text), `the Markdown does not say "${text}"`);
  }
  assert.equal(page.includes(NOT_YET), markdown.includes(NOT_YET));
});

test("what the page says of its numbers is shown by the repository", () => {
  const page = flat(read("numbers/index.html"));
  const settings = readFileSync(join(ROOT, "spul.toml"), "utf8");
  const inputs = /\[build\.targets\."npm:spul-site"\]\ninputs = \[([^\]]*)\]/.exec(settings)?.[1] ?? "";
  const pattern = /id: site\n[\s\S]*?pattern='([^']+)'/.exec(readFileSync(join(ROOT, ".github", "workflows", "ci.yml"), "utf8"))?.[1];
  assert.ok(pattern, "ci.yml has no pattern for the website");
  for (const { says, shownBy } of notes) {
    assert.ok(page.includes(says), `the page does not say "${says}"`);
    for (const { file, has } of shownBy) {
      const full = join(ROOT, file);
      assert.ok(existsSync(full) && readFileSync(full, "utf8").includes(has), `${file} does not have "${has}", and "${says}" rests on it`);
      assert.ok(inputs.includes(`"${file}"`), `spul.toml does not name ${file}`);
      assert.match(file, new RegExp(pattern), `ci.yml does not run the website's tests for ${file}`);
    }
  }
});

test("the copy of the records is as the nightly run wrote them", () => {
  const kept = results(readFileSync(COPY, "utf8"));
  assert.deepEqual(lastRuns(kept), kept);
});
