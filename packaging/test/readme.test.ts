import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";
import { commands, explains, looksFor } from "../src/readme.ts";

const readme = (path: string) => readFileSync(resolve(import.meta.dirname, "../..", path), "utf8");

test("both READMEs and the first-test page open with the same commands", () => {
  const first = commands(readme("README.md"));
  assert.deepEqual(first, ["npm install --save-dev @spul/test", "npx spul init", "npx spul test"]);
  assert.deepEqual(commands(readme("packaging/launcher/README.md")), first);
  assert.deepEqual(commands(readme("docs/first-test.md")), first);
  assert.throws(() => commands("# Spul\n"), /no shell block/);
});

test("the name a first test looks for is read from it", () => {
  assert.equal(looksFor('  await expect(session.app.heading("Say \\"hi\\"")).toBeVisible();'), 'Say "hi"');
  assert.throws(() => looksFor('  await session.open("http://app/");'), /checks nothing/);
});

test("a failure is explained when it names what was there and what is now", () => {
  const said = 'fail app::a: nothing matches {"name":"Old"}; first divergence from r-1: tree.name is "New"; the baseline r-1 had "Old" at event 17';
  assert.ok(explains(said, "Old", "New"));
  assert.ok(!explains(said, "Older", "New"));
  assert.ok(!explains('nothing matches "Old", "New"', "Old", "New"));
});
