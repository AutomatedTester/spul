import assert from "node:assert/strict";
import { test } from "node:test";
import { install } from "../src/lib/home.ts";
import { early } from "../src/lib/ready.ts";

const answers = (status: number, body: object) => async () => new Response(JSON.stringify(body), { status });

test("the site waits for the package that the home page says to install", async () => {
  assert.ok(install.commands[0]!.endsWith(` ${install.onNpm}`), "the page installs another package");
  assert.deepEqual(await early([install], answers(404, {})), [`"${install.says}" awaits @spul/test on npm`]);
  // Published, but not as what a plain install takes; then a version that only
  // holds the name, and one on trial.
  for (const tags of [{ next: "0.1.0" }, { latest: "0.0.0", next: "0.1.0-rc.1" }, { latest: "0.1.0-rc.1" }]) {
    assert.equal((await early([install], answers(200, { "dist-tags": tags }))).length, 1, JSON.stringify(tags));
  }
  for (const latest of ["0.1.0", "0.10.2", "1.0.0"]) assert.deepEqual(await early([install], answers(200, { "dist-tags": { latest } })), [], latest);
});

test("npm that does not answer is no reason to go live", async () => {
  await assert.rejects(early([install], answers(503, {})), /503/);
});

test("what is not true yet for another reason waits too", async () => {
  const says = { says: "It flies", shownBy: [], awaits: "wings" };
  assert.deepEqual(await early([says], answers(200, {})), ['"It flies" awaits wings']);
});
