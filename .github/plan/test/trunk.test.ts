import assert from "node:assert/strict";
import { test } from "node:test";
import { next, type Job } from "../src/trunk.ts";

const job = (name: string, conclusion: string | null): Job => ({ name, conclusion, html_url: `https://example.com/${name}` });
const run = { url: "https://example.com/run", sha: "abcdef0123", since: ["1111111 one (#1)", "2222222 two @someone (#2)"] };

test("a job that fails on trunk opens an issue that names it and what merged since trunk last passed", () => {
  const step = next([job("spul", "failure"), job("Windows", "timed_out"), job("fine", "success"), job("this", null)], undefined, run);
  assert.equal(step?.do, "open");
  assert.match(step!.text, /\[spul\]\(https:\/\/example.com\/spul\)/);
  assert.match(step!.text, /\[Windows\]/);
  assert.doesNotMatch(step!.text, /fine|\[this\]/);
  // As code, so that a name in a commit's title calls nobody.
  assert.match(step!.text, /`2222222 two @someone \(#2\)`/);
});

test("while trunk fails, the open issue hears of each run", () => {
  assert.equal(next([job("spul", "failure")], 7, run)?.do, "comment");
});

test("the issue closes when all of trunk passes, and not when a job was cut short", () => {
  assert.equal(next([job("spul", "success"), job("left out", "skipped"), job("this", null)], 7, run)?.do, "close");
  // This job does not run when someone cancels the run, so GitHub ended that
  // one: it ran too long, or got no machine.
  assert.equal(next([job("spul", "success"), job("Windows", "cancelled")], 7, run)?.do, "comment");
  assert.equal(next([job("Windows", "cancelled")], undefined, run)?.do, "open");
});

test("nothing is said when trunk passes and no issue is open", () => {
  assert.equal(next([job("spul", "success")], undefined, run), undefined);
});
