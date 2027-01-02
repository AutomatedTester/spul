import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { INTRO, steps as demo } from "../src/lib/demo.ts";
import { errors, install, statements, steps, suite } from "../src/lib/home.ts";
import { BRANCH, REPOSITORY, ROOT } from "../src/lib/repository.ts";
import { decoded, read } from "./pages.ts";

/** Text as a reader sees it: a line may break anywhere in a sentence. */
const unbroken = (text: string): string => text.replace(/\s+/g, " ");

const html = read("index.html");
const text = decoded(html.replace(/<(script|style)\b[\s\S]*?<\/\1>/g, "").replace(/<[^>]+>/g, "\n"))
  .split("\n")
  .map((line) => line.trim())
  .filter((line) => line !== "");

test("what the home page says is shown by the repository", () => {
  const wrong: string[] = [];
  for (const { says, shownBy, awaits } of statements) {
    if (shownBy.length === 0 && awaits === undefined) wrong.push(`nothing shows that "${says}"`);
    for (const { file, has } of shownBy) {
      const full = join(ROOT, file);
      if (!existsSync(full)) wrong.push(`${file} is gone, and "${says}" rests on it`);
      else if (!unbroken(readFileSync(full, "utf8")).includes(unbroken(has))) wrong.push(`${file} no longer has "${has}", and "${says}" rests on it`);
    }
  }
  assert.deepEqual(wrong, []);
});

test("the home page says those things", () => {
  for (const { says } of statements) assert.ok(text.includes(says), `the page does not say "${says}"`);
  for (const line of [...suite.commands, ...install.commands, ...errors.output.split("\n")]) assert.ok(text.includes(line.trim()), `the page does not show "${line}"`);
  for (const { differs } of steps) if (differs !== undefined) assert.ok(text.includes(differs), `the page does not say "${differs}"`);
});

test("the failure on the home page is the one in the demo", () => {
  const pay = steps.at(-1)!.differs!.split(", was ");
  const rows = steps.at(-2)!.differs!.split(" rows, was ");
  for (const amount of pay) assert.ok(INTRO[0]!.includes(amount), `the demo's page does not show ${amount}`);
  assert.ok(demo.at(-1)!.says.includes(`got ${rows[0]} rows. It was ${rows[1]}.`), `the demo does not have ${rows.join(" and ")} rows`);
  assert.ok(html.includes('<a href="/demo/">See this failure in the live view</a>'), "the home page does not lead there");
  assert.match(read("index.md"), /\[See this failure, event by event\]\(\S+\/demo\/index\.md\)/);
});

test("every sentence on the home page is one of those things", () => {
  const known = new Set(statements.map(({ says }) => says));
  const loose = text.filter((line) => /[a-z]{2,}[.!?]$/i.test(line) && !known.has(line));
  assert.deepEqual(loose.filter((line) => !line.startsWith("Spul: ")), []);
});

test("the site is tested again when a file that a statement names changes", () => {
  const settings = readFileSync(join(ROOT, "spul.toml"), "utf8");
  const inputs = /\[build\.targets\."npm:spul-site"\]\ninputs = \[([^\]]*)\]/.exec(settings)?.[1] ?? "";
  const declared = [...inputs.matchAll(/"([^"]+)"/g)].map(([, path]) => path!);
  const workflow = readFileSync(join(ROOT, ".github", "workflows", "ci.yml"), "utf8");
  const pattern = /id: site\n[\s\S]*?pattern='([^']+)'/.exec(workflow)?.[1];
  assert.ok(pattern, "ci.yml has no pattern for the website");
  for (const file of new Set(statements.flatMap(({ shownBy }) => shownBy.map((one) => one.file)))) {
    assert.ok(declared.some((path) => file === path || file.startsWith(`${path}/`)), `spul.toml does not name ${file}`);
    assert.match(file, new RegExp(pattern), `ci.yml does not run the website's tests for ${file}`);
  }
});

test("the home page leads to what a careful team reads first", () => {
  const markdown = read("index.md");
  for (const file of ["SECURITY.md", "CHANGELOG.md"]) {
    assert.ok(existsSync(join(ROOT, file)), `${file} is gone`);
    const address = `${REPOSITORY}/blob/${BRANCH}/${file}`;
    assert.ok(html.includes(`href="${address}"`) && markdown.includes(`(${address})`), file);
  }
  for (const page of ["/docs/telemetry/", "/docs/versions/"]) {
    assert.ok(html.includes(`href="${page}"`) && markdown.includes(`${page}index.md)`), page);
  }
});
