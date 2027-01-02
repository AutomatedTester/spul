import assert from "node:assert/strict";
import { test } from "node:test";
import { install } from "../src/lib/home.ts";
import { early } from "../src/lib/ready.ts";

const answers = (status: number, body: object) => async () => new Response(JSON.stringify(body), { status });

test("the site waits for the package that the home page says to install", async () => {
  assert.ok(install.commands[0]!.endsWith(` ${install.onNpm}`), "the page installs another package");
  assert.deepEqual(await early([install], answers(404, {})), [`"${install.says}" awaits @spul/test on npm`]);
  // Published, but not as what a plain install takes.
  assert.equal((await early([install], answers(200, { "dist-tags": { next: "0.1.0" } }))).length, 1);
  assert.deepEqual(await early([install], answers(200, { "dist-tags": { latest: "0.1.0" } })), []);
});

test("npm that does not answer is no reason to go live", async () => {
  await assert.rejects(early([install], answers(503, {})), /503/);
});

test("what is not true yet for another reason waits too", async () => {
  const says = { says: "It flies", shownBy: [], awaits: "wings" };
  assert.deepEqual(await early([says], answers(200, {})), ['"It flies" awaits wings']);
});
