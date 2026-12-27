import assert from "node:assert/strict";
import { test } from "node:test";
import { type Reply, checkBuild, checkRebuild, checkTests, unseenTests } from "../src/checks.ts";
import { made } from "../src/made.ts";
import { starters } from "../src/starters.ts";

const reply = (outcome: string, ...items: [string, string][]): Reply => ({ outcome, items: items.map(([name, outcome]) => ({ name, outcome })) });

test("a build has to build the project, and nothing else", () => {
  assert.equal(checkBuild(reply("pass", ["npm:app", "pass"]), "npm:app"), undefined);
  assert.match(checkBuild(reply("pass"), "npm:app")!, /did not build npm:app/);
  assert.match(checkBuild(reply("pass", ["npm:app", "skipped"]), "npm:app")!, /did not build/);
  assert.match(checkBuild(reply("fail", ["npm:app", "fail"]), "npm:app")!, /did not build/);
  assert.match(checkBuild(reply("pass", ["npm:app", "pass"], ["npm:docs", "pass"]), "npm:app")!, /nothing else/);
});

test("a JavaScript package that has not changed is not built again", () => {
  assert.equal(checkRebuild(reply("pass", ["npm:app", "skipped"]), "npm:app"), undefined);
  assert.match(checkRebuild(reply("pass", ["npm:app", "pass"]), "npm:app")!, /was not skipped/);
  assert.equal(checkRebuild(reply("pass", ["py:app", "pass"]), "py:app"), undefined);
});

test("the tests that ran have to be the starter's own, all of them", () => {
  const passed = reply("pass", ["app::a", "pass"], ["check: npm typecheck app", "pass"]);
  assert.deepEqual(checkTests(passed, ["app::a"]), { says: "1 of its own tests passes" });
  assert.match(checkTests(passed, ["app::a", "app::b"]).problem!, /did not pass with just these tests/);
  assert.match(checkTests(reply("pass", ["app::a", "pass"], ["app::b", "pass"]), ["app::a"]).problem!, /did not pass/);
  assert.match(checkTests(reply("fail", ["app::a", "fail"]), ["app::a"]).problem!, /did not pass/);
  assert.match(checkTests(reply("pass"), []).problem!, /did not pass/);
});

test("a starter with no tests says so, and one that gains a test does not pass in silence", () => {
  const none = { none: "it writes none" };
  const says = "No tests: it writes none";
  assert.deepEqual(checkTests(reply("tool_error"), none), { says });
  assert.deepEqual(checkTests(reply("pass", ["check: ruby syntax app", "pass"]), none), { says });
  assert.match(checkTests(reply("pass", ["app::new", "pass"]), none).problem!, /and has/);
  assert.match(checkTests(reply("fail", ["check: ruby syntax app", "fail"]), none).problem!, /failed with no tests/);
  assert.match(checkTests({}, none).problem!, /failed with no tests/);
});

test("tests that Spul would not see are found too", () => {
  const none = ["package.json", "src/App.tsx", "test/test_helper.rb", "mysite/settings.py", "src/latest.ts"];
  assert.equal(unseenTests(none, { build: "vite build" }), undefined);
  assert.match(unseenTests([...none, "src/App.test.tsx"], {})!, /src\/App\.test\.tsx/);
  assert.match(unseenTests(["app/tests/test_main.py"], {})!, /test_main/);
  assert.match(unseenTests(["test/models/user_test.rb"], {})!, /user_test/);
  assert.match(unseenTests(none, { "test:unit": "vitest" })!, /test:unit/);
});

test("a project whose making fails is made again from nothing, three times at most", () => {
  const tries: number[] = [];
  const failsUntil = (last: number) => (n: number) => {
    tries.push(n);
    if (n < last) throw new Error(`try ${n}`);
    return `made in ${n}`;
  };
  assert.equal(made(failsUntil(2)), "made in 2");
  assert.throws(() => made(failsUntil(9)), /try 3/);
  assert.deepEqual(tries, [1, 2, 1, 2, 3]);
});

test("every starter has a fixed version", () => {
  for (const [name, starter] of Object.entries(starters)) {
    for (const manager of starter.managers ?? (["npm"] as const)) {
      const commands = [...starter.create(manager), ...(starter.then?.(manager) ?? [])];
      assert.ok(commands.flat().some((word) => /\d+\.\d+\.\d+/.test(word)), `${name} with ${manager}`);
    }
  }
});
