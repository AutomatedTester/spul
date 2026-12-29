import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { statements, steps } from "../src/lib/home.ts";
import { ROOT } from "../src/lib/repository.ts";
import { decoded, read } from "./pages.ts";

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
      else if (!readFileSync(full, "utf8").includes(has)) wrong.push(`${file} no longer has "${has}", and "${says}" rests on it`);
    }
  }
  assert.deepEqual(wrong, []);
});

test("the home page says those things", () => {
  for (const { says } of statements) assert.ok(text.includes(says), `the page does not say "${says}"`);
  for (const { differs } of steps) if (differs !== undefined) assert.ok(text.includes(differs), `the page does not say "${differs}"`);
});

test("every sentence on the home page is one of those things", () => {
  const known = new Set(statements.map(({ says }) => says));
  const loose = text.filter((line) => /[a-z]{2,}[.!?]$/i.test(line) && !known.has(line));
  assert.deepEqual(loose.filter((line) => !line.startsWith("Spul: ")), []);
});
